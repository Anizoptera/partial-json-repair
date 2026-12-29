// SPDX-License-Identifier: Apache-2.0

import type { AzaJsonSwitchableRepair } from "./types";

// What a bare word means as a literal value: the ONE table and the ONE rule every TypeScript reader
// calls (word values, cut words, stream candidates), mirroring the Rust crate's `scalars/literal.rs`
// row for row; a change to a row changes both in the same commit.
//
// The rule, after at most one leading sign (`+`, `-`, or the typographic minus `−`), in any ASCII
// case:
// - a word the input finished (a delimiter follows) is a literal only when it IS a form printers
//   write (`FORMS`); `[tru, 1]` keeps `tru` as text, since guessing at a typo mid-input risks the
//   worst failure here, a wrong value that looks right;
// - a word the input ENDED inside (`cutLiteral`) is a form's value once it reaches a form or a cut
//   floor (`tru`, `Infi`), undecided while shorter (`tr`), and text otherwise: truncation is the one
//   place a short form is evidence, not a guess, so only there is it read.
// A sign negates infinity, is ignored on NaN (printers write `-nan`) and makes any other word text.

/** A literal's value: JSON's own, or one JSON cannot spell (`undefined` stands for itself). */
export type LiteralValue = boolean | null | number | undefined;

export interface LiteralRead {
  readonly value: LiteralValue;
  /**
   * The repair the spelling itself is (`null-alias` for `None`, `non-json-literal` for `nan`,
   * `literal-case` for `True`); absent for JSON's own spelling in its own case, whole or cut.
   */
  readonly kind: AzaJsonSwitchableRepair | undefined;
  /**
   * The end of input cut the word short of every form (`tru`, `Infi`): the value is shown and the
   * `literal` cut keeps the spelling, so the caller sees it was never written whole.
   */
  readonly cut: boolean;
}

/**
 * Every unsigned form of a literal value that real text carries into JSON. The admission test for a
 * row: some printer, serializer or model actually WRITES this text where a JSON value goes; a
 * spelling admitted only because a language can name the value in source code fails it. Lowercase,
 * and case is never listed: matching ignores ASCII case, because printers capitalise (C `%F` prints
 * `NAN`) and models vary it. Signs are never listed: one leading sign is read for every row alike.
 * The report kind is derived, never stored (`read`).
 *
 * Rejected: `f64::NAN`, `np.nan`, `float('nan')`, `Number.NaN` (source-code names no printer writes);
 * `NA`, `yes`/`no`/`on`/`off`, `T`/`F`, `missing`/`nothing`, `NaT` (also ordinary text, so reading one
 * as a value where the writer meant text is a wrong value that looks right); typos (`ture`); MSVC's
 * short-precision shapes (`1.#J`: `printf` rounds the form's own characters, so they name no value);
 * MSVC's `nan(snan)` (printed only for a signalling NaN, which arithmetic never produces).
 */
// Built inside a function: as a call argument, the `Number.POSITIVE_INFINITY` read counts as possible
// work to esbuild, which then keeps this module in bundles that never parse.
const FORMS = /* @__PURE__ */ ((): readonly (readonly [string, LiteralValue])[] => [
  // JSON's own; another case (`True`, `NULL`: Python, SQL, models) reports `literal-case`.
  ["null", null],
  ["true", true],
  ["false", false],
  // Python `repr`/`str(dict)`, the commonest slip of a program or model emitting "JSON".
  ["none", null],
  // Ruby `inspect`, Lua, Go and Swift printing, Lisp.
  ["nil", null],
  // YAML's null, from YAML mixed into JSON-shaped output.
  ["~", null],
  // JavaScript's `NaN`, Python `json.dumps` (`allow_nan` defaults to on), Java, Jackson, Gson, .NET,
  // Go, Rust `Display`; lowercase from C `printf` and Python `repr`; glibc's `-nan`.
  ["nan", Number.NaN],
  // MSVC since 2015: its indefinite NaN (`0.0/0.0`), usually printed `-nan(ind)`.
  ["nan(ind)", Number.NaN],
  // YAML's NaN.
  [".nan", Number.NaN],
  // C `printf`, Python `repr`, Rust `Display`, Go's `+Inf`.
  ["inf", Number.POSITIVE_INFINITY],
  // JavaScript, Python `json.dumps`, Java, Ruby, .NET before Core 3.0.
  ["infinity", Number.POSITIVE_INFINITY],
  // .NET Core 3.0+ `ToString()`, and typeset output: `∞`, built from its code point because a bundle
  // read as Latin-1 would corrupt the literal character.
  [String.fromCharCode(0x22_1e), Number.POSITIVE_INFINITY],
  // YAML's infinity.
  [".inf", Number.POSITIVE_INFINITY],
  // MSVC before 2015 (`printf`, `iostream`), from C and C++ programs printing JSON by hand: the
  // mantissa `1`, then `#` and the class, then `0`s padding the precision (`%f` prints `1.#INF00`,
  // `-1.#IND00`); the padding is read by `names`, never listed. `IND` is the indefinite NaN
  // `0.0/0.0` gives, `QNAN`/`SNAN` the other quiet and signalling NaNs.
  ["1.#inf", Number.POSITIVE_INFINITY],
  ["1.#ind", Number.NaN],
  ["1.#qnan", Number.NaN],
  ["1.#snan", Number.NaN],
  // JavaScript, from JSON-like text built by concatenation or written by a model.
  ["undefined", undefined],
])();

