// SPDX-License-Identifier: Apache-2.0

/**
 * The single definition of what a contract record OBSERVES, shared by the recorder and every
 * verifier — this package's own, and the Rust port's.
 *
 * Two hand-maintained copies drift, and a comparison cannot tell drift from a real behaviour
 * difference: a field one copy stopped observing reads as a mismatch on every record, which looks
 * like a broken implementation rather than a broken harness. One function with two callers makes
 * that unrepresentable.
 *
 * **Each surface is recorded as `canonical()` of its WHOLE result, never as a list of fields.**
 * Listing fields is what lets a corpus go quietly blind: the old one enumerated them, so a field
 * added later — `refused` on an error, say — was observed by nobody until someone remembered. The
 * canonical form already spells everything a result can hold that JSON cannot (`ExactNumber`,
 * `undefined`, `NaN`, `-0`, a null prototype), so passing the result whole costs nothing and cannot
 * fall behind the type.
 *
 * What is deliberately NOT observed: English prose. Messages are wording a reimplementation cannot
 * be expected to reproduce, which is why errors are pinned by kind, path and position instead. The
 * `context` slice is recorded because it is a substring of the source, not prose about it.
 */
import type { AzaJsonParserOptions, StreamCallOptions } from "../../src/options";
import {
  createStreamParser,
  findJsonSpan,
  json,
  normalize,
  ownedView,
  parse,
  parseMany,
  project,
  projectPartial,
  repair,
  stringify,
} from "../../src/index";
import type { AzaJsonNormalizationRule } from "../../src/normalize";
import type { AzaJsonProjectOptions } from "../../src/project";
import type { AzaJsonSchema, AzaJsonUnrecognizedKeyword } from "../../src/schema";
import { readSchema } from "../../src/schema";
import type { AzaJsonInput } from "../../src/types";
import { shape } from "../../src/shape";
import type { AzaJsonShape, AzaJsonShapeType } from "../../src/shape-trie";
import { CUT_KINDS as CUT_KIND_RECORD, ERROR_KINDS as ERROR_KIND_RECORD } from "../../src/kinds";
import { REPAIR_PENALTY } from "../../src/types";

import { canonical } from "./canonical";

const SHAPE_TYPES: readonly AzaJsonShapeType[] = [
  "object",
  "array",
  "string",
  "number",
  "boolean",
  "null",
  "undefined",
];

/**
 * A summary as the contract records it: one entry per path in preorder (items first, then keys in
 * UTF-16 order), types in one fixed order. The summary object itself keeps insertion order and a
 * null-prototype key record, which would bind incidental order instead of meaning; the Rust runner
 * writes this same form (`rust/crates/conformance` `shape_observation`). A key path segment is its
 * string, an array's items `null`.
 */
const shapeObservation = (summary: ReturnType<typeof shape>): unknown => {
  const paths: unknown[] = [];
  const work: [AzaJsonShape, (string | null)[]][] = [[summary.shape, []]];
  for (let next = work.pop(); next !== undefined; next = work.pop()) {
    const [node, path] = next;
    paths.push({
      path,
      count: node.count,
      types: SHAPE_TYPES.filter((type) => (node.types[type] ?? 0) > 0).map((type) => [
        type,
        node.types[type],
      ]),
      // No `stringLength`: TypeScript counts UTF-16 units and Rust counts bytes (Rust picks its
      // cheapest unit; `rust/AGENTS.md`), so the two never compare. TypeScript's own tests pin it.
      arrayLength:
        node.arrayLength === undefined ? null : [node.arrayLength.min, node.arrayLength.max],
    });
    // Pushed in reverse so they pop in order: items, then keys ascending.
    const keys = Object.keys(node.keys ?? {}).toSorted((x, y) => (x < y ? -1 : x > y ? 1 : 0));
    for (const key of keys.toReversed())
      work.push([(node.keys as Record<string, AzaJsonShape>)[key] as AzaJsonShape, [...path, key]]);
    if (node.items !== undefined) work.push([node.items, [...path, null]]);
  }
  return { values: summary.values, omitted: summary.omitted, complete: summary.complete, paths };
};
import type { CorpusOptions } from "./profile";
import { featuresOf, resolvedProfile } from "./profile";

