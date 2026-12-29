// SPDX-License-Identifier: Apache-2.0

/**
 * Decides, for every node the scanner reaches, whether a `select` path names it, whether a `skip`
 * path removes it, and whether any selector could still match beneath it — so the builder can
 * decline to allocate a subtree BEFORE its first member arrives.
 *
 * Paths are lists of segments rather than a string grammar: a key is a string, an index a number,
 * and the two wildcards are symbols, so a document whose key is literally `*` or `items.name` needs
 * no escaping. Segment matching is exact and typed — the string `"0"` is a key, never index `0`.
 *
 * The matcher is the textbook automaton for glob paths, kept one level per depth: a level holds
 * the (path, segment) pairs still alive at that depth, a descent derives the next level from the
 * current one, and an ascent discards it. Work per node is bounded by the number of selector
 * segments, never by the document. `ANY_DEPTH` is the one segment that stays alive across levels,
 * and a stamp dedupes the states it produces: without one, `[ANY_DEPTH, "a", ANY_DEPTH]` gained a
 * duplicate state on every level below the first `a`.
 */

import type { AzaJsonIndexRange } from "./index-range";
import type { AzaJsonKeyMatch, AzaJsonValueMatch } from "./text-match";

/** Matches exactly one key or index. */
export const ANY: unique symbol = /* @__PURE__ */ Symbol("partial-json-repair.ANY");
/** Matches zero or more keys or indexes. */
export const ANY_DEPTH: unique symbol = /* @__PURE__ */ Symbol("partial-json-repair.ANY_DEPTH");

/**
 * A string is a key, a number an index, `ANY`/`ANY_DEPTH` the wildcards, `keyMatch`/`valueMatch` the
 * text tests and `indexRange` a run of array elements (each imported from its own module, so
 * exact-key selection ships none of them).
 */
export type AzaJsonPathSegment =
  | string
  | number
  | typeof ANY
  | typeof ANY_DEPTH
  | AzaJsonIndexRange
  | AzaJsonKeyMatch
  | AzaJsonValueMatch;
/** One `select` or `skip` entry: the segments from the root down, `[]` being the root itself. */
export type AzaJsonSelectorPath = readonly AzaJsonPathSegment[];

type SelectorFailure = {
  kind: "invalid-options";
  field: "select" | "skip";
  reason: "selector" | "skip-tail";
};

/**
 * Paths with consecutive `ANY_DEPTH` collapsed and any trailing value test moved to `tests`, so the
 * automaton only ever sees steps; and the stride that packs (path, position) into one integer.
 */
export type Compiled = {
  /**
   * What the automaton walks: each path's steps with its value test moved to `tests`. NEVER read
   * this as the caller's paths: without its test, `[ANY_DEPTH, valueMatch(...)]` matches every node.
   */
  readonly steps: readonly AzaJsonSelectorPath[];
  /** The paths as the caller spelled them (normalised, value tests kept): what anything outside the automaton shows, sends or records. */
  readonly spelled: readonly AzaJsonSelectorPath[];
  readonly stride: number;
  /** Per path, its value test; `undefined` when no path has one, so untested selections skip every check. */
  readonly tests: readonly (AzaJsonValueMatch | undefined)[] | undefined;
};

/**
 * Segments made by a factory are recognised by their `kind` and a callable `matches`, never by
 * importing the factory: that would ship its matching to every selecting app (HLD D5).
 */
const made = (segment: unknown, kind: string): boolean =>
  typeof segment === "object" &&
  segment !== null &&
  (segment as { kind?: unknown }).kind === kind &&
  typeof (segment as { matches?: unknown }).matches === "function";

const isKeyMatch = (segment: unknown): segment is AzaJsonKeyMatch => made(segment, "key-match");
const isValueMatch = (segment: unknown): segment is AzaJsonValueMatch =>
  made(segment, "value-match");
const isIndexRange = (segment: unknown): segment is AzaJsonIndexRange =>
  made(segment, "index-range");

/** The text a value test reads: decoded string text, or a JSON scalar's spelling. Containers and other values have none. */
const testText = (v: unknown): string | undefined =>
  typeof v === "string"
    ? v
    : typeof v === "number" || typeof v === "boolean" || v === null
      ? String(v)
      : undefined;

const validSegment = (segment: unknown): segment is AzaJsonPathSegment =>
  typeof segment === "string" ||
  (typeof segment === "number" && Number.isSafeInteger(segment) && segment >= 0) ||
  segment === ANY ||
  segment === ANY_DEPTH ||
  isKeyMatch(segment) ||
  isIndexRange(segment);

