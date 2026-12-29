// SPDX-License-Identifier: Apache-2.0
import { ANY, ANY_DEPTH } from "../../src/selector";
import { canonical } from "../corpus/canonical";
import { isExactNumber } from "../../src/exact-number";
import type { AzaJsonSelectorPath } from "../../src/selector";
import type { AzaJsonIndexRange, AzaJsonSpan, AzaJsonValueTest } from "../../src/index";
import type { SourceFix } from "./source-cut";
import { sourceOffset } from "./source-spelling";

type Path = (string | number)[];
// Even in ordinary mode a numeric token can require an exact wrapper.
// Its implementation fields are never selectable source children.
function container(value: unknown): value is object {
  return value !== null && typeof value === "object" && !isExactNumber(value);
}
function passes(text: string, test: AzaJsonValueTest) {
  if ("equals" in test) return text === test.equals;
  if ("contains" in test) return text.includes(test.contains);
  if ("prefix" in test) return text.startsWith(test.prefix);
  return text.endsWith(test.suffix);
}

// Reads the bounds, never the segment's own `matches`, so it can disagree with it.
function within(index: number, range: AzaJsonIndexRange) {
  const { from, to } = range.toJSON();
  return index >= from && index < (to ?? Infinity);
}

// Evaluate each whole path independently of the incremental matcher.
function matches(pattern: AzaJsonSelectorPath, path: Path, value: unknown) {
  let offsets = [0];
  for (const step of pattern) {
    const start = offsets[0];
    if (start === undefined) return false;
    if (step === ANY_DEPTH) {
      offsets = Array.from({ length: path.length - start + 1 }, (_, i) => start + i);
      continue;
    }
    if (typeof step === "object" && step.kind === "value-match")
      return offsets.includes(path.length) && !container(value) && passes(String(value), step.test);
    offsets = offsets
      .filter((i) => {
        const key = path[i];
        return (
          key !== undefined &&
          (step === ANY ||
            step === key ||
            (typeof step === "object" &&
              (step.kind === "index-range"
                ? typeof key === "number" && within(key, step)
                : typeof key === "string" && passes(key, step.test))))
        );
      })
      .map((i) => i + 1);
  }
  return offsets.includes(path.length);
}

// Read the suite's JSONPath spelling independently of the Rust segment
// list. Visit each source location once even for overlapping descents.
function queryValues(root: unknown, query: string) {
  const steps: (typeof ANY | typeof ANY_DEPTH | number | string)[] = [];
  const tokens = /(\.\.)|\.?([A-Za-z_]\w*)|\[(\d+|\*)\]|(\*)/uy;
  if (!query.startsWith("$")) throw new Error("Missing query root " + query);
  tokens.lastIndex = 1;
  while (tokens.lastIndex < query.length) {
    const token = tokens.exec(query);
    if (!token) throw new Error("Unsupported benchmark path " + query);
    if (token[1] !== undefined) steps.push(ANY_DEPTH);
    else if (token[2] === undefined)
      steps.push(token[3] === undefined || token[3] === "*" ? ANY : Number(token[3]));
    else steps.push(token[2]);
  }
  const hits: unknown[] = [];
  const path: Path = [];
  function visit(value: unknown) {
    if (matches(steps, path, value)) hits.push(value);
    if (!container(value)) return;
    for (const [key, child] of Object.entries(value)) {
      path.push(Array.isArray(value) ? Number(key) : key);
      visit(child);
      path.pop();
    }
  }
  visit(root);
  return hits;
}

export type QueryBatch = {
  job: string;
  query: string;
  fixture: string;
  hits: string[];
  start: number;
  ok?: boolean;
};

// Each hit is a canonical value or the writer's JSON text. Retain the first
// counterexample and both totals. Matching hits can be read from the pinned file.
export function queryJudge(sameData: (actual: string, value: unknown) => boolean) {
  let active: string | undefined;
  let index = 0;
  let first: { index: number; expected?: string; actual?: string } | undefined;
  let previous: string | undefined;
  let targets: unknown[] = [];
  return ({ job, fixture, query, hits, start, ok }: QueryBatch, root: unknown) => {
    const key = fixture + ":" + query;
    if (active === undefined) {
      active = job;
      if (previous !== key) targets = queryValues(root, query);
      previous = key;
      index = 0;
      first = undefined;
    }
    if (active !== job || previous !== key || start !== index)
      throw new Error("Missing or repeated query batch " + job + " at " + index);
    const native = job.startsWith("ours-") && !job.includes("-text:");
    for (const actual of hits) {
      const target = targets[index];
      const expected =
        target === undefined ? undefined : native ? canonical(target) : JSON.stringify(target);
      if (
        expected !== actual &&
        !first &&
        (native || target === undefined || !sameData(actual, target))
      )
        first = { index, actual, ...(expected !== undefined && { expected }) };
      index++;
    }
    if (ok === undefined) return undefined;
    active = undefined;
    if (!first && index < targets.length)
      first = {
        index,
        expected: native ? canonical(targets[index]) : JSON.stringify(targets[index]),
      };
    const actual = JSON.stringify({ ok, count: index, first });
    const expected = JSON.stringify({ ok: true, count: targets.length });
    return { job, fixture, query, actual, expected };
  };
}

