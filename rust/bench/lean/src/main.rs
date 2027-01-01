//! `profile:<subject>:<case>` over a case file the main bench dumped (`dump:<dir>`, named in
//! `PJR_BENCH_CASES`), counted exactly as the main bench counts (`PJR_PROFILE_MS`,
//! `PJR_PROFILE_CALLS`, one JSON line with `calls`), so `insn.ts --lean` can set each row beside
//! its main-bench twin. Fixed chunks default to 4096 bytes. Named plans live in the main bench.

use partial_json_repair::{AzaJsonParser, AzaJsonStreamParser, AzaJsonString};
use std::alloc::{GlobalAlloc, Layout, System};
use std::hint::black_box;
use std::sync::atomic::{AtomicU64, Ordering::Relaxed};
use std::time::{Duration, Instant};

mod rusage;
#[cfg(feature = "jobs")]
mod serde_reads;

/// Counts what a call asks of the allocator, for the memory columns of `balance.ts`.
struct Counted;
static ALLOCS: AtomicU64 = AtomicU64::new(0);
static ALLOCATED: AtomicU64 = AtomicU64::new(0);

// SAFETY: every call goes to the system allocator unchanged.
unsafe impl GlobalAlloc for Counted {
    unsafe fn alloc(&self, layout: Layout) -> *mut u8 {
        ALLOCS.fetch_add(1, Relaxed);
        ALLOCATED.fetch_add(layout.size() as u64, Relaxed);
        unsafe { System.alloc(layout) }
    }
    unsafe fn dealloc(&self, at: *mut u8, layout: Layout) {
        unsafe { System.dealloc(at, layout) }
    }
    unsafe fn realloc(&self, at: *mut u8, layout: Layout, size: usize) -> *mut u8 {
        ALLOCS.fetch_add(1, Relaxed);
        ALLOCATED.fetch_add(size as u64, Relaxed);
        unsafe { System.realloc(at, layout, size) }
    }
}

#[global_allocator]
static COUNTED: Counted = Counted;

fn parse(input: &[u8]) -> usize {
    usize::from(AzaJsonParser::default().parse(input).is_ok())
}

fn repair(input: &[u8]) -> usize {
    AzaJsonParser::default()
        .repair(input)
        .map_or(0, |fixed| match fixed.value {
            AzaJsonString::Text(text) => text.len(),
            AzaJsonString::Wtf8(_) => 0,
        })
}

fn many(input: &[u8]) -> usize {
    let parser = AzaJsonParser::default();
    // A refused record is an outcome too, and a case may hold nothing else.
    parser.parse_many(input).count()
}

/// Records pulled from a source that is read in blocks.
#[cfg(feature = "jobs")]
fn reader(input: &[u8]) -> usize {
    let blocks = partial_json_repair::read_chunks(std::io::Cursor::new(input));
    let records = AzaJsonParser::default().parse_stream(blocks);
    records.filter(Result::is_ok).count()
}

// The same boundaries must drive the answer and timed calls. Only an
// explicit argument changes them, so an exported variable cannot change balance.
static CHUNK: std::sync::LazyLock<usize> = std::sync::LazyLock::new(|| {
    std::env::args().nth(2).map_or(4096, |size| {
        size.parse::<std::num::NonZeroUsize>()
            .expect("chunk size must be a positive byte count")
            .get()
    })
});

fn stream(input: &[u8]) -> usize {
    let mut stream = AzaJsonStreamParser::new(AzaJsonParser::default());
    let mut values = 0;
    for chunk in input.chunks(*CHUNK) {
        values += stream.feed(chunk).filter(Result::is_ok).count();
    }
    values + stream.end().filter(Result::is_ok).count()
}

fn view(input: &[u8]) -> usize {
    let mut stream = AzaJsonStreamParser::new(AzaJsonParser::default()).viewed();
    let mut seen = 0;
    for chunk in input.chunks(*CHUNK) {
        seen += stream.feed(chunk).count();
        seen += usize::from(matches!(stream.view(), Ok(Some(_))));
    }
    seen + stream.end().count()
}

