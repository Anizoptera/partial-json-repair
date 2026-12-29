//! Numeric prefix repairs preserve digits and refuse independently, including across chunk splits.

use partial_json_repair::{
    AzaJsonDiagnosticsMode, AzaJsonParseFailure, AzaJsonParser, AzaJsonStreamParser,
    AzaJsonSwitchableRepair,
};

#[test]
fn refusing_one_numeric_repair_preserves_the_identifier_and_next_item() {
    use partial_json_repair::{AzaJsonInput, AzaJsonPathStep, canonical_of};
    let text = "[+9007199254740993.,2]";
    for kind in [
        AzaJsonSwitchableRepair::LeadingPlusNumber,
        AzaJsonSwitchableRepair::TrailingDotNumber,
    ] {
        let mut parser = AzaJsonParser::default();
        parser.recover = parser.recover.without(kind);
        for input in [
            AzaJsonInput::Text(text),
            AzaJsonInput::Bytes(text.as_bytes()),
        ] {
            let AzaJsonParseFailure::PolicyRefused {
                issue,
                recovered: Some(data),
            } = parser.parse(input).unwrap_err().failure
            else {
                panic!("expected partial data")
            };
            assert_eq!(issue.refused, Some(kind));
            assert_eq!(issue.at.offset, 1);
            assert_eq!(issue.path.as_slice(), &[AzaJsonPathStep::Index(0)]);
            assert_eq!(canonical_of(&data.value), "[#exact:9007199254740993,2]");
        }
    }
}

#[test]
fn repairs_preserve_digits_and_independent_policy() {
    for (raw, json, kinds) in [
        (
            ".50",
            "0.50",
            &[AzaJsonSwitchableRepair::LeadingDotNumber][..],
        ),
        (
            "-.0",
            "-0.0",
            &[AzaJsonSwitchableRepair::LeadingDotNumber][..],
        ),
        ("+5", "5", &[AzaJsonSwitchableRepair::LeadingPlusNumber][..]),
        (
            "+.50E+2",
            "0.50E+2",
            &[
                AzaJsonSwitchableRepair::LeadingPlusNumber,
                AzaJsonSwitchableRepair::LeadingDotNumber,
            ][..],
        ),
        (
            "+9007199254740993",
            "9007199254740993",
            &[AzaJsonSwitchableRepair::LeadingPlusNumber][..],
        ),
        (
            ".1e-400",
            "0.1e-400",
            &[AzaJsonSwitchableRepair::LeadingDotNumber][..],
        ),
        (
            "+0x20000000000001",
            "9007199254740993",
            &[
                AzaJsonSwitchableRepair::LeadingPlusNumber,
                AzaJsonSwitchableRepair::HexNumber,
            ][..],
        ),
    ] {
        let parser = AzaJsonParser {
            exact_numbers: true,
            diagnostics: AzaJsonDiagnosticsMode::On,
            ..AzaJsonParser::default()
        };
        let input = format!("[ {raw} ]");
        let expected = parser.parse(json).expect("strict control").value;
        let parsed = parser.parse(raw).expect("numeric spelling");
        assert_eq!(parsed.value, expected);
        assert_eq!(
            parsed
                .diagnostics
                .expect("requested report")
                .repairs
                .iter()
                .map(|r| r.kind.as_str())
                .collect::<Vec<_>>(),
            kinds.iter().map(|k| k.as_str()).collect::<Vec<_>>()
        );
        assert_eq!(
            parser
                .repair(input.as_str())
                .expect("repair")
                .value
                .as_str(),
            Some(format!("[ {json} ]").as_str())
        );
        for &kind in kinds {
            let refused = AzaJsonParser {
                recover: parser.recover.without(kind),
                ..parser.clone()
            };
            match refused.parse(raw).expect_err("disabled kind").failure {
                AzaJsonParseFailure::PolicyRefused {
                    recovered: Some(partial_json_repair::AzaJsonRecovery { value, .. }),
                    issue,
                } => {
                    assert_eq!(value, expected);
                    assert_eq!(issue.refused, Some(kind));
                }
                other => panic!("wrong refusal: {other:?}"),
            }
        }
        for split in 0..=raw.len() {
            let mut stream = AzaJsonStreamParser::new(parser.clone());
            for chunk in [&raw[..split], &raw[split..]] {
                assert_eq!(stream.feed(chunk).count(), 0, "no delimiter yet");
            }
            let items: Vec<_> = stream.end().collect();
            assert_eq!(items.len(), 1);
            assert_eq!(items[0].as_ref().expect("complete root").value, expected);
        }
    }
}

// Red when an exact number stored as a span of the input (`DocumentBuilder::exact_number`) is
// detached wrongly: `into_owned` must move it into the owned side store, since a span left behind
// reads freed input and an arena entry reads as the wrong number.
#[test]
fn exact_numbers_read_the_same_borrowed_and_owned() {
    let parser = AzaJsonParser {
        exact_numbers: true,
        ..AzaJsonParser::default()
    };
    let input = String::from(r#"[1.50, 12345678901234567890123, {"a": -0.0e-0}, "s", 7]"#);
    let document = parser.parse(input.as_str()).expect("clean input").value;
    let borrowed = format!("{:?}", document.root());
    assert!(borrowed.contains("12345678901234567890123"), "{borrowed}");
    assert!(borrowed.contains("1.50"), "{borrowed}");
    let owned = document.into_owned();
    drop(input);
    assert_eq!(format!("{:?}", owned.root()), borrowed);
}
