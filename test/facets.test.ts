// SPDX-License-Identifier: Apache-2.0

import { expect, it } from "vitest";
import {
  type Aggregate,
  blocks,
  byCoverage,
  bySide,
  colourSlots,
  keyGroup,
  keySide,
  keyUnit,
  facet,
  matches,
  peaks,
  pick,
  pivot,
  reachable,
  selectionOf,
  shareOfBest,
  splitBy,
  tally,
  variantKey,
  variantOf,
  widen,
} from "../scripts/rust/facets";

// Every explorer tab filters, picks and pivots through these functions; the page only renders them.

const AXES = ["library", "input", "preset"] as const;
const rows = [
  { library: "yyjson", input: "clean", preset: ["fast", "safe"], rate: 2000 },
  { library: "yyjson", input: "jsonc", preset: [], rate: 1800 },
  { library: "simdjson", input: "clean", preset: ["safe"], rate: 1900 },
  { library: "serde", input: "clean", preset: ["fast"], rate: null },
];
const select = (query: string) => selectionOf(new URLSearchParams(query), AXES);
const kept = (query: string) =>
  rows.filter((r) => matches(r, select(query), AXES)).map((r) => r.library + "/" + r.input);

it("keeps, hides and combines axes, and reads only its own axes from the URL", () => {
  expect(kept("library=yyjson")).toEqual(["yyjson/clean", "yyjson/jsonc"]);
  expect(kept("-library=yyjson")).toEqual(["simdjson/clean", "serde/clean"]);
  expect(kept("input=clean&-library=serde")).toEqual(["yyjson/clean", "simdjson/clean"]);
  expect(kept("tab=Throughput&q=x&sort=2")).toHaveLength(rows.length);
});

it("treats a multi-valued axis as any-of for keeping and for hiding", () => {
  expect(kept("preset=fast")).toEqual(["yyjson/clean", "serde/clean"]);
  // A row hidden by one of its values is hidden, even when another value would keep it.
  expect(kept("preset=safe&-preset=fast")).toEqual(["simdjson/clean"]);
  // A row with no value on the axis fails a keep and passes a hide.
  expect(kept("-preset=safe")).toEqual(["yyjson/jsonc", "serde/clean"]);
});

it("offers values the other axes leave reachable, and keeps picked ones listed with their state", () => {
  const offered = facet(rows, select("input=jsonc&-library=simdjson"), AXES, "library");
  // serde has no jsonc row, so it is not offered; the hidden simdjson stays listed to be cleared.
  expect(offered).toEqual([
    ["simdjson", 0, "out"],
    ["yyjson", 1, ""],
  ]);
  const library = facet(rows, select("-library=simdjson&input=jsonc"), AXES, "input");
  expect(library).toEqual([
    ["clean", 2, ""],
    ["jsonc", 1, "in"],
  ]);
  // A hidden value the other axes exclude stays listed at zero, so it can be cleared.
  expect(facet(rows, select("input=jsonc&-library=serde"), AXES, "library")).toContainEqual([
    "serde",
    0,
    "out",
  ]);
});

it("picks a value: only toggles off on repeat, add toggles, hide moves it to the other set", () => {
  const base = new URLSearchParams("tab=T&library=serde&q=x");
  const after = (mode: Parameters<typeof pick>[3], from = base) =>
    pick(from, "library", "yyjson", mode).toString();
  expect(after("only")).toBe("tab=T&q=x&library=yyjson");
  expect(after("only", new URLSearchParams("library=yyjson"))).toBe("");
  expect(after("add")).toBe("tab=T&q=x&library=serde&library=yyjson");
  expect(after("add", new URLSearchParams("library=yyjson&library=serde"))).toBe("library=serde");
  expect(after("hide", new URLSearchParams("library=yyjson"))).toBe("-library=yyjson");
  expect(after("hide", new URLSearchParams("-library=yyjson"))).toBe("");
  expect(after("only", new URLSearchParams("-library=yyjson"))).toBe("library=yyjson");
  expect(after("clear", new URLSearchParams("library=yyjson&-library=x"))).toBe("-library=x");
});

