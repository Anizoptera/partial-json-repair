//! HLD P3 over the whole corpus: a stream fed any two-chunk split of a corpus text gives the
//! values whole-input `parse_many` gives. Readers keep their own copies of recovery decisions where
//! a copy earns its speed (`src/AGENTS.md` "One grammar decision"), and a copy that drifts answers
//! differently only at some split; the recorded corpus replays only the chunkings its seeds name,
//! so this replay is what catches drift mechanically (a stray quote after a chunk edge lost a tenth
//! of a real log's records while every recorded row matched).

use partial_json_repair::{AzaJsonBytes, AzaJsonParser, parse_stream};
use std::io;

/// Rows up to this size are split at every byte; the corpus holds about 500 of them and the
/// replay parses about 2 MB in all, so it fits the test gate.
const CAP: usize = 512;

pub(crate) fn corpus_texts() -> Vec<String> {
    let bank = |name: &str| {
        std::fs::read_to_string(format!(
            "{}/../../../corpus/{name}",
            env!("CARGO_MANIFEST_DIR")
        ))
        .expect("an input bank")
    };
    // Both banks: inherited inputs and hand-authored seeds (a seed is where a fixed defect lands).
    let rows = bank("corpus.jsonl") + &bank("seeds.jsonl");
    AzaJsonParser::default()
        .parse_many(rows.as_str())
        .filter_map(|row| {
            let row = row.expect("the corpus is strict JSON lines");
            match row.value.root() {
                // A `chunks` row is one text delivered in pieces; here it is split everywhere.
                partial_json_repair::AzaJson::Object(members)
                    if members.get("chunks").is_some() =>
                {
                    let Some(partial_json_repair::AzaJson::Array(chunks)) = members.get("chunks")
                    else {
                        return None;
                    };
                    chunks
                        .iter()
                        .map(|chunk| match chunk {
                            partial_json_repair::AzaJson::String(
                                partial_json_repair::AzaJsonString::Text(text),
                            ) => Some(text.clone().into_owned()),
                            _ => None,
                        })
                        .collect::<Option<String>>()
                }
                partial_json_repair::AzaJson::Object(members) => match members.get("text") {
                    // A text holding a lone surrogate cannot be fed as UTF-8 bytes; the byte rows of the
                    // corpus and the encoding tests cover those.
                    Some(partial_json_repair::AzaJson::String(
                        partial_json_repair::AzaJsonString::Text(text),
                    )) => Some(text.into_owned()),
                    _ => None,
                },
                _ => None,
            }
        })
        .collect()
}

/// One item as the caller reads it: the recovered value, or that the item failed.
fn render<T: core::fmt::Debug, E>(item: Result<T, E>) -> String {
    item.map_or_else(|_| "FAILED".to_owned(), |value| format!("{value:?}"))
}

#[test]
fn every_split_of_every_corpus_text_streams_what_whole_input_reads() {
    let texts = corpus_texts();
    assert!(texts.len() > 600, "corpus text rows found: {}", texts.len());
    let mut wrong = Vec::new();
    for text in texts.iter().filter(|text| text.len() <= CAP) {
        let whole: Vec<String> = AzaJsonParser::default()
            .parse_many(text.as_str())
            .map(|item| render(item.map(|done| format!("{:?}", done.value.root()))))
            .collect();
        let bytes = text.as_bytes();
        for split in 1..bytes.len() {
            let chunks = [bytes[..split].to_vec(), bytes[split..].to_vec()]
                .map(|b| Ok::<_, io::Error>(AzaJsonBytes(b.into_boxed_slice())));
            let streamed: Vec<String> = parse_stream(chunks.into_iter())
                .map(|item| render(item.map(|done| format!("{:?}", done.value.root()))))
                .collect();
            if streamed != whole {
                wrong.push(format!("{text:?} split {split}"));
                break;
            }
        }
    }
    assert!(
        wrong.is_empty(),
        "{} rows differ:\n{}",
        wrong.len(),
        wrong.join("\n")
    );
}

