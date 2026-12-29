// SPDX-License-Identifier: Apache-2.0
/**
 * Renders the speed tables of `docs/PRIOR-ART.md` from `baseline.json` (between `speed-table`
 * markers) and its memory table from `memory.json` (between `memory-table` markers), so the
 * published figures are the recorded measurements and never a hand copy that drifts to older
 * runtime releases. `baseline.ts --accept` runs it; `--check` exits 1 when the
 * doc differs from what the committed baseline renders.
 */
import { readFileSync, writeFileSync } from "node:fs";
import { join } from "node:path";
import { parseArgs } from "node:util";
import { DOCUMENT_NAMES, DOCUMENTS, hostOf } from "./inspection-scope";
import { type Baseline, savedComparison } from "./comparison";
import { readBaseline } from "./publication";
import { latestRelease } from "./runtimes";
import { CHUNK_SIZES, SIZES, streamJob } from "./stream-schedule";

const here = import.meta.dirname;
const DOC = join(here, "../../docs/PRIOR-ART.md");

/**
 * The one baseline row of `family`. Web rows carry the engine version the run read (`webkit
 * 22625.2.8.11.9`), so they are found by family; two would mean a stale row survived an engine
 * update, and the table must not pick one silently.
 */
const rowOfFamily = (baseline: Baseline, family: string): string => {
  const rows = Object.keys(baseline).filter((row) => hostOf(row).family === family);
  if (rows.length !== 1)
    throw new Error(
      `baseline.json needs exactly one ${family} row, has ${rows.join(", ") || "none"}`,
    );
  return rows[0] as string;
};

/** A table's columns: the job each one reads and the heading a reader sees. */
type Columns = readonly { job: string; heading: string }[];
const DOCUMENT_COLUMNS: Columns = DOCUMENTS.map((job) => ({ job, heading: DOCUMENT_NAMES[job] }));
// Stream jobs in schedule order (size, then chunk); `4k` reads as "4 KB", `1m` as "1 MB".
const STREAM_COLUMNS: Columns = SIZES.flatMap(({ label }) =>
  CHUNK_SIZES.map((chunk) => ({
    job: streamJob(label, chunk),
    heading: `${label.slice(0, -1)} ${label.endsWith("m") ? "MB" : "KB"}, ${String(chunk)}-char chunks`,
  })),
);

/** Each table: its marker name, the baseline rows it puts side by side and its columns. */
const tables = (
  baseline: Baseline,
): Record<string, { rows: readonly string[]; columns: Columns }> => ({
  // The newest Bun and Node: the releases most callers start on (`.tool-versions` owns them).
  runtimes: {
    rows: [`bun ${latestRelease.bun}`, `node ${latestRelease.node}`],
    columns: DOCUMENT_COLUMNS,
  },
  web: {
    rows: ["webkit", "chromium", "workerd"].map((family) => rowOfFamily(baseline, family)),
    columns: DOCUMENT_COLUMNS,
  },
  // Python and C/C++ rival runs: one host each, so their figures cannot be retyped in prose and
  // drift (the C/C++ prose once said "clean document only" while the runner also timed JSONC and
  // JSON Lines).
  python: { rows: [rowOfFamily(baseline, "python")], columns: DOCUMENT_COLUMNS },
  native: { rows: [rowOfFamily(baseline, "native")], columns: DOCUMENT_COLUMNS },
  // Stream readers on the same two releases. This table was once typed by hand and kept Bun
  // 1.4.4 and three columns the schedule no longer ran for half its rows.
  stream: {
    rows: [`stream bun ${latestRelease.bun}`, `stream node ${latestRelease.node}`],
    columns: STREAM_COLUMNS,
  },
});

// Engine globals read as code (`JSON.parse`, `Bun.JSONL`); package names stay plain.
const nameOf = (lib: string): string => (lib.includes(".") ? `\`${lib}\`` : lib);

