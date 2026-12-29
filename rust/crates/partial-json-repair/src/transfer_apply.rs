//! Stage a frame against the preceding graph; no failure mutates a published reading.

use alloc::collections::BTreeMap;
use alloc::collections::btree_map::Entry;
use alloc::string::String;
use alloc::sync::Arc;
use alloc::vec::Vec;

use crate::transfer_graph::{Graph, Id, Members, Name, Node, Pending, Text};
use crate::transfer_protocol::{COPY, LENGTH, LINK, REMOVE, REPLACE, TEXT};
use crate::{AzaJson, AzaJsonArray, AzaJsonNumber, AzaJsonString};

type Checked<T> = Result<T, &'static str>;
pub(crate) fn array<'a>(value: AzaJson<'a>) -> Checked<AzaJsonArray<'a>> {
    if let AzaJson::Array(items) = value {
        Ok(items)
    } else {
        Err("The transfer field must be an array.")
    }
}

/// The tuple field at `index`. Callers have already matched the arity, so a missing field means a
/// malformed frame, reported like every other one rather than panicking.
pub(crate) fn field<'a>(items: AzaJsonArray<'a>, index: usize) -> Checked<AzaJson<'a>> {
    items.get(index).ok_or("The transfer tuple is too short.")
}
fn string<'a>(value: AzaJson<'a>) -> Checked<AzaJsonString<'a>> {
    if let AzaJson::String(text) = value {
        Ok(text)
    } else {
        Err("The transfer field must be a string.")
    }
}
pub(crate) fn natural(value: AzaJson<'_>) -> Checked<usize> {
    let AzaJson::Number(AzaJsonNumber::Double(value)) = value else {
        return Err("The transfer field must be an exact nonnegative integer.");
    };
    // Wire indices and sequence numbers must also be exactly representable by JavaScript.
    let safe = ((1u64 << f64::MANTISSA_DIGITS) - 1) as f64;
    let result = value as usize;
    if !value.is_finite() || value < 0.0 || value > safe || result as f64 != value {
        return Err("The transfer integer is out of range.");
    }
    Ok(result)
}
fn extent(value: AzaJson<'_>) -> Checked<u32> {
    u32::try_from(natural(value)?).map_err(|_| "The array extent exceeds the wire value domain.")
}

pub(crate) fn apply(
    graph: &mut Graph,
    encoded: AzaJson<'_>,
    cursor: &mut Vec<Name>,
) -> Checked<()> {
    let mut stage = Stage {
        before: graph,
        root: graph.root,
        nodes: BTreeMap::new(),
        copies: BTreeMap::new(),
        next: graph.next,
    };
    let mut links = Vec::new();
    for operation in array(encoded)?.iter() {
        let operation = array(operation)?;
        let kind = natural(operation.get(0).ok_or("The transfer operation is empty.")?)?;
        let target = path(
            operation
                .get(1)
                .ok_or("The transfer operation has no path.")?,
            cursor,
        )?;
        match (kind, operation.len()) {
            (REPLACE, 3) => {
                let value = stage.payload(field(operation, 2)?)?;
                stage.put(&target, value)?;
            }
            (TEXT, 3) => stage.text(&target, field(operation, 2)?)?,
            (REMOVE, 2) => {
                let (key, parent) = target.split_last().ok_or("The root cannot be removed.")?;
                let parent = stage.editable(parent)?;
                if !stage
                    .nodes
                    .get_mut(&parent)
                    .is_some_and(|node| node.remove(key))
                {
                    return Err("The removed member does not exist.");
                }
            }
            (LENGTH, 3) => {
                let length = extent(field(operation, 2)?)?;
                let target = stage.editable(&target)?;
                let Some(Node::Array {
                    length: current,
                    entries,
                }) = stage.nodes.get_mut(&target)
                else {
                    return Err("A length change must name an array.");
                };
                *current = length;
                entries.split_off(&length);
            }
            (COPY, 3) => {
                let from = path(field(operation, 2)?, cursor)?;
                let source = stage
                    .read_before(&from)
                    .ok_or("A copy names a missing prior value.")?;
                let value = stage.copy_before(source)?;
                stage.put(&target, value)?;
            }
            (LINK, 3) => links.push((target, path(field(operation, 2)?, cursor)?)),
            _ => return Err("The transfer operation has an unknown kind or invalid arity."),
        }
    }
    for (target, from) in links {
        // Prepare the destination first: a self-link must refer to this frame's copied root.
        let parent = target
            .split_last()
            .map(|(_, parent)| stage.editable(parent))
            .transpose()?;
        let source = stage
            .read(stage.root, &from)
            .ok_or("A link names a missing value.")?;
        if let Some(parent) = parent {
            let key = target.last().ok_or("The link destination is missing.")?;
            if !stage
                .nodes
                .get_mut(&parent)
                .is_some_and(|node| node.put(key.clone(), source))
            {
                return Err("The link destination is invalid.");
            }
        } else {
            stage.root = Some(source);
        }
    }
    let pending = Pending {
        root: stage.root.ok_or("The first update needs a root value.")?,
        nodes: stage.nodes,
        next: stage.next,
    };
    graph.commit(pending);
    Ok(())
}