/// A selected `parse_many` read item by item (`next`) and one read in bounded steps deliver the same
/// items for every corpus text: `next` may answer from a search or a whole document, `step` reads
/// value by value. Each text follows a clean matching root, so damage stands behind a match.
#[test]
fn every_corpus_text_selects_the_same_item_by_item_and_in_steps() {
    use partial_json_repair::AzaJsonPathSegment as Seg;
    let texts = corpus_texts();
    let key = |k: &'static str| Seg::Key(k.into());
    let parsers = [
        vec![
            vec![Seg::AnyDepth, key("a")],
            vec![Seg::AnyDepth, key("b")],
            vec![Seg::AnyDepth, key("content")],
        ],
        vec![vec![key("a")]],
        vec![vec![Seg::Any]],
    ]
    .map(|paths| AzaJsonParser::default().select(paths).expect("selector"));
    let head = format!("{{\"a\":\"{}\"}}\n{}", "x".repeat(60), " ".repeat(70));
    let mut wrong = Vec::new();
    for parser in &parsers {
        for text in &texts {
            let input = format!("{head}{text}");
            let walked: Vec<String> = parser
                .parse_many(input.as_str())
                .map(|item| layout_trimmed(&input, item))
                .collect();
            let mut recovery = parser.parse_many(input.as_str());
            let mut scanned = Vec::new();
            loop {
                match recovery.step(core::num::NonZeroUsize::MAX) {
                    core::task::Poll::Ready(Some(item)) => {
                        scanned.push(layout_trimmed(&input, item))
                    }
                    core::task::Poll::Ready(None) => break,
                    core::task::Poll::Pending => {}
                }
            }
            if walked != scanned {
                wrong.push(format!(
                    "{text:?}\n  walked:  {walked:?}\n  scanned: {scanned:?}"
                ));
            }
        }
    }
    assert!(
        wrong.is_empty(),
        "{} reads differ (a difference can sit in a reader both routes share, such as recovery resumed mid-input or a gate at a slice edge: first run plain unselected `parse_many` on the same input):\n{}",
        wrong.len(),
        wrong.join("\n")
    );
}

/// One selected item as text, its match span ended before any whitespace it closes with. Recovery
/// ends a word literal's span past the layout after it (`true ,` spans `true `; numbers,
/// strings and containers end at the value), while the walk ends it at the value: a known defect of
/// recovery, shared with the TypeScript package. Every
/// other part of the item is compared as delivered.
fn layout_trimmed<'a, E: core::fmt::Debug>(
    input: &str,
    item: Result<
        partial_json_repair::AzaJsonSuccess<
            'a,
            partial_json_repair::AzaJsonMatch<'a, partial_json_repair::AzaJsonDocument<'a>>,
        >,
        E,
    >,
) -> String {
    let item = item.map(|mut success| {
        // Spans are opt-in under `locations`; without them there is nothing to trim.
        if let Some(span) = success.value.span.as_mut() {
            let bytes = input.as_bytes();
            while span.end.offset > span.start.offset
                && matches!(bytes[span.end.offset - 1], b' ' | b'\t' | b'\n' | b'\r')
            {
                span.end.offset -= 1;
            }
        }
        success
    });
    format!("{item:?}")
}

/// Every value `*` and `*.*` name in `root`, with its path.
fn children<'v>(
    root: &partial_json_repair::AzaJson<'v>,
    levels: usize,
) -> Vec<(
    Vec<partial_json_repair::AzaJsonPathStep<'static>>,
    partial_json_repair::AzaJson<'v>,
)> {
    use partial_json_repair::{AzaJson, AzaJsonPathStep as Step};
    let mut found = vec![(Vec::new(), root.clone())];
    for _ in 0..levels {
        let mut next = Vec::new();
        for (path, value) in found {
            let mut add = |step: Step<'static>, value: AzaJson<'v>| {
                let mut path = path.clone();
                path.push(step);
                next.push((path, value));
            };
            match value {
                AzaJson::Array(items) => {
                    for (at, item) in items.iter().enumerate() {
                        add(Step::Index(at), item);
                    }
                }
                AzaJson::Object(object) => {
                    for (key, value) in object.members() {
                        add(Step::Key(key.into_owned()), value);
                    }
                }
                _ => {}
            }
        }
        found = next;
    }
    found
}

