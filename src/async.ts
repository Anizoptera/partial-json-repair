// SPDX-License-Identifier: Apache-2.0

import type { Exact, AzaJsonParserOptions } from "./options";
import type { AzaJsonInput, AzaJsonParserClosedFailure } from "./types";
import type { Overridden } from "./parser";
import type { AzaJsonAsyncParser } from "./async-configuration";
import type { AsyncParseOutcome } from "./async-operation";
import { runOne } from "./async-operation";
import type { AzaJsonStopSignal } from "./stop-signal";
import type { AzaJsonAutoExecution, AzaJsonCooperativeExecution } from "./same-thread-strategy";
import type { AzaJsonWorkerExecution } from "./worker-strategy";

export { auto, cooperative } from "./same-thread-strategy";
export type { AzaJsonAutoExecution, AzaJsonCooperativeExecution } from "./same-thread-strategy";
export { worker } from "./worker-strategy";
export type { AzaJsonWorkerExecution } from "./worker-strategy";

/**
 * Where async recovery runs, as an imported value, so an app ships only the strategies it names:
 * `auto` runs on the calling thread (proven-small input inline, the rest in slices that yield),
 * `cooperative` yields between slices at every size, `worker` runs in a background worker.
 * Required: a default would be referenced by every verb and ship its engine in every app.
 */
export type AzaJsonAsyncExecution =
  | AzaJsonAutoExecution
  | AzaJsonCooperativeExecution
  | AzaJsonWorkerExecution;
export type AzaJsonAsyncOptions = AzaJsonParserOptions & {
  readonly execution: AzaJsonAsyncExecution;
  readonly signal?: AzaJsonStopSignal;
};
/** Per-call settings for a configured async parser, which already holds its strategy. */
export type AzaJsonAsyncOverrides = AzaJsonParserOptions & {
  readonly execution?: AzaJsonAsyncExecution;
  readonly signal?: AzaJsonStopSignal;
};

// Imported verbs select projection; configuration recognition imports no task-signal joining.
export { parseManyAsync } from "./async-operation";
export { findJsonSpanAsync } from "./span-async";
export type {
  AzaJsonAbortedFailure,
  AzaJsonAsyncFailure,
  AzaJsonAsyncRepairFailure,
  AzaJsonExecutionUnavailableFailure,
  AzaJsonSchedulingFailure,
  AzaJsonSignalFailure,
} from "./async-operation";
export { repairAsync } from "./repair-async";
export { initAsyncParser } from "./async-parser";
export type { AzaJsonAsyncParser } from "./async-parser";

/** Invalid options reject the promise with the `configurationError`; nothing is read first. */
export function parseAsync<
  O extends AzaJsonAsyncOverrides,
  C extends AzaJsonAsyncOverrides | undefined,
>(
  input: AzaJsonInput,
  parser: AzaJsonAsyncParser<O>,
  options: Exact<C, AzaJsonAsyncOverrides>,
): Promise<AsyncParseOutcome<Overridden<O, C>, AzaJsonParserClosedFailure>>;
export function parseAsync<
  O extends AzaJsonAsyncOverrides,
  C extends AzaJsonAsyncOverrides | undefined = undefined,
>(
  input: AzaJsonInput,
  parser: AzaJsonAsyncParser<O>,
  options?: Exact<NoInfer<C>, AzaJsonAsyncOverrides>,
): Promise<AsyncParseOutcome<Overridden<O, C>, AzaJsonParserClosedFailure>>;
export function parseAsync<O extends AzaJsonAsyncOptions>(
  input: AzaJsonInput,
  options: Exact<O, AzaJsonAsyncOptions>,
): Promise<AsyncParseOutcome<O>>;
export async function parseAsync(
  input: AzaJsonInput,
  options: AzaJsonAsyncOptions | AzaJsonAsyncParser,
  overrides?: AzaJsonAsyncOverrides,
): Promise<unknown> {
  const outcome = await runOne("parse", input, options, overrides);
  return outcome;
}
