// SPDX-License-Identifier: Apache-2.0
/**
 * Filtering, value picks and pivots for every explorer tab, with no DOM: the page inlines this
 * module (bundled by `inspection.ts`) and `test/facets.test.ts` runs the same functions headless.
 *
 * Why one module: each tab used to carry its own filter (a status menu here, per-axis menus on
 * Throughput), so a capability added to one tab never reached the others. A tab now only declares
 * its axes and each row's values on them; selection, counts, picks and the matrix come from here.
 *
 * The URL carries the selection: `library=yyjson` keeps only that value (repeat to keep several),
 * `-library=yyjson` hides it. A row may hold several values on one axis (a setting changed by
 * several presets): it passes an include when any value is kept and fails an exclude when any
 * value is hidden.
 */

/** A row's value on one axis: one label, or several for a multi-valued axis. */
export type Value = string | readonly string[];

/** Kept (`axis`) and hidden (`-axis`) value sets; an absent or empty set constrains nothing. */
export type Selection<A extends string = string> = Partial<
  Record<A | `-${A}`, ReadonlySet<string>>
>;

const list = (value: Value | undefined): readonly string[] =>
  value === undefined ? [] : typeof value === "string" ? [value] : value;

/** The selection the URL carries for `axes`; parameters of other axes are ignored. */
export function selectionOf<A extends string>(
  params: URLSearchParams,
  axes: readonly A[],
): Selection<A> {
  const selection: Selection<A> = {};
  for (const axis of axes)
    for (const key of [axis, `-${axis}`] as const) {
      const values = params.getAll(key);
      if (values.length > 0) selection[key] = new Set(values);
    }
  return selection;
}

/** Whether `values` pass every axis of `selection`, ignoring `except` (an axis the view fixes). */
export function matches<A extends string>(
  values: Readonly<Partial<Record<A, Value>>>,
  selection: Selection<A>,
  axes: readonly A[],
  except?: A,
): boolean {
  for (const axis of axes) {
    if (axis === except) continue;
    const kept = selection[axis];
    const hidden = selection[`-${axis}`];
    const own = list(values[axis]);
    if (kept !== undefined && kept.size > 0 && !own.some((v) => kept.has(v))) return false;
    if (hidden !== undefined && hidden.size > 0 && own.some((v) => hidden.has(v))) return false;
  }
  return true;
}

const names = new Intl.Collator("en", { numeric: true, sensitivity: "base" });
/**
 * A field's typed order, from the producer that defines its values: each value's position, or
 * undefined for a value it does not rank. Names alone misorder values whose order is a quantity
 * spelled in several units: `stream-1m` sorted before `stream-4k` and `stream-34k`, so the largest
 * stream led every menu and matrix and a reader scanning by size read the columns backwards.
 */
export type Rank = (value: string) => number | undefined;
/** Ranked values in their rank, then unranked ones by name: one comparator for menus, matrices and sorts. */
export const byRank =
  (rank?: Rank) =>
  (a: string, b: string): number => {
    const x = rank?.(a);
    const y = rank?.(b);
    if (x !== undefined && y !== undefined && x !== y) return x - y;
    if ((x === undefined) !== (y === undefined)) return x === undefined ? 1 : -1;
    return names.compare(a, b);
  };

/** How a value stands in the selection: kept, hidden, or neither. */
export type State = "in" | "out" | "";

/**
 * Values of `axis` among rows passing every OTHER axis, with counts, in natural order. A value the
 * other filters exclude would select nothing, so it is not offered; values kept or hidden on this
 * axis stay listed (with their state) so they can be cleared.
 */
