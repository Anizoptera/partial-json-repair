// SPDX-License-Identifier: Apache-2.0
// Node and Deno load the schedule directly through the document runner.
import { STREAM_JOBS } from "./stream-schedule.ts";
import type { Verdict } from "./verdicts.ts";

/*
 * The ONE declaration of every reader the throughput explorer shows (`rust/docs/conformance.md`).
 *
 * Why one typed record per reader: identity used to live in four places (a names list here, the
 * Rust runner's tables, the C++ runner, an alias table in the view), and the view guessed language,
 * engine, call and delivery by parsing names. That merged engines (the yyjson copy) with calls
 * (converting numbers while parsing), gave two readers one label, and let C++ simdjson (input padded once outside
 * the timing, parser reused, tape) sit beside Rust simd-json (two copies and fresh buffers per
 * call, a tree borrowing the copy) as a "4x library gap"; most of it was the tree. Every axis the view filters on, every hover text and every
 * declared exclusion comes from here. The capture audit derives its cell matrix
 * from these records, so a reader a runner forgot, renamed or added without a record is visible.
 *
 * Kept free of adapter imports: the page renders saved runs without a built package.
 */

/**
 * The single-document inputs every whole-input runner reads: the one list (`speed-docs.ts`
 * re-exports it and owns each one's text and expected value). Each damaged input has one correct
 * repair, so its expected value comes from the source rows; each damage runs alone and combined.
 */
export const DOCUMENTS = [
  "clean",
  "truncated",
  "unquoted",
  "unquoted-truncated",
  "jsonl",
  "jsonc",
  "json5",
] as const;
export type Document = (typeof DOCUMENTS)[number];
// Damaged inputs may have no reference answer. Use one clean denominator per runner.
export const REFERENCE_CASE = "clean" satisfies Document;
/**
 * Each document's name for a reader who never saw this code: the explorer and the `docs/PRIOR-ART.md`
 * tables both show these, so one input never carries two spellings. Keyed by `Document`, so a new
 * input without a name fails the typecheck instead of showing its key.
 */
export const DOCUMENT_NAMES: Readonly<Record<Document, string>> = {
  clean: "valid JSON",
  truncated: "cut-off JSON",
  unquoted: "unquoted keys",
  "unquoted-truncated": "unquoted keys, cut off",
  jsonl: "JSON Lines",
  jsonc: "JSONC",
  json5: "JSON5",
};
/** What a record can declare a reason for: a single input, or every stream schedule at once. */
export type Input = Document | "stream";

export type Language = "TypeScript" | "JavaScript" | "Rust" | "C" | "C++" | "Python" | "Built-in";
type StreamDelivery = "Frames" | "Final only";
export type Delivery = StreamDelivery | "Tree" | "All roots" | "Per record" | "Visits";

// Equal values do not imply equal lifetimes. A document cursor can visit
// every field without ever giving the caller a tree.
export function deliveryOf(reader: Reader, job: string): Delivery {
  if (reader.delivery) return reader.delivery;
  if (reader.timed.representation === "Visit only") return "Visits";
  if (job !== "jsonl") return "Tree";
  return reader.records ?? "All roots";
}
/** The input type handed to the call: bytes pay for UTF-8 validation, `&str` was validated by its holder. */
export type Form = "JS string" | "Python str" | "&[u8]" | "&str" | "C buffer";

/**
 * What ONE timed call includes, beyond the parse itself. `representation` decides what the caller
 * can use afterwards, the only part that makes two rates answer different questions
 * (`bench/MEASUREMENT.md#comparable-work`); copy and reuse are costs inside the figure, so the
 * view shows the difference wherever it puts them side by side.
 */
export type Timed = {
  /** Shared comparison key. The prose result below can name library-specific types. */
  readonly representation:
    | "Materialized tree"
    | "Source numbers"
    | "Borrowed tree"
    | "Borrowed tape"
    | "Tree with report"
    | "Visit only";
  /**
   * A copy the harness makes because the API demands it (`&mut` input, padding). "twice per call"
   * is a caller copy plus one the library makes internally (simd-json's `to_*_value` and
   * `to_tape*` copy into their own aligned buffer), so it is never paired with a single copy.
   */
  readonly copy: "none" | "per call" | "twice per call" | "once, outside the timing";
  /** State carried from one call to the next. */
  readonly reuse: "nothing" | "parser reused";
  /** What the call builds and the caller can read afterwards. */
  readonly result: string;
};

/** The runner that executes a reader; each emits its own host labels (`baseline.ts` members). */
export type Runner = "js" | "stream" | "python" | "native" | "rust";
/** The JavaScript hosts, by the first word of their run label. */
export const JS_HOSTS = ["bun", "node", "deno", "chromium", "webkit", "workerd"] as const;
/** The JavaScript hosts `baseline.ts` also runs the streaming workload on (a `stream ` runner). */
export const STREAM_HOSTS = ["bun", "node", "deno"] as const;
type JsHost = (typeof JS_HOSTS)[number];

