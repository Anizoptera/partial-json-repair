// SPDX-License-Identifier: Apache-2.0

import type { AzaJsonExecutionUnavailableFailure } from "./async";
import type { Exact } from "./options";
import type { AzaJsonSelectorPath } from "./selector";
import type { AzaJsonTryParsersFailure } from "./try-parsers";
import type { VIEW_MODES } from "./view-mode";
import { confidenceFromCounts } from "./confidence";

/**
 * The public vocabulary. Nothing a caller branches on is a string: every outcome carries a
 * literal-tagged `kind`, so an unhandled case is a compile error rather than a runtime surprise, and
 * each union maps one-for-one onto a Rust `enum` for the port that follows.
 *
 * English lives in a formatter at the edge, never in these types. The package this was extracted from
 * shipped `recommendations: string[]` and `AzaJsonParseError.message`, and a caller branching on prose is a
 * caller whose code breaks when the wording improves.
 */

// Which of these kinds (and of the error and cut kinds, options and limits) each package serves:
// the corpus inventory `REQUIRED_COVERAGE` (scripts/corpus/observe.ts), which the recorder and
// `scripts/rust/conform.ts` judge. Never keep another list of kinds beside it.
/**
 * Every way the parser can alter what the input said. **The single source of truth**: metrics are
 * `count by kind`, `confidence` is a table keyed by it, and the conformance corpus records it. Three
 * consumers, one list — the package this came from kept 17 hand-maintained counters beside the
 * repairs and they could disagree, which is a defect one union cannot have.
 *
 * A repair means the output differs from a literal reading of the input. It is NOT an error: the
 * parse succeeded, and the caller is being told what it cost.
 */