export function facet<A extends string>(
  rows: readonly Readonly<Partial<Record<A, Value>>>[],
  selection: Selection<A>,
  axes: readonly A[],
  axis: A,
  rank?: Rank,
): [value: string, count: number, state: State][] {
  const counts = new Map<string, number>();
  for (const value of [...(selection[axis] ?? []), ...(selection[`-${axis}`] ?? [])])
    counts.set(value, 0);
  for (const row of rows) {
    if (!matches(row, selection, axes, axis)) continue;
    for (const value of new Set(list(row[axis]))) counts.set(value, (counts.get(value) ?? 0) + 1);
  }
  const order = byRank(rank);
  return [...counts]
    .toSorted(([a], [b]) => order(a, b))
    .map(([value, count]) => [
      value,
      count,
      selection[axis]?.has(value) === true
        ? "in"
        : selection[`-${axis}`]?.has(value) === true
          ? "out"
          : "",
    ]);
}

/**
 * What a click on a value does. `only`: keep just this value (again: clear the axis). `add`: toggle
 * it among the kept values. `hide`: toggle hiding it. `clear`: drop it from both sets. Each mode
 * removes the value from the opposite set, so one value is never both kept and hidden.
 */
export type Pick = "only" | "add" | "hide" | "clear";

/** `params` with `value` on `axis` picked by `mode`; every other parameter is left untouched. */
export function pick(
  params: URLSearchParams,
  axis: string,
  value: string,
  mode: Pick,
): URLSearchParams {
  const next = new URLSearchParams(params);
  const kept = next.getAll(axis);
  const hidden = next.getAll(`-${axis}`);
  const set = (key: string, values: readonly string[]) => {
    next.delete(key);
    for (const v of values) next.append(key, v);
  };
  const without = (values: readonly string[]) => values.filter((v) => v !== value);
  if (mode === "only") set(axis, kept.length === 1 && kept[0] === value ? [] : [value]);
  else if (mode === "add") set(axis, kept.includes(value) ? without(kept) : [...kept, value]);
  else set(axis, without(kept));
  set(
    `-${axis}`,
    mode === "hide" && !hidden.includes(value) ? [...hidden, value] : without(hidden),
  );
  return next;
}

/** How a matrix cell folds the measures of the rows it holds. */
export const AGGREGATES = ["best", "median", "worst", "sum", "count"] as const;
export type Aggregate = (typeof AGGREGATES)[number];

/** A pivot of rows by two axes: labels in natural order, and the folded measure per cell. */
export type Matrix = {
  readonly rows: readonly string[];
  readonly columns: readonly string[];
  /**
   * Keyed `row + "\0" + column`; a missing key means no row has both values. `from` is the index
   * (into the rows given to `pivot`) of the row whose figure a best or worst cell shows: that
   * figure is one row's, not a fold of several, so a view can name whose it is and on what terms
   * (a Throughput "best" may be a pre-padded reader beside bare ones).
   */
  readonly cells: ReadonlyMap<
    string,
    { readonly value: number; readonly count: number; readonly from?: number }
  >;
  /**
   * Labels whose rows hold no measure at all: kept out of `rows` and `columns`, where they would
   * be an empty line each, and returned so a view can still name them.
   */
  readonly unmeasured: readonly string[];
  /**
   * Why a cell of `rows` × `columns` holds no figure, keyed like `cells`: each recorded reason
   * (`Gap`) of the unmeasured rows that fall there, with how many rows give it, most frequent first.
   * A blank cell without an entry here is a pair no row reaches at all (nothing owed there), which
   * a view must tell apart from a figure that is owed and missing.
   */
  /** One entry per reason in a cell: how many rows share it and every distinct thing the run saw. */
  readonly gaps: ReadonlyMap<
    string,
    readonly { kind: string; why: string; count: number; seen: readonly string[] }[]
  >;
};

/** A recorded reason a row has no figure: a verdict kind and its sentence (`verdicts.ts`). */
/** `seen`: what the run observed in this cell (an error line, a differing path), never part of the fold key. */
export type Gap = { readonly kind: string; readonly why: string; readonly seen?: string };