export type Reader = {
  readonly runner: Runner;
  /** The name the runner emits for it (the key it is stored under in `throughput.json`). */
  readonly id: string;
  readonly label: string;
  readonly language: Language;
  /** True for this package's own public calls and its copied engines. */
  readonly ours: boolean;
  /**
   * The reader every ratio on its runner divides by: one per runner (`referenceOf` enforces it).
   * Rust and Python use their standard parser; C++ has none, so RapidJSON is a chosen reference
   * and native ratios bridge to no other runner. Readers of ratios take it from here, never from
   * a runtime name or a table of their own.
   */
  readonly reference?: true;
  /** The package, crate or library whose code runs. */
  readonly library: string;
  /** Where the parsing algorithm comes from: equals `library` except for a copied engine. */
  readonly engine: string;
  /**
   * Ships inside its runtime (`JSON.parse`, Bun's parsers, Python's `json`): no package pin names
   * its version, the run's runtime release does (`versionOf`). Declared, never inferred from a
   * missing pin, so a rival whose pin went missing shows no version instead of the runtime's.
   */
  readonly builtIn?: true;
  /** The name its run label pins its version under, where that differs from `library`. */
  readonly pin?: string;
  /** The exact call timed, as a caller would write it. */
  readonly call: string;
  /** Hover text: what this reader is and when a caller would pick it. */
  readonly about: string;
  /** Stream readers only. Document delivery depends on the input. */
  readonly delivery?: StreamDelivery;
  /** A multi-root reader that releases each tree before the next cannot supply a batch. */
  readonly records?: "Per record";
  readonly form: Form;
  readonly timed: Timed;
  /** Inputs this runner hands the reader; anything else is outside its matrix. */
  readonly inputs: readonly Input[];
  /** JS only: hosts it can run on, with the reason it cannot run elsewhere. Absent = every JS host. */
  readonly hosts?: { readonly only: readonly JsHost[]; readonly why: string };
  /**
   * Inputs outside the job it is built for (another dialect, several records, a damage it does not
   * repair), each saying what it does with them, read from its actual output: throws, or returns
   * something else (the first record only). Not a defect of the reader, so never "wrong": the view
   * shows "not supported" and the hover keeps what it does, so a silent loss stays visible.
   */
  readonly unsupported?: Partial<Record<Input, string>>;
  /** Inputs the runner never hands it although it could read them: open coverage, not a limit. */
  readonly notRun?: Partial<Record<Input, string>>;
  /**
   * Inputs it is built for where it still returns another value than the source's, each saying
   * what it returns. Recovery differs legitimately between libraries, and every speed input is
   * chosen so readers built for it agree (`speed-docs.ts`), so an entry here marks an input that
   * is not common ground for this reader. Only the adapter can report this run's answer.
   */
  readonly differs?: Partial<Record<Input, string>>;
};

// Each sentence says what the reader does with the input, as its own output showed it.
const STRICT = {
  truncated: "Strict JSON parser: throws on a document cut off before its end",
  unquoted: "Strict JSON parser: throws on an unquoted key",
  jsonc: "Strict JSON parser: throws on comments and trailing commas",
  json5: "Strict JSON parser: throws on JSON5 syntax",
} as const satisfies Partial<Record<Input, string>>;
const ONE_ROOT =
  "Reads one document per call and has no multi-record call: throws at the second record";
const FIRST_RECORD =
  "Reads one document per call and has no multi-record call: returns only the first record";
const STRICT_ONE = { ...STRICT, jsonl: ONE_ROOT };
const JSON5_ONLY = {
  truncated: "JSON5 parser: throws on a document cut off before its end",
  jsonl: ONE_ROOT,
};
const NATIVE_STRICT = {
  truncated: STRICT.truncated,
  unquoted: STRICT.unquoted,
  json5: STRICT.json5,
};
const SINGLE = DOCUMENTS.filter((d) => d !== "jsonl");
const PLAIN: Timed = {
  copy: "none",
  reuse: "nothing",
  representation: "Materialized tree",
  result: "JS object tree",
};

const js = (id: string, fields: Partial<Reader> & Pick<Reader, "call" | "about">): Reader => ({
  runner: "js",
  id,
  label: id,
  language: "JavaScript",
  ours: false,
  library: id,
  engine: id,
  form: "JS string",
  timed: PLAIN,
  inputs: DOCUMENTS,
  ...fields,
});

const stream = (
  id: string,
  fields: Partial<Reader> & Pick<Reader, "call" | "about" | "delivery" | "timed">,
): Reader => ({
  runner: "stream",
  id,
  label: id,
  language: "JavaScript",
  ours: false,
  library: id,
  engine: id,
  form: "JS string",
  inputs: ["stream"],
  ...fields,
});

const REPARSE: Timed = {
  representation: "Materialized tree",
  copy: "none",
  reuse: "nothing",
  result: "Whole buffer re-parsed at every frame and once at the end",
};

// Match the whole prefix because crate names and job suffixes can both contain hyphens.
const COPY_ORIGINS = [["port-yy", "yyjson"]] as const;

/** The subject a row spec names: `ours-x+variant:case@chunk` → `ours-x`. */
export const subjectOf = (spec: string) => spec.split(/[:+]/u, 1)[0] ?? spec;

/** The copy prefix and origin library of a bench subject (`port-yy-typed-struct:case`), if it is a copy. */
export function originOf(subject: string): (typeof COPY_ORIGINS)[number] | undefined {
  const name = subjectOf(subject);
  const copy = COPY_ORIGINS.find(([port]) => name === port || name.startsWith(port + "-"));
  if (!copy && name.startsWith("port-"))
    throw new Error(
      `Unknown copy ${name}. Register its origin in COPY_ORIGINS before scheduling it.`,
    );
  return copy;
}

const rust = (
  id: string,
  fields: Partial<Reader> & Pick<Reader, "label" | "call" | "about" | "timed">,
): Reader => {
  const copy = originOf(id);
  return {
    runner: "rust",
    id,
    language: "Rust",
    ours: false,
    library: id,
    engine: id,
    form: "&[u8]",
    inputs: SINGLE,
    ...fields,
    // A copied algorithm belongs to this package even when measured in isolation.
    ...(copy && { ours: true, library: OURS, engine: copy[1] }),
  };
};
const OURS = "partial-json-repair";
/**
 * The id this package's public default call is stored under on every runner that times one (TS
 * `parse`, `createStreamParser`, Rust `parse(&[u8])`): one of its many implementations, never all
 * of them, so a view naming it says which call it is ("Our call"), never just "ours".
 */
