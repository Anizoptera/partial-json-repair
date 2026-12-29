// SPDX-License-Identifier: Apache-2.0

import type { ResolvedOptions } from "./options";
import type { AzaJsonDiagnostics, AzaJsonStreamFailure } from "./types";
import { retainedUnits } from "./tree";

// Recovered values and failure payloads remain caller-defined; queue ownership reads only this envelope.
type ManualItem =
  | {
      readonly ok: true;
      readonly value: unknown;
      readonly diagnostics?: AzaJsonDiagnostics | undefined;
    }
  | {
      readonly ok: false;
      readonly failure: {
        readonly kind: string;
        readonly recovered?: { readonly value: unknown } | undefined;
      };
      readonly diagnostics?: AzaJsonDiagnostics | undefined;
    }
  | { readonly kind: string | symbol };

const itemUnits = (item: ManualItem): number => {
  if (!("ok" in item)) return 1;
  if (item.ok) return retainedUnits(item.value);
  const held = item.failure.recovered;
  return held === undefined ? 1 : retainedUnits(held.value);
};

// An unstarted generator skips finally. The public handle owns cleanup and drops completed frames;
// its prototype keeps native Iterator helpers without pretending to have a generator brand.
const ownDrain = <Item>(
  iterator: Generator<Item, void, undefined> | undefined,
  close: () => void,
  prototype: object,
): IterableIterator<Item> => {
  let started = false;
  const handle: IterableIterator<Item, unknown, unknown> = {
    next() {
      started = true;
      if (iterator === undefined) return { done: true, value: undefined };
      try {
        const step = iterator.next();
        if (step.done === true) iterator = undefined;
        return step;
      } catch (cause) {
        iterator = undefined;
        throw cause;
      }
    },
    return(value?: unknown) {
      try {
        if (!started) close();
        iterator?.return();
        return { done: true, value };
      } finally {
        iterator = undefined;
      }
    },
    throw(cause?: unknown) {
      try {
        if (!started) close();
        iterator?.throw(cause);
        throw cause;
      } finally {
        iterator = undefined;
      }
    },
    [Symbol.iterator]() {
      return this;
    },
  };
  Object.setPrototypeOf(handle, prototype);
  return handle;
};

