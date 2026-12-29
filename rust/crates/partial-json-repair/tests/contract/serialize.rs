//! `to_string` and friends must write what serde_json writes, so swapping the import changes no
//! byte a caller stores or sends. Floats are the one spelling that differs (this crate prints
//! JavaScript's `String(number)`, serde_json prints ryu's), so they are checked by value instead.
#![cfg(feature = "serde")]

use std::collections::BTreeMap;

use serde::Serialize;

#[derive(Serialize)]
enum Shape {
    Unit,
    Newtype(u8),
    Tuple(i32, bool),
    Struct {
        name: String,
        tags: Vec<&'static str>,
    },
}

#[derive(Serialize)]
struct Record {
    id: u64,
    big: i128,
    text: &'static str,
    missing: Option<u8>,
    present: Option<&'static str>,
    shapes: Vec<Shape>,
    by_number: BTreeMap<u32, bool>,
    empty_list: Vec<u8>,
    empty_map: BTreeMap<String, u8>,
    pair: (char, ()),
    #[serde(with = "serde_bytes_as_seq")]
    bytes: Vec<u8>,
}

mod serde_bytes_as_seq {
    pub fn serialize<S: serde::Serializer>(bytes: &[u8], s: S) -> Result<S::Ok, S::Error> {
        s.serialize_bytes(bytes)
    }
}

fn record() -> Record {
    Record {
        id: u64::MAX,
        big: -170_141_183_460_469_231_731_687_303_715_884_105_728,
        text: "quote \" backslash \\ newline \n tab \t bell \u{7} nul \u{0} don't é 😀 \u{1f}",
        missing: None,
        present: Some("x"),
        shapes: vec![
            Shape::Unit,
            Shape::Newtype(7),
            Shape::Tuple(-1, true),
            Shape::Struct {
                name: "n".into(),
                tags: vec!["a", "b"],
            },
            Shape::Struct {
                name: String::new(),
                tags: vec![],
            },
        ],
        by_number: BTreeMap::from([(1, true), (20, false)]),
        empty_list: vec![],
        empty_map: BTreeMap::new(),
        pair: ('\'', ()),
        bytes: vec![0, 255],
    }
}

#[test]
fn compact_and_pretty_text_match_serde_json() {
    let value = record();
    assert_eq!(
        partial_json_repair::to_string(&value).unwrap(),
        serde_json::to_string(&value).unwrap()
    );
    assert_eq!(
        partial_json_repair::to_string_pretty(&value).unwrap(),
        serde_json::to_string_pretty(&value).unwrap()
    );
    assert_eq!(
        partial_json_repair::to_vec(&value).unwrap(),
        serde_json::to_vec(&value).unwrap()
    );
}

#[test]
fn floats_read_back_to_the_same_value() {
    for value in [
        0.0,
        -0.0,
        1.5,
        -2.25e-300,
        1e21,
        1e-7,
        123_456_789.125,
        f64::MAX,
        f64::MIN_POSITIVE,
    ] {
        let text = partial_json_repair::to_string(&value).unwrap();
        // `str::parse` rounds correctly; serde_json's reader can miss by an ulp without its
        // `float_roundtrip` feature, which would blame the writer for the reader.
        let back: f64 = text.parse().unwrap();
        assert_eq!(back.to_bits(), value.to_bits(), "{value} wrote {text}");
    }
    assert_eq!(partial_json_repair::to_string(&f64::NAN).unwrap(), "null");
    // JavaScript's spelling drops the sign of zero and the float type of whole numbers; reading the
    // text back must give a float with the same sign.
    assert_eq!(partial_json_repair::to_string(&-0.0f64).unwrap(), "-0.0");
    assert_eq!(partial_json_repair::to_string(&97.0f64).unwrap(), "97.0");
    let back: serde_json::Value =
        serde_json::from_str(&partial_json_repair::to_string(&[97.0f64]).unwrap()).unwrap();
    assert!(back[0].is_f64(), "a whole float must read back as a float");
}

