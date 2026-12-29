// SPDX-License-Identifier: Apache-2.0

/**
 * `project`: recover one value and read it against a compiled schema (docs/API.md "Typed recovery").
 *
 * The outcome is `parse`'s, so value, completion, cut, `more`, span and report mean exactly what they
 * mean there. Projection adds only what the schema can say: the `schema-*` repairs it applies (each a
 * `recover` switch, listed in `fits` and counted in `confidence`) and, when a report is requested,
 * where the value still departs from the shape. A departure never fails, withholds or alters the
 * value: enforcing the shape is the caller's validator's job (root AGENTS.md "A schema is a map, not
 * a law"); a caller who wants to retry a garbled reply reads `departures`. The Rust twin is `AzaJsonParser::project_with`.
 */
import { configurationError } from "./configuration-error";
import type { AzaJsonParserOptions, Exact, Given, ResolvedOptions } from "./options";
import { resolveOptions } from "./options";
import type { AzaJsonParseOutcome, Overridden } from "./parser";
import type { AzaJsonParser } from "./parser-configuration";
import { configuredCall, isParser, ParserConfiguration } from "./parser-configuration";
import { parseResolved } from "./whole-input";
import { parseManyResolved } from "./whole-iteration";
import type {
  AzaJsonDeparture,
  AzaJsonFit,
  AzaJsonSchema,
  AzaJsonUnrecognizedKeyword,
  Compiled,
} from "./schema";
import { departuresOf, readingsOf, readSchema } from "./schema";
import { fitSchema } from "./schema-fit";
import type { AzaJsonDiagnostics, AzaJsonInput, AzaJsonParserClosedFailure } from "./types";
import { REPAIR_PENALTY } from "./types";
import { confidenceWithPenalties } from "./confidence";

/** `parse` options, less `select`: a projection reads one whole value, never selected matches. */
export type AzaJsonProjectOptions = Omit<AzaJsonParserOptions, "select">;

/** A projection's report: `parse`'s, plus what the schema said about the value. */
export type AzaJsonProjectedDiagnostics = AzaJsonDiagnostics & {
  /** Where the fitted value departs from the shape; not capped by `maxEntries`. */
  readonly departures: readonly AzaJsonDeparture[];
  /** The schema repairs applied, with the value path each changed; also counted in `confidence`. */
  readonly fits: readonly AzaJsonFit[];
  /** What the schema held that was not understood and so steered nothing (unknown keywords, `$ref`s that resolve nowhere). */
  readonly unrecognized: readonly AzaJsonUnrecognizedKeyword[];
};

/** An outcome whose report, where it has one, is a projection's. */
export type AzaJsonProjected<R> = R extends { readonly diagnostics: AzaJsonDiagnostics }
  ? Omit<R, "diagnostics"> & { readonly diagnostics: AzaJsonProjectedDiagnostics }
  : R extends { readonly diagnostics?: AzaJsonDiagnostics }
    ? Omit<R, "diagnostics"> & { readonly diagnostics?: AzaJsonProjectedDiagnostics }
    : R;

/** `project`'s outcome under options `O`. */
export type AzaJsonProjectOutcome<O extends AzaJsonProjectOptions = AzaJsonProjectOptions> =
  AzaJsonProjected<AzaJsonParseOutcome<O & AzaJsonParserOptions>>;

type Report = {
  -readonly [K in keyof AzaJsonProjectedDiagnostics]: AzaJsonProjectedDiagnostics[K];
};

export function project<
  O extends AzaJsonProjectOptions,
  C extends AzaJsonProjectOptions | undefined,
>(
  schema: AzaJsonSchema,
  input: AzaJsonInput,
  parser: AzaJsonParser<O>,
  options: Exact<C, AzaJsonProjectOptions>,
): AzaJsonProjected<AzaJsonParseOutcome<Overridden<O, C>, AzaJsonParserClosedFailure>>;
export function project<
  O extends AzaJsonProjectOptions,
  C extends AzaJsonProjectOptions | undefined = undefined,
