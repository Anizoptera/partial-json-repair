// SPDX-License-Identifier: Apache-2.0
import type { SourceFix } from "./source-cut";
import {
  callToken,
  damagedString,
  decodeBody,
  joinedString,
  quoted,
  safeString,
  singleBody,
} from "./source-strings";
import { containerEnd, sourceTokens } from "./source-tokens";

// Keep radix digits exact even when converting through Number would round.
export function numberEdit(
  token: string,
  leading = false,
): [string, SourceFix["kind"]] | undefined {
  if (/^-?0\d+(?:\.\d+)?$/u.test(token))
    return leading
      ? [token.replace(/^(-?)0+(?=\d)/u, "$1"), "leading-zero-number"]
      : [JSON.stringify(token), "invalid-number"];
  if (/^-?0(?:x[\da-f]+|b[01]+|o[0-7]+)$/iu.test(token)) {
    const unsigned = token.replace(/^-/u, "");
    const base = unsigned[1]?.toLowerCase();
    const kind = base === "x" ? "hex-number" : base === "b" ? "binary-number" : "octal-number";
    return [(token.startsWith("-") ? "-" : "") + BigInt(unsigned), kind];
  }
  if (/^-?(?:0|[1-9]\d*)\.(?:[eE][+-]?\d+)?$/u.test(token))
    return [token.replace(".", ""), "trailing-dot-number"];
  if (/^-?\.\d+(?:e[+-]?\d+)?$/iu.test(token))
    return [token.replace(".", "0."), "leading-dot-number"];
  if (/^\+(?:0|[1-9]\d*)(?:\.\d+)?$/u.test(token)) return [token.slice(1), "leading-plus-number"];
  if (
    token.includes("_") &&
    /^-?(?:0|[1-9](?:_?\d)*)(?:\.\d(?:_?\d)*)?(?:e[+-]?\d(?:_?\d)*)?$/iu.test(token)
  )
    return [token.replaceAll("_", ""), "numeric-separator"];
  return undefined;
}

// An erased comment at a boundary belongs to neither adjacent token.
export function sourceOffset(fixes: SourceFix[], offset: number, edge: "start" | "end") {
  for (const fix of fixes) {
    // The opening bracket precedes every child. Its diagnosis points
    // at the second value, where the implicit array becomes certain.
    if (fix.kind === "missing-brackets") {
      offset = Math.max(0, offset - 1);
      continue;
    }
    if (fix.shift === undefined) continue;
    if (
      offset > fix.offset ||
      (edge === "start" &&
        offset === fix.offset &&
        (fix.kind === "comment-removed" ||
          fix.kind === "bom-removed" ||
          fix.kind === "dangerous-key"))
    )
      offset -= fix.shift;
  }
  return offset;
}

const literals = [
  "true",
  "false",
  "null",
  "none",
  "nil",
  "infinity",
  "-infinity",
  "nan",
  "undefined",
];
const longestLiteral = Math.max(...literals.map((word) => word.length));
export function unfinishedRoot(text: string) {
  // Inf is both a prefix and a complete spelling.
  if (/^[+-]?inf$/iu.test(text)) return false;
  const lower = text && text.length < longestLiteral ? text.toLowerCase() : undefined;
  return (
    /^[-+]?0[xob]$|^[-+]$|^[-+]?(?:\d+(?:\.\d+)?|\.\d+)e[+-]?$/iu.test(text) ||
    (lower !== undefined &&
      literals.some((word) => word.length > lower.length && word.startsWith(lower)))
  );
}