/**
 * Everything that DEFINES a case, and nothing any parser produced. Exactly one input form is
 * present: `text` for a string, `bytes` as lowercase hex, or `chunks` for a stream.
 *
 * Hex rather than base64 for bytes: it is unambiguous, needs no library on either side, and a
 * reader can see the byte that broke a record without decoding it.
 */
export type Case = {
  readonly id: string;
  readonly text?: string;
  readonly bytes?: string;
  readonly chunks?: readonly (string | { readonly bytes: string })[];
  readonly stringifyBounds?: boolean;
  /** A JSON Schema value: the case also records what `project` makes of the input against it. */
  readonly schema?: AzaJsonSchema;
  /** A normalization rule as JSON: the case also records `normalize` over the parse result. The
   * `json` conversion is spelled as the string `"json"`, because a seed bank holds only JSON. */
  readonly normalize?: object;
  readonly options?: CorpusOptions;
};

/** Entries of an unordered list, ordered by canonical string (UTF-16 order in both languages). */
export const byCanonical = <T>(list: readonly T[]): T[] =>
  list
    .map((entry) => [canonical(entry), entry] as const)
    // oxlint-disable-next-line unicorn/no-array-sort -- sorts the fresh array `map` returned; a copy buys nothing.
    .sort(([x], [y]) => (x < y ? -1 : x > y ? 1 : 0))
    .map(([, entry]) => entry);

/** The seed's JSON rule with each `"json"` conversion replaced by the imported `json` value. */
const ruleOf = (seed: unknown): AzaJsonNormalizationRule => {
  // recursion bounded: a rule is a hand-written seed a few levels deep, never parsed input.
  const walk = (node: unknown, key: string | undefined): unknown => {
    if (key === "convert" && node === "json") return json;
    if (Array.isArray(node))
      return node.map((item) => walk(item, key === "convert" ? key : undefined));
    if (node === null || typeof node !== "object") return node;
    return Object.fromEntries(Object.entries(node).map(([k, v]) => [k, walk(v, k)]));
  };
  return walk(seed, undefined) as AzaJsonNormalizationRule;
};

export type Observation = {
  readonly observed: Record<string, string>;
  readonly covers: Readonly<Record<string, string>>;
};

const SHARED_SURFACES = [
  "parse",
  "repair",
  "findJsonSpan",
  "parseMany",
  "stringify",
  "createStreamParser",
  "feed",
  "end",
] as const;
const REPRESENTATIONS = ["text", "bytes", "chunks"] as const;
const CHUNK_REPRESENTATIONS = ["text", "bytes", "mixed"] as const;
const DELIVERY = ["values", "fragments", "views"] as const;
const STREAM_OPTIONS = ["fragments", "summary", "view"] as const;
// A stream call can control work outside feed/end. Require a direct
// observation for each such key even when no profile mentions it.
type DirectControl = Exclude<keyof StreamCallOptions, (typeof STREAM_OPTIONS)[number]>;
export const directStreamControls: Readonly<Record<string, string>> = {
  pacing: "compare scanner work and publication on identical feeds",
  preview: "check revisions separately from final values",
  signal: "cancel during delivery and check cleanup",
} satisfies Record<DirectControl, string>;
const defaultOptions = resolvedProfile({});
const profileKeys = Object.keys(defaultOptions);
export const corpusSettings = [...profileKeys, ...STREAM_OPTIONS];
// A binding replay cannot witness these caller choices. Every exclusion
// feeds the joint report so a local control cannot erase the missing side.
export const missingRustControls: ReadonlySet<string> = new Set<keyof CorpusOptions>([
  "builtinParsers",
]);
const SHARED_OPTIONS = profileKeys.filter(
  (name): name is keyof CorpusOptions => !missingRustControls.has(name),
);
const LIMITS = [
  "buffer",
  "depth",
  "errors",
  "scalar",
  "retained",
  "diagnostics",
  "output",
] as const;
const VERB_BY_SURFACE: Readonly<Record<string, string>> = Object.freeze({
  parse: "parse",
  repair: "repair",
  span: "findJsonSpan",
  many: "parseMany",
  stringify: "stringify",
});

// Error and cut kinds come from the package's own runtime records (`src/kinds.ts`), which the
// compiler checks against the types both ways; repair kinds from `REPAIR_PENALTY` alike.
const ERROR_KINDS: readonly string[] = Object.keys(ERROR_KIND_RECORD);
const CUT_KINDS: readonly string[] = Object.keys(CUT_KIND_RECORD);

