//! One `profile:` subject per caller job that the plain parse and stream
//! subjects do not reach. Why a module of its own: a speed change is judged on EVERY job
//! (`rust/bench/AGENTS.md`), and a job without a subject is a route a change can slow unseen.
//! Each subject takes one bench case's bytes and does what that job's caller does with them,
//! including any per-call work the caller pays (a UTF-16 host transcodes; a JSONL reader splits).
//! Inputs derived from a case (JSONL batches, nested JSON, UTF-16 units) are built once per case and
//! cached, so the loop measures the job, not the derivation.

use std::borrow::Cow;
use std::cell::RefCell;
use std::collections::HashMap;
use std::hint::black_box;

use partial_json_repair::{
    AzaJsonParser, AzaJsonPartialState, AzaJsonPathSegment as Segment, AzaJsonStreamParser,
};
use serde::Deserialize;

use crate::{OPTIONS, WRITE_OPTIONS, chunk_len};

pub(crate) mod answers;
pub(crate) mod direct;
pub(crate) mod editing;
pub(crate) mod recovery;

// Keep the same caller checks under the measured features without linking rivals into the product.
#[cfg(test)]
#[path = "../../crates/partial-json-repair/tests/contract/recovery_deliveries.rs"]
mod recovery_deliveries;

/// A derived input: the source pointer and length, and the derivation kind.
type DerivedKey = (usize, usize, &'static str);

thread_local! {
    static DERIVED: RefCell<HashMap<DerivedKey, Vec<u8>>> = RefCell::new(HashMap::new());
}

/// `make(input)` built once per (input, kind) and lent to `job`.
fn derived<R>(
    input: &[u8],
    kind: &'static str,
    make: fn(&[u8]) -> Vec<u8>,
    job: impl FnOnce(&[u8]) -> R,
) -> R {
    DERIVED.with(|cache| {
        let mut cache = cache.borrow_mut();
        let bytes = cache
            .entry((input.as_ptr() as usize, input.len(), kind))
            .or_insert_with(|| make(input));
        if kind == "jsonl" {
            BATCH_READ.store(bytes.len(), std::sync::atomic::Ordering::Relaxed);
        }
        job(bytes)
    })
}

/// Feeds `input` in the bench's chunk plan (`PJR_BENCH_CHUNK`), calling `each` per chunk.
pub(crate) fn chunks(input: &[u8], mut each: impl FnMut(&[u8])) {
    let (mut at, mut index) = (0, 0);
    while at < input.len() {
        let end = (at + chunk_len(index)).min(input.len());
        each(&input[at..end]);
        (at, index) = (end, index + 1);
    }
}

/// S0 as most Rust callers receive it: model SDKs hand each delta over as decoded text (`&str`),
/// so the stream skips byte validation; `ours-stream` feeds raw bytes. Chunk ends move to the
/// next character boundary so each chunk is a valid `&str`.
pub fn text_stream(input: &[u8]) -> usize {
    let text = std::str::from_utf8(input).expect("bench inputs are UTF-8");
    let mut stream = AzaJsonStreamParser::new(OPTIONS.clone());
    let mut values = 0;
    let (mut at, mut index) = (0, 0);
    while at < text.len() {
        let mut end = (at + chunk_len(index)).min(text.len());
        while !text.is_char_boundary(end) {
            end += 1;
        }
        values += stream.feed(&text[at..end]).filter(Result::is_ok).count();
        (at, index) = (end, index + 1);
    }
    values + stream.end().filter(Result::is_ok).count()
}

/// S1: the streamed reply shown while it arrives: a view of the value so far after every feed.
pub fn view_stream(input: &[u8]) -> usize {
    let mut stream = AzaJsonStreamParser::new(OPTIONS.clone()).viewed();
    let mut seen = 0;
    chunks(input, |chunk| {
        seen += stream.feed(chunk).count();
        seen += usize::from(matches!(stream.view(), Ok(Some(_))));
    });
    seen + stream.end().count()
}

/// S1 as a chat window reads it: after every feed, the text of the string being written. A view that
/// reads the whole string again for each token costs nothing in `view_stream`, which never looks.
pub fn read_view_stream(input: &[u8]) -> usize {
    let mut stream = AzaJsonStreamParser::new(OPTIONS.clone()).viewed();
    let mut seen = 0;
    chunks(input, |chunk| {
        seen += stream.feed(chunk).count();
        if let Ok(Some(view)) = stream.view() {
            black_box(view.value.last_leaf().and_then(|leaf| leaf.text()));
            seen += 1;
        }
    });
    seen + stream.end().count()
}

/// S1 as a screen redraws it: after every feed, what changed and where.
pub fn change_view_stream(input: &[u8]) -> usize {
    let mut stream = AzaJsonStreamParser::new(OPTIONS.clone()).viewed();
    let mut seen = 0;
    chunks(input, |chunk| {
        seen += stream.feed(chunk).count();
        for change in stream.changes() {
            change.path().for_each(|step| {
                black_box(step);
            });
            black_box(change.kind);
        }
        seen += usize::from(matches!(stream.view(), Ok(Some(_))));
    });
    seen + stream.end().count()
}

/// Independent check for the direct lookup. Follow visible children so
/// a wrong subtree boundary cannot certify its own answer.
fn newest_text(mut value: partial_json_repair::AzaJson<'_>) -> Option<Cow<'_, str>> {
    use partial_json_repair::AzaJson;
    loop {
        value = match value {
            AzaJson::Array(items) => items.iter().next_back()?,
            AzaJson::Object(object) => object.members().next_back()?.1,
            leaf => return leaf.text(),
        };
    }
}

/// S1 through the lending route: the open root borrowed from the parser after every feed, which a
/// caller rendering synchronously reads without a snapshot copy.
pub fn open_view_stream(input: &[u8]) -> usize {
    let mut stream = AzaJsonStreamParser::new(OPTIONS.clone()).viewed();
    let mut seen = 0;
    chunks(input, |chunk| {
        seen += stream.feed(chunk).count();
        seen += usize::from(black_box(stream.open_view()).is_some());
    });
    seen + stream.end().count()
}

/// The selector every selected job reads: each `content` member at any depth (the transcript's
/// long text body; absent from the ladder, where the walk still runs over every member).
fn content() -> Vec<Vec<Segment<'static>>> {
    vec![vec![Segment::AnyDepth, Segment::Key("content".into())]]
}

/// S2: the same reply as append-only fragments of the selected text.
pub fn fragment_stream(input: &[u8]) -> usize {
    let parser = OPTIONS
        .clone()
        .select(content())
        .expect("selector")
        .fragments()
        .expect("fragments");
    let mut stream = parser.stream_parser();
    let mut seen = 0;
    chunks(input, |chunk| seen += stream.feed(chunk).count());
    // Plus one: 0 is a refusal (`insn.ts`), and a selection finding nothing (the ladder has no
    // `content` key) is a correct answer.
    1 + seen + stream.end().count()
}

/// S4: a stream that builds only the selected matches.
pub fn selected_stream(input: &[u8]) -> usize {
    let parser = OPTIONS.clone().select(content()).expect("selector");
    let mut stream = parser.stream_parser();
    let mut seen = 0;
    chunks(input, |chunk| seen += stream.feed(chunk).count());
    // Plus one: 0 is a refusal (`insn.ts`), and a selection finding nothing (the ladder has no
    // `content` key) is a correct answer.
    1 + seen + stream.end().count()
}

/// The `jsonl` batch size the last call read, set by `derived`: the profile line reports the bytes
/// a subject read, so per-byte figures stay per byte read. Recorded where the batch is built, never
/// listed by subject name: a name list silently missed every new batch rival (their figures read
/// 16x high). Only `jsonl` scales: the other derived inputs are judged per case byte by design.
static BATCH_READ: std::sync::atomic::AtomicUsize = std::sync::atomic::AtomicUsize::new(0);

/// Copies per batch: sixteen for a small case, fewer as it grows, so a batch holds about 8 MiB
/// and never less than one copy. Why: batching only turns one small record into many; a case past
/// that size is already a store, and sixteen copies of an 80 MB transcript held 1.3 GB per process,
/// which the runner's memory budget (`insn.ts` `memoryOf`, same formula) must price.
pub fn copies(len: usize) -> usize {
    ((8 << 20) / (len + 1)).clamp(1, 16)
}

/// The bytes one call read from a case of `len` bytes: the `jsonl` batch when the subject read one.
pub fn bytes_read(len: usize) -> usize {
    match BATCH_READ.load(std::sync::atomic::Ordering::Relaxed) {
        0 => len,
        batch => batch,
    }
}

/// `copies` copies of the case as JSONL: a record batch.
fn jsonl(input: &[u8]) -> Vec<u8> {
    let copies = copies(input.len());
    let mut out = Vec::with_capacity((input.len() + 1) * copies);
    for _ in 0..copies {
        out.extend_from_slice(input);
        out.push(b'\n');
    }
    out
}

/// S3: records pulled from a `Read` (a file or decompressor), as `parse_stream(read_chunks(..))`.
pub fn reader_records(input: &[u8]) -> usize {
    derived(input, "jsonl", jsonl, |batch| {
        OPTIONS
            .parse_stream(partial_json_repair::read_chunks(std::io::Cursor::new(
                batch,
            )))
            .filter(Result::is_ok)
            .count()
    })
}

/// Whole-input JSONL through `parse_many`: the record job without a reader.
pub fn many_records(input: &[u8]) -> usize {
    derived(input, "jsonl", jsonl, |batch| {
        OPTIONS.parse_many(batch).filter(Result::is_ok).count()
    })
}

/// A transcript record as a caller types it (`transcript_line` in `main.rs`): the job-2 caller
/// reads fields by name, so the reply is filled into this, never into a generic tree.
#[derive(Deserialize, serde::Serialize)]
struct Transcript {
    r#type: String,
    uuid: String,
    message: Message,
}

#[derive(Deserialize, serde::Serialize)]
struct Message {
    role: String,
    content: Vec<Block>,
}

#[derive(Deserialize, serde::Serialize)]
struct Block {
    r#type: String,
    is_error: bool,
    content: String,
}

/// The answer every typed-reply subject returns: content blocks plus one (0 is a refusal).
fn blocks(reply: &Transcript) -> usize {
    1 + reply.message.content.len()
}

/// R1: a finished reply (inside prose or a fence, or bare) filled into the caller's type.
pub fn typed_reply(input: &[u8]) -> usize {
    // Bytes that are not text are a refusal for a reader of `&str` (the `lossy` case).
    let Ok(text) = std::str::from_utf8(input) else {
        return 0;
    };
    partial_json_repair::parse_typed::<Transcript>(text)
        .map_or(0, |reply| blocks(&reply.value.value))
}

/// R1 rivals on clean input: the reply straight into the type.
pub fn typed_reply_serde(input: &[u8]) -> usize {
    serde_json::from_slice::<Transcript>(input).map_or(0, |reply| blocks(&reply))
}

pub fn typed_reply_sonic(input: &[u8]) -> usize {
    sonic_rs::from_slice::<Transcript>(input).map_or(0, |reply| blocks(&reply))
}

/// R1 rivals on damaged input: what a caller without typed recovery does, repair the text, then
/// fill the type from it with serde_json.
pub fn typed_reply_jsonrepair(input: &[u8]) -> usize {
    // Bytes that are not text are a refusal for a reader of `&str` (the `lossy` case).
    let Ok(text) = std::str::from_utf8(input) else {
        return 0;
    };
    jsonrepair_rs::jsonrepair(text)
        .ok()
        .and_then(|fixed| serde_json::from_str::<Transcript>(&fixed).ok())
        .map_or(0, |reply| blocks(&reply))
}

pub fn typed_reply_llm_json(input: &[u8]) -> usize {
    // Bytes that are not text are a refusal for a reader of `&str` (the `lossy` case).
    let Ok(text) = std::str::from_utf8(input) else {
        return 0;
    };
    llm_json::repair_json(text, &llm_json::RepairOptions::default())
        .ok()
        .and_then(|fixed| serde_json::from_str::<Transcript>(&fixed).ok())
        .map_or(0, |reply| blocks(&reply))
}

/// R5 rivals on damaged ladders: repair the text, then fill the records with serde_json.
pub fn typed_fill_jsonrepair(input: &[u8]) -> usize {
    // Bytes that are not text are a refusal for a reader of `&str` (the `lossy` case).
    let Ok(text) = std::str::from_utf8(input) else {
        return 0;
    };
    jsonrepair_rs::jsonrepair(text)
        .ok()
        .and_then(|fixed| serde_json::from_str::<Vec<Record>>(&fixed).ok())
        .map_or(0, |v| v.len())
}

pub fn typed_fill_llm_json(input: &[u8]) -> usize {
    // Bytes that are not text are a refusal for a reader of `&str` (the `lossy` case).
    let Ok(text) = std::str::from_utf8(input) else {
        return 0;
    };
    llm_json::repair_json(text, &llm_json::RepairOptions::default())
        .ok()
        .and_then(|fixed| serde_json::from_str::<Vec<Record>>(&fixed).ok())
        .map_or(0, |v| v.len())
}

/// The case as an escaped string inside a record: JSON carried in a JSON string field.
fn nested(input: &[u8]) -> Vec<u8> {
    let text = std::str::from_utf8(input).expect("cases are text");
    serde_json::to_vec(&serde_json::json!({"type": "tool_use", "raw": text})).expect("encode")
}

/// R3: a vendor record whose field holds JSON as text: read the field, then parse what it holds.
pub fn nested_json(input: &[u8]) -> usize {
    derived(input, "nested", nested, |record| {
        let outer = OPTIONS.parse(record).expect("outer record");
        let root = outer.value.root();
        let Some(partial_json_repair::AzaJson::String(raw)) = root.pointer("/raw") else {
            return 0;
        };
        let Some(raw) = raw.text().map(std::borrow::Cow::into_owned) else {
            return 0;
        };
        usize::from(OPTIONS.parse(raw.as_str()).is_ok())
    })
}

#[derive(Deserialize, serde::Serialize)]
struct Record {
    id: u64,
    name: String,
    score: f64,
    active: bool,
    tags: Vec<String>,
    meta: Meta,
}

#[derive(Deserialize, serde::Serialize)]
struct Meta {
    v: Option<u8>,
    n: u64,
}

/// R5 on damaged records: `from_slice` is strict by contract, so a caller with damaged input
/// fills its type through the recovering call.
pub fn typed_fill_recover(input: &[u8]) -> usize {
    // Bytes that are not text are a refusal for a reader of `&str` (the `lossy` case).
    let Ok(text) = std::str::from_utf8(input) else {
        return 0;
    };
    partial_json_repair::parse_typed::<Vec<Record>>(text).map_or(0, |v| v.value.value.len())
}

/// R5: typed fill of the ladder's records with no tree (ours).
pub fn typed_fill(input: &[u8]) -> usize {
    partial_json_repair::from_slice::<Vec<Record>>(input).map_or(0, |v| v.len())
}

/// R5 rival: the same typed fill through serde_json.
pub fn typed_fill_serde(input: &[u8]) -> usize {
    serde_json::from_slice::<Vec<Record>>(input).map_or(0, |v| v.len())
}

/// T1 rival: the same job as `typed_from_tree`, a tree parsed and kept, then the typed value read
/// out of it. A typed fill straight from bytes builds no tree, so it answers a cheaper question and
/// is no reference for T1.
pub fn typed_tree_serde(input: &[u8]) -> usize {
    let Ok(tree) = serde_json::from_slice::<serde_json::Value>(input) else {
        return 0;
    };
    Vec::<Record>::deserialize(&tree).map_or(0, |v| v.len())
}

/// T1 rival through sonic-rs: its tree parsed and kept, then the typed value read out of it.
pub fn typed_tree_sonic(input: &[u8]) -> usize {
    let Ok(tree) = sonic_rs::from_slice::<sonic_rs::Value>(input) else {
        return 0;
    };
    sonic_rs::from_value::<Vec<Record>>(&tree).map_or(0, |v| v.len())
}

/// R5 rival: the same typed fill through sonic-rs.
pub fn typed_fill_sonic(input: &[u8]) -> usize {
    sonic_rs::from_slice::<Vec<Record>>(input).map_or(0, |v| v.len())
}

/// T1: a typed value read out of a parsed tree (a stored document's member).
pub fn typed_from_tree(input: &[u8]) -> usize {
    let Ok(parsed) = OPTIONS.parse(input) else {
        return 0;
    };
    Vec::<Record>::deserialize(parsed.value.root()).map_or(0, |v| v.len())
}

/// R7: numbers kept exactly with their source spelling.
pub fn exact_numbers(input: &[u8]) -> usize {
    let parser = AzaJsonParser {
        exact_numbers: true,
        ..OPTIONS.clone()
    };
    usize::from(parser.parse(input).is_ok())
}

/// R8: the first JSON value inside text found, then only it parsed.
pub fn first_span(input: &[u8]) -> usize {
    let Ok(found) = OPTIONS.find_json_span(input) else {
        return 0;
    };
    let span = found.value;
    let (from, to) = (span.start.offset, span.end.offset);
    usize::from(OPTIONS.parse(&input[from..to]).is_ok())
}

fn utf16(input: &[u8]) -> Vec<u8> {
    std::str::from_utf8(input)
        .expect("cases are text")
        .encode_utf16()
        .flat_map(u16::to_ne_bytes)
        .collect()
}

/// Whole parse of text a UTF-16 host holds (a JavaScript string): the transcode is the caller's cost.
pub fn utf16_parse(input: &[u8]) -> usize {
    derived(input, "utf16", utf16, |bytes| {
        let units: Vec<u16> = bytes
            .as_chunks::<2>()
            .0
            .iter()
            .map(|p| u16::from_ne_bytes(*p))
            .collect();
        let units = black_box(units);
        let input = partial_json_repair::AzaJsonUtf16::new(&units);
        usize::from(OPTIONS.parse(&input).is_ok())
    })
}

/// U8: merge an incoming object into a stored one (the case merged with itself).
pub fn merge(input: &[u8]) -> usize {
    partial_json_repair::merge_objects(input, input).map_or(0, |out| out.len())
}

/// W1-W4: the parsed tree written back as JSON text into a reused buffer.
pub fn write_back(input: &[u8]) -> usize {
    thread_local! {
        static OUT: RefCell<String> = const { RefCell::new(String::new()) };
    }
    let Ok(parsed) = OPTIONS.parse(input) else {
        return 0;
    };
    OUT.with(|out| {
        let mut out = out.borrow_mut();
        out.clear();
        partial_json_repair::to_string_into(&parsed.value.root(), &mut out)
            .map_or(0, |()| out.len())
    })
}

// Selection and exploration jobs: each kind of filter in two consumer variants (a frequent match
// that builds many nodes, a rare one that walks nearly everything and builds little), because one
// selector cannot show what another kind costs. Parsers are built once per thread: callers compile
// a selector once and reuse it.

fn key(name: &'static str) -> Segment<'static> {
    Segment::Key(name.into())
}

fn selected(paths: Vec<Vec<Segment<'static>>>) -> partial_json_repair::AzaJsonSelectedParser {
    OPTIONS.clone().select(paths).expect("selector")
}

macro_rules! select_job {
    ($(#[$doc:meta])* $name:ident, $parser:expr) => {
        mod $name {
            use super::*;
            pub(super) fn parser() -> partial_json_repair::AzaJsonSelectedParser {
                $parser
            }
        }
        $(#[$doc])*
        pub fn $name(input: &[u8]) -> usize {
            thread_local! {
                static PARSER: partial_json_repair::AzaJsonSelectedParser = $name::parser();
            }
            PARSER.with(|parser| select_count(parser, input))
        }
    };
}

/// Runs one selection the way its callers read it.
/// Matches found plus one: the rivals' answer (match count plus one, 0 for a refusal),
/// so `insn.ts` can require equal counts before a rival is a reference.
/// `query` hands back the copy's tree and matched nodes on clean input it serves (each
/// node kept from the optimiser), else the recovering `parse_many`, one item per match.
/// `for_each_match` hands each match to the closure inside the walk, as a hand loop
/// over the rival's tree does; the recovering read comes back only when the copy
/// declines, and then no match went to the closure.
fn select_count(parser: &partial_json_repair::AzaJsonSelectedParser, input: &[u8]) -> usize {
    let text = text_mode();
    let mut found = 1;
    let recovered = parser.for_each_match(input, |value| {
        if text {
            // The `-text` twin: the match written out as compact JSON, the end form
            // every rival on the twin delivers (none builds a path).
            let mut out = String::new();
            let _ = partial_json_repair::to_string_into(&value, &mut out);
            std::hint::black_box(out);
        } else {
            std::hint::black_box(value);
        }
        found += 1;
    });
    match recovered {
        None => found,
        Some(items) => {
            let text = text_mode();
            let mut found = 1;
            for item in items.flatten() {
                if text {
                    let _ = std::hint::black_box(partial_json_repair::to_string(
                        &item.value.value.root(),
                    ));
                } else {
                    std::hint::black_box(item);
                }
                found += 1;
            }
            found
        }
    }
}

select_job!(
    /// Path read, every record's nested field (`[*].meta.n`): many matches, fixed depth.
    path_each,
    selected(vec![vec![Segment::Any, key("meta"), key("n")]])
);
/// `path_each`'s selection under the defaults with one field changed: option cliff C1 on selected
/// reads, where each condition on the options decides which reader takes the whole
/// call, so a row far above `ours-path-each` is a cliff, not the option's work.
fn path_each_with(
    change: impl FnOnce(&mut AzaJsonParser),
) -> partial_json_repair::AzaJsonSelectedParser {
    let mut options = OPTIONS.clone();
    change(&mut options);
    options
        .select(vec![vec![Segment::Any, key("meta"), key("n")]])
        .expect("selector")
}
select_job!(
    /// C1: `path_each` with `locations`.
    path_each_locations,
    path_each_with(|o| o.locations = true)
);
select_job!(
    /// C1: `path_each` with `duplicate_keys: Resolve`.
    path_each_resolve,
    path_each_with(|o| o.duplicate_keys = partial_json_repair::AzaJsonDuplicateKeys::Resolve)
);
select_job!(
    /// C1: `path_each` with `on_dangerous_key: Drop`.
    path_each_drop_dangerous,
    path_each_with(|o| o.on_dangerous_key = partial_json_repair::AzaJsonDangerousKeyPolicy::Drop)
);
select_job!(
    /// C1: `path_each` with diagnostics on.
    path_each_diagnostics,
    path_each_with(|o| o.diagnostics = partial_json_repair::AzaJsonDiagnosticsMode::On)
);
select_job!(
    /// Path read, one record by index (`[3].name`): a single match early in the document.
    path_index,
    selected(vec![vec![Segment::Index(3), key("name")]])
);
select_job!(
    /// Key search at any depth, frequent (`..name`: once per record).
    search_frequent,
    selected(vec![vec![Segment::AnyDepth, key("name")]])
);
select_job!(
    /// Key search at any depth, rare (`..content`: absent from records, one body in a transcript).
    search_rare,
    selected(vec![vec![Segment::AnyDepth, key("content")]])
);
select_job!(
    /// Key pattern, many keys (`[*]` members whose key starts with `n`: name and none else nested).
    key_prefix,
    selected(vec![vec![
        Segment::Any,
        Segment::KeyPattern(partial_json_repair::AzaJsonKeyPattern::Prefix("n".into()))
    ]])
);
select_job!(
    /// Key pattern on a wide object (`k1…` of thousands of keys).
    key_wide,
    selected(vec![vec![Segment::KeyPattern(
        partial_json_repair::AzaJsonKeyPattern::Prefix("k1".into())
    )]])
);
select_job!(
    /// Value test, frequent (names starting with `a`, about one record in 26).
    value_prefix,
    selected(vec![vec![
        Segment::Any,
        key("name"),
        Segment::ValueTest(partial_json_repair::AzaJsonValueTest::Prefix("a".into()))
    ]])
);
select_job!(
    /// Value test, rare (a name equal to one exact spelling).
    value_equals,
    selected(vec![vec![
        Segment::Any,
        key("name"),
        Segment::ValueTest(partial_json_repair::AzaJsonValueTest::Equals("zzzz".into()))
    ]])
);
select_job!(
    /// Occurrences mode: every match with its path, the search answer a grep-like caller wants.
    occurrences,
    selected(vec![vec![Segment::AnyDepth, key("name")]]).occurrences()
);

/// Skip filter, frequent: whole parse with every record's `tags` skipped unread.
pub fn skip_frequent(input: &[u8]) -> usize {
    thread_local! {
        static PARSER: AzaJsonParser = AzaJsonParser { skip: vec![vec![Segment::Any, key("tags")]].into(), ..OPTIONS.clone() };
    }
    PARSER.with(|parser| usize::from(parser.parse(input).is_ok()))
}

/// Skip filter, one large subtree: whole parse with the transcript's `message` skipped.
pub fn skip_subtree(input: &[u8]) -> usize {
    thread_local! {
        static PARSER: AzaJsonParser = AzaJsonParser { skip: vec![vec![key("message")]].into(), ..OPTIONS.clone() };
    }
    PARSER.with(|parser| usize::from(parser.parse(input).is_ok()))
}

/// Schema exploration of one document: the shape of every path.
/// Every path summarised (no `max_paths` screen bound), the question its rivals answer: under the
/// default 256 ours summarised a 4,097-path input as 256 and was measured doing less.
pub fn shape_document(input: &[u8]) -> usize {
    shape_paths(&OPTIONS.shape(input, Some(std::num::NonZeroUsize::MAX)))
}

/// A shape's answer as its rivals give it: the distinct paths with array positions folded, the root
/// included (the sonic-rs walk's path count; jq's `paths` folded, plus one), so `insn.ts` can
/// require equal answers (`COUNTED`) and a rival summarising less is no reference. 0 when the
/// input holds no value, the refusal every subject returns.
fn shape_paths(shape: &partial_json_repair::AzaJsonShape) -> usize {
    if shape.values() == 0 {
        return 0;
    }
    let mut stack = vec![shape.root()];
    let mut paths = 0;
    while let Some(node) = stack.pop() {
        paths += 1;
        stack.extend(node.keys().map(|(_, member)| member));
        stack.extend(node.items());
    }
    paths
}

/// Schema exploration over a JSONL batch: one shape folded over 16 records.
pub fn shape_records(input: &[u8]) -> usize {
    derived(input, "jsonl", jsonl, |batch| {
        shape_paths(&OPTIONS.shape(batch, Some(std::num::NonZeroUsize::MAX)))
    })
}

/// Record shape fingerprints over a JSONL batch (`record_shape`, the drift-check job): the
/// answer a caller keeps is the number of distinct shapes; `type` is the discriminator.
pub fn record_shape(input: &[u8]) -> usize {
    thread_local! {
        static SHAPES: RefCell<partial_json_repair::AzaJsonRecordShapes> = RefCell::default();
    }
    derived(input, "jsonl", jsonl, |batch| {
        let Ok(text) = std::str::from_utf8(batch) else {
            return 0;
        };
        SHAPES.with_borrow_mut(|shapes| {
            let mut seen = std::collections::HashSet::new();
            for line in text.lines().filter(|line| !line.trim().is_empty()) {
                seen.insert(black_box(shapes.fingerprint(line, &["type"])));
            }
            seen.len()
        })
    })
}

fn record_selector() -> partial_json_repair::AzaJsonSelectedParser {
    selected(vec![vec![key("type")], vec![Segment::Index(0), key("id")]])
}

/// Selected records over a JSONL batch: one field from each record.
pub fn select_records(input: &[u8]) -> usize {
    thread_local! {
        static PARSER: partial_json_repair::AzaJsonSelectedParser = record_selector();
    }
    derived(input, "jsonl", jsonl, |batch| {
        PARSER.with(|parser| parser.parse_many(batch).filter(Result::is_ok).count())
    })
}

/// Inputs no ladder case holds, each reaching a path the others do not: number parsing, the
/// iterative walk, the string kernel alone, multibyte validation, the recovery paths, per-root
/// fixed cost and malformed bytes. Looked up by `profile:` after the ladder cases.
pub fn cases() -> Vec<(String, String)> {
    let mut out = Vec::new();
    // An embedding vector: 4,096 floats, number-parse bound.
    let floats: Vec<String> = (0..4096)
        .map(|i| format!("{:.7}", ((i * 7919) % 10_007) as f64 / 10_007.0 - 0.5))
        .collect();
    out.push((
        "floats/4096".into(),
        format!("{{\"embedding\":[{}]}}", floats.join(",")),
    ));
    // Depth 10,000: the walk must stay iterative.
    out.push((
        "deep/10000".into(),
        format!("{}1{}", "[".repeat(10_000), "]".repeat(10_000)),
    ));
    // One 1 MB string body: the string kernel alone.
    out.push((
        "string/1048576".into(),
        format!(
            "{{\"text\":\"{}\"}}",
            "lorem ipsum dolor ".repeat(1_048_576 / 18)
        ),
    ));
    // CJK-heavy text: three-byte characters throughout.
    out.push((
        "cjk/32768".into(),
        format!(
            "{{\"text\":\"{}\"}}",
            "日本語のテキストと中文文本".repeat(32_768 / 39)
        ),
    ));
    out.push(recovery::dirty_case());
    // Tiny roots at two counts: equal cost per root means a fixed per-root cost, a ratio near the
    // count ratio means cost that grows with position.
    out.push((
        "roots/512".into(),
        (0..512).map(|i| format!("{{\"i\":{i}}}\n")).collect(),
    ));
    out.push((
        "roots/4096".into(),
        (0..4096).map(|i| format!("{{\"i\":{i}}}\n")).collect(),
    ));
    out.extend(record_shapes());
    // A lone string root at sizes around the point where a fixed setup cost (the sonic-rs copy's
    // arena and padded copy) stops outweighing a faster per-byte string scan (the jiter copy has
    // no setup but a slower scan): `parse_converted` chooses its pipeline at that crossover, ASCII
    // and three-byte text apart, since each pipeline's scan cost differs by alphabet.
    for size in [64, 128, 192, 256, 384, 512, 1024] {
        out.push((
            format!("sroot/{size}"),
            format!(
                "\"{}\"",
                "lorem ipsum dolor "
                    .repeat(size)
                    .get(..size - 2)
                    .unwrap_or("")
            ),
        ));
        let cjk: String = "日本語のテキスト"
            .chars()
            .cycle()
            .take((size - 2) / 3)
            .collect();
        out.push((format!("sroot-cjk/{size}"), format!("\"{cjk}\"")));
        // Escapes every 16 bytes, mixed alphabets: the escape path of each pipeline.
        let mut esc = "line one\\n é \\\"q\\\" ".repeat(size);
        let mut cut = size - 2;
        while !esc.is_char_boundary(cut) {
            cut -= 1;
        }
        esc.truncate(cut);
        let esc = esc.trim_end_matches('\\');
        out.push((format!("sroot-esc/{size}"), format!("\"{esc}\"")));
    }
    out.extend(shaped_cases());
    out.extend(jsonrepair_suite());
    out.push(("jiter-big".into(), jiter_big()));
    out
}

/// Records and lists in shapes that once cost several times their neighbours, each by a rule about what
/// stands around a value. Two sizes for those whose cost grew with the text: equal costs per byte show
/// that it does not.
fn record_shapes() -> Vec<(String, String)> {
    let lines = |bytes: usize, line: &dyn Fn(usize) -> String| -> String {
        let mut out = String::with_capacity(bytes + 64);
        for i in 0.. {
            if out.len() >= bytes {
                break;
            }
            out.push_str(&line(i));
        }
        out
    };
    let mut out = vec![
        ("records-number".into(), 32_768, "#\n"),
        ("records-string".into(), 32_768, "\"value #\"\n"),
        ("records-list".into(), 32_768, "[#]\n"),
        // Each line of another kind than the one before.
        (
            "records-mixed".into(),
            32_768,
            "{\"id\":#}\n#\n[#,true]\n\"value #\"\n{}\n",
        ),
        // The body of a list streamed without its brackets.
        ("records-comma".into(), 32_768, "{\"id\":#},"),
        // The history of a chat kept as one message a line.
        (
            "records-message".into(),
            32_768,
            "{\"role\": \"user\", \"content\": \"message #\", \"at\": #}\n",
        ),
    ];
    for bytes in [32_768, 262_144] {
        out.push(("damage-records-closer".into(), bytes, "{\"id\":[#}\n"));
        out.push(("damage-records-refused".into(), bytes, "00#\n"));
    }
    let mut cases: Vec<(String, String)> = out
        .into_iter()
        .map(|(name, bytes, line): (String, usize, &str)| {
            let text = lines(bytes, &|i| line.replace('#', &i.to_string()));
            (format!("{name}/{bytes}"), text)
        })
        .collect();
    // The history of a chat: something of every short item is selected.
    let messages = lines(32_768, &|i| {
        format!("{{\"role\": \"user\", \"content\": \"message {i}\", \"at\": {i}}},\n")
    });
    cases.push((
        "messages/32768".into(),
        format!("[{}]", messages.trim_end_matches(",\n")),
    ));
    // One damaged place early in a long clean list.
    for (name, odd) in [
        ("damage-list-number", "0x1f"),
        ("damage-list-closer", "[1]]"),
    ] {
        for bytes in [32_768, 262_144] {
            let items = lines(bytes, &|i| match i {
                40 => format!("{odd},"),
                _ => format!("{{\"id\":{i},\"name\":\"user {i}\"}},"),
            });
            cases.push((
                format!("{name}/{bytes}"),
                format!("[{}]", items.trim_end_matches(',')),
            ));
        }
    }
    cases
}

/// jiter's `big` document (`benches/generate_big.py`): 1,000 arrays, each either up to 500 floats
/// (`v * random()`, written shortest-round-trip as Python's `json.dumps` does) or an integer range
/// of up to 500. Its generator is unseeded, so this keeps the shape with a fixed seed.
fn jiter_big() -> String {
    let mut seed = 0x2545_F491_4F6C_DD1D_u64;
    let mut random = move || {
        seed ^= seed << 13;
        seed ^= seed >> 7;
        seed ^= seed << 17;
        (seed >> 11) as f64 / (1u64 << 53) as f64
    };
    let arrays: Vec<String> = (0..1000)
        .map(|_| {
            let floats = random() > 0.5;
            let len = (random() * 500.0) as usize;
            let items: Vec<String> = (0..len)
                .map(|v| {
                    if floats {
                        format!("{:?}", v as f64 * random())
                    } else {
                        v.to_string()
                    }
                })
                .collect();
            format!("[{}]", items.join(","))
        })
        .collect();
    format!("[{}]", arrays.join(","))
}

/// jsonrepair-rs's own benchmark inputs (`benches/benchmark.rs`, 0.2.7), built as it builds them,
/// so its suite is a coverage list here (rust/bench/AGENTS.md).
fn jsonrepair_suite() -> Vec<(String, String)> {
    let items = |quote: &str, trailing: &str| {
        let body: Vec<String> = (0..1000)
            .map(|i| {
                format!(
                    "{{{q}id{q}: {i}, {q}name{q}: {q}item_{i}{q}, {q}value{q}: {}{trailing}}}",
                    i * 10,
                    q = quote
                )
            })
            .collect();
        format!("[{}]", body.join(","))
    };
    let mut comments = String::from("{\n");
    for i in 0..100 {
        comments.push_str(&format!("  // comment {i}\n  \"key_{i}\": {i},\n"));
    }
    comments.push_str("  \"last\": true\n}");
    let escapes = format!("[{}]", vec![r#""hello\nworld\t\"quoted\"""#; 200].join(","));
    vec![
        (
            "jr/valid_small".into(),
            r#"{"name": "John", "age": 30, "items": [1, 2, 3]}"#.into(),
        ),
        (
            "jr/broken_small".into(),
            "{'name': 'John', 'age': 30, 'items': [1, 2, 3,]}".into(),
        ),
        ("jr/valid_large_1k".into(), items("\"", "")),
        ("jr/broken_large_1k".into(), items("'", ",")),
        ("jr/nested_100".into(), "[".repeat(100) + &"]".repeat(100)),
        ("jr/comments_100".into(), comments),
        ("jr/string_escapes_200".into(), escapes),
    ]
}

/// Cases a `String` cannot hold: input that is not UTF-8. Looked up before the text cases
/// (`main.rs` `case_bytes`), so every byte-reading mode (`profile:`, `stats`) reaches them.
pub fn byte_cases() -> Vec<(String, Vec<u8>)> {
    // Invalid UTF-8 inside string values, one kind per record as text from a wrong decoder or a cut
    // stream arrives: a lone 0xFF, a stray continuation byte, a three-byte sequence cut after two
    // bytes, and Latin-1 `é` (0xE9 followed by ASCII). Ours writes `?` per malformed byte (its default); sonic-rs's `utf8_lossy` writes U+FFFD.
    let records: [&[u8]; 4] = [
        b"{\"id\":1,\"text\":\"caf\xFF menu, open late\"},",
        b"{\"id\":2,\"text\":\"stray \x80 continuation byte\"},",
        b"{\"id\":3,\"text\":\"cut \xE6\x97 mid character\"},",
        b"{\"id\":4,\"text\":\"Latin-1 caf\xE9 au lait\"},",
    ];
    let mut lossy = b"[".to_vec();
    while lossy.len() < 32_768 {
        for record in records {
            lossy.extend_from_slice(record);
        }
    }
    lossy.pop();
    lossy.push(b']');
    vec![("lossy/32768".into(), lossy)]
}

/// One transformation each of the same clean 16 KiB ladder document (CV2, CV14, CV15), so a
/// difference between two of these cases comes from the text form or the damage kind alone, never
/// from the data: indentation (files and API replies are often pretty-printed), escape-dense
/// strings, and one damage kind per case, which lets a repairer that handles few kinds be measured
/// on those (the mixed `dirty` case shows only rivals handling every kind at once).
fn shaped_cases() -> Vec<(String, String)> {
    let clean = crate::realistic(16_384, 0x5eed);
    let value: serde_json::Value = serde_json::from_str(&clean).expect("ladder is JSON");
    // serde_json (no `preserve_order` here) writes keys sorted, so the indented forms also reorder
    // each record's members: same data, form plus key order differing from the compact case.
    let pretty = serde_json::to_string_pretty(&value).expect("encode");
    let tabs = pretty
        .lines()
        .map(|line| {
            let depth = line.len() - line.trim_start().len();
            format!("{}{}", "\t".repeat(depth / 2), line.trim_start())
        })
        .collect::<Vec<_>>()
        .join("\n");
    // Escape-dense: every string value carries a quote, a backslash or a newline about every 10
    // bytes, as code and tool output inside a reply does.
    let escaped = clean.replace(
        "\"name\":\"",
        "\"name\":\"say \\\"hi\\\"\\n\\tpath C:\\\\x\\n",
    );
    let mut cases = vec![
        ("indented/16384".into(), pretty),
        ("tabbed/16384".into(), tabs),
        ("escaped/16384".into(), escaped),
    ];
    add_damaged_shapes(&mut cases, &clean);
    cases
}

fn add_damaged_shapes(cases: &mut Vec<(String, String)>, clean: &str) {
    // Keys are lowercase identifiers and no string holds a quote, so these rewrites are exact.
    let unquoted = {
        let mut text = String::with_capacity(clean.len());
        let mut rest = clean;
        while let Some(at) = rest.find("\":") {
            let start = rest[..at].rfind('"').expect("key opens");
            text.push_str(&rest[..start]);
            text.push_str(&rest[start + 1..at]);
            text.push(':');
            rest = &rest[at + 2..];
        }
        text.push_str(rest);
        text
    };
    cases.extend([
        (
            "damage-trailing-commas/16384".into(),
            clean.replace('}', ",}").replace(']', ",]"),
        ),
        ("damage-single-quotes/16384".into(), clean.replace('"', "'")),
        ("damage-unquoted-keys/16384".into(), unquoted),
        (
            "damage-comments/16384".into(),
            clean.replace("},", "}, // checked\n"),
        ),
        (
            "damage-python-literals/16384".into(),
            clean
                .replace("true", "True")
                .replace("false", "False")
                .replace("null", "None"),
        ),
        (
            "damage-missing-closers/16384".into(),
            clean[..clean.len() - 2].to_owned(),
        ),
        (
            "damage-fence/16384".into(),
            format!("Here is the data:\n\n```json\n{clean}\n```\n"),
        ),
    ]);
}

/// R2 recovery output: the repaired text (`repair`), the verb a caller uses to store fixed JSON.
pub fn repair_text(input: &[u8]) -> usize {
    OPTIONS
        .repair(input)
        .map_or(0, |fixed| fixed.value.text().map_or(0, |text| text.len()))
}

/// Recovery with a full report collected: the damage account a log or UI shows.
pub fn reported(input: &[u8]) -> usize {
    thread_local! {
        static PARSER: AzaJsonParser = AzaJsonParser {
            diagnostics: partial_json_repair::AzaJsonDiagnosticsMode::On,
            ..OPTIONS.clone()
        };
    }
    PARSER.with(|parser| usize::from(parser.parse(input).is_ok()))
}

/// A cooperative parse stepped in small budgets, as a UI thread or async host runs it.
pub fn stepped(input: &[u8]) -> usize {
    let mut operation = OPTIONS.operation(input);
    let budget = std::num::NonZeroUsize::new(4).expect("budget");
    loop {
        match operation.step(budget) {
            partial_json_repair::AzaJsonProgress::Paused(next) => operation = next,
            partial_json_repair::AzaJsonProgress::Done(outcome) => {
                return usize::from(outcome.is_ok());
            }
        }
    }
}

/// Whole parse of the case as input bytes holding malformed UTF-8 (every 64th byte flipped high).
pub fn malformed_bytes(input: &[u8]) -> usize {
    derived(input, "malformed", malformed, |bytes| {
        usize::from(OPTIONS.parse(bytes).is_ok())
    })
}

/// The case with every 64th byte, when a letter, flipped to 0xff: malformed UTF-8 at a steady rate.
fn malformed(bytes: &[u8]) -> Vec<u8> {
    bytes
        .iter()
        .enumerate()
        .map(|(i, &b)| {
            if i % 64 == 63 && b.is_ascii_alphabetic() {
                0xff
            } else {
                b
            }
        })
        .collect()
}

// Rivals for jobs that had none: each does the same job on the same
// bytes, parse included where ours includes it, so the gap is read against a real implementation.

/// `parse_many` rival: serde_json's `StreamDeserializer` over the same JSONL batch.
pub fn many_records_serde(input: &[u8]) -> usize {
    derived(input, "jsonl", jsonl, |batch| {
        serde_json::Deserializer::from_slice(batch)
            .into_iter::<serde_json::Value>()
            .filter(Result::is_ok)
            .count()
    })
}

/// Merge rival: both objects parsed by serde_json, the second's members written over the first,
/// the result written back as text (what `merge_objects` returns).
pub fn merge_serde(input: &[u8]) -> usize {
    let (Ok(mut base), Ok(patch)) = (
        serde_json::from_slice::<serde_json::Value>(input),
        serde_json::from_slice::<serde_json::Value>(input),
    ) else {
        return 0;
    };
    if let (Some(base), serde_json::Value::Object(patch)) = (base.as_object_mut(), patch) {
        base.extend(patch);
    }
    serde_json::to_vec(&base).map_or(0, |out| out.len())
}

/// Write rival: parse to a serde_json tree, then write it back into a reused buffer.
pub fn write_back_serde(input: &[u8]) -> usize {
    thread_local! {
        static OUT: RefCell<Vec<u8>> = const { RefCell::new(Vec::new()) };
    }
    let Ok(value) = serde_json::from_slice::<serde_json::Value>(input) else {
        return 0;
    };
    OUT.with(|out| {
        let mut out = out.borrow_mut();
        out.clear();
        serde_json::to_writer(&mut *out, &value).map_or(0, |()| out.len())
    })
}

/// Write rival: parse to a sonic-rs tree, then write it back.
pub fn write_back_sonic(input: &[u8]) -> usize {
    let Ok(value) = sonic_rs::from_slice::<sonic_rs::Value>(input) else {
        return 0;
    };
    sonic_rs::to_vec(&value).map_or(0, |out| out.len())
}

/// Repair rival: `jsonrepair-rs` (a port of the JavaScript `jsonrepair`), damaged text to text.
pub fn repair_jsonrepair(input: &[u8]) -> usize {
    // Bytes that are not text are a refusal for a reader of `&str` (the `lossy` case).
    let Ok(text) = std::str::from_utf8(input) else {
        return 0;
    };
    jsonrepair_rs::jsonrepair(text).map_or(0, |fixed| fixed.len())
}

/// Repair rival: `llm_json` (a port of the Python `json_repair`), damaged text to text.
pub fn repair_llm_json(input: &[u8]) -> usize {
    // Bytes that are not text are a refusal for a reader of `&str` (the `lossy` case).
    let Ok(text) = std::str::from_utf8(input) else {
        return 0;
    };
    llm_json::repair_json(text, &llm_json::RepairOptions::default()).map_or(0, |fixed| fixed.len())
}

/// Damaged-input parse rival: `llm_json::loads`, damaged text straight to a tree.
pub fn dirty_parse_llm_json(input: &[u8]) -> usize {
    // Bytes that are not text are a refusal for a reader of `&str` (the `lossy` case).
    let Ok(text) = std::str::from_utf8(input) else {
        return 0;
    };
    usize::from(llm_json::loads(text, &llm_json::RepairOptions::default()).is_ok())
}

// Selection rivals (R-select): every viable Rust JSONPath engine on the same queries as the
// selection rows, so each row's reference is the cheapest that serves it, never one picked in
// advance. rsonpath streams the bytes and reports matches without building values (a floor for the
// walk); serde_json_path and jsonpath-rust parse a `serde_json::Value` first, then query it.
// Each returns matches plus one: `profile:` reads 0 as "this subject refused the input" and drops
// it as a reference, so a correct answer of no matches (`$..content` on the ladder) must not be 0.
macro_rules! path_rivals {
    ($query:expr, $rsonpath:ident, $serde_path:ident, $jsonpath_rust:ident) => {
        pub fn $rsonpath(input: &[u8]) -> usize {
            use rsonpath::engine::{Compiler, Engine, RsonpathEngine};
            thread_local! {
                static ENGINE: RsonpathEngine = RsonpathEngine::compile_query(
                    &rsonpath_syntax::parse($query).expect("query"),
                )
                .expect("compiled");
            }
            ENGINE.with(|engine| {
                let mut matches = Vec::new();
                if engine
                    .matches(&rsonpath::input::BorrowedBytes::new(input), &mut matches)
                    .is_err()
                {
                    return 0;
                }
                // A `-text` twin: rsonpath hands back each match's source bytes, so writing it as
                // compact JSON text reads them into a value first.
                if text_mode() {
                    for hit in &matches {
                        let _ = std::hint::black_box(
                            serde_json::from_slice::<serde_json::Value>(hit.bytes())
                                .map(|value| value.to_string()),
                        );
                    }
                }
                matches.len() + 1
            })
        }
        pub fn $serde_path(input: &[u8]) -> usize {
            thread_local! {
                static PATH: serde_json_path::JsonPath =
                    serde_json_path::JsonPath::parse($query).expect("query");
            }
            // Every root, as a JSONL caller reads a store: one value per record, not one document.
            let mut found = 0;
            for value in
                serde_json::Deserializer::from_slice(input).into_iter::<serde_json::Value>()
            {
                let Ok(value) = value else { return 0 };
                found += PATH.with(|path| {
                    let hits = path.query(&value);
                    if text_mode() {
                        for hit in hits.iter() {
                            std::hint::black_box(hit.to_string());
                        }
                    }
                    hits.len()
                });
            }
            found + 1
        }
        pub fn $jsonpath_rust(input: &[u8]) -> usize {
            use jsonpath_rust::JsonPath;
            // Every root, as the serde_json_path rival reads them.
            let mut found = 0;
            for value in
                serde_json::Deserializer::from_slice(input).into_iter::<serde_json::Value>()
            {
                let Ok(value) = value else { return 0 };
                let Ok(hits) = value.query($query) else {
                    return 0;
                };
                if text_mode() {
                    for hit in &hits {
                        std::hint::black_box(hit.to_string());
                    }
                }
                found += hits.len();
            }
            found + 1
        }
    };
}
path_rivals!(
    "$[*].meta.n",
    rsonpath_path_each,
    serde_path_path_each,
    jsonpath_rust_path_each
);
// The generator can vary record lengths. Measure the deciding prefix on the
// actual array independently of the parser whose work the model judges.
pub(crate) fn indexed_name_end(input: &[u8]) -> Option<usize> {
    use rsonpath::engine::{Compiler, Engine, RsonpathEngine};
    let query = rsonpath_syntax::parse(INDEXED_NAME).ok()?;
    let mut hits = Vec::new();
    RsonpathEngine::compile_query(&query)
        .ok()?
        .matches(&rsonpath::input::BorrowedBytes::new(input), &mut hits)
        .ok()?;
    let [hit] = hits.as_slice() else { return None };
    let span = hit.span();
    (input.get(span.start_idx()..span.end_idx())? == hit.bytes()).then_some(span.end_idx())
}

const INDEXED_NAME: &str = "$[3].name";

#[test]
fn indexed_prefix_includes_the_match_but_no_unrelated_suffix() {
    let prefix = r#"[{"name":"a"},[{"name":"b"}],null,{"name":"a\"b""#;
    for spaces in 0..64 {
        let input = format!("{}{prefix},\"other\":1}}]", " ".repeat(spaces));
        assert_eq!(
            indexed_name_end(input.as_bytes()),
            Some(spaces + prefix.len())
        );
    }
    assert_eq!(indexed_name_end(b"[0,1,2,{}]"), None);
}

path_rivals!(
    INDEXED_NAME,
    rsonpath_path_index,
    serde_path_path_index,
    jsonpath_rust_path_index
);
path_rivals!(
    "$..name",
    rsonpath_search_frequent,
    serde_path_search_frequent,
    jsonpath_rust_search_frequent
);
path_rivals!(
    "$..content",
    rsonpath_search_rare,
    serde_path_search_rare,
    jsonpath_rust_search_rare
);

// Rivals for jobs that had none (R-rivals): each does what a caller without this crate does for
// the same job on the same derived input, so every row has a measured reference.

/// Malformed-bytes rival: sonic-rs's own lossy mode, malformed UTF-8 read as U+FFFD.
pub fn malformed_sonic(input: &[u8]) -> usize {
    use serde::Deserialize as _;
    derived(input, "malformed", malformed, |bytes| {
        let mut de = sonic_rs::Deserializer::from_slice(bytes).utf8_lossy();
        usize::from(sonic_rs::Value::deserialize(&mut de).is_ok())
    })
}

/// Exact numbers through serde_json's `Value` with `arbitrary_precision` (numbers kept as text); only
/// the `feat-arbitrary-precision` build has it, so the subject exists only there.
#[cfg(feature = "feat-arbitrary-precision")]
pub fn exact_serde_ap(input: &[u8]) -> usize {
    usize::from(serde_json::from_slice::<serde_json::Value>(input).is_ok())
}

/// Exact numbers through sonic-rs's `Value` with `arbitrary_precision`.
#[cfg(feature = "feat-arbitrary-precision")]
pub fn exact_sonic_ap(input: &[u8]) -> usize {
    usize::from(sonic_rs::from_slice::<sonic_rs::Value>(input).is_ok())
}

/// Exact-numbers rival: sonic-rs keeping every number as its source spelling.
pub fn exact_sonic(input: &[u8]) -> usize {
    use serde::Deserialize as _;
    let mut de = sonic_rs::Deserializer::from_slice(input).use_rawnumber();
    usize::from(sonic_rs::Value::deserialize(&mut de).is_ok())
}

/// UTF-16 rival: the host's units transcoded to UTF-8, then sonic-rs.
pub fn utf16_sonic(input: &[u8]) -> usize {
    derived(input, "utf16", utf16, |bytes| {
        let units: Vec<u16> = bytes
            .as_chunks::<2>()
            .0
            .iter()
            .map(|p| u16::from_ne_bytes(*p))
            .collect();
        let Ok(text) = String::from_utf16(&units) else {
            return 0;
        };
        usize::from(sonic_rs::from_str::<sonic_rs::Value>(&text).is_ok())
    })
}

/// Nested-JSON rival: the record parsed by serde_json, then the string field's text parsed.
pub fn nested_serde(input: &[u8]) -> usize {
    derived(input, "nested", nested, |record| {
        let Ok(outer) = serde_json::from_slice::<serde_json::Value>(record) else {
            return 0;
        };
        let Some(raw) = outer.get("raw").and_then(serde_json::Value::as_str) else {
            return 0;
        };
        usize::from(serde_json::from_str::<serde_json::Value>(raw).is_ok())
    })
}

/// Reader rival: serde_json's `StreamDeserializer` over a `Read` of the JSONL batch.
pub fn reader_serde(input: &[u8]) -> usize {
    derived(input, "jsonl", jsonl, |batch| {
        serde_json::Deserializer::from_reader(std::io::Cursor::new(batch))
            .into_iter::<serde_json::Value>()
            .filter(Result::is_ok)
            .count()
    })
}

/// Selected-records rival: each JSONL record parsed by serde_json, the two fields looked up.
pub fn select_records_serde(input: &[u8]) -> usize {
    derived(input, "jsonl", jsonl, |batch| {
        serde_json::Deserializer::from_slice(batch)
            .into_iter::<serde_json::Value>()
            .filter_map(Result::ok)
            .filter(|record| record.get("type").is_some() || record.pointer("/0/id").is_some())
            .count()
    })
}

/// Damaged-input parse rival where no Rust library parses the damage itself: `jsonrepair-rs`
/// repairs the text, then sonic-rs parses the repair, the two steps such a caller runs.
pub fn dirty_parse_jsonrepair(input: &[u8]) -> usize {
    // Bytes that are not text are a refusal for a reader of `&str` (the `lossy` case).
    let Ok(text) = std::str::from_utf8(input) else {
        return 0;
    };
    jsonrepair_rs::jsonrepair(text).ok().map_or(0, |fixed| {
        usize::from(sonic_rs::from_str::<sonic_rs::Value>(&fixed).is_ok())
    })
}

/// Malformed-bytes rival through repair: the bytes read lossily (U+FFFD), the flipped letters
/// that broke literals and structure repaired by `jsonrepair-rs`, then parsed by sonic-rs.
pub fn malformed_jsonrepair(input: &[u8]) -> usize {
    derived(input, "malformed", malformed, |bytes| {
        let text = String::from_utf8_lossy(bytes);
        jsonrepair_rs::jsonrepair(&text).ok().map_or(0, |fixed| {
            usize::from(sonic_rs::from_str::<sonic_rs::Value>(&fixed).is_ok())
        })
    })
}

/// Prefixes of `input` at each chunk end of the bench's plan, moved to the next character boundary:
/// the growing buffer a caller holds after every delta.
fn prefixes(input: &[u8], mut each: impl FnMut(&str) -> bool) -> usize {
    // Bytes that are not text are a refusal for a reader of `&str` (the `lossy` case).
    let Ok(text) = std::str::from_utf8(input) else {
        return 0;
    };
    let (mut at, mut index, mut seen) = (0, 0, 0);
    while at < text.len() {
        let mut end = (at + chunk_len(index)).min(text.len());
        while !text.is_char_boundary(end) {
            end += 1;
        }
        seen += usize::from(each(&text[..end]));
        (at, index) = (end, index + 1);
    }
    seen
}

/// Streamed-view rival as most callers build it today: the growing buffer re-repaired and
/// re-parsed after every delta (a partial-JSON library or a repair call per chunk), so each feed
/// costs the whole buffer so far. The reference the view and stream rows must beat by far.
pub fn reparse_jsonrepair(input: &[u8]) -> usize {
    prefixes(input, |buffer| {
        jsonrepair_rs::jsonrepair(buffer)
            .is_ok_and(|fixed| sonic_rs::from_str::<sonic_rs::Value>(&fixed).is_ok())
    })
}

/// The same re-parse pattern through `llm_json::loads`, repair and tree in one call.
pub fn reparse_llm_json(input: &[u8]) -> usize {
    prefixes(input, |buffer| {
        llm_json::loads(buffer, &llm_json::RepairOptions::default()).is_ok()
    })
}

// Filter rivals: JSONPath filter expressions (RFC 9535 `match()` and `==`) in the two engines
// that evaluate them over a parsed tree; rsonpath has no filters. Matches plus one, as above.
macro_rules! filter_rivals {
    ($query:literal, $serde_path:ident, $jsonpath_rust:ident) => {
        pub fn $serde_path(input: &[u8]) -> usize {
            thread_local! {
                static PATH: serde_json_path::JsonPath =
                    serde_json_path::JsonPath::parse($query).expect("query");
            }
            let Ok(value) = serde_json::from_slice::<serde_json::Value>(input) else {
                return 0;
            };
            PATH.with(|path| path.query(&value).len() + 1)
        }
        pub fn $jsonpath_rust(input: &[u8]) -> usize {
            use jsonpath_rust::JsonPath;
            let Ok(value) = serde_json::from_slice::<serde_json::Value>(input) else {
                return 0;
            };
            value.query($query).map_or(0, |found| found.len() + 1)
        }
    };
}
filter_rivals!(
    "$[?match(@.name, 'a.*')].name",
    serde_path_value_prefix,
    jsonpath_rust_value_prefix
);
filter_rivals!(
    "$[?@.name == 'zzzz'].name",
    serde_path_value_equals,
    jsonpath_rust_value_equals
);

/// Occurrences rival: every `..name` match with its location (serde_json_path's located query).
pub fn serde_path_occurrences(input: &[u8]) -> usize {
    thread_local! {
        static PATH: serde_json_path::JsonPath =
            serde_json_path::JsonPath::parse("$..name").expect("query");
    }
    let Ok(value) = serde_json::from_slice::<serde_json::Value>(input) else {
        return 0;
    };
    // Each location is built and kept from the optimiser: `.map(..).count()` skipped the map, so
    // the rival was measured delivering no locations while ours delivers every path.
    PATH.with(|path| {
        let mut found = 1;
        for node in path.query_located(&value).iter() {
            black_box(node.location().to_string());
            found += 1;
        }
        found
    })
}

/// Key-pattern rival: no JSONPath engine filters by member name, so a caller parses with sonic-rs
/// and walks the members it wants.
pub fn key_prefix_sonic(input: &[u8]) -> usize {
    // The shared walk, so the `-text` twin writes each match as every competitor does; a
    // count-only body here made `sonic-rs-key-prefix-text` read its plain row's figure.
    crate::trees::sonic(input).map_or(0, |v| crate::trees::key_prefix(&v))
}

/// Key-pattern rival on a wide object: the root's members whose key starts with `k1`.
pub fn key_wide_sonic(input: &[u8]) -> usize {
    crate::trees::sonic(input).map_or(0, |v| crate::trees::key_wide(&v))
}

/// Shape rival: no Rust schema-inference library can run in this process (genson-rs declares a
/// global allocator, which would replace the bench's counting one; it is measured as a CLI in
/// `tools.ts`), so the rival is what a caller writes: a sonic-rs tree walked iteratively, every
/// path (array positions folded to `[]`) collected with the kinds seen there.
pub fn shape_sonic(input: &[u8]) -> usize {
    let mut kinds = HashMap::new();
    if !fold_shape_sonic(input, &mut kinds) {
        return 0;
    }
    kinds.len()
}

/// One value's paths (array positions folded) and their kinds, folded into `kinds`; false when the
/// value does not parse.
fn fold_shape_sonic(input: &[u8], kinds: &mut HashMap<String, u8>) -> bool {
    use sonic_rs::{JsonContainerTrait as _, JsonValueTrait as _};
    let Ok(value) = sonic_rs::from_slice::<sonic_rs::Value>(input) else {
        return false;
    };
    let mut stack: Vec<(String, &sonic_rs::Value)> = vec![(String::new(), &value)];
    while let Some((path, node)) = stack.pop() {
        let kind = match node.get_type() {
            sonic_rs::JsonType::Null => 1,
            sonic_rs::JsonType::Boolean => 2,
            sonic_rs::JsonType::Number => 4,
            sonic_rs::JsonType::String => 8,
            sonic_rs::JsonType::Array => 16,
            sonic_rs::JsonType::Object => 32,
        };
        if let Some(items) = node.as_array() {
            for item in items.iter() {
                stack.push((format!("{path}[]"), item));
            }
        } else if let Some(object) = node.as_object() {
            for (key, member) in object.iter() {
                stack.push((format!("{path}.{key}"), member));
            }
        }
        *kinds.entry(path).or_default() |= kind;
    }
    true
}

/// Shape-over-records rival: the same walk folded over every JSONL record.
pub fn shape_records_sonic(input: &[u8]) -> usize {
    // Every record folds into ONE summary, as `shape` over JSONL does; a sum of per-record counts
    // answers another question.
    derived(input, "jsonl", jsonl, |batch| {
        let mut kinds = HashMap::new();
        for line in batch.split(|&b| b == b'\n').filter(|line| !line.is_empty()) {
            if !fold_shape_sonic(line, &mut kinds) {
                return 0;
            }
        }
        kinds.len()
    })
}

/// What a caller writes today for record shapes: parse each record into a sonic-rs tree, then
/// walk it (`trees::record_shape`).
pub fn record_shape_sonic(input: &[u8]) -> usize {
    tree_record_shapes(input, crate::trees::sonic)
}

pub fn record_shape_serde(input: &[u8]) -> usize {
    tree_record_shapes(input, crate::trees::serde)
}
pub fn record_shape_struson(input: &[u8]) -> usize {
    tree_record_shapes(input, crate::trees::struson)
}
/// jiter's tree borrows the line, so it walks inside the loop.
pub fn record_shape_jiter(input: &[u8]) -> usize {
    derived(input, "jsonl", jsonl, |batch| {
        let mut seen = std::collections::HashSet::new();
        let mut entries = Vec::new();
        for line in batch.split(|&b| b == b'\n').filter(|line| !line.is_empty()) {
            let Some(value) = crate::trees::jiter(line) else {
                return 0;
            };
            seen.insert(black_box(crate::trees::record_shape(&value, &mut entries)));
        }
        seen.len()
    })
}
/// simd-json parses a mutable copy (`trees::with_simd`), so it walks inside the callback.
pub fn record_shape_simd(input: &[u8]) -> usize {
    derived(input, "jsonl", jsonl, |batch| {
        let mut seen = std::collections::HashSet::new();
        let mut entries = Vec::new();
        for line in batch.split(|&b| b == b'\n').filter(|line| !line.is_empty()) {
            let Some(print) =
                crate::trees::with_simd(line, |v| crate::trees::record_shape(v, &mut entries))
            else {
                return 0;
            };
            seen.insert(black_box(print));
        }
        seen.len()
    })
}

/// The record-shape rival over any tree crate: parse each line, walk it, count distinct prints.
fn tree_record_shapes<T: crate::trees::Tree>(input: &[u8], parse: fn(&[u8]) -> Option<T>) -> usize {
    derived(input, "jsonl", jsonl, |batch| {
        let mut seen = std::collections::HashSet::new();
        let mut entries = Vec::new();
        for line in batch.split(|&b| b == b'\n').filter(|line| !line.is_empty()) {
            let Some(value) = parse(line) else {
                return 0;
            };
            seen.insert(black_box(crate::trees::record_shape(&value, &mut entries)));
        }
        seen.len()
    })
}

// Recovering and partial-input rivals beyond llm_json and jsonrepair-rs (crates.io search for
// repair, partial, lenient and incomplete JSON). Whole input: damaged text straight to a tree.

// `json-repair` (crates.io) is not here: its dependency `named-item` uses `#![feature]`, so it
// builds only on nightly Rust.

/// `safe-json-repair`: never fails; `ok` says whether a value was recovered or the fallback taken.
pub fn parse_safe_json_repair(input: &[u8]) -> usize {
    // Bytes that are not text are a refusal for a reader of `&str` (the `lossy` case).
    let Ok(text) = std::str::from_utf8(input) else {
        return 0;
    };
    usize::from(safe_json_repair::repair(text, &safe_json_repair::Options::default()).ok)
}

/// `tryparse`: multi-strategy parse of messy text into a serde value.
pub fn parse_tryparse(input: &[u8]) -> usize {
    // Bytes that are not text are a refusal for a reader of `&str` (the `lossy` case).
    let Ok(text) = std::str::from_utf8(input) else {
        return 0;
    };
    usize::from(tryparse::parse::<serde_json::Value>(text).is_ok())
}

/// `json_partial`: BAML's jsonish parser (prose, fences, fixes, partial values).
pub fn parse_json_partial(input: &[u8]) -> usize {
    // Bytes that are not text are a refusal for a reader of `&str` (the `lossy` case).
    let Ok(text) = std::str::from_utf8(input) else {
        return 0;
    };
    usize::from(
        json_partial::jsonish::parse(text, json_partial::jsonish::ParseOptions::default()).is_ok(),
    )
}

/// `vexy-json`: a forgiving parser (comments, trailing commas, unquoted keys).
pub fn parse_vexy_json(input: &[u8]) -> usize {
    // Bytes that are not text are a refusal for a reader of `&str` (the `lossy` case).
    let Ok(text) = std::str::from_utf8(input) else {
        return 0;
    };
    usize::from(vexy_json::parse(text).is_ok())
}

/// `serde_json_lenient`: serde_json's fork accepting comments and trailing commas.
pub fn parse_serde_json_lenient(input: &[u8]) -> usize {
    usize::from(serde_json_lenient::from_slice::<serde_json::Value>(input).is_ok())
}

/// `partial-json-fixer`: closes an incomplete document, then parses it.
pub fn parse_partial_json_fixer(input: &[u8]) -> usize {
    // Bytes that are not text are a refusal for a reader of `&str` (the `lossy` case).
    let Ok(text) = std::str::from_utf8(input) else {
        return 0;
    };
    usize::from(partial_json_fixer::fix_json_parse(text).is_ok())
}

/// `repair_json`: completes an incomplete document to text, then sonic-rs parses it.
pub fn parse_repair_json(input: &[u8]) -> usize {
    repair_json::repair(input)
        .is_ok_and(|fixed| sonic_rs::from_str::<sonic_rs::Value>(&fixed).is_ok())
        .into()
}

/// `deser-incomplete`: serde deserialisation that accepts a cut document.
pub fn parse_deser_incomplete(input: &[u8]) -> usize {
    usize::from(deser_incomplete::from_json_slice::<serde_json::Value>(input).is_ok())
}

// The partial-input crates on the streamed-view job, the pattern their callers use: the growing
// buffer completed and parsed after every delta.

pub fn reparse_partial_json_fixer(input: &[u8]) -> usize {
    prefixes(input, |buffer| {
        partial_json_fixer::fix_json_parse(buffer).is_ok()
    })
}

pub fn reparse_deser_incomplete(input: &[u8]) -> usize {
    prefixes(input, |buffer| {
        deser_incomplete::from_json_str::<serde_json::Value>(buffer).is_ok()
    })
}

/// jiter's partial mode per delta, the streamed-JSON reader of pydantic and the OpenAI Python SDK.
/// `TrailingStrings` keeps an open string's prefix, which is what a streamed view shows.
pub fn reparse_jiter(input: &[u8]) -> usize {
    prefixes(input, |buffer| {
        jiter::JsonValue::parse_with_config(
            buffer.as_bytes(),
            false,
            jiter::PartialMode::TrailingStrings,
        )
        .is_ok()
    })
}

pub fn reparse_json_partial(input: &[u8]) -> usize {
    prefixes(input, |buffer| {
        json_partial::jsonish::parse(buffer, json_partial::jsonish::ParseOptions::default()).is_ok()
    })
}

/// `repair_json` per delta. Its incremental `Builder` cannot serve views: `completed_string`
/// consumes it and it is not `Clone`, so a caller showing a view after each delta re-runs
/// `repair` on the buffer, as here.
pub fn reparse_repair_json(input: &[u8]) -> usize {
    prefixes(input, |buffer| {
        repair_json::repair(buffer.as_bytes())
            .is_ok_and(|fixed| sonic_rs::from_str::<sonic_rs::Value>(&fixed).is_ok())
    })
}

/// `json-skimmer`: a recoverable push event parser, every event counted (the token-level floor
/// beside actson, but one that keeps going past damage).
pub fn stream_json_skimmer(input: &[u8]) -> usize {
    let mut skimmer = json_skimmer::Parser::new(json_skimmer::Mode::Scan);
    let mut events = 0;
    chunks(input, |chunk| skimmer.push(chunk, |_| events += 1));
    skimmer.finish(|_| events += 1);
    events
}

/// `bufjson`: a pull lexer over a source that hands out the feed's chunks, every token counted (a
/// token-level floor beside actson: it builds no value and stops at the first damage).
pub fn stream_bufjson(input: &[u8]) -> usize {
    let mut tokens = 0;
    bufjson_tokens(input, |_| tokens += 1);
    tokens
}

/// Each token of `input` as bufjson spells it, read from the feed's chunks.
pub(crate) fn bufjson_tokens(
    input: &[u8],
    mut each: impl FnMut(&bufjson::lexical::read::ReadAnalyzer<Chunked<'_>>),
) {
    use bufjson::lexical::Token;
    let source = Chunked {
        input,
        at: 0,
        end: 0,
        index: 0,
    };
    let mut lexer = bufjson::lexical::read::ReadAnalyzer::new(source);
    loop {
        match lexer.next() {
            Token::Eof | Token::Err => return,
            Token::White => {}
            _ => each(&lexer),
        }
    }
}

/// The bench's chunk plan as a source: no read crosses a chunk's end.
pub(crate) struct Chunked<'a> {
    input: &'a [u8],
    at: usize,
    end: usize,
    index: usize,
}

impl std::io::Read for Chunked<'_> {
    fn read(&mut self, buf: &mut [u8]) -> std::io::Result<usize> {
        if self.at == self.end {
            self.end = (self.at + chunk_len(self.index)).min(self.input.len());
            self.index += 1;
        }
        let taken = (self.end - self.at).min(buf.len());
        buf[..taken].copy_from_slice(&self.input[self.at..self.at + taken]);
        self.at += taken;
        Ok(taken)
    }
}

/// The transcript record's shape as a JSON Schema: what a caller rendering a typed partial passes.
const TRANSCRIPT_SCHEMA: &str = r#"{"type":"object","properties":{"type":{"type":"string"},"uuid":{"type":"string"},"message":{"type":"object","properties":{"role":{"type":"string"},"content":{"type":"array","items":{"type":"object","properties":{"type":{"type":"string"},"is_error":{"type":"boolean"},"content":{"type":"string"}}}}}}}}"#;

thread_local! {
    /// The transcript schema's reading, built once per thread and held across streams, as a caller
    /// rendering replies against a fixed schema holds it (deser-incomplete's schema is a Rust type
    /// compiled once). Read per stream through a fresh parser clone, whose schema cache starts
    /// empty by design, the subjects recompiled the schema on every call: about 120k of the 142k
    /// instructions `schema-view:transcript/1024@4096` read, work no caller repeats per reply.
    static SCHEMA_READING: partial_json_repair::AzaJsonSchemaReading = OPTIONS.read_schema(
        OPTIONS.parse(TRANSCRIPT_SCHEMA).expect("schema").value.root(),
    );
}

/// A renderer reads the whole partial after every delta: every node's state, every open
/// container's children. Holding the handle alone would measure nothing.
fn render(partial: &partial_json_repair::AzaJsonPartial<'_, '_>) {
    render_node(partial.root());
}

/// One node and its children, depth first on the call stack as a UI renderer walks a tree: a heap
/// work list built per view charged the subject about half of each render in allocator calls and
/// node moves that no caller pays.
fn render_node(node: partial_json_repair::AzaJsonPartialNode<'_, '_>) {
    match black_box(node.state()) {
        AzaJsonPartialState::Array(items) => items.for_each(render_node),
        AzaJsonPartialState::Object(members) => members.for_each(|(name, member)| {
            black_box(name);
            render_node(member);
        }),
        _ => {}
    }
}

/// CV1 as a screen redraws it: after every delta, the typed node that changed and where it stands.
pub fn schema_change_stream(input: &[u8]) -> usize {
    let mut stream = AzaJsonStreamParser::new(OPTIONS.clone()).viewed();
    let mut seen = 0;
    SCHEMA_READING.with(|reading| {
        chunks(input, |chunk| {
            seen += stream.feed(chunk).count();
            for change in stream.partial_changes(reading) {
                change.path().for_each(|step| {
                    black_box(step);
                });
                render_node(change.node);
                black_box(change.added);
                seen += 1;
            }
        });
    });
    seen + stream.end().count()
}

/// CV1, S1 with a schema: a streamed reply shown as a typed partial after every delta (each field
/// absent, growing or done), the job of a caller rendering structured output while it arrives.
/// One parser per stream, as a caller holds one, so the schema is read once.
pub fn schema_view_stream(input: &[u8]) -> usize {
    let parser: &partial_json_repair::AzaJsonParser = &OPTIONS;
    let mut stream = AzaJsonStreamParser::new(OPTIONS.clone()).viewed();
    let mut seen = 0;
    SCHEMA_READING.with(|reading| {
        let reading = reading.clone();
        chunks(input, |chunk| {
            seen += stream.feed(chunk).count();
            if let Ok(Some(snapshot)) = stream.view() {
                let cut = snapshot.completion().cut.as_deref();
                render(&parser.project_partial(&reading, snapshot.value, cut));
                seen += 1;
            }
        });
    });
    seen + stream.end().count()
}

/// The record as a serde type whose every field may still be missing: what a caller without this
/// crate deserialises a partial reply into.
#[derive(Deserialize)]
#[allow(
    dead_code,
    reason = "fields are read by deserialisation, which is the measured work"
)]
struct PartialTranscript {
    #[serde(rename = "type")]
    kind: Option<String>,
    uuid: Option<String>,
    message: Option<PartialMessage>,
}
#[derive(Deserialize)]
#[allow(
    dead_code,
    reason = "fields are read by deserialisation, which is the measured work"
)]
struct PartialMessage {
    role: Option<String>,
    content: Option<Vec<PartialContent>>,
}
#[derive(Deserialize)]
#[allow(
    dead_code,
    reason = "fields are read by deserialisation, which is the measured work"
)]
struct PartialContent {
    #[serde(rename = "type")]
    kind: Option<String>,
    is_error: Option<bool>,
    content: Option<String>,
}

