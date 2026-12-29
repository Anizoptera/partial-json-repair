// SPDX-License-Identifier: Apache-2.0

/**
 * Consumer fixtures for `size-check.ts` and `platform-check.ts`, as data rows.
 *
 * Each row is the source of one consumer module that imports the PACKED package by its public name and
 * exports `run()`. A new feature needs a row edit, never harness code. Every row runs: a row naming an
 * export the package lacks fails its build, because a skipped row would read as a pass.
 *
 */
import { FEATURE_MARKERS } from "./consumer-markers";

/** A dist module, named by its basename without `.js` (e.g. `report` for `dist/report.js`). */
export type DistModule = string;

export type Fixture = {
  readonly id: string;
  /** What the row proves, one line, for the report. */
  readonly job: string;
  /** Module text. Must `export async function run()` unless `empty` is set. */
  readonly source: string;
  /** Dist modules that must contribute zero bytes anywhere, including unused lazy chunks. */
  readonly absent: readonly DistModule[];
  /** Controlled literals distinguish optional code from shared helpers attributed to one module. */
  readonly markers?: Readonly<Record<string, "present" | "absent">>;
  /** Execution machinery may remain reachable, but must contribute zero bytes to startup. */
  readonly notAtStartup?: readonly DistModule[];
  /** Dist modules that must contribute bytes somewhere in the output (survival of required code). */
  readonly present?: readonly DistModule[];
  /** Dist modules that must stay out of the initial (statically loaded) chunks yet be emitted. */
  readonly lazy?: readonly DistModule[];
  /** No package module may contribute bytes at all: the `sideEffects: false` and unused-import proof. */
  readonly empty?: true;
  /**
   * The row runs the async worker, which changes two things:
   * - A bundler that does not emit `new Worker(new URL(...))` builds it with the README recipe (the
   *   worker and receiver as named extra entries), because that is what such an app ships.
   * - Behaviour is judged in browsers only (`platform-check.ts`). The size check runs bundles in
   *   Bun, where `process` sends the package down its Node branch, so the worker result there
   *   measures the host, not the bundle: Vite stubs `node:worker_threads`, and webpack inlines the
   *   source file's `import.meta.url`, which happens to work.
   */
  readonly worker?: true;
};

const PKG = "partial-json-repair";

// Each async strategy is its own import cost (HLD D5): a consumer that never runs a worker ships no
// worker code, one that forces the worker ships no cooperative executor, and a synchronous consumer
// ships neither. Listing every module of a strategy, not a sample, is what makes retention of any
// one of them fail.
const WORKER_MODULES: readonly DistModule[] = [
  "async-worker",
  "worker-executor",
  "worker-host",
  "worker-message",
  "worker-output",
  "worker-receive",
  "worker-unavailable",
];
const COOPERATIVE_MODULES: readonly DistModule[] = ["cooperative-executor", "same-thread-strategy"];
const ASYNC_MODULES: readonly DistModule[] = [
  ...WORKER_MODULES,
  ...COOPERATIVE_MODULES,
  "async",
  "async-configuration",
  "async-operation",
  "async-parser",
  "joined-stop-signal",
  "repair-async",
  // Not `repair-operation`: synchronous `repair` drains the same resumable projection.
  "span-async",
  "span-operation",
  "whole-operation",
];

/**
 * Shared inputs. Damaged on purpose: a truncation, a trailing comma, a single-quoted key, a comment, a
 * non-finite number and a lone surrogate exercise recovery paths whose values `JSON.stringify` would hide.
 */
export const INPUTS: readonly string[] = [
  '{"a":[1,2,',
  "{'k': 'v', n: NaN, i: -Infinity, z: -0,}",
  '// lead\n{"x": "\\ud800", "y": [true, null, undefined]}',
  'reply: ```json\n{"tool":"run","args":{"id":7}}\n``` done',
  "[1e400, 9007199254740993, 0x1F]",
  "",
];

const inputs = `const INPUTS = ${JSON.stringify(INPUTS)};`;

// Platform case names map to these same packed-consumer rows; missing rows fail at lookup.
export const PLATFORM_PARTS = {
  parse: "parse",
  stream: "stream-view",
  cooperative: "async-cooperative-abort",
  worker: "forced-worker",
  decodedFragments: "decoded-fragments",
  sourceFragments: "source-fragments",
} as const;

