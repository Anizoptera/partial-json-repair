// SPDX-License-Identifier: Apache-2.0

import { expect, test } from "vitest";
import {
  createStreamParser,
  decodeUpdates,
  encodeUpdates,
  isExactNumber,
  liveView,
  normalize,
  json,
  ownedView,
  parse,
  parseStream,
  NETWORK_PREVIEW,
} from "../src/index";
import type { AzaJsonNormalizationRule } from "../src/index";
import { cooperative, parseAsync } from "../src/async";

const rule: AzaJsonNormalizationRule = {
  kind: "object",
  from: [["payload"], []],
  fields: {
    title: { kind: "value", from: [["title"], ["heading"]] },
    enabled: { kind: "value" },
    count: { kind: "value" },
    empty: { kind: "value" },
    nil: { kind: "value" },
    rows: {
      kind: "array",
      from: [["rows"], ["entries"]],
      items: {
        kind: "object",
        fields: { text: { kind: "value", from: [["text"], ["body"]] }, score: { kind: "value" } },
      },
    },
  },
};

test("nested items read shared root metadata with explicit source priority", () => {
  const mapping: AzaJsonNormalizationRule = {
    from: "payload",
    fields: {
      rows: {
        items: {
          fields: {
            text: {},
            locale: { from: ["locale", { root: "locale" }] },
            origin: { from: { root: ["metadata", "origin"] } },
          },
        },
      },
    },
  };
  const source = {
    locale: "shared",
    metadata: { origin: false },
    payload: {
      rows: [{ text: "first", locale: "" }, { text: "second" }],
    },
  };
  const output = normalize(mapping, { value: source });
  expect(output.value).toEqual({
    rows: [
      { text: "first", locale: "", origin: false },
      { text: "second", locale: "shared", origin: false },
    ],
  });
  expect(output.changes).toContainEqual({
    kind: "select",
    path: ["rows", 1, "locale"],
    sources: [["locale"]],
  });
});

test("root metadata carries growing completion through wrappers and later conversion", () => {
  const mapping: AzaJsonNormalizationRule = {
    from: "payload",
    fields: { score: { from: { root: "score" } } },
  };
  const reading = parse('{"payload":{},"score":"12');
  if (!reading.ok) throw new Error("fixture must recover");
  const first = normalize(mapping, reading);
  expect(first.value).toEqual({ score: "12" });
  expect(normalize({ fields: { score: { convert: "number" } } }, first).value).toEqual({});
  expect(normalize(mapping, { value: { payload: {}, score: 0 } }).value).toEqual({ score: 0 });
});

test("one reused item rule maps lists or singletons without inventing missing fields", () => {
  const item: AzaJsonNormalizationRule = { fields: { text: { from: [[]] } } };
  const mapping: AzaJsonNormalizationRule = {
    fields: {
      rows: { from: "rows", first: [{ items: item }, { collect: [item] }] },
    },
  };
  for (const value of [0, false, "", null]) {
    expect(normalize(mapping, { value: { rows: value } }).value).toEqual({
      rows: [{ text: value }],
    });
    expect(normalize(mapping, { value: { rows: [value] } }).value).toEqual({
      rows: [{ text: value }],
    });
  }
  expect(normalize(mapping, { value: {} }).value).toEqual({});
});

test("literal splitting preserves data and unfinished segments through item conversion", () => {
  const split: AzaJsonNormalizationRule = { convert: { kind: "split", separator: [",", ";"] } };
  expect(normalize(split, { value: "a, b;;" }).value).toEqual(["a", " b", "", ""]);
  expect(
    normalize({ convert: { kind: "split", separator: ".*" } }, { value: "a.*b" }).value,
  ).toEqual(["a", "b"]);
  expect(normalize({ convert: { kind: "split", separator: [] } }, { value: "a,b" }).value).toEqual([
    "a,b",
  ]);
  expect(normalize({ convert: { kind: "split", separator: "" } }, { value: "ab" }).value).toEqual([
    "a",
    "b",
  ]);
  const reading = parse('"1,2;3');
  if (!reading.ok) throw new Error("fixture must recover");
  const first = normalize(split, reading);
  expect(first.value).toEqual(["1", "2", "3"]);
  expect(normalize({ items: { convert: "number" } }, first).value).toEqual([1, 2]);
  const closed = parse('"1,2;3"');
  if (!closed.ok) throw new Error("fixture must recover");
  expect(normalize({ items: { convert: "number" } }, normalize(split, closed)).value).toEqual([
    1, 2, 3,
  ]);
  const ambiguous = parse('"1a:');
  if (!ambiguous.ok) throw new Error("fixture must recover");
  const alternatives = normalize(
    { convert: { kind: "split", separator: ["a:b", ":", "a"] } },
    ambiguous,
  );
  expect(alternatives.value).toEqual(["1", "", ""]);
  expect(normalize({ items: { convert: "number" } }, alternatives).value).toEqual([]);
  const joined = parse('["1,","2');
  if (!joined.ok) throw new Error("fixture must recover");
  const splitJoin = normalize(
    {
      convert: [
        { kind: "join", separator: "" },
        { kind: "split", separator: "," },
      ],
    },
    joined,
  );
  expect(splitJoin.value).toEqual(["1", "2"]);
  expect(normalize({ items: { convert: "number" } }, splitJoin).value).toEqual([]);
  expect(normalize(split, { value: false }).value).toBe(false);
});

