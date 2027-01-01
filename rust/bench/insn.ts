// Instructions retired per call for every caller-job row, working tree
// against a base ref, or absolute with `--abs`:
//   bun rust/bench/insn.ts [all | <subject>:<case>[@<chunk>][,...]] [base-ref] [--abs] [--extended]
// While a change is being written, `balance.ts` compares a small set on every axis in seconds.
// For a focused comparison use --units <base> <subject>:<case>. Only named calls run.
// Without --units each row also pulls in rivals. Reserve the full run for settled inputs.
// Add --cached to read only. --cached=<commit> selects a previous measured build.
// --report --cached=<commit> appends the assessed rows as JSON, including disputed observations.
// --field keeps peer assignments. --jobs flattens them into calls per build.
// Use --resume=<commit> <base> to measure gaps on those revisions without changing coverage or minima.
// Without a base, cached mode shows absolute costs. Missing counts exit 2 without building.
// Supply the commit before the entire change, including fixes. Only a full comparison of
// committed inputs records coverage. A failed count records the range and the failure.
// A row's `@<chunk>` sets `PJR_BENCH_CHUNK` (a byte count, tokens, net or mixed) for that row only.
//
// Why instructions: `ab.ts` times wall clock, which other processes on a shared host distort by 2×
// or more. Instructions retired barely move with load, so this answers "does the change do less
// work" on a busy machine, and every row can run at once. Instructions are not time: a change can
// retire fewer instructions and still stall more, and a branch-free design (64-byte bitmaps)
// deliberately retires MORE instructions to remove mispredicted branches. So each row also prints
// core cycles per call: an instruction rise with a cycle fall beyond about ±5% is a real trade to
// examine, never an automatic rejection.
//
// Why every row by default: a change judged on the one row it targets can slow another job unseen
// (maintainer ruling: benchmark every use case during work and see any degradation on any path).
// An instruction increase beyond the row's spread-based margin fails the comparison.
//
// A build counts the least of many short batches itself (PJR_LEAST). For one from before that mode a
// 60 ms pilot sizes each build and case: count N and 3N calls with PJR_PROFILE_CALLS,
// so the clock reads in calibration never enter the difference. macOS only.
import { mkdirSync, readdirSync, readFileSync, rmSync, writeFileSync } from "node:fs";
import { originOf, subjectOf } from "../../bench/prior-art/inspection-scope";
import { buildVariant, instructionJobs, plain, rustBench } from "./jobs";
import { bindingsAt, leanBindings, compareBinding, historicalBindings } from "./profile-bindings";
import {
  checkSchedule,
  CRATES,
  doesLess,
  each,
  featureRows,
  NATIVE_CRATES,
  uncovered,
} from "./rival-matrix";
import { $ } from "bun";

import { benchFiles, json5Repairs, nativeSources } from "./bench-files";
import {
  AMBIGUOUS_LOW,
  type Observation,
  assess,
  candidates,
  cheaperPeers,
  checkedJob,
  checkedText,
  replayedText,
  returnsText,
  sameAnswer,
  checkedReport,
  comparableRuns,
  jobSubject,
  VOLATILE,
  qualifiedCost,
  observedCalls,
  peerRatio,
  reduction,
  repeatBatches,
  resultOf,
  sameObservation,
} from "./candidates";
import { exactPair, fixedFeedRows, measurementKeys, profile } from "./profile";
import { benchmarkAnswers, measuredAnswers } from "../../scripts/rust/benchmark-answer";
import { leanReplay } from "../../scripts/rust/lean-answers";
import { observations } from "./observations";
import { observationMode } from "./insn-options";
import { type Counts, type Output, PER_CALL, floorOf, outputOf } from "./floors";
import { fullComparison, lastComparison, recordComparison } from "../../scripts/owed";
import { median } from "../../bench/estimator";

// Capture overrides before any lazy acquisition. Neither help, row validation
// nor replay needs to open the input files or fetch native dependencies.
const pinned = process.env.BENCH_FILES === undefined && process.env.PJR_NATIVE_SRC === undefined;

// One row per caller job at the sizes callers send: records at p50
// 0.9 KB (`/1024`), p90 3.4 KB (`/4096`), p99 26 KB (`/32768`), plus 64 KB and 1 MB documents.
// Rivals sit beside the rows they serve. A job added to the plan gets its subject (`src/jobs.rs`)
// and its rows here in the same commit.
// Default rows each add information no other row gives; `--extended` adds lanes that mostly repeat
// one (rivals that never lead, sizes whose per-byte cost equals a neighbour's). Challenge a lane by
// its numbers: two lanes moving together on every change are one lane.
const SIZES = ["transcript/1024", "transcript/32768", "ladder/1024", "ladder/65536", "wide/4096"];
const SHAPES = ["floats/4096", "string/1048576", "cjk/32768"];
const FEEDS = ["4096", "tokens"];
const STREAMED = ["transcript/1024", "transcript/32768", "ladder/65536"];
const fed = (subjects: string[], cases = STREAMED) =>
  FEEDS.flatMap((f) => each(subjects, cases).map((r) => `${r}@${f}`));
// Valid-UTF-8 cases for the unchecked (`*-str`) rows: string- and Unicode-heavy, where skipping
// the validation pass weighs most, plus one number-dense control where it weighs least.
const UNCHECKED_CASES = [
  "transcript/32768",
  "cjk/32768",
  "file/twitter",
  "file/citm_catalog",
  "file/string_unicode",
  "file/jiter-unicode_dense",
  "file/jiter-string_array_unique",
  "file/canada",
];

/** Parsed and then every value used, the whole job of a caller, in the ways ours offers: numbers converted
 * when read or while parsing, the values met by calls of the caller's own or by `walk`. One set of rivals
 * judges all of them. */
const WALKS_ALL = ["ours-walked", "ours-converted-walked", "ours-each", "ours-converted-each"];
/** With them the call that makes no document. */
const USES_ALL = [...WALKS_ALL, "ours-gather"];

const ROWS: string[] = [
  // R9 whole tree and R6 small payloads (the /1024 rows), clean input, beside the leading rival;
  // plus input shapes that reach other paths: number parsing, the iterative walk, the string
  // kernel alone, multibyte validation.
  ...each(["ours"], [...SIZES, ...SHAPES]),
  // Escapes at places no processor learns, as in every long text read once.
  ...each(["ours", "ours-repair"], ["transcript/4194304"]),
  ...fed(["ours-text-stream"], ["transcript/4194304"]),
  // A lone string at growing sizes (`jobs::cases` `sroot`): where a fixed cost of setting up shows.
  ...each(
    ["ours-converted"],
    [64, 128, 192, 256, 384, 512, 1024].flatMap((n) => [
      `sroot/${n}`,
      `sroot-cjk/${n}`,
      `sroot-esc/${n}`,
    ]),
  ),
  // Rival-suite coverage, one delivery per job: `skip` keeps
  // nothing (jiter `skip_case!` files), `iter` decodes every token without a tree (jiter
  // `test_cases!` files), `serde-value` materialises a `serde_json::Value` (sonic-rs
  // `deserialize_value` files). Ours for skip and iter is the typed read into a type that keeps
  // nothing.
  // jiter's generated `big` document (`jobs::jiter_big`) on each job jiter benchmarks it on.
  ...each(["ours", "ours-converted", "ours-iter", "ours-skip"], ["jiter-big"]),
  ...each(
    ["ours-skip"],
    ["file/jiter-pass1", "file/jiter-pass2", "file/jiter-string_array", "file/jiter-unicode_dense"],
  ),
  // rsonpath's benchmark queries (`jobs::QUERIES`) on their files: ours and every rival.
  "ours-rs-canada-second:file/canada",
  "ours-rs-canada-coord:file/canada",
  "ours-rs-citm-seat:file/citm_catalog",
  "ours-rs-twitter-count:file/twitter",
  "ours-rs-twitter-any-count:file/twitter",
  "ours-rs-user-mention:file/twitter",
  "ours-rs-first-index:file/twitter",
  "ours-rs-ast-nested-inner:file/rsonpath-ast",
  "ours-rs-ast-inner-first:file/rsonpath-ast",
  "ours-rs-bestbuy-video:file/rsonpath-bestbuy",
  "ours-rs-bestbuy-any-video:file/rsonpath-bestbuy",
  "ours-rs-bestbuy-all:file/rsonpath-bestbuy",
  "ours-rs-google-steps:file/rsonpath-google_map",
  "ours-rs-google-modes:file/rsonpath-google_map",
  "ours-rs-google-any-modes:file/rsonpath-google_map",
  "ours-rs-walmart-names:file/rsonpath-walmart",
  "ours-rs-walmart-stock:file/rsonpath-walmart",
  // jsonrepair-rs's own suite (`jobs::jsonrepair_suite`): its timed call is `jsonrepair`, text to text.
  ...each(
    ["ours-repair"],
    [
      "valid_small",
      "broken_small",
      "valid_large_1k",
      "broken_large_1k",
      "nested_100",
      "comments_100",
      "string_escapes_200",
    ].map((c) => `jr/${c}`),
  ),
  ...each(
    ["ours-iter"],
    [
      "file/jiter-pass1",
      "file/jiter-pass2",
      "file/jiter-string_array",
      "file/jiter-true_array",
      "file/jiter-true_object",
      "file/jiter-bigints_array",
      "file/jiter-massive_ints_array",
      "file/jiter-floats_array",
      "file/jiter-short_floats",
      "file/jiter-doubles_array",
      "file/jiter-long_significand_floats",
      "file/jiter-medium_response",
      "file/jiter-x100",
      "file/jiter-sentence",
      "file/jiter-unicode",
      "file/jiter-unicode_dense",
    ],
  ),
  ...each(
    ["ours-serde-value"],
    [
      "file/book",
      "file/canada",
      "file/citm_catalog",
      "file/github_events",
      "file/golang_source",
      "file/lottie",
      "file/twitter",
    ],
  ),
  // Nested past the default `max_depth`: ours reads every level, as its rivals must (`ours_unbounded`).
  "ours-unbounded:deep/10000",
  // The same invalid input on the other byte verbs: each
  // reads it today on the scanner's per-run decoder, `parse` through one lossy copy.
  ...each(["ours-many", "ours-span"], ["lossy/32768"]),
  // sonic-rs `deserialize_value` cases: the published files its suite parses into an untyped value
  // (`bench-files.ts`), each a different shape (canada number-dense, citm wide objects, twitter
  // Unicode, golang_source deep, lottie mixed, github_events small records, book tiny).
  ...each(
    ["ours", "ours-converted", ...USES_ALL],
    ["book", "canada", "citm_catalog", "twitter", "github_events", "golang_source", "lottie"].map(
      (stem) => `file/${stem}`,
    ),
  ),
  // Unchecked parse rows (CV-checked-axis), on string-heavy cases where UTF-8 validation weighs
  // most; every case here must be valid UTF-8 (`main.rs` `as_str`).
  ...each(["ours-str"], UNCHECKED_CASES),
  // Operation rows (CV-op-rows): rival-suite files made almost entirely of ONE operation (float,
  // integer, big-integer, short-number, string, Unicode, escape and literal runs; number-dense
  // meshes; small log records), so a lever on that operation is judged where it dominates. A
  // general document mixes operations and judges no lever (`rust/AGENTS.md`).
  ...each(
    ["ours", "ours-converted", ...USES_ALL],
    [
      "jiter-floats_array",
      "jiter-doubles_array",
      "jiter-long_significand_floats",
      "jiter-short_floats",
      "jiter-short_numbers",
      "jiter-massive_ints_array",
      "jiter-bigints_array",
      "jiter-string_array",
      "jiter-string_array_unique",
      "jiter-unicode",
      "jiter-unicode_dense",
      "jiter-true_array",
      "jiter-true_object",
      "jiter-medium_response",
      "jiter-sentence",
      "jiter-x100",
      "jiter-pass1",
      "jiter-pass2",
      "numbers",
      "mesh",
      "mesh.pretty",
      "marine_ik",
      "apache_builds",
      "instruments",
      "update-center",
      "random",
      "event_stacktrace_10kb",
      "hdfs_log",
      "log",
      "string_escaped",
      "string_unicode",
      "twitterescaped",
      "gsoc-2018",
      "poet",
      "synthea_fhir",
      // yyjson_benchmark's two files no other suite ships.
      "fgo",
      "otfcc",
    ].map((stem) => `file/${stem}`),
  ),
  // yyjson's reader rebuilt in Rust, on the rows yyjson leads and a string-dense one.
  ...each(
    ["port-yy"],
    [
      "ladder/1024",
      "ladder/65536",
      "transcript/32768",
      "file/twitter",
      "file/citm_catalog",
      "file/canada",
      "file/fgo",
      "file/otfcc",
    ],
  ),
  // Option cliffs (C1): each option alone against the plain parse, on a token-dense and a
  // string-dense document.
  ...each(
    ["ours-opt-locations", "ours-opt-resolve", "ours-opt-drop-dangerous", "ours-opt-diagnostics"],
    ["ladder/65536", "transcript/32768"],
  ),
  // object_only accepts only object roots, so ladder (one array root) is correctly refused and
  // has no answer to count: its row reads object input only.
  "ours-opt-object-only:transcript/32768",
  // The same cliffs on a selected read, against `ours-path-each`: each option alone can move the
  // whole call to another reader.
  ...each(
    [
      "ours-sel-opt-locations",
      "ours-sel-opt-resolve",
      "ours-sel-opt-drop-dangerous",
      "ours-sel-opt-diagnostics",
    ],
    ["ladder/65536"],
  ),
  // CV2, CV14, CV15: one transformation each of one ladder document. Clean forms (indentation,
  // escape-dense strings) on parse and stream; each damage kind on parse and repair, where the
  // recovering rivals are measured on the kinds they handle.
  ...each(["ours"], ["indented/16384", "tabbed/16384", "escaped/16384"]),
  ...fed(["ours-stream"], ["indented/16384", "escaped/16384"]),
  ...each(
    ["ours", "ours-repair"],
    [
      "damage-trailing-commas/16384",
      "damage-single-quotes/16384",
      "damage-unquoted-keys/16384",
      "damage-comments/16384",
      "damage-python-literals/16384",
      "damage-missing-closers/16384",
      "damage-fence/16384",
    ],
  ),
  // R2 damaged input: a cut record, a stray comma, prose, LLM-dirty JSON, malformed UTF-8 bytes.
  ...each(["ours"], ["cut/65536", "comma/65536", "prose/4096", "dirty/32768"]),
  "ours-malformed:transcript/32768",
  // Recovery outputs: repaired text, and the damage report collected.
  ...each(["ours-repair"], ["dirty/32768", "cut/65536"]),
  ...each(["ours-reported"], ["dirty/32768", "comma/65536"]),
  // The JSON5 suite (`json5/json5-tests`, `bench-files.ts` `json5Suite`): its valid documents and
  // the ones JSON5 rejects, each joined into one array; JSON parsers see both as damaged.
  ...each(["ours", "ours-repair", "ours-reported"], ["file/json5-valid", "file/json5-invalid"]),
  ...each(["ours-repair"], json5Repairs),
  // Cooperative stepping in small budgets (a UI thread or async host).
  ...each(["ours-stepped"], ["transcript/32768", "ladder/65536"]),
  // S1-S4 streams: values, owned views and borrowed views per feed, fragments, selected matches;
  // Rivals per row deliver what that row's caller reads (`RIVALS`); token-event parsers are not.
  ...fed(["ours-stream", "ours-view", "ours-open-view", "ours-fragments", "ours-selected-stream"]),
  ...fed(["ours-stream"], ["dirty/32768"]),
  // Non-ASCII text streamed: each chunk's UTF-8 check on three-byte characters.
  ...fed(["ours-stream", "ours-view"], ["cjk/32768"]),
  // CV1 schema-guided streamed view (the transcript case carries the schema's shape).
  ...fed(["ours-schema-view"], ["transcript/1024", "transcript/32768"]),
  // The same told as the typed nodes each feed changed.
  ...fed(["ours-schema-change"], ["transcript/1024", "transcript/32768"]),
  // The string being written, read after every feed: long ones show whether that costs what arrived
  // or everything so far.
  ...fed(["ours-read-view"], ["transcript/1024", "transcript/32768"]),
  // What each feed changed, told instead of the whole value.
  ...fed(["ours-change-view"], ["transcript/1024", "transcript/32768", "ladder/65536"]),
  // Text deltas (`&str`), as model SDKs hand them over; `ours-stream` feeds raw bytes.
  ...fed(["ours-text-stream"], ["transcript/32768"]),
  // S3 records from a reader and whole JSONL; many tiny roots.
  ...each(["ours-reader", "ours-many"], ["transcript/1024", "ladder/1024"]),
  "ours-many:roots/512",
  "ours-many:roots/4096",
  // Records of one plain value, and records parted by commas (`jobs.rs` `record_shapes`).
  ...each(
    ["ours-many"],
    ["records-number/32768", "records-string/32768", "records-list/32768", "records-mixed/32768"],
  ),
  ...fed(
    ["ours-stream"],
    ["roots/4096", "records-number/32768", "records-list/32768", "records-comma/32768"],
  ),
  // Damage whose cost once grew with the text: each has a size eight times larger.
  ...each(
    ["ours-many"],
    ["damage-records-closer", "damage-records-refused"].flatMap((name) => [
      `${name}/32768`,
      `${name}/262144`,
    ]),
  ),
  ...fed(["ours-view"], ["damage-list-number/32768", "damage-list-number/262144"]),
  ...fed(["ours-stream"], ["damage-records-closer/32768"]),
  ...each(["ours-reader"], ["records-number/32768", "damage-records-closer/262144"]),
  ...fed(["ours-fragments", "ours-selected-stream"], ["messages/32768", "records-message/32768"]),
  ...fed(["ours-stream"], ["damage-list-closer/32768", "damage-list-closer/262144"]),
  // R1 reply in prose to a typed value; R8 first value in text.
  // A finished reply filled into the caller's type: fenced in prose, and bare at p50/p99 sizes.
  ...each(["ours-typed-reply"], ["prose/4096", "transcript/1024", "transcript/32768"]),
  // Typed fill of damaged record lists: each damage kind its own row (`shaped_cases`). A cut list
  // (cut, missing closers) has no row yet: its last record lacks required fields.
  ...each(
    ["ours-typed-recover"],
    [
      "comma/65536",
      "damage-trailing-commas/16384",
      "damage-single-quotes/16384",
      "damage-unquoted-keys/16384",
      "damage-comments/16384",
      "damage-fence/16384",
      "damage-python-literals/16384",
    ],
  ),
  "ours-span:prose/4096",
  // M3: every main route interleaved in one process; judged by cycles against its solo rows.
  ...each(["ours-mixed"], ["ladder/65536@4096", "transcript/32768@4096"]),
  // Only solo controls absent from the parse, stream and selection suites.
  // `repair` of text that is JSON already passes over all of it first, in a loop of its own.
  ...each(
    ["ours-repair"],
    [
      "ladder/65536",
      "transcript/32768",
      "file/citm_catalog",
      "file/github_events",
      "file/golang_source",
      "file/canada",
      "file/marine_ik",
      "file/mesh.pretty",
      "file/fgo",
      "file/jiter-short_numbers",
      "file/jiter-string_array",
    ],
  ),
  "ours-skip-frequent:transcript/32768",
  // R3 path reads (get), stopped reads (R4), nested JSON in a string field.
  "get:ladder/65536",
  "get-stop:transcript",
  "get-stop:ladder",
  // sonic-rs `get_from` on twitter (`search_metadata.count`, after every status).
  "get-stop:file/twitter",
  ...each(["ours-nested"], ["transcript/1024", "transcript/32768"]),
  // R5 typed fill with rivals; T1 typed read out of a parsed tree.
  ...each(["ours-typed", "ours-typed-tree"], ["ladder/1024", "ladder/65536"]),
  // R7 exact numbers; UTF-16 host input; U8 merge; W writes.
  "ours-exact:ladder/65536",
  "ours-exact:floats/4096",
  ...each(["ours-utf16"], ["transcript/32768", "ladder/65536"]),
  ...each(["ours-merge"], ["transcript/32768", "wide/4096"]),
  ...each(["ours-write"], ["transcript/32768", "ladder/65536"]),
  // sonic-rs `serialize_value` cases: the published files it writes back from an untyped value
  // parsed beforehand (write-only), plus the same files parsed and written per call.
  ...each(
    ["ours-write", "ours-write-only"],
    ["book", "canada", "citm_catalog", "twitter", "github_events"].map((stem) => `file/${stem}`),
  ),
  // sonic-rs `value_operator`: read, build, copy and change a value (`src/jobs/editing.rs`).
  ...each(["ours-edit-read", "ours-edit-clone", "ours-edit-change"], ["file/twitter"]),
  ...each(
    [
      "ours-edit-push",
      "ours-edit-build",
      "ours-edit-look-up",
      // Every item by its place and every member by its key: a walk to each costs the square.
      "ours-edit-items",
      "ours-edit-members",
    ],
    ["transcript/1024"],
  ),
  // Text with every object's keys in order, to compare or hash.
  ...each(["ours-write-sorted"], ["file/twitter", "file/citm_catalog", "ladder/65536"]),
  // yyjson_benchmark writes every file of its suite, minified and pretty.
  ...each(
    ["ours-write-pretty-only"],
    [
      "canada",
      "citm_catalog",
      "github_events",
      "gsoc-2018",
      "lottie",
      "poet",
      "twitter",
      "twitterescaped",
      "fgo",
      "otfcc",
    ].map((stem) => `file/${stem}`),
  ),
  // The minified files the sonic-rs list lacks.
  ...each(
    ["ours-write-only"],
    ["gsoc-2018", "lottie", "poet", "twitterescaped", "fgo", "otfcc"].map((stem) => `file/${stem}`),
  ),
  // sonic-rs `deserialize_struct` cases: the same files filled into upstream test structs.
  ...each(
    ["ours-typed-struct", "port-yy-typed-struct"],
    ["canada", "citm_catalog", "twitter"].map((stem) => `file/${stem}`),
  ),
  // sonic-rs `parse_struct_unchecked`: the same structs from `&str` (CV-checked-axis).
  ...each(
    ["ours-typed-struct-str"],
    ["canada", "citm_catalog", "twitter"].map((stem) => `file/${stem}`),
  ),
  // Selection, filtering and exploration: two consumer variants per kind (frequent and rare
  // matches, shallow and deep), on records and on a large document.
  ...each(
    [
      "ours-path-each",
      "ours-path-index",
      "ours-search-frequent",
      "ours-search-rare",
      "ours-key-prefix",
      "ours-value-prefix",
      "ours-value-equals",
      "ours-occurrences",
      "ours-skip-frequent",
      "ours-shape",
    ],
    ["ladder/1024", "ladder/65536"],
  ),
  ...each(["ours-search-rare", "ours-skip-subtree", "ours-shape"], ["transcript/32768"]),
  "ours-key-wide:wide/4096",
  ...each(["ours-shape-records", "ours-select-records"], ["transcript/1024", "ladder/1024"]),
  // Gigabyte-scale JSONL (agent-transcript stores): every bulk job a caller runs over the store,
  // on a case past every cache level, so cycles carry the memory-bound cost (`main.rs` LARGE_CASES).
  // No `ours-path-each`: its query walks the ladder's array root, which object records never match,
  // so every subject returns the same empty answer and a rival stopping early looked free.
  ...each(
    [
      "ours-many",
      "ours-search-rare",
      "ours-search-frequent",
      "ours-select-records",
      "ours-shape-records",
      "ours-record-shape",
    ],
    // One record a fast reader declines (an escaped key; a cut record) in an otherwise clean
    // store: its rows must read like the clean store's, since only that record needs the scanner
    // (one escaped key made a 2 GB transcript read 6x dearer per byte).
    ["jsonl/67108864", "jsonl-escaped-key/67108864", "damage-jsonl-record/67108864"],
  ),
  // Damaged model output while it streams: views and values on each damage shape and delivery.
  ...fed(["ours-view"], ["dirty/32768", "cut/65536"]),
  ...fed(["ours-stream"], ["cut/65536"]),
  // Every delivery shape callers use.
  ...each(["ours-view"], ["transcript/32768@mixed", "transcript/32768@net"]),
  // Feed-size sweep: a per-feed fixed cost dominates small feeds and a per-byte kernel large ones,
  // so the reader each feed should take can change with its length (model output arrives in feeds
  // of a few bytes; network reads in KiB). Both routes callers use, on both a prose-heavy and a
  // token-dense case, so the per-feed choice is priced from the crossover, never guessed.
  ...fixedFeedRows,
];
/** Subjects whose answer is lazy or partial (a lazy value, nodes, a count): each of their rows gets a
 * `-text` twin where every competitor writes each match as compact JSON text (`rust/bench/AGENTS.md`
 * twin rows; `main.rs` `TEXT_JOBS` sets the mode). Twins are derived here, rows, rivals and
 * weights alike, so a twin never drifts from its base row. */
