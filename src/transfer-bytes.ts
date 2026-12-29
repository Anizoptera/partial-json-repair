// SPDX-License-Identifier: Apache-2.0

import { configurationError } from "./configuration-error";
import { encodeUpdates } from "./transfer-encode";
import type { Exact } from "./options";
import type {
  AzaJsonTransferFailure,
  AzaJsonTransferInput,
  AzaJsonTransferOptions,
} from "./transfer-types";

// Network bodies need bytes, while backend failures need a local owner. Native stream bridges
// own queuing and socket backpressure; this iterator adds neither a pump nor a byte queue.
export const encodeUpdateBytes = <
  Options extends AzaJsonTransferOptions | null | undefined = undefined,
>(
  source: AsyncIterable<AzaJsonTransferInput> | Iterable<AzaJsonTransferInput>,
  onFailure: (failure: AzaJsonTransferFailure) => void | Promise<void>,
  options?: Exact<Options, AzaJsonTransferOptions>,
): AsyncIterableIterator<Uint8Array> => {
  if (typeof onFailure !== "function")
    throw configurationError({ kind: "invalid-options", field: "onFailure", reason: "function" });
  const encoded = encodeUpdates(source, options);
  let report: typeof onFailure | undefined = onFailure;
  let stopped = false;
  let closing: Promise<void> | undefined;
  const close = (): Promise<void> => {
    stopped = true;
    closing ??= (async () => {
      // A finished body must not retain application state captured by its handler.
      const handler = report;
      report = undefined;
      const result = await encoded.close();
      if (!result.ok) await handler?.(result.failure);
    })();
    return closing;
  };
  return {
    [Symbol.asyncIterator]() {
      return this;
    },
    /* eslint-disable no-await-in-loop -- Reads, local handlers and cleanup must settle in source order before another pull. */
    async next() {
      for (;;) {
        if (stopped) break;
        let step: Awaited<ReturnType<typeof encoded.next>>;
        try {
          step = await encoded.next();
          if (stopped) break;
          if (step.done !== true && !step.value.ok) {
            await report?.(step.value.failure);
            continue;
          }
        } catch (cause) {
          try {
            await close();
          } catch (cleanup) {
            throw new AggregateError(
              [cause, cleanup],
              "Transfer body handling and cleanup failed.",
              { cause: cleanup },
            );
          }
          throw cause;
        }
        if (step.done === true) {
          await close();
          break;
        }
        if (step.value.ok) return { done: false, value: step.value.value };
      }
      return { done: true, value: undefined };
    },
    /* eslint-enable no-await-in-loop */
    async return() {
      // Closing directly interrupts a pending source read; generator.return() would queue behind it.
      await close();
      return { done: true, value: undefined };
    },
  };
};
