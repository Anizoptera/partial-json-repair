// SPDX-License-Identifier: Apache-2.0

/**
 * Record TypeScript observations for comparison under the same explicit options.
 *
 * `bun scripts/corpus/record.ts [--write] [--out <file>]`. Without either it reports what it would
 * produce, so the cost of a policy change here is visible before it is accepted. Importing it
 * records in memory: `verify.ts` and `check-async.ts` read the exported `contract`.
 *
 * **Every row names its options as RESOLVED VALUES, never a preset and never "the default".** The
 * presets are mostly empty objects — `LLM_BALANCED` is literally `{}` — so a row recorded under one
 * would carry no options at all and the port would fall through to ITS defaults, which is the
 * silent way two implementations agree on paper and differ in fact. Store each resolved profile once
 * in the header and reference it by index.
 *
 * **Only the compact baseline prunes equal answers.** Recording every option against
 * every input multiplies the corpus by the option space for rows that mostly repeat; recording none
 * leaves the port's policy table pinned by nothing. Pruning sees only TypeScript. An omitted
 * variant cannot establish whether Rust would have changed its answer.
 */
import { createHash } from "node:crypto";
import { readFileSync, writeFileSync } from "node:fs";
import { availableParallelism } from "node:os";
import { isDeepStrictEqual } from "node:util";
import { isMainThread, parentPort, Worker, workerData } from "node:worker_threads";

import { DEFAULT_OPTIONS, RECOVERY_FLAG, resolveOptions } from "../../src/options";
import { COMPAT, LLM_BALANCED, LLM_FULL, STRICT } from "../../src/presets";
import { scan } from "../../src/scan-collect";
import { ANY, ANY_DEPTH, indexRange, keyMatch, valueMatch } from "../../src/index";
import type { AzaJsonSwitchableRepair } from "../../src/types";

import type { Case } from "./observe";
import { observeCase, REQUIRED_COVERAGE, toHex } from "./observe";
import type { CorpusOptions } from "./profile";
import { featuresOf, resolvedProfile } from "./profile";
import { encodeWildcards, type ContractHeader } from "./selectors";

/** The input banks, in the order they are read; the contract is generated from these alone. */
const BANKS = ["corpus.jsonl", "seeds.jsonl"] as const;
const corpusFile = (name: string): URL => new URL(`../../corpus/${name}`, import.meta.url);

/**
 * Split every offset of a SHORT input: a resumption defect is position-dependent, and the ones this
 * package has actually had appeared only at particular offsets — a comment logged twice, a number
 * losing its digits to compaction. Longer inputs would multiply the corpus without reaching another
 * code path, since every interesting boundary is within a token of a short input's own.
 */
const SPLIT_MAX = 64;

/**
 * Recording asks for diagnostics and locations even though the shipped default does not.
 *
 * MEASURED, and it is why this is spelled out rather than left at the preset: with the presets as
 * written — `LLM_BALANCED` is `{}` — every row observed values only, and changing a confidence
 * penalty in `src/types.ts` moved NOTHING in the corpus. Repairs, errors, confidence and positions
 * are the package's other half, so a port could get all of them wrong and stay green. `#quiet` below
 * keeps the default path recorded too, which is also the only route that reaches `JSON.parse`.
 */
const reporting = (options: RecordOptions): RecordOptions => ({
  ...options,
  diagnostics: true,
  locations: true,
});

/**
 * Option sets tried beyond the baseline, each kept per input only where it changes the answer.
 *
 * The three presets move the RECOVERY policy — six coarse flags and `maxErrors` — and for a long
 * time they were the whole list, which left every profile fixing `maxDepth`, `maxScalar`,
 * `maxDiagnostics`, `exactNumbers`, `nullPrototype`, `customDangerousKeys` and two of the three
 * `onDangerousKey` dispositions. A corpus that never varies an option cannot tell a port that
 * honours it from one that ignores it, and the score stays green either way: measured, a probe over
 * exactly these axes put the Rust port at 4 of 12 on `parse`, including `repair` re-emitting a
 * dangerous key that `parse` had dropped. Four of these are the bounds `SECURITY.md` promises
 * consumers, so an unwatched axis here is an unwatched promise.
 *
 * Values are chosen to BIND on inputs the bank already holds rather than to be round: a variant that
 * changes nothing is pruned and pins nothing.
 */
// Skip-only uses ordinary value streams; a select+skip witness exercises another constructor.
const SKIP_A = { skip: [["a"]] } as const satisfies CorpusOptions;
const SKIP_VARIANTS = [
  ["skip", SKIP_A],
  ["strictskip", { ...STRICT, ...SKIP_A }],
] as const satisfies readonly (readonly [string, CorpusOptions])[];

