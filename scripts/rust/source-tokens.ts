// SPDX-License-Identifier: Apache-2.0
// Only the surrounding slot changes token boundaries. The caller owns
// the nesting stack and decides which edits are owed for each token.
export function sourceTokens(text: string) {
  const tokens =
    /"(?:[^"\\]|\\[^])*"|'(?:[^'\\]|\\(?:\r\n|['\r\n]))*'|\/\*[^]*?\*\/|\/\/[^\r\n]*|(?<literal>[+\-−]?(?:\.?(?:nan(?:\(ind\))?|inf(?:inity)?)|∞|1\.#(?:inf|ind|[qs]nan)0*)|undefined)(?=[\s,\]}])|~|[\p{L}_$][\p{L}\d_$]*|[+.\d-][\w.+-]*|[ \n\t\r]+|\f|[[\]{}:,]/iuy;
  // A different closing quote needs a structural anchor. An apostrophe
  // in ordinary prose cannot by itself terminate a value.
  const alternate = /"((?:[^"'\\\r\n]|\\.)*)'|'([^"'\\\r\n]*)"/uy;
  const { single, foreign, pasted, doubled, joined, missing } = stringTokens();
  const layout = /[^\S \r\n\t]|\u200B|\u0085|\\(?=[[{}\]:,])/uy;
  const trivia = /<!--[^]*?-->|#[ \t][^\r\n]*|[()…]|\w+"(?=\s*:)/uy;
  const bare =
    /(?:[@#][\w-]+|\w*[�\p{Cf}\u0085][\w�\p{Cf}\u0085]*)(?<!\uFEFF)(?=\s*(?:$|[:,}\]]))/uy;
  const phrase =
    /(?<phrase>[\p{L}_$][\p{L}\d_$]*(?:[\t\p{Zs}]+[\p{L}\d_$]+)+|\d+[^\p{ASCII}\s]+|[+-]?1\.#\w*)(?=\s*(?:[,}\]]|\/\/?|$))/uy;
  const opening = /"/uy;
  // Keep the entire spelling together. Only the key slot decodes it.
  const escapedName = /(?:[\p{ID_Continue}$]*\\u[\da-f]{4})+[\p{ID_Continue}$]*(?=\s*:)/iuy;
  const extension = /(?<literal>[+−-]?(?:∞|inf|nan\((?:i(?:n(?:d\)?)?)?)?))$/iuy;
  function next(slot: string | number | undefined, separator: "," | ":" | undefined) {
    const key = slot === undefined;
    const at = tokens.lastIndex;
    // A complete JSON string outranks a possible apostrophe boundary.
    // Otherwise ["item2','item3"] silently becomes two items.
    if (text[at] === '"' || text.startsWith("1.#", at) || text.startsWith("1.#", at + 1)) {
      const standard = tokens.exec(text);
      const boundary = key ? /^\s*\\?:/u : /^\s*(?:$|\\?[,}\]]|\/[/*])/u;
      if (
        standard &&
        (standard.groups?.literal !== undefined ||
          (typeof slot === "number" && /^\s*:/u.test(text.slice(tokens.lastIndex))) ||
          boundary.test(text.slice(tokens.lastIndex)))
      )
        return standard;
      tokens.lastIndex = at;
    }
    for (const pattern of [
      escapedName,
      extension,
      foreign,
      single,
      alternate,
      pasted,
      doubled,
      joined,
      trivia,
      phrase,
      layout,
      bare,
      missing,
    ]) {
      if (pattern === escapedName && !key) continue;
      if ((pattern === missing || pattern === phrase) && key) continue;
      pattern.lastIndex = at;
      const m = pattern.exec(text);
      if (!m) continue;
      if (pattern === single && !/^\s*(?:$|[:,}\]]|\w+\s*:)/u.test(text.slice(pattern.lastIndex)))
        continue;
      if (
        pattern === foreign &&
        text[pattern.lastIndex - 1] === "’" &&
        /^\p{L}/u.test(text.slice(pattern.lastIndex))
      )
        continue;
      if (pattern === alternate) {
        const rest = text.slice(pattern.lastIndex);
        if (!(key ? /^\s*:/u : /^\s*(?:[}\]]|,\s*["'])/u).test(rest)) continue;
      }
      tokens.lastIndex = pattern.lastIndex;
      return m;
    }
    if (text.startsWith('"""', at)) {
      const triple = /(?<open>""")[^]*/uy;
      triple.lastIndex = at;
      tokens.lastIndex = text.length;
      return triple.exec(text);
    }
    if (text[at] === '"' && !key && !separator) {
      // A following quoted item or named member proves a missing
      // separator. A bare word without a colon can still be prose.
      const standard = tokens.exec(text);
      if (standard && /^\s*(?:["']|[\w$]+\s*:)/u.test(text.slice(tokens.lastIndex)))
        return standard;
      tokens.lastIndex = at;
      opening.lastIndex = at;
      return opening.exec(text);
    }
    // Interior apostrophes cannot terminate a token before a letter.
    if (text[at] !== "'") {
      const standard = tokens.exec(text);
      if (standard) return standard;
    }
    // Missing terminators must not discard the already decoded slots.
    const tail =
      /(?<open>```|“|‘|'|&quot;|\\")[^]*|(?<partial>`{1,2}|&\w*|#\w*|\\|\/|<(?:!-?)?|"[^"]*)$|\/\*[^]*$|<!--[^]*$/uy;
    tail.lastIndex = at;
    const partial = tail.exec(text);
    tokens.lastIndex = tail.lastIndex;
    return partial;
  }
  return { tokens, next };
}
// A nameless container is one discarded slot, regardless of commas
// or closing brackets inside its strings and nested children.
export function containerEnd(text: string, at: number) {
  const { tokens } = sourceTokens(text);
  tokens.lastIndex = at;
  const closers: string[] = [];
  for (let match; (match = tokens.exec(text));) {
    const token = match[0];
    if (token === "{" || token === "[") closers.push(token === "{" ? "}" : "]");
    if (token === "}" || token === "]") {
      if (closers.pop() !== token) break;
      if (closers.length === 0) return tokens.lastIndex;
    }
  }
  return undefined;
}

// Inside a container the next delimiter tells us which apostrophes
// belong to the text. A root has no such delimiter and may precede prose.
function stringTokens() {
  // Only an unmatched closer or another independently spelled member
  // proves that a missing quote ended before the next structural token.
  const missing =
    /(?<missing>"[^"\\\r\n{}[\]]*?)(?=(?:[}\]]*\s*,\s*\{?\s*"(?:[^"\\]|\\[^])*"\s*:|[\r\n]\s*,?\s*"(?:[^"\\]|\\[^])*"\s*:|\s*[}\]]+\s*$))/uy;
  const joined =
    /(?<joined>"(?:[^"\\]|\\[^])*"(?:\s*\+\s*"(?:[^"\\]|\\[^])*(?:"|$))+(?:\s*\+\s*$)?)/uy;
  const single = /'(?:[^'\\]|\\[^]|'(?!\s*(?:$|[:,}\]]|\w+\s*:)))*'/uy;
  const foreign =
    /“([^”\\]*)”|‘((?:[^’\\]|’(?=\p{L}))*)’|&quot;((?:(?!&quot;)[^\\])*)&quot;|"""([^]*?)"""|```[^\n]*\n([^]*?)(?:\r?\n)?```/uy;
  const pasted = /\\"((?:[^\\"]|\\\\\\?"|\\\\[^"])*?)\\"(?=\s*(?:$|[:,}\]]))/uy;
  const doubled = /"((?:[^"\\]|"")*\s""(?:[^"\\]|"")*)"(?=\s*[,}\]])/uy;
  return { single, foreign, pasted, doubled, joined, missing };
}
