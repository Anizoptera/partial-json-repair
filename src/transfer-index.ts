// SPDX-License-Identifier: Apache-2.0

import { isExactNumber } from "./exact-number";
import { isTransferIndex, transferExactText } from "./transfer-value";

export type TransferPath = { readonly parent: TransferPath | undefined; readonly key: string };
export type TransferContentScope = "scalars" | "subtrees";
type LookupMode = "intern" | "lookup";
type Location = { readonly value: unknown; readonly path: TransferPath | undefined };
type Child = [key: string, identity: number | undefined];
type Frame = Location & {
  readonly object: object;
  readonly entries: readonly (readonly [string, unknown])[];
  readonly children: Child[];
  readonly slot: Child | undefined;
  at: number;
};

// A scalar-only update needs no structural signatures. A fresh replacement needs exact child-ID
// signatures, not a hash guess or serialized descendants; all state dies with this update.
export const transferContentIndex = (
  root: unknown,
  scope: TransferContentScope,
): ((value: unknown) => Location | undefined) => {
  let next = 0;
  const scalars = new Map<unknown, number>();
  const exact = new Map<string, number>();
  const negativeZero = {};
  const structures = scope === "subtrees" ? new Map<string, number>() : undefined;
  const objects = scope === "subtrees" ? new WeakMap<object, number | undefined>() : undefined;
  const locations = new Map<number, Location>();
  const intern = <Key>(map: Map<Key, number>, key: Key, mode: LookupMode): number | undefined => {
    const prior = map.get(key);
    if (prior !== undefined || mode === "lookup") return prior;
    const identity = next++;
    map.set(key, identity);
    return identity;
  };
  const scalar = (value: unknown, mode: LookupMode): number | undefined => {
    if (isExactNumber(value)) {
      const text = transferExactText(value);
      return text === undefined ? undefined : intern(exact, text, mode);
    }
    if (
      value !== null &&
      typeof value !== "string" &&
      typeof value !== "number" &&
      typeof value !== "boolean" &&
      value !== undefined
    )
      return undefined;
    return intern(scalars, Object.is(value, -0) ? negativeZero : value, mode);
  };
  const retain = (identity: number | undefined, location: Location): void => {
    if (identity !== undefined && !locations.has(identity)) locations.set(identity, location);
  };
  const identify = (value: unknown, capture: "prior" | "candidate"): number | undefined => {
    if (structures === undefined || objects === undefined) return undefined;
    const pending: Frame[] = [];
    const enter = (
      item: unknown,
      path: TransferPath | undefined,
      slot?: Child,
    ): number | undefined => {
      const leaf = scalar(item, "intern");
      if (leaf !== undefined) {
        if (capture === "prior") retain(leaf, { value: item, path });
        return leaf;
      }
      if (typeof item !== "object" || item === null || isExactNumber(item)) return undefined;
      if (objects.has(item)) return objects.get(item);
      // An active node has no structural identity. Cycles stay with identity/link planning;
      // pretending an unfinished signature were equal could invent aliases or lose content.
      objects.set(item, undefined);
      const prototype: unknown = Object.getPrototypeOf(item);
      if (prototype !== null && prototype !== Object.prototype && !Array.isArray(item))
        return undefined;
      const entries: [string, unknown][] = [];
      for (const key of Object.keys(item)) {
        if (Array.isArray(item) && !isTransferIndex(key, item.length)) return undefined;
        const descriptor = Object.getOwnPropertyDescriptor(item, key);
        if (descriptor === undefined || !Object.hasOwn(descriptor, "value")) return undefined;
        entries.push([key, descriptor.value]);
      }
      pending.push({ value: item, object: item, path, entries, children: [], slot, at: 0 });
      return undefined;
    };
    let result = enter(value, undefined);
    while (pending.length > 0) {
      const frame = pending[pending.length - 1];
      if (frame === undefined) break;
      const entry = frame.entries[frame.at++];
      if (entry !== undefined) {
        const slot: Child = [entry[0], undefined];
        frame.children.push(slot);
        slot[1] = enter(
          entry[1],
          capture === "prior" ? { parent: frame.path, key: entry[0] } : undefined,
          slot,
        );
        continue;
      }
      pending.pop();
      const invalid = frame.children.some(([, identity]) => identity === undefined);
      // Only names and child identifiers are serialized: depth never expands into a signature.
      const identity = invalid
        ? undefined
        : intern(
            structures,
            JSON.stringify([
              Array.isArray(frame.object)
                ? frame.object.length
                : Object.getPrototypeOf(frame.object) === null,
              frame.children,
            ]),
            "intern",
          );
      objects.set(frame.object, identity);
      if (capture === "prior") retain(identity, { value: frame.value, path: frame.path });
      if (frame.slot === undefined) result = identity;
      else frame.slot[1] = identity;
    }
    return result;
  };
  if (scope === "subtrees") identify(root, "prior");
  else {
    const visited = new WeakSet<object>();
    const pending: Location[] = [{ value: root, path: undefined }];
    while (pending.length > 0) {
      const location = pending.pop();
      if (location === undefined) break;
      const value = location.value;
      const leaf = scalar(value, "intern");
      if (leaf !== undefined) retain(leaf, location);
      else if (typeof value === "object" && value !== null && !visited.has(value)) {
        visited.add(value);
        for (const key of Object.keys(value)) {
          const descriptor = Object.getOwnPropertyDescriptor(value, key);
          if (descriptor !== undefined && Object.hasOwn(descriptor, "value"))
            pending.push({ value: descriptor.value, path: { parent: location.path, key } });
        }
      }
    }
  }
  return (value) => {
    const identity = scope === "subtrees" ? identify(value, "candidate") : scalar(value, "lookup");
    return identity === undefined ? undefined : locations.get(identity);
  };
};