/**
 * TypeScript corpus requirements. A missing witness means the corpus lacks evidence.
 * A Rust mismatch can come from any field on the same row, even with a working switch.
 */
export const REQUIRED_COVERAGE = Object.freeze(
  [
    ...SHARED_SURFACES.map((name) => `verb:${name}`),
    ...REPRESENTATIONS.map((name) => `representation:${name}`),
    ...CHUNK_REPRESENTATIONS.map((name) => `chunks:${name}`),
    ...DELIVERY.map((name) => `delivery:${name}`),
    ...SHARED_OPTIONS.map((name) => `option:${name}`),
    ...STREAM_OPTIONS.map((name) => `option:${name}`),
    ...LIMITS.map((name) => `limit:${name}`),
    "terminal:end",
    ...Object.keys(REPAIR_PENALTY).map((name) => `repair:${name}`),
    ...ERROR_KINDS.map((name) => `error:${name}`),
    ...CUT_KINDS.map((name) => `cut:${name}`),
  ].toSorted(),
);

// Which options differ from the defaults depends on the options alone; `record.ts` passes one
// object per option set, so the canonical comparisons run once per set rather than once per row.
const differing = new WeakMap<CorpusOptions, readonly string[]>();
const optionCoverage = (options: CorpusOptions, surface: string): Record<string, string> => {
  let names = differing.get(options);
  if (names === undefined) {
    // Caller-flag controls omit explicit repair overrides. Count the resulting
    // settings, otherwise every omitted default looks like a changed option.
    const effective = resolvedProfile(options);
    names = [
      ...SHARED_OPTIONS.filter((n) => canonical(effective[n]) !== canonical(defaultOptions[n])),
      ...STREAM_OPTIONS.filter((n) => options[n] !== undefined),
    ].map((n) => `option:${n}`);
    differing.set(options, names);
  }
  const covers: Record<string, string> = {};
  for (const name of names) covers[name] = surface;
  return covers;
};

export const resultCoverage = (surface: string, value: unknown): Record<string, string> => {
  const verb = VERB_BY_SURFACE[surface];
  const covers: Record<string, string> = verb === undefined ? {} : { [`verb:${verb}`]: surface };
  const coverRepair = (node: unknown): void => {
    if (typeof node !== "object" || node === null) return;
    const kind = (node as Record<string, unknown>)["kind"];
    if (typeof kind === "string" && Object.hasOwn(REPAIR_PENALTY, kind)) {
      covers[`repair:${kind}`] = surface;
    }
  };
  const coverError = (node: unknown): void => {
    if (typeof node !== "object" || node === null) return;
    const kind = (node as Record<string, unknown>)["kind"];
    if (typeof kind === "string" && ERROR_KINDS.includes(kind)) covers[`error:${kind}`] = surface;
    const refused = (node as Record<string, unknown>)["refused"];
    if (typeof refused === "string" && Object.hasOwn(REPAIR_PENALTY, refused)) {
      covers[`repair:${refused}`] = surface;
    }
  };
  const coverFailure = (node: unknown): void => {
    if (typeof node !== "object" || node === null) return;
    const failure = node as Record<string, unknown>;
    if (failure["kind"] === "limit-reached" && typeof failure["resource"] === "string") {
      covers[`limit:${failure["resource"]}`] = surface;
    }
    if (failure["kind"] === "policy-refused") coverError(failure["issue"]);
    const recovered = failure["recovered"];
    if (typeof recovered === "object" && recovered !== null)
      coverCut((recovered as Record<string, unknown>)["cut"]);
  };
  const coverCut = (node: unknown): void => {
    if (typeof node !== "object" || node === null) return;
    const kind = (node as Record<string, unknown>)["kind"];
    if (typeof kind === "string" && CUT_KINDS.includes(kind)) covers[`cut:${kind}`] = surface;
  };
  const coverDiagnostics = (node: unknown): void => {
    if (typeof node !== "object" || node === null) return;
    const diagnostics = node as Record<string, unknown>;
    if (diagnostics["entriesComplete"] === false) covers["limit:diagnostics"] = surface;
    if (Array.isArray(diagnostics["repairs"])) {
      for (const repairEntry of diagnostics["repairs"]) coverRepair(repairEntry);
    }
    if (Array.isArray(diagnostics["errors"])) {
      for (const error of diagnostics["errors"]) coverError(error);
    }
    // Schema repairs a projection applied: listed apart from source repairs, as they have no position.
    if (Array.isArray(diagnostics["fits"])) {
      for (const fit of diagnostics["fits"]) coverRepair(fit);
    }
  };
  const visitOutcomes = (node: unknown): void => {
    if (Array.isArray(node)) {
      for (const item of node) visitOutcomes(item);
      return;
    }
    if (typeof node !== "object" || node === null) return;
    const record = node as Record<string, unknown>;
    if (record["ok"] === false) coverFailure(record["failure"]);
    coverCut(record["cut"]);
    coverDiagnostics(record["diagnostics"]);
  };
  visitOutcomes(value);
  return covers;
};

