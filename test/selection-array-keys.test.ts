// SPDX-License-Identifier: Apache-2.0

import { describe, expect, it } from "vitest";
import { ANY, createStreamParser, parse, repair, select } from "../src/index";

type Path = readonly (string | number | typeof ANY)[];

/** What a path names in a recovered tree, by a walk of its own. */
const named = (root: unknown, path: Path): [string, unknown][] => {
  let found: [(string | number)[], unknown][] = [[[], root]];
  for (const step of path)
    found = found.flatMap(([at, value]) =>
      typeof value !== "object" || value === null
        ? []
        : Object.entries(value)
            .map(([key, item]): [string | number, unknown] => [
              Array.isArray(value) ? Number(key) : key,
              item,
            ])
            .filter(([key]) => step === ANY || step === key)
            .map(([key, item]): [(string | number)[], unknown] => [[...at, key], item]),
    );
  return found.map(([at, value]) => [JSON.stringify(at), value]);
};

const INPUTS = [
  '{"a":[1,2,"b":3}',
  '{"a":[1,"x","b":{"c":[4]},"d":5}',
  '["a":1,"b":2]',
  '["x","a":1,"b":["y","c":2]]',
  '{"a":["x","y"],"b":"z"}',
  String.raw`{"a":["x","b\n":3,"b":4}`,
];
const PATHS: Path[] = [
  ["a"],
  ["b"],
  ["a", ANY],
  [0, "b"],
  [ANY, "b"],
  [ANY, "b", ANY],
  [ANY],
  ["d"],
];

describe("a colon after an array's string, under a selection", () => {
  for (const text of INPUTS)
    it(`selects from ${text} what whole recovery holds there`, () => {
      const whole = parse(text);
      if (!whole.ok) throw new Error("no value");
      for (const path of PATHS) {
        const expected = named(whole.value, path);
        const answer = parse(text, { select: select([path]) });
        if (!answer.ok) throw new Error(JSON.stringify(answer));
        expect(answer.value.map((m) => [JSON.stringify(m.path), m.value])).toEqual(expected);
        for (const occurrences of [false, true])
          for (let cut = 1; cut < text.length; cut++) {
            const stream = createStreamParser({ select: select([path], { occurrences }) });
            const seen = [
              ...stream.feed(text.slice(0, cut)),
              ...stream.feed(text.slice(cut)),
              ...stream.end(),
            ].flatMap((r) => (r.ok ? [r.value] : []));
            expect(
              seen.map((m) => [JSON.stringify(m.path), m.value]),
              `${JSON.stringify(path)} cut at ${cut}, occurrences ${occurrences}`,
            ).toEqual(expected);
          }
      }
    });
});

describe("the repaired text of an array a colon closed early", () => {
  const inputs = [
    ...INPUTS,
    '{"a":[1,2 "b":3}',
    '{"a":[1,2\n "b":3}',
    '{"a":["b":3}',
    '["x" "a":[1],"b":2]',
    '[["c":3],["x" "b":{"b":[2 "d":3}]]',
    // Enough matches for the pass that orders them all at once.
    `[${'["x" "b":1,"b":{"b":[2 "d":3}],'.repeat(40)}0]`,
  ];
  for (const text of inputs)
    it(`is JSON for ${JSON.stringify(text.slice(0, 40))}, whole and selected`, () => {
      const whole = parse(text);
      const written = repair(text);
      if (!whole.ok || !written.ok) throw new Error("no value");
      expect(JSON.parse(written.value)).toEqual(whole.value);
      for (const path of PATHS) {
        const matches = repair(text, { select: select([path]) });
        if (!matches.ok) throw new Error(JSON.stringify(matches));
        expect(
          matches.value.map((m): unknown => JSON.parse(m.value)),
          JSON.stringify(path),
        ).toEqual(named(whole.value, path).map(([, value]) => value));
      }
    });
});

describe("a bare value's limits", () => {
  it("ends its location at the word, before the space after it", () => {
    for (const [text, end] of [
      ['{"a":true ,"ok":1}', 9],
      ['{"a":two words  ,"ok":1}', 14],
      ['{"a":12 ,"ok":1}', 7],
    ] as const) {
      const answer = parse(text, { select: select([["a"]]) });
      expect(answer.ok && answer.value[0]?.span.end.offset, text).toBe(end);
    }
  });

  it("applies maxScalar to whole input as to a stream", () => {
    expect(parse('123456789012\n{"a":2}', { maxScalar: 8 })).toMatchObject({
      value: { a: 2 },
      limited: [{ kind: "scalar-cut" }],
    });
    expect(parse("12345678  ", { maxScalar: 8 })).toMatchObject({ value: 12345678 });
    expect(parse("123456789", { maxScalar: 8, failFast: true })).toMatchObject({
      failure: { kind: "limit-reached", resource: "scalar" },
    });
  });
});