test("numeric eligibility selects a scale without fabricating clamped endpoints", () => {
  const fraction: AzaJsonNormalizationRule = {
    convert: [
      "number",
      { kind: "within", min: 0, max: 1 },
      { kind: "scale", from: [0, 1], to: [0, 100] },
    ],
  };
  const points: AzaJsonNormalizationRule = {
    convert: [
      "number",
      { kind: "within", min: 0, max: 10 },
      { kind: "scale", from: [0, 10], to: [0, 100] },
    ],
  };
  const mapping: AzaJsonNormalizationRule = { first: [fraction, points] };
  expect(normalize(mapping, { value: "0.5" }).value).toBe(50);
  expect(normalize(mapping, { value: "5" }).value).toBe(50);
  expect(normalize(mapping, { value: 0 }).value).toBe(0);
  const rejected = normalize(mapping, { value: "15" });
  expect(rejected.value).toBe("15");
  expect(rejected.changes).toContainEqual({
    kind: "conversion-failed",
    reason: "out-of-range",
    path: [],
    sources: [[]],
  });
  const gathered = normalize(
    {
      collect: [
        { from: "fraction", ...fraction },
        { from: "points", ...points },
      ],
      convert: "mean",
    },
    { value: { fraction: 2, points: 5 } },
  );
  expect(gathered.value).toBe(50);
  const growing = parse('"0.5');
  if (!growing.ok) throw new Error("fixture must recover");
  expect(normalize(mapping, growing).present).toBe(false);
});

test("record entries retain values, completion and exact text through formatting", () => {
  const source = parse('{"count":0,"enabled":false,"note":"grow');
  if (!source.ok) throw new Error("fixture must recover");
  const pairs = normalize({ convert: "entries" }, source);
  expect(pairs.value).toEqual([
    ["count", 0],
    ["enabled", false],
    ["note", "grow"],
  ]);
  const format: AzaJsonNormalizationRule = {
    items: {
      collect: [{ from: [[0]] }, { from: [[1]], convert: "string" }],
      convert: { kind: "join", separator: ": " },
    },
  };
  const labels = normalize(format, pairs);
  expect(labels.value).toEqual(["count: 0", "enabled: false", "note: grow"]);
  expect(labels.pending).toContainEqual({ path: [2], state: "open" });
  const partialNumber = parse('{"count":12');
  if (!partialNumber.ok) throw new Error("fixture must recover");
  const unfinished = normalize(
    { items: { fields: { key: { from: [[0]] }, value: { from: [[1]] } } } },
    normalize({ convert: "entries" }, partialNumber),
  );
  expect(unfinished.value).toEqual([{ key: "count" }]);
  const exact = parse("9007199254740993");
  if (!exact.ok) throw new Error("fixture must recover");
  expect(normalize({ convert: "string" }, exact).value).toBe("9007199254740993");
  expect(normalize({ convert: "string" }, { value: -0 }).value).toBe("-0");
  expect(normalize({ convert: "string" }, { value: { nested: true } }).value).toEqual({
    nested: true,
  });
  expect(normalize({ convert: "entries" }, { value: [2] }).value).toEqual([2]);
  const mutable = { nested: { text: "before" } };
  const held = normalize({ convert: "entries" }, { value: mutable });
  mutable.nested.text = "after";
  expect(held.value).toEqual([["nested", { text: "before" }]]);
});

test("inherited conversion metadata cannot bypass ownership or discard completion", () => {
  const fields = ["split", "entries", "present", "decoded"];
  const descriptors = fields.map((field) =>
    Object.getOwnPropertyDescriptor(Object.prototype, field),
  );
  try {
    for (const field of fields)
      // eslint-disable-next-line no-extend-native -- Exercise inherited flags and restore exact descriptors in finally.
      Object.defineProperty(Object.prototype, field, {
        configurable: true,
        value: field !== "present",
      });
    const source = { nested: { text: "before" } };
    const held = normalize({}, { value: source });
    source.nested.text = "after";
    expect(held.value).toEqual({ nested: { text: "before" } });
    const reading = parse('[{"value":"12');
    if (!reading.ok) throw new Error("fixture must recover");
    const output = normalize(
      { items: { fields: { value: { convert: "number" } } } },
      normalize({}, reading),
    );
    expect(output.value).toEqual([{}]);
  } finally {
    for (let index = 0; index < fields.length; index++) {
      const field = fields[index];
      if (field === undefined) continue;
      const descriptor = descriptors[index];
      if (descriptor === undefined) Reflect.deleteProperty(Object.prototype, field);
      // eslint-disable-next-line no-extend-native -- Restore the host-owned descriptor.
      else Object.defineProperty(Object.prototype, field, descriptor);
    }
  }
});

