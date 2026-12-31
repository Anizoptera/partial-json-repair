//! Same documents, expected values and read schedule as the JS comparison.
//! A missing speed stays a row so a wrong answer cannot vanish from the report.
//!
//! The one Rust capture: `throughput` mode prints each result as a row for the explorer, and
//! `baseline` mode collects the same results into the `{runtime, rates}` shape `baseline.ts`
//! divides into ratios. One reader table and one run serve both, so a reader added here is timed
//! for both outputs and the two can never hold different reader sets.
mod borrowed;
use super::{OPTIONS, black_box, jobs::recovery::document, timing::elapsed, trees};
use partial_json_repair::{AzaJsonStreamParser, canonical_of};
use serde::Deserialize;
use serde_json::{Value, json};
use std::collections::BTreeMap;

#[derive(Deserialize)]
struct Request {
    cases: BTreeMap<String, String>,
    wants: BTreeMap<String, Value>,
    /// Streaming sessions (`baseline.ts` `streamSessions`); absent means documents only.
    #[serde(default)]
    sessions: Vec<Session>,
    /// Each recorded reader's owed documents (`inspection-scope.ts` `owedBy`); absent in the
    /// manual `throughput` mode, where every cell prints.
    #[serde(default)]
    owed: Option<BTreeMap<String, Vec<String>>>,
}

/// Where each timed result goes: a printed row, or the rates map of the baseline shape. A cell
/// without a rate carries why, in the verdict words `bench/prior-art/verdicts.ts` owns: the page
/// shows a strict reader refusing a dialect as "call failed" and a wrong answer as "answer differs";
/// one word for both painted every refusal as a red wrong answer.
pub(super) type Out<'a> = dyn FnMut(&str, &str, Result<f64, Rejection>, Option<usize>) + 'a;

/// A cell with no rate: its verdict, and what the check saw (the library's error for a failed call;
/// for another answer the first differing path, spelled as `bench/prior-art/same-value.ts`
/// `seenDifference` spells it), so the page answers "failed with what?" and "differs how?" without
/// a rerun. `None` only where nothing kept it (a copy's replay, a prefix miss).
#[derive(Debug, Clone, PartialEq)]
pub(super) struct Rejection {
    pub(super) verdict: &'static str,
    pub(super) seen: Option<String>,
}

/// The first place `got` departs from `want`, with both values there.
fn seen_difference(want: &Value, got: &Value, path: &mut String) -> Option<String> {
    let preview = |v: Option<&Value>| match v {
        None => "nothing".to_owned(),
        Some(v) => {
            let text = v.to_string();
            if text.chars().count() > 40 {
                text.chars().take(39).collect::<String>() + "…"
            } else {
                text
            }
        }
    };
    let here = |path: &str, a: Option<&Value>, b: Option<&Value>| {
        Some(format!(
            "${path}: source {}, got {}",
            preview(a),
            preview(b)
        ))
    };
    match (want, got) {
        (Value::Array(a), Value::Array(b)) => {
            for i in 0..a.len().max(b.len()) {
                let len = path.len();
                path.push_str(&format!("[{i}]"));
                let found = match (a.get(i), b.get(i)) {
                    (Some(x), Some(y)) => seen_difference(x, y, path),
                    (x, y) => here(path, x, y),
                };
                path.truncate(len);
                if found.is_some() {
                    return found;
                }
            }
            None
        }
        (Value::Object(a), Value::Object(b)) => {
            for (k, x) in a {
                let len = path.len();
                path.push_str(&format!(".{k}"));
                let found = match b.get(k) {
                    Some(y) => seen_difference(x, y, path),
                    None => here(path, Some(x), None),
                };
                path.truncate(len);
                if found.is_some() {
                    return found;
                }
            }
            b.iter()
                .find(|(k, _)| !a.contains_key(*k))
                .and_then(|(k, y)| here(&format!("{path}.{k}"), None, Some(y)))
        }
        _ if want == got => None,
        _ => here(path, Some(want), Some(got)),
    }
}

/// The reader returned no answer (a refusal or an error).
const FAILED: &str = "call failed";
/// The reader's final answer is a value other than the source's.
const DIFFERS: &str = "answer differs";
/// The final answer matched, but a scheduled intermediate read missed or changed the source
/// prefix, so the timed run is not the streaming job the row names.
const PREFIX: &str = "prefix differs";

