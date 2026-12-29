// SPDX-License-Identifier: Apache-2.0

/**
 * Encodes a recovered value as JSON text, exact numbers included, listing every part JSON cannot
 * spell that it wrote as `null`.
 *
 * `JSON.stringify` is not used because it lies in four ways this package must not: it rounds an
 * exact number or throws on it, silently drops an `undefined` member or nulls an array hole,
 * calls getters and `toJSON` (so the text describes a value nobody handed it), and recurses (so a
 * deep enough value throws instead of failing). This walks with an explicit stack, reads every
 * member through its property descriptor so an accessor is replaced and listed rather than run, and bounds
 * the output the way the parser bounds its input.
 */
import type { AzaJsonEncodingFailure, AzaJsonEncodingIssue, AzaJsonStringifyResult } from "./types";
import { checkHelperOptions, configurationError, isPlainObject } from "./configuration-error";
import { isExactNumber } from "./exact-number";
import { limitOf, TEXT_CAP } from "./options";
import type { Exact } from "./options";

export type AzaJsonStringifyOptions = {
  /**
   * Output bound in UTF-16 code units. Unset, it is the largest string a host holds (2^29 units), so
   * only output no string could carry fails, typed instead of a host throw; any negative value or
   * `Infinity` removes it.
   */
  readonly maxOutput?: number | null;
  /**
   * Refuse at the first part JSON cannot spell instead of writing `null` there and listing it in
   * `replaced`. For a caller whose next step must not see a changed value.
   */
  readonly failFast?: boolean | null;
  /**
   * Writes the members of every object in this order, so equal values give equal text whatever order
   * they were built in: import `sortedKeys`, or pass your own comparison. Omitted, members keep
   * their own order.
   */
  readonly keyOrder?: ((left: string, right: string) => number) | null;
};

type Path = (string | number)[];
type NonJson = Extract<AzaJsonEncodingFailure, { kind: "non-json-value" }>["valueKind"];

/** An open container: what remains to be written from it and how it closes. */
type Frame = {
  readonly value: object;
  /** Own enumerable keys of an object; `undefined` for an array, which is read by index. */
  readonly keys: readonly string[] | undefined;
  readonly length: number;
  index: number;
};

const digitsFrom = (text: string, at: number): number => {
  while (at < text.length && text.charCodeAt(at) >= 0x30 && text.charCodeAt(at) <= 0x39) at++;
  return at;
};

/** RFC 8259 `number`: `-? (0 | [1-9][0-9]*) (. [0-9]+)? ([eE] [+-]? [0-9]+)?`, whole string. */
const isJsonNumber = (text: unknown): boolean => {
  if (typeof text !== "string") return false;
  let at = text.charCodeAt(0) === 0x2d ? 1 : 0;
  if (text.charCodeAt(at) === 0x30) at++;
  else {
    const end = digitsFrom(text, at);
    if (end === at) return false;
    at = end;
  }
  if (text.charCodeAt(at) === 0x2e) {
    const end = digitsFrom(text, at + 1);
    if (end === at + 1) return false;
    at = end;
  }
  if (text.charCodeAt(at) === 0x65 || text.charCodeAt(at) === 0x45) {
    at++;
    if (text.charCodeAt(at) === 0x2b || text.charCodeAt(at) === 0x2d) at++;
    const end = digitsFrom(text, at);
    if (end === at) return false;
    at = end;
  }
  return at === text.length;
};

/**
 * A member read that refuses accessors. `undefined` is a hole (array) or a proxy that denied a key it
 * reported, both of which the caller treats as the value `undefined`, which JSON cannot spell.
 */
const readMember = (
  container: object,
  key: string | number,
): { value: unknown } | { accessor: true } => {
  const descriptor = Object.getOwnPropertyDescriptor(container, key);
  if (descriptor === undefined) return { value: undefined };
  // Descriptor prototypes are caller-mutable too; inherited value must not disguise an accessor.
  return Object.hasOwn(descriptor, "value") ? { value: descriptor.value } : { accessor: true };
};

