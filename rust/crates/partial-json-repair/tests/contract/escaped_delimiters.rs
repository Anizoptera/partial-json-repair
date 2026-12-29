//! Escaped structural delimiters retain values and refuse through the ordinary recovery policy.

use partial_json_repair::{
    AzaJsonParseFailure, AzaJsonParser, AzaJsonSwitchableRepair, canonical_of,
};

#[test]
fn escaped_delimiters_preserve_members_and_source_spelling() {
    let parser = AzaJsonParser::default();
    for (input, expected) in [
        (r#"{"a": "x"\, "b"\: "z"}"#, r#"{"a": "x", "b": "z"}"#),
        (r#"{"a":\[1,2\]\}"#, r#"{"a":[1,2]}"#),
        (r#"[true\,false\,null\]"#, "[true,false,null]"),
    ] {
        assert_eq!(
            parser.repair(input).expect(input).value.as_str(),
            Some(expected)
        );
        assert_eq!(
            parser.parse(input).expect(input).value,
            parser.parse(expected).expect(expected).value
        );
        let refused = AzaJsonParser {
            recover: parser
                .recover
                .without(AzaJsonSwitchableRepair::EscapedDelimiter),
            ..parser.clone()
        };
        match refused.parse(input).expect_err("disabled repair").failure {
            AzaJsonParseFailure::PolicyRefused {
                recovered: Some(partial_json_repair::AzaJsonRecovery { value, .. }),
                issue,
            } => {
                assert_eq!(
                    canonical_of(&value),
                    canonical_of(&parser.parse(expected).expect(expected).value)
                );
                assert_eq!(
                    issue.refused,
                    Some(AzaJsonSwitchableRepair::EscapedDelimiter)
                );
            }
            other => panic!("wrong refusal: {other:?}"),
        }
        assert!(refused.repair(input).is_err());
    }
}

#[test]
fn chunk_end_does_not_commit_a_backslash_to_a_word() {
    for (input, expected) in [
        (r#"{"a":\[1,2\]\}"#, r#"{"a":[1,2]}"#),
        (r#"{a\:1\,b\:2}"#, r#"{"a":1,"b":2}"#),
        (r#"[-Infinity\,2]"#, "[-Infinity,2]"),
    ] {
        let parser = AzaJsonParser::default();
        let wanted = canonical_of(&parser.parse(expected).unwrap().value);
        for split in 0..=input.len() {
            let mut stream = partial_json_repair::AzaJsonStreamParser::new(parser.clone());
            let mut items: Vec<_> = stream.feed(&input[..split]).collect();
            items.extend(stream.feed(&input[split..]));
            items.extend(stream.end());
            assert_eq!(items.len(), 1, "{input} at {split}");
            assert_eq!(
                canonical_of(&items[0].as_ref().unwrap().value),
                wanted,
                "{input} at {split}"
            );
        }
    }
}

#[test]
fn dropping_a_member_does_not_restore_trivia_or_delete_a_neighbor() {
    let parser = AzaJsonParser::default();
    for (input, expected) in [
        (r#"{\:}"#, "{}"),
        ("{ /*x*/ :}", "{  }"),
        ("{a:1,b:2 c}", r#"{"a":1,"b":2 }"#),
    ] {
        assert_eq!(
            parser.repair(input).expect(input).value.as_str(),
            Some(expected)
        );
    }
}
