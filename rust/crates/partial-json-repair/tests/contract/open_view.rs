//! The borrowed open view shows exactly what the copied snapshot shows, on every prefix.

use partial_json_repair::{
    AzaJson, AzaJsonChunk, AzaJsonDuplicateKeys, AzaJsonOpenNode, AzaJsonParser,
    AzaJsonStreamParser, canonical_of,
};

const INPUTS: &[&str] = &[
    r#"{"a":[1,{"b":"text é more"},[true,null]],"c":{"d":"x"},"a":"dup"}"#,
    r#"Reply: {"title":"Plan","steps":["one","two","th"#,
    r#"[{"k":1},{"k":2,"k":3},"tail \ud800 lone"]"#,
    "{\"code\":\"fn main() {\n  x\n}\",\"n\":12.5e1}",
];

#[test]
fn unfinished_tokens_stay_out_of_views_until_decided() {
    let letters = "d".repeat(511);
    let spaces = " ".repeat(512);
    let fraction = format!("0.25{}", "0".repeat(512));
    for (open, tail, expected) in [
        (
            format!(r#"{{"a":2,{letters}"#),
            ":5}",
            serde_json::json!({"a":2, (letters.as_str()):5}),
        ),
        (
            format!("[1,2,3,4,/*{letters}*"),
            "/5]",
            serde_json::json!([1, 2, 3, 4, 5]),
        ),
        (
            format!("[1,2,3,4,//{letters}"),
            "\r\n5]",
            serde_json::json!([1, 2, 3, 4, 5]),
        ),
        (
            format!("[1,2,3,4,{fraction}e+"),
            "0,5]",
            serde_json::json!([1, 2, 3, 4, 0.25, 5]),
        ),
        (
            format!("[1,2,3,4,{fraction}"),
            "z,5]",
            serde_json::json!([1, 2, 3, 4, format!("{fraction}z"), 5]),
        ),
        (
            format!("[1,2,3,4,true{spaces}"),
            "more,5]",
            serde_json::json!([1, 2, 3, 4, format!("true{spaces}more"), 5]),
        ),
    ] {
        let mut stream = AzaJsonStreamParser::default().viewed();
        let prefix = if expected.is_object() {
            r#"{"a":2}"#
        } else {
            "[1,2,3,4]"
        };
        for bytes in open.as_bytes().chunks(32) {
            assert_eq!(stream.feed(bytes).count(), 0);
            assert_eq!(canonical_of(&stream.view().unwrap().unwrap().value), prefix);
        }
        let mut done: Vec<_> = stream.feed(tail).collect();
        done.extend(stream.end());
        assert_eq!(done.len(), 1);
        let actual = canonical_of(&done.pop().unwrap().unwrap().value);
        assert_eq!(
            serde_json::from_str::<serde_json::Value>(&actual).unwrap(),
            expected
        );
    }
}

#[test]
fn long_view_preserves_prefixes_across_escapes_and_split_utf8() {
    let mut stream = AzaJsonStreamParser::default().viewed();
    let run = "a".repeat(4096);
    let mut expected = String::new();
    for (bytes, decoded) in [
        (b"[\"\\t".as_slice(), "\t"),
        (run.as_bytes(), run.as_str()),
        (run.as_bytes(), run.as_str()),
        (&[0xc3], ""),
        (&[0xa9], "é"),
        (run.as_bytes(), run.as_str()),
        (b"\\n", "\n"),
    ] {
        assert_eq!(stream.feed(bytes).count(), 0);
        expected.push_str(decoded);
        let view = stream.view().unwrap().unwrap();
        assert_eq!(
            canonical_of(&view.value),
            serde_json::json!([expected]).to_string()
        );
    }
    let done = stream.feed("\"]").next().unwrap().unwrap();
    assert_eq!(
        canonical_of(&done.value),
        serde_json::json!([expected]).to_string()
    );
}

fn by_last_child(mut value: AzaJson<'_>) -> Option<AzaJson<'_>> {
    loop {
        value = match value {
            AzaJson::Array(items) => items.iter().next_back()?,
            AzaJson::Object(object) => object.members().next_back()?.1,
            leaf => return Some(leaf),
        };
    }
}

fn check(parser: AzaJsonParser) {
    for input in INPUTS {
        let mut compared = 0;
        let mut stream = AzaJsonStreamParser::new(parser.clone()).viewed();
        for (at, c) in input.char_indices() {
            let chunk = &input[at..at + c.len_utf8()];
            let _: Vec<_> = stream.feed(chunk).collect();
            let borrowed = stream.open_view().map(|view| view.to_owned());
            let copied = stream.view().ok().flatten().map(|snapshot| {
                let value = &snapshot.value;
                assert_eq!(
                    value.last_leaf(),
                    by_last_child(value.clone()),
                    "{input} at {at}"
                );
                if let Some(subtree) = value.item(0).or_else(|| value.get("a")) {
                    assert_eq!(subtree.last_leaf(), by_last_child(subtree));
                }
                snapshot.detach().value
            });
            // `view` falls back to the last delivered root; the open view shows only the open one.
            if borrowed.is_some() {
                compared += 1;
                assert_eq!(
                    borrowed,
                    copied,
                    "{input:?} after {:?}",
                    &input[..at + c.len_utf8()]
                );
            }
        }
        assert!(
            compared * 2 > input.len(),
            "{input:?}: only {compared} prefixes compared"
        );
    }
}

#[test]
fn foreign_values_are_visible_before_the_closer_and_revise_on_close() {
    for (open, close) in [
        ("“", "”"),
        ("‘", "’"),
        ("&quot;", "&quot;"),
        (r#"\""#, r#"\""#),
        (r#"""""#, r#"""""#),
        ("```txt\n", "\n```"),
    ] {
        let input = format!("{{\"a\":{open}hi");
        for suffix in ["", "…"] {
            let parser = AzaJsonParser {
                cut_suffix: suffix.into(),
                ..Default::default()
            };
            let expected = format!(r#"{{"a":"hi{suffix}"}}"#);
            let mut stream = AzaJsonStreamParser::new(parser.clone());
            stream.feed(&input).for_each(drop);
            let ended = stream.end().next().unwrap().unwrap();
            let parsed = parser.parse(input.as_str()).unwrap();
            for item in [&parsed, &ended] {
                assert_eq!(canonical_of(&item.value), expected, "{input}");
                assert_eq!(
                    item.completion.as_ref().unwrap().cut.as_ref().unwrap().kind,
                    partial_json_repair::AzaJsonCutKind::String
                );
            }
            assert_eq!(
                parser
                    .repair(input.as_str())
                    .unwrap()
                    .value
                    .text()
                    .as_deref(),
                Some(expected.as_str())
            );
        }
        for split in input.char_indices().map(|(i, _)| i) {
            let mut stream = AzaJsonStreamParser::default().viewed();
            stream.feed(&input[..split]).for_each(drop);
            stream.feed(&input[split..]).for_each(drop);
            let borrowed = stream.open_view().unwrap().to_owned();
            assert_eq!(
                canonical_of(&borrowed),
                r#"{"a":"hi"}"#,
                "{input} at {split}"
            );
            let held = stream.view().unwrap().unwrap().detach();
            assert_eq!(held.value, borrowed);
            let tail = format!("!{close}}}");
            let mut items: Vec<_> = stream.feed(&tail).collect();
            items.extend(stream.end());
            assert_eq!(items.len(), 1);
            assert_eq!(
                canonical_of(&items[0].as_ref().unwrap().value),
                r#"{"a":"hi!"}"#
            );
        }
    }
}

#[test]
fn the_open_view_equals_the_snapshot_on_every_prefix() {
    check(AzaJsonParser::default());
    check(AzaJsonParser {
        duplicate_keys: AzaJsonDuplicateKeys::Resolve,
        on_dangerous_key: partial_json_repair::AzaJsonDangerousKeyPolicy::Drop,
        custom_dangerous_keys: vec!["b".into()],
        ..AzaJsonParser::default()
    });
    check(AzaJsonParser {
        cut_suffix: "…".into(),
        ..AzaJsonParser::default()
    });
    check(AzaJsonParser {
        cut_suffix: vec![0xd800, 0x61, 0xdc00].into(),
        ..AzaJsonParser::default()
    });
}

#[test]
fn cut_suffix_preserves_code_units_in_recovery_repair_and_streams() {
    // A JS marker can contain unpaired surrogates; UTF-8 conversion would lose caller content.
    let parser = AzaJsonParser {
        cut_suffix: vec![0xd800, 0x22, 0x0a, 0xdc00].into(),
        ..AzaJsonParser::default()
    };
    let input = "[\"x";
    let expected = r#"["x\ud800\"\n\udc00"]"#;
    let units: Vec<_> = input.encode_utf16().collect();
    let utf16 = partial_json_repair::AzaJsonUtf16::new(&units);
    for source in [
        partial_json_repair::AzaJsonInput::Text(input),
        partial_json_repair::AzaJsonInput::Bytes(input.as_bytes()),
        partial_json_repair::AzaJsonInput::Utf16(&utf16),
    ] {
        assert_eq!(
            canonical_of(&parser.parse(source).expect("cut value").value),
            expected
        );
        let repaired = parser.repair(source).expect("escaped marker");
        assert_eq!(repaired.value.text().as_deref(), Some(expected));
    }
    for split in 0..=input.len() {
        let mut stream = AzaJsonStreamParser::new(parser.clone()).viewed();
        assert_eq!(stream.feed(&input[..split]).count(), 0);
        assert_eq!(stream.feed(&input[split..]).count(), 0);
        // The copied view first: it reads whichever route serves the stream, and an open view
        // taken before it once moved every stream to recovery, hiding a lossy tape suffix.
        assert_eq!(
            canonical_of(&stream.view().expect("view").expect("root").detach().value),
            expected,
            "view at split {split}"
        );
        assert_eq!(
            canonical_of(&stream.open_view().expect("open value").to_owned()),
            expected
        );
        let completed: Vec<_> = stream.end().collect();
        assert_eq!(completed.len(), 1);
        assert_eq!(
            canonical_of(&completed[0].as_ref().expect("EOF recovery").value),
            expected
        );
    }
}

/// A repeated key in an open object shows as whole-input `parse` reads it: its own member under the
/// default `Keep` (nothing the input spelled is lost), the earlier member replaced in place under
/// `Resolve`. Either way `get` answers the member being written, the last of that name.
#[test]
fn an_open_object_shows_a_repeated_key_as_the_duplicate_policy_reads_it() {
    let input = r#"{"a":"old","b":1,"a":"ne"#;
    for (duplicate_keys, expected) in [
        (AzaJsonDuplicateKeys::Keep, &["a", "b", "a"][..]),
        (AzaJsonDuplicateKeys::Resolve, &["a", "b"][..]),
    ] {
        let parser = AzaJsonParser {
            duplicate_keys,
            ..AzaJsonParser::default()
        };
        let mut stream = AzaJsonStreamParser::new(parser.clone()).viewed();
        let _: Vec<_> = stream.feed(input).collect();
        let view = stream.open_view().expect("open root");
        let AzaJsonOpenNode::Object(object) = view.root() else {
            panic!("an object is open");
        };
        let keys: Vec<_> = object
            .iter()
            .map(|(key, _)| key.as_str().unwrap().to_owned())
            .collect();
        assert_eq!(keys, expected, "{duplicate_keys:?}");
        let Some(AzaJsonOpenNode::Text { prefix, .. }) = object.get("a") else {
            panic!("the open member wins");
        };
        assert_eq!(prefix.as_str(), Some("ne"));
        let whole = parser.parse(input).expect("cut object");
        assert_eq!(
            canonical_of(&view.to_owned()),
            canonical_of(&whole.value),
            "{duplicate_keys:?}"
        );
    } // Past the member count where a copied object gets a key index, the snapshot and the open view
    // still keep or resolve the repeat as `parse` does.
    let wide: String = (0..24).map(|at| format!(r#""k{at}":{at},"#)).collect();
    let input = format!(r#"{{"a":"old",{wide}"a":"ne"#);
    for duplicate_keys in [AzaJsonDuplicateKeys::Keep, AzaJsonDuplicateKeys::Resolve] {
        let parser = AzaJsonParser {
            duplicate_keys,
            ..AzaJsonParser::default()
        };
        let whole = canonical_of(&parser.parse(input.as_str()).expect("cut object").value);
        let mut stream = AzaJsonStreamParser::new(parser).viewed();
        let _: Vec<_> = stream.feed(input.as_str()).collect();
        let open = canonical_of(&stream.open_view().expect("open root").to_owned());
        let snapshot = canonical_of(&stream.view().expect("view").expect("root").detach().value);
        assert_eq!((&open, &snapshot), (&whole, &whole), "{duplicate_keys:?}");
    }
}

/// Bytes still being judged show as the most likely reading, apart from the settled prefix, and
/// later input revises them (root `AGENTS.md`, streamed output).
#[test]
fn an_open_string_lends_its_undecided_bytes_as_pending_text() {
    let mut stream = AzaJsonStreamParser::new(AzaJsonParser::default()).viewed();
    let _: Vec<_> = stream.feed("{\"a\":\"x\n").collect();
    let view = stream.open_view().expect("open root");
    let AzaJsonOpenNode::Object(object) = view.root() else {
        panic!("an object is open");
    };
    let Some(AzaJsonOpenNode::Text {
        prefix, pending, ..
    }) = object.get("a")
    else {
        panic!("the open string");
    };
    assert_eq!((prefix.as_str(), pending.as_str()), (Some("x"), Some("\n")));
}

#[test]
fn indentation_stays_pending_only_after_a_literal_line_break() {
    let mut stream = AzaJsonStreamParser::new(AzaJsonParser::default()).viewed();
    let start = "abcdefghijklmnopqrstuvwxyz0123456789";
    assert_eq!(
        stream.feed(format!("{{\"a\":\"{start}").as_str()).count(),
        0
    );
    assert!(stream.open_view().is_some());
    for (chunk, settled, rest) in [
        (", ", ", ", ""),
        ("\n", "", ", \n"),
        ("  ", "", ", \n  "),
        ("x", ", \n  x", ""),
        ("\\n", ", \n  x\n", ""),
        ("  ", ", \n  x\n  ", ""),
        ("\n ", ", \n  x\n", "  \n "),
    ] {
        assert_eq!(stream.feed(chunk).count(), 0);
        let view = stream.open_view().expect("open root");
        let AzaJsonOpenNode::Object(object) = view.root() else {
            panic!("object")
        };
        let Some(AzaJsonOpenNode::Text {
            prefix, pending, ..
        }) = object.get("a")
        else {
            panic!("open string after {chunk:?}");
        };
        assert_eq!(
            prefix.as_str().unwrap(),
            format!("{start}{settled}"),
            "{chunk:?}"
        );
        assert_eq!(pending.as_str().unwrap(), rest, "{chunk:?}");
    }
}

#[test]
fn a_string_finishes_before_its_parent_without_changing_earlier_previews() {
    for encoding in ["text", "bytes", "utf16"] {
        let mut stream = AzaJsonStreamParser::new(AzaJsonParser {
            cut_suffix: "…".into(),
            ..AzaJsonParser::default()
        })
        .viewed();
        let mut first = None;
        for (chunk, expected, growing) in [
            (r#"{"body":"Hel"#, "Hel…", true),
            ("lo", "Hello…", true),
            (r#"","next":"#, "Hello", false),
        ] {
            let units: Vec<_> = chunk.encode_utf16().collect();
            let input = match encoding {
                "utf16" => AzaJsonChunk::Utf16(&units),
                "bytes" => AzaJsonChunk::Bytes(chunk.as_bytes()),
                _ => AzaJsonChunk::Text(chunk),
            };
            assert_eq!(stream.feed(input).count(), 0);
            let snapshot = stream.view().expect("view").expect("root").detach();
            assert!(!snapshot.completion.is_complete());
            let AzaJson::Object(members) = snapshot.value.root() else {
                panic!("object")
            };
            let Some(AzaJson::String(text)) = members.get("body") else {
                panic!("string")
            };
            assert_eq!(text.text().as_deref(), Some(expected));
            first.get_or_insert(snapshot);
            let view = stream.open_view().expect("open parent");
            let AzaJsonOpenNode::Object(object) = view.root() else {
                panic!("object")
            };
            assert_eq!(
                matches!(object.get("body"), Some(AzaJsonOpenNode::Text { .. })),
                growing
            );
            if !growing {
                assert!(matches!(object.get("body"), Some(AzaJsonOpenNode::Done(_))));
            }
        }
        assert_eq!(stream.feed("1} ").count(), 1);
        assert_eq!(stream.end().count(), 0);
        assert!(
            stream
                .view()
                .expect("view")
                .expect("root")
                .completion()
                .is_complete()
        );
        assert_eq!(
            canonical_of(&first.expect("held preview").value),
            r#"{"body":"Hel…"}"#
        );
    }
}

/// A view taken after every feed, with no other read between, grows its last spine in place when
/// only the open string grew (`Engine::grow_view`); it must still equal a view rebuilt from
/// scratch. The reference stream reads `open_view` first, which takes the Document back and so
/// never grows a spine. Token-sized chunks put many feeds inside one string. `Resolve` keeps both
/// streams on recovery (the tape serves only the default key policy); under the defaults the
/// tape serves both, and its views are proven against whole-input `parse` (`tape/tests.rs`).
#[test]
fn a_view_grown_in_place_equals_a_rebuilt_view_at_every_split() {
    let long = [
        r#"{"role":"assistant","content":"plain prose that runs on for a while, then \"quoted\" and \n escaped, then more prose","n":1}"#,
        r#"[{"a":"x"},{"b":["deep","and a longer string inside two levels"]},"root level tail text"]"#,
        r#""a root string that keeps growing token by token"#,
        r#"{"a":"one","a":"repeated key whose open value replaces the first"}"#,
    ];
    for parser in [
        AzaJsonParser::default(),
        AzaJsonParser {
            cut_suffix: "…".into(),
            ..AzaJsonParser::default()
        },
        AzaJsonParser {
            duplicate_keys: AzaJsonDuplicateKeys::Resolve,
            cut_suffix: "…".into(),
            ..AzaJsonParser::default()
        },
    ] {
        for input in INPUTS.iter().chain(long.iter()) {
            for size in 1..=7 {
                let mut grown = AzaJsonStreamParser::new(parser.clone()).viewed();
                let mut rebuilt = AzaJsonStreamParser::new(parser.clone()).viewed();
                let mut at = 0;
                while at < input.len() {
                    let mut end = (at + size).min(input.len());
                    while !input.is_char_boundary(end) {
                        end += 1;
                    }
                    let chunk = &input[at..end];
                    let _: Vec<_> = grown.feed(chunk).collect();
                    let _: Vec<_> = rebuilt.feed(chunk).collect();
                    let reference = rebuilt.open_view().map(|view| view.to_owned());
                    // Recovery's open view grown in place against one rebuilt per feed; the
                    // tape's view is proven against whole-input `parse` (`tape/tests.rs`).
                    let view = grown.open_view().map(|view| view.to_owned());
                    if reference.is_some() {
                        assert_eq!(
                            view,
                            reference,
                            "{input:?} size {size} after {:?}",
                            &input[..end]
                        );
                    }
                    at = end;
                }
            }
        }
    }
}
