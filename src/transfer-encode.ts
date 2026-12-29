// SPDX-License-Identifier: Apache-2.0

import { transferChangeWork } from "./transfer-change";
import type { TransferReading } from "./transfer-change";
import { applyTransferChanges } from "./transfer-apply";
import type { TransferValueFailure } from "./transfer-value";
import { driveItems, yieldToHost } from "./transport";
import { chargeWork, hostTurnDue, waitForHostTurn } from "./cooperative-budget";
import type { TransportDriver } from "./transport-driver";
import type { AzaJsonDiagnostics, AzaJsonResult, AzaJsonStreamFailure } from "./types";
import type { Exact } from "./options";
import type {
  AzaJsonTransferInput,
  AzaJsonTransferOptions,
  AzaJsonTransferStream,
} from "./transfer-types";
import { transferSignal } from "./transfer-settings";
import { encodeTransferChanges, transferProtocol } from "./transfer-wire";
import type { TransferWireCursor } from "./transfer-wire";

type Encoded = AzaJsonResult<Uint8Array, AzaJsonStreamFailure | TransferValueFailure> & {
  readonly diagnostics?: AzaJsonDiagnostics;
};

// Transfer recovered values, never parser envelopes: backend failures remain local results and
// their available recovery is encoded separately. Summaries and completion cost no wire work.
// The adapter supplies at most one changed revision per source pull; the existing transport alone owns
// pending-read cancellation and cleanup acknowledgement. No encoder queue or second pump exists.
export const encodeUpdates = <
  Options extends AzaJsonTransferOptions | null | undefined = undefined,