export function stringify<O extends AzaJsonStringifyOptions | undefined>(
  value: unknown,
  options: Exact<O, AzaJsonStringifyOptions>,
): AzaJsonStringifyResult;
// eslint-disable-next-line typescript/no-unnecessary-type-parameters -- Explicit generic forwarding needs this non-inferred overload; optional inference hides union typos.
export function stringify<O extends AzaJsonStringifyOptions = never>(
  value: unknown,
  options?: Exact<NoInfer<O>, AzaJsonStringifyOptions>,
): AzaJsonStringifyResult;
export function stringify(
  value: unknown,
  options?: AzaJsonStringifyOptions,
): AzaJsonStringifyResult {
  const checked =
    options === undefined
      ? undefined
      : checkHelperOptions(options, ["maxOutput", "failFast", "keyOrder"]);
  const requested = checked?.maxOutput;
  const failFast = checked?.failFast;
  const keyOrder = checked?.keyOrder;
  if (keyOrder != null && typeof keyOrder !== "function")
    throw configurationError({ kind: "invalid-options", field: "keyOrder", reason: "function" });
  if (failFast != null && typeof failFast !== "boolean")
    throw configurationError({ kind: "invalid-options", field: "failFast", reason: "boolean" });
  if (
    requested != null &&
    requested !== Infinity &&
    (typeof requested !== "number" || !Number.isSafeInteger(requested) || requested === 0)
  )
    throw configurationError({ kind: "invalid-options", field: "maxOutput", reason: "limit" });
  const maxOutput = limitOf(requested, TEXT_CAP);
  const out: string[] = [];
  let size = 0;
  const emit = (text: string): void => {
    out.push(text);
    size += text.length;
  };
  const path: Path = [];
  const ancestors = new Set<object>();
  const frames: Frame[] = [];
  const replaced: AzaJsonEncodingIssue[] = [];
  /**
   * A part JSON cannot spell: written as `null`, keeping its key or index, and listed, so the rest
   * of the caller's value is still written (root AGENTS.md "Serve callers"); `failFast` refuses.
   */
  const unencodable = (issue: AzaJsonEncodingIssue): AzaJsonEncodingFailure | false => {
    if (failFast === true) return issue;
    replaced.push(issue);
    emit("null");
    return false;
  };
  const nonJson = (valueKind: NonJson): AzaJsonEncodingFailure | false =>
    unencodable({ kind: "non-json-value", valueKind, path: [...path] });
  const outputLimit = (): AzaJsonEncodingFailure => ({
    kind: "limit-reached",
    resource: "output",
    limit: maxOutput,
  });

  /** Writes a scalar, or opens a container and answers `true` so the caller leaves its path entry. */
  const place = (v: unknown): AzaJsonEncodingFailure | boolean => {
    switch (typeof v) {
      case "string":
        // Escaping can only grow text: refuse an impossible fit before allocating the escaped copy.
        if (size + v.length + 2 > maxOutput) return outputLimit();
        emit(JSON.stringify(v));
        return false;
      case "number":
        if (Number.isNaN(v)) return nonJson("nan");
        if (!Number.isFinite(v)) return nonJson("infinity");
        emit(String(v));
        return false;
      case "boolean":
        emit(v ? "true" : "false");
        return false;
      case "undefined":
        return nonJson("undefined");
      case "bigint":
        return nonJson("bigint");
      case "function":
        return nonJson("function");
      case "symbol":
        return nonJson("symbol");
      case "object":
        break;
    }
    const object = v;
    if (object === null) {
      emit("null");
      return false;
    }
    if (ancestors.has(object)) return unencodable({ kind: "cycle", path: [...path] });
    let frame: Frame;
    // Inspecting a proxy runs its traps, which may throw — from the first property read (the
    // exact-number brand) on. That is the one place a caller's code runs during encoding, and its
    // failure is reported at the path, never propagated.
    try {
      if (isExactNumber(object)) {
        // The brand is a registry symbol, so any object can carry it: emitting its `text` unchecked
        // let `{ text: '1,"x":true' }` write members into the output. A real exact number's text is
        // always a canonical JSON number; anything else is a branded impostor. Accessors must be
        // refused before reading their value, just as for ordinary members.
        const member = readMember(object, "text");
        if ("accessor" in member) return unencodable({ kind: "accessor", path: [...path, "text"] });
        const text = member.value;
        if (!isJsonNumber(text)) return nonJson("non-plain-object");
        emit(text as string);
        return false;
      }
      if (Array.isArray(object)) {
        frame = { value: object, keys: undefined, length: object.length, index: 0 };
      } else {
        if (!isPlainObject(object)) return nonJson("non-plain-object");
        const keys = Object.keys(object);
        if (keyOrder != null) keys.sort(keyOrder as (left: string, right: string) => number);
        frame = { value: object, keys, length: keys.length, index: 0 };
      }
    } catch (cause) {
      return unencodable({ kind: "invalid-value", path: [...path], cause });
    }
    emit(frame.keys === undefined ? "[" : "{");
    ancestors.add(object);
    frames.push(frame);
    return true;
  };

  const first = place(value);
  if (typeof first === "object") return { ok: false, failure: first };
  while (frames.length > 0) {
    const frame = frames[frames.length - 1] as Frame;
    if (frame.index === frame.length) {
      emit(frame.keys === undefined ? "]" : "}");
      frames.pop();
      ancestors.delete(frame.value);
      path.pop();
      if (size > maxOutput) break;
      continue;
    }
    const i = frame.index++;
    if (i > 0) emit(",");
    const key = frame.keys === undefined ? i : (frame.keys[i] as string);
    if (typeof key === "string") {
      if (size + key.length + 3 > maxOutput) return { ok: false, failure: outputLimit() };
      emit(`${JSON.stringify(key)}:`);
    }
    let member: ReturnType<typeof readMember> | AzaJsonEncodingIssue;
    try {
      member = readMember(frame.value, key);
      if ("accessor" in member) member = { kind: "accessor", path: [...path, key] };
    } catch (cause) {
      member = { kind: "invalid-value", path: [...path, key], cause };
    }
    if ("kind" in member) {
      const refused = unencodable(member);
      if (refused !== false) return { ok: false, failure: refused };
      if (size > maxOutput) break;
      continue;
    }
    path.push(key);
    const placed = place(member.value);
    if (typeof placed === "object") return { ok: false, failure: placed };
    if (!placed) path.pop();
    if (size > maxOutput) break;
  }
  if (size > maxOutput) {
    return { ok: false, failure: { kind: "limit-reached", resource: "output", limit: maxOutput } };
  }
  const text = out.join("");
  return replaced.length === 0 ? { ok: true, value: text } : { ok: true, value: text, replaced };
}
