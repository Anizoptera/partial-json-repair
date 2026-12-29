//! Check every feed in place. Only the first unequal prefix needs to
//! cross the pipe, except where the default-feature reader shares targets.
use super::prefix::Prefix;
use crate::OPTIONS;
use crate::jobs::{SCHEMA_READING, TRANSCRIPT_SCHEMA};
use partial_json_repair::{self as p, canonical_of};
use serde_json::{Value, json};

// Project the caller's schema on the source tree. Only ancestors of the
// open slot are partial. Other members are finished or still absent.
fn partial(value: &Value, schema: &Value, path: Option<&[Value]>) -> Value {
    let Some(path) = path else {
        return json!(["done", value]);
    };
    if let Some(items) = value.as_array() {
        return Value::Array(
            items
                .iter()
                .enumerate()
                .map(|(i, item)| partial(item, &schema["items"], path.strip_prefix(&[json!(i)])))
                .collect(),
        );
    }
    if value.is_object() {
        return Value::Object(
            schema["properties"]
                .as_object()
                .unwrap()
                .iter()
                .map(|(name, field)| {
                    let child = value.get(name).map_or(Value::Null, |v| {
                        partial(v, field, path.strip_prefix(&[json!(name)]))
                    });
                    (name.clone(), child)
                })
                .collect(),
        );
    }
    json!(["string", value])
}

/// Where `path` leads on a screen that draws only what a change names.
fn place<'s, 'v>(
    screen: &'s mut Value,
    path: impl Iterator<Item = p::AzaJsonPathStep<'v>>,
) -> &'s mut Value {
    path.fold(screen, |at, step| match step {
        p::AzaJsonPathStep::Key(name) => &mut at[name.as_str().unwrap()],
        p::AzaJsonPathStep::Index(index) => {
            let items = at.as_array_mut().unwrap();
            if index == items.len() {
                items.push(Value::Null);
            }
            &mut items[index]
        }
    })
}

fn node(node: p::AzaJsonPartialNode<'_, '_>) -> Value {
    use p::AzaJsonPartialState as S;
    match node.state() {
        S::Absent => Value::Null,
        S::Done(value) => json!(["done", decoded(&canonical_of(&value))]),
        S::String(text) => json!(["string", text.as_str()]),
        S::Array(items) => Value::Array(items.map(self::node).collect()),
        S::Object(fields) => Value::Object(
            fields
                .map(|(name, field)| (name.as_str().unwrap().into(), self::node(field)))
                .collect(),
        ),
    }
}

fn decoded(text: &str) -> Value {
    serde_json::from_str(text).expect("canonical generated view")
}

fn pair(value: String, cut: Option<&p::AzaJsonCut>) -> Value {
    Value::Array(vec![
        decoded(&value),
        cut.map_or(Value::Null, |c| decoded(&canonical_of(c))),
    ])
}

pub(crate) fn supports(subject: &str) -> bool {
    matches!(
        subject,
        "ours-view"
            | "ours-open-view"
            | "ours-read-view"
            | "ours-change-view"
            | "ours-schema-view"
            | "ours-schema-change"
    )
}

pub(super) fn check(subject: &str, bytes: &[u8], plan: &str, outcome: &str) -> (String, String) {
    let share = subject == "ours-view" && plan == "4096";
    compare(subject, bytes, &crate::chunk_plan(plan), outcome, share)
}

// Counter checks use the timed call's actual plan. Only replay needs
// the full sequence for a second build sharing these expectations.
pub(crate) fn matches(subject: &str, case: &str, bytes: &[u8]) -> Option<bool> {
    // The profiler owns only this input. A fixture needing another file
    // as its reference must stay unchecked here.
    let input = std::str::from_utf8(bytes).ok()?;
    let fixtures = std::collections::BTreeMap::new();
    let source = super::expected(case, input, &fixtures)?;
    let target = super::outcome(case, &source);
    let (observed, wanted) = compare(subject, bytes, &crate::CHUNK, &target, false);
    Some(observed == wanted)
}

fn compare(
    subject: &str,
    bytes: &[u8],
    plan: &[usize],
    outcome: &str,
    share: bool,
) -> (String, String) {
    let mut stream = p::AzaJsonStreamParser::new(OPTIONS.clone()).viewed();
    let open = subject == "ours-open-view";
    let read = subject == "ours-read-view";
    let changes = subject == "ours-schema-change";
    let mut screen = Value::Null;
    let schema = (changes || subject.ends_with("schema-view")).then(|| decoded(TRANSCRIPT_SCHEMA));
    let mut source = Prefix::default();
    let mut actual = Vec::new();
    let mut expected = Vec::new();
    let mut items = Vec::new();
    let mut start = 0;
    let mut count = 0;
    for &len in plan.iter().cycle() {
        if start == bytes.len() {
            break;
        }
        let end = (start + len).min(bytes.len());
        let chunk = &bytes[start..end];
        let mut target = source.snapshot(&bytes[..end]);
        let closed = target[1].is_null();
        if let Some(schema) = &schema {
            target = partial(
                &target[0],
                schema,
                target[1]["path"].as_array().map(Vec::as_slice),
            );
        }
        let before = items.len();
        items.extend(stream.feed(chunk).map(|item| decoded(&canonical_of(&item))));
        let view = if changes {
            SCHEMA_READING.with(|reading| {
                for change in stream.partial_changes(reading) {
                    *place(&mut screen, change.path()) = node(change.node);
                }
            });
            Some(screen.clone())
        } else if open {
            target = target[0].take();
            stream
                .open_view()
                .map(|view| decoded(&canonical_of(&view.to_owned().root())))
        } else {
            stream
                .view()
                .ok()
                .flatten()
                .filter(|v| v.value_index == 0 && v.completion().limited.is_empty())
                .map(|v| {
                    if read {
                        let text = v.value.last_leaf().and_then(|leaf| leaf.text());
                        let walked = crate::jobs::newest_text(v.value.clone());
                        if text != walked {
                            return json!({"lastText": text, "byChildren": walked});
                        }
                    }
                    let cut = v.completion().cut.as_deref();
                    if schema.is_none() {
                        return pair(canonical_of(&v.value), cut);
                    }
                    SCHEMA_READING
                        .with(|r| node(OPTIONS.project_partial(r, v.value.clone(), cut).root()))
                })
        };
        let fed = items.len() - before;
        // Only the lending open view releases a just-delivered root.
        if closed && open {
            target = Value::Null;
        }
        let observed = view.unwrap_or(Value::Null);
        // A comma may still join a root that ends the text to a list, so its reader
        // may wait for the end; `items` below then holds it once.
        let due = usize::from(closed && !(fed == 0 && end == bytes.len()));
        let differs = observed != target || fed != due;
        if share || (differs && actual.is_empty()) {
            actual.push(json!([end, fed, observed]));
            expected.push(json!([end, due, target]));
        }
        count += 1;
        start = end;
    }
    items.extend(stream.end().map(|item| decoded(&canonical_of(&item))));
    (
        json!([count, actual, items]).to_string(),
        json!([count, expected, [decoded(outcome)]]).to_string(),
    )
}
