// SPDX-License-Identifier: Apache-2.0

import { checkHelperOptions, configurationError, isPlainObject } from "./configuration-error";
import type { AzaJsonNormalizationRule } from "./normalize";
import type { ResolvedConversion } from "./normalize-convert";
import { isSimpleConversion, needsCompletedValue, SIMPLE_CONVERSIONS } from "./normalize-convert";
import type { AzaJsonNormalizationJson, JsonReader } from "./normalize-json";
import type { SourceSelection } from "./normalize-source";
import { defineOwn } from "./tree";

// Rule objects are immutable reusable declarations. Cache their own-field snapshots, never source
// readings: a renderer reuses its rule on every update without preparing a second configuration.
export type ResolvedRule = { readonly from: readonly SourceSelection[] | undefined } & (
  | {
      readonly kind: "value";
      readonly convert: readonly ResolvedConversion[] | undefined;
      readonly completion: ReturnType<typeof completionFor>;
    }
  | { readonly kind: "object"; readonly fields: Readonly<Record<string, AzaJsonNormalizationRule>> }
  | { readonly kind: "array"; readonly items: AzaJsonNormalizationRule }
  | { readonly kind: "first"; readonly first: readonly AzaJsonNormalizationRule[] }
  | {
      readonly kind: "collect";
      readonly collect: readonly AzaJsonNormalizationRule[];
      readonly convert: readonly ResolvedConversion[] | undefined;
    }
);
const rules = /* @__PURE__ */ new WeakMap<object, ResolvedRule>();

export const readNormalizationRule = (input: AzaJsonNormalizationRule): ResolvedRule => {
  if (isPlainObject(input)) {
    const cached = rules.get(input);
    if (cached !== undefined) return cached;
  }
  const found = new Map<object, ResolvedRule>();
  const pending: unknown[] = [input];
  while (pending.length > 0) {
    const next = pending.pop();
    if (!isPlainObject(next))
      throw invalidRule(
        "rule",
        "must be an object; use fields, items, or {} for an unchanged value",
      );
    if (rules.has(next) || found.has(next)) continue;
    const own = checkHelperOptions(next, [
      "kind",
      "from",
      "fields",
      "items",
      "convert",
      "first",
      "collect",
    ]);
    const from = readPaths(own.from);
    let rule: ResolvedRule;
    const kind = own.kind ?? inferKind(own);
    switch (kind) {
      case "value": {
        only(own, ["kind", "from", "convert"]);
        const convert = readConversions(own.convert);
        rule = {
          kind: "value",
          from,
          convert,
          completion: completionFor(convert),
        };
        break;
      }
      case "object": {
        only(own, ["kind", "from", "fields"]);
        if (!isPlainObject(own.fields))
          throw invalidRule("fields", "must map canonical field names to rules");
        const fields: Record<string, AzaJsonNormalizationRule> = {};
        for (const name of Object.getOwnPropertyNames(own.fields)) {
          const child: unknown = (own.fields as Record<string, unknown>)[name];
          pending.push(child);
          // The queue proves the child's shape before any source reading is touched.
          defineOwn(fields, name, child);
        }
        rule = { kind: "object", from, fields };
        break;
      }
      case "array":
        only(own, ["kind", "from", "items"]);
        pending.push(own.items);
        rule = { kind: "array", from, items: own.items as AzaJsonNormalizationRule };
        break;
      case "first":
      case "collect": {
        only(
          own,
          kind === "first" ? ["kind", "from", "first"] : ["kind", "from", "collect", "convert"],
        );
        const selection = kind === "first" ? "first" : "collect";
        const declarations = own[selection];
        if (!Array.isArray(declarations))
          throw invalidRule(selection, "must contain an ordered list of normalization rules");
        const choices: AzaJsonNormalizationRule[] = [];
        for (const declaration of declarations) {
          const child: unknown = declaration;
          pending.push(child);
          // The full rule graph is validated before these children can execute.
          choices.push(child as AzaJsonNormalizationRule);
        }
        rule =
          selection === "first"
            ? { kind: "first", from, first: choices }
            : {
                kind: "collect",
                from,
                collect: choices,
                convert: readConversions(own.convert),
              };
        break;
      }
      default:
        throw invalidRule("kind", 'must be "value", "object", "array", "first" or "collect"');
    }
    found.set(next, rule);
  }
  // Publish only after every child is checked: a rejected graph must not poison a later retry.
  for (const [source, rule] of found) {
    rules.set(source, rule);
    rules.set(rule, rule);
  }
  const result = rules.get(input);
  if (result === undefined) throw invalidRule("rule", "must contain a usable rule");
  return result;
};

const invalidRule = (field: string, explanation: string): TypeError =>
  configurationError({ kind: "invalid-options", field, reason: "normalization-rule" }, explanation);

// Infer only the shape; `only` still rejects mixed declarations instead of silently choosing one.
const inferKind = (own: Readonly<Record<string, unknown>>): ResolvedRule["kind"] => {
  if (own.first != null) return "first";
  if (own.collect != null) return "collect";
  if (own.fields != null) return "object";
  if (own.items != null) return "array";
  return "value";
};

// Reject misplaced fields as well as typos; silently ignoring `items` on a value rule loses the
// caller's requested transformation while presenting a successful-looking result.
const only = (own: Readonly<Record<string, unknown>>, names: readonly string[]): void => {
  for (const name of Object.keys(own))
    if (own[name] != null && !names.includes(name))
      throw invalidRule(name, "is not a field of this rule kind");
};

