// SPDX-License-Identifier: Apache-2.0

import { driveItems } from "../../../src/transport";
import type { AzaJsonChunkSource, DrivenStream } from "../../../src/transport";
import type { TransportDriver } from "../../../src/transport-driver";
import type { AzaJsonStopSignal } from "../../../src/stop-signal";
import type { ResolvedOptions } from "../../../src/options";
import type {
  AzaJsonCleanupFailure,
  AzaJsonDiagnostics,
  AzaJsonMatch,
  AzaJsonRecovery,
  AzaJsonResult,
} from "../../../src/types";
import { bareFailure, recovered } from "../../../src/parser-outcome";
import { cloneJson } from "../../../src/tree";
import type { AzaJsonEngineStream } from "./engine-parser";
import type { EngineStreamOptions } from "./engine-configuration";
import type { EngineSnapshotOutcome, EngineStreamItem } from "./engine-wire";
import { isEngineMatch as match } from "./engine-wire";
import { createEnginePreview } from "./engine-preview";
import type { EngineStreamControls, EngineStreamDelivery } from "./engine-preview";

type Recovery = ReturnType<TransportDriver<EngineStreamDelivery>["recovery"]>;
export type AzaJsonEngineSource = DrivenStream<EngineStreamDelivery> & {
  snapshot?: () => EngineSnapshotOutcome;
};

export function rejectedEngineSource(
  item: EngineStreamItem,
  options?: EngineStreamOptions,
): AzaJsonEngineSource {
  // A rejected configuration never acquires its source; retain the ordinary iterator/close surface.
  // oxlint-disable-next-line require-await -- Async iteration is the caller protocol; rejection needs no host work.
  const items = (async function* () {
    yield item;
  })();
  const closed = Promise.resolve({ ok: true as const, value: undefined });
  return Object.assign(
    items,
    {
      close: () => closed,
    },
    options?.view === undefined
      ? undefined
      : { snapshot: (): EngineSnapshotOutcome => ({ ok: true, value: undefined }) },
  );
}