>(
  source: AsyncIterable<AzaJsonTransferInput> | Iterable<AzaJsonTransferInput>,
  options?: Exact<Options, AzaJsonTransferOptions>,
): AzaJsonTransferStream<Uint8Array> => {
  const signal = transferSignal(options);
  const cursor: TransferWireCursor = { path: [] };
  let input: AsyncIterable<AzaJsonTransferInput> | Iterable<AzaJsonTransferInput> | undefined =
    source;
  let before: TransferReading | undefined;
  let failure: AzaJsonStreamFailure | TransferValueFailure | undefined;
  let sourceFailure: Extract<Encoded, { readonly ok: false }> | undefined;
  let pending: { readonly value: unknown } | undefined;
  let skipped = false;
  let closed = false;
  let ended = false;
  let count = 0;
  // Encode before slicing: independent UTF-16 writes can split a surrogate pair and replace it.
  const utf8 = new TextEncoder();
  const empty = new Uint8Array();
  const chunks: AsyncIterable<Uint8Array> = {
    [Symbol.asyncIterator]() {
      const owned = input;
      input = undefined;
      let iterator:
        | AsyncIterator<AzaJsonTransferInput>
        | Iterator<AzaJsonTransferInput>
        | undefined =
        owned === undefined
          ? undefined
          : Symbol.asyncIterator in owned
            ? owned[Symbol.asyncIterator]()
            : owned[Symbol.iterator]();
      let started = false;
      let work: ReturnType<typeof transferChangeWork> | undefined;
      return {
        async next(): Promise<IteratorResult<Uint8Array>> {
          if (ended || iterator === undefined) return { done: true, value: undefined };
          if (!started) {
            started = true;
            return { done: false, value: utf8.encode('["' + transferProtocol + '"]\n') };
          }
          let value: unknown;
          if (pending) {
            value = pending.value;
            pending = undefined;
          } else {
            // Thrown producer errors stay local too; the shared source owner retains their cause.
            const step = await iterator.next();
            // Closing can finish while the producer's pending read is still settling.
            if (iterator === undefined) return { done: true, value: undefined };
            if (step.done === true) {
              ended = true;
              return { done: false, value: utf8.encode(JSON.stringify([count]) + "\n") };
            }
            const item = step.value;
            if ("kind" in item && item.kind === "summary") {
              skipped = true;
              return { done: false, value: empty };
            }
            const outcome = "kind" in item ? item.outcome : item;
            if (!outcome.ok) {
              sourceFailure = outcome;
              pending = outcome.failure.recovered;
              return { done: false, value: empty };
            }
            value = outcome.value;
          }
          // Source waiting is not work. Charge only owned planner slices; host waits let the
          // transport's existing cancellation owner close this adapter and its suspended planner.
          work = transferChangeWork(before, value);
          let activeAt = performance.now();
          let step = work.next();
          while (step.done !== true) {
            chargeWork(performance.now() - activeAt);
            if (hostTurnDue()) {
              // eslint-disable-next-line no-await-in-loop -- Each slice depends on the preceding planner state and host admission.
              failure = await waitForHostTurn(yieldToHost);
              if (iterator === undefined) return { done: true, value: undefined };
              if (failure !== undefined) {
                work?.return?.();
                work = undefined;
                return { done: false, value: empty };
              }
            }
            activeAt = performance.now();
            step = work.next();
          }
          chargeWork(performance.now() - activeAt);
          work = undefined;
          const plan = step.value;
          if (!plan.ok) {
            failure = plan.failure;
            return { done: false, value: empty };
          }
          if (before !== undefined && plan.value.changes.length === 0) {
            // Completion-only updates carry no client data, but their new source identities
            // must still identify branches that move in the next reading.
            before = { value: before.value, references: plan.value.references };
            skipped = true;
            return { done: false, value: empty };
          }
          activeAt = performance.now();
          const applied = applyTransferChanges(before, plan.value.changes);
          if (!applied.ok) {
            failure = applied.failure;
            return { done: false, value: empty };
          }
          try {
            const changes = encodeTransferChanges(plan.value.changes, cursor);
            const bytes = utf8.encode(JSON.stringify([count, changes]) + "\n");
            chargeWork(performance.now() - activeAt);
            if (hostTurnDue()) {
              failure = await waitForHostTurn(yieldToHost);
              if (iterator === undefined) return { done: true, value: undefined };
              if (failure !== undefined) return { done: false, value: empty };
            }
            before = { value: applied.value, references: plan.value.references };
            count++;
            return { done: false, value: bytes };
          } catch (cause) {
            failure = {
              kind: "invalid-transfer-value",
              message: "The update could not be encoded.",
              cause,
            };
            return { done: false, value: empty };
          }
        },
        async return(): Promise<IteratorResult<Uint8Array>> {
          const ending = iterator;
          iterator = undefined;
          work?.return?.();
          work = undefined;
          before = undefined;
          failure = undefined;
          sourceFailure = undefined;
          pending = undefined;
          cursor.path = [];
          await ending?.return?.();
          return { done: true, value: undefined };
        },
      };
    },
  };
  const driver: TransportDriver<Encoded> = {
    // A partial frame cannot publish a value; forwarding it intact avoids checkpoint-sized writes.
    wholeChunks: true,
    parser: {
      *end() {},
      close() {
        closed = true;
        before = undefined;
        input = undefined;
        sourceFailure = undefined;
        pending = undefined;
        cursor.path = [];
      },
    },
    *feedSlice(chunk, _offset, final) {
      if (sourceFailure !== undefined) {
        const local = sourceFailure;
        sourceFailure = undefined;
        // This is an encoder result for backend handling, never a serialized client message.
        yield local;
      } else if (skipped) {
        skipped = false;
      } else if (failure !== undefined) {
        closed = true;
        yield { ok: false, failure };
      } else if (typeof chunk !== "string") {
        yield { ok: true, value: chunk };
        if (ended && final) closed = true;
      }
    },
    summary: false,
    summarise: () => ({ ok: false, failure: { kind: "stream-closed" } }),
    failed: (cause) => ({ ok: false, failure: cause }),
    closed: () => closed,
    abandoned: () => false,
    recoverOpen: () => ({}),
    recovery: () => ({}),
  };
  return driveItems(driver, chunks, signal);
};
