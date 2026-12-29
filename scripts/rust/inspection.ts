// SPDX-License-Identifier: Apache-2.0
import { auditRates } from "../../bench/prior-art/inspection";
import { readBaseline } from "../../bench/prior-art/publication";
import { rustBench, samePeers, type ComparisonField } from "../../rust/bench/jobs";
import { bindingsAt } from "../../rust/bench/profile-bindings";
import { replayCoverage, replayJob, usesFixture, type Job } from "./benchmark-jobs";
import { basename, dirname, join, relative } from "node:path";
import {
  type Pins,
  readerOf,
  type Sample,
  subjectOf,
  THROUGHPUT_FILE,
  versionOf,
} from "../../bench/prior-art/inspection-scope";
import { mkdir, readFile, rename, rm, writeFile } from "node:fs/promises";
import { RECOVERY_FLAG } from "../../src/options";
import type { comparisonSettings } from "./comparison-settings";
import { REPAIR_PENALTY } from "../../src/types";
import {
  expand,
  routes,
  type Counts,
  type Delivery,
  type Entry,
  type Summary,
} from "./gap-records";

type Matrix = {
  fields: Awaited<ReturnType<typeof comparisonSettings>>;
  settings: Map<string, Counts>;
  effects: Map<string, Counts>;
  directCalls: Map<string, Pick<Counts, "typescript" | "rust">>;
  absent: Set<string>;
  gaps: Set<string>;
  repairs: Map<string, Counts>;
  required: Map<string, Counts>;
  writerSettings: Set<string>;
  writerChecks: Counts;
};
type Measurement = {
  current?: { adapter?: string };
  entries: { name: string }[];
};
type Costs = ComparisonField & {
  revision: string;
  status: number;
  costs?: (Measurement & { spec: string })[];
};

/**
 * Library pins at the revision a sample was measured at (`Pins`), read from git, never from the
 * working tree: a pin can move between a capture and this view, and the rows must name what ran.
 * `missing` names every measured row no pin versions (the test covers every runner but Rust,
 * whose `Cargo.lock` only Bun parses), or the one line saying this clone lacks the revision.
 *
 * Derived by `renderPage` at every render, never stored as data: `report.ts` re-renders an old
 * page's data block verbatim, so a stored copy would outlive the pins and records it came from,
 * and the gate's fixture page (`explorer-check.ts --fixture`) runs this same derivation.
 */
async function versionsOf(
  sample: Sample & { revision: string },
): Promise<{ pins: Pins; missing: string[] }> {
  const show = async (file: string) => {
    const git = Bun.spawn(["git", "show", sample.revision + ":" + file], { stderr: "pipe" });
    const [text, code] = await Promise.all([new Response(git.stdout).text(), git.exited]);
    return code === 0 ? text : undefined;
  };
  const [manifest, lock] = await Promise.all([
    show("bench/prior-art/package.json"),
    show("rust/bench/Cargo.lock"),
  ]);
  const pkg = JSON.parse(manifest ?? "{}") as Record<string, Record<string, string> | undefined>;
  const locked = (lock === undefined ? {} : Bun.TOML.parse(lock)) as {
    package?: { name: string; version: string }[];
  };
  const crates: Record<string, string> = {};
  for (const { name, version } of locked.package ?? [])
    crates[name] = crates[name] === undefined ? version : crates[name] + ", " + version;
  const pins = {
    revision: sample.revision,
    npm: { ...pkg.dependencies, ...pkg.devDependencies },
    crates,
  };
  if (manifest === undefined || lock === undefined)
    return {
      pins,
      missing: [
        "revision " + sample.revision + " is not in this clone: no library version is shown",
      ],
    };
  const missing: string[] = [];
  for (const [host, rows] of Object.entries(sample.runs))
    for (const { name } of rows) {
      const reader = readerOf(host, name);
      if (reader && versionOf(reader, host, pins) === "")
        missing.push(host + " " + name + ": no pin at " + sample.revision + " names its version");
    }
  return { pins, missing: [...new Set(missing)] };
}

