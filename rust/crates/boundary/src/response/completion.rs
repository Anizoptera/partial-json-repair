//! Completion belongs to recovered data even when report collection is disabled.

use alloc::vec::Vec;
use partial_json_repair::{AzaJsonCompletion, AzaJsonRecovery};

use super::{position, source_path, text, usize_field};

pub(super) fn completion(input: &AzaJsonCompletion, out: &mut Vec<u8>) {
    // A cut determines incompleteness; a second boolean could contradict it.
    out.push(u8::from(input.cut.is_some()));
    if let Some(cut) = &input.cut {
        text(cut.kind.as_str(), out);
        source_path(&cut.path, out);
        out.push(u8::from(cut.text.is_some()));
        if let Some(spelling) = &cut.text {
            text(spelling, out);
        }
    }
    usize_field(input.limited.len(), out);
    for limit in &input.limited {
        text(limit.kind.as_str(), out);
        source_path(&limit.path, out);
        position(&limit.at, out);
    }
}

pub(super) fn recovery<T>(
    input: Option<&AzaJsonRecovery<T>>,
    out: &mut Vec<u8>,
    encode: fn(&T, &mut Vec<u8>),
) {
    out.push(u8::from(input.is_some()));
    if let Some(input) = input {
        encode(&input.value, out);
        completion(&input.completion, out);
    }
}
