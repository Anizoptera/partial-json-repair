// SPDX-License-Identifier: Apache-2.0

/** Build and drive mutable per-stream parser state. */
import type { Delivery } from "./picks";
import { MODE_FRAGMENTS, MODE_STREAM } from "./stream-scalars";
import type {
  AzaJsonStreamParser,
  AzaJsonStreamItem,
  AzaJsonSnapshotResult,
  StreamBuild,
} from "./parser";
import type {
  Exact,
  Given,
  AzaJsonParserOptions,
  ResolvedOptions,
  AzaJsonStreamOnlyOptions,
  AzaJsonStreamParserOptions,
} from "./options";
import type { AzaJsonParser } from "./parser-configuration";
import { isParser, ParserConfiguration } from "./parser-configuration";
import { ownOption } from "./configuration-error";
import {
  RELEASED,
  bareFailure,
  matchesOf,
  outcomeAt,
  recovered,
  reportOf,
  shaped,
  snapshotRecord,
  type Outcome,
} from "./parser-outcome";
import { PositionMap } from "./positions";
import { acceptsRoot, noMatch } from "./root-filter";
import { createScanner } from "./scan";
import { ScanCursor } from "./scan-cursor";
import type { Limit, Verdict } from "./scan-diagnostics";
import type { Snapshotter } from "./snapshot";
import { exposeView, splitSignal, streamSettings } from "./stream-settings";
import { retainedUnits } from "./tree";
import type { AzaJsonStopSignal } from "./stop-signal";
import type { AzaJsonChunkSource, AzaJsonParsedStream } from "./transport";
import { describeInput, drive, isBytes } from "./transport";
import type {
  AzaJsonCloseFailure,
  AzaJsonCut,
  AzaJsonLimited,
  AzaJsonDiagnostics,
  AzaJsonFragment,
  AzaJsonRecovery,
  AzaJsonResult,
  AzaJsonStreamFailure,
  AzaJsonStreamSummary,
} from "./types";
import type { DecodedBytes } from "./utf8";
import { Utf8Decoder } from "./utf8";
import { recoverStream } from "./stream-recovery";
import { createManualDelivery } from "./manual-delivery";
import type { DeliveredRoot } from "./stream-recovery";

/**
 * Mints the mutable scan state for one stream, for the caller who has one stream and one
 * configuration. The state is one per stream, never shared.
 *
 * Invalid options throw a `TypeError` before any input is read (HLD); see `configurationError`.
 *
 * Many streams over the same configuration call `createStreamParser(parser, streamOptions)` instead,
 * which validates once. That is not a style preference: validating the parse options costs more
 * than minting the state, a visible share of a whole stream at LLM tool-call sizes, and
 * re-validating options that cannot have changed is the one thing the capability rule forbids
 * charging for.
 *
 * A separate controls argument preserves per-stream settings such as `view` without revalidating
 * the immutable parse configuration or retaining unrelated operations on the handle.
 */
export function createStreamParser<
  O extends AzaJsonParserOptions,
  S extends AzaJsonStreamOnlyOptions,
>(
  parser: AzaJsonParser<O>,
  options: Exact<S, AzaJsonStreamOnlyOptions>,
): AzaJsonStreamParser<O & S>;
export function createStreamParser<
  O extends AzaJsonParserOptions,
  S extends AzaJsonStreamOnlyOptions | undefined,
>(
  parser: AzaJsonParser<O>,
  options: Exact<S, AzaJsonStreamOnlyOptions>,
): AzaJsonStreamParser<O & Given<S>>;
export function createStreamParser<O extends AzaJsonParserOptions>(
  parser: AzaJsonParser<O>,
): AzaJsonStreamParser<O>;
export function createStreamParser<
  O extends AzaJsonParserOptions,
  S extends AzaJsonStreamOnlyOptions = never,
