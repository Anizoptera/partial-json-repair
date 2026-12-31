//! Corpus texts broken at random, for the damage nobody thought to write down.
//!
//! No answer is known here, so each check is a promise that holds for any input: it ends without a
//! panic, chunks read as the whole does, clean JSON keeps its values, and repaired text is JSON.
//! `FUZZ_SECONDS=60` searches for that long from a fresh seed; the default run repeats one short
//! search, so the gate never fails by luck.

use core::num::NonZeroUsize;
use core::sync::atomic::{AtomicBool, AtomicU64, Ordering};
use core::time::Duration;
use partial_json_repair::{
    AzaJsonBytes, AzaJsonDangerousKeyPolicy, AzaJsonDiagnosticsMode, AzaJsonDocument,
    AzaJsonDuplicateKeys, AzaJsonParseFailure, AzaJsonParser, AzaJsonRecoverSwitches,
    AzaJsonStreamFailure, AzaJsonSuccess, AzaJsonSwitchableRepair, to_string,
};
use std::collections::BTreeMap;
use std::io;
use std::sync::Mutex;
use std::time::Instant;

use crate::corpus_splits::corpus_texts;

/// What damaged JSON is made of. Random letters alone would only ever lengthen words.
const PIECES: &[&str] = &[
    "{",
    "}",
    "[",
    "]",
    ",",
    ":",
    "\"",
    "'",
    "\\",
    "\n",
    " ",
    "`",
    "//",
    "/*",
    "*/",
    "#",
    "```",
    "```json\n",
    "{\"a\":",
    "[1,",
    "\"b\":2",
    "null",
    "True",
    "None",
    "-",
    "0",
    "1e5",
    ".5",
    "+",
    "\\u",
    "\\ud800",
    "\\n",
    "\\\"",
    "é",
    "日",
    "\u{feff}",
    "\u{2028}",
    "“",
    "”",
    "a",
    "(",
    ")",
    ";",
    "=",
    "\t",
    "\r\n",
    "\u{0}",
    "\"\"\"",
    "...",
    "|",
    "_",
    "NaN",
    "undefined",
];
/// Short enough to run thousands a second, long enough to cross several slices.
const CAP: usize = 400;

struct Dice(u64);

impl Dice {
    fn below(&mut self, limit: usize) -> usize {
        self.0 ^= self.0 << 13;
        self.0 ^= self.0 >> 7;
        self.0 ^= self.0 << 17;
        usize::try_from(self.0 >> 1).unwrap_or(0) % limit.max(1)
    }
    fn place(&mut self, text: &str) -> usize {
        let mut at = self.below(text.len() + 1);
        while !text.is_char_boundary(at) {
            at -= 1;
        }
        at
    }
    fn stretch(&mut self, text: &str) -> core::ops::Range<usize> {
        let (a, b) = (self.place(text), self.place(text));
        // Mostly short: a long cut leaves nothing to be wrong about.
        let (start, end) = (a.min(b), a.max(b));
        let mut near = end.min(start + 1 + self.below(12));
        while !text.is_char_boundary(near) {
            near += 1;
        }
        start..near
    }
}

fn damaged(dice: &mut Dice, texts: &[String]) -> String {
    let mut text = texts[dice.below(texts.len())].clone();
    for _ in 0..=dice.below(4) {
        match dice.below(7) {
            0 | 1 => text.insert_str(dice.place(&text), PIECES[dice.below(PIECES.len())]),
            2 => text.replace_range(dice.stretch(&text), ""),
            3 => text.replace_range(dice.stretch(&text), PIECES[dice.below(PIECES.len())]),
            4 => {
                let again = text[dice.stretch(&text)].to_owned();
                text.insert_str(dice.place(&text), &again);
            }
            5 => {
                let other = &texts[dice.below(texts.len())];
                text.insert_str(dice.place(&text), &other[dice.stretch(other)]);
            }
            _ => text.truncate(dice.place(&text)),
        }
    }
    text
}

