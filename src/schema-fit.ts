// SPDX-License-Identifier: Apache-2.0

/**
 * The `schema-*` repairs `project` applies to a recovered value (docs/API.md "Schema repairs"). Its
 * own module, imported only by `project.ts`, so an app that renders partials ships none of it (root
 * AGENTS.md "No coupling a caller does not need"). Each kind is a `recover` switch; all are on by
 * default except the typo match. The Rust twin is `rust/.../src/schema/fit.rs`.
 */
import { AzaJsonExactNumber } from "./exact-number";
import { plainNumber } from "./json-number-syntax";
import { needsExact } from "./number-fidelity";
import type { AzaJsonFit, AzaJsonSchemaRepairKind, Checks, Compiled } from "./schema";
import { INTEGER, NUMBER, STRING, forbidsAll, isObject, strip, typeBits, walkOf } from "./schema";
import { defineOwn } from "./tree";

/** Which `schema-*` kinds a projection applies, read once from the resolved `recover` switches. */
export type Fitting = {
  readonly keyAlias: boolean;
  readonly keyTypo: boolean;
  readonly numberCast: boolean;
  readonly extraKey: boolean;
  readonly exactNumbers: boolean;
};

/**
 * Applies the switched-on `schema-*` kinds and returns the fitted value with what changed, in walk
 * order. A fit only moves the value toward what the author evidently meant (a key they misspelled, a
 * number they quoted, a member nobody asked for), and nothing is invented, so a member the input
 * never spelled cannot appear. Copy on write: an unchanged subtree is the caller's own object.
 */
