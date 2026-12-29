// SPDX-License-Identifier: Apache-2.0

import { builtCut, keyText } from "./cut";
import { readKnownEscapes } from "./string-escapes";
import type { ResolvedOptions } from "./options";
import type {
  AzaJsonCut,
  AzaJsonLimited,
  AzaJsonRepairKind,
  AzaJsonSwitchableRepair,
} from "./types";
import type { ScanCursor } from "./scan-cursor";
import type { ScanDiagnostics } from "./scan-diagnostics";
import type { SourceMark } from "./lexical-window";
import {
  LINE_CLOSING,
  closersOnly,
  LINE_QUOTED,
  LINE_TEXT,
  LINE_WAIT,
  QUOTE_FITS,
  QUOTE_MISMATCH,
  QUOTE_WAIT,
  QuoteAmbiguity,
  RUN_CLOSERS,
  lineFollower,
  otherQuoteFollower,
  type LineProbe,
  type StringResume,
} from "./quote-ambiguity";
import { ownText } from "./lexical-window";
import {
  ENTITY_QUOTE,
  ESCAPED_QUOTE,
  TRIPLE_QUOTE,
  FENCE,
  fenceContent,
  openerAt,
  closeSpelling,
  closerOf,
  spellingAt,
  spellingLength,
} from "./quote-spelling";
import {
  APOSTROPHE,
  BACKSLASH,
  CLOSE_BRACE,
  COLON,
  COMMA,
  ESCAPE,
  isSeparator,
  CR,
  LF,
  LOWER_U,
  OPEN_BRACE,
  QUOTE,
  IS_WS,
  ST_KEY,
  hexValue,
} from "./chars";

export type ScalarRead<T = unknown> = {
  /**
   * `cut`: the input ENDED inside this token and it is a literal or number the source never
   * finished (`tru`, `1e`, `-`). There is no value; the scanner drops the member or element as if
   * the value never arrived, and reports it. `stopped` leaves a typed storage failure and bounded
   * recovery; the scanner must not install its original completed value or rewind the refusal.
   */
  status: "done" | "none" | "wait" | "cut" | "stopped";
  value: T;
  quoted: boolean;
  /** Finite literal evidence preserved when bounded streaming releases its original spelling. */
  literalSpelling?: string;
};

export type QuotedSource = {
  readonly carryFrom: number | undefined;
  readonly rawHeld: number;
  beginCarry(at: number, quote: string): void;
  part(until: number, ambiguous: boolean): void;
  end(until: number, ambiguity: QuoteAmbiguity | undefined): void;
  keepCarry(until: number, ambiguity: QuoteAmbiguity): void;
};

/**
 * The last code unit of a banked text, from `tracked` unless `bank` handed the text out as fragments
 * and kept at most one held unit, which is then read directly at no cost.
 */
const lastUnit = (text: string, tracked: number): number =>
  text.length > 1 ? tracked : text.charCodeAt(text.length - 1);

// Quote continuation owns decoded tails and replay; bare recovery shares its storage hooks.
export class QuotedReader {
  // LexicalWindow owns bare-token continuation. String tails stay separate from decided prefixes
  // so delivery can release completed text without guessing an ambiguous suffix.
  private resume: StringResume | undefined;
  /** Whether a quotation of the other kind stands open in the string before `quotationAt`, absolute. */
  private quotation = false;
  private quotationAt = 0;
  protected partial: string | undefined;
  /** Absolute offset where the source of `pending` ends: the snapshot cut's `text` starts there. */
  partialEnd = 0;
  /** Absolute offset of the opening quote of `pending`: a view's match for it starts there. */
  partialStart = 0;
  /**
   * The cut a token reaching the END of input recorded: only the last token can, so it is written
   * once per input and never cleared. `cut.ts` reads it first.
   */
  cut: AzaJsonCut | undefined;

  constructor(
    protected readonly cursor: ScanCursor,
    protected readonly diagnostics: ScanDiagnostics,
    protected readonly opts: ResolvedOptions,
  ) {}

  beginRun(): void {
    this.partial = undefined;
    this.deliveryPaused = false;
  }

  // A batch boundary may leave readable input even when no decided fragment can be published.
  deliveryPaused = false;

  get pending(): string | undefined {
    return this.partial;
  }

  get quoteReplayCarry(): number {
    // Decoded content and replay source have separate owners and separate storage limits.
    return this.resume?.ambiguity?.releasedBefore(this.cursor.base) ?? 0;
  }

  /** How much input carry a scan may hold: `maxBuffer` binds streams only. */
  get carryBound(): number {
    return Infinity;
  }

  get openLimited(): readonly AzaJsonLimited[] | undefined {
    return this.diagnostics.build.openLimited;
  }

  /**
   * `maxBuffer` reached while a doubtful quote or line break waits for its verdict: read it as
   * content, as the decoded text already does, and drop the replay source the other reading needs
   * (HLD: the part past a limit is skipped and reported; recovery continues). That reading keeps
   * every character, where ending the string would replay the suffix as structure. Answers whether
   * there was a replay to drop.
   */
  settleReplay(): boolean {
    const resume = this.resume;
    const ambiguity = resume?.ambiguity;
    if (resume === undefined || ambiguity === undefined) return false;
    resume.ambiguity = undefined;
    this.quotedSource?.keepCarry(resume.next, ambiguity);
    this.diagnostics.build.repair("replay-cut", resume.openMark.at);
    return true;
  }

  private get continuingString(): boolean {
    return this.resume !== undefined && this.resume.next === this.cursor.pos + this.cursor.base;
  }

  get continuation(): Readonly<{ open: number; quote: number }> | undefined {
    const resume = this.continuingString ? this.resume : undefined;
    return resume === undefined ? undefined : { open: resume.openMark.at, quote: resume.quote };
  }

  clearPending(): void {
    this.partial = undefined;
  }

  /**
   * A member's word or number still undecided at the chunk edge is held whole as buffer carry;
   * past `maxBuffer` it cannot be decided, so its member is dropped and reported as `scalar-cut`
   * at the token, as a root token is (`cutScalar`), and reading goes on (root AGENTS.md "Serve
   * callers"). Returns whether it cut one.
   */
  cutCarriedToken(): boolean {
    const window = this.cursor.window;
    const build = this.diagnostics.build;
    if (build.stack.length === 0 || build.cutNext) return false;
    let at: number;
    if (window.inWord || window.inNumber)
      at = window.inWord ? window.wordStart : window.numberStart;
    else {
      // An undecided literal is rewound to its start each chunk; the caller re-reads it under
      // `cutNext`, which discards its source as it is read (`discardWord`).
      const c = this.cursor.text.charCodeAt(this.cursor.pos);
      if (Number.isNaN(c) || c === QUOTE || c === APOSTROPHE || (c < 128 && IS_WS[c] === 1))
        return false;
      at = this.cursor.base + this.cursor.pos;
    }
    build.repair("scalar-cut", at);
    build.cutNext = true;
    build.silentCut = true;
    window.discardPending();
    return true;
  }

