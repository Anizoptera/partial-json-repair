// SPDX-License-Identifier: Apache-2.0

/** Validate one native byte binding and expose the same input/outcome seam as other engines. */

import {
  decodeEngineManyResponse,
  decodeEngineOperationResponse,
  decodeEngineRepairResponse,
  decodeEngineResponse,
  decodeEngineSnapshotResponse,
  decodeEngineStopResponse,
  decodeEngineSpanResponse,
  decodeEngineStreamResponse,
  DEFAULT_ENGINE_DECODE_CONTEXT,
} from "./engine-wire";
import type {
  EngineDecodeContext,
  EngineOperationStep,
  EngineBoundaryFailure,
  EngineUnsupportedOption,
  EngineParseOutcome,
  EngineRepairOutcome,
  EngineSpanOutcome,
  EngineSnapshotOutcome,
  EngineStreamItem,
  EngineStopOutcome,
} from "./engine-wire";
import { encodeEngineChunk, encodeEngineRequest } from "./engine-request";
import type { EngineOperation } from "./engine-request";
import { engineSnapshotView } from "./engine-snapshot";
import {
  ENGINE_STREAM_READ,
  encodeDefaultEngineConfiguration,
  encodeEngineConfiguration,
  encodeEngineStreamOptions,
} from "./engine-configuration";
import type { EngineStreamOptions } from "./engine-configuration";
import { resolveOptions } from "../../../src/options";
import type { AzaJsonParserOptions as ParserOptions, ResolvedOptions } from "../../../src/options";
import type {
  AzaJsonConfigurationFailure as ConfigurationFailure,
  AzaJsonInput as Input,
  AzaJsonResult as Result,
} from "../../../src/types";
import type { AzaJsonStopSignal as StopSignal } from "../../../src/stop-signal";
import { readStop } from "../../../src/stop-signal";
import { Stopper } from "../../../src/stopper";
import type {
  AzaJsonSignalFailure,
  AzaJsonCleanupFailure,
  AzaJsonAbortedFailure,
} from "../../../src/types";

type NativeParse = (request: Uint8Array) => Uint8Array;
type NativeStreamBinding = {
  feed(request: Uint8Array): Uint8Array;
  end(): Uint8Array;
  close(): void;
  read(mode: number): Uint8Array;
  summary(): Uint8Array;
};
type NativeStreamConstructor = new () => NativeStreamBinding;
type NativeParserBinding = {
  execute(request: Uint8Array): Uint8Array;
  executeAsync?(request: Uint8Array, cancellation?: NativeCancellationBinding): Promise<Uint8Array>;
  createStream(mode: number): NativeStreamBinding;
  close?(): void;
};
type NativeCancellationBinding = { readonly opaque?: unknown; abort(): void; close?(): void };
type NativeCancellationConstructor = new () => NativeCancellationBinding;
type NativeParserConstructor = new (configuration: Uint8Array) => NativeParserBinding;

export type NativeFactories = {
  readonly parse: NativeParse;
  readonly createParser: (configuration: Uint8Array) => NativeParserBinding;
  readonly createStream: () => NativeStreamBinding;
  readonly createCancellation?: () => NativeCancellationBinding;
  readonly retain?: object;
  readonly release?: () => void;
};

type NativeLease = {
  references: number;
  readonly retain?: object;
  readonly release?: () => void;
};

export type NativeBinding = {
  readonly parse?: unknown;
  readonly NativeStream?: unknown;
  readonly NativeParser?: unknown;
  readonly NativeCancellation?: unknown;
};

export type NativeAsyncOperation = EngineOperation;
type NativeAsyncSingle = NativeAsyncResult<
  EngineParseOutcome | EngineRepairOutcome | EngineSpanOutcome
>;
export type NativeAsyncOutcome = NativeAsyncSingle | readonly NativeAsyncSingle[];

type NativeAsyncResult<Outcome> =
  | Outcome
  | Result<
      never,
      (
        | (AzaJsonSignalFailure & { readonly completed?: Extract<Outcome, { readonly ok: true }> })
        | AzaJsonAbortedFailure
        | (Outcome extends { readonly failure: infer Failure } ? Failure : never)
        | (AzaJsonCleanupFailure & { readonly completed?: Extract<Outcome, { readonly ok: true }> })
      ) & { readonly cleanupFailure?: AzaJsonCleanupFailure }
    >;

