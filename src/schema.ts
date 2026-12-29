// SPDX-License-Identifier: Apache-2.0

/**
 * Runtime schemas: any JSON Schema draft, OpenAPI or Gemini object, or mix of them compiles into one
 * shape, which projects a partial value, applies the `schema-*` repairs and reports where a value
 * departs from it (docs/API.md "Typed recovery"). The Rust twin is `rust/.../src/schema*`; the two
 * must give the same answer, which the corpus `schema` seeds hold them to.
 *
 * A schema is a map, not a law (root AGENTS.md): it steers recovery and never judges the input.
 * `parse` and `repair` never read it, so the bytes keep one meaning. Only shape keywords are read;
 * value constraints (lengths, ranges, patterns) are ignored on purpose, because a model that breaks
 * them still wrote a value the caller needs. Every dialect's spellings are read together, and what
 * is not understood is listed in `unrecognized` as information, never a refusal.
 *
 * Nothing here runs at import (src/AGENTS.md), so an app that never compiles a schema ships none of it.
 */
import { isExactNumber } from "./exact-number";
import type { AzaJson, AzaJsonSourcePath, AzaJsonSwitchableRepair } from "./types";

/**
 * Something in the schema this package did not understand: an unknown keyword, a `$ref` it cannot
 * resolve (remote or dangling), or a `$ref` loop that reads no input, which is cut. The rest of the
 * schema still applies; this only tells the caller what was ignored.
 */
export type AzaJsonUnrecognizedKeyword = {
  /** The keyword as written (`$ref` for references, `schema` for a node that is no object or boolean). */
  readonly keyword: string;
  /** The JSON Pointer of the schema object holding it. */
  readonly pointer: string;
  /** Its value as written. */
  readonly value: AzaJson;
};

/** What a value did wrong against the shape. Information, never a verdict on the input. */
export type AzaJsonDepartureKind =
  /** A required member is absent. */
  | "missing"
  /** The schema allows nothing here (`false`, or an extra member under `additionalProperties: false`). */
  | "not-allowed"
  | "type"
  | "enum"
  | "const"
  /** No `anyOf` or `oneOf` branch fits. */
  | "no-branch"
  /** More than one `oneOf` branch fits. */
  | "several-branches";

/** One place the value departs from the shape: its value path, never a source position. */
export type AzaJsonDeparture = {
  readonly path: AzaJsonSourcePath;
  readonly kind: AzaJsonDepartureKind;
  /** Which root, as in a report error's `valueIndex`. */
  readonly valueIndex: number;
};

/** The repairs only a projection applies; each is a `recover` switch like any other kind. */
export type AzaJsonSchemaRepairKind = Extract<AzaJsonSwitchableRepair, `schema-${string}`>;

/** One schema-guided repair: which kind, and where in the value it changed something. */
export type AzaJsonFit = {
  readonly kind: AzaJsonSchemaRepairKind;
  readonly path: AzaJsonSourcePath;
  /** The root the value came from: nonzero only for `schema-candidate`, which picked a later root. */
  readonly valueIndex: number;
};

/**
 * The shape a caller declares: a JSON Schema object (any draft, OpenAPI, Gemini, or
 * a mix), or a Standard JSON Schema object (Zod, ArkType, Valibot), read through its input schema so
 * partials show what the model wrote before any transform. Passed as is to `project` and
 * `projectPartial`; nothing is compiled by the caller. Treated as immutable after first use, as the
 * reading of it is cached by object identity.
 */
// An object only: a top-level boolean schema (`true`: no shape, which is `parse`; `false`: nothing
// fits) serves no caller, while nested booleans (`additionalProperties: false`) are still read.
// `object`, not a keyword record: schema types other libraries export (Zod's `toJSONSchema` result,
// `JSONSchema7`) are interfaces, and an interface never assigns to an index signature.
export type AzaJsonSchema = object;

/**
 * A Standard JSON Schema object (Zod 4.2+, ArkType, Valibot through its converter): the part of
 * the standard this package reads. Typed structurally so no schema library is a dependency.
 */
export type AzaJsonStandardJsonSchema = {
  readonly "~standard": {
    readonly jsonSchema: {
      readonly input: (options: { readonly target: "draft-2020-12" }) => Record<string, unknown>;
    };
  };
};

// Type bits, the same values as the Rust twin.
const NULL = 1;
const BOOLEAN = 2;
const OBJECT = 4;
const ARRAY = 8;
export const NUMBER = 16;
export const INTEGER = 32;
export const STRING = 64;

export type Checks = {
  /** Allowed types as a bit set; `undefined` allows every type. */
  types?: number;
  enumeration?: unknown[];
  hasConst: boolean;
  constant?: unknown;
  /**
   * Declared properties in schema order (a `Map` keeps insertion order), which is the order a
   * projection lists them in. A `Map` because every member of a checked object looks its name up
   * here: a list would make one object check O(keys × properties).
   */
  properties: ReadonlyMap<string, number>;
  required: string[];
  /** The schema for undeclared members; `undefined` allows any. */
  additional?: number;
  prefix: number[];
  items?: number;
  allOf: number[];
  anyOf: number[];
  oneOf: number[];
  reference?: number;
  /** `x-atomic`: a partial shows this value only once complete (a URL or id useless half-written). */
  atomic: boolean;
  /** `x-gate`: members that must be complete before a partial shows this object at all. */
  gate: string[];
};

