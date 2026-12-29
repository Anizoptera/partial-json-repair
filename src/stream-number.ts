// SPDX-License-Identifier: Apache-2.0

import { AzaJsonExactNumber } from "./exact-number";
import { needsExact } from "./number-fidelity";

// Every binary64 midpoint has at most 768 significant decimal digits:
// (2^54 - 1) * 5^1075 bounds its terminating coefficient. One more digit separates
// a retained prefix's endpoint from every rounding boundary in its interior.
const ROUNDING_DIGITS = 769;

/** Value state for a decimal whose source may outgrow a stream's retained budget. */
export class DecimalContinuation {
  readonly start: number;
  private readonly capacity: number;
  private prefix = "";
  private digits = 0;
  private fraction = 0;
  private negative = false;
  private fractional = false;
  private exponential = false;
  private exponentNegative = false;
  private exponent = 0;
  private exponentBound = 0;
  private sticky = false;
  private integerHead = true;
  private spelling: string | undefined = "";

  constructor(start: number, capacity: number) {
    this.start = start;
    this.capacity = capacity;
  }

  // Grammar remains the lexical scanner's job. These bytes contribute only value and spelling;
  // an invalid or word-continued token never consumes this conversion result.
  append(text: string): void {
    for (let at = 0; at < text.length; at++) {
      const c = text.charCodeAt(at);
      if (c === 0x5f) continue;
      this.keepSpelling(text.charAt(at));
      if (c === 0x2d || c === 0x2b) {
        if (this.exponential) this.exponentNegative = c === 0x2d;
        else this.negative = c === 0x2d;
      } else if ((c | 0x20) === 0x65) {
        this.exponential = true;
        // Once exponent digits begin, the mantissa cannot grow. Beyond this magnitude no
        // later exponent digit can bring it back into binary64's finite nonzero range.
        this.exponentBound = Math.max(this.digits, this.fraction) + 1075 + 309;
      } else if (c === 0x2e) {
        this.fractional = true;
      } else if (c >= 0x30 && c <= 0x39) {
        if (this.exponential) {
          this.exponent = Math.min(this.exponent * 10 + c - 0x30, this.exponentBound);
        } else {
          if (this.fractional) this.fraction++;
          if (this.digits !== 0 || c !== 0x30) {
            this.digits++;
            if (this.prefix.length < ROUNDING_DIGITS) this.prefix += text.charAt(at);
            else if (c !== 0x30) this.sticky = true;
          }
        }
      }
    }
  }

  private keepSpelling(c: string): void {
    let text = this.spelling;
    if (text === undefined) return;
    if (this.integerHead && (c === "+" || c === "-")) {
      if (c === "-") text = "-";
    } else if (this.integerHead && c >= "0" && c <= "9") {
      // Only redundant integer-head zeros disappear from jsonSpelling; fractional and
      // exponent zeros remain source content even when the value state needs none of them.
      if (text.endsWith("0")) text = text.slice(0, -1) + c;
      else text += c;
      if (c !== "0") this.integerHead = false;
    } else {
      this.integerHead = false;
      if (c === "." && (text === "" || text === "-")) text += "0";
      if ((c === "e" || c === "E") && text.endsWith(".")) text = text.slice(0, -1);
      text += c;
    }
    // A final decimal point can disappear; reserve only that one undecided character.
    this.spelling =
      text.length <= this.capacity || (text.length === this.capacity + 1 && text.endsWith("."))
        ? text
        : undefined;
  }

  value(exact: boolean): number | AzaJsonExactNumber | undefined {
    let spelling = this.spelling;
    if (spelling?.endsWith(".") === true) spelling = spelling.slice(0, -1);
    if (exact) return spelling === undefined ? undefined : new AzaJsonExactNumber(spelling);
    if (this.digits === 0) return this.negative ? -0 : 0;
    const scale =
      (this.exponentNegative ? -this.exponent : this.exponent) -
      this.fraction +
      this.digits -
      this.prefix.length;
    // A nonzero discarded tail selects the prefix interval's interior, not a tied endpoint.
    const representative = `${this.negative ? "-" : ""}${this.prefix}${this.sticky ? "1" : ""}e${scale - Number(this.sticky)}`;
    const value = Number(representative);
    if (!needsExact(representative, value)) return value;
    return spelling === undefined ? undefined : new AzaJsonExactNumber(spelling);
  }
}
