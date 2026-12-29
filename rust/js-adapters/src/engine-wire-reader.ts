// SPDX-License-Identifier: Apache-2.0

/** Read typed values from the shared native and WASM response protocol. */

import { readValue } from "./engine-wire-value";
import { isCutKind, isErrorKind } from "../../../src/kinds";
import { RECOVERY_FLAG } from "../../../src/options";
import { REPAIR_PENALTY } from "../../../src/types";
import type {
  AzaJsonAbortedFailure as AbortedFailure,
  AzaJsonConfigurationFailure as ConfigurationFailure,
  AzaJsonDiagnostics as Diagnostics,
  AzaJsonParseError as ParseError,
  AzaJsonParseFailure as ParseFailure,
  AzaJsonRepairKind as RepairKind,
  AzaJsonResult as Result,
  AzaJsonSourcePath as SourcePath,
  AzaJsonSnapshot as Snapshot,
  AzaJsonSpan as Span,
  AzaJsonSwitchableRepair as SwitchableRepair,
  AzaJson as Value,
  AzaJsonCompletion,
  AzaJsonRecovery,
} from "../../../src/types";

const isSwitchableRepair = (value: string): value is SwitchableRepair =>
  Object.hasOwn(RECOVERY_FLAG, value);
const OPTION_REASONS = ["selector", "skip-tail", "root-filter"] as const;
const memberOf = <T extends string>(values: readonly T[], value: string): value is T =>
  values.some((candidate) => candidate === value);
const isRepairKind = (value: string): value is RepairKind => Object.hasOwn(REPAIR_PENALTY, value);

export type EngineOutcome<T, F> = Result<T, F> &
  (
    | AzaJsonCompletion
    | {
        readonly complete?: never;
        readonly cut?: never;
        readonly limited?: never;
      }
  ) & {
    readonly span?: Span;
    readonly diagnostics?: Diagnostics;
    readonly more?: true;
  };
export class Reader {
  private at = 0;
  private readonly view: DataView;

  constructor(
    private readonly bytes: Uint8Array,
    private readonly nullPrototype = false,
    private readonly locations = false,
  ) {
    this.view = new DataView(bytes.buffer, bytes.byteOffset, bytes.byteLength);
  }

  done(): boolean {
    return this.at === this.bytes.length;
  }

  byte(): number {
    const value = this.bytes[this.at];
    if (value === undefined) throw new RangeError("truncated response");
    this.at++;
    return value;
  }

  expect(expected: number): void {
    if (this.byte() !== expected) throw new RangeError("unsupported protocol version");
  }

  value(): Value {
    return readValue(this, this.nullPrototype);
  }

  double(): number {
    this.take(8);
    return this.view.getFloat64(this.at - 8, true);
  }

  span(): Span {
    return { start: this.position(), end: this.position() };
  }

  boolean(): boolean {
    return this.flag();
  }

  completion(): AzaJsonCompletion {
    // Cut presence is the wire authority; never infer completion from the recovered value.
    let result: AzaJsonCompletion = { complete: true };
    if (this.flag()) {
      const kind = this.text();
      // The one runtime list of cut kinds: a hand-kept copy here lacked `literal`, so every answer
      // cut inside a literal failed to decode.
      if (!isCutKind(kind)) throw new RangeError("invalid cut kind");
      const path = this.path();
      const text = this.flag() ? this.text() : undefined;
      result = { complete: false, cut: text === undefined ? { path, kind } : { path, kind, text } };
    }
    const count = this.length();
    if (count === 0) return result;
    const limited: NonNullable<AzaJsonCompletion["limited"]>[number][] = [];
    for (let i = 0; i < count; i++) {
      const kind = this.text();
      if (
        kind !== "depth-cut" &&
        kind !== "scalar-cut" &&
        kind !== "replay-cut" &&
        kind !== "retained-cut"
      )
        throw new RangeError("invalid limited kind");
      const path = this.path();
      const at = this.position();
      limited.push({ kind, at, path });
    }
    return { ...result, limited };
  }

