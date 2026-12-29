// SPDX-License-Identifier: Apache-2.0

import type { NativeEngine } from "./native-engine";
import type { WasmEngine, WasmEngineStream } from "./wasm-engine";
import type { EngineStreamOptions } from "./engine-configuration";
import type { EngineBoundaryFailure, EngineUnsupportedOption } from "./engine-wire";
import type { AzaJsonParserOptions, ResolvedOptions } from "../../../src/options";
import type {
  AzaJsonCleanupFailure,
  AzaJsonConfigurationFailure,
  AzaJsonInput,
  AzaJsonParserClosedFailure,
  AzaJsonResult,
} from "../../../src/types";
import { resolveOptions } from "../../../src/options";
import { bareFailure } from "../../../src/parser-outcome";
import { driveEngineStream, rejectedEngineSource } from "./engine-source";
import type { EngineStreamControls } from "./engine-preview";
import { manualEngineStream } from "./manual-stream";
import type { AzaJsonChunkSource } from "../../../src/transport";
import type { AzaJsonStopSignal } from "../../../src/stop-signal";

// Both real engines own the same byte protocol; this handle adds configuration lifetime only.
export type AzaJsonConfiguredEngine = NativeEngine | WasmEngine;
// Native cleanup may return void; WASM also reports a rejected handle release.
export type AzaJsonEngineStream = Omit<WasmEngineStream, "close"> & { close(): boolean | void };
type CallFailure = EngineBoundaryFailure | EngineUnsupportedOption | AzaJsonParserClosedFailure;
type CallResult<Output> =
  | Output
  | {
      readonly ok: false;
      readonly failure: CallFailure | AzaJsonCleanupFailure;
      readonly completed?: Output;
    };

// The parked test facade exercises every verb on one foreign configuration; it is not an npm entry.
export class AzaJsonEngineParser {
  private released: AzaJsonResult<undefined, AzaJsonCleanupFailure> | undefined;

  constructor(
    private readonly engine: AzaJsonConfiguredEngine,
    readonly options: ResolvedOptions,
    private readonly inherited: AzaJsonParserOptions,
  ) {}

  parse(input: AzaJsonInput, overrides?: AzaJsonParserOptions) {
    return this.call(overrides, (engine) => engine.parse(input));
  }

  repair(input: AzaJsonInput, overrides?: AzaJsonParserOptions) {
    return this.call(overrides, (engine) => engine.repair(input));
  }

  findJsonSpan(input: AzaJsonInput, overrides?: AzaJsonParserOptions) {
    return this.call(overrides, (engine) => engine.findJsonSpan(input));
  }

  parseMany(input: AzaJsonInput, overrides?: AzaJsonParserOptions) {
    const mode = { wholeInput: true, pull: true } as const;
    const result = this.call(overrides, (engine, settings) => {
      const stream: AzaJsonResult<
        AzaJsonEngineStream,
        EngineBoundaryFailure | EngineUnsupportedOption | AzaJsonConfigurationFailure
      > = engine.createStream(mode);
      return { stream, settings };
    });
    if ("ok" in result) {
      // An override can fail release after creating its independently owned cursor. No input
      // was read, so abandon that cursor rather than leaking it as a completed result.
      const { completed, ...failed } = result;
      let failure = result.failure;
      try {
        if (completed?.stream.ok && completed.stream.value.close() === false)
          failure = {
            kind: "cleanup-failed",
            cause: new AggregateError(
              [result.failure, new Error("Engine iterator release failed")],
              "Engine configuration and iterator release failed",
            ),
          };
      } catch (cause) {
        failure = {
          kind: "cleanup-failed",
          cause: new AggregateError(
            [result.failure, cause],
            "Engine configuration and iterator release failed",
          ),
        };
      }
      return [{ ...failed, failure }].values();
    }
    if (!result.stream.ok)
      return [bareFailure(result.stream.failure, result.settings.diagnostics)].values();
    const stream = result.stream.value;
    // The foreign cursor owns its configuration independently; returning or throwing into the
    // shared drain releases that cursor even before its first pull.
    return manualEngineStream(stream, result.settings, mode, () => {
      if (stream.close() === false) throw new Error("Engine iterator release failed");
    }).feed(input);
  }

  createStreamParser(
    options?: EngineStreamOptions,
  ): AzaJsonResult<AzaJsonEngineStream, CallFailure | AzaJsonConfigurationFailure> {
    if (this.released !== undefined)
      return { ok: false, failure: { kind: "parser-closed" } } as const;
    return this.engine.createStream(options);
  }

  parseStream(
    source: AzaJsonChunkSource,
    options?: EngineStreamOptions | null,
    signal?: AzaJsonStopSignal | null,
    controls?: EngineStreamControls,
  ) {
    const created = this.createStreamParser(options ?? undefined);
    return created.ok
      ? driveEngineStream(
          created.value,
          this.options,
          options ?? undefined,
          source,
          signal ?? undefined,
          controls,
        )
      : rejectedEngineSource(
          bareFailure(created.failure, this.options.diagnostics),
          options ?? undefined,
        );
  }

  readonly close = (): AzaJsonResult<undefined, AzaJsonCleanupFailure> => {
    // Preserve the first result: repeating close must neither release again nor hide a failed release.
    this.released ??= this.engine.close()
      ? { ok: true, value: undefined }
      : {
          ok: false,
          failure: { kind: "cleanup-failed", cause: new Error("Engine parser release failed") },
        };
    return this.released;
  };

  [Symbol.dispose](): void {
    this.close();
  }

  private call<Output extends object>(
    overrides: AzaJsonParserOptions | undefined,
    run: (engine: AzaJsonConfiguredEngine, settings: ResolvedOptions) => Output,
  ): CallResult<Output> {
    // Invalid overrides remain caller errors even after close; capture them before touching input.
    const requested =
      overrides === undefined ? this.options : resolveOptions(overrides, this.inherited);
    if (this.released !== undefined)
      return bareFailure({ kind: "parser-closed" }, requested.diagnostics);
    if (overrides === undefined) return run(this.engine, requested);
    const configured = this.engine.configureResolved(requested);
    if (!configured.ok) return bareFailure(configured.failure, requested.diagnostics);
    let completed: Output;
    let released: boolean;
    try {
      completed = run(configured.value, requested);
    } finally {
      released = configured.value.close();
    }
    // A release failure cannot turn successful work into apparent success or erase its result.
    return released
      ? completed
      : {
          ...bareFailure(
            { kind: "cleanup-failed" as const, cause: new Error("Engine override release failed") },
            requested.diagnostics,
          ),
          completed,
        };
  }
}