const TEXT_SUBJECTS = [
  "get",
  "get-stop",
  ...[
    "search-frequent",
    "search-rare",
    "path-each",
    "path-index",
    "value-prefix",
    "value-equals",
    "key-prefix",
    "key-wide",
    "occurrences",
    "rs-canada-second",
    "rs-canada-coord",
    "rs-citm-seat",
    "rs-twitter-count",
    "rs-twitter-any-count",
    "rs-user-mention",
    "rs-first-index",
    "rs-ast-nested-inner",
    "rs-ast-inner-first",
    "rs-bestbuy-video",
    "rs-bestbuy-any-video",
    "rs-bestbuy-all",
    "rs-google-steps",
    "rs-google-modes",
    "rs-google-any-modes",
    "rs-walmart-names",
    "rs-walmart-stock",
  ].map((job) => `ours-${job}`),
];
/** A twin subject's base (`ours-key-wide-text` → `ours-key-wide`); any other subject unchanged. */
const textBase = (subject: string): string => {
  const base = subject.replace(/-text$/u, "");
  return base !== subject && TEXT_SUBJECTS.includes(base) ? base : subject;
};
ROWS.push(
  ...featureRows(),
  ...ROWS.filter((spec) => TEXT_SUBJECTS.includes(spec.split(":")[0] ?? "")).map((spec) =>
    spec.replace(":", "-text:"),
  ),
);
const EXTENDED: string[] = [
  ...each(["simd-json", "serde_json"], [...SIZES, ...SHAPES]),
  ...each(["ours"], ["transcript/4096", "ladder/1048576"]),
  ...each(["serde_json-typed"], ["ladder/1024", "ladder/65536"]),
  // Token-event parsers: a lower bound for the stream rows, never their reference.
  ...fed(["actson-stream", "bufjson-stream", "json-skimmer-stream"]),
  // Also inspect these counterparts as subjects in the extended suite.
  ...each(["llm_json-repair"], ["dirty/32768", "cut/65536"]),
  ...each(["serde_json-write"], ["transcript/32768", "ladder/65536"]),
];

