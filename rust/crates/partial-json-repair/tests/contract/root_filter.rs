//! Root filters select complete object candidates without hiding earlier parser failures.

use partial_json_repair::{
    AzaJsonParseFailure, AzaJsonParser, AzaJsonPathSegment, AzaJsonSelectorField,
    AzaJsonSelectorReason, AzaJsonStreamParser, AzaJsonString, canonical_of,
};

fn parser() -> AzaJsonParser {
    AzaJsonParser {
        required_keys: vec!["id".into()],
        ..AzaJsonParser::default()
    }
}

#[test]
fn whole_input_verbs_use_the_first_matching_root() {
    let input = r#"prefix [0] {"kind":"skip"} {kind:"take",id:7} suffix"#;
    let parser = parser();
    assert_eq!(
        canonical_of(&parser.parse(input).expect("matching object").value),
        r#"{"kind":"take","id":7}"#
    );
    let span = parser.find_json_span(input).expect("matching span").value;
    assert_eq!(
        &input[span.start.offset..span.end.offset],
        r#"{kind:"take",id:7}"#
    );
    assert_eq!(
        parser
            .repair(input)
            .expect("matching repair")
            .value
            .as_str(),
        Some(r#"{"kind":"take","id":7}"#)
    );
}

#[test]
fn no_match_retains_the_first_compatible_object() {
    let parser = parser();
    let failure = parser
        .parse(r#"[0] {"kind":"first"} {"kind":"second"}"#)
        .expect_err("no object has id");
    let AzaJsonParseFailure::NoMatch {
        required_keys,
        recovered:
            Some(partial_json_repair::AzaJsonRecovery {
                value: recovered, ..
            }),
    } = failure.failure
    else {
        panic!("expected no-match with a recovered object");
    };
    assert_eq!(required_keys, [AzaJsonString::from("id")]);
    assert_eq!(canonical_of(&recovered), r#"{"kind":"first"}"#);
}

#[test]
fn streams_skip_rejected_roots_and_end_with_no_match() {
    let mut matching = AzaJsonStreamParser::new(parser());
    let rejected: Vec<_> = matching.feed(r#"[0] {"kind":"skip"} "#).collect();
    assert!(rejected.is_empty(), "rejected roots escaped: {rejected:?}");
    // Filtered roots never join a list, so an accepted root arrives at the feed that finishes it.
    // Drained whole: dropping an unfinished drain abandons the stream.
    let accepted: Vec<_> = matching.feed(r#"{"id":7}"#).collect();
    assert!(matches!(accepted.as_slice(), [Ok(_)]), "{accepted:?}");
    assert!(matching.end().next().is_none());

    let mut rejected = AzaJsonStreamParser::new(parser());
    rejected.feed(r#"[0] {"kind":"skip"}"#).for_each(drop);
    let last = rejected.end().next().expect("terminal no-match");
    assert!(
        matches!(last, Err(failed) if matches!(failed.failure, AzaJsonParseFailure::NoMatch { .. }))
    );
}

#[test]
fn fragment_delivery_refuses_root_filters_before_input_is_read() {
    let selected = parser()
        .select(vec![vec![AzaJsonPathSegment::Key("id".into())]])
        .expect("valid selector");
    let failure = selected
        .fragments()
        .expect_err("fragments escape before root acceptance");
    assert_eq!(failure.field, AzaJsonSelectorField::Fragments);
    assert_eq!(failure.reason, AzaJsonSelectorReason::RootFilter);
}

#[test]
fn selection_cannot_leak_matches_from_rejected_roots() {
    let selected = parser()
        .select(vec![vec![AzaJsonPathSegment::Key("name".into())]])
        .expect("valid selector");
    let matches = selected
        .parse(r#"{"name":"leak"} {"id":7,"name":"keep"}"#)
        .expect("first matching root")
        .value;
    assert_eq!(matches.len(), 1);
    assert_eq!(canonical_of(&matches[0].value), r#""keep""#);

    let failure = selected
        .parse(r#"{"name":"skip"}"#)
        .expect_err("no matching root");
    assert!(matches!(
        failure.failure,
        AzaJsonParseFailure::NoMatch { .. }
    ));
}

/// Root filters are answered after a clean direct read, so `parse` must return exactly what the
/// stepped operation (which always starts in recovery) returns, on clean, refused and damaged
/// roots alike: a damaged root is handed to recovery with the filters still to judge.
#[test]
fn direct_and_stepped_reads_agree_under_root_filters() {
    let inputs = [
        r#"{"id":1,"a":2}"#,
        r#"  {"a":2,"id":1}  "#,
        r#"{"a":2}"#,
        r#"[{"id":1}]"#,
        r#"{"x":{"id":1}}"#,
        r#"{"id":1,"id":2}"#,
        r#"{"__proto__":1,"id":2}"#,
        r#"{"id":1 "a":2}"#,
        r#"{"a":1 "id":2}"#,
        r#"{"a":1,}"#,
        r#"{"id":1,"a":[1,2,}"#,
        r#"{"a":1} {"id":2}"#,
        r#"{"id":1"#,
        "7",
    ];
    let parsers = [
        parser(),
        AzaJsonParser {
            required_keys: vec!["id".into(), "a".into()],
            ..AzaJsonParser::default()
        },
        AzaJsonParser {
            object_only: true,
            ..AzaJsonParser::default()
        },
        AzaJsonParser {
            required_keys: vec!["__proto__".into()],
            ..AzaJsonParser::default()
        },
        // A dropped or refused required key: recovery counts a key as it reads it, so a
        // policy that removes it later must not change the verdict on the strict route.
        AzaJsonParser {
            required_keys: vec!["__proto__".into(), "id".into()],
            on_dangerous_key: partial_json_repair::AzaJsonDangerousKeyPolicy::Drop,
            ..AzaJsonParser::default()
        },
        AzaJsonParser {
            required_keys: vec!["__proto__".into()],
            on_dangerous_key: partial_json_repair::AzaJsonDangerousKeyPolicy::Reject,
            ..AzaJsonParser::default()
        },
    ];
    for parser in &parsers {
        for input in inputs {
            let direct = parser.parse(input);
            let mut operation = parser.operation(input);
            let stepped = loop {
                match operation.step(core::num::NonZeroUsize::MIN) {
                    partial_json_repair::AzaJsonProgress::Paused(next) => operation = next,
                    partial_json_repair::AzaJsonProgress::Done(outcome) => break outcome,
                }
            };
            assert_eq!(
                format!("{direct:?}"),
                format!("{stepped:?}"),
                "{input} under {:?} {}",
                parser.required_keys,
                parser.object_only
            );
        }
    }
}

/// A clean single root a filter rejects is refused from the direct strict read, without a second
/// read: the answers below are what recovery gives, recorded before that shortcut existed.
#[test]
fn a_rejected_single_clean_root_answers_as_the_scanner_did() {
    let object_only = AzaJsonParser {
        object_only: true,
        ..AzaJsonParser::default()
    };
    for input in ["[1,{\"a\":2}]", "\"x\"", " [1] \n"] {
        let failed = object_only.parse(input).expect_err(input);
        assert!(
            matches!(&failed.failure, AzaJsonParseFailure::NoMatch { required_keys, recovered: None } if required_keys.is_empty()),
            "{input}: {failed:?}"
        );
        assert!(failed.diagnostics.is_none(), "{input}");
    }
    // A later object root is still found: the shortcut needs the rejected root to be the only one.
    assert!(object_only.parse("[1,2] {\"a\":1}").is_ok());
    let required = AzaJsonParser {
        required_keys: vec!["b".into(), "a".into()],
        ..AzaJsonParser::default()
    };
    let failed = required.parse("{\"a\":1}").expect_err("missing b");
    let AzaJsonParseFailure::NoMatch {
        required_keys,
        recovered: Some(recovered),
    } = &failed.failure
    else {
        panic!("object kept as the recovery: {failed:?}");
    };
    assert_eq!(required_keys.len(), 2);
    assert_eq!(
        partial_json_repair::canonical_of(&recovered.value),
        "{\"a\":1}"
    );
    assert!(recovered.completion.is_complete());
    assert!(matches!(
        required.parse("[1]").expect_err("array").failure,
        AzaJsonParseFailure::NoMatch {
            recovered: None,
            ..
        }
    ));
}
