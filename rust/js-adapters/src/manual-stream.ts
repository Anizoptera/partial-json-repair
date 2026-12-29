// SPDX-License-Identifier: Apache-2.0

import { createManualDelivery } from "../../../src/manual-delivery";
import { bareFailure, RELEASED } from "../../../src/parser-outcome";
import { cloneJson } from "../../../src/tree";
import { describeInput, isBytes } from "../../../src/transport";
import type { ResolvedOptions } from "../../../src/options";
import type {
  AzaJsonCleanupFailure,
  AzaJsonConfigurationFailure,
  AzaJsonInput,
  AzaJsonResult,
  AzaJsonStreamFailure,
} from "../../../src/types";
import type { AzaJsonEngineStream } from "./engine-parser";
import type {
  EngineBoundaryFailure,
  EngineStreamItem,
  EngineSnapshotOutcome,
  EngineUnsupportedOption,
} from "./engine-wire";
import type { EngineStreamOptions } from "./engine-configuration";
import { createEnginePreview } from "./engine-preview";
import type { EngineStreamControls, EngineStreamDelivery } from "./engine-preview";

// Configuration failure owns no input or foreign handle; callers still receive the manual API.
export function rejectedManualEngineStream(
  failure:
    | AzaJsonStreamFailure
    | AzaJsonConfigurationFailure
    | EngineBoundaryFailure
    | EngineUnsupportedOption,
  settings: ResolvedOptions,
  mode: EngineStreamOptions,
) {
  const answer = () => [bareFailure(failure, settings.diagnostics)].values();
  return {
    closed: true,
    feed: answer,
    end: answer,
    close: () => RELEASED,
    [Symbol.dispose]: () => {},
    ...(mode.view === undefined
      ? {}
      : { snapshot: () => ({ ok: true, value: undefined }) as const }),
  };
}

// Foreign code owns recovery; the shared manual driver owns unread results and their limits.
// Keep one active native cursor, never a TS scanner or an eager array masquerading as a drain.
export function manualEngineStream(
  stream: AzaJsonEngineStream,
  settings: ResolvedOptions,
  mode: EngineStreamOptions,
  release: () => void,
  controls?: EngineStreamControls,
) {
  const pull = stream.pull;
  if (pull === undefined)
    throw new Error("The selected engine did not provide its requested pull cursor.");
  let closed = false;
  let disposed = false;
  let released: AzaJsonResult<undefined, AzaJsonCleanupFailure> | undefined;
  let heldView: EngineSnapshotOutcome | undefined;
  let revision = 0;
  let memo: { revision: number; value: EngineSnapshotOutcome } | undefined;

  const releaseHandle = (): AzaJsonResult<undefined, AzaJsonCleanupFailure> => {
    if (released !== undefined) return released;
    try {
      release();
      released = RELEASED;
    } catch (cause) {
      released = { ok: false, failure: { kind: "cleanup-failed", cause } };
    }
    return released;
  };
  const holdView = () => {
    if (heldView === undefined && stream.snapshot !== undefined) heldView = stream.snapshot();
  };
  const halt = () => {
    closed = true;
    holdView();
    releaseHandle();
  };
  const close = () => {
    if (!disposed) {
      disposed = true;
      holdView();
      closed = true;
      drains.clear();
    }
    return releaseHandle();
  };
  const preview = createEnginePreview(stream, controls, settings);
  const drains = createManualDelivery<EngineStreamDelivery>(settings, {
    failed: (failure) => bareFailure(failure, settings.diagnostics),
    halt,
    close: () => {
      close();
    },
    closed: () => closed || stream.closed,
    ...(mode.fragments
      ? {
          pieceOf: fragmentId,
          pieceEnded: (item: EngineStreamDelivery) => fragmentValue(item)?.kind === "end",
        }
      : {}),
  });

  const read = function* (
    ack: EngineStreamItem[],
    publishPreview: boolean,
  ): Generator<EngineStreamDelivery, void, undefined> {
    let exhausted = false;
    try {
      yield* ack;
      while (!closed && !stream.closed) {
        const items = pull();
        revision++;
        if (items.length === 0) break;
        yield* items;
      }
      // Settling an older drain must discard its obsolete preview, not retain it as a result.
      if (publishPreview && !closed && !stream.closed && drains.pending) {
        const update = preview?.update(true);
        if (update !== undefined) {
          yield update;
          preview?.resume();
        }
      }
      exhausted = true;
      if (stream.closed) {
        closed = true;
        holdView();
        const cleanup = releaseHandle();
        if (!cleanup.ok) yield bareFailure(cleanup.failure, settings.diagnostics);
      }
    } finally {
      if (!exhausted) halt();
    }
  };

  return {
    get closed() {
      return closed || stream.closed;
    },
    feed(input: AzaJsonInput) {
      drains.settle();
      if (closed || stream.closed) return drains.closedAnswer();
      if (typeof input !== "string" && !isBytes(input))
        return [
          bareFailure(
            { kind: "invalid-input", received: describeInput(input) },
            settings.diagnostics,
          ),
        ].values();
      revision++;
      return drains.start(() =>
        read(stream.feed(input), typeof input !== "string" || input.length > 0),
      );
    },
    end() {
      drains.settle();
      if (closed || stream.closed) return drains.closedAnswer();
      return drains.start(() => read(stream.end(), false));
    },
    close,
    [Symbol.dispose]: () => {
      close();
    },
    ...(mode.view === undefined
      ? {}
      : {
          snapshot() {
            drains.settle();
            if (heldView !== undefined) {
              // The decoder already established this envelope; clone JSON state to preserve exact leaves,
              // undefined and independent owned metadata after its foreign handle has been released.
              return mode.view === "owned"
                ? (cloneJson(heldView) as EngineSnapshotOutcome)
                : heldView;
            }
            if (mode.view !== "owned" && memo?.revision === revision) return memo.value;
            const value = stream.snapshot?.();
            if (value === undefined)
              throw new Error("The engine omitted its requested snapshot reader.");
            if (mode.view !== "owned") memo = { revision, value };
            return value;
          },
        }),
  };
}

// The wire decoder owns event validation; unread accounting needs only occurrence identity and end.
function fragmentValue(item: EngineStreamDelivery) {
  if (!("ok" in item) || !item.ok) return undefined;
  const value = item.value;
  return typeof value === "object" && value !== null && "kind" in value ? value : undefined;
}

function fragmentId(item: EngineStreamDelivery): number | undefined {
  const value = fragmentValue(item);
  return value !== undefined && "id" in value && typeof value.id === "number"
    ? value.id
    : undefined;
}