>(
  schema: AzaJsonSchema,
  input: AzaJsonInput,
  parser: AzaJsonParser<O>,
  options?: Exact<NoInfer<C>, AzaJsonProjectOptions>,
): AzaJsonProjected<AzaJsonParseOutcome<Overridden<O, C>, AzaJsonParserClosedFailure>>;
export function project(
  schema: AzaJsonSchema,
  input: AzaJsonInput,
): AzaJsonProjectOutcome<Record<never, never>>;
export function project<O extends AzaJsonProjectOptions | null | undefined>(
  schema: AzaJsonSchema,
  input: AzaJsonInput,
  options: Exact<O, AzaJsonProjectOptions>,
): AzaJsonProjectOutcome<Given<O>>;
export function project(
  schema: AzaJsonSchema,
  input: AzaJsonInput,
  options?: AzaJsonProjectOptions | AzaJsonParser | null,
  overrides?: AzaJsonProjectOptions | null,
): unknown {
  if (isParser(options)) {
    refuseSelect(ParserConfiguration.state(options).inherited);
    refuseSelect(overrides);
    // The parser keeps the reading, so projecting every chunk against one schema reads it once.
    const readings = readingsOf(options);
    return configuredCall(options, input, overrides ?? undefined, (resolved, text) =>
      projectWith(resolved, readSchema(schema, readings), text),
    );
  }
  refuseSelect(options);
  return projectWith(resolveOptions(options ?? {}), readSchema(schema), input);
}

/** Refused before any input is read (HLD invalid-options rule): a projection has no matches to return. */
const refuseSelect = (options: AzaJsonParserOptions | null | undefined): void => {
  if (options != null && Object.hasOwn(options, "select")) {
    throw configurationError({ kind: "invalid-options", field: "select", reason: "unknown" });
  }
};

function projectWith(
  resolved: ResolvedOptions,
  shape: Compiled,
  input: AzaJsonInput,
): AzaJsonProjectOutcome {
  let success = parseResolved<AzaJsonParserOptions>(resolved, input);
  const fits: AzaJsonFit[] = [];
  // Root choice reads later roots only when there are some (`more`) and the first departs, so a
  // single-value reply, or one whose first root already fits, pays nothing for it.
  if (
    resolved.recover["schema-candidate"] &&
    success.ok &&
    success.more === true &&
    departuresOf(shape, success.value).length > 0
  ) {
    let index = 0;
    for (const found of parseManyResolved<AzaJsonParserOptions>(resolved, input)) {
      // A refused root ends the scan, as `parseMany` cannot resume past one.
      if (!found.ok) break;
      if (index > 0 && departuresOf(shape, found.value).length === 0) {
        success = found;
        fits.push({ kind: "schema-candidate", path: [], valueIndex: index });
        break;
      }
      index++;
    }
  }
  const how = {
    keyAlias: resolved.recover["schema-key-alias"],
    keyTypo: resolved.recover["schema-key-typo"],
    numberCast: resolved.recover["schema-number-cast"],
    extraKey: resolved.recover["schema-extra-key"],
    exactNumbers: resolved.exactNumbers,
  };
  // A refused parse still owes the schema repairs and the schema report on its recovered value:
  // the caller reads that value as the best reading, and `docs/API.md` promises `fits`,
  // `departures` and `unrecognized` on every outcome.
  const recovered = success.ok ? success : success.failure.recovered;
  let value = recovered?.value;
  if (recovered !== undefined && (how.keyAlias || how.keyTypo || how.numberCast || how.extraKey)) {
    const fitted = fitSchema(shape, value, how);
    value = fitted.value;
    for (const entry of fitted.fits) fits.push(entry);
  }
  let report: Report | undefined;
  if (success.diagnostics !== undefined) {
    const base = success.diagnostics;
    const confidence = confidenceWithPenalties(
      base,
      fits.map((entry) => REPAIR_PENALTY[entry.kind]),
    );
    report = {
      ...base,
      counts: { repairs: base.counts.repairs + fits.length, errors: base.counts.errors },
      confidence,
      departures: [],
      fits,
      unrecognized: shape.unrecognized,
    };
  }
  // Departures are report content, so a call without a report never computes them.
  if (report !== undefined && recovered !== undefined)
    report.departures = departuresOf(shape, value);
  const diagnostics = report !== undefined && { diagnostics: report };
  if (success.ok) return { ...success, value, ...diagnostics } as AzaJsonProjectOutcome;
  const failure =
    recovered === undefined
      ? success.failure
      : { ...success.failure, recovered: { ...recovered, value } };
  return { ...success, failure, ...diagnostics } as AzaJsonProjectOutcome;
}