export type AzaJsonRepairKind =
  // Structure the input opened and never closed. The parser finishes it.
  | "unclosed-string"
  /**
   * A string whose closing quote is missing, ended at a raw line break (LF, CR or CR LF) after
   * which, past blank lines and comments, a quote of the string's own kind opens a key and its colon
   * or follows a comma (`{"a": "x⏎ "b": 1}`, `["a⏎, "b"]`). On by default: the literal reading
   * closes the string at that quote and reads the word after it as a new member, so it returns a
   * key and value the input never had (`{a: "x⏎ ", b: ": 1}"}`), while this reading keeps every
   * member the line spells. That quote never fits as the string's closer, so the break is certain.
   * Also where only closers and whitespace follow the break up to the end of input and the string
   * left no `{` or `[` of its own open (`{"d": "x⏎ }`, `["a⏎]`): those closers close the JSON, while
   * cut code keeps the closer its own text opened (`"f() {⏎}`). Also where the next line is a whole
   * object, followed by another one or the end: the next record of a log whose string was cut
   * (`{"a": "cut⏎{"b": 1}⏎`). A stream waits for the end of input, the rest of the line or what
   * follows that record before deciding; text after the closers keeps them in the string.
   * Also on one line, where closers the string did not open, a comma, an optional `{` and a quoted
   * key with its colon follow (`{"a": "x, "b": 1}`, `[{"n": "a},{"n": "b"}]`): the string ends
   * before them. Off, the same value is returned with an `unparsable-span` error, as for any switched-off kind.
   */
  | "missing-quote"
  /**
   * A string whose closing quote is missing, ended at the first raw line break after which, past
   * blank lines and comments, comes other structure: a closer, a comma, or a bare-word key and its
   * colon (`{a: 'x⏎ b: 2⏎}`, `{"code": "f() {⏎}`); also wherever `missing-quote` applies. Off by
   * default: here the literal reading is also coherent, and it is the right one for multi-line text,
   * such as a graph or code value whose stream was cut before its quote (`"digraph {⏎ a -> b⏎}`),
   * which this would end before `}`: a wrong value that looks right (HLD P1), or prose that writes `Note:` on its own line. Earlier
   * breaks followed by text stay in the string, and a later quote
   * that fits structurally proves the break was content and keeps it there.
   */
  | "guessed-string-end"
  | "unclosed-object"
  | "unclosed-array"
  // Punctuation the input omitted or added.
  | "trailing-comma"
  | "missing-comma"
  | "missing-colon"
  /**
   * Values separated by commas with no brackets around them (`1,2,3`, `{"a":1},{"b":2}`, MongoDB
   * shell output): read as the one array they spell. A comma joins two values only where it touches
   * the first one, so line-separated values (JSONL) stay separate documents.
   */
  | "missing-brackets"
  // A backslash before structural punctuation outside a quoted value.
  | "escaped-delimiter"
  // Non-JSON spacing between tokens, never whitespace inside a value.
  | "non-json-whitespace"
  // Spellings JSON forbids and models emit anyway.
  | "single-quote"
  | "unquoted-key"
  | "quote-mismatch"
  // Strings joined by `+` (`"x" + "y"`), as JavaScript source writes a long text: one string.
  | "string-concatenation"
  // A quote spelled other than `"` or `'`: typographic pairs, `\"` from a document pasted inside a string,
  // `&quot;` from HTML, `"""` around a text. The string is read as if `"` had been written.
  | "foreign-quote"
  // `""` inside a string beside a space (`"he said ""hi"""`): one quote, as CSV escapes it.
  | "doubled-quote"
  // A quote inside a string left unescaped and read as text (`"he said "hi" ok"`): where the string ends is a guess.
  | "unescaped-quote"
  // A JavaScript string escape JSON lacks (`\x41`, `\v`, `\0`), or a backslash ending a line, which continues it.
  | "javascript-escape"
  // An ellipsis (`...`) where a value belongs, which marks items left out: removed.
  | "ellipsis-removed"
  // A value wrapped in a call of one argument (`ObjectId("5f1")`, `new Date(1)`): the argument.
  | "wrapper-call"
  // `(1, 2)` where a value belongs, as Python writes a tuple: an array.
  | "tuple"
  // Members written inside an array (`["a": 1, "b": 2]`): one object holds them.
  | "members-in-array"
  // A root object closed before its last members (`{"a":1}, "b":2}`): its `}` is dropped.
  | "premature-close"
  /**
   * A container closed by the other shape of bracket — `[{"b":2]`. The container is closed, which is
   * what every lenient parser does and the only reading under which the rest of the document still
   * lines up. Named for what the input did, not for what was inferred: the object is not "unclosed",
   * it was closed by a character of the wrong shape. Pairs with `quote-mismatch`, which is this rule
   * for the two quote styles.
   */
  | "bracket-mismatch"
  | "comment-removed"
  /**
   * A word naming a value JSON has no spelling for: NaN, an infinity or `undefined`, as JavaScript,
   * Python, C, .NET or YAML print them (`NaN`, `-nan(ind)`, `inf`, `.inf`, `∞`). On, the value
   * itself; off, the word as text, since both readings cannot be produced from the same bytes.
   */
  | "non-json-literal"
  // true/false/null in another letter case (`True`, `NULL`); never quoted content.
  | "literal-case"
  // null spelled by another language (`None`, `nil`, YAML's `~`), in any letter case.
  | "null-alias"
  // An escape JSON does not define, or a `\u` with too few hex digits. The character it introduced
  // is kept, which is what every lenient parser does and what a model writing `\d` in a regex means.
  | "invalid-escape"
  // A colon where a value begins (`{"a"::1}`, `[1,:2]`), removed as a doubled separator. A reading,
  // not formatting: the colon could have been content, so unlike a doubled comma it is not free.
  | "extra-colon"
  /**
   * Unquoted text kept as a string — `{"a": foo}`, `{"a": @#$}`, `{"a": tru}` alike. ONE kind, and
   * the name is chosen to be true of all of them: the package this came from counted these as two
   * (`unquotedStrings` for non-word junk, `invalidLiterals` for a word that is no literal), and the
   * union inherited both while the scanner emitted only one, leaving the other declared, penalised,
   * name-mapped and produced by nothing. The distinction is about the input's characters, not about
   * what the parser did, and a caller's action is identical either way, so it buys a second name for
   * one fact. `unknown-literal` was the survivor until measurement showed it false of `@#$`, which
   * holds no literal at all; this name is true of every case and pairs with `unquoted-key`.
   */
  | "unquoted-string"
  /**
   * A whole root that is one unquoted word (`Sorry`, `id-123`) or one token that is no number (`1..5`,
   * a `-` a stray closer ended), or a root string opened by an apostrophe that never closes
   * (`'tis the season`), kept as its text. Off by default: such a root holds no JSON
   * evidence, so it is refused with the text recovered rather than handed over as near-clean data. `COMPAT` turns it on because the legacy `parseJsonCompat` returned such words as strings.
   */
  | "unquoted-root-string"
  // Numbers JSON forbids, or that JavaScript cannot hold.
  | "invalid-number"
  // A decimal fraction without an integer digit, including signed forms.
  | "leading-dot-number"
  // A decimal point with no digit after it (`5.`, `1.e2`), written by C `%#g` and by hand.
  | "trailing-dot-number"
  // An explicit positive sign; combines with the token's other spelling repairs.
  | "leading-plus-number"
  | "hex-number"
  | "binary-number"
  // `0o17`: the JavaScript and Python octal prefix.
  | "octal-number"
  // `1_000`: digit-group underscores where JavaScript and Python both allow them.
  | "numeric-separator"
  /**
   * `0123` read as 123. No grammar gives a leading-zero integer a decimal value, and the reading
   * deletes the zero for good (a postal code, an id), so it is off by default and the token keeps
   * its source text; `COMPAT` turns it on because the legacy callers it serves relied on it.
   */
  | "leading-zero-number"
  // A byte-order mark is an encoding declaration, not content; JSON text never begins with one.
  | "bom-removed"
  // Data the input gave twice, that policy refused, or that no reading could place.
  | "duplicate-key"
  | "dangerous-key"
  // Units the `safeText` feature removed from a key or string (a lone surrogate became U+FFFD).
  | "unsafe-text"
  | "dropped-member"
  // A member or item nested past `maxDepth`, dropped whole: a `null` or `{}` stand-in is a value the
  // input never spelled.
  | "depth-cut"
  // A root token (bare word or number) longer than `maxScalar`, dropped whole: its prefix is a
  // different value.
  | "scalar-cut"
  /**
   * A doubtful quote or line break inside a string read as content, because deciding it would have
   * held its replay source past `maxBuffer`. Nothing is dropped: the string keeps every character;
   * only the other reading (the string ended there) is given up, so the value may be the wrong one.
   */
  | "replay-cut"
  // A stream member that did not fit `maxRetained`, dropped whole and read on unbuilt so later
  // members still recover: a prefix or stand-in is a value the input never spelled.
  | "retained-cut"
  // Schema-guided repairs, applied only by `project` against a caller-declared shape (src/schema.ts).
  | "schema-key-alias"
  | "schema-key-typo"
  | "schema-number-cast"
  | "schema-extra-key"
  | "schema-candidate";

/**
 * Every repair a caller may govern individually.
 *
 * `dangerous-key` is the one exclusion, and excluding it is what keeps one behaviour under one
 * option: its policy is already richer than a disposition — `keep`, `drop` or `reject` under
 * `onDangerousKey` — so a second control here would be a second way to say the same thing, and the
 * two could disagree. The limit cuts (`depth-cut`, `scalar-cut`, `replay-cut`, `retained-cut`) are excluded for the same reason:
 * their limit and `failFast` already decide them, and turning one off could only mean failing,
 * which is `failFast`.
 */
export type AzaJsonSwitchableRepair = Exclude<
  AzaJsonRepairKind,
  "dangerous-key" | "unsafe-text" | AzaJsonLimitCut
>;

