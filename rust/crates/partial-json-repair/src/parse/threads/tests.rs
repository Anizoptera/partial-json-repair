//! Whatever a cut lands on, the runs together hold what one reader finds.

use super::{AzaJsonValueRun, cuts};
use crate::parse::whole::WholeText;
use crate::{AzaJsonInput, AzaJsonParseFailure, AzaJsonParser, to_string};
use alloc::{format, string::String, vec::Vec};
use core::num::NonZeroUsize;

const THREADS: NonZeroUsize = NonZeroUsize::new(3).unwrap();

fn seen<'a>(run: &mut AzaJsonValueRun<'a, '_>) -> Vec<<AzaJsonValueRun<'a, 'a> as Iterator>::Item> {
    run.collect()
}

/// The items without the number of the value in a refusal, which counts within a run.
fn unnumbered<'a>(
    items: impl Iterator<Item = <AzaJsonValueRun<'a, 'a> as Iterator>::Item>,
) -> Vec<<AzaJsonValueRun<'a, 'a> as Iterator>::Item> {
    let unnumbered = items.map(|mut item| {
        if let Err(failed) = &mut item
            && let AzaJsonParseFailure::PolicyRefused { issue, .. } = &mut failed.failure
        {
            issue.value_index = 0;
        }
        item
    });
    unnumbered.collect()
}

/// Reads `text` cut at each of `at` and compares it with one reader. How many runs counted.
fn read_cut(options: &AzaJsonParser, text: &str, at: &[usize]) -> usize {
    let one = unnumbered(options.parse_many(text));
    let whole = WholeText::of(AzaJsonInput::from(text)).ok().unwrap();
    let runs = options.read_runs(whole, at, THREADS, &seen);
    let counted = runs.len();
    let many = unnumbered(runs.into_iter().flatten());
    assert_eq!(many, one, "{text:?} cut at {at:?} under {options:?}");
    counted
}

/// Every line that starts with a bracket, whether or not it can start a value.
fn bracket_lines(text: &str) -> Vec<usize> {
    let bytes = text.as_bytes();
    let starts = |&at: &usize| bytes[at - 1] == b'\n' && matches!(bytes[at], b'{' | b'[');
    let lines = (1..bytes.len()).filter(starts);
    core::iter::once(0).chain(lines).collect()
}

pub(in crate::parse) fn settings() -> Vec<AzaJsonParser> {
    alloc::vec![
        AzaJsonParser::default(),
        AzaJsonParser {
            locations: true,
            ..AzaJsonParser::default()
        },
        AzaJsonParser {
            required_keys: alloc::vec!["b".into()],
            ..AzaJsonParser::default()
        },
        AzaJsonParser {
            object_only: true,
            ..AzaJsonParser::default()
        },
        AzaJsonParser {
            fail_fast: true,
            repair_broken: false,
            ..AzaJsonParser::default()
        },
        AzaJsonParser {
            repair_broken: false,
            recover: crate::AzaJsonRecoverSwitches::NONE,
            ..AzaJsonParser::default()
        },
        AzaJsonParser {
            fail_fast: true,
            max_depth: NonZeroUsize::new(2).unwrap(),
            max_scalar: NonZeroUsize::new(4).unwrap(),
            ..AzaJsonParser::default()
        },
        AzaJsonParser {
            duplicate_keys: crate::AzaJsonDuplicateKeys::Resolve,
            ..AzaJsonParser::default()
        },
    ]
}

/// Lines that leave something open, close too much, or only look like values.
const LINES: &[&str] = &[
    "{\"a\":1}",
    "{\"b\":2}\r",
    "[1,2]",
    "{\"a\":",
    "[{\"a\":1},",
    "{\"a\":\"x",
    "{\"a\":\"x\n{\"b\":3}\"}",
    "}",
    "]",
    "```json",
    "```",
    "/* open",
    "*/",
    "// note",
    "said: [1]",
    "42",
    "\"s\"",
    "",
    ",",
    "{\"a\":1},",
    "{\"b\":{\"a\":[1,\n{\"c\":2}\n]}}",
    "{'a':1}",
    "<think>",
    "</think>",
    "{\"a\":1,\"a\":2}",
    "{id:7}",
    "callback(",
    ")",
    "{\"a\":1}}",
    "tru",
    "words",
    "[1]",
    "{}",
    "[[[[1,2]]]]",
    "/* note */",
    ",\"b\":2}",
    "\"b\":2}",
    "b:2}",
    ": 3",
    "\u{feff}",
];

#[test]
fn a_cut_at_any_line_changes_no_value() {
    let settings = settings();
    let mut state = 0x2545_F491_4F6C_DD1D_u64;
    let mut next = |to: usize| {
        state ^= state << 13;
        state ^= state >> 7;
        state ^= state << 17;
        usize::try_from(state % to as u64).unwrap()
    };
    let (mut counted, mut dropped) = (0, 0);
    let rounds = 20_000;
    for round in 0..rounds {
        let text: Vec<_> = (0..2 + next(9)).map(|_| LINES[next(LINES.len())]).collect();
        let text = text.join("\n");
        let at = bracket_lines(&text);
        let options = &settings[round % settings.len()];
        let runs = read_cut(options, &text, &at);
        counted += runs;
        dropped += at.len() - runs;
    }
    // Both outcomes of a cut were met.
    assert!(
        counted > rounds && dropped > rounds / 10,
        "{counted} {dropped}"
    );
}

