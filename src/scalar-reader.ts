// SPDX-License-Identifier: Apache-2.0

import { QuotedReader } from "./quoted-reader";
import type { ScalarRead } from "./quoted-reader";
import { OPENER_WAIT } from "./quote-spelling";

import { builtCut } from "./cut";
import { numberKind, wordValue, WORD_TEXT, type WordValue, type SOURCE_VALUE } from "./bare-values";
import type { NumberDrain, WordDrain } from "./lexical-window";
import { AzaJsonExactNumber } from "./exact-number";
import { jsonSpelling, MAX_FINITE_INT_DIGITS, needsExact } from "./number-fidelity";
import { TOKEN_DONE, TOKEN_INTEGER, TOKEN_STATUS, TOKEN_WAIT } from "./lexical-window";
import {
  NUMBER_PLUS,
  NUMBER_MINUS,
  NUMBER_HEX,
  NUMBER_BINARY,
  NUMBER_OCTAL,
  NUMBER_SEPARATED,
  NUMBER_UNFINISHED,
} from "./number-token";
import {
  endsScalar,
  APOSTROPHE,
  BACKSLASH,
  DOT,
  IS_WS,
  isSeparator,
  isDelimiter,
  isExtraWhitespace,
  MINUS,
  NINE,
  PLUS,
  QUOTE,
  ST_KEY,
  ZERO,
} from "./chars";
import { cutLiteral, literalOf, mayBecomeLiteral } from "./literal";

// One reader instance keeps quoted and bare recovery on the same streaming ledger.
export class ScalarReader extends QuotedReader {
  /** What `chargeToken` has charged for the word or number still being read. */
  private chargedToken = 0;

  /**
   * Charges a word or number still being read against `maxRetained`, as `bank` charges a string:
   * the buffer releases the token's text into its `parts`, so `maxBuffer` no longer sees it and one
   * endless token (`[1, 2333…`) would otherwise grow without any limit. The charge is returned once
   * the token completes, since a finished value is charged when it is placed.
   */
  private chargeToken(waiting: boolean): void {
    // Placement judges members; candidacy judges roots. Once a word cannot become a literal,
    // excess spelling can be discarded without changing its type; numbers, undecided literals and
    // published fragments need their own continuations.
    if (this.cutsTokens()) {
      if (this.cursor.window.tokenLimited && !this.diagnostics.build.cutNext) {
        const build = this.diagnostics.build;
        // A discarded member keeps its grammar cursor, never its oversized spelling.
        if (
          build.picks?.delivery?.fragmentDelivery === undefined &&
          !this.cursor.window.inNumber &&
          !mayBecomeLiteral(this.cursor.window.pendingRaw.trimEnd())
        )
          build.cutNext = true;
        else build.charge(build.retainedRoom + 1, this.cursor.base + this.cursor.pos);
      }
      return;
    }
    const held = waiting ? this.cursor.window.released : 0;
    if (held === this.chargedToken && !this.cursor.window.tokenLimited) return;
    const build = this.diagnostics.build;
    if (held !== this.chargedToken)
      build.charge(held - this.chargedToken, this.cursor.base + this.cursor.pos);
    this.chargedToken = held;
    if (this.cursor.window.tokenLimited)
      build.charge(build.retainedRoom + 1, this.cursor.base + this.cursor.pos);
  }

  /** Members are cut at placement; root candidacy discards unavailable roots before placement. */
  private cutsTokens(): boolean {
    return !this.opts.failFast && this.diagnostics.build.retainedRoom !== Infinity;
  }

  /**
   * Waiting tokens may use the whole bound until placement or candidacy judges the completed value;
   * fail-fast keeps only the room left, as a stopped string's prefix is held.
   */
  private tokenCapacity(): number {
    return this.cutsTokens()
      ? this.opts.maxRetained
      : this.diagnostics.build.retainedRoom + this.chargedToken;
  }

