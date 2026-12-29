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
    assert_eq!(text.text().as_deref(), Some("tail…"));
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