export const OUR_CALL_ID = OURS;
const fresh = (
  result: string,
  representation: Timed["representation"] = "Materialized tree",
): Timed => ({ copy: "none", reuse: "nothing", representation, result });

/**
 * A reader's entry for the combined damage, derived from its two single-damage entries rather than
 * written per reader, so the combination can never disagree with the records it combines. A reader
 * not built for unquoted keys meets them first (partial-json returns [{id: 0}], untruncate-json
 * throws); one that reads them stops at the cut (json5 throws at the end). Probed on every
 * JavaScript reader; the capture audit flags any reader whose output contradicts the derivation.
 */
const withCombinedDamage = (r: Reader): Reader => {
  const either = (entries?: Partial<Record<Input, string>>) =>
    entries?.unquoted ?? entries?.truncated;
  const unsupported = either(r.unsupported);
  const differs = unsupported === undefined ? either(r.differs) : undefined;
  if (unsupported !== undefined)
    return { ...r, unsupported: { ...r.unsupported, "unquoted-truncated": unsupported } };
  if (differs !== undefined)
    return { ...r, differs: { ...r.differs, "unquoted-truncated": differs } };
  return r;
};

export const READERS: readonly Reader[] = (
  [
    // JavaScript hosts (`libs.ts`, `compare.ts`); jsonl uses `many` when present, else `parse`.
    js(OURS, {
      label: "parse",
      language: "TypeScript",
      ours: true,
      call: "parse(text), parseMany(text) on JSONL",
      about: "This package's default whole-input parse; on JSONL, parseMany returns every record.",
    }),
    js("JSON.parse", {
      reference: true,
      language: "Built-in",
      builtIn: true,
      library: "JSON.parse",
      engine: "JSON.parse",
      call: "JSON.parse(text)",
      about:
        "The strict parser built into every JavaScript runtime: the reference for each JS host.",
      unsupported: STRICT_ONE,
    }),
    js("jsonrepair", {
      call: "JSON.parse(jsonrepair(text))",
      about:
        "Repairs text to valid JSON, then parses it: two passes. Joins newline-delimited records into one array.",
    }),
    js("partial-json", {
      call: "parse(text, ALL)",
      about: "Completes a truncated document with every allowance on.",
      unsupported: {
        unquoted:
          "Completes cut-off JSON only: stops at the first unquoted key and returns [{id: 0}]",
        jsonc: "Completes cut-off JSON only: returns [] at the first comment",
        json5: "Completes cut-off JSON only: returns [] at the first comment",
        jsonl: FIRST_RECORD,
      },
    }),
    js("best-effort-json-parser", {
      call: "parse(text)",
      about: "Lenient parser returning what it can read.",
      unsupported: { jsonl: FIRST_RECORD },
    }),
    js("json-repair-js", {
      call: "loads(text)",
      about: "Port of Python json_repair.",
      unsupported: { jsonl: FIRST_RECORD },
    }),
    js("untruncate-json", {
      call: "JSON.parse(untruncate(text))",
      about: "Closes a truncated document, then parses it: two passes.",
      unsupported: {
        unquoted: "Only closes a truncated end, then JSON.parse throws on the unquoted keys",
        jsonc: "Only closes a truncated end, then JSON.parse throws on the comments",
        json5: "Only closes a truncated end, then JSON.parse throws on the comments",
        jsonl: "Only closes a truncated end, then JSON.parse throws on the second record",
      },
    }),
    js("repair-json-stream", {
      call: "JSON.parse(repairJson(text))",
      about: "Repairs text to valid JSON, then parses it: two passes.",
    }),
    js("simdjson", {
      label: "simdjson Node binding",
      language: "C++",
      call: "simdjson.parse(text)",
      about: "Node-API binding of C++ simdjson; builds a JS object tree from its result.",
      hosts: {
        only: ["bun", "node", "deno"],
        why: "Node-API native addon: browsers and workerd load no native code",
      },
      unsupported: STRICT_ONE,
    }),
    js("json5", {
      call: "JSON5.parse(text)",
      about: "The JSON5 reference parser.",
      unsupported: JSON5_ONLY,
    }),
    js("jsonc-parser", {
      call: "parse(text)",
      about: "VS Code's JSONC parser: comments and trailing commas.",
      unsupported: {
        unquoted: "JSONC parser: drops every unquoted key (name) and returns the rest",
        json5: "JSONC parser: returns empty objects for rows with single quotes and unquoted keys",
        jsonl: FIRST_RECORD,
      },
    }),
    js("secure-json-parse", {
      call: "parse(text)",
      about: "JSON.parse with prototype-poisoning protection.",
      unsupported: STRICT_ONE,
    }),
    js("json-bigint", {
      call: "JSONbig.parse(text)",
      about: "Strict parser keeping integers past 2^53 exact.",
      unsupported: STRICT_ONE,
    }),
    js("Bun.JSON5", {
      language: "Built-in",
      builtIn: true,
      library: "Bun",
      engine: "Bun",
      call: "Bun.JSON5.parse(text)",
      about: "Bun's built-in JSON5 parser.",
      hosts: { only: ["bun"], why: "Bun built-in" },
      unsupported: JSON5_ONLY,
    }),
    js("Bun.JSONL", {
      language: "Built-in",
      builtIn: true,
      library: "Bun",
      engine: "Bun",
      call: "Bun.JSONL.parse(text)",
      about: "Bun's built-in newline-delimited JSON parser; strict JSON per line.",
      // Its job is many records, one per line: timed on single whole documents it ranks as a
      // slower JSON.parse and answers no question a caller asks.
      inputs: ["jsonl"],
      hosts: { only: ["bun"], why: "Bun built-in" },
      unsupported: {
        ...STRICT,
        truncated: "Strict JSON per line: reads no record from a document cut off before its end",
      },
    }),

    // Streamed documents on Bun, Node and Deno (`stream.ts` SUBJECTS).
    stream(OURS, {
      label: "createStreamParser",
      language: "TypeScript",
      ours: true,
      call: "createStreamParser({ view: sharedView }): feed, snapshot per frame",
      about:
        "This package's incremental parser: a live value at every frame without re-reading earlier chunks.",
      delivery: "Frames",
      timed: fresh("Snapshot at each frame and the final value"),
    }),
    stream("jsonriver", {
      call: "parse(asyncChunks), latest yield per frame",
      about: "Async incremental parser yielding the value so far.",
      delivery: "Frames",
      timed: fresh("Value so far at each yield, mutated in place"),
    }),
    stream("@streamparser/json", {
      call: 'new JSONParser({ paths: ["$"] }).write per chunk',
      about: "Event parser; with the root path it delivers only the finished root.",
      delivery: "Final only",
      timed: fresh("Final root only"),
    }),
    // The SDK readers' ids name a function; `library` names the package whose pin versions it.
    stream("ai parsePartialJson", {
      library: "ai",
      engine: "ai",
      call: "await parsePartialJson(buffer) per frame",
      about: "Vercel AI SDK: re-parses the accumulated text at every frame.",
      delivery: "Frames",
      timed: REPARSE,
    }),
    stream("openai partialParse", {
      library: "openai",
      engine: "openai",
      call: "partialParse(buffer) per frame",
      about: "OpenAI SDK: re-parses the accumulated text at every frame.",
      delivery: "Frames",
      timed: REPARSE,
    }),
    stream("anthropic partialParse", {
      library: "@anthropic-ai/sdk",
      engine: "@anthropic-ai/sdk",
      call: "partialParse(buffer) per frame",
      about: "Anthropic SDK: re-parses the accumulated text at every frame.",
      delivery: "Frames",
      timed: REPARSE,
    }),
    stream("partial-json", {
      call: "parse(buffer, ALL) per frame",
      about: "Re-parses the accumulated text at every frame.",
      delivery: "Frames",
      timed: REPARSE,
    }),

    // Python (`python/runner.py`).
    {
      runner: "python",
      id: "json",
      reference: true,
      label: "json.loads",
      language: "Python",
      ours: false,
      builtIn: true,
      library: "json (stdlib)",
      engine: "json (stdlib)",
      call: "json.loads(text)",
      about: "Python's standard strict parser: the Python reference.",
      form: "Python str",
      timed: fresh("Python object tree"),
      inputs: DOCUMENTS,
      unsupported: STRICT_ONE,
    },
    {
      runner: "python",
      id: "json_repair",
      label: "json_repair.loads",
      language: "Python",
      ours: false,
      library: "json_repair",
      engine: "json_repair",
      call: "json_repair.loads(text)",
      about: "The most used Python repairer for model output.",
      form: "Python str",
      timed: fresh("Python object tree"),
      inputs: DOCUMENTS,
      // Its own policy once it meets an unquoted key: the numbers after it come back as strings.
      differs: {
        unquoted: 'Returns numbers as strings ("id": "0") once it meets an unquoted key',
        json5: 'Returns numbers as strings ("id": "0") once it meets an unquoted key',
        "unquoted-truncated":
          'Returns numbers as strings ("id": "0") once it meets an unquoted key',
      },
      unsupported: {
        jsonl:
          "Reads one document per call and has no multi-record call: returns only the last record",
      },
    },

    // C and C++ (`native/runner.cpp`): clean, jsonc through each library's own flags, jsonl one
    // record per call (simdjson through its multi-document stream).
    {
      runner: "native",
      id: "yyjson",
      records: "Per record",
      label: "yyjson",
      language: "C",
      ours: false,
      library: "yyjson",
      engine: "yyjson",
      call: "yyjson_read(text, len, flags) then yyjson_doc_free; per line on JSONL",
      about:
        "C parser building an immutable document per call. JSONC through ALLOW_COMMENTS and ALLOW_TRAILING_COMMAS; JSONL one record per call, split inside the timing.",
      form: "C buffer",
      timed: fresh("yyjson document, freed each call"),
      inputs: DOCUMENTS,
      unsupported: NATIVE_STRICT,
    },
    {
      // The origin of this crate's yyjson copy doing the copy's work: numbers kept as source
      // text. Valid JSON only, the one input the copy is measured on.
      runner: "native",
      id: "yyjson raw numbers",
      label: "yyjson, raw numbers",
      language: "C",
      ours: false,
      library: "yyjson",
      engine: "yyjson",
      call: "yyjson_read(text, len, YYJSON_READ_NUMBER_AS_RAW) then yyjson_doc_free",
      about:
        "yyjson keeping every number as its source text, the work this crate's yyjson copy does, so the two compare like with like.",
      form: "C buffer",
      timed: fresh("yyjson document, numbers as source text, freed each call", "Source numbers"),
      inputs: ["clean"],
    },
    {
      runner: "native",
      id: "rapidjson",
      records: "Per record",
      reference: true,
      label: "RapidJSON",
      language: "C++",
      ours: false,
      library: "RapidJSON",
      engine: "RapidJSON",
      // `NATIVE_LABEL` pins it by its repository's name.
      pin: "rapidjson",
      call: "Document d; d.Parse<flags>(text, len); per line on JSONL",
      about:
        "C++ DOM parser: a new Document per call. The native reference. JSONC through kParseCommentsFlag and kParseTrailingCommasFlag; JSONL one record per call, split inside the timing.",
      form: "C buffer",
      timed: fresh("RapidJSON Document"),
      inputs: DOCUMENTS,
      unsupported: NATIVE_STRICT,
    },
    {
      runner: "native",
      id: "simdjson",
      label: "simdjson DOM",
      records: "Per record",
      language: "C++",
      ours: false,
      library: "simdjson",
      engine: "simdjson",
      call: "parser.parse(padded), parser.parse_many(padded) on JSONL, one reused dom::parser",
      about:
        "C++ SIMD parser. Its padded input is made once outside the timing and one parser is reused: lighter per-call work than a reader copying or allocating per call.",
      form: "C buffer",
      timed: {
        copy: "once, outside the timing",
        reuse: "parser reused",
        representation: "Borrowed tape",
        result: "DOM tape",
      },
      inputs: DOCUMENTS,
      unsupported: STRICT,
    },
    {
      runner: "native",
      id: "simdjson ondemand",
      label: "simdjson On-Demand",
      language: "C++",
      ours: false,
      library: "simdjson",
      engine: "simdjson On-Demand",
      call: "parser.iterate(padded), iterate_many on JSONL, then a walk over every value",
      about:
        "Visits every key and value without retaining a tree. The check records the same visits outside timing. Padded once, one parser reused.",
      form: "C buffer",
      timed: {
        copy: "once, outside the timing",
        reuse: "parser reused",
        representation: "Visit only",
        result: "Every value visited, nothing retained",
      },
      inputs: DOCUMENTS,
      unsupported: STRICT,
    },

    // Rust document and stream calls in rust/bench/src/throughput.rs.
    rust(OURS, {
      label: "parse",
      ours: true,
      call: "parse(&[u8])",
      about:
        "This crate's default whole-input parse: picks its reader per input (yyjson copy, its recovery loop or the scanner) and recovers damage.",
      // The engines that do the work, which a reader can look up; a dispatch word ("automatic",
      // "by root kind") named nothing they knew.
      engine: "yyjson copy, its recovery loop or scanner",
      timed: fresh("Document", "Source numbers"),
    }),
    rust("ours-str", {
      label: "parse",
      ours: true,
      library: OURS,
      engine: "yyjson copy, its recovery loop or scanner",
      call: "parse(&str)",
      about: "The same parse on a &str: UTF-8 already proven by the caller's type.",
      form: "&str",
      timed: fresh("Document", "Source numbers"),
    }),
    rust("ours-converted", {
      label: "parse, numbers converted",
      ours: true,
      library: OURS,
      engine: "yyjson copy",
      call: "AzaJsonParser { numbers: WHILE_PARSING, ..strict() }.parse(&[u8])",
      about:
        "Strict JSON with each number converted while parsing, for a caller who uses most of them. A number no double holds exactly keeps its text.",
      timed: fresh("Document, numbers converted"),
      unsupported: {
        ...STRICT,
        truncated: "Strict JSON by contract: returns an error on damaged input",
        unquoted: "Strict JSON by contract: returns an error on damaged input",
      },
    }),
    rust("port-yy", {
      label: "yyjson copy",
      call: "yy::parse(&[u8], usize::MAX)",
      about:
        "This crate's Rust copy of yyjson's reader, called directly (no dispatch, no recovery).",
      timed: fresh("yy document", "Source numbers"),
      unsupported: STRICT,
    }),
    rust("serde_json", {
      reference: true,
      label: "serde_json",
      call: "serde_json::from_slice::<Value>(&[u8])",
      about: "The standard Rust JSON crate: the Rust reference.",
      timed: fresh("serde_json::Value tree"),
      unsupported: STRICT,
    }),
    rust("serde_json str", {
      label: "serde_json",
      library: "serde_json",
      engine: "serde_json",
      call: "serde_json::from_str::<Value>(&str)",
      about: "serde_json on a &str.",
      form: "&str",
      timed: fresh("serde_json::Value tree"),
      unsupported: STRICT,
    }),
    rust("sonic-rs", {
      label: "sonic-rs",
      call: "sonic_rs::from_slice::<sonic_rs::Value>(&[u8])",
      about: "SIMD Rust parser.",
      timed: fresh("sonic_rs::Value tree"),
      unsupported: STRICT,
    }),
    rust("sonic-rs str", {
      label: "sonic-rs",
      library: "sonic-rs",
      engine: "sonic-rs",
      call: "sonic_rs::from_str::<sonic_rs::Value>(&str)",
      about: "sonic-rs on a &str.",
      form: "&str",
      timed: fresh("sonic_rs::Value tree"),
      unsupported: STRICT,
    }),
    rust("simd-json", {
      label: "simd-json",
      call: "simd_json::to_borrowed_value(&mut input.to_vec())",
      about:
        "Unescapes in place. The caller copies the input, then the parser copies it into fresh internal buffers. Compare buffer reuse and tape construction separately.",
      timed: {
        copy: "twice per call",
        reuse: "nothing",
        representation: "Borrowed tree",
        result: "BorrowedValue tree borrowing the copy",
      },
      unsupported: STRICT,
    }),
    rust("simd-json reused", {
      label: "simd-json, buffers reused",
      library: "simd-json",
      engine: "simd-json",
      call: "simd_json::to_borrowed_value_with_buffers(&mut input.to_vec(), &mut buffers)",
      about:
        "The simd-json row with its internal buffers kept across calls: the first rung of a ladder that removes one cost per row on the way to the simdjson DOM row's work.",
      timed: {
        copy: "twice per call",
        reuse: "parser reused",
        representation: "Borrowed tree",
        result: "BorrowedValue tree borrowing the copy",
      },
      unsupported: STRICT,
    }),
    rust("simd-json tape", {
      label: "simd-json tape",
      library: "simd-json",
      engine: "simd-json",
      call: "simd_json::to_tape_with_buffers(&mut input.to_vec(), &mut buffers)",
      about:
        "simd-json's tape (the simdjson DOM's result shape) instead of a tree, buffers reused; the input is still copied by the caller and again inside.",
      timed: {
        copy: "twice per call",
        reuse: "parser reused",
        representation: "Borrowed tape",
        result: "Tape borrowing the copy",
      },
      unsupported: STRICT,
    }),
    rust("simd-json tape padded", {
      label: "simd-json tape, padded",
      library: "simd-json",
      engine: "simd-json",
      call: "simd_json::fill_tape_padded(&mut padded, len, &mut buffers, &mut tape)",
      about:
        "The closest simd-json gets to the simdjson DOM row: one memcpy per call into a reused padded buffer, buffers and tape reused. The copy cannot move outside the timing because simd-json unescapes strings in place.",
      timed: {
        copy: "per call",
        reuse: "parser reused",
        representation: "Borrowed tape",
        result: "Tape borrowing the padded copy",
      },
      unsupported: STRICT,
    }),
    rust("jiter", {
      label: "jiter",
      call: "jiter::JsonValue::parse(&[u8], false)",
      about: "pydantic's Rust parser.",
      timed: fresh("JsonValue tree", "Borrowed tree"),
      unsupported: STRICT,
    }),
    rust("json5", {
      label: "serde_json5",
      library: "serde_json5",
      engine: "serde_json5",
      call: "serde_json5::from_slice::<serde_json::Value>(&[u8])",
      about: "JSON5 parser for serde.",
      timed: fresh("serde_json::Value tree"),
      unsupported: { truncated: JSON5_ONLY.truncated },
    }),
    rust("struson", {
      label: "struson",
      call: "SimpleJsonReader::new(&[u8]).read_deserialize::<serde_json::Value>()",
      about: "Streaming-capable reader; here deserialising one whole document.",
      timed: fresh("serde_json::Value tree"),
      unsupported: STRICT,
    }),
    rust("tinyjson", {
      label: "tinyjson",
      call: "str::from_utf8 then parse::<tinyjson::JsonValue>()",
      about: "Small dependency-free parser.",
      timed: fresh("tinyjson::JsonValue tree"),
      unsupported: STRICT,
    }),
    ...(
      [
        ["parse_many bytes", "parse_many", OURS, "parse_many(&[u8]).collect()", "&[u8]"],
        ["parse_many str", "parse_many", OURS, "parse_many(&str).collect()", "&str"],
        [
          "serde_json stream",
          "serde_json stream",
          "serde_json",
          "Deserializer::from_slice(&[u8]).into_iter::<Value>()",
          "&[u8]",
        ],
        [
          "serde_json stream str",
          "serde_json stream",
          "serde_json",
          "Deserializer::from_str(&str).into_iter::<Value>()",
          "&str",
        ],
        [
          "sonic-rs stream",
          "sonic-rs stream",
          "sonic-rs",
          "Deserializer::from_slice(&[u8]).into_stream::<Value>()",
          "&[u8]",
        ],
        [
          "struson roots",
          "struson",
          "struson",
          "JsonStreamReader with allow_multi_top_level_values",
          "&[u8]",
        ],
        ["jiter lines", "jiter", "jiter", "split on \\n, JsonValue::parse per line", "&[u8]"],
      ] as const
    )
      // Each row states its library; nothing is read back out of a label.
      .map(([id, label, library, call, form]) =>
        rust(id, {
          label,
          ours: library === OURS,
          library,
          engine: library === OURS ? "automatic" : library,
          call,
          about:
            library === OURS
              ? "This crate's multi-root parse: every record, damaged ones recovered."
              : "Every root of the input, retained.",
          form,
          inputs: ["jsonl"],
          timed: fresh(
            "Every root retained",
            library === OURS
              ? "Source numbers"
              : library === "jiter"
                ? "Borrowed tree"
                : "Materialized tree",
          ),
        }),
      ),
    rust("simd-json lines", {
      label: "simd-json",
      library: "simd-json",
      engine: "simd-json",
      call: "split on \\n, to_owned_value(&mut line.to_vec()) per line",
      about: "simd-json has no multi-root call: the caller splits lines and copies each one.",
      inputs: ["jsonl"],
      timed: {
        copy: "per call",
        reuse: "nothing",
        representation: "Materialized tree",
        result: "Every root retained as OwnedValue",
      },
    }),
    ...(
      [
        ["final bytes", "Stream", "Final only", "&[u8]"],
        ["final str", "Stream", "Final only", "&str"],
        ["viewed bytes", "Viewed stream", "Frames", "&[u8]"],
        ["viewed str", "Viewed stream", "Frames", "&str"],
      ] as const
    ).map(([id, label, delivery, form]) =>
      rust(id, {
        label,
        ours: true,
        library: OURS,
        engine: "automatic",
        call:
          delivery === "Frames"
            ? "AzaJsonStreamParser::viewed(): feed, view per frame"
            : "AzaJsonStreamParser: feed every chunk, end",
        about:
          delivery === "Frames"
            ? "This crate's stream with a live view read at every frame."
            : "This crate's stream delivering only finished roots: no intermediate value.",
        delivery,
        form,
        inputs: ["stream"],
        timed: fresh(
          delivery === "Frames" ? "View per frame and the final root" : "Final root only",
          "Source numbers",
        ),
      }),
    ),
  ] satisfies Reader[]
).map((reader) => withCombinedDamage(reader));

