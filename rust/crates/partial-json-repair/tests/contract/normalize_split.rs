//! Exercise literal overlap, surrogate boundaries and completion through real normalization calls.

use partial_json_repair::AzaJsonDocument;
use partial_json_repair::{
    AzaJson, AzaJsonNormalizationConversion as Convert,
    AzaJsonNormalizationConversionFailure as Failure, AzaJsonNormalizationKind as Kind,
    AzaJsonNormalizationRule as Rule, AzaJsonNormalizationSource as Source,
    AzaJsonNormalizationSplit as Split, AzaJsonNormalizationState as State,
    AzaJsonPathStep as Step, AzaJsonString, normalize, parse,
};

#[test]
fn literal_alternatives_keep_ordered_ties_and_overlapping_matches_in_both_encodings() {
    let cases: &[(&[&str], &str, &[&str])] = &[
        (&["a", "ab"], "ab", &["", "b"]),
        (&["ab", "a"], "ab", &["", ""]),
        (&["aa", "aaa"], "aaaa", &["", "", ""]),
        (&["aaa", "aa"], "aaaa", &["", "a"]),
        (&["βγ", "β"], "αβγβ", &["α", "", ""]),
        (&["[.*]"], "a[.*]b", &["a", "b"]),
        (&[], "whole", &["whole"]),
        (&[","], "", &[""]),
    ];
    for &(separators, text, expected) in cases {
        let split = Split::new(separators.iter().copied()).expect("valid literals");
        let rule = Rule {
            kind: Kind::Convert(&[Convert::Split(&split)]),
            ..Rule::default()
        };
        let expected_document = AzaJsonDocument::array(
            expected
                .iter()
                .map(|part| AzaJson::String((*part).to_owned().into())),
        );
        let expected = expected_document.root();
        for text in [
            AzaJsonString::from(text),
            text.encode_utf16().collect::<Vec<_>>().into(),
        ] {
            let source = AzaJson::String(text);
            let output = normalize(&rule, &source);
            assert_eq!(
                output.value.as_ref().map(AzaJsonDocument::root),
                Some(expected.clone())
            );
            assert!(output.pending.is_empty());
        }
    }
    assert!(matches!(
        Split::new(["", ","]),
        Err(Failure::InvalidSeparator)
    ));
}

