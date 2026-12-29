// SPDX-License-Identifier: Apache-2.0
// test-scope: private-modules

import { expect, test } from "vitest";
import { transferTextEdits, transferTextWork } from "../src/transfer-text";
import { applyTransferChanges } from "../src/transfer-apply";
import { encodeUpdates } from "../src/index";
import { holdWorkBudget } from "../src/cooperative-budget";

// This quadratic oracle is independent of the production frontier traversal. Small exhaustive
// strings expose edit-boundary and repeated-character mistakes without a slow randomized lane.
const distance = (before: string, after: string): number => {
  let row = Array.from({ length: after.length + 1 }, (_, i) => i);
  for (let a = 0; a < before.length; a++) {
    const next = [a + 1];
    for (let b = 0; b < after.length; b++)
      next.push(
        before.charCodeAt(a) === after.charCodeAt(b)
          ? (row[b] ?? 0)
          : Math.min(row[b + 1] ?? 0, next[b] ?? 0) + 1,
      );
    row = next;
  }
  return row[after.length] ?? 0;
};

test("text comparison can be stopped before its correction is materialized", () => {
  const work = transferTextWork("a".repeat(2048), "b".repeat(2048));
  expect(work.next().done).toBe(false);
  work.return?.();
  expect(work.next().done).toBe(true);
});

test("queued transfer cancellation closes the producer during correction planning", async () => {
  // Force cooperation at a real checkpoint rather than depending on a machine's diff speed.
  const releaseBudget = holdWorkBudget(0);
  const controller = new AbortController();
  let released = false;
  function* source() {
    try {
      yield { ok: true as const, value: { text: "a".repeat(2048) } };
      setImmediate(() => {
        controller.abort("queued correction cancellation");
      });
      yield { ok: true as const, value: { text: "b".repeat(2048) } };
    } finally {
      released = true;
    }
  }
  const encoded = encodeUpdates(source(), { signal: controller.signal });
  try {
    await encoded.next();
    await encoded.next();
    const stopped = await encoded.next();
    if (stopped.done === true || stopped.value.ok)
      throw new Error("correction escaped cancellation");
    expect(stopped.value.failure.kind).toBe("aborted");
    expect(released).toBe(true);
  } finally {
    await encoded.close();
    releaseBudget();
  }
});

test("encoder closure does not inspect a late producer result", async () => {
  const entered = Promise.withResolvers<void>();
  const pending = Promise.withResolvers<{ readonly ok: true; readonly value: string }>();
  let reads = 0;
  let released = false;
  async function* source() {
    try {
      entered.resolve();
      yield await pending.promise;
    } finally {
      released = true;
    }
  }
  const encoded = encodeUpdates(source());
  try {
    await encoded.next();
    const read = encoded.next();
    await entered.promise;
    const closing = encoded.close();
    pending.resolve({
      ok: true,
      get value() {
        reads++;
        return "late";
      },
    });
    await Promise.all([read, closing]);
    expect(reads).toBe(0);
    expect(released).toBe(true);
  } finally {
    pending.resolve({ ok: true, value: "cleanup" });
    await encoded.close();
  }
});

test("text edits reconstruct exhaustive short strings with minimum inserted and deleted content", () => {
  const words = [""];
  let level = [""];
  for (let depth = 0; depth < 5; depth++) {
    level = level.flatMap((word) => [word + "a", word + "b"]);
    words.push(...level);
  }
  for (const before of words)
    for (const after of words) {
      const edits = transferTextEdits(before, after);
      expect(edits.reduce((cost, [, removed, insert]) => cost + removed + insert.length, 0)).toBe(
        distance(before, after),
      );
      if (before === after) continue;
      const result = applyTransferChanges({ value: before }, [{ kind: "text", path: [], edits }]);
      if (!result.ok) throw new Error(result.failure.message);
      expect(result.value).toBe(after);
    }
});

test("text edits preserve surrogate halves and reject malformed ranges atomically", () => {
  for (const length of [511, 512, 513, 1024]) {
    const prefix = "a".repeat(length);
    const suffix = "b".repeat(length);
    const before = prefix + "\uD800" + suffix;
    const after = prefix + "\uDC00" + suffix;
    const edits = transferTextEdits(before, after);
    expect(edits).toEqual([[length, 1, "\uDC00"]]);
    const applied = applyTransferChanges({ value: before }, [{ kind: "text", path: [], edits }]);
    if (!applied.ok) throw new Error(applied.failure.message);
    expect(applied.value).toBe(after);
  }
  for (const [before, after] of [
    ["🙂x\uD800", "🙃y\uD800"],
    ["\uD800a\uDC00", "\uD800b\uDC00"],
  ]) {
    if (before === undefined || after === undefined) throw new Error("missing fixture");
    const result = applyTransferChanges({ value: before }, [
      { kind: "text", path: [], edits: transferTextEdits(before, after) },
    ]);
    if (!result.ok) throw new Error(result.failure.message);
    expect(result.value).toBe(after);
  }
  const before = { value: "retained" };
  for (const edits of [
    [],
    [[-1, 0, "x"]],
    [[0, 99, "x"]],
    [
      [2, 2, "x"],
      [3, 0, "y"],
    ],
    [[0, 0, 1]],
    [[NaN, 0, "x"]],
  ]) {
    expect(applyTransferChanges(before, [{ kind: "text", path: [], edits }]).ok).toBe(false);
    expect(before.value).toBe("retained");
  }
});
