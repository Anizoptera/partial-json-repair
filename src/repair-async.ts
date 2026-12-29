// SPDX-License-Identifier: Apache-2.0

import type { Exact } from "./options";
import type { AzaJsonInput, AzaJsonParserClosedFailure } from "./types";
import type { Overridden } from "./parser";
import type { AzaJsonAsyncParser } from "./async-configuration";
import type {
  AzaJsonAsyncOptions,
  AzaJsonAsyncOverrides,
  AsyncRepairOutcome,
} from "./async-operation";
import { runOne } from "./async-operation";
import { repairOperation } from "./repair-operation";
export function repairAsync<
  O extends AzaJsonAsyncOverrides,
  C extends AzaJsonAsyncOverrides | undefined,
>(
  input: AzaJsonInput,
  parser: AzaJsonAsyncParser<O>,
  options: Exact<C, AzaJsonAsyncOverrides>,
): Promise<AsyncRepairOutcome<Overridden<O, C>, AzaJsonParserClosedFailure>>;
export function repairAsync<
  O extends AzaJsonAsyncOverrides,
  C extends AzaJsonAsyncOverrides | undefined = undefined,
>(
  input: AzaJsonInput,
  parser: AzaJsonAsyncParser<O>,
  options?: Exact<NoInfer<C>, AzaJsonAsyncOverrides>,
): Promise<AsyncRepairOutcome<Overridden<O, C>, AzaJsonParserClosedFailure>>;
export function repairAsync<O extends AzaJsonAsyncOptions>(
  input: AzaJsonInput,
  options: Exact<O, AzaJsonAsyncOptions>,
): Promise<AsyncRepairOutcome<O>>;
export async function repairAsync(
  input: AzaJsonInput,
  options: AzaJsonAsyncOptions | AzaJsonAsyncParser,
  overrides?: AzaJsonAsyncOverrides,
): Promise<unknown> {
  const outcome = await runOne(repairOperation, input, options, overrides);
  return outcome;
}
