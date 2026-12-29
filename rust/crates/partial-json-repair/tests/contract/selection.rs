//! Skipping must remove the same content through whole-input and streaming recovery, including
//! damaged subtrees and report scoping. The live corpus gates shared recorded cases; these tests
//! cover route boundaries and selector combinations that a whole-input case cannot exercise.

use core::num::NonZeroUsize;
use partial_json_repair::{AzaJsonChunk, AzaJsonSuccess};
use partial_json_repair::{
    AzaJsonDiagnosticsMode, AzaJsonFragment, AzaJsonParseFailure, AzaJsonParser,
    AzaJsonPathSegment, AzaJsonRepairKind, AzaJsonScalarKind, AzaJsonString,
    AzaJsonSwitchableRepair, canonical_of,
};
use std::borrow::Cow;

fn invalid_skip_parser() -> AzaJsonParser {
    AzaJsonParser {
        skip: vec![vec![AzaJsonPathSegment::Index(0)]].into(),
        ..AzaJsonParser::default()
    }
}

#[test]
fn dropping_a_selected_dangerous_member_keeps_its_safe_sibling() {
    let parser = AzaJsonParser {
        on_dangerous_key: partial_json_repair::AzaJsonDangerousKeyPolicy::Drop,
        ..AzaJsonParser::default()
    }
    .select(vec![vec![AzaJsonPathSegment::Any]])
    .expect("selector");
    for dropped in [r#"{"x":1}"#, "[1]", "{}", "[]", "null", "1", r#""text""#] {
        let source = format!(r#"{{"__proto__":{dropped},"y":2}}"#);
        let result = parser.parse(source.as_str()).expect("recoverable");
        assert_eq!(
            result.value.len(),
            1,
            "only the dangerous member goes: {source}"
        );
        assert_eq!(canonical_of(&result.value[0].value), "2");
        assert_eq!(
            result.value[0].path,
            vec![partial_json_repair::AzaJsonPathStep::Key("y".into())]
        );
        for split in 0..=source.len() {
            let mut stream = parser.stream_parser();
            let mut values: Vec<_> = stream.feed(&source[..split]).collect();
            values.extend(stream.feed(&source[split..]));
            values.extend(stream.end());
            let matches: Vec<_> = values
                .into_iter()
                .map(|item| item.expect("safe sibling").value)
                .collect();
            assert_eq!(matches.len(), 1, "split {split}: {source}");
            assert_eq!(
                matches[0].value, result.value[0].value,
                "split {split}: {source}"
            );
            assert_eq!(
                matches[0].path, result.value[0].path,
                "split {split}: {source}"
            );
        }
    }
}

#[test]
fn selected_words_end_before_a_quote_followed_by_a_colon() {
    let source = r#"{"a":[1},"b,{"c":"long text}"#;
    let parser = AzaJsonParser {
        locations: true,
        ..AzaJsonParser::default()
    }
    .select(vec![vec![AzaJsonPathSegment::AnyDepth]])
    .unwrap();
    let matches = parser.parse(source).unwrap().value;
    let word = matches
        .iter()
        .find(|m| canonical_of(&m.value) == r#""c""#)
        .unwrap();
    let span = word.span.as_ref().unwrap();
    assert_eq!(span.start.offset..span.end.offset, 14..15);
    for split in 0..=source.len() {
        let mut stream = parser.stream_parser();
        let mut items: Vec<_> = stream.feed(&source[..split]).collect();
        items.extend(stream.feed(&source[split..]));
        items.extend(stream.end());
        let word = items
            .iter()
            .map(|item| &item.as_ref().unwrap().value)
            .find(|m| canonical_of(&m.value) == r#""c""#)
            .unwrap_or_else(|| panic!("missing word at {split}: {items:?}"));
        let span = word.span.as_ref().unwrap();
        let abs = |chunk, offset| {
            if chunk == Some(1) {
                split + offset
            } else {
                offset
            }
        };
        assert_eq!(
            abs(span.start.chunk(), span.start.offset)..abs(span.end.chunk(), span.end.offset),
            14..15,
            "split {split}"
        );
    }
}

#[test]
fn whole_occurrences_keep_replaced_values_in_close_order() {
    let parser = AzaJsonParser {
        // Replacement is `Resolve`'s behaviour; the default keeps both members.
        duplicate_keys: partial_json_repair::AzaJsonDuplicateKeys::Resolve,
        ..AzaJsonParser::default()
    }
    .select(vec![vec![AzaJsonPathSegment::AnyDepth]])
    .expect("selector")
    .occurrences();
    let source = r#"{"a":{"x":1},"a":{"x":2}}"#;
    let result = parser.parse(source).expect("recovered");
    let values: Vec<_> = result
        .value
        .iter()
        .map(|matched| canonical_of(&matched.value))
        .collect();
    assert_eq!(
        values,
        ["1", r#"{"x":1}"#, "2", r#"{"x":2}"#, r#"{"a":{"x":2}}"#]
    );
    let mut stream = parser.stream_parser();
    let mut matches: Vec<_> = stream
        .feed(source)
        .map(|item| item.expect("match").value)
        .collect();
    matches.extend(stream.end().map(|item| item.expect("tail").value));
    assert_eq!(
        matches
            .iter()
            .map(|matched| canonical_of(&matched.value))
            .collect::<Vec<_>>(),
        values
    );
}

#[test]
fn selected_rows_survive_an_early_list_close() {
    use AzaJsonPathSegment::{Index, Key};
    let input = r#"{"rows":[[1,2]], [3,4]], "n":1}"#;
    let rows = Key("rows".into());
    let second = vec![rows.clone(), Index(1)];
    for (paths, want) in [
        (vec![second.clone()], vec!["[3,4]"]),
        (vec![vec![rows.clone()]], vec!["[[1,2],[3,4]]"]),
        (
            vec![vec![], second],
            vec![r#"{"rows":[[1,2],[3,4]],"n":1}"#, "[3,4]"],
        ),
    ] {
        let parser = AzaJsonParser::default().select(paths).unwrap();
        let whole: Vec<_> = parser
            .parse_many(input)
            .map(|item| canonical_of(&item.unwrap().value.value))
            .collect();
        assert_eq!(whole, want);
        for at in 0..=input.len() {
            let mut stream = parser.stream_parser();
            let mut items: Vec<_> = stream.feed(&input[..at]).collect();
            items.extend(stream.feed(&input[at..]));
            items.extend(stream.end());
            let got: Vec<_> = items
                .iter()
                .map(|item| canonical_of(&item.as_ref().unwrap().value.value))
                .collect();
            assert_eq!(got, want, "split at {at}");
        }
    }
}

#[test]
fn selected_rows_stay_at_their_original_indices_after_release() {
    use AzaJsonPathSegment::{Index, Key};
    let row = |index| vec![Key("rows".into()), Index(index)];
    let parser = AzaJsonParser::default()
        .select(vec![row(0), row(1)])
        .unwrap()
        .occurrences();
    let mut stream = parser.stream_parser();
    let value = format!(r#"["{}"]"#, "x".repeat(8192));
    let first = format!(r#"{{"rows":[{value}]"#);
    let before: Vec<_> = stream.feed(&first).collect();
    assert_eq!(before.len(), 1);
    let mut after: Vec<_> = stream.feed(", [42]]}").collect();
    after.extend(stream.end());
    assert_eq!(after.len(), 1);
    assert_eq!(
        canonical_of(&after[0].as_ref().unwrap().value.value),
        "[42]"
    );
    assert_eq!(
        canonical_of(&before[0].as_ref().unwrap().value.value),
        value
    );
}

#[test]
fn a_selected_root_can_reopen_rows_until_the_member_has_been_delivered() {
    let source = r#"{"rows":[[1,2]], [3,4]], "n":1}"#;
    for (path, want) in [
        (vec![], r#"{"rows":[[1,2],[3,4]],"n":1}"#),
        (vec![AzaJsonPathSegment::Key("rows".into())], "[[1,2]]"),
    ] {
        let parser = AzaJsonParser::default()
            .select(vec![path])
            .unwrap()
            .occurrences();
        let mut stream = parser.stream_parser();
        let (first, rest) = source.split_at(source.find(", [").unwrap());
        let mut items: Vec<_> = stream.feed(first).collect();
        items.extend(stream.feed(rest));
        items.extend(stream.end());
        assert_eq!(items.len(), 1);
        assert_eq!(
            canonical_of(&items.pop().unwrap().unwrap().value.value),
            want
        );
    }
}

#[test]
fn dropping_leading_members_preserves_the_next_record() {
    let parser = AzaJsonParser {
        on_dangerous_key: partial_json_repair::AzaJsonDangerousKeyPolicy::Drop,
        ..AzaJsonParser::default()
    }
    .select(vec![vec![
        AzaJsonPathSegment::AnyDepth,
        AzaJsonPathSegment::Key("a".into()),
    ]])
    .unwrap()
    .occurrences();
    // An empty result passes a negative check for an invented key. Require the actual record.
    for source in [
        r#"{"__proto__":[], {"a":1}}"#,
        r#"{"__proto__":[] , {"a":1}}"#,
        r#"{"constructor":0,"__proto__":{} , {"a":1}}"#,
    ] {
        for split in 0..=source.len() {
            let mut stream = parser.stream_parser();
            let mut items: Vec<_> = stream.feed(&source[..split]).collect();
            items.extend(stream.feed(&source[split..]));
            items.extend(stream.end());
            assert_eq!(items.len(), 1, "{source} at {split}");
            let hit = items.pop().unwrap().unwrap().value;
            assert_eq!(
                *hit.path,
                [partial_json_repair::AzaJsonPathStep::Key("a".into())]
            );
            assert_eq!(canonical_of(&hit.value), "1");
        }
    }
}

#[test]
fn source_occurrences_distinguish_absent_keys_and_unfinished_values() {
    let select = |path| {
        AzaJsonParser::default()
            .select(vec![path])
            .unwrap()
            .occurrences()
    };
    let a = AzaJsonPathSegment::Key("a".into());
    let nested = select(vec![AzaJsonPathSegment::Key("".into()), a.clone()]);
    let missing = r#"{"__proto__":[], {"a":1}}"#;
    assert!(!nested.parse_many(missing).any(|item| item.is_ok()));
    assert!(nested.parse_many(r#"{"":{"a":1}}"#).next().unwrap().is_ok());

    let all = select(vec![AzaJsonPathSegment::AnyDepth, a]);
    for source in [
        r#"{"a":"ok","b":{"a":12"#,
        r#"{"a":hello true,"b":{"a":hello false"#,
    ] {
        let mut matches = all.parse_many(source);
        let first = matches.next().unwrap().unwrap();
        let last = matches.next().unwrap().unwrap();
        assert!(first.completion.unwrap().cut.is_none());
        assert!(last.completion.unwrap().cut.is_some(), "{source}");
    }
}

#[test]
fn occurrence_many_reports_only_work_before_delivery_and_never_fabricates_empty_recovery() {
    let parser = AzaJsonParser {
        diagnostics: AzaJsonDiagnosticsMode::On,
        ..AzaJsonParser::default()
    }
    .select(vec![vec![AzaJsonPathSegment::Key("a".into())]])
    .expect("selector")
    .occurrences();
    let mut items = parser.parse_many(r#"{"a":1,"b":unquoted}"#);
    let first = items.next().expect("early match").expect("recovered");
    assert_eq!(canonical_of(&first.value.value), "1");
    assert_eq!(
        first.diagnostics.expect("requested report").counts.repairs,
        0
    );
    assert!(items.next().is_none());
    let failed = parser
        .parse_many("...]")
        .next()
        .expect("refusal")
        .expect_err("not JSON");
    // Text alone is no value unless the caller asks for it, selected or not.
    assert!(matches!(
        failed.failure,
        partial_json_repair::AzaJsonParseFailure::NoJsonFound
    ));
    let plain = AzaJsonParser::default().parse("...]");
    assert!(matches!(
        plain.expect_err("not JSON").failure,
        partial_json_repair::AzaJsonParseFailure::NoJsonFound
    ));
}

#[test]
fn cancelling_source_occurrences_keeps_pending_matches_and_the_open_root_cut() {
    let parser = AzaJsonParser::default()
        .select(vec![vec![AzaJsonPathSegment::AnyDepth]])
        .expect("selector")
        .occurrences();
    // A cut record: the root is still open when the read is cancelled, on every route.
    let mut items = parser.parse_many(r#"{"a":{"x":1},"b":2"#);
    assert_eq!(
        canonical_of(&items.next().expect("first").expect("match").value.value),
        "1"
    );
    let stopped = items.cancel();
    assert!(!stopped.completion.expect("open root").is_complete());
    let matches = stopped.matches.expect("pending recovery");
    assert!(
        matches
            .iter()
            .any(|matched| canonical_of(&matched.value) == r#"{"x":1}"#)
    );
    assert!(!matches.iter().any(|matched| matched.path.last()
        == Some(&partial_json_repair::AzaJsonPathStep::Key("x".into()))));

    // Every match of a value may be read before the first comes out: a cancel hands back the rest
    // and reports the root complete, which it is.
    let mut items = parser.parse_many(r#"{"a":{"x":1},"b":2}"#);
    assert_eq!(
        canonical_of(&items.next().expect("first").expect("match").value.value),
        "1"
    );
    let stopped = items.cancel();
    assert!(stopped.completion.expect("read root").is_complete());
    let pending: Vec<_> = stopped
        .matches
        .expect("pending matches")
        .iter()
        .map(|matched| canonical_of(&matched.value))
        .collect();
    assert_eq!(pending, [r#"{"x":1}"#, "2", r#"{"a":{"x":1},"b":2}"#]);
}

#[test]
fn early_container_refusal_includes_duplicate_key_policy_at_its_opener() {
    let parser = AzaJsonParser {
        diagnostics: AzaJsonDiagnosticsMode::On,
        duplicate_keys: partial_json_repair::AzaJsonDuplicateKeys::Resolve,
        ..AzaJsonParser::default()
    }
    .select(vec![vec![
        AzaJsonPathSegment::AnyDepth,
        AzaJsonPathSegment::Key("a".into()),
    ]])
    .expect("selector")
    .fragments()
    .expect("fragment mode");
    let mut stream = parser.stream_parser();
    let first: Vec<_> = stream.feed(r#"{"a":{"a":1},"#).collect();
    // The refusal, then the start, text and end of the number inside.
    assert_eq!(first.len(), 4);
    assert_eq!(
        first[0]
            .as_ref()
            .expect_err("container")
            .diagnostics
            .as_ref()
            .expect("report")
            .counts
            .repairs,
        0
    );
    let second: Vec<_> = stream.feed(r#""a":{"a":2}}"#).collect();
    assert_eq!(second.len(), 4);
    assert_eq!(
        second[0]
            .as_ref()
            .expect_err("container")
            .diagnostics
            .as_ref()
            .expect("report")
            .counts
            .repairs,
        1
    );
    assert!(stream.end().next().is_none());
}

#[cfg(all(feature = "std", feature = "serde"))]
#[test]
fn invalid_skip_does_not_read_a_typed_record_source() {
    let mut source = std::io::Cursor::new(b"{}".as_slice());
    {
        let mut records = invalid_skip_parser().records::<serde_json::Value, _>(&mut source);
        let failed = records
            .next()
            .expect("configuration failure")
            .expect_err("invalid path");
        let partial_json_repair::AzaJsonTypedFailure::Recovery(failed) = failed else {
            panic!("configuration failure must retain its recovery type");
        };
        assert!(matches!(
            failed.failure,
            AzaJsonParseFailure::InvalidOptions { .. }
        ));
        assert!(
            records.next().is_none(),
            "configuration failure ends record reading"
        );
    }
    assert_eq!(
        source.position(),
        0,
        "the native Read source remains unread"
    );
}

#[cfg(all(feature = "std", feature = "serde"))]
#[test]
fn typed_records_apply_skip_before_conversion() {
    let source = r#"{"a":{"nested":1},"b":2}"#;
    let parser = AzaJsonParser {
        skip: vec![vec![AzaJsonPathSegment::Key("a".into())]].into(),
        ..AzaJsonParser::default()
    };
    let mut records = parser.records::<std::collections::BTreeMap<String, u32>, _>(
        std::io::Cursor::new(source.as_bytes()),
    );
    let record = records
        .next()
        .expect("record")
        .expect("only numeric b remains");
    assert_eq!(
        record.converted.value,
        std::collections::BTreeMap::from([("b".into(), 2)])
    );
    assert_eq!(
        record.end,
        source.len(),
        "record offsets still cover the original source"
    );
    assert!(records.next().is_none());
}

#[test]
fn invalid_skip_is_visible_before_feeding_a_view() {
    let mut stream = partial_json_repair::AzaJsonStreamParser::new(invalid_skip_parser()).viewed();
    assert!(
        matches!(stream.view(), Err(failed) if matches!(failed.failure, AzaJsonParseFailure::InvalidOptions { .. }))
    );
    let failed = stream
        .feed("{}")
        .next()
        .expect("iteration still owes the failure")
        .expect_err("invalid path");
    assert!(matches!(
        failed.failure,
        AzaJsonParseFailure::InvalidOptions { .. }
    ));
}

#[test]
fn invalid_skip_is_a_manual_stream_failure() {
    for input in [None, Some("{}")] {
        let mut stream = partial_json_repair::AzaJsonStreamParser::new(invalid_skip_parser());
        let item = match input {
            Some(input) => stream.feed(input).next(),
            None => stream.end().next(),
        }
        .expect("configuration failure");
        assert!(matches!(
            item.expect_err("invalid path").failure,
            AzaJsonParseFailure::InvalidOptions { .. }
        ));
    }
}

#[test]
fn invalid_skip_does_not_consume_a_synchronous_source() {
    let mut source = [Ok::<_, ()>("{}")].into_iter();
    {
        let mut stream = invalid_skip_parser().parse_stream(source.by_ref());
        let failed = stream
            .next()
            .expect("configuration failure")
            .expect_err("invalid path");
        assert!(matches!(
            failed.failure,
            partial_json_repair::AzaJsonStreamFailure::Parse(
                AzaJsonParseFailure::InvalidOptions { .. }
            )
        ));
        assert!(stream.next().is_none());
    }
    assert_eq!(
        source.next(),
        Some(Ok("{}")),
        "the native iterator remains unread"
    );
}

fn skip_observation(
    success: AzaJsonSuccess<'_, partial_json_repair::AzaJsonDocument<'_>>,
) -> (String, bool) {
    // Chunk-coordinate metadata can vary; recovered content and source completion cannot.
    (
        canonical_of(&success.value),
        success.completion.expect("value completion").is_complete(),
    )
}

fn assert_skip_chunks(
    parser: &AzaJsonParser,
    chunks: [AzaJsonChunk<'_>; 2],
    expected: &(String, bool),
) {
    let mut stream = partial_json_repair::AzaJsonStreamParser::new(parser.clone());
    let mut values = Vec::new();
    for chunk in chunks {
        values.extend(
            stream
                .feed(chunk)
                .map(|item| skip_observation(item.expect("stream recovery"))),
        );
    }
    values.extend(
        stream
            .end()
            .map(|item| skip_observation(item.expect("EOF recovery"))),
    );
    assert_eq!(values, vec![expected.clone()], "manual input: {chunks:?}");
    let pulled: Vec<_> = parser
        .parse_stream(chunks.into_iter().map(Ok::<_, ()>))
        .map(|item| skip_observation(item.expect("source recovery")))
        .collect();
    assert_eq!(pulled, values, "native iterator input: {chunks:?}");
}

#[test]
fn ordinary_skip_keeps_open_subtrees_out_of_views() {
    let parser = AzaJsonParser {
        skip: vec![vec![AzaJsonPathSegment::Key("a".into())]].into(),
        ..AzaJsonParser::default()
    };
    let mut stream = partial_json_repair::AzaJsonStreamParser::new(parser).viewed();
    for chunk in [r#"{"b":2,"a":"#, r#"{"open":"text"#] {
        assert_eq!(stream.feed(chunk).count(), 0, "the root is still open");
        let shown = stream.view().expect("valid settings").expect("kept member");
        assert_eq!(canonical_of(&shown.value), r#"{"b":2}"#);
        let borrowed = stream.open_view().expect("borrowed open root");
        let partial_json_repair::AzaJsonOpenNode::Object(object) = borrowed.root() else {
            panic!("an unfinished object remains open");
        };
        assert!(object.get("a").is_none());
        assert!(object.get("b").is_some());
    }
    let values: Vec<_> = stream
        .end()
        .map(|item| skip_observation(item.expect("EOF recovery")))
        .collect();
    assert_eq!(values, vec![(r#"{"b":2}"#.into(), false)]);
}

#[test]
fn skipped_string_prefix_never_reaches_owned_or_borrowed_views() {
    let parser = AzaJsonParser {
        skip: vec![vec![AzaJsonPathSegment::Key("a".into())]].into(),
        ..AzaJsonParser::default()
    };
    let mut stream = partial_json_repair::AzaJsonStreamParser::new(parser).viewed();
    for chunk in [r#"{"b":2,"a":"hidden"#, " suffix"] {
        stream.feed(chunk).for_each(drop);
        assert_eq!(
            canonical_of(&stream.view().expect("settings").expect("root").value),
            r#"{"b":2}"#
        );
        assert_eq!(
            canonical_of(&stream.open_view().expect("open root").to_owned()),
            r#"{"b":2}"#
        );
    }
    let values: Vec<_> = stream
        .end()
        .map(|item| skip_observation(item.expect("recovery")))
        .collect();
    assert_eq!(values, vec![(r#"{"b":2}"#.into(), false)]);
}

#[test]
fn strict_skip_retains_held_refusal_until_eof() {
    for chunks in [vec!["[-Infinity", "x]"], vec![r#""a\q\q\q\q""#]] {
        let parser = AzaJsonParser {
            skip: vec![vec![AzaJsonPathSegment::Key("a".into())]].into(),
            ..AzaJsonParser::strict()
        };
        let mut stream = partial_json_repair::AzaJsonStreamParser::new(parser);
        for chunk in chunks {
            assert_eq!(
                stream.feed(chunk).count(),
                0,
                "candidate still waits for its follower"
            );
        }
        let failed = stream
            .end()
            .next()
            .expect("owed outcome")
            .expect_err("refused spelling");
        assert!(matches!(
            failed.failure,
            AzaJsonParseFailure::PolicyRefused {
                recovered: Some(_),
                ..
            }
        ));
    }
}

#[test]
/// A skipped key's repeats change nothing the caller receives, so the default report omits them
/// (docs/API.md "Diagnostics describe the requested recovery"); the dangling key still fails.
fn strict_skip_omits_skipped_duplicates_before_a_dangling_key() {
    let parser = AzaJsonParser {
        skip: vec![vec![AzaJsonPathSegment::Key("a".into())]].into(),
        diagnostics: AzaJsonDiagnosticsMode::On,
        duplicate_keys: partial_json_repair::AzaJsonDuplicateKeys::Resolve,
        ..AzaJsonParser::strict()
    };
    let mut stream = partial_json_repair::AzaJsonStreamParser::new(parser);
    for chunk in [
        r#"{"a":"x"#,
        r#"y","a":"x"#,
        r#"y","a":"x"#,
        r#"y","kkkkkkkkk"#,
    ] {
        stream.feed(chunk).for_each(drop);
    }
    let failed = stream
        .end()
        .next()
        .expect("outcome")
        .expect_err("unfinished key");
    assert_eq!(
        failed.diagnostics.expect("requested report").counts.repairs,
        0
    );
}

#[test]
fn wildcard_skip_queries_preserve_views_and_placement_at_every_split() {
    use AzaJsonPathSegment::{Any, AnyDepth, Key};
    let source = r#"{"hidden":"root","rows":[{"hidden":"discard","keep":"yes"},{"nested":{"hidden":"discard"}}],"keep":"root"}"#;
    let cases = [
        (
            vec![AnyDepth, Key("hidden".into())],
            r#"{"rows":[{"keep":"yes"},{"nested":{}}],"keep":"root"}"#,
        ),
        (
            vec![Key("rows".into()), Any, Key("hidden".into())],
            r#"{"hidden":"root","rows":[{"keep":"yes"},{"nested":{"hidden":"discard"}}],"keep":"root"}"#,
        ),
        (
            vec![AnyDepth, Key("rows".into()), AnyDepth, Key("hidden".into())],
            r#"{"hidden":"root","rows":[{"keep":"yes"},{"nested":{}}],"keep":"root"}"#,
        ),
    ];
    for (index, (path, expected)) in cases.into_iter().enumerate() {
        let parser = AzaJsonParser {
            skip: vec![path].into(),
            ..Default::default()
        };
        assert_eq!(
            canonical_of(&parser.parse(source).expect("whole value").value),
            expected
        );
        for split in 0..=source.len() {
            let mut stream = partial_json_repair::AzaJsonStreamParser::new(parser.clone()).viewed();
            let mut completed = Vec::new();
            for chunk in [&source[..split], &source[split..]] {
                completed.extend(
                    stream
                        .feed(chunk)
                        .map(|item| canonical_of(&item.expect("value").value)),
                );
                let shown = stream
                    .view()
                    .expect("valid selectors")
                    .map(|snapshot| canonical_of(&snapshot.value));
                if index == 0
                    && let Some(shown) = &shown
                {
                    assert!(!shown.contains("\"hidden\":"), "split {split}: {shown}");
                }
                if let Some(borrowed) = stream.open_view() {
                    assert_eq!(Some(canonical_of(&borrowed.to_owned())), shown);
                }
            }
            completed.extend(
                stream
                    .end()
                    .map(|item| canonical_of(&item.expect("EOF value").value)),
            );
            assert_eq!(completed, vec![expected], "split {split}");
        }
    }
}

#[test]
fn ordinary_streams_honor_skip_at_every_split() {
    for source in [
        r#"{"a":{"nested":"☃"},"b":"🦋"}"#,
        r#"{"b":"🦋","a":{"open":"☃"#,
    ] {
        let parser = AzaJsonParser {
            skip: vec![vec![AzaJsonPathSegment::Key("a".into())]].into(),
            ..AzaJsonParser::default()
        };
        let expected = skip_observation(parser.parse(source).expect("whole recovery"));
        for split in 0..=source.len() {
            let bytes = source.as_bytes();
            assert_skip_chunks(
                &parser,
                [
                    AzaJsonChunk::Bytes(&bytes[..split]),
                    AzaJsonChunk::Bytes(&bytes[split..]),
                ],
                &expected,
            );
            if source.is_char_boundary(split) {
                assert_skip_chunks(
                    &parser,
                    [
                        AzaJsonChunk::Text(&source[..split]),
                        AzaJsonChunk::Text(&source[split..]),
                    ],
                    &expected,
                );
            }
        }
        let wide: Vec<_> = source.encode_utf16().collect();
        for split in 0..=wide.len() {
            assert_skip_chunks(
                &parser,
                [
                    AzaJsonChunk::Utf16(&wide[..split]),
                    AzaJsonChunk::Utf16(&wide[split..]),
                ],
                &expected,
            );
        }
    }
}

/// The recovered value canonically, and each repair as its kind, how deep it was reported, and
/// where. Depth alone cannot tell a repair inside the skipped member from one beside it, and that
/// is the distinction both cases below turn on.
fn skipping_a(src: &str) -> (String, Vec<(AzaJsonRepairKind, usize, usize)>) {
    let options = AzaJsonParser {
        diagnostics: AzaJsonDiagnosticsMode::On,
        skip: vec![vec![AzaJsonPathSegment::Key("a".into())]].into(),
        ..AzaJsonParser::default()
    };
    let outcome = options.parse(src).expect("damaged input still recovers");
    let report = outcome.diagnostics.expect("asked for above");
    (
        canonical_of(&outcome.value),
        report
            .repairs
            .iter()
            .map(|r| (r.kind, r.path.len(), r.at.offset))
            .collect(),
    )
}

/// A skipped subtree the input ended inside is still skipped.
///
/// It reaches the tree by a different door: its closer never arrives, so the placement site in the
/// unwind never sees it and the end-of-input finaliser closes it instead. That door did not ask,
/// which left `skip` correct on well-formed documents and silently ignored on damaged ones.
///
/// The repairs are half the assertion. Each frame inside the skip would otherwise report its own
/// `unclosed-*`, describing content the caller declined and dropping `confidence` for it — and the
/// surviving one is reported at the ROOT, which only holds while the skipped member's key is
/// consumed rather than left waiting.
#[test]
fn a_truncated_skipped_subtree_leaves_nothing_behind() {
    let (value, repairs) = skipping_a(r#"{"a": {"b": [1, 2"#);
    assert_eq!(value, "{}");
    assert_eq!(
        repairs,
        vec![(
            AzaJsonRepairKind::Switchable(AzaJsonSwitchableRepair::UnclosedObject),
            0,
            17
        )],
        "only the root is unclosed in the caller's scope, and it is reported AT the root"
    );
}

/// A skipped member's own repairs STAY, and confidence still falls for them.
///
/// Measured on the reference, and the reason is that they describe the SOURCE, which still holds
/// the member — `repair()` hands back text that includes it. Retracting them instead was tried and
/// moved 27 recorded rows, so this is a guard against a plausible-looking simplification, not a
/// restatement of the code.
#[test]
fn a_skipped_member_keeps_the_repairs_its_source_earned() {
    let parser = AzaJsonParser {
        skip: vec![vec![AzaJsonPathSegment::Key("a".into())]].into(),
        ..AzaJsonParser::default()
    };
    assert_eq!(
        parser
            .repair(r#"{'a': 'b', 'c': 'd'}"#)
            .expect("repair skipped source")
            .value
            .text()
            .as_deref(),
        Some(r#"{"a": "b", "c": "d"}"#)
    );
    let (value, repairs) = skipping_a(r#"{'a': 'b', 'c': 'd'}"#);
    assert_eq!(value, r#"{"c":"d"}"#);
    let quote = AzaJsonRepairKind::Switchable(AzaJsonSwitchableRepair::SingleQuote);
    // All four quoted tokens, the skipped member's key AND its value among them. Offset 6 is `'b'`,
    // reported one level deep at `["a"]` — the entry retraction would take and the one that decides
    // this test. Compared whole rather than counted, so a fifth repair or a moved offset also fails.
    assert_eq!(
        repairs,
        vec![(quote, 0, 1), (quote, 1, 6), (quote, 0, 11), (quote, 1, 16)]
    );
}

/// Skipping changes what a report describes, not what recovery must examine. A refused spelling
/// in the removed subtree therefore spends the error budget and fails the outcome, while ordinary
/// diagnostics remain empty because the caller declined that content.
#[test]
fn a_refusal_inside_skipped_content_spends_the_budget_without_entering_the_report() {
    let source = r#"{"a": {'b': 1}, "c": 2}"#;
    let parser = AzaJsonParser {
        diagnostics: AzaJsonDiagnosticsMode::On,
        skip: vec![vec![AzaJsonPathSegment::Key("a".into())]].into(),
        recover: AzaJsonParser::default()
            .recover
            .without(AzaJsonSwitchableRepair::SingleQuote),
        max_errors: NonZeroUsize::MIN,
        ..AzaJsonParser::default()
    };
    let failed = parser
        .parse(source)
        .expect_err("strict policy refuses the skipped spelling");
    assert!(matches!(
        failed.failure,
        AzaJsonParseFailure::PolicyRefused { .. }
    ));
    let report = failed.diagnostics.expect("asked for above");
    assert!(
        report.errors.is_empty(),
        "hidden errors: {:?}",
        report.errors
    );
    assert_eq!(report.counts.errors, 0);
    assert!(
        !report.scan_complete,
        "the hidden refusal still spent max_errors"
    );
}

#[test]
fn selected_parser_returns_typed_matches_with_source_identity() {
    let parser = AzaJsonParser {
        locations: true,
        ..AzaJsonParser::default()
    }
    .select(vec![vec![AzaJsonPathSegment::Key("a".into())]])
    .expect("valid selector");
    let outcome = parser
        .parse(r#"{"a": {"b": 1}, "c": 2}"#)
        .expect("valid JSON matches");
    assert_eq!(outcome.value.len(), 1);
    let matched = &outcome.value[0];
    assert_eq!(canonical_of(&matched.value), r#"{"b":1}"#);
    assert_eq!(canonical_of(&matched.path), r#"["a"]"#);
    assert_eq!(matched.value_index, 0);
    assert_eq!(matched.span.as_ref().expect("a match span").start.offset, 6);
    assert_eq!(matched.span.as_ref().expect("a match span").end.offset, 14);
    assert_eq!(matched.selectors, vec![0]);
}

#[test]
fn selected_snapshot_queries_preserve_wildcard_matches_at_every_split() {
    use AzaJsonPathSegment::{AnyDepth, Key};
    let source = r#"{"nested":{"keep":"yes"},"keep":"root"}"#;
    let path = vec![AnyDepth, Key("keep".into())];
    let parser = AzaJsonParser::default()
        .select(vec![path.clone(), path])
        .expect("valid selectors");
    for split in 0..=source.len() {
        let mut stream = parser.stream_parser().viewed();
        let mut completed = Vec::new();
        for chunk in [&source[..split], &source[split..]] {
            completed.extend(stream.feed(chunk).map(|item| item.expect("match").value));
            // Repeated reads must neither duplicate selector IDs nor move the live automaton.
            for _ in 0..2 {
                if let Some(view) = stream.view().expect("valid selection") {
                    for matched in &view.value {
                        assert_eq!(matched.selectors, vec![0, 1], "split {split}");
                    }
                }
            }
        }
        completed.extend(stream.end().map(|item| item.expect("EOF match").value));
        assert_eq!(
            completed
                .iter()
                .map(|matched| canonical_of(&matched.value))
                .collect::<Vec<_>>(),
            vec![r#""yes""#, r#""root""#],
            "split {split}"
        );
        for matched in completed {
            assert_eq!(matched.selectors, vec![0, 1]);
        }
    }
}

#[test]
fn selected_string_fragments_cross_chunks_without_repeating_decoded_content() {
    let parser = AzaJsonParser::default()
        .select(vec![vec![AzaJsonPathSegment::Key("msg".into())]])
        .expect("valid selector")
        .fragments()
        .expect("fragment mode is compatible");
    let mut stream = parser.stream_parser();
    let mut fragments = Vec::new();
    for chunk in [r#"{"msg":"hel"#, r#"lo\n"#, "!\"}"] {
        fragments.extend(
            stream
                .feed(chunk)
                .map(Result::unwrap)
                .map(|success| success.value.into_owned()),
        );
    }
    fragments.extend(
        stream
            .end()
            .map(Result::unwrap)
            .map(|success| success.value),
    );

    assert!(matches!(
        &fragments[0],
        AzaJsonFragment::Start {
            id: 0,
            value_index: 0,
            scalar: AzaJsonScalarKind::String,
            ..
        }
    ));
    let text: Vec<AzaJsonString<'static>> = fragments
        .iter()
        .filter_map(|fragment| match fragment {
            AzaJsonFragment::Data { text, .. } => Some(text.clone()),
            _ => None,
        })
        .collect();
    // Each chunk's decided text leaves as one piece, its escape decoded inside it (TypeScript's
    // answer too); nothing is repeated.
    assert_eq!(
        text,
        vec![
            AzaJsonString::Text(Cow::Owned("hel".into())),
            AzaJsonString::Text(Cow::Owned("lo\n".into())),
            AzaJsonString::Text(Cow::Owned("!".into()))
        ]
    );
    assert!(matches!(
        fragments.last(),
        Some(AzaJsonFragment::End { id: 0, .. })
    ));
}

#[test]
fn bare_fragments_use_recovered_numbers_and_bound_each_piece() {
    let parser = AzaJsonParser {
        exact_numbers: true,
        max_scalar: NonZeroUsize::new(8192).expect("bound"),
        ..AzaJsonParser::default()
    }
    .select(vec![vec![AzaJsonPathSegment::Key("value".into())]])
    .expect("selector")
    .fragments()
    .expect("fragment mode is compatible");
    for (spelling, scalar) in [
        ("+1".to_string(), AzaJsonScalarKind::Number),
        ("True".to_string(), AzaJsonScalarKind::Literal),
        ("7".repeat(5000), AzaJsonScalarKind::Number),
    ] {
        let input = format!("{{\"value\":{spelling}}}");
        let mut stream = parser.stream_parser();
        let fragments: Vec<_> = stream
            .feed(input)
            .map(|item| item.expect("fragment").value)
            .collect();
        assert!(matches!(
            &fragments[0],
            AzaJsonFragment::Start { scalar: actual, .. } if *actual == scalar
        ));
        let pieces: Vec<_> = fragments
            .iter()
            .filter_map(|fragment| match fragment {
                AzaJsonFragment::Data { text, .. } => Some(text.as_str().expect("ASCII spelling")),
                _ => None,
            })
            .collect();
        if spelling.len() > 4096 {
            assert!(
                pieces.len() > 1,
                "large spelling must be delivered in pieces"
            );
        }
        let expected = match spelling.as_str() {
            "+1" => "1",
            "True" => "true",
            _ => &spelling,
        };
        assert_eq!(pieces.concat(), expected);
        assert!(matches!(
            fragments.last(),
            Some(AzaJsonFragment::End { .. })
        ));
    }
}

#[test]
fn streamed_words_release_delivered_text_at_every_split() {
    let parser = AzaJsonParser {
        max_retained: NonZeroUsize::new(32).expect("bound"),
        cut_suffix: "…".into(),
        ..AzaJsonParser::default()
    }
    .select(vec![vec![AzaJsonPathSegment::Key("a".into())]])
    .expect("selector")
    .fragments()
    .expect("fragments");
    // Literal-looking tails cannot undo the string type established by an earlier delivery.
    for text in [
        format!("{}true", "hello ".repeat(12)),
        format!("{}true", "hé😀 ".repeat(12)),
    ] {
        for cut in [false, true] {
            let source = format!("{{\"a\":{text}{}", if cut { "" } else { "}" });
            let source: Vec<u16> = source.encode_utf16().collect();
            for split in 0..=source.len() {
                let mut stream = parser.stream_parser();
                let mut items = Vec::new();
                for chunk in [&source[..split], &source[split..]] {
                    let fed = stream.feed(AzaJsonChunk::Utf16(chunk));
                    items.extend(
                        fed.map(|item| item.map(|piece| piece.map(|value| value.into_owned()))),
                    );
                }
                items.extend(stream.end());
                let fragments: Vec<_> = items
                    .into_iter()
                    .map(|item| item.expect("fragment").value)
                    .collect();
                let delivered: Vec<u16> = fragments
                    .iter()
                    .filter_map(|item| match item {
                        AzaJsonFragment::Data { text, .. } => Some(text.code_units()),
                        _ => None,
                    })
                    .flatten()
                    .collect();
                let expected = format!("{text}{}", if cut { "…" } else { "" });
                assert_eq!(
                    String::from_utf16_lossy(&delivered),
                    expected,
                    "split {split}"
                );
                assert!(
                    matches!(fragments.last(), Some(AzaJsonFragment::End { complete, .. }) if *complete != cut)
                );
            }
        }
    }
}

#[test]
fn fragment_layout_loss_keeps_later_records() {
    let parser = AzaJsonParser {
        max_retained: NonZeroUsize::new(8).expect("bound"),
        ..AzaJsonParser::default()
    }
    .select(vec![vec![
        AzaJsonPathSegment::AnyDepth,
        AzaJsonPathSegment::Key("a".into()),
    ]])
    .expect("selector")
    .fragments()
    .expect("fragments");
    let mut stream = parser.stream_parser();
    let mut text = String::new();
    for chunk in [
        "{\"a\":tru    ".to_string(),
        " ".repeat(40),
        "e,\"ok\":1}\n{\"a\":2}\n".to_string(),
    ] {
        for item in stream.feed(chunk) {
            if let AzaJsonFragment::Data { text: piece, .. } = item.expect("fragment").value {
                text.push_str(&piece.text().expect("ASCII"));
            }
        }
    }
    for item in stream.end() {
        item.expect("fragment");
    }
    assert_eq!(text, "2");
}

#[test]
fn bounded_numeric_fragments_preserve_later_records_at_every_split() {
    for (token, expected) in [
        (format!("1.{}", "0".repeat(40)), vec!["1", "2"]),
        ("123456789012345678901234567890".into(), vec!["2"]),
        (format!("1.{}suffix", "0".repeat(40)), vec!["2"]),
    ] {
        let source = format!("{{\"a\":{token}}}\n{{\"a\":2}}\n");
        let splits = (0..=source.len()).flat_map(|split| [(split, false), (split, true)]);
        for (split, reports) in splits {
            let parser = AzaJsonParser {
                max_retained: NonZeroUsize::new(8).expect("bound"),
                diagnostics: if reports {
                    AzaJsonDiagnosticsMode::On
                } else {
                    AzaJsonDiagnosticsMode::Off
                },
                ..AzaJsonParser::default()
            }
            .select(vec![vec![AzaJsonPathSegment::Key("a".into())]])
            .expect("selector")
            .fragments()
            .expect("decoded delivery");
            let mut stream = parser.stream_parser();
            let mut items = Vec::new();
            for chunk in [&source[..split], &source[split..]] {
                items.extend(
                    stream
                        .feed(chunk)
                        .map(|item| item.map(|piece| piece.map(|value| value.into_owned()))),
                );
            }
            items.extend(stream.end());
            let fragments: Vec<_> = items
                .into_iter()
                .map(|item| {
                    let item = item.expect("continued fragments");
                    assert_eq!(item.diagnostics.is_some(), reports);
                    if let Some(report) = item.diagnostics {
                        assert!(
                            report.repairs.is_empty(),
                            "old root repairs reached a clean fragment: {report:?}"
                        );
                        assert!(report.entries_complete);
                    }
                    item.value
                })
                .collect();
            let data: Vec<_> = fragments
                .iter()
                .filter_map(|fragment| match fragment {
                    AzaJsonFragment::Data { text, .. } => {
                        Some(text.text().expect("numeric spelling").into_owned())
                    }
                    _ => None,
                })
                .collect();
            assert_eq!(data, expected, "split {split}, token {token}");
            assert_eq!(
                fragments.len(),
                expected.len() * 3,
                "one complete occurrence per value"
            );
        }
    }
}

#[test]
fn bounded_radix_values_preserve_later_records_at_every_split() {
    for (token, expected) in [
        (format!("0x{}1", "0".repeat(40)), "1".to_owned()),
        (format!("0b{}1", "0".repeat(40)), "1".to_owned()),
        (format!("0o{}1", "0".repeat(40)), "1".to_owned()),
        (
            format!("0b1{}", "0".repeat(100)),
            "1.2676506002282294e+30".to_owned(),
        ),
    ] {
        let source = format!("{{\"a\":{token},\"ok\":true}}\n{{\"next\":1}}\n");
        for split in 0..=source.len() {
            let parser = AzaJsonParser {
                max_retained: NonZeroUsize::new(8).expect("bound"),
                ..AzaJsonParser::default()
            };
            let mut stream = partial_json_repair::AzaJsonStreamParser::new(parser);
            let mut values: Vec<_> = stream
                .feed(&source[..split])
                .map(|item| canonical_of(&item.expect("radix value").value))
                .collect();
            values.extend(
                stream
                    .feed(&source[split..])
                    .map(|item| canonical_of(&item.expect("later value").value)),
            );
            values.extend(
                stream
                    .end()
                    .map(|item| canonical_of(&item.expect("EOF").value)),
            );
            assert_eq!(
                values,
                [
                    format!("{{\"a\":{expected},\"ok\":true}}"),
                    "{\"next\":1}".into()
                ],
                "{token}, split {split}"
            );
        }
    }
}

#[test]
fn bounded_root_scalars_preserve_later_records_at_every_split() {
    for (token, first) in [
        (format!("1.{}", "0".repeat(40)), Some("1")),
        (format!("0x{}1", "0".repeat(40)), Some("1")),
        (format!("\"{}\"", "a".repeat(40)), None),
        ("1".repeat(40), None),
        (format!("1.{} people", "0".repeat(40)), None),
    ] {
        let source = format!("{token}\n{{\"next\":1}}\n");
        for split in 0..=source.len() {
            let parser = AzaJsonParser {
                max_retained: NonZeroUsize::new(8).expect("bound"),
                ..AzaJsonParser::default()
            };
            let mut stream = partial_json_repair::AzaJsonStreamParser::new(parser);
            let mut values: Vec<_> = stream
                .feed(&source[..split])
                .map(|item| canonical_of(&item.expect("root recovery").value))
                .collect();
            values.extend(
                stream
                    .feed(&source[split..])
                    .map(|item| canonical_of(&item.expect("later root").value)),
            );
            values.extend(
                stream
                    .end()
                    .map(|item| canonical_of(&item.expect("EOF").value)),
            );
            let expected: Vec<_> = first.into_iter().chain(["{\"next\":1}"]).collect();
            assert_eq!(values, expected, "{token}, split {split}");
        }
    }
}

#[test]
fn bounded_literal_roots_preserve_candidacy_at_every_split() {
    for (token, expected) in [
        ("true", "true"),
        ("NaN", "#nan"),
        ("Infinity", "#inf"),
        ("-Infinity", "#-inf"),
        ("undefined", "#undef"),
    ] {
        let source = format!("{token}\n{{}}\n");
        for split in 0..=source.len() {
            let parser = AzaJsonParser {
                max_retained: NonZeroUsize::new(2).expect("bound"),
                ..AzaJsonParser::default()
            };
            let mut stream = partial_json_repair::AzaJsonStreamParser::new(parser);
            let mut values: Vec<_> = stream
                .feed(&source[..split])
                .map(|item| canonical_of(&item.expect("literal root").value))
                .collect();
            values.extend(
                stream
                    .feed(&source[split..])
                    .map(|item| canonical_of(&item.expect("later root").value)),
            );
            values.extend(
                stream
                    .end()
                    .map(|item| canonical_of(&item.expect("EOF").value)),
            );
            assert_eq!(values, [expected, "{}"], "{token}, split {split}");
        }
    }
}

#[test]
fn bounded_root_output_expansion_preserves_later_records() {
    let source = format!("0x{}\n{{\"next\":true}}\n", "f".repeat(15));
    for split in 0..=source.len() {
        let parser = AzaJsonParser {
            max_retained: NonZeroUsize::new(17).expect("bound"),
            exact_numbers: true,
            ..AzaJsonParser::default()
        };
        let mut stream = partial_json_repair::AzaJsonStreamParser::new(parser);
        let mut values: Vec<_> = stream
            .feed(&source[..split])
            .map(|item| canonical_of(&item.expect("expanded root").value))
            .collect();
        values.extend(
            stream
                .feed(&source[split..])
                .map(|item| canonical_of(&item.expect("later root").value)),
        );
        values.extend(
            stream
                .end()
                .map(|item| canonical_of(&item.expect("EOF").value)),
        );
        assert_eq!(values, ["{\"next\":true}"], "split {split}");
    }
}

#[test]
fn bounded_radix_exact_output_preserves_partial_nibbles() {
    for bits in [77, 78, 79, 80] {
        let magnitude = (1u128 << bits) + 1;
        for token in [
            format!("0b{}{:b}", "0".repeat(40), magnitude),
            format!("0o{}{:o}", "0".repeat(40), magnitude),
            format!("0x{}{:x}", "0".repeat(40), magnitude),
        ] {
            let source = format!("{{\"a\":{token}}}\n");
            for split in 0..=source.len() {
                let parser = AzaJsonParser {
                    max_retained: NonZeroUsize::new(32).expect("bound"),
                    exact_numbers: true,
                    ..AzaJsonParser::default()
                };
                let mut stream = partial_json_repair::AzaJsonStreamParser::new(parser);
                let mut values: Vec<_> = stream
                    .feed(&source[..split])
                    .map(|item| canonical_of(&item.expect("exact radix").value))
                    .collect();
                values.extend(
                    stream
                        .feed(&source[split..])
                        .map(|item| canonical_of(&item.expect("exact radix").value)),
                );
                values.extend(
                    stream
                        .end()
                        .map(|item| canonical_of(&item.expect("EOF").value)),
                );
                assert_eq!(
                    values,
                    [format!("{{\"a\":#exact:{magnitude}}}")],
                    "{token}, split {split}"
                );
            }
        }
    }
}

#[test]
fn source_radix_tokens_keep_spelling_and_kind_at_every_split() {
    for (token, kind) in [
        (String::from("0x100"), AzaJsonScalarKind::Number),
        (
            format!("-0X{}1_0", "0".repeat(40)),
            AzaJsonScalarKind::Number,
        ),
        (
            format!("0x{}1tail", "0".repeat(40)),
            AzaJsonScalarKind::String,
        ),
    ] {
        let source = format!("{{\"a\":{token}}}");
        for split in 0..=source.len() {
            let parser = AzaJsonParser::default()
                .select(vec![vec![AzaJsonPathSegment::Key("a".into())]])
                .expect("selector")
                .source_fragments()
                .expect("source fragments");
            let mut stream = parser.stream_parser();
            let mut fragments = Vec::new();
            for chunk in [&source[..split], &source[split..]] {
                let fed = stream.feed(chunk);
                fragments.extend(fed.map(|item| item.expect("source piece").value.into_owned()));
            }
            fragments.extend(stream.end().map(|item| item.expect("EOF").value));
            let text: String = fragments
                .iter()
                .filter_map(|fragment| match fragment {
                    partial_json_repair::AzaJsonSourceFragment::Data { text, .. } => {
                        Some(text.text().expect("ASCII source"))
                    }
                    _ => None,
                })
                .collect();
            assert_eq!(text, token, "split {split}");
            assert!(
                matches!(
                    fragments.last(),
                    Some(partial_json_repair::AzaJsonSourceFragment::End {
                        complete: true,
                        scalar: Some(actual),
                        ..
                    }) if *actual == kind
                ),
                "split {split}: {kind:?}"
            );
        }
    }
}

#[test]
fn selected_root_source_survives_candidacy_waits() {
    for token in ["true", "123", "\"hello\"", "-Infinity"] {
        for split in 0..=token.len() {
            let parser = AzaJsonParser::default()
                .select(vec![vec![]])
                .expect("root")
                .source_fragments()
                .expect("source mode");
            let mut stream = parser.stream_parser();
            assert_eq!(stream.feed(&token[..split]).count(), 0);
            assert_eq!(stream.feed(&token[split..]).count(), 0);
            let mut text = String::new();
            let mut ended = false;
            for item in stream.end() {
                match item.expect("source recovery").value {
                    partial_json_repair::AzaJsonSourceFragment::Data { text: piece, .. } => {
                        text.push_str(&piece.text().expect("ASCII"))
                    }
                    partial_json_repair::AzaJsonSourceFragment::End { complete, .. } => {
                        ended = complete
                    }
                    partial_json_repair::AzaJsonSourceFragment::Start { .. } => {}
                }
            }
            assert_eq!(text, token, "split {split}");
            assert!(ended);
        }
    }
}

#[test]
fn source_pieces_preserve_pairs_at_delivery_edges() {
    let token = format!("\"{}💩{}\"", "a".repeat(4094), "b".repeat(4096));
    let input = format!("{{\"x\":{token}}}");
    let units: Vec<_> = input.encode_utf16().collect();
    for input in [AzaJsonChunk::Text(&input), AzaJsonChunk::Utf16(&units)] {
        let parser = AzaJsonParser::default()
            .select(vec![vec![AzaJsonPathSegment::Key("x".into())]])
            .expect("selector")
            .source_fragments()
            .expect("source mode");
        let mut stream = parser.stream_parser();
        let mut recovered = Vec::new();
        let fed = stream.feed(input);
        let mut items: Vec<_> = fed
            .map(|item| item.map(|piece| piece.map(|value| value.into_owned())))
            .collect();
        items.extend(stream.end());
        for item in items {
            if let partial_json_repair::AzaJsonSourceFragment::Data { text, .. } =
                item.expect("source").value
            {
                let piece: Vec<_> = text.code_units().collect();
                assert!(piece.len() <= 4096);
                assert!(
                    !piece
                        .last()
                        .is_some_and(|unit| (0xd800..0xdc00).contains(unit))
                );
                assert!(
                    !piece
                        .first()
                        .is_some_and(|unit| (0xdc00..0xe000).contains(unit))
                );
                recovered.extend(piece);
            }
        }
        assert_eq!(recovered, token.encode_utf16().collect::<Vec<_>>());
    }
}

#[test]
fn source_root_literal_releases_before_a_later_container() {
    let parser = AzaJsonParser::default()
        .select(vec![vec![]])
        .expect("root")
        .source_fragments()
        .expect("source mode");
    let mut stream = parser.stream_parser();
    let mut items = Vec::new();
    for chunk in ["-", "Infinity\n{}\n"] {
        items.extend(
            stream
                .feed(chunk)
                .map(|item| item.map(|piece| piece.map(|value| value.into_owned()))),
        );
    }
    items.extend(stream.end());
    let mut text = String::new();
    let mut refused = false;
    for item in items {
        match item {
            Ok(success) => {
                if let partial_json_repair::AzaJsonSourceFragment::Data { text: piece, .. } =
                    success.value
                {
                    text.push_str(&piece.text().expect("ASCII"));
                }
            }
            Err(failed) => {
                assert!(matches!(
                    failed.failure,
                    AzaJsonParseFailure::NonScalarSelection { .. }
                ));
                refused = true;
            }
        }
    }
    assert_eq!(text, "-Infinity");
    assert!(refused);
}

#[test]
fn bounded_literal_layout_preserves_later_records_at_every_split() {
    for (spelling, expected) in [
        ("true", "true"),
        ("false", "false"),
        ("null", "null"),
        ("TRUE", "true"),
        ("None", "null"),
        ("undefined", "#undef"),
        ("NaN", "#nan"),
        ("Infinity", "#inf"),
    ] {
        let source = format!(
            "{{\"a\":{spelling}{},\"ok\":1}}\n{{\"next\":2}}\n",
            " ".repeat(40)
        );
        for split in 0..=source.len() {
            let parser = AzaJsonParser {
                max_retained: NonZeroUsize::new(8).expect("bound"),
                ..AzaJsonParser::default()
            };
            let mut stream = partial_json_repair::AzaJsonStreamParser::new(parser);
            let mut values: Vec<_> = stream
                .feed(&source[..split])
                .map(|item| canonical_of(&item.expect("continued literal").value))
                .collect();
            values.extend(
                stream
                    .feed(&source[split..])
                    .map(|item| canonical_of(&item.expect("continued record").value)),
            );
            values.extend(
                stream
                    .end()
                    .map(|item| canonical_of(&item.expect("EOF").value)),
            );
            assert_eq!(
                values,
                [
                    format!("{{\"a\":{expected},\"ok\":1}}"),
                    "{\"next\":2}".into()
                ],
                "{spelling}, split {split}"
            );
        }
    }
}

#[test]
fn bounded_literal_layout_never_joins_words_across_lost_spaces() {
    let source = format!("{{\"a\":tru{}e,\"ok\":1}}\n{{\"a\":2}}\n", " ".repeat(40));
    for split in 0..=source.len() {
        let parser = AzaJsonParser {
            max_retained: NonZeroUsize::new(8).expect("bound"),
            ..AzaJsonParser::default()
        };
        let mut stream = partial_json_repair::AzaJsonStreamParser::new(parser);
        let mut values: Vec<_> = stream
            .feed(&source[..split])
            .map(|item| canonical_of(&item.expect("continued prose").value))
            .collect();
        values.extend(
            stream
                .feed(&source[split..])
                .map(|item| canonical_of(&item.expect("continued record").value)),
        );
        values.extend(
            stream
                .end()
                .map(|item| canonical_of(&item.expect("EOF").value)),
        );
        assert_eq!(values, ["{\"ok\":1}", "{\"a\":2}"], "split {split}");
    }
}

#[test]
fn bounded_literal_abbreviation_emits_its_value_not_its_text_at_eof() {
    let parser = AzaJsonParser {
        max_retained: NonZeroUsize::new(2).expect("bound"),
        ..AzaJsonParser::default()
    }
    .select(vec![vec![AzaJsonPathSegment::Key("a".into())]])
    .expect("selector")
    .fragments()
    .expect("decoded fragments");
    let mut stream = parser.stream_parser();
    for chunk in ["{\"a\":", "t", "ru"] {
        assert!(stream.feed(chunk).collect::<Vec<_>>().is_empty());
    }
    // Ended, `tru` reads as the value it abbreviates (`scalars/literal.rs`): no later input can
    // revise it, so the fragment is that value, never the word as a string, and the end says cut.
    let end: Vec<_> = stream
        .end()
        .map(|item| item.expect("fragment").value)
        .collect();
    let text: String = end
        .iter()
        .filter_map(|fragment| match fragment {
            partial_json_repair::AzaJsonFragment::Data { text, .. } => {
                Some(text.as_str().expect("ASCII spelling"))
            }
            _ => None,
        })
        .collect();
    assert_eq!(text, "true", "{end:?}");
    assert!(
        matches!(
            end.last(),
            Some(partial_json_repair::AzaJsonFragment::End {
                complete: false,
                scalar: Some(partial_json_repair::AzaJsonScalarKind::Literal),
                ..
            })
        ),
        "{end:?}"
    );
}

#[test]
fn source_literal_abbreviation_closes_as_a_cut_literal_at_every_split() {
    let source = "{\"a\":tru";
    for split in 0..=source.len() {
        let parser = AzaJsonParser::default()
            .select(vec![vec![AzaJsonPathSegment::Key("a".into())]])
            .expect("selector")
            .source_fragments()
            .expect("source fragments");
        let mut stream = parser.stream_parser();
        let mut fragments = Vec::new();
        for chunk in [&source[..split], &source[split..]] {
            let fed = stream.feed(chunk);
            fragments.extend(fed.map(|item| item.expect("source piece").value.into_owned()));
        }
        fragments.extend(stream.end().map(|item| item.expect("missing end").value));
        assert!(
            matches!(
                fragments.last(),
                Some(partial_json_repair::AzaJsonSourceFragment::End {
                    complete: false,
                    scalar: Some(partial_json_repair::AzaJsonScalarKind::Literal),
                    ..
                })
            ),
            "split {split}: {fragments:?}"
        );
        let text: String = fragments
            .iter()
            .filter_map(|fragment| match fragment {
                partial_json_repair::AzaJsonSourceFragment::Data { text, .. } => {
                    Some(text.text().expect("ASCII spelling"))
                }
                _ => None,
            })
            .collect();
        assert_eq!(text, "tru");
    }
}

#[test]
fn fragments_preserve_escapes_after_a_lone_surrogate() {
    let parser = AzaJsonParser::default()
        .select(vec![vec![AzaJsonPathSegment::Key("msg".into())]])
        .expect("selector")
        .fragments()
        .expect("fragment mode is compatible");
    let input = r#"{"msg":"\ud800\n\u0061\ud801\u0062\ud83d\ude00"}"#;
    for split in 0..=input.len() {
        let mut stream = parser.stream_parser();
        let mut units = Vec::new();
        for chunk in [&input[..split], "", &input[split..]] {
            for item in stream.feed(chunk) {
                if let AzaJsonFragment::Data { text, .. } = item.expect("fragment").value {
                    units.extend(text.code_units());
                }
            }
        }
        for item in stream.end() {
            if let AzaJsonFragment::Data { text, .. } = item.expect("tail").value {
                units.extend(text.code_units());
            }
        }
        assert_eq!(
            units,
            [0xd800, 10, 0x61, 0xd801, 0x62, 0xd83d, 0xde00],
            "split {split}"
        );
    }
}

#[test]
fn fragment_reports_deliver_entries_once_and_keep_root_totals() {
    let parser = AzaJsonParser {
        diagnostics: AzaJsonDiagnosticsMode::On,
        ..AzaJsonParser::default()
    }
    .select(vec![vec![AzaJsonPathSegment::Key("msg".into())]])
    .expect("valid selector")
    .fragments()
    .expect("fragment mode is compatible");
    let mut stream = parser.stream_parser();
    let items: Vec<_> = stream.feed(r#"{"msg":'hello'}"#).collect();

    assert!(items.len() >= 3, "start, data, and end must be delivered");
    for (index, item) in items.into_iter().enumerate() {
        let report = item
            .expect("the selected scalar is recoverable")
            .diagnostics
            .expect("diagnostics were requested");
        assert_eq!(report.counts.repairs, 1);
        if index == 0 {
            assert_eq!(report.repairs.len(), 1);
            assert_eq!(
                report.repairs[0].kind,
                AzaJsonRepairKind::Switchable(AzaJsonSwitchableRepair::SingleQuote)
            );
            assert!(report.entries_complete);
        } else {
            assert!(report.repairs.is_empty());
            assert!(!report.entries_complete);
        }
    }
}

#[test]
fn fragment_mode_refuses_a_selected_container() {
    let parser = AzaJsonParser::default()
        .select(vec![vec![AzaJsonPathSegment::Key("a".into())]])
        .expect("valid selector")
        .fragments()
        .expect("fragment mode is compatible");
    let mut stream = parser.stream_parser();
    let items: Vec<_> = stream.feed(r#"{"a":[1]}"#).collect();
    assert!(items.iter().any(|item| matches!(
        item,
        Err(failed) if matches!(failed.failure, AzaJsonParseFailure::NonScalarSelection { .. })
    )));
}

#[test]
// A surrogate pair straddling the retained room (31 + 2 > 32 units) must bank the word before it,
// on every route that stores WTF-8: native UTF-16 chunks and bytes a byte-order mark declares.
fn word_banks_before_a_pair_that_straddles_the_room() {
    let parser = AzaJsonParser {
        max_retained: NonZeroUsize::new(32).expect("bound"),
        cut_suffix: "…".into(),
        ..AzaJsonParser::default()
    }
    .select(vec![vec![AzaJsonPathSegment::Key("a".into())]])
    .expect("selector")
    .fragments()
    .expect("fragments");
    let source = format!("{{\"a\":{}true", "hé😀 ".repeat(12));
    let units: Vec<u16> = source.encode_utf16().collect();
    let mut declared = vec![0xff, 0xfe];
    for unit in &units {
        declared.extend_from_slice(&unit.to_le_bytes());
    }
    for split in 0..=units.len() {
        let mut stream = parser.stream_parser();
        let mut items = Vec::new();
        for chunk in [&declared[..2 + 2 * split], &declared[2 + 2 * split..]] {
            let fed = stream.feed(AzaJsonChunk::Bytes(chunk));
            items.extend(fed.map(|item| item.map(|piece| piece.map(|value| value.into_owned()))));
        }
        items.extend(stream.end());
        assert!(
            items.iter().all(Result::is_ok),
            "declared UTF-16, split {split}"
        );
    }
}

/// Containers nothing can match beneath are read strictly and discarded instead of walked token
/// by token. The skip must not move any answer: an index path still counts every skipped element,
/// and a key path still finds its member after skipped siblings. A report request turns the skip
/// off, so the two runs must agree.
#[test]
fn skipped_dead_containers_keep_every_answer() {
    let cases: [(&str, Vec<AzaJsonPathSegment<'static>>); 3] = [
        (
            r#"[{"a":[1,2]},{"b":{"c":3}},{"meta":{"n":5},"x":[7]}]"#,
            vec![
                AzaJsonPathSegment::Index(2),
                AzaJsonPathSegment::Key("meta".into()),
                AzaJsonPathSegment::Key("n".into()),
            ],
        ),
        (
            r#"{"skip":{"deep":[{"q":1}]},"keep":{"v":[1,{"w":2}]}}"#,
            vec![
                AzaJsonPathSegment::Key("keep".into()),
                AzaJsonPathSegment::Key("v".into()),
                AzaJsonPathSegment::Index(1),
            ],
        ),
        (
            r#"[[1,[2]],[3],[4,[5,6]]]"#,
            vec![
                AzaJsonPathSegment::Index(2),
                AzaJsonPathSegment::Index(1),
                AzaJsonPathSegment::Index(0),
            ],
        ),
    ];
    for (source, path) in cases {
        let answer = |reporting: bool| {
            let parser = AzaJsonParser {
                diagnostics: if reporting {
                    partial_json_repair::AzaJsonDiagnosticsMode::On
                } else {
                    partial_json_repair::AzaJsonDiagnosticsMode::default()
                },
                ..AzaJsonParser::default()
            }
            .select(vec![path.clone()])
            .expect("selector");
            let read = parser.parse(source).expect("clean input");
            read.value
                .iter()
                .map(|matched| canonical_of(&matched.value))
                .collect::<Vec<_>>()
        };
        let (fast, walked) = (answer(false), answer(true));
        assert_eq!(fast, walked, "{source}");
        assert_eq!(fast.len(), 1, "{source} has one answer");
    }
}

#[test]
fn stop_after_matches_returns_first_matches_and_marks_the_unread_rest() {
    let select = |stop: bool| {
        let parser = AzaJsonParser::default()
            .select(vec![
                vec![AzaJsonPathSegment::Key("a".into())],
                vec![AzaJsonPathSegment::Key("b".into()), AzaJsonPathSegment::Any],
            ])
            .expect("selector");
        if stop {
            parser.stop_after_matches()
        } else {
            parser
        }
    };
    // Damage after the matches is never read, so it neither refuses nor changes the answer.
    let source = r#"{"a":{"x":[1,2]},"b":[3,{"y":4}],"c":tru"#;
    let stopped = select(true).parse(source).expect("matches found");
    let full = select(false).parse(source).expect("recoverable");
    let values = |r: &AzaJsonSuccess<'_, Vec<_>>| {
        r.value
            .iter()
            .map(|m: &partial_json_repair::AzaJsonMatch<'_, _>| canonical_of(&m.value))
            .collect::<Vec<_>>()
    };
    assert_eq!(
        values(&stopped),
        [r#"{"x":[1,2]}"#, "3"],
        "the wildcard answers with its first match"
    );
    let completion = stopped.completion.expect("value completion");
    let unread = completion.unchecked_from.expect("stopped early");
    assert!(
        source[unread..].starts_with(','),
        "stops right after `3`: {}",
        &source[unread..]
    );
    assert!(completion.is_complete(), "nothing read was cut");
    assert_eq!(
        full.completion.expect("full completion").unchecked_from,
        None
    );

    // An open ancestor match blocks the stop: `a` finishes before the reader stops.
    let nested = r#"{"a":{"b":[5]},"z":1}"#;
    let parser = AzaJsonParser::default()
        .select(vec![vec![AzaJsonPathSegment::Key("a".into())]])
        .expect("selector")
        .stop_after_matches();
    let result = parser.parse(nested).expect("match");
    assert_eq!(canonical_of(&result.value[0].value), r#"{"b":[5]}"#);
    let unread = result
        .completion
        .expect("completion")
        .unchecked_from
        .expect("stopped");
    assert_eq!(&nested[unread..], r#","z":1}"#);
}

#[test]
fn stop_after_matches_stops_after_a_leading_scalar_member() {
    // The caller job: one field near the start of a large record, read without the rest.
    let source = format!(
        r#"{{"type":"user","message":{{"content":"{}"}}}}"#,
        "x".repeat(4096)
    );
    let parser = AzaJsonParser::default()
        .select(vec![vec![AzaJsonPathSegment::Key("type".into())]])
        .expect("selector")
        .stop_after_matches();
    let result = parser.parse(source.as_str()).expect("match");
    assert_eq!(canonical_of(&result.value[0].value), r#""user""#);
    let unread = result.completion.expect("completion").unchecked_from;
    assert_eq!(unread, Some(r#"{"type":"user""#.len()));
}

/// A stopped read over bytes skips validating the input up front and validates its first slice
/// alone; it must still return what an unstopped read over text returns, wherever the match sits:
/// inside that slice, past it, or behind a non-UTF-8 byte that keeps the read on bytes.
#[test]
fn stopped_byte_reads_match_unstopped_text_reads() {
    let records: Vec<String> = (0..400)
        .map(|i| {
            format!(
                r#"{{"id":{i},"name":"récord {i}","meta":{{"n":{}}}}}"#,
                i * 7
            )
        })
        .collect();
    let text = format!("[{}]", records.join(","));
    assert!(
        text.len() > 3 * 4096,
        "the matches must sit past the first slice"
    );
    for index in [0usize, 3, 150, 399] {
        let path = vec![
            AzaJsonPathSegment::Index(index),
            AzaJsonPathSegment::Key("meta".into()),
            AzaJsonPathSegment::Key("n".into()),
        ];
        let read = |stop: bool, input: partial_json_repair::AzaJsonInput<'_>| {
            let parser = AzaJsonParser::default()
                .select(vec![path.clone()])
                .expect("selector");
            let parser = if stop {
                parser.stop_after_matches()
            } else {
                parser
            };
            let value = parser.parse(input).expect("recovered").value;
            value
                .iter()
                .map(|m| canonical_of(&m.value))
                .collect::<Vec<_>>()
        };
        let want = read(false, text.as_str().into());
        assert_eq!(want, vec![(index * 7).to_string()], "index {index}");
        assert_eq!(
            read(true, text.as_bytes().into()),
            want,
            "stopped bytes, index {index}"
        );
        // A stray byte past the first slice keeps the rest on the byte route.
        let mut damaged = text.clone().into_bytes();
        let at = damaged.len() - 3;
        damaged.insert(at, 0xff);
        assert_eq!(
            read(true, damaged.as_slice().into()),
            read(false, damaged.as_slice().into()),
            "invalid byte, index {index}"
        );
    }
}

/// An unselected container is still read for policy: a repeated key it holds refuses the
/// document under a refusing duplicate policy, as it does when nothing is selected.
#[test]
fn unselected_containers_keep_duplicate_refusal() {
    let base = AzaJsonParser {
        duplicate_keys: partial_json_repair::AzaJsonDuplicateKeys::Resolve,
        recover: AzaJsonParser::default()
            .recover
            .without(partial_json_repair::AzaJsonSwitchableRepair::DuplicateKey),
        ..AzaJsonParser::default()
    };
    let src = r#"{"a":1,"b":{"x":1,"x":2}}"#;
    let whole = base.clone().parse(src).is_ok();
    let sel = base
        .select(vec![vec![AzaJsonPathSegment::Key("a".into())]])
        .expect("s")
        .parse(src)
        .is_ok();
    assert_eq!((whole, sel), (false, false));
}

/// Members a selection cannot name are checked by the strict reader without being placed, and it
/// hands back before the first key a selector may name. The match must still equal reading the
/// whole value and then the path (the default's contract), on clean members, escaped and repeated
/// keys, nested dead containers, damage before and after the match, and every split point.
#[test]
fn unplaced_members_leave_the_match_as_parse_then_read_gives_it() {
    let inputs = [
        r#"{"a":"x","b":2,"c":[1,{"d":3}],"type":"hit","e":null}"#,
        r#"{"type":"first","a":1}"#,
        r#"{"a":1,"b":{"type":"nested"},"type":"top"}"#,
        r#"{"a":1,"ty\u0070e":"escaped","z":0}"#,
        r#"{"a":1,"a":2,"type":"after repeat"}"#,
        r#"{"a":1 "b":2,"type":"after damage"}"#,
        r#"{"a":[1,2,,3],"type":"after damaged array"}"#,
        r#"{"a":1,"type":"before damage","b":2 "c":3}"#,
        r#"  { "a" : 1 , "type" : "spaced" }  "#,
        r#"{"a":"x","b":"y""#,
        r#"{"a":"x","type":"cut"#,
    ];
    let path = vec![AzaJsonPathSegment::Key("type".into())];
    let selected = AzaJsonParser::default()
        .select(vec![path.clone()])
        .expect("selector");
    let stopped = selected.clone().stop_after_matches();
    for input in inputs {
        let whole = AzaJsonParser::default().parse(input);
        let expected = whole
            .as_ref()
            .ok()
            .and_then(|read| match read.value.root() {
                partial_json_repair::AzaJson::Object(object) => {
                    object.get("type").map(|value| canonical_of(&value))
                }
                _ => None,
            });
        for parser in [&selected, &stopped] {
            let got = parser
                .parse(input)
                .ok()
                .and_then(|read| read.value.first().map(|m| canonical_of(&m.value)));
            if expected.is_some() {
                assert_eq!(got, expected, "{input}");
            }
        }
    }
}

/// The same for unbuilt arrays: elements before the selected index are checked without being
/// placed, and the element count the index is read from must stay exact across clean, nested,
/// damaged and cut elements.
#[test]
fn unplaced_elements_leave_the_match_as_parse_then_read_gives_it() {
    let inputs = [
        r#"[1,"two",[3,[4]],{"five":5},null,"hit",7]"#,
        r#"["hit"]"#,
        r#"[ 1 , 2 , 3 , 4 , 5 , "hit" ]"#,
        r#"[1,2,,4,5,"hit"]"#,
        r#"[1,{"a":1 "b":2},3,4,5,"hit"]"#,
        r#"[1,2,3,4,5,"hit",{"broken" 1}]"#,
        r#"[1,2,3"#,
        r#"[1,2,3,4,5,"cut"#,
    ];
    for index in [0, 5] {
        let path = vec![AzaJsonPathSegment::Index(index)];
        let selected = AzaJsonParser::default()
            .select(vec![path.clone()])
            .expect("selector");
        let stopped = selected.clone().stop_after_matches();
        for input in inputs {
            let whole = AzaJsonParser::default().parse(input);
            let expected = whole
                .as_ref()
                .ok()
                .and_then(|read| match read.value.root() {
                    partial_json_repair::AzaJson::Array(items) => {
                        items.get(index).map(|value| canonical_of(&value))
                    }
                    _ => None,
                });
            for parser in [&selected, &stopped] {
                let got = parser
                    .parse(input)
                    .ok()
                    .and_then(|read| read.value.first().map(|m| canonical_of(&m.value)));
                if expected.is_some() {
                    assert_eq!(got, expected, "{input} at {index}");
                }
            }
        }
    }
}

/// A repeated key whose earlier member held the first match of an enclosing member: replacing it
/// left the enclosing run pointing at drained occurrences, and the next repeated key indexed past
/// the end (a panic in `parse_many`). Both inputs once crashed; each must read to the end.
#[test]
fn a_repeated_key_after_a_nested_replacement_reads_without_crashing() {
    let parser = AzaJsonParser::default()
        .select(vec![
            vec![AzaJsonPathSegment::AnyDepth, AzaJsonPathSegment::Index(0)],
            vec![
                AzaJsonPathSegment::AnyDepth,
                AzaJsonPathSegment::Key("q".into()),
            ],
        ])
        .expect("selector");
    let damaged = r#" {: {"k"[""] k"], "k":t]"#;
    let _ = parser.parse_many(damaged).count();
    let clean = r#"[{"q": [{"q": {"q": 1},"x": [],"q": {"x": true, "x": ""}}, {"k": [true], "k": [true]}]}]"#;
    let paths: Vec<String> = parser
        .parse_many(clean)
        .map(|item| format!("{:?}", item.expect("clean input").value.path.to_vec()))
        .collect();
    // The whole Keep value, then each path: `..` visits every node, the superseded `{"q": 1}`
    // included, and `..q` looks "q" up on each (the inner object's lookup reads its LAST "q", and
    // `{"q": 1}`'s own "q" is `1`); both "k" repeats are arrays `..` visits, so `..[0]` names each.
    // TypeScript answers five: a JavaScript object holds one member per key, a host limit that
    // never binds Rust's Keep default.
    let step = |s: &str| match s.parse::<usize>() {
        Ok(i) => format!("Index({i})"),
        Err(_) => format!("Key(Text({s:?}))"),
    };
    let want: Vec<String> = [
        vec!["0"],
        vec!["0", "q"],
        vec!["0", "q", "0"],
        vec!["0", "q", "0", "q", "q"],
        vec!["0", "q", "0", "q"],
        vec!["0", "q", "1", "k", "0"],
        vec!["0", "q", "1", "k", "0"],
    ]
    .iter()
    .map(|path| {
        let steps: Vec<String> = path.iter().map(|s| step(s)).collect();
        format!("[{}]", steps.join(", "))
    })
    .collect();
    assert_eq!(paths, want);
}

/// A selection of any size answers on every call as a small one does.
#[test]
fn selections_and_skips_of_many_paths_answer_as_small_ones() {
    let paths = |keys: core::ops::Range<usize>| -> Vec<Vec<AzaJsonPathSegment<'static>>> {
        keys.map(|n| {
            vec![
                AzaJsonPathSegment::Key(format!("k{n}").into()),
                AzaJsonPathSegment::Key("a".into()),
            ]
        })
        .collect()
    };
    let members: Vec<_> = (0..100)
        .map(|n| format!(r#""k{n}":{{"a":"v{n}","b":[{n},{{"a":0}}]}}"#))
        .collect();
    let clean = format!("{{{}}}", members.join(","));
    // The same members with their commas lost and the end cut off.
    let damaged = format!("{{{}", members.join(" "));
    let want: Vec<_> = (10..90).map(|n| (format!(r#""v{n}""#), n - 10)).collect();
    let parser = AzaJsonParser::default()
        .select(paths(10..90))
        .expect("paths");
    for text in [&clean, &damaged] {
        let line = |found: partial_json_repair::AzaJsonMatch<
            '_,
            partial_json_repair::AzaJsonDocument<'_>,
        >| { (canonical_of(&found.value), found.selectors[0]) };
        let whole = parser.parse(text.as_str()).expect("matches").value;
        assert_eq!(whole.into_iter().map(line).collect::<Vec<_>>(), want);
        let early = parser.clone().occurrences();
        let early = early.parse_many(text.as_str());
        let early: Vec<_> = early
            .map(|item| line(item.expect("a match").value))
            .collect();
        assert_eq!(early, want);
        let stopped = parser.clone().stop_after_matches();
        let stopped = stopped.parse(text.as_str()).expect("matches");
        assert_eq!(stopped.value.len(), 80);
        let end = stopped
            .completion
            .expect("told")
            .unchecked_from
            .expect("stopped");
        assert!(text[..end].ends_with(r#""a":"v89""#), "{}", &text[..end]);
        let mut stream = parser.stream_parser();
        let mut got = Vec::new();
        for chunk in text.as_bytes().chunks(100) {
            got.extend(
                stream
                    .feed(chunk)
                    .map(|item| line(item.expect("a match").value)),
            );
        }
        got.extend(stream.end().map(|item| line(item.expect("a match").value)));
        assert_eq!(got, want);
        let skipping = AzaJsonParser {
            skip: paths(0..100).into(),
            ..AzaJsonParser::default()
        };
        let left: Vec<_> = (0..100)
            .map(|n| format!(r#""k{n}":{{"b":[{n},{{"a":0}}]}}"#))
            .collect();
        let left = format!("{{{}}}", left.join(","));
        let left = canonical_of(
            &AzaJsonParser::default()
                .parse(left.as_str())
                .expect("clean")
                .value,
        );
        let whole = skipping.parse(text.as_str()).expect("a value").value;
        assert_eq!(canonical_of(&whole), left);
    }
}

/// Stopping early hides no repair the caller refused before the match, nor counts what stands after.
#[test]
fn a_stopped_read_fails_on_what_it_read() {
    let parser = AzaJsonParser {
        recover: partial_json_repair::AzaJsonRecoverSwitches::DEFAULT
            .without(AzaJsonSwitchableRepair::MissingComma),
        ..AzaJsonParser::default()
    }
    .select(vec![vec![AzaJsonPathSegment::Key("b".into())]])
    .expect("selector")
    .stop_after_matches();
    let failed = parser.parse(r#"{"a":1 "b":2,"c":3}"#).expect_err("refused");
    let AzaJsonParseFailure::PolicyRefused {
        recovered: Some(recovered),
        ..
    } = failed.failure
    else {
        panic!("the refused repair decides");
    };
    assert_eq!(canonical_of(&recovered.value[0].value), "2");
    let read = parser.parse(r#"{"a":1,"b":2,"c":3 "d":4}"#).expect("read");
    assert_eq!(canonical_of(&read.value[0].value), "2");
}

/// A slice names what Rust's own slicing names, whole and streamed, clean and damaged.
#[test]
fn a_slice_selects_the_items_a_rust_slice_holds() {
    for len in 0..5_usize {
        let clean = format!(
            r#"{{"a":[{}]}}"#,
            (0..len)
                .map(|n| format!(r#"{{"n":{n}}}"#))
                .collect::<Vec<_>>()
                .join(",")
        );
        for text in [clean.clone(), clean.replace('"', "'"), format!("{clean} ")] {
            for from in 0..6 {
                for to in [None, Some(0), Some(2), Some(3), Some(9)] {
                    let end = to.unwrap_or(len).min(len);
                    let want: Vec<String> = (from.min(end)..end).map(|n| n.to_string()).collect();
                    let parser = AzaJsonParser::default()
                        .select(vec![vec![
                            AzaJsonPathSegment::Key("a".into()),
                            AzaJsonPathSegment::Slice { from, to },
                            AzaJsonPathSegment::Key("n".into()),
                        ]])
                        .expect("selector");
                    let read = parser.parse(text.as_str()).expect("read");
                    let got: Vec<String> =
                        read.value.iter().map(|m| canonical_of(&m.value)).collect();
                    assert_eq!(got, want, "{text} [{from}:{to:?}]");
                }
            }
        }
    }
}

/// A number written anew keeps no place in the source, also where one match is written by itself.
#[test]
fn a_repaired_number_is_json_in_every_match() {
    let parser = AzaJsonParser::default()
        .select(vec![vec![AzaJsonPathSegment::Key("a".into())]])
        .expect("selector")
        .occurrences();
    for (number, want) in [("+.5", "0.5"), ("+1.", "1"), (".1e400", "0.1e400")] {
        let source = format!(r#"{{"a":{number},"nested":[+01,+1.,.1e400]}}"#);
        let read = parser.repair(&*source).expect(&source);
        assert_eq!(read.value[0].value.as_str(), Some(want), "{source}");
    }
}

/// A match written by itself keeps the layout its source gives it, damaged or not: the same text as
/// repairing the value alone.
#[test]
fn a_repaired_match_keeps_its_own_layout() {
    let selector = || vec![vec![AzaJsonPathSegment::Key("a".into())]];
    let whole = AzaJsonParser::default();
    let last = whole.clone().select(selector()).expect("selector");
    let each = last.clone().occurrences();
    for value in [
        r#"{  "x": "s",   "y": [1,  "b", 2.50]  }"#,
        r#"{  "x": "s",   y: [1,  'b', +.5,  "long enough to pass a block" ]  }"#,
        "[ 10,\n  20,\n  True, \"\\u0041\",  3 ]",
        "[ +1,  2,   +3,    4 ]",
        r#"{ "k" : { "k" : [ "k" , 1 ] } , }"#,
    ] {
        let want = whole.repair(value).expect(value).value;
        for (before, after) in [
            ("", ""),
            (r#""b": +1, "#, ""),
            (r#""b":  "bbbb",  "#, ", c: 2,"),
        ] {
            let source = format!("{{{before}\"a\": {value}{after}}}");
            for parser in [&last, &each] {
                let read = parser.repair(&*source).expect(&source);
                assert_eq!(read.value[0].value.as_str(), want.as_str(), "{source}");
            }
        }
    }
}
