//! Malformed bytes must preserve recoverable content, source positions, and terminal outcomes.

use core::num::NonZeroUsize;
use partial_json_repair::{
    AzaJsonDiagnosticsMode, AzaJsonParseFailure, AzaJsonParser, AzaJsonResource,
    AzaJsonStreamParser, AzaJsonSwitchableRepair, canonical_of,
};

#[test]
fn malformed_quoted_bytes_spend_decoded_retained_units_at_every_split() {
    // The host decoder supplies an independent spelling oracle; byte offsets differ, but the
    // same decoded content must not gain or lose retained room because its source was malformed.
    // A later root verifies continued recovery without spending this string's retained room.
    let reading = |item: partial_json_repair::AzaJsonStreamItem<'static>| match item {
        Ok(read) => format!("value:{}", canonical_of(&read.value)),
        Err(failed) => match failed.failure {
            AzaJsonParseFailure::LimitReached { recovered, .. } => format!(
                "stopped:{}",
                recovered.map_or_else(|| "none".into(), |read| canonical_of(&read.value))
            ),
            other => panic!("unexpected failure: {other:?}"),
        },
    };
    for bytes in [
        b"[\"\x80\x80\"] [0]".as_slice(),
        b"[\"\xff\"] [0]".as_slice(),
        b"[\"\xed\xa0\x80\"] [0]".as_slice(),
        b"[\"\xe1\x80A\"] [0]".as_slice(),
        b"[\"\xf0\x9f\x98\x80\x81\"] [0]".as_slice(),
    ] {
        let text = partial_json_repair_kernels::utf8_lossy(bytes);
        for room in 1..=4 {
            for fail_fast in [false, true] {
                let parser = AzaJsonParser {
                    max_retained: NonZeroUsize::new(room).expect("positive room"),
                    fail_fast,
                    ..AzaJsonParser::default()
                };
                let mut reference = AzaJsonStreamParser::new(parser.clone());
                let mut expected: Vec<_> = reference.feed(text.as_ref()).collect();
                if expected.iter().all(Result::is_ok) {
                    expected.extend(reference.end());
                }
                let expected: Vec<_> = expected.into_iter().map(&reading).collect();
                for split in 0..=bytes.len() {
                    let mut stream = AzaJsonStreamParser::new(parser.clone());
                    let mut actual: Vec<_> = stream.feed(&bytes[..split]).collect();
                    if actual.iter().all(Result::is_ok) {
                        actual.extend(stream.feed(&bytes[split..]));
                    }
                    if actual.iter().all(Result::is_ok) {
                        actual.extend(stream.end());
                    }
                    let actual: Vec<_> = actual.into_iter().map(&reading).collect();
                    assert_eq!(
                        actual, expected,
                        "bytes={bytes:?}, room={room}, split={split}"
                    );
                }
            }
        }
    }
}

#[test]
fn validated_text_and_bytes_preserve_the_same_recovery_and_source_edits() {
    // Text retains its UTF-8 proof; reading windows and edits still use original byte offsets.
    for parser in [
        AzaJsonParser::default(),
        AzaJsonParser {
            diagnostics: AzaJsonDiagnosticsMode::On,
            ..AzaJsonParser::default()
        },
        AzaJsonParser::strict(),
    ] {
        for source in [
            "{\"é\":\"🦀\"}",
            "{é: '🦀', count: 123, word: héllo}",
            "\u{feff}{\"é\":\"🦀\",}",
            "{\"é\":\"🦀\\uZZZZ\"}",
            "{\"é\":\"🦀",
        ] {
            for offset in 0..partial_json_repair::WHOLE_INPUT_SLICE {
                let source = format!("{}{source}", " ".repeat(offset));
                let text = source.as_str();
                let bytes = source.as_bytes();
                assert_eq!(parser.parse(text), parser.parse(bytes), "{source:?}");
                assert_eq!(parser.repair(text), parser.repair(bytes), "{source:?}");
                assert_eq!(parser.find_json_span(text), parser.find_json_span(bytes));
                assert_eq!(
                    parser.parse_many(text).collect::<Vec<_>>(),
                    parser.parse_many(bytes).collect::<Vec<_>>()
                );
            }
        }
    }
}

#[test]
fn continued_keys_keep_decoder_paths_and_do_not_repeat_errors() {
    let parser = AzaJsonParser {
        diagnostics: AzaJsonDiagnosticsMode::On,
        ..AzaJsonParser::default()
    };
    let input = b"{\"a\x81\\tb\":1}";
    let whole = parser
        .parse(input.as_slice())
        .expect("recover malformed key");
    let expected = whole.diagnostics.expect("requested report").errors;
    for split in 1..input.len() {
        let mut stream = AzaJsonStreamParser::new(parser.clone());
        let mut items: Vec<_> = stream.feed(&input[..split]).collect();
        items.extend(stream.feed(&input[split..]));
        items.extend(stream.end());
        assert_eq!(items.len(), 1);
        let outcome = items.pop().expect("one value").expect("recover key");
        assert_eq!(canonical_of(&outcome.value), canonical_of(&whole.value));
        let errors = outcome.diagnostics.expect("requested report").errors;
        assert_eq!(errors.len(), expected.len(), "split {split}");
        for (actual, expected) in errors.iter().zip(&expected) {
            assert_eq!(actual.path, expected.path, "split {split}");
            assert_eq!(
                (actual.line, actual.column),
                (expected.line, expected.column)
            );
        }
    }
}

