// SPDX-License-Identifier: Apache-2.0
import {
  type Delivery,
  type Reader,
  type Absence,
  type Rate,
  declaredGap,
  deliveryOf,
  jobsOf,
  OUR_CALL_ID,
  REFERENCE_CASE,
  readersOn,
  referenceOf,
  runnerOf,
  sideOf,
} from "./inspection-scope";
import { expectedFrames } from "./stream-schedule";

// Only report projections carry the audited delivery. Older snapshots contain
// bare ratios, and the accepted file itself stores the original observations.
export type SavedRate = string | { ratio: string; delivery: Delivery };
export type Baseline = Record<string, Record<string, Record<string, SavedRate>>>;
export const ratioOf = (value?: SavedRate) => (typeof value === "string" ? value : value?.ratio);

/** Three significant figures: one run per process moves absolute rates far more than a decimal. */
export const roundRate = (rate: number): number => Number(rate.toPrecision(3));

// A historical median cannot prove intermediate delivery. Conversely, a fork
// that visited every prefix cannot stand in for a final-only read.
export function comparisonGap(
  reader: Reader,
  job: string,
  bytes = 0,
  samples?: Rate["samples"],
): Absence | undefined {
  if (deliveryOf(reader, job) === "Frames") {
    const count = expectedFrames(job, bytes);
    if (
      !count ||
      !samples?.length ||
      !samples.every(
        (s) => typeof s === "object" && s !== null && "frames" in s && s.frames === count,
      )
    )
      return { kind: "unverified", why: "Missing evidence for scheduled views." };
  } else if (samples?.some((s) => s !== null && typeof s === "object")) {
    return { kind: "unverified", why: "Scheduled views recorded for a different delivery." };
  }
  return undefined;
}

// Expand from the declarations before looking at observations. The same index
// distinguishes an omitted call, an excluded job and an unexpected emission.
export function callsOn(host: string) {
  return new Map(
    readersOn(host).map((reader) => {
      const jobs = new Map(
        jobsOf(reader).map(
          (job) => [job, { reader, exclusion: declaredGap(reader, job) }] as const,
        ),
      );
      return [reader.id, jobs] as const;
    }),
  );
}

// Changes to a caption, rounding or translation cannot make two different calls equivalent.
export function workOf(reader: Reader, job: string) {
  return {
    timed: [reader.timed.copy, reader.timed.reuse] as const,
    delivery: deliveryOf(reader, job),
    form: reader.form,
    representation: reader.timed.representation,
  };
}

// Keep old observations inspectable. Only scheduled, comparable calls can enter a ranking.
export function savedComparison(host: string, saved: Baseline[string]) {
  const calls = callsOn(host);
  const runner = runnerOf(host);
  const reference = runner && referenceOf(runner);
  const anchor = reference && saved[reference]?.[REFERENCE_CASE];
  const calibrated = Number(ratioOf(anchor)) === 1;
  const jobs = new Set<string>();
  const ids = new Set(calls.keys());
  for (const inputs of calls.values()) for (const job of inputs.keys()) jobs.add(job);
  for (const [id, inputs] of Object.entries(saved)) {
    if (runner === "stream" && id === reference) continue;
    ids.add(id);
    for (const job of Object.keys(inputs)) jobs.add(job);
  }
  const ratio = (id: string, job: string) => {
    const value = ratioOf(saved[id]?.[job]);
    return calibrated && Number(value) > 0 && Number.isFinite(Number(value)) ? value : undefined;
  };
  const eligible = (id: string, job: string) => {
    const call = calls.get(id)?.get(job);
    if (!call || call.exclusion) return undefined;
    const value = saved[id]?.[job];
    if (
      typeof value === "object"
        ? value.delivery !== deliveryOf(call.reader, job)
        : comparisonGap(call.reader, job)
    )
      return undefined;
    return call.reader;
  };
  const peer = (id: string, job: string) => {
    const ours = eligible(OUR_CALL_ID, job);
    const other = eligible(id, job);
    return (
      !!ours && !!other && JSON.stringify(workOf(ours, job)) === JSON.stringify(workOf(other, job))
    );
  };
  return {
    calls,
    ids,
    jobs,
    reference,
    calibrated,
    eligible,
    forJob(job: string) {
      const call = calls.get(OUR_CALL_ID)?.get(job)?.reader.label ?? null;
      const values = [...ids]
        // Keep missing calls visible without inventing work for unrelated readers.
        .filter((id) => saved[id]?.[job] !== undefined || calls.get(id)?.has(job))
        .map((id) => {
          const value = ratio(id, job);
          return [id, value === undefined ? null : Number(value)] as const;
        })
        .toSorted((a, b) => (b[1] ?? -1) - (a[1] ?? -1));
      const peers = values.filter(([id]) => peer(id, job));
      const own = peers.find(([id]) => id === OUR_CALL_ID);
      // Copies remain ours even when their upstream is the fastest rival.
      const rival = peers.find(([id, rate]) => {
        const reader = calls.get(id)?.get(job)?.reader;
        return rate !== null && reader && sideOf(reader) === "rival";
      });
      return { call, values, peers, own, rival };
    },
    ratio,
    peer,
  };
}
