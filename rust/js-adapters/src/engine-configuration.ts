// SPDX-License-Identifier: Apache-2.0

/** Encode validated parser settings once for native and WASM parser handles. */

import { DEFAULT_OPTIONS, RECOVERY_FLAG } from "../../../src/options";
import type { ResolvedOptions } from "../../../src/options";
import { ANY, ANY_DEPTH } from "../../../src/selector";
import type { AzaJsonSelectorPath as SelectorPath } from "../../../src/selector";
import type { AzaJsonSourceFragmentsFeature } from "../../../src/types";
import { OPERATION_TAG } from "./engine-request";
import {
  DANGEROUS_KEY_TAGS,
  DIAGNOSTICS_TAGS,
  RECOVER_BITS,
  WIRE_FIELDS,
  WIRE_SIZE,
} from "./engine-options.generated";
import type { WireField } from "./engine-options.generated";
import type { EngineOperation } from "./engine-request";

// A view may repeat delivered content; a stop receipt contains only undelivered recovery.
export const ENGINE_STREAM_READ = { view: 0, stop: 1, pull: 2, preview: 3, advance: 4 } as const;

export type EngineStreamingOptions =
  | {
      readonly wholeInput: true;
      readonly pull: true;
      readonly summary?: never;
      readonly fragments?: never;
      readonly view?: never;
    }
  | ({ readonly wholeInput?: never; readonly pull?: true } & (
      | {
          readonly summary?: boolean;
          readonly fragments?: false;
          readonly view?: "shared" | "owned" | "unfrozen";
        }
      | {
          readonly summary?: boolean;
          readonly fragments: true | AzaJsonSourceFragmentsFeature;
          readonly view?: never;
        }
    ));

export type EngineStreamOptions =
  | (EngineStreamingOptions & { readonly cooperative?: never })
  | {
      readonly cooperative: EngineOperation;
      readonly wholeInput?: never;
      readonly pull?: never;
      readonly summary?: never;
      readonly fragments?: never;
      readonly view?: never;
    };

export const encodeEngineStreamOptions = (options?: EngineStreamOptions): number =>
  options?.cooperative !== undefined
    ? 64 | OPERATION_TAG[options.cooperative]
    : Number(options?.summary === true) |
      (Number(options?.fragments !== undefined && options.fragments !== false) << 1) |
      (Number(options?.view !== undefined) << 2) |
      (Number(typeof options?.fragments === "object") << 3) |
      (Number(options?.pull === true) << 4) |
      (Number(options?.wholeInput === true) << 5);
const integer = (out: number[], value: number): void => {
  // An unlimited bound has one spelling on every host; the receiver maps it to its address space.
  let remaining = value === Infinity ? 0xffff_ffff_ffff_ffffn : BigInt(value);
  for (let i = 0; i < 8; i++) {
    out.push(Number(remaining & 0xffn));
    remaining >>= 8n;
  }
};

const text = (out: number[], value: string): void => {
  out.push(7);
  integer(out, value.length);
  for (let i = 0; i < value.length; i++) {
    const unit = value.charCodeAt(i);
    out.push(unit & 0xff, unit >>> 8);
  }
};

const strings = (out: number[], values: readonly string[]): void => {
  integer(out, values.length);
  for (const value of values) text(out, value);
};

const paths = (out: number[], values: readonly SelectorPath[]): void => {
  integer(out, values.length);
  for (const path of values) {
    integer(out, path.length);
    for (const segment of path) {
      if (typeof segment === "string") {
        out.push(0);
        text(out, segment);
      } else if (typeof segment === "number") {
        out.push(1);
        integer(out, segment);
      } else if (segment === ANY || segment === ANY_DEPTH) out.push(segment === ANY ? 2 : 3);
      else if (segment.kind === "index-range") {
        // The end is absent for an open range, so a flag says whether it follows.
        const { from, to } = segment.toJSON();
        out.push(6);
        integer(out, from);
        out.push(flag(to !== null));
        if (to !== null) integer(out, to);
      } else {
        // A text match: tag, test kind, text (`boundary/src/configuration.rs` decodes the same order).
        // Never fold it into a wildcard: that would match every node.
        const test = segment.test as Record<string, string>;
        const [kind] = Object.keys(test) as [string];
        out.push(segment.kind === "key-match" ? 4 : 5);
        out.push(
          segment.kind === "key-match"
            ? ["contains", "prefix", "suffix"].indexOf(kind)
            : ["equals", "contains", "prefix", "suffix"].indexOf(kind),
        );
        text(out, test[kind] as string);
      }
    }
  }
};

/** A wire field's host value, by the kind the generated layout gives it. */
type WireValue = { u64: bigint; u8: number; span: readonly number[] };

const flag = (value: boolean): number => Number(value);

// An unlimited bound has one spelling on every host; the receiver maps it to its address space.
const limit = (value: number): bigint =>
  value === Infinity ? 0xffff_ffff_ffff_ffffn : BigInt(value);

const listBytes = <T>(write: (out: number[], value: T) => void, value: T): number[] => {
  const out: number[] = [];
  write(out, value);
  return out;
};

/**
 * How each wire field is read from the resolved options. Keyed by the GENERATED field names and typed
 * by their generated kinds, so a field Rust adds or drops, or a kind it changes, fails `tsc` here
 * until it is mapped: the hand byte order this replaced dropped options with no slot in silence.
 */