  stopPending(): void {
    const prefix = this.partial;
    if (prefix === undefined) return;
    // Transfer banked text into terminal recovery through the normal policy/selection writer.
    // No closer or unclosed-string repair is invented; no scan may resume after this transfer.
    if (this.resume !== undefined)
      this.diagnostics.build.charge(-this.resume.text.length, this.partialStart);
    this.diagnostics.build.value(
      prefix + this.opts.cutSuffix,
      this.partialStart,
      this.partialEnd,
      true,
    );
    this.partial = undefined;
    this.resume = undefined;
  }

  // A stopped parser must not bank a string prefix after its view has been captured.
  dispose(): void {
    this.resume = undefined;
    this.partial = undefined;
    this.cut = undefined;
  }

  /**
   * The quote id of a string the key or value at the cursor opens with a spelling other than `"` or
   * `'` (`quote-spelling.ts`): 0 for none, `OPENER_WAIT` while the chunk edge cuts it. Callers ask
   * only inside a container, where a key or value begins; a root keeps its prose candidacy.
   */
  foreignOpener(c: number): number {
    if (c < 0x80 && c !== ESCAPED_QUOTE && c !== ENTITY_QUOTE && c !== FENCE) return 0;
    return openerAt(this.cursor.text, this.cursor.pos, this.cursor.atEnd);
  }

  readQuoted(c: number, state: number, depth: number): ScalarRead<string> {
    const build = this.diagnostics.build;
    if (c !== QUOTE) {
      const resumed = this.continuingString;
      const start = resumed
        ? (this.resume?.openMark.at ?? this.cursor.base) - this.cursor.base
        : this.cursor.pos;
      const startAt = start + this.cursor.base;
      if (!resumed) this.lenient(c === APOSTROPHE ? "single-quote" : "foreign-quote", start);
      const editCount = build.edits.length;
      const value = this.readString(c, state, depth);
      if (this.cursor.needMore) return { status: "wait", value, quoted: true };
      if (build.editsEnabled && build.edits.length === editCount)
        build.edit(startAt, this.cursor.pos + this.cursor.base, JSON.stringify(value));
      return { status: "done", value, quoted: true };
    }
    const value = this.readString(QUOTE, state, depth);
    return { status: this.cursor.needMore ? "wait" : "done", value, quoted: true };
  }

  /**
   * `text` as the `safeText` feature leaves it, reported at `open` when that changed it; `text`
   * itself without the feature. Every decoded string and key passes here before it leaves.
   */
  protected safeText(text: string, open: number): string {
    const feature = this.opts.safeText;
    if (feature === false) return text;
    const cleaned = feature.clean(text);
    if (cleaned !== text) this.diagnostics.build.repair("unsafe-text", open + this.cursor.base);
    return cleaned;
  }

  protected retainsScalar(state: number, depth: number): boolean {
    // Keys, root candidacy and repair edits need spelling even when a selection discards the value.
    const build = this.diagnostics.build;
    return (
      state === ST_KEY ||
      depth === 0 ||
      build.editsEnabled ||
      build.picks?.retainsScalar() !== false
    );
  }

  // Imported source readers provide raw delivery without a second quote/escape recognizer.
  protected get quotedSource(): QuotedSource | undefined {
    return undefined;
  }

  /**
   * Records the cut of a value the end of input stopped inside. Under `fragments` its `end` must say
   * so, and the only mark that value carries into `Picks` is where it ends: the end of input.
   */
  protected cutValue(
    kind: "string" | "number" | "discarded" | "literal",
    path: AzaJsonCut["path"],
    text: string,
  ): void {
    this.cut = builtCut(this.diagnostics.build, kind, path, text);
    const picks = this.diagnostics.build.picks?.delivery;
    if (picks !== undefined) picks.cutEnd = this.cursor.length + this.cursor.base;
  }

  protected relative(absolute: number): number {
    return this.cursor.relative(absolute);
  }

  private repair(kind: AzaJsonRepairKind, at: number): void {
    this.diagnostics.build.repair(kind, at + this.cursor.base);
  }

  protected edit(start: number, end: number, text: string): void {
    this.diagnostics.build.edit(start + this.cursor.base, end + this.cursor.base, text);
  }

  /** The line-break probe for the break being read, kept across feeds by absolute offset. */
  private readonly lineProbe: LineProbe = { at: -1, next: 0, phase: 0, quote: 0, depth: 0 };

  /**
   * Judges a raw line break inside a string: structure follows, text follows, or not known yet. Kept
   * out of `readString`, whose size decides whether the engine inlines into the per-character loop.
   */
  private judgeBreak(c: number, closer: number): number {
    const { text, pos, base, atEnd } = this.cursor;
    // CR, LF and CR LF are each one break, as in JavaScript; an LF after a CR was judged with it.
    if (c === LF && text.charCodeAt(pos - 1) === CR) return LINE_TEXT;
    const probe = this.lineProbe;
    if (probe.at !== pos + base) {
      // A CR whose next unit has not arrived may be half of a CR LF, which is judged after its LF.
      if (c === CR && pos + 1 === text.length && !atEnd) return LINE_WAIT;
      probe.at = pos + base;
      probe.next = probe.at + (c === CR && text.charCodeAt(pos + 1) === LF ? 2 : 1);
      probe.phase = 0;
      // A bare-word key must not inherit the quote of an earlier break's key.
      probe.quote = 0;
    }
    return lineFollower(text, base, probe, atEnd, closer);
  }

  /** Judges closers and a comma inside a string as `judgeBreak` judges a break, from `pos`. */
  private judgeRun(closer: number): number {
    const { text, pos, base, atEnd } = this.cursor;
    const probe = this.lineProbe;
    if (probe.at !== pos + base) {
      probe.at = pos + base;
      probe.next = probe.at;
      probe.phase = RUN_CLOSERS;
      probe.quote = 0;
    }
    return lineFollower(text, base, probe, atEnd, closer);
  }

  protected lenient(kind: AzaJsonSwitchableRepair, at: number, mark?: SourceMark): void {
    if (this.opts.recover[kind]) this.repair(kind, at);
    else this.refuse(at, kind, mark);
  }

  private refuse(at: number, kind?: AzaJsonSwitchableRepair, mark?: SourceMark): void {
    if (mark === undefined) this.diagnostics.fail("unparsable-span", at, kind);
    else this.diagnostics.record(this.cursor.window.errorAt("unparsable-span", mark, kind));
  }

  // Whole-input modes have no retained-content ledger; streams own banking charges and delivery.
  protected bank(
    text: string,
    _before: number,
    _start: number,
    _ambiguous: boolean,
    _until: number,
  ): string {
    return text;
  }

  /** What a splice step inserts in place of the units it skips, and which string flag it sets. */
  private splice = "";
  private spliceKind = SPLICE_TEXT;