/// CV1 rival: deser-incomplete re-deserialising the growing buffer into the partial type per delta.
pub fn reparse_typed_deser_incomplete(input: &[u8]) -> usize {
    prefixes(input, |buffer| {
        deser_incomplete::from_json_str::<PartialTranscript>(buffer).is_ok()
    })
}

// jaq embedded: the best jq-family command-line tool (`tools.ts`) run in this process through its
// own crates, so its figures carry no process start-up (which buried small cases in noise there).
// Each program is the one the CLI rows run, compiled once per thread as a caller would.

/// Set by `profile:` for a `<subject>-text` twin row (`rust/bench/AGENTS.md`): every competitor then
/// writes each match as compact JSON text. Read once per call, so plain rows pay one load.
pub static TEXT: std::sync::atomic::AtomicBool = std::sync::atomic::AtomicBool::new(false);

/// Whether this process measures a `-text` twin row.
pub fn text_mode() -> bool {
    TEXT.load(std::sync::atomic::Ordering::Relaxed)
}

/// The jq programs every embedded jq engine runs, by job: the same programs `tools.ts` gives the
/// jq command-line tools, so an engine's in-process and command-line rows answer one question.
/// A counting program (`... | length`) gives one number.
const JQ_JOBS: &[(&str, &str)] = &[
    (
        "search-frequent",
        r#"[.. | objects | select(has("name")) | .name] | length"#,
    ),
    (
        "search-rare",
        r#"[.. | objects | select(has("content")) | .content] | length"#,
    ),
    (
        "path-each",
        r#"[.[]? | .meta? | objects | select(has("n")) | .n] | length"#,
    ),
    (
        "path-index",
        r#"[.[3]? | objects | select(has("name")) | .name] | length"#,
    ),
    (
        "value-prefix",
        r#"[.[]? | .name? | strings | select(startswith("a"))] | length"#,
    ),
    (
        "value-equals",
        r#"[.[]? | .name? | select(. == "zzzz")] | length"#,
    ),
    (
        "key-prefix",
        r#"[.[]? | objects | keys[] | select(startswith("n"))] | length"#,
    ),
    (
        "key-wide",
        r#"[keys[] | select(startswith("k1"))] | length"#,
    ),
    ("skip-frequent", r#"[.[]? | objects | del(.tags)] | length"#),
    ("skip-subtree", r#"del(.message) | length"#),
    (
        "shape",
        r#"[paths | map(if type == "number" then 0 else . end)] | unique | length"#,
    ),
];

/// The `-text` twins of [`JQ_JOBS`]: each match written by the engine as compact JSON text
/// (`tojson`), one output per match; key-pattern jobs emit the matched member values, as our
/// selection does.
const JQ_TEXT_JOBS: &[(&str, &str)] = &[
    (
        "search-frequent",
        r#".. | objects | select(has("name")) | .name | tojson"#,
    ),
    (
        "search-rare",
        r#".. | objects | select(has("content")) | .content | tojson"#,
    ),
    (
        "path-each",
        r#".[]? | .meta? | objects | select(has("n")) | .n | tojson"#,
    ),
    (
        "path-index",
        r#".[3]? | objects | select(has("name")) | .name | tojson"#,
    ),
    (
        "value-prefix",
        r#".[]? | .name? | strings | select(startswith("a")) | tojson"#,
    ),
    (
        "value-equals",
        r#".[]? | .name? | select(. == "zzzz") | tojson"#,
    ),
    (
        "key-prefix",
        r#".[]? | objects | to_entries[] | select(.key | startswith("n")) | .value | tojson"#,
    ),
    (
        "key-wide",
        r#"to_entries[] | select(.key | startswith("k1")) | .value | tojson"#,
    ),
];

/// The jq engines embedded in process. jq: the C original through libjq (`jq-rs`), parsing, running
/// and printing as its command line does. jaq: a reimplementation on its own value type. qj: a port of
/// jq 1.8.2 run on its bytecode VM over a simdjson parse (its command line also evaluates simple
/// filters straight on the simdjson tape; `tools.ts` measures that route). succinctly: jq over a
/// structural semi-index, extracting values lazily.
/// A subject built at run time, holding what it compiled once.
pub type Run = Box<dyn Fn(&[u8]) -> usize>;

const JQ_ENGINES: &[&str] = &["jq", "jaq", "qj", "succinctly"];

/// A subject named `<engine>-<job>` for a job in [`JQ_JOBS`], or `<engine>-parse` (read the
/// document into the engine's value, no program; not for succinctly, whose index validates nothing).
/// The program is compiled here, once, outside the timed loop.
pub fn jq_subject(name: &str) -> Option<Run> {
    let (engine, job) = JQ_ENGINES.iter().find_map(|engine| {
        let job = name.strip_prefix(engine)?.strip_prefix('-')?;
        Some((*engine, job))
    })?;
    if job == "parse" {
        return match engine {
            "jq" => {
                let program = RefCell::new(jq_rs::compile("empty").expect("jq program"));
                Some(Box::new(move |input: &[u8]| {
                    std::str::from_utf8(input).map_or(0, |text| {
                        usize::from(program.borrow_mut().run(text).is_ok())
                    })
                }))
            }
            "jaq" => Some(Box::new(|input: &[u8]| {
                usize::from(jaq_json::read::parse_single(input).is_ok())
            })),
            "qj" => {
                let parser = RefCell::new(qj::io::simd::SimdParser::new());
                Some(Box::new(move |input: &[u8]| {
                    usize::from(parser.borrow_mut().parse(input, 0, input.len()).is_ok())
                }))
            }
            _ => None,
        };
    }
    let table = if text_mode() { JQ_TEXT_JOBS } else { JQ_JOBS };
    let code = table.iter().find(|(known, _)| *known == job)?.1;
    match engine {
        "jq" => Some(libjq_runner(code)),
        "jaq" => Some(jaq_runner(code)),
        "qj" => Some(qj_runner(code)),
        "succinctly" => Some(succinctly_runner(code)),
        _ => None,
    }
}

/// The answer every selection subject gives: a counting program's one number plus one, else the
/// count of outputs (0 is a refusal).
/// The records of a JSON Lines input, or the whole input as one: jq reads every root of a stream
/// and the counting programs answer per root, so an engine that reads only the first root answers a
/// smaller question. qj and succinctly take one document per call, so they get one call
/// per line, as qj's own command line splits NDJSON; one SIMD search for `}\n{` tells the two
/// shapes apart, since no single-document case starts a line with an object after one ends.
fn records(input: &[u8]) -> Vec<&[u8]> {
    if memchr::memmem::find(input, b"}\n{").is_none() {
        return vec![input];
    }
    input
        .split(|&b| b == b'\n')
        .filter(|line| line.iter().any(|b| !b.is_ascii_whitespace()))
        .collect()
}

/// Sums per-root answers (`jq_answer`: matches plus one, 0 for a refusal) into one answer.
fn summed(answers: impl Iterator<Item = usize>) -> usize {
    let mut total = 1;
    for answer in answers {
        if answer == 0 {
            return 0;
        }
        total += answer - 1;
    }
    total
}

fn jq_answer(outputs: usize, number: Option<f64>) -> usize {
    // A `-text` twin's program prints one text per match, never a count.
    if text_mode() {
        return outputs + 1;
    }
    match (outputs, number) {
        #[allow(
            clippy::cast_possible_truncation,
            clippy::cast_sign_loss,
            reason = "a count of matches is a small non-negative integer"
        )]
        (1, Some(count)) if count >= 0.0 && count.fract() == 0.0 => count as usize + 1,
        _ => outputs,
    }
}

