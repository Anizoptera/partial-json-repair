use partial_json_repair::{self as pjr, AzaJsonParser};
use serde_json::{Value, json};

static OPTIONS: std::sync::LazyLock<AzaJsonParser> =
    std::sync::LazyLock::new(AzaJsonParser::default);

#[test]
fn recovery_deliveries_respect_disabled_repairs() {
    let parser = AzaJsonParser {
        recover: OPTIONS
            .recover
            .without(pjr::AzaJsonSwitchableRepair::TrailingComma),
        ..OPTIONS.clone()
    };
    for text in ["[1,]", r#"Answer: {"a":1,}"#] {
        assert!(OPTIONS.parse(text).is_ok(), "{text}");
        for error in [
            parser.parse(text).unwrap_err(),
            parser.repair(text).unwrap_err(),
        ] {
            assert!(
                matches!(
                    error.failure,
                    pjr::AzaJsonParseFailure::PolicyRefused {
                        recovered: Some(_),
                        ..
                    }
                ),
                "{text}"
            );
        }
    }
}

pub(super) fn check_stepped(
    name: &str,
    input: &[u8],
    direct: &pjr::AzaJsonSuccess<'_, pjr::AzaJsonString<'_>>,
) {
    let mut operation = OPTIONS.repair_operation(input);
    let stepped = loop {
        match operation.step(core::num::NonZeroUsize::MIN) {
            pjr::AzaJsonProgress::Paused(next) => operation = next,
            pjr::AzaJsonProgress::Done(value) => break value.unwrap(),
        }
    };
    // Where a missing separator goes among spaces is each reader's own; the JSON is one.
    let json = |text: &pjr::AzaJsonString<'_>| {
        serde_json::from_str::<serde_json::Value>(text.as_str().unwrap()).unwrap()
    };
    assert_eq!(
        json(&direct.value),
        json(&stepped.value),
        "stepped repair of {name}"
    );
    assert_eq!(
        direct.completion, stepped.completion,
        "stepped repair of {name}"
    );
}

#[test]
fn recovery_deliveries_json5() {
    // Concatenated snippets contain duplicates and ambiguous boundaries.
    // Pin source witnesses without treating a normalized map as an oracle.
    const SETUP: &str = "Unset BENCH_FILES and run bun scripts/rust/cargo.ts test --locked --target-dir rust/target/commit --manifest-path rust/Cargo.toml -p partial-json-repair --all-features --test contract recovery_deliveries";
    let dir = std::env::var_os("BENCH_FILES").expect(SETUP);
    let parser = AzaJsonParser {
        diagnostics: pjr::AzaJsonDiagnosticsMode::On,
        ..OPTIONS.clone()
    };
    for (case, cut) in [("json5-valid.json", false), ("json5-invalid.json", true)] {
        let path = std::path::Path::new(&dir).join(case);
        let text = std::fs::read_to_string(&path)
            .unwrap_or_else(|e| panic!("{}: {e}. {SETUP}", path.display()));
        let input = text.as_bytes();
        let check = |text: &str, completion: Option<pjr::AzaJsonCompletion>| {
            assert_eq!(completion.unwrap().cut.is_some(), cut, "{case}");
            let tree = serde_json::from_str::<Value>(text).unwrap();
            // Snippets are concatenated in filename order. Other files can shift these offsets.
            let mut items = tree.as_array().unwrap().iter();
            if cut {
                let pair = json!([true, false]);
                assert!(items.any(|v| v == &pair), "{case}: missing boolean pair");
                return;
            }
            let triple = json!([true, false, null]);
            assert!(
                items.any(|v| v == &triple),
                "{case}: missing boolean/null array"
            );
            let record = items
                .find(|v| v.get("hex").is_some())
                .expect("missing hex record");
            assert_eq!(record["hex"], 3735928559_u64);
            assert_eq!(record["half"], 0.5);
            assert_eq!(record["this"], "is a multi-line string");
            let unicode = items
                .find_map(|v| v.get("ümlåût"))
                .expect("missing Unicode key");
            assert_eq!(unicode, "that's not really an ümlaüt, but this is");
        };
        for options in [&*OPTIONS, &parser] {
            let parsed = options.parse(input).unwrap();
            assert_eq!(
                parsed.diagnostics.is_some(),
                options.diagnostics == pjr::AzaJsonDiagnosticsMode::On,
                "{case}"
            );
            check(
                &pjr::to_string(&parsed.value.root()).unwrap(),
                parsed.completion,
            );
        }
        let fixed = OPTIONS.repair(input).unwrap();
        check_stepped(case, input, &fixed);
        check(fixed.value.as_str().unwrap(), fixed.completion);
    }
}

