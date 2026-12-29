//! What `stringify` writes, and what it writes as `null` because JSON cannot spell it.
//!
//! Every row parses damaged input and encodes what came back, because that is the only value a
//! caller of this ever has. The pairs pin the SPELLING — a round trip alone would pass on text no
//! other parser accepts, which is the failure mode that matters here.

use core::num::NonZeroUsize;
use partial_json_repair::{
    AzaJsonEncodingFailure, AzaJsonParser, AzaJsonStringifyOptions, canonical_of, stringify,
};

fn encoded(input: &str) -> String {
    let options = AzaJsonParser::default();
    let value = options.parse(input).expect("input recovers").value;
    stringify(value.root())
        .expect("value has a JSON spelling")
        .text
}

/// The text is JSON, and reading it back gives the same value.
fn round_trips(input: &str) {
    let options = AzaJsonParser::default();
    let once = options.parse(input).expect("input recovers").value;
    let text = stringify(once.root())
        .expect("value has a JSON spelling")
        .text;
    let twice = options
        .parse(text.as_str())
        .expect("encoded text recovers")
        .value;
    assert_eq!(canonical_of(&once), canonical_of(&twice), "for {input:?}");
}

#[test]
fn writes_recovered_documents() {
    for (input, expected) in [
        ("{\"a\":1}", "{\"a\":1}"),
        // Repairs are invisible in the output: the point of encoding is that the damage is gone.
        ("{'a': 1, 'b': [2,3,],}", "{\"a\":1,\"b\":[2,3]}"),
        ("{\"a\": \"unclosed", "{\"a\":\"unclosed\"}"),
        ("[]", "[]"),
        ("{}", "{}"),
        ("[[],{},[{}]]", "[[],{},[{}]]"),
        // Repeats the default kept are written as read, in source order.
        ("{\"a\":1,\"b\":2,\"a\":3}", "{\"a\":1,\"b\":2,\"a\":3}"),
        // An integer past a double's reach keeps its digits rather than rounding.
        (
            "{\"n\":123456789012345678901}",
            "{\"n\":123456789012345678901}",
        ),
        ("[1e400,-1e400]", "[1e400,-1e400]"),
        // Escapes are rewritten to the shortest form that spells the same string.
        ("[\"\\u0041\\n\\t\\\"\"]", "[\"A\\n\\t\\\"\"]"),
        ("[\"\\ud83d\\ude00\"]", "[\"\u{1f600}\"]"),
        // A lone surrogate has no `str` to hold it and is escaped rather than replaced.
        ("[\"\\ud800\"]", "[\"\\ud800\"]"),
        // A lone surrogate must not change how adjacent valid pairs are emitted.
        ("[\"\\ud800\\ud83d\\ude00\"]", "[\"\\ud800😀\"]"),
        ("[\"\\ud83d\\ude00\\ud800\"]", "[\"😀\\ud800\"]"),
        ("[1e21,1e-7,0.1]", "[1e+21,1e-7,0.1]"),
    ] {
        assert_eq!(encoded(input), expected, "for {input:?}");
        round_trips(input);
    }
}

/// The one value that does NOT round-trip: JSON cannot spell a negative zero, so the sign goes.
///
/// Not a refusal, because no data JSON could have carried is lost — but it is the single place the
/// encoded text and the parsed value stop agreeing, so it is pinned rather than left to be
/// rediscovered.
#[test]
fn negative_zero_loses_its_sign() {
    assert_eq!(encoded("[-0]"), "[0]");
    let options = AzaJsonParser::default();
    let once = options.parse("[-0]").expect("recovers").value;
    let twice = options.parse("[0]").expect("recovers").value;
    assert_eq!(canonical_of(&once), "[#-0]");
    assert_eq!(canonical_of(&twice), "[0]");
}

