// SPDX-License-Identifier: Apache-2.0

import { AzaJsonExactNumber, isExactNumber } from "./exact-number";
import { defineOwn } from "./tree";
import type { AzaJsonResult } from "./types";
import type { AzaJsonTransferFailure } from "./transfer-types";

// A flat table keeps native JSON serialization at constant depth. Tags preserve values JSON
// silently changes; references preserve aliases without retaining any cross-update history.
type Entry = readonly [key: string, reference: number];
export type TransferValueNode =
  | readonly [kind: "null" | "undefined"]
  | readonly [kind: "boolean", value: boolean]
  | readonly [kind: "number" | "string" | "exact", text: string]
  | readonly [kind: "array", length: number, entries: readonly Entry[]]
  | readonly [kind: "object", nullPrototype: boolean, entries: readonly Entry[]];

export type TransferValueFailure = Extract<
  AzaJsonTransferFailure,
  { kind: "invalid-transfer-value" }
>;

const failed = (
  message: string,
  detail?: { readonly cause: unknown },
): AzaJsonResult<never, TransferValueFailure> => ({
  ok: false,
  failure: { kind: "invalid-transfer-value", message, ...detail },
});

export const transferExactText = (value: AzaJsonExactNumber): string | undefined => {
  const text = Object.getOwnPropertyDescriptor(value, "text");
  return text !== undefined && Object.hasOwn(text, "value") && typeof text.value === "string"
    ? text.value
    : undefined;
};

export const encodeTransferValue = (
  value: unknown,
  defer?: (item: unknown, parent: object | undefined, key: string | undefined) => boolean,
): AzaJsonResult<readonly TransferValueNode[], TransferValueFailure> => {
  const nodes: TransferValueNode[] = [];
  const seen = new Map<object, number>();
  const pending: {
    readonly source: object;
    readonly entries: Entry[];
    readonly length?: number;
  }[] = [];
  const place = (item: unknown, parent?: object, key?: string): number | undefined => {
    const id = nodes.length;
    // Changed-subtree planning may reuse any prior value, including primitive text.
    if (defer?.(item, parent, key) === true) {
      nodes.push(["null"]);
      return id;
    }
    if (item === null) nodes.push(["null"]);
    else if (item === undefined) nodes.push(["undefined"]);
    else if (typeof item === "boolean") nodes.push(["boolean", item]);
    else if (typeof item === "number")
      nodes.push(["number", Object.is(item, -0) ? "-0" : String(item)]);
    else if (typeof item === "string") nodes.push(["string", item]);
    else if (typeof item === "object") {
      const prior = seen.get(item);
      if (prior !== undefined) return prior;
      seen.set(item, id);
      if (isExactNumber(item)) {
        const text = transferExactText(item);
        if (text === undefined) return undefined;
        nodes.push(["exact", text]);
      } else {
        const entries: Entry[] = [];
        if (Array.isArray(item)) {
          nodes.push(["array", item.length, entries]);
          pending.push({ source: item, entries, length: item.length });
        } else {
          const prototype: unknown = Object.getPrototypeOf(item);
          if (prototype !== null && prototype !== Object.prototype) return undefined;
          nodes.push(["object", prototype === null, entries]);
          pending.push({ source: item, entries });
        }
      }
    } else return undefined;
    return id;
  };
  try {
    if (place(value) === undefined)
      return failed("Transfer values must use plain objects, arrays and supported scalars.");
    while (pending.length > 0) {
      const frame = pending.pop();
      if (frame === undefined) break;
      for (const key of Object.keys(frame.source)) {
        if (frame.length !== undefined && !isTransferIndex(key, frame.length))
          return failed("An array transfer member must name an index inside its length.");
        const descriptor = Object.getOwnPropertyDescriptor(frame.source, key);
        // Read data only: serializing a recovered value must never execute an accessor.
        if (descriptor === undefined || !Object.hasOwn(descriptor, "value"))
          return failed("The recovered value contains an accessor instead of a data member.");
        const reference = place(descriptor.value, frame.source, key);
        if (reference === undefined)
          return failed("Transfer values must use plain objects, arrays and supported scalars.");
        frame.entries.push([key, reference]);
      }
    }
    return { ok: true, value: nodes };
  } catch (cause) {
    return failed("The recovered value could not be read for transfer.", { cause });
  }
};

