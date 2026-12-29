// SPDX-License-Identifier: Apache-2.0

/**
 * The corpus's own option vocabulary, and the one mapping between it and the package's options.
 *
 * The recorded contract is read by ports in other languages, so its profiles hold plain data:
 * booleans, numbers and paths. The package takes optional features as imported VALUES
 * (`{ diagnostics }`, `select(paths)`) because a boolean keeps their code in every bundle; a value
 * like that is a function, which no other language can read and JSON cannot hold. So the corpus
 * keeps the boolean spelling the features replaced, and every reader turns a profile into package
 * options HERE. One mapping means a recorder and a verifier cannot disagree about what a profile
 * asks for, and the contract does not change with how the package spells a feature.
 */

import type { ResolvedOptions, AzaJsonStreamParserOptions } from "../../src/options";
import { resolveOptions } from "../../src/options";
import {
  decodedFragments,
  sourceFragments,
  diagnostics,
  locations,
  ownedView,
  safeText,
  select,
  sharedView,
  skip,
} from "../../src/index";
import type { AzaJsonViewMode } from "../../src/types";
import type { AzaJsonSelectorPath } from "../../src/selector";

/** A profile as the corpus records it: the package's options with each feature spelled as data. */
export type CorpusOptions = Omit<
  AzaJsonStreamParserOptions,
  "diagnostics" | "locations" | "safeText" | "select" | "skip" | "view" | "preview"
> & {
  readonly view?: Exclude<AzaJsonViewMode, "live">;
  readonly diagnostics?: boolean | "all";
  readonly maxDiagnostics?: number;
  readonly locations?: boolean;
  readonly safeText?: boolean;
  readonly select?: readonly AzaJsonSelectorPath[];
  readonly skip?: readonly AzaJsonSelectorPath[];
  readonly occurrences?: boolean;
  /// `true` delivers decoded pieces; `"source"` the original spelling (`sourceFragments`).
  readonly fragments?: boolean | "source";
};

/** The package options a profile asks for. */
export const featuresOf = (profile: CorpusOptions): AzaJsonStreamParserOptions => {
  const {
    diagnostics: report,
    maxDiagnostics: maxEntries,
    locations: spans,
    safeText: clean,
    select: picked,
    skip: skipped,
    occurrences,
    fragments,
    view,
    ...plain
  } = profile;
  const settings = {
    ...(maxEntries === undefined ? {} : { maxEntries }),
    ...(report === "all" ? { scope: "all" as const } : {}),
  };
  return {
    ...plain,
    // Preserve invalid wire spellings for the ordinary resolver instead of coercing them to a view.
    ...(view === undefined
      ? {}
      : { view: view === "owned" ? ownedView : view === "shared" ? sharedView : view }),
    ...(report === undefined ? {} : { diagnostics: report !== false && diagnostics(settings) }),
    ...(spans === undefined ? {} : { locations: spans && locations }),
    ...(clean === undefined ? {} : { safeText: clean && safeText }),
    ...(picked === undefined
      ? {}
      : {
          select: select(picked, {
            ...(occurrences === undefined ? {} : { occurrences }),
            ...(fragments === undefined
              ? {}
              : {
                  fragments:
                    fragments === "source" ? sourceFragments : fragments && decodedFragments,
                }),
          }),
        }),
    ...(skipped === undefined ? {} : { skip: skip(skipped) }),
  };
};

/**
 * Every corpus option a profile records: the parse options in corpus spelling. Stream delivery
 * choices (`fragments`, `summary`, `view`) are per stream, and `pacing` changes only delivery timing,
 * so none is a recorded option. Typed so a new option fails the build until `resolvedProfile`
 * records it: its keys ARE the option inventory (`scripts/corpus/observe.ts`), never a hand list.
 */
export type ResolvedProfile = {
  readonly [
    K in Exclude<keyof CorpusOptions, "fragments" | "summary" | "view" | "pacing">
  ]: unknown;
};

/**
 * The resolved profile as the contract records it: every parse option with its default filled in,
 * in a fixed order, features spelled as data. Recorded resolved rather than as written so two
 * spellings of one configuration are one profile.
 */
export const resolvedProfile = (profile: CorpusOptions): Record<string, unknown> => {
  const { summary: _summary, view: _view, ...parse } = featuresOf(profile);
  const resolved: ResolvedOptions = resolveOptions(parse, undefined, undefined, true);
  const report = resolved.diagnostics;
  return {
    allowComments: resolved.allowComments,
    allowSingleQuotes: resolved.allowSingleQuotes,
    allowTrailingComma: resolved.allowTrailingComma,
    allowUnquotedKeys: resolved.allowUnquotedKeys,
    allowJavaScript: resolved.allowJavaScript,
    repairBroken: resolved.repairBroken,
    recover: resolved.recover,
    maxRetained: resolved.maxRetained,
    select: resolved.selection?.select?.spelled,
    skip: resolved.selection?.skip?.spelled ?? [],
    occurrences: resolved.occurrences,
    // JSON cannot spell Infinity; an absent bound reads as no limit.
    maxErrors: Number.isFinite(resolved.maxErrors) ? resolved.maxErrors : undefined,
    maxBuffer: resolved.maxBuffer,
    // Without a report the cap binds nothing, so the profile keeps what was written.
    maxDiagnostics: report === false ? (profile.maxDiagnostics ?? 1000) : report.maxEntries,
    diagnostics: report === false ? false : report.scope === "all" ? "all" : true,
    locations: resolved.locations,
    safeText: resolved.safeText !== false,
    exactNumbers: resolved.exactNumbers,
    keepScriptEscapes: resolved.keepScriptEscapes,
    builtinParsers: resolved.builtinParsers,
    cutSuffix: resolved.cutSuffix,
    maxDepth: resolved.maxDepth,
    failFast: resolved.failFast,
    maxScalar: resolved.maxScalar,
    onDangerousKey: resolved.onDangerousKey,
    nullPrototype: resolved.nullPrototype,
    customDangerousKeys: resolved.customDangerousKeys,
    objectOnly: resolved.objectOnly,
    requiredKeys: resolved.requiredKeys,
  } satisfies ResolvedProfile;
};