#[derive(Deserialize)]
struct Session {
    text: String,
    plans: Vec<Plan>,
}

#[derive(Deserialize)]
struct Plan {
    /// The job name rates are stored under, spelled once in `bench/prior-art/stream-schedule.ts`.
    job: String,
    chunk: usize,
    frames: Vec<Frame>,
}

// The generator sends only the open row. Earlier records still have to match
// in full, in order, while this view is live.
#[derive(Deserialize)]
struct Frame {
    at: usize,
    count: usize,
    tail: Option<Value>,
}

impl Frame {
    fn matches(&self, actual: &str, source: &Value) -> bool {
        let Ok(Value::Array(rows)) = serde_json::from_str(actual) else {
            return false;
        };
        let Some(expected) = source.as_array() else {
            return false;
        };
        rows.len() == self.count + usize::from(self.tail.is_some())
            && expected.get(..self.count) == rows.get(..self.count)
            && rows.get(self.count) == self.tail.as_ref()
    }
}

/// A matching final answer still fails when a scheduled intermediate read missed or changed the
/// source prefix (`miss` holds the first such read): the timed run is then not the streaming job the
/// row names. The miss is kept as text so the cell says which read departed, as a whole-answer
/// difference does. None where every scheduled read matched or the job schedules none.
fn prefixed(verdict: Result<(), Rejection>, miss: Option<String>) -> Result<(), Rejection> {
    verdict.and(miss.map_or(Ok(()), |seen| {
        Err(Rejection {
            verdict: PREFIX,
            seen: Some(seen),
        })
    }))
}

/// The first scheduled read that departed, else the first scheduled read that never came.
fn first_miss<'f>(
    miss: Option<String>,
    mut left: impl Iterator<Item = &'f Frame>,
) -> Option<String> {
    miss.or_else(|| {
        left.next()
            .map(|frame| format!("scheduled read after chunk {} never arrived", frame.at))
    })
}

fn departed(at: usize) -> String {
    format!("view after chunk {at} is absent or departs from the source prefix")
}

/// One streamed item as an owned answer: its value, or its parse failure's message.
fn item_value(item: &partial_json_repair::AzaJsonStreamItem<'_>) -> Result<Value, Option<String>> {
    match item.as_ref() {
        Ok(_) => value(&canonical_of(item)).ok_or(None),
        Err(failure) => Err(Some(failure.to_string())),
    }
}

/// A stream's answer for one document from everything it yielded: a failed item or no value at all
/// is no answer; several values for one document is a different answer (shown as the list the
/// caller received), never a missing one.
fn stream_checked(yielded: Vec<Result<Value, Option<String>>>) -> Checked {
    let mut values = yielded.into_iter().collect::<Result<Vec<_>, _>>()?;
    match values.len() {
        0 => Err(None),
        1 => Ok(values.remove(0)),
        _ => Ok(Value::Array(values)),
    }
}

/// What a checked document call returned: its answer as a value, or the error its library reported
/// (`None` where the adapter keeps none). A bare `Option<bool>` decided the verdict but lost the
/// answer and the error, so a rejected cell could not say how it differed or why it failed.
type Checked = Result<Value, Option<String>>;

/// The verdict for a checked call: a matching answer passes, another answer is "answer differs"
/// with where it first departs, no answer is "call failed" with the library's error.
fn verdict(want: &Value, answer: Checked) -> Result<(), Rejection> {
    match answer {
        Ok(actual) => match seen_difference(want, &actual, &mut String::new()) {
            None => Ok(()),
            seen => Err(Rejection {
                verdict: DIFFERS,
                seen,
            }),
        },
        Err(error) => Err(Rejection {
            verdict: FAILED,
            seen: error.map(|e| brief(&e)),
        }),
    }
}

/// An error message as one hover line: every line joined (a pest-style error puts only the
/// location on its first line and the message several lines down), whitespace collapsed, capped.
fn brief(message: &str) -> String {
    let line = message.split_whitespace().collect::<Vec<_>>().join(" ");
    if line.chars().count() > 120 {
        line.chars().take(119).collect::<String>() + "…"
    } else {
        line
    }
}