const SELECTION_VARIANTS = [
  ["selectany", { select: [[ANY]] }],
  // Dropping a completed member must consume its placement state before the next selected sibling.
  ["select-drop", { select: [[ANY]], onDangerousKey: "drop" }],
  ["selectdeep", { select: [[ANY_DEPTH, "a"]] }],
  [
    "selectpattern",
    { select: [[ANY_DEPTH, keyMatch({ suffix: "a" })], [keyMatch({ contains: "b" })]] },
  ],
  [
    "selectvalue",
    {
      select: [
        [ANY_DEPTH, valueMatch({ contains: "a" })],
        [ANY_DEPTH, valueMatch({ equals: "1" })],
      ],
    },
  ],
  ["selectrange", { select: [[ANY_DEPTH, indexRange({ from: 1, to: 3 })]] }],
  ["select-occurrences", { select: [[ANY_DEPTH, "a"]], occurrences: true }],
  ["selectroot", { select: [[]] }],
  ["select-skip", { select: [["a", ANY]], skip: [["a", "b"]] }],
] as const satisfies readonly (readonly [string, CorpusOptions])[];

// COMPAT enables several readings together. Isolate each one on the same input.
// Schema switches instead need a projection and are exercised with schema seeds.
const switches = Object.entries(DEFAULT_OPTIONS.recover).filter(([k]) => !k.startsWith("schema-"));
const optIns = switches
  .filter(([, on]) => !on)
  .map(([kind]) => [kind, reporting({ recover: { [kind]: true } })] as const);
const enabledKinds = switches
  .filter(([, on]) => on)
  .map(([kind]) => kind as AzaJsonSwitchableRepair);
const enabled = new Set<string>(enabledKinds);

const STREAM_SELECTION_VARIANTS = [
  ...SELECTION_VARIANTS,
  ...SKIP_VARIANTS,
  ["object-only", { objectOnly: true }],
  ["required-id", { requiredKeys: ["id"] }],
  ["summary", { summary: true }],
  ["summary-buffer", { summary: true, maxBuffer: 8 }],
  ["summary-errors", { summary: true, maxErrors: 1 }],
  ["scalar", { maxScalar: 8 }],
  ["scalar-failfast", { maxScalar: 8, failFast: true }],
  // `maxRetained` defaults to `maxBuffer` and would bind first; lifted, the carry bound is alone.
  ["buffer", { maxBuffer: 16, maxRetained: 1 << 20 }],
  ["buffer-failfast", { maxBuffer: 16, maxRetained: 1 << 20, failFast: true }],
  ["refused-key", { recover: { "unquoted-key": false } }],
  // Opt-in: script escapes kept as their source text, reported as invalid escapes; an escape a
  // chunk edge cuts must be kept whole too, so the profile is a stream one (its seed is chunked).
  ["keepescapes", { keepScriptEscapes: true }],
  ["fragments", { select: [[ANY_DEPTH, "a"]], fragments: true }],
  ["fragments-value", { select: [[ANY_DEPTH, valueMatch({ prefix: "a" })]], fragments: true }],
  ["fragments-suffix", { select: [[ANY_DEPTH, "a"]], fragments: true, cutSuffix: true }],
  // Original spelling, quotes and escapes kept; its end names the type the token turned out to be.
  ["source-fragments", { select: [[ANY_DEPTH, "a"]], fragments: "source" }],
  ["source-root", { select: [[]], fragments: "source" }],
  ["retained", { maxBuffer: 1024, maxRetained: 8 }],
  ["retained-failfast", { maxBuffer: 1024, maxRetained: 8, failFast: true }],
  ["select-retained", { select: [[ANY_DEPTH, "a"]], maxBuffer: 1024, maxRetained: 8 }],
  ["summary-selectdeep", { select: [[ANY_DEPTH, "a"]], summary: true }],
  ["summary-fragments", { select: [[ANY_DEPTH, "a"]], fragments: true, summary: true }],
  ["view", { view: "owned" }],
  ["view-skip", { ...SKIP_A, view: "owned" }],
  ["view-selectdeep", { select: [[ANY_DEPTH, "a"]], view: "owned" }],
  // The suffix is grafted onto each snapshot copy, a path no whole-input variant reaches.
  ["view-suffix", { view: "owned", cutSuffix: true }],
  ["view-suffix-units", { view: "owned", cutSuffix: '\uD800"\n\uDC00' }],
  // A view of a root a limit cut must name the limit, live and after delivery, selected or not.
  ["depth", { maxDepth: 3 }],
  ["view-depth", { view: "owned", maxDepth: 3 }],
  ["view-selectdeep-depth", { select: [[ANY_DEPTH, "a"]], view: "owned", maxDepth: 3 }],
  // Delivered fragments release content; a held decoder tail must still obey the storage bound.
  ["fragments-retained", { select: [[ANY_DEPTH, "a"]], fragments: true, maxRetained: 8 }],
] as const satisfies readonly (readonly [string, CorpusOptions])[];

