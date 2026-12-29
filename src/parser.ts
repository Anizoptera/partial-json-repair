// SPDX-License-Identifier: Apache-2.0

/**
 * Outcome types and per-stream state keep status outside recovered data.
 * Reusable configuration has a separate lifetime: overrides affect one operation, while scan
 * state and counters belong to their own owners so later calls cannot change earlier outcomes.
 *
 * **Every outcome is `{ ok, value }` or `{ ok, failure }`, and the report is a separate field.**
 * Status outside the data means `{"ok":false}` parses to a success holding that object; a report
 * outside the value means asking for one changes nothing about how the data is read. Recovered data
 * on failure sits INSIDE the failure, so a refused or stopped root can never be mistaken for a
 * finished one.
 */

import type { AzaJsonParserOptions, AzaJsonStreamParserOptions } from "./options";
import type { ViewAccess } from "./snapshot";
import type {
  AzaJsonFragment,
  AzaJsonSourceFragment,
  AzaJsonSourceFragmentsFeature,
  AzaJsonSelectFeature,
  AzaJsonMatch,
  OptionOf,
  AzaJsonParseFailure,
  AzaJsonRepairFailure,
  AzaJsonReportable,
  AzaJsonCompleted,
  AzaJsonResult,
  AzaJsonSelected,
  AzaJsonShaped,
  AzaJsonSnapshot,
  AzaJsonSnapshotFailure,
  AzaJsonSpan,
  AzaJsonStreamFailure,
  AzaJsonStreamSummary,
  AzaJson,
  AzaJsonViewFeature,
  AzaJsonRecovery,
  AzaJsonDiagnostics,
  AzaJsonPreviewFeature,
  AzaJsonSchedulingFailure,
} from "./types";
export type { AzaJsonParser } from "./parser-configuration";
export { initParser } from "./parser-configuration";
export { createStreamParser, driveStream } from "./parser-stream";

/**
 * A single-value verb's success: `more: true` when the input holds a value after the returned one,
 * the one `parseMany` would deliver next (HLD P4), so a caller reading only the value can tell.
 */
type First<R> = R extends { readonly ok: true } ? R & { readonly more?: true } : R;

/**
 * What `parse` hands back: the value, or under `select` the matches from the first root; the
 * report and `span` fields follow the options.
 */
export type AzaJsonParseOutcome<
  O extends AzaJsonParserOptions = AzaJsonParserOptions,
  F = never,
> = AzaJsonShaped<
  First<
    AzaJsonCompleted<
      AzaJsonResult<AzaJsonSelected<O, AzaJson, readonly AzaJsonMatch[]>, AzaJsonParseFailure | F>
    >
  >,
  O
>;
/** One item of `parseMany`: a value, or under `select` one match. */
export type AzaJsonManyOutcome<
  O extends AzaJsonParserOptions = AzaJsonParserOptions,
  F = never,
> = AzaJsonShaped<
  AzaJsonCompleted<
    AzaJsonResult<AzaJsonSelected<O, AzaJson, AzaJsonMatch>, AzaJsonParseFailure | F>
  >,
  O
>;
/** The repaired text says, like a parsed value, whether the source finished it. */
export type AzaJsonRepairOutcome<
  O extends AzaJsonParserOptions = AzaJsonParserOptions,
  F = never,
> = AzaJsonShaped<
  First<
    AzaJsonCompleted<
      AzaJsonResult<
        AzaJsonSelected<O, string, readonly AzaJsonMatch<string>[]>,
        AzaJsonRepairFailure | F
      >
    >
  >,
  O
>;
/**
 * The value IS a location, so `locations` adds nothing here and only the report follows the options.
 * A span carries no completion facts: it locates the source, it is not a recovered value.
 */
export type AzaJsonSpanOutcome<
  O extends AzaJsonParserOptions = AzaJsonParserOptions,
  F = never,
> = AzaJsonReportable<
  First<
    AzaJsonResult<
      AzaJsonSelected<O, AzaJsonSpan, readonly AzaJsonMatch<AzaJsonSpan>[]>,
      AzaJsonParseFailure | F
    >
  >,
  OptionOf<O, "diagnostics">
>;
/**
 * One item from a stream drain: a value, a failed root, the terminal failure that ends the stream,
 * or a requested preview or terminal summary. These have `kind` and no `ok`, so `"kind" in item`
 * separates them from root outcomes. Under `select` the value is one
 * match, under `fragments` one fragment.
 */
export type AzaJsonStreamItem<O extends AzaJsonStreamParserOptions = AzaJsonStreamParserOptions> =
  | AzaJsonShaped<StreamResult<O>, O>
  | Summarised<OptionOf<O, "summary">>
  | Previewed<OptionOf<O, "preview">, O>;

