// SPDX-License-Identifier: Apache-2.0

import { isExactNumber } from "./exact-number";
import { convertedNumber } from "./number-conversion";
import type { AzaJsonResult, AzaJsonCut, AzaJsonRecovery, AzaJsonStreamFailure } from "./types";
import type { AzaJsonNormalizationJson, JsonReader } from "./normalize-json";

// One runtime vocabulary drives both short declarations and their argument-free object forms.
export const SIMPLE_CONVERSIONS = [
  "number",
  "string",
  "entries",
  "mean",
  "trim",
  "lowercase",
] as const;
type SimpleConversion = (typeof SIMPLE_CONVERSIONS)[number];
export const isSimpleConversion = (value: unknown): value is SimpleConversion =>
  typeof value === "string" && SIMPLE_CONVERSIONS.some((kind) => kind === value);

/** Every business mapping and arithmetic choice is explicit, with no evaluation language. */
export type AzaJsonNormalizationConversion =
  | SimpleConversion
  | AzaJsonNormalizationJson
  | { readonly kind: SimpleConversion }
  | {
      readonly kind: "lookup";
      readonly values: Readonly<Record<string, string | number | boolean | null>>;
    }
  | {
      readonly kind: "scale";
      readonly from: readonly [number, number];
      readonly to: readonly [number, number];
    }
  | { readonly kind: "clamp"; readonly min: number; readonly max: number }
  | { readonly kind: "within"; readonly min: number; readonly max: number }
  | { readonly kind: "round"; readonly mode: "nearest" | "floor" | "ceil" }
  | { readonly kind: "join"; readonly separator: string }
  | { readonly kind: "split"; readonly separator: string | readonly string[] };

// Convenient declaration forms are resolved once, before execution; the value loop stays typed.
export type ResolvedConversion =
  | Exclude<AzaJsonNormalizationConversion, string | { readonly kind: "split" | "json" }>
  | (AzaJsonNormalizationJson & { readonly read: JsonReader })
  | {
      readonly kind: "split";
      readonly separator: string | readonly string[];
      readonly prefixStable: boolean;
    };

export type ConversionFailure = {
  readonly reason:
    | "number-syntax"
    | "wrong-type"
    | "unmapped-value"
    | "inexact-number"
    | "non-finite"
    | "empty-mean"
    | "invalid-range"
    | "out-of-range"
    | "json";
  readonly cause?: AzaJsonStreamFailure;
};

export type Converted = AzaJsonResult<unknown, ConversionFailure> & {
  readonly __proto__?: null;
  readonly split?: number | "all";
  readonly entries?: true;
  readonly decoded?: AzaJsonCut | null;
  readonly present?: false;
  readonly recovered?: AzaJsonRecovery;
};

export const needsCompletedValue = (step: ResolvedConversion): boolean =>
  step.kind !== "join" &&
  step.kind !== "split" &&
  step.kind !== "entries" &&
  step.kind !== "string" &&
  step.kind !== "json" &&
  step.kind !== "trim" &&
  step.kind !== "lowercase";