const VARIANTS: readonly (readonly [string, CorpusOptions])[] = [
  ["strict", STRICT],
  ["compat", COMPAT],
  // Reaching the limit cuts by default; only `failFast` turns it into `limit-reached`.
  ["depth", { maxDepth: 3 }],
  ["depth-failfast", { maxDepth: 3, failFast: true }],
  ["scalar", { maxScalar: 8 }],
  ["scalar-failfast", { maxScalar: 8, failFast: true }],
  ["diagcap", { maxDiagnostics: 1 }],
  ["exact", { exactNumbers: true }],
  // Opt-in: only this profile records cleaned keys and strings (`unsafe-text`).
  ["safetext", { safeText: true }],
  ["suffix", { cutSuffix: true }],
  ["suffix-units", { cutSuffix: '\uD800"\n\uDC00' }],
  ["nullproto", { nullPrototype: true }],
  ["reject", { onDangerousKey: "reject" }],
  // `a` rather than an invented key: it is the commonest key in the bank, so the exact-match path
  // is exercised without a seed written only to feed this row.
  ["customkey", { customDangerousKeys: ["a"], onDangerousKey: "drop" }],
  ["object-only", { objectOnly: true }],
  ["required-id", { requiredKeys: ["id"] }],
  // Keep the selection table whole so every new combination reaches fixed and streaming inputs.
  ...SELECTION_VARIANTS,
  // Key policy governs members a selection does not build: a port that applies it only to built
  // objects returns `ok` here where the whole candidate is refused.
  [
    "selectrefuse",
    { select: [[ANY]], onDangerousKey: "reject", recover: { "duplicate-key": false } },
  ],
  ...SKIP_VARIANTS,
];

export type Row = Omit<Case, "options"> & {
  readonly p: number;
  readonly requested?: unknown;
  readonly observed: Record<string, string>;
};

type RecordOptions = CorpusOptions;

// Rows reuse a few dozen option sets, and resolving one per row was a fifth of recording time.
// One shared object per set also lets `observe.ts` cache its coverage by identity.
// Structured cloning preserves object references. Transfer the encoded profile once per worker,
// even when thousands of rows use it. The resolved options may contain non-cloneable symbols.
type Profile = { wire: { text: string; requested?: unknown }; options: RecordOptions };
const profileCache = new Map<string, Profile>();
const profileOf = (options: RecordOptions): Profile => {
  const key = JSON.stringify(options, encodeWildcards);
  const cached = profileCache.get(key);
  if (cached !== undefined) return cached;
  const { fragments, summary, view } = options;
  const fields = resolvedProfile(options);
  const stream = {
    ...(fragments === undefined ? {} : { fragments }),
    ...(summary === undefined ? {} : { summary }),
    ...(view === undefined ? {} : { view }),
  };
  const resolved = { ...fields, ...stream };
  const wire = {
    text: JSON.stringify(resolved, encodeWildcards),
    // Keep wildcard spellings cloneable across worker boundaries.
    ...(comparisons ? { requested: JSON.parse(key) as unknown } : {}),
  };
  const profile = { wire, options: comparisons ? options : resolved };
  profileCache.set(key, profile);
  return profile;
};

/** Preserve raw bytes: decoding a malformed seed before recording erases the defect it tests. */
type Input =
  | {
      readonly id: string;
      readonly text: string;
      readonly stringifyBounds?: boolean;
      readonly schema?: object;
      readonly normalize?: object;
    }
  | { readonly id: string; readonly bytes: string }
  | {
      readonly id: string;
      readonly chunks: readonly (string | { readonly bytes: string })[];
      readonly schema?: object;
    };

type ChunkInput = string | { readonly bytes: string };

const chunkFrom = (chunk: unknown): ChunkInput | undefined => {
  if (typeof chunk === "string") return chunk;
  if (
    typeof chunk !== "object" ||
    chunk === null ||
    Object.keys(chunk).length !== 1 ||
    !("bytes" in chunk)
  )
    return undefined;
  const bytes = chunk.bytes;
  return typeof bytes === "string" && /^(?:[0-9a-f]{2})*$/u.test(bytes) ? { bytes } : undefined;
};

// Unconsumed option overrides and output snapshots would silently describe a different case.
const BANK_FIELDS = new Set([
  "id",
  "why",
  "source",
  "license",
  "text",
  "chunks",
  "bytes",
  "stringifyBounds",
  // A JSON Schema value: the row also records `project` (whole input) or `projectPartial` (chunks).
  "schema",
  // A normalization rule as JSON (text seeds only): the row also records `normalize`.
  "normalize",
]);

/**
 * Ids are `<file initial><line number>`, so adding an input renumbers nothing else. A running
 * counter would shift every later id and turn a one-row change into a whole-file diff, which is the
 * difference between a reviewable re-recording and an unreadable one.
 */
