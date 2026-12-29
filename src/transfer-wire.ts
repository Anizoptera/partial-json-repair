// SPDX-License-Identifier: Apache-2.0

import type { TransferChange } from "./transfer-change";
import type { TransferValueFailure } from "./transfer-value";
import type { AzaJsonResult } from "./types";

// Wire tags belong to the codec, not the planner. One preceding path bounds retained state
// while avoiding repeated ancestor keys on growing fields; no document-wide registry exists.
const kinds = { replace: 0, text: 1, remove: 2, length: 3, copy: 4, link: 5 } as const;
export const transferProtocol = "partial-json-repair/2";
export type TransferWireCursor = { path: readonly string[] };
const list = (value: unknown): value is readonly unknown[] => Array.isArray(value);

export const encodeTransferChanges = (
  changes: readonly TransferChange[],
  cursor: TransferWireCursor,
): readonly (readonly unknown[])[] => {
  const path = (keys: readonly string[]): readonly (string | number)[] => {
    let keep = 0;
    while (keep < keys.length && keep < cursor.path.length && keys[keep] === cursor.path[keep])
      keep++;
    cursor.path = keys;
    return [keep, ...keys.slice(keep)];
  };
  return changes.map((change) => {
    const target = path(change.path);
    if (change.kind === "replace") return [kinds.replace, target, change.value];
    if (change.kind === "remove") return [kinds.remove, target];
    if (change.kind === "length") return [kinds.length, target, change.length];
    if (change.kind === "copy") return [kinds.copy, target, path(change.from)];
    if (change.kind === "link") return [kinds.link, target, path(change.from)];
    return [kinds.text, target, change.edits];
  });
};

// Leave scalar and graph validation to atomic application. Only this layer understands
// tuple arity and relative paths; failures never fall through to a different interpretation.
// The caller parses JSON first, so arrays are dense own elements, never holes or inherited fields.
export const decodeTransferChanges = (
  encoded: unknown,
  cursor: TransferWireCursor,
): AzaJsonResult<readonly unknown[], TransferValueFailure> => {
  const invalid = (): AzaJsonResult<never, TransferValueFailure> => ({
    ok: false,
    failure: {
      kind: "invalid-transfer-value",
      message: "The transfer operation or relative path is invalid.",
    },
  });
  const path = (encodedPath: unknown): readonly string[] | undefined => {
    if (!list(encodedPath)) return undefined;
    const keep = encodedPath[0];
    if (
      typeof keep !== "number" ||
      !Number.isSafeInteger(keep) ||
      keep < 0 ||
      keep > cursor.path.length
    )
      return undefined;
    const keys = cursor.path.slice(0, keep);
    for (let index = 1; index < encodedPath.length; index++) {
      const key = encodedPath[index];
      if (typeof key !== "string") return undefined;
      keys.push(key);
    }
    cursor.path = keys;
    return keys;
  };
  if (!list(encoded)) return invalid();
  const changes: unknown[] = [];
  for (const operation of encoded) {
    if (!list(operation)) return invalid();
    const kind = operation[0];
    const target = path(operation[1]);
    if (target === undefined) return invalid();
    if (kind === kinds.remove && operation.length === 2)
      changes.push({ kind: "remove", path: target });
    else if (kind === kinds.replace && operation.length === 3)
      changes.push({ kind: "replace", path: target, value: operation[2] });
    else if (kind === kinds.text && operation.length === 3)
      changes.push({ kind: "text", path: target, edits: operation[2] });
    else if (kind === kinds.length && operation.length === 3)
      changes.push({ kind: "length", path: target, length: operation[2] });
    else if ((kind === kinds.copy || kind === kinds.link) && operation.length === 3) {
      const from = path(operation[2]);
      if (from === undefined) return invalid();
      changes.push({ kind: kind === kinds.copy ? "copy" : "link", path: target, from });
    } else return invalid();
  }
  return { ok: true, value: changes };
};
