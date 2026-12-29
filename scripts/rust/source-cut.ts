// SPDX-License-Identifier: Apache-2.0
import type { Row } from "../corpus/record";
import type { CorpusOptions } from "../corpus/profile";
import { sourceData } from "./source-data";
import type { Value } from "./source-data";
import { confidenceOf } from "../../src/types";
import type { AzaJsonRepair, AzaJsonSwitchableRepair } from "../../src/types";
import { isExactNumber } from "../../src/exact-number";
import { selectedDeliveries, selectedSource } from "./source-selection";
import { decodedChunks, selectedStream, type selectionState } from "./source-stream";
import { numberEdit, sourceOffset } from "./source-spelling";
import { byteOffset, decoderErrors, encodedInput } from "./source-bytes";
import { keyPolicy } from "./source-keys";
import { stoppedPrefix } from "./source-stop";
import { sourceLimits, type Loss } from "./source-limits";

type Path = (string | number)[];
// Only inspect the last slot of the innermost open container. The structural
// walk already skipped commas inside strings and finished children. Decode
// the closed prefix separately so an invalid earlier member cannot disappear.
export function pendingSlot(
  text: string,
  closer: string | undefined,
  slot: number | undefined,
  quote: number,
  escape: number,
  leading = false,
  phase: "live" | "end" = "end",
) {
  if (
    quote >= 0 &&
    escape > quote &&
    /^\\(?:u[\da-f]{0,3})?$/iu.test(text.slice(escape)) &&
    !(closer === "}" && slot !== undefined && !text.slice(slot + 1, quote).trim())
  )
    return { prefix: text.slice(0, escape), kind: "string", tail: text.slice(escape) } as const;
  if (slot === undefined || closer === undefined) return undefined;
  const comma = text[slot] === "," ? slot : undefined;
  const field = text.slice(slot + 1).trimStart();
  const offset = text.length - field.length;
  if (!field && comma !== undefined)
    return {
      prefix: text.slice(0, comma) + text.slice(comma + 1),
      kind: "between",
      comma,
    } as const;
  let token = field;
  let key: string | undefined;
  if (closer === "}") {
    if (quote === offset)
      return {
        prefix: text.slice(0, comma ?? offset),
        kind: "between",
        tail: field,
        offset,
      } as const;
    const name = /^("(?:[^"\\]|\\(?:["\\/bfnrt]|u[\da-fA-F]{4}))*")[ \t\r\n]*/u.exec(field);
    if (!name) return undefined;
    key = JSON.parse(name[0]) as string;
    token = field.slice(name[0].length);
    if (token && !token.startsWith(":")) return undefined;
    token = token.slice(1).trimStart();
  }
  const held =
    (phase === "live" && /^[+\w.-]+\\?$/u.test(token)) ||
    /^(?:no|non|ni|[-+.−]?(?:i|in)|−|[+-]?(?:\d[\d_.]*|\.\d+)(?:e[+-]?|_)|[+-]?nan\((?:i|in|ind)?)$/iu.test(
      token,
    );
  if (!held && /^(tru|fals|nul)$/u.test(token))
    return { prefix: text + (token === "nul" ? "l" : "e"), kind: "literal", tail: token } as const;
  const start = text.length - token.length;
  const before = text.slice(0, start);
  const number = held ? undefined : numberEdit(token, leading);
  if (
    !held &&
    !number &&
    /^[+.\d-][\w.+-]+$/u.test(token) &&
    !/^(?:-?\d+(?:\.\d+)?(?:e[+-]?\d+)?|[+-]?0[xob]|[+-]\.)$/iu.test(token)
  ) {
    const repair = /^[+.\de-]+$/iu.test(token) ? "invalid-number" : "unquoted-string";
    return { prefix: before + '"' + token, kind: "string", repair, start } as const;
  }
  if (number?.[1] === "invalid-number")
    return { prefix: before + '"' + token, kind: "string", repair: number[1], start } as const;
  if (number)
    return { prefix: before + number[0], kind: "number", repair: number[1], start } as const;
  // A bare word can still grow. Exclude aliases and every prefix which
  // could settle to a literal instead of a string.
  if (
    !held &&
    /^(?:#\w+|[\w�]*�[\w�]*|[a-zA-Z_][\w\p{Cf}\u0085]*(?:[\p{Zs}\t]+\w+)*|[+.-][a-z]+|\d+\P{ASCII}+|[+-]?1\.#\w+)$/iu.test(
      token,
    ) &&
    !["true", "false", "null", "none", "nil", "infinity", "nan", "undefined"].some((word) =>
      word.startsWith(token.toLowerCase()),
    )
  )
    return {
      prefix: before + '"' + token,
      kind: "string",
      repair: "unquoted-string",
      start,
    } as const;
  if (
    !held &&
    (token
      ? !/^(?:t|tr|f|fa|fal|n|nu|na|u|un|und|unde|i|in|[+.-]|[+-]\.|[+-]?0[xob]|[+-]?1\.#(?:in?|[qs]n?a?)?|[+-]?(?:0[xob])?[\da-f]+_|-?(?:0|[1-9]\d*)(?:\.\d+)?e[+-]?)$/iu.test(
          token,
        )
      : key === undefined)
  )
    return undefined;
  const prefix =
    key === undefined && comma !== undefined
      ? text.slice(0, comma) + text.slice(comma + 1, offset)
      : text.slice(0, comma ?? offset);
  return {
    prefix,
    kind: "missing",
    offset,
    key,
    comma: key === undefined ? comma : undefined,
    tail: token,
  } as const;
}
// The cut identifies the open leaf. The report identifies the insertion
// point after it (the next index for an array). Read object names from
// their source slots because decoded keys can be replaced or reordered.
function openPaths(root: Value, repaired: string, slots: number[], depth: number, end: number) {
  const path: Path = [];
  const fixes: SourceFix[] = [];
  let node = root;
  for (const slot of slots) {
    if (node === null || typeof node !== "object" || isExactNumber(node)) return undefined;
    let key: number | string;
    if (Array.isArray(node)) {
      fixes.push({ kind: "unclosed-array", offset: end, path: [...path, node.length] });
      if (path.length === depth) break;
      key = node.length - 1;
    } else {
      fixes.push({ kind: "unclosed-object", offset: end, path: path.slice() });
      if (path.length === depth) break;
      const name = /^\s*"(?:[^"\\]|\\.)*"/u.exec(repaired.slice(slot + 1))?.[0];
      if (name === undefined) return undefined;
      key = JSON.parse(name) as string;
    }
    path.push(key);
    node = Reflect.get(node, key) as Value;
  }
  return { path, fixes: fixes.reverse(), node };
}