function scalarEdit(text: string, leading: boolean): [string, SourceFix["kind"]] | undefined {
  if (text === "/") return [JSON.stringify(text), "unquoted-root-string"];
  const bare = /^([.]+)[}\]]+$/u.exec(text)?.[1];
  if (bare !== undefined) return [JSON.stringify(bare), "unquoted-root-string"];
  if (/^(?:[+-]?(?:inf(?:inity)?|nan)|undefined)$/iu.test(text))
    return ["null", "non-json-literal"];
  const number = numberEdit(text, leading);
  if (number) return number[1] === "invalid-number" ? [number[0], "unquoted-root-string"] : number;
  if (/^'[^'\\\r\n]*'$/u.test(text)) return [JSON.stringify(text.slice(1, -1)), "single-quote"];
  if (/^[\p{So}\p{Cc}@]+$/u.test(text) && !/\s/u.test(text))
    return [JSON.stringify(text), "unquoted-root-string"];
  if (!/^[a-zA-Z_][\w-]*$/u.test(text) || unfinishedRoot(text)) return undefined;
  const lower = text.toLowerCase();
  if (lower === "nil" || lower === "none") return ["null", "null-alias"];
  if (["true", "false", "null"].includes(lower) && text !== lower) return [lower, "literal-case"];
  if (literals.includes(lower)) return undefined;
  return [JSON.stringify(text), "unquoted-root-string"];
}

// A following member needs its object even when the new end is still open.
export function reopensObject(after: string) {
  return /^,\s*(?:"(?:[^"\\]|\\[^])*"|\w+)\s*:/u.test(after);
}

export function sourceSpelling(text: string, leading = false, safe = false, guessEnd = false) {
  if (/^"(?:[^"\\]|\\[^])*\\?$/u.test(text) && text.includes("\\")) {
    const fixes: SourceFix[] = [];
    const tail = text.endsWith("\\") ? "\\" : "";
    const body = text.slice(0, text.length - tail.length);
    const repaired = quoted(body + '"', 0, [], fixes, safe).slice(0, -1) + tail;
    if (fixes.length > 0) return { repaired, fixes };
  }
  // Without a closing apostrophe a root could still be ordinary prose.
  // Its contents are recoverable even when the caller rejects that guess.
  if (/^'(?:[^'\\]|'(?=\p{L}))*$/u.test(text)) {
    const repaired = JSON.stringify(text.slice(1)).slice(0, -1);
    const fixes: SourceFix[] = [
      { kind: "single-quote", offset: 0, path: [], shift: repaired.length - text.length },
      { kind: "unquoted-root-string", offset: 0, path: [] },
    ];
    return { repaired, fixes };
  }
  if ((safe || /[\\\p{Cc}]/u.test(text)) && /^"(?:[^"\\]|\\[^])*"$/u.test(text)) {
    const fixes: SourceFix[] = [];
    const repaired = quoted(text, 0, [], fixes, safe);
    if (repaired !== text) {
      const shift = repaired.length - text.length;
      if (fixes[0]) fixes[0].shift = shift;
      else fixes.push({ kind: "width-only", offset: 0, shift, path: [] });
      return { repaired, fixes };
    }
  }
  // Leading comments belong to the search for the scalar. Trailing
  // comments are outside its span and must not enter the repair report.
  if (text.startsWith("/*")) {
    const fixes: SourceFix[] = [];
    let start = 0;
    while (text.startsWith("/*", start)) {
      const end = text.indexOf("*/", start + 2);
      if (end < 0) return undefined;
      const next = text.length - text.slice(end + 2).trimStart().length;
      fixes.push({ kind: "comment-removed", offset: start, path: [], shift: start - next });
      start = next;
    }
    const repaired = text.slice(start);
    if (repaired === "/") {
      fixes.push({ kind: "unquoted-root-string", offset: start, path: [], shift: 2 });
      return { repaired: JSON.stringify(repaired), fixes };
    }
    if (/^-?\d+$/u.test(repaired)) return { repaired, fixes };
  }
  if (text.startsWith("\uFEFF")) {
    const repaired = text.trimStart();
    return {
      repaired,
      fixes: [
        { kind: "bom-removed" as const, offset: 0, path: [], shift: repaired.length - text.length },
      ],
    };
  }
  if (/^"(?:[^"\\]|\\[^])*"\s*:/u.test(text)) {
    const body =
      "{" +
      text +
      (/,\s*"(?:[^"\\]|\\.)*"\s*$/u.test(text) || /\{\s*"\w+"$/u.test(text) ? "" : "}");
    const nested = containerEdits(body, leading, safe, guessEnd);
    const fixes: SourceFix[] = [{ kind: "missing-brackets", offset: 0, path: [], shift: 1 }];
    for (const fix of nested?.fixes ?? []) fixes.push({ ...fix, offset: fix.offset - 1 });
    return { repaired: nested?.repaired ?? body, fixes };
  }
  const scalar = scalarEdit(text, leading);
  if (scalar) {
    const [repaired, kind] = scalar;
    return {
      repaired,
      fixes: [{ kind, offset: 0, path: [], shift: repaired.length - text.length }],
    };
  }
  return containerEdits(text, leading, safe, guessEnd);
}