/** Whether one non-`ANY_DEPTH` segment names the child `label`. A key match tests keys only, a range indexes only. */
const step = (segment: AzaJsonPathSegment | undefined, label: string | number): boolean =>
  segment === ANY ||
  segment === label ||
  (typeof label === "string"
    ? isKeyMatch(segment) && segment.matches(label)
    : isIndexRange(segment) && segment.matches(label));

/**
 * Validates and normalises one path list. A `skip` path must end in a key: a wildcard or index tail
 * could name an array element, and removing one would shift every later index, which the
 * contract refuses to do silently. `[]` cannot be skipped for the same reason it cannot be a
 * member: it is the root.
 */
export const compileSelectors = (
  field: "select" | "skip",
  paths: unknown,
): Compiled | SelectorFailure => {
  if (!Array.isArray(paths)) return { kind: "invalid-options", field, reason: "selector" };
  const out: AzaJsonSelectorPath[] = [];
  const spelled: AzaJsonSelectorPath[] = [];
  const tests: (AzaJsonValueMatch | undefined)[] = [];
  let tested = false;
  let longest = 0;
  for (const path of paths as unknown[]) {
    if (!Array.isArray(path)) return { kind: "invalid-options", field, reason: "selector" };
    const segments: AzaJsonPathSegment[] = [];
    let test: AzaJsonValueMatch | undefined;
    for (const segment of path as unknown[]) {
      // A value test ends a path: nothing can follow a scalar, and `skip` removes members by key.
      if (test !== undefined) return { kind: "invalid-options", field, reason: "selector" };
      if (isValueMatch(segment)) {
        if (field === "skip") return { kind: "invalid-options", field, reason: "skip-tail" };
        test = segment;
        continue;
      }
      if (!validSegment(segment)) return { kind: "invalid-options", field, reason: "selector" };
      if (segment === ANY_DEPTH && segments[segments.length - 1] === ANY_DEPTH) continue;
      segments.push(segment);
    }
    const tail = segments[segments.length - 1];
    if (field === "skip" && typeof tail !== "string" && !isKeyMatch(tail)) {
      return { kind: "invalid-options", field, reason: "skip-tail" };
    }
    longest = Math.max(longest, segments.length);
    out.push(Object.freeze(segments));
    spelled.push(
      test === undefined ? (out.at(-1) as AzaJsonSelectorPath) : Object.freeze([...segments, test]),
    );
    tests.push(test);
    tested ||= test !== undefined;
  }
  // Positions run 0..length inclusive, and a state may sit one past a trailing wildcard.
  return {
    steps: Object.freeze(out),
    spelled: Object.freeze(spelled),
    stride: longest + 2,
    tests: tested ? tests : undefined,
  };
};

/** Whether the state names the node at its own level: every segment consumed, or only a trailing `ANY_DEPTH` left. */
const terminal = (path: AzaJsonSelectorPath, i: number): boolean =>
  i >= path.length || (i === path.length - 1 && path[i] === ANY_DEPTH);

/** One automaton over one path list, its levels reused across the whole scan. */
type Matcher = {
  dispose(): void;
  descend(depth: number, label: string | number): void;
  /** Path indexes whose state names the node at `depth`, ascending. `undefined` when none. */
  hits(depth: number): readonly number[] | undefined;
  /** Whether any state at `depth` can still consume a further segment. */
  reachable(depth: number): boolean;
};

