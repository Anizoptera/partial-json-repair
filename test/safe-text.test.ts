// SPDX-License-Identifier: Apache-2.0

import { describe, expect, it } from "vitest";
import {
  createStreamParser,
  decodedFragments,
  diagnostics,
  liveView,
  ownedView,
  parse,
  parseMany,
  repair,
  safeText,
  select,
  sharedView,
} from "../src/index";
import { cooperative, parseAsync } from "../src/async";

// Each forges or hides what a reader sees: an override reverses the text after it, NUL ends C
// strings, a zero-width space splits a word invisibly, a lone surrogate is no character at all.
const RLO = "\u202E";
const NUL = "\u0000";
const ZWSP = "\u200B";
const LRI = "\u2066";

/** A result's value, read only where the outcome carries one. */
const got = (result: object): unknown => ("value" in result ? result.value : undefined);

/** Every item a stream gives for `chunks`, its end included. */
const drain = <T>(
  stream: { feed(chunk: string): Iterable<T>; end(): Iterable<T> },
  chunks: readonly string[],
): T[] => {
  const out: T[] = [];
  for (const chunk of chunks) for (const item of stream.feed(chunk)) out.push(item);
  for (const item of stream.end()) out.push(item);
  return out;
};

describe("safeText", () => {
  it.each([
    [`{"a":"x${RLO}y${NUL}z"}`, { a: "xyz" }, [["a"]]],
    [String.raw`{"a":"x\u202Ey\u0000\b\f"}`, { a: "xy" }, [["a"]]],
    [`{"k${ZWSP}":1}`, { k: 1 }, [[]]],
    [
      String.raw`{"ab":1,"a\u2065b":2,"t":"\u2064\u2065\u2066"}`,
      { ab: 1, "a\u2065b": 2, t: "\u2065" },
      [["t"]],
    ],
    [String.raw`{"a":"\ud800x"}`, { a: "�x" }, [["a"]]],
    [`{a: x${ZWSP}y}`, { a: "xy" }, [["a"]]],
    [`{"a":"x${RLO}y`, { a: "xy" }, [["a"]]],
    [`["a${LRI}", "b"]`, ["a", "b"], [[0]]],
    [`{"code": \`\`\`\nx${RLO}\n\`\`\`}`, { code: "x" }, [["code"]]],
  ] as const)("cleans %j on every whole-input route", (text, value, paths) => {
    const reported = parse(text, { safeText, diagnostics });
    expect(got(reported)).toEqual(value);
    expect(
      reported.diagnostics.repairs.filter((r) => r.kind === "unsafe-text").map((r) => r.path),
    ).toEqual(paths);
    expect(got(parse(text, { safeText }))).toEqual(value);
    expect([...parseMany(text, { safeText })].map((r) => got(r))).toEqual([value]);
    // The repaired text spells the cleaned value, so it re-parses to it.
    const repaired = repair(text, { safeText });
    if (!repaired.ok) throw new Error("repair failed");
    expect(JSON.parse(repaired.value)).toEqual(value);
  });

  it("keeps tab, line breaks and paired surrogates, and leaves clean text to the built-in parser", () => {
    const text = '{"a":"x\\ty\\nz 😀", "b":[1,"two"]}';
    expect(parse(text, { safeText })).toEqual(parse(text));
    const reported = parse(text, { safeText, diagnostics });
    expect(reported.diagnostics.repairs).toEqual([]);
  });

  it("never runs without the feature", () => {
    expect(got(parse(`{"a":"x${RLO}"}`))).toEqual({ a: `x${RLO}` });
  });

  it("cleans a key before the dangerous-key policy reads it", () => {
    const r = parse(`{"__pro${ZWSP}to__":{"x":1}}`, { safeText, onDangerousKey: "drop" });
    expect(Reflect.ownKeys(got(r) as object)).toEqual([]);
  });

  const STREAMED = `{"a":"x${RLO}y", "b":["\\u0000c"], "k\\u200b":"ok${ZWSP}"}\n`;
  const WHOLE = { a: "xy", b: ["c"], k: "ok" };
  const splits = (text: string): string[][] =>
    Array.from({ length: text.length - 1 }, (_, i) => [text.slice(0, i + 1), text.slice(i + 1)]);

  it("streams the same clean values at every split", () => {
    for (const chunks of [[STREAMED], ...splits(STREAMED)]) {
      const stream = createStreamParser({ safeText });
      const out = drain(stream, chunks);
      expect(out.map((r) => got(r))).toEqual([WHOLE]);
    }
  });

  it("delivers clean decoded fragments at every split, one report per string", () => {
    for (const chunks of [[STREAMED], ...splits(STREAMED)]) {
      const stream = createStreamParser({
        safeText,
        diagnostics,
        select: select([["a"], ["b", 0]], { fragments: decodedFragments }),
      });
      const out = drain(stream, chunks);
      const text: Record<number, string> = {};
      for (const item of out) {
        const piece = item.ok ? item.value : undefined;
        if (piece?.kind === "data") text[piece.id] = (text[piece.id] ?? "") + piece.text;
      }
      expect(text).toEqual({ 0: "xy", 1: "c" });
      const paths = out.flatMap((item) =>
        item.diagnostics.repairs.filter((r) => r.kind === "unsafe-text").map((r) => r.path),
      );
      expect(paths).toEqual([["a"], ["b", 0]]);
    }
  });

  it("shows open strings clean in every view", () => {
    const open = `{"a":"x${RLO}y\\u0000z`;
    for (const view of [ownedView, sharedView]) {
      const stream = createStreamParser({ safeText, view });
      void Array.from(stream.feed(open));
      const shown = stream.snapshot();
      expect(shown.ok ? shown.value?.value : undefined).toEqual({ a: "xyz" });
    }
    const live = createStreamParser({ safeText, view: liveView });
    void Array.from(live.feed(open));
    const current = live.current().outcome;
    const root = current.ok ? current.value?.value : undefined;
    expect(root).toMatchObject({ a: "xyz" });
  });

  it("cleans on the cooperative route", async () => {
    const r = await parseAsync(`{"a":"x${RLO}"}`, { safeText, execution: cooperative });
    expect(got(r)).toEqual({ a: "x" });
  });
});

