// SPDX-License-Identifier: Apache-2.0

// What the corpus cannot express about the schema calls: option handling at the public seam (omitted,
// null, malformed, refused), the Standard JSON Schema adapter, and a JS object that contains itself.
// Behaviour shared with Rust (departures, fits, partials) lives in the corpus `schema` seeds, never here.
import { describe, expect, it } from "vitest";
import type { AzaJsonStandardJsonSchema } from "../src/index";
import { diagnostics, initParser, project, projectPartial } from "../src/index";

const required = { type: "object", required: ["a"] };

describe("project options", () => {
  it("reads omitted and null options as the defaults", () => {
    const omitted = project(required, "{}");
    expect(omitted).toEqual(project(required, "{}", null));
    expect(omitted.ok).toBe(true);
  });

  it("takes a configured parser with overrides, and a closed one fails typed", () => {
    const parser = initParser();
    const reported = project(required, "{}", parser, { diagnostics });
    expect(reported.ok && reported.diagnostics.departures.map((d) => d.kind)).toEqual(["missing"]);
    parser.close();
    const closed = project(required, "{}", parser);
    expect(!closed.ok && closed.failure.kind).toBe("parser-closed");
  });

  it("refuses malformed options and a selection, before reading input", () => {
    expect(() => project(required, "{}", { maxDepth: 0 })).toThrow(TypeError);
    // @ts-expect-error `select` makes matches, which a projection of one value never returns.
    expect(() => project(required, "{}", { select: undefined })).toThrow(TypeError);
  });
});

describe("schema reading", () => {
  it("reads a Standard JSON Schema through its input schema: per free call, once per parser", () => {
    const targets: string[] = [];
    const standard: AzaJsonStandardJsonSchema = {
      "~standard": {
        jsonSchema: {
          input: ({ target }) => {
            targets.push(target);
            return { type: "object", properties: { title: { type: "string" } } };
          },
        },
      },
    };
    const done = project(standard, '{"Title":"Hi"}');
    expect(done.ok && done.value).toEqual({ title: "Hi" });
    project(standard, "{}");
    expect(targets).toEqual(["draft-2020-12", "draft-2020-12"]);
    // A renderer projecting every chunk through one parser reads the schema once, whichever verb.
    const parser = initParser();
    project(standard, "{}", parser);
    project(standard, "{}", parser, { diagnostics });
    projectPartial(standard, { value: {} }, parser);
    expect(targets).toHaveLength(3);
  });

  it("reads an object that contains itself once, listing the loop instead of recursing forever", () => {
    const loop: Record<string, unknown> = { type: "object" };
    loop["properties"] = { child: loop };
    const done = project(loop, '{"child":{"child":1}}', { diagnostics });
    expect(done.ok && done.diagnostics.unrecognized).toEqual([
      { keyword: "schema", pointer: "/properties/child", value: "object that contains itself" },
    ]);
  });
});

// The corpus cannot hold an input this deep. A walk that recursed per level (schema reading, the fit,
// departures, the partial) would throw `RangeError` near 10 000 levels on Bun, and a union re-checked
// at every level would make the walk O(depth²) and stall. This depth catches both.
describe("a schema and value nested 20 000 deep", () => {
  const depth = 20_000;
  let schema: object = { type: "object", properties: { n: { type: "number" } } };
  for (let at = 0; at < depth; at++) {
    schema = { anyOf: [{ type: "object", properties: { a: schema }, required: ["a"] }] };
  }
  const text = `${'{"a":'.repeat(depth)}{"n":1}${"}".repeat(depth)}`;
  const options = { maxDepth: depth + 10 };

  it("projects, reports departures and renders partials without throwing", () => {
    expect(project(schema, text, options).ok).toBe(true);
    const reported = project(schema, text.slice(0, -2), { ...options, diagnostics });
    expect(reported.ok && reported.diagnostics.departures).toEqual([]);
    const cut = text.slice(0, -depth);
    const outcome = project(schema, cut, options);
    expect(outcome.ok && projectPartial(schema, outcome).kind).toBe("object");
  });
});

describe("projectPartial", () => {
  it("reads a null cut as a finished value", () => {
    expect(projectPartial(required, { value: { a: 1 }, cut: null })).toEqual({
      kind: "done",
      value: { a: 1 },
    });
  });

  // `{"a":2,"a":3` with the 3 still arriving: the cut names a second `a`, and the first is complete.
  it.each(["missing", "discarded"] as const)(
    "keeps the finished value of a name written again (%s)",
    (kind) => {
      const partial = projectPartial(required, { value: { a: 2 }, cut: { path: ["a"], kind } });
      expect(partial.kind === "object" && Object.fromEntries(partial.members)["a"]).toEqual({
        kind: "done",
        value: 2,
      });
    },
  );
});