#[test]
fn replacement_preserves_following_characters_and_decoded_columns() {
    let parser = AzaJsonParser {
        diagnostics: AzaJsonDiagnosticsMode::On,
        ..AzaJsonParser::default()
    };
    for (bytes, expected, offsets) in [
        (b"[foo\x81]".as_slice(), "[\"foo?\"]", vec![4]),
        (b"{a\x81:1}".as_slice(), "{\"a?\":1}", vec![2]),
        (b"[1\x81,2]".as_slice(), "[\"1?\",2]", vec![2]),
        (b"[\"\xe1\x80A\"]".as_slice(), "[\"??A\"]", vec![2]),
        (b"[\"\xed\xa0\x80\"]".as_slice(), "[\"???\"]", vec![2, 3, 4]),
        (
            b"[\"\xf0\x9f\x98\x80\xe1\x80A\x81\"]".as_slice(),
            "[\"😀??A?\"]",
            vec![6, 9],
        ),
        (b"[\"\xef\xbf\xbd\"]".as_slice(), "[\"�\"]", vec![]),
    ] {
        let result = parser.parse(bytes).expect("recover string bytes");
        assert_eq!(canonical_of(&result.value), expected);
        let report = result.diagnostics.expect("requested report");
        assert_eq!(
            report
                .errors
                .iter()
                .map(|error| error.at.offset)
                .collect::<Vec<_>>(),
            offsets
        );
        if offsets == [6, 9] {
            assert_eq!(
                report
                    .errors
                    .iter()
                    .map(|error| error.column)
                    .collect::<Vec<_>>(),
                [5, 7]
            );
        }
        assert_eq!(
            parser.repair(bytes).expect("repair bytes").value.as_str(),
            Some(expected)
        );
    }
    assert_eq!(
        parser
            .repair(b"[foo\x81 ]".as_slice())
            .expect("preserve trailing space")
            .value
            .as_str(),
        Some("[\"foo?\" ]")
    );
}

/// Whole input decides a word once it has read it whole, so a refused word's context runs past the
/// malformed byte inside it (TypeScript: `[foo� ]`); a stream stops at the decoder piece where the
/// word began (`stream_input.rs`).
#[test]
fn refusal_context_keeps_its_capture_point_across_decoder_pieces() {
    for (bytes, kind, context) in [
        (
            b"[foo\x81 ]".as_slice(),
            AzaJsonSwitchableRepair::UnquotedString,
            "[foo? ]",
        ),
        (
            b"[\"\\u\x81\"]".as_slice(),
            AzaJsonSwitchableRepair::InvalidEscape,
            "[\"\\u?\"]",
        ),
    ] {
        let mut parser = AzaJsonParser::default();
        parser.recover = parser.recover.without(kind);
        let failed = parser.parse(bytes).expect_err("policy refusal");
        let AzaJsonParseFailure::PolicyRefused { issue, .. } = failed.failure else {
            panic!("expected policy refusal");
        };
        assert_eq!(issue.context.as_str(), Some(context));
        assert!(failed.diagnostics.is_none());
    }
}

#[test]
fn context_clips_utf16_units_without_replacing_split_surrogates() {
    let mut parser = AzaJsonParser::default();
    parser.recover = parser
        .recover
        .without(AzaJsonSwitchableRepair::UnquotedString);
    // Letters of one byte up to each edge, with a longer one just inside, on and just past it.
    let near = (16..24).flat_map(|n| {
        let letters = "a".repeat(n);
        [
            (format!("[\"é{letters}\",x]"), n + 5),
            (format!("[x,\"{letters}é\"]"), 1),
            (format!("[\"😀{letters}\",x]"), n + 6),
            (format!("[x,\"{letters}😀\"]"), 1),
        ]
    });
    for (input, at) in [
        ("[x]".into(), 1_usize),
        (format!("[{}]", "😀".repeat(25)), 1),
        (format!("[x{}]", "😀".repeat(25)), 1),
        (format!("[\"{}\",x]", "😀".repeat(25)), 54),
        (format!("[\"{}\", x]", "😀".repeat(25)), 55),
    ]
    .into_iter()
    .chain(near)
    {
        let failed = parser.parse(input.as_str()).expect_err("policy refusal");
        let AzaJsonParseFailure::PolicyRefused { issue, .. } = failed.failure else {
            panic!("expected policy refusal");
        };
        let of_bytes = parser.parse(input.as_bytes()).expect_err("policy refusal");
        let AzaJsonParseFailure::PolicyRefused { issue: same, .. } = of_bytes.failure else {
            panic!("expected policy refusal");
        };
        assert_eq!(same.context, issue.context, "{input}");
        // The reference slices in UTF-16, preserving a high or low surrogate at either edge.
        let expected: Vec<_> = input
            .encode_utf16()
            .take(at + 20)
            .skip(at.saturating_sub(20))
            .collect();
        assert_eq!(issue.context.code_units().collect::<Vec<_>>(), expected);
    }
}

