// SPDX-License-Identifier: Apache-2.0
import type { CorpusOptions } from "../corpus/profile";
import type { Row } from "../corpus/record";
import type { selectedSource } from "./source-selection";
import { position, type SourceRow } from "./source-cut";
import type { SourceFix } from "./source-cut";
import { sourceOffset } from "./source-spelling";
import { byteText, encodedInput, wide32 } from "./source-bytes";
import { isExactNumber } from "../../src/exact-number";

type Matches = ReturnType<typeof selectedSource>;

// Count the selected tree independently of the builder's incremental
// charges. An unselected ancestor never enters the held result.
function heldUnits(value: unknown): number {
  if (typeof value === "string") return 1 + value.length;
  if (isExactNumber(value)) return 1 + value.text.length;
  if (value === null || typeof value !== "object") return 1;
  let units = 1;
  for (const [key, child] of Object.entries(value))
    units += (Array.isArray(value) ? 0 : key.length) + heldUnits(child);
  return units;
}

// A byte split delays publication until the complete character arrives.
// Malformed bytes require a separate replacement or refusal expectation.
export function decodedChunks(chunks: NonNullable<Row["chunks"]>) {
  if (chunks.every((chunk) => typeof chunk === "string")) return chunks;
  const hex = encodedInput({ chunks });
  if (hex !== undefined && wide32(hex)) {
    const text = Array.from(byteText(hex) ?? "");
    let bytes = 0;
    return chunks.map((chunk) => {
      const start = Math.floor(bytes / 4);
      bytes += typeof chunk === "string" ? Buffer.byteLength(chunk) : chunk.bytes.length / 2;
      return text.slice(start, Math.floor(bytes / 4)).join("");
    });
  }
  const decoder = new TextDecoder("utf-8", { ignoreBOM: true });
  return chunks.map((chunk) =>
    typeof chunk === "string"
      ? chunk && decoder.decode() + chunk
      : decoder.decode(Buffer.from(chunk.bytes, "hex"), { stream: true }),
  );
}

// Each snapshot describes the prefix at that feed. EOF can settle the
// last token, so even the final feed and end need distinct expectations.
export function sourceViews(
  chunks: readonly string[],
  final: unknown,
  atPrefix: (text: string) => unknown,
) {
  const views: object[] = [];
  let text = "";
  for (let i = 0; i <= chunks.length; i++) {
    const chunk = chunks[i];
    text += chunk ?? "";
    const live = i < chunks.length;
    if (live && (!text.trim() || /^[\w@+.-]+$/u.test(text.trimStart()))) {
      views.push({ ok: true, value: undefined });
      continue;
    }
    // EOF can complete a word or number. Even the last feed lacks that signal.
    const ended = live ? atPrefix(text) : final;
    if (!Array.isArray(ended)) return undefined;
    if (ended.length === 0) {
      views.push({ ok: true, value: undefined });
      continue;
    }
    const root = ended[0] as
      | {
          ok: boolean;
          failure?: { kind: string };
          value: unknown;
          valueIndex?: number;
          complete: boolean;
          limited?: object[];
          cut?: { kind: string; path: (string | number)[] };
        }
      | undefined;
    if (!root) return undefined;
    if (!root.ok) {
      if (!root.failure) return undefined;
      views.push(
        root.failure.kind === "no-json-found"
          ? { ok: true, value: undefined }
          : { ok: false, failure: root.failure },
      );
      continue;
    }
    const { value, cut } = root;
    if (live && cut?.kind === "between" && text.endsWith('"')) {
      // The next delimiter decides whether a value quote closes the string.
      const before = atPrefix(text.slice(0, -1));
      const pending = Array.isArray(before) ? (before[0] as typeof root) : undefined;
      if (pending?.cut?.kind !== "string") return undefined;
      views.push({
        ok: true,
        value: {
          value: pending.value,
          valueIndex: 0,
          complete: false,
          cut: { ...pending.cut, text: '"' },
        },
      });
      continue;
    }
    views.push({
      ok: true,
      value: {
        value,
        valueIndex: root.valueIndex ?? 0,
        complete: root.complete,
        ...(cut && { cut }),
        ...(root.limited && { limited: root.limited }),
      },
    });
  }
  return views;
}

// Exhaustion and root completion are independent. Even a refused or
// unfinished root counts, but only delivered selectors can clear unmatched.
export function summary(profile: CorpusOptions, roots: number, found: Matches = []) {
  if (profile.summary !== true) return [];
  const seen = new Set(found.flatMap((m) => m.selectors));
  const unmatched = profile.select?.flatMap((_, i) => (seen.has(i) ? [] : [i])) ?? [];
  return [{ kind: "summary", complete: true, roots, matches: found.length, unmatched }];
}

// Fragment ids and unmatched selectors span roots, while each
// delivery and its repair history belong to one candidate.
export function selectionState(chunks: NonNullable<Row["chunks"]>) {
  const delivered: Matches = [];
  return {
    batches: chunks.map((): object[] => []),
    fragments: new Array<object>(),
    tail: new Array<object>(),
    delivered,
  };
}