// Scanner and foreign-engine drivers share exactly-once delivery, unread bounds and abandonment.
// Pulling one result stays lazy; only feed/end/snapshot settle an older unfinished drain.
export function createManualDelivery<Item extends ManualItem>(
  opts: Pick<ResolvedOptions, "maxRetained" | "failFast">,
  {
    failed,
    halt,
    close,
    closed,
    pieceOf = () => undefined,
    pieceEnded = () => false,
  }: {
    failed: (failure: AzaJsonStreamFailure) => Item;
    halt: () => void;
    close: () => void;
    closed: () => boolean;
    pieceOf?: (item: Item) => number | undefined;
    pieceEnded?: (item: Item) => boolean;
  },
) {
  let pendingDrain: Generator<Item, void, undefined> | undefined;
  const unread: ({ readonly item: Item; readonly units: number } | undefined)[] = [];
  let unreadHead = 0;
  let unreadUnits = 0;
  let unreadDropped = 0;
  // Dropping a fragment start also drops its later pieces through end; partial occurrences lie.
  const droppedPieces = new Set<number>();
  let unreadStop: Item | undefined;
  let disposed = false;

  const settle = (): void => {
    const rest = pendingDrain;
    pendingDrain = undefined;
    if (rest === undefined) return;
    // An unread report is retained with its result (HLD: input buffering alone does not bound
    // reports). One root's matches share one report object, so it is charged once.
    let charged: AzaJsonDiagnostics | undefined;
    for (let next = rest.next(); next.done !== true; next = rest.next()) {
      const report = "diagnostics" in next.value ? next.value.diagnostics : undefined;
      const units =
        itemUnits(next.value) +
        (report === undefined || report === charged
          ? 0
          : report.repairs.length + report.errors.length);
      charged = report ?? charged;
      // Compact only after at least half was consumed: delivery stays amortized constant time,
      // and interleaved feeds cannot grow an array of cleared slots without bound.
      if (unreadHead > 0 && 2 * unreadHead >= unread.length) {
        unread.copyWithin(0, unreadHead);
        unread.length -= unreadHead;
        unreadHead = 0;
      }
      const id = pieceOf(next.value);
      if (id !== undefined && droppedPieces.has(id)) {
        // The rest of an occurrence whose start went: a lone later piece would be wrong text.
        if (pieceEnded(next.value)) droppedPieces.delete(id);
        continue;
      }
      unread.push({ item: next.value, units });
      unreadUnits += units;
      // By default the oldest results go, never a failure: their reason is what a caller must keep.
      while (!opts.failFast && unreadUnits > opts.maxRetained) {
        const oldest = unread[unreadHead];
        // Failures and the summary are never dropped: each is the only copy of what it says.
        if (oldest === undefined || !("ok" in oldest.item) || !oldest.item.ok) break;
        unreadDropped++;
        const oldestId = pieceOf(oldest.item);
        if (oldestId === undefined) {
          unread[unreadHead++] = undefined;
          unreadUnits -= oldest.units;
          continue;
        }
        // A fragment piece goes only with its whole occurrence: held pieces now, later ones as they
        // arrive (above), through its `end`.
        let ended = false;
        const kept: typeof unread = [];
        for (let i = unreadHead; i < unread.length; i++) {
          const held = unread[i];
          if (held === undefined) continue;
          if (pieceOf(held.item) === oldestId) {
            unreadUnits -= held.units;
            ended ||= pieceEnded(held.item);
          } else {
            kept.push(held);
          }
        }
        unread.length = 0;
        for (const held of kept) unread.push(held);
        unreadHead = 0;
        if (!ended) droppedPieces.add(oldestId);
      }
      if (unreadHead === unread.length) {
        unread.length = 0;
        unreadHead = 0;
      }
      if (unreadUnits > opts.maxRetained) {
        unreadStop = failed({ kind: "limit-reached", resource: "unread", limit: opts.maxRetained });
        rest.return();
        halt();
        return;
      }
    }
  };
  function* deliver(
    own: Generator<Item, void, undefined> | undefined,
  ): Generator<Item, void, undefined> {
    let exhausted = false;
    try {
      // The queue is re-read before every pull of `own`: a `snapshot()` or `feed()` between two reads
      // of this iterator may have settled the rest of `own` into the queue, in order.
      for (;;) {
        if (disposed) break;
        if (unreadDropped > 0) {
          const count = unreadDropped;
          unreadDropped = 0;
          yield failed({ kind: "unread-dropped", count, limit: opts.maxRetained });
          continue;
        }
        const held = unread[unreadHead];
        if (held !== undefined) {
          unread[unreadHead++] = undefined;
          if (unreadHead === unread.length) {
            unread.length = 0;
            unreadHead = 0;
          }
          unreadUnits -= held.units;
          yield held.item;
          continue;
        }
        if (unreadStop !== undefined) {
          const stop = unreadStop;
          unreadStop = undefined;
          yield stop;
          break;
        }
        const next = own?.next();
        if (next === undefined || next.done === true) {
          if (pendingDrain === own) pendingDrain = undefined;
          break;
        }
        // A terminal drain has no more input work; retain its summary, not its suspended scan frame.
        if (closed() && pendingDrain === own) settle();
        yield next.value;
      }
      exhausted = true;
    } finally {
      if (!exhausted) {
        own?.return();
        close();
      }
    }
  }
  const iteratorPrototype = Object.getPrototypeOf(
    Object.getPrototypeOf(deliver.prototype as object),
  ) as object;
  // The driver settles before attaching input; this starts only its new drain.
  const start = (own: () => Generator<Item, void, undefined>): IterableIterator<Item> => {
    pendingDrain = own();
    return ownDrain(deliver(pendingDrain), close, iteratorPrototype);
  };
  /**
   * After the stream closed, whatever is still held — values from an unread drain and the stop that
   * ended it — goes to the next caller; only then does the stream answer `stream-closed`.
   */
  const closedAnswer = (): IterableIterator<Item> =>
    unreadHead < unread.length || unreadDropped > 0 || unreadStop !== undefined
      ? ownDrain(deliver(undefined), close, iteratorPrototype)
      : [failed({ kind: "stream-closed" })].values();

  return {
    settle,
    start,
    closedAnswer,
    get pending() {
      return pendingDrain !== undefined;
    },
    clear() {
      disposed = true;
      const rest = pendingDrain;
      pendingDrain = undefined;
      unread.length = 0;
      unreadHead = 0;
      unreadUnits = 0;
      unreadDropped = 0;
      unreadStop = undefined;
      droppedPieces.clear();
      rest?.return();
    },
  };
}
