// SPDX-License-Identifier: Apache-2.0
// test-scope: private-modules

import { expect, it } from "vitest";
import { diagnostics, parse } from "../src/index";
import { Builder } from "../src/builder";
import { LexicalWindow } from "../src/lexical-window";

it("does not build unrequested UTF-8 error contexts or bypass their budget", () => {
  const input = new Uint8Array([123, 34, 97, 34, 58, 34, 255, 255, 255, 34, 125]);
  // eslint-disable-next-line typescript/unbound-method -- Preserve the method for explicit receiver calls and restoration.
  const locate = LexicalWindow.prototype.locate;
  let contexts = 0;
  // Count real context construction, not elapsed time: reports are optional even for bad bytes.
  LexicalWindow.prototype.locate = function (...args) {
    if (args[0] === "invalid-utf8") contexts++;
    return locate.call(this, ...args);
  };
  try {
    expect(parse(input)).toEqual({ ok: true, value: { a: "���" }, complete: true });
    expect(contexts).toBe(0);
    const stopped = parse(input, { maxErrors: 1 });
    expect(stopped).toMatchObject({
      ok: false,
      failure: {
        kind: "limit-reached",
        resource: "errors",
        at: { offset: 6, unit: "byte" },
        recovered: { complete: false },
      },
    });
    expect(contexts).toBe(0);
    const reported = parse(input, { diagnostics });
    expect(reported).toMatchObject({ ok: true, value: { a: "���" } });
    expect(
      reported.diagnostics.errors.map((error) => [error.kind, error.at.offset, error.path]),
    ).toEqual([
      ["invalid-utf8", 6, ["a"]],
      ["invalid-utf8", 7, ["a"]],
      ["invalid-utf8", 8, ["a"]],
    ]);
    expect(contexts).toBe(3);
    // Requesting explanations must not change where the same error budget stops recovery.
    const { diagnostics: report, ...reportedStop } = parse(input, { maxErrors: 1, diagnostics });
    expect(report.counts.errors).toBe(1);
    expect(stopped).toEqual(reportedStop);
  } finally {
    LexicalWindow.prototype.locate = locate;
  }
});

it("builds issue paths only for the refusal and retained report entries", () => {
  // Observe the real path walk: extra refusals must not allocate paths merely to count them.
  // eslint-disable-next-line typescript/unbound-method -- Restore the actual method after counting its calls.
  const path = Builder.prototype.path;
  let paths = 0;
  Builder.prototype.path = function (...args) {
    paths++;
    return path.call(this, ...args);
  };
  try {
    const input = "{\"a\":['x','y','z']}";
    const recover = { "single-quote": false };
    const plain = parse(input, { recover });
    expect(plain).toMatchObject({
      ok: false,
      failure: { kind: "policy-refused", issue: { path: ["a", 0] } },
    });
    expect(paths).toBe(1);
    for (const maxEntries of [1, 2, 3]) {
      paths = 0;
      const reported = parse(input, { recover, diagnostics: diagnostics({ maxEntries }) });
      const { diagnostics: report, ...reading } = reported;
      expect(reading).toEqual(plain);
      expect(report.counts.errors).toBe(3);
      expect(report.errors).toHaveLength(maxEntries);
      expect(paths).toBe(maxEntries);
    }
  } finally {
    Builder.prototype.path = path;
  }
});