export function selectedStream(
  row: SourceRow,
  profile: CorpusOptions,
  text: string,
  found: Matches,
  report: object,
  fixes: SourceFix[],
  cut: { path: (string | number)[]; kind: string } | undefined,
  reportRange: (from: number, to: number) => object,
  failure?: { kind: string; issue?: object; recovered?: object },
): Record<string, unknown> | undefined {
  const chunks = row.frame?.input.chunks ?? row.chunks;
  if (!chunks) return undefined;
  const { batches, fragments, tail, delivered } = row.frame?.selection ?? selectionState(chunks);
  const rootIndex = row.frame?.index ?? 0;
  // The exclusive span end may name the next chunk. The delimiter
  // itself releases final matches in the chunk that contains it.
  const closeAt = position(row, text, Math.max(0, text.length - 1)).chunk;
  const final = [],
    growing = [],
    snapshot = [];
  const source = profile.fragments === "source";
  const fragmentMode = source || profile.fragments === true;
  const early = fragmentMode || profile.occurrences === true;
  let room = profile.maxRetained ?? Infinity;
  // A fragment consumes the diagnostics available at publication.
  // Synthetic closers are unknown until EOF, even on the final feed.
  let cursor = 0;
  let published = 0;
  const atEnd = () => reportRange(published, fixes.length);
  function through(offset: number) {
    const from = published;
    for (; cursor < fixes.length; cursor++) {
      const fix = fixes[cursor];
      if (!fix || fix.offset > offset || fix.kind.startsWith("unclosed-")) break;
      if (fix.kind !== "width-only") published++;
    }
    return reportRange(from, published);
  }
  for (const match of found) {
    const { path, selectors, value, valueIndex } = match;
    const left = sourceOffset(fixes, match.span.start.offset, "start");
    const right = Math.min(text.length, sourceOffset(fixes, match.span.end.offset, "end"));
    const start = position(row, text, left);
    const end = position(row, text, right);
    const span = { start, end };
    if (start.chunk === undefined || end.chunk === undefined) return undefined;
    // A decoded number must keep its spelling until the delimiter.
    // String fragments release their content as they leave. Final
    // selections share storage until the enclosing root settles.
    if (room >= 0 && room < Infinity) {
      if (typeof value === "number" && right - left > room) continue;
      if (!fragmentMode) {
        const cost = heldUnits(value);
        if (cost > room) continue;
        if (!early) room -= cost;
      }
    }
    if (!fragmentMode) {
      // Final matches must survive duplicate ancestors. A root container
      // closes on its last delimiter. Occurrences may leave earlier.
      const open = cut !== undefined && path.every((step, i) => cut.path[i] === step);
      const batch =
        open || (cut && profile.occurrences !== true) || closeAt === undefined
          ? tail
          : batches[profile.occurrences === true ? end.chunk : closeAt];
      if (!batch) return undefined;
      const located = { ...match, span };
      if (profile.view || (failure && !early)) final.push(located);
      if (profile.view) {
        // A live match has no settled extent. EOF supplies its final
        // span even if the input stopped before the closing delimiter.
        if (open) growing.push({ ...match, span: { start, end: start } });
        else snapshot.push(located);
      }
      const atMatch = profile.occurrences === true && !open ? through(right - 1) : report;
      if (!failure || early)
        batch.push({ ok: true, value: located, complete: !open, ...(open && { cut }), ...atMatch });
      delivered.push(match);
      continue;
    }
    if (value !== null && typeof value === "object") {
      const refused = {
        ok: false,
        failure: { kind: "non-scalar-selection", path },
        ...through(left),
      };
      fragments.push(refused);
      batches[start.chunk]?.push(refused);
      continue;
    }
    const id = delivered.length;
    delivered.push(match);
    const scalar =
      typeof value === "string" ? "string" : typeof value === "number" ? "number" : "literal";
    const pending = cut !== undefined && path.every((step, i) => cut.path[i] === step);
    const settlesAtEnd =
      pending || (cut !== undefined && right === text.length && scalar === "literal");
    const held = settlesAtEnd && !source && scalar !== "string";
    const event = (kind: string, part: object, eof = held) => ({
      ok: true,
      value: { kind, id, ...part },
      ...(eof ? atEnd() : through(kind === "start" ? left : right - 1)),
    });
    const open = event("start", { valueIndex, path, selectors, ...(!source && { scalar }) });
    const data = source ? text.slice(left, right) : String(value);
    const output = held ? tail : fragments;
    output.push(open);
    if (data) output.push(event("data", { text: data }));
    const close = event(
      "end",
      { span, ...(source && { scalar }), complete: !pending },
      settlesAtEnd,
    );
    (settlesAtEnd ? tail : fragments).push(close);
    if (held) continue;
    // A decoded number cannot start until its delimiter settles its type.
    // A value predicate may need the entire token before publishing.
    const predicate = selectors.every(
      (i) =>
        profile.select?.[i]?.some(
          (step) => typeof step === "object" && step.kind === "value-match",
        ) === true,
    );
    const immediate = !predicate && (source || scalar === "string");
    batches[immediate ? start.chunk : end.chunk]?.push(open);
    if (!settlesAtEnd) batches[end.chunk]?.push(close);
  }
  if (failure) {
    const { recovered, ...reason } = failure;
    const detail =
      early || !recovered ? reason : { ...reason, recovered: { ...recovered, value: final } };
    tail.push({ ok: false, failure: detail, ...report });
  }
  const ended = [...tail, ...summary(profile, rootIndex + 1, delivered)];
  if (fragmentMode) return { fed: fragments, boundaries: batches, ended };
  return {
    fed: batches,
    ended,
    ...(profile.view && {
      snapshot: [
        {
          ok: true,
          value: [...snapshot, ...growing],
          valueIndex: rootIndex,
          complete: !cut,
          ...(cut && { cut }),
        },
      ],
      final: [
        { ok: true, value: final, valueIndex: rootIndex, complete: !cut, ...(cut && { cut }) },
      ],
    }),
  };
}
