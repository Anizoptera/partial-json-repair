// SPDX-License-Identifier: Apache-2.0

import type { AzaJsonParsedStream } from "./transport";
import type { AzaJsonStreamItem } from "./parser";
import type { AzaJsonStopSignal } from "./stop-signal";
import type { AzaJsonDiagnostics, AzaJsonResult, AzaJsonStreamFailure } from "./types";

/** Stop encoding or receipt without changing the recovered values. */
export type AzaJsonTransferOptions = { readonly signal?: AzaJsonStopSignal | null | undefined };

/** A normalization can supply a value directly; parser deliveries keep their local failures. */
export type AzaJsonTransferInput =
  | AzaJsonStreamItem
  | { readonly ok: true; readonly value: unknown };

/** Backend source failures stay local; interrupted receipt retains its last fully applied update. */
export type AzaJsonTransferFailure = (
  | AzaJsonStreamFailure
  | { readonly kind: "invalid-transfer-value"; readonly message: string; readonly cause?: unknown }
) & { readonly lastUpdate?: { readonly value: unknown } };

/** Encoding yields UTF-8 bytes; receipt yields protected values whose runtime shape callers narrow. */
export type AzaJsonTransferStream<Value> = AsyncIterableIterator<
  AzaJsonResult<Value, AzaJsonTransferFailure> & { readonly diagnostics?: AzaJsonDiagnostics }
> &
  Pick<AzaJsonParsedStream<Record<never, never>>, "close">;