test("imported JSON conversion preserves partial tokens across text bytes and every prefix", () => {
  const mapping: AzaJsonNormalizationRule = { fields: { encoded: { convert: json } } };
  const text = '{"encoded":"{\\"count\\":123,\\"text\\":\\"hello\\"}"}';
  const encoder = new TextEncoder();
  let held: unknown;
  for (let end = 1; end <= text.length; end++) {
    const prefix = text.slice(0, end);
    for (const input of [prefix, encoder.encode(prefix)]) {
      const source = parse(input);
      if (!source.ok) throw new Error("fixture prefix must recover");
      const output = normalize(mapping, source);
      const structured = normalize(
        { fields: { encoded: { fields: { count: {}, text: {} } } } },
        output,
      );
      const value = structured.value;
      if (typeof value !== "object" || value === null) throw new Error("expected record");
      const encoded: unknown = Object.getOwnPropertyDescriptor(value, "encoded")?.value;
      if (typeof encoded === "object" && encoded !== null) {
        const count: unknown = Object.getOwnPropertyDescriptor(encoded, "count")?.value;
        if (count !== undefined) expect(count).toBe(123);
      }
      if (prefix.endsWith("12")) held = structured.value;
      if (prefix.endsWith("123,")) expect(value).toEqual({ encoded: { count: 123 } });
      if (end === text.length) expect(value).toEqual({ encoded: { count: 123, text: "hello" } });
    }
  }
  expect(held).toEqual({ encoded: {} });
  const partial = parse('{"encoded":"12');
  if (!partial.ok) throw new Error("fixture must recover");
  expect(normalize(mapping, partial).value).toEqual({});
  expect(normalize({ convert: json }, { value: "12" }).value).toBe(12);
  const refused = normalize({ convert: json }, { value: "not-json" });
  expect(refused.value).toBe("not-json");
  expect(
    refused.changes.some(
      (change) =>
        change.kind === "conversion-failed" &&
        change.reason === "json" &&
        change.cause?.kind === "policy-refused",
    ),
  ).toBe(true);
});

test("JSON decoding chains use inner completion and retain structured identity inputs", () => {
  const source = parse('{"encoded":"{\\"count\\":123}');
  if (!source.ok) throw new Error("fixture must recover");
  const output = normalize({ fields: { encoded: { convert: [json, "entries"] } } }, source);
  expect(output.value).toEqual({ encoded: [["count", 123]] });
  const cutString = normalize({ convert: [json, "number"] }, { value: '"12' });
  expect(cutString.present).toBe(false);
  expect(
    normalize(
      { collect: [{ from: "encoded" }], convert: [{ kind: "join", separator: "" }, json] },
      { value: { encoded: '{"count":123}' } },
    ).value,
  ).toEqual({ count: 123 });
  const openArray = parse("[1,2");
  if (!openArray.ok) throw new Error("fixture must recover");
  expect(normalize({ convert: [json, "mean"] }, openArray).present).toBe(false);
  const stream = createStreamParser({ view: ownedView });
  try {
    for (const _ of stream.feed('{"encoded":"{\\"text\\":\\"grow')) {
      /* Drain roots. */
    }
    const reading = stream.snapshot();
    if (!reading.ok || reading.value === undefined) throw new Error("expected partial reading");
    const held = normalize({ fields: { encoded: { convert: json } } }, reading.value);
    expect(held.value).toEqual({ encoded: { text: "grow" } });
    for (const _ of stream.feed('ing\\"}"}')) {
      /* Drain roots. */
    }
    expect(held.value).toEqual({ encoded: { text: "grow" } });
  } finally {
    stream.close();
  }
});

test("compact declarations cover aliases, wrappers, merges and conversions without repeated kinds", () => {
  const output = normalize(
    {
      from: ["payload", []],
      fields: {
        title: { from: ["title", "heading"] },
        score: { convert: "number" },
        rows: {
          from: ["rows", "entries"],
          items: { fields: { text: { from: ["text", "body"] }, n: {} } },
        },
        average: { convert: "mean" },
        fixed: { convert: { kind: "round", mode: "nearest" } },
      },
    },
    {
      value: {
        payload: { heading: "title", score: "12", rows: [{ body: "first" }], fixed: 2.8 },
        entries: [{ n: 0 }],
        average: [2, 4],
      },
    },
  );
  expect(output.value).toEqual({
    title: "title",
    score: 12,
    rows: [{ text: "first", n: 0 }],
    average: 3,
    fixed: 3,
  });
  expect(normalize({ from: ["a.b"] }, { value: { "a.b": 1, a: { b: 2 } } }).value).toBe(1);
  expect(normalize({ from: [["a", "b"]] }, { value: { "a.b": 1, a: { b: 2 } } }).value).toBe(2);
});

test("normalization merges explicit wrappers, aliases and array fields without deleting source", () => {
  const source = parse(
    '{"payload":{"heading":"","rows":[{"text":"first"}]},"title":"fallback","entries":[{"score":0},{"body":"second"}],"enabled":false,"count":0,"empty":"","nil":null}',
  );
  if (!source.ok) throw new Error("fixture must recover");
  const output = normalize(rule, source);
  expect(output.value).toEqual({
    title: "",
    rows: [{ text: "first", score: 0 }, { text: "second" }],
    enabled: false,
    count: 0,
    empty: "",
    nil: null,
  });
  expect(source.value).toEqual({
    payload: { heading: "", rows: [{ text: "first" }] },
    title: "fallback",
    entries: [{ score: 0 }, { body: "second" }],
    enabled: false,
    count: 0,
    empty: "",
    nil: null,
  });
  expect(output.changes).toContainEqual({
    kind: "select",
    path: ["title"],
    sources: [["payload", "heading"]],
  });
});

