// SPDX-License-Identifier: Apache-2.0

/** Decode the versioned, length-delimited response shared by native and WASM engines. */

import { Reader } from "./engine-wire-reader";
import type { EngineOutcome } from "./engine-wire-reader";
import type { EngineOperation } from "./engine-request";
import type {
  AzaJsonAbortedFailure as AbortedFailure,
  AzaJsonConfigurationFailure as ConfigurationFailure,
  AzaJsonMatch as Match,
  AzaJsonParseFailure as ParseFailure,
  AzaJsonRepairFailure as RepairFailure,
  AzaJsonResult as Result,
  AzaJsonSnapshot as Snapshot,
  AzaJsonSnapshotFailure as SnapshotFailure,
  AzaJsonSpan as Span,
  AzaJsonStreamFailure as StreamFailure,
  AzaJsonStreamSummary as StreamSummary,
  AzaJson as Value,
} from "../../../src/types";

// A corrupt transport is distinct from damaged JSON recovered by the core.
export type EngineBoundaryFailure = {
  readonly kind: "engine-protocol-failed";
  readonly reason: "invalid-boundary" | "internal-failure" | "malformed-response";
};

/**
 * Only `configureResolved` can refuse a setting with no matching field or repair bit.
 * Dropping it would silently run the wrong call.
 */
export type EngineUnsupportedOption = {
  readonly kind: "engine-unsupported-option";
  readonly option: string;
};

export type EngineParseOutcome = EngineOutcome<
  Value,
  ParseFailure | AbortedFailure | EngineBoundaryFailure
>;
export type EngineRepairOutcome = EngineOutcome<
  string | readonly Match<string>[],
  RepairFailure | AbortedFailure | EngineBoundaryFailure
>;
export type EngineSpanOutcome = EngineOutcome<
  Span | readonly Match<Span>[],
  ParseFailure | AbortedFailure | EngineBoundaryFailure
>;
export type EngineStreamOutcome = EngineOutcome<
  unknown,
  StreamFailure | ConfigurationFailure | EngineBoundaryFailure | EngineUnsupportedOption
>;
export type EngineStreamItem = EngineStreamOutcome | StreamSummary;
export type EngineStreamState = { closed: boolean };
export type EngineOperationStep =
  | { readonly kind: "checkpoint" }
  | { readonly kind: "complete" }
  | {
      readonly kind: "item";
      readonly outcome: EngineParseOutcome | EngineRepairOutcome | EngineSpanOutcome;
      readonly complete: boolean;
    };
const STREAM_FINISHED = 0x80;
export type EngineSnapshotOutcome = Result<
  Snapshot | undefined,
  SnapshotFailure | EngineBoundaryFailure
>;

export type EngineStopOutcome = Extract<EngineParseOutcome, { ok: false }> & {
  readonly failure: AbortedFailure | EngineBoundaryFailure;
};

/** A stop must be an aborted receipt, never a view or a successfully finalized value. */
export const decodeEngineStopResponse = (
  bytes: Uint8Array,
  context = DEFAULT_ENGINE_DECODE_CONTEXT,
): EngineStopOutcome => {
  const stopped = decodeEngineResponse(bytes, context);
  return !stopped.ok && stopped.failure.kind === "aborted"
    ? { ...stopped, failure: stopped.failure }
    : malformed();
};

export type EngineDecodeContext = {
  readonly nullPrototype: boolean;
  /** The caller's `locations`: an outcome keeps its own span only when asked (Rust also computes it for selections, whose matches need spans). */
  readonly locations: boolean;
  readonly selected: boolean;
};

export const DEFAULT_ENGINE_DECODE_CONTEXT: EngineDecodeContext = {
  nullPrototype: false,
  locations: false,
  selected: false,
};

// Stream values are unbounded; decoded selection metadata identifies matches without revalidating data.
export const isEngineMatch = (value: unknown): value is Match =>
  typeof value === "object" &&
  value !== null &&
  "valueIndex" in value &&
  typeof value.valueIndex === "number" &&
  "value" in value &&
  "path" in value &&
  Array.isArray(value.path) &&
  "selectors" in value &&
  Array.isArray(value.selectors) &&
  "span" in value;

export const decodeEngineResponse = (
  bytes: Uint8Array,
  context = DEFAULT_ENGINE_DECODE_CONTEXT,
): EngineParseOutcome => {
  try {
    const reader = new Reader(bytes, context.nullPrototype, context.locations);
    reader.expect(1);
    const outcome = readOutcome(reader);
    if (!reader.done()) throw new RangeError("trailing response bytes");
    return outcome;
  } catch {
    return malformed();
  }
};

export const decodeEngineManyResponse = (
  bytes: Uint8Array,
  context = DEFAULT_ENGINE_DECODE_CONTEXT,
): readonly EngineParseOutcome[] => {
  try {
    const reader = new Reader(bytes, context.nullPrototype, context.locations);
    reader.expect(1);
    reader.expect(6);
    const outcomes: EngineParseOutcome[] = [];
    const count = reader.length();
    for (let i = 0; i < count; i++) outcomes.push(readOutcome(reader));
    if (!reader.done()) throw new RangeError("trailing response bytes");
    return outcomes;
  } catch {
    return [malformed()];
  }
};

