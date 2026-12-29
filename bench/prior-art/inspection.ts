// SPDX-License-Identifier: Apache-2.0
import { spawnSync } from "node:child_process";
import { mkdirSync, renameSync, writeFileSync } from "node:fs";
import { cpus } from "node:os";
import { dirname, join } from "node:path";
import {
  type Sample,
  DOCUMENTS,
  JS_HOSTS,
  STREAM_HOSTS,
  runnerOf,
  unloadable,
  type Emitted,
  hostOf,
  readerOf,
  type Absence,
  type Rate,
  rateOfSample,
  verdictOfSample,
  seenOfSample,
  REFERENCE_CASE,
  referenceOf,
  THROUGHPUT_FILE,
  UNREGISTERED,
} from "./inspection-scope";

import { STREAM_JOBS } from "./stream-schedule";
import { callsOn, comparisonGap } from "./comparison";
import { median } from "../estimator";
import { VERDICTS } from "./verdicts";

/** `stream.ts` `EMIT=sessions`: each plan carries its job name, so nothing here re-spells it. */
type Session = { text: string; plans: { job: string }[] };

/** Every fork's rates per run label, in fork order, as `baseline.ts` `round` collected them. */
export type Forks = ReadonlyMap<string, readonly Emitted["rates"][]>;

// Divide within each process. Dividing medians loses the pairing that cancels shared slowdown.
export function pairedRatios(row: Rate, reference: readonly number[]) {
  if (row.rate === null || !row.samples || row.samples.length !== reference.length)
    throw new Error(`${row.name} ${row.job}: missing audited rate or reference fork`);
  return row.samples.map((sample, index) => {
    const rate = rateOfSample(sample);
    const base = reference[index];
    if (
      typeof rate !== "number" ||
      !base ||
      rate <= 0 ||
      base <= 0 ||
      !Number.isFinite(rate / base)
    )
      throw new Error(`${row.name} ${row.job}: invalid pair in fork ${index + 1}`);
    return rate / base;
  });
}

// The same reduction serves fresh forks and accepted samples on disk.
export function rateOf(samples: NonNullable<Rate["samples"]>, count: number) {
  const accepted = samples.map((s) => rateOfSample(s)).filter((rate) => rate !== undefined);
  return accepted.length === count ? median(accepted) : null;
}

/**
 * One rate row per reader and job from every fork of every run label.
 *
 * Each fork's rate is already the minimum within its process (`bench/AGENTS.md`); the cell is the
 * median across forks, and only when EVERY fork answered correctly: a cell correct in some forks is
 * the same partial evidence the ratio table refuses, so here it becomes a rateless row the audit
 * explains from the record.
 */
export function ratesOf(forks: Forks, count: number): Record<string, Rate[]> {
  // The stream runner times `JSON.parse` on the whole text only to anchor its ratios; it is no
  // stream reader, so it has no record and no row here.
  const streamReference = referenceOf("stream");
  const runs: Record<string, Rate[]> = {};
  for (const [host, emitted] of forks) {
    if (emitted.length > count) throw new Error(`${host} emitted more forks than scheduled`);
    const libraries = new Set(emitted.flatMap((rates) => Object.keys(rates)));
    if (hostOf(host).runner === "stream") libraries.delete(streamReference);
    runs[host] = [...libraries].flatMap((name) => {
      // Only observations belong in a capture. The audit supplies missing calls.
      const jobs = new Set<string>();
      for (const rates of emitted) for (const job of Object.keys(rates[name] ?? {})) jobs.add(job);
      return [...jobs].map((job) => {
        const samples = Array.from(
          { length: count },
          (_, fork) => emitted[fork]?.[name]?.[job] ?? null,
        );
        return { job, name, samples, rate: rateOf(samples, count) };
      });
    });
  }
  return runs;
}

/**
 * Build the local capture from the same forks the baseline ratios come from, so the
 * local rates retain the source of a candidate even when History shows an older capture. The fork count goes
 * into the file: one fork shows local magnitudes and cannot settle close races, and the page must
 * be able to say which it holds.
 */