export const fitSchema = (
  schema: Compiled,
  root: unknown,
  how: Fitting,
): { value: unknown; fits: AzaJsonFit[] } => {
  // Union branches are chosen by what the value fits after these same repairs (`Forgive`).
  const { checksAt, members, itemOf, additionalOf } = walkOf(schema, {
    casts: (found, text) => how.numberCast && cast([found], text, how.exactNumbers) !== undefined,
    renames: (key, open) => aliasOf(key, open, how)?.[0],
    drops: how.extraKey,
  });
  const fits: AzaJsonFit[] = [];
  const record = (kind: AzaJsonSchemaRepairKind, path: (string | number)[], key?: string): void => {
    fits.push({ kind, path: key === undefined ? path.slice() : [...path, key], valueIndex: 0 });
  };
  // Values nest as deep as the input does, so the walk never recurses (a host stack frame per level
  // would throw `RangeError` on deep input). `enter` fits one level and returns its frame: the
  // container, which children are left, and which schema node each child takes. The loop below
  // visits children depth first and folds each result back into its parent, copying the parent only
  // when a child changed. A leaf gets no frame (most values are leaves): `enter` returns `undefined`
  // and leaves the fitted value in `leafValue`.
  const path: (string | number)[] = [];
  let leafValue: unknown;
  const leaf = (value: unknown): Frame | undefined => {
    leafValue = value;
    return undefined;
  };
  const enter = (node: number | undefined, value: unknown): Frame | undefined => {
    if (node === undefined) return leaf(value);
    const list = members(node, value, undefined);
    if (Array.isArray(value)) {
      return {
        source: value,
        count: value.length,
        i: 0,
        child: (index) => itemOf(list, index as number),
      };
    }
    if (typeof value === "string") {
      if (!how.numberCast) return leaf(value);
      const number = cast(
        list.map((member) => checksAt(member)),
        value,
        how.exactNumbers,
      );
      if (number === undefined) return leaf(value);
      record("schema-number-cast", path);
      return leaf(number);
    }
    if (!isObject(value)) return leaf(value);
    const rest = additionalOf(list);
    // Names the schema knows: its properties, and required names it does not describe (those take
    // the `additionalProperties` schema, as in JSON Schema).
    const declared = new Map<string, number | undefined>();
    for (const found of list.map((member) => checksAt(member))) {
      if (found === undefined) continue;
      for (const [name, child] of found.properties)
        if (!declared.has(name)) declared.set(name, child);
      for (const name of found.required) if (!declared.has(name)) declared.set(name, rest);
    }
    // Only a schema that forbids other members (`additionalProperties: false`, a closed type) makes
    // an undeclared key droppable: an allowed member is data, not noise.
    const closed = rest !== undefined && forbidsAll(schema, rest);
    let object = value;
    // A schema that declares no members says nothing about keys, so it renames and drops nothing.
    if (declared.size > 0 && (how.keyAlias || how.keyTypo || how.extraKey)) {
      const keys = Object.keys(value);
      // An exact key always beats an alias: a field the input already spelled is never a target.
      const open = [...declared.keys()].filter((name) => !Object.hasOwn(value, name));
      let rebuilt: Record<string, unknown> | undefined;
      const target = (): Record<string, unknown> => {
        if (rebuilt !== undefined) return rebuilt;
        // Same prototype as the input, so a null-prototype result stays one.
        const made: Record<string, unknown> =
          Object.getPrototypeOf(value) === null
            ? (Object.create(null) as Record<string, unknown>)
            : {};
        rebuilt = made;
        return made;
      };
      keys.forEach((key, index) => {
        const member = value[key];
        let name = key;
        let drop = false;
        if (!declared.has(key)) {
          const alias = aliasOf(key, open, how);
          if (alias !== undefined) {
            record(alias[1], path, alias[0]);
            name = alias[0];
          } else if (how.extraKey && closed) {
            record("schema-extra-key", path, key);
            drop = true;
          }
        }
        if (rebuilt === undefined && (name !== key || drop)) {
          // First change: copy the members before it, then continue into the copy.
          const copy = target();
          for (const earlier of keys.slice(0, index)) defineOwn(copy, earlier, value[earlier]);
        }
        // `defineOwn` keeps the duplicate rule: two aliases of one field resolve like duplicate keys,
        // last value at the first position.
        if (rebuilt !== undefined && !drop) defineOwn(rebuilt, name, member);
      });
      if (rebuilt !== undefined) object = rebuilt;
    }
    // A renamed or trimmed object is already a private copy; only the caller's own object is copied.
    const keys = Object.keys(object);
    return {
      source: object,
      original: value,
      keys,
      count: keys.length,
      i: 0,
      child: (key) => (declared.has(key as string) ? declared.get(key as string) : rest),
    };
  };
  const keyAt = (frame: Frame): string | number => frame.keys?.[frame.i] ?? frame.i;
  /** Writes a fitted child into its parent, copying the parent at its first changed child. */
  const fold = (parent: Frame, result: unknown): void => {
    const key = keyAt(parent);
    parent.i++;
    const source = parent.source as Record<string | number, unknown>;
    if (result === source[key]) return;
    if (Array.isArray(source)) {
      parent.out ??= source.slice();
      (parent.out as unknown[])[key as number] = result;
    } else {
      parent.out ??= source === parent.original ? copyObject(source) : source;
      defineOwn(parent.out as Record<string, unknown>, key as string, result);
    }
  };
  const first = enter(0, root);
  if (first === undefined) return { value: leafValue, fits };
  const stack: Frame[] = [first];
  for (let top = stack.at(-1); top !== undefined; top = stack.at(-1)) {
    if (top.i < top.count) {
      const key = keyAt(top);
      path.push(key);
      const child = enter(top.child(key), (top.source as Record<string | number, unknown>)[key]);
      if (child !== undefined) {
        stack.push(child);
        continue;
      }
      path.pop();
      fold(top, leafValue);
      continue;
    }
    stack.pop();
    const result = top.out ?? top.source;
    const parent = stack.at(-1);
    if (parent === undefined) return { value: result, fits };
    path.pop();
    fold(parent, result);
  }
  return { value: root, fits };
};

