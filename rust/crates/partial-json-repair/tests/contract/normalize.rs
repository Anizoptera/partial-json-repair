//! Exercise reusable mappings on real recovered values, including UTF-16 and unfinished input.

use partial_json_repair::AzaJsonDocument;
use partial_json_repair::{
    AzaJson, AzaJsonNormalizationField as Field, AzaJsonNormalizationKind as Kind,
    AzaJsonNormalizationRule as Rule, AzaJsonNormalizationSource as Source,
    AzaJsonNormalizationState as State, AzaJsonPathStep as Step, normalize, parse,
};

#[test]
fn aliases_merge_wrappers_and_preserve_undefined_and_empty_values() {
    let heading = [Step::Key("heading".into())];
    let title = Rule {
        from: Some(&[Source::Current(&heading)]),
        ..Rule::default()
    };
    let fields = [
        Field {
            name: "title".into(),
            rule: &title,
        },
        Field {
            name: "zero".into(),
            rule: &Rule::default(),
        },
        Field {
            name: "empty".into(),
            rule: &Rule::default(),
        },
        Field {
            name: "nil".into(),
            rule: &Rule::default(),
        },
        Field {
            name: "missing".into(),
            rule: &Rule::default(),
        },
    ];
    let payload = [Step::Key("payload".into())];
    let rule = Rule {
        from: Some(&[Source::Current(&payload), Source::Current(&[])]),
        kind: Kind::Fields(&fields),
    };
    let source =
        parse("{\"payload\":{\"heading\":\"Hello\",\"zero\":0,\"empty\":\"\"},\"nil\":null}")
            .expect("recover fixture");
    let output = normalize(&rule, &source);
    let AzaJson::Object(object) = output.value.as_ref().expect("present").root() else {
        panic!("object expected")
    };
    assert_eq!(object.get("title"), Some(AzaJson::String("Hello".into())));
    assert_eq!(
        object.get("zero"),
        parse("0").ok().as_ref().map(|item| item.value.root())
    );
    assert_eq!(object.get("empty"), Some(AzaJson::String("".into())));
    assert_eq!(object.get("nil"), Some(AzaJson::Null));
    assert!(object.get("missing").is_none());
    assert!(matches!(
        normalize(&Rule::default(), &AzaJson::Undefined)
            .value
            .as_ref()
            .map(AzaJsonDocument::root),
        Some(AzaJson::Undefined)
    ));
}

#[test]
fn canonical_completion_survives_renaming_absence_and_composition() {
    let text = [Step::Key("text".into())];
    let renamed = Rule {
        from: Some(&[Source::Current(&text)]),
        ..Rule::default()
    };
    let fields = [Field {
        name: "label".into(),
        rule: &renamed,
    }];
    let rule = Rule {
        kind: Kind::Fields(&fields),
        ..Rule::default()
    };
    // `tr`: a word still undecided at the cut (`tru` already reads as `true`, `scalars/literal.rs`).
    for source in ["{\"text\":\"grow", "{\"text\":12", "{\"text\":tr"] {
        let source = parse(source).expect("recover fixture");
        let output = normalize(&rule, &source);
        let composed = normalize(&Rule::default(), &output);
        let state = if source
            .completion
            .as_ref()
            .and_then(|item| item.cut.as_deref())
            .is_some_and(|cut| cut.kind == partial_json_repair::AzaJsonCutKind::String)
        {
            State::Open
        } else {
            State::Withheld
        };
        assert!(
            composed
                .pending
                .iter()
                .any(|item| item.path == [Step::Key("label".into())] && item.state == state)
        );
        assert_eq!(output.value, composed.value);
    }
}

