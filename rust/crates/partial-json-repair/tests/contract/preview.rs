//! Automatic delivery must expose a useful prefix before consuming one large source chunk.
#![cfg(feature = "preview")]

use partial_json_repair::{AzaJsonChunk, AzaJsonParser, AzaJsonPreviewEvent, canonical_of};

#[test]
fn cancelling_returns_what_arrived() {
    let chunks = ["{\"a\":1}\n", "{\"b\":[1,2,\"th"].map(Ok::<_, ()>);
    let mut stream = AzaJsonParser::default()
        .parse_stream(chunks.into_iter())
        .with_previews();
    let mut previews = 0;
    while previews < 2 {
        previews += usize::from(matches!(
            stream.next().expect("a preview of each value"),
            AzaJsonPreviewEvent::Preview { value_index: 1, .. }
        )) * 2;
    }
    let stopped = stream.cancel();
    let kept = stopped.recovered.expect("the value still arriving");
    assert_eq!(canonical_of(&kept), r#"{"b":[1,2,"th"]}"#);
    assert!(!stopped.completion.expect("completion").is_complete());
}

#[test]
fn one_large_chunk_delivers_a_prefix_before_its_root() {
    let text = format!("{{\"body\":\"{}\"}} ", "hé😀".repeat(4096));
    let utf16: Vec<_> = text.encode_utf16().collect();
    let parser = AzaJsonParser {
        locations: true,
        cut_suffix: "…".into(),
        ..AzaJsonParser::default()
    };
    for input in [
        AzaJsonChunk::Text(&text),
        AzaJsonChunk::Bytes(text.as_bytes()),
        AzaJsonChunk::Utf16(&utf16),
    ] {
        let mut stream = parser
            .parse_stream(core::iter::once(Ok::<_, ()>(input)))
            .with_previews();
        let AzaJsonPreviewEvent::Preview {
            value_index,
            outcome,
        } = stream.next().expect("early delivery")
        else {
            panic!("large input finished without showing progress");
        };
        assert_eq!(value_index, 0);
        let shown = outcome.expect("received prefix");
        assert!(!shown.completion.is_complete());
        let held = canonical_of(&shown.value);
        assert!(held.ends_with("…\"}"));
        assert!(held.len() < text.len());
        let mut completed = 0;
        for item in stream {
            if let AzaJsonPreviewEvent::Item(item) = item {
                let item = item.expect("completed root");
                assert!(item.completion.expect("completion").is_complete());
                assert_eq!(canonical_of(&item.value), text.trim_end());
                let span = item.span.expect("requested source coordinates");
                assert_eq!((span.start.chunk(), span.start.offset), (Some(0), 0));
                assert_eq!(span.end.chunk(), Some(0));
                assert_eq!(
                    span.end.offset,
                    match input {
                        AzaJsonChunk::Utf16(_) => utf16.len() - 1,
                        _ => text.len() - 1,
                    }
                );
                completed += 1;
            }
        }
        assert_eq!(completed, 1);
        assert_eq!(canonical_of(&shown.value), held);
    }
}

#[test]
fn byte_previews_preserve_recovery_at_every_source_split() {
    let text = "{\"body\":\"hé\\uD83D\\uDE00llo\",\"next\":1}";
    let bytes = text.as_bytes();
    let expected = canonical_of(
        &partial_json_repair::parse(text)
            .expect("complete input")
            .value,
    );
    for split in 0..=bytes.len() {
        let source = [Ok::<_, ()>(&bytes[..split]), Ok(&bytes[split..])].into_iter();
        let mut completed = Vec::new();
        for event in partial_json_repair::parse_stream(source).with_previews() {
            if let AzaJsonPreviewEvent::Item(item) = event {
                completed.push(canonical_of(&item.expect("completed root").value));
            }
        }
        assert_eq!(completed, [expected.as_str()], "source split {split}");
        let mut manual = partial_json_repair::AzaJsonStreamParser::default()
            .with_summary()
            .with_previews();
        let mut delivered = Vec::new();
        for chunk in [&bytes[..split], &bytes[split..]] {
            for event in manual.feed(chunk) {
                if let AzaJsonPreviewEvent::Item(item) = event {
                    delivered.push(canonical_of(&item.expect("manual root").value));
                }
            }
        }
        let mut summaries = 0;
        for event in manual.end() {
            match event {
                AzaJsonPreviewEvent::Item(item) => {
                    delivered.push(canonical_of(&item.expect("manual tail").value))
                }
                AzaJsonPreviewEvent::Summary(summary) => {
                    assert!(summary.complete);
                    assert_eq!(summary.roots, 1);
                    summaries += 1;
                }
                AzaJsonPreviewEvent::Preview { .. } => {}
            }
        }
        assert_eq!(delivered, [expected.as_str()], "manual split {split}");
        assert_eq!(summaries, 1);
    }
}

#[test]
fn markers_require_the_preset_or_an_explicit_suffix() {
    let source = core::iter::once(Ok::<_, ()>("{\"body\":\"Hel"));
    let plain = partial_json_repair::parse_stream(source.clone()).with_previews();
    let preset = partial_json_repair::STREAMING_PREVIEW.parse_stream(source);
    for (mut stream, expected) in [
        (plain, "{\"body\":\"Hel\"}"),
        (preset, "{\"body\":\"Hel…\"}"),
    ] {
        let AzaJsonPreviewEvent::Preview { outcome, .. } = stream.next().expect("prefix") else {
            panic!("available prefix must be delivered");
        };
        assert_eq!(
            canonical_of(&outcome.expect("received content").value),
            expected
        );
    }
}

#[test]
fn a_closed_candidate_is_visible_before_the_next_source_read() {
    let mut reads = 0;
    let source = ["{\"body\":\"done\"}", " "]
        .into_iter()
        .inspect(|_| reads += 1)
        .map(Ok::<_, ()>);
    let mut stream = partial_json_repair::STREAMING_PREVIEW.parse_stream(source);
    let first = stream.next().expect("available candidate");
    drop(stream);
    assert_eq!(reads, 1, "lookahead must not withhold available data");
    let AzaJsonPreviewEvent::Preview { outcome, .. } = first else {
        panic!("revisable preview");
    };
    let shown = outcome.expect("received content");
    assert!(shown.completion.is_complete());
    assert_eq!(canonical_of(&shown.value), "{\"body\":\"done\"}");
}

#[test]
fn manual_previews_keep_held_content_and_count_only_roots() {
    let text = format!("{{\"body\":\"{}", "hé😀".repeat(4096));
    let units: Vec<_> = text.encode_utf16().collect();
    for input in [
        AzaJsonChunk::Text(&text),
        AzaJsonChunk::Bytes(text.as_bytes()),
        AzaJsonChunk::Utf16(&units),
    ] {
        let mut stream = partial_json_repair::STREAMING_PREVIEW
            .stream_parser()
            .with_summary();
        let mut drain = stream.feed(input);
        let AzaJsonPreviewEvent::Preview { outcome, .. } = drain.next().expect("early prefix")
        else {
            panic!("missing progress");
        };
        let held = outcome.expect("available prefix");
        let before = canonical_of(&held.value);
        assert!(before.len() < text.len());
        assert!(!held.completion.is_complete());
        assert!(drain.all(|event| matches!(event, AzaJsonPreviewEvent::Preview { .. })));
        drop(drain);
        assert_eq!(stream.summary().roots, 0);
        let events: Vec<_> = stream.feed("\",\"next\":").collect();
        let shown = events
            .iter()
            .find_map(|event| match event {
                AzaJsonPreviewEvent::Preview {
                    outcome: Ok(value), ..
                } => Some(value),
                _ => None,
            })
            .expect("closed string in open parent");
        assert!(!canonical_of(&shown.value).contains('…'));
        assert!(!shown.completion.is_complete());
        assert_eq!(canonical_of(&held.value), before);
        let mut events: Vec<_> = stream.feed("1} ").collect();
        events.extend(stream.end());
        assert_eq!(
            events
                .iter()
                .filter(|event| matches!(event, AzaJsonPreviewEvent::Item(Ok(_))))
                .count(),
            1
        );
        let summaries: Vec<_> = events
            .iter()
            .filter_map(|event| match event {
                AzaJsonPreviewEvent::Summary(summary) => Some(summary),
                _ => None,
            })
            .collect();
        assert_eq!(summaries.len(), 1);
        assert!(summaries[0].complete);
        assert_eq!(summaries[0].roots, 1);
    }
}

#[test]
fn dropping_manual_preview_drain_abandons_unread_input() {
    let mut stream = partial_json_repair::STREAMING_PREVIEW
        .stream_parser()
        .with_summary();
    let text = format!("[\"{}\"]", "x".repeat(4096));
    let mut drain = stream.feed(text.as_str());
    assert!(matches!(
        drain.next(),
        Some(AzaJsonPreviewEvent::Preview { .. })
    ));
    drop(drain);
    assert!(!stream.summary().complete);
    assert_eq!(stream.summary().roots, 0);
    assert!(
        stream
            .end()
            .all(|event| !matches!(event, AzaJsonPreviewEvent::Summary(_)))
    );
}

#[test]
fn source_preview_summary_follows_failure_without_recounting_previews() {
    let mut stream = partial_json_repair::STREAMING_PREVIEW
        .parse_stream([Ok("{\"a\":\"cut"), Err("disconnected")].into_iter())
        .with_summary();
    assert!(matches!(
        stream.next(),
        Some(AzaJsonPreviewEvent::Preview { .. })
    ));
    assert!(matches!(
        stream.next(),
        Some(AzaJsonPreviewEvent::Item(Err(_)))
    ));
    let Some(AzaJsonPreviewEvent::Summary(summary)) = stream.next() else {
        panic!("missing summary");
    };
    assert!(!summary.complete);
    assert_eq!(summary.roots, 1);
    assert!(stream.next().is_none());
}