/**
 * The one reader of a run label (`stream bun 1.4.5`, `rust 1.97.1`, `native yyjson 0.13.0 …`),
 * the key `baseline.ts` runners report and `throughput.json` stores rows under. Every consumer
 * (audit, route proof, explorer) asks this instead of splitting the label itself, because separate
 * splits disagree on details such as whether the `stream ` prefix belongs to the family.
 */
export function hostOf(label: string): {
  readonly runner: Runner | undefined;
  /** The runtime or language family: `bun`, `node`, `webkit`, `rust`, `python`, `native`. */
  readonly family: string;
  /** The runtime's own version (`1.4.5`, `3.14`); empty where the label names none (`native`). */
  readonly release: string;
  /**
   * Library versions the run pinned, by the name the label gives them (`json_repair`, `yyjson`).
   * The label grammar is `[stream] family [release] (name version)*`: one runner can time several
   * libraries (the native build pins three), so a pin belongs to one library, never to every row of
   * the run.
   */
  readonly pins: Readonly<Record<string, string>>;
} {
  const streamed = label.startsWith("stream ");
  const [family = label, ...tail] = (streamed ? label.slice("stream ".length) : label).split(" ");
  // An odd count means a runtime release leads the pairs (`python 3.14 json_repair 0.63.5`).
  const release = tail.length % 2 === 1 ? (tail.shift() ?? "") : "";
  const pins: Record<string, string> = {};
  for (let i = 0; i + 1 < tail.length; i += 2) pins[tail[i] ?? ""] = tail[i + 1] ?? "";
  const runner: Runner | undefined = streamed
    ? (STREAM_HOSTS as readonly string[]).includes(family)
      ? "stream"
      : undefined
    : (JS_HOSTS as readonly string[]).includes(family)
      ? "js"
      : family === "python" || family === "native" || family === "rust"
        ? family
        : undefined;
  return { runner, family, release, pins };
}

