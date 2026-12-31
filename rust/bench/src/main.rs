//! Does a state-of-the-art Rust JSON parser belong in this package's architecture?
//!
//! The published JSON benchmarks all measure three large files (twitter 630 KB, citm 1.7 MB,
//! canada 2.2 MB), so they answer "how fast is a megabyte" and nothing else. This package's inputs
//! are model output and damaged fragments — the recorded corpus has a MEDIAN of 25 bytes and 97.7%
//! of it under 1 KB — and a SIMD parser's whole mechanism is amortising a per-64-byte-block cost
//! over length. So the question a size ladder answers, and a fixed-corpus benchmark cannot, is
//! WHERE the crossover sits: above it a SIMD dependency buys speed, below it it costs speed.
//!
//! The ladder is the instrument; the corpus distribution is not used as the workload, because a
//! test corpus is evidence about the tests rather than about consumer traffic.
//!
//! simd-json is timed WITH the copy into a mutable padded buffer, because it mutates its input in
//! place and a consumer holding a `&[u8]` has no way to avoid paying it. Leaving it out would
//! measure a call a real caller cannot make.

#![allow(
    deprecated,
    reason = "superseded readers stay measured until they are deleted"
)]

use std::hint::black_box;
use std::sync::LazyLock;
use std::time::{Duration, Instant};

use partial_json_repair::AzaJsonParser;

mod gather;
mod jobs;
#[cfg(target_os = "macos")]
#[expect(
    dead_code,
    reason = "shared with the pjr-kpc helper: the bench reads, only the helper switches counters on"
)]
mod kpc;
mod repair_proto;
mod select_proto;
mod threads;
mod trees;
mod typed_struct;

// The schema included by `typed_struct` names `alloc`, as the no_std core it comes from does.
extern crate alloc;

static OPTIONS: LazyLock<AzaJsonParser> = LazyLock::new(AzaJsonParser::default);
/// The parser of a caller who goes on to use the numbers.
static CONVERTING: LazyLock<AzaJsonParser> = LazyLock::new(|| converting(AzaJsonParser::default()));
/// The same for a caller who wants correct JSON alone, as strict parsers read it.
static CONVERTING_STRICT: LazyLock<AzaJsonParser> =
    LazyLock::new(|| converting(AzaJsonParser::strict()));
fn converting(parser: AzaJsonParser) -> AzaJsonParser {
    AzaJsonParser {
        numbers: partial_json_repair::AzaJsonNumbers::WHILE_PARSING,
        ..parser
    }
}
/// The parser a caller who will write the document uses (`for_writing`): the write jobs parse with it.
static WRITE_OPTIONS: LazyLock<AzaJsonParser> = LazyLock::new(|| AzaJsonParser {
    for_writing: true,
    ..AzaJsonParser::default()
});

/// Counts allocations so `ab` can report them per call: unlike time, a count repeats exactly, so a
/// change in it is a fact about the code, not about layout or load. Two relaxed atomic adds per
/// allocation cost the same in both builds of a pair, so they do not bias a ratio.
struct Counting;
static ALLOCATIONS: std::sync::atomic::AtomicU64 = std::sync::atomic::AtomicU64::new(0);
static ALLOCATED: std::sync::atomic::AtomicU64 = std::sync::atomic::AtomicU64::new(0);
// SAFETY: forwards every call unchanged to the system allocator; only adds counters.
unsafe impl std::alloc::GlobalAlloc for Counting {
    unsafe fn alloc(&self, layout: std::alloc::Layout) -> *mut u8 {
        ALLOCATIONS.fetch_add(1, std::sync::atomic::Ordering::Relaxed);
        ALLOCATED.fetch_add(layout.size() as u64, std::sync::atomic::Ordering::Relaxed);
        // SAFETY: the caller upholds `GlobalAlloc::alloc`'s contract, passed through unchanged.
        unsafe { std::alloc::System.alloc(layout) }
    }
    unsafe fn dealloc(&self, ptr: *mut u8, layout: std::alloc::Layout) {
        // SAFETY: `ptr` came from `alloc` above, which is `System`'s.
        unsafe { std::alloc::System.dealloc(ptr, layout) }
    }
    unsafe fn realloc(&self, ptr: *mut u8, layout: std::alloc::Layout, size: usize) -> *mut u8 {
        ALLOCATIONS.fetch_add(1, std::sync::atomic::Ordering::Relaxed);
        ALLOCATED.fetch_add(size as u64, std::sync::atomic::Ordering::Relaxed);
        // SAFETY: as `dealloc`; `System` owns `ptr`.
        unsafe { std::alloc::System.realloc(ptr, layout, size) }
    }
}
#[global_allocator]
static GLOBAL: Counting = Counting;