/** The repairs a reached limit makes: each gives up input the value would otherwise hold. */
export type AzaJsonLimitCut = "depth-cut" | "scalar-cut" | "replay-cut" | "retained-cut";

/**
 * A limit (or the internal cap standing in for an unset one) that a value reached, at its first
 * occurrence. Carried on the outcome itself, not only in a requested report: a value missing
 * members while reading `complete: true` would otherwise look exactly like the input.
 */
export type AzaJsonLimited = {
  readonly kind: AzaJsonLimitCut;
  readonly path: AzaJsonSourcePath;
  readonly at: AzaJsonPosition;
};

/**
 * How much each repair costs `confidence`, as a fraction of remaining certainty.
 *
 * **Formatting repairs are free, and that is the whole design.** A trailing comma, a single quote or
 * a comment tells us the input was sloppy, not that anything was GUESSED — the value is exactly what
 * the author wrote. Only repairs that invented, dropped or reinterpreted data reduce confidence.
 *
 * Multiplicative, never additive: `∏(1 - penalty)`. That is what the package this came from does and
 * what its published thresholds were calibrated against, and it degrades smoothly — an additive sum
 * needs a clamp and hits zero after enough small repairs, which is a different promise to consumers.
 */
// Check keys before freezing; a result annotation permits obsolete extra keys.
export const REPAIR_PENALTY = /* @__PURE__ */ Object.freeze<Record<AzaJsonRepairKind, number>>({
  // Something was manufactured to close a structure the input left open.
  "unclosed-string": 0.1,
  // Where the text ended is a guess, as for a string the end of input cut.
  "missing-quote": 0.1,
  "guessed-string-end": 0.1,
  "unclosed-object": 0.1,
  "unclosed-array": 0.1,
  // Punctuation was inferred: the shape is a reading of the input, not a statement of it.
  "missing-comma": 0.03,
  "missing-colon": 0.03,
  "missing-brackets": 0.03,
  // A token was reinterpreted rather than invented.
  "unquoted-key": 0.03,
  "unquoted-string": 0.03,
  "non-json-literal": 0.03,
  "literal-case": 0.03,
  "null-alias": 0.03,
  "invalid-number": 0.03,
  "leading-dot-number": 0.03,
  "trailing-dot-number": 0.03,
  "leading-plus-number": 0.03,
  "hex-number": 0.03,
  "binary-number": 0.03,
  "octal-number": 0.03,
  "leading-zero-number": 0.03,
  "unquoted-root-string": 0.03,
  "quote-mismatch": 0.03,
  "string-concatenation": 0.03,
  "foreign-quote": 0.03,
  "doubled-quote": 0.03,
  "unescaped-quote": 0.03,
  "javascript-escape": 0.03,
  "ellipsis-removed": 0.03,
  "wrapper-call": 0.03,
  tuple: 0.03,
  "members-in-array": 0.03,
  "premature-close": 0.03,
  "bracket-mismatch": 0.03,
  "invalid-escape": 0.03,
  "extra-colon": 0.03,
  // The same guess as `quote-mismatch`, taken the other way because a limit forced a verdict.
  "replay-cut": 0.03,
  // Data was LOST, which a consumer most needs to know about.
  "duplicate-key": 0.1,
  "dangerous-key": 0.1,
  // The caller asked for it, and nothing visible changed; the value still differs from the source.
  "unsafe-text": 0.03,
  "dropped-member": 0.1,
  "depth-cut": 0.1,
  "scalar-cut": 0.1,
  "retained-cut": 0.1,
  // A key or a root was guessed from the schema; an alias differs only in case and separators.
  "schema-key-alias": 0.03,
  "schema-key-typo": 0.1,
  "schema-candidate": 0.1,
  // Lossless: the number the string spelled, or a member the shape forbids dropped; nothing guessed.
  "schema-number-cast": 0,
  "schema-extra-key": 0,
  // Free: nothing was guessed, so nothing is less certain.
  "trailing-comma": 0,
  "escaped-delimiter": 0,
  "non-json-whitespace": 0,
  "single-quote": 0,
  "comment-removed": 0,
  "bom-removed": 0,
  // Digit grouping is layout: `1_000` and `1000` name one number in every language that has both.
  "numeric-separator": 0,
});

/**
 * `confidence` for a set of repairs. 1.0 is untouched input; the documented reading is that below
 * 0.7 a caller should consider retrying the model and below 0.5 the output is likely garbled.
 *
 * The penalty table supplies the weights; the product is independent of event order.
 * Reports retain full penalty counts separately because this function scores only supplied entries.
 */
export const confidenceOf = (repairs: readonly AzaJsonRepair[]): number => {
  let counts: Map<number, number> | undefined;
  for (const repair of repairs) {
    const penalty = REPAIR_PENALTY[repair.kind];
    if (penalty !== 0) {
      counts ??= new Map<number, number>();
      counts.set(penalty, (counts.get(penalty) ?? 0) + 1);
    }
  }
  return confidenceFromCounts(counts);
};

/**
 * Where something sits in the input the caller handed us. The offset counts the units that input is
 * made of — UTF-16 code units for a string, bytes for a byte view — so it indexes the caller's own
 * data without a second representation. For a stream, `chunk` says which chunk the offset indexes:
 * chunks may switch between text and bytes, so an offset means nothing without the chunk it belongs to.
 */
export type AzaJsonPosition = {
  offset: number;
  unit: "utf16" | "byte";
  chunk?: number;
};

/** Half-open `[start, end)` in the source. */
export type AzaJsonSpan = { start: AzaJsonPosition; end: AzaJsonPosition };

/** Where a value sits in its root: object keys and array indexes from the root down. */
export type AzaJsonSourcePath = readonly (string | number)[];

