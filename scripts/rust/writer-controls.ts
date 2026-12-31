// SPDX-License-Identifier: Apache-2.0
import { parse, stringify } from "../../src/index";
import { FIXED_BY_BINDING } from "../../rust/js-adapters/src/engine-options.generated";
import { canonical } from "../corpus/canonical";
import { AzaJsonExactNumber } from "../../src/exact-number";
import { sourceData } from "./source-delivery";

// The tagged decoder doubles a leading # in data, including member names.
// Only unescaped tags describe a value JSON cannot carry directly.
type Data = string | number | boolean | null | Data[] | { [key: string]: Data };
const literal = (text: string) => (text.startsWith("##") ? text.slice(1) : text);

export function writerTarget(parsed: unknown) {
  const result = parsed as { ok: boolean; value?: Data } | undefined;
  if (result?.ok !== true || result.value === undefined) return undefined;
  const replaced: object[] = [];
  const path: (string | number)[] = [];
  function encode(item: Data): unknown {
    if (typeof item === "string") {
      if (!item.startsWith("#") || item.startsWith("##")) return literal(item);
      if (item === "#-0") return 0;
      if (item.startsWith("#exact:")) return new AzaJsonExactNumber(item.slice(7));
      const valueKind = item === "#nan" ? "nan" : item === "#undef" ? "undefined" : "infinity";
      if (valueKind === "infinity" && item !== "#inf" && item !== "#-inf")
        throw new Error("Unrecognized writer input " + item);
      replaced.push({ kind: "non-json-value", valueKind, path: path.slice() });
      return null;
    }
    if (item === null || typeof item !== "object") return item;
    const child = (key: string | number, value: Data) => {
      path.push(key);
      const encoded = encode(value);
      path.pop();
      return encoded;
    };
    if (Array.isArray(item)) return item.map((value, i) => child(i, value));
    const object = Object.create(null) as Record<string, unknown>;
    for (const [key, value] of Object.entries(item))
      if (key !== "#proto") object[literal(key)] = child(literal(key), value);
    return object;
  }
  const value = JSON.stringify(encode(result.value));
  return {
    value,
    output: canonical({ ok: true, value, ...(replaced.length > 0 && { replaced }) }),
  };
}

// Boundaries are measured in UTF-16 units on both routes. Deriving the
// threshold from the writer under test would let truncation move its own test.
export function writerExpectation(target: ReturnType<typeof writerTarget>, surface: string) {
  if (!target || surface !== "stringifyBelow") return target?.output;
  return canonical({
    ok: false,
    failure: { kind: "limit-reached", resource: "output", limit: target.value.length - 1 },
  });
}

// Keep repeated members in text until comparison. A host map would turn Keep
// into Resolve before the test could observe either order or lost members.
export function writerControls(
  binary: string,
  emit: (kind: string, entry: object) => void,
  blocked: Map<string, string[]>,
) {
  const text = String.raw`{"a":1,"b":"a\nb","a":3}`;
  const resolved = String.raw`{"a":3,"b":"a\nb"}`;
  const child = Bun.spawnSync([binary, text], {
    stdin: Buffer.from([...blocked.keys()].join("\n")),
    stderr: "inherit",
  });
  if (!child.success) throw new Error("Native writer controls failed");
  const lines = child.stdout.toString().trimEnd().split("\n");
  const controls = {
    duplicate_keys: "TypeScript parse resolves repeated members at their first position",
    for_writing: "A native optimization hint must preserve the encoded result",
    numbers: "A native optimization hint must preserve the encoded result",
  } satisfies Record<(typeof FIXED_BY_BINDING)[number], string>;
  emit("writer input", {
    text,
    controls,
    operation: "parse then stringify",
    fixed: FIXED_BY_BINDING,
  });
  for (const form of ["text", "bytes"]) {
    const parsed = parse(form === "text" ? text : new TextEncoder().encode(text));
    const output = parsed.ok ? stringify(parsed.value) : parsed;
    emit(output.ok && output.value === resolved ? "writer matched" : "writer differs", {
      side: "TypeScript",
      form,
      expected: resolved,
      output,
    });
    for (const duplicate_keys of ["Keep", "Resolve"]) {
      const expected = duplicate_keys === "Keep" ? text : resolved;
      for (const hint of ["none", "for_writing", "numbers"]) {
        const prefix = [form, duplicate_keys, hint, ""].join(" ");
        const index = lines.findIndex((line) => line.startsWith(prefix));
        const actual = index < 0 ? undefined : lines.splice(index, 1)[0]?.slice(prefix.length);
        emit(
          actual === undefined
            ? "missing writer"
            : actual === expected
              ? "writer matched"
              : "writer differs",
          { side: "Rust", form, duplicate_keys, hint, expected, actual },
        );
      }
    }
  }
  for (const [expected, ids] of blocked) {
    const line = lines.shift();
    const [input, actual] = line?.split("\t") ?? [];
    const source = sourceData(expected, { exact: false, nullPrototype: false });
    const sameInput = canonical(source) === input;
    const kind =
      actual === undefined || !sameInput
        ? "missing writer"
        : actual === expected
          ? "writer matched"
          : "writer differs";
    for (const id of ids)
      emit(kind, {
        id,
        side: "Rust",
        operation: "independent stringify after blocked parse",
        input,
        expected,
        actual,
      });
  }
  if (lines.length > 0) throw new Error("Unexpected native writer results");
}