test("normalization maps growing paths and retracts corrected fields while keeping held readings", () => {
  const stream = createStreamParser({ view: liveView });
  try {
    for (const _ of stream.feed('{"payload":{"heading":"grow')) {
      /* Drain completed roots. */
    }
    const first = stream.current().outcome;
    if (!first.ok || first.value === undefined) throw new Error("expected live reading");
    const held = normalize(rule, first.value);
    expect(held.value).toEqual({ title: "grow" });
    expect(held.open).toContainEqual(["title"]);
    expect(held.sourceCut?.path).toEqual(["payload", "heading"]);
    for (const _ of stream.feed(
      'ing","rows":[{"body":"earlier"}]},"payload":{"title":"corrected"}}\n',
    )) {
      /* Drain. */
    }
    const second = stream.current().outcome;
    if (!second.ok || second.value === undefined) throw new Error("expected corrected reading");
    expect(normalize(rule, second.value).value).toEqual({ title: "corrected" });
    expect(held.value).toEqual({ title: "grow" });
  } finally {
    stream.close();
  }
});

test("normalization keeps own dangerous keys and distinguishes absence from null", () => {
  const fields: Record<string, AzaJsonNormalizationRule> = {};
  Object.defineProperty(fields, "__proto__", {
    value: { kind: "value", from: [["constructor"]] },
    enumerable: true,
  });
  const source = parse('{"constructor":null}');
  if (!source.ok) throw new Error("fixture must recover");
  const output = normalize({ kind: "object", fields }, source);
  expect(Object.getPrototypeOf(output.value)).toBe(Object.prototype);
  expect(Object.getOwnPropertyDescriptor(output.value, "__proto__")?.value).toBeNull();
  expect(normalize({ kind: "value", from: [["missing"]] }, source).present).toBe(false);
  expect(normalize({ kind: "value", from: [["constructor"]] }, source).present).toBe(true);
});

test("normalization detaches selected live containers without confusing a growing fallback", () => {
  const stream = createStreamParser({ view: liveView });
  try {
    for (const _ of stream.feed('{"stable":{"n":1},"alias":"gro'));
    const first = stream.current().outcome;
    if (!first.ok || first.value === undefined) throw new Error("expected reading");
    const held = normalize({ kind: "value", from: [["stable"], ["alias"]] }, first.value);
    expect(held.open).toEqual([]);
    for (const _ of stream.feed('ws","stable":{"n":2}}\n'));
    expect(held.value).toEqual({ n: 1 });
  } finally {
    stream.close();
  }
});

test("normalization walks deep rules without a host stack and reports recursive rule loops", () => {
  let declared: AzaJsonNormalizationRule = { kind: "value" };
  let input: unknown = "leaf";
  for (let depth = 0; depth < 2048; depth++) {
    declared = { kind: "object", fields: { next: declared } };
    input = { next: input };
  }
  const output = normalize(declared, { value: input });
  let current = output.value;
  for (let depth = 0; depth < 2048; depth++) {
    if (typeof current !== "object" || current === null || !("next" in current))
      throw new Error("lost depth");
    current = current.next;
  }
  expect(current).toBe("leaf");
  expect(output.changes).toEqual([]);
  const fields: Record<string, AzaJsonNormalizationRule> = {};
  const loop: AzaJsonNormalizationRule = { kind: "object", fields };
  fields.same = { ...loop, from: [[]] };
  expect(
    normalize(loop, { value: { kept: 1 } }).changes.some((change) => change.kind === "rule-cycle"),
  ).toBe(true);
});

test("declared conversions compose and a failed later step keeps the original value", () => {
  const conversions: AzaJsonNormalizationRule = {
    kind: "object",
    fields: {
      score: {
        kind: "value",
        convert: [
          { kind: "lookup", values: { low: 1, high: 5 } },
          { kind: "scale", from: [1, 5], to: [0, 100] },
          { kind: "clamp", min: 0, max: 100 },
          { kind: "round", mode: "nearest" },
        ],
      },
      prose: { kind: "value", convert: [{ kind: "join", separator: "\n" }] },
      average: { kind: "value", convert: [{ kind: "mean" }] },
      broken: { kind: "value", convert: [{ kind: "number" }, { kind: "lookup", values: {} }] },
    },
  };
  const output = normalize(conversions, {
    value: {
      score: "high",
      prose: ["first", "second"],
      average: [Number.MAX_VALUE, Number.MAX_VALUE],
      broken: "12",
    },
  });
  expect(output.value).toEqual({
    score: 100,
    prose: "first\nsecond",
    average: Number.MAX_VALUE,
    broken: "12",
  });
  expect(output.changes).toContainEqual({
    kind: "conversion-failed",
    reason: "wrong-type",
    path: ["broken"],
    sources: [["broken"]],
  });
});

test("numeric conversion preserves exceptional magnitudes and rejects incomplete or ambiguous text", () => {
  const number: AzaJsonNormalizationRule = { kind: "value", convert: [{ kind: "number" }] };
  for (const text of ["1e400", "1e-400", "9007199254740993"]) {
    const result = normalize(number, { value: text });
    expect(isExactNumber(result.value) && result.value.text).toBe(text);
  }
  for (const [text, expected] of [
    ["+9007199254740993", "9007199254740993"],
    ["0x20000000000001", "9007199254740993"],
  ] as const) {
    const result = normalize(number, { value: text });
    expect(isExactNumber(result.value) && result.value.text).toBe(expected);
  }
  expect(Object.is(normalize(number, { value: "-0b0" }).value, -0)).toBe(true);
  for (const text of [
    "",
    " ",
    "0x",
    "1e",
    "+",
    ".",
    "1__0",
    "1_",
    "2 apples",
    "1,234",
    "\u00851",
  ]) {
    const result = normalize(number, { value: text });
    expect(result.value).toBe(text);
    const issue = result.changes[0];
    expect(issue?.kind === "conversion-failed" && issue.reason).toBe("number-syntax");
  }
  const exact = parse("1e400");
  if (!exact.ok) throw new Error("expected exact value");
  const scaled = normalize(
    { kind: "value", convert: [{ kind: "scale", from: [0, 1], to: [0, 100] }] },
    exact,
  );
  expect(scaled.value).toBe(exact.value);
  const issue = scaled.changes[0];
  expect(issue?.kind === "conversion-failed" && issue.reason).toBe("inexact-number");
});

