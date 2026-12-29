// SPDX-License-Identifier: Apache-2.0

// Existing public tests use this entry only under a forced carrier. Export shared vocabulary,
// never TS recovery verbs: a missing adapter capability must fail rather than pass by fallback.
import { readFileSync } from "node:fs";
import { afterAll, afterEach } from "vitest";
import { WasmEngine } from "../../rust/js-adapters/src/wasm-engine";
import { NativeEngine } from "../../rust/js-adapters/src/native-engine";
import { loadBunFfi } from "../../rust/js-adapters/src/bun-ffi";
import { AzaJsonEngineParser } from "../../rust/js-adapters/src/engine-parser";
import type { AzaJsonConfiguredEngine } from "../../rust/js-adapters/src/engine-parser";
import type { EngineStreamingOptions } from "../../rust/js-adapters/src/engine-configuration";
import type { AzaJsonParserOptions, AzaJsonStreamParserOptions } from "../../src/options";
import type { AzaJsonInput } from "../../src/types";
import type { AzaJsonChunkSource } from "../../src/transport";
import type { AzaJsonStreamOptions } from "../../src/stream";
import { resolveOptions } from "../../src/options";
import { splitSignal, streamSettings } from "../../src/stream-settings";
import { sourceFragments } from "../../src/source-fragments";
import {
  manualEngineStream,
  rejectedManualEngineStream,
} from "../../rust/js-adapters/src/manual-stream";

export { COMPAT, LLM_BALANCED, LLM_FULL, STRICT } from "../../src/presets";
export { diagnostics } from "../../src/report";
export { locations } from "../../src/positions";
export { select, skip } from "../../src/selection-feature";
export { ANY, ANY_DEPTH } from "../../src/selector";
export { isExactNumber } from "../../src/exact-number";
// The host codec consumes the JS value returned by the engine; it does not recover source input.
export { stringify } from "../../src/stringify";
export { ownedView } from "../../src/snapshot-owned";
export { sharedView } from "../../src/snapshot-shared";
export { decodedFragments } from "../../src/decoded-fragments";
export { sourceFragments } from "../../src/source-fragments";
export { streamPacing } from "../../src/stream-pacing";
export { STREAMING_PREVIEW } from "../../src/streaming-preview";
export { NETWORK_PREVIEW } from "../../src/network-preview";
export { unfrozenSharedView } from "../../src/snapshot-unfrozen";

const artifact = process.env.PJR_TEST_ENGINE_ARTIFACT;
if (artifact === undefined || artifact === "")
  throw new Error("PJR_TEST_ENGINE_ARTIFACT must name the built engine artifact.");
const carrier = process.env.PJR_TEST_ENGINE;
const loaded =
  carrier === "wasm"
    ? await WasmEngine.load(readFileSync(artifact))
    : carrier === "napi"
      ? NativeEngine.load(artifact)
      : carrier === "bun-ffi"
        ? loadBunFfi(artifact)
        : undefined;
if (loaded === undefined) throw new Error("PJR_TEST_ENGINE must be wasm, napi or bun-ffi.");
if (!loaded.ok) throw new Error(`Cannot load forced ${carrier} engine`, { cause: loaded.failure });
export const engine: AzaJsonConfiguredEngine = loaded.value;
const releases = new Set<() => void | Promise<void>>();
afterEach(async () => {
  // Tests written for GC-owned TS configurations may omit close. Foreign handles must not leak
  // between cases, even when an assertion throws; join all releases before reporting a failure.
  const pending = [...releases];
  releases.clear();
  const results = await Promise.allSettled(
    pending.map((release) => Promise.resolve().then(release)),
  );
  const failures = results.flatMap((result) => {
    if (result.status === "fulfilled") return [];
    const cause: unknown = result.reason;
    return [cause];
  });
  if (failures.length > 0) throw new AggregateError(failures, "Engine test cleanup failed");
});
afterAll(() => {
  if (!engine.close()) throw new Error("Engine test carrier release failed");
});

export function initParser(options?: AzaJsonParserOptions): AzaJsonEngineParser {
  return makeParser(options, true);
}

function makeParser(options: AzaJsonParserOptions | undefined, retain: boolean) {
  let inherited: AzaJsonParserOptions = {};
  const resolved = resolveOptions(options, undefined, (captured) => {
    inherited = captured;
  });
  return configured(resolved, inherited, retain);
}

