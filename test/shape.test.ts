// SPDX-License-Identifier: Apache-2.0

/**
 * The shape pass answers without building the value, so these check what only a run shows: counts
 * and ranges over every value, one answer for text and bytes, the bound counting what it leaves out,
 * damaged input summarised as far as it reads, and merge and schema export agreeing with one pass.
 */
import { describe, expect, it } from "vitest";
import type { AzaJsonParserOptions, AzaJsonShape } from "../src/index";
import {
  ANY_DEPTH,
  diagnostics,
  isExactNumber,
  select,
  mergeShapes,
  parseMany,
  parseStream,
  shape,
  shapeAccumulator,
  shapeToJsonSchema,
} from "../src/index";
import { differentialInputs, slices } from "./corpus-population";

const encode = (text: string) => new TextEncoder().encode(text);

describe("shape", () => {
  it("summarises every path with its types, counts and length ranges", () => {
    const { shape: s, values, omitted, complete } = shape('{"a":1,"b":[1,"xy",[]],"c":{"d":null}}');
    expect([values, omitted, complete]).toEqual([1, 0, true]);
    expect(s.keys?.b).toEqual({
      count: 1,
      types: { array: 1 },
      arrayLength: { min: 3, max: 3 },
      items: {
        count: 3,
        types: { number: 1, string: 1, array: 1 },
        stringLength: { min: 2, max: 2 },
        arrayLength: { min: 0, max: 0 },
      },
    });
    expect(s.keys?.c?.keys?.d).toEqual({ count: 1, types: { null: 1 } });
  });

  it("folds every record of JSONL into one shape", () => {
    const { shape: s, values } = shape('{"a":1}\n{"a":"xy","e":true}\n');
    expect(values).toBe(2);
    expect(s.keys?.a).toEqual({
      count: 2,
      types: { number: 1, string: 1 },
      stringLength: { min: 2, max: 2 },
    });
    expect(s.keys?.e?.count).toBe(1);
  });

  it("gives text and bytes the same answer", () => {
    const text = '{"ключ":"значение","n":[1,2]}';
    expect(shape(encode(text))).toEqual(shape(text));
  });

  it("summarises damaged input as far as it reads and says it is incomplete", () => {
    const { shape: s, complete } = shape('Reply: {"a":"hel');
    expect(complete).toBe(false);
    expect(s.keys?.a?.types).toEqual({ string: 1 });
  });

  it("reports input without JSON as no values, nothing cut", () => {
    for (const input of ["", "no json here"])
      expect(shape(input)).toEqual({
        shape: { count: 0, types: {} },
        values: 0,
        omitted: 0,
        complete: true,
      });
  });

  it("counts each value left out by the bound once, with everything inside it", () => {
    const { shape: s, omitted } = shape('{"a":1,"b":2,"c":{"d":3}}', { maxPaths: 2 });
    expect(Object.keys(s.keys ?? {})).toEqual(["a"]);
    expect(omitted).toBe(2);
  });

  it("keeps a recovered __proto__ key as data", () => {
    const { shape: s } = shape('{"__proto__":{"x":1}}');
    expect(Object.getPrototypeOf(s.keys)).toBe(null);
    expect(Object.keys(s.keys ?? {})).toEqual(["__proto__"]);
  });

  it("walks deep input without the host stack", () => {
    const deep = '{"k":'.repeat(50_000) + "1";
    const summary = shape(deep, { maxPaths: null, maxDepth: null });
    expect(() => shapeToJsonSchema(summary.shape)).not.toThrow();
    expect(() => mergeShapes([summary, summary])).not.toThrow();
  });
});

describe("damage", () => {
  it("is absent unless diagnostics are requested", () => {
    expect(shape("{'a':1,}").damage).toBeUndefined();
  });

  it("sums repairs over records and keeps the worst record's confidence", () => {
    expect(shape('{"a":1}\n{"a":2}', { diagnostics }).damage).toEqual({
      counts: { repairs: 0, errors: 0 },
      confidence: 1,
    });
    const damaged = shape('{"a":1}\n{a: tru}', { diagnostics }).damage;
    const alone = shape("{a: tru}", { diagnostics }).damage;
    expect(damaged).toEqual(alone);
    expect(alone?.confidence).toBeLessThan(1);
  });
});