#[test]
fn root_context_and_array_positions_survive_utf16_input() {
    let shared = [Step::Key("locale".into())];
    let shared = Rule {
        from: Some(&[Source::Root(&shared)]),
        ..Rule::default()
    };
    let fields = [
        Field {
            name: "locale".into(),
            rule: &shared,
        },
        Field {
            name: "text".into(),
            rule: &Rule::default(),
        },
    ];
    let item = Rule {
        kind: Kind::Fields(&fields),
        ..Rule::default()
    };
    let rows = [Step::Key("rows".into())];
    let rule = Rule {
        from: Some(&[Source::Current(&rows)]),
        kind: Kind::Items(&item),
    };
    let units: Vec<u16> = "{\"locale\":\"en\",\"rows\":[{\"text\":\"first\"},{\"text\":\"growing"
        .encode_utf16()
        .collect();
    let units_utf16 = partial_json_repair::AzaJsonUtf16::new(&units);
    let source = parse(&units_utf16).expect("UTF-16 fixture");
    let output = normalize(&rule, &source);
    let Some(AzaJson::Array(rows)) = output.value.as_ref().map(AzaJsonDocument::root) else {
        panic!("array expected")
    };
    assert_eq!(rows.len(), 2);
    for row in rows {
        let AzaJson::Object(row) = row else {
            panic!("object expected")
        };
        assert_eq!(row.get("locale"), Some(AzaJson::String("en".into())));
    }
    assert!(
        output
            .pending
            .iter()
            .any(|item| item.path == [Step::Index(1), Step::Key("text".into())])
    );
}

#[test]
fn deep_borrowed_rule_and_owned_output_have_no_recursive_lifetime_work() {
    // A self-linked rule is ordinary immutable data; input depth, not the host stack, ends it.
    static RULE: Rule<'static> = Rule {
        from: None,
        kind: Kind::Items(&RULE),
    };
    let mut nested = partial_json_repair::AzaJsonBuilder::default();
    for _ in 0..4000 {
        nested.open_array();
    }
    nested.value(AzaJson::Null);
    for _ in 0..4000 {
        nested.close();
    }
    let nested = nested.finish().expect("nested arrays");
    let source = nested.root().clone();
    let output = normalize(&RULE, &source);
    assert_eq!(
        output.value.as_ref().map(AzaJsonDocument::root),
        Some(source.clone())
    );
    drop(output);
    drop(source);
}

#[test]
fn missing_array_tokens_do_not_shift_positions_or_create_values() {
    let item = Rule::default();
    let rule = Rule {
        kind: Kind::Items(&item),
        ..Rule::default()
    };
    // `tr` is undecided at the cut, so it is withheld (`tru` would read as `true`).
    let source = parse("[null,false,tr").expect("recover fixture");
    let output = normalize(&rule, &source);
    let Some(AzaJson::Array(values)) = output.value.as_ref().map(AzaJsonDocument::root) else {
        panic!("array expected")
    };
    assert_eq!(values.len(), 2);
    assert_eq!(values.get(0), Some(AzaJson::Null));
    assert_eq!(values.get(1), Some(AzaJson::Bool(false)));
    assert!(
        output
            .pending
            .iter()
            .any(|item| item.path == [Step::Index(2)] && item.state == State::Withheld)
    );
    let source = parse("null").expect("recover fixture");
    let fields = Rule {
        kind: Kind::Fields(&[]),
        ..Rule::default()
    };
    assert!(matches!(
        normalize(&fields, &source)
            .value
            .as_ref()
            .map(AzaJsonDocument::root),
        Some(AzaJson::Null)
    ));
}

#[test]
fn replaced_field_rules_cannot_leave_stale_withheld_completion() {
    let partial = [Step::Key("partial".into())];
    let complete = [Step::Key("complete".into())];
    let partial = Rule {
        from: Some(&[Source::Current(&partial)]),
        ..Rule::default()
    };
    let complete = Rule {
        from: Some(&[Source::Current(&complete)]),
        ..Rule::default()
    };
    let fields = [
        Field {
            name: "value".into(),
            rule: &partial,
        },
        Field {
            name: "value".into(),
            rule: &complete,
        },
    ];
    let rule = Rule {
        kind: Kind::Fields(&fields),
        ..Rule::default()
    };
    let source = parse("{\"complete\":false,\"partial\":tru").expect("recover fixture");
    let output = normalize(&rule, &source);
    let Some(AzaJson::Object(value)) = output.value.as_ref().map(AzaJsonDocument::root) else {
        panic!("object expected")
    };
    assert_eq!(value.get("value"), Some(AzaJson::Bool(false)));
    assert!(
        !output
            .pending
            .iter()
            .any(|item| item.path == [Step::Key("value".into())])
    );
}

