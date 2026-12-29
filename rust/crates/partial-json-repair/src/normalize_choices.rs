//! Execute alternatives and collections with shared ownership, issues and canonical completion.

use super::super::normalize_source::Source;
use super::super::normalize_types::*;
use super::{Enter, Slot, Task};
use crate::{AzaJson, AzaJsonDocument, AzaJsonPathStep, AzaJsonSourcePath};
use alloc::boxed::Box;
use alloc::collections::BTreeSet;
use alloc::vec::Vec;

// Only choices need this captured state; boxing keeps ordinary field tasks small.
pub(super) struct Choices<'a> {
    task: Enter<'a>,
    rules: &'a [AzaJsonNormalizationRule<'a>],
    next: usize,
    child: Option<usize>,
    start: usize,
    fallback: Option<(Slot, Vec<AzaJsonNormalizationPending>)>,
    deferred: Vec<AzaJsonNormalizationPending>,
    active: (usize, usize),
    collect: Option<Collection<'a>>,
}

// Collection-only ownership stays off ordinary fields and alternative branches.
pub(super) struct Collection<'a> {
    steps: &'a [AzaJsonNormalizationConversion<'a>],
    path: AzaJsonSourcePath<'static>,
    sources: Vec<AzaJsonSourcePath<'static>>,
    growing: bool,
    values: Vec<AzaJsonDocument<'static>>,
}

impl<'a> Collection<'a> {
    pub(super) fn new(
        steps: &'a [AzaJsonNormalizationConversion<'a>],
        path: AzaJsonSourcePath<'static>,
        sources: Vec<AzaJsonSourcePath<'static>>,
        growing: bool,
    ) -> Self {
        Self {
            steps,
            path,
            sources,
            growing,
            values: Vec::new(),
        }
    }

    fn finish(
        self,
        collected_pending: &mut Vec<AzaJsonNormalizationPending>,
        pending: &mut Vec<AzaJsonNormalizationPending>,
        changes: &mut Vec<AzaJsonNormalizationChange>,
    ) -> Slot {
        use super::super::normalize_convert::CompletionShape;
        let growing = self.growing || !collected_pending.is_empty();
        let mut shape = CompletionShape::Source;
        let mut decoded_pending = false;
        let source = AzaJsonDocument::array_of(self.values);
        // Only accepted contributors reach arithmetic; an unfinished rejected token
        // cannot poison a useful partial mean or acquire a fabricated array position.
        let slot = if self.steps.is_empty() {
            Slot::Value(source)
        } else {
            use super::super::normalize_convert::{Converted, InputCompletion};
            let input_completion = if collected_pending.is_empty() {
                InputCompletion::Complete
            } else {
                InputCompletion::ContributorsOpen
            };
            let converted = super::super::normalize_convert::convert(
                &source.root(),
                self.steps,
                input_completion,
            );
            if matches!(converted, Ok(Converted::Withheld)) {
                pending.push(AzaJsonNormalizationPending {
                    path: self.path,
                    state: AzaJsonNormalizationState::Withheld,
                });
                return Slot::Missing;
            }
            let kind = match &converted {
                Ok(Converted::JsonFailed { .. }) => {
                    AzaJsonNormalizationChangeKind::ConversionFailed(
                        AzaJsonNormalizationConversionFailure::Json,
                    )
                }
                Ok(_) => AzaJsonNormalizationChangeKind::Convert,
                Err(reason) => AzaJsonNormalizationChangeKind::ConversionFailed(*reason),
            };
            let (slot, json) = match converted {
                Ok(Converted::Value {
                    value,
                    completion,
                    json,
                }) => {
                    shape = completion;
                    decoded_pending = super::super::normalize_completion::append_decoded(
                        &json,
                        &self.path,
                        &value.root(),
                        shape,
                        pending,
                    );
                    (Slot::Value(value), json)
                }
                Ok(Converted::JsonFailed { value, json }) => {
                    if let Some(value) = &value {
                        decoded_pending = super::super::normalize_completion::append_decoded(
                            &json,
                            &self.path,
                            &value.root(),
                            shape,
                            pending,
                        );
                    }
                    (Slot::Preserved(value.unwrap_or(source)), json)
                }
                Ok(Converted::Withheld) => (Slot::Missing, Vec::new()),
                Err(_) => (Slot::Preserved(source), Vec::new()),
            };
            changes.push(AzaJsonNormalizationChange {
                path: self.path.clone(),
                sources: self.sources,
                kind,
                json: (!json.is_empty()).then(|| Box::new(json)),
            });
            slot
        };
        // Decoded completion uses its own path space, never collected contributor indexes.
        if let (false, CompletionShape::Split { prefix_stable }, Slot::Value(parts)) =
            (decoded_pending, shape, &slot)
            && let AzaJson::Array(parts) = parts.root()
        {
            if growing {
                super::super::normalize_completion::append_split_parts(
                    &self.path,
                    parts.len(),
                    prefix_stable,
                    pending,
                );
            }
        } else if !decoded_pending
            && match &slot {
                Slot::Value(value) => matches!(value.root(), AzaJson::Array(_)),
                Slot::Preserved(_) => true,
                Slot::Missing => false,
            }
        {
            pending.append(collected_pending);
        }
        if growing {
            pending.push(AzaJsonNormalizationPending {
                path: self.path,
                state: AzaJsonNormalizationState::Open,
            });
        }
        slot
    }
}