type HostProcess = {
  getBuiltinModule?(name: "module"): {
    createRequire(url: string): (specifier: string) => unknown;
  };
};

const hostProcess = (): HostProcess | undefined =>
  (globalThis as { process?: HostProcess }).process;

// A loaded binding passes startup checks once; each operation still owns its configured state.
const readyBindings = new WeakMap<object, boolean>();

const hostRequire = (): ((specifier: string) => unknown) | undefined => {
  const process = hostProcess();
  return process?.getBuiltinModule?.("module").createRequire(import.meta.url);
};

export type NativeEngineStream = {
  readonly closed: boolean;
  feed(input: Input): EngineStreamItem[];
  feedSlice(input: Input, sourceOffset: number, finalSlice: boolean): EngineStreamItem[];
  end(): EngineStreamItem[];
  pull?(): EngineStreamItem[];
  advance?: () => EngineOperationStep;
  stop(): EngineStopOutcome;
  close(): void;
  snapshot?(reading?: "undelivered"): EngineSnapshotOutcome;
  summary?(): EngineStreamItem;
};

export type NativeEngineLoadFailure = {
  readonly kind: "native-engine-load-failed";
  readonly reason:
    | "target"
    | "permission"
    | "load"
    | "exports"
    | "abi"
    | "initialization"
    | "protocol"
    | "teardown";
  readonly cause?: unknown;
};

export class NativeEngine {
  private closed = false;
  private backgroundCapable = false;

  private constructor(
    private readonly call: NativeParse,
    private readonly createStreamBinding: () => NativeStreamBinding,
    private readonly createParser: (configuration: Uint8Array) => NativeParserBinding,
    private readonly createCancellation?: () => NativeCancellationBinding,
    private readonly configured?: NativeParserBinding,
    private readonly lease?: NativeLease,
    private readonly decodeContext: EngineDecodeContext = DEFAULT_ENGINE_DECODE_CONTEXT,
  ) {
    this.acquireLease();
  }

  private acquireLease(): void {
    if (this.lease !== undefined) this.lease.references++;
  }

  private releaseLease(): void {
    if (this.lease !== undefined && --this.lease.references === 0) this.lease.release?.();
  }

  static load(specifier: string): Result<NativeEngine, NativeEngineLoadFailure> {
    let loaded: NativeBinding;
    try {
      const require = hostRequire();
      if (require === undefined)
        return { ok: false, failure: { kind: "native-engine-load-failed", reason: "load" } };
      loaded = require(specifier) as typeof loaded;
    } catch (cause) {
      return { ok: false, failure: { kind: "native-engine-load-failed", reason: "load", cause } };
    }
    return NativeEngine.bind(loaded);
  }

  static bind(loaded: NativeBinding): Result<NativeEngine, NativeEngineLoadFailure> {
    if (
      typeof loaded.parse !== "function" ||
      typeof loaded.NativeStream !== "function" ||
      typeof loaded.NativeParser !== "function" ||
      typeof loaded.NativeCancellation !== "function"
    )
      return { ok: false, failure: { kind: "native-engine-load-failed", reason: "exports" } };
    const engine = new NativeEngine(
      loaded.parse as NativeParse,
      () => new (loaded.NativeStream as NativeStreamConstructor)(),
      (configuration) => new (loaded.NativeParser as NativeParserConstructor)(configuration),
      () => new (loaded.NativeCancellation as NativeCancellationConstructor)(),
    );
    const backgroundCapable = readyBindings.get(loaded);
    if (backgroundCapable !== undefined) {
      engine.backgroundCapable = backgroundCapable;
      return { ok: true, value: engine };
    }
    const ready = NativeEngine.ready(engine);
    if (ready.ok) readyBindings.set(loaded, engine.backgroundCapable);
    return ready;
  }

  static fromFactories(factories: NativeFactories): Result<NativeEngine, NativeEngineLoadFailure> {
    return NativeEngine.ready(
      new NativeEngine(
        factories.parse,
        factories.createStream,
        factories.createParser,
        factories.createCancellation,
        undefined,
        {
          references: 0,
          ...(factories.retain === undefined ? {} : { retain: factories.retain }),
          ...(factories.release === undefined ? {} : { release: factories.release }),
        },
      ),
    );
  }