const inputsFrom = (name: string): Input[] =>
  readFileSync(corpusFile(name), "utf8")
    .split("\n")
    .flatMap((line, at): Input[] => {
      if (line === "") return [];
      const id = `${name[0] ?? "?"}${at + 1}`;
      const record: unknown = JSON.parse(line);
      if (record === null || typeof record !== "object" || Array.isArray(record))
        throw new TypeError(`${name}:${at + 1}: expected an input record.`);
      const unsupported = Object.keys(record).find((key) => !BANK_FIELDS.has(key));
      if (unsupported !== undefined)
        throw new Error(
          `${name}:${at + 1}: unsupported field ${unsupported}. Input banks hold source inputs, provenance and reasons; configure option variants in scripts/corpus/record.ts, not ignored metadata.`,
        );
      const r = record as {
        text?: unknown;
        chunks?: unknown;
        bytes?: unknown;
        stringifyBounds?: unknown;
        schema?: unknown;
        normalize?: unknown;
      };
      if (r.normalize != null && typeof r.text !== "string")
        throw new Error(
          `${name}:${at + 1}: normalize needs a text seed; its rule reads the parse result.`,
        );
      // Passed through as written: reading a schema refuses no content (what is not a schema is listed
      // as unrecognized), so a check here would only repeat it.
      const withSchema = r.schema == null ? {} : { schema: r.schema };
      if (r.bytes !== undefined) {
        if (r.schema != null) {
          throw new Error(
            `${name}:${at + 1}: schema needs text or chunks; a bytes seed records no projection.`,
          );
        }
        if (typeof r.bytes !== "string" || !/^(?:[0-9a-f]{2})*$/u.test(r.bytes)) {
          throw new Error(`${name}:${at + 1}: bytes must be lowercase hexadecimal pairs.`);
        }
        return [{ id, bytes: r.bytes }];
      }
      if (Array.isArray(r.chunks)) {
        const chunks = r.chunks.map((chunk: unknown) => chunkFrom(chunk));
        if (!chunks.every((chunk): chunk is ChunkInput => chunk !== undefined)) {
          throw new Error(
            `${name}:${at + 1}: chunks must contain text or lowercase hexadecimal byte pairs.`,
          );
        }
        return [{ id, chunks, ...withSchema }];
      }
      if (typeof r.text === "string") {
        return [
          {
            id,
            text: r.text,
            ...(r.stringifyBounds === true && { stringifyBounds: true }),
            ...withSchema,
            ...(r.normalize != null && { normalize: r.normalize }),
          },
        ];
      }
      throw new Error(`${name}:${at + 1}: expected text, bytes or chunks; input was not recorded.`);
    });

/**
 * Only repairs reported by this TypeScript scan. A missing diagnostic can hide
 * a switch case in either package even when joint replay retains every generated row. Resolved
 * without `profileOf`: no row replays the probe, so registering it would put an unused profile in
 * the header.
 */
const probe = resolvedProfile({ ...LLM_FULL, diagnostics: true, builtinParsers: false });
const probeResolved = resolveOptions(featuresOf(probe));
const kindsIn = (text: string): AzaJsonSwitchableRepair[] => {
  const resolved = probeResolved;
  const seen = new Set<string>();
  for (const repair of scan(text, resolved).repairs) seen.add(repair.kind);
  return [...seen].filter((k): k is AzaJsonSwitchableRepair => enabled.has(k)).toSorted();
};

/** The repairs only `project` applies; the scanner never produces them, so `kindsIn` cannot find them. */
const SCHEMA_KINDS = Object.keys(RECOVERY_FLAG).filter((kind) => kind.startsWith("schema-"));

/** A row as one worker records it: its profile as text, numbered once the slices are merged. */
type Recorded = Omit<Row, "p"> & {
  readonly profile: Profile["wire"];
  readonly covers: Record<string, string>;
};
type Batch = { at: number; rows: Recorded[] };
let recorded: Recorded[] = [];
// Joined and chunked forms of one seed share a set. No later seed can displace an earlier row.
const kept = new Set<string>();

/**
 * Deduplicate ordinary variants by answer. A control must survive an equal answer
 * under other settings. Its variants compare only with that control.
 */
type Source = Omit<Case, "id" | "options">;
const CONTROL = Symbol("control");
// Only the compact TypeScript contract can discard equal answers. Rust may
// react to a setting even when the TypeScript result never changes.
const comparisons = isMainThread
  ? import.meta.main && process.argv[2] === "--comparisons"
  : (workerData as { comparisons: boolean }).comparisons;