/** `true` accepts anything, `false` nothing; otherwise the keywords read. */
type SchemaNode = boolean | Checks;

/**
 * The rest of the cut path below a value (`path` from `at` on), or `undefined` when the value is not
 * being written. An offset rather than a sliced copy: a walk takes one step per level, and slicing
 * the path at each level would cost O(depth²) on a deeply nested cut.
 */
export type Open = { readonly path: AzaJsonSourcePath; readonly at: number } | undefined;

/** The value a cut path `path` runs into, at its root. */
export const openAt = (path: AzaJsonSourcePath): NonNullable<Open> => ({ path, at: 0 });

/** Whether the cut ends inside this very value, not below it. */
export const atCut = (open: Open): boolean => open !== undefined && open.at === open.path.length;

/** The child's share of the cut path: open only when the cut runs through `step`. */
export const below = (open: Open, step: string | number): Open =>
  open !== undefined && open.at < open.path.length && open.path[open.at] === step
    ? { path: open.path, at: open.at + 1 }
    : undefined;

export const isObject = (value: unknown): value is Record<string, unknown> =>
  typeof value === "object" && value !== null && !Array.isArray(value) && !isExactNumber(value);

const asNumber = (value: unknown): number | undefined =>
  typeof value === "number" ? value : isExactNumber(value) ? Number(value.text) : undefined;

/**
 * JSON Schema's `integer` is a number with no fractional part, whatever its spelling: `1.0` and `1e2`
 * are integers. An exact number is decided from its digits, so a value past a double still is.
 */
const integralExact = (text: string): boolean => {
  let at = text.indexOf("e");
  if (at < 0) at = text.indexOf("E");
  const mantissa = at < 0 ? text : text.slice(0, at);
  const exponent = at < 0 ? 0 : Number(text.slice(at + 1));
  const dot = mantissa.indexOf(".");
  let digits = dot < 0 ? 0 : mantissa.length - dot - 1;
  // Trailing zeros of the fraction are not significant: `1.50` has one fractional digit.
  while (digits > 0 && mantissa.charCodeAt(dot + digits) === 0x30) digits--;
  return exponent >= digits;
};

export const typeBits = (value: unknown): number => {
  if (value === null) return NULL;
  if (typeof value === "boolean") return BOOLEAN;
  if (typeof value === "string") return STRING;
  if (typeof value === "number") {
    return Number.isFinite(value) && Number.isInteger(value) ? NUMBER | INTEGER : NUMBER;
  }
  if (isExactNumber(value)) return integralExact(value.text) ? NUMBER | INTEGER : NUMBER;
  if (Array.isArray(value)) return ARRAY;
  // `undefined` exists only under the JavaScript leniency and is no JSON Schema type.
  if (typeof value === "object") return OBJECT;
  return 0;
};

/**
 * JSON Schema equality, as `enum` and `const` define it: member order is ignored and numbers compare
 * by value (`1` is `1.0`).
 */
const same = (a: unknown, b: unknown): boolean => {
  // Enum and const values nest as deep as the caller's schema, so the pairs still to compare sit on
  // a stack instead of the host's (src/AGENTS.md "No function recurses").
  const pairs: [unknown, unknown][] = [[a, b]];
  for (let pair = pairs.pop(); pair !== undefined; pair = pairs.pop()) {
    const [left, right] = pair;
    const x = asNumber(left);
    const y = asNumber(right);
    if (x !== undefined || y !== undefined) {
      if (x !== y) return false;
    } else if (Array.isArray(left) || Array.isArray(right)) {
      if (!Array.isArray(left) || !Array.isArray(right) || left.length !== right.length)
        return false;
      for (let at = 0; at < left.length; at++) pairs.push([left[at], right[at]]);
    } else if (isObject(left) || isObject(right)) {
      if (!isObject(left) || !isObject(right)) return false;
      const keys = Object.keys(left);
      if (keys.length !== Object.keys(right).length) return false;
      for (const key of keys) {
        if (!Object.hasOwn(right, key)) return false;
        pairs.push([left[key], right[key]]);
      }
    } else if (left !== right) return false;
  }
  return true;
};

/** A string still arriving fits `enum` or `const` while it is a prefix of an allowed string. */
const isPrefixOfAny = (value: unknown, options: readonly unknown[]): boolean =>
  typeof value === "string" &&
  options.some((option) => typeof option === "string" && option.startsWith(value));

/** A keyword or type name as people and models misspell it: case, `$`, `_` and `-` do not matter. */
const normal = (name: string): string => strip(name, "$_-");

