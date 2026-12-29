// SPDX-License-Identifier: Apache-2.0

import { expect, test } from "vitest";
import {
  createStreamParser,
  initParser,
  parse,
  parseStream,
  sharedView,
  STREAMING_PREVIEW,
  streamPacing,
  NETWORK_PREVIEW,
  unfrozenSharedView,
  select,
} from "../src/index";

test("unfrozen selected snapshots keep held partials while sharing finished children", () => {
  const parser = createStreamParser({ view: unfrozenSharedView, select: select([["data"]]) });
  try {
    for (const _ of parser.feed('{"ignored":0,"data":{"nested":[1,2],"text":"p'));
    const first = parser.snapshot();
    if (!first.ok || first.value === undefined) throw new Error("missing selected snapshot");
    const held = first.value.value[0]?.value;
    if (typeof held !== "object" || held === null || !("nested" in held))
      throw new Error("missing selected child");
    expect(Object.isFrozen(held.nested)).toBe(false);
    for (const _ of parser.feed('refix"},"later":true}\n'));
    const next = parser.snapshot();
    if (!next.ok || next.value === undefined) throw new Error("missing completed selection");
    const current = next.value.value[0]?.value;
    if (typeof current !== "object" || current === null || !("nested" in current))
      throw new Error("missing completed child");
    expect(held).toEqual({ nested: [1, 2], text: "p" });
    expect(current).toEqual({ nested: [1, 2], text: "prefix" });
    expect(current.nested).toBe(held.nested);
  } finally {
    parser.close();
  }
});

test("unfrozen sharing preserves held content, branch identity and caller-controlled writes", () => {
  const parser = createStreamParser({ ...STREAMING_PREVIEW, view: unfrozenSharedView });
  try {
    for (const _ of parser.feed('{"done":{"n":1},"body":"hel'));
    const first = parser.snapshot();
    if (!first.ok || first.value === undefined) throw new Error("missing first snapshot");
    const held = first.value.value;
    if (typeof held !== "object" || held === null || !("done" in held))
      throw new Error("missing completed branch");
    const branch = held.done;
    expect(Object.isFrozen(branch)).toBe(false);
    expect(parser.snapshot()).toBe(first);
    for (const _ of parser.feed('lo","more":2,'));
    const next = parser.snapshot();
    if (!next.ok || next.value === undefined) throw new Error("missing next snapshot");
    const current = next.value.value;
    if (typeof current !== "object" || current === null || !("done" in current))
      throw new Error("missing shared branch");
    expect(current.done).toBe(branch);
    expect(held).toEqual({ done: { n: 1 }, body: "hel…" });
    expect(current).toEqual({ done: { n: 1 }, body: "hello", more: 2 });
    for (const _ of parser.feed('"done":{"n":3}}\n'));
    expect(held).toEqual({ done: { n: 1 }, body: "hel…" });
    // This is the explicit trade-off: completed branches are writable and must be treated read-only.
    if (typeof branch !== "object" || branch === null) throw new Error("missing branch object");
    expect(Reflect.set(branch, "n", 9)).toBe(true);
    expect(current.done).toEqual({ n: 9 });
    for (const _ of parser.end());
  } finally {
    parser.close();
  }
});

test("network previews preserve unmarked content and exactly-once completion", async () => {
  const text = '{"body":"' + "x".repeat(8192) + '"} ';
  const stream = parseStream(text, NETWORK_PREVIEW);
  try {
    const first = await stream.next();
    expect(first).toMatchObject({
      done: false,
      value: { kind: "preview", outcome: { ok: true, complete: false } },
    });
    if (
      first.done === true ||
      !("kind" in first.value) ||
      first.value.kind !== "preview" ||
      !first.value.outcome.ok
    )
      throw new Error("missing network prefix");
    const reading = stream.snapshot();
    expect(stream.snapshot()).toBe(reading);
    const held = first.value.outcome.value;
    if (
      typeof held !== "object" ||
      held === null ||
      !("body" in held) ||
      typeof held.body !== "string"
    )
      throw new Error("network prefix must contain received text");
    const body = held.body;
    expect(body.length).toBeGreaterThan(0);
    expect(body.length).toBeLessThan(8192);
    expect(body).toBe("x".repeat(body.length));
    const roots = [];
    for await (const item of stream) if (!("kind" in item)) roots.push(item);
    expect(roots).toMatchObject([{ ok: true, value: { body: "x".repeat(8192) } }]);
    expect(first.value.outcome.value).toBe(held);
    expect(held.body).toBe(body);
  } finally {
    await stream.close();
  }
});