/** A single alteration, located in the source AND inside the value, so a caller can act on either. */
export type AzaJsonRepair = {
  kind: AzaJsonRepairKind;
  /** Where in the SOURCE it happened, so the caller can show the user what was changed. */
  at: AzaJsonPosition;
  /** Where inside the value it happened. Empty at the root. */
  path: AzaJsonSourcePath;
  /**
   * WHICH top-level value this belongs to, counted from 0 across the whole parse or stream.
   * A streaming UI has already rendered value 0 by the time value 1 is repaired; without this it
   * cannot tell which rendered object to annotate.
   */
  valueIndex: number;
};

/**
 * Something the scanner observed and could not accept as written. Each is located in the source; what
 * it means for the outcome is decided elsewhere: `unparsable-span` and `dangerous-key` are policy
 * refusals, `depth-budget` is a limit, and `invalid-utf8` decides nothing because the bytes were
 * recovered with replacement characters.
 */
export type AzaJsonErrorKind =
  | "depth-budget"
  | "dangerous-key"
  | "invalid-utf8"
  | "unparsable-span";

export type AzaJsonParseError = {
  kind: AzaJsonErrorKind;
  /** Top-level value this error belongs to, counted from 0 across the parse or stream. */
  valueIndex: number;
  /** Location in the recovered value at the point the error was encountered. */
  path: AzaJsonSourcePath;
  /** Where in the source. `line`/`column` are derived from it for humans. */
  at: AzaJsonPosition;
  line: number;
  column: number;
  /**
   * A bounded slice of source around `at`. Bounded deliberately: the error budget defaults to 1000,
   * and 1000 unbounded context strings is the memory hazard, not the error count. A stream quotes
   * only the input it still holds, never input kept for quoting, so the same error fed in smaller
   * chunks can carry a shorter slice; `at`, `line` and `column` do not change.
   */
  context: string;
  /**
   * The recovery this error is a refusal OF, when one was declined here.
   *
   * Every refusal reports as `unparsable-span`, so without this a caller who switched two kinds off
   * learns that something at an offset was refused but not WHICH assumption about their input broke
   * — which is the only thing they can act on. Absent where no recovery was declined: a stray closer
   * or a second colon inside a container alters no value, so no kind names it.
   */
  refused?: AzaJsonSwitchableRepair | undefined;
};

/**
 * Everything a parse can hand back as data: JSON values, plus `ExactNumber` and the JavaScript
 * literals the options allow. Kept `unknown` on purpose: there is no `parse<T>()`, and a caller
 * narrows it with the validator they already have.
 */
export type AzaJson = unknown;

/** What the one-shot calls read: text in the caller's units, or UTF-8 bytes. */
export type AzaJsonInput = string | Uint8Array;

/** What kind of thing the end of the source cut. */
export type AzaJsonCutKind =
  /** A string still open: the value holds every character the source wrote. */
  | "string"
  /** A number touching the end: valid as written, though more digits may have followed. */
  | "number"
  /** The item at `path` was started or named but never written, so the value leaves it out. */
  | "missing"
  /**
   * The missing item's unfinished source was discarded: under a storage bound, or inside a member
   * that has no name (its key cut under `maxRetained`, or none in the input), where the cut is
   * reported at that member's object, as its loss is.
   */
  | "discarded"
  /** The source stopped between items of the container at `path`. */
  | "between"
  /**
   * A literal the end cut short (`tru`, `Infi`): the value holds what it most likely spells, and
   * `text` holds the spelling. Later input may still change it.
   */
  | "literal";

/**
 * Where the source ended inside a value. Text is written front to back, so a value has at most one
 * cut, and every container on `path` may be missing later items.
 */
export type AzaJsonCut = {
  readonly path: AzaJsonSourcePath;
  readonly kind: AzaJsonCutKind;
  /** The unfinished token the value leaves out (`"tru"`, a half `\u00`, a partial key); never a delimiter. */
  readonly text?: string;
};

/**
 * Whether the source finished the value (HLD: every recovered value says so). `cut` is present
 * exactly when `complete` is false, so a caller may test either; the value itself is never changed
 * to show it unless `cutSuffix` asks.
 */
export type AzaJsonCompletion = (
  | { readonly complete: true; readonly cut?: undefined }
  | { readonly complete: false; readonly cut: AzaJsonCut }
) & {
  /** Present only when a limit cut this value: one entry per {@link AzaJsonLimitCut} kind, at most four. */
  readonly limited?: readonly AzaJsonLimited[];
};

/** `R` with the completion facts on its success branch. */
export type AzaJsonCompleted<R> = R extends { readonly ok: true } ? R & AzaJsonCompletion : R;

/**
 * Data a failed operation still recovered. Absent when nothing was recovered; `null` is a value.
 * Under `select` it is the matches gathered for the root so far, as `readonly AzaJsonMatch[]`.
 */
export type AzaJsonRecovery = { readonly value: AzaJson } & AzaJsonCompletion;

/**
 * One selected value and where it came from. Every match carries its path because a caller who
 * selected two things could not otherwise tell which one arrived; `selectors` are the indexes into
 * the `select` list that name it, ascending, so one occurrence named by two paths is one match.
 * `span` is always present — it is the location the selection was made from, not an option.
 */
export type AzaJsonMatch<T = AzaJson> = {
  readonly value: T;
  readonly path: AzaJsonSourcePath;
  readonly valueIndex: number;
  readonly span: AzaJsonSpan;
  readonly selectors: readonly number[];
};

/**
 * A selected scalar delivered in pieces. Strings leave incrementally; numeric and literal
 * candidates wait under the storage limits until their type and spelling settle. `start` names
 * the occurrence; its `id` ties the pieces together. `data` carries a piece, and `end` closes it with the span.
 * Strings arrive decoded, numbers as their number spelling, literals as their spelling; a number
 * piece is never a partial number. An `end` confirms the occurrence only, not that a later
 * duplicate key keeps it. Its `complete` is `false` when the source ended inside the value — a
 * string without its closing quote, or a number that more input could extend. A terminal failure
 * closes unfinished occurrences without an `end`.
 */