/// Equal values, `1e5` and `100000` being one number.
fn same(a: &serde_json::Value, b: &serde_json::Value) -> bool {
    use serde_json::Value::{Array, Number, Object};
    match (a, b) {
        (Number(a), Number(b)) => a == b || a.as_f64() == b.as_f64(),
        (Array(a), Array(b)) => a.len() == b.len() && a.iter().zip(b).all(|(a, b)| same(a, b)),
        (Object(a), Object(b)) => {
            a.len() == b.len()
                && a.iter()
                    .all(|(key, a)| b.get(key).is_some_and(|b| same(a, b)))
        }
        _ => a == b,
    }
}

/// The settings of one read, half of the time the default ones, and what they are.
fn settings(dice: &mut Dice) -> (AzaJsonParser, String) {
    let mut parser = AzaJsonParser::default();
    let mut names = String::new();
    if dice.below(2) == 0 {
        return (parser, names);
    }
    for _ in 0..=dice.below(2) {
        let name = match dice.below(12) {
            0 => {
                parser.exact_numbers = true;
                "exact_numbers"
            }
            1 => {
                parser.diagnostics = AzaJsonDiagnosticsMode::On;
                "diagnostics"
            }
            2 => {
                parser.duplicate_keys = AzaJsonDuplicateKeys::Resolve;
                "duplicate_keys: Resolve"
            }
            3 | 4 => {
                parser.on_dangerous_key = [
                    AzaJsonDangerousKeyPolicy::Drop,
                    AzaJsonDangerousKeyPolicy::Reject,
                ][dice.below(2)];
                parser.custom_dangerous_keys = vec!["a".into(), "id".into()];
                &format!("{:?} a, id", parser.on_dangerous_key)
            }
            5 => {
                parser.fail_fast = true;
                "fail_fast"
            }
            6 => {
                parser.repair_broken = false;
                "no repair_broken"
            }
            7 => {
                parser.object_only = true;
                "object_only"
            }
            8 => {
                parser.max_depth = NonZeroUsize::new(2).expect("two");
                "max_depth: 2"
            }
            9 => {
                parser.max_errors = NonZeroUsize::MIN;
                "max_errors: 1"
            }
            10 => {
                parser.recover = AzaJsonRecoverSwitches::ALL;
                "every repair"
            }
            _ => {
                let kind =
                    AzaJsonSwitchableRepair::ALL[dice.below(AzaJsonSwitchableRepair::ALL.len())];
                let on = parser.recover.allows(kind);
                parser.recover = if on {
                    parser.recover.without(kind)
                } else {
                    parser.recover.with(kind)
                };
                &format!("{kind:?}: {}", !on)
            }
        };
        names = format!("{names}{name}; ");
    }
    (parser, names)
}

/// What a caller gets of one item: the value, whether it is whole, and what a refusal kept.
fn delivered(
    item: Result<AzaJsonSuccess<'_, AzaJsonDocument<'_>>, AzaJsonParseFailure<'_>>,
) -> String {
    match item {
        Ok(done) => {
            let whole = done.completion.is_none_or(|end| end.is_complete());
            format!("{:?} whole {whole}", done.value.root())
        }
        Err(AzaJsonParseFailure::PolicyRefused { issue, recovered }) => {
            let kept = recovered.map(|kept| format!("{:?}", kept.value.root()));
            format!("REFUSED {:?} {kept:?}", issue.kind)
        }
        Err(AzaJsonParseFailure::NoJsonFound) => "NO JSON".into(),
        Err(AzaJsonParseFailure::NoMatch { .. }) => "NO MATCH".into(),
        Err(other) => format!("FAILED {:?}", core::mem::discriminant(&other)),
    }
}

/// Whether a stream may read `text` its own way, because waiting for the answer would hold back
/// values or prose that nearly always stand as they are:
/// - a damaged value ends where the next line starts another one, or a broken log would be held to
///   its end;
/// - any byte after its closer settles a value, so what follows a space or a stray backslash
///   neither joins it nor shows that it stood in a sentence;
/// - an object a filter accepts is delivered the moment it closes, so `{"a":1}, "b":2}` ends there;
/// - a tick that starts the text is prose until its partner is there.
fn hands_over_early(parser: &AzaJsonParser, text: &str) -> bool {
    let mut lines = text
        .split(['\n', '\r'])
        .filter(|line| !line.trim().is_empty());
    lines.next();
    let settles = |(at, _): (usize, &str)| {
        text[at + 1..].starts_with(|next: char| {
            next.is_whitespace() || next == '\\' || next == ',' && parser.object_only
        })
    };
    lines.next().is_some()
        || text.trim_start().starts_with('`')
        || text.match_indices(['}', ']']).any(settles)
}

