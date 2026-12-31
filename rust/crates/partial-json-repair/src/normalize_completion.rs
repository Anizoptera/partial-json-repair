//! Index completion once so aliases and merges never repeatedly scan all pending paths.

use super::normalize_convert::CompletionShape;
use super::normalize_types::{AzaJsonNormalizationPending, AzaJsonNormalizationState};
use crate::{AzaJson, AzaJsonCut, AzaJsonCutKind, AzaJsonPathStep, AzaJsonText};
use alloc::collections::BTreeMap;
use alloc::vec;
use alloc::vec::Vec;

pub(super) fn append_decoded(
    reports: &[super::normalize_types::AzaJsonNormalizationJsonReport],
    target: &[AzaJsonPathStep<'static>],
    value: &AzaJson<'_>,
    shape: CompletionShape,
    out: &mut Vec<AzaJsonNormalizationPending>,
) -> bool {
    let completion = match reports.last() {
        Some(Ok(completion)) => completion,
        Some(Err(
            crate::AzaJsonParseFailure::NoMatch {
                recovered: Some(recovered),
                ..
            }
            | crate::AzaJsonParseFailure::PolicyRefused {
                recovered: Some(recovered),
                ..
            }
            | crate::AzaJsonParseFailure::LimitReached {
                recovered: Some(recovered),
                ..
            },
        )) => &recovered.completion,
        _ => return false,
    };
    // Decode coordinates belong to the decoded value; never replay the outer string path inside it.
    let indexed = Completion::new(None, completion.cut.as_deref());
    indexed.append_converted(indexed.root(), target, value, shape, out);
    true
}

pub(super) fn append_split_parts(
    target: &[AzaJsonPathStep<'static>],
    length: usize,
    prefix_stable: bool,
    out: &mut Vec<AzaJsonNormalizationPending>,
) {
    // Closed pieces stay eligible only when later text cannot move their delimiters.
    let first = if prefix_stable {
        length.saturating_sub(1)
    } else {
        0
    };
    let mut path = target.to_vec();
    for index in first..length {
        path.push(AzaJsonPathStep::Index(index));
        out.push(AzaJsonNormalizationPending {
            path: path.clone(),
            state: AzaJsonNormalizationState::Open,
        });
        path.pop();
    }
}

/// Keys are borrowed from the pending paths or cut that built the index, which outlive it.
#[derive(Default)]
struct Node<'p> {
    state: Option<AzaJsonNormalizationState>,
    keys: BTreeMap<AzaJsonText<'p>, usize>,
    indices: BTreeMap<usize, usize>,
}

pub(super) struct Completion<'p> {
    nodes: Vec<Node<'p>>,
}
impl<'p> Completion<'p> {
    pub(super) fn new(
        pending: Option<&'p [AzaJsonNormalizationPending]>,
        cut: Option<&'p AzaJsonCut>,
    ) -> Self {
        let mut completion = Self {
            nodes: vec![Node::default()],
        };
        if let Some(pending) = pending {
            for item in pending {
                completion.insert(&item.path, item.state);
            }
        } else if let Some(cut) = cut {
            let state = if matches!(
                cut.kind,
                AzaJsonCutKind::Number | AzaJsonCutKind::Missing | AzaJsonCutKind::Discarded
            ) {
                AzaJsonNormalizationState::Withheld
            } else {
                AzaJsonNormalizationState::Open
            };
            completion.insert(&cut.path, state);
        }
        completion
    }

