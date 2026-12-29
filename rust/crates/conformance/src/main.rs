//! Replays a recorded contract (`scripts/corpus/record.ts --out`) against this crate and reports every answer that differs.
//!
//! **This is a second PRODUCER for one comparison, never a second harness.** What a case observes is
//! defined once, in `scripts/corpus/observe.ts`; nothing here decides what to look at. The observed
//! SURFACES are read off each recorded row rather than listed here, so a surface added or dropped on
//! the TypeScript side arrives without an edit and cannot silently go unwatched from this side.
//!
//! Run `bun run rust:conform` after recovery changes. A difference names the recorded input,
//! options and surface to investigate; matching rows prove only those observations.
//!
//! **The corpus is read with this crate's OWN parser.** The rows are strict valid JSON, so a crate
//! that cannot read them is a crate that is not finished; the alternative is a second JSON reader
//! living in the harness, which is one more thing that can disagree about the same bytes.
//!
//! Survey mode counts profiles the binding refused separately. They do not reach the parser.
//! Differences are diagnostic. An invalid recording or a panic invalidates the run.

#![forbid(unsafe_code)]

use core::fmt::Write as _;
use core::num::NonZeroUsize;
use core::task::Poll;
use std::collections::{BTreeMap, BTreeSet};
use std::path::PathBuf;
use std::process::ExitCode;

use partial_json_repair::AzaJsonSelectorPath;
use partial_json_repair::{AzaJson, AzaJsonNumber, AzaJsonString};
use partial_json_repair::{
    AzaJsonAsChunk, AzaJsonChunk, AzaJsonEncodingFailure, AzaJsonFragment, AzaJsonOutcome,
    AzaJsonSnapshot, AzaJsonSourceFragment, AzaJsonStreamEvent, AzaJsonStreamParser,
    AzaJsonStringified, AzaJsonStringifyOptions, AzaJsonSuccess, AzaJsonUtf16, canonical_of,
    stringify,
};
use partial_json_repair::{AzaJsonDiagnosticsMode, AzaJsonParser};
use partial_json_repair::{
    AzaJsonPartialNode, AzaJsonPartialState, AzaJsonProgress, AzaJsonUnrecognizedKeyword,
    AzaJsonValues, AzaJsonViewed,
};

mod cooperative;
mod normalize;
mod recovery;
mod selection;
mod summary;

/// The cooperative replay (TypeScript's `async:conform`): each whole-input verb advanced one slice
/// per step, resumed on another native thread or on the current WASI thread. Both keep the same
/// observations and `Send` bounds. A verb whose stepped answer differs from the one-call answer
/// gets a marked value, so the row differs from its recording and names the verb. A macro because
/// the plain and selected parsers share the verb names but not their types.
macro_rules! cooperative {
    ($parser:expr, $input:expr, $out:expr) => {{
        const ONE: NonZeroUsize = NonZeroUsize::MIN;
        fn finish<'a, T, F>(mut progress: AzaJsonProgress<'a, '_, T, F>) -> String
        where
            partial_json_repair::AzaJsonOutcome<'a, T, F>: partial_json_repair::AzaJsonCanonical,
        {
            loop {
                match progress {
                    AzaJsonProgress::Done(outcome) => return canonical_of(&outcome),
                    AzaJsonProgress::Paused(operation) => progress = operation.step(ONE),
                }
            }
        }
        let parser = &$parser;
        let input = $input;
        let parse = parser.operation(input).step(ONE);
        let repair = parser.repair_operation(input).step(ONE);
        let span = parser.span_operation(input).step(ONE);
        let mut many = parser.parse_many(input);
        let first = many.step(ONE);
        let stepped = cooperative::resume(move || {
            let mut items = Vec::new();
            let mut next = first;
            loop {
                match next {
                    Poll::Ready(Some(item)) => items.push(item),
                    Poll::Ready(None) => break,
                    Poll::Pending => {}
                }
                next = many.step(ONE);
            }
            [
                ("parse", finish(parse)),
                ("repair", finish(repair)),
                ("span", finish(span)),
                ("many", canonical_of(&items)),
            ]
        });
        for (verb, answer) in stepped {
            if $out.get(verb) != Some(&answer) {
                $out.insert(verb, format!("#cooperative {answer}"));
            }
        }
    }};
}

/// A member of a parsed object, by name. Linear because a corpus row has a handful of fields and an
/// index would cost more to build than the walk it saves.
fn field<'a>(value: &AzaJson<'a>, name: &str) -> Option<AzaJson<'a>> {
    let AzaJson::Object(object) = value else {
        return None;
    };
    object.get(name)
}

fn text_of<'a>(value: AzaJson<'a>) -> Option<&'a str> {
    match value {
        // Borrowed only: a key that needed unescaping is owned by the value being dropped, and the
        // rows this reads spell their ids and inputs plainly.
        AzaJson::String(AzaJsonString::Text(std::borrow::Cow::Borrowed(text))) => Some(text),
        _ => None,
    }
}

fn owned_text(value: AzaJson<'_>) -> Option<String> {
    match value {
        AzaJson::String(AzaJsonString::Text(text)) => Some(text.to_string()),
        _ => None,
    }
}

fn number_of(value: AzaJson<'_>) -> Option<usize> {
    match value {
        AzaJson::Number(AzaJsonNumber::Double(n)) if n >= 0.0 => Some(n as usize),
        _ => None,
    }
}

fn flag_of(value: AzaJson<'_>) -> Option<bool> {
    match value {
        AzaJson::Bool(b) => Some(b),
        _ => None,
    }
}

/// The options a recorded profile names, as RESOLVED VALUES.
///
/// A row never names a preset: the presets are mostly empty objects, so porting them by name would
/// leave both sides falling through to their own defaults — agreeing on paper while differing in
/// fact. Replay uses the binding's encoded options, including the choices fixed by that binding.
struct Profile {
    options: AzaJsonParser,
    select: Option<Vec<AzaJsonSelectorPath<'static>>>,
    fragments: bool,
    source: bool,
    summary: bool,
    view: bool,
    occurrences: bool,
}

