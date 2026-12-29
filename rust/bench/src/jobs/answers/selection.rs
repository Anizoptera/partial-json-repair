//! Observe the matched nodes before the timing loop discards them.
use crate::{jobs, trees};
use partial_json_repair as pjr;

pub(super) fn stream(subject: &str, text: &str, plan: &str) -> (String, String) {
    let parser = crate::OPTIONS.clone().select(jobs::content()).unwrap();
    let mut at = 0;
    let mut chunks = Vec::new();
    for len in crate::chunk_plan(plan).into_iter().cycle() {
        if at == text.len() {
            break;
        }
        let end = (at + len).min(text.len());
        chunks.push(&text.as_bytes()[at..end]);
        at = end;
    }
    let fragments = subject == "ours-fragments";
    let actual = if fragments {
        let mut stream = parser.fragments().unwrap().stream_parser();
        let mut events = Vec::new();
        for &piece in &chunks {
            let fed = stream.feed(piece);
            events.extend(
                fed.map(|item| item.map(|piece| piece.map(pjr::AzaJsonFragment::into_owned))),
            );
        }
        events.extend(stream.end());
        pjr::canonical_of(&events)
    } else {
        let mut stream = parser.stream_parser();
        let mut events = Vec::new();
        for &piece in &chunks {
            events.extend(stream.feed(piece));
        }
        events.extend(stream.end());
        pjr::canonical_of(&events)
    };
    content_events(actual, text, &chunks, fragments)
}

// The transcript generator nests one scalar under the selected array.
// The ladder has neither. Source byte offsets can split a UTF-8 character.
fn content_events(
    actual: String,
    text: &str,
    chunks: &[&[u8]],
    fragments: bool,
) -> (String, String) {
    use serde_json::{Value, json};
    let roots = serde_json::Deserializer::from_str(text).into_iter();
    let roots: Vec<Value> = roots.map(Result::unwrap).collect();
    let Some(array) = roots[0].pointer("/message/content") else {
        let owed = messages(&roots, text, chunks, fragments);
        return (if fragments { joined(&actual) } else { actual }, owed);
    };
    let body = &array[0]["content"];
    let outer = json!(["message", "content"]);
    let inner = json!(["message", "content", 0, "content"]);
    if !fragments {
        let hit = |value: &Value, path: Value| {
            json!({"ok":true,"complete":true,
            "value":{"value":value,"path":path,"selectors":[0],"valueIndex":0,"span":null}})
        };
        return (
            actual,
            json!([hit(array, outer), hit(body, inner)]).to_string(),
        );
    }
    // Refusing a container must leave the nested string available to the same selector.
    let token = body.to_string();
    let start = text.find(&token).expect("generated content token");
    let span = span_of(chunks, start, token.len());
    let target = json!([{"ok":false,"failure":{"kind":"non-scalar-selection","path":outer}},
        {"ok":true,"value":{"kind":"start","id":0,"valueIndex":0,"path":inner,"selectors":[0],"scalar":"string"}},
        {"ok":true,"value":{"kind":"data","id":0,"text":body}},
        {"ok":true,"value":{"kind":"end","id":0,"span":span,"complete":true}}
    ]);
    (joined(&actual), target.to_string())
}

fn span_of(chunks: &[&[u8]], start: usize, len: usize) -> serde_json::Value {
    let position = |mut offset: usize| {
        for (chunk, bytes) in chunks.iter().enumerate() {
            if offset < bytes.len() {
                return serde_json::json!({"chunk":chunk,"unit":"byte","offset":offset});
            }
            offset -= bytes.len();
        }
        unreachable!("body precedes closing delimiters")
    };
    serde_json::json!({"start":position(start),"end":position(start + len)})
}

/// Data events may split anywhere, so the pieces of one string are joined. Never across an id change,
/// a failure or a start or end.
fn joined(actual: &str) -> String {
    use serde_json::{Value, json};
    let mut events: Vec<Value> = Vec::new();
    for event in serde_json::from_str::<Vec<Value>>(actual).unwrap() {
        if event.pointer("/value/kind") == Some(&json!("data"))
            && let Some(last) = events.last_mut()
            && last.pointer("/value/kind") == Some(&json!("data"))
            && last["value"]["id"] == event["value"]["id"]
            && let Value::String(data) = &mut last["value"]["text"]
        {
            data.push_str(event["value"]["text"].as_str().unwrap());
        } else {
            events.push(event);
        }
    }
    json!(events).to_string()
}