test.each([
  ["+2", 2],
  [" .5 ", 0.5],
  ["2.", 2],
  ["0012", 12],
  ["1.e2", 100],
  ["0x10", 16],
  ["-0b101", -5],
  ["+0o17", 15],
  ["1_000.5", 1000.5],
  ["\uFEFF+2 ", 2],
] as const)("numeric conversion reads the whole unambiguous spelling %s", (text, expected) => {
  const result = normalize({ convert: "number" }, { value: text });
  expect(result.value).toBe(expected);
  expect(result.changes.some((change) => change.kind === "conversion-failed")).toBe(false);
});

test("numeric normalization withholds growing strings until their quote closes", () => {
  const stream = createStreamParser({ view: liveView });
  const conversions: AzaJsonNormalizationRule = {
    kind: "object",
    fields: { n: { kind: "value", convert: [{ kind: "number" }] } },
  };
  try {
    for (const _ of stream.feed('{"n":"1'));
    const first = stream.current().outcome;
    if (!first.ok || first.value === undefined) throw new Error("expected reading");
    expect(normalize(conversions, first.value).value).toEqual({});
    for (const _ of stream.feed('2"}'));
    const next = stream.current().outcome;
    if (!next.ok || next.value === undefined) throw new Error("expected reading");
    expect(normalize(conversions, next.value).value).toEqual({ n: 12 });
  } finally {
    stream.close();
  }
});

test("declared arithmetic does not overflow ranges or underflow a representable mean", () => {
  const mean = normalize(
    { kind: "value", convert: [{ kind: "mean" }] },
    { value: [Number.MIN_VALUE, Number.MIN_VALUE] },
  );
  expect(mean.value).toBe(Number.MIN_VALUE);
  const middle = normalize(
    {
      kind: "value",
      convert: [{ kind: "scale", from: [-Number.MAX_VALUE, Number.MAX_VALUE], to: [0, 100] }],
    },
    { value: 0 },
  );
  expect(middle.value).toBe(50);
  const wide = normalize(
    {
      kind: "value",
      convert: [{ kind: "scale", from: [0, 100], to: [-Number.MAX_VALUE, Number.MAX_VALUE] }],
    },
    { value: 50 },
  );
  expect(wide.value).toBe(0);
});

test("scaling preserves constants and finite results across overflowing intermediate ratios", () => {
  for (const [from, to, value, expected] of [
    [[0, Number.MIN_VALUE], [0, 0], 1, 0],
    [[0, Number.MIN_VALUE], [-0, -0], 1, -0],
    [[0, Number.MIN_VALUE], [0, Number.MIN_VALUE], 1, 1],
    [[Number.MIN_VALUE, 0], [Number.MIN_VALUE, 0], 1, 1],
    // Exact powers of two: (-50) + (-50) - (-1074) = 974, without a floating-point oracle.
    [[0, Number.MIN_VALUE], [0, 2 ** -50], 2 ** -50, 2 ** 974],
    [[0, 1], [0, -0], 1, -0],
    [[0, 1], [2 ** 1023, 2 ** 1022], 5, -3 * 2 ** 1022],
    [[0, 1], [-(2 ** 1023), -(2 ** 1022)], 5, 3 * 2 ** 1022],
  ] as const) {
    const result = normalize({ convert: { kind: "scale", from, to } }, { value });
    expect(Object.is(result.value, expected)).toBe(true);
    expect(result.changes.some((change) => change.kind === "conversion-failed")).toBe(false);
  }
  const overflow = normalize(
    { convert: { kind: "scale", from: [0, Number.MIN_VALUE], to: [0, 1] } },
    { value: Number.MAX_VALUE },
  );
  expect(overflow.value).toBe(Number.MAX_VALUE);
  expect(overflow.changes).toContainEqual({
    kind: "conversion-failed",
    reason: "non-finite",
    path: [],
    sources: [[]],
  });
});

test("an explicit null at the preferred wrapper is not an absent fallback", () => {
  const output = normalize(rule, { value: { payload: null, title: "fallback" } });
  expect(output.value).toBeNull();
  expect(output.changes[0]?.kind).toBe("wrong-shape");
});