#[test]
fn cyclic_root_mapping_preserves_source_and_records_its_boundary() {
    use partial_json_repair::{AzaJsonNormalizationChangeKind as Change, AzaJsonString};
    use std::borrow::Cow;
    static FIELDS: [Field<'static>; 1] = [Field {
        name: AzaJsonString::Text(Cow::Borrowed("again")),
        rule: &RULE,
    }];
    static RULE: Rule<'static> = Rule {
        from: Some(&[Source::Root(&[])]),
        kind: Kind::Fields(&FIELDS),
    };
    let source = parse("{\"text\":\"received").expect("recover fixture");
    let output = normalize(&RULE, &source);
    assert!(
        output
            .changes
            .iter()
            .any(|item| item.kind == Change::RuleCycle)
    );
    let Some(AzaJson::Object(value)) = output.value.as_ref().map(AzaJsonDocument::root) else {
        panic!("object expected")
    };
    assert_eq!(value.get("again"), Some(source.value.root()));
    assert!(
        output
            .pending
            .iter()
            .any(|item| item.path == [Step::Key("again".into()), Step::Key("text".into())])
    );
}

#[test]
fn streamed_readings_normalize_directly_and_held_output_survives_correction() {
    let fields = [Field {
        name: "text".into(),
        rule: &Rule::default(),
    }];
    let rule = Rule {
        kind: Kind::Fields(&fields),
        ..Rule::default()
    };
    let mut stream = partial_json_repair::AzaJsonStreamParser::default().viewed();
    stream.feed("{\"text\":\"grow").for_each(drop);
    let held = normalize(
        &rule,
        &stream.view().expect("view").expect("prefix").detach(),
    );
    stream.feed("ing\",\"text\":\"replaced\"}").for_each(drop);
    let output = normalize(
        &rule,
        &stream.view().expect("view").expect("updated").detach(),
    );
    let Some(AzaJson::Object(held)) = held.value.as_ref().map(AzaJsonDocument::root) else {
        panic!("object expected")
    };
    let Some(AzaJson::Object(output)) = output.value.as_ref().map(AzaJsonDocument::root) else {
        panic!("object expected")
    };
    assert_eq!(held.get("text"), Some(AzaJson::String("grow".into())));
    assert_eq!(output.get("text"), Some(AzaJson::String("replaced".into())));
}

#[test]
fn provisional_numbers_are_withheld_and_do_not_hide_completed_aliases() {
    let partial = [Step::Key("partial".into())];
    let complete = [Step::Key("complete".into())];
    let alias = Rule {
        from: Some(&[Source::Current(&partial), Source::Current(&complete)]),
        ..Rule::default()
    };
    let fields = [
        Field {
            name: "partial".into(),
            rule: &Rule::default(),
        },
        Field {
            name: "selected".into(),
            rule: &alias,
        },
    ];
    let rule = Rule {
        kind: Kind::Fields(&fields),
        ..Rule::default()
    };
    let source = parse("{\"complete\":false,\"partial\":12").expect("recover fixture");
    let output = normalize(&rule, &source);
    let Some(AzaJson::Object(value)) = output.value.as_ref().map(AzaJsonDocument::root) else {
        panic!("object expected")
    };
    assert!(value.get("partial").is_none());
    assert_eq!(value.get("selected"), Some(AzaJson::Bool(false)));
    assert!(output.pending.iter().any(|item| item.path == [Step::Key("partial".into())] && item.state == State::Withheld));
}

#[test]
fn unrepresentable_pending_array_positions_do_not_panic_or_erase_other_values() {
    use partial_json_repair::{
        AzaJsonNormalizationChangeKind as Change, AzaJsonNormalizationPending as Pending,
        AzaJsonNormalizationReading as Reading,
    };
    let value_document = AzaJsonDocument::array([AzaJson::Bool(false)]);
    let value = value_document.root();
    let pending = [Pending {
        path: vec![Step::Index(usize::MAX)],
        state: State::Open,
    }];
    let item = Rule {
        from: Some(&[Source::Root(&[])]),
        ..Rule::default()
    };
    let rule = Rule {
        kind: Kind::Items(&item),
        ..Rule::default()
    };
    let output = normalize(
        &rule,
        Reading {
            value: Some(value.clone()),
            cut: None,
            pending: Some(&pending),
        },
    );
    let Some(AzaJson::Array(values)) = output.value.as_ref().map(AzaJsonDocument::root) else {
        panic!("array expected")
    };
    assert_eq!(values.len(), 1);
    assert_eq!(values.get(0), Some(value.clone()));
    assert!(
        output.changes.iter().any(
            |item| item.path == [Step::Index(usize::MAX)] && item.kind == Change::ArrayCapacity
        )
    );
    assert!(
        output
            .pending
            .iter()
            .any(|item| item.path == [Step::Index(usize::MAX)] && item.state == State::Withheld)
    );
}

