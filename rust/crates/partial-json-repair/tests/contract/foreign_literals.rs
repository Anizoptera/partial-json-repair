//! Recover complete foreign literals without changing quoted text or unfinished words.

use partial_json_repair::{
    AzaJsonDiagnosticsMode, AzaJsonParseFailure, AzaJsonParser, AzaJsonRepairKind,
    AzaJsonStreamParser, AzaJsonSwitchableRepair, canonical_of,
};

#[test]
fn bare_identifier_escapes_have_one_name_in_every_chunk() {
    let parser = AzaJsonParser::default();
    for (source, name) in [
        (r"{sig\u03A3ma:1}", "sigΣma"),
        (r"{a\u0301:1}", "á"),
        (r"{\u0301a:1}", r"\u0301a"),
        (r"{a\u0661:1}", "a١"),
        (r"{\u0061\u0030:1}", "a0"),
        (r"{\uD801\uDC00:1}", "𐐀"),
        (r"{sig\u03:1}", r"sig\u03"),
        (r"{a\u002Fb:1}", r"a\u002Fb"),
        (r"{\u0030abc:1}", r"\u0030abc"),
        (r"{a\n\u0041:1}", r"a\n\u0041"),
    ] {
        let expected = serde_json::json!({(name): 1}).to_string();
        let parsed = parser.parse(source).unwrap();
        assert_eq!(canonical_of(&parsed.value), expected, "{source}");
        let repaired = parser.repair(source).unwrap();
        assert_eq!(repaired.value.as_str().unwrap(), expected, "{source}");
        for split in 0..=source.len() {
            let mut stream = AzaJsonStreamParser::default();
            let mut items: Vec<_> = stream.feed(&source[..split]).collect();
            items.extend(stream.feed(&source[split..]));
            items.extend(stream.end());
            assert_eq!(items.len(), 1);
            assert_eq!(
                canonical_of(&items[0].as_ref().unwrap().value),
                expected,
                "{source} at {split}"
            );
        }
    }
}

#[test]
fn reports_and_refuses_each_literal_without_changing_its_value() {
    for (token, expected, kind) in [
        ("True", "true", AzaJsonSwitchableRepair::LiteralCase),
        ("fAlSe", "false", AzaJsonSwitchableRepair::LiteralCase),
        ("NULL", "null", AzaJsonSwitchableRepair::LiteralCase),
        ("None", "null", AzaJsonSwitchableRepair::NullAlias),
        ("NiL", "null", AzaJsonSwitchableRepair::NullAlias),
    ] {
        for diagnostics in [AzaJsonDiagnosticsMode::Off, AzaJsonDiagnosticsMode::On] {
            let parser = AzaJsonParser {
                diagnostics,
                ..AzaJsonParser::default()
            };
            let recovered = parser.parse(token).expect("standalone literal");
            assert_eq!(canonical_of(&recovered.value), expected);
            assert_eq!(
                recovered.diagnostics.is_some(),
                diagnostics == AzaJsonDiagnosticsMode::On
            );
            if let Some(report) = &recovered.diagnostics {
                assert_eq!(report.repairs.len(), 1);
                assert_eq!(report.repairs[0].kind, AzaJsonRepairKind::Switchable(kind));
                assert_eq!(report.confidence, 0.97);
            }
            let input = format!("{{\"a\": {token} , \"tail\":1}}");
            assert_eq!(
                parser
                    .repair(input.as_str())
                    .expect("canonical JSON")
                    .value
                    .as_str(),
                Some(format!("{{\"a\": {expected} , \"tail\":1}}").as_str())
            );
            let refused = AzaJsonParser {
                recover: parser.recover.without(kind),
                ..parser
            };
            let failed = refused.parse(token).expect_err("disabled kind must refuse");
            assert_eq!(
                failed.diagnostics.is_some(),
                diagnostics == AzaJsonDiagnosticsMode::On
            );
            match failed.failure {
                AzaJsonParseFailure::PolicyRefused {
                    recovered: Some(partial_json_repair::AzaJsonRecovery { value, .. }),
                    issue,
                } => {
                    assert_eq!(canonical_of(&value), expected);
                    assert_eq!(issue.refused, Some(kind));
                }
                failure => panic!("wrong refusal: {failure:?}"),
            }
            assert!(
                refused.repair(token).is_err(),
                "refused JSON cannot be success"
            );
        }
    }
}