/// `ab`: our parse alone on every ladder case, with one call's allocation count and bytes, as
/// JSON lines for `rust/bench/ab.ts`, which pairs two builds of this binary.
fn ab() {
    use std::sync::atomic::Ordering::Relaxed;
    let subject = PARSE;
    // `AB_CASES=ladder/65536,wide/512` times only the named cases, so a speed loop answers in
    // seconds instead of timing every case; unset, every case runs. Both builds of a pair read the
    // same environment, so a filtered pair still compares the same cases.
    let only = std::env::var("AB_CASES").unwrap_or_default();
    for (name, doc) in &ladder_cases() {
        if !only.is_empty() && !only.split(',').any(|case| case == name) {
            continue;
        }
        let bytes = doc.as_bytes();
        let (count, size) = (ALLOCATIONS.load(Relaxed), ALLOCATED.load(Relaxed));
        black_box(ours(black_box(bytes)));
        let (count, size) = (
            ALLOCATIONS.load(Relaxed) - count,
            ALLOCATED.load(Relaxed) - size,
        );
        let ns = measure(&subject, bytes);
        println!(r#"{{"case":"{name}","ns":{ns:.3},"allocs":{count},"allocBytes":{size}}}"#);
        // The same document as a stream in 4 KiB chunks: the route streamed model output takes,
        // where the whole-text strict front end never runs and the scanner reads every byte.
        let stream = STREAM;
        let (count, size) = (ALLOCATIONS.load(Relaxed), ALLOCATED.load(Relaxed));
        black_box(ours_stream(black_box(bytes)));
        let (count, size) = (
            ALLOCATIONS.load(Relaxed) - count,
            ALLOCATED.load(Relaxed) - size,
        );
        let ns = measure(&stream, bytes);
        println!(r#"{{"case":"stream/{name}","ns":{ns:.3},"allocs":{count},"allocBytes":{size}}}"#);
    }
}

/// Stream chunk plan, `PJR_BENCH_CHUNK` (default 4096): a byte count for equal chunks, or a named
/// pattern of seeded random sizes. Each delivery pattern is its own scenario, because one chunk size
/// hides the cost of another: `tokens` is model output (one to three tokens of 1-8 bytes per
/// piece), `net` is network reads (log-uniform 512 B-64 KiB), `mixed` is model output that a
/// proxy or SDK sometimes batches (tokens with an occasional 1-16 KiB burst). Read from the
/// environment so both sides of an `insn.ts` A/B (the base is built from a Git archive) run the
/// same plan; the seed is fixed, so every subject and both sides see the same boundaries.
static CHUNK: std::sync::LazyLock<Vec<usize>> =
    std::sync::LazyLock::new(|| chunk_plan(&std::env::var("PJR_BENCH_CHUNK").unwrap_or_default()));

fn chunk_plan(spec: &str) -> Vec<usize> {
    if let Ok(size) = spec.parse::<usize>() {
        return vec![size.max(1)];
    }
    let mut rng = Rng(0xc4a1);
    let mut draw = |low: u64, high: u64| (low + rng.next() % (high - low + 1)) as usize;
    let token = |draw: &mut dyn FnMut(u64, u64) -> usize| {
        (0..draw(1, 3)).map(|_| draw(1, 8)).sum::<usize>()
    };
    // Sizes cycle, so 4,096 draws cover every bench input's chunk count without allocating per run.
    (0..4096)
        .map(|_| match spec {
            "" => 4096,
            "tokens" => token(&mut draw),
            // 2^9 to 2^16 bytes, uniform in the exponent.
            "net" => 1 << draw(9, 15) | draw(0, (1 << 9) - 1),
            "mixed" if draw(0, 49) == 0 => draw(1024, 16_384),
            "mixed" => token(&mut draw),
            other => {
                eprintln!("PJR_BENCH_CHUNK={other}: use a byte count, tokens, net or mixed");
                std::process::exit(2);
            }
        })
        .collect()
}

/// Length of the `index`-th chunk under the plan.
fn chunk_len(index: usize) -> usize {
    CHUNK[index % CHUNK.len()]
}

fn ours_stream(input: &[u8]) -> usize {
    let mut stream = partial_json_repair::AzaJsonStreamParser::new(OPTIONS.clone());
    let mut values = 0;
    let (mut at, mut index) = (0, 0);
    while at < input.len() {
        let end = (at + chunk_len(index)).min(input.len());
        values += stream_feed(&mut stream, &input[at..end]);
        (at, index) = (end, index + 1);
    }
    values + stream.end().filter(Result::is_ok).count()
}

/// One `ours-stream` feed and the values it yields, out of line so a call trace has one symbol per
/// feed.
#[inline(never)]
fn stream_feed(stream: &mut partial_json_repair::AzaJsonStreamParser, chunk: &[u8]) -> usize {
    stream.feed(chunk).filter(Result::is_ok).count()
}

/// `actson` push parser fed the same chunks; it emits events and builds no value, so it is a floor
/// for reading the stream, a lighter job than ours (which builds and delivers each value).
fn actson_stream(input: &[u8]) -> usize {
    use actson::feeder::PushJsonFeeder;
    use actson::options::JsonParserOptionsBuilder;
    use actson::{JsonEvent, JsonParser};
    let mut parser = JsonParser::new_with_options(
        PushJsonFeeder::new(),
        JsonParserOptionsBuilder::default()
            .with_streaming(true)
            .build(),
    );
    let (mut at, mut events, mut index) = (0, 0, 0);
    loop {
        match parser.next_event() {
            Ok(Some(JsonEvent::NeedMoreInput)) => {
                let end = (at + chunk_len(index)).min(input.len());
                index += 1;
                at += parser.feeder.push_bytes(&input[at..end]);
                if at == input.len() {
                    parser.feeder.done();
                }
            }
            Ok(Some(_)) => events += 1,
            Ok(None) => return events,
            Err(_) => return 0,
        }
    }
}

/// `jsonmodem` (incremental parser for model output) fed the same chunks as text, with values for
/// containers built as ours are; its feed takes `&str`, so chunk ends move to character boundaries.
fn jsonmodem_stream(input: &[u8]) -> usize {
    let Ok(text) = std::str::from_utf8(input) else {
        return 0;
    };
    let mut parser = jsonmodem::StreamingParser::new(jsonmodem::ParserOptions {
        allow_multiple_json_values: true,
        emit_non_scalar_values: true,
        ..Default::default()
    });
    let (mut at, mut events, mut index) = (0, 0, 0);
    while at < text.len() {
        let mut end = (at + chunk_len(index)).min(text.len());
        index += 1;
        while !text.is_char_boundary(end) {
            end += 1;
        }
        parser.feed(&text[at..end]);
        for event in parser.by_ref() {
            // An error ends jsonmodem's reading: it then reports nothing for the rest, so a run
            // that counted only its good events read as a rival 160x cheaper on damaged input.
            // A parser that stopped reading is no reference: report the refusal.
            if event.is_err() {
                return 0;
            }
            events += 1;
        }
        at = end;
    }
    for event in parser.finish() {
        if event.is_err() {
            return 0;
        }
        events += 1;
    }
    events
}

/// Returns the reader's typed answer and the source read through the same declared type, both as JSON text, so a timed typed row is checked against its source.
type Replay = fn(&[u8]) -> (String, String);

/// A label is local to a mode. Keep the actual function with the callable.
struct Subject {
    name: &'static str,
    run: fn(&[u8]) -> usize,
    adapter: &'static str,
    replay: Option<Replay>,
}

// Capture the path before coercion to a function pointer erases its identity.
// The same expansion covers generic specializations and conditional builds.
macro_rules! subjects {
    (@one Subject { name: $name:literal, run: typed_struct::$reader:ident, }) => {
        Subject { name: $name, run: typed_struct::$reader, adapter: stringify!(typed_struct::$reader),
            replay: Some(typed_struct::$reader::answer) }
    };
    (@one Subject { name: $name:literal, run: $run:path, }) => {
        Subject { name: $name, run: $run, adapter: stringify!($run), replay: None }
    };
    (@one $shared:ident) => { $shared };
    ($($(#[$attr:meta])* $kind:ident $({$($fields:tt)*})?,)*) => {
        [$( $(#[$attr])* subjects!(@one $kind $({$($fields)*})?), )*]
    };
}

// The same registration selects both the timed call and its untimed projection.
const STRUCTS: &[Subject] = &subjects![
    Subject {
        name: "ours-typed-struct",
        run: typed_struct::ours,
    },
    Subject {
        name: "sonic-rs-typed-struct",
        run: typed_struct::sonic,
    },
    Subject {
        name: "serde_json-typed-struct",
        run: typed_struct::serde,
    },
    Subject {
        name: "struson-typed-struct",
        run: typed_struct::struson,
    },
    Subject {
        name: "ours-typed-struct-str",
        run: typed_struct::ours_str,
    },
    Subject {
        name: "sonic-rs-typed-struct-str",
        run: typed_struct::sonic_str,
    },
    Subject {
        name: "serde_json-typed-struct-str",
        run: typed_struct::serde_str,
    },
    Subject {
        name: "simd-json-typed-struct",
        run: typed_struct::simd,
    },
    Subject {
        name: "jiter-typed-struct",
        run: typed_struct::jiter,
    },
    Subject {
        name: "port-yy-typed-struct",
        run: typed_struct::port_yy,
    },
];

// Replay must execute exactly the skip adapter charged by the counter.
const SKIPS: &[Subject] = &subjects![
    Subject {
        name: "ours-skip",
        run: jobs::direct::ours_skip,
    },
    Subject {
        name: "serde_json-skip",
        run: jobs::direct::serde_json_skip,
    },
    Subject {
        name: "simd-json-skip",
        run: jobs::direct::simd_json_skip,
    },
    Subject {
        name: "struson-skip",
        run: jobs::direct::struson_skip,
    },
    Subject {
        name: "jiter-skip",
        run: jobs::skip_jiter,
    },
    Subject {
        name: "sonic-rs-skip",
        run: jobs::skip_sonic,
    },
];

// The same ordered calls drive replay and the profile's solo references.
const PARSE: Subject = subjects!(@one Subject {
    name: "ours",
    run: ours,
});
const STREAM: Subject = subjects!(@one Subject {
    name: "ours-stream",
    run: ours_stream,
});
const MIXED: &[Subject] = &subjects![
    PARSE,
    Subject {
        name: "ours-repair",
        run: jobs::repair_text,
    },
    STREAM,
    Subject {
        name: "ours-view",
        run: jobs::view_stream,
    },
    Subject {
        name: "ours-search-rare",
        run: jobs::search_rare,
    },
    Subject {
        name: "ours-skip-frequent",
        run: jobs::skip_frequent,
    },
];

/// An application calling many routes from one build: every main route
/// once per call, in turn, on the same input. Typed fill is left out: its subject fills ladder
/// records, so on a transcript it answers nothing and reads as a refusal. Interleaving retires the same instructions as the
/// solo rows; what it adds is instruction-cache and branch-predictor pressure, so `insn.ts` judges
/// this row by its cycles against the sum of the solo rows' cycles on the same case.
fn ours_mixed(input: &[u8]) -> usize {
    MIXED.iter().map(|part| (part.run)(input)).sum()
}

// Drop the tree inside timing. Releasing it is a cost the caller pays.
fn ours(input: &[u8]) -> usize {
    usize::from(OPTIONS.parse(input).is_ok())
}

/// Whole parse with no depth bound, for inputs nested past the default `max_depth` (512): there the
/// default cuts the rest and does less work than a rival reading every level, so a row comparing
/// them must ask ours for every level too.
/// Option cliff: a whole parse with only `locations` changed from the
/// default, so its row against `ours` shows what the option costs: its own work, or a whole call
/// moved to a slower reader.
fn ours_opt_locations(input: &[u8]) -> usize {
    static PARSER: LazyLock<AzaJsonParser> = LazyLock::new(|| AzaJsonParser {
        locations: true,
        ..AzaJsonParser::default()
    });
    usize::from(PARSER.parse(input).is_ok())
}

/// Option cliff: a whole parse with only `duplicate_keys` changed from the
/// default, so its row against `ours` shows what the option costs: its own work, or a whole call
/// moved to a slower reader.
fn ours_opt_resolve(input: &[u8]) -> usize {
    static PARSER: LazyLock<AzaJsonParser> = LazyLock::new(|| AzaJsonParser {
        duplicate_keys: partial_json_repair::AzaJsonDuplicateKeys::Resolve,
        ..AzaJsonParser::default()
    });
    usize::from(PARSER.parse(input).is_ok())
}

/// Option cliff: a whole parse with only `on_dangerous_key` changed from the
/// default, so its row against `ours` shows what the option costs: its own work, or a whole call
/// moved to a slower reader.
fn ours_opt_drop_dangerous(input: &[u8]) -> usize {
    static PARSER: LazyLock<AzaJsonParser> = LazyLock::new(|| AzaJsonParser {
        on_dangerous_key: partial_json_repair::AzaJsonDangerousKeyPolicy::Drop,
        ..AzaJsonParser::default()
    });
    usize::from(PARSER.parse(input).is_ok())
}

/// Option cliff: a whole parse with only `object_only` changed from the
/// default, so its row against `ours` shows what the option costs: its own work, or a whole call
/// moved to a slower reader.
fn ours_opt_object_only(input: &[u8]) -> usize {
    static PARSER: LazyLock<AzaJsonParser> = LazyLock::new(|| AzaJsonParser {
        object_only: true,
        ..AzaJsonParser::default()
    });
    usize::from(PARSER.parse(input).is_ok())
}

/// Option cliff: a whole parse with only `diagnostics` changed from the
/// default, so its row against `ours` shows what the option costs: its own work, or a whole call
/// moved to a slower reader.
fn ours_opt_diagnostics(input: &[u8]) -> usize {
    static PARSER: LazyLock<AzaJsonParser> = LazyLock::new(|| AzaJsonParser {
        diagnostics: partial_json_repair::AzaJsonDiagnosticsMode::On,
        ..AzaJsonParser::default()
    });
    usize::from(PARSER.parse(input).is_ok())
}

fn ours_unbounded(input: &[u8]) -> usize {
    static UNBOUNDED: LazyLock<AzaJsonParser> = LazyLock::new(|| AzaJsonParser {
        max_depth: std::num::NonZeroUsize::MAX,
        ..AzaJsonParser::default()
    });
    usize::from(UNBOUNDED.parse(input).is_ok())
}

fn serde(input: &[u8]) -> usize {
    usize::from(serde_json::from_slice::<serde_json::Value>(input).is_ok())
}

/// The UNCHECKED parse rows (`*-str`): the caller already holds `&str`, so UTF-8 is proven by the
/// type and no parser re-validates it (sonic-rs `from_str` and `from_slice_unchecked` skip it). The
/// `&[u8]` subjects above are the CHECKED rows; the two never share a row (`rust/bench/AGENTS.md`).
fn as_str(input: &[u8]) -> &str {
    // SAFETY: `*-str` rows list only cases that are valid UTF-8 (`insn.ts` `UNCHECKED_CASES`);
    // the debug check catches a case added there that is not.
    debug_assert!(core::str::from_utf8(input).is_ok());
    unsafe { core::str::from_utf8_unchecked(input) }
}

fn ours_str(input: &[u8]) -> usize {
    usize::from(OPTIONS.parse(as_str(input)).is_ok())
}

fn sonic_str(input: &[u8]) -> usize {
    usize::from(sonic_rs::from_str::<sonic_rs::Value>(as_str(input)).is_ok())
}

fn serde_str(input: &[u8]) -> usize {
    usize::from(serde_json::from_str::<serde_json::Value>(as_str(input)).is_ok())
}

fn jiter(input: &[u8]) -> usize {
    usize::from(jiter::JsonValue::parse(input, false).is_ok())
}

fn ours_converted(input: &[u8]) -> usize {
    usize::from(black_box(CONVERTING.parse(input)).is_ok())
}
fn ours_converted_strict(input: &[u8]) -> usize {
    usize::from(black_box(CONVERTING_STRICT.parse(input)).is_ok())
}

fn json5(input: &[u8]) -> usize {
    usize::from(serde_json5::from_slice::<serde_json::Value>(input).is_ok())
}

fn struson(input: &[u8]) -> usize {
    use struson::reader::simple::{SimpleJsonReader, ValueReader as _};
    usize::from(
        SimpleJsonReader::new(input)
            .read_deserialize::<serde_json::Value>()
            .is_ok(),
    )
}

fn tinyjson(input: &[u8]) -> usize {
    usize::from(
        std::str::from_utf8(input)
            .ok()
            .and_then(|text| text.parse::<tinyjson::JsonValue>().ok())
            .is_some(),
    )
}

fn simd_borrowed(input: &[u8]) -> usize {
    // simd-json mutates the buffer and requires trailing padding, so the copy is part of the call:
    // a consumer holding a `&[u8]` has no way to avoid it.
    let mut buf = input.to_vec();
    usize::from(simd_json::to_borrowed_value(&mut buf).is_ok())
}

// The C and C++ rivals linked by `build.rs` (`native/shim.cpp`), each the library's own parse.
#[cfg(pjr_native)]
unsafe extern "C" {
    fn pjr_yyjson_parse(input: *const u8, len: usize) -> usize;
    fn pjr_yyjson_walked(input: *const u8, len: usize, used: *mut Digest) -> bool;
    fn pjr_simdjson_walked(input: *const u8, len: usize, used: *mut Digest) -> bool;
    fn pjr_simdjson_gather(input: *const u8, len: usize, used: *mut Digest) -> bool;
    fn pjr_simdjson_dom_parse(input: *const u8, len: usize) -> usize;
    fn pjr_yyjson_parse_raw(input: *const u8, len: usize) -> usize;
    fn pjr_yyjson_fast(input: *const u8, len: usize) -> usize;
    fn pjr_yyjson_fast_raw(input: *const u8, len: usize) -> usize;
    fn pjr_yyjson_write(input: *const u8, len: usize) -> usize;
    fn pjr_yyjson_write_pretty(input: *const u8, len: usize) -> usize;
    fn pjr_simdjson_write(input: *const u8, len: usize) -> usize;
    fn pjr_simdjson_many(input: *const u8, len: usize) -> usize;
    fn pjr_yyjson_many(input: *const u8, len: usize) -> usize;
    fn pjr_yyjson_get(input: *const u8, len: usize, ptr: *const u8, n: usize, text: bool) -> usize;
    fn pjr_simdjson_get(
        input: *const u8,
        len: usize,
        ptr: *const u8,
        n: usize,
        text: bool,
    ) -> usize;
    fn pjr_yyjson_job(job: u32, input: *const u8, len: usize, text: bool) -> usize;
    fn pjr_simdjson_job(job: u32, input: *const u8, len: usize, text: bool) -> usize;
    fn pjr_yyjson_query(
        input: *const u8,
        len: usize,
        steps: *const u8,
        n: usize,
        text: bool,
    ) -> usize;
    fn pjr_simdjson_query(
        input: *const u8,
        len: usize,
        steps: *const u8,
        n: usize,
        text: bool,
    ) -> usize;
}
/// One `trees.rs` walk ported into the shim (`native/shim.cpp` `run_job`, its `Job` ids):
/// `LIB` 0 is yyjson, 1 simdjson.
#[cfg(pjr_native)]
fn native_job<const LIB: u8, const JOB: u32>(input: &[u8]) -> usize {
    let text = jobs::text_mode();
    // SAFETY: the shim reads `input` within its length and keeps no pointer to it.
    unsafe {
        if LIB == 0 {
            pjr_yyjson_job(JOB, input.as_ptr(), input.len(), text)
        } else {
            pjr_simdjson_job(JOB, input.as_ptr(), input.len(), text)
        }
    }
}
/// `jobs::QUERIES[j]`'s steps in the shim's encoding (`native/shim.cpp` `walk`), built once per
/// thread so the counted call only walks.
#[cfg(pjr_native)]
fn native_steps<R>(j: usize, run: impl FnOnce(&[u8]) -> R) -> R {
    use trees::Q;
    thread_local! {
        static STEPS: Vec<Vec<u8>> = jobs::QUERIES
            .iter()
            .map(|(_, _, steps)| {
                let mut out = Vec::new();
                for step in *steps {
                    match *step {
                        Q::Key(key) => {
                            out.push(b'K');
                            out.extend_from_slice(&u32::try_from(key.len()).expect("short key").to_le_bytes());
                            out.extend_from_slice(key.as_bytes());
                        }
                        Q::Index(at) => {
                            out.push(b'I');
                            out.extend_from_slice(&(at as u64).to_le_bytes());
                        }
                        Q::Any => out.push(b'A'),
                        Q::Desc => out.push(b'D'),
                    }
                }
                out
            })
            .collect();
    }
    STEPS.with(|steps| run(&steps[j]))
}
#[cfg(pjr_native)]
fn query_yyjson<const J: usize>(input: &[u8]) -> usize {
    native_steps(J, |steps| {
        // SAFETY: both slices are read within their lengths and not kept.
        unsafe {
            pjr_yyjson_query(
                input.as_ptr(),
                input.len(),
                steps.as_ptr(),
                steps.len(),
                jobs::text_mode(),
            )
        }
    })
}
#[cfg(pjr_native)]
fn query_simdjson<const J: usize>(input: &[u8]) -> usize {
    native_steps(J, |steps| {
        // SAFETY: as `query_yyjson`.
        unsafe {
            pjr_simdjson_query(
                input.as_ptr(),
                input.len(),
                steps.as_ptr(),
                steps.len(),
                jobs::text_mode(),
            )
        }
    })
}
#[cfg(pjr_native)]
fn simdjson_many(input: &[u8]) -> usize {
    jobs::many_native(input, |batch| {
        // SAFETY: as `yyjson`; simdjson pads its own copy of each batch window.
        unsafe { pjr_simdjson_many(batch.as_ptr(), batch.len()) }
    })
}
#[cfg(pjr_native)]
fn yyjson_many(input: &[u8]) -> usize {
    jobs::many_native(input, |batch| {
        // SAFETY: as `yyjson`; yyjson reads only within `len` without `YYJSON_READ_INSITU`.
        unsafe { pjr_yyjson_many(batch.as_ptr(), batch.len()) }
    })
}
#[cfg(pjr_native)]
fn yyjson_write_only(input: &[u8]) -> usize {
    // SAFETY: as `yyjson`; the shim keys its held tree on this pointer and length, as
    // `jobs::write_held` does, and the bench keeps each case's bytes alive for the whole loop.
    unsafe { pjr_yyjson_write(input.as_ptr(), input.len()) }
}
#[cfg(pjr_native)]
fn yyjson_write_pretty_only(input: &[u8]) -> usize {
    // SAFETY: as `yyjson_write_only`.
    unsafe { pjr_yyjson_write_pretty(input.as_ptr(), input.len()) }
}
#[cfg(pjr_native)]
fn simdjson_write_only(input: &[u8]) -> usize {
    // SAFETY: as `yyjson_write_only`.
    unsafe { pjr_simdjson_write(input.as_ptr(), input.len()) }
}
#[cfg(pjr_native)]
fn yyjson(input: &[u8]) -> usize {
    // SAFETY: the shim reads exactly `len` bytes from `input` and keeps no pointer to them.
    unsafe { pjr_yyjson_parse(input.as_ptr(), input.len()) }
}
#[cfg(pjr_native)]
fn yyjson_rawnumber(input: &[u8]) -> usize {
    // SAFETY: as `yyjson`.
    unsafe { pjr_yyjson_parse_raw(input.as_ptr(), input.len()) }
}
#[cfg(pjr_native)]
fn yyjson_fast(input: &[u8]) -> usize {
    // SAFETY: as `yyjson`; the shim copies `input` into its own buffer before parsing in place.
    unsafe { pjr_yyjson_fast(input.as_ptr(), input.len()) }
}
#[cfg(pjr_native)]
fn yyjson_fast_rawnumber(input: &[u8]) -> usize {
    // SAFETY: as `yyjson_fast`.
    unsafe { pjr_yyjson_fast_raw(input.as_ptr(), input.len()) }
}
#[cfg(pjr_native)]
fn simdjson_dom(input: &[u8]) -> usize {
    // SAFETY: as `yyjson`; simdjson copies into its own padded buffer before reading past `len`.
    unsafe { pjr_simdjson_dom_parse(input.as_ptr(), input.len()) }
}

/// yyjson's reader and preorder document rebuilt in Rust (`partial_json_repair::yy`), judged
/// against `yyjson-rawnumber` (the same number delivery) until it serves the `ours` parse.
fn port_yy(input: &[u8]) -> usize {
    partial_json_repair::yy::parse(input, usize::MAX).map_or(0, |doc| black_box(doc).values())
}

fn sonic(input: &[u8]) -> usize {
    usize::from(sonic_rs::from_slice::<sonic_rs::Value>(input).is_ok())
}

/// sonic-rs keeping every number as its source text (`use_rawnumber`): the same number delivery as
/// `ours`, which drives the copied parser with `use_rawnumber: true` (`sonic/tree.rs`) and converts
/// a number only when it is read. `sonic-rs` above converts at parse, so it judges `ours-converted`.
fn sonic_rawnumber(input: &[u8]) -> usize {
    use serde::Deserialize as _;
    let mut de = sonic_rs::Deserializer::from_slice(input).use_rawnumber();
    // `sonic_rs::from_slice` turns `utf8_lossy` on under the cargo feature; a hand-built
    // `Deserializer` does not, so without this the lossy build's row timed a parse that never
    // replaced the invalid bytes (a different job, which read 1.68x "ahead" of ours).
    #[cfg(feature = "feat-utf8-lossy")]
    {
        de = de.utf8_lossy();
    }
    usize::from(sonic_rs::Value::deserialize(&mut de).is_ok())
}

const SUBJECTS: &[Subject] = &subjects![
    PARSE,
    STREAM,
    Subject {
        name: "serde_json",
        run: serde,
    },
    Subject {
        name: "ours-str",
        run: ours_str,
    },
    Subject {
        name: "sonic-rs-str",
        run: sonic_str,
    },
    Subject {
        name: "sonic-rs-rawnumber",
        run: sonic_rawnumber,
    },
    // The parse that converts numbers as it goes (`AzaJsonNumbers::WHILE_PARSING`), a row of its own: rivals that convert judge it (`insn.ts` `rivalsOf`).
    Subject {
        name: "ours-converted",
        run: ours_converted,
    },
    Subject {
        name: "serde_json-str",
        run: serde_str,
    },
    Subject {
        name: "ours-opt-locations",
        run: ours_opt_locations,
    },
    Subject {
        name: "ours-opt-resolve",
        run: ours_opt_resolve,
    },
    Subject {
        name: "ours-opt-drop-dangerous",
        run: ours_opt_drop_dangerous,
    },
    Subject {
        name: "ours-opt-object-only",
        run: ours_opt_object_only,
    },
    Subject {
        name: "ours-opt-diagnostics",
        run: ours_opt_diagnostics,
    },
    Subject {
        name: "ours-unbounded",
        run: ours_unbounded,
    },
    Subject {
        name: "jiter",
        run: jiter,
    },
    Subject {
        name: "port-yy",
        run: port_yy,
    },
    Subject {
        name: "json5",
        run: json5,
    },
    Subject {
        name: "struson",
        run: struson,
    },
    Subject {
        name: "tinyjson",
        run: tinyjson,
    },
    Subject {
        name: "simd-json",
        run: simd_borrowed,
    },
    #[cfg(pjr_native)]
    Subject {
        name: "yyjson",
        run: yyjson,
    },
    #[cfg(pjr_native)]
    Subject {
        name: "simdjson",
        run: simdjson_dom,
    },
    #[cfg(pjr_native)]
    Subject {
        name: "yyjson-rawnumber",
        run: yyjson_rawnumber,
    },
    #[cfg(pjr_native)]
    Subject {
        name: "yyjson-fast",
        run: yyjson_fast,
    },
    #[cfg(pjr_native)]
    Subject {
        name: "yyjson-fast-rawnumber",
        run: yyjson_fast_rawnumber,
    },
    Subject {
        name: "sonic-rs",
        run: sonic,
    },
];

/// Deterministic pseudo-random source: the documents must be byte-identical across processes, or
/// the between-process spread would measure the generator instead of the parsers.
struct Rng(u64);
impl Rng {
    fn next(&mut self) -> u64 {
        // SplitMix64. Chosen for being a few instructions and having no state beyond a word.
        self.0 = self.0.wrapping_add(0x9e37_79b9_7f4a_7c15);
        let mut z = self.0;
        z = (z ^ (z >> 30)).wrapping_mul(0xbf58_476d_1ce4_e5b9);
        z = (z ^ (z >> 27)).wrapping_mul(0x94d0_49bb_1331_11eb);
        z ^ (z >> 31)
    }
    fn below(&mut self, n: usize) -> usize {
        (self.next() % n as u64) as usize
    }
}

/// Builds a document of roughly `target` bytes with the shape real JSON has: objects of a handful
/// of keys, nested a few levels, mixing strings, numbers, booleans and arrays.
///
/// Shape matters more than size alone — a document of one huge string and a document of ten
/// thousand small members are different work for every parser here, and a generator that emitted
/// either extreme would report a property of itself.
pub(crate) fn realistic(target: usize, seed: u64) -> String {
    let mut rng = Rng(seed);
    let mut out = String::with_capacity(target + 64);
    out.push('[');
    let mut first = true;
    while out.len() < target {
        if !first {
            out.push(',');
        }
        first = false;
        out.push_str(r#"{"id":"#);
        out.push_str(&rng.below(1_000_000).to_string());
        out.push_str(r#","name":""#);
        for _ in 0..rng.below(12) + 4 {
            out.push((b'a' + rng.below(26) as u8) as char);
        }
        out.push_str(r#"","score":"#);
        out.push_str(&format!("{}.{}", rng.below(100), rng.below(1000)));
        out.push_str(r#","active":"#);
        out.push_str(if rng.next().is_multiple_of(2) {
            "true"
        } else {
            "false"
        });
        out.push_str(r#","tags":["#);
        for t in 0..rng.below(4) {
            if t > 0 {
                out.push(',');
            }
            out.push_str(r#""t""#);
        }
        out.push_str(r#"],"meta":{"v":null,"n":"#);
        out.push_str(&rng.below(9999).to_string());
        out.push_str("}}");
    }
    out.push(']');
    out
}

/// A single object of `keys` members. Isolates duplicate-key handling, which is where a vector of
/// pairs with a linear scan per insertion turns quadratic while a map does not.
/// One JSONL record shaped like an agent transcript line, the dominant traffic of the callers this
/// crate replaces: a few short fields and one long string body holding nearly all the bytes, with an
/// escape about every hundred bytes (newlines, quotes and backslashes in code and tool output) and a
/// little non-ASCII text. The short-token ladder has none of this, so string-body scanning and escape
/// decoding would otherwise go unmeasured. Shape from one Claude Code transcript (thousands of lines):
/// 94% of bytes inside strings, about 10 escapes per KB of string, 0.2% non-ASCII.
fn transcript_line(target: usize, seed: u64) -> String {
    let mut rng = Rng(seed);
    let mut out = String::with_capacity(target + 128);
    out.push_str(r#"{"type":"user","uuid":"7f1c2a90-55e1-4c1b-9d3e-0a8b6c4d2e10","message":{"role":"user","content":[{"type":"tool_result","is_error":false,"content":""#);
    while out.len() + 3 < target {
        // Per mille of characters: 1% escapes (about 10 per KB, mostly newlines) and 0.1% of a
        // two-byte letter (about 0.2% of bytes), matching the measured transcript.
        match rng.below(1000) {
            0..=7 => out.push_str("\\n"),
            8 => out.push_str("\\\""),
            9 => out.push_str("\\\\"),
            10 => out.push('é'),
            _ => out.push((b'a' + rng.below(26) as u8) as char),
        }
    }
    out.push_str("\"}]}}");
    out
}

/// One agent-transcript record as a JSONL store holds it: an envelope of about 30 short keys in 7
/// containers around one prose body, padded to `target` bytes. Densities from `stats` on real
/// transcripts (a median and a p99 file): about 12 keys, 9 strings and 2 containers per
/// KiB and one `content` key per record (0.85 measured), so a key search hits as often as on real files;
/// 13 escapes per KiB, about 2% non-ASCII bytes, records near 2.5 KB. The older store of
/// `transcript_line` bodies held one key per KiB and read about 2.2x cheaper than real files.
fn agent_record(target: usize, seed: u64) -> String {
    let mut rng = Rng(seed);
    let id = |rng: &mut Rng| {
        format!(
            "{:08x}-{:04x}-4{:03x}-a{:03x}-{:012x}",
            rng.below(1 << 32),
            rng.below(1 << 16),
            rng.below(1 << 12),
            rng.below(1 << 12),
            rng.below(1 << 48)
        )
    };
    let (parent, uuid, session, request) = (id(&mut rng), id(&mut rng), id(&mut rng), id(&mut rng));
    let tokens = rng.below(90_000);
    let mut out = String::with_capacity(target + 512);
    out.push_str(&format!(
        r#"{{"parentUuid":"{parent}","isSidechain":false,"userType":"external","cwd":"/work/project","sessionId":"{session}","version":"2.1.0","gitBranch":"main","type":"assistant","uuid":"{uuid}","timestamp":"2026-03-20T22:13:{:02}.211Z","requestId":"req_{request}","message":{{"model":"model-a","id":"msg_{uuid}","type":"message","role":"assistant","stop_reason":null,"usage":{{"input_tokens":{tokens},"output_tokens":{},"cache_read_input_tokens":{},"cache_creation_input_tokens":0,"service_tier":"standard"}},"content":[{{"#,
        rng.below(60),
        rng.below(4_000),
        tokens * 3,
    ));
    // About a quarter of real records carry a tool call, the only place a `name` key sits (7,192 of
    // 30,596 records in the 80 MB file), so `..name` searches find what they find on real stores.
    let tool = seed % 4 == 3;
    out.push_str(if tool {
        r#""type":"tool_use","id":"toolu_01","name":"Bash","input":{"command":""#
    } else {
        r#""type":"text","text":""#
    });
    let tail = if tool {
        r#""}}]},"toolUseResult":{"mode":"content","numFiles":0,"stdout":""}}"#
    } else {
        r#""}]},"toolUseResult":{"mode":"content","numFiles":0,"stdout":""}}"#
    };
    while out.len() + tail.len() < target {
        // Per mille of characters: 1.8% escapes (mostly newlines) and 1% two-byte letters.
        match rng.below(1000) {
            0..=13 => out.push_str("\\n"),
            14..=16 => out.push_str("\\\""),
            17 => out.push_str("\\\\"),
            18..=22 => out.push('é'),
            23..=27 => out.push('ж'),
            28..=186 => out.push(' '),
            _ => out.push((b'a' + rng.below(26) as u8) as char),
        }
    }
    out.push_str(tail);
    out
}

fn wide_object(keys: usize) -> String {
    let mut out = String::from("{");
    for k in 0..keys {
        if k > 0 {
            out.push(',');
        }
        out.push_str(&format!("\"k{k}\":{k}"));
    }
    out.push('}');
    out
}

mod throughput;
mod timing;
use timing::measure;

/// What a case holds, counted for the floor model (`stats` mode).
#[derive(Default)]
struct CaseStats {
    strings: usize,
    keys: usize,
    scalars: usize,
    containers: usize,
    roots: usize,
    string_bytes: usize,
    // Escapes and non-ASCII bytes inside strings: the per-byte cost drivers a synthetic model must
    // match (real transcripts cost about 2.2x the escape-poor synthetic store).
    escapes: usize,
    non_ascii: usize,
    // The stage-2 event split: dispatch arms are ordered by how often each event occurs, so
    // containers and scalars are counted by kind, not only in total.
    objects: usize,
    numbers: usize,
    // Shape extremes: per-root or per-depth work hides in an average (a selection read 6.5x
    // dearer per byte on a 2 GB transcript than on an 80 MB one at equal match density).
    max_root: usize,
    max_depth: usize,
}

/// One pass over the bytes: double-quoted strings (a string followed by `:` is a key), bare scalar
/// tokens and containers outside strings, and roots as values completed at depth zero.
fn case_stats(bytes: &[u8]) -> CaseStats {
    let mut s = CaseStats::default();
    let (mut depth, mut at, mut root_start) = (0usize, 0, 0);
    while at < bytes.len() {
        match bytes[at] {
            // Single-quoted strings are strings to the parser too (model output spells them).
            quote @ (b'"' | b'\'') => {
                let start = at + 1;
                at = start;
                while at < bytes.len() && bytes[at] != quote {
                    if bytes[at] == b'\\' {
                        s.escapes += 1;
                        at += 2;
                    } else {
                        s.non_ascii += usize::from(!bytes[at].is_ascii());
                        at += 1;
                    }
                }
                s.string_bytes += at.min(bytes.len()) - start;
                let next = bytes[at.min(bytes.len())..]
                    .iter()
                    .skip(1)
                    .find(|b| !b.is_ascii_whitespace());
                if next == Some(&b':') {
                    s.keys += 1;
                } else {
                    s.strings += 1;
                }
                at += 1;
            }
            b'{' | b'[' => {
                s.containers += 1;
                s.objects += usize::from(bytes[at] == b'{');
                if depth == 0 {
                    root_start = at;
                }
                depth += 1;
                s.max_depth = s.max_depth.max(depth);
                at += 1;
            }
            b'}' | b']' => {
                depth = depth.saturating_sub(1);
                if depth == 0 {
                    s.max_root = s.max_root.max(at + 1 - root_start);
                }
                at += 1;
            }
            // Comments are trivia to the parser: their words are no scalars.
            b'/' if bytes.get(at + 1) == Some(&b'/') => {
                at = memchr::memchr(b'\n', &bytes[at..]).map_or(bytes.len(), |n| at + n);
            }
            b'/' if bytes.get(at + 1) == Some(&b'*') => {
                at = memchr::memmem::find(&bytes[at + 2..], b"*/")
                    .map_or(bytes.len(), |n| at + n + 4);
            }
            // Tokens outside every container are prose around the reply (`prose/4096`: words, a full
            // stop), not values; no case has a bare scalar root, and `roots` comes from the parser.
            b if depth == 0 && (b.is_ascii_alphanumeric() || b"-+.".contains(&b)) => {
                at += 1;
                while at < bytes.len() && bytes[at].is_ascii_alphanumeric() {
                    at += 1;
                }
            }
            b if b.is_ascii_alphanumeric() || b == b'-' || b == b'+' || b == b'.' => {
                let number = b.is_ascii_digit() || b == b'-' || b == b'+' || b == b'.';
                while at < bytes.len()
                    && (bytes[at].is_ascii_alphanumeric() || b"-+._".contains(&bytes[at]))
                {
                    at += 1;
                }
                // A word before `:` is an unquoted key, not a scalar.
                let next = bytes[at..].iter().find(|b| !b.is_ascii_whitespace());
                if next == Some(&b':') && depth > 0 {
                    s.keys += 1;
                } else {
                    s.scalars += 1;
                    s.numbers += usize::from(number);
                }
            }
            _ => at += 1,
        }
    }
    // Roots are what the parser delivers, not what this byte pass guesses: prose words around a
    // fenced reply are no roots (`prose/4096` counted 16 here, `parse_many` yields 1).
    s.roots = OPTIONS.parse_many(bytes).filter(Result::is_ok).count();
    s
}

/// The ladder, as one list, so the timing run and the dump cannot drift apart.
/// Every case any instrument reads: `profile:` rows, `dump:` (the files `tools.ts` hands to
/// command-line rivals) and `get`. One list, because a case reaching some instruments and not
/// others leaves its rivals unmeasured unseen: `dump:` once wrote the ladder alone, so no
/// command-line rival ever read the number, depth, string, damage or root cases.
fn all_cases() -> Vec<(String, String)> {
    let mut cases = synthetic_cases();
    cases.extend(published_cases());
    cases
}

/// The cases this program generates.
fn synthetic_cases() -> Vec<(String, String)> {
    ladder_cases().into_iter().chain(jobs::cases()).collect()
}

/// Every case including the large ones, for the sweeps that must reach each case.
fn all_cases_with_large() -> Vec<(String, String)> {
    let mut cases = all_cases();
    cases.extend(
        LARGE_CASES
            .iter()
            .map(|(name, build)| ((*name).to_owned(), build())),
    );
    // Real cases reach the sweeps too: their floors come from `stats` like every other case's.
    for path in real_files() {
        let (Some(file), Ok(doc)) = (path.file_name(), std::fs::read_to_string(&path)) else {
            continue;
        };
        cases.push((format!("real/{}", file.to_string_lossy()), doc));
    }
    cases
}

/// The real inputs `PJR_BENCH_REAL` names: a colon-separated list of `.json`/`.jsonl` files or
/// folders holding them, read in place and never written (maintainer ruling: plain transcript files
/// are read where they are, copied only when a measurement needs it). Cases are named by file name.
fn real_files() -> Vec<std::path::PathBuf> {
    let Some(list) = std::env::var_os("PJR_BENCH_REAL") else {
        return Vec::new();
    };
    let wanted = |path: &std::path::Path| {
        path.extension()
            .is_some_and(|ext| ext == "json" || ext == "jsonl")
    };
    let mut files = Vec::new();
    for entry in std::env::split_paths(&list) {
        if entry.is_dir() {
            let listed = std::fs::read_dir(&entry).into_iter().flatten().flatten();
            files.extend(listed.map(|e| e.path()).filter(|path| wanted(path)));
        } else if wanted(&entry) {
            files.push(entry);
        }
    }
    files.sort();
    files
}

/// Cases too large to build in every bench process: each is generated only when a row names it,
/// and by the full sweeps (`dump:`, `stats`), which must reach every case.
/// A case name and the function that builds it.
type LargeCase = (&'static str, fn() -> String);

const LARGE_CASES: &[LargeCase] = &[
    ("jsonl/67108864", || jsonl_store(64 << 20)),
    ("jsonl/268435456", || jsonl_store(256 << 20)),
    ("jsonl-escaped-key/67108864", || {
        jsonl_store_with(
            64 << 20,
            r#"{"type":"user","message":{"role":"user","content":"ok","a\u0062":1}}"#,
        )
    }),
    ("damage-jsonl-record/67108864", || {
        jsonl_store_with(
            64 << 20,
            r#"{"type":"user","message":{"role":"user","content":"cut her"#,
        )
    }),
];

/// A JSONL store at gigabyte behaviour (agent-transcript archives searched, explored and read
/// back): agent records one per line, `bytes` in all, past every cache level, so cycles show the
/// memory-bound cost a gigabyte pass pays per byte. Instructions per byte should not depend on the
/// size; two sizes (64 and 256 MiB) exist because one did not (a selection read 6.5x
/// dearer per byte on a 2 GB transcript than on an 80 MB one), so a row that rises with size shows here.
fn jsonl_store(bytes: usize) -> String {
    let mut jsonl = String::with_capacity(bytes);
    let mut seed = 0x6a5e_u64;
    while jsonl.len() < bytes {
        // Record sizes around the p99 file's 2.64 KB mean (80.7 MB over 30,596 records): many short turns, a few
        // long tool results. Smaller records put more envelope per byte and read about 22% dearer per byte.
        for target in [1_000usize, 1_300, 1_600, 2_000, 2_500, 3_000, 3_500, 7_000] {
            jsonl.push_str(&agent_record(target, seed));
            jsonl.push('\n');
            seed += 1;
        }
    }
    jsonl
}

/// The store with ONE `odd` record placed mid-store, the rest clean: per-record declines (an escaped
/// key, a cut record) must cost that record alone, never the whole store.
fn jsonl_store_with(bytes: usize, odd: &str) -> String {
    let store = jsonl_store(bytes);
    let middle = store[..store.len() / 2].rfind('\n').map_or(0, |at| at + 1);
    let mut out = String::with_capacity(store.len() + odd.len() + 1);
    out.push_str(&store[..middle]);
    out.push_str(odd);
    out.push('\n');
    out.push_str(&store[middle..]);
    out
}

/// The case named `name` as bytes: a byte-only case (`jobs::byte_cases`, input that is not UTF-8)
/// first, else the text case.
fn case_bytes(name: &str) -> Option<Vec<u8>> {
    jobs::byte_cases()
        .into_iter()
        .find(|(case, _)| case == name)
        .map(|(_, doc)| doc)
        .or_else(|| case_doc(name).map(String::into_bytes))
}

/// The case named `name`, building only that case when it is a large one. `real/<file>` reads
/// `$PJR_BENCH_REAL/<file>`: real transcripts and model replies stay on the machine (every tracked
/// file is public), while the synthetic cases are only models of them.
fn case_doc(name: &str) -> Option<String> {
    if let Some(rest) = name.strip_prefix("real/") {
        // `real/<file>#k/n`: part k (1-based) of n, cut at line breaks. Bisects a real file whose rows
        // misbehave without copying it: the file is read in place and sliced in memory.
        let (file, part) = rest
            .split_once('#')
            .map_or((rest, None), |(f, p)| (f, Some(p)));
        let path = real_files()
            .into_iter()
            .find(|path| path.file_name().is_some_and(|n| n == file))?;
        let text = std::fs::read_to_string(path).ok()?;
        let Some((k, n)) = part.and_then(|p| p.split_once('/')) else {
            return Some(text);
        };
        let (k, n): (usize, usize) = (k.parse().ok()?, n.parse().ok()?);
        let cut = |i: usize| {
            let at = text.len() * i / n;
            // Bytes, not chars: `at` can fall inside a multi-byte character, a newline byte never does.
            text.as_bytes()[at..]
                .iter()
                .position(|&b| b == b'\n')
                .map_or(text.len(), |nl| at + nl + 1)
        };
        let start = if k <= 1 { 0 } else { cut(k - 1) };
        return Some(text[start..cut(k).max(start)].to_owned());
    }
    // One published file by its name: reading all of them took each count process 400 MB.
    if let Some(stem) = name.strip_prefix("file/") {
        let path = published_dir()?.join(format!("{stem}.json"));
        return std::fs::read_to_string(path).ok();
    }
    match LARGE_CASES.iter().find(|(large, _)| *large == name) {
        Some((_, build)) => Some(build()),
        None => synthetic_cases()
            .into_iter()
            .find(|(case, _)| case == name)
            .map(|(_, doc)| doc),
    }
}

fn ladder_cases() -> Vec<(String, String)> {
    let mut cases: Vec<(String, String)> = Vec::new();
    // Roughly quarter-decade steps, from below one vector register to past the sizes the published
    // JSON benchmarks use, so a crossover cannot fall outside the range.
    for target in [
        16usize, 64, 256, 1_024, 4_096, 16_384, 65_536, 262_144, 1_048_576,
    ] {
        cases.push((format!("ladder/{target}"), realistic(target, 0x5eed)));
    }
    for keys in [8usize, 64, 512, 4_096] {
        cases.push((format!("wide/{keys}"), wide_object(keys)));
    }
    // One agent-transcript line at the median, p90 and p99 line sizes of a measured JSONL transcript,
    // and one so long that the processor cannot learn where its escapes stand, as it does in the others
    // when they are read again and again: what a guess at each escape costs shows only there.
    for target in [1_024usize, 4_096, 32_768, 4_194_304] {
        cases.push((
            format!("transcript/{target}"),
            transcript_line(target, 0x7a11),
        ));
    }
    jobs::recovery::add_damaged_cases(&mut cases);
    cases
}

/// The folder of published files, when the caller names one.
fn published_dir() -> Option<std::path::PathBuf> {
    std::env::var_os("BENCH_FILES").map(std::path::PathBuf::from)
}

fn published_cases() -> Vec<(String, String)> {
    let mut cases = Vec::new();
    // The published benchmarks' files (twitter, citm_catalog, canada), timed only when
    // `BENCH_FILES` names a directory holding them: they are third-party data, never stored in this
    // repository, and the A3 done bar is measured on them. Each `*.json` there becomes `file/<stem>`.
    if let Some(dir) = published_dir() {
        let mut paths: Vec<_> = std::fs::read_dir(&dir)
            .expect("BENCH_FILES names a readable directory")
            .filter_map(|entry| Some(entry.ok()?.path()))
            .filter(|path| path.extension().is_some_and(|e| e == "json"))
            .collect();
        paths.sort();
        for path in paths {
            let stem = path
                .file_stem()
                .unwrap_or_default()
                .to_string_lossy()
                .into_owned();
            let text = std::fs::read_to_string(&path).expect("a UTF-8 JSON file");
            cases.push((format!("file/{stem}"), text));
        }
    }
    cases
}

/// Emits this runtime's rates in the wire format `bench/prior-art/baseline.ts` reads.
///
/// Rust joins the SAME matrix as every JavaScript runtime rather than getting a report of its own.
/// A second comparison system would need a second estimator, a second rounding rule and a second set
/// of documents, and the two would drift with nothing to reveal it — which is the reason
/// `baseline.ts` accepts any command that prints this shape.
///
/// The harness supplies both the input and the expected value from the generator's
/// source rows. Neither package can certify a damaged document by agreeing with itself.
fn baseline() {
    throughput::baseline(&format!("rust {}", env!("BUILT_BY_RUSTC")));
}

/// How long a `profile:` loop runs: 5 s by default (enough samples for a profiler attached to
/// it); `PJR_PROFILE_MS` shortens it for instruction counts, which converge in well under a second.
fn profile_span() -> Duration {
    std::env::var("PJR_PROFILE_MS")
        .ok()
        .and_then(|ms| ms.parse().ok())
        .map_or(Duration::from_secs(5), Duration::from_millis)
}

/// Whether a `profile:` loop runs another call: until `PJR_PROFILE_CALLS` calls when set (exact
/// counts for `insn.ts`, whose two runs must differ in calls however the host schedules them),
/// else until the deadline.
fn profile_more(calls: u64, deadline: Instant) -> bool {
    static LIMIT: LazyLock<Option<u64>> = LazyLock::new(|| {
        std::env::var("PJR_PROFILE_CALLS")
            .ok()
            .and_then(|n| n.parse().ok())
    });
    LIMIT.map_or_else(|| Instant::now() < deadline, |limit| calls < limit)
}

fn profile(subject: &str, case: &str) {
    // Inline paths have no Subject table entry. Record the branch that ran.
    fn inline_result(full: &str, case: &str, adapter: &str, calls: u64, counters: String) {
        println!(
            r#"{{"subject":"{full}","adapter":"profile:{adapter}","case":"{case}","calls":{calls}{counters}}}"#
        );
    }
    // A profile loop outlives a tool that stops waiting for it (a cut `calltrace.ts` left its lldb
    // debuggee looping for hours with no parent): exit once the parent is gone.
    std::thread::spawn(|| {
        loop {
            std::thread::sleep(Duration::from_secs(1));
            if std::os::unix::process::parent_id() == 1 {
                std::process::exit(3);
            }
        }
    });
    // `<get subject>-text`: the same read with the hit fully materialized as compact JSON text
    // (`rust/bench/AGENTS.md` twin rows); `full` keeps the requested name for the printed row.
    let full = subject;
    // Selection jobs (`jobs::JQ_TEXT_JOBS`, `occurrences`) set `jobs::TEXT`, which every subject of
    // those jobs reads once per call.
    const TEXT_JOBS: [&str; 11] = [
        "get",
        "get-stop",
        "search-frequent",
        "search-rare",
        "path-each",
        "path-index",
        "value-prefix",
        "value-equals",
        "key-prefix",
        "key-wide",
        "occurrences",
    ];
    let (subject, text) = match subject.strip_suffix("-text") {
        Some(base)
            if TEXT_JOBS
                .iter()
                .chain(jobs::QUERIES.iter().map(|(job, _, _)| job))
                .any(|job| base == *job || base.ends_with(&format!("-{job}"))) =>
        {
            (base, true)
        }
        _ => (subject, false),
    };
    jobs::TEXT.store(text, std::sync::atomic::Ordering::Relaxed);
    // `profile:get-stop:<transcript|ladder>` loops the `get` mode's stopped read over bytes, as
    // `get` times it: the transcript's first key, or the 64 KB ladder's last `meta.n`. Any other
    // case is refused, never silently replaced by one of these.
    // `profile:sonic-rs-get[-stop]:<case>`: the rival of `get` and `get-stop`, sonic-rs's lazy
    // `get` of the same path (it skips everything off the path without building it), the read a
    // caller wanting one field uses; the same documents and paths as the two modes below.
    // `profile:proto-get-cursor:transcript`: the floor prototype of a stopped `get`:
    // a cursor that reads the root object's members in order, skips values off the
    // path, and builds only the matched one. No recovery; it answers what `get-stop` answers on
    // clean input, so its count is what the floor design may cost at most.
    if subject == "proto-get-cursor" {
        let doc = match case {
            "transcript" => transcript_line(32_768, 0x7a11),
            _ => {
                eprintln!("unknown {subject} case {case}: use transcript");
                std::process::exit(2);
            }
        };
        let start = retired();
        let deadline = Instant::now() + profile_span();
        let mut calls = 0u64;
        while profile_more(calls, deadline) {
            black_box(proto_get_cursor(black_box(doc.as_bytes()), b"type"));
            calls += 1;
        }
        inline_result(full, case, subject, calls, loop_fields(start));
        return;
    }
    if subject == "sonic-rs-get" || subject == "sonic-rs-get-stop" {
        let (doc, path) = match case {
            "transcript" => (
                transcript_line(32_768, 0x7a11),
                vec![sonic_rs::PointerNode::Key("type".into())],
            ),
            "ladder" | "ladder/65536" => {
                let doc = realistic(65_536, 0x5eed);
                let last = serde_json::from_str::<serde_json::Value>(&doc)
                    .ok()
                    .and_then(|value| value.as_array().map(Vec::len))
                    .unwrap_or(1)
                    - 1;
                let path = vec![
                    sonic_rs::PointerNode::Index(last),
                    sonic_rs::PointerNode::Key("meta".into()),
                    sonic_rs::PointerNode::Key("n".into()),
                ];
                (doc, path)
            }
            // sonic-rs's own `get_from` bench: `search_metadata.count`, the member after the
            // whole `statuses` array, so the read is almost all skipping.
            "file/twitter" => (
                case_doc(case).unwrap_or_else(|| {
                    eprintln!("file/twitter needs BENCH_FILES (insn.ts sets it)");
                    std::process::exit(2);
                }),
                vec![
                    sonic_rs::PointerNode::Key("search_metadata".into()),
                    sonic_rs::PointerNode::Key("count".into()),
                ],
            ),
            _ => {
                eprintln!(
                    "unknown {subject} case {case}: use transcript, ladder, ladder/65536 or file/twitter"
                );
                std::process::exit(2);
            }
        };
        let start = retired();
        let deadline = Instant::now() + profile_span();
        let mut calls = 0u64;
        while profile_more(calls, deadline) {
            let hit = sonic_rs::get(black_box(doc.as_bytes()), &path);
            if text {
                black_box(hit.ok().and_then(|lazy| {
                    sonic_rs::from_str::<sonic_rs::Value>(lazy.as_raw_str())
                        .ok()
                        .and_then(|value| sonic_rs::to_string(&value).ok())
                }));
            } else {
                black_box(hit.is_ok());
            }
            calls += 1;
        }
        inline_result(full, case, subject, calls, loop_fields(start));
        return;
    }
    // Tree-crate rivals of `get` and `get-stop` (`rival-matrix.ts`): a whole parse, then the
    // path walked on the tree, as those crates' callers read one field; same paths as above.
    if let Some(krate) = subject
        .strip_suffix("-get-stop")
        .or_else(|| subject.strip_suffix("-get"))
        .filter(|k| {
            [
                "serde_json",
                "simd-json",
                "jiter",
                "struson",
                "yyjson",
                "simdjson",
            ]
            .contains(k)
        })
    {
        use trees::Step;
        let (doc, path) = match case {
            "transcript" => (transcript_line(32_768, 0x7a11), vec![Step::Key("type")]),
            "ladder" | "ladder/65536" => {
                let doc = realistic(65_536, 0x5eed);
                let last = serde_json::from_str::<serde_json::Value>(&doc)
                    .ok()
                    .and_then(|value| value.as_array().map(Vec::len))
                    .unwrap_or(1)
                    - 1;
                (
                    doc,
                    vec![Step::Index(last), Step::Key("meta"), Step::Key("n")],
                )
            }
            "file/twitter" => (
                case_doc(case).unwrap_or_else(|| {
                    eprintln!("file/twitter needs BENCH_FILES (insn.ts sets it)");
                    std::process::exit(2);
                }),
                vec![Step::Key("search_metadata"), Step::Key("count")],
            ),
            _ => {
                eprintln!("unknown {subject} case {case}: use transcript, ladder or file/twitter");
                std::process::exit(2);
            }
        };
        // The same path as a JSON Pointer, for the C and C++ rivals (`native/shim.cpp` get).
        #[cfg(pjr_native)]
        let pointer: String = path
            .iter()
            .map(|step| match step {
                Step::Key(key) => format!("/{key}"),
                Step::Index(at) => format!("/{at}"),
            })
            .collect();
        let read = |input: &[u8]| -> usize {
            match (krate, text) {
                // SAFETY: the shim reads both slices within their lengths and keeps neither.
                #[cfg(pjr_native)]
                ("yyjson", _) => unsafe {
                    pjr_yyjson_get(
                        input.as_ptr(),
                        input.len(),
                        pointer.as_ptr(),
                        pointer.len(),
                        text,
                    )
                },
                // SAFETY: as above.
                #[cfg(pjr_native)]
                ("simdjson", _) => unsafe {
                    pjr_simdjson_get(
                        input.as_ptr(),
                        input.len(),
                        pointer.as_ptr(),
                        pointer.len(),
                        text,
                    )
                },
                ("serde_json", false) => trees::serde(input).map_or(0, |v| trees::get(&v, &path)),
                ("serde_json", true) => {
                    trees::serde(input).map_or(0, |v| trees::get_text(&v, &path))
                }
                ("struson", false) => trees::struson(input).map_or(0, |v| trees::get(&v, &path)),
                ("struson", true) => {
                    trees::struson(input).map_or(0, |v| trees::get_text(&v, &path))
                }
                ("jiter", false) => trees::jiter(input).map_or(0, |v| trees::get(&v, &path)),
                ("jiter", true) => trees::jiter(input).map_or(0, |v| trees::get_text(&v, &path)),
                (_, false) => trees::with_simd(input, |v| trees::get(v, &path)).unwrap_or(0),
                (_, true) => trees::with_simd(input, |v| trees::get_text(v, &path)).unwrap_or(0),
            }
        };
        let start = retired();
        let deadline = Instant::now() + profile_span();
        let mut calls = 0u64;
        while profile_more(calls, deadline) {
            black_box(read(black_box(doc.as_bytes())));
            calls += 1;
        }
        inline_result(full, case, subject, calls, loop_fields(start));
        return;
    }
    if subject == "get-stop" {
        use partial_json_repair::AzaJsonPathSegment as Segment;
        let (doc, path) = match case {
            "transcript" => (
                transcript_line(32_768, 0x7a11),
                vec![Segment::Key("type".into())],
            ),
            "ladder" => {
                let doc = realistic(65_536, 0x5eed);
                let last = serde_json::from_str::<serde_json::Value>(&doc)
                    .ok()
                    .and_then(|value| value.as_array().map(Vec::len))
                    .unwrap_or(1)
                    - 1;
                let path = vec![
                    Segment::Index(last),
                    Segment::Key("meta".into()),
                    Segment::Key("n".into()),
                ];
                (doc, path)
            }
            // The same path sonic-rs's `get_from` bench reads (see `sonic-rs-get` above).
            "file/twitter" => (
                case_doc(case).unwrap_or_else(|| {
                    eprintln!("file/twitter needs BENCH_FILES (insn.ts sets it)");
                    std::process::exit(2);
                }),
                vec![
                    Segment::Key("search_metadata".into()),
                    Segment::Key("count".into()),
                ],
            ),
            _ => {
                eprintln!("unknown get-stop case {case}: use transcript, ladder or file/twitter");
                std::process::exit(2);
            }
        };
        // A one-field read: the path compiled once, then `get` per input (its
        // unread value handed back as is).
        let parser = partial_json_repair::AzaJsonParser::default()
            .select(vec![path])
            .expect("selector")
            .stop_after_matches();
        let start = retired();
        let deadline = Instant::now() + profile_span();
        let mut calls = 0u64;
        while profile_more(calls, deadline) {
            let got = parser.get(black_box(doc.as_bytes()));
            if text {
                black_box(match got {
                    partial_json_repair::AzaJsonGot::Lazy(unread) => {
                        partial_json_repair::to_string(&unread.read().root()).ok()
                    }
                    partial_json_repair::AzaJsonGot::Recovered(found) => found
                        .ok()
                        .and_then(|matches| matches.value.into_iter().next())
                        .and_then(|hit| partial_json_repair::to_string(&hit.value.root()).ok()),
                });
            } else {
                black_box(got);
            }
            calls += 1;
        }
        // `insn.ts` divides retired instructions by this count; without it the mode is unmeasurable.
        inline_result(full, case, subject, calls, loop_fields(start));
        return;
    }
    // `profile:get:<case>` loops our selected path read of a ladder case at its last element's
    // `meta.n` (the `get` mode's query), so a sampler sees the selection route alone.
    if subject == "get" {
        use partial_json_repair::AzaJsonPathSegment as Segment;
        let Some((_, doc)) = case_doc(case).map(|doc| ((), doc)) else {
            eprintln!("unknown case {case}");
            std::process::exit(2);
        };
        let last = serde_json::from_str::<serde_json::Value>(&doc)
            .ok()
            .and_then(|value| value.as_array().map(Vec::len))
            .unwrap_or(1)
            - 1;
        let parser = partial_json_repair::AzaJsonParser::default()
            .select(vec![vec![
                Segment::Index(last),
                Segment::Key("meta".into()),
                Segment::Key("n".into()),
            ]])
            .expect("selector");
        let start = retired();
        let deadline = Instant::now() + profile_span();
        let mut calls = 0u64;
        // The rival's pipeline as our crate serves it: a plain path reads through the copy's lazy
        // `get` (skip off the path, parse only the hit) and hands the hit out as the copy's node,
        // written by the copy's writer on the `-text` twin, as `sonic-rs-get` does.
        while profile_more(calls, deadline) {
            let mut found = false;
            let recovered = parser.for_each_match(black_box(doc.as_bytes()), |hit| {
                if text {
                    let mut out = String::new();
                    let _ = partial_json_repair::to_string_into(&hit, &mut out);
                    black_box(out);
                } else {
                    black_box(hit);
                }
                found = true;
            });
            if let Some(read) = recovered {
                for item in read.flatten() {
                    if text {
                        let _ = black_box(partial_json_repair::to_string(&item.value.value.root()));
                    } else {
                        black_box(item);
                    }
                    found = true;
                }
            }
            black_box(found);
            calls += 1;
        }
        // `insn.ts` divides retired instructions by this count; without it the mode is unmeasurable.
        inline_result(full, case, subject, calls, loop_fields(start));
        return;
    }
    let stream = subjects![
        Subject {
            name: "actson-stream",
            run: actson_stream,
        },
        Subject {
            name: "jsonmodem-stream",
            run: jsonmodem_stream,
        },
    ];
    // One subject per caller job the plain subjects do not reach (`jobs.rs`).
    let jobs = subjects![
        Subject {
            name: "proto-byte-table",
            run: jobs::proto_byte_table,
        },
        Subject {
            name: "ours-read-view",
            run: jobs::read_view_stream,
        },
        Subject {
            name: "ours-change-view",
            run: jobs::change_view_stream,
        },
        Subject {
            name: "ours-open-view",
            run: jobs::open_view_stream,
        },
        Subject {
            name: "proto-parse",
            run: repair_proto::repair_pass,
        },
        Subject {
            name: "proto-parse-grammar",
            run: repair_proto::repair_pass_grammar,
        },
        Subject {
            name: "proto-parse-words",
            run: repair_proto::repair_pass_words,
        },
        Subject {
            name: "proto-parse-escapes",
            run: repair_proto::repair_pass_escapes,
        },
        Subject {
            name: "proto-parse-prose",
            run: repair_proto::repair_pass_prose,
        },
        Subject {
            name: "proto-search-rare",
            run: jobs::proto_search_rare,
        },
        Subject {
            name: "proto-select-stage1",
            run: jobs::proto_select_stage1,
        },
        Subject {
            name: "proto-select-fused",
            run: jobs::proto_select_fused,
        },
        Subject {
            name: "proto-validate",
            run: jobs::proto_validate::<1>,
        },
        Subject {
            name: "proto-resume",
            run: jobs::proto_resume,
        },
        Subject {
            name: "proto-resume-dirty",
            run: jobs::proto_resume_dirty,
        },
        Subject {
            name: "proto-descent",
            run: jobs::proto_descent::<false>,
        },
        Subject {
            name: "proto-descent-post",
            run: jobs::proto_descent::<true>,
        },
        Subject {
            name: "proto-emit",
            run: jobs::proto_emit::<true, 0>,
        },
        Subject {
            name: "proto-emit-nonodes",
            run: jobs::proto_emit::<false, 0>,
        },
        Subject {
            name: "proto-emit-min",
            run: jobs::proto_emit::<false, 1>,
        },
        Subject {
            name: "proto-emit-events",
            run: jobs::proto_emit::<false, 2>,
        },
        Subject {
            name: "proto-emit-flat",
            run: jobs::proto_emit::<false, 3>,
        },
        Subject {
            name: "proto-emit-raw",
            run: jobs::proto_emit::<true, 4>,
        },
        Subject {
            name: "proto-emit-tier",
            run: jobs::proto_emit::<false, 5>,
        },
        Subject {
            name: "proto-validate-notok",
            run: jobs::proto_validate::<0>,
        },
        Subject {
            name: "proto-mask-grammar",
            run: jobs::proto_mask_grammar::<true>,
        },
        Subject {
            name: "proto-mask-planes",
            run: jobs::proto_mask_grammar::<false>,
        },
        #[cfg(target_arch = "aarch64")]
        Subject {
            name: "proto-search-lazy",
            run: jobs::proto_search_lazy,
        },
        Subject {
            name: "proto-select-search-frequent",
            run: select_proto::search_frequent,
        },
        Subject {
            name: "proto-select-path-each",
            run: select_proto::path_each,
        },
        Subject {
            name: "proto-select-key-prefix",
            run: select_proto::key_prefix,
        },
        Subject {
            name: "proto-select-key-wide",
            run: select_proto::key_wide,
        },
        Subject {
            name: "proto-select-value-prefix",
            run: select_proto::value_prefix,
        },
        Subject {
            name: "proto-select-value-equals",
            run: select_proto::value_equals,
        },
        Subject {
            name: "ours-mixed",
            run: ours_mixed,
        },
        Subject {
            name: "ours-reported",
            run: jobs::reported,
        },
        Subject {
            name: "ours-stepped",
            run: jobs::stepped,
        },
        Subject {
            name: "ours-malformed",
            run: jobs::malformed_bytes,
        },
        Subject {
            name: "ours-path-each",
            run: jobs::path_each,
        },
        Subject {
            name: "ours-sel-opt-locations",
            run: jobs::path_each_locations,
        },
        Subject {
            name: "ours-sel-opt-resolve",
            run: jobs::path_each_resolve,
        },
        Subject {
            name: "ours-sel-opt-drop-dangerous",
            run: jobs::path_each_drop_dangerous,
        },
        Subject {
            name: "ours-sel-opt-diagnostics",
            run: jobs::path_each_diagnostics,
        },
        Subject {
            name: "ours-path-index",
            run: jobs::path_index,
        },
        Subject {
            name: "ours-search-frequent",
            run: jobs::search_frequent,
        },
        Subject {
            name: "ours-key-prefix",
            run: jobs::key_prefix,
        },
        Subject {
            name: "ours-text-stream",
            run: jobs::text_stream,
        },
        Subject {
            name: "ours-key-wide",
            run: jobs::key_wide,
        },
        Subject {
            name: "ours-value-prefix",
            run: jobs::value_prefix,
        },
        Subject {
            name: "ours-value-equals",
            run: jobs::value_equals,
        },
        Subject {
            name: "ours-occurrences",
            run: jobs::occurrences,
        },
        Subject {
            name: "ours-skip-subtree",
            run: jobs::skip_subtree,
        },
        Subject {
            name: "ours-shape",
            run: jobs::shape_document,
        },
        Subject {
            name: "ours-shape-records",
            run: jobs::shape_records,
        },
        Subject {
            name: "ours-record-shape",
            run: jobs::record_shape,
        },
        Subject {
            name: "ours-select-records",
            run: jobs::select_records,
        },
        Subject {
            name: "ours-fragments",
            run: jobs::fragment_stream,
        },
        Subject {
            name: "ours-selected-stream",
            run: jobs::selected_stream,
        },
        Subject {
            name: "ours-reader",
            run: jobs::reader_records,
        },
        Subject {
            name: "ours-many",
            run: jobs::many_records,
        },
        Subject {
            name: "ours-typed-reply",
            run: jobs::typed_reply,
        },
        Subject {
            name: "serde_json-typed-reply",
            run: jobs::typed_reply_serde,
        },
        Subject {
            name: "sonic-rs-typed-reply",
            run: jobs::typed_reply_sonic,
        },
        Subject {
            name: "jsonrepair-rs-typed-reply",
            run: jobs::typed_reply_jsonrepair,
        },
        Subject {
            name: "llm_json-typed-reply",
            run: jobs::typed_reply_llm_json,
        },
        Subject {
            name: "jsonrepair-rs-typed",
            run: jobs::typed_fill_jsonrepair,
        },
        Subject {
            name: "llm_json-typed",
            run: jobs::typed_fill_llm_json,
        },
        Subject {
            name: "ours-nested",
            run: jobs::nested_json,
        },
        Subject {
            name: "ours-typed",
            run: jobs::typed_fill,
        },
        Subject {
            name: "ours-typed-recover",
            run: jobs::typed_fill_recover,
        },
        Subject {
            name: "serde_json-typed",
            run: jobs::typed_fill_serde,
        },
        Subject {
            name: "serde_json-typed-tree",
            run: jobs::typed_tree_serde,
        },
        Subject {
            name: "ours-iter",
            run: jobs::direct::ours_iter,
        },
        Subject {
            name: "serde_json-iter",
            run: jobs::direct::serde_json_iter,
        },
        Subject {
            name: "simd-json-iter",
            run: jobs::direct::simd_json_iter,
        },
        Subject {
            name: "struson-iter",
            run: jobs::direct::struson_iter,
        },
        Subject {
            name: "sonic-rs-iter",
            run: jobs::direct::sonic_rs_iter,
        },
        Subject {
            name: "jiter-iter",
            run: jobs::iter_jiter,
        },
        // Parsed, and then every value used: what a parse leaves for later is paid here.
        Subject {
            name: "ours-walked",
            run: ours_walked,
        },
        Subject {
            name: "ours-converted-walked",
            run: ours_converted_walked,
        },
        Subject {
            name: "ours-each",
            run: ours_each,
        },
        Subject {
            name: "ours-converted-each",
            run: ours_converted_each,
        },
        // The same uses with no document made.
        Subject {
            name: "ours-gather",
            run: gather::ours,
        },
        Subject {
            name: "sonic-rs-gather",
            run: gather::sonic,
        },
        Subject {
            name: "serde_json-gather",
            run: gather::serde_json,
        },
        Subject {
            name: "jiter-gather",
            run: gather::jiter,
        },
        #[cfg(pjr_native)]
        Subject {
            name: "simdjson-gather",
            run: simdjson_gather,
        },
        Subject {
            name: "sonic-rs-walked",
            run: sonic_walked,
        },
        Subject {
            name: "simd-json-walked",
            run: simd_walked,
        },
        Subject {
            name: "serde_json-walked",
            run: serde_walked,
        },
        Subject {
            name: "jiter-walked",
            run: jiter_walked,
        },
        Subject {
            name: "struson-walked",
            run: struson_walked,
        },
        Subject {
            name: "tinyjson-walked",
            run: tinyjson_walked,
        },
        #[cfg(pjr_native)]
        Subject {
            name: "yyjson-walked",
            run: yyjson_walked,
        },
        #[cfg(pjr_native)]
        Subject {
            name: "simdjson-walked",
            run: simdjson_walked,
        },
        Subject {
            name: "jiter-typed",
            run: jobs::typed_fill_jiter,
        },
        Subject {
            name: "jiter-typed-reply",
            run: jobs::typed_reply_jiter,
        },
        Subject {
            name: "jiter-serde-value",
            run: jobs::serde_value_jiter,
        },
        Subject {
            name: "struson-serde-value",
            run: jobs::serde_value_struson,
        },
        Subject {
            name: "ours-rs-canada-second",
            run: jobs::query_ours::<0>,
        },
        Subject {
            name: "sonic-rs-rs-canada-second",
            run: jobs::query_sonic::<0>,
        },
        Subject {
            name: "serde_json-rs-canada-second",
            run: jobs::query_serde::<0>,
        },
        Subject {
            name: "simd-json-rs-canada-second",
            run: jobs::query_simd::<0>,
        },
        #[cfg(pjr_native)]
        Subject {
            name: "yyjson-rs-canada-second",
            run: query_yyjson::<0>,
        },
        #[cfg(pjr_native)]
        Subject {
            name: "simdjson-rs-canada-second",
            run: query_simdjson::<0>,
        },
        Subject {
            name: "jiter-rs-canada-second",
            run: jobs::query_jiter::<0>,
        },
        Subject {
            name: "struson-rs-canada-second",
            run: jobs::query_struson::<0>,
        },
        Subject {
            name: "rsonpath-rs-canada-second",
            run: jobs::query_rsonpath::<0>,
        },
        Subject {
            name: "serde_json_path-rs-canada-second",
            run: jobs::query_serde_path::<0>,
        },
        Subject {
            name: "jsonpath-rust-rs-canada-second",
            run: jobs::query_jsonpath_rust::<0>,
        },
        Subject {
            name: "ours-rs-canada-coord",
            run: jobs::query_ours::<1>,
        },
        Subject {
            name: "sonic-rs-rs-canada-coord",
            run: jobs::query_sonic::<1>,
        },
        Subject {
            name: "serde_json-rs-canada-coord",
            run: jobs::query_serde::<1>,
        },
        Subject {
            name: "simd-json-rs-canada-coord",
            run: jobs::query_simd::<1>,
        },
        #[cfg(pjr_native)]
        Subject {
            name: "yyjson-rs-canada-coord",
            run: query_yyjson::<1>,
        },
        #[cfg(pjr_native)]
        Subject {
            name: "simdjson-rs-canada-coord",
            run: query_simdjson::<1>,
        },
        Subject {
            name: "jiter-rs-canada-coord",
            run: jobs::query_jiter::<1>,
        },
        Subject {
            name: "struson-rs-canada-coord",
            run: jobs::query_struson::<1>,
        },
        Subject {
            name: "rsonpath-rs-canada-coord",
            run: jobs::query_rsonpath::<1>,
        },
        Subject {
            name: "serde_json_path-rs-canada-coord",
            run: jobs::query_serde_path::<1>,
        },
        Subject {
            name: "jsonpath-rust-rs-canada-coord",
            run: jobs::query_jsonpath_rust::<1>,
        },
        Subject {
            name: "ours-rs-citm-seat",
            run: jobs::query_ours::<2>,
        },
        Subject {
            name: "sonic-rs-rs-citm-seat",
            run: jobs::query_sonic::<2>,
        },
        Subject {
            name: "serde_json-rs-citm-seat",
            run: jobs::query_serde::<2>,
        },
        Subject {
            name: "simd-json-rs-citm-seat",
            run: jobs::query_simd::<2>,
        },
        #[cfg(pjr_native)]
        Subject {
            name: "yyjson-rs-citm-seat",
            run: query_yyjson::<2>,
        },
        #[cfg(pjr_native)]
        Subject {
            name: "simdjson-rs-citm-seat",
            run: query_simdjson::<2>,
        },
        Subject {
            name: "jiter-rs-citm-seat",
            run: jobs::query_jiter::<2>,
        },
        Subject {
            name: "struson-rs-citm-seat",
            run: jobs::query_struson::<2>,
        },
        Subject {
            name: "rsonpath-rs-citm-seat",
            run: jobs::query_rsonpath::<2>,
        },
        Subject {
            name: "serde_json_path-rs-citm-seat",
            run: jobs::query_serde_path::<2>,
        },
        Subject {
            name: "jsonpath-rust-rs-citm-seat",
            run: jobs::query_jsonpath_rust::<2>,
        },
        Subject {
            name: "ours-rs-twitter-count",
            run: jobs::query_ours::<3>,
        },
        Subject {
            name: "sonic-rs-rs-twitter-count",
            run: jobs::query_sonic::<3>,
        },
        Subject {
            name: "serde_json-rs-twitter-count",
            run: jobs::query_serde::<3>,
        },
        Subject {
            name: "simd-json-rs-twitter-count",
            run: jobs::query_simd::<3>,
        },
        #[cfg(pjr_native)]
        Subject {
            name: "yyjson-rs-twitter-count",
            run: query_yyjson::<3>,
        },
        #[cfg(pjr_native)]
        Subject {
            name: "simdjson-rs-twitter-count",
            run: query_simdjson::<3>,
        },
        Subject {
            name: "jiter-rs-twitter-count",
            run: jobs::query_jiter::<3>,
        },
        Subject {
            name: "struson-rs-twitter-count",
            run: jobs::query_struson::<3>,
        },
        Subject {
            name: "rsonpath-rs-twitter-count",
            run: jobs::query_rsonpath::<3>,
        },
        Subject {
            name: "serde_json_path-rs-twitter-count",
            run: jobs::query_serde_path::<3>,
        },
        Subject {
            name: "jsonpath-rust-rs-twitter-count",
            run: jobs::query_jsonpath_rust::<3>,
        },
        Subject {
            name: "ours-rs-twitter-any-count",
            run: jobs::query_ours::<4>,
        },
        Subject {
            name: "sonic-rs-rs-twitter-any-count",
            run: jobs::query_sonic::<4>,
        },
        Subject {
            name: "serde_json-rs-twitter-any-count",
            run: jobs::query_serde::<4>,
        },
        Subject {
            name: "simd-json-rs-twitter-any-count",
            run: jobs::query_simd::<4>,
        },
        #[cfg(pjr_native)]
        Subject {
            name: "yyjson-rs-twitter-any-count",
            run: query_yyjson::<4>,
        },
        #[cfg(pjr_native)]
        Subject {
            name: "simdjson-rs-twitter-any-count",
            run: query_simdjson::<4>,
        },
        Subject {
            name: "jiter-rs-twitter-any-count",
            run: jobs::query_jiter::<4>,
        },
        Subject {
            name: "struson-rs-twitter-any-count",
            run: jobs::query_struson::<4>,
        },
        Subject {
            name: "rsonpath-rs-twitter-any-count",
            run: jobs::query_rsonpath::<4>,
        },
        Subject {
            name: "serde_json_path-rs-twitter-any-count",
            run: jobs::query_serde_path::<4>,
        },
        Subject {
            name: "jsonpath-rust-rs-twitter-any-count",
            run: jobs::query_jsonpath_rust::<4>,
        },
        Subject {
            name: "ours-rs-user-mention",
            run: jobs::query_ours::<5>,
        },
        Subject {
            name: "sonic-rs-rs-user-mention",
            run: jobs::query_sonic::<5>,
        },
        Subject {
            name: "serde_json-rs-user-mention",
            run: jobs::query_serde::<5>,
        },
        Subject {
            name: "simd-json-rs-user-mention",
            run: jobs::query_simd::<5>,
        },
        #[cfg(pjr_native)]
        Subject {
            name: "yyjson-rs-user-mention",
            run: query_yyjson::<5>,
        },
        #[cfg(pjr_native)]
        Subject {
            name: "simdjson-rs-user-mention",
            run: query_simdjson::<5>,
        },
        Subject {
            name: "jiter-rs-user-mention",
            run: jobs::query_jiter::<5>,
        },
        Subject {
            name: "struson-rs-user-mention",
            run: jobs::query_struson::<5>,
        },
        Subject {
            name: "rsonpath-rs-user-mention",
            run: jobs::query_rsonpath::<5>,
        },
        Subject {
            name: "serde_json_path-rs-user-mention",
            run: jobs::query_serde_path::<5>,
        },
        Subject {
            name: "jsonpath-rust-rs-user-mention",
            run: jobs::query_jsonpath_rust::<5>,
        },
        Subject {
            name: "ours-rs-first-index",
            run: jobs::query_ours::<6>,
        },
        Subject {
            name: "sonic-rs-rs-first-index",
            run: jobs::query_sonic::<6>,
        },
        Subject {
            name: "serde_json-rs-first-index",
            run: jobs::query_serde::<6>,
        },
        Subject {
            name: "simd-json-rs-first-index",
            run: jobs::query_simd::<6>,
        },
        #[cfg(pjr_native)]
        Subject {
            name: "yyjson-rs-first-index",
            run: query_yyjson::<6>,
        },
        #[cfg(pjr_native)]
        Subject {
            name: "simdjson-rs-first-index",
            run: query_simdjson::<6>,
        },
        Subject {
            name: "jiter-rs-first-index",
            run: jobs::query_jiter::<6>,
        },
        Subject {
            name: "struson-rs-first-index",
            run: jobs::query_struson::<6>,
        },
        Subject {
            name: "rsonpath-rs-first-index",
            run: jobs::query_rsonpath::<6>,
        },
        Subject {
            name: "serde_json_path-rs-first-index",
            run: jobs::query_serde_path::<6>,
        },
        Subject {
            name: "jsonpath-rust-rs-first-index",
            run: jobs::query_jsonpath_rust::<6>,
        },
        Subject {
            name: "ours-rs-ast-nested-inner",
            run: jobs::query_ours::<7>,
        },
        Subject {
            name: "sonic-rs-rs-ast-nested-inner",
            run: jobs::query_sonic::<7>,
        },
        Subject {
            name: "serde_json-rs-ast-nested-inner",
            run: jobs::query_serde::<7>,
        },
        Subject {
            name: "simd-json-rs-ast-nested-inner",
            run: jobs::query_simd::<7>,
        },
        #[cfg(pjr_native)]
        Subject {
            name: "yyjson-rs-ast-nested-inner",
            run: query_yyjson::<7>,
        },
        #[cfg(pjr_native)]
        Subject {
            name: "simdjson-rs-ast-nested-inner",
            run: query_simdjson::<7>,
        },
        Subject {
            name: "jiter-rs-ast-nested-inner",
            run: jobs::query_jiter::<7>,
        },
        Subject {
            name: "struson-rs-ast-nested-inner",
            run: jobs::query_struson::<7>,
        },
        Subject {
            name: "rsonpath-rs-ast-nested-inner",
            run: jobs::query_rsonpath::<7>,
        },
        Subject {
            name: "serde_json_path-rs-ast-nested-inner",
            run: jobs::query_serde_path::<7>,
        },
        Subject {
            name: "jsonpath-rust-rs-ast-nested-inner",
            run: jobs::query_jsonpath_rust::<7>,
        },
        Subject {
            name: "ours-rs-ast-inner-first",
            run: jobs::query_ours::<8>,
        },
        Subject {
            name: "sonic-rs-rs-ast-inner-first",
            run: jobs::query_sonic::<8>,
        },
        Subject {
            name: "serde_json-rs-ast-inner-first",
            run: jobs::query_serde::<8>,
        },
        Subject {
            name: "simd-json-rs-ast-inner-first",
            run: jobs::query_simd::<8>,
        },
        #[cfg(pjr_native)]
        Subject {
            name: "yyjson-rs-ast-inner-first",
            run: query_yyjson::<8>,
        },
        #[cfg(pjr_native)]
        Subject {
            name: "simdjson-rs-ast-inner-first",
            run: query_simdjson::<8>,
        },
        Subject {
            name: "jiter-rs-ast-inner-first",
            run: jobs::query_jiter::<8>,
        },
        Subject {
            name: "struson-rs-ast-inner-first",
            run: jobs::query_struson::<8>,
        },
        Subject {
            name: "rsonpath-rs-ast-inner-first",
            run: jobs::query_rsonpath::<8>,
        },
        Subject {
            name: "serde_json_path-rs-ast-inner-first",
            run: jobs::query_serde_path::<8>,
        },
        Subject {
            name: "jsonpath-rust-rs-ast-inner-first",
            run: jobs::query_jsonpath_rust::<8>,
        },
        Subject {
            name: "ours-rs-bestbuy-video",
            run: jobs::query_ours::<9>,
        },
        Subject {
            name: "sonic-rs-rs-bestbuy-video",
            run: jobs::query_sonic::<9>,
        },
        Subject {
            name: "serde_json-rs-bestbuy-video",
            run: jobs::query_serde::<9>,
        },
        Subject {
            name: "simd-json-rs-bestbuy-video",
            run: jobs::query_simd::<9>,
        },
        #[cfg(pjr_native)]
        Subject {
            name: "yyjson-rs-bestbuy-video",
            run: query_yyjson::<9>,
        },
        #[cfg(pjr_native)]
        Subject {
            name: "simdjson-rs-bestbuy-video",
            run: query_simdjson::<9>,
        },
        Subject {
            name: "jiter-rs-bestbuy-video",
            run: jobs::query_jiter::<9>,
        },
        Subject {
            name: "struson-rs-bestbuy-video",
            run: jobs::query_struson::<9>,
        },
        Subject {
            name: "rsonpath-rs-bestbuy-video",
            run: jobs::query_rsonpath::<9>,
        },
        Subject {
            name: "serde_json_path-rs-bestbuy-video",
            run: jobs::query_serde_path::<9>,
        },
        Subject {
            name: "jsonpath-rust-rs-bestbuy-video",
            run: jobs::query_jsonpath_rust::<9>,
        },
        Subject {
            name: "ours-rs-bestbuy-any-video",
            run: jobs::query_ours::<10>,
        },
        Subject {
            name: "sonic-rs-rs-bestbuy-any-video",
            run: jobs::query_sonic::<10>,
        },
        Subject {
            name: "serde_json-rs-bestbuy-any-video",
            run: jobs::query_serde::<10>,
        },
        Subject {
            name: "simd-json-rs-bestbuy-any-video",
            run: jobs::query_simd::<10>,
        },
        #[cfg(pjr_native)]
        Subject {
            name: "yyjson-rs-bestbuy-any-video",
            run: query_yyjson::<10>,
        },
        #[cfg(pjr_native)]
        Subject {
            name: "simdjson-rs-bestbuy-any-video",
            run: query_simdjson::<10>,
        },
        Subject {
            name: "jiter-rs-bestbuy-any-video",
            run: jobs::query_jiter::<10>,
        },
        Subject {
            name: "struson-rs-bestbuy-any-video",
            run: jobs::query_struson::<10>,
        },
        Subject {
            name: "rsonpath-rs-bestbuy-any-video",
            run: jobs::query_rsonpath::<10>,
        },
        Subject {
            name: "serde_json_path-rs-bestbuy-any-video",
            run: jobs::query_serde_path::<10>,
        },
        Subject {
            name: "jsonpath-rust-rs-bestbuy-any-video",
            run: jobs::query_jsonpath_rust::<10>,
        },
        Subject {
            name: "ours-rs-bestbuy-all",
            run: jobs::query_ours::<11>,
        },
        Subject {
            name: "sonic-rs-rs-bestbuy-all",
            run: jobs::query_sonic::<11>,
        },
        Subject {
            name: "serde_json-rs-bestbuy-all",
            run: jobs::query_serde::<11>,
        },
        Subject {
            name: "simd-json-rs-bestbuy-all",
            run: jobs::query_simd::<11>,
        },
        #[cfg(pjr_native)]
        Subject {
            name: "yyjson-rs-bestbuy-all",
            run: query_yyjson::<11>,
        },
        #[cfg(pjr_native)]
        Subject {
            name: "simdjson-rs-bestbuy-all",
            run: query_simdjson::<11>,
        },
        Subject {
            name: "jiter-rs-bestbuy-all",
            run: jobs::query_jiter::<11>,
        },
        Subject {
            name: "struson-rs-bestbuy-all",
            run: jobs::query_struson::<11>,
        },
        Subject {
            name: "rsonpath-rs-bestbuy-all",
            run: jobs::query_rsonpath::<11>,
        },
        Subject {
            name: "serde_json_path-rs-bestbuy-all",
            run: jobs::query_serde_path::<11>,
        },
        Subject {
            name: "jsonpath-rust-rs-bestbuy-all",
            run: jobs::query_jsonpath_rust::<11>,
        },
        Subject {
            name: "ours-rs-google-steps",
            run: jobs::query_ours::<12>,
        },
        Subject {
            name: "sonic-rs-rs-google-steps",
            run: jobs::query_sonic::<12>,
        },
        Subject {
            name: "serde_json-rs-google-steps",
            run: jobs::query_serde::<12>,
        },
        Subject {
            name: "simd-json-rs-google-steps",
            run: jobs::query_simd::<12>,
        },
        #[cfg(pjr_native)]
        Subject {
            name: "yyjson-rs-google-steps",
            run: query_yyjson::<12>,
        },
        #[cfg(pjr_native)]
        Subject {
            name: "simdjson-rs-google-steps",
            run: query_simdjson::<12>,
        },
        Subject {
            name: "jiter-rs-google-steps",
            run: jobs::query_jiter::<12>,
        },
        Subject {
            name: "struson-rs-google-steps",
            run: jobs::query_struson::<12>,
        },
        Subject {
            name: "rsonpath-rs-google-steps",
            run: jobs::query_rsonpath::<12>,
        },
        Subject {
            name: "serde_json_path-rs-google-steps",
            run: jobs::query_serde_path::<12>,
        },
        Subject {
            name: "jsonpath-rust-rs-google-steps",
            run: jobs::query_jsonpath_rust::<12>,
        },
        Subject {
            name: "ours-rs-google-modes",
            run: jobs::query_ours::<13>,
        },
        Subject {
            name: "sonic-rs-rs-google-modes",
            run: jobs::query_sonic::<13>,
        },
        Subject {
            name: "serde_json-rs-google-modes",
            run: jobs::query_serde::<13>,
        },
        Subject {
            name: "simd-json-rs-google-modes",
            run: jobs::query_simd::<13>,
        },
        #[cfg(pjr_native)]
        Subject {
            name: "yyjson-rs-google-modes",
            run: query_yyjson::<13>,
        },
        #[cfg(pjr_native)]
        Subject {
            name: "simdjson-rs-google-modes",
            run: query_simdjson::<13>,
        },
        Subject {
            name: "jiter-rs-google-modes",
            run: jobs::query_jiter::<13>,
        },
        Subject {
            name: "struson-rs-google-modes",
            run: jobs::query_struson::<13>,
        },
        Subject {
            name: "rsonpath-rs-google-modes",
            run: jobs::query_rsonpath::<13>,
        },
        Subject {
            name: "serde_json_path-rs-google-modes",
            run: jobs::query_serde_path::<13>,
        },
        Subject {
            name: "jsonpath-rust-rs-google-modes",
            run: jobs::query_jsonpath_rust::<13>,
        },
        Subject {
            name: "ours-rs-google-any-modes",
            run: jobs::query_ours::<14>,
        },
        Subject {
            name: "sonic-rs-rs-google-any-modes",
            run: jobs::query_sonic::<14>,
        },
        Subject {
            name: "serde_json-rs-google-any-modes",
            run: jobs::query_serde::<14>,
        },
        Subject {
            name: "simd-json-rs-google-any-modes",
            run: jobs::query_simd::<14>,
        },
        #[cfg(pjr_native)]
        Subject {
            name: "yyjson-rs-google-any-modes",
            run: query_yyjson::<14>,
        },
        #[cfg(pjr_native)]
        Subject {
            name: "simdjson-rs-google-any-modes",
            run: query_simdjson::<14>,
        },
        Subject {
            name: "jiter-rs-google-any-modes",
            run: jobs::query_jiter::<14>,
        },
        Subject {
            name: "struson-rs-google-any-modes",
            run: jobs::query_struson::<14>,
        },
        Subject {
            name: "rsonpath-rs-google-any-modes",
            run: jobs::query_rsonpath::<14>,
        },
        Subject {
            name: "serde_json_path-rs-google-any-modes",
            run: jobs::query_serde_path::<14>,
        },
        Subject {
            name: "jsonpath-rust-rs-google-any-modes",
            run: jobs::query_jsonpath_rust::<14>,
        },
        Subject {
            name: "ours-rs-walmart-names",
            run: jobs::query_ours::<15>,
        },
        Subject {
            name: "sonic-rs-rs-walmart-names",
            run: jobs::query_sonic::<15>,
        },
        Subject {
            name: "serde_json-rs-walmart-names",
            run: jobs::query_serde::<15>,
        },
        Subject {
            name: "simd-json-rs-walmart-names",
            run: jobs::query_simd::<15>,
        },
        #[cfg(pjr_native)]
        Subject {
            name: "yyjson-rs-walmart-names",
            run: query_yyjson::<15>,
        },
        #[cfg(pjr_native)]
        Subject {
            name: "simdjson-rs-walmart-names",
            run: query_simdjson::<15>,
        },
        Subject {
            name: "jiter-rs-walmart-names",
            run: jobs::query_jiter::<15>,
        },
        Subject {
            name: "struson-rs-walmart-names",
            run: jobs::query_struson::<15>,
        },
        Subject {
            name: "rsonpath-rs-walmart-names",
            run: jobs::query_rsonpath::<15>,
        },
        Subject {
            name: "serde_json_path-rs-walmart-names",
            run: jobs::query_serde_path::<15>,
        },
        Subject {
            name: "jsonpath-rust-rs-walmart-names",
            run: jobs::query_jsonpath_rust::<15>,
        },
        Subject {
            name: "ours-rs-walmart-stock",
            run: jobs::query_ours::<16>,
        },
        Subject {
            name: "sonic-rs-rs-walmart-stock",
            run: jobs::query_sonic::<16>,
        },
        Subject {
            name: "serde_json-rs-walmart-stock",
            run: jobs::query_serde::<16>,
        },
        Subject {
            name: "simd-json-rs-walmart-stock",
            run: jobs::query_simd::<16>,
        },
        #[cfg(pjr_native)]
        Subject {
            name: "yyjson-rs-walmart-stock",
            run: query_yyjson::<16>,
        },
        #[cfg(pjr_native)]
        Subject {
            name: "simdjson-rs-walmart-stock",
            run: query_simdjson::<16>,
        },
        Subject {
            name: "jiter-rs-walmart-stock",
            run: jobs::query_jiter::<16>,
        },
        Subject {
            name: "struson-rs-walmart-stock",
            run: jobs::query_struson::<16>,
        },
        Subject {
            name: "rsonpath-rs-walmart-stock",
            run: jobs::query_rsonpath::<16>,
        },
        Subject {
            name: "serde_json_path-rs-walmart-stock",
            run: jobs::query_serde_path::<16>,
        },
        Subject {
            name: "jsonpath-rust-rs-walmart-stock",
            run: jobs::query_jsonpath_rust::<16>,
        },
        Subject {
            name: "ours-serde-value",
            run: jobs::serde_value_ours,
        },
        Subject {
            name: "serde_json-serde-value",
            run: jobs::serde_value_serde,
        },
        Subject {
            name: "sonic-rs-serde-value",
            run: jobs::serde_value_sonic,
        },
        Subject {
            name: "simd-json-serde-value",
            run: jobs::serde_value_simd,
        },
        Subject {
            name: "sonic-rs-typed-tree",
            run: jobs::typed_tree_sonic,
        },
        Subject {
            name: "sonic-rs-typed",
            run: jobs::typed_fill_sonic,
        },
        Subject {
            name: "ours-typed-tree",
            run: jobs::typed_from_tree,
        },
        Subject {
            name: "ours-exact",
            run: jobs::exact_numbers,
        },
        Subject {
            name: "ours-span",
            run: jobs::first_span,
        },
        Subject {
            name: "ours-utf16",
            run: jobs::utf16_parse,
        },
        Subject {
            name: "ours-merge",
            run: jobs::merge,
        },
        Subject {
            name: "jiter-reparse",
            run: jobs::reparse_jiter,
        },
        Subject {
            name: "ours-schema-view",
            run: jobs::schema_view_stream,
        },
        Subject {
            name: "ours-schema-change",
            run: jobs::schema_change_stream,
        },
        Subject {
            name: "deser-incomplete-typed-reparse",
            run: jobs::reparse_typed_deser_incomplete,
        },
        Subject {
            name: "safe-json-repair-parse",
            run: jobs::parse_safe_json_repair,
        },
        Subject {
            name: "tryparse-parse",
            run: jobs::parse_tryparse,
        },
        Subject {
            name: "json_partial-parse",
            run: jobs::parse_json_partial,
        },
        Subject {
            name: "vexy-json-parse",
            run: jobs::parse_vexy_json,
        },
        Subject {
            name: "serde_json_lenient-parse",
            run: jobs::parse_serde_json_lenient,
        },
        Subject {
            name: "partial-json-fixer-parse",
            run: jobs::parse_partial_json_fixer,
        },
        Subject {
            name: "repair_json-parse",
            run: jobs::parse_repair_json,
        },
        Subject {
            name: "deser-incomplete-parse",
            run: jobs::parse_deser_incomplete,
        },
        Subject {
            name: "partial-json-fixer-reparse",
            run: jobs::reparse_partial_json_fixer,
        },
        Subject {
            name: "deser-incomplete-reparse",
            run: jobs::reparse_deser_incomplete,
        },
        Subject {
            name: "json_partial-reparse",
            run: jobs::reparse_json_partial,
        },
        Subject {
            name: "repair_json-reparse",
            run: jobs::reparse_repair_json,
        },
        Subject {
            name: "bufjson-stream",
            run: jobs::stream_bufjson,
        },
        Subject {
            name: "json-skimmer-stream",
            run: jobs::stream_json_skimmer,
        },
        Subject {
            name: "serde_json_path-value-prefix",
            run: jobs::serde_path_value_prefix,
        },
        Subject {
            name: "jsonpath-rust-value-prefix",
            run: jobs::jsonpath_rust_value_prefix,
        },
        Subject {
            name: "serde_json_path-value-equals",
            run: jobs::serde_path_value_equals,
        },
        Subject {
            name: "jsonpath-rust-value-equals",
            run: jobs::jsonpath_rust_value_equals,
        },
        Subject {
            name: "serde_json_path-occurrences",
            run: jobs::serde_path_occurrences,
        },
        Subject {
            name: "sonic-rs-key-prefix",
            run: jobs::key_prefix_sonic,
        },
        #[cfg(pjr_native)]
        Subject {
            name: "yyjson-key-prefix",
            run: native_job::<0, 1>,
        },
        #[cfg(pjr_native)]
        Subject {
            name: "simdjson-key-prefix",
            run: native_job::<1, 1>,
        },
        Subject {
            name: "sonic-rs-key-wide",
            run: jobs::key_wide_sonic,
        },
        #[cfg(pjr_native)]
        Subject {
            name: "yyjson-key-wide",
            run: native_job::<0, 2>,
        },
        #[cfg(pjr_native)]
        Subject {
            name: "simdjson-key-wide",
            run: native_job::<1, 2>,
        },
        Subject {
            name: "sonic-rs-shape",
            run: jobs::shape_sonic,
        },
        #[cfg(pjr_native)]
        Subject {
            name: "yyjson-shape",
            run: native_job::<0, 3>,
        },
        #[cfg(pjr_native)]
        Subject {
            name: "simdjson-shape",
            run: native_job::<1, 3>,
        },
        Subject {
            name: "sonic-rs-shape-records",
            run: jobs::shape_records_sonic,
        },
        Subject {
            name: "sonic-rs-record-shape",
            run: jobs::record_shape_sonic,
        },
        Subject {
            name: "serde_json-record-shape",
            run: jobs::record_shape_serde,
        },
        Subject {
            name: "simd-json-record-shape",
            run: jobs::record_shape_simd,
        },
        Subject {
            name: "jiter-record-shape",
            run: jobs::record_shape_jiter,
        },
        Subject {
            name: "struson-record-shape",
            run: jobs::record_shape_struson,
        },
        Subject {
            name: "jsonrepair-rs-reparse",
            run: jobs::reparse_jsonrepair,
        },
        Subject {
            name: "llm_json-reparse",
            run: jobs::reparse_llm_json,
        },
        Subject {
            name: "jsonrepair-rs-parse",
            run: jobs::dirty_parse_jsonrepair,
        },
        Subject {
            name: "jsonrepair-rs-malformed",
            run: jobs::malformed_jsonrepair,
        },
        Subject {
            name: "sonic-rs-malformed",
            run: jobs::malformed_sonic,
        },
        #[cfg(feature = "feat-arbitrary-precision")]
        Subject {
            name: "serde_json-exact-ap",
            run: jobs::exact_serde_ap,
        },
        #[cfg(feature = "feat-arbitrary-precision")]
        Subject {
            name: "sonic-rs-exact-ap",
            run: jobs::exact_sonic_ap,
        },
        Subject {
            name: "sonic-rs-exact",
            run: jobs::exact_sonic,
        },
        Subject {
            name: "sonic-rs-utf16",
            run: jobs::utf16_sonic,
        },
        Subject {
            name: "serde_json-nested",
            run: jobs::nested_serde,
        },
        Subject {
            name: "serde_json-reader",
            run: jobs::reader_serde,
        },
        Subject {
            name: "serde_json-select-records",
            run: jobs::select_records_serde,
        },
        Subject {
            name: "serde_json-merge",
            run: jobs::merge_serde,
        },
        Subject {
            name: "serde_json-write",
            run: jobs::write_back_serde,
        },
        Subject {
            name: "sonic-rs-write",
            run: jobs::write_back_sonic,
        },
        Subject {
            name: "serde_json-many",
            run: jobs::many_records_serde,
        },
        Subject {
            name: "sonic-rs-many",
            run: jobs::many_records_sonic,
        },
        Subject {
            name: "simd-json-many",
            run: jobs::many_records_simd,
        },
        #[cfg(pjr_native)]
        Subject {
            name: "simdjson-many",
            run: simdjson_many,
        },
        #[cfg(pjr_native)]
        Subject {
            name: "yyjson-many",
            run: yyjson_many,
        },
        Subject {
            name: "simd-json-typed",
            run: jobs::typed_fill_simd,
        },
        Subject {
            name: "jsonrepair-rs",
            run: jobs::repair_jsonrepair,
        },
        Subject {
            name: "llm_json-repair",
            run: jobs::repair_llm_json,
        },
        Subject {
            name: "llm_json-loads",
            run: jobs::dirty_parse_llm_json,
        },
        Subject {
            name: "rsonpath-path-each",
            run: jobs::rsonpath_path_each,
        },
        Subject {
            name: "serde_json_path-path-each",
            run: jobs::serde_path_path_each,
        },
        Subject {
            name: "jsonpath-rust-path-each",
            run: jobs::jsonpath_rust_path_each,
        },
        Subject {
            name: "rsonpath-path-index",
            run: jobs::rsonpath_path_index,
        },
        Subject {
            name: "serde_json_path-path-index",
            run: jobs::serde_path_path_index,
        },
        Subject {
            name: "jsonpath-rust-path-index",
            run: jobs::jsonpath_rust_path_index,
        },
        Subject {
            name: "rsonpath-search-frequent",
            run: jobs::rsonpath_search_frequent,
        },
        Subject {
            name: "serde_json_path-search-frequent",
            run: jobs::serde_path_search_frequent,
        },
        Subject {
            name: "jsonpath-rust-search-frequent",
            run: jobs::jsonpath_rust_search_frequent,
        },
        Subject {
            name: "rsonpath-search-rare",
            run: jobs::rsonpath_search_rare,
        },
        Subject {
            name: "serde_json_path-search-rare",
            run: jobs::serde_path_search_rare,
        },
        Subject {
            name: "jsonpath-rust-search-rare",
            run: jobs::jsonpath_rust_search_rare,
        },
        Subject {
            name: "ours-write",
            run: jobs::write_back,
        },
        Subject {
            name: "sonic-rs-search-frequent",
            run: jobs::search_frequent_sonic,
        },
        #[cfg(pjr_native)]
        Subject {
            name: "yyjson-search-frequent",
            run: native_job::<0, 4>,
        },
        #[cfg(pjr_native)]
        Subject {
            name: "simdjson-search-frequent",
            run: native_job::<1, 4>,
        },
        Subject {
            name: "sonic-rs-search-rare",
            run: jobs::search_rare_sonic,
        },
        #[cfg(pjr_native)]
        Subject {
            name: "yyjson-search-rare",
            run: native_job::<0, 5>,
        },
        #[cfg(pjr_native)]
        Subject {
            name: "simdjson-search-rare",
            run: native_job::<1, 5>,
        },
        Subject {
            name: "sonic-rs-path-each",
            run: jobs::path_each_sonic,
        },
        #[cfg(pjr_native)]
        Subject {
            name: "yyjson-path-each",
            run: native_job::<0, 6>,
        },
        #[cfg(pjr_native)]
        Subject {
            name: "simdjson-path-each",
            run: native_job::<1, 6>,
        },
        Subject {
            name: "sonic-rs-path-index",
            run: jobs::path_index_sonic,
        },
        #[cfg(pjr_native)]
        Subject {
            name: "yyjson-path-index",
            run: native_job::<0, 7>,
        },
        #[cfg(pjr_native)]
        Subject {
            name: "simdjson-path-index",
            run: native_job::<1, 7>,
        },
        Subject {
            name: "sonic-rs-value-prefix",
            run: jobs::value_prefix_sonic,
        },
        #[cfg(pjr_native)]
        Subject {
            name: "yyjson-value-prefix",
            run: native_job::<0, 8>,
        },
        #[cfg(pjr_native)]
        Subject {
            name: "simdjson-value-prefix",
            run: native_job::<1, 8>,
        },
        Subject {
            name: "sonic-rs-value-equals",
            run: jobs::value_equals_sonic,
        },
        #[cfg(pjr_native)]
        Subject {
            name: "yyjson-value-equals",
            run: native_job::<0, 9>,
        },
        #[cfg(pjr_native)]
        Subject {
            name: "simdjson-value-equals",
            run: native_job::<1, 9>,
        },
        Subject {
            name: "sonic-rs-occurrences",
            run: jobs::occurrences_sonic,
        },
        #[cfg(pjr_native)]
        Subject {
            name: "yyjson-occurrences",
            run: native_job::<0, 10>,
        },
        #[cfg(pjr_native)]
        Subject {
            name: "simdjson-occurrences",
            run: native_job::<1, 10>,
        },
        Subject {
            name: "serde_json-search-frequent",
            run: jobs::search_frequent_serde,
        },
        Subject {
            name: "serde_json-search-rare",
            run: jobs::search_rare_serde,
        },
        Subject {
            name: "serde_json-path-each",
            run: jobs::path_each_serde,
        },
        Subject {
            name: "serde_json-path-index",
            run: jobs::path_index_serde,
        },
        Subject {
            name: "serde_json-value-prefix",
            run: jobs::value_prefix_serde,
        },
        Subject {
            name: "serde_json-value-equals",
            run: jobs::value_equals_serde,
        },
        Subject {
            name: "serde_json-occurrences",
            run: jobs::occurrences_serde,
        },
        Subject {
            name: "simd-json-search-frequent",
            run: jobs::search_frequent_simd,
        },
        Subject {
            name: "simd-json-search-rare",
            run: jobs::search_rare_simd,
        },
        Subject {
            name: "simd-json-path-each",
            run: jobs::path_each_simd,
        },
        Subject {
            name: "simd-json-path-index",
            run: jobs::path_index_simd,
        },
        Subject {
            name: "simd-json-value-prefix",
            run: jobs::value_prefix_simd,
        },
        Subject {
            name: "simd-json-value-equals",
            run: jobs::value_equals_simd,
        },
        Subject {
            name: "simd-json-occurrences",
            run: jobs::occurrences_simd,
        },
        Subject {
            name: "jiter-search-frequent",
            run: jobs::search_frequent_jiter,
        },
        Subject {
            name: "jiter-search-rare",
            run: jobs::search_rare_jiter,
        },
        Subject {
            name: "jiter-path-each",
            run: jobs::path_each_jiter,
        },
        Subject {
            name: "jiter-path-index",
            run: jobs::path_index_jiter,
        },
        Subject {
            name: "jiter-value-prefix",
            run: jobs::value_prefix_jiter,
        },
        Subject {
            name: "jiter-value-equals",
            run: jobs::value_equals_jiter,
        },
        Subject {
            name: "jiter-occurrences",
            run: jobs::occurrences_jiter,
        },
        Subject {
            name: "struson-search-frequent",
            run: jobs::search_frequent_struson,
        },
        Subject {
            name: "struson-search-rare",
            run: jobs::search_rare_struson,
        },
        Subject {
            name: "struson-path-each",
            run: jobs::path_each_struson,
        },
        Subject {
            name: "struson-path-index",
            run: jobs::path_index_struson,
        },
        Subject {
            name: "struson-value-prefix",
            run: jobs::value_prefix_struson,
        },
        Subject {
            name: "struson-value-equals",
            run: jobs::value_equals_struson,
        },
        Subject {
            name: "struson-occurrences",
            run: jobs::occurrences_struson,
        },
        Subject {
            name: "sonic-rs-select-records",
            run: jobs::select_records_sonic,
        },
        Subject {
            name: "sonic-rs-nested",
            run: jobs::nested_sonic,
        },
        Subject {
            name: "sonic-rs-reader",
            run: jobs::reader_sonic,
        },
        Subject {
            name: "sonic-rs-merge",
            run: jobs::merge_sonic,
        },
        Subject {
            name: "serde_json-utf16",
            run: jobs::utf16_serde,
        },
        Subject {
            name: "serde_json-select-records-lines",
            run: jobs::select_records_serde_walk,
        },
        Subject {
            name: "serde_json-nested-walk",
            run: jobs::nested_serde_walk,
        },
        Subject {
            name: "simd-json-select-records",
            run: jobs::select_records_simd,
        },
        Subject {
            name: "simd-json-nested",
            run: jobs::nested_simd,
        },
        Subject {
            name: "simd-json-utf16",
            run: jobs::utf16_simd,
        },
        Subject {
            name: "simd-json-reader",
            run: jobs::reader_simd,
        },
        Subject {
            name: "simd-json-typed-tree",
            run: jobs::typed_tree_simd,
        },
        Subject {
            name: "simd-json-typed-reply",
            run: jobs::typed_reply_simd,
        },
        Subject {
            name: "simd-json-merge",
            run: jobs::merge_simd,
        },
        Subject {
            name: "jiter-select-records",
            run: jobs::select_records_jiter,
        },
        Subject {
            name: "jiter-nested",
            run: jobs::nested_jiter,
        },
        Subject {
            name: "jiter-utf16",
            run: jobs::utf16_jiter,
        },
        Subject {
            name: "jiter-reader",
            run: jobs::reader_jiter,
        },
        Subject {
            name: "jiter-many",
            run: jobs::many_records_jiter,
        },
        Subject {
            name: "struson-select-records",
            run: jobs::select_records_struson,
        },
        Subject {
            name: "struson-nested",
            run: jobs::nested_struson,
        },
        Subject {
            name: "struson-utf16",
            run: jobs::utf16_struson,
        },
        Subject {
            name: "struson-reader",
            run: jobs::reader_struson,
        },
        Subject {
            name: "struson-many",
            run: jobs::many_records_struson,
        },
        Subject {
            name: "struson-typed",
            run: jobs::typed_fill_struson,
        },
        Subject {
            name: "struson-typed-tree",
            run: jobs::typed_tree_struson,
        },
        Subject {
            name: "struson-typed-reply",
            run: jobs::typed_reply_struson,
        },
        Subject {
            name: "struson-exact",
            run: jobs::exact_struson,
        },
        Subject {
            name: "struson-merge",
            run: jobs::merge_struson,
        },
        Subject {
            name: "struson-write",
            run: jobs::write_back_struson,
        },
        Subject {
            name: "struson-write-only",
            run: jobs::write_only_struson,
        },
        Subject {
            name: "ours-write-pretty-only",
            run: jobs::write_pretty_only,
        },
        Subject {
            name: "sonic-rs-write-pretty-only",
            run: jobs::write_pretty_only_sonic,
        },
        Subject {
            name: "serde_json-write-pretty-only",
            run: jobs::write_pretty_only_serde,
        },
        Subject {
            name: "simd-json-write-pretty-only",
            run: jobs::write_pretty_only_simd,
        },
        Subject {
            name: "struson-write-pretty-only",
            run: jobs::write_pretty_only_struson,
        },
        #[cfg(pjr_native)]
        Subject {
            name: "yyjson-write-pretty-only",
            run: yyjson_write_pretty_only,
        },
        Subject {
            name: "sonic-rs-utf16-walk",
            run: jobs::utf16_sonic_walk,
        },
        Subject {
            name: "serde_json-key-prefix",
            run: jobs::key_prefix_serde,
        },
        Subject {
            name: "serde_json-key-wide",
            run: jobs::key_wide_serde,
        },
        Subject {
            name: "serde_json-shape",
            run: jobs::shape_serde,
        },
        Subject {
            name: "serde_json-shape-records",
            run: jobs::shape_records_serde,
        },
        Subject {
            name: "simd-json-key-prefix",
            run: jobs::key_prefix_simd,
        },
        Subject {
            name: "simd-json-key-wide",
            run: jobs::key_wide_simd,
        },
        Subject {
            name: "simd-json-shape",
            run: jobs::shape_simd,
        },
        Subject {
            name: "simd-json-shape-records",
            run: jobs::shape_records_simd,
        },
        Subject {
            name: "jiter-key-prefix",
            run: jobs::key_prefix_jiter,
        },
        Subject {
            name: "jiter-key-wide",
            run: jobs::key_wide_jiter,
        },
        Subject {
            name: "jiter-shape",
            run: jobs::shape_jiter,
        },
        Subject {
            name: "jiter-shape-records",
            run: jobs::shape_records_jiter,
        },
        Subject {
            name: "struson-key-prefix",
            run: jobs::key_prefix_struson,
        },
        Subject {
            name: "struson-key-wide",
            run: jobs::key_wide_struson,
        },
        Subject {
            name: "struson-shape",
            run: jobs::shape_struson,
        },
        Subject {
            name: "struson-shape-records",
            run: jobs::shape_records_struson,
        },
        Subject {
            name: "ours-edit-read",
            run: jobs::editing::get,
        },
        Subject {
            name: "sonic-rs-edit-read",
            run: jobs::editing::get_sonic,
        },
        Subject {
            name: "serde_json-edit-read",
            run: jobs::editing::get_serde,
        },
        Subject {
            name: "simd-json-edit-read",
            run: jobs::editing::get_simd,
        },
        Subject {
            name: "ours-edit-push",
            run: jobs::editing::push,
        },
        Subject {
            name: "sonic-rs-edit-push",
            run: jobs::editing::push_sonic,
        },
        Subject {
            name: "serde_json-edit-push",
            run: jobs::editing::push_serde,
        },
        Subject {
            name: "simd-json-edit-push",
            run: jobs::editing::push_simd,
        },
        Subject {
            name: "ours-edit-clone",
            run: jobs::editing::clone,
        },
        Subject {
            name: "sonic-rs-edit-clone",
            run: jobs::editing::clone_sonic,
        },
        Subject {
            name: "serde_json-edit-clone",
            run: jobs::editing::clone_serde,
        },
        Subject {
            name: "simd-json-edit-clone",
            run: jobs::editing::clone_simd,
        },
        Subject {
            name: "ours-edit-change",
            run: jobs::editing::change,
        },
        Subject {
            name: "sonic-rs-edit-change",
            run: jobs::editing::change_sonic,
        },
        Subject {
            name: "serde_json-edit-change",
            run: jobs::editing::change_serde,
        },
        Subject {
            name: "simd-json-edit-change",
            run: jobs::editing::change_simd,
        },
        Subject {
            name: "ours-edit-build",
            run: jobs::editing::build,
        },
        Subject {
            name: "sonic-rs-edit-build",
            run: jobs::editing::build_sonic,
        },
        Subject {
            name: "serde_json-edit-build",
            run: jobs::editing::build_serde,
        },
        Subject {
            name: "simd-json-edit-build",
            run: jobs::editing::build_simd,
        },
        Subject {
            name: "ours-edit-look-up",
            run: jobs::editing::look_up,
        },
        Subject {
            name: "sonic-rs-edit-look-up",
            run: jobs::editing::look_up_sonic,
        },
        Subject {
            name: "serde_json-edit-look-up",
            run: jobs::editing::look_up_serde,
        },
        Subject {
            name: "simd-json-edit-look-up",
            run: jobs::editing::look_up_simd,
        },
        Subject {
            name: "ours-edit-items",
            run: jobs::editing::items,
        },
        Subject {
            name: "sonic-rs-edit-items",
            run: jobs::editing::items_sonic,
        },
        Subject {
            name: "serde_json-edit-items",
            run: jobs::editing::items_serde,
        },
        Subject {
            name: "simd-json-edit-items",
            run: jobs::editing::items_simd,
        },
        Subject {
            name: "ours-edit-members",
            run: jobs::editing::members,
        },
        Subject {
            name: "sonic-rs-edit-members",
            run: jobs::editing::members_sonic,
        },
        Subject {
            name: "serde_json-edit-members",
            run: jobs::editing::members_serde,
        },
        Subject {
            name: "simd-json-edit-members",
            run: jobs::editing::members_simd,
        },
        Subject {
            name: "ours-write-sorted",
            run: jobs::editing::write_sorted,
        },
        Subject {
            name: "sonic-rs-write-sorted",
            run: jobs::editing::write_sorted_sonic,
        },
        Subject {
            name: "serde_json-write-sorted",
            run: jobs::editing::write_sorted_serde,
        },
        Subject {
            name: "simd-json-write-sorted",
            run: jobs::editing::write_sorted_simd,
        },
        Subject {
            name: "struson-write-sorted",
            run: jobs::editing::write_sorted_struson,
        },
        Subject {
            name: "ours-write-only",
            run: jobs::write_only,
        },
        Subject {
            name: "sonic-rs-write-only",
            run: jobs::write_only_sonic,
        },
        Subject {
            name: "serde_json-write-only",
            run: jobs::write_only_serde,
        },
        Subject {
            name: "simd-json-write-only",
            run: jobs::write_only_simd,
        },
        #[cfg(pjr_native)]
        Subject {
            name: "yyjson-write-only",
            run: yyjson_write_only,
        },
        #[cfg(pjr_native)]
        Subject {
            name: "simdjson-write-only",
            run: simdjson_write_only,
        },
        Subject {
            name: "simd-json-write",
            run: jobs::write_back_simd,
        },
    ];
    // The embedded jq engines are named `<engine>-<job>` and built from one program table
    // (`jobs::jq_subject`), so a job or an engine added there reaches every row at once.
    let Some((run, adapter)) = SUBJECTS
        .iter()
        .chain(WALKED)
        .chain(&stream)
        .chain(SKIPS)
        .chain(STRUCTS)
        .chain(MIXED)
        .chain(&jobs)
        .find(|s| s.name == subject)
        .map(|s| (Box::new(s.run) as jobs::Run, s.adapter))
        .or_else(|| jobs::jq_subject(subject).map(|run| (run, "jobs::jq_subject")))
    else {
        eprintln!("unknown subject {subject}");
        std::process::exit(2);
    };
    let Some((_, doc)) = case_bytes(case).map(|doc| ((), doc)) else {
        eprintln!("unknown case {case}; cases are the default run's `case` values");
        std::process::exit(2);
    };
    // One call's allocations, counted exactly before the loop: a sampler cannot attribute an
    // allocation per stream feed to its caller (inlined bodies, folded allocator symbols), a count can.
    let before = ALLOCATIONS.load(std::sync::atomic::Ordering::Relaxed);
    // A subject that cannot handle the input returns 0; `insn.ts` must not cite it as a reference.
    let answer = black_box(run(black_box(doc.as_slice())));
    let ok = answer != 0;
    let allocs = ALLOCATIONS.load(std::sync::atomic::Ordering::Relaxed) - before;
    // This profile can outlive our parser build. Only input-relative evidence travels with it.
    // Reading the final buffer cannot establish delivery at each feed.
    let reference = match subject {
        "ours" | "ours-reported" | "ours-repair" | "ours-span" | "jsonrepair-rs"
        | "llm_json-loads" | "llm_json-repair" => true,
        _ => subject.ends_with("-parse"),
    }
    .then(|| jobs::recovery::reference(case, &doc))
    .flatten();
    let verdict = jobs::rival_verdict(subject, &doc, reference.as_ref());
    let judged = verdict.as_ref().map(|verdict| {
        format!(
            r#","leaves":{},"exact":{}"#,
            serde_json::json!(verdict.leaves),
            serde_json::json!(verdict.exact)
        )
    });
    let mut judged = judged.unwrap_or_default();
    if subject == "ours-mixed" {
        let parts: Vec<_> = MIXED.iter().map(|part| part.name).collect();
        judged.push_str(&format!(r#","parts":{}"#, serde_json::json!(parts)));
    }
    if jobs::answers::views::supports(subject) {
        match jobs::answers::views::matches(subject, case, &doc) {
            Some(true) => judged.push_str(r#","sourceMatch":"prefixes""#),
            Some(false) => judged.push_str(r#","sourceMatch":false"#),
            None => {}
        }
    } else if let Some(tree) = reference
        && let Some(matches) = verdict
            .and_then(|v| v.exact)
            .or_else(|| jobs::recovery::matches(subject, case, &doc, &tree))
    {
        judged.push_str(&format!(r#","sourceMatch":{matches}"#));
    } else if let Some((left, wanted)) = jobs::editing::answer(subject, &doc) {
        let tree = |text: &str| serde_json::from_str::<serde_json::Value>(text).ok();
        let matches = tree(&left).is_some_and(|left| Some(left) == tree(&wanted));
        judged.push_str(&format!(r#","sourceMatch":{matches}"#));
    }
    if let Some(complete) = jobs::skip_evidence(subject, &doc, answer) {
        judged.push_str(&format!(r#","wholeSkip":{complete}"#));
    }
    if std::env::var_os("PJR_LEAST").is_some() {
        let least = rusage::least(|| {
            black_box(run(black_box(doc.as_slice())));
        });
        if let Some((insn, cycles)) = least {
            println!(
                r#"{{"subject":"{full}","adapter":"{adapter}","case":"{case}","bytes":{},"ok":{ok},"answer":{answer}{judged},"calls":1,"insn":{insn:.1},"cycles":{cycles:.1},"allocs":{allocs}}}"#,
                jobs::bytes_read(doc.len()),
            );
            return;
        }
    }
    let start = retired();
    let deadline = Instant::now() + profile_span();
    let mut calls = 0u64;
    while profile_more(calls, deadline) {
        black_box(run(black_box(doc.as_slice())));
        calls += 1;
    }
    // The count is printed because a sampler run needs a sanity figure, and the note travels with it
    // because a lone count reads as a speed result: back-to-back runs of one subject have differed by
    // about half on a loaded host, so it can rank nothing (rust/bench/AGENTS.md).
    println!(
        r#"{{"subject":"{full}","adapter":"{adapter}","case":"{case}","bytes":{},"ok":{ok},"answer":{answer}{judged},"calls":{calls}{},"allocs":{allocs},"note":"one loaded-host loop for a profiler; not a comparison: use the default run"}}"#,
        jobs::bytes_read(doc.len()),
        loop_fields(start),
    );
}

#[path = "../lean/src/rusage.rs"]
mod rusage;
use rusage::rusage;

/// Loop-only counts: instructions and cycles from `proc_pid_rusage`, and, when `pjr-kpc enable`
/// switched Apple's counters on, this thread's [cycles, branches, mispredicts] (`kpc.rs`; those
/// cycles only prove the counters run).
#[derive(Clone, Copy)]
struct Counts {
    insn: u64,
    cycles: u64,
    branch: Option<[u64; 3]>,
}

#[cfg(target_os = "macos")]
fn branch_counts() -> Option<[u64; 3]> {
    static READER: std::sync::OnceLock<Option<kpc::Reader>> = std::sync::OnceLock::new();
    let counts = READER.get_or_init(kpc::Reader::new).as_ref()?.read()?;
    Some([
        counts[kpc::CYCLES],
        counts[kpc::BRANCHES],
        counts[kpc::MISPREDICTS],
    ])
}

#[cfg(not(target_os = "macos"))]
fn branch_counts() -> Option<[u64; 3]> {
    None
}

fn retired() -> Counts {
    let branch = branch_counts();
    let (insn, cycles) = rusage();
    Counts {
        insn,
        cycles,
        branch,
    }
}

/// The profile line's loop-only counts since `start`, empty where the counters are unavailable.
fn loop_fields(start: Counts) -> String {
    let end = retired();
    if end.insn == 0 {
        return String::new();
    }
    let mut fields = format!(
        r#","loopInsn":{},"loopCycles":{}"#,
        end.insn - start.insn,
        end.cycles - start.cycles
    );
    // Only when the counters moved: counters never switched on read zeros, and a zero printed as
    // "no mispredicts" would be a wrong value, not a missing one.
    if let (Some(a), Some(b)) = (start.branch, end.branch)
        && b[0] > a[0]
    {
        fields.push_str(&format!(
            r#","loopBranches":{},"loopMispredicts":{}"#,
            b[1] - a[1],
            b[2] - a[2]
        ));
    }
    fields
}

fn main() {
    if std::env::args().nth(1).as_deref() == Some("throughput") {
        return throughput::run();
    }
    let mode = std::env::args().nth(1).unwrap_or_default();
    if mode == "answers" {
        jobs::answers::emit(std::env::args().skip(2));
        return;
    }
    if mode == "recovery" {
        // One call per distinct input, independent of how many rivals and repeats use it.
        // An unreadable case is a broken measurement. An unavailable answer is evidence.
        for name in std::env::args().skip(2) {
            let Some(doc) = case_bytes(&name) else {
                eprintln!("recovery: unknown case {name}");
                std::process::exit(2);
            };
            println!("{}", serde_json::json!([name, jobs::ours_leaves(&doc)]));
        }
        return;
    }
    if let Some(case) = mode.strip_prefix("threads:") {
        let Some(text) = case_bytes(case) else {
            eprintln!("threads: unknown case {case}");
            std::process::exit(2);
        };
        return threads::run(&text);
    }
    let dumps_ladder = mode
        .strip_prefix("dump:")
        .is_some_and(|directory| !directory.is_empty());
    // `profile:<subject>:<case>` repeats ONE subject on ONE case for a few seconds, so a sampling
    // profiler attached to the process sees only that work. A sample of the default run mixes every
    // rival into one profile and cannot attribute our own time.
    if let Some((subject, case)) = mode
        .strip_prefix("profile:")
        .and_then(|rest| rest.split_once(':'))
    {
        profile(subject, case);
        return;
    }
    // `routes:<file>`: the first record where the stream reader (`parse_stream(read_chunks)`)
    // and the whole-input reader (`parse_many` over the bytes) disagree, with both values, so a
    // route counting other records (`read.ts` fails on it, HLD P3) shows WHERE it goes wrong.
    if let Some(file) = mode.strip_prefix("routes:") {
        let bytes = std::fs::read(file).expect("readable file");
        let whole: Vec<String> = OPTIONS
            .parse_many(bytes.as_slice())
            .map(|item| match item {
                Ok(done) => format!("{:?}", done.value.root()),
                Err(failed) => format!("FAILED {failed:?}"),
            })
            .collect();
        let file = std::fs::File::open(file).expect("readable file");
        let streamed: Vec<String> = OPTIONS
            .parse_stream(partial_json_repair::read_chunks(file))
            .map(|item| match item {
                Ok(done) => format!("{:?}", done.value.root()),
                Err(failed) => format!("FAILED {failed:?}"),
            })
            .collect();
        println!(
            "whole {} items, streamed {} items",
            whole.len(),
            streamed.len()
        );
        let short = |text: &str| text.chars().take(400).collect::<String>();
        if let Some(i) = (0..whole.len().min(streamed.len())).find(|&i| whole[i] != streamed[i]) {
            let (w, s) = (whole[i].as_bytes(), streamed[i].as_bytes());
            let at = w
                .iter()
                .zip(s)
                .position(|(a, b)| a != b)
                .unwrap_or(w.len().min(s.len()));
            let near = |t: &str| {
                String::from_utf8_lossy(
                    &t.as_bytes()[at.saturating_sub(120)..(at + 200).min(t.len())],
                )
                .into_owned()
            };
            println!(
                "first difference at item {i}, char {at} of {}/{}\n whole:    {}\n streamed: {}",
                w.len(),
                s.len(),
                near(&whole[i]),
                near(&streamed[i])
            );
            let _ = short;
            if let Some(next) = whole.get(i + 1) {
                println!(" whole[{}]: {}", i + 1, short(next));
            }
        }
        return;
    }
    // `read:<route>:<file>`: one caller job end to end, reading a JSONL store from disk
    // and counting its records, so the whole process IS the measurement (open, read, map, page
    // faults, UTF-8 checks, parse). Routes differ only in how the bytes arrive; the parse is the same
    // `parse_many` (or the stream reader for `stream`, which is the route that needs no whole copy).
    if let Some((route, file)) = mode
        .strip_prefix("read:")
        .and_then(|rest| rest.split_once(':'))
    {
        let path = std::path::Path::new(file);
        // Each record kept from the optimiser (`black_box`): a bare `.count()` lets it skip the work
        // a caller reading the records pays.
        // Records and failure items; the first failure is printed, since a route counting other
        // records than the rest is a defect to diagnose (HLD P3).
        fn tally<T, E: std::fmt::Debug>(n: &mut (usize, usize), item: &Result<T, E>) {
            match item {
                Ok(_) => n.0 += 1,
                Err(error) => {
                    if n.1 == 0 {
                        eprintln!("first failure: {error:?}");
                    }
                    n.1 += 1;
                }
            }
        }
        let records = |bytes: &[u8]| {
            let mut n = (0usize, 0usize);
            for item in OPTIONS.parse_many(bytes) {
                tally(&mut n, &item);
                let _ = std::hint::black_box(item);
            }
            n
        };
        let count = match route {
            // A copy plus UTF-8 validation: what `fs::read_to_string` callers pay.
            "string" => std::fs::read_to_string(path).map(|text| records(text.as_bytes())),
            // A copy, no validation: the parser takes bytes.
            "bytes" => std::fs::read(path).map(|bytes| records(&bytes)),
            // No copy: pages fault in as the parser reaches them.
            "mmap" => std::fs::File::open(path).and_then(|f| {
                // SAFETY: read-only map of a file nothing in this process writes; another process
                // truncating it mid-run would fault, which a measurement run accepts.
                let map = unsafe { memmap2::Mmap::map(&f) }?;
                Ok(records(&map))
            }),
            // Bounded memory: chunks through the stream reader, never the whole file at once.
            "stream" => std::fs::File::open(path).map(|f| {
                let mut n = (0usize, 0usize);
                // The file itself: `read_chunks` keeps its own block, so a BufReader would copy twice.
                for item in OPTIONS.parse_stream(partial_json_repair::read_chunks(f)) {
                    tally(&mut n, &item);
                    let _ = std::hint::black_box(item);
                }
                n
            }),
            _ => {
                eprintln!("unknown read route {route}: use string, bytes, mmap or stream");
                std::process::exit(2);
            }
        };
        match count {
            Ok((n, failed)) => {
                println!(r#"{{"route":"{route}","records":{n},"failures":{failed}}}"#)
            }
            Err(error) => {
                eprintln!("read:{route}: {error}");
                std::process::exit(1);
            }
        }
        return;
    }
    if let Some(case) = mode.strip_prefix("spans:") {
        for line in jobs::search_rare_differences(case_doc(case).expect("known case").as_bytes()) {
            println!("{line}");
        }
        return;
    }
    if !matches!(
        mode.as_str(),
        "" | "ab" | "baseline" | "healing" | "conformance" | "walked" | "write" | "get" | "stats"
    ) && !dumps_ladder
    {
        eprintln!("unknown benchmark mode: {mode}");
        std::process::exit(2);
    }
    if mode == "ab" {
        ab();
        return;
    }
    if mode == "baseline" {
        baseline();
        return;
    }
    if mode == "write" {
        write();
        return;
    }
    if mode == "get" {
        get();
        return;
    }
    if mode == "healing" {
        healing();
        return;
    }
    if mode == "conformance" {
        conformance();
        return;
    }
    // Writing the ladder out is what lets a parser in another language be measured on the SAME
    // bytes. A second generator in each language would compare the generators as much as the
    // parsers, and the difference would be invisible because both would produce plausible JSON.
    // The counts a floor multiplies (`floors.ts` step 0): every floor is unit costs times these, so
    // they are measured from the very bytes each row reads, never typed into a floor by hand. One
    // byte pass, approximate on damaged input (a stray quote shifts strings), which a floor estimate
    // tolerates; feeds follow the delivery `PJR_BENCH_CHUNK` sets, as each row's own run does.
    if mode == "stats" {
        // The cases named after the mode (`insn.ts` passes exactly its rows' cases, `real/<file>#k/n`
        // parts included), each built, counted and dropped in turn so the sweep holds one case at a
        // time; with no name, every case (a full sweep). Counting every case on every run cost each
        // run a pass over every large store and real file it never reads.
        let named: Vec<String> = std::env::args().skip(2).collect();
        let cases: Box<dyn Iterator<Item = (String, Vec<u8>)>> = if named.is_empty() {
            Box::new(
                all_cases_with_large()
                    .into_iter()
                    .map(|(name, doc)| (name, doc.into_bytes()))
                    .chain(jobs::byte_cases()),
            )
        } else {
            Box::new(named.into_iter().map(|name| {
                let Some(doc) = case_bytes(&name) else {
                    eprintln!("stats: unknown case {name}");
                    std::process::exit(2);
                };
                (name, doc)
            }))
        };
        for (name, doc) in cases {
            let s = case_stats(doc.as_slice());
            let mut feeds = 0;
            jobs::chunks(doc.as_slice(), |_| feeds += 1);
            // Repair sites, as our own report counts them: the damage a recovering job must fix.
            let reporting = partial_json_repair::AzaJsonParser {
                diagnostics: partial_json_repair::AzaJsonDiagnosticsMode::On,
                ..OPTIONS.clone()
            };
            // Repairs by kind too: a floor prices each kind's fix, so a total alone hides which work the case needs.
            let mut repairs = 0;
            let mut kinds = std::collections::BTreeMap::<&str, usize>::new();
            for item in reporting.parse_many(doc.as_slice()) {
                let diagnostics = match item {
                    Ok(success) => success.diagnostics,
                    Err(failure) => failure.diagnostics,
                };
                let Some(d) = diagnostics else { continue };
                repairs += d.counts.repairs;
                for (kind, count) in d.repairs_by_kind {
                    *kinds.entry(kind.as_str()).or_default() += count;
                }
            }
            let repair_kinds = kinds
                .iter()
                .map(|(kind, count)| format!(r#""{kind}":{count}"#))
                .collect::<Vec<_>>()
                .join(",");
            let index_end = if name.starts_with("ladder/") {
                jobs::indexed_name_end(doc.as_slice())
                    .map(|end| format!(r#","indexEnd":{end}"#))
                    .unwrap_or_default()
            } else {
                String::new()
            };
            println!(
                r#"{{"case":"{name}","bytes":{}{index_end},"strings":{},"keys":{},"scalars":{},"containers":{},"roots":{},"stringBytes":{},"escapes":{},"nonAscii":{},"objects":{},"arrays":{},"numbers":{},"literals":{},"maxRoot":{},"maxDepth":{},"feeds":{feeds},"repairs":{repairs},"repairKinds":{{{repair_kinds}}}}}"#,
                doc.len(),
                s.strings,
                s.keys,
                s.scalars,
                s.containers,
                s.roots,
                s.string_bytes,
                s.escapes,
                s.non_ascii,
                s.objects,
                s.containers - s.objects,
                s.numbers,
                s.scalars - s.numbers,
                s.max_root,
                s.max_depth,
            );
        }
        return;
    }
    if let Some(dir) = mode.strip_prefix("dump:") {
        // `dump:ladder/65536` reads like "dump one case" but writes EVERY case into a directory of
        // that name under the working directory, which is usually the repository. Only an absolute
        // directory is accepted, so the files land where the caller chose and get deleted there.
        if !std::path::Path::new(dir).is_absolute() {
            eprintln!(
                "dump:<dir> writes every case (ladder, wide, transcript, ...) into <dir>; it never \
                 selects one case. Pass an absolute scratch directory, e.g. \
                 `dump:$(mktemp -d -t pjr-dump)`, then read `<dir>/<case>.json` (slashes in case \
                 names become dashes: ladder/65536 -> ladder-65536.json) and delete <dir>."
            );
            std::process::exit(2);
        }
        std::fs::create_dir_all(dir).expect("dump directory");
        for (name, doc) in all_cases_with_large() {
            let path = format!("{dir}/{}.json", name.replace('/', "-"));
            std::fs::write(&path, &doc).expect("write case");
        }
        // Byte cases (invalid UTF-8) too: a crate test over the dump must reach every case a row reads.
        for (name, doc) in jobs::byte_cases() {
            let path = format!("{dir}/{}.json", name.replace('/', "-"));
            std::fs::write(&path, &doc).expect("write case");
        }
        println!("wrote every case to {dir}");
        return;
    }
    let subjects: &[Subject] = if mode == "walked" { WALKED } else { SUBJECTS };
    for (name, doc) in &ladder_cases() {
        let bytes = doc.as_bytes();
        for subject in subjects {
            // A subject that cannot parse the input at all must not be reported as fast.
            let ok = (subject.run)(bytes) != 0;
            let ns = measure(subject, bytes);
            println!(
                r#"{{"case":"{}","bytes":{},"subject":"{}","ns":{:.3},"ok":{}}}"#,
                name,
                bytes.len(),
                subject.name,
                ns,
                ok
            );
        }
    }
}

// ---------------------------------------------------------------------------------------------
// Controls. A parse benchmark that never reads the tree cannot tell a full materialisation from a
// lazy one, and a speed table cannot tell a faithful answer from a fast wrong one. Both below.
// ---------------------------------------------------------------------------------------------

/// Traversal workload only. Equal totals survive reordered records and changed values,
/// so throughput qualifies each reader separately against the expected document.
#[derive(Debug, Default, PartialEq)]
#[repr(C)]
struct Digest {
    nodes: u64,
    /// Total bytes of every string, key or value. Catches a truncated or skipped string.
    text: u64,
    /// Sum of every number. Catches a wrong numeric reading that leaves the shape intact.
    sum: f64,
}

impl Digest {
    fn node(&mut self) {
        self.nodes += 1;
    }
}

mod walk {
    use partial_json_repair::{AzaJson as Ours, AzaJsonText};
    use sonic_rs::{JsonContainerTrait as _, JsonValueTrait as _};

    use crate::Digest;

    pub fn ours(v: Ours<'_>, d: &mut Digest) {
        d.node();
        match v {
            Ours::Array(items) => items.iter().for_each(|i| ours(i, d)),
            Ours::Object(o) => {
                for (k, value) in o.members() {
                    string(k, d);
                    ours(value, d);
                }
            }
            Ours::String(s) => string(s, d),
            // Every rival rounds what no double holds, so ours does here too.
            Ours::Number(n) => d.sum += n.nearest(),
            Ours::Null | Ours::Undefined | Ours::Bool(_) => {}
        }
    }

    /// The same by the walk a caller need not write.
    pub fn each(v: Ours<'_>, d: &mut Digest) {
        v.walk().for_each(|met| {
            d.node();
            if let Some(key) = met.key {
                string(key, d);
            }
            match met.value {
                Ours::String(s) => string(s, d),
                Ours::Number(n) => d.sum += n.nearest(),
                _ => {}
            }
        });
    }

    fn string(s: AzaJsonText<'_>, d: &mut Digest) {
        d.text += match s {
            AzaJsonText::Text(t) => t.len() as u64,
            AzaJsonText::Wtf8(b) => b.len() as u64,
        };
    }

    pub fn serde(v: &serde_json::Value, d: &mut Digest) {
        d.node();
        match v {
            serde_json::Value::Array(a) => a.iter().for_each(|i| serde(i, d)),
            serde_json::Value::Object(o) => {
                for (k, value) in o {
                    d.text += k.len() as u64;
                    serde(value, d);
                }
            }
            serde_json::Value::String(s) => d.text += s.len() as u64,
            serde_json::Value::Number(n) => d.sum += n.as_f64().unwrap_or(0.0),
            serde_json::Value::Null | serde_json::Value::Bool(_) => {}
        }
    }

    pub fn jiter(v: &jiter::JsonValue<'_>, d: &mut Digest) {
        d.node();
        match v {
            jiter::JsonValue::Array(a) => a.iter().for_each(|i| jiter(i, d)),
            jiter::JsonValue::Object(o) => {
                for (key, value) in o.iter() {
                    d.text += key.len() as u64;
                    jiter(value, d);
                }
            }
            jiter::JsonValue::Str(s) => d.text += s.len() as u64,
            jiter::JsonValue::Int(n) => d.sum += *n as f64,
            jiter::JsonValue::BigInt(n) => d.sum += n.to_string().parse::<f64>().unwrap_or(0.0),
            jiter::JsonValue::Float(n) => d.sum += n,
            jiter::JsonValue::Null | jiter::JsonValue::Bool(_) => {}
        }
    }

    pub fn tinyjson(v: &tinyjson::JsonValue, d: &mut Digest) {
        d.node();
        match v {
            tinyjson::JsonValue::Array(a) => a.iter().for_each(|i| tinyjson(i, d)),
            tinyjson::JsonValue::Object(o) => {
                for (key, value) in o {
                    d.text += key.len() as u64;
                    tinyjson(value, d);
                }
            }
            tinyjson::JsonValue::String(s) => d.text += s.len() as u64,
            tinyjson::JsonValue::Number(n) => d.sum += n,
            tinyjson::JsonValue::Null | tinyjson::JsonValue::Boolean(_) => {}
        }
    }

    pub fn simd(v: &simd_json::BorrowedValue<'_>, d: &mut Digest) {
        use simd_json::prelude::*;
        d.node();
        if let Some(a) = v.as_array() {
            a.iter().for_each(|i| simd(i, d));
        } else if let Some(o) = v.as_object() {
            for (k, value) in o {
                d.text += k.len() as u64;
                simd(value, d);
            }
        } else if let Some(s) = v.as_str() {
            d.text += s.len() as u64;
        } else if let Some(n) = v.cast_f64() {
            d.sum += n;
        }
    }

    pub fn sonic(v: &sonic_rs::Value, d: &mut Digest) {
        d.node();
        if let Some(a) = v.as_array() {
            a.iter().for_each(|i| sonic(i, d));
        } else if let Some(o) = v.as_object() {
            for (k, value) in o {
                d.text += k.len() as u64;
                sonic(value, d);
            }
        } else if let Some(s) = v.as_str() {
            d.text += s.len() as u64;
        } else if let Some(n) = v.as_f64() {
            d.sum += n;
        }
    }
}

fn digest_ours(input: &[u8], parser: &AzaJsonParser) -> Option<Digest> {
    let value = parser.parse(input).ok()?.value;
    let mut d = Digest::default();
    walk::ours(value.root(), &mut d);
    Some(d)
}
fn digest_each(input: &[u8], parser: &AzaJsonParser) -> Option<Digest> {
    let value = parser.parse(input).ok()?.value;
    let mut d = Digest::default();
    walk::each(value.root(), &mut d);
    Some(d)
}
fn digest_serde(input: &[u8]) -> Option<Digest> {
    let value = serde_json::from_slice::<serde_json::Value>(input).ok()?;
    let mut d = Digest::default();
    walk::serde(&value, &mut d);
    Some(d)
}
fn digest_jiter(input: &[u8]) -> Option<Digest> {
    let value = jiter::JsonValue::parse(input, false).ok()?;
    let mut d = Digest::default();
    walk::jiter(&value, &mut d);
    Some(d)
}
fn digest_json5(input: &[u8]) -> Option<Digest> {
    let value = serde_json5::from_slice::<serde_json::Value>(input).ok()?;
    let mut d = Digest::default();
    walk::serde(&value, &mut d);
    Some(d)
}
fn digest_struson(input: &[u8]) -> Option<Digest> {
    use struson::reader::simple::{SimpleJsonReader, ValueReader as _};
    let value = SimpleJsonReader::new(input)
        .read_deserialize::<serde_json::Value>()
        .ok()?;
    let mut d = Digest::default();
    walk::serde(&value, &mut d);
    Some(d)
}
fn digest_tinyjson(input: &[u8]) -> Option<Digest> {
    let value = std::str::from_utf8(input)
        .ok()?
        .parse::<tinyjson::JsonValue>()
        .ok()?;
    let mut d = Digest::default();
    walk::tinyjson(&value, &mut d);
    Some(d)
}
fn digest_simd(input: &[u8]) -> Option<Digest> {
    let mut buf = input.to_vec();
    let value = simd_json::to_borrowed_value(&mut buf).ok()?;
    let mut d = Digest::default();
    walk::simd(&value, &mut d);
    Some(d)
}
fn digest_sonic(input: &[u8]) -> Option<Digest> {
    let value = sonic_rs::from_slice::<sonic_rs::Value>(input).ok()?;
    let mut d = Digest::default();
    walk::sonic(&value, &mut d);
    Some(d)
}

/// How many values a walk met, plus one, with all it added up kept in the call.
fn used(walk: Option<Digest>) -> usize {
    black_box(walk).map_or(0, |d| d.nodes as usize + 1)
}
fn ours_walked(input: &[u8]) -> usize {
    used(digest_ours(input, &OPTIONS))
}
fn ours_converted_walked(input: &[u8]) -> usize {
    used(digest_ours(input, &CONVERTING))
}
fn ours_each(input: &[u8]) -> usize {
    used(digest_each(input, &OPTIONS))
}
fn ours_converted_each(input: &[u8]) -> usize {
    used(digest_each(input, &CONVERTING))
}
#[cfg(pjr_native)]
fn yyjson_walked(input: &[u8]) -> usize {
    let mut d = Digest::default();
    // SAFETY: as `yyjson`; the digest has the layout of the one in the shim.
    let read = unsafe { pjr_yyjson_walked(input.as_ptr(), input.len(), &raw mut d) };
    used(read.then_some(d))
}
#[cfg(pjr_native)]
fn simdjson_walked(input: &[u8]) -> usize {
    let mut d = Digest::default();
    // SAFETY: as `yyjson_walked`.
    let read = unsafe { pjr_simdjson_walked(input.as_ptr(), input.len(), &raw mut d) };
    used(read.then_some(d))
}
#[cfg(pjr_native)]
fn simdjson_gather(input: &[u8]) -> usize {
    let mut d = Digest::default();
    // SAFETY: as `yyjson_walked`.
    let read = unsafe { pjr_simdjson_gather(input.as_ptr(), input.len(), &raw mut d) };
    used(read.then_some(d))
}
fn serde_walked(input: &[u8]) -> usize {
    used(digest_serde(input))
}
fn jiter_walked(input: &[u8]) -> usize {
    used(digest_jiter(input))
}
fn json5_walked(input: &[u8]) -> usize {
    used(digest_json5(input))
}
fn struson_walked(input: &[u8]) -> usize {
    used(digest_struson(input))
}
fn tinyjson_walked(input: &[u8]) -> usize {
    used(digest_tinyjson(input))
}
fn simd_walked(input: &[u8]) -> usize {
    used(digest_simd(input))
}
fn sonic_walked(input: &[u8]) -> usize {
    used(digest_sonic(input))
}

const WALKED: &[Subject] = &subjects![
    Subject {
        name: "ours",
        run: ours_walked,
    },
    Subject {
        name: "serde_json",
        run: serde_walked,
    },
    Subject {
        name: "jiter",
        run: jiter_walked,
    },
    Subject {
        name: "json5",
        run: json5_walked,
    },
    Subject {
        name: "struson",
        run: struson_walked,
    },
    Subject {
        name: "tinyjson",
        run: tinyjson_walked,
    },
    Subject {
        name: "simd-json",
        run: simd_walked,
    },
    Subject {
        name: "sonic-rs",
        run: sonic_walked,
    },
];

/// Inputs where this package's contract has an opinion that a conformant parser need not share.
///
/// Speed is the second gate, never the first: a parser that cannot represent the answer our corpus
/// records cannot serve any path here however fast it is. Each line prints what the rival actually
/// produced, so the comparison is against observed output rather than against its documentation.
fn conformance() {
    const CASES: &[(&str, &str)] = &[
        ("big-int", r#"{"n":12345678901234567890}"#),
        ("precise-frac", r#"{"n":0.1234567890123456789}"#),
        ("overflow", r#"{"n":1e400}"#),
        ("neg-zero", r#"{"n":-0}"#),
        ("dup-key", r#"{"a":1,"a":2}"#),
        ("int-like-order", r#"{"2":"b","1":"a","x":"c"}"#),
        ("lone-surrogate", r#"{"s":"\ud800"}"#),
        ("trailing-data", r#"{"a":1} trailing"#),
        ("truncated", r#"{"a":1,"b":"#),
        ("unclosed-string", r#"{"a":"hel"#),
        ("single-quotes", r#"{'a':1}"#),
        ("trailing-comma", r#"{"a":1,}"#),
    ];
    for (name, src) in CASES {
        let b = src.as_bytes();
        let ours = OPTIONS.parse(b).map_or_else(
            |e| format!("ERR {:?}", e.failure),
            |v| partial_json_repair::canonical_of(&v.value),
        );
        let serde = serde_json::from_slice::<serde_json::Value>(b)
            .map_or_else(|e| format!("ERR {e}"), |v| v.to_string());
        let mut buf = b.to_vec();
        let simd = simd_json::to_borrowed_value(&mut buf)
            .map_or_else(|e| format!("ERR {e}"), |v| v.to_string());
        let sonic = sonic_rs::from_slice::<sonic_rs::Value>(b)
            .map_or_else(|e| format!("ERR {e}"), |v| v.to_string());
        println!("--- {name}: {src}");
        println!("    ours       {ours}");
        println!("    serde_json {serde}");
        println!("    simd-json  {simd}");
        println!("    sonic-rs   {sonic}");
    }
}

/// What the two error-TOLERANT crates actually do with damaged input.
///
/// The speed table only ever compares conformant parsers, which all refuse damage outright. These
/// `jiter` is the live adoption candidate: it is the published Rust parser that claims to keep going
/// on truncated model output. Its documentation is not evidence about its recovery decisions, so
/// this prints what it produces for the shapes this package exists to survive.
///
/// `biome_json_parser` was the other candidate and is absent because it does not build: measured
/// 2026-09-06 on Rust 1.97.1, its newest published `biome_json_syntax` (0.5.7) implements the
/// `SyntaxKind` trait as it stood in `biome_rowan` 0.5.7, while `biome_parser` 0.5.8 calls the
/// `is_trivia` method 0.5.8 added, and no pinning of the three resolves. The crates are an internal
/// monorepo split published without an externally coherent version set.
fn healing() {
    const CASES: &[(&str, &str)] = &[
        ("truncated-object", r#"{"a":1,"b":"#),
        ("truncated-string", r#"{"a":"hel"#),
        ("truncated-array", r#"[1,2,{"x":"#),
        ("single-quotes", r#"{'a':1}"#),
        ("unquoted-key", r#"{a:1}"#),
        ("trailing-comma", r#"{"a":1,}"#),
        ("missing-comma", r#"{"a":1 "b":2}"#),
        ("comment", "{\"a\":1 // note\n}"),
        ("non-json-literal", r#"{"a":undefined}"#),
        ("hex-number", r#"{"a":0x1F}"#),
        ("fenced", "```json\n{\"a\":1}\n```"),
        (
            "prose-wrapped",
            r#"Here is the JSON: {"a":1} hope that helps"#,
        ),
        ("bare-member", r#"{"a":1, b}"#),
    ];
    for (name, src) in CASES {
        let ours = OPTIONS.parse(src.as_bytes()).map_or_else(
            |e| format!("ERR {:?}", e.failure),
            |v| partial_json_repair::canonical_of(&v.value),
        );
        let jiter = jiter::JsonValue::parse_with_config(
            src.as_bytes(),
            true,
            jiter::PartialMode::TrailingStrings,
        )
        .map_or_else(|e| format!("ERR {e}"), |v| format!("{v:?}"));
        println!("--- {name}: {src:?}");
        println!("    ours   {ours}");
        println!("    jiter  {jiter}");
    }
}

// ---------------------------------------------------------------------------------------------
// `write`: serialising the same typed data. Each case is decoded once into a `serde_json::Value`
// (a `Serialize` type every writer accepts), and every writer serialises that one value, so the
// timing covers writing only. A writer whose text does not read back to the value is reported as
// not ok rather than fast. `ours_reused` appends into one cleared buffer, the A9-write route.
// ---------------------------------------------------------------------------------------------

thread_local! {
    static WRITE_VALUE: std::cell::RefCell<serde_json::Value> =
        const { std::cell::RefCell::new(serde_json::Value::Null) };
    static WRITE_BUFFER: std::cell::RefCell<String> = const { std::cell::RefCell::new(String::new()) };
}

fn write_ours(_: &[u8]) -> usize {
    WRITE_VALUE
        .with(|value| partial_json_repair::to_string(&*value.borrow()).map_or(0, |t| t.len()))
}

fn write_ours_reused(_: &[u8]) -> usize {
    WRITE_VALUE.with(|value| {
        WRITE_BUFFER.with(|buffer| {
            let mut buffer = buffer.borrow_mut();
            buffer.clear();
            partial_json_repair::to_string_into(&*value.borrow(), &mut buffer)
                .map_or(0, |()| buffer.len())
        })
    })
}

fn write_serde(_: &[u8]) -> usize {
    WRITE_VALUE.with(|value| serde_json::to_string(&*value.borrow()).map_or(0, |t| t.len()))
}

fn write_sonic(_: &[u8]) -> usize {
    WRITE_VALUE.with(|value| sonic_rs::to_string(&*value.borrow()).map_or(0, |t| t.len()))
}

const WRITERS: &[Subject] = &subjects![
    Subject {
        name: "ours",
        run: write_ours,
    },
    Subject {
        name: "ours_reused",
        run: write_ours_reused,
    },
    Subject {
        name: "serde_json",
        run: write_serde,
    },
    Subject {
        name: "sonic-rs",
        run: write_sonic,
    },
];

fn write() {
    for (name, doc) in &ladder_cases() {
        let Ok(value) = serde_json::from_str::<serde_json::Value>(doc) else {
            continue;
        };
        let texts = [
            partial_json_repair::to_string(&value).ok(),
            serde_json::to_string(&value).ok(),
            sonic_rs::to_string(&value).ok(),
        ];
        WRITE_VALUE.with(|slot| *slot.borrow_mut() = value.clone());
        for subject in WRITERS {
            let text = match subject.name {
                "serde_json" => &texts[1],
                "sonic-rs" => &texts[2],
                _ => &texts[0],
            };
            // Read back with sonic-rs, which rounds floats as Rust's std does: serde_json's reader can
            // miss by an ulp without `float_roundtrip`, which would blame the writer for the reader.
            let ok = text
                .as_deref()
                .and_then(|text| sonic_rs::from_str::<sonic_rs::Value>(text).ok())
                .is_some_and(|back| Some(back) == sonic_rs::from_str::<sonic_rs::Value>(doc).ok());
            let ns = measure(subject, doc.as_bytes());
            println!(
                r#"{{"case":"{}","bytes":{},"subject":"{}","ns":{:.3},"ok":{}}}"#,
                name,
                doc.len(),
                subject.name,
                ns,
                ok
            );
        }
    }
}

// ---------------------------------------------------------------------------------------------
// `get`: reading one value at a path from raw input. Two shapes bound the cost: the answer at the
// end of a large array (everything before it must be skipped) and the first key of a long line
// (an early stop wins everything). `serde_json` parses the whole input and looks the pointer up,
// the baseline a caller without on-demand reading pays. Every answer is compared with serde_json's,
// so a subject that misses or returns the wrong value is not ok rather than fast.
// ---------------------------------------------------------------------------------------------

#[derive(Clone)]
enum Step {
    Key(&'static str),
    Index(usize),
}

thread_local! {
    static GET_CASE: std::cell::RefCell<Option<(Vec<Step>, [partial_json_repair::AzaJsonSelectedParser; 2])>> =
        const { std::cell::RefCell::new(None) };
}

fn pointer_of(path: &[Step]) -> String {
    path.iter()
        .map(|step| match step {
            Step::Key(key) => format!("/{key}"),
            Step::Index(index) => format!("/{index}"),
        })
        .collect()
}

fn get_ours(input: &[u8]) -> usize {
    get_with(input, 0)
}

/// The same read with `stop_after_matches`: the opt-in that leaves the rest of the input unread.
fn get_ours_stop(input: &[u8]) -> usize {
    get_with(input, 1)
}

fn get_with(input: &[u8], which: usize) -> usize {
    GET_CASE.with(|case| {
        let case = case.borrow();
        let (_, parsers) = case.as_ref().expect("case set");
        parsers[which]
            .parse(input)
            .ok()
            .and_then(|read| read.value.first().map(|_| 1))
            .unwrap_or(0)
    })
}

fn get_sonic(input: &[u8]) -> usize {
    GET_CASE.with(|case| {
        let case = case.borrow();
        let (path, _) = case.as_ref().expect("case set");
        let nodes: Vec<sonic_rs::PointerNode> = path
            .iter()
            .map(|step| match step {
                Step::Key(key) => sonic_rs::PointerNode::Key((*key).into()),
                Step::Index(index) => sonic_rs::PointerNode::Index(*index),
            })
            .collect();
        sonic_rs::get(input, &nodes).map_or(0, |value| value.as_raw_str().len())
    })
}

fn get_serde(input: &[u8]) -> usize {
    GET_CASE.with(|case| {
        let case = case.borrow();
        let (path, _) = case.as_ref().expect("case set");
        serde_json::from_slice::<serde_json::Value>(input)
            .ok()
            .and_then(|value| {
                value
                    .pointer(&pointer_of(path))
                    .map(|v| v.to_string().len())
            })
            .unwrap_or(0)
    })
}

const GETTERS: &[Subject] = &subjects![
    Subject {
        name: "ours",
        run: get_ours,
    },
    Subject {
        name: "ours-stop",
        run: get_ours_stop,
    },
    Subject {
        name: "sonic-rs",
        run: get_sonic,
    },
    Subject {
        name: "serde_json",
        run: get_serde,
    },
];

fn get() {
    use partial_json_repair::AzaJsonPathSegment as Segment;
    let ladder = realistic(65_536, 0x5eed);
    let last = serde_json::from_str::<serde_json::Value>(&ladder)
        .ok()
        .and_then(|value| value.as_array().map(Vec::len))
        .unwrap_or(1)
        - 1;
    let cases = [
        (
            "ladder/65536 last.meta.n",
            ladder,
            vec![Step::Index(last), Step::Key("meta"), Step::Key("n")],
        ),
        (
            "transcript/32768 type",
            transcript_line(32_768, 0x7a11),
            vec![Step::Key("type")],
        ),
    ];
    for (name, doc, path) in cases {
        let selector: Vec<Segment<'static>> = path
            .iter()
            .map(|step| match step {
                Step::Key(key) => Segment::Key((*key).into()),
                Step::Index(index) => Segment::Index(*index),
            })
            .collect();
        let parser = partial_json_repair::AzaJsonParser::default()
            .select(vec![selector])
            .expect("selector");
        let expected = serde_json::from_str::<serde_json::Value>(&doc)
            .ok()
            .and_then(|value| value.pointer(&pointer_of(&path)).cloned());
        let stop = parser.clone().stop_after_matches();
        let first = |parser: &partial_json_repair::AzaJsonSelectedParser| {
            parser.parse(doc.as_str()).ok().and_then(|read| {
                read.value
                    .first()
                    .map(|m| partial_json_repair::to_string(&m.value).unwrap_or_default())
            })
        };
        let ours = first(&parser);
        let ours_stop = first(&stop);
        let sonic = {
            let nodes: Vec<sonic_rs::PointerNode> = path
                .iter()
                .map(|step| match step {
                    Step::Key(key) => sonic_rs::PointerNode::Key((*key).into()),
                    Step::Index(index) => sonic_rs::PointerNode::Index(*index),
                })
                .collect();
            sonic_rs::get(doc.as_bytes(), &nodes)
                .ok()
                .map(|v| v.as_raw_str().to_owned())
        };
        GET_CASE.with(|slot| *slot.borrow_mut() = Some((path.clone(), [parser, stop])));
        for subject in GETTERS {
            let answer = match subject.name {
                "ours" => ours.clone(),
                "ours-stop" => ours_stop.clone(),
                "sonic-rs" => sonic.clone(),
                _ => expected.as_ref().map(ToString::to_string),
            };
            let ok = answer
                .and_then(|text: String| {
                    serde_json::from_str::<serde_json::Value>(text.as_str()).ok()
                })
                .is_some_and(|value| Some(&value) == expected.as_ref());
            // One call's allocations, as ab rows print them: a change is kept or reverted on
            // every column, and a stopped read's cost is mostly per-call setup.
            let (count, size) = (
                ALLOCATIONS.load(std::sync::atomic::Ordering::Relaxed),
                ALLOCATED.load(std::sync::atomic::Ordering::Relaxed),
            );
            black_box((subject.run)(black_box(doc.as_bytes())));
            let (allocs, alloc_bytes) = (
                ALLOCATIONS.load(std::sync::atomic::Ordering::Relaxed) - count,
                ALLOCATED.load(std::sync::atomic::Ordering::Relaxed) - size,
            );
            let ns = measure(subject, doc.as_bytes());
            println!(
                r#"{{"case":"{}","bytes":{},"subject":"{}","ns":{:.3},"allocs":{},"allocBytes":{},"ok":{}}}"#,
                name,
                doc.len(),
                subject.name,
                ns,
                allocs,
                alloc_bytes,
                ok
            );
        }
    }
}

/// See `proto-get-cursor`: the matched string value of `key` in the root object, built owned.
fn proto_get_cursor(bytes: &[u8], key: &[u8]) -> Option<String> {
    let ws = |b: &[u8], mut i: usize| {
        while i < b.len() && matches!(b[i], b' ' | b'\n' | b'\t' | b'\r') {
            i += 1;
        }
        i
    };
    let string_end = |b: &[u8], mut i: usize| {
        // i is past the opening quote.
        while i < b.len() {
            match b[i] {
                b'"' => return Some(i),
                b'\\' => i += 2,
                _ => i += 1,
            }
        }
        None
    };
    let mut i = ws(bytes, 0);
    if bytes.get(i) != Some(&b'{') {
        return None;
    }
    i = ws(bytes, i + 1);
    loop {
        if bytes.get(i) != Some(&b'"') {
            return None;
        }
        let end = string_end(bytes, i + 1)?;
        let hit = &bytes[i + 1..end] == key;
        i = ws(bytes, end + 1);
        if bytes.get(i) != Some(&b':') {
            return None;
        }
        i = ws(bytes, i + 1);
        if bytes.get(i) == Some(&b'"') {
            let end = string_end(bytes, i + 1)?;
            if hit {
                return std::str::from_utf8(&bytes[i + 1..end])
                    .ok()
                    .map(str::to_owned);
            }
            i = end + 1;
        } else {
            return None; // prototype: only string members before the hit
        }
        i = ws(bytes, i);
        if bytes.get(i) != Some(&b',') {
            return None;
        }
        i = ws(bytes, i + 1);
    }
}