/// jq: the program compiled once by libjq; each call parses the text, runs and prints the outputs,
/// one per line, as the command line does (start-up excluded).
fn libjq_runner(code: &str) -> Run {
    let program = RefCell::new(jq_rs::compile(code).expect("jq program"));
    Box::new(move |input| {
        let Ok(text) = std::str::from_utf8(input) else {
            return 0;
        };
        let Ok(printed) = program.borrow_mut().run(text) else {
            return 0;
        };
        // One output line per root: each root's count, summed.
        summed(
            printed
                .lines()
                .map(|line| jq_answer(1, line.trim().parse::<f64>().ok())),
        )
    })
}

/// jaq: the program compiled once; its arena holds the program's text for the filter's whole life,
/// so it is leaked once per program.
fn jaq_runner(code: &'static str) -> Run {
    use jaq_core::load::{Arena, File, Loader};
    let arena: &'static Arena = Box::leak(Box::default());
    let defs = jaq_core::defs()
        .chain(jaq_std::defs())
        .chain(jaq_json::defs());
    let funs = jaq_core::funs()
        .chain(jaq_std::funs())
        .chain(jaq_json::funs());
    let modules = Loader::new(defs)
        .load(arena, File { code, path: () })
        .expect("jq program");
    let filter = jaq_core::Compiler::default()
        .with_funs(funs)
        .compile(modules)
        .expect("compiled");
    Box::new(move |input| {
        summed(jaq_json::read::parse_many(input).map(|value| {
            let Ok(value) = value else {
                return 0;
            };
            let ctx = jaq_core::Ctx::<jaq_core::data::JustLut<jaq_json::Val>>::new(
                &filter.lut,
                jaq_core::Vars::new([]),
            );
            let mut outputs = 0;
            let mut number = None;
            for out in filter.id.run((ctx, value)).map(jaq_core::unwrap_valr) {
                let Ok(value) = out else {
                    return 0;
                };
                number = value.to_string().parse::<f64>().ok();
                outputs += 1;
            }
            jq_answer(outputs, number)
        }))
    })
}

/// qj: the program compiled once to jq bytecode; each call parses with simdjson and runs the VM.
fn qj_runner(code: &str) -> Run {
    let bytecode =
        qj::jq::lang::jq_compile_args(code.as_bytes(), &qj::jq::lang::CompileOptions::new(""))
            .expect("jq program");
    let vm = RefCell::new(qj::jq::lang::execute::Jq::new(bytecode));
    let parser = RefCell::new(qj::io::simd::SimdParser::new());
    Box::new(move |input| {
        summed(records(input).into_iter().map(|record| {
            let Ok(value) = parser.borrow_mut().parse(record, 0, record.len()) else {
                return 0;
            };
            let mut vm = vm.borrow_mut();
            vm.start(value, 0);
            let mut outputs = 0;
            let mut number = None;
            for out in vm.by_ref() {
                let Ok(value) = out else {
                    return 0;
                };
                number = value.as_number().map(qj::jq::value::Number::value);
                outputs += 1;
            }
            jq_answer(outputs, number)
        }))
    })
}