const observe = (
  id: string,
  input: Source,
  options: RecordOptions,
  baseline?: string | typeof CONTROL,
): string | undefined => {
  const profile = profileOf(options);
  const { observed, covers } = observeCase({ ...input, id, options: profile.options }, comparisons);
  if (comparisons) {
    recorded.push({ ...input, id, observed, profile: profile.wire, covers });
    return undefined;
  }
  const fingerprint = Object.values(observed).join("\0");
  // Only the unchanged settings are a control. Do not let a coincidentally
  // equal preset displace the isolated switch or vice versa.
  if (baseline === undefined || baseline === CONTROL) {
    if (baseline === undefined && kept.has(fingerprint)) return fingerprint;
    kept.add(fingerprint);
  } else if (baseline === fingerprint) return fingerprint;
  recorded.push({ ...input, id, observed, profile: profile.wire, covers });
  return fingerprint;
};

const groupFlags = new Set(Object.values(RECOVERY_FLAG).filter((flag) => typeof flag === "string"));
// Override precedence is a property of the declared group. Neither the
// recorder nor a change in the source checker may remove its own controls.
const overrides = (comparisons ? switches : []).flatMap(([kind]) => {
  const group = RECOVERY_FLAG[kind as AzaJsonSwitchableRepair];
  return typeof group === "string"
    ? [[kind, reporting({ [group]: false, recover: { [kind]: true } })] as const]
    : [];
});
const controls = (id: string, input: Source, add: typeof observe): void => {
  const baseline = add(id, input, reporting(LLM_BALANCED));
  if (comparisons) {
    // Use the same input even when neither package reports the underlying repair.
    for (const flag of groupFlags)
      add(id + "#flag-" + flag, input, reporting({ [flag]: false }), baseline);
    if (input.text !== undefined)
      for (const [kind, options] of overrides) add(id + "#override-" + kind, input, options);
    if (input.chunks)
      for (const kind of enabledKinds)
        add(id + "-no-" + kind, input, reporting({ recover: { [kind]: false } }), baseline);
  }
  for (const [kind, options] of optIns)
    add(id + (input.chunks === undefined ? "#" : "-") + kind, input, options, baseline);
};

// The full preset drops dangerous keys. Comparing its refusals with the default
// would change two settings, even when TypeScript returned identical values.
const variants = (
  id: string,
  input: Source,
  kinds: readonly AzaJsonSwitchableRepair[],
  add: typeof observe,
) => {
  const full = add(
    id + "#full",
    input,
    reporting(LLM_FULL),
    kinds.length > 0 ? CONTROL : undefined,
  );
  for (const [name, options] of VARIANTS) add(id + "#" + name, input, reporting(options));
  for (const kind of kinds)
    add(id + "#no-" + kind, input, reporting({ ...LLM_FULL, recover: { [kind]: false } }), full);
};

// Validate every bank before observing any case; otherwise a late malformed seed wastes the run.
const inputs = BANKS.flatMap((file) => inputsFrom(file));
const reportControl = inputs.find(
  (input) => "text" in input && !input.schema && !input.normalize && input.stringifyBounds !== true,
);

