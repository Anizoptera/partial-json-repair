// SPDX-License-Identifier: Apache-2.0

import { configurationError } from "./configuration-error";

/**
 * Selector segments that match text instead of naming one key: search without knowing the exact
 * key (`keyMatch`), or by a scalar's value (`valueMatch`). The HLD's structural search is selection
 * with these segments, so matches come with paths, spans, early stop and fragments for free.
 *
 * Why imported factories and not plain `{ contains }` objects: an app that selects only exact keys
 * must not ship text matching (HLD D5). Each segment carries its own `matches`; the selector only
 * calls it, so validation and matching live here and leave every bundle that imports neither
 * factory. `toJSON` keeps the plain spelling (`{ contains }`, `{ value: { equals } }`): it is what a
 * worker receives and what the recorded corpus and the Rust runner read, and the worker and the
 * corpus reader rebuild segments through these factories.
 */

/** How a key or value text is compared. A key has no `equals`: an exact key is the plain string segment. */
export type AzaJsonKeyTest =
  | { readonly contains: string }
  | { readonly prefix: string }
  | { readonly suffix: string };
export type AzaJsonValueTest = AzaJsonKeyTest | { readonly equals: string };

/** A `keyMatch` segment: an object member whose decoded key passes the test. Never an array element. */
export type AzaJsonKeyMatch = {
  readonly kind: "key-match";
  readonly test: AzaJsonKeyTest;
  matches(text: string): boolean;
  toJSON(): AzaJsonKeyTest;
};

/**
 * A `valueMatch` segment, only as a path's LAST step: the matched scalar's text must pass. Strings
 * test their decoded text; numbers, booleans and null their JavaScript spelling (`String(value)`,
 * which the Rust package reproduces). A tested path never matches a container or an unfinished
 * scalar: a prefix shown before the test can decide could fail it later, a value that looks right
 * and is not, so a tested match leaves only when its scalar completes.
 */
export type AzaJsonValueMatch = {
  readonly kind: "value-match";
  readonly test: AzaJsonValueTest;
  matches(text: string): boolean;
  toJSON(): { readonly value: AzaJsonValueTest };
};

const FIELDS = ["equals", "contains", "prefix", "suffix"] as const;

/**
 * Exactly one own string field among the allowed ones: an extra or misspelled field throws instead
 * of being ignored, so a typo can never silently widen what a search matches.
 */
const readTest = (test: unknown, allowEquals: boolean, field: string): AzaJsonValueTest => {
  const keys = typeof test === "object" && test !== null ? Object.keys(test) : [];
  const [name] = keys;
  const value = name === undefined ? undefined : (test as Record<string, unknown>)[name];
  if (
    keys.length !== 1 ||
    !FIELDS.includes(name as (typeof FIELDS)[number]) ||
    (name === "equals" && !allowEquals) ||
    typeof value !== "string"
  )
    throw configurationError(
      { kind: "invalid-options", field, reason: "selector" },
      allowEquals
        ? "takes exactly one of `{ equals }`, `{ contains }`, `{ prefix }`, `{ suffix }` with a string"
        : "takes exactly one of `{ contains }`, `{ prefix }`, `{ suffix }` with a string; an exact key is the plain string segment",
    );
  return Object.freeze({ [name as string]: value }) as AzaJsonValueTest;
};

const tester = (test: AzaJsonValueTest): ((text: string) => boolean) => {
  if ("equals" in test) return (text) => text === test.equals;
  if ("contains" in test) return (text) => text.includes(test.contains);
  if ("prefix" in test) return (text) => text.startsWith(test.prefix);
  return (text) => text.endsWith(test.suffix);
};

/** Matches an object member whose decoded key contains, starts with or ends with the text. */
export const keyMatch = (test: AzaJsonKeyTest): AzaJsonKeyMatch => {
  const read = readTest(test, false, "keyMatch") as AzaJsonKeyTest;
  return Object.freeze({
    kind: "key-match",
    test: read,
    matches: tester(read),
    toJSON: () => read,
  });
};

/** Ends a path: the completed scalar whose text equals, contains, starts or ends with the text. */
export const valueMatch = (test: AzaJsonValueTest): AzaJsonValueMatch => {
  const read = readTest(test, true, "valueMatch");
  const wire = Object.freeze({ value: read });
  return Object.freeze({
    kind: "value-match",
    test: read,
    matches: tester(read),
    toJSON: () => wire,
  });
};