describe("shapeAccumulator", () => {
  // A stream summarised as it arrives must equal one call over the whole text (HLD: same answer on
  // every route), at every chunk split, since the stream holds a root until its next character.
  it("summarises parseStream items exactly as shape summarises the whole text, at every split", async () => {
    const inputs = [
      '{"a":1,"b":[1,"xy"]}\n{"a":"z"}\n',
      "1,2,]",
      '{"k":1,"k":"v"}',
      '{"a":{"b":"cut',
    ];
    // One stream per split; the streams are independent, so they run together.
    const streamed = async (chunks: readonly string[]) => {
      const summary = shapeAccumulator();
      for await (const item of parseStream(chunks)) if ("ok" in item) summary.add(item);
      return summary.summary();
    };
    const cases = inputs.flatMap((text) =>
      Array.from({ length: text.length + 1 }, (_, at) => ({ text, at })),
    );
    const results = await Promise.all(
      cases.map(({ text, at }) => streamed([text.slice(0, at), text.slice(at)])),
    );
    for (const [i, { text, at }] of cases.entries())
      expect(results[i], `${text} @${at}`).toEqual(shape(text));
  });

  it("counts recovery only for values it summarised", () => {
    const summary = shapeAccumulator();
    summary.add({
      ok: false,
      failure: { kind: "policy-refused" },
      diagnostics: { counts: { repairs: 3, errors: 1 }, confidence: 0.2 },
    });
    expect(summary.summary()).toEqual({
      shape: { count: 0, types: {} },
      values: 0,
      omitted: 0,
      complete: false,
    });
  });
});

describe("mergeShapes", () => {
  it("equals one pass over every part", () => {
    const whole = shape('{"a":1}\n{"a":"xy","e":true}');
    const merged = mergeShapes([shape('{"a":1}'), shape('{"a":"xy","e":true}')]);
    expect(merged).toEqual(whole);
  });

  it("keeps completeness and damage: repairs add up, confidence keeps the lowest", () => {
    const whole = shape('{"a":1}\n{a: tru}\n{"a":"x', { diagnostics });
    const parts = ['{"a":1}', "{a: tru}", '{"a":"x'].map((t) => shape(t, { diagnostics }));
    expect(mergeShapes(parts)).toEqual(whole);
    expect(whole.complete).toBe(false);
  });

  it("bounds the result and counts what it leaves out", () => {
    const merged = mergeShapes([shape('{"a":1}'), shape('{"b":1,"c":2}')], {
      maxPaths: 2,
    });
    expect(Object.keys(merged.shape.keys ?? {})).toHaveLength(1);
    expect(merged.omitted).toBe(2);
  });
});

describe("shapeToJsonSchema", () => {
  it("lists every type seen and requires only keys present in every object", () => {
    expect(shapeToJsonSchema(shape('{"a":1}\n{"a":"x","e":true}').shape)).toEqual({
      type: "object",
      properties: { a: { type: ["string", "number"] }, e: { type: "boolean" } },
      required: ["a"],
    });
  });
});

/**
 * The summary of a value built and walked: what `shape` must equal without building it. The truth
 * is what `parseMany` hands the caller, a failure's recovered value included, never what the other
 * package or the corpus recording says: both share the fold, so they agree on its defects too.
 */
const walked = (input: string, options: AzaJsonParserOptions): AzaJsonShape => {
  const root: AzaJsonShape = { count: 0, types: {} };
  const work: [AzaJsonShape, unknown][] = [];
  for (const item of parseMany(input, options)) {
    if (item.ok) work.push([root, item.value]);
    else if ("recovered" in item.failure && item.failure.recovered !== undefined)
      work.push([root, item.failure.recovered.value]);
  }
  const range = (r: { min: number; max: number } | undefined, n: number) =>
    r === undefined ? { min: n, max: n } : { min: Math.min(r.min, n), max: Math.max(r.max, n) };
  for (let next = work.pop(); next !== undefined; next = work.pop()) {
    const [at, v] = next;
    at.count++;
    const type =
      typeof v === "string"
        ? "string"
        : typeof v === "boolean"
          ? "boolean"
          : v === null
            ? "null"
            : v === undefined
              ? "undefined"
              : typeof v === "number" || typeof v === "bigint" || isExactNumber(v)
                ? "number"
                : Array.isArray(v)
                  ? "array"
                  : "object";
    at.types[type] = (at.types[type] ?? 0) + 1;
    if (typeof v === "string") at.stringLength = range(at.stringLength, v.length);
    else if (Array.isArray(v)) {
      at.arrayLength = range(at.arrayLength, v.length);
      for (const item of v as unknown[]) work.push([(at.items ??= { count: 0, types: {} }), item]);
    } else if (type === "object")
      for (const key of Object.keys(v as object)) {
        const keys = (at.keys ??= Object.create(null) as Record<string, AzaJsonShape>);
        work.push([(keys[key] ??= { count: 0, types: {} }), (v as Record<string, unknown>)[key]]);
      }
  }
  return root;
};

describe("shape equals the summary of what parseMany delivers", () => {
  const policies: [string, AzaJsonParserOptions][] = [
    ["default", {}],
    ["reject", { onDangerousKey: "reject" }],
    ["drop", { onDangerousKey: "drop" }],
    // Root filters and selection change what parseMany delivers, so the summary must follow them.
    ["objectOnly", { objectOnly: true }],
    ["select", { select: select([[ANY_DEPTH, "name"]]) }],
  ];
  for (const [name, options] of policies)
    it.each(slices(differentialInputs()).map((s) => [s.range, s.items] as const))(
      `${name} %s`,
      (_range, items) => {
        for (const { text, origin } of items)
          expect(shape(text, { ...options, maxPaths: null }).shape, origin).toEqual(
            walked(text, options),
          );
      },
    );
});