fn deliveries(
    parser: &AzaJsonParser,
    text: &str,
    splits: [usize; 2],
) -> (Vec<String>, Vec<String>) {
    let whole: Vec<String> = parser
        .parse_many(text)
        .map(|item| delivered(item.map_err(|failed| failed.failure)))
        .collect();
    let bytes = text.as_bytes();
    let chunks = [
        &bytes[..splits[0]],
        &bytes[splits[0]..splits[1]],
        &bytes[splits[1]..],
    ]
    .map(|part| Ok::<_, io::Error>(AzaJsonBytes(part.to_vec())));
    let streamed: Vec<String> = parser
        .parse_stream(chunks.into_iter())
        .map(|item| {
            delivered(item.map_err(|failed| match failed.failure {
                AzaJsonStreamFailure::Parse(failure) => failure,
                other => panic!("the source never fails: {other:?}"),
            }))
        })
        .collect();
    (whole, streamed)
}

/// The first promise `text` breaks.
fn broken(
    parser: &AzaJsonParser,
    names: &str,
    text: &str,
    splits: [usize; 2],
) -> Option<(&'static str, String)> {
    let (whole, streamed) = deliveries(parser, text, splits);
    if streamed != whole && !hands_over_early(parser, text) {
        return Some((
            "chunks read as the whole does",
            format!("{names}split {splits:?}\n  whole:    {whole:?}\n  streamed: {streamed:?}"),
        ));
    }
    if names.is_empty()
        && let Ok(known) = serde_json::from_str::<serde_json::Value>(text)
    {
        let read = parser
            .parse(text)
            .ok()
            .and_then(|done| to_string(&done.value.root()).ok())
            .and_then(|out| serde_json::from_str::<serde_json::Value>(&out).ok());
        if !read.as_ref().is_some_and(|read| same(read, &known)) {
            return Some(("clean JSON keeps its values", format!("read {read:?}")));
        }
    }
    if let Some(differs) = crate::gather::differs(parser, text) {
        return Some((
            "gather meets what a walk meets",
            format!("{names}{differs}"),
        ));
    }
    if let Ok(done) = parser.repair(text)
        && let Some(fixed) = done.value.as_str()
        && let Err(error) = serde_json::from_str::<serde::de::IgnoredAny>(fixed)
    {
        return Some(("repaired text is JSON", format!("{error}: {fixed:?}")));
    }
    None
}

#[test]
fn filtering_needs_a_settled_root() {
    let parser = AzaJsonParser {
        object_only: true,
        ..AzaJsonParser::default()
    };
    for (text, expected) in [(": \"f([]\"f", "NO JSON"), ("f([])", "NO MATCH")] {
        for split in 0..=text.len() {
            let (whole, streamed) = deliveries(&parser, text, [0, split]);
            assert_eq!(whole, [expected]);
            assert_eq!(streamed, whole, "{text} split at {split}");
        }
    }
}

#[test]
fn comment_hiding_closers() {
    let source = "{\"items\":[{\"n\":\"1\t\"}//x\"}],\"a\"\r\n:2,\"b\":4}";
    let parser = AzaJsonParser {
        fail_fast: true,
        object_only: true,
        ..Default::default()
    };
    let repaired = parser.repair(source).unwrap();
    let value: serde_json::Value = serde_json::from_str(repaired.value.as_str().unwrap()).unwrap();
    assert_eq!(value["items"][0]["n"], "1\t");
}

