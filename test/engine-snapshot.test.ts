// test-scope: private-modules
import { expect, test } from "vitest";
import { engineSnapshotView } from "../rust/js-adapters/src/engine-snapshot";

test("shared engine snapshots preserve signed-zero corrections and held branches", () => {
  const view = engineSnapshotView("shared");
  const read = (zero: number) => {
    const result = view({
      ok: true,
      value: { value: { zero, stable: [1] }, valueIndex: 0, complete: true },
    });
    if (!result.ok || result.value === undefined) throw new Error("snapshot missing");
    return result.value.value as { zero: number; stable: number[] };
  };
  const first = read(0);
  const next = read(-0);
  expect(Object.is(first.zero, 0)).toBe(true);
  expect(Object.is(next.zero, -0)).toBe(true);
  expect(next.stable).toBe(first.stable);
  expect(Object.isFrozen(next)).toBe(true);
  expect(Object.isFrozen(next.stable)).toBe(true);
  expect(read(-0)).toBe(next);
});

test("closing a shared branch protects its new reading without freezing the held open copy", () => {
  const view = engineSnapshotView("shared");
  const first = view({
    ok: true,
    value: {
      value: { done: [1] },
      valueIndex: 0,
      complete: false,
      cut: { path: [], kind: "between" },
    },
  });
  const last = view({ ok: true, value: { value: { done: [1] }, valueIndex: 0, complete: true } });
  if (!first.ok || first.value === undefined || !last.ok || last.value === undefined)
    throw new Error("missing shared reading");
  expect(last.value.value).not.toBe(first.value.value);
  expect(Object.isFrozen(first.value.value)).toBe(false);
  expect(Object.isFrozen(last.value.value)).toBe(true);
  expect(first.value.value).toEqual({ done: [1] });
});

test("shared engine snapshots reconcile deep values without the host stack", () => {
  const view = engineSnapshotView("shared");
  // Match the existing byte-ABI depth regression; the assertion must not recurse either.
  const depth = 100_000;
  const read = () => {
    let value: unknown = null;
    for (let level = 0; level < depth; level++) value = [value];
    const result = view({ ok: true, value: { value, valueIndex: 0, complete: true } });
    if (!result.ok || result.value === undefined) throw new Error("snapshot missing");
    return result.value.value;
  };
  const first = read();
  expect(read()).toBe(first);
  let node = first;
  for (let level = 0; level < depth; level++) {
    if (!Array.isArray(node) || node.length !== 1 || !Object.isFrozen(node))
      throw new Error(`invalid frozen array at depth ${level}`);
    node = node[0];
  }
  expect(node).toBe(null);
});