/**
 * Rows grouped by their values on `down` and `across`. A multi-valued row joins every cell it has
 * values for. `better` orients best and worst; `count` ignores the measure, and rows without a
 * measure still count there but are left out of every other fold rather than read as zero.
 *
 * `absent` holds rows a tab keeps out of its table because they have no figure, each with its
 * recorded reason (an unsupported input, a different result). They never fold or count; they only fill
 * `gaps`, so a blank cell can say why it is blank instead of looking like a missing measurement.
 */
// Named options, not positions: two same-typed selectors (`down`, `across`) swap silently by
// position, and an optional `absent` after a defaulted `better` forced callers to spell the default.
export function pivot<R>(
  rows: readonly R[],
  {
    down,
    across,
    measure,
    aggregate,
    better = "high",
    absent,
    rank,
  }: {
    readonly down: (row: R) => Value;
    readonly across: (row: R) => Value;
    readonly measure: (row: R) => number | null | undefined;
    readonly aggregate: Aggregate;
    readonly better?: "high" | "low";
    readonly absent?: { readonly rows: readonly R[]; readonly gap: (row: R) => Gap | undefined };
    /** Each axis field's typed order (`Rank`); a row key is ranked by its heading (`variantOf`). */
    readonly rank?: { readonly down?: Rank; readonly across?: Rank };
  },
): Matrix {
  const groups = new Map<string, { all: number; values: number[]; at: number[] }>();
  const downs = new Set<string>();
  const acrosses = new Set<string>();
  rows.forEach((row, i) => {
    const m = measure(row);
    for (const d of new Set(list(down(row))))
      for (const a of new Set(list(across(row)))) {
        downs.add(d);
        acrosses.add(a);
        const key = d + "\0" + a;
        const group = groups.get(key) ?? { all: 0, values: [], at: [] };
        group.all++;
        if (m != null && Number.isFinite(m)) {
          group.values.push(m);
          group.at.push(i);
        }
        groups.set(key, group);
      }
  });
  const cells = new Map<string, { value: number; count: number; from?: number }>();
  for (const [key, { all, values, at }] of groups) {
    const value = fold(values, all, aggregate, better);
    if (value === null) continue;
    // Best and worst pick one row's figure; the first row holding it is the one named.
    const from =
      aggregate === "best" || aggregate === "worst" ? at[values.indexOf(value)] : undefined;
    cells.set(key, from === undefined ? { value, count: all } : { value, count: all, from });
  }
  // The labels holding at least one figure, per side, from one pass over the cells.
  const withFigure = [new Set<string>(), new Set<string>()] as const;
  for (const key of cells.keys()) {
    const at = key.indexOf("\0");
    withFigure[0].add(key.slice(0, at));
    withFigure[1].add(key.slice(at + 1));
  }
  const filled = (label: string, side: 0 | 1) => withFigure[side].has(label);
  const sides = [
    [...downs].toSorted(byRank(rank?.down && ((key: string) => rank.down?.(variantOf(key)[0])))),
    [...acrosses].toSorted(byRank(rank?.across)),
  ] as const;
  // Reasons only for cells the matrix shows and leaves blank: a reason under a figure would
  // contradict it, and a label with no figure at all is already named in `unmeasured`.
  type Folded = { kind: string; why: string; count: number; seen: string[] };
  const reasons = new Map<string, Map<string, Folded>>();
  for (const row of absent?.rows ?? []) {
    const gap = absent?.gap(row);
    if (gap === undefined) continue;
    for (const d of new Set(list(down(row))))
      for (const a of new Set(list(across(row)))) {
        const key = d + "\0" + a;
        if (cells.has(key)) continue;
        const here = reasons.get(key) ?? new Map<string, Folded>();
        const id = gap.kind + "\0" + gap.why;
        const seen = here.get(id) ?? { kind: gap.kind, why: gap.why, count: 0, seen: [] };
        seen.count++;
        // Each distinct observation once: forks and runtimes often saw the same error.
        if (gap.seen !== undefined && !seen.seen.includes(gap.seen)) seen.seen.push(gap.seen);
        here.set(id, seen);
        reasons.set(key, here);
      }
  }
  const gaps = new Map(
    [...reasons].map(([key, here]) => [
      key,
      [...here.values()].toSorted((x, y) => y.count - x.count || names.compare(x.why, y.why)),
    ]),
  );
  return {
    rows: sides[0].filter((label) => filled(label, 0)),
    columns: sides[1].filter((label) => filled(label, 1)),
    cells,
    unmeasured: [
      ...sides[0].filter((label) => !filled(label, 0)),
      ...sides[1].filter((label) => !filled(label, 1)),
    ],
    gaps,
  };
}

