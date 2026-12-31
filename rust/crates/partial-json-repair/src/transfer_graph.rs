//! A graph owns its nodes, never its edges: cycles cannot leak reference-counted containers.

use alloc::collections::{BTreeMap, BTreeSet};
use alloc::sync::Arc;
use alloc::vec::Vec;

use crate::AzaJsonString;

pub(crate) type Id = usize;
pub(crate) type Name = Arc<AzaJsonString<'static>>;

#[derive(Clone)]
pub(crate) struct Text {
    pub data: Arc<Vec<u16>>,
    pub keep: usize,
    pub append: Vec<u16>,
    pub pending: bool,
}

impl Text {
    pub fn new(data: Vec<u16>) -> Self {
        Self {
            keep: data.len(),
            data: Arc::new(data),
            append: Vec::new(),
            pending: false,
        }
    }
    pub fn len(&self) -> usize {
        self.keep + self.append.len()
    }
    pub fn patch(&mut self, keep: usize, append: &[u16]) {
        if keep < self.keep {
            self.keep = keep;
            self.append.clear();
        } else {
            self.append.truncate(keep - self.keep);
        }
        self.append.extend_from_slice(append);
        self.pending = true;
    }
    fn materialize(&mut self) {
        if !self.pending {
            return;
        }
        let data = Arc::make_mut(&mut self.data);
        data.truncate(self.keep);
        data.append(&mut self.append);
        self.keep = data.len();
        self.pending = false;
    }
}

// Keys are shared by the order slots and lookup index. Holes preserve insertion order during
// deletion; compact after a frame only when holes outnumber retained members.
#[derive(Clone, Default)]
pub(crate) struct Members {
    pub slots: Vec<Option<(Name, Id)>>,
    pub index: BTreeMap<Name, usize>,
}

impl Members {
    pub fn get(&self, key: &AzaJsonString<'_>) -> Option<Id> {
        let at = *self.index.get(key)?;
        self.slots.get(at)?.as_ref().map(|(_, id)| *id)
    }
    pub fn put(&mut self, name: Name, id: Id) {
        if let Some(at) = self.index.get(&name).copied() {
            if let Some(Some((_, value))) = self.slots.get_mut(at) {
                *value = id;
            }
        } else {
            self.index.insert(name.clone(), self.slots.len());
            self.slots.push(Some((name, id)));
        }
    }
    pub fn remove(&mut self, key: &Name) -> bool {
        let Some(at) = self.index.remove(key) else {
            return false;
        };
        self.slots[at] = None;
        true
    }
    fn compact(&mut self) {
        if self.slots.len() - self.index.len() <= self.index.len() {
            return;
        }
        self.slots.retain(Option::is_some);
        for (at, slot) in self.slots.iter().enumerate() {
            if let Some((name, _)) = slot {
                self.index.insert(name.clone(), at);
            }
        }
    }
}

#[derive(Clone)]
pub(crate) enum Node {
    Null,
    Undefined,
    Bool(bool),
    Double(f64),
    Exact(Arc<str>),
    Text(Text),
    Array {
        length: u32,
        entries: BTreeMap<u32, Id>,
    },
    Object {
        null_prototype: bool,
        members: Members,
    },
}

impl Node {
    pub fn edges(&self) -> impl Iterator<Item = Id> + '_ {
        let (array, object) = match self {
            Self::Array { entries, .. } => (Some(entries), None),
            Self::Object { members, .. } => (None, Some(members)),
            _ => (None, None),
        };
        array
            .into_iter()
            .flat_map(|entries| entries.values().copied())
            .chain(object.into_iter().flat_map(|members| {
                members
                    .slots
                    .iter()
                    .filter_map(|slot| slot.as_ref().map(|(_, id)| *id))
            }))
    }
    pub fn get(&self, key: &AzaJsonString<'_>) -> Option<Id> {
        match self {
            Self::Object { members, .. } => members.get(key),
            Self::Array { length, entries } => entries.get(&array_index(key, *length)?).copied(),
            _ => None,
        }
    }
    pub fn put(&mut self, key: Name, value: Id) -> bool {
        match self {
            Self::Object { members, .. } => {
                members.put(key, value);
                true
            }
            Self::Array { length, entries } => {
                let Some(at) = array_index(&key, *length) else {
                    return false;
                };
                entries.insert(at, value);
                true
            }
            _ => false,
        }
    }
    pub fn remove(&mut self, key: &Name) -> bool {
        match self {
            Self::Object { members, .. } => members.remove(key),
            Self::Array { length, entries } => array_index(key, *length)
                .and_then(|at| entries.remove(&at))
                .is_some(),
            _ => false,
        }
    }
    pub fn container(&self) -> bool {
        matches!(self, Self::Array { .. } | Self::Object { .. })
    }
}

