// SPDX-License-Identifier: Apache-2.0

import { APOSTROPHE, BACKSLASH, BACKTICK, LF, QUOTE } from "./chars";

/**
 * Quote spellings besides `"` and `'`, each named by an id the stream keeps in `StringResume.quote`.
 * Copied, generated and scraped text spells string quotes these ways: typographic pairs from word
 * processors, `\"` from a JSON document pasted as the body of another string, `&quot;` from HTML,
 * `"""` from Python-style prompts. Each opens only where a key or value starts inside a container.
 */
const LEFT_DOUBLE = 0x20_1c;
const LEFT_SINGLE = 0x20_18;
/** `\"`: the id is the backslash that starts its spelling. */
export const ESCAPED_QUOTE = BACKSLASH;
/** `&quot;`: the id is the ampersand that starts its spelling. */
export const ENTITY_QUOTE = 0x26;
/** `"""`: outside UTF-16, so no single unit can spell it. */
export const TRIPLE_QUOTE = 0x1_00_22;
/**
 * A Markdown code fence where a value starts (`{"code": ```py\nx=1\n```}`): a model writes code it was
 * asked to return as a value this way. Its language line is not content; a line break and three
 * backticks close it, and its text is raw, so a backslash is text, never an escape.
 */
export const FENCE = BACKTICK;
const FENCE_OPEN = "```";
const FENCE_CLOSE = "\n```";
const ENTITY = "&quot;";

/** The unit that may close a string opened by `quote`; the full spelling is `closeSpelling`'s. */
export const closerOf = (quote: number): number =>
  quote === LEFT_DOUBLE
    ? 0x20_1d
    : quote === LEFT_SINGLE
      ? 0x20_19
      : quote === TRIPLE_QUOTE
        ? QUOTE
        : quote === FENCE
          ? LF
          : quote;

/** A closer longer than one unit; `undefined` for the one-unit quotes. */
export const closeSpelling = (quote: number): string | undefined =>
  quote === ESCAPED_QUOTE
    ? '\\"'
    : quote === ENTITY_QUOTE
      ? ENTITY
      : quote === TRIPLE_QUOTE
        ? '"""'
        : quote === FENCE
          ? FENCE_CLOSE
          : undefined;

/** How the source spelled the opener: the snapshot cut of a key keeps it as written. */
export const openerText = (quote: number): string =>
  quote === FENCE ? FENCE_OPEN : (closeSpelling(quote) ?? String.fromCharCode(quote));

/** 1 when `spelling` is at `at`, 0 when it is not, -1 when the text ends inside a prefix of it. */
export function spellingAt(text: string, at: number, spelling: string): number {
  for (let i = 0; i < spelling.length; i++) {
    if (at + i >= text.length) return -1;
    if (text.charCodeAt(at + i) !== spelling.charCodeAt(i)) return 0;
  }
  return 1;
}

/** A quote that cannot be read before more input arrives. */
export const OPENER_WAIT = -1;

/**
 * The quote id that opens a string at `pos` where a key or value starts inside a container, 0 for
 * none, `OPENER_WAIT` while its spelling is cut by the chunk edge.
 */
export function openerAt(text: string, pos: number, atEnd: boolean): number {
  const c = text.charCodeAt(pos);
  if (c === QUOTE || c === APOSTROPHE || c === LEFT_DOUBLE || c === LEFT_SINGLE) return c;
  if (c === FENCE) {
    const content = fenceContent(text, pos, atEnd);
    return content >= 0 ? FENCE : content === OPENER_WAIT ? OPENER_WAIT : 0;
  }
  if (c !== ESCAPED_QUOTE && c !== ENTITY_QUOTE) return 0;
  const found = spellingAt(text, pos, c === ESCAPED_QUOTE ? '\\"' : ENTITY);
  return found > 0 ? c : found < 0 && !atEnd ? OPENER_WAIT : 0;
}

/** Units in the opener and in the closer: every quote spells both the same way. */
export const spellingLength = (quote: number): number => closeSpelling(quote)?.length ?? 1;

/**
 * Where the content of a fence opening at `pos` starts: past its language line, or on that line's
 * break when the closing fence follows at once, so the closer reads it (`````\n```` is `""`).
 * `OPENER_WAIT` while the chunk edge cuts the opener or its line; -2 for no fence (fewer than three
 * backticks, or a language line the end of input cut, which stays a word).
 */
export function fenceContent(text: string, pos: number, atEnd: boolean): number {
  const open = spellingAt(text, pos, FENCE_OPEN);
  if (open <= 0) return open < 0 && !atEnd ? OPENER_WAIT : -2;
  const line = text.indexOf("\n", pos + 3);
  if (line < 0) return atEnd ? -2 : OPENER_WAIT;
  const close = spellingAt(text, line + 1, FENCE_OPEN);
  if (close < 0 && !atEnd) return OPENER_WAIT;
  return close > 0 ? line : line + 1;
}