// Ordinary failed steps keep the selected original, never an intermediate conversion.
// A refused decoder separately carries its engine's recovery and typed cause for inspection.
export const convertNormalized = (
  input: unknown,
  steps: readonly ResolvedConversion[],
  incomplete = false,
): Converted => {
  let value = input;
  let stablePrefix = typeof input === "string";
  let split: number | "all" | undefined;
  let entries = false;
  let decoded: AzaJsonCut | null | undefined;
  for (const step of steps) {
    // Collections contain usable contributors; their mean stays useful as more arrive.
    // Decoded arrays instead retain their own token cut and cannot use that exemption.
    if (
      incomplete &&
      !(step.kind === "mean" && decoded === undefined) &&
      typeof value !== "number" &&
      !isExactNumber(value) &&
      needsCompletedValue(step)
    )
      return { __proto__: null, ok: true, value: undefined, present: false };
    switch (step.kind) {
      case "json": {
        if (typeof value !== "string") break;
        const result = step.read(value, incomplete);
        if (!result.ok) {
          const recovered = Object.hasOwn(result.failure, "recovered")
            ? result.failure.recovered
            : undefined;
          const failure: ConversionFailure = { reason: "json", cause: result.failure };
          return recovered === undefined
            ? { ok: false, failure }
            : {
                ok: false,
                failure,
                recovered,
                decoded: recovered.cut ?? null,
              };
        }
        if (result.value === undefined)
          return { __proto__: null, ok: true, value: undefined, present: false };
        value = result.value.value;
        decoded = result.value.complete ? null : result.value.cut;
        if (
          decoded !== null &&
          decoded.path.length === 0 &&
          (decoded.kind === "number" || decoded.kind === "missing" || decoded.kind === "discarded")
        )
          return { __proto__: null, ok: true, value: undefined, present: false };
        incomplete = decoded !== null;
        break;
      }
      case "string":
        if (isExactNumber(value)) value = value.text;
        else if ((typeof value === "object" && value !== null) || typeof value === "function")
          return { ok: false, failure: { reason: "wrong-type" } };
        else value = Object.is(value, -0) ? "-0" : String(value);
        break;
      case "entries": {
        if (
          typeof value !== "object" ||
          value === null ||
          Array.isArray(value) ||
          isExactNumber(value)
        )
          return { ok: false, failure: { reason: "wrong-type" } };
        const pairs: [string, unknown][] = [];
        for (const key of Object.keys(value)) {
          const descriptor = Object.getOwnPropertyDescriptor(value, key);
          if (descriptor === undefined || !Object.hasOwn(descriptor, "value"))
            return { ok: false, failure: { reason: "wrong-type" } };
          pairs.push([key, descriptor.value]);
        }
        value = pairs;
        entries = true;
        break;
      }
      case "trim":
      case "lowercase":
        if (typeof value !== "string") return { ok: false, failure: { reason: "wrong-type" } };
        value = step.kind === "trim" ? value.trim() : value.toLowerCase();
        // Contextual case mappings can change a preceding delimiter as more text arrives.
        if (step.kind === "lowercase") stablePrefix = false;
        break;
      case "number": {
        if (typeof value === "number" || isExactNumber(value)) break;
        const converted = typeof value === "string" ? convertedNumber(value) : undefined;
        if (converted === undefined) return { ok: false, failure: { reason: "number-syntax" } };
        value = converted;
        break;
      }
      case "lookup": {
        if (typeof value !== "string") return { ok: false, failure: { reason: "wrong-type" } };
        const descriptor = Object.getOwnPropertyDescriptor(step.values, value);
        if (descriptor === undefined || !Object.hasOwn(descriptor, "value"))
          return { ok: false, failure: { reason: "unmapped-value" } };
        value = descriptor.value;
        break;
      }
      case "join": {
        if (typeof value === "string") break;
        if (!Array.isArray(value) || !value.every((item: unknown) => typeof item === "string"))
          return { ok: false, failure: { reason: "wrong-type" } };
        value = value.join(step.separator);
        stablePrefix = false;
        split = undefined;
        entries = false;
        break;
      }
      case "split": {
        if (typeof value !== "string") return { ok: false, failure: { reason: "wrong-type" } };
        const parts = splitText(value, step.separator);
        value = parts;
        split = stablePrefix && step.prefixStable ? parts.length - 1 : "all";
        break;
      }
      case "mean": {
        if (!Array.isArray(value)) return { ok: false, failure: { reason: "wrong-type" } };
        if (value.length === 0) return { ok: false, failure: { reason: "empty-mean" } };
        // Same-sign differences cannot overflow; opposite-sign values need weighted terms.
        // Dividing every value first would erase a repeated smallest subnormal.
        let mean = 0;
        let count = 0;
        for (const item of value) {
          const number = finiteNumber(item);
          if (!number.ok) return number;
          count++;
          mean =
            count === 1
              ? number.value
              : Math.sign(mean) === Math.sign(number.value)
                ? mean + (number.value - mean) / count
                : mean * (1 - 1 / count) + number.value / count;
        }
        if (!Number.isFinite(mean)) return { ok: false, failure: { reason: "non-finite" } };
        value = mean;
        break;
      }
      case "clamp":
      case "within":
      case "round":
      case "scale": {
        const number = finiteNumber(value);
        if (!number.ok) return number;
        if (step.kind === "scale") {
          const [low, high] = step.from;
          const [start, end] = step.to;
          if (low === high) return { ok: false, failure: { reason: "invalid-range" } };
          // Configured endpoints are finite; direct returns also preserve their signed zeros.
          if (Object.is(start, end) || number.value === low) {
            value = start;
            break;
          }
          if (number.value === high) {
            value = end;
            break;
          }
          // Halve both differences if subtraction overflows; the ratio is unchanged. Interpolate
          // opposite-sign endpoints as weighted terms, so a finite midpoint stays finite.
          const span = high - low;
          const offset = number.value - low;
          const fraction =
            Number.isFinite(span) && Number.isFinite(offset)
              ? offset / span
              : (number.value / 2 - low / 2) / (high / 2 - low / 2);
          if (Number.isFinite(fraction)) {
            if (Math.sign(start) === Math.sign(end)) {
              value = start + fraction * (end - start);
              // The finite start can cancel a product as large as twice the largest double.
              // Halving bounds that product so cancellation can recover a finite result.
              if (!Number.isFinite(value)) value = (start / 2 + fraction * ((end - start) / 2)) * 2;
            } else value = start * (1 - fraction) + end * fraction;
          } else {
            // A tiny source span can overflow the ratio even for an identity map. Multiplying
            // first is needed only when both the ratio and the alternative slope overflow.
            const delta = end - start;
            const slope = delta / span;
            value = start + (Number.isFinite(slope) ? offset * slope : (offset * delta) / span);
          }
        } else if (step.kind === "within") {
          // Eligibility must precede scaling: clamping would fabricate a plausible endpoint.
          if (number.value < step.min || number.value > step.max)
            return { ok: false, failure: { reason: "out-of-range" } };
          value = number.value;
        } else if (step.kind === "clamp") {
          if (step.min > step.max) return { ok: false, failure: { reason: "invalid-range" } };
          value = Math.min(step.max, Math.max(step.min, number.value));
        } else {
          value =
            step.mode === "nearest"
              ? Math.round(number.value)
              : step.mode === "floor"
                ? Math.floor(number.value)
                : Math.ceil(number.value);
        }
        if (typeof value !== "number" || !Number.isFinite(value))
          return { ok: false, failure: { reason: "non-finite" } };
      }
    }
  }
  const result: Converted = entries
    ? { __proto__: null, ok: true, value, entries: true }
    : split === undefined
      ? { __proto__: null, ok: true, value }
      : { __proto__: null, ok: true, value, split };
  return decoded === undefined ? result : { __proto__: null, ...result, decoded };
};

