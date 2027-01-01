//! Non-JSON layout must not change string content or bypass the recovery policy.

use core::num::NonZeroUsize;
use partial_json_repair::{AzaJsonParseFailure, AzaJsonParser, AzaJsonSwitchableRepair};

#[test]
fn token_spacing_repairs_preserve_content_and_refuse_independently() {
    let parser = AzaJsonParser::default();
    for (input, expected) in [
        (
            "{\u{a0}\"a\":\u{2000}\"x\u{a0}y\"\u{3000}}",
            "{ \"a\": \"x\u{a0}y\" }",
        ),
        ("{a:foo\u{2000}bar\u{3000}}", "{\"a\":\"foo\u{2000}bar\" }"),
        ("{a:true\u{feff}}", "{\"a\":true }"),
        ("{a\u{b}:1\u{c}}", "{\"a\" :1 }"),
        ("\u{2000}42\u{3000}", "42"),
    ] {
        assert_eq!(
            parser.repair(input).expect(input).value.as_str(),
            Some(expected)
        );
        let expected_value = parser.parse(expected).expect(expected).value;
        assert_eq!(parser.parse(input).expect(input).value, expected_value);
        let refused = AzaJsonParser {
            recover: parser
                .recover
                .without(AzaJsonSwitchableRepair::NonJsonWhitespace),
            ..parser.clone()
        };
        match refused.parse(input).expect_err("disabled recovery").failure {
            AzaJsonParseFailure::PolicyRefused {
                recovered: Some(partial_json_repair::AzaJsonRecovery { value, .. }),
                issue,
            } => {
                assert_eq!(value, expected_value);
                assert_eq!(
                    issue.refused,
                    Some(AzaJsonSwitchableRepair::NonJsonWhitespace)
                );
            }
            other => panic!("wrong refusal: {other:?}"),
        }
        assert!(refused.repair(input).is_err());
    }
}

#[test]
fn a_typed_read_takes_only_json_whitespace_behind_a_lone_string() {
    for (text, clean) in [
        ("\"abc\" \r\n\t", true),
        ("\"abc\"\u{c}", false),
        ("\"a\\nb\"\u{c}", false),
        ("[\"abc\"]\u{c}", false),
    ] {
        let read = partial_json_repair::from_slice::<serde_json::Value>(text.as_bytes());
        assert_eq!(read.is_ok(), clean, "{text:?}");
    }
}

#[test]
fn leading_whitespace_refusal_keeps_the_root_at_the_error_bound() {
    let reference = AzaJsonParser::default();
    let parser = AzaJsonParser {
        recover: AzaJsonParser::default()
            .recover
            .without(AzaJsonSwitchableRepair::NonJsonWhitespace),
        max_errors: NonZeroUsize::MIN,
        ..AzaJsonParser::default()
    };
    for (input, expected) in [("\u{2000}42\u{3000}", "42"), ("\u{2000}[1]\u{3000}", "[1]")] {
        let expected_value = reference.parse(expected).expect(expected).value;
        match parser.parse(input).expect_err("whitespace refusal").failure {
            AzaJsonParseFailure::PolicyRefused {
                recovered: Some(partial_json_repair::AzaJsonRecovery { value, .. }),
                issue,
            } => {
                assert_eq!(value, expected_value);
                assert_eq!(
                    issue.refused,
                    Some(AzaJsonSwitchableRepair::NonJsonWhitespace)
                );
            }
            other => panic!("lost root: {other:?}"),
        }
    }
}