/** `text` lowercased without the characters in `drop`. */
export const strip = (text: string, drop: string): string => {
  let out = "";
  for (const c of text) if (!drop.includes(c)) out += c;
  return out.toLowerCase();
};

/**
 * The shape keyword a spelling means, or `""` when it names none. Aliases are the short forms people
 * write by hand; one that could mean two keywords is not an alias.
 */
const canonical = (keyword: string): string => {
  switch (normal(keyword)) {
    case "type":
    case "types":
      return "type";
    case "nullable":
      return "nullable";
    case "properties":
    case "props":
    case "property":
      return "properties";
    case "required":
      return "required";
    case "additionalproperties":
    case "additionalprops":
      return "additionalProperties";
    case "items":
    case "item":
      return "items";
    case "additionalitems":
      return "additionalItems";
    case "prefixitems":
      return "prefixItems";
    case "enum":
    case "enums":
      return "enum";
    case "const":
      return "const";
    case "allof":
      return "allOf";
    case "anyof":
      return "anyOf";
    case "oneof":
      return "oneOf";
    case "ref":
      return "$ref";
    case "defs":
    case "def":
    case "definitions":
    case "definition":
      return "$defs";
    // Streaming display hints (no JSON Schema keyword covers them); `x-` marks a vendor extension.
    case "xatomic":
    case "atomic":
      return "x-atomic";
    case "xgate":
    case "gate":
      return "x-gate";
    default:
      return "";
  }
};

/**
 * Keywords recognized and deliberately not applied: annotations, which describe, and value
 * constraints, which would judge the input. Listing them keeps them out of `unrecognized`, which is
 * for what this package did not understand. Normalized, so every spelling of one matches.
 */
const IGNORED = /* @__PURE__ */ ((names: string[]) => new Set(names.map((name) => normal(name))))([
  // Annotations, any draft or vendor.
  "title",
  "description",
  "examples",
  "example",
  "default",
  "$comment",
  "format",
  "$schema",
  "$id",
  "id",
  "$anchor",
  "$dynamicAnchor",
  "$vocabulary",
  "deprecated",
  "readOnly",
  "writeOnly",
  "contentMediaType",
  "contentEncoding",
  "contentSchema",
  "propertyOrdering",
  "discriminator",
  "xml",
  "externalDocs",
  "strict",
  // Value constraints.
  "minimum",
  "maximum",
  "exclusiveMinimum",
  "exclusiveMaximum",
  "multipleOf",
  "minLength",
  "maxLength",
  "pattern",
  "minItems",
  "maxItems",
  "uniqueItems",
  "contains",
  "minContains",
  "maxContains",
  "minProperties",
  "maxProperties",
  "propertyNames",
  "patternProperties",
  "dependentRequired",
  "dependentSchemas",
  "dependencies",
  "not",
  "if",
  "then",
  "else",
  "unevaluatedProperties",
  "unevaluatedItems",
  // Short value-constraint spellings.
  "min",
  "max",
  "minlen",
  "maxlen",
  "minprops",
  "maxprops",
  "minsize",
  "maxsize",
  "regex",
]);

const TYPE_NAMES: Readonly<Record<string, number>> = /* @__PURE__ */ Object.freeze({
  null: NULL,
  none: NULL,
  nil: NULL,
  boolean: BOOLEAN,
  bool: BOOLEAN,
  object: OBJECT,
  dict: OBJECT,
  map: OBJECT,
  record: OBJECT,
  array: ARRAY,
  list: ARRAY,
  number: NUMBER,
  float: NUMBER,
  double: NUMBER,
  decimal: NUMBER,
  integer: INTEGER,
  int: INTEGER,
  long: INTEGER,
  string: STRING,
  str: STRING,
  text: STRING,
});

/** `type` as one name or a list, read case-insensitively so OpenAPI's `STRING` is `string`. */
const typeSet = (value: unknown): number | undefined => {
  const one = (name: unknown): number | undefined =>
    typeof name === "string" && Object.hasOwn(TYPE_NAMES, normal(name))
      ? TYPE_NAMES[normal(name)]
      : undefined;
  if (!Array.isArray(value)) return one(value);
  if (value.length === 0) return undefined;
  let set = 0;
  for (const name of value) {
    const bit = one(name);
    if (bit === undefined) return undefined;
    set |= bit;
  }
  return set;
};

const names = (value: unknown): string[] | undefined =>
  Array.isArray(value) && value.every((name) => typeof name === "string")
    ? value.slice()
    : undefined;

const escapePointer = (key: string): string => key.replaceAll("~", "~0").replaceAll("/", "~1");

const decodeFragment = (text: string): string | undefined => {
  try {
    return decodeURIComponent(text);
  } catch {
    return undefined;
  }
};