describe("keepScriptEscapes", () => {
  const TEXT = '{"a":"x\\x41y\\v\\0z", "k\\x41":"l1\\\nl2", "b":"\\x4"}\n';
  const KEPT = { a: "x\\x41y\\v\\0z", "k\\x41": "l1\\\nl2", b: "\\x4" };

  it("keeps each escape as its source text on every whole-input route, and repair stays JSON", () => {
    const options = { keepScriptEscapes: true };
    expect(got(parse(TEXT, options))).toEqual(KEPT);
    expect([...parseMany(TEXT, options)].map((r) => got(r))).toEqual([KEPT]);
    const repaired = repair(TEXT, options);
    if (!repaired.ok) throw new Error("repair failed");
    expect(JSON.parse(repaired.value)).toEqual(KEPT);
    const reported = parse(TEXT, { ...options, diagnostics });
    expect(reported.diagnostics.repairs.map((r) => r.kind)).not.toContain("javascript-escape");
  });

  it("decodes them by default", () => {
    expect(got(parse(TEXT))).toEqual({ a: "xAy\v\0z", kA: "l1l2", b: "\\x4" });
  });

  it("streams the same kept text at every split", () => {
    for (let i = 1; i < TEXT.length; i++) {
      const stream = createStreamParser({ keepScriptEscapes: true });
      const out = drain(stream, [TEXT.slice(0, i), TEXT.slice(i)]);
      expect(
        out.map((r) => got(r)),
        `split ${i}`,
      ).toEqual([KEPT]);
    }
  });
});
