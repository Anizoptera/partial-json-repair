// SPDX-License-Identifier: Apache-2.0
import { sameValue, seenDifference } from "./same-value.ts";

// Project the generator's ASCII records by the width of their emitted fields.
// Only the open row needs reconstruction. No tested parser supplies the answer.
function visible(value: unknown, left: number): unknown {
  if (left <= 0) return undefined;
  if (typeof value === "string") {
    if (JSON.stringify(value).length !== value.length + 2)
      throw new Error("Escaped stream field needs a source offset map");
    return value.slice(0, left - 1);
  }
  if (typeof value !== "object" || value === null)
    return left > JSON.stringify(value).length ? value : undefined;
  const array = Array.isArray(value);
  const result: Record<string, unknown> = {};
  left--; // opening bracket or brace
  for (const [key, child] of Object.entries(value)) {
    if (!array) left -= JSON.stringify(key).length + 1;
    if (left <= 0) break;
    const width = JSON.stringify(child).length;
    const part = left > width ? child : visible(child, left);
    if (part !== undefined) result[key] = part;
    left -= width + 1;
  }
  return array ? Object.values(result) : result;
}

export function frameTargets(rows: readonly unknown[], frames: readonly number[], chunk: number) {
  let start = 1;
  let count = 0;
  let width = JSON.stringify(rows[0]).length;
  return frames.map((at) => {
    const end = (at + 1) * chunk;
    while (count < rows.length && start + width <= end) {
      start += width + 1;
      count++;
      if (count < rows.length) width = JSON.stringify(rows[count]).length;
    }
    return { at, count, tail: count < rows.length ? visible(rows[count], end - start) : undefined };
  });
}

// Checks each scheduled live read against the source prefix and keeps the FIRST departure as a
// sentence (`seen`), so a "prefix differs" cell says which read departed and how, the same way a
// whole-answer difference does; later reads after a departure are not judged.
export function observeFrames(rows: readonly unknown[], targets: ReturnType<typeof frameTargets>) {
  let next = 0;
  let miss: string | undefined;
  return {
    read(this: void, at: number, live: unknown) {
      const target = targets[next++];
      if (miss !== undefined) return;
      if (target?.at !== at) {
        miss = `read after chunk ${at}, scheduled ${target === undefined ? "none" : `after chunk ${target.at}`}`;
        return;
      }
      const want = rows.slice(0, target.count);
      if (target.tail !== undefined) want.push(target.tail);
      if (!sameValue(live, want)) miss = `after chunk ${at}: ${seenDifference(want, live)}`;
    },
    complete: () => miss === undefined && next === targets.length,
    seen: (): string =>
      miss ?? `scheduled read after chunk ${String(targets[next]?.at)} never arrived`,
  };
}