/// succinctly: the program parsed once; each call builds the semi-index and evaluates over it.
fn succinctly_runner(code: &str) -> Run {
    use succinctly::jq::QueryResult;
    let expr = succinctly::jq::parse(code).expect("jq program");
    Box::new(move |input| {
        summed(records(input).into_iter().map(|record| {
            let index = succinctly::json::JsonIndex::build(record);
            let root = index.root(record);
            match succinctly::jq::eval::<_, succinctly::jq::JqSemantics>(&expr, root) {
                QueryResult::Owned(value) => jq_answer(1, value.to_json().parse::<f64>().ok()),
                QueryResult::ManyOwned(values) => values.len() + usize::from(text_mode()),
                QueryResult::Many(values) => values.len() + usize::from(text_mode()),
                QueryResult::One(_) | QueryResult::OneCursor(_) => 1 + usize::from(text_mode()),
                _ => 0,
            }
        }))
    })
}

// Answers of recovering rivals, judged once per process outside the timed loop (`profile:`).
// Why: a rival reporting success is no proof it read the input. partial-json-fixer returns one
// record of a 627-record array as a success, at 0.7 instructions per byte, so without this it
// became the "reference" of every row it entered, the very failure (a wrong value that looks
// right) this crate exists to avoid. Each answer is reduced to its count of scalar leaves; a
// difference on damaged input requires inspecting both answers (`insn.ts`).

/// Scalars in a tree, walked iteratively.
fn leaves(value: &serde_json::Value) -> usize {
    let mut stack = vec![value];
    let mut count = 0;
    while let Some(node) = stack.pop() {
        match node {
            serde_json::Value::Array(items) => stack.extend(items),
            serde_json::Value::Object(members) => stack.extend(members.values()),
            _ => count += 1,
        }
    }
    count
}

/// The tree a JSON text spells, at any depth: serde_json's default limit of 128 would turn a deep
/// answer into "no answer" and hide exactly the structure this judge exists to compare.
fn tree_of(text: &[u8]) -> Option<serde_json::Value> {
    use serde::Deserialize as _;
    let mut reader = serde_json::Deserializer::from_slice(text);
    reader.disable_recursion_limit();
    let value = serde_json::Value::deserialize(&mut reader).ok()?;
    reader.end().ok()?;
    Some(value)
}

/// Whether two trees hold the same members and values, numbers compared by value (`1` and `1.0` are
/// one number to a caller; neighbours past 2^53 are two, though they share a double). Iterative: the trees can be as deep as the input.
fn same_tree(a: &serde_json::Value, b: &serde_json::Value) -> bool {
    use serde_json::Value as V;
    let mut stack = vec![(a, b)];
    while let Some(pair) = stack.pop() {
        match pair {
            (V::Array(x), V::Array(y)) if x.len() == y.len() => stack.extend(x.iter().zip(y)),
            (V::Object(x), V::Object(y)) if x.len() == y.len() => {
                for (key, value) in x {
                    let Some(other) = y.get(key) else {
                        return false;
                    };
                    stack.push((value, other));
                }
            }
            (V::Number(x), V::Number(y))
                if x == y || (x.is_f64() || y.is_f64()) && x.as_f64() == y.as_f64() => {}
            (x @ (V::Null | V::Bool(_) | V::String(_)), y) if x == y => {}
            _ => return false,
        }
    }
    true
}

/// Our recovered answer's scalar count, through `parse` and its text.
pub fn ours_leaves(input: &[u8]) -> Option<usize> {
    let outcome = OPTIONS.parse(input).ok()?;
    tree_of(
        partial_json_repair::to_string(&outcome.value.root())
            .ok()?
            .as_bytes(),
    )
    .map(|value| leaves(&value))
}

/// A recovering rival's answer, judged once outside the timed loop.
pub struct Verdict {
    /// An empty container has zero scalars. A missing tree has no count.
    pub leaves: Option<usize>,
    /// Equality with a clean or independently reconstructed source tree, when available.
    /// A scalar count misses lost structure: a parser stopping
    /// at depth 128 keeps the one scalar of a 10,000-deep array.
    pub exact: Option<bool>,
}

/// Recovering whole-value rivals, by the subject-name stem their `-parse`, `-reparse` or `-loads`
/// subjects share.
const RECOVERING: &[&str] = &[
    "llm_json",
    "jsonrepair-rs",
    "safe-json-repair",
    "tryparse",
    "json_partial",
    "vexy-json",
    "serde_json_lenient",
    "partial-json-fixer",
    "repair_json",
    "deser-incomplete",
    "jiter",
];

/// Only subjects outside this check omit the verdict. A missing tree must keep
/// its verdict or it could bypass the comparison as an unrelated job.
pub fn rival_verdict(
    subject: &str,
    input: &[u8],
    reference: Option<&serde_json::Value>,
) -> Option<Verdict> {
    let answer = rival_tree(subject, input)?;
    Some(Verdict {
        leaves: answer.as_ref().map(leaves),
        exact: if let Some(tree) = reference {
            Some(answer.as_ref() == Some(tree))
        } else {
            exact_tree(input).map(|clean| answer.is_some_and(|answer| same_tree(&answer, &clean)))
        },
    })
}

// Outer absence means this is another operation. Inner absence is a
// failed delivery. Preserve it when sending the actual tree to replay.
fn rival_tree(subject: &str, input: &[u8]) -> Option<Option<serde_json::Value>> {
    // `jsonrepair-rs` and `llm_json-repair` are the repair-text rivals: their text is judged the
    // same way, as the tree it parses to.
    let family = subject
        .strip_suffix("-reparse")
        .or_else(|| subject.strip_suffix("-parse"))
        .or_else(|| subject.strip_suffix("-loads"))
        .or_else(|| subject.strip_suffix("-repair"))
        .unwrap_or(subject);
    let answer = if matches!(subject, "jsonrepair-rs-parse" | "repair_json-parse") {
        // These jobs deliver Sonic's parsed value, not just repaired text.
        let fixed = if subject == "repair_json-parse" {
            repair_json::repair(input).ok()
        } else {
            std::str::from_utf8(input)
                .ok()
                .and_then(|s| jsonrepair_rs::jsonrepair(s).ok())
        };
        fixed.and_then(|s| converted_tree("sonic-rs", s.as_bytes()))
    } else if subject == "llm_json-repair" {
        // The text adapter can differ from loads. Judge what the timed call returns.
        std::str::from_utf8(input)
            .ok()
            .and_then(|text| llm_json::repair_json(text, &llm_json::RepairOptions::default()).ok())
            .and_then(|fixed| tree_of(fixed.as_bytes()))
    } else if RECOVERING.contains(&family) {
        answer_tree(family, input)
    } else if CONVERTING.contains(&subject) {
        converted_tree(subject, input)
    } else {
        return None;
    };
    Some(answer)
}

/// Strict parsers that convert numbers at parse, judged on clean input like the recovering ones:
/// a converted float must be the correctly rounded one. serde_json's default build (no
/// `float_roundtrip`) answered 139 of 500 floats of `jiter-long_significand_floats` off by an ulp
/// and read 1.65x "ahead" of our correctly rounded parse; with no judge, a wrong answer is the
/// cheapest reference.
const CONVERTING: &[&str] = &["serde_json", "sonic-rs"];

fn converted_tree(subject: &str, input: &[u8]) -> Option<serde_json::Value> {
    match subject {
        // serde_json's answer is its own `Value`, exactly what `tree_of` builds.
        "serde_json" => tree_of(input),
        // Written as text (shortest round-trip floats), which serde_json reads back exactly.
        "sonic-rs" => tree_of(
            sonic_rs::to_string(&sonic_rs::from_slice::<sonic_rs::Value>(input).ok()?)
                .ok()?
                .as_bytes(),
        ),
        _ => None,
    }
}

/// The input's own tree with every float correctly rounded: jiter reads floats through
/// `lexical-parse-float` (correct rounding), where serde_json's default build does not, so a judge
/// built on `tree_of` would pass serde_json's own wrong floats.
fn exact_tree(input: &[u8]) -> Option<serde_json::Value> {
    jiter::JsonValue::parse(input, false)
        .ok()
        .map(|value| jiter_tree(&value))
}

/// jiter's value as serde_json's, for the answer judge (jiter implements no `Serialize`).
/// recursion bounded: the deepest bench case is 10,000 levels of small frames, far inside the stack.
pub(crate) fn jiter_tree(value: &jiter::JsonValue<'_>) -> serde_json::Value {
    use jiter::JsonValue as J;
    use serde_json::Value as V;
    match value {
        J::Null => V::Null,
        J::Bool(b) => V::Bool(*b),
        J::Int(i) => V::from(*i),
        J::Float(f) => serde_json::Number::from_f64(*f).map_or(V::Null, V::Number),
        // Compared by value (`same_tree`), so the nearest double is the same number to the judge.
        J::BigInt(big) => big
            .to_string()
            .parse::<f64>()
            .ok()
            .and_then(serde_json::Number::from_f64)
            .map_or(V::Null, V::Number),
        J::Str(s) => V::String(s.to_string()),
        J::Array(items) => V::Array(items.iter().map(jiter_tree).collect()),
        J::Object(members) => V::Object(
            members
                .iter()
                .map(|(key, value)| (key.to_string(), jiter_tree(value)))
                .collect(),
        ),
    }
}

fn answer_tree(family: &str, input: &[u8]) -> Option<serde_json::Value> {
    // These timed adapters consume bytes. A text conversion here would
    // reject malformed UTF-8 before their own recovery can return a value.
    match family {
        "repair_json" => return tree_of(repair_json::repair(input).ok()?.as_bytes()),
        "jiter" => {
            return jiter::JsonValue::parse_with_config(
                input,
                false,
                jiter::PartialMode::TrailingStrings,
            )
            .ok()
            .map(|value| jiter_tree(&value));
        }
        "deser-incomplete" => {
            return deser_incomplete::from_json_slice::<serde_json::Value>(input).ok();
        }
        _ => {}
    }
    let text = std::str::from_utf8(input).ok()?;
    match family {
        "llm_json" => llm_json::loads(text, &llm_json::RepairOptions::default()).ok(),
        "jsonrepair-rs" => tree_of(jsonrepair_rs::jsonrepair(text).ok()?.as_bytes()),
        "safe-json-repair" => {
            let result = safe_json_repair::repair(text, &safe_json_repair::Options::default());
            result.ok.then_some(result.value)
        }
        "tryparse" => tryparse::parse::<serde_json::Value>(text).ok(),
        "json_partial" => {
            json_partial::jsonish::parse(text, json_partial::jsonish::ParseOptions::default())
                .ok()
                .map(|value| json_partial::jsonish::jsonish_to_serde(&value))
        }
        "vexy-json" => tree_of(vexy_json::parse(text).ok()?.to_string().as_bytes()),
        "serde_json_lenient" => serde_json_lenient::from_str::<serde_json::Value>(text).ok(),
        "partial-json-fixer" => tree_of(
            partial_json_fixer::fix_json_parse(text)
                .ok()?
                .to_string()
                .as_bytes(),
        ),
        _ => None,
    }
}

/// Floor prototype for a rare any-depth key search (`..content`, R-select). No key of that name
/// exists in any reading of the input, damaged or not, unless its bytes occur or a `\u` escape could
/// spell them, so the absent case needs two SIMD substring scans and no structure at all; only a
/// hit needs the structural check around it (not built here: the prototype measures the floor of
/// the absent and rare case, which is where `ours-search-rare` spends 349/B).
pub fn proto_search_rare(input: &[u8]) -> usize {
    let hits = memchr::memmem::find_iter(input, b"content").count();
    let escaped = memchr::memmem::find(input, b"\\u").is_some();
    // At least 1: every subject returns 0 only for a refusal (bench/AGENTS.md).
    hits + usize::from(escaped) + 1
}

/// Early-signal prototype for the selected-read floor design: one pass over 64-byte blocks yields the stage-1 facts a selected read needs for root
/// candidacy and for confirming hits (quotes not escaped, the in-string mask, structural bytes
/// outside strings), plus the label search. Built on `classify64` from the kernels crate in its
/// default safe tier, the tier the crate ships, so the figure is what callers would get. The
/// question it answers: does stage 1 plus label search fit about 3/B (the plan's early signal)?
pub fn proto_select_stage1(input: &[u8]) -> usize {
    use partial_json_repair_kernels::stage1_masks as classify64;
    const EVEN: u64 = 0x5555_5555_5555_5555;
    // Carried across blocks: whether the previous block ended on an unfinished backslash run that
    // escapes the next byte, and whether it ended inside a string (all ones) or outside (zero).
    let mut prev_escaped = 0u64;
    let mut in_string = 0u64;
    let mut structural = 0usize;
    let mut block = |bytes: &[u8; 64]| {
        let masks = classify64(bytes);
        // Escaped characters by odd backslash runs (simdjson `find_escaped`), branch-free.
        let backslash = masks.backslash & !prev_escaped;
        let follows = (backslash << 1) | prev_escaped;
        let odd_starts = backslash & !EVEN & !follows;
        let (even_seq, overflow) = odd_starts.overflowing_add(backslash);
        prev_escaped = u64::from(overflow);
        let escaped = (EVEN ^ (even_seq << 1)) & follows;
        let quotes = masks.quote & !escaped;
        // In-string mask: prefix XOR of the real quotes (six shifts; a carry-less multiply on
        // tiers that have one), flipped by the carried state.
        let mut inside = quotes;
        inside ^= inside << 1;
        inside ^= inside << 2;
        inside ^= inside << 4;
        inside ^= inside << 8;
        inside ^= inside << 16;
        inside ^= inside << 32;
        inside ^= in_string;
        in_string = 0u64.wrapping_sub(inside >> 63);
        structural += (masks.structural & !inside).count_ones() as usize;
    };
    let (blocks, rest) = input.as_chunks::<64>();
    for chunk in blocks {
        block(chunk);
    }
    if !rest.is_empty() {
        let mut padded = [b' '; 64];
        padded[..rest.len()].copy_from_slice(rest);
        block(&padded);
    }
    let hits = memchr::memmem::find_iter(input, b"content").count();
    let escaped = memchr::memmem::find(input, b"\\u").is_some();
    // At least 1: every subject returns 0 only for a refusal (bench/AGENTS.md).
    core::hint::black_box(structural) + hits + usize::from(escaped) + 1
}

/// Fused form of `proto_select_stage1` (R-select floor design, next lever): the label search rides
/// the stage-1 pass instead of two extra memmem passes. Every key starts at an opening quote,
/// which the in-string mask already marks (`quotes & inside`), so each opening quote costs one
/// 8-byte load compared with `content"` (the label plus its closing quote, exactly 8 bytes); a
/// `\u` that could spell a label is found from the backslash mask, which is rare in practice.
/// Measures whether one pass gets the whole search-rare job near the stage-1 cost alone.
pub fn proto_select_fused(input: &[u8]) -> usize {
    use partial_json_repair_kernels::stage1_masks_with;
    const EVEN: u64 = 0x5555_5555_5555_5555;
    let label = u64::from_le_bytes(*b"content\"");
    let mut prev_escaped = 0u64;
    let mut in_string = 0u64;
    let mut hits = 0usize;
    let mut unicode = false;
    let mut structural = 0usize;
    let mut base = 0usize;
    let mut run = |bytes: &[u8; 64], base: usize| {
        let (masks, first) = stage1_masks_with(bytes, b'c');
        let backslash = masks.backslash & !prev_escaped;
        let follows = (backslash << 1) | prev_escaped;
        let odd_starts = backslash & !EVEN & !follows;
        let (even_seq, overflow) = odd_starts.overflowing_add(backslash);
        prev_escaped = u64::from(overflow);
        let escaped = (EVEN ^ (even_seq << 1)) & follows;
        let quotes = masks.quote & !escaped;
        let mut inside = quotes;
        inside ^= inside << 1;
        inside ^= inside << 2;
        inside ^= inside << 4;
        inside ^= inside << 8;
        inside ^= inside << 16;
        inside ^= inside << 32;
        inside ^= in_string;
        in_string = 0u64.wrapping_sub(inside >> 63);
        structural += (masks.structural & !inside).count_ones() as usize;
        // An opening quote whose next byte is the label's first byte; a quote in the last lane
        // stays a candidate because its next byte is in the next block.
        let mut opening = quotes & inside & ((first >> 1) | (1 << 63));
        while opening != 0 {
            let at = base + opening.trailing_zeros() as usize + 1;
            opening &= opening - 1;
            if let Some(word) = input.get(at..at + 8) {
                hits += usize::from(u64::from_le_bytes(word.try_into().expect("8 bytes")) == label);
            }
        }
        let mut escapes = masks.backslash;
        while escapes != 0 {
            let at = base + escapes.trailing_zeros() as usize + 1;
            escapes &= escapes - 1;
            unicode |= input.get(at) == Some(&b'u');
        }
    };
    let (blocks, rest) = input.as_chunks::<64>();
    for chunk in blocks {
        run(chunk, base);
        base += 64;
    }
    if !rest.is_empty() {
        let mut padded = [b' '; 64];
        padded[..rest.len()].copy_from_slice(rest);
        run(&padded, base);
    }
    core::hint::black_box(structural) + hits + usize::from(unicode) + 1
}

/// Lazy floor probe for search-rare (`bench/floors.ts` "HOW A FLOOR IS DERIVED"): the minimal
/// information the answer depends on everywhere is string parity (quote and backslash) and label
/// candidates (the label's first byte); structure and validation are owed only in a root holding a
/// hit, and whether any root exists (`no-json-found`) is settled here by the first and last
/// non-whitespace bytes. Three NEON classes per 64-byte block, one pairwise-add reduction each.
#[cfg(target_arch = "aarch64")]
pub fn proto_search_lazy(input: &[u8]) -> usize {
    use core::arch::aarch64::{
        uint8x16_t, vandq_u8, vceqq_u8, vdupq_n_u8, vgetq_lane_u64, vld1q_u8, vpaddq_u8,
        vreinterpretq_u64_u8,
    };
    const EVEN: u64 = 0x5555_5555_5555_5555;
    const WEIGHTS: [u8; 16] = [1, 2, 4, 8, 16, 32, 64, 128, 1, 2, 4, 8, 16, 32, 64, 128];
    let label = u64::from_le_bytes(*b"content\"");
    let first = input.iter().position(|b| !b.is_ascii_whitespace());
    let last = input.iter().rposition(|b| !b.is_ascii_whitespace());
    let has_root = matches!(
        (first.map(|i| input[i]), last.map(|i| input[i])),
        (Some(b'{' | b'['), Some(b'}' | b']'))
    );
    // SAFETY: NEON is mandatory on aarch64; every load reads 16 bytes inside a 64-byte block.
    let block = |bytes: &[u8; 64]| -> (u64, u64, u64) {
        unsafe {
            let w = vld1q_u8(WEIGHTS.as_ptr());
            let v: [uint8x16_t; 4] = core::array::from_fn(|i| vld1q_u8(bytes.as_ptr().add(i * 16)));
            let reduce = |byte: u8| {
                let s = vdupq_n_u8(byte);
                let m = v.map(|x| vandq_u8(vceqq_u8(x, s), w));
                let a = vpaddq_u8(m[0], m[1]);
                let b = vpaddq_u8(m[2], m[3]);
                let c = vpaddq_u8(a, b);
                vgetq_lane_u64::<0>(vreinterpretq_u64_u8(vpaddq_u8(c, c)))
            };
            (reduce(b'"'), reduce(b'\\'), reduce(b'c'))
        }
    };
    let (mut escaped_in, mut in_string, mut hits) = (0u64, 0u64, 0usize);
    let mut run = |bytes: &[u8; 64], base: usize| {
        let (quote, backslash, first_byte) = block(bytes);
        let backslash = backslash & !escaped_in;
        let follows = (backslash << 1) | escaped_in;
        let odd_starts = backslash & !EVEN & !follows;
        let (even_seq, overflow) = odd_starts.overflowing_add(backslash);
        escaped_in = u64::from(overflow);
        let quotes = quote & !((EVEN ^ (even_seq << 1)) & follows);
        let mut inside = quotes;
        for shift in [1, 2, 4, 8, 16, 32] {
            inside ^= inside << shift;
        }
        inside ^= in_string;
        in_string = 0u64.wrapping_sub(inside >> 63);
        let mut opening = quotes & inside & ((first_byte >> 1) | (1 << 63));
        while opening != 0 {
            let at = base + opening.trailing_zeros() as usize + 1;
            opening &= opening - 1;
            if let Some(word) = input.get(at..at + 8) {
                hits += usize::from(u64::from_le_bytes(word.try_into().expect("8")) == label);
            }
        }
    };
    let (blocks, rest) = input.as_chunks::<64>();
    let mut base = 0;
    for chunk in blocks {
        run(chunk, base);
        base += 64;
    }
    if !rest.is_empty() {
        let mut padded = [b' '; 64];
        padded[..rest.len()].copy_from_slice(rest);
        run(&padded, base);
    }
    core::hint::black_box(has_root);
    hits + 1
}

/// Shared by `proto_descent` and `proto_resume`: digits read as they come, then Clinger's
/// fast path (at most 15 digits, power of ten within 22), else std.
const POW10: [f64; 23] = [
    1e0, 1e1, 1e2, 1e3, 1e4, 1e5, 1e6, 1e7, 1e8, 1e9, 1e10, 1e11, 1e12, 1e13, 1e14, 1e15, 1e16,
    1e17, 1e18, 1e19, 1e20, 1e21, 1e22,
];
#[inline(always)]
fn digits(input: &[u8], mut at: usize, mantissa: &mut u64) -> usize {
    while let Some(&b) = input.get(at) {
        let d = b.wrapping_sub(b'0');
        if d > 9 {
            break;
        }
        *mantissa = mantissa.wrapping_mul(10).wrapping_add(u64::from(d));
        at += 1;
    }
    at
}
#[inline(always)]
fn number(input: &[u8], start: usize) -> Option<(usize, u64)> {
    let negative = input.get(start) == Some(&b'-');
    let first = start + usize::from(negative);
    let mut mantissa: u64 = 0;
    let mut at = digits(input, first, &mut mantissa);
    let int_len = at - first;
    if int_len == 0 || (int_len > 1 && input[first] == b'0') {
        return None;
    }
    let mut count = int_len;
    let mut exp: i32 = 0;
    let mut float = false;
    if input.get(at) == Some(&b'.') {
        float = true;
        let frac = at + 1;
        at = digits(input, frac, &mut mantissa);
        if at == frac {
            return None;
        }
        count += at - frac;
        exp -= i32::try_from(at - frac).ok()?;
    }
    if matches!(input.get(at), Some(b'e' | b'E')) {
        float = true;
        at += 1;
        let minus = input.get(at) == Some(&b'-');
        at += usize::from(matches!(input.get(at), Some(b'+' | b'-')));
        let e = at;
        let mut value: u64 = 0;
        at = digits(input, e, &mut value);
        if at == e {
            return None;
        }
        let value = i32::try_from(value.min(100_000)).ok()?;
        exp += if minus { -value } else { value };
    }
    let bits = if !float && count <= 19 {
        mantissa
    } else if count <= 15 && (-22..=22).contains(&exp) {
        let m = mantissa as f64;
        let v = if exp < 0 {
            m / POW10[exp.unsigned_abs() as usize]
        } else {
            m * POW10[exp.unsigned_abs() as usize]
        };
        (if negative { -v } else { v }).to_bits()
    } else {
        let text = core::str::from_utf8(&input[start..at]).ok()?;
        text.parse::<f64>().ok()?.to_bits()
    };
    Some((at, bits))
}

/// [`proto_descent`]'s machine made resumable and fed in the bench's
/// chunk plan, with a view (tape length and depth) after every feed. The claim it tests: an
/// explicit-stack machine pauses at any byte for free, because its whole state is the stack, a
/// phase, the offset and, inside a string, how far the scan got; so a feed costs its bytes plus a
/// small constant, with no hand-over, replay or second reader. Per feed it does what the product's
/// tape route must: append the chunk, check its UTF-8 (a character split at the end waits), read
/// on, view. A number or literal cut by the chunk end is re-read from its start next feed (a few
/// bytes); a string is never re-read (`scanned`). Not done, priced elsewhere: recovery (U-damage),
/// escape decoding, items.
pub fn proto_resume(input: &[u8]) -> usize {
    resume_run::<false>(input)
}

/// [`proto_resume`] with the LLM-dirty repairs decided in the same
/// machine where their byte is met (`//` and `/* */` comments, unquoted and single-quoted keys,
/// single-quoted strings, raw line breaks and tabs in strings, trailing commas), with no snapshot
/// and no rollback. Compared with the inline-fix route (`dirty/32768` 51/B) and on clean rows,
/// where the repair arms must cost nothing.
pub fn proto_resume_dirty(input: &[u8]) -> usize {
    resume_run::<true>(input)
}

fn resume_run<const SWITCH: bool>(input: &[u8]) -> usize {
    let mut machine = Resume::default();
    let mut seen = 0;
    chunks(input, |chunk| {
        machine.feed_mode::<SWITCH>(chunk);
        seen += black_box((machine.nodes.len(), machine.open.len())).0;
    });
    // 0 (a refusal) unless the whole input was read: a machine that stopped early would price
    // less work than the job.
    let end = Resume::ws::<false>(&machine.text, machine.at);
    if machine.phase == Phase::Done && end == machine.text.len() {
        seen + 1
    } else {
        0
    }
}

#[derive(Clone, Copy, PartialEq, Eq, Default)]
enum Phase {
    /// A value starts here.
    #[default]
    Value,
    /// After a value: a comma or a closer.
    After,
    /// After `{`: a key or `}`.
    ObjectFirst,
    /// After `[`: a value or `]`.
    ArrayFirst,
    /// After a comma in an object: a key.
    Key,
    /// After a key: `:`.
    Colon,
    /// The root closed.
    Done,
    /// Refused: the product would hand over to recovery here (U-damage).
    Failed,
}

#[derive(Default)]
struct Resume {
    /// Switched to the repair mode (`feed_mode`).
    repair: bool,
    /// Where the current root starts and how many nodes came before it: the repair mode re-reads
    /// from there.
    root_start: usize,
    root_nodes: usize,
    invalid_utf8: bool,
    text: Vec<u8>,
    /// Bytes of a character split at the previous chunk's end, checked with the next chunk.
    split: usize,
    nodes: Vec<ResumeNode>,
    open: Vec<u32>,
    phase: Phase,
    at: usize,
    /// Inside a string: where the scan stopped (0 when no string is open), and its escape flag.
    scanned: usize,
    escaped: bool,
    /// A string held a raw control byte: the run fails there.
    bad: bool,
}

#[derive(Clone, Copy)]
#[expect(
    dead_code,
    reason = "written for `black_box` only: the probe prices the writes"
)]
struct ResumeNode {
    kind: u8,
    flag: u8,
    a: u32,
    b: u64,
}

/// Where a step of the run landed: a value starts at the offset, the feed ended (pause there in
/// that phase), or the input is refused.
enum Step {
    Value(usize),
    Pause(usize, Phase),
    Fail,
}

enum Scan {
    Closed(usize),
    More(usize),
    Bad,
}

impl Resume {
    /// One feed in the current mode. Clean input never leaves the clean mode, whose repair arms
    /// compile out, so it pays nothing for them; at the first byte the clean mode refuses, the
    /// root it is in is read again from its start in the repair mode (repairs inline, the fast
    /// layout when damage is common), which stays on. The re-read happens at most once per
    /// stream, so its cost is bounded by one root. Measured alternative: repairs in cold error
    /// arms cost clean rows 2.6-4.5% and raised `dirty` from 21.7 to 28.0/B.
    fn feed_mode<const SWITCH: bool>(&mut self, chunk: &[u8]) {
        if self.repair {
            self.feed::<true>(chunk);
            return;
        }
        self.feed::<false>(chunk);
        if SWITCH && self.phase == Phase::Failed && !self.invalid_utf8 {
            self.repair = true;
            self.nodes.truncate(self.root_nodes);
            self.open.clear();
            self.at = self.root_start;
            self.phase = Phase::Value;
            self.scanned = 0;
            self.bad = false;
            self.run::<true>();
        }
    }