/// One profile as this crate runs it: parser options, selection and occurrences from the wire bytes
/// TypeScript's binding encoder wrote for it (`scripts/rust/conform.ts` writes them beside the
/// contract), decoded by the binding's own decoder, so recorded options reach Rust one way only and
/// no hand mapping can run an option it does not read under Rust's default. Only the stream mode
/// (fragments, source, summary, view) is read from the profile itself: it is a delivery choice the
/// binding also takes per stream (`encodeEngineStreamOptions`), never a parser option.
/// `None` when the binding encoder or decoder refused this profile.
fn profile_from(profile: &AzaJson<'_>, wire: Option<&[u8]>) -> Option<Profile> {
    let (options, select, occurrences) =
        partial_json_repair_boundary::decode_configuration(wire?).ok()?;
    // `true` is decoded delivery; `"source"` the original spelling.
    let source = field(profile, "fragments").and_then(text_of) == Some("source");
    let fragments = source
        || field(profile, "fragments")
            .and_then(flag_of)
            .unwrap_or(false);
    let summary = field(profile, "summary").and_then(flag_of).unwrap_or(false);
    let view = field(profile, "view").and_then(text_of) == Some("owned");
    Some(Profile {
        options,
        select,
        fragments,
        source,
        summary,
        view,
        occurrences,
    })
}

/// Hex as the recorder wrote it: two lowercase digits per byte, unambiguous and needing no library
/// on either side.
fn bytes_from_hex(hex: &str) -> Option<Vec<u8>> {
    if !hex.len().is_multiple_of(2) {
        return None;
    }
    hex.as_bytes()
        .chunks(2)
        .map(|pair| {
            let digit = |b: u8| match b {
                b'0'..=b'9' => Some(b - b'0'),
                b'a'..=b'f' => Some(b - b'a' + 10),
                _ => None,
            };
            Some(digit(pair[0])? * 16 + digit(pair[1])?)
        })
        .collect()
}

/// A summary in the recorder's form (`scripts/corpus/observe.ts` `shapeObservation`): one entry
/// per path in preorder, items first, then keys in UTF-16 order (JavaScript's `<`), types in one
/// fixed order, an items path segment as `null`.
fn shape_observation(shape: &partial_json_repair::AzaJsonShape) -> String {
    use core::fmt::Write as _;
    use partial_json_repair::{AzaJsonLengthRange, AzaJsonShapeNode, AzaJsonShapeType};
    let name = |kind: AzaJsonShapeType| match kind {
        AzaJsonShapeType::Object => "object",
        AzaJsonShapeType::Array => "array",
        AzaJsonShapeType::String => "string",
        AzaJsonShapeType::Number => "number",
        AzaJsonShapeType::Boolean => "boolean",
        AzaJsonShapeType::Null => "null",
        AzaJsonShapeType::Undefined => "undefined",
    };
    let range = |r: Option<AzaJsonLengthRange>| {
        r.map_or_else(|| "null".to_owned(), |r| format!("[{},{}]", r.min, r.max))
    };
    let mut out = format!(
        "{{\"values\":{},\"omitted\":{},\"complete\":{},\"paths\":[",
        shape.values(),
        shape.omitted(),
        shape.is_complete()
    );
    let mut work: Vec<(AzaJsonShapeNode<'_>, Vec<Option<String>>)> =
        vec![(shape.root(), Vec::new())];
    let mut first = true;
    while let Some((node, path)) = work.pop() {
        if !first {
            out.push(',');
        }
        first = false;
        out.push_str("{\"path\":[");
        for (i, step) in path.iter().enumerate() {
            if i > 0 {
                out.push(',');
            }
            out.push_str(step.as_deref().unwrap_or("null"));
        }
        let _ = write!(out, "],\"count\":{},\"types\":[", node.count());
        for (i, (kind, count)) in node.types().enumerate() {
            let _ = write!(
                out,
                "{}[\"{}\",{count}]",
                if i > 0 { "," } else { "" },
                name(kind)
            );
        }
        let _ = write!(
            out,
            // No `stringLength`: Rust counts bytes where TypeScript counts UTF-16 units, so the
            // corpus observation leaves it out on both sides (`scripts/corpus/observe.ts`).
            "],\"arrayLength\":{}}}",
            range(node.array_length())
        );
        let mut keys: Vec<_> = node.keys().collect();
        keys.sort_by(|(x, _), (y, _)| x.code_units().cmp(y.code_units()));
        for (key, child) in keys.into_iter().rev() {
            let mut next = path.clone();
            next.push(Some(canonical_of(&key)));
            work.push((child, next));
        }
        if let Some(items) = node.items() {
            let mut next = path.clone();
            next.push(None);
            work.push((items, next));
        }
    }
    out.push_str("]}");
    out
}

/// What one whole-input row observes, keyed exactly as the recorder keyed it.
///
/// The four verbs are produced together because they share nothing but the input: `repair` is not
/// derivable from `parse` — it splices the source through an edit log kept in parallel with the
/// repairs, never regenerated from them — so a port can get one right and the other wrong.
fn observe(
    input: partial_json_repair::AzaJsonInput<'_>,
    profile: &Profile,
    mut trace: Option<(&str, &mut String)>,
    stringify_bounds: bool,
    schema: Option<AzaJson<'_>>,
    rule: Option<AzaJson<'_>>,
) -> BTreeMap<&'static str, String> {
    let options = &profile.options;
    let mut out = BTreeMap::new();
    if let Some(schema) = schema {
        // What the schema said, and projection on the same input and options as the verbs below.
        // The order of `unrecognized` is unspecified, so the record sorts it (the recorder's
        // `sorted`): pointer, then keyword, in UTF-16 order as JavaScript's `<` compares.
        let sort = |list: &mut Vec<AzaJsonUnrecognizedKeyword>| {
            list.sort_by(|x, y| {
                x.pointer
                    .encode_utf16()
                    .cmp(y.pointer.encode_utf16())
                    .then_with(|| x.keyword.encode_utf16().cmp(y.keyword.encode_utf16()))
            });
        };
        let mut unrecognized = partial_json_repair::unrecognized_of(schema.clone());
        sort(&mut unrecognized);
        out.insert("schema", canonical_of(&unrecognized));
        let mut projected = options.project_with(schema.clone(), input);
        if let Some(found) = match &mut projected {
            Ok(success) => success.diagnostics.as_mut(),
            Err(failed) => failed.diagnostics.as_mut(),
        }
        .and_then(|report| report.schema.as_mut())
        {
            sort(&mut found.unrecognized);
        }
        out.insert("project", canonical_of(&projected));
    }
    if let Some(paths) = profile.select.clone() {
        let selected = selection::configured(options, paths, profile.occurrences);
        out.insert("parse", canonical_of(&selected.parse(input)));
        out.insert("repair", canonical_of(&selected.repair(input)));
        out.insert("span", canonical_of(&selected.find_json_span(input)));
        out.insert(
            "many",
            canonical_of(&selected.parse_many(input).collect::<Vec<_>>()),
        );
        cooperative!(selected, input, out);
    } else {
        let mut read = |parser: &AzaJsonParser, surface: &str| {
            let Some((id, output)) = trace.as_mut() else {
                return parser.parse(input);
            };
            let (result, readers) = parser.trace_parse(input);
            let _ = writeln!(output, "{id} {surface} {}", readers.join(">"));
            result
        };
        let parsed = read(options, "parse");
        if let Ok(success) = &parsed {
            out.insert("stringify", stringify_outcome(success.value.root()));
            if stringify_bounds {
                let size = stringify(success.value.root())
                    .expect("a parsed value has a JSON spelling")
                    .text
                    .encode_utf16()
                    .count();
                // `max_output` must be positive, so a one-unit encoding has no "below" bound
                // (the recorder skips it the same way).
                if size > 1 {
                    out.insert(
                        "stringifyBelow",
                        bounded_stringify(success.value.root(), size - 1),
                    );
                }
                out.insert("stringifyAt", bounded_stringify(success.value.root(), size));
                out.insert(
                    "stringifyAbove",
                    bounded_stringify(success.value.root(), size + 1),
                );
            }
        }
        if let Some(rule) = rule {
            out.insert("normalize", normalize::observe(&rule, &parsed));
        }
        out.insert("shape", shape_observation(&options.shape(input, None)));
        out.insert("parse", canonical_of(&parsed));
        // `parse` serves a report through the old reader (`recover_eligible`), so a profile asking
        // for one never reaches the copy's recovery: this surface runs the same settings with no
        // report and is judged against the recorded `parse` answer minus its report (`compare`).
        // `locations` is cleared too, and `span` cut from the recorded side: corpus profiles that
        // report also set it (`reporting` in `scripts/corpus/record.ts`) and `recover_eligible`
        // declines it, so keeping it routed these rows back to the old reader. A span on the copy
        // is its own unbuilt option; this surface judges the value, completion and refusal. Delete
        // it once `recover_eligible` serves reports and `locations`: `parse` then reaches the copy.
        if options.diagnostics != AzaJsonDiagnosticsMode::Off {
            let bare = AzaJsonParser {
                diagnostics: AzaJsonDiagnosticsMode::Off,
                locations: false,
                ..options.clone()
            };
            out.insert("parseBare", canonical_of(&read(&bare, "parseBare")));
        }
        out.insert("repair", canonical_of(&options.repair(input)));
        out.insert("span", canonical_of(&options.find_json_span(input)));
        out.insert(
            "many",
            canonical_of(&options.parse_many(input).collect::<Vec<_>>()),
        );
        cooperative!(options, input, out);
    }
    out
}

