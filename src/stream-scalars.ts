// SPDX-License-Identifier: Apache-2.0

import type { BuildMode } from "./builder";
import { ST_KEY } from "./chars";
import { cutLiteral } from "./literal";
import { builtCut } from "./cut";
import { ownText } from "./lexical-window";
import { nativeSliceFor } from "./native-slice";
import { ScalarReader } from "./scalar-reader";
import type { ScalarRead } from "./quoted-reader";
import { retainedUnits, scalarUnits } from "./tree";
import type { WordDrain } from "./lexical-window";
import type { AzaJsonLimited } from "./types";
import { DecimalContinuation } from "./stream-number";
import { numberKind } from "./bare-values";
import type { NumberDrain } from "./lexical-window";
import { WordContinuation } from "./stream-word";
import { RadixContinuation } from "./stream-radix";

// Reuse lexical continuation after a storage cut; delimiters and split comments still decide its end.
const discardWord: WordDrain = (window, state, from) => {
  if (window.cursor > from) state.prevChar = window.text.charCodeAt(window.cursor - 1);
  state.parts = null;
  state.next = window.base + window.cursor;
  return state.next - state.start;
};

// Whole-input readers need no retained-storage ledger; fragment emission belongs to selection.
export class StreamScalarReader extends ScalarReader {
  private word: WordContinuation | undefined;
  private readonly boundedWord: WordDrain = (window, state, from) => {
    if (this.word?.start !== state.start) this.word = undefined;
    if (this.word === undefined) {
      if (window.absolute(window.cursor) - state.start <= this.opts.maxRetained) return 0;
      this.word = new WordContinuation(
        state.start,
        state.parts === undefined
          ? window.text.slice(state.start - window.base, from)
          : state.parts,
      );
    }
    return this.word.drain(window, state, from);
  };
  private number: DecimalContinuation | RadixContinuation | undefined;
  private readonly numberPieces: NumberDrain = (window, state, from) => {
    if (this.number?.start !== state.start) this.number = undefined;
    const length = window.absolute(window.cursor) - state.start;
    if (this.number === undefined) {
      // One complete caller chunk must obey the same undecided-source bound as split input.
      if (length <= this.opts.maxRetained) return 0;
      const radix = state.mode;
      this.number =
        radix === 2 || radix === 8 || radix === 16
          ? new RadixContinuation(state.start, this.opts.maxRetained, radix)
          : new DecimalContinuation(state.start, this.opts.maxRetained);
      // Root candidacy can still borrow its prefix instead of banking it between feeds.
      this.number.append(state.parts ?? window.text.slice(state.start - window.base, from));
    }
    this.number.append(window.text.slice(from, window.cursor));
    state.mark ??= window.mark(state.start - window.base);
    state.parts = null;
    state.next = window.absolute(window.cursor);
    return length;
  };

  override dispose(): void {
    this.word = undefined;
    this.number = undefined;
    super.dispose();
  }

  protected override scanNumber(depth: number, pieces?: NumberDrain): number {
    return super.scanNumber(
      depth,
      pieces ??
        (!this.opts.failFast && this.opts.maxRetained !== Infinity ? this.numberPieces : undefined),
    );
  }

  protected override readNumber(
    depth: number,
    state: number,
    token: number,
  ): ReturnType<ScalarReader["readNumber"]> {
    const number = this.number;
    if (this.cursor.window.numberRaw !== null || number?.start !== this.cursor.window.numberStart)
      return super.readNumber(depth, state, token);
    this.number = undefined;
    const value =
      numberKind(this.cursor.window, this.diagnostics, this.opts, depth, token) === "number"
        ? number.value(this.opts.exactNumbers)
        : undefined;
    if (value === undefined) this.diagnostics.build.cutNext = true;
    return value;
  }

  override get carryBound(): number {
    return this.opts.maxBuffer;
  }

  override get openLimited(): readonly AzaJsonLimited[] | undefined {
    const limited = super.openLimited;
    const { window } = this.cursor;
    // Pending source loss belongs to this snapshot, not to a later recovered numeric value.
    if (
      !(window.sourceDiscarded && (window.inWord || window.inNumber)) &&
      this.cut?.kind !== "discarded"
    )
      return limited;
    if (limited?.some((item) => item.kind === "retained-cut") === true) return limited;
    return [
      ...(limited ?? []),
      {
        kind: "retained-cut",
        path: this.cut?.kind === "discarded" ? this.cut.path : this.diagnostics.build.path(),
        at: window.positionAt(window.inNumber ? window.numberStart : window.wordStart),
      },
    ];
  }

  protected override bank(
    text: string,
    before: number,
    start: number,
    ambiguous: boolean,
    _until: number,
  ): string {
    const picks = this.diagnostics.build.picks?.delivery?.fragmentDelivery;
    if (picks?.streaming === true) {
      if (!ambiguous) return picks.bankFragment(text, before, start + this.cursor.base);
      // Published text cannot be retracted, so a doubtful quote's suffix stays unpublished. It is
      // never charged against `maxRetained`: its decoded copy is no larger than the raw carry
      // `maxBuffer` bounds, and a charge there failed the whole stream on a long doubtful tail
      // (root Core: a bound never fails the call); Rust holds the same bytes as carry.
      return text;
    }
    // Compacted source leaves maxBuffer; undecided decoded text remains parser-owned.
    this.diagnostics.build.charge(text.length - before, start + this.cursor.base);
    return text;
  }