test("normalization checks every rule before touching source and snapshots reusable declarations", () => {
  let reads = 0;
  const reading = {
    get value() {
      reads++;
      return {};
    },
  };
  for (const invalid of [
    { fields: {}, items: {} },
    { first: [], fields: {} },
    { first: [{}], collect: [] },
    { first: "heading" },
    { collect: [{}, { convert: "not-a-conversion" }] },
    { kind: "value", fields: {} },
    { convert: "numbre" },
    { convert: { kind: "trim", separator: "," } },
    { kind: "array" },
    { kind: "value", converts: [] },
    {
      kind: "object",
      fields: {
        nested: { kind: "value", convert: [{ kind: "scale", from: [1, 1], to: [0, 100] }] },
      },
    },
    { kind: "value", from: [[-1]] },
    { from: { root: [false] } },
    { from: [{ root: [-1] }] },
    { from: { root: [], typo: true } },
    { convert: { kind: "split" } },
    { convert: { kind: "split", separator: [""] } },
    { convert: { kind: "split", separator: [false] } },
    { convert: { kind: "within", min: 1, max: 0 } },
    { kind: "value", convert: [{ kind: "lookup", values: { invalid: {} } }] },
  ])
    expect(() => {
      Reflect.apply(normalize, undefined, [invalid, reading]);
    }).toThrow(TypeError);
  expect(reads).toBe(0);
  const paths = [["first"]];
  const reusable: AzaJsonNormalizationRule = { kind: "value", from: paths };
  const source = { value: { first: 1, second: 2 } };
  expect(normalize(reusable, source).value).toBe(1);
  paths[0] = ["second"];
  expect(normalize(reusable, source).value).toBe(1);
  const rooted = { root: ["first"] };
  const rootRule: AzaJsonNormalizationRule = { from: rooted };
  expect(normalize(rootRule, source).value).toBe(1);
  rooted.root[0] = "second";
  expect(normalize(rootRule, source).value).toBe(1);
  expect(
    normalize({ kind: "value", from: null, convert: null }, { value: null, cut: null }).value,
  ).toBeNull();
});

test("normalization source paths distinguish array indexes from numeric object keys", () => {
  const object = parse('{"0":"object"}');
  const array = parse('["array"]');
  if (!object.ok || !array.ok) throw new Error("expected recovered inputs");
  expect(normalize({ kind: "value", from: [["0"]] }, object).value).toBe("object");
  expect(normalize({ kind: "value", from: [[0]] }, array).value).toBe("array");
  expect(normalize({ kind: "value", from: [[0]] }, object).present).toBe(false);
  expect(normalize({ kind: "value", from: [["0"]] }, array).present).toBe(false);
});

test("composed normalization preserves renamed and duplicated unfinished values", () => {
  const source = parse('{"heading":"1');
  if (!source.ok) throw new Error("expected partial source");
  const renamed = normalize(
    { fields: { left: { from: "heading" }, right: { from: "heading" } } },
    source,
  );
  const output = normalize({ fields: { left: { convert: "number" }, right: {} } }, renamed);
  expect(output.value).toEqual({ right: "1" });
  expect(output.open).toContainEqual(["left"]);
  expect(output.open).toContainEqual(["right"]);
  expect(output.sourceCut?.path).toEqual(["heading"]);
  const closed = parse('{"heading":"12"');
  if (!closed.ok) throw new Error("expected closed string in open parent");
  const next = normalize(
    { fields: { left: { convert: "number" } } },
    normalize({ fields: { left: { from: "heading" } } }, closed),
  );
  expect(next.value).toEqual({ left: 12 });
});

test("unchanged container stages preserve nested completion across every source prefix", () => {
  const text = '{"payload":{"rows":[{"heading":"12"}]}}';
  const mapping: AzaJsonNormalizationRule = {
    from: "payload",
    fields: { rows: { items: { fields: { score: { from: "heading", convert: "number" } } } } },
  };
  for (let end = 1; end <= text.length; end++) {
    const source = parse(text.slice(0, end));
    if (!source.ok) continue;
    const direct = normalize(mapping, source);
    const composed = normalize(mapping, normalize({}, source));
    expect(composed.value).toEqual(direct.value);
    expect(composed.present).toBe(direct.present);
    for (const path of direct.open) expect(composed.open).toContainEqual(path);
  }
  const absent = normalize({ from: "absent" }, { value: { kept: 1 } });
  expect(normalize({}, absent).present).toBe(false);
  expect(normalize({}, { value: undefined }).present).toBe(true);
});

test("explicit field selectors construct canonical objects from scalar and array sources", () => {
  const mapping: AzaJsonNormalizationRule = {
    first: [{ fields: { text: {} } }, { fields: { text: { from: [[]] } } }],
  };
  for (const value of ["hello", { text: "hello" }, 0, false, "", null]) {
    const output = normalize({ fields: { text: { from: [[]] } } }, { value });
    expect(output.value).toEqual({ text: value });
  }
  expect(normalize(mapping, { value: "hello" }).value).toEqual({ text: "hello" });
  expect(normalize(mapping, { value: { text: "hello" } }).value).toEqual({ text: "hello" });
  expect(normalize({ fields: { x: { from: [[0]] } } }, { value: [0] }).value).toEqual({ x: 0 });
  expect(normalize({ fields: { absent: {} } }, { value: false }).value).toBe(false);
  const source = parse('"hel');
  if (!source.ok) throw new Error("expected partial text");
  const output = normalize(mapping, source);
  expect(output.value).toEqual({ text: "hel" });
  expect(normalize({ fields: { text: { convert: "number" } } }, output).value).toEqual({});
});

test("pass-through stages never promote source numeric prefixes into usable values", () => {
  for (const text of ["[1,2", '{"raw":[1,2', '{"raw":{"n":2']) {
    const source = parse(text);
    if (!source.ok) throw new Error("expected partial source");
    const stage = normalize({}, source);
    const rules: AzaJsonNormalizationRule[] = [
      { items: { convert: "number" } },
      { from: "raw", items: { convert: "number" } },
      { fields: { n: { from: [["raw", "n"]], convert: "number" } } },
    ];
    for (const mapping of rules) {
      const direct = normalize(mapping, source);
      const composed = normalize(mapping, normalize({}, stage));
      expect(composed.value).toEqual(direct.value);
      expect(composed.present).toBe(direct.present);
    }
  }
});