// Match job, input and feed before comparing observations from independent builds.
// Every viable rival of each job is measured, and each row prints the cheapest one that read the
// input: which rival is best differs by case (a SIMD parser on long strings, a scalar one on dense
// tokens), so naming one in advance hides the case where another beats us by more.
// Token-level stream parsers, plus the pattern most callers use today: the growing buffer repaired
// and re-parsed after every delta (quadratic, yet the real reference for streamed views).
// Apples to apples (`AGENTS.md` here): each stream row lists only rivals delivering what its
// caller reads. Token-event parsers (actson, bufjson, json-skimmer) build no values, so they serve no row;
// they stay measured under `--extended` as a lower bound only. jsonmodem delivers finished
// values; the reparse rivals deliver the whole partial value after every delta. deltajson (0.5.0, read
// 2026-12-30) serves neither: its snapshots leave out the string being written, which a live view is
// there to show, and it stops at the first error. List it once its snapshots hold that string.
const VALUES = ["jsonmodem-stream"];
const STREAMS = [
  "jiter-reparse",
  "jsonrepair-rs-reparse",
  "llm_json-reparse",
  "partial-json-fixer-reparse",
  "deser-incomplete-reparse",
  "json_partial-reparse",
  "repair_json-reparse",
];
// Superseded routes' last figures (instructions per byte, `insn.ts --abs` at the named commit), frozen
// instead of re-measured: the route has no subject any more, so these never change and cost no run.
// Add a row the moment a promotion retires a route (`rust/docs/rival-copies.md`); a route that still
// leads its row stays `ours` and is never listed here.
const RETIRED: { row: string; perByte: number; at: string }[] = [
  { row: "path-each:ladder/1024", perByte: 59.2, at: "3941799c" },
  { row: "key-prefix:ladder/1024", perByte: 55.1, at: "3941799c" },
  { row: "value-prefix:ladder/1024", perByte: 48.2, at: "3941799c" },
  { row: "value-equals:ladder/1024", perByte: 46.4, at: "3941799c" },
  { row: "key-wide:wide/4096", perByte: 71.3, at: "3941799c" },
  { row: "tape-schema-view:transcript/1024@4096", perByte: 15.9, at: "11043bc1" },
  { row: "tape-schema-view:transcript/1024@tokens", perByte: 427.4, at: "cdb7c14c" },
  { row: "tape-schema-view:transcript/32768@4096", perByte: 4.4, at: "46ccd5cb" },
  { row: "tape-schema-view:transcript/32768@tokens", perByte: 429.9, at: "46ccd5cb" },
  { row: "tape-view:transcript/1024@4096", perByte: 13.6, at: "4d47e2c6" },
  { row: "tape-view:transcript/1024@tokens", perByte: 49.6, at: "c1446ede" },
  { row: "tape-view:transcript/32768@32", perByte: 23.8, at: "ecb23523" },
  { row: "tape-view:transcript/32768@4096", perByte: 3.3, at: "3ac75d18" },
  { row: "tape-view:transcript/32768@8", perByte: 36.4, at: "ecb23523" },
  { row: "tape-view:transcript/32768@tokens", perByte: 34.7, at: "55d05cad" },
];
// Damaged cases: a strict parser can only refuse them, so its count measures a refusal, never the
// job. Recovering rivals alone are the reference there (clean cases list both, since recovering
// parsers serve clean input too).
const DAMAGED = new Set([
  "cut/65536",
  "comma/65536",
  "prose/4096",
  "dirty/32768",
  "jr/broken_small",
  "jr/broken_large_1k",
  "jr/comments_100",
  "file/json5-valid",
  ...json5Repairs,
  "file/json5-invalid",
]);
const RECOVERS = [
  "llm_json-loads",
  "jsonrepair-rs-parse",
  "safe-json-repair-parse",
  "tryparse-parse",
  "json_partial-parse",
  "vexy-json-parse",
  "serde_json_lenient-parse",
  "partial-json-fixer-parse",
  "repair_json-parse",
  "deser-incomplete-parse",
];
// Whole-input parse rivals; a strict parser refuses damaged input (and is dropped there), so the
// recovering ones stand beside them and the cheapest that read the input is the reference.
// The embedded jq engines (`jobs::jq_subject`): every jq-language row lists each of them.
const jq = (job: string) => ["jaq", "qj", "succinctly"].map((engine) => `${engine}-${job}`);
// succinctly's index validates nothing, so it has no parse subject.
const PARSES = [
  "sonic-rs",
  // Same number delivery as `ours` (numbers kept as text, converted on read); the converting
  // rivals beside it do more per number, so on number-dense rows this is the like-for-like one.
  "sonic-rs-rawnumber",
  "simd-json",
  // The C and C++ DOM parsers (`native/shim.cpp`).
  "yyjson",
  "yyjson-rawnumber",
  // yyjson_benchmark's `yyjson_fast`: in place, with a pool allocator (`native/shim.cpp`).
  "yyjson-fast",
  "yyjson-fast-rawnumber",
  "simdjson",
  "serde_json",
  "jiter",
  "struson",
  "tinyjson",
  "jaq-parse",
  "qj-parse",
  ...RECOVERS,
];
// Rows whose subjects (ours and every rival) return a count a rival must equal to be a reference:
// selections their match count plus one, typed fills the records or content blocks filled (a
// repair that loses a record, or fills a type the input never spelled, answers differently).
const COUNTED = new Set([
  "ours-iter",
  ...USES_ALL,
  "ours-sel-opt-locations",
  "ours-sel-opt-resolve",
  "ours-sel-opt-drop-dangerous",
  "ours-sel-opt-diagnostics",
  "ours-typed",
  "ours-typed-recover",
  "ours-typed-reply",
  // Both deliveries count the same source occurrences. Single-value gets have no match count.
  ...TEXT_SUBJECTS.filter((name) => name.startsWith("ours-")),
  "ours-shape",
  "ours-shape-records",
  // Record jobs answer how many records came back whole. serde_json's StreamDeserializer stops at
  // its first error, so on the damaged JSONL store it read half the input, counted half the
  // records and was scored a 1.23x lead for doing half the job.
  "ours-many",
  "ours-select-records",
  "ours-reader",
]);
// Record jobs among COUNTED: a rival counting FEWER records recovered less (it stopped at a damaged
// record), which judges the rival, never our answer; only a count above ours doubts ours.
const RECORDS = new Set(["ours-many", "ours-select-records", "ours-reader"]);
// Caller-job weight of a row's subject, from the root AGENTS.md "Who calls this" order: streamed model
// output shown as it arrives (4), a finished reply read into a tree, a type or repaired text, with its
// damage account (3), JSONL records and the agent queries over JSON (3 since the M4 caller census), everything else (1). It only
// ranks rows; it never hides one.
const WEIGHTS: Record<number, string[]> = {
  4: [
    "ours-stream",
    "ours-text-stream",
    "ours-view",
    "ours-open-view",
    "ours-fragments",
    "ours-selected-stream",
    "ours-schema-view",
    "ours-schema-change",
    "ours-read-view",
    "ours-change-view",
  ],
  3: [
    "ours",
    "ours-unbounded",
    "ours-opt-locations",
    "ours-opt-resolve",
    "ours-opt-drop-dangerous",
    "ours-opt-object-only",
    "ours-opt-diagnostics",
    "ours-sel-opt-locations",
    "ours-sel-opt-resolve",
    "ours-sel-opt-drop-dangerous",
    "ours-sel-opt-diagnostics",
    "ours-typed",
    "ours-typed-struct",
    "ours-typed-reply",
    "ours-typed-tree",
    "ours-repair",
    "ours-reported",
    "ours-malformed",
    "ours-span",
    "ours-stepped",
    // Bulk JSONL and field reads over stored JSON (job 2 until a caller census: in the
    // transcript-store caller, key and path reads on parsed JSON outnumber whole-document parses
    // about four to one, and line-by-line JSONL parses match them).
    "ours-reader",
    "ours-many",
    "ours-select-records",
    "ours-path-each",
    "ours-path-index",
    "ours-search-frequent",
    "ours-search-rare",
    "ours-occurrences",
    "ours-key-prefix",
    "ours-key-wide",
    "ours-value-prefix",
    "ours-value-equals",
    "get",
    "get-stop",
  ],
};
// Two more importance dimensions multiply the job weight (maintainer ruling: work is ranked by a
// weighted score, printed as such, never disguised as a gap): a FOUNDATIONAL route is one other routes
// are built on, so its cost repeats in each of them (x5); a PERCEPTIBLE route is one whose latency a
// user waits on (x2): per token for streamed output, or per gigabyte for bulk JSONL work such as
// agent-transcript stores (search, then parse the hit, path reads, shape, span, many roots).
const FOUNDATIONAL = new Set(["ours", "ours-stream", "ours-view", "ours-typed"]);
const PERCEPTIBLE = new Set([
  ...(WEIGHTS[4] ?? []),
  // Bulk work over stored JSONL, waited on per gigabyte.
  "ours-reader",
  "ours-many",
  "ours-select-records",
  "ours-path-each",
  "ours-path-index",
  "ours-search-frequent",
  "ours-search-rare",
  "ours-occurrences",
  "ours-key-prefix",
  "ours-key-wide",
  "ours-value-prefix",
  "ours-value-equals",
  "get",
  "get-stop",
  "ours",
  "ours-span",
  "ours-nested",
  "ours-shape",
  "ours-shape-records",
  "ours-typed-reply",
]);
const weightOf = (spec: string) => {
  const subject = textBase(spec.split(":")[0] ?? "");
  const job = Number(
    Object.entries(WEIGHTS).find(([, subjects]) => subjects.includes(subject))?.[0] ?? 1,
  );
  return job * (FOUNDATIONAL.has(subject) ? 5 : 1) * (PERCEPTIBLE.has(subject) ? 2 : 1);
};
/** Every parser that converts numbers while it parses and whose whole value a walk can use. */
const WALKED_BY = [...CRATES, "tinyjson", ...NATIVE_CRATES];
const RIVALS: Record<string, string[]> = {
  "ours-skip": CRATES.map((name) => name + "-skip"),
  "ours-iter": CRATES.map((name) => name + "-iter"),
  ours: PARSES,
  // The parse that converts numbers as it goes: every strict parser that does so judges it, since they
  // left the rows of `ours`, whose numbers stay text until read (`rivalsOf`).
  "ours-converted": [...WALKED_BY, "yyjson-fast"],
  ...Object.fromEntries(WALKS_ALL.map((ours) => [ours, WALKED_BY.map((name) => name + "-walked")])),
  // Whoever keeps no document is judged by everyone who gets the values used, with a document or without.
  "ours-gather": [
    ...["sonic-rs", "serde_json", "jiter", "simdjson"].map((name) => name + "-gather"),
    ...WALKED_BY.map((name) => name + "-walked"),
  ],
  // Unchecked rows (`&str` in, UTF-8 proven by the type): judged only against unchecked rivals.
  "ours-str": ["sonic-rs-str", "serde_json-str"],
  "ours-typed-struct-str": ["sonic-rs-typed-struct-str", "serde_json-typed-struct-str"],
  "ours-rs-canada-second": [
    "sonic-rs-rs-canada-second",
    "serde_json-rs-canada-second",
    "simd-json-rs-canada-second",
    "yyjson-rs-canada-second",
    "simdjson-rs-canada-second",
    "jiter-rs-canada-second",
    "struson-rs-canada-second",
    "rsonpath-rs-canada-second",
    "serde_json_path-rs-canada-second",
    "jsonpath-rust-rs-canada-second",
  ],
  "ours-rs-canada-coord": [
    "sonic-rs-rs-canada-coord",
    "serde_json-rs-canada-coord",
    "simd-json-rs-canada-coord",
    "yyjson-rs-canada-coord",
    "simdjson-rs-canada-coord",
    "jiter-rs-canada-coord",
    "struson-rs-canada-coord",
    "rsonpath-rs-canada-coord",
    "serde_json_path-rs-canada-coord",
    "jsonpath-rust-rs-canada-coord",
  ],
  "ours-rs-citm-seat": [
    "sonic-rs-rs-citm-seat",
    "serde_json-rs-citm-seat",
    "simd-json-rs-citm-seat",
    "yyjson-rs-citm-seat",
    "simdjson-rs-citm-seat",
    "jiter-rs-citm-seat",
    "struson-rs-citm-seat",
    "rsonpath-rs-citm-seat",
    "serde_json_path-rs-citm-seat",
    "jsonpath-rust-rs-citm-seat",
  ],
  "ours-rs-twitter-count": [
    "sonic-rs-rs-twitter-count",
    "serde_json-rs-twitter-count",
    "simd-json-rs-twitter-count",
    "yyjson-rs-twitter-count",
    "simdjson-rs-twitter-count",
    "jiter-rs-twitter-count",
    "struson-rs-twitter-count",
    "rsonpath-rs-twitter-count",
    "serde_json_path-rs-twitter-count",
    "jsonpath-rust-rs-twitter-count",
  ],
  "ours-rs-twitter-any-count": [
    "sonic-rs-rs-twitter-any-count",
    "serde_json-rs-twitter-any-count",
    "simd-json-rs-twitter-any-count",
    "yyjson-rs-twitter-any-count",
    "simdjson-rs-twitter-any-count",
    "jiter-rs-twitter-any-count",
    "struson-rs-twitter-any-count",
    "rsonpath-rs-twitter-any-count",
    "serde_json_path-rs-twitter-any-count",
    "jsonpath-rust-rs-twitter-any-count",
  ],
  "ours-rs-user-mention": [
    "sonic-rs-rs-user-mention",
    "serde_json-rs-user-mention",
    "simd-json-rs-user-mention",
    "yyjson-rs-user-mention",
    "simdjson-rs-user-mention",
    "jiter-rs-user-mention",
    "struson-rs-user-mention",
    "rsonpath-rs-user-mention",
    "serde_json_path-rs-user-mention",
    "jsonpath-rust-rs-user-mention",
  ],
  "ours-rs-first-index": [
    "sonic-rs-rs-first-index",
    "serde_json-rs-first-index",
    "simd-json-rs-first-index",
    "yyjson-rs-first-index",
    "simdjson-rs-first-index",
    "jiter-rs-first-index",
    "struson-rs-first-index",
    "rsonpath-rs-first-index",
    "serde_json_path-rs-first-index",
    "jsonpath-rust-rs-first-index",
  ],
  "ours-rs-ast-nested-inner": [
    "sonic-rs-rs-ast-nested-inner",
    "serde_json-rs-ast-nested-inner",
    "simd-json-rs-ast-nested-inner",
    "yyjson-rs-ast-nested-inner",
    "simdjson-rs-ast-nested-inner",
    "jiter-rs-ast-nested-inner",
    "struson-rs-ast-nested-inner",
    "rsonpath-rs-ast-nested-inner",
    "serde_json_path-rs-ast-nested-inner",
    "jsonpath-rust-rs-ast-nested-inner",
  ],
  "ours-rs-ast-inner-first": [
    "sonic-rs-rs-ast-inner-first",
    "serde_json-rs-ast-inner-first",
    "simd-json-rs-ast-inner-first",
    "yyjson-rs-ast-inner-first",
    "simdjson-rs-ast-inner-first",
    "jiter-rs-ast-inner-first",
    "struson-rs-ast-inner-first",
    "rsonpath-rs-ast-inner-first",
    "serde_json_path-rs-ast-inner-first",
    "jsonpath-rust-rs-ast-inner-first",
  ],
  "ours-rs-bestbuy-video": [
    "sonic-rs-rs-bestbuy-video",
    "serde_json-rs-bestbuy-video",
    "simd-json-rs-bestbuy-video",
    "yyjson-rs-bestbuy-video",
    "simdjson-rs-bestbuy-video",
    "jiter-rs-bestbuy-video",
    "struson-rs-bestbuy-video",
    "rsonpath-rs-bestbuy-video",
    "serde_json_path-rs-bestbuy-video",
    "jsonpath-rust-rs-bestbuy-video",
  ],
  "ours-rs-bestbuy-any-video": [
    "sonic-rs-rs-bestbuy-any-video",
    "serde_json-rs-bestbuy-any-video",
    "simd-json-rs-bestbuy-any-video",
    "yyjson-rs-bestbuy-any-video",
    "simdjson-rs-bestbuy-any-video",
    "jiter-rs-bestbuy-any-video",
    "struson-rs-bestbuy-any-video",
    "rsonpath-rs-bestbuy-any-video",
    "serde_json_path-rs-bestbuy-any-video",
    "jsonpath-rust-rs-bestbuy-any-video",
  ],
  "ours-rs-bestbuy-all": [
    "sonic-rs-rs-bestbuy-all",
    "serde_json-rs-bestbuy-all",
    "simd-json-rs-bestbuy-all",
    "yyjson-rs-bestbuy-all",
    "simdjson-rs-bestbuy-all",
    "jiter-rs-bestbuy-all",
    "struson-rs-bestbuy-all",
    "rsonpath-rs-bestbuy-all",
    "serde_json_path-rs-bestbuy-all",
    "jsonpath-rust-rs-bestbuy-all",
  ],
  "ours-rs-google-steps": [
    "sonic-rs-rs-google-steps",
    "serde_json-rs-google-steps",
    "simd-json-rs-google-steps",
    "yyjson-rs-google-steps",
    "simdjson-rs-google-steps",
    "jiter-rs-google-steps",
    "struson-rs-google-steps",
    "rsonpath-rs-google-steps",
    "serde_json_path-rs-google-steps",
    "jsonpath-rust-rs-google-steps",
  ],
  "ours-rs-google-modes": [
    "sonic-rs-rs-google-modes",
    "serde_json-rs-google-modes",
    "simd-json-rs-google-modes",
    "yyjson-rs-google-modes",
    "simdjson-rs-google-modes",
    "jiter-rs-google-modes",
    "struson-rs-google-modes",
    "rsonpath-rs-google-modes",
    "serde_json_path-rs-google-modes",
    "jsonpath-rust-rs-google-modes",
  ],
  "ours-rs-google-any-modes": [
    "sonic-rs-rs-google-any-modes",
    "serde_json-rs-google-any-modes",
    "simd-json-rs-google-any-modes",
    "yyjson-rs-google-any-modes",
    "simdjson-rs-google-any-modes",
    "jiter-rs-google-any-modes",
    "struson-rs-google-any-modes",
    "rsonpath-rs-google-any-modes",
    "serde_json_path-rs-google-any-modes",
    "jsonpath-rust-rs-google-any-modes",
  ],
  "ours-rs-walmart-names": [
    "sonic-rs-rs-walmart-names",
    "serde_json-rs-walmart-names",
    "simd-json-rs-walmart-names",
    "yyjson-rs-walmart-names",
    "simdjson-rs-walmart-names",
    "jiter-rs-walmart-names",
    "struson-rs-walmart-names",
    "rsonpath-rs-walmart-names",
    "serde_json_path-rs-walmart-names",
    "jsonpath-rust-rs-walmart-names",
  ],
  "ours-rs-walmart-stock": [
    "sonic-rs-rs-walmart-stock",
    "serde_json-rs-walmart-stock",
    "simd-json-rs-walmart-stock",
    "yyjson-rs-walmart-stock",
    "simdjson-rs-walmart-stock",
    "jiter-rs-walmart-stock",
    "struson-rs-walmart-stock",
    "rsonpath-rs-walmart-stock",
    "serde_json_path-rs-walmart-stock",
    "jsonpath-rust-rs-walmart-stock",
  ],
  "ours-serde-value": [
    "serde_json-serde-value",
    "sonic-rs-serde-value",
    "simd-json-serde-value",
    "jiter-serde-value",
    "struson-serde-value",
  ],
  "ours-typed-struct": [
    "sonic-rs-typed-struct",
    "simd-json-typed-struct",
    "serde_json-typed-struct",
    "struson-typed-struct",
    "jiter-typed-struct",
  ],
  "ours-unbounded": PARSES,
  "ours-opt-locations": PARSES,
  "ours-opt-resolve": PARSES,
  "ours-opt-drop-dangerous": PARSES,
  "ours-opt-object-only": PARSES,
  "ours-opt-diagnostics": PARSES,
  // A cooperative parse does the same job in budgets; a rival without budgets parses at once.
  "ours-stepped": PARSES,
  // Skip and prose jobs: a caller without skip parses the whole tree; one without span search
  // hands the prose to a recovering parser.
  "ours-skip-frequent": [...PARSES, ...jq("skip-frequent")],
  "ours-skip-subtree": [...PARSES, ...jq("skip-subtree")],
  "ours-span": PARSES,
  // Typed rivals: straight into the type (refuse damage, dropped there as strict), or repair the
  // text then fill the type (what a caller without typed recovery does).
  "ours-typed-reply": [
    "jiter-typed-reply",
    "simd-json-typed-reply",
    "struson-typed-reply",
    "serde_json-typed-reply",
    "sonic-rs-typed-reply",
    "jsonrepair-rs-typed-reply",
    "llm_json-typed-reply",
  ],
  "ours-malformed": ["sonic-rs-malformed", "jsonrepair-rs-malformed"],
  "ours-exact": ["struson-exact", "sonic-rs-exact"],
  "ours-utf16": [
    "serde_json-utf16",
    "simd-json-utf16",
    "jiter-utf16",
    "struson-utf16",
    "sonic-rs-utf16",
  ],
  "ours-nested": [
    "sonic-rs-nested",
    "simd-json-nested",
    "jiter-nested",
    "struson-nested",
    "serde_json-nested",
  ],
  "ours-reader": [
    "sonic-rs-reader",
    "simd-json-reader",
    "jiter-reader",
    "struson-reader",
    "serde_json-reader",
    "serde_json-many",
  ],
  "ours-select-records": [
    "sonic-rs-select-records",
    "simd-json-select-records",
    "jiter-select-records",
    "struson-select-records",
    "serde_json-select-records",
  ],
  // CV1: a typed partial per delta; the rival re-deserialises the buffer into a partial type.
  // Untyped reparses and token-event parsers are no reference here: they show no schema, so they
  // answer another question; the floor (`floors.ts`), not they, bounds this row from below.
  "ours-schema-view": ["deser-incomplete-typed-reparse"],
  "ours-schema-change": ["deser-incomplete-typed-reparse"],
  "ours-value-prefix": [
    "sonic-rs-value-prefix",
    "yyjson-value-prefix",
    "simdjson-value-prefix",
    "serde_json-value-prefix",
    "simd-json-value-prefix",
    "jiter-value-prefix",
    "struson-value-prefix",
    ...jq("value-prefix"),
    "serde_json_path-value-prefix",
    "jsonpath-rust-value-prefix",
  ],
  "ours-value-equals": [
    "sonic-rs-value-equals",
    "yyjson-value-equals",
    "simdjson-value-equals",
    "serde_json-value-equals",
    "simd-json-value-equals",
    "jiter-value-equals",
    "struson-value-equals",
    ...jq("value-equals"),
    "serde_json_path-value-equals",
    "jsonpath-rust-value-equals",
  ],
  "ours-occurrences": [
    "sonic-rs-occurrences",
    "yyjson-occurrences",
    "simdjson-occurrences",
    "serde_json-occurrences",
    "simd-json-occurrences",
    "jiter-occurrences",
    "struson-occurrences",
    "serde_json_path-occurrences",
    "rsonpath-search-frequent",
  ],
  "ours-key-prefix": [
    ...jq("key-prefix"),
    "sonic-rs-key-prefix",
    "yyjson-key-prefix",
    "simdjson-key-prefix",
    "serde_json-key-prefix",
    "simd-json-key-prefix",
    "jiter-key-prefix",
    "struson-key-prefix",
  ],
  "ours-key-wide": [
    ...jq("key-wide"),
    "sonic-rs-key-wide",
    "yyjson-key-wide",
    "simdjson-key-wide",
    "serde_json-key-wide",
    "simd-json-key-wide",
    "jiter-key-wide",
    "struson-key-wide",
  ],
  get: [
    "sonic-rs-get",
    "serde_json-get",
    "simd-json-get",
    "jiter-get",
    "struson-get",
    "yyjson-get",
    "simdjson-get",
  ],
  "get-stop": [
    "sonic-rs-get-stop",
    "serde_json-get-stop",
    "simd-json-get-stop",
    "jiter-get-stop",
    "struson-get-stop",
    "yyjson-get-stop",
    "simdjson-get-stop",
  ],
  "ours-shape": [
    "sonic-rs-shape",
    "yyjson-shape",
    "simdjson-shape",
    "serde_json-shape",
    "simd-json-shape",
    "jiter-shape",
    "struson-shape",
    ...jq("shape"),
  ],
  "ours-record-shape": [
    "sonic-rs-record-shape",
    "serde_json-record-shape",
    "simd-json-record-shape",
    "jiter-record-shape",
    "struson-record-shape",
  ],
  "ours-shape-records": [
    "sonic-rs-shape-records",
    "serde_json-shape-records",
    "simd-json-shape-records",
    "jiter-shape-records",
    "struson-shape-records",
  ],
  // Finished values per root. A reparse per delta delivers a partial value, another output kind.
  "ours-stream": VALUES,
  "ours-text-stream": VALUES,
  "ours-view": STREAMS,
  "ours-read-view": STREAMS,
  "ours-change-view": STREAMS,
  "ours-open-view": STREAMS,
  // No rival delivers fragments or selects while streaming (a reparse per delta delivers a whole
  // partial value, another output kind): these rows are judged by their floor alone.
  "ours-fragments": [],
  "ours-selected-stream": [],
  "ours-typed": [
    "struson-typed",
    "sonic-rs-typed",
    "simd-json-typed",
    "serde_json-typed",
    "jiter-typed",
  ],
  "ours-typed-recover": ["jsonrepair-rs-typed", "llm_json-typed"],
  // T1 keeps the tree: a typed fill straight from bytes builds none and is no reference here.
  "ours-typed-tree": [
    "simd-json-typed-tree",
    "struson-typed-tree",
    "sonic-rs-typed-tree",
    "serde_json-typed-tree",
  ],
  "ours-many": [
    "jiter-many",
    "struson-many",
    "sonic-rs-many",
    "simd-json-many",
    "serde_json-many",
    "simdjson-many",
    "yyjson-many",
  ],
  "ours-merge": ["sonic-rs-merge", "simd-json-merge", "struson-merge", "serde_json-merge"],
  "ours-write": ["struson-write", "sonic-rs-write", "simd-json-write", "serde_json-write"],
  "ours-write-pretty-only": [
    "struson-write-pretty-only",
    "sonic-rs-write-pretty-only",
    "simd-json-write-pretty-only",
    "serde_json-write-pretty-only",
    "yyjson-write-pretty-only",
  ],
  ...Object.fromEntries(
    ["read", "push", "clone", "change", "build", "look-up", "items", "members"].map((job) => [
      `ours-edit-${job}`,
      ["sonic-rs", "serde_json", "simd-json"].map((crate) => `${crate}-edit-${job}`),
    ]),
  ),
  "ours-write-sorted": [
    "sonic-rs-write-sorted",
    "serde_json-write-sorted",
    "simd-json-write-sorted",
    "struson-write-sorted",
  ],
  "ours-write-only": [
    "struson-write-only",
    "sonic-rs-write-only",
    "simd-json-write-only",
    "yyjson-write-only",
    "simdjson-write-only",
    "serde_json-write-only",
  ],
  "ours-repair": ["jsonrepair-rs", "llm_json-repair"],
  "ours-reported": RECOVERS,
  "ours-sel-opt-locations": [
    "sonic-rs-path-each",
    "yyjson-path-each",
    "simdjson-path-each",
    "serde_json-path-each",
    "simd-json-path-each",
    "jiter-path-each",
    "struson-path-each",
    ...jq("path-each"),
    "rsonpath-path-each",
    "serde_json_path-path-each",
    "jsonpath-rust-path-each",
  ],
  "ours-sel-opt-resolve": [
    "sonic-rs-path-each",
    "yyjson-path-each",
    "simdjson-path-each",
    "serde_json-path-each",
    "simd-json-path-each",
    "jiter-path-each",
    "struson-path-each",
    ...jq("path-each"),
    "rsonpath-path-each",
    "serde_json_path-path-each",
    "jsonpath-rust-path-each",
  ],
  "ours-sel-opt-drop-dangerous": [
    "sonic-rs-path-each",
    "yyjson-path-each",
    "simdjson-path-each",
    "serde_json-path-each",
    "simd-json-path-each",
    "jiter-path-each",
    "struson-path-each",
    ...jq("path-each"),
    "rsonpath-path-each",
    "serde_json_path-path-each",
    "jsonpath-rust-path-each",
  ],
  "ours-sel-opt-diagnostics": [
    "sonic-rs-path-each",
    "yyjson-path-each",
    "simdjson-path-each",
    "serde_json-path-each",
    "simd-json-path-each",
    "jiter-path-each",
    "struson-path-each",
    ...jq("path-each"),
    "rsonpath-path-each",
    "serde_json_path-path-each",
    "jsonpath-rust-path-each",
  ],
  "ours-path-each": [
    "sonic-rs-path-each",
    "yyjson-path-each",
    "simdjson-path-each",
    "serde_json-path-each",
    "simd-json-path-each",
    "jiter-path-each",
    "struson-path-each",
    ...jq("path-each"),
    "rsonpath-path-each",
    "serde_json_path-path-each",
    "jsonpath-rust-path-each",
  ],
  "ours-path-index": [
    "sonic-rs-path-index",
    "yyjson-path-index",
    "simdjson-path-index",
    "serde_json-path-index",
    "simd-json-path-index",
    "jiter-path-index",
    "struson-path-index",
    ...jq("path-index"),
    "rsonpath-path-index",
    "serde_json_path-path-index",
    "jsonpath-rust-path-index",
  ],
  "ours-search-frequent": [
    "sonic-rs-search-frequent",
    "yyjson-search-frequent",
    "simdjson-search-frequent",
    "serde_json-search-frequent",
    "simd-json-search-frequent",
    "jiter-search-frequent",
    "struson-search-frequent",
    ...jq("search-frequent"),
    "rsonpath-search-frequent",
    "serde_json_path-search-frequent",
    "jsonpath-rust-search-frequent",
  ],
  "ours-search-rare": [
    "sonic-rs-search-rare",
    "yyjson-search-rare",
    "simdjson-search-rare",
    "serde_json-search-rare",
    "simd-json-search-rare",
    "jiter-search-rare",
    "struson-search-rare",
    ...jq("search-rare"),
    "rsonpath-search-rare",
    "serde_json_path-search-rare",
    "jsonpath-rust-search-rare",
  ],
};
// `-text` twins: every candidate rival, each writing every match as text (`TEXT_SUBJECTS`). A
// lazy answer (a lazy value, a span, a count) and a materialized one (built values) NEVER share a
// row (maintainer ruling): the base row keeps only rivals delivering the same kind as ours, and
// every competitor meets on the twin, where all write the same text.
const LAZY_RIVAL = /^(?:rsonpath|succinctly)-|^sonic-rs-get(?:-stop)?$/u;
const LAZY_OURS = new Set(["get-stop"]);
for (const base of TEXT_SUBJECTS) {
  const rivals = RIVALS[base];
  if (rivals === undefined) continue;
  RIVALS[`${base}-text`] = rivals.map((rival) => `${rival}-text`);
  RIVALS[base] = rivals.filter((rival) => LAZY_RIVAL.test(rival) === LAZY_OURS.has(base));
}
// A variant row, `<subject>+<variant>:<case>`, runs `<subject>` in a bench build with the cargo
// feature `feat-<variant>` (bench `Cargo.toml`), and its rivals run in that same build. Why a build
// per variant: Cargo unifies features, so a rival's optional feature (sonic-rs `utf8_lossy`) turned
// on in the shared build would change every other row of that crate.
// Subjects, rivals, kinds and floors are those of the plain subject: `plain` strips the variant.
// Rivals that do a row's job only inside one variant build (its feature changes what they return),
// added to that variant's rows of the subject: serde_json and sonic-rs keep numbers exact only with
// `arbitrary_precision`, so they judge exact numbers there and nowhere else.
const VARIANT_RIVALS: Record<string, Record<string, string[]>> = {
  "arbitrary-precision": {
    "ours-exact": ["serde_json-exact-ap", "sonic-rs-exact-ap"],
  },
};
const LAZY_NUMBER_SUBJECTS = new Set(["ours"]);
const RAW_NUMBER_RIVALS = new Set([
  "sonic-rs-rawnumber",
  "yyjson-rawnumber",
  "yyjson-fast-rawnumber",
]);
const rivalsOf = (spec: string) => {
  const variant = buildVariant(spec);
  const [subject = "", rest = ""] = jobSubject(plain(spec)).split(/:(.*)/su);
  const strict = new Set(PARSES.filter((rival) => !RECOVERS.includes(rival)));
  const kase = rest.split("@")[0] ?? "";
  const damaged = DAMAGED.has(kase) || kase.startsWith("damage-");
  // Number delivery is part of the row (CV-number-delivery): `ours` keeps numbers as text until
  // read, so on clean input only a rival keeping them as text judges it; the converting parsers
  // judge the converting row, `ours-converted`.
  const lazyNumbers = LAZY_NUMBER_SUBJECTS.has(subject) && !damaged;
  // A JSON5 parser (`json5`: serde_json5) reads the JSON5 suite whole, so it judges the plain
  // parse there beside the recovering rivals; on the cases JSON5 rejects it refuses and is dropped.
  const dialect = subject === "ours" && kase.startsWith("file/json5-") ? ["json5"] : [];
  // A Cargo variant also builds callers whose settings did not change. Raw and
  // converted lossy reads need different sonic-rs entry points even though both
  // replace bad bytes.
  if (variant === "utf8-lossy") {
    const peers = (RIVALS[subject] ?? []).filter(
      (name) => name === (lazyNumbers ? "sonic-rs-rawnumber" : "sonic-rs"),
    );
    if (peers.length === 0)
      throw new Error(`No matching settings for ${spec}. Check the timed entry points.`);
    return peers.map((name) => `${name}+${variant}:${rest}`);
  }
  return [...(RIVALS[subject] ?? []), ...(VARIANT_RIVALS[variant]?.[subject] ?? []), ...dialect]
    .filter((rival) => !(damaged && strict.has(rival)))
    .filter((rival) => !(lazyNumbers && strict.has(rival) && !RAW_NUMBER_RIVALS.has(rival)))
    .map((rival) => `${rival}${variant === "" ? "" : `+${variant}`}:${rest}`);
};
// What each rival subject hands its caller (`floors.ts` `Output`). A rival listed for a row whose
// job delivers another kind, or a rival with no kind here, stops the run: a cross-kind figure is
// neither the row's target nor its bound (`bench/AGENTS.md` apples-to-apples rule).
const RIVAL_OUTPUT: Record<string, Output> = {
  ...Object.fromEntries([...PARSES, ...RECOVERS, "json5"].map((rival) => [rival, "tree"])),
  ...Object.fromEntries(STREAMS.map((rival) => [rival, "partial"])),
  "jsonmodem-stream": "values",
  "deser-incomplete-typed-reparse": "typed-partial",
  "jsonrepair-rs": "text",
  "llm_json-repair": "text",
  "tinyjson-walked": "values",
  "sonic-rs-write": "text",
  "serde_json-exact-ap": "tree",
  "sonic-rs-exact-ap": "tree",
  "simd-json-write": "text",
  "sonic-rs-write-only": "text",
  "simd-json-write-only": "text",
  "yyjson-write-only": "text",
  "yyjson-write-pretty-only": "text",
  "sonic-rs-write-pretty-only": "text",
  "simd-json-write-pretty-only": "text",
  "serde_json-write-pretty-only": "text",
  "struson-write-pretty-only": "text",
  "simdjson-write-only": "text",
  "serde_json-write-only": "text",
  "serde_json-write": "text",
  "sonic-rs-typed": "typed",
  "serde_json-typed": "typed",
  "simd-json-typed": "typed",
  "sonic-rs-typed-tree": "typed",
  "sonic-rs-typed-struct": "typed",
  "simd-json-typed-struct": "typed",
  "serde_json-typed-struct": "typed",
  "struson-typed-struct": "typed",
  "serde_json-typed-tree": "typed",
  "jsonrepair-rs-typed": "typed",
  "llm_json-typed": "typed",
  "serde_json-typed-reply": "typed",
  "sonic-rs-typed-reply": "typed",
  "jsonrepair-rs-typed-reply": "typed",
  "llm_json-typed-reply": "typed",
  "serde_json-many": "values",
  "sonic-rs-many": "values",
  "simd-json-many": "values",
  "serde_json-reader": "values",
  "serde_json-merge": "tree",
  "serde_json-nested": "tree",
  "sonic-rs-utf16": "tree",
  "sonic-rs-exact": "tree",
  "sonic-rs-malformed": "tree",
  "jsonrepair-rs-malformed": "tree",
  // A jq `del(..)` program returns the input minus the skipped part: a tree, as ours does.
  ...Object.fromEntries(
    [...jq("skip-frequent"), ...jq("skip-subtree")].map((rival) => [rival, "tree"]),
  ),
};
// Every other rival named here answers a selection (`jq` programs, JSONPath engines, sonic-rs
// lazy reads): matches. Listed by pattern, so a new non-selection rival fails below until declared.
const SELECTION =
  /^(?:jaq|qj|succinctly|rsonpath|serde_json_path|jsonpath-rust)-|^sonic-rs-(?:get|key|shape)|^serde_json-select-records$/u;