/**
 * Matrix rows grouped by which columns hold a figure, then by name: rows filling the same columns
 * sit together and rows filling earlier columns come first. A matrix mixing two jobs (tree parsers
 * on documents, stream readers on stream inputs) then reads as blocks, so a blank region shows
 * "these readers do not do that job" at a glance instead of scattering holes across a name order.
 */
// The parameter type is spelled out: this module's own `Pick` (a click mode) shadows the utility.
export function byCoverage(m: {
  readonly rows: Matrix["rows"];
  readonly columns: Matrix["columns"];
  readonly cells: Matrix["cells"];
}): string[] {
  const has = (row: string, column: string) => m.cells.has(row + "\0" + column);
  return m.rows.toSorted((a, b) => {
    for (const column of m.columns) {
      const x = has(a, column);
      if (x !== has(b, column)) return x ? -1 : 1;
    }
    return names.compare(a, b);
  });
}

function fold(
  values: readonly number[],
  all: number,
  aggregate: Aggregate,
  better: "high" | "low",
): number | null {
  if (aggregate === "count") return all;
  if (values.length === 0) return null;
  if (aggregate === "sum") return values.reduce((a, b) => a + b, 0);
  const sorted = values.toSorted((a, b) => a - b);
  if (aggregate === "median") {
    const mid = sorted.length >> 1;
    return sorted.length % 2
      ? (sorted[mid] ?? null)
      : ((sorted[mid - 1] ?? 0) + (sorted[mid] ?? 0)) / 2;
  }
  const high = (aggregate === "best") === (better === "high");
  return (high ? sorted.at(-1) : sorted[0]) ?? null;
}

/**
 * A stable colour slot per value of an axis, most frequent first, so the values a reader sees most
 * keep the most distinct colours and the same value has the same colour in every part of the page.
 * Values past the palette share the last slot ("other").
 */
export function colourSlots<A extends string>(
  rows: readonly Readonly<Partial<Record<A, Value>>>[],
  axis: A,
  slots: number,
): Map<string, number> {
  const counts = new Map<string, number>();
  for (const row of rows)
    for (const value of new Set(list(row[axis]))) counts.set(value, (counts.get(value) ?? 0) + 1);
  const ranked = [...counts].toSorted(([a, x], [b, y]) => y - x || names.compare(a, b));
  return new Map(ranked.map(([value], i) => [value, Math.min(i, slots - 1)]));
}

/**
 * How many distinct values each axis offers given the OTHER axes' filters, in one pass: a row
 * passing every axis counts for all of them, a row failing exactly one axis counts for that axis
 * only (the menu for that axis would offer it), and a row failing two counts for none. A closed
 * menu shows this instead of the whole tab's count, which promised values the list would not hold.
 */
export function reachable<A extends string>(
  rows: readonly Readonly<Partial<Record<A, Value>>>[],
  selection: Selection<A>,
  axes: readonly A[],
): Map<A, number> {
  const seen = new Map<A, Set<string>>(axes.map((axis) => [axis, new Set<string>()]));
  for (const row of rows) {
    const failed = axes.filter((axis) => !matches(row, selection, [axis]));
    if (failed.length > 1) continue;
    for (const axis of failed.length === 0 ? axes : failed)
      for (const value of list(row[axis])) seen.get(axis)?.add(value);
  }
  return new Map(axes.map((axis) => [axis, seen.get(axis)?.size ?? 0]));
}

