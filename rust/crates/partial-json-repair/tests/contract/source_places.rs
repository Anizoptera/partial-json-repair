//! What a caller is told about where a value came from: its span, its cut and the text still open.

use partial_json_repair::{AzaJsonParser, AzaJsonStreamParser, canonical_of};

fn cut(parser: &AzaJsonParser, input: &str) -> (String, Option<String>) {
    let read = parser.parse(input).expect(input);
    let cut = read
        .completion
        .and_then(|mut completion| completion.cut.take());
    (canonical_of(&read.value), cut.as_deref().map(canonical_of))
}

/// `[1, 01`: more digits or letters may follow, so the text is cut like any other string, and a
/// caller who marks cut strings sees the mark.
#[test]
fn a_number_kept_as_text_is_cut_as_a_string() {
    let marked = AzaJsonParser {
        cut_suffix: "…".into(),
        ..AzaJsonParser::default()
    };
    let string = r#"{"path":[1],"kind":"string"}"#;
    assert_eq!(
        cut(&marked, "[1, 01"),
        (r#"[1,"01…"]"#.into(), Some(string.into()))
    );
    // Something ended it.
    let (value, _) = cut(&marked, "[1, 01 ");
    assert_eq!(value, r#"[1,"01"]"#);
}

/// Members without their brace, cut in the next key: what was read stays.
#[test]
fn a_braceless_object_cut_in_a_key_keeps_its_members() {
    let parser = AzaJsonParser::default();
    let input = r#""a": 1, "bc": 2"#;
    for end in 6..=input.len() {
        let (value, _) = cut(&parser, &input[..end]);
        let whole = if end == input.len() {
            r#"{"a":1,"bc":2}"#
        } else {
            r#"{"a":1}"#
        };
        assert_eq!(value, whole, "{:?}", &input[..end]);
    }
    assert_eq!(
        cut(&parser, r#""a": 1, "b"#).1.as_deref(),
        Some(r#"{"path":[],"kind":"between","text":"\"b"}"#)
    );
}

/// The text a view withholds is all of the value still open, spaces and brackets included.
#[test]
fn a_view_withholds_the_whole_word() {
    let parser = AzaJsonParser {
        locations: true,
        ..AzaJsonParser::default()
    };
    for (start, word, path) in [
        (r#"{"k":"#, "foo bar baz", r#"["k"]"#),
        (r#"{"k" "#, "word word", r#"["k"]"#),
        (r#"{"id":"#, r#"ObjectId(\"5f"#, r#"["id"]"#),
        ("[1,", r"-Infinity\\", "[1]"),
    ] {
        let source = word.replace("\\\"", "\"").replace("\\\\", "\\");
        for split in 1..source.len() {
            let mut stream = AzaJsonStreamParser::new(parser.clone()).viewed();
            assert_eq!(stream.feed(start).count(), 0);
            assert_eq!(stream.feed(&source[..split]).count(), 0);
            let _ = stream.view().expect("view");
            assert_eq!(stream.feed(&source[split..]).count(), 0);
            let view = stream.view().expect("view").expect("open");
            let cut = view.completion().cut.as_deref().map(canonical_of);
            assert_eq!(
                cut,
                Some(format!(
                    r#"{{"path":{path},"kind":"missing","text":"{word}"}}"#
                )),
                "{source:?} at {split}"
            );
        }
    }
}

/// Listing malformed bytes in a report changes no answer.
#[cfg(feature = "report")]
#[test]
fn a_root_filter_holds_on_malformed_bytes_with_a_report() {
    use partial_json_repair::{AzaJsonDiagnosticsMode, AzaJsonParseFailure};
    for diagnostics in [AzaJsonDiagnosticsMode::Off, AzaJsonDiagnosticsMode::On] {
        let parser = AzaJsonParser {
            object_only: true,
            required_keys: vec!["id".into()],
            diagnostics,
            ..AzaJsonParser::default()
        };
        for input in [&b"[\"\x81\"]"[..], b"{\"t\":\"\x80\"}", b"[\"x\"]"] {
            let failed = parser.parse(input).expect_err("no such root");
            assert!(
                matches!(failed.failure, AzaJsonParseFailure::NoMatch { .. }),
                "{input:?}: {:?}",
                failed.failure
            );
        }
        assert!(parser.parse(&b"{\"id\":\"\x80\"}"[..]).is_ok());
    }
}

/// Where each `a` and `x` found in `input` stands, as source text.
#[cfg(feature = "select")]
fn places(input: &str, keys: partial_json_repair::AzaJsonDuplicateKeys) -> Vec<(String, String)> {
    use partial_json_repair::AzaJsonPathSegment as Segment;
    let parser = AzaJsonParser {
        locations: true,
        duplicate_keys: keys,
        ..AzaJsonParser::default()
    }
    .select(
        ["a", "b", "x"]
            .map(|key| vec![Segment::AnyDepth, Segment::Key(key.into())])
            .to_vec(),
    )
    .expect("selection");
    let read = parser.parse(input).expect(input);
    read.value
        .iter()
        .map(|found| {
            let span = found.span.as_ref().expect("asked for");
            let text = &input[span.start.offset..span.end.offset];
            (canonical_of(&found.value), text.into())
        })
        .collect()
}

/// The last value of a repeated key stands where the source wrote it, and so do its neighbours.
#[cfg(feature = "select")]
#[test]
fn a_span_covers_the_value_a_repeated_key_kept() {
    use partial_json_repair::AzaJsonDuplicateKeys::Resolve;
    for (input, count) in [
        (r#"{"a":{"a":1},"a":{"a":2}}"#, 2),
        (r#"{"a":[1],"b":0,"a":[2]}"#, 2),
        (r#"{"a":[],"b":[0],"a":[], "c":3}"#, 2),
        (
            r#"{"x":{"a":{"c":1},"b":[0],"a":{"c":2}},"b":{"c":[4]},"x":{"b":"q","a":true,"b":{}}}"#,
            4,
        ),
        (r#"[{"a":{"c":1},"b":{"c":1},"a":{"c":2}},{"x":[7]}]"#, 3),
        (r#"{a:[1], b:'t', a:[2,],}"#, 2),
    ] {
        let found = places(input, Resolve);
        assert_eq!(found.len(), count, "{input}: {found:?}");
        for (value, text) in found {
            let parser = AzaJsonParser {
                duplicate_keys: Resolve,
                ..AzaJsonParser::default()
            };
            let same = match text.strip_prefix('\'') {
                Some(rest) => format!("\"{}\"", rest.trim_end_matches('\'')),
                None => canonical_of(&parser.parse(text.as_str()).expect(&text).value),
            };
            assert_eq!(value, same, "{input}: {text}");
        }
    }
}

/// A UTF-16 caller counts code units, and is told so, whichever reader finds the matches.
#[cfg(feature = "select")]
#[test]
fn a_span_in_utf16_counts_and_names_its_units() {
    use partial_json_repair::{AzaJsonPathSegment, AzaJsonUnit, AzaJsonUtf16};
    let parser = AzaJsonParser {
        locations: true,
        ..AzaJsonParser::default()
    }
    .select(vec![vec![AzaJsonPathSegment::Key("a".into())]])
    .expect("selection");
    let units: Vec<u16> = "{\"é\":'x',\"a\": 'b'}".encode_utf16().collect();
    let input = AzaJsonUtf16::new(&units);
    let mut first = parser.clone();
    first = first.stop_after_matches();
    for parser in [parser.clone(), parser.occurrences(), first] {
        let read = parser.parse(&input).expect("a match");
        let one = read.value[0].span.expect("asked for");
        let many: Vec<_> = parser.parse_many(&input).collect();
        let listed = many[0].as_ref().expect("a match").value.span;
        assert_eq!(listed, Some(one));
        assert_eq!(
            (one.start.unit, one.end.unit),
            (AzaJsonUnit::Utf16, AzaJsonUnit::Utf16)
        );
        assert_eq!((one.start.offset, one.end.offset), (14, 17));
    }
}

/// `Infi` is one literal the end cut short, though `Inf` alone is one too.
#[cfg(feature = "select")]
#[test]
fn a_span_covers_a_literal_the_end_cut() {
    use partial_json_repair::AzaJsonDuplicateKeys;
    for word in ["Infi", "Inf", "-Infin", "fals", "nul", "undefi"] {
        let input = format!("{{\"b\":1,\"a\": {word}");
        let found = places(&input, AzaJsonDuplicateKeys::default());
        assert_eq!(found[1].1, word, "{input}: {found:?}");
    }
}