/** Compiles `schema`, resolves its references, and cuts loops that read no input. */
const build = (schema: unknown) => {
  const nodes: SchemaNode[] = [];
  // Where each node sits: its parent node and the pointer step from there (`/properties/a`). A full
  // JSON Pointer is O(depth) long, so building and hashing one per node made reading O(depth²) on a
  // deep schema. Steps are short; a full pointer is built only for an entry that is reported.
  const steps: [parent: number, step: string][] = [];
  /** `${parent}${step}` → node, for `$ref` resolution (`resolve`). */
  const children = new Map<string, number>();
  const pointerOf = (at: number): string => {
    const parts: string[] = [];
    // The root (index 0, parent -1) has the empty step, so the walk stops there.
    for (let step = steps[at]; step !== undefined; step = steps[step[0]]) parts.push(step[1]);
    return parts.reverse().join("");
  };
  const refs: [node: number, target: string][] = [];
  const unrecognized: AzaJsonUnrecognizedKeyword[] = [];
  const building = new Set<object>();
  const note = (keyword: string, at: number, value: unknown): void => {
    unrecognized.push({ keyword, pointer: pointerOf(at), value });
  };

  const list = (schemas: readonly unknown[], parent: number, step: string): number[] =>
    schemas.map((item, index) => node(item, parent, `${step}/${index}`));

  /** An object of named schemas (`properties`, `$defs`), compiled in order; `undefined` if no object. */
  const members = (value: unknown, parent: number, step: string): [string, number][] | undefined =>
    isObject(value)
      ? Object.keys(value).map((name) => [
          name,
          node(value[name], parent, `${step}/${escapePointer(name)}`),
        ])
      : undefined;

  /**
   * The node a JSON Pointer names, walking steps from the root. A step is one segment
   * (`/items`, `/additionalProperties`) or two (`/properties/a`, `/allOf/0`); the two never collide,
   * since a one-segment keyword such as `properties` is no node of its own. Undefined when the
   * pointer names no schema location.
   */
  const resolve = (pointer: string): number | undefined => {
    if (pointer === "") return 0;
    if (!pointer.startsWith("/")) return undefined;
    const segments = pointer.slice(1).split("/");
    let at = 0;
    for (let index = 0; index < segments.length;) {
      const one = children.get(`${at}/${segments[index]}`);
      if (one !== undefined) {
        at = one;
        index += 1;
        continue;
      }
      const two =
        index + 1 < segments.length
          ? children.get(`${at}/${segments[index]}/${segments[index + 1]}`)
          : undefined;
      if (two === undefined) return undefined;
      at = two;
      index += 2;
    }
    return at;
  };

  // Pending work, drained by the loop after `node(schema, -1, "")`. A schema can nest as deep as the
  // caller likes, so reading must never recurse (each level would cost a host stack frame and deep
  // schemas would throw `RangeError`). `node` only reserves an index and queues its body; popping
  // from the end visits children before later siblings, the same depth-first order recursion had.
  // An `exit` entry sits below a node's children, so `building` holds exactly the ancestor path.
  // Fill order is free: indices are internal and the order of `unrecognized` entries is unspecified,
  // so children are filled last-reserved first, with no reordering.
  const work: ({ value: Record<string, unknown>; at: number } | { exit: object })[] = [];

  /** Reserves the index for one schema location and queues its keywords for `fill`. */
  function node(value: unknown, parent: number, step: string): number {
    const at = nodes.length;
    steps.push([parent, step]);
    children.set(`${parent}${step}`, at);
    if (typeof value === "boolean") {
      nodes.push(value);
      return at;
    }
    if (!isObject(value)) {
      nodes.push(true);
      note("schema", at, value);
      return at;
    }
    // Reserved before the children, so the index a `$ref` resolves to is this node's.
    nodes.push(true);
    // A JS object can contain itself, which JSON cannot spell; reading it again would never end.
    // `$ref` is how a schema recurses, so the inner occurrence accepts anything and is listed.
    if (building.has(value)) {
      note("schema", at, "object that contains itself");
      return at;
    }
    work.push({ value, at });
    return at;
  }

  /**
   * Compiles one schema location, reading only shape keywords. What it does not understand becomes an
   * unrecognized entry and is otherwise skipped, so reading never fails. Child locations get their
   * index now and their own `fill` later, from the work list.
   */
  function fill(value: Record<string, unknown>, at: number): void {
    building.add(value);
    work.push({ exit: value });
    const checks: Checks = {
      hasConst: false,
      properties: new Map(),
      required: [],
      prefix: [],
      allOf: [],
      anyOf: [],
      oneOf: [],
      atomic: false,
      gate: [],
    };
    let nullable = false;
    let additionalItems: number | undefined;
    for (const keyword of Object.keys(value)) {
      const child = value[keyword];
      const here = `/${escapePointer(keyword)}`;
      const name = canonical(keyword);
      // `false` lists the keyword as unrecognized: information for the caller, never a refusal.
      let read = true;
      switch (name) {
        case "type": {
          const set = typeSet(child);
          if (set === undefined) read = false;
          else checks.types = set;
          break;
        }
        case "nullable":
          if (typeof child === "boolean") nullable = child;
          else read = false;
          break;
        case "properties": {
          const found = members(child, at, here);
          if (found === undefined) read = false;
          else checks.properties = new Map(found);
          break;
        }
        case "required": {
          const found = names(child);
          if (found === undefined) read = false;
          else checks.required = found;
          break;
        }
        case "additionalProperties":
          checks.additional = node(child, at, here);
          break;
        case "items":
          // Draft-07 tuple form, the same meaning as 2020-12 `prefixItems`.
          if (Array.isArray(child)) checks.prefix = list(child, at, here);
          else checks.items = node(child, at, here);
          break;
        case "additionalItems":
          additionalItems = node(child, at, here);
          break;
        case "prefixItems":
          if (Array.isArray(child)) checks.prefix = list(child, at, here);
          else read = false;
          break;
        case "enum":
          if (Array.isArray(child)) checks.enumeration = child.slice();
          else read = false;
          break;
        case "const":
          checks.hasConst = true;
          checks.constant = child;
          break;
        case "allOf":
        case "anyOf":
        case "oneOf":
          if (Array.isArray(child) && child.length > 0) checks[name] = list(child, at, here);
          else read = false;
          break;
        case "$ref":
          if (typeof child === "string") refs.push([at, child]);
          else read = false;
          break;
        case "$defs":
          read = members(child, at, here) !== undefined;
          break;
        case "x-atomic":
          if (typeof child === "boolean") checks.atomic = child;
          else read = false;
          break;
        case "x-gate": {
          const found = names(child);
          if (found === undefined) read = false;
          else checks.gate = found;
          break;
        }
        default:
          read = IGNORED.has(normal(keyword)) || keyword.startsWith("x-");
      }
      if (!read) note(keyword, at, child);
    }
    // Draft-07 `additionalItems` means something only after a tuple-form `items`, whatever the key
    // order; beside a schema-form `items` the specification ignores it.
    if (checks.prefix.length > 0 && checks.items === undefined && additionalItems !== undefined) {
      checks.items = additionalItems;
    }
    if (nullable && checks.types !== undefined) checks.types |= NULL;
    nodes[at] = checks;
  }

  node(schema, -1, "");
  for (let task = work.pop(); task !== undefined; task = work.pop()) {
    if ("exit" in task) building.delete(task.exit);
    else fill(task.value, task.at);
  }
  for (const [at, target] of refs) {
    // A fragment-only URI holding a JSON Pointer; anything else is remote or dangling.
    const fragment = target.startsWith("#") ? decodeFragment(target.slice(1)) : undefined;
    const resolved = fragment === undefined ? undefined : resolve(fragment);
    const checks = nodes[at];
    if (resolved !== undefined && typeof checks === "object") checks.reference = resolved;
    else if (resolved === undefined) note("$ref", at, target);
  }
  cutLoops(nodes, pointerOf, unrecognized);
  return { nodes, unrecognized };
};

