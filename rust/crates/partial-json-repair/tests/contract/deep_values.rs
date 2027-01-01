//! A value as deep as the input allows must survive every operation on it: a native stack overflow
//! aborts the process, so nothing is recovered or reported (rust/AGENTS.md "Core constraints").
//! Each operation runs on its own value so an abort names the operation; every test also drops its
//! values, so `Drop` is covered by all of them.

use partial_json_repair::{AzaJson, AzaJsonParser, canonical_of, stringify};

const DEPTH: usize = 100_000;

/// Arrays and objects alternating, so both containers' paths run; parsed and detached, which covers
/// the parse and `into_owned` walks too.
fn deep() -> partial_json_repair::AzaJsonDocument<'static> {
    let parser = AzaJsonParser {
        max_depth: core::num::NonZeroUsize::MAX,
        ..AzaJsonParser::default()
    };
    let text = format!(
        "{}null{}",
        "[{\"a\":".repeat(DEPTH / 2),
        "}]".repeat(DEPTH / 2)
    );
    parser
        .parse(text.as_str())
        .expect("deep arrays parse")
        .value
        .into_owned()
}

/// `const` compares the instance against the schema's value; both are input of any depth.
#[cfg(feature = "schema")]
#[test]
fn schema_const_comparison() {
    let constant = deep();
    let schema = partial_json_repair::AzaJsonDocument::object([("const".into(), constant.root())]);
    // Departures are computed only for a requested report, so the report is what reaches `const`.
    let parser = AzaJsonParser {
        max_depth: core::num::NonZeroUsize::MAX,
        diagnostics: partial_json_repair::AzaJsonDiagnosticsMode::On,
        ..AzaJsonParser::default()
    };
    let text = format!(
        "{}null{}",
        "[{\"a\":".repeat(DEPTH / 2),
        "}]".repeat(DEPTH / 2)
    );
    let report = parser
        .project_with(schema.root(), text.as_str())
        .expect("deep instance")
        .diagnostics
        .expect("report")
        .schema
        .expect("schema report");
    assert!(report.departures.is_empty(), "{:?}", report.departures);
    // The deepest leaf differs, so a match proves the comparison reached the bottom.
    let other = text.replacen("null", "1", 1);
    let departures = parser
        .project_with(schema.root(), other.as_str())
        .expect("deep instance")
        .diagnostics
        .expect("report")
        .schema
        .expect("schema report")
        .departures;
    assert_eq!(departures.len(), 1, "{departures:?}");
}

#[test]
fn clone_and_equality() {
    let value = deep();
    assert!(value.clone() == value);
}

#[test]
fn detach_deep_open_view() {
    let depth = 4096;
    let parser = AzaJsonParser {
        max_depth: core::num::NonZeroUsize::MAX,
        cut_suffix: "…".into(),
        ..AzaJsonParser::default()
    };
    let input = format!("{}\"tail", "[{\"a\":".repeat(depth / 2));
    let mut stream = partial_json_repair::AzaJsonStreamParser::new(parser).viewed();
    stream.feed(input.as_str()).for_each(drop);
    // Detaching a preview must not abort a process that accepted this nesting depth, nor cut it:
    // both the copied view and the open view's copy keep every level the parser accepted.
    let copied = stream.view().expect("view").expect("root").detach().value;
    let detached = stream.open_view().expect("open root").to_owned();
    assert_eq!(copied, detached, "the copied view keeps every level");
    let mut node = detached.root();
    for _ in 0..depth / 2 {
        let AzaJson::Array(items) = node else {
            panic!("array")
        };
        let Some(AzaJson::Object(members)) = items.get(0) else {
            panic!("object")
        };
        node = members.get("a").expect("open member");
    }
    let AzaJson::String(text) = node else {
        panic!("growing string")
    };
    assert_eq!(text.as_str(), Some("tail…"));
}

#[test]
fn stringify_deep() {
    assert!(stringify(deep().root()).is_ok());
}

#[test]
fn canonical() {
    assert!(!canonical_of(&deep()).is_empty());
}

#[test]
fn debug() {
    assert!(format!("{:?}", deep()).ends_with("])"));
}

/// Serde recursion is the caller's (`serde_json::Value` recurses once per level in its own
/// `Deserialize`), so it cannot be made iterative here; what bounds it is the parser's `max_depth`
/// cut, reported in `limited`. This holds the default to half the stack of a spawned Rust thread
/// (2 MiB), on input far deeper than the default allows. Measured debug need: under 512 KiB.
#[test]
fn default_depth_deserializes_recursively_on_a_small_stack() {
    let worker = std::thread::Builder::new()
        .stack_size(1024 * 1024)
        .spawn(|| {
            let input = "[".repeat(100_000);
            let value = partial_json_repair::parse(input.as_str())
                .expect("cut at max_depth")
                .value;
            let _: serde_json::Value = value.deserialize().expect("nested arrays").value;
        });
    assert!(worker.expect("spawn").join().is_ok());
}