function configured(
  options: ReturnType<typeof resolveOptions>,
  inherited: AzaJsonParserOptions,
  retain = false,
) {
  const result = engine.configureResolved(options);
  if (!result.ok) throw new Error("Engine test configuration failed", { cause: result.failure });
  const parser = new AzaJsonEngineParser(result.value, options, inherited);
  if (retain)
    releases.add(() => {
      const closed = parser.close();
      if (!closed.ok)
        throw new Error("Engine test parser release failed", { cause: closed.failure });
    });
  return parser;
}

function releaseOwner(parser: AzaJsonEngineParser): void {
  const closed = parser.close();
  // Let Vitest retain both the original assertion/option error and a cleanup failure.
  if (!closed.ok)
    releases.add(() => {
      throw new Error("Engine test owner release failed", { cause: closed.failure });
    });
}

type CallOptions = AzaJsonParserOptions | AzaJsonEngineParser;
function call<Output>(
  options: CallOptions | undefined,
  run: (parser: AzaJsonEngineParser) => Output,
) {
  if (options instanceof AzaJsonEngineParser) return run(options);
  const parser = makeParser(options, false);
  try {
    return run(parser);
  } finally {
    releaseOwner(parser);
  }
}

export const parse = (
  input: AzaJsonInput,
  options?: CallOptions,
  overrides?: AzaJsonParserOptions,
) => call(options, (parser) => parser.parse(input, overrides));
export const repair = (
  input: AzaJsonInput,
  options?: CallOptions,
  overrides?: AzaJsonParserOptions,
) => call(options, (parser) => parser.repair(input, overrides));
export const findJsonSpan = (
  input: AzaJsonInput,
  options?: CallOptions,
  overrides?: AzaJsonParserOptions,
) => call(options, (parser) => parser.findJsonSpan(input, overrides));
export const parseMany = (
  input: AzaJsonInput,
  options?: CallOptions,
  overrides?: AzaJsonParserOptions,
) => call(options, (parser) => parser.parseMany(input, overrides));

function streamMode(settings: ReturnType<typeof streamSettings>): EngineStreamingOptions {
  // Unsupported delivery is an explicit gap, never an excuse to scan through TS in this run.
  if (settings.view?.mode === "live")
    throw new Error("Engine public-test entry does not yet support live views.");
  return settings.fragments
    ? {
        fragments:
          settings.opts.selection?.picks.streamReader === undefined ? true : sourceFragments,
        summary: settings.summary,
      }
    : {
        summary: settings.summary,
        ...(settings.view === undefined
          ? {}
          : {
              view:
                settings.view.mode === "shared" && settings.view.freezeClosed === false
                  ? ("unfrozen" as const)
                  : settings.view.mode,
            }),
      };
}

export function parseStream(
  source: AzaJsonChunkSource,
  options?: AzaJsonStreamOptions | AzaJsonEngineParser,
  streamOptions?: AzaJsonStreamOptions,
) {
  const supplied = options instanceof AzaJsonEngineParser;
  const [requested, signal] = splitSignal(supplied ? streamOptions : options);
  const settings = streamSettings(requested, supplied ? options.options : undefined);
  const mode = streamMode(settings);
  const parser = supplied ? options : configured(settings.opts, {});
  const parsed = parser.parseStream(source, mode, signal, settings);
  if (!supplied) releaseOwner(parser);
  const close = parsed.close;
  const release = async () => {
    releases.delete(release);
    const closed = await close();
    if (!closed.ok) throw new Error("Engine test source release failed", { cause: closed.failure });
  };
  releases.add(release);
  return parsed;
}

export function createStreamParser(
  options?: AzaJsonStreamParserOptions | AzaJsonEngineParser,
  streamOptions?: AzaJsonStreamParserOptions,
) {
  const settings =
    options instanceof AzaJsonEngineParser
      ? streamSettings(streamOptions, options.options)
      : streamSettings(options);
  const mode = { ...streamMode(settings), pull: true as const };
  const supplied = options instanceof AzaJsonEngineParser;
  const parser = supplied ? options : configured(settings.opts, {});
  let result: ReturnType<AzaJsonEngineParser["createStreamParser"]>;
  try {
    result = parser.createStreamParser(mode);
  } finally {
    if (!supplied) {
      releaseOwner(parser);
    }
  }
  if (!result.ok) return rejectedManualEngineStream(result.failure, settings.opts, mode);
  const stream = result.value;
  let released: boolean | undefined;
  const release = () => {
    released ??= stream.close() !== false;
    releases.delete(release);
    if (!released) throw new Error("Engine test stream release failed");
  };
  releases.add(release);
  return manualEngineStream(stream, settings.opts, mode, release, settings);
}