/**
 * Package pins at the revision a sample was measured at (`git show <revision>:<file>`), so a row is
 * labelled with the version that ran, not today's: a pin can move between a capture and its view.
 * Read by the report builder; the page receives this already resolved.
 */
export type Pins = {
  readonly revision: string;
  /** `bench/prior-art/package.json` dependencies: every JavaScript rival. */
  readonly npm: Readonly<Record<string, string>>;
  /** `rust/bench/Cargo.lock`: every Rust rival crate (several locked versions joined by ", "). */
  readonly crates: Readonly<Record<string, string>>;
};

/**
 * The version of the library `reader` ran on `host`, from the one owner that pinned it: this
 * package's revision, the runtime release for a built-in, the run label's own pin (native, Python),
 * else the JavaScript or Rust lock at the measured revision. Empty when no owner names it, which
 * `test/throughput-scope.test.ts` refuses for every registered reader.
 */
export function versionOf(reader: Reader, host: string, pins: Pins): string {
  if (reader.ours) return pins.revision;
  const run = hostOf(host);
  if (reader.builtIn) return run.release;
  const named = reader.pin ?? reader.library;
  // One source per runner, never a chain: `simdjson` is both a native library and an npm binding,
  // so a fallback would label the C++ rows with the Node binding's version.
  const source =
    reader.runner === "rust"
      ? pins.crates
      : reader.runner === "js" || reader.runner === "stream"
        ? pins.npm
        : run.pins;
  return source[named] ?? "";
}

