//! Reassemble the ordered events into JSON. A count cannot distinguish
//! a truncated scalar or a key mistaken for a value. Compare raw spelling
//! only where the reader exposes it, including fragments split within UTF-8.
use serde_json::json;

pub(super) fn answer(subject: &str, text: &str, plan: &str) -> (String, String) {
    let sizes = crate::chunk_plan(plan);
    if subject == "actson-stream" {
        return (
            decoded(text.as_bytes(), &sizes).unwrap_or_else(|| "null".into()),
            text.into(),
        );
    }
    if subject == "bufjson-stream" {
        let mut out = String::new();
        super::super::bufjson_tokens(text.as_bytes(), |lexer| {
            out.push_str(&lexer.content().literal().to_string());
        });
        return (out, text.into());
    }
    let bytes = text.as_bytes();
    let mut parser = json_skimmer::Parser::new(json_skimmer::Mode::Scan);
    let mut out = Vec::new();
    let mut bounds = Vec::new();
    let mut invalid = None;
    let mut event = |item: json_skimmer::Event<'_>| {
        use json_skimmer::{Event as E, StringKind};
        match item {
            E::CandidateStart { offset, .. } => bounds.push(offset),
            E::CandidateEnd { span, .. } => bounds.extend([span.start, span.end]),
            E::ObjectStart { .. } => {
                comma(&mut out);
                out.push(b'{');
            }
            E::ArrayStart { .. } => {
                comma(&mut out);
                out.push(b'[');
            }
            E::ObjectEnd { .. } => out.push(b'}'),
            E::ArrayEnd { .. } => out.push(b']'),
            E::StringStart { .. } => {
                comma(&mut out);
                out.push(b'"');
            }
            E::StringFragment { bytes, .. } | E::NumberFragment { bytes, .. } => {
                out.extend_from_slice(bytes)
            }
            E::StringEnd { kind, .. } => {
                out.push(b'"');
                if kind == StringKind::Key {
                    out.push(b':');
                }
            }
            E::NumberStart { .. } => comma(&mut out),
            E::NumberEnd { .. } => {}
            E::Boolean { value, .. } => {
                comma(&mut out);
                out.extend_from_slice(if value { b"true" } else { b"false" });
            }
            E::Null { .. } => {
                comma(&mut out);
                out.extend_from_slice(b"null");
            }
            E::Invalid(error) => invalid = Some(format!("{error:?}")),
        }
    };
    let mut at = 0;
    for &size in sizes.iter().cycle() {
        let end = (at + size).min(bytes.len());
        parser.push(&bytes[at..end], &mut event);
        at = end;
        if at == bytes.len() {
            break;
        }
    }
    parser.finish(event);
    // Keep a reader failure attached to its job without aborting the batch.
    (
        json!([bounds, String::from_utf8(out).ok(), invalid]).to_string(),
        json!([[0, 0, bytes.len()], text, null]).to_string(),
    )
}

fn comma(out: &mut Vec<u8>) {
    if !matches!(out.last(), None | Some(b'[' | b'{' | b':')) {
        out.push(b',');
    }
}

fn decoded(input: &[u8], sizes: &[usize]) -> Option<String> {
    use actson::{
        JsonEvent as E, JsonParser, feeder::PushJsonFeeder, options::JsonParserOptionsBuilder,
    };
    let mut parser = JsonParser::new_with_options(
        PushJsonFeeder::new(),
        JsonParserOptionsBuilder::default()
            .with_streaming(true)
            .build(),
    );
    let mut out = Vec::new();
    let mut sizes = sizes.iter().cycle();
    let mut at = 0;
    while let Some(event) = parser.next_event().ok()? {
        match event {
            E::NeedMoreInput => {
                let end = (at + sizes.next()?).min(input.len());
                at += parser.feeder.push_bytes(&input[at..end]);
                if at == input.len() {
                    parser.feeder.done();
                }
            }
            E::EndObject => out.push(b'}'),
            E::EndArray => out.push(b']'),
            _ => {
                comma(&mut out);
                match event {
                    E::StartObject => out.push(b'{'),
                    E::StartArray => out.push(b'['),
                    E::FieldName | E::ValueString => {
                        serde_json::to_writer(&mut out, parser.current_str().ok()?).ok()?;
                        if event == E::FieldName {
                            out.push(b':');
                        }
                    }
                    E::ValueInt => {
                        serde_json::to_writer(&mut out, &parser.current_int::<i64>().ok()?).ok()?
                    }
                    E::ValueFloat => {
                        serde_json::to_writer(&mut out, &parser.current_float().ok()?).ok()?
                    }
                    E::ValueTrue => out.extend_from_slice(b"true"),
                    E::ValueFalse => out.extend_from_slice(b"false"),
                    E::ValueNull => out.extend_from_slice(b"null"),
                    _ => unreachable!(),
                }
            }
        }
    }
    String::from_utf8(out).ok()
}