// Keep the runner's exclusions and denominators intact. A disputed run
// still has a table. A cache miss or crash cannot supply one.
async function measurements(revision: string) {
  const child = Bun.spawn([process.execPath, rustBench, "--report", "--cached=" + revision], {
    stderr: "pipe",
  });
  const [status, out, errors] = await Promise.all([
    child.exited,
    child.stdout.text(),
    child.stderr.text(),
  ]);
  const line = out.trimEnd().split("\n").at(-1);
  if (line?.startsWith("{") !== true)
    throw new Error(
      "No benchmark table. Choose a measured revision for --html.\n" + errors.slice(-640),
    );
  const data = JSON.parse(line) as Costs;
  const main = new Set(data.declarations.main);
  if (status !== data.status || main.size === 0) throw new Error("Incomplete benchmark export");
  const { declarations, costs, ...snapshot } = data;
  let observations = new Map<string, Measurement>();
  if (costs === undefined) {
    if (status !== 2) throw new Error("Benchmark table missing without a cache failure");
    // Archive observations survive cache eviction. Keep them separate from
    // the current schedule and never borrow a build or revision.
    const saved = (await Bun.file(REPORT_PAGE).exists()) ? await savedPage(REPORT_PAGE) : undefined;
    if (saved?.revision === data.revision) observations = savedMeasurements(saved);
  } else {
    for (const { spec, ...measurement } of costs) {
      if (!main.delete(spec) || !samePeers(data.candidates[spec], measurement.entries))
        throw new Error("Missing row or rival for " + spec);
      observations.set(spec, measurement);
    }
    if (main.size > 0) throw new Error("Missing benchmark rows: " + [...main].join(", "));
  }
  return { ...snapshot, declarations, observations, incompleteCache: costs === undefined };
}

function comparisonRows(
  { declarations, candidates }: ComparisonField,
  observations: Map<string, Measurement>,
) {
  // The pinned runner counts the main suite only. Lean builds deliberately
  // reuse subject names, so looking up a count by name alone borrows a result.
  const subjects = Object.entries(declarations).flatMap(([build, specs]) =>
    specs.map((spec) => {
      const measurement = build === "main" ? observations.get(spec) : undefined;
      if (measurement) observations.delete(spec);
      return { build, spec, measurement };
    }),
  );
  // Keep retired costs through repeated page writes without presenting them as scheduled.
  return { subjects, candidates, retired: [...observations] };
}

function excerpt(value: unknown, limit = 400) {
  if (value === undefined) return undefined;
  const text = typeof value === "string" ? value : JSON.stringify(value);
  return text.length > limit ? text.slice(0, limit) + " … [" + text.length + " units]" : text;
}

