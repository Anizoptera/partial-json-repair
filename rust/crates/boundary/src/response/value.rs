//! Encode recovered depth without borrowing the host's call stack.

use super::{bytes, string, usize_field};
use alloc::vec::Vec;
use partial_json_repair::{AzaJson, AzaJsonItems, AzaJsonMembers, AzaJsonNumber};

enum Remaining<'v> {
    Array(AzaJsonItems<'v>),
    Object(AzaJsonMembers<'v>),
}

impl<'v> Remaining<'v> {
    fn next(&mut self, out: &mut Vec<u8>) -> Option<AzaJson<'v>> {
        match self {
            Self::Array(items) => items.next(),
            Self::Object(members) => members.next().map(|(key, value)| {
                string(&key, out);
                value
            }),
        }
    }
}

pub(super) fn encode(input: AzaJson<'_>, out: &mut Vec<u8>) {
    // Iterators keep source order with one frame per ancestor, not one reference per sibling.
    // The core accepts caller-selected depths beyond the host stack; transport must retain them.
    let mut frames = Vec::new();
    let mut next = Some(input);
    while let Some(input) = next {
        match input {
            AzaJson::Null => out.push(0),
            AzaJson::Bool(false) => out.push(1),
            AzaJson::Bool(true) => out.push(2),
            AzaJson::Undefined => out.push(3),
            AzaJson::Number(AzaJsonNumber::Double(number)) => {
                out.push(4);
                out.extend(number.to_le_bytes());
            }
            AzaJson::Number(AzaJsonNumber::Exact(text)) => {
                out.push(5);
                bytes(text.as_bytes(), out);
            }
            AzaJson::String(text) => string(&text, out),
            AzaJson::Array(items) => {
                out.push(8);
                usize_field(items.len(), out);
                frames.push(Remaining::Array(items.iter()));
            }
            AzaJson::Object(object) => {
                out.push(9);
                usize_field(object.len(), out);
                frames.push(Remaining::Object(object.members()));
            }
        }
        next = loop {
            let Some(frame) = frames.last_mut() else {
                break None;
            };
            if let Some(value) = frame.next(out) {
                break Some(value);
            }
            frames.pop();
        };
    }
}