const recordInput = (input: Input, add: typeof observe): void => {
  const id = input.id;
  if ("bytes" in input) {
    const raw = { bytes: input.bytes };
    controls(id, raw, add);
    add(`${id}#quiet`, raw, LLM_BALANCED);
    // Text scanning cannot observe decoder repairs.
    variants(id, raw, enabledKinds, add);
    // Consecutive malformed sequences must stop at the sequence spending the budget, not at
    // token completion. Different limits expose which partial data has actually completed.
    for (const maxErrors of [1, 2, 3]) {
      add(`${id}#errors${maxErrors}`, raw, reporting({ maxErrors }));
    }
    return;
  }
  if ("chunks" in input) {
    const schemaOf = input.schema === undefined ? {} : { schema: input.schema };
    const stream = { chunks: input.chunks, ...schemaOf };
    if (input.schema === undefined) controls(`${id}#chunks`, stream, add);
    else add(`${id}#chunks`, stream, reporting(LLM_BALANCED));
    add(`${id}#chunks-quiet`, { chunks: input.chunks, ...schemaOf }, LLM_BALANCED);
    // A schema seed exists for its partials; the selection profiles add nothing about them.
    if (input.schema !== undefined) return;
    for (const [name, options] of STREAM_SELECTION_VARIANTS) {
      add(`${id}#chunks-${name}`, { chunks: input.chunks }, reporting(options));
      // Standalone skip must reach the ordinary constructor with reports off as well as on.
      if ("skip" in options && !("select" in options)) {
        add(`${id}#chunks-${name}-quiet`, { chunks: input.chunks }, options);
      }
    }
    add(
      `${id}#chunks-occurrences`,
      { chunks: input.chunks },
      {
        select: [[ANY_DEPTH, "a"]],
        occurrences: true,
      },
    );
    // The joined input is a whole input too, and callers read it through `parse`, `parseMany` and
    // `repair` as well as streams: without this, a seed written as chunks pins no whole-input verb,
    // and a recovery rule seeded only as chunks is never checked there. Its ids (`<id>`, `<id>#…`)
    // cannot collide with the stream rows above, which all start `<id>#chunks`. Text chunks join as
    // text; any byte chunk makes the whole input bytes, so the malformed encoding stays raw. A
    // schema seed returned above: it exists for its partials.
    const { chunks } = input;
    recordInput(
      chunks.every((chunk) => typeof chunk === "string")
        ? { id, text: chunks.join("") }
        : {
            id,
            bytes: chunks
              .map((chunk) =>
                typeof chunk === "string" ? toHex(new TextEncoder().encode(chunk)) : chunk.bytes,
              )
              .join(""),
          },
      add,
    );
    return;
  }
  const text = input.text;
  if (input.normalize !== undefined) {
    // A normalize seed exists for its mapping; parser variants are pinned by the other seeds.
    const seed = { text, normalize: input.normalize };
    add(id, seed, reporting(LLM_BALANCED));
    add(`${id}#quiet`, seed, LLM_BALANCED);
    return;
  }
  if (input.schema !== undefined) {
    // `project` on its own profiles: the default, the quiet route, the typo match switched on,
    // each schema repair switched off, and bytes. Only compact recording drops equal answers.
    const seed = { text, schema: input.schema };
    add(id, seed, reporting(LLM_BALANCED));
    add(`${id}#quiet`, seed, LLM_BALANCED);
    add(`${id}#typo`, seed, reporting({ recover: { "schema-key-typo": true } }));
    for (const kind of SCHEMA_KINDS) {
      add(`${id}#no-${kind}`, seed, reporting({ recover: { [kind]: false } }));
    }
    add(
      `${id}#bytes`,
      { bytes: toHex(new TextEncoder().encode(text)), schema: input.schema },
      reporting(LLM_BALANCED),
    );
    return;
  }
  if (input.stringifyBounds === true) {
    add(id, { text, stringifyBounds: true }, reporting(LLM_BALANCED));
    return;
  }
  controls(id, { text }, add);
  if (comparisons && input === reportControl) {
    // Both flags change interpretation before diagnostics. A trace of
    // reported text alone misses quiet byte dispatch and fallback.
    for (const [kind, sources] of [
      ["leading-zero-number", ["01", "[1, 01", "[01]"]],
      ["unquoted-root-string", ["Draft", "tru"]],
    ] as const) {
      for (const [i, source] of sources.entries()) {
        const bytes = toHex(new TextEncoder().encode(source));
        for (const raw of [{ text: source }, { bytes }]) {
          const base = kind + i + ("bytes" in raw ? "-bytes" : "-text");
          add(base, raw, LLM_BALANCED);
          add(base + "#on", raw, { recover: { [kind]: true } });
        }
      }
    }
    add(id + "#flag-locations", { text }, { diagnostics: true });
    // Keep the cap fixed so only the reporting request changes.
    add(
      id + "#flag-diagnostics",
      { text },
      { ...resolvedProfile(reporting(LLM_BALANCED)), diagnostics: false },
    );
  }
  // The default path, where diagnostics cost nothing and built-in parsers may reach `JSON.parse`.
  // Nothing else in the corpus records that route, and it is the one most callers take.
  add(`${id}#quiet`, { text }, LLM_BALANCED);
  // A missed repair must not suppress the very switch that would expose it.
  variants(id, { text }, comparisons ? enabledKinds : kindsIn(text), add);
  // Byte input for the same content. MEASURED: nearly every one survives deduplication, because
  // positions come back in the input's own unit, so `span` reports `byte` where the text row
  // reports `utf16` — a ruled difference, not a divergence. Kept rather than pruned because the
  // cost lands in the PACK, not the working tree: the file gzips ~34x, so the near-duplicates
  // cost kilobytes while each still pins its own offsets, and offsets are what a port gets wrong.
  add(`${id}#bytes`, { bytes: toHex(new TextEncoder().encode(text)) }, reporting(LLM_BALANCED));
  // Every code-point prefix of a hand seed, as whole input on the default route. A streaming caller
  // re-parses its growing buffer on every chunk, so each prefix is an input it really sends; judging
  // seeds whole only left cut input unjudged, and a one-off sweep over these prefixes found invented
  // members, dropped text and release panics no whole seed showed. Plain rows, so the recorder, the
  // Rust runner and the value census judge them with no extra code. Code points, never UTF-16 units:
  // a prefix ending inside a surrogate pair is no text a caller holds. Seeds only (`s…`): the
  // inherited bank's long inputs would multiply the contract without a case the seeds lack.
  if (id.startsWith("s")) {
    let end = 0;
    for (const char of text) {
      end += char.length;
      if (end < text.length) add(`${id}#prefix${end}`, { text: text.slice(0, end) }, LLM_BALANCED);
    }
  }
  if (text.length <= SPLIT_MAX) {
    for (let cut = 1; cut < text.length; cut++) {
      add(
        `${id}#cut${cut}`,
        { chunks: [text.slice(0, cut), text.slice(cut)] },
        reporting(LLM_BALANCED),
      );
    }
  }
};

