//! Rust views expose the current root through a borrow and retain no stream history.

use core::num::NonZeroUsize;

use partial_json_repair::{
    AzaJson, AzaJsonChange, AzaJsonChangeKind, AzaJsonParseFailure, AzaJsonParser,
    AzaJsonPathSegment, AzaJsonPathStep, AzaJsonStreamParser, AzaJsonSuccess,
    AzaJsonSwitchableRepair, AzaJsonValues, AzaJsonViewed, canonical_of,
};

#[test]
fn unfinished_bare_key_keeps_its_literal_backslash() {
    let source = r#"{"a":1,\u"#;
    for split in 0..=source.len() {
        let mut stream = AzaJsonStreamParser::default().viewed();
        stream.feed(&source[..split]).for_each(drop);
        stream.feed(&source[split..]).for_each(drop);
        stream.end().for_each(drop);
        let view = stream.view().unwrap().unwrap();
        assert_eq!(canonical_of(&view.value), r#"{"a":1}"#);
        let cut = view.completion().cut.as_deref().unwrap();
        assert_eq!(cut.path, [AzaJsonPathStep::Key(r"\u".into())], "{split}");
    }
}

#[test]
fn a_comma_ends_a_discarded_scalar_without_erasing_the_limit() {
    for source in [
        r#"{"big":"abcdefghij","#,
        r#"["abcdefghij","#,
        "[abcdefghij, ",
    ] {
        for split in 0..=source.len() {
            let mut stream = AzaJsonStreamParser::new(AzaJsonParser {
                max_retained: NonZeroUsize::new(8).unwrap(),
                ..AzaJsonParser::default()
            })
            .viewed();
            assert_eq!(stream.feed(&source[..split]).count(), 0);
            assert_eq!(stream.feed(&source[split..]).count(), 0);
            let view = stream.view().unwrap().unwrap();
            let completion = view.completion();
            assert_eq!(completion.limited.len(), 1, "{source} at {split}");
            let cut = completion.cut.as_deref().unwrap();
            assert_eq!(
                cut.kind,
                partial_json_repair::AzaJsonCutKind::Between,
                "{source} at {split}"
            );
            assert!(cut.path.is_empty());
        }
    }
}

#[test]
fn discarded_source_remains_missing_in_views_and_at_eof() {
    let prefix = "{\"big\":abcdefghijklmnop";
    for split in 0..=prefix.len() {
        for ended in [false, true] {
            let mut stream = AzaJsonStreamParser::new(AzaJsonParser {
                max_retained: NonZeroUsize::new(8).expect("positive bound"),
                ..AzaJsonParser::default()
            })
            .viewed();
            assert_eq!(stream.feed(&prefix[..split]).count(), 0);
            assert_eq!(stream.feed(&prefix[split..]).count(), 0);
            let snapshot = stream.view().expect("view").expect("root");
            assert_eq!(canonical_of(&snapshot.value), "{}");
            let cut = snapshot
                .completion()
                .cut
                .as_deref()
                .expect("unfinished source");
            assert_eq!(cut.kind, partial_json_repair::AzaJsonCutKind::Discarded);
            assert_eq!(cut.path, [AzaJsonPathStep::Key("big".into())]);
            assert_eq!(cut.text, None);
            assert_eq!(snapshot.completion().limited.len(), 1);
            assert_eq!(
                snapshot.completion().limited[0].kind,
                partial_json_repair::AzaJsonRepairKind::RetainedCut
            );
            let items: Vec<_> = if ended {
                stream.end().collect()
            } else {
                let mut items: Vec<_> = stream.feed(",\"ok\":true}\n{\"next\":1}\n").collect();
                items.extend(stream.end());
                items
            };
            let values: Vec<_> = items
                .into_iter()
                .map(|item| {
                    let item = item.expect("recovered record");
                    if ended {
                        assert_eq!(
                            item.completion
                                .as_ref()
                                .expect("completion")
                                .cut
                                .as_deref()
                                .expect("cut")
                                .kind,
                            partial_json_repair::AzaJsonCutKind::Discarded
                        );
                    }
                    canonical_of(&item.value)
                })
                .collect();
            assert_eq!(
                values,
                if ended {
                    vec!["{}"]
                } else {
                    vec!["{\"ok\":true}", "{\"next\":1}"]
                }
            );
        }
    }
}

#[test]
fn bounded_decimal_values_survive_every_split() {
    let spellings = [
        format!("1.{}", "0".repeat(40)),
        format!("0.{}", "0".repeat(40)),
        format!("-0.{}", "0".repeat(40)),
        "1267650600228229401496703205376".into(),
    ];
    for spelling in spellings {
        let first = format!("{{\"big\":{spelling},\"ok\":true}}");
        let source = format!("{first}\n{{\"next\":1}}\n");
        let expected = [
            AzaJsonParser::default()
                .parse(first.as_str())
                .expect("unbounded numeric control")
                .value,
            AzaJsonParser::default()
                .parse("{\"next\":1}")
                .expect("later record")
                .value,
        ];
        for split in 0..=source.len() {
            let mut stream = AzaJsonStreamParser::new(AzaJsonParser {
                max_retained: NonZeroUsize::new(8).expect("positive bound"),
                max_buffer: NonZeroUsize::new(1024).expect("positive bound"),
                ..AzaJsonParser::default()
            });
            let mut items: Vec<_> = stream.feed(&source[..split]).collect();
            items.extend(stream.feed(&source[split..]));
            items.extend(stream.end());
            let values: Vec<_> = items
                .into_iter()
                .map(|item| {
                    let item = item.expect("numeric storage must not stop the stream");
                    assert!(
                        item.completion
                            .as_ref()
                            .is_none_or(|completion| completion.limited.is_empty())
                    );
                    item.value
                })
                .collect();
            assert_eq!(values, expected, "split {split}, source {spelling}");
        }
    }
}

#[test]
fn discarded_numeric_separator_can_become_a_word() {
    let mut stream = AzaJsonStreamParser::new(AzaJsonParser {
        max_retained: NonZeroUsize::new(8).expect("positive bound"),
        max_buffer: NonZeroUsize::new(1024).expect("positive bound"),
        ..AzaJsonParser::default()
    });
    assert_eq!(
        stream.feed("{\"big\":1.000000000000000000000000_").count(),
        0
    );
    let mut items: Vec<_> = stream.feed("suffix,\"ok\":true}\n{\"next\":1}\n").collect();
    items.extend(stream.end());
    assert_eq!(
        items
            .into_iter()
            .map(|item| canonical_of(&item.expect("continued word").value))
            .collect::<Vec<_>>(),
        ["{\"ok\":true}", "{\"next\":1}"]
    );
}

#[test]
fn bounded_selected_scalars_keep_later_matches() {
    for (token, expected) in [
        (format!("1.{}", "0".repeat(40)), vec!["1", "true", "1"]),
        (format!("\"{}\"", "x".repeat(40)), vec!["true", "1"]),
    ] {
        let source = format!("{{\"big\":{token},\"ok\":true}}\n{{\"next\":1}}\n");
        for split in 0..=source.len() {
            let parser = AzaJsonParser {
                max_retained: NonZeroUsize::new(8).expect("positive bound"),
                ..AzaJsonParser::default()
            }
            .select(
                ["big", "ok", "next"]
                    .map(|key| vec![AzaJsonPathSegment::Key(key.into())])
                    .to_vec(),
            )
            .expect("selectors");
            let mut stream = parser.stream_parser();
            let mut items: Vec<_> = stream.feed(&source[..split]).collect();
            items.extend(stream.feed(&source[split..]));
            items.extend(stream.end());
            let values: Vec<_> = items
                .into_iter()
                .map(|item| canonical_of(&item.expect("selected value").value.value))
                .collect();
            assert_eq!(values, expected, "split {split}, token {token}");
        }
    }
}

#[test]
fn view_distinguishes_absence_null_and_an_open_string() {
    let mut stream = AzaJsonStreamParser::default().viewed();
    assert_eq!(stream.view().expect("view"), None);

    stream.feed("null").for_each(drop);
    stream.end().for_each(drop);
    let complete = stream.view().expect("view").expect("root");
    assert!(complete.completion().is_complete());
    assert_eq!(complete.detach().value, AzaJson::Null);

    let mut stream = AzaJsonStreamParser::default().viewed();
    stream.feed(r#"{"a":[1,"par"#).for_each(drop);
    let open = stream.view().expect("view").expect("root");
    assert!(!open.completion().is_complete());
    assert_eq!(canonical_of(&open.value), r#"{"a":[1,"par"]}"#);
    let cut = open.completion().cut.as_deref().expect("open root cut");
    assert_eq!(
        cut.path.as_slice(),
        &[AzaJsonPathStep::Key("a".into()), AzaJsonPathStep::Index(1)][..]
    );
}

#[test]
fn selected_value_survives_an_oversized_orphan_key() {
    let parser = AzaJsonParser {
        max_retained: NonZeroUsize::new(8).expect("bound"),
        ..AzaJsonParser::default()
    }
    .select(vec![vec![AzaJsonPathSegment::Key("a".into())]])
    .expect("selector");
    let mut stream = parser.stream_parser().viewed();
    for chunk in [
        "{\"a\":\"x",
        "y\",\"a\":\"x",
        "y\",\"a\":\"x",
        "y\",\"kkkkkkkkk",
    ] {
        assert_eq!(stream.feed(chunk).count(), 0);
    }
    let view = stream.view().expect("view").expect("open root");
    assert_eq!(
        view.value.len(),
        1,
        "waiting key must not retract a completed match"
    );
    let items: Vec<_> = stream.end().collect();
    assert_eq!(
        items.len(),
        1,
        "orphan cleanup must keep the completed match"
    );
    assert_eq!(
        canonical_of(&items[0].as_ref().expect("match").value.value),
        "\"xy\""
    );
}

#[test]
fn an_owned_snapshot_survives_later_input() {
    let mut stream = AzaJsonStreamParser::default().viewed();
    stream.feed(r#"{"a":[1,"#).for_each(drop);
    let held = stream.view().expect("view").expect("root").detach();
    stream.feed("2]}").for_each(drop);
    assert_eq!(canonical_of(&held.value), r#"{"a":[1]}"#);
    assert_eq!(
        canonical_of(&stream.view().expect("view").expect("root").value),
        r#"{"a":[1,2]}"#
    );
}

#[test]
fn selected_view_contains_the_open_match_once() {
    let parser = AzaJsonParser::default()
        .select(vec![vec![AzaJsonPathSegment::Key("a".into())]])
        .expect("selector");
    let mut stream = parser.stream_parser().viewed();
    stream.feed(r#"{"z":0,"a":{"b":"par"#).for_each(drop);
    let view = stream.view().expect("view").expect("root");
    assert_eq!(view.value.len(), 1);
    assert_eq!(canonical_of(&view.value[0].value), r#"{"b":"par"}"#);
    let cut = view.completion.cut.as_deref().expect("open match cut");
    assert_eq!(
        cut.path.as_slice(),
        &[
            AzaJsonPathStep::Key("a".into()),
            AzaJsonPathStep::Key("b".into())
        ][..]
    );
}

#[test]
fn refusal_remains_a_failure_with_its_recovered_view() {
    let mut stream = AzaJsonStreamParser::new(AzaJsonParser {
        max_errors: NonZeroUsize::MIN,
        recover: AzaJsonParser::default()
            .recover
            .without(AzaJsonSwitchableRepair::UnquotedKey),
        ..AzaJsonParser::default()
    })
    .viewed();
    let items: Vec<_> = stream.feed(r#"{"a":1,b:2}"#).collect();
    assert!(matches!(
        &items[..],
        [Err(failed)] if matches!(failed.failure, AzaJsonParseFailure::PolicyRefused { .. })
    ));
    let failed = stream.view().expect_err("view preserves refusal");
    assert!(matches!(
        failed.failure,
        AzaJsonParseFailure::PolicyRefused { .. }
    ));
    assert_eq!(
        canonical_of(&failed.recovered.expect("recovered view").value),
        r#"{"a":1}"#
    );

    stream.close();
    assert_eq!(stream.view().expect("closed view"), None);
}

#[test]
fn selected_close_releases_held_matches() {
    let parser = AzaJsonParser::default()
        .select(vec![vec![AzaJsonPathSegment::Key("a".into())]])
        .expect("selector");
    let mut stream = parser.stream_parser().viewed();
    stream.feed(r#"{"a":1}"#).for_each(drop);
    assert_eq!(stream.view().expect("view").expect("root").value.len(), 1);
    stream.close();
    assert_eq!(stream.view().expect("closed view"), None);
}

#[test]
fn selected_refusal_keeps_completed_matches_under_the_failure() {
    let parser = AzaJsonParser {
        max_errors: NonZeroUsize::MIN,
        recover: AzaJsonParser::default()
            .recover
            .without(AzaJsonSwitchableRepair::SingleQuote),
        ..AzaJsonParser::default()
    }
    .select(vec![vec![]])
    .expect("selector");
    let mut stream = parser.stream_parser().viewed();
    let items: Vec<_> = stream.feed(r#"{"a":1,'b':2}"#).collect();
    assert!(
        items.iter().any(|item| matches!(
            item,
            Err(failed) if matches!(failed.failure, AzaJsonParseFailure::PolicyRefused { .. })
        )),
        "{items:?}"
    );
    let failed = stream.view().expect_err("view preserves refusal");
    let recovered = failed.recovered.expect("selected recovery");
    assert_eq!(recovered.value.len(), 1);
    assert!(recovered.value[0].path.is_empty());
    assert_eq!(canonical_of(&recovered.value[0].value), r#"{"a":1}"#);
}

/// Whole, damaged and cut texts, read below at every place a chunk can end.
const TEXTS: &[&str] = &[
    r#"{"a":1,"b":[true,false,null],"c":{"d":"x\ny","e":-1.5e3},"f":[],"g":{}}"#,
    r#"[1, 2 , [ [ ] ], {"k" : "v"}, "é😀 é 😀", 0, -0.25]"#,
    r#"  "plain root"  "#,
    "42",
    r#"{"code":"fn main() {\n  println!(\"hi\");\n}","n":[1e-7,123456789012345678]}"#,
    r#"{"t": "He said "no"."}"#,
    r#"{"a": "say "hi" ok", "b": 1}"#,
    r#"["a "b" c", 2]"#,
    "{\"code\":\"fn a() {\n  b();\n}\",\"x\":1}",
    "[1,2,]",
    "{\"a\":1,}",
    "{\"a\":[1,],\"b\":{\"c\":2,},}",
    "{\"t\":\"tab\there\"}",
    "Here is the JSON:\n```json\n{\"a\":1,\"b\":[true]}\n```\nDone.",
    "Sure! {\"answer\": \"yes\"} Hope it helps.",
    "The result is [1, 2, 3].",
    "[1 2 \"x\" {\"a\":1} [3]]",
    "{\"a\":1 \"b\":2}",
    "{a: 1, b_2: [true], $c: \"x\"}",
    "{'a': 'it', \"b\": 'x\\'y'}",
    "[True, False, None]",
    "{\"a\": 1, // note\n \"b\": /* inline */ 2}",
    "{\"a\": \"x\n \"b\": 1}",
    "{\"a\": \"line one\nline two\", \"b\": 1}",
    "{\"a\": \"x, \"b\": 1}",
    "{\"a\": \"x, y\", \"b\": 1}",
    "{\"a\": \"padding padding padding padding padding padding padding padding padding padding padding padding, more [x] \\\"q\\\" text, \"b\": 1}",
    "{\"a\": \"padding padding padding padding padding padding padding padding padding padding padding padding ] closes, \"b\": [1]}",
    "{\"a\": \"padding padding padding padding padding padding padding padding padding padding padding padding [ opens ] and } closes\", \"b\": 1}",
    "{\"a\": \"padding padding padding padding padding padding padding padding padding padding padding padding, more text\n\"b\": 2}",
    "{\"a\": \"padding padding padding padding padding padding padding padding padding padding padding padding 'x', \"b\": 1}",
    "{\"a\": \"padding padding padding padding padding padding padding padding padding padding padding padding, \"b\": 2",
    "{\"a\": \"padding padding padding padding padding padding padding padding padding padding padding padding 'x', y",
    "[\"padding padding padding padding padding padding padding padding padding padding padding padding ] and more padding text\", 2]",
    "{\"a\": \"x', \"b\": 1}",
    "{\"a\": \"it's here\", \"b\": 'y'}",
    "{\"a\": \"x\n}",
    "{\"code\": \"f() {\n}",
    "{\"code\": \"f() {\n  g();\n}\", \"n\": 1}",
    "{\"a\": \"x\r\n \"b\": 1}",
    "{\"a\": \"x\n // c\n \"b\": 1}",
    "{\"a\": \"q: \\\"hi\\\"\n\", \"b\": [1, {\"c\": \"d\n\"}]}",
    "{\"a\":0001,\"ok\":true}",
    "{\"a\":1_0,\"ok\":true}",
    "{\"b\": hello true, \"c\":1}",
    "[NaN, Infinity, -Infinity, -Infinityx]",
    "{\"a\": 1.2.3.4e+5}",
    "{\"a\": tail,\"ok\":true}",
    "[01]",
    "{\"a\": foo bar}",
    "{\"a\": @invalid}",
    "{\"a\": nul}",
    "{\"a\": tru, \"b\": 1}",
    "[0x1F, -0x10, 1e5_0]",
    "{\"a\": hello\n, \"b\": 1}",
    "{\"a\":1,\"b\":true             x}",
    "[tRuE, FALSE, NoNe, NIL, Null, undefined, UNDEFINED, yes, inf]",
    "[\"a\\q\\q\", \"\\/\\\\\"]",
    "[-Infinity\\",
    "[tru\\",
    r#"{"title":"Hello, world","n":[1,2.5,-3e2,[true,null]],"body":{"code":"fn main() {\n}"}}"#,
    "Here is the JSON:\n```json\n{\"a\":1,\"b\":[true,\"x\\\"y\\u00e9\"]}\n```\nDone.",
    "{\"a\":1}\n{\"b\":[1,2]}\n[3,{\"c\":\"d\"}]\n",
    r#"{"k":"v","n":12"#,
    r#"{"a":[1,2,"cut str"#,
    r#"{"a":1,,"b":2}"#,
    r#"{"a":[1,2}]"#,
    "{\"a\":\"line\nbreak\",\"b\":1}",
    r#"{'s':'single',"t":tru"#,
    "[1,2]\n{\"after\":1, oops}\n{\"z\":0}",
    r#"{"deep":[[[[[[{"x":[1]}]]]]]]}"#,
    "{\"t\":\"日本語\",\"u\":[\"中文\",\"é\\\"x\"],\"v\":\"ü\"}",
    r#""x""#,
    r#""x" said the model, then {"a":1}"#,
    "12 apples
[1]",
    r#"true"#,
    r#"see [1] for the citation, then {"a":[2,3]}"#,
    "[1]",
];

/// What a caller sees after each token is what the text so far reads as, however it was cut: the value,
/// its place and where it ends.
#[test]
fn a_view_after_every_byte_is_the_view_of_the_text_so_far() {
    let shown = |stream: &mut AzaJsonStreamParser<AzaJsonViewed<AzaJsonValues>>| match stream.view()
    {
        // Which chunk a limit was met in depends on the chunks.
        Ok(view) => format!(
            "{:?}",
            view.map(|view| view.detach()).map(|view| (
                view.value,
                view.value_index,
                view.completion.cut.clone()
            ))
        ),
        Err(failed) => without_chunks(&format!("{:?}", failed.detach())),
    };
    let mut open = 0;
    // One that stops where a text outgrows its bound stops before a later quote shortens that text.
    let stops = |parser: &AzaJsonParser| bounded(parser) && parser.fail_fast;
    for (text, parser) in with_settings().filter(|(_, parser)| !stops(parser)) {
        let mut fed = AzaJsonStreamParser::new(parser.clone()).viewed();
        for at in 1..=text.len() {
            let _ = fed.feed(&text.as_bytes()[at - 1..at]).count();
            let mut whole = AzaJsonStreamParser::new(parser.clone()).viewed();
            let _ = whole.feed(&text.as_bytes()[..at]).count();
            let (seen, expected) = (shown(&mut fed), shown(&mut whole));
            open += usize::from(expected != "None");
            // Under a bound the cut may still name a value left out before the last comma.
            let shown = |view: String| match bounded(&parser) {
                true => view
                    .split_once(", Some(AzaJsonCut")
                    .map(|(value, _)| value.to_owned()),
                false => Some(view),
            };
            assert_eq!(
                shown(seen),
                shown(expected),
                "{:?} {parser:?}",
                String::from_utf8_lossy(&text.as_bytes()[..at]),
            );
        }
    }
    assert!(open > 1000, "{open} views show a value");
}

/// How the text is cut decides which chunk a stream counts an offset from, and how much source it held
/// to quote. The line and column still tell the place.
fn without_chunks(told: &str) -> String {
    let quotes = told.split("context: ").map(|part| {
        let quote = part
            .split_once(", refused: ")
            .filter(|_| part.starts_with("Text("));
        quote.map_or(part, |(_, rest)| rest)
    });
    let told = quotes.collect::<Vec<_>>().join("");
    let mut parts = told.split("AzaJsonPosition {");
    let mut out = parts.next().unwrap_or_default().to_owned();
    for part in parts {
        let (_, rest) = part.split_once('}').expect("the fields and their closer");
        out.push_str(rest);
    }
    out
}

/// The values a stream delivers are those of the whole text, wherever the text is cut in two.
#[test]
fn a_viewed_stream_delivers_what_parse_many_reads_at_every_split() {
    // Only a stream has a bound on what it keeps, and tells a caller who goes on that it stopped.
    let same = |parser: &AzaJsonParser| !(bounded(parser) || parser.fail_fast);
    for (text, parser) in with_settings().filter(|(_, parser)| same(parser)) {
        let expected: Vec<_> = parser
            .parse_many(text)
            .map(|item| without_chunks(&format!("{:?}", item.map(AzaJsonSuccess::into_owned))))
            .collect();
        for split in 0..=text.len() {
            let mut stream = AzaJsonStreamParser::new(parser.clone()).viewed();
            let mut items: Vec<_> = stream.feed(&text.as_bytes()[..split]).collect();
            items.extend(stream.feed(&text.as_bytes()[split..]));
            items.extend(stream.end());
            let items = items
                .iter()
                .map(|item| without_chunks(&format!("{item:?}")));
            let items: Vec<_> = items.collect();
            assert_eq!(items, expected, "{text:?} split {split} {parser:?}");
        }
    }
}

/// What a screen holds that is told of nothing but changes.
#[derive(Clone, Debug, PartialEq)]
enum Shown {
    Text(String),
    List(Vec<Shown>),
    Members(Vec<(String, Shown)>),
    Other(String),
}

impl Shown {
    fn of(value: &AzaJson<'_>) -> Self {
        match value {
            AzaJson::String(text) => {
                Self::Text(format!("{:?}", text.code_units().collect::<Vec<_>>()))
            }
            AzaJson::Array(items) => Self::List(items.iter().map(|item| Self::of(&item)).collect()),
            AzaJson::Object(members) => Self::Members(
                members
                    .members()
                    .map(|(key, value)| (format!("{key:?}"), Self::of(&value)))
                    .collect(),
            ),
            other => Self::Other(format!("{other:?}")),
        }
    }

    /// Takes in one change; `path` leads from here to where it is.
    fn apply(&mut self, path: &[AzaJsonPathStep<'_>], kind: &AzaJsonChangeKind<'_>) {
        let [step, rest @ ..] = path else {
            match kind {
                AzaJsonChangeKind::Whole(value) => *self = Self::of(value),
                AzaJsonChangeKind::Text { added, text, open } => {
                    // The mark of an open text goes, and `added` comes in its place.
                    let mark = [0x2026];
                    let units: Vec<_> = text.code_units().collect();
                    let new: Vec<_> = added.code_units().collect();
                    let own = match open {
                        true => units.strip_suffix(&mark).unwrap_or(&units),
                        false => &units,
                    };
                    let before = own.strip_suffix(&new[..]).expect("it ends in what is new");
                    let marked = [before, &mark].concat();
                    let was = [before, &marked].map(|was| Self::Text(format!("{was:?}")));
                    assert!(was.contains(self), "{added:?} goes behind {self:?}");
                    *self = Self::Text(format!("{units:?}"));
                }
                AzaJsonChangeKind::Closed(value) => assert_eq!(*self, Self::of(value)),
                AzaJsonChangeKind::Added { .. } => panic!("nothing is added to the root's place"),
            }
            return;
        };
        let new = match (rest, kind) {
            ([], AzaJsonChangeKind::Added { value, .. }) => Some(Self::of(value)),
            _ => None,
        };
        match (self, step) {
            (Self::List(items), AzaJsonPathStep::Index(at)) => match new {
                Some(new) => {
                    assert_eq!(*at, items.len(), "items come in order");
                    items.push(new);
                }
                None => items[*at].apply(rest, kind),
            },
            (Self::Members(members), AzaJsonPathStep::Key(key)) => {
                let key = format!("{key:?}");
                match new {
                    Some(new) => members.push((key, new)),
                    None => {
                        let last = members.last_mut().expect("a member");
                        assert_eq!(last.0, key, "only the last member changes");
                        last.1.apply(rest, kind);
                    }
                }
            }
            (here, step) => panic!("{step:?} leads nowhere in {here:?}"),
        }
    }
}

/// Settings that reshape what a view shows.
fn settings() -> [AzaJsonParser; 19] {
    let most = |units| NonZeroUsize::new(units).expect("positive");
    let without = |repair| AzaJsonParser {
        recover: AzaJsonParser::default().recover.without(repair),
        ..AzaJsonParser::default()
    };
    let skipping = |paths: &[&[AzaJsonPathSegment<'static>]]| AzaJsonParser {
        skip: paths.iter().map(|path| path.to_vec()).collect(),
        ..AzaJsonParser::default()
    };
    let key = |key: &'static str| AzaJsonPathSegment::Key(key.into());
    let mut marked = skipping(&[&[key("b")], &[key("code")]]);
    marked.cut_suffix = "…".into();
    [
        skipping(&[&[key("a")]]),
        skipping(&[
            &[key("b"), key("a")],
            &[key("c")],
            &[AzaJsonPathSegment::Index(1), key("d")],
        ]),
        marked,
        without(AzaJsonSwitchableRepair::SingleQuote),
        without(AzaJsonSwitchableRepair::TrailingComma),
        without(AzaJsonSwitchableRepair::CommentRemoved),
        without(AzaJsonSwitchableRepair::UnquotedKey),
        without(AzaJsonSwitchableRepair::LiteralCase),
        // A stream that stops at a limit, one that has room, and two that run out of it.
        AzaJsonParser {
            fail_fast: true,
            max_depth: most(3),
            ..AzaJsonParser::default()
        },
        AzaJsonParser {
            max_retained: most(1 << 20),
            ..AzaJsonParser::default()
        },
        AzaJsonParser {
            max_retained: most(12),
            ..AzaJsonParser::default()
        },
        AzaJsonParser {
            max_retained: most(12),
            fail_fast: true,
            ..AzaJsonParser::default()
        },
        AzaJsonParser::default(),
        AzaJsonParser {
            duplicate_keys: partial_json_repair::AzaJsonDuplicateKeys::Resolve,
            ..AzaJsonParser::default()
        },
        AzaJsonParser {
            exact_numbers: true,
            ..AzaJsonParser::default()
        },
        AzaJsonParser {
            cut_suffix: "…".into(),
            ..AzaJsonParser::default()
        },
        AzaJsonParser {
            on_dangerous_key: partial_json_repair::AzaJsonDangerousKeyPolicy::Drop,
            ..AzaJsonParser::default()
        },
        AzaJsonParser {
            on_dangerous_key: partial_json_repair::AzaJsonDangerousKeyPolicy::Reject,
            ..AzaJsonParser::default()
        },
        // Two settings that act on the same members.
        AzaJsonParser {
            on_dangerous_key: partial_json_repair::AzaJsonDangerousKeyPolicy::Drop,
            duplicate_keys: partial_json_repair::AzaJsonDuplicateKeys::Resolve,
            cut_suffix: "…".into(),
            skip: vec![vec![key("a")]].into(),
            ..AzaJsonParser::default()
        },
    ]
}

/// Whether the texts hold more than the stream may keep.
fn bounded(parser: &AzaJsonParser) -> bool {
    parser.max_retained.get() < 99
}

/// Keys the settings above act on: repeated, dangerous, and repeated behind more than are compared one
/// by one.
const KEYS: &[&str] = &[
    r#"{"a":1,"b":{"a":2,"a":3},"__proto__":{"x":1},"a":[4,5],"c":"d"}"#,
    r#"[{"a":"b","c":{"a":"it"}},{"a":"x","a":"yz"},{"constructor":1,"d":"e"}]"#,
    r#"{"a":0,"b":{},"c":[1],"d":3,"e":4,"f":5,"g":6,"h":7,"i":8,"j":9,"k":0,"l":1,"m":2,"n":3,"o":4,"p":5,"q":6,"r":{"a":1},"s":"t","u":1,"r":"new","v":"w"}"#,
];

pub(crate) fn with_settings() -> impl Iterator<Item = (&'static str, AzaJsonParser)> {
    let texts = TEXTS.iter().chain(KEYS);
    texts.flat_map(|text| settings().map(|parser| (*text, parser)))
}

/// A caller who applies what `changes` tells holds what the view shows, after every byte of every
/// text and however many arrive at once.
#[test]
fn applying_every_change_gives_the_view() {
    let (mut wholes, mut others) = (0, 0);
    for (text, parser) in with_settings() {
        for step in [1, 2, 3, 7, 100] {
            let mut stream = AzaJsonStreamParser::new(parser.clone()).viewed();
            let mut screen = None::<Shown>;
            for chunk in text.as_bytes().chunks(step) {
                stream.feed(chunk).for_each(drop);
                for change in stream.changes() {
                    let path: Vec<_> = change.path().collect();
                    assert_eq!(
                        (path.len(), path.last()),
                        (change.depth(), change.step().as_ref())
                    );
                    let whole = matches!(change.kind, AzaJsonChangeKind::Whole(_));
                    (wholes, others) = (wholes + usize::from(whole), others + usize::from(!whole));
                    screen
                        .get_or_insert(Shown::Other(String::new()))
                        .apply(&path, &change.kind);
                }
                assert_eq!(
                    stream.changes().count(),
                    0,
                    "{text:?}: nothing arrived since"
                );
                if let Ok(Some(view)) = stream.view() {
                    assert_eq!(screen, Some(Shown::of(&view.value)), "{text:?} by {step}");
                }
            }
        }
    }
    assert!(
        others > wholes,
        "{others} small changes, {wholes} whole values"
    );
}

/// One token of a long reply changes one string, and its caller is told no more than that.
#[test]
fn a_token_tells_one_small_change() {
    let mut stream = AzaJsonStreamParser::default().viewed();
    let mut told = |chunk: &str| -> Vec<String> {
        stream.feed(chunk).for_each(drop);
        let line = |change: AzaJsonChange<'_>| {
            let path: Vec<_> = change
                .path()
                .map(|step| match step {
                    AzaJsonPathStep::Key(key) => key.as_str().unwrap().to_owned(),
                    AzaJsonPathStep::Index(at) => at.to_string(),
                })
                .collect();
            let json = |value| partial_json_repair::to_string(&value).unwrap();
            let kind = match change.kind {
                AzaJsonChangeKind::Whole(value) => format!("= {}", json(value)),
                AzaJsonChangeKind::Added { value, open } => format!("+ {} {open}", json(value)),
                AzaJsonChangeKind::Text { added, open, .. } => {
                    format!("~ {} {open}", added.as_str().unwrap())
                }
                AzaJsonChangeKind::Closed(value) => format!("] {}", json(value)),
            };
            format!("{} {kind}", path.join("."))
        };
        stream.changes().map(line).collect()
    };
    let nothing: [&str; 0] = [];
    assert_eq!(
        told(r#"{"id":7,"say":["he"#),
        [r#" = {"id":7,"say":["he"]}"#]
    );
    assert_eq!(told("llo"), ["say.0 ~ llo true"]);
    assert_eq!(told(r#" you","#), ["say.0 ~  you false"]);
    assert_eq!(
        told(r#"3,"ne"#),
        ["say.1 + 3 false", r#"say.2 + "ne" true"#]
    );
    assert_eq!(
        told(r#"w"],"#),
        ["say.2 ~ w false", r#"say ] ["hello you",3,"new"]"#]
    );
    assert_eq!(told(r#""more":{"a"#), [r#"more + {} true"#]);
    assert_eq!(told(r#"":1"#), nothing);
    assert_eq!(told(","), ["more.a + 1 false"]);
}

/// One value to a line, some of which a setting acts on: read among the clean lines around it, each is
/// what a read of that line alone gives.
#[test]
fn a_line_a_setting_acts_on_is_read_as_if_alone() {
    let lines = [
        r#"{"id":1,"a":"x"}"#,
        r#"{"id":2,"id":3,"b":{"c":1,"c":2}}"#,
        "[1,2,3]",
        r#"{"id":4,"__proto__":{"x":1}}"#,
        r#"{"other":[{"d":1,"d":2}]}"#,
        r#"{"id":5,"e":"tab	in it"}"#,
        r#"{"id":6,}"#,
        r#"{"id":7,"f":[1,2]}"#,
        "{\"id\":8,\"g\":\"nul \0 in it\"}",
    ];
    let named = |parser: AzaJsonParser| AzaJsonParser {
        required_keys: vec!["id".into()],
        ..parser
    };
    let only = AzaJsonParser {
        object_only: true,
        ..AzaJsonParser::default()
    };
    let strict = AzaJsonParser {
        repair_broken: false,
        ..AzaJsonParser::default()
    };
    // The filter asks for a key before it is skipped.
    let unseen = named(AzaJsonParser {
        skip: vec![vec![AzaJsonPathSegment::Key("id".into())]].into(),
        ..AzaJsonParser::default()
    });
    let filters = [only, strict, named(AzaJsonParser::default()), unseen];
    for parser in settings().into_iter().chain(filters) {
        let item = |item: partial_json_repair::AzaJsonStreamItem<'_>| match item {
            Ok(read) => format!("{:?} {:?}", read.value, read.completion),
            Err(failed) => format!("{:?}", core::mem::discriminant(&failed.failure)),
        };
        let nothing = format!(
            "{:?}",
            core::mem::discriminant(&partial_json_repair::AzaJsonParseFailure::<()>::NoMatch {
                required_keys: Vec::new(),
                recovered: None,
            })
        );
        // Many clean lines between them, so that batches are read.
        let clean = r#"{"id":0,"z":[true]}"#;
        let text: Vec<&str> = lines
            .iter()
            .flat_map(|line| [clean, clean, *line, clean])
            .collect();
        // `parse` does not go through the reader of many lines, which would agree with itself.
        let alone = text.iter().map(|line| item(parser.parse(*line)));
        let alone: Vec<String> = alone.filter(|item| *item != nothing).collect();
        let joined = text.join("\n");
        let many: Vec<String> = parser.parse_many(&joined[..]).map(item).collect();
        assert_eq!(many, alone, "{parser:?}");
    }
    // Where no line has the key, the caller is told once, with the first object that lacks it.
    let without =
        "[1,2]\n{\"first\":1}\n{\"second\":[2]}\n".to_owned() + &"{\"more\":1}\n".repeat(99);
    let parser = named(AzaJsonParser::default());
    let items: Vec<_> = parser.parse_many(&without[..]).collect();
    let [Err(failed)] = &items[..] else {
        panic!("one failure: {items:?}");
    };
    let partial_json_repair::AzaJsonParseFailure::NoMatch {
        recovered: Some(told),
        ..
    } = &failed.failure
    else {
        panic!("no object told: {failed:?}");
    };
    assert_eq!(canonical_of(&told.value), r#"{"first":1}"#);
}