#[test]
fn recovered_whole_numbers_write_as_integers_past_2_pow_53() {
    // A recovered number is a double; a whole one past 2^53 (a 64-bit id) is still written as the
    // integer it exactly is, never with a float's `.0`.
    for (source, written) in [
        ("[505874728897085440]", "[505874728897085440]"),
        ("[-505874728897085440]", "[-505874728897085440]"),
        ("[18446744073709549568]", "[18446744073709549568]"),
        ("[7577]", "[7577]"),
        ("[1e300]", "[1e300]"),
    ] {
        let parsed = partial_json_repair::parse(source).ok().unwrap().value;
        assert_eq!(
            partial_json_repair::to_string(&parsed).unwrap(),
            written,
            "{source}"
        );
    }
}

#[test]
fn appending_reuses_the_callers_buffer() {
    let mut out = String::with_capacity(64);
    let capacity = out.capacity();
    partial_json_repair::to_string_into(&[1, 2], &mut out).unwrap();
    out.clear();
    partial_json_repair::to_string_into(&"ab", &mut out).unwrap();
    assert_eq!(out, "\"ab\"");
    assert_eq!(
        out.capacity(),
        capacity,
        "no reallocation for a value that fits"
    );
}

#[test]
fn non_string_keys_are_refused_with_a_reason() {
    let map = BTreeMap::from([(vec![1], 1)]);
    let error = partial_json_repair::to_string(&map).unwrap_err();
    assert!(error.to_string().contains("key must be"), "{error}");
}

/// Recovered values serialise through serde: exact numbers keep every digit in this crate's
/// writer, and reach other serializers as a string rather than a rounded double.
#[test]
fn recovered_values_serialize_without_rounding() {
    let source = r#"{"n":123456789012345678901,"s":"a\"b","l":[1.5,true,null,7577,0,-0.0]}"#;
    let document = partial_json_repair::parse(source).unwrap().value;
    assert_eq!(partial_json_repair::to_string(&document).unwrap(), source);
    assert_eq!(
        serde_json::to_string(&document).unwrap(),
        r#"{"n":"123456789012345678901","s":"a\"b","l":[1.5,true,null,7577,0,-0.0]}"#
    );
}

/// `to_value` builds the same document parsing the written text would, with no text between:
/// every serde shape, integer keys as text, and integers past 2^53 kept exact.
#[test]
fn to_value_equals_parsing_the_written_text() {
    let value = record();
    let built = partial_json_repair::to_value(&value).unwrap();
    let text = partial_json_repair::to_string(&value).unwrap();
    let parsed = partial_json_repair::parse(text.as_str()).unwrap().value;
    assert_eq!(
        partial_json_repair::canonical_of(&built),
        partial_json_repair::canonical_of(&parsed)
    );
    let big = partial_json_repair::to_value(&u64::MAX).unwrap();
    assert_eq!(
        partial_json_repair::to_string(&big).unwrap(),
        u64::MAX.to_string()
    );
}

#[test]
fn another_format_converts_into_a_document() {
    // serde_json's reader and its `Value` both describe themselves, so either becomes a Document
    // equal to parsing the same text, big integers past 2^53 included.
    let text = r#"{"a":[1,-2,2.5,true,null,"s"],"big":18446744073709551615,"o":{},"e":[]}"#;
    let parsed = partial_json_repair::AzaJsonParser::default()
        .parse(text)
        .expect("valid")
        .value;
    let expected = partial_json_repair::canonical_of(&parsed.root());
    let from_reader: partial_json_repair::AzaJsonDocument<'static> =
        serde_json::from_str(text).expect("converts");
    assert_eq!(
        partial_json_repair::canonical_of(&from_reader.root()),
        expected
    );
    let value: serde_json::Value = serde_json::from_str(text).expect("value");
    let from_value: partial_json_repair::AzaJsonDocument<'static> =
        serde::Deserialize::deserialize(value).expect("converts");
    assert_eq!(
        partial_json_repair::canonical_of(&from_value.root()),
        expected
    );
}