/** Edges that read no input: applying the target judges the same value again. */
const sameValueEdges = (checks: Checks): number => {
  return (
    (checks.reference === undefined ? 0 : 1) +
    checks.allOf.length +
    checks.anyOf.length +
    checks.oneOf.length
  );
};
const edgeAt = (checks: Checks, at: number): [list: number[] | undefined, index: number] => {
  let rest = at;
  if (checks.reference !== undefined) {
    if (rest === 0) return [undefined, 0];
    rest -= 1;
  }
  for (const list of [checks.allOf, checks.anyOf, checks.oneOf]) {
    if (rest < list.length) return [list, rest];
    rest -= list.length;
  }
  throw new RangeError("edge index past the node's edges");
};

/**
 * A loop through edges that read no input (`{"$ref":"#"}`) would recurse forever. Each such loop is
 * cut at its closing edge, which then points at an accept-anything node and is listed as
 * unrecognized: the rest of the schema still applies. An explicit stack keeps a long chain of
 * references from exhausting the call stack.
 */
const cutLoops = (
  nodes: SchemaNode[],
  pointerOf: (node: number) => string,
  unrecognized: AzaJsonUnrecognizedKeyword[],
): void => {
  const accept = nodes.length;
  nodes.push(true);
  // 0 unvisited, 1 on the current path, 2 finished.
  const colour = new Uint8Array(nodes.length);
  for (let start = 0; start < accept; start++) {
    if (colour[start] !== 0) continue;
    const stack: [node: number, next: number][] = [[start, 0]];
    colour[start] = 1;
    for (let top = stack.at(-1); top !== undefined; top = stack.at(-1)) {
      const checks = nodes[top[0]];
      if (typeof checks !== "object" || top[1] >= sameValueEdges(checks)) {
        colour[top[0]] = 2;
        stack.pop();
        continue;
      }
      const [list, index] = edgeAt(checks, top[1]);
      top[1] += 1;
      const target = list === undefined ? checks.reference : list[index];
      if (target === undefined) continue;
      if (colour[target] === 1) {
        unrecognized.push({
          keyword: "$ref",
          pointer: pointerOf(top[0]),
          value: "loop that reads no input",
        });
        if (list === undefined) checks.reference = accept;
        else list[index] = accept;
      } else if (colour[target] === 0) {
        colour[target] = 1;
        stack.push([target, 0]);
      }
    }
  }
};