fn record<T>(
    out: &mut Out<'_>,
    job: &str,
    name: &str,
    bytes: usize,
    want: &Value,
    answer: Checked,
    run: impl Fn() -> T,
) {
    out(job, name, rate(bytes, verdict(want, answer), run), None);
}

/// MB/s (MB = 1024 × 1024 bytes) of `run`, timed only once `seen` cleared the call; a rejection
/// passes through untimed with its cause.
fn rate<T>(
    bytes: usize,
    seen: Result<(), Rejection>,
    run: impl FnMut() -> T,
) -> Result<f64, Rejection> {
    seen.map(|()| bytes as f64 * 1e9 / (1024.0 * 1024.0 * elapsed(run)))
}

fn value(result: &str) -> Option<Value> {
    let mut result: Value = serde_json::from_str(result).ok()?;
    result.get_mut("value").map(Value::take)
}

/// The error a reader's library reports for `bytes`, read once, untimed, and only for a call whose
/// check found no answer, so a "call failed" cell says why. The timed adapters (`trees.rs`) return
/// `Option` on purpose: each times exactly its crate's call in every mode, and turning them into
/// `Result` would change measured code for a check-only gain. None where the reader parsed but its
/// tree could not be converted for the check, or where the reader has no error to report.
fn error_of(name: &str, bytes: &[u8]) -> Option<String> {
    use struson::reader::simple::{SimpleJsonReader, ValueReader as _};
    let text = std::str::from_utf8(bytes).map_err(|e| e.to_string());
    let message = match name {
        "partial-json-repair" => OPTIONS.parse(bytes).err().map(|e| e.to_string()),
        "ours-str" => text
            .ok()
            .and_then(|t| OPTIONS.parse(t).err().map(|e| e.to_string())),
        "serde_json" => serde_json::from_slice::<Value>(bytes)
            .err()
            .map(|e| e.to_string()),
        "jiter" => jiter::JsonValue::parse(bytes, false)
            .err()
            .map(|e| e.to_string()),
        "json5" => serde_json5::from_slice::<Value>(bytes)
            .err()
            .map(|e| e.to_string()),
        "struson" => SimpleJsonReader::new(bytes)
            .read_deserialize::<Value>()
            .err()
            .map(|e| e.to_string()),
        "tinyjson" => match text {
            Err(e) => Some(e),
            Ok(t) => t
                .parse::<tinyjson::JsonValue>()
                .err()
                .map(|e| e.to_string()),
        },
        "simd-json" => simd_json::to_borrowed_value(&mut bytes.to_vec())
            .err()
            .map(|e| e.to_string()),
        "sonic-rs" => sonic_rs::from_slice::<sonic_rs::Value>(bytes)
            .err()
            .map(|e| e.to_string()),
        "ours-converted" => super::CONVERTING_STRICT
            .parse(bytes)
            .err()
            .map(|e| e.to_string()),
        // `port-yy` returns `Option` (no error to read), so its failed cells stay a bare "call failed".
        _ => None,
    }?;
    Some(message)
}