it("pivots by two axes, orienting best by direction and never reading a missing measure as zero", () => {
  const m = (aggregate: Aggregate, better?: "high" | "low") =>
    pivot(rows, {
      down: (r) => r.input,
      across: (r) => r.preset,
      measure: (r) => r.rate,
      aggregate,
      ...(better === undefined ? {} : { better }),
    });
  const best = m("best");
  expect(best.rows).toEqual(["clean"]);
  expect(best.columns).toEqual(["fast", "safe"]);
  // Best names the row its figure comes from (index into the rows pivoted); median names none.
  expect(best.cells.get("clean\0fast")).toEqual({ value: 2000, count: 2, from: 0 });
  expect(m("median").cells.get("clean\0fast")?.from).toBeUndefined();
  expect(m("best", "low").cells.get("clean\0safe")?.from).toBe(2);
  expect(m("best", "low").cells.get("clean\0safe")?.value).toBe(1900);
  expect(m("median").cells.get("clean\0safe")?.value).toBe(1950);
  expect(m("count").cells.get("clean\0fast")?.value).toBe(2);
  // The row without any preset joins no column; a cell of unmeasured rows only counts.
  const unmeasured = pivot(
    rows.filter((r) => r.rate === null),
    { down: (r) => r.input, across: (r) => r.library, measure: (r) => r.rate, aggregate: "best" },
  );
  expect(unmeasured.cells.size).toBe(0);
  // A label with no figure is no empty line: it moves to `unmeasured`, named, not dropped.
  expect(unmeasured.rows).toEqual([]);
  expect(unmeasured.unmeasured).toEqual(["clean", "serde"]);
});

it("explains a blank cell from its unmeasured rows' reasons, never under a figure", () => {
  const absent = [
    { library: "simdjson", input: "jsonc", why: "refuses comments", rate: null },
    { library: "simdjson", input: "jsonc", why: "refuses comments", rate: null },
    { library: "simdjson", input: "jsonc", why: "wrong tail", rate: null },
    // Under a figure: a reason here would contradict the rate, so it is dropped.
    { library: "yyjson", input: "clean", why: "wrong tail", rate: null },
  ];
  const m = pivot<{ library: string; input: string; rate: number | null; why?: string }>(rows, {
    down: (r) => r.library,
    across: (r) => r.input,
    measure: (r) => r.rate,
    aggregate: "best",
    absent: { rows: absent, gap: (r) => ({ kind: "cannot read", why: r.why ?? "" }) },
  });
  expect(m.gaps.get("simdjson\0jsonc")).toEqual([
    { kind: "cannot read", why: "refuses comments", count: 2, seen: [] },
    { kind: "cannot read", why: "wrong tail", count: 1, seen: [] },
  ]);
  expect(m.gaps.has("yyjson\0clean")).toBe(false);
  // Absent rows never fold or count: the jsonc column still holds yyjson's figure alone.
  expect(m.cells.get("yyjson\0jsonc")).toEqual({ value: 1800, count: 1, from: 1 });
  expect(m.cells.has("simdjson\0jsonc")).toBe(false);
});

it("groups matrix rows by the columns they fill, earlier columns first, then by name", () => {
  const cells = new Map(
    ["b\0x", "b\0y", "a\0y", "c\0x", "d\0x", "d\0y"].map((key) => [key, { value: 1, count: 1 }]),
  );
  expect(byCoverage({ rows: ["a", "b", "c", "d"], columns: ["x", "y"], cells })).toEqual([
    "b",
    "d",
    "c",
    "a",
  ]);
});

it("gives the most frequent values their own colour and folds the rest into the last slot", () => {
  const slots = colourSlots(rows, "library", 2);
  expect(slots.get("yyjson")).toBe(0);
  expect([slots.get("serde"), slots.get("simdjson")]).toEqual([1, 1]);
});

it("counts the values each menu would offer, in one pass, matching facet() per axis", () => {
  for (const query of [
    "",
    "input=jsonc",
    "input=clean&-library=serde",
    "preset=fast&library=yyjson",
  ]) {
    const selection = select(query);
    const counts = reachable(rows, selection, AXES);
    for (const axis of AXES) {
      // facet() also lists picked values at zero; reachable() counts only values rows hold.
      const offered = facet(rows, selection, AXES, axis).filter(([, n]) => n > 0).length;
      expect([query, axis, counts.get(axis)]).toEqual([query, axis, offered]);
    }
  }
});

it("widens only the filters that hide a jump target, and drops a search it fails", () => {
  const target = { axes: rows[2] as (typeof rows)[number], search: "simdjson clean" };
  const next = (query: string) => widen(new URLSearchParams(query), target, AXES).toString();
  // Kept set on the blocking axis grows by the target's value; the passing axis is untouched.
  expect(next("library=yyjson&input=clean")).toBe("input=clean&library=yyjson&library=simdjson");
  // A hidden value is unhidden rather than the whole axis cleared.
  expect(next("-library=simdjson&-library=serde")).toBe("-library=serde");
  expect(next("q=simd")).toBe("q=simd");
  expect(next("q=nothing+like+it")).toBe("");
  // The result always lets the target through.
  const widened = selectionOf(
    new URLSearchParams(next("library=yyjson&-preset=safe&input=jsonc")),
    AXES,
  );
  expect(matches(target.axes, widened, AXES)).toBe(true);
});