/// The shape of each record of a log: its keys and the kinds of its values.
#[cfg(feature = "jobs")]
fn record_shapes(input: &[u8]) -> usize {
    let text = std::str::from_utf8(input).expect("a log");
    let mut shapes = partial_json_repair::AzaJsonRecordShapes::default();
    let lines = text.lines().filter(|line| !line.is_empty());
    let seen: std::collections::HashSet<u64> = lines
        .map(|line| shapes.fingerprint(line, &["type"]))
        .collect();
    seen.len()
}

/// One field of each record of a log.
#[cfg(feature = "jobs")]
fn select_each(input: &[u8]) -> usize {
    use partial_json_repair::AzaJsonPathSegment as Segment;
    let types = AzaJsonParser::default().select(vec![vec![Segment::Key("type".into())]]);
    let types = types.expect("a path");
    types.parse_many(input).filter(Result::is_ok).count()
}

/// One field of each line of a log, each line looked at alone and the field read.
#[cfg(feature = "jobs")]
fn get_each(input: &[u8]) -> usize {
    use partial_json_repair::{AzaJsonGot, AzaJsonPathSegment as Segment};
    let types = AzaJsonParser::default().select(vec![vec![Segment::Key("type".into())]]);
    let types = types.expect("a path");
    let text = std::str::from_utf8(input).expect("a log");
    text.lines()
        .filter(|line| match types.get(line.as_bytes()) {
            AzaJsonGot::Lazy(found) => found.read().root().text().is_some(),
            AzaJsonGot::Recovered(_) => false,
        })
        .count()
}

/// [`get_each`] by a caller who takes the first match, and reads neither it nor the rest.
#[cfg(feature = "jobs")]
fn get_first(input: &[u8]) -> usize {
    use partial_json_repair::{AzaJsonGot, AzaJsonPathSegment as Segment};
    let types = AzaJsonParser::default().select(vec![vec![Segment::Key("type".into())]]);
    let types = types.expect("a path").stop_after_matches();
    let text = std::str::from_utf8(input).expect("a log");
    text.lines()
        .filter(|line| matches!(types.get(line.as_bytes()), AzaJsonGot::Lazy(_)))
        .count()
}

/// The text of every post, and one number behind all of them, which skips the rest.
#[cfg(feature = "jobs")]
fn search<const LAST: bool>(input: &[u8]) -> usize {
    use partial_json_repair::{
        AzaJsonGot, AzaJsonPathSegment as Segment, AzaJsonQueried, AzaJsonSelectedParser,
    };
    thread_local! {
        static SEARCHES: [AzaJsonSelectedParser; 2] = {
            let key = |name: &'static str| Segment::Key(name.into());
            [
                vec![key("statuses"), Segment::Any, key("text")],
                vec![key("search_metadata"), key("count")],
            ]
            .map(|path| AzaJsonParser::default().select(vec![path]).expect("a path"))
        };
    }
    SEARCHES.with(|[texts, last]| {
        if LAST {
            return usize::from(matches!(last.get(input), AzaJsonGot::Lazy(_)));
        }
        match texts.query(input) {
            AzaJsonQueried::Tree(hits) => hits.len(),
            AzaJsonQueried::Recovered(_) => 0,
        }
    })
}

/// Hands over each value one path names, with no list of them: the second number of each point of a map,
/// which leads through nearly all of its text, everything below the root, what stands under a rare name, or
/// the types below nodes of a syntax tree nested in each other.
#[cfg(feature = "jobs")]
fn each<const PATH: usize>(input: &[u8]) -> usize {
    use partial_json_repair::{AzaJsonPathSegment as Segment, AzaJsonSelectedParser};
    thread_local! {
        static PATHS: [AzaJsonSelectedParser; 4] = {
            let key = |name: &'static str| Segment::Key(name.into());
            [
                vec![
                    key("features"), Segment::Any, key("geometry"), key("coordinates"),
                    Segment::Any, Segment::Any, Segment::Index(1),
                ],
                vec![Segment::AnyDepth, Segment::Any],
                vec![Segment::AnyDepth, key("content")],
                vec![
                    Segment::AnyDepth, key("inner"), Segment::AnyDepth, key("inner"),
                    Segment::AnyDepth, key("type"), key("qualType"),
                ],
            ]
            .map(|path| AzaJsonParser::default().select(vec![path]).expect("a path"))
        };
    }
    let mut found = 0;
    let recovered = PATHS.with(|paths| {
        let each = |value: partial_json_repair::AzaJson<'_>| {
            black_box(value);
            found += 1;
        };
        paths[PATH].for_each_match(input, each).is_some()
    });
    if recovered { 0 } else { found }
}

