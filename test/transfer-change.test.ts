// SPDX-License-Identifier: Apache-2.0
// test-scope: private-modules

import { isDeepStrictEqual } from "node:util";
import { expect, test } from "vitest";
import { createStreamParser, parse, sharedView } from "../src/index";
import { transferChanges } from "../src/transfer-change";
import type { TransferReading } from "../src/transfer-change";
import { applyTransferChanges } from "../src/transfer-apply";
import { protectTransferContainer } from "../src/transfer-readonly";

const send = (before: TransferReading | undefined, value: unknown): unknown => {
  const changes = transferChanges(before, value);
  if (!changes.ok) throw new Error(changes.failure.message);
  return JSON.parse(JSON.stringify(changes.value.changes));
};

test("moved scalar copies preserve signed zero and exact-number aliases", () => {
  const parsed = parse("9007199254740993");
  if (!parsed.ok) throw new Error(parsed.failure.kind);
  const first = applyTransferChanges(
    undefined,
    send(undefined, { exact: parsed.value, negative: -0, positive: 0 }),
  );
  if (!first.ok) throw new Error(first.failure.message);
  const expected = { nested: [-0, 0, NaN, undefined, parsed.value, parsed.value] };
  const moved = applyTransferChanges(first, send(first, expected));
  if (!moved.ok) throw new Error(moved.failure.message);
  expect(isDeepStrictEqual(moved.value, expected)).toBe(true);
  if (typeof moved.value !== "object" || moved.value === null) throw new Error("missing root");
  const nested: unknown = Reflect.get(moved.value, "nested");
  if (!Array.isArray(nested)) throw new TypeError("missing nested values");
  expect(nested[4]).toBe(nested[5]);
});

test("structural reuse preserves splitting and merging aliases across copied branches", () => {
  const shared = { text: "kept" };
  const original = { old: { left: shared, right: shared }, held: shared };
  const initial = applyTransferChanges(
    undefined,
    send(undefined, original),
    protectTransferContainer,
  );
  if (!initial.ok) throw new Error(initial.failure.message);
  const left = { text: "kept" };
  const right = { text: "kept" };
  const joined = { text: "kept" };
  const readings = [
    { fresh: { left, right }, held: left },
    { fresh: { left: joined, right: joined }, held: joined },
  ];
  let prior = initial;
  for (const expected of readings) {
    const applied = applyTransferChanges(prior, send(prior, expected), protectTransferContainer);
    if (!applied.ok) throw new Error(applied.failure.message);
    expect(isDeepStrictEqual(applied.value, expected)).toBe(true);
    const value = applied.value as typeof expected;
    expect(value.fresh.left).toBe(value.held);
    expect(value.fresh.left === value.fresh.right).toBe(
      expected.fresh.left === expected.fresh.right,
    );
    prior = applied;
  }
  const held = initial.value as typeof original;
  expect(held.old.left).toBe(held.old.right);
  expect(held.old.left).toBe(held.held);
});

test("structured changes reconstruct real parser prefixes and preserve held readings", () => {
  const stream = createStreamParser({ view: sharedView });
  const source =
    '{"title":"Café 🙂 grows","stable":{"kept":true},"items":[{"text":"first"},2],"title":{"text":"corrected"},"exact":1e400}';
  let backend: { readonly value: unknown } | undefined;
  let frontend: { readonly value: unknown } | undefined;
  const held: { readonly actual: unknown; readonly expected: unknown }[] = [];
  try {
    for (const character of source) {
      for (const outcome of stream.feed(character)) expect(outcome.ok).toBe(true);
      const snapshot = stream.snapshot();
      if (!snapshot.ok || snapshot.value === undefined) continue;
      const reading = snapshot.value;
      const expected = { value: reading.value, complete: reading.complete, cut: reading.cut };
      const wire = send(backend, expected);
      const sent = applyTransferChanges(backend, wire);
      const received = applyTransferChanges(frontend, wire, protectTransferContainer);
      if (!sent.ok || !received.ok) throw new Error("failed to reconstruct a parser prefix");
      expect(isDeepStrictEqual(received.value, expected)).toBe(true);
      backend = { value: sent.value };
      frontend = { value: received.value };
      held.push({ actual: received.value, expected });
    }
    for (const reading of held)
      expect(isDeepStrictEqual(reading.actual, reading.expected)).toBe(true);
    expect(held.length).toBeGreaterThan(0);
  } finally {
    stream.close();
  }
});

test("received revisions reject writes and malformed changes keep prior recovery intact", () => {
  const initial = applyTransferChanges(
    undefined,
    send(undefined, { text: "prefix", stable: { kept: true } }),
    protectTransferContainer,
  );
  if (!initial.ok) throw new Error(initial.failure.message);
  const value = initial.value as { text: string; stable: { kept: boolean } };
  expect(Reflect.set(value, "text", "corrupted")).toBe(false);
  expect(Reflect.set(value.stable, "kept", false)).toBe(false);
  const next = applyTransferChanges(
    initial,
    send(initial, { text: "prefix grows", stable: { kept: true } }),
    protectTransferContainer,
  );
  if (!next.ok) throw new Error(next.failure.message);
  const updated = next.value as typeof value;
  expect(updated.text).toBe("prefix grows");
  expect(updated.stable).toBe(value.stable);
  expect(value.text).toBe("prefix");
  const bad = applyTransferChanges(
    next,
    [{ kind: "text", path: ["text"], edits: [[100, 0, "bad"]] }],
    protectTransferContainer,
  );
  expect(bad.ok).toBe(false);
  const inherited: unknown = Object.assign(Object.create({ kind: "replace" }), {
    path: [],
    value: [["null"]],
  });
  expect(applyTransferChanges(next, [inherited]).ok).toBe(false);
  expect(updated.text).toBe("prefix grows");
  expect(applyTransferChanges(undefined, [{ kind: "link", path: [], from: [] }]).ok).toBe(false);
});

