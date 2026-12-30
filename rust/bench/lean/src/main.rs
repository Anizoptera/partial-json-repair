//! `profile:<subject>:<case>` over a case file the main bench dumped (`dump:<dir>`, named in
//! `PJR_BENCH_CASES`), counted exactly as the main bench counts (`PJR_PROFILE_MS`,
//! `PJR_PROFILE_CALLS`, one JSON line with `calls`), so `insn.ts --lean` can set each row beside
//! its main-bench twin. Fixed chunks default to 4096 bytes. Named plans live in the main bench.

use partial_json_repair::{AzaJsonParser, AzaJsonStreamParser};
use std::alloc::{GlobalAlloc, Layout, System};
use std::hint::black_box;
use std::sync::atomic::{AtomicU64, Ordering::Relaxed};
use std::time::{Duration, Instant};

mod rusage;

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
        .map_or(0, |fixed| fixed.value.text().map_or(0, |text| text.len()))
}

fn many(input: &[u8]) -> usize {
    let parser = AzaJsonParser::default();
    // A refused record is an outcome too, and a case may hold nothing else.
    parser.parse_many(input).count()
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

/// Writes a document read once, whichever `input` came first.
#[cfg(feature = "jobs")]
fn write(input: &[u8]) -> usize {
    use partial_json_repair::AzaJsonDocument;
    static READ: std::sync::OnceLock<AzaJsonDocument<'static>> = std::sync::OnceLock::new();
    let read = READ.get_or_init(|| {
        let input = Vec::leak(input.to_vec());
        match AzaJsonParser::default().parse(&*input) {
            Ok(read) => read.value,
            Err(_) => panic!("a document"),
        }
    });
    partial_json_repair::to_string(&read.root()).map_or(0, |text| text.len())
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
        ($run:ident) => {
            ($run as fn(&[u8]) -> usize, stringify!($run))
        };
    }
    let (run, adapter) = match subject {
        "ours" => bind!(parse),
        "ours-repair" => bind!(repair),
        "ours-many" => bind!(many),
        "ours-stream" => bind!(stream),
        "ours-view" => bind!(view),
        #[cfg(feature = "jobs")]
        "ours-texts" => (search::<false> as fn(&[u8]) -> usize, "search"),
        #[cfg(feature = "jobs")]
        "ours-last" => (search::<true> as fn(&[u8]) -> usize, "search"),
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
    let Some(cut) = snapshot.completion.cut else {
        return Some(format!("[{},null]", value.text));
    };
    let mut path = Vec::new();
    for step in cut.path {
        path.push(match step {
            AzaJsonPathStep::Key(name) => stringify(AzaJson::String(name)).ok()?.text,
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
            && let Some(text) = item.value.text()
        {
            emit(&item, &text);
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
