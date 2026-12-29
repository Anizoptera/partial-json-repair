//! The strict path must produce the same value as `JSON.parse`, spelled the same way.
//!
//! The fixture is RECORDED from the JavaScript side rather than written by hand: hand-written
//! expectations encode what the author believed the other implementation does, which is exactly the
//! belief under test. Each line is the document as a JSON string literal, a tab, and the canonical
//! form the TypeScript serialiser produced for `JSON.parse` of it.
//!
//! The documents are every strictly-valid input in the corpus, plus a handful of grammar shapes the
//! corpus is thin on — a duplicate key, integer-like keys, a surrogate pair, controls, an integer
//! past a double's reach, and the exponential boundaries.

use core::num::NonZeroUsize;
use partial_json_repair::{
    AzaJsonDiagnosticsMode, AzaJsonParseFailure, AzaJsonParser, AzaJsonSwitchableRepair,
    canonical_of,
};

#[test]
fn matches_json_parse() {
    let options = AzaJsonParser {
        // `JSON.parse` holds one member per key.
        duplicate_keys: partial_json_repair::AzaJsonDuplicateKeys::Resolve,
        ..AzaJsonParser::default()
    };
    let mut checked = 0;
    let mut wrong = Vec::new();
    for line in include_str!("../js-strict-values.txt").lines() {
        let Some((literal, expected)) = line.split_once('\t') else {
            continue;
        };
        // The literal is unescaped by this crate's own string reader; a failure there is reported
        // as a fixture problem rather than mistaken for a value mismatch.
        let document = serde_free_unquote(literal);
        checked += 1;
        match options.parse(&*document).map(|read| read.value) {
            Ok(value) => {
                let actual = canonical_of(&value);
                if actual != expected {
                    wrong.push(format!(
                        "{literal}\n  expected {expected}\n  actual   {actual}"
                    ));
                }
            }
            Err(e) => wrong.push(format!(
                "{literal}\n  expected {expected}\n  refused  {e:?}"
            )),
        }
    }
    assert!(
        checked > 50,
        "fixture did not load: only {checked} documents"
    );
    assert!(
        wrong.is_empty(),
        "{} of {checked} disagree:\n{}",
        wrong.len(),
        wrong.join("\n")
    );
}

#[test]
fn a_strict_stop_keeps_the_container_prefix() {
    let parser = AzaJsonParser {
        diagnostics: AzaJsonDiagnosticsMode::On,
        recover: AzaJsonParser::default()
            .recover
            .without(AzaJsonSwitchableRepair::UnclosedObject),
        max_errors: NonZeroUsize::MIN,
        ..AzaJsonParser::default()
    };
    let failed = parser
        .parse(r#"[{"name": "John""#)
        .expect_err("the unclosed object is refused");
    let AzaJsonParseFailure::PolicyRefused {
        recovered: Some(partial_json_repair::AzaJsonRecovery { value, .. }),
        ..
    } = failed.failure
    else {
        panic!("expected a refused prefix, got {:?}", failed.failure);
    };
    assert_eq!(canonical_of(&value), r#"[{"name":"John"}]"#);
}

#[test]
fn refused_literal_keeps_its_spelling_and_the_next_record() {
    let parser = AzaJsonParser {
        recover: partial_json_repair::AzaJsonRecoverSwitches::DEFAULT
            .without(AzaJsonSwitchableRepair::NonJsonLiteral),
        ..AzaJsonParser::default()
    };
    for word in ["-Infinity", "Infinity", "NaN", "undefined"] {
        let input = format!("{word}\n{{}}\n");
        let check = |items: Vec<partial_json_repair::AzaJsonStreamItem<'_>>| {
            let [Err(first), Ok(second)] = items.as_slice() else {
                panic!("{word}: {items:?}");
            };
            let AzaJsonParseFailure::PolicyRefused {
                recovered: Some(first),
                ..
            } = &first.failure
            else {
                panic!("{word}: {first:?}");
            };
            assert_eq!(canonical_of(&first.value), format!(r#""{word}""#));
            assert_eq!(canonical_of(&second.value), "{}");
        };
        check(parser.parse_many(input.as_str()).collect());
        for split in 0..=input.len() {
            let mut stream = partial_json_repair::AzaJsonStreamParser::new(parser.clone());
            let mut items: Vec<_> = stream.feed(&input[..split]).collect();
            items.extend(stream.feed(&input[split..]));
            items.extend(stream.end());
            check(items.into_iter().collect());
        }
    }
}

#[test]
fn refused_quoted_tokens_finish_before_the_stream_releases_recovery() {
    for text in [r#"{"a":'kept',"b":2}"#, r#"{'kept':1,"b":2}"#] {
        let parser = AzaJsonParser::strict();
        let whole = parser.parse(text).expect_err("strict refuses quotes");
        let AzaJsonParseFailure::PolicyRefused {
            recovered: Some(expected),
            ..
        } = whole.failure
        else {
            panic!("whole input must retain its refused prefix");
        };
        for split in 0..=text.len() {
            let mut stream = partial_json_repair::AzaJsonStreamParser::new(parser.clone());
            let mut items: Vec<_> = stream.feed(&text[..split]).collect();
            items.extend(stream.feed(&text[split..]));
            items.extend(stream.end());
            let failed = items
                .first()
                .expect("terminal refusal")
                .as_ref()
                .expect_err("strict refusal");
            let AzaJsonParseFailure::PolicyRefused {
                recovered: Some(actual),
                ..
            } = &failed.failure
            else {
                panic!("{text} at split {split} lost refused recovery: {failed:?}");
            };
            assert_eq!(
                canonical_of(&actual.value),
                canonical_of(&expected.value),
                "split {split}"
            );
            assert_eq!(actual.completion, expected.completion, "split {split}");
        }
    }
}

/// Reads a JSON string literal into the text it denotes, without a JSON library.
///
/// The crate's own reader would be circular here — a bug in it would corrupt the input and the
/// expectation at once, and the test would pass. This handles only what the fixture generator
/// emits: `JSON.stringify` of a string.
fn serde_free_unquote(literal: &str) -> String {
    let inner = literal
        .strip_prefix('"')
        .and_then(|s| s.strip_suffix('"'))
        .expect("fixture column is a quoted literal");
    let mut out = String::new();
    let mut chars = inner.chars();
    while let Some(c) = chars.next() {
        if c != '\\' {
            out.push(c);
            continue;
        }
        match chars.next().expect("escape has a body") {
            'n' => out.push('\n'),
            'r' => out.push('\r'),
            't' => out.push('\t'),
            'b' => out.push('\u{8}'),
            'f' => out.push('\u{c}'),
            'u' => {
                let hex: String = chars.by_ref().take(4).collect();
                let code = u32::from_str_radix(&hex, 16).expect("four hex digits");
                // A surrogate reaching here is one the generator escaped; it is re-emitted as the
                // same escape so the document handed to recovery is byte-identical to the source.
                match char::from_u32(code) {
                    Some(ch) => out.push(ch),
                    None => out.push_str(&format!("\\u{hex}")),
                }
            }
            other => out.push(other),
        }
    }
    out
}