>(
  parser: AzaJsonParser<O>,
  options?: Exact<NoInfer<S>, AzaJsonStreamOnlyOptions>,
): AzaJsonStreamParser<O & S>;
export function createStreamParser<O extends AzaJsonStreamParserOptions>(
  options: Exact<O, AzaJsonStreamParserOptions>,
): AzaJsonStreamParser<O>;
export function createStreamParser<O extends AzaJsonStreamParserOptions | undefined>(
  options: Exact<O, AzaJsonStreamParserOptions>,
): AzaJsonStreamParser<Given<O>>;
export function createStreamParser<
  O extends AzaJsonStreamParserOptions = Record<never, never>,
>(): AzaJsonStreamParser<O>;
export function createStreamParser<O extends AzaJsonStreamParserOptions = never>(
  options?: Exact<NoInfer<O>, AzaJsonStreamParserOptions>,
): AzaJsonStreamParser<O>;
export function createStreamParser(
  options?: AzaJsonStreamParserOptions | AzaJsonParser,
  streamOptions?: AzaJsonStreamOnlyOptions,
): AzaJsonStreamParser {
  if (isParser(options)) {
    const state = ParserConfiguration.state(options);
    if (state.closed)
      return closedStreamParser(
        streamSettings(streamOptions, state.options).view,
        state.options.diagnostics,
      );
    if (state.observer === undefined) return buildStreamParser(streamOptions, state.options).parser;
    return state.observer
      .stream((cursorFor) => buildStreamParser(streamOptions, state.options, cursorFor))
      .parser();
  }
  return buildStreamParser(options).parser;
}

/**
 * Builds a stream parser and drives it over a source — the ONE mechanism behind every transport
 * door, so ordinary and configured `parseStream` calls differ only in
 * whether the parse options were already validated.
 *
 * `resolved` is what makes that difference: supplied, the parse options are not re-checked, which is
 * the whole point of holding a parser. Absent, this is the one-shot form.
 *
 * Invalid options throw before the source is touched (HLD): they are the caller's bug, not an
 * ending. Every way the stream itself can end short of its input is an item.
 */
export const driveStream = <O extends AzaJsonStreamParserOptions>(
  source: AzaJsonChunkSource,
  options?: O & { signal?: AzaJsonStopSignal },
  resolved?: ResolvedOptions,
): AzaJsonParsedStream<O> => {
  const [streamOptions, signal] = splitSignal(options);
  return drive(buildStreamParser<O>(streamOptions, resolved), source, signal);
};

/**
 * A stream that cannot start because its parser was released, as a one-item stream. Worded here
 * rather than by a driver because the failure is that no driver may be built.
 *
 * `snapshot` answers `undefined` — "no root exists" — which is what the type already means before
 * the first chunk and is exactly true here, permanently. Reporting the failure a second time through
 * that channel would need `SnapshotFailure` widened with a variant no live stream can ever produce,
 * taxing every healthy consumer to restate what the one item already said.
 */
const nothingToClose = (): Promise<AzaJsonResult<undefined, AzaJsonCloseFailure>> =>
  Promise.resolve({ ok: true, value: undefined });

/** Frozen once: a fixed-shape record, so this is O(1) and no caller pays per refusal. */
const noRootYet = /* @__PURE__ */ Object.freeze({ ok: true, value: undefined } as const);

export const rejectedStream = <O extends AzaJsonStreamParserOptions>(
  failure: AzaJsonStreamFailure,
  options: (O & { signal?: AzaJsonStopSignal }) | undefined,
  reported: ResolvedOptions["diagnostics"],
): AzaJsonParsedStream<O> => {
  // An async generator is async by protocol, not by awaiting: the interface `AzaJsonParsedStream` promises
  // is what forces the keyword here, and the body has one item and nothing to wait for.
  // oxlint-disable-next-line typescript/require-await
  const items = (async function* one(): AsyncGenerator<AzaJsonStreamItem<O>, void, undefined> {
    yield shaped(bareFailure(failure, reported));
  })();
  // Attached on the same condition the driver uses, so a refused stream carries exactly the members
  // a built one would have carried for these options.
  const requestedView = options === undefined ? undefined : ownOption(options, "view");
  const requestedPreview =
    options === undefined || requestedView != null ? undefined : ownOption(options, "preview");
  const feature =
    requestedView ??
    (requestedPreview == null || requestedPreview === false
      ? undefined
      : ownOption(requestedPreview, "view"));
  const viewed = exposeView(feature, () => noRootYet);
  return Object.assign(items, { close: nothingToClose }, viewed) as AzaJsonParsedStream<O>;
};

