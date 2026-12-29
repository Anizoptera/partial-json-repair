// SPDX-License-Identifier: Apache-2.0

/**
 * A `{` or `[` where an object's next key belongs. On one line it is a member written without its
 * key and is dropped as one, so the members after it survive; after a line break, or as the next
 * element of an array, it is the next record after a cut one and closes the object.
 */
import { describe, expect, it } from "vitest";
import {
  ANY_DEPTH,
  createStreamParser,
  diagnostics,
  parse,
  parseMany,
  repair,
  select,
} from "../src/index";

const cases = [
  ['{"a":1, [2], "b":3}', { a: 1, b: 3 }, ["dropped-member"]],
  ['{"a":1, {"b":2}, "c":3}', { a: 1, c: 3 }, ["dropped-member"]],
  ['{"a":1 [2], "b":3}', { a: 1, b: 3 }, ["dropped-member"]],
  ['{"a":1 [2] "b":3}', { a: 1, b: 3 }, ["dropped-member", "missing-comma"]],
  ['{"a":{"x":1, [2, {"q":1}], "y":2}}', { a: { x: 1, y: 2 } }, ["dropped-member"]],
] as const;

describe("keyless member", () => {
  it("only delivers occurrences under spelled keys, including an empty key", () => {
    const options = { select: select([[ANY_DEPTH, "a"]], { occurrences: true }) };
    const result = repair('{"x":1, {"a":1}, "":{"a":2}}', options);
    expect(result).toMatchObject({ ok: true, value: [{ path: ["", "a"], value: "2" }] });
  });

  it.each(cases)(
    "drops the keyless value in %s and keeps every later member",
    (input, value, kinds) => {
      const parsed = parse(input, { diagnostics });
      expect(parsed.ok).toBe(true);
      if (!parsed.ok) return;
      expect(parsed.value).toEqual(value);
      expect(parsed.diagnostics.repairs.map(({ kind }) => kind)).toEqual(kinds);
      expect([...parseMany(input)].map((item) => item.ok && item.value)).toEqual([value]);
      const repaired = repair(input);
      expect(repaired.ok).toBe(true);
      if (repaired.ok) expect(JSON.parse(repaired.value)).toEqual(value);
    },
  );

  it.each(cases)("reads %s the same at every chunk split", (input, value) => {
    for (let split = 0; split <= input.length; split++) {
      const stream = createStreamParser();
      const items = [
        ...stream.feed(input.slice(0, split)),
        ...stream.feed(input.slice(split)),
        ...stream.end(),
      ];
      expect(items.map((item) => item.ok && item.value)).toEqual([value]);
    }
  });

  it("uses the written array separator when an object loses its closer", () => {
    const input = '[{"x":1,\n{"x":2}]';
    const options = { diagnostics, recover: { "trailing-comma": false, "missing-comma": false } };
    expect(repair(input, options)).toMatchObject({
      ok: true,
      value: '[{"x":1},\n{"x":2}]',
      diagnostics: { repairs: [{ kind: "unclosed-object" }] },
    });
    for (let split = 0; split <= input.length; split++) {
      const stream = createStreamParser(options);
      const items = [
        ...stream.feed(input.slice(0, split)),
        ...stream.feed(input.slice(split)),
        ...stream.end(),
      ];
      expect(items).toMatchObject([{ ok: true, value: [{ x: 1 }, { x: 2 }] }]);
    }
  });

  it("keeps the next record after a cut one", () => {
    for (const input of ['{"id":2,\n{"id":3}', '{"id":2\n{"id":3}']) {
      expect([...parseMany(input)].map((item) => item.ok && item.value)).toEqual([
        { id: 2 },
        { id: 3 },
      ]);
    }
    for (const input of ['[{"x":1, {"x":2}]', '[{"x":1 {"x":2}]']) {
      expect(parse(input)).toMatchObject({ ok: true, value: [{ x: 1 }, { x: 2 }] });
    }
  });
});