#[test]
fn lines_of_json_are_cut_where_values_start() {
    let line = "{\"id\":1,\"tags\":[\"a\",{\"b\":2}]}\n";
    let pretty = "{\n\"id\":\n[\n{\"a\":1},\n{\n},\n[2]\n]\n}\n";
    for value in [line, pretty] {
        let text = value.repeat(100);
        let at = cuts(text.as_bytes(), 1);
        assert_eq!(at, (0..100).map(|n| n * value.len()).collect::<Vec<_>>());
        assert_eq!(read_cut(&AzaJsonParser::default(), &text, &at), 100);
    }
}

#[test]
fn long_input_is_shared_out_in_order_whatever_the_caller_takes() {
    let text: String = (0..60_000).map(|n| format!("{{\"id\":{n}}}\n")).collect();
    let options = AzaJsonParser::default();
    let runs = options.parse_many_on_threads(&*text, THREADS, |run| {
        run.map(|item| to_string(&item.unwrap().value).unwrap() + "\n")
            .collect::<String>()
    });
    assert!(runs.len() > 2);
    assert_eq!(runs.concat(), text);
    let firsts =
        options.parse_many_on_threads(text.as_bytes(), THREADS, |run| run.next().is_some());
    assert_eq!(firsts, alloc::vec![true; runs.len()]);
    // One thread, and settings that count over all values.
    let one = options.parse_many_on_threads(&*text, NonZeroUsize::MIN, |run| run.count());
    assert_eq!(one, [60_000]);
    let counts = AzaJsonParser {
        max_errors: NonZeroUsize::MIN,
        ..options
    };
    assert_eq!(
        counts.parse_many_on_threads(&*text, THREADS, |run| run.count()),
        [60_000]
    );
}

#[test]
fn one_value_on_threads_is_the_answer_of_one_reader() {
    let item = "{\"b\":[1,{\"é\":\"x,\\\"y\\\"\"}],\"a\":-1.5e3},";
    let items = item.repeat(2 * super::RUN / item.len() + 1);
    let whole = format!("[{items}{{}}]");
    let near_the_end = whole.len() - 20;
    let mut texts = alloc::vec![
        whole.clone(),
        format!(" {{\"a\":[[{items}1]],\"b\":{{\"a\":1,\"a\":2}}}}\n"),
        format!("{whole} {whole}"),
        format!("{whole}]"),
        whole[..near_the_end].into(),
        whole.replacen("{\"b\"", "{b", 1),
        format!("[{items}]"),
        "\"a,\"".repeat(200_000),
    ];
    texts.push(whole.replace("[1,", "[1 , "));
    let by_pieces = |text: &str| {
        crate::yy::on_threads::parse_on_threads::<false>(text.as_bytes(), 512, true, THREADS)
    };
    assert!(texts[..2].iter().all(|text| by_pieces(text).is_some()));
    for text in &texts {
        for options in settings() {
            let one = options.parse(&**text);
            assert_eq!(
                options.parse_on_threads(&**text, THREADS),
                one,
                "{options:?}"
            );
            let bytes = options.parse_on_threads(text.as_bytes(), THREADS);
            assert_eq!(bytes, options.parse(text.as_bytes()), "{options:?}");
        }
    }
    let mut malformed = whole.into_bytes();
    malformed[near_the_end - 16] = 0xff;
    let units = crate::AzaJsonUtf16::new(&texts[0].encode_utf16().collect::<Vec<_>>());
    let options = AzaJsonParser::default();
    assert_eq!(
        options.parse_on_threads(&*malformed, THREADS),
        options.parse(&*malformed)
    );
    assert_eq!(
        options.parse_on_threads(&units, THREADS),
        options.parse(&units)
    );
}

#[test]
fn a_refusal_is_numbered_within_its_run() {
    let text = "{\"a\":1}\n{\"a\":2}\n{'a':3}\n";
    let strict = AzaJsonParser {
        repair_broken: false,
        recover: crate::AzaJsonRecoverSwitches::NONE,
        ..AzaJsonParser::default()
    };
    let whole = WholeText::of(AzaJsonInput::from(text)).ok().unwrap();
    for (at, expected) in [(&[0, 8][..], 1), (&[0, 16], 0)] {
        let runs = strict.read_runs(whole, at, THREADS, &|run: &mut AzaJsonValueRun<'_, '_>| {
            let refused = run.filter_map(Result::err).next()?;
            let AzaJsonParseFailure::PolicyRefused { issue, .. } = refused.failure else {
                return None;
            };
            Some((issue.value_index, issue.line))
        });
        assert_eq!(runs, [None, Some((expected, 3))]);
    }
}
