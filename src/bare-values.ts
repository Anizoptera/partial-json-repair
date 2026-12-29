// SPDX-License-Identifier: Apache-2.0

import { cutLiteral, literalOf } from "./literal";
import type { ResolvedOptions } from "./options";
import type { ScanDiagnostics } from "./scan-diagnostics";
import type { AzaJsonSwitchableRepair } from "./types";
import { type LexicalWindow, TOKEN_INVALID, TOKEN_STATUS } from "./lexical-window";
import {
  NUMBER_PLUS,
  NUMBER_HEX,
  NUMBER_BINARY,
  NUMBER_OCTAL,
  NUMBER_SEPARATED,
  NUMBER_LEADING_DOT,
  NUMBER_LEADING_ZERO,
  NUMBER_EMPTY_FRACTION,
} from "./number-token";

// Classification survives source delivery; this marker is never a recovered value.
export const WORD_TEXT: unique symbol = /* @__PURE__ */ Symbol("unquoted text");
// A source-selected leaf carries classification separately and is never inserted into a value tree.
export const SOURCE_VALUE: unique symbol = /* @__PURE__ */ Symbol("delivered scalar source");
export type WordValue = boolean | number | string | null | undefined | typeof WORD_TEXT;

function lenient(
  window: LexicalWindow,
  diagnostics: ScanDiagnostics,
  opts: ResolvedOptions,
  kind: AzaJsonSwitchableRepair,
  at: number,
): void {
  if (opts.recover[kind]) diagnostics.build.repair(kind, at);
  else diagnostics.record(window.tokenError("unparsable-span", kind));
}

// Policy follows the settled scanner verdict, never a conversion of retained source text.
export function numberKind(
  window: LexicalWindow,
  diagnostics: ScanDiagnostics,
  opts: ResolvedOptions,
  depth: number,
  token: number,
): "number" | "string" {
  const apply = (kind: AzaJsonSwitchableRepair): void => {
    lenient(window, diagnostics, opts, kind, window.numberStart);
  };
  const keepText = (): "string" => {
    apply(depth === 0 ? "unquoted-root-string" : "invalid-number");
    return "string";
  };
  if ((token & TOKEN_STATUS) === TOKEN_INVALID) return keepText();
  if (token & NUMBER_PLUS) apply("leading-plus-number");
  if (token & NUMBER_SEPARATED) apply("numeric-separator");
  if (token & NUMBER_HEX) apply("hex-number");
  else if (token & NUMBER_BINARY) apply("binary-number");
  else if (token & NUMBER_OCTAL) apply("octal-number");
  else if (token & NUMBER_LEADING_DOT) apply("leading-dot-number");
  else if (token & NUMBER_LEADING_ZERO) {
    // Off preserves source intent as text rather than silently deleting a leading zero.
    if (opts.recover["leading-zero-number"]) apply("leading-zero-number");
    else return keepText();
  } else if (token & NUMBER_EMPTY_FRACTION) apply("trailing-dot-number");
  return "number";
}

// An absent candidate means proven nonliteral text, not an unknown or missing value. `cut`: the end
// of input cut this word, so a completed abbreviation is reported by the `literal` cut (set by the
// caller) rather than as a repair.
export function wordValue(
  window: LexicalWindow,
  diagnostics: ScanDiagnostics,
  opts: ResolvedOptions,
  word: string | undefined,
  depth: number,
  cut = false,
): WordValue {
  const start = window.wordStart;
  const apply = (kind: AzaJsonSwitchableRepair): void => {
    lenient(window, diagnostics, opts, kind, start);
  };
  // The one literal rule (`literal.ts`): a word the end of input cut reads by the cut rule (`tru`),
  // a finished one only as a whole form. JSON's own spelling is no repair; any other names its kind,
  // which the caller's switches may refuse.
  const found =
    word === undefined ? undefined : cut ? cutLiteral(word, depth > 0) : literalOf(word);
  const read = typeof found === "object" ? found : undefined;
  if (word !== undefined && read !== undefined) {
    if (read.kind === undefined) {
      // A cut short form of JSON's own word (`tru`) is no repair, yet repaired text spells it whole.
      if (read.cut && diagnostics.build.editsEnabled)
        diagnostics.build.edit(start, start + word.length, String(read.value));
      return read.value;
    }
    const allowed = opts.recover[read.kind];
    apply(read.kind);
    // Refused, a value JSON cannot spell is the text it was read as, since both readings exist and
    // only the caller's switch picks (`src/AGENTS.md` leniency exceptions); a refused case or alias
    // spelling keeps its value and fails the outcome, as every other refused repair does. Repaired text spells the value as strict JSON: `null` for a value
    // JSON cannot spell, the canonical literal otherwise.
    const nonJson = typeof read.value === "number" || read.value === undefined;
    const keepsValue = allowed || !nonJson;
    if (diagnostics.build.editsEnabled)
      diagnostics.build.edit(
        start,
        start + word.length,
        keepsValue ? (nonJson ? "null" : String(read.value)) : JSON.stringify(word),
      );
    return keepsValue ? read.value : window.retainedText(word);
  }
  // Nested prose has passed detection; a root word is still the complete candidate.
  apply(depth === 0 ? "unquoted-root-string" : "unquoted-string");
  return WORD_TEXT;
}