const WIRE_VALUES: {
  [F in WireField]: (options: ResolvedOptions) => WireValue[(typeof WIRE_FIELDS)[F]["kind"]];
} = {
  max_depth: (o) => limit(o.maxDepth),
  max_errors: (o) => limit(o.maxErrors),
  diagnostics_max_entries: (o) => limit(o.diagnostics === false ? 0 : o.diagnostics.maxEntries),
  max_buffer: (o) => limit(o.maxBuffer),
  max_scalar: (o) => limit(o.maxScalar),
  max_retained: (o) => limit(o.maxRetained),
  // Bit `bit` set accepts that kind; a kind TypeScript does not know keeps Rust's default.
  recover: (o) => {
    const known = o.recover as Partial<Record<string, boolean>>;
    let bits = 0n;
    for (const [name, { bit, default: on }] of Object.entries(RECOVER_BITS))
      if (known[name] ?? on) bits |= 1n << BigInt(bit);
    return bits;
  },
  custom_dangerous_keys: (o) => listBytes(strings, o.customDangerousKeys),
  required_keys: (o) => listBytes(strings, o.requiredKeys),
  selection_skip: (o) => listBytes(paths, o.selection?.skip?.spelled ?? []),
  selection_select: (o) => listBytes(paths, o.selection?.select?.spelled ?? []),
  cut_suffix: (o) => listBytes(text, o.cutSuffix),
  diagnostics: (o) =>
    DIAGNOSTICS_TAGS.indexOf(
      o.diagnostics === false ? "off" : o.diagnostics.scope === "all" ? "all" : "on",
    ),
  on_dangerous_key: (o) => DANGEROUS_KEY_TAGS.indexOf(o.onDangerousKey),
  locations: (o) => flag(o.locations),
  null_prototype: (o) => flag(o.nullPrototype),
  exact_numbers: (o) => flag(o.exactNumbers),
  object_only: (o) => flag(o.objectOnly),
  repair_broken: (o) => flag(o.repairBroken),
  occurrences: (o) => flag(o.occurrences),
  fail_fast: (o) => flag(o.failFast),
  keep_script_escapes: (o) => flag(o.keepScriptEscapes),
  safe_text: (o) => flag(o.safeText !== false),
  selection_present: (o) => flag(o.selection?.select !== undefined),
};

// Group flags have already resolved into individual repair bits, including explicit overrides.
// The encoder checks any unmapped non-default bit below.
const grouped = Object.values(RECOVERY_FLAG);

/** `snakeCase("maxDepth")` is `"max_depth"`: wire fields are named after the resolved keys. */
const snakeCase = (key: string): string => key.replace(/[A-Z]/gu, (c) => `_${c.toLowerCase()}`);

/**
 * Key names without a corresponding parser field. A group option may also resolve to repair
 * bits. Fragments travel with the stream, so they need no parser field.
 */
export const OPTIONS_WITHOUT_WIRE_FIELD: readonly (keyof ResolvedOptions)[] = (
  Object.keys(DEFAULT_OPTIONS) as (keyof ResolvedOptions)[]
).filter(
  (key) =>
    key !== "fragments" &&
    !grouped.some((flag) => flag === key) &&
    !Object.keys(WIRE_FIELDS).some(
      (field) => field === snakeCase(key) || field.startsWith(`${snakeCase(key)}_`),
    ),
);

/**
 * Refuse a non-default setting without a wire field or repair bit. Silently dropping it
 * would make a replay look like a test of a setting it never sent.
 */
export const encodeEngineConfiguration = (
  options: ResolvedOptions,
): Uint8Array | { readonly unsupported: keyof ResolvedOptions | `recover.${string}` } => {
  for (const key of OPTIONS_WITHOUT_WIRE_FIELD)
    if (!Object.is(options[key], DEFAULT_OPTIONS[key])) return { unsupported: key };
  const recover = options.recover as Readonly<Record<string, boolean>>;
  const defaults = DEFAULT_OPTIONS.recover as Readonly<Record<string, boolean>>;
  for (const kind of Object.keys(recover))
    if (!(kind in RECOVER_BITS) && recover[kind] !== defaults[kind])
      return { unsupported: `recover.${kind}` };
  return encodeWire(options);
};

/** No host override needs checking when encoding the unchanged host defaults. */
export const encodeDefaultEngineConfiguration = (): Uint8Array => encodeWire(DEFAULT_OPTIONS);

const encodeWire = (options: ResolvedOptions): Uint8Array => {
  const header = new DataView(new ArrayBuffer(WIRE_SIZE));
  const arena: number[] = [];
  for (const field of Object.keys(WIRE_FIELDS) as WireField[]) {
    const { offset, kind } = WIRE_FIELDS[field];
    const value = WIRE_VALUES[field](options);
    if (kind === "u8") header.setUint8(offset, value as number);
    else if (kind === "u64") header.setBigUint64(offset, value as bigint, true);
    else {
      const bytes = value as readonly number[];
      header.setUint32(offset, arena.length, true);
      header.setUint32(offset + 4, bytes.length, true);
      for (const byte of bytes) arena.push(byte);
    }
  }
  const out = new Uint8Array(WIRE_SIZE + arena.length);
  out.set(new Uint8Array(header.buffer), 0);
  out.set(arena, WIRE_SIZE);
  return out;
};