#[test]
fn a_lone_word_can_be_text_even_if_it_begins_a_literal_or_number() {
    // At EOF the word is all the caller has. Inside JSON the same prefix can
    // still stand for a literal, and prose before a real root stays prose.
    for (input, expected) in [
        ("u", r#""u""#),
        ("tru", r#""tru""#),
        ("0x", r#""0x""#),
        ("1e+", r#""1e+""#),
        ("[tru", "[true]"),
        ("tru\n{\"id\":2}", r#"{"id":2}"#),
    ] {
        for split in 0..=input.len() {
            let mut parser = AzaJsonParser::default();
            parser.recover = parser
                .recover
                .with(AzaJsonSwitchableRepair::UnquotedRootString);
            let mut stream = AzaJsonStreamParser::new(parser);
            let mut items: Vec<_> = stream.feed(&input[..split]).collect();
            items.extend(stream.feed(&input[split..]));
            items.extend(stream.end());
            let [Ok(item)] = items.as_slice() else {
                panic!("{input} at {split}: {items:?}")
            };
            assert_eq!(canonical_of(&item.value), expected, "{input} at {split}");
        }
    }
}

#[test]
fn split_words_are_decided_only_when_the_token_ends() {
    for input in [
        "[True,None]",
        "[FALSE,NiL,NULL]",
        "[Trueish,NoneValue,nilx]",
    ] {
        for diagnostics in [AzaJsonDiagnosticsMode::Off, AzaJsonDiagnosticsMode::On] {
            for refused in [
                None,
                Some(AzaJsonSwitchableRepair::LiteralCase),
                Some(AzaJsonSwitchableRepair::NullAlias),
            ] {
                let mut parser = AzaJsonParser {
                    diagnostics,
                    ..AzaJsonParser::default()
                };
                if let Some(kind) = refused {
                    parser.recover = parser.recover.without(kind);
                }
                let expected = parser.parse(input);
                for split in 0..=input.len() {
                    let mut stream = AzaJsonStreamParser::new(parser.clone());
                    let mut items = Vec::new();
                    for chunk in [&input[..split], &input[split..]] {
                        for item in stream.feed(chunk) {
                            items.push(
                                item.map(|value| value.into_owned())
                                    .map_err(|value| value.into_owned()),
                            );
                        }
                    }
                    for item in stream.end() {
                        items.push(
                            item.map(|value| value.into_owned())
                                .map_err(|value| value.into_owned()),
                        );
                    }
                    assert_eq!(items.len(), 1, "{input} split at {split}");
                    match (&items[0], &expected) {
                        (Ok(actual), Ok(expected)) => {
                            assert_eq!(actual.value, expected.value);
                            assert_eq!(
                                actual
                                    .diagnostics
                                    .as_ref()
                                    .map(|d| (d.counts, d.confidence)),
                                expected
                                    .diagnostics
                                    .as_ref()
                                    .map(|d| (d.counts, d.confidence))
                            );
                        }
                        (Err(actual), Err(expected)) => {
                            match (&actual.failure, &expected.failure) {
                                (
                                    AzaJsonParseFailure::PolicyRefused {
                                        recovered: actual,
                                        issue: a,
                                    },
                                    AzaJsonParseFailure::PolicyRefused {
                                        recovered: expected,
                                        issue: e,
                                    },
                                ) => {
                                    assert_eq!(actual, expected);
                                    assert_eq!(a.refused, e.refused);
                                }
                                failures => panic!("wrong failures: {failures:?}"),
                            }
                        }
                        outcomes => panic!("{input} split at {split}: {outcomes:?}"),
                    }
                }
            }
        }
    }
}

#[test]
fn canonical_literals_quotes_keys_and_longer_words_keep_their_meaning() {
    let input =
        r#"{True:"None",nil:"FALSE",plain:[true,false,null],words:[Trueish,NoneValue,nilx]}"#;
    let parser = AzaJsonParser {
        diagnostics: AzaJsonDiagnosticsMode::On,
        ..AzaJsonParser::default()
    };
    let parsed = parser.parse(input).expect("ordinary keys and strings");
    assert_eq!(
        canonical_of(&parsed.value),
        r#"{"True":"None","nil":"FALSE","plain":[true,false,null],"words":["Trueish","NoneValue","nilx"]}"#
    );
    assert!(
        parsed
            .diagnostics
            .expect("requested report")
            .repairs
            .iter()
            .all(|repair| {
                !matches!(
                    repair.kind,
                    AzaJsonRepairKind::Switchable(
                        AzaJsonSwitchableRepair::LiteralCase | AzaJsonSwitchableRepair::NullAlias
                    )
                )
            })
    );
}