fn bounded_stringify(value: AzaJson<'_>, limit: usize) -> String {
    let options = AzaJsonStringifyOptions {
        max_output: NonZeroUsize::new(limit).expect("the fixture output is longer than one unit"),
        ..AzaJsonStringifyOptions::default()
    };
    stringify_result(options.stringify(value))
}

fn stringify_outcome(value: AzaJson<'_>) -> String {
    stringify_result(stringify(value))
}

fn stringify_result(result: Result<AzaJsonStringified<'_>, AzaJsonEncodingFailure<'_>>) -> String {
    match result {
        Ok(AzaJsonStringified { text, replaced }) => {
            let mut out = format!("{{\"ok\":true,\"value\":{}", canonical_of(&text.as_str()));
            if !replaced.is_empty() {
                // An issue is spelled as the refusal `failFast` would have returned for it.
                let issues: Vec<String> = replaced
                    .into_iter()
                    .map(|issue| {
                        canonical_of(&AzaJsonEncodingFailure::NonJsonValue {
                            value_kind: issue.value_kind,
                            path: issue.path,
                        })
                    })
                    .collect();
                let _ = write!(out, ",\"replaced\":[{}]", issues.join(","));
            }
            out.push('}');
            out
        }
        Err(failure) => format!("{{\"ok\":false,\"failure\":{}}}", canonical_of(&failure)),
    }
}

