// SPDX-License-Identifier: Apache-2.0

import { digitValue } from "./chars";
import { AzaJsonExactNumber } from "./exact-number";
import { jsonSpelling, needsExact } from "./number-fidelity";

// Explicit conversion asks for numeric meaning, not JSON spelling. Read the whole completed input;
// empty input, malformed separators and a numeric prefix followed by other content must fail.
export function convertedNumber(source: string): number | AzaJsonExactNumber | undefined {
  let text = source.trim();
  const negative = text.charCodeAt(0) === 0x2d;
  const sign = negative || text.charCodeAt(0) === 0x2b ? 1 : 0;
  // A numeric opener excludes empty input and named literals before native conversion.
  const first = text.charCodeAt(sign);
  if (digitValue(first) >= 10 && first !== 0x2e) return undefined;
  const marker = text.charCodeAt(sign + 1) | 0x20;
  const radix =
    text.charCodeAt(sign) === 0x30
      ? marker === 0x78
        ? 16
        : marker === 0x62
          ? 2
          : marker === 0x6f
            ? 8
            : 10
      : 10;
  if (text.includes("_")) {
    let integer = true;
    for (let at = sign; at < text.length; at++) {
      const c = text.charCodeAt(at);
      if (radix === 10 && (c === 0x2e || (c | 0x20) === 0x65)) integer = false;
      if (c !== 0x5f) continue;
      if (
        digitValue(text.charCodeAt(at - 1)) >= radix ||
        digitValue(text.charCodeAt(at + 1)) >= radix ||
        (radix === 10 && integer && text.charCodeAt(sign) === 0x30)
      )
        return undefined;
    }
    text = text.replaceAll("_", "");
  }
  // Native conversion both validates the complete spelling and supplies its rounded value.
  // Radix signs are applied separately because Number accepts only unsigned radix prefixes.
  const unsigned = radix === 10 ? text : text.slice(sign);
  let value = Number(unsigned);
  if (Number.isNaN(value)) return undefined;
  if (radix === 10) {
    text = jsonSpelling(text);
  } else {
    // Successful whole radix conversion proves BigInt's syntax; retain its digits before rounding.
    const magnitude = BigInt(unsigned);
    text = negative ? `-${magnitude}` : String(magnitude);
    if (negative) value = -value;
  }
  return needsExact(text, value) ? new AzaJsonExactNumber(text) : value;
}
