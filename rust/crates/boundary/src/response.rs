//! Typed response serialization for every native and WebAssembly boundary.

mod completion;
pub(crate) mod source_fragment;
mod value;

use completion::{completion, recovery};
use partial_json_repair::AzaJsonDocument;
use value::encode as value;

/// Encodes a recovered value by its root; every verb hands values out as documents.
fn document(input: &partial_json_repair::AzaJsonDocument<'_>, out: &mut Vec<u8>) {
    value(input.root(), out);
}

use alloc::vec::Vec;
use partial_json_repair::AzaJsonScope;
use partial_json_repair::boundary::Stopped;
use partial_json_repair::{
    AzaJson, AzaJsonDiagnostics, AzaJsonFailed, AzaJsonFragment, AzaJsonFragmentStreamItem,
    AzaJsonMatch, AzaJsonOutcome, AzaJsonParseError, AzaJsonParseFailure, AzaJsonPathStep,
    AzaJsonPosition, AzaJsonRepair, AzaJsonResource, AzaJsonScalarKind, AzaJsonSelectedSnapshot,
    AzaJsonSpan, AzaJsonStreamEvent, AzaJsonStreamSummary, AzaJsonString, AzaJsonSuccess,
    AzaJsonText, AzaJsonUnit, AzaJsonViewFailure, AzaJsonViewResult, AzaJsonViewSnapshot,
};

use super::{
    ABORTED, FRAGMENT_DATA, FRAGMENT_END, FRAGMENT_START, INVALID_BOUNDARY, INVALID_OPTIONS,
    LIMIT_REACHED, MANY, NO_JSON, NO_MATCH, NON_SCALAR_SELECTION, POLICY_REFUSED, SNAPSHOT,
    SNAPSHOT_NONE, SPAN, STREAM_CLOSED, SUCCESS, SUMMARY, VERSION,
};

pub(crate) fn aborted(input: &Stopped<'_>, out: &mut Vec<u8>) {
    out.push(ABORTED);
    match &input.matches {
        Some(matches) => optional_with(Some(matches), out, |items, out| matched_values(items, out)),
        None => optional_value(input.recovered.as_ref().map(AzaJsonDocument::root), out),
    }
    if let Some(input) = &input.completion {
        completion(input, out);
    }
    report(input.diagnostics.as_deref(), out);
}

pub(crate) struct Collection {
    out: Vec<u8>,
    count: u64,
}

impl Collection {
    pub(crate) fn new() -> Self {
        let mut out = alloc::vec![VERSION, MANY];
        usize_field(0, &mut out);
        Self { out, count: 0 }
    }

    pub(crate) fn push<T>(&mut self, item: &T, encode: impl FnOnce(&T, &mut Vec<u8>)) {
        encode(item, &mut self.out);
        self.count = self.count.saturating_add(1);
    }

    pub(crate) fn stop(&mut self, stopped: &Stopped<'_>) {
        aborted(stopped, &mut self.out);
        self.count = self.count.saturating_add(1);
    }

    pub(crate) fn finish(mut self) -> Vec<u8> {
        self.out[2..10].copy_from_slice(&self.count.to_le_bytes());
        self.out
    }
}

pub(crate) fn many<'a>(
    items: impl Iterator<Item = AzaJsonOutcome<'a, AzaJsonDocument<'a>, AzaJsonParseFailure<'a>>>,
) -> Vec<u8> {
    collection(items, outcome, None)
}

/// Returns the terminal stream failure for a released but still reachable host object.
#[must_use]
pub fn closed_stream() -> Vec<u8> {
    let mut output = many(core::iter::once(Err(alloc::boxed::Box::new(
        AzaJsonFailed {
            failure: AzaJsonParseFailure::StreamClosed,
            diagnostics: None,
        },
    ))));
    output[1] |= 0x80;
    output
}

