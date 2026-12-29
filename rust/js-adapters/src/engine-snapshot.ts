// SPDX-License-Identifier: Apache-2.0

/** Restores JavaScript snapshot ownership after a native or WASM boundary returns owned values. */
import type { EngineSnapshotOutcome } from "./engine-wire";
import { isEngineMatch } from "./engine-wire";
import type { AzaJsonRecovery } from "../../../src/types";
import { isExactNumber } from "../../../src/exact-number";
import { copyFrame, defineOwn } from "../../../src/tree";
import type { EngineStreamOptions } from "./engine-configuration";

type SharedFrame = {
  readonly next: Record<string, unknown>;
  readonly prior: Record<string, unknown> | undefined;
  readonly keys: string[];
  readonly priorKeys: string[];
  readonly copy: Record<string, unknown>;
  readonly openDepth: number | undefined;
  index: number;
  reuse: Record<string, unknown> | undefined;
};

const sharedFrame = (
  next: object,
  previous: unknown,
  openDepth: number | undefined,
  freeze: boolean,
): SharedFrame => {
  const prior =
    typeof previous === "object" &&
    previous !== null &&
    !isExactNumber(previous) &&
    Array.isArray(next) === Array.isArray(previous) &&
    Object.getPrototypeOf(next) === Object.getPrototypeOf(previous)
      ? (previous as Record<string, unknown>)
      : undefined;
  const keys = Object.keys(next);
  const priorKeys = prior === undefined ? [] : Object.keys(prior);
  return {
    next: next as Record<string, unknown>,
    prior,
    keys,
    priorKeys,
    copy: copyFrame(next) as Record<string, unknown>,
    openDepth,
    index: 0,
    // A just-closed branch must not reuse and freeze an earlier private open-container copy.
    reuse:
      openDepth === undefined &&
      keys.length === priorKeys.length &&
      (!freeze || Object.isFrozen(prior))
        ? prior
        : undefined,
  };
};

const finishFrame = (frame: SharedFrame, freeze: boolean): unknown =>
  frame.reuse ?? (freeze && frame.openDepth === undefined ? Object.freeze(frame.copy) : frame.copy);

// Only ancestors of the cut are open; carrying a depth avoids copying paths at every level.
const childDepth = (
  frame: SharedFrame,
  key: string,
  cutPath: readonly (string | number)[] | undefined,
) =>
  frame.openDepth !== undefined &&
  cutPath !== undefined &&
  frame.openDepth < cutPath.length &&
  String(cutPath[frame.openDepth]) === key
    ? frame.openDepth + 1
    : undefined;

const sharedValue = (
  next: unknown,
  previous: unknown,
  freeze: boolean,
  cutPath: readonly (string | number)[] | undefined,
  openDepth = cutPath === undefined ? undefined : 0,
): unknown => {
  // Decoded trees can exceed the host stack; frames retain only the current ancestor path.
  const frames: SharedFrame[] = [];
  for (;;) {
    let value: unknown = next;
    if (Object.is(next, previous)) value = previous;
    else if (isExactNumber(next)) {
      if (isExactNumber(previous) && next.text === previous.text) value = previous;
    } else if (typeof next === "object" && next !== null) {
      const frame = sharedFrame(next, previous, openDepth, freeze);
      if (frame.keys.length > 0) {
        frames.push(frame);
        const key = frame.keys[0] as string;
        next = frame.next[key];
        previous = frame.prior?.[key];
        openDepth = childDepth(frame, key, cutPath);
        continue;
      }
      value = finishFrame(frame, freeze);
    }
    for (;;) {
      const frame = frames.at(-1);
      if (frame === undefined) return value;
      const key = frame.keys[frame.index] as string;
      // Equality must distinguish signed zero and recognize NaN before reusing a held branch.
      if (key !== frame.priorKeys[frame.index] || !Object.is(value, frame.prior?.[key]))
        frame.reuse = undefined;
      defineOwn(frame.copy, key, value);
      frame.index++;
      if (frame.index < frame.keys.length) {
        const child = frame.keys[frame.index] as string;
        next = frame.next[child];
        previous = frame.prior?.[child];
        openDepth = childDepth(frame, child, cutPath);
        break;
      }
      frames.pop();
      value = finishFrame(frame, freeze);
    }
  }
};

/** Applies the configured owned-copy or stable frozen-branch contract to decoded snapshots. */
export const engineSnapshotView = (
  view: NonNullable<EngineStreamOptions["view"]>,
  selected = false,
): ((outcome: EngineSnapshotOutcome) => EngineSnapshotOutcome) => {
  let previous: unknown;
  let valueIndex: number | undefined;
  const share = (snapshot: AzaJsonRecovery): unknown => {
    const cut = snapshot.cut?.path;
    if (!selected) return sharedValue(snapshot.value, previous, view !== "unfrozen", cut);
    if (!Array.isArray(snapshot.value)) return snapshot.value;
    const prior = Array.isArray(previous) ? previous : [];
    // Match records and lists belong to this reading; only their recovered data may be shared.
    return snapshot.value.map((item: unknown, index: number) => {
      if (!isEngineMatch(item)) return item;
      const before: unknown = prior[index];
      const same =
        isEngineMatch(before) &&
        item.valueIndex === before.valueIndex &&
        item.span.start.offset === before.span.start.offset &&
        item.span.start.chunk === before.span.start.chunk &&
        item.span.start.unit === before.span.start.unit &&
        item.path.length === before.path.length &&
        item.path.every((part, at) => part === before.path[at]);
      const open = cut !== undefined && item.path.every((part, at) => part === cut[at]);
      return {
        ...item,
        value: sharedValue(
          item.value,
          same ? before.value : undefined,
          view !== "unfrozen",
          open ? cut : undefined,
          open ? item.path.length : undefined,
        ),
      };
    });
  };
  return (outcome) => {
    if (view === "owned") return outcome;
    if (outcome.ok) {
      if (outcome.value === undefined) return outcome;
      if (outcome.value.valueIndex !== valueIndex) previous = undefined;
      previous = share(outcome.value);
      valueIndex = outcome.value.valueIndex;
      return { ok: true, value: { ...outcome.value, value: previous } };
    }
    if (outcome.failure.kind !== "limit-reached" && outcome.failure.kind !== "policy-refused")
      return outcome;
    if (outcome.failure.recovered === undefined) return outcome;
    previous = share(outcome.failure.recovered);
    return {
      ok: false,
      failure: { ...outcome.failure, recovered: { ...outcome.failure.recovered, value: previous } },
    };
  };
};