export type AzaJsonFragment =
  | {
      readonly kind: "start";
      readonly id: number;
      readonly valueIndex: number;
      readonly path: AzaJsonSourcePath;
      readonly selectors: readonly number[];
      readonly scalar: "string" | "number" | "literal";
    }
  | { readonly kind: "data"; readonly id: number; readonly text: string }
  | {
      readonly kind: "end";
      readonly id: number;
      readonly span: AzaJsonSpan;
      readonly complete: boolean;
    };

/** Source pieces preserve spelling; only completion can identify the recovered scalar kind. */
export type AzaJsonSourceFragment =
  | Omit<Extract<AzaJsonFragment, { kind: "start" }>, "scalar">
  | Extract<AzaJsonFragment, { kind: "data" }>
  | ({ readonly kind: "end"; readonly id: number; readonly span: AzaJsonSpan } & (
      | { readonly scalar: "string" | "number" | "literal"; readonly complete: boolean }
      | { readonly scalar: "missing"; readonly complete: false }
    ));

/** Import this capability as `sourceFragments`; a string switch would retain its reader in select. */
export type AzaJsonSourceFragmentsFeature = { readonly feature: "source-fragments" };

/** Import decoded delivery so selecting whole values does not retain fragment delivery code. */
export type AzaJsonDecodedFragmentsFeature = { readonly feature: "decoded-fragments" };

/**
 * What a verb hands back under the options it was given: the whole value when `select` is absent,
 * the matches when it is present, and either when `select` is only known at run time.
 */
export type AzaJsonSelected<O, Whole, Matched> = [OptionOf<O, "select">] extends [false | undefined]
  ? Whole
  : [OptionOf<O, "select">] extends [AzaJsonSelectFeature]
    ? Matched
    : Whole | Matched;

/**
 * The one outcome shape: `ok` with the data, or `ok: false` with a typed reason. Status lives OUTSIDE
 * the data, so `{"ok":false}` parses to a success holding that object, and a failure never has a
 * `value` to mistake for one. Recovered data on failure sits inside the failure, never beside it.
 */
export type AzaJsonResult<T, F> =
  | { readonly ok: true; readonly value: T }
  | { readonly ok: false; readonly failure: F };

/**
 * What made options unusable: the `cause` of the `TypeError` every entry point throws before
 * reading input. Never a result — invalid options are the caller's bug, not an outcome (HLD).
 */
export type AzaJsonConfigurationFailure = {
  kind: "invalid-options";
  field: string;
  reason:
    | "object"
    | "unknown"
    | "boolean"
    | "policy"
    | "string-array"
    | "positive-integer"
    /** A stream pacing duration is outside its finite millisecond range. */
    | "pacing"
    /** A declared normalization rule is malformed; the message names the field and repair. */
    | "normalization-rule"
    /** A positive safe integer, or `Infinity` for no limit. */
    | "limit"
    | "scope"
    | "view"
    /** `execution` is missing, or is not one of the imported `auto`, `cooperative` or `worker` values. */
    | "execution"
    /** `cutSuffix` is `true`, `false` or the string to append to a cut string. */
    | "cut-suffix"
    /** A `select` or `skip` entry is not a list of keys, indexes and wildcards. */
    | "selector"
    /** A `skip` path must end in a key: an index or wildcard tail could remove an array element. */
    | "skip-tail"
    /**
     * An optional feature was given as anything but its imported value or `false` — usually `true`,
     * the spelling before features were imports. The message names the import.
     */
    | "import-required"
    /** A `fragments` selection went to a verb that returns whole results; only streams deliver pieces. */
    | "fragments-stream"
    /**
     * A selection with `occurrences` or `fragments` delivers each match when it closes, before its
     * root does, while `objectOnly` and `requiredKeys` can accept a root only once it has closed.
     */
    | "root-filter"
    /** Fragments never retain a value, so there is nothing a view could show. */
    | "fragments-view"
    /**
     * A parse option was given to `createStreamParser(parser, controls)`, whose parse options are already fixed.
     * Refused rather than ignored: the caller asked for something that would not happen, and
     * silently dropping it is how a stream ends up parsing under settings nobody chose.
     */
    | "parse-option-on-stream"
    /**
     * `diagnostics` was given to `createMetrics`, which always reads the report to count repairs.
     * Refused rather than overridden, so an explicit setting is never dropped without a word.
     */
    | "metrics-report"
    /** A helper option that takes a callback (`tryParsers`' `isResult`) got something else. */
    | "function"
    /** `signal` has no boolean `aborted`: often the `AbortController` passed instead of its signal. */
    | "signal";
};

/** A configured parser was explicitly released and cannot own more work. */
export type AzaJsonParserClosedFailure = { kind: "parser-closed"; recovered?: undefined };

/** AzaJsonRecovery available when an asynchronous operation observes cancellation. */
export type AzaJsonAbortedFailure = {
  readonly kind: "aborted";
  readonly reason: unknown;
  readonly recovered?: AzaJsonRecovery;
};

/** A cancellation provider failed during subscription or observation. */
export type AzaJsonSignalFailure = {
  readonly kind: "signal-failed";
  readonly cause: unknown;
  readonly recovered?: AzaJsonRecovery;
  readonly cleanupFailure?: AzaJsonCleanupFailure;
};

/** A host-task yield failed during scheduling or cleanup. */
export type AzaJsonSchedulingFailure = {
  readonly kind: "scheduling-failed";
  readonly cause: unknown;
  // Independent port cleanup must not replace the scheduling cause.
  readonly cleanupFailure?: AzaJsonCleanupFailure;
  readonly recovered?: AzaJsonRecovery;
};

/**
 * Why a parse did not succeed. None of these throws, and each says what to do next.
 *
 * `no-json-found` is NOT the same as parsing the literal `null`, which succeeds with `value: null`;
 * absence and a null value stay distinguishable without inspecting the value.
 *
 * `policy-refused` and `limit-reached` carry `recovered` when data exists: a strict refusal or a
 * stopped scan is never an ordinary success, but the caller still gets what was read.
 */