// A frame has local token offsets, but every reported position and
// occurrence index belongs to the original input.
export type SourceRow = Row & {
  frame?: {
    input: Row;
    text: string;
    start: number;
    index: number;
    selection?: ReturnType<typeof selectionState> | undefined;
  };
};
export function position(row: SourceRow, text: string, index: number): AzaJsonRepair["at"] {
  if (row.frame) return position(row.frame.input, row.frame.text, row.frame.start + index);
  if (row.bytes !== undefined) return { offset: byteOffset(row.bytes, text, index), unit: "byte" };
  if (!row.chunks) return { offset: index, unit: "utf16" };
  // Compare in bytes only on mixed input. Counting a decoded prefix of
  // each byte chunk separately would charge a split character twice.
  const mixed = row.chunks.some((piece) => typeof piece !== "string");
  const hex =
    mixed && (text.includes("�") || text.startsWith("\uFEFF")) ? encodedInput(row) : undefined;
  let offset =
    hex === undefined
      ? mixed
        ? Buffer.byteLength(text.slice(0, index))
        : index
      : byteOffset(hex, text, index);
  let end: AzaJsonRepair["at"] | undefined;
  for (const [chunk, piece] of row.chunks.entries()) {
    const string = typeof piece === "string";
    const size = string
      ? mixed
        ? Buffer.byteLength(piece)
        : piece.length
      : piece.bytes.length / 2;
    if (size === 0) continue;
    const unit = string ? "utf16" : "byte";
    if (offset < size) {
      if (mixed && string && offset > 0)
        offset = Buffer.from(piece).subarray(0, offset).toString().length;
      return { offset, unit, chunk };
    }
    offset -= size;
    if (offset === 0) end = { offset: string ? piece.length : size, unit, chunk };
  }
  if (end) return end;
  throw new Error("Empty chunk list cannot identify a cut");
}