#[test]
fn scalar_conversions_preserve_failed_sources_and_exact_numeric_spelling() {
    use partial_json_repair::{
        AzaJsonNormalizationChangeKind as Change, AzaJsonNormalizationConversion as Convert,
        AzaJsonNormalizationConversionFailure as Failure, AzaJsonNumber,
    };
    let rule = Rule {
        kind: Kind::Convert(&[Convert::Number]),
        ..Rule::default()
    };
    for text in [
        "", " ", "0x", "+", ".", "1/3", "1__0", "1_", "NaN", "1e", "1,234", "\u{85}1",
    ] {
        let source = AzaJson::String(text.into());
        let output = normalize(&rule, &source);
        assert_eq!(
            output.value.as_ref().map(AzaJsonDocument::root),
            Some(source.clone())
        );
        assert!(
            output
                .changes
                .iter()
                .any(|item| item.kind == Change::ConversionFailed(Failure::NumberSyntax))
        );
    }
    for (text, expected) in [
        ("+2", 2.0),
        (" .5 ", 0.5),
        ("2.", 2.0),
        ("0012", 12.0),
        ("1.e2", 100.0),
        ("0x10", 16.0),
        ("-0b101", -5.0),
        ("+0o17", 15.0),
        ("1_000.5", 1000.5),
        ("\u{feff}+2 ", 2.0),
    ] {
        let source = AzaJson::String(text.into());
        let output = normalize(&rule, &source);
        assert_eq!(
            output.value.as_ref().map(AzaJsonDocument::root),
            Some(AzaJson::Number(AzaJsonNumber::Double(expected))),
            "{text}"
        );
        assert!(
            !output
                .changes
                .iter()
                .any(|item| matches!(item.kind, Change::ConversionFailed(_)))
        );
    }
    for (text, expected) in [
        ("9007199254740993", "9007199254740993"),
        ("1e9999", "1e9999"),
        ("1e-9999", "1e-9999"),
        ("+9007199254740993", "9007199254740993"),
        ("0x20000000000001", "9007199254740993"),
    ] {
        let source = AzaJson::String(text.into());
        let output = normalize(&rule, &source);
        assert!(
            matches!(output.value.as_ref().map(AzaJsonDocument::root), Some(AzaJson::Number(AzaJsonNumber::Exact(value))) if value == expected)
        );
    }
    for (text, negative) in [("0e9999", false), ("-0e-9999", true)] {
        let recovered = parse(text).expect("recover zero exponent");
        assert!(
            matches!(recovered.value.root(), AzaJson::Number(AzaJsonNumber::Double(value)) if value == 0.0 && value.is_sign_negative() == negative)
        );
        let source = AzaJson::String(text.into());
        let output = normalize(&rule, &source);
        assert!(
            matches!(output.value.as_ref().map(AzaJsonDocument::root), Some(AzaJson::Number(AzaJsonNumber::Double(value))) if value == 0.0 && value.is_sign_negative() == negative)
        );
    }
    let source = AzaJson::String("12".into());
    let atomic = Rule {
        kind: Kind::Convert(&[Convert::Number, Convert::Lowercase]),
        ..Rule::default()
    };
    assert_eq!(
        normalize(&atomic, &source)
            .value
            .as_ref()
            .map(AzaJsonDocument::root),
        Some(source.clone())
    );
    let text = Rule {
        kind: Kind::Convert(&[Convert::String]),
        ..Rule::default()
    };
    assert_eq!(
        normalize(&text, AzaJson::Number(AzaJsonNumber::Double(-0.0)))
            .value
            .as_ref()
            .map(AzaJsonDocument::root),
        Some(AzaJson::String("-0".into()))
    );
    assert_eq!(
        normalize(&text, AzaJson::Number(AzaJsonNumber::Double(1e30)))
            .value
            .as_ref()
            .map(AzaJsonDocument::root),
        Some(AzaJson::String("1e+30".into()))
    );
}