const ROWS: readonly Fixture[] = [
  {
    id: "normalize-json",
    job: "decode nested JSON without coupling ordinary normalization to a parser",
    source: `import { normalize, json } from "${PKG}";
export async function run() {
  const decoded = normalize({ convert: json }, { value: '{"count":123,"text":"hello"}' });
  if (!decoded.present || decoded.value.count !== 123) throw new Error("nested JSON failed");
  const partial = normalize({ convert: json }, { value: '{"count":12', cut: { path: [], kind: "string", text: "" } });
  const mapped = normalize({ fields: { count: {} } }, partial);
  if (Object.hasOwn(mapped.value, "count") || !mapped.pending.some((item) => item.path.length === 1 && item.path[0] === "count" && item.state === "withheld")) throw new Error("nested token escaped");
  return decoded;
}
`,
    present: [
      "normalize",
      "normalize-json",
      "normalize-rules",
      "normalize-convert",
      "normalize-completion",
      "normalize-choices",
      "normalize-source",
      "normalize-fields",
      "whole-input",
      "parser-stream",
      "snapshot-owned",
      "transport",
    ],
    absent: ["schema", "project", "report", "picks"],
  },
  {
    id: "normalize",
    job: "normalize recovered fields without importing a parser, schema or transfer",
    source: `import { normalize } from "${PKG}";
export async function run() {
  const rule = { from: "payload", fields: {
    score: { first: [{ from: "rating", convert: ["number", { kind: "within", min: 0, max: 1 }] }, { from: "rating", convert: "number" }] },
    average: { collect: [{ from: "rating", convert: "number" }, { from: "zero" }], convert: "mean" },
    locale: { from: { root: "locale" } },
    facts: { from: { root: "facts" }, convert: "entries" },
    labels: { from: { root: "labels" }, convert: { kind: "split", separator: [",", ";"] } },
    rows: { from: "rows", first: [{ items: { fields: { text: { from: [[]] } } } }, { collect: [{ fields: { text: { from: [[]] } } }] }] }
  } };
  const result = normalize(rule, { value: { locale: "en", labels: "one,two;three", facts: { count: 0 }, payload: { rating: "+0xC", zero: 0, rows: "hello" } } });
  if (!result.present || result.value.score !== 12 || result.value.average !== 6) throw new Error("normalization failed");
  if (result.value.locale !== "en" || result.value.rows.length !== 1 || result.value.rows[0].text !== "hello") throw new Error("normalization scope failed");
  if (result.value.labels.length !== 3 || result.value.labels[2] !== "three") throw new Error("normalization split failed");
  if (normalize({ items: { collect: [{ from: [[0]] }, { from: [[1]], convert: "string" }], convert: { kind: "join", separator: ": " } } }, { value: result.value.facts }).value[0] !== "count: 0") throw new Error("normalization entries failed");
  return result;
}
`,
    present: [
      "normalize",
      "normalize-rules",
      "normalize-convert",
      "normalize-completion",
      "normalize-choices",
      "normalize-source",
      "normalize-fields",
      "number-conversion",
    ],
    absent: [
      "schema",
      "schema-fit",
      "project",
      "parser-stream",
      "whole-input",
      "transport",
      "report",
      "picks",
    ],
  },
  {
    id: "transfer-bytes",
    job: "send bytes through native network streams with local backend failure handling",
    source: `import { encodeUpdateBytes } from "${PKG}";
export async function run() {
  const stream = encodeUpdateBytes([{ ok: true, value: { text: "received" } }], failure => { throw new Error(failure.kind); });
  let bytes = 0;
  try {
    for await (const packet of stream) bytes += packet.byteLength;
    if (!bytes) throw new Error("missing encoded body");
    return bytes;
  } finally { await stream.return?.(); }
}
`,
    present: [
      "transfer-bytes",
      "transfer-encode",
      "transfer-change",
      "transfer-text",
      "transfer-index",
      "transfer-apply",
      "transfer-value",
      "transfer-wire",
      "transfer-settings",
    ],
    absent: [
      "transfer-decode",
      "transfer-readonly",
      "parser-stream",
      "report",
      "schema",
      "whole-input",
    ],
  },
  {
    id: "transfer-encode",
    job: "encode repaired values without importing recovery or client receipt",
    source: `import { encodeUpdates } from "${PKG}";
export async function run() {
  const stream = encodeUpdates([{ ok: true, value: { text: "received" }, complete: true }]);
  let bytes = 0;
  try {
    for await (const result of stream) {
      if (!result.ok) throw new Error(result.failure.kind);
      bytes += result.value.byteLength;
    }
    if (!bytes) throw new Error("missing encoded updates");
    return bytes;
  } finally { await stream.close(); }
}
`,
    present: [
      "transfer-encode",
      "transfer-change",
      "transfer-text",
      "transfer-index",
      "transfer-apply",
      "transfer-value",
      "transfer-wire",
      "transfer-settings",
    ],
    absent: [
      "transfer-decode",
      "transfer-readonly",
      "parser-stream",
      "report",
      "schema",
      "whole-input",
    ],
  },
  {
    id: "transfer-decode",
    job: "receive a repaired value without importing encoding or recovery",
    source: `import { decodeUpdates } from "${PKG}";
export async function run() {
  const wire = '["partial-json-repair/2"]\\n[0,[[0,[0],[["string","received"]]]]]\\n[1]\\n';
  const stream = decodeUpdates([wire]);
  let values = 0;
  try {
    for await (const result of stream) {
      if (!result.ok || result.value !== "received") throw new Error("incorrect received update");
      values++;
    }
    if (values !== 1) throw new Error("missing or repeated update");
    return values;
  } finally { await stream.close(); }
}
`,
    present: [
      "transfer-decode",
      "transfer-apply",
      "transfer-value",
      "transfer-wire",
      "transfer-readonly",
      "transfer-settings",
    ],
    absent: [
      "transfer-text",
      "transfer-index",
      "transfer-encode",
      "transfer-change",
      "parser-stream",
      "report",
      "schema",
      "whole-input",
    ],
  },
  {
    id: "live-view-push",
    job: "read growing containers without copies while rejecting writes into parser state",
    source: `import { createStreamParser, liveView } from "${PKG}";
export async function run() {
  const parser = createStreamParser({ view: liveView });
  try {
    for (const _ of parser.feed('{"done":{"n":1},"body":"a'));
    const reading = parser.current();
    if (!reading.outcome.ok || !reading.outcome.value) throw new Error("missing live reading");
    const root = reading.outcome.value.value;
    if (root.body !== "a" || Reflect.set(root.done, "n", 9) || "snapshot" in parser)
      throw new Error("live access lost its prefix or write protection");
    for (const _ of parser.feed('b"} '));
    if (root.body !== "ab" || root.done.n !== 1) throw new Error("live access stopped following input");
    return [reading.kind, root.body, root.done.n];
  } finally { parser.close(); }
}
`,
    present: ["snapshot-live"],
    absent: ["snapshot-owned", "snapshot-shared", "report", "schema", "whole-input"],
  },
  {
    id: "live-preview-pull",
    job: "deliver live prefixes automatically and completed roots exactly once",
    source: `import { parseStream, LIVE_PREVIEW } from "${PKG}";
export async function run() {
  const stream = parseStream('{"body":"' + 'x'.repeat(8192) + '"} ', LIVE_PREVIEW);
  let held, updates = 0, roots = 0;
  try {
    for await (const item of stream) {
      if (item.kind === "live") {
        if (!item.outcome.ok || !item.outcome.value.body.length) throw new Error("missing live prefix");
        held = item.outcome.value;
        if (Reflect.set(held, "body", "changed")) throw new Error("live update permits writes");
        updates++;
      } else {
        if (!item.ok || item.value.body.length !== 8192) throw new Error("completed live content lost");
        roots++;
      }
    }
    if (!updates || roots !== 1 || held.body.length !== 8192 || "snapshot" in stream)
      throw new Error("live delivery lost progress, finality or its changing identity");
    return [true, roots, held.body.length];
  } finally { await stream.close(); }
}
`,
    present: ["snapshot-live", "live-preview", "preview"],
    absent: ["snapshot-owned", "snapshot-shared", "report", "schema", "whole-input"],
  },
  {
    id: "unfrozen-view-push",
    job: "share completed branches without freezing while retaining stable snapshots",
    source: `import { createStreamParser, unfrozenSharedView } from "${PKG}";
export async function run() {
  const parser = createStreamParser({ view: unfrozenSharedView });
  try {
    for (const _ of parser.feed('{"done":[1,2],"body":"a'));
    const before = parser.snapshot();
    for (const _ of parser.feed('b"} '));
    const after = parser.snapshot();
    if (!before.ok || !after.ok || !before.value || !after.value ||
        Object.isFrozen(before.value.value.done) || before.value.value.body !== "a" ||
        after.value.value.body !== "ab" || before.value.value.done !== after.value.value.done)
      throw new Error("unfrozen sharing lost stability, identity or its opt-out");
    return [before, after];
  } finally { parser.close(); }
}
`,
    present: ["snapshot-unfrozen", "snapshot-shared"],
    absent: ["snapshot-owned", "report", "schema", "whole-input"],
  },
  {
    id: "unfrozen-view-pull",
    job: "combine automatic previews with caller-managed read-only branches",
    source: `import { parseStream, STREAMING_PREVIEW, unfrozenSharedView } from "${PKG}";
export async function run() {
  const stream = parseStream('{"done":[1,2],"body":"' + 'x'.repeat(8192) + '"} ', {
    ...STREAMING_PREVIEW, view: unfrozenSharedView
  });
  let previews = 0, roots = 0;
  try {
    for await (const item of stream) {
      const outcome = item.kind === "preview" ? item.outcome : item;
      if (!outcome.ok || Object.isFrozen(outcome.value.done)) throw new Error("unfrozen preview refused or frozen");
      if (item.kind === "preview") previews++;
      else { roots++; if (outcome.value.body.length !== 8192) throw new Error("completed content lost"); }
    }
    if (!previews || roots !== 1) throw new Error("unfrozen preview delivery lost");
    return [true, roots];
  } finally { await stream.close(); }
}
`,
    present: ["snapshot-unfrozen", "snapshot-shared", "streaming-preview", "preview"],
    absent: ["snapshot-owned", "report", "schema", "whole-input"],
  },
  {
    id: "network-preview",
    job: "publish coalesced unmarked previews without delaying completed roots",
    source: `import { parseStream, NETWORK_PREVIEW } from "${PKG}";
export async function run() {
  const stream = parseStream('{"body":"' + 'x'.repeat(8192) + '"} ', NETWORK_PREVIEW);
  let previews = 0, roots = 0;
  try {
    for await (const item of stream) {
      if (item.kind === "preview") {
        if (!item.outcome.ok || !/^x+$/.test(item.outcome.value.body)) throw new Error("network prefix changed source");
        previews++;
      } else {
        if (!item.ok || item.value.body.length !== 8192) throw new Error("completed content lost");
        roots++;
      }
    }
    if (!previews || roots !== 1) throw new Error("network delivery lost");
    return [true, roots];
  } finally { await stream.close(); }
}
`,
    present: [
      "network-preview",
      "stream-pacing",
      "preview",
      "snapshot-shared",
      "cooperative-budget",
    ],
    absent: ["report", "schema", "snapshot-owned", "whole-input"],
  },
  {
    id: "streaming-pacing",
    job: "configure host cooperation independently of preview publication",
    source: `import { parseStream, streamPacing, STREAMING_PREVIEW } from "${PKG}";
export async function run() {
  const stream = parseStream('{"body":"' + 'x'.repeat(8192) + '"} ', {
    ...STREAMING_PREVIEW, pacing: streamPacing({ workMilliseconds: 3, publicationMilliseconds: 0 })
  });
  const roots = [];
  let previews = 0;
  try {
    for await (const item of stream) {
      if (item.kind === "preview") previews++;
      else roots.push(item);
    }
    if (previews < 2 || roots.length !== 1 || !roots[0].ok || roots[0].value.body.length !== 8192)
      throw new Error("pacing changed progress or completed content");
    return [previews > 1, roots.length];
  } finally { await stream.close(); }
}
`,
    present: [
      "stream-pacing",
      "streaming-preview",
      "preview",
      "snapshot-shared",
      "cooperative-budget",
    ],
    absent: ["report", "schema", "snapshot-owned", "whole-input"],
  },
  {
    id: "streaming-preview-push",
    job: "render growing strings with automatic markers through the push stream API",
    source: `import { createStreamParser, STREAMING_PREVIEW } from "${PKG}";
export async function run() {
  const stream = createStreamParser(STREAMING_PREVIEW);
  try {
    const out = [];
    for (const chunk of ['{"body":"Hel', 'lo', '","next":', '1} ']) {
      for (const item of stream.feed(chunk)) out.push(item);
    }
    for (const item of stream.end()) out.push(item);
    return out;
  } finally { stream.close(); }
}
`,
    present: ["streaming-preview", "snapshot-shared", "preview"],
    absent: ["snapshot-owned", "report", "schema", "whole-input", "cooperative-budget"],
  },
  {
    id: "streaming-preview-pull",
    job: "deliver growing strings from a large source chunk before its root completes",
    source: `import { parseStream, STREAMING_PREVIEW } from "${PKG}";
export async function run() {
  const stream = parseStream(['{"body":"' + 'x'.repeat(8192) + '"} '], STREAMING_PREVIEW);
  try {
    let first = true;
    let previews = 0;
    let completed = 0;
    for await (const item of stream) {
      if (first && item.kind !== "preview") throw new Error("large chunk completed before preview");
      first = false;
      if (item.kind === "preview") {
        if (!item.outcome.ok || item.outcome.complete !== false || item.outcome.cut.kind !== "string")
          throw new Error("preview lost string completion");
        previews++;
      } else if (item.ok) completed++;
      else throw new Error("large chunk failed");
    }
    if (previews === 0 || completed !== 1) throw new Error("preview or completed value was lost");
    return ["preview before completion", completed];
  }
  finally { await stream.close(); }
}
`,
    present: ["streaming-preview", "snapshot-shared", "preview", "cooperative-budget"],
    absent: ["snapshot-owned", "report", "schema", "whole-input"],
  },
  {
    id: "configured-parse",
    job: "a reusable parser used only for parsing must not retain other operations",
    source: `import { initParser, parse } from "${PKG}";
${inputs}
export async function run() {
  const parser = initParser();
  try { return INPUTS.map((text) => parse(text, parser)); }
  finally { parser.close(); }
}
`,
    absent: [
      "edit-log",
      "whole-iteration",
      "repair-splice",
      "stream",
      "stream-scalars",
      "snapshot",
      "cooperative-budget",
    ],
    markers: { [FEATURE_MARKERS.transport]: "absent" },
  },
  {
    id: "parse",
    job: "one root export: parse only",
    source: `import { parse } from "${PKG}";\n${inputs}\nexport async function run() { return INPUTS.map((t) => parse(t)); }\n`,
    // `positions` and `scan-diagnostics` are core: a default refusal still reports its verdict,
    // line and column (src/AGENTS.md). `report` and `picks` hold only what a report or a selection adds.
    absent: [
      "edit-log",
      "whole-iteration",
      "stream-scalars",
      "parser-stream",
      "report",
      "selector",
      "picks",
      "stringify",
      "metrics",
      "try-parsers",
      "snapshot",
      "project",
      "schema",
      "schema-fit",
      "schema-partial",
      "cooperative-budget",
    ],
  },
  {
    id: "project",
    job: "a finished reply read against a schema: schema reading and repairs, never the partial walk",
    source: `import { project } from "${PKG}";
${inputs}
const SCHEMA = { type: "object", properties: { tool: { type: "string" }, args: { type: "object", properties: { id: { type: "integer" } } } } };
export async function run() { return INPUTS.map((t) => project(SCHEMA, t)); }
`,
    present: ["project", "schema", "schema-fit"],
    absent: ["schema-partial", "stream-scalars", "report", "picks", "stringify"],
  },
  {
    id: "project-partial",
    job: "a streamed reply rendered against a schema: schema reading and the partial walk, never the repairs",
    source: `import { parse, projectPartial } from "${PKG}";
${inputs}
const SCHEMA = { type: "object", properties: { tool: { type: "string" }, args: { type: "object" } } };
export async function run() {
  return INPUTS.map((t) => { const done = parse(t); return done.ok ? projectPartial(SCHEMA, done) : undefined; });
}
`,
    present: ["schema", "schema-partial"],
    absent: ["project", "schema-fit", "stream-scalars", "report", "picks", "stringify"],
  },
  {
    id: "parse-many",
    job: "one root export: synchronous iteration without stream or async machinery",
    source: `import { parseMany } from "${PKG}";
${inputs}
export async function run() {
  return [...INPUTS, '{"a":1} {"b":2}'].map((text) => [...parseMany(text)]);
}
`,
    absent: [
      "edit-log",
      "stream-scalars",
      "report",
      "selector",
      "picks",
      "stringify",
      "metrics",
      "try-parsers",
      "snapshot",
      "async",
      "async-worker",
      "safe-text",
      "worker-executor",
      "cooperative-executor",
    ],
  },
  {
    id: "repair",
    job: "one root export: repair text without iteration, stream, report or async machinery",
    source: `import { repair } from "${PKG}";\n${inputs}\nexport async function run() { return INPUTS.map((t) => repair(t)); }\n`,
    absent: [
      "whole-iteration",
      "stream-scalars",
      "report",
      "selector",
      "picks",
      "stringify",
      "metrics",
      "try-parsers",
      "snapshot",
      "async",
      "async-worker",
      "safe-text",
      "worker-executor",
      "cooperative-executor",
    ],
  },
  {
    id: "find-json-span",
    // Span finding builds no output text, so the repair edit machinery must not ride along.
    job: "one root export: locate JSON without repair, iteration, stream, report or async machinery",
    source: `import { findJsonSpan } from "${PKG}";\n${inputs}\nexport async function run() { return INPUTS.map((t) => findJsonSpan(t)); }\n`,
    absent: [
      "edit-log",
      "repair-splice",
      "repair-operation",
      "whole-iteration",
      "stream-scalars",
      "report",
      "selector",
      "picks",
      "stringify",
      "metrics",
      "try-parsers",
      "snapshot",
      "async",
      "async-worker",
      "safe-text",
      "worker-executor",
      "cooperative-executor",
    ],
  },
  {
    id: "stream",
    job: "stream values without snapshots or scalar fragments",
    source: `import { parseStream } from "${PKG}";
export async function run() {
  const out = [];
  for await (const value of parseStream(['{"a":[1,', '2]}'])) out.push(value);
  const bounded = [];
  for (const token of ['1.' + '0'.repeat(40), ...['0x', '0b', '0o'].map(prefix => prefix + '0'.repeat(40) + '1')]) {
    const recovered = [];
    for await (const value of parseStream(['{"big":' + token, ',"ok":true}\\n{"next":1}\\n'], { maxRetained: 8 })) recovered.push(value);
    if (recovered.length !== 2 || !recovered[0]?.ok || recovered[0].value?.big !== 1 || recovered[0].value?.ok !== true || recovered[0].limited !== undefined || !recovered[1]?.ok || recovered[1].value?.next !== 1)
    throw new Error('numeric source retention lost a value or later record');
    bounded.push(...recovered);
  }
  for (const token of ['1.' + '0'.repeat(40), '"' + 'a'.repeat(40) + '"']) {
    const recovered = [];
    for await (const value of parseStream([token, '\\n{"next":1}\\n'], { maxRetained: 8 })) recovered.push(value);
    const numeric = token[0] !== '"';
    if (recovered.length !== (numeric ? 2 : 1) || !recovered.at(-1)?.ok || recovered.at(-1).value?.next !== 1 || (numeric && recovered[0].value !== 1) || (!numeric && recovered[0].limited?.[0]?.kind !== 'retained-cut'))
      throw new Error('root retention lost a recoverable value, cut or later record');
    bounded.push(...recovered);
  }
  out.push(...bounded);
  return out;
}
`,
    // A stream never reads input whole: the whole-input route (pre-scan, whole reader) is parse's.
    // `builtin-route` stays: streams build undamaged containers natively with its slice proof.
    present: ["cooperative-budget", "stream-number", "stream-radix"],
    absent: [
      "snapshot",
      "snapshot-owned",
      "snapshot-shared",
      "source-fragments",
      "source-picks",
      "picks",
      "report",
      "metrics",
      "whole-reader",
      "whole-source",
      "whole-input",
      "pre-scan",
    ],
  },
  {
    id: "stream-view",
    job: "parseStream with independent owned snapshots between chunks",
    source: `import { ownedView, parseStream } from "${PKG}";
const CHUNKS = ['{"a":[1,', '2],"b":"x', 'y"} [3', ',4]', ' {"c":tr'];
export async function run() {
  const out = [];
  let stream;
  async function* source() {
    for (const chunk of CHUNKS) { yield chunk; out.push({ snapshot: stream.snapshot() }); }
  }
  stream = parseStream(source(), { view: ownedView, summary: true });
  for await (const item of stream) out.push({ item });
  return out;
}
`,
    absent: [
      "snapshot-shared",
      "edit-log",
      "report",
      "selector",
      "picks",
      "stringify",
      "metrics",
      "try-parsers",
      "async-worker",
      "safe-text",
      "worker-executor",
    ],
    present: ["snapshot", "snapshot-owned"],
    markers: { [FEATURE_MARKERS.transport]: "present" },
  },
  {
    id: "stream-shared-view",
    job: "shared snapshots preserve identity without importing full-tree snapshot copying",
    source: `import { createStreamParser, sharedView } from "${PKG}";
export async function run() {
  const parser = createStreamParser({ view: sharedView });
  // for-of, not a discarded [...feed()]: Terser 5.51.2 rewrites that spread into a call that never
  // iterates, for any generator, so the check would measure Terser instead of this package.
  try {
    for (const _ of parser.feed('{"left":[1,2],"right":"a'));
    const before = parser.snapshot();
    if (parser.snapshot() !== before) throw new Error("shared snapshot changed without input");
    for (const _ of parser.feed('b"}'));
    const after = parser.snapshot();
    if (!before.ok || !after.ok || before.value === undefined || after.value === undefined ||
      before.value.value.left !== after.value.value.left)
      throw new Error("shared snapshot lost its completed branch");
    return [before, after, [...parser.end()]];
  } finally { parser.close(); }
}
`,
    absent: ["snapshot-owned", "source-fragments", "source-picks", "picks", "report", "metrics"],
    present: ["snapshot", "snapshot-shared"],
  },
  {
    id: "forced-worker",
    job: "/async with execution worker: worker code outside the initial chunk, works after the first call",
    source: `import { parseAsync, parseManyAsync, worker } from "${PKG}/async";
${inputs}
export async function run() {
  const out = [];
  for (const t of INPUTS) out.push(await parseAsync(t, { execution: worker }));
  // Too large to cross in one message, so it crosses in pieces; summarised to keep the output small.
  const wide = await parseAsync("[" + '{"a":1,"b":"xy"},'.repeat(20000) + "0]", { execution: worker });
  out.push(wide.ok ? [wide.value.length, Object.keys(wide.value[7]), wide.value[19999], wide.value[20000]] : wide);
  const many = [];
  for await (const v of parseManyAsync('{"a":1} [2,3,] "s', { execution: worker })) many.push(v);
  out.push(many);
  return out;
}
`,
    // The worker runs the same-thread executor; the app's thread reaches it only through `auto`
    // or `cooperative`, so it must not load at startup.
    absent: ["stringify", "metrics", "try-parsers"],
    notAtStartup: COOPERATIVE_MODULES,
    present: ["async-worker"],
    worker: true,
    // Generic workers rebuild requested features; D5 permits this code only outside startup.
    lazy: ["worker-executor", "async-worker", "worker-output", "report", "selector", "picks"],
  },
  {
    id: "async-cooperative-abort",
    job: "/async cooperative with an abort mid-input; auto on a small input",
    source: `import { parseAsync, cooperative } from "${PKG}/async";
const BIG = "[" + "1,".repeat(300000) + "1]";
export async function run() {
  const controller = new AbortController();
  const pending = parseAsync(BIG, { execution: cooperative, signal: controller.signal });
  controller.abort("stop");
  const stopped = await pending;
  if (stopped.ok || stopped.failure.kind !== "aborted" || stopped.failure.reason !== "stop")
    throw new Error("cooperative cancellation must preserve the typed abort and reason");
  // Immediate cancellation can precede recovery; any available prefix must still be the input array.
  if (stopped.failure.recovered !== undefined && !Array.isArray(stopped.failure.recovered.value))
    throw new Error("cooperative cancellation recovered a value unrelated to the input array");
  const aborted = { ok: false, kind: stopped.failure.kind, reason: stopped.failure.reason };
  return [aborted, await parseAsync('{"a":[1,', { execution: cooperative })];
}
`,
    // A named strategy ships alone (HLD D5): no worker byte, and no feature only a worker rebuilds.
    present: ["cooperative-budget"],
    absent: [
      "stringify",
      "metrics",
      "try-parsers",
      "span-async",
      "joined-stop-signal",
      ...WORKER_MODULES,
      "report",
      "selector",
      "picks",
      "repair-splice",
      "repair-operation",
      "span-operation",
    ],
  },
  {
    id: "configured-async-parse",
    job: "reusable async parsing without unrelated operation projections at startup",
    source: `import { cooperative, initAsyncParser, parseAsync } from "${PKG}/async";
export async function run() {
  const parser = initAsyncParser({ execution: cooperative });
  try { return await parseAsync('{"a":[1,', parser); }
  finally { parser.close(); }
}
`,
    absent: [
      "repair-async",
      "span-async",
      "metrics",
      "stringify",
      "try-parsers",
      ...WORKER_MODULES,
      "repair-operation",
      "repair-splice",
      "span-operation",
    ],
  },
  {
    id: "import-named-unused",
    job: "import-only: a named import that is never called",
    source: `import { parse, parseStream } from "${PKG}";\nimport { parseAsync } from "${PKG}/async";\nexport const keep = 0;\n`,
    absent: [],
    empty: true,
  },
  {
    id: "import-bare",
    job: "import-only: bare side-effect import of the root and /async, nothing called",
    source: `import "${PKG}";\nimport "${PKG}/async";\nexport const keep = 0;\n`,
    absent: [],
    empty: true,
  },
  {
    id: "stringify",
    job: "stringify alone: no parser code",
    source: `import { stringify } from "${PKG}";\nexport async function run() { return [stringify({ a: [1, "x"], b: null }), stringify([NaN, -0, "\\ud800"])]; }\n`,
    absent: [
      "scan",
      "builder",
      "parser",
      "scan-diagnostics",
      "report",
      "selector",
      "picks",
      "positions",
      "metrics",
      "try-parsers",
      "async-worker",
      "safe-text",
      "worker-executor",
      "sorted-keys",
    ],
    present: ["stringify"],
  },
  {
    id: "stringify-sorted",
    job: "stringify writing members in key order",
    source: `import { stringify, sortedKeys } from "${PKG}";\nexport async function run() { return [stringify({ b: 1, a: [{ d: 1, c: 2 }] }, { keyOrder: sortedKeys })]; }\n`,
    absent: ["scan", "builder", "parser", "selector", "picks"],
    present: ["stringify", "sorted-keys"],
  },
  {
    id: "metrics",
    job: "parse counted by a createMetrics scope",
    source: `import { createMetrics, parse } from "${PKG}";\n${inputs}\nexport async function run() { const m = createMetrics(); return INPUTS.map((t) => parse(t, m)); }\n`,
    absent: [
      "selector",
      "picks",
      "stringify",
      "try-parsers",
      "async-worker",
      "safe-text",
      "worker-executor",
      "snapshot",
      "stream-scalars",
    ],
    present: ["metrics"],
    markers: { [FEATURE_MARKERS.transport]: "absent" },
  },
  {
    id: "try-parsers",
    job: "tryParsers over a caller's parser chain: no recovery core",
    source: `import { tryParsers } from "${PKG}";\n${inputs}\nexport async function run() { return INPUTS.map((t) => tryParsers(t, [JSON.parse])); }\n`,
    absent: [
      "scan",
      "builder",
      "scan-diagnostics",
      "report",
      "selector",
      "picks",
      "positions",
      "stringify",
      "metrics",
      "async-worker",
      "safe-text",
      "worker-executor",
    ],
    present: ["try-parsers"],
  },
  // A feature is passed as the imported value, e.g. `{ diagnostics }`: one root, no feature subpaths.
  // `locations` has no module of its own: span arithmetic is the position code every refusal needs.
  {
    id: "diagnostics-feature",
    job: "parse + diagnostics feature value; heaviest sibling selector absent",
    source: `import { parse, diagnostics } from "${PKG}";\n${inputs}\nexport async function run() { return INPUTS.map((t) => parse(t, { diagnostics })); }\n`,
    absent: [
      "selector",
      "picks",
      "stringify",
      "metrics",
      "try-parsers",
      "async-worker",
      "safe-text",
      "worker-executor",
    ],
    present: ["report"],
  },
  {
    id: "locations-feature",
    job: "parse + locations feature value; diagnostics and selector absent",
    source: `import { parse, locations } from "${PKG}";\n${inputs}\nexport async function run() { return INPUTS.map((t) => parse(t, { locations })); }\n`,
    absent: [
      "report",
      "selector",
      "picks",
      "stringify",
      "metrics",
      "try-parsers",
      "async-worker",
      "safe-text",
      "worker-executor",
    ],
    present: ["positions"],
  },
  {
    id: "safe-text-feature",
    job: "parse + safeText feature value; diagnostics and selector absent",
    source: `import { parse, safeText } from "${PKG}";\n${inputs}\nexport async function run() { return INPUTS.map((t) => parse(t, { safeText })); }\n`,
    absent: [
      "report",
      "selector",
      "picks",
      "stringify",
      "metrics",
      "try-parsers",
      "async-worker",
      "worker-executor",
    ],
    present: ["safe-text"],
  },
  {
    id: "select-feature",
    job: "selected values without decoded scalar-fragment delivery",
    source: `import { parse, select, ANY_DEPTH } from "${PKG}";\n${inputs}\nexport async function run() { return INPUTS.map((t) => parse(t, { select: select([[ANY_DEPTH, "id"]]) })); }\n`,
    absent: [
      "decoded-fragments",
      "decoded-picks",
      "source-fragments",
      "source-picks",
      "report",
      "snapshot",
      "stringify",
      "metrics",
      "try-parsers",
      "async-worker",
      "safe-text",
      "worker-executor",
      // Exact-key selection ships no text matching and no index ranges (HLD D5).
      "text-match",
      "index-range",
    ],
    present: ["selector", "picks"],
    markers: { [FEATURE_MARKERS["scalar fragments"]]: "absent" },
  },
  {
    id: "select-index-range",
    job: "a run of an array's elements, with their paths",
    source: `import { parse, select, indexRange, ANY_DEPTH } from "${PKG}";\n${inputs}\nexport async function run() { return INPUTS.map((t) => parse(t, { select: select([[ANY_DEPTH, indexRange({ from: 1 })]]) })); }\n`,
    absent: ["decoded-fragments", "source-fragments", "report", "snapshot", "text-match"],
    present: ["selector", "picks", "index-range"],
  },
  {
    id: "select-text-match",
    job: "structural search: keys by part of their name and scalars by their text, with paths",
    source: `import { parse, select, keyMatch, valueMatch, ANY_DEPTH } from "${PKG}";\n${inputs}\nexport async function run() { return INPUTS.map((t) => parse(t, { select: select([[ANY_DEPTH, keyMatch({ suffix: "Id" })], [ANY_DEPTH, valueMatch({ contains: "a" })]]) })); }\n`,
    absent: [
      "decoded-fragments",
      "decoded-picks",
      "source-fragments",
      "source-picks",
      "report",
      "snapshot",
      "stringify",
      "metrics",
      "worker-executor",
    ],
    present: ["selector", "picks", "text-match"],
    markers: { [FEATURE_MARKERS["scalar fragments"]]: "absent" },
  },
  {
    id: "shape",
    job: "the shape of unknown JSON (paths, types, counts, lengths) from the values a parse delivers",
    source: `import { shape } from "${PKG}";\n${inputs}\nexport async function run() { return INPUTS.map((t) => shape(t)); }\n`,
    absent: [
      "decoded-fragments",
      "decoded-picks",
      "source-fragments",
      "source-picks",
      "report",
      "snapshot",
      "stringify",
      "metrics",
      "worker-executor",
      "text-match",
      // A summary alone ships neither merge nor schema export, nor the selector it replaces (HLD D5).
      "shape-merge",
      "shape-schema",
      "selector",
      "picks",
    ],
    present: ["shape", "shape-accumulator", "shape-trie"],
  },
  {
    id: "shape-accumulator",
    job: "the shape of a stream summarised record by record as values arrive",
    source: `import { parseStream, shapeAccumulator } from "${PKG}";\n${inputs}\nexport async function run() { const out = []; for (const t of INPUTS) { const summary = shapeAccumulator(); for await (const item of parseStream([t])) if ("ok" in item) summary.add(item); out.push(summary.summary()); } return out; }\n`,
    absent: [
      "decoded-fragments",
      "decoded-picks",
      "source-fragments",
      "source-picks",
      "report",
      "snapshot",
      "stringify",
      "metrics",
      "worker-executor",
      "text-match",
      // A stream caller ships no whole-input shape verb, merge or schema export (HLD D5).
      "shape",
      "shape-merge",
      "shape-schema",
    ],
    present: ["shape-accumulator", "shape-trie"],
  },
  {
    id: "shape-merge",
    job: "one summary over shards or files summarised separately",
    source: `import { mergeShapes, shape } from "${PKG}";\n${inputs}\nexport async function run() { return mergeShapes(INPUTS.map((t) => shape(t))); }\n`,
    absent: [
      "decoded-fragments",
      "decoded-picks",
      "source-fragments",
      "source-picks",
      "report",
      "snapshot",
      "stringify",
      "metrics",
      "worker-executor",
      "text-match",
      "shape-schema",
    ],
    present: ["shape", "shape-accumulator", "shape-trie", "shape-merge"],
  },
  {
    id: "shape-schema",
    job: "a JSON Schema of found data for a validator, code generator or structured output",
    source: `import { shape, shapeToJsonSchema } from "${PKG}";\n${inputs}\nexport async function run() { return INPUTS.map((t) => shapeToJsonSchema(shape(t).shape)); }\n`,
    absent: [
      "decoded-fragments",
      "decoded-picks",
      "source-fragments",
      "source-picks",
      "report",
      "snapshot",
      "stringify",
      "metrics",
      "worker-executor",
      "text-match",
      "shape-merge",
    ],
    present: ["shape", "shape-accumulator", "shape-trie", "shape-schema"],
  },
  {
    id: "decoded-fragments",
    job: "decoded scalar fragments without the source-copying implementation",
    source: `import { createStreamParser, decodedFragments, select } from "${PKG}";
export async function run() {
  const parser = createStreamParser({ select: select([["x"]], { fragments: decodedFragments }) });
  try { return [...parser.feed('{"x":"a\\\\u0062'), ...parser.feed('"}'), ...parser.end()]; }
  finally { parser.close(); }
}
`,
    absent: ["source-fragments", "source-picks", "report", "metrics", "worker-executor"],
    present: ["stream-scalars", "picks", "decoded-picks"],
    markers: { [FEATURE_MARKERS["scalar fragments"]]: "present" },
  },
  {
    id: "source-fragments",
    job: "bounded source copying of selected quoted, numeric and literal-candidate scalars",
    source: `import { createStreamParser, select, sourceFragments } from "${PKG}";
export async function run() {
  const results = [];
  for (const token of ['"a\\\\u0062"', '0x' + 'f'.repeat(8192), '123' + 'a'.repeat(8192), '0x' + '0'.repeat(40) + '1tail', 'true']) {
    const parser = createStreamParser({ select: select([["x"]], { fragments: sourceFragments }), maxRetained: 128 });
    let copied = '', completion;
    const take = (items) => { for (const item of items) {
      if (!item.ok) throw new Error('source fragments refused bounded copying');
      if (item.value.kind === 'data') copied += item.value.text;
      if (item.value.kind === 'end') completion = item.value;
    } };
    try {
      take(parser.feed('{"x":'));
      for (let at = 0; at < token.length; at += 64) take(parser.feed(token.slice(at, at + 64)));
      take(parser.feed('}')); take(parser.end());
      if (copied !== token || !completion?.complete) throw new Error('source fragments lost scalar spelling');
      results.push({ length: copied.length, scalar: completion.scalar });
    } finally { parser.close(); }
  }
  return results;
}
`,
    absent: ["report", "metrics", "worker-executor"],
    present: ["source-fragments", "source-picks"],
  },
  {
    id: "skip-feature",
    job: "parse + skip without selected delivery, fragments or snapshots",
    source: `import { parse, skip, ANY_DEPTH } from "${PKG}";\n${inputs}\nexport async function run() { return INPUTS.map((t) => parse(t, { skip: skip([[ANY_DEPTH, "id"]]) })); }\n`,
    absent: [
      "report",
      "snapshot",
      "selection-copy",
      "stringify",
      "metrics",
      "try-parsers",
      "async-worker",
      "safe-text",
      "worker-executor",
    ],
    present: ["selector", "path-filter"],
  },
];