  /** Reject a callable but incompatible library before it can consume caller input. */
  private static ready(engine: NativeEngine): Result<NativeEngine, NativeEngineLoadFailure> {
    const parsed = engine.startupParse('{"ready":true}');
    if (!parsed.ok) return rejectStartup(engine, parsed.failure);
    const options = resolveOptions();
    const configured = engine.configureResolved(options);
    engine.backgroundCapable = configured.ok && configured.value.supportsAsync();
    const configuredParsed = configured.ok
      ? configured.value.startupParse('{"ready":true}')
      : undefined;
    const stream = engine.createStream();
    const streamed = stream.ok ? stream.value.feed('{"ready":true} ') : [];
    // An older addon can parse while lacking the non-EOF stop operation. Reject it before input.
    const stopped = stream.ok ? stream.value.stop() : undefined;
    if (stream.ok) stream.value.close();
    if (configured.ok) configured.value.close();
    const item = streamed[0];
    if (
      !parsed.value.ok ||
      !readyValue(parsed.value.value) ||
      !configured.ok ||
      configuredParsed?.ok !== true ||
      !configuredParsed.value.ok ||
      !readyValue(configuredParsed.value.value) ||
      !stream.ok ||
      stopped?.failure.kind !== "aborted" ||
      streamed.length !== 1 ||
      item === undefined ||
      !("ok" in item) ||
      !item.ok ||
      !readyValue(item.value)
    ) {
      return rejectStartup(engine, {
        kind: "native-engine-load-failed",
        reason:
          configuredParsed?.ok === false && configuredParsed.failure.reason !== "initialization"
            ? configuredParsed.failure.reason
            : "initialization",
        ...(configuredParsed?.ok === false && configuredParsed.failure.cause !== undefined
          ? { cause: configuredParsed.failure.cause }
          : {}),
      });
    }
    return { ok: true, value: engine };
  }

  private startupParse(input: Input): Result<EngineParseOutcome, NativeEngineLoadFailure> {
    let response: Uint8Array;
    try {
      const value = this.call(encodeEngineRequest(input));
      if (!(value instanceof Uint8Array))
        return {
          ok: false,
          failure: { kind: "native-engine-load-failed", reason: "abi" },
        };
      response = value;
    } catch (cause) {
      return {
        ok: false,
        failure: { kind: "native-engine-load-failed", reason: "abi", cause },
      };
    }
    const outcome = decodeEngineResponse(response, this.decodeContext);
    return !outcome.ok && outcome.failure.kind === "engine-protocol-failed"
      ? {
          ok: false,
          failure: { kind: "native-engine-load-failed", reason: "protocol" },
        }
      : { ok: true, value: outcome };
  }

  configure(
    options?: ParserOptions,
  ): Result<NativeEngine, ConfigurationFailure | EngineBoundaryFailure | EngineUnsupportedOption> {
    const resolved = resolveOptions(options);
    return this.configureResolved(resolved);
  }

  configureResolved(
    options: ResolvedOptions,
  ): Result<NativeEngine, EngineBoundaryFailure | EngineUnsupportedOption> {
    if (this.closed) return malformed();
    const encoded = encodeEngineConfiguration(options);
    if ("unsupported" in encoded)
      return {
        ok: false,
        failure: { kind: "engine-unsupported-option", option: encoded.unsupported },
      };
    try {
      const parser = this.createParser(encoded);
      return {
        ok: true,
        value: new NativeEngine(
          (request) => parser.execute(request),
          this.createStreamBinding,
          this.createParser,
          this.createCancellation,
          parser,
          this.lease,
          {
            nullPrototype: options.nullPrototype,
            locations: options.locations,
            selected: options.selection?.select !== undefined,
          },
        ),
      };
    } catch {
      return { ok: false, failure: malformed().failure };
    }
  }

  close(): boolean {
    if (this.closed) return true;
    this.closed = true;
    let closed = true;
    try {
      this.configured?.close?.();
    } catch {
      closed = false;
    }
    try {
      this.releaseLease();
    } catch {
      closed = false;
    }
    return closed;
  }

