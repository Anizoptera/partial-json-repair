// SPDX-License-Identifier: Apache-2.0
import type { SourceFix } from "./source-cut";

// Parentheses inside quoted arguments cannot end the call. Only one
// literal argument to a constructor can be unwrapped without losing data.
export function callToken(text: string, at: number) {
  const head = /(?:new\s+)?([A-Za-z_$][\w$]*)\(/uy;
  head.lastIndex = at;
  const opening = head.exec(text);
  if (!opening) return undefined;
  let depth = 1,
    quote = "";
  for (let i = head.lastIndex; i < text.length; i++) {
    const c = text[i];
    if (quote) {
      if (c === "\\") i++;
      else if (c === quote) quote = "";
    } else if (c === '"' || c === "'") quote = c;
    else if (c === "(") depth++;
    else if (c === ")" && --depth === 0) {
      const token = text.slice(at, i + 1);
      const arg = text.slice(head.lastIndex, i).trim();
      if (
        /^[A-Z]/u.test(opening[1] ?? "") &&
        /^(?:"(?:[^"\\]|\\[^])*"|-?(?:0|[1-9]\d*)(?:\.\d+)?(?:e[+-]?\d+)?)$/iu.test(arg)
      )
        return { token, replacement: arg, kind: "wrapper-call" as const };
      return { token, replacement: JSON.stringify(token), kind: "unquoted-string" as const };
    }
  }
  return { token: text.slice(at), kind: "unfinished" as const };
}

// Decode standard escapes with JSON.parse. A damaged escape keeps its
// backslash, so a path like C:\q must never become C:q.
export function quoted(
  token: string,
  at: number,
  path: SourceFix["path"],
  fixes: SourceFix[],
  safe: boolean,
) {
  let invalid = false;
  const normalized = token.replaceAll(
    /\\(?:u[\da-fA-F]{4}|x[\da-fA-F]{2}|\r\n|[^])|\p{Cc}/gu,
    (s: string, i: number) => {
      if (s.length === 1) return JSON.stringify(s).slice(1, -1);
      if (s === "\\'") return "'";
      if (/^\\(?:["\\/bfnrt]|u....)$/u.test(s)) return s;
      if (
        (s.startsWith("\\x") && s.length === 4) ||
        s === "\\v" ||
        (s === "\\0" && !/\d/u.test(token[i + 2] ?? "")) ||
        /^\\[\r\n]/u.test(s)
      ) {
        fixes.push({ kind: "javascript-escape", offset: at + i, path: path.slice() });
        if (s === "\\v") return "\\u000b";
        if (s === "\\0") return "\\u0000";
        return s.startsWith("\\x") ? "\\u00" + s.slice(2) : "";
      }
      if (!invalid) fixes.push({ kind: "invalid-escape", offset: at, path: path.slice() });
      invalid = true;
      return "\\" + s;
    },
  );
  if (normalized === token && !safe) return token;
  const decoded = JSON.parse(normalized) as string;
  if (safe) {
    const clean = safeString(decoded);
    if (clean !== decoded) {
      fixes.push({ kind: "unsafe-text", offset: at, path: path.slice() });
      return JSON.stringify(clean);
    }
  }
  return normalized === token ? token : JSON.stringify(decoded);
}

// Work on Unicode scalars so a valid pair survives. Tabs and line breaks
// carry formatting, while the other C0 controls can conceal content.
export function safeString(value: string) {
  return value.replaceAll(
    /[\p{Cc}\p{Cs}\u00AD\u200B-\u200F\u202A-\u202E\u2060-\u2064\u2066-\u2069\uFEFF]/gu,
    (c) => (/[\t\n\r]/u.test(c) ? c : /\p{Cs}/u.test(c) ? "�" : ""),
  );
}

// A quote followed by prose belongs to the string. A new member or
// unmatched closing line ends it. Balance brackets inside code separately
// so the last brace of a function cannot close the enclosing JSON object.
export function damagedString(text: string, start: number, guessEnd: boolean) {
  const brackets: string[] = [];
  let body = "";
  let from = start + 1;
  for (let i = from; i < text.length; i++) {
    const c = text[i];
    if (c === "\\") {
      i++;
      continue;
    }
    if (c === "{" || c === "[") brackets.push(c === "{" ? "}" : "]");
    if (c === brackets.at(-1)) brackets.pop();
    else if (c === '"') {
      const rest = text.slice(i + 1);
      if (/^\s*(?:$|[,}\]])/u.test(rest))
        return { body: body + text.slice(from, i), end: i + 1, closed: true };
      if (/^\s*(?:["'{[]|\+\s*"|[\w$]+\s*:)/u.test(rest)) return undefined;
      body += text.slice(from, i) + '\\"';
      from = i + 1;
    } else if (c === "\n" || c === "\r") {
      const next = text.slice(i).replace(/^\s*(?:(?:\/\/[^\r\n]*|\/\*[^]*?\*\/)\s*)*/u, "");
      const closers = /^(?:[}\]]\s*)+$/u.test(next);
      if ((closers && brackets.length === 0) || /^(?:,\s*"|"(?:[^"\\]|\\[^])*"\s*:)/u.test(next))
        return { body: body + text.slice(from, i), end: i, closed: false };
      // Code may close its own braces. Only the opt-in guess can
      // reinterpret that line or a bare member as structure.
      if (guessEnd && (closers || /^(?:,|(?:[\w$]+|'(?:[^'\\]|\\[^])*')\s*:)/u.test(next)))
        return { body: body + text.slice(from, i), end: i, closed: false, guessed: true };
    }
  }
  return { body: body + text.slice(from), end: text.length, closed: false };
}

// Remove only separators between tokens. A plus inside the text is data.
export function joinedString(
  token: string,
  at: number,
  path: SourceFix["path"],
  fixes: SourceFix[],
) {
  let written = "";
  const end = at + token.length;
  for (const [part] of token.matchAll(/"(?:[^"\\]|\\[^])*(?:"|$)|\s*\+\s*/gu)) {
    if (part.startsWith('"') && (part.length === 1 || !part.endsWith('"')))
      return '"' + written + part.slice(1);
    if (part.startsWith('"')) written += part.slice(1, -1);
    else if (at + part.length === end) return '"' + written + '\\"' + part;
    else
      fixes.push({
        kind: "string-concatenation",
        offset: at - 1,
        path: path.slice(),
        shift: -part.length - 2,
      });
    at += part.length;
  }
  return '"' + written + '"';
}

// Standard JSON escapes in apostrophe strings have the same decoded
// value as in double quotes. Escape only the literal double quotes first.
export function singleBody(token: string) {
  const body = token
    .slice(1, -1)
    .replaceAll(/\\(?:\r\n?|\n)/gu, "")
    .replaceAll("\\'", "'");
  if (!body.includes("\\")) return body;
  return decodeBody(body.replaceAll(/\\[^]|"/gu, (s) => (s === '"' ? '\\"' : s)));
}

export function decodeBody(body: string) {
  try {
    return JSON.parse('"' + body + '"') as string;
  } catch {
    return undefined;
  }
}