export function sourceCut(
  row: SourceRow,
  profile: CorpusOptions,
  text: string,
  value: Value,
  slots: number[],
  quote: number,
  repaired: string,
  pending: ReturnType<typeof pendingSlot>,
  edits: SourceFix[] = [],
  blocked = false,
) {
  const kind =
    pending?.kind ?? (quote >= 0 ? "string" : /[0-9]$/u.test(text) ? "number" : "between");
  const depth = slots.length - (kind === "between" || kind === "missing" ? 1 : 0);
  const open = openPaths(value, repaired, slots, depth, text.length);
  if (!open) return undefined;
  const { path, fixes, node } = open;
  const boundary = fixes[0];
  // A comma-joined list never had an opening bracket, so its end
  // cannot also owe a missing closing bracket.
  if (edits[0]?.kind === "missing-brackets") fixes.pop();
  if (pending?.kind === "missing") {
    if (pending.key !== undefined) path.push(pending.key);
    else if (Array.isArray(node)) path.push(node.length);
    else return undefined;
    if (boundary) boundary.path = path;
  } else if (boundary && pending?.kind === "between" && pending.tail !== undefined) {
    boundary.path = [...path, pending.tail.slice(1)];
  }
  const cut = {
    path,
    kind,
    ...(pending?.tail !== undefined && pending.tail !== "" && { text: pending.tail }),
  };
  const original = (at: number) => sourceOffset(edits, at, "start");
  if (pending?.repair)
    fixes.unshift({ kind: pending.repair, offset: original(pending.start), path });
  else if (kind === "string")
    fixes.unshift({ kind: "unclosed-string", offset: original(quote), path });
  if (pending?.comma !== undefined)
    fixes.unshift({
      kind: "trailing-comma",
      offset: original(pending.comma),
      path: boundary?.path ?? path,
    });
  if (pending?.offset !== undefined) {
    const offset = original(pending.offset);
    fixes.unshift({ kind: "dropped-member", offset, path: boundary?.path ?? path });
    // Nothing written inside the dropped slot survives as a token edit.
    edits = edits.filter((fix) => fix.offset < offset);
  }
  // An overwrite happens when its value is admitted, after the scalar
  // settles. A dropped pending member never replaces its predecessor.
  const last = edits.at(-1);
  if (last?.kind === "duplicate-key" && last.path.length === path.length && kind === "string") {
    fixes.splice(1, 0, last);
    edits = edits.slice(0, -1);
  }
  fixes.unshift(...edits);
  // A later root proves the preceding record is no longer live.
  // Keep the synthesized closer in its report, but release a settled value.
  const live = row.frame && row.frame.start + text.length < row.frame.text.length ? undefined : cut;
  // The cut names the original slot, even if policy removes it from
  // the retained object. Apply policy after locating the unfinished leaf.
  if (blocked) {
    const filtered = keyPolicy(profile, value, repaired, fixes, text.length);
    const retained = sourceData(filtered.repaired, {
      exact: profile.exactNumbers === true,
      nullPrototype: profile.nullPrototype === true,
    });
    return rootDelivery(row, profile, text, retained, filtered.repaired, filtered.fixes, live);
  }
  return rootDelivery(row, profile, text, value, repaired, fixes, live);
}