  /** Whether this configured route can execute away from the host event loop. */
  supportsAsync(): boolean {
    return (
      !this.closed &&
      typeof this.configured?.executeAsync === "function" &&
      this.createCancellation !== undefined
    );
  }

  /** Whether configuring this loaded route can produce a background executor. */
  supportsAsyncRoute(): boolean {
    return !this.closed && this.backgroundCapable;
  }

  async executeAsync(
    operation: "parseMany",
    input: Input,
    signal?: StopSignal,
  ): Promise<readonly NativeAsyncResult<EngineParseOutcome>[]>;
  async executeAsync(
    operation: Exclude<NativeAsyncOperation, "parseMany">,
    input: Input,
    signal?: StopSignal,
  ): Promise<NativeAsyncResult<EngineParseOutcome | EngineRepairOutcome | EngineSpanOutcome>>;
  async executeAsync(
    operation: NativeAsyncOperation,
    input: Input,
    signal?: StopSignal,
  ): Promise<NativeAsyncOutcome>;
  async executeAsync(
    operation: NativeAsyncOperation,
    input: Input,
    signal?: StopSignal,
  ): Promise<NativeAsyncOutcome> {
    const parser = this.configured;
    const createCancellation = this.createCancellation;
    if (this.closed || parser?.executeAsync === undefined || createCancellation === undefined)
      return asyncFailure(operation, malformed());
    let stopper: Stopper | undefined;
    try {
      if (signal !== undefined) stopper = new Stopper(signal);
    } catch (cause) {
      return asyncFailure(operation, { ok: false, failure: { kind: "signal-failed", cause } });
    }
    let cancellation: NativeCancellationBinding | undefined;
    let leased = false;
    let outcome: NativeAsyncOutcome = asyncFailure(operation, malformed());
    try {
      const stopped = readStop(stopper);
      if (stopped !== undefined) outcome = asyncFailure(operation, { ok: false, failure: stopped });
      else {
        if (stopper !== undefined) {
          cancellation = createCancellation();
          stopper.addEventListener("abort", () => cancellation?.abort());
        }
        this.acquireLease();
        leased = true;
        const response = await parser.executeAsync(
          encodeEngineRequest(input, operation),
          cancellation,
        );
        outcome = !(response instanceof Uint8Array)
          ? asyncFailure(operation, malformed())
          : operation === "parseMany"
            ? decodeEngineManyResponse(response, this.decodeContext)
            : operation === "repair"
              ? decodeEngineRepairResponse(response, this.decodeContext)
              : operation === "findJsonSpan"
                ? decodeEngineSpanResponse(response, this.decodeContext)
                : decodeEngineResponse(response, this.decodeContext);
        const stopped = readStop(stopper);
        if (stopped?.kind === "signal-failed") {
          if ("ok" in outcome) outcome = nativeSignalItem(outcome, stopped);
          else {
            // Earlier roots may finish before cancellation; only its terminal item changes cause.
            const cancelled = outcome.some((item) => !item.ok && item.failure.kind === "aborted");
            outcome = cancelled
              ? outcome.map((item) =>
                  !item.ok && item.failure.kind === "aborted"
                    ? nativeSignalItem(item, stopped)
                    : item,
                )
              : [...outcome, { ok: false, failure: stopped }];
          }
        }
      }
    } catch {
      const stopped = readStop(stopper);
      outcome = asyncFailure(
        operation,
        stopped === undefined ? malformed() : { ok: false, failure: stopped },
      );
    } finally {
      // Every release is independent; one hostile signal must not retain native ownership.
      try {
        stopper?.detach();
      } catch (cause) {
        outcome = nativeCleanupOutcome(outcome, cause);
      }
      try {
        cancellation?.close?.();
      } catch (cause) {
        outcome = nativeCleanupOutcome(outcome, cause);
      }
      try {
        if (leased) this.releaseLease();
      } catch (cause) {
        outcome = nativeCleanupOutcome(outcome, cause);
      }
    }
    return outcome;
  }

  parse(input: Input): EngineParseOutcome {
    if (this.closed) return malformed();
    try {
      const response = this.call(encodeEngineRequest(input));
      return response instanceof Uint8Array
        ? decodeEngineResponse(response, this.decodeContext)
        : malformed();
    } catch {
      return malformed();
    }
  }

