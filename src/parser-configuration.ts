// SPDX-License-Identifier: Apache-2.0

import type {
  Exact,
  Given,
  AzaJsonParserOptions,
  AzaJsonParserSettings,
  ResolvedOptions,
  AzaJsonStreamParserOptions,
} from "./options";
import type { AzaJsonStreamParser } from "./parser";
import type { StreamBuild } from "./parser";
import type { PositionAt } from "./positions";
import type { ScanCursor } from "./scan-cursor";
import type { AzaJsonParsedStream } from "./transport";
import type {
  AzaJsonDiagnostics,
  AzaJsonInput,
  AzaJsonParseError,
  AzaJsonParserClosedFailure,
  AzaJsonResult,
} from "./types";
import { resolveOptions } from "./options";
import { bareFailure, RELEASED } from "./parser-outcome";

/** Validated reusable configuration; imported verbs choose which operation code is reachable. */
export class ParserConfiguration<Options extends AzaJsonParserOptions = AzaJsonParserOptions> {
  // Native private storage carries the option type and cannot be forged by an option object's keys.
  #state: {
    readonly options: ResolvedOptions;
    readonly inherited: Options;
    readonly observer: ParseObserver | undefined;
    closed: boolean;
  };

  private constructor(options: ResolvedOptions, inherited: Options, observer?: ParseObserver) {
    this.#state = { options, inherited, observer, closed: false };
  }

  /** @internal */
  static create<
    Options extends AzaJsonParserOptions,
    Members extends object = Record<never, never>,
  >(
    options: ResolvedOptions,
    inherited: Options,
    observer?: ParseObserver,
    members?: Members,
  ): AzaJsonParser<Options> & Members {
    const parser = new ParserConfiguration(options, inherited, observer);
    // Compute the disposal key only at construction; an unused import must do no setup work.
    const configured = Object.assign(parser, members, {
      [Symbol.dispose](): void {
        parser.close();
      },
    });
    Object.freeze(configured);
    return configured;
  }

  get options(): AzaJsonParserSettings {
    return this.#state.options;
  }

  readonly close: (this: void) => AzaJsonResult<undefined, never> = () => {
    // A synchronous configuration owns no running calls; closing prevents only future operations.
    this.#state.closed = true;
    return RELEASED;
  };

  /** @internal */
  static is(value: object): value is ParserConfiguration {
    return #state in value;
  }

  /** @internal */
  static state(parser: ParserConfiguration): Readonly<{
    options: ResolvedOptions;
    inherited: AzaJsonParserOptions;
    observer: ParseObserver | undefined;
    closed: boolean;
  }> {
    return parser.#state;
  }
}

export type AzaJsonParser<Options extends AzaJsonParserOptions = AzaJsonParserOptions> =
  ParserConfiguration<Options> & Disposable;

/**
 * Counting hooks a metrics scope attaches to its configuration. Each verb hands the scope its
 * result and, for streams, its own builder and driver output, so the scope imports no stream code:
 * a scope used only for whole input keeps the stream machinery out of the bundle (HLD D5).
 */
export type ParseObserver = {
  /** Counts a whole-input outcome, or each `parseMany` item as it leaves; returns it unchanged. */
  readonly whole: (
    result: Counted | IterableIterator<Counted>,
    started: number,
  ) => Counted | IterableIterator<Counted>;
  /** Builds a stream whose cursor reports retained-input peaks and compactions to the scope. */
  readonly stream: <O extends AzaJsonStreamParserOptions>(
    build: (cursorFor: (positionAt: PositionAt) => ScanCursor) => StreamBuild<O>,
  ) => ObservedStream<O>;
};

/** What the counter reads from any outcome or item; every verb's result has this shape. */
export type Counted = {
  readonly ok: boolean;
  readonly diagnostics?: AzaJsonDiagnostics;
  readonly failure?: { readonly kind: string; readonly issue?: AzaJsonParseError };
};

export type ObservedStream<O extends AzaJsonStreamParserOptions> = {
  readonly built: StreamBuild<O>;
  /** The push parser, counting what it yields and folding its buffer record once it closes. */
  readonly parser: () => AzaJsonStreamParser<O>;
  /** Wraps what `drive` returned, counting items as they leave its iterator. */
  readonly parsed: (stream: AzaJsonParsedStream<O>) => AzaJsonParsedStream<O>;
};

export const isParser = (value: unknown): value is AzaJsonParser =>
  typeof value === "object" && value !== null && ParserConfiguration.is(value);

/** Resolve overrides even after close so a typed failure cannot hide an invalid option. */
export function configuredCall<
  Output extends Counted | IterableIterator<Counted>,
  Closed extends Counted | IterableIterator<Counted>,
>(
  parser: AzaJsonParser,
  input: AzaJsonInput,
  overrides: AzaJsonParserOptions | undefined,
  operation: (options: ResolvedOptions, input: AzaJsonInput) => Output,
  onClosed: (options: ResolvedOptions) => Closed,
): Output | Closed;
export function configuredCall<Output extends Counted | IterableIterator<Counted>>(
  parser: AzaJsonParser,
  input: AzaJsonInput,
  overrides: AzaJsonParserOptions | undefined,
  operation: (options: ResolvedOptions, input: AzaJsonInput) => Output,
): Output | ReturnType<typeof closedParser>;
export function configuredCall(
  parser: AzaJsonParser,
  input: AzaJsonInput,
  overrides: AzaJsonParserOptions | undefined,
  operation: (options: ResolvedOptions, input: AzaJsonInput) => Counted | IterableIterator<Counted>,
  onClosed: (options: ResolvedOptions) => Counted | IterableIterator<Counted> = closedParser,
): Counted | IterableIterator<Counted> {
  const state = ParserConfiguration.state(parser);
  const options =
    overrides === undefined ? state.options : resolveOptions(overrides, state.inherited);
  const started = state.observer === undefined ? 0 : performance.now();
  const result = state.closed ? onClosed(options) : operation(options, input);
  return state.observer === undefined ? result : state.observer.whole(result, started);
}

export const closedParser = (options: ResolvedOptions) =>
  bareFailure({ kind: "parser-closed" } satisfies AzaJsonParserClosedFailure, options.diagnostics);

export const closedParserIterator = (options: ResolvedOptions) => [closedParser(options)].values();

/** Validate once and capture caller-owned options before any input is consumed. */
export function initParser<Options extends AzaJsonParserOptions>(
  options: Exact<Options, AzaJsonParserOptions>,
): AzaJsonParser<Options>;
export function initParser<Options extends AzaJsonParserOptions | undefined>(
  options: Exact<Options, AzaJsonParserOptions>,
): AzaJsonParser<Given<Options>>;
export function initParser<
  Options extends AzaJsonParserOptions = Record<never, never>,
>(): AzaJsonParser<Options>;
export function initParser<Options extends AzaJsonParserOptions = never>(
  options?: Exact<NoInfer<Options>, AzaJsonParserOptions>,
): AzaJsonParser<Options>;
export function initParser(options?: AzaJsonParserOptions): AzaJsonParser {
  let inherited: AzaJsonParserOptions = {};
  const resolved = resolveOptions(options, undefined, (captured) => {
    inherited = captured;
  });
  return ParserConfiguration.create(resolved, inherited);
}
