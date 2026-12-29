// SPDX-License-Identifier: Apache-2.0

import { expect, it } from "vitest";
import { uncitedPerfClaim } from "../scripts/perf-claim";

// A count can be present without its ratio. Only the format is checkable here.
it("refuses a perf claim missing its B/A ratio", () => {
  expect(uncitedPerfClaim("perf: reuse a read\n\n1200 to 600 instructions")).toBe(true);
  expect(uncitedPerfClaim("perf: reuse a read\n\nB/A 1st pass")).toBe(true);
  expect(uncitedPerfClaim("perf(rust): gate quotes\n\nRemoves a second scan.")).toBe(true);
  expect(uncitedPerfClaim("perf: faster\n")).toBe(true);
});

it("accepts a cited count and every other type", () => {
  expect(
    uncitedPerfClaim("perf(rust): gate\n\nours:dirty/32768 B/A 0.88 (insn.ts, base abc~1)"),
  ).toBe(false);
  expect(uncitedPerfClaim("refactor(rust): gate quotes\n\nUncounted.")).toBe(false);
  expect(uncitedPerfClaim("fix: perf of x\n")).toBe(false);
});