    fn insert(&mut self, path: &'p [AzaJsonPathStep<'static>], state: AzaJsonNormalizationState) {
        let mut at = 0;
        for step in path {
            // A child waiting for input also leaves its parent open; do not overwrite a
            // stronger explicit withheld state supplied by a preceding normalization.
            self.nodes[at]
                .state
                .get_or_insert(AzaJsonNormalizationState::Open);
            at = if let Some(child) = self.child(Some(at), step) {
                child
            } else {
                let child = self.nodes.len();
                self.nodes.push(Node::default());
                match step {
                    AzaJsonPathStep::Key(key) => {
                        self.nodes[at].keys.insert(key.lend(), child);
                    }
                    AzaJsonPathStep::Index(index) => {
                        self.nodes[at].indices.insert(*index, child);
                    }
                }
                child
            };
        }
        self.nodes[at].state = Some(state);
    }

    pub(super) fn root(&self) -> Option<usize> {
        self.nodes[0].state.map(|_| 0)
    }
    pub(super) fn withheld(&self, at: Option<usize>) -> bool {
        at.is_some_and(|at| self.nodes[at].state == Some(AzaJsonNormalizationState::Withheld))
    }
    pub(super) fn child(&self, at: Option<usize>, step: &AzaJsonPathStep<'_>) -> Option<usize> {
        let node = &self.nodes[at?];
        match step {
            AzaJsonPathStep::Key(key) => node.keys.get(&key.lend()).copied(),
            AzaJsonPathStep::Index(index) => node.indices.get(index).copied(),
        }
    }
    pub(super) fn indices(&self, at: Option<usize>) -> impl Iterator<Item = usize> + '_ {
        at.into_iter()
            .flat_map(|at| self.nodes[at].indices.keys().copied())
    }

    pub(super) fn append_converted(
        &self,
        at: Option<usize>,
        target: &[AzaJsonPathStep<'static>],
        value: &AzaJson<'_>,
        shape: CompletionShape,
        out: &mut Vec<AzaJsonNormalizationPending>,
    ) {
        let Some(at) = at else { return };
        if matches!(shape, CompletionShape::Source) {
            self.append(Some(at), target, out);
            return;
        }
        out.push(AzaJsonNormalizationPending {
            path: target.to_vec(),
            state: AzaJsonNormalizationState::Open,
        });
        if let CompletionShape::Split { prefix_stable } = shape {
            if let AzaJson::Array(parts) = value {
                append_split_parts(target, parts.len(), prefix_stable, out);
            }
            return;
        }
        if !matches!(shape, CompletionShape::Entries) {
            return;
        }
        let AzaJson::Array(entries) = value else {
            return;
        };
        let mut path = target.to_vec();
        for (index, entry) in entries.iter().enumerate() {
            let AzaJson::Array(pair) = entry else {
                continue;
            };
            let Some(AzaJson::String(key)) = pair.get(0) else {
                continue;
            };
            let Some(child) = self.nodes[at].keys.get(&key).copied() else {
                continue;
            };
            // Keys are finished configuration-independent data; only the value can still grow.
            path.push(AzaJsonPathStep::Index(index));
            out.push(AzaJsonNormalizationPending {
                path: path.clone(),
                state: AzaJsonNormalizationState::Open,
            });
            path.push(AzaJsonPathStep::Index(1));
            self.append(Some(child), &path, out);
            path.pop();
            path.pop();
        }
    }

    pub(super) fn append(
        &self,
        at: Option<usize>,
        target: &[AzaJsonPathStep<'static>],
        out: &mut Vec<AzaJsonNormalizationPending>,
    ) {
        let Some(at) = at else {
            return;
        };
        // One mutable path follows depth-first events; only returned records own full paths.
        enum Event<'a> {
            Visit(usize, Option<AzaJsonPathStep<'a>>),
            Leave,
        }
        let mut path = target.to_vec();
        let mut events = vec![Event::Visit(at, None)];
        while let Some(event) = events.pop() {
            match event {
                Event::Leave => {
                    path.pop();
                }
                Event::Visit(at, step) => {
                    if let Some(step) = step {
                        path.push(step);
                        events.push(Event::Leave);
                    }
                    let node = &self.nodes[at];
                    if let Some(state) = node.state {
                        out.push(AzaJsonNormalizationPending {
                            path: path.clone(),
                            state,
                        });
                    }
                    for (key, child) in node.keys.iter().rev() {
                        events.push(Event::Visit(
                            *child,
                            Some(AzaJsonPathStep::Key(key.into_owned())),
                        ));
                    }
                    for (index, child) in node.indices.iter().rev() {
                        events.push(Event::Visit(*child, Some(AzaJsonPathStep::Index(*index))));
                    }
                }
            }
        }
    }
}
