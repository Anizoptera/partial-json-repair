//! Native UTF-16 scanning preserves source units while sharing byte-input recovery decisions.

use partial_json_repair::{
    AzaJson, AzaJsonDangerousKeyPolicy, AzaJsonParser, AzaJsonPathSegment, AzaJsonString,
    AzaJsonText, AzaJsonUtf16, canonical_of,
};

#[test]
fn native_units_match_byte_scanning_without_byte_aliases() {
    let parser = AzaJsonParser::default();
    // Word spellings, as text and as UTF-16: both read a number spelling by one number grammar and JavaScript's values as values, never `null`
    // (`docs/API.md`).
    let words = "[true,FALSE,None,undefined,NaN,-Infinity,1e999,+.5,0x2a]";
    let units: Vec<_> = words.encode_utf16().collect();
    assert_eq!(
        canonical_of(&parser.parse(words).expect(words).value),
        "[true,false,null,#undef,#nan,#-inf,#exact:1e999,0.5,42]"
    );
    assert_eq!(
        canonical_of(&parser.parse(&AzaJsonUtf16::new(&units)).expect(words).value),
        "[true,false,null,#undef,#nan,#-inf,#exact:1e999,0.5,42]"
    );
    // The string follows damaged members. Recovery must keep the original
    // unit until the caller requests a host string, even after a reader handoff.
    let lone = "{a:John Doe , b:'x\\ny', c:\"\\ud800\\t😀\"}";
    let units: Vec<_> = lone.encode_utf16().collect();
    let utf16 = AzaJsonUtf16::new(&units);
    let inputs: [partial_json_repair::AzaJsonInput<'_>; 3] =
        [lone.into(), lone.as_bytes().into(), (&utf16).into()];
    for input in inputs {
        assert_eq!(
            canonical_of(&parser.parse(input).expect(lone).value),
            r#"{"a":"John Doe","b":"x\ny","c":"\ud800\t😀"}"#
        );
    }
    for text in [
        "\u{feff}{\"a\": [1,2",
        "[İ,ś,Ġ]",
        "[\u{2000}42\u{3000}]",
        "[abc\u{2000}]",
        "/* text */{\"😀\":1,\"😀\":2}",
    ] {
        let units: Vec<_> = text.encode_utf16().collect();
        let bytes = parser.parse(text).map(|read| read.value).expect(text);
        let units_utf16 = AzaJsonUtf16::new(&units);
        let native = parser
            .parse(&units_utf16)
            .map(|read| read.value)
            .expect(text);
        assert_eq!(canonical_of(&native), canonical_of(&bytes), "{text}");
    }
}

#[test]
fn lone_units_are_never_replaced() {
    let parser = AzaJsonParser::default();
    let source = [0x22, 0xd800, 0x61, 0xdc00, 0x22];
    let source_utf16 = AzaJsonUtf16::new(&source);
    let read = parser.parse(&source_utf16).expect("raw units");
    let AzaJson::String(value @ AzaJsonText::Wtf8(_)) = read.value.root() else {
        panic!("expected lossless string");
    };
    assert_eq!(value.code_units().collect::<Vec<_>>(), &source[1..4]);
    let source = [0x5b_u16, 0xd800, 0x5d];
    assert_eq!(
        canonical_of(
            &parser
                .parse(&AzaJsonUtf16::new(&source))
                .map(|read| read.value)
                .expect("bare lone unit")
        ),
        "[\"\\ud800\"]"
    );
}

#[test]
fn key_policies_and_selection_use_text_not_storage_encoding() {
    let parser = AzaJsonParser {
        on_dangerous_key: AzaJsonDangerousKeyPolicy::Drop,
        custom_dangerous_keys: vec!["😀".into()],
        skip: vec![
            vec![AzaJsonPathSegment::Key("skip".into())],
            vec![AzaJsonPathSegment::Key("𐐀".into())],
        ]
        .into(),
        ..AzaJsonParser::default()
    };
    let input: Vec<_> = "{__proto__:1,😀:2,skip:3,𐐀:5,keep:4}"
        .encode_utf16()
        .collect();
    assert_eq!(
        canonical_of(
            &parser
                .parse(&AzaJsonUtf16::new(&input))
                .expect("filtered object")
                .value
        ),
        "{\"keep\":4}"
    );
}

#[test]
fn configured_keys_preserve_lone_utf16_units() {
    let key = AzaJsonString::from(vec![0xd800]);
    let input = r#"{"\ud800":1,"keep":2}"#;

    let parser = AzaJsonParser::default()
        .select(vec![vec![AzaJsonPathSegment::Key(key.clone())]])
        .expect("lossless selector");
    let selected = parser.parse(input).expect("selected value");
    assert_eq!(selected.value.len(), 1);
    assert_eq!(canonical_of(&selected.value[0].path), r#"["\ud800"]"#);
    assert_eq!(canonical_of(&selected.value[0].value), "1");

    let required = AzaJsonParser {
        required_keys: vec![key.clone()],
        ..AzaJsonParser::default()
    };
    assert!(required.parse(input).is_ok(), "lossless root filter");

    let dangerous = AzaJsonParser {
        on_dangerous_key: AzaJsonDangerousKeyPolicy::Drop,
        custom_dangerous_keys: vec![key],
        ..AzaJsonParser::default()
    };
    assert_eq!(
        canonical_of(&dangerous.parse(input).expect("lossless key policy").value),
        r#"{"keep":2}"#
    );
}
