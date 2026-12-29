// SPDX-License-Identifier: Apache-2.0
import { confidenceOf } from "../../src/types";
import { canonical } from "../corpus/canonical";
import type { SourceFix } from "./source-cut";
import { literalValue, sourceData } from "./source-delivery";
import { sourceSpelling } from "./source-spelling";

// The invalid file joins independent samples inside one array. Its last
// block comment consumes the rest, including the apparent closing bracket.
function interrupted(text: string) {
  const fixes: SourceFix[] = [];
  let cursor = 0;
  for (const [needle, kind, ...path] of [
    [",null", "trailing-comma", 0, 0],
    [",\n]", "trailing-comma", 1, 0],
    ["false", "missing-comma", 2, 1],
    ["/*", "comment-removed", 3],
    [",", "trailing-comma", 3],
    ["//", "comment-removed", 3],
    [",", "trailing-comma", 3],
    ["/*", "comment-removed", 4],
  ] as const) {
    const offset = text.indexOf(needle, cursor);
    if (offset < 0) throw new Error("Missing JSON5 sample " + needle);
    fixes.push({ offset, kind, path });
    cursor = offset + needle.length;
  }
  if (text.includes("*/", cursor))
    throw new Error("JSON5 comment no longer consumes the remaining samples");
  // An unfinished container closes at the end of its extent, before trailing layout.
  fixes.push({ kind: "unclosed-array", offset: text.trimEnd().length, path: [4] });
  return { fixes, repaired: "[[null],[],[true,false],true]" };
}

// Decode scalar tokens separately. Parsing the whole array into JS objects
// would erase repeated keys that the Rust default reader must keep.
function tokens(text: string, source?: { text: string; fixes: SourceFix[] }) {
  // Only edits at literal positions turn null back into a decoded value.
  // Ordinary nulls and quoted spellings must survive either operation.
  const literals = new Map<number, string>();
  if (source) {
    let shift = 0;
    for (const fix of source.fixes) {
      if (fix.kind === "non-json-literal") {
        const token = source.text.slice(fix.offset, fix.offset + "null".length - (fix.shift ?? 0));
        literals.set(fix.offset + shift, canonical(literalValue(token)));
      }
      shift += fix.shift ?? 0;
    }
  }
  const scalar = /"(?:[^"\\]|\\.)*"|null|-?\d+(?:\.\d+)?(?:[eE][+-]?\d+)?|\s+/gu;
  return text.replaceAll(scalar, (token, offset: number) => {
    if (token.trim() === "") return "";
    if (token === "null") return literals.get(offset) ?? token;
    return canonical(sourceData(token, { exact: false, nullPrototype: false }));
  });
}

export function damagedBenchmark(job: string, text: string, actual: string) {
  const [subject, fixture] = job.split(":");
  if (subject !== "ours-reported" && fixture?.startsWith("file/json5-") !== true) return undefined;
  const cut = fixture === "file/json5-invalid";
  const source = cut ? interrupted(text) : sourceSpelling(text.trimEnd());
  if (!source) throw new Error("Missing damaged source edits for " + job);
  const completion = cut
    ? { complete: false, cut: { path: [], kind: "between" } }
    : { complete: true };
  // These adapters deliver only text. Completion belongs to our reply
  // envelope and must still be checked where the caller receives it.
  const textOnly = subject === "llm_json-repair" || subject === "jsonrepair-rs";
  const repair = textOnly || subject === "ours-repair";
  const value = tokens(source.repaired, repair ? undefined : { text, fixes: source.fixes });
  let report = "";
  if (subject === "ours-reported") {
    let bytes = 0,
      last = 0;
    const repairs = source.fixes.flatMap(({ kind, offset, path }) => {
      // The native default keeps every member. Only Resolve diagnoses
      // replacement. The token comparison above still owes every occurrence.
      if (kind === "width-only" || kind === "duplicate-key") return [];
      bytes += Buffer.byteLength(text.slice(last, offset));
      last = offset;
      return { kind, at: { offset: bytes, unit: "byte" as const }, path, valueIndex: 0 };
    });
    report =
      ',"diagnostics":' +
      canonical({
        repairs,
        errors: [],
        counts: { repairs: repairs.length, errors: 0 },
        entriesComplete: true,
        scanComplete: true,
        scope: "all",
        confidence: confidenceOf(repairs),
        laterValues: [],
      });
  }
  const expected = textOnly
    ? '{"ok":true,"value":' + value + "}"
    : '{"ok":true,"value":' + value + "," + canonical(completion).slice(1, -1) + report + "}";
  if (repair) {
    const result = JSON.parse(actual) as { value?: string };
    if (typeof result.value === "string") {
      try {
        JSON.parse(result.value);
        const content = tokens(result.value);
        actual = actual.replace(JSON.stringify(result.value), () => content);
      } catch (error) {
        if (!(error instanceof SyntaxError)) throw error;
      }
    }
  }
  return { expected, matched: actual === expected };
}
