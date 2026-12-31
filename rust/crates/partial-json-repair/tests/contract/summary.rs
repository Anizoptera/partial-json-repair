//! Summaries distinguish examined input from stopped input without extra source reads or results.

use core::num::NonZeroUsize;
use partial_json_repair::{
    AzaJsonFragment, AzaJsonParser, AzaJsonPathSegment, AzaJsonSwitchableRepair,
};
use partial_json_repair::{AzaJsonStreamEvent, AzaJsonStreamSummary};

#[test]
fn replaying_an_unfinished_scalar_cannot_turn_a_citation_into_data() {
    let parser = AzaJsonParser::default();
    for input in ["e[1", "e[true", "x[[1", "see [1", "e[1]"] {
        assert!(
            matches!(
                parser.parse(input).unwrap_err().failure,
                partial_json_repair::AzaJsonParseFailure::NoJsonFound
            ),
            "{input}"
        );
    }
    for (input, expected) in [("[1", "[1]"), ("e[1,2", "[1,2]"), ("e[1,2]", "[1,2]")] {
        assert_eq!(
            partial_json_repair::canonical_of(&parser.parse(input).unwrap().value),
            expected
        );
    }
}

#[test]
fn source_fragment_summaries_preserve_spelling_and_count_occurrences_at_every_split() {
    use partial_json_repair::{AzaJsonParseFailure, AzaJsonSourceFragment};
    for (input, spelling, matches) in [
        ("", "", 0),
        ("{}", "", 0),
        (r#"{"a":"x\n","a":"y"}"#, r#""x\n""y""#, 2),
        (r#"{"a":"tail"#, r#""tail"#, 1),
    ] {
        for split in 0..=input.len() {
            let mut stream = AzaJsonParser::default()
                .select(vec![vec![AzaJsonPathSegment::Key("a".into())]])
                .unwrap()
                .source_fragments()
                .unwrap()
                .stream_parser()
                .with_summary();
            let mut events = Vec::new();
            for chunk in [&input[..split], &input[split..]] {
                let fed = stream.feed(chunk);
                events.extend(fed.map(|event| {
                    event.map(|item| item.map(|piece| piece.map(|value| value.into_owned())))
                }));
            }
            events.extend(stream.end());
            let mut actual = String::new();
            let mut summary = None;
            for event in events {
                match event {
                    AzaJsonStreamEvent::Item(Ok(item)) => {
                        if let AzaJsonSourceFragment::Data { text, .. } = item.value {
                            actual.push_str(text.as_str().expect("ASCII source spelling"));
                        }
                    }
                    AzaJsonStreamEvent::Item(Err(failed)) => {
                        assert!(
                            input.is_empty()
                                && matches!(failed.failure, AzaJsonParseFailure::NoJsonFound)
                        );
                    }
                    AzaJsonStreamEvent::Summary(item) => {
                        assert!(summary.is_none(), "one terminal summary");
                        summary = Some(item);
                    }
                }
            }
            assert_eq!(actual, spelling, "source {input}, split {split}");
            let summary = summary.expect("terminal source account");
            assert_eq!(summary.matches, matches, "source {input}, split {split}");
            assert_eq!(
                summary.unmatched,
                if matches == 0 { vec![0] } else { vec![] }
            );
            assert!(summary.complete);
            assert!(
                stream
                    .end()
                    .all(|event| !matches!(event, AzaJsonStreamEvent::Summary(_)))
            );
        }
    }
}

#[test]
fn source_occurrences_deliver_each_duplicate_before_replacement() {
    for input in ["{a:1,a:2,", "{\"a\":1,\"a\":2,"] {
        let mut stream = AzaJsonParser::default()
            .select(vec![vec![AzaJsonPathSegment::Key("a".into())]])
            .unwrap()
            .stream_parser()
            .occurrences();
        let matches: Vec<_> = stream.feed(input).map(Result::unwrap).collect();
        assert_eq!(matches.len(), 2, "{input}");
        assert_eq!(
            partial_json_repair::canonical_of(&matches[0].value.value),
            "1"
        );
        assert_eq!(
            partial_json_repair::canonical_of(&matches[1].value.value),
            "2"
        );
        assert!(stream.feed("b:0}").all(|item| item.is_ok()));
        assert!(stream.end().all(|item| item.is_ok()));
    }
}

#[test]
fn source_occurrences_follow_completion_order_at_every_split() {
    for input in ["{a:{b:1},a:{b:2}}", "{a:{b:1", "{a:{b:1},a:{b:2"] {
        for split in 0..=input.len() {
            let mut stream = AzaJsonParser::default()
                .select(vec![
                    vec![AzaJsonPathSegment::Key("a".into())],
                    vec![
                        AzaJsonPathSegment::Key("a".into()),
                        AzaJsonPathSegment::Key("b".into()),
                    ],
                ])
                .unwrap()
                .stream_parser()
                .occurrences();
            let mut matches: Vec<_> = stream.feed(&input[..split]).map(Result::unwrap).collect();
            matches.extend(stream.feed(&input[split..]).map(Result::unwrap));
            matches.extend(stream.end().map(Result::unwrap));
            let actual: Vec<_> = matches
                .iter()
                .map(|item| partial_json_repair::canonical_of(&item.value.value))
                .collect();
            let expected = if input.contains("b:2") {
                vec!["1", "{\"b\":1}", "2", "{\"b\":2}"]
            } else {
                vec!["1", "{\"b\":1}"]
            };
            assert_eq!(actual, expected, "{input}, split {split}");
        }
    }
}

#[test]
fn delivered_source_occurrences_release_retained_budget() {
    let mut stream = AzaJsonParser {
        max_retained: NonZeroUsize::new(4).unwrap(),
        ..AzaJsonParser::default()
    }
    .select(vec![vec![AzaJsonPathSegment::Key("a".into())]])
    .unwrap()
    .stream_parser()
    .occurrences();
    assert!(stream.feed("{\"a\":0,").all(|item| item.is_ok()));
    for _ in 0..128 {
        let items: Vec<_> = stream.feed("\"a\":1,").collect();
        assert_eq!(items.len(), 1);
        assert!(
            items[0].is_ok(),
            "delivered values must release their charge"
        );
    }
    assert!(stream.feed("\"b\":0}").all(|item| item.is_ok()));
    assert!(stream.end().all(|item| item.is_ok()));
}

#[test]
fn stopped_source_occurrences_keep_unfinished_matches_in_failure() {
    let mut stream = AzaJsonParser {
        max_retained: NonZeroUsize::new(4).unwrap(),
        fail_fast: true,
        ..AzaJsonParser::default()
    }
    .select(vec![vec![AzaJsonPathSegment::Key("a".into())]])
    .unwrap()
    .stream_parser()
    .occurrences();
    let items: Vec<_> = stream.feed("{\"a\":\"abcdef").collect();
    assert_eq!(items.len(), 1);
    let failed = items[0]
        .as_ref()
        .expect_err("an unfinished stopped match cannot be a successful item");
    let partial_json_repair::AzaJsonParseFailure::LimitReached {
        recovered: Some(recovered),
        ..
    } = &failed.failure
    else {
        panic!("missing typed partial recovery")
    };
    assert_eq!(recovered.value.len(), 1);
    assert!(!recovered.completion.is_complete());
}

#[cfg(feature = "report")]
#[test]
fn capped_report_totals_survive_every_split_and_reset_between_roots() {
    let input = "{a:1,c:2,b:[1 2]} {\"clean\":0}";
    let options = AzaJsonParser {
        diagnostics: partial_json_repair::AzaJsonDiagnosticsMode::On,
        ..AzaJsonParser::default()
    };
    let expected: Vec<_> = options.parse_many(input).map(Result::unwrap).collect();
    assert_eq!(expected.len(), 2);
    assert_eq!(expected[0].diagnostics.as_ref().unwrap().counts.repairs, 4);
    assert_eq!(expected[1].diagnostics.as_ref().unwrap().counts.repairs, 0);
    for cap in [0, 1, 2] {
        for split in 0..=input.len() {
            let mut parser = options.clone();
            parser.max_diagnostics = cap;
            let mut stream = partial_json_repair::AzaJsonStreamParser::new(parser);
            let mut actual: Vec<_> = stream.feed(&input[..split]).collect();
            actual.extend(stream.feed(&input[split..]));
            actual.extend(stream.end());
            assert_eq!(actual.len(), expected.len(), "cap {cap}, split {split}");
            for (actual, expected) in actual.into_iter().zip(&expected) {
                let actual = actual.expect("recovered root");
                assert_eq!(actual.value, expected.value);
                let report = actual.diagnostics.expect("requested report");
                let control = expected.diagnostics.as_ref().unwrap();
                assert_eq!(report.counts, control.counts, "cap {cap}, split {split}");
                assert_eq!(report.repairs_by_kind, control.repairs_by_kind);
                assert_eq!(report.confidence, control.confidence);
                assert!(report.repairs.len() + report.errors.len() <= cap);
            }
        }
    }
}

#[test]
fn releasing_source_preserves_totals_at_any_report_limit() {
    let read = |max_diagnostics| {
        let mut stream = partial_json_repair::AzaJsonStreamParser::new(AzaJsonParser {
            max_retained: core::num::NonZeroUsize::new(8).unwrap(),
            diagnostics: partial_json_repair::AzaJsonDiagnosticsMode::On,
            max_diagnostics,
            ..AzaJsonParser::default()
        });
        assert_eq!(stream.feed("[").count(), 0);
        for _ in 0..1024 {
            assert_eq!(stream.feed("{id:1,},").count(), 0);
        }
        let mut items: Vec<_> = stream.feed("]").collect();
        items.extend(stream.end());
        assert_eq!(items.len(), 1);
        let report = items.pop().unwrap().unwrap().diagnostics.unwrap();
        assert!(report.repairs.len() <= max_diagnostics);
        (report.counts, report.repairs_by_kind)
    };
    let expected = read(usize::MAX);
    for cap in [0, 1, 16, 64] {
        assert_eq!(read(cap), expected);
    }
}

#[test]
fn manual_drains_summarize_the_source_not_each_chunk() {
    let mut stream = partial_json_repair::AzaJsonStreamParser::default().with_summary();
    assert!(stream.feed("{\"a\":").next().is_none());
    assert!(stream.feed("").next().is_none());
    assert!(matches!(
        stream.feed("1} ").collect::<Vec<_>>().as_slice(),
        [AzaJsonStreamEvent::Item(Ok(_))]
    ));
    assert_eq!(
        stream.end().collect::<Vec<_>>(),
        [AzaJsonStreamEvent::Summary(AzaJsonStreamSummary {
            complete: true,
            roots: 1,
            matches: 0,
            unmatched: vec![],
        })]
    );
    assert!(matches!(
        stream.end().collect::<Vec<_>>().as_slice(),
        [AzaJsonStreamEvent::Item(Err(_))]
    ));
}

#[test]
fn abandoning_a_terminal_drain_suppresses_its_summary_permanently() {
    let mut stream = partial_json_repair::AzaJsonStreamParser::new(AzaJsonParser {
        max_buffer: NonZeroUsize::MIN,
        ..AzaJsonParser::default()
    })
    .with_summary();
    let mut drain = stream.feed("[1,/*");
    assert!(matches!(
        drain.next(),
        Some(AzaJsonStreamEvent::Item(Err(_)))
    ));
    drop(drain);
    assert!(matches!(
        stream.end().collect::<Vec<_>>().as_slice(),
        [AzaJsonStreamEvent::Item(Err(_))]
    ));
}

#[test]
fn completion_and_failure_keep_root_counts_and_emit_once() {
    let refused = AzaJsonParser {
        recover: AzaJsonParser::default()
            .recover
            .without(AzaJsonSwitchableRepair::UnquotedKey),
        ..AzaJsonParser::default()
    };
    let bounded = AzaJsonParser {
        max_buffer: NonZeroUsize::MIN,
        ..AzaJsonParser::default()
    };
    let cases = [
        (
            AzaJsonParser::default(),
            vec![Ok("{\"a\":1} {\"b\":2}")],
            true,
            2,
        ),
        (refused, vec![Ok("{a:1} {\"b\":2}")], true, 2),
        (bounded, vec![Ok("[1,/*"), Ok(" note */2]")], false, 1),
        (
            AzaJsonParser::default(),
            vec![Ok("{\"a\":1"), Err("offline")],
            false,
            1,
        ),
        (AzaJsonParser::default(), vec![Err("offline")], false, 0),
        (AzaJsonParser::default(), vec![], true, 0),
    ];
    for (parser, chunks, complete, roots) in cases {
        let mut stream = parser.parse_stream(chunks.into_iter()).with_summary();
        let items: Vec<_> = stream.by_ref().collect();
        assert_eq!(
            items.last(),
            Some(&AzaJsonStreamEvent::Summary(AzaJsonStreamSummary {
                complete,
                roots,
                matches: 0,
                unmatched: vec![],
            }))
        );
        assert!(
            items[..items.len() - 1]
                .iter()
                .all(|item| matches!(item, AzaJsonStreamEvent::Item(_)))
        );
        assert!(stream.next().is_none(), "a summary must not repeat");
    }
}

#[test]
fn abandoning_summary_iteration_does_not_drain_the_source() {
    let mut reads = 0;
    let chunks = [Ok::<_, ()>("{\"a\":1}\n"), Ok("{\"b\":2}")];
    let mut source = chunks.into_iter().inspect(|_| reads += 1);
    let mut stream = AzaJsonParser::default()
        .parse_stream(source.by_ref())
        .with_summary();
    assert!(matches!(
        stream.next(),
        Some(AzaJsonStreamEvent::Item(Ok(_)))
    ));
    drop(stream);
    drop(source);
    assert_eq!(reads, 1);
}

#[test]
fn selected_summary_counts_delivered_matches_and_unmatched_paths() {
    let selected = AzaJsonParser::default()
        .select(vec![
            vec![
                AzaJsonPathSegment::Key("items".into()),
                AzaJsonPathSegment::Any,
            ],
            vec![AzaJsonPathSegment::Key("missing".into())],
        ])
        .expect("selectors");
    let mut stream = selected.stream_parser().with_summary();
    assert_eq!(stream.feed(r#"{"items":[1,2]}"#).count(), 2);
    assert_eq!(
        stream.end().collect::<Vec<_>>(),
        [AzaJsonStreamEvent::Summary(AzaJsonStreamSummary {
            complete: true,
            roots: 1,
            matches: 2,
            unmatched: vec![1],
        })]
    );
}

#[test]
fn fragment_summary_counts_occurrences_instead_of_pieces() {
    let selected = AzaJsonParser::default()
        .select(vec![vec![AzaJsonPathSegment::Key("a".into())]])
        .expect("selector")
        .fragments()
        .expect("fragment mode is compatible");
    let mut stream = selected.stream_parser().with_summary();
    let events = stream
        .feed(r#"{"a":"one"} {"a":"two"}"#)
        .collect::<Vec<_>>();
    assert_eq!(
        events
            .iter()
            .filter(|event| matches!(event, AzaJsonStreamEvent::Item(Ok(item)) if matches!(item.value, AzaJsonFragment::Start { .. })))
            .count(),
        2
    );
    assert_eq!(
        stream.end().collect::<Vec<_>>(),
        [AzaJsonStreamEvent::Summary(AzaJsonStreamSummary {
            complete: true,
            roots: 2,
            matches: 2,
            unmatched: vec![],
        })]
    );
}