// Cache next literal matches: an absent delimiter must not rescan every growing suffix.
// Equal-position matches follow declaration order; no delimiter has regex meaning.
const splitText = (text: string, separators: string | readonly string[]): string[] => {
  if (typeof separators === "string") return text.split(separators);
  const positions = separators.map((separator) => text.indexOf(separator));
  const parts: string[] = [];
  let start = 0;
  while (true) {
    let next = text.length;
    let selected: string | undefined;
    for (let index = 0; index < positions.length; index++) {
      const position = positions[index];
      if (position !== undefined && position >= 0 && position < next) {
        next = position;
        selected = separators[index];
      }
    }
    if (selected === undefined) break;
    parts.push(text.slice(start, next));
    start = next + selected.length;
    for (let index = 0; index < positions.length; index++) {
      const position = positions[index];
      const separator = separators[index];
      if (position !== undefined && position >= 0 && position < start && separator !== undefined)
        positions[index] = text.indexOf(separator, start);
    }
  }
  parts.push(text.slice(start));
  return parts;
};

// Exact-number arithmetic requires an exact double; callers must not lose preserved digits just
// because a later scale or clamp happens to accept Number(text).
const finiteNumber = (value: unknown): AzaJsonResult<number, ConversionFailure> => {
  if (isExactNumber(value)) {
    const converted = value.toNumber();
    return converted.ok ? converted : { ok: false, failure: { reason: "inexact-number" } };
  }
  if (typeof value !== "number") return { ok: false, failure: { reason: "wrong-type" } };
  return Number.isFinite(value)
    ? { ok: true, value }
    : { ok: false, failure: { reason: "non-finite" } };
};