  protected override finishWord(word: string, state: number, depth: number): ScalarRead {
    // A numeric prefix continuing as prose no longer owns a numeric conversion candidate.
    this.number = undefined;
    const continued = this.word;
    this.word = undefined;
    if (continued?.start === this.cursor.window.wordStart && continued.value !== undefined) {
      // The end of input inside the held word reads it by the cut rule, as the whole-input reader
      // does (`finishRetainedWord`): undecided (`tr`) is dropped, a floor (`tru`) is the value.
      const ends =
        !continued.hasTrailingLayout && this.cursor.atEnd && this.cursor.pos === this.cursor.length;
      const found =
        ends && continued.value !== "" ? cutLiteral(continued.value, depth > 0) : undefined;
      if (found === "undecided") return this.cutToken(null);
      // Only withheld layout was lost: the settled value still follows the ordinary policy path.
      this.diagnostics.build.cutNext = false;
      const cut = ends && depth > 0 && state !== ST_KEY;
      const value = this.decodeWord(continued.value, depth, cut);
      if (cut && typeof value !== "string" && typeof found === "object" && found.cut)
        this.cutValue("literal", this.diagnostics.build.path(), continued.value);
      return { status: "done", value, quoted: false, literalSpelling: continued.value };
    }
    if (this.diagnostics.build.cutNext) {
      const discarded = this.finishDiscardedWord(depth);
      // No selected value owned this spelling; its syntax still matters, but no kept value was lost.
      if (this.diagnostics.build.picks?.retainsScalar() === false)
        this.diagnostics.build.cutNext = false;
      return discarded;
    }
    const picks = this.diagnostics.build.picks?.delivery?.fragmentDelivery;
    return picks?.streaming === true
      ? // eslint-disable-next-line typescript/unbound-method -- Picks invokes the method with this reader; binding would allocate per token.
        picks.finishFragmentWord(this.cursor, word, depth, this, this.unquotedString)
      : super.finishWord(word, state, depth);
  }

  protected override wordPieces(state: number, depth: number): WordDrain | undefined {
    if (this.diagnostics.build.cutNext) return discardWord;
    const pieces = super.wordPieces(state, depth);
    if (state === ST_KEY || this.opts.failFast || this.opts.maxRetained === Infinity) return pieces;
    if (pieces === undefined) return this.boundedWord;
    return (window, token, from) => {
      if (this.word !== undefined) return this.boundedWord(window, token, from);
      // Confirmed text can leave now; only undecided literal source still needs the bound.
      const delivered = pieces(window, token, from);
      return this.diagnostics.build.picks?.delivery?.fragmentDelivery?.streaming !== true &&
        window.absolute(window.cursor) - token.start - delivered > this.opts.maxRetained
        ? this.boundedWord(window, token, from)
        : delivered;
    };
  }

  protected override limitCompleted(
    value: unknown,
    state: number,
    start: number,
    raw: string | null,
  ): boolean {
    const build = this.diagnostics.build;
    const room = build.retainedRoom;
    if (room === Infinity) return false;
    // Placement drops members; candidacy drops roots. Only fail-fast keeps a terminal stop.
    if (!this.opts.failFast && build.stack.length > 0) return false;
    const key = state === ST_KEY;
    const picks = build.picks;
    // Decide the recovered type first: long source digits may become a small float, or a string
    // when followed by letters. Ignored values and fragment pieces never own a complete scalar.
    if (
      !key &&
      picks !== undefined &&
      (picks.delivery?.fragmentDelivery !== undefined || !picks.retainsScalar())
    )
      return false;
    const units = key && typeof value === "string" ? value.length : scalarUnits(value);
    if (units <= room) return false;
    if (!this.opts.failFast && !key) {
      build.cutNext = true;
      return false;
    }
    const end = Math.min(this.cursor.pos + this.cursor.base, start + room);
    this.cursor.pos = Math.max(0, end - this.cursor.base);
    if (key)
      this.cut = builtCut(
        build,
        "between",
        build.ancestors(),
        raw === null ? "" : ownText(raw.slice(0, room)),
      );
    else if (typeof value === "string") {
      // A string prefix is useful recovery; a numeric prefix would invent a different number.
      // EOF decoding may already have appended the requested suffix; terminal transfer appends it once.
      const text =
        this.cut?.kind === "string" && this.opts.cutSuffix.length > 0
          ? value.slice(0, -this.opts.cutSuffix.length)
          : value;
      this.partial = ownText(text.slice(0, room));
      this.partialStart = start;
      this.partialEnd = end;
      this.cut = builtCut(build, "string", build.path(), "");
    } else
      this.cut = builtCut(
        build,
        raw === null ? "discarded" : "missing",
        build.path(),
        raw === null ? "" : ownText(raw.slice(0, room)),
      );
    this.diagnostics.refuse("retained", this.opts.maxRetained, end);
    return true;
  }
}

/** A stream, which charges maxRetained and never records edits. */
export const MODE_STREAM: BuildMode = /* @__PURE__ */ Object.freeze({
  edits: false,
  fragments: false,
  streamReader: StreamScalarReader,
  retainedUnits,
  nativeSlice: nativeSliceFor,
  openEdits: undefined,
});

/** A stream delivering selected scalars as fragments. */
export const MODE_FRAGMENTS: BuildMode = /* @__PURE__ */ Object.freeze({
  edits: false,
  fragments: true,
  streamReader: StreamScalarReader,
  retainedUnits,
  nativeSlice: undefined,
  openEdits: undefined,
});
