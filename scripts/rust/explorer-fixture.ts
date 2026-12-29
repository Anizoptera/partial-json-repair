// SPDX-License-Identifier: Apache-2.0
/**
 * A small, committed data set for the evidence explorer, so `explorer-check.ts --fixture` can
 * drive the page on any machine: the real report reads `evidence/`, which is git-ignored and
 * costs a replay and a benchmark run to build, so a check bound to it protects nothing on a
 * fresh checkout or in a hook.
 *
 * History uses controlled ratios so an accepted baseline change cannot erase a control.
 * Each tab gets enough rows for every
 * claim the driver checks (several inputs and Work timed values, a Library with several readers,
 * our copies beside rivals, verdicts in each tone). When the real data gains a field a tab reads,
 * add it here, or the fixture page throws and the check fails: that is the intended alarm.
 */
import bundle from "../../bench/size-baseline.json";
import { DOCUMENTS, type Sample } from "../../bench/prior-art/inspection-scope";
import { CHUNK_SIZES, SIZES, streamJob } from "../../bench/prior-art/stream-schedule";

const counts = (matched: number, differs: number) => ({
  matched,
  differs,
  blocked: 0,
  missing: 0,
  pending: 0,
});
const matrix = (differs: number) => ({
  typescript: counts(100, differs),
  rust: counts(100, differs + 1),
  nativeRecovery: counts(100, differs + 1),
});
const item = (name: string, extra: object) => ({
  name,
  defaults: [true, true, true],
  variants: {},
  examples: [],
  direct: false,
  writer: false,
  unavailable: false,
  unpaired: false,
  ...extra,
});
const measured = (ours: number, evidence: { sourceMatch?: boolean }) => ({
  ours,
  unit: "/B",
  // A legacy export can carry a ratio without its peer. It must not be ranked.
  gap: ours / 10,
  bytes: 1024,
  model: "missing",
  disputed: false,
  current: {
    insn: ours * 1024,
    cyc: ours * 200,
    bytes: 1024,
    peak: 1 << 20,
    answer: 1,
    ok: true,
    ...evidence,
  },
  entries: [],
});

const sample: Sample & { forks: number; cpu: string; revision: string } = {
  forks: 5,
  cpu: "fixture CPU",
  // A revision every checkout has: `renderPage` reads the library pins at it (`versionsOf`), so
  // the gate runs the real derivation, and a measured row no pin versions shows as a gap.
  revision: "HEAD",
  bytes: {
    ...Object.fromEntries(DOCUMENTS.map((job) => [job, 1000])),
    // Stream inputs too, so headings show the byte size the producer names, not the schedule tag.
    ...Object.fromEntries(
      SIZES.flatMap((size, at) =>
        CHUNK_SIZES.map((chunk) => [streamJob(size.label, chunk), 1024 * 4 ** (at + 1)]),
      ),
    ),
  },
  runs: {
    "rust 1.100.0": [
      { job: "clean", name: "port-yy", rate: 2000 },
      { job: "clean", name: "ours-converted", rate: 1800 },
      { job: "clean", name: "simd-json tape", rate: 2100 },
      { job: "clean", name: "simd-json reused", rate: 600 },
      { job: streamJob(SIZES[0].label, CHUNK_SIZES[0]), name: "final bytes", rate: 500 },
      // Tie the converting parse. The reference below rounds to the same display value but loses.
      { job: "clean", name: "sonic-rs", rate: 1800 },
      // This strict reader cannot supply a JSONC rate. A contradictory observation must be withheld.
      { job: "jsonc", name: "port-yy", rate: 1500 },
      // Tied with our yyjson copy, so one Library group has two calls supplying its best figure.
      { job: "clean", name: "partial-json-repair", rate: 2000 },
      { job: "jsonc", name: "partial-json-repair", rate: 1200 },
      { job: "truncated", name: "partial-json-repair", rate: 900 },
      { job: "unquoted", name: "partial-json-repair", rate: 950 },
      { job: "clean", name: "simd-json", rate: 450 },
      // A library whose JSON Lines figure comes from another call (serde_json stream) than its
      // document figure, so one Library heading folds two implementations across columns.
      { job: "clean", name: "serde_json", rate: 1799.9 },
      { job: "jsonl", name: "serde_json stream", rate: 600 },
    ],
    "native yyjson 0.13.0 rapidjson 1.1.0 simdjson 5.0.1": [
      { job: "clean", name: "yyjson", rate: 2200 },
      // The origin of our yyjson copy doing the same work: one Engine heading holds both sides.
      { job: "clean", name: "yyjson raw numbers", rate: 2300 },
      { job: "jsonc", name: "yyjson", rate: 1800 },
      { job: "clean", name: "simdjson", rate: 1900 },
    ],
    "bun 1.4.5": [
      { job: "clean", name: "JSON.parse", rate: 500 },
      { job: "clean", name: "partial-json-repair", rate: 300 },
      { job: "jsonc", name: "partial-json-repair", rate: 200 },
      // JSON Lines beside the documents for ours and a rival: what each returns there (every
      // record) is fixed by the input, so the column needs no split and the per-cell like-for-like
      // check sees one Returns value per cell.
      { job: "jsonl", name: "partial-json-repair", rate: 250 },
      { job: "jsonl", name: "jsonrepair", rate: 40 },
      { job: "clean", name: "jsonrepair", rate: 60 },
    ],
    // Stream readers share no input with the document readers above: a second job, which the
    // matrix must draw as its own table (`facets.blocks`). Ours (Frames) beside a Frames rival and
    // a Final-only rival, so the stream table also splits by Delivery. The smallest and largest
    // sizes, whose names sort backwards (`stream-1m` before `stream-4k`), so the column-order check
    // can fail.
    "stream bun 1.4.5": [SIZES[0], SIZES[2]].flatMap((size) =>
      CHUNK_SIZES.slice(0, 2).flatMap((chunk) => [
        { job: streamJob(size.label, chunk), name: "partial-json-repair", rate: 800 },
        { job: streamJob(size.label, chunk), name: "jsonriver", rate: 300 },
        { job: streamJob(size.label, chunk), name: "@streamparser/json", rate: 600 },
      ]),
    ),
  },
  gaps: {},
};

