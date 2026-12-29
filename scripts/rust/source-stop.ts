// SPDX-License-Identifier: Apache-2.0
import type { SourceFix } from "./source-cut";
import type { Value } from "./source-data";
import { decodeSource } from "./source-data";
import { selectedSource } from "./source-selection";
import { sourceOffset } from "./source-spelling";
import type { CorpusOptions } from "../corpus/profile";

// A policy stop retains the admitted prefix. Slice the repaired source
// before decoding so later replacements cannot leak into that prefix.
export function stoppedPrefix(
  profile: CorpusOptions,
  value: Value,
  text: string,
  fixes: SourceFix[],
  stop: SourceFix,
  input: string,
) {
  const { kind, offset } = stop;
  if (!/^[{[]/u.test(text)) return { value, cut: undefined };
  type Slot = { path: SourceFix["path"]; key: number; start: number; end: number };
  let slot: Slot | undefined;
  let second: Slot | undefined;
  selectedSource(value, text, [], false, undefined, (path, key, end, _parent, start) => {
    if (path.length === 1 && path[0] === 1) second = { path, key, start, end };
    // Children close first. Prefer the narrowest enclosing token, or
    // the next token when the denied edit sits in intervening layout.
    if (sourceOffset(fixes, end, "end") <= offset) return;
    if (!slot || (key < slot.key && sourceOffset(fixes, start, "start") > offset))
      slot = { path, key, start, end };
  });
  if (!slot) {
    // A discarded last member has no token in the recovered tree.
    if (
      kind === "dropped-member" ||
      kind === "trailing-comma" ||
      kind === "comment-removed" ||
      kind === "non-json-whitespace"
    )
      return { value, cut: { path: [], kind: "between" } };
    return undefined;
  }
  // A bare first item could be a citation. The scanner must wait for
  // the next value or a closing bracket before enforcing the budget.
  if (
    slot.path.length === 1 &&
    slot.path[0] === 0 &&
    !/^\[\s*["'{[]/u.test(input) &&
    Array.isArray(value)
  ) {
    if (!second) return { value, cut: undefined };
    slot = second;
  }
  const { path, key, start, end } = slot;
  const parent = path.slice(0, -1);
  const closer = (steps: SourceFix["path"]) =>
    steps
      .toReversed()
      .map((part) => (typeof part === "number" ? "]" : "}"))
      .join("");
  const name =
    key !== start &&
    (offset < sourceOffset(fixes, start, "start") ||
      kind === "missing-colon" ||
      kind === "unquoted-key");
  const limit = name ? key : end;
  let prefix = text.slice(0, limit).trimEnd().replace(/,$/u, "") + closer(path);
  // Repair writes null. A refused literal keeps its source spelling,
  // including when a second array item settled candidacy.
  if (kind === "non-json-literal") {
    let added = 0,
      shift = 0;
    for (const edit of fixes) {
      const at = edit.offset + shift;
      if (at >= limit + added) break;
      if (edit.kind === kind) {
        const literal = input.slice(edit.offset, edit.offset + 4 - (edit.shift ?? 0));
        if (prefix.slice(at, at + 4) !== "null") return undefined;
        const quoted = JSON.stringify(literal);
        prefix = prefix.slice(0, at) + quoted + prefix.slice(at + 4);
        shift += quoted.length - 4;
        added += quoted.length - 4;
      }
      shift += edit.shift ?? 0;
    }
  }
  const data = decodeSource(prefix, undefined, {
    exact: profile.exactNumbers === true,
    nullPrototype: profile.nullPrototype === true,
  });
  if (!data) return undefined;
  const missing =
    name &&
    kind !== "missing-comma" &&
    kind !== "dropped-member" &&
    kind !== "trailing-comma" &&
    (kind !== "comment-removed" || text.slice(0, key).trimEnd().endsWith("{"));
  const cut = missing ? { path, kind: "missing" } : { path: parent, kind: "between" };
  return { value: data.value, cut };
}