/**
 * The shortest prefixes the end of input may cut a form to and still be read as its value, for forms
 * with no shorter printed form to start from (`inf` already starts `infinity`'s, `nan` `nan(ind)`'s).
 * Each is where a prefix stops being an ordinary word or too thin to trust: `nu`, `tr` mean nothing
 * alone and `fal` is thin, while `nul`, `tru`, `fals` are plainly the literal; `und`, `unde` are
 * words, `undef` the known abbreviation. A form with no floor (`none`: `no`, `non` are words) is
 * read at a cut only whole.
 */
const CUT_FLOORS: readonly string[] = ["nul", "tru", "fals", "undef"];

/**
 * The longest word that can name a literal: the longest form after a one-character sign. A reader
 * bounding how long it holds an undecided word asks this, never a number of its own, so a new form
 * cannot be cut short by a stale bound elsewhere. Lengths are UTF-16 units here.
 */
export const MAX_LITERAL_LEN = /* @__PURE__ */ ((): number =>
  1 + Math.max(...FORMS.map(([form]) => form.length)))();

// Every reader calls the rule on every bare word, numbers included, and stream readers call
// `mayBecomeLiteral` as a word grows: so the rule works by index on the caller's string and
// allocates nothing until it returns a read, and a word whose first character no form starts with
// costs one lookup, never a table walk.
const FIRST = /* @__PURE__ */ ((): ReadonlySet<number> =>
  new Set(FORMS.flatMap(([form]) => [form.charCodeAt(0), form.toUpperCase().charCodeAt(0)])))();

const PLUS = 0x2b;
const ONE = 0x31;
const ZERO = 0x30;
const MINUS = 0x2d;
const TYPOGRAPHIC_MINUS = 0x2212;

/** Units of the one leading sign `word` carries: 0 or 1 (every sign is one UTF-16 unit). */
const signLength = (word: string): number => {
  const c = word.charCodeAt(0);
  return c === PLUS || c === MINUS || c === TYPOGRAPHIC_MINUS ? 1 : 0;
};

/** Only a number takes a sign, and NaN and infinity are the numbers here (`-inf`, glibc's `-nan`). */
const takesSign = (value: LiteralValue): boolean => typeof value === "number";

/** ASCII `A`-`Z` folds to lowercase by setting bit 0x20; nothing else folds. */
const fold = (c: number): number => (c >= 0x41 && c <= 0x5a ? c | 0x20 : c);

/** Whether `a[aFrom..]` and `b[bFrom..]` agree for `length` units, ASCII case ignored. */
const same = (a: string, aFrom: number, b: string, bFrom: number, length: number): boolean => {
  for (let at = 0; at < length; at++)
    if (fold(a.charCodeAt(aFrom + at)) !== fold(b.charCodeAt(bFrom + at))) return false;
  return true;
};

/** Whether lowercase `form` begins with `word[from..]`, in any ASCII case. */
const begins = (form: string, word: string, from: number): boolean =>
  word.length - from <= form.length && same(form, 0, word, from, word.length - from);

/**
 * Whether `word[from..]` IS lowercase `form`, in any ASCII case; an MSVC form (`1.#`) may carry any
 * run of `0`s after it, its `printf` precision padding. Padding is unbounded, so a stream holding a
 * growing word past `MAX_LITERAL_LEN` releases a longer padded form as text before the end of input
 * decides it; the finished word is still read.
 */