/** The data object `renderPage` embeds; the same top-level fields `inspection.ts` writes. */
export const fixtureData = () => ({
  archive: "fixture.jsonl.gz",
  archivePath: "evidence/fixture.jsonl.gz",
  revision: "f1x7ure0",
  status: 0,
  summary: {
    corpus: matrix(3),
    totals: { input: 300, "effect differs": 1 },
  },
  items: [
    item("allowComments", { effects: matrix(0), variants: { STRICT: [false, false, false] } }),
    item("failFast", { effects: matrix(2), group: "repairBroken" }),
    item("maxDepth", { defaults: [64, 64, 64], counts: matrix(0) }),
    item("repair:unclosed-object", { counts: matrix(5), group: "repairBroken" }),
    item("repair:trailing-comma", { counts: matrix(0) }),
  ],
  presets: ["STRICT", "LENIENT"],
  inputs: {},
  missing: [],
  replayPending: {},
  jobs: [
    { kind: "benchmark outcome matched", file: "bench/throughput.ts", build: "default", job: "a" },
    { kind: "benchmark outcome differs", file: "rust/bench/insn.ts", build: "extended", job: "b" },
  ],
  fixtures: {},
  losses: [
    {
      kind: "difference",
      id: "s1#a",
      surface: "parse",
      bindingRoute: "scanner",
      nativeRoute: "scanner",
      count: 40,
      judgment: { typescript: "matched", rust: "differs", nativeRecovery: "differs" },
      expected: "1",
      actual: { typescript: "1", rust: "2", nativeRecovery: "2" },
    },
    {
      kind: "difference",
      id: "s2#b",
      surface: "many",
      bindingRoute: "",
      nativeRoute: "",
      count: 7,
      judgment: { typescript: "differs", rust: "differs", nativeRecovery: "matched" },
      expected: "[]",
      actual: { typescript: "[1]", rust: "[1]", nativeRecovery: "[]" },
    },
  ],
  streams: [],
  writers: [],
  gaps: [],
  throughput: {
    "rust 1.100.0": {
      serde_json: { clean: "1" },
      "partial-json-repair": { clean: "2" },
      "port-yy": { clean: "3" },
    },
    "bun 1.4.5": {
      "JSON.parse": { clean: "1" },
      "partial-json-repair": { clean: "2", jsonl: "0.5" },
    },
    "stream bun 1.4.5": {
      "JSON.parse": { clean: "1" },
      "partial-json-repair": { [streamJob(SIZES[0].label, CHUNK_SIZES[0])]: "0.8" },
      jsonriver: { [streamJob(SIZES[0].label, CHUNK_SIZES[0])]: "0.3" },
      "@streamparser/json": { [streamJob(SIZES[0].label, CHUNK_SIZES[0])]: "0.6" },
    },
  },
  local: sample,
  bundle,
  candidates: {},
  subjects: [
    {
      build: "main",
      spec: "ours:transcript/1024",
      measurement: measured(3.4, { sourceMatch: true }),
    },
    {
      build: "main",
      spec: "port-yy:file/pass1",
      measurement: measured(12, {}),
    },
    { build: "lean", spec: "ours:file/pass1" },
    { build: "extended", spec: "serde_json:file/pass1" },
  ],
});
