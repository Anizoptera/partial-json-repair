// SPDX-License-Identifier: Apache-2.0

/**
 * The root public entry. Explicit names prevent newly exported implementation declarations from
 * silently expanding this entry's supported surface.
 */

import type { Exact, Given, AzaJsonParserOptions } from "./options";
import type {
  AzaJsonManyOutcome,
  Overridden,
  AzaJsonParseOutcome,
  AzaJsonRepairOutcome,
  AzaJsonSpanOutcome,
} from "./parser";
import type { AzaJsonParser } from "./parser-configuration";
import { closedParserIterator, configuredCall, isParser } from "./parser-configuration";
import type { AzaJsonInput, AzaJsonParserClosedFailure } from "./types";
import { DEFAULT_OPTIONS, resolveOptions } from "./options";
import { parseResolved, repairResolved, spanResolved } from "./whole-input";
import { parseManyResolved } from "./whole-iteration";

export type {
  AzaJsonDangerousKeyPolicy,
  AzaJsonParserOptions,
  AzaJsonParserSettings,
  AzaJsonStreamOnlyOptions,
  AzaJsonStreamParserOptions,
} from "./options";
export type {
  AzaJsonManyOutcome,
  AzaJsonParseOutcome,
  AzaJsonParser,
  AzaJsonRepairOutcome,
  AzaJsonSnapshotResult,
  AzaJsonLiveReading,
  AzaJsonSpanOutcome,
  AzaJsonStreamItem,
  AzaJsonStreamPreview,
  AzaJsonStreamParser,
} from "./parser";
export type {
  AzaJsonBigIntConversionFailure,
  AzaJsonCleanupFailure,
  AzaJsonCloseFailure,
  AzaJsonConfigurationFailure,
  AzaJsonCompleted,
  AzaJsonCompletion,
  AzaJsonCut,
  AzaJsonLimitCut,
  AzaJsonLimited,
  AzaJsonCutKind,
  AzaJsonDiagnostics,
  AzaJsonDiagnosticsFeature,
  AzaJsonDiagnosticsSettings,
  AzaJsonLocationsFeature,
  AzaJsonSafeTextFeature,
  AzaJsonSelectFeature,
  AzaJsonSkipFeature,
  AzaJsonEncodingFailure,
  AzaJsonEncodingIssue,
  AzaJsonStringifyResult,
  AzaJsonErrorKind,
  AzaJsonFailureKind,
  AzaJsonFragment,
  AzaJsonSourceFragment,
  AzaJsonSourceFragmentsFeature,
  AzaJsonDecodedFragmentsFeature,
  AzaJsonInput,
  AzaJsonMatch,
  AzaJsonNonJsonValueFailure,
  AzaJsonNumberConversionFailure,
  AzaJsonParserClosedFailure,
  AzaJsonParseError,
  AzaJsonParseFailure,
  AzaJsonPosition,
  AzaJsonRecovery,
  AzaJsonRepair,
  AzaJsonRepairFailure,
  AzaJsonRepairKind,
  AzaJsonSwitchableRepair,
  AzaJsonReportable,
  AzaJsonReported,
  AzaJsonResult,
  AzaJsonSelected,
  AzaJsonShaped,
  AzaJsonSignalFailure,
  AzaJsonSnapshot,
  AzaJsonSnapshotFailure,
  AzaJsonSourcePath,
  AzaJsonSpan,
  AzaJsonStreamFailure,
  AzaJsonStreamSummary,
  AzaJson,
  AzaJsonViewMode,
  AzaJsonViewFeature,
  AzaJsonPreviewFeature,
  AzaJsonStreamPacing,
} from "./types";

export { ownedView } from "./snapshot-owned";
export { sharedView } from "./snapshot-shared";
export { unfrozenSharedView } from "./snapshot-unfrozen";
export { liveView } from "./snapshot-live";
export { LIVE_PREVIEW } from "./live-preview";