const names = (form: string, word: string, from: number): boolean => {
  const end = from + form.length;
  if (end > word.length || !same(form, 0, word, from, form.length)) return false;
  for (let at = end; at < word.length; at++)
    if (form.charCodeAt(0) !== ONE || word.charCodeAt(at) !== ZERO) return false;
  return true;
};

/** Whether `word[from..]` begins with lowercase `prefix`, in any ASCII case. */
const startsWith = (word: string, from: number, prefix: string): boolean =>
  prefix.length <= word.length - from && same(word, from, prefix, 0, prefix.length);

// A `1` starts a form only once `.#` follows: `1` and `1.` are numbers, and a cut number held back
// as an undecided literal would be dropped instead of read.
const canStart = (word: string, from: number): boolean => {
  if (from === word.length) return true;
  const c = word.charCodeAt(from);
  return c === ONE ? word.startsWith(".#", from + 1) : FIRST.has(c);
};

/** `word[from..]` read as `form`'s `value`: the sign applied and the repair kind derived. */
const read = (
  form: string,
  value: LiteralValue,
  word: string,
  from: number,
  cut: boolean,
): LiteralRead | undefined => {
  if (from > 0 && !takesSign(value)) return undefined;
  let kind: AzaJsonSwitchableRepair | undefined = "null-alias";
  if (typeof value === "number" || value === undefined) kind = "non-json-literal";
  // JSON's own word is no repair in its own (lower) case; another case is (`True`, `NUL`).
  else if (form === "null" || form === "true" || form === "false")
    kind = word.startsWith(form.slice(0, word.length - from), from) ? undefined : "literal-case";
  const negative = from > 0 && word.charCodeAt(0) !== PLUS;
  return {
    value: value === Number.POSITIVE_INFINITY && negative ? Number.NEGATIVE_INFINITY : value,
    kind,
    cut,
  };
};

/**
 * The first form `word[from..]` begins, in any ASCII case; a signed word may begin only a value that
 * takes a sign (`-t` is text at once). The one owner of "may still become a literal", so the stream
 * hold and the cut rule cannot disagree on it.
 */
const begunForm = (word: string, from: number): (typeof FORMS)[number] | undefined =>
  canStart(word, from)
    ? FORMS.find(
        ([form, value]) =>
          (from === 0 || takesSign(value)) && (begins(form, word, from) || names(form, word, from)),
      )
    : undefined;

// JSON's own spellings, read by one compare and shared: clean input meets nothing else.
const TRUE: LiteralRead = { value: true, kind: undefined, cut: false };
const FALSE: LiteralRead = { value: false, kind: undefined, cut: false };
const NULL: LiteralRead = { value: null, kind: undefined, cut: false };

/** The literal a finished word names: one of `FORMS`, whole; `undefined` is text. */
export const literalOf = (word: string): LiteralRead | undefined => {
  if (word === "true") return TRUE;
  if (word === "false") return FALSE;
  if (word === "null") return NULL;
  const from = signLength(word);
  if (from === word.length || !canStart(word, from)) return undefined;
  const row = FORMS.find(([form]) => names(form, word, from));
  return row === undefined ? undefined : read(row[0], row[1], word, from, false);
};

/**
 * What a word the input ended inside may be: its read (`tru`, `Infi`, `inf`), `"undecided"` while it
 * begins a form short of every form and floor (`n`, `tr`, `-`: held back as `missing`), or
 * `undefined`, text. Streams hold a growing word exactly while this is not text. `nested`: the
 * word stands inside a value already read as JSON; at the root a cut short form stays undecided, so
 * prose holding `tru` never becomes a value (root candidacy is decided by whole forms alone).
 */
export const cutLiteral = (
  word: string,
  nested: boolean,
): LiteralRead | "undecided" | undefined => {
  const from = signLength(word);
  const row = begunForm(word, from);
  if (row === undefined) return undefined;
  const decided =
    FORMS.some(([form]) => startsWith(word, from, form)) ||
    CUT_FLOORS.some((floor) => startsWith(word, from, floor));
  if (!decided) return "undecided";
  const whole = FORMS.some(([form]) => names(form, word, from));
  const found = read(row[0], row[1], word, from, !whole);
  return found?.cut === true && !nested ? "undecided" : found;
};

/**
 * Whether a word still growing may still become a literal, one it already names included: exactly
 * `cutLiteral(word, nested) !== undefined` at either nesting, in one table walk, since streams ask it per character of every
 * bare word.
 */
export const mayBecomeLiteral = (word: string): boolean =>
  begunForm(word, signLength(word)) !== undefined;