// A rival crate's subject named `<crate>-<job>` (`rival-matrix.ts`) does that job, so it answers
// what our subject for the job answers; derived, so a new crate subject needs no table entry.
const crateJob = (rival: string): string | undefined => {
  const crate = [...CRATES, ...NATIVE_CRATES].find((name) => rival.startsWith(`${name}-`));
  if (crate === undefined) return undefined;
  const job = rival.slice(crate.length + 1);
  return ["get", "get-stop", "get-text", "get-stop-text"].includes(job) ? job : `ours-${job}`;
};
const rivalOutput = (rival: string): Output | undefined => {
  const job = crateJob(rival);
  return (
    RIVAL_OUTPUT[rival] ??
    (SELECTION.test(rival) ? "matches" : job === undefined ? undefined : outputOf(`${job}:`))
  );
};
const unjudged = uncovered(RIVALS);
const mismatched = Object.entries(RIVALS).flatMap(([subject, rivals]) => {
  const kind = outputOf(`${subject}:`);
  return rivals
    .filter((rival) => kind === undefined || rivalOutput(rival) !== kind)
    .map(
      (rival) =>
        `${subject} (${kind ?? "no kind"}) lists ${rival} (${rivalOutput(rival) ?? "no kind"})`,
    );
});
if (mismatched.length > 0) {
  console.error(`output kind mismatch:\n  ${mismatched.join("\n  ")}`);
  process.exit(1);
}

for (const spec of [...ROWS, ...EXTENDED]) {
  const subject = subjectOf(spec);
  if (originOf(subject) && (RIVALS[jobSubject(subject)]?.length ?? 0) === 0)
    throw new Error(
      `Missing peer schedule for ${spec}. Declare rivals on the shared job ${jobSubject(subject)}.`,
    );
}
if (unjudged.length > 0) {
  console.error(
    `insn: FAILED, ${unjudged.length} rival crate and job pairs have neither a subject nor a reason (rival-matrix.ts). A rival crate is judged on every job it can do, because a lead on a row it was never listed on stays hidden (sonic-rs led many:roots/512 3.18x unseen). For each pair: build the subject (jobs.rs, parse then walk its tree as its callers do), list it in RIVALS, declare its output kind, and count the row; or, only when the crate lacks the capability for that exact input and delivery, add the job to a CANNOT group in rival-matrix.ts with the capability it lacks. "Slow" or "not worth it" is never a reason.\n  ${unjudged.join("\n  ")}`,
  );
  process.exit(1);
}

const args = process.argv.slice(2);
// A call for usage prints this file's header and runs nothing: unknown `--` flags are otherwise
// dropped, and with no row named the run counts every row for many minutes.
if (args.some((arg) => arg === "--help" || arg === "-h" || arg === "help")) {
  const source = await Bun.file(import.meta.path).text();
  const lines = source.split("\n");
  const end = lines.findIndex((line) => !line.startsWith("//"));
  const header = lines.slice(0, end === -1 ? lines.length : end);
  console.log(header.map((line) => line.replace(/^\/\/ ?/u, "")).join("\n"));
  process.exit(0);
}
const { resume, readOnly, revision } = observationMode(args, pinned);
// Compare the normal bench to the same tree with the manifest's additional route bundle.
// This isolates build differences. Only the mixed subject interleaves calls, and its total
// can hide a regression on one of the individual routes.
const coexist = args.includes("--coexist");
// `--lean`: A is the main bench build, B the crate with its default features
// only (`rust/bench/lean`, the build a one-route caller ships), on the core routes over the same case
// files (dumped by the main bench). B/A below 1 is what the main bench's extra features cost a route
// that does not use them. The lean consumer accepts fixed byte counts only.
const lean = args.includes("--lean");
const LEAN_ROWS = [
  ...each(["ours", "ours-repair"], ["ladder/65536", "transcript/32768", "dirty/32768"]),
  ...each(["ours-stream", "ours-view"], ["ladder/65536@4096", "transcript/32768@4096"]),
];
const extended = args.includes("--extended");
const suites = { main: ROWS, extended: EXTENDED, lean: LEAN_ROWS };
for (const declarations of Object.values(suites)) {
  const repeats = declarations.filter((spec, i) => declarations.indexOf(spec) !== i);
  if (repeats.length > 0)
    throw new Error("Declare each benchmark once. Repeated rows: " + repeats.join(", "));
}
const compared = [...ROWS, ...EXTENDED];
const requireBuild = await checkSchedule(compared, RIVALS);
// Export the same field even when no adapter delivered a replay or a counter.
const comparisonField = () => ({
  declarations: suites,
  candidates: Object.fromEntries(compared.map((spec) => [spec, rivalsOf(spec)])),
});
// Report declared jobs without acquiring fixtures, compiling subjects or starting counters.
if (args.includes("--jobs") || args.includes("--field")) {
  const field = comparisonField();
  console.log(JSON.stringify(args.includes("--field") ? field : instructionJobs(field)));
  process.exit(0);
}
// Rows carry `:` (`subject:case`) and refs here never do, so rows given space-separated are
// gathered too instead of the second one being read as the base ref (git then fails with a stack
// trace that names no cause).
const positional = args.filter((a) => !a.startsWith("--"));
// Each row sets `PJR_BENCH_CHUNK` from its own `@<chunk>`, so an exported variable was silently
// overwritten (4096) and a token-feed run measured big chunks: a named row without `@` takes the
// exported delivery, and its printed name carries it.
const exportedChunk = process.env.PJR_BENCH_CHUNK ?? "";
// A bare subject name (`ours-view`) means every row of that subject, never a base ref: git would
// fail on it with a stack trace naming no cause.
const subjects = new Set([...ROWS, ...EXTENDED].map((row) => row.split(":")[0] ?? row));
const rowArgs = positional
  .flatMap((a) =>
    subjects.has(a) ? [...ROWS, ...EXTENDED].filter((row) => row.startsWith(`${a}:`)) : [a],
  )
  .filter((a) => a.includes(":"))
  .flatMap((a) => a.split(","))
  .map((row) => (exportedChunk && !row.includes("@") ? `${row}@${exportedChunk}` : row));
// A named row is checked here, before any build: a mistyped case (`twitter/65536` for
// `file/twitter`) was found only after both sides built, and the whole run counted nothing.
// A case passes when some declared row uses it, or it sizes a family a declared row sizes
// (`ladder/2048`), or it reads a real input (`real/...`).
{
  const declared = [...ROWS, ...EXTENDED];
  const cases = new Set(declared.map((row) => (row.split(":")[1] ?? "").split("@")[0] ?? ""));
  const families = new Set(
    [...cases].filter((c) => /\/\d+$/u.test(c)).map((c) => c.replace(/\/\d+$/u, "")),
  );
  const bad = rowArgs.filter((row) => {
    const [subject = "", rest = ""] = row.split(":");
    const kase = rest.split("@")[0] ?? "";
    const known =
      cases.has(kase) ||
      kase.startsWith("real/") ||
      (/\/\d+$/u.test(kase) && families.has(kase.replace(/\/\d+$/u, "")));
    return !subjects.has(subject) || !known;
  });
  if (bad.length > 0) {
    console.error(
      `insn.ts: unknown subject or case, nothing built: ${bad.join(", ")}. Take names from the \`ROWS\` list in rust/bench/insn.ts (a case such as \`file/twitter\`, \`ladder/65536\`).`,
    );
    process.exit(2);
  }
}
const refArgs = positional.filter((a) => !a.includes(":") && a !== "all" && !subjects.has(a));
if (resume !== undefined && (refArgs.length !== 1 || args.includes("--abs"))) {
  console.error(
    "insn: use --resume=<end> <base> with both revisions from the original comparison.",
  );
  process.exit(2);
}
const absolute =
  args.includes("--abs") ||
  args.includes("--check") ||
  (readOnly && refArgs.length === 0 && !coexist);
if (refArgs.length > 1) {
  console.error(
    `insn.ts: one base ref at most, got ${refArgs.join(", ")}. Usage: bun rust/bench/insn.ts [all | <subject>:<case>[@<chunk>] ...] [base-ref] [--abs] [--extended]`,
  );
  process.exit(2);
}
const repo = (await $`git rev-parse --show-toplevel`.text()).trim();
// What the run builds: a fingerprint of these files guards a live-tree run (below).
// What the measured binaries are built from, as git pathspecs: the crates, the bench, the manifests
// and the toolchain pin, without guides and plans (`*.md`) or the bench's own scripts (`bench/*.ts`). One list keys the dirty check, the
// default base and every cached count, so a doc or plan edit never voids a count or forces a rebuild.
const scores = "rust/bench/best.json";
const inputs = [
  "rust/crates",
  "rust/bench",
  "rust/Cargo.lock",
  "rust/Cargo.toml",
  "rust/rust-toolchain.toml",
  ":(exclude,glob)rust/**/*.md",
  ":(exclude,glob)rust/bench/*.ts",
  // The best counts this tool writes build nothing. As an input, a run that lowered them left the
  // tree dirty, so the next run without a base ref took HEAD against an unchanged tree: an A/A
  // comparison printing B/A 1.000 for a real change.
  `:(exclude)${scores}`,
];
// Committed inputs are built from a HEAD copy in scratch, so a run of half an hour leaves the tree
// free (edits during it touch nothing it reads). Uncommitted inputs are the change being judged, so
// they are built in place and guarded by the fingerprint check at the end.
const snapshot =
  !lean &&
  (Boolean(revision) ||
    (await $`git -C ${repo} status --porcelain -- ${inputs}`.text()).trim() === "");
// With every input committed, HEAD holds the change, so a HEAD base would compare the change with
// itself (every B/A 1.000 and noise in WORSE). The default base is then the parent of the newest
// commit that changed an input; a change spread over several commits passes its own base ref.
const lastChange =
  snapshot && !absolute && refArgs.length === 0
    ? (await $`git -C ${repo} log -1 --format=%H -- ${inputs}`.text()).trim()
    : "";
// A failed run covers the measured range but cannot become the new automatic baseline.
// An explicit base can start another batch once the previous findings have owners.
const fullCount = fullComparison(snapshot, rowArgs, args);
const previous = fullCount ? lastComparison() : undefined;
const owedBase = previous?.status === "pass" ? previous.at : (previous?.base ?? "");
if (fullCount && refArgs[0] === undefined && owedBase === "") {
  console.error(
    "insn.ts: no reliable comparison base. Run `bun rust/bench/insn.ts <commit>` with the commit before the entire batch. Find it with `git log --oneline -- rust/crates rust/Cargo.toml`. A single revision record cannot prove both sides ran.",
  );
  process.exit(2);
}
const requestedBase = refArgs[0] ?? (owedBase || (snapshot ? `${lastChange}~1` : "HEAD"));
// Pin symbolic refs before a long run. A later HEAD must not change the recorded range.
const base = absolute
  ? requestedBase
  : (await $`git -C ${repo} rev-parse --verify ${requestedBase + "^{commit}"}`.text()).trim();
// Resolve once so a concurrent change to HEAD cannot separate the
// measured revision from the revision credited with its results.
const judged = snapshot
  ? (
      await $`git -C ${repo} rev-parse --verify --end-of-options ${(revision ?? "HEAD") + "^{commit}"}`.text()
    ).trim()
  : "";
if (readOnly)
  console.error(
    `insn: cached observations only for ${judged.slice(0, 12) || "uncommitted inputs"}. No new coverage or history writes.`,
  );
if (resume !== undefined)
  console.error(
    `insn: resuming ${base.slice(0, 10)}..${judged.slice(0, 10)}. Only missing observations will be measured. No new coverage or history writes.`,
  );
const fill =
  revision !== undefined && !absolute && !coexist
    ? `Replace --cached=${revision} with --resume=${revision} to fill gaps on this range.`
    : "Measure the matching inputs without --cached. Keep the same rows and revisions.";
// Printed at launch so the caller knows whether edits during the run void it: an agent once stopped
// a snapshot run it believed voided by tree edits it never reads.
console.error(
  snapshot && !coexist
    ? readOnly
      ? "insn.ts: cached snapshot. No build or count."
      : "insn.ts: committed snapshot. You may edit files. Wait for exit before builds, tests, commits or other counts. Inspect partial results with --cached."
    : "insn.ts: live inputs. Keep the crates, bench and manifests fixed until exit.",
);
if (snapshot && !absolute && !coexist && refArgs[0] === undefined)
  console.error(
    owedBase === ""
      ? `insn.ts: inputs committed; A = ${lastChange.slice(0, 10)}~1, the commit before the newest input change (pass a base ref when the change spans more commits)`
      : `insn.ts: A = ${owedBase.slice(0, 10)} from the last comparison (${previous?.status}). Pass the original base when continuing a batch.`,
  );
// Lean and coexist intentionally compare builds of one revision.
const [nowRuns, baseRuns] = await Promise.all([
  lean
    ? Bun.file(import.meta.dir + "/lean/src/main.rs")
        .text()
        .then(leanBindings)
    : bindingsAt(judged),
  absolute || coexist || lean ? undefined : bindingsAt(base),
]);
// Real cases (`PJR_BENCH_REAL`, never committed): a JSONL store gets the
// bulk jobs, a single document the reply jobs and both stream deliveries, so every synthetic model
// of these inputs can be checked against the real thing.
// Each entry is a file or a folder of them, listed concurrently; rows follow in entry order.
const realLists = await Promise.all(
  (process.env.PJR_BENCH_REAL ?? "")
    .split(":")
    .filter((entry) => entry !== "")
    .map((entry) =>
      entry.endsWith(".json") || entry.endsWith(".jsonl")
        ? Promise.resolve([entry.split("/").at(-1) ?? entry])
        : Array.fromAsync(new Bun.Glob("*.{json,jsonl}").scan(entry)),
    ),
);
const REAL: string[] = [];
for (const file of realLists.flat()) {
  const name = `real/${file}`;
  if (file.endsWith(".jsonl"))
    REAL.push(
      ...each(
        ["ours-many", "ours-search-rare", "ours-select-records", "ours-shape-records"],
        [name],
      ),
    );
  else
    REAL.push(
      ...each(["ours", "ours-repair"], [name]),
      ...fed(["ours-view", "ours-stream"], [name]),
    );
}
// A scheduled name is a request, never proof that the selected binary can run it.
const unknown = rowArgs.filter((row) => !nowRuns.has(subjectOf(row)));
if (unknown.length > 0) {
  const near = (name: string) =>
    [...nowRuns.keys()]
      .filter((s) => s.startsWith(name.split("-").slice(0, 2).join("-")))
      .join(", ");
  for (const row of unknown)
    console.error(
      `insn.ts: no subject for ${row}; rows of a similar name: ${near(row.split(":")[0] ?? "") || "none"}`,
    );
  process.exit(2);
}
const specs =
  lean && rowArgs.length === 0
    ? LEAN_ROWS
    : rowArgs.length === 0
      ? [...new Set([...(extended ? [...ROWS, ...EXTENDED] : ROWS), ...REAL])]
      : [...new Set(rowArgs)];
// `--kinds`: for every case, which output kinds have a row and how many same-kind rivals judge
// each. One case read into a tree, a type, text, values or matches is a different job with its
// own floor and its own best rival; a missing cell or a cell with no rival is unjudged work.
if (args.includes("--kinds")) {
  const KINDS: Output[] = [
    "tree",
    "typed",
    "text",
    "values",
    "partial",
    "typed-partial",
    "fragments",
    "matches",
  ];
  const cells = new Map<string, Map<Output, number>>();
  for (const spec of [...ROWS, ...EXTENDED]) {
    const kind = outputOf(spec);
    const kase = (spec.split(":")[1] ?? "").split("@")[0] ?? "";
    if (kind === undefined || kase === "") continue;
    const row = cells.get(kase) ?? new Map<Output, number>();
    row.set(kind, Math.max(row.get(kind) ?? 0, rivalsOf(spec).length));
    cells.set(kase, row);
  }
  console.log(`case`.padEnd(22) + KINDS.map((k) => k.padStart(14)).join(""));
  // oxlint-disable-next-line unicorn/no-array-sort -- a fresh array; toSorted exceeds the compiler library floor.
  for (const [kase, row] of [...cells].sort(([a], [b]) => a.localeCompare(b))) {
    const cell = (k: Output) => (row.has(k) ? `${row.get(k)} rivals` : "-");
    console.log(kase.padEnd(22) + KINDS.map((k) => cell(k).padStart(14)).join(""));
  }
  process.exit(0);
}
// `--check`: everything above (row names, output kinds, the rival matrix, floors) is validated
// without a build; add the build variant each row needs. A row kind committed unrun failed its
// first count three times over (kind, matrix, feature name), each after minutes of building.
if (args.includes("--check")) {
  for (const spec of specs) {
    if (!nowRuns.has(subjectOf(spec)))
      throw new Error(`No profile adapter for ${spec}. Check the selected build's dispatch.`);
    requireBuild(spec);
    if (lean) continue;
    for (const peer of rivalsOf(spec)) {
      if (!nowRuns.has(subjectOf(peer)))
        throw new Error(
          `Missing timed adapter for ${peer} on ${spec}. Register its call in src/main.rs.`,
        );
    }
  }
  console.log(`insn: ${specs.length} rows check`);
  process.exit(0);
}
// Compare the manifests that produced the counts, even when HEAD moved.
// Most comparisons share both files and need no dependency analysis.
const range = snapshot ? [base, judged] : [base];
if (
  !absolute &&
  (
    await $`git -C ${repo} diff --quiet ${range} -- rust/bench/Cargo.toml rust/bench/Cargo.lock`.nothrow()
  ).exitCode !== 0
) {
  // Both sides must build the bench under the same manifest: Cargo unifies features, so a
  // dependency added to rust/bench/Cargo.toml (a kernel crate with `simd`, for a prototype)
  // silently switches the B side's `ours` to another tier while A keeps the default, and every
  // ratio then measures that switch instead of the change. Refuse rather than guess.
  // The manifest is compared parsed, minus `package.default-run`: that key only picks the binary
  // `cargo run` starts and builds nothing different, so a raw diff refused every run after it was added.
  type Manifest = {
    package?: Record<string, unknown>;
    features?: Record<string, string[]>;
    dependencies?: Record<string, { features?: string[] } | string>;
  };
  const buildOf = (parsed: Manifest) => {
    if (parsed.package) delete parsed.package["default-run"];
    // The bench's own `[features]` only name variant builds (`feat-<variant>` rows); the default
    // build never reads them, and a variant renamed with the crate feature it turns on is the change
    // under measurement. Dependencies and their features, which do change what both sides compile,
    // stay compared.
    delete parsed.features;
    return JSON.stringify(parsed);
  };
  const baseToml = await $`git -C ${repo} show ${base}:rust/bench/Cargo.toml`.text();
  const contents = (path: string) =>
    snapshot ? $`git -C ${repo} show ${judged}:${path}`.text() : Bun.file(`${repo}/${path}`).text();
  const liveToml = await contents("rust/bench/Cargo.toml");
  const lockDiff = await $`git -C ${repo} diff ${range} -- rust/bench/Cargo.lock`.text();
  // A dependency the measured crates' own manifests gained or lost in this range (a float writer, a
  // deleted copy's helpers) IS the change under measurement: each side builds its own tree with its
  // own lock. A bench-only difference is a package no crate manifest names, or a rival (or anything
  // below one) that resolves to other versions on the two sides.
  // The pathspec is passed as a value: written literally, Bun's shell expands the glob itself and
  // fails on a range whose manifests it cannot match ("no matches found").
  const manifests = "rust/crates/*/Cargo.toml";
  const crateAdds = await $`git -C ${repo} diff ${range} -- ${manifests}`.text();
  const named = new Set(
    [...crateAdds.matchAll(/^\+\s*([A-Za-z0-9_-]+)\s*=/gmu)].map((match) => match[1]),
  );
  type Locked = { name: string; version: string; source?: string; dependencies?: string[] };
  const resolved = (text: string) => {
    const { package: packages } = Bun.TOML.parse(text) as { package: Locked[] };
    // The lock spells a version out only when two share a name, so spell every one before comparing.
    const spelled = (edge: string) => {
      const [name = "", version] = edge.split(" ");
      return `${name} ${version ?? packages.find((entry) => entry.name === name)?.version}`;
    };
    return new Map(
      packages.map((entry) => [
        `${entry.name} ${entry.version}`,
        {
          ...entry,
          uses: (entry.dependencies ?? [])
            .map((edge) => spelled(edge))
            .toSorted()
            .join("\n"),
        },
      ]),
    );
  };
  const lockBefore = resolved(await $`git -C ${repo} show ${base}:rust/bench/Cargo.lock`.text());
  const lockLive = resolved(await contents("rust/bench/Cargo.lock"));
  // A package the lock gains because a crate the range links in already declares it (the copied
  // sonic-rs crate's own dependencies, present at A but unlinked) is owned by that crate too.
  const paths = snapshot
    ? (await $`git -C ${repo} ls-tree -r --name-only ${judged} -- rust/crates`.text())
        .split("\n")
        .filter((path) => path.endsWith("/Cargo.toml") && path.split("/").length === 4)
    : [...new Bun.Glob(manifests).scanSync(repo)];
  const crateManifests = await Promise.all(
    paths.map(
      async (path) =>
        Bun.TOML.parse(await contents(path)) as {
          dependencies?: Record<string, unknown>;
        },
    ),
  );
  for (const parsed of crateManifests) {
    for (const name of Object.keys(parsed.dependencies ?? {})) named.add(name);
  }
  const lockOwned = [...lockLive].every(([key, entry]) => {
    const old = lockBefore.get(key);
    if (!old) return named.has(entry.name);
    const ourCrate = entry.source === undefined && entry.name !== "rust-prior-art";
    return ourCrate || old.uses === entry.uses;
  });
  const lockOnly = lockOwned ? "" : lockDiff;
  // Turning on a crate feature that this same range ADDS to a crate manifest (a new route behind
  // `sonic`) is the change under measurement too: A's crate has no such feature, so A builds the
  // code that existed. Such names are dropped from the live manifest before comparing; any other
  // manifest difference still refuses.
  const before = Bun.TOML.parse(baseToml) as Manifest;
  const live = Bun.TOML.parse(liveToml) as Manifest;
  const baseFeatures = (() => {
    const dep = before.dependencies?.["partial-json-repair"];
    return typeof dep === "object" ? (dep.features ?? []) : [];
  })();
  const liveDep = live.dependencies?.["partial-json-repair"];
  if (typeof liveDep === "object" && liveDep.features) {
    liveDep.features = liveDep.features.filter(
      (name) => baseFeatures.includes(name) || !named.has(name),
    );
  }
  const manifest =
    buildOf(before) === buildOf(live)
      ? lockOnly
      : (await $`git -C ${repo} diff ${range} -- rust/bench/Cargo.toml`.text()) + lockOnly;
  // A committed dependency difference needs comparable builds. Only an
  // uncommitted prototype could call for undoing a local manifest change.
  const uncommitted =
    !snapshot &&
    (
      await $`git -C ${repo} diff HEAD -- rust/bench/Cargo.toml rust/bench/Cargo.lock`.text()
    ).trim() !== "";
  if (manifest.trim() && !uncommitted) {
    const last = (
      await $`git -C ${repo} log -1 --format=%h ${judged || "HEAD"} -- rust/bench/Cargo.toml rust/bench/Cargo.lock`.text()
    ).trim();
    console.error(
      `insn.ts: the base and ${judged || "HEAD"} build different dependencies. Check ${last}, the last commit changing rust/bench/Cargo.toml or Cargo.lock. Choose a base with matching dependencies that still covers the change.`,
    );
    process.exit(2);
  }
  if (manifest.trim()) {
    console.error(
      `insn.ts: rust/bench/Cargo.toml or Cargo.lock differs from ${base}, so A and B would build different features or dependencies and every ratio would measure that difference:\n${manifest}\nA new dependency for a prototype belongs in a scratch copy of the bench: revert it. Lock entries a cargo command added for an existing optional feature ("--features all") are no prototype: commit Cargo.lock first so both sides share it.`,
    );
    process.exit(2);
  }
}

