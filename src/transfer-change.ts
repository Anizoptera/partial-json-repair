// SPDX-License-Identifier: Apache-2.0

import { isExactNumber } from "./exact-number";
import { transferTextWork } from "./transfer-text";
import type { TransferTextEdit } from "./transfer-text";
import { transferContentIndex } from "./transfer-index";
import type { TransferContentScope, TransferPath as Path } from "./transfer-index";
import { encodeTransferValue, isTransferIndex, transferExactText } from "./transfer-value";
import type { TransferValueFailure, TransferValueNode } from "./transfer-value";
import type { AzaJsonResult } from "./types";

export type TransferChange =
  | {
      readonly kind: "replace";
      readonly path: readonly string[];
      readonly value: readonly TransferValueNode[];
    }
  | {
      readonly kind: "text";
      readonly path: readonly string[];
      readonly edits: readonly TransferTextEdit[];
    }
  | { readonly kind: "remove"; readonly path: readonly string[] }
  | { readonly kind: "length"; readonly path: readonly string[]; readonly length: number }
  | { readonly kind: "copy"; readonly path: readonly string[]; readonly from: readonly string[] }
  | { readonly kind: "link"; readonly path: readonly string[]; readonly from: readonly string[] };

export type TransferReading = {
  readonly value: unknown;
  // Keep only the preceding reading's locations. A live object may move and change together;
  // its old receiver value, not the mutable source object, is the comparison baseline.
  readonly references?: WeakMap<object, Path | undefined>;
};
type Plan = {
  readonly changes: readonly TransferChange[];
  readonly references: WeakMap<object, Path | undefined>;
};
type Frame = {
  readonly before: unknown;
  readonly after: unknown;
  readonly present: boolean;
  readonly path: Path | undefined;
  readonly origin: Path | undefined;
  readonly copied?: true;
};

// Keep ancestry linked during traversal. Only changes pay for full wire paths, not every level
// of every unchanged node; a first replacement uses a flat payload rather than descendant paths.
const pathOf = (path: Path | undefined): string[] => {
  const keys: string[] = [];
  for (let step = path; step !== undefined; step = step.parent) keys.push(step.key);
  return keys.reverse();
};