    fn feed<const REPAIR: bool>(&mut self, chunk: &[u8]) {
        if self.phase == Phase::Failed {
            return;
        }
        let checked_from = self.text.len() - self.split;
        self.text.extend_from_slice(chunk);
        let check = &self.text[checked_from..];
        // As the product's tape route checks (`tape_route.rs` `reads`): ASCII first (nearly every
        // model token), the NEON check for longer chunks (on token-sized ones it cost cjk@tokens
        // 30%), std for short ones and to find a split end character.
        let fast = if check.is_ascii() {
            Ok(())
        } else if check.len() >= 64 {
            partial_json_repair_kernels::utf8_text(check)
                .map(|_| ())
                .ok_or(())
        } else {
            Err(())
        };
        self.split = match fast.or_else(|()| std::str::from_utf8(check).map(|_| ())) {
            Ok(()) => 0,
            Err(error) if error.error_len().is_none() => check.len() - error.valid_up_to(),
            Err(_) => {
                self.invalid_utf8 = true;
                self.phase = Phase::Failed;
                return;
            }
        };
        self.run::<REPAIR>();
    }

    #[inline(always)]
    fn ws<const REPAIR: bool>(text: &[u8], mut at: usize) -> usize {
        loop {
            while let Some(&b) = text.get(at) {
                if !matches!(b, b' ' | b'\n' | b'\r' | b'\t') {
                    break;
                }
                at += 1;
            }
            if !REPAIR || text.get(at) != Some(&b'/') {
                return at;
            }
            // A comment is whitespace; one not finished in what has arrived stops the skip at its
            // '/', and the caller pauses there.
            let skip = match text.get(at + 1) {
                Some(b'/') => text[at + 2..]
                    .iter()
                    .position(|&b| b == b'\n')
                    .map(|n| at + 3 + n),
                Some(b'*') => text[at + 2..]
                    .windows(2)
                    .position(|w| w == b"*/")
                    .map(|n| at + 4 + n),
                _ => None,
            };
            match skip {
                Some(next) => at = next,
                None => return at,
            }
        }
    }

    /// Scans a string body from `from` (just after the opening quote, or where the last feed
    /// stopped).
    #[inline(always)]
    fn scan<const REPAIR: bool>(&mut self, text: &[u8], mut at: usize, quote_byte: u8) -> Scan {
        let quote_lanes = u64::from(quote_byte) * 0x0101_0101_0101_0101;
        loop {
            while let Some(word) = text.get(at..at + 8) {
                let w = u64::from_le_bytes(word.try_into().expect("8"));
                let quote = (w ^ quote_lanes).wrapping_sub(0x0101_0101_0101_0101);
                let slash = (w ^ 0x5c5c_5c5c_5c5c_5c5c).wrapping_sub(0x0101_0101_0101_0101);
                let ctrl = w.wrapping_sub(0x2020_2020_2020_2020);
                let hit = (quote | slash | ctrl) & !w & 0x8080_8080_8080_8080;
                if hit != 0 {
                    at += (hit.trailing_zeros() / 8) as usize;
                    break;
                }
                at += 8;
            }
            match text.get(at) {
                None => return Scan::More(at),
                Some(&b) if b == quote_byte => return Scan::Closed(at),
                Some(b'\\') => {
                    if at + 1 >= text.len() {
                        return Scan::More(at);
                    }
                    self.escaped = true;
                    at += 2;
                }
                // A raw line break or tab is kept as text (the scanner's repair).
                Some(b'\n' | b'\r' | b'\t') if REPAIR => at += 1,
                Some(&b) if b < 0x20 => return Scan::Bad,
                Some(_) => at += 1,
            }
        }
    }

    /// A string whose opening quote is at `start`: its closing quote, or `None` when the feed
    /// ended inside it (progress kept in `scanned`) or it is malformed (`phase` set).
    #[inline(always)]
    fn string<const REPAIR: bool>(&mut self, text: &[u8], start: usize, kind: u8) -> Option<usize> {
        let from = if self.scanned == 0 {
            self.escaped = false;
            start + 1
        } else {
            self.scanned
        };
        match self.scan::<REPAIR>(text, from, text[start]) {
            Scan::Closed(end) => {
                self.scanned = 0;
                self.nodes.push(ResumeNode {
                    kind,
                    flag: u8::from(self.escaped),
                    a: start as u32,
                    b: end as u64,
                });
                Some(end)
            }
            Scan::More(at) => {
                self.scanned = at;
                None
            }
            Scan::Bad => {
                self.bad = true;
                None
            }
        }
    }

    fn run<const REPAIR: bool>(&mut self) {
        let (mut at_, mut phase) = (self.at, self.phase);
        // State in locals while running, stored once at the pause: through `self` every step
        // read and wrote it in memory (whole-input ladder 23.5/B against 16.1 for `proto_descent`).
        // The text leaves `self` for the run so helpers take a plain slice. Measured neutral
        // (whole-input ladder 18.9/B either way): reloads through `self` were not the cost.
        let text = core::mem::take(&mut self.text);
        self.run_flow::<REPAIR>(&text, &mut at_, &mut phase);
        self.text = text;
        self.at = at_;
        self.phase = phase;
    }

    /// A key from `at` through its colon: the first byte of its value, or where to pause.
    #[inline(always)]
    fn key_colon<const REPAIR: bool>(&mut self, text: &[u8], at: usize) -> Step {
        let at = Self::ws::<REPAIR>(text, at);
        match text.get(at) {
            None => return Step::Pause(at, Phase::Key),
            Some(b'"') => {}
            Some(b'\'') if REPAIR => {}
            Some(b'/') if REPAIR => return Step::Pause(at, Phase::Key),
            // A trailing comma whose closer arrived in a later feed: the value section hands the
            // closer to the after-value code, which closes.
            Some(b'}') if REPAIR => return Step::Value(at),
            Some(&b) if REPAIR && (b.is_ascii_alphabetic() || b == b'_' || b == b'$') => {
                // A bare key: its name runs to the first byte that cannot continue it.
                let end = text[at..]
                    .iter()
                    .position(|b| !(b.is_ascii_alphanumeric() || *b == b'_' || *b == b'$'))
                    .map_or(text.len(), |n| at + n);
                if end == text.len() {
                    return Step::Pause(at, Phase::Key);
                }
                self.nodes.push(ResumeNode {
                    kind: 3,
                    flag: 2,
                    a: at as u32,
                    b: end as u64,
                });
                return Self::colon::<REPAIR>(text, end);
            }
            Some(_) => return Step::Fail,
        }
        let Some(end) = self.string::<REPAIR>(text, at, 3) else {
            return if self.bad {
                Step::Fail
            } else {
                Step::Pause(at, Phase::Key)
            };
        };
        Self::colon::<REPAIR>(text, end + 1)
    }

    #[inline(always)]
    fn colon<const REPAIR: bool>(text: &[u8], at: usize) -> Step {
        let at = Self::ws::<REPAIR>(text, at);
        match text.get(at) {
            None => Step::Pause(at, Phase::Colon),
            Some(b':') => Step::Value(Self::ws::<REPAIR>(text, at + 1)),
            Some(b'/') if REPAIR => Step::Pause(at, Phase::Colon),
            Some(_) => Step::Fail,
        }
    }

    /// Closes the innermost container at the closer at `at`; whether that ended the root.
    #[inline(always)]
    fn close(&mut self) -> bool {
        let top = self.open.pop().expect("an open container") as usize;
        self.nodes[top].b = self.nodes.len() as u64;
        self.open.is_empty()
    }

    /// The run as `proto_descent` reads: control flow says where the reader is in the grammar,
    /// and the phase is read once on entry and written only where the run pauses. A loop that
    /// dispatched on a stored phase at every value (`match *phase`, the hottest line) read
    /// whole-input ladder at 21.4/B against the descent's 16.1.
    #[inline(always)]
    fn run_flow<const REPAIR: bool>(&mut self, text: &[u8], at_: &mut usize, phase: &mut Phase) {
        const OBJECT: u8 = 1;
        const STRING: u8 = 4;
        const NUMBER: u8 = 5;
        const LITERAL: u8 = 6;
        macro_rules! pause {
            ($at:expr, $phase:expr) => {{
                *at_ = $at;
                *phase = $phase;
                return;
            }};
        }
        macro_rules! step {
            ($step:expr) => {
                match $step {
                    Step::Value(at) => at,
                    Step::Pause(at, p) => pause!(at, p),
                    Step::Fail => pause!(*at_, Phase::Failed),
                }
            };
        }
        let mut at = *at_;
        // Entry: finish the step the last feed paused in, landing at a value or after one.
        let mut after = match *phase {
            Phase::Failed => return,
            Phase::After => true,
            Phase::Value | Phase::Done => {
                at = Self::ws::<REPAIR>(text, at);
                false
            }
            Phase::Key => {
                at = step!(self.key_colon::<REPAIR>(text, at));
                false
            }
            Phase::Colon => {
                at = step!(Self::colon::<REPAIR>(text, at));
                false
            }
            Phase::ObjectFirst | Phase::ArrayFirst => {
                let first = *phase;
                at = Self::ws::<REPAIR>(text, at);
                let Some(&byte) = text.get(at) else {
                    pause!(at, first)
                };
                if byte
                    == if first == Phase::ObjectFirst {
                        b'}'
                    } else {
                        b']'
                    }
                {
                    at += 1;
                    if self.close() {
                        at = Self::ws::<REPAIR>(text, at);
                        if at == text.len() {
                            pause!(at, Phase::Done);
                        }
                        false
                    } else {
                        true
                    }
                } else if first == Phase::ObjectFirst {
                    at = step!(self.key_colon::<REPAIR>(text, at));
                    false
                } else {
                    false
                }
            }
        };
        loop {
            // Every path here hands over a position already past whitespace (`colon`, the
            // opener and comma arms, the entry): a second skip per value was the hottest line.
            if !after {
                let Some(&byte) = text.get(at) else {
                    pause!(at, Phase::Value)
                };
                if REPAIR && byte == b'/' {
                    pause!(at, Phase::Value);
                }
                if REPAIR && (byte == b']' || byte == b'}') {
                    // After a trailing comma split from its closer: the closer closes.
                    after = true;
                    continue;
                }
                match byte {
                    b'"' | b'\'' if byte == b'"' || REPAIR => {
                        let Some(end) = self.string::<REPAIR>(text, at, STRING) else {
                            pause!(
                                at,
                                if self.bad {
                                    Phase::Failed
                                } else {
                                    Phase::Value
                                }
                            )
                        };
                        at = end + 1;
                    }
                    b'{' | b'[' => {
                        let object = byte == b'{';
                        self.open.push(self.nodes.len() as u32);
                        self.nodes.push(ResumeNode {
                            kind: if object { OBJECT } else { 2 },
                            flag: 0,
                            a: at as u32,
                            b: 0,
                        });
                        let first = Self::ws::<REPAIR>(text, at + 1);
                        let Some(&next) = text.get(first) else {
                            pause!(
                                first,
                                if object {
                                    Phase::ObjectFirst
                                } else {
                                    Phase::ArrayFirst
                                }
                            )
                        };
                        if next == byte + 2 {
                            at = first + 1;
                            self.close();
                        } else {
                            at = if object {
                                step!(self.key_colon::<REPAIR>(text, first))
                            } else {
                                first
                            };
                            continue;
                        }
                    }
                    b't' | b'f' | b'n' => {
                        let word: &[u8] = match byte {
                            b't' => b"true",
                            b'f' => b"false",
                            _ => b"null",
                        };
                        let have = &text[at..(at + word.len()).min(text.len())];
                        if have != word {
                            if have.len() < word.len() && word.starts_with(have) {
                                pause!(at, Phase::Value);
                            }
                            pause!(at, Phase::Failed);
                        }
                        self.nodes.push(ResumeNode {
                            kind: LITERAL,
                            flag: byte,
                            a: at as u32,
                            b: 0,
                        });
                        at += word.len();
                    }
                    _ => {
                        let parsed = number(text, at).filter(|&(end, _)| end < text.len());
                        let Some((end, bits)) = parsed else {
                            let tail = &text[at..];
                            if tail.iter().all(|b| {
                                matches!(b, b'0'..=b'9' | b'.' | b'e' | b'E' | b'+' | b'-')
                            }) {
                                pause!(at, Phase::Value);
                            }
                            pause!(at, Phase::Failed);
                        };
                        self.nodes.push(ResumeNode {
                            kind: NUMBER,
                            flag: 0,
                            a: at as u32,
                            b: bits,
                        });
                        at = end;
                    }
                }
                if self.open.is_empty() {
                    // A root ended: another may follow (JSON Lines, concatenated values).
                    at = Self::ws::<REPAIR>(text, at);
                    if at == text.len() {
                        pause!(at, Phase::Done);
                    }
                    self.root_start = at;
                    self.root_nodes = self.nodes.len();
                    continue;
                }
            }
            after = false;
            // After a value: separators and closers until the next value starts.
            loop {
                at = Self::ws::<REPAIR>(text, at);
                let Some(&byte) = text.get(at) else {
                    pause!(at, Phase::After)
                };
                let top = *self.open.last().expect("an open container") as usize;
                let object = self.nodes[top].kind == OBJECT;
                match byte {
                    b',' => {
                        let next = Self::ws::<REPAIR>(text, at + 1);
                        let closer = if object { b'}' } else { b']' };
                        if REPAIR && text.get(next) == Some(&closer) {
                            // A trailing comma: the closer after it closes, as if it were absent.
                            at = next;
                        } else {
                            at = if object {
                                step!(self.key_colon::<REPAIR>(text, next))
                            } else {
                                next
                            };
                            break;
                        }
                    }
                    b'}' if object => {}
                    b']' if !object => {}
                    b'/' if REPAIR => pause!(at, Phase::After),
                    _ => pause!(at, Phase::Failed),
                }
                at += 1;
                if self.close() {
                    at = Self::ws::<REPAIR>(text, at);
                    if at == text.len() {
                        pause!(at, Phase::Done);
                    }
                    self.root_start = at;
                    self.root_nodes = self.nodes.len();
                    break;
                }
            }
        }
    }
}

/// Premise probe for the whole-parse rival mechanism, sonic-rs's mechanism (direct descent:
/// dispatch on a value's first byte, read the whole token in place, push one 16-byte node, record
/// a container's child span at its close) plus the work our answer adds that changes its cost:
/// the whole input UTF-8 checked, every grammar error refused (the product hands over to the
/// scanner there), numbers converted (Clinger fast path, else std), control bytes in strings
/// refused and escapes flagged. No recursion: an explicit stack of open container node indices.
/// Not done, each priced separately: escape decoding (flagged only), duplicate keys, exact spans.
/// `POST` writes each container behind its members instead: values go on a member stack, and a
/// container's close copies its members into the nodes and pushes its own node after them, so the gap
/// between the two subjects prices that layout alone.
pub fn proto_descent<const POST: bool>(input: &[u8]) -> usize {
    #[derive(Clone, Copy)]
    #[expect(
        dead_code,
        reason = "written for `black_box` only: the probe prices the writes"
    )]
    struct Node {
        kind: u8,
        flag: u8,
        a: u32,
        b: u64,
    }
    const OBJECT: u8 = 1;
    const ARRAY: u8 = 2;
    const KEY: u8 = 3;
    const STRING: u8 = 4;
    const NUMBER: u8 = 5;
    const LITERAL: u8 = 6;
    #[inline(always)]
    fn ws(input: &[u8], mut at: usize) -> usize {
        while let Some(&b) = input.get(at) {
            if !matches!(b, b' ' | b'\n' | b'\r' | b'\t') {
                break;
            }
            at += 1;
        }
        at
    }
    /// The closing quote's index and whether an escape occurred; None on a control byte or no
    /// close.
    #[inline(always)]
    fn string(input: &[u8], mut at: usize) -> Option<(usize, bool)> {
        let mut escaped = false;
        loop {
            while let Some(word) = input.get(at..at + 8) {
                let w = u64::from_le_bytes(word.try_into().expect("8"));
                let quote = (w ^ 0x2222_2222_2222_2222).wrapping_sub(0x0101_0101_0101_0101);
                let slash = (w ^ 0x5c5c_5c5c_5c5c_5c5c).wrapping_sub(0x0101_0101_0101_0101);
                let ctrl = w.wrapping_sub(0x2020_2020_2020_2020);
                let hit = (quote | slash | ctrl) & !w & 0x8080_8080_8080_8080;
                if hit != 0 {
                    at += (hit.trailing_zeros() / 8) as usize;
                    break;
                }
                at += 8;
            }
            match *input.get(at)? {
                b'"' => return Some((at, escaped)),
                b'\\' => {
                    escaped = true;
                    at += 2;
                }
                b if b < 0x20 => return None,
                _ => at += 1,
            }
        }
    }
    /// A key at `at` through its colon; returns the first byte of its value.
    #[inline(always)]
    fn key(input: &[u8], at: usize, nodes: &mut Vec<Node>) -> Option<usize> {
        if input.get(at) != Some(&b'"') {
            return None;
        }
        let (end, escaped) = string(input, at + 1)?;
        nodes.push(Node {
            kind: KEY,
            flag: u8::from(escaped),
            a: at as u32,
            b: end as u64,
        });
        let at = ws(input, end + 1);
        (input.get(at) == Some(&b':')).then(|| ws(input, at + 1))
    }
    let Some(text) = partial_json_repair_kernels::utf8_text(input) else {
        return 0;
    };
    let input = text.as_bytes();
    let mut nodes: Vec<Node> = Vec::with_capacity(input.len() / 6 + 4);
    // `POST`: members of every open container; pre-order writes straight into `nodes`.
    let mut stack: Vec<Node> = Vec::new();
    // Pre-order: the container's node index; `POST`: its first member on `stack`.
    let mut open: Vec<(u32, u8)> = Vec::new();
    let mut at = ws(input, 0);
    'value: loop {
        let out = if POST { &mut stack } else { &mut nodes };
        let Some(&first) = input.get(at) else {
            return 0;
        };
        match first {
            b'"' => {
                let Some((end, escaped)) = string(input, at + 1) else {
                    return 0;
                };
                out.push(Node {
                    kind: STRING,
                    flag: u8::from(escaped),
                    a: at as u32,
                    b: end as u64,
                });
                at = end + 1;
            }
            b'{' | b'[' => {
                let kind = if first == b'{' { OBJECT } else { ARRAY };
                let index = out.len() as u32;
                if !POST {
                    out.push(Node {
                        kind,
                        flag: 0,
                        a: at as u32,
                        b: 0,
                    });
                }
                at = ws(input, at + 1);
                if input.get(at) == Some(&(first + 2)) {
                    if POST {
                        let node = Node {
                            kind,
                            flag: 0,
                            a: nodes.len() as u32,
                            b: 0,
                        };
                        nodes.push(node);
                        stack.push(node);
                    } else {
                        nodes[index as usize].b = nodes.len() as u64;
                    }
                    at += 1;
                } else {
                    open.push((index, kind));
                    if kind == OBJECT {
                        let Some(next) = key(input, at, out) else {
                            return 0;
                        };
                        at = next;
                    }
                    continue 'value;
                }
            }
            b't' | b'f' | b'n' => {
                let word: &[u8] = match first {
                    b't' => b"true",
                    b'f' => b"false",
                    _ => b"null",
                };
                if input.get(at..at + word.len()) != Some(word) {
                    return 0;
                }
                out.push(Node {
                    kind: LITERAL,
                    flag: first,
                    a: at as u32,
                    b: 0,
                });
                at += word.len();
            }
            _ => {
                let Some((end, bits)) = number(input, at) else {
                    return 0;
                };
                out.push(Node {
                    kind: NUMBER,
                    flag: 0,
                    a: at as u32,
                    b: bits,
                });
                at = end;
            }
        }
        loop {
            at = ws(input, at);
            let Some(&(top, kind)) = open.last() else {
                return if at == input.len() {
                    1 + core::hint::black_box(&nodes).len() + core::hint::black_box(&stack).len()
                } else {
                    0
                };
            };
            match input.get(at) {
                Some(b',') => {
                    at = ws(input, at + 1);
                    if kind == OBJECT {
                        let Some(next) = key(input, at, if POST { &mut stack } else { &mut nodes })
                        else {
                            return 0;
                        };
                        at = next;
                    }
                    continue 'value;
                }
                Some(b'}') if kind == OBJECT => {}
                Some(b']') if kind == ARRAY => {}
                _ => return 0,
            }
            if POST {
                let first = nodes.len();
                nodes.extend_from_slice(&stack[top as usize..]);
                let count = stack.len() - top as usize;
                stack.truncate(top as usize);
                let node = Node {
                    kind,
                    flag: 0,
                    a: first as u32,
                    b: count as u64,
                };
                nodes.push(node);
                stack.push(node);
            } else {
                nodes[top as usize].b = nodes.len() as u64;
            }
            open.pop();
            at += 1;
        }
    }
}

/// Premise probe for a generated tape emitter: `proto_validate::<1>` plus writing the
/// tape's nodes (container with its end, key, string, number or literal span), so the count
/// minus `proto-validate`'s on the same row is what node writing adds per node. The question it
/// answers: is the tape's clean cost the automaton (then T-emit builds this shape) or the node
/// write itself (then the node layout changes first). Nodes are 12 bytes like the tape's `Node`;
/// a string is written at its closing quote; no recovery, no escapes decoded, no view. `NODES`
/// false keeps every event (closing quotes included) and drops only the stores, splitting the
/// stores from the extra events.
pub fn proto_emit<const NODES: bool, const MIN: u8>(input: &[u8]) -> usize {
    use partial_json_repair_kernels::stage1_masks_with;
    const EVEN: u64 = 0x5555_5555_5555_5555;
    #[derive(Clone, Copy)]
    #[expect(
        dead_code,
        reason = "written for `black_box` only: the probe prices the writes"
    )]
    struct Node {
        kind: u8,
        escaped: u8,
        a: u32,
        b: u32,
    }
    const fn sym(byte: u8) -> u8 {
        match byte {
            b'{' => 0,
            b'[' => 1,
            b'}' => 2,
            b']' => 3,
            b':' => 4,
            b',' => 5,
            b'"' => 6,
            _ => 7,
        }
    }
    const SYM: [u8; 256] = {
        let mut t = [7u8; 256];
        let mut i = 0;
        while i < 256 {
            t[i] = sym(i as u8);
            i += 1;
        }
        t
    };
    const E: u8 = 9;
    const PUSH: u8 = 16;
    const POP: u8 = 32;
    #[rustfmt::skip]
    const T: [[u8; 8]; 10] = [
        [1 | PUSH, 6 | PUSH, E,   E,   E, E, E, E],
        [E,        E,        POP, E,   E, E, 3, E],
        [E,        E,        E,   E,   E, E, 3, E],
        [E,        E,        E,   E,   4, E, E, E],
        [1 | PUSH, 6 | PUSH, E,   E,   E, E, 5, 5],
        [E,        E,        POP, E,   E, 2, E, E],
        [1 | PUSH, 6 | PUSH, E,   POP, E, E, 8, 8],
        [1 | PUSH, 6 | PUSH, E,   E,   E, E, 8, 8],
        [E,        E,        E,   POP, E, 7, E, E],
        [E,        E,        E,   E,   E, E, E, E],
    ];
    const RET: [u8; 10] = [0, E, E, E, 5, E, 8, 8, E, E];
    // One node per input byte at most (`[[[[`), so this capacity is never exceeded.
    let mut nodes: Vec<Node> = Vec::with_capacity(input.len() + 16);
    // `MIN` 4 stores through a raw cursor with no capacity test, pricing `Vec::push` against the
    // floor's plain store (T-emit-premise factor b).
    let put = |nodes: &mut Vec<Node>, node: Node| {
        if MIN == 4 {
            let n = nodes.len();
            // SAFETY: capacity is input length plus 16 and at most one node is written per byte.
            unsafe {
                nodes.as_mut_ptr().add(n).write(node);
                nodes.set_len(n + 1);
            }
        } else {
            nodes.push(node);
        }
    };
    let (mut prev_escaped, mut in_string, mut carry) = (0u64, 0u64, 0u64);
    let (mut state, mut bad) = (0u8, false);
    // Return state and the container's node index per level.
    let mut stack = [(0u8, 0u32); 4096];
    let mut depth = 0usize;
    let mut counted = 0usize;
    // The open string's first byte and whether it is a key, while one is open.
    let (mut str_start, mut str_key, mut str_esc) = (0u32, false, false);
    let mut run = |bytes: &[u8; 64], base: usize| {
        // `MIN` 5, first tier (T-emit-premise factor c): a block that starts inside a string and
        // holds no quote and no control byte stays string body whatever its escapes (half of
        // transcript's blocks hold a backslash, 6% a quote), so it needs no other class. Only a
        // backslash run at the block's end carries into the next block: odd length escapes its
        // first byte. A fold with no early exit vectorises the test.
        if MIN == 5 && in_string != 0 {
            let stops = bytes
                .iter()
                .fold(false, |any, &b| any | (b == b'"') | (b < 0x20));
            if !stops {
                let run = bytes.iter().rev().take_while(|&&b| b == b'\\').count();
                if run < 64 {
                    // A run that starts after an escaped byte still pairs from its own start.
                    prev_escaped = u64::from(run % 2 == 1);
                    return;
                }
            }
        }
        let (masks, _) = stage1_masks_with(bytes, b'c');
        let backslash = masks.backslash & !prev_escaped;
        let follows = (backslash << 1) | prev_escaped;
        let odd_starts = backslash & !EVEN & !follows;
        let (even_seq, overflow) = odd_starts.overflowing_add(backslash);
        prev_escaped = u64::from(overflow);
        let escaped = (EVEN ^ (even_seq << 1)) & follows;
        let quotes = masks.quote & !escaped;
        let mut inside = quotes;
        for shift in [1, 2, 4, 8, 16, 32] {
            inside ^= inside << shift;
        }
        inside ^= in_string;
        in_string = 0u64.wrapping_sub(inside >> 63);
        bad |= masks.control & (inside | !masks.space) != 0;
        str_esc |= masks.backslash & inside != 0;
        let token = !inside & !masks.space & !masks.structural & !quotes;
        let starts = token & !((token << 1) | carry);
        carry = token >> 63;
        let mut events = (masks.structural & !inside) | quotes | starts;
        counted += events.count_ones() as usize;
        if MIN == 3 {
            // simdjson-style flattening: positions written eight at a time with no branch per
            // bit, then one table step per stored position. Against `-min` (same table step over
            // the bitmask walk) this prices the per-event iteration alone.
            let count = events.count_ones() as usize;
            let mut at = [0u8; 72];
            let mut written = 0;
            while written < count {
                for slot in &mut at[written..written + 8] {
                    *slot = events.trailing_zeros() as u8;
                    events &= events.wrapping_sub(1);
                }
                written += 8;
            }
            for &bit in &at[..count] {
                let byte = bytes[usize::from(bit) & 63];
                state = T[usize::from(state)][usize::from(SYM[usize::from(byte)])] & 15;
            }
            return;
        }
        while events != 0 {
            let bit = events.trailing_zeros();
            events &= events - 1;
            let at = base + bit as usize;
            let byte = bytes[bit as usize & 63];
            if byte == b'"' && inside & (1 << bit) == 0 {
                // A closing quote: write the string or key.
                if NODES {
                    put(
                        &mut nodes,
                        Node {
                            kind: if str_key { 3 } else { 4 },
                            escaped: u8::from(str_esc),
                            a: str_start,
                            b: at as u32,
                        },
                    );
                }
                continue;
            }
            if MIN == 2 || MIN == 5 {
                state = state.wrapping_add(byte);
                continue;
            }
            if MIN == 1 {
                // Only the table step: the irreducible per-event automaton cost.
                state = T[usize::from(state)][usize::from(SYM[usize::from(byte)])] & 15;
                continue;
            }
            let opening_key = byte == b'"' && matches!(state, 1 | 2);
            let e = T[usize::from(state)][usize::from(SYM[usize::from(byte)])];
            state = if e & PUSH != 0 {
                stack[depth & 4095] = (RET[usize::from(state)], nodes.len() as u32);
                depth += 1;
                if NODES {
                    put(
                        &mut nodes,
                        Node {
                            kind: if byte == b'{' { 1 } else { 2 },
                            escaped: 0,
                            a: at as u32,
                            b: u32::MAX,
                        },
                    );
                }
                e & 15
            } else if e & POP != 0 {
                bad |= depth == 0;
                depth = depth.wrapping_sub(1);
                let (ret, open) = stack[depth & 4095];
                let end = nodes.len() as u32;
                if NODES && let Some(node) = nodes.get_mut(open as usize) {
                    node.b = end;
                }
                ret
            } else {
                e
            };
            if byte == b'"' {
                str_start = at as u32 + 1;
                str_key = opening_key;
                str_esc = false;
            } else if starts & (1 << bit) != 0 {
                let len = (!(token >> bit)).trailing_zeros() as usize;
                let end = if bit as usize + len < 64 {
                    at + len
                } else {
                    input[at..]
                        .iter()
                        .position(|&b| {
                            matches!(b, b' ' | b'\t' | b'\n' | b'\r' | b',' | b']' | b'}' | b':')
                                || b < 0x20
                        })
                        .map_or(input.len(), |n| at + n)
                };
                let word = &input[at..end.min(input.len())];
                bad |= !bare_clean_probe(word);
                if NODES {
                    put(
                        &mut nodes,
                        Node {
                            kind: 5 + (word.first().copied().unwrap_or(0) >> 5),
                            escaped: 0,
                            a: at as u32,
                            b: end as u32,
                        },
                    );
                }
            }
        }
    };
    let (blocks, rest) = input.as_chunks::<64>();
    let mut base = 0;
    for chunk in blocks {
        run(chunk, base);
        base += 64;
    }
    if !rest.is_empty() {
        let mut padded = [b' '; 64];
        padded[..rest.len()].copy_from_slice(rest);
        run(&padded, base);
    }
    core::hint::black_box(&nodes);
    core::hint::black_box(bad);
    core::hint::black_box(state);
    if MIN > 0 {
        counted + 1
    } else {
        nodes.len() + 1
    }
}

