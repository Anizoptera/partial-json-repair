// SPDX-License-Identifier: Apache-2.0

import { digitValue, ZERO, NINE } from "./chars";
import type { SourceMark, TokenText } from "./lexical-window";

// Syntax facts survive released source; the window alone owns storage and cursor movement.
// Completed numeric facts share the verdict word: no per-token classification allocation or rescan.
export const NUMBER_PLUS = 1 << 2;
export const NUMBER_MINUS = 1 << 3;
export const NUMBER_HEX = 1 << 4;
export const NUMBER_BINARY = 1 << 5;
export const NUMBER_OCTAL = 1 << 6;
export const NUMBER_SEPARATED = 1 << 7;
export const NUMBER_LEADING_DOT = 1 << 8;
export const NUMBER_LEADING_ZERO = 1 << 9;
export const NUMBER_EMPTY_FRACTION = 1 << 10;
export const NUMBER_UNFINISHED = 1 << 11;
export const NUMBER_PROBE = 0;
export const NUMBER_DECIMAL = 1;
export const DECIMAL_START = 0;
export const DECIMAL_INTEGER = 1;
export const DECIMAL_LEADING_DOT = 2;
export const DECIMAL_FRACTION = 3;
export const DECIMAL_EXPONENT = 4;
export const DECIMAL_EXPONENT_SIGN = 5;
export const DECIMAL_EXPONENT_DIGITS = 6;
export const DECIMAL_INVALID = 7;
// A point following integer digits is valid even before a fractional digit (`1.e2`).
export const DECIMAL_POINT = 8;
/** What a `_` inside a number token is: a separator, the end of the token, or not yet knowable. */
export const SEPARATOR_ADMIT = 0;
const SEPARATOR_STOP = 1;
export const SEPARATOR_WAIT = 2;

export type NumberState = {
  start: number;
  next: number;
  /**
   * The released source of a token spanning chunks, `undefined` until a part is released. One
   * string, not a list joined on demand: `pendingRaw` is read by every snapshot's cut, and a join
   * per read made a long word or number streamed in small chunks quadratic.
   */
  parts: TokenText;
  mark: SourceMark | undefined;
  mode: typeof NUMBER_PROBE | typeof NUMBER_DECIMAL | 2 | 8 | 16;
  // Syntax survives source release; Number conversion is for values, not recognition.
  decimal: number;
  facts: number;
  /** The integer part starts with `0`, where JavaScript and Python both forbid a separator. */
  zeroLed: boolean;
  /**
   * The last unit survives compaction for separator admission and EOF completion, without retaining
   * the source text already delivered to a fragment consumer.
   */
  last: number;
};

/** A digit of the token's radix; decimal until a prefix chose another. */
const isTokenDigit = (state: NumberState, c: number): boolean => {
  return state.mode === 2 || state.mode === 8 || state.mode === 16
    ? digitValue(c) < state.mode
    : c >= ZERO && c <= NINE;
};

/**
 * Judges the `_` at the cursor by the rule JavaScript and Python share: one underscore between two
 * digits, never next to a prefix, `.` or exponent marker, and never in an integer part that starts
 * with `0`. Anything else ends the token, and the reader then keeps the whole run as source text.
 *
 * The digit after it may not have arrived. Mid-stream that is a wait, never a verdict: deciding
 * early would split `1_` + `000` into the number 1 and a word. At the end of input the `_` is
 * admitted, so the token's unfinished verdict drops the value and preserves its cut text.
 */
export const numberSeparator = (
  text: string,
  at: number,
  state: NumberState,
  partStart: number,
  final: boolean,
): number => {
  const before =
    at > partStart ? isTokenDigit(state, text.charCodeAt(at - 1)) : isTokenDigit(state, state.last);
  const decimal = state.mode !== 2 && state.mode !== 8 && state.mode !== 16;
  if (!before || (decimal && state.zeroLed && state.decimal < DECIMAL_LEADING_DOT))
    return SEPARATOR_STOP;
  if (at + 1 >= text.length) return final ? SEPARATOR_ADMIT : SEPARATOR_WAIT;
  return isTokenDigit(state, text.charCodeAt(at + 1)) ? SEPARATOR_ADMIT : SEPARATOR_STOP;
};