export { initParser, createStreamParser } from "./parser";
export type { AzaJsonPathSegment, AzaJsonSelectorPath } from "./selector";
export { indexRange } from "./index-range";
export type { AzaJsonIndexBounds, AzaJsonIndexRange } from "./index-range";
export { keyMatch, valueMatch } from "./text-match";
export type {
  AzaJsonKeyMatch,
  AzaJsonKeyTest,
  AzaJsonValueMatch,
  AzaJsonValueTest,
} from "./text-match";
export { ANY, ANY_DEPTH } from "./selector";
export { shape } from "./shape";
export type { AzaJsonShapeOptions } from "./shape";
export { shapeAccumulator } from "./shape-accumulator";
export type {
  AzaJsonShapeAccumulator,
  AzaJsonShapeDamage,
  AzaJsonShapeOutcome,
  AzaJsonShapeSummary,
} from "./shape-accumulator";
export type { AzaJsonRange, AzaJsonShape, AzaJsonShapeType } from "./shape-trie";
export { mergeShapes } from "./shape-merge";
export { shapeToJsonSchema } from "./shape-schema";
export type { AzaJsonShapeSchema } from "./shape-schema";
export type { AzaJsonSelectSettings } from "./selection-feature";
export { select, skip } from "./selection-feature";
export { sourceFragments } from "./source-fragments";
export { decodedFragments } from "./decoded-fragments";
export { diagnostics } from "./report";
export { locations } from "./positions";
export { safeText } from "./safe-text";
export type { AzaJsonStreamOptions } from "./stream";
export type { AzaJsonChunkSource, AzaJsonParsedStream } from "./transport";
export type { AzaJsonStopSignal } from "./stop-signal";
export { parseStream } from "./stream";
export { encodeUpdates } from "./transfer-encode";
export { encodeUpdateBytes } from "./transfer-bytes";
export { decodeUpdates } from "./transfer-decode";
export type {
  AzaJsonTransferOptions,
  AzaJsonTransferInput,
  AzaJsonTransferFailure,
  AzaJsonTransferStream,
} from "./transfer-types";
export { COMPAT, LLM_BALANCED, LLM_FULL, STRICT } from "./presets";
export { STREAMING_PREVIEW } from "./streaming-preview";
export { NETWORK_PREVIEW } from "./network-preview";
export { streamPacing } from "./stream-pacing";
export type { AzaJsonStreamPacingOptions } from "./stream-pacing";
export { REPAIR_PENALTY, confidenceOf } from "./types";
export type { AzaJsonExactNumber } from "./exact-number";
export { isExactNumber } from "./exact-number";
export type { AzaJsonStringifyOptions } from "./stringify";
export { stringify } from "./stringify";
export { sortedKeys } from "./sorted-keys";
export type {
  AzaJsonCustomParser,
  AzaJsonTryParsersFailure,
  AzaJsonTryParsersOptions,
} from "./try-parsers";
export { tryParsers } from "./try-parsers";
export type {
  AzaJsonDeparture,
  AzaJsonDepartureKind,
  AzaJsonFit,
  AzaJsonSchema,
  AzaJsonSchemaRepairKind,
  AzaJsonStandardJsonSchema,
  AzaJsonUnrecognizedKeyword,
} from "./schema";
export type { AzaJsonPartialValue } from "./schema-partial";
export { projectPartial } from "./schema-partial";
export type {
  AzaJsonProjected,
  AzaJsonProjectedDiagnostics,
  AzaJsonProjectOptions,
  AzaJsonProjectOutcome,
} from "./project";
export { project } from "./project";
export { normalize } from "./normalize";
export { json } from "./normalize-json";
export type { AzaJsonNormalizationJson } from "./normalize-json";
export type {
  AzaJsonNormalizationRule,
  AzaJsonNormalizationSource,
  AzaJsonNormalized,
  AzaJsonNormalizationChange,
  AzaJsonNormalizationPending,
} from "./normalize";
export type { AzaJsonNormalizationConversion } from "./normalize-convert";
export type { AzaJsonMetricsParser, AzaJsonParseMetrics } from "./metrics";
export { createMetrics } from "./metrics";

// Imported verbs select the implementation; a configuration handle carries no operation methods.
// Resolve before returning an iterator so later option mutations cannot change its policy.
const forCall = (options?: AzaJsonParserOptions) =>
  options === undefined ? DEFAULT_OPTIONS : resolveOptions(options);

/** The first value in the text, using the default settings. */
export function parse<O extends AzaJsonParserOptions, C extends AzaJsonParserOptions | undefined>(
  input: AzaJsonInput,
  parser: AzaJsonParser<O>,
  options: Exact<C, AzaJsonParserOptions>,
): AzaJsonParseOutcome<Overridden<O, C>, AzaJsonParserClosedFailure>;
export function parse<
  O extends AzaJsonParserOptions,
  C extends AzaJsonParserOptions | undefined = undefined,
>(
  input: AzaJsonInput,
  parser: AzaJsonParser<O>,
  options?: Exact<NoInfer<C>, AzaJsonParserOptions>,
): AzaJsonParseOutcome<Overridden<O, C>, AzaJsonParserClosedFailure>;
export function parse(input: AzaJsonInput): AzaJsonParseOutcome<Record<never, never>>;
export function parse<O extends AzaJsonParserOptions | undefined>(
  input: AzaJsonInput,
  options: Exact<O, AzaJsonParserOptions>,
): AzaJsonParseOutcome<Given<O>>;
export function parse(
  input: AzaJsonInput,
  options?: AzaJsonParserOptions | AzaJsonParser,
  overrides?: AzaJsonParserOptions,
): unknown {
  if (isParser(options)) return configuredCall(options, input, overrides, parseResolved);
  return parseResolved(forCall(options), input);
}