export const transferChangeWork = function* (
  before: TransferReading | undefined,
  after: unknown,
): IterableIterator<undefined, AzaJsonResult<Plan, TransferValueFailure>> {
  const changes: TransferChange[] = [];
  const pending: Frame[] = [
    {
      before: before?.value,
      after,
      present: before !== undefined,
      path: undefined,
      origin: undefined,
    },
  ];
  // FIFO preserves the insertion order of members first encountered in the same reading.
  const replacements: (Frame | undefined)[] = [];
  let replacementAt = 0;
  const seen = new WeakMap<object, Path | undefined>();
  const claimed = new Map<object, object>();
  let content: ReturnType<typeof transferContentIndex> | undefined;
  let contentScope: TransferContentScope = "scalars";
  // Locations belong only to the preceding receiver value, never mutable producer objects.
  // Build once on demand; unchanged and append-only readings pay no indexing pass.
  const retainedContent = (value: unknown) => {
    if (before === undefined) return undefined;
    content ??= transferContentIndex(before.value, contentScope);
    return content(value);
  };
  const relocated = (value: object, path: Path | undefined): Frame | undefined => {
    if (before?.references?.has(value) !== true) return undefined;
    const from = pathOf(before.references.get(value));
    let old = before.value;
    for (const key of from) {
      if (typeof old !== "object" || old === null || !Object.hasOwn(old, key)) return undefined;
      const member = Object.getOwnPropertyDescriptor(old, key);
      if (member === undefined || !Object.hasOwn(member, "value")) return undefined;
      old = member.value;
    }
    changes.push({ kind: "copy", path: pathOf(path), from });
    seen.set(value, path);
    return {
      before: old,
      after: value,
      present: true,
      path,
      origin: before.references.get(value),
      copied: true,
    };
  };
  const claim = (
    old: object,
    value: object,
    path: Path | undefined,
    origin: Path | undefined,
  ): void => {
    const prior = claimed.get(old);
    // Splitting a former alias requires a distinct receiver identity even when both new values
    // are equal. Copy the prior value locally instead of retransmitting its unchanged payload.
    if (prior !== undefined && prior !== value)
      changes.push({ kind: "copy", path: pathOf(path), from: pathOf(origin) });
    else claimed.set(old, value);
  };
  try {
    while (pending.length > 0 || replacementAt < replacements.length) {
      while (pending.length > 0) {
        yield;
        const frame = pending.pop();
        if (frame === undefined) break;
        const { before: old, after: value, present, path, origin } = frame;
        const oldExact = present && isExactNumber(old);
        const valueExact = isExactNumber(value);
        const oldContainer = typeof old === "object" && old !== null && !oldExact;
        const valueContainer = typeof value === "object" && value !== null && !valueExact;
        if (typeof value === "object" && value !== null) {
          if (seen.has(value) && seen.get(value) !== path) {
            // Read links after ordinary changes: their source is the first occurrence, whose value
            // must already be settled. This also preserves cycles without a recursive traversal.
            if (!present || !Object.is(old, value))
              changes.push({ kind: "link", path: pathOf(path), from: pathOf(seen.get(value)) });
            continue;
          }
          seen.set(value, path);
        }
        if (present && Object.is(old, value) && !valueContainer) continue;
        if (oldExact && valueExact) {
          const text = transferExactText(old);
          if (text !== undefined && text === transferExactText(value)) {
            if (frame.copied !== true) claim(old, value, path, origin);
            continue;
          }
        }
        const appendOnly =
          typeof old === "string" && typeof value === "string" && value.startsWith(old);
        if (present && typeof old === "string" && typeof value === "string") {
          if (appendOnly)
            changes.push({
              kind: "text",
              path: pathOf(path),
              edits: [[old.length, 0, value.slice(old.length)]],
            });
          else replacements.push(frame);
          continue;
        }
        if (
          !present ||
          !oldContainer ||
          !valueContainer ||
          Array.isArray(old) !== Array.isArray(value) ||
          Object.getPrototypeOf(old) !== Object.getPrototypeOf(value)
        ) {
          if (typeof value === "object" && value !== null) seen.delete(value);
          // A moved live container can introduce fresh children when its retained state is visited.
          if (valueContainer) contentScope = "subtrees";
          replacements.push(frame);
          continue;
        }
        if (frame.copied !== true) claim(old, value, path, origin);
        const array = Array.isArray(value);
        const keys = Object.keys(value);
        // JavaScript enumerates array-index keys first; only named keys have insertion order.
        let ordered = 0;
        if (!array)
          while (ordered < keys.length && isTransferIndex(keys[ordered] ?? "", 0xffffffff))
            ordered++;
        let reorderFrom: number | undefined;
        if (array && (old as unknown[]).length !== value.length)
          changes.push({ kind: "length", path: pathOf(path), length: value.length });
        for (const key of Object.keys(old)) {
          const retained = Object.hasOwn(value, key);
          if (!retained && (!array || Number(key) < value.length))
            changes.push({ kind: "remove", path: pathOf({ parent: path, key }) });
          else if (
            !array &&
            retained &&
            reorderFrom === undefined &&
            !isTransferIndex(key, 0xffffffff)
          ) {
            if (keys[ordered] === key) ordered++;
            else reorderFrom = ordered;
          }
        }
        if (reorderFrom !== undefined) {
          for (let index = reorderFrom; index < keys.length; index++) {
            const key = keys[index];
            if (key === undefined) continue;
            const target = pathOf({ parent: path, key });
            if (Object.hasOwn(old, key)) {
              changes.push(
                { kind: "remove", path: target },
                { kind: "copy", path: target, from: pathOf({ parent: origin, key }) },
              );
            } else changes.push({ kind: "replace", path: target, value: [["null"]] });
          }
        }
        // Reverse the work stack, not the value: first occurrences retain source member order.
        for (let index = keys.length - 1; index >= 0; index--) {
          const key = keys[index];
          if (key === undefined) continue;
          if (array && !isTransferIndex(key, value.length))
            return {
              ok: false,
              failure: {
                kind: "invalid-transfer-value",
                message: "An array change must name an index inside its length.",
              },
            };
          const member = Object.getOwnPropertyDescriptor(value, key);
          const prior = Object.getOwnPropertyDescriptor(old, key);
          if (
            member === undefined ||
            !Object.hasOwn(member, "value") ||
            (prior !== undefined && !Object.hasOwn(prior, "value"))
          )
            return {
              ok: false,
              failure: {
                kind: "invalid-transfer-value",
                message: "Transfer changes require own data members, not accessors.",
              },
            };
          const child = { parent: path, key };
          pending.push({
            before: prior?.value,
            after: member.value,
            present: prior !== undefined,
            path: child,
            origin: origin === path ? child : { parent: origin, key },
          });
        }
      }
      // Visit retained locations first, regardless of source key order. New subtrees can then link
      // to existing branches without retransmitting them or building a persistent reference table.
      const frame = replacements[replacementAt];
      if (frame === undefined) continue;
      replacements[replacementAt] = undefined;
      replacementAt++;
      const value = frame.after;
      if (typeof value === "object" && value !== null) {
        if (seen.has(value)) {
          changes.push({ kind: "link", path: pathOf(frame.path), from: pathOf(seen.get(value)) });
          continue;
        }
        const moved = relocated(value, frame.path);
        if (moved !== undefined) {
          pending.push(moved);
          continue;
        }
        seen.set(value, frame.path);
      }
      // Resolve reuse after retained paths, when the update's replacement demand is known.
      const retainedValue = retainedContent(value);
      if (retainedValue !== undefined) {
        changes.push({ kind: "copy", path: pathOf(frame.path), from: pathOf(retainedValue.path) });
        if (typeof value === "object" && value !== null && !isExactNumber(value))
          pending.push({
            before: retainedValue.value,
            after: value,
            present: true,
            path: frame.path,
            origin: retainedValue.path,
            copied: true,
          });
        continue;
      }
      if (frame.present && typeof frame.before === "string" && typeof value === "string") {
        changes.push({
          kind: "text",
          path: pathOf(frame.path),
          edits: yield* transferTextWork(frame.before, value),
        });
        continue;
      }
      const moves: { readonly value: object; readonly path: Path }[] = [];
      const reused: TransferChange[] = [];
      const encoded = encodeTransferValue(value, (item, parent, key) => {
        if (parent === undefined || key === undefined) return false;
        const location = { parent: seen.get(parent), key };
        const object = typeof item === "object" && item !== null;
        if (object && seen.has(item)) {
          changes.push({ kind: "link", path: pathOf(location), from: pathOf(seen.get(item)) });
          return true;
        }
        if (object) seen.set(item, location);
        const prior = retainedContent(item);
        if (prior !== undefined) {
          reused.push({ kind: "copy", path: pathOf(location), from: pathOf(prior.path) });
          if (object && !isExactNumber(item))
            pending.push({
              before: prior.value,
              after: item,
              present: true,
              path: location,
              origin: prior.path,
              copied: true,
            });
          return true;
        }
        if (!object) return false;
        if (before?.references?.has(item) === true) {
          moves.push({ value: item, path: location });
          return true;
        }
        return false;
      });
      if (!encoded.ok) return encoded;
      changes.push({ kind: "replace", path: pathOf(frame.path), value: encoded.value });
      // A copy needs its destination shell; links still wait until all ordinary edits land.
      for (const change of reused) changes.push(change);
      for (const move of moves) {
        const moved = relocated(move.value, move.path);
        if (moved !== undefined) pending.push(moved);
      }
    }
    return { ok: true, value: { changes, references: seen } };
  } catch (cause) {
    return {
      ok: false,
      failure: {
        kind: "invalid-transfer-value",
        message: "The changed reading could not be inspected.",
        cause,
      },
    };
  }
};

export const transferChanges = (
  before: TransferReading | undefined,
  after: unknown,
): AzaJsonResult<Plan, TransferValueFailure> => {
  const work = transferChangeWork(before, after);
  let step = work.next();
  while (step.done !== true) step = work.next();
  return step.value;
};