#[test]
fn speculative_closers_preserve_the_recovered_root() {
    let mut failures = Vec::new();
    let shallow = AzaJsonParser {
        max_depth: NonZeroUsize::new(2).unwrap(),
        ..Default::default()
    };
    let damaged = r#"{}"root":| ["on//, "twroot": [o", {"three": "4"}, 5]}"#;
    // The limit removes the nested array. Its keys cannot turn the outer data into prose.
    let expected = ["Array([Object({})]) whole false"];
    assert_eq!(deliveries(&shallow, damaged, [42, 46]).0, expected);
    compare_splits(&shallow, damaged, &mut failures);
    let fast = AzaJsonParser {
        fail_fast: true,
        ..Default::default()
    };
    compare_splits(
        &fast,
        "{\\\"a\\\\u\":\\\\\"x| \\\\\" \\\\n\\\"}",
        &mut failures,
    );
    for (text, disabled) in [
        (
            r#"[{}, {{ "trailing": "comma",}"#,
            AzaJsonSwitchableRepair::UnclosedObject,
        ),
        (
            "\t{\"tags\":\"a, b,c\\ords\",\"y\"],\"t\":15}",
            AzaJsonSwitchableRepair::DroppedMember,
        ),
        (
            "{\\\"a\\\u{feff} \\\\\\\"y\\\\\\True\" \\\\\"n{\"a\":n\\\"}",
            AzaJsonSwitchableRepair::EscapedDelimiter,
        ),
        (
            "{\"items\": [1, \"two\", true, name\": \"John\"}, [\"in;r\"uédefined\"array\"], \"undefined\"]}",
            AzaJsonSwitchableRepair::UnclosedArray,
        ),
    ] {
        let mut parser = AzaJsonParser {
            max_errors: NonZeroUsize::MIN,
            ..Default::default()
        };
        parser.recover = parser.recover.without(disabled);
        compare_splits(&parser, text, &mut failures);
    }
    assert!(failures.is_empty(), "{failures:#?}");
}

#[test]
fn interrupted_array_item_keeps_its_separator() {
    let input = "[{\"x\":1,\n{\"x\":2}]";
    let mut parser = AzaJsonParser::default();
    parser.recover = parser
        .recover
        .without(AzaJsonSwitchableRepair::MissingComma)
        .without(AzaJsonSwitchableRepair::TrailingComma);
    for repaired in [parser.repair(input), parser.repair(input.as_bytes())] {
        assert_eq!(
            repaired.unwrap().value.as_str(),
            Some("[{\"x\":1},\n{\"x\":2}]")
        );
    }
    let mut failures = Vec::new();
    compare_splits(&parser, input, &mut failures);
    assert!(failures.is_empty(), "{failures:#?}");
}

