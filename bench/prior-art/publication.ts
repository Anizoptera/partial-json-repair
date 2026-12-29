// SPDX-License-Identifier: Apache-2.0
import { readFile } from "node:fs/promises";
import { join } from "node:path";
import { combine, stable } from "../estimator";
import { type Baseline, ratioOf, savedComparison } from "./comparison";
import {
  auditRates,
  pairedRatios,
  rateOf,
  type AuditedSample,
  type collectThroughput,
} from "./inspection";
import { deliveryOf, readerOf, REFERENCE_CASE, referenceOf, runnerOf } from "./inspection-scope";
import { pinnedHosts } from "./runtimes";

export const FILE = join(import.meta.dirname, "baseline.json");
/** Independent processes per runtime. Below about five the spread is itself a guess. */
export const FORKS = 5;

type Capture = ReturnType<typeof collectThroughput>["capture"];

// Persist the observations alone. Rebuild medians and never import cached verdicts.
export function publication(review: unknown) {
  const capture = review as Capture;
  if (capture?.forks !== FORKS || !Array.isArray(capture.scheduled) || !capture.anchors)
    throw new Error("Missing fork evidence. Rerun bench:baseline with --candidate for this tree.");
  for (const host of pinnedHosts)
    if (!capture.scheduled.includes(host)) throw new Error("Missing pinned release " + host);
  const runs = Object.fromEntries(
    Object.entries(capture.runs).map(([host, rows]) => [
      host,
      rows.map(({ name, job, samples, absent }) => {
        if (absent || !samples)
          throw new Error(host + ": expected raw samples. Regenerate the candidate.");
        return { name, job, samples };
      }),
    ]),
  );
  const { revision, cpu, scheduled, forks, anchors, bytes } = capture;
  const accepted = { revision, cpu, scheduled, forks, anchors, bytes, runs };
  // The audit owns the decoded review. It mutates rows but never the samples retained above.
  const { now } = ratios(auditRates(capture));
  return { accepted, now };
}

type Accepted = ReturnType<typeof publication>["accepted"];

/** The accepted ratios every published view reads; refuses one that disagrees with the schedule. */
export const readBaseline = (): Promise<Baseline> => readAccepted("refuse");

/**
 * The accepted ratios as the reference a new candidate's movement report compares against. A run
 * that follows a schedule change (a reader added, narrowed or removed) is the one meant to replace
 * a baseline that no longer fits the schedule, so calls the schedule stopped or started owing carry
 * no prior figure here (reported as "-" and "+" lines) instead of refusing the very run that fixes them.
 */
export const readPriorBaseline = (): Promise<Baseline> => readAccepted("drop");

async function readAccepted(scheduleGaps: "refuse" | "drop"): Promise<Baseline> {
  const data = JSON.parse(await readFile(FILE, "utf8")) as Accepted | Baseline;
  // A legacy run is already rounded. No operation can recover its individual pairs.
  if (!("runs" in data)) {
    // A report projection must never pass for the evidence that produced it.
    for (const host of Object.values(data))
      for (const reader of Object.values(host))
        if (Object.values(reader).some((value) => typeof value !== "string"))
          throw new Error(
            "Expected legacy ratios or paired observations. Regenerate the baseline.",
          );
    return data;
  }
  const saved = data as Accepted;
  if (saved.forks !== FORKS) throw new Error("Missing or incomplete baseline fork count");
  const runs = Object.fromEntries(
    Object.entries(saved.runs).map(([host, rows]) => [
      host,
      rows.map(({ name, job, samples }) => ({
        name,
        job,
        samples,
        rate: rateOf(samples, saved.forks),
      })),
    ]),
  );
  const audited = auditRates({ ...saved, runs, gaps: {} });
  return ratios(scheduleGaps === "drop" ? { ...audited, gaps: {} } : audited).now;
}

