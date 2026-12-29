//! Named presets give TypeScript's `STRICT`, `COMPAT` and `LLM_FULL` answers on the inputs that
//! set each apart from the default.

#![cfg(feature = "serde")]

use partial_json_repair::AzaJsonParser;
use serde_json::{Value, json};

fn read(parser: &AzaJsonParser, text: &str) -> Option<Value> {
    parser
        .parse_typed::<Value>(text)
        .ok()
        .map(|success| success.value.value)
}

#[test]
fn strict_refuses_repairs_but_keeps_what_json_allows() {
    let strict = AzaJsonParser::strict();
    assert_eq!(read(&strict, "{'a':1}"), None);
    assert_eq!(read(&strict, r#"{"a":1,}"#), None);
    assert_eq!(read(&strict, r#"{"a":1"#), None);
    assert_eq!(
        read(&strict, "\u{feff}{\"a\":1,\"a\":2}"),
        Some(json!({"a": 2}))
    );
    assert_eq!(
        read(&AzaJsonParser::default(), "{'a':1}"),
        Some(json!({"a": 1}))
    );
}

#[test]
fn compat_reads_legacy_numbers_and_root_words() {
    let compat = AzaJsonParser::compat();
    assert_eq!(read(&compat, r#"{"n":0123}"#), Some(json!({"n": 123})));
    assert_eq!(read(&compat, "invalid"), Some(json!("invalid")));
    assert_ne!(
        read(&AzaJsonParser::default(), r#"{"n":0123}"#),
        Some(json!({"n": 123}))
    );
}

#[test]
fn llm_full_drops_dangerous_keys() {
    let text = r#"{"__proto__":1,"b":2}"#;
    assert_eq!(
        read(&AzaJsonParser::llm_full(), text),
        Some(json!({"b": 2}))
    );
    assert_eq!(
        read(&AzaJsonParser::default(), text),
        Some(json!({"__proto__": 1, "b": 2}))
    );
}