  /**
   * The verdict on a unit that may close the string opened by `quote` (see `STEP_*`; a position is a
   * splice: read on there after inserting `splice`). Runs at most once per such unit, so it lives
   * outside `readString`, whose size decides whether the engine inlines into the per-character loop.
   * `empty`: nothing read yet; `prev`: the unit before; `open`: where the opener starts.
   */
  private closerStep(
    quote: number,
    doubled: boolean,
    empty: boolean,
    prev: number,
    open: number,
  ): number {
    const { text, pos, atEnd, length } = this.cursor;
    this.splice = "";
    this.spliceKind = SPLICE_TEXT;
    const spelling = closeSpelling(quote);
    if (spelling !== undefined) {
      // A closer spelled with several units closes only whole; a part of it is text, as a lone `"`
      // inside `"""` or `&` inside `&quot;` is.
      const found = spellingAt(text, pos, spelling);
      if (found < 0 && !atEnd) return STEP_WAIT;
      if (found > 0) return STEP_CLOSE;
      if (quote !== ESCAPED_QUOTE) return STEP_TEXT;
      if (text.charCodeAt(pos + 1) !== BACKSLASH) return STEP_PLAIN;
      // A document pasted inside a string escapes twice: `\\` is the inner document's own
      // backslash, and the escape it starts reads the next outer unit, spelled `\"` or `\\` when it
      // is a quote or a backslash.
      if (pos + 3 >= length && !atEnd) return STEP_WAIT;
      const inner = text.charCodeAt(pos + 2) === BACKSLASH ? text.charCodeAt(pos + 3) : -1;
      if (inner !== QUOTE && inner !== BACKSLASH) return STEP_ESCAPE;
      this.splice = String.fromCharCode(inner);
      return pos + 4;
    }
    if (quote === QUOTE) {
      const pair = pos + 1;
      const paired = text.charCodeAt(pair) === QUOTE;
      // Only a second quote needs the unit after it; any other unit is judged at once.
      if ((pair >= length || (paired && pair + 1 >= length)) && !atEnd) return STEP_WAIT;
      if (paired) {
        const after = text.charCodeAt(pair + 1);
        if (empty) {
          // `"""x"""`: an empty string cannot be followed by text, so three quotes open one string
          // that three quotes close. Followed by structure or a fourth quote, it is the empty string
          // the source wrote.
          if (!Number.isNaN(after) && after !== QUOTE && !isSeparator(after)) {
            this.lenient("foreign-quote", open);
            return STEP_TRIPLE;
          }
        } else if (doubled || isSpaceOrTab(prev) || isSpaceOrTab(after)) {
          // `"he said ""hi"""`: a quote doubled beside a space is one quote, as CSV and SQL escape
          // it; once a string does so, every `""` in it is one. Without the space (`["a""b"]`) it
          // is two strings missing their comma.
          if (!doubled) this.lenient("doubled-quote", pos);
          this.splice = '"';
          this.spliceKind = SPLICE_DOUBLED;
          return pair + 1;
        }
      }
      // `"x" + "y"`: JavaScript source splits a long text this way, and reading the `+` as prose
      // kept both quotes inside one value with nothing reported.
      const next = joinedString(text, pair, atEnd);
      if (next === JOIN_WAIT) return STEP_WAIT;
      if (next >= 0) {
        this.lenient("string-concatenation", pos);
        this.spliceKind = SPLICE_JOIN;
        return next;
      }
    }
    // In a string that doubles its quotes, a lone quote is the end; so is one before the `)` that
    // closes a tuple or wrapper call (`ObjectId("x")`), which prose would otherwise read on through.
    if (doubled || (this.cursor.window.parenClose && parenFollows(text, pos + 1)))
      return STEP_CLOSE;
    const prose = quoteIsText(text, pos + 1, atEnd);
    return prose === undefined ? STEP_WAIT : prose ? STEP_TEXT : STEP_CLOSE;
  }

  /**
   * A JavaScript string escape JSON lacks, at the unit `e` after a backslash: `\xHH`, `\v`, `\0`
   * not before a digit, or a line break, which continues the line and writes nothing. Returns the
   * units it reads from `e` on (`splice` holds what they stand for), 0 when `e` starts none (the
   * escape stays invalid and keeps its backslash), -1 while the chunk edge cuts it. Outside
   * `readString` for the same inlining reason as `closerStep`.
   */
  private scriptEscape(e: number): number {
    const { text, pos, atEnd, length } = this.cursor;
    let units = 1;
    if (e === LOWER_X) {
      if (pos + 2 >= length && !atEnd) return -1;
      const high = hexValue(text.charCodeAt(pos + 1));
      const low = hexValue(text.charCodeAt(pos + 2));
      if (high < 0 || low < 0) return 0;
      this.splice = String.fromCharCode(high * 16 + low);
      units = 3;
    } else if (e === LOWER_V) this.splice = "\v";
    else if (e === DIGIT_ZERO) {
      // `\01` is a legacy octal escape, not a NUL before a digit: left invalid.
      if (pos + 1 >= length && !atEnd) return -1;
      const next = text.charCodeAt(pos + 1);
      if (next >= DIGIT_ZERO && next <= DIGIT_ZERO + 9) return 0;
      this.splice = "\0";
    } else {
      if (e === CR && pos + 1 >= length && !atEnd) return -1;
      if (e === CR && text.charCodeAt(pos + 1) === LF) units = 2;
      this.splice = "";
    }
    this.lenient("javascript-escape", pos - 1);
    return units;
  }

  /** The string being read is a member's value rather than an item's. */
  private get inMember(): boolean {
    return this.diagnostics.build.pendingKeyAt !== undefined;
  }

  /**
   * Whether an odd number of quotations of the other kind stands open in the string before `pos`; one
   * between letters is an apostrophe. Counted on from the last candidate, so text without one pays
   * nothing.
   */
  private quotationOpen(quote: string, pos: number): boolean {
    const { text, base } = this.cursor;
    const letter = (at: number): boolean => {
      const c = text.charCodeAt(at) | 0x20;
      return (c >= 0x30 && c <= 0x39) || (c >= 0x61 && c <= 0x7a) || c >= 0x80;
    };
    let at = text.indexOf(quote, this.quotationAt - base);
    for (; at !== -1 && at < pos; at = text.indexOf(quote, at + 1))
      if (!letter(at - 1) || !letter(at + 1)) this.quotation = !this.quotation;
    this.quotationAt = Math.max(this.quotationAt, pos + base);
    return this.quotation;
  }

  /** Whether the quote of the other kind at the cursor may have closed the value `closer` opened. */
  private mayClose(closer: number, before: number | undefined): boolean {
    const { text, pos } = this.cursor;
    if (text.charCodeAt(pos + 1) === COLON || this.quotationOpen(text.charAt(pos), pos))
      return false;
    const verdict = otherQuoteFollower(
      text,
      pos + 1,
      before ?? text.charCodeAt(pos - 1),
      closer,
      this.inMember,
      this.cursor.atEnd,
    );
    return verdict !== QUOTE_FITS;
  }