  private recovery(): AzaJsonRecovery {
    const value = this.value();
    return { value, ...this.completion() };
  }

  stringValue(): string {
    const value = this.value();
    if (typeof value !== "string") throw new RangeError("response value is not text");
    return value;
  }

  snapshot(): Snapshot {
    const value = this.value();
    const valueIndex = this.length();
    return { value, valueIndex, ...this.completion() };
  }

  success<T>(value: T): EngineOutcome<T, never> {
    const completion = this.flag() ? this.completion() : undefined;
    // Keep outcome metadata in the shared corpus spelling without reordering recovered members.
    const outcome: { ok: true; value: T; span?: Span; diagnostics?: Diagnostics; more?: true } =
      completion === undefined ? { ok: true, value } : { ok: true, value, ...completion };
    const more = this.flag();
    if (this.flag()) {
      // Always consumed (the bytes are on the wire); kept only when the caller set `locations`.
      const span = this.span();
      if (this.locations) outcome.span = span;
    }
    const diagnostics = this.report();
    if (diagnostics !== undefined) outcome.diagnostics = diagnostics;
    if (more) outcome.more = true;
    return outcome;
  }

  failed<F>(failure: F): EngineOutcome<never, F> {
    const outcome: { ok: false; failure: F; diagnostics?: Diagnostics } = { ok: false, failure };
    const diagnostics = this.report();
    if (diagnostics !== undefined) outcome.diagnostics = diagnostics;
    return outcome;
  }

  private report(): Diagnostics | undefined {
    if (!this.flag()) return undefined;
    const repairs: Diagnostics["repairs"][number][] = [];
    const repairCount = this.length();
    for (let i = 0; i < repairCount; i++) {
      const kind = this.text();
      if (!isRepairKind(kind)) throw new RangeError("invalid repair kind");
      repairs.push({ kind, at: this.position(), path: this.path(), valueIndex: this.length() });
    }
    const errors: ParseError[] = [];
    const errorCount = this.length();
    for (let i = 0; i < errorCount; i++) errors.push(this.parseError());
    const counts = { repairs: this.length(), errors: this.length() };
    const entriesComplete = this.flag();
    const scanComplete = this.flag();
    const scopeTag = this.byte();
    if (scopeTag > 1) throw new RangeError("invalid diagnostics scope");
    this.take(8);
    const confidence = this.view.getFloat64(this.at - 8, true);
    const laterValues: Span[] = [];
    const laterCount = this.length();
    for (let i = 0; i < laterCount; i++) laterValues.push(this.span());
    return {
      repairs,
      errors,
      counts,
      entriesComplete,
      scanComplete,
      scope: scopeTag === 0 ? "all" : "selected",
      confidence,
      laterValues,
    };
  }

  path(): SourcePath {
    const path: (string | number)[] = [];
    const count = this.length();
    for (let i = 0; i < count; i++) {
      const tag = this.byte();
      if (tag === 0) {
        const keyTag = this.byte();
        if (keyTag !== 6 && keyTag !== 7) throw new RangeError("invalid path key tag");
        path.push(this.string(keyTag));
      } else if (tag === 1) path.push(this.length());
      else throw new RangeError("invalid path segment tag");
    }
    return path;
  }

  noMatch(): Extract<ParseFailure, { kind: "no-match" }> {
    const requiredKeys: string[] = [];
    const count = this.length();
    for (let i = 0; i < count; i++) requiredKeys.push(this.text());
    const failure: Extract<ParseFailure, { kind: "no-match" }> = {
      kind: "no-match",
      expected: "object",
      requiredKeys,
    };
    if (this.flag()) failure.recovered = this.recovery();
    return failure;
  }

  invalidOptions(): Extract<ConfigurationFailure, { kind: "invalid-options" }> {
    const field = this.text();
    const reason = this.text();
    if (!memberOf(OPTION_REASONS, reason)) throw new RangeError("invalid option reason");
    return { kind: "invalid-options", field, reason };
  }

