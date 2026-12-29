// SPDX-License-Identifier: Apache-2.0

import { isExactNumber } from "./exact-number";

/**
 * The shape of every value a parse delivered: per path (array elements folded into `items`), how
 * often it occurred, its types, and the length ranges of its strings and arrays. Each delivered root
 * folds in and is released, so the summary holds the distinct paths plus one root at a time. Roots
 * accumulate into one summary, which is what a JSONL file needs.
 */
export type AzaJsonShape = {
  count: number;
  types: Partial<Record<AzaJsonShapeType, number>>;
  /** String length in UTF-16 units, over every string at this path. */
  stringLength?: AzaJsonRange;
  /** Item count, over every array at this path. */
  arrayLength?: AzaJsonRange;
  /** Object members by key; a null-prototype record, so `__proto__` is an ordinary key. */
  keys?: Record<string, AzaJsonShape>;
  items?: AzaJsonShape;
};
/** `undefined` is a recovered JavaScript `undefined`: the value holds it, so the summary says so. */
export type AzaJsonShapeType =
  | "object"
  | "array"
  | "string"
  | "number"
  | "boolean"
  | "null"
  | "undefined";
export type AzaJsonRange = { min: number; max: number };

const node = (): AzaJsonShape => ({ count: 0, types: {} });

const widen = (range: AzaJsonRange | undefined, n: number): AzaJsonRange =>
  range === undefined
    ? { min: n, max: n }
    : { min: Math.min(range.min, n), max: Math.max(range.max, n) };

const note = (shape: AzaJsonShape, type: AzaJsonShapeType): void => {
  shape.count++;
  shape.types[type] = (shape.types[type] ?? 0) + 1;
};

/** The summary shared by every root's filter: one trie for the whole input, bounded by `maxPaths`. */
export type ShapeTrie = {
  readonly root: AzaJsonShape;
  readonly maxPaths: number;
  /** Values not added because their path would pass `maxPaths`; their subtrees are not summarised. */
  omitted: number;
  /** Distinct paths in the trie, the root included. */
  paths: number;
};

export const shapeTrie = (maxPaths: number): ShapeTrie => ({
  root: node(),
  maxPaths,
  omitted: 0,
  paths: 1,
});

const join = (a: AzaJsonRange | undefined, b: AzaJsonRange | undefined): AzaJsonRange | undefined =>
  a === undefined
    ? b && { min: b.min, max: b.max }
    : b === undefined
      ? a
      : widen(widen(a, b.min), b.max);

/** A damage account being summed: repairs and refusals add up, `confidence` keeps the lowest. */
export type DamageSum = { counts: { repairs: number; errors: number }; confidence: number };

export const addDamage = (
  sum: DamageSum | undefined,
  add: {
    readonly counts: { readonly repairs: number; readonly errors: number };
    readonly confidence: number;
  },
): DamageSum => {
  const into = sum ?? { counts: { repairs: 0, errors: 0 }, confidence: 1 };
  into.counts.repairs += add.counts.repairs;
  into.counts.errors += add.counts.errors;
  into.confidence = Math.min(into.confidence, add.confidence);
  return into;
};

/**
 * Folds summary `from` into `into` as one pass over both inputs would: counts, types and ranges add
 * up, new paths join within `into`'s bound and a subtree left out counts its whole count in
 * `omitted`. The one merge walk: the verb commits each delivered root with it, `mergeShapes`
 * combines separate calls with it. An explicit stack, never recursion.
 */
export const foldShape = (into: ShapeTrie, from: AzaJsonShape, omitted = 0): void => {
  into.omitted += omitted;
  const work: [AzaJsonShape, AzaJsonShape][] = [[from, into.root]];
  for (let next = work.pop(); next !== undefined; next = work.pop()) {
    const [source, target] = next;
    target.count += source.count;
    for (const type in source.types) {
      const key = type as AzaJsonShapeType;
      target.types[key] = (target.types[key] ?? 0) + (source.types[key] ?? 0);
    }
    const strings = join(target.stringLength, source.stringLength);
    if (strings !== undefined) target.stringLength = strings;
    const arrays = join(target.arrayLength, source.arrayLength);
    if (arrays !== undefined) target.arrayLength = arrays;
    if (source.items !== undefined) {
      if (target.items === undefined && into.paths >= into.maxPaths)
        into.omitted += source.items.count;
      else {
        if (target.items === undefined) into.paths++;
        work.push([source.items, (target.items ??= node())]);
      }
    }
    if (source.keys !== undefined)
      for (const key of Object.keys(source.keys)) {
        const child = source.keys[key] as AzaJsonShape;
        let known = target.keys?.[key];
        if (known === undefined) {
          if (into.paths >= into.maxPaths) {
            into.omitted += child.count;
            continue;
          }
          into.paths++;
          known = node();
          (target.keys ??= Object.create(null) as Record<string, AzaJsonShape>)[key] = known;
        }
        work.push([child, known]);
      }
  }
};

/**
 * Folds one delivered value into `trie`. A value whose path would pass `maxPaths` is counted once in
 * `omitted` with everything inside it, and its subtree is not walked. An explicit stack, never
 * recursion, so a deep value cannot exhaust the host stack.
 *
 * Why fold the built value and not the builder's placement events: the builder revises what it
 * placed (duplicate keys keep the last value, unbracketed lists are wrapped after their first root,
 * `reject` empties a refused object), so only the delivered value is the answer. Parsing and walking
 * it was also 2.5-3.4x faster than the event fold, which switched off the clean-input fast paths.
 */
export const foldValue = (trie: ShapeTrie, value: unknown): void => {
  const work: [AzaJsonShape, unknown][] = [[trie.root, value]];
  const make = (): AzaJsonShape | undefined => {
    if (trie.paths >= trie.maxPaths) {
      trie.omitted++;
      return undefined;
    }
    trie.paths++;
    return node();
  };
  for (let next = work.pop(); next !== undefined; next = work.pop()) {
    const [at, v] = next;
    if (typeof v === "string") {
      note(at, "string");
      at.stringLength = widen(at.stringLength, v.length);
    } else if (typeof v === "number" || typeof v === "bigint" || isExactNumber(v))
      note(at, "number");
    else if (typeof v === "boolean") note(at, "boolean");
    else if (v === null) note(at, "null");
    else if (v === undefined) note(at, "undefined");
    else if (Array.isArray(v)) {
      note(at, "array");
      at.arrayLength = widen(at.arrayLength, v.length);
      for (const item of v as unknown[]) {
        const child = at.items ?? make();
        if (child === undefined) continue;
        at.items = child;
        work.push([child, item]);
      }
    } else {
      note(at, "object");
      const record = v as Record<string, unknown>;
      for (const key of Object.keys(record)) {
        const child = at.keys?.[key] ?? make();
        if (child === undefined) continue;
        (at.keys ??= Object.create(null) as Record<string, AzaJsonShape>)[key] = child;
        work.push([child, record[key]]);
      }
    }
  }
};