/** A revisable view, not another completed root; outcome uses the ordinary result envelope. */
export type AzaJsonStreamPreview<
  O extends AzaJsonStreamParserOptions = AzaJsonStreamParserOptions,
> = {
  readonly kind: PreviewKind<EffectiveView<OptionOf<O, "view">, OptionOf<O, "preview">>>;
  readonly outcome:
    | ({ readonly ok: true } & AzaJsonSnapshot<
        AzaJsonSelected<O, AzaJson, readonly AzaJsonMatch[]>
      >)
    | Extract<AzaJsonSnapshotResult<O>, { readonly ok: false }>;
};

type Previewed<P, O extends AzaJsonStreamParserOptions> = P extends false | undefined
  ? never
  : AzaJsonStreamPreview<O>;

type PreviewKind<V> =
  V extends AzaJsonViewFeature<infer Mode> ? (Mode extends "live" ? "live" : "preview") : "preview";

/** A fragment is a piece of a scalar, not a value, so only values and matches carry completion. */
type StreamResult<O extends AzaJsonStreamParserOptions> = FragmentResult<FragmentsOf<O>, O>;

// Distribute settings unions so a dynamic mode keeps every possible result without widening literals.
type FragmentResult<F, O extends AzaJsonStreamParserOptions> = F extends true
  ? AzaJsonResult<AzaJsonFragment, AzaJsonStreamFailure>
  : F extends AzaJsonSourceFragmentsFeature
    ? AzaJsonResult<AzaJsonSourceFragment, AzaJsonStreamFailure>
    : AzaJsonCompleted<
        AzaJsonResult<AzaJsonSelected<O, AzaJson, AzaJsonMatch>, AzaJsonStreamFailure>
      >;

/** Whether the stream's `select` delivers fragments; `boolean` when that is only known at run time. */
type FragmentsOf<O> = SelectionFragments<OptionOf<O, "select">>;
type SelectionFragments<S> = S extends AzaJsonSelectFeature<infer F> ? F : false;

type Summarised<S> = [S] extends [false | undefined] ? never : AzaJsonStreamSummary;

/**
 * Own override fields replace settings; optional fields can also leave the base value in place.
 * Distributes with `extends unknown` and tests overrides with `extends object`: `AzaJsonParserOptions` has
 * only optional keys, so TypeScript's weak-type rule fails `{ execution }` or `{ signal }` against
 * it, which turned a strategy-only parser's outcome into `never` and ignored a signal-only override.
 */
export type Overridden<O extends AzaJsonParserOptions, C> = O extends unknown
  ? OverrideMember<O, C>
  : never;
type OverrideMember<O, C> = C extends object
  ? Omit<O, keyof C> & {
      [K in keyof C]: Record<never, never> extends Pick<C, K>
        ? Exclude<C[K] | (K extends keyof O ? O[K] : never), undefined>
        : C[K];
    }
  : O;

/**
 * A parser's scan state for ONE stream. Disposable, mutable, never shared.
 *
 * `feed` and `end` hand back LAZY drains: the chunk is taken at the call, the scan runs as the
 * drain is pulled, and one root is produced per pull. Every value is delivered exactly once: a drain
 * the caller skipped is finished by the next `feed`, `end` or `snapshot`, and its values lead the
 * next iteration read, counted against `maxRetained` meanwhile. Leaving a drain early with `break`
 * closes the stream, since the input it held can be neither replayed nor resumed.
 */
export type AzaJsonStreamParser<O extends AzaJsonStreamParserOptions = AzaJsonStreamParserOptions> =
  {
    /**
     * The items completed BY THIS CHUNK — preceded by any an earlier, unread `feed()` completed — one
     * per finished root, plus the terminal failure if a bound stopped the stream inside it. A consumer
     * accumulates; it is not a running total. After `end()`,
     * `close()` or a terminal failure, the one item is `stream-closed`.
     *
     * Bytes are accepted as well as text, and the incremental decode is owned HERE. A string-only API
     * hands every streaming caller the job of decoding per chunk, which corrupts any multi-byte
     * character split across a chunk boundary — silent data loss at the exact point a network read is
     * most likely to split. A leading BOM is stripped by the decoder.
     */
    feed(chunk: string | Uint8Array): IterableIterator<AzaJsonStreamItem<O>>;
    /**
     * Closes whatever the input left open and hands back only the TAIL: the root that was still
     * open, or `no-json-found` when the whole stream held no root, then the `summary` when one was
     * asked for, preceded by any values an unread `feed()` completed. Values already delivered are
     * never repeated. A second call is `stream-closed`.
     */
    end(): IterableIterator<AzaJsonStreamItem<O>>;
    /**
     * Stops the stream: later `feed` and `end` answer `stream-closed`, and the retained input is
     * released. Idempotent. A manual stream holds no source of its own, so there is nothing whose
     * cleanup could fail — the outcome is always success, and the type says so.
     */
    close(): AzaJsonResult<undefined, never>;
  } & Viewed<OptionOf<O, "view">, O>;