pub(crate) fn array_index(key: &AzaJsonString<'_>, length: u32) -> Option<u32> {
    let text = key.as_str()?;
    let index: u32 = text.parse().ok()?;
    if index >= length
        || text.is_empty()
        || (text.len() != 1 && text.starts_with('0'))
        || !text.bytes().all(|byte| byte.is_ascii_digit())
    {
        return None;
    }
    Some(index)
}

#[derive(Clone)]
pub(crate) struct Cell {
    pub node: Node,
    incoming: usize,
}

#[derive(Clone, Default)]
pub(crate) struct Graph {
    pub nodes: BTreeMap<Id, Cell>,
    pub root: Option<Id>,
    pub next: Id,
}

pub(crate) struct Pending {
    pub nodes: BTreeMap<Id, Node>,
    pub root: Id,
    pub next: Id,
}

impl Graph {
    pub fn node(&self, id: Id) -> Option<&Node> {
        self.nodes.get(&id).map(|cell| &cell.node)
    }

    pub fn commit(&mut self, mut pending: Pending) {
        if self.root == Some(pending.root) {
            return;
        }
        // Unreachable payload slots are legal, but are not roots. Never retain unused nodes,
        // including a disconnected cycle supplied by an untrusted frame.
        let mut active = BTreeSet::new();
        let mut visit = alloc::vec![pending.root];
        while let Some(id) = visit.pop() {
            if !active.insert(id) {
                continue;
            }
            if let Some(node) = pending.nodes.get(&id) {
                visit.extend(node.edges());
            }
        }
        pending.nodes.retain(|id, _| active.contains(id));
        let added: Vec<_> = pending.nodes.keys().copied().collect();
        for (id, node) in pending.nodes {
            self.nodes.insert(id, Cell { node, incoming: 0 });
        }
        for id in &added {
            let edges: Vec<_> = self.nodes[id].node.edges().collect();
            for edge in edges {
                if let Some(cell) = self.nodes.get_mut(&edge) {
                    cell.incoming += 1;
                }
            }
        }
        if let Some(cell) = self.nodes.get_mut(&pending.root) {
            cell.incoming += 1;
        }
        let previous = self.root.replace(pending.root);
        self.next = pending.next;
        if let Some(previous) = previous {
            if let Some(cell) = self.nodes.get_mut(&previous) {
                cell.incoming -= 1;
            }
            self.collect(previous);
        }
        // Release obsolete text owners before copy-on-write. An ordinary growing string then
        // extends its buffer in place; explicitly held snapshots still preserve their old bytes.
        for id in added {
            match self.nodes.get_mut(&id).map(|cell| &mut cell.node) {
                Some(Node::Text(text)) => text.materialize(),
                Some(Node::Object { members, .. }) => members.compact(),
                _ => {}
            }
        }
    }

    fn collect(&mut self, detached: Id) {
        let mut candidates = alloc::vec![detached];
        let mut cycles = BTreeSet::new();
        while let Some(id) = candidates.pop() {
            let Some(cell) = self.nodes.get(&id) else {
                continue;
            };
            if cell.incoming != 0 {
                cycles.insert(id);
                continue;
            }
            let Some(cell) = self.nodes.remove(&id) else {
                continue;
            };
            self.next = self.next.min(id);
            for edge in cell.node.edges() {
                if let Some(child) = self.nodes.get_mut(&edge) {
                    child.incoming -= 1;
                    candidates.push(edge);
                }
            }
        }
        if cycles.is_empty() {
            return;
        }
        // Trial deletion follows only detached candidates. External incoming edges identify the
        // part still reachable; a cycle is not a reason to retain every preceding revision.
        let mut region = BTreeMap::new();
        let mut visit: Vec<_> = cycles.into_iter().collect();
        while let Some(id) = visit.pop() {
            if region.contains_key(&id) {
                continue;
            }
            let Some(cell) = self.nodes.get(&id) else {
                continue;
            };
            region.insert(id, cell.incoming);
            visit.extend(cell.node.edges());
        }
        for id in region.keys().copied().collect::<Vec<_>>() {
            if let Some(cell) = self.nodes.get(&id) {
                for edge in cell.node.edges() {
                    if let Some(count) = region.get_mut(&edge) {
                        *count -= 1;
                    }
                }
            }
        }
        let mut live = BTreeSet::new();
        let mut visit: Vec<_> = region
            .iter()
            .filter_map(|(id, count)| (*count != 0).then_some(*id))
            .collect();
        while let Some(id) = visit.pop() {
            if !live.insert(id) {
                continue;
            }
            if let Some(cell) = self.nodes.get(&id) {
                visit.extend(cell.node.edges());
            }
        }
        let mut discarded = Vec::new();
        for id in region.keys() {
            if !live.contains(id)
                && let Some(cell) = self.nodes.remove(id)
            {
                self.next = self.next.min(*id);
                discarded.push(cell.node);
            }
        }
        for node in discarded {
            for edge in node.edges() {
                if let Some(cell) = self.nodes.get_mut(&edge) {
                    cell.incoming -= 1;
                }
            }
        }
    }
}