test("an early selected match does not hide its root's growing preview", async () => {
  const stream = parseStream(['{"a":1,"b":"par', 't"}\n'], {
    ...STREAMING_PREVIEW,
    select: select([["a"], ["b"]], { occurrences: true }),
  });
  const values = [];
  let preview;
  let deliveredBeforePreview = 0;
  try {
    for await (const item of stream) {
      if ("kind" in item) {
        if (item.kind === "preview" && preview === undefined) {
          preview = item;
          deliveredBeforePreview = values.length;
        }
      } else if (item.ok) values.push(item.value);
      else throw new Error("selected stream failed", { cause: item.failure });
    }
    // Member delivery is not root delivery; the later member must still appear while growing.
    expect(deliveredBeforePreview).toBe(1);
    if (preview?.outcome.ok !== true || !Array.isArray(preview.outcome.value))
      throw new Error("missing selected preview");
    expect(Object.isFrozen(preview.outcome.value)).toBe(false);
    expect(Object.isFrozen(preview.outcome.value[0])).toBe(false);
    expect(preview?.outcome).toMatchObject({
      ok: true,
      complete: false,
      valueIndex: 0,
      value: [{ value: "par…", path: ["b"] }],
    });
    expect(values).toMatchObject([
      { value: 1, path: ["a"] },
      { value: "part", path: ["b"] },
    ]);
  } finally {
    await stream.close();
  }
});

test("pacing rejects unusable durations before taking source ownership", () => {
  let reads = 0;
  function* source() {
    reads++;
    yield '{"a":1}';
  }
  for (const pacing of [
    { workMilliseconds: 0 },
    { workMilliseconds: -1 },
    { workMilliseconds: Infinity },
    { publicationMilliseconds: -1 },
    { publicationMilliseconds: NaN },
  ])
    expect(() =>
      parseStream(source(), { ...STREAMING_PREVIEW, pacing: streamPacing(pacing) }),
    ).toThrow(TypeError);
  expect(reads).toBe(0);
});

test("publication coalesces ready input without losing completed roots or held previews", async () => {
  const text = '{"body":"' + "x".repeat(16384) + '"}\n';
  const consume = async (publicationMilliseconds: number) => {
    const stream = parseStream(text, {
      ...STREAMING_PREVIEW,
      pacing: streamPacing({ publicationMilliseconds }),
    });
    const previews = [];
    const roots = [];
    try {
      for await (const item of stream) {
        if ("kind" in item) previews.push(item);
        else roots.push(item);
      }
      return { previews, roots };
    } finally {
      await stream.close();
    }
  };
  const everyCheckpoint = await consume(0);
  const coalesced = await consume(Number.MAX_VALUE);
  expect(coalesced.previews).toHaveLength(1);
  expect(everyCheckpoint.previews.length).toBeGreaterThan(coalesced.previews.length);
  expect(everyCheckpoint.roots).toEqual(coalesced.roots);
  expect(coalesced.roots).toMatchObject([{ ok: true, value: { body: "x".repeat(16384) } }]);
  expect(coalesced.previews[0]).toMatchObject({
    kind: "preview",
    outcome: { ok: true, complete: false },
  });
});

test.each(["text", "bytes"] as const)(
  "preview shows string progress and removes only its marker (%s)",
  (input) => {
    const stream = createStreamParser(STREAMING_PREVIEW);
    const feed = (text: string) => [
      ...stream.feed(input === "text" ? text : new TextEncoder().encode(text)),
    ];
    try {
      feed('{"ready":{"label":"done"},"body":"Hel');
      const first = stream.snapshot();
      if (!first.ok || first.value === undefined) throw new Error("missing preview snapshot");
      const root = first.value.value;
      if (typeof root !== "object" || root === null || !("ready" in root))
        throw new Error("missing completed preview branch");
      expect(Object.isFrozen(root)).toBe(false);
      expect(Object.isFrozen(root.ready)).toBe(true);
      expect(first).toMatchObject({
        ok: true,
        value: {
          value: { ready: { label: "done" }, body: "Hel…" },
          complete: false,
          cut: { path: ["body"], kind: "string" },
        },
      });
      feed("lo");
      expect(stream.snapshot()).toMatchObject({
        ok: true,
        value: { value: { body: "Hello…" }, cut: { path: ["body"], kind: "string" } },
      });
      feed('","count":');
      expect(stream.snapshot()).toMatchObject({
        ok: true,
        value: {
          value: { body: "Hello" },
          complete: false,
          cut: { path: ["count"], kind: "missing" },
        },
      });
      expect(feed("1}\n")).toMatchObject([
        { ok: true, value: { ready: { label: "done" }, body: "Hello", count: 1 }, complete: true },
      ]);
      expect(first).toMatchObject({ ok: true, value: { value: { body: "Hel…" } } });
    } finally {
      stream.close();
    }
  },
);

