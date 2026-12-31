//! Untimed answers from the same benchmark build. Leave unserved jobs in the
//! declaration list so omitting a subject never looks like a successful run.
use super::Record;
use crate::{OPTIONS, all_cases};
use partial_json_repair::{Converted, canonical_of, yy};
use serde::Deserialize;
use serde_json::json;
use std::borrow::Cow;
use std::collections::{BTreeMap, BTreeSet};

fn expected<'a>(
    case: &str,
    input: &'a str,
    cases: &'a BTreeMap<String, String>,
) -> Option<Cow<'a, str>> {
    // Both damaged item lists are generated with the same fields as the clean
    // list. Reuse its records, never the repaired text under examination.
    let clean = match case {
        "jr/broken_small" => cases.get("jr/valid_small")?,
        "jr/broken_large_1k" => cases.get("jr/valid_large_1k")?,
        "jr/comments_100" => {
            let mut fields = json!({"last": true});
            for i in 0..100 {
                fields[format!("key_{i}")] = json!(i);
            }
            return Some(fields.to_string().into());
        }
        "jiter-big" => input,
        _ if case.starts_with("deep/") => input,
        _ if case.starts_with("file/") => input,
        _ => match case.split_once('/')?.0 {
            "roots" | "jr" | "ladder" | "transcript" | "wide" | "floats" | "string" | "cjk"
            | "sroot" | "sroot-esc" | "sroot-cjk" | "escaped" | "indented" | "tabbed"
            | "messages" | "records-number" | "records-string" | "records-list"
            | "records-mixed" | "records-comma" | "records-message" => input,
            // The generator leaves out one bracket on every line.
            "damage-records-closer" => return Some(input.replace('}', "]}").into()),
            _ => {
                return Some(
                    super::recovery::reference(case, input.as_bytes())?
                        .to_string()
                        .into(),
                );
            }
        },
    };
    // A serde_json round trip changes some long decimals in jiter-big.
    // Keep source tokens intact until both arms reach the same decoder.
    Some(Cow::Borrowed(clean))
}

/// What one reading of the case owes, a result for each record it holds, parted by commas.
fn each_record(case: &str, source: &str) -> String {
    let records: Vec<&str> = match case.split('/').next().unwrap_or(case) {
        "records-comma" => source
            .split_inclusive("},")
            .map(|record| record.trim_end_matches(','))
            .collect(),
        "roots"
        | "records-number"
        | "records-string"
        | "records-list"
        | "records-mixed"
        | "records-message"
        | "damage-records-closer" => source.lines().collect(),
        _ => vec![source],
    };
    let owed: Vec<String> = records.iter().map(|one| outcome(case, one)).collect();
    owed.join(",")
}

