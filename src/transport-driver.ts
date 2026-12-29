// SPDX-License-Identifier: Apache-2.0

import type {
  AzaJsonCleanupFailure,
  AzaJsonDiagnostics,
  AzaJsonRecovery,
  AzaJsonResult,
  AzaJsonSchedulingFailure,
  AzaJsonStreamFailure,
} from "./types";

// Source ownership is independent of the records a decoder produces. Reuse the same pull,
// cancellation and acknowledged-cleanup mechanism for recovery and changed-content receipt.
type Recovery = { recovered?: AzaJsonRecovery; diagnostics?: AzaJsonDiagnostics | undefined };
export type TransportDriver<Item extends object> = {
  // Forwarders already own materialized bytes; parser checkpoints buy them no bounded work.
  readonly wholeChunks?: true;
  readonly view?: object | undefined;
  readonly workMilliseconds?: number | undefined;
  readonly parser: {
    end(): IterableIterator<Item>;
    close(): void | AzaJsonResult<undefined, AzaJsonCleanupFailure>;
  };
  readonly feedSlice: (
    chunk: string | Uint8Array,
    sourceOffset: number,
    finalSlice: boolean,
  ) => IterableIterator<Item>;
  readonly previewWait?:
    | (<Value>(input: Promise<Value>) => AsyncGenerator<Item, Value | AzaJsonSchedulingFailure>)
    | undefined;
  readonly summary: boolean;
  readonly summarise: (complete: boolean) => Item;
  readonly failed: (failure: AzaJsonStreamFailure, report?: AzaJsonDiagnostics) => Item;
  readonly closed: () => boolean;
  readonly abandoned: () => boolean;
  readonly recoverOpen: () => Recovery;
  readonly recovery: (pending?: Item) => Recovery;
};