test("reusable source alternatives convert before fallback and collections aggregate usable values", () => {
  expect(
    normalize({ fields: { score: { first: [{ convert: "number" }] } } }, { value: { score: "3" } })
      .value,
  ).toEqual({ score: 3 });
  expect(
    normalize(
      { fields: { score: { from: "source", first: [{ convert: "number" }] } } },
      { value: { source: "4" } },
    ).value,
  ).toEqual({ score: 4 });
  const score: AzaJsonNormalizationRule = {
    first: [
      { from: "points", convert: "number" },
      { from: "fraction", convert: ["number", { kind: "scale", from: [0, 1], to: [0, 20] }] },
    ],
  };
  const mapping: AzaJsonNormalizationRule = {
    fields: {
      score,
      average: { collect: [score, { from: "other", convert: "number" }], convert: "mean" },
    },
  };
  expect(normalize(mapping, { value: { points: "bad", fraction: "0.5", other: 0 } }).value).toEqual(
    { score: 10, average: 5 },
  );
  expect(normalize(score, { value: { points: "0", fraction: "0.5" } }).value).toBe(0);
  const failed = normalize(score, { value: { points: "bad", fraction: "wrong" } });
  expect(failed.value).toBe("bad");
  expect(failed.changes.some((change) => change.kind === "conversion-failed")).toBe(true);
});

test("source choices stay lazy, preserve partial aggregates and terminate cyclic rules", () => {
  let reads = 0;
  const value = new Proxy(
    { primary: 0, fallback: 5 },
    {
      getOwnPropertyDescriptor(target, key) {
        if (key === "fallback") reads++;
        return Object.getOwnPropertyDescriptor(target, key);
      },
    },
  );
  expect(normalize({ first: [{ from: "primary" }, { from: "fallback" }] }, { value }).value).toBe(
    0,
  );
  expect(reads).toBe(0);
  expect(normalize({ from: ["primary", "fallback"] }, { value }).value).toBe(0);
  expect(reads).toBe(0);
  const source = parse('{"ready":4,"pending":"1');
  if (!source.ok) throw new Error("expected partial source");
  const result = normalize(
    {
      collect: [
        { from: "ready", convert: "number" },
        { from: "pending", convert: "number" },
      ],
      convert: "mean",
    },
    source,
  );
  expect(result.value).toBe(4);
  expect(result.open).toContainEqual([]);
  const rounded = normalize({ convert: { kind: "round", mode: "nearest" } }, result);
  expect(rounded.value).toBe(4);
  expect(rounded.open).toContainEqual([]);
  const loop: { first: AzaJsonNormalizationRule[] } = { first: [] };
  loop.first.push(loop);
  expect(normalize(loop, { value: 0 }).changes.some((change) => change.kind === "rule-cycle")).toBe(
    true,
  );
  let deep: AzaJsonNormalizationRule = {};
  for (let depth = 0; depth < 2048; depth++) deep = { first: [deep] };
  expect(normalize(deep, { value: false }).value).toBe(false);
});

test("collected completion follows accepted indices through later item conversions", () => {
  const source = parse('{"ready":"2","pending":"1');
  if (!source.ok) throw new Error("expected growing string");
  const collected = normalize(
    { collect: [{ from: "absent" }, { from: "ready" }, { from: "pending" }] },
    source,
  );
  expect(collected.value).toEqual(["2", "1"]);
  expect(collected.open).toContainEqual([1]);
  const converted = normalize({ items: { convert: "number" } }, collected);
  expect(converted.value).toEqual([2]);
  expect(converted.open).toContainEqual([1]);
  const joined = normalize(
    {
      collect: [{ from: "ready" }, { from: "pending" }],
      convert: { kind: "join", separator: "/" },
    },
    source,
  );
  expect(joined.value).toBe("2/1");
  expect(joined.open).toEqual([[]]);
});

test("withheld members keep canonical completion through further aliases and array stages", () => {
  const source = parse('{"fallback":0,"heading":"1');
  if (!source.ok) throw new Error("expected partial source");
  const held = normalize(
    { fields: { n: { from: "heading", convert: "number" }, fallback: {} } },
    source,
  );
  expect(held.value).toEqual({ fallback: 0 });
  expect(normalize({ from: ["n", "fallback"] }, held).value).toBe(0);
  const numeric = parse('{"fallback":0,"pending":1');
  if (!numeric.ok) throw new Error("expected unfinished numeric token");
  expect(normalize({ from: ["pending", "fallback"] }, numeric).value).toBe(0);
  const ownUndefined = normalize(
    { from: ["maybe", "fallback"] },
    { value: { maybe: undefined, fallback: 0 } },
  );
  expect(ownUndefined.present).toBe(true);
  expect(ownUndefined.value).toBeUndefined();
  const renamed = normalize({ fields: { value: { from: "n" } } }, held);
  expect(renamed.value).toEqual({});
  expect(renamed.open).toContainEqual(["value"]);
  const array = parse("[1,2");
  if (!array.ok) throw new Error("expected partial array");
  const items = normalize({ items: {} }, array);
  expect(items.value).toEqual([1]);
  expect(items.open).toContainEqual([1]);
  const again = normalize({ items: {} }, items);
  expect(again.value).toEqual([1]);
  expect(again.open).toContainEqual([1]);
});

