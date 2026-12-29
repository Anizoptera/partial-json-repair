//! A path count misses type changes, and a hit count misses substitutions.
//! Compare the paths and kinds or ordered hits on the actual generated batch.
use crate::{OPTIONS, jobs, trees};
use partial_json_repair::{AzaJsonShapeType as Kind, canonical_of};
use serde_json::{Value, json};
use std::collections::HashMap;

pub(super) fn answer(subject: &str, bytes: &[u8], source: &str) -> Option<(String, String)> {
    let record: Value = serde_json::from_str(source).ok()?;
    let batch = subject.ends_with("-records").then(|| jobs::jsonl(bytes));
    let count = batch.as_ref().map_or(1, |_| jobs::copies(bytes.len()));
    let input = batch.as_deref().unwrap_or(bytes);
    if subject.ends_with("-select-records") {
        let hit = record.get("type").or_else(|| record.pointer("/0/id"));
        let hits: Vec<_> = jobs::record_selector()
            .parse_many(input)
            .map(|item| match item {
                Ok(item) => canonical_of(&item.value.value.root()),
                Err(error) => canonical_of(&error),
            })
            .collect();
        let expected = vec![hit; count].into_iter().flatten().collect::<Vec<_>>();
        return Some((format!("[{}]", hits.join(",")), json!(expected).to_string()));
    }
    let mut target = HashMap::new();
    describe(&record, String::new(), &mut target);
    let mut actual = HashMap::new();
    let seen = fold(input, &mut actual);
    Some((
        json!([seen, actual]).to_string(),
        json!([count, target]).to_string(),
    ))
}

fn fold(input: &[u8], actual: &mut HashMap<String, u8>) -> usize {
    let shape = OPTIONS.shape(input, Some(std::num::NonZeroUsize::MAX));
    let mut stack = vec![(String::new(), shape.root())];
    while let Some((path, node)) = stack.pop() {
        for (key, child) in node.keys() {
            let key = key.as_str().expect("generated UTF-8 field");
            stack.push((format!("{path}.{key}"), child));
        }
        if let Some(child) = node.items() {
            stack.push((format!("{path}[]"), child));
        }
        let mut types = 0;
        for (kind, _) in node.types() {
            types |= match kind {
                Kind::Object => trees::OBJECT,
                Kind::Array => trees::ARRAY,
                Kind::String => trees::STRING,
                Kind::Number => trees::NUMBER,
                Kind::Boolean => trees::BOOL,
                Kind::Null => trees::NULL,
                Kind::Undefined => 64,
            };
        }
        actual.insert(path, types);
    }
    shape.values()
}

// Generated field names contain no dot or bracket, so the benchmark's
// folded paths identify members without escaping.
fn describe(value: &Value, path: String, kinds: &mut HashMap<String, u8>) {
    use trees::Tree as _;
    match value {
        Value::Array(items) => {
            for item in items {
                describe(item, format!("{path}[]"), kinds);
            }
        }
        Value::Object(map) => {
            for (key, child) in map {
                describe(child, format!("{path}.{key}"), kinds);
            }
        }
        _ => (),
    }
    *kinds.entry(path).or_default() |= value.kind();
}

// Keep one generated store across its jobs. The inserted cut ends inside
// message.content. Closing that line alone leaves later records independent.
pub(super) struct Store {
    input: String,
    rows: Vec<Value>,
}

impl Store {
    pub(super) fn new(input: String) -> Self {
        let mut lines = input.lines().peekable();
        let mut rows = Vec::new();
        while let Some(line) = lines.next() {
            rows.push(match serde_json::from_str::<Value>(line) {
            Ok(value) => json!({"ok":true,"value":value,"complete":true}),
            Err(error) if error.is_eof() => {
                let value: Value = serde_json::from_str(&format!("{line}\"}}}}")).unwrap();
                assert!(value["message"]["content"].is_string());
                // parse_many sees a missing quote before the next record as an
                // interior repair. Only a source ending here is cut (log_records.rs).
                if lines.peek().is_some() {
                    json!({"ok":true,"value":value,"complete":true})
                } else {
                    json!({"ok":true,"value":value,"complete":false,"cut":{"kind":"string","path":["message","content"]}})
                }
            }
            Err(error) => panic!("unexpected generated JSONL: {error}"),
            });
        }
        Self { input, rows }
    }

    pub(super) fn answer(&self, subject: &str) -> Option<(Value, Value)> {
        let bytes = self.input.as_bytes();
        let records = || self.rows.iter().map(|row| &row["value"]);
        let mut expected = Vec::new();
        let mut actual = Vec::new();
        match subject.strip_suffix("-text").unwrap_or(subject) {
            "ours-search-rare" | "ours-search-frequent" => {
                let (parser, path) = if subject.starts_with("ours-search-rare") {
                    (jobs::search_rare::parser(), "/message/content")
                } else {
                    (jobs::search_frequent::parser(), "/message/content/0/name")
                };
                expected.extend(records().filter_map(|row| row.pointer(path)));
                super::selection::visit(&parser, bytes, subject.ends_with("-text"), |hit| {
                    actual.push(hit)
                });
            }
            "ours-select-records" => {
                expected.extend(records().map(|row| &row["type"]));
                actual.extend(
                    jobs::record_selector()
                        .parse_many(bytes)
                        .map(|item| match item {
                            Ok(item) => canonical_of(&item.value.value.root()),
                            Err(error) => canonical_of(&error),
                        }),
                );
            }
            "ours-many" => {
                expected.extend(&self.rows);
                actual.extend(OPTIONS.parse_many(bytes).map(|item| canonical_of(&item)));
            }
            "ours-shape-records" => {
                let mut target = HashMap::new();
                for row in records() {
                    describe(row, String::new(), &mut target);
                }
                let mut kinds = HashMap::new();
                let seen = fold(bytes, &mut kinds);
                return Some((json!([seen, kinds]), json!([self.rows.len(), target])));
            }
            "ours-record-shape" => {
                let mut shapes = std::collections::HashSet::new();
                for row in records() {
                    let mut kinds = HashMap::new();
                    describe(row, String::new(), &mut kinds);
                    shapes.insert((
                        &row["type"],
                        kinds
                            .into_iter()
                            .collect::<std::collections::BTreeMap<_, _>>(),
                    ));
                }
                return Some((json!(jobs::record_shape(bytes)), json!(shapes.len())));
            }
            _ => return None,
        }
        // Compare before discarding payloads. A hit count alone hides reordered records.
        for (i, (hit, target)) in actual.iter().zip(&expected).enumerate() {
            if serde_json::from_str::<Value>(hit).as_ref().ok() != Some(*target) {
                return Some((json!([i, hit]), json!([i, target])));
            }
        }
        Some((json!(actual.len()), json!(expected.len())))
    }
}
