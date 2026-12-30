//! A bounded stream lets go of text it has read. What it says about that text stays right.

use partial_json_repair::{
    AzaJsonCanonical, AzaJsonDangerousKeyPolicy, AzaJsonDiagnosticsMode, AzaJsonMatch,
    AzaJsonOutcome, AzaJsonParseFailure, AzaJsonParser, AzaJsonPathSegment, AzaJsonPosition,
    AzaJsonStreamParser, canonical_of,
};

const CHUNK: usize = 700;

/// Where a place in a chunk stands in the whole input.
fn place(at: &AzaJsonPosition) -> usize {
    at.chunk().unwrap_or(0) * CHUNK + at.offset
}

/// What a read tells of each value: the value, every repair and refusal with its place, and where
/// the value stands.
fn told<V: AzaJsonCanonical>(item: AzaJsonOutcome<'_, V, AzaJsonParseFailure<'_>>) -> Vec<String> {
    let (mut lines, report) = match item {
        Ok(read) => (
            vec![
                canonical_of(&read.value),
                format!(
                    "{:?}",
                    read.span.map(|span| (place(&span.start), place(&span.end)))
                ),
            ],
            read.diagnostics,
        ),
        Err(failed) => {
            let line = match &failed.failure {
                AzaJsonParseFailure::PolicyRefused { issue, .. } => format!(
                    "refused {:?} {} {} {} {:?} {:?}",
                    issue.kind,
                    place(&issue.at),
                    issue.line,
                    issue.column,
                    issue.context,
                    issue.path
                ),
                AzaJsonParseFailure::StreamClosed => return Vec::new(),
                other => format!("{other:?}").chars().take(300).collect(),
            };
            (vec![line], failed.diagnostics)
        }
    };
    if let Some(report) = report {
        lines.extend(
            report
                .repairs
                .iter()
                .map(|repair| format!("{:?} {} {:?}", repair.kind, place(&repair.at), repair.path)),
        );
        lines.extend(report.errors.iter().map(|error| {
            format!(
                "{:?} {} {} {} {:?} {:?}",
                error.kind,
                place(&error.at),
                error.line,
                error.column,
                error.context,
                error.path
            )
        }));
        lines.push(format!(
            "{:?} {:?}",
            report.repairs_by_kind, report.blocked_keys
        ));
    }
    lines
}

#[test]
fn what_is_told_of_text_let_go_is_what_a_whole_read_tells() {
    let rows = |row: &str| {
        (0..400)
            .map(|n| row.replace('#', &n.to_string()))
            .collect::<Vec<_>>()
            .join(",\n")
    };
    let long = "some text, \\u0041 and é ".repeat(600);
    let inputs = [
        format!(
            "[1]\n{{'first': 1, \"rows\": [{}], \"constructor\": 1, \"last\": tru}}\n",
            rows("{\"id\":#,'name':\"row #\", \"id\": 2}")
        ),
        format!(
            "{{\"__proto__\": {{}}, \"rows\": [{}]}}",
            rows("{\"id\":#}")
        ),
        format!("{{\"rows\": [{}], \"constructor\": 3}}", rows("{id:#,}")),
        format!("{{\"text\": '{long}', \"b\": 1,}}"),
        format!("{{\"text\": \"{long}, \"b\": 1}}"),
        format!("{{\"text\": {long}, \"b\": 01}}"),
        format!(
            "{{\"\u{200b}k\": 1, \"rows\": [{}], \"z\": \"a\u{200b}b\"",
            rows("\"r#\"")
        ),
    ];
    let base = AzaJsonParser {
        max_retained: core::num::NonZeroUsize::new(1 << 20).unwrap(),
        ..AzaJsonParser::default()
    };
    let mut settings = Vec::new();
    for (locations, diagnostics) in [
        (false, AzaJsonDiagnosticsMode::Off),
        (true, AzaJsonDiagnosticsMode::Off),
        (true, AzaJsonDiagnosticsMode::On),
    ] {
        for on_dangerous_key in [
            AzaJsonDangerousKeyPolicy::Keep,
            AzaJsonDangerousKeyPolicy::Drop,
            AzaJsonDangerousKeyPolicy::Reject,
        ] {
            for safe_text in [false, true] {
                settings.push(AzaJsonParser {
                    locations,
                    diagnostics,
                    on_dangerous_key,
                    safe_text,
                    ..base.clone()
                });
            }
        }
        settings.push(AzaJsonParser {
            locations,
            diagnostics,
            ..AzaJsonParser {
                max_retained: base.max_retained,
                ..AzaJsonParser::strict()
            }
        });
    }
    let mut wrong = Vec::new();
    for parser in &settings {
        for input in &inputs {
            let whole: Vec<_> = parser.parse_many(input.as_str()).flat_map(told).collect();
            let read = std::panic::catch_unwind(|| {
                let mut stream = AzaJsonStreamParser::new(parser.clone());
                let mut got = Vec::new();
                for chunk in input.as_bytes().chunks(CHUNK) {
                    got.extend(stream.feed(chunk).flat_map(told));
                }
                got.extend(stream.end().flat_map(told));
                got
            });
            let name = format!(
                "at {} {:?} {:?} safe {} {}",
                parser.locations,
                parser.diagnostics,
                parser.on_dangerous_key,
                parser.safe_text,
                &input[..30]
            );
            match read {
                Err(_) => wrong.push(format!("{name}: panicked")),
                Ok(got) if got != whole => {
                    let at = got
                        .iter()
                        .zip(&whole)
                        .position(|(a, b)| a != b)
                        .unwrap_or(got.len().min(whole.len()));
                    let short = |line: Option<&String>| {
                        line.map(|line| line.chars().take(200).collect::<String>())
                    };
                    wrong.push(format!(
                        "{name}: line {at}\n  {:?}\n  {:?}",
                        short(got.get(at)),
                        short(whole.get(at))
                    ));
                }
                Ok(_) => {}
            }
        }
    }
    assert!(wrong.is_empty(), "{}\n{}", wrong.len(), wrong.join("\n"));
}

