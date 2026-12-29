// SPDX-License-Identifier: Apache-2.0

import { estimateEach } from "../bench/estimator";

/**
 * How many times longer `slow` takes than `fast`, both timed interleaved in this process by the
 * benches' own estimator (`estimateEach`), so a test's cost bound and a published figure read the
 * clock the same way.
 *
 * Ratios reduce shared machine effects; independent scheduling and collection pauses can still skew
 * them. Prefer a work counter when it reaches the defect; use timings for costs hidden in native
 * operations. Interleaving reduces one-sided noise but does not prove its absence.
 *
 * 50 ms per subject: a test case targets 0.3 s (`test/AGENTS.md`), and two subjects at this budget
 * leave most of it for building the inputs. The budget only caps sampling; the estimator still
 * warms each subject and keeps its minimum.
 *
 * `below` is the caller's bound: a reading at or above it is estimated again, up to three times,
 * and the lowest reading returned. Under `bun test --parallel` a preempted window inflated one
 * estimate of a ratio that reads 1.0 alone to 4.9 and 17.6 (8 concurrent copies, 2026-12-20) and
 * failed a `< 10` bound in 1 of 4 full suites; a real cost defect is slow on every estimate, so
 * re-estimating only above the bound keeps the check's power and costs a passing run nothing.
 */
export const costRatio = (
  slow: () => unknown,
  fast: () => unknown,
  { below }: { readonly below: number },
): number => {
  let lowest = Infinity;
  for (let attempt = 0; attempt < 3 && lowest >= below; attempt++) {
    const best = estimateEach({ slow, fast }, { budgetMs: 50 });
    lowest = Math.min(lowest, best.slow / best.fast);
  }
  return lowest;
};