const list = (value: unknown): value is readonly unknown[] => Array.isArray(value);
const index = (value: unknown, length: number): value is number =>
  typeof value === "number" && Number.isSafeInteger(value) && value >= 0 && value < length;

// Array extents arrive before their members; named properties and out-of-extent references are
// not array elements. Keep encoding, changes and receipt on this same definition.
export const isTransferIndex = (key: string, length: number): boolean => {
  const at = Number(key);
  return index(at, length) && String(at) === key;
};

// Decode only this protocol, never repair it: a changed tag or reference must not silently become
// a different recovered value. Allocate shells before linking so aliases and depth cost no stack.
export const decodeTransferValue = (
  encoded: unknown,
  own?: (target: object) => object,
): AzaJsonResult<unknown, TransferValueFailure> => {
  const values: unknown[] = [];
  const containers: {
    readonly target: Record<string, unknown>;
    readonly entries: unknown;
    readonly length: number | undefined;
  }[] = [];
  const allocate = (target: object, entries: unknown, length?: number): void => {
    containers.push({ target: target as Record<string, unknown>, entries, length });
    values.push(own?.(target) ?? target);
  };
  try {
    if (!list(encoded) || encoded.length === 0)
      return failed("A transfer value needs a node table.");
    for (const node of encoded) {
      if (!list(node)) return failed("Each transfer node must be an array.");
      const kind = node[0];
      if ((kind === "null" || kind === "undefined") && node.length === 1)
        values.push(kind === "null" ? null : undefined);
      else if (kind === "boolean" && node.length === 2 && typeof node[1] === "boolean")
        values.push(node[1]);
      else if (kind === "string" && node.length === 2 && typeof node[1] === "string")
        values.push(node[1]);
      else if (kind === "number" && node.length === 2 && typeof node[1] === "string") {
        const number = Number(node[1]);
        if ((Object.is(number, -0) ? "-0" : String(number)) !== node[1])
          return failed("A numeric transfer node needs its canonical number spelling.");
        values.push(number);
      } else if (kind === "exact" && node.length === 2 && typeof node[1] === "string") {
        // Native JSON validates only the number token, not recovered structure. Keep its spelling:
        // a host double may overflow or round even when the token itself is valid JSON.
        const first = node[1].charCodeAt(0);
        const last = node[1].charCodeAt(node[1].length - 1);
        if (
          (first !== 45 && (first < 48 || first > 57)) ||
          !(last >= 48 && last <= 57) ||
          typeof JSON.parse(node[1]) !== "number"
        )
          return failed("An exact transfer node needs a JSON number token.");
        values.push(new AzaJsonExactNumber(node[1]));
      } else if (kind === "array" && node.length === 3 && typeof node[1] === "number") {
        if (!Number.isInteger(node[1]) || node[1] < 0 || node[1] !== node[1] >>> 0)
          return failed("An array transfer node needs a representable array length.");
        const array: unknown[] = [];
        array.length = node[1];
        allocate(array, node[2], node[1]);
      } else if (kind === "object" && node.length === 3 && typeof node[1] === "boolean")
        allocate(node[1] ? { __proto__: null } : {}, node[2]);
      else return failed("The transfer node has an unknown kind or invalid payload.");
    }
    for (const { target, entries, length } of containers) {
      if (!list(entries)) return failed("A container transfer node needs member entries.");
      for (const entry of entries) {
        if (
          !list(entry) ||
          entry.length !== 2 ||
          typeof entry[0] !== "string" ||
          !index(entry[1], values.length)
        )
          return failed("A transfer member needs a key and an existing node reference.");
        if (Object.hasOwn(target, entry[0]))
          return failed("A transfer container repeats a member key.");
        if (length !== undefined && !isTransferIndex(entry[0], length))
          return failed("An array transfer member must name an index inside its length.");
        defineOwn(target, entry[0], values[entry[1]]);
      }
    }
    return { ok: true, value: values[0] };
  } catch (cause) {
    return failed("The transfer value could not be decoded.", { cause });
  }
};
