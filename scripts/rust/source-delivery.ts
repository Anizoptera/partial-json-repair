// SPDX-License-Identifier: Apache-2.0
import type { Row } from "../corpus/record";
import type { ContractHeader } from "../corpus/selectors";
import { DANGEROUS_KEY_NAMES } from "../../src/builder";
import { isExactNumber } from "../../src/exact-number";
import { decodeSource, sourceData } from "./source-data";
import type { Representation, Value } from "./source-data";
export { sourceData, type Value } from "./source-data";
import { sourceViews, summary, selectionState } from "./source-stream";
import { pendingSlot, position, rootDelivery, sourceCut } from "./source-cut";
import type { SourceFix } from "./source-cut";
import { sourceOffset, sourceSpelling, unfinishedRoot } from "./source-spelling";
import { frames, sourceRoots } from "./source-roots";
import { keyPolicy } from "./source-keys";
import { safeString } from "./source-strings";

function cleanReport(profile: Profile, scope = "all", scanComplete = true) {
  if (profile.diagnostics === false || profile.diagnostics === undefined) return {};
  return {
    diagnostics: {
      repairs: [],
      errors: [],
      counts: { repairs: 0, errors: 0 },
      entriesComplete: true,
      scanComplete,
      scope,
      confidence: 1,
      laterValues: [],
    },
  };
}

