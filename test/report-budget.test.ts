// SPDX-License-Identifier: Apache-2.0

import { describe, expect, it } from "vitest";

import { createStreamParser, parse, parseMany, project, diagnostics } from "../src/index";

/** A root whose report overflows `CAPPED`: one `trailing-comma` repair per member. */
const CAPPED = diagnostics({ maxEntries: 1000 });
const ROOT = `[${"[1,],".repeat(1500)}]`;
const TEXT = `${ROOT}\n${ROOT}\n${ROOT}`;

const shape = (report: { repairs: readonly unknown[]; entriesComplete: boolean } | undefined) => [
  report?.repairs.length,
  report?.entriesComplete,
];

describe("maxEntries bounds each report, never the call", () => {
  it("keeps mixed repair totals and confidence when detail is omitted", () => {
    const input = `{${"a:1,a:2,".repeat(40)}b:3}`;
    const full = parse(input, { diagnostics });
    const capped = parse(input, { diagnostics: diagnostics({ maxEntries: 1 }) });
    expect(capped.ok).toBe(true);
    expect(full.ok).toBe(true);
    if (!full.ok || !capped.ok) return;
    expect(capped.value).toEqual(full.value);
    expect(capped.diagnostics?.counts).toEqual(full.diagnostics?.counts);
    expect(capped.diagnostics?.confidence).toBe(full.diagnostics?.confidence);
    expect(capped.diagnostics?.repairs).toHaveLength(1);
    expect(capped.diagnostics?.entriesComplete).toBe(false);
  });

  it("includes omitted scanner penalties when schema repairs extend a report", () => {
    const input = `{${"n:1,n:2,".repeat(12)}Title:'ok'}`;
    const schema = { type: "object", properties: { title: { type: "string" } } };
    const full = project(schema, input, { diagnostics });
    const capped = project(schema, input, { diagnostics: diagnostics({ maxEntries: 1 }) });
    expect(full.ok && capped.ok).toBe(true);
    if (!full.ok || !capped.ok) return;
    expect(capped.value).toEqual(full.value);
    expect(capped.diagnostics.counts).toEqual(full.diagnostics.counts);
    expect(capped.diagnostics.fits.length).toBeGreaterThan(0);
    expect(capped.diagnostics.confidence).toBe(full.diagnostics.confidence);
    expect(capped.diagnostics.confidence).toBeLessThan(0.5);
  });

  // `maxEntries` "caps the entries one report retains" (docs/API.md). A cap shared by the call
  // left the second and third roots of a stream or `parseMany` with empty reports.
  const expected = [
    [1000, false],
    [1000, false],
    [1000, false],
  ];

  it("in parseMany", () => {
    const reports = [...parseMany(TEXT, { diagnostics: CAPPED })].map((r) => shape(r.diagnostics));
    expect(reports).toEqual(expected);
  });

  // A per-report cap leaves each unread report up to `maxEntries` entries, so the entries count
  // toward `maxRetained` with the result they belong to (HLD: input buffering alone does not bound
  // retained reports). This root's value is a few units and its report forty entries.
  it("counts an unread report's entries toward maxRetained", () => {
    const root = `{"a":[${"/*c*/".repeat(40)}1]}`;
    const sp = createStreamParser({ diagnostics, maxRetained: 30, failFast: true });
    // Settled by the space, so the first feed completes it and leaves it unread.
    sp.feed(`${root} `);
    const items = [...sp.feed(" ")];
    expect(items.at(-1)).toMatchObject({ failure: { kind: "limit-reached", resource: "unread" } });
    // Control: the same unread root without its report fits, so the report is what crossed it.
    const plain = createStreamParser({ maxRetained: 30 });
    plain.feed(`${root} `);
    expect([...plain.feed(" ")]).toMatchObject([{ ok: true, value: { a: [1] } }]);
  });

  it("in a stream", () => {
    const sp = createStreamParser({ diagnostics: CAPPED });
    const reports: unknown[] = [];
    for (const item of [...sp.feed(TEXT), ...sp.end()])
      if (!("kind" in item)) reports.push(shape(item.diagnostics));
    expect(reports).toEqual(expected);
  });
});