test("normal calls keep source text while a requested preview marks the same unfinished node", () => {
  expect(parse('{"body":"Hello')).toMatchObject({
    ok: true,
    value: { body: "Hello" },
    complete: false,
    cut: { path: ["body"], kind: "string" },
  });
  const stream = createStreamParser({ view: sharedView });
  try {
    for (const outcome of stream.feed('{"body":"Hello')) expect(outcome.ok).toBe(true);
    expect(stream.snapshot()).toMatchObject({
      ok: true,
      value: { value: { body: "Hello" }, complete: false, cut: { path: ["body"], kind: "string" } },
    });
  } finally {
    stream.close();
  }
});

test("publishes a closed candidate before waiting for more source input", async () => {
  let waiting = () => {};
  let release = () => {};
  const nextRead = new Promise<"waiting">((resolve) => {
    waiting = () => {
      resolve("waiting");
    };
  });
  const held = new Promise<void>((resolve) => {
    release = resolve;
  });
  async function* source() {
    yield '{"body":"done"}';
    waiting();
    await held;
  }
  const stream = parseStream(source(), STREAMING_PREVIEW);
  try {
    const first = await Promise.race([stream.next(), nextRead]);
    expect(first).not.toBe("waiting");
    expect(first).toMatchObject({
      done: false,
      value: { kind: "preview", outcome: { ok: true, value: { body: "done" }, complete: true } },
    });
    release();
    const completed = [];
    for await (const item of stream) if (!("kind" in item)) completed.push(item);
    expect(completed).toMatchObject([{ ok: true, value: { body: "done" }, complete: true }]);
  } finally {
    release();
    await stream.close();
  }
});

test.each(["text", "bytes"] as const)(
  "delivers a preview inside one source chunk (%s)",
  async (input) => {
    const text = '{"body":"' + "x".repeat(8192) + '"}';
    const stream = parseStream(
      [input === "text" ? text : new TextEncoder().encode(text)],
      STREAMING_PREVIEW,
    );
    try {
      const first = await stream.next();
      expect(first.done).toBe(false);
      if (first.done === true || !("kind" in first.value) || first.value.kind !== "preview")
        throw new Error("first delivery must be a preview");
      const shown = first.value.outcome;
      expect(shown).toMatchObject({
        ok: true,
        complete: false,
        cut: { path: ["body"], kind: "string" },
      });
      if (!shown.ok) throw new Error("received prefix");
      const held = structuredClone(shown.value);
      expect(held).not.toEqual({ body: "x".repeat(8192) });
      let completed = 0;
      for await (const item of stream) {
        if ("kind" in item) continue;
        expect(item).toMatchObject({ ok: true, complete: true, value: { body: "x".repeat(8192) } });
        completed++;
      }
      expect(completed).toBe(1);
      expect(shown.value).toEqual(held);
      expect(shown.complete).toBe(false);
    } finally {
      await stream.close();
    }
  },
);