export type AzaJsonParseFailure =
  | {
      kind: "invalid-input";
      received: string;
      recovered?: AzaJsonRecovery;
      // Recovering a decoded prefix can itself encounter policy or storage limits.
      cause?: Exclude<AzaJsonParseFailure, { kind: "invalid-input" }>;
    }
  // `recovered?: undefined` on members that never recover lets callers read
  // `failure.recovered?.value` across the whole union instead of guarding with `in` first.
  | { kind: "no-json-found"; recovered?: undefined }
  /** JSON roots were found, but none satisfied the requested object and own-key filter. */
  | {
      kind: "no-match";
      expected: "object";
      requiredKeys: readonly string[];
      recovered?: AzaJsonRecovery;
    }
  /** A construct the configured policy does not accept. `issue` is the first refusal. */
  | { kind: "policy-refused"; issue: AzaJsonParseError; recovered?: AzaJsonRecovery }
  /** A resource bound stopped processing. `at` is where, when the scanner knows. */
  | {
      kind: "limit-reached";
      /**
       * Which bound. `unread` is the stream's own: values completed by earlier `feed()` calls whose
       * iterators were never read, held for the next iteration, passed `maxRetained`. Read what
       * `feed()` returns, or raise `maxRetained`.
       */
      resource: "buffer" | "depth" | "errors" | "scalar" | "retained" | "unread";
      limit: number;
      at?: AzaJsonPosition;
      recovered?: AzaJsonRecovery;
    };

/**
 * A value JSON cannot spell, and where it sits, in a value a caller built and passed to `stringify`.
 * `stringify` writes `null` there and lists it in `replaced` (`failFast` refuses instead), as
 * `repair` writes recovered input and reports each conversion.
 */
export type AzaJsonNonJsonValueFailure = {
  kind: "non-json-value";
  valueKind:
    | "undefined"
    | "nan"
    | "infinity"
    | "bigint"
    | "function"
    | "symbol"
    /** An object whose prototype is neither `Object.prototype` nor `null`: a Date, a Map, a class. */
    | "non-plain-object";
  path: AzaJsonSourcePath;
};

/**
 * `repair` fails exactly when `parse` fails on the same input: it reads the same candidate and only
 * writes it as text. A value JSON cannot spell is written as `null` and reported, never refused.
 */
export type AzaJsonRepairFailure = AzaJsonParseFailure;

/**
 * Why `stringify` produced no text: the output bound (no shorter text is the value), or, under
 * `failFast`, the first part it would otherwise have written as `null`.
 */
export type AzaJsonEncodingFailure =
  | AzaJsonNonJsonValueFailure
  /** The value contains itself. */
  | { kind: "cycle"; path: AzaJsonSourcePath }
  /** A getter or setter where a data property was expected; encoding never runs caller code. */
  | { kind: "accessor"; path: AzaJsonSourcePath }
  /** Reading the value threw — a proxy trap, in practice. `cause` is what it threw. */
  | { kind: "invalid-value"; path: AzaJsonSourcePath; cause: unknown }
  | { kind: "limit-reached"; resource: "output"; limit: number };

/** A part `stringify` wrote as `null`, with where it sits and why: everything but the output bound. */
export type AzaJsonEncodingIssue = Exclude<AzaJsonEncodingFailure, { kind: "limit-reached" }>;

/**
 * `stringify`'s outcome. A part JSON cannot spell (a cycle, an accessor, NaN, a function...) is
 * written as `null` keeping its key or index, and listed in `replaced`, so one bad field never costs
 * the caller the whole document. `replaced` is present only when something was, like `limited` on a
 * parse outcome: text with a silent `null` would otherwise read exactly like the caller's value.
 */
export type AzaJsonStringifyResult =
  | {
      readonly ok: true;
      readonly value: string;
      readonly replaced?: readonly AzaJsonEncodingIssue[];
    }
  | { readonly ok: false; readonly failure: AzaJsonEncodingFailure };

/** Why an `ExactNumber` gave no `number`. Only `inexact` is lifted by `allowRounding`. */
export type AzaJsonNumberConversionFailure =
  | { kind: "overflow" }
  | { kind: "underflow" }
  | { kind: "inexact" };

/** Why an `ExactNumber` gave no `bigint`. `digits` is how long the integer would have been. */
export type AzaJsonBigIntConversionFailure =
  | { kind: "not-integer" }
  | { kind: "digits-exceeded"; digits: number; maxDigits: number };

/**
 * Failures a stream can deliver as items. `parser-closed` answers a stream asked of a released
 * parser; `stream-closed` answers feeding or ending a stream that already ended, or that a failure
 * stopped reading.
 */
export type AzaJsonStreamFailure =
  | AzaJsonParserClosedFailure
  | AzaJsonParseFailure
  | AzaJsonSignalFailure
  | AzaJsonSchedulingFailure
  /** The source, or a chunk it produced, is not a shape this package reads. */
  | {
      kind: "invalid-source";
      sourceKind: string;
      recovered?: AzaJsonRecovery;
      cleanupFailure?: AzaJsonCleanupFailure;
    }
  /**
   * The source threw. `recovered` is the root left open, closed under the recovery policy. A
   * cleanup that then failed as well rides along as `cleanupFailure`; it never replaces the cause.
   */
  | {
      kind: "source-failed";
      cause: unknown;
      recovered?: AzaJsonRecovery;
      cleanupFailure?: AzaJsonCleanupFailure;
    }
  /** The caller's signal fired. No end-of-input repair runs: the input did not end, it was stopped. */
  // Share recovery with whole-input cancellation; cleanup remains specific to a stream's source.
  | (AzaJsonAbortedFailure & { cleanupFailure?: AzaJsonCleanupFailure })
  /** The source finished normally and then refused to be released. `cause` is what it threw. */
  | AzaJsonCleanupFailure
  | { kind: "stream-closed"; recovered?: undefined }
  /**
   * Not terminal: `count` results that earlier `feed()` calls completed and nobody read were
   * dropped, oldest first, because holding them passed `maxRetained` (HLD: a caller who never reads
   * cannot grow memory without bound). It stands where they would have been delivered; the stream
   * goes on. Read what `feed()` returns, raise `maxRetained`, or set `failFast` to stop instead.
   */
  | { kind: "unread-dropped"; count: number; limit: number; recovered?: undefined }
  /** A `fragments` selection named a container. Fragments carry scalar content; select its scalars. */
  | { kind: "non-scalar-selection"; path: AzaJsonSourcePath; recovered?: undefined };