const isStandard = (source: unknown): source is AzaJsonStandardJsonSchema => {
  if (typeof source !== "object" || source === null || !Object.hasOwn(source, "~standard")) {
    return false;
  }
  const standard = (source as Record<string, unknown>)["~standard"];
  if (typeof standard !== "object" || standard === null) return false;
  const jsonSchema = (standard as Record<string, unknown>)["jsonSchema"];
  return (
    typeof jsonSchema === "object" &&
    jsonSchema !== null &&
    typeof (jsonSchema as Record<string, unknown>)["input"] === "function"
  );
};

/** A schema as read once: its nodes, and what it held that was not understood. */
export type Compiled = {
  readonly nodes: readonly SchemaNode[];
  readonly unrecognized: readonly AzaJsonUnrecognizedKeyword[];
};

// Each configured parser's readings, by schema object, in a side table keyed by the parser: entries
// die with the parser, free calls (no parser) keep nothing, and reading the parser's own private state
// instead would ship the whole configuration class to an app that only renders partials (HLD D5).
// Created on first projection with a parser, never at import.
let byParser: WeakMap<object, WeakMap<object, Compiled>> | undefined;

/** `parser`'s schema readings, created on first use; none without a parser. */
export const readingsOf = (parser: object | null | undefined) => {
  if (parser == null) return undefined;
  byParser ??= new WeakMap();
  let readings = byParser.get(parser);
  if (readings === undefined) byParser.set(parser, (readings = new WeakMap()));
  return readings;
};

/**
 * The reading of a caller's schema: dialect spellings folded, `$ref`s resolved, loops that read no
 * input cut. Callers pass the schema itself to every verb and never compile anything. A configured
 * parser passes its `readings`, keyed by schema object, so a renderer projecting every chunk reads the
 * schema once; a free call passes none and reads it per call, so no module keeps state. A Standard
 * JSON Schema is read through its INPUT schema, so partials show what the model wrote before any
 * transform; a converter that throws is the caller's error and propagates.
 */
export const readSchema = (
  schema: AzaJsonSchema,
  readings?: WeakMap<object, Compiled>,
): Compiled => {
  const known = readings?.get(schema);
  if (known !== undefined) return known;
  const compiled = build(
    isStandard(schema) ? schema["~standard"].jsonSchema.input({ target: "draft-2020-12" }) : schema,
  );
  readings?.set(schema, compiled);
  return compiled;
};

/**
 * The shape walk every schema verb needs: departures, and the members a value reads at a node (which
 * union branch applies). One factory because every consumer uses all of it; the partial walk
 * (`schema-partial.ts`) and the repairs (`schema-fit.ts`) are separate modules on top of it.
 */
