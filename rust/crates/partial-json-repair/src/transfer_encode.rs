//! Send recovered or normalized readings; parser outcomes and diagnostics stay with the caller.

use alloc::collections::BTreeMap;
use alloc::format;
use alloc::string::ToString;
use alloc::vec;
use alloc::vec::Vec;

use crate::transfer_index::{Index, Key};
use crate::transfer_protocol::HEADER;
use crate::transfer_write::Writer;
use crate::{AzaJson, AzaJsonDocument};

/// A demand-driven value stream. Dropping it also drops its source and preceding reading.
pub struct AzaJsonEncodedUpdates<'a, Source: Iterator<Item = AzaJsonDocument<'a>>> {
    source: Option<Source>,
    previous: Option<AzaJsonDocument<'a>>,
    writer: Writer,
    sequence: usize,
    started: bool,
    ended: bool,
}

/// Encode recovered values as protocol bytes; handle source failures before supplying their recovery.
///
/// Taking each reading by value avoids copying a detached normalization or parser snapshot just to
/// retain its comparison baseline. Only the preceding reading survives the next iteration.
pub fn encode_updates<'a, Source>(source: Source) -> AzaJsonEncodedUpdates<'a, Source::IntoIter>
where
    Source: IntoIterator<Item = AzaJsonDocument<'a>>,
{
    AzaJsonEncodedUpdates {
        source: Some(source.into_iter()),
        previous: None,
        writer: Writer::default(),
        sequence: 0,
        started: false,
        ended: false,
    }
}

impl<'a, Source: Iterator<Item = AzaJsonDocument<'a>>> Iterator
    for AzaJsonEncodedUpdates<'a, Source>
{
    type Item = Vec<u8>;

    fn next(&mut self) -> Option<Self::Item> {
        if self.ended {
            return None;
        }
        if !self.started {
            self.started = true;
            return Some(format!("[\"{HEADER}\"]\n").into_bytes());
        }
        for value in self.source.as_mut()?.by_ref() {
            self.writer.begin(self.sequence);
            plan(
                self.previous.as_ref().map(AzaJsonDocument::root),
                value.root(),
                &mut self.writer,
            );
            self.previous = Some(value);
            if let Some(bytes) = self.writer.finish() {
                self.sequence += 1;
                return Some(bytes);
            }
        }
        self.ended = true;
        self.source = None;
        self.previous = None;
        Some(format!("[{}]\n", self.sequence).into_bytes())
    }
}

fn named(key: &Key<'_>) -> bool {
    let Key::Name(key) = key else {
        return false;
    };
    let Some(text) = key.as_str() else {
        return true;
    };
    !text
        .parse::<u32>()
        .is_ok_and(|at| at != u32::MAX && at.to_string() == text)
}

fn plan(before: Option<AzaJson<'_>>, after: AzaJson<'_>, writer: &mut Writer) {
    let mut signatures = BTreeMap::new();
    let old = before.map(|value| Index::new(value, &mut signatures));
    let new = Index::new(after, &mut signatures);
    let mut prior = BTreeMap::new();
    if let Some(old) = &old {
        for (at, node) in old.nodes.iter().enumerate() {
            prior.entry(node.identity).or_insert(at);
        }
    }
    let mut pending = vec![(0, old.as_ref().map(|_| 0))];
    while let Some((at, prior_at)) = pending.pop() {
        let node = &new.nodes[at];
        let previous = old
            .as_ref()
            .and_then(|old| prior_at.map(|at| &old.nodes[at]));
        if previous.is_some_and(|old| old.identity == node.identity) {
            continue;
        }
        if let (Some(old), Some(from)) = (&old, prior.get(&node.identity)) {
            writer.copy(&new.path(at), &old.path(*from));
            continue;
        }
        if let Some(previous) = previous {
            match (&previous.value, &node.value) {
                (AzaJson::String(old), AzaJson::String(text)) => {
                    writer.text(&new.path(at), *old, *text);
                    continue;
                }
                (AzaJson::Array(old), AzaJson::Array(items)) => {
                    if old.len() != items.len() {
                        writer.length(&new.path(at), items.len());
                    }
                }
                (AzaJson::Object(old), AzaJson::Object(object))
                    if old.null_prototype() == object.null_prototype() => {}
                _ => {
                    replace(&new, at, old.as_ref(), &prior, writer);
                    continue;
                }
            }
            let old_children: BTreeMap<_, _> = previous.children.iter().cloned().collect();
            let new_children: BTreeMap<_, _> = node.children.iter().cloned().collect();
            for (key, _) in &previous.children {
                if !new_children.contains_key(key) {
                    if let (Key::Index(index), AzaJson::Array(items)) = (key, &node.value)
                        && *index >= items.len()
                    {
                        continue;
                    }
                    let mut path = new.path(at);
                    path.push(key.clone());
                    writer.remove(&path);
                }
            }
            // Only named object keys have insertion order in JavaScript. Reinsert the changed
            // suffix using prior-reading copies, then let normal child changes settle its values.
            let names: Vec<_> = node.children.iter().filter(|(key, _)| named(key)).collect();
            let mut matched = 0;
            let mut reorder = None;
            for (key, _) in &previous.children {
                if named(key) && new_children.contains_key(key) {
                    if names.get(matched).is_some_and(|(next, _)| next == key) {
                        matched += 1;
                    } else {
                        reorder = Some(matched);
                        break;
                    }
                }
            }
            if let Some(from) = reorder {
                for (key, _) in &names[from..] {
                    let mut path = new.path(at);
                    path.push(key.clone());
                    if let (Some(old), Some(child)) = (&old, old_children.get(key)) {
                        writer.remove(&path);
                        writer.copy(&path, &old.path(*child));
                    } else {
                        writer.placeholder(&path);
                    }
                }
            }
            for (key, child) in node.children.iter().rev() {
                pending.push((*child, old_children.get(key).copied()));
            }
        } else {
            replace(&new, at, old.as_ref(), &prior, writer);
        }
    }
}

fn replace(
    new: &Index<'_>,
    at: usize,
    old: Option<&Index<'_>>,
    prior: &BTreeMap<usize, usize>,
    writer: &mut Writer,
) {
    let moves = writer.replace(new, at, prior);
    if let Some(old) = old {
        for (target, source) in moves {
            writer.copy(&new.path(target), &old.path(source));
        }
    }
}