/** Fields that must be held fixed before ranking. Each comparison field has
 * one value per call. Stop at the first difference instead of constructing
 * every cross-product key again for the summary, bars and sidebar. */
export function comparison(
  rows: readonly { axes: Readonly<Record<string, string>> }[],
  within: readonly string[],
): string[] {
  return within.filter((key) => rows.some((row) => row.axes[key] !== rows[0]?.axes[key]));
}

/**
 * The URL that selects `target`, widening only what would hide it: on each axis whose filter
 * rejects it, its values are unhidden and, where that axis keeps a value set, added to it; a
 * search the target does not contain is dropped. A jump from the sidebar never lands on a row the
 * table does not list, and every filter the target already passes is kept.
 */
export function widen<A extends string>(
  params: URLSearchParams,
  target: { readonly axes: Readonly<Partial<Record<A, Value>>>; readonly search: string },
  axes: readonly A[],
): URLSearchParams {
  let next = new URLSearchParams(params);
  for (const axis of axes) {
    if (matches(target.axes, selectionOf(next, [axis]), [axis])) continue;
    for (const value of list(target.axes[axis])) {
      next = pick(next, axis, value, "clear");
      if (next.getAll(axis).length > 0) next = pick(next, axis, value, "add");
    }
  }
  if (!target.search.includes((next.get("q") ?? "").trim().toLowerCase())) next.delete("q");
  return next;
}

/**
 * A figure as a share of the best it may be compared with, in (0, 1]: `value / best` when higher
 * is better, `best / value` when lower is. The matrix shades by it and can print it, answering
 * "how far from the winner" without the reader dividing two numbers.
 */
export const shareOfBest = (value: number, best: number, better: "high" | "low"): number =>
  better === "high" ? (best > 0 ? value / best : 0) : value > 0 ? best / value : 0;

/**
 * Matrix rows split by the field a measure is comparable within (`measure.within`), for a matrix
 * whose axes do not hold that field. Without the split a cell folds rows of several values: a
 * Throughput "best" took a pre-padded reader's rate (its timed call skips the padding copy) over
 * the same library's bare one, and the page then had to withdraw every shade because one cell in a
 * hundred mixed jobs. Split, each row holds one value, so every cell is like for like and each
 * column ranks among rows sharing it (`peaks`). The key is the row's own value and its
 * `within` value joined by a control character no label contains; `variantOf` splits it back for
 * the heading, its filter and its tag.
 */
const VARIANT = "\u0001";
export const variantKey = (value: string, variant: string): string => value + VARIANT + variant;
export const variantOf = (key: string): readonly [string, string | undefined] => {
  key = keySide(key)[0];
  const at = key.indexOf(VARIANT);
  return at < 0 ? [key, undefined] : [key.slice(0, at), key.slice(at + 1)];
};
/**
 * Which side of the comparison a matrix row holds (the tab's side field: Throughput's Ours or
 * Rival), when its heading mixes sides: an Engine heading "yyjson" holds the rival yyjson and
 * our copy of it, so its best figure showed only whichever led, and the other vanished. Split, each
 * side gets its own row. The side follows the variant in the key and `variantOf` ignores it, so
 * every side still ranks in the same column group (`peaks`): ours is compared against the rivals,
 * never apart from them.
 */
