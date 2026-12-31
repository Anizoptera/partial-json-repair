//! Domain tables preserve explicit scalar replacements and reject premature interpretations.

use partial_json_repair::AzaJsonDocument;
use partial_json_repair::{
    AzaJson, AzaJsonNormalizationChangeKind as Change, AzaJsonNormalizationConversion as Convert,
    AzaJsonNormalizationConversionFailure as Failure, AzaJsonNormalizationKind as Kind,
    AzaJsonNormalizationLiteral as Literal, AzaJsonNormalizationLookup as Lookup,
    AzaJsonNormalizationRule as Rule, AzaJsonNormalizationState as State, AzaJsonNumber as Number,
    AzaJsonString, normalize, parse,
};

#[test]
fn lookup_keeps_falsy_exact_and_utf16_literals_as_actual_values() {
    let values: [(&str, Literal<'_>); 5] = [
        ("false", false.into()),
        ("zero", 0.into()),
        ("empty", "".into()),
        ("null", Literal::Null),
        ("exact", Number::Exact("9007199254740993".into()).into()),
    ];
    let lookup = Lookup::new(values);
    let rule = Rule {
        kind: Kind::Convert(&[Convert::Lookup(&lookup)]),
        ..Rule::default()
    };
    for (key, expected) in [
        ("false", "false"),
        ("zero", "0"),
        ("empty", r#""""#),
        ("null", "null"),
        ("exact", "9007199254740993"),
    ] {
        let source = AzaJson::String(key.into());
        let output = normalize(&rule, source);
        assert_eq!(
            output.value.as_ref().map(AzaJsonDocument::root),
            Some(parse(expected).expect("expected scalar").value.root())
        );
        assert!(output.pending.is_empty());
    }
    let lookup = Lookup::new([(AzaJsonString::from(vec![0xd800]), "lone")]);
    let rule = Rule {
        kind: Kind::Convert(&[Convert::Lookup(&lookup)]),
        ..Rule::default()
    };
    let source = AzaJsonString::from(vec![0xd800]);
    let source = AzaJson::String(source.lend());
    assert_eq!(
        normalize(&rule, source)
            .value
            .as_ref()
            .map(AzaJsonDocument::root),
        Some(AzaJson::String("lone".into()))
    );
}

#[test]
fn lookup_waits_for_tokens_and_failed_cleanup_keeps_the_original_source() {
    let lookup = Lookup::new([("start", "go"), ("start", "ready")]);
    let steps = [Convert::Trim, Convert::Lowercase, Convert::Lookup(&lookup)];
    let rule = Rule {
        kind: Kind::Convert(&steps),
        ..Rule::default()
    };
    let source = parse("\"sta").expect("unfinished domain name");
    let output = normalize(&rule, &source);
    assert!(output.value.is_none());
    assert!(
        output
            .pending
            .iter()
            .any(|entry| entry.path.is_empty() && entry.state == State::Withheld)
    );
    let source = AzaJson::String(" START ".into());
    assert_eq!(
        normalize(&rule, source)
            .value
            .as_ref()
            .map(AzaJsonDocument::root),
        Some(AzaJson::String("ready".into()))
    );
    let source = AzaJson::String(" UNKNOWN ".into());
    let output = normalize(&rule, source);
    assert_eq!(
        output.value.as_ref().map(AzaJsonDocument::root),
        Some(source)
    );
    assert!(
        output
            .changes
            .iter()
            .any(|entry| entry.kind == Change::ConversionFailed(Failure::UnmappedValue))
    );
    let empty: [(&str, &str); 0] = [];
    let lookup = Lookup::new(empty);
    let rule = Rule {
        kind: Kind::Convert(&[Convert::Lookup(&lookup)]),
        ..Rule::default()
    };
    let output = normalize(&rule, source);
    assert_eq!(
        output.value.as_ref().map(AzaJsonDocument::root),
        Some(source)
    );
    assert!(
        output
            .changes
            .iter()
            .any(|entry| entry.kind == Change::ConversionFailed(Failure::UnmappedValue))
    );
}

#[test]
fn lookup_accepts_independent_key_and_value_owners_without_lending_output() {
    let source = AzaJson::String("custom".into());
    let output = {
        let key = String::from("custom");
        let value = String::from("kept");
        let lookup = Lookup::new([(key, value.as_str())]);
        let rule = Rule {
            kind: Kind::Convert(&[Convert::Lookup(&lookup)]),
            ..Rule::default()
        };
        normalize(&rule, source)
    };
    assert_eq!(
        output.value.as_ref().map(AzaJsonDocument::root),
        Some(AzaJson::String("kept".into()))
    );
    let lookup = Lookup::new([("custom", String::from("owned"))]);
    let rule = Rule {
        kind: Kind::Convert(&[Convert::Lookup(&lookup)]),
        ..Rule::default()
    };
    assert_eq!(
        normalize(&rule, source)
            .value
            .as_ref()
            .map(AzaJsonDocument::root),
        Some(AzaJson::String("owned".into()))
    );
}
