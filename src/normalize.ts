// SPDX-License-Identifier: Apache-2.0

import type { AzaJsonCut, AzaJsonSourcePath } from "./types";
import { isExactNumber } from "./exact-number";
import { defineOwn } from "./tree";
import { convertNormalized } from "./normalize-convert";
import type {
  AzaJsonNormalizationConversion,
  ConversionFailure,
  Converted,
} from "./normalize-convert";
import { readNormalizationRule } from "./normalize-rules";
import {
  addOpenIndexes,
  appendOpen,
  appendConvertedOpen,
  isWithheld,
  openTree,
  pathOf,
  samePath,
} from "./normalize-completion";
import type { Trail } from "./normalize-completion";
import { scheduleChoices } from "./normalize-choices";
import { selectSources } from "./normalize-source";
import type { Candidate } from "./normalize-source";
import { scheduleFields } from "./normalize-fields";

/** Explicit source priority belongs to the application, never to parser heuristics. */
export type AzaJsonNormalizationSource =
  | string
  | AzaJsonSourcePath
  | { readonly root: string | AzaJsonSourcePath };

export type AzaJsonNormalizationRule = {
  readonly from?:
    | string
    | { readonly root: string | AzaJsonSourcePath }
    | readonly AzaJsonNormalizationSource[]
    | null
    | undefined;
} & (
  | {
      readonly kind?: "value" | null | undefined;
      readonly first?: null | undefined;
      readonly collect?: null | undefined;
      readonly fields?: null | undefined;
      readonly items?: null | undefined;
      readonly convert?:
        | AzaJsonNormalizationConversion
        | readonly AzaJsonNormalizationConversion[]
        | null
        | undefined;
    }
  | {
      readonly kind?: "object" | null | undefined;
      readonly first?: null | undefined;
      readonly collect?: null | undefined;
      readonly fields: Readonly<Record<string, AzaJsonNormalizationRule>>;
      readonly items?: null | undefined;
      readonly convert?: null | undefined;
    }
  | {
      readonly kind?: "array" | null | undefined;
      readonly first?: null | undefined;
      readonly collect?: null | undefined;
      readonly items: AzaJsonNormalizationRule;
      readonly fields?: null | undefined;
      readonly convert?: null | undefined;
    }
  | {
      readonly kind?: "first" | null | undefined;
      readonly first: readonly AzaJsonNormalizationRule[];
      readonly collect?: null | undefined;
      readonly fields?: null | undefined;
      readonly items?: null | undefined;
      readonly convert?: null | undefined;
    }
  | {
      readonly kind?: "collect" | null | undefined;
      readonly collect: readonly AzaJsonNormalizationRule[];
      readonly first?: null | undefined;
      readonly fields?: null | undefined;
      readonly items?: null | undefined;
      readonly convert?:
        | AzaJsonNormalizationConversion
        | readonly AzaJsonNormalizationConversion[]
        | null
        | undefined;
    }
);

/** Source paths explain renamed/merged output without retaining another copy of the source. */
export type AzaJsonNormalizationChange = {
  readonly path: AzaJsonSourcePath;
  readonly sources: readonly AzaJsonSourcePath[];
} & (
  | { readonly kind: "select" | "merge" | "wrong-shape" | "rule-cycle" | "convert" }
  | ({ readonly kind: "conversion-failed" } & ConversionFailure)
);

export type AzaJsonNormalizationPending = {
  readonly path: AzaJsonSourcePath;
  readonly state: "open" | "withheld";
};

/** Canonical completion cannot reuse a source cut after aliases or wrapper removal. */
export type AzaJsonNormalized = {
  readonly present: boolean;
  readonly value: unknown;
  readonly pending: readonly AzaJsonNormalizationPending[];
  readonly open: readonly AzaJsonSourcePath[];
  readonly changes: readonly AzaJsonNormalizationChange[];
  readonly sourceCut?: AzaJsonCut;
};