/** The runner a host's rows come from. */
export const runnerOf = (host: string): Runner | undefined => hostOf(host).runner;

/**
 * Readers a runner on `host` owes observations for: every record of its
 * runner that can load there. The route proof and the audit share this one obligation, so a
 * reader added to the records is owed by both at once and no second list can fall behind.
 */
export function readersOn(host: string): Reader[] {
  const { runner, family } = hostOf(host);
  return READERS.filter((r) => r.runner === runner && !unloadable(r, family));
}

export const jobsOf = (reader: Reader): string[] =>
  reader.inputs.flatMap((input) => (input === "stream" ? STREAM_JOBS : [input]));

/**
 * Each reader of one runner and the documents its record owes, sent to runners written in other
 * languages so they time exactly what the schedule owes; a document list kept in their own code
 * drifted from the record and the audit refused a whole capture for it.
 */
export const owedBy = (runner: Reader["runner"]): Record<string, string[]> =>
  Object.fromEntries(READERS.filter((r) => r.runner === runner).map((r) => [r.id, jobsOf(r)]));

const byKey = new Map(READERS.map((r) => [r.runner + " " + r.id, r]));
/** The record for a reader a host emitted, or undefined when nobody registered it. */
export const readerOf = (host: string, id: string): Reader | undefined =>
  byKey.get((runnerOf(host) ?? "") + " " + id);