// Only compact recording selects a group witness from TypeScript. Pass the caller flag
// directly to TypeScript. Resolved overrides would mask an ignored group setting.
function flagControls(batches: Recorded[][]): Recorded[] {
  const pending = new Set(groupFlags);
  const baseline = profileOf(reporting(LLM_BALANCED));
  const extra: Recorded[] = [];
  for (const batch of batches) {
    const seed = batch[0];
    if (
      !seed ||
      seed.text === undefined ||
      seed.profile.text !== baseline.wire.text ||
      seed.schema !== undefined ||
      seed.normalize
    )
      continue;
    const { id, text } = seed;
    const record = (name: string, options: RecordOptions) => {
      const input = { id: id + "#flag-" + name, text };
      extra.push({
        ...input,
        profile: profileOf(options).wire,
        ...observeCase({ ...input, options }, comparisons),
      });
    };
    if (extra.length === 0) {
      record("locations", { diagnostics: true });
      // The report cap is inert when disabled. Preserve it so only the request changes.
      record("diagnostics", { ...resolvedProfile(baseline.options), diagnostics: false });
    }
    for (const [kind, flag] of Object.entries(RECOVERY_FLAG)) {
      if (
        typeof flag !== "string" ||
        !pending.has(flag) ||
        !Object.hasOwn(seed.covers, "repair:" + kind)
      )
        continue;
      record(flag, reporting({ [flag]: false }));
      pending.delete(flag);
    }
    if (pending.size === 0) break;
  }
  return extra;
}

/**
 * Seeds are independent, so worker threads record them (each taking the next unrecorded input) and
 * the main thread merges the rows in seed order. Only two things depend on order across seeds: a profile's index (its first use)
 * and a requirement's witness (its first row); both are assigned here while merging, so the
 * contract is byte-identical to one sequential pass. Recording on one thread took most of the
 * commit hook's budget.
 */
const recordAll = async (): Promise<string> => {
  // Declare comparisons from the banks before any worker returns. A worker
  // dropping an entire seed or option must leave its jobs in the report.
  const profiles = new Map<string, number>();
  const index = (text: string) => {
    const p = profiles.get(text) ?? profiles.size;
    if (p === profiles.size) profiles.set(text, p);
    return p;
  };
  type Job = NonNullable<ContractHeader["jobs"]>[string];
  const jobs: Record<string, Job> | undefined = comparisons ? {} : undefined;
  // Equal resolved settings can conceal a changed caller flag. Verify
  // original requests and inputs before accepting worker observations.
  const requests = new Map<string, { input: Source; requested: unknown }>();
  if (jobs) {
    const sources = new Map<string, number>();
    const declare: typeof observe = (id, input, options, baseline) => {
      if (Object.hasOwn(jobs, id)) throw new Error("Duplicate comparison " + id);
      const { text, requested } = profileOf(options).wire;
      const key = JSON.stringify(input);
      const source = sources.get(key) ?? sources.size;
      if (source === sources.size) sources.set(key, source);
      const job: Job = [index(text), source];
      if (typeof baseline === "string") job[2] = baseline;
      jobs[id] = job;
      requests.set(id, { input, requested });
      return id;
    };
    for (const input of inputs) recordInput(input, declare);
  }
  const workers = Math.max(1, Math.min(availableParallelism(), inputs.length));
  // Workers take inputs one at a time from a shared counter, never fixed ranges: input cost varies
  // by orders of magnitude (one long seed's rows, a schema seed's profiles), so contiguous ranges
  // left one worker recording a costly stretch alone. The claimed index is the output slot too.
  const next = new SharedArrayBuffer(4);
  const batches: Recorded[][] = [];
  await Promise.all(
    Array.from(
      { length: workers },
      () =>
        new Promise<void>((done, fail) => {
          const worker = new Worker(new URL(import.meta.url), {
            workerData: { next, comparisons },
          });
          worker.once("message", (result: Batch[]) => {
            for (const { at, rows } of result) batches[at] = rows;
            done();
            void worker.terminate();
          });
          worker.once("error", fail);
        }),
    ),
  );
  if (!comparisons) batches.push(flagControls(batches));
  const witnesses: Record<string, { readonly id: string; readonly surface: string }> = {};
  // Every row and surface that exercises each inventory entry, as `id surface` (the runner's
  // matched-list key): a port is judged per entry over ALL of them, since one witness row cannot show
  // a variant of a kind that the port gets wrong while the witness happens to match.
  const exercised: Record<string, string[]> = {};
  // First use assigns profile numbers, so fill the header only after the last row.
  const lines = [""];
  for (const batch of batches) {
    for (const { profile, covers, ...row } of batch) {
      if (jobs) {
        const { id, observed: _answers, ...input } = row;
        const declared = requests.get(id);
        if (
          !declared ||
          !isDeepStrictEqual(input, declared.input) ||
          !isDeepStrictEqual(profile.requested, declared.requested)
        )
          throw new Error(
            "Comparison " +
              id +
              " changed input or caller settings. Check the worker against the original seed and option declaration.",
          );
        requests.delete(id);
      }
      const p = index(profile.text);
      lines.push(JSON.stringify({ ...row, p, requested: profile.requested } satisfies Row));
      for (const [requirement, surface] of Object.entries(covers)) {
        witnesses[requirement] ??= { id: row.id, surface };
        // Kinds, options and limits: each is a capability a port can lack, so each is judged here,
        // in the one inventory. An option counts only on rows that set it away from its default, so
        // this stays small. Verbs, input forms and deliveries are left out: nearly every row
        // exercises them, so listing their rows multiplied the header to megabytes, and the runner's
        // per-surface table already scores each one whole.
        if (/^(?:repair|error|cut|limit|option):/u.test(requirement))
          (exercised[requirement] ??= []).push(`${row.id} ${surface}`);
      }
    }
  }
  const missing = REQUIRED_COVERAGE.filter((requirement) => witnesses[requirement] === undefined);
  if (!comparisons && missing.length > 0) {
    throw new Error(`contract coverage missing:\n${missing.map((name) => `- ${name}`).join("\n")}`);
  }
  lines[0] = JSON.stringify({
    jobs,
    recoveryFlags: comparisons ? RECOVERY_FLAG : undefined,
    profiles: Array.from(profiles.keys(), (p) => JSON.parse(p) as unknown),
    coverage: {
      required: REQUIRED_COVERAGE,
      witnesses,
      exercised,
      missing: comparisons ? missing : undefined,
    },
  });
  lines.push("");
  return lines.join("\n");
};