/// What a stream produced, driven by feeding the row's chunks in order and then ending it.
///
/// `fed` is per-chunk deltas — what THAT chunk completed, never a running total — so it is built
/// one chunk at a time rather than collected: each chunk's items borrow the parser's buffer and
/// must be read before the next `feed` extends it, which is the borrow rule the API relies on to
/// stay allocation-free in the ordinary case.
fn observe_stream(chunks: &[Chunk], profile: Profile) -> BTreeMap<&'static str, String> {
    let Profile {
        options,
        select,
        fragments,
        source,
        summary,
        view,
        occurrences,
    } = profile;
    // Rust match spans are opt-in under `locations`; TypeScript stream matches always carry them,
    // so selected streams compare with spans on. Whole-input selection keeps the profile's own
    // setting, so those rows still run the default route.
    let mut options = options;
    if select.is_some() {
        options.locations = true;
    }
    let options = &options;
    if let Some(select) = select {
        let selected = selection::configured(options, select, occurrences);
        if fragments {
            if source {
                let mut stream = selected
                    .source_fragments()
                    .expect("fragment mode is compatible")
                    .stream_parser();
                let mut fed = Vec::new();
                let mut boundaries = Vec::new();
                for chunk in chunks {
                    let items = stream
                        .feed(chunk)
                        .map(|item| item.map(|piece| piece.map(|value| value.into_owned())))
                        .collect::<Vec<_>>();
                    let edges = items.iter().filter(|item| {
                        !matches!(
                            item,
                            Ok(AzaJsonSuccess {
                                value: AzaJsonSourceFragment::Data { .. },
                                ..
                            })
                        )
                    });
                    boundaries.push(format!(
                        "[{}]",
                        edges.map(canonical_of).collect::<Vec<_>>().join(",")
                    ));
                    fed.extend(items);
                }
                let fed = canonical_of(&normalize_fragments(fed));
                let ended = canonical_of(&normalize_fragments(stream.end().collect()));
                let boundaries = format!("[{}]", boundaries.join(","));
                return BTreeMap::from([
                    ("fed", fed),
                    ("ended", ended),
                    ("boundaries", boundaries),
                ]);
            }
            if summary {
                let mut stream = selected
                    .fragments()
                    .expect("fragment mode is compatible")
                    .stream_parser()
                    .with_summary();
                let mut fed = Vec::new();
                let mut boundaries = Vec::new();
                for chunk in chunks {
                    let items = stream
                        .feed(chunk)
                        .map(|event| {
                            event
                                .map(|item| item.map(|piece| piece.map(|value| value.into_owned())))
                        })
                        .collect::<Vec<_>>();
                    boundaries.push(summary::events(
                        items
                            .iter()
                            .filter(|event| {
                                !matches!(
                                    event,
                                    AzaJsonStreamEvent::Item(Ok(AzaJsonSuccess {
                                        value: AzaJsonFragment::Data { .. },
                                        ..
                                    }))
                                )
                            })
                            .cloned(),
                    ));
                    fed.extend(items);
                }
                return BTreeMap::from([
                    ("fed", summary::fragment_events(fed.into_iter())),
                    ("ended", summary::fragment_events(stream.end())),
                    ("boundaries", format!("[{}]", boundaries.join(","))),
                ]);
            }
            let mut stream = selected
                .fragments()
                .expect("fragment mode is compatible")
                .stream_parser();
            let mut fed = Vec::new();
            let mut boundaries = Vec::new();
            for chunk in chunks {
                let items = stream
                    .feed(chunk)
                    .map(|item| item.map(|piece| piece.map(|value| value.into_owned())))
                    .collect::<Vec<_>>();
                boundaries.push(format!(
                    "[{}]",
                    items
                        .iter()
                        .filter(|item| !matches!(
                            item,
                            Ok(AzaJsonSuccess {
                                value: AzaJsonFragment::Data { .. },
                                ..
                            })
                        ))
                        .map(canonical_of)
                        .collect::<Vec<_>>()
                        .join(",")
                ));
                fed.extend(items);
            }
            let fed = canonical_of(&normalize_fragments(fed));
            let ended = canonical_of(&normalize_fragments(stream.end().collect()));
            let boundaries = format!("[{}]", boundaries.join(","));
            return BTreeMap::from([("fed", fed), ("ended", ended), ("boundaries", boundaries)]);
        }
        if summary {
            let mut stream = selected.stream_parser().with_summary();
            let mut fed = String::from("[");
            for (at, chunk) in chunks.iter().enumerate() {
                if at > 0 {
                    fed.push(',');
                }
                fed.push_str(&summary::events(stream.feed(chunk)));
            }
            fed.push(']');
            return BTreeMap::from([("fed", fed), ("ended", summary::events(stream.end()))]);
        }
        if view {
            let mut stream = selected.stream_parser().viewed();
            let mut fed = Vec::new();
            let mut views = Vec::new();
            for chunk in chunks {
                fed.push(stream.feed(chunk).collect::<Vec<_>>());
                views.push(selected_view(&mut stream));
            }
            let ended = stream.end().collect::<Vec<_>>();
            views.push(selected_view(&mut stream));
            return BTreeMap::from([
                ("fed", canonical_of(&fed)),
                ("ended", canonical_of(&ended)),
                ("views", format!("[{}]", views.join(","))),
            ]);
        }
        let mut stream = selected.stream_parser();
        let mut fed = String::from("[");
        for (at, chunk) in chunks.iter().enumerate() {
            if at > 0 {
                fed.push(',');
            }
            fed.push_str(&canonical_of(&stream.feed(chunk).collect::<Vec<_>>()));
        }
        fed.push(']');
        let ended = canonical_of(&stream.end().collect::<Vec<_>>());
        return BTreeMap::from([("fed", fed), ("ended", ended)]);
    }
    if summary {
        return summary::observe(chunks, options);
    }
    if view {
        let mut stream = AzaJsonStreamParser::new(options.clone()).viewed();
        let mut fed = Vec::new();
        let mut views = Vec::new();
        for chunk in chunks {
            fed.push(stream.feed(chunk).collect::<Vec<_>>());
            views.push(value_view(&mut stream));
        }
        let ended = stream.end().collect::<Vec<_>>();
        views.push(value_view(&mut stream));
        return BTreeMap::from([
            ("fed", canonical_of(&fed)),
            ("ended", canonical_of(&ended)),
            ("views", format!("[{}]", views.join(","))),
        ]);
    }
    let mut stream = AzaJsonStreamParser::new(options.clone());
    let mut fed = String::from("[");
    for (at, chunk) in chunks.iter().enumerate() {
        if at > 0 {
            fed.push(',');
        }
        fed.push_str(&canonical_of(&stream.feed(chunk).collect::<Vec<_>>()));
    }
    fed.push(']');
    let ended = canonical_of(&stream.end().collect::<Vec<_>>());
    BTreeMap::from([("fed", fed), ("ended", ended)])
}

/// The partial a screen shows after each chunk and after the end, from its own viewed stream so the
/// row's delivery is untouched; mirrors the recorder's `partialsOf`.
fn partials(chunks: &[Chunk], options: &AzaJsonParser, schema: AzaJson<'_>) -> String {
    let mut stream = AzaJsonStreamParser::new(options.clone()).viewed();
    let mut out = Vec::new();
    let shown = |stream: &mut AzaJsonStreamParser<AzaJsonViewed<AzaJsonValues>>| match stream.view()
    {
        Err(_) => String::from("\"#failed\""),
        Ok(None) => String::from("null"),
        Ok(Some(snap)) => {
            let snap = snap.detach();
            let mut text = String::new();
            partial_canonical(
                &options
                    .project_partial(
                        schema.clone(),
                        snap.value.root(),
                        snap.completion.cut.as_deref(),
                    )
                    .root(),
                &mut text,
            );
            text
        }
    };
    for chunk in chunks {
        stream.feed(chunk).for_each(drop);
        out.push(shown(&mut stream));
    }
    stream.end().for_each(drop);
    out.push(shown(&mut stream));
    format!("[{}]", out.join(","))
}

