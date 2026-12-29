// SPDX-License-Identifier: Apache-2.0

/** Drive supplied whole-input steps with one shared host-task budget and cancellation path. */

import type { ResolvedOptions } from "./options";
import type { AzaJsonStopSignal } from "./stop-signal";
import { readStop } from "./stop-signal";
import { takeOutcome } from "./parser-outcome";
import { byteLength, isBytes, yieldToHost } from "./transport";
import {
  chargeWork,
  DELIVERY_QUANTUM,
  holdWorkBudget,
  hostTurnDue,
  waitForHostTurn,
} from "./cooperative-budget";
import type {
  AzaJsonAbortedFailure,
  AzaJsonRecovery,
  AzaJsonInput,
  AzaJsonSchedulingFailure,
  AzaJsonSignalFailure,
} from "./types";
import type { wholeOperation, WholeRequest, WholeOperationStep } from "./whole-operation";

const INLINE_INPUT_UNITS = 2048;
const WORK_UNITS = 512;

/**
 * Whether a call runs on the yield schedule. `auto` may keep proven-small input inline (HLD); a caller
 * who forces `"cooperative"` gets scanner checkpoints at every size, because a slower host can spend
 * a whole slice on input this small: 2048 units with every report feature on took 0.15-0.25 ms at
 * the median but 0.7-2.1 ms at the 99th percentile (Bun 1.4.2, M4 Max, load ~14). AzaJsonInput shorter
 * than one `WORK_UNITS` slice still finishes before its first checkpoint, and the built-in route in
 * `wholeOperation` has none: its own size bound keeps it inside a slice.
 */
export const isSliced = (execution: "auto" | "cooperative", inputUnits: number): boolean =>
  execution === "cooperative" || inputUnits > INLINE_INPUT_UNITS;

export async function* executeCooperatively(
  createOperation: typeof wholeOperation,
  operation: WholeRequest,
  input: AzaJsonInput,
  options: ResolvedOptions,
  execution: "auto" | "cooperative",
  signal?: AzaJsonStopSignal,
  retain?: (recovery: AzaJsonRecovery) => void,
  finish?: (outcome?: unknown) => unknown,
): AsyncGenerator<Extract<WholeOperationStep, { kind: "item" }>["value"], unknown, undefined> {
  const inputUnits =
    typeof input === "string" ? input.length : isBytes(input) ? byteLength(input) : 0;
  const cooperative = isSliced(execution, inputUnits);
  const releaseBudget = cooperative ? holdWorkBudget() : undefined;
  // Forward recovery capture so message-driven projection cancellation never needs a second parse.
  // Inject the recovery owner so a foreign engine reuses scheduling without importing TS recovery.
  const steps = createOperation(
    operation,
    input,
    options,
    signal,
    cooperative ? WORK_UNITS : INLINE_INPUT_UNITS,
    retain,
  );
  let deliveries = 0;
  let stopped: AzaJsonAbortedFailure | AzaJsonSchedulingFailure | AzaJsonSignalFailure | undefined;
  let terminal: unknown;
  // A manual next() loop must close its owned operation when the consumer leaves at a delivery.
  try {
    try {
      while (true) {
        if (
          cooperative &&
          stopped === undefined &&
          (hostTurnDue() || deliveries >= DELIVERY_QUANTUM)
        ) {
          // Resume only the callers that fit this turn; failures preserve the stopped recovery path.
          try {
            // An observed stop needs recovery, never another fallible host wait or signal read.
            // eslint-disable-next-line no-await-in-loop
            stopped = readStop(signal) ?? (await waitForHostTurn(yieldToHost));
          } catch (cause) {
            // Resume only stopped recovery; a broken scheduler cannot run another source slice.
            stopped = { kind: "scheduling-failed", cause };
          }
          deliveries = 0;
        }
        const started = cooperative ? performance.now() : 0;
        const step = steps.next(stopped);
        if (cooperative) chargeWork(performance.now() - started);
        if (step.done === true) {
          terminal = step.value;
          break;
        }
        if (step.value.kind === "item") {
          if (step.value.terminal) {
            terminal = takeOutcome(step.value);
            break;
          }
          deliveries++;
          yield takeOutcome(step.value);
        }
      }
    } finally {
      steps.return(undefined);
    }
    if (finish !== undefined) {
      // Public iteration releases its owner before terminal delivery; worker drivers instead take
      // the return value. Keep both protocols here so neither needs a per-root forwarding wrapper.
      const delivered = finish(terminal) ?? terminal;
      finish = undefined;
      if (terminal !== undefined) yield delivered;
      return undefined;
    }
    return terminal;
  } finally {
    // Early return, throw and scanner failure must release the caller's owner too.
    releaseBudget?.();
    finish?.();
  }
}
