// SPDX-License-Identifier: Apache-2.0

import type { NativeEngine, NativeEngineLoadFailure } from "./native-engine";
import type { WasmEngine, WasmEngineLoadFailure } from "./wasm-engine";
import type {
  EngineBoundaryFailure,
  EngineUnsupportedOption,
  EngineParseOutcome,
  EngineRepairOutcome,
  EngineSpanOutcome,
} from "./engine-wire";
import type { EngineStreamOptions } from "./engine-configuration";
import type { ResolvedOptions } from "../../../src/options";
import type { AzaJsonCleanupFailure, AzaJsonInput, AzaJsonResult } from "../../../src/types";

type Engine = NativeEngine | WasmEngine;
type BoundaryFailure = EngineBoundaryFailure & { readonly cause?: unknown };
type LoadFailure = (
  | NativeEngineLoadFailure
  | WasmEngineLoadFailure
  | BoundaryFailure
  | EngineUnsupportedOption
) & { readonly cleanupFailure?: AzaJsonCleanupFailure };
type Loader = () =>
  | AzaJsonResult<Engine, LoadFailure>
  | Promise<AzaJsonResult<Engine, LoadFailure>>;
type AttemptOutcome =
  | EngineParseOutcome
  | EngineRepairOutcome
  | EngineSpanOutcome
  | readonly EngineParseOutcome[]
  | ReturnType<Engine["createStream"]>;

export type EngineCarrier<Name extends string> = { readonly name: Name; readonly load: Loader };

// A loader identifies one carrier/artifact for this process; configurations share its demotion.
const demoted = /* @__PURE__ */ new WeakMap<Loader, LoadFailure>();
const unavailable = (cause?: {
  readonly cause: unknown;
}): { readonly ok: false; readonly failure: BoundaryFailure } => ({
  ok: false,
  failure: {
    kind: "engine-protocol-failed",
    reason: "internal-failure",
    ...(cause && { cause: cause.cause }),
  },
});
const transportFailure = (outcome: AttemptOutcome): EngineBoundaryFailure | undefined => {
  if ("ok" in outcome)
    return !outcome.ok && outcome.failure.kind === "engine-protocol-failed"
      ? outcome.failure
      : undefined;
  for (const item of outcome) {
    const failure = transportFailure(item);
    if (failure) return failure;
  }
  return undefined;
};

export class EngineLadder<Name extends string> {
  private current: { readonly carrier: EngineCarrier<Name>; readonly engine: Engine } | undefined;
  private loading: Promise<AzaJsonResult<Engine, LoadFailure>> | undefined;
  private closing: Promise<boolean> | undefined;
  private cleanupFailure: AzaJsonCleanupFailure | undefined;

  constructor(
    private readonly carriers: readonly EngineCarrier<Name>[],
    private readonly forced?: NoInfer<Name>,
    private readonly options?: ResolvedOptions,
  ) {}

  get status(): {
    readonly carrier: Name | undefined;
    readonly demotions: readonly { readonly carrier: Name; readonly failure: LoadFailure }[];
  } {
    // Observe selection without causing a load; unused fallback engines remain untouched.
    const demotions = this.carriers.flatMap(({ name, load }) => {
      const failure = demoted.get(load);
      return failure === undefined ? [] : [{ carrier: name, failure }];
    });
    return { carrier: this.current?.carrier.name, demotions };
  }

  configureResolved(
    options: ResolvedOptions,
  ): AzaJsonResult<EngineLadder<Name>, EngineBoundaryFailure> {
    return this.closing
      ? unavailable()
      : { ok: true, value: new EngineLadder(this.carriers, this.forced, options) };
  }

  // Placement belongs to the execution strategy; this wrapper changes only carrier ownership.
  parse(input: AzaJsonInput) {
    return this.attempt((engine) => engine.parse(input));
  }
  repair(input: AzaJsonInput) {
    return this.attempt((engine) => engine.repair(input));
  }
  findJsonSpan(input: AzaJsonInput) {
    return this.attempt((engine) => engine.findJsonSpan(input));
  }
  async parseMany(input: AzaJsonInput) {
    const outcome = await this.attempt((engine) => engine.parseMany(input));
    return "ok" in outcome ? [outcome] : outcome;
  }

  createStream(options?: EngineStreamOptions) {
    // Once returned, the stream owns its engine state: no feed/end/snapshot retry is permitted.
    return this.attempt((engine) => engine.createStream(options));
  }

  close(): Promise<boolean> {
    return (this.closing ??= (async () => {
      await this.loading;
      const current = this.current;
      this.current = undefined;
      if (current !== undefined) this.retire(current.engine);
      return this.cleanupFailure === undefined;
    })());
  }