  readWord(
    state: number,
    depth: number,
    prefix?: string | null,
    prefixStart?: number,
  ): ScalarRead<string> {
    const before = this.cursor.pos;
    const pieces = this.wordPieces(state, depth);
    const result = this.cursor.window.word(
      this.cursor.pos,
      this.cursor.atEnd,
      // Structural where candidacy is still being decided: at the root, and in key position.
      depth === 0 || state === ST_KEY,
      depth > 0,
      prefix,
      prefixStart,
      this.tokenCapacity(),
      pieces,
    );
    this.cursor.pos = this.cursor.window.cursor;
    this.chargeToken(result === TOKEN_WAIT);
    if (result === TOKEN_WAIT) {
      this.cursor.needMore = true;
      // A pause hands over what this read consumed, so it needs progress: a word whose next
      // character must wait for more input (`\` that may escape a delimiter) consumed nothing, and
      // pausing there re-ran the same read forever once a buffer cut was pending (`[-Infinity` +
      // `\` under `maxBuffer: 8` never returned). With no progress it is a plain wait.
      this.deliveryPaused =
        (this.diagnostics.build.cutNext ||
          (pieces !== undefined && this.cursor.pos >= before + 4096)) &&
        this.cursor.pos > before &&
        this.cursor.pos < this.cursor.length;
      return { status: "wait", value: "", quoted: false };
    }
    const word = result === TOKEN_DONE ? this.cursor.window.wordValue : "";
    if (this.cursor.window.wordRaw === null) this.diagnostics.build.cutNext = true;
    if (result === TOKEN_DONE && this.diagnostics.build.cutNext) this.cursor.window.dropToken();
    const value = state === ST_KEY ? this.cursor.window.retainedText(word) : word;
    const mark = this.cursor.window.wordSpaceMark;
    if (result === TOKEN_DONE && mark !== undefined) {
      const window = this.cursor.window;
      if (this.opts.recover["non-json-whitespace"])
        this.diagnostics.build.repair("non-json-whitespace", mark.at);
      else this.diagnostics.record(window.errorAt("unparsable-span", mark, "non-json-whitespace"));
      const raw = window.wordRaw;
      if (raw !== null)
        for (let i = value.length; i < raw.length; i++) {
          if (isExtraWhitespace(raw.charCodeAt(i))) {
            const at = this.cursor.pos + this.cursor.base - raw.length + i;
            this.diagnostics.build.edit(at, at + 1, " ");
          }
        }
    }
    if (
      state === ST_KEY &&
      this.limitCompleted(value, state, this.cursor.window.wordStart, this.cursor.window.wordRaw)
    )
      return { status: "stopped", value: "", quoted: false };
    return {
      status:
        value === "" &&
        !this.diagnostics.build.cutNext &&
        this.diagnostics.build.picks?.delivery?.fragmentDelivery?.streaming !== true
          ? "none"
          : "done",
      value,
      quoted: false,
    };
  }

  read(c: number, state: number, depth: number): ScalarRead {
    if (c === QUOTE || c === APOSTROPHE) return this.readQuoted(c, state, depth);
    if (depth > 0) {
      const quote = this.foreignOpener(c);
      if (quote === OPENER_WAIT) {
        this.cursor.needMore = true;
        return { status: "wait", value: undefined, quoted: true };
      }
      if (quote !== 0) return this.readQuoted(quote, state, depth);
    }
    // A cut member (`cutNext`) is not held for its literal: it is read on and discarded.
    if ((c === MINUS || c === PLUS || c === DOT) && !this.diagnostics.build.cutNext) {
      const read = this.signedLiteral(depth);
      if (read !== undefined) return read;
    }
    if ((c >= ZERO && c <= NINE) || c === MINUS || c === PLUS || c === DOT) {
      const token = this.scanNumber(depth);
      if (this.cursor.needMore) return { status: "wait", value: undefined, quoted: false };
      const ends = this.cursor.atEnd && this.cursor.pos === this.cursor.length;
      if (ends && (token & NUMBER_UNFINISHED) !== 0)
        return this.cutToken(this.cursor.window.numberRaw);
      // A number is only a number if what follows it could follow a scalar. `1_000` otherwise reads
      // as `1` — a value the source never wrote — and leaves `_000` to become an invented key whose
      // value swallows the next member. Continue consumed digits into the same word so chunk
      // compaction cannot drop source text.
      const follower = this.cursor.text.charCodeAt(this.cursor.pos);
      if (
        !endsScalar(follower) &&
        !(follower === 0x29 && this.cursor.window.parenClose) &&
        !(follower === BACKSLASH && isDelimiter(this.cursor.text.charCodeAt(this.cursor.pos + 1)))
      ) {
        const raw = this.cursor.window.numberRaw;
        const from = this.cursor.window.numberStart;
        if (raw === null) this.diagnostics.build.cutNext = true;
        const whole = this.readWord(state, depth, raw, from);
        if (whole.status !== "done") return whole;
        return this.finishWord(whole.value, state, depth);
      }
      // Only settled numeric spelling may convert or spend the numeric-policy error budget.
      const value = this.readNumber(depth, state, token);
      // A valid number the end touched may be the start of a longer one (`12` of `123`). At the
      // root it is the whole document and complete; in a container the source stopped inside it.
      // A token kept as its text (`01`) was already cut as the string it is.
      if (ends && depth > 0 && typeof value !== "string") {
        if (value === undefined && this.cursor.window.sourceDiscarded)
          this.cut = builtCut(
            this.diagnostics.build,
            "discarded",
            this.diagnostics.build.path(),
            "",
          );
        else this.cutValue("number", this.diagnostics.build.path(), "");
      }
      if (
        this.limitCompleted(
          value,
          state,
          this.cursor.window.numberStart,
          this.cursor.window.numberRaw,
        )
      )
        return { status: "stopped", value: undefined, quoted: false };
      return { status: "done", value, quoted: false };
    }
    const word = this.readWord(state, depth);
    if (word.status !== "done") return word;
    return this.finishWord(word.value, state, depth);
  }