/// A comment never hides the comma before it, nor passes for one, however long it is.
#[test]
fn a_comment_leaves_the_commas_around_it_as_they_are() {
    let lenient = AzaJsonParser::default();
    let strict = AzaJsonParser {
        recover: lenient
            .recover
            .without(AzaJsonSwitchableRepair::TrailingComma),
        ..lenient.clone()
    };
    for len in 0..40 {
        for (open, close) in [("//", "\n"), ("//", "\r"), ("/*", "*/")] {
            let comment = format!("{open}{},{close}", "x".repeat(len));
            for (text, value) in [
                (format!("[{comment}1,{comment}2{comment}]"), "[1,2]"),
                (
                    format!(r#"{{{comment}"a":1,{comment}"b":2{comment}}}"#),
                    r#"{"a":1,"b":2}"#,
                ),
                (format!("[{comment}]"), "[]"),
            ] {
                let expected = lenient.parse(value).expect(value).value;
                assert_eq!(strict.parse(&*text).expect(&text).value, expected);
            }
            for text in [format!("[1,{comment}]"), format!(r#"{{"a":1,{comment}}}"#)] {
                assert!(strict.parse(&*text).is_err(), "{text:?}");
                assert!(lenient.parse(&*text).is_ok(), "{text:?}");
            }
        }
    }
}

/// Recovery hands over to the clean loop right after a comment. What the comment holds, and how much
/// layout follows it, must not decide which commas the loop is taken to have read.
#[test]
fn a_comment_reads_as_the_white_space_in_its_place() {
    let mut settings = vec![AzaJsonParser::default()];
    for off in [
        &[AzaJsonSwitchableRepair::TrailingComma][..],
        &[AzaJsonSwitchableRepair::MissingComma],
        &[
            AzaJsonSwitchableRepair::TrailingComma,
            AzaJsonSwitchableRepair::MissingComma,
        ],
    ] {
        let mut parser = AzaJsonParser::default();
        for &repair in off {
            parser.recover = parser.recover.without(repair);
        }
        settings.push(parser);
    }
    let mut wrong = Vec::new();
    // No bare words: a space joins two of them, a comment keeps them apart.
    for item in [
        "1",
        "-2.5",
        "true",
        "null",
        r#""s""#,
        "'s'",
        "[]",
        "{}",
        "[3]",
        r#"{"k":4}"#,
    ] {
        for (comment, blank) in [
            ("//,", "   "),
            ("// x,", "     "),
            ("/*,*/", "     "),
            ("/* x, */", "        "),
            ("/**/,/*,*/", "    ,     "),
            (",//,", ",   "),
            (", // x", ",     "),
        ] {
            // A line comment needs its line's end; the layout after it is the loop's to read.
            let line = comment.rfind("//") > comment.rfind("/*");
            for after in ["", "\n", "\n ", "\n  \n", " "] {
                if line && !after.starts_with('\n') {
                    continue;
                }
                for (open, close, key) in [("[", "]", ""), ("{", "}", r#""b":"#), ("{", "}", "b:")]
                {
                    let first = if key.is_empty() { "" } else { r#""a":"# };
                    for tail in [
                        close.to_string(),
                        format!("{key}{item}{close}"),
                        format!("{key}{item}"),
                    ] {
                        let text = |gap: &str| format!("{open}{first}{item}{gap}{after}{tail}");
                        let (with, without) = (text(comment), text(blank));
                        for parser in &settings {
                            let read = parser.parse(&*with).map(|read| read.value).ok();
                            let blank = parser.parse(&*without).map(|read| read.value).ok();
                            if read != blank {
                                wrong.push(format!("{with:?} {read:?} for {blank:?}"));
                            }
                        }
                    }
                }
            }
        }
    }
    assert!(
        wrong.is_empty(),
        "{} differ: {:#?}",
        wrong.len(),
        &wrong[..wrong.len().min(40)]
    );
}

/// The fast loop passes comments by itself, and a read that lists its repairs goes token by token. Both
/// must find the same values, whatever stands before and after a comment: a sound neighbour, a cut
/// string, a missing comma, a comment that never ends.
#[test]
fn comments_in_the_fast_loop_change_no_value() {
    const TOKENS: [&str; 34] = [
        "{",
        "[",
        "{",
        "[",
        "}",
        "]",
        "}",
        "]",
        ",",
        ",",
        ",",
        ",",
        ":",
        ":",
        "\"k\":",
        "k:",
        "'k':",
        "\"s\"",
        "'s'",
        "\"a b",
        "1",
        "-2.5",
        "12",
        "true",
        "None",
        "word",
        "/* c */",
        "/*,*/",
        "/* } */ // ]\n",
        "// \"x\"\n",
        "// y,\n",
        "/*",
        "# z\n",
        " \n ",
    ];
    let quick = AzaJsonParser::default();
    let listed = AzaJsonParser {
        diagnostics: partial_json_repair::AzaJsonDiagnosticsMode::On,
        ..AzaJsonParser::default()
    };
    let mut random = 0x9E37_79B9_7F4A_7C15_u64;
    let mut next = |below: usize| {
        random ^= random << 13;
        random ^= random >> 7;
        random ^= random << 17;
        (random >> 16) as usize % below
    };
    let mut wrong = Vec::new();
    for _ in 0..60_000 {
        // The comment in front makes recovery hand over to the resumed loop.
        let mut text = String::from(["[/**/", "{/**/", "/**/["][next(3)]);
        for _ in 0..=next(14) {
            text.push_str(TOKENS[next(TOKENS.len())]);
            text.push_str(["", " ", ""][next(3)]);
        }
        let read = |parser: &AzaJsonParser| match parser.parse(&*text) {
            Ok(read) => (true, Some(format!("{:?}", read.value))),
            Err(failed) => (false, Some(format!("{:?}", failed.failure))),
        };
        let (quick, listed) = (read(&quick), read(&listed));
        if quick != listed {
            wrong.push(format!("{text:?}\n  {quick:?}\n  {listed:?}"));
        }
    }
    wrong.sort_by_key(String::len);
    assert!(
        wrong.is_empty(),
        "{} differ:\n{}",
        wrong.len(),
        wrong[..wrong.len().min(12)].join("\n")
    );
}