test("cancelling at a preview preserves its prefix and releases the source", async () => {
  let reads = 0;
  let released = 0;
  const stop = new AbortController();
  async function* source() {
    try {
      reads++;
      yield '{"body":"' + "x".repeat(8192) + '"}';
      reads++;
      yield '{"later":true}';
    } finally {
      released++;
    }
  }
  const stream = parseStream(source(), { ...STREAMING_PREVIEW, signal: stop.signal });
  try {
    const first = await stream.next();
    expect(first).toMatchObject({ done: false, value: { kind: "preview" } });
    if (
      first.done === true ||
      !("kind" in first.value) ||
      first.value.kind !== "preview" ||
      !first.value.outcome.ok
    )
      throw new Error("received preview");
    const shown = first.value.outcome.value;
    expect(reads).toBe(1);
    stop.abort("stopped by caller");
    const stopped = await stream.next();
    expect(stopped).toMatchObject({
      done: false,
      value: {
        ok: false,
        failure: {
          kind: "aborted",
          reason: "stopped by caller",
          recovered: { complete: false, value: shown },
        },
      },
    });
    expect(reads).toBe(1);
    expect(released).toBe(1);
    expect((await stream.next()).done).toBe(true);
  } finally {
    expect((await stream.close()).ok).toBe(true);
  }
});

test("unread previews are superseded without dropping completed values", () => {
  const stream = createStreamParser(STREAMING_PREVIEW);
  try {
    stream.feed('{"body":"');
    for (let i = 0; i < 32; i++) stream.feed("x");
    const current = [...stream.feed("z")];
    expect(current).toHaveLength(1);
    expect(current[0]).toMatchObject({
      kind: "preview",
      outcome: { ok: true, value: { body: "x".repeat(32) + "z…" } },
    });
    stream.feed('"} {"next":true} ');
    const completed = [...stream.end()];
    expect(completed).toMatchObject([
      { ok: true, complete: true, value: { body: "x".repeat(32) + "z" } },
      { ok: true, complete: true, value: { next: true } },
    ]);
  } finally {
    stream.close();
  }
});

test.each([
  { name: "UI", preset: STREAMING_PREVIEW, suffix: "…" },
  { name: "network", preset: NETWORK_PREVIEW, suffix: "" },
])("flushes pending input and cancels its read on exit ($name)", async ({ preset, suffix }) => {
  let input: ReadableStreamDefaultController<string> | undefined;
  let cancelled = false;
  const source = new ReadableStream<string>({
    start(controller) {
      input = controller;
      controller.enqueue('{"body":"Hel');
    },
    cancel() {
      cancelled = true;
    },
  });
  const stream = parseStream(source, preset);
  try {
    expect(await stream.next()).toMatchObject({
      value: { kind: "preview", outcome: { value: { body: "Hel" + suffix } } },
    });
    if (input === undefined) throw new Error("source controller must be acquired");
    input.enqueue("lo");
    expect(await stream.next()).toMatchObject({
      value: { kind: "preview", outcome: { value: { body: "Hello" + suffix } } },
    });
  } finally {
    expect((await stream.close()).ok).toBe(true);
  }
  expect(cancelled).toBe(true);
});

test("automatic byte previews preserve the completed value at every split", async () => {
  const bytes = new TextEncoder().encode('{"body":"hé\\uD83D\\uDE00llo","next":1}');
  await Promise.all(
    Array.from({ length: bytes.length + 1 }, async (_, at) => {
      const stream = parseStream([bytes.subarray(0, at), bytes.subarray(at)], STREAMING_PREVIEW);
      try {
        const completed = [];
        for await (const item of stream) if (!("kind" in item)) completed.push(item);
        expect(completed).toMatchObject([
          { ok: true, complete: true, value: { body: "hé😀llo", next: 1 } },
        ]);
      } finally {
        await stream.close();
      }
    }),
  );
});

test("the preview feature supplies its view even when a configured parser is closed", async () => {
  const parser = initParser();
  const open = createStreamParser(parser, { preview: STREAMING_PREVIEW.preview });
  try {
    expect([...open.feed('{"body":"Hel')]).toMatchObject([
      { kind: "preview", outcome: { ok: true, value: { body: "Hel" }, complete: false } },
    ]);
    expect(open.snapshot()).toMatchObject({ ok: true, value: { value: { body: "Hel" } } });
  } finally {
    open.close();
  }
  parser.close();
  const stream = parseStream(['{"body":"unread"}'], parser, { preview: STREAMING_PREVIEW.preview });
  try {
    expect(stream.snapshot()).toEqual({ ok: true, value: undefined });
    expect(await stream.next()).toMatchObject({
      done: false,
      value: { ok: false, failure: { kind: "parser-closed" } },
    });
    expect((await stream.next()).done).toBe(true);
  } finally {
    await stream.close();
  }
});