#[test]
fn text_cleanup_preserves_surrogates_javascript_whitespace_and_pending_numeric_strings() {
    use partial_json_repair::AzaJsonNormalizationConversion as Convert;
    let cleanup = Rule {
        kind: Kind::Convert(&[Convert::Trim, Convert::Lowercase]),
        ..Rule::default()
    };
    let source =
        AzaJson::String(vec![0xfeff, 0x039f, 0x03a3, 0xd800, 0x039f, 0x03a3, 0xfeff].into());
    let output = normalize(&cleanup, &source);
    assert_eq!(
        output.value.as_ref().map(AzaJsonDocument::root),
        Some(AzaJson::String(
            vec![0x03bf, 0x03c2, 0xd800, 0x03bf, 0x03c2].into()
        ))
    );
    let source = AzaJson::String("\u{0085} A\u{0085}".into());
    let trim = Rule {
        kind: Kind::Convert(&[Convert::Trim]),
        ..Rule::default()
    };
    assert_eq!(
        normalize(&trim, &source)
            .value
            .as_ref()
            .map(AzaJsonDocument::root),
        Some(source.clone())
    );
    let number = Rule {
        kind: Kind::Convert(&[Convert::Number]),
        ..Rule::default()
    };
    let fields = [Field {
        name: "score".into(),
        rule: &number,
    }];
    let rule = Rule {
        kind: Kind::Fields(&fields),
        ..Rule::default()
    };
    for (text, present) in [("{\"score\":\"12", false), ("{\"score\":\"12\"}", true)] {
        let source = parse(text).expect("recover fixture");
        let output = normalize(&rule, &source);
        let Some(AzaJson::Object(value)) = output.value.as_ref().map(AzaJsonDocument::root) else {
            panic!("object expected")
        };
        assert_eq!(value.get("score").is_some(), present);
    }
}

#[test]
fn alternatives_use_field_defaults_and_preserve_the_first_failed_source() {
    use partial_json_repair::{
        AzaJsonNormalizationChangeKind as Change, AzaJsonNormalizationConversion as Convert,
    };
    let fallback = [Step::Key("fallback".into())];
    let branches = [
        Rule {
            kind: Kind::Convert(&[Convert::Number]),
            ..Rule::default()
        },
        Rule {
            from: Some(&[Source::Current(&fallback)]),
            kind: Kind::Convert(&[Convert::Number]),
        },
    ];
    let first = Rule {
        kind: Kind::First(&branches),
        ..Rule::default()
    };
    let fields = [Field {
        name: "score".into(),
        rule: &first,
    }];
    let rule = Rule {
        kind: Kind::Fields(&fields),
        ..Rule::default()
    };
    for (text, expected, failed) in [
        ("{\"score\":\"bad\",\"fallback\":\"12\"}", "12", true),
        ("{\"score\":0,\"fallback\":null}", "0", false),
        ("{\"score\":\"bad\",\"fallback\":null}", "\"bad\"", true),
    ] {
        let source = parse(text).expect("recover fixture");
        let output = normalize(&rule, &source);
        let Some(AzaJson::Object(value)) = output.value.as_ref().map(AzaJsonDocument::root) else {
            panic!("object expected")
        };
        assert_eq!(
            value.get("score"),
            Some(parse(expected).expect("expected value").value.root())
        );
        assert_eq!(
            output
                .changes
                .iter()
                .any(|item| matches!(item.kind, Change::ConversionFailed(_))),
            failed
        );
    }
    let source = parse("{\"fallback\":\"7\",\"score\":\"12").expect("recover fixture");
    let output = normalize(&rule, &source);
    let Some(AzaJson::Object(value)) = output.value.as_ref().map(AzaJsonDocument::root) else {
        panic!("object expected")
    };
    assert_eq!(
        value.get("score"),
        Some(parse("7").expect("expected value").value.root())
    );
    assert!(
        !output
            .pending
            .iter()
            .any(|item| item.path == [Step::Key("score".into())])
    );
}

