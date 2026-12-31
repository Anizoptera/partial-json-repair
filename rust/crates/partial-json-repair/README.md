# partial-json-repair

Get the data out of JSON that serde_json would reject: model replies, logs, streams cut off mid-value. Request a repair report when you need to see what changed. It never passes a cut-off value off as complete.

It handles cut-off values, missing or trailing commas, comments, single quotes, unquoted keys, JavaScript literals (`NaN`, `undefined`), hex and other non-JSON numbers, JSON wrapped in prose or a code fence, malformed UTF-8 and lone surrogates.

Rust defaults favor speed and low resource use for each operation. Enable extra capabilities as needed. The default `std` feature includes optimized readers. Set `default-features = false` for `no_std` with `alloc`. The examples below use `serde` for typed results.

```toml
[dependencies]
partial-json-repair = { version = "0.1", features = ["serde"] }
```

## Show streamed model output while it arrives

Feed each chunk, then render the current reading. A field shows as soon as its text starts and grows as text arrives. Each finished value is also returned once by `feed`.

```rust
use partial_json_repair::AzaJsonStreamParser;

let mut stream = AzaJsonStreamParser::default().viewed();
let mut shown = Vec::new();
for chunk in [r#"{"answer": "Paris is"#, r#" the capital"}"#] {
    stream.feed(chunk).for_each(drop);
    if let Ok(Some(reading)) = stream.view()
        && let Some(answer) = reading.value.get("answer").and_then(|answer| answer.text())
    {
        shown.push(answer.into_owned());
    }
}
assert_eq!(shown, ["Paris is", "Paris is the capital"]);
```

Redrawing only what changed is cheaper. `changes` tells what the last chunk added, and applying every change in order always gives the current reading:

```rust
use partial_json_repair::{AzaJsonChangeKind, AzaJsonStreamParser};

let mut stream = AzaJsonStreamParser::default().viewed();
let mut appended = Vec::new();
for chunk in [r#"{"answer": "Paris is"#, " the", r#" capital"}"#] {
    stream.feed(chunk).for_each(drop);
    for change in stream.changes() {
        match change.kind {
            // Draw all of it anew: the first look, a finished value, or damage read another way.
            AzaJsonChangeKind::Whole(_value) => {}
            // Append to the text at `change.path()`.
            AzaJsonChangeKind::Text { added, .. } => appended.push(added.as_str().map(str::to_owned)),
            // Insert at `change.path()`, or mark it as finished.
            AzaJsonChangeKind::Added { .. } | AzaJsonChangeKind::Closed(_) => {}
        }
    }
}
assert_eq!(appended, [Some(" the".to_owned())]);
```

## Turn a finished reply into a struct

`parse_typed` repairs the reply, pulls it out of prose or a fence, and converts it. A cut reply is an error carrying what was recovered, never a struct built from a prefix.

```rust
#[derive(serde::Deserialize, Debug, PartialEq)]
struct Order {
    id: u32,
    note: String,
}

let reply = "Sure! Here it is:\n```json\n{id: 7, 'note': \"ok\",}\n```";
let order: Order = partial_json_repair::parse_typed(reply)?.value.value;
assert_eq!(order, Order { id: 7, note: "ok".into() });
# Ok::<(), partial_json_repair::AzaJsonTypedFailure<'static>>(())
```

`from_str`, `from_slice` and `from_reader` keep serde_json's promise instead: strict JSON, whole input. Damaged input is an error that still carries the recovered value, so swapping a serde_json import never accepts damage silently.

```rust
# #[derive(serde::Deserialize)]
# struct Order { id: u32 }
let refused = partial_json_repair::from_str::<Order>(r#"{"id": 7,}"#);
assert!(matches!(
    refused,
    Err(partial_json_repair::AzaJsonTypedFailure::NotStrict { recovered: Some(_), .. })
));
```

## Read records from a log

Each record converts on its own with the byte offset where it ends; a damaged record fails alone and reading goes on.

```rust
#[derive(serde::Deserialize)]
struct Event {
    id: u32,
}

let log = "{\"id\":1}\n{\"id\":\"two\"}\n{\"id\":3";
let parser = partial_json_repair::AzaJsonParser::default();
let results: Vec<_> = parser.records::<Event, _>(log.as_bytes()).collect();
assert_eq!(results[0].as_ref().map(|event| (event.converted.value.id, event.end)).ok(), Some((1, 8)));
assert!(results[1].is_err()); // "two" is no number
assert!(results[2].is_err()); // cut off: never a record built from a prefix
```

## Read one field out of a large text

Build the selection once and call `get` per input: it skips everything off the path, and only damage makes it read more.

```rust
# #[cfg(feature = "select")] {
use partial_json_repair::{AzaJsonParser, AzaJsonPathSegment};

let path = AzaJsonPathSegment::pointer("/user/name").expect("a JSON pointer");
let name = AzaJsonParser::default().select(vec![path]).expect("a valid path").stop_after_matches();
for input in [r#"{"user":{"name":"Ada"},"log":[1,2]}"#, r#"{user: {name: 'Ada'"#] {
    let found = name.get(input.as_bytes()).value().ok().flatten();
    assert_eq!(found.as_ref().and_then(|name| name.root().text()).as_deref(), Some("Ada"));
}
# }
```

## Look something up in a parsed value

`get` and `item` lead to a place in the value and build nothing on the way. Ask the last one for its `number`, `text` or `value`:

```rust
let order = partial_json_repair::parse(r#"{"items":[{"id":7,"name":"tea"}]}"#).expect("a value").value;
let item = order.get("items").and_then(|items| items.item(0));
assert_eq!(item.and_then(|item| item.get("id")?.number()), Some(7.0));
assert_eq!(item.and_then(|item| item.get("name")?.text()), Some("tea"));
```

## Features

| Feature | Adds |
| --- | --- |
| `std` (default) | Optimized readers and standard library support |
| `std` + `serde` | `from_reader`, `records`, `to_writer` |
| `serde` | `parse_typed`, `from_str`, `from_slice`, `AzaJson` as a `Deserializer` |
| `report` | Repair reports and metrics, when `diagnostics` asks for them |
| `safe-text` | Set `safe_text` to remove hidden controls from decoded keys and strings before key policy and replace isolated surrogates with U+FFFD |
| `select` | Selecting paths, skipping subtrees and fragment streams |
| `merge` | `merge_objects`: write new members into a stored object, copying the rest |
| `shape`, `record-shape` | What unknown data looks like, and a fingerprint of a record's structure |
| `edit` | `AzaJsonEditable`: change a recovered value and write it back |
| `unread` | `parse_typed_listing_unread`: every member the type has no field for |
| `schema`, `derive` | Recovery steered by a JSON Schema, or by `#[derive(AzaJsonRecover)]` |
| `async` | Streams over `futures_core::Stream` sources, with no executor chosen for you |
| `preview` | Partial readings delivered as stream items, so you do not have to poll `view()` |
| `normalize`, `normalize-json` | Caller-declared field mapping, and mappings read from JSON |
| `transfer-encode`, `transfer-decode` | Sending a value that is still arriving to another process as incremental updates |

License: Apache-2.0.