/** One level of the fit walk; see `fitSchema`. */
type Frame = {
  /** The value at this level: the input's own, or a private copy after renames and drops. */
  readonly source: unknown;
  /** The caller's object when `source` may be it, so a change copies instead of writing into it. */
  readonly original?: unknown;
  /** An object's keys; an array has none, since its keys are its indices. */
  readonly keys?: readonly string[];
  readonly count: number;
  readonly child: (key: string | number) => number | undefined;
  /** Next child to visit. */
  i: number;
  /** The copy made at the first changed child. */
  out?: unknown;
};

const copyObject = (value: Record<string, unknown>): Record<string, unknown> =>
  Object.getPrototypeOf(value) === null
    ? (Object.assign(Object.create(null), value) as Record<string, unknown>)
    : { ...value };

/**
 * The number `text` spells, when the schema here wants a number and no string, and the text is a
 * plain JSON number (no sign, radix or spacing repair): those would be guesses on top of the cast.
 * An integer-only field takes only an integral value.
 */
const cast = (
  list: readonly (Checks | undefined)[],
  text: string,
  exactNumbers: boolean,
): number | AzaJsonExactNumber | undefined => {
  let wanted = 0;
  for (const found of list) {
    const types = found?.types;
    if (types === undefined || (types & STRING) !== 0) return undefined;
    wanted |= types;
  }
  if ((wanted & (NUMBER | INTEGER)) === 0 || !plainNumber(text)) return undefined;
  const double = Number(text);
  const number = exactNumbers || needsExact(text, double) ? new AzaJsonExactNumber(text) : double;
  return (typeBits(number) & wanted) === 0 ? undefined : number;
};

/**
 * The one declared, not yet spelled field `key` names, and the kind that names it: `schema-key-alias`
 * when equal once case, `_` and `-` are ignored; else `schema-key-typo` when, for keys of 4+
 * characters (where one edit is a typo rather than another word), within one insertion, deletion,
 * substitution or adjacent swap. Two candidates on a rung are ambiguous and the key stays as written;
 * any equal candidate, even an ambiguous one, stops the typo rung, which is the weaker evidence.
 */
const aliasOf = (
  key: string,
  open: readonly string[],
  how: Fitting,
): [string, AzaJsonSchemaRepairKind] | undefined => {
  if (!how.keyAlias && !how.keyTypo) return undefined;
  const folded = foldKey(key);
  const equal = open.filter((name) => foldKey(name) === folded);
  if (equal.length > 0) {
    const [only] = equal;
    return equal.length === 1 && only !== undefined && how.keyAlias
      ? [only, "schema-key-alias"]
      : undefined;
  }
  // Code points, as the Rust twin compares `char`s: a surrogate pair is one character, not two.
  const points = Array.from(folded);
  if (!how.keyTypo || points.length < 4) return undefined;
  const near = open.filter((name) => oneEdit(points, Array.from(foldKey(name))));
  const [match] = near;
  return near.length === 1 && match !== undefined ? [match, "schema-key-typo"] : undefined;
};

const foldKey = (text: string): string => strip(text, "_-");

/**
 * Whether `a` and `b` differ by exactly one insertion, deletion, substitution or adjacent swap
 * (restricted Damerau-Levenshtein distance 1). Linear: past the common prefix, the rest must match
 * after skipping one character on one or both sides, or after one swap. Arrays of code points, as the
 * Rust twin compares `char`s.
 */
const oneEdit = (a: readonly string[], b: readonly string[]): boolean => {
  let start = 0;
  while (start < a.length && start < b.length && a[start] === b[start]) start++;
  const x = a.slice(start);
  const y = b.slice(start);
  const tail = (p: readonly string[], q: readonly string[]) =>
    p.length === q.length && p.every((c, i) => c === q[i]);
  if (x.length === y.length) {
    if (x.length === 0) return false;
    return (
      tail(x.slice(1), y.slice(1)) ||
      (x.length >= 2 && x[0] === y[1] && x[1] === y[0] && tail(x.slice(2), y.slice(2)))
    );
  }
  if (x.length === y.length + 1) return tail(x.slice(1), y);
  if (y.length === x.length + 1) return tail(x, y.slice(1));
  return false;
};