#[test]
fn a_raw_field_keeps_its_value_as_text() {
    #[derive(serde::Deserialize, serde::Serialize)]
    struct Envelope {
        kind: String,
        body: partial_json_repair::AzaJsonRaw<'static>,
    }
    let text = r#"{"kind":"k","body":{"a":[1,2.5,"x"],"big":18446744073709551615}}"#;
    let ours: Envelope = partial_json_repair::from_str(text).expect("decodes");
    assert_eq!(
        ours.body.text(),
        r#"{"a":[1,2.5,"x"],"big":18446744073709551615}"#
    );
    let theirs: Envelope = serde_json::from_str(text).expect("decodes through serde_json");
    assert_eq!(theirs.body, ours.body);
    let body = ours.body.parse().expect("its own text parses");
    assert_eq!(
        partial_json_repair::canonical_of(&body.root().pointer("/a/2").expect("x")),
        r#""x""#
    );
    // Written back, the field is the value itself, in this writer and in serde_json alike.
    assert_eq!(partial_json_repair::to_string(&ours).expect("writes"), text);
    // serde_json sees an exact number as a string, as for any exact number (`to_value` docs).
    assert_eq!(
        serde_json::to_string(&ours).expect("writes"),
        text.replace("18446744073709551615", "\"18446744073709551615\"")
    );
}

/// Integers are written with the digits `format!` gives, at every digit-count edge, on both the
/// u64 fast path and the wider u128 one.
#[test]
fn integers_write_their_decimal_digits_at_every_width() {
    let mut cases: Vec<i128> = (0..1000).collect();
    let mut power: u128 = 1;
    while power <= u128::MAX / 10 {
        for value in [power - 1, power, power + 1, power * 9 + 99] {
            cases.push(i128::try_from(value).unwrap_or(i128::MAX));
        }
        power *= 10;
    }
    cases.extend([
        i128::from(u64::MAX),
        i128::from(u64::MAX) + 1,
        i128::from(i64::MIN),
        i128::MAX,
        i128::MIN,
    ]);
    for value in cases {
        for value in [value, value.saturating_neg()] {
            assert_eq!(
                partial_json_repair::to_string(&value).expect("writes"),
                value.to_string(),
                "{value}"
            );
        }
    }
    assert_eq!(
        partial_json_repair::to_string(&u128::MAX).expect("writes"),
        u128::MAX.to_string()
    );
}

/// Sorted documents write what `serde_json`'s ordered map writes, at every depth, whether the
/// document was read, shared, damaged or built.
#[test]
fn sorted_keys_write_as_an_ordered_map_does() {
    let text = r#"{"b":[{"z":1,"a":[],"m":{"y":null,"é":true,"x":"s"}},3,[{"k":2,"j":{}}]],"":0,"a":{"c":1,"b":[1,2,3]}}"#;
    fn ordered(value: &serde_json::Value) -> String {
        match value {
            serde_json::Value::Object(members) => {
                let members: std::collections::BTreeMap<_, _> = members.iter().collect();
                let member = |(key, value): (&&String, &&serde_json::Value)| {
                    format!(
                        "{}:{}",
                        serde_json::Value::from(key.as_str()),
                        ordered(value)
                    )
                };
                format!(
                    "{{{}}}",
                    members.iter().map(member).collect::<Vec<_>>().join(",")
                )
            }
            serde_json::Value::Array(items) => {
                format!(
                    "[{}]",
                    items.iter().map(ordered).collect::<Vec<_>>().join(",")
                )
            }
            leaf => leaf.to_string(),
        }
    }
    let want = ordered(&serde_json::from_str(text).expect("clean"));
    let read = partial_json_repair::parse(text).expect("a value").value;
    let shared = read.clone();
    let built = partial_json_repair::to_value(&read).expect("builds");
    let damaged = partial_json_repair::parse(text.replace('"', "'").as_str())
        .expect("a value")
        .value
        .into_owned();
    for document in [read, built, damaged] {
        let sorted = document.with_sorted_keys();
        assert_eq!(
            partial_json_repair::to_string(&sorted).expect("writes"),
            want
        );
    }
    assert_eq!(
        partial_json_repair::to_string(&shared).expect("writes"),
        text
    );
}
