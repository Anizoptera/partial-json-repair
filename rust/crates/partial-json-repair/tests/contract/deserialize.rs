//! What survives the trip from a damaged document into an application type, and what refuses to.
//!
//! Every case here is a number or a string the OBVIOUS implementation gets wrong. Deserializing a
//! `AzaJson` is mostly mechanical; the defects all live in the handful of places where JSON's value
//! domain and Rust's do not line up, so those are what these tests attack. A round trip through
//! `serde_json` would fail most of them, which is the reason this module exists at all.

#![cfg(feature = "serde")]

use partial_json_repair::{AzaJson, AzaJsonDocument, AzaJsonParser, AzaJsonString};
use serde::Deserialize;

#[test]
fn typed_calls_borrow_unchanged_source_after_the_parser_is_dropped() {
    #[derive(Debug, Deserialize)]
    struct Borrowed<'a> {
        text: &'a str,
        #[serde(borrow)]
        list: Vec<&'a str>,
    }
    let input = String::from(r#"{"text":"source","list":["item"]}"#);
    let converted = {
        let parser = AzaJsonParser::default();
        parser
            .parse_typed::<Borrowed<'_>>(input.as_str())
            .unwrap()
            .value
    };
    assert_eq!(converted.value.text, "source");
    assert_eq!(converted.value.list, ["item"]);
    assert_eq!(
        converted.value.text.as_ptr(),
        input[input.find("source").unwrap()..].as_ptr()
    );
    let fields = partial_json_repair::from_slice::<std::collections::BTreeMap<&str, &str>>(
        b"{\"key\":\"value\"}",
    )
    .unwrap();
    assert_eq!(fields["key"], "value");
    assert_eq!(
        partial_json_repair::parse_typed::<String>("1e400")
            .unwrap()
            .value
            .value,
        "1e400"
    );
}

#[test]
fn typed_borrows_refuse_temporary_decoding_but_dynamic_values_can_lend_it() {
    let input = r#""line\nbreak""#;
    let failed = partial_json_repair::from_str::<&str>(input).unwrap_err();
    let partial_json_repair::AzaJsonTypedFailure::Conversion { recovered, .. } = failed else {
        panic!("a decoded field needs an owning target")
    };
    assert_eq!(
        recovered.deserialize::<&str>().unwrap().value,
        "line\nbreak"
    );
    assert_eq!(
        partial_json_repair::from_str::<String>(input).unwrap(),
        "line\nbreak"
    );
}

#[test]
fn utf16_content_converts_without_replacing_surrogates() {
    let units: Vec<_> = "Ada😀".encode_utf16().collect();
    let value = AzaJson::String(AzaJsonString::from(units.as_slice()));
    assert_eq!(
        value
            .clone()
            .deserialize::<String>()
            .expect("valid UTF-16")
            .value,
        "Ada😀"
    );
    assert!(
        value.clone().deserialize::<&str>().is_err(),
        "UTF-16 cannot lend UTF-8 storage"
    );
    // Declared before the object that borrows it: values drop through an iterative `Drop`, so the
    // borrow must outlive them.
    let key: Vec<_> = "name".encode_utf16().collect();
    let object = AzaJsonDocument::object([(AzaJsonString::from(key.as_slice()), value)]);
    #[derive(Deserialize)]
    struct Named {
        name: String,
    }
    assert_eq!(
        object
            .deserialize::<Named>()
            .expect("UTF-16 key")
            .value
            .name,
        "Ada😀"
    );
}