// Reuse committed measurements only. A relative verdict depends on both builds
// and cannot travel with either observation.
// `spread`: the relative median absolute deviation of a rival's repeated counts.
// `answer`: what one call returned (match count plus one for selection subjects).
// `peak`: the process's peak memory footprint in bytes (`time -l`). The harness and the case are
// the same for ours and every rival on a row, so the difference between two peaks is the subjects'
// own memory; bulk JSONL jobs can be bound by memory, not instructions.
// `miss`: branch mispredicts per call (Apple counters through `pjr-kpc`, `src/kpc.rs`); absent when
// the counters are off or the build predates them, never 0 for "unknown".
type Count = Observation & {
  pairCalls?: number;
  cyc: number;
  miss?: number | undefined;
  peak?: number | undefined;
};
// Only build settings belong in these keys. A caller-supplied source or
// document directory bypasses digest verification and cannot populate history.
const settings = JSON.stringify(
  Object.entries(process.env)
    .filter(([name]) =>
      /^(?:RUSTFLAGS|RUSTC|RUSTUP_TOOLCHAIN|CARGO_(?:ENCODED_RUSTFLAGS|PROFILE_.*|TARGET_.*|BUILD_.*)|CC|CXX|CFLAGS|CXXFLAGS|LDFLAGS|SDKROOT)$/u.test(
        name,
      ),
    )
    // oxlint-disable-next-line unicorn/no-array-sort -- fresh array, toSorted exceeds compiler target
    .sort(([a], [b]) => a.localeCompare(b)),
);
const pins = await Bun.file(`${repo}/rust/bench/bench-files.ts`).text();
const cacheFile = `${process.env.TMPDIR ?? "/tmp"}/pjr-insn-cache`;
// Clock-checked and exact-count loops have different overhead on every call.
type CountKey = `${"snapshot6" | "rival11"}|${string}`;
type Cache = Record<CountKey, Count> &
  Record<`answers|${string}|${CountKey}`, boolean> &
  Record<`absent|${CountKey}`, true> &
  Record<`census|${string}`, Counts> &
  Record<`recovery|${string}`, number | null>;
const treeOf = async (ref: string) =>
  measurementKeys(
    await $`git -C ${repo} ls-tree -rz ${ref} -- ${inputs.filter((p) => !p.startsWith(":"))}`.text(),
    settings,
    pins,
    scores,
  );
// Pin both keys to the revisions we actually extract. Earlier cache entries could describe a
// different build under a moving HEAD, so only reuse counts from this snapshot namespace.
const [current, previousTree] = await Promise.all([
  snapshot && pinned ? treeOf(judged) : undefined,
  absolute || coexist || lean || !pinned ? undefined : treeOf(base),
]);
const keys = {
  A: coexist ? current?.ours : previousTree?.ours,
  B: coexist && current ? `all|${current.ours}` : current?.ours,
};
// A units report measures only the subjects it names: their rows would otherwise pull in their
// rivals, and a reparse rival fed tokens over a large case runs for hours.
const compare = !lean && !args.includes("--units");
const rivalsByRow = new Map(specs.map((spec) => [spec, compare ? rivalsOf(spec) : []]));
const rivals = new Set([...rivalsByRow.values()].flat());
// Real files are identified by basename alone. Their bytes can change independently of the build.
const reproducible = (spec: string) => pinned && !spec.includes(":real/");
const keyOf = (spec: string, side: "A" | "B"): CountKey | undefined => {
  if (!reproducible(spec)) return undefined;
  if (rivals.has(spec)) {
    if (!current) return undefined;
    const build = coexist && !buildVariant(spec) ? "all" : "default";
    return `rival11|${build}|${current.rival}|${spec}`;
  }
  return keys[side] === undefined ? undefined : `snapshot6|${keys[side]}|${spec}`;
};

// A verdict depends on the judge as much as on the build. Without its source in the key, a
// corrected judge would go on reporting the verdict of the old one.
const judge = await (async () => {
  const files = [
    ...new Bun.Glob("scripts/rust/{benchmark-answer,damaged-benchmark,source-*}.ts").scanSync(repo),
    "scripts/corpus/canonical.ts",
    "src/exact-number.ts",
  ].toSorted();
  const hasher = new Bun.CryptoHasher("sha256");
  const bodies = await Promise.all(files.map((file) => Bun.file(`${repo}/${file}`).text()));
  for (const [i, file] of files.entries()) hasher.update(`${file}\0`).update(bodies[i] ?? "");
  return hasher.digest("hex").slice(0, 16);
})();
const verdictKey = (key: CountKey) => `answers|${judge}|${key}` as const;

const scratch = readOnly ? "" : (await $`mktemp -d -t pjr-insn`.text()).trim();
// Builds use STABLE paths. Cargo's shared build-dir is keyed by workspace path, so building from a
// fresh scratch path each run rebuilt everything (about 100 s) and left a build tree of about
// 675 MB per side behind every run. Sources reach the stable trees through `rsync --checksum`
// without time preservation, so only changed files get a new mtime: `git archive` stamps commit
// times, which can be older than the last build, and Cargo would then reuse a stale binary. Two
// fixed sides bound the space. Private scratch would still let a second build
// compete with the first count and corrupt the measurements.
const stable = `${process.env.TMPDIR ?? "/tmp"}/pjr-insn-build`;
const buildLock = `${stable}/lock`;
const ownsStable = (() => {
  if (readOnly) return false;
  mkdirSync(stable, { recursive: true });
  for (let attempt = 0; attempt < 2; attempt++) {
    try {
      mkdirSync(buildLock);
      writeFileSync(`${buildLock}/pid`, String(process.pid));
      return true;
    } catch {
      const holder = Number(readFileSync(`${buildLock}/pid`, { encoding: "utf8", flag: "a+" }));
      try {
        process.kill(holder, 0);
        return false;
      } catch {
        // The holder is gone (a killed run never reaches `finally`): take the lock over.
        rmSync(buildLock, { recursive: true });
      }
    }
  }
  return false;
})();
const home = stable;
// Scratch and the build lock go on EVERY exit: `process.exit` inside the main `try` (the
// `--check` and refusal exits) skips `finally`, which left one scratch tree per such run (130
// found at once). The `exit` event runs synchronously for `process.exit`, a normal end and the
// signal handlers below; a lock left by SIGKILL is taken over by the next run.
// The stable trees live in TMPDIR, which is RAM on this Mac: each release build tree holds about
// 1 GB, and one per side per feature variant (`tA+utf8-lossy`, ...) grew to 14 trees and 16 GB,
// enough to exhaust application memory. Only the two base trees (`tA`, `tB`) stay between runs,
// since nearly every run needs them; a variant tree is rebuilt on the rare run that asks for it.
process.on("exit", () => {
  if (readOnly) return;
  rmSync(scratch, { recursive: true, force: true });
  if (!ownsStable) return;
  for (const entry of readdirSync(stable))
    if (/^t[AB]\+/u.test(entry)) rmSync(`${stable}/${entry}`, { recursive: true, force: true });
  rmSync(buildLock, { recursive: true, force: true });
});
for (const signal of ["SIGINT", "SIGTERM"] as const)
  process.on(signal, () => process.exit(signal === "SIGINT" ? 130 : 143));
if (!readOnly && !ownsStable) {
  console.error(
    "insn: another count holds the build lock. A competing build distorts instruction counts. Use --cached for available results and start new measurements after it exits.",
  );
  process.exit(2);
}
// Every input the run builds from, fingerprinted at start and rechecked before any verdict: an edit
// landing while the run builds or counts makes it measure a mix of two trees (twice in one session),
// and the root rule that checks judge the live tree did not stop it, so the instrument does.
// Content only, never HEAD or the index: a commit of other files (a plan line written during the
// run) changes HEAD, and committing an input moves its bytes from the work tree into the index,
// yet neither changes what the run builds (the first voided a valid run). So it hashes every input file's
// bytes (tracked and untracked; a deleted file reads as absent), a few MB and milliseconds.
const fingerprint = async () => {
  const files = (
    await $`git -C ${repo} ls-files --cached --others --exclude-standard -- ${inputs}`.text()
  )
    .split("\n")
    .filter(Boolean);
  // Read at once, hashed in path order, so the digest does not depend on which read lands first.
  const bodies = await Promise.all(
    files.map(async (file) => {
      const body = Bun.file(`${repo}/${file}`);
      return (await body.exists()) ? body.bytes() : "absent";
    }),
  );
  const hasher = new Bun.CryptoHasher("sha256");
  for (const [i, file] of files.entries()) hasher.update(`${file}\0`).update(bodies[i] ?? "absent");
  return hasher.digest("hex");
};
const startPrint = readOnly || (snapshot && !coexist) ? undefined : await fingerprint();
let cycleWarnings = false;
let buildFailure = "";
// Even an empty cache owes the report its full schedule. Only the
// ordinary comparison path can attach an assessed table.
function exportReport(status: number, costs?: readonly object[]) {
  if (!args.includes("--report")) return;
  console.log(
    JSON.stringify({
      revision: judged,
      status,
      costs,
      ...comparisonField(),
    }),
  );
}

