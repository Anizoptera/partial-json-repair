//! String access must preserve code units and never present lone surrogates as valid UTF-8.

use partial_json_repair::{AzaJson, AzaJsonDocument, AzaJsonString, parse};

#[cfg(all(feature = "safe-text", feature = "report"))]
#[test]
fn safe_text_cleans_decoded_keys_before_policy_and_preserves_source_by_default() {
    use partial_json_repair::{AzaJsonDiagnosticsMode, AzaJsonParser, AzaJsonStreamParser};
    let raw = r#"{"a\u200bb":"x\u202e\u0000\t\ud83d\ude00\ud800"}"#;
    let clean = r#"{"ab":"x\t😀�"}"#;
    let wanted = parse(clean).unwrap().value;
    assert_ne!(parse(raw).unwrap().value, wanted);
    for diagnostics in [AzaJsonDiagnosticsMode::Off, AzaJsonDiagnosticsMode::On] {
        let parser = AzaJsonParser {
            safe_text: true,
            diagnostics,
            ..Default::default()
        };
        let mut guarded = parser.clone();
        guarded.on_dangerous_key = partial_json_repair::AzaJsonDangerousKeyPolicy::Drop;
        let disguised = r#"{"__pro\u200bto__":1,"ok":2}"#;
        assert_eq!(
            guarded.parse(disguised).unwrap().value,
            parse(r#"{"ok":2}"#).unwrap().value
        );
        #[cfg(feature = "serde")]
        {
            let typed = parser
                .parse_typed::<std::collections::BTreeMap<String, String>>(raw)
                .unwrap();
            assert_eq!(typed.value.value["ab"], "x\t😀�");
        }
        #[cfg(feature = "select")]
        {
            let selected = parser
                .clone()
                .select(vec![vec![partial_json_repair::AzaJsonPathSegment::Key(
                    "ab".into(),
                )]])
                .unwrap();
            let matches = selected.parse(raw).unwrap().value;
            assert_eq!(matches.len(), 1);
            assert_eq!(matches[0].value, parse(r#""x\t😀�""#).unwrap().value);
            let fragments = selected.fragments().unwrap();
            for at in 0..=raw.len() {
                let mut stream = fragments.stream_parser();
                let mut items = Vec::new();
                for chunk in [&raw[..at], &raw[at..]] {
                    items.extend(
                        stream
                            .feed(chunk)
                            .map(|item| item.map(|piece| piece.map(|value| value.into_owned()))),
                    );
                }
                items.extend(stream.end());
                let mut units = Vec::new();
                let mut cleaned = Vec::new();
                for item in items {
                    let item = item.unwrap();
                    if let Some(report) = item.diagnostics {
                        for repair in report.repairs {
                            if repair.kind.as_str() == "unsafe-text" {
                                assert_eq!(
                                    repair.path.as_slice(),
                                    &[partial_json_repair::AzaJsonPathStep::Key("ab".into())]
                                );
                                let base = if repair.at.chunk() == Some(1) { at } else { 0 };
                                cleaned.push(base + repair.at.offset);
                            }
                        }
                    }
                    if let partial_json_repair::AzaJsonFragment::Data { text, .. } = item.value {
                        units.extend(text.code_units());
                    }
                }
                cleaned.sort_unstable();
                let expected: &[usize] = if diagnostics.reporting() {
                    &[1, raw.find("\"x").unwrap()]
                } else {
                    &[]
                };
                assert_eq!(cleaned, expected, "cleaned key and value at split {at}");
                assert_eq!(
                    units,
                    "x\t😀�".encode_utf16().collect::<Vec<_>>(),
                    "fragment split {at}"
                );
            }
        }
        let read = parser.parse(raw).unwrap();
        assert_eq!(read.value, wanted);
        if let Some(report) = read.diagnostics {
            assert_eq!(
                report
                    .repairs
                    .iter()
                    .filter(|r| r.kind.as_str() == "unsafe-text")
                    .count(),
                2
            );
        }
        let repaired = parser.repair(raw).unwrap().value;
        assert_eq!(parse(repaired.as_str().unwrap()).unwrap().value, wanted);
        assert_eq!(
            parser.parse_many(raw).next().unwrap().unwrap().value,
            wanted
        );
        for at in 0..=raw.len() {
            let mut stream = AzaJsonStreamParser::new(parser.clone());
            let mut items: Vec<_> = stream.feed(&raw[..at]).collect();
            items.extend(stream.feed(&raw[at..]));
            items.extend(stream.end());
            assert_eq!(items.len(), 1);
            assert_eq!(
                partial_json_repair::canonical_of(&items[0].as_ref().unwrap().value),
                partial_json_repair::canonical_of(&wanted),
                "split {at}"
            );
        }
    }
}

#[test]
fn keys_compare_by_content_across_encodings() {
    const TEXTS: [&str; 6] = ["", "ascii", "é", "\u{d7ff}", "\u{e000}", "😀"];
    const LONE: [[u16; 1]; 2] = [[0xd800], [0xdfff]];
    for (width, units_first) in [(0, false), (0, true), (32, false), (32, true)] {
        let mut members: Vec<(AzaJsonString<'static>, AzaJson<'static>)> = (0..width)
            .map(|n| (AzaJsonString::Text(format!("k{n}").into()), AzaJson::Null))
            .collect();
        for text in TEXTS {
            let units: Vec<_> = text.encode_utf16().collect();
            let utf8 = AzaJsonString::from(text);
            let utf16 = AzaJsonString::from(units.as_slice()).into_owned();
            assert_eq!(utf8, utf16);
            assert_eq!(utf8.cmp(&utf16), core::cmp::Ordering::Equal);
            let (first, last) = if units_first {
                (utf16, utf8)
            } else {
                (utf8, utf16)
            };
            // Equal content in either encoding is one key: the later value wins in place.
            members.push((first, AzaJson::Bool(false)));
            members.push((last, AzaJson::Bool(true)));
        }
        for units in LONE {
            members.push((
                AzaJsonString::from(units.as_slice()).into_owned(),
                AzaJson::Bool(true),
            ));
        }
        let document = AzaJsonDocument::object(members);
        let AzaJson::Object(object) = document.root() else {
            panic!("object");
        };
        for text in TEXTS {
            let units: Vec<_> = text.encode_utf16().collect();
            assert_eq!(object.get(text), Some(AzaJson::Bool(true)));
            assert_eq!(object.get(units.as_slice()), Some(AzaJson::Bool(true)));
        }
        assert_eq!(object.members().len(), width + TEXTS.len() + LONE.len());
        for units in LONE {
            assert_eq!(object.get(units.as_slice()), Some(AzaJson::Bool(true)));
        }
        assert_eq!(object.get("missing"), None);
        assert_eq!(object.get([0xfffd].as_slice()), None);
    }
}

#[test]
fn string_access_preserves_pairs_and_lone_surrogates() {
    for (source, text, units) in [
        ("\"A😀\"", Some("A😀"), [0x41, 0xd83d, 0xde00].as_slice()),
        (
            r#""\ud800😀\udfff""#,
            None,
            [0xd800, 0xd83d, 0xde00, 0xdfff].as_slice(),
        ),
        ("\"\"", Some(""), [].as_slice()),
    ] {
        let parsed = parse(source).expect("recover string");
        let AzaJson::String(value) = parsed.value.root() else {
            panic!("expected a string");
        };
        assert_eq!(value.as_str(), text);
        assert_eq!(value.code_units().collect::<Vec<_>>(), units);
        assert_eq!(
            value.clone().into_owned().code_units().collect::<Vec<_>>(),
            units
        );
    }
}

#[test]
fn utf16_keeps_lone_surrogates_through_owned_conversion() {
    let units = vec![0xd800, 0xd83d, 0xde00, 0xdfff];
    let value = AzaJsonString::from(units.as_slice());
    assert!(
        matches!(value, AzaJsonString::Wtf8(_)),
        "lone surrogates need WTF-8"
    );
    let owned = value.into_owned();
    drop(units);
    assert_eq!(
        owned.code_units().collect::<Vec<_>>(),
        [0xd800, 0xd83d, 0xde00, 0xdfff]
    );
}

/// Unchanged source text stays borrowed however long it is. The whole-input reader scans in
/// checkpoint slices, so a string crossing a slice boundary once came back as a copy, re-copied at
/// every later boundary: quadratic on the long strings model output carries.
#[test]
fn long_strings_borrow_across_checkpoints() {
    let body = "x".repeat(70_000);
    let text = format!("{{\"a\":\"{body}\"}}");
    let units: Vec<u16> = text.encode_utf16().collect();
    let parsed = parse(text.as_str()).expect("clean");
    let AzaJson::Object(object) = parsed.value.root() else {
        panic!("object");
    };
    // Whole input reads in one pass (the yy reader copies each string once into its document), so
    // the text is whole and was never re-copied per slice.
    let Some(AzaJson::String(AzaJsonString::Text(read))) = object.get("a") else {
        panic!("text");
    };
    assert_eq!(read, body.as_str());
    let units_utf16 = partial_json_repair::AzaJsonUtf16::new(&units);
    let parsed = parse(&units_utf16).expect("clean");
    let AzaJson::Object(object) = parsed.value.root() else {
        panic!("object");
    };
    // UTF-16 input converts once into the one string type; the checkpoints must not copy it again.
    let Some(AzaJson::String(AzaJsonString::Text(read))) = object.get("a") else {
        panic!("UTF-16 text converts to text");
    };
    assert_eq!(read, body.as_str());
}