// Recognize local edits inside a single root. The stack determines member
// paths. The source reader separately closes and decodes unfinished roots.
function containerEdits(text: string, leading: boolean, safe: boolean, guessEnd: boolean) {
  if (!text.startsWith("{") && !text.startsWith("[")) return undefined;
  const fixes: SourceFix[] = [];
  const stack: (string | number | undefined)[] = [];
  const names: { seen: Set<string>; overwrite?: SourceFix; implicit?: boolean }[] = [];
  const { tokens, next } = sourceTokens(text);
  const path: SourceFix["path"] = [];
  let repaired = "";
  let start = 0;
  // Keep whitespace outside edits so reserialization cannot pass as repair.
  let separator: "," | ":" | undefined;
  let trailing: SourceFix | undefined;
  const edit = (offset: number, token: string, replacement: string, kind: SourceFix["kind"]) => {
    fixes.push({ kind, offset, path: path.slice(), shift: replacement.length - token.length });
    repaired += text.slice(start, offset) + replacement;
    start = offset + token.length;
  };
  // The pending slot belongs to the parent until a child closes.
  function finish() {
    separator = ",";
    const slot = stack.at(-1);
    if (slot === undefined) return;
    if (typeof slot === "string") {
      // Replacing a key commits only after its value, including any
      // nested repairs. A name dropped before admission replaces nothing.
      const object = names.at(-1);
      if (object?.overwrite) {
        fixes.push(object.overwrite);
        delete object.overwrite;
      }
      object?.seen.add(slot);
      stack[stack.length - 1] = undefined;
      path.pop();
    } else {
      stack[stack.length - 1] = slot + 1;
      path[path.length - 1] = slot + 1;
    }
  }
  for (let match; (match = next(stack.at(-1), separator));) {
    const [token] = match;
    const at = match.index;
    // Nothing inside a dropped member survives, including comments before
    // its key. Decide before emitting any edits for that slot.
    if (stack.length > 0 && stack.at(-1) === undefined && !separator && token.trim()) {
      const empty =
        /^(?:\/\*[^]*?\*\/\s*)?("(?:[^"\\]|\\[^])*")?\s*:\s*(?:(?:\.\.\.|…)\s*)?([,}])/u.exec(
          text.slice(at),
        );
      if (empty) {
        const [raw, name, end] = empty;
        const key = name === undefined ? "" : (JSON.parse(name) as string);
        const offset = at + raw.indexOf(name ?? ":");
        const from =
          end === "}" ? at - (/,[ \r\n\t]*$/u.exec(text.slice(start, at))?.[0].length ?? 0) : at;
        tokens.lastIndex = at + raw.length - (end === "}" ? 1 : 0);
        fixes.push({
          kind: "dropped-member",
          offset,
          path: [...path, key],
          shift: from - tokens.lastIndex,
        });
        repaired += text.slice(start, from);
        start = tokens.lastIndex;
        continue;
      }
    }
    if (token === "\\") {
      edit(at, token, "", "escaped-delimiter");
      continue;
    }
    if (/^(?:[^\S \r\n\t]|\u200B|\u0085)$/u.test(token)) {
      edit(at, token, " ", "non-json-whitespace");
      continue;
    }
    if (!token.trim()) continue;
    if ((token === "[" || token === "{") && stack.length > 0 && stack.at(-1) === undefined) {
      const gap = /,\s*$/u.exec(text.slice(start, at));
      if (token === "{" && gap && /[\r\n]/u.test(gap[0])) {
        if (stack.length === 1) return undefined;
        if (typeof stack.at(-2) !== "number") return undefined;
        edit(start + gap.index, ",", "", "trailing-comma");
        edit(at, "", "}", "unclosed-object");
        stack.pop();
        names.pop();
        finish();
      } else {
        const end = containerEnd(text, at) ?? text.length;
        const from = gap ? start + gap.index : text.slice(0, at).trimEnd().length;
        edit(from, text.slice(from, end), "", "dropped-member");
        const dropped = fixes.at(-1);
        if (dropped) dropped.offset = at;
        tokens.lastIndex = end;
        separator = ",";
        continue;
      }
    }
    if (token.startsWith("/") || token.startsWith("<!--") || /^#[ \t]/u.test(token)) {
      edit(at, token, "", "comment-removed");
      continue;
    }
    if (token === "(") {
      stack.push(0);
      path.push(0);
      edit(at, token, "[", "tuple");
      separator = undefined;
      continue;
    }
    if (token === ")") {
      stack.pop();
      path.pop();
      repaired += text.slice(start, at) + "]";
      start = at + 1;
      finish();
      continue;
    }
    if (token === "..." || token === "…") {
      edit(at, token, "", "ellipsis-removed");
      continue;
    }
    // A name without a value must not consume the next member. Leave
    // its separator intact when it still separates two surviving fields.
    if (
      separator === "," &&
      stack.at(-1) === undefined &&
      /^[\w$]+$/u.test(token) &&
      /^\s*[,}]/u.test(text.slice(tokens.lastIndex))
    ) {
      edit(at, token, "", "dropped-member");
      fixes.at(-1)?.path.push(token);
      continue;
    }
    if (separator === ":" && token.startsWith('"') && /^\s*:/u.test(text.slice(tokens.lastIndex))) {
      const previous = /"(?:[^"\\]|\\[^])*"\s*$/u.exec(text.slice(start, at));
      if (previous) {
        edit(start + previous.index, previous[0], "", "dropped-member");
        path.pop();
        stack[stack.length - 1] = undefined;
        separator = undefined;
      }
    }
    if (
      separator &&
      !/^[:,}\]]/u.test(token) &&
      ((tokens.lastIndex === text.length && (stack.at(-1) === undefined || separator === ":")) ||
        (/\s/u.test(text[at - 1] ?? "") &&
          (separator === ":" ||
            /^["'{[\d-]/u.test(token) ||
            /^\s*:/u.test(text.slice(tokens.lastIndex)))) ||
        (token.startsWith('"') && text[at - 1] === '"'))
    ) {
      // Only a distinct token proves a boundary. Adjacent words can be
      // one unquoted phrase, and adjacent quotes may belong to a string.
      // Continue collecting independent switch witnesses even when a
      // boundary is ambiguous. JSON decoding still gates the whole value.
      edit(at, "", separator, separator === ":" ? "missing-colon" : "missing-comma");
    }
    // A name followed by a colon belongs to the enclosing object if
    // this array was its value. Otherwise group the members as one item.
    if (
      typeof stack.at(-1) === "number" &&
      token.startsWith('"') &&
      /^\s*:/u.test(text.slice(tokens.lastIndex))
    ) {
      if (typeof stack.at(-2) === "string") {
        const comma = /,\s*$/u.exec(text.slice(start, at));
        if (!comma) return undefined;
        const before = start + comma.index;
        edit(before, "", "]", "unclosed-array");
        const fix = fixes.at(-1);
        if (fix) fix.offset = at;
        stack.pop();
        path.pop();
        finish();
      } else {
        edit(at, "", "{", "members-in-array");
        stack.push(undefined);
        names.push({ seen: new Set(), implicit: true });
      }
    }
    const required = separator;
    separator = undefined;
    if (token === "{" || token === "[") {
      if (token === "{") names.push({ seen: new Set() });
      stack.push(token === "[" ? 0 : undefined);
      if (token === "[") path.push(0);
      continue;
    }
    if (token === "}" || token === "]") {
      // Reopen only when a subsequent member, nested row or unmatched
      // final closer supplies independent evidence of the missing slot.
      const after = text.slice(tokens.lastIndex);
      if (token === "}" && stack.length === 1 && reopensObject(after)) {
        edit(at, token, "", "premature-close");
        separator = ",";
        continue;
      }
      if (
        token === "]" &&
        typeof stack.at(-2) === "string" &&
        text[at - 1] === "]" &&
        /^\s*,\s*\[/u.test(after)
      ) {
        edit(at, token, "", "premature-close");
        fixes.at(-1)?.path.splice(-2);
        separator = ",";
        continue;
      }
      if (token === "]" && stack.at(-1) === undefined && names.at(-1)?.implicit === true) {
        // The implicit closing brace changes later offsets without
        // introducing a second repair for the same group.
        edit(at, "", "}", "width-only");
        names.pop();
        stack.pop();
        finish();
      }
      if (trailing) {
        fixes.push(trailing);
        trailing = undefined;
      }
      const array = typeof stack.pop() === "number";
      if (!array) names.pop();
      if (array) path.pop();
      const closer = array ? "]" : "}";
      if (token !== closer) edit(at, token, closer, "bracket-mismatch");
      if (stack.length === 0 && tokens.lastIndex !== text.length) return undefined;
      finish();
      if (tokens.lastIndex === text.length && stack.length === 0 && fixes.length > 0)
        return { repaired: repaired + text.slice(start), fixes };
      continue;
    }
    if (token === ":") {
      if (required !== ":") edit(at, token, "", "extra-colon");
      continue;
    }
    if (token === ",") {
      // Only a separator between two members survives. A pending
      // separator becomes trailing after the extra ones are removed.
      if (required !== ",") {
        edit(at, token, "", "trailing-comma");
        continue;
      }
      const run = /^[ \r\n\t,]*[}\]]/u.exec(text.slice(at + 1));
      // Only after the intervening comment or omission has been read
      // can the preceding separator be diagnosed as trailing.
      if (
        !run &&
        /^\s*(?:\/\/[^\r\n]*|\/\*(?:(?!\*\/)[^])*\*\/|\.\.\.|…)\s*[}\]]/u.test(text.slice(at + 1))
      ) {
        edit(at, token, "", "trailing-comma");
        trailing = fixes.pop();
        continue;
      }
      if (run) {
        const index = fixes.length;
        edit(at, token, "", "trailing-comma");
        for (const extra of run[0].matchAll(/,/gu))
          edit(at + 1 + extra.index, ",", "", "trailing-comma");
        if (fixes.length > index + 1) fixes.push(...fixes.splice(index, 1));
        tokens.lastIndex += run[0].length - 1;
      }
      continue;
    }
    const key = stack.at(-1) === undefined;
    let decodedKey: string | undefined;
    const opener = match.groups?.open;
    if (opener !== undefined) {
      // Only a complete opener changes how to interpret the remainder.
      // Pasted strings have one outer escape layer before JSON decoding.
      let body = token.slice(opener.length);
      if (opener.startsWith("`"))
        body = body.includes("\n") ? body.slice(body.indexOf("\n") + 1) : "";
      if (opener === '\\"') body = decodeBody(body) ?? body;
      edit(
        at,
        token,
        JSON.stringify(body).slice(0, -1),
        opener === "'" ? "single-quote" : "foreign-quote",
      );
      return { repaired, fixes };
    }
    if (match.groups?.partial !== undefined) {
      if (token.startsWith('"')) break;
      if (key) edit(at, token, JSON.stringify(token), "unquoted-key");
      else {
        const prefix = repaired + text.slice(start, at);
        return {
          repaired: prefix + JSON.stringify(token).slice(0, -1),
          fixes,
          openWord: prefix.length,
        };
      }
      return { repaired, fixes };
    }
    if (
      !key &&
      /^[a-z+.-]/iu.test(token) &&
      text.endsWith("\\") &&
      tokens.lastIndex >= text.length - 1
    ) {
      const prefix = repaired + text.slice(start, at);
      return {
        repaired: prefix + JSON.stringify(text.slice(at)).slice(0, -1),
        fixes,
        openWord: prefix.length,
      };
    }
    if (!key && tokens.lastIndex === text.length) {
      // Inf is a complete alias. A longer prefix of Infinity, or at
      // least undef of undefined, settles the value but still owes a cut.
      const lower = token.toLowerCase().replace(/^[+-]/u, "");
      if (/^(tru|fals|nul)$/u.test(lower) && token !== lower) {
        edit(at, token, lower + (lower === "nul" ? "l" : "e"), "literal-case");
        return { repaired, fixes, literalTail: token };
      }
      if (match.groups?.literal !== undefined && token.includes("(") && !token.endsWith(")")) {
        edit(at, token, "null", "non-json-literal");
        return { repaired, fixes, literalTail: token };
      }
      if (/^(?:[+−-]?(?:\.inf|∞|nan\(ind\))|−inf)$/iu.test(token)) {
        edit(at, token, "null", "non-json-literal");
        return { repaired, fixes };
      }
      const partial =
        (lower.length >= 4 && lower !== "infinity" && "infinity".startsWith(lower)) ||
        (token.length >= 5 && lower !== "undefined" && "undefined".startsWith(token.toLowerCase()));
      if (
        partial ||
        /^(?:[+-]?(?:inf(?:inity)?|nan|1\.#(?:inf|ind|[qs]nan)0*)|undefined)$/iu.test(token)
      ) {
        edit(at, token, "null", "non-json-literal");
        return { repaired, fixes, literalTail: partial ? token : undefined };
      }
    }
    if (!key && /^[a-z_$]/iu.test(token) && match.groups?.literal === undefined) {
      const call = callToken(text, at);
      if (call?.kind === "unfinished") {
        const prefix = repaired + text.slice(start, at);
        return {
          repaired: prefix + JSON.stringify(call.token).slice(0, -1),
          fixes,
          openWord: prefix.length,
        };
      }
      if (call) {
        edit(at, call.token, call.replacement, call.kind);
        tokens.lastIndex = start;
        finish();
        continue;
      }
    }
    if (token === '"') {
      const string = damagedString(text, at, guessEnd);
      if (!string) return undefined;
      const { body, end, closed } = string;
      const open = !closed && end === text.length;
      // An unfinished escape belongs to the cut, not the decoded body.
      const tail = open ? (/(?<!\\)(?:\\\\)*(\\(?:u[\da-f]{0,3})?)$/iu.exec(body)?.[1] ?? "") : "";
      const encoded = quoted(
        '"' + body.slice(0, body.length - tail.length) + '"',
        at,
        path,
        fixes,
        safe,
      );
      const replacement = open ? encoded.slice(0, -1) + tail : encoded;
      const raw = text.slice(at, end);
      if (raw !== replacement)
        edit(
          at,
          raw,
          replacement,
          closed || open
            ? "width-only"
            : string.guessed === true
              ? "guessed-string-end"
              : "missing-quote",
        );
      if (open) break;
      tokens.lastIndex = end;
      finish();
      continue;
    }
    if (match.groups?.missing !== undefined) {
      edit(at, token, token + '"', "missing-quote");
      finish();
      continue;
    }
    if (match.groups?.joined !== undefined && !key) {
      repaired += text.slice(start, at) + joinedString(token, at, path, fixes);
      start = tokens.lastIndex;
      finish();
      continue;
    }
    if (
      token.startsWith('"') &&
      !token.startsWith('"""') &&
      (safe || /[\\\p{Cc}]/u.test(token)) &&
      match[1] === undefined
    ) {
      const before = fixes.length;
      const replacement = quoted(token, at, path, fixes, safe);
      if (key) decodedKey = JSON.parse(replacement) as string;
      if (replacement !== token) {
        const first = fixes[before];
        if (first) first.shift = replacement.length - token.length;
        else
          fixes.push({
            kind: "width-only",
            offset: at,
            path: path.slice(),
            shift: replacement.length - token.length,
          });
        repaired += text.slice(start, at) + replacement;
        start = at + token.length;
      }
    }
    // EOF can still change a word or number. Leave its spelling intact
    // for the pending-slot check, which also owns the cut kind.
    if (
      !key &&
      tokens.lastIndex === text.length &&
      !/^[“‘&`\\]|^"""/u.test(token) &&
      !/^(?:\+(?:0[xob][\da-f]+|\.\d+(?:e[+-]?\d+)?|\d+\.?)|-?0[xob][\da-f]+(?:_[\da-f]+)+|~)$/iu.test(
        token,
      ) &&
      !token.startsWith("'") &&
      !literals.includes(token.toLowerCase())
    )
      break;
    const plus = !key && /^\+(?:0x[\da-f]+|(?:\d+\.?\d*|\.\d+)(?:e[+-]?\d+)?)$/iu.test(token);
    const digits = plus ? token.slice(1) : token;
    const separated =
      digits.includes("_") &&
      /^-?0(?:x[\da-f](?:_?[\da-f])*|b[01](?:_?[01])*|o[0-7](?:_?[0-7])*)$/iu.test(digits);
    const number = key
      ? undefined
      : numberEdit(separated ? digits.replaceAll("_", "") : digits, leading);
    if (plus && number) fixes.push({ kind: "leading-plus-number", offset: at, path: path.slice() });
    // At a delimiter the incomplete exponent or sign cannot acquire
    // more digits. Preserve its entire spelling instead of a numeric prefix.
    if (number) {
      if (separated) fixes.push({ kind: "numeric-separator", offset: at, path: path.slice() });
      edit(
        at,
        token,
        number[1] === "invalid-number" ? JSON.stringify(token) : number[0],
        number[1],
      );
    } else if (plus) edit(at, token, token.slice(1), "leading-plus-number");
    else if (
      !key &&
      (match.groups?.literal !== undefined || /^(?:-?infinity|nan|undefined)$/iu.test(token))
    )
      edit(at, token, "null", "non-json-literal");
    else if (!key && token === "~") edit(at, token, "null", "null-alias");
    else if (!key && (token === "-" || /^-?\d+(?:\.\d+)?[eE][+-]?$/u.test(token))) {
      if (!/^[ \t\r\n]*[,\]}]/u.test(text.slice(tokens.lastIndex))) return undefined;
      edit(at, token, JSON.stringify(token), "invalid-number");
    } else if (/^[“‘&`]|^"""|^\\"/u.test(token)) {
      decodedKey = match[1] ?? match[2] ?? match[3] ?? match[4] ?? match[5];
      if (token.startsWith("\\")) {
        const inner = decodeBody(decodedKey ?? "");
        decodedKey = inner === undefined ? undefined : decodeBody(inner);
      }
      if (decodedKey === undefined) return undefined;
      edit(at, token, JSON.stringify(decodedKey), "foreign-quote");
    } else if (token.startsWith('"') && match[1] !== undefined && token.endsWith('"')) {
      decodedKey = match[1].replaceAll('""', '"');
      edit(at, token, JSON.stringify(decodedKey), "doubled-quote");
      const fix = fixes.at(-1);
      if (fix) fix.offset += token.indexOf('""');
    } else if (
      match.groups?.phrase !== undefined ||
      /^[@#]/u.test(token) ||
      /^\w*[�\p{Cf}\u0085]/u.test(token)
    ) {
      decodedKey = safe ? safeString(token) : token;
      edit(at, token, JSON.stringify(decodedKey), key ? "unquoted-key" : "unquoted-string");
      if (decodedKey !== token) fixes.push({ kind: "unsafe-text", offset: at, path: path.slice() });
    } else if (
      !key &&
      /^[+.\d-]/u.test(token) &&
      !/^-?(?:0|[1-9]\d*)(?:\.\d+)?(?:e[+-]?\d+)?$/iu.test(token)
    ) {
      edit(
        at,
        token,
        JSON.stringify(token),
        /^[+\-.\de]+$/iu.test(token) ? "invalid-number" : "unquoted-string",
      );
    } else if (/^["']/u.test(token) && token.at(-1) !== token[0]) {
      if (token.startsWith("'"))
        fixes.push({ kind: "single-quote", offset: at, path: path.slice() });
      const body = token.slice(1, -1);
      edit(at, token, JSON.stringify(body), "quote-mismatch");
      if (body.includes("\\")) quoted('"' + body + '"', at, path, fixes, safe);
    } else if (token.startsWith("'")) {
      decodedKey = singleBody(token);
      if (decodedKey === undefined) return undefined;
      edit(at, token, JSON.stringify(decodedKey), "single-quote");
      for (const escape of token.matchAll(/\\[\r\n]/gu))
        fixes.push({ kind: "javascript-escape", offset: at + escape.index, path: path.slice() });
    } else if (/^[\p{L}_$]/u.test(token) || (key && token.startsWith("\\u"))) {
      const lower = token.toLowerCase();
      if (key) {
        decodedKey = token.endsWith('"') ? token.slice(0, -1) : token;
        // A bare identifier can contain Unicode escapes. Reject partial
        // decoding of paths, punctuation and unfinished escape sequences.
        if (decodedKey.includes("\\u")) {
          const name = decodedKey.replaceAll(/\\u([\da-fA-F]{4})/gu, (_, hex: string) =>
            String.fromCharCode(Number.parseInt(hex, 16)),
          );
          if (/^[$_\p{ID_Start}][$\u200C\u200D\p{ID_Continue}]*$/u.test(name)) decodedKey = name;
        }
        edit(at, token, JSON.stringify(decodedKey), "unquoted-key");
      } else if (lower === "none" || lower === "nil") edit(at, token, "null", "null-alias");
      else if (lower === "true" || lower === "false" || lower === "null") {
        if (lower !== token) edit(at, token, lower, "literal-case");
      } else edit(at, token, JSON.stringify(token), "unquoted-string");
    }
    if (key) {
      // An unresolved numeric key must not erase preceding controls.
      if (
        /^\d+$/u.test(token) &&
        (tokens.lastIndex === text.length || /^\s*:/u.test(text.slice(tokens.lastIndex)))
      )
        edit(at, token, JSON.stringify(token), "unquoted-key");
      else if (/^[-0-9]/u.test(token)) break;
      const name =
        decodedKey ?? (token.startsWith('"') || token.startsWith("'") ? token.slice(1, -1) : token);
      stack[stack.length - 1] = name;
      separator = ":";
      path.push(name);
      const object = names.at(-1);
      if (object?.seen.has(name) === true)
        object.overwrite = { kind: "duplicate-key", offset: at, path: path.slice() };
      else if (object) delete object.overwrite;
    } else {
      // A word is committed after consuming its trailing layout. Interior
      // spaces stay in the value, including non-ASCII word separators.
      if (/^\p{L}/u.test(token) && /^[^\S \r\n\t]$/u.test(text[tokens.lastIndex] ?? "")) {
        const word = fixes.at(-1);
        const index = tokens.lastIndex;
        const spaces = /^[^\S \r\n\t]+/u.exec(text.slice(index))?.[0] ?? "";
        tokens.lastIndex += spaces.length;
        edit(index, spaces, " ".repeat(spaces.length), "non-json-whitespace");
        if (word?.kind === "unquoted-string" && word.offset === at)
          fixes.push(...fixes.splice(-2, 1));
      }
      finish();
    }
  }
  for (const frame of names.reverse()) if (frame.overwrite) fixes.push(frame.overwrite);
  return stack.length > 0 && fixes.length > 0
    ? { repaired: repaired + text.slice(start), fixes }
    : undefined;
}
