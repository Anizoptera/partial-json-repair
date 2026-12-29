// SPDX-License-Identifier: Apache-2.0

import type { AzaJsonDiagnostics } from "./types";

/** Immutable because rewind marks must retain the counts that preceded later repairs. */
export type PenaltyCounts = ReadonlyMap<number, number>;

// Schema repair extends the scanner's full counts, including omitted detail, without importing
// report collection. Lazy weak storage costs ordinary data-only calls no allocation or retention.
let reportCounts: WeakMap<AzaJsonDiagnostics, PenaltyCounts> | undefined;

export const rememberPenaltyCounts = (report: AzaJsonDiagnostics, counts: PenaltyCounts): void => {
  reportCounts ??= new WeakMap();
  reportCounts.set(report, counts);
};

export const confidenceWithPenalties = (
  report: AzaJsonDiagnostics,
  penalties: Iterable<number>,
): number => {
  let counts = reportCounts?.get(report);
  for (const penalty of penalties) counts = countPenalty(counts, penalty);
  return confidenceFromCounts(counts);
};

export const countPenalty = (
  before: PenaltyCounts | undefined,
  penalty: number,
): PenaltyCounts | undefined => {
  if (penalty === 0) return before;
  const next = new Map(before);
  next.set(penalty, (next.get(penalty) ?? 0) + 1);
  return next;
};

export const confidenceFromCounts = (counts: PenaltyCounts | undefined): number => {
  if (counts === undefined) return 1;
  // Match Rust's ordered penalty groups and multiplication steps; host pow implementations can
  // round differently, and a sequential fold would need an uncapped event history for retraction.
  let confidence = 1;
  // eslint-disable-next-line unicorn/no-array-sort -- This new owned array needs no second copy.
  for (const penalty of [...counts.keys()].sort((a, b) => a - b)) {
    let factor = 1 - penalty;
    let count = counts.get(penalty) ?? 0;
    let product = 1;
    while (count !== 0) {
      if (count % 2 !== 0) product *= factor;
      count = Math.floor(count / 2);
      if (count !== 0) factor *= factor;
    }
    confidence *= product;
  }
  return confidence;
};