// Read 4 appends terminal state to the existing outcome frame, so its payload codec stays shared.
export const decodeEngineOperationResponse = (
  bytes: Uint8Array,
  operation: EngineOperation,
  context: EngineDecodeContext,
  state: EngineStreamState,
): EngineOperationStep => {
  const failed = (): EngineOperationStep => {
    state.closed = true;
    return { kind: "item", outcome: malformed(), complete: true };
  };
  const terminal = bytes.at(-1);
  if (bytes.length < 3 || (terminal !== 0 && terminal !== 1)) return failed();
  const frame = bytes.subarray(0, -1);
  const complete = terminal === 1;
  if (frame[1] === 6) {
    const items = decodeEngineManyResponse(frame, context);
    if (items.length === 0) {
      state.closed = complete;
      return { kind: complete ? "complete" : "checkpoint" };
    }
    const outcome = items[0];
    if (operation !== "parseMany" || items.length !== 1 || outcome === undefined) return failed();
    state.closed = complete || (!outcome.ok && outcome.failure.kind === "engine-protocol-failed");
    return { kind: "item", outcome, complete: state.closed };
  }
  if (operation === "parseMany" || !complete) return failed();
  const outcome =
    operation === "repair"
      ? decodeEngineRepairResponse(frame, context)
      : operation === "findJsonSpan"
        ? decodeEngineSpanResponse(frame, context)
        : decodeEngineResponse(frame, context);
  state.closed = true;
  return { kind: "item", outcome, complete: true };
};

export const decodeEngineStreamResponse = (
  bytes: Uint8Array,
  context = DEFAULT_ENGINE_DECODE_CONTEXT,
  state?: EngineStreamState,
): EngineStreamItem[] => {
  try {
    const reader = new Reader(bytes, context.nullPrototype, context.locations);
    reader.expect(1);
    const batch = reader.byte();
    if ((batch & ~STREAM_FINISHED) !== 6) throw new RangeError("invalid stream batch");
    const outcomes: EngineStreamItem[] = [];
    const count = reader.length();
    for (let i = 0; i < count; i++) outcomes.push(readStreamOutcome(reader.byte(), reader));
    if (!reader.done()) throw new RangeError("trailing response bytes");
    // Publish control state only after validating the complete response; payload arrays are owned.
    if (state !== undefined) state.closed = (batch & STREAM_FINISHED) !== 0;
    return outcomes;
  } catch {
    if (state !== undefined) state.closed = true;
    return [malformed()];
  }
};

export const decodeEngineRepairResponse = (
  bytes: Uint8Array,
  context = DEFAULT_ENGINE_DECODE_CONTEXT,
): EngineRepairOutcome => {
  try {
    const reader = new Reader(bytes, context.nullPrototype, context.locations);
    reader.expect(1);
    const tag = reader.byte();
    let outcome: EngineRepairOutcome;
    if (context.selected && tag === 0) {
      const value = reader.value();
      if (!selectedValuesAre(value, (item) => typeof item === "string"))
        throw new RangeError("selected repair response is not text");
      outcome = reader.success(value);
    } else if (tag === 0) {
      const value = reader.value();
      if (typeof value !== "string") throw new RangeError("repair response is not text");
      outcome = reader.success(value);
    } else {
      const parsed = readConfiguredParseOutcome(tag, reader);
      if (parsed.ok) throw new RangeError("invalid repair success tag");
      outcome = parsed;
    }
    if (!reader.done()) throw new RangeError("trailing response bytes");
    return outcome;
  } catch {
    return malformed();
  }
};

export const decodeEngineSpanResponse = (
  bytes: Uint8Array,
  context = DEFAULT_ENGINE_DECODE_CONTEXT,
): EngineSpanOutcome => {
  try {
    const reader = new Reader(bytes, context.nullPrototype, context.locations);
    reader.expect(1);
    const tag = reader.byte();
    let outcome: EngineSpanOutcome;
    if (context.selected && tag === 0) {
      const value = reader.value();
      if (!selectedValuesAre(value, isSpan))
        throw new RangeError("selected span response is not a span");
      outcome = reader.success(value);
    } else if (tag === 8) outcome = reader.success(reader.span());
    else {
      const parsed = readConfiguredParseOutcome(tag, reader);
      if (parsed.ok) throw new RangeError("invalid span success tag");
      outcome = parsed;
    }
    if (!reader.done()) throw new RangeError("trailing response bytes");
    return outcome;
  } catch {
    return malformed();
  }
};

const selectedValuesAre = <T>(
  value: Value,
  accepts: (value: unknown) => value is T,
): value is readonly Match<T>[] =>
  Array.isArray(value) &&
  value.every(
    (item) =>
      typeof item === "object" &&
      item !== null &&
      "value" in item &&
      accepts(Reflect.get(item, "value")),
  );