/// An unpaired surrogate has no Rust string, so it becomes `MALFORMED_BYTE` and its path is listed; the
/// serde-native door refuses; two keys that become one fail rather than merge.
#[test]
fn unpaired_surrogates_are_replaced_and_listed() {
    fn units(text: &[u16]) -> AzaJsonString<'static> {
        AzaJsonString::from(text).into_owned()
    }
    let lone = AzaJson::String(units(&[0x61, 0xd800]));
    let converted = lone.clone().deserialize::<String>().expect("replaced");
    assert_eq!(
        converted.value,
        format!("a{m}", m = partial_json_repair_kernels::MALFORMED_CHAR)
    );
    assert_eq!(converted.replaced, vec![Vec::new()]);
    assert!(
        String::deserialize(lone.clone())
            .expect_err("strict door")
            .message
            .contains("unpaired surrogate")
    );

    let inner = AzaJsonDocument::object([(units(&[0xdc00]), AzaJson::Bool(true))]);
    let list = AzaJsonDocument::array([AzaJson::Null, lone.clone()]);
    let root = AzaJsonDocument::object([
        ("ok".into(), AzaJson::String("fine".into())),
        ("list".into(), list.root().clone()),
        ("map".into(), inner.root().clone()),
    ]);
    let converted = root
        .deserialize::<std::collections::BTreeMap<String, serde_json::Value>>()
        .expect("replaced");
    let key = |name: &'static str| partial_json_repair::AzaJsonPathStep::Key(name.into());
    assert_eq!(
        converted.replaced,
        vec![
            vec![key("list"), partial_json_repair::AzaJsonPathStep::Index(1)],
            vec![
                key("map"),
                partial_json_repair::AzaJsonPathStep::Key(units(&[0xdc00]))
            ],
        ]
    );
    assert_eq!(converted.value["map"]["?"], serde_json::Value::Bool(true));

    let clash = AzaJsonDocument::object([
        (units(&[0xd800]), AzaJson::Null),
        (units(&[0xd801]), AzaJson::Null),
    ]);
    let failure = clash
        .deserialize::<serde_json::Value>()
        .expect_err("two keys would merge");
    assert!(
        failure.message.contains("would merge"),
        "{}",
        failure.message
    );
}

/// Parses under the shipped defaults. Every case starts from real recovery, not a hand-built value:
/// a `AzaJson` assembled by the test could hold a shape the parser never produces.
///
/// A local parser on purpose: the value borrows only the input, so it outlives the parser that
/// made it. This stops compiling if an outcome ever borrows its parser again.
fn recover(input: &str) -> partial_json_repair::AzaJsonDocument<'_> {
    AzaJsonParser::default()
        .parse(input)
        .expect("input recovers")
        .value
}

#[derive(Debug, Deserialize, PartialEq)]
struct Record {
    name: String,
    tags: Vec<String>,
}

/// The product claim in one line: damaged text in, application type out.
#[test]
fn a_damaged_document_becomes_a_struct() {
    let value = recover("{'name': 'Ada', 'tags': ['x','y',],");
    let record: Record = value.deserialize().expect("fits the struct").value;
    assert_eq!(
        record,
        Record {
            name: "Ada".into(),
            tags: vec!["x".into(), "y".into()],
        }
    );
}

/// Integers arrive as doubles, and an integer field must still take them.
///
/// The naive implementation visits every number as `f64`; Serde's integer visitors refuse a float,
/// so `{"n":1}` would not fit `n: u32`. Nothing about the type system catches that.
#[test]
fn whole_doubles_reach_integer_fields() {
    #[derive(Deserialize)]
    struct AzaJsonCounts {
        small: u8,
        negative: i64,
        wide: f64,
    }
    let value = recover("{\"small\":7,\"negative\":-9007199254740993,\"wide\":1.5}");
    let counts: AzaJsonCounts = value.deserialize().expect("fits").value;
    assert_eq!(counts.small, 7);
    assert_eq!(counts.negative, -9_007_199_254_740_993);
    assert!((counts.wide - 1.5).abs() < f64::EPSILON);
}

/// A number too large for a double keeps every digit on the way into a wide integer.
///
/// `u64::MAX` is the sharp case: as a double it rounds to `2^64`, a different value, so recovery
/// keeps it exact — and this is where a re-parse through any `f64`-based reader loses it silently.
#[test]
fn exact_numbers_are_not_rounded_on_the_way_in() {
    #[derive(Deserialize)]
    struct Wide {
        max: u64,
        huge: i128,
    }
    let value = recover("{\"max\":18446744073709551615,\"huge\":123456789012345678901}");
    let wide: Wide = value.deserialize().expect("fits").value;
    assert_eq!(wide.max, u64::MAX);
    assert_eq!(wide.huge, 123_456_789_012_345_678_901);
}