  /** Whether a quote in doubt is text, now that the string's end is met. */
  private isText(quotation: QuoteAmbiguity, state: number, closer: number): boolean {
    return state !== ST_KEY && quotation.isText(this.cursor.window, closer, this.inMember);
  }

  /** Decodes by slices until the first escape; invalid escapes retain their source backslash. */
  private readString(opened: number, state: number, depth: number): string {
    const build = this.diagnostics.build;
    // A delivery pause resumes the same input window, without append() clearing the wait flag.
    this.cursor.needMore = false;
    const resume = this.continuingString ? this.resume : undefined;
    // `let`: an empty `""` followed by text turns out to open a `"""` string (`TRIPLE_QUOTE`).
    let quote = resume?.quote ?? opened;
    const closer = closerOf(quote);
    let closeSeq = closeSpelling(quote);
    // The quote kind that may stand for this one by mistake (`quote-mismatch`); none for the rest.
    let otherQuote = quote === QUOTE ? APOSTROPHE : quote === APOSTROPHE ? QUOTE : -1;
    /** Where the opening quote's spelling starts. */
    let open = resume === undefined ? this.cursor.pos : resume.openMark.at - this.cursor.base;
    // A fence's opener runs to the end of its language line, so its length is the text's.
    if (resume === undefined)
      this.cursor.pos =
        quote === FENCE
          ? fenceContent(this.cursor.text, open, this.cursor.atEnd)
          : open + spellingLength(quote);
    let start = resume === undefined ? this.cursor.pos : resume.contentAt - this.cursor.base;
    if (resume === undefined) {
      this.quotation = false;
      this.quotationAt = start + this.cursor.base;
    }
    // A selected value string under `fragments` is handed out as it is decided rather than banked.
    // Short undecided strings rewind to their quote; the builder still owns the started occurrence.
    const picks = build.picks?.delivery?.fragmentDelivery;
    const source = this.quotedSource;
    // Ignored values need recognition and policy, not a decoded copy. Edits, keys and root
    // candidates still need their spelling; an unlimited storage budget does not request values.
    let retain = resume?.retain ?? this.retainsScalar(state, depth);
    if (
      picks !== undefined &&
      !picks.streaming &&
      resume === undefined &&
      state !== ST_KEY &&
      depth > 0
    )
      picks.beginStreamedString();
    let out = "";
    // `out`'s last code unit, tracked wherever `out` grows. `out` holds every banked chunk of a long
    // string, and reading a character of it flattens that rope: once per chunk, so a 64 KB value
    // streamed in 4-character chunks took a second, quadratic in its length.
    let outLast = Number.NaN;
    let chunk = start;
    let dirty = false;
    let joined = false;
    /** Units the last `scriptEscape` read; assigned inside its branch test. */
    let script = 0;
    let doubled = false;
    let innerQuote = false;
    let badEscape = false;
    let chunkBadEscape = badEscape;
    let bankAt = this.cursor.pos;
    // Raw `{[` this string's text left open, never below zero, carried in `resume` because the text
    // itself may be delivered and released before a line break needs it. Every resume point is the
    // loop's stop or one held quote before it, so the loop's count is always the resume point's.
    let nest = 0;
    let bankText = out;
    let bankLast = outLast;
    let bankDirty = dirty;
    let bankBadEscape = badEscape;
    let undecided = this.cursor.length;
    /** Where an escape the end of input cut begins; it goes to the cut's text, never the value. */
    let escapeAt = -1;
    let ambiguity = resume?.ambiguity;
    let charged = resume?.text.length ?? 0;
    // Fragments relax the decoded-value limit; retainedSlice enforces source ownership separately.
    let capacity =
      source?.carryFrom === undefined
        ? !retain || picks?.streaming === true
          ? Infinity
          : build.retainedRoom + charged
        : build.retainedRoom + source.rawHeld;
    let limited = false;
    /**
     * A member's text outgrew `maxRetained`: by default it is read on unretained, as an unselected
     * string is (escapes and quotes still recognised, nothing decoded), and dropped as
     * `retained-cut` when it ends (`Builder.cutNext`). Whether the read goes on; `false` keeps the
     * stop. Root candidacy drops an unavailable root before placement; delivered fragment pieces
     * cannot be taken back.
     */
    const cutString = (): boolean => {
      if (this.opts.failFast || source !== undefined || picks?.streaming === true) return false;
      if (charged !== 0) build.charge(-charged, start);
      charged = 0;
      retain = false;
      capacity = Infinity;
      out = "";
      outLast = Number.NaN;
      chunk = this.cursor.pos;
      bankAt = chunk;
      bankText = "";
      build.cutNext = true;
      return true;
    };
    // Keys and roots are excluded: a key with a line break is no member yet, and after a root
    // string the structure this recovery protects (closers, members) cannot follow.
    const member = depth > 0 && state !== ST_KEY;
    // `missing-quote` is judged whatever its switch: off, it is refused rather than read literally,
    // because the literal reading is no honest alternative (see its kind in `types.ts`).
    const guessedEnds = member && this.opts.recover["guessed-string-end"];
    const resolveMismatch = (): string => {
      const mismatch = ambiguity;
      if (mismatch === undefined) return "";
      this.cursor.resumeAt(
        mismatch.resolve(
          this.cursor.window,
          build,
          this.opts,
          // Wrapped rather than bound: `record` returns the error it stored, and the callback slot
          // is void, so passing the method directly makes the return value look meaningful here.
          (error) => {
            this.diagnostics.record(error);
          },
        ),
      );
      if (charged !== 0) build.charge(-charged, start);
      source?.end(mismatch.end, mismatch);
      this.resume = undefined;
      return mismatch.prefix;
    };
    /**
     * The doubtful quote is text after all: what stands behind it was read while in doubt, when nothing
     * in it was judged, so it is read again.
     */
    const readOn = (quotation: QuoteAmbiguity): string => {
      const next = quotation.at + 1;
      const mark = quotation.prefix + String.fromCharCode(otherQuote);
      const text = this.bank(retain ? mark : "", charged, start, false, next);
      const contentAt = start + this.cursor.base;
      const openMark = resume?.openMark ?? this.cursor.window.mark(open);
      this.cursor.resumeAt(quotation.replay(this.cursor.window));
      this.quotation = false;
      this.quotationAt = quotation.at;
      this.resume = {
        openMark,
        contentAt,
        next,
        quote,
        text,
        retain,
        last: otherQuote,
        dirty: quotation.dirty,
        joined,
        doubled,
        innerQuote: quotation.innerQuote,
        badEscape: quotation.badEscape,
        nest: quotation.nest,
        ambiguity: undefined,
      };
      return this.readString(opened, state, depth);
    };
    if (resume !== undefined) {
      chunk = this.cursor.pos;
      out = resume.text;
      outLast = resume.last;
      bankLast = outLast;
      dirty = resume.dirty;
      joined = resume.joined;
      doubled = resume.doubled;
      innerQuote = resume.innerQuote;
      badEscape = resume.badEscape;
      nest = resume.nest;
      bankAt = this.cursor.pos;
      bankText = out;
      bankDirty = dirty;
      bankBadEscape = badEscape;
      chunkBadEscape = badEscape;
    }
    // Resume through the existing decoder tail after delivery; do not decode a caller-sized token
    // before its first piece. Lookahead still sees the real window, and EOF runs to completion.
    const end =
      picks !== undefined && picks.streaming && (!this.cursor.atEnd || source !== undefined)
        ? Math.min(this.cursor.length, this.cursor.pos + 4096)
        : this.cursor.length;
    while (this.cursor.pos < end) {
      // Under `failFast` a doubtful quote's suffix past `maxBuffer` already decides the stop
      // (the scan refuses `buffer` at the pause): reading the rest of the chunk first would only
      // decode text the stop discards.
      if (
        ambiguity !== undefined &&
        this.opts.failFast &&
        this.cursor.base + this.cursor.pos - ambiguity.at > this.opts.maxBuffer
      )
        break;
      const c = this.cursor.text.charCodeAt(this.cursor.pos);
      // A closer needs no decoded storage. Every other character must fit before it is retained;
      // a capacity stop keeps this prefix pending, even at EOF, rather than inventing a closer.
      if (
        capacity !== Infinity &&
        c !== closer &&
        (source?.carryFrom === undefined
          ? out.length + this.cursor.pos - chunk
          : this.cursor.base + this.cursor.pos - source.carryFrom) >= capacity
      ) {
        if (cutString()) continue;
        limited = true;
        break;
      }
      const wrongQuote =
        ambiguity === undefined &&
        c === otherQuote &&
        isSeparator(this.cursor.text.charCodeAt(this.cursor.pos + 1)) &&
        (state === ST_KEY || this.mayClose(closer, this.cursor.pos > chunk ? undefined : outLast));
      // A raw break is rare (JSON forbids it). The range test first leaves one comparison per
      // ordinary character: this runs on every unit of every string, as `lineEnds` once did when off.
      let lineBreak: "missing-quote" | "guessed-string-end" | undefined;
      if (
        c <= CR &&
        (c === LF || c === CR) &&
        member &&
        closeSeq === undefined &&
        ambiguity === undefined
      ) {
        const follower = this.judgeBreak(c, closer);
        // Closers end the string only when it opened none of them, so a string that did keeps them
        // whatever follows unless `guessed-string-end` reads the line: nothing is left to wait for.
        if (follower === LINE_WAIT && !(nest > 0 && !guessedEnds && closersOnly(this.lineProbe))) {
          // The break stays unread, so no fragment past it leaves before the line decides.
          undecided = this.cursor.pos;
          break;
        }
        if (follower === LINE_QUOTED || (follower === LINE_CLOSING && nest === 0))
          lineBreak = "missing-quote";
        else if (follower !== LINE_TEXT && guessedEnds) lineBreak = "guessed-string-end";
      } else if (
        (c === COMMA || ((c | 0x20) === CLOSE_BRACE && nest === 0)) &&
        member &&
        closeSeq === undefined &&
        ambiguity === undefined
      ) {
        // The same structure on one line: `"x, "b": 1` read literally closes the string at the
        // key's quote and invents members from the rest. A closer the string opened is its own.
        const follower = this.judgeRun(closer);
        if (follower === LINE_WAIT) {
          undecided = this.cursor.pos;
          break;
        }
        if (follower === LINE_QUOTED || (follower === LINE_CLOSING && nest === 0))
          lineBreak = "missing-quote";
      }
      if (wrongQuote || lineBreak !== undefined) {
        source?.part(this.cursor.pos + this.cursor.base, false);
        source?.beginCarry(
          this.cursor.pos + this.cursor.base,
          this.cursor.text.charAt(this.cursor.pos),
        );
        if (picks?.streaming === true) {
          // Both interpretations preserve this prefix; only the quote and its suffix can change.
          // Rebase the existing decoder bank so neither replay nor refunds count delivered text.
          out = this.bank(
            out + this.cursor.window.retainedSlice(chunk, this.cursor.pos),
            charged,
            start,
            false,
            this.cursor.pos + this.cursor.base,
          );
          charged = out.length;
          // The held suffix is input carry (`maxBuffer`), never recovered content: no retained stop.
          capacity = Infinity;
          outLast = lastUnit(out, outLast);
          chunk = this.cursor.pos;
          bankAt = chunk;
          bankText = out;
          bankLast = outLast;
          bankDirty = dirty;
          bankBadEscape = badEscape;
        }
        ambiguity = new QuoteAmbiguity(
          this.cursor.window,
          this.cursor.pos + this.cursor.base,
          retain ? out + this.cursor.window.retainedSlice(chunk, this.cursor.pos) : "",
          dirty,
          badEscape,
          innerQuote,
          resume?.openMark ?? this.cursor.window.mark(open),
          nest,
          lineBreak,
        );
      }
      // A unit that may close the string: whether it closes, stays text, waits, or splices in what
      // its spelling stands for is `closerStep`'s verdict, kept out of this loop so the engine still
      // inlines into it. One-unit quotes are judged inside containers only, where a quote inside
      // prose (`He said "no".`, `'it's'`) closing would read the next word as a member or item the
      // input never spelled; a root string may be followed by prose.
      let closes = c === closer;
      if (
        closes &&
        (closeSeq !== undefined ||
          (ambiguity === undefined && member && !(depth === 1 && build.listWrapped)))
      ) {
        const step = this.closerStep(
          quote,
          doubled,
          this.cursor.pos === start && out === "",
          this.cursor.pos > chunk ? this.cursor.text.charCodeAt(this.cursor.pos - 1) : outLast,
          open,
        );
        if (step === STEP_WAIT) {
          undecided = this.cursor.pos;
          break;
        }
        if (step === STEP_TEXT) {
          dirty = true;
          // Inside `"""` a lone quote is no damage.
          innerQuote ||= closeSeq === undefined;
          this.cursor.pos++;
          continue;
        }
        if (step === STEP_TRIPLE) {
          quote = TRIPLE_QUOTE;
          closeSeq = closeSpelling(quote);
          otherQuote = -1;
          this.cursor.pos += 2;
          start = this.cursor.pos;
          open = start - spellingLength(quote);
          chunk = start;
          bankAt = chunk;
          dirty = true;
          continue;
        }
        if (step >= 0 || step === STEP_ESCAPE) {
          // Keep the text before the unit, add what its spelling stands for, read on after it.
          if (this.cursor.pos > chunk) outLast = this.cursor.text.charCodeAt(this.cursor.pos - 1);
          const insert = this.splice;
          if (retain) out += this.cursor.window.retainedSlice(chunk, this.cursor.pos) + insert;
          if (insert !== "") outLast = insert.charCodeAt(0);
          if (this.spliceKind === SPLICE_DOUBLED) {
            doubled = true;
            dirty = true;
          } else if (this.spliceKind === SPLICE_JOIN) joined = true;
          // `STEP_ESCAPE` spends the outer backslash; the ordinary escape below reads the inner one.
          this.cursor.pos = step === STEP_ESCAPE ? this.cursor.pos + 1 : step;
          chunk = this.cursor.pos;
          if (step !== STEP_ESCAPE) {
            // The bank moves past the splice, so a later resume never reports it twice.
            bankAt = chunk;
            bankText = out;
            bankLast = outLast;
            bankDirty = dirty;
            bankBadEscape = badEscape;
            continue;
          }
        }
        closes = step === STEP_CLOSE;
      }
      if (closes && ambiguity !== undefined) {
        const verdict = ambiguity.probe(
          this.cursor.window,
          this.cursor.pos,
          state,
          depth > 0,
          this.cursor.atEnd,
        );
        if (verdict === QUOTE_WAIT) {
          ambiguity.capture(this.cursor.window);
          undecided = this.cursor.pos;
          break;
        }
        if (verdict === QUOTE_MISMATCH) {
          if (!this.isText(ambiguity, state, closer)) return resolveMismatch();
          if (source === undefined) return readOn(ambiguity);
        }
      }
      if (closes) {
        const tail = retain ? this.cursor.window.retainedSlice(chunk, this.cursor.pos) : "";
        this.cursor.pos += closeSeq?.length ?? 1;
        let value = out === "" ? tail : out + tail;
        // A budget-edge value will stop at placement; flatten its bounded text before ownership
        // transfers, since a short source slice can otherwise retain the caller's entire chunk.
        if (capacity !== Infinity && value.length >= capacity) value = ownText(value);
        // The banked prefix was charged as it was held; the whole value is charged when placed.
        if (charged !== 0) build.charge(-charged, start);
        if (badEscape) this.lenient("invalid-escape", open, resume?.openMark);
        if (innerQuote) this.lenient("unescaped-quote", open, resume?.openMark);
        else if (!badEscape && dirty && !this.opts.repairBroken)
          this.refuse(open, undefined, resume?.openMark);
        const cleaned = this.safeText(value, open);
        if (
          build.editsEnabled &&
          (dirty || joined || cleaned !== value) &&
          (quote === QUOTE || quote === TRIPLE_QUOTE)
        )
          this.edit(open, this.cursor.pos, JSON.stringify(cleaned));
        value = cleaned;
        source?.end(this.cursor.pos + this.cursor.base, ambiguity);
        this.resume = undefined;
        return value;
      }
      // A fence's text is raw (`closer` is its line break): a backslash in code is code.
      if (c !== BACKSLASH || closer === LF) {
        if (c < 0x20) dirty = true;
        else {
          // `| 0x20` maps `[` onto `{` and `]` onto `}`, and nothing else onto either.
          const bracket = c | 0x20;
          if (bracket === OPEN_BRACE) nest++;
          else if (bracket === CLOSE_BRACE && nest > 0) nest--;
        }
        this.cursor.pos++;
        continue;
      }
      if (this.cursor.pos > chunk) outLast = this.cursor.text.charCodeAt(this.cursor.pos - 1);
      if (retain) out += this.cursor.window.retainedSlice(chunk, this.cursor.pos);
      chunk = this.cursor.pos + 1;
      this.cursor.pos++;
      if (this.cursor.pos >= this.cursor.length) {
        if (this.cursor.atEnd) {
          dirty = true;
          escapeAt = this.cursor.pos - 1;
        } else {
          // Keep the undecided backslash unread, but bank everything before it: rewinding to
          // the opening quote rescans the growing prefix whenever slices end inside escapes.
          this.cursor.pos--;
          chunk = this.cursor.pos;
          bankAt = chunk;
          bankText = out;
          bankLast = outLast;
          bankDirty = dirty;
          bankBadEscape = badEscape;
        }
        break;
      }
      const e = this.cursor.text.charCodeAt(this.cursor.pos);
      const room = capacity - out.length;
      if (
        room < 2 &&
        e !== LOWER_U &&
        e !== QUOTE &&
        e !== APOSTROPHE &&
        !(e < 128 && ESCAPE[e] !== 0)
      ) {
        // An unknown escape preserves both source units; never manufacture a half-decoded escape.
        this.cursor.pos--;
        chunk = this.cursor.pos;
        if (cutString()) continue;
        limited = true;
        break;
      }
      if (e === LOWER_U) {
        let digits = 0;
        let code = 0;
        while (digits < 4 && this.cursor.pos + 1 + digits < this.cursor.length) {
          const h = hexValue(this.cursor.text.charCodeAt(this.cursor.pos + 1 + digits));
          if (h < 0) break;
          code = code * 16 + h;
          digits++;
        }
        if (digits < 4 && this.cursor.pos + 1 + digits === this.cursor.length) {
          // The text ends inside the escape, so no character was written yet. Mid-stream the escape
          // is left unread for the next chunk and kept out of a snapshot; at end of input it never
          // finished, so nothing is placed for it (HLD P1) — `"x\u00` recovers `"x"`, never the raw
          // `\u00`. `dirty` makes the repaired text rewrite the string rather than append a quote
          // after the half escape, which would not be JSON.
          if (this.cursor.atEnd) {
            dirty = true;
            escapeAt = this.cursor.pos - 1;
            this.cursor.pos = this.cursor.length;
          } else {
            this.cursor.pos = chunk - 1;
          }
          chunk = this.cursor.pos;
          break;
        }
        if (digits === 4) {
          if (retain) out += String.fromCharCode(code);
          outLast = code;
          this.cursor.pos += 1 + digits;
        } else {
          if (room < 2) {
            this.cursor.pos = chunk - 1;
            chunk = this.cursor.pos;
            if (cutString()) continue;
            limited = true;
            break;
          }
          dirty = true;
          badEscape = true;
          if (retain) out += "\\u";
          outLast = LOWER_U;
          this.cursor.pos++;
        }
        // `keepScriptEscapes`: the escape falls to the branch below, which keeps any escape it does
        // not decode as its backslash and character, reports it, and re-spells it in `repair`.
      } else if (
        !this.opts.keepScriptEscapes &&
        isScriptEscape(e) &&
        (script = this.scriptEscape(e)) !== 0
      ) {
        if (script < 0) {
          // Cut by the chunk edge: leave the escape unread, as a cut `\u` escape is.
          this.cursor.pos = chunk - 1;
          chunk = this.cursor.pos;
          break;
        }
        dirty = true;
        if (this.splice !== "") outLast = this.splice.charCodeAt(0);
        if (retain) out += this.splice;
        this.cursor.pos += script;
      } else {
        const known = e < 128 && ESCAPE[e] !== 0;
        const isQuote = e === QUOTE || e === APOSTROPHE;
        if (!known) {
          dirty = true;
          if (!isQuote) badEscape = true;
        }
        // Every spelling ends in the escape's own character, except a known one, which decodes to it.
        // A run of escapes reads on through `\"`, which closes a pasted document's string: one there.
        const decoded = known
          ? readKnownEscapes(
              this.cursor,
              ESCAPE[e] ?? 0,
              quote === ESCAPED_QUOTE ? 1 : room,
              retain,
            )
          : isQuote
            ? this.cursor.text.charAt(this.cursor.pos)
            : `\\${this.cursor.text.charAt(this.cursor.pos)}`;
        outLast = decoded.charCodeAt(decoded.length - 1);
        if (retain) out += decoded;
        this.cursor.pos++;
      }
      // Every escape, valid or not, moves the bank point and its flags. Text banked past it takes
      // `chunkBadEscape`; if that flag lags, a string read across chunks loses its `invalid-escape`.
      chunk = this.cursor.pos;
      chunkBadEscape = badEscape;
      bankAt = chunk;
      bankText = out;
      bankLast = outLast;
      bankDirty = dirty;
      bankBadEscape = badEscape;
    }
    if (
      !this.cursor.atEnd ||
      limited ||
      (source !== undefined && end < this.cursor.length && this.cursor.pos >= end)
    ) {
      this.cursor.needMore = true;
      ambiguity?.capture(this.cursor.window);
      // What is decided ends where the loop stopped: at the end of input, at the backslash of a
      // `\u` escape still arriving (the loop rewinds `pos` to it), or at a closer whose quote
      // mismatch waits for more input (`undecided`). One more unit is held when the last one is the
      // OTHER quote kind: whether it ends the string is read from the character after it, and a
      // banked quote would never be looked at again. Nothing else in a string looks ahead, so
      // every other character leaves at once — a selected string's fragments trail the input by at
      // most one unit, where a flat six-unit hold (the `\u` escape's length) made them trail by six.
      const stop = Math.min(this.cursor.pos, undecided);
      const safe =
        ambiguity === undefined && this.cursor.text.charCodeAt(stop - 1) === otherQuote
          ? stop - 1
          : stop;
      const tail = retain ? this.cursor.window.retainedSlice(chunk, this.cursor.pos) : "";
      // `>=`: a chunk ending exactly where an escape ends leaves `bankAt === safe === chunk`, and the
      // branch below banks only past `chunk`, so without the equality nothing moved the resume point.
      if (bankAt >= safe && bankAt > start) {
        const text = this.bank(
          bankText,
          charged,
          start,
          ambiguity !== undefined,
          bankAt + this.cursor.base,
        );
        this.resume = {
          openMark: resume?.openMark ?? this.cursor.window.mark(open),
          contentAt: start + this.cursor.base,
          next: bankAt + this.cursor.base,
          quote,
          text,
          retain,
          last: lastUnit(text, bankLast),
          dirty: bankDirty,
          joined,
          doubled,
          innerQuote,
          badEscape: bankBadEscape,
          nest,
          ambiguity,
        };
      } else if (safe > chunk) {
        // The first pass already saw every control in this tail; a held quote cannot add one.
        const text = this.bank(
          retain
            ? out +
                (safe === this.cursor.pos ? tail : this.cursor.window.retainedSlice(chunk, safe))
            : "",
          charged,
          start,
          ambiguity !== undefined,
          safe + this.cursor.base,
        );
        this.resume = {
          openMark: resume?.openMark ?? this.cursor.window.mark(open),
          contentAt: start + this.cursor.base,
          next: safe + this.cursor.base,
          quote,
          text,
          retain,
          last: lastUnit(text, this.cursor.text.charCodeAt(safe - 1)),
          dirty,
          joined,
          doubled,
          innerQuote,
          badEscape: chunkBadEscape,
          nest,
          ambiguity,
        };
      }
      // Bytes still being judged (a line break, comma or closer run, a held other quote) show as
      // text: the most likely reading, which later input revises (root AGENTS.md, streamed output).
      // Never past a backslash, whose escape may still be arriving, or the string's own quote; never
      // for keys, which name no value yet, or after a bound stopped the read (unread is no token).
      let viewEnd = this.cursor.pos;
      if (retain && !limited && state !== ST_KEY) {
        const text = this.cursor.text;
        while (viewEnd < this.cursor.length) {
          const unit = text.charCodeAt(viewEnd);
          if (unit === BACKSLASH || unit === closer) break;
          viewEnd++;
        }
      }
      const partial = retain ? out + tail + this.cursor.text.slice(this.cursor.pos, viewEnd) : "";
      // A high surrogate at the end may be the first half of a pair still arriving; showing it alone
      // would flash a replacement character in a view. At end of input it is genuinely lone and kept.
      const last = chunk < viewEnd ? this.cursor.text.charCodeAt(viewEnd - 1) : outLast;
      const held = last >= 0xd8_00 && last <= 0xdb_ff;
      this.partial = held ? partial.slice(0, -1) : partial;
      if (limited) this.partial = ownText(this.partial);
      // A held surrogate is one source character when written literally, six when it is the escape
      // just decoded: when this call read past the last escape (`chunk < viewEnd`) the surrogate is
      // the last literal character, otherwise it came from the escape that ended at `chunk`.
      const heldUnits = chunk < viewEnd ? 1 : 6;
      // Unretained (a string no view shows), a doubtful quote was read past, yet its bytes are
      // still being judged and shown nowhere: the cut's text keeps them from the quote on.
      this.partialEnd =
        !retain && ambiguity !== undefined
          ? ambiguity.at
          : viewEnd + this.cursor.base - (held ? heldUnits : 0);
      this.partialStart = open + this.cursor.base;
      if (limited) {
        // Unread input is not an unfinished token; keeping that suffix would retain the whole chunk.
        this.cut =
          state === ST_KEY
            ? builtCut(build, "between", build.ancestors(), keyText(quote, partial))
            : builtCut(
                build,
                "string",
                build.path(),
                held ? this.cursor.text.slice(this.cursor.pos - heldUnits, this.cursor.pos) : "",
              );
        build.charge(build.retainedRoom + 1, this.cursor.pos + this.cursor.base);
      }
      this.deliveryPaused = end < this.cursor.length && this.cursor.pos >= end;
      // The text before it may leave the window.
      if (this.resume !== undefined && otherQuote !== -1)
        this.quotationOpen(String.fromCharCode(otherQuote), this.resume.next - this.cursor.base);
      this.cursor.pos = this.resume === undefined ? open : this.resume.next - this.cursor.base;
      return "";
    }
    if (ambiguity !== undefined) {
      if (!this.isText(ambiguity, state, closer)) return resolveMismatch();
      if (source === undefined) return readOn(ambiguity);
    }
    source?.end(this.cursor.pos + this.cursor.base, undefined);
    if (charged !== 0) build.charge(-charged, start);
    this.lenient("unclosed-string", open, resume?.openMark);
    if (badEscape) this.lenient("invalid-escape", open, resume?.openMark);
    if (innerQuote) this.lenient("unescaped-quote", open, resume?.openMark);
    // An apostrophe that never closes is the only mark of a root like `'tis the season`, and prose
    // writes apostrophes, so the root holds no more JSON evidence than a lone word and takes that
    // word's switch: refused with its text kept unless the caller turned it on (P2 before P5).
    if (quote === APOSTROPHE && depth === 0 && state !== ST_KEY)
      this.lenient("unquoted-root-string", open, resume?.openMark);
    // The one place a cut string value is made, so the caller's `cutSuffix` added here reaches the
    // value, a match, the last fragment piece (this is that tail) and the repaired literal alike.
    // Never on a key: a key is no value, and a cut key names no member.
    const suffix = state === ST_KEY ? "" : this.opts.cutSuffix;
    const read = retain
      ? out + this.cursor.window.retainedSlice(chunk, this.cursor.pos) + suffix
      : "";
    const value = this.safeText(read, open);
    if (build.editsEnabled && this.opts.recover["unclosed-string"]) {
      if ((dirty || joined || value !== read) && (quote === QUOTE || quote === TRIPLE_QUOTE))
        this.edit(open, this.cursor.pos, JSON.stringify(value));
      else if (quote === QUOTE)
        this.edit(this.cursor.pos, this.cursor.pos, `${JSON.stringify(suffix).slice(1, -1)}"`);
    }
    // A key the end cut names no member, so the source stopped between items and the key read so far
    // is the unfinished token (`keyText`). A value keeps every character it has; only a half escape
    // is left over for the cut's text, after the key's own characters too.
    const half = escapeAt < 0 ? "" : this.cursor.text.slice(escapeAt);
    if (state === ST_KEY)
      this.cut = builtCut(build, "between", build.ancestors(), keyText(quote, value) + half);
    // A string the retained bound already dropped (`cutNext`) holds no text: it is `discarded`.
    else this.cutValue(build.cutNext ? "discarded" : "string", build.path(), half);
    this.resume = undefined;
    return value;
  }
}

