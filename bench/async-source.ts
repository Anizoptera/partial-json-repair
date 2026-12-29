// SPDX-License-Identifier: Apache-2.0
import { AzaJsonExactNumber } from "../src/exact-number";
import type { AsyncWorkload, WorkloadId } from "./async-cases";

const success = (value: unknown) => ({ ok: true, value, complete: true });
const position = (offset: number, unit = "utf16") => ({ offset, unit });
const span = (start: number, end: number, unit = "utf16") => ({
  start: position(start, unit),
  end: position(end, unit),
});
const match = (
  value: unknown,
  path: (string | number)[],
  range: ReturnType<typeof span>,
  selector = 0,
) => ({ value, path, valueIndex: 0, span: range, selectors: [selector] });

// Keep duplicates and their edits visible. JSON.parse alone collapses the entire workload to one member.
function dense(text: string) {
  const members = text.slice(1, -1).split("a:0 ").length - 1;
  const repairs = [];
  for (let i = 0; i < members; i++) {
    const at = position(1 + i * 4);
    if (i > 0) repairs.push({ kind: "missing-comma", at, path: [], valueIndex: 0 });
    repairs.push({ kind: "unquoted-key", at, path: [], valueIndex: 0 });
    if (i > 0) repairs.push({ kind: "duplicate-key", at, path: ["a"], valueIndex: 0 });
  }
  return {
    ...success("{" + Array.from({ length: members }, () => '"a":0 ').join(",") + "}"),
    diagnostics: {
      repairs,
      errors: [],
      counts: { repairs: repairs.length, errors: 0 },
      entriesComplete: true,
      scanComplete: true,
      scope: "all",
      confidence: 0,
      laterValues: [],
    },
  };
}

function repairedItems(text: string) {
  const result = [];
  let index = 0;
  for (let start = text.indexOf("{name:"); start >= 0; start = text.indexOf("{name:", start + 1)) {
    const array = text.indexOf("[", start);
    const close = text.indexOf("}", array);
    const path = ["items", index];
    const value = { name: close < 0 ? "fin" : "café", v: [1, 2] };
    result.push(
      match(JSON.stringify(value), path, span(start, close < 0 ? text.length : close + 1)),
      match("[1,2]", [...path, "v"], span(array, close < 0 ? text.length : close), 1),
    );
    if (close >= 0) index++;
  }
  return {
    ok: true,
    value: result,
    complete: false,
    cut: { path: ["items", index, "v", 1], kind: "number" },
  };
}

// These generated inputs contain only zeroes or the one deliberately unsafe integer.
// Preserve the spelling before a JavaScript number can round it.
function clean(text: string, nullPrototype: boolean) {
  return JSON.parse(text, (_key: string, value: unknown, context?: { source: string }) => {
    if (typeof value === "number" && !Number.isSafeInteger(value) && context)
      return new AzaJsonExactNumber(context.source);
    if (nullPrototype && typeof value === "object" && value !== null)
      Object.setPrototypeOf(value, null);
    return value;
  }) as unknown;
}

export function asyncSource({ id, input, options }: AsyncWorkload & { id: WorkloadId }) {
  const text = typeof input === "string" ? input : new TextDecoder().decode(input);
  switch (id) {
    case "clean-array":
    case "clean-bytes":
    case "nested-array":
    case "deep-long-keys":
    case "single-long-key":
    case "plain-string":
    case "escaped-string":
    case "exact-digits":
    case "ordinary-digits":
    case "nested-exact-digits":
    case "null-prototype":
      return success(clean(text, options?.nullPrototype === true));
    case "clean-repair":
      return success(text);
    case "dense-repair":
      return dense(text);
    case "reverse-edits":
      return success("[0]");
    case "selected-repair":
      return repairedItems(text);
    case "selected-repair-one":
      return success([
        match(
          JSON.stringify({ name: "café", v: [1, 2] }),
          ["keep"],
          span(text.indexOf("{name"), text.length - 1),
        ),
      ]);
    case "selected-scalar":
    case "early-selected-root":
    case "early-selected-bytes":
    case "selected-array": {
      const start = text.indexOf("keep:") + 5;
      const end = text.indexOf("}", start);
      return success([
        match(
          JSON.parse(text.slice(start, end)) as unknown,
          ["keep"],
          span(start, end, typeof input === "string" ? "utf16" : "byte"),
        ),
      ]);
    }
    case "selected-deep-path":
    case "selected-deep-literal": {
      const leaf = text.indexOf("1");
      return success([
        match(
          1,
          [...Array.from({ length: text.split('"a":').length - 1 }, () => "a"), "leaf"],
          span(leaf, leaf + 1),
        ),
      ]);
    }
    case "overlapping-exact-digits": {
      const matches = [];
      let value = clean(text, false);
      const path: string[] = [];
      for (;;) {
        matches.push(
          match(
            value,
            [...path],
            span(path.length * 5, text.length - path.length),
            path.length === 0 ? 0 : 1,
          ),
        );
        if (typeof value !== "object" || value === null || !("a" in value)) break;
        value = value.a;
        path.push("a");
      }
      return success(matches);
    }
    case "selected-spans":
    case "selected-many": {
      const start = text.indexOf("[") + 1;
      const items = Array.from({ length: (text.indexOf("]") - start + 1) / 2 }, (_, i) => {
        const range = span(start + 2 * i, start + 2 * i + 1);
        return match(id === "selected-many" ? 0 : range, ["items", i], range);
      });
      return id === "selected-many"
        ? items.map((item) => success(item))
        : { ok: true, value: items };
    }
    case "many-roots":
      return text
        .trimEnd()
        .split(" ")
        .map((root) =>
          root.endsWith("}")
            ? success({ a: 0 })
            : { ok: true, value: { a: 0 }, complete: false, cut: { path: ["a"], kind: "number" } },
        );
    case "span-string":
      return { ok: true, value: span(0, text.length) };
    case "candidate-noise":
    case "span-early-root":
      return { ok: true, value: span(text.indexOf("{"), text.lastIndexOf("}") + 1) };
    case "bounded-scalar":
      return success({ value: text.slice(text.indexOf('"') + 1, -2) });
    case "refused-root":
      return {
        ok: false,
        failure: {
          kind: "no-match",
          expected: "object",
          requiredKeys: ["missing"],
          recovered: {
            value: { ok: true, payload: text.slice(text.indexOf('"') + 1, -2) },
            complete: true,
          },
        },
      };
    case "malformed-bytes":
      return {
        ok: false,
        failure: {
          kind: "policy-refused",
          issue: {
            kind: "unparsable-span",
            at: position(0, "byte"),
            line: 1,
            column: 1,
            context: text.slice(0, 20),
            refused: "unquoted-root-string",
            path: [],
            valueIndex: 0,
          },
          recovered: { value: text, complete: true },
        },
      };
  }
  id satisfies never;
  throw new Error("Missing async source expectation for " + String(id));
}
