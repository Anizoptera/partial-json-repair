//! Original spelling must cross the boundary without acquiring decoded-fragment fields.

use alloc::vec::Vec;
use partial_json_repair::{
    AzaJsonScalarKind, AzaJsonSourceFragment, AzaJsonSourceFragmentStreamItem, AzaJsonStreamEvent,
};

use super::{
    collection, encode_failed, position, selected_failure, source_path, stream_summary, string,
    success_report, usize_field,
};
use crate::{FRAGMENT_DATA, SOURCE_FRAGMENT_END, SOURCE_FRAGMENT_START};

type Item<'a> = AzaJsonSourceFragmentStreamItem<'a>;

pub(crate) fn many<'a>(items: impl Iterator<Item = Item<'a>>) -> Vec<u8> {
    collection(items, item, None)
}

pub(crate) fn events<'a>(items: impl Iterator<Item = AzaJsonStreamEvent<Item<'a>>>) -> Vec<u8> {
    collection(
        items,
        |event, out| match event {
            AzaJsonStreamEvent::Item(input) => item(input, out),
            AzaJsonStreamEvent::Summary(summary) => stream_summary(summary, out),
        },
        None,
    )
}

fn item(input: &Item<'_>, out: &mut Vec<u8>) {
    match input {
        Ok(success) => {
            match &success.value {
                AzaJsonSourceFragment::Start {
                    id,
                    value_index,
                    path,
                    selectors,
                } => {
                    out.push(SOURCE_FRAGMENT_START);
                    usize_field(*id, out);
                    usize_field(*value_index, out);
                    source_path(path, out);
                    usize_field(selectors.len(), out);
                    for selector in selectors {
                        usize_field(*selector, out);
                    }
                }
                AzaJsonSourceFragment::Data { id, text } => {
                    out.push(FRAGMENT_DATA);
                    usize_field(*id, out);
                    string(text.lend(), out);
                }
                AzaJsonSourceFragment::End {
                    id,
                    span,
                    complete,
                    scalar,
                } => {
                    out.push(SOURCE_FRAGMENT_END);
                    usize_field(*id, out);
                    position(&span.start, out);
                    position(&span.end, out);
                    out.push(u8::from(*complete));
                    out.push(match scalar {
                        None => 0,
                        Some(AzaJsonScalarKind::String) => 1,
                        Some(AzaJsonScalarKind::Number) => 2,
                        Some(AzaJsonScalarKind::Literal) => 3,
                    });
                }
            }
            success_report(success, out);
        }
        Err(failed) => encode_failed(failed, out, selected_failure),
    }
}
