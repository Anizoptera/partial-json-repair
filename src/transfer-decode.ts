// SPDX-License-Identifier: Apache-2.0

import { applyTransferChanges } from "./transfer-apply";
import { protectTransferContainer } from "./transfer-readonly";
import type { TransferValueFailure } from "./transfer-value";
import { driveItems } from "./transport";
import type { AzaJsonChunkSource } from "./transport";
import type { TransportDriver } from "./transport-driver";
import type { AzaJsonResult, AzaJsonStreamFailure } from "./types";
import type { Exact } from "./options";
import type {
  AzaJsonTransferFailure,
  AzaJsonTransferOptions,
  AzaJsonTransferStream,
} from "./transfer-types";
import { transferSignal } from "./transfer-settings";
import { decodeTransferChanges, transferProtocol } from "./transfer-wire";
import type { TransferWireCursor } from "./transfer-wire";

type Received = { readonly value: unknown };
type Decoded = AzaJsonResult<unknown, AzaJsonTransferFailure>;
const list = (value: unknown): value is readonly unknown[] => Array.isArray(value);

// Only complete, ordered frames publish a revision. A truncated frame keeps the last received
// reading separately from the transport failure; its source completion is never fabricated.
export const decodeUpdates = <
  Options extends AzaJsonTransferOptions | null | undefined = undefined,
>(
  source: AzaJsonChunkSource,
  options?: Exact<Options, AzaJsonTransferOptions>,
): AzaJsonTransferStream<unknown> => {
  const signal = transferSignal(options);
  const cursor: TransferWireCursor = { path: [] };
  let before: Received | undefined;
  let stopped: Received | undefined;
  let closed = false;
  let started = false;
  let count = 0;
  let decoder: TextDecoder | undefined;
  let parts: string[] = [];
  const failed = (failure: TransferValueFailure | AzaJsonStreamFailure): Decoded => {
    const received = stopped ?? before;
    stopped = undefined;
    return {
      ok: false,
      failure: { ...failure, ...(received === undefined ? {} : { lastUpdate: received }) },
    };
  };
  const invalid = (message: string, detail?: { readonly cause: unknown }): Decoded => {
    closed = true;
    return failed({ kind: "invalid-transfer-value", message, ...detail });
  };
  const frame = (text: string): Decoded | undefined => {
    let value: unknown;
    try {
      value = JSON.parse(text);
    } catch (cause) {
      return invalid("The transfer frame is not complete JSON.", { cause });
    }
    if (!list(value)) return invalid("A transfer frame must be an array.");
    if (!started) {
      if (value.length !== 1 || value[0] !== transferProtocol)
        return invalid("The stream does not begin with the supported transfer header.");
      started = true;
      return undefined;
    }
    if (value[0] !== count)
      return invalid("A transfer frame is missing, repeated or out of order.");
    if (value.length === 1) {
      closed = true;
      return undefined;
    }
    if (value.length !== 2)
      return invalid("The transfer frame has an unknown kind or invalid payload.");
    const changes = decodeTransferChanges(value[1], cursor);
    if (!changes.ok) {
      closed = true;
      return failed(changes.failure);
    }
    const result = applyTransferChanges(before, changes.value, protectTransferContainer);
    if (!result.ok) {
      closed = true;
      return failed(result.failure);
    }
    before = { value: result.value };
    count++;
    return result;
  };
  const recovery = () => {
    stopped = before;
    return {};
  };
  const driver: TransportDriver<Decoded> = {
    parser: {
      *end() {
        if (!closed) yield invalid("The transfer ended before its terminal frame.");
      },
      close() {
        closed = true;
        before = undefined;
        stopped = undefined;
        parts = [];
        decoder = undefined;
        cursor.path = [];
      },
    },
    *feedSlice(chunk) {
      let text: string;
      try {
        if (typeof chunk === "string") {
          text = (decoder?.decode() ?? "") + chunk;
          decoder = undefined;
        } else {
          decoder ??= new TextDecoder("utf-8", { fatal: true });
          text = decoder.decode(chunk, { stream: true });
        }
      } catch (cause) {
        yield invalid("The transfer contains invalid UTF-8.", { cause });
        return;
      }
      let offset = 0;
      while (offset < text.length) {
        const end = text.indexOf("\n", offset);
        if (end < 0) {
          if (offset < text.length) parts.push(text.slice(offset));
          break;
        }
        parts.push(text.slice(offset, end));
        const complete = parts.join("");
        parts = [];
        const result = frame(complete);
        if (result !== undefined) yield result;
        if (closed) return;
        offset = end + 1;
      }
    },
    summary: false,
    summarise: () => failed({ kind: "stream-closed" }),
    failed,
    closed: () => closed,
    abandoned: () => false,
    recoverOpen: recovery,
    recovery,
  };
  return driveItems(driver, source, signal);
};