const JOIN_WAIT = -2;

const isSpaceOrTab = (c: number): boolean => c === 0x20 || c === 0x09;

/** Whether `)` is the first unit at or after `from` past spaces and tabs. */
function parenFollows(text: string, from: number): boolean {
  let at = from;
  while (isSpaceOrTab(text.charCodeAt(at))) at++;
  return text.charCodeAt(at) === 0x29;
}

const LOWER_X = 0x78;
const LOWER_V = 0x76;
const DIGIT_ZERO = 0x30;
/** The units after a backslash that may start a `scriptEscape`. */
const isScriptEscape = (e: number): boolean =>
  e === LOWER_X ||
  e === LOWER_V ||
  e === DIGIT_ZERO ||
  e === LF ||
  e === CR ||
  e === 0x20_28 ||
  e === 0x20_29;

/**
 * Where the next string's text starts when the double quote before `from` is followed, past
 * whitespace and line breaks, by `+` and another opening quote; -1 when it is not, `JOIN_WAIT`
 * while those units have not arrived and input has not ended.
 */
function joinedString(text: string, from: number, atEnd: boolean): number {
  let at = from;
  let plus = false;
  while (at < text.length) {
    const c = text.charCodeAt(at++);
    if (c === 0x20 || c === 0x09 || c === 0x0a || c === 0x0d) continue;
    if (c === 0x2b && !plus) {
      plus = true;
      continue;
    }
    return plus && c === 0x22 ? at : -1;
  }
  return atEnd ? -1 : JOIN_WAIT;
}