test("changed cyclic readings keep aliases and held revisions distinct", () => {
  const shared = { text: "prefix" };
  const source: { left: typeof shared; right: typeof shared; self?: object } = {
    left: shared,
    right: shared,
  };
  source.self = source;
  const first = applyTransferChanges(undefined, send(undefined, source), protectTransferContainer);
  if (!first.ok) throw new Error(first.failure.message);
  shared.text = "prefix grows";
  const second = applyTransferChanges(first, send(first, source), protectTransferContainer);
  if (!second.ok) throw new Error(second.failure.message);
  const value = second.value as typeof source;
  expect(value.left).toBe(value.right);
  expect(value.self).toBe(value);
  expect(value.left.text).toBe("prefix grows");
  expect((first.value as typeof source).left.text).toBe("prefix");
});

test("new subtrees keep references to values already present in the reading", () => {
  const source: { kept: { text: string }; added?: { copy: object } } = {
    kept: { text: "existing" },
  };
  const first = applyTransferChanges(undefined, send(undefined, source), protectTransferContainer);
  if (!first.ok) throw new Error(first.failure.message);
  const next = { added: { copy: source.kept }, kept: source.kept };
  const second = applyTransferChanges(first, send(first, next), protectTransferContainer);
  if (!second.ok) throw new Error(second.failure.message);
  const value = second.value as typeof source;
  expect(value.added?.copy).toBe(value.kept);
});

test("array changes cannot install named properties or traverse missing path elements", () => {
  const first = applyTransferChanges(
    undefined,
    send(undefined, { items: [], undefined: [] }),
    protectTransferContainer,
  );
  if (!first.ok) throw new Error(first.failure.message);
  const sparse: string[] = [];
  sparse.length = 1;
  const invalid = [
    { kind: "replace", path: ["items", "constructor"], value: [["number", "1"]] },
    { kind: "length", path: sparse, length: 1 },
  ];
  for (const change of invalid) expect(applyTransferChanges(first, [change]).ok).toBe(false);
  expect(isDeepStrictEqual(first.value, { items: [], undefined: [] })).toBe(true);
});

test("growing text sends new content rather than repeating its received prefix", () => {
  const lengths: number[] = [];
  for (const prefix of ["x".repeat(128), "x".repeat(8192)]) {
    const wire = JSON.stringify(
      send({ value: { text: prefix } }, { text: prefix + "new content" }),
    );
    lengths.push(wire.length);
    const applied = applyTransferChanges({ value: { text: prefix } }, JSON.parse(wire));
    if (!applied.ok) throw new Error(applied.failure.message);
    expect((applied.value as { text: string }).text).toBe(prefix + "new content");
  }
  expect(lengths[1]).toBeLessThan((lengths[0] ?? 0) * 2);
});

test("a parser list correction does not resend its already received first root", () => {
  const stream = createStreamParser({ view: sharedView });
  const text = "already received".repeat(64);
  try {
    for (const item of stream.feed(JSON.stringify({ text }))) expect(item.ok).toBe(true);
    const first = stream.snapshot();
    if (!first.ok || first.value === undefined) throw new Error("missing first reading");
    const plan = transferChanges(undefined, first.value.value);
    if (!plan.ok) throw new Error(plan.failure.message);
    const initial = applyTransferChanges(undefined, plan.value.changes);
    if (!initial.ok) throw new Error(initial.failure.message);
    for (const item of stream.feed(',{"next":"growing')) expect(item.ok).toBe(true);
    const next = stream.snapshot();
    if (!next.ok || next.value === undefined) throw new Error("missing corrected reading");
    const changes = send({ ...initial, references: plan.value.references }, next.value.value);
    const result = applyTransferChanges(initial, changes);
    if (!result.ok) throw new Error(result.failure.message);
    expect(isDeepStrictEqual(result.value, next.value.value)).toBe(true);
    expect(JSON.stringify(changes).includes(text)).toBe(false);
  } finally {
    stream.close();
  }
});

test("a later reading can split a former alias into distinct equal objects", () => {
  const shared = { text: "before" };
  const first = applyTransferChanges(
    undefined,
    send(undefined, { left: shared, right: shared }),
    protectTransferContainer,
  );
  if (!first.ok) throw new Error(first.failure.message);
  const next = { left: { text: "after" }, right: { text: "after" } };
  const second = applyTransferChanges(first, send(first, next), protectTransferContainer);
  if (!second.ok) throw new Error(second.failure.message);
  const value = second.value as typeof next;
  expect(value.left.text).toBe("after");
  expect(value.right.text).toBe("after");
  expect(value.left).not.toBe(value.right);
});

test("moving a live branch also transfers changes made since its prior reading", () => {
  const source = { child: { text: "received prefix".repeat(64) } };
  const plan = transferChanges(undefined, source);
  if (!plan.ok) throw new Error(plan.failure.message);
  const first = applyTransferChanges(undefined, plan.value.changes, protectTransferContainer);
  if (!first.ok) throw new Error(first.failure.message);
  const prefix = source.child.text;
  source.child.text += " and new text";
  const next = { wrapper: source, alias: source.child };
  const changes = send({ ...first, references: plan.value.references }, next);
  const second = applyTransferChanges(first, changes, protectTransferContainer);
  if (!second.ok) throw new Error(second.failure.message);
  expect(isDeepStrictEqual(second.value, next)).toBe(true);
  const value = second.value as typeof next;
  expect(value.wrapper.child).toBe(value.alias);
  expect((first.value as typeof source).child.text).toBe(prefix);
  expect(JSON.stringify(changes).includes(prefix)).toBe(false);
});
