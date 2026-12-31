//! A report of the first value lists where the later ones stand.

use partial_json_repair::{AzaJsonDiagnosticsMode, AzaJsonParser, AzaJsonStreamParser};

/// Each stands where `parse_many` finds it, whichever reader took its line.
#[test]
fn a_report_lists_every_later_value_where_it_stands() {
    let clean = "{\"id\":7,\"of\":[1,\"a, b\"]}";
    let log = |line: &str| format!("{line}\n").repeat(30);
    let texts = [
        log(clean),
        format!("{clean} {clean}\r\n\r\n{clean}"),
        log(clean) + "{id: 1,}\n" + &log("[1]"),
        log(clean) + "and then: {'a': [1, 2}\n" + &log(clean),
        log("{\"a\":1,\"a\":2}") + &log("{\"__proto__\":1}") + "7\n\"é\"\n",
        format!("Here:\n```json\n{clean}\n```\nor\n{}", log(clean)),
    ];
    let settings = [
        AzaJsonParser::default(),
        AzaJsonParser::llm_full(),
        AzaJsonParser {
            object_only: true,
            ..AzaJsonParser::default()
        },
        AzaJsonParser {
            max_diagnostics: 3,
            ..AzaJsonParser::default()
        },
    ];
    for (text, options) in texts
        .iter()
        .flat_map(|text| settings.iter().map(move |one| (text, one)))
    {
        let parser = AzaJsonParser {
            diagnostics: AzaJsonDiagnosticsMode::On,
            locations: true,
            ..options.clone()
        };
        let all: Vec<_> = parser
            .parse_many(text.as_str())
            .map(|item| *item.expect("a value").span.expect("its place"))
            .collect();
        let read = parser.parse(text.as_str()).expect("a value");
        let report = read.diagnostics.expect("a report");
        assert_eq!(read.more, all.len() > 1, "{text}");
        assert_eq!(*read.span.expect("its place"), all[0], "{text}");
        let listed = (all.len() - 1).min(parser.max_diagnostics);
        assert_eq!(report.later_values, all[1..=listed], "{text}");
        assert_eq!(report.entries_complete, listed + 1 == all.len(), "{text}");
    }
}

/// Lines of every kind in every order, read whole and in two feeds: each value is the one its line holds.
/// Readers of one kind of line hand over to each other here, and the text of a string with escapes moves.
#[test]
fn values_on_lines_are_what_each_line_holds() {
    let lines = [
        "7",
        r#""s""#,
        r#""a\n\"b\"""#,
        "[]",
        "[1]",
        r#"{"k":"x\ty"}"#,
        r#"[{"a":[1,2]},{}]"#,
    ];
    for nth in 0..lines.len().pow(4) {
        let picked = [0, 1, 2, 3].map(|at| lines[nth / lines.len().pow(at) % lines.len()]);
        for parting in ["\n", "\r\n", " \n\n"] {
            let text = picked.join(parting) + parting;
            let written = |value: &partial_json_repair::AzaJson<'_>| {
                partial_json_repair::to_string(value).expect("JSON")
            };
            let whole: Vec<_> = partial_json_repair::parse_many(text.as_str())
                .map(|item| written(&item.expect("a value").value.root()))
                .collect();
            assert_eq!(whole, picked, "{text:?}");
            let mut stream = AzaJsonStreamParser::new(AzaJsonParser::default());
            let mut fed = Vec::new();
            let (first, second) = text.split_at(text.len() / 2);
            for feed in [first, second] {
                fed.extend(
                    stream
                        .feed(feed)
                        .map(|item| written(&item.expect("a value").value.root())),
                );
            }
            fed.extend(
                stream
                    .end()
                    .map(|item| written(&item.expect("a value").value.root())),
            );
            assert_eq!(fed, picked, "{text:?}");
        }
    }
}