/// The TypeScript `AzaJsonPartialValue` record shapes, key order included.
fn partial_canonical(node: &AzaJsonPartialNode<'_, '_>, out: &mut String) {
    match node.state() {
        AzaJsonPartialState::Absent => out.push_str("{\"kind\":\"absent\"}"),
        AzaJsonPartialState::Done(value) => {
            let _ = write!(
                out,
                "{{\"kind\":\"done\",\"value\":{}}}",
                canonical_of(&value)
            );
        }
        AzaJsonPartialState::String(text) => {
            let _ = write!(
                out,
                "{{\"kind\":\"string\",\"text\":{}}}",
                canonical_of(&text)
            );
        }
        AzaJsonPartialState::Array(items) => {
            out.push_str("{\"kind\":\"array\",\"items\":[");
            for (at, item) in items.enumerate() {
                if at > 0 {
                    out.push(',');
                }
                partial_canonical(&item, out);
            }
            out.push_str("]}");
        }
        AzaJsonPartialState::Object(members) => {
            out.push_str("{\"kind\":\"object\",\"members\":[");
            for (at, (key, member)) in members.enumerate() {
                if at > 0 {
                    out.push(',');
                }
                let _ = write!(out, "[{},", canonical_of(&*key));
                partial_canonical(&member, out);
                out.push(']');
            }
            out.push_str("]}");
        }
    }
}

fn snapshot<T: partial_json_repair::AzaJsonCanonical>(
    snapshot: Option<&AzaJsonSnapshot<T>>,
) -> String {
    let Some(snapshot) = snapshot else {
        return String::from("{\"ok\":true,\"value\":#undef}");
    };
    let mut out = format!(
        "{{\"ok\":true,\"value\":{{\"value\":{},\"valueIndex\":{}",
        canonical_of(&snapshot.value),
        snapshot.value_index,
    );
    snapshot.completion.write_fields(&mut out);
    out.push_str("}}");
    out
}

fn failed_view(failure: &impl partial_json_repair::AzaJsonCanonical) -> String {
    format!("{{\"ok\":false,\"failure\":{}}}", canonical_of(failure))
}

fn value_view(
    stream: &mut partial_json_repair::AzaJsonStreamParser<
        partial_json_repair::AzaJsonViewed<partial_json_repair::AzaJsonValues>,
    >,
) -> String {
    match stream.view() {
        Ok(None) => snapshot::<partial_json_repair::AzaJsonDocument<'_>>(None),
        Ok(Some(view)) => {
            // Read in place, as a renderer reads it: the canonical form of the view itself.
            let mut out = format!(
                "{{\"ok\":true,\"value\":{{\"value\":{},\"valueIndex\":{}",
                canonical_of(&view.value),
                view.value_index,
            );
            view.completion().write_fields(&mut out);
            out.push_str("}}");
            out
        }
        Err(failure) => failed_view(&failure.detach()),
    }
}

fn selected_view(
    stream: &mut partial_json_repair::AzaJsonStreamParser<
        partial_json_repair::AzaJsonViewed<partial_json_repair::AzaJsonMatches>,
    >,
) -> String {
    match stream.view() {
        Ok(value) => snapshot(value),
        Err(failure) => failed_view(&failure.detach()),
    }
}

/// A fragment item whose text pieces may be merged: piece sizing is internal, so the recorded
/// contract compares joined text (`fragmentContract` in `scripts/corpus/observe.ts`).
pub(crate) trait Piece {
    fn data(&mut self) -> Option<(usize, &mut AzaJsonString<'static>)>;
}

impl Piece for AzaJsonFragment<'static> {
    fn data(&mut self) -> Option<(usize, &mut AzaJsonString<'static>)> {
        match self {
            Self::Data { id, text } => Some((*id, text)),
            _ => None,
        }
    }
}

impl Piece for AzaJsonSourceFragment<'static> {
    fn data(&mut self) -> Option<(usize, &mut AzaJsonString<'static>)> {
        match self {
            Self::Data { id, text } => Some((*id, text)),
            _ => None,
        }
    }
}

/// Joins adjacent data pieces of one occurrence when everything but their text agrees.
pub(crate) fn normalize_fragments<V: Piece, F>(
    items: Vec<AzaJsonOutcome<'static, V, F>>,
) -> Vec<AzaJsonOutcome<'static, V, F>> {
    let mut out: Vec<AzaJsonOutcome<'static, V, F>> = Vec::new();
    for mut item in items {
        if let (Ok(next), Some(Ok(previous))) = (&mut item, out.last_mut())
            && next.span == previous.span
            && next.diagnostics == previous.diagnostics
            && let (Some((id, text)), Some((previous_id, previous_text))) =
                (next.value.data(), previous.value.data())
            && id == previous_id
        {
            append_json_string(previous_text, text.clone());
            continue;
        }
        out.push(item);
    }
    out
}

fn append_json_string(left: &mut AzaJsonString<'static>, right: AzaJsonString<'static>) {
    left.push(&right);
}

/// Keep each chunk's representation: text uses UTF-16 positions, while bytes retain decoder state.
enum Chunk {
    Text(Vec<u16>),
    Bytes(Vec<u8>),
}

impl AzaJsonAsChunk for Chunk {
    fn as_input(&self) -> AzaJsonChunk<'_> {
        match self {
            Self::Text(units) => AzaJsonChunk::Utf16(units),
            Self::Bytes(bytes) => AzaJsonChunk::Bytes(bytes),
        }
    }
}

fn chunk_units(chunks: AzaJson<'_>) -> Option<Vec<Chunk>> {
    match chunks {
        AzaJson::Array(items) => items
            .iter()
            .map(|item| match item {
                AzaJson::String(text) => Some(Chunk::Text(text.code_units().collect())),
                AzaJson::Object(object) if object.members().len() == 1 => field(&item, "bytes")
                    .and_then(text_of)
                    .and_then(bytes_from_hex)
                    .map(Chunk::Bytes),
                _ => None,
            })
            .collect(),
        _ => None,
    }
}

/// Scores one row's observation against ours, driven by the RECORDED keys.
///
/// Recorded-driven so a surface this crate does not produce shows up as a difference against an
/// empty answer rather than quietly going unwatched. Shared by whole-input and chunked rows: a
/// second copy of this is how two producers come to disagree about what counts as a match.
///
/// Returns false when the row is malformed, which is a corpus defect rather than a low score.
/// The row's input as the corpus spells it (`text`, `bytes` or `chunks`), printed beside a
/// difference: an id names an input only through bank order, so without it every diagnosis starts
/// with a hunt through the recorded contract.
fn row_input(row: &AzaJson<'_>) -> String {
    ["text", "bytes", "chunks"]
        .into_iter()
        .find_map(|name| field(row, name).map(|value| format!("{name} {}", canonical_of(&value))))
        .unwrap_or_default()
}

