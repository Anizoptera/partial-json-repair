//! Execute reusable mappings with explicit traversal frames and owned output slots.

use super::normalize_source::{Source, Trails, descend, select};
use super::normalize_types::*;
use crate::AzaJsonDocument;
use crate::value::AzaJsonBuilder;
use crate::{AzaJson, AzaJsonPathStep};
use alloc::boxed::Box;
use alloc::collections::{BTreeMap, BTreeSet};
use alloc::vec;
use alloc::vec::Vec;

#[path = "normalize_choices.rs"]
mod choices;

#[path = "normalize_conversion.rs"]
mod conversion;

// A branch's own failure affects fallback; issues inside its usable container do not.
#[derive(Default)]
enum Slot {
    #[default]
    Missing,
    Value(AzaJsonDocument<'static>),
    Preserved(AzaJsonDocument<'static>),
}
impl Slot {
    fn take(&mut self) -> Self {
        core::mem::take(self)
    }
    fn into_value(self) -> Option<AzaJsonDocument<'static>> {
        match self {
            Self::Missing => None,
            Self::Value(value) | Self::Preserved(value) => Some(value),
        }
    }
}

struct Enter<'a> {
    rule: &'a AzaJsonNormalizationRule<'a>,
    bases: Vec<Source<'a>>,
    default: Option<AzaJsonPathStep<'static>>,
    at: usize,
    slot: usize,
}
struct Finish<'a> {
    slot: usize,
    at: usize,
    children: Vec<(AzaJsonPathStep<'static>, usize)>,
    array: bool,
    fits: bool,
    fallback: Source<'a>,
    active: (usize, usize),
    pending_start: usize,
}
enum Task<'a> {
    Enter(Enter<'a>),
    Finish(Finish<'a>),
    Choices(Box<choices::Choices<'a>>),
}

/// Apply one immutable mapping to the current reading; later calls recompute corrections.
#[must_use]
pub fn normalize<'a>(
    rule: &'a AzaJsonNormalizationRule<'a>,
    reading: impl Into<AzaJsonNormalizationReading<'a>>,
) -> AzaJsonNormalized {
    // Bottom-up slots assemble containers once; no destination is found by re-walking a root.
    let reading = reading.into();
    let completion = super::normalize_completion::Completion::new(reading.pending, reading.cut);
    let mut source_paths = Trails::new();
    let mut output_paths = Trails::new();
    let root = Source {
        value: reading.value,
        at: 0,
        completion: completion.root(),
    };
    let mut slots = vec![Slot::Missing];
    let mut tasks = vec![Task::Enter(Enter {
        rule,
        bases: vec![root.clone()],
        default: None,
        at: 0,
        slot: 0,
    })];
    let mut pending = Vec::new();
    let mut changes = Vec::new();
    let mut active = BTreeSet::new();
    while let Some(task) = tasks.pop() {
        let task = match task {
            Task::Enter(task) => task,
            Task::Choices(frame) => {
                frame.resume(
                    &mut tasks,
                    &mut slots,
                    &mut pending,
                    &mut active,
                    &mut changes,
                );
                continue;
            }
            Task::Finish(frame) => {
                active.remove(&frame.active);
                let mut object = AzaJsonBuilder::default();
                object.open_object();
                let mut array = Vec::new();
                let mut found = false;
                for (step, slot) in frame.children {
                    if let Some(value) = slots[slot].take().into_value() {
                        found = true;
                        match step {
                            AzaJsonPathStep::Key(key) => {
                                object.key(key);
                                object.document(value);
                            }
                            AzaJsonPathStep::Index(index) => {
                                if let Some(length) = index.checked_add(1)
                                    && array
                                        .try_reserve(length.saturating_sub(array.len()))
                                        .is_ok()
                                {
                                    if length > array.len() {
                                        array.resize_with(length, || AzaJson::Undefined.into());
                                    }
                                    array[index] = value;
                                } else {
                                    let mut path = output_paths.path(frame.at);
                                    path.push(AzaJsonPathStep::Index(index));
                                    pending.push(AzaJsonNormalizationPending {
                                        path: path.clone(),
                                        state: AzaJsonNormalizationState::Withheld,
                                    });
                                    changes.push(AzaJsonNormalizationChange {
                                        path,
                                        sources: vec![source_paths.path(frame.fallback.at)],
                                        kind: AzaJsonNormalizationChangeKind::ArrayCapacity,
                                        json: None,
                                    });
                                }
                            }
                        }
                    }
                }
                slots[frame.slot] = if frame.fits || found || pending.len() > frame.pending_start {
                    Slot::Value(if frame.array {
                        AzaJsonDocument::array_of(array)
                    } else {
                        object.close();
                        object.finish().unwrap_or_else(|| AzaJson::Null.into())
                    })
                } else {
                    changes.push(AzaJsonNormalizationChange {
                        path: output_paths.path(frame.at),
                        sources: vec![source_paths.path(frame.fallback.at)],
                        kind: AzaJsonNormalizationChangeKind::WrongShape,
                        json: None,
                    });
                    if frame.fallback.completion.is_some() {
                        completion.append(
                            frame.fallback.completion,
                            &output_paths.path(frame.at),
                            &mut pending,
                        );
                    }
                    frame
                        .fallback
                        .value
                        .map_or(Slot::Missing, |value| Slot::Preserved(value.detach()))
                };
                continue;
            }
        };
        let sources = select(
            &task.bases,
            task.rule,
            if matches!(
                task.rule.kind,
                AzaJsonNormalizationKind::First(_) | AzaJsonNormalizationKind::Collect { .. }
            ) {
                None
            } else {
                task.default.as_ref()
            },
            root.clone(),
            &completion,
            &mut source_paths,
        );
        let first = sources
            .iter()
            .find(|source| source.value.is_some() && !completion.withheld(source.completion))
            .or_else(|| sources.first())
            .cloned();
        let Some(first) = first else {
            continue;
        };
        // A provisional number can exist in a recovered container without being eligible
        // as a mapped value; keep its canonical boundary and no fabricated usable result.
        if completion.withheld(first.completion) {
            pending.push(AzaJsonNormalizationPending {
                path: output_paths.path(task.at),
                state: AzaJsonNormalizationState::Withheld,
            });
            continue;
        }
        // A selection is reported where the value moved, whether `from` named it or a moved
        // wrapper carried it; `from` naming the canonical field itself moves nothing. `first`
        // and `collect` only delegate: their sub-rules report the sources they actually read.
        let delegates = matches!(
            task.rule.kind,
            AzaJsonNormalizationKind::First(_) | AzaJsonNormalizationKind::Collect { .. }
        );
        if !delegates && !source_paths.same(first.at, &output_paths, task.at) {
            changes.push(AzaJsonNormalizationChange {
                path: output_paths.path(task.at),
                sources: vec![source_paths.path(first.at)],
                kind: AzaJsonNormalizationChangeKind::Select,
                json: None,
            });
        }
        if let (AzaJsonNormalizationKind::Convert(steps), Some(value)) =
            (task.rule.kind, first.value.clone())
        {
            conversion::apply(
                &task,
                first,
                &value,
                steps,
                &completion,
                &source_paths,
                conversion::Output {
                    slots: &mut slots,
                    pending: &mut pending,
                    changes: &mut changes,
                    paths: &output_paths,
                },
            );
            continue;
        }
        if first.value.is_none() || task.rule.kind.is_value() {
            if first.completion.is_some() {
                completion.append(first.completion, &output_paths.path(task.at), &mut pending);
            }
            slots[task.slot] = first
                .value
                .map_or(Slot::Missing, |value| Slot::Value(value.detach()));
            continue;
        }
        let identity = (
            core::ptr::from_ref(task.rule) as usize,
            // A leaf has no identity; 0 cannot collide wrongly, because a leaf frame has no children,
            // so no nested frame can meet it while it is active.
            first
                .value
                .as_ref()
                .and_then(AzaJson::identity)
                .unwrap_or(0),
        );
        if !active.insert(identity) {
            if first.completion.is_some() {
                completion.append(first.completion, &output_paths.path(task.at), &mut pending);
            }
            slots[task.slot] = first
                .value
                .map_or(Slot::Missing, |value| Slot::Preserved(value.detach()));
            changes.push(AzaJsonNormalizationChange {
                path: output_paths.path(task.at),
                sources: vec![source_paths.path(first.at)],
                kind: AzaJsonNormalizationChangeKind::RuleCycle,
                json: None,
            });
            continue;
        }
        if let AzaJsonNormalizationKind::First(rules)
        | AzaJsonNormalizationKind::Collect { rules, .. } = task.rule.kind
        {
            let collect = if let AzaJsonNormalizationKind::Collect { convert, .. } = task.rule.kind
            {
                Some(choices::Collection::new(
                    convert,
                    output_paths.path(task.at),
                    sources
                        .iter()
                        .map(|source| source_paths.path(source.at))
                        .collect(),
                    sources.iter().any(|source| source.completion.is_some()),
                ))
            } else {
                None
            };
            tasks.push(Task::Choices(Box::new(choices::Choices::new(
                task,
                sources,
                rules,
                identity,
                pending.len(),
                collect,
            ))));
            continue;
        }
        let array = matches!(task.rule.kind, AzaJsonNormalizationKind::Items(_));
        let fits = |source: &Source<'_>| {
            matches!(
                (array, &source.value),
                (true, Some(AzaJson::Array(_))) | (false, Some(AzaJson::Object(_)))
            )
        };
        let fitting = fits(&first);
        let bases: Vec<_> = if fitting {
            sources
                .iter()
                .filter(|source| fits(source))
                .cloned()
                .collect()
        } else {
            vec![first.clone()]
        };
        if bases.len() > 1 {
            changes.push(AzaJsonNormalizationChange {
                path: output_paths.path(task.at),
                sources: bases
                    .iter()
                    .map(|source| source_paths.path(source.at))
                    .collect(),
                kind: AzaJsonNormalizationChangeKind::Merge,
                json: None,
            });
        }
        if bases.iter().any(|source| source.completion.is_some()) {
            pending.push(AzaJsonNormalizationPending {
                path: output_paths.path(task.at),
                state: AzaJsonNormalizationState::Open,
            });
        }
        let pending_start = pending.len();
        let mut children = Vec::new();
        let mut enter = Vec::new();
        match task.rule.kind {
            AzaJsonNormalizationKind::Fields(fields) => {
                // Resolve replacements before execution: an overwritten rule must contribute
                // neither a value nor pending metadata to the surviving field.
                let mut positions = BTreeMap::new();
                for field in fields {
                    if let Some(index) = positions.get(&field.name).copied() {
                        if let Task::Enter(task) = &mut enter[index] {
                            task.rule = field.rule;
                        }
                        continue;
                    }
                    positions.insert(&field.name, enter.len());
                    let step = AzaJsonPathStep::Key(field.name.clone().into_owned());
                    let at = output_paths.child(task.at, &step);
                    let slot = slots.len();
                    slots.push(Slot::Missing);
                    enter.push(Task::Enter(Enter {
                        rule: field.rule,
                        bases: bases.clone(),
                        default: Some(step.clone()),
                        at,
                        slot,
                    }));
                    children.push((step, slot));
                }
            }
            AzaJsonNormalizationKind::Items(item) if fitting => {
                let mut indices = BTreeSet::new();
                for source in &bases {
                    if let Some(AzaJson::Array(values)) = source.value {
                        indices.extend(0..values.len());
                    }
                    indices.extend(completion.indices(source.completion));
                }
                for index in indices {
                    let step = AzaJsonPathStep::Index(index);
                    let at = output_paths.child(task.at, &step);
                    let slot = slots.len();
                    slots.push(Slot::Missing);
                    let selected = bases
                        .iter()
                        .map(|source| {
                            descend(source.clone(), &step, &completion, &mut source_paths)
                        })
                        .filter(|source| source.value.is_some() || source.completion.is_some())
                        .collect();
                    enter.push(Task::Enter(Enter {
                        rule: item,
                        bases: selected,
                        default: None,
                        at,
                        slot,
                    }));
                    children.push((step, slot));
                }
            }
            _ => {}
        }
        tasks.push(Task::Finish(Finish {
            slot: task.slot,
            at: task.at,
            children,
            array,
            fits: fitting,
            fallback: first,
            active: identity,
            pending_start,
        }));
        tasks.extend(enter.into_iter().rev());
    }
    AzaJsonNormalized {
        value: slots[0].take().into_value(),
        pending,
        changes,
        source_cut: reading.cut.cloned(),
    }
}