/// Floor probe for the exact search-rare answer WITH grammar validation (`bench/floors.ts`): the
/// fused pass of `proto_select_fused` plus everything a clean verdict needs, because failure items
/// are output: control bytes from the masks, escapes, every scalar token's grammar (`TOKENS` 1; 0
/// skips it, so the pair of subjects splits the token cost out), and a
/// table-driven grammar automaton over events (structural bytes, opening quotes, token starts) whose
/// bracket stack holds the state to return to. The question: what does validation add per event
/// over classification alone (`proto-select-fused`, same kernel tier), so the floor of the exact
/// answer is a measured figure rather than classification alone.
pub fn proto_validate<const TOKENS: u8>(input: &[u8]) -> usize {
    use partial_json_repair_kernels::stage1_masks_with;
    const EVEN: u64 = 0x5555_5555_5555_5555;
    // Symbols: { [ } ] : , string token.
    const fn sym(byte: u8) -> u8 {
        match byte {
            b'{' => 0,
            b'[' => 1,
            b'}' => 2,
            b']' => 3,
            b':' => 4,
            b',' => 5,
            b'"' => 6,
            _ => 7,
        }
    }
    const SYM: [u8; 256] = {
        let mut t = [7u8; 256];
        let mut i = 0;
        while i < 256 {
            t[i] = sym(i as u8);
            i += 1;
        }
        t
    };
    // States: 0 between roots, 1 object expects key or `}`, 2 object expects key, 3 object expects
    // `:`, 4 object expects value, 5 object expects `,` or `}`, 6 array expects value or `]`, 7 array
    // expects value, 8 array expects `,` or `]`, 9 error (absorbing). Entry: next | 16 push | 32 pop.
    const E: u8 = 9;
    const PUSH: u8 = 16;
    const POP: u8 = 32;
    #[rustfmt::skip]
    const T: [[u8; 8]; 10] = [
        //  {          [          }    ]    :  ,  str tok
        [1 | PUSH, 6 | PUSH, E,   E,   E, E, E, E], // 0 roots
        [E,        E,        POP, E,   E, E, 3, E], // 1 key or }
        [E,        E,        E,   E,   E, E, 3, E], // 2 key
        [E,        E,        E,   E,   4, E, E, E], // 3 colon
        [1 | PUSH, 6 | PUSH, E,   E,   E, E, 5, 5], // 4 value
        [E,        E,        POP, E,   E, 2, E, E], // 5 , or }
        [1 | PUSH, 6 | PUSH, E,   POP, E, E, 8, 8], // 6 value or ]
        [1 | PUSH, 6 | PUSH, E,   E,   E, E, 8, 8], // 7 value
        [E,        E,        E,   POP, E, 7, E, E], // 8 , or ]
        [E,        E,        E,   E,   E, E, E, E], // 9 error
    ];
    // The state a finished child value returns its parent to.
    const RET: [u8; 10] = [0, E, E, E, 5, E, 8, 8, E, E];
    let label = u64::from_le_bytes(*b"content\"");
    let (mut prev_escaped, mut in_string, mut carry) = (0u64, 0u64, 0u64);
    let (mut hits, mut state, mut bad) = (0usize, 0u8, false);
    // Fixed array indexed by a masked depth: no capacity check or bounds branch per push or pop
    // (depth past 4096 would wrap; the probe's inputs stay far below it).
    let mut stack = [0u8; 4096];
    let mut depth = 0usize;
    let mut run = |bytes: &[u8; 64], base: usize| {
        let (masks, first) = stage1_masks_with(bytes, b'c');
        let backslash = masks.backslash & !prev_escaped;
        let follows = (backslash << 1) | prev_escaped;
        let odd_starts = backslash & !EVEN & !follows;
        let (even_seq, overflow) = odd_starts.overflowing_add(backslash);
        prev_escaped = u64::from(overflow);
        let escaped = (EVEN ^ (even_seq << 1)) & follows;
        let quotes = masks.quote & !escaped;
        let mut inside = quotes;
        for shift in [1, 2, 4, 8, 16, 32] {
            inside ^= inside << shift;
        }
        inside ^= in_string;
        in_string = 0u64.wrapping_sub(inside >> 63);
        bad |= masks.control & (inside | !masks.space) != 0;
        let token = !inside & !masks.space & !masks.structural & !quotes;
        let starts = token & !((token << 1) | carry);
        carry = token >> 63;
        let opening = quotes & inside;
        let mut events = (masks.structural & !inside) | opening | starts;
        while events != 0 {
            let bit = events.trailing_zeros();
            events &= events - 1;
            let at = base + bit as usize;
            let byte = bytes[bit as usize & 63];
            let e = T[usize::from(state)][usize::from(SYM[usize::from(byte)])];
            state = if e & PUSH != 0 {
                stack[depth & 4095] = RET[usize::from(state)];
                depth += 1;
                e & 15
            } else if e & POP != 0 {
                // An empty stack is damage; `depth` then wraps and the error state absorbs.
                bad |= depth == 0;
                depth = depth.wrapping_sub(1);
                stack[depth & 4095]
            } else {
                e
            };
            if TOKENS == 1 && starts & (1 << bit) != 0 {
                // The run's end from the token mask; only a run reaching the block edge reads bytes.
                let len = (!(token >> bit)).trailing_zeros() as usize;
                let end = if bit as usize + len < 64 {
                    at + len
                } else {
                    input[at..]
                        .iter()
                        .position(|&b| {
                            matches!(
                                b,
                                b' ' | b'\t'
                                    | b'\n'
                                    | b'\r'
                                    | b','
                                    | b']'
                                    | b'}'
                                    | b':'
                                    | b'"'
                                    | b'{'
                                    | b'['
                            ) || b < 0x20
                        })
                        .map_or(input.len(), |n| at + n)
                };
                let word = &input[at..end.min(input.len())];
                // A byte-class DFA here measured the same (22.43/B), and finding the slice alone
                // cost 2.2/B of the 4.2/B tokens add: the check is about 8.7 instructions per
                // token byte, the extent search about 46 per token (`bench/floors.ts`).
                bad |= !bare_clean_probe(word);
            }
        }
        let mut cand = opening & ((first >> 1) | (1 << 63));
        while cand != 0 {
            let at = base + cand.trailing_zeros() as usize + 1;
            cand &= cand - 1;
            if let Some(word) = input.get(at..at + 8) {
                hits += usize::from(u64::from_le_bytes(word.try_into().expect("8")) == label);
            }
        }
        let mut escapes = escaped & inside;
        while escapes != 0 {
            let at = base + escapes.trailing_zeros() as usize;
            escapes &= escapes - 1;
            bad |= match input.get(at) {
                Some(b'"' | b'\\' | b'/' | b'b' | b'f' | b'n' | b'r' | b't') => false,
                Some(b'u') => !input
                    .get(at + 1..at + 5)
                    .is_some_and(|h| h.iter().all(u8::is_ascii_hexdigit)),
                _ => true,
            };
        }
    };
    let (blocks, rest) = input.as_chunks::<64>();
    let mut base = 0;
    for chunk in blocks {
        run(chunk, base);
        base += 64;
    }
    if !rest.is_empty() {
        let mut padded = [b' '; 64];
        padded[..rest.len()].copy_from_slice(rest);
        run(&padded, base);
    }
    let clean = !bad && state == 0 && in_string == 0;
    // At least 1 on a clean input (bench/AGENTS.md); 0 marks a verdict of damage.
    if clean { hits + 1 } else { 0 }
}

/// Research probe "mask grammar": validates strict JSON (container roots,
/// whitespace between them) per 64-byte block with bitmask equations instead of a per-event
/// automaton. Every adjacency rule is "the next non-space byte after class X lies in set Y", found
/// by carry propagation through the whitespace mask (`next`); the object/array/root context of each
/// position comes from a scalar walk over BRACKETS only (16% of ladder's events), turned into masks
/// by prefix XOR; number spelling is mask rules inside number runs; literals and escapes stay
/// scalar. Class masks come from a per-byte table loop (`EQUATIONS = false` measures that loop
/// alone), so the delta between the two subjects is the cost of the equations. Returns 0 for
/// damage, else 1.
pub fn proto_mask_grammar<const EQUATIONS: bool>(input: &[u8]) -> usize {
    const EVEN: u64 = 0x5555_5555_5555_5555;
    // Class bits per byte.
    const OB: u16 = 1;
    const OS: u16 = 2;
    const CB: u16 = 4;
    const CS: u16 = 8;
    const COLON: u16 = 16;
    const COMMA: u16 = 32;
    const QUOTE: u16 = 64;
    const BSL: u16 = 128;
    const SPACE: u16 = 256;
    const CTL: u16 = 512;
    const DIGIT: u16 = 1024;
    const MINUS: u16 = 2048;
    const PLUS: u16 = 4096;
    const DOT: u16 = 8192;
    const EXP: u16 = 16384;
    const ZERO: u16 = 32768;
    const CLASS: [u16; 256] = {
        let mut t = [0u16; 256];
        let mut i = 0;
        while i < 0x20 {
            t[i] = CTL;
            i += 1;
        }
        t[b' ' as usize] = SPACE;
        t[b'\t' as usize] |= SPACE;
        t[b'\n' as usize] |= SPACE;
        t[b'\r' as usize] |= SPACE;
        t[b'{' as usize] = OB;
        t[b'[' as usize] = OS;
        t[b'}' as usize] = CB;
        t[b']' as usize] = CS;
        t[b':' as usize] = COLON;
        t[b',' as usize] = COMMA;
        t[b'"' as usize] = QUOTE;
        t[b'\\' as usize] = BSL;
        let mut d = b'0';
        while d <= b'9' {
            t[d as usize] = DIGIT;
            d += 1;
        }
        t[b'0' as usize] |= ZERO;
        t[b'-' as usize] = MINUS;
        t[b'+' as usize] = PLUS;
        t[b'.' as usize] = DOT;
        t[b'e' as usize] = EXP;
        t[b'E' as usize] = EXP;
        t
    };
    /// The first byte outside `run` after each bit of `x`: carry propagation through `run` from
    /// the byte after `x`. `carry` holds a search that reached the previous block's end (bit 63 of
    /// `x`, or a run through bit 63) and starts it again at bit 0.
    fn skip(x: u64, run: u64, carry: &mut u64) -> u64 {
        let t = (x << 1) | *carry;
        let (sum, over) = (t & run).overflowing_add(run);
        *carry = (x >> 63) | u64::from(over);
        (sum & !run) | (t & !run)
    }
    fn prefix_xor(mut m: u64) -> u64 {
        for shift in [1, 2, 4, 8, 16, 32] {
            m ^= m << shift;
        }
        m
    }
    // Carried state.
    let (mut prev_escaped, mut in_string) = (0u64, 0u64);
    let mut bad = false;
    let mut planes_sink = 0u64;
    // Context: 0 root, 1 object, 2 array; stack of open container kinds.
    let mut stack: Vec<u8> = Vec::with_capacity(64);
    let (mut obj_state, mut root_state) = (0u64, !0u64);
    // `next` carries, one per searched class; the start of input acts as a finished root value.
    let mut c_ob = 0u64;
    let mut c_os = 0u64;
    let mut c_colon = 0u64;
    let mut c_comma_o = 0u64;
    let mut c_comma_a = 0u64;
    let mut c_key = 0u64;
    let mut c_val_o = 0u64;
    let mut c_val_a = 0u64;
    let mut c_val_r = 1u64;
    let mut c_keyend = 0u64;
    let (mut tok_prev, mut num_prev, mut digit_prev, mut exp_prev) = (0u64, 0u64, 0u64, 0u64);
    let (mut dot_prev, mut sign_prev, mut neg_prev, mut lead_prev) = (0u64, 0u64, 0u64, 0u64);
    let (mut c_frac, mut c_exp) = (0u64, 0u64);
    let mut any_root = false;
    let mut run = |bytes: &[u8; 64], base: usize, next_first: u16| {
        let mut p = [0u64; 16];
        for (i, &b) in bytes.iter().enumerate() {
            let c = CLASS[usize::from(b)];
            for (k, plane) in p.iter_mut().enumerate() {
                *plane |= u64::from((c >> k) & 1) << i;
            }
        }
        if !EQUATIONS {
            planes_sink ^= p.iter().fold(0, |a, &m| a ^ m);
            return;
        }
        let [
            ob,
            os,
            cb,
            cs,
            colon,
            comma,
            quote,
            bsl,
            space,
            ctl,
            digit,
            minus,
            plus,
            dot,
            exp,
            zero,
        ] = p;
        let backslash = bsl & !prev_escaped;
        let follows = (backslash << 1) | prev_escaped;
        let odd_starts = backslash & !EVEN & !follows;
        let (even_seq, overflow) = odd_starts.overflowing_add(backslash);
        prev_escaped = u64::from(overflow);
        let escaped = (EVEN ^ (even_seq << 1)) & follows;
        let quotes = quote & !escaped;
        let inside = prefix_xor(quotes) ^ in_string;
        in_string = 0u64.wrapping_sub(inside >> 63);
        let (qo, qc) = (quotes & inside, quotes & !inside);
        let out = !inside;
        bad |= ctl & (inside | !space) != 0;
        let s = space & out;
        let (ob, os, cb, cs) = (ob & out, os & out, cb & out, cs & out);
        let (colon, comma) = (colon & out, comma & out);
        let token = out & !space & !(ob | os | cb | cs | colon | comma) & !quotes;
        let ts = token & !((token << 1) | tok_prev);
        // A run's last byte; bit 63 ends a run only if the next block does not continue it.
        // Letters have no class bit, so "continues" is "is no stop byte"; input end passes SPACE.
        let next_tok =
            u64::from(next_first & (SPACE | OB | OS | CB | CS | COLON | COMMA | QUOTE | CTL) == 0);
        let te = token & !((token >> 1) | (next_tok << 63));
        tok_prev = token >> 63;
        // Context masks from a scalar walk over brackets only: obj/root bit of each position is
        // the context after that byte.
        let mut brackets = ob | os | cb | cs;
        let (mut t_obj, mut t_root) = (0u64, 0u64);
        let (mut cur_obj, mut cur_root) = (obj_state >> 63, root_state >> 63);
        while brackets != 0 {
            let bit = brackets.trailing_zeros();
            brackets &= brackets - 1;
            let one = 1u64 << bit;
            if (ob | os) & one != 0 {
                stack.push(if ob & one != 0 { 1 } else { 2 });
            } else {
                let want = if cb & one != 0 { 1 } else { 2 };
                bad |= stack.pop() != Some(want);
            }
            let top = stack.last().copied().unwrap_or(0);
            let (o, r) = (u64::from(top == 1), u64::from(top == 0));
            if o != cur_obj {
                t_obj |= one;
                cur_obj = o;
            }
            if r != cur_root {
                t_root |= one;
                cur_root = r;
            }
        }
        // Toggles are XORed in at their own positions, so a run keeps the state set at its start.
        // Root context BEFORE each byte (after the previous one), to tell a root's opener.
        let root_before_carry = root_state >> 63;
        obj_state = prefix_xor(t_obj) ^ (0u64.wrapping_sub(obj_state >> 63));
        root_state = prefix_xor(t_root) ^ (0u64.wrapping_sub(root_state >> 63));
        let (obj, root) = (obj_state, root_state);
        let root_before = (root << 1) | root_before_carry;
        let arr = !obj & !root;
        let vs = qo | ts | ob | os;
        let val_end = qc | te | cb | cs;
        // Adjacency.
        let after_ob = skip(ob, s, &mut c_ob);
        bad |= after_ob & !(qo | cb) != 0;
        let after_os = skip(os, s, &mut c_os);
        bad |= after_os & !(vs | cs) != 0;
        let after_colon = skip(colon, s, &mut c_colon);
        bad |= after_colon & !vs != 0;
        let after_comma_o = skip(comma & obj, s, &mut c_comma_o);
        bad |= after_comma_o & !qo != 0;
        let after_comma_a = skip(comma & arr, s, &mut c_comma_a);
        bad |= after_comma_a & !vs != 0;
        // Keys: strings after `{` or an object's `,`; their closing quote is followed by `:`, and
        // every `:` follows a key's closing quote.
        let keys = (after_ob | after_comma_o) & qo;
        let key_end = skip(keys, inside & !keys, &mut c_keyend);
        let after_key = skip(key_end, s, &mut c_key);
        bad |= after_key != colon;
        let value_end = val_end & !key_end;
        let after_val_o = skip(value_end & obj, s, &mut c_val_o);
        bad |= after_val_o & !(comma | cb) != 0;
        let after_val_a = skip(value_end & arr, s, &mut c_val_a);
        bad |= after_val_a & !(comma | cs) != 0;
        let after_val_r = skip(value_end & root, s, &mut c_val_r);
        bad |= after_val_r & !(ob | os) != 0;
        // Every comma, closer and value start follows something that allows it.
        bad |= comma & !(after_val_o | after_val_a) != 0;
        bad |= cb & !(after_val_o | after_ob) != 0;
        bad |= cs & !(after_val_a | after_os) != 0;
        bad |= vs
            & !(after_colon | after_comma_o | after_comma_a | after_os | after_val_r | after_ob)
            != 0;
        bad |= (qo | ts | colon | comma) & root != 0;
        any_root |= (ob | os) & root_before != 0;
        // Numbers: token runs that start with a digit or `-` (a run continuing from the last block
        // keeps its kind). Filling a run from its start bit: the add ripples through the run.
        let num_start = ts & (digit | minus);
        let starts = num_start | (num_prev & token & 1);
        let num = (token.wrapping_add(starts) ^ token) & token;
        num_prev = num >> 63;
        bad |= num & !(digit | minus | plus | dot | exp) != 0;
        // Each rule reads "the byte after X" as X shifted by one, with bit 0 from the last block.
        let after = |x: u64, prev: &mut u64| {
            let a = (x << 1) | *prev;
            *prev = x >> 63;
            a
        };
        let after_digit = after(digit & num, &mut digit_prev);
        let after_exp = after(exp & num, &mut exp_prev);
        let after_dot = after(dot & num, &mut dot_prev);
        let sign_e = (plus | minus) & after_exp & num;
        let after_sign = after(sign_e, &mut sign_prev);
        let neg = minus & num_start;
        let after_neg = after(neg, &mut neg_prev);
        let lead = zero & num & (num_start | after_neg);
        let after_lead = after(lead, &mut lead_prev);
        bad |= minus & num & !(num_start | after_exp) != 0;
        bad |= plus & num & !after_exp != 0;
        bad |= (dot | exp) & num & !after_digit != 0;
        bad |= num & (after_dot | after_sign | after_neg) & !digit != 0;
        bad |= num & after_exp & !(digit | plus | minus) != 0;
        bad |= num & after_lead & digit != 0;
        // A run may not end on `.`, `e`, or a sign.
        bad |= (dot | exp | minus | plus) & num & te != 0;
        // At most one `.`, and no `.` or `e` after `e`: from each, skip what may follow it.
        let after_frac = skip(dot & num, digit, &mut c_frac);
        bad |= after_frac & dot & num != 0;
        let after_e = skip(exp & num, digit | plus | minus, &mut c_exp);
        bad |= after_e & (dot | exp) & num != 0;
        // Literals: scalar compare per run that does not start a number.
        let mut lits = ts & !num_start;
        while lits != 0 {
            let at = base + lits.trailing_zeros() as usize;
            lits &= lits - 1;
            let end = input[at..]
                .iter()
                .position(|&b| {
                    CLASS[usize::from(b)]
                        & (SPACE | OB | OS | CB | CS | COLON | COMMA | QUOTE | CTL)
                        != 0
                })
                .map_or(input.len(), |n| at + n);
            bad |= !matches!(&input[at..end], b"true" | b"false" | b"null");
        }
        let mut escapes = escaped & inside;
        while escapes != 0 {
            let at = base + escapes.trailing_zeros() as usize;
            escapes &= escapes - 1;
            bad |= match input.get(at) {
                Some(b'"' | b'\\' | b'/' | b'b' | b'f' | b'n' | b'r' | b't') => false,
                Some(b'u') => !input
                    .get(at + 1..at + 5)
                    .is_some_and(|h| h.iter().all(u8::is_ascii_hexdigit)),
                _ => true,
            };
        }
    };
    let (blocks, rest) = input.as_chunks::<64>();
    let mut base = 0;
    for chunk in blocks {
        let next_first = input
            .get(base + 64)
            .map_or(SPACE, |&b| CLASS[usize::from(b)]);
        run(chunk, base, next_first);
        base += 64;
    }
    if !rest.is_empty() {
        let mut padded = [b' '; 64];
        padded[..rest.len()].copy_from_slice(rest);
        run(&padded, base, SPACE);
    }
    if !EQUATIONS {
        return usize::from(core::hint::black_box(planes_sink) != 1);
    }
    // Input ends: inside no string, no container, and no class still waiting for a follower.
    let waiting = c_ob | c_os | c_colon | c_comma_o | c_comma_a | c_key | c_val_o | c_val_a;
    // A pending search after a finished root is the normal end; at least one root must exist.
    let clean = !bad && in_string == 0 && stack.is_empty() && waiting == 0 && any_root;
    usize::from(clean)
}

/// Strict JSON number or literal.
fn bare_clean_probe(token: &[u8]) -> bool {
    if matches!(token, b"true" | b"false" | b"null") {
        return true;
    }
    let mut i = usize::from(token.first() == Some(&b'-'));
    let digits = |i: &mut usize| {
        let start = *i;
        while token.get(*i).is_some_and(u8::is_ascii_digit) {
            *i += 1;
        }
        *i - start
    };
    match token.get(i) {
        Some(b'0') => i += 1,
        Some(b'1'..=b'9') => {
            digits(&mut i);
        }
        _ => return false,
    }
    if token.get(i) == Some(&b'.') {
        i += 1;
        if digits(&mut i) == 0 {
            return false;
        }
    }
    if matches!(token.get(i), Some(b'e' | b'E')) {
        i += 1;
        if matches!(token.get(i), Some(b'+' | b'-')) {
            i += 1;
        }
        if digits(&mut i) == 0 {
            return false;
        }
    }
    i == token.len()
}

#[cfg(test)]
mod mask_grammar {
    //! Completeness of the mask-grammar probe: its verdict must equal a strict oracle
    //! (serde_json, every value a container, at least one) on random trees and on one-to-three
    //! byte mutations of them, at every length that puts constructs across a 64-byte block edge.

    fn oracle(input: &[u8]) -> bool {
        let mut any = false;
        for value in serde_json::Deserializer::from_slice(input).into_iter::<serde_json::Value>() {
            match value {
                Ok(v) if v.is_object() || v.is_array() => any = true,
                _ => return false,
            }
        }
        // serde reads `[1]2` as two values; a scalar root is damage here, rejected above. A root
        // glued to a token (`[1]x`) is an error there too.
        any
    }

    struct Rng(u64);
    impl Rng {
        fn next(&mut self) -> u64 {
            self.0 ^= self.0 << 13;
            self.0 ^= self.0 >> 7;
            self.0 ^= self.0 << 17;
            self.0
        }
        fn below(&mut self, n: u64) -> u64 {
            self.next() % n
        }
    }

    fn value(rng: &mut Rng, depth: u32, out: &mut String) {
        let ws = |rng: &mut Rng, out: &mut String| {
            for _ in 0..rng.below(3) {
                out.push([' ', '\n', '\t', '\r'][rng.below(4) as usize]);
            }
        };
        let pick = if depth > 4 {
            2 + rng.below(6)
        } else {
            rng.below(8)
        };
        match pick {
            0 => {
                out.push('{');
                ws(rng, out);
                for i in 0..rng.below(4) {
                    if i > 0 {
                        out.push(',');
                        ws(rng, out);
                    }
                    out.push_str(
                        ["\"a\"", "\"k\\\"q\"", "\"\\u00e9x\"", "\"\""][rng.below(4) as usize],
                    );
                    ws(rng, out);
                    out.push(':');
                    ws(rng, out);
                    value(rng, depth + 1, out);
                    ws(rng, out);
                }
                out.push('}');
            }
            1 => {
                out.push('[');
                ws(rng, out);
                for i in 0..rng.below(4) {
                    if i > 0 {
                        out.push(',');
                        ws(rng, out);
                    }
                    value(rng, depth + 1, out);
                    ws(rng, out);
                }
                out.push(']');
            }
            2 => out.push_str(["true", "false", "null"][rng.below(3) as usize]),
            3 => out.push_str(
                ["0", "-0", "12", "-7", "3.25", "1e5", "-2.5E-3", "6e+0"][rng.below(8) as usize],
            ),
            _ => out.push_str(
                [
                    "\"text\"",
                    "\"a\\\\b\"",
                    "\"\\n\\t\"",
                    "\"long string over many bytes to cross blocks\"",
                ][rng.below(4) as usize],
            ),
        }
    }

    #[test]
    fn mask_grammar_verdict_equals_the_strict_oracle() {
        let mut rng = Rng(0x9e37_79b9_7f4a_7c15);
        let alphabet = b"{}[]:,\" \n\\0123456789-+.eEtrufalsn\x01x";
        let (mut checked, mut clean) = (0, 0);
        for round in 0..200_000 {
            let mut text = String::new();
            for r in 0..1 + rng.below(3) {
                if r > 0 {
                    text.push('\n');
                }
                // Roots are containers: wrap a scalar pick.
                let mut v = String::new();
                value(&mut rng, 0, &mut v);
                if !v.starts_with('{') && !v.starts_with('[') {
                    v = format!("[{v}]");
                }
                text.push_str(&v);
            }
            // Pad so constructs land at every offset of a 64-byte block.
            let pad = " ".repeat((round % 64) as usize);
            let mut bytes = format!("{pad}{text}").into_bytes();
            if round % 2 == 1 {
                for _ in 0..1 + rng.below(3) {
                    let at = rng.below(bytes.len() as u64 + 1) as usize;
                    let b = alphabet[rng.below(alphabet.len() as u64) as usize];
                    match rng.below(3) {
                        0 if at < bytes.len() => bytes[at] = b,
                        1 if at < bytes.len() => {
                            bytes.remove(at);
                        }
                        _ => bytes.insert(at, b),
                    }
                }
            }
            let want = oracle(&bytes);
            let got = super::proto_mask_grammar::<true>(&bytes) == 1;
            if got != want {
                // Greedy one-byte deletion while the disagreement holds, so the report is minimal.
                let differs = |b: &[u8]| {
                    oracle(b) == want && (super::proto_mask_grammar::<true>(b) == 1) == got
                };
                let mut small = bytes.clone();
                let mut i = 0;
                while i < small.len() {
                    let mut t = small.clone();
                    t.remove(i);
                    if differs(&t) {
                        small = t;
                    } else {
                        i += 1;
                    }
                }
                panic!(
                    "round {round}: probe {got}, oracle {want}; reduced {:?}",
                    String::from_utf8_lossy(&small)
                );
            }
            checked += 1;
            clean += usize::from(want);
        }
        assert!(
            clean > 1000 && checked - clean > 1000,
            "both verdicts exercised: {clean} clean of {checked}"
        );
    }
}

