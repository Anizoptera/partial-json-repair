/**
 * Runtime members of the package's closed kind vocabularies, for code that must ENUMERATE them: the
 * option check (`options.ts`) and the inventory the conformance tooling builds every option variant
 * and coverage entry from. The types (`types.ts`, `options.ts`) stay the one definition and keep each
 * member's documentation; each record below `satisfies Record<Kind, true>`, so a kind added to or
 * removed from its type without this record fails the build in either direction, and no list here
 * can drift. Before this module the policy values lived only inside a predicate and the cut and error
 * kinds only in hand-kept script copies, so tooling could not enumerate them without a second list.
 *
 * Plain object literals: the module does no work at import (HLD D5), and only callers that import a
 * record ship it.
 */
import type { AzaJsonDangerousKeyPolicy } from "./options";
import type { AzaJsonCutKind, AzaJsonErrorKind } from "./types";

/** Every `onDangerousKey` value. */
export const DANGEROUS_KEY_POLICIES = {
  drop: true,
  keep: true,
  reject: true,
} as const satisfies Record<AzaJsonDangerousKeyPolicy, true>;

/** Every `AzaJsonParseError.kind`. */
export const ERROR_KINDS = {
  "depth-budget": true,
  "dangerous-key": true,
  "invalid-utf8": true,
  "unparsable-span": true,
} as const satisfies Record<AzaJsonErrorKind, true>;

/** Whether `kind` names a parse error kind, by the one list above (a decoder reading a wire). */
export const isErrorKind = (kind: string): kind is AzaJsonErrorKind =>
  Object.hasOwn(ERROR_KINDS, kind);

/** Every `AzaJsonCut.kind`. */
export const CUT_KINDS = {
  string: true,
  number: true,
  missing: true,
  discarded: true,
  between: true,
  literal: true,
} as const satisfies Record<AzaJsonCutKind, true>;

/** Whether `kind` names a cut kind, by the one list above (a decoder reading a kind off a wire). */
export const isCutKind = (kind: string): kind is AzaJsonCutKind => Object.hasOwn(CUT_KINDS, kind);