/// The values at the path a run names, `path=*.meta.n`: its steps between points. `*` is every child, no
/// text any depth, a number an item, `a-b` a slice, `^a` the keys that start so and `=a` a text equal to it.
/// `textpath=` writes each of them as JSON.
#[cfg(feature = "jobs")]
fn path<const TEXT: bool>(input: &[u8]) -> usize {
    use partial_json_repair::{
        AzaJsonKeyPattern, AzaJsonPathSegment as Segment, AzaJsonSelectedParser, AzaJsonValueTest,
    };
    static PATH: std::sync::LazyLock<AzaJsonSelectedParser> = std::sync::LazyLock::new(|| {
        let run = std::env::args().nth(1).unwrap_or_default();
        let (_, path) = run.split_once("path=").expect("a path");
        let path = path.split_once(':').expect("a case").0;
        let step = |step: &str| -> Segment<'static> {
            let index = |text: &str| text.parse::<usize>().ok();
            match step.as_bytes() {
                [] => Segment::AnyDepth,
                b"*" => Segment::Any,
                [b'^', ..] => {
                    Segment::KeyPattern(AzaJsonKeyPattern::Prefix(step[1..].to_owned().into()))
                }
                [b'=', ..] => {
                    Segment::ValueTest(AzaJsonValueTest::Equals(step[1..].to_owned().into()))
                }
                _ => match step.split_once('-').map(|(a, b)| (index(a), index(b))) {
                    Some((Some(from), to)) => Segment::Slice { from, to },
                    _ => index(step)
                        .map_or_else(|| Segment::Key(step.to_owned().into()), Segment::Index),
                },
            }
        };
        let steps = path.split('.').map(step).collect();
        AzaJsonParser::default()
            .select(vec![steps])
            .expect("a path")
    });
    let mut found = 0;
    let recovered = PATH.for_each_match(input, |value| {
        if TEXT {
            let _ = black_box(partial_json_repair::to_string(&value));
        } else {
            black_box(value);
        }
        found += 1;
    });
    if recovered.is_some() { 0 } else { found }
}

/// The text as a JavaScript host holds it. `LONE`: half a surrogate pair stands in its first string.
#[cfg(feature = "jobs")]
fn units<const LONE: bool>(input: &[u8]) -> &'static [u16] {
    static UNITS: std::sync::OnceLock<Vec<u16>> = std::sync::OnceLock::new();
    black_box(UNITS.get_or_init(|| {
        let text = std::str::from_utf8(input).expect("text");
        let mut units: Vec<u16> = text.encode_utf16().collect();
        if LONE {
            let quote = units.iter().position(|&unit| unit == u16::from(b'"'));
            units.insert(quote.expect("a string") + 1, 0xD83D);
        }
        units
    }))
}

#[cfg(feature = "jobs")]
fn utf16<const LONE: bool>(input: &[u8]) -> usize {
    let input = partial_json_repair::AzaJsonUtf16::new(units::<LONE>(input));
    usize::from(AzaJsonParser::default().parse(&input).is_ok())
}

#[cfg(feature = "jobs")]
fn utf16_stream(input: &[u8]) -> usize {
    let mut stream = AzaJsonStreamParser::new(AzaJsonParser::default());
    let mut values = 0;
    for chunk in units::<false>(input).chunks(*CHUNK) {
        values += stream.feed(chunk).filter(Result::is_ok).count();
    }
    values + stream.end().filter(Result::is_ok).count()
}

