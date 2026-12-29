//! Original code units, decoder boundaries and positions survive every stream delivery path.

use core::num::NonZeroUsize;
use partial_json_repair::AzaJsonDocument;
use partial_json_repair::AzaJsonUnit;
use partial_json_repair::{
    AzaJson, AzaJsonChunk, AzaJsonCompletion, AzaJsonDiagnosticsMode, AzaJsonFragment,
    AzaJsonParseFailure, AzaJsonParser, AzaJsonPathSegment, AzaJsonResource, AzaJsonStreamParser,
    canonical_of,
};

fn member_units(value: AzaJson<'_>) -> Vec<u16> {
    let AzaJson::Object(object) = value else {
        panic!("object")
    };
    let Some((_, AzaJson::String(text))) = object.members().next() else {
        panic!("string")
    };
    text.code_units().collect()
}

#[test]
fn pending_selection_spans_survive_repeated_position_pruning() {
    let parser = AzaJsonParser {
        locations: true,
        ..AzaJsonParser::default()
    }
    .select(vec![
        vec![AzaJsonPathSegment::Key("a".into())],
        vec![AzaJsonPathSegment::Key("b".into())],
    ])
    .expect("selectors");
    let mut stream = parser.stream_parser();
    let mut matches = Vec::new();
    for chunk in ["{", "\"a\":", "\"old\",", "\"b\":\""] {
        matches.extend(stream.feed(chunk).map(|item| item.expect("selection")));
    }
    for _ in 0..128 {
        matches.extend(
            stream
                .feed(AzaJsonChunk::Utf16(&[120]))
                .map(|item| item.expect("content")),
        );
    }
    matches.extend(stream.feed("\"}").map(|item| item.expect("close")));
    matches.extend(stream.end().map(|item| item.expect("end")));
    assert_eq!(matches.len(), 2);
    for (matched, start, end) in [
        (&matches[0].value, (2, 0), (2, 5)),
        (&matches[1].value, (3, 4), (132, 1)),
    ] {
        assert_eq!(
            (
                matched.span.as_ref().expect("a match span").start.chunk(),
                matched.span.as_ref().expect("a match span").start.offset
            ),
            (Some(start.0), start.1)
        );
        assert_eq!(
            (
                matched.span.as_ref().expect("a match span").end.chunk(),
                matched.span.as_ref().expect("a match span").end.offset
            ),
            (Some(end.0), end.1)
        );
    }
}

#[test]
fn fragment_end_keeps_the_released_opening_chunk() {
    let parser = AzaJsonParser::default()
        .select(vec![vec![AzaJsonPathSegment::Key("a".into())]])
        .expect("selector")
        .fragments()
        .expect("fragment mode is compatible");
    let mut stream = parser.stream_parser();
    let mut pieces = Vec::new();
    for chunk in ["{", "\"a\":", "\""] {
        let fed = stream.feed(chunk);
        pieces.extend(fed.map(|item| item.expect("prefix").value.into_owned()));
    }
    for _ in 0..128 {
        pieces.extend(
            stream
                .feed(AzaJsonChunk::Utf16(&[120]))
                .map(|item| item.expect("data").value.into_owned()),
        );
    }
    let fed = stream.feed("\"}");
    pieces.extend(fed.map(|item| item.expect("close").value.into_owned()));
    pieces.extend(stream.end().map(|item| item.expect("end").value));
    let ends: Vec<_> = pieces
        .iter()
        .filter_map(|piece| match piece {
            AzaJsonFragment::End { span, .. } => Some(span),
            _ => None,
        })
        .collect();
    assert_eq!(ends.len(), 1);
    assert_eq!((ends[0].start.chunk(), ends[0].start.offset), (Some(2), 0));
    assert_eq!((ends[0].end.chunk(), ends[0].end.offset), (Some(131), 1));
    assert_eq!(
        pieces
            .iter()
            .filter_map(|piece| match piece {
                AzaJsonFragment::Data { text, .. } => Some(text.code_units().count()),
                _ => None,
            })
            .sum::<usize>(),
        128
    );
}

#[test]
fn numeric_spelling_does_not_fill_input_carry() {
    for suffix in ["}", "word}", "\\,b:1}"] {
        let parser = AzaJsonParser {
            max_buffer: NonZeroUsize::new(8).expect("bound"),
            max_retained: NonZeroUsize::new(1024).expect("bound"),
            ..AzaJsonParser::default()
        };
        let mut stream = AzaJsonStreamParser::new(parser.clone());
        assert_eq!(stream.feed("{a:").count(), 0);
        for _ in 0..32 {
            assert_eq!(stream.feed("1234").count(), 0);
        }
        let mut outcomes: Vec<_> = stream.feed(suffix).collect();
        outcomes.extend(stream.end());
        let source = format!("{{a:{}{suffix}", "1234".repeat(32));
        assert_eq!(outcomes.len(), 1);
        assert_eq!(
            outcomes[0].as_ref().expect("released carry").value,
            parser.parse(source.as_str()).expect("whole input").value
        );
    }
}

#[test]
fn root_numeric_candidacy_stays_in_bounded_input_carry() {
    // `fail_fast`: by default the held token is dropped as `scalar-cut` (corpus s196) and the stream
    // goes on; either way the carry never grows past the bound.
    let mut stream = AzaJsonStreamParser::new(AzaJsonParser {
        max_buffer: NonZeroUsize::new(8).expect("carry"),
        fail_fast: true,
        ..AzaJsonParser::default()
    });
    assert_eq!(stream.feed("1234").count(), 0);
    assert!(matches!(
        stream.feed("56789").next(),
        Some(Err(failed)) if matches!(failed.failure,
            AzaJsonParseFailure::LimitReached { resource: AzaJsonResource::Buffer, limit: 8, .. })
    ));
}

