// SPDX-License-Identifier: Apache-2.0
import type { AsyncWorkload } from "./async-cases";
import type { AsyncRoute } from "./async-routes";
import { canonical } from "../scripts/corpus/canonical";

export const preparationRoute = "cooperative-worker-preparation";
export const cancellationReason = "benchmark stop";

// Host adapters supply their own runtime and hashing. The bytes, settings
// and operation identified by the digest must mean the same thing on every host.
export function workloadFields(workload: AsyncWorkload) {
  return {
    input: typeof workload.input === "string" ? ("text" as const) : ("bytes" as const),
    operation: workload.operation,
    options: canonical(workload.options ?? {}),
    size: workload.input.length,
    workload: workload.id,
  };
}

export function routeFields(
  identity: { runtime: string; target: string; workload: string },
  route: AsyncRoute,
  concurrency: number,
  cancelAfterFirst: boolean,
) {
  return {
    boundary: route.boundary,
    cancellationPhase: cancelAfterFirst ? "after-first-delivery" : "none",
    cell: [identity.runtime, identity.target, route.id, identity.workload].join("/"),
    concurrency,
    execution: route.execution?.kind ?? "auto",
    implementation: route.implementation,
    placement: route.placement,
    route: route.id,
  } as const;
}

// The launcher knows what it requested. A child's totals cannot certify
// its own output, especially when a repeated level replaces an omitted one.
export function checkCalls(
  rows: readonly { workload: string; route: string; concurrency: number }[],
  workload: string | undefined,
  route: string | undefined,
  levels: readonly number[],
) {
  const owed = new Set(levels);
  for (const row of rows) {
    if (row.workload !== workload || row.route !== route || !owed.delete(row.concurrency))
      throw new Error(
        `Unexpected or repeated async call ${row.workload}/${row.route} at concurrency ${String(row.concurrency)}`,
      );
  }
  if (owed.size > 0)
    throw new Error(
      `Missing async call ${String(workload)}/${String(route)} at concurrency ${[...owed].join(", ")}`,
    );
}

export function routeCensus(
  rows: readonly { status: string }[],
  expected: number,
  selected: number,
) {
  const counts = {
    attempted: rows.length,
    expected,
    selected,
    passed: 0,
    failed: 0,
    unavailable: 0,
  };
  for (const { status } of rows) {
    if (status !== "passed" && status !== "failed" && status !== "unavailable")
      throw new Error("Unknown async route status " + status);
    counts[status]++;
  }
  return counts;
}
