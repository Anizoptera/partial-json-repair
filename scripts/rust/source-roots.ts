// SPDX-License-Identifier: Apache-2.0
import type { Row } from "../corpus/record";
import type { CorpusOptions } from "../corpus/profile";
import type { Value } from "./source-delivery";
import { position } from "./source-cut";
import { summary } from "./source-stream";
import { reopensObject } from "./source-spelling";

type Frame = { start: number; end: number; marked: boolean; release?: number };

// A line break can establish a scalar record where the same token
// surrounded by prose on one line would be only a citation.
function scalarLines(text: string) {
  const found: Frame[] = [];
  for (const line of text.matchAll(/[^\r\n]+/gu)) {
    const body = line[0].trim();
    const start = line.index + line[0].indexOf(body);
    // A second line settles the previous scalar even if it starts
    // prose or closes a fence. Whitespace alone is still inconclusive.
    const previous = found.at(-1);
    if (body && previous && previous.release === undefined) previous.release = start;
    if (!body || /^(?:`{1,2}|```(?:jsonl?)?)$/iu.test(body)) continue;
    if (
      !/^(?:"(?:[^"\\]|\\.)*"|-?\d+(?:\.\d+)?(?:e[+-]?\d+)?|-?0x[\da-f]+|-?infinity|true|false|null)$/iu.test(
        body,
      )
    ) {
      if (found.length === 0 || !/^(?:[+-]|[a-z][a-z .]*)$/iu.test(body)) return undefined;
      continue;
    }
    found.push({ start, end: start + body.length, marked: false });
  }
  return found.length > 0 ? found : undefined;
}