/**
 * The manual-stream twin of `rejectedStream`: a stream asked of a released parser. Every `feed` and
 * `end` answers `parser-closed`, the same typed answer every other verb of that parser gives, and
 * no scanner is built because nothing may be scanned.
 */
export const closedStreamParser = <O extends AzaJsonStreamParserOptions>(
  view: unknown,
  reported: ResolvedOptions["diagnostics"],
): AzaJsonStreamParser<O> => {
  const answer = (): IterableIterator<AzaJsonStreamItem<O>> =>
    [shaped<AzaJsonStreamItem<O>>(bareFailure({ kind: "parser-closed" }, reported))].values();
  const parser = { feed: answer, end: answer, close: () => RELEASED };
  return Object.assign(
    parser,
    exposeView(view, () => noRootYet),
  ) as AzaJsonStreamParser<O>;
};

export function buildStreamParser<O extends AzaJsonStreamParserOptions = Record<never, never>>(
  requested?: O,
  resolved?: ResolvedOptions,
  cursorFor?: (positionAt: PositionMap["positionAt"]) => ScanCursor,
): StreamBuild<O> {
  const {
    opts,
    view,
    summary,
    fragments,
    preview: previewFeature,
    pacing,
  } = streamSettings(requested, resolved);
  const reported = opts.diagnostics;
  /** Matches leave as they close: `occurrences`, or `fragments`, which implies it. */
  const eager = opts.occurrences || fragments;
  // Fragment contents leave before the root closes; source mappings must follow that ownership too.
  const positions = new PositionMap();
  const history = fragments ? opts.selection?.picks.openFragmentHistory?.(positions) : undefined;
  const positionAt = history?.positionAt ?? positions.positionAt;
  const scanCursor =
    cursorFor?.(positionAt) ??
    (fragments ? new ScanCursor(positionAt, undefined, "stream") : undefined);
  const scanner = createScanner(
    opts,
    positionAt,
    fragments ? MODE_FRAGMENTS : MODE_STREAM,
    scanCursor,
  );
  const views = view?.open(scanner);
  // Decoder state lives beside scan state so split characters survive and malformed provenance is
  // not erased before the scanner can attach its eventual value path.
  const decoder = new Utf8Decoder();
  const cursor = { repair: 0, error: 0 };
  /** Roots handed out as items, values and refusals alike; also the index of the root in progress. */
  let delivered = 0;
  /** Roots whose success or failure is relevant under the configured acceptance filter. */
  let matched = 0;
  /** First object candidate retained when required keys reject every root. */
  let compatible:
    | { recovered: AzaJsonRecovery; diagnostics: AzaJsonDiagnostics | undefined }
    | undefined;
  /** Recognised roots: every delivered one, plus a root a bound cut short. */
  let roots = 0;
  /** The last delivered root, kept for the view until the next root begins. */
  let last: DeliveredRoot | undefined;
  let closed = false;
  let abandoned = false;
  let disposed = false;
  let scanReleased = false;
  /** Ordinal of the next chunk `feed` receives; every chunk counts, an empty one included. */
  let chunkIndex = 0;
  /**
   * Bumped by everything that can change what `snapshot()` would answer: supplied input, every pull
   * of a drain, the end of a chunk or of the stream, and `close()`.
   */
  let revision = 0;
  /**
   * The last shared snapshot and the revision it was taken at. A pull with nothing new returns the
   * SAME object: a reactive store compares snapshots by identity (React's `useSyncExternalStore`
   * re-renders forever on a fresh object per call), and an unchanged view costs nothing to hand back.
   * `owned` is never reused, because its caller may have modified the previous copy.
   */
  let memo: { readonly revision: number; readonly result: AzaJsonSnapshotResult } | undefined;
  let closedSnapshot: (() => AzaJsonSnapshotResult) | undefined;

  const failed = (
    failure: AzaJsonStreamFailure,
    report?: AzaJsonDiagnostics,
  ): AzaJsonStreamItem<O> =>
    shaped<AzaJsonStreamItem<O>>(
      report === undefined
        ? bareFailure(failure, reported)
        : { ok: false, failure, diagnostics: report },
    );
  const one = (failure: AzaJsonStreamFailure): IterableIterator<AzaJsonStreamItem<O>> =>
    [failed(failure)].values();
  const none = (): IterableIterator<AzaJsonStreamItem<O>> =>
    ([] as AzaJsonStreamItem<O>[]).values();
  const drains = createManualDelivery<AzaJsonStreamItem<O>>(opts, {
    failed,
    halt: () => {
      halt();
    },
    close: () => {
      close();
    },
    closed: () => closed,
    pieceOf: (item) =>
      fragments && "ok" in item && item.ok ? (item.value as AzaJsonFragment).id : undefined,
    pieceEnded: (item) => (item as { value: AzaJsonFragment }).value.kind === "end",
  });
  // Only the imported selection feature can produce and shape match or fragment deliveries.
  const selection = scanner.selectionRoots;
  const piecewise = fragments ? selection?.fragmentDelivery?.fragmentPieces : undefined;
  const deliveryItem =
    selection === undefined
      ? undefined
      : (delivery: Delivery, report: AzaJsonDiagnostics | undefined): AzaJsonStreamItem<O> => {
          // Fragments describe scalar occurrences, so only a match receives value-completion facts.
          const outcome: Outcome<Delivery, AzaJsonStreamFailure, unknown> =
            "kind" in delivery
              ? delivery.kind === "non-scalar-selection"
                ? { ok: false, failure: delivery }
                : { ok: true, value: delivery }
              : selection.outcome(delivery, scanner);
          if (report !== undefined) outcome.diagnostics = report;
          return shaped<AzaJsonStreamItem<O>>(outcome);
        };
  function* deliveryItems(): Generator<AzaJsonStreamItem<O>> {
    if (deliveryItem === undefined) return;
    for (const delivery of scanner.deliveries()) {
      const parts = piecewise?.(delivery);
      if (parts === undefined)
        yield deliveryItem(
          delivery,
          reported === false ? undefined : reportOf(scanner, opts, reported, delivered, cursor),
        );
      else
        for (const part of parts) {
          if (closed) return;
          yield deliveryItem(
            part,
            reported === false ? undefined : reportOf(scanner, opts, reported, delivered, cursor),
          );
        }
    }
  }
  /**
   * The items a completed root contributes: its value, or under `select` its deliveries. A
   * refused root under final delivery carries its matches as `recovered` on the one failure item,
   * since they are not final; under `occurrences` they are source occurrences and leave as items
   * before the failure.
   */
  function* rootItems(value: unknown): Generator<AzaJsonStreamItem<O>> {
    const index = delivered;
    // Nothing reads a root once the next one is delivered: `last` carries what the view needs.
    scanner.releaseBefore(index, cursor);
    delivered++;
    roots++;
    const verdict = scanner.verdictAt(index);
    if (verdict === undefined && !acceptsRoot(scanner, index, opts)) {
      const selected = scanner.selecting ? matchesOf(scanner.deliveries()) : value;
      if (matched === 0 && compatible === undefined && scanner.rootInfoAt(index)?.object === true) {
        // Later roots release their scan logs; the fallback owns its report until acceptance.
        const diagnostics =
          reported === false ? undefined : reportOf(scanner, opts, reported, index, cursor);
        compatible = {
          recovered: recovered(selected, scanner.cutAt(index), scanner.limitedAt(index)),
          diagnostics,
        };
        scanner.build.heldContent =
          retainedUnits(selected) +
          (diagnostics === undefined ? 0 : diagnostics.repairs.length + diagnostics.errors.length);
        scanner.build.charge(0, scanner.spanAt(index).end);
      }
      return;
    }
    if (compatible !== undefined) {
      compatible = undefined;
      scanner.build.heldContent = undefined;
    }
    matched++;
    if (deliveryItem === undefined) {
      last = {
        value,
        index,
        verdict,
        cut: scanner.cutAt(index),
        limited: scanner.limitedAt(index),
      };
      yield shaped<AzaJsonStreamItem<O>>(outcomeAt(scanner, opts, index, value, cursor));
      return;
    }
    const deliveries = scanner.deliveries();
    if (verdict !== undefined && !eager) {
      const matches = matchesOf(deliveries);
      last = {
        value: matches,
        index,
        verdict,
        cut: scanner.cutAt(index),
        limited: scanner.limitedAt(index),
      };
      yield shaped<AzaJsonStreamItem<O>>(outcomeAt(scanner, opts, index, matches, cursor));
      return;
    }
    const report =
      reported === false ? undefined : reportOf(scanner, opts, reported, index, cursor);
    last = {
      value: matchesOf(deliveries),
      index,
      verdict,
      cut: scanner.cutAt(index),
      limited: scanner.limitedAt(index),
      ...(fragments ? {} : { unread: 0, diagnostics: report }),
    };
    // Publish the view before the first item; only delivery pieces, never the scalar, are sliced.
    for (const delivery of deliveries) {
      const parts = piecewise?.(delivery);
      if (parts === undefined) {
        if (last.unread !== undefined) last.unread++;
        yield deliveryItem(delivery, report);
      } else {
        let first = true;
        for (const part of parts) {
          if (closed) return;
          // Additional pieces must not multiply the original delivery's repair entries.
          const partReport = first
            ? report
            : reported === false
              ? undefined
              : reportOf(scanner, opts, reported, index, cursor);
          first = false;
          yield deliveryItem(part, partReport);
        }
      }
    }
    if (verdict !== undefined) {
      const refusal: Outcome<never, AzaJsonStreamFailure> = { ok: false, failure: verdict };
      if (report !== undefined) refusal.diagnostics = report;
      yield shaped<AzaJsonStreamItem<O>>(refusal);
    }
  }
  const releaseScan = (): void => {
    // Scan ownership can end while unread items still await delivery; disposal must not drop them.
    if (scanReleased) return;
    scanReleased = true;
    // Keep the requested recovery view, not the decoder and replay source that produced it.
    if (views !== undefined) {
      const state = {
        verdict: scanner.failure() ?? scanner.verdictAt(delivered),
        cut: scanner.cut(),
        limited: scanner.openLimited(),
      };
      views.detach();
      closedSnapshot = () => takeSnapshot(views, state);
    }
    scanner.close();
    // Outcomes and the detached view have captured their positions before history is released.
    positions.runs.length = 0;
    history?.clear();
    compatible = undefined;
    if (views === undefined) last = undefined;
    memo = undefined;
  };
  const stopRecovery = (
    open: AzaJsonRecovery | undefined,
  ): ReturnType<StreamBuild<O>["recovery"]> => {
    // Selection can return an empty list without an open root; it must not hide the fallback.
    // With no open tree, a between-items cut is idle; missing/string cuts still own scalar source.
    if (
      open === undefined ||
      (scanner.selecting &&
        !scanner.build.hasOpenRoot &&
        Array.isArray(open.value) &&
        open.value.length === 0 &&
        !open.complete &&
        open.cut.kind === "between")
    ) {
      if (compatible !== undefined) return compatible;
      open = undefined;
    }
    return {
      ...(open === undefined ? {} : { recovered: open }),
      ...(reported === false
        ? {}
        : { diagnostics: reportOf(scanner, opts, reported, delivered, cursor) }),
    };
  };
  /** A live prefix takes precedence; otherwise root filtering still owes its stored fallback. */
  const terminal = (limit: Limit, open: AzaJsonRecovery | undefined): AzaJsonStreamItem<O> => {
    closed = true;
    const held = stopRecovery(open);
    if (open !== undefined && held.recovered === open) roots++;
    const item = failed(
      { ...limit, ...(held.recovered === undefined ? {} : { recovered: held.recovered }) },
      held.diagnostics,
    );
    releaseScan();
    return item;
  };
  const summarise = (complete: boolean): AzaJsonStreamSummary => ({
    kind: "summary",
    complete,
    roots,
    matches: scanner.delivered(),
    unmatched: scanner.unmatched(),
  });
  // `complete` is whether the scanner read the whole source. Once every root is delivered,
  // "the root at index `delivered` was read to its end" holds exactly when nothing stopped the scan.
  const summaryItem = (): AzaJsonStreamItem<O> =>
    summarise(scanner.scanCompleteAt(delivered)) as unknown as AzaJsonStreamItem<O>;
  const supplyDecoded = (decoded: DecodedBytes): void => {
    for (const run of decoded.runs) {
      positions.add(decoded.start + run.start, run.chunk, "byte", run.byte, run.width);
    }
    scanner.supply(decoded.text, decoded.malformed);
    revision++;
  };
  const halt = (): AzaJsonResult<undefined, never> => {
    if (!closed) {
      abandoned = true;
      closed = true;
      revision++;
      scanner.releaseInput();
    }
    return RELEASED;
  };
  const close = (): AzaJsonResult<undefined, never> => {
    if (disposed) return RELEASED;
    disposed = true;
    // Capture the cut before halt releases input; terminal stops already detached their view.
    releaseScan();
    halt();
    drains.clear();
    return RELEASED;
  };
  /**
   * One root per pull. `exhausted` is set only by reaching the end of the body, so a consumer who
   * leaves the loop arrives in `finally` without it — and a drain left early closes the stream,
   * because the input it held is neither replayed nor resumed.
   */
  function* drain(
    ending: boolean,
    includeSummary = true,
  ): Generator<AzaJsonStreamItem<O>, void, undefined> {
    let exhausted = false;
    try {
      for (;;) {
        // `closed` can flip between pulls: `close()` during a drain ends it here.
        if (closed) break;
        const pulled = scanner.pull();
        revision++;
        if (pulled === undefined) break;
        const items = pulled.root === undefined ? deliveryItems() : rootItems(pulled.root.value);
        for (const item of items) {
          if (closed) break;
          yield item;
        }
        if (!ending && pulled.root !== undefined) {
          // Pending deliveries still need their root for cancellation; a drained root has no reader.
          scanner.releaseBefore(delivered, cursor);
          if (views === undefined) last = undefined;
        }
      }
      if (closed) {
        exhausted = true;
        return;
      }
      // A spent error budget ends at the token boundary. Finalize that prefix now: waiting for
      // source EOF would keep pulling input the scanner cannot read and withhold its failure.
      ending ||= scanner.stopped();
      revision++;
      let open: AzaJsonRecovery | undefined;
      if (ending) {
        const rest = scanner.end();
        open = rest.open;
        for (; delivered < rest.first + rest.values.length;) {
          for (const item of rootItems(rest.values[delivered - rest.first])) yield item;
        }
      } else scanner.finishChunk();
      // Established fragment roots need anchors, not history for delivered or unselected content.
      const valueStart = scanner.valueStart();
      if (
        history !== undefined &&
        scanCursor !== undefined &&
        scanner.build.picks?.delivery?.established() === true
      ) {
        history.retain(scanCursor.base - scanner.scalars.quoteReplayCarry, [
          valueStart,
          scanner.scalars.continuation?.open,
          ...(scanCursor.window.pinnedOffsets ?? []),
          scanCursor.window.inWord ? scanCursor.window.wordStart : undefined,
          scanCursor.window.inWord ? scanCursor.window.wordSpaceMark?.at : undefined,
          scanCursor.window.inNumber ? scanCursor.window.numberStart : undefined,
        ]);
      }
      // Other paths may still hold undecided occurrences whose spans need the full open range.
      let keep = 0;
      while (
        keep + 1 < positions.runs.length &&
        (positions.runs[keep + 1] as PositionMap["runs"][number]).start <= valueStart
      )
        keep++;
      if (keep > 0) positions.runs = positions.runs.slice(keep);
      const limit = scanner.failure();
      if (limit !== undefined) {
        // Only a bound hands back the open root, so only a bound builds it: its cut reads the token
        // still being read, and building it after every chunk made a long word quadratic.
        if (!fragments) {
          // Preserve a readable string prefix in the failure even without a requested live view.
          scanner.stopPending();
          open = scanner.recovery();
        } else if (!ending) open = scanner.recovery();
        // Occurrences that left before the bound are the caller's; what is still held is recovery.
        for (const item of deliveryItems()) yield item;
        yield terminal(limit, open);
        if (summary && includeSummary) yield summaryItem();
      } else if (ending) {
        // EOF recovery still serves transport source failures; its owner closes the scan afterwards.
        closed = true;
        if (delivered === 0)
          yield shaped<AzaJsonStreamItem<O>>(bareFailure({ kind: "no-json-found" }, reported));
        else if (matched === 0)
          yield failed(noMatch(opts, compatible?.recovered), compatible?.diagnostics);
        if (summary && includeSummary) yield summaryItem();
      }
      exhausted = true;
    } finally {
      if (!exhausted) halt();
    }
  }
  const settle = drains.settle;
  const start = drains.start;
  const closedAnswer = drains.closedAnswer;
  // Built from the view itself, so a stream without one has no `snapshot` to call at all.
  const readSnapshot = (viewer: Snapshotter): AzaJsonSnapshotResult => {
    if (closedSnapshot !== undefined) {
      if (view?.mode === "shared" && memo !== undefined) return memo.result;
      const result = closedSnapshot();
      if (view?.mode === "shared") memo = { revision, result };
      return result;
    }
    if (memo?.revision === revision) return memo.result;
    const result = takeSnapshot(viewer);
    if (view?.mode === "shared") memo = { revision, result };
    return result;
  };
  const snapshotOf = (viewer: Snapshotter) => (): AzaJsonSnapshotResult => {
    if (closedSnapshot === undefined) settle();
    return readSnapshot(viewer);
  };
  // Closed views reuse their cut record; an owned pull must also own this mutable metadata.
  const snapshotCut = (viewer: Snapshotter, cut: AzaJsonCut): AzaJsonCut =>
    viewer.finished(cut) as AzaJsonCut;
  const takeSnapshot = (
    viewer: Snapshotter,
    state?: {
      verdict: Verdict | Limit | undefined;
      cut: AzaJsonCut | undefined;
      limited: readonly AzaJsonLimited[] | undefined;
    },
  ): AzaJsonSnapshotResult => {
    const open = viewer.open();
    if (open !== undefined) {
      // A bound that ended the stream, or the verdict already standing against the root in progress
      // — under `STRICT` the first refusal stops the scan while the root is still open.
      const verdict =
        state === undefined ? (scanner.failure() ?? scanner.verdictAt(delivered)) : state.verdict;
      const live = state === undefined ? scanner.cut() : state.cut;
      // No cut: the root is finished, held only until a comma could start a list.
      const cut = live === undefined ? undefined : snapshotCut(viewer, live);
      const recovery = recovered(
        open,
        cut,
        state === undefined ? scanner.openLimited() : state.limited,
      );
      if (verdict !== undefined) return { ok: false, failure: { ...verdict, recovered: recovery } };
      return { ok: true, value: snapshotRecord(recovery, delivered) };
    }
    if (last === undefined) return { ok: true, value: undefined };
    const value = viewer.finished(last.value);
    const cut = last.cut === undefined ? undefined : snapshotCut(viewer, last.cut);
    const recovery = recovered(value, cut, last.limited);
    if (last.verdict !== undefined)
      return { ok: false, failure: { ...last.verdict, recovered: recovery } };
    return { ok: true, value: snapshotRecord(recovery, last.index) };
  };

  const snapshot = views === undefined ? undefined : snapshotOf(views);
  const access = snapshot === undefined ? undefined : exposeView(view, snapshot);
  // The drain already owns progress; settling it here would reenter the running generator.
  const preview =
    views === undefined
      ? undefined
      : previewFeature?.create(
          () => readSnapshot(views),
          () => delivered,
          pacing?.publicationMilliseconds,
          view?.publicationKind,
        );

  const feedSlice = (
    chunk: string | Uint8Array,
    sourceOffset: number,
    finalSlice: boolean,
    manualFeed = false,
  ): IterableIterator<AzaJsonStreamItem<O>> => {
    settle();
    if (closed) return closedAnswer();
    const index = chunkIndex;
    if (finalSlice) chunkIndex++;
    if (typeof chunk === "string") {
      if (chunk.length === 0) return none();
      // Only a byte chunk can leave a sequence pending or the byte-order mark undecided; flush that
      // before the text. The first text chunk settles the mark, so later ones skip the flush.
      if (!decoder.idle) {
        supplyDecoded(decoder.decode(new Uint8Array(0), index, true));
      }
      positions.add(decoder.decoded, index, "utf16", sourceOffset, 1);
      decoder.advance(chunk);
      scanner.supply(chunk);
      revision++;
    } else {
      supplyDecoded(decoder.decode(chunk, index, false, sourceOffset));
    }
    // The transport emits its terminal summary after upstream cleanup; manual drains own theirs.
    const values = () => drain(false, manualFeed);
    if (preview === undefined) return start(values);
    // The validated feature is present here; its snapshot uses the same selection as the drain.
    return start(function* withPreview() {
      yield* values();
      // Settling clears the pending drain; obsolete previews need no copy.
      if (closed || !drains.pending) return;
      // Push callers own the next feed; pull streams can coalesce while their source is ready.
      const update = preview.update(manualFeed);
      if (update !== undefined) {
        yield update;
        preview.resume();
      }
    } as typeof values);
  };
  const parser = {
    // A string chunk flushes an incomplete byte sequence first: those bytes arrived earlier, and a
    // string cannot supply their continuation without reordering two source channels.
    feed(chunk: string | Uint8Array): IterableIterator<AzaJsonStreamItem<O>> {
      settle();
      if (closed) return closedAnswer();
      if (typeof chunk !== "string" && !isBytes(chunk)) {
        return one({ kind: "invalid-input", received: describeInput(chunk) });
      }
      return feedSlice(chunk, 0, true, true);
    },
    end(): IterableIterator<AzaJsonStreamItem<O>> {
      settle();
      if (closed) return closedAnswer();
      supplyDecoded(decoder.decode(new Uint8Array(0), chunkIndex, true));
      return start(() => drain(true));
    },
    close,
  };
  // The member exists only when a view does: a stream built without one must not carry a method
  // whose every call would fail, and the type already says it is absent.
  const build: StreamBuild<O> = {
    parser: (access === undefined ? parser : { ...parser, ...access }) as AzaJsonStreamParser<O>,
    view: access,
    feedSlice,
    workMilliseconds: pacing?.workMilliseconds,
    // Both routes use this stream's validated feature and selected snapshot type.
    previewWait: preview?.wait as StreamBuild<O>["previewWait"],
    summary,
    summarise: (complete) => summarise(complete) as AzaJsonStreamItem<O>,
    closed: () => closed,
    abandoned: () => abandoned,
    failed,
    recovery: (pending) => {
      return recoverStream(scanner, fragments, last, stopRecovery, pending);
    },
    recoverOpen: () => {
      const open = delivered;
      const result: ReturnType<StreamBuild<O>["recoverOpen"]> = {};
      for (const item of parser.end()) {
        if ("kind" in item) continue;
        // The emitted report survives after finishing the drain releases scanner diagnostics.
        if (reported !== false && "diagnostics" in item) result.diagnostics ??= item.diagnostics;
        if (!item.ok) {
          const held = "recovered" in item.failure ? item.failure.recovered : undefined;
          if (held !== undefined) {
            result.recovered = held;
            return result;
          }
        } else if (!scanner.selecting) {
          result.recovered = recovered(
            item.value,
            "cut" in item ? item.cut : undefined,
            "limited" in item ? item.limited : undefined,
          );
          return result;
        }
      }
      // A selected root drains as one item per match; `last` holds them all with the root's cut.
      if (scanner.selecting && last?.index === open)
        result.recovered = recovered(last.value, last.cut, last.limited);
      return result;
    },
  };
  return build;
}