/** Releasing the source threw. The source is the caller's; closing it again is theirs to decide. */
export type AzaJsonCleanupFailure = {
  kind: "cleanup-failed";
  cause: unknown;
  recovered?: undefined;
};

/**
 * What `close()` on a parsed stream answers. `aborted` here means the WAIT was abandoned through
 * `close({ signal })`, which says nothing about whether the source ever released.
 */
export type AzaJsonCloseFailure = (
  | AzaJsonCleanupFailure
  | AzaJsonSignalFailure
  | { kind: "aborted"; reason: unknown }
) & {
  // Independent listener cleanup must not replace the source failure or abandoned-wait reason.
  readonly cleanupFailure?: AzaJsonCleanupFailure;
};

/**
 * One item after the last result of a stream, when `summary: true` asked for it. It has no `ok`,
 * so `"kind" in item` tells it from a result. `complete` is whether the whole source was examined;
 * `roots` counts every recognised root, refused ones included. `matches` counts delivered matches,
 * or started occurrences under `fragments`; `unmatched` lists the `select` indexes that never
 * produced one — not found in what was examined, which at an early stop says nothing about the
 * rest. Both are `0` and empty without `select`.
 */
export type AzaJsonStreamSummary = {
  readonly kind: "summary";
  readonly complete: boolean;
  readonly roots: number;
  readonly matches: number;
  readonly unmatched: readonly number[];
};

/**
 * Which view `snapshot()` builds: chosen once when the stream parser is made, like the report.
 * `shared` is read-only by contract: its open-container copy is unfrozen only for speed, and pulls
 * with no input between them return the same object, so a caller's change would show in the next
 * one. `owned` is a deep copy the caller may modify. `live` exposes changing read-only containers
 * through `current()`, never through a method promising a stable snapshot.
 */
export type AzaJsonViewMode = (typeof VIEW_MODES)[number];

// An imported ownership policy carries the optional implementation; a string cannot remove its code.
export type AzaJsonViewFeature<Mode extends AzaJsonViewMode = AzaJsonViewMode> = {
  readonly feature: "view";
  readonly mode: Mode;
};

/** Delivers revisable stream snapshots without making them completed values. Use STREAMING_PREVIEW. */
export type AzaJsonPreviewFeature<View extends AzaJsonViewFeature = AzaJsonViewFeature> = {
  readonly feature: "preview";
  /** The feature supplies its view, so selecting previews never requires separate view setup. */
  readonly view: View;
};

/** Independent host-work and preview-publication targets; neither changes recovered data. */
export type AzaJsonStreamPacing = {
  readonly feature: "pacing";
};

/**
 * The root a stream is assembling, or has just delivered, at the moment of the call.
 *
 * `complete` is the root's finality, not the source's end. While the root is open, `cut` says
 * where the view stops: the slot of a string still arriving (`string`), an item the source started
 * that is held back until it finishes (`missing`, its characters in `text`), else the innermost open
 * container (`between`) — where a renderer puts its cursor.
 */
export type AzaJsonSnapshot<T = AzaJson> = {
  readonly value: T;
  readonly valueIndex: number;
} & AzaJsonCompletion;

/** A root the policy refused or a bound stopped. Any view of it is under `recovered`. */
export type AzaJsonSnapshotFailure = Extract<
  AzaJsonParseFailure,
  { kind: "policy-refused" | "limit-reached" }
>;

/**
 * Every failure kind, for a formatter that turns them into words. Includes `invalid-options`, which
 * is never returned: it is the `cause` of the TypeError thrown for invalid options.
 */
export type AzaJsonFailureKind = (
  | AzaJsonConfigurationFailure
  | AzaJsonParserClosedFailure
  | AzaJsonRepairFailure
  | AzaJsonStreamFailure
  | AzaJsonCloseFailure
  | AzaJsonEncodingFailure
  | AzaJsonNumberConversionFailure
  | AzaJsonBigIntConversionFailure
  | AzaJsonExecutionUnavailableFailure
  | AzaJsonSchedulingFailure
  | AzaJsonTryParsersFailure
)["kind"];

/**
 * What was changed, refused or lost while recovering a value. Present on a result only when the
 * caller asked for it, on success and failure alike.
 *
 * `counts` are totals; `repairs` and `errors` hold at most `maxEntries` entries between them,
 * and `entriesComplete` says whether anything was left out. `confidence` is computed from EVERY
 * repair, retained or not, because a cap on what is stored must not raise the score.
 */
export type AzaJsonDiagnostics = {
  repairs: readonly AzaJsonRepair[];
  errors: readonly AzaJsonParseError[];
  counts: { repairs: number; errors: number };
  entriesComplete: boolean;
  /** False when a limit stopped the scanner before the end of the input. */
  scanComplete: boolean;
  /**
   * What the report covers. `"all"` is the whole candidate; `"selected"` is the selected values and
   * the recovery on the way to them — repairs inside skipped or unselected subtrees are neither
   * stored nor counted, though a policy refusal there still decides the outcome. Under
   * `occurrences` or `fragments` each delivered item carries the entries recorded since the previous
   * item of its root, with the counts and confidence running for the root so far.
   */
  scope: "all" | "selected";
  /** `∏(1 - penalty)` over the repairs; 1 is untouched input, below 0.7 consider a retry. */
  confidence: number;
  /**
   * The source span of each value after the returned one, in order: the rest of what `parseMany`
   * with the same options would deliver. `parse`, `repair` and `findJsonSpan` return one value, so
   * without this a reply holding two objects reads exactly like one holding the first. Empty from
   * every route that delivers each value itself. At most `maxEntries` spans; past it
   * `entriesComplete` is false, and a limit that stops the scan past the returned value makes
   * `scanComplete` false.
   */
  laterValues: readonly AzaJsonSpan[];
};