/**
 * `snapshot()` exists when a view was configured or supplied by previews: a literal feature puts
 * it on the type, no feature leaves it out, and a value only known at run time makes it optional — the same rule as
 * the report, and for the same reason.
 */
type EffectiveView<V, P> = V extends null | undefined
  ? P extends AzaJsonPreviewFeature<infer View>
    ? View
    : undefined
  : V;

export type Viewed<V, O extends AzaJsonStreamParserOptions> = [
  EffectiveView<V, OptionOf<O, "preview">>,
] extends [AzaJsonViewFeature<"live">]
  ? { current(): AzaJsonLiveReading<O> }
  : [EffectiveView<V, OptionOf<O, "preview">>] extends [AzaJsonViewFeature<"shared" | "owned">]
    ? { snapshot(): AzaJsonSnapshotResult<O> }
    : [EffectiveView<V, OptionOf<O, "preview">>] extends [undefined]
      ? Record<never, never>
      : { snapshot?(): AzaJsonSnapshotResult<O>; current?(): AzaJsonLiveReading<O> };

/** Containers follow parser progress; scalar values and metadata describe this reading only. */
export type AzaJsonLiveReading<O extends AzaJsonStreamParserOptions = AzaJsonStreamParserOptions> =
  {
    readonly kind: "live";
    readonly outcome: AzaJsonSnapshotResult<O>;
  };

/**
 * The root in progress, or the last one delivered, as the configured view. `undefined` before any
 * root exists. A refused or stopped root is a failure with the view under `recovered`.
 */
export type AzaJsonSnapshotResult<
  O extends AzaJsonStreamParserOptions = AzaJsonStreamParserOptions,
> = AzaJsonResult<
  AzaJsonSnapshot<AzaJsonSelected<O, AzaJson, readonly AzaJsonMatch[]>> | undefined,
  AzaJsonSnapshotFailure
>;
/**
 * Everything the transport needs from a stream parser, and nothing else.
 *
 * It carries the tally behind the `summary` item because the transport ends a stream itself — after
 * an abort or a failed source, where the tail is never drained — and still owes the caller the same
 * summary the manual parser would have written. One tally, one writer; the transport asks for it
 * rather than counting a second time.
 */
export type StreamBuild<O extends AzaJsonStreamParserOptions> = {
  readonly view?: ViewAccess | undefined;
  readonly workMilliseconds?: number | undefined;
  parser: AzaJsonStreamParser<O>;
  /** Feed one bounded slice while preserving the source chunk's caller-visible coordinates. */
  feedSlice: (
    chunk: string | Uint8Array,
    sourceOffset: number,
    finalSlice: boolean,
  ) => IterableIterator<AzaJsonStreamItem<O>>;
  /** Flush received progress during an upstream wait without a second source reader. */
  previewWait?:
    | (<Value>(
        input: Promise<Value>,
      ) => AsyncGenerator<AzaJsonStreamItem<O>, Value | AzaJsonSchedulingFailure>)
    | undefined;
  summary: boolean;
  summarise: (complete: boolean) => AzaJsonStreamItem<O>;
  /** A failure as an item; only the parser knows whether a report was asked for. */
  failed: (failure: AzaJsonStreamFailure, report?: AzaJsonDiagnostics) => AzaJsonStreamItem<O>;
  /**
   * Whether the stream is over. The transport asks THIS rather than classifying failure kinds: a
   * root that hit `maxDepth` is a failed root and the stream goes on, while a buffer or scalar
   * bound ends it — and only the parser knows which, since it is what closed.
   */
  closed: () => boolean;
  /** Leaving a drain is cancellation, not a delivered terminal parser cause. */
  abandoned: () => boolean;
  /**
   * Ends a stopped stream and recovers only its received prefix, as a whole parse of the same
   * text recovers it: under `select` every match with the ROOT's
   * completion, which no single match item carries when the cut falls between them.
   */
  recoverOpen: () => { recovered?: AzaJsonRecovery; diagnostics?: AzaJsonDiagnostics };
  /** AzaJsonRecovery already built when processing stops, including an item not yet delivered. */
  recovery: (pending?: AzaJsonStreamItem<O>) => {
    recovered?: AzaJsonRecovery;
    diagnostics?: AzaJsonDiagnostics | undefined;
  };
};