/// `depth` lists and objects in each other, with so many strings before and behind the one inside each, and `inner` in the
/// innermost.
fn nested(depth: usize, before: usize, behind: usize, objects: bool, inner: &str) -> String {
    let object = |level: usize| objects && level % 2 == 1;
    let mut text = String::new();
    for level in 0..depth {
        text.push(if object(level) { '{' } else { '[' });
        for place in 0..before {
            if object(level) {
                text.push_str(&format!("\"b{place}\":"));
            }
            text.push_str(&format!("\"{level}\","));
        }
        if object(level) {
            text.push_str("\"in\":");
        }
    }
    text.push_str(inner);
    for level in (0..depth).rev() {
        for place in 0..behind {
            text.push(',');
            if object(level) {
                text.push_str(&format!("\"c{place}\":"));
            }
            text.push_str(&format!("\"{level}\""));
        }
        text.push(if object(level) { '}' } else { ']' });
    }
    text
}

/// The reader keeps 64 open containers beside its loop and more behind the values, where both move as either grows. What
/// is open also moves into the values where the clean read stops. Depths stand on both sides of each such step, with
/// values that grow before, between and behind them.
#[test]
fn containers_open_while_their_places_move_close_as_what_they_are() {
    // Miri looks for reads of places nobody wrote, and a few depths pass every step.
    let depths: &[usize] = if cfg!(miri) {
        &[64, 65, 130]
    } else {
        &[
            1, 2, 62, 63, 64, 65, 66, 67, 127, 128, 129, 130, 131, 257, 400, 511,
        ]
    };
    let written = |value: &partial_json_repair::AzaJsonDocument<'_>| {
        partial_json_repair::to_string(value).expect("a value is written")
    };
    for &depth in depths {
        for (before, behind) in [(0, 0), (1, 0), (0, 1), (3, 2), (0, 90), (40, 0)]
            .into_iter()
            .step_by(if cfg!(miri) { 3 } else { 1 })
        {
            for objects in [false, true] {
                let what = format!("{depth} deep, {before} before, {behind} behind, {objects}");
                let text = nested(depth, before, behind, objects, "null");
                let parser = AzaJsonParser::default();
                let read = parser.parse(text.as_str()).expect("clean JSON");
                assert_eq!(written(&read.value), text, "{what}");

                // Recovery goes on from the innermost, and closes what the text leaves open.
                let damaged = nested(depth, before, behind, objects, "/* left out */ 'x'");
                let repaired = nested(depth, before, behind, objects, "\"x\"");
                let read = parser.parse(damaged.as_str()).expect("one repaired string");
                assert_eq!(written(&read.value), repaired, "{what}, damaged");
                let open = nested(depth, before, 0, objects, "null");
                let cut = &open[..open.len() - depth];
                let read = parser.parse(cut).expect("closers are supplied");
                assert_eq!(written(&read.value), open, "{what}, cut");

                // Records behind each other, each as deep.
                let lines = format!("{text}\n{text}\n{text}\n");
                let records: Vec<_> = parser
                    .parse_many(lines.as_str())
                    .map(|record| written(&record.expect("a record").value))
                    .collect();
                assert_eq!(records, [text.as_str(); 3], "{what}, records");

                // Exactly the depth a caller allows is read whole, one less is not.
                for (allowed, whole) in [(depth, true), (depth - 1, false)] {
                    let Some(max_depth) = core::num::NonZeroUsize::new(allowed) else {
                        continue;
                    };
                    let parser = AzaJsonParser {
                        max_depth,
                        ..AzaJsonParser::default()
                    };
                    let read = parser.parse(text.as_str());
                    let same = read.is_ok_and(|read| written(&read.value) == text);
                    assert_eq!(same, whole, "{what}, {allowed} allowed");
                }
            }
        }
    }
}

/// A growing document resumes inside the innermost open container after each piece.
#[test]
fn a_deep_value_arrives_the_same_in_pieces() {
    for depth in [63, 64, 65, 66, 129, 200] {
        let text = nested(depth, 1, 1, true, "[1,2]");
        let whole = partial_json_repair::parse(text.as_str())
            .expect("clean JSON")
            .value;
        for piece in [1, 2, 7, 64, 333] {
            let mut stream = partial_json_repair::AzaJsonStreamParser::default();
            let mut roots = Vec::new();
            for bytes in text.as_bytes().chunks(piece) {
                roots.extend(
                    stream
                        .feed(bytes)
                        .map(|root| root.expect("clean JSON").value.into_owned()),
                );
            }
            roots.extend(
                stream
                    .end()
                    .map(|root| root.expect("clean JSON").value.into_owned()),
            );
            assert_eq!(roots.len(), 1, "{depth} deep in pieces of {piece}");
            assert_eq!(roots[0], whole, "{depth} deep in pieces of {piece}");
        }
    }
}