it("expresses a figure as a share of the best for either direction", () => {
  expect(shareOfBest(500, 2000, "high")).toBe(0.25);
  expect(shareOfBest(4, 1, "low")).toBe(0.25);
  expect(shareOfBest(0, 1, "low")).toBe(0);
});

it("splits matrix rows by a within-field so no cell folds two of its values, and ranks within one value", () => {
  type R = {
    readonly lib: string;
    readonly input: string;
    readonly timed: string;
    readonly rate: number;
  };
  const timedRows: R[] = [
    { lib: "a", input: "x", timed: "bare", rate: 10 },
    // Faster only because the timed call skips work the bare one does: never a's "best" on x.
    { lib: "a", input: "x", timed: "pre-padded", rate: 30 },
    { lib: "b", input: "x", timed: "bare", rate: 20 },
    { lib: "b", input: "y", timed: "bare", rate: 5 },
  ];
  const m = pivot(timedRows, {
    down: splitBy(
      (r: R) => r.lib,
      (r: R) => r.timed,
    ),
    across: (r) => r.input,
    measure: (r) => r.rate,
    aggregate: "best",
  });
  expect(m.cells.get(variantKey("a", "bare") + "\0x")?.value).toBe(10);
  expect(m.cells.get(variantKey("a", "pre-padded") + "\0x")?.value).toBe(30);
  // Each column ranks among rows of one value: b's 20 is the bare best, though a pre-padded 30 exists.
  // `cells` counts what a peak was taken over: a group of one has nothing to rank against, so
  // a view must not shade or outline it as a winner (a lone pre-padded row, a reader alone on an input).
  const byColumn = peaks(m, "high", "column");
  expect(byColumn(variantKey("a", "bare"), "x")).toEqual({ best: 20, cells: 2 });
  expect(byColumn(variantKey("a", "pre-padded"), "x")).toEqual({ best: 30, cells: 1 });
  expect(byColumn(variantKey("b", "bare"), "y")).toEqual({ best: 5, cells: 1 });
  // An unsplit matrix ranks each column whole.
  const whole = pivot(timedRows, {
    down: (r) => r.lib,
    across: (r) => r.input,
    measure: (r) => r.rate,
    aggregate: "best",
  });
  expect(peaks(whole, "high", "column")("a", "x")).toEqual({ best: 30, cells: 2 });
  expect(peaks(whole, "low", "column")("a", "x")).toEqual({ best: 20, cells: 2 });
  // Along rows, a cell compares with the best in its own row, across columns.
  expect(peaks(whole, "high", "row")("b", "x")).toEqual({ best: 20, cells: 2 });
  // The value most rows carry comes first and goes untagged; a tie falls to name order, so a
  // label never flips between renders.
  expect(tally(["pre-padded", "bare", "bare"])).toEqual([
    ["bare", 2],
    ["pre-padded", 1],
  ]);
  expect(tally(["b", "a"])).toEqual([
    ["a", 1],
    ["b", 1],
  ]);
});