pub(crate) fn selected_many<'a>(
    items: impl Iterator<
        Item = AzaJsonOutcome<
            'a,
            AzaJsonMatch<'a, AzaJsonDocument<'a>>,
            AzaJsonParseFailure<'a, Vec<AzaJsonMatch<'a, AzaJsonDocument<'a>>>>,
        >,
    >,
) -> Vec<u8> {
    collection(items, selected_item, None)
}

fn collection<T>(
    items: impl Iterator<Item = T>,
    encode: impl Fn(&T, &mut Vec<u8>),
    stopped: Option<&Stopped<'_>>,
) -> Vec<u8> {
    let mut out = Collection::new();
    for item in items {
        out.push(&item, &encode);
    }
    if let Some(stopped) = stopped {
        out.stop(stopped);
    }
    out.finish()
}

pub(crate) fn many_events<'a>(
    items: impl Iterator<
        Item = AzaJsonStreamEvent<AzaJsonOutcome<'a, AzaJsonDocument<'a>, AzaJsonParseFailure<'a>>>,
    >,
) -> Vec<u8> {
    collection(
        items,
        |item, out| match item {
            AzaJsonStreamEvent::Item(item) => outcome(item, out),
            AzaJsonStreamEvent::Summary(summary) => stream_summary(summary, out),
        },
        None,
    )
}

pub(crate) fn selected_events<'a>(
    items: impl Iterator<
        Item = AzaJsonStreamEvent<
            AzaJsonOutcome<
                'a,
                AzaJsonMatch<'a, AzaJsonDocument<'a>>,
                AzaJsonParseFailure<'a, Vec<AzaJsonMatch<'a, AzaJsonDocument<'a>>>>,
            >,
        >,
    >,
) -> Vec<u8> {
    collection(
        items,
        |item, out| match item {
            AzaJsonStreamEvent::Item(item) => selected_item(item, out),
            AzaJsonStreamEvent::Summary(summary) => stream_summary(summary, out),
        },
        None,
    )
}

pub(crate) fn fragment_many<'a>(
    items: impl Iterator<Item = AzaJsonFragmentStreamItem<'a>>,
) -> Vec<u8> {
    collection(items, fragment_item, None)
}

pub(crate) fn fragment_events<'a>(
    items: impl Iterator<Item = AzaJsonStreamEvent<AzaJsonFragmentStreamItem<'a>>>,
) -> Vec<u8> {
    collection(
        items,
        |item, out| match item {
            AzaJsonStreamEvent::Item(item) => fragment_item(item, out),
            AzaJsonStreamEvent::Summary(summary) => stream_summary(summary, out),
        },
        None,
    )
}

fn stream_summary(input: &AzaJsonStreamSummary, out: &mut Vec<u8>) {
    out.extend([SUMMARY, u8::from(input.complete)]);
    usize_field(input.roots, out);
    usize_field(input.matches, out);
    usize_field(input.unmatched.len(), out);
    for selector in &input.unmatched {
        usize_field(*selector, out);
    }
}

pub(crate) fn summary(input: &AzaJsonStreamSummary) -> Vec<u8> {
    let mut out = alloc::vec![VERSION, MANY];
    usize_field(1, &mut out);
    stream_summary(input, &mut out);
    out
}

pub(crate) fn snapshot(input: AzaJsonViewResult<'_>) -> Vec<u8> {
    view_response(
        input,
        |view: &AzaJsonViewSnapshot<'_>, out: &mut Vec<u8>| document(view.document(), out),
        |view| (view.value_index, view.completion()),
    )
}

pub(crate) fn selected_snapshot(
    input: Result<
        Option<&AzaJsonSelectedSnapshot>,
        AzaJsonViewFailure<'_, &AzaJsonSelectedSnapshot>,
    >,
) -> Vec<u8> {
    view_response(
        input,
        |held: &&AzaJsonSelectedSnapshot, out: &mut Vec<u8>| matched_values(&held.value, out),
        |held| (held.value_index, &held.completion),
    )
}