export type SourceFix = {
  kind: AzaJsonSwitchableRepair | "dangerous-key" | "width-only" | "unsafe-text";
  offset: number;
  path: Path;
  shift?: number;
};

export function rootDelivery(
  row: SourceRow,
  profile: CorpusOptions,
  text: string,
  value: Value,
  repaired: string,
  fixes: SourceFix[] = [],
  cut?: { path: Path; kind: string },
  skippedScalar?: { start: number; next: number },
) {
  const repairs: AzaJsonRepair[] = [];
  let limits: Loss[] | undefined;
  const errors: object[] = [];
  let stopped = false;
  const cap = profile.maxDiagnostics ?? Infinity;
  // Decoder locations belong to the incoming field even if the
  // retention budget removes it from the caller's result.
  const decoded = value;
  // The cut belongs to the skipped token. The result span starts at
  // the following candidate even though they share a delivery.
  let limited: Pick<AzaJsonRepair, "kind" | "at" | "path"> | undefined = skippedScalar && {
    kind: "scalar-cut" as const,
    at: position(row, text, skippedScalar.start),
    path: [],
  };
  // Only unresolved input survives a feed. Measure the raw suffix after
  // the doubtful quote, before escape decoding can shrink it.
  const buffer = profile.maxBuffer ?? Infinity;
  const chunks = row.frame?.input.chunks ?? row.chunks;
  if (
    chunks &&
    buffer >= 0 &&
    text.length > buffer &&
    profile.failFast !== true &&
    text.includes("'")
  ) {
    const feeds = decodedChunks(chunks);
    selectedSource(value, repaired, [], false, cut, (path, _key, end, _parent, start) => {
      if (repaired[start] !== '"') return;
      const offset = sourceOffset(fixes, start, "start");
      const stop = Math.min(text.length, sourceOffset(fixes, end - 1, "end"));
      const suffix = text.slice(offset + 1, stop);
      const quote = /(?<!\\)(?:\\\\)*'(?=[,:}\]])/u.exec(suffix);
      if (!quote) return;
      const replay = offset + 1 + quote.index + quote[0].length;
      let boundary = -(row.frame?.start ?? 0);
      for (const feed of feeds) {
        boundary += feed.length;
        if (boundary > replay + buffer) break;
      }
      if (boundary <= replay + buffer || boundary > stop) return;
      const at = position(row, text, offset);
      const event = { kind: "replay-cut" as const, at, path };
      limited ??= event;
      repairs.push({ ...event, valueIndex: row.frame?.index ?? 0 });
    });
  }
  if (skippedScalar && limited) repairs.unshift({ ...limited, valueIndex: 0 });
  const retained =
    (row.chunks || row.frame?.input.chunks) && !profile.select
      ? (profile.maxRetained ?? Infinity)
      : Infinity;
  const depth = profile.maxDepth ?? Infinity;
  let limitFailure: { resource: string; limit: number; at: AzaJsonRepair["at"] } | undefined;
  if (retained < repaired.length || (depth < repaired.length && depth > 0)) {
    const bounded = sourceLimits(profile, value, repaired, fixes, retained);
    if (!bounded) return undefined;
    value = bounded.value;
    if (!profile.select) repaired = bounded.written;
    for (const { kind, path, offset, discarded } of bounded.losses) {
      const at = position(row, text, offset);
      if (discarded && !bounded.stop) {
        // Descendants of a skipped subtree contribute neither slots
        // nor synthetic closers to the retained prefix.
        const below = (p: Path) => discarded.every((step, i) => p[i] === step);
        const keyLost = discarded.length > path.length;
        fixes = fixes.flatMap((f) => {
          if (!below(f.path)) return [f];
          return keyLost ? [{ ...f, path }] : [];
        });
        if (cut && below(cut.path))
          cut = keyLost
            ? { path, kind: "discarded" }
            : { path: path.slice(0, -1), kind: "between" };
      }
      if (profile.failFast !== true) {
        limited ??= { kind, at, path };
        limits = bounded.losses;
      } else if (bounded.stop) {
        cut = bounded.stop.cut;
        fixes = fixes.filter((fix) => fix.offset < bounded.stop.offset);
        limitFailure = {
          resource: "retained",
          limit: retained,
          at: position(row, text, bounded.stop.offset),
        };
        stopped = true;
      } else {
        limitFailure ??= { resource: "depth", limit: depth, at };
        const lines = text.slice(0, offset).split(/\r\n?|\n/u);
        errors.push({
          kind: "depth-budget",
          at,
          line: lines.length,
          column: (lines.at(-1)?.length ?? 0) + 1,
          context: text.slice(Math.max(0, offset - 20), offset + 20),
          refused: undefined,
          path,
          valueIndex: 0,
        });
      }
    }
  }
  // A token is recognized before its retention cost is known. Stable
  // ordering keeps its spelling repair first at the same position.
  const events = limits ? [...fixes, ...limits].toSorted((a, b) => a.offset - b.offset) : fixes;
  for (const fix of events) {
    // Escaping a raw control or apostrophe preserves the value. Strict
    // policy still refuses the spelling without naming a repair switch.
    const rawString = fix.kind === "width-only" && text[fix.offset] === '"';
    if (fix.kind === "width-only" && (!rawString || profile.repairBroken !== false)) continue;
    const at = position(row, text, fix.offset);
    if ("discarded" in fix) {
      repairs.push({ kind: fix.kind, at, path: fix.path, valueIndex: row.frame?.index ?? 0 });
      continue;
    }
    if (
      fix.kind !== "width-only" &&
      (fix.kind === "dangerous-key"
        ? profile.onDangerousKey === "drop"
        : fix.kind === "unsafe-text" || profile.recover?.[fix.kind] === true)
    )
      repairs.push({ kind: fix.kind, at, path: fix.path, valueIndex: row.frame?.index ?? 0 });
    else {
      // EOF and closing delimiters have already settled their slots.
      const exhausted = errors.length + 1 === profile.maxErrors;
      if (
        exhausted &&
        !cut &&
        !fix.kind.startsWith("unclosed-") &&
        !(
          fix.kind === "trailing-comma" &&
          /^,\s*[}\]]\s*$/u.test(text.slice(fix.offset)) &&
          !text.slice(0, fix.offset).trimEnd().endsWith(",")
        )
      ) {
        const prefix = stoppedPrefix(profile, value, repaired, fixes, fix, text);
        if (!prefix) return undefined;
        value = prefix.value;
        cut = prefix.cut;
      }
      const input = row.frame?.text ?? text;
      const offset = (row.frame?.start ?? 0) + fix.offset;
      const lines = input.slice(0, offset).split(/\r\n?|\n/u);
      errors.push({
        kind: fix.kind === "dangerous-key" ? fix.kind : "unparsable-span",
        at,
        line: lines.length,
        column: (lines.at(-1)?.length ?? 0) + 1,
        context: input.slice(Math.max(0, offset - 20), offset + 20),
        refused: fix.kind === "dangerous-key" || rawString ? undefined : fix.kind,
        path: fix.path,
        valueIndex: row.frame?.index ?? 0,
      });
      if (exhausted) {
        stopped = !(
          fix.offset === text.length ||
          (cut?.kind === "between" &&
            fix.kind === "trailing-comma" &&
            fix.offset === text.length - 1)
        );
        break;
      }
    }
  }
  // Replacement is a decoding error, never a policy refusal. Exhausting
  // the error budget can change which part of the root was retained.
  const refusalIssue = errors[0];
  const bytes = text.includes("�") && !stopped ? encodedInput(row) : undefined;
  if (bytes !== undefined) {
    const invalid = decoderErrors(bytes, text, decoded);
    if (!invalid) return undefined;
    for (const { index, ...issue } of invalid) {
      const at = position(row, text, index);
      if (row.chunks) issue.context = text.slice(Math.max(0, index - 20), index + 1);
      errors.push({ kind: "invalid-utf8", at, ...issue });
      if (errors.length === profile.maxErrors) {
        limitFailure = { resource: "errors", limit: profile.maxErrors, at };
        stopped = true;
        // A decoded key is visible before its value. A bare first array
        // item only becomes data at the second value or the closing ']'.
        const [slot] = issue.path ?? [];
        if (typeof slot === "string" && slot.includes("�")) {
          value = {};
          cut = { path: [slot], kind: "missing" };
          repairs.length = 0;
          repairs.push({
            kind: "dropped-member",
            at: position(row, text, 1),
            path: [slot],
            valueIndex: 0,
          });
          // A quoted key settles at its quote. A bare key needs the separator.
          const end = text.indexOf(":", index) + (text[1] === '"' ? 0 : 1);
          repairs.push({
            kind: "unclosed-object",
            at: position(row, text, end),
            path: [slot],
            valueIndex: 0,
          });
        } else if (typeof slot === "number" && Array.isArray(value)) {
          value = value.slice(0, slot === 0 && !text.startsWith('["') ? 2 : slot + 1);
          cut ??= { path: [], kind: "between" };
          if (!repairs.some((r) => r.kind === "unclosed-array"))
            repairs.push({
              kind: "unclosed-array",
              at: position(row, text, text.length - 1),
              path: [value.length],
              valueIndex: 0,
            });
        }
        break;
      }
    }
  }
  // Skip affects materialization only. Locate open slots and evaluate
  // policy first, while their original paths are still present.
  if (!profile.select && profile.skip && profile.skip.length > 0) {
    if (profile.skip.some((p) => p.length !== 1 || typeof p[0] !== "string")) return undefined;
    if (
      value !== null &&
      typeof value === "object" &&
      !Array.isArray(value) &&
      !isExactNumber(value)
    ) {
      const kept = { ...value };
      if (profile.nullPrototype === true) Object.setPrototypeOf(kept, null);
      for (const [key] of profile.skip) if (typeof key === "string") delete kept[key];
      value = kept;
    }
  }
  const recovered = cut ? { value, complete: false, cut } : { value, complete: true };
  // A wrong-kind candidate is skipped entirely. A rejected object is
  // still delivered as the near miss, including its damage report.
  const keys = profile.requiredKeys ?? [];
  const candidate = value;
  const object =
    candidate !== null &&
    typeof candidate === "object" &&
    !Array.isArray(candidate) &&
    !isExactNumber(candidate);
  const filtered =
    (profile.objectOnly === true || keys.length > 0) &&
    (!object || keys.some((key) => !Object.hasOwn(candidate, key)));
  if (filtered && !object && !refusalIssue) repairs.length = 0;
  // Events deliver only fresh entries. Counts and confidence describe
  // the full prefix, so an earlier entry makes this snapshot incomplete.
  const reportFor = (entries: AzaJsonRepair[], from = 0) =>
    profile.diagnostics === false || profile.diagnostics === undefined
      ? {}
      : {
          diagnostics: {
            repairs: entries.slice(from, cap),
            errors: errors.slice(0, Math.max(0, cap - entries.length)),
            counts: { repairs: entries.length, errors: errors.length },
            entriesComplete: from === 0 && entries.length + errors.length <= cap,
            scanComplete: !stopped,
            scope:
              (profile.select || (profile.skip?.length ?? 0) > 0) && profile.diagnostics !== "all"
                ? "selected"
                : "all",
            confidence: confidenceOf(entries),
            laterValues: [],
          },
        };
  const report = reportFor(repairs);
  const failure = limitFailure
    ? { kind: "limit-reached", ...limitFailure, recovered }
    : filtered && !refusalIssue
      ? { kind: "no-match", expected: "object", requiredKeys: keys, ...(object && { recovered }) }
      : refusalIssue
        ? { kind: "policy-refused", issue: refusalIssue, recovered }
        : undefined;
  const refusal = failure?.kind ?? null;
  const parseBare = failure
    ? { ok: false, failure }
    : { ok: true, ...recovered, ...(limited && { limited: [limited] }) };
  // Only unchanged roots can use their output length as a source width.
  // Insertions and replacements never move the caller's original endpoints.
  const start =
    skippedScalar?.next ??
    (fixes[0]?.kind === "comment-removed" && fixes[0].offset === 0
      ? sourceOffset(fixes, 0, "start")
      : text.length - text.trimStart().length);
  const end =
    cut || fixes.length > 0 || (limited && !skippedScalar) ? text.length : start + repaired.length;
  const span = { start: position(row, text, start), end: position(row, text, end) };
  if (profile.select) {
    let matches = selectedSource(
      value,
      repaired,
      profile.select,
      profile.occurrences === true,
      cut,
      undefined,
      profile.occurrences === true && fixes.some((f) => f.kind === "duplicate-key")
        ? (token) =>
            sourceData(token, {
              exact: profile.exactNumbers === true,
              nullPrototype: profile.nullPrototype === true,
            })
        : undefined,
    );
    if (row.frame) for (const match of matches) match.valueIndex = row.frame.index;
    if (profile.skip && profile.skip.length > 0) {
      // The selected children keep their original positions. Only a
      // selected ancestor would need a reconstructed, trimmed subtree.
      for (const skip of profile.skip) {
        if (skip.some((key) => typeof key !== "string")) return undefined;
        if (
          matches.some(
            ({ path }) => path.length < skip.length && path.every((k, i) => skip[i] === k),
          )
        )
          return undefined;
        matches = matches.filter(({ path }) => !skip.every((key, i) => path[i] === key));
      }
    }
    if (row.chunks || row.frame?.selection) {
      const deliveries = selectedStream(
        row,
        profile,
        text,
        matches,
        report,
        fixes,
        cut,
        (from, to) => reportFor(repairs.slice(0, to), from),
        failure,
      );
      return deliveries && { source: "selected stream intervals", deliveries, refusal, value };
    }
    const deliveries = selectedDeliveries(
      span,
      (offset) => position(row, text, Math.min(text.length, offset)),
      repaired,
      fixes,
      matches,
      report,
      cut,
      profile.occurrences === true
        ? (boundary) => reportFor(repairs.filter((r) => r.at.offset < boundary))
        : undefined,
      failure,
    );
    return { source: "selected source intervals", deliveries, refusal, value };
  }
  const parse = {
    ...parseBare,
    ...(profile.locations === true && refusal === null ? { span } : {}),
    ...report,
  };
  if (row.chunks && limitFailure?.resource === "retained") {
    const fed = row.chunks.map((): object[] => []);
    const { chunk } = limitFailure.at;
    if (chunk === undefined) return undefined;
    stopped = false;
    const closed = { ok: false, failure: { kind: "stream-closed" }, ...reportFor([]) };
    for (let i = chunk; i < fed.length; i++) fed[i]?.push(i === chunk ? parse : closed);
    return { source: "retained prefix", refusal, value, deliveries: { fed, ended: [closed] } };
  }
  const deliveries: Record<string, unknown> = row.chunks
    ? {
        fed: row.chunks.map(() => []),
        ended: [parse],
      }
    : {
        parse,
        parseBare,
        many: [parse],
        span: refusal === null ? { ok: true, value: span, ...report } : parse,
        repair: refusal === null ? { ...parse, value: repaired } : parse,
      };
  return {
    source: limited
      ? "bare scalar over budget"
      : cut
        ? "missing closing delimiters"
        : fixes.length > 0
          ? "source token repairs"
          : "JSON source members and number tokens",
    value,
    refusal,
    omitted: filtered && !object && !refusalIssue,
    deliveries,
  };
}