test("explicit text cleanup composes domain lookup and growing prose without changing defaults", () => {
  const source = parse('{"caption":"  Report  ","kind":" LOW ","prose":["One","Tw');
  if (!source.ok) throw new Error("expected recovered text");
  const mapping: AzaJsonNormalizationRule = {
    fields: {
      title: { from: "caption", convert: "trim" },
      kind: { convert: ["trim", "lowercase", { kind: "lookup", values: { low: 0 } }] },
      prose: { convert: { kind: "join", separator: "/" } },
    },
  };
  const output = normalize(mapping, source);
  expect(output.value).toEqual({ title: "Report", kind: 0, prose: "One/Tw" });
  expect(output.open).toContainEqual(["prose"]);
  expect(output.open).not.toContainEqual(["prose", 1]);
  expect(normalize({ fields: { prose: { convert: "lowercase" } } }, output).value).toEqual({
    prose: "one/tw",
  });
  expect(normalize({}, source).value).toEqual({
    caption: "  Report  ",
    kind: " LOW ",
    prose: ["One", "Tw"],
  });
  const wrong = normalize({ convert: "trim" }, { value: 0 });
  expect(wrong.value).toBe(0);
  expect(wrong.changes).toContainEqual({
    kind: "conversion-failed",
    reason: "wrong-type",
    path: [],
    sources: [[]],
  });
  const empty = normalize({ convert: ["trim", "lowercase"] }, { value: "  " });
  expect(empty.present).toBe(true);
  expect(empty.value).toBe("");
});

test("one reusable normalization composes with whole recovery and streamed value transfer", async () => {
  const mapping: AzaJsonNormalizationRule = {
    from: "payload",
    fields: {
      label: { from: "heading" },
      locale: { from: { root: "locale" } },
      score: {
        first: [
          { from: "points", convert: "number" },
          { from: "fraction", convert: ["number", { kind: "scale", from: [0, 1], to: [0, 20] }] },
        ],
      },
    },
  };
  const text = '{"locale":"en","payload":{"heading":"Café 🙂","fraction":"0.5"}}';
  const expected = { label: "Café 🙂", score: 10, locale: "en" };
  const whole = parse(text);
  if (!whole.ok) throw new Error("expected recovered input");
  expect(normalize(mapping, whole).value).toEqual(expected);
  const outcomes = await Promise.all(
    [text, new TextEncoder().encode(text)].map((input) =>
      parseAsync(input, { execution: cooperative }),
    ),
  );
  for (const outcome of outcomes) {
    if (!outcome.ok) throw new Error(outcome.failure.kind);
    expect(normalize(mapping, outcome).value).toEqual(expected);
  }
  const source = parseStream(text.split(""), NETWORK_PREVIEW);
  const expectedUpdates: unknown[] = [];
  const encoded = encodeUpdates(
    (async function* () {
      for await (const item of source) {
        const outcome = "kind" in item ? item.outcome : item;
        if (!outcome.ok) throw new Error(outcome.failure.kind);
        const normalized = normalize(mapping, normalize({}, outcome));
        if (normalized.present) {
          expectedUpdates.push(normalized.value);
          yield { ok: true as const, value: normalized.value };
        }
      }
    })(),
  );
  const decoded = decodeUpdates(
    (async function* () {
      for await (const packet of encoded) {
        if (!packet.ok) throw new Error(packet.failure.kind);
        for (let index = 0; index < packet.value.length; index++)
          yield packet.value.subarray(index, index + 1);
      }
    })(),
  );
  const received: unknown[] = [];
  try {
    for await (const outcome of decoded) {
      if (!outcome.ok) throw new Error(outcome.failure.kind);
      received.push(outcome.value);
    }
    expect(received.length).toBeGreaterThan(0);
    expect(received).toEqual(expectedUpdates);
    expect(received.at(-1)).toEqual(expected);
  } finally {
    await decoded.close();
    await encoded.close();
    await source.close();
  }
});

test("normalized failed recovery crosses transfer as a value without source metadata", async () => {
  const cause = new Error("backend detail stays local");
  const parsed = parseStream(
    (async function* () {
      yield '{"payload":{"heading":"received';
      throw cause;
    })(),
    NETWORK_PREVIEW,
  );
  let backendFailure = false;
  const encoded = encodeUpdates(
    (async function* () {
      for await (const item of parsed) {
        const outcome = "kind" in item ? item.outcome : item;
        if (!outcome.ok)
          backendFailure =
            outcome.failure.kind === "source-failed" && outcome.failure.cause === cause;
        const reading = outcome.ok ? outcome : outcome.failure.recovered;
        if (reading === undefined) continue;
        const normalized = normalize(rule, reading);
        if (normalized.present) yield { ok: true as const, value: normalized.value };
      }
    })(),
  );
  const decoded = decodeUpdates(
    (async function* () {
      for await (const packet of encoded) {
        if (!packet.ok) throw new Error(packet.failure.kind);
        yield packet.value;
      }
    })(),
  );
  let received: unknown;
  try {
    for await (const outcome of decoded) {
      if (!outcome.ok) throw new Error(outcome.failure.kind);
      received = outcome.value;
    }
    expect(backendFailure).toBe(true);
    expect(received).toEqual({ title: "received" });
  } finally {
    await decoded.close();
    await encoded.close();
    await parsed.close();
  }
});