const observation = (
  raw: Record<string, unknown>,
  structural: Readonly<Record<string, string>>,
  options: CorpusOptions,
): Observation => ({
  observed: Object.fromEntries(
    Object.entries(raw).map(([name, value]) => [name, canonical(value)]),
  ),
  covers: Object.assign(
    {},
    structural,
    optionCoverage(options, structural["representation:chunks"] ?? "parse"),
    ...Object.entries(raw).map(([name, value]) => resultCoverage(name, value)),
  ) as Record<string, string>,
});

const bytesOf = (hex: string): Uint8Array => {
  const out = new Uint8Array(hex.length / 2);
  for (let i = 0; i < out.length; i++) out[i] = Number.parseInt(hex.slice(i * 2, i * 2 + 2), 16);
  return out;
};

/** Return a whole input exactly as a recorded case supplies it; chunked cases have no whole input. */
export const wholeInputOf = (c: Case): AzaJsonInput | undefined =>
  c.chunks === undefined ? (c.bytes === undefined ? (c.text ?? "") : bytesOf(c.bytes)) : undefined;

export const toHex = (bytes: Uint8Array): string =>
  [...bytes].map((b) => b.toString(16).padStart(2, "0")).join("");

const chunkOf = (chunk: string | { readonly bytes: string }): string | Uint8Array =>
  typeof chunk === "string" ? chunk : bytesOf(chunk.bytes);

const chunkCoverage = (
  chunks: readonly (string | { readonly bytes: string })[],
  surface: string,
): Record<string, string> => {
  const text = chunks.some((chunk) => typeof chunk === "string");
  const bytes = chunks.some((chunk) => typeof chunk !== "string");
  return {
    ...(text && { "chunks:text": surface }),
    ...(bytes && { "chunks:bytes": surface }),
    ...(text && bytes && { "chunks:mixed": surface }),
  };
};

// Batch sizing is internal; reports, positions and terminal items remain public evidence.
// Merge data only when every field except its text agrees, so normalization cannot erase a change.
export const fragmentContract = (items: readonly unknown[]): unknown[] => {
  const out: unknown[] = [];
  for (const item of items) {
    if (
      typeof item === "object" &&
      item !== null &&
      "ok" in item &&
      item.ok === true &&
      "value" in item
    ) {
      const value = item.value as { kind?: unknown; id?: unknown; text?: unknown };
      const previous = out.at(-1) as
        | { ok?: unknown; value?: { kind?: unknown; id?: unknown; text?: unknown } }
        | undefined;
      if (
        value.kind === "data" &&
        typeof value.text === "string" &&
        previous?.ok === true &&
        previous.value?.kind === "data" &&
        previous.value.id === value.id &&
        typeof previous.value.text === "string" &&
        canonical({ ...item, value: { ...value, text: "" } }) ===
          canonical({ ...previous, value: { ...previous.value, text: "" } })
      ) {
        previous.value.text += value.text;
      } else {
        out.push({ ...item, value: { ...value } });
      }
      continue;
    }
    out.push(item);
  }
  return out;
};

/**
 * The partial a screen would show after each chunk and after the end: what a caller rendering a
 * streamed reply against a schema sees. Its own owned-view stream, so the row's delivery is untouched.
 */
const partialsOf = (
  chunks: readonly (string | { readonly bytes: string })[],
  packageOptions: ReturnType<typeof featuresOf>,
  schema: AzaJsonSchema,
): unknown[] => {
  const viewed = createStreamParser({ ...packageOptions, view: ownedView });
  const shown = (): unknown => {
    const result = viewed.snapshot();
    if (!result.ok) return "#failed";
    return result.value === undefined ? null : projectPartial(schema, result.value);
  };
  const out: unknown[] = [];
  for (const chunk of chunks) {
    for (const _ of viewed.feed(chunkOf(chunk))) {
      // Drained so the next snapshot is read after delivery, as a renderer reads it.
    }
    out.push(shown());
  }
  for (const _ of viewed.end()) {
    // Drained, as above.
  }
  out.push(shown());
  return out;
};

