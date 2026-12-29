//! Every writer emits strict JSON, whatever spelling the input used: reading recovers leniently, writing
//! never does (`rust/AGENTS.md`, the strict-output rule). Each lenient input is recovered, written by every
//! writer and by `repair`, and the output must parse under serde_json's strict grammar.
#![cfg(feature = "std")]
#![allow(
    clippy::disallowed_methods,
    reason = "tests judge by the standard library"
)]

use partial_json_repair::AzaJsonParser;

const LENIENT: &[&str] = &[
    "[NaN, Infinity, -Infinity]",
    "[.5, 5., +1, 01, 0x1F, 1e999, -0]",
    "{'single': 'quoted', bare: word}",
    "{\"a\": undefined, \"b\": True, \"c\": None}",
    "[1, 2, 3,]",
    "{\"raw\": \"tab\there\u{1}ctl\"}",
    "{\"lone\": \"\\ud800 end\"}",
    "// comment\n{\"k\": 1 /* inline */}",
    "{\"cut\": [1, {\"x\": \"unfinished",
];

fn strict(text: &str, what: &str, input: &str) {
    // `IgnoredAny` checks the RFC 8259 grammar only: `1e999` is a JSON number, which a `Value`
    // refuses solely because it overflows a double.
    if let Err(error) = serde_json::from_str::<serde::de::IgnoredAny>(text) {
        panic!("{what} wrote non-strict JSON for {input:?}: {text:?} ({error})");
    }
}

#[test]
fn every_writer_emits_strict_json_for_lenient_input() {
    let parser = AzaJsonParser::default();
    for input in LENIENT {
        let parsed = parser
            .parse(input.as_bytes())
            .unwrap_or_else(|failure| panic!("{input:?} recovers: {failure:?}"));
        let root = parsed.value.root();
        strict(
            &partial_json_repair::to_string(&root).expect("writes"),
            "to_string",
            input,
        );
        strict(
            &partial_json_repair::to_string_pretty(&root).expect("writes"),
            "to_string_pretty",
            input,
        );
        let bytes = partial_json_repair::to_vec(&root).expect("writes");
        strict(&String::from_utf8(bytes).expect("UTF-8"), "to_vec", input);
        let repaired = parser
            .repair(input.as_bytes())
            .unwrap_or_else(|failure| panic!("{input:?} repairs: {failure:?}"));
        let text = repaired
            .value
            .as_str()
            .expect("repair text is UTF-8")
            .to_owned();
        strict(&text, "repair", input);
    }
}