// The decoder owns the value. Read token widths from the source because
// escapes, exponents and negative zero need not survive serialization.
export function selectedSource(
  root: unknown,
  text: string,
  select: readonly AzaJsonSelectorPath[],
  occurrences: boolean,
  cut?: { path: Path; kind: string },
  member?: (
    path: Path,
    key: number,
    end: number,
    parent: number,
    start: number,
    order: number,
  ) => void,
  decodeOccurrence?: (text: string) => unknown,
) {
  let cursor = 0;
  let order = 0;
  const atom = /"(?:[^"\\]|\\.)*"|[^\s,}\]]+/uy;
  function advance() {
    atom.lastIndex = cursor;
    if (!atom.test(text)) throw new Error("Missing selection token at " + cursor);
    cursor = atom.lastIndex;
  }
  const found: { value: unknown; path: Path; start: number; end: number; selectors: number[] }[] =
    [];
  function space() {
    while (cursor < text.length && text[cursor]?.trim() === "") cursor++;
  }
  function walk(value: unknown, path: Path) {
    space();
    const start = cursor;
    const pending =
      cut !== undefined &&
      cut.kind !== "between" &&
      cut.path.length === path.length &&
      path.every((part, i) => cut.path[i] === part);
    // Enumerate source members, since a decoded object has already lost
    // overwritten children and may have reordered integer names.
    const array = text[cursor] === "[";
    if (array || text[cursor] === "{") {
      cursor++;
      space();
      const ranges =
        !array && !occurrences && select.length > 0
          ? new Map<string, [number, number]>()
          : undefined;
      for (let index = 0; text[cursor] !== (array ? "]" : "}"); index++) {
        if (index) {
          if (text[cursor++] !== ",") throw new Error("Missing member separator at " + cursor);
          space();
        }
        const keyStart = cursor;
        let key: number | string = index;
        if (!array) {
          advance();
          key = JSON.parse(text.slice(keyStart, cursor)) as string;
          space();
          cursor++;
        }
        const childPath = [...path, key];
        const before = found.length;
        const child: unknown =
          container(value) && Object.hasOwn(value, key) ? Reflect.get(value, key) : undefined;
        space();
        const childStart = cursor;
        const indexInSource = order++;
        walk(child, childPath);
        member?.(childPath, keyStart, cursor, start, childStart, indexInSource);
        if (typeof key === "string") {
          // Replacing an ancestor also removes its earlier descendant hits.
          const previous = ranges?.get(key);
          if (previous)
            for (let j = previous[0]; j < previous[1]; j++) found[j]?.selectors.splice(0);
          ranges?.set(key, [before, found.length]);
        }
        space();
      }
      cursor++;
    } else advance();
    // Only the occurrence route can expose a shadowed value.
    if (decodeOccurrence && path.length > 0) value = decodeOccurrence(text.slice(start, cursor));
    const selectors = select.flatMap((pattern, i) => {
      // A predicate cannot commit while the scalar can still change.
      const last = pattern.at(-1);
      if (pending && typeof last === "object" && last.kind === "value-match") return [];
      return matches(pattern, path, value) ? [i] : [];
    });
    if (selectors.length > 0) found.push({ value, path, start, end: cursor, selectors });
  }
  walk(root, []);
  if (cursor !== text.length) throw new Error("Selection traversal lost its source position");
  if (!occurrences) found.sort((a, b) => a.start - b.start);
  const at = (offset: number) => ({ offset, unit: "utf16" });
  return found
    .filter((hit) => hit.selectors.length > 0)
    .map(({ value, path, start, end, selectors }) => ({
      value,
      path,
      valueIndex: 0,
      span: { start: at(start), end: at(end) },
      selectors,
    }));
}

// A selected repair slices the corrected token, while both location
// surfaces still address the input. Synthetic closers stop at EOF.
export function selectedDeliveries(
  span: AzaJsonSpan,
  position: (offset: number) => AzaJsonSpan["start"],
  repaired: string,
  fixes: SourceFix[],
  tokens: ReturnType<typeof selectedSource>,
  report: object,
  cut?: { path: Path; kind: string },
  occurrenceReport?: (end: number) => object,
  failure?: object,
): Record<string, unknown> {
  function original(offset: number, edge: "start" | "end") {
    return position(sourceOffset(fixes, offset, edge));
  }
  const completion = cut ? { complete: false, cut } : { complete: true };
  const found = [],
    many = [],
    repairs = [],
    spans = [];
  for (const token of tokens) {
    const { start, end } = token.span;
    const range = { start: original(start.offset, "start"), end: original(end.offset, "end") };
    const match = { ...token, span: range };
    found.push(match);
    if (failure) continue;
    // Final membership can still change at a repeated path, even when
    // the earlier occurrence has closed and was delivered in full.
    const open =
      cut !== undefined &&
      (!occurrenceReport ||
        (range.end.offset === span.end.offset &&
          (cut.kind !== "missing" || match.path.length < cut.path.length))) &&
      match.path.every((part, i) => cut.path[i] === part);
    // Occurrence delivery precedes later damage. The enclosing parse
    // still owes the report over the complete requested scope.
    const atMatch = occurrenceReport && !open ? occurrenceReport(range.end.offset) : report;
    many.push({ ok: true, value: match, ...(open ? completion : { complete: true }), ...atMatch });
    repairs.push({ ...match, value: repaired.slice(start.offset, end.offset) });
    spans.push({ ...match, value: range });
  }
  if (failure) {
    // All verbs retain decoded matches on refusal, including their input
    // locations. Neither repaired substrings nor spans replace their values.
    const parse = {
      ok: false,
      failure: { ...failure, recovered: { value: found, ...completion } },
      ...report,
    };
    return { parse, repair: parse, span: parse, many: [parse] };
  }
  const parse = { ok: true, value: found, ...completion, span, ...report };
  return {
    parse,
    repair: { ...parse, value: repairs },
    span: { ok: true, value: spans, ...report },
    many,
  };
}