#[test]
fn a_nested_field_issue_does_not_reject_its_usable_object_alternative() {
    use partial_json_repair::{
        AzaJsonNormalizationChangeKind as Change, AzaJsonNormalizationConversion as Convert,
    };
    let number = Rule {
        kind: Kind::Convert(&[Convert::Number]),
        ..Rule::default()
    };
    let fields = [Field {
        name: "n".into(),
        rule: &number,
    }];
    let branches = [
        Rule {
            kind: Kind::Fields(&fields),
            ..Rule::default()
        },
        Rule::default(),
    ];
    let rule = Rule {
        kind: Kind::First(&branches),
        ..Rule::default()
    };
    let source = parse("{\"n\":\"bad\",\"ignored\":true}").expect("recover fixture");
    let output = normalize(&rule, &source);
    let Some(AzaJson::Object(value)) = output.value.as_ref().map(AzaJsonDocument::root) else {
        panic!("object expected")
    };
    assert_eq!(value.get("n"), Some(AzaJson::String("bad".into())));
    assert!(value.get("ignored").is_none());
    assert!(
        output
            .changes
            .iter()
            .any(|item| matches!(item.kind, Change::ConversionFailed(_)))
    );
    let empty = Rule {
        kind: Kind::First(&[]),
        ..Rule::default()
    };
    assert!(normalize(&empty, AzaJson::Bool(false)).value.is_none());
}

#[test]
fn means_preserve_exact_inputs_and_extreme_finite_values_without_rounding_them() {
    use partial_json_repair::{
        AzaJsonNormalizationChangeKind as Change, AzaJsonNormalizationConversion as Convert,
        AzaJsonNormalizationConversionFailure as Failure, AzaJsonNumber as Number,
    };
    let rule = Rule {
        kind: Kind::Convert(&[Convert::Mean]),
        ..Rule::default()
    };
    // Explicit exact leaves exercise caller data, including fractions ordinary recovery stores as doubles.
    let cases: &[(&str, Option<f64>)] = &[
        ("0.5", Some(0.5)),
        ("-0.125", Some(-0.125)),
        ("9007199254740992", Some(9007199254740992.0)),
        ("9007199254740993", None),
        ("0.1", None),
        ("1e23", None),
        ("1e20", Some(1e20)),
        ("5e-324", None),
        ("1e9999", None),
        ("1e-9999", None),
        ("0e99999999999999999999999999999999999999999", Some(0.0)),
        ("-0e-99999999999999999999999999999999999999999", Some(-0.0)),
    ];
    for (text, expected) in cases {
        let source_document =
            AzaJsonDocument::array([AzaJson::Number(Number::Exact((*text).into()))]);
        let source = source_document.root();
        let output = normalize(&rule, &source);
        if let Some(expected) = expected {
            assert!(
                matches!(output.value.as_ref().map(AzaJsonDocument::root), Some(AzaJson::Number(Number::Double(value))) if value.to_bits() == expected.to_bits()),
                "{text}"
            );
        } else {
            assert_eq!(
                output.value.as_ref().map(AzaJsonDocument::root),
                Some(source.clone()),
                "{text}"
            );
            assert!(
                output
                    .changes
                    .iter()
                    .any(|item| item.kind == Change::ConversionFailed(Failure::InexactNumber)),
                "{text}"
            );
        }
    }
    let tiny = f64::from_bits(1);
    for (values, expected) in [
        ([f64::MAX, f64::MAX], f64::MAX),
        ([f64::MAX, -f64::MAX], 0.0),
        ([tiny, tiny], tiny),
    ] {
        let source_document = AzaJsonDocument::array(
            values
                .into_iter()
                .map(|value| AzaJson::Number(Number::Double(value))),
        );
        let source = source_document.root();
        assert_eq!(
            normalize(&rule, &source)
                .value
                .as_ref()
                .map(AzaJsonDocument::root),
            Some(AzaJson::Number(Number::Double(expected)))
        );
    }
    let empty_document = AzaJsonDocument::array([]);
    let empty = empty_document.root();
    let output = normalize(&rule, &empty);
    assert_eq!(
        output.value.as_ref().map(AzaJsonDocument::root),
        Some(empty.clone())
    );
    assert!(
        output
            .changes
            .iter()
            .any(|item| item.kind == Change::ConversionFailed(Failure::EmptyMean))
    );
}