export function collectThroughput(
  cases: string,
  /** `baseline.ts` `streamSessions` output: the same sessions the Rust member carries. */
  sessionsJson: string,
  forks: Forks,
  count: number,
  /** Run labels that produced no usable fork, with the reason; they become report gaps. */
  gaps: Readonly<Record<string, string>>,
  scheduled: string[],
) {
  const texts = JSON.parse(cases) as Record<string, string>;
  const bytes = Object.fromEntries(
    Object.entries(texts).map(([job, text]) => [job, Buffer.byteLength(text)]),
  );
  for (const { text, plans } of JSON.parse(sessionsJson) as Session[]) {
    const length = Buffer.byteLength(text);
    for (const { job } of plans) bytes[job] = length;
  }
  const runs = ratesOf(forks, count);
  const revision = spawnSync("git", ["rev-parse", "--short", "HEAD"], { encoding: "utf8" });
  const capture = {
    revision: revision.stdout.trim(),
    cpu: cpus()[0]?.model,
    forks: count,
    scheduled,
    // Stream anchors calibrate ratios but are not stream deliveries. Document
    // runners already retain their references among the ordinary calls.
    anchors: Object.fromEntries(
      [...forks]
        .filter(([host]) => runnerOf(host) === "stream")
        .map(([host, rounds]) => [
          host,
          rounds.map((r) => r[referenceOf("stream")]?.[REFERENCE_CASE]),
        ]),
    ),
    bytes,
    runs,
    gaps: { ...gaps },
  };
  const report = auditRates(structuredClone(capture));
  // A reader without a record has no axes, timed work or reasons, so its row would be guessed again
  // by name: refuse the capture before writing a file the view cannot explain.
  const unregistered = Object.entries(report.gaps).filter(([, why]) => why === UNREGISTERED);
  if (unregistered.length > 0)
    throw new Error(unregistered.map(([key]) => key).join("\n") + "\n" + UNREGISTERED);
  return { report, capture };
}

export function writeThroughput(capture: ReturnType<typeof collectThroughput>["capture"]) {
  const file = join(import.meta.dirname, "../..", THROUGHPUT_FILE);
  mkdirSync(dirname(file), { recursive: true });
  // Persist observations only. A changed declaration must not inherit a stale verdict.
  writeFileSync(file + ".new", JSON.stringify(capture), { mode: 0o600 });
  renameSync(file + ".new", file);
  console.error(file);
}

// Old captures have only summaries. Once individual forks are recorded,
// a cached median must agree with the entire scheduled set before use.
function invalidRate(row: Rate, { forks, scheduled }: Sample): string | undefined {
  const { samples, rate } = row;
  if (rate !== null && !(Number.isFinite(rate) && rate > 0)) return "Invalid rate";
  if (scheduled && (!samples || !forks)) return "Missing fork evidence for scheduled call";
  if (!samples) return undefined;
  const expected = forks ?? samples.length;
  const accepted = samples.map((s) => rateOfSample(s)).filter((v) => v !== undefined);
  if (
    expected <= 0 ||
    samples.length !== expected ||
    accepted.some((v) => !(Number.isFinite(v) && v > 0))
  )
    return `Expected ${expected} forks with positive rates or explicit gaps. Inspect the captured samples.`;
  if (accepted.length === 0 && rate === null) return undefined;
  if (accepted.length !== expected)
    return `Accepted rates in ${accepted.length} of ${expected} forks. Inspect the missing observations before comparing.`;
  if (rate !== median(accepted)) return "Stored median disagrees with fork samples";
  return undefined;
}

// Raw captures have the same wire shape. Require the audit before ranking or display.
declare const audited: unique symbol;
export type AuditedSample = Sample & { readonly [audited]: true };

/**
 * What a cell says when every fork saw the same outcome, read against what the reader's record
 * declares for that input. A bare "failed" or "differs" told the reader nothing: strict parsers on
 * damaged input read as broken, and a known difference had no description.
 * - Declared unsupported, then refused or answered differently: that limit. "not supported" with
 *   the declaration, plus what this run saw, so a declaration that no longer matches the observed
 *   outcome ("throws" while it answered) stays visible.
 * - Declared difference, then a different answer: still "answer differs", described.
 * - Nothing declared: the bare verdict, an unexplained outcome to resolve.
 */
function explainedOutcome(
  exclusion: Absence | undefined,
  observed: Absence["kind"],
  seen: string | undefined,
): Absence {
  const outcome = decidedOutcome(exclusion, observed);
  return seen ? { ...outcome, seen } : outcome;
}

function decidedOutcome(exclusion: Absence | undefined, observed: Absence["kind"]): Absence {
  if (
    exclusion?.kind === "not supported" &&
    (observed === "call failed" || observed === "answer differs")
  )
    return {
      kind: "not supported",
      why:
        exclusion.why +
        (observed === "call failed" ? ". This run: no answer." : ". This run: a different answer."),
    };
  if (exclusion?.kind === "unverified" && observed === "answer differs")
    return { kind: observed, why: exclusion.why };
  return { kind: observed, why: VERDICTS[observed].why };
}

