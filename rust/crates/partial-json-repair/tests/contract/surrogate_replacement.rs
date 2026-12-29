//! Host-string conversion must report lone surrogates without merging source keys.

#![cfg(feature = "serde")]

use partial_json_repair::AzaJson;

#[cfg(feature = "derive")]
#[test]
fn typed_projection_preserves_checked_surrogate_conversion() {
    #[derive(partial_json_repair::AzaJsonRecover, serde::Deserialize, Debug)]
    struct Reply {
        answer: String,
    }
    let parser = partial_json_repair::AzaJsonParser::default();
    let text = r#"{"answer":"a\ud800b"}"#;
    let units: Vec<_> = text.encode_utf16().collect();
    let utf16 = partial_json_repair::AzaJsonUtf16::new(&units);
    let inputs: [partial_json_repair::AzaJsonInput<'_>; 3] =
        [text.into(), text.as_bytes().into(), (&utf16).into()];
    for input in inputs {
        let done = parser
            .project::<Reply>(input)
            .expect("projection must keep the checked host-string conversion");
        assert_eq!(
            done.value.value.answer,
            format!("a{m}b", m = partial_json_repair_kernels::MALFORMED_CHAR)
        );
        assert_eq!(
            done.value.replaced,
            [vec![partial_json_repair::AzaJsonPathStep::Key(
                "answer".into()
            )]]
        );
        assert!(done.diagnostics.is_none());
    }
    let strict = partial_json_repair::AzaJsonParser {
        fail_fast: true,
        ..partial_json_repair::AzaJsonParser::default()
    };
    let Err(partial_json_repair::AzaJsonTypedFailure::Conversion { recovered, .. }) =
        strict.project::<Reply>(r#"{"answer":"a\ud800b"}"#)
    else {
        panic!("strict conversion must refuse the unrepresentable string");
    };
    assert_eq!(
        recovered,
        parser
            .parse(r#"{"answer":"a\ud800b"}"#)
            .expect("source")
            .value
    );
}

#[cfg(feature = "derive")]
#[test]
fn typed_projection_keeps_source_keys_when_replacement_would_merge_them() {
    #[derive(partial_json_repair::AzaJsonRecover, serde::Deserialize, Debug)]
    struct Reply {
        data: std::collections::BTreeMap<String, String>,
    }
    let parser = partial_json_repair::AzaJsonParser::default();
    let clean = parser
        .project::<Reply>(r#"{"data":{"a":"b"}}"#)
        .expect("map");
    assert_eq!(
        clean.value.value.data.get("a").map(String::as_str),
        Some("b")
    );
    assert!(clean.value.replaced.is_empty());
    let input = r#"{"data":{"\ud800":"first","\ud801":"second"}}"#;
    let Err(partial_json_repair::AzaJsonTypedFailure::Conversion { recovered, .. }) =
        parser.project::<Reply>(input)
    else {
        panic!("distinct source keys must not merge during host conversion");
    };
    assert_eq!(recovered, parser.parse(input).expect("source").value);
}

/// Lone surrogates become `MALFORMED_BYTE` only on request, and never merge two keys.
#[test]
fn lone_surrogates_are_replaced_only_on_request() {
    for (text, expected) in [
        (r#""a\ud800b""#, "a?b"),
        (r#""\udc00""#, "?"),
        (r#""😀""#, "\u{1f600}"),
        (r#""\ud800😀""#, "?\u{1f600}"),
        (r#""\udc00\udfff""#, "??"),
        (r#""\\ud800""#, "\\ud800"),
        (r#""\\\ud800""#, "\\?"),
        (r#""\ud800\n""#, "?\n"),
    ] {
        let value = partial_json_repair::parse(text).expect("string").value;
        let replaced = value.replace_lone_surrogates().expect("no keys");
        assert_eq!(
            replaced.deserialize::<String>().expect("text").value,
            expected,
            "{text}"
        );
    }
    let lossless = partial_json_repair::parse(r#"{"\ud800":1,"\ud801":2}"#)
        .expect("object")
        .value;
    let collision = lossless
        .clone()
        .replace_lone_surrogates()
        .expect_err("both keys would read as `MALFORMED_BYTE`");
    assert_ne!(collision.first, collision.second);
    assert!(matches!(lossless.root(), AzaJson::Object(_)));
}

#[test]
fn a_surrogate_nobody_asked_for_replaces_and_refuses_nothing() {
    #[derive(Debug, PartialEq, serde::Deserialize)]
    struct Named {
        name: String,
    }
    let text = r#"{"note":"\ud83d","more":[{"\udc00":1}],"name":"Ada"}"#;
    let ada = Named { name: "Ada".into() };
    for text in [text.to_string(), text.replace("\"name\"", ",\"name\"")] {
        let value = partial_json_repair::parse(text.as_str()).unwrap().value;
        let converted = value.root().deserialize::<Named>().unwrap();
        assert_eq!((&converted.value, converted.replaced.len()), (&ada, 0));
        assert_eq!(
            <Named as serde::Deserialize>::deserialize(value.root()).unwrap(),
            ada
        );
    }
}
