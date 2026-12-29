// SPDX-License-Identifier: Apache-2.0

import type { AzaJsonCut } from "./types";
import type { AzaJsonNormalizationPending } from "./normalize";
import type { Converted } from "./normalize-convert";

export type Trail = { readonly parent: Trail | undefined; readonly step: string | number };
type OpenNode = { readonly children: Map<string | number, OpenNode>; withheld?: true };
export type Completion = number | OpenNode | undefined;

// Preserve token eligibility independently of value type: copied containers can retain numeric
// prefixes, while calculated partial numbers have complete contributors and remain usable.
export const isWithheld = (cursor: Completion, cut: AzaJsonCut | undefined): boolean =>
  typeof cursor === "object"
    ? cursor.withheld === true
    : cursor === cut?.path.length &&
      (cut?.kind === "number" || cut?.kind === "missing" || cut?.kind === "discarded");

// Share prefixes once per composed reading; raw parser readings keep their single-cut cursor.
export const openTree = (paths: readonly AzaJsonNormalizationPending[]): Completion => {
  if (paths.length === 0) return undefined;
  const root: OpenNode = { children: new Map() };
  for (const { path, state } of paths) {
    let node = root;
    for (const step of path) {
      let child = node.children.get(step);
      if (child === undefined) {
        child = { children: new Map() };
        node.children.set(step, child);
      }
      node = child;
    }
    if (state === "withheld") node.withheld = true;
  }
  return root;
};

// Keep numeric array indices distinct from identically spelled object keys.
export const descendCompletion = (
  cursor: Completion,
  step: string | number,
  cut: AzaJsonCut | undefined,
): Completion =>
  typeof cursor === "number"
    ? cut?.path[cursor] === step
      ? cursor + 1
      : undefined
    : cursor?.children.get(step);

// Withheld array tokens have completion but no own index yet; visiting them must not add data.
export const addOpenIndexes = (
  indices: Set<number>,
  cursor: Completion,
  cut: AzaJsonCut | undefined,
): void => {
  if (typeof cursor === "number") {
    const index = cut?.path[cursor];
    if (typeof index === "number") indices.add(index);
  } else if (cursor !== undefined) {
    for (const step of cursor.children.keys()) if (typeof step === "number") indices.add(step);
  }
};

// Selecting a whole container must preserve its open descendants for later normalization stages.
export const appendOpen = (
  open: AzaJsonNormalizationPending[],
  at: Trail | undefined,
  cursor: Completion,
  cut: AzaJsonCut | undefined,
): void => {
  if (cursor === undefined) return;
  open.push({ path: pathOf(at), state: isWithheld(cursor, cut) ? "withheld" : "open" });
  if (typeof cursor === "number") {
    if (cut !== undefined && cursor < cut.path.length)
      open.push({
        path: [...pathOf(at), ...cut.path.slice(cursor)],
        state:
          cut.kind === "number" || cut.kind === "missing" || cut.kind === "discarded"
            ? "withheld"
            : "open",
      });
    return;
  }
  const pending = [{ node: cursor, at }];
  while (pending.length > 0) {
    const frame = pending.pop();
    if (frame === undefined) break;
    for (const [step, node] of frame.node.children) {
      const child = { parent: frame.at, step };
      open.push({ path: pathOf(child), state: node.withheld === true ? "withheld" : "open" });
      pending.push({ node, at: child });
    }
  }
};

// Converted strings have no source item paths; split text exposes only its unfinished tail.
// A join can change earlier segments, so its derived split must keep every item open.
export const appendConvertedOpen = (
  open: AzaJsonNormalizationPending[],
  at: Trail | undefined,
  cursor: Completion,
  cut: AzaJsonCut | undefined,
  result: Converted,
): void => {
  const decoded = result.ok || Object.hasOwn(result, "decoded") ? result.decoded : undefined;
  if (decoded !== undefined) {
    if (decoded === null) {
      if (cursor !== undefined) open.push({ path: pathOf(at), state: "open" });
      return;
    }
    cut = decoded;
    cursor = 0;
  }
  if (result.ok && result.entries === true && Array.isArray(result.value)) {
    if (cursor === undefined) return;
    open.push({ path: pathOf(at), state: "open" });
    for (let index = 0; index < result.value.length; index++) {
      const entry: unknown = result.value[index];
      if (!Array.isArray(entry) || typeof entry[0] !== "string") continue;
      const child = descendCompletion(cursor, entry[0], cut);
      if (child === undefined) continue;
      // Entry keys are complete; only their values inherit source token eligibility.
      const item = { parent: at, step: index };
      open.push({ path: pathOf(item), state: "open" });
      appendOpen(open, { parent: item, step: 1 }, child, cut);
    }
    return;
  }
  if (!result.ok || (typeof result.value !== "string" && result.split === undefined)) {
    appendOpen(open, at, cursor, cut);
    return;
  }
  if (cursor === undefined) return;
  open.push({ path: pathOf(at), state: "open" });
  if (result.split !== undefined && Array.isArray(result.value))
    appendSplitOpen(open, at, result.value.length, result.split);
};

export const appendSplitOpen = (
  open: AzaJsonNormalizationPending[],
  at: Trail | undefined,
  length: number,
  split: number | "all",
): void => {
  const prefix = pathOf(at);
  for (let index = split === "all" ? 0 : split; index >= 0 && index < length; index++) {
    open.push({ path: [...prefix, index], state: "open" });
    if (split !== "all") break;
  }
};

// Link paths during traversal; materialize them only for an inspectable output record.
export const pathOf = (at: Trail | undefined): (string | number)[] => {
  const path: (string | number)[] = [];
  for (let next = at; next !== undefined; next = next.parent) path.push(next.step);
  return path.reverse();
};
export const samePath = (left: Trail | undefined, right: Trail | undefined): boolean => {
  while (left !== undefined && right !== undefined) {
    if (left === right) return true;
    if (left.step !== right.step) return false;
    left = left.parent;
    right = right.parent;
  }
  return left === right;
};