// Complete a private working copy from the declared jobs. Every consumer,
// including publication, needs the same gaps when a whole column disappears.
export function auditRates<T extends Sample>(sample: T): Omit<T, "runs" | "gaps"> & AuditedSample {
  const { bytes, runs, gaps } = sample;
  const hosts = Object.keys(runs).map((host) => hostOf(host));
  for (const host of sample.scheduled ?? [])
    if (!Object.hasOwn(runs, host)) gaps[host] ??= "Missing runtime";
  const families = [...JS_HOSTS, "python", "native", "rust"];
  for (const family of families) {
    if (!hosts.some((host) => host.runner !== "stream" && host.family === family))
      gaps[family] ??= "Missing runtime";
  }
  for (const job of DOCUMENTS) if (!bytes[job]) gaps[job] = "Missing input";
  for (const job of STREAM_JOBS) if (!bytes[job]) gaps[job] = "Missing stream input";
  for (const [host, rows] of Object.entries(runs)) {
    const { runner, family } = hostOf(host);
    if (!runner) gaps[host] = "Unknown runner";
    const unexpected = sample.scheduled && !sample.scheduled.includes(host);
    if (unexpected) gaps[host] = "Runner outside the captured schedule";
    // Older audits added empty cells even for readers unavailable on this host.
    // Keep an actual conflicting observation visible, including on the next reload.
    const applicable = rows.filter((row) => {
      const reader = readerOf(host, row.name);
      return (
        row.rate !== null ||
        row.absent?.kind === "unverified" ||
        !reader ||
        !unloadable(reader, family)
      );
    });
    runs[host] = applicable;
    if (
      runner === "js" &&
      (STREAM_HOSTS as readonly string[]).includes(family) &&
      !runs["stream " + host]
    )
      gaps["stream " + host] ??= "Missing stream runner";
    const calls = callsOn(host);
    const seen = new Map<string, Rate>();
    for (const row of applicable) {
      const key = row.job + " " + row.name;
      const prior = seen.get(key);
      if (prior) {
        gaps[host + " " + key] = "Duplicate call";
        const absent = {
          kind: "duplicate",
          why: "Emitted twice: neither rate can be trusted",
        } as const;
        prior.rate = null;
        prior.absent = absent;
        row.rate = null;
        row.absent = absent;
        continue;
      }
      seen.set(key, row);
      const reader = readerOf(host, row.name);
      if (!reader) {
        gaps[host + " " + row.name] = UNREGISTERED;
        row.rate = null;
        row.absent = { kind: "unverified", why: UNREGISTERED };
        continue;
      }
      const call = calls.get(row.name)?.get(row.job);
      const exclusion = call?.exclusion;
      if (row.rate === null && row.absent) continue;
      const conflict = unexpected
        ? gaps[host]
        : unloadable(reader, family)
          ? "Reader unavailable on this runtime"
          : !bytes[row.job] || !call
            ? "Call outside the input schedule"
            : row.rate !== null && (exclusion || row.absent)
              ? "Rate contradicts the recorded exclusion. Verify the call and correct the evidence."
              : undefined;
      const why = conflict ?? invalidRate(row, sample);
      if (why) {
        row.rate = null;
        row.absent = { kind: conflict ? "unverified" : "unexplained", why };
        gaps[host + " " + key] = why;
        continue;
      }
      if (row.rate === null) {
        const first = verdictOfSample(row.samples?.[0]);
        if (
          first !== undefined &&
          Object.hasOwn(VERDICTS, first) &&
          row.samples?.every((v) => verdictOfSample(v) === first)
        ) {
          row.absent = explainedOutcome(
            exclusion,
            first,
            row.samples?.map(seenOfSample).find((text) => text !== undefined),
          );
        } else if (row.samples?.some((v) => v !== null)) {
          row.absent = {
            kind: "unexplained",
            why: "Inconsistent outcomes between forks. Inspect the individual calls.",
          };
        } else {
          row.absent =
            exclusion ??
            (row.samples
              ? { kind: "not run", why: "No fork recorded an outcome for this call." }
              : {
                  kind: "unexplained",
                  why: "No accepted rate. Check the call and expected result.",
                });
        }
        // A consistent alternative prefix is a measured exclusion. Missing and
        // mixed outcomes still leave the comparison incomplete.
        if (row.absent.kind === "prefix differs" && reader.delivery === "Frames") continue;
        if (!exclusion || row.absent.kind === "unexplained")
          gaps[host + " " + key] = row.absent.why;
      } else {
        const gap = comparisonGap(reader, row.job, bytes[row.job], row.samples);
        if (!gap) continue;
        row.absent = { ...gap, recorded: row.rate };
        row.rate = null;
        if (sample.scheduled) gaps[host + " " + key] = gap.why;
        continue;
      }
    }
    for (const jobs of calls.values()) {
      for (const [job, { reader, exclusion }] of jobs) {
        if (seen.has(job + " " + reader.id)) continue;
        if (!exclusion) gaps[host + " " + job + " " + reader.id] = "Missing call";
        applicable.push({
          job,
          name: reader.id,
          rate: null,
          absent: exclusion ?? {
            kind: "not run",
            why: "Missing call: the runner emitted no result",
          },
        });
      }
    }
  }
  return sample as T & AuditedSample;
}