if (!isMainThread) {
  const next = new Int32Array((workerData as { next: SharedArrayBuffer }).next);
  const batches: Batch[] = [];
  for (let at = Atomics.add(next, 0, 1); at < inputs.length; at = Atomics.add(next, 0, 1)) {
    const input = inputs[at];
    if (input === undefined) break;
    kept.clear();
    recorded = [];
    recordInput(input, observe);
    batches.push({ at, rows: recorded });
  }
  // oxlint-disable-next-line unicorn/require-post-message-target-origin -- a worker_threads port has no origin; the rule targets window.postMessage.
  parentPort?.postMessage(batches);
}

/** The whole contract, recorded from the code this process imported (empty inside a worker). */
export const contract = isMainThread ? await recordAll() : "";

/**
 * Keep only the hash. Rewriting the generated JSON on every change would bury the input diff.
 * Together the input banks and hash pin the observed behavior.
 */
export const CONTRACT_HASH = corpusFile("contract.sha256");
export const contractHash = (text: string): string =>
  createHash("sha256").update(text).digest("hex");

if (isMainThread && import.meta.main) {
  // `--write` accepts the current behaviour; `--out <file>` emits the full contract for a port or
  // a reviewer, outside Git.
  // Refuse anything else before writing: `bun run corpus:record --help` passes `--write --help`,
  // and ignoring the unknown flag silently re-recorded the accepted contract.
  const args = process.argv.slice(2);
  if (comparisons) {
    if (args.length !== 2 || args[1]?.startsWith("--") !== false)
      throw new Error("Use --comparisons <new.jsonl> alone. Comparison rows cannot be accepted.");
    args[0] = "--out";
  }
  const unknown = args.filter(
    (arg, i) => arg !== "--write" && arg !== "--out" && args[i - 1] !== "--out",
  );
  if (unknown.length > 0) {
    console.error(
      `record: unknown argument ${unknown.join(" ")}; usage: record.ts [--write] [--out <file>]`,
    );
    process.exit(2);
  }
  const outAt = args.indexOf("--out");
  const outFile = outAt === -1 ? undefined : args[outAt + 1];
  if (outAt !== -1 && outFile === undefined) throw new Error("--out needs a file path");
  if (outFile !== undefined) writeFileSync(outFile, contract, comparisons ? { flag: "wx" } : {});
  const write = process.argv.includes("--write");
  if (write) writeFileSync(CONTRACT_HASH, `${contractHash(contract)}\n`);
  console.log(
    `${contract.split("\n").length - 2} rows, ${(JSON.parse(contract.slice(0, contract.indexOf("\n"))) as { profiles: unknown[] }).profiles.length} profiles, ${(contract.length / 1024 / 1024).toFixed(2)} MB` +
      (write ? "; accepted into corpus/contract.sha256" : "") +
      (outFile === undefined ? "" : `; written to ${outFile}`) +
      (write || outFile !== undefined ? "" : " (dry run; --write accepts, --out <file> emits)"),
  );
}