/**
 * Whether the double quote before `from` is text inside a container's string: the first unit after
 * it, past spaces and tabs, is an ASCII letter, digit or sentence punctuation. Structure, another
 * string's opener (a missing comma), a comment, a backslash (an escaped delimiter), a line break
 * (members are written one per line, so a word after a break is the next key), controls and every
 * non-ASCII unit (Unicode spaces included) let it close. `undefined` while that unit has not
 * arrived and input has not ended. Rust's twin is `prose_after_quote`.
 */
/** A unit of a bare key word: an ASCII letter, digit, `_` or `$`. */
function isKeyUnit(c: number): boolean {
  return (
    (c >= 0x61 && c <= 0x7a) ||
    (c >= 0x41 && c <= 0x5a) ||
    (c >= 0x30 && c <= 0x39) ||
    c === 0x5f ||
    c === 0x24
  );
}

function quoteIsText(text: string, from: number, atEnd: boolean): boolean | undefined {
  let at = from;
  while (at < text.length) {
    const c = text.charCodeAt(at);
    if (c === 0x20 || c === 0x09) {
      at++;
      continue;
    }
    // A bare word a colon follows is the next member's key after a missing comma
    // (`{"a":"x" b:"y"}`): read as prose it swallowed member `b` into `a`'s text under `ok`, a wrong
    // value that looks right. Prose almost never puts a colon right after the next word, so the
    // quote closes. Rust's twin is `scalars::bare_key_follows`.
    if (isKeyUnit(c)) {
      let end = at + 1;
      while (end < text.length && isKeyUnit(text.charCodeAt(end))) end++;
      while (end < text.length && (text.charCodeAt(end) === 0x20 || text.charCodeAt(end) === 0x09))
        end++;
      if (end === text.length) return atEnd ? true : undefined;
      if (text.charCodeAt(end) === 0x3a) return false;
    }
    return (
      c > 0x20 &&
      c < 0x7f &&
      c !== 0x2c &&
      c !== 0x3a &&
      c !== 0x7b &&
      c !== 0x7d &&
      c !== 0x5b &&
      c !== 0x5d &&
      c !== 0x22 &&
      c !== 0x27 &&
      c !== 0x2f &&
      c !== 0x5c
    );
  }
  return atEnd ? false : undefined;
}

// `closerStep` verdicts; a position (>= 0) is a splice.
/** The unit closes the string. */
const STEP_CLOSE = -1;
/** The unit is text. */
const STEP_TEXT = -2;
/** The verdict needs units that have not arrived. */
const STEP_WAIT = -3;
/** The empty string's two quotes and the one after open a `"""` string. */
const STEP_TRIPLE = -4;
/** A pasted document's `\\`: bank, spend the outer backslash, read the inner escape. */
const STEP_ESCAPE = -5;
/** A pasted document's ordinary escape, read as any escape is. */
const STEP_PLAIN = -6;

const SPLICE_TEXT = 0;
const SPLICE_DOUBLED = 1;
const SPLICE_JOIN = 2;