export function ratios(report: Capture & AuditedSample, prior?: Baseline) {
  const now: Baseline = {};
  const moved: string[] = [];
  // Every gap at once: a reader sees the whole mismatch (one narrowed record removes a call on
  // every runtime) instead of fixing one line per commit attempt.
  const gaps = Object.entries(report.gaps).map(([key, why]) => `  ${key}: ${why}`);
  if (gaps.length > 0)
    throw new Error(
      [
        "These calls disagree with the schedule the records in bench/prior-art/inspection-scope.ts declare:",
        ...gaps,
        "A record change (a reader added or removed, its inputs or hosts changed) owes a new baseline in the same commit; a capture that lost a call owes a new capture.",
        "Land every other edit to measured files, then: bun run bench:baseline --candidate <ignored-file> && bun run bench:baseline:accept --candidate <same-file>",
      ].join("\n"),
    );
  for (const [rt, measured] of Object.entries(report.runs)) {
    const runner = runnerOf(rt);
    if (!runner) throw new Error(`Unknown runner: ${rt}`);
    const id = referenceOf(runner);
    const samples =
      runner === "stream"
        ? report.anchors[rt]
        : measured.find((cell) => cell.name === id && cell.job === REFERENCE_CASE)?.samples;
    const reference = samples?.filter((v) => typeof v === "number");
    if (
      reference?.length !== FORKS ||
      samples?.length !== FORKS ||
      reference.some((v) => !Number.isFinite(v) || v <= 0)
    )
      throw new Error(`${rt}: incomplete reference. Rerun the comparison.`);
    const rows: Baseline[string] = {};
    // A changed delivery starts a new series even if the reader kept its name.
    const previous = prior && savedComparison(rt, prior[rt] ?? {});
    // The stream reference calibrates ratios but has no stream job of its own.
    if (runner === "stream") rows[id] = { [REFERENCE_CASE]: stable(1) };
    for (const cell of measured) {
      const { name: lib, job: c } = cell;
      const row = (rows[lib] ??= {});
      if (cell.rate === null) continue;
      const estimate = combine(pairedRatios(cell, reference));
      const before = previous?.eligible(lib, c) ? previous.ratio(lib, c) : undefined;
      // What THIS run measured — not a blend of every run since the file was created.
      //
      // Hysteresis (keep the old figure while the new one sits inside its bar) used to live here and
      // must not return: the noisier a cell, the wider its bar, the more permanently its number
      // sticks. Measured — a 2.9x speed-up left one cell reading 0.032 against a true 0.11.
      const value = stable(estimate.value);
      const reader = readerOf(rt, lib);
      if (!reader) throw new Error(`Missing audited reader: ${rt} ${lib}`);
      row[c] = { ratio: value, delivery: deliveryOf(reader, c) };
      if (!prior) continue;
      const spread = `±${Math.round((100 * estimate.error) / Math.max(estimate.value, 1e-12))}%`;
      if (before === undefined) moved.push(`+ ${rt} ${lib} ${c}: ${value} ${spread}`);
      else if (before !== value) moved.push(`  ${rt} ${lib} ${c}: ${before} -> ${value} ${spread}`);
    }
    // A library that stopped producing the correct answer is a behaviour change; dropping its row in
    // silence would present that as a speed result nobody recorded.
    for (const [lib, row] of Object.entries(prior?.[rt] ?? {}))
      for (const c of Object.keys(row))
        if (rows[lib]?.[c] === undefined)
          moved.push(
            `- ${rt} ${lib} ${c}: was ${ratioOf(row[c])}, no complete rate in this capture`,
          );
    now[rt] = rows;
  }

  // A runtime that vanished is usually an uninstall rather than a finding, but saying so beats a row
  // disappearing from a committed file with no line anywhere explaining it.
  for (const rt of Object.keys(prior ?? {}))
    if (now[rt] === undefined) moved.push(`- ${rt}: not installed`);
  return { now, moved };
}