type Reader = (&'static str, fn(&[u8]) -> usize);
const COPIES: &[Reader] = &[
    // Strict: how it reads damage is what `partial-json-repair` times.
    ("ours-converted", super::ours_converted_strict),
    ("port-yy", super::port_yy),
];

fn single(out: &mut Out<'_>, job: &str, text: &str, want: &Value) {
    let bytes = text.as_bytes();
    // Each adapter must preserve the entire document. A traversal count
    // survives record swaps, changed keys and adjacent rounded integers.
    let mut checked = |name: &str, actual: Option<Value>, run: fn(&[u8]) -> usize| {
        let answer = actual.ok_or_else(|| error_of(name, bytes));
        record(out, job, name, bytes.len(), want, answer, || {
            run(black_box(bytes))
        });
    };
    checked(
        "partial-json-repair",
        OPTIONS.parse(bytes).ok().and_then(|v| document(&v.value)),
        super::ours,
    );
    checked(
        "ours-str",
        OPTIONS.parse(text).ok().and_then(|v| document(&v.value)),
        super::ours_str,
    );
    checked("serde_json", trees::serde(bytes), super::serde);
    checked(
        "jiter",
        trees::jiter(bytes).as_ref().map(super::jobs::jiter_tree),
        super::jiter,
    );
    checked("json5", serde_json5::from_slice(bytes).ok(), super::json5);
    checked("struson", trees::struson(bytes), super::struson);
    let tiny = std::str::from_utf8(bytes)
        .ok()
        .and_then(|s| s.parse::<tinyjson::JsonValue>().ok())
        .and_then(|v| v.stringify().ok())
        .and_then(|s| serde_json::from_str(&s).ok());
    checked("tinyjson", tiny, super::tinyjson);
    checked(
        "simd-json",
        trees::with_simd(bytes, |v| json!(v)),
        super::simd_borrowed,
    );
    checked(
        "sonic-rs",
        trees::sonic(bytes).map(|v| json!(v)),
        super::sonic,
    );
    borrowed::measure(out, job, bytes, want);
    let source = want.to_string();
    for &(name, run) in COPIES {
        let (actual, _) = super::jobs::answers::replay(name, job, text, &source, None)
            .expect("register the reader's untimed answer before timing it");
        // The replay keeps no error (`{"ok":false}`); `error_of` reads the copy's own.
        let answer = value(&actual).ok_or_else(|| error_of(name, bytes));
        record(out, job, name, bytes.len(), want, answer, || {
            run(black_box(bytes))
        });
    }
    record(
        out,
        job,
        "serde_json str",
        bytes.len(),
        want,
        serde_json::from_str::<Value>(text).map_err(|e| Some(e.to_string())),
        || super::serde_str(black_box(bytes)),
    );
    record(
        out,
        job,
        "sonic-rs str",
        bytes.len(),
        want,
        sonic_rs::from_str::<sonic_rs::Value>(text)
            .map(|v| json!(v))
            .map_err(|e| Some(e.to_string())),
        || super::sonic_str(black_box(bytes)),
    );
}

fn many(out: &mut Out<'_>, text: &str, want: &Value) {
    let bytes = text.as_bytes();
    use partial_json_repair::{AzaJsonDocument, AzaJsonOutcome, AzaJsonParseFailure};
    // Every record as a value, so `verdict` names the first record that departs; a failed record
    // is the call's failure, with that record's error.
    let answer =
        |items: &[AzaJsonOutcome<'_, AzaJsonDocument<'_>, AzaJsonParseFailure<'_>>]| -> Checked {
            items
                .iter()
                .enumerate()
                .map(|(i, item)| match item {
                    Ok(v) => document(&v.value).ok_or(None),
                    Err(e) => Err(Some(format!("record {i}: {e}"))),
                })
                .collect::<Result<Vec<_>, _>>()
                .map(Value::Array)
        };
    let failed = |e: &dyn std::fmt::Display| Some(e.to_string());
    // Retain every record as parseMany does. Counting successes would drop
    // ownership costs and cannot detect swapped or missing values.
    let binary = || OPTIONS.parse_many(black_box(bytes)).collect::<Vec<_>>();
    let decoded = || OPTIONS.parse_many(black_box(text)).collect::<Vec<_>>();
    record(
        out,
        "jsonl",
        "parse_many bytes",
        bytes.len(),
        want,
        answer(&binary()),
        binary,
    );
    record(
        out,
        "jsonl",
        "parse_many str",
        bytes.len(),
        want,
        answer(&decoded()),
        decoded,
    );
    let serde = || {
        serde_json::Deserializer::from_slice(black_box(bytes))
            .into_iter::<Value>()
            .collect::<Result<Vec<_>, _>>()
    };
    record(
        out,
        "jsonl",
        "serde_json stream",
        bytes.len(),
        want,
        serde().map(|v| json!(v)).map_err(|e| failed(&e)),
        serde,
    );
    let serde_text = || {
        serde_json::Deserializer::from_str(black_box(text))
            .into_iter::<Value>()
            .collect::<Result<Vec<_>, _>>()
    };
    record(
        out,
        "jsonl",
        "serde_json stream str",
        bytes.len(),
        want,
        serde_text().map(|v| json!(v)).map_err(|e| failed(&e)),
        serde_text,
    );
    let sonic = || {
        sonic_rs::Deserializer::from_slice(black_box(bytes))
            .into_stream::<sonic_rs::Value>()
            .collect::<Result<Vec<_>, _>>()
    };
    record(
        out,
        "jsonl",
        "sonic-rs stream",
        bytes.len(),
        want,
        sonic().map(|v| json!(v)).map_err(|e| failed(&e)),
        sonic,
    );
    // These parsers need caller-side line splitting. Charge it, including
    // simd-json's mutable input copy, and retain every returned tree.
    let lines = || {
        black_box(bytes)
            .split(|&b| b == b'\n')
            .filter(|line| !line.is_empty())
    };
    let jiter = || {
        lines()
            .map(|line| jiter::JsonValue::parse(line, false))
            .collect::<Result<Vec<_>, _>>()
    };
    let jiter_answer = jiter()
        .map(|v| Value::Array(v.iter().map(super::jobs::jiter_tree).collect()))
        .map_err(|e| failed(&e));
    record(
        out,
        "jsonl",
        "jiter lines",
        bytes.len(),
        want,
        jiter_answer,
        jiter,
    );
    let simd = || {
        lines()
            .map(|line| simd_json::to_owned_value(&mut line.to_vec()))
            .collect::<Result<Vec<_>, _>>()
    };
    record(
        out,
        "jsonl",
        "simd-json lines",
        bytes.len(),
        want,
        simd().map(|v| json!(v)).map_err(|e| failed(&e)),
        simd,
    );
    let struson = || {
        use struson::reader::{JsonReader as _, JsonStreamReader, ReaderSettings};
        let mut reader = JsonStreamReader::new_custom(
            black_box(bytes),
            ReaderSettings {
                allow_multi_top_level_values: true,
                ..Default::default()
            },
        );
        // The error is kept (only its failure path pays for the text) so a failed check says why.
        let mut roots = Vec::new();
        while reader.peek().is_ok() {
            roots.push(
                reader
                    .deserialize_next::<Value>()
                    .map_err(|e| e.to_string())?,
            );
        }
        Ok::<_, String>(roots)
    };
    record(
        out,
        "jsonl",
        "struson roots",
        bytes.len(),
        want,
        struson().map(|v| json!(v)).map_err(Some),
        struson,
    );
}

fn streams(out: &mut Out<'_>, session: Session) {
    let text = session.text;
    assert!(text.is_ascii(), "byte and UTF-16 chunk schedules diverge");
    let want: Value = serde_json::from_str(&text).unwrap();
    for plan in session.plans {
        let job = plan.job.as_str();
        let reads = Some(plan.frames.len());
        for (name, decoded) in [("viewed bytes", false), ("viewed str", true)] {
            let final_only = || {
                let mut stream = AzaJsonStreamParser::new(OPTIONS.clone());
                let mut items = Vec::new();
                for chunk in black_box(text.as_bytes()).chunks(plan.chunk) {
                    if decoded {
                        items.extend(stream.feed(super::as_str(chunk)));
                    } else {
                        items.extend(stream.feed(chunk));
                    }
                }
                items.extend(stream.end());
                items
            };
            let answer_of = |items: &[partial_json_repair::AzaJsonStreamItem<'_>]| {
                stream_checked(items.iter().map(item_value).collect())
            };
            record(
                out,
                job,
                if decoded { "final str" } else { "final bytes" },
                text.len(),
                &want,
                answer_of(final_only().as_slice()),
                final_only,
            );
            let read = |verify: bool| {
                let mut stream = AzaJsonStreamParser::new(OPTIONS.clone()).viewed();
                let mut results = Vec::new();
                let mut frames = plan.frames.iter().peekable();
                let mut miss = None;
                for (i, chunk) in black_box(text.as_bytes()).chunks(plan.chunk).enumerate() {
                    if decoded {
                        results.extend(stream.feed(super::as_str(chunk)));
                    } else {
                        results.extend(stream.feed(chunk));
                    }
                    if let Some(frame) = frames.next_if(|frame| frame.at == i) {
                        let view = black_box(stream.view());
                        if verify
                            && miss.is_none()
                            && !view
                                .ok()
                                .flatten()
                                .is_some_and(|v| frame.matches(&canonical_of(&v.value), &want))
                        {
                            miss = Some(departed(i));
                        }
                    }
                }
                results.extend(stream.end());
                (results, first_miss(miss, frames))
            };
            let (results, miss) = read(true);
            out(
                job,
                name,
                rate(
                    text.len(),
                    prefixed(verdict(&want, answer_of(results.as_slice())), miss),
                    || read(false),
                ),
                reads,
            );
        }
    }
}

/// Times every reader on every requested document and session, handing each result to `out`.
pub(super) fn capture(out: &mut Out<'_>) {
    let request: Request = serde_json::from_reader(std::io::stdin().lock()).unwrap();
    // The records own which documents each reader is owed; a cell they do not owe is dropped here,
    // at the one emit point, rather than at each timing site (none of this runner's records narrow
    // today, so nothing is timed for nothing). A reader with no record still emits, so the audit
    // reports it as unregistered instead of it vanishing.
    let owed = request.owed;
    let out = &mut |job: &str, name: &str, rate: Result<f64, Rejection>, frames: Option<usize>| {
        let owes = owed.as_ref().and_then(|owed| owed.get(name));
        if owes.is_none_or(|jobs| jobs.iter().any(|owed| owed == job)) {
            out(job, name, rate, frames);
        }
    };
    for (job, text) in request.cases {
        let want = &request.wants[&job];
        if job == "jsonl" {
            many(out, &text, want)
        } else {
            single(out, &job, &text, want)
        }
    }
    for session in request.sessions {
        streams(out, session)
    }
}

/// `throughput` mode: one JSON row per result, rateless rows included.
pub(super) fn run() {
    capture(&mut |job, name, rate, frames| {
        println!(
            "{}",
            json!({"job":job, "name":name, "rate":rate.as_ref().ok(), "why":rate.as_ref().err().map(|r| r.verdict), "seen":rate.as_ref().err().and_then(|r| r.seen.clone()), "frames":frames})
        )
    });
}

/// `baseline` mode: the same results as `{runtime, rates: {reader: {document: MB/s}}}`. Every
/// reader keeps an entry even without a rate, so the route proof can name it as missing.
pub(super) fn baseline(runtime: &str) {
    let mut rates: BTreeMap<String, BTreeMap<String, Value>> = BTreeMap::new();
    capture(&mut |job, name, rate, frames| {
        let cells = rates.entry(name.to_owned()).or_default();
        // A rateless cell names its cause (`Out`). Only an absent key means no attempt.
        let observed = match (rate, frames) {
            (
                Err(Rejection {
                    verdict,
                    seen: None,
                }),
                _,
            ) => json!(verdict),
            (
                Err(Rejection {
                    verdict,
                    seen: Some(seen),
                }),
                _,
            ) => json!({ "verdict": verdict, "seen": seen }),
            (Ok(rate), Some(frames)) => json!({ "rate": rate, "frames": frames }),
            (Ok(rate), None) => json!(rate),
        };
        assert!(
            cells.insert(job.to_owned(), observed).is_none(),
            "duplicate {name} on {job}"
        );
    });
    println!("{}", json!({"runtime": runtime, "rates": rates}));
}

#[cfg(test)]
mod tests {
    use super::*;

    // The page paints a cell by this cause: a strict reader refusing dialect input must read
    // "call failed", never "unusable", neither rejection may spend a timing run, and each keeps
    // what the check saw: the library's error as one line (a pest-style error puts only its
    // location on the first line), or where the answer departs from the source.
    #[test]
    fn a_rateless_cell_carries_its_cause_and_what_it_saw_without_timing() {
        let mut seen = Vec::new();
        let mut out = |_: &str, name: &str, rate: Result<f64, Rejection>, _: Option<usize>| {
            seen.push((name.to_owned(), rate.err()));
        };
        let never_timed = || -> usize { panic!("a rejected call must not be timed") };
        let want = json!({"a": 1});
        let error = Err(Some(" --> 1:8\n  |\n  = expected value".to_owned()));
        record(&mut out, "job", "refused", 1, &want, error, never_timed);
        record(
            &mut out,
            "job",
            "differs",
            1,
            &want,
            Ok(json!({"a": 2})),
            never_timed,
        );
        let rejected = |verdict, seen: &str| {
            Some(Rejection {
                verdict,
                seen: Some(seen.to_owned()),
            })
        };
        assert_eq!(
            seen,
            [
                (
                    "refused".to_owned(),
                    rejected(FAILED, "--> 1:8 | = expected value")
                ),
                (
                    "differs".to_owned(),
                    rejected(DIFFERS, "$.a: source 1, got 2")
                )
            ]
        );
    }
}
