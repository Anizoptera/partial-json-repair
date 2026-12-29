//! Publish one conversion result with canonical completion and preserved failed source data.

use super::super::normalize_completion::Completion;
use super::super::normalize_source::{Source, Trails};
use super::super::normalize_types::*;
use super::{Enter, Slot};
use crate::AzaJson;
use alloc::vec;
use alloc::vec::Vec;

pub(super) struct Output<'a> {
    pub(super) slots: &'a mut [Slot],
    pub(super) pending: &'a mut Vec<AzaJsonNormalizationPending>,
    pub(super) changes: &'a mut Vec<AzaJsonNormalizationChange>,
    pub(super) paths: &'a Trails,
}

pub(super) fn apply(
    task: &Enter<'_>,
    first: Source<'_>,
    value: &AzaJson<'_>,
    steps: &[AzaJsonNormalizationConversion<'_>],
    completion: &Completion,
    source_paths: &Trails,
    output: Output<'_>,
) {
    // Conversion execution owns no output paths; this boundary owns publication and preservation.
    let Output {
        slots,
        pending,
        changes,
        paths: output_paths,
    } = output;
    use super::super::normalize_convert::{Converted, InputCompletion};
    let input_completion = if first.completion.is_some() {
        InputCompletion::SourceOpen
    } else {
        InputCompletion::Complete
    };
    let converted = super::super::normalize_convert::convert(value, steps, input_completion);
    if matches!(converted, Ok(Converted::Withheld)) {
        pending.push(AzaJsonNormalizationPending {
            path: output_paths.path(task.at),
            state: AzaJsonNormalizationState::Withheld,
        });
        return;
    }
    let kind = match &converted {
        Ok(Converted::JsonFailed { .. }) => AzaJsonNormalizationChangeKind::ConversionFailed(
            AzaJsonNormalizationConversionFailure::Json,
        ),
        Ok(_) => AzaJsonNormalizationChangeKind::Convert,
        Err(reason) => AzaJsonNormalizationChangeKind::ConversionFailed(*reason),
    };
    let mut decoded_pending = false;
    if let Ok(Converted::Value {
        value,
        completion: shape,
        json,
    }) = &converted
    {
        decoded_pending = super::super::normalize_completion::append_decoded(
            json,
            &output_paths.path(task.at),
            &value.root(),
            *shape,
            pending,
        );
    } else if let Ok(Converted::JsonFailed {
        value: Some(value),
        json,
    }) = &converted
    {
        decoded_pending = super::super::normalize_completion::append_decoded(
            json,
            &output_paths.path(task.at),
            &value.root(),
            super::super::normalize_convert::CompletionShape::Source,
            pending,
        );
    }
    if !decoded_pending && first.completion.is_some() {
        match &converted {
            Ok(Converted::Value {
                value,
                completion: shape,
                ..
            }) => completion.append_converted(
                first.completion,
                &output_paths.path(task.at),
                &value.root(),
                *shape,
                pending,
            ),
            _ => completion.append(first.completion, &output_paths.path(task.at), pending),
        }
    }
    if decoded_pending && first.completion.is_some() {
        let path = output_paths.path(task.at);
        if !pending.iter().any(|entry| entry.path == path) {
            pending.push(AzaJsonNormalizationPending {
                path,
                state: AzaJsonNormalizationState::Open,
            });
        }
    }
    let (slot, json) = match converted {
        Ok(Converted::Value { value, json, .. }) => (Slot::Value(value), json),
        Ok(Converted::JsonFailed {
            value: recovered,
            json,
        }) => (
            Slot::Preserved(recovered.unwrap_or_else(|| value.clone().detach())),
            json,
        ),
        Ok(Converted::Withheld) => (Slot::Missing, Vec::new()),
        Err(_) => (Slot::Preserved(value.clone().detach()), Vec::new()),
    };
    if !steps.is_empty() {
        changes.push(AzaJsonNormalizationChange {
            path: output_paths.path(task.at),
            sources: vec![source_paths.path(first.at)],
            kind,
            json: (!json.is_empty()).then(|| alloc::boxed::Box::new(json)),
        });
    }
    slots[task.slot] = slot;
}