#[test]
fn empty_and_surrogate_separators_obey_utf16_code_unit_semantics() {
    let split = Split::new([""]).expect("code-unit split");
    let rule = Rule {
        kind: Kind::Convert(&[Convert::Split(&split)]),
        ..Rule::default()
    };
    let source = AzaJson::String("😀".into());
    let expected = parse(r#"["\ud83d","\ude00"]"#).expect("lone-unit parts");
    assert_eq!(
        normalize(&rule, &source)
            .value
            .as_ref()
            .map(AzaJsonDocument::root),
        Some(expected.value.root())
    );
    assert_eq!(
        normalize(&rule, AzaJson::String("".into()))
            .value
            .as_ref()
            .map(AzaJsonDocument::root),
        Some(AzaJsonDocument::array([]).root())
    );
    let split = Split::new([AzaJsonString::from(vec![0xd83d])]).expect("literal high surrogate");
    let rule = Rule {
        kind: Kind::Convert(&[Convert::Split(&split)]),
        ..Rule::default()
    };
    let expected = parse(r#"["","\ude00"]"#).expect("remaining low surrogate");
    assert_eq!(
        normalize(&rule, &source)
            .value
            .as_ref()
            .map(AzaJsonDocument::root),
        Some(expected.value.root())
    );
}

#[test]
fn stable_split_pieces_feed_numbers_while_unfinished_boundaries_remain_open() {
    let split = Split::new([","]).expect("literal comma");
    let rule = Rule {
        kind: Kind::Convert(&[Convert::Split(&split)]),
        ..Rule::default()
    };
    let source = parse("\"1,2,3").expect("growing digits");
    let output = normalize(&rule, &source);
    assert!(
        output
            .pending
            .iter()
            .any(|entry| entry.path == [Step::Index(2)] && entry.state == State::Open)
    );
    assert!(
        !output
            .pending
            .iter()
            .any(|entry| entry.path == [Step::Index(0)])
    );
    let number = Rule {
        kind: Kind::Convert(&[Convert::Number]),
        ..Rule::default()
    };
    let items = Rule {
        kind: Kind::Items(&number),
        ..Rule::default()
    };
    let output = normalize(&items, &output);
    assert_eq!(
        output.value.as_ref().map(AzaJsonDocument::root),
        Some(parse("[1,2]").expect("completed pieces").value.root())
    );
    assert!(
        output
            .pending
            .iter()
            .any(|entry| entry.path == [Step::Index(2)] && entry.state == State::Withheld)
    );
    for text in [r#""1,2,3""#, r#""α,β,γ""#] {
        let expected = normalize(&rule, &parse(text).expect("complete source"));
        for split in 0..=text.len() {
            let mut stream = partial_json_repair::AzaJsonStreamParser::default().viewed();
            stream.feed(&text.as_bytes()[..split]).for_each(drop);
            stream.feed(&text.as_bytes()[split..]).for_each(drop);
            stream.end().for_each(drop);
            let actual = normalize(
                &rule,
                &stream
                    .view()
                    .expect("view")
                    .expect("complete string")
                    .detach(),
            );
            assert_eq!(actual.value, expected.value, "byte split at {split}");
            assert_eq!(actual.pending, expected.pending, "completion at {split}");
        }
    }
}

#[test]
fn contextual_casing_and_long_alternatives_cannot_claim_settled_prefixes() {
    let split = Split::new(["ς"]).expect("literal final sigma");
    let steps = [Convert::Lowercase, Convert::Split(&split)];
    let rule = Rule {
        kind: Kind::Convert(&steps),
        ..Rule::default()
    };
    let before = normalize(&rule, &parse("\"ΟΣ").expect("growing Greek word"));
    assert_eq!(
        before.value.as_ref().map(AzaJsonDocument::root),
        Some(parse(r#"["ο",""]"#).expect("word-final split").value.root())
    );
    assert!(
        before
            .pending
            .iter()
            .any(|entry| entry.path == [Step::Index(0)] && entry.state == State::Open)
    );
    let after = normalize(&rule, &parse("\"ΟΣΑ").expect("extended Greek word"));
    assert_eq!(
        after.value.as_ref().map(AzaJsonDocument::root),
        Some(parse(r#"["οσα"]"#).expect("revised casing").value.root())
    );
    let split = Split::new(["ab", "cabx"]).expect("overlapping alternatives");
    let rule = Rule {
        kind: Kind::Convert(&[Convert::Split(&split)]),
        ..Rule::default()
    };
    let before = normalize(&rule, &parse("\"cab").expect("delimiter prefix"));
    assert!(
        before
            .pending
            .iter()
            .any(|entry| entry.path == [Step::Index(0)] && entry.state == State::Open)
    );
    let after = normalize(&rule, &parse("\"cabx").expect("earlier delimiter finishes"));
    assert_ne!(before.value, after.value);
}

#[test]
fn collected_join_then_split_rebuilds_piece_completion_instead_of_source_indexes() {
    let first = [Step::Index(0)];
    let second = [Step::Index(1)];
    let branches = [
        Rule {
            from: Some(&[Source::Current(&first)]),
            ..Rule::default()
        },
        Rule {
            from: Some(&[Source::Current(&second)]),
            ..Rule::default()
        },
    ];
    let separator: AzaJsonString<'_> = ",".into();
    let split = Split::new([","]).expect("literal comma");
    let steps = [Convert::Join(&separator), Convert::Split(&split)];
    let rule = Rule {
        kind: Kind::Collect {
            rules: &branches,
            convert: &steps,
        },
        ..Rule::default()
    };
    let output = normalize(&rule, &parse("[\"1\",\"2,3").expect("growing contributors"));
    assert_eq!(
        output.value.as_ref().map(AzaJsonDocument::root),
        Some(
            parse(r#"["1","2","3"]"#)
                .expect("joined pieces")
                .value
                .root()
        )
    );
    for index in 0..3 {
        assert!(
            output
                .pending
                .iter()
                .any(|entry| entry.path == [Step::Index(index)] && entry.state == State::Open)
        );
    }
}