/// `spans:<case>` mode: the `..content` matches (`search-rare`) where our selection and rsonpath
/// disagree, each with the source around it. Why: `insn.ts` drops a counted rival whose match
/// count differs, and the difference may be OUR wrong answer, so the differing matches must be
/// readable before either side is judged.
pub fn search_rare_differences(input: &[u8]) -> Vec<String> {
    use rsonpath::engine::{Compiler, Engine, RsonpathEngine};
    use std::collections::BTreeSet;
    let parser = selected(vec![vec![Segment::AnyDepth, key("content")]]);
    // Bytes covered by match spans, summed: above the input size means matches nest, so every enclosing
    // match rebuilds the bytes of the ones inside it.
    let mut covered = 0usize;
    // Matches per root: a per-match cost that grows with its root shows only where one root holds many.
    let mut per_root = HashMap::<usize, usize>::new();
    let ours: BTreeSet<usize> = parser
        .parse_many(input)
        .filter_map(Result::ok)
        .map(|found| {
            let span = found
                .value
                .span
                .expect("this study runs the positioned route");
            covered += span.end.offset - span.start.offset;
            *per_root.entry(found.value.value_index).or_default() += 1;
            span.start.offset
        })
        .collect();
    let busiest = per_root.values().copied().max().unwrap_or(0);
    let crowded = per_root.values().filter(|&&n| n > 100).count();
    let engine =
        RsonpathEngine::compile_query(&rsonpath_syntax::parse("$..content").expect("query"))
            .expect("compiled");
    let mut found = Vec::new();
    let theirs: BTreeSet<usize> =
        match engine.matches(&rsonpath::input::BorrowedBytes::new(input), &mut found) {
            Ok(()) => found.iter().map(|m| m.span().start_idx()).collect(),
            Err(error) => return vec![format!("rsonpath failed: {error}")],
        };
    let around = |at: usize| {
        String::from_utf8_lossy(&input[at.saturating_sub(160)..(at + 80).min(input.len())])
            .into_owned()
    };
    let mut lines = vec![format!(
        "ours {} rsonpath {} matched bytes {covered} of {} ({:.2}x the input); roots with a match {}, most matches in one root {busiest}, roots over 100 matches {crowded}",
        ours.len(),
        theirs.len(),
        input.len(),
        covered as f64 / input.len().max(1) as f64,
        per_root.len()
    )];
    lines.extend(
        ours.difference(&theirs)
            .map(|&at| format!("ours only @{at}: {}", around(at))),
    );
    lines.extend(
        theirs
            .difference(&ours)
            .map(|&at| format!("rsonpath only @{at}: {}", around(at))),
    );
    lines
}

/// `proto-byte-table`, the token-feed floor probe: one resumable
/// machine whose whole carried state is a state number and three counters, driven by a transition
/// table, so each byte costs one class load and one table load; actions (node start and end,
/// depth) ride as flag bits on the transitions that need them. Every dirty form (unquoted words,
/// single and double quotes, escapes, `//` and `/* */` comments) is a transition, and the
/// doubt judge (`Judge`) decides judged quotes and breaks. Omits, each still to be priced: value
/// decoding, item delivery and views.
///
/// Measured shapes, dirty/32768 (cost model and verdicts kept in `floors.ts` CLASSIFY): the bare
/// table is about 17.5/B plus 36 per feed, node writes being most of the per-byte part, so a
/// match-based loop and a scalar skip inside strings measured the same and were dropped; this
/// buffered loop with the judge as a separate stepper cost about 27/B: about 5/B was the per-byte
/// `Option` test and checked read through `self`, about 5/B the judge. This shape (judge phases
/// as table states, one block per string quote, verdicts as flags that move back to the mark,
/// fields split into locals) costs 24.6/B @16, 39.5/B @4, 20.2/B @4096: about 80 per feed and
/// 19.6/B, 3.0-4.3x under the product. The append into `buf` is that whole per-feed excess:
/// reading each chunk in place (switch-off, positions reset per feed) costs 25.6/B @4 and
/// 19.55/B @16, about 32 per feed plus 17.5/B, allocations back to 13. Reading in place is no
/// design for views, though: a view reads finished spans of the current root after their chunk is
/// gone, so every kept byte is copied once. Reserving ahead or a fixed 16-byte write measured no
/// gain (52/B @4, 33/B @16), so the excess is the variable-length copy call itself, paid once per
/// feed. Slicing the buffer once before the loop (no `Vec` reload per byte) saves about 2/B.
/// Value decoding at each node end (`value`: escaped strings run by run, numbers through std
/// `f64` parse) adds about 7.2/B at every chunk size (31.8/B @16, 46.7/B @4, 27.4/B @4096): about
/// 5/B escapes, 2.1/B numbers (switch-off of the number arm), so it is per byte, not per feed.
/// The view per feed, handed out in place (live `nodes`, the `open` container stack, the
/// unfinished token's span), adds about 17 per feed: 33.1/B @16 and 51.1/B @4 against
/// `ours-view` 80.8/B and 195.6/B (2.4x, 3.8x); without the buffer append about 30/B and 39/B.
/// The crate's per-token writes added here (12-byte nodes with a kind, container nodes patched
/// at their closer, the frame `started` count, an innermost-kind lookup per value) cost about
/// 6/B (55.5/B @4, 37.0/B @16 from 49.3 and 31.2), so the crate's lead over this machine
/// (`ours-tape-view` 133.7 and 64.6) is about 267 per feed: its feed layering, not its tokens.
/// UTF-8 validation of each chunk through `from_utf8` adds about 57 per feed (63.5/B @4,
/// 33.8/B @16): validating inside the loop (a class for bytes from 0x80) costs ASCII nothing.
mod byte_table {
    pub(super) const OTHER: usize = 0;
    const DQ: usize = 1;
    const SQ: usize = 2;
    const BS: usize = 3;
    const SLASH: usize = 4;
    const STAR: usize = 5;
    /// Line feed and carriage return: both end a line comment and make a raw break doubtful.
    const NL: usize = 6;
    const WS: usize = 7;
    const OPEN: usize = 8;
    const CLOSE: usize = 9;
    /// The colon only: a comma is its own class, because inside a string it is doubtful.
    const SEP: usize = 10;
    const COMMA: usize = 11;
    /// `{` apart from `[`: after a doubtful comma only `{` can open the next member's object.
    const LBRACE: usize = 12;
    const CLASSES: usize = 13;
    pub(super) const CLASS: [u8; 256] = {
        let mut t = [OTHER as u8; 256];
        t[b'"' as usize] = DQ as u8;
        t[b'\'' as usize] = SQ as u8;
        t[b'\\' as usize] = BS as u8;
        t[b'/' as usize] = SLASH as u8;
        t[b'*' as usize] = STAR as u8;
        t[b'\n' as usize] = NL as u8;
        t[b'\r' as usize] = NL as u8;
        t[b' ' as usize] = WS as u8;
        t[b'\t' as usize] = WS as u8;
        t[b'{' as usize] = LBRACE as u8;
        t[b'[' as usize] = OPEN as u8;
        t[b'}' as usize] = CLOSE as u8;
        t[b']' as usize] = CLOSE as u8;
        t[b',' as usize] = COMMA as u8;
        t[b':' as usize] = SEP as u8;
        t
    };
    const S_WS: u16 = 0;
    const S_STR2: u16 = 1;
    const S_STR1: u16 = 2;
    const S_ESC2: u16 = 3;
    const S_ESC1: u16 = 4;
    const S_WORD: u16 = 5;
    const S_SLASH: u16 = 6;
    const S_LINE: u16 = 7;
    const S_BLOCK: u16 = 8;
    const S_STAR: u16 = 9;
    // Judge phases (the crate's `tape.rs` `judge`), one block per string quote `q` (0 double,
    // 1 single): the phase AND the string's quote are the state, so no byte tests side state.
    // `KEY_SAME`/`KEY_OTHER` split the key's quote by whether it matches the string's, which is
    // all `BeforeColon` asks; a bare word's key counts as OTHER (it never matches).
    const AFTER_BREAK: u16 = 0;
    const KEY_SAME: u16 = 1;
    const KEY_OTHER: u16 = 2;
    const ESC_SAME: u16 = 3;
    const ESC_OTHER: u16 = 4;
    const IN_WORD: u16 = 5;
    const COLON_SAME: u16 = 6;
    const COLON_OTHER: u16 = 7;
    const AFTER_COMMA: u16 = 8;
    const CLOSERS: u16 = 9;
    const RUN_CLOSERS: u16 = 10;
    const RUN_COMMA: u16 = 11;
    const RUN_OPEN: u16 = 12;
    const J_SLASH: u16 = 13;
    const J_LINE: u16 = 14;
    const J_BLOCK: u16 = 15;
    const J_STAR: u16 = 16;
    const PHASES: u16 = 17;
    const fn j(q: usize, phase: u16) -> u16 {
        10 + q as u16 * PHASES + phase
    }
    const STATES: usize = 10 + 2 * PHASES as usize;
    /// Low six bits of an entry are the next state; the rest are actions.
    pub(super) const STATE: u16 = 63;
    pub(super) const START_STR: u16 = 1 << 6;
    pub(super) const START_WORD: u16 = 1 << 7;
    pub(super) const END: u16 = 1 << 8;
    pub(super) const DOWN: u16 = 1 << 9;
    pub(super) const UP: u16 = 1 << 10;
    /// A doubtful byte in a string: remember where, the judge states read on from the next byte.
    pub(super) const MARK: u16 = 1 << 11;
    /// Verdict "text": the doubtful byte was string content; resume after the mark, in the
    /// string state this entry names.
    pub(super) const TEXT: u16 = 1 << 12;
    /// Verdict "ended": the string ended at the mark; write it, and resume AT the mark outside
    /// any token, so the doubtful byte is read again as structure.
    pub(super) const ENDED: u16 = 1 << 13;
    /// The transition a byte of class `c` takes outside any token.
    const fn general(c: usize) -> u16 {
        match c {
            DQ => S_STR2 | START_STR,
            SQ => S_STR1 | START_STR,
            SLASH => S_SLASH,
            NL | WS | SEP | COMMA => S_WS,
            OPEN | LBRACE => S_WS | DOWN,
            CLOSE => S_WS | UP,
            _ => S_WORD | START_WORD,
        }
    }
    const fn judged(q: usize, phase: u16, c: usize) -> u16 {
        let (own, other) = if q == 0 { (DQ, SQ) } else { (SQ, DQ) };
        let text = (if q == 0 { S_STR2 } else { S_STR1 }) | TEXT;
        let ended = S_WS | ENDED;
        let space = c == WS;
        let ws = space || c == NL;
        let word_end = matches!(
            c,
            COMMA | SEP | CLOSE | OPEN | LBRACE | WS | NL | DQ | SQ | SLASH
        );
        let stay = j(q, phase);
        match phase {
            AFTER_BREAK if ws => stay,
            AFTER_BREAK if c == CLOSE => j(q, CLOSERS),
            AFTER_BREAK if c == COMMA => j(q, AFTER_COMMA),
            AFTER_BREAK if c == SLASH => j(q, J_SLASH),
            AFTER_BREAK if c == own => j(q, KEY_SAME),
            AFTER_BREAK if c == other => j(q, KEY_OTHER),
            AFTER_BREAK if word_end => text,
            AFTER_BREAK => j(q, IN_WORD),
            KEY_SAME if c == BS => j(q, ESC_SAME),
            KEY_SAME if c == NL => text,
            KEY_SAME if c == own => j(q, COLON_SAME),
            KEY_SAME => stay,
            KEY_OTHER if c == BS => j(q, ESC_OTHER),
            KEY_OTHER if c == NL => text,
            KEY_OTHER if c == other => j(q, COLON_OTHER),
            KEY_OTHER => stay,
            ESC_SAME => j(q, KEY_SAME),
            ESC_OTHER => j(q, KEY_OTHER),
            IN_WORD if word_end && space => j(q, COLON_OTHER),
            IN_WORD if word_end => text,
            IN_WORD => stay,
            COLON_SAME if space => stay,
            COLON_SAME if c == SEP => ended,
            COLON_OTHER if space => stay,
            AFTER_COMMA if ws => stay,
            AFTER_COMMA if c == own => ended,
            CLOSERS if ws || c == CLOSE => stay,
            RUN_CLOSERS if space || c == CLOSE => stay,
            RUN_CLOSERS if c == COMMA => j(q, RUN_COMMA),
            RUN_COMMA | RUN_OPEN if space => stay,
            RUN_COMMA if c == LBRACE => j(q, RUN_OPEN),
            RUN_COMMA | RUN_OPEN if c == own => j(q, KEY_SAME),
            J_SLASH if c == SLASH => j(q, J_LINE),
            J_SLASH if c == STAR => j(q, J_BLOCK),
            J_LINE if c == NL => j(q, AFTER_BREAK),
            J_LINE => stay,
            J_BLOCK if c == STAR => j(q, J_STAR),
            J_BLOCK => stay,
            J_STAR if c == SLASH => j(q, AFTER_BREAK),
            J_STAR if c == STAR => stay,
            J_STAR => j(q, J_BLOCK),
            _ => text,
        }
    }
    pub(super) const T: [[u16; CLASSES]; STATES] = {
        let mut t = [[0u16; CLASSES]; STATES];
        let mut c = 0;
        while c < CLASSES {
            t[S_WS as usize][c] = general(c);
            t[S_STR2 as usize][c] = match c {
                BS => S_ESC2,
                DQ => S_WS | END,
                NL => j(0, AFTER_BREAK) | MARK,
                COMMA => j(0, RUN_COMMA) | MARK,
                CLOSE => j(0, RUN_CLOSERS) | MARK,
                _ => S_STR2,
            };
            t[S_STR1 as usize][c] = match c {
                BS => S_ESC1,
                SQ => S_WS | END,
                NL => j(1, AFTER_BREAK) | MARK,
                COMMA => j(1, RUN_COMMA) | MARK,
                CLOSE => j(1, RUN_CLOSERS) | MARK,
                _ => S_STR1,
            };
            t[S_ESC2 as usize][c] = S_STR2;
            t[S_ESC1 as usize][c] = S_STR1;
            t[S_WORD as usize][c] = match c {
                SEP | COMMA | NL | WS => S_WS | END,
                CLOSE => S_WS | END | UP,
                _ => S_WORD,
            };
            t[S_SLASH as usize][c] = match c {
                SLASH => S_LINE,
                STAR => S_BLOCK,
                _ => general(c),
            };
            t[S_LINE as usize][c] = if c == NL { S_WS } else { S_LINE };
            t[S_BLOCK as usize][c] = if c == STAR { S_STAR } else { S_BLOCK };
            t[S_STAR as usize][c] = if c == SLASH { S_WS } else { S_BLOCK };
            let mut phase = 0;
            while phase < PHASES {
                t[j(0, phase) as usize][c] = judged(0, phase, c);
                t[j(1, phase) as usize][c] = judged(1, phase, c);
                phase += 1;
            }
            c += 1;
        }
        t
    };
}

struct TableMachine {
    s: u16,
    start: u32,
    /// Where the open judgment's doubtful byte sits.
    mark: u32,
    /// Next unread byte of `buf`. The machine reads the stream's own buffer, as the product
    /// does (`Storage`), so the copy every feed pays is priced here too.
    at: u32,
    buf: Vec<u8>,
    nodes: Vec<(u32, u32)>,
    depth: u32,
    roots: usize,
    /// Decoded text of the last escaped string, refilled in place (no steady-state allocation).
    text: Vec<u8>,
    sum: u64,
    /// Node index of each open container: with `nodes` and the open token span it is the view a
    /// caller reads per feed, handed out in place (zero copy).
    open: Vec<u32>,
}

/// Decodes one finished node as a caller reading its value pays: a string without a backslash
/// stays its span (zero work beyond the check), an escaped one is decoded run by run into `text`,
/// a number word is converted.
fn value(buf: &[u8], start: u32, end: u32, text: &mut Vec<u8>) -> u64 {
    let (start, end) = (start as usize, end as usize);
    let span = &buf[start..end.max(start)];
    if start > 0 && buf[start - 1] == b'"' {
        let Some(mut at) = span.iter().position(|&b| b == b'\\') else {
            return span.len() as u64;
        };
        text.clear();
        let mut rest = span;
        loop {
            text.extend_from_slice(&rest[..at]);
            let esc = rest.get(at + 1).copied().unwrap_or(b'\\');
            let mut next = at + 2;
            match esc {
                b'n' => text.push(b'\n'),
                b't' => text.push(b'\t'),
                b'r' => text.push(b'\r'),
                b'u' => {
                    let unit = rest
                        .get(at + 2..at + 6)
                        .and_then(|h| core::str::from_utf8(h).ok())
                        .and_then(|h| u32::from_str_radix(h, 16).ok())
                        .unwrap_or(0xfffd);
                    let mut b = [0; 4];
                    text.extend_from_slice(
                        char::from_u32(unit)
                            .unwrap_or('\u{fffd}')
                            .encode_utf8(&mut b)
                            .as_bytes(),
                    );
                    next = at + 6;
                }
                other => text.push(other),
            }
            rest = rest.get(next..).unwrap_or(&[]);
            match rest.iter().position(|&b| b == b'\\') {
                Some(a) => at = a,
                None => {
                    text.extend_from_slice(rest);
                    return text.len() as u64;
                }
            }
        }
    }
    match span.first() {
        Some(b'0'..=b'9' | b'-') => core::str::from_utf8(span)
            .ok()
            .and_then(|w| w.parse::<f64>().ok())
            .map_or(0, f64::to_bits),
        _ => 0,
    }
}

impl TableMachine {
    fn feed(&mut self, bytes: &[u8]) {
        use byte_table::{
            CLASS, DOWN, END, ENDED, MARK, START_STR, START_WORD, STATE, T, TEXT, UP,
        };
        self.buf.extend_from_slice(bytes);
        // Fields split into locals so the byte loop holds no borrow of `self`: each byte is one
        // class load, one table load and one rarely taken branch, in every state.
        let Self {
            s: state,
            start,
            mark,
            at,
            buf,
            nodes,
            depth,
            roots,
            text,
            sum,
            open,
        } = self;
        let buf: &[u8] = buf;
        let (mut s, mut i) = (*state, *at as usize);
        while i < buf.len() {
            let e = T[s as usize][CLASS[buf[i] as usize] as usize];
            s = e & STATE;
            if e > STATE {
                if e & (TEXT | ENDED) != 0 {
                    // A verdict: the lookahead since the mark is read again, once per doubt.
                    if e & ENDED != 0 {
                        nodes.push((*start, *mark));
                        *sum += value(buf, *start, *mark, text);
                        i = *mark as usize;
                    } else {
                        i = *mark as usize + 1;
                    }
                    continue;
                }
                if e & MARK != 0 {
                    *mark = i as u32;
                }
                if e & END != 0 {
                    nodes.push((*start, i as u32));
                    *sum += value(buf, *start, i as u32, text);
                }
                if e & START_STR != 0 {
                    *start = i as u32 + 1;
                }
                if e & START_WORD != 0 {
                    *start = i as u32;
                }
                if e & DOWN != 0 {
                    *depth += 1;
                    open.push(nodes.len() as u32);
                }
                if e & UP != 0 {
                    *depth = depth.wrapping_sub(1);
                    open.pop();
                    *roots += usize::from(*depth == 0);
                }
            }
            i += 1;
        }
        (*state, *at) = (s, i as u32);
    }
}

/// Bench subject for `proto-byte-table`.
pub fn proto_byte_table(input: &[u8]) -> usize {
    let mut machine = TableMachine {
        s: 0,
        start: 0,
        mark: 0,
        at: 0,
        buf: Vec::new(),
        nodes: Vec::new(),
        depth: 0,
        roots: 0,
        text: Vec::new(),
        sum: 0,
        open: Vec::new(),
    };
    let mut seen = 0;
    chunks(input, |chunk| {
        machine.feed(chunk);
        // The view per feed: the live nodes, the open path and the unfinished token, nothing copied.
        let view = (
            machine.nodes.len(),
            machine.open.last().copied(),
            machine.start,
            machine.at,
        );
        seen += std::hint::black_box(view).0 & 1;
    });
    std::hint::black_box(seen);
    std::hint::black_box(&machine.nodes);
    std::hint::black_box(machine.sum);
    machine.roots.max(1)
}

// Write-only jobs (sonic-rs `serialize_value`): each library writes its OWN tree, parsed once before
// the counted calls, into a reused buffer, so the row prices serialisation alone; the parse-plus-
// write rows above stay as their own job (a reply echoed back). The tree is held per thread, keyed
// by the case's address and length: the harness hands every call the same bytes, so the first call
// (a warm-up call, outside the counted window) builds it. The case copy is leaked once so a tree
// borrowing it can live in a `'static` slot.

type Held<T> = RefCell<Option<(usize, usize, T)>>;

fn write_held<T: 'static>(
    slot: &'static std::thread::LocalKey<Held<T>>,
    input: &[u8],
    build: fn(&'static mut [u8]) -> Option<T>,
    write: fn(&T, &mut Vec<u8>) -> bool,
) -> usize {
    thread_local! {
        static OUT: RefCell<Vec<u8>> = const { RefCell::new(Vec::new()) };
    }
    slot.with(|slot| {
        let mut slot = slot.borrow_mut();
        let key = (input.as_ptr() as usize, input.len());
        if slot.as_ref().is_none_or(|held| (held.0, held.1) != key) {
            let Some(tree) = build(Box::leak(input.to_vec().into_boxed_slice())) else {
                return 0;
            };
            *slot = Some((key.0, key.1, tree));
        }
        let Some((_, _, tree)) = slot.as_ref() else {
            return 0;
        };
        OUT.with(|out| {
            let mut out = out.borrow_mut();
            out.clear();
            if write(tree, &mut out) { out.len() } else { 0 }
        })
    })
}

/// Write-only: our Document, parsed once, written back to text.
pub fn write_only(input: &[u8]) -> usize {
    thread_local! {
        static TREE: Held<partial_json_repair::AzaJsonDocument<'static>> = const { RefCell::new(None) };
    }
    write_held(
        &TREE,
        input,
        |bytes| WRITE_OPTIONS.parse(&*bytes).ok().map(|parsed| parsed.value),
        |doc, out| {
            let mut text = String::from_utf8(std::mem::take(out)).expect("cleared");
            let ok = partial_json_repair::to_string_into(&doc.root(), &mut text).is_ok();
            *out = text.into_bytes();
            ok
        },
    )
}

/// Pretty write-only (yyjson_benchmark writes every file minified AND pretty): each crate's own
/// tree, parsed once, written with its indenting writer. The `write_held` contract of the
/// minified jobs above, so the two jobs differ only in the writer.
pub fn write_pretty_only(input: &[u8]) -> usize {
    thread_local! {
        static TREE: Held<partial_json_repair::AzaJsonDocument<'static>> = const { RefCell::new(None) };
    }
    write_held(
        &TREE,
        input,
        |bytes| WRITE_OPTIONS.parse(&*bytes).ok().map(|parsed| parsed.value),
        |doc, out| partial_json_repair::to_writer_pretty(&mut *out, &doc.root()).is_ok(),
    )
}
pub fn write_pretty_only_sonic(input: &[u8]) -> usize {
    thread_local! {
        static TREE: Held<sonic_rs::Value> = const { RefCell::new(None) };
    }
    write_held(
        &TREE,
        input,
        |bytes| sonic_rs::from_slice(bytes).ok(),
        |value, out| sonic_rs::to_writer_pretty(&mut *out, value).is_ok(),
    )
}
pub fn write_pretty_only_serde(input: &[u8]) -> usize {
    thread_local! {
        static TREE: Held<serde_json::Value> = const { RefCell::new(None) };
    }
    write_held(
        &TREE,
        input,
        |bytes| serde_json::from_slice(bytes).ok(),
        |value, out| serde_json::to_writer_pretty(&mut *out, value).is_ok(),
    )
}
pub fn write_pretty_only_simd(input: &[u8]) -> usize {
    thread_local! {
        static TREE: Held<simd_json::BorrowedValue<'static>> = const { RefCell::new(None) };
    }
    write_held(
        &TREE,
        input,
        |bytes| simd_json::to_borrowed_value(bytes).ok(),
        |value, out| simd_json::to_writer_pretty(&mut *out, value).is_ok(),
    )
}
pub fn write_pretty_only_struson(input: &[u8]) -> usize {
    thread_local! {
        static TREE: Held<serde_json::Value> = const { RefCell::new(None) };
    }
    write_held(
        &TREE,
        input,
        |bytes| crate::trees::struson(bytes),
        |value, out| {
            use struson::writer::{JsonStreamWriter, JsonWriter as _, WriterSettings};
            let mut writer = JsonStreamWriter::new_custom(
                &mut *out,
                WriterSettings {
                    pretty_print: true,
                    ..WriterSettings::default()
                },
            );
            writer.serialize_value(value).is_ok() && writer.finish_document().is_ok()
        },
    )
}

/// Write-only rival: a sonic-rs `Value`, parsed once.
pub fn write_only_sonic(input: &[u8]) -> usize {
    thread_local! {
        static TREE: Held<sonic_rs::Value> = const { RefCell::new(None) };
    }
    write_held(
        &TREE,
        input,
        |bytes| sonic_rs::from_slice(bytes).ok(),
        |value, out| sonic_rs::to_writer(&mut *out, value).is_ok(),
    )
}

/// Write-only rival: a serde_json `Value`, parsed once.
pub fn write_only_serde(input: &[u8]) -> usize {
    thread_local! {
        static TREE: Held<serde_json::Value> = const { RefCell::new(None) };
    }
    write_held(
        &TREE,
        input,
        |bytes| serde_json::from_slice(bytes).ok(),
        |value, out| serde_json::to_writer(&mut *out, value).is_ok(),
    )
}

/// Write-only rival: a simd-json borrowed value (its fastest tree), parsed once.
pub fn write_only_simd(input: &[u8]) -> usize {
    thread_local! {
        static TREE: Held<simd_json::BorrowedValue<'static>> = const { RefCell::new(None) };
    }
    write_held(
        &TREE,
        input,
        |bytes| simd_json::to_borrowed_value(bytes).ok(),
        |value, out| simd_json::to_writer(&mut *out, value).is_ok(),
    )
}

/// Write rival: parse to a simd-json borrowed value, then write it back.
pub fn write_back_simd(input: &[u8]) -> usize {
    thread_local! {
        static BUF: RefCell<Vec<u8>> = const { RefCell::new(Vec::new()) };
    }
    BUF.with(|buf| {
        let mut buf = buf.borrow_mut();
        buf.clear();
        buf.extend_from_slice(input);
        simd_json::to_borrowed_value(&mut buf).map_or(0, |value| {
            simd_json::prelude::Writable::encode(&value).len()
        })
    })
}

/// R5 rival: the same typed fill through simd-json's serde route (it parses a mutable copy in place,
/// so the copy is part of the job).
pub fn typed_fill_simd(input: &[u8]) -> usize {
    let mut buf = input.to_vec();
    simd_json::serde::from_slice::<Vec<Record>>(&mut buf).map_or(0, |v| v.len())
}

/// Many-roots, a C or C++ rival (`main.rs` native subjects): the same JSONL batch every
/// `many` subject reads, handed to the library's own loop.
#[cfg(pjr_native)]
pub fn many_native(input: &[u8], run: fn(&[u8]) -> usize) -> usize {
    derived(input, "jsonl", jsonl, run)
}

/// Many-roots rival: sonic-rs's stream deserializer over the same records.
pub fn many_records_sonic(input: &[u8]) -> usize {
    derived(input, "jsonl", jsonl, |batch| {
        sonic_rs::Deserializer::from_slice(batch)
            .into_stream::<sonic_rs::Value>()
            .filter(Result::is_ok)
            .count()
    })
}