export const walkOf = ({ nodes }: Compiled, forgive?: Forgive) => {
  const checksAt = (node: number): Checks | undefined => {
    const found = nodes[node];
    return typeof found === "object" ? found : undefined;
  };

  /**
   * Collects where `value` departs from the shape at `node`. `open` is the rest of the cut path when
   * `value` is still being written: an open value is judged by whether it can still fit, so a missing
   * member may yet arrive and the string at the cut may yet become an `enum` member it prefixes. Only
   * values on the cut path are relaxed, so a closed `"ci"` never passes for `"circle"`.
   */
  // Values and schemas nest as deep as the caller likes, and a union test checks a whole subtree, so
  // nothing here recurses: one task stack drives both (a host stack frame per level would throw
  // `RangeError`). A branch verdict is cached per (branch, value object). A value object has one
  // position in its tree, so its cut state is fixed and the key needs no `open`. Without the cache,
  // `members` re-tested a union at every level of a walk, re-checking the subtree below each time:
  // O(depth²) on nested unions. Paths are linked so a step costs O(1); one is built only for an issue.
  type Path = { readonly up: Path; readonly key: string | number } | undefined;
  const pathOf = (path: Path): (string | number)[] => {
    const out: (string | number)[] = [];
    for (let at = path; at !== undefined; at = at.up) out.push(at.key);
    return out.reverse();
  };
  type Visit = {
    readonly node: number;
    readonly value: unknown;
    readonly path: Path;
    readonly open: Open;
    readonly sink: AzaJsonDeparture[];
  };
  /** The union test of one node, after its other checks: `anyOf`, then `oneOf`, a branch at a time. */
  type Union = Omit<Visit, "node"> & {
    readonly found: Checks;
    one: boolean;
    next: number;
    fit: number;
    /** Issues of the branch being tried; `undefined` between trials. */
    trial?: AzaJsonDeparture[] | undefined;
  };
  type Task = Visit | Union;
  const verdicts = new Map<number, WeakMap<object, boolean>>();
  const known = (branch: number, value: unknown): boolean | undefined =>
    typeof value === "object" && value !== null ? verdicts.get(branch)?.get(value) : undefined;
  const learn = (branch: number, value: unknown, fit: boolean): void => {
    if (typeof value !== "object" || value === null) return;
    let byValue = verdicts.get(branch);
    if (byValue === undefined) verdicts.set(branch, (byValue = new WeakMap()));
    byValue.set(value, fit);
  };

  /**
   * Collects where `value` departs from the shape at `node`. `open` is the rest of the cut path when
   * `value` is still being written: an open value is judged by whether it can still fit, so a missing
   * member may yet arrive and the string at the cut may yet become an `enum` member it prefixes. Only
   * values on the cut path are relaxed, so a closed `"ci"` never passes for `"circle"`. Checks that
   * look below this node are queued on `stack` in the order they report.
   */
  const visit = ({ node, value, path, open, sink }: Visit, stack: Task[]): void => {
    const found = nodes[node];
    if (found === true || found === undefined) return;
    const push = (kind: AzaJsonDepartureKind, at: Path = path): void => {
      sink.push({ path: pathOf(at), kind, valueIndex: 0 });
    };
    if (found === false) {
      push("not-allowed");
      return;
    }
    if (found.types !== undefined && (typeBits(value) & found.types) === 0) {
      // A wrong type makes every other keyword here meaningless, so it is the one departure, unless
      // the cast would turn this string into the number wanted.
      if (!(forgive !== undefined && typeof value === "string" && forgive.casts(found, value)))
        push("type");
      return;
    }
    const cut = atCut(open);
    // A number the input ends inside may still gain digits, so nothing but its type is known.
    if (cut && !(typeof value === "string" || typeof value === "object")) return;
    if (cut && (value === null || isExactNumber(value))) return;
    if (
      found.enumeration !== undefined &&
      !found.enumeration.some((option) => same(option, value)) &&
      !(cut && isPrefixOfAny(value, found.enumeration))
    ) {
      push("enum");
    }
    if (
      found.hasConst &&
      !same(found.constant, value) &&
      !(cut && isPrefixOfAny(value, [found.constant]))
    ) {
      push("const");
    }
    const later: Task[] = [];
    if (Array.isArray(value)) {
      value.forEach((item, at) => {
        const child = found.prefix[at] ?? found.items;
        if (child === undefined) return;
        later.push({
          node: child,
          value: item,
          path: { up: path, key: at },
          open: below(open, at),
          sink,
        });
      });
    } else if (isObject(value)) {
      // Keys the alias repair would rename, so the field they fill is present, not missing.
      let renamed: Map<string, string> | undefined;
      if (forgive !== undefined) {
        // A set: a name both declared and required is one candidate, never an ambiguous pair.
        const unspelled = [...new Set([...found.properties.keys(), ...found.required])].filter(
          (name) => !Object.hasOwn(value, name),
        );
        for (const key of Object.keys(value)) {
          if (found.properties.has(key) || found.required.includes(key)) continue;
          const to = forgive.renames(key, unspelled);
          if (to !== undefined) (renamed ??= new Map()).set(key, to);
        }
      }
      const filled = renamed === undefined ? undefined : new Set(renamed.values());
      if (open === undefined) {
        for (const key of found.required) {
          if (!Object.hasOwn(value, key) && filled?.has(key) !== true)
            push("missing", { up: path, key });
        }
      }
      for (const key of Object.keys(value)) {
        const name = renamed?.get(key) ?? key;
        const child = found.properties.get(name) ?? found.additional;
        if (child === undefined) continue;
        if (
          forgive?.drops === true &&
          name === key &&
          !found.properties.has(key) &&
          nodes[child] === false
        )
          continue;
        later.push({
          node: child,
          value: value[key],
          path: { up: path, key },
          open: below(open, key),
          sink,
        });
      }
    }
    if (found.reference !== undefined)
      later.push({ node: found.reference, value, path, open, sink });
    for (const branch of found.allOf) later.push({ node: branch, value, path, open, sink });
    if (found.anyOf.length > 0 || found.oneOf.length > 0) {
      later.push({
        found,
        value,
        path,
        open,
        sink,
        one: found.anyOf.length === 0,
        next: 0,
        fit: 0,
      });
    }
    // Reversed onto the stack, so the first queued check runs (and reports) first.
    later.reverse();
    for (const task of later) stack.push(task);
  };

  /** Advances a union test by cached verdicts until it needs a branch tried, or is decided. */
  const decide = (union: Union, stack: Task[]): void => {
    for (;;) {
      const branches = union.one ? union.found.oneOf : union.found.anyOf;
      if (!union.one && (union.fit > 0 || union.next === branches.length)) {
        if (union.fit === 0)
          union.sink.push({ path: pathOf(union.path), kind: "no-branch", valueIndex: 0 });
        union.one = true;
        union.next = 0;
        union.fit = 0;
        continue;
      }
      if (union.one && (union.fit === 2 || union.next === branches.length)) {
        // While a value arrives, several branches may still fit; only the end decides.
        const kind =
          branches.length === 0
            ? undefined
            : union.fit === 0
              ? "no-branch"
              : union.fit > 1 && union.open === undefined
                ? "several-branches"
                : undefined;
        if (kind !== undefined) union.sink.push({ path: pathOf(union.path), kind, valueIndex: 0 });
        return;
      }
      // In range: the checks above return once `next` reaches the end.
      const branch = branches[union.next];
      if (branch === undefined) return;
      let fit: boolean | undefined;
      if (union.trial === undefined) fit = known(branch, union.value);
      else {
        fit = union.trial.length === 0;
        learn(branch, union.value, fit);
        union.trial = undefined;
      }
      if (fit === undefined) {
        union.trial = [];
        const { value, open } = union;
        stack.push(union, { node: branch, value, path: undefined, open, sink: union.trial });
        return;
      }
      union.next++;
      if (fit) union.fit++;
    }
  };

  const run = (task: Visit): void => {
    const stack: Task[] = [task];
    for (let top = stack.pop(); top !== undefined; top = stack.pop()) {
      if ("found" in top) decide(top, stack);
      else visit(top, stack);
    }
  };
  const check = (node: number, value: unknown, open: Open, issues: AzaJsonDeparture[]): void => {
    run({ node, value, path: undefined, open, sink: issues });
  };
  const fits = (branch: number, value: unknown, open: Open): boolean => {
    const cached = known(branch, value);
    if (cached !== undefined) return cached;
    const found: AzaJsonDeparture[] = [];
    run({ node: branch, value, path: undefined, open, sink: found });
    learn(branch, value, found.length === 0);
    return found.length === 0;
  };
  const firstFitting = (branches: readonly number[], value: unknown, open: Open) =>
    branches.find((branch) => fits(branch, value, open));

  /**
   * The nodes that apply to `value` at `node`: itself, what `$ref` and `allOf` add, and for
   * `anyOf`/`oneOf` the first branch the value can still fit. Finite because compile cuts loops.
   */
  const members = (node: number, value: unknown, open: Open): number[] => {
    const out: number[] = [];
    const pending = [node];
    for (let at = pending.pop(); at !== undefined; at = pending.pop()) {
      if (out.includes(at)) continue;
      out.push(at);
      const found = checksAt(at);
      if (found === undefined) continue;
      if (found.reference !== undefined) pending.push(found.reference);
      // Reversed, so the stack applies `allOf` branches in declaration order, as the Rust twin does.
      for (let index = found.allOf.length - 1; index >= 0; index--) {
        const branch = found.allOf[index];
        if (branch !== undefined) pending.push(branch);
      }
      for (const branches of [found.anyOf, found.oneOf]) {
        const first = firstFitting(branches, value, open);
        if (first !== undefined) pending.push(first);
      }
    }
    return out;
  };
  const itemOf = (list: readonly number[], at: number): number | undefined => {
    for (const member of list) {
      const found = checksAt(member);
      if (found !== undefined) {
        const child = found.prefix[at] ?? found.items;
        if (child !== undefined) return child;
      }
    }
    return undefined;
  };
  const additionalOf = (list: readonly number[]): number | undefined => {
    for (const member of list) {
      const found = checksAt(member)?.additional;
      if (found !== undefined) return found;
    }
    return undefined;
  };

  return { checksAt, check, members, itemOf, additionalOf };
};