/** A consumer that never imports `/async` ships no async or worker byte; one rule, so no row forgets it. */
export const FIXTURES: readonly Fixture[] = ROWS.map((row) =>
  Object.assign(row, {
    absent: [
      ...row.absent,
      ...[
        "normalize",
        "normalize-json",
        "normalize-rules",
        "normalize-convert",
        "normalize-completion",
        "normalize-choices",
        "normalize-source",
        "normalize-fields",
        "transfer-encode",
        "transfer-decode",
        "transfer-bytes",
        "transfer-change",
        "transfer-apply",
        "transfer-value",
        "transfer-readonly",
        "transfer-settings",
      ].filter((module) => row.present?.includes(module) !== true),
      ...(row.source.includes(`"${PKG}/async"`) ? [] : ASYNC_MODULES),
      ...(row.present?.includes("streaming-preview") === true ? [] : ["streaming-preview"]),
      ...(row.present?.includes("preview") === true ? [] : ["preview"]),
      ...(row.present?.includes("stream-pacing") === true ? [] : ["stream-pacing"]),
      ...(row.present?.includes("network-preview") === true ? [] : ["network-preview"]),
      ...(row.present?.includes("snapshot-unfrozen") === true ? [] : ["snapshot-unfrozen"]),
      ...(row.present?.includes("snapshot-live") === true ? [] : ["snapshot-live"]),
      ...(row.present?.includes("live-preview") === true ? [] : ["live-preview"]),
    ],
  }),
);