/**
 * What the case is worth comparing on. A whole-input case exercises the four one-shot verbs; a
 * chunked case exercises the stream, where WHICH chunk completes a value is the thing a resumable
 * scanner most easily gets wrong and a total at the end would hide.
 */
/**
 * The whole-input surfaces and the verb each one records: ONE table for every producer (this
 * observer and the binding's, `scripts/rust/wasm-corpus.ts`), so the two cannot observe different
 * verbs. `repair` is not derivable from `parse`: it splices the source through an edit log kept in
 * parallel with the repairs, so a port can get one right and the other wrong.
 */
export const WHOLE_VERBS = [
  ["parse", "parse"],
  ["repair", "repair"],
  ["span", "findJsonSpan"],
  ["many", "parseMany"],
] as const;

const TYPESCRIPT_VERBS = {
  parse,
  repair,
  findJsonSpan,
  // Lazily produced, so it is drained here: an unread iterator observes nothing.
  parseMany: (input: AzaJsonInput, options: AzaJsonParserOptions) => [...parseMany(input, options)],
} satisfies Record<(typeof WHOLE_VERBS)[number][1], unknown>;

/**
 * A stream's surfaces from what each `feed` returned, what `end` returned and, for views, each
 * snapshot: ONE assembly for every producer. Fragments compare data as one joined contract (sizing
 * may differ) while occurrence boundaries and failures must leave with their own chunk.
 */
export const streamSurfaces = (
  fragments: boolean,
  fed: readonly (readonly unknown[])[],
  ended: readonly unknown[],
  views?: readonly unknown[],
): Record<string, unknown> =>
  fragments
    ? {
        fed: fragmentContract(fed.flat()),
        boundaries: fed.map((items) => items.filter((item) => !isDataFragment(item))),
        ended: fragmentContract(ended),
      }
    : { fed, ended, ...(views !== undefined && { views }) };

const isDataFragment = (item: unknown): boolean =>
  typeof item === "object" &&
  item !== null &&
  "ok" in item &&
  item.ok === true &&
  "value" in item &&
  typeof item.value === "object" &&
  item.value !== null &&
  "kind" in item.value &&
  item.value.kind === "data";