const readPaths = (input: unknown): readonly SourceSelection[] | undefined => {
  if (input == null) return undefined;
  if (typeof input === "string") return [[input]];
  if (!Array.isArray(input) && !isPlainObject(input))
    throw invalidRule(
      "from",
      "must be a source key or an ordered list of keys and paths; use [[]] for the current value",
    );
  const paths: SourceSelection[] = [];
  for (const selection of Array.isArray(input) ? input : [input]) {
    const rooted = isPlainObject(selection);
    const path: unknown = rooted ? checkHelperOptions(selection, ["root"]).root : selection;
    if (typeof path === "string") {
      paths.push(rooted ? { root: [path] } : [path]);
      continue;
    }
    if (!Array.isArray(path))
      throw invalidRule("from", "must contain paths made of keys and array indexes");
    const copy: (string | number)[] = [];
    for (const step of path) {
      if (
        typeof step !== "string" &&
        (typeof step !== "number" || !Number.isSafeInteger(step) || step < 0)
      )
        throw invalidRule(
          "from",
          "must contain only string keys and nonnegative safe integer indexes",
        );
      copy.push(step);
    }
    paths.push(rooted ? { root: copy } : copy);
  }
  return paths;
};

// Value and collection rules share one conversion contract and one immutable snapshot.
const readConversions = (input: unknown): readonly ResolvedConversion[] | undefined =>
  input == null
    ? undefined
    : (Array.isArray(input) ? input : [input]).map((step: unknown) => readConversion(step));

// A decoder establishes a new token boundary; later steps must use that reading's completion.
const completionFor = (steps: readonly ResolvedConversion[] | undefined) => {
  let decoded = false;
  for (const step of steps ?? []) {
    if (step.kind === "json") decoded = true;
    if (needsCompletedValue(step)) return decoded ? ("decoded" as const) : ("complete" as const);
  }
  return "progressive" as const;
};

const readConversion = (input: unknown): ResolvedConversion => {
  if (isSimpleConversion(input)) return { kind: input };
  if (typeof input === "string")
    throw invalidRule(
      "convert",
      `must be ${SIMPLE_CONVERSIONS.join(", ")}, or a configured conversion object`,
    );
  const own = checkHelperOptions(input, [
    "kind",
    "values",
    "from",
    "to",
    "min",
    "max",
    "mode",
    "separator",
    "decodeJson",
  ]);
  if (isSimpleConversion(own.kind)) {
    only(own, ["kind"]);
    return { kind: own.kind };
  }
  switch (own.kind) {
    case "json":
      only(own, ["kind", "decodeJson"]);
      if (!Object.hasOwn(own, "decodeJson") || typeof own.decodeJson !== "function")
        throw invalidRule(
          "convert",
          'takes imported `json` from "partial-json-repair", not { kind: "json" }',
        );
      return { kind: "json", read: own.decodeJson as JsonReader } as AzaJsonNormalizationJson & {
        readonly read: JsonReader;
      };
    case "lookup": {
      only(own, ["kind", "values"]);
      if (!isPlainObject(own.values))
        throw invalidRule("values", "must map exact source strings to scalar values");
      const values: Record<string, string | number | boolean | null> = {};
      for (const name of Object.getOwnPropertyNames(own.values)) {
        const value: unknown = (own.values as Record<string, unknown>)[name];
        if (
          value !== null &&
          typeof value !== "string" &&
          typeof value !== "number" &&
          typeof value !== "boolean"
        )
          throw invalidRule("values", "must contain only strings, numbers, booleans or null");
        defineOwn(values, name, value);
      }
      return { kind: "lookup", values };
    }
    case "scale":
      only(own, ["kind", "from", "to"]);
      return { kind: "scale", from: range(own.from, "from", true), to: range(own.to, "to", false) };
    case "clamp":
    case "within": {
      only(own, ["kind", "min", "max"]);
      const min = finite(own.min, "min");
      const max = finite(own.max, "max");
      if (min > max) throw invalidRule("max", "must be at least min");
      return { kind: own.kind, min, max };
    }
    case "round":
      only(own, ["kind", "mode"]);
      if (own.mode !== "nearest" && own.mode !== "floor" && own.mode !== "ceil")
        throw invalidRule("mode", 'must be "nearest", "floor" or "ceil"');
      return { kind: "round", mode: own.mode };
    case "join":
      only(own, ["kind", "separator"]);
      if (typeof own.separator !== "string")
        throw invalidRule("separator", "must be the text between joined strings");
      return { kind: "join", separator: own.separator };
    case "split": {
      only(own, ["kind", "separator"]);
      if (typeof own.separator === "string")
        return { kind: "split", separator: own.separator, prefixStable: true };
      if (!Array.isArray(own.separator))
        throw invalidRule("separator", "must be text or a list of nonempty literal separators");
      const separators: string[] = [];
      let prefixStable = true;
      for (const separator of own.separator) {
        if (typeof separator !== "string" || separator.length === 0)
          throw invalidRule(
            "separator",
            "list separators must be nonempty text; use an empty string alone to split code units",
          );
        separators.push(separator);
        if (separator.length > 1) prefixStable = false;
      }
      // A later long alternative can swallow delimiters that looked settled in its prefix.
      return {
        kind: "split",
        separator: separators,
        prefixStable: prefixStable || separators.length < 2,
      };
    }
    default:
      throw invalidRule("kind", "must name a supported normalization conversion");
  }
};

const finite = (value: unknown, field: string): number => {
  if (typeof value !== "number" || !Number.isFinite(value))
    throw invalidRule(field, "must be a finite number");
  return value;
};
const range = (value: unknown, field: string, distinct: boolean): readonly [number, number] => {
  if (!Array.isArray(value) || value.length !== 2)
    throw invalidRule(field, "must be a pair of finite endpoints");
  const low = finite(value[0], field);
  const high = finite(value[1], field);
  if (distinct && low === high) throw invalidRule(field, "must have distinct source endpoints");
  return [low, high];
};