  private async load(): Promise<AzaJsonResult<Engine, LoadFailure>> {
    if (this.current !== undefined) {
      const retired = this.current;
      this.current = undefined;
      const cleanupFailure = this.retire(retired.engine);
      if (cleanupFailure) {
        const failure = demoted.get(retired.carrier.load);
        return failure
          ? { ok: false, failure: { ...failure, cleanupFailure } }
          : unavailable(cleanupFailure);
      }
    }
    if (this.closing) return unavailable();
    let last: AzaJsonResult<never, LoadFailure> = unavailable();
    for (const carrier of this.carriers) {
      if (this.forced !== undefined && carrier.name !== this.forced) continue;
      const previous = this.forced === undefined ? demoted.get(carrier.load) : undefined;
      if (previous !== undefined) {
        last = { ok: false, failure: previous };
        continue;
      }
      let loaded: AzaJsonResult<Engine, LoadFailure>;
      try {
        // Ordered lazy loading is the fallback ladder, not parallel speculation.
        // eslint-disable-next-line no-await-in-loop -- Later carriers must do no work until needed.
        loaded = await carrier.load();
      } catch (cause) {
        loaded = unavailable({ cause });
      }
      if (loaded.ok && this.closing) return unavailable(this.retire(loaded.value));
      if (loaded.ok && this.options !== undefined) {
        const root = loaded.value;
        try {
          loaded = root.configureResolved(this.options);
        } catch (cause) {
          loaded = unavailable({ cause });
        }
        const cleanupFailure = this.retire(root);
        if (cleanupFailure) {
          if (loaded.ok) {
            this.retire(loaded.value);
            return unavailable(this.cleanupFailure);
          }
          return { ok: false, failure: { ...loaded.failure, cleanupFailure } };
        }
      }
      if (loaded.ok) {
        if (this.closing) return unavailable(this.retire(loaded.value));
        this.current = { carrier, engine: loaded.value };
        return loaded;
      }
      last = loaded;
      if (
        loaded.failure.kind === "native-engine-load-failed" &&
        loaded.failure.reason === "teardown"
      ) {
        this.cleanupFailure = { kind: "cleanup-failed", cause: loaded.failure };
        return loaded;
      }
      // Close can win while a failed load is in flight too. Don't start its fallback.
      if (this.closing || this.forced !== undefined) return loaded;
      // Another parser can use the same binary with settings the wire supports.
      if (loaded.failure.kind !== "engine-unsupported-option")
        demoted.set(carrier.load, loaded.failure);
    }
    return last;
  }

  private retire(engine: Engine): AzaJsonCleanupFailure | undefined {
    let cause: unknown;
    try {
      if (engine.close()) return undefined;
      cause = new Error("Engine release failed");
    } catch (error) {
      cause = error;
    }
    if (this.cleanupFailure)
      cause = new AggregateError(
        [this.cleanupFailure.cause, cause],
        "Multiple engine releases failed",
      );
    this.cleanupFailure = { kind: "cleanup-failed", cause };
    return this.cleanupFailure;
  }

  private async attempt<Outcome extends AttemptOutcome>(
    call: (engine: Engine) => Outcome,
  ): Promise<Outcome | { readonly ok: false; readonly failure: LoadFailure }> {
    if (this.closing) return unavailable(this.cleanupFailure);
    // Even a warm call yields to close. A sibling can retire the engine during that yield.
    let opened = await this.loading;
    for (;;) {
      if (opened && !opened.ok) return opened;
      if (this.closing || this.cleanupFailure) return unavailable(this.cleanupFailure);
      const current = this.current;
      if (!current || (this.forced === undefined && demoted.has(current.carrier.load))) {
        // Publish the shared promise before a loader can reenter close().
        this.loading ??= Promise.resolve()
          .then(() => this.load())
          .finally(() => {
            this.loading = undefined;
          });
        // eslint-disable-next-line no-await-in-loop -- Retry only after the previous selection settles.
        opened = await this.loading;
        continue;
      }
      let outcome: Outcome | ReturnType<typeof unavailable>;
      try {
        outcome = call(current.engine);
      } catch (cause) {
        outcome = unavailable({ cause });
      }
      const failure = transportFailure(outcome);
      if (failure === undefined || this.forced !== undefined) return outcome;
      // Whole calls are pure and a new stream has consumed nothing. Refusals, cancellation and
      // stream progress never enter this retry.
      demoted.set(current.carrier.load, failure);
    }
  }
}
