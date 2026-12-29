// SPDX-License-Identifier: Apache-2.0
import { AzaJsonExactNumber } from "../../src/exact-number";
export type Value =
  | undefined
  | null
  | boolean
  | number
  | AzaJsonExactNumber
  | string
  | Value[]
  | { [key: string]: Value };

// Canonical output exposes the prototype on each data object. Only the
// parsed source tree changes, never the result or diagnostics envelopes.
function nullObjects(_key: string, value: Value) {
  if (value !== null && typeof value === "object" && !Array.isArray(value))
    Object.setPrototypeOf(value, null);
  return value;
}

// JSON.parse supplies a valid decimal token. Compare mathematical integers
// with the stored double, whose shortest printed spelling can hide rounding.
function losesNumber(token: string, value: number) {
  if (!Number.isFinite(value)) return true;
  if (value !== 0 && Math.abs(value) < 2 ** 53) return false;
  const [mantissa = "", exponent] = token.split(/[eE]/u);
  if (value === 0) return /[1-9]/u.test(mantissa);
  const [whole = "", fraction = ""] = mantissa.split(".");
  const digits = whole + fraction;
  const shift = Number(exponent ?? 0) - fraction.length;
  // Fractional rounding is allowed. Only append zeros for a finite
  // nonzero value, so even an enormous exponent cannot grow the result.
  if (shift < 0 && /[1-9]/u.test(digits.slice(shift))) return false;
  return BigInt(shift < 0 ? digits.slice(0, shift) : digits + "0".repeat(shift)) !== BigInt(value);
}

export type Representation = { exact: boolean; nullPrototype: boolean; converted?: boolean };
const repeatedKey = new Error("Repeated source key requires a duplicate policy");
export function sourceData(
  text: string,
  { exact, nullPrototype, converted }: Representation,
  members?: number,
): Value {
  function revive(key: string, item: Value, context?: { source?: string }) {
    if (typeof item === "number") {
      if (context?.source === undefined) throw new Error("Missing JSON number source");
      if (converted === true && !exact) {
        // parse_converted retains i64/u64 integers. All other numbers
        // are rounded to the nearest double, including very long integers.
        const token = context.source;
        if (Number.isSafeInteger(item) || token.length > 20 || /[.eE]/u.test(token)) return item;
        const n = BigInt(token);
        return n >= -(1n << 63n) && n < 1n << 64n ? new AzaJsonExactNumber(token) : item;
      }
      if (exact || losesNumber(context.source, item)) return new AzaJsonExactNumber(context.source);
    }
    if (members !== undefined && item !== null && typeof item === "object" && !Array.isArray(item))
      members -= Object.keys(item).length;
    return nullPrototype ? nullObjects(key, item) : item;
  }
  const value = JSON.parse(text, revive) as Value;
  if (members !== undefined && members !== 0) throw repeatedKey;
  return value;
}

export function decodeSource(
  text: string,
  members: number | undefined,
  representation: Representation,
) {
  try {
    const value = sourceData(text, representation, members);
    return { value, written: JSON.stringify(value) };
  } catch (error) {
    // Missing number provenance or raw JSON support invalidates the run.
    if (error === repeatedKey || error instanceof SyntaxError) return undefined;
    throw error;
  }
}
