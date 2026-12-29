// SPDX-License-Identifier: Apache-2.0

import { describe, expect, it } from "vitest";
import { createStreamParser, decodedFragments, ownedView, select, skip } from "../src/index";
import type { AzaJsonStreamItem, AzaJsonStreamParserOptions } from "../src/index";

// Drain every chunk so only the unfinished root, not unread results, owns the budget.
const consume = (text: string, options: AzaJsonStreamParserOptions, split: boolean) => {
  const stream = createStreamParser(options);
  const items: AzaJsonStreamItem[] = [];
  try {
    for (const chunk of split ? text : [text]) {
      for (const item of stream.feed(chunk)) {
        items.push(item);
        if ("ok" in item && !item.ok) return items;
      }
    }
    for (const item of stream.end()) items.push(item);
    return items;
  } finally {
    stream.close();
  }
};

it.each([`true${" ".repeat(40)}`, `tru${" ".repeat(40)}e`])(
  "preserves bounded word recovery at every split: %s",
  (token) => {
    const source = `{"a":${token},"ok":1}\n{"a":2}\n`;
    const options = { maxRetained: 8, view: ownedView };
    const values = (items: AzaJsonStreamItem[]) =>
      items.map((item) => {
        if (!("ok" in item) || !item.ok) return item;
        return {
          value: item.value,
          complete: "complete" in item ? item.complete : undefined,
          limited:
            "limited" in item ? item.limited?.map(({ kind, path }) => ({ kind, path })) : undefined,
        };
      });
    const expected = values(consume(source, options, false));
    for (let split = 0; split <= source.length; split++) {
      const parser = createStreamParser(options);
      try {
        const items = [
          ...parser.feed(source.slice(0, split)),
          ...parser.feed(source.slice(split)),
          ...parser.end(),
        ];
        expect(values(items)).toEqual(expected);
      } finally {
        parser.close();
      }
    }
  },
);

it("keeps the unfinished scalar bound after root source release", () => {
  expect(
    consume(`1.${"0".repeat(40)}\n{"next":1}\n`, { maxRetained: 8, maxScalar: 16 }, true),
  ).toMatchObject([{ ok: true, value: { next: 1 }, limited: [{ kind: "scalar-cut", path: [] }] }]);
});

it.each(["1." + "0".repeat(40), "-1." + "0".repeat(40), "0x" + "0".repeat(40) + "1"])(
  "preserves bounded root values and later records at every split: %s",
  (token) => {
    const source = `${token}\n{"next":1}\n`;
    const expected = [
      { ok: true, value: token.startsWith("-") ? -1 : 1, complete: true },
      { ok: true, value: { next: 1 }, complete: true },
    ];
    for (let split = 0; split <= source.length; split++) {
      const parser = createStreamParser({ maxRetained: 8 });
      try {
        expect([
          ...parser.feed(source.slice(0, split)),
          ...parser.feed(source.slice(split)),
          ...parser.end(),
        ]).toEqual(expected);
      } finally {
        parser.close();
      }
    }
  },
);

