// SPDX-License-Identifier: Apache-2.0

import { DEFAULT_OPTIONS } from "./options";
import { createStreamParser } from "./parser-stream";
import { ownedView } from "./snapshot-owned";
import { parseResolved } from "./whole-input";

declare const jsonConversionBrand: unique symbol;

/** An imported conversion, so declaring an ordinary rule never ships a JSON parser. */
export type AzaJsonNormalizationJson = {
  readonly kind: "json";
  readonly [jsonConversionBrand]: true;
};

// EOF changes token meaning: an open encoded string needs the actual streaming mechanism.
// Its owned reading survives closure; no decoder state or source pump escapes this call.
const readJson = (text: string, incomplete: boolean) => {
  if (!incomplete) {
    const result = parseResolved<Record<never, never>>(DEFAULT_OPTIONS, text);
    return result.ok ? { ok: true as const, value: result } : result;
  }
  const parser = createStreamParser({ view: ownedView });
  try {
    for (const result of parser.feed(text))
      return result.ok ? { ok: true as const, value: result } : result;
    return parser.snapshot();
  } finally {
    parser.close();
  }
};

export type JsonReader = typeof readJson;

// The type-only brand requires the imported value without a runtime marker or registry.
export const json: AzaJsonNormalizationJson = /* @__PURE__ */ Object.freeze({
  kind: "json" as const,
  decodeJson: readJson,
}) as AzaJsonNormalizationJson & { readonly decodeJson: JsonReader };