// The same input can have hundreds of settings. Keep the compact source
// once and publish only inputs referenced by the chosen examples.
export function inspection(path: string, revision: string) {
  const sources = new Map<string, { input: object; requested?: object | undefined }>();
  const examples = new Map<string, Entry[]>();
  const samples = new Map<string, { size: number; row: Delivery; count: number }>();
  const jobs: (Job & Record<string, unknown>)[] = [];
  const fixtures: Entry[] = [];
  const writers: Entry[] = [];
  const streams: object[] = [];
  const gaps: Entry[] = [];
  let current = "";
  let size = 0;
  function add(name: string, row: Entry) {
    const rows = examples.get(name) ?? [];
    rows.push(row);
    examples.set(name, rows);
  }
  function sample(name: string, row: Delivery) {
    const prior = samples.get(name);
    if (!prior || prior.size > size)
      samples.set(name, { size, row, count: (prior?.count ?? 0) + 1 });
    else prior.count++;
  }
  function collect(row: Entry) {
    const benchmark = replayJob(row);
    const { kind, id, setting } = row;
    if (kind === "input" && id !== undefined && typeof row.input === "object") {
      current = id;
      const text = JSON.stringify(row.input);
      size = text.length;
      sources.set(id, {
        input: size > 4096 ? { excerpt: excerpt(text) } : row.input,
        requested: row.requested,
      });
    } else if (typeof row.judgment === "object") {
      if (current !== id) throw new Error("Delivery outside its input: " + id);
      const delivery = row as Delivery;
      const failed = routes.filter((route) => delivery.judgment[route] !== "matched");
      for (const name of row.requiredRepairs ?? [])
        sample(name + (failed.length > 0 ? "!" : ""), delivery);
      if (failed.length > 0)
        sample(
          [
            row.surface,
            row.bindingRoute,
            row.nativeRoute,
            ...Object.values(delivery.judgment),
          ].join(" / "),
          delivery,
        );
    } else if (kind.startsWith("effect ") || kind.startsWith("missing effect")) {
      if (setting !== undefined) add(setting, row);
    } else if (kind === "TypeScript scanner control") {
      const key = "builtinParsers";
      const best = examples.get(key)?.[0];
      if (!best || (best.judgment === "matched" && row.judgment !== "matched"))
        examples.set(key, [row]);
    } else if (kind === "benchmark input") {
      const { source, text, expected, ...detail } = row;
      fixtures.push({
        ...detail,
        text: excerpt(source ?? text) ?? "",
        expected: excerpt(expected),
      });
    } else if (benchmark) {
      const {
        input,
        expected,
        actual,
        result,
        route: _route,
        workload: _workload,
        ...detail
      } = row;
      jobs.push({
        ...detail,
        ...benchmark,
        shared: usesFixture(benchmark, fixtures.at(-1)) ? fixtures.length - 1 : undefined,
        input: excerpt(input),
        expected: excerpt(expected),
        actual: excerpt(actual === undefined ? result : actual),
      });
    } else if (kind.startsWith("writer ")) writers.push(row);
    else if (kind.startsWith("stream "))
      streams.push({
        ...row,
        text: excerpt(row.text, 100),
        expected: excerpt(row.expected, 100),
        events: row.events?.map((e) => excerpt(e, 100)),
      });
    else if (kind === "capability gap" || kind.startsWith("missing ")) gaps.push(row);
  }
  async function write(summary: Summary, m: Matrix) {
    const rates = Bun.file(THROUGHPUT_FILE);
    // Stored raw: `renderPage` audits it with the records current at render time.
    const local = (await rates.exists()) ? ((await rates.json()) as Sample) : null;
    const { fields } = m;
    const [field, throughput, bundle] = await Promise.all([
      measurements(revision),
      readBaseline(),
      Bun.file("bench/size-baseline.json").json() as Promise<object>,
    ]);
    const losses: object[] = [];
    const inputs = new Map<string, object>();
    function retain(id?: string) {
      if (id === undefined) return;
      const source = sources.get(id);
      if (source) inputs.set(id, source);
    }
    for (const [key, { row, count }] of samples) {
      const { actual, expected, ...detail } = expand(row);
      const example = {
        ...detail,
        expected: excerpt(expected, 1800),
        actual: Object.fromEntries(routes.map((r) => [r, excerpt(actual[r], 1800)])),
      };
      retain(row.id);
      if (key.startsWith("repair:")) add(key.replace(/!$/u, ""), example);
      else losses.push({ ...example, count });
    }
    const flags = new Map(Object.entries(RECOVERY_FLAG));
    const names = new Set([
      ...m.settings.keys(),
      ...m.writerSettings,
      ...m.absent,
      ...m.gaps,
      ...m.repairs.keys(),
      ...Object.keys(REPAIR_PENALTY).map((k) => "repair:" + k),
    ]);
    const items = [...names].map((name) => {
      const repair = name.startsWith("repair:");
      const bit = repair ? "recover." + name.slice(7) : name;
      const values = fields.base.get(bit) ?? [];
      const variants = Array.from(
        fields.tables,
        ([preset, table]) => [preset, table.get(bit)] as const,
      ).filter(
        ([, options]) =>
          options?.some(
            (v, i) => v !== undefined && JSON.stringify(v) !== JSON.stringify(values[i]),
          ) === true,
      );
      const calls = m.directCalls.get(name);
      const writer = m.writerSettings.has(name);
      const rows = examples.get(name) ?? [];
      for (const row of rows) {
        retain(row.id);
        retain(row.control);
      }
      return {
        name,
        defaults: values,
        variants: Object.fromEntries(variants),
        group: flags.get(bit.slice(8)),
        examples: rows,
        counts: repair
          ? m.required.get(name)
          : writer
            ? { nativeRecovery: m.writerChecks.rust }
            : calls
              ? { typescript: calls.typescript, nativeRecovery: calls.rust }
              : m.settings.get(name),
        observed: m.repairs.get(name),
        effects: m.effects.get(name),
        direct: calls !== undefined,
        writer,
        unavailable: m.absent.has(name),
        unpaired: m.gaps.has(name),
      };
    });
    const data = {
      archive: basename(path),
      archivePath: relative(process.cwd(), path),
      summary,
      items,
      presets: [...fields.tables.keys()],
      inputs: Object.fromEntries(inputs),
      ...(await replayCoverage(jobs, field)),
      fixtures,
      losses,
      streams,
      writers,
      gaps,
      throughput,
      local,
      bundle,
      revision: field.revision,
      status: field.status,
      incompleteCache: field.incompleteCache,
      ...comparisonRows(field, field.observations),
    };
    console.log(
      await writePage(data),
      items.length,
      "settings and repairs,",
      jobs.length,
      "benchmark records,",
      data.subjects.length,
      "benchmark subjects across builds",
    );
  }
  return { collect, write };
}

