// SPDX-License-Identifier: Apache-2.0

/** Bind one explicit WASM source to one validated parser configuration. */

import { resolveOptions } from "../../../src/options";
import type { AzaJsonParserOptions as ParserOptions } from "../../../src/options";
import { AzaJsonEngineParser } from "./engine-parser";
import type { EngineBoundaryFailure, EngineUnsupportedOption } from "./engine-wire";
import type {
  AzaJsonConfigurationFailure as ConfigurationFailure,
  AzaJsonResult as Result,
} from "../../../src/types";
import { WasmEngine } from "./wasm-engine";
import type { WasmEngineLoadFailure } from "./wasm-engine";

export type WasmSource =
  | WebAssembly.Module
  | ArrayBuffer
  | ArrayBufferView<ArrayBuffer>
  | "bundled";

export type WasmParserFailure =
  | WasmEngineLoadFailure
  | ConfigurationFailure
  | EngineBoundaryFailure
  | EngineUnsupportedOption;

export async function initialize<O extends ParserOptions = Record<never, never>>(
  source: WasmSource,
  options: O | undefined,
  bundled: () => Promise<ArrayBuffer>,
): Promise<Result<AzaJsonEngineParser, WasmParserFailure>> {
  // Configuration errors must precede fetching, compiling or allocating a foreign parser.
  let settings: ParserOptions = {};
  const resolved = resolveOptions(options, undefined, (captured) => {
    settings = captured;
  });
  let input: Exclude<WasmSource, "bundled">;
  if (source === "bundled") {
    try {
      input = await bundled();
    } catch (cause) {
      return {
        ok: false,
        failure: { kind: "wasm-engine-load-failed", reason: "compile", cause },
      };
    }
  } else input = source;
  const loaded = await WasmEngine.load(input);
  if (!loaded.ok) return loaded;
  const configured = loaded.value.configureResolved(resolved);
  if (!configured.ok) return configured;
  return {
    ok: true,
    value: new AzaJsonEngineParser(configured.value, resolved, settings),
  };
}
