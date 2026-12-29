//! Each option on damaged input, judged by what the option means applied to the known answer.

use core::fmt::Write as _;

use partial_json_repair::{
    AzaJsonDangerousKeyPolicy, AzaJsonDiagnosticsMode, AzaJsonDuplicateKeys, AzaJsonErrorKind,
    AzaJsonParseFailure, AzaJsonParser, AzaJsonPathSegment, AzaJsonRecoverSwitches,
    AzaJsonRepairKind, AzaJsonSwitchableRepair, canonical_of,
};

use super::{Answer, DAMAGE, read, tokens};

/// Repeats at two depths, a governed key at two depths, and one inside a value a repeat replaces.
const KEYED: &str = r#"{"id":1,"x":{"secret":1,"k":[1,{"id":2,"id":3}]},"id":{"a":1,"secret":2},"secret":[1,{"q":2}],"z":"v"}"#;

fn members(
    answer: Answer,
    change: &impl Fn(Vec<(String, Answer)>) -> Vec<(String, Answer)>,
) -> Answer {
    match answer {
        Answer::List(items) => Answer::List(
            items
                .into_iter()
                .map(|item| members(item, change))
                .collect(),
        ),
        Answer::Members(all) => Answer::Members(
            change(all)
                .into_iter()
                .map(|(key, value)| (key, members(value, change)))
                .collect(),
        ),
        other => other,
    }
}

fn resolved(all: Vec<(String, Answer)>) -> Vec<(String, Answer)> {
    let mut kept: Vec<(String, Answer)> = Vec::new();
    for (key, value) in all {
        match kept.iter_mut().find(|(seen, _)| *seen == key) {
            Some((_, old)) => *old = value,
            None => kept.push((key, value)),
        }
    }
    kept
}

fn dropped(all: Vec<(String, Answer)>) -> Vec<(String, Answer)> {
    all.into_iter().filter(|(key, _)| key != "secret").collect()
}

fn rejected(all: Vec<(String, Answer)>) -> Vec<(String, Answer)> {
    if all.iter().any(|(key, _)| key == "secret") {
        Vec::new()
    } else {
        all
    }
}

fn unskipped(all: Vec<(String, Answer)>) -> Vec<(String, Answer)> {
    all.into_iter().filter(|(key, _)| key != "k").collect()
}

fn same(all: Vec<(String, Answer)>) -> Vec<(String, Answer)> {
    all
}

fn default() -> AzaJsonParser {
    AzaJsonParser::default()
}

fn governed(policy: AzaJsonDangerousKeyPolicy) -> AzaJsonParser {
    AzaJsonParser {
        on_dangerous_key: policy,
        custom_dangerous_keys: vec!["secret".into()],
        ..default()
    }
}

/// The value a call hands back, from a success or beside a refusal, and whether it was refused.
fn delivered(parser: &AzaJsonParser, input: &str) -> Result<(Answer, bool), String> {
    let (value, refused) = match parser.parse(input) {
        Ok(success) => (canonical_of(&success.value), false),
        Err(failed) => match failed.failure {
            AzaJsonParseFailure::PolicyRefused {
                recovered: Some(recovered),
                ..
            } => (canonical_of(&recovered.value), true),
            other => return Err(format!("{other:?}")),
        },
    };
    Ok((read(&value.replace("#undef", "null")), refused))
}

fn repaired(parser: &AzaJsonParser, input: &str) -> Result<Answer, String> {
    let text = parser
        .repair(input)
        .map_err(|e| format!("{:?}", e.failure))?;
    let text = text.value.as_str().ok_or("lone surrogate")?.to_owned();
    serde_json::from_str(&text).map_err(|error| format!("{error}: {text}"))
}

type Change = fn(Vec<(String, Answer)>) -> Vec<(String, Answer)>;