impl<'a> Choices<'a> {
    pub(super) fn new(
        mut task: Enter<'a>,
        sources: Vec<Source<'a>>,
        rules: &'a [AzaJsonNormalizationRule<'a>],
        active: (usize, usize),
        start: usize,
        collect: Option<Collection<'a>>,
    ) -> Self {
        // A choice without its own selector keeps the field default on its child branches.
        // An explicit selector establishes a new current container instead.
        if task.rule.from.is_some() {
            task.default = None;
        }
        task.bases = sources;
        Self {
            task,
            rules,
            next: 0,
            child: None,
            start,
            fallback: None,
            deferred: Vec::new(),
            active,
            collect,
        }
    }

    pub(super) fn resume(
        mut self: Box<Self>,
        tasks: &mut Vec<Task<'a>>,
        slots: &mut Vec<Slot>,
        pending: &mut Vec<AzaJsonNormalizationPending>,
        active: &mut BTreeSet<(usize, usize)>,
        changes: &mut Vec<AzaJsonNormalizationChange>,
    ) {
        if let Some(slot) = self.child.take() {
            let branch_pending = pending.split_off(self.start);
            if let Some(collect) = &mut self.collect {
                if let Slot::Value(value) = slots[slot].take() {
                    for mut entry in branch_pending {
                        entry.path.insert(
                            collect.path.len(),
                            AzaJsonPathStep::Index(collect.values.len()),
                        );
                        self.deferred.push(entry);
                    }
                    collect.values.push(value);
                }
            } else {
                match slots[slot].take() {
                    Slot::Value(value) => {
                        slots[self.task.slot] = Slot::Value(value);
                        pending.extend(branch_pending);
                        active.remove(&self.active);
                        return;
                    }
                    preserved @ Slot::Preserved(_) if self.fallback.is_none() => {
                        self.fallback = Some((preserved, branch_pending));
                    }
                    Slot::Missing => self.deferred.extend(branch_pending),
                    Slot::Preserved(_) => {}
                }
            }
        }
        let Some(rule) = self.rules.get(self.next) else {
            if let Some(collect) = self.collect.take() {
                slots[self.task.slot] = collect.finish(&mut self.deferred, pending, changes);
                active.remove(&self.active);
                return;
            }
            if let Some((value, paths)) = self.fallback.take() {
                slots[self.task.slot] = value;
                pending.extend(paths);
            } else {
                pending.append(&mut self.deferred);
            }
            active.remove(&self.active);
            return;
        };
        self.next += 1;
        let slot = slots.len();
        slots.push(Slot::Missing);
        self.child = Some(slot);
        let child = Enter {
            rule,
            bases: self.task.bases.clone(),
            default: self.task.default.clone(),
            at: self.task.at,
            slot,
        };
        tasks.push(Task::Choices(self));
        tasks.push(Task::Enter(child));
    }
}