fn compare(
    id: &str,
    input: &str,
    observed: &AzaJson<'_>,
    ours: &BTreeMap<&'static str, String>,
    surfaces: &mut BTreeMap<String, Tally>,
    differences: &mut Vec<String>,
) -> bool {
    let mut judge = |key: &str, expected: &str, actual: &str| {
        let tally = surfaces.entry(key.to_string()).or_default();
        tally.attempted += 1;
        if actual == expected {
            tally.matched.push(id.to_string());
        } else {
            let mut note = String::new();
            let _ = write!(
                note,
                "{id} {key}  ({input})\n  recorded: {expected}\n  actual:   {actual}"
            );
            differences.push(note);
        }
    };
    let mut recorded_parse = None;
    let AzaJson::Object(recorded) = observed else {
        eprintln!("conformance: row {id} records an observation that is not an object");
        return false;
    };
    if recorded.is_empty() {
        eprintln!("conformance: row {id} records no observations");
        return false;
    }
    for (key, expected) in recorded.members() {
        let AzaJsonString::Text(key) = key else {
            eprintln!("conformance: row {id} has a non-text observation key");
            return false;
        };
        let expected = match &expected {
            AzaJson::String(AzaJsonString::Text(text)) => text.as_ref(),
            _ => {
                eprintln!("conformance: row {id}, surface {key}: expected a canonical string");
                return false;
            }
        };
        if key.as_ref() == "parse" {
            recorded_parse = Some(expected.to_owned());
        }
        judge(
            key.as_ref(),
            expected,
            ours.get(key.as_ref()).map_or("", String::as_str),
        );
    }
    if field(observed, "parseBare").is_none()
        && let (Some(recorded), Some(actual)) = (recorded_parse, ours.get("parseBare"))
    {
        judge(
            "parseBare",
            &without_member(&without_member(&recorded, "diagnostics"), "span"),
            actual,
        );
    }
    true
}

/// A recorded outcome without its top-level member `name` (`diagnostics`, `span`): what the same call
/// returns without that option. The member value must be an object or array: the cut ends where it
/// closes, so a scalar value would never be cut. Walks the canonical text once, tracking depth and strings, so the same
/// bytes inside a value or a nested object are never cut.
fn without_member(canonical: &str, name: &str) -> String {
    let key = format!(",\"{name}\":");
    let bytes = canonical.as_bytes();
    let (mut depth, mut in_string, mut escaped) = (0usize, false, false);
    let mut start = None;
    for (at, &byte) in bytes.iter().enumerate() {
        if in_string {
            match byte {
                _ if escaped => escaped = false,
                b'\\' => escaped = true,
                b'"' => in_string = false,
                _ => {}
            }
            continue;
        }
        match byte {
            b'"' => in_string = true,
            b'{' | b'[' => depth += 1,
            b'}' | b']' => {
                depth -= 1;
                // The member's value closed: cut from its comma to here.
                if let Some(from) = start
                    && depth == 1
                {
                    return format!("{}{}", &canonical[..from], &canonical[at + 1..]);
                }
            }
            b',' if depth == 1 && start.is_none() && canonical[at..].starts_with(&key) => {
                start = Some(at);
            }
            _ => {}
        }
    }
    canonical.to_owned()
}

fn credit_witnesses(
    id: &str,
    observed: &AzaJson<'_>,
    ours: &BTreeMap<&'static str, String>,
    witnesses_by_id: &BTreeMap<String, Vec<(String, String)>>,
    witnessed: &mut BTreeSet<String>,
) {
    let Some(entries) = witnesses_by_id.get(id) else {
        return;
    };
    for (requirement, surface) in entries {
        let Some(AzaJson::String(AzaJsonString::Text(expected))) =
            field(&observed.clone(), surface)
        else {
            continue;
        };
        if ours
            .get(surface.as_str())
            .is_some_and(|actual| actual.as_str() == expected.as_ref())
        {
            witnessed.insert(requirement.clone());
        }
    }
}

/// What the run learned, as counts a reader can only interpret together.
///
/// Absolute numbers, never a rate: a rate rises when coverage falls, so a run that stopped
/// attempting a surface would report progress. `attempted` is the denominator that makes the two
/// movements distinguishable.
#[derive(Default)]
struct Tally {
    attempted: usize,
    /// Ids of the matching rows, not a count: a catch-up that gains many rows can lose a few, and
    /// only the ids show the loss (`CONFORM_MATCHED`).
    matched: Vec<String>,
}

