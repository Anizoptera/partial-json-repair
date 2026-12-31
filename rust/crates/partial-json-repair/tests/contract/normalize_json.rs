//! Encoded fields retain decoded token eligibility and typed failures through composition.

use partial_json_repair::AzaJsonDocument;
use partial_json_repair::{
    AzaJson, AzaJsonNormalizationChangeKind as Change, AzaJsonNormalizationConversion as Convert,
    AzaJsonNormalizationConversionFailure as Failure, AzaJsonNormalizationField as Field,
    AzaJsonNormalizationKind as Kind, AzaJsonNormalizationRule as Rule,
    AzaJsonNormalizationState as State, AzaJsonNumber as Number, AzaJsonParseFailure,
    AzaJsonStreamParser, AzaJsonString, JSON, normalize, parse,
};

fn decoded() -> Rule<'static> {
    Rule {
        kind: Kind::Convert(&[JSON]),
        ..Rule::default()
    }
}

#[test]
fn encoded_live_prefixes_never_publish_provisional_decoded_numbers() {
    let number = Rule {
        kind: Kind::Convert(&[Convert::Number]),
        ..Rule::default()
    };
    let fields = [
        Field {
            name: "count".into(),
            rule: &number,
        },
        Field {
            name: "text".into(),
            rule: &Rule::default(),
        },
    ];
    let mapped = Rule {
        kind: Kind::Fields(&fields),
        ..Rule::default()
    };
    let text = r#""{\"count\":123,\"text\":\"hello\"}""#;
    for end in 1..=text.len() {
        for bytes in [false, true] {
            for split in 0..=end {
                let mut stream = AzaJsonStreamParser::default().viewed();
                if bytes {
                    stream.feed(&text.as_bytes()[..split]).for_each(drop);
                    stream.feed(&text.as_bytes()[split..end]).for_each(drop);
                } else {
                    stream.feed(&text[..split]).for_each(drop);
                    stream.feed(&text[split..end]).for_each(drop);
                }
                let Some(reading) = stream
                    .view()
                    .expect("outer prefix")
                    .map(|view| view.detach())
                else {
                    continue;
                };
                let value = normalize(&decoded(), &reading);
                let output = normalize(&mapped, &value);
                if let Some(AzaJson::Object(object)) =
                    output.value.as_ref().map(AzaJsonDocument::root)
                    && let Some(value) = object.get("count")
                {
                    assert_eq!(
                        value,
                        AzaJson::Number(Number::Double(123.0)),
                        "prefix {end}, bytes {bytes}"
                    );
                }
                if end == text.len() {
                    assert_eq!(
                        output.value.as_ref().map(AzaJsonDocument::root),
                        Some(
                            parse(r#"{"count":123,"text":"hello"}"#)
                                .expect("expected")
                                .value
                                .root()
                        )
                    );
                    assert!(output.pending.is_empty());
                }
            }
        }
    }
}

#[test]
fn decoded_completion_controls_later_conversion_and_preserves_utf16() {
    let number = Rule {
        kind: Kind::Convert(&[JSON, Convert::Number]),
        ..Rule::default()
    };
    for text in ["\"12", "\"\\\"12"] {
        let source = parse(text).expect("outer partial text");
        let result = normalize(&number, &source);
        assert!(result.value.is_none(), "{text:?}: {result:?}");
        assert!(
            result
                .pending
                .iter()
                .any(|entry| entry.path.is_empty() && entry.state == State::Withheld)
        );
    }
    assert_eq!(
        normalize(&number, AzaJson::String("123".into()))
            .value
            .as_ref()
            .map(AzaJsonDocument::root),
        Some(AzaJson::Number(Number::Double(123.0)))
    );
    let text: Vec<u16> = "\"\\ud800\"".encode_utf16().collect();
    let output = normalize(
        &decoded(),
        AzaJson::String(AzaJsonString::from(text).lend()),
    );
    assert_eq!(
        output.value.as_ref().map(AzaJsonDocument::root),
        Some(AzaJson::String(AzaJsonString::from(vec![0xd800]).lend()))
    );
    let raw = parse("[1,2").expect("open array");
    let mean = Rule {
        kind: Kind::Convert(&[JSON, Convert::Mean]),
        ..Rule::default()
    };
    assert!(normalize(&mean, &raw).value.is_none());
}

#[test]
fn decoded_failure_retains_original_cause_without_duplicating_its_recovery() {
    let text = "```json\nnot-json\n```";
    let expected = parse(text).expect_err("unquoted root refused");
    let mut recovered = None;
    let cause = expected.failure.into_owned().map_recovered(|value| {
        recovered = Some(value);
    });
    let result = normalize(&decoded(), AzaJson::String(text.into()));
    assert_eq!(result.value, recovered);
    assert_ne!(
        result.value.as_ref().map(AzaJsonDocument::root),
        Some(AzaJson::String(text.into()))
    );
    assert!(result.changes.iter().any(|change| {
        change
            .json
            .as_deref()
            .is_some_and(|reports| reports.last() == Some(&Err(cause.clone())))
    }));
    let source = AzaJson::String("no candidate here".into());
    let output = normalize(&decoded(), source);
    assert_eq!(
        output.value.as_ref().map(AzaJsonDocument::root),
        Some(source)
    );
    let change = output
        .changes
        .iter()
        .find(|change| change.kind == Change::ConversionFailed(Failure::Json))
        .expect("typed decode failure");
    assert!(matches!(
        change.json.as_deref().and_then(|reports| reports.last()),
        Some(Err(
            AzaJsonParseFailure::NoJsonFound | AzaJsonParseFailure::PolicyRefused { .. }
        ))
    ));
    let source = AzaJson::String(r#"{"n":"x"}"#.into());
    let rule = Rule {
        kind: Kind::Convert(&[JSON, Convert::Number]),
        ..Rule::default()
    };
    assert_eq!(
        normalize(&rule, source)
            .value
            .as_ref()
            .map(AzaJsonDocument::root),
        Some(source)
    );
}

#[test]
fn collected_json_remaps_inner_completion_instead_of_contributor_indexes() {
    let empty = "".into();
    let source = parse(r#"["{\"text\":\"grow"]"#).expect("encoded contributor");
    let rules = [Rule {
        from: Some(
            &[partial_json_repair::AzaJsonNormalizationSource::Current(&[
                partial_json_repair::AzaJsonPathStep::Index(0),
            ])],
        ),
        ..Rule::default()
    }];
    let steps = [Convert::Join(&empty), JSON, Convert::Entries];
    let rule = Rule {
        kind: Kind::Collect {
            rules: &rules,
            convert: &steps,
        },
        ..Rule::default()
    };
    let output = normalize(&rule, &source);
    let expected = parse(r#"[["text","grow"]]"#).expect("entries").value;
    assert_eq!(
        output.value.as_ref().map(AzaJsonDocument::root),
        Some(expected.root())
    );
    assert!(output.pending.iter().any(|entry| entry.path
        == [
            partial_json_repair::AzaJsonPathStep::Index(0),
            partial_json_repair::AzaJsonPathStep::Index(1)
        ]));
}