#[test]
fn decoder_budget_preserves_prefix_and_does_not_restart_after_exhaustion() {
    let parser = AzaJsonParser {
        max_errors: NonZeroUsize::MIN,
        ..AzaJsonParser::default()
    };
    for (bytes, expected) in [
        // A spent budget waits until the open array shows a mark of data (its second value), so
        // the recovered prefix runs past the first refusal, as in TypeScript.
        (b"[1,\"\xe1\x80A\",2]".as_slice(), "[1,\"??A\"]"),
        (b"[foo\x81bar,2]".as_slice(), "[\"foo?bar\",2]"),
        (b"[foo\x81bar\x81baz,2]".as_slice(), "[\"foo?bar?baz\",2]"),
        (b"{abc\x81def:1}".as_slice(), "{}"),
    ] {
        let failed = parser.parse(bytes).expect_err("decoder budget");
        let AzaJsonParseFailure::LimitReached {
            resource,
            at,
            recovered,
            ..
        } = failed.failure
        else {
            panic!("expected typed error limit");
        };
        assert_eq!(resource, AzaJsonResource::Errors);
        assert_eq!(at.expect("original byte position").offset, 4);
        assert_eq!(
            canonical_of(&recovered.expect("completed prefix").value),
            expected
        );
        assert!(failed.diagnostics.is_none());
    }

    // The comment's bad byte spends the budget before any candidate; the root after it still
    // settles, and the postponed stop lands there with the root as recovery (TypeScript).
    let mut values = parser.parse_many(b"/*\x81*/42".as_slice());
    let AzaJsonParseFailure::LimitReached { at, recovered, .. } = values
        .next()
        .expect("terminal result")
        .expect_err("budget stop")
        .failure
    else {
        panic!("expected typed error limit");
    };
    assert_eq!(at.expect("byte position").offset, 2);
    assert_eq!(canonical_of(&recovered.expect("root").value), "42");
    assert!(values.next().is_none());
    assert!(values.next().is_none());
}

#[test]
fn malformed_root_bytes_spend_the_decoder_budget_before_candidate_rejection() {
    let parser = AzaJsonParser {
        max_scalar: NonZeroUsize::new(2048).expect("non-zero scalar limit"),
        max_errors: NonZeroUsize::new(1000).expect("non-zero error limit"),
        ..AzaJsonParser::default()
    };
    let input = vec![0xff_u8; 1024];
    let failed = parser.parse(input.as_slice()).expect_err("decoder budget");
    let AzaJsonParseFailure::LimitReached {
        resource,
        at,
        recovered,
        ..
    } = failed.failure
    else {
        panic!("expected typed error limit, got {:?}", failed.failure);
    };
    assert_eq!(resource, AzaJsonResource::Errors);
    assert_eq!(at.expect("original byte position").offset, 999);
    assert_eq!(
        canonical_of(&recovered.expect("decoded prefix").value),
        format!("\"{}\"", "?".repeat(1024))
    );
}

/// An excerpt shows the same text whatever form the input came in, wherever its edges cut a character.
#[test]
fn an_excerpt_is_the_same_in_every_input_form() {
    use partial_json_repair::AzaJsonUtf16;
    let mut parser = AzaJsonParser::default();
    parser.recover = parser
        .recover
        .without(AzaJsonSwitchableRepair::UnquotedString);
    for around in ["a", "é", "日", "😀", "a😀é日"] {
        for (before, after) in (0..50).flat_map(|n| [0, 7, 19, 20, 60].map(|m| (n, m))) {
            let front = format!("[\"{}\",", around.repeat(before));
            let text = format!("{front}x,\"{}\"]", around.repeat(after));
            let units: Vec<u16> = text.encode_utf16().collect();
            // A half pair in the text has the excerpt taken unit by unit.
            let mut odd = units.clone();
            odd.insert(2, 0xD83D);
            let at = front.encode_utf16().count();
            let (wide, odd_wide) = (AzaJsonUtf16::new(&units), AzaJsonUtf16::new(&odd));
            for (read, units, at) in [
                (parser.parse(text.as_str()), &units, at),
                (parser.parse(text.as_bytes()), &units, at),
                (parser.parse(&wide), &units, at),
                (parser.parse(&odd_wide), &odd, at + 1),
            ] {
                let failure = read.expect_err("policy refusal").failure;
                let AzaJsonParseFailure::PolicyRefused { issue, .. } = failure else {
                    panic!("expected policy refusal");
                };
                let expected = &units[at.saturating_sub(20)..units.len().min(at + 20)];
                assert_eq!(
                    issue.context.code_units().collect::<Vec<_>>(),
                    expected,
                    "{text}"
                );
            }
        }
    }
}