try {
  using cache = observations<Cache>(
    cacheFile,
    readOnly ? "read" : startPrint === undefined ? "snapshot" : "live",
  );
  const added = new Set<string>();
  const deliveries = new Map<string, boolean>();
  // A partial report needs the same answer evidence as a finished run.
  // A counter alone cannot verify the delivered value or its diagnostics.
  const withDelivery = (spec: string, side: "A" | "B", row: Count) => {
    if (row.ok !== true || row.sourceMatch === false) return row;
    const key = lean ? undefined : keyOf(spec, side);
    const live = deliveries.get(`${side}|${spec}`);
    const verdict = live ?? (key === undefined ? undefined : cache.get(verdictKey(key)));
    if (typeof verdict === "boolean") return { ...row, sourceMatch: verdict };
    if (subjectOf(spec) === "ours-reported" && row.sourceMatch === true)
      return { ...row, sourceMatch: undefined };
    return row;
  };
  const jobs: { spec: string; side: "A" | "B" }[] = [
    ...specs.flatMap((spec) =>
      absolute || rivals.has(spec) ? [] : [{ spec, side: "A" as const }],
    ),
    ...Array.from(new Set([...specs, ...rivals]), (spec) => ({ spec, side: "B" as const })),
  ];
  // Branch mispredicts: the counters reset at every boot, so each run
  // switches them on through a sudo rule allowing only the root-owned helper (`-n`: fails instead of
  // prompting), then proves an unprivileged read works. Off or not installed: no `mis` column,
  // with the reason printed, never a guessed zero.
  const kpcHelper = "/usr/local/libexec/pjr-kpc";
  const countersOn =
    !readOnly &&
    (await $`sudo -n ${kpcHelper} enable`.quiet().nothrow()).exitCode === 0 &&
    (await $`${kpcHelper} check`.quiet().nothrow()).exitCode === 0;
  if (!readOnly && !countersOn)
    console.log(
      `insn: no branch-mispredict column: the counters are off or not installed. Install once: copy \`rust/bench/target/release/pjr-kpc\` root-owned to ${kpcHelper} and add one passwordless sudo rule for exactly its \`enable\` and \`disable\` verbs (never a rule naming the build output: any process that can rewrite it would run as root); until then judge a branch-cost premise on the cyc ratio.`,
    );
  const todo = jobs.filter(({ spec, side }) => {
    const key = keyOf(spec, side);
    if (key === undefined) return true;
    const held = cache.get(key);
    if (held?.ok === false && held.answer === 0) return false;
    if (!held && side === "A" && !coexist && cache.get(`absent|${key}`) === true) {
      added.add(spec);
      return false;
    }
    // With the counters on, a cached count without mispredicts is re-measured once, so the column
    // fills in without clearing the cache by hand.
    return (
      held === undefined ||
      (rivals.has(spec) && held.spread === undefined) ||
      (countersOn && held.miss === undefined)
    );
  });
  if (todo.length > 0) {
    const peers = todo.filter(({ spec }) => rivals.has(spec)).length;
    console.error(
      `insn: ${jobs.length - todo.length - added.size}/${jobs.length} counts reusable. Missing ${todo.length - peers} local and ${peers} rival counts. ${added.size} absent from base.`,
    );
    if (readOnly) {
      // List exactly what can be reused without treating a surviving subset
      // as the field. A missing build is different from a refusal.
      const missing = new Set(todo);
      for (const job of jobs) {
        const key = keyOf(job.spec, job.side);
        if (job.side === "A" && added.has(job.spec)) {
          console.log(`A ${job.spec} absent from base`);
          continue;
        }
        const row = key === undefined || missing.has(job) ? undefined : cache.get(key);
        const prefix = `${job.side} ${job.spec}`;
        if (!row) {
          console.log(prefix + " missing");
          continue;
        }
        const evidence = resultOf(job.spec, withDelivery(job.spec, job.side, row));
        console.log(
          `${prefix} ${row.insn > 0 ? row.insn.toFixed(2) + " observed insn/call" : "not timed"}, ${evidence.label}: ${evidence.detail}`,
        );
      }
      console.error(`insn: incomplete cache. ${fill}`);
      exportReport(2);
      process.exit(2);
    }
  }
  const roots: Record<string, string> = {
    A: coexist || lean ? `${repo}/rust` : `${home}/A/rust`,
    B: snapshot ? `${home}/B/rust` : `${repo}/rust`,
  };
  const features = (side: string, variant: string) =>
    variant === ""
      ? coexist && side === "B"
        ? ["--features", "all"]
        : []
      : ["--features", `feat-${variant}`];
  // One target dir per side and variant: a variant build shares nothing with the plain one.
  const target = (side: string, variant: string) =>
    `${home}/t${side}${variant === "" ? "" : `+${variant}`}`;
  // One build per side, on demand: the counts need the sides with uncached jobs, and the census
  // needs its side only when its own cache misses, so a fully cached run builds nothing.
  // The source of a side is extracted once; each variant of it is its own build.
  const extracted = new Map<string, Promise<void>>();
  const extract = (side: string) => {
    const started = extracted.get(side);
    if (started !== undefined) return started;
    const job = (async () => {
      const ref = side === "A" && !coexist && !lean ? base : side === "B" && snapshot ? judged : "";
      if (ref !== "") {
        // Extracted in scratch, then synced by content (stable paths above).
        await $`mkdir -p ${scratch}/x${side} ${home}/${side}/rust`;
        await $`git -C ${repo} archive ${ref} rust | tar -x -C ${scratch}/x${side}`;
        await $`rsync -rlc --delete --exclude target ${scratch}/x${side}/rust/ ${home}/${side}/rust/`;
      }
    })();
    extracted.set(side, job);
    return job;
  };
  const prepared = new Map<string, Promise<void>>();
  let assets: Promise<void> | undefined;
  const acquire = async () => {
    const [files, native] = await Promise.all([
      process.env.BENCH_FILES ?? benchFiles(),
      process.env.PJR_NATIVE_SRC ?? nativeSources(),
    ]);
    process.env.BENCH_FILES = files;
    process.env.PJR_NATIVE_SRC = native;
  };
  const prepare = (side: string, variant = "") => {
    if (readOnly) throw new Error("Missing cached evidence. Omit --cached to measure this build.");
    const key = `${side}|${variant}`;
    const started = prepared.get(key);
    if (started !== undefined) return started;
    const job = Promise.all([extract(side), (assets ??= acquire())]).then(() =>
      buildSide(side, variant),
    );
    prepared.set(key, job);
    return job;
  };
  const buildSide = (side: string, variant: string) =>
    $`bun ${repo}/scripts/rust/cargo.ts build --locked --release --manifest-path ${lean && side === "B" ? `${repo}/rust/bench/lean/Cargo.toml` : `${roots[side]}/bench/Cargo.toml`} --target-dir ${target(side, variant)} ${features(side, variant)}`
      // Each variant gets its own build directory: the user's Cargo config keys `build-dir` by
      // workspace path, which every variant of one side shares, so the parallel builds queued on
      // one directory lock and a full run built its variants one after another.
      .env({ ...process.env, CARGO_BUILD_BUILD_DIR: `${target(side, variant)}/build-dir` })
      .quiet()
      .nothrow()
      .then((build) => {
        // A thrown ShellError ends with Bun's version banner, so `insn.ts … | tail` showed a
        // line with no figure that read like output: print the compiler's error and END with a
        // line naming the failure, so the last line of a failed run always says it failed.
        if (build.exitCode === 0) return;
        buildFailure = `insn: FAILED, build of ${side === "A" ? `base ${base}` : "working tree"} exited ${build.exitCode}; no counts`;
        throw new Error(build.stderr.toString());
      });
  await Promise.all(
    [...new Set(todo.map((job) => `${job.side}|${buildVariant(job.spec)}`))].map((key) => {
      const [side = "", variant = ""] = key.split("|");
      return prepare(side, variant);
    }),
  );
  const cases = `${scratch}/cases`;
  if (lean) await $`${home}/tA/release/rust-prior-art dump:${cases}`.quiet();
  const once = async (spec: string, side: string, ms: number, limit = "", least = false) => {
    const variant = buildVariant(spec);
    // Every run makes sure its own build exists: the up-front builds cover only uncached jobs, and
    // noise repeats may need a previously cached row in a variant that has no fresh jobs.
    // `prepare` is memoized: a build already made or under way costs nothing here.
    await prepare(side, variant);
    const [row = "", chunk = ""] = plain(spec).split("@");
    const env = {
      ...process.env,
      PJR_PROFILE_MS: String(ms),
      PJR_PROFILE_CALLS: limit,
      PJR_BENCH_CHUNK: chunk,
      PJR_BENCH_CASES: cases,
      PJR_LEAST: least ? "1" : undefined,
    };
    const binary = lean && side === "B" ? "rust-lean" : "rust-prior-art";
    const feed = binary === "rust-lean" ? Number(chunk || 4096) : undefined;
    if (feed !== undefined && (!Number.isSafeInteger(feed) || feed <= 0))
      throw new Error(
        `${spec}: use a positive byte count for --lean. Named plans need both full builds.`,
      );
    const delivery = feed === undefined ? [] : [String(feed)];
    const run =
      await $`/usr/bin/time -l ${target(side, variant)}/release/${binary} profile:${row} ${delivery}`
        .env(env)
        .nothrow()
        .quiet();
    const stdout = run.stdout.toString().trim();
    const out = run.stderr.toString();
    // Only the base binary can tell us it predates a row. A crash, unavailable
    // counter or feature mismatch would otherwise erase the comparison.
    if (
      side === "A" &&
      !lean &&
      !coexist &&
      limit === "1" &&
      run.exitCode === 2 &&
      /^unknown (?:subject|case) /mu.test(run.stderr.toString())
    ) {
      added.add(spec);
      // Only a positive reply from this exact base may suppress a future lookup.
      const key = keyOf(spec, side);
      if (key !== undefined) {
        cache.put(`absent|${key}`, true);
        cache.publish();
      }
    }
    // A row the bench cannot run (an unknown case or subject, a crash) prints no result line; say
    // so with the bench's own message. Without this, the first check reading a field of that line
    // reported its own cause (a rival's "missing answer verdict" for a case that does not exist).
    if (!stdout || run.exitCode !== 0)
      throw new Error(
        `${spec}: the ${side === "A" ? `base (${base})` : "working-tree"} bench printed no result (exit ${run.exitCode}): ${
          run.stderr
            .toString()
            .split("\n")
            // `time -l` appends its counters (`  1234  instructions retired`) after the bench's own
            // message; they would bury it.
            .filter((line) => line.trim() !== "" && !/^\s*[\d.]+\s+\S/u.test(line))
            .slice(-3)
            .join(" | ") || "no message"
        }. Check the row's subject and case against \`rust/bench/src/main.rs\` (\`case_doc\`, the subject tables); nothing was measured.`,
      );
    const result = profile(stdout, row, feed);
    if (limit && result.calls !== Number(limit))
      throw new Error(`${spec}: requested ${limit} calls, measured ${result.calls}`);
    // Loop-only counts (`retired` in src/main.rs) when the binary prints them: the whole-process counts
    // of `time -l` include loading the case (open, read, UTF-8 check, page faults), whose run-to-run
    // variance on a huge case with few calls reads as tens of instructions per byte. An
    // older base build prints none and keeps the process counts, whose difference cancels a load that
    // costs the same in both runs, as it does on every case small enough for many calls.
    const retired = result.loopInsn ?? Number(/(\d+)\s+instructions retired/u.exec(out)?.[1]);
    const cycles = result.loopCycles ?? Number(/(\d+)\s+cycles elapsed/u.exec(out)?.[1]);
    const peak = Number(
      /(\d+)\s+peak memory footprint/u.exec(out)?.[1] ??
        /(\d+)\s+maximum resident set size/u.exec(out)?.[1],
    );
    // A recovering rival (`RECOVERS`, or a re-parse stream rival) must carry that verdict:
    // without it a rival returning a fragment as a success is cited as the reference.
    const subject = row.split(":")[0] ?? "";
    if (
      result.recovery === undefined &&
      (RECOVERS.includes(subject) ||
        subject.endsWith("-reparse") ||
        (RIVALS["ours-repair"] ?? []).includes(subject)) &&
      !subject.endsWith("typed-reparse")
    )
      throw new Error(
        `${spec}: recovering rival ${subject} printed no answer verdict ("leaves"), so a fragment it returns as a success would be cited as the reference. Add its arm to \`answer_tree\` in rust/bench/src/jobs.rs (convert its answer to a serde_json value) and its family to \`RECOVERING\` in the same change that adds the rival.`,
      );
    if (!retired || !cycles)
      throw new Error(`${spec} ${side}: missing instruction or cycle count\n${out}`);
    return {
      ...result,
      retired,
      cycles,
      peak: Number.isFinite(peak) && peak > 0 ? peak : undefined,
    };
  };
  const count = async (spec: string, side: string, prior?: number): Promise<Count> => {
    // The least of many short batches: an interruption falls out of it. In one long loop it stays in, and
    // how many there are follows the load of the machine. A build from before that mode answers as a pilot.
    const first = prior === undefined ? await once(spec, side, 60, "", true) : undefined;
    const least = first?.least;
    const pair =
      least === undefined
        ? await exactPair(
            (limit) =>
              limit === undefined && first !== undefined
                ? Promise.resolve(first)
                : once(spec, side, 0, String(limit)),
            prior,
          )
        : undefined;
    const long = pair?.long ?? first;
    if (long === undefined) throw new Error(`${spec} ${side}: nothing was counted`);
    const mispredicts = (run: { mispredicts?: number | undefined } | undefined) => run?.mispredicts;
    const [more, fewer] = [mispredicts(pair?.long), mispredicts(pair?.short)];
    return {
      ok: pair?.ok ?? long.ok,
      insn: pair?.insn ?? least?.insn ?? Number.NaN,
      cyc: pair?.cyc ?? least?.cycles ?? Number.NaN,
      ...(pair && { pairCalls: pair.pairCalls }),
      miss:
        pair === undefined || more === undefined || fewer === undefined
          ? undefined
          : (more - fewer) / pair.calls,
      // A call that never reads its case costs the same whatever the case's size.
      bytes: PER_CALL[plain(spec).replace(/^.*?-(?=edit-|get-)/u, "")] ? undefined : long.bytes,
      adapter: long.adapter,
      peak: long.peak,
      recovery: long.recovery,
      deliveredBy: long.deliveredBy,
      wholeSkip: long.wholeSkip,
      sourceMatch: long.sourceMatch,
      parts: long.parts,
      answer: long.answer,
    };
  };
  const fresh = new Map<string, Count>();
  const RIVAL_REPEATS = 5;
  // At most one count per core: oversubscribed, the retired-instruction count rose with load
  // (ours-malformed:transcript/32768 read 39.3/B in a full run, 37.6/B alone, same binary), so
  // a base cached under one load and a working tree counted under another showed 1-4% rises in
  // rows the change never reached.
  const slots = Math.max(1, navigator.hardwareConcurrency - 1);
  // A memory budget beside the core cap: one count per core over a 2 GB real transcript put
  // several processes on the machine at once, each holding the input plus parse trees several
  // times its size, and the kernel's memory compressor ran out (a watchdog panic rebooted the
  // host). Each count reserves an estimate of its peak (`memoryOf`) and starts only while the
  // reserved total fits 40% of RAM; a count larger than that runs alone.
  const budget = readOnly ? 0 : 0.4 * Number((await $`sysctl -n hw.memsize`.text()).trim());
  const realSizes = new Map(
    (process.env.PJR_BENCH_REAL ?? "")
      .split(":")
      .filter((entry) => entry.endsWith(".json") || entry.endsWith(".jsonl"))
      .map((path) => [path.split("/").at(-1) ?? path, Bun.file(path).size]),
  );
  const caseBytes = (spec: string) => {
    const name = (spec.split(":")[1] ?? "").split("@")[0] ?? "";
    // A part (`#k/n`) costs its whole file: the harness reads the file before slicing it.
    if (name.startsWith("real/"))
      return realSizes.get(name.slice(5).split("#")[0] ?? "") ?? 1 << 30;
    // A published file's real size: its name holds no size, and a 100 MB dataset read as the
    // 1 MiB default would reserve a twentieth of its peak.
    if (name.startsWith("file/")) {
      const size = Bun.file(`${process.env.BENCH_FILES ?? ""}/${name.slice(5)}.json`).size;
      return size > 0 ? size : 1 << 20;
    }
    return Number(/(\d+)$/u.exec(name)?.[1] ?? 1 << 20);
  };
  // Peak per count process: a fixed cost (a process that counts a small case peaks at 466 to 491 MB), the case and its batch (`jobs::copies`, same formula), and
  // what is built from it. A record store holds long texts and few values: up to 19x the case with 16
  // copies. A dense document takes far more, since a tree node costs more than the number it holds:
  // on the 66 MB `file/otfcc` ours peaks at 18x, serde_json at 39x and sonic-rs at 61x, and two rivals
  // keep more than twice that.
  const copiesOf = (bytes: number) =>
    Math.min(16, Math.max(1, Math.floor((8 * 2 ** 20) / (bytes + 1))));
  const memoryOf = (spec: string) => {
    const bytes = caseBytes(spec);
    const store = /:(?:real\/|(?:damage-)?jsonl)/u.test(spec);
    const tree = /^(?:tryparse|jsonpath-rust)-/u.test(spec) ? 144 : 64;
    return 500 * 2 ** 20 + (store ? copiesOf(bytes) + 4 : tree) * bytes;
  };
  const mib = (bytes: number) => `${(bytes / 1048576).toFixed(1)}M`;
  let running = 0;
  let reserved = 0;
  const waiters = new Set<{ memory: number; start: () => void }>();
  const fits = (memory: number) =>
    running === 0 || (running < slots && reserved + memory <= budget);
  const slot = async <T>(work: () => Promise<T>, memory: number) => {
    // Reserve before waking a waiter. Otherwise every completion wakes the whole queue
    // and thousands of jobs compete for the same free core only to suspend again.
    const reserve = (bytes: number) => {
      running += 1;
      reserved += bytes;
    };
    if (fits(memory)) reserve(memory);
    else
      await new Promise<void>((resolve) => {
        waiters.add({ memory, start: resolve });
      });
    try {
      return await work();
    } finally {
      running -= 1;
      reserved -= memory;
      for (const next of waiters) {
        if (!fits(next.memory)) continue;
        waiters.delete(next);
        reserve(next.memory);
        next.start();
        if (running === slots) break;
      }
    }
  };
  // Smoke every subject and case about to be counted with ONE call first, all at once: a subject
  // that crashes or names an unknown case otherwise fails the run only when its count is reached,
  // minutes in, and only the first such failure is reported, so each fix cost another full run.
  // Only pinned builds with a successful count can hit the snapshot cache. Rebuilding every
  // cached base variant just to repeat this call would cost a full build on a warm run.
  const rejected = new Map<string, Count>();
  const smoked = await Promise.all(
    todo.map(({ spec, side }) =>
      slot(
        () =>
          once(spec, side, 1, "1").then(
            (result) => {
              if (!result.ok) {
                const { bytes, recovery, deliveredBy, wholeSkip, sourceMatch, parts, answer, ok } =
                  result;
                rejected.set(`${side}|${spec}`, {
                  adapter: result.adapter,
                  bytes,
                  recovery,
                  deliveredBy,
                  wholeSkip,
                  sourceMatch,
                  parts,
                  answer,
                  ok,
                  insn: 0,
                  cyc: 0,
                  spread: 0,
                });
              }
              return undefined;
            },
            (error: unknown) => (error instanceof Error ? error.message : String(error)),
          ),
        memoryOf(spec),
      ),
    ),
  );
  if (added.size > 0)
    console.log(
      `insn: added since the base, counted on the working tree only (no B/A): ${[...added].join(", ")}`,
    );
  const broken = [
    ...new Set(
      smoked.filter(
        (message, i) =>
          message !== undefined && !(todo[i]?.side === "A" && added.has(todo[i]?.spec ?? "")),
      ),
    ),
  ];
  if (broken.length > 0) {
    console.error(
      `insn: FAILED, ${broken.length} subject and case pairs cannot run one call; nothing was counted. Fix each (the subject in rust/bench/src/jobs.rs or its case in main.rs), then rerun:\n  ${broken.join("\n  ")}`,
    );
    process.exit(1);
  }
  // Reuse the initial count for close comparisons. Repeats share one slot so the reference
  // and either side of a comparison pay the same concurrency cost.
  const measure = async (spec: string, side: "A" | "B", repeats: number, prior?: Count) => {
    const result = await slot(async () => {
      // The one-call qualification already established rejection or a
      // broken answer. Zero is an unavailable-cost sentinel, never a timing.
      const first = rejected.get(`${side}|${spec}`) ?? prior ?? (await count(spec, side));
      if (repeats === 1 || first.ok === false) return first;
      // The first three pairs selected this side for closer measurement.
      // Keep that spread, but judge a fresh fixed panel without optional stopping.
      const initialSpread = prior?.spread;
      const counts: Count[] = initialSpread === undefined ? [first] : [];
      const size = initialSpread === undefined ? repeats : 9;
      for (let i = counts.length; i < size; i += 1) {
        // oxlint-disable-next-line eslint/no-await-in-loop -- one count per core.
        counts.push(await count(spec, side, first.pairCalls));
      }
      const insn = median(counts.map((c) => c.insn));
      return {
        ...first,
        initialSpread,
        insn,
        cyc: median(counts.map((c) => c.cyc)),
        ok: counts.every((c) => c.ok !== false && sameObservation(c, first)),
        spread: median(counts.map((c) => Math.abs(c.insn - insn))) / (insn || 1),
      };
    }, memoryOf(spec));
    // A count above its reservation lets the others exhaust the host, so say it instead of hiding it.
    if ((result.peak ?? 0) > memoryOf(spec))
      console.error(
        `insn: ${spec} peaked at ${mib(result.peak ?? 0)}, above its reservation of ${mib(memoryOf(spec))}. Raise it in memoryOf.`,
      );
    const key = keyOf(spec, side);
    if (key === undefined) fresh.set(`${side}|${spec}`, result);
    else {
      cache.put(key, result);
      cache.publish();
    }
  };
  const refresh = todo.filter(({ spec }) => rivals.has(spec));
  await Promise.all(
    todo
      .filter(({ spec, side }) => !rivals.has(spec) && !(side === "A" && added.has(spec)))
      .map(({ spec, side }) => measure(spec, side, 1)),
  );
  const get = (spec: string, side: "A" | "B") => {
    const key = keyOf(spec, side);
    if (side === "A" && added.has(spec)) return undefined;
    return key === undefined ? fresh.get(`${side}|${spec}`) : cache.get(key);
  };
  // M-noise (maintainer ruling): a difference not separable from run-to-run noise is ON PAR; one
  // that repeats, however small, is real. Retired instructions still vary with load, so one count
  // per side cannot tell the two apart, and a fixed bar either hides a repeatable 0.3% or flags
  // jitter. Rows within the ambiguity band in repeatBatches get NOISE_REPEATS
  // counts per side. Checked calls also repeat outside this band so a cost can
  // support a comparison. Placement (code layout moving
  // with an unrelated edit) is NOT noise: the same binary gives the same count, so it repeats and
  // is judged a real change.
  const NOISE_REPEATS = 3;
  const observedCount = (spec: string, side: "A" | "B") => {
    const raw = get(spec, side);
    return raw && withDelivery(spec, side, raw);
  };
  const completeRepeats = async () => {
    const localSpecs = specs.filter((spec) => !rivals.has(spec));
    for (const repeats of repeatBatches(
      localSpecs,
      observedCount,
      absolute && rowArgs.length > 0,
    )) {
      if (readOnly) {
        console.error(
          `insn: missing repeats for ${repeats.map(({ spec, side }) => side + " " + spec).join(", ")}. ${fill}`,
        );
        process.exit(2);
      }
      console.error(`insn: completing repeats on ${repeats.length} sides.`);
      // oxlint-disable-next-line eslint/no-await-in-loop -- the next decision depends on the new medians
      await Promise.all(
        repeats.map(({ spec, side }) => measure(spec, side, NOISE_REPEATS, get(spec, side))),
      );
    }
  };
  // Keep the untimed source verdict separate. It belongs to this build
  // and delivery, never to the short and long counter samples.
  if (lean) {
    // Both builds owe the same values. A matching byte count cannot prove a repaired value.
    const replay = leanReplay(target("B", "") + "/release/rust-lean");
    const main = target("A", "") + "/release/rust-prior-art";
    const pending = new Set(specs);
    await benchmarkAnswers(
      rustBench,
      specs,
      "default",
      process.env.BENCH_FILES,
      (answer, matched) => {
        const { job, input, expected } = answer;
        if (
          typeof job !== "string" ||
          !pending.delete(job) ||
          input === undefined ||
          expected === null
        )
          throw new Error("Missing or repeated source for --lean " + String(job));
        deliveries.set("A|" + job, matched);
        deliveries.set("B|" + job, replay(job, input, expected)?.matched === true);
      },
      main,
    );
    for (const spec of pending) deliveries.set("B|" + spec, false);
  }
  const batches = new Map<string, { side: "A" | "B"; variant: string; specs: string[] }>();
  for (const { spec, side } of jobs) {
    const row = get(spec, side);
    // Both revisions and repair peers need independent JSON evidence.
    // Cold peer counts run later, but their delivery can be checked now.
    const peer = rivals.has(spec);
    if (peer && !(spec.includes(":file/json5-") && RIVAL_OUTPUT[subjectOf(spec)] === "text"))
      continue;
    if (side === "A" && !returnsText(spec)) continue;
    if (
      lean ||
      (row === undefined ? !peer : row.ok !== true) ||
      row?.sourceMatch === false ||
      (row?.sourceMatch !== undefined && !plain(spec).startsWith("ours-reported:")) ||
      row?.wholeSkip !== undefined ||
      spec.includes(":real/") ||
      subjectOf(spec).endsWith("-view")
    )
      continue;
    const key = keyOf(spec, side);
    const prior = key === undefined ? undefined : cache.get(verdictKey(key));
    if (readOnly || prior !== undefined) continue;
    const variant = buildVariant(spec);
    const id = `${side}|${variant}`;
    const batch = batches.get(id) ?? { side, variant, specs: [] };
    batch.specs.push(spec);
    batches.set(id, batch);
  }
  for (const { side, variant, specs: batch } of batches.values()) {
    // Load one variant at a time. A single file answer can dwarf the generated cases.
    // oxlint-disable-next-line eslint/no-await-in-loop -- keep one answer process resident
    await prepare(side, variant);
    const binary = target(side, variant) + "/release/rust-prior-art";
    const dir = process.env.BENCH_FILES;
    if (dir === undefined) throw new Error("Missing benchmark inputs for " + binary);
    // oxlint-disable-next-line eslint/no-await-in-loop -- keep one answer process resident
    const results = await measuredAnswers(binary, dir, batch);
    for (const spec of batch) {
      const verdict = results.get(spec);
      if (verdict === undefined) continue;
      deliveries.set(`${side}|${spec}`, verdict);
      const key = keyOf(spec, side);
      if (key !== undefined) cache.put(verdictKey(key), verdict);
    }
    cache.publish();
  }
  // Replay can qualify a call far outside the noise band. Only raw
  // samples go back into measure, so repeatability stays independent.
  if (!absolute || compare) await completeRepeats();
  const measured = (spec: string, side: "A" | "B") => {
    const result = observedCount(spec, side);
    if (!result)
      throw new Error(
        `Missing ${side} count for ${spec}. Rerun the comparison before ranking this row.`,
      );
    return result;
  };
  // Settle local evidence once. A cold rival sweep can leave the progress
  // report as the only evidence a reader sees for several minutes.
  const local = specs.map((spec) => {
    const b = measured(spec, "B");
    const subject = subjectOf(spec);
    const paired = !absolute && !added.has(spec) && !rivals.has(spec);
    const baseline = paired ? measured(spec, "A") : undefined;
    const before = baseline?.adapter ?? baseRuns?.get(subject);
    const after = b.adapter ?? nowRuns.get(subject);
    const mismatch = paired && baseRuns !== undefined && compareBinding(before, after) !== "same";
    if (mismatch)
      console.error(
        `insn: B/A void for ${spec}. Profile adapter ${before ?? "unknown"} → ${after ?? "unknown"}. Check both revisions before comparing.`,
      );
    const prior = mismatch ? undefined : baseline;
    const changed =
      prior !== undefined && !comparableRuns(prior, b, lean ? "lean" : "revision", spec);
    if (prior && changed) {
      console.error(
        `insn: ${spec} comparison void (tokens ${prior.answer} → ${b.answer}, input bytes ${prior.bytes} → ${b.bytes}, ok ${prior.ok} → ${b.ok}). Replay both calls against the source. JSON length alone cannot establish a difference.`,
      );
      process.exitCode = 1;
    }
    return { spec, b, changed, a: changed ? undefined : prior };
  });
  if (refresh.length > 0) {
    // Surface local changes while a cold reference sweep is still pending.
    console.error(
      `insn: refreshing ${refresh.length} rivals. Preliminary local ratios exclude rival checks.`,
    );
    if (!absolute) {
      for (const { spec, a, b } of local) {
        if (!a) continue;
        console.error(
          `local ${spec} B/A ${(b.insn / a.insn).toFixed(4)} cyc ${(b.cyc / a.cyc).toFixed(3)}`,
        );
      }
    }
    let completed = 0;
    await Promise.all(
      refresh.map(async ({ spec, side }) => {
        await measure(spec, side, RIVAL_REPEATS);
        completed += 1;
        if (completed === 1 || completed % slots === 0 || completed === refresh.length)
          console.error(
            `insn: ${completed}/${refresh.length} rival counts completed. Last: ${spec}`,
          );
      }),
    );
  }
  // Compare damage against the current whole-input parser once per build and
  // case. Chunk plans affect delivery but cannot change that independent check.
  const recovery = new Map<string, number | null>();
  const pending = new Map<string, Set<string>>();
  const inputOf = (spec: string) => spec.slice(spec.indexOf(":") + 1).split("@")[0] ?? "";
  const recoveryKey = (variant: string, name: string) => `${variant}:${name}`;
  for (const spec of rivals) {
    const peer = measured(spec, "B");
    if (peer.ok !== true || peer.recovery?.exact !== null) continue;
    const variant = buildVariant(spec);
    const name = inputOf(spec);
    const key = recoveryKey(variant, name);
    const held =
      keys.B !== undefined && reproducible(spec)
        ? cache.get(`recovery|${keys.B}|${key}`)
        : undefined;
    if (held === undefined) {
      const names = pending.get(variant) ?? new Set<string>();
      names.add(name);
      pending.set(variant, names);
    } else {
      recovery.set(key, held);
    }
  }
  const missingRecovery = readOnly && pending.size > 0;
  if (missingRecovery) {
    console.error(
      `insn: missing recovery for ${Array.from(pending, ([variant, names]) => (variant || "default") + " " + Array.from(names).join(", ")).join(" / ")}. ${fill}`,
    );
    pending.clear();
  }
  await Promise.all(
    Array.from(pending, async ([variant, names]) => {
      await prepare("B", variant);
      const batch = [...names];
      const out = await slot(
        () => $`${target("B", variant)}/release/rust-prior-art recovery ${batch}`.text(),
        Math.max(...batch.map((name) => memoryOf(`ours:${name}`))),
      );
      for (const line of out.split("\n").filter(Boolean)) {
        const raw: unknown = JSON.parse(line);
        const pair: unknown[] = Array.isArray(raw) ? raw : [];
        if (
          pair.length !== 2 ||
          typeof pair[0] !== "string" ||
          !names.delete(pair[0]) ||
          (pair[1] !== null &&
            (typeof pair[1] !== "number" || !Number.isSafeInteger(pair[1]) || pair[1] < 0))
        )
          throw new Error(`Invalid recovery evidence for build ${variant || "default"}: ${line}`);
        const key = recoveryKey(variant, pair[0]);
        recovery.set(key, pair[1]);
      }
      if (names.size > 0) throw new Error(`Missing recovery for ${[...names].join(", ")}`);
      // Another batch can finish after this one fails. Stage nothing until
      // the binary has answered every requested case exactly once.
      if (keys.B !== undefined)
        for (const name of batch) {
          const key = recoveryKey(variant, name);
          if (reproducible(key)) cache.put(`recovery|${keys.B}|${key}`, recovery.get(key) ?? null);
        }
      cache.publish();
    }),
  );
  // Bytes are what the subject read (`jobs.rs` `bytes_read`: the `jsonl` batch a subject read, recorded where it is built).
  const perByte = (c: Count) => (c.bytes === undefined ? c.insn : c.insn / c.bytes);
  const fmt = (n: number | undefined) =>
    n === undefined ? "-" : n >= 100 ? Math.round(n).toString() : n.toFixed(2);
  // Each floor multiplies counts measured on the row's own case and delivery (`floors.ts` model),
  // taken from the built binary once per delivery the run uses.
  const counts = new Map<string, Counts>();
  // A floor reads one delivery of one case. Never cross every chunk plan with every
  // document: each extra pair rebuilds the input and parses every root for repair counts.
  const needed = new Map<string, Set<string>>();
  const censusKey = (name: string, chunk: string) => `${name}@${chunk || "4096"}`;
  const statSide = lean ? "A" : "B";
  const buildKey = keys[statSide];
  for (const spec of specs) {
    const [row = "", delivery = ""] = spec.split("@");
    const perCall = PER_CALL[row.replace(/^ours-/u, "")];
    // A fixed per-call cost already carries its counts. Its family name is not a case.
    if (perCall && !("case" in perCall)) continue;
    const name = perCall?.case ?? row.slice(row.indexOf(":") + 1);
    const chunk = perCall ? "4096" : delivery || "4096";
    const key = censusKey(name, chunk);
    const kept =
      buildKey === undefined || name.startsWith("real/")
        ? undefined
        : cache.get(`census|${buildKey}|${key}`);
    if (kept) counts.set(key, kept);
    else {
      const names = needed.get(chunk);
      if (names) names.add(name);
      else needed.set(chunk, new Set([name]));
    }
  }
  const missingStats = readOnly && needed.size > 0;
  if (missingStats) {
    console.error(
      `insn: missing floor inputs for ${[...needed].flatMap(([chunk, names]) => [...names].map((name) => censusKey(name, chunk))).join(", ")}. ${fill}`,
    );
    needed.clear();
  }
  // No jobs means no binary on a warm run. An empty stats command would run every case.
  await Promise.all(
    Array.from(needed, async ([chunk, names]) => {
      await prepare(statSide);
      const statCases = [...names];
      // The binary drops each document before the next, so reserve the largest one.
      const sweepMemory =
        64 * 2 ** 20 +
        3 * Math.max(64 * 2 ** 20, ...statCases.map((name) => caseBytes(`x:${name}`)));
      const out = await slot(
        () =>
          $`${home}/t${statSide}/release/rust-prior-art stats ${statCases}`
            .env({ ...process.env, PJR_BENCH_CHUNK: chunk })
            .text(),
        sweepMemory,
      );
      const rows = out
        .split("\n")
        .filter(Boolean)
        .map((line) => JSON.parse(line) as Counts & { case: string });
      for (const row of rows) {
        if (!names.delete(row.case)) throw new Error(`Unexpected stats for ${row.case}@${chunk}`);
      }
      if (names.size > 0)
        throw new Error(`Missing stats for delivery ${chunk}: ${[...names].join(", ")}`);
      for (const row of rows) {
        const key = censusKey(row.case, chunk);
        counts.set(key, row);
        if (buildKey !== undefined && !row.case.startsWith("real/"))
          cache.put(`census|${buildKey}|${key}`, row);
      }
      cache.publish();
    }),
  );
  if (startPrint !== undefined && (await fingerprint()) !== startPrint) {
    console.error(
      "insn: VOID, a file this run builds from (rust/crates, rust/bench, the Rust lock or manifest) changed while it ran, so its counts mix two trees. Make no edit to those files until a run exits; rerun now.",
    );
    process.exit(1);
  }
  cache.finish();
  const floorFor = (spec: string, observed: Count) => {
    const [row = "", chunk = ""] = spec.split("@");
    const perCall = PER_CALL[row.replace(/^ours-/u, "")];
    if (perCall !== undefined) {
      // A per-call row: the counts one call touches, priced in total.
      const touched =
        "case" in perCall ? counts.get(censusKey(perCall.case, "")) : { ...perCall, feeds: 0 };
      return touched === undefined ? undefined : floorOf(plain(spec), touched, true);
    }
    const found = counts.get(censusKey(row.slice(row.indexOf(":") + 1), chunk));
    if (found === undefined) return undefined;
    // select_count reserves zero for refusal. Only the independently checked
    // selection can supply a cardinality, including an empty delivery.
    const touched =
      outputOf(spec) === "matches" &&
      observed.answer !== undefined &&
      checkedJob(spec, observed) !== undefined
        ? { ...found, matches: observed.answer - 1 }
        : found;
    return floorOf(plain(spec), touched);
  };
  // Keep the reason for each excluded peer even when another pair qualifies.
  const differs: { spec: string; doubtsOurs: boolean; text: string }[] = [];
  const table = local.map(({ spec, a, b, changed }) => {
    const subject = subjectOf(spec);
    const job = textBase(jobSubject(subject));
    const { entries, refused, cheapest, origin, conflict, disputed } = candidates(
      spec,
      b,
      rivalsByRow.get(spec) ?? [],
      (name) => measured(name, "B"),
      RECORDS.has(job) ? "records" : COUNTED.has(job) ? "count" : "unchecked",
      (name) => recovery.get(recoveryKey(buildVariant(name), inputOf(name))) ?? null,
    );
    if (b.sourceMatch === false || b.recovery?.exact === false) {
      differs.push({
        spec,
        doubtsOurs: true,
        text: "source mismatch. Compare values and completion with the input. Run bun scripts/rust/cargo.ts test --locked --manifest-path rust/bench/Cargo.toml --bin rust-prior-art recovery_deliveries",
      });
    }
    const rival = disputed || checkedJob(spec, b) === undefined ? undefined : cheapest?.value;
    for (const entry of entries) {
      if (entry.reason !== undefined && entry.conflict) {
        const reason =
          entry.result.verdict === "answer differs"
            ? "output differs from the source target"
            : entry.reason;
        differs.push({ spec, doubtsOurs: disputed, text: entry.name + " " + reason });
      }
    }
    const combined = (peer: Count | undefined) =>
      b.spread === undefined || peer?.spread === undefined
        ? undefined
        : Math.hypot(b.spread, peer.spread);
    const row = {
      spec,
      changed,
      conflict,
      refused,
      disputed,
      current: b,
      result: resultOf(spec, b),
      entrypoint: b.adapter === undefined ? nowRuns.get(subject) : undefined,
      prior: a,
      entries,
      origin,
      originNoise: combined(origin?.value),
      spread: b.spread,
      answer: b.answer,
      ours: perByte(b),
      rival: refused || !rival ? undefined : perByte(rival),
      rivalName: refused || rival === undefined ? undefined : cheapest?.name.split(":")[0],
      gap: !refused && rival ? b.insn / rival.insn : undefined,
      unit: b.bytes === undefined ? "/call" : "/B",
      bytes: b.bytes,
      change: a ? b.insn / a.insn : undefined,
      cycles: a ? b.cyc / a.cyc : undefined,
      // The relative run-to-run spread of the B/A ratio (M-noise): both sides' spreads combined.
      noise: combined(a),
      // Our side's and the rival's spreads combined, for a port row's comparison with its rival.
      rivalNoise: combined(rival),
      missPerByte:
        b.miss === undefined || b.bytes === undefined || b.bytes === 0
          ? undefined
          : b.miss / b.bytes,
      // A base with zero mispredicts has no ratio; a base without the counters has none either.
      misses:
        a?.miss !== undefined && a.miss > 0 && b.miss !== undefined ? b.miss / a.miss : undefined,
      peak: b.peak,
      rivalPeak: refused ? undefined : rival?.peak,
    };
    const floor = floorFor(spec, b);
    return Object.assign(row, { floor }, assess(row, floor?.perByte, weightOf(spec)));
  });
  // A `-text` twin rival must write every match as JSON text (rust/bench/AGENTS.md). One whose
  // count equals its own plain row's skipped the writing: `sonic-rs-key-wide-text` read exactly its
  // plain 20.34/B, a count-only subject that showed a false 1.58x lead over ours. Rows with no
  // match (answer 1) write nothing on either side and are exempt, and so are rows whose matches are
  // too sparse for the writing to show: each written match costs at least a writer call
  // (`TEXT_WRITE_FLOOR`, an assumed lower bound for an allocate, write and free, unmeasured), so a twin is judged only where that floor times the matches
  // reaches three times the equality band of the rival's whole count. Without it,
  // `rsonpath-bestbuy` (84 matches, 42 KB of text in 103 MB) failed a yyjson twin that does write.
  const TEXT_WRITE_FLOOR = 100;
  const skippedText = table.filter((row) => {
    const colon = row.spec.indexOf(":");
    const subject = row.spec.slice(0, colon);
    const rest = row.spec.slice(colon + 1);
    if (!subject.endsWith("-text") || row.rival === undefined || (row.answer ?? 0) <= 1)
      return false;
    const written = ((row.answer ?? 1) - 1) * TEXT_WRITE_FLOOR;
    if (row.bytes !== undefined && written < 3 * 0.001 * row.rival * row.bytes) return false;
    const plainRow = table.find(
      (other) => other.spec === `${subject.slice(0, -"-text".length)}:${rest}`,
    );
    return (
      plainRow?.rival !== undefined &&
      row.rivalName === `${plainRow.rivalName}-text` &&
      Math.abs(row.rival / plainRow.rival - 1) < 0.001
    );
  });
  if (skippedText.length > 0) {
    console.error(
      `insn: FAILED, a -text twin's rival counts the same as on its plain row, so it does not write its matches as JSON text and the gap is void: ${skippedText.map((row) => `${row.spec} (${row.rivalName})`).join(", ")}. Make that rival's subject in rust/bench/src/jobs.rs write each match when jobs::text_mode() is set (the shared trees.rs walks do, through deliver), then recount.`,
    );
    process.exitCode = 1;
  }
  // `--units`: a floor's unit costs (`floors.ts`) are typed until measured. For each
  // subject named on three or more cases, fit its count per call as a cost per byte, per non-number
  // value and per number over the census of those cases (least squares; a number costs several times
  // a key, so one per-value cost fit floats and keys 46-49% apart), so a prototype or rival measures the per-byte and
  // per-value cost it actually pays. Counts and census are cached, so a rerun costs nothing until a
  // build input changes. Pick cases far apart in values per byte (string/1048576, floats/4096,
  // wide/4096, ladder/65536), or the two units cannot be told apart.
  if (args.includes("--units")) {
    const bySubject = new Map<string, { units: number[]; insn: number }[]>();
    for (const spec of specs) {
      const b = get(spec, "B");
      const [row = "", chunk = ""] = spec.split("@");
      const census = counts.get(censusKey(row.slice(row.indexOf(":") + 1), chunk));
      if (b?.bytes === undefined || census === undefined) continue;
      const numbers = (census as Counts & { numbers?: number }).numbers ?? 0;
      const values = census.strings + census.keys + census.scalars + census.containers;
      const subject = row.split(":")[0] ?? "";
      bySubject.set(subject, [
        ...(bySubject.get(subject) ?? []),
        // A delivered row (`@chunk`) adds a cost per feed: the stream steps (FEED, SPINE) pay it.
        {
          units: [b.bytes, values - numbers, numbers, ...(chunk ? [census.feeds] : [])],
          insn: b.insn,
        },
      ]);
    }
    for (const [subject, points] of bySubject) {
      const k = points[0]?.units.length ?? 3;
      if (points.length < k) continue;
      // Normal equations (A^T A) x = A^T y, solved by Gaussian elimination: k is 3 or 4.
      let m = Array.from({ length: k }, (_row, i) =>
        Array.from({ length: k + 1 }, (_column, j) =>
          points.reduce(
            (sum, p) => sum + (p.units[i] ?? 0) * (j < k ? (p.units[j] ?? 0) : p.insn),
            0,
          ),
        ),
      );
      for (let col = 0; col < k; col++) {
        const pivotRow = m[col] ?? [];
        const pivot = pivotRow[col] ?? 0;
        if (pivot === 0) continue;
        m = m.map((line, row) => {
          const factor = (line[col] ?? 0) / pivot;
          return row === col ? line : line.map((v, j) => v - factor * (pivotRow[j] ?? 0));
        });
      }
      const cost = m.map((row, i) => (row[k] ?? 0) / (row[i] ?? 1));
      const worst = Math.max(
        ...points.map(
          (p) =>
            Math.abs(p.units.reduce((sum, u, i) => sum + u * (cost[i] ?? 0), 0) - p.insn) / p.insn,
        ),
      );
      console.log(
        `units ${subject.padEnd(28)} ${cost[0]?.toFixed(2)}/byte ${cost[1]?.toFixed(1)}/value ${cost[2]?.toFixed(1)}/number${k > 3 ? ` ${cost[3]?.toFixed(0)}/feed` : ""} over ${points.length} cases, worst fit error ${(worst * 100).toFixed(0)}%`,
      );
    }
  }
  // A void revision comparison leaves independently checked peers eligible.
  const failed = table.filter((row) => row.outcome === "failed");
  const disputed = table.filter((row) => row.outcome === "disputed");
  const observed = table.filter((row) => row.outcome === "observed");
  const brokenModels = table.filter((row) => row.model === "undercut" || row.model === "invalid");
  console.log(
    `Subjects ${table.length} · failed ${failed.length} · disputed ${disputed.length} · observed ${observed.length} (delivery may be unverified)`,
  );
  console.log(
    `Overlapping flags · rival disagreement ${table.filter((r) => r.conflict).length} · revision comparison void ${table.filter((r) => r.changed).length} · incomplete root skip ${table.filter((r) => r.current.wholeSkip === false).length} · invalid or undercut models ${brokenModels.length}`,
  );
  if (compare) {
    const cheaper = cheaperPeers(table, doesLess);
    console.log(
      `\nA RIVAL COSTS LESS (${new Set(cheaper.map(({ spec }) => spec)).size} of ${table.length}), the widest gap first. One that does less is no target. Any other reason says what is not shown yet: check that it does the same work, then start from its design.`,
    );
    for (const { spec, times, name, reason } of cheaper)
      console.log(
        `  ${times.toFixed(2)}x ${spec} · ${name}${reason === undefined ? "" : ` · ${reason}`}`,
      );
  }
  // In --lean, B is another build, not a change: a lean row above its twin is no regression.
  // The margin bounds the effect of spread. Volatility fails separately and can overlap
  // any list, so an instruction flag alone cannot establish repeatability.
  // Code placement is not excused: the same binary repeats its count, so a placement rise that
  // survives the repeats is a real loss (maintainer ruling), where a fixed band once excused up
  // to 3% of it.
  // A spread never buys a row a wide margin: it counts only up to VOLATILE, so no row's margin
  // exceeds 3 x VOLATILE, and a row spread past VOLATILE fails the run on its own (below), because
  // instruction counts of one binary on one input barely move and a row that drifts that much
  // hides real gaps and is a defect of its subject or the harness (maintainer ruling).
  const margin = (row: { noise: number | undefined }) =>
    Math.max(AMBIGUOUS_LOW, 3 * Math.min(row.noise ?? 0, VOLATILE));
  const volatile = table.filter(
    (row) => Math.max(row.spread ?? 0, row.noise ?? 0, row.rivalNoise ?? 0) > VOLATILE,
  );
  const worse = lean ? [] : table.filter((row) => (row.change ?? 1) > 1 + margin(row));
  // A cheaper count can expose a changed answer. Only a checked pair
  // with measured variation supports a reduction.
  const savingOf = (row: (typeof table)[number]) =>
    absolute || coexist || lean || row.disputed || row.refused || row.prior === undefined
      ? undefined
      : reduction({ name: row.spec, value: row.prior }, { name: row.spec, value: row.current }, [
          base,
          judged,
        ]);
  const better = table.filter((row) => savingOf(row) !== undefined);
  const onPar = table.filter(
    (row) =>
      row.change !== undefined &&
      row.change !== 1 &&
      row.noise !== undefined &&
      row.noise <= VOLATILE &&
      Math.abs(row.change - 1) <= margin(row) &&
      Math.abs(row.change - 1) >= AMBIGUOUS_LOW,
  );
  if (onPar.length > 0)
    console.log(
      `ON PAR (${onPar.length}, within the instruction margin, check VOLATILE): ${onPar.map((row) => `${row.spec} ${row.change?.toFixed(4)} ±${((row.noise ?? 0) * 100).toFixed(2)}%`).join(", ")}`,
    );
  for (const report of checkedReport(table)) console.log(report);
  const line = (row: (typeof table)[number]) =>
    `w${weightOf(row.spec)} ${row.spec.padEnd(44)} ${row.ours > 0 ? fmt(row.ours).padStart(9) + row.unit : "no usable cost"}  ${row.refused ? "REFUSED: no gap".padEnd(26) : row.rivalName === undefined ? "".padEnd(26) : `${row.rivalName} ${fmt(row.rival)}${row.unit} ${fmt(row.gap)}x`.padEnd(26)}${floorText(row)}${row.change === undefined ? "" : ` B/A ${row.change.toFixed(4)}${row.noise === undefined ? "" : ` ±${(row.noise * 100).toFixed(2)}%`} cyc ${row.cycles?.toFixed(3)}`}${row.missPerByte === undefined ? "" : ` mis ${row.missPerByte.toFixed(3)}/B${row.misses === undefined ? "" : ` (B/A ${row.misses.toFixed(3)})`}`}${memText(row)}`;
  // Labelled `process-peak`, never `mem`: it is the whole bench process's peak resident memory
  // (runtime, harness, every case loaded), so a 103-byte case reads about 29 MB. A bare `mem` was
  // read as the case's size, and a tiny-input row was mistaken for a large one.
  const memText = (row: (typeof table)[number]) =>
    row.peak === undefined
      ? ""
      : ` process-peak ${mib(row.peak)}${row.rivalPeak === undefined ? "" : ` (rival ${mib(row.rivalPeak)})`}`;
  // A modeled lower bound does not establish achievable savings.
  const floorText = (row: (typeof table)[number]): string => {
    if (row.refused) return "";
    if (row.disputed) return " modeled gap unknown (delivery disputed)";
    const floor = row.floor;
    if (floor === undefined) return " modeled floor unknown";
    if (row.model === "invalid") return " invalid modeled floor";
    if (row.model === "usable" && row.potential === undefined)
      return " modeled potential unknown (check delivery and repeats)";
    const gap = ` ${fmt(row.ours / floor.perByte)}x`;
    const below = row.rival !== undefined && row.rival < floor.perByte ? " RIVAL BELOW FLOOR" : "";
    // `--floors` prints every step's share, so a missing or overpriced step shows beside the row.
    const parts = args.includes("--floors")
      ? ` [${floor.parts.map((p) => `${p.step} ${fmt(p.perByte)}`).join(" + ")}]`
      : "";
    const potential =
      row.potential === undefined
        ? "model undercut"
        : `modeled gap ${(100 * row.potential).toFixed(2)}%`;
    return ` modeled floor ${fmt(floor.perByte)}${row.unit}~${gap} ${potential}${below}${parts}`;
  };
  console.log(
    absolute
      ? `B=${judged.slice(0, 12) || "working tree"} · instructions per input byte or per call as marked · rival build ${current?.rival.slice(0, 12) ?? "uncached"}`
      : lean
        ? "A=main bench build, B=lean build (default crate features); B/A below 1 is what the extra features cost the route. mem is not comparable across the two binaries (the main bench loads every case)"
        : coexist
          ? "A=main bench build, B=build with additional routes. Ratios compare builds of the same code."
          : `A=${base.slice(0, 12)}, B=${judged.slice(0, 12) || "working tree"}; instructions per input byte, B/A = instruction ratio (cycles beside it)`,
  );
  if (!absolute) {
    console.log(
      `\nWORSE (${worse.length}): instruction increases beyond the margin. Check VOLATILE first. Before changing code, profile the row with \`bun rust/bench/lines.ts <row>\` and isolate the cause.`,
    );
    for (const row of worse) console.log(line(row));
    // Cycles are the time; instructions only proxy it. A change can retire fewer instructions and
    // still stall or mispredict more (a number reader read 0.82x instructions, 1.63x cycles), so a
    // gate on instructions alone keeps it. Cycles move about ±5% with load, hence the wider bar and
    // a list rather than a failure until CYC-GATE measures a per-row cycle spread.
    const slower = table.filter(
      (row) => !worse.includes(row) && row.cycles !== undefined && row.cycles > 1.05,
    );
    console.log(
      `\nCYCLES-WORSE (${slower.length}): cycle ratios above 1.05 outside WORSE. Compare paired controls before attributing a loss. Profile and fix confirmed increases even when instructions fell.`,
    );
    cycleWarnings = slower.length > 0;
    for (const row of slower) console.log(line(row));
    console.log(`\nBETTER (${better.length}, instructions only, check cycles and VOLATILE):`);
    for (const row of better) console.log(line(row));
  }
  console.log(
    "\nReview failures and disputes first. Diagnostic score = weight × cost / modeled floor within each role. An isolated copy cannot establish public performance. A rival gap never tells its cause: split it into swappable parts first (rust/docs/techniques.md).",
  );
  // Only the display copy is ordered. Preserve declaration order in all checks.
  // oxlint-disable-next-line unicorn/no-array-sort -- observed is private to the display
  observed.sort(
    (x, y) =>
      Number(x.role === "isolated copy") - Number(y.role === "isolated copy") ||
      (y.score ?? Infinity) - (x.score ?? Infinity),
  );
  for (const row of [...failed, ...disputed, ...observed]) {
    console.log(
      `score ${fmt(row.score).padStart(6)}  ${line(row)} · ${row.role}${row.disputed ? " DISPUTED" : ""}`,
    );
    if (row.current.deliveredBy !== undefined)
      console.log(`  Final reader: ${row.current.deliveredBy}. Earlier attempts unobserved.`);
    if (row.prior) {
      const saved = savingOf(row);
      if (saved !== undefined)
        console.log(
          `  ${saved.label} (${row.role}, instructions/call) ${row.spec} ${base.slice(0, 10)} ${row.prior.insn.toFixed(2)} → ${judged.slice(0, 10)} ${row.current.insn.toFixed(2)} · ${(100 * saved.saving).toFixed(2)}%`,
        );
    }
    if (compare) {
      const field = row.entries.map(
        ({ name, value, reason, origin }) =>
          `${name}${origin ? " (origin)" : ""} ${value.insn > 0 ? fmt(value.insn) + " insn/call" : "no usable cost"}${value.spread === undefined ? " repeat unknown" : ""}${reason === undefined ? "" : " " + reason}`,
      );
      console.log(
        `  Observed peers by cost. Read exclusions before comparing. Subject spread ${row.spread ?? "unknown"}. ${field.join(" | ") || "No peers scheduled"}`,
      );
    }
  }
  // A rival can be cheapest for several unrelated jobs. Neither that count nor
  // a slow copy's ratio tells us what a complete strategy would save callers.
  if (compare) for (const comparison of observedCalls(table)) console.log(comparison);
  if (failed.length > 0) {
    console.error(
      `insn: FAILED, check these calls before speed work: ${failed.map((row) => row.spec).join(", ")}. Verify the input, requested result and counters. Reproduce implementation defects with a corpus seed and fix the responsible reader or dispatcher.`,
    );
    process.exitCode = 1;
  }
  // A rival measured below our floor falsifies the floor: the floor is the least work the job can
  // cost, and a library already doing it cheaper proves the estimate wrong (or the rival skips work
  // the row needs, which the floor's "why" must then say). Fail loudly so the floor is re-derived
  // before any speed work is ranked against it.
  // A row without a floor cannot be ranked, so any work chosen beside it is chosen blind: every
  // row must carry its floor (`floors.ts`) before the run passes.
  // Solo costs diagnose interleaving only. Older profiles cannot tell us
  // which calls ran, and a missing part must never lower the denominator.
  const bySpec = new Map(table.map((row) => [row.spec, row]));
  for (const row of table.filter((r) => r.spec.startsWith("ours-mixed:"))) {
    const input = row.spec.slice("ours-mixed:".length);
    const solo = row.current.parts?.map(
      (name) => bySpec.get(name + ":" + input) ?? bySpec.get(name + ":" + input.split("@")[0]),
    );
    if (
      !solo ||
      [row, ...solo].some(
        (part) =>
          !part ||
          part.disputed ||
          part.refused ||
          part.current.ok !== true ||
          !(part.current.insn > 0) ||
          !(part.current.cyc > 0),
      )
    ) {
      console.log(
        `MIXED ${row.spec}: unknown. Check the recorded call list, solo answers and repeats.`,
      );
      continue;
    }
    const sum = (key: "cyc" | "insn") =>
      solo.reduce((total, part) => total + (part?.current[key] ?? 0), 0);
    if ([row, ...solo].some((part) => !part || !qualifiedCost(part.spec, part.current))) {
      console.log(
        `MIXED ${row.spec}: observed instructions/call ${fmt(row.current.insn)}, solo sum ${fmt(sum("insn"))}. Ratio unknown. Check delivery and repeats.`,
      );
      continue;
    }
    console.log(
      `MIXED ${row.spec}: cycles ${(row.current.cyc / sum("cyc")).toFixed(3)}x the solo sum (instructions ${(row.current.insn / sum("insn")).toFixed(3)}x)`,
    );
  }
  const unfloored = table.filter(
    (row) =>
      row.floor === undefined &&
      !row.spec.startsWith("ours-mixed:") &&
      // A units report measures prototypes and rivals, which have no floor of their own.
      !args.includes("--units"),
  );
  if (unfloored.length > 0) {
    console.error(
      `insn: FAILED, ${unfloored.length} row(s) have no floor (missing model or inputs): ${unfloored.map((row) => row.spec).join(", ")}. Check for an unchecked delivery or absent case census, including the indexed prefix. Define missing steps in rust/bench/floors.ts from what the job must physically do (its HOW A FLOOR IS DERIVED), before choosing any speed work.`,
    );
    process.exitCode = 1;
  }
  for (const d of differs)
    if (!d.doubtsOurs)
      console.error(
        `insn: excluded peer on ${d.spec}: ${d.text}. Compare shared variants alongside this row.`,
      );
  const unanswered = differs.filter((d) => d.doubtsOurs);
  for (const d of unanswered) console.error(`insn: disputed answer on ${d.spec}: ${d.text}`);
  if (unanswered.length > 0) {
    console.error(
      `insn: FAILED, unresolved answers on ${[...new Set(unanswered.map((row) => row.spec))].join(", ")}. Compare recovered values against the input and settings, or ordered matches with spans: for selection. Fix our defects with a seed. Document narrower rival output or allowed readings before ranking.`,
    );
    process.exitCode = 1;
  }
  if (brokenModels.length > 0) {
    console.error(
      `insn: FAILED, invalid or undercut models. Check delivered results and timed work on both sides first. In rust/bench/floors.ts, check how far the call must read, which values it must deliver and what it can borrow. Never fit a price to the failing row. ${brokenModels.map((r) => r.spec + " " + r.model + " (" + r.unit + ") selected call " + fmt(r.ours) + ", " + (r.rivalName ?? "peer") + " " + fmt(r.rival) + ", floor " + fmt(r.floor?.perByte)).join(" | ")}`,
    );
    process.exitCode = 1;
  }
  // A cheaper third party says nothing about fidelity to the source implementation.
  for (const row of table) {
    if (!compare || !originOf(row.spec) || row.refused) continue;
    if (row.disputed || !row.origin || row.originNoise === undefined) {
      console.warn(
        `Origin comparison unknown for ${row.spec}. Check the origin's outcome and repeat both entries.`,
      );
      continue;
    }
    const cost = perByte(row.origin.value);
    if (
      row.originNoise > VOLATILE ||
      row.ours > cost * (1 + Math.max(AMBIGUOUS_LOW, 3 * row.originNoise))
    ) {
      console.error(
        `insn: FAILED origin check for ${row.spec} ${fmt(row.ours)}${row.unit} vs ${row.origin.name} ${fmt(cost)}${row.unit}. Combined spread ${row.originNoise}. Resolve variation and check matched work before attributing cost.`,
      );
      process.exitCode = 1;
    }
  }
  // Match delivery before comparing costs. Plain Sonic and jiter convert numbers,
  // whereas the default public parse keeps their tokens for later reads.
  const portVsOurs = table
    .filter((row) => originOf(row.spec))
    .map((row) => {
      const verb = jobSubject(row.spec);
      const own = verb === row.spec ? undefined : bySpec.get(verb);
      const ratio =
        !own || own.refused || row.refused || own.disputed
          ? undefined
          : peerRatio(row.spec, {
              current: row.current,
              disputed: row.disputed,
              entries: [{ name: own.spec, value: own.current }],
            });
      return { row, own, ratio };
    });
  if (portVsOurs.length > 0) {
    console.log(
      `\nCOPY vs VERB (diagnostic cost ratio, copy/public). Check settings, recovery and delivery before changing dispatch.\n${portVsOurs
        .map(({ row, own, ratio }) => {
          if (!own) return `   no matching public row measured for ${row.spec}`;
          if (ratio === undefined)
            return `   check units and outcomes for ${row.spec} and ${own.spec}`;
          return `${ratio.toFixed(3)}  ${row.spec} ${fmt(row.ours)}${row.unit} vs ${own.spec} ${fmt(own.ours)}${own.unit}`;
        })
        .join("\n")}`,
    );
  }
  // A direct call can skip delivery work. Compare the public job before inferring overhead.
  // Keep a cost alert without declaring a regression on different delivery contracts.
  for (const { row, own, ratio } of portVsOurs) {
    if (own && ratio !== undefined && ratio * 1.01 < 1) {
      console.warn(
        `Trace ${own.spec} vs ${row.spec}: isolated copy costs less. Check output and price complete delivery before changing dispatch.`,
      );
    }
  }
  // A route a new design superseded is measured once and frozen here, like a cached rival: it is
  // never built or counted again (its subject is deleted, `rust/docs/rival-copies.md`), yet every run
  // shows how far the replacement moved the row. A route still leading its row is NOT retired: it
  // keeps the plain `ours` subject and is measured on every run.
  const retired = RETIRED.map(({ row, perByte: frozen, at }) => {
    const now = table.find((entry) => entry.spec === `ours-${row}`);
    return now === undefined
      ? `   no current row  ${row}: retired ${fmt(frozen)}/B at ${at}`
      : `   ours-${row} ${fmt(now.ours)}/B vs retired ${fmt(frozen)}/B at ${at}${now.rivalName === undefined ? "" : `, lowest observed peer cost for ${now.rivalName} ${fmt(now.rival ?? 0)}/B`}`;
  });
  console.log(
    `\nRETIRED (frozen figures of superseded routes, historical observations without repeat evidence):\n${retired.join("\n")}`,
  );
  // Peak memory ranked beside instructions: bulk JSONL work can be bound by memory, and an
  // instruction lead bought with a larger peak is no lead for a caller holding a gigabyte store. Peaks
  // include the process's fixed cost, so only rows whose case outweighs it are judged (64 MiB and up).
  const heavier: { row: (typeof table)[number]; ratio: number }[] = table
    .filter(
      (row) => row.peak !== undefined && row.rivalPeak !== undefined && row.peak > 64 * 2 ** 20,
    )
    .map((row) => ({ row, ratio: (row.peak ?? 0) / (row.rivalPeak ?? 1) }))
    .filter(({ ratio }) => ratio > 1.25);
  // oxlint-disable-next-line unicorn/no-array-sort -- a fresh array; toSorted exceeds the compiler library floor.
  heavier.sort((a, b) => b.ratio - a.ratio);
  if (heavier.length > 0) {
    console.log(
      `\nMEMORY, selected call above 1.25x the peer's peak (memory work, ranked by ratio):\n${heavier.map(({ row, ratio }) => `${ratio.toFixed(2)}x ${row.spec} ${mib(row.peak ?? 0)} vs ${row.rivalName} ${mib(row.rivalPeak ?? 0)}`).join("\n")}`,
    );
  }
  if (volatile.length > 0) {
    console.error(
      `insn: FAILED, VOLATILE rows (run-to-run spread above ${VOLATILE * 100}%, so their gaps cannot be judged; find what makes the count drift, such as a hash seed, an address-dependent path or harness work inside the counted window, and remove it): ${volatile.map((row) => `${row.spec} ±${(Math.max(row.noise ?? 0, row.rivalNoise ?? 0) * 100).toFixed(2)}%`).join(", ")}`,
    );
    process.exitCode = 1;
  }
  if (worse.length > 0) {
    console.error(
      `insn: FAILED, instructions exceeded the margin on ${worse.length} rows. Check every row against VOLATILE and cycles. Resolve drift before judging a gap. Profile with lines.ts before naming a cause. File unowned rises under the affected job in rust/ROADMAP.md before committing. Preserve correctness fixes and remove any added default cost. Cause unmeasured until isolated. ${worse.map((row) => row.spec).join(", ")}`,
    );
    process.exitCode = 1;
  }
  // The bar only rises (maintainer ruling): every row is judged against the lowest count it ever
  // reached on a correct commit, not only against the base ref, so a run of small rises each under
  // the WORSE margin (or a base that already regressed) cannot walk a row back up. `best.json` holds per row
  // that count and the commit. Each trusted row can lower its own bar on a committed snapshot,
  // even when other rows fail. The comparison result is recorded independently.
  if (!lean && !coexist) {
    const bestPath = `${repo}/${scores}`;
    // Keep the measured token for repeatability. A verified JSON job
    // can use different byte lengths across revisions.
    type Best = Record<
      string,
      {
        perByte: number;
        commit: string;
        answer?: number | undefined;
        adapter?: string | undefined;
        textJob?: string | undefined;
      }
    >;
    const bestFile = Bun.file(bestPath);
    const best = (await bestFile.exists()) ? ((await bestFile.json()) as Best) : ({} as Best);
    const rows = table.filter((row) => reproducible(row.spec));
    const history = await historicalBindings(
      new Set(
        rows.flatMap(({ spec }) =>
          best[spec]?.adapter === undefined ? (best[spec]?.commit ?? []) : [],
        ),
      ),
    );
    const replayBase =
      !absolute &&
      pinned &&
      rows.some(
        ({ spec }) =>
          best[spec] !== undefined && best[spec].textJob === undefined && returnsText(spec),
      )
        ? (await $`git -C ${repo} rev-parse --short ${base}`.text()).trim()
        : undefined;
    let confirmed = 0;
    // Keep an old answer and cost together. Neither can judge a new adapter.
    const comparable = rows.map((row) => {
      const subject = subjectOf(row.spec);
      const prior = best[row.spec];
      const adapter = row.current.adapter ?? nowRuns.get(subject);
      const binding = prior
        ? compareBinding(prior.adapter ?? history.get(prior.commit)?.get(subject), adapter)
        : adapter === undefined
          ? "unknown"
          : "new";
      const record = binding === "same" ? prior : undefined;
      if (
        record &&
        record.textJob === undefined &&
        replayBase !== undefined &&
        returnsText(row.spec)
      ) {
        const job = replayedText(row.spec, record, replayBase, observedCount(row.spec, "A"));
        if (job !== undefined) {
          record.textJob = job;
          confirmed += 1;
        }
      }
      const unconfirmed = record !== undefined && !sameAnswer(record, row.spec, row.current);
      return { row, binding, record, unconfirmed };
    });
    const changed = comparable.filter(({ unconfirmed }) => unconfirmed);
    if (changed.length > 0) {
      console.error(
        `insn: historical comparison unverified. Replay each named revision against the same source. Compare decoded JSON including repeated keys, plus any promised layout. Retire only a proven wrong record. Never edit a token on an old cost. ${changed.map(({ row, record }) => `${row.spec} token ${row.answer} vs ${record?.answer} at ${record?.commit}`).join(", ")}`,
      );
      process.exitCode = 1;
    }
    const stale = comparable.filter(
      ({ binding }) => binding === "changed" || binding === "unknown",
    );
    if (stale.length > 0)
      console.error(
        `insn: best ever VOID for changed or unresolved adapters. Check dispatch at the recorded revision: ${stale.map(({ row, binding }) => row.spec + " (" + binding + ")").join(", ")}`,
      );
    const aboveBest = comparable.flatMap(({ row, record, unconfirmed }) => {
      if (unconfirmed) return [];
      // Re-measuring one commit on this busy host moved rows up to about 3% across runs (load), so a
      // tighter bar failed identical code. A best entry stores no spread, so this stays a fixed
      // bar until it does.
      const tolerance = 1.03;
      return record && row.ours > record.perByte * tolerance
        ? [{ spec: row.spec, ours: row.ours, unit: row.unit, record }]
        : [];
    });
    if (aboveBest.length > 0) {
      console.log(`\nABOVE BEST EVER (${aboveBest.length}), current / best:`);
      for (const { spec, ours, unit, record } of aboveBest) {
        console.log(
          `${spec} ${fmt(ours)}${unit} vs ${fmt(record.perByte)}${unit} at ${record.commit} (${(ours / record.perByte).toFixed(4)})`,
        );
      }
      console.error(
        `insn: FAILED, rows above their best ever: ${aboveBest.map((row) => row.spec).join(", ")}`,
      );
      process.exitCode = 1;
    }
    // Keep the cost, revision and delivery evidence together. Lock each
    // verified, stable gain independently so another row's failure cannot hide it.
    if (snapshot && !readOnly && resume === undefined) {
      const commit = (await $`git -C ${repo} rev-parse --short ${judged}`.text()).trim();
      let lowered = 0;
      for (const { row, record, binding, unconfirmed } of comparable) {
        if (
          binding === "unknown" ||
          row.refused ||
          row.disputed ||
          !qualifiedCost(row.spec, row.current)
        )
          continue;
        if (row.noise !== undefined && !(row.noise <= VOLATILE)) continue;
        if (unconfirmed) continue;
        if (record === undefined || row.ours < record.perByte) {
          best[row.spec] = {
            perByte: row.ours,
            adapter: row.current.adapter,
            commit,
            answer: row.answer,
            textJob: checkedText(row.spec, row.current),
          };
          lowered += 1;
        }
      }
      if (lowered > 0 || confirmed > 0) {
        const entries = Object.entries(best);
        // oxlint-disable-next-line unicorn/no-array-sort -- a fresh array; toSorted exceeds the compiler library floor.
        entries.sort(([a], [b]) => a.localeCompare(b));
        const sorted = Object.fromEntries(entries);
        await Bun.write(bestPath, `${JSON.stringify(sorted, null, 2)}\n`);
        console.log(
          `insn: best ever lowered on ${lowered} rows at ${commit}, verified ${confirmed} legacy deliveries (rust/bench/best.json; commit it)`,
        );
      }
    }
  }
  // Keep the findings above, but a failed row cannot turn an incomplete
  // replay into a completed comparison for the caller.
  if (missingRecovery || missingStats) process.exitCode = 2;
  // A failed comparison is evidence too. Keep its status alongside every
  // candidate so the offline view cannot silently rank a rejected answer.
  exportReport(Number(process.exitCode ?? 0), table);
} catch (error) {
  if (!buildFailure) throw error;
  console.error((error as Error).message);
}
// A failed comparison still covered the range. A build failure, a self-comparison or a base
// that skips commits did not. Never replace the last real measurement with any of those.
if (!buildFailure && fullCount) {
  const prior = previous?.at ?? judged;
  if (
    base === judged ||
    (await $`git -C ${repo} merge-base --is-ancestor ${base} ${prior}`.nothrow()).exitCode !== 0
  ) {
    console.error(
      `insn: coverage unchanged. Compare from before the batch, at or before ${prior.slice(0, 10)}, with distinct endpoints.`,
    );
  } else {
    const status =
      Number(process.exitCode ?? 0) === 0 ? (cycleWarnings ? "cycles" : "pass") : "failed";
    recordComparison(judged, base, status);
    console.error(
      `insn: measured ${base.slice(0, 10)}..${judged.slice(0, 10)} (${status}). Keep unresolved rows and the original base with their job.`,
    );
  }
}
// Cleanup: the `exit` handler above (Bun's built-in shell `rm` rejects `--`, so it goes through
// the file system API).
if (buildFailure) {
  console.error(buildFailure);
  process.exit(1);
}
