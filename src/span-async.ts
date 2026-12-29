// SPDX-License-Identifier: Apache-2.0

import type { Exact } from "./options";
import type { AzaJsonInput, AzaJsonParserClosedFailure } from "./types";
import type { Overridden } from "./parser";
import type { AzaJsonAsyncParser } from "./async-configuration";
import type {
  AzaJsonAsyncOptions,
  AzaJsonAsyncOverrides,
  AsyncSpanOutcome,
} from "./async-operation";
import { runOne } from "./async-operation";
import { spanOperation } from "./span-operation";

// Keep span assembly reachable only from its public verb, using the same executor and plan.
export function findJsonSpanAsync<
  O extends AzaJsonAsyncOverrides,
  C extends AzaJsonAsyncOverrides | undefined,
>(
  input: AzaJsonInput,
  parser: AzaJsonAsyncParser<O>,
  options: Exact<C, AzaJsonAsyncOverrides>,
): Promise<AsyncSpanOutcome<Overridden<O, C>, AzaJsonParserClosedFailure>>;
export function findJsonSpanAsync<
  O extends AzaJsonAsyncOverrides,
  C extends AzaJsonAsyncOverrides | undefined = undefined,
>(
  input: AzaJsonInput,
  parser: AzaJsonAsyncParser<O>,
  options?: Exact<NoInfer<C>, AzaJsonAsyncOverrides>,
): Promise<AsyncSpanOutcome<Overridden<O, C>, AzaJsonParserClosedFailure>>;
export function findJsonSpanAsync<O extends AzaJsonAsyncOptions>(
  input: AzaJsonInput,
  options: Exact<O, AzaJsonAsyncOptions>,
): Promise<AsyncSpanOutcome<O>>;
export async function findJsonSpanAsync(
  input: AzaJsonInput,
  options: AzaJsonAsyncOptions | AzaJsonAsyncParser,
  overrides?: AzaJsonAsyncOverrides,
): Promise<unknown> {
  const outcome = await runOne(spanOperation, input, options, overrides);
  return outcome;
}