#[test]
fn retained_room_counts_only_content_still_held() {
    for (input, units) in [
        // Neither the missing value nor its key occupies room when d arrives.
        (r#"{"b": ..., "d":"x"}"#, 4),
        (r#"{"a":[1, 2, ...],"b": ..., "c":[…],"d":[...e]}"#, 14),
        (r#"{"a":1,"b": ,"c":2}"#, 5),
        (r#"{"a":1}, b: 2, c: [3]}"#, 8),
        (r#"{"a":1}, Note: x"#, 9),
        ("[tru", 5),
        (r#"{"rows":[[1,2]], [3,4]], "n":1}"#, 14),
    ] {
        for limit in [units - 1, units] {
            let mut stream = AzaJsonStreamParser::new(AzaJsonParser {
                max_retained: NonZeroUsize::new(limit).unwrap(),
                fail_fast: true,
                ..AzaJsonParser::default()
            });
            let mut items: Vec<_> = stream.feed(input).collect();
            if items.iter().all(Result::is_ok) {
                items.extend(stream.end());
            }
            assert_eq!(items.len(), 1, "{input} at {limit}");
            assert_eq!(
                items[0].is_ok(),
                limit == units,
                "{input} at {limit}: {items:?}"
            );
            if limit < units {
                assert!(
                    matches!(items.last(), Some(Err(failed)) if matches!(failed.failure,
                    AzaJsonParseFailure::LimitReached { resource: AzaJsonResource::Retained, .. })),
                    "{items:?}"
                );
            }
        }
    }
}

#[test]
fn dropped_keys_leave_room_for_later_members() {
    // Five units buy the object, two names and two numbers. A discarded
    // member must neither consume a sixth unit nor refund the first pair.
    for input in [r#"{"a":1,"b": ,"c":2}"#, r#"{"a":1,"b":[0],"c":2}"#] {
        for limit in [4, 5] {
            let mut stream = AzaJsonStreamParser::new(AzaJsonParser {
                max_depth: NonZeroUsize::MIN,
                max_retained: NonZeroUsize::new(limit).unwrap(),
                ..Default::default()
            });
            let mut items: Vec<_> = stream.feed(input).collect();
            items.extend(stream.end());
            let [Ok(item)] = items.as_slice() else {
                panic!("{input}: {items:?}")
            };
            let want = if limit == 5 {
                r#"{"a":1,"c":2}"#
            } else {
                r#"{"a":1}"#
            };
            assert_eq!(canonical_of(&item.value), want, "{input} at {limit}");
        }
    }
}

#[test]
fn waiting_numbers_charge_the_retained_room_even_when_skipped() {
    macro_rules! assert_retained_limit {
        ($stream:expr, $fits:expr) => {{
            let mut stream = $stream;
            // A waiting number stops once it outgrows the room the retained content leaves, as in
            // TypeScript.
            assert_eq!(stream.feed("{a:").count(), 0);
            for _ in 0..$fits {
                assert_eq!(stream.feed(AzaJsonChunk::Utf16(&[49, 50, 51, 52])).count(), 0);
            }
            let digits = AzaJsonChunk::Utf16(&[49, 50, 51, 52]);
            assert!(matches!(stream.feed(digits).next(), Some(Err(failed)) if matches!(
                failed.failure,
                AzaJsonParseFailure::LimitReached { resource: AzaJsonResource::Retained, limit: 8, .. }
            )));
        }};
    }
    // Fail-fast still stops on retained source; ordinary recovery cuts only unavailable content.
    let parser = AzaJsonParser {
        max_buffer: NonZeroUsize::new(8).expect("carry"),
        max_retained: NonZeroUsize::new(8).expect("values"),
        fail_fast: true,
        ..AzaJsonParser::default()
    };
    // The built object and its key hold 2 of the 8 units; selection builds neither.
    assert_retained_limit!(AzaJsonStreamParser::new(parser.clone()), 1);
    assert_retained_limit!(
        parser
            .select(vec![vec![AzaJsonPathSegment::Key("a".into())]])
            .expect("selection")
            .stream_parser(),
        2
    );

    let parser = AzaJsonParser {
        max_buffer: NonZeroUsize::new(8).expect("carry"),
        max_retained: NonZeroUsize::new(8).expect("values"),
        skip: vec![vec![AzaJsonPathSegment::Key("a".into())]].into(),
        ..AzaJsonParser::default()
    }
    .select(vec![vec![AzaJsonPathSegment::Key("b".into())]])
    .expect("selection");
    // Skipped digits need bounded conversion state, never a terminal failure that loses b.
    let mut stream = parser.stream_parser();
    assert_eq!(stream.feed("{a:").count(), 0);
    for _ in 0..3 {
        assert_eq!(
            stream.feed(AzaJsonChunk::Utf16(&[49, 50, 51, 52])).count(),
            0
        );
    }
    let mut items: Vec<_> = stream.feed(",b:1}\n{b:2}\n").collect();
    items.extend(stream.end());
    assert_eq!(items.len(), 2);
    for (item, expected) in items.into_iter().zip(["1", "2"]) {
        assert_eq!(
            canonical_of(&item.expect("later selected record").value.value),
            expected
        );
    }
}

#[test]
fn scalar_limit_never_drops_nested_words_or_the_members_after_them() {
    let input = r#"{"a": 1, "b": invalid, "c": [1, 2,]}"#;
    let expected = r#"{"a":1,"b":"invalid","c":[1,2]}"#;
    for fail_fast in [false, true] {
        let parser = AzaJsonParser {
            max_scalar: NonZeroUsize::MIN,
            fail_fast,
            ..Default::default()
        };
        assert_eq!(canonical_of(&parser.parse(input).unwrap().value), expected);
        for at in 0..=input.len() {
            let mut stream = AzaJsonStreamParser::new(parser.clone());
            let mut items: Vec<_> = stream.feed(&input[..at]).collect();
            items.extend(stream.feed(&input[at..]));
            items.extend(stream.end());
            assert_eq!(items.len(), 1);
            assert_eq!(
                canonical_of(&items[0].as_ref().unwrap().value),
                expected,
                "split {at}"
            );
        }
    }
}

/// `max_scalar` bounds a root token, whose spelling candidacy needs (docs/API.md); a member's
/// number keeps its value, its held spelling is carry that `max_buffer` bounds, so it reads on
/// across feeds and is never lost, on every route alike (TypeScript answers the same).
#[test]
fn a_member_number_split_across_feeds_is_not_bound_by_max_scalar() {
    let mut stream = AzaJsonStreamParser::new(AzaJsonParser {
        max_scalar: NonZeroUsize::new(8).expect("bound"),
        ..AzaJsonParser::default()
    });
    assert_eq!(stream.feed("{a:1234").count(), 0);
    let mut items: Vec<_> = stream.feed("56789,c:1}").collect();
    items.extend(stream.end());
    assert_eq!(items.len(), 1);
    assert_eq!(
        canonical_of(&items[0].as_ref().expect("value").value),
        r#"{"a":123456789,"c":1}"#
    );
}

#[test]
fn completed_numeric_budget_judges_the_value_before_placement() {
    for (source, expected) in [
        (
            "{\"a\":1,\"b\":222222222222222222222222222222222222}",
            "{\"a\":1}",
        ),
        ("{\"data\":[1,2,3]}", "{\"data\":[1,2]}"),
        ("{\"zero\":0e9999,\"negative\":0}", "{\"zero\":0}"),
    ] {
        let mut stream = AzaJsonStreamParser::new(AzaJsonParser {
            max_retained: NonZeroUsize::new(8).expect("bound"),
            fail_fast: true,
            ..AzaJsonParser::default()
        });
        let items: Vec<_> = stream.feed(source).collect();
        assert_eq!(items.len(), 1);
        let failed = items[0].as_ref().expect_err("retained stop");
        let AzaJsonParseFailure::LimitReached {
            recovered: Some(recovery),
            ..
        } = &failed.failure
        else {
            panic!("retained failure must keep recovery");
        };
        assert_eq!(canonical_of(&recovery.value), expected, "{source}");
    }
}

#[test]
fn numeric_refusal_keeps_its_released_source_context() {
    use partial_json_repair::AzaJsonSwitchableRepair;

    let mut parser = AzaJsonParser {
        max_buffer: NonZeroUsize::new(8).expect("carry"),
        ..AzaJsonParser::default()
    };
    parser.recover = parser
        .recover
        .without(AzaJsonSwitchableRepair::UnquotedString);
    let mut stream = AzaJsonStreamParser::new(parser);
    assert_eq!(stream.feed("{a:1234").count(), 0);
    for _ in 0..32 {
        assert_eq!(stream.feed("1234").count(), 0);
    }
    let failed = stream
        .feed("word} ")
        .next()
        .expect("terminal outcome")
        .expect_err("unquoted string refusal");
    let AzaJsonParseFailure::PolicyRefused { issue, .. } = failed.failure else {
        panic!("policy refusal")
    };
    assert_eq!((issue.at.chunk(), issue.at.offset), (Some(0), 3));
    assert_eq!((issue.line, issue.column), (1, 4));
    // A context may quote more held input than the bound keeps (its slice may vary with
    // chunking); it must still quote the refused spelling's start after releases.
    assert!(
        issue
            .context
            .as_str()
            .is_some_and(|context| context.starts_with("{a:12341234"))
    );
}

#[test]
fn retained_repairs_keep_original_chunks_after_pruning() {
    let mut stream = AzaJsonStreamParser::new(AzaJsonParser {
        diagnostics: AzaJsonDiagnosticsMode::On,
        ..AzaJsonParser::default()
    });
    for chunk in ["{", "a:", "\""] {
        assert_eq!(stream.feed(chunk).count(), 0);
    }
    for _ in 0..128 {
        assert_eq!(stream.feed(AzaJsonChunk::Utf16(&[120])).count(), 0);
    }
    let mut outcomes: Vec<_> = stream.feed("\"}").collect();
    outcomes.extend(stream.end());
    assert_eq!(outcomes.len(), 1);
    let report = outcomes[0]
        .as_ref()
        .expect("recovery")
        .diagnostics
        .as_ref()
        .expect("report");
    assert_eq!(report.repairs.len(), 1);
    assert_eq!(
        (report.repairs[0].at.chunk(), report.repairs[0].at.offset),
        (Some(1), 0)
    );
}

#[test]
fn late_key_refusal_keeps_its_released_start_position() {
    use partial_json_repair::AzaJsonSwitchableRepair;
    let mut stream = AzaJsonStreamParser::new(AzaJsonParser {
        recover: AzaJsonParser::default()
            .recover
            .without(AzaJsonSwitchableRepair::UnquotedKey),
        ..AzaJsonParser::default()
    });
    for chunk in ["{", "bad"] {
        assert_eq!(stream.feed(chunk).count(), 0);
    }
    for _ in 0..128 {
        assert_eq!(stream.feed(AzaJsonChunk::Bytes(b"x")).count(), 0);
    }
    let mut outcomes: Vec<_> = stream.feed(":1}").collect();
    outcomes.extend(stream.end());
    let failed = outcomes[0].as_ref().expect_err("unquoted key");
    let AzaJsonParseFailure::PolicyRefused { issue, .. } = &failed.failure else {
        panic!("refusal");
    };
    assert_eq!(
        (issue.at.chunk(), issue.at.offset, issue.at.unit),
        (Some(1), 0, AzaJsonUnit::Byte)
    );
    assert_eq!((issue.line, issue.column), (1, 2));
    assert_eq!(issue.context.as_str(), Some("{badxxxxxxxxxxxxxxxxx"));
}

#[test]
fn bare_tokens_preserve_content_across_decoder_and_comment_boundaries() {
    for input in [
        "{a: foo // note\n,b:2}",
        "{a: foo /* note */,b:2}",
        "{url: http://x}",
        "{a: foo\u{2000}bar\u{3000}// note\n,b:2}",
        "{long_key: tru,emoji: 🐈}",
    ] {
        let parser = AzaJsonParser::default();
        let expected = parser.parse(input).expect("whole input").value;
        let units: Vec<_> = input.encode_utf16().collect();
        let bytes = (0..=input.len()).map(|at| {
            [
                AzaJsonChunk::Bytes(&input.as_bytes()[..at]),
                AzaJsonChunk::Bytes(&input.as_bytes()[at..]),
            ]
        });
        let native = (0..=units.len()).map(|at| {
            [
                AzaJsonChunk::Utf16(&units[..at]),
                AzaJsonChunk::Utf16(&units[at..]),
            ]
        });
        for chunks in bytes.chain(native) {
            let mut stream = AzaJsonStreamParser::new(parser.clone());
            let mut values = Vec::new();
            for chunk in chunks {
                values.extend(stream.feed(chunk));
            }
            values.extend(stream.end());
            assert_eq!(values.len(), 1, "{input:?}");
            assert_eq!(
                values[0].as_ref().expect("root").value,
                expected,
                "{input:?}"
            );
        }
    }
}

#[test]
fn released_roots_preserve_later_error_lines_and_utf16_columns() {
    use partial_json_repair::AzaJsonSwitchableRepair;
    let parser = AzaJsonParser {
        recover: AzaJsonParser::default()
            .recover
            .without(AzaJsonSwitchableRepair::UnquotedKey),
        ..AzaJsonParser::default()
    };
    for (prefix, expected) in [
        ("{\"a\":1}\n", (2, 2)),
        ("{\"a\":1} ", (1, 10)),
        ("{\"x\":\"😀\"} ", (1, 13)),
    ] {
        let units: Vec<_> = prefix.encode_utf16().collect();
        for chunks in [
            &[AzaJsonChunk::Text(prefix)][..],
            &[AzaJsonChunk::Utf16(&units)][..],
            &[
                AzaJsonChunk::Utf16(&units[..3]),
                AzaJsonChunk::Text(&prefix[3..]),
            ][..],
        ] {
            let mut stream = AzaJsonStreamParser::new(parser.clone());
            let roots: usize = chunks.iter().map(|chunk| stream.feed(*chunk).count()).sum();
            assert_eq!(roots, 1);
            let failed = stream
                .feed("{b:2}\n")
                .next()
                .expect("root")
                .expect_err("refused key");
            let AzaJsonParseFailure::PolicyRefused { issue, .. } = failed.failure else {
                panic!("policy refusal");
            };
            assert_eq!((issue.line, issue.column), expected, "prefix {prefix:?}");
            assert_eq!(issue.at.chunk(), Some(chunks.len()));
            assert_eq!(issue.at.offset, 1);
        }
    }
}

#[test]
fn a_decoder_budget_keeps_a_bare_word_continued_by_the_next_chunk() {
    let mut stream = AzaJsonStreamParser::new(AzaJsonParser {
        max_errors: NonZeroUsize::MIN,
        ..AzaJsonParser::default()
    });
    assert_eq!(stream.feed(b"{\"a\":foo\x81").count(), 0);
    // The delimiter settles the available token; a terminal stop must not wait for source EOF.
    let items: Vec<_> = stream.feed("bar, b:2}").collect();
    assert_eq!(items.len(), 1);
    let failed = items[0].as_ref().expect_err("decoder budget");
    let AzaJsonParseFailure::LimitReached {
        resource,
        recovered,
        ..
    } = &failed.failure
    else {
        panic!("typed limit: {:?}", failed.failure);
    };
    assert_eq!(*resource, AzaJsonResource::Errors);
    let value = &recovered.as_ref().expect("available prefix").value;
    assert_eq!(
        partial_json_repair::canonical_of(value),
        "{\"a\":\"foo?bar\"}"
    );
}

#[test]
fn mixed_decoder_limits_keep_the_same_recoverable_prefix() {
    use partial_json_repair::{AzaJsonStreamFailure, canonical_of};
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
        let opener = [u16::from(bytes[0])];
        let mut stream = parser.parse_stream(
            [
                AzaJsonChunk::Utf16(&opener),
                AzaJsonChunk::Bytes(&bytes[1..]),
            ]
            .into_iter()
            .map(Ok::<_, ()>),
        );
        let failed = stream
            .next()
            .expect("limit outcome")
            .expect_err("decoder limit");
        let AzaJsonStreamFailure::Parse(AzaJsonParseFailure::LimitReached {
            resource,
            recovered,
            ..
        }) = failed.failure
        else {
            panic!("typed decoder limit");
        };
        assert_eq!(resource, AzaJsonResource::Errors);
        assert_eq!(
            canonical_of(&recovered.expect("recoverable prefix").value),
            expected
        );
        assert!(stream.next().is_none());
    }
}

#[test]
fn native_units_survive_every_split_in_values_and_fragments() {
    let expected = [0xd800, 0x61, 0xd83d, 0xde00, 0xdc00];
    let mut input: Vec<_> = r#"{"msg":""#.encode_utf16().collect();
    input.extend(expected);
    input.extend("\"}".encode_utf16());
    let selected = AzaJsonParser::default()
        .select(vec![vec![AzaJsonPathSegment::Key("msg".into())]])
        .expect("selector")
        .fragments()
        .expect("fragment mode is compatible");
    for split in 0..=input.len() {
        let chunks = [&input[..split], &[], &input[split..]];
        let values: Vec<_> = AzaJsonParser::default()
            .parse_stream(chunks.into_iter().map(Ok::<_, ()>))
            .collect();
        assert_eq!(values.len(), 1, "split {split}");
        assert_eq!(
            member_units(values[0].as_ref().expect("value").value.root()),
            expected,
            "split {split}"
        );
        let mut stream = selected.stream_parser();
        let mut actual = Vec::new();
        for chunk in chunks {
            for item in stream.feed(chunk) {
                if let AzaJsonFragment::Data { text, .. } = item.expect("fragment").value {
                    assert!(
                        !actual
                            .last()
                            .is_some_and(|unit| (0xd800..0xdc00).contains(unit))
                            || !text
                                .code_units()
                                .next()
                                .is_some_and(|unit| (0xdc00..0xe000).contains(&unit)),
                        "pair split between fragments at input split {split}"
                    );
                    actual.extend(text.code_units());
                }
            }
        }
        for item in stream.end() {
            if let AzaJsonFragment::Data { text, .. } = item.expect("tail").value {
                actual.extend(text.code_units());
            }
        }
        assert_eq!(actual, expected, "fragment split {split}");
    }
}

#[test]
fn native_text_finishes_pending_bytes_without_completing_their_sequence() {
    let parser = AzaJsonParser {
        diagnostics: AzaJsonDiagnosticsMode::On,
        locations: true,
        ..AzaJsonParser::default()
    };
    let mut stream = AzaJsonStreamParser::new(parser);
    assert_eq!(stream.feed(b"{\"msg\":\"\xf0\x9f").count(), 0);
    assert_eq!(stream.feed("").count(), 0);
    assert_eq!(stream.feed([0x98u16, 0xd800]).count(), 0);
    let items: Vec<_> = stream.feed("\"} ").collect();
    let value = items[0].as_ref().expect("mixed root");
    assert_eq!(member_units(value.value.root()), [0x3f, 0x3f, 0x98, 0xd800]);
    let span = value.span.as_deref().expect("locations");
    assert_eq!(
        (span.end.chunk(), span.end.offset, span.end.unit),
        (Some(3), 2, AzaJsonUnit::Byte)
    );
}

#[test]
fn byte_fragments_wait_for_continuations_across_empty_chunks() {
    let parser = AzaJsonParser::default()
        .select(vec![vec![AzaJsonPathSegment::Key("msg".into())]])
        .expect("selector")
        .fragments()
        .expect("fragment mode is compatible");
    for split in 1..4 {
        let mut stream = parser.stream_parser();
        stream.feed("{\"msg\":\"").for_each(drop);
        let bytes = [0xf0, 0x9f, 0x98, 0x80];
        assert!(stream.feed(&bytes[..split]).all(|item| !matches!(
            item.as_ref().expect("pending").value,
            AzaJsonFragment::Data { .. }
        )));
        assert_eq!(stream.feed("").count(), 0);
        let mut actual = Vec::new();
        for chunk in [
            AzaJsonChunk::Bytes(&bytes[split..]),
            AzaJsonChunk::Text("\"}"),
        ] {
            for item in stream.feed(chunk) {
                if let AzaJsonFragment::Data { text, .. } = item.expect("fragment").value {
                    actual.extend(text.code_units());
                }
            }
        }
        assert_eq!(actual, [0xd83d, 0xde00], "split {split}");
    }

    let mut stream = parser.stream_parser();
    stream.feed("{\"msg\":\"").for_each(drop);
    for byte in [0xf0_u8, 0x9f, 0x98] {
        assert_eq!(stream.feed([byte]).count(), 0);
    }
    let pieces: Vec<_> = stream
        .feed([0x80_u8])
        .map(|item| item.expect("completed scalar").value)
        .collect();
    assert!(
        pieces
            .iter()
            .any(|piece| matches!(piece, AzaJsonFragment::Data { .. }))
    );
}

/// A UTF-16 or UTF-32 mark, and every unit after it, may arrive split anywhere: the stream must
/// wait for an undecided mark and must not read half a unit as a cut one.
#[test]
fn declared_encodings_decode_across_every_split() {
    for bytes in [
        &[0xfeu8, 0xff, 0, 0x7b, 0, 0x7d][..],
        &[0xff, 0xfe, 0x7b, 0, 0x7d, 0],
        &[0, 0, 0xfe, 0xff, 0, 0, 0, 0x7b, 0, 0, 0, 0x7d],
        &[0xff, 0xfe, 0, 0, 0x7b, 0, 0, 0, 0x7d, 0, 0, 0],
    ] {
        let parser = AzaJsonParser::default();
        let expected = parser.parse("{}").ok().map(|success| success.value);
        for split in 0..=bytes.len() {
            let items: Vec<_> = AzaJsonParser::default()
                .parse_stream(
                    [&bytes[..split], &[], &bytes[split..]]
                        .into_iter()
                        .map(Ok::<_, ()>),
                )
                .collect();
            assert!(
                matches!(&items[..], [Ok(item)] if matches!(item.completion, Some(AzaJsonCompletion { cut: None, .. })) && Some(&item.value) == expected.as_ref()),
                "{bytes:02x?} split at {split}: {items:?}"
            );
        }
    }
}

#[test]
fn utf8_bom_is_removed_when_its_bytes_cross_the_carry_boundary() {
    let input = b"\xef\xbb\xbf{}";
    for split in 1..3 {
        let mut stream = AzaJsonStreamParser::new(AzaJsonParser {
            locations: true,
            ..AzaJsonParser::default()
        });
        assert_eq!(stream.feed(&input[..split]).count(), 0);
        assert_eq!(stream.feed(&input[split..]).count(), 0);
        let value = stream
            .end()
            .next()
            .expect("root")
            .expect("BOM-prefixed object");
        let span = value.span.as_deref().expect("locations");
        assert_eq!(
            (span.start.chunk(), span.start.offset),
            (Some(1), 3 - split)
        );
    }
}

#[test]
fn withheld_decoder_bytes_count_toward_the_input_limit() {
    let mut stream = AzaJsonStreamParser::new(AzaJsonParser {
        max_buffer: NonZeroUsize::new(1).expect("nonzero"),
        ..AzaJsonParser::default()
    });
    assert!(
        matches!(stream.feed([0xf0u8, 0x9f]).collect::<Vec<_>>().as_slice(), [Err(failed)] if matches!(failed.failure, AzaJsonParseFailure::LimitReached { resource: AzaJsonResource::Buffer, .. }))
    );
}

#[test]
fn source_spans_use_each_original_chunk_alphabet() {
    let parser = AzaJsonParser {
        locations: true,
        ..AzaJsonParser::default()
    };
    let mut stream = AzaJsonStreamParser::new(parser.clone());
    let input = "{\"msg\":\"😀\"}";
    // The trailing space settles the root in this feed; the span still ends at its `}`.
    let items: Vec<_> = stream.feed(format!("{input} ").as_str()).collect();
    let span = items[0]
        .as_ref()
        .expect("text")
        .span
        .as_deref()
        .expect("locations");
    assert_eq!(
        (span.end.offset, span.end.unit),
        (input.len(), AzaJsonUnit::Byte)
    );
    let mut stream = AzaJsonStreamParser::new(parser);
    let units: Vec<_> = input.encode_utf16().collect();
    let fed: Vec<_> = units.iter().copied().chain([0x20]).collect();
    let items: Vec<_> = stream.feed(&fed).collect();
    let span = items[0]
        .as_ref()
        .expect("UTF-16")
        .span
        .as_deref()
        .expect("locations");
    assert_eq!(
        (span.end.offset, span.end.unit),
        (units.len(), AzaJsonUnit::Utf16)
    );
}

#[test]
fn mixed_storage_preserves_byte_decoding_after_compaction() {
    for bytes in [
        &[0x80][..],
        &[0xc0, 0xaf],
        &[0xe0, 0x80, 0x80],
        &[0xed, 0xa0, 0x80],
        &[0xf4, 0x90, 0x80, 0x80],
        &[0xf0, 0x9f],
        &[0xef, 0xbf, 0xbd],
        &[0xf0, 0x9f, 0x98, 0x80],
    ] {
        for split in 0..=bytes.len() {
            let mut stream = AzaJsonStreamParser::new(AzaJsonParser::default());
            assert_eq!(stream.feed("{\"n\":0}\n").count(), 1);
            let opening: Vec<_> = "{\"msg\":\"".encode_utf16().collect();
            assert_eq!(stream.feed(opening).count(), 0);
            assert_eq!(stream.feed(&bytes[..split]).count(), 0);
            assert_eq!(stream.feed(&bytes[split..]).count(), 0);
            let mut items: Vec<_> = stream
                .feed([0x22u16, 0x7d])
                .map(|item| item.expect("string").into_owned())
                .collect();
            items.extend(stream.end().map(|item| item.expect("tail").into_owned()));
            assert_eq!(items.len(), 1);
            let expected: Vec<_> = partial_json_repair_kernels::utf8_lossy(bytes)
                .encode_utf16()
                .collect();
            assert_eq!(
                member_units(items[0].value.root()),
                expected,
                "{bytes:?} split {split}"
            );
        }
    }
}

#[test]
fn mixed_fragments_slice_decoded_content_at_source_boundaries() {
    let parser = AzaJsonParser::default()
        .select(vec![vec![AzaJsonPathSegment::Key("msg".into())]])
        .expect("selector")
        .fragments()
        .expect("fragment mode is compatible");
    let mut stream = parser.stream_parser();
    let opening: Vec<_> = "{\"msg\":\"".encode_utf16().collect();
    stream.feed(opening).for_each(drop);
    let mut actual = Vec::new();
    for chunk in [
        AzaJsonChunk::Bytes("😀".as_bytes()),
        AzaJsonChunk::Bytes("😀".as_bytes()),
        AzaJsonChunk::Text("x\"}"),
    ] {
        for item in stream.feed(chunk) {
            if let AzaJsonFragment::Data { text, .. } = item.expect("fragment").value {
                actual.extend(text.code_units());
            }
        }
    }
    assert_eq!(actual, "😀😀x".encode_utf16().collect::<Vec<_>>());
}

#[test]
fn a_refusal_in_mixed_chunks_shows_the_text_around_it() {
    let mut parser = AzaJsonParser::default();
    parser.recover = parser
        .recover
        .without(partial_json_repair::AzaJsonSwitchableRepair::UnquotedString);
    let chunks = [
        AzaJsonChunk::Utf16(&[0x5b]),
        AzaJsonChunk::Bytes(b"foo\x81 ]"),
    ];
    let items: Vec<_> = parser
        .parse_stream(chunks.into_iter().map(Ok::<_, ()>))
        .collect();
    let failed = items[0].as_ref().expect_err("policy refusal");
    let partial_json_repair::AzaJsonStreamFailure::Parse(AzaJsonParseFailure::PolicyRefused {
        issue,
        ..
    }) = &failed.failure
    else {
        panic!("refusal")
    };
    assert_eq!(
        issue.context.code_units().collect::<Vec<_>>(),
        "[foo? ]".encode_utf16().collect::<Vec<_>>()
    );
}

/// Encode `text` in a declared wide encoding behind its mark; `extra` units go in raw, so lone
/// surrogates, values past U+10FFFF and cut tails can be planted where text cannot spell them.
fn declared(text: &str, size: usize, little: bool, extra: &[u32], cut: usize) -> Vec<u8> {
    let mut units: Vec<u32> = match size {
        2 => text.encode_utf16().map(u32::from).collect(),
        _ => text.chars().map(u32::from).collect(),
    };
    let at = units.len().saturating_sub(2);
    units.splice(at..at, extra.iter().copied());
    let mut bytes = Vec::new();
    for unit in core::iter::once(0xfeff).chain(units) {
        let be = unit.to_be_bytes();
        let unit = &be[4 - size..];
        match little {
            true => bytes.extend(unit.iter().rev()),
            false => bytes.extend_from_slice(unit),
        }
    }
    bytes.truncate(bytes.len() - cut);
    bytes
}

/// Values, spans and report positions of every outcome, with stream positions rebased onto the
/// whole input (`starts[i]` is where chunk `i` begins) so both routes are directly comparable.
fn wide_outcomes<'a, F>(
    items: impl Iterator<Item = partial_json_repair::AzaJsonOutcome<'a, AzaJsonDocument<'a>, F>>,
    starts: &[usize],
    failure: impl Fn(&F) -> String,
) -> Vec<String> {
    let at =
        |p: &partial_json_repair::AzaJsonPosition| p.offset + p.chunk().map_or(0, |c| starts[c]);
    let report = |d: &Option<Box<partial_json_repair::AzaJsonDiagnostics<'_>>>| {
        d.as_ref().map(|d| {
            let repairs: Vec<_> = d.repairs.iter().map(|r| (r.kind, at(&r.at))).collect();
            let errors: Vec<_> = d
                .errors
                .iter()
                // Context is left out on purpose: a stream limits a decoder error's context to the
                // batch decoded so far, while whole input sees both sides (corpus behaviour).
                .map(|e| format!("{:?}@{} {}:{}", e.kind, at(&e.at), e.line, e.column))
                .collect();
            format!("{repairs:?} {errors:?}")
        })
    };
    items
        .map(|item| match item {
            Ok(s) => format!(
                "ok {} {:?} {:?} {:?}",
                canonical_of(&s.value),
                s.completion,
                s.span.map(|span| (at(&span.start), at(&span.end))),
                report(&s.diagnostics)
            ),
            Err(f) => format!("err {} {:?}", failure(&f.failure), report(&f.diagnostics)),
        })
        .collect()
}

/// BOM-declared UTF-16/32 reads the same through whole input and through a stream split anywhere:
/// values, spans, and report positions in original bytes, including astral pairs, lone surrogates,
/// values no scalar has, and a cut final unit.
#[test]
fn declared_encodings_match_whole_input_at_every_split() {
    let parser = AzaJsonParser {
        locations: true,
        diagnostics: AzaJsonDiagnosticsMode::On,
        ..AzaJsonParser::default()
    };
    let texts = ["{\"a\":\"x😀y\",\n\"é\":[1,2]}", "[\"ab\", tru"];
    for size in [2, 4] {
        for little in [false, true] {
            for text in texts {
                for extra in [
                    &[][..],
                    &[0xd800],
                    &[0xdc00, 0x41],
                    &[0x11_0000],
                    &[0xd83d, 0xde00],
                ] {
                    for cut in [0, 1] {
                        let bytes = declared(text, size, little, extra, cut);
                        let whole =
                            wide_outcomes(parser.parse_many(&bytes[..]), &[], |f| format!("{f:?}"));
                        for split in 0..=bytes.len() {
                            let chunks = [&bytes[..split], &bytes[split..]];
                            let streamed = wide_outcomes(
                                parser.parse_stream(chunks.into_iter().map(Ok::<_, ()>)),
                                &[0, split],
                                |f| match f {
                                    partial_json_repair::AzaJsonStreamFailure::Parse(f) => {
                                        format!("{f:?}")
                                    }
                                    other => panic!("source failure {other:?}"),
                                },
                            );
                            assert_eq!(whole, streamed, "{bytes:02x?} split at {split}");
                        }
                    }
                }
            }
        }
    }
}

/// Past several 4 KiB position checkpoints, fed in many small chunks so release, checkpoints and
/// pins all run: every position still maps to the same original byte as whole input.
#[test]
fn long_declared_streams_keep_original_positions() {
    let parser = AzaJsonParser {
        locations: true,
        diagnostics: AzaJsonDiagnosticsMode::On,
        ..AzaJsonParser::default()
    };
    let body: String = (0..900).map(|i| format!("\"é{i}😀漢\",")).collect();
    let text = format!("{{\"k\":[{body}tru,'x']}}\n[1,]");
    for size in [2, 4] {
        let bytes = declared(&text, size, true, &[0xdc00], 1);
        let whole = wide_outcomes(parser.parse_many(&bytes[..]), &[], |f| format!("{f:?}"));
        for chunk in [7, 4096] {
            let starts: Vec<usize> = (0..bytes.len()).step_by(chunk).collect();
            let streamed = wide_outcomes(
                parser.parse_stream(bytes.chunks(chunk).map(Ok::<_, ()>)),
                &starts,
                |f| match f {
                    partial_json_repair::AzaJsonStreamFailure::Parse(f) => format!("{f:?}"),
                    other => panic!("source failure {other:?}"),
                },
            );
            assert_eq!(whole, streamed, "size {size} chunk {chunk}");
        }
    }
}

/// A plain stream fed token-shaped pieces and every two-chunk split answers as whole input, over
/// strings holding every byte the string reader acts on (quotes, escapes, controls, brackets, commas,
/// colons) between long plain runs, and a string cut at the end. `locations` keeps it on recovery
/// (the tape does not serve it, `stream/tape_route.rs` `serves`), whose pauses inside a string are
/// what the splits move.
#[test]
fn token_fed_strings_answer_as_whole_input_at_every_split() {
    let text = concat!(
        "{\"t\":\"plain words run on and on, then a colon: here and [brackets] and {braces} too\"}\n",
        "{\"t\":\"escapes \\n and \\\" and \\u00e9 inside long prose that keeps going for a while\"}\n",
        "{\"t\":\"raw break\nthen code f() {\n  return x;\n} and 'single' quotes end\"}\n",
        "{\"t\":\"cut off mid string with no close at all and more plain text after it"
    );
    let parser = AzaJsonParser {
        locations: true,
        diagnostics: AzaJsonDiagnosticsMode::On,
        ..AzaJsonParser::default()
    };
    let whole = wide_outcomes(parser.parse_many(text), &[], |f| format!("{f:?}"));
    let mut plans: Vec<Vec<usize>> = (1..=7).map(|size| vec![size]).collect();
    // Token-shaped pieces: one to three tokens of one to eight bytes, as models deliver.
    plans.push(vec![3, 9, 1, 14, 6, 2, 11, 5, 8, 4, 17, 7]);
    for split in 1..text.len() {
        plans.push(vec![split, text.len()]);
    }
    for plan in &plans {
        let mut stream = AzaJsonStreamParser::new(parser.clone());
        let (mut at, mut index, mut starts, mut items) = (0, 0, Vec::new(), Vec::new());
        while at < text.len() {
            let mut end = (at + plan[index % plan.len()]).min(text.len());
            while !text.is_char_boundary(end) {
                end += 1;
            }
            starts.push(at);
            items.extend(stream.feed(&text[at..end]));
            (at, index) = (end, index + 1);
        }
        items.extend(stream.end());
        assert_eq!(
            wide_outcomes(items.into_iter(), &starts, |f| format!("{f:?}")),
            whole,
            "plan {plan:?}"
        );
    }
}

/// An undamaged object or list leaves with its closer, so a source that pauses behind a record never hides
/// it. `~` cuts the text into chunks, `|` parts the values of one feed; the last list is `end`.
#[test]
fn a_value_arrives_with_its_closer() {
    for (text, expected) in [
        (r#"Answer: {"a":1}~"#, &[r#"{"a":1}"#, "", ""][..]),
        (
            "{\"a\":1},\n~{\"b\":2},\n~",
            &[r#"{"a":1}"#, r#"{"b":2}"#, "", ""],
        ),
        (r#"{"a":1}~,{b:2}"#, &[r#"{"a":1}"#, r#"{"b":2}"#, ""]),
        (r#"{"a":1} {"b":2}~"#, &[r#"{"a":1}|{"b":2}"#, "", ""]),
        // A bare number may go on, so it waits, and what stands before it does not lose it.
        ("{\"a\":1}\n3~", &[r#"{"a":1}"#, "", "3"]),
        // Another language's spelling is no damage.
        ("{a:1},~{b: 'x',}~", &[r#"{"a":1}"#, r#"{"b":"x"}"#, "", ""]),
        // A lost quote: the text reads as an open string.
        ("{a\":1}~\n", &[r#"{"a":1}"#, "", ""]),
        // A damaged object may have closed too early, so it waits for the next byte, and behind a
        // comma for the next token: a member goes into it, a value of its own does not.
        ("{\"a\"=:1}~, b: 2}~", &["", "", "", r#"{"a":1,"b":2}"#]),
        (
            "{\"a\"::1},~{\"b\":2},\n~",
            &["", r#"{"a":1}|{"b":2}"#, "", ""],
        ),
        ("[1,2,]~", &["[1,2]", "", ""]),
        // Doubled braces of a prompt template.
        ("{{\"a\":1}}\n~", &[r#"{"a":1}"#, "", ""]),
        ("Hello {{name}}~", &["", "", "NoJsonFound"]),
        (r#"5" pipe: {"a":1}~"#, &[r#"{"a":1}"#, "", ""]),
        // Backticks that start a line and are no fence.
        ("`foo` is {\"a\":1}~", &[r#"{"a":1}"#, "", ""]),
        ("```js~on\n{\"a\":1}~\n```", &["", r#"{"a":1}"#, "", ""]),
        // The last line starts before what the read behind the first chunk already saw.
        // An empty one is a value only where nothing else stands on its line.
        ("{}\n ~[]", &["", "{}", "[]"]),
        ("\"\n ~[", &["", "", r#""\n [""#]),
    ] {
        let mut stream = AzaJsonStreamParser::default();
        let shown = |item: partial_json_repair::AzaJsonStreamItem<'static>| match item {
            Ok(success) => canonical_of(&success.value),
            Err(failed) => format!("{:?}", failed.failure),
        };
        let mut fed: Vec<String> = Vec::new();
        for chunk in text.split('~') {
            fed.push(stream.feed(chunk).map(shown).collect::<Vec<_>>().join("|"));
        }
        fed.push(stream.end().map(shown).collect::<Vec<_>>().join("|"));
        assert_eq!(fed, expected, "{text:?}");
    }
}