/// `2^64` is exactly a double, so it stays one — and the bound that rejects it must be written from
/// the power of two, not from `u64::MAX`, which rounds UP to it. Written the wrong way the
/// saturating cast answers `u64::MAX` and the caller never learns the document said something else.
#[test]
fn a_double_past_the_integer_range_is_refused_not_saturated() {
    let value = recover("18446744073709551616");
    assert!(value.deserialize::<u64>().is_err());
    assert_eq!(
        value.deserialize::<f64>().expect("fits a double").value,
        2f64.powi(64)
    );
}

/// A magnitude no double can hold is never rounded to infinity. It reaches a text field intact, and
/// a float field is told it does not fit rather than handed `inf`.
#[test]
fn an_unrepresentable_magnitude_stays_text() {
    let value = recover("1e400");
    assert_eq!(
        value.deserialize::<String>().expect("fits a string").value,
        "1e400"
    );
    assert!(value.deserialize::<f64>().is_err());
}

/// `-0.0` is a distinction the parser preserves, so the integer shortcut must not swallow it.
#[test]
fn negative_zero_keeps_its_sign() {
    let zero: f64 = recover("-0").deserialize().expect("fits a double").value;
    assert!(zero.is_sign_negative(), "the sign was dropped");
}

/// From parsed input: `parse_typed` replaces and lists the path; every strict route refuses by
/// name — `fail_fast`, the serde_json-named calls, and the serde-native door.
#[test]
fn a_lone_surrogate_is_replaced_except_under_fail_fast() {
    #[derive(Debug, Deserialize, PartialEq)]
    struct Held {
        a: String,
    }
    let text = "{\"a\":\"\\ud800\"}";
    let converted = partial_json_repair::parse_typed::<Held>(text)
        .expect("replaced")
        .value;
    assert_eq!(
        converted.value.a,
        format!("{m}", m = partial_json_repair_kernels::MALFORMED_CHAR)
    );
    assert_eq!(
        converted.replaced,
        vec![vec![partial_json_repair::AzaJsonPathStep::Key("a".into())]]
    );
    let refused = |failure: partial_json_repair::AzaJsonTypedFailure<'_>| match failure {
        partial_json_repair::AzaJsonTypedFailure::Conversion { failure, .. } => {
            failure.message.contains("unpaired surrogate")
        }
        _ => false,
    };
    let strict = AzaJsonParser {
        fail_fast: true,
        ..AzaJsonParser::default()
    };
    assert!(refused(
        strict.parse_typed::<Held>(text).expect_err("fail_fast")
    ));
    // As `serde_json` refuses it: nothing here could tell the caller of a replacement.
    assert!(refused(
        partial_json_repair::from_str::<Held>(text).expect_err("strict door")
    ));
    let value = recover(text);
    assert!(
        Held::deserialize(value.root()).is_err(),
        "serde-native door"
    );
}

