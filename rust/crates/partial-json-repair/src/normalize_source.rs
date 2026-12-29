//! Select source candidates and share path prefixes without retaining previous readings.

use super::normalize_types::{AzaJsonNormalizationRule, AzaJsonNormalizationSource};
use crate::{AzaJson, AzaJsonPathStep, AzaJsonSourcePath};
use alloc::vec;
use alloc::vec::Vec;

// Trails share parent links; selecting or scheduling a child never copies its ancestor path.
struct Trail {
    parent: Option<usize>,
    step: Option<AzaJsonPathStep<'static>>,
}
pub(super) struct Trails(Vec<Trail>);
impl Trails {
    pub(super) fn new() -> Self {
        Self(vec![Trail {
            parent: None,
            step: None,
        }])
    }
    pub(super) fn child(&mut self, parent: usize, step: &AzaJsonPathStep<'_>) -> usize {
        let at = self.0.len();
        self.0.push(Trail {
            parent: Some(parent),
            step: Some(owned_step(step)),
        });
        at
    }
    /// Whether the trail at `at` spells the same path as `other`'s at `other_at`, compared step
    /// by step without building either path: a change is recorded only where a value moved.
    pub(super) fn same(&self, mut at: usize, other: &Self, mut other_at: usize) -> bool {
        loop {
            let (mine, theirs) = (&self.0[at], &other.0[other_at]);
            match (mine.parent, theirs.parent) {
                (None, None) => return true,
                (Some(parent), Some(other_parent)) if mine.step == theirs.step => {
                    at = parent;
                    other_at = other_parent;
                }
                _ => return false,
            }
        }
    }
    pub(super) fn path(&self, mut at: usize) -> AzaJsonSourcePath<'static> {
        let mut path = Vec::new();
        while let Some(parent) = self.0[at].parent {
            if let Some(step) = &self.0[at].step {
                path.push(step.clone());
            }
            at = parent;
        }
        path.reverse();
        path
    }
}
fn owned_step(step: &AzaJsonPathStep<'_>) -> AzaJsonPathStep<'static> {
    match step {
        AzaJsonPathStep::Key(key) => AzaJsonPathStep::Key(key.clone().into_owned()),
        AzaJsonPathStep::Index(index) => AzaJsonPathStep::Index(*index),
    }
}

#[derive(Clone)]
pub(super) struct Source<'a> {
    pub(super) value: Option<AzaJson<'a>>,
    pub(super) at: usize,
    pub(super) completion: Option<usize>,
}
fn child<'a>(value: Option<AzaJson<'a>>, step: &AzaJsonPathStep<'_>) -> Option<AzaJson<'a>> {
    match (value, step) {
        (Some(AzaJson::Object(object)), AzaJsonPathStep::Key(key)) => object.get(key.clone()),
        (Some(AzaJson::Array(array)), AzaJsonPathStep::Index(index)) => array.get(*index),
        _ => None,
    }
}
pub(super) fn descend<'a>(
    source: Source<'a>,
    step: &AzaJsonPathStep<'_>,
    completion: &super::normalize_completion::Completion,
    paths: &mut Trails,
) -> Source<'a> {
    Source {
        value: child(source.value, step),
        at: paths.child(source.at, step),
        completion: completion.child(source.completion, step),
    }
}
pub(super) fn select<'a>(
    bases: &[Source<'a>],
    rule: &AzaJsonNormalizationRule<'a>,
    default: Option<&AzaJsonPathStep<'static>>,
    root: Source<'a>,
    completion: &super::normalize_completion::Completion,
    paths: &mut Trails,
) -> Vec<Source<'a>> {
    let mut sources = Vec::new();
    for (index, base) in bases.iter().enumerate() {
        if let Some(selections) = rule.from {
            for selection in selections {
                let (mut source, path) = match selection {
                    AzaJsonNormalizationSource::Current(path) => (base.clone(), *path),
                    AzaJsonNormalizationSource::Root(path) if index == 0 => (root.clone(), *path),
                    AzaJsonNormalizationSource::Root(_) => continue,
                };
                for step in path {
                    source = descend(source, step, completion, paths);
                }
                if source.value.is_some() || source.completion.is_some() {
                    sources.push(source.clone());
                }
                if rule.kind.is_value()
                    && source.value.is_some()
                    && !completion.withheld(source.completion)
                {
                    break;
                }
            }
        } else {
            let source = default.map_or_else(
                || base.clone(),
                |step| descend(base.clone(), step, completion, paths),
            );
            if source.value.is_some() || source.completion.is_some() {
                sources.push(source.clone());
            }
        }
        if rule.kind.is_value()
            && sources
                .iter()
                .any(|source| source.value.is_some() && !completion.withheld(source.completion))
        {
            break;
        }
    }
    sources
}