/// A list nobody bracketed keeps the records it read, whatever becomes of a later one and whatever
/// its first item is.
#[test]
fn recovery_deliveries_keep_the_records_of_an_unbracketed_list() {
    let cases = [
        (
            r#"[1],{"b":2},{"c",{"d":1}"#,
            json!([[1], {"b": 2}, {}, {"d": 1}]),
        ),
        (r#"[1],[2],{"c",[4],[5]"#, json!([[1], [2], {}, [4], [5]])),
        (
            r#"{"a":1},{"b":2},{"c",{"d":1}"#,
            json!([{"a": 1}, {"b": 2}, {}, {"d": 1}]),
        ),
        (
            "[1],{\"b\":2},{\"c\":3}\nDone.",
            json!([[1], {"b": 2}, {"c": 3}]),
        ),
        (r#"[1],{"b":2} and"#, json!([[1], {"b": 2}])),
    ];
    let read = |text: &str| -> Value {
        serde_json::from_str(&pjr::canonical_of(&OPTIONS.parse(text).expect(text).value))
            .expect(text)
    };
    for (text, expected) in cases {
        assert_eq!(read(text), expected, "{text}");
        let many: Vec<Value> = OPTIONS
            .parse_many(text)
            .map(|value| {
                serde_json::from_str(&pjr::canonical_of(&value.expect(text).value)).expect(text)
            })
            .collect();
        assert_eq!(many, [expected], "{text}");
    }
}

/// A reply that broke off and was written once more from its start, joined by the caller: both are
/// handed over, and the key it broke off in is nobody's. An opener of another object stays what it was.
#[test]
fn recovery_deliveries_keep_both_parts_of_a_reply_that_starts_again() {
    let whole = json!({"steps": [{"n": "Add", "result": "5"}], "x": "5"});
    let again = r#"{"steps":[{"n":"Add","result":"5"}],"x":"5"}"#;
    let spaced = "{\n  \"steps\": [{\"n\": \"Add\", \"result\": \"5\"}],\n  \"x\": \"5\"\n}";
    let mut cases: Vec<(String, Vec<Value>)> = Vec::new();
    for again in [again, spaced] {
        let begun = json!({"steps": [{"n": "Add"}]});
        cases.push((
            format!(r#"{{"steps":[{{"n":"Add","resu{again}"#),
            vec![begun, whole.clone()],
        ));
        let begun = json!({"steps": [1]});
        for cut in [r#","x"#, r#",""#, ",", r#", "a\n"#] {
            cases.push((
                format!(r#"{{"steps":[1]{cut}{again}"#),
                vec![begun.clone(), whole.clone()],
            ));
        }
    }
    cases.push((
        r#"{"id":1,"rows":[{"id":2, {"id":3}]}"#.into(),
        vec![json!({"id": 1, "rows": [{"id": 2}, {"id": 3}]})],
    ));
    for (text, expected) in &cases {
        let text = text.as_str();
        let read = |value: pjr::AzaJsonStreamItem<'_>| -> Value {
            serde_json::from_str(&pjr::canonical_of(&value.expect(text).value)).expect(text)
        };
        let many: Vec<Value> = OPTIONS.parse_many(text).map(read).collect();
        assert_eq!(&many, expected, "{text}");
        for at in 0..=text.len() {
            let mut stream = pjr::AzaJsonStreamParser::new(OPTIONS.clone());
            let mut got: Vec<Value> = stream.feed(&text[..at]).map(read).collect();
            got.extend(stream.feed(&text[at..]).map(read));
            got.extend(stream.end().map(read));
            assert_eq!(&got, expected, "{at} of {text}");
        }
    }
}
