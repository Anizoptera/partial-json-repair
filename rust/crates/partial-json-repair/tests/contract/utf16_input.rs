//! Public calls preserve UTF-16 source and report positions in each input's original units.

use partial_json_repair::AzaJsonUnit;
use partial_json_repair::{
    AzaJson, AzaJsonParseFailure, AzaJsonParser, AzaJsonPathSegment, AzaJsonString,
    AzaJsonSwitchableRepair, AzaJsonUtf16, find_json_span, parse, repair,
};

#[test]
// UTF-16 input converts to the one string type (WTF-8), so values and unchanged repairs keep every
// unit, lone surrogates included, rather than lending the caller's buffer.
fn unchanged_native_text_and_values_keep_original_units() {
    let input = [0x22, 0xd800, 0x61, 0xdc00, 0x22];
    let input_utf16 = AzaJsonUtf16::new(&input);
    let result = parse(&input_utf16).expect("lossless native input");
    let AzaJson::String(text @ AzaJsonString::Wtf8(_)) = result.value.root() else {
        panic!("expected a string holding lone surrogates")
    };
    assert_eq!(text.code_units().collect::<Vec<_>>(), &input[1..4]);
    let text = repair(&input_utf16).expect("unchanged repair").value;
    assert_eq!(text.code_units().collect::<Vec<_>>(), input);
}

#[test]
fn native_repairs_and_refusals_preserve_lone_units() {
    let input = [0x5b, 0x20, 0xd800, 0x20, 0x5d];
    let input_utf16 = AzaJsonUtf16::new(&input);
    let repaired = repair(&input_utf16).expect("quote bare unit");
    assert_eq!(
        repaired.value.code_units().collect::<Vec<_>>(),
        "[ \"\\ud800\" ]".encode_utf16().collect::<Vec<_>>()
    );
    let mut parser = AzaJsonParser::default();
    parser.recover = parser
        .recover
        .without(AzaJsonSwitchableRepair::UnquotedString);
    let failed = parser.parse(&input_utf16).expect_err("policy refusal");
    let AzaJsonParseFailure::PolicyRefused { issue, .. } = failed.failure else {
        panic!("expected policy refusal")
    };
    assert_eq!(issue.at.offset, 2);
    assert_eq!(issue.context.code_units().collect::<Vec<_>>(), input);
}

#[test]
fn public_positions_follow_the_input_alphabet() {
    let text = "[\"😀\"]";
    let units: Vec<_> = text.encode_utf16().collect();
    for result in [find_json_span(text), find_json_span(text.as_bytes())] {
        let span = result.expect("UTF-8 source").value;
        assert_eq!(span.end.offset, text.len());
        assert_eq!(span.end.unit, AzaJsonUnit::Byte);
    }
    let span = find_json_span(&AzaJsonUtf16::new(&units))
        .expect("UTF-16 source")
        .value;
    assert_eq!(span.end.offset, units.len());
    assert_eq!(span.end.unit, AzaJsonUnit::Utf16);
}

#[test]
fn selected_native_repair_excludes_ancestor_edits() {
    // Spans are opt-in (`AzaJsonMatch::span`); this test checks one.
    let parser = AzaJsonParser {
        locations: true,
        ..AzaJsonParser::default()
    }
    .select(vec![vec![AzaJsonPathSegment::Key("😀".into())]])
    .expect("selector");
    let input: Vec<_> = "{😀:[1,2".encode_utf16().collect();
    let input_utf16 = AzaJsonUtf16::new(&input);
    let result = parser.repair(&input_utf16).expect("selected repair");
    assert_eq!(result.value.len(), 1);
    assert_eq!(
        result.value[0].value.code_units().collect::<Vec<_>>(),
        "[1,2]".encode_utf16().collect::<Vec<_>>()
    );
    assert_eq!(
        result.value[0]
            .span
            .as_ref()
            .expect("a match span")
            .start
            .offset,
        4
    );
}

#[test]
// Converted UTF-16 without a lone surrogate is scanned as text (the strict reader and every text
// fast path), while positions still map through the conversion; it must answer exactly as the
// same text does, positions converted to UTF-16 units.
fn surrogate_free_utf16_answers_as_its_text_does() {
    let utf16_at = |text: &str, byte: usize| text[..byte].encode_utf16().count();
    let inputs = [
        r#"{"a":[1,2.5e3,true,null],"b":{"c":"d"}}"#,
        "[\"é😀\", {\"k😀\": [\"\\u00e9\", -0.0]}, \"tail\"]",
        "{\"t\": \"line\nbreak\", \"n\": 01}",
        r#"[{"a":1},{"a":2,},{"a":3]"#,
        "prose before {\"x\": \"😀😀\"} and after",
        r#"{"cut": [1, 2, {"deep": "unfinished"#,
        r#"{a: 'single', "x" 1, "y": [1 2]}"#,
        "[]",
        "see [[[[1]]]] here",
    ];
    for text in inputs {
        let units: Vec<u16> = text.encode_utf16().collect();
        let converted = AzaJsonUtf16::new(&units);
        match (parse(text), parse(&converted)) {
            (Ok(t), Ok(u)) => assert_eq!(
                partial_json_repair::canonical_of(&t.value),
                partial_json_repair::canonical_of(&u.value),
                "{text}"
            ),
            (Err(t), Err(u)) => {
                if let (
                    AzaJsonParseFailure::PolicyRefused { issue: ti, .. },
                    AzaJsonParseFailure::PolicyRefused { issue: ui, .. },
                ) = (&t.failure, &u.failure)
                {
                    assert_eq!(utf16_at(text, ti.at.offset), ui.at.offset, "{text}");
                }
            }
            (t, u) => panic!("{text}: text ok {} but UTF-16 ok {}", t.is_ok(), u.is_ok()),
        }
        match (repair(text), repair(&converted)) {
            (Ok(t), Ok(u)) => assert_eq!(
                t.value.code_units().collect::<Vec<_>>(),
                u.value.code_units().collect::<Vec<_>>(),
                "{text}"
            ),
            (t, u) => assert_eq!(t.is_ok(), u.is_ok(), "{text}"),
        }
        if let (Ok(t), Ok(u)) = (find_json_span(text), find_json_span(&converted)) {
            assert_eq!(
                utf16_at(text, t.value.start.offset),
                u.value.start.offset,
                "{text}"
            );
            assert_eq!(
                utf16_at(text, t.value.end.offset),
                u.value.end.offset,
                "{text}"
            );
        }
    }
}
