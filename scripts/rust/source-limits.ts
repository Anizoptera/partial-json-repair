// SPDX-License-Identifier: Apache-2.0
import type { CorpusOptions } from "../corpus/profile";
import type { SourceFix } from "./source-cut";
import { decodeSource } from "./source-data";
import type { Value } from "./source-data";
import { selectedSource } from "./source-selection";
import { sourceOffset } from "./source-spelling";

type Slot = { path: SourceFix["path"]; key: number; start: number; end: number };
export type Loss = Pick<SourceFix, "path" | "offset"> & {
  kind: "depth-cut" | "retained-cut";
  discarded: SourceFix["path"] | undefined;
};

// Evaluate the storage contract in source order. A dropped subtree
// occupies no room and its descendants cannot spend the budget again.
export function sourceLimits(
  profile: CorpusOptions,
  value: Value,
  text: string,
  fixes: SourceFix[],
  retained: number,
) {
  const slots: Slot[] = [];
  selectedSource(value, text, [], false, undefined, (path, key, end, _parent, start, order) => {
    slots[order] = { path, key, start, end };
  });
  let cursor = 0;
  // The slot walk enumerates children. The open root already occupies
  // one value before the first key or child can spend the remaining room.
  let room = retained - 1;
  let written = "";
  const losses: Loss[] = [];
  const offset = (index: number) => sourceOffset(fixes, index, "start");
  for (const { path, key, start, end } of slots) {
    if (key < cursor) continue;
    const container = text[start] === "{" || text[start] === "[";
    const depth = container && path.length === profile.maxDepth;
    const name = path.at(-1);
    const label = typeof name === "string" ? name.length : 0;
    const string = text[start] === '"';
    const body = string ? (JSON.parse(text.slice(start, end)) as string) : "";
    const cost = 1 + label + body.length;
    if (!depth && cost <= room) {
      room -= cost;
      continue;
    }
    const lostKey = !depth && label > room && typeof name === "string";
    const loss: Loss = {
      kind: depth ? "depth-cut" : "retained-cut",
      offset: offset(lostKey ? key : start),
      path: lostKey ? path.slice(0, -1) : path,
      discarded: lostKey || container ? path : undefined,
    };
    losses.push(loss);
    if (profile.failFast === true && !depth) {
      // The token body is held before the completed value is placed.
      // The opening quote occupies source width but no retained room.
      const available = Math.max(0, room - label);
      const at = lostKey ? key + 1 + room : string ? start + 1 + available : start;
      const prefix = lostKey
        ? text.slice(0, key).trimEnd().replace(/,$/u, "")
        : text.slice(0, start) +
          (string
            ? JSON.stringify(body.slice(0, available))
            : container
              ? text[start] === "["
                ? "[]"
                : "{}"
              : "null");
      const closers = path
        .toReversed()
        .map((p) => (typeof p === "number" ? "]" : "}"))
        .join("");
      const data = decodeSource(prefix + closers, undefined, {
        exact: false,
        nullPrototype: false,
      });
      if (!data) return undefined;
      const cut = lostKey
        ? { path: loss.path, kind: "between", text: text.slice(key, at) }
        : { path, kind: string ? "string" : container ? "between" : "missing" };
      return { stop: { offset: offset(at), cut }, value: data.value, losses, written: text };
    }
    // A hard depth limit retains an empty container. A soft cut
    // removes the slot and exactly one adjacent separator.
    if (profile.failFast === true) {
      written += text.slice(cursor, start + 1) + text.slice(end - 1, end);
      cursor = end;
      continue;
    }
    const before = text.slice(cursor, key);
    const comma = /,\s*$/u.exec(before);
    written += comma ? before.slice(0, comma.index) : before;
    cursor = end;
    if (!comma) cursor += /^\s*,/u.exec(text.slice(end))?.[0].length ?? 0;
  }
  if (losses.length === 0) return { value, written: text, losses };
  written += text.slice(cursor);
  const data = decodeSource(written, undefined, {
    exact: profile.exactNumbers === true,
    nullPrototype: profile.nullPrototype === true,
  });
  return data && { value: data.value, written, losses };
}