/// A chat history, one list or a message a line, owes the text of every message, in order. A document
/// without one owes nothing.
fn messages(roots: &[serde_json::Value], text: &str, chunks: &[&[u8]], fragments: bool) -> String {
    use serde_json::json;
    let mut owed = Vec::new();
    let mut from = 0;
    let listed = |(nth, root): (usize, &serde_json::Value)| match root.as_array() {
        Some(list) => (list.iter().cloned().enumerate())
            .map(|(at, message)| (nth, json!([at, "content"]), message))
            .collect(),
        None => vec![(nth, json!(["content"]), root.clone())],
    };
    for (nth, path, message) in roots.iter().enumerate().flat_map(listed) {
        let Some(body) = message.get("content") else {
            continue;
        };
        if !fragments {
            owed.push(json!({"ok":true,"complete":true,
                "value":{"value":body,"path":path,"selectors":[0],"valueIndex":nth,"span":null}}));
            continue;
        }
        let token = body.to_string();
        let start = from + text[from..].find(&token).expect("generated message");
        from = start + token.len();
        let id = owed.len() / 3;
        let span = span_of(chunks, start, token.len());
        owed.extend([
            json!({"ok":true,"value":{"kind":"start","id":id,"valueIndex":nth,"path":path,"selectors":[0],"scalar":"string"}}),
            json!({"ok":true,"value":{"kind":"data","id":id,"text":body}}),
            json!({"ok":true,"value":{"kind":"end","id":id,"span":span,"complete":true}}),
        ]);
    }
    json!(owed).to_string()
}

fn parser(subject: &str) -> Option<pjr::AzaJsonSelectedParser> {
    let name = subject.strip_suffix("-text").unwrap_or(subject);
    Some(match name.strip_prefix("ours-")? {
        "path-each" => jobs::path_each::parser(),
        "path-index" => jobs::path_index::parser(),
        "key-prefix" => jobs::key_prefix::parser(),
        "key-wide" => jobs::key_wide::parser(),
        "value-prefix" => jobs::value_prefix::parser(),
        "value-equals" => jobs::value_equals::parser(),
        "occurrences" => jobs::occurrences::parser(),
        "search-frequent" => jobs::search_frequent::parser(),
        "search-rare" => jobs::search_rare::parser(),
        "sel-opt-diagnostics" => jobs::path_each_diagnostics::parser(),
        "sel-opt-resolve" => jobs::path_each_resolve::parser(),
        "sel-opt-drop-dangerous" => jobs::path_each_drop_dangerous::parser(),
        "sel-opt-locations" => jobs::path_each_locations::parser(),
        _ => return None,
    })
}

// The generated ladder stores one name and one meta.n per record.
// Keep every hit in order, including repeated values and empty results.
pub(super) fn generated(subject: &str, bytes: &[u8], source: &str) -> Option<(String, String)> {
    use serde_json::Value;
    let subject_name = subject.strip_suffix("-text").unwrap_or(subject);
    let parser = parser(subject)?;
    let name = subject_name.strip_prefix("ours-")?;
    let actual = collect(&parser, bytes, subject.ends_with("-text"));
    let value: Value = serde_json::from_str(source).ok()?;
    let mut hits = Vec::new();
    match name {
        // The generator writes k0, k1, ... in numeric order. A sorted
        // serde map would put k10 before k2 and k100 before k11.
        "key-wide" => {
            for i in 0..value.as_object()?.len() {
                let key = format!("k{i}");
                if key.starts_with("k1") {
                    hits.push(value.get(&key)?);
                }
            }
        }
        "search-rare" | "search-frequent" | "occurrences" => {
            let key = if name == "search-rare" {
                "content"
            } else {
                "name"
            };
            descendants(&value, key, &mut hits);
        }
        "path-index" => hits.extend(value.pointer("/3/name")),
        _ => {
            for record in value.as_array()? {
                match name {
                    "key-prefix" => hits.extend(
                        record
                            .as_object()?
                            .iter()
                            .filter(|(k, _)| k.starts_with('n'))
                            .map(|(_, v)| v),
                    ),
                    "value-prefix" => hits.extend(
                        record
                            .get("name")
                            .filter(|v| v.as_str().is_some_and(|s| s.starts_with('a'))),
                    ),
                    "value-equals" => hits.extend(record.get("name").filter(|v| *v == "zzzz")),
                    "path-each" => hits.extend(record.pointer("/meta/n")),
                    n if n.starts_with("sel-opt-") => hits.extend(record.pointer("/meta/n")),
                    _ => return None,
                }
            }
        }
    }
    Some((actual, serde_json::to_string(&hits).unwrap()))
}