describe.each([false, true])("retained ownership with split input %s", (split) => {
  it("drops an exact root whose output expands past fitting source storage", () => {
    expect(
      consume(
        `0x${"f".repeat(15)}\n{"next":true}\n`,
        { maxRetained: 17, exactNumbers: true },
        split,
      ),
    ).toMatchObject([
      { ok: true, value: { next: true }, limited: [{ kind: "retained-cut", path: [] }] },
    ]);
  });

  it.each(["true", "NaN", "Infinity", "-Infinity", "undefined"])(
    "keeps literal root evidence beyond a small source bound: %s",
    (token) => {
      const value = token === "true" ? true : token === "undefined" ? undefined : Number(token);
      expect(consume(`${token}\n{}\n`, { maxRetained: 2 }, split)).toEqual([
        { ok: true, value, complete: true },
        { ok: true, value: {}, complete: true },
      ]);
    },
  );

  it.each(["1." + "0".repeat(40), "0x" + "0".repeat(40) + "1"])(
    "recovers a small root magnitude after oversized source: %s",
    (token) => {
      expect(consume(`${token}\n{"next":1}\n`, { maxRetained: 8 }, split)).toEqual([
        { ok: true, value: 1, complete: true },
        { ok: true, value: { next: 1 }, complete: true },
      ]);
    },
  );

  it.each(['"' + "a".repeat(40) + '"', "1".repeat(40)])(
    "drops an unavailable root and recovers the next record: %s",
    (token) => {
      expect(consume(`${token}\n{"next":1}\n`, { maxRetained: 8 }, split)).toMatchObject([
        { ok: true, value: { next: 1 }, limited: [{ kind: "retained-cut", path: [] }] },
      ]);
    },
  );

  it("does not use discarded numeric source as proof that prose is data", () => {
    expect(
      consume(`1.${"0".repeat(40)} people\n{"next":1}\n`, { maxRetained: 8 }, split),
    ).toMatchObject([{ ok: true, value: { next: 1 } }]);
  });

  it.each(["0x", "0b", "0o"])(
    "recovers radix magnitude after oversized leading zeros: %s",
    (prefix) => {
      const source = `{"a":${prefix}${"0".repeat(40)}1,"ok":true}\n{"next":1}\n`;
      expect(consume(source, { maxRetained: 8 }, split)).toEqual([
        { ok: true, value: { a: 1, ok: true }, complete: true },
        { ok: true, value: { next: 1 }, complete: true },
      ]);
    },
  );

  it("preserves an exact binary64 power after radix spelling is released", () => {
    expect(consume(`{"a":0b1${"0".repeat(100)},"ok":true}\n`, { maxRetained: 8 }, split)).toEqual([
      { ok: true, value: { a: 2 ** 100, ok: true }, complete: true },
    ]);
  });

  it.each([
    ["maximum finite", `0b${"1".repeat(53)}${"0".repeat(971)}`, Number.MAX_VALUE],
    ["octal power", `0o2${"0".repeat(33)}`, 2 ** 100],
    ["hexadecimal power", `0x1${"0".repeat(25)}`, 2 ** 100],
    ["negative zero", `-0x${"0".repeat(40)}`, -0],
  ] as const)("keeps exact radix integer boundaries: %s", (_label, token, value) => {
    expect(consume(`{"a":${token},"ok":true}\n`, { maxRetained: 8 }, split)).toEqual([
      { ok: true, value: { a: value, ok: true }, complete: true },
    ]);
  });

  it.each([77n, 78n, 79n, 80n])(
    "packs radix spelling when exact decimal output fits: %s",
    (bits) => {
      const magnitude = (1n << bits) + 1n;
      for (const [prefix, radix] of [
        ["0b", 2],
        ["0o", 8],
        ["0x", 16],
      ] as const) {
        const source = `{"a":${prefix}${"0".repeat(40)}${magnitude.toString(radix)}}\n`;
        expect(consume(source, { maxRetained: 32, exactNumbers: true }, split)).toMatchObject([
          { ok: true, value: { a: { text: String(magnitude) } }, complete: true },
        ]);
      }
    },
  );

  it("drops unavailable exact radix content and preserves later records", () => {
    const source = `{"a":0b1${"0".repeat(100)}1,"ok":true}\n{"next":1}\n`;
    expect(consume(source, { maxRetained: 8 }, split)).toMatchObject([
      { ok: true, value: { ok: true }, limited: [{ kind: "retained-cut", path: ["a"] }] },
      { ok: true, value: { next: 1 } },
    ]);
  });

  // A literal the end cut short (`tru`) is delivered as the literal it spells, unfinished; its
  // spelling never leaves as string fragments, which would invent a type the source did not write.
  it("does not publish an unfinished literal as decoded string fragments", () => {
    const scalars = consume(
      '{"a":tru',
      { maxRetained: 2, select: select([["a"]], { fragments: decodedFragments }) },
      split,
    ).flatMap((item) =>
      "ok" in item &&
      item.ok &&
      item.value !== null &&
      typeof item.value === "object" &&
      "scalar" in item.value
        ? [item.value.scalar]
        : [],
    );
    expect(scalars).toEqual(["literal"]);
  });

  it("delivers long unquoted text before applying the literal source bound", () => {
    const text = "word".repeat(20);
    const items = consume(
      `{"a":${text}}`,
      { maxRetained: 8, select: select([["a"]], { fragments: decodedFragments }) },
      split,
    );
    const data = items.flatMap((item) => {
      if (!("ok" in item) || !item.ok) return [];
      const value = item.value;
      return value !== null &&
        typeof value === "object" &&
        "kind" in value &&
        value.kind === "data" &&
        "text" in value &&
        typeof value.text === "string"
        ? [value.text]
        : [];
    });
    expect(data.join("")).toBe(text);
  });

  it.each([
    ["true", true],
    ["false", false],
    ["null", null],
    ["TRUE", true],
    ["None", null],
    ["undefined", undefined],
    ["NaN", Number.NaN],
    ["Infinity", Infinity],
    ["-Infinity", -Infinity],
  ] as const)("keeps a literal and later records after trailing layout: %s", (spelling, value) => {
    const text = `{"a":${spelling}${" ".repeat(40)},"ok":1}\n{"next":2}\n`;
    expect(consume(text, { maxRetained: 8 }, split)).toEqual([
      { ok: true, value: { a: value, ok: 1 }, complete: true },
      { ok: true, value: { next: 2 }, complete: true },
    ]);
  });

  it("drops a former literal when discarded layout becomes interior prose", () => {
    const text = `{"a":true${" ".repeat(40)}story,"ok":1}\n{"next":2}\n`;
    expect(consume(text, { maxRetained: 8 }, split)).toMatchObject([
      { ok: true, value: { ok: 1 }, limited: [{ kind: "retained-cut", path: ["a"] }] },
      { ok: true, value: { next: 2 } },
    ]);
  });

  it.each([
    [`1.${"0".repeat(40)}`, ["1", "2"]],
    ["123456789012345678901234567890", ["2"]],
    [`1.${"0".repeat(40)}suffix`, ["2"]],
  ] as const)(
    "continues decoded fragments after bounded numeric source %s",
    (spelling, expected) => {
      const items = consume(
        `{"a":${spelling}}\n{"a":2}\n`,
        { maxRetained: 8, select: select([["a"]], { fragments: decodedFragments }) },
        split,
      );
      expect(items).toMatchObject(
        expected.flatMap((text) => [
          { ok: true, value: { kind: "start", scalar: "number" } },
          { ok: true, value: { kind: "data", text } },
          { ok: true, value: { kind: "end", complete: true } },
        ]),
      );
    },
  );

  it("does not publish a discarded selected string as empty", () => {
    const items = consume(
      `{"big":"${"x".repeat(40)}","ok":true}\n{"next":1}\n`,
      { maxRetained: 8, select: select([["big"], ["ok"], ["next"]]) },
      split,
    );
    expect(items).toMatchObject([
      { ok: true, value: { value: true, path: ["ok"], valueIndex: 0 } },
      { ok: true, value: { value: 1, path: ["next"], valueIndex: 1 } },
    ]);
  });

  it("keeps bounded numeric selection and later matches", () => {
    const items = consume(
      `{"big":1.${"0".repeat(40)},"ok":true}\n{"next":1}\n`,
      { maxRetained: 8, select: select([["big"], ["ok"], ["next"]]) },
      split,
    );
    expect(items).toMatchObject([
      { ok: true, value: { value: 1, path: ["big"], valueIndex: 0 } },
      { ok: true, value: { value: true, path: ["ok"], valueIndex: 0 } },
      { ok: true, value: { value: 1, path: ["next"], valueIndex: 1 } },
    ]);
  });

  it.each([
    [`1.${"0".repeat(40)}`, 1],
    [`0.${"0".repeat(40)}`, 0],
    [`-0.${"0".repeat(40)}`, -0],
    ["1267650600228229401496703205376", 2 ** 100],
  ] as const)("recovers a small numeric value from long source %s", (spelling, expected) => {
    const items = consume(
      `{"big":${spelling},"ok":true}\n{"next":1}\n`,
      {
        maxRetained: 8,
        maxBuffer: 1024,
        failFast: false,
      },
      split,
    );
    expect(items.map((item) => ("ok" in item && item.ok ? item.value : item))).toEqual([
      { big: expected, ok: true },
      { next: 1 },
    ]);
    for (const item of items)
      if ("ok" in item && item.ok && "complete" in item) expect(item.limited).toBeUndefined();
  });

  it("rounds decimal tails on both sides of a binary midpoint", () => {
    const scale = 1000;
    const midpoint = (2n ** 53n + 1n) * 5n ** 53n * 10n ** BigInt(scale - 53);
    for (const perturbation of [-1n, 0n, 1n]) {
      const digits = String(midpoint + perturbation);
      const spelling = `${digits.charAt(0)}.${digits.slice(1)}`;
      const items = consume(
        `{"big":${spelling},"ok":true}\n{"next":1}\n`,
        {
          maxRetained: 8,
          maxBuffer: 1024,
        },
        split,
      );
      expect(items.map((item) => ("ok" in item && item.ok ? item.value : item))).toEqual([
        { big: Number(spelling), ok: true },
        { next: 1 },
      ]);
    }
  });

  it("preserves subnormal rounding without publishing underflow as zero", () => {
    const scale = 1500;
    const midpoint = 5n ** 1075n * 10n ** BigInt(scale - 1075);
    for (const perturbation of [-1n, 0n, 1n]) {
      const spelling = `0.${String(midpoint + perturbation).padStart(scale, "0")}`;
      const items = consume(
        `{"big":${spelling},"ok":true}\n{"next":1}\n`,
        {
          maxRetained: 8,
          maxBuffer: 1024,
        },
        split,
      );
      expect(items.map((item) => ("ok" in item && item.ok ? item.value : item))).toEqual([
        perturbation > 0n ? { big: Number.MIN_VALUE, ok: true } : { ok: true },
        { next: 1 },
      ]);
    }
  });

  it.each([
    "123456789012345678901234567890",
    "1.0000000000000000000000suffix",
    "1e-99999999999999999",
  ])("drops unavailable numeric source without losing later records: %s", (spelling) => {
    const items = consume(
      `{"big":${spelling},"ok":true}\n{"next":1}\n`,
      {
        maxRetained: 8,
        maxBuffer: 1024,
      },
      split,
    );
    expect(items.map((item) => ("ok" in item && item.ok ? item.value : item))).toEqual([
      { ok: true },
      { next: 1 },
    ]);
  });

  it("identifies discarded pending source without fabricating a value", () => {
    const stream = createStreamParser({ view: ownedView, maxRetained: 8, failFast: false });
    try {
      for (const chunk of split ? '{"big":abcdefghijklmnop' : ['{"big":abcdefghijklmnop'])
        expect([...stream.feed(chunk)]).toEqual([]);
      const snapshot = stream.snapshot();
      if (!snapshot.ok || snapshot.value === undefined) throw new Error("missing open root");
      expect(snapshot.value.value).toEqual({});
      expect(snapshot.value.complete).toBe(false);
      expect(snapshot.value.cut).toEqual({ kind: "discarded", path: ["big"] });
      expect(snapshot.value.limited).toEqual([
        {
          kind: "retained-cut",
          path: ["big"],
          at: split
            ? { chunk: 7, offset: 0, unit: "utf16" }
            : { chunk: 0, offset: 7, unit: "utf16" },
        },
      ]);
      const items = [...stream.feed(',"ok":true}\n{"next":1}\n'), ...stream.end()];
      expect(
        items.map((item) =>
          "ok" in item && item.ok ? { value: item.value, complete: item.complete } : item,
        ),
      ).toEqual([
        { value: { ok: true }, complete: true },
        { value: { next: 1 }, complete: true },
      ]);
    } finally {
      stream.close();
    }
  });

  it.each(["abcdefghijklmnop", "1.0000000000000000000000000e"])(
    "keeps discarded source explicit when input ends inside the token: %s",
    (spelling) => {
      const items = consume(`{"big":${spelling}`, { maxRetained: 8 }, split);
      expect(items).toHaveLength(1);
      const item = items[0];
      if (item === undefined || !("ok" in item) || !item.ok || !("complete" in item))
        throw new Error("missing recovery");
      expect(item.value).toEqual({});
      expect(item.complete).toBe(false);
      expect(item.cut).toEqual({ kind: "discarded", path: ["big"] });
      expect(item.limited?.map(({ kind, path }) => ({ kind, path }))).toEqual([
        { kind: "retained-cut", path: ["big"] },
      ]);
    },
  );

  it("preserves unquoted-word refusal after discarding oversized spelling", () => {
    const items = consume(
      '{"big":abcdefghijklmnop,"ok":true}\n',
      {
        maxRetained: 8,
        maxBuffer: 1024,
        failFast: false,
        recover: { "unquoted-string": false },
      },
      split,
    );
    expect(items).toMatchObject([
      {
        ok: false,
        failure: {
          kind: "policy-refused",
          issue: { refused: "unquoted-string", path: ["big"] },
          recovered: { value: { ok: true }, complete: true },
        },
      },
    ]);
  });

  it.each(["abcdefghijklmnop"])(
    "keeps later fields and records after an oversized bare token %s",
    (token) => {
      const items = consume(
        `{"big":${token},"ok":true}\n{"next":1}\n`,
        { maxRetained: 8, maxBuffer: 1024, failFast: false },
        split,
      );
      expect(items).toHaveLength(2);
      expect(items[0]).toMatchObject({
        ok: true,
        value: { ok: true },
        complete: true,
        limited: [{ kind: "retained-cut", path: ["big"] }],
      });
      expect(items[1]).toEqual({ ok: true, value: { next: 1 }, complete: true });
    },
  );

  it.each([
    ['"a":1', { a: 1 }],
    ['"a":{"b":[1,2]}', { a: { b: [1, 2] } }],
  ] as const)("releases the previous member in %s", (member, value) => {
    const text = `{${Array.from({ length: 20 }, () => member).join(",")}}`;
    expect(consume(text, { maxRetained: 16 }, split)).toEqual([
      { ok: true, value, complete: true },
    ]);
  });

  it("releases final matches when a duplicate ancestor replaces them", () => {
    const text = `{${Array.from({ length: 20 }, () => '"a":{"b":[1,2]}').join(",")}}`;
    expect(consume(text, { maxRetained: 16, select: select([["a", "b"]]) }, split)).toMatchObject([
      {
        ok: true,
        value: { path: ["a", "b"], value: [1, 2] },
      },
    ]);
  });

  it("releases skipped member keys", () => {
    const text = `{${Array.from({ length: 20 }, () => '"skip":1').join(",")},"ok":2}`;
    expect(consume(text, { maxRetained: 16, skip: skip([["skip"]]) }, split)).toEqual([
      { ok: true, value: { ok: 2 }, complete: true },
    ]);
  });

  it("releases dangling keys when their containers close", () => {
    const items = consume('{"a":{"discard":},"b":[1,2,3,4,5,6,7,8,9]}', { maxRetained: 16 }, split);
    expect(items).toEqual([
      { ok: true, value: { a: {}, b: [1, 2, 3, 4, 5, 6, 7, 8, 9] }, complete: true },
    ]);
  });

  it("releases discarded keys when their replacements arrive", () => {
    // The budget holds both the old reporting context and the incoming key, but not their history.
    expect(
      consume('{"a":1,"discard","discard","discard","b":2}', { maxRetained: 24 }, split),
    ).toEqual([{ ok: true, value: { a: 1, b: 2 }, complete: true }]);
  });

  it.each(['"__proto__":1', '"__proto__":{"a":[1,2]}'])(
    "releases dropped members in %s",
    (member) => {
      const text = `{${Array.from({ length: 20 }, () => member).join(",")},"ok":2}`;
      expect(consume(text, { maxRetained: 16, onDangerousKey: "drop" }, split)).toEqual([
        { ok: true, value: { ok: 2 }, complete: true },
      ]);
    },
  );

  it("keeps live content charged after overlapping selected matches are replaced", () => {
    const repeated = Array.from({ length: 20 }, () => '"a":{"b":[1,2]}').join(",");
    const text = `{${repeated},"a":{"b":[1,2,3,4,5,6,7,8,9,10,11,12,13,14,15,16]}}`;
    const items = consume(
      text,
      { failFast: true, maxRetained: 16, select: select([["a"], ["a", "b"]]) },
      split,
    );
    expect(items).toMatchObject([
      {
        ok: false,
        failure: { kind: "limit-reached", resource: "retained" },
      },
    ]);
    const failure = items[0];
    if (failure === undefined || !("ok" in failure) || failure.ok) throw new Error("missing limit");
    // The oversized final member must be the cause; old history must not stop earlier input.
    if (failure.failure.kind !== "limit-reached") throw new Error("wrong failure");
    const at = failure.failure.at;
    expect(at === undefined ? -1 : split ? at.chunk : at.offset).toBeGreaterThan(repeated.length);
  });

  it("counts both the old value and an unfinished replacement", () => {
    const items = consume(
      '{"a":"12345678","a":"12345678"}',
      { failFast: true, maxRetained: 16 },
      split,
    );
    expect(items).toMatchObject([
      {
        ok: false,
        failure: { kind: "limit-reached", resource: "retained" },
      },
    ]);
  });

  it.each([false, skip([["a", "__proto__"]])] as const)(
    "releases a refused object's contents even when its dangerous key is skipped: %s",
    (skipping) => {
      const text = '{"a":{"b":[1,2,3,4,5],"__proto__":0},"c":[1,2,3,4,5]}';
      const items = consume(
        text,
        { maxRetained: 24, onDangerousKey: "reject", skip: skipping },
        split,
      );
      expect(items).toMatchObject([
        {
          ok: false,
          failure: {
            kind: "policy-refused",
            recovered: { value: { a: {}, c: [1, 2, 3, 4, 5] } },
          },
        },
      ]);
    },
  );
});