it("splits a heading holding ours and rivals into one row per side, ranked together", () => {
  // An Engine heading holds the rival yyjson and our copy of it (ours, like every copy): unsplit,
  // the cell showed only the rival's lead and our copy vanished.
  const engines = [
    { engine: "yyjson", side: "rival", input: "x", rate: 2260 },
    { engine: "yyjson", side: "ours", input: "x", rate: 2100 },
    { engine: "automatic", side: "ours", input: "x", rate: 2090 },
    { engine: "serde_json", side: "rival", input: "x", rate: 234 },
  ];
  const m = pivot(engines, {
    down: bySide(
      engines,
      (r) => r.engine,
      (r) => r.side,
    ).down,
    across: (r) => r.input,
    measure: (r) => r.rate,
    aggregate: "best",
  });
  const keyOf = (engine: string, side?: string) =>
    m.rows.find((r) => keySide(r)[0] === engine && keySide(r)[1] === side);
  const ours = keyOf("yyjson", "ours");
  const rival = keyOf("yyjson", "rival");
  if (ours === undefined || rival === undefined) throw new Error("yyjson was not split by side");
  expect(m.cells.get(ours + "\0x")?.value).toBe(2100);
  expect(m.cells.get(rival + "\0x")?.value).toBe(2260);
  // A heading holding one side only stays whole.
  expect(keyOf("automatic")).toBe("automatic");
  expect(keyOf("serde_json")).toBe("serde_json");
  // The side is no comparability variant: both sides rank in one column group, ours against rivals.
  expect(variantOf(ours)).toEqual(["yyjson", undefined]);
  expect(peaks(m, "high", "column")(ours, "x")).toEqual({ best: 2260, cells: 4 });

  // `units`: a heading holding several implementations keeps its best-per-cell row and, opened,
  // adds one named row per implementation, so the best never hides which one holds it (the
  // Library "partial-json-repair" once showed its yyjson copy's rate with nothing saying so).
  const byLibrary = [
    { library: "pjr", call: "yyjson copy", side: "ours", input: "x", rate: 2100 },
    { library: "pjr", call: "parse", side: "ours", input: "x", rate: 900 },
    { library: "serde_json", call: "from_slice", side: "rival", input: "x", rate: 234 },
    { library: "serde_json", call: "from_str", side: "rival", input: "x", rate: 230 },
  ];
  const grouped = (open: (group: string) => boolean) =>
    pivot(byLibrary, {
      down: bySide(
        byLibrary,
        (r) => r.library,
        (r) => r.side,
        { unit: (r) => r.call, across: (r) => r.input, open },
      ).down,
      across: (r) => r.input,
      measure: (r) => r.rate,
      aggregate: "best",
    });
  const figure = (matrix: ReturnType<typeof grouped>, library: string, unit?: string) =>
    matrix.cells.get(
      (matrix.rows.find((r) => keyUnit(r) === unit && keySide(r)[0] === library) ?? "") + "\0x",
    )?.value;
  const closed = grouped(() => false);
  expect(closed.rows).toEqual(["pjr", "serde_json"]);
  expect(figure(closed, "pjr")).toBe(2100);
  const open = grouped((group) => group === "pjr");
  expect(figure(open, "pjr")).toBe(2100);
  expect(figure(open, "pjr", "yyjson copy")).toBe(2100);
  expect(figure(open, "pjr", "parse")).toBe(900);
  // A closed group stays one row; an open one keeps its best row above its members.
  expect(figure(open, "serde_json")).toBe(234);
  expect(open.rows).toHaveLength(4);
  expect(open.rows.filter((r) => keyGroup(r) === "pjr")).toHaveLength(3);
});

// A split matrix draws each job as its own table. Red when two jobs share one table (the
// document and stream readers' grid of blanks), when a row without a figure glues two jobs
// together through its blank, or when such a row is dropped or lands in another job's table.
it("blocks separate rows that share no column or key, and blanks never join two", () => {
  type R = { key: string; input: string };
  const row = (key: string, input: string): R => ({ key, input });
  const doc = [row("yyjson·Tree", "clean"), row("ours·Tree", "clean"), row("ours·Tree", "jsonc")];
  const stream = [
    row("ours·Frames", "s16"),
    row("jsonriver·Frames", "s16"),
    row("sp·Final", "s16"),
  ];
  // Shares the key "sp·Final" with the stream job and no column: joins it through the key.
  const bridged = row("sp·Final", "s4096");
  // A document reader's blank on a stream input: joined, it would merge both jobs into one table.
  const refusal = row("yyjson·Tree", "s16");
  const orphan = row("x·Tree", "nowhere"); // a blank in a column no figure reaches
  const found = blocks(
    [...doc, ...stream, bridged],
    [refusal, orphan],
    (r) => [r.key],
    (r) => r.input,
  );
  expect(found).toEqual([doc, [...stream, bridged, refusal], [orphan]]);
});

it("orders a field's values by the producer's rank before their names, in menus and matrices", () => {
  // Names sort `stream-1m` before `stream-4k`; the producer ranks by size. Unranked values follow by name.
  const sized = ["stream-1m-c16", "stream-4k-c16", "stream-34k-c16", "other"].map((input) => ({
    input,
    library: "x",
  }));
  const rank = (value: string) =>
    ["stream-4k-c16", "stream-34k-c16", "stream-1m-c16"].indexOf(value);
  const ranked = (value: string) => (rank(value) < 0 ? undefined : rank(value));
  const menu = facet(sized, select(""), AXES, "input", ranked).map(([v]) => v);
  expect(menu).toEqual(["stream-4k-c16", "stream-34k-c16", "stream-1m-c16", "other"]);
  const m = pivot(sized, {
    down: (r) => r.library,
    across: (r) => r.input,
    measure: () => 1,
    aggregate: "best",
    rank: { across: ranked },
  });
  expect(m.columns).toEqual(menu);
});
