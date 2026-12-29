// SPDX-License-Identifier: Apache-2.0

import { expect, test } from "vitest";
import {
  createStreamParser,
  createMetrics,
  initParser,
  LIVE_PREVIEW,
  liveView,
  ownedView,
  parseStream,
  select,
} from "../src/index";

const object = (value: unknown): object => {
  if (typeof value !== "object" || value === null) throw new Error("expected a live container");
  return value;
};
const member = (value: unknown, key: PropertyKey): unknown => Reflect.get(object(value), key);

test.each(["text", "bytes"] as const)(
  "live %s readings agree with owned recovery at every split",
  (input) => {
    const spelling =
      '{"picked":{"n":123,"n":"hé\\u006clo","list":[false,null,"tail"]},"constructor":{"ok":true}} ';
    const source = input === "text" ? spelling : new TextEncoder().encode(spelling);
    for (const selection of [false, select([["picked"]])] as const) {
      for (let split = 0; split <= source.length; split++) {
        const live = createStreamParser({ view: liveView, select: selection, nullPrototype: true });
        const owned = createStreamParser({
          view: ownedView,
          select: selection,
          nullPrototype: true,
        });
        try {
          for (const chunk of [source.slice(0, split), source.slice(split)]) {
            for (const _ of live.feed(chunk));
            for (const _ of owned.feed(chunk));
            expect(live.current().outcome).toEqual(owned.snapshot());
          }
          for (const _ of live.end());
          for (const _ of owned.end());
          expect(live.current().outcome).toEqual(owned.snapshot());
        } finally {
          live.close();
          owned.close();
        }
      }
    }
  },
);

test("metrics preserve the live reading on manual streams", () => {
  const scope = createMetrics();
  const stream = createStreamParser(scope, LIVE_PREVIEW);
  try {
    for (const _ of stream.feed('{"body":"prefix'));
    const reading = stream.current();
    expect(reading.kind).toBe("live");
    if (!reading.outcome.ok || !reading.outcome.value)
      throw new Error("missing observed live value");
    expect(member(reading.outcome.value.value, "body")).toBe("prefix");
  } finally {
    stream.close();
  }
});

test("live inspection follows input and rejects nested and reflective writes", () => {
  const parser = createStreamParser({ view: liveView });
  try {
    for (const _ of parser.feed('{"done":{"n":1},"body":"hel'));
    const first = parser.current();
    expect("snapshot" in parser).toBe(false);
    expect(first.kind).toBe("live");
    if (!first.outcome.ok || first.outcome.value === undefined)
      throw new Error("missing live value");
    const root = object(first.outcome.value.value);
    const branch = object(member(root, "done"));
    expect(member(root, "body")).toBe("hel");
    expect(Reflect.set(branch, "n", 9)).toBe(false);
    expect(Reflect.deleteProperty(root, "done")).toBe(false);
    expect(Reflect.defineProperty(branch, "n", { value: 9 })).toBe(false);
    expect(Reflect.setPrototypeOf(branch, null)).toBe(false);
    expect(Reflect.preventExtensions(branch)).toBe(false);
    const descriptor = Reflect.getOwnPropertyDescriptor(root, "done");
    if (descriptor === undefined) throw new Error("missing live descriptor");
    expect(Reflect.set(object(descriptor.value), "n", 9)).toBe(false);
    for (const _ of parser.feed('lo","items":[1,"part'));
    expect(member(root, "body")).toBe("hello");
    const items = object(member(root, "items"));
    expect(Array.isArray(items)).toBe(true);
    expect(member(items, "length")).toBe(2);
    expect(member(items, "1")).toBe("part");
    expect(Reflect.ownKeys(items)).toEqual(["0", "1", "length"]);
    expect(Reflect.getOwnPropertyDescriptor(items, "1")?.value).toBe("part");
    for (const outcome of parser.feed('ial"]}\n')) {
      if (!("kind" in outcome) && outcome.ok) Object.freeze(object(outcome.value));
    }
    // Freezing another handle must not violate proxy invariants or leak a raw nested reference.
    expect(member(items, "1")).toBe("partial");
    expect(member(root, "done")).toBe(branch);
    expect(member(branch, "n")).toBe(1);
    expect(Reflect.set(object(Reflect.getOwnPropertyDescriptor(root, "done")?.value), "n", 9)).toBe(
      false,
    );
    parser.close();
    expect(member(root, "body")).toBe("hello");
    expect(member(items, "1")).toBe("partial");
  } finally {
    parser.close();
  }
});

test.each(["text", "bytes"] as const)(
  "live previews deliver growing %s and preserve aborted recovery",
  async (input) => {
    const stop = new AbortController();
    let released = false;
    const text = '{"done":{"n":1},"body":"' + "x".repeat(16384) + '"} ';
    function* source() {
      try {
        yield input === "text" ? text : new TextEncoder().encode(text);
      } finally {
        released = true;
      }
    }
    const stream = parseStream(source(), { ...LIVE_PREVIEW, signal: stop.signal });
    let held: object | undefined;
    try {
      expect("snapshot" in stream).toBe(false);
      const first = await stream.next();
      if (
        first.done === true ||
        !("kind" in first.value) ||
        first.value.kind !== "live" ||
        !first.value.outcome.ok
      )
        throw new Error("missing automatic live prefix");
      held = object(first.value.outcome.value);
      const body = member(held, "body");
      if (typeof body !== "string") throw new TypeError("missing growing text");
      expect(body.length).toBeGreaterThan(0);
      expect(body.length).toBeLessThan(16384);
      stop.abort("stop-live");
      const terminal = await stream.next();
      expect(terminal).toMatchObject({
        done: false,
        value: {
          ok: false,
          failure: {
            kind: "aborted",
            reason: "stop-live",
            recovered: { complete: false },
          },
        },
      });
      expect((await stream.next()).done).toBe(true);
      expect(released).toBe(true);
      expect(member(held, "body")).toBe(body);
      expect(Reflect.set(held, "body", "changed")).toBe(false);
    } finally {
      await stream.close();
    }
    expect(member(held, "body")).not.toBe("changed");
  },
);

test("closed configured parsers expose an empty live reading without touching input", async () => {
  const parser = initParser();
  parser.close();
  const source = {
    [Symbol.iterator](): Iterator<string> {
      throw new Error("closed parser read input");
    },
  };
  const stream = parseStream(source, parser, LIVE_PREVIEW);
  try {
    expect(stream.current()).toEqual({ kind: "live", outcome: { ok: true, value: undefined } });
    expect("snapshot" in stream).toBe(false);
    expect(await stream.next()).toMatchObject({
      value: { ok: false, failure: { kind: "parser-closed" } },
    });
  } finally {
    await stream.close();
  }
});
