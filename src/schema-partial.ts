// SPDX-License-Identifier: Apache-2.0

/**
 * `projectPartial`: what a screen should show of a value still arriving, read against a compiled
 * schema (docs/API.md "Typed recovery", "While input arrives"). Its own module because rendering a
 * stream is a separate caller job from projecting a finished reply: an app that only calls `project`
 * ships none of this walk, and one that only renders ships none of the schema repairs (root
 * AGENTS.md "No coupling a caller does not need"). The Rust twin is `AzaJsonSchema::project`.
 */
import type { AzaJsonSchema } from "./schema";
import type { Open } from "./schema";
import type { AzaJsonParser } from "./parser-configuration";
import { atCut, below, isObject, openAt, readingsOf, readSchema, walkOf } from "./schema";
import type { AzaJson, AzaJsonCut } from "./types";

/**
 * One value's state while input arrives. `string`, `array` and `object` are values the input is
 * still writing; a finished one is `done`, so a caller switches on `kind` once to know both what
 * arrived and whether more may come. Numbers, booleans and null are never shown unfinished, so a
 * partial never shows `12` that becomes `123`.
 */
export type AzaJsonPartialValue =
  /** Not in the input yet: a member not written, or a number or literal the input ends inside. Never a made-up default. */
  | { readonly kind: "absent" }
  /**
   * This occurrence is complete. Not final: a later duplicate key, a dropped member or a refused
   * object can still change it, and each such change is reported.
   */
  | { readonly kind: "done"; readonly value: AzaJson }
  /** A string still being written: its text so far. */
  | { readonly kind: "string"; readonly text: string }
  /** An array still being written: its elements so far. */
  | { readonly kind: "array"; readonly items: readonly AzaJsonPartialValue[] }
  /**
   * An object still being written: every member the schema declares, in schema order, absent ones
   * included, then members the input holds that the schema does not declare, in source order. Pairs,
   * not an object, because an object would move integer-like keys to the front.
   */
  | {
      readonly kind: "object";
      readonly members: readonly (readonly [string, AzaJsonPartialValue])[];
    };

type OpenCut = { readonly open: NonNullable<Open>; readonly kind: AzaJsonCut["kind"] };

/** The one child the cut runs into; the next pass of `projectPartial`'s loop fills its slot. */
type Hole = {
  readonly node: number | undefined;
  readonly value: unknown;
  readonly cut: OpenCut;
  readonly put: (state: AzaJsonPartialValue) => void;
};

/**
 * The partial state of a value, read against `schema`. Pass a stream snapshot or an outcome: its
 * `cut` says what is still being written, and no `cut` means the input finished the value. For
 * `anyOf`/`oneOf` an object lists the members of the first branch the current members can still fit;
 * the shown branch may change while the object is open. Numbers, booleans and null show only when
 * complete, so a partial never shows `12` that becomes `123`.
 */
export const projectPartial = (
  schema: AzaJsonSchema,
  of: { readonly value: AzaJson; readonly cut?: AzaJsonCut | null | undefined },
  /** Keeps the schema's reading, so projecting every chunk reads it once; without it each call reads it. */
  parser?: AzaJsonParser | null,
): AzaJsonPartialValue => {
  const { checksAt, members, itemOf, additionalOf } = walkOf(
    readSchema(schema, readingsOf(parser)),
  );
  const ABSENT: AzaJsonPartialValue = { kind: "absent" };
  let hole: Hole | undefined;
  const field = (
    node: number | undefined,
    value: unknown,
    present: boolean,
    cut: OpenCut | undefined,
  ): AzaJsonPartialValue => {
    if (!present) return ABSENT;
    if (cut === undefined) return { kind: "done", value };
    // From here the value is still being written.
    const list = node === undefined ? [] : members(node, value, cut.open);
    const all = list.map((at) => checksAt(at)).filter((found) => found !== undefined);
    // `x-atomic`: hidden until complete, so a screen never shows half a URL or id.
    if (all.some((found) => found.atomic)) return ABSENT;
    // `x-gate`: an object waits until each gate member is present and complete (the cut no longer
    // runs into it), so a renderer that branches on a tag never starts on the wrong one.
    if (
      isObject(value) &&
      all.some((found) =>
        found.gate.some(
          (name) => !Object.hasOwn(value, name) || below(cut.open, name) !== undefined,
        ),
      )
    ) {
      return ABSENT;
    }
    if (atCut(cut.open)) {
      if (cut.kind === "string" && typeof value === "string")
        return { kind: "string", text: value };
      // The value holds the number as written, but more digits may follow.
      if (cut.kind === "number" || cut.kind === "missing" || cut.kind === "discarded")
        return ABSENT;
    }
    const childCut = (step: string | number) => {
      const open = below(cut.open, step);
      return open === undefined ? undefined : { open, kind: cut.kind };
    };
    // A child the cut does not run into is finished (or absent) and answers at once; the one it runs
    // into is left as a hole for the loop, so the walk never recurses down a deep cut.
    const child = (
      at: number | undefined,
      item: unknown,
      has: boolean,
      inner: OpenCut | undefined,
      put: (state: AzaJsonPartialValue) => void,
    ): AzaJsonPartialValue => {
      if (!has) return ABSENT;
      if (inner === undefined) return { kind: "done", value: item };
      hole = { node: at, value: item, cut: inner, put };
      return ABSENT;
    };
    if (Array.isArray(value)) {
      const items: AzaJsonPartialValue[] = [];
      value.forEach((item, at) => {
        items.push(
          child(itemOf(list, at), item, true, childCut(at), (state) => {
            items[at] = state;
          }),
        );
      });
      return { kind: "array", items };
    }
    if (isObject(value)) {
      const listed: [string, AzaJsonPartialValue][] = [];
      const seen = new Set<string>();
      for (const found of all) {
        for (const [name, declared] of found.properties) {
          if (seen.has(name)) continue;
          seen.add(name);
          const has = Object.hasOwn(value, name);
          const slot = listed.length;
          const state = child(
            declared,
            has ? value[name] : undefined,
            has,
            childCut(name),
            (done) => {
              listed[slot] = [name, done];
            },
          );
          listed.push([name, state]);
        }
      }
      const rest = additionalOf(list);
      for (const key of Object.keys(value)) {
        if (seen.has(key)) continue;
        seen.add(key);
        const slot = listed.length;
        const state = child(rest, value[key], true, childCut(key), (done) => {
          listed[slot] = [key, done];
        });
        listed.push([key, state]);
      }
      return { kind: "object", members: listed };
    }
    return { kind: "done", value };
  };
  // An item the value leaves out is none of the values shown: under its name may stand an earlier one,
  // which is complete. The cut then lies between the items of the container around it.
  const left =
    of.cut != null &&
    of.cut.path.length > 0 &&
    (of.cut.kind === "missing" || of.cut.kind === "discarded");
  const cut: OpenCut | undefined =
    of.cut == null
      ? undefined
      : left
        ? { open: openAt(of.cut.path.slice(0, -1)), kind: "between" }
        : { open: openAt(of.cut.path), kind: of.cut.kind };
  const root = field(0, of.value, true, cut);
  // At most one hole per level, left by the child the cut runs into; fill them top-down.
  for (let next = hole; next !== undefined; next = hole) {
    hole = undefined;
    next.put(field(next.node, next.value, true, next.cut));
  }
  return root;
};