  protected wordPieces(state: number, depth: number): WordDrain | undefined {
    return state !== ST_KEY && depth > 0 && this.opts.recover["unquoted-string"]
      ? this.diagnostics.build.picks?.delivery?.fragmentDelivery?.wordPieces
      : undefined;
  }

  /**
   * A literal led by a sign or a dot that names a number (`-Infinity`, `-inf`, `+Inf`, `.nan`,
   * `-nan(ind)`; `literal.ts`), read with a number's boundary: a bare word may hold spaces, but
   * `[-Infinity 2]` holds two numbers, so the literal ends at the first space or separator.
   * `undefined` when the run is no such literal, so the number reader takes it (`-1`, `.5`). A run
   * the chunk ends inside waits while it may still become one (`-`, `-In`).
   */
  private signedLiteral(depth: number): ScalarRead | undefined {
    const text = this.cursor.text;
    const start = this.cursor.pos;
    let end = start + 1;
    while (end < this.cursor.length) {
      const next = text.charCodeAt(end);
      if (
        isExtraWhitespace(next) ||
        (next === BACKSLASH && isDelimiter(text.charCodeAt(end + 1))) ||
        (next < 128 && (IS_WS[next] === 1 || isSeparator(next))) ||
        (next === 0x29 && this.cursor.window.parenClose)
      )
        break;
      end++;
    }
    const run = text.slice(start, end);
    // Only a run touching the chunk's end may still grow: the loop above stops at a backslash only
    // when its follower is a delimiter already in view, so that run is finished.
    if (!this.cursor.atEnd && end === this.cursor.length) {
      if (!mayBecomeLiteral(run)) return undefined;
      this.cursor.needMore = true;
      return { status: "wait", value: undefined, quoted: false };
    }
    // Cut by the end inside a value, the word reads by the cut rule (`-Infi`); never as a bare root,
    // whose candidacy only whole forms may decide.
    const found = end === this.cursor.length ? cutLiteral(run, depth > 0) : literalOf(run);
    const read = typeof found === "object" ? found : undefined;
    if (read === undefined || typeof read.value !== "number") return undefined;
    this.cursor.pos = end;
    let allowed = true;
    if (read.kind !== undefined) {
      allowed = this.opts.recover[read.kind];
      this.lenient(read.kind, start);
    }
    // Refused, the word is its text: both readings exist and only the caller's switch picks.
    if (this.diagnostics.build.editsEnabled)
      this.edit(start, end, allowed ? "null" : JSON.stringify(run));
    if (allowed && read.cut)
      this.cutValue("literal", this.diagnostics.build.path(), this.cursor.window.retainedText(run));
    return { status: "done", value: allowed ? read.value : run, quoted: false };
  }

  /** Both bare-word routes reject unfinished literal prefixes rather than inventing prose. */
  protected finishWord(word: string, state: number, depth: number): ScalarRead {
    return this.finishRetainedWord(word, state, depth);
  }