fn main() -> ExitCode {
    // Git keeps no contract: `bun run rust:conform` records the live one
    // (`bun scripts/corpus/record.ts --out <file>`) and passes it here.
    let Some(path) = std::env::args_os().nth(1).map(PathBuf::from) else {
        eprintln!("conformance: pass a contract file (see scripts/rust/conform.ts)");
        return ExitCode::FAILURE;
    };
    let Ok(text) = std::fs::read_to_string(&path) else {
        eprintln!("conformance: cannot read {}", path.display());
        return ExitCode::FAILURE;
    };
    let mut lines = text.lines().filter(|line| !line.is_empty());
    let options = AzaJsonParser::default();

    let Some(header) = lines.next() else {
        eprintln!(
            "conformance: {} is empty; run corpus:record",
            path.display()
        );
        return ExitCode::FAILURE;
    };
    let header = match options.parse(header).map(|read| read.value) {
        Ok(value) => value,
        Err(error) => {
            eprintln!("conformance: the profile header is not JSON this crate reads: {error:?}");
            return ExitCode::FAILURE;
        }
    };
    let Some(AzaJson::Array(profiles)) = field(&header.root(), "profiles") else {
        eprintln!("conformance: the profile header carries no `profiles` list");
        return ExitCode::FAILURE;
    };
    // Each profile's options as the binding encoder wrote them, one line per header profile in its
    // order (`scripts/rust/conform.ts`): `{"wire":"<hex>"}`, or `{"unsupported":"<option>"}` for a
    // profile the encoder refused.
    let Some(wires_path) = std::env::args_os().nth(2).map(PathBuf::from) else {
        eprintln!("conformance: pass the profiles' wire file (see scripts/rust/conform.ts)");
        return ExitCode::FAILURE;
    };
    let Ok(wires_text) = std::fs::read_to_string(&wires_path) else {
        eprintln!("conformance: cannot read {}", wires_path.display());
        return ExitCode::FAILURE;
    };
    let mut wires: Vec<Result<Vec<u8>, String>> = Vec::new();
    for line in wires_text.lines().filter(|line| !line.is_empty()) {
        let Ok(read) = options.parse(line).map(|read| read.value) else {
            eprintln!("conformance: a wire line is not JSON this crate reads");
            return ExitCode::FAILURE;
        };
        let entry = if let Some(hex) = field(&read.root(), "wire").and_then(text_of) {
            bytes_from_hex(hex).ok_or_else(String::new)
        } else if let Some(option) = field(&read.root(), "unsupported").and_then(text_of) {
            Err(option.to_owned())
        } else {
            eprintln!("conformance: a wire line holds neither `wire` nor `unsupported`");
            return ExitCode::FAILURE;
        };
        if entry.as_ref().is_err_and(String::is_empty) {
            eprintln!("conformance: a wire line holds malformed hex");
            return ExitCode::FAILURE;
        }
        wires.push(entry);
    }
    if wires.len() != profiles.len() {
        eprintln!(
            "conformance: {} wire lines for {} profiles",
            wires.len(),
            profiles.len()
        );
        return ExitCode::FAILURE;
    }
    let Some(AzaJson::Array(required)) =
        field(&header.root(), "coverage").and_then(|v| field(&v, "required"))
    else {
        eprintln!("conformance: the header carries no coverage requirements");
        return ExitCode::FAILURE;
    };
    let Some(required): Option<BTreeSet<String>> =
        required.iter().map(owned_text).collect::<Option<_>>()
    else {
        eprintln!("conformance: every coverage requirement must be text");
        return ExitCode::FAILURE;
    };
    let Some(AzaJson::Object(witnesses)) =
        field(&header.root(), "coverage").and_then(|v| field(&v, "witnesses"))
    else {
        eprintln!("conformance: the header carries no coverage witnesses");
        return ExitCode::FAILURE;
    };
    let mut witnesses_by_id: BTreeMap<String, Vec<(String, String)>> = BTreeMap::new();
    let mut witness_names = BTreeSet::new();
    for (requirement, witness) in witnesses.members() {
        let (AzaJsonString::Text(requirement), Some(id), Some(surface)) = (
            requirement,
            field(&witness, "id").and_then(owned_text),
            field(&witness, "surface").and_then(owned_text),
        ) else {
            eprintln!("conformance: every coverage witness must name a text id and surface");
            return ExitCode::FAILURE;
        };
        witness_names.insert(requirement.to_string());
        witnesses_by_id
            .entry(id)
            .or_default()
            .push((requirement.to_string(), surface));
    }
    let survey = std::env::var_os("CONFORM_SURVEY").is_some();
    // Only the gap export accounts for absent witnesses separately.
    let gaps = survey && field(&header.root(), "jobs").is_some();
    if !witness_names.is_subset(&required) || (!gaps && witness_names != required) {
        eprintln!(
            "conformance: witness inventory mismatch. Re-record the corpus or survey missing witnesses with --gaps."
        );
        return ExitCode::FAILURE;
    }

    // A panic in the crate under test is a finding, and the default hook names a line in `src/`
    // while the row that reached it — the only reproducer — is the one thing the reader needs. The
    // row's observation is caught (`catch_unwind` below) and listed under PANICS, and the replay goes
    // on: a run that ended at the first crash left every later row unjudged, so a census of cut
    // input could never list more than one crash or any wrong value past it.
    let reading = std::sync::Arc::new(std::sync::Mutex::new(String::new()));
    {
        let reading = std::sync::Arc::clone(&reading);
        let default = std::panic::take_hook();
        std::panic::set_hook(Box::new(move |info| {
            let row = reading
                .lock()
                .map_or_else(|e| e.into_inner().clone(), |r| r.clone());
            eprintln!("conformance: panicked while reading row {row}");
            default(info);
        }));
    }

    let mut surfaces: BTreeMap<String, Tally> = BTreeMap::new();
    let mut rows = 0usize;
    let mut differences = Vec::new();
    let native = std::env::var_os("CONFORM_NATIVE_RECOVERY").is_some();
    let trace_path = std::env::var_os("CONFORM_ROUTES");
    let mut routes = String::new();
    let groups = field(&header.root(), "recoveryFlags");
    if native && groups.is_none() {
        eprintln!("conformance: native recovery requires --comparisons with recoveryFlags");
        return ExitCode::FAILURE;
    }
    let mut panicked: Vec<String> = Vec::new();
    let mut witnessed = BTreeSet::new();
    // Only the first refusal is known. Later settings were never checked.
    let mut unsupported: BTreeMap<String, usize> = BTreeMap::new();

    for line in lines {
        rows += 1;
        let row = match options.parse(line).map(|read| read.value) {
            Ok(row) => row,
            Err(error) => {
                eprintln!("conformance: row {rows} is not JSON this crate reads: {error:?}");
                return ExitCode::FAILURE;
            }
        };
        let id = field(&row.root(), "id").and_then(text_of).unwrap_or("?");
        if let Ok(mut held) = reading.lock() {
            held.clear();
            held.push_str(id);
        }
        let Some(observed) = field(&row.root(), "observed") else {
            eprintln!("conformance: row {id} records no observation");
            return ExitCode::FAILURE;
        };
        let Some(profile_value) = field(&row.root(), "p")
            .and_then(number_of)
            .and_then(|at| profiles.get(at))
        else {
            eprintln!("conformance: row {id} names a profile the header does not hold");
            return ExitCode::FAILURE;
        };
        let at = field(&row.root(), "p")
            .and_then(number_of)
            .unwrap_or(usize::MAX);
        let wire = wires.get(at);
        let resolved = profile_from(
            &profile_value,
            wire.and_then(|w| w.as_ref().ok()).map(Vec::as_slice),
        );
        let Some(mut profile) = resolved else {
            if survey {
                *unsupported
                    .entry(match wire {
                        Some(Err(option)) => option.clone(),
                        _ => "a profile the binding decoder refused".to_owned(),
                    })
                    .or_default() += 1;
                continue;
            }
            eprintln!("conformance: binding refused the profile for row {id}");
            return ExitCode::FAILURE;
        };

        if native
            && let Some(flags) = &groups
            && let Err(reason) = recovery::apply(&row.root(), flags, &mut profile.options)
        {
            eprintln!("conformance: {id}: {reason}");
            return ExitCode::FAILURE;
        }
        if ["text", "bytes", "chunks"]
            .iter()
            .filter(|name| field(&row.root(), name).is_some())
            .count()
            != 1
        {
            eprintln!("conformance: row {id} must supply exactly one of text, bytes or chunks");
            return ExitCode::FAILURE;
        }
        let schema = field(&row.root(), "schema");
        // A chunked row observes the stream and nothing else, so it is the row — not a surface —
        // that is driven differently, by feeding rather than by handing over the whole input.
        if let Some(chunks) = field(&row.root(), "chunks") {
            let Some(chunks) = chunk_units(chunks) else {
                eprintln!(
                    "conformance: row {id} chunks must contain text or lowercase hexadecimal bytes"
                );
                return ExitCode::FAILURE;
            };
            let options = profile.options.clone();
            let caught = std::panic::catch_unwind(core::panic::AssertUnwindSafe(|| {
                let mut ours = observe_stream(&chunks, profile);
                if let Some(schema) = schema {
                    ours.insert("partials", partials(&chunks, &options, schema));
                }
                ours
            }));
            let Ok(ours) = caught else {
                panicked.push(id.to_owned());
                continue;
            };
            if !compare(
                id,
                &row_input(&row.root()),
                &observed,
                &ours,
                &mut surfaces,
                &mut differences,
            ) {
                return ExitCode::FAILURE;
            }
            credit_witnesses(id, &observed, &ours, &witnesses_by_id, &mut witnessed);
            continue;
        }
        let bytes = match field(&row.root(), "bytes") {
            Some(value) => match text_of(value).and_then(bytes_from_hex) {
                Some(bytes) => Some(bytes),
                None => {
                    eprintln!(
                        "conformance: row {id} bytes must be a string of lowercase hex pairs"
                    );
                    return ExitCode::FAILURE;
                }
            },
            None => None,
        };
        let ours = match (&bytes, field(&row.root(), "text")) {
            (Some(bytes), _) => std::panic::catch_unwind(core::panic::AssertUnwindSafe(|| {
                observe(
                    bytes.as_slice().into(),
                    &profile,
                    trace_path.as_ref().map(|_| (id, &mut routes)),
                    field(&row.root(), "stringifyBounds").and_then(flag_of) == Some(true),
                    schema,
                    None,
                )
            })),
            (None, Some(AzaJson::String(text))) => {
                // JavaScript text is UTF-16. Feed those units directly, including lone surrogates;
                // Rust's &str contract uses byte positions and is a different input alphabet.
                let units: Vec<_> = text.code_units().collect();
                std::panic::catch_unwind(core::panic::AssertUnwindSafe(|| {
                    observe(
                        (&AzaJsonUtf16::new(&units)).into(),
                        &profile,
                        trace_path.as_ref().map(|_| (id, &mut routes)),
                        field(&row.root(), "stringifyBounds").and_then(flag_of) == Some(true),
                        schema,
                        field(&row.root(), "normalize"),
                    )
                }))
            }
            (None, Some(_)) => {
                eprintln!("conformance: row {id} has a non-string text source");
                return ExitCode::FAILURE;
            }
            (None, None) => {
                eprintln!("conformance: row {id} has no whole-input source");
                return ExitCode::FAILURE;
            }
        };
        let Ok(ours) = ours else {
            panicked.push(id.to_owned());
            continue;
        };

        if !compare(
            id,
            &row_input(&row.root()),
            &observed,
            &ours,
            &mut surfaces,
            &mut differences,
        ) {
            return ExitCode::FAILURE;
        }
        credit_witnesses(id, &observed, &ours, &witnesses_by_id, &mut witnessed);
    }

    for (reason, count) in &unsupported {
        println!("conformance: {count} rows skipped, binding refused {reason}");
    }
    let missing: Vec<_> = required.difference(&witnessed).collect();
    if !missing.is_empty() && !survey {
        for requirement in missing {
            eprintln!("conformance: designated witness unmatched for {requirement}");
        }
        return ExitCode::FAILURE;
    }

    let mut report = format!("conformance: {rows} rows\n");
    for (surface, tally) in &surfaces {
        let _ = writeln!(
            report,
            "  {surface:<8} {} of {} match",
            tally.matched.len(),
            tally.attempted
        );
    }
    for note in &differences {
        let _ = writeln!(report, "{note}");
    }
    let total: usize = surfaces
        .values()
        .map(|t| t.attempted - t.matched.len())
        .sum::<usize>();
    // Only a completed replay may replace the list of matches. A caught panic still
    // invalidates that comparison even when the remaining rows ran successfully.
    if !panicked.is_empty() {
        eprintln!("conformance: panics on {}", panicked.join(" "));
        return ExitCode::FAILURE;
    }
    if let Some(path) = trace_path
        && let Err(error) = std::fs::write(path, routes)
    {
        eprintln!("conformance: cannot save the parse routes: {error}");
        return ExitCode::FAILURE;
    }
    if let Some(path) = std::env::var_os("CONFORM_MATCHED") {
        let mut lines = String::new();
        for (surface, tally) in &surfaces {
            for id in &tally.matched {
                let _ = writeln!(lines, "{id} {surface}");
            }
        }
        if std::fs::write(&path, lines).is_err() {
            eprintln!("conformance: cannot write the matched rows to CONFORM_MATCHED");
            return ExitCode::FAILURE;
        }
    }
    if total > differences.len() {
        let _ = writeln!(
            report,
            "  ({} of {total} differences shown)",
            differences.len()
        );
    }
    print!("{report}");
    // Survey reports completion. Strict replay requires every observation and witness to match.
    for requirement in &missing {
        println!("conformance: designated witness unmatched for {requirement}");
    }
    if survey
        || (total == 0 && !surfaces.is_empty() && unsupported.is_empty() && missing.is_empty())
    {
        ExitCode::SUCCESS
    } else {
        ExitCode::FAILURE
    }
}

#[cfg(test)]
mod tests {
    use super::without_member;

    /// The cut must take only the outcome's own report: a value holding the same bytes, and a
    /// nested object inside the report, must not end or start it.
    #[test]
    fn without_member_cuts_only_the_top_level_member() {
        let value = r#"{"ok":true,"value":{"t":",\"diagnostics\":{}"},"complete":true"#;
        assert_eq!(
            without_member(
                &format!(r#"{value},"diagnostics":{{"repairs":[{{"kind":"x"}}]}},"more":true}}"#),
                "diagnostics"
            ),
            format!(r#"{value},"more":true}}"#)
        );
        assert_eq!(
            without_member(&format!("{value}}}"), "diagnostics"),
            format!("{value}}}")
        );
        assert_eq!(
            without_member(
                &format!(r#"{value},"span":{{"start":0,"end":9}}}}"#),
                "span"
            ),
            format!("{value}}}")
        );
    }
}