// Foreign engines own parsing; the shared transport alone owns pulls, scheduling and source cleanup.
export function driveEngineStream(
  stream: AzaJsonEngineStream,
  settings: ResolvedOptions,
  options: EngineStreamOptions | undefined,
  source: AzaJsonChunkSource,
  signal?: AzaJsonStopSignal,
  controls?: EngineStreamControls,
): AzaJsonEngineSource {
  let queue: (EngineStreamItem | undefined)[] = [];
  let cursor = 0;
  let abandoned = false;
  let cancelled = false;
  let released: AzaJsonResult<undefined, AzaJsonCleanupFailure> | undefined;
  let recoveryFailure: AzaJsonCleanupFailure | undefined;
  let summary: EngineStreamItem | undefined;
  let view: EngineSnapshotOutcome | undefined;
  let sharedReading: EngineSnapshotOutcome | undefined;
  const selecting = settings.selection?.select !== undefined;
  const fragments = options?.fragments !== undefined && options.fragments !== false;
  const summaryRequested = options?.summary === true;
  const viewMode = options?.view;
  const deliveredSelectors = summaryRequested && selecting ? new Set<number>() : undefined;
  let deliveredMatches = 0;
  let inFlight: EngineStreamItem | undefined;
  // A buffered native success counts when iteration or failed recovery actually transfers it.
  const delivered = (item: EngineStreamItem | undefined): void => {
    if (deliveredSelectors === undefined || item === undefined || !("ok" in item) || !item.ok)
      return;
    const value = item.value;
    const selectors = fragments
      ? typeof value === "object" &&
        value !== null &&
        "kind" in value &&
        value.kind === "start" &&
        "selectors" in value &&
        Array.isArray(value.selectors)
        ? value.selectors
        : undefined
      : match(value)
        ? value.selectors
        : undefined;
    if (selectors === undefined) return;
    deliveredMatches++;
    for (const selector of selectors) deliveredSelectors.add(selector);
  };

  function* drain(items: EngineStreamItem[]): IterableIterator<EngineStreamItem> {
    queue = items;
    cursor = 0;
    try {
      while (cursor < queue.length) {
        const item = queue[cursor];
        queue[cursor++] = undefined;
        if (item !== undefined) {
          inFlight = item;
          yield item;
          inFlight = undefined;
          delivered(item);
        }
      }
    } finally {
      abandoned = cursor < queue.length;
      if (!abandoned) {
        queue = [];
        cursor = 0;
      }
    }
  }

  const collect = (pending: EngineStreamDelivery | undefined, tail: Recovery): Recovery => {
    if (fragments) return tail;
    let first: AzaJsonRecovery | undefined;
    let report: AzaJsonDiagnostics | undefined;
    let root: number | undefined;
    const matches: AzaJsonMatch[] = [];
    const take = (item: EngineStreamDelivery): void => {
      if (first !== undefined && matches.length === 0) return;
      if (!("ok" in item)) return;
      report ??= item.diagnostics;
      if (!item.ok) {
        if (item.failure.kind === "engine-protocol-failed")
          recoveryFailure ??= { kind: "cleanup-failed", cause: item.failure };
        if ("recovered" in item.failure) first ??= item.failure.recovered;
      } else if (!selecting) first ??= recovered(item.value, item.cut, item.limited);
      else if (match(item.value)) {
        root ??= item.value.valueIndex;
        if (item.value.valueIndex === root) {
          delivered(item);
          matches.push(item.value);
          first ??= recovered(matches, item.cut, item.limited);
        }
      }
    };
    if (pending !== undefined) take(pending);
    for (; cursor < queue.length; cursor++) {
      const item = queue[cursor];
      queue[cursor] = undefined;
      if (item !== undefined) take(item);
    }
    queue = [];
    cursor = 0;
    inFlight = undefined;
    // Eager selection can split one root between an encoded batch and its stopped open prefix.
    if (matches.length !== 0 && Array.isArray(tail.recovered?.value)) {
      const previous = matches.length;
      for (const value of tail.recovered.value)
        if (match(value) && value.valueIndex === root) matches.push(value);
      if (matches.length !== previous && tail.recovered !== undefined)
        first = recovered(matches, tail.recovered.cut, tail.recovered.limited);
    }
    return {
      ...(first === undefined ? tail : { recovered: first }),
      diagnostics: report ?? tail.diagnostics,
    };
  };

  const saveView = (): void => {
    if (view === undefined && stream.snapshot !== undefined) view = stream.snapshot();
  };
  const snapshot = (): EngineSnapshotOutcome => {
    if (viewMode !== "owned" && sharedReading !== undefined) return sharedReading;
    const current = released === undefined ? stream.snapshot?.() : view;
    if (current === undefined) return { ok: true, value: undefined };
    if (viewMode !== "owned") sharedReading = current;
    if (released === undefined || viewMode !== "owned") return current;
    // Decoded protocol data and exact-number leaves survive cloneJson; cached owned metadata must copy too.
    return cloneJson(current) as EngineSnapshotOutcome;
  };
  const close = (): AzaJsonResult<undefined, AzaJsonCleanupFailure> => {
    if (released !== undefined) return released;
    saveView();
    if (summaryRequested) summary ??= stream.summary?.();
    queue = [];
    cursor = 0;
    inFlight = undefined;
    const failure = (cause: unknown): AzaJsonResult<undefined, AzaJsonCleanupFailure> => ({
      ok: false,
      failure: {
        kind: "cleanup-failed",
        cause:
          recoveryFailure === undefined
            ? cause
            : new AggregateError(
                [recoveryFailure.cause, cause],
                "Engine recovery and release failed",
              ),
      },
    });
    try {
      const result = stream.close();
      released =
        result === false
          ? failure(new Error("Engine stream release failed"))
          : recoveryFailure === undefined
            ? { ok: true, value: undefined }
            : { ok: false, failure: recoveryFailure };
    } catch (cause) {
      released = failure(cause);
    }
    return released;
  };
  const preview = createEnginePreview(stream, controls, settings);
  const feedSlice: TransportDriver<EngineStreamDelivery>["feedSlice"] =
    preview === undefined
      ? (chunk, offset, final) => {
          sharedReading = undefined;
          return drain(stream.feedSlice(chunk, offset, final));
        }
      : function* (chunk, offset, final) {
          sharedReading = undefined;
          yield* drain(stream.feedSlice(chunk, offset, final));
          if (abandoned || stream.closed || chunk.length === 0) return;
          const update = preview?.update(false);
          if (update !== undefined) {
            yield update;
            preview?.resume();
          }
        };
  const driver: TransportDriver<EngineStreamDelivery> = {
    workMilliseconds: controls?.pacing?.workMilliseconds,
    previewWait: preview?.wait,
    parser: {
      end: () => {
        sharedReading = undefined;
        return drain(stream.end());
      },
      close,
    },
    feedSlice,
    summary: summaryRequested,
    summarise: (complete) => {
      const item = summary ?? stream.summary?.();
      return item === undefined
        ? bareFailure(
            { kind: "engine-protocol-failed", reason: "malformed-response" },
            settings.diagnostics,
          )
        : "kind" in item
          ? {
              ...item,
              complete: complete && item.complete,
              ...(deliveredSelectors === undefined
                ? {}
                : {
                    matches: deliveredMatches,
                    unmatched: (settings.selection?.select?.spelled ?? []).flatMap((_, index) =>
                      deliveredSelectors.has(index) ? [] : [index],
                    ),
                  }),
            }
          : item;
    },
    failed: (failure, report) => ({
      ...bareFailure(failure, settings.diagnostics),
      ...(report === undefined ? {} : { diagnostics: report }),
    }),
    closed: () => stream.closed,
    abandoned: () => cancelled || abandoned,
    recoverOpen: () => {
      const tail = stream.end();
      // Append without copying the retained batch; the transport has exhausted its feed drain.
      for (const item of tail) queue.push(item);
      return collect(undefined, {});
    },
    recovery: (pending) => {
      // A native batch is decoded before transport delivery; only acknowledged items count.
      if (pending === undefined) delivered(inFlight);
      inFlight = undefined;
      saveView();
      cancelled = !stream.closed;
      const stopped = stream.stop();
      if (stopped.failure.kind !== "aborted")
        recoveryFailure = { kind: "cleanup-failed", cause: stopped.failure };
      const tail =
        stopped.failure.kind === "aborted"
          ? {
              ...(stopped.failure.recovered === undefined
                ? {}
                : { recovered: stopped.failure.recovered }),
              diagnostics: stopped.diagnostics,
            }
          : {};
      return collect(pending, tail);
    },
    view: stream.snapshot === undefined ? undefined : { snapshot },
  };
  return driveItems(driver, source, signal);
}