const SIDE = "\u0002";
const UNIT = "\u0003";
/** A row key without its implementation: the group row an implementation row expands from. */
export const keyGroup = (key: string): string => {
  const at = key.indexOf(UNIT);
  return at < 0 ? key : key.slice(0, at);
};
export const keySide = (key: string): readonly [string, string | undefined] => {
  const group = keyGroup(key);
  const at = group.indexOf(SIDE);
  return at < 0 ? [group, undefined] : [group.slice(0, at), group.slice(at + 1)];
};
/** The one implementation a matrix row holds (an expanded group's row), else undefined. */
export const keyUnit = (key: string): string | undefined => {
  const at = key.indexOf(UNIT);
  return at < 0 ? undefined : key.slice(at + 1);
};
/**
 * `pivot`'s `down` with the row's side added to every key whose rows (rated and unrated alike, so
 * an unrated row lands on its side's row) hold more than one side; other keys stay whole. A row
 * without a side (an unregistered reader) never splits a key.
 *
 * `units` groups implementations (`unit`, Throughput's Reader): a key with a cell (`across`, the
 * matrix's columns) holding more than one is a group, whose row folds them all (the best per cell, the normal view), and for a group `open`
 * says to expand, each row also joins its own implementation's row under the group
 * (`key + UNIT + unit`), so the full set shows beside the best without replacing it. Why both:
 * every one of this package's implementations has the Library "partial-json-repair", and the
 * folded row alone showed the yyjson copy's rate on clean, the Sonic copy's on json5 and jsonc,
 * `parse_many`'s on jsonl, with nothing saying which, while the public `parse` was nowhere. The
 * best per cell answers "how good can this be here"; the expanded rows answer "which one does it,
 * and how far behind are the others". Ours and rivals group alike: a rival with several calls
 * (serde_json, simd-json) hides its spread the same way.
 *
 * A key whose columns already separate its implementations (Input rows under Library columns,
 * each rival alone in its own column) is no group: each cell is one implementation's figure, so
 * "best of N" would be false there and its expanded rows would only repeat the row's figures.
 *
 * `members` owns the group count and expansion list. Include unrated
 * implementations so an absent figure never hides an alternative.
 */
export function bySide<R>(
  rows: readonly R[],
  down: (row: R) => Value,
  side: (row: R) => string | undefined,
  units?: {
    readonly unit: (row: R) => string;
    readonly across: (row: R) => Value;
    readonly open: (group: string) => boolean;
  },
): {
  readonly down: (row: R) => readonly string[];
  readonly members: ReadonlyMap<string, ReadonlySet<string>>;
} {
  const held = new Map<string, Set<string>>();
  for (const row of rows) {
    const s = side(row);
    if (s !== undefined)
      for (const key of list(down(row))) held.set(key, (held.get(key) ?? new Set()).add(s));
  }
  const groupOf = (row: R, key: string) => {
    const s = side(row);
    return s !== undefined && (held.get(key)?.size ?? 0) > 1 ? key + SIDE + s : key;
  };
  const all = new Map<string, Set<string>>();
  const folded = new Set<string>();
  // Only a second distinct implementation proves a fold. Remember the
  // first per cell, never a set for every input and implementation.
  const first = new Map<string, string>();
  if (units)
    for (const row of rows)
      for (const key of list(down(row))) {
        const group = groupOf(row, key);
        const unit = units.unit(row);
        all.set(group, (all.get(group) ?? new Set()).add(unit));
        // One folding cell settles a group; its remaining cells need no tracking.
        if (!folded.has(group))
          for (const column of list(units.across(row))) {
            const cell = group + "\0" + column;
            const seen = first.get(cell);
            if (seen === undefined) first.set(cell, unit);
            else if (seen !== unit) {
              folded.add(group);
              break;
            }
          }
      }
  const members = new Map([...all].filter(([group]) => folded.has(group)));
  return {
    members,
    down: (row) =>
      list(down(row)).flatMap((key) => {
        const group = groupOf(row, key);
        return units && members.has(group) && units.open(group)
          ? [group, group + UNIT + units.unit(row)]
          : [group];
      }),
  };
}

/** `pivot`'s `down` for a split matrix: one key per pair of the row's values on both fields. */
export const splitBy =
  <R>(down: (row: R) => Value, within: (row: R) => Value) =>
  (row: R): readonly string[] =>
    list(down(row)).flatMap((d) => list(within(row)).map((w) => variantKey(d, w)));