  parseMany(input: Input): readonly EngineParseOutcome[] {
    if (this.closed) return [malformed()];
    try {
      const response = this.call(encodeEngineRequest(input, "parseMany"));
      return response instanceof Uint8Array
        ? decodeEngineManyResponse(response, this.decodeContext)
        : [malformed()];
    } catch {
      return [malformed()];
    }
  }

  repair(input: Input): EngineRepairOutcome {
    if (this.closed) return malformed();
    try {
      const response = this.call(encodeEngineRequest(input, "repair"));
      return response instanceof Uint8Array
        ? decodeEngineRepairResponse(response, this.decodeContext)
        : malformed();
    } catch {
      return malformed();
    }
  }

  findJsonSpan(input: Input): EngineSpanOutcome {
    if (this.closed) return malformed();
    try {
      const response = this.call(encodeEngineRequest(input, "findJsonSpan"));
      return response instanceof Uint8Array
        ? decodeEngineSpanResponse(response, this.decodeContext)
        : malformed();
    } catch {
      return malformed();
    }
  }

  createStream(
    options?: EngineStreamOptions,
  ): Result<
    NativeEngineStream,
    ConfigurationFailure | EngineBoundaryFailure | EngineUnsupportedOption
  > {
    if (this.closed) return malformed();
    let binding: NativeStreamBinding;
    let owner: NativeParserBinding | undefined;
    if (
      this.configured === undefined &&
      options?.fragments !== undefined &&
      options.fragments !== false
    )
      return {
        ok: false,
        failure: { kind: "invalid-options", field: "select", reason: "selector" },
      };
    try {
      if (this.configured !== undefined)
        binding = this.configured.createStream(encodeEngineStreamOptions(options));
      else if (options === undefined) binding = this.createStreamBinding();
      else {
        owner = this.createParser(encodeDefaultEngineConfiguration());
        binding = owner.createStream(encodeEngineStreamOptions(options));
      }
    } catch {
      owner?.close?.();
      return { ok: false, failure: malformed().failure };
    }
    this.acquireLease();
    const releaseLease = () => {
      this.releaseLease();
    };
    const decodeContext = this.decodeContext;
    // A released FFI handle is no longer a valid pointer, even while its JS methods stay reachable.
    let closed = false;
    const state = { closed: false };
    const stream: NativeEngineStream = {
      // Processing can end before the host handle is released; never use one bit for both jobs.
      get closed() {
        return closed || state.closed;
      },
      feed(input) {
        if (closed) return [malformed()];
        try {
          return decodeEngineStreamResponse(
            binding.feed(encodeEngineChunk(input)),
            decodeContext,
            state,
          );
        } catch {
          state.closed = true;
          return [malformed()];
        }
      },
      feedSlice(input, _sourceOffset, finalSlice) {
        if (closed) return [malformed()];
        try {
          return decodeEngineStreamResponse(
            binding.feed(encodeEngineChunk(input, finalSlice)),
            decodeContext,
            state,
          );
        } catch {
          state.closed = true;
          return [malformed()];
        }
      },
      end() {
        if (closed) return [malformed()];
        try {
          return decodeEngineStreamResponse(binding.end(), decodeContext, state);
        } catch {
          state.closed = true;
          return [malformed()];
        }
      },
      stop() {
        if (closed) return malformed();
        state.closed = true;
        try {
          return decodeEngineStopResponse(binding.read(ENGINE_STREAM_READ.stop), decodeContext);
        } catch {
          return malformed();
        }
      },
      close() {
        if (closed) return;
        closed = true;
        try {
          binding.close();
        } finally {
          try {
            owner?.close?.();
          } finally {
            releaseLease();
          }
        }
      },
    };
    if (options?.pull === true) {
      stream.pull = () => {
        if (closed) return [malformed()];
        try {
          return decodeEngineStreamResponse(
            binding.read(ENGINE_STREAM_READ.pull),
            decodeContext,
            state,
          );
        } catch {
          state.closed = true;
          return [malformed()];
        }
      };
    }
    if (options?.cooperative !== undefined) {
      const operation = options.cooperative;
      stream.advance = () => {
        if (closed || state.closed) return { kind: "complete" };
        try {
          return decodeEngineOperationResponse(
            binding.read(ENGINE_STREAM_READ.advance),
            operation,
            decodeContext,
            state,
          );
        } catch {
          state.closed = true;
          return { kind: "item", outcome: malformed(), complete: true };
        }
      };
    }
    if (options?.view !== undefined) {
      const snapshotView = engineSnapshotView(options.view, decodeContext.selected);
      stream.snapshot = (reading) => {
        if (closed) return malformed();
        try {
          return snapshotView(
            decodeEngineSnapshotResponse(
              binding.read(
                reading === "undelivered" ? ENGINE_STREAM_READ.preview : ENGINE_STREAM_READ.view,
              ),
              decodeContext,
            ),
          );
        } catch {
          return malformed();
        }
      };
    }
    if (options?.summary === true) {
      stream.summary = () => {
        if (closed) return malformed();
        try {
          return decodeSummary(binding.summary());
        } catch {
          return malformed();
        }
      };
    }
    return { ok: true, value: stream };
  }
}