/// A value JavaScript has and JSON does not is written as `null` and listed at its path, the rest
/// of the document still written; `fail_fast` refuses there instead.
#[test]
fn replaces_what_json_cannot_spell() {
    // A reader that keeps JavaScript values: `locations` runs our reader, while the default
    // `parse` reads damaged input through the copy, which gives `null` for `NaN` and the
    // infinities (its answer, `rust/AGENTS.md`), leaving nothing for `stringify` to replace.
    let options = AzaJsonParser {
        locations: true,
        ..AzaJsonParser::default()
    };
    for (input, kind, path, text) in [
        ("undefined", "undefined", "", "null"),
        ("[NaN,2]", "nan", "0", "[null,2]"),
        (
            "{\"a\":[1,-Infinity],\"b\":3}",
            "infinity",
            "\"a\",1",
            "{\"a\":[1,null],\"b\":3}",
        ),
    ] {
        let value = options.parse(input).expect("input recovers").value;
        let written = stringify(value.root()).expect("written with a null");
        assert_eq!(written.text, text, "for {input:?}");
        let [issue] = written.replaced.as_slice() else {
            panic!("expected one replaced part for {input:?}");
        };
        assert_eq!(issue.value_kind.as_str(), kind, "for {input:?}");
        let failure = AzaJsonStringifyOptions {
            fail_fast: true,
            ..AzaJsonStringifyOptions::default()
        }
        .stringify(value.root())
        .expect_err("no JSON spelling");
        let AzaJsonEncodingFailure::NonJsonValue {
            value_kind,
            path: actual_path,
        } = failure
        else {
            panic!("expected a non-JSON refusal for {input:?}");
        };
        assert_eq!(value_kind.as_str(), kind, "for {input:?}");
        assert_eq!(
            actual_path
                .iter()
                .map(canonical_of)
                .collect::<Vec<_>>()
                .join(","),
            path,
            "for {input:?}"
        );
    }
}

#[test]
fn bounds_encoded_units_before_returning_text() {
    let parser = AzaJsonParser::default();
    for input in [
        "null",
        "false",
        "123456789012345678901",
        "1e21",
        "\"é😀\"",
        "\"\\u0000\\n\\ud800😀\"",
        "{\"😀\\n\":[true,1]}",
    ] {
        let value = parser.parse(input).expect("recover input").value;
        let expected = stringify(value.root()).expect("JSON value").text;
        let units = expected.encode_utf16().count();
        for limit in 1..=units + 1 {
            let result = AzaJsonStringifyOptions {
                max_output: NonZeroUsize::new(limit).expect("positive limit"),
                ..AzaJsonStringifyOptions::default()
            }
            .stringify(value.root())
            .map(|written| written.text);
            if limit < units {
                assert_eq!(
                    result,
                    Err(AzaJsonEncodingFailure::LimitReached { limit }),
                    "{input}, limit {limit}"
                );
            } else {
                assert_eq!(
                    result.as_deref(),
                    Ok(expected.as_str()),
                    "{input}, limit {limit}"
                );
            }
        }
    }
    // A later non-JSON value must not be visited once output is already exhausted.
    let value = parser
        .parse("[\"abcdef\",undefined]")
        .expect("recover extensions")
        .value;
    assert_eq!(
        AzaJsonStringifyOptions {
            max_output: NonZeroUsize::new(3).expect("positive"),
            ..AzaJsonStringifyOptions::default()
        }
        .stringify(value.root()),
        Err(AzaJsonEncodingFailure::LimitReached { limit: 3 }),
    );
}

#[test]
fn stringify_to_streams_into_a_writer_and_reports_its_failure() {
    use core::fmt;
    use partial_json_repair::{AzaJsonEncodingFailure, parse, stringify, stringify_to};
    let value = parse(r#"{"a":[1,"x\n",null]}"#).unwrap().value;
    let mut text = String::new();
    stringify_to(value.root(), &mut text).unwrap();
    assert_eq!(text, stringify(value.root()).unwrap().text);
    struct Full(usize);
    impl fmt::Write for Full {
        fn write_str(&mut self, s: &str) -> fmt::Result {
            self.0 = self.0.checked_sub(s.len()).ok_or(fmt::Error)?;
            Ok(())
        }
    }
    assert_eq!(
        stringify_to(value.root(), Full(4)),
        Err(AzaJsonEncodingFailure::WriteFailed)
    );
}
