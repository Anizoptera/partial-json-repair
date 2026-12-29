// SPDX-License-Identifier: Apache-2.0

import { configurationError, isPlainObject } from "./configuration-error";

/** The array elements from `from` up to, not including, `to`. */
export type AzaJsonIndexBounds = {
  /** The first index taken; omitted, the first element. */
  readonly from?: number | null;
  /** The index after the last one taken; omitted, the end of the array. */
  readonly to?: number | null;
};

/** An `indexRange` segment: a run of array elements. Never an object member, whatever its key spells. */
export type AzaJsonIndexRange = {
  readonly kind: "index-range";
  matches(index: number): boolean;
  /** Its plain spelling, which a worker receives and the recorded corpus holds. */
  toJSON(): { readonly from: number; readonly to: number | null };
};

const FIELDS: readonly string[] = ["from", "to"];

/**
 * Matches the array elements from `from` up to, not including, `to`: the first ten rows, or
 * everything after a header row. An imported factory for the same reason as `keyMatch`: selecting
 * by exact key or index ships none of it (HLD D5).
 */
export const indexRange = (bounds: AzaJsonIndexBounds): AzaJsonIndexRange => {
  const read = (field: "from" | "to"): number | undefined => {
    const index = bounds[field] ?? undefined;
    if (index === undefined || (Number.isSafeInteger(index) && index >= 0)) return index;
    throw refused();
  };
  // A misspelled bound throws instead of silently widening what the path matches.
  if (!isPlainObject(bounds) || Object.keys(bounds).some((key) => !FIELDS.includes(key)))
    throw refused();
  const from = read("from") ?? 0;
  const to = read("to");
  const wire = Object.freeze({ from, to: to ?? null });
  return Object.freeze({
    kind: "index-range",
    matches: (index: number) => index >= from && (to === undefined || index < to),
    toJSON: () => wire,
  });
};

const refused = (): Error =>
  configurationError(
    { kind: "invalid-options", field: "indexRange", reason: "selector" },
    "takes `{ from?, to? }` with non-negative integers",
  );