/// A selection names what reading the whole value and then the path gives, on every corpus text:
/// damaged, cut, in prose or in lines. The source text of a match, and its repaired text, read as
/// the match.
#[test]
fn every_corpus_text_selects_what_a_whole_read_holds() {
    use partial_json_repair::{AzaJson, AzaJsonPathSegment as Seg};
    let mut wrong = Vec::new();
    for locations in [false, true] {
        for levels in [1, 2] {
            let parser = AzaJsonParser {
                locations,
                ..AzaJsonParser::default()
            };
            let selected = parser
                .clone()
                .select(vec![vec![Seg::Any; levels]])
                .expect("selector");
            for text in corpus_texts() {
                let whole: Vec<_> = parser.parse_many(text.as_str()).collect();
                let want: Vec<_> = whole
                    .iter()
                    .enumerate()
                    .filter_map(|(at, item)| Some((at, item.as_ref().ok()?)))
                    .flat_map(|(at, item)| {
                        children(&item.value.root(), levels)
                            .into_iter()
                            .map(move |(path, value)| format!("{at} {path:?} {value:?}"))
                    })
                    .collect();
                let got: Vec<_> = selected.parse_many(text.as_str()).flatten().collect();
                let named: Vec<_> = got
                    .iter()
                    .map(|item| {
                        let found = &item.value;
                        format!(
                            "{} {:?} {:?}",
                            found.value_index,
                            &found.path[..],
                            found.value.root()
                        )
                    })
                    .collect();
                if named != want {
                    wrong.push(format!("{text:?}\n  whole: {want:?}\n  named: {named:?}"));
                }
                let Ok(texts) = selected.repair(text.as_str()) else {
                    continue;
                };
                let read = selected.parse(text.as_str()).expect("as repaired");
                // The text of what the end of the input cut means something else with more after it.
                let cut = read
                    .completion
                    .is_some_and(|completion| !completion.is_complete());
                let values = read.value;
                assert_eq!(values.len(), texts.value.len());
                let whole = values.len() - usize::from(cut && !values.is_empty());
                // `undefined` and `NaN` have no JSON spelling, so values compare as written.
                let written =
                    |value: &AzaJson<'_>| partial_json_repair::to_string(value).expect("writes");
                let spans = selected.find_json_span(text.as_str()).expect("as repaired");
                let found = values.iter().zip(&texts.value).zip(&spans.value);
                for ((value, spelled), span) in found.take(whole) {
                    let source = &text[span.value.start.offset..span.value.end.offset];
                    let want = written(&value.value.root());
                    for source in [spelled.value.as_str().expect("text"), source] {
                        let alone = AzaJsonParser::default().parse(source);
                        // A word without quotes is a value only among others.
                        let listed = format!("[{source}\n]");
                        let listed = AzaJsonParser::default().parse(listed.as_str());
                        let same = alone.is_ok_and(|read| written(&read.value.root()) == want)
                            || listed.is_ok_and(|read| match read.value.root() {
                                AzaJson::Array(items) => {
                                    items.get(0).is_some_and(|item| written(&item) == want)
                                }
                                _ => false,
                            });
                        if !same {
                            wrong.push(format!("{text:?}\n  {source:?} is not {value:?}"));
                        }
                    }
                }
            }
        }
    }
    assert!(
        wrong.is_empty(),
        "{} differ:\n{}",
        wrong.len(),
        wrong[..wrong.len().min(40)].join("\n")
    );
}