// Prose withdraws tentative scalars and markless containers. A bare prefix
// alone does not establish a candidate, even when selection is requested.
export function sourceAbsence(row: Row, profile: ContractHeader["profiles"][number], text: string) {
  const body = text.trim();
  if (
    body &&
    !/^`{1,2}$/u.test(body) &&
    !/^(?:\/\*(?:(?!\*\/)[^])*\*\/)+(?:\/\*(?:(?!\*\/)[^])*)?$/u.test(body) &&
    !/^(?:`{3}\w*|<\w*>?[^<{[]*|[\d.]+\s+\w+|[\w ]+\s+"[^"]*"?|[\w ]+,)$/u.test(body) &&
    !unfinishedRoot(body) &&
    !/^[a-z]+(?:[ \t]+[a-z]+)+$/iu.test(body) &&
    !/^(?:\.+|\{{2,}\w*\}*|,[^[{]*|\[\d+\]\]+\s+\w+)$/u.test(body) &&
    !/^'[^']*'\w+'$/u.test(body) &&
    !/^<\w+>[^<{[]*<\/\w+>$/u.test(body) &&
    !/^(?:\/\/[^\r\n]*|\/\*(?:(?!\*\/)[^])*(?:\*\/)?)$/u.test(body)
  )
    return undefined;
  return emptyDelivery(row, profile, text, { kind: "no-json-found" });
}

function emptyDelivery(
  row: Row,
  profile: Profile,
  text: string,
  reason:
    | { kind: "no-json-found" }
    | { kind: "limit-reached"; resource: "scalar"; limit: number; at: ReturnType<typeof position> },
) {
  const refusal = reason.kind;
  const complete = refusal === "no-json-found";
  const parseBare = { ok: false, failure: reason };
  const failure = { ...parseBare, ...cleanReport(profile, "all", complete) };
  const deliveries: Record<string, unknown> = row.chunks
    ? { fed: row.chunks.map(() => []), ended: [failure, ...summary(profile, 0)] }
    : {
        parse: failure,
        parseBare,
        repair: failure,
        span: failure,
        many: [failure],
        shape: {
          values: 0,
          omitted: 0,
          complete,
          paths: [{ path: [], count: 0, types: [], arrayLength: null }],
        },
      };
  if (row.chunks && (profile.fragments === true || profile.fragments === "source")) {
    deliveries.boundaries = deliveries.fed;
    deliveries.fed = [];
  }
  if (row.chunks && profile.view && text.trim() === "")
    deliveries.views = Array.from({ length: row.chunks.length + 1 }, () => ({
      ok: true,
      value: undefined,
    }));
  return {
    source: complete ? "no root candidate" : "bare scalar over budget",
    refusal,
    deliveries,
  };
}

// Each colon outside a string in a JSON document introduces one member.
// A count lost on decode exposes even differently escaped duplicate keys.
function sourceLayout(text: string) {
  const closers: string[] = [];
  const slots: number[] = [];
  let escape = -1;
  let members = 0;
  let join: number | undefined;
  let unmatched: number | undefined;
  let depth = 0;
  let numbers = false;
  let quote = -1;
  let quoted = false;
  for (let i = 0; i < text.length; i++) {
    const c = text[i];
    if (c === '"') {
      quoted = !quoted;
      quote = quoted ? i : -1;
    } else if (quoted && c === "\\") {
      escape = i++;
    } else if (!quoted && (c === "{" || c === "[")) {
      closers.push(c === "{" ? "}" : "]");
      slots.push(i);
      depth = Math.max(depth, closers.length);
    } else if (!quoted && c !== undefined && c >= "0" && c <= "9") numbers = true;
    else if (!quoted && c === ":") members++;
    else if (!quoted && c === ",") {
      if (slots.length > 0) slots[slots.length - 1] = i;
      else if (join === undefined && i > 0 && !/\s/u.test(text[i - 1] ?? "")) join = i;
    } else if (!quoted && (c === "}" || c === "]")) {
      if (closers.length === 0) unmatched = i;
      closers.pop();
      slots.pop();
    }
  }
  return {
    join,
    unmatched,
    closers,
    quote,
    depth,
    numbers,
    members,
    escape,
    slots,
  };
}

// Group source children by key or array position class. This counts every
// occurrence without trusting either package's shape traversal.
function shape(roots: Value[]) {
  const paths: unknown[] = [];
  function visit(values: Value[], path: (string | null)[]) {
    const counts = new Map<string, number>();
    const children = new Map<string, Value[]>();
    const items: Value[] = [];
    let max = 0,
      min = Infinity;
    for (const value of values) {
      const type =
        value === null
          ? "null"
          : Array.isArray(value)
            ? "array"
            : isExactNumber(value)
              ? "number"
              : typeof value;
      counts.set(type, (counts.get(type) ?? 0) + 1);
      if (Array.isArray(value)) {
        min = Math.min(min, value.length);
        max = Math.max(max, value.length);
        for (const item of value) items.push(item);
      } else if (value !== null && typeof value === "object" && !isExactNumber(value)) {
        for (const [key, child] of Object.entries(value)) {
          const group = children.get(key) ?? [];
          group.push(child);
          children.set(key, group);
        }
      }
    }
    const types = ["object", "array", "string", "number", "boolean", "null", "undefined"]
      .filter((key) => counts.has(key))
      .map((key) => [key, counts.get(key)]);
    paths.push({
      path,
      count: values.length,
      types,
      arrayLength: min === Infinity ? null : [min, max],
    });
    if (items.length > 0) visit(items, [...path, null]);
    for (const key of [...children.keys()].toSorted())
      visit(children.get(key) ?? [], [...path, key]);
  }
  visit(roots, []);
  return { values: roots.length, omitted: 0, complete: true, paths };
}

type Delivery = {
  source: string;
  refusal: string | null;
  deliveries: Record<string, unknown>;
  exactText?: string;
};
type Profile = ContractHeader["profiles"][number];

// Count source units before interpreting or rounding a bare token.
// Only an independently readable next container proves what survives.
export function scalarOverflow(row: Row, profile: Profile, text: string, limit: number) {
  if (
    profile.select ||
    (profile.skip?.length ?? 0) > 0 ||
    profile.objectOnly === true ||
    (profile.requiredKeys?.length ?? 0) > 0
  )
    return undefined;
  const first = /^[ \n\r\t]*([+\-.\w]+)(?=[ \n\r\t]|$)/u.exec(text);
  const token = first?.[1];
  if (!first || token === undefined || token.length <= limit) return undefined;
  const start = first[0].length - token.length;
  const rest = text.slice(first[0].length).trimStart();
  // Detection discards a prose word along with its tentative errors.
  if (rest && !/^[{[]/u.test(rest)) return undefined;
  if (rest && !/[\r\n]/u.test(text.slice(first[0].length, text.length - rest.length)))
    return undefined;
  if (profile.failFast === true) {
    const result = emptyDelivery(row, profile, text, {
      kind: "limit-reached",
      resource: "scalar",
      limit,
      at: position(row, text, start),
    });
    if (row.chunks) {
      const { chunk } = position(row, text, start + limit);
      if (chunk === undefined) return undefined;
      const closed = { ok: false, failure: { kind: "stream-closed" }, ...cleanReport(profile) };
      const failure = result.deliveries.ended;
      result.deliveries.fed = row.chunks.map((_, i) =>
        i < chunk ? [] : i === chunk ? failure : [closed],
      );
      result.deliveries.ended = [closed];
    }
    return result;
  }
  const root = rest.trimEnd();
  if (!root) return emptyDelivery(row, profile, text, { kind: "no-json-found" });
  const source = inspectSource(root);
  if (!source || source.edits || source.suffix) return undefined;
  return sourceDelivery(row, profile, text, source, { start, next: text.length - rest.length });
}

export function literalValue(token: string) {
  if (token.toLowerCase().startsWith("undef")) return undefined;
  if (/nan|ind/iu.test(token)) return NaN;
  return /^[-−]/u.test(token) ? -Infinity : Infinity;
}

function inspectSource(
  text: string,
  leading = false,
  phase: "live" | "end" = "end",
  safe = false,
  guessEnd = false,
) {
  let edits = sourceSpelling(text, leading, safe, guessEnd);
  // A delimiter can still turn a live extension into an ordinary word.
  // Defer this last token even if EOF would admit it as a literal.
  if (phase === "live" && edits) {
    const tail = /[[,:]\s*([+\w.-]+\\?)$/u.exec(text)?.[1];
    if (tail !== undefined && edits.fixes.some((f) => f.offset >= text.length - tail.length)) {
      edits = sourceSpelling(text.slice(0, -tail.length), leading, safe, guessEnd);
      if (edits) edits.repaired += tail;
    }
  }
  let original = edits?.repaired ?? text;
  let layout = sourceLayout(original);
  // Only a comma at depth zero can join roots. Decoding the wrapped
  // sequence below still has to establish a complete list of values.
  if (!edits && layout.join !== undefined) {
    const offset = text.length - text.slice(layout.join + 1).trimStart().length;
    if (offset === text.length) return undefined;
    // A final separator keeps the implicit list open. The ordinary
    // pending-slot logic then owns both its cut and its trailing comma.
    const fixes: SourceFix[] = [{ kind: "missing-brackets", offset, path: [] }];
    const prior = text.slice(0, layout.join);
    if (prior.startsWith("[") && prior.endsWith("]") && text[layout.unmatched ?? -1] === "]") {
      original = prior.slice(0, -1) + text.slice(layout.join);
      const list = decodeSource(original, layout.members, { exact: false, nullPrototype: false });
      if (!Array.isArray(list?.value)) return undefined;
      fixes.push({
        kind: "premature-close",
        offset: prior.length - 1,
        path: [list.value.length],
        shift: -1,
      });
    } else {
      original =
        "[" +
        text +
        (layout.closers.length > 0 || layout.quote >= 0 || original.trimEnd().endsWith(",")
          ? ""
          : "]");
      const nested = sourceSpelling(original, leading, safe, guessEnd);
      if (nested) {
        original = nested.repaired;
        for (const fix of nested.fixes) fixes.push({ ...fix, offset: fix.offset - 1 });
        fixes.sort((a, b) => a.offset - b.offset);
      }
    }
    edits = { repaired: original, fixes };
    layout = sourceLayout(original);
  }
  const { quote, closers, depth, numbers } = layout;
  const pending =
    edits && "openWord" in edits && typeof edits.openWord === "number"
      ? ({
          prefix: original,
          kind: "string",
          repair: "unquoted-string",
          start: edits.openWord,
        } as const)
      : edits && "literalTail" in edits && typeof edits.literalTail === "string"
        ? ({ prefix: original, kind: "literal", tail: edits.literalTail } as const)
        : pendingSlot(
            original,
            closers.at(-1),
            layout.slots.at(-1),
            quote,
            layout.escape,
            leading,
            phase,
          );
  const candidate = pending?.prefix ?? original;
  const { members, slots } = candidate === original ? layout : sourceLayout(candidate);
  const suffix =
    ((quote >= 0 && pending?.kind !== "between") || pending?.kind === "string" ? '"' : "") +
    closers.toReversed().join("");
  // Only the representation affects decoding. Reuse even a failed decode,
  // but never carry a decision about limits or permitted repairs across calls.
  const literals = edits?.fixes.filter((fix) => fix.kind === "non-json-literal");
  // The host decoder retains the last value at the first key position.
  // Only discount explicitly witnessed duplicates. Their written tokens
  // remain distinct, so a resolved tree cannot supply occurrence spans.
  const dropped =
    pending?.offset === undefined
      ? Infinity
      : sourceOffset(edits?.fixes ?? [], pending.offset, "start");
  const duplicates =
    edits?.fixes.filter((fix) => fix.kind === "duplicate-key" && fix.offset < dropped).length ?? 0;
  if (duplicates > 0 && (literals?.length ?? 0) > 0) return undefined;
  let decoded:
    | (Representation & { extensions: boolean; data: ReturnType<typeof decodeSource> })
    | undefined;
  const read = (
    { exact, nullPrototype }: Representation,
    extensions: boolean,
    filtered?: string,
  ) => {
    if (
      filtered !== undefined ||
      decoded?.exact !== exact ||
      decoded.nullPrototype !== nullPrototype ||
      decoded.extensions !== extensions
    ) {
      // Replacing an entire object removes its children too. Counting
      // surviving keys cannot recover the number of source members.
      const data = decodeSource(
        filtered ?? candidate + suffix,
        filtered !== undefined || duplicates ? undefined : members,
        {
          exact,
          nullPrototype,
        },
      );
      // Repair writes null. Parsing owes the actual literal, or its
      // original spelling when refused. A reviver would delete undefined.
      if (data && literals)
        literalLoop: for (const { offset, shift, path } of literals) {
          const token = text.slice(offset, offset + "null".length - (shift ?? 0));
          const key = path.at(-1);
          const literal = extensions ? literalValue(token) : token;
          if (key === undefined) {
            data.value = literal;
            continue;
          }
          let parent: unknown = data.value;
          for (const step of path.slice(0, -1)) {
            if (parent === null || typeof parent !== "object" || !Object.hasOwn(parent, step)) {
              if (filtered !== undefined) continue literalLoop;
              return undefined;
            }
            parent = Reflect.get(parent, step);
          }
          if (parent === null || typeof parent !== "object" || !Object.hasOwn(parent, key)) {
            if (filtered !== undefined) continue;
            return undefined;
          }
          Reflect.set(parent, key, literal);
        }
      if (filtered !== undefined) return data;
      decoded = { exact, nullPrototype, extensions, data };
    }
    return decoded.data;
  };
  return {
    edits,
    candidate,
    quote,
    slots,
    depth,
    numbers,
    suffix,
    read,
    pending,
  };
}

type Source = NonNullable<ReturnType<typeof inspectSource>>;

// The recorder groups settings by input. Keep only the current source.
export function sourceReader() {
  let previous: string | undefined;
  let numeric = false;
  let cleaning = false;
  let guessing = false;
  let source: Source | undefined;
  let ranges: ReturnType<typeof frames> | null = null;
  return (row: Row, profile: Profile, text: string, chunks?: readonly string[]) => {
    const leading = profile.recover?.["leading-zero-number"] === true;
    const safe = profile.safeText === true;
    const guessEnd = profile.recover?.["guessed-string-end"] === true;
    if (text !== previous || numeric !== leading || safe !== cleaning || guessing !== guessEnd) {
      previous = text;
      numeric = leading;
      cleaning = safe;
      guessing = guessEnd;
      source = inspectSource(text, leading, "end", safe, guessEnd);
      ranges = null;
    }
    let result =
      (profile.view && chunks ? sourceAbsence(row, profile, text) : undefined) ??
      (source && sourceDelivery(row, profile, text, source));
    if (!result) {
      if (ranges === null) ranges = frames(text);
      const selection = row.chunks && profile.select ? selectionState(row.chunks) : undefined;
      if (ranges?.length === 0)
        result = emptyDelivery(row, profile, text, { kind: "no-json-found" });
      else if (ranges)
        result = sourceRoots(
          row,
          profile,
          text,
          ranges,
          (part, start, index) => {
            const inner = inspectSource(part, leading, "end", safe, guessEnd);
            // Search edits precede the root span. A frame's offsets
            // are relative to its start, including those in the preamble.
            if (inner && index === 0 && start > 0) {
              const prefix = text.slice(0, start);
              const kind = prefix.startsWith("\uFEFF")
                ? "bom-removed"
                : prefix.startsWith("//")
                  ? "comment-removed"
                  : /^[^\S\r\n\t ]/u.test(prefix)
                    ? "non-json-whitespace"
                    : undefined;
              if (kind) {
                inner.edits ??= { repaired: part, fixes: [] };
                inner.edits.fixes.unshift({ kind, offset: -start, path: [] });
              }
            }
            const single = {
              id: row.id,
              p: row.p,
              observed: row.observed,
              text: part,
              frame: { input: row, text, start, index, selection },
            };
            const root = inner && sourceDelivery(single, profile, part, inner);
            return root && "value" in root ? root : undefined;
          },
          shape,
        );
    }
    if (result && profile.view && chunks) {
      const snapshot = (d: Record<string, unknown>) => d.snapshot ?? d.ended;
      const views = sourceViews(
        chunks,
        result.deliveries.final ?? result.deliveries.ended,
        (prefix) => {
          if (sourceAbsence(row, profile, prefix)) return [];
          const partial = inspectSource(prefix, leading, "live", safe, guessEnd);
          const view = partial && sourceDelivery(row, profile, prefix, partial);
          if (view) return snapshot(view.deliveries);
          // A snapshot names the current root even if earlier roots
          // were released. Keep its stream coordinates and root index.
          const parts = frames(prefix);
          const last = parts?.at(-1);
          const held =
            last && last.end === prefix.length && /^[+\w.-]+$/u.test(prefix.slice(last.start));
          const active = parts?.at(held === true ? -2 : -1);
          if (!parts || !active) return parts;
          const part = prefix.slice(active.start, active.end);
          const inner = inspectSource(
            part,
            leading,
            active.end === prefix.length ? "live" : "end",
            safe,
            guessEnd,
          );
          if (!inner) return undefined;
          const index = parts.indexOf(active);
          const current = {
            ...row,
            frame: { input: row, text: prefix, start: active.start, index },
          };
          const latest = sourceDelivery(current, profile, part, inner);
          const items = latest && snapshot(latest.deliveries);
          if (!Array.isArray(items)) return undefined;
          for (const item of items as object[]) Object.assign(item, { valueIndex: index });
          return items as object[];
        },
      );
      delete result.deliveries.snapshot;
      delete result.deliveries.final;
      if (views) result.deliveries.views = views;
    }
    return result;
  };
}

function sourceDelivery(
  row: Row,
  profile: Profile,
  text: string,
  source: Source,
  skippedScalar?: { start: number; next: number },
): Delivery | (Delivery & { value: Value }) | undefined {
  const { candidate, suffix, slots, quote } = source;
  let edits = source.edits;
  let root = candidate.trim();
  // Trailing layout can release a stream early or belong to an open string.
  if (
    suffix
      ? candidate.trimStart() !== candidate
      : root !== candidate &&
        (edits !== undefined || row.chunks !== undefined || profile.select !== undefined)
  )
    return undefined;
  const exact = profile.exactNumbers === true && source.numbers;
  const data = source.read(
    { exact, nullPrototype: profile.nullPrototype === true },
    profile.recover?.["non-json-literal"] === true,
  );
  if (!data) return undefined;
  const { written } = data;
  let { value } = data;
  if (profile.safeText === true && typeof value === "string" && safeString(value) !== value) {
    value = safeString(value);
    root = JSON.stringify(value);
    edits = {
      repaired: root,
      fixes: [...(edits?.fixes ?? []), { kind: "unsafe-text", offset: 0, path: [] }],
    };
  }
  // Check decoded keys so a Unicode escape cannot bypass key policy.
  const blocked =
    profile.onDangerousKey !== "keep" &&
    [...DANGEROUS_KEY_NAMES, ...(profile.customDangerousKeys ?? [])].some((key) =>
      written.includes(JSON.stringify(key) + ":"),
    );
  if (blocked && !suffix) {
    edits = keyPolicy(profile, value, root, edits?.fixes ?? []);
    root = edits.repaired;
    const kept = source.read(
      { exact, nullPrototype: profile.nullPrototype === true },
      profile.recover?.["non-json-literal"] === true,
      root,
    );
    if (!kept) return undefined;
    value = kept.value;
  }
  let built = value;
  // Close the unfinished string after the requested suffix. Decode a fresh
  // tree so a preview cannot change a different profile's cached value.
  const addition =
    ((quote >= 0 && source.pending?.kind !== "between") || source.pending?.kind === "string") &&
    typeof profile.cutSuffix === "string"
      ? JSON.stringify(profile.cutSuffix).slice(1, -1)
      : "";
  if (addition)
    built = sourceData(candidate + addition + suffix, {
      exact,
      nullPrototype: profile.nullPrototype === true,
    });
  if (!profile.select) {
    const result = suffix
      ? sourceCut(
          row,
          profile,
          text,
          built,
          slots,
          quote,
          candidate + addition + suffix,
          source.pending,
          edits?.fixes,
          blocked,
        )
      : rootDelivery(row, profile, text, built, root, edits?.fixes, undefined, skippedScalar);
    // A report may need source context outside the retained window. The
    // decoded tree still determines value and policy on a non-stopping read.
    if (
      !result &&
      edits &&
      !row.chunks &&
      profile.failFast !== true &&
      profile.maxErrors === undefined &&
      profile.objectOnly !== true &&
      (profile.requiredKeys?.length ?? 0) === 0
    ) {
      return {
        value,
        source: "source token repairs",
        refusal: edits.fixes.some((fix) =>
          fix.kind === "dangerous-key"
            ? profile.onDangerousKey === "reject"
            : fix.kind !== "unsafe-text" &&
              fix.kind !== "width-only" &&
              profile.recover?.[fix.kind] === false,
        )
          ? "policy-refused"
          : null,
        deliveries: {},
        ...(exact && { exactText: written }),
      };
    }
    if (result && row.chunks && profile.summary === true && Array.isArray(result.deliveries.ended))
      result.deliveries.ended.push(...summary(profile, 1));
    // Shape folds parseMany, including retained objects on failure.
    if (result && !row.chunks)
      result.deliveries.shape = {
        ...shape(result.omitted === true ? [] : [result.value]),
        complete: !suffix && result.refusal === null,
      };
    return result && exact
      ? { ...result, exactText: result.value === value ? written : JSON.stringify(result.value) }
      : result;
  }
  if ((profile.requiredKeys?.length ?? 0) > 0 || profile.objectOnly === true) return undefined;
  const result = suffix
    ? sourceCut(
        row,
        profile,
        text,
        built,
        slots,
        quote,
        candidate + addition + suffix,
        source.pending,
        edits?.fixes,
        blocked,
      )
    : rootDelivery(row, profile, text, value, root, edits?.fixes);
  if (!result) return undefined;
  return result;
}