// Separate adjacent containers before considering prose. A colon, quoted
// child or second item distinguishes data from a citation such as [1].
export function frames(text: string) {
  // One separator without a second candidate cannot create an array.
  if (/^(?:\d+|"(?:[^"\\]|\\.)*"),\s*$/u.test(text))
    return [{ start: 0, end: text.lastIndexOf(","), marked: false }];
  if (/[\r\n]/u.test(text) && !/[[{]/u.test(text)) {
    const lines = scalarLines(text);
    if (lines) return lines;
  }
  const beforeComment = /^([+-]?\d+|\[\d+\])\s*(?:\/\/[^\r\n]*|\/\*[^]*?\*\/)\s*$/u.exec(text)?.[1];
  if (beforeComment !== undefined) return [{ start: 0, end: beforeComment.length, marked: false }];
  const hasContainer = /[[{]/u.test(text);
  if (
    !hasContainer &&
    (/^[a-z ]+"[^"]+" [a-z ]+$/iu.test(text) ||
      /^"(?:[^"\\]|\\.)*"\s*(?:,\s*"[^"]*")?\s+[a-z]/iu.test(text) ||
      /^\d+,\s*\d+ [a-z]/iu.test(text))
  )
    return [];
  const body = text.trim();
  const comment = /^\/\/[^\n]*\n\s*/u.exec(text)?.[0];
  if (comment !== undefined && !hasContainer) {
    const scalar = text.slice(comment.length).trimEnd();
    if (/^"(?:[^"\\]|\\.)*"?$/u.test(scalar))
      return [{ start: comment.length, end: comment.length + scalar.length, marked: true }];
    if (scalar.startsWith("`")) return [];
  }
  const scalar = /^\s*([-+.\d]+|\w+)(?=\s+\/|\s+$)/u.exec(text);
  if (scalar?.[1] !== undefined && !hasContainer)
    return [{ start: text.indexOf(scalar[1]), end: scalar[0].length, marked: true }];
  if (body && body !== text && (/^[-+\d.]+$/u.test(body) || /^"(?:[^"\\]|\\[^])*"?$/u.test(body))) {
    const start = text.indexOf(body);
    return [{ start, end: start + body.length, marked: body.startsWith('"') }];
  }
  // A scalar on its own line may itself be a root. Let the same line
  // reader judge the leading records before scanning the first container.
  const first = text.search(/[[{]/u);
  const prefix = first > 0 ? text.slice(0, first) : "";
  const found: Frame[] = /[\r\n]\s*$/u.test(prefix) ? (scalarLines(prefix) ?? []) : [];
  const reasoningEnd = text.startsWith("<think>") ? text.indexOf("</think>") : -1;
  const answer = reasoningEnd < 0 ? 0 : reasoningEnd + "</think>".length;
  const skipDraft = answer > 0 && /[[{]/u.test(text.slice(answer));
  let depth = 0,
    fenced = false,
    marked = false,
    start = 0;
  for (let i = skipDraft ? answer : found.length > 0 ? first : 0; i < text.length; i++) {
    const c = text[i];
    if (depth === 0) {
      if (found.length > 0 && /^(?:`{1,2}|,\s*(?:\w*|\/)|\]|\/)\s*$/u.test(text.slice(i))) break;
      if (text.startsWith("/*", i)) {
        const end = text.indexOf("*/", i + 2);
        if (end < 0) break;
        i = end + 1;
        continue;
      }
      if (text.startsWith("//", i)) {
        const newline = text.indexOf("\n", i + 2);
        if (newline < 0) break;
        i = newline;
        continue;
      }
      if (text.startsWith("```", i)) {
        fenced = !fenced;
        i += 2;
        continue;
      }
      if (c === "{" || c === "[") {
        start = i;
        depth = 1;
        marked = fenced;
      } else if (
        (c === "," &&
          !/\s/u.test(text[i - 1] ?? "") &&
          !/\p{L}/u.test(text[i - 1] ?? "") &&
          !/^,\s*[[{]/u.test(text.slice(i))) ||
        (c === '"' && (i === 0 || !hasContainer)) ||
        (c === "'" && !/\p{L}/u.test(text[i - 1] ?? "")) ||
        (c === "/" && text[i - 1] !== "<") ||
        c === "`" ||
        c === "]" ||
        c === "}"
      )
        return undefined;
      continue;
    }
    if (c === '"' || c === "'") {
      marked = true;
      while (++i < text.length && text[i] !== c) if (text[i] === "\\") i++;
    } else if (
      c === "{" &&
      depth === 1 &&
      text[start] === "{" &&
      /,\s*[\r\n]\s*$/u.test(text.slice(start, i))
    ) {
      // After a member separator the next line's object cannot be a
      // value. Its opener settles the interrupted record before EOF.
      found.push({ start, end: i, marked: true });
      start = i;
      marked = false;
    } else if (c === ":" || c === ",") marked = true;
    else if (c === "{" || c === "[") depth++;
    else if (c === "}" && depth === 1 && reopensObject(text.slice(i + 1))) continue;
    else if ((c === "}" || c === "]") && --depth === 0) found.push({ start, end: i + 1, marked });
  }
  if (depth > 0) found.push({ start, end: text.length, marked });
  // Prose after a comma-joined list is outside the implicit array.
  const lastRoot = found.at(-1);
  if (
    lastRoot &&
    found.length > 1 &&
    found[0]?.start === 0 &&
    found.every((frame, i) => i === 0 || /^,\s*$/u.test(text.slice(found[i - 1]?.end, frame.start)))
  )
    return [{ start: 0, end: lastRoot.end, marked: true }];
  if (
    found.length === 0 ||
    (found.length === 1 && found[0]?.start === 0 && found[0].end === text.length)
  )
    return undefined;
  let last = 0;
  if (/^\s*(?:true|false|null|[+-]?[.\d][\d.eE+-]*)\s*$/mu.test(text.slice(Math.max(first, 0))))
    return undefined;
  const lines =
    found.every((frame, i) => {
      const gap = text.slice(last, frame.start);
      last = frame.end;
      return !gap.trim() && (i === 0 || /[\r\n]/u.test(gap));
    }) && !text.slice(last).trim();
  return lines ? found : found.filter((frame) => frame.marked);
}

type Root = {
  value: Value;
  deliveries: Record<string, unknown>;
  refusal: string | null;
  omitted?: boolean;
};

// One read returns the first value with later locations. Iteration owes
// every value with its own report, and shape folds exactly that sequence.
export function sourceRoots(
  row: Row,
  profile: CorpusOptions,
  text: string,
  candidates: Frame[],
  read: (part: string, start: number, index: number) => Root | undefined,
  shape: (roots: Value[]) => object,
): (Root & { source: string }) | undefined {
  // Only accepted roots contribute to more, laterValues and shape. On
  // exhaustion the first object is more useful than a wrong-kind candidate.
  const ranges: Frame[] = [];
  const accepted: Root[] = [];
  let miss: Root | undefined;
  for (const frame of candidates) {
    const result = read(text.slice(frame.start, frame.end), frame.start, accepted.length);
    if (!result) return undefined;
    if (result.refusal === "no-match") {
      if (!miss || miss.omitted === true) miss = result;
      continue;
    }
    ranges.push(frame);
    accepted.push(result);
    if (result.refusal !== null && profile.maxErrors === 1) break;
  }
  if (accepted.length === 0 && miss && row.chunks) {
    const tail = miss.deliveries.many;
    if (!Array.isArray(tail)) return undefined;
    return {
      ...miss,
      source: "root filter exhaustion",
      deliveries: {
        fed: row.chunks.map(() => []),
        ended: [...(tail as object[]), ...summary(profile, 0)],
      },
    };
  }
  if (accepted.length === 0 && miss) return { ...miss, source: "root filter exhaustion" };
  if (row.chunks && profile.select) {
    const last = accepted.at(-1);
    return last && { ...last, source: "selected stream intervals" };
  }
  const many: object[] = [],
    roots: Value[] = [];
  const spans = ranges.map(({ start, end }) => ({
    start: position(row, text, start),
    end: position(row, text, end),
  }));
  const deliveries: Record<string, unknown> = { many };
  let complete = true;
  for (const [index, result] of accepted.entries()) {
    const { parse, repair, parseBare } = result.deliveries;
    if (
      parse === null ||
      typeof parse !== "object" ||
      !("ok" in parse) ||
      repair === null ||
      typeof repair !== "object" ||
      (!profile.select && (parseBare === null || typeof parseBare !== "object"))
    )
      return undefined;
    const span = spans[index];
    const located = parse.ok === true && profile.locations === true ? { span } : {};
    const more = parse.ok === true && ranges.length > 1 ? { more: true } : {};
    if (profile.select) {
      const items = result.deliveries.many;
      if (!Array.isArray(items)) return undefined;
      many.push(...(items as object[]));
    } else many.push({ ...parse, ...located });
    roots.push(result.value);
    complete &&= "complete" in parse && parse.complete === true;
    if (index !== 0) continue;
    const report: { diagnostics?: object } = {};
    if ("diagnostics" in parse) {
      // The list of later locations has its own cap, independent of repairs.
      const first = parse.diagnostics as { entriesComplete: boolean };
      const cap = profile.maxDiagnostics ?? Infinity;
      report.diagnostics = {
        ...first,
        laterValues: spans.slice(1, 1 + cap),
        entriesComplete: first.entriesComplete && cap >= spans.length - 1,
      };
    }
    deliveries.parse = { ...parse, ...located, ...report, ...more };
    if (parseBare !== null && typeof parseBare === "object")
      deliveries.parseBare = { ...parseBare, ...more };
    deliveries.repair = { ...repair, ...located, ...report, ...more };
    deliveries.span =
      profile.select || parse.ok !== true
        ? { ...(result.deliveries.span as object), ...report, ...more }
        : { ok: true, value: span, ...report, ...more };
  }
  const value = roots[0];
  if (value === undefined) return undefined;
  if (row.chunks) {
    const fed = row.chunks.map((): object[] => []);
    const ended: object[] = [];
    for (const [i, frame] of ranges.entries()) {
      // Marked containers need one character of lookahead to rule out
      // a comma join. A citation needs the next line's candidate or EOF.
      const release =
        frame.release === undefined
          ? frame.marked && frame.end < text.length
            ? spans[i]?.end.chunk
            : spans[i + 1]?.start.chunk
          : position(row, text, frame.release).chunk;
      const item = many[i];
      const batch = release === undefined ? ended : fed[release];
      if (!item || !batch) return undefined;
      batch.push(item);
    }
    return {
      source: "source root boundaries",
      value,
      refusal: null,
      deliveries: {
        fed,
        ended: [...ended, ...summary(profile, many.length)],
        ...(profile.view && { final: [{ ...many.at(-1), valueIndex: many.length - 1 }] }),
      },
    };
  }
  if (!profile.select) deliveries.shape = { ...shape(roots), complete };
  return {
    source: "source root boundaries",
    refusal: accepted[0]?.refusal ?? null,
    deliveries,
    value,
  };
}