  protected finishRetainedWord(word: string, state: number, depth: number): ScalarRead {
    // A word's raw text keeps its trailing spaces, since a bare word may contain spaces. A word the
    // source followed with a space was finished by the source, so it is not cut.
    const raw = this.cursor.window.wordRaw;
    if (raw === null) return this.finishDiscardedWord(depth);
    const ends =
      this.endsInput(this.cursor.window.wordStart, raw) && raw.trimEnd().length === raw.length;
    const found = ends && word !== "" ? cutLiteral(word, depth > 0) : undefined;
    if (found === "undecided") return this.cutToken(raw);
    const cut = ends && depth > 0 && state !== ST_KEY;
    const value = this.decodeWord(word, depth, cut);
    // A literal the end cut short (`[1,tru`) shows the value it most likely spells; the cut says so
    // and keeps the spelling. Refused, it was decoded as text, which the text cut already marks.
    if (cut && typeof value !== "string" && typeof found === "object" && found.cut)
      this.cutValue("literal", this.diagnostics.build.path(), this.cursor.window.retainedText(raw));
    if (this.limitCompleted(value, state, this.cursor.window.wordStart, raw))
      return { status: "stopped", value: undefined, quoted: false };
    return { status: "done", value, quoted: false };
  }

  // Whole-input readers have no retained-storage ceiling; stream modes supply the bounded reader.
  protected limitCompleted(
    _value: unknown,
    _state: number,
    _start: number,
    _raw: string | null,
  ): boolean {
    return false;
  }

  protected finishDiscardedWord(depth: number): ScalarRead {
    // Policy still applies, but insertion must discard the member instead of inventing empty text.
    this.diagnostics.build.cutNext = true;
    wordValue(this.cursor.window, this.diagnostics, this.opts, undefined, depth);
    if (this.cursor.atEnd && this.cursor.pos === this.cursor.length)
      this.cut = builtCut(this.diagnostics.build, "discarded", this.diagnostics.build.path(), "");
    return { status: "done", value: undefined, quoted: false };
  }

  /**
   * The value of an unquoted token read as its own text: a bare word, or a number JSON cannot spell
   * (`01`). One the end of a final input touched, as a value inside a container, is a string still
   * arriving (`{"status": complet`), so it is cut exactly like a quoted one: `cut` names its item and
   * `cutSuffix` goes onto the value and its repaired text alike. Recognized literals bypass string
   * recovery, so the suffix never changes their type.
   */
  protected unquotedString(text: string, start: number, end: number, cut: boolean): string {
    const owned = this.cursor.window.retainedText(text);
    const value = this.safeText(cut ? owned + this.opts.cutSuffix : owned, start);
    if (cut) this.cutValue("string", this.diagnostics.build.path(), "");
    // Only repaired text needs JSON spelling; value-only recovery must not allocate it.
    if (this.diagnostics.build.editsEnabled) this.edit(start, end, JSON.stringify(value));
    return value;
  }

  /** A literal or number the end of input cut undecided (`tr`, `1e`): no value, and its item is `missing`. */
  protected cutToken(raw: string | null): ScalarRead {
    this.cut = builtCut(
      this.diagnostics.build,
      raw === null ? "discarded" : "missing",
      this.diagnostics.build.path(),
      raw === null ? "" : this.cursor.window.retainedText(raw),
    );
    if (raw === null) {
      // Missing-item cleanup would hide the storage loss; the insertion owner reports it once.
      this.diagnostics.build.cutNext = true;
      return { status: "done", value: undefined, quoted: false };
    }
    return { status: "cut", value: undefined, quoted: false };
  }

  /**
   * Whether a token reaches the last character of a FINAL input. A token followed by anything — even
   * whitespace — was finished by the source, and mid-stream the input may still continue it.
   */
  protected endsInput(start: number, raw: string): boolean {
    return this.cursor.atEnd && this.relative(start) + raw.length === this.cursor.length;
  }

  // Recognition may become a word; conversion and policy must wait for the follower.
  protected scanNumber(depth: number, pieces?: NumberDrain): number {
    const before = this.cursor.pos;
    const token = this.cursor.window.numberToken(
      this.cursor.pos,
      this.cursor.atEnd,
      depth > 0,
      this.tokenCapacity(),
      pieces,
    );
    this.cursor.pos = this.cursor.window.cursor;
    this.chargeToken(token === TOKEN_WAIT);
    if (token === TOKEN_WAIT) {
      this.cursor.needMore = true;
      // A split sign/radix prefix needs more input; only a full delivery batch may resume now.
      this.deliveryPaused =
        pieces !== undefined &&
        this.cursor.pos >= before + 4096 &&
        this.cursor.pos < this.cursor.length;
    }
    return token;
  }