/// Many-roots rival: simd-json has no multi-root reader, so the caller splits JSONL at line breaks
/// and parses each line (into one reused buffer, since simd-json parses in place).
pub fn many_records_simd(input: &[u8]) -> usize {
    derived(input, "jsonl", jsonl, |batch| {
        let mut buf = Vec::new();
        batch
            .split(|&b| b == b'\n')
            .filter(|line| !line.iter().all(u8::is_ascii_whitespace))
            .filter(|line| {
                buf.clear();
                buf.extend_from_slice(line);
                black_box(simd_json::to_borrowed_value(&mut buf)).is_ok()
            })
            .count()
    })
}

// Key and shape rivals for every tree-building crate (`trees.rs`, `rival-matrix.ts`): each parses
// as its callers do, then runs the one shared walk, so the crates differ only in parse and tree.
macro_rules! tree_jobs {
    ($($parse:ident => $key_prefix:ident, $key_wide:ident, $shape:ident, $records:ident;)*) => {$(
        pub fn $key_prefix(input: &[u8]) -> usize {
            tree_jobs!(@with $parse, input, |v| crate::trees::key_prefix(v))
        }
        pub fn $key_wide(input: &[u8]) -> usize {
            tree_jobs!(@with $parse, input, |v| crate::trees::key_wide(v))
        }
        pub fn $shape(input: &[u8]) -> usize {
            let mut kinds = HashMap::new();
            let _ = tree_jobs!(@with $parse, input, |v| { crate::trees::fold_shape(v, &mut kinds); 1 });
            kinds.len()
        }
        pub fn $records(input: &[u8]) -> usize {
            derived(input, "jsonl", jsonl, |batch| {
                let mut kinds = HashMap::new();
                for line in batch.split(|&b| b == b'\n').filter(|line| !line.is_empty()) {
                    if tree_jobs!(@with $parse, line, |v| { crate::trees::fold_shape(v, &mut kinds); 1 }) == 0 {
                        return 0;
                    }
                }
                kinds.len()
            })
        }
    )*};
    (@with simd, $input:expr, $walk:expr) => {
        crate::trees::with_simd($input, $walk).unwrap_or(0)
    };
    (@with $parse:ident, $input:expr, $walk:expr) => {
        crate::trees::$parse($input).map_or(0, |v| ($walk)(&v))
    };
}

tree_jobs! {
    serde => key_prefix_serde, key_wide_serde, shape_serde, shape_records_serde;
    simd => key_prefix_simd, key_wide_simd, shape_simd, shape_records_simd;
    jiter => key_prefix_jiter, key_wide_jiter, shape_jiter, shape_records_jiter;
    struson => key_prefix_struson, key_wide_struson, shape_struson, shape_records_struson;
}

// Selection, nested-record and UTF-16 rivals for every tree crate (`rival-matrix.ts`): the crate's
// own parse, then the one shared walk in `trees.rs`, so crates differ only in parse and tree.
macro_rules! walk_jobs {
    ($($parse:ident => $sf:ident, $sr:ident, $pe:ident, $pi:ident, $vp:ident, $ve:ident, $oc:ident, $rec:ident, $nest:ident, $u16:ident;)*) => {$(
        pub fn $sf(input: &[u8]) -> usize {
            tree_jobs!(@with $parse, input, |v| crate::trees::search(v, "name"))
        }
        pub fn $sr(input: &[u8]) -> usize {
            tree_jobs!(@with $parse, input, |v| crate::trees::search(v, "content"))
        }
        pub fn $pe(input: &[u8]) -> usize {
            tree_jobs!(@with $parse, input, |v| crate::trees::path_each(v))
        }
        pub fn $pi(input: &[u8]) -> usize {
            tree_jobs!(@with $parse, input, |v| crate::trees::path_index(v))
        }
        pub fn $vp(input: &[u8]) -> usize {
            tree_jobs!(@with $parse, input, |v| crate::trees::name_matches(v, |s| s.starts_with('a')))
        }
        pub fn $ve(input: &[u8]) -> usize {
            tree_jobs!(@with $parse, input, |v| crate::trees::name_matches(v, |s| s == "zzzz"))
        }
        pub fn $oc(input: &[u8]) -> usize {
            tree_jobs!(@with $parse, input, |v| crate::trees::occurrences(v))
        }
        pub fn $rec(input: &[u8]) -> usize {
            derived(input, "jsonl", jsonl, |batch| {
                batch
                    .split(|&b| b == b'\n')
                    .filter(|line| !line.is_empty())
                    .filter(|line| {
                        tree_jobs!(@with $parse, line, |v| usize::from(crate::trees::select_record(v))) == 1
                    })
                    .count()
            })
        }
        pub fn $nest(input: &[u8]) -> usize {
            derived(input, "nested", nested, |record| {
                tree_jobs!(@with $parse, record, |v| crate::trees::raw(v).map_or(0, |raw| {
                    tree_jobs!(@with $parse, raw.as_bytes(), |_| 1)
                }))
            })
        }
        pub fn $u16(input: &[u8]) -> usize {
            derived(input, "utf16", utf16, |bytes| {
                let units: Vec<u16> =
                    bytes.as_chunks::<2>().0.iter().map(|p| u16::from_ne_bytes(*p)).collect();
                String::from_utf16(&units)
                    .map_or(0, |text| tree_jobs!(@with $parse, text.as_bytes(), |_| 1))
            })
        }
    )*};
}

walk_jobs! {
    sonic => search_frequent_sonic, search_rare_sonic, path_each_sonic, path_index_sonic, value_prefix_sonic, value_equals_sonic, occurrences_sonic, select_records_sonic, nested_sonic, utf16_sonic_walk;
    serde => search_frequent_serde, search_rare_serde, path_each_serde, path_index_serde, value_prefix_serde, value_equals_serde, occurrences_serde, select_records_serde_walk, nested_serde_walk, utf16_serde;
    simd => search_frequent_simd, search_rare_simd, path_each_simd, path_index_simd, value_prefix_simd, value_equals_simd, occurrences_simd, select_records_simd, nested_simd, utf16_simd;
    jiter => search_frequent_jiter, search_rare_jiter, path_each_jiter, path_index_jiter, value_prefix_jiter, value_equals_jiter, occurrences_jiter, select_records_jiter, nested_jiter, utf16_jiter;
    struson => search_frequent_struson, search_rare_struson, path_each_struson, path_index_struson, value_prefix_struson, value_equals_struson, occurrences_struson, select_records_struson, nested_struson, utf16_struson;
}

/// Many-roots rival: jiter reads one value per call, so the caller splits JSONL at line breaks.
pub fn many_records_jiter(input: &[u8]) -> usize {
    derived(input, "jsonl", jsonl, |batch| {
        batch
            .split(|&b| b == b'\n')
            .filter(|line| !line.iter().all(u8::is_ascii_whitespace))
            .filter(|line| black_box(jiter::JsonValue::parse(line, false)).is_ok())
            .count()
    })
}

/// Many-roots rival: struson's reader set to accept several top-level values, each read into a tree.
pub fn many_records_struson(input: &[u8]) -> usize {
    derived(input, "jsonl", jsonl, |batch| struson_roots(batch))
}

fn struson_roots(source: impl std::io::Read) -> usize {
    use struson::reader::{JsonReader as _, JsonStreamReader, ReaderSettings};
    let mut reader = JsonStreamReader::new_custom(
        source,
        ReaderSettings {
            allow_multi_top_level_values: true,
            ..ReaderSettings::default()
        },
    );
    let mut roots = 0;
    // At the top level struson refuses `has_next`; `peek` answers an error once the input ends.
    while reader.peek().is_ok() {
        if black_box(reader.deserialize_next::<serde_json::Value>()).is_err() {
            break;
        }
        roots += 1;
    }
    roots
}

// Reader rivals: records pulled from a `Read`, each crate's own read route.
pub fn reader_sonic(input: &[u8]) -> usize {
    derived(input, "jsonl", jsonl, |batch| {
        // sonic-rs `from_reader` reads the source whole, then its stream deserializer runs.
        let mut bytes = Vec::new();
        if std::io::Read::read_to_end(&mut std::io::Cursor::new(batch), &mut bytes).is_err() {
            return 0;
        }
        many_records_sonic_on(&bytes)
    })
}
fn many_records_sonic_on(batch: &[u8]) -> usize {
    sonic_rs::Deserializer::from_slice(batch)
        .into_stream::<sonic_rs::Value>()
        .filter(Result::is_ok)
        .count()
}
pub fn reader_simd(input: &[u8]) -> usize {
    derived(input, "jsonl", jsonl, |batch| {
        let mut bytes = Vec::new();
        if std::io::Read::read_to_end(&mut std::io::Cursor::new(batch), &mut bytes).is_err() {
            return 0;
        }
        many_records_simd_on(&bytes)
    })
}
fn many_records_simd_on(batch: &[u8]) -> usize {
    let mut buf = Vec::new();
    batch
        .split(|&b| b == b'\n')
        .filter(|line| !line.iter().all(u8::is_ascii_whitespace))
        .filter(|line| {
            buf.clear();
            buf.extend_from_slice(line);
            black_box(simd_json::to_borrowed_value(&mut buf)).is_ok()
        })
        .count()
}
pub fn reader_jiter(input: &[u8]) -> usize {
    derived(input, "jsonl", jsonl, |batch| {
        let mut bytes = Vec::new();
        if std::io::Read::read_to_end(&mut std::io::Cursor::new(batch), &mut bytes).is_err() {
            return 0;
        }
        bytes
            .split(|&b| b == b'\n')
            .filter(|line| !line.iter().all(u8::is_ascii_whitespace))
            .filter(|line| black_box(jiter::JsonValue::parse(line, false)).is_ok())
            .count()
    })
}
pub fn reader_struson(input: &[u8]) -> usize {
    derived(input, "jsonl", jsonl, |batch| {
        struson_roots(std::io::Cursor::new(batch))
    })
}

// Typed rivals beyond sonic-rs and serde_json.
pub fn typed_fill_struson(input: &[u8]) -> usize {
    use struson::reader::simple::{SimpleJsonReader, ValueReader as _};
    SimpleJsonReader::new(input)
        .read_deserialize::<Vec<Record>>()
        .map_or(0, |v| v.len())
}
pub fn typed_tree_simd(input: &[u8]) -> usize {
    let mut buf = input.to_vec();
    let Ok(tree) = simd_json::to_owned_value(&mut buf) else {
        return 0;
    };
    simd_json::serde::from_refowned_value::<Vec<Record>>(&tree).map_or(0, |v| v.len())
}
pub fn typed_tree_struson(input: &[u8]) -> usize {
    crate::trees::struson(input)
        .and_then(|tree| Vec::<Record>::deserialize(&tree).ok())
        .map_or(0, |v| v.len())
}
pub fn typed_reply_simd(input: &[u8]) -> usize {
    let mut buf = input.to_vec();
    simd_json::serde::from_slice::<Transcript>(&mut buf).map_or(0, |reply| blocks(&reply))
}
pub fn typed_reply_struson(input: &[u8]) -> usize {
    use struson::reader::simple::{SimpleJsonReader, ValueReader as _};
    SimpleJsonReader::new(input)
        .read_deserialize::<Transcript>()
        .map_or(0, |reply| blocks(&reply))
}

/// Exact-number rival: struson's streaming reader hands every number over as its source text.
pub fn exact_struson(input: &[u8]) -> usize {
    use struson::reader::{JsonReader as _, JsonStreamReader, ValueType};
    let mut reader = JsonStreamReader::new(input);
    // One entry per open container, true for an object: the reader needs the name read first.
    let mut open: Vec<bool> = Vec::new();
    let mut step = || -> Result<bool, struson::reader::ReaderError> {
        if let Some(&object) = open.last() {
            if !reader.has_next()? {
                if object {
                    reader.end_object()?
                } else {
                    reader.end_array()?
                }
                open.pop();
                return Ok(open.is_empty());
            }
            if object {
                black_box(reader.next_name()?.len());
            }
        }
        match reader.peek()? {
            ValueType::Array => {
                reader.begin_array()?;
                open.push(false);
            }
            ValueType::Object => {
                reader.begin_object()?;
                open.push(true);
            }
            ValueType::Number => {
                black_box(reader.next_number_as_str()?.len());
            }
            ValueType::String => {
                black_box(reader.next_str()?.len());
            }
            ValueType::Boolean => {
                black_box(reader.next_bool()?);
            }
            ValueType::Null => reader.next_null()?,
        }
        Ok(open.is_empty())
    };
    loop {
        match step() {
            Ok(true) => break,
            Ok(false) => {}
            Err(_) => return 0,
        }
    }
    usize::from(reader.consume_trailing_whitespace().is_ok())
}

// Merge rivals: both objects parsed, the second's members written over the first, written back.
pub fn merge_sonic(input: &[u8]) -> usize {
    use sonic_rs::JsonValueMutTrait as _;
    let (Ok(mut base), Ok(patch)) = (
        sonic_rs::from_slice::<sonic_rs::Value>(input),
        sonic_rs::from_slice::<sonic_rs::Value>(input),
    ) else {
        return 0;
    };
    use sonic_rs::JsonContainerTrait as _;
    if let (Some(base), Some(patch)) = (base.as_object_mut(), patch.as_object()) {
        // sonic-rs objects iterate by reference only, so a merge clones each patch member.
        for (key, value) in patch.iter() {
            base.insert(key, value.clone());
        }
    }
    sonic_rs::to_vec(&base).map_or(0, |out| out.len())
}
pub fn merge_simd(input: &[u8]) -> usize {
    let (mut a, mut b) = (input.to_vec(), input.to_vec());
    let (Ok(mut base), Ok(patch)) = (
        simd_json::to_owned_value(&mut a),
        simd_json::to_owned_value(&mut b),
    ) else {
        return 0;
    };
    if let (simd_json::OwnedValue::Object(base), simd_json::OwnedValue::Object(patch)) =
        (&mut base, patch)
    {
        for (key, value) in patch.into_iter() {
            base.insert(key, value);
        }
    }
    simd_json::to_vec(&base).map_or(0, |out| out.len())
}
pub fn merge_struson(input: &[u8]) -> usize {
    let (Some(mut base), Some(patch)) =
        (crate::trees::struson(input), crate::trees::struson(input))
    else {
        return 0;
    };
    if let (Some(base), serde_json::Value::Object(patch)) = (base.as_object_mut(), patch) {
        base.extend(patch);
    }
    struson_write(&base)
}

/// struson writes a serde value through its own writer into a reused buffer.
fn struson_write(value: &serde_json::Value) -> usize {
    use struson::writer::simple::{SimpleJsonWriter, ValueWriter as _};
    thread_local! {
        static OUT: RefCell<Vec<u8>> = const { RefCell::new(Vec::new()) };
    }
    OUT.with(|out| {
        let mut out = out.borrow_mut();
        out.clear();
        SimpleJsonWriter::new(&mut *out)
            .write_serialize(value)
            .map_or(0, |()| out.len())
    })
}
pub fn write_back_struson(input: &[u8]) -> usize {
    crate::trees::struson(input).map_or(0, |value| struson_write(&value))
}
pub fn write_only_struson(input: &[u8]) -> usize {
    thread_local! {
        static TREE: Held<serde_json::Value> = const { RefCell::new(None) };
    }
    write_held(
        &TREE,
        input,
        |bytes| crate::trees::struson(bytes),
        |value, out| {
            use struson::writer::simple::{SimpleJsonWriter, ValueWriter as _};
            SimpleJsonWriter::new(&mut *out)
                .write_serialize(value)
                .is_ok()
        },
    )
}

/// An empty-path lookup can stop after the first value. Compare with whole-document
/// skip only when the input contains one complete root and the returned span covers it.
pub fn skip_evidence(subject: &str, input: &[u8], answer: usize) -> Option<bool> {
    crate::SKIPS.iter().find(|call| call.name == subject)?;
    let span = subject == "sonic-rs-skip";
    let complete = serde_json::from_slice::<serde::de::IgnoredAny>(input).is_ok();
    Some(complete && answer == if span { input.trim_ascii().len() } else { 1 })
}

// Rival-suite coverage. Three jobs, each its own delivery:
// `skip` checks a whole document and keeps nothing (jiter `jiter_skip`); `iter` pulls and decodes
// every token without building a tree (jiter `jiter_iter_*`, a generic walk over the same calls);
// `serde-value` materialises a foreign `serde_json::Value` (sonic-rs `to_serdejson_value`).

/// jiter `next_skip` over the whole document, then `finish` (trailing content refused).
pub fn skip_jiter(input: &[u8]) -> usize {
    let mut j = jiter::Jiter::new(input);
    usize::from(j.next_skip().is_ok() && j.finish().is_ok())
}
/// sonic-rs `get` with an empty path: skips the whole root and hands back its raw span.
pub fn skip_sonic(input: &[u8]) -> usize {
    let empty: &[&str] = &[];
    sonic_rs::get(input, empty).map_or(0, |v| std::hint::black_box(v.as_raw_str().len()).max(1))
}

macro_rules! jiter_walk {
    ($name:ident, $krate:path) => {
        /// Pulls every token of the document and decodes it (strings, numbers, keys), building
        /// nothing; returns the token count.
        pub fn $name(input: &[u8]) -> usize {
            use $krate as j;
            fn value(it: &mut j::Jiter<'_>, peek: j::Peek, n: &mut usize) -> Option<()> {
                *n += 1;
                match peek {
                    j::Peek::Null => it.known_null().ok()?,
                    j::Peek::True | j::Peek::False => {
                        std::hint::black_box(it.known_bool(peek).ok()?);
                    }
                    j::Peek::String => {
                        std::hint::black_box(it.known_str().ok()?.len());
                    }
                    j::Peek::Array => {
                        let mut next = it.known_array().ok()?;
                        while let Some(p) = next {
                            value(it, p, n)?;
                            next = it.array_step().ok()?;
                        }
                    }
                    j::Peek::Object => {
                        let mut key = it.known_object().ok()?.map(str::len);
                        while let Some(len) = key {
                            std::hint::black_box(len);
                            let p = it.peek().ok()?;
                            value(it, p, n)?;
                            key = it.next_key().ok()?.map(str::len);
                        }
                    }
                    _ => {
                        std::hint::black_box(it.known_number(peek).ok()?);
                    }
                }
                Some(())
            }
            let mut it = j::Jiter::new(input);
            let mut n = 0;
            let Ok(peek) = it.peek() else { return 0 };
            if value(&mut it, peek, &mut n).is_none() || it.finish().is_err() {
                return 0;
            }
            n
        }
    };
}
jiter_walk!(iter_jiter, jiter);

/// Our typed route into a `serde_json::Value`.
pub fn serde_value_ours(input: &[u8]) -> usize {
    partial_json_repair::from_slice::<serde_json::Value>(input)
        .map_or(0, |v| usize::from(!std::hint::black_box(v).is_null()) + 1)
}
/// serde_json's own `from_slice` into its `Value`.
pub fn serde_value_serde(input: &[u8]) -> usize {
    serde_json::from_slice::<serde_json::Value>(input)
        .map_or(0, |v| usize::from(!std::hint::black_box(v).is_null()) + 1)
}
/// sonic-rs deserialising into a `serde_json::Value` (`sonic_rs_to_serdejson_value`).
pub fn serde_value_sonic(input: &[u8]) -> usize {
    sonic_rs::from_slice::<serde_json::Value>(input)
        .map_or(0, |v| usize::from(!std::hint::black_box(v).is_null()) + 1)
}
/// simd-json deserialising into a `serde_json::Value`; it rewrites its buffer, so the copy counts.
pub fn serde_value_simd(input: &[u8]) -> usize {
    simd_json::serde::from_slice::<serde_json::Value>(&mut input.to_vec())
        .map_or(0, |v| usize::from(!std::hint::black_box(v).is_null()) + 1)
}

// jiter through its optional `serde` feature (`jiter::serde::from_slice`, jiter `src/serde.rs`).
pub fn typed_fill_jiter(input: &[u8]) -> usize {
    jiter::serde::from_slice::<Vec<Record>>(input).map_or(0, |v| v.len())
}
pub fn typed_reply_jiter(input: &[u8]) -> usize {
    jiter::serde::from_slice::<Transcript>(input).map_or(0, |reply| blocks(&reply))
}
pub fn serde_value_jiter(input: &[u8]) -> usize {
    jiter::serde::from_slice::<serde_json::Value>(input)
        .map_or(0, |v| usize::from(!std::hint::black_box(v).is_null()) + 1)
}
/// struson through its serde reader into a `serde_json::Value`.
pub fn serde_value_struson(input: &[u8]) -> usize {
    use struson::reader::simple::{SimpleJsonReader, ValueReader as _};
    SimpleJsonReader::new(input)
        .read_deserialize::<serde_json::Value>()
        .map_or(0, |v| usize::from(!std::hint::black_box(v).is_null()) + 1)
}

// rsonpath's benchmark queries (`rsonpath-benchmarks/benches/main.rs`) on the files they run on:
// each a job whose every subject answers the same query (BENCH-COVERAGE). Indexed by `J`, so one
// generic subject per crate serves them all; per-query state lives in arrays, since a `static`
// inside a generic function is shared by every instantiation.
use crate::trees::Q;
pub const QUERIES: &[(&str, &str, &[Q])] = &[
    (
        "rs-canada-second",
        "$.features[*].geometry.coordinates[*][*][1]",
        &[
            Q::Key("features"),
            Q::Any,
            Q::Key("geometry"),
            Q::Key("coordinates"),
            Q::Any,
            Q::Any,
            Q::Index(1),
        ],
    ),
    (
        "rs-canada-coord",
        "$..coordinates[476][1446][1]",
        &[
            Q::Desc,
            Q::Key("coordinates"),
            Q::Index(476),
            Q::Index(1446),
            Q::Index(1),
        ],
    ),
    (
        "rs-citm-seat",
        "$..seatCategoryId",
        &[Q::Desc, Q::Key("seatCategoryId")],
    ),
    (
        "rs-twitter-count",
        "$.search_metadata.count",
        &[Q::Key("search_metadata"), Q::Key("count")],
    ),
    (
        "rs-twitter-any-count",
        "$..count",
        &[Q::Desc, Q::Key("count")],
    ),
    (
        "rs-user-mention",
        "$..entities.user_mentions[1]",
        &[
            Q::Desc,
            Q::Key("entities"),
            Q::Key("user_mentions"),
            Q::Index(1),
        ],
    ),
    ("rs-first-index", "$..[0]", &[Q::Desc, Q::Index(0)]),
    (
        "rs-ast-nested-inner",
        "$..inner..inner..type.qualType",
        &[
            Q::Desc,
            Q::Key("inner"),
            Q::Desc,
            Q::Key("inner"),
            Q::Desc,
            Q::Key("type"),
            Q::Key("qualType"),
        ],
    ),
    (
        "rs-ast-inner-first",
        "$..inner[0]",
        &[Q::Desc, Q::Key("inner"), Q::Index(0)],
    ),
    (
        "rs-bestbuy-video",
        "$.products[*].videoChapters",
        &[Q::Key("products"), Q::Any, Q::Key("videoChapters")],
    ),
    (
        "rs-bestbuy-any-video",
        "$..videoChapters",
        &[Q::Desc, Q::Key("videoChapters")],
    ),
    ("rs-bestbuy-all", "$..*", &[Q::Desc, Q::Any]),
    (
        "rs-google-steps",
        "$[*].routes[*].legs[*].steps[*].distance.text",
        &[
            Q::Any,
            Q::Key("routes"),
            Q::Any,
            Q::Key("legs"),
            Q::Any,
            Q::Key("steps"),
            Q::Any,
            Q::Key("distance"),
            Q::Key("text"),
        ],
    ),
    (
        "rs-google-modes",
        "$[*].available_travel_modes",
        &[Q::Any, Q::Key("available_travel_modes")],
    ),
    (
        "rs-google-any-modes",
        "$..available_travel_modes",
        &[Q::Desc, Q::Key("available_travel_modes")],
    ),
    (
        "rs-walmart-names",
        "$.items[*].name",
        &[Q::Key("items"), Q::Any, Q::Key("name")],
    ),
    // A key near the end of long objects: a walk that steps from member to member pays for each here,
    // and none of rsonpath's own queries shows it.
    (
        "rs-walmart-stock",
        "$.items[*].stock",
        &[Q::Key("items"), Q::Any, Q::Key("stock")],
    ),
];

fn our_segments(steps: &[Q]) -> Vec<Segment<'static>> {
    steps
        .iter()
        .map(|step| match *step {
            Q::Key(k) => key(k),
            Q::Index(at) => Segment::Index(at),
            Q::Any => Segment::Any,
            Q::Desc => Segment::AnyDepth,
        })
        .collect()
}

pub fn query_ours<const J: usize>(input: &[u8]) -> usize {
    thread_local! {
        static PARSERS: Vec<partial_json_repair::AzaJsonSelectedParser> =
            QUERIES.iter().map(|(_, _, steps)| selected(vec![our_segments(steps)])).collect();
    }
    PARSERS.with(|parsers| select_count(&parsers[J], input))
}
macro_rules! query_trees {
    ($($name:ident => $parse:ident;)*) => {$(
        pub fn $name<const J: usize>(input: &[u8]) -> usize {
            tree_jobs!(@with $parse, input, |v| crate::trees::query(v, QUERIES[J].2))
        }
    )*};
}
query_trees! {
    query_sonic => sonic;
    query_serde => serde;
    query_simd => simd;
    query_jiter => jiter;
    query_struson => struson;
}
pub fn query_rsonpath<const J: usize>(input: &[u8]) -> usize {
    use rsonpath::engine::{Compiler, Engine, RsonpathEngine};
    thread_local! {
        static ENGINES: Vec<RsonpathEngine> = QUERIES
            .iter()
            .map(|(_, q, _)| RsonpathEngine::compile_query(&rsonpath_syntax::parse(q).expect("query")).expect("compiled"))
            .collect();
    }
    ENGINES.with(|engines| {
        let mut matches = Vec::new();
        if engines[J]
            .matches(&rsonpath::input::BorrowedBytes::new(input), &mut matches)
            .is_err()
        {
            return 0;
        }
        if text_mode() {
            for hit in &matches {
                let _ = std::hint::black_box(
                    serde_json::from_slice::<serde_json::Value>(hit.bytes()).map(|v| v.to_string()),
                );
            }
        }
        matches.len() + 1
    })
}
// JSONPath returns one entry per matching path. The selection API delivers each location
// once. Charge merging to queries with overlapping descent, before writing any text.
fn distinct_hits<'a>(hits: impl Iterator<Item = &'a serde_json::Value>) -> usize {
    let mut seen = std::collections::HashSet::new();
    let text = text_mode();
    for hit in hits {
        if seen.insert(std::ptr::from_ref(hit)) && text {
            std::hint::black_box(hit.to_string());
        }
    }
    seen.len() + 1
}

fn overlaps(j: usize) -> bool {
    QUERIES[j]
        .2
        .iter()
        .filter(|s| matches!(s, Q::Desc))
        .nth(1)
        .is_some()
}

pub fn query_serde_path<const J: usize>(input: &[u8]) -> usize {
    thread_local! {
        static PATHS: Vec<serde_json_path::JsonPath> =
            QUERIES.iter().map(|(_, q, _)| serde_json_path::JsonPath::parse(q).expect("query")).collect();
    }
    let Ok(value) = serde_json::from_slice::<serde_json::Value>(input) else {
        return 0;
    };
    PATHS.with(|paths| {
        let hits = paths[J].query(&value);
        if overlaps(J) {
            return distinct_hits(hits.iter().copied());
        }
        if text_mode() {
            for hit in hits.iter() {
                std::hint::black_box(hit.to_string());
            }
        }
        hits.len() + 1
    })
}
pub fn query_jsonpath_rust<const J: usize>(input: &[u8]) -> usize {
    use jsonpath_rust::JsonPath;
    let Ok(value) = serde_json::from_slice::<serde_json::Value>(input) else {
        return 0;
    };
    let Ok(hits) = value.query(QUERIES[J].1) else {
        return 0;
    };
    if overlaps(J) {
        return distinct_hits(hits.into_iter());
    }
    if text_mode() {
        for hit in &hits {
            std::hint::black_box(hit.to_string());
        }
    }
    hits.len() + 1
}
