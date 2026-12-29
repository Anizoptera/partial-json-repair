// SPDX-License-Identifier: Apache-2.0

/** Load one portable WASM engine explicitly and bind its parser options once. */

import type { AzaJsonParserOptions as ParserOptions } from "../../../src/options";
import type { AzaJsonEngineParser } from "./engine-parser";
import type { AzaJsonResult as Result } from "../../../src/types";
import { initialize } from "./wasm-init";
import type { WasmParserFailure, WasmSource } from "./wasm-init";

export type { WasmParserFailure, WasmSource } from "./wasm-init";

export function initParser<O extends ParserOptions = Record<never, never>>(
  source: WasmSource,
  options?: O,
): Promise<Result<AzaJsonEngineParser, WasmParserFailure>> {
  return initialize(source, options, async () => {
    const response = await fetch(new URL("./partial_json_repair_wasm.wasm", import.meta.url));
    if (!response.ok) throw new Error(`HTTP ${String(response.status)}`);
    return response.arrayBuffer();
  });
}