/// A view, or the failure around one. `value` writes what it shows, `rest` tells its index and
/// completion.
fn view_response<S>(
    input: Result<Option<S>, AzaJsonViewFailure<'_, S>>,
    value: impl Fn(&S, &mut Vec<u8>),
    rest: impl Fn(&S) -> (usize, &partial_json_repair::AzaJsonCompletion),
) -> Vec<u8> {
    let mut out = alloc::vec![VERSION];
    match input {
        Ok(None) => out.push(SNAPSHOT_NONE),
        Ok(Some(input)) => {
            out.push(SNAPSHOT);
            value(&input, &mut out);
            let (index, completed) = rest(&input);
            usize_field(index, &mut out);
            completion(completed, &mut out);
        }
        Err(input) => {
            view_failure(input.failure, &mut out);
            out.push(u8::from(input.recovered.is_some()));
            if let Some(recovered) = &input.recovered {
                value(recovered, &mut out);
                completion(rest(recovered).1, &mut out);
            }
            out.push(0);
        }
    }
    out
}

fn view_failure(input: &AzaJsonParseFailure<'_, ()>, out: &mut Vec<u8>) {
    match input {
        AzaJsonParseFailure::LimitReached {
            resource,
            limit,
            at,
            ..
        } => {
            out.extend([LIMIT_REACHED, resource_tag(*resource)]);
            usize_field(*limit, out);
            out.push(u8::from(at.is_some()));
            if let Some(at) = at {
                position(at, out);
            }
        }
        AzaJsonParseFailure::PolicyRefused { issue, .. } => {
            out.push(POLICY_REFUSED);
            parse_error(issue, out);
        }
        _ => unreachable!("views retain only stopped or refused failures"),
    }
}

fn fragment_item(input: &AzaJsonFragmentStreamItem<'_>, out: &mut Vec<u8>) {
    match input {
        Ok(success) => {
            fragment(&success.value, out);
            success_report(success, out);
        }
        Err(failed) => encode_failed(failed, out, selected_failure),
    }
}

fn fragment(input: &AzaJsonFragment<'_>, out: &mut Vec<u8>) {
    match input {
        AzaJsonFragment::Start {
            id,
            value_index,
            path,
            selectors,
            scalar,
        } => {
            out.push(FRAGMENT_START);
            usize_field(*id, out);
            usize_field(*value_index, out);
            source_path(path, out);
            usize_field(selectors.len(), out);
            for selector in selectors {
                usize_field(*selector, out);
            }
            out.push(match scalar {
                AzaJsonScalarKind::String => 0,
                AzaJsonScalarKind::Number => 1,
                AzaJsonScalarKind::Literal => 2,
            });
        }
        AzaJsonFragment::Data { id, text: data } => {
            out.push(FRAGMENT_DATA);
            usize_field(*id, out);
            string(data.lend(), out);
        }
        AzaJsonFragment::End {
            id, span, complete, ..
        } => {
            out.push(FRAGMENT_END);
            usize_field(*id, out);
            position(&span.start, out);
            position(&span.end, out);
            out.push(u8::from(*complete));
        }
    }
}

pub(crate) fn outcome(
    input: &AzaJsonOutcome<'_, AzaJsonDocument<'_>, AzaJsonParseFailure<'_>>,
    out: &mut Vec<u8>,
) {
    match input {
        Ok(success) => {
            out.push(SUCCESS);
            value(success.value.root(), out);
            success_report(success, out);
        }
        Err(failed) => encode_failed(failed, out, failure),
    }
}

pub(crate) fn repair_outcome(
    input: &AzaJsonOutcome<'_, AzaJsonString<'_>, AzaJsonParseFailure<'_>>,
    out: &mut Vec<u8>,
) {
    match input {
        Ok(success) => {
            out.push(SUCCESS);
            string(success.value.lend(), out);
            success_report(success, out);
        }
        Err(failed) => encode_failed(failed, out, failure),
    }
}