/**
 * What the switched-on `schema-*` repairs would fix, so `project` chooses a union branch by what the
 * value fits AFTER them: `{"n":"5"}` takes the branch wanting a number at `n`, which the cast then
 * fills. Choosing by strict fit picked no branch there, so nothing was fitted, and a schema that
 * steers recovery must not judge the input first. `schema-fit.ts` builds it from the same `cast` and
 * `aliasOf` the repairs use, so the choice and the repair cannot disagree; partials pass none.
 */
export type Forgive = {
  /** Whether a string at a node that refuses strings is a number the cast would accept. */
  readonly casts: (found: Checks, text: string) => boolean;
  /** The declared, not yet spelled field an undeclared key renames to. */
  readonly renames: (key: string, open: readonly string[]) => string | undefined;
  /** Whether an undeclared member of a closed object is dropped rather than a departure. */
  readonly drops: boolean;
};

/** Whether the schema at `node` is `false`, which allows nothing (a closed `additionalProperties`). */
export const forbidsAll = ({ nodes }: Compiled, node: number): boolean => nodes[node] === false;

/** Every place `value` departs from the shape, as information; empty when it fits. */
export const departuresOf = (schema: Compiled, value: AzaJson): AzaJsonDeparture[] => {
  const issues: AzaJsonDeparture[] = [];
  walkOf(schema).check(0, value, undefined, issues);
  return issues;
};