fn path(encoded: AzaJson<'_>, cursor: &mut Vec<Name>) -> Checked<Vec<Name>> {
    let parts = array(encoded)?;
    let keep = natural(
        parts
            .get(0)
            .ok_or("A relative path needs a prefix length.")?,
    )?;
    if keep > cursor.len() {
        return Err("The relative path keeps more segments than its preceding path.");
    }
    let mut keys = cursor[..keep].to_vec();
    for key in parts.iter().skip(1) {
        keys.push(Arc::new(string(key)?.clone().into_owned()));
    }
    cursor.clone_from(&keys);
    Ok(keys)
}

struct Stage<'a> {
    before: &'a Graph,
    root: Option<Id>,
    nodes: BTreeMap<Id, Node>,
    copies: BTreeMap<Id, Id>,
    next: Id,
}

impl Stage<'_> {
    fn node(&self, id: Id) -> Option<&Node> {
        self.nodes.get(&id).or_else(|| self.before.node(id))
    }
    fn allocate(&mut self, node: Node) -> Id {
        while self.before.nodes.contains_key(&self.next) || self.nodes.contains_key(&self.next) {
            self.next = self.next.checked_add(1).unwrap_or(0);
        }
        let id = self.next;
        self.next = self.next.checked_add(1).unwrap_or(0);
        self.nodes.insert(id, node);
        id
    }
    fn own(&mut self, id: Id) -> Checked<Id> {
        if self.nodes.contains_key(&id) {
            return Ok(id);
        }
        if let Some(copy) = self.copies.get(&id) {
            return Ok(*copy);
        }
        let node = self
            .before
            .node(id)
            .ok_or("The containing value is missing.")?;
        if !node.container() {
            return Err("The path traverses a scalar.");
        }
        let copy = self.allocate(node.clone());
        self.copies.insert(id, copy);
        Ok(copy)
    }
    fn read(&self, mut root: Option<Id>, path: &[Name]) -> Option<Id> {
        for key in path {
            root = self.node(root?)?.get(key);
        }
        root
    }
    fn read_before(&self, path: &[Name]) -> Option<Id> {
        let mut root = self.before.root?;
        for key in path {
            root = self.before.node(root)?.get(key)?;
        }
        Some(root)
    }
    fn copy_before(&mut self, root: Id) -> Checked<Id> {
        // A copy owns every container identity. Immutable scalar storage stays shared, while
        // the old-to-new map preserves aliases and cycles inside this independent copy.
        let before = self.before;
        let source = before.node(root).ok_or("A copied node is missing.")?;
        if !source.container() && !matches!(source, Node::Exact(_)) {
            return Ok(root);
        }
        let mut ids = BTreeMap::new();
        let mut pending = Vec::from([(root, source)]);
        while let Some((id, node)) = pending.pop() {
            let Entry::Vacant(entry) = ids.entry(id) else {
                continue;
            };
            entry.insert(self.allocate(node.clone()));
            for child in node.edges() {
                let value = before.node(child).ok_or("A copied child is missing.")?;
                if value.container() || matches!(value, Node::Exact(_)) {
                    pending.push((child, value));
                }
            }
        }
        // Scalars keep their old IDs; only independently copied identities need edge rewriting.
        for copied in ids.values() {
            let node = self
                .nodes
                .get_mut(copied)
                .ok_or("A copied node is missing.")?;
            match node {
                Node::Array { entries, .. } => {
                    for child in entries.values_mut() {
                        if let Some(copied) = ids.get(child) {
                            *child = *copied;
                        }
                    }
                }
                Node::Object { members, .. } => {
                    for (_, child) in members.slots.iter_mut().flatten() {
                        if let Some(copied) = ids.get(child) {
                            *child = *copied;
                        }
                    }
                }
                _ => {}
            }
        }
        ids.get(&root).copied().ok_or("The copied root is missing.")
    }

    fn editable(&mut self, path: &[Name]) -> Checked<Id> {
        let mut current = self.own(self.root.ok_or("The update has no root value.")?)?;
        self.root = Some(current);
        for key in path {
            let child = self
                .node(current)
                .and_then(|node| node.get(key))
                .ok_or("The containing path is missing.")?;
            let owned = self.own(child)?;
            if !self
                .nodes
                .get_mut(&current)
                .is_some_and(|node| node.put(key.clone(), owned))
            {
                return Err("The containing path is invalid.");
            }
            current = owned;
        }
        Ok(current)
    }
    fn put(&mut self, path: &[Name], value: Id) -> Checked<()> {
        let Some((key, parent)) = path.split_last() else {
            self.root = Some(value);
            return Ok(());
        };
        let parent = self.editable(parent)?;
        if self
            .nodes
            .get_mut(&parent)
            .is_some_and(|node| node.put(key.clone(), value))
        {
            Ok(())
        } else {
            Err("The destination has no containing object or array slot.")
        }
    }
    fn text(&mut self, path: &[Name], encoded: AzaJson<'_>) -> Checked<()> {
        let prior = self
            .read(self.root, path)
            .ok_or("The text path is missing.")?;
        let Some(Node::Text(text)) = self.node(prior) else {
            return Err("The text path must name a string.");
        };
        let length = text.len();
        let mut cursor = 0;
        let mut output_length = length;
        let mut edits = Vec::new();
        for edit in array(encoded)?.iter() {
            let edit = array(edit)?;
            if edit.len() != 3 {
                return Err("A text edit needs three fields.");
            }
            let start = natural(field(edit, 0)?)?;
            let removed = natural(field(edit, 1)?)?;
            if start < cursor || start > length || removed > length - start {
                return Err(
                    "Text edits must be ordered, nonoverlapping and inside the prior string.",
                );
            }
            let insert: Vec<_> = string(field(edit, 2)?)?.code_units().collect();
            output_length = output_length
                .checked_sub(removed)
                .and_then(|value| value.checked_add(insert.len()))
                .ok_or("The edited text length is not representable.")?;
            cursor = start + removed;
            edits.push((start, removed, insert));
        }
        let Some((keep, removed, suffix)) = edits.first() else {
            return Err("A text change needs nonempty edits.");
        };
        if edits.len() != 1 || keep + removed != length {
            // Retain gaps with one forward read, never splice the full string once per edit.
            let mut units = text.data[..text.keep]
                .iter()
                .chain(text.append.iter())
                .copied();
            let mut data = Vec::new();
            data.try_reserve_exact(output_length)
                .map_err(|_| "The edited text cannot be allocated.")?;
            let mut cursor = 0;
            for (start, removed, insert) in edits {
                data.extend(units.by_ref().take(start - cursor));
                if removed != 0 {
                    units.nth(removed - 1);
                }
                data.extend(insert);
                cursor = start + removed;
            }
            data.extend(units);
            let value = self.allocate(Node::Text(Text::new(data)));
            return self.put(path, value);
        }
        // Only text operations create pending text, at one member edge. Current-reading links
        // run afterwards, so another edit can reuse that unpublished buffer without alias writes.
        if let Some(Node::Text(text)) = self.nodes.get_mut(&prior)
            && text.pending
        {
            text.patch(*keep, suffix);
            return Ok(());
        }
        let Some(Node::Text(mut text)) = self.node(prior).cloned() else {
            return Err("The text path must name a string.");
        };
        text.patch(*keep, suffix);
        let value = self.allocate(Node::Text(text));
        self.put(path, value)
    }

    fn payload(&mut self, encoded: AzaJson<'_>) -> Checked<Id> {
        let table = array(encoded)?;
        if table.is_empty() {
            return Err("The replacement needs a node table.");
        }
        let mut ids = Vec::new();
        for entry in table.iter() {
            let node = array(entry)?;
            let kind = string(node.get(0).ok_or("The value node has no kind.")?)?;
            let kind = kind.text().ok_or("The value kind is not text.")?;
            let value = match (kind.as_ref(), node.len()) {
                ("null", 1) => Node::Null,
                ("undefined", 1) => Node::Undefined,
                ("boolean", 2) => {
                    let AzaJson::Bool(value) = field(node, 1)? else {
                        return Err("The boolean node needs a Boolean.");
                    };
                    Node::Bool(value)
                }
                ("string", 2) => {
                    Node::Text(Text::new(string(field(node, 1)?)?.code_units().collect()))
                }
                ("number", 2) => {
                    let text = string(field(node, 1)?)?;
                    let text = text
                        .text()
                        .ok_or("A number spelling cannot contain a surrogate.")?;
                    Node::Double(number(&text)?)
                }
                ("exact", 2) => {
                    let text = string(field(node, 1)?)?;
                    let text = text
                        .text()
                        .ok_or("An exact number spelling cannot contain a surrogate.")?;
                    if !crate::json_number_syntax::plain_number(&text) {
                        return Err("The exact value needs a JSON number token.");
                    }
                    Node::Exact(Arc::from(text.as_ref()))
                }
                ("array", 3) => Node::Array {
                    length: extent(field(node, 1)?)?,
                    entries: BTreeMap::new(),
                },
                ("object", 3) => {
                    let AzaJson::Bool(null_prototype) = field(node, 1)? else {
                        return Err("The object node needs a prototype flag.");
                    };
                    Node::Object {
                        null_prototype,
                        members: Members::default(),
                    }
                }
                _ => return Err("The value node has an unknown kind or invalid payload."),
            };
            ids.push(self.allocate(value));
        }
        for (at, entry) in table.iter().enumerate() {
            let node = array(entry)?;
            if self.node(ids[at]).is_some_and(Node::container) {
                for entry in array(field(node, 2)?)?.iter() {
                    let entry = array(entry)?;
                    if entry.len() != 2 {
                        return Err("A member needs a key and node reference.");
                    }
                    let key = Arc::new(string(field(entry, 0)?)?.clone().into_owned());
                    let value = *ids
                        .get(natural(field(entry, 1)?)?)
                        .ok_or("A member references a missing node.")?;
                    let node = self
                        .nodes
                        .get_mut(&ids[at])
                        .ok_or("The container node is missing.")?;
                    if node.get(&key).is_some() || !node.put(key, value) {
                        return Err("The member is repeated or outside its array extent.");
                    }
                }
            }
        }
        Ok(ids[0])
    }
}

fn number(text: &str) -> Checked<f64> {
    let value = match text {
        "NaN" => return Ok(f64::NAN),
        "Infinity" => return Ok(f64::INFINITY),
        "-Infinity" => return Ok(f64::NEG_INFINITY),
        "-0" => return Ok(-0.0),
        _ => text
            .parse::<f64>()
            .map_err(|_| "The number spelling is invalid.")?,
    };
    if !value.is_finite() {
        return Err("The number spelling is not canonical.");
    }
    let mut canonical = String::new();
    crate::canonical::write_f64(value, &mut canonical);
    if canonical != text {
        return Err("The number spelling is not canonical.");
    }
    Ok(value)
}