export function observeCase(c: Case, compareBare = false): Observation {
  const options = c.options ?? {};
  const packageOptions = featuresOf(options);
  const schema = c.schema;

  if (c.chunks !== undefined) {
    // Invalid options throw before any input is read, so they are a defective case, never an
    // observation: recording a refusal both sides agree on would measure nothing.
    const parser = createStreamParser(packageOptions);
    // Per chunk, not summed: `feed` returns the values THAT chunk completed, so a total would let a
    // port deliver everything at the end and still conform.
    if (options.fragments !== undefined && options.fragments !== false) {
      const chunks = c.chunks.map((chunk) => [...parser.feed(chunkOf(chunk))]);
      return observation(
        streamSurfaces(true, chunks, [...parser.end()]),
        {
          "verb:createStreamParser": "fed",
          "verb:feed": "fed",
          "verb:end": "ended",
          "representation:chunks": "fed",
          "delivery:fragments": "fed",
          "terminal:end": "ended",
          ...chunkCoverage(c.chunks, "fed"),
        },
        options,
      );
    }
    if (options.view !== undefined) {
      const fed: unknown[][] = [];
      const views: unknown[] = [];
      for (const chunk of c.chunks) {
        fed.push([...parser.feed(chunkOf(chunk))]);
        views.push(parser.snapshot?.());
      }
      const ended = [...parser.end()];
      views.push(parser.snapshot?.());
      return observation(
        streamSurfaces(false, fed, ended, views),
        {
          "verb:createStreamParser": "fed",
          "verb:feed": "fed",
          "verb:end": "ended",
          "representation:chunks": "fed",
          "delivery:views": "views",
          "terminal:end": "ended",
          ...chunkCoverage(c.chunks, "fed"),
        },
        options,
      );
    }
    const fed = c.chunks.map((chunk) => [...parser.feed(chunkOf(chunk))]);
    const ended = [...parser.end()];
    return observation(
      {
        fed,
        ended,
        ...(schema !== undefined && { partials: partialsOf(c.chunks, packageOptions, schema) }),
      },
      {
        "verb:createStreamParser": "fed",
        "verb:feed": "fed",
        "verb:end": "ended",
        "representation:chunks": "fed",
        "delivery:values": "fed",
        "terminal:end": "ended",
        ...chunkCoverage(c.chunks, "fed"),
      },
      options,
    );
  }

  const input = wholeInputOf(c);
  if (input === undefined) throw new Error(`${c.id}: whole-input observation received chunks`);
  // Whole-input verbs take parse options only; a stream key here is a defective case, which
  // validation throws on. Typed as such, so the call states the contract it relies on.
  const wholeOptions = packageOptions as AzaJsonParserOptions;
  const raw: Record<string, unknown> = {};
  for (const [surface, verb] of WHOLE_VERBS)
    raw[surface] = TYPESCRIPT_VERBS[verb](input, wholeOptions);
  const parsed = raw.parse as ReturnType<typeof parse>;
  if (
    compareBare &&
    options.select === undefined &&
    options.diagnostics !== false &&
    options.diagnostics !== undefined
  ) {
    // Disabling reports can change the reader before it sees the first token.
    raw.parseBare = parse(input, { ...wholeOptions, diagnostics: false, locations: false });
  }
  if (c.normalize !== undefined) {
    // `open` is derived from `pending`, so observing it would compare one fact twice.
    const normalized = normalize(
      ruleOf(c.normalize),
      parsed.ok
        ? { value: parsed.value, cut: parsed.cut ?? null }
        : { value: undefined, present: false },
    );
    raw.normalize = {
      present: normalized.present,
      value: normalized.value,
      // Entry order is unspecified, so both lists are sorted by their canonical strings. A change's
      // `cause` is a nested parse failure the parse surfaces already observe; `reason` names it.
      pending: byCanonical(normalized.pending),
      changes: byCanonical(
        normalized.changes.map(({ path, sources, kind, ...rest }) => ({
          path,
          sources,
          kind,
          reason: "reason" in rest ? rest.reason : null,
        })),
      ),
      sourceCut: normalized.sourceCut,
    };
  }
  if (schema !== undefined) {
    // What the schema itself said and what projection makes of the input, on the same input and
    // options as the verbs above.
    // The order of `unrecognized` is unspecified (docs/API.md), so the record sorts it: a port that
    // fills in another order must still match. `<` on strings is UTF-16 order in both languages.
    const sorted = (list: readonly AzaJsonUnrecognizedKeyword[]): AzaJsonUnrecognizedKeyword[] =>
      list.toSorted((x, y) =>
        x.pointer === y.pointer
          ? x.keyword < y.keyword
            ? -1
            : x.keyword > y.keyword
              ? 1
              : 0
          : x.pointer < y.pointer
            ? -1
            : 1,
      );
    raw.schema = sorted(readSchema(schema).unrecognized);
    const projected = project(schema, input, wholeOptions as AzaJsonProjectOptions);
    const report = projected.diagnostics;
    raw.project =
      report === undefined
        ? projected
        : { ...projected, diagnostics: { ...report, unrecognized: sorted(report.unrecognized) } };
  }
  if (parsed.ok && options.select === undefined) raw.stringify = stringify(parsed.value);
  // `shape` drops `select`, `skip` and root filters itself; a selecting row observes matches.
  if (options.select === undefined) raw.shape = shapeObservation(shape(input, wholeOptions));
  if (parsed.ok && c.stringifyBounds === true) {
    const encoded = stringify(parsed.value);
    if (encoded.ok) {
      const size = encoded.value.length;
      // `maxOutput` must be a positive integer, so a one-character encoding has no "below" bound.
      if (size > 1) raw.stringifyBelow = stringify(parsed.value, { maxOutput: size - 1 });
      raw.stringifyAt = stringify(parsed.value, { maxOutput: size });
      raw.stringifyAbove = stringify(parsed.value, { maxOutput: size + 1 });
    }
  }
  return observation(
    raw,
    {
      [c.bytes === undefined ? "representation:text" : "representation:bytes"]: "parse",
      "delivery:values": "parse",
    },
    options,
  );
}

/** Canonical results retained for callers that compare observations without coverage metadata. */
export const observe = (c: Case): Record<string, string> => observeCase(c).observed;