export const render = (
  baseline: Baseline,
  rows: readonly string[],
  columns: Columns = DOCUMENT_COLUMNS,
): string => {
  const missing = rows.filter((row) => baseline[row] === undefined);
  if (missing.length > 0) throw new Error(`baseline.json has no ${missing.join(", ")} row`);
  // Each host has a different denominator. Sorting by the largest ratio
  // across hosts would turn distinct measurements into a fictitious race.
  const expected = rows.map((host) => savedComparison(host, baseline[host] ?? {}));
  const libs = [...new Set(expected.flatMap(({ calls }) => [...calls.keys()]))];
  const cell = (lib: string, job: string) => {
    const values = expected.map(({ eligible, ratio }) => {
      if (!eligible(lib, job)) return "—";
      return ratio(lib, job) ?? "missing";
    });
    return values.every((v) => v === "—") ? "—" : values.join(" / ");
  };
  return [
    `Cells: ${rows.join(" / ")}.`,
    "",
    `| Library | ${columns.map(({ heading }) => heading).join(" | ")} |`,
    `| --- |${" --- |".repeat(columns.length)}`,
    ...libs.map(
      (lib) => `| ${nameOf(lib)} | ${columns.map(({ job }) => cell(lib, job)).join(" | ")} |`,
    ),
  ].join("\n");
};

/** Peak RSS in MiB per run label and library, written by `baseline.ts --memory`. */
export type Memory = Record<string, Record<string, { median: number; low: number; high: number }>>;
export const MEMORY_FILE = join(here, "memory.json");

/** Libraries as rows, runtimes as columns, lightest first on the first runtime. */
export const renderMemory = (memory: Memory): string => {
  const labels = Object.keys(memory);
  const libs = [...new Set(labels.flatMap((label) => Object.keys(memory[label] ?? {})))];
  const first = (lib: string) => memory[labels[0] ?? ""]?.[lib]?.median ?? Infinity;
  libs.sort((a, b) => first(a) - first(b) || a.localeCompare(b));
  const cell = (label: string, lib: string) => {
    const m = memory[label]?.[lib];
    return m === undefined ? "—" : `${String(m.median)} (${String(m.low)}–${String(m.high)})`;
  };
  return [
    `| Library | ${labels.map((label) => `${label}, MiB`).join(" | ")} |`,
    `| --- |${" --- |".repeat(labels.length)}`,
    ...libs.map(
      (lib) => `| ${nameOf(lib)} | ${labels.map((label) => cell(label, lib)).join(" | ")} |`,
    ),
  ].join("\n");
};

/** Replaces the text between `<!-- {open} -->` and `<!-- {close} -->`, which must both exist. */
export const splice = (doc: string, open: string, close: string, body: string): string => {
  const head = `<!-- ${open} -->\n`;
  const tail = `\n<!-- ${close} -->`;
  const start = doc.indexOf(head);
  const end = doc.indexOf(tail, start);
  if (start < 0 || end < 0) throw new Error(`docs/PRIOR-ART.md lacks the ${open} markers`);
  return doc.slice(0, start + head.length) + body + doc.slice(end);
};

export const renderDoc = (doc: string, baseline: Baseline, memory: Memory): string => {
  let out = doc;
  for (const [name, { rows, columns }] of Object.entries(tables(baseline)))
    out = splice(out, `speed-table:${name}`, "/speed-table", render(baseline, rows, columns));
  return splice(out, "memory-table", "/memory-table", renderMemory(memory));
};

// Resolve all inputs and markers before replacing an accepted baseline.
export const prepareTables = (baseline: Baseline) => {
  const doc = readFileSync(DOC, "utf8");
  const memory = JSON.parse(readFileSync(MEMORY_FILE, "utf8")) as Memory;
  const next = renderDoc(doc, baseline, memory);
  return (check = false) => {
    if (next !== doc && !check) writeFileSync(DOC, next);
    return next !== doc;
  };
};

export const writeSpeedTables = (baseline: Baseline, check = false) =>
  prepareTables(baseline)(check);

/**
 * The README's "What each import costs" table, from the packed-size reference `size:check`
 * maintains. It was typed by hand and showed `parse` at 33.3 KB two months after the reference
 * had grown to about 41 KB; callers choose by this table, so it is rendered, never copied.
 * esbuild, because the table names one bundler and the reference holds each; every row is the
 * total the app loads (a worker chunk included).
 */