/** Every value in the text, lazily. `[...parseMany(t)]` is the array. */
export function parseMany<
  O extends AzaJsonParserOptions,
  C extends AzaJsonParserOptions | undefined,
>(
  input: AzaJsonInput,
  parser: AzaJsonParser<O>,
  options: Exact<C, AzaJsonParserOptions>,
): IterableIterator<AzaJsonManyOutcome<Overridden<O, C>, AzaJsonParserClosedFailure>>;
export function parseMany<
  O extends AzaJsonParserOptions,
  C extends AzaJsonParserOptions | undefined = undefined,
>(
  input: AzaJsonInput,
  parser: AzaJsonParser<O>,
  options?: Exact<NoInfer<C>, AzaJsonParserOptions>,
): IterableIterator<AzaJsonManyOutcome<Overridden<O, C>, AzaJsonParserClosedFailure>>;
export function parseMany(
  input: AzaJsonInput,
): IterableIterator<AzaJsonManyOutcome<Record<never, never>>>;
export function parseMany<O extends AzaJsonParserOptions | undefined>(
  input: AzaJsonInput,
  options: Exact<O, AzaJsonParserOptions>,
): IterableIterator<AzaJsonManyOutcome<Given<O>>>;
export function parseMany(
  input: AzaJsonInput,
  options?: AzaJsonParserOptions | AzaJsonParser,
  overrides?: AzaJsonParserOptions,
): unknown {
  if (isParser(options)) {
    return configuredCall(options, input, overrides, parseManyResolved, closedParserIterator);
  }
  return parseManyResolved(forCall(options), input);
}

/** The repaired candidate as strict JSON text. An unchanged candidate comes back byte-identical. */
export function repair<O extends AzaJsonParserOptions, C extends AzaJsonParserOptions | undefined>(
  input: AzaJsonInput,
  parser: AzaJsonParser<O>,
  options: Exact<C, AzaJsonParserOptions>,
): AzaJsonRepairOutcome<Overridden<O, C>, AzaJsonParserClosedFailure>;
export function repair<
  O extends AzaJsonParserOptions,
  C extends AzaJsonParserOptions | undefined = undefined,
>(
  input: AzaJsonInput,
  parser: AzaJsonParser<O>,
  options?: Exact<NoInfer<C>, AzaJsonParserOptions>,
): AzaJsonRepairOutcome<Overridden<O, C>, AzaJsonParserClosedFailure>;
export function repair(input: AzaJsonInput): AzaJsonRepairOutcome<Record<never, never>>;
export function repair<O extends AzaJsonParserOptions | undefined>(
  input: AzaJsonInput,
  options: Exact<O, AzaJsonParserOptions>,
): AzaJsonRepairOutcome<Given<O>>;
export function repair(
  input: AzaJsonInput,
  options?: AzaJsonParserOptions | AzaJsonParser,
  overrides?: AzaJsonParserOptions,
): unknown {
  if (isParser(options)) return configuredCall(options, input, overrides, repairResolved);
  return repairResolved(forCall(options), input);
}

/** Where the first candidate value sits in the source, for a caller who wants the text rather than the value. */
export function findJsonSpan<
  O extends AzaJsonParserOptions,
  C extends AzaJsonParserOptions | undefined,
>(
  input: AzaJsonInput,
  parser: AzaJsonParser<O>,
  options: Exact<C, AzaJsonParserOptions>,
): AzaJsonSpanOutcome<Overridden<O, C>, AzaJsonParserClosedFailure>;
export function findJsonSpan<
  O extends AzaJsonParserOptions,
  C extends AzaJsonParserOptions | undefined = undefined,
>(
  input: AzaJsonInput,
  parser: AzaJsonParser<O>,
  options?: Exact<NoInfer<C>, AzaJsonParserOptions>,
): AzaJsonSpanOutcome<Overridden<O, C>, AzaJsonParserClosedFailure>;
export function findJsonSpan(input: AzaJsonInput): AzaJsonSpanOutcome<Record<never, never>>;
export function findJsonSpan<O extends AzaJsonParserOptions | undefined>(
  input: AzaJsonInput,
  options: Exact<O, AzaJsonParserOptions>,
): AzaJsonSpanOutcome<Given<O>>;
export function findJsonSpan(
  input: AzaJsonInput,
  options?: AzaJsonParserOptions | AzaJsonParser,
  overrides?: AzaJsonParserOptions,
): unknown {
  if (isParser(options)) return configuredCall(options, input, overrides, spanResolved);
  return spanResolved(forCall(options), input);
}