const readyValue = (value: unknown): boolean =>
  typeof value === "object" && value !== null && Reflect.get(value, "ready") === true;

export const rejectStartup = (
  engine: { close(): boolean },
  failure: NativeEngineLoadFailure,
): { ok: false; failure: NativeEngineLoadFailure } => {
  // A candidate still owns its resources after refusal. Losing the release
  // prevents another open, but must not hide why this one was rejected.
  let cause: unknown = failure;
  try {
    if (engine.close()) return { ok: false, failure };
  } catch (error) {
    cause = new AggregateError([failure, error], "Native startup and release failed");
  }
  return { ok: false, failure: { kind: "native-engine-load-failed", reason: "teardown", cause } };
};

const malformed = () => ({
  ok: false as const,
  failure: { kind: "engine-protocol-failed" as const, reason: "malformed-response" as const },
});

const asyncFailure = (
  operation: NativeAsyncOperation,
  outcome: NativeAsyncSingle,
): NativeAsyncOutcome => (operation === "parseMany" ? [outcome] : outcome);

const nativeSignalItem = (
  outcome: NativeAsyncSingle,
  failure: AzaJsonSignalFailure,
): NativeAsyncSingle => {
  // Native cancellation carries decoded recovery; a signal failure changes its cause, not its data.
  if (outcome.ok) return { ok: false, failure: { ...failure, completed: outcome } };
  const recovered = "recovered" in outcome.failure ? outcome.failure.recovered : undefined;
  const signalFailure: AzaJsonSignalFailure = {
    ...failure,
    ...(recovered === undefined ? {} : { recovered }),
  };
  const failed: Result<never, AzaJsonSignalFailure> = { ok: false, failure: signalFailure };
  return { ...outcome, ...failed };
};

const nativeCleanupItem = (outcome: NativeAsyncSingle, cause: unknown): NativeAsyncSingle => {
  // Completed text and spans are not decoded recovery; preserve the exact completed outcome.
  if (outcome.ok)
    return { ok: false, failure: { kind: "cleanup-failed", cause, completed: outcome } };
  const prior = "cleanupFailure" in outcome.failure ? outcome.failure.cleanupFailure : undefined;
  return {
    ...outcome,
    failure: {
      ...outcome.failure,
      cleanupFailure: {
        kind: "cleanup-failed",
        cause:
          prior === undefined
            ? cause
            : new AggregateError([prior.cause, cause], "Native operation cleanup failed", {
                cause,
              }),
      },
    },
  };
};

const nativeCleanupOutcome = (outcome: NativeAsyncOutcome, cause: unknown): NativeAsyncOutcome =>
  "ok" in outcome
    ? nativeCleanupItem(outcome, cause)
    : outcome.length === 0
      ? [{ ok: false, failure: { kind: "cleanup-failed", cause } }]
      : outcome.map((item) => nativeCleanupItem(item, cause));

const decodeSummary = (bytes: Uint8Array): EngineStreamItem => {
  const items = decodeEngineStreamResponse(bytes);
  const item = items[0];
  return items.length === 1 && item !== undefined && "kind" in item && item.kind === "summary"
    ? item
    : malformed();
};