/**
 * Why a throughput cell has no rate: the kinds of the shared verdict vocabulary (`verdicts.ts`)
 * this audit can tell apart, so the explorer names them exactly as the cost tab does.
 */
export type Absence = {
  readonly kind: Extract<
    Verdict,
    "not supported" | "not run" | "unexplained" | "duplicate" | "unverified" | Rejection
  >;
  /** Shared by every cell excluded for the same cause: views fold cells by it, so never put a per-cell figure in it. */
  readonly why: string;
  /** MB/s the run measured before the audit excluded it; absent when nothing was timed. Kept apart from `why` so one cause stays one line. */
  readonly recorded?: number;
  /** What the run saw in this cell (an error line, a differing path), kept apart from `why` for the same reason. */
  readonly seen?: string;
};

/**
 * Where every `baseline.ts` run leaves its MB/s cells, relative to the repository root. In
 * `evidence/`, never `rust/target`: a capture costs minutes of measuring, and `rust/target` is
 * deleted whole by `clean-generated.sh` and on every Rust toolchain change (`scripts/rust/cargo.ts`).
 */
export const THROUGHPUT_FILE = "evidence/throughput.json";

type Rejection = Extract<Verdict, "call failed" | "answer differs" | "prefix differs" | "unusable">;
/**
 * A rejection with what the run saw: the first line of the error, or the first differing path with
 * the expected and the actual value. The bare verdict alone left a reader asking "differs how?";
 * the text is per cell, so it travels beside the verdict and never into `Absence.why`.
 */
