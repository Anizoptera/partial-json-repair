// SPDX-License-Identifier: Apache-2.0

import { AzaJsonExactNumber, isExactNumber } from "./exact-number";
import { copyFrame, defineOwn } from "./tree";
import { decodeTransferValue, isTransferIndex } from "./transfer-value";
import type { TransferValueFailure } from "./transfer-value";
import type { AzaJsonResult } from "./types";

const object = (value: unknown): value is Record<string, unknown> =>
  typeof value === "object" && value !== null && !isExactNumber(value);
const list = (value: unknown): value is readonly unknown[] => Array.isArray(value);
// A missing wire field must not inherit an instruction from a polluted host prototype.
const field = (value: Record<string, unknown>, key: string): unknown =>
  Object.hasOwn(value, key) ? value[key] : undefined;
const member = (value: object, key: string): boolean =>
  !Array.isArray(value) || isTransferIndex(key, value.length);
const path = (value: unknown): value is readonly string[] => {
  if (!list(value)) return false;
  for (let index = 0; index < value.length; index++)
    if (!Object.hasOwn(value, index) || typeof value[index] !== "string") return false;
  return true;
};
const failed = (
  message: string,
  detail?: { readonly cause: unknown },
): AzaJsonResult<never, TransferValueFailure> => ({
  ok: false,
  failure: { kind: "invalid-transfer-value", message, ...detail },
});

// A reused subtree is independent of its source; only explicit links share current branches.
// Map identities before descending so copies preserve their internal aliases, cycles and holes.
const copyValue = (root: unknown, own: (target: object) => object): unknown => {
  if (typeof root !== "object" || root === null) return root;
  if (isExactNumber(root)) return new AzaJsonExactNumber(root.text);
  const seen = new Map<object, object>();
  const pending: Record<string, unknown>[] = [];
  const place = (value: unknown): unknown => {
    if (typeof value !== "object" || value === null) return value;
    const prior = seen.get(value);
    if (prior !== undefined) return prior;
    if (isExactNumber(value)) {
      const copy = new AzaJsonExactNumber(value.text);
      seen.set(value, copy);
      return copy;
    }
    const target = copyFrame(value) as Record<string, unknown>;
    const copy = own(target);
    seen.set(value, copy);
    pending.push(target);
    return copy;
  };
  const result = place(root);
  while (pending.length > 0) {
    const target = pending.pop();
    if (target === undefined) break;
    for (const key of Object.keys(target)) {
      const value = target[key];
      if (typeof value === "object" && value !== null) defineOwn(target, key, place(value));
    }
  }
  return result;
};