#[test]
fn a_member_option_means_the_same_on_damaged_input() {
    let cases: [(&str, AzaJsonParser, Change, Change, bool); 7] = [
        (
            "resolve",
            AzaJsonParser {
                duplicate_keys: AzaJsonDuplicateKeys::Resolve,
                ..default()
            },
            resolved,
            same,
            false,
        ),
        (
            "drop",
            governed(AzaJsonDangerousKeyPolicy::Drop),
            dropped,
            same,
            false,
        ),
        (
            "reject",
            governed(AzaJsonDangerousKeyPolicy::Reject),
            rejected,
            same,
            true,
        ),
        (
            "resolve and drop",
            AzaJsonParser {
                duplicate_keys: AzaJsonDuplicateKeys::Resolve,
                ..governed(AzaJsonDangerousKeyPolicy::Drop)
            },
            resolved,
            dropped,
            false,
        ),
        (
            "skip",
            AzaJsonParser {
                skip: vec![vec![
                    AzaJsonPathSegment::AnyDepth,
                    AzaJsonPathSegment::Key("k".into()),
                ]]
                .into(),
                ..default()
            },
            unskipped,
            same,
            false,
        ),
        (
            "skip and resolve",
            AzaJsonParser {
                skip: vec![vec![
                    AzaJsonPathSegment::AnyDepth,
                    AzaJsonPathSegment::Key("k".into()),
                ]]
                .into(),
                duplicate_keys: AzaJsonDuplicateKeys::Resolve,
                ..default()
            },
            unskipped,
            resolved,
            false,
        ),
        (
            "required key",
            AzaJsonParser {
                required_keys: vec!["z".into()],
                ..default()
            },
            same,
            same,
            false,
        ),
    ];
    let mut wrong = String::new();
    let tokens = tokens(KEYED);
    for (name, parser, first, second, refused) in &cases {
        let want = members(members(read(KEYED), first), second);
        for &(kind, damage) in DAMAGE {
            for site in 0..tokens.len() {
                let Some(input) = damage(KEYED, &tokens, site) else {
                    continue;
                };
                let got = delivered(parser, &input);
                if got != Ok((want.clone(), *refused)) {
                    writeln!(wrong, "parse {name} | {kind} | {input}\n  {got:?}").unwrap();
                }
                if *refused {
                    continue;
                }
                // `skip` says which values to build; the text keeps every member.
                let text = if parser.skip.is_empty() {
                    want.clone()
                } else {
                    members(read(KEYED), second)
                };
                let got = repaired(parser, &input);
                if got != Ok(text) {
                    writeln!(wrong, "repair {name} | {kind} | {input}\n  {got:?}").unwrap();
                }
            }
        }
    }
    assert!(wrong.is_empty(), "{}", &wrong[..wrong.len().min(6000)]);
}

/// One input, the parser, and what `parse` and `repair` give.
type Case = (
    &'static str,
    fn() -> AzaJsonParser,
    &'static str,
    &'static str,
);