#[test]
fn a_view_places_a_match_past_what_its_settings_leave_out() {
    use AzaJsonPathSegment::Key;
    let input = r#"{"a":1,"s":{"x":[]},"a":2,"b":{"c":3,"s":{"y":0}},"d":[4"#;
    let key = |key: &'static str| Key(key.into());
    let parser = AzaJsonParser {
        locations: true,
        skip: vec![vec![key("s")], vec![key("b"), key("s")]].into(),
        ..AzaJsonParser::default()
    }
    .select(vec![vec![key("a")], vec![key("b")]])
    .unwrap();
    let texts = |matches: Vec<(usize, usize)>| {
        let texts = matches.into_iter().map(|(from, to)| &input[from..to]);
        texts.collect::<Vec<_>>()
    };
    let expected = ["2", r#"{"c":3,"s":{"y":0}}"#];
    let mut stream = parser.stream_parser().viewed();
    assert_eq!(stream.feed(input).count(), 0);
    let view = stream.view().expect("no refusal").expect("a value is open");
    let spans = view.value.iter().map(|found| found.span.unwrap());
    assert_eq!(
        texts(spans.map(|s| (place(&s.start), place(&s.end))).collect()),
        expected
    );
    let whole = parser.parse_many(input).map(|read| {
        let span = read.unwrap().value.span.unwrap();
        (place(&span.start), place(&span.end))
    });
    assert_eq!(texts(whole.collect()), expected);
}

/// Each match, its place, and everything its report tells.
fn picked<V: AzaJsonCanonical + core::fmt::Debug>(
    item: AzaJsonOutcome<
        '_,
        AzaJsonMatch<'_, V>,
        AzaJsonParseFailure<'_, Vec<AzaJsonMatch<'_, V>>>,
    >,
) -> Vec<String> {
    match item {
        Ok(read) => vec![format!(
            "{} {:?} {:?}",
            canonical_of(&read.value.value),
            read.value.path,
            read.value
                .span
                .map(|span| (place(&span.start), place(&span.end)))
        )],
        Err(failed) => match &failed.failure {
            AzaJsonParseFailure::PolicyRefused { issue, .. } => vec![format!(
                "refused {:?} {} {} {} {:?} {:?}",
                issue.kind,
                place(&issue.at),
                issue.line,
                issue.column,
                issue.context,
                issue.path
            )],
            other => vec![format!("{other:?}").chars().take(300).collect()],
        },
    }
}

#[test]
fn selected_values_stand_where_a_whole_read_finds_them() {
    use AzaJsonPathSegment::{Any, AnyDepth, Index, Key};
    let rows = |row: &str| {
        (0..400)
            .map(|n| row.replace('#', &n.to_string()))
            .collect::<Vec<_>>()
            .join(",\n")
    };
    let long = "some text, \\u0041 and é ".repeat(600);
    let inputs = [
        format!(
            "{{'first': 1, \"rows\": [{}], \"last\": tru}}\n[7,8]",
            rows("{\"id\":#,'name':\"row #\", 'deep': {'id': [#, 2]}}")
        ),
        format!(
            "{{\"__proto__\": {{'id': 1}}, \"rows\": [{}], 'id': 9}}",
            rows("{\"id\":#, 'x': [1,{'constructor': 5, 'id':3}]}")
        ),
        format!("{{\"text\": '{long}', \"id\": [1,], 'b': {{'id': '{long}'}}}}"),
        format!("[{}]", rows("[#, {id:#,}, 'x' /* c */]")),
    ];
    let key = |key: &'static str| Key(key.into());
    let selections = [
        vec![vec![AnyDepth, key("id")]],
        vec![vec![key("rows"), Index(257)], vec![key("id")]],
        vec![vec![Index(399), Any], vec![key("text")]],
    ];
    let mut wrong = Vec::new();
    for on_dangerous_key in [
        AzaJsonDangerousKeyPolicy::Keep,
        AzaJsonDangerousKeyPolicy::Drop,
        AzaJsonDangerousKeyPolicy::Reject,
    ] {
        for diagnostics in [AzaJsonDiagnosticsMode::Off, AzaJsonDiagnosticsMode::On] {
            for (skips, locations) in [(false, true), (true, true), (false, false), (true, false)] {
                let options = AzaJsonParser {
                    locations,
                    max_retained: core::num::NonZeroUsize::new(1 << 20).unwrap(),
                    on_dangerous_key,
                    diagnostics,
                    skip: if skips {
                        [vec![key("rows"), Any, key("deep")], vec![key("first")]].into()
                    } else {
                        partial_json_repair::AzaJsonSkip::new()
                    },
                    ..AzaJsonParser::default()
                };
                for paths in &selections {
                    let parser = options.clone().select(paths.clone()).unwrap();
                    for input in &inputs {
                        let whole: Vec<_> =
                            parser.parse_many(input.as_str()).flat_map(picked).collect();
                        for early in [false, true] {
                            let name = format!(
                                "early {early} {on_dangerous_key:?} {diagnostics:?} skips {skips} located {locations} {paths:?} {}",
                                &input[..20]
                            );
                            let read = std::panic::catch_unwind(|| {
                                let mut stream = parser.stream_parser();
                                if early {
                                    stream = stream.occurrences();
                                }
                                let mut got = Vec::new();
                                for chunk in input.as_bytes().chunks(CHUNK) {
                                    got.extend(stream.feed(chunk).flat_map(picked));
                                }
                                got.extend(stream.end().flat_map(picked));
                                got
                            });
                            let Ok(mut got) = read else {
                                wrong.push(format!("{name}: panicked"));
                                continue;
                            };
                            let mut whole = whole.clone();
                            if early {
                                // In the order they end, and a refusal comes after them.
                                got.sort();
                                whole.sort();
                                got.retain(|line| {
                                    !line.starts_with("refused") || whole.contains(line)
                                });
                            }
                            if got != whole {
                                let at = got
                                    .iter()
                                    .zip(&whole)
                                    .position(|(a, b)| a != b)
                                    .unwrap_or(got.len().min(whole.len()));
                                let short = |line: Option<&String>| {
                                    line.map(|line| line.chars().take(160).collect::<String>())
                                };
                                wrong.push(format!(
                                    "{name}: {} for {}, line {at}\n  {:?}\n  {:?}",
                                    got.len(),
                                    whole.len(),
                                    short(got.get(at)),
                                    short(whole.get(at))
                                ));
                            }
                        }
                    }
                }
            }
        }
    }
    assert!(
        wrong.is_empty(),
        "{}\n{}",
        wrong.len(),
        wrong[..wrong.len().min(12)].join("\n")
    );
}

/// Undamaged lines leave a stream many at a time, and each still comes with its own place and report.
#[test]
fn each_line_of_a_batch_is_told_as_a_whole_read_tells_it() {
    let lines = [
        "{\"id\":#}",
        "#",
        "[#, \"é中😀\"]",
        "\"line \\u00e9 #\"",
        "{\"deep\": {\"list\": [#, null, true]}}\r",
        "{'id': #,}",
        "",
        "{\"id\":#,\"id\":2}",
        "{\"cut\": [#}",
    ];
    let clean = |nth: usize| nth % 23 < 17;
    let text: String = (0..260)
        .map(|nth| {
            let line = lines[if clean(nth) { nth % 5 } else { nth % 9 }];
            line.replace('#', &nth.to_string()) + "\n"
        })
        .collect();
    for (locations, diagnostics) in [
        (true, AzaJsonDiagnosticsMode::Off),
        (false, AzaJsonDiagnosticsMode::On),
        (true, AzaJsonDiagnosticsMode::On),
    ] {
        let parser = AzaJsonParser {
            locations,
            diagnostics,
            ..AzaJsonParser::default()
        };
        // Each start has the chunks part the lines elsewhere.
        for spaces in 0..40 {
            let input = " ".repeat(spaces) + &text;
            let whole: Vec<_> = parser.parse_many(input.as_str()).map(told).collect();
            let mut stream = AzaJsonStreamParser::new(parser.clone());
            let mut got = Vec::new();
            for chunk in input.as_bytes().chunks(CHUNK) {
                got.extend(stream.feed(chunk).map(told));
            }
            got.extend(stream.end().map(told));
            assert!(whole.len() > 200, "{}", whole.len());
            for (nth, (got, whole)) in got.iter().zip(&whole).enumerate() {
                assert_eq!(got, whole, "{locations} {diagnostics:?} {spaces} at {nth}");
            }
            assert_eq!(got.len(), whole.len());
        }
    }
}

/// A match leaves as soon as it ended, and what was read is let go behind it. Each has to leave exactly
/// once wherever the chunks part, whatever damage stands before it: both were wrong only behind damage,
/// and only where a chunk ended with a closer.
#[test]
fn every_match_leaves_once_behind_any_damage() {
    let damage = [
        "[40]",
        "[40]]",
        "[40,]",
        "[40,,1]",
        "{'a':1}",
        "{a:1}",
        r#"{"a":True}"#,
        r#"{"a":1 "b":2}"#,
        r#"{"a" 1}"#,
        r#"{"a"=1}"#,
        r#"{"a":1;"b":2}"#,
        r#"{"a":[1}"#,
        r#"{"a":1}}"#,
        r#"{"a":two words}"#,
        r#"{"a":/* c */1}"#,
        "{\"a\":1 // c\n}",
        r#"{"a":"b "c" d"}"#,
        "(1, 2)",
        r#"{{"a":1}}"#,
        "[1, ...]",
        r#""a" + "b""#,
        "`a`",
        r#""\ud83d""#,
        "NaN",
        "0x1f",
        "1_000",
        "[40]  2",
    ];
    let names = |from: usize, to: usize| {
        let items = (from..to).map(|n| format!(r#"{{"id":{n},"name":"user {n}"}}"#));
        items.collect::<Vec<_>>().join(",")
    };
    let path = vec![
        AzaJsonPathSegment::AnyDepth,
        AzaJsonPathSegment::Key("name".into()),
    ];
    let parser = AzaJsonParser::default().select(vec![path]).unwrap();
    let early = parser.clone().occurrences();
    for damage in damage {
        let input = format!("[{},{damage},{}]", names(0, 40), names(41, 300));
        let want: Vec<_> = (0..300)
            .filter(|n| *n != 40)
            .map(|n| format!(r#""user {n}""#))
            .collect();
        for (parser, early) in [(&parser, false), (&early, true)] {
            for size in (1..60).chain((60..6000).step_by(97)) {
                let mut stream = parser.stream_parser();
                let mut got = Vec::new();
                for chunk in input.as_bytes().chunks(size) {
                    let items = stream.feed(chunk);
                    got.extend(items.map(|item| canonical_of(&item.unwrap().value.value)));
                }
                let items = stream.end();
                got.extend(items.map(|item| canonical_of(&item.unwrap().value.value)));
                assert_eq!(got, want, "{damage} in chunks of {size}, early: {early}");
            }
        }
    }
}