// A frame is atomic: copy each affected container once, then publish its root. Earlier results
// keep their values. A receiver may finalize protection after all links land; the encoder
// retains no protection work. Scalars and branches outside explicit copies need no allocation.
export const applyTransferChanges = (
  before: { readonly value: unknown } | undefined,
  changes: unknown,
  protect?: (target: object) => void,
): AzaJsonResult<unknown, TransferValueFailure> => {
  let root = before?.value;
  let present = before !== undefined;
  const copies = new WeakMap<object, Record<string, unknown>>();
  const owned: object[] | undefined = protect === undefined ? undefined : [];
  const own = (target: object): object => {
    owned?.push(target);
    copies.set(target, target as Record<string, unknown>);
    return target;
  };
  const copy = (value: object): Record<string, unknown> => {
    const prior = copies.get(value);
    if (prior !== undefined) return prior;
    const target = copyFrame(value) as Record<string, unknown>;
    own(target);
    copies.set(value, target);
    return target;
  };
  const read = (
    value: unknown,
    keys: readonly string[],
  ): { readonly value: unknown } | undefined => {
    for (const key of keys) {
      if (!object(value) || !member(value, key) || !Object.hasOwn(value, key)) return undefined;
      value = value[key];
    }
    return { value };
  };
  const editable = (keys: readonly string[]): Record<string, unknown> | undefined => {
    if (!present || !object(root)) return undefined;
    let current = copy(root);
    root = current;
    for (const key of keys) {
      if (!member(current, key) || !Object.hasOwn(current, key)) return undefined;
      const child = current[key];
      if (!object(child)) return undefined;
      const next = copy(child);
      defineOwn(current, key, next);
      current = next;
    }
    return current;
  };
  const put = (keys: readonly string[], value: unknown): boolean => {
    if (keys.length === 0) {
      root = value;
      present = true;
      return true;
    }
    const key = keys[keys.length - 1];
    const parent = editable(keys.slice(0, -1));
    if (key === undefined || parent === undefined || !member(parent, key)) return false;
    defineOwn(parent, key, value);
    return true;
  };
  const links: { readonly path: readonly string[]; readonly from: readonly string[] }[] = [];
  try {
    if (!list(changes)) return failed("A transfer update needs an array of changes.");
    for (const change of changes) {
      if (!object(change)) return failed("A transfer change must be an object.");
      const keys = field(change, "path");
      const kind = field(change, "kind");
      if (!path(keys)) return failed("A transfer change needs an own string path.");
      if (kind === "link") {
        const from = field(change, "from");
        if (!path(from)) return failed("A transfer link needs an own source path.");
        links.push({ path: keys, from });
        continue;
      }
      if (kind === "replace") {
        const decoded = decodeTransferValue(field(change, "value"), own);
        if (!decoded.ok) return decoded;
        if (!put(keys, decoded.value))
          return failed("The replacement path has no containing object.");
      } else if (kind === "copy") {
        const from = field(change, "from");
        if (!path(from)) return failed("A transfer copy needs an own source path.");
        const source = before === undefined ? undefined : read(before.value, from);
        if (source === undefined) return failed("A transfer copy names a missing prior value.");
        const value = copyValue(source.value, own);
        if (!put(keys, value)) return failed("The copy path has no containing object.");
      } else if (kind === "text") {
        const edits = field(change, "edits");
        if (!list(edits) || edits.length === 0)
          return failed("A text change needs nonempty edits.");
        const prior = read(root, keys);
        if (prior === undefined || typeof prior.value !== "string")
          return failed("A text change must name an existing string.");
        // Common appends and single corrections need no parts array or full join.
        const parts: string[] | undefined = edits.length > 1 ? [] : undefined;
        let replacement = prior.value;
        let cursor = 0;
        for (const edit of edits) {
          if (!list(edit) || edit.length !== 3) return failed("A text edit needs three fields.");
          const [start, removed, insert] = edit;
          if (
            typeof start !== "number" ||
            !Number.isSafeInteger(start) ||
            start < cursor ||
            start > prior.value.length ||
            typeof removed !== "number" ||
            !Number.isSafeInteger(removed) ||
            removed < 0 ||
            removed > prior.value.length - start ||
            typeof insert !== "string"
          )
            return failed(
              "Text edits must be ordered, nonoverlapping and inside the prior string.",
            );
          if (parts === undefined)
            replacement = prior.value.slice(0, start) + insert + prior.value.slice(start + removed);
          else parts.push(prior.value.slice(cursor, start), insert);
          cursor = start + removed;
        }
        if (parts !== undefined) {
          parts.push(prior.value.slice(cursor));
          replacement = parts.join("");
        }
        if (!put(keys, replacement)) return failed("The text path has no containing object.");
      } else if (kind === "remove" && keys.length > 0) {
        const key = keys[keys.length - 1];
        const parent = editable(keys.slice(0, -1));
        if (
          key === undefined ||
          parent === undefined ||
          !member(parent, key) ||
          !Object.hasOwn(parent, key)
        )
          return failed("The removed member does not exist.");
        delete parent[key];
      } else if (kind === "length") {
        const length = field(change, "length");
        if (typeof length !== "number" || length < 0 || length !== length >>> 0)
          return failed("An array change needs an own representable length.");
        const target = editable(keys);
        if (!Array.isArray(target)) return failed("A length change must name an array.");
        target.length = length;
      } else return failed("The transfer change has an unknown kind or invalid payload.");
    }
    for (const link of links) {
      if (!present) return failed("The first transfer update needs a root value.");
      const key = link.path[link.path.length - 1];
      const parent = link.path.length === 0 ? undefined : editable(link.path.slice(0, -1));
      if (link.path.length > 0 && (key === undefined || parent === undefined))
        return failed("A transfer link has no containing object.");
      const source = read(root, link.from);
      if (source === undefined) return failed("A transfer link names a missing value.");
      if (parent !== undefined && key !== undefined) {
        if (!member(parent, key))
          return failed("An array link must name an index inside its length.");
        defineOwn(parent, key, source.value);
      } else root = source.value;
    }
    // Freeze only this frame's new containers, after cycles and aliases are fully connected.
    if (protect !== undefined && owned !== undefined) for (const target of owned) protect(target);
    return present
      ? { ok: true, value: root }
      : failed("The first transfer update needs a root value.");
  } catch (cause) {
    return failed("The transfer change could not be applied.", { cause });
  }
};