#[test]
fn a_text_option_applies_to_damaged_input() {
    let suffix = || AzaJsonParser {
        cut_suffix: "…".into(),
        ..default()
    };
    let safe = || AzaJsonParser {
        safe_text: true,
        ..default()
    };
    let script = || AzaJsonParser {
        keep_script_escapes: true,
        ..default()
    };
    let cases: &[Case] = &[
        (r#"{"a":"x"#, suffix, r#"{"a":"x…"}"#, r#"{"a":"x…"}"#),
        (
            r#"{"a": "x\ny"#,
            suffix,
            r#"{"a":"x\ny…"}"#,
            r#"{"a": "x\ny…"}"#,
        ),
        (r#"["#, suffix, "[]", "[]"),
        (r#"{"a":1,"b"#, suffix, r#"{"a":1}"#, r#"{"a":1}"#),
        (r"[12", suffix, "[12]", "[12]"),
        (
            "{'a\u{200b}':'x\u{202e}y',}",
            safe,
            r#"{"a":"xy"}"#,
            r#"{"a":"xy"}"#,
        ),
        (r#"{"a\u200b":1}"#, safe, r#"{"a":1}"#, r#"{"a":1}"#),
        (
            r"['\x41\n', 1,]",
            script,
            r#"["\\x41\n",1]"#,
            r#"["\\x41\n", 1]"#,
        ),
    ];
    for &(input, parser, value, text) in cases {
        let parser = parser();
        let parsed = parser.parse(input).expect(input);
        assert_eq!(read(&canonical_of(&parsed.value)), read(value), "{input}");
        let repaired = parser.repair(input).expect(input);
        assert_eq!(repaired.value.as_str(), Some(text), "{input}");
    }
}

/// A key policy names the key it refused, by its place in the source.
/// The two readings a caller has to ask for: both leave the default answer as it is.
#[test]
fn an_optional_reading_changes_only_what_it_names() {
    let mut wrong = String::new();
    for (kind, input, plain, asked) in [
        // The break may be the string's own text.
        (
            AzaJsonSwitchableRepair::GuessedStringEnd,
            "{\"a\": \"x\n b: 2, \"c\": 3}",
            Some(r#"{"a":"x\n b: 2","c":3}"#),
            Some(r#"{"a":"x","b":2,"c":3}"#),
        ),
        (
            AzaJsonSwitchableRepair::GuessedStringEnd,
            "{\"a\": \"x\n b: 2",
            Some(r#"{"a":"x\n b: 2"}"#),
            Some(r#"{"a":"x","b":2}"#),
        ),
        // Text follows the break, or a later quote closes the string.
        (
            AzaJsonSwitchableRepair::GuessedStringEnd,
            "{\"a\": \"x\nhello world",
            Some(r#"{"a":"x\nhello world"}"#),
            Some(r#"{"a":"x\nhello world"}"#),
        ),
        (
            AzaJsonSwitchableRepair::GuessedStringEnd,
            "{\"a\": \"line1\n}, said he\", \"b\": 1}",
            Some(r#"{"a":"line1\n}, said he","b":1}"#),
            Some(r#"{"a":"line1\n}, said he","b":1}"#),
        ),
        (
            AzaJsonSwitchableRepair::UnquotedRootString,
            "Sorry",
            None,
            Some(r#""Sorry""#),
        ),
        (
            AzaJsonSwitchableRepair::UnquotedRootString,
            "1.2.3",
            None,
            Some(r#""1.2.3""#),
        ),
        (
            AzaJsonSwitchableRepair::UnquotedRootString,
            "see {\"a\":1}",
            Some(r#"{"a":1}"#),
            Some(r#"{"a":1}"#),
        ),
    ] {
        let parser = AzaJsonParser {
            recover: AzaJsonRecoverSwitches::DEFAULT.with(kind),
            ..default()
        };
        for (name, parser, want) in [("default", default(), plain), ("asked", parser, asked)] {
            let got = delivered(&parser, input).map(|(answer, _)| answer).ok();
            if got != want.map(read) {
                writeln!(wrong, "{name} {input:?}\n  got  {got:?}\n  want {want:?}").unwrap();
            }
        }
    }
    assert!(wrong.is_empty(), "{wrong}");
}

#[test]
fn a_refused_key_is_named_where_it_stands() {
    let input = r#"[{"a":1,}, {"b":{secret:2}, "c":3}]"#;
    let failed = governed(AzaJsonDangerousKeyPolicy::Reject)
        .parse(input)
        .expect_err("a refused key");
    let AzaJsonParseFailure::PolicyRefused { issue, recovered } = failed.failure else {
        panic!("{:?}", failed.failure);
    };
    assert_eq!(issue.kind, AzaJsonErrorKind::DangerousKey);
    assert_eq!(issue.at.offset, input.find("secret").unwrap());
    assert_eq!(issue.path.len(), 3, "{:?}", issue.path);
    assert_eq!(
        canonical_of(&recovered.expect("the rest").value),
        r#"[{"a":1},{"b":{},"c":3}]"#
    );

    let input = r#"{"a":1, "a":2,}"#;
    let strict = AzaJsonParser {
        duplicate_keys: AzaJsonDuplicateKeys::Resolve,
        recover: AzaJsonRecoverSwitches::DEFAULT.without(AzaJsonSwitchableRepair::DuplicateKey),
        ..default()
    };
    let failed = strict.parse(input).expect_err("a repeated key");
    let AzaJsonParseFailure::PolicyRefused { issue, recovered } = failed.failure else {
        panic!("{:?}", failed.failure);
    };
    assert_eq!(issue.refused, Some(AzaJsonSwitchableRepair::DuplicateKey));
    assert_eq!(issue.at.offset, 8);
    assert_eq!(
        canonical_of(&recovered.expect("the rest").value),
        r#"{"a":2}"#
    );
}

/// Many roots a filter turns down cost in proportion to their number.
#[test]
fn a_root_filter_finds_a_damaged_root_among_many() {
    let parser = AzaJsonParser {
        required_keys: vec!["id".into()],
        locations: true,
        ..default()
    };
    let input = format!(
        "{}{{id:7,}} {{\"id\":8}}",
        "{\"n\":[1,2,]}\n".repeat(20_000)
    );
    let found = parser.parse(input.as_str()).expect("the root with an id");
    assert_eq!(canonical_of(&found.value), r#"{"id":7}"#);
    let span = found.span.expect("locations asked for");
    assert_eq!(&input[span.start.offset..span.end.offset], "{id:7,}");
    assert!(found.more);
}

/// A repair, by its kind and where it starts.
type Met = Vec<(AzaJsonSwitchableRepair, usize)>;

/// What a report says was repaired and refused, and whether the read went on to the end.
fn reported(parser: &AzaJsonParser, input: &str) -> (Met, Met, bool) {
    let report = match parser.parse(input) {
        Ok(success) => success.diagnostics,
        Err(failed) => failed.diagnostics,
    }
    .expect("a report was asked for");
    let repairs = report
        .repairs
        .iter()
        .filter_map(|repair| match repair.kind {
            AzaJsonRepairKind::Switchable(kind) => Some((kind, repair.at.offset)),
            _ => None,
        });
    let refusals = report
        .errors
        .iter()
        .filter_map(|error| Some((error.refused?, error.at.offset)));
    (repairs.collect(), refusals.collect(), report.scan_complete)
}

/// Asking for a report changes no value; switching the repairs off refuses exactly what the report
/// lists and keeps the value; a limit of one error stops at the first of them.
#[test]
fn a_report_names_what_a_strict_caller_refuses() {
    let on = AzaJsonParser {
        diagnostics: AzaJsonDiagnosticsMode::On,
        ..default()
    };
    let strict = AzaJsonParser {
        recover: AzaJsonRecoverSwitches::NONE,
        ..on.clone()
    };
    let first = AzaJsonParser {
        max_errors: core::num::NonZeroUsize::MIN,
        ..strict.clone()
    };
    let mut wrong = String::new();
    let tokens = tokens(KEYED);
    for &(kind, damage) in DAMAGE {
        for site in 0..tokens.len() {
            let Some(input) = damage(KEYED, &tokens, site) else {
                continue;
            };
            let plain = delivered(&default(), &input);
            let (repairs, _, complete) = reported(&on, &input);
            let (_, refusals, _) = reported(&strict, &input);
            let (_, stopped, went_on) = reported(&first, &input);
            let problem = if delivered(&on, &input) != plain {
                "the report changed the value"
            } else if !complete {
                "the read did not reach the end"
            } else if repairs.iter().any(|repair| !refusals.contains(repair)) {
                "a repair is not refused"
            } else if delivered(&strict, &input).map(|(value, refused)| (value, !refused))
                != plain.map(|(value, _)| (value, refusals.is_empty()))
            {
                "refusing lost the value"
            } else if stopped[..] != refusals[..refusals.len().min(1)]
                || went_on != stopped.is_empty()
            {
                "the first error did not stop the read"
            } else {
                continue;
            };
            writeln!(
                wrong,
                "{kind} | {problem} | {input}\n  {repairs:?}\n  {refusals:?}\n  {stopped:?}"
            )
            .unwrap();
        }
    }
    assert!(wrong.is_empty(), "{}", &wrong[..wrong.len().min(6000)]);
}