pub(crate) fn selected_outcome(
    input: &AzaJsonOutcome<
        '_,
        Vec<AzaJsonMatch<'_, AzaJsonDocument<'_>>>,
        AzaJsonParseFailure<'_, Vec<AzaJsonMatch<'_, AzaJsonDocument<'_>>>>,
    >,
    out: &mut Vec<u8>,
) {
    match input {
        Ok(success) => encode_success(success, out, |items, out| matches(items, out, document)),
        Err(failed) => encode_failed(failed, out, selected_failure),
    }
}

pub(crate) fn selected_repair_outcome(
    input: &AzaJsonOutcome<
        '_,
        Vec<AzaJsonMatch<'_, AzaJsonString<'_>>>,
        AzaJsonParseFailure<'_, Vec<AzaJsonMatch<'_, AzaJsonDocument<'_>>>>,
    >,
    out: &mut Vec<u8>,
) {
    match input {
        Ok(success) => encode_success(success, out, |items, out| {
            matches(items, out, |text, out| string(text.lend(), out))
        }),
        Err(failed) => encode_failed(failed, out, selected_failure),
    }
}

pub(crate) fn selected_span_outcome(
    input: &AzaJsonOutcome<
        '_,
        Vec<AzaJsonMatch<'_, AzaJsonSpan>>,
        AzaJsonParseFailure<'_, Vec<AzaJsonMatch<'_, AzaJsonDocument<'_>>>>,
    >,
    out: &mut Vec<u8>,
) {
    match input {
        Ok(success) => encode_success(success, out, |items, out| matches(items, out, span_value)),
        Err(failed) => encode_failed(failed, out, selected_failure),
    }
}

pub(crate) fn selected_item(
    input: &AzaJsonOutcome<
        '_,
        AzaJsonMatch<'_, AzaJsonDocument<'_>>,
        AzaJsonParseFailure<'_, Vec<AzaJsonMatch<'_, AzaJsonDocument<'_>>>>,
    >,
    out: &mut Vec<u8>,
) {
    match input {
        Ok(success) => {
            out.push(SUCCESS);
            matched(&success.value, out, document);
            success_report(success, out);
        }
        Err(failed) => encode_failed(failed, out, selected_failure),
    }
}

