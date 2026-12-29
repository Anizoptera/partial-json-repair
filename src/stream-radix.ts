// SPDX-License-Identifier: Apache-2.0

import { digitValue } from "./chars";
import { AzaJsonExactNumber } from "./exact-number";

// Keep exact binary64 evidence separately from packed spelling: a huge power of two can fit
// as a number even after its exact decimal spelling no longer fits the caller's storage bound.
export class RadixContinuation {
  private length = 0;
  private signed = false;
  private negative = false;
  private bits = 0;
  private head = 0;
  private sticky = false;
  private hex: string | undefined = "";
  private nibble = 0;
  private nibbleBits = 0;

  constructor(
    readonly start: number,
    private readonly capacity: number,
    private readonly radix: 2 | 8 | 16,
  ) {}

  // Grammar is already owned by the lexical scanner; this state only accumulates its magnitude.
  append(text: string): void {
    for (let at = 0; at < text.length; at++) {
      const c = text.charCodeAt(at);
      if (this.length++ === 0) {
        this.signed = c === 0x2d || c === 0x2b;
        this.negative = c === 0x2d;
      }
      if (this.length <= 2 + Number(this.signed) || c === 0x5f) continue;
      const digit = digitValue(c);
      if (this.bits === 0 && digit === 0) continue;
      const width =
        this.bits === 0 ? 32 - Math.clz32(digit) : this.radix === 16 ? 4 : this.radix === 8 ? 3 : 1;
      for (let bit = width - 1; bit >= 0; bit--) {
        const value = (digit >>> bit) & 1;
        if (this.bits++ < 53) this.head = this.head * 2 + value;
        else if (value !== 0) this.sticky = true;
        if (this.hex === undefined) continue;
        this.nibble = this.nibble * 2 + value;
        if (++this.nibbleBits === 4) {
          this.hex =
            this.hex.length < this.capacity ? this.hex + this.nibble.toString(16) : undefined;
          this.nibble = this.nibbleBits = 0;
        }
      }
    }
  }

  value(exact: boolean): number | AzaJsonExactNumber | undefined {
    if (!exact && !this.sticky && this.bits <= 1024) {
      const value = this.head * 2 ** Math.max(0, this.bits - 53);
      return this.negative ? -value : value;
    }
    if (this.hex === undefined) return undefined;
    const padding = this.nibbleBits === 0 ? 0 : 4 - this.nibbleBits;
    const digits = this.hex + (padding === 0 ? "" : (this.nibble << padding).toString(16));
    const magnitude = digits === "" ? 0n : BigInt(`0x${digits}`) >> BigInt(padding);
    const spelling = `${this.negative ? "-" : ""}${magnitude}`;
    return spelling.length <= this.capacity ? new AzaJsonExactNumber(spelling) : undefined;
  }
}