fn descendants<'a>(value: &'a serde_json::Value, key: &str, hits: &mut Vec<&'a serde_json::Value>) {
    match value {
        serde_json::Value::Object(map) => {
            for (k, v) in map {
                if k == key {
                    hits.push(v);
                }
                descendants(v, key, hits);
            }
        }
        serde_json::Value::Array(items) => {
            for v in items {
                descendants(v, key, hits);
            }
        }
        _ => (),
    }
}

pub(super) fn query(
    subject: &str,
    bytes: &[u8],
    steps: &[trees::Q],
    emit: impl FnMut(String),
) -> bool {
    let parser = jobs::selected(vec![jobs::our_segments(steps)]);
    visit(&parser, bytes, subject.ends_with("-text"), emit);
    true
}

// The stopped job returns a lazy token or a recovery. Check either
// against the source member, including materialization on the text twin.
pub(super) fn get(subject: &str, case: &str, input: &str) -> Option<(String, String)> {
    use jobs::{Segment, key};
    use serde_json::Value;
    let root: Value = serde_json::from_str(input).ok()?;
    let (path, target) = match case {
        "ladder" | "ladder/65536" => {
            let rows = root.as_array()?;
            let field = rows.last()?.pointer("/meta/n")?;
            (
                vec![Segment::Index(rows.len() - 1), key("meta"), key("n")],
                field,
            )
        }
        "transcript" => (vec![key("type")], root.get("type")?),
        "file/twitter" => (
            vec![key("search_metadata"), key("count")],
            root.pointer("/search_metadata/count")?,
        ),
        _ => return None,
    };
    let parser = jobs::selected(vec![path]);
    let text = subject.ends_with("-text");
    let bytes = input.as_bytes();
    if !subject.starts_with("get-stop") {
        return Some((
            collect(&parser, bytes, text),
            serde_json::json!([target]).to_string(),
        ));
    }
    let parser = parser.stop_after_matches();
    let answer = match parser.get(bytes) {
        pjr::AzaJsonGot::Lazy(token) if text => pjr::to_string(&token.read().root()).ok(),
        pjr::AzaJsonGot::Lazy(token) => Some(token.as_raw_str().to_owned()),
        pjr::AzaJsonGot::Recovered(found) => found.ok().and_then(|result| {
            let [hit] = result.value.as_slice() else {
                return None;
            };
            pjr::to_string(&hit.value.root()).ok()
        }),
    };
    Some((answer.unwrap_or_else(|| "null".into()), target.to_string()))
}

fn collect(parser: &pjr::AzaJsonSelectedParser, bytes: &[u8], text: bool) -> String {
    let mut hits = Vec::new();
    visit(parser, bytes, text, |hit| hits.push(hit));
    format!("[{}]", hits.join(","))
}

pub(super) fn visit(
    parser: &pjr::AzaJsonSelectedParser,
    bytes: &[u8],
    text: bool,
    mut emit: impl FnMut(String),
) {
    let fallback = parser.for_each_match(bytes, |value| {
        if text {
            let mut out = String::new();
            pjr::to_string_into(&value, &mut out).expect("selected JSON text");
            emit(out);
        } else {
            emit(pjr::canonical_of(&value));
        }
    });
    if let Some(items) = fallback {
        for item in items {
            match item {
                Ok(item) => {
                    let value = item.value.value.root();
                    emit(if text {
                        pjr::to_string(&value).expect("recovered JSON text")
                    } else {
                        pjr::canonical_of(&value)
                    });
                }
                Err(failure) => emit(pjr::canonical_of(&failure)),
            }
        }
    }
}
