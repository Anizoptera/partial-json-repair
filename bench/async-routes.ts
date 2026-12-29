// SPDX-License-Identifier: Apache-2.0

/** Register only executable public async routes behind one benchmark invocation seam. */

import {
  auto,
  cooperative,
  findJsonSpanAsync,
  parseAsync,
  parseManyAsync,
  repairAsync,
  worker,
} from "partial-json-repair/async";
import type { AzaJsonAsyncExecution, AzaJsonAsyncOptions } from "partial-json-repair/async";
import type { AsyncWorkload } from "./async-cases";
import { preparationRoute } from "./async-schedule";

export type AsyncRoute = {
  readonly boundary: "javascript" | "planner" | "worker-message";
  // `undefined` is the omitted strategy: the automatic planner.
  readonly execution: AzaJsonAsyncExecution;
  readonly id: string;
  readonly implementation: "automatic" | "typescript";
  readonly placement: "automatic" | "cooperative" | "host-worker";
  run(
    workload: AsyncWorkload,
    signal?: AbortSignal,
    afterDelivery?: () => void,
    afterRecovery?: () => void,
  ): Promise<unknown>;
};

const run = async (
  workload: AsyncWorkload,
  execution: AzaJsonAsyncExecution,
  signal?: AbortSignal,
  afterDelivery?: () => void,
): Promise<unknown> => {
  const options: AzaJsonAsyncOptions = {
    ...workload.options,
    execution,
    ...(signal === undefined ? {} : { signal }),
  };
  switch (workload.operation) {
    case "parse":
      return parseAsync(workload.input, options);
    case "parseMany": {
      const items = [];
      for await (const item of parseManyAsync(workload.input, options)) {
        items.push(item);
        afterDelivery?.();
      }
      return items;
    }
    case "repair":
      return repairAsync(workload.input, options);
    case "findJsonSpan":
      return findJsonSpanAsync(workload.input, options);
  }
  throw new Error(`unknown async benchmark operation: ${String(workload.operation)}`);
};

type RouteDefinition = Omit<AsyncRoute, "run">;
const definitions: readonly RouteDefinition[] = [
  {
    boundary: "planner",
    execution: auto,
    id: "automatic-planner",
    implementation: "automatic",
    placement: "automatic",
  },
  {
    boundary: "javascript",
    execution: cooperative,
    id: "typescript-cooperative",
    implementation: "typescript",
    placement: "cooperative",
  },
  {
    boundary: "worker-message",
    execution: worker,
    id: "typescript-worker",
    implementation: "typescript",
    placement: "host-worker",
  },
];

const route = (definition: RouteDefinition): AsyncRoute => ({
  ...definition,
  run: (workload, signal, afterDelivery) =>
    run(workload, definition.execution, signal, afterDelivery),
});

export const asyncRoutes: readonly AsyncRoute[] = definitions.map((definition) =>
  route(definition),
);

// Group by workload so observers can share a single source expectation.
// The launcher supplies only names and never needs to construct the input.
export function asyncSchedule<T>(workloads: readonly T[], selected = asyncRoutes) {
  return workloads.map((workload) => ({ workload, routes: selected }));
}

export function asyncCells(workloads: readonly string[], selected = asyncRoutes) {
  return asyncSchedule(workloads, selected).flatMap(({ workload, routes: calls }) =>
    calls.map(({ id }) => ({ workload, route: id })),
  );
}

// Opt in explicitly: ordinary matrices must not pay for an experimental preparation control.
export function withWorkerPreparation(): readonly AsyncRoute[] {
  let prepared = false;
  return [
    ...asyncRoutes,
    {
      boundary: "javascript",
      execution: cooperative,
      id: preparationRoute,
      implementation: "typescript",
      placement: "cooperative",
      run: async (workload, signal, _afterDelivery, afterRecovery) => {
        if (prepared) return run(workload, cooperative, signal);
        prepared = true;
        // Await both to include the startup tail in host-gap observation; completion time is an
        // upper bound for an implementation that can deliver recovery before preparation finishes.
        const [startup, outcome] = await Promise.all([
          parseAsync("null", { execution: worker, ...(signal === undefined ? {} : { signal }) }),
          run(workload, cooperative, signal).then((value) => {
            // Observe usable recovery separately without abandoning startup or hiding its tail.
            afterRecovery?.();
            return value;
          }),
        ]);
        return startup.ok ? outcome : startup;
      },
    },
  ];
}