// Recomputing from the current reading permits retraction; accumulating prior normalized fields
// would keep values that later duplicate-key or wrapper corrections have already removed.
export const normalize = (
  rule: AzaJsonNormalizationRule,
  reading: {
    readonly value: unknown;
    readonly cut?: AzaJsonCut | null | undefined;
    readonly open?: readonly AzaJsonSourcePath[] | null | undefined;
    readonly pending?: readonly AzaJsonNormalizationPending[] | null | undefined;
    readonly sourceCut?: AzaJsonCut | null | undefined;
    readonly present?: boolean | null | undefined;
  },
): AzaJsonNormalized => {
  rule = readNormalizationRule(rule);
  const changes: AzaJsonNormalizationChange[] = [];
  const open: AzaJsonNormalizationPending[] = [];
  const cut = Object.hasOwn(reading, "cut") ? (reading.cut ?? undefined) : undefined;
  const sourceCut = Object.hasOwn(reading, "sourceCut") ? (reading.sourceCut ?? cut) : cut;
  // Source cuts use original names. Composed readings instead carry canonical paths, which can
  // fan out after one source field is mapped to several targets. Raw parser calls need no trie.
  const inherited =
    (Object.hasOwn(reading, "pending") ? reading.pending : undefined) ??
    (Object.hasOwn(reading, "open")
      ? reading.open?.map((path) => ({ path, state: "open" as const }))
      : undefined);
  const completion = inherited == null ? (cut === undefined ? undefined : 0) : openTree(inherited);
  let value: unknown;
  let present = false;
  const root: Candidate = {
    value: reading.value,
    open: completion,
    ...(Object.hasOwn(reading, "present") && reading.present === false
      ? { missing: true as const }
      : {}),
  };
  const active = new Map<AzaJsonNormalizationRule, Set<unknown>>();
  const pending: Task[] = [
    {
      rule,
      bases: [root],
      defaults: [[]],
      put: (next) => {
        value = next;
        present = true;
      },
    },
  ];
  const note = (
    kind: Exclude<AzaJsonNormalizationChange["kind"], "conversion-failed">,
    task: Field,
    sources: readonly Candidate[],
  ) => {
    changes.push({
      kind,
      path: pathOf(task.at),
      sources: sources.map((source) => pathOf(source.at)),
    });
  };
  const enter = (current: AzaJsonNormalizationRule, task: Field, primary: Candidate): boolean => {
    let entered = active.get(current);
    if (entered?.has(primary.value) === true) {
      task.put(copyRecovered(primary.value), false);
      note("rule-cycle", task, [primary]);
      return false;
    }
    if (entered === undefined) {
      entered = new Set();
      active.set(current, entered);
    }
    entered.add(primary.value);
    return true;
  };
  while (pending.length > 0) {
    const task = pending.pop();
    if (task === undefined) break;
    if ("resume" in task) {
      task.resume();
      continue;
    }
    if ("leave" in task) {
      active.get(task.leave)?.delete(task.value);
      continue;
    }
    const current = readNormalizationRule(task.rule);
    const sources = selectSources(
      task.bases,
      current.from ??
        (current.kind === "first" || current.kind === "collect" ? [[]] : task.defaults),
      task.at,
      cut,
      current.kind === "value" ? "first-present" : "all",
      root,
    );
    const first =
      sources[0]?.missing === true ? sources.find((source) => source.missing !== true) : sources[0];
    if (first === undefined) {
      if (sources.some((source) => source.open !== undefined))
        open.push({ path: pathOf(task.at), state: "withheld" });
      continue;
    }
    if (current.kind === "first" || current.kind === "collect") {
      if (!enter(current, task, first)) continue;
      pending.push({ leave: current, value: first.value });
      scheduleChoices(
        current,
        {
          ...task,
          bases: sources,
          defaults: current.from === undefined ? task.defaults : [[]],
        },
        pending,
        open,
        changes,
      );
      continue;
    }
    // Numbers and missing tokens are not values yet, even when a snapshot carries a provisional
    // number. A completed sibling remains usable while its parent is still open.
    if (isWithheld(first.open, cut)) {
      open.push({ path: pathOf(task.at), state: "withheld" });
      continue;
    }
    if (current.kind === "value") {
      if (!samePath(first.at, task.at)) note("select", task, [first]);
      const steps = current.convert;
      // Source token prefixes must wait. Calculated numbers from partial collections are usable
      // arithmetic inputs now, while their open marker still says more contributors may arrive.
      if (
        (current.completion === "complete" ||
          (current.completion === "decoded" && typeof first.value !== "string")) &&
        first.open !== undefined &&
        typeof first.value !== "number" &&
        !isExactNumber(first.value)
      ) {
        open.push({ path: pathOf(task.at), state: "withheld" });
        continue;
      }
      const converted: Converted =
        steps == null
          ? { __proto__: null, ok: true as const, value: first.value }
          : convertNormalized(
              first.value,
              steps,
              first.open !== undefined &&
                typeof first.value !== "number" &&
                !isExactNumber(first.value),
            );
      if (!converted.ok)
        changes.push({
          kind: "conversion-failed",
          ...converted.failure,
          path: pathOf(task.at),
          sources: [pathOf(first.at)],
        });
      if (converted.ok && converted.present === false) {
        open.push({ path: pathOf(task.at), state: "withheld" });
        continue;
      }
      appendConvertedOpen(open, task.at, first.open, cut, converted);
      const recovered =
        !converted.ok && Object.hasOwn(converted, "recovered") ? converted.recovered : undefined;
      const next = converted.ok
        ? converted.value
        : recovered === undefined
          ? first.value
          : recovered.value;
      // Fresh decoder data and split arrays already own their data; another copy adds no isolation.
      task.put(
        recovered !== undefined ||
          (converted.ok && (converted.split !== undefined || converted.decoded !== undefined))
          ? next
          : copyRecovered(next),
        converted.ok,
      );
      if (converted.ok && steps != null && steps.length > 0) note("convert", task, [first]);
      continue;
    }
    const fits = (source: Candidate): boolean =>
      current.kind === "array" ? Array.isArray(source.value) : isRecord(source.value);
    if (!fits(first)) {
      if (current.kind === "object") {
        if (!enter(current, task, first)) continue;
        pending.push({ leave: current, value: first.value });
        const start = open.length;
        // Explicit selectors may construct fields from a scalar; an unmapped value must survive.
        scheduleFields(current, task, [first], pending, () => {
          const deferred = open.length > start;
          if (deferred) return;
          appendOpen(open, task.at, first.open, cut);
          task.put(copyRecovered(first.value), false);
          note("wrong-shape", task, [first]);
        });
        continue;
      }
      appendOpen(open, task.at, first.open, cut);
      task.put(copyRecovered(first.value), false);
      note("wrong-shape", task, [first]);
      continue;
    }
    const objects = sources.filter((source) => fits(source));
    if (objects.some((source) => source.open !== undefined))
      open.push({ path: pathOf(task.at), state: "open" });
    const primary = objects[0];
    if (primary === undefined) continue;
    if (!enter(current, task, primary)) continue;
    pending.push({ leave: current, value: primary.value });
    if (objects.length > 1) note("merge", task, objects);
    else if (!samePath(primary.at, task.at)) note("select", task, objects);
    if (current.kind === "object") {
      scheduleFields(current, task, objects, pending);
    } else {
      const target: unknown[] = [];
      task.put(target);
      // Only current source indices exist; no previous normalized array is carried forward and
      // no placeholder records are invented to fill a gap.
      const indices = new Set<number>();
      for (const source of objects) {
        if (source.open !== undefined) addOpenIndexes(indices, source.open, cut);
        for (const key of Object.keys(source.value as object)) {
          const index = Number(key);
          if (Number.isInteger(index) && index >= 0 && String(index) === key) indices.add(index);
        }
      }
      for (const index of indices) {
        const at: Trail = { parent: task.at, step: index };
        pending.push({
          rule: current.items,
          bases: selectSources(objects, [[index]], at, cut),
          defaults: [[]],
          at,
          put: (next) => {
            target[index] = next;
          },
        });
      }
    }
  }
  return normalizedResult(present, value, open, changes, sourceCut);
};