#[test]
fn chunk_edges_preserve_the_recovered_items() {
    let defaults = AzaJsonParser::default();
    let off = defaults
        .recover
        .without(AzaJsonSwitchableRepair::UnquotedString);
    let mut failures = Vec::new();
    for (text, recover, max_errors) in [
        (
            "\u{feff}{\"a\":1},\":,",
            defaults
                .recover
                .without(AzaJsonSwitchableRepair::BomRemoved),
            defaults.max_errors,
        ),
        (
            "\u{2028}\"just a s\"name\": \"Jot\u{2028}ring日\"",
            defaults
                .recover
                .without(AzaJsonSwitchableRepair::NonJsonWhitespace),
            defaults.max_errors,
        ),
        (
            "{\"a\"],{\"b\":1\u{feff},{\"b\":2}b\":1",
            defaults.recover,
            defaults.max_errors,
        ),
        (r#"{""\""}"\""}"#, defaults.recover, defaults.max_errors),
        (r#"{"q"\""}:"\""}"#, defaults.recover, defaults.max_errors),
        (
            "\u{feff}\u{feff}`\"`\": \"",
            defaults.recover,
            defaults.max_errors,
        ),
        (r#"["["',',]'','"]"#, defaults.recover, defaults.max_errors),
        ("[1\n, 2, 3]", off, defaults.max_errors),
        (r"[1\n, 2, 3]", off, defaults.max_errors),
        ("[;1, 2, 3]", off, NonZeroUsize::MIN),
        (
            "\u{feff}{\"\":1}",
            defaults
                .recover
                .without(AzaJsonSwitchableRepair::BomRemoved),
            NonZeroUsize::MIN,
        ),
        (r#"{""b2}"""#, defaults.recover, defaults.max_errors),
        (r#"{""a}a}"""#, defaults.recover, defaults.max_errors),
        ("[1\n, 2, 3]", defaults.recover, NonZeroUsize::MIN),
        (
            r#"<script>alert("xss")"#,
            AzaJsonRecoverSwitches::ALL,
            defaults.max_errors,
        ),
        ("true", AzaJsonRecoverSwitches::ALL, defaults.max_errors),
        ("null", AzaJsonRecoverSwitches::ALL, defaults.max_errors),
        (
            r#""Jo{"name": "John"}"#,
            defaults
                .recover
                .without(AzaJsonSwitchableRepair::UnescapedQuote),
            defaults.max_errors,
        ),
    ] {
        let parser = AzaJsonParser {
            recover,
            max_errors,
            diagnostics: AzaJsonDiagnosticsMode::On,
            ..AzaJsonParser::default()
        };
        if max_errors == NonZeroUsize::MIN && recover != defaults.recover {
            let failed = parser.parse_many(text).next().unwrap().unwrap_err();
            let AzaJsonParseFailure::PolicyRefused {
                recovered: Some(kept),
                ..
            } = failed.failure
            else {
                panic!("expected a refused prefix for {text}");
            };
            let expected = if text.starts_with('[') {
                r#"[";1",2]"#
            } else {
                "{}"
            };
            assert_eq!(partial_json_repair::canonical_of(&kept.value), expected);
        }
        compare_splits(&parser, text, &mut failures);
    }
    let strict = AzaJsonParser {
        repair_broken: false,
        diagnostics: AzaJsonDiagnosticsMode::On,
        ..defaults
    };
    compare_splits(&strict, "[\"[1, \"\0c]more\"]", &mut failures);
    assert!(failures.is_empty(), "{failures:#?}");
}

fn compare_splits(parser: &AzaJsonParser, text: &str, failures: &mut Vec<String>) {
    'splits: for i in 0..=text.len() {
        for j in i..=text.len() {
            let (whole, streamed) = deliveries(parser, text, [i, j]);
            if streamed != whole {
                failures.push(format!("{text:?} {i},{j} {whole:?} vs {streamed:?}"));
                break 'splits;
            }
        }
    }
}

#[test]
fn chunk_edges_preserve_the_root_under_duplicate_resolution() {
    let parser = AzaJsonParser {
        duplicate_keys: AzaJsonDuplicateKeys::Resolve,
        ..AzaJsonParser::default()
    };
    let text = r#"{]o":{,2]], ,"k'i":1},"n:[[,2]]}"#;
    for i in 0..=text.len() {
        for j in i..=text.len() {
            let (whole, streamed) = deliveries(&parser, text, [i, j]);
            assert_eq!(streamed, whole, "{i},{j}");
        }
    }
}

#[test]
fn comments_cannot_keep_the_comma_of_a_dropped_member() {
    let parser = AzaJsonParser::default();
    let input = "{\n    tems    // This is a comment\n        \"name\": \"John\", // inline comment\n        \"age\"//: 30\n  :      // Another comment\n      }";
    let fixed = parser.repair(input).unwrap();
    assert_eq!(
        serde_json::from_str::<serde_json::Value>(fixed.value.as_str().unwrap()).unwrap(),
        serde_json::json!({"name":"John"})
    );
    for mask in 0..32 {
        let [a, b, c, d, e] =
            [1, 2, 4, 8, 16].map(|bit| if mask & bit == 0 { "" } else { " /*x*/ //y\n " });
        for (input, expected) in [
            (
                format!("{{bad //start\n \"name\":\"John\"{a},{b}\"age\"{c}:{d}{e}}}"),
                serde_json::json!({"name":"John"}),
            ),
            (
                format!("{{bad //start\n \"name\":\"John\"{a},{b}\"age\"{c}:{d}30{e}"),
                serde_json::json!({"name":"John","age":30}),
            ),
            (format!("[1{a},{b}2{c},{d}{e}]"), serde_json::json!([1, 2])),
        ] {
            let fixed = parser.repair(input.as_str()).unwrap();
            let text = fixed.value.as_str().unwrap();
            assert_eq!(
                serde_json::from_str::<serde_json::Value>(text).ok(),
                Some(expected),
                "{input:?} became {text:?}"
            );
        }
    }
}

#[test]
fn reordered_members_keep_only_json_layout() {
    let input = "{a:1,b:2,\u{c}c:3,b:4}";
    let parser = AzaJsonParser {
        duplicate_keys: AzaJsonDuplicateKeys::Resolve,
        ..AzaJsonParser::default()
    };
    let fixed = parser.repair(input).unwrap();
    let text = fixed.value.as_str().unwrap();
    assert_eq!(
        serde_json::from_str::<serde_json::Value>(text).unwrap(),
        serde_json::json!({"a":1,"b":4,"c":3})
    );
}

#[test]
fn randomly_damaged_texts_keep_every_promise() {
    let budget = std::env::var("FUZZ_SECONDS")
        .ok()
        .map(|text| Duration::from_secs(text.parse().expect("FUZZ_SECONDS: whole seconds")));
    let texts: Vec<String> = corpus_texts()
        .into_iter()
        .filter(|text| !text.is_empty() && text.len() <= CAP)
        .collect();
    let seed = budget.map_or(0x5eed, |_| {
        std::time::SystemTime::now()
            .duration_since(std::time::UNIX_EPOCH)
            .expect("a clock past 1970")
            .subsec_nanos()
            .into()
    });
    let started = Instant::now();
    let read = AtomicU64::new(0);
    // The short search reads the same texts on every machine.
    let threads = budget.map_or(8, |_| {
        std::thread::available_parallelism().map_or(1, usize::from) as u64
    });
    // What each thread reads now: a read that never ends can only be told from outside.
    let readings: Vec<Mutex<Option<(Instant, String)>>> =
        (0..threads).map(|_| Mutex::new(None)).collect();
    let done = AtomicBool::new(false);
    let watch = || {
        while !done.load(Ordering::Relaxed) {
            std::thread::sleep(Duration::from_millis(50));
            for reading in &readings {
                if let Some((since, text)) = &*reading.lock().expect("no reader panics")
                    && since.elapsed() > Duration::from_secs(10)
                {
                    eprintln!("NOT it ends: {text:?}");
                    std::process::abort();
                }
            }
        }
    };
    let search = &|thread: u64, reading: &Mutex<Option<(Instant, String)>>| {
        let mut dice = Dice((seed + thread + 1).wrapping_mul(0x9e37_79b9_7f4a_7c15) | 1);
        // The shortest input for each promise: the easiest one to read.
        let mut found = BTreeMap::<&str, (String, String)>::new();
        let mut turn = 0;
        while budget.map_or(turn < 1500, |budget| started.elapsed() < budget) {
            turn += 1;
            let text = damaged(&mut dice, &texts);
            *reading.lock().expect("one writer") = Some((Instant::now(), text.clone()));
            let (parser, names) = settings(&mut dice);
            // Keep the byte splits even when the reader panics inside a character.
            let mut splits = [dice.below(text.len() + 1), dice.below(text.len() + 1)];
            splits.sort_unstable();
            let caught = std::panic::catch_unwind(|| broken(&parser, &names, &text, splits));
            *reading.lock().expect("one writer") = None;
            let failure = match caught {
                Ok(failure) => failure,
                Err(_) => Some(("no panic", format!("{names}split {splits:?}"))),
            };
            if let Some((promise, detail)) = failure
                && found
                    .get(promise)
                    .is_none_or(|(old, _)| text.len() < old.len())
            {
                found.insert(promise, (text, detail));
            }
        }
        read.fetch_add(turn, Ordering::Relaxed);
        found
    };
    let mut found = BTreeMap::<&str, Vec<(String, String)>>::new();
    std::thread::scope(|scope| {
        scope.spawn(watch);
        let running: Vec<_> = (0..threads)
            .zip(&readings)
            .map(|(thread, reading)| scope.spawn(move || search(thread, reading)))
            .collect();
        for thread in running {
            for (promise, case) in thread.join().expect("the search itself never panics") {
                found.entry(promise).or_default().push(case);
            }
        }
        done.store(true, Ordering::Relaxed);
    });
    println!("{} damaged texts read", read.load(Ordering::Relaxed));
    let report: String = found
        .iter_mut()
        .flat_map(|(promise, cases)| {
            cases.sort_by_key(|(text, _)| text.len());
            cases
                .iter()
                .take(5)
                .map(move |(text, detail)| format!("NOT {promise}: {text:?}\n  {detail}\n"))
        })
        .collect();
    assert!(report.is_empty(), "{report}");
}
