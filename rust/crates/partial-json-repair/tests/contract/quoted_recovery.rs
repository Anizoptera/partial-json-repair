//! Escapes must not erase prior string damage or commit an undecided quote as content.
#![allow(
    clippy::disallowed_methods,
    reason = "tests judge by the standard library"
)]

use partial_json_repair::{
    AzaJsonDiagnosticsMode, AzaJsonFragment, AzaJsonParseFailure, AzaJsonParser,
    AzaJsonPathSegment, AzaJsonStreamParser, canonical_of,
};

#[test]
fn trailing_punctuation_keeps_the_value_and_respects_string_brackets() {
    for (input, want) in [
        (r#"[{"n":"a}"#, r#"[{"n":"a"}]"#),
        (r#"["hello]"#, r#"["hello"]"#),
        (r#"{a:1,"c":"v'}"#, r#"{"a":1,"c":"v"}"#),
        (r#"["code [x]"#, r#"["code [x]"]"#),
        (r#" "x',"#, r#""x""#),
        (r#""x",  "#, r#""x""#),
        ("1,", "1"),
        ("1,2", "[1,2]"),
        ("[\"a\n, \"b\"]", r#"["a","b"]"#),
        (r#"["x\q', "y"]"#, r#"["x\\q","y"]"#),
    ] {
        for diagnostics in [AzaJsonDiagnosticsMode::Off, AzaJsonDiagnosticsMode::On] {
            let parser = AzaJsonParser {
                diagnostics,
                ..Default::default()
            };
            let result = parser.parse(input).unwrap();
            assert_eq!(canonical_of(&result.value), want, "{input} {diagnostics:?}");
        }
    }
}

#[test]
fn unfinished_calls_keep_their_spelling_until_a_balanced_argument_is_known() {
    for (input, expected) in [
        (r#"{"id": ObjectId("507f""#, r#"{"id":"ObjectId(\"507f\""}"#),
        (r#"{"id": ObjectId("5"#, r#"{"id":"ObjectId(\"5"}"#),
        (r#"[ObjectId("a"#, r#"["ObjectId(\"a"]"#),
        (r#"{"id": f(x"#, r#"{"id":"f(x"}"#),
        (r#"{"id": n(x"#, r#"{"id":"n(x"}"#),
        (r#"{"id": ObjectId("5")}"#, r#"{"id":"5"}"#),
    ] {
        for diagnostics in [AzaJsonDiagnosticsMode::Off, AzaJsonDiagnosticsMode::On] {
            let parser = AzaJsonParser {
                diagnostics,
                ..Default::default()
            };
            let result = parser.parse(input).unwrap();
            assert_eq!(canonical_of(&result.value), expected, "{input}");
            assert_eq!(
                result.completion.unwrap().cut.is_some(),
                !input.ends_with('}')
            );
            for split in 0..=input.len() {
                let mut stream = AzaJsonStreamParser::new(parser.clone());
                let mut items: Vec<_> = stream.feed(&input[..split]).collect();
                items.extend(stream.feed(&input[split..]));
                items.extend(stream.end());
                assert_eq!(items.len(), 1);
                let item = items.pop().unwrap().unwrap();
                assert_eq!(canonical_of(&item.value), expected, "{input} at {split}");
                assert_eq!(
                    item.completion.unwrap().cut.is_some(),
                    !input.ends_with('}')
                );
            }
        }
    }
}

#[test]
fn quote_follower_work_and_input_pauses_preserve_the_same_string() {
    // The true closer follows a suspect apostrophe; whitespace must not commit either reading.
    let input = format!(
        "[\"a',b\\tc\"{}]",
        " ".repeat(2 * partial_json_repair::WHOLE_INPUT_SLICE + 1)
    );
    let expected = r#"["a',b\tc"]"#;
    let parser = AzaJsonParser::default();
    let mut operation = parser.operation(input.as_str());
    let completed = loop {
        match operation.step(core::num::NonZeroUsize::MIN) {
            partial_json_repair::AzaJsonProgress::Paused(next) => operation = next,
            partial_json_repair::AzaJsonProgress::Done(outcome) => {
                break outcome.expect("recovery");
            }
        }
    };
    assert_eq!(canonical_of(&completed.value), expected);
    for split in 0..=input.len() {
        let mut stream = AzaJsonStreamParser::new(parser.clone());
        let mut items: Vec<_> = stream.feed(&input[..split]).collect();
        items.extend(stream.feed(&input[split..]));
        items.extend(stream.end());
        assert_eq!(items.len(), 1, "split {split}");
        assert_eq!(
            canonical_of(&items[0].as_ref().expect("recovery").value),
            expected
        );
    }
}

#[test]
fn controls_before_escapes_are_repaired_or_refused_with_recovery() {
    let input = "[\"a\nb\\tc\"]";
    let repaired = r#"["a\nb\tc"]"#;
    let parser = AzaJsonParser::default();
    assert_eq!(
        parser.repair(input).expect("repair").value.as_str(),
        Some(repaired)
    );
    for diagnostics in [AzaJsonDiagnosticsMode::Off, AzaJsonDiagnosticsMode::On] {
        let strict = AzaJsonParser {
            repair_broken: false,
            diagnostics,
            ..parser.clone()
        };
        for split in 0..=input.len() {
            let mut stream = AzaJsonStreamParser::new(strict.clone());
            let mut items: Vec<_> = stream.feed(&input[..split]).collect();
            items.extend(stream.feed(&input[split..]));
            items.extend(stream.end());
            assert_eq!(items.len(), 1, "split {split}");
            let failed = items
                .pop()
                .expect("outcome")
                .expect_err("raw control refused");
            let AzaJsonParseFailure::PolicyRefused {
                recovered: Some(partial_json_repair::AzaJsonRecovery { value, .. }),
                issue,
            } = failed.failure
            else {
                panic!("typed refusal with recovered content");
            };
            assert_eq!(canonical_of(&value), repaired, "split {split}");
            assert_eq!(issue.refused, None);
        }
        assert!(strict.parse(input).is_err());
        assert!(strict.repair(input).is_err());
    }
}

#[test]
fn escapes_on_either_side_of_a_wrong_closer_preserve_recovery() {
    let parser = AzaJsonParser::default();
    // The matching double quote closes the string. The apostrophe and comma spell content.
    for (input, parsed) in [
        (r#"["a',b\tc" x]"#, r#"["a',b\tc","x"]"#),
        (r#"["a\tb',c" x]"#, r#"["a\tb',c","x"]"#),
        (r#"["a\tb',c"]"#, r#"["a\tb',c"]"#),
    ] {
        assert_eq!(
            canonical_of(&parser.parse(input).expect(input).value),
            parsed
        );
        for split in 0..=input.len() {
            let mut stream = AzaJsonStreamParser::new(parser.clone());
            let mut items: Vec<_> = stream.feed(&input[..split]).collect();
            items.extend(stream.feed(&input[split..]));
            items.extend(stream.end());
            assert_eq!(items.len(), 1, "{input}, split {split}");
            assert_eq!(
                canonical_of(&items[0].as_ref().expect(input).value),
                parsed,
                "{input}, split {split}"
            );
        }
    }
}

/// An extra word after the closing quote must not turn punctuation inside it into a separator.
/// Decode the output independently so whitespace and escape choices do not decide the test.
#[test]
fn wrong_closer_repair() {
    let parser = AzaJsonParser::default();
    for (input, expected) in [
        (r#"["a',b\tc" x]"#, vec!["a',b\tc", "x"]),
        (r#"["a\tb',c" x]"#, vec!["a\tb',c", "x"]),
        (r#"["a\tb',c"]"#, vec!["a\tb',c"]),
    ] {
        let repaired = parser.repair(input).expect(input).value;
        let actual: Vec<String> =
            serde_json::from_str(repaired.as_str().expect(input)).expect(input);
        assert_eq!(actual, expected, "{input}");
    }
}

#[test]
fn fragments_do_not_deliver_a_suffix_that_may_belong_to_another_member() {
    for (segment, input, expected) in [
        (AzaJsonPathSegment::Index(0), r#"["a',b\tc" x]"#, "a',b\tc"),
        (AzaJsonPathSegment::Index(0), r#"["a\tb',c" x]"#, "a\tb',c"),
        (AzaJsonPathSegment::Index(0), r#"["a\tb',c"]"#, "a\tb',c"),
        (
            AzaJsonPathSegment::Key("msg".into()),
            r#"{"msg":"a',b\tc" x}"#,
            "a',b\tc",
        ),
        (
            AzaJsonPathSegment::Key("msg".into()),
            r#"{"msg":"a\tb',c" x}"#,
            "a\tb',c",
        ),
        (
            AzaJsonPathSegment::Key("msg".into()),
            r#"{"msg":"a\tb',c"}"#,
            "a\tb',c",
        ),
    ] {
        let parser = AzaJsonParser::default()
            .select(vec![vec![segment]])
            .expect("selector")
            .fragments()
            .expect("fragment mode is compatible");
        for split in 0..=input.len() {
            let mut stream = parser.stream_parser();
            let mut units = Vec::new();
            for chunk in [&input[..split], &input[split..]] {
                for item in stream.feed(chunk) {
                    if let AzaJsonFragment::Data { text, .. } = item.expect("fragment").value {
                        units.extend(text.code_units());
                    }
                }
            }
            for item in stream.end() {
                if let AzaJsonFragment::Data { text, .. } = item.expect("tail").value {
                    units.extend(text.code_units());
                }
            }
            assert_eq!(
                units,
                expected.encode_utf16().collect::<Vec<_>>(),
                "{input}, split {split}"
            );
        }
    }
}

/// A quote inside prose closes its string only when what follows can follow a value or opens a
/// member with its colon (a missing comma); otherwise it is text. Reading `"no"` in
/// `He said "no".` as a member invented one the input never spelled: a wrong value that looks right.
#[test]
fn a_quote_followed_by_text_is_text() {
    let parser = AzaJsonParser::default();
    for (input, expected) in [
        (r#"{"t": "He said "no"."}"#, r#"{"t":"He said \"no\"."}"#),
        (
            r#"{"a": "say "hi" ok", "b": 1}"#,
            r#"{"a":"say \"hi\" ok","b":1}"#,
        ),
        (r#"["a "b" c", 2]"#, r#"["a \"b\" c",2]"#),
        // A missing comma still closes the string: its follower opens a member or item.
        (r#"{"a":"x" "b":1}"#, r#"{"a":"x","b":1}"#),
        (r#"["a" "b"]"#, r#"["a","b"]"#),
    ] {
        let whole = parser.parse(input).expect("recovery");
        assert_eq!(canonical_of(&whole.value), expected, "{input}");
        for split in 0..=input.len() {
            let mut stream = AzaJsonStreamParser::new(parser.clone());
            let mut items: Vec<_> = stream.feed(&input[..split]).collect();
            items.extend(stream.feed(&input[split..]));
            items.extend(stream.end());
            assert_eq!(
                canonical_of(&items[0].as_ref().expect("recovery").value),
                expected,
                "{input} split {split}"
            );
        }
    }
}

/// A string past a `fail_fast` retained bound recovers its decoded content, never its opening
/// quote or raw escapes: whole when the content fits the token room, else the prefix that fits.
#[test]
fn a_retained_stop_keeps_decoded_string_content() {
    use core::num::NonZeroUsize;
    let parser = AzaJsonParser {
        max_buffer: NonZeroUsize::new(1024).expect("nonzero"),
        max_retained: NonZeroUsize::new(8).expect("nonzero"),
        fail_fast: true,
        ..AzaJsonParser::default()
    };
    for (input, expected, at) in [
        (r#"["a "b" c", 2]"#, r#"["a \"b\" c"]"#, 1),
        (r#"["abcdefg", 2]"#, r#"["abcdefg"]"#, 1),
        (r#"["abcdefghij", 2]"#, r#"["abcdefg"]"#, 9),
        (r#"["a \"b\" c", 2]"#, r#"["a \"b\" c"]"#, 1),
    ] {
        let mut stream = AzaJsonStreamParser::new(parser.clone());
        let items: Vec<_> = stream.feed(input).collect();
        let [Err(failed)] = items.as_slice() else {
            panic!("{input}: one stop");
        };
        let partial_json_repair::AzaJsonParseFailure::LimitReached {
            at: Some(position),
            recovered: Some(recovered),
            ..
        } = &failed.failure
        else {
            panic!("{input}: a retained stop with recovery");
        };
        assert_eq!(canonical_of(&recovered.value), expected, "{input}");
        assert_eq!(position.offset, at, "{input}");
    }
}

/// Leaving a value out for the retained bound changes what is kept, never whether the input was
/// JSON: a caller who refuses the damage in that value still is refused, and a report still lists it.
#[test]
fn a_value_left_out_keeps_its_repairs_and_refusals() {
    use core::num::NonZeroUsize;
    use partial_json_repair::{AzaJsonDiagnosticsMode, AzaJsonRecoverSwitches, AzaJsonRepairKind};
    let long = |unit: &str| unit.repeat(5000);
    let inputs = [
        r#"["a "b" cdefghijkl", 2]"#.to_owned(),
        r#"{"a": "say "hi" ok there", "b": 1}"#.to_owned(),
        "[abcdefghijkl, 2]".to_owned(),
        r#"{"a": abcdefghijkl, "b": 1}"#.to_owned(),
        r#"{a: "abcdefghijkl", "b": 1}"#.to_owned(),
        "['abcdefghijkl', 2]".to_owned(),
        r#"["abcdefghijkl" 2]"#.to_owned(),
        r#"["abcdefgh\qijkl", 2]"#.to_owned(),
        r#"[ObjectId("abcdefghijkl"), 2]"#.to_owned(),
        "[1.2.3.4.5.6.7.8, 2]".to_owned(),
        r#"["abcdefg", [abc, 'q'], 2]"#.to_owned(),
        "[Trueabcdefghijk, 2]".to_owned(),
        r#"["abcdefghijkl", 2]"#.to_owned(),
        format!("[{}, 2]", long("x")),
        format!("[ObjectId(\"{}\"), 2]", long("x")),
        format!("[{}, 2]", long("1")),
        format!("[{}x, 2]", long("1")),
        format!("[{} y, 2]", long("1")),
        format!("[{} , 2]", long("1")),
        format!("[1.{0}.{0}, 2]", long("1")),
        format!("[1{0}e, 2]", long("1")),
        format!("[1{0}., 2]", long("1")),
        format!("[1.{0}.{0} y, 2]", long("1")),
        format!("[{} 7 , 2]", long("1")),
        format!("{{\"a\": {} b, \"c\": 2}}", long("1")),
    ];
    let read = |input: &str, step: usize, retained: usize, recover: AzaJsonRecoverSwitches| {
        let mut stream = AzaJsonStreamParser::new(AzaJsonParser {
            max_retained: NonZeroUsize::new(retained).expect("nonzero"),
            diagnostics: AzaJsonDiagnosticsMode::On,
            recover,
            ..AzaJsonParser::default()
        });
        let mut items = Vec::new();
        for piece in input.as_bytes().chunks(step) {
            items.extend(stream.feed(core::str::from_utf8(piece).expect("ASCII")));
        }
        items.extend(stream.end());
        assert_eq!(items.len(), 1, "{input:.40}: one root");
        let item = items.remove(0);
        let report = match &item {
            Ok(success) => &success.diagnostics,
            Err(failed) => &failed.diagnostics,
        };
        let mut kinds: Vec<_> = report
            .as_ref()
            .expect("a report")
            .repairs
            .iter()
            .filter(|repair| repair.kind != AzaJsonRepairKind::RetainedCut)
            .map(|repair| format!("{:?}", repair.kind))
            .collect();
        kinds.sort();
        (item.is_ok(), kinds)
    };
    let mut wrong = String::new();
    for input in &inputs {
        for recover in [
            AzaJsonParser::default().recover,
            AzaJsonRecoverSwitches::NONE,
        ] {
            let whole = read(input, input.len(), 1 << 20, recover);
            for step in [1, 3, 7, input.len()] {
                let bounded = read(input, step, 8, recover);
                if bounded != whole {
                    wrong += &format!("{input:.40} by {step}: {bounded:?}, not {whole:?}\n");
                }
            }
        }
    }
    assert!(wrong.is_empty(), "\n{wrong}");
}

/// A caller who fails at the retained bound learns where inside the value the read stopped.
#[test]
fn a_retained_stop_names_the_value_it_cut() {
    use core::num::NonZeroUsize;
    use partial_json_repair::{AzaJsonCutKind, AzaJsonParseFailure};
    for (input, step, path, kind, text) in [
        (
            r#"{"a": "say "hi" ok", "b": 1}"#,
            99,
            1,
            AzaJsonCutKind::String,
            None,
        ),
        (
            r#"{"a": "abcdefghijkl", "b": 1}"#,
            1,
            1,
            AzaJsonCutKind::String,
            None,
        ),
        (
            r#"{"a": [1, "abcdefghijkl", 2]}"#,
            1,
            2,
            AzaJsonCutKind::String,
            None,
        ),
        (r#"["abcdefg", 2]"#, 99, 0, AzaJsonCutKind::Between, None),
        (
            "[abcdefghijkl, 2]",
            1,
            1,
            AzaJsonCutKind::Missing,
            Some("abcdefg"),
        ),
        (
            r#"{"a": abcdefghijkl, "b": 1}"#,
            1,
            1,
            AzaJsonCutKind::Missing,
            Some("abcdef"),
        ),
    ] {
        let mut stream = AzaJsonStreamParser::new(AzaJsonParser {
            max_retained: NonZeroUsize::new(8).expect("nonzero"),
            fail_fast: true,
            ..AzaJsonParser::default()
        });
        let mut items = Vec::new();
        for piece in input.as_bytes().chunks(step) {
            items.extend(stream.feed(core::str::from_utf8(piece).expect("ASCII")));
        }
        let Some(Err(failed)) = items.first() else {
            panic!("{input}: a stop");
        };
        let AzaJsonParseFailure::LimitReached {
            recovered: Some(recovered),
            ..
        } = &failed.failure
        else {
            panic!("{input}: a retained stop with recovery");
        };
        let cut = recovered.completion.cut.as_ref().expect("a cut");
        assert_eq!(cut.kind, kind, "{input}");
        assert_eq!(cut.path.len(), path, "{input}: {:?}", cut.path);
        assert_eq!(cut.text.as_deref(), text, "{input}");
    }
}

#[test]
fn quoted_sentences_and_escaped_quotes_keep_their_values_at_every_split() {
    for (input, want) in [
        (r#""see {"a":1} here" and more"#, r#"{"a":1}"#),
        (r#"'see {"a":1} here' and more"#, r#"{"a":1}"#),
        (r#"\"see {"a":1} here\" and more"#, r#"{"a":1}"#),
        (r#"\\"y\\" }"#, r#""y""#),
        (r#"{"a":\\"}b\\"}"#, r#"{"a":"}b"}"#),
        // With nothing after it, the string is the value.
        (r#""see {} here""#, r#""see {} here""#),
    ] {
        let whole = AzaJsonParser::default().parse(input).unwrap();
        assert_eq!(canonical_of(&whole.value), want, "{input}");
        for split in 0..=input.len() {
            let mut stream = AzaJsonStreamParser::new(AzaJsonParser::default());
            let mut items: Vec<_> = stream.feed(&input[..split]).collect();
            items.extend(stream.feed(&input[split..]));
            items.extend(stream.end());
            let read: Vec<_> = items
                .into_iter()
                .map(|item| canonical_of(&item.unwrap().value))
                .collect();
            assert_eq!(read, [want], "{input} split at {split}");
        }
    }
}

fn told<Kept>(item: Result<String, AzaJsonParseFailure<'_, Kept>>) -> String {
    match item {
        Ok(value) => value,
        Err(AzaJsonParseFailure::NoJsonFound) => "none".into(),
        Err(_) => "another failure".into(),
    }
}

#[test]
fn a_fed_stream_ends_with_the_answer_whole_input_gets() {
    for input in [
        "“y” }",
        r#"\"y\""#,
        r#"\\"y\\","#,
        "&quot;y&quot;",
        "```\n“y”\n```",
        "“y”\n{\"a\":1}",
        "```json\n{\"a\":1}\n```",
        // No value: said once, never silently.
        "hello",
        "`y` }",
        "```\n```",
        " ",
    ] {
        let whole: Vec<_> = AzaJsonParser::default()
            .parse_many(input)
            .map(|item| told(item.map(|v| canonical_of(&v.value)).map_err(|e| e.failure)))
            .collect();
        let mut stream = AzaJsonStreamParser::new(AzaJsonParser::default());
        let mut fed: Vec<_> = stream.feed(input).collect();
        fed.extend(stream.end());
        let fed: Vec<_> = fed
            .into_iter()
            .map(|item| told(item.map(|v| canonical_of(&v.value)).map_err(|e| e.failure)))
            .collect();
        assert_eq!(fed, whole, "{input}");
        assert!(!fed.is_empty(), "{input}");

        let selected = AzaJsonParser::default()
            .select(vec![vec![AzaJsonPathSegment::Key("a".into())]])
            .unwrap();
        let whole: Vec<_> = selected
            .parse_many(input)
            .map(|item| {
                told(
                    item.map(|v| canonical_of(&v.value.value))
                        .map_err(|e| e.failure),
                )
            })
            .collect();
        let mut stream = selected.stream_parser();
        let mut fed: Vec<_> = stream.feed(input).collect();
        fed.extend(stream.end());
        let fed: Vec<_> = fed
            .into_iter()
            .map(|item| {
                told(
                    item.map(|v| canonical_of(&v.value.value))
                        .map_err(|e| e.failure),
                )
            })
            .collect();
        assert_eq!(fed, whole, "selected {input}");
    }
}