/** The page for `data`: the current templates, styles and row modules around one inert data block. */
export async function renderPage(stored: unknown): Promise<string> {
  const page = stored as { local?: (Sample & { revision: string }) | null };
  // Audited here, with the CURRENT reader records, never trusted from the data block: the audit is
  // derived from the records (each empty cell's reason), so a stored copy keeps the words of the
  // code that wrote it, and a renamed reason then breaks every older page. Cloned because the
  // audit edits the sample in place and the caller still owns `stored`.
  const local = page.local ? auditRates(structuredClone(page.local)) : page.local;
  const versions = local ? await versionsOf(local) : undefined;
  const data = { ...page, local, pins: versions?.pins, versionGaps: versions?.missing ?? [] };
  const read = (name: string) => Bun.file(new URL("./" + name, import.meta.url)).text();
  const [template, css, speed, cost, matrix] = await Promise.all([
    read("inspection.html"),
    read("inspection.css"),
    read("inspection-speed.html"),
    read("inspection-cost.html"),
    read("inspection-matrix.html"),
  ]);
  // The throughput rows and selection run in the page as the same module the tests import
  // (`throughput-rows.ts`), bundled with the reader records it reads, so the page cannot drift
  // from the tested logic. A classic script, because the page's own scripts are classic and run
  // first. The same cost comparator also rechecks historical observations.
  const entry = "/throughput-entry.ts";
  const module = (name: string) =>
    JSON.stringify(Bun.fileURLToPath(new URL("./" + name, import.meta.url)));
  const built = await Bun.build({
    entrypoints: [entry],
    files: {
      [entry]: `import * as rows from ${module("throughput-rows.ts")};\nimport * as facets from ${module("facets.ts")};\nimport { costEvidence } from ${module("../../rust/bench/jobs.ts")};\nimport { instructionCall } from ${module("../../rust/bench/candidates.ts")};\nObject.assign(globalThis, { throughput: rows, facets, costEvidence, instructionCall });`,
    },
    format: "iife",
    minify: { whitespace: true, syntax: true },
  });
  const [bundled] = built.outputs;
  if (!built.success || !bundled) throw new AggregateError(built.logs, "throughput rows bundle");
  const rowsScript = "<script>" + (await bundled.text()).replaceAll("</", "<\\/") + "</script>";
  // Source text is hostile HTML. Only this inert block carries data.
  const encoded = JSON.stringify(data).replaceAll("<", "\\u003c");
  const marker = "<!--evidence-->";
  if (!template.includes(marker)) throw new Error("Missing report data slot");
  const html = template.replace(
    marker,
    () =>
      rowsScript +
      speed +
      cost +
      matrix +
      "<style>" +
      css +
      "</style>" +
      DATA_OPEN +
      encoded +
      "</script>",
  );
  return html;
}

const DATA_OPEN = '<script id="data" type="application/json">';
// Beside the capture in `evidence/`, which no cleanup or Cargo purge deletes (`THROUGHPUT_FILE`).
// Anchored to this file, never the working directory: the report, screenshot and check scripts all
// reach it, from wherever they are run.
export const REPORT_PAGE = join(import.meta.dirname, "..", "..", "evidence", "state.html");