// Lazy path inspection must capture only the result's metadata, never the source or executor.
const normalizedResult = (
  present: boolean,
  value: unknown,
  pending: readonly AzaJsonNormalizationPending[],
  changes: readonly AzaJsonNormalizationChange[],
  sourceCut: AzaJsonCut | undefined,
): AzaJsonNormalized => {
  let paths: readonly AzaJsonSourcePath[] | undefined;
  return {
    present,
    value,
    pending,
    get open() {
      return (paths ??= pending.map((entry) => entry.path));
    },
    changes,
    ...(sourceCut === undefined
      ? {}
      : { sourceCut: { ...sourceCut, path: sourceCut.path.slice() } }),
  };
};

export type Field = {
  readonly rule: AzaJsonNormalizationRule;
  readonly bases: readonly Candidate[];
  readonly defaults: readonly AzaJsonSourcePath[];
  readonly at?: Trail;
  readonly put: (value: unknown, usable?: boolean) => void;
};
export type Task =
  | Field
  | { readonly leave: AzaJsonNormalizationRule; readonly value: unknown }
  | { readonly resume: () => void };

const isRecord = (value: unknown): value is Record<string, unknown> =>
  typeof value === "object" && value !== null && !Array.isArray(value) && !isExactNumber(value);

const needsCopy = (value: unknown): value is object =>
  typeof value === "object" && value !== null && !isExactNumber(value);

// Live parser containers keep changing. Detach only selected output, preserving shared/cyclic
// values iteratively rather than retaining the parser or depending on the host call stack.
const copyRecovered = (root: unknown): unknown => {
  // Scalars and immutable exact numbers need no graph traversal or alias bookkeeping.
  if (!needsCopy(root)) return root;
  const copies = new Map<object, object>();
  const pending: { source: object; target: Record<string, unknown> | unknown[] }[] = [];
  const copy = (value: object): object => {
    const prior = copies.get(value);
    if (prior !== undefined) return prior;
    const target: Record<string, unknown> | unknown[] = Array.isArray(value)
      ? []
      : Object.getPrototypeOf(value) === null
        ? (Object.create(null) as Record<string, unknown>)
        : {};
    copies.set(value, target);
    pending.push({ source: value, target });
    return target;
  };
  const result = copy(root);
  while (pending.length > 0) {
    const frame = pending.pop();
    if (frame === undefined) break;
    if (Array.isArray(frame.source) && Array.isArray(frame.target))
      frame.target.length = frame.source.length;
    for (const key of Object.keys(frame.source)) {
      const descriptor = Object.getOwnPropertyDescriptor(frame.source, key);
      if (descriptor !== undefined && Object.hasOwn(descriptor, "value")) {
        const value: unknown = descriptor.value;
        defineOwn(
          frame.target as Record<string, unknown>,
          key,
          needsCopy(value) ? copy(value) : value,
        );
      }
    }
  }
  return result;
};