  /**
   * Keep ordinary fractions as doubles; preserve other numbers exactly when a double would change
   * their value, and every number in exact mode. Invalid tokens remain source text, never a guess.
   * Policy-permitted dialect repairs and exact values share one JSON spelling. Normalize radix
   * integers with BigInt so values above 2^53 cannot lose digits before either consumer sees them.
   */
  protected readNumber(
    depth: number,
    state: number,
    token: number,
  ): number | string | AzaJsonExactNumber | typeof SOURCE_VALUE | undefined {
    const raw = this.cursor.window.numberRaw;
    if (raw === null) {
      // Never coerce absent spelling into zero; source loss drops this member.
      numberKind(this.cursor.window, this.diagnostics, this.opts, depth, token);
      this.diagnostics.build.cutNext = true;
      return undefined;
    }
    const start = this.relative(this.cursor.window.numberStart);
    // A token that is no number stays its source text (P1). At the root that text is the whole value,
    // an unquoted string with no JSON evidence, so it takes the same verdict a lone word does.
    if (numberKind(this.cursor.window, this.diagnostics, this.opts, depth, token) === "string") {
      const cut =
        depth > 0 && state !== ST_KEY && this.endsInput(this.cursor.window.numberStart, raw);
      return this.unquotedString(raw, start, this.cursor.pos, cut);
    }
    // Selection can discard this leaf only after syntax and policy settle; keys, root evidence
    // and repair edits still retain it. No caller can use its conversion or owned digits otherwise.
    if (!this.retainsScalar(state, depth)) return 0;
    const negative = (token & NUMBER_MINUS) !== 0;
    const positive = (token & NUMBER_PLUS) !== 0;
    const digitsAt = negative || positive ? 1 : 0;
    const radix = (token & (NUMBER_HEX | NUMBER_BINARY | NUMBER_OCTAL)) !== 0;
    // The window admits `_` only between two digits where JavaScript and Python both allow it, so
    // dropping every one leaves the number the source wrote. Neither `Number` nor `BigInt` accepts it.
    const plain = token & NUMBER_SEPARATED ? raw.replaceAll("_", "") : raw;
    // The scanner and guards below establish canonical integer syntax. Beyond 309 digits,
    // ordinary mode must keep it exact too; conversion and another digit scan add no evidence.
    if (
      (this.opts.exactNumbers || raw.length - digitsAt > MAX_FINITE_INT_DIGITS) &&
      (token & TOKEN_STATUS) === TOKEN_INTEGER &&
      plain === raw &&
      !positive &&
      // An integer-shaped scan can contain only its sign; exact mode must not bypass validation.
      raw.length > digitsAt &&
      (raw.charCodeAt(digitsAt) !== ZERO || raw.length === digitsAt + 1)
    ) {
      return new AzaJsonExactNumber(this.cursor.window.retainedText(raw));
    }
    // Exact output never uses the double; the scanner has already settled syntax and policy.
    // Skip the redundant native conversion, which cannot yield during a large token.
    let value = radix || this.opts.exactNumbers ? 0 : Number(plain);
    let text: string;
    if (radix) {
      // `BigInt` reads the `0x`/`0b`/`0o` prefix itself, in either case, and the window admitted only
      // digits of that radix after it, so this cannot throw.
      const magnitude = BigInt(plain.slice(digitsAt));
      text = negative ? `-${magnitude}` : String(magnitude);
      if (!this.opts.exactNumbers) value = Number(text);
    } else {
      text = jsonSpelling(plain);
    }
    if (text !== raw) this.edit(start, this.cursor.pos, text);
    return this.opts.exactNumbers || needsExact(text, value)
      ? new AzaJsonExactNumber(this.cursor.window.retainedText(text))
      : value;
  }

  protected decodeWord(
    word: string,
    depth: number,
    cut: boolean,
  ): Exclude<WordValue, typeof WORD_TEXT> {
    const value = wordValue(this.cursor.window, this.diagnostics, this.opts, word, depth, cut);
    if (value !== WORD_TEXT) return value;
    const start = this.relative(this.cursor.window.wordStart);
    return this.unquotedString(word, start, start + word.length, cut);
  }
}