export type AzaJsonReported<R> = R & { readonly diagnostics: AzaJsonDiagnostics };

/**
 * Optional features are VALUES the caller imports and passes under their option key, never `true`.
 * A boolean keeps the feature's code reachable from every call, so every app would ship the report
 * and the selector compiler whether it used them or not (HLD D5); an imported value is the only
 * route to that code, so an app that never imports it never bundles it. Each key also takes `false`,
 * which turns a parser's feature off for one call. Settings travel with the feature, because a
 * setting for a feature that was not imported would type-check and do nothing.
 */
export type AzaJsonDiagnosticsSettings = {
  /**
   * How many repair and error entries one root's report stores, between them. Past it entries are
   * still counted and still lower `confidence`; only their storage stops. Default 1 000 000. This bounds
   * what a hostile document can make a report cost; `maxErrors`, when set, is what stops the scan.
   */
  readonly maxEntries?: number;
  /**
   * `"all"` also records repairs inside skipped and unselected content; `"selected"`, the default,
   * covers the selected values and the recovery on the way to them, and leaves out what a `skip`
   * excluded. With neither `select` nor `skip` both are the whole candidate.
   */
  readonly scope?: "all" | "selected";
};

/**
 * The report of what was repaired, refused and lost, and the `confidence` score: pass `diagnostics`,
 * or `diagnostics({ maxEntries, scope })` for other settings. Asking for it also keeps input off
 * `JSON.parse`, which collapses a duplicate key before anything could report it.
 */
export type AzaJsonDiagnosticsFeature = {
  <Settings extends AzaJsonDiagnosticsSettings>(
    settings: Exact<Settings, AzaJsonDiagnosticsSettings>,
  ): AzaJsonDiagnosticsFeature;
  readonly feature: "diagnostics";
  readonly maxEntries: number;
  readonly scope: "all" | "selected" | undefined;
};

/** Adds each successful value's source `span` to its result: pass `locations`. */
export type AzaJsonLocationsFeature = { readonly feature: "locations" };

/** The `safeText` feature: decoded keys and strings lose the units that hide or forge content. */
export type AzaJsonSafeTextFeature = { readonly feature: "safeText" };

/**
 * The parts of each value to hand back, made by `select(paths, settings)`. Every verb then returns
 * matches — each with its path, root index and source span — rather than values, and nothing
 * outside a match is built. `Fragments` chooses recovered or source pieces, or complete matches.
 */
export type AzaJsonSelectFeature<
  Fragments extends boolean | AzaJsonSourceFragmentsFeature =
    | boolean
    | AzaJsonSourceFragmentsFeature,
> = {
  readonly feature: "select";
  readonly paths: readonly AzaJsonSelectorPath[];
  /**
   * Deliver matches as source occurrences, as soon as each closes, rather than once the root has
   * finished. Off, a match waits for its ancestors so that a later duplicate key replacing one of
   * them takes the match with it, exactly as it takes the value; on, every occurrence is delivered
   * — the replaced ones included — and a stream hands them out as they arrive.
   */
  readonly occurrences: boolean;
  /**
   * Deliver each selected scalar in pieces as it arrives — a `start`, the `data`, an `end` — and
   * release string content incrementally, so one selected string may exceed memory. `sourceFragments`
   * preserves scalar spelling without constructing its full value; decodedFragments keeps recovered content.
   * Stream verbs only; implies
   * `occurrences` and excludes `view`, since nothing is retained for a view to show.
   */
  readonly fragments: Fragments;
};

/** Object members not to build, made by `skip(paths)`; works with or without `select`. */
export type AzaJsonSkipFeature = {
  readonly feature: "skip";
  readonly paths: readonly AzaJsonSelectorPath[];
};

/**
 * A result's shape follows the options it was made with: the `diagnostics` feature puts the report
 * in the type, `false` or nothing leaves it out, and a value only known at run time makes it
 * optional. The `locations` feature adds the value's source `span` to a success.
 */
export type AzaJsonShaped<
  R,
  O extends {
    diagnostics?: false | AzaJsonDiagnosticsFeature;
    locations?: false | AzaJsonLocationsFeature;
  },
> = AzaJsonReportable<Located<R, OptionOf<O, "locations">>, OptionOf<O, "diagnostics">>;

/** An option's literal type, or `undefined` when the options type never mentions it. */
// keyof a union sees only shared keys; absent keys must contribute undefined, not erase a feature.
export type OptionOf<O, K extends string> = O extends O
  ? K extends keyof O
    ? O[K]
    : undefined
  : never;

/**
 * The report half of `AzaJsonShaped` alone, for a result whose value already is a location. The checks
 * are wrapped in tuples so a `diagnostics` only known at run time — the whole union — lands in the
 * optional branch instead of being split into one result type per member.
 */
export type AzaJsonReportable<R, D> = [D] extends [AzaJsonDiagnosticsFeature]
  ? AzaJsonReported<R>
  : [D] extends [false | undefined]
    ? R
    : R & { readonly diagnostics?: AzaJsonDiagnostics };

type Located<R, L> = R extends { ok: true }
  ? [L] extends [AzaJsonLocationsFeature]
    ? R & { readonly span: AzaJsonSpan }
    : [L] extends [false | undefined]
      ? R
      : R & { readonly span?: AzaJsonSpan }
  : R;