#[test]
fn collections_reindex_accepted_completion_and_average_available_contributors() {
    use partial_json_repair::{AzaJsonNormalizationConversion as Convert, AzaJsonNumber as Number};
    let bad = [Step::Key("bad".into())];
    let prose = [Step::Key("prose".into())];
    let score = [Step::Key("score".into())];
    let branches = [
        Rule {
            from: Some(&[Source::Current(&bad)]),
            kind: Kind::Convert(&[Convert::Number]),
        },
        Rule {
            from: Some(&[Source::Current(&prose)]),
            ..Rule::default()
        },
    ];
    let rule = Rule {
        kind: Kind::Collect {
            rules: &branches,
            convert: &[],
        },
        ..Rule::default()
    };
    let source = parse("{\"bad\":\"no\",\"prose\":\"growing").expect("partial reading");
    let output = normalize(&rule, &source);
    assert_eq!(
        output.value.as_ref().map(AzaJsonDocument::root),
        Some(AzaJsonDocument::array([AzaJson::String("growing".into())]).root())
    );
    assert!(
        output
            .pending
            .iter()
            .any(|entry| entry.path == [Step::Index(0)] && entry.state == State::Open)
    );
    assert!(
        !output
            .pending
            .iter()
            .any(|entry| entry.path == [Step::Index(1)])
    );
    assert!(
        !output.changes.is_empty(),
        "rejected branches still report their failure"
    );

    let branches = [
        Rule {
            from: Some(&[Source::Current(&score)]),
            kind: Kind::Convert(&[Convert::Number]),
        },
        Rule {
            from: Some(&[Source::Current(&bad)]),
            kind: Kind::Convert(&[Convert::Number]),
        },
    ];
    let rule = Rule {
        kind: Kind::Collect {
            rules: &branches,
            convert: &[Convert::Mean],
        },
        ..Rule::default()
    };
    let partial = parse("{\"score\":4,\"bad\":8").expect("pending number");
    let output = normalize(&rule, &partial);
    assert_eq!(
        output.value.as_ref().map(AzaJsonDocument::root),
        Some(AzaJson::Number(Number::Double(4.0)))
    );
    assert!(
        output
            .pending
            .iter()
            .any(|entry| entry.path.is_empty() && entry.state == State::Open)
    );
    assert!(!output.pending.iter().any(|entry| !entry.path.is_empty()));
    let complete = parse("{\"score\":4,\"bad\":8}").expect("completed number");
    let output = normalize(&rule, &complete);
    assert_eq!(
        output.value.as_ref().map(AzaJsonDocument::root),
        Some(AzaJson::Number(Number::Double(6.0)))
    );
    assert!(output.pending.is_empty());
    let absent = AzaJson::Bool(false);
    let output = normalize(&rule, &absent);
    assert_eq!(
        output.value.as_ref().map(AzaJsonDocument::root),
        Some(AzaJsonDocument::array([]).root())
    );
    assert!(output.pending.is_empty());
    assert!(output.changes.iter().any(|entry| matches!(
        entry.kind,
        partial_json_repair::AzaJsonNormalizationChangeKind::ConversionFailed(
            partial_json_repair::AzaJsonNormalizationConversionFailure::EmptyMean
        )
    )));
}

#[test]
fn rounding_matches_javascript_ties_and_retains_negative_zero() {
    use partial_json_repair::{AzaJsonNormalizationConversion as Convert, AzaJsonNumber as Number};
    for (input, nearest, floor, ceil) in [
        (-1.5, -1.0, -2.0, -1.0),
        (-0.5, -0.0, -1.0, -0.0),
        (-f64::from_bits(1), -0.0, -1.0, -0.0),
        (-0.0, -0.0, -0.0, -0.0),
        (0.5, 1.0, 0.0, 1.0),
        (1.5, 2.0, 1.0, 2.0),
        (
            4503599627370495.5,
            4503599627370496.0,
            4503599627370495.0,
            4503599627370496.0,
        ),
        (f64::MAX, f64::MAX, f64::MAX, f64::MAX),
    ] {
        for (step, expected) in [
            (Convert::Round, nearest),
            (Convert::Floor, floor),
            (Convert::Ceil, ceil),
        ] {
            let rule = Rule {
                kind: Kind::Convert(core::slice::from_ref(&step)),
                ..Rule::default()
            };
            let source = AzaJson::Number(Number::Double(input));
            let output = normalize(&rule, &source);
            assert!(
                matches!(output.value.as_ref().map(AzaJsonDocument::root), Some(AzaJson::Number(Number::Double(value))) if value.to_bits() == expected.to_bits()),
                "input {input}, expected {expected}"
            );
        }
    }
}
