//! Failures travel through `?` into `Box<dyn Error>` and say what to change.

use core::num::NonZeroUsize;
use partial_json_repair::{AzaJsonParser, AzaJsonSwitchableRepair};

fn checked<'a>(
    parser: &'a AzaJsonParser,
    input: &'a str,
) -> Result<(), Box<dyn core::error::Error + 'a>> {
    parser.parse(input)?;
    Ok(())
}

fn parse_strict(input: &str) -> String {
    checked(&AzaJsonParser::strict(), input)
        .unwrap_err()
        .to_string()
}

#[test]
fn failures_display_their_cause_and_next_step() {
    let message = parse_strict("{'a':1}");
    assert!(message.contains("line 1"), "{message}");
    assert!(
        message.contains(AzaJsonSwitchableRepair::SingleQuote.as_str()),
        "{message}"
    );
    let shallow = AzaJsonParser {
        max_depth: NonZeroUsize::MIN,
        fail_fast: true,
        ..AzaJsonParser::default()
    };
    let failed = shallow.parse("[[1]]").unwrap_err();
    let boxed: Box<dyn core::error::Error> = Box::new(failed.failure.clone());
    assert!(boxed.to_string().contains("max_depth"), "{boxed}");
}

/// A stream can cross a separator before the next key is available. Check which key was lost
/// and what survived, since a comparison of success versus failure alone hides both.
#[test]
fn member_recovery_at_every_split() {
    use AzaJsonSwitchableRepair::{DroppedMember, MissingColon};
    use partial_json_repair::{
        AzaJsonParseFailure, AzaJsonPathStep::Key, AzaJsonStreamParser, to_string,
    };
    let missing = r#"{"a": , "b": 2, "c" "d": 1, "e" "f"}"#;
    let kept = r#"{"b":2,"d":1,"e":"f"}"#;
    for (input, kind, path, expected) in [
        (missing, DroppedMember, vec![Key("a".into())], kept),
        (missing, MissingColon, vec![Key("e".into())], kept),
        (r#"{"a": , ""#, DroppedMember, vec![Key("a".into())], "{}"),
        (
            r#"{"a":[1], [2], "b":3}"#,
            DroppedMember,
            vec![],
            r#"{"a":[1],"b":3}"#,
        ),
        (
            r#"{"c":{"x":1 {"y":2} "z":3}}"#,
            DroppedMember,
            vec![Key("c".into())],
            r#"{"c":{"x":1,"z":3}}"#,
        ),
    ] {
        let mut parser = AzaJsonParser::default();
        parser.recover = parser.recover.without(kind);
        for split in 0..=input.len() {
            let mut stream = AzaJsonStreamParser::new(parser.clone());
            let mut items: Vec<_> = stream.feed(&input[..split]).collect();
            items.extend(stream.feed(&input[split..]));
            items.extend(stream.end());
            let [Err(failed)] = items.as_slice() else {
                panic!("{input} at {split}: {items:?}");
            };
            let AzaJsonParseFailure::PolicyRefused {
                issue,
                recovered: Some(data),
            } = &failed.failure
            else {
                panic!("{input} at {split}: {failed:?}");
            };
            assert_eq!(issue.refused, Some(kind), "{input} at {split}");
            assert_eq!(issue.path, path, "{input} at {split}");
            assert_eq!(
                to_string(&data.value.root()).unwrap(),
                expected,
                "{input} at {split}"
            );
        }
    }
}

#[cfg(feature = "report")]
#[test]
fn refused_array_layout_names_the_next_slot_even_before_the_frame_is_built() {
    use partial_json_repair::{
        AzaJsonDiagnosticsMode, AzaJsonParseFailure, AzaJsonPathStep::Index,
    };
    for (input, kind, slot) in [
        ("[[/*x*/1]]", AzaJsonSwitchableRepair::CommentRemoved, 0),
        (
            "[[\u{feff}1]]",
            AzaJsonSwitchableRepair::NonJsonWhitespace,
            0,
        ),
        ("[[1,/*x*/2]]", AzaJsonSwitchableRepair::CommentRemoved, 1),
    ] {
        for diagnostics in [AzaJsonDiagnosticsMode::Off, AzaJsonDiagnosticsMode::On] {
            let mut parser = AzaJsonParser {
                diagnostics,
                ..Default::default()
            };
            parser.recover = parser.recover.without(kind);
            let AzaJsonParseFailure::PolicyRefused {
                issue,
                recovered: Some(_),
            } = parser.parse(input).unwrap_err().failure
            else {
                panic!("expected a refusal with data for {input}")
            };
            assert_eq!(issue.refused, Some(kind));
            assert_eq!(
                issue.path.as_slice(),
                &[Index(0), Index(slot)],
                "{input} {diagnostics:?}"
            );
        }
    }
}

#[test]
/// Without a report only a root's first refusal keeps its path, and each delivered root opens a new
/// window: a refusal in an earlier root must not leave the next root's verdict pathless.
fn each_root_verdict_names_its_first_refusal_path() {
    let parser = AzaJsonParser {
        recover: partial_json_repair::AzaJsonRecoverSwitches::NONE,
        ..AzaJsonParser::default()
    };
    let paths: Vec<_> = parser
        .parse_many("{'a':1}\n{\"b\":{\"c\":'x',\"d\":'y'}}")
        .map(|outcome| match outcome.map_err(|failed| failed.failure) {
            Err(partial_json_repair::AzaJsonParseFailure::PolicyRefused { issue, .. }) => {
                issue.path
            }
            Ok(_) | Err(_) => panic!("each root refuses its single quotes"),
        })
        .collect();
    let key = |name: &'static str| partial_json_repair::AzaJsonPathStep::Key(name.into());
    assert_eq!(paths, [vec![], vec![key("b"), key("c")]]);
}

#[cfg(feature = "report")]
#[test]
fn omitted_issue_details_preserve_counts_refusals_and_budget_positions() {
    use partial_json_repair::{AzaJsonDiagnosticsMode, AzaJsonStreamParser};

    // A cap can omit every error after the first, including the error spending the budget.
    // Neither the recovered value nor that terminal location may depend on visible detail.
    let input = "['a','b',{'c':'d'},'e']";
    let stream_counts = |parser: AzaJsonParser, split: usize| {
        let mut stream = AzaJsonStreamParser::new(parser);
        let mut delivered: Vec<_> = stream.feed(&input[..split]).collect();
        if delivered.is_empty() {
            delivered.extend(stream.feed(&input[split..]));
        }
        if delivered.is_empty() {
            delivered.extend(stream.end());
        }
        assert_eq!(delivered.len(), 1, "first terminal result at split {split}");
        delivered
            .pop()
            .expect("one root")
            .expect_err("refused quotes")
            .diagnostics
            .expect("requested")
            .counts
    };
    for max_errors in [1, 2, 4, usize::MAX] {
        let parser = AzaJsonParser {
            diagnostics: AzaJsonDiagnosticsMode::On,
            recover: AzaJsonParser::default()
                .recover
                .without(AzaJsonSwitchableRepair::SingleQuote),
            max_errors: NonZeroUsize::new(max_errors).expect("positive"),
            ..AzaJsonParser::default()
        };
        let expected = parser.parse(input).expect_err("single quotes are refused");
        let counts = expected.diagnostics.as_ref().expect("requested").counts;
        for max_diagnostics in [0, 1, 2] {
            let capped = AzaJsonParser {
                max_diagnostics,
                ..parser.clone()
            };
            let actual = capped
                .parse(input)
                .expect_err("detail cannot change refusal");
            assert_eq!(
                actual.failure, expected.failure,
                "cap {max_diagnostics}, budget {max_errors}"
            );
            let report = actual.diagnostics.expect("requested");
            assert_eq!(report.counts, counts);
            assert!(report.errors.len() <= max_diagnostics);
            if report.counts.errors > report.errors.len() {
                assert!(!report.entries_complete);
            }
        }
        // An exhausted budget can finish before later chunks arrive. Compare the same delivery
        // conditions, rather than EOF recovery over bytes that the stream has not consumed.
        for split in 0..=input.len() {
            let expected_counts = stream_counts(parser.clone(), split);
            for max_diagnostics in [0, 1, 2] {
                let capped = AzaJsonParser {
                    max_diagnostics,
                    ..parser.clone()
                };
                assert_eq!(
                    stream_counts(capped, split),
                    expected_counts,
                    "split {split}, cap {max_diagnostics}, budget {max_errors}"
                );
            }
        }
    }
}

/// A refusal's message quotes the text around it, so a log line shows what was refused.
#[test]
fn refusal_message_quotes_the_refused_text() {
    let parser = AzaJsonParser {
        recover: partial_json_repair::AzaJsonRecoverSwitches::NONE,
        ..AzaJsonParser::default()
    };
    let message = parser
        .parse("{\"a\":'x'}")
        .map(|_| ())
        .expect_err("single quotes are refused")
        .to_string();
    assert!(message.contains("near \""), "{message}");
    assert!(message.contains("'x'"), "{message}");
}