type SizeReference = {
  tools: Record<string, string>;
  compression: { gzip: number };
  rows: Record<string, { total: { gzip: number } }>;
};
const SIZE_FILE = join(here, "../size-baseline.json");
const README = join(here, "../../README.md");
/** Each README line: its words and the reference rows behind it; `over` prints the increase over that row. */
const IMPORT_COSTS: readonly { label: string; rows: readonly string[]; over?: string }[] = [
  { label: '`import "partial-json-repair"` and `/async`, nothing called', rows: ["import-bare"] },
  { label: "`tryParsers`", rows: ["try-parsers"] },
  { label: "`stringify`", rows: ["stringify"] },
  { label: "`findJsonSpan` or `parseMany`", rows: ["find-json-span", "parse-many"] },
  { label: "`parse`", rows: ["parse"] },
  {
    label: "`parse` with `locations` / `skip` / `diagnostics` / `select`",
    rows: ["locations-feature", "skip-feature", "diagnostics-feature", "select-feature"],
    over: "parse",
  },
  { label: "`createStreamParser` with `sharedView`", rows: ["stream-shared-view"] },
  { label: "`parseStream`", rows: ["stream"] },
  { label: "`parseAsync` with `cooperative`", rows: ["async-cooperative-abort"] },
  { label: "`parseAsync` and `parseManyAsync` with `worker`", rows: ["forced-worker"] },
];
// KB = 1024 bytes; an increase under 0.1 KB keeps two decimals so a small one does not read as 0.
const kb = (bytes: number) => (bytes / 1024).toFixed(Math.abs(bytes) < 102 ? 2 : 1);
export const renderImportCosts = (size: SizeReference): string => {
  const gzip = (row: string): number => {
    const found = size.rows[`${row} × esbuild`];
    if (found === undefined)
      throw new Error(`bench/size-baseline.json has no ${row} × esbuild row`);
    return found.total.gzip;
  };
  const cell = ({ rows, over }: (typeof IMPORT_COSTS)[number]): string => {
    // Compression can make a feature build a few bytes smaller than the plain one: print the sign.
    const signed = (bytes: number) => (bytes < 0 ? "−" : "+") + kb(Math.abs(bytes));
    if (over !== undefined)
      return rows.map((row) => signed(gzip(row) - gzip(over))).join(" / ") + " KB";
    // Two calls on one line ship the same code within bytes; print the larger.
    const bytes = Math.max(...rows.map((row) => gzip(row)));
    return bytes < 1024 ? `${String(bytes)} B` : `${kb(bytes)} KB`;
  };
  return [
    `Gzip level ${String(size.compression.gzip)} of the minified app, esbuild ${size.tools.esbuild ?? "?"}; KB = 1024 bytes.`,
    "",
    "| The app imports and calls | gzip |",
    "| --- | --- |",
    ...IMPORT_COSTS.map((line) => `| ${line.label} | ${cell(line)} |`),
  ].join("\n");
};
const prepareImportCosts = () => {
  const doc = readFileSync(README, "utf8");
  const size = JSON.parse(readFileSync(SIZE_FILE, "utf8")) as SizeReference;
  const next = splice(doc, "import-costs", "/import-costs", renderImportCosts(size));
  return (check: boolean) => {
    if (next !== doc && !check) writeFileSync(README, next);
    return next !== doc;
  };
};

if (import.meta.main) {
  const { values } = parseArgs({ options: { check: { type: "boolean" } } });
  const baseline = await readBaseline();
  const check = values.check === true;
  const prior = writeSpeedTables(baseline, check);
  const readme = prepareImportCosts()(check);
  if (check && (prior || readme)) {
    console.error(
      (prior
        ? "docs/PRIOR-ART.md speed or memory tables differ from bench/prior-art/baseline.json and memory.json. "
        : "") +
        (readme ? "README.md import-cost table differs from bench/size-baseline.json. " : "") +
        "These tables are rendered, never typed: run bun bench/prior-art/speed-tables.ts and commit the result.",
    );
    process.exit(1);
  }
}