const matcher = (compiled: Compiled): Matcher => {
  const { steps: paths, stride } = compiled;
  const levels: number[][] = [[]];
  // Singleton membership is immutable and bounded by selector count, not source width. Reuse it
  // without interning arbitrary combinations, whose cache could grow with the input.
  const singletons: (readonly number[] | undefined)[] = [];
  let stamps = new Uint32Array(paths.length * stride);
  let stamp = 0;
  const root = levels[0] as number[];
  for (let s = 0; s < paths.length; s++) root.push(s * stride);
  return {
    dispose(): void {
      levels.length = 0;
      root.length = 0;
      singletons.length = 0;
      stamps = new Uint32Array(0);
    },
    descend(depth, label): void {
      const from = levels[depth] as number[];
      const to = (levels[depth + 1] ??= []);
      to.length = 0;
      stamp++;
      // Marks must fit their storage; clear stale generations before reusing one on long streams.
      if (stamp > 0xffff_ffff) {
        stamps.fill(0);
        stamp = 1;
      }
      const push = (state: number): void => {
        if (stamps[state] === stamp) return;
        stamps[state] = stamp;
        to.push(state);
      };
      for (const state of from) {
        const s = Math.trunc(state / stride);
        const i = state - s * stride;
        const path = paths[s] as AzaJsonSelectorPath;
        if (i >= path.length) continue;
        const segment = path[i];
        if (segment === ANY_DEPTH) {
          push(state); // the wildcard keeps consuming
          // ...or consumes nothing, and the segment after it must name this node.
          if (i + 1 < path.length) {
            const next = path[i + 1];
            if (step(next, label)) push(state + 2);
          }
        } else if (step(segment, label)) push(state + 1);
      }
    },
    hits(depth): readonly number[] | undefined {
      let first = -1;
      let out: number[] | undefined;
      for (const state of levels[depth] as number[]) {
        const s = Math.trunc(state / stride);
        if (!terminal(paths[s] as AzaJsonSelectorPath, state - s * stride)) continue;
        if (first < 0) first = s;
        else (out ??= [first]).push(s);
      }
      if (first < 0) return undefined;
      if (out === undefined) return (singletons[first] ??= Object.freeze([first]));
      out.sort((a, b) => a - b);
      // Frozen like a match's path: this array becomes `selectors` on every record of the match
      // (each view of it and the delivered item), so a write to one would reach the others.
      return Object.freeze(out);
    },
    reachable(depth): boolean {
      for (const state of levels[depth] as number[]) {
        const s = Math.trunc(state / stride);
        if (state - s * stride < (paths[s] as AzaJsonSelectorPath).length) return true;
      }
      return false;
    },
  };
};

/** What the selection says about the node the builder is about to place. */
type Placement = {
  /** Selector indexes naming this node; `undefined` when none does. */
  readonly hits: readonly number[] | undefined;
  /** A `skip` path names it: not built, nothing beneath it matters. */
  readonly skipped: boolean;
  /** No selector can match this node or anything beneath it. */
  readonly dead: boolean;
};

/**
 * The `select` and `skip` automata walked together, one level per depth. `select` absent means
 * everything is wanted except what `skip` removes; `select` present means nothing is wanted except
 * what it names, `skip` still winning where the two overlap.
 */
export class Selection {
  private readonly select: Matcher | undefined;
  private readonly skip: Matcher | undefined;
  /** How many `select` paths there are, for the tally of the ones that never matched. */
  readonly selectors: number;
  private depth = 0;
  private readonly tests: readonly (AzaJsonValueMatch | undefined)[] | undefined;

  constructor(select: Compiled | undefined, skip: Compiled | undefined) {
    this.tests = select?.tests;
    this.select = select === undefined ? undefined : matcher(select);
    this.skip = skip === undefined ? undefined : matcher(skip);
    this.selectors = select?.steps.length ?? 0;
  }

  /** Whether `select` was given at all — the switch between whole values and matches. */
  get selecting(): boolean {
    return this.select !== undefined;
  }

  // Compiled paths are shared configuration; per-scan automaton storage is no longer useful.
  dispose(): void {
    this.select?.dispose();
    this.skip?.dispose();
  }

  /** Steps into the child named `label`; `placement()` then describes that child. */
  descend(label: string | number): void {
    this.select?.descend(this.depth, label);
    this.skip?.descend(this.depth, label);
    this.depth++;
  }

  ascend(): void {
    this.depth--;
  }

  /**
   * `hits` kept only for paths with no value test: for a container, a scalar still growing, or a
   * view of an unfinished string, none of which a tested path may match yet.
   */
  untested(hits: readonly number[] | undefined): readonly number[] | undefined {
    const tests = this.tests;
    if (hits === undefined || tests === undefined) return hits;
    const kept = hits.filter((s) => tests[s] === undefined);
    return kept.length === hits.length ? hits : kept.length === 0 ? undefined : Object.freeze(kept);
  }

  /** `hits` kept for the completed scalar `v`: untested paths, and tested ones whose test it passes. */
  passing(hits: readonly number[] | undefined, v: unknown): readonly number[] | undefined {
    const tests = this.tests;
    if (hits === undefined || tests === undefined) return hits;
    const kept = hits.filter((s) => {
      const test = tests[s];
      if (test === undefined) return true;
      const text = testText(v);
      return text !== undefined && test.matches(text);
    });
    return kept.length === hits.length ? hits : kept.length === 0 ? undefined : Object.freeze(kept);
  }

  placement(): Placement {
    const skipped = this.skip?.hits(this.depth) !== undefined;
    if (skipped || this.select === undefined) return { hits: undefined, skipped, dead: skipped };
    const hits = this.select.hits(this.depth);
    return { hits, skipped: false, dead: hits === undefined && !this.select.reachable(this.depth) };
  }
}
