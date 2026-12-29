// SPDX-License-Identifier: Apache-2.0

import { describe, expect, it } from "vitest";
import { createStreamParser, ownedView, sharedView, select } from "../src/index";
import type { AzaJsonStreamItem } from "../src/index";

// These public contracts must run unchanged against TypeScript and each forced engine.
const stream = createStreamParser;
const values = (items: Iterable<AzaJsonStreamItem>): unknown[] =>
  [...items].map((item) => {
    if ("kind" in item || !item.ok) throw new Error("Expected a recovered stream value");
    return item.value;
  });

describe("manual stream drains", () => {
  it("keeps selected matches lazy and closes their abandoned drain", () => {
    const sp = createStreamParser({ select: select([["a"], ["b"]]) });
    const pending = sp.feed('{"a":1,"b":2} {"a":3} ');
    expect(pending.next().value).toMatchObject({ ok: true, value: { value: 1, path: ["a"] } });
    pending.return?.();
    expect([...sp.end()]).toEqual([{ ok: false, failure: { kind: "stream-closed" } }]);
  });

  it.each([false, true])("preserves selected values at every split, bytes=%s", (bytes) => {
    const source = '{"a":1,"a":2,"b":"tail"} {"a":3,"b":4}';
    const input = bytes ? new TextEncoder().encode(source) : source;
    for (let split = 0; split <= input.length; split++) {
      const sp = createStreamParser({ select: select([["a"], ["b"]]) });
      const items = [
        ...sp.feed(input.slice(0, split)),
        ...sp.feed(input.slice(split)),
        ...sp.end(),
      ];
      expect(values(items)).toMatchObject([
        { value: 2, path: ["a"] },
        { value: "tail", path: ["b"] },
        { value: 3, path: ["a"] },
        { value: 4, path: ["b"] },
      ]);
    }
  });

  it("keeps queued values in order while feeds and old drains interleave", () => {
    const sp = stream();
    void sp.feed(Array.from({ length: 20 }, (_, a) => `{"a":${a}} `).join(""));
    const pending = sp.feed('{"a":20} ');
    for (let a = 0; a < 20; a++) {
      expect(pending.next().value).toMatchObject({ ok: true, value: { a } });
      void sp.feed(`{"a":${a + 21}} `);
    }
    expect(values(sp.end())).toEqual(Array.from({ length: 21 }, (_, a) => ({ a: a + 20 })));
  });

  it("scans as the drain is pulled, not when the chunk is handed over", () => {
    // One root per pull keeps the work a reader triggers bounded. An unread drain is settled only
    // when the stream next has to move: by `feed`, `end` or `snapshot`.
    const sp = stream({ view: ownedView });
    // Each root is followed by a character, which settles it: a touching comma would start a list.
    const pending = sp.feed('{"a":1} {"b":2} ');
    expect(pending.next().value).toMatchObject({ ok: true, value: { a: 1 } });
    expect(sp.snapshot()).toMatchObject({ ok: true, value: { value: { b: 2 }, complete: true } });
    expect(values(pending)).toEqual([{ b: 2 }]);
  });

  it("delivers the values of an unread feed() first, in the next iteration, exactly once", () => {
    // The HLD rule: skipping the iterator of one feed() must never lose its values or its chunk.
    const sp = stream();
    void sp.feed('{"a":1} {"b":');
    expect(values(sp.feed("2} "))).toEqual([{ a: 1 }, { b: 2 }]);
    void sp.feed('{"c":3} {"d":4}');
    expect(values(sp.end())).toEqual([{ c: 3 }, { d: 4 }]);
    expect([...sp.end()]).toEqual([{ ok: false, failure: { kind: "stream-closed" } }]);
  });

  it("delivers the rest of a half-read feed() exactly once", () => {
    const sp = stream();
    const first = sp.feed('{"a":1} {"b":2} {"c":3}');
    expect(first.next().value).toMatchObject({ ok: true, value: { a: 1 } });
    expect(values(sp.feed('{"d":4} '))).toEqual([{ b: 2 }, { c: 3 }, { d: 4 }]);
    expect(values(first)).toEqual([]);
  });

  it("shows the current value to snapshot() after an unread feed()", () => {
    const sp = stream({ view: ownedView });
    void sp.feed('{"a":1} {"b":"x');
    expect(sp.snapshot()).toMatchObject({
      ok: true,
      value: { value: { b: "x" }, valueIndex: 1, complete: false },
    });
    expect(values(sp.end())).toEqual([{ a: 1 }, { b: "x" }]);
  });

  it("drops the oldest unread values past maxRetained, and failFast stops after every held one", () => {
    // A view-only caller over endless NDJSON never reads feed(). Holding its values without a
    // bound would grow forever, so by default the oldest go and one `unread-dropped` stands where
    // they were; the newest values and the stream survive (HLD).
    const loose = stream({ maxRetained: 64 });
    for (let i = 0; i < 20; i++) void loose.feed(`{"k":"${String(i).padStart(10, "0")}"}\n`);
    const kept = [...loose.end()];
    expect(kept[0]).toMatchObject({ ok: false, failure: { kind: "unread-dropped", limit: 64 } });
    const dropped = (kept[0] as { failure: { count: number } }).failure.count;
    expect(values(kept.slice(1))).toEqual(
      Array.from({ length: 20 - dropped }, (_v, i) => ({
        k: String(i + dropped).padStart(10, "0"),
      })),
    );
    // Under failFast the stream stops instead, delivers everything it held, and names the bound.
    const sp = stream({ maxRetained: 64, failFast: true });
    for (let i = 0; i < 20; i++) void sp.feed(`{"k":"${String(i).padStart(10, "0")}"}\n`);
    const items = [...sp.end()];
    const last = items.at(-1);
    expect(last).toEqual({
      ok: false,
      failure: { kind: "limit-reached", resource: "unread", limit: 64 },
    });
    const delivered = values(items.slice(0, -1));
    expect(delivered.length).toBeGreaterThan(0);
    expect(delivered).toEqual(delivered.map((_v, i) => ({ k: String(i).padStart(10, "0") })));
    expect([...sp.end()]).toEqual([{ ok: false, failure: { kind: "stream-closed" } }]);
  });

  it("closes the stream when a drain is left early", () => {
    const sp = stream();
    for (const item of sp.feed('{"a":1} {"b":2}')) {
      expect(item).toMatchObject({ ok: true, value: { a: 1 } });
      break;
    }
    expect([...sp.end()]).toEqual([{ ok: false, failure: { kind: "stream-closed" } }]);
  });

  it("close() is idempotent, releases the input and needs no cleanup of its own", () => {
    const sp = stream();
    void Array.from(sp.feed('{"a":[1,'));
    expect(sp.close()).toEqual({ ok: true, value: undefined });
    expect(sp.close()).toEqual({ ok: true, value: undefined });
    expect([...sp.feed("2]}")]).toEqual([{ ok: false, failure: { kind: "stream-closed" } }]);
    expect([...sp.end()]).toEqual([{ ok: false, failure: { kind: "stream-closed" } }]);
  });

  it("discards abandoned deliveries and preserves the first explicit close result", () => {
    const sp = createStreamParser();
    sp.feed('{"a":1} {"b":2}');
    const deliveries = sp.feed('{"c":3}');
    expect(deliveries.next()).toMatchObject({ value: { ok: true, value: { a: 1 } } });
    const first = sp.close();
    expect(sp.close()).toBe(first);
    expect(deliveries.next()).toEqual({ done: true, value: undefined });
    expect([...sp.end()]).toMatchObject([{ ok: false, failure: { kind: "stream-closed" } }]);
  });

  it("keeps the view after close(), so an abandoned stream is still readable", () => {
    // A caller who leaves early — a timeout, a user navigating away — still wants what arrived.
    // Nothing about closing invalidates the recorded root, and refusing would lose data for nothing.
    const sp = createStreamParser({ view: sharedView });
    void Array.from(sp.feed('{"a":1,"b":"he'));
    const open = sp.snapshot();
    sp.close();
    expect(sp.snapshot()).toEqual(open);
    expect([...sp.feed("llo")]).toEqual([{ ok: false, failure: { kind: "stream-closed" } }]);
  });

  it("stops a drain that is open when close() is called", () => {
    const sp = stream();
    const pending = sp.feed('{"a":1} {"b":2}');
    expect(pending.next().value).toMatchObject({ ok: true, value: { a: 1 } });
    sp.close();
    expect(values(pending)).toEqual([]);
  });

  it.each(["return", "throw"] as const)("closes an unstarted drain on %s", (exit) => {
    const sp = createStreamParser();
    const pending = sp.feed('{"a":1} {"b":2}');
    if (exit === "return") pending.return?.();
    else {
      const cause = new Error("consumer stopped");
      expect(() => pending.throw?.(cause)).toThrow(cause);
    }
    expect([...sp.end()]).toEqual([{ ok: false, failure: { kind: "stream-closed" } }]);
  });

  it("discards unread terminal deliveries when their drain is returned before its first pull", () => {
    const sp = createStreamParser({ maxRetained: 64, failFast: true });
    for (let i = 0; i < 20; i++) void sp.feed(`{"k":"${String(i).padStart(10, "0")}"}\n`);
    const pending = sp.end();
    pending.return?.();
    expect([...sp.end()]).toEqual([{ ok: false, failure: { kind: "stream-closed" } }]);
  });
});