fn outcome(case: &str, source: &str) -> String {
    let cut = match case {
        "cut/65536" | "damage-missing-closers/16384" => {
            let last = super::tree_of(source.as_bytes())
                .unwrap()
                .as_array()
                .expect("record array")
                .len()
                - 1;
            // The first cut stops on a digit. The second keeps the closing
            // brace of meta, leaving the last record and outer array open.
            if case == "cut/65536" {
                json!({"path":[last,"meta","n"],"kind":"number"})
            } else {
                json!({"path":[last],"kind":"between"})
            }
        }
        _ => return format!(r#"{{"ok":true,"value":{source},"complete":true}}"#),
    };
    format!(r#"{{"ok":true,"value":{source},"complete":false,"cut":{cut}}}"#)
}

fn yy_value(doc: &yy::Doc, at: usize, out: &mut String) {
    use std::fmt::Write;
    use yy::Kind;
    let mut child = at + 1;
    match doc.kind(at) {
        Kind::Null => out.push_str("null"),
        Kind::True => out.push_str("true"),
        Kind::False => out.push_str("false"),
        Kind::Uint => write!(out, "{}", doc.number_bits(at)).unwrap(),
        Kind::Int => write!(out, "{}", doc.number_bits(at) as i64).unwrap(),
        Kind::Float => write!(out, "{:?}", f64::from_bits(doc.number_bits(at))).unwrap(),
        Kind::Number => out.push_str(doc.number(at)),
        Kind::NonJson => unreachable!("only recovery reads such a literal"),
        Kind::Str => write!(out, "{}", json!(doc.text(at).unwrap())).unwrap(),
        Kind::Object | Kind::Array => {
            let object = matches!(doc.kind(at), Kind::Object);
            out.push(if object { '{' } else { '[' });
            for i in 0..doc.len(at) {
                if i > 0 {
                    out.push(',');
                }
                if object {
                    yy_value(doc, child, out);
                    out.push(':');
                    child += 1;
                }
                yy_value(doc, child, out);
                child = doc.next(child);
            }
            out.push(if object { '}' } else { ']' });
        }
    }
}

fn written(subject: &str, text: &str) -> Option<String> {
    let bytes = text.as_bytes();
    match subject {
        "ours-write" | "ours-write-only" | "ours-write-pretty-only" => {
            let parser = if subject == "ours-write" {
                &OPTIONS
            } else {
                &crate::WRITE_OPTIONS
            };
            let parsed = parser.parse(bytes).ok()?;
            if subject == "ours-write-pretty-only" {
                let mut out = Vec::new();
                partial_json_repair::to_writer_pretty(&mut out, &parsed.value.root()).ok()?;
                return String::from_utf8(out).ok();
            }
            let mut out = String::new();
            partial_json_repair::to_string_into(&parsed.value.root(), &mut out).ok()?;
            Some(out)
        }
        "serde_json-write" => {
            let value = serde_json::from_slice::<serde_json::Value>(bytes).ok()?;
            let mut out = Vec::new();
            serde_json::to_writer(&mut out, &value).ok()?;
            String::from_utf8(out).ok()
        }
        "jsonrepair-rs" => jsonrepair_rs::jsonrepair(text).ok(),
        "llm_json-repair" => llm_json::repair_json(text, &llm_json::RepairOptions::default()).ok(),
        _ => None,
    }
}

fn stream(text: &str, plan: &str, decoded: bool) -> String {
    let mut parser = partial_json_repair::AzaJsonStreamParser::new(OPTIONS.clone());
    let mut deliveries = Vec::new();
    let mut start = 0;
    for len in crate::chunk_plan(plan).into_iter().cycle() {
        if start == text.len() {
            break;
        }
        let mut end = (start + len).min(text.len());
        if decoded {
            end = text.ceil_char_boundary(end);
            deliveries.extend(parser.feed(&text[start..end]));
        } else {
            deliveries.extend(parser.feed(&text.as_bytes()[start..end]));
        }
        start = end;
    }
    deliveries.extend(parser.end());
    canonical_of(&deliveries)
}

// Count values from delimiters and token starts outside strings. Object
// names are the only string tokens followed by a colon.
fn nodes(source: &str) -> usize {
    let mut quoted = false;
    let mut escaped = false;
    let mut count = 0;
    let mut start = true;
    for byte in source.bytes() {
        if quoted {
            if !escaped && byte == b'"' {
                quoted = false;
            }
            escaped = !escaped && byte == b'\\';
        } else if !byte.is_ascii_whitespace() {
            if byte == b':' {
                count -= 1;
            }
            if start && !matches!(byte, b'}' | b']') {
                count += 1;
            }
            quoted = byte == b'"';
            start = matches!(byte, b'{' | b'[' | b',' | b':');
        }
    }
    count
}

pub(crate) fn replay(
    subject: &str,
    case: &str,
    text: &str,
    source: &str,
    plan: Option<&str>,
) -> Option<(String, String)> {
    let bytes = text.as_bytes();
    if let Some(reader) = crate::STRUCTS.iter().find(|reader| reader.name == subject) {
        return Some(reader.replay?(bytes));
    }
    if matches!(subject, "get" | "get-text" | "get-stop" | "get-stop-text") {
        return selection::get(subject, case, text);
    }
    if let Some(answer) = super::editing::answer(subject, bytes) {
        return Some(answer);
    }
    if let Some(answer) = selection::generated(subject, bytes, source) {
        return Some(answer);
    }
    let actual = match subject {
        "ours-reported" => {
            let mut parser = OPTIONS.clone();
            parser.diagnostics = partial_json_repair::AzaJsonDiagnosticsMode::On;
            canonical_of(&parser.parse(bytes))
        }
        "ours-mixed" => {
            // Repeat the interleaving, including reads after the stream.
            // On these clean inputs repair must preserve the original bytes.
            let mut observed = Vec::new();
            let mut targets = Vec::new();
            for part in crate::MIXED {
                let name = part.name;
                let (actual, expected) = replay(name, case, text, source, plan)?;
                let mut target: serde_json::Value = serde_json::from_str(&expected).unwrap();
                if name == "ours-repair" {
                    target["value"] = json!(source);
                }
                observed.push(serde_json::from_str::<serde_json::Value>(&actual).unwrap());
                targets.push(target);
            }
            return Some((json!(observed).to_string(), json!(targets).to_string()));
        }
        _ if views::supports(subject) => {
            return Some(views::check(subject, bytes, plan?, &outcome(case, source)));
        }
        "actson-stream" | "bufjson-stream" | "json-skimmer-stream" => {
            return Some(events::answer(subject, text, plan?));
        }
        "ours-shape" | "ours-shape-records" | "ours-select-records" => {
            return records::answer(subject, bytes, source);
        }
        "ours-unbounded" => {
            return depth_answer(case, deep(bytes));
        }
        "ours-typed-reply" => {
            let reply = partial_json_repair::parse_typed::<super::Transcript>(text)
                .ok()
                .map(|reply| reply.value.value);
            let target: super::Transcript = serde_json::from_str(source).expect("generated reply");
            return Some((json!(reply).to_string(), json!(target).to_string()));
        }
        "ours-nested" => {
            let record = super::nested(bytes);
            let result = OPTIONS.parse(record.as_slice()).ok().and_then(|outer| {
                let partial_json_repair::AzaJson::String(raw) =
                    outer.value.root().pointer("/raw")?
                else {
                    return None;
                };
                Some(canonical_of(&OPTIONS.parse(raw.text()?.as_ref())))
            });
            result.unwrap_or_else(|| r#"{"ok":false}"#.into())
        }
        "ours-iter" => {
            return Some((
                super::direct::ours_iter(bytes).to_string(),
                nodes(source).to_string(),
            ));
        }
        name if name.ends_with("-skip") => {
            let call = crate::SKIPS.iter().find(|call| call.name == name)?;
            let target = if name == "sonic-rs-skip" {
                source.trim().len()
            } else {
                1
            };
            return Some(((call.run)(bytes).to_string(), target.to_string()));
        }
        "ours-stepped" => {
            let mut operation = OPTIONS.operation(bytes);
            let budget = std::num::NonZeroUsize::new(4).unwrap();
            loop {
                match operation.step(budget) {
                    partial_json_repair::AzaJsonProgress::Paused(next) => operation = next,
                    partial_json_repair::AzaJsonProgress::Done(value) => {
                        break canonical_of(&value);
                    }
                }
            }
        }
        "ours" => canonical_of(&OPTIONS.parse(bytes)),
        "ours-malformed" => {
            let input = super::malformed(bytes);
            let target = bytes::damaged_transcript(&input);
            return Some((
                canonical_of(&OPTIONS.parse(input.as_slice())),
                outcome(case, &target),
            ));
        }
        "ours-span" if case == "prose/4096" => {
            let body = crate::transcript_line(4096, 0x7a11);
            let start = text.find(&body).expect("generated transcript");
            return Some(bytes::span(bytes, start, start + body.len(), &body));
        }
        "ours-exact" => {
            let parser = partial_json_repair::AzaJsonParser {
                exact_numbers: true,
                ..OPTIONS.clone()
            };
            canonical_of(&parser.parse(bytes))
        }
        "ours-utf16" => {
            let units: Vec<_> = text.encode_utf16().collect();
            canonical_of(&OPTIONS.parse(&partial_json_repair::AzaJsonUtf16::new(&units)))
        }
        "ours-opt-locations" | "ours-opt-diagnostics" => {
            let mut parser = OPTIONS.clone();
            let mut result = outcome(case, source);
            result.pop();
            if subject == "ours-opt-locations" {
                parser.locations = true;
                result.push_str(&format!(r#","span":{{"start":{{"offset":0,"unit":"byte"}},"end":{{"offset":{},"unit":"byte"}}}}}}"#,bytes.len()));
            } else {
                parser.diagnostics = partial_json_repair::AzaJsonDiagnosticsMode::On;
                result.push_str(r#","diagnostics":{"repairs":[],"errors":[],"counts":{"repairs":0,"errors":0},"entriesComplete":true,"scanComplete":true,"scope":"all","confidence":1,"laterValues":[]}}"#);
            }
            return Some((canonical_of(&parser.parse(bytes)), result));
        }
        "ours-reader" => {
            let batch = super::jsonl(bytes);
            let target = format!(
                "[{}]",
                vec![each_record(case, source); super::copies(bytes.len())].join(",")
            );
            let mut items = Vec::new();
            for item in OPTIONS.parse_stream(partial_json_repair::read_chunks(
                std::io::Cursor::new(batch),
            )) {
                match item {
                    Ok(value) => items.push(Ok(value)),
                    Err(failure) => {
                        return Some((
                            json!({"error":format!("{failure:?}"), "index":items.len()})
                                .to_string(),
                            target,
                        ));
                    }
                }
            }
            let items: Vec<partial_json_repair::AzaJsonStreamItem<'_>> = items;
            return Some((canonical_of(&items), target));
        }
        // Read whole, records parted by commas are one list, and no target spells that batch.
        "ours-many" if case.starts_with("records-comma/") => return None,
        "ours-many" => {
            let batch = super::jsonl(bytes);
            let items = OPTIONS.parse_many(batch.as_slice()).collect::<Vec<_>>();
            let roots = vec![each_record(case, source); super::copies(bytes.len())];
            return Some((canonical_of(&items), format!("[{}]", roots.join(","))));
        }
        "ours-skip-frequent" | "ours-skip-subtree" => {
            let mut target: serde_json::Value = serde_json::from_str(source).ok()?;
            let path = if subject == "ours-skip-subtree" {
                target.as_object_mut()?.remove("message");
                vec![super::key("message")]
            } else {
                if let Some(records) = target.as_array_mut() {
                    for record in records {
                        record.as_object_mut()?.remove("tags");
                    }
                }
                vec![super::Segment::Any, super::key("tags")]
            };
            let mut options = OPTIONS.clone();
            options.skip = vec![path].into();
            return Some((
                canonical_of(&options.parse(bytes)),
                outcome(case, &target.to_string()),
            ));
        }
        "ours-opt-resolve" | "ours-opt-object-only" | "ours-opt-drop-dangerous" => {
            let mut parser = OPTIONS.clone();
            match subject {
                "ours-opt-resolve" => {
                    parser.duplicate_keys = partial_json_repair::AzaJsonDuplicateKeys::Resolve
                }
                "ours-opt-object-only" => parser.object_only = true,
                _ => parser.on_dangerous_key = partial_json_repair::AzaJsonDangerousKeyPolicy::Drop,
            }
            canonical_of(&parser.parse(bytes))
        }
        "ours-write-sorted" => {
            // The judge checks the order separately from numeric spelling.
            let ordered: serde_json::Value = serde_json::from_str(source).ok()?;
            return Some((
                json!(super::editing::sorted_text(bytes)).to_string(),
                json!(ordered.to_string()).to_string(),
            ));
        }
        "ours-write"
        | "serde_json-write"
        | "llm_json-repair"
        | "jsonrepair-rs"
        | "ours-write-only"
        | "ours-write-pretty-only" => {
            let fixed = written(subject, text);
            return Some((
                fixed
                    .map_or_else(
                        || json!({"ok":false}),
                        |value| json!({"ok":true,"value":value}),
                    )
                    .to_string(),
                format!(r#"{{"ok":true,"value":{source}}}"#),
            ));
        }
        "ours-str" => canonical_of(&OPTIONS.parse(text)),
        "ours-repair" => canonical_of(&OPTIONS.repair(bytes)),
        "ours-selected-stream" | "ours-fragments" => {
            return Some(selection::stream(subject, text, plan?));
        }
        "ours-stream" | "ours-text-stream" => {
            return Some((
                stream(text, plan?, subject == "ours-text-stream"),
                format!("[{}]", each_record(case, source)),
            ));
        }
        _ => {
            let value = match subject {
                name if name.ends_with("-parse") || name == "llm_json-loads" => {
                    // Judge the delivered tree independently of the timed scalar count.
                    super::rival_tree(name, bytes)?
                }
                "ours-typed-recover" => partial_json_repair::parse_typed::<Vec<Record>>(text)
                    .ok()
                    .map(|v| json!(v.value.value)),
                "ours-merge" => partial_json_repair::merge_objects(bytes, bytes)
                    .ok()
                    .and_then(|out| serde_json::from_slice(&out).ok()),
                "ours-serde-value" => {
                    partial_json_repair::from_slice::<serde_json::Value>(bytes).ok()
                }
                "serde_json" => serde_json::from_slice::<serde_json::Value>(bytes).ok(),
                "simd-json" => simd_json::to_borrowed_value(&mut bytes.to_vec())
                    .ok()
                    .map(|tree| json!(tree)),
                "ours-typed" => partial_json_repair::from_slice::<Vec<Record>>(bytes)
                    .ok()
                    .map(|v| json!(v)),
                "ours-typed-tree" => OPTIONS
                    .parse(bytes)
                    .ok()
                    .and_then(|v| Vec::<Record>::deserialize(v.value.root()).ok())
                    .map(|v| json!(v)),
                "serde_json-typed" => serde_json::from_slice::<Vec<Record>>(bytes)
                    .ok()
                    .map(|v| json!(v)),
                "ours-converted" | "port-yy" => {
                    let tree = if subject == "port-yy" {
                        yy::parse(bytes, usize::MAX).map(Converted::Document)
                    } else {
                        partial_json_repair::parse_converted(bytes)
                    };
                    let mut out = String::new();
                    match tree {
                        Some(Converted::Text(text)) => out = json!(text).to_string(),
                        Some(Converted::Document(doc)) => {
                            yy_value(&doc, yy::Doc::ROOT, &mut out);
                        }
                        None => (),
                    }
                    let actual = if out.is_empty() {
                        r#"{"ok":false}"#.into()
                    } else {
                        format!(r#"{{"ok":true,"value":{out}}}"#)
                    };
                    return Some((actual, format!(r#"{{"ok":true,"value":{source}}}"#)));
                }
                _ => return None,
            };
            if case.starts_with("deep/") {
                return depth_answer(case, value.and_then(singleton_depth));
            }
            // A refusal is distinct from a recovered JSON null.
            let result =
                value.map_or_else(|| json!({"ok":false}), |v| json!({"ok":true,"value":v}));
            return Some((
                result.to_string(),
                format!(r#"{{"ok":true,"value":{source}}}"#),
            ));
        }
    };
    Some((actual, outcome(case, source)))
}

pub(crate) fn emit(jobs: impl Iterator<Item = String>) {
    let cases: BTreeMap<_, _> = all_cases().into_iter().collect();
    let mut jobs = jobs
        .collect::<BTreeSet<_>>()
        .into_iter()
        .collect::<Vec<_>>();
    // Keep file consumers adjacent so the judge retains one source at a time.
    jobs.sort_by(|a, b| {
        a.split_once(':')
            .unwrap()
            .1
            .cmp(b.split_once(':').unwrap().1)
    });
    let mut store = None;
    for job in jobs {
        let (subject, case) = job.split_once(':').expect("subject:case");
        let (case, plan) = case
            .split_once('@')
            .map_or((case, None), |(name, spec)| (name, Some(spec)));
        let (subject, build) = subject.split_once('+').unwrap_or((subject, "default"));
        if let Some(&(name, generate)) = crate::LARGE_CASES.iter().find(|(name, _)| *name == case) {
            if store.as_ref().is_none_or(|(last, _)| *last != name) {
                store = Some((name, records::Store::new(generate())));
            }
            if let Some((_, store)) = &store
                && let Some((actual, expected)) = store.answer(subject)
            {
                println!(
                    "{}",
                    json!({"job":job,"fixture":case,"actual":actual.to_string(),"expected":expected.to_string()})
                );
            }
            continue;
        }
        // The stopped read uses short case names for the same generated
        // bytes. Keep the requested job name as the report identity.
        let fixture = match case {
            "ladder" => "ladder/65536",
            "transcript" => "transcript/32768",
            _ => case,
        };
        let Some(input) = cases.get(fixture) else {
            if let Some((_, input)) = super::byte_cases()
                .into_iter()
                .find(|(name, _)| name == case)
                && let Some((actual, expected)) = bytes::lossy(subject, &input)
            {
                println!(
                    "{}",
                    json!({
                        "job":job, "bytes":input, "settings":{"subject":subject,"build":build},
                        "actual":actual, "expected":expected,
                    })
                );
            }
            continue;
        };
        if let Some((_, query, steps)) = super::QUERIES.iter().find(|(name, _, _)| {
            subject
                .strip_prefix("ours-")
                .is_some_and(|s| s.strip_suffix("-text").unwrap_or(s) == *name)
        }) {
            // Descendant queries return overlapping subtrees. Frame hits
            // separately so their aggregate never has to fit in one string.
            let mut hits = Vec::new();
            let mut size = 0;
            let mut start = 0;
            let ok = selection::query(subject, input.as_bytes(), steps, |hit| {
                size += hit.len();
                hits.push(hit);
                if size >= 262_144 {
                    println!(
                        "{}",
                        json!({"job":job,"fixture":case,"query":query,"start":start,"hits":hits})
                    );
                    start += hits.len();
                    hits.clear();
                    size = 0;
                }
            });
            println!(
                "{}",
                json!({"job":job,"fixture":case,"query":query,"start":start,"hits":hits,"ok":ok})
            );
            continue;
        }
        let Some(source) = expected(fixture, input, &cases) else {
            continue;
        };
        let Some((actual, expected)) = replay(subject, case, input, &source, plan) else {
            continue;
        };
        if case.starts_with("file/") && !case.starts_with("file/json5-") {
            // The caller already owns these pinned files. Never pipe
            // multiple copies of a large input for each reader.
            println!(
                "{}",
                json!({
                    "job":job, "fixture":case, "actual":actual,
                    "expected": (subject.starts_with("get-stop") || subject.ends_with("-skip")
                        || subject.ends_with("-iter") || subject.contains("-typed-struct")
                        || subject.ends_with("-exact") || build == "arbitrary-precision"
                        || subject.contains("-edit-") || subject == "ours-write-sorted").then_some(expected),
                })
            );
            continue;
        }
        println!(
            "{}",
            json!({
                "job": job, "input": input, "settings": {"subject":subject, "build":build, "chunks":plan},
                "expected": expected, "actual":actual,
            })
        );
    }
}

mod bytes;
mod events;
mod prefix;
mod records;
mod selection;
pub(crate) mod views;

fn depth_answer(case: &str, levels: Option<usize>) -> Option<(String, String)> {
    let depth = case.strip_prefix("deep/")?.parse::<usize>().ok()?;
    let actual = levels.map(|n| json!([n, 1]));
    Some((json!(actual).to_string(), json!([depth, 1]).to_string()))
}

// Consume each layer so neither serialization nor destruction recurses over the tree.
fn singleton_depth(mut node: serde_json::Value) -> Option<usize> {
    let mut depth = 0;
    while let serde_json::Value::Array(mut array) = node {
        if array.len() != 1 {
            return None;
        }
        node = array.pop()?;
        depth += 1;
    }
    (node.as_i64() == Some(1)).then_some(depth)
}

// A recursive comparison would hit the judge's own depth bound. Count
// only singleton layers and require the generated numeric leaf itself.
fn deep(bytes: &[u8]) -> Option<usize> {
    let mut depth = 0;
    let parser = partial_json_repair::AzaJsonParser {
        max_depth: std::num::NonZeroUsize::MAX,
        ..Default::default()
    };
    let parsed = parser.parse(bytes).ok()?;
    let completion = parsed.completion?;
    if completion.cut.is_some() || !completion.limited.is_empty() || parsed.more {
        return None;
    }
    let mut node = parsed.value.root();
    while let partial_json_repair::AzaJson::Array(array) = node {
        if array.len() != 1 {
            return None;
        }
        node = array.get(0)?;
        depth += 1;
    }
    (canonical_of(&node) == "1").then_some(depth)
}