/**
 * A split matrix's separate jobs. Rows with a figure join one block when they share a column (an
 * input) or a key (a heading and its comparability value, `splitBy`), so each block holds rows
 * that compare with one another somewhere and the columns only they fill. Drawn as one grid, two
 * blocks are mostly blanks, each block's rows empty across the other's columns (Throughput: the
 * document parsers on documents, the stream readers on stream inputs; only this package is in
 * both, under a different Delivery in each), and the reader cannot see either job whole.
 *
 * `loose` rows (no figure: a refusal, an untimed call) never join two blocks, since a reader that
 * refuses stream inputs would glue the document table to the stream table through its blanks. Each
 * attaches to the block holding its column, else its key; with neither, rows of one column form a
 * block of their own after the others, so a column holding only reasons still shows them.
 */
export function blocks<R>(
  linked: readonly R[],
  loose: readonly R[],
  key: (row: R) => readonly string[],
  column: (row: R) => Value,
): R[][] {
  // Union-find over two kinds of node, keys and columns, prefixed so a heading spelled like an
  // input never merges with it. The node sets are a matrix's rows and columns: tens, so no rank.
  const parent = new Map<string, string>();
  const find = (node: string): string => {
    let root = node;
    while (parent.get(root) !== root) root = parent.get(root) ?? root;
    return root;
  };
  const nodes = (row: R) => [
    ...list(column(row)).map((c) => "c\0" + c),
    ...key(row).map((k) => "k\0" + k),
  ];
  for (const row of linked) {
    const [first, ...rest] = nodes(row);
    if (first === undefined) continue;
    for (const node of [first, ...rest]) if (!parent.has(node)) parent.set(node, node);
    for (const node of rest) parent.set(find(node), find(first));
  }
  const groups = new Map<string, R[]>();
  const add = (root: string, row: R) => {
    const group = groups.get(root);
    if (group) group.push(row);
    else groups.set(root, [row]);
  };
  for (const row of linked) {
    const first = nodes(row)[0];
    if (first !== undefined) add(find(first), row);
  }
  for (const row of loose) {
    const known = nodes(row).find((node) => parent.has(node));
    add(known === undefined ? "loose\0" + list(column(row)).join("\0") : find(known), row);
  }
  return [...groups.values()];
}

/**
 * What each cell is compared with: the best figure of its group, and how many figures (`cells`)
 * that best was taken over. The group is the cell's row when the measure ranks along rows
 * (the row fixes the only varying field), else its column among rows of one variant (an unsplit row's variant
 * is ""). One function for both directions, so a shade, a share and an outline never disagree.
 * A group of one ranks nothing: outlined, a lone reader on an input read as the input's winner,
 * against nobody.
 */
export function peaks(
  m: Matrix,
  better: "high" | "low",
  along: "row" | "column" | "cell",
): (row: string, column: string) => { readonly best: number; readonly cells: number } | undefined {
  // "cell": every cell is its own comparison (a comparability field on each axis), so none ranks.
  const group = (row: string, column: string) =>
    along === "row"
      ? row
      : along === "cell"
        ? row + "\0" + column
        : column + "\0" + (variantOf(row)[1] ?? "");
  const found = new Map<string, { best: number; cells: number }>();
  for (const row of m.rows)
    for (const column of m.columns) {
      const value = m.cells.get(row + "\0" + column)?.value;
      if (value === undefined) continue;
      const key = group(row, column);
      const peak = found.get(key);
      if (peak === undefined) found.set(key, { best: value, cells: 1 });
      else {
        peak.cells++;
        if (better === "high" ? value > peak.best : value < peak.best) peak.best = value;
      }
    }
  return (row, column) => found.get(group(row, column));
}

/**
 * Each distinct value with how many entries carry it, most first, ties in name order so an order
 * or label never flips between renders; the first is the commonest.
 */
export function tally(values: readonly string[]): [string, number][] {
  const counts = new Map<string, number>();
  for (const value of values) counts.set(value, (counts.get(value) ?? 0) + 1);
  return [...counts].toSorted((x, y) => y[1] - x[1] || names.compare(x[0], y[0]));
}