/// Rust strings cannot hold lone surrogates, so conversion must report replacements and preserve valid pairs.
#[test]
fn typed_surrogate_table_preserves_content_and_reports_replacement() {
    for (text, expected, replaced) in [
        (r#""a\ud800b""#, "a?b", true),
        (r#""\udc00""#, "?", true),
        (r#""\ud83d\ude00""#, "😀", false),
        (r#""\ud800\ud83d\ude00""#, "?😀", true),
        (r#""\udc00\udfff""#, "??", true),
        (r#""\\ud800""#, "\\ud800", false),
        (r#""\\\ud800""#, "\\?", true),
        (r#""\ud800\n""#, "?\n", true),
    ] {
        let converted = partial_json_repair::parse_typed::<String>(text)
            .expect("host string")
            .value;
        assert_eq!(converted.value, expected, "{text}");
        assert_eq!(
            converted.replaced,
            if replaced { vec![vec![]] } else { vec![] },
            "{text}"
        );
        let strict = partial_json_repair::from_str::<String>(text).ok();
        assert_eq!(strict.as_deref(), (!replaced).then_some(expected), "{text}");
    }
}

/// Replacing different lone surrogates with `MALFORMED_BYTE` must fail instead of merging their keys.
#[test]
fn typed_key_collision_keeps_both_source_members() {
    let text = r#"{"\ud800":1,"\ud801":2}"#;
    let failure =
        partial_json_repair::parse_typed::<serde_json::Value>(text).expect_err("collision");
    let partial_json_repair::AzaJsonTypedFailure::Conversion { recovered, .. } = failure else {
        panic!("expected conversion failure, got {failure:?}");
    };
    assert_eq!(recovered, recover(text));
}

/// `undefined` is absence, and only where absence has somewhere to go.
#[test]
fn undefined_is_none_and_nothing_else() {
    #[derive(Deserialize)]
    struct Maybe {
        a: Option<u32>,
        b: Option<u32>,
    }
    let value = recover("{\"a\":undefined,\"b\":null}");
    let maybe: Maybe = value.deserialize().expect("fits").value;
    assert_eq!(maybe.a, None);
    assert_eq!(maybe.b, None);
    assert!(recover("undefined").deserialize::<u32>().is_err());
}

/// Both externally tagged spellings, which is what a model imitating `serde_json` emits.
#[test]
fn enums_read_from_a_bare_tag_and_from_a_wrapper() {
    #[derive(Debug, Deserialize, PartialEq)]
    enum Status {
        Open,
        Failed(String),
    }
    assert_eq!(
        recover("[\"Open\", {\"Failed\": \"timeout\"}]")
            .deserialize::<Vec<Status>>()
            .expect("fits")
            .value,
        vec![Status::Open, Status::Failed("timeout".into())]
    );
}

/// A mismatch names WHERE it is. Serde carries no path, so without this a `missing field` on a
/// nested record says which field and never which record — useless on a recovered document, where
/// the caller's next question is always which part of the input was wrong.
#[test]
fn a_failure_names_the_member_that_holds_it() {
    #[derive(Debug, Deserialize)]
    #[allow(dead_code, reason = "the fields exist so the conversion is attempted")]
    struct Doc {
        items: Vec<Item>,
    }
    #[derive(Debug, Deserialize)]
    #[allow(dead_code, reason = "the fields exist so the conversion is attempted")]
    struct Item {
        n: u32,
    }
    let value = recover("{\"items\":[{\"n\":1},{\"n\":\"oops\"}]}");
    let failure = value
        .deserialize::<Doc>()
        .expect_err("the second item lies");
    assert_eq!(
        failure.to_string().split(" at ").last(),
        Some("[\"items\",1,\"n\"]")
    );
}

#[derive(Debug, Deserialize, PartialEq)]
struct Order {
    id: u32,
    note: String,
}

/// A finished model reply: JSON inside prose and a fence, with formatting damage, read by type.
#[test]
fn parse_typed_reads_a_reply_inside_prose() {
    let reply = "Sure! Here it is:\n```json\n{id: 7, 'note': \"two\nlines\",}\n```";
    let order: Order = partial_json_repair::parse_typed(reply)
        .expect("recoverable")
        .value
        .value;
    assert_eq!(
        order,
        Order {
            id: 7,
            note: "two\nlines".into()
        }
    );
    // The serde_json-named door neither repairs nor extracts from prose: the value comes back as
    // an error, at the first problem the strict scan meets.
    let refused = partial_json_repair::from_slice::<Order>(reply.as_bytes()).expect_err("prose");
    assert!(matches!(
        refused,
        partial_json_repair::AzaJsonTypedFailure::NotStrict {
            recovered: Some(_),
            ..
        }
    ));
}

/// A cut document never becomes a `T`: the prefix `"pa"` would read as the whole note.
#[test]
fn parse_typed_refuses_a_cut_and_keeps_the_prefix() {
    let failure =
        partial_json_repair::parse_typed::<Order>(r#"{"id":7,"note":"pa"#).expect_err("cut input");
    let partial_json_repair::AzaJsonTypedFailure::Cut { recovered, .. } = failure else {
        panic!("expected a cut, got {failure:?}");
    };
    let AzaJson::Object(object) = recovered.root() else {
        panic!("object prefix");
    };
    assert_eq!(object.get("note"), Some(AzaJson::String("pa".into())));
}

/// The serde_json-named doors accept only what serde_json would: anything repaired, extracted or
/// followed by more text is `NotStrict` with the recovered value, and the message names the door
/// that accepts it. Whitespace and a byte-order mark are JSON's own, never refused.
#[test]
fn strict_doors_refuse_repairs_and_extra_text_but_keep_the_value() {
    use partial_json_repair::{AzaJsonNotStrict, AzaJsonSwitchableRepair, AzaJsonTypedFailure};
    fn not_strict(text: &str) -> AzaJsonNotStrict<'_> {
        match partial_json_repair::from_str::<Order>(text) {
            Err(failure @ AzaJsonTypedFailure::NotStrict { .. }) => {
                assert!(failure.to_string().contains("parse_typed"), "{failure}");
                let AzaJsonTypedFailure::NotStrict { reason, recovered } = failure else {
                    unreachable!()
                };
                assert!(recovered.is_some(), "{text}");
                reason
            }
            other => panic!("{text}: {other:?}"),
        }
    }
    let AzaJsonNotStrict::Repair(cut) = not_strict(r#"{"id":7,"note":"pa"#) else {
        panic!("cut is a repair");
    };
    assert_eq!(cut.refused, Some(AzaJsonSwitchableRepair::UnclosedString));
    assert_eq!(
        cut.path,
        vec![partial_json_repair::AzaJsonPathStep::Key("note".into())]
    );
    assert!(matches!(
        not_strict(r#"{"id":7,"note":"x",}"#),
        AzaJsonNotStrict::Repair(_)
    ));
    for extra in [
        r#"{"id":7,"note":"x"} {"id":8,"note":"y"}"#,
        r#"Sure: {"id":7,"note":"x"}"#,
    ] {
        assert!(
            matches!(not_strict(extra), AzaJsonNotStrict::TextOutside(_)),
            "{extra}"
        );
    }
    let clean = Order {
        id: 7,
        note: "x".into(),
    };
    let text = "\u{feff} {\"id\":7,\"note\":\"x\"}\r\n";
    assert_eq!(
        partial_json_repair::from_str::<Order>(text).expect("bom and spaces"),
        clean
    );
    let mut wide = vec![0xff, 0xfe];
    wide.extend(r#" {"id":7,"note":"x"} "#.encode_utf16().flat_map(u16::to_le_bytes));
    assert_eq!(
        partial_json_repair::from_slice::<Order>(&wide).expect("declared utf-16"),
        clean
    );
}

/// A type mismatch names the path and hands back what the document said.
#[test]
fn conversion_failure_keeps_the_recovered_value() {
    let failure = partial_json_repair::from_str::<Order>(r#"{"id":"seven","note":"x"}"#)
        .expect_err("id is not a number");
    let partial_json_repair::AzaJsonTypedFailure::Conversion { failure, recovered } = failure
    else {
        panic!("expected a conversion failure, got {failure:?}");
    };
    assert_eq!(failure.to_string().rsplit(" at ").next(), Some(r#"["id"]"#));
    assert_eq!(recovered, recover(r#"{"id":"seven","note":"x"}"#));
}

#[cfg(feature = "std")]
#[test]
fn from_reader_reads_the_whole_source() {
    let order: Order =
        partial_json_repair::from_reader(&br#"{"id":1,"note":"r"}"#[..]).expect("clean");
    assert_eq!(order.id, 1);
}

#[cfg(all(feature = "std", unix))]
#[test]
fn typed_read_error_preserves_received_content() {
    use std::io::Read;

    // A native directory read fails after the byte reader has supplied an actual record prefix.
    let prefix = br#"{"id":7,"note":"prefix"#;
    let directory = std::fs::File::open(std::env::temp_dir()).expect("directory source");
    let source = prefix.as_slice().chain(directory);
    let failure =
        partial_json_repair::from_reader::<Order>(source).expect_err("native read failure");
    let recovered = match failure {
        partial_json_repair::AzaJsonTypedFailure::Io {
            cause, recovered, ..
        } => {
            assert_eq!(cause.kind(), std::io::ErrorKind::IsADirectory);
            recovered
        }
        other => panic!("source failure must remain an I/O error: {other:?}"),
    };
    let recovered = recovered.expect("the failed read must not discard received data");
    assert_eq!(recovered.value, recover(r#"{"id":7,"note":"prefix"#));
    let AzaJson::Object(value) = recovered.value.root() else {
        panic!("received object");
    };
    assert_eq!(value.get("note"), Some(AzaJson::String("prefix".into())));
    assert!(!recovered.completion.is_complete());
    assert_eq!(
        recovered
            .completion
            .cut
            .as_ref()
            .expect("unfinished string")
            .kind,
        partial_json_repair::AzaJsonCutKind::String
    );
}

#[cfg(all(feature = "std", unix))]
#[test]
fn typed_read_error_distinguishes_absence_from_a_completed_first_value() {
    use std::io::Read;

    for (prefix, present) in [
        ("", false),
        ("{\"id\":7,\"note\":\"done\"}\n{\"id\":9", true),
    ] {
        let directory = std::fs::File::open(std::env::temp_dir()).expect("directory source");
        let failure = partial_json_repair::from_reader::<Order>(prefix.as_bytes().chain(directory))
            .expect_err("even a completed value cannot hide the source error")
            .into_owned();
        let partial_json_repair::AzaJsonTypedFailure::Io {
            cause, recovered, ..
        } = failure
        else {
            panic!("original I/O cause");
        };
        assert_eq!(cause.kind(), std::io::ErrorKind::IsADirectory);
        assert_eq!(recovered.is_some(), present);
        if let Some(recovered) = recovered {
            assert_eq!(recovered.value, recover(r#"{"id":7,"note":"done"}"#));
            assert!(recovered.completion.is_complete());
        }
    }
}

#[cfg(all(feature = "std", unix, feature = "report"))]
#[test]
fn typed_record_read_error_keeps_the_unread_prefix_and_report() {
    use std::io::Read;

    let prefix = b"{\"id\":1,\"note\":\"done\"}\n{\"id\":2,'note':\"part";
    let directory = std::fs::File::open(std::env::temp_dir()).expect("directory source");
    let parser = AzaJsonParser {
        diagnostics: partial_json_repair::AzaJsonDiagnosticsMode::All,
        ..AzaJsonParser::default()
    };
    let mut records = parser.records::<Order, _>(prefix.as_slice().chain(directory));
    assert_eq!(
        records
            .next()
            .expect("completed record")
            .expect("typed")
            .converted
            .value
            .id,
        1
    );
    let failure = records
        .next()
        .expect("read failure")
        .expect_err("native I/O");
    let partial_json_repair::AzaJsonTypedFailure::Io {
        cause,
        recovered,
        diagnostics,
    } = failure
    else {
        panic!("source error must retain its classification");
    };
    assert_eq!(cause.kind(), std::io::ErrorKind::IsADirectory);
    let recovered = recovered.expect("undelivered second record");
    assert_eq!(recovered.value, recover(r#"{"id":2,"note":"part"#));
    assert!(!recovered.completion.is_complete());
    let quote = partial_json_repair::AzaJsonRepairKind::Switchable(
        partial_json_repair::AzaJsonSwitchableRepair::SingleQuote,
    );
    assert!(
        diagnostics
            .expect("requested report")
            .repairs
            .iter()
            .any(|repair| repair.kind == quote)
    );
    assert!(
        records.next().is_none(),
        "neither a delivered record nor the failure may repeat"
    );
}

/// `[10, 20]` for `{x, y}` would place values in fields the document never named.
#[test]
fn a_struct_refuses_the_array_form() {
    #[derive(Debug, Deserialize)]
    #[allow(dead_code)]
    struct Point {
        x: i32,
        y: i32,
    }
    assert!(partial_json_repair::from_str::<Point>("[10, 20]").is_err());
    assert!(partial_json_repair::from_str::<Point>(r#"{"x":10,"y":20}"#).is_ok());
}

/// Integer and bool keys read only their canonical spelling, so two JSON keys never merge.
#[test]
fn numeric_keys_need_the_canonical_spelling() {
    use std::collections::BTreeMap;
    let map: BTreeMap<u32, bool> =
        partial_json_repair::from_str(r#"{"1":true,"42":false}"#).expect("canonical keys");
    assert_eq!(map.get(&42), Some(&false));
    let flags: BTreeMap<bool, u8> =
        partial_json_repair::from_str(r#"{"true":1}"#).expect("canonical bool");
    assert_eq!(flags.get(&true), Some(&1));
    for key in ["042", "+42", "4.2e1", " 42"] {
        let text = format!(r#"{{"{key}":true}}"#);
        assert!(
            partial_json_repair::from_str::<BTreeMap<u32, bool>>(&text).is_err(),
            "{key} must not read as 42"
        );
    }
}

/// NDJSON read one byte per call: every record crosses read boundaries, offsets stay absolute,
/// and a bad record fails alone without ending the iteration.
#[cfg(feature = "std")]
#[test]
fn records_read_typed_values_with_offsets() {
    struct OneByte<'a>(&'a [u8]);
    impl std::io::Read for OneByte<'_> {
        fn read(&mut self, buf: &mut [u8]) -> std::io::Result<usize> {
            let Some((first, rest)) = self.0.split_first() else {
                return Ok(0);
            };
            buf[0] = *first;
            self.0 = rest;
            Ok(1)
        }
    }
    // Record 4 splits a raw 4-byte scalar and an escaped pair across reads; its lone surrogate
    // reaches the String as `MALFORMED_BYTE`.
    let text = "{\"id\":1,\"note\":\"a\"}\n{\"id\":\"x\",\"note\":\"b\"}\n{\"id\":4,\"note\":\"\u{1f600}\\ud83d\\ude00\\ud800\"}\n{\"id\":3,\"note\":\"c";
    let parser = partial_json_repair::AzaJsonParser::default();
    let items: Vec<_> = parser
        .records::<Order, _>(OneByte(text.as_bytes()))
        .collect();
    assert_eq!(items.len(), 4);
    assert_eq!(
        items[0]
            .as_ref()
            .map(|order| (order.converted.value.id, order.end))
            .ok(),
        Some((1, 19))
    );
    assert!(matches!(
        items[1],
        Err(partial_json_repair::AzaJsonTypedFailure::Conversion { .. })
    ));
    assert_eq!(
        items[2]
            .as_ref()
            .map(|order| {
                let order = &order.converted;
                (order.value.note.as_str(), order.replaced.len())
            })
            .ok(),
        Some(("😀😀?", 1))
    );
    assert!(matches!(
        items[3],
        Err(partial_json_repair::AzaJsonTypedFailure::Cut { .. })
    ));
}

/// Buffered serde shapes (flattened fields, untagged enums) keep the path down to the record. The
/// member step inside it is lost in serde itself: it re-reads its own `Content` buffer, which never
/// calls back into this deserializer. Ordinary fields keep the member step.
#[test]
fn buffered_shapes_keep_the_failure_path() {
    #[derive(Debug, Deserialize)]
    struct Inner {
        #[allow(dead_code)]
        n: u32,
    }
    #[derive(Debug, Deserialize)]
    struct Flat {
        #[allow(dead_code)]
        id: u32,
        #[serde(flatten)]
        #[allow(dead_code)]
        inner: Inner,
    }
    #[derive(Debug, Deserialize)]
    #[serde(untagged)]
    enum Either {
        #[allow(dead_code)]
        A { a: u32 },
        #[allow(dead_code)]
        B { b: u32 },
    }
    let flat = partial_json_repair::from_str::<Vec<Flat>>(r#"[{"id":1,"n":2},{"id":3,"n":"x"}]"#);
    let either = partial_json_repair::from_str::<Vec<Either>>(r#"[{"a":1},{"c":2}]"#);
    let nested = partial_json_repair::from_str::<Vec<Flat>>(r#"[{"id":"y","n":2}]"#);
    for (result, want) in [
        (format!("{:?}", flat.map(|_| ())), "[Index(1)]"),
        (format!("{:?}", either.map(|_| ())), "[Index(1)]"),
        (
            format!("{:?}", nested.map(|_| ())),
            "[Index(0), Key(Text(\"id\"))]",
        ),
    ] {
        assert!(result.contains(&format!("path: {want} }}")), "{result}");
    }
}