#[cfg(feature = "jobs")]
fn utf16_view<const LONE: bool>(input: &[u8]) -> usize {
    let mut stream = AzaJsonStreamParser::new(AzaJsonParser::default()).viewed();
    let mut seen = 0;
    for chunk in units::<LONE>(input).chunks(*CHUNK) {
        seen += stream.feed(chunk).count();
        seen += usize::from(matches!(stream.view(), Ok(Some(_))));
    }
    seen + stream.end().count()
}

/// The document of the first `text`, read once.
#[cfg(feature = "jobs")]
fn kept(text: impl FnOnce() -> Vec<u8>) -> &'static partial_json_repair::AzaJsonDocument<'static> {
    static READ: std::sync::OnceLock<partial_json_repair::AzaJsonDocument<'static>> =
        std::sync::OnceLock::new();
    READ.get_or_init(
        || match AzaJsonParser::default().parse(&*Vec::leak(text())) {
            Ok(read) => read.value,
            Err(_) => panic!("a document"),
        },
    )
}

#[cfg(feature = "jobs")]
fn write(input: &[u8]) -> usize {
    let read = kept(|| input.to_vec());
    partial_json_repair::to_string(&read.root()).map_or(0, |text| text.len())
}

/// Every record of a list as a text of its own.
#[cfg(feature = "jobs")]
fn write_each(input: &[u8]) -> usize {
    let records = kept(|| input.to_vec()).root().get("statuses");
    let records = records.expect("records");
    (0..)
        .map_while(|nth| black_box(partial_json_repair::to_string(&records.item(nth)?).ok()))
        .map(|text| text.len())
        .sum()
}

/// One value six steps down, named by a pointer.
#[cfg(feature = "jobs")]
fn pointer(input: &[u8]) -> usize {
    let root = kept(|| input.to_vec()).root();
    let id = root.pointer("/statuses/4/entities/media/0/source_status_id_str");
    id.and_then(|id| id.text()).map_or(0, |id| id.len())
}