const isSpan = (value: unknown): value is Span =>
  typeof value === "object" && value !== null && "start" in value && "end" in value;

export const decodeEngineSnapshotResponse = (
  bytes: Uint8Array,
  context = DEFAULT_ENGINE_DECODE_CONTEXT,
): EngineSnapshotOutcome => {
  try {
    const reader = new Reader(bytes, context.nullPrototype, context.locations);
    reader.expect(1);
    const tag = reader.byte();
    let outcome: EngineSnapshotOutcome;
    if (tag === 18) outcome = { ok: true, value: undefined };
    else if (tag === 19) outcome = { ok: true, value: reader.snapshot() };
    else {
      const parsed = readExtendedOutcome(tag, reader);
      if (parsed.ok) throw new RangeError("invalid snapshot success tag");
      if (parsed.failure.kind !== "limit-reached" && parsed.failure.kind !== "policy-refused")
        throw new RangeError("invalid snapshot failure tag");
      outcome = { ok: false, failure: parsed.failure };
    }
    if (!reader.done()) throw new RangeError("trailing response bytes");
    return outcome;
  } catch {
    return malformed();
  }
};

const readOutcome = (reader: Reader): EngineParseOutcome => {
  return readConfiguredParseOutcome(reader.byte(), reader);
};

const readConfiguredParseOutcome = (tag: number, reader: Reader): EngineParseOutcome => {
  if (tag <= 5) return readParseOutcome(tag, reader);
  if (tag === 9) return reader.failed(reader.noMatch());
  if (tag === 13) return reader.failed(reader.policyRefused());
  if (tag === 20) return reader.failed(reader.aborted());
  throw new RangeError("invalid configured outcome tag");
};

const readParseOutcome = (tag: number, reader: Reader): EngineParseOutcome => {
  if (tag === 0) return reader.success(reader.value());
  if (tag === 1) return reader.failed({ kind: "no-json-found" });
  if (tag === 3) return reader.failed(reader.limit());
  if (tag === 4) {
    if (reader.byte() > 7) throw new RangeError("invalid boundary reason");
    return { ok: false, failure: { kind: "engine-protocol-failed", reason: "invalid-boundary" } };
  }
  if (tag === 5)
    return { ok: false, failure: { kind: "engine-protocol-failed", reason: "internal-failure" } };
  throw new RangeError("invalid outcome tag");
};

const SCALAR_KINDS = ["string", "number", "literal"] as const;

const readStreamOutcome = (tag: number, reader: Reader): EngineStreamItem => {
  if (tag === 10) return reader.failed({ kind: "stream-closed" });
  if (tag === 14) {
    const complete = reader.boolean();
    const roots = reader.length();
    const matches = reader.length();
    const unmatched: number[] = [];
    const count = reader.length();
    for (let i = 0; i < count; i++) unmatched.push(reader.length());
    return { kind: "summary", complete, roots, matches, unmatched };
  }
  if (tag === 15 || tag === 21) {
    const id = reader.length();
    const valueIndex = reader.length();
    const path = reader.path();
    const selectors: number[] = [];
    const count = reader.length();
    for (let i = 0; i < count; i++) selectors.push(reader.length());
    if (tag === 21) return reader.success({ kind: "start", id, valueIndex, path, selectors });
    const kind = SCALAR_KINDS[reader.byte()];
    if (kind === undefined) throw new RangeError("invalid fragment scalar tag");
    return reader.success({ kind: "start", id, valueIndex, path, selectors, scalar: kind });
  }
  if (tag === 16)
    return reader.success({ kind: "data", id: reader.length(), text: reader.stringValue() });
  if (tag === 17 || tag === 22) {
    const id = reader.length();
    const span = reader.span();
    const complete = reader.boolean();
    if (tag === 17) return reader.success({ kind: "end", id, span, complete });
    const scalarTag = reader.byte();
    const kind = SCALAR_KINDS[scalarTag - 1];
    if (scalarTag > 3 || (scalarTag === 0 && complete))
      throw new RangeError("invalid fragment end scalar tag");
    return reader.success({ kind: "end", id, span, scalar: kind ?? "missing", complete });
  }
  const outcome = readExtendedOutcome(tag, reader);
  return outcome;
};

const readExtendedOutcome = (
  tag: number,
  reader: Reader,
): Result<Value, ParseFailure | ConfigurationFailure | StreamFailure | EngineBoundaryFailure> => {
  if (tag <= 5) return readParseOutcome(tag, reader);
  if (tag === 9) return reader.failed(reader.noMatch());
  if (tag === 11) return reader.failed(reader.invalidOptions());
  if (tag === 12) return reader.failed({ kind: "non-scalar-selection", path: reader.path() });
  if (tag === 13) return reader.failed(reader.policyRefused());
  throw new RangeError("invalid extended outcome tag");
};

const malformed = (): { readonly ok: false; readonly failure: EngineBoundaryFailure } => ({
  ok: false,
  failure: { kind: "engine-protocol-failed", reason: "malformed-response" },
});