fn matches<T>(items: &[AzaJsonMatch<'_, T>], out: &mut Vec<u8>, encode: fn(&T, &mut Vec<u8>)) {
    out.push(SUCCESS);
    matched_values_with(items, out, encode);
}

fn matched_values(items: &[AzaJsonMatch<'_, AzaJsonDocument<'_>>], out: &mut Vec<u8>) {
    matched_values_with(items, out, document);
}

fn matched_values_with<T>(
    items: &[AzaJsonMatch<'_, T>],
    out: &mut Vec<u8>,
    encode: fn(&T, &mut Vec<u8>),
) {
    out.push(8);
    usize_field(items.len(), out);
    for item in items {
        matched(item, out, encode);
    }
}

fn encode_success<T>(
    input: &AzaJsonSuccess<'_, T>,
    out: &mut Vec<u8>,
    encode: impl FnOnce(&T, &mut Vec<u8>),
) {
    encode(&input.value, out);
    success_report(input, out);
}

fn success_report<T>(input: &AzaJsonSuccess<'_, T>, out: &mut Vec<u8>) {
    out.push(u8::from(input.completion.is_some()));
    if let Some(input) = &input.completion {
        completion(input, out);
    }
    out.push(u8::from(input.more));
    out.push(u8::from(input.span.is_some()));
    if let Some(span) = &input.span {
        position(&span.start, out);
        position(&span.end, out);
    }
    report(input.diagnostics.as_deref(), out);
}

fn encode_failed<F>(input: &AzaJsonFailed<'_, F>, out: &mut Vec<u8>, encode: fn(&F, &mut Vec<u8>)) {
    encode(&input.failure, out);
    report(input.diagnostics.as_deref(), out);
}

fn report(input: Option<&AzaJsonDiagnostics<'_>>, out: &mut Vec<u8>) {
    out.push(u8::from(input.is_some()));
    let Some(input) = input else { return };
    usize_field(input.repairs.len(), out);
    for repair in &input.repairs {
        repair_entry(repair, out);
    }
    usize_field(input.errors.len(), out);
    for error in &input.errors {
        parse_error(error, out);
    }
    usize_field(input.counts.repairs, out);
    usize_field(input.counts.errors, out);
    out.extend([
        u8::from(input.entries_complete),
        u8::from(input.scan_complete),
    ]);
    out.push(match input.scope {
        AzaJsonScope::All => 0,
        AzaJsonScope::Selected => 1,
    });
    out.extend(input.confidence.to_le_bytes());
    usize_field(input.later_values.len(), out);
    for span in &input.later_values {
        position(&span.start, out);
        position(&span.end, out);
    }
}

fn repair_entry(input: &AzaJsonRepair<'_>, out: &mut Vec<u8>) {
    text(input.kind.as_str(), out);
    position(&input.at, out);
    source_path(&input.path, out);
    usize_field(input.value_index, out);
}

fn matched<T>(input: &AzaJsonMatch<'_, T>, out: &mut Vec<u8>, encode: fn(&T, &mut Vec<u8>)) {
    out.push(10);
    encode(&input.value, out);
    source_path(&input.path, out);
    usize_field(input.value_index, out);
    // The wire format has fixed span slots. Spans are opt-in under `locations` (`AzaJsonMatch::span`);
    // the boundary's callers read spans, so its parser must ask for them.
    // An absent span writes empty positions rather than shifting the layout.
    let empty = AzaJsonPosition::new(0, AzaJsonUnit::Byte, None);
    let (start, end) = input
        .span
        .as_ref()
        .map_or((empty, empty), |span| (span.start, span.end));
    position(&start, out);
    position(&end, out);
    usize_field(input.selectors.len(), out);
    for selector in &input.selectors {
        usize_field(*selector, out);
    }
}

fn span_value(input: &AzaJsonSpan, out: &mut Vec<u8>) {
    out.push(11);
    position(&input.start, out);
    position(&input.end, out);
}

pub(crate) fn span_outcome(
    input: &AzaJsonOutcome<'_, AzaJsonSpan, AzaJsonParseFailure<'_>>,
    out: &mut Vec<u8>,
) {
    match input {
        Ok(success) => {
            out.push(SPAN);
            position(&success.value.start, out);
            position(&success.value.end, out);
            success_report(success, out);
        }
        Err(failed) => encode_failed(failed, out, failure),
    }
}

pub(crate) fn invalid(reason: u8) -> Vec<u8> {
    alloc::vec![VERSION, INVALID_BOUNDARY, reason]
}

fn failure(failure: &AzaJsonParseFailure<'_>, out: &mut Vec<u8>) {
    failure_with(failure, out, document);
}

/// A selected verb recovers its own answer, the matches, encoded as its success encodes them.
fn selected_failure(
    failure: &AzaJsonParseFailure<'_, Vec<AzaJsonMatch<'_, AzaJsonDocument<'_>>>>,
    out: &mut Vec<u8>,
) {
    failure_with(failure, out, |items, out| matched_values(items, out));
}

fn failure_with<T>(
    failure: &AzaJsonParseFailure<'_, T>,
    out: &mut Vec<u8>,
    encode: fn(&T, &mut Vec<u8>),
) {
    match failure {
        AzaJsonParseFailure::NoJsonFound => out.push(NO_JSON),
        AzaJsonParseFailure::LimitReached {
            resource,
            limit,
            at,
            recovered,
        } => {
            out.extend([LIMIT_REACHED, resource_tag(*resource)]);
            usize_field(*limit, out);
            out.push(u8::from(at.is_some()));
            if let Some(at) = at {
                position(at, out);
            }
            recovery(recovered.as_ref(), out, encode);
        }
        AzaJsonParseFailure::NoMatch {
            required_keys,
            recovered,
        } => {
            out.push(NO_MATCH);
            usize_field(required_keys.len(), out);
            for key in required_keys {
                string(key.lend(), out);
            }
            recovery(recovered.as_ref(), out, encode);
        }
        AzaJsonParseFailure::StreamClosed => out.push(STREAM_CLOSED),
        AzaJsonParseFailure::InvalidOptions { field, reason } => {
            out.push(INVALID_OPTIONS);
            text(field.as_str(), out);
            text(reason.as_str(), out);
        }
        AzaJsonParseFailure::NonScalarSelection { path } => {
            out.push(NON_SCALAR_SELECTION);
            source_path(path, out);
        }
        AzaJsonParseFailure::PolicyRefused { issue, recovered } => {
            out.push(POLICY_REFUSED);
            parse_error(issue, out);
            recovery(recovered.as_ref(), out, encode);
        }
    }
}

fn optional_with<T>(input: Option<&T>, out: &mut Vec<u8>, encode: fn(&T, &mut Vec<u8>)) {
    out.push(u8::from(input.is_some()));
    if let Some(item) = input {
        encode(item, out);
    }
}

fn optional_value(input: Option<AzaJson<'_>>, out: &mut Vec<u8>) {
    out.push(u8::from(input.is_some()));
    if let Some(value) = input {
        self::value(value, out);
    }
}

fn parse_error(input: &AzaJsonParseError<'_>, out: &mut Vec<u8>) {
    text(input.kind.as_str(), out);
    usize_field(input.value_index, out);
    source_path(&input.path, out);
    position(&input.at, out);
    usize_field(input.line, out);
    usize_field(input.column, out);
    string(input.context.lend(), out);
    out.push(u8::from(input.refused.is_some()));
    if let Some(refused) = input.refused {
        text(refused.as_str(), out);
    }
}

fn source_path(path: &[AzaJsonPathStep<'_>], out: &mut Vec<u8>) {
    usize_field(path.len(), out);
    for segment in path {
        match segment {
            AzaJsonPathStep::Key(key) => {
                out.push(0);
                string(key.lend(), out);
            }
            AzaJsonPathStep::Index(index) => {
                out.push(1);
                usize_field(*index, out);
            }
        }
    }
}

fn resource_tag(resource: AzaJsonResource) -> u8 {
    match resource {
        AzaJsonResource::Errors => 0,
        AzaJsonResource::Buffer => 1,
        AzaJsonResource::Depth => 2,
        AzaJsonResource::Scalar => 3,
        AzaJsonResource::Retained => 4,
    }
}

fn position(input: &AzaJsonPosition, out: &mut Vec<u8>) {
    usize_field(input.offset, out);
    out.push(match input.unit {
        AzaJsonUnit::Utf16 => 0,
        AzaJsonUnit::Byte => 1,
    });
    out.push(u8::from(input.chunk().is_some()));
    if let Some(chunk) = input.chunk() {
        usize_field(chunk, out);
    }
}

fn string(input: AzaJsonText<'_>, out: &mut Vec<u8>) {
    match input {
        AzaJsonText::Text(text) => {
            out.push(6);
            bytes(text.as_bytes(), out);
        }
        // A lone surrogate crosses as UTF-16 units, which the JavaScript receiver stores as they are.
        AzaJsonText::Wtf8(_) => {
            let units: Vec<u16> = input.code_units().collect();
            out.push(7);
            usize_field(units.len(), out);
            for unit in &units {
                out.extend(unit.to_le_bytes());
            }
        }
    }
}

fn text(input: &str, out: &mut Vec<u8>) {
    out.push(6);
    bytes(input.as_bytes(), out);
}

fn bytes(input: &[u8], out: &mut Vec<u8>) {
    usize_field(input.len(), out);
    out.extend(input);
}
fn usize_field(input: usize, out: &mut Vec<u8>) {
    out.extend(u64::try_from(input).unwrap_or(u64::MAX).to_le_bytes());
}
