// SPDX-License-Identifier: Apache-2.0

/**
 * A limit that cuts content is visible on the outcome itself. With diagnostics off a cut value
 * would otherwise read `ok: true, complete: true` with members missing: a wrong value that looks
 * right, the worst failure for callers who read only the result.
 */
import { expect, it } from "vitest";
import { parse, select } from "../src/index";

it("names a reached limit with diagnostics off, and nothing on clean input", () => {
  expect(parse('{"a":1,"b":[[[1]]],"c":[[[2]]]}', { maxDepth: 2 })).toEqual({
    ok: true,
    value: { a: 1, b: [], c: [] },
    complete: true,
    // One entry per kind, at its first occurrence.
    limited: [{ kind: "depth-cut", path: ["b", 0], at: { offset: 12, unit: "utf16" } }],
  });
  expect(parse('{"a":[1]}', { maxDepth: 2 })).not.toHaveProperty("limited");
});

it("gives a selected match only the cuts inside it", () => {
  const result = parse('{"a":1,"b":[[[1]]]}', { maxDepth: 2, select: select([["a"], ["b"]]) });
  expect(result).toMatchObject({ limited: [{ kind: "depth-cut", path: ["b", 0] }] });
  const onlyA = parse('{"a":1,"b":[[[1]]]}', { maxDepth: 2, select: select([["a"]]) });
  expect(onlyA).toMatchObject({ ok: true, value: [{ path: ["a"] }] });
  expect(onlyA).not.toHaveProperty("limited");
});