/// A thousand records, each asked for its number, found by its place in a list or by its name.
#[cfg(feature = "jobs")]
fn records<const NAMED: bool>(_: &[u8]) -> usize {
    use partial_json_repair::{AzaJson, AzaJsonNumber};
    static NAMES: std::sync::LazyLock<Vec<String>> =
        std::sync::LazyLock::new(|| (0..1000).map(|nth| format!("user-{nth}")).collect());
    let all = kept(|| {
        let records: Vec<_> = (NAMES.iter().enumerate())
            .map(|(nth, name)| {
                let name = if NAMED {
                    format!("{name:?}:")
                } else {
                    String::new()
                };
                format!(r#"{name}{{"id":{nth},"name":"user {nth}","tags":["a","b"]}}"#)
            })
            .collect();
        let (open, close) = if NAMED { ('{', '}') } else { ('[', ']') };
        format!("{open}{}{close}", records.join(",")).into_bytes()
    });
    let right = NAMES.iter().enumerate().filter(|&(nth, name)| {
        let root = all.root();
        let record = if NAMED {
            root.get(name)
        } else {
            root.item(nth)
        };
        let id = record.and_then(|record| record.get("id"));
        matches!(id, Some(AzaJson::Number(AzaJsonNumber::Double(id))) if id == nth as f64)
    });
    right.count()
}

/// Sets one member of the root ten times and keeps every version.
#[cfg(feature = "jobs")]
fn change(input: &[u8]) -> usize {
    let mut value = partial_json_repair::AzaJsonEditable::from(kept(|| input.to_vec()).clone());
    let versions: [_; 10] = std::array::from_fn(|nth| {
        value.insert("inserted", nth as i64);
        value.clone()
    });
    black_box(&versions).len()
}

/// Changes one member four steps down and writes the document.
#[cfg(feature = "jobs")]
fn change_and_write(input: &[u8]) -> usize {
    let mut value = partial_json_repair::AzaJsonEditable::from(kept(|| input.to_vec()).clone());
    let retweets = value.pointer_mut("/statuses/4/retweet_count");
    *retweets.expect("a tweet") = 7_i64.into();
    partial_json_repair::to_string(&value).map_or(0, |text| text.len())
}

/// An array of a hundred numbers.
#[cfg(feature = "jobs")]
fn push(_: &[u8]) -> usize {
    let mut array = partial_json_repair::AzaJsonEditable::array();
    for item in 0..100_i64 {
        array.push(black_box(item));
    }
    black_box(&array);
    100
}

/// An object of a thousand members.
#[cfg(feature = "jobs")]
fn build(_: &[u8]) -> usize {
    let mut object = partial_json_repair::AzaJsonEditable::object();
    for key in 0..1000 {
        object.insert(key.to_string(), true);
    }
    black_box(&object);
    1000
}

fn main() {
    // Argument parsing allocates. Keep it outside first-call accounting.
    std::sync::LazyLock::force(&CHUNK);
    let arg = std::env::args().nth(1).unwrap_or_default();
    if let Some(subject) = arg.strip_prefix("answer:") {
        let input = std::io::read_to_string(std::io::stdin()).expect("generated source");
        answer(subject, input.as_bytes());
        return;
    }
    let Some(spec) = arg.strip_prefix("profile:") else {
        eprintln!(
            "usage: rust-lean profile:<ours|ours-repair|ours-many|ours-stream|ours-view>:<case>"
        );
        std::process::exit(2);
    };
    let (subject, case) = spec.split_once(':').unwrap_or((spec, ""));
    // Capture the function name before coercing it to a pointer.
    macro_rules! bind {
        ($run:path) => {
            ($run as fn(&[u8]) -> usize, stringify!($run))
        };
    }
    let (run, adapter) = match subject {
        "ours" => bind!(parse),
        #[cfg(feature = "jobs")]
        "ours-converted" => bind!(serde_reads::converted),
        #[cfg(feature = "jobs")]
        "ours-walked" => bind!(serde_reads::walked),
        #[cfg(feature = "jobs")]
        "ours-gather" => bind!(serde_reads::gathered),
        #[cfg(feature = "jobs")]
        "ours-iter" => bind!(serde_reads::iter),
        #[cfg(feature = "jobs")]
        "ours-skip" => bind!(serde_reads::skip),
        #[cfg(feature = "jobs")]
        "ours-typed" => bind!(serde_reads::typed),
        #[cfg(feature = "jobs")]
        "ours-records" => bind!(serde_reads::records),
        "ours-repair" => bind!(repair),
        "ours-many" => bind!(many),
        #[cfg(feature = "jobs")]
        "ours-reader" => bind!(reader),
        "ours-stream" => bind!(stream),
        "ours-view" => bind!(view),
        #[cfg(feature = "jobs")]
        "ours-texts" => (search::<false> as fn(&[u8]) -> usize, "search"),
        #[cfg(feature = "jobs")]
        "ours-last" => (search::<true> as fn(&[u8]) -> usize, "search"),
        #[cfg(feature = "jobs")]
        "ours-everything" => (each::<1> as fn(&[u8]) -> usize, "each"),
        #[cfg(feature = "jobs")]
        "ours-contents" => (each::<2> as fn(&[u8]) -> usize, "each"),
        #[cfg(feature = "jobs")]
        "ours-nested" => (each::<3> as fn(&[u8]) -> usize, "each"),
        #[cfg(feature = "jobs")]
        "ours-points" => (each::<0> as fn(&[u8]) -> usize, "each"),
        #[cfg(feature = "jobs")]
        named if named.starts_with("path=") => (path::<false> as fn(&[u8]) -> usize, "path"),
        #[cfg(feature = "jobs")]
        named if named.starts_with("textpath=") => (path::<true> as fn(&[u8]) -> usize, "path"),
        #[cfg(feature = "jobs")]
        "ours-record-shape" => bind!(record_shapes),
        #[cfg(feature = "jobs")]
        "ours-select" => bind!(select_each),
        #[cfg(feature = "jobs")]
        "ours-get-each" => bind!(get_each),
        #[cfg(feature = "jobs")]
        "ours-get-first" => bind!(get_first),
        #[cfg(feature = "jobs")]
        "ours-utf16" => (utf16::<false> as fn(&[u8]) -> usize, "utf16"),
        #[cfg(feature = "jobs")]
        "ours-lone" => (utf16::<true> as fn(&[u8]) -> usize, "utf16"),
        #[cfg(feature = "jobs")]
        "ours-utf16-stream" => bind!(utf16_stream),
        #[cfg(feature = "jobs")]
        "ours-utf16-view" => (utf16_view::<false> as fn(&[u8]) -> usize, "utf16_view"),
        #[cfg(feature = "jobs")]
        "ours-lone-view" => (utf16_view::<true> as fn(&[u8]) -> usize, "utf16_view"),
        // Wide vectors can lower the clock of the core for what runs next.
        #[cfg(feature = "jobs")]
        "ours-last-parse" => (
            (|input| search::<true>(input) + parse(input)) as fn(&[u8]) -> usize,
            "search and parse",
        ),
        #[cfg(feature = "jobs")]
        "ours-write" => bind!(write),
        #[cfg(feature = "jobs")]
        "ours-write-each" => bind!(write_each),
        #[cfg(feature = "jobs")]
        "ours-pointer" => bind!(pointer),
        #[cfg(feature = "jobs")]
        "ours-change" => bind!(change),
        #[cfg(feature = "jobs")]
        "ours-change-write" => bind!(change_and_write),
        #[cfg(feature = "jobs")]
        "ours-push" => bind!(push),
        #[cfg(feature = "jobs")]
        "ours-build" => bind!(build),
        #[cfg(feature = "jobs")]
        "ours-items" => (records::<false> as fn(&[u8]) -> usize, "records"),
        #[cfg(feature = "jobs")]
        "ours-members" => (records::<true> as fn(&[u8]) -> usize, "records"),
        other => {
            eprintln!("unknown lean subject {other}");
            std::process::exit(2);
        }
    };
    let dir =
        std::env::var("PJR_BENCH_CASES").expect("PJR_BENCH_CASES: the main bench's dump directory");
    let doc = std::fs::read(format!("{dir}/{}.json", case.replace('/', "-"))).expect("case file");
    let span = std::env::var("PJR_PROFILE_MS")
        .ok()
        .and_then(|ms| ms.parse().ok())
        .map_or(Duration::from_secs(5), Duration::from_millis);
    let limit: Option<u64> = std::env::var("PJR_PROFILE_CALLS")
        .ok()
        .and_then(|n| n.parse().ok());
    // The first call alone: later ones reuse the buffers it left behind.
    let before = (ALLOCS.load(Relaxed), ALLOCATED.load(Relaxed));
    let answer = black_box(run(black_box(&doc)));
    let ok = answer != 0;
    let allocs = ALLOCS.load(Relaxed) - before.0;
    let allocated = ALLOCATED.load(Relaxed) - before.1;
    if std::env::var_os("PJR_LEAST").is_some() {
        let least = rusage::least(|| {
            black_box(run(black_box(&doc)));
        });
        let (insn, cycles) = least.expect("counters of this system");
        println!(
            r#"{{"subject":"{subject}","case":"{case}","insn":{insn:.1},"cycles":{cycles:.1},"allocs":{allocs},"allocated":{allocated},"answer":{answer},"ok":{ok}}}"#
        );
        return;
    }
    let first = rusage::rusage();
    let start = Instant::now();
    let deadline = start + span;
    let mut calls = 0u64;
    while limit.map_or_else(|| Instant::now() < deadline, |limit| calls < limit) {
        black_box(run(black_box(&doc)));
        calls += 1;
    }
    let nanos = start.elapsed().as_nanos();
    let last = rusage::rusage();
    let counts = if first.0 > 0 && last.0 > first.0 && last.1 > first.1 {
        format!(
            r#","loopInsn":{},"loopCycles":{}"#,
            last.0 - first.0,
            last.1 - first.1
        )
    } else {
        String::new()
    };
    println!(
        r#"{{"subject":"{subject}","adapter":"{adapter}","case":"{case}","calls":{calls},"feed":{},"bytes":{},"nanos":{nanos},"allocs":{allocs},"allocated":{allocated},"answer":{answer},"ok":{ok}{counts}}}"#,
        *CHUNK,
        doc.len()
    );
}

// The conformance serializer would enable features this consumer excludes.
fn view_pair(
    snapshot: partial_json_repair::AzaJsonSnapshot<partial_json_repair::AzaJsonDocument<'_>>,
) -> Option<String> {
    use partial_json_repair::{AzaJson, AzaJsonPathStep, stringify};
    if snapshot.value_index != 0 || !snapshot.completion.limited.is_empty() {
        return None;
    }
    let value = stringify(snapshot.value.root()).ok()?;
    if !value.replaced.is_empty() {
        return None;
    }
    let Some(cut) = snapshot.completion.cut.clone() else {
        return Some(format!("[{},null]", value.text));
    };
    let mut path = Vec::new();
    for step in cut.path {
        path.push(match step {
            AzaJsonPathStep::Key(AzaJsonString::Text(name)) => {
                stringify(AzaJson::String((&*name).into())).ok()?.text
            }
            AzaJsonPathStep::Key(AzaJsonString::Wtf8(_)) => return None,
            AzaJsonPathStep::Index(index) => index.to_string(),
        });
    }
    let mut extra = String::new();
    if let Some(text) = cut.text {
        extra = format!(
            r#","text":{}"#,
            stringify(AzaJson::String(text.as_str().into())).ok()?.text
        );
    }
    Some(format!(
        r#"[{},{{"kind":"{}","path":[{}]{extra}}}]"#,
        value.text,
        cut.kind.as_str(),
        path.join(",")
    ))
}

// Keep this consumer on default features. All of its sources promise one
// complete root. A cut, limit, extra value or replacement breaks that promise.
fn answer(subject: &str, input: &[u8]) {
    use partial_json_repair::{AzaJsonSuccess, stringify};
    fn emit<T>(item: &AzaJsonSuccess<'_, T>, text: &str) {
        let complete = item.completion == Some(Default::default()) && !item.more;
        println!(r#"{{"ok":true,"value":{text},"complete":{complete}}}"#);
    }
    let parser = AzaJsonParser::default();
    if subject == "ours-repair" {
        if let Ok(item) = parser.repair(input)
            && let AzaJsonString::Text(text) = &item.value
        {
            emit(&item, text);
        } else {
            println!(r#"{{"ok":false}}"#);
        }
        return;
    }
    fn document<T>(item: &AzaJsonSuccess<'_, T>, root: partial_json_repair::AzaJson<'_>) {
        if let Ok(value) = stringify(root)
            && value.replaced.is_empty()
        {
            emit(item, &value.text);
        } else {
            println!(r#"{{"ok":false}}"#);
        }
    }
    // Older streams deliver a wrapper with its own to_document(). Current streams
    // already hold the document. Resolve that difference only during answer replay.
    trait DocumentRef {
        fn to_document(&self) -> &Self;
    }
    impl DocumentRef for partial_json_repair::AzaJsonDocument<'_> {
        fn to_document(&self) -> &Self {
            self
        }
    }
    macro_rules! write_item {
        ($result:expr) => {
            if let Ok(item) = $result {
                document(&item, item.value.to_document().root());
            } else {
                println!(r#"{{"ok":false}}"#);
            }
        };
    }
    match subject {
        "ours" => write_item!(parser.parse(input)),
        "ours-many" => parser.parse_many(input).for_each(|item| write_item!(item)),
        "ours-view" => {
            let mut stream = AzaJsonStreamParser::new(parser).viewed();
            let mut end = 0;
            for chunk in input.chunks(*CHUNK) {
                end += chunk.len();
                let mut fed = 0;
                for item in stream.feed(chunk) {
                    write_item!(item);
                    fed += 1;
                }
                let snapshot = stream.view().ok().flatten().map(|view| view.detach());
                let pair = snapshot
                    .and_then(view_pair)
                    .unwrap_or_else(|| "null".into());
                println!("view:[{end},{fed},{pair}]");
            }
            stream.end().for_each(|item| write_item!(item));
        }
        "ours-stream" => {
            let mut stream = AzaJsonStreamParser::new(parser);
            for chunk in input.chunks(*CHUNK) {
                stream.feed(chunk).for_each(|item| write_item!(item));
            }
            stream.end().for_each(|item| write_item!(item));
        }
        _ => panic!("unsupported lean answer {subject}"),
    }
}
