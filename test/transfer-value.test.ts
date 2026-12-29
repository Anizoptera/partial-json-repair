// SPDX-License-Identifier: Apache-2.0
// test-scope: private-modules

import { expect, test } from "vitest";
import { isExactNumber, parse } from "../src/index";
import { decodeTransferValue, encodeTransferValue } from "../src/transfer-value";

test("transfer preserves recovered scalars that ordinary JSON silently changes", () => {
  const parsed = parse(
    '{"nan":NaN,"infinity":Infinity,"missing":undefined,"zero":-0,"exact":9007199254740993,"text":"\\ud800","__proto__":{"kept":true},"constructor":2}',
  );
  expect(parsed.ok).toBe(true);
  if (!parsed.ok) return;
  const encoded = encodeTransferValue(parsed.value);
  expect(encoded.ok).toBe(true);
  if (!encoded.ok) return;
  // This is the wire table, not the recovered value: native JSON must preserve its representation.
  const decoded = decodeTransferValue(JSON.parse(JSON.stringify(encoded.value)));
  expect(decoded.ok).toBe(true);
  if (!decoded.ok) return;
  const value = decoded.value as Record<string, unknown>;
  expect(Number.isNaN(value.nan)).toBe(true);
  expect(value.infinity).toBe(Infinity);
  expect(Object.hasOwn(value, "missing")).toBe(true);
  expect(value.missing).toBeUndefined();
  expect(Object.is(value.zero, -0)).toBe(true);
  expect(isExactNumber(value.exact)).toBe(true);
  if (isExactNumber(value.exact)) expect(value.exact.text).toBe("9007199254740993");
  expect(value.text).toBe("\uD800");
  expect(Object.hasOwn(value, "__proto__")).toBe(true);
  expect(value.__proto__).toEqual({ kept: true });
  expect(Object.getPrototypeOf(value)).toBe(Object.prototype);
  expect(value.constructor).toBe(2);
});

test("transfer value references preserve aliases and cycles without persistent history", () => {
  const shared = { __proto__: null, text: "kept" };
  const source: { left: object; right: object; self?: object } = { left: shared, right: shared };
  source.self = source;
  const encoded = encodeTransferValue(source);
  expect(encoded.ok).toBe(true);
  if (!encoded.ok) return;
  const decoded = decodeTransferValue(JSON.parse(JSON.stringify(encoded.value)));
  expect(decoded.ok).toBe(true);
  if (!decoded.ok) return;
  const value = decoded.value as typeof source;
  expect(value.left).toBe(value.right);
  expect(value.self).toBe(value);
  expect(Object.getPrototypeOf(value.left)).toBeNull();
});

test("transfer handles deeply nested recovered values without recursive host serialization", () => {
  const depth = 4096;
  const parsed = parse("[".repeat(depth) + "0" + "]".repeat(depth), { maxDepth: -1 });
  expect(parsed.ok).toBe(true);
  if (!parsed.ok) return;
  const encoded = encodeTransferValue(parsed.value);
  expect(encoded.ok).toBe(true);
  if (!encoded.ok) return;
  const decoded = decodeTransferValue(JSON.parse(JSON.stringify(encoded.value)));
  expect(decoded.ok).toBe(true);
  if (!decoded.ok) return;
  let value = decoded.value;
  for (let level = 0; level < depth; level++) {
    if (!Array.isArray(value) || value.length !== 1) throw new Error("lost nested array");
    value = value[0];
  }
  expect(value).toBe(0);
});

test("invalid transfer payloads fail instead of silently changing the recovered value", () => {
  for (const encoded of [
    [["number", "01"]],
    [["exact", '"not a number"']],
    [["exact", " 1"]],
    [["exact", "1\n"]],
    [["object", false, [["value", 1]]]],
    [
      [
        "object",
        false,
        [
          ["value", 0],
          ["value", 0],
        ],
      ],
    ],
    [["array", 1, [["length", 0]]]],
    [["array", -1, []]],
    [["unknown"]],
  ])
    expect(decodeTransferValue(encoded).ok).toBe(false);
  let reads = 0;
  const accessor = {
    get value() {
      reads++;
      return 1;
    },
  };
  expect(encodeTransferValue(accessor).ok).toBe(false);
  expect(reads).toBe(0);
  expect(encodeTransferValue({ value: () => 1 }).ok).toBe(false);
  expect(encodeTransferValue(new Date()).ok).toBe(false);
});