export type SeenRejection = { verdict: Rejection; seen: string };
export type Observation = number | Rejection | SeenRejection | { rate: number; frames: number };
export const rateOfSample = (sample: Observation | null | undefined) =>
  typeof sample === "number"
    ? sample
    : typeof sample === "object" && sample !== null && "rate" in sample
      ? sample.rate
      : undefined;
/** What the run saw for a rejected sample, where its runner kept it. */
export const seenOfSample = (sample: Observation | null | undefined) =>
  typeof sample === "object" && sample !== null && "seen" in sample ? sample.seen : undefined;
/** The rejection a sample records, with or without what the run saw. */
export const verdictOfSample = (sample: Observation | null | undefined) =>
  typeof sample === "string"
    ? sample
    : typeof sample === "object" && sample !== null && "verdict" in sample
      ? sample.verdict
      : undefined;

/**
 * Each attempted cell emits MB/s or its observed rejection. Omission is a separate gap.
 *
 * Cells are keyed by any job name, not only a {@link Document}: other runners (`stream.ts`, the
 * native and Python runners) emit workloads of their own beside the shared `clean` reference.
 *
 * Owned here, not beside the timing kernel in `speed-docs.ts`: that module imports the built
 * package (`dist/`), and even a type-only import of it makes the type checker load it, so the
 * root project (`tsconfig.typecheck.json`, which promises no dependency on `dist/`) failed on a
 * tree without a build whenever a test reached this shape through `inspection.ts`.
 */
export type Emitted = {
  readonly runtime: string;
  readonly rates: Readonly<Record<string, Readonly<Record<string, Observation | undefined>>>>;
};

export type Rate = {
  job: string;
  name: string;
  rate: number | null;
  samples?: (Observation | null)[];
  absent?: Absence;
};

export function declaredGap(reader: Reader, job: string): Absence | undefined {
  const input = inputOf(job);
  const unsupported = reader.unsupported?.[input];
  const differs = reader.differs?.[input];
  const skipped = reader.notRun?.[input];
  if (unsupported) return { kind: "not supported", why: unsupported };
  if (differs) return { kind: "unverified", why: "Previously observed difference. " + differs };
  if (skipped) return { kind: "not run", why: skipped };
  return undefined;
}

export type Sample = {
  /** Absent in older captures. A surviving release cannot vouch for another. */
  scheduled?: string[];
  forks?: number;
  bytes: Record<string, number>;
  runs: Record<string, Rate[]>;
  gaps: Record<string, string>;
};

/** The registry rule every unregistered reader is reported with; capture refuses it. */
export const UNREGISTERED =
  "Unregistered reader: add its record to READERS in bench/prior-art/inspection-scope.ts, with its timed work and the inputs it does not support";

/** The input kind a job name belongs to: every stream job (`stream-<size>-c<chunk>`) is "stream". */
export const inputOf = (job: string): Input =>
  job.startsWith("stream-") ? "stream" : (job as Document);

/** Whether the record limits `reader` to runtimes other than `family`. */
export const unloadable = (reader: Reader, family: string): boolean =>
  reader.hosts !== undefined && !(reader.hosts.only as readonly string[]).includes(family);

/**
 * Who owns a reader's code, the one owner of that fact for every view (bands, colours, filters,
 * matrix splits, History's Best rival): `ours` is every implementation in this package, its copies
 * of rival engines included, and `rival` is another library. A copy is ours from the moment it is
 * in the tree (maintainer ruling, `rust/docs/rival-copies.md`), so there is no third side: whether
 * a row times the public call or a copy measured apart is a different axis, already carried by the
 * record (`originOf`, and a copy's label and Call say "copy"). A three-sided ours/port/rival model
 * set our own copies against ours and was rejected.
 */
export type Side = "ours" | "rival";
export const sideOf = (reader: Reader): Side => (reader.ours ? "ours" : "rival");

/**
 * The reader id every ratio on `runner` divides by. Stream hosts time their host's `JSON.parse`
 * as the reference but emit no row for it, so they share the JavaScript runner's reference.
 */
export function referenceOf(runner: Runner): string {
  const found = READERS.filter(
    (r) => r.reference && r.runner === (runner === "stream" ? "js" : runner),
  );
  if (found.length !== 1 || found[0] === undefined)
    throw new Error(`${runner}: ${found.length} reference readers, want exactly one`);
  return found[0].id;
}