/**
 * Rejoin saved observations to live comparison groups and replace the throughput sample with
 * the latest `THROUGHPUT_FILE` when one exists. The block costs a replay to rebuild and the page
 * code costs nothing, so every caller that shows or checks the page (`report.ts`, `screenshot.ts`,
 * `explorer-check.ts`) renders this data with the CURRENT code, never trusting the code the page
 * was written with: a check of the stored page judges whatever code last wrote it and reads a
 * fixed defect as still there, or a new one as absent. The throughput sample and the accepted
 * baseline (History) come from their files because every `baseline.ts` run or acceptance rewrites
 * them: a copy frozen into the block kept History on Bun 1.4.5 / 1.3.14 after the 1.5.0 baseline
 * was accepted, until the next replay.
 */
export async function reportData(page = REPORT_PAGE): Promise<unknown> {
  // A replay inventory loses peer membership. Read both projections from
  // the same declarations, even when the measured revision has been evicted.
  const child = Bun.spawn([process.execPath, rustBench, "--field"], {
    stderr: "inherit",
  });
  const [data, raw, status] = await Promise.all([
    savedPage(page),
    child.stdout.text(),
    child.exited,
  ]);
  if (status !== 0) throw new Error("Cannot load current comparison groups from " + rustBench);
  const field = JSON.parse(raw) as ComparisonField;
  const rates = Bun.file(THROUGHPUT_FILE);
  const [coverage, local, throughput] = await Promise.all([
    replayCoverage(data.jobs, field),
    rates.exists().then((exists) => (exists ? (rates.json() as Promise<Sample>) : data.local)),
    readBaseline(),
  ]);
  return {
    ...data,
    ...coverage,
    ...comparisonRows(field, savedMeasurements(data)),
    local,
    throughput,
  };
}

function savedMeasurements(saved: Awaited<ReturnType<typeof savedPage>>) {
  const observations = new Map(saved.retired);
  for (const { spec, build, measurement } of saved.subjects) {
    if (build !== "main" || !measurement) continue;
    if (observations.has(spec)) throw new Error("Duplicate saved measurement for " + spec);
    observations.set(spec, measurement);
  }
  return observations;
}

async function savedPage(page: string) {
  const html = await readFile(page, "utf8").catch(() => {
    throw new Error(
      `${page} is missing: build it with bun scripts/rust/gap-view.ts <archive> --html <revision>`,
    );
  });
  const start = html.indexOf(DATA_OPEN);
  const end = html.indexOf("</script>", start);
  if (start < 0 || end < 0)
    throw new Error(`${page} holds no data block; rebuild it with gap-view`);
  // The block was written with every "<" escaped (`renderPage`), so its first "</script>" is its own end.
  const saved = JSON.parse(html.slice(start + DATA_OPEN.length, end)) as {
    jobs: (Job & { shared?: number })[];
    fixtures: Entry[];
    local?: Sample;
    revision: string;
    subjects: { spec: string; build: string; measurement?: Measurement }[];
    retired?: [string, Measurement][];
  };
  for (const job of saved.jobs)
    usesFixture(job, job.shared === undefined ? undefined : saved.fixtures[job.shared]);
  // Old pages could attach a getter's name to a parse cost. Only the
  // measured revision can supply this label. Never change the observation.
  const legacy = saved.subjects.filter(
    ({ build, measurement }) =>
      build === "main" && measurement !== undefined && measurement.current?.adapter === undefined,
  );
  if (legacy.length > 0) {
    const runs = await bindingsAt(saved.revision);
    for (const { spec, measurement } of legacy)
      if (measurement) Object.assign(measurement, { entrypoint: runs.get(subjectOf(spec)) });
  }
  return saved;
}

/** Writes the page for `data` to `evidence/state.html` in one rename, so a reader never sees half a page. */
export async function writePage(data: unknown): Promise<string> {
  const html = await renderPage(data);
  const output = REPORT_PAGE;
  await mkdir(dirname(output), { recursive: true });
  const pending = output + "." + process.pid;
  try {
    await writeFile(pending, html, { mode: 0o600, flag: "wx" });
    await rename(pending, output);
  } finally {
    await rm(pending, { force: true });
  }
  return output;
}