  policyRefused(): Extract<ParseFailure, { kind: "policy-refused" }> {
    const failure: Extract<ParseFailure, { kind: "policy-refused" }> = {
      kind: "policy-refused",
      issue: this.parseError(),
    };
    if (this.flag()) failure.recovered = this.recovery();
    return failure;
  }

  aborted(): AbortedFailure {
    const failure: AbortedFailure = { kind: "aborted", reason: undefined };
    return this.flag() ? { ...failure, recovered: this.recovery() } : failure;
  }

  private parseError(): ParseError {
    const kind = this.text();
    if (!isErrorKind(kind)) throw new RangeError("invalid parse error kind");
    const valueIndex = this.length();
    const path = this.path();
    const at = this.position();
    const line = this.length();
    const column = this.length();
    const context = this.text();
    const refused = this.flag() ? this.text() : undefined;
    if (refused !== undefined && !isSwitchableRepair(refused))
      throw new RangeError("invalid refused repair kind");
    return { kind, at, line, column, context, refused, path, valueIndex };
  }

  limit(): Extract<ParseFailure, { kind: "limit-reached" }> {
    const resources = ["errors", "buffer", "depth", "scalar", "retained"] as const;
    const resource = resources[this.byte()];
    if (resource === undefined) throw new RangeError("invalid resource tag");
    const failure: {
      kind: "limit-reached";
      resource: (typeof resources)[number];
      limit: number;
      at?: { offset: number; unit: "utf16" | "byte"; chunk?: number };
      recovered?: AzaJsonRecovery;
    } = { kind: "limit-reached", resource, limit: this.length() };
    if (this.flag()) failure.at = this.position();
    if (this.flag()) failure.recovered = this.recovery();
    return failure;
  }

  private position(): Span["start"] {
    const offset = this.length();
    const unitTag = this.byte();
    if (unitTag > 1) throw new RangeError("invalid position unit");
    const position: { offset: number; unit: "utf16" | "byte"; chunk?: number } = {
      offset,
      unit: unitTag === 0 ? "utf16" : "byte",
    };
    if (this.flag()) position.chunk = this.length();
    return position;
  }

  private flag(): boolean {
    const value = this.byte();
    if (value > 1) throw new RangeError("invalid flag");
    return value === 1;
  }

  /** @deprecated Decodes each string on its own (UTF-16 through a `fromCharCode` spread, UTF-8 through `utf8`). Replaced by the tape: one decoded text per answer with UTF-16 end offsets read by `slice` (9-20 ns a string against 36-60 for a decoder per string), keys from a table built once per call. */
  string(tag: 6 | 7): string {
    if (tag === 6) return this.utf8();
    const count = this.length();
    const bytes = this.take(count * 2);
    let value = "";
    for (let start = 0; start < count; start += 0x2000) {
      const end = Math.min(start + 0x2000, count);
      const units = new Uint16Array(end - start);
      const view = new DataView(bytes.buffer, bytes.byteOffset, bytes.byteLength);
      for (let i = start; i < end; i++) units[i - start] = view.getUint16(i * 2, true);
      value += String.fromCharCode(...units);
    }
    return value;
  }

  private text(): string {
    const tag = this.byte();
    if (tag !== 6 && tag !== 7) throw new RangeError("invalid text tag");
    return this.string(tag);
  }

  /** @deprecated Builds a new `TextDecoder` per string, the slowest measured route; replaced with `string` by the tape. */
  utf8(): string {
    return new TextDecoder("utf-8", { fatal: true }).decode(this.take(this.length()));
  }

  /** @deprecated Reads every length as a 64-bit `BigInt`; the tape writes counts and offsets as `u32`. */
  length(): number {
    this.take(8);
    const value = this.view.getBigUint64(this.at - 8, true);
    if (value > BigInt(Number.MAX_SAFE_INTEGER)) throw new RangeError("oversized response field");
    return Number(value);
  }

  private take(length: number): Uint8Array {
    const end = this.at + length;
    if (!Number.isSafeInteger(length) || end > this.bytes.length)
      throw new RangeError("truncated response");
    const value = this.bytes.subarray(this.at, end);
    this.at = end;
    return value;
  }
}
