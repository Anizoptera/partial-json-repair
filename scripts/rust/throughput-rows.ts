// SPDX-License-Identifier: Apache-2.0
import {
  type Absence,
  type Delivery,
  type Document,
  type Pins,
  type Reader,
  type Side,
  type Timed,
  DOCUMENT_NAMES,
  DOCUMENTS,
  hostOf,
  OUR_CALL_ID,
  readerOf,
  sideOf,
  versionOf,
} from "../../bench/prior-art/inspection-scope";
import { roundRate, workOf } from "../../bench/prior-art/comparison";
import type { AuditedSample } from "../../bench/prior-art/inspection";
import { CHUNK_SIZES, SIZES, streamJob } from "../../bench/prior-art/stream-schedule";
import { toneOf, VERDICTS } from "../../bench/prior-art/verdicts";
import * as facets from "./facets";

export { OUR_CALL_ID, roundRate };
export { savedComparison } from "../../bench/prior-art/comparison";

/*
 * The throughput explorer's rows and selection, with no DOM: the page inlines this module (built by
 * `inspection.ts`) and `test/throughput-rows.test.ts` runs the same functions headless.
 *
 * Why here and not in the page: the view used to derive language, engine, call and delivery by
 * parsing reader names, and kept its own runtime and delivery pickers apart from the page filter,
 * so the table and its sidebar disagreed on what was selected. Every axis now comes from the
 * reader's record (`bench/prior-art/inspection-scope.ts`) and one selection, read from the URL,
 * filters the table and the selected-input comparison alike.
 */

/** Filterable axes in display order; each value is read from the record or the run, never a name. */
export const AXES = [
  ["language", "Language"],
  // Ours or Rival (`sideOf`): one field, so a filter, a colour and a matrix split all separate
  // this package's implementations, its copies of rival engines included, from the rivals.
  ["side", "Side"],
  ["library", "Library"],
  ["engine", "Engine"],
  ["call", "Reader"],
  // The table's Runtime column shows `runtime` (C/C++, Rust, Bun 1.x), so that field owns the
  // name; `family` groups those by execution environment (Native, Bun, Node, Deno).
  ["family", "Environment"],
  ["runtime", "Runtime"],
  ["input", "Input"],
  // Field names a reader of the report understands unaided: "Delivery" and "Timed work" were this
  // project's words, and with values such as "Tree" or "bare" a column header said nothing.
  ["delivery", "Returns"],
  ["result", "Caller gets"],
  ["representation", "Representation"],
  ["form", "Input type"],
  ["timed", "Work timed"],
] as const;
export type Axis = (typeof AXES)[number][0];

export type Row = {
  readonly host: string;
  readonly id: string;
  readonly job: string;
  readonly reader: Reader | undefined;
  readonly rate: number | null;
  readonly absent: Absence | undefined;
  /** Its side (`sideOf`); undefined for an unregistered reader, which no record places. */
  readonly side: Side | undefined;
  /** The version of its library that ran (`versionOf`); empty for an unregistered reader. */
  readonly version: string;
  readonly axes: Readonly<Record<Axis, string>>;
};

/** The Side field's value for each side: the words every view shows, so no view names a side its own way. */
export const SIDE_LABEL: Readonly<Record<Side, string>> = {
  ours: "Ours",
  rival: "Rival",
};

/**
 * The readers of one saved ratio row (`baseline.json`, one run label's ids) as every view names and
 * sides them: the record's label (made unique by `labelsOf`) and side (`sideOf`). The History tab
 * once took "every id but `partial-json-repair`" as the rivals, so its Best rival on the Rust runner
 * was our own `parse_converted` at 10× and our copies of rival engines ranked as rivals. An id no
 * record claims keeps its id, marked unregistered, and no side: unknown, so never counted as a rival.
 */
export function savedReaders(
  host: string,
  ids: readonly string[],
): Map<string, { readonly label: string; readonly side: Side | undefined }> {
  const records = ids.map((id) => readerOf(host, id));
  const labels = labelsOf(records.filter((r) => r !== undefined));
  return new Map(
    ids.map((id, i) => {
      const reader = records[i];
      return [
        id,
        reader === undefined
          ? { label: id + " (unregistered)", side: undefined }
          : { label: labels.get(reader) ?? reader.label, side: sideOf(reader) },
      ];
    }),
  );
}

/** The vocabulary itself, for views that colour or explain a verdict they hold only as text. */
export { toneOf, VERDICTS };

/**
 * What a reader hands back, as every view shows it. The record keeps short type names (`Delivery`:
 * "Tree", "Frames"), which a reader of the report has never seen; these say what the caller gets.
 */
export const RETURNS: Readonly<Record<Delivery, string>> = {
  Tree: "whole value",
  "All roots": "retained batch",
  "Per record": "one record at a time",
  Visits: "visits only",
  Frames: "scheduled views and final value",
  "Final only": "final value only",
};
// What a timed call does besides parsing, per record field, with the sentence its hover gives.
// Words and sentences come from one table, so the label and its explanation cannot drift apart.
const COPY: Readonly<Record<Timed["copy"], readonly [string, string]>> = {
  none: ["", ""],
  "per call": [
    "copies input",
    "Each timed call copies the input first, because the API needs a mutable buffer.",
  ],
  "twice per call": [
    "copies input twice",
    "Each timed call copies the input, then the library copies it again into its own aligned buffer.",
  ],
  "once, outside the timing": [
    "input pre-padded",
    "The padded input copy is made once, outside the timing: lighter than a per-call copy.",
  ],
};
const REUSE: Readonly<Record<Timed["reuse"], readonly [string, string]>> = {
  nothing: ["", ""],
  "parser reused": [
    "parser reused",
    "Parser state or buffers survive between calls. Input copies and results may still allocate.",
  ],
};
const ONLY_PARSE = "One call on the caller's input: no harness copy, no state kept between calls.";
export const timedWords = (timed: Pick<Timed, "copy" | "reuse">): string => {
  const extra = [COPY[timed.copy][0], REUSE[timed.reuse][0]].filter(Boolean);
  return extra.length > 0 ? "parse, " + extra.join(", ") : "parse only";
};
/**
 * What the caller can use once the call returns: the one fact, besides delivery and input, that
 * makes two rates answer different jobs (`bench/MEASUREMENT.md#comparable-work`). A tape and an
 * owned tree hold the same parsed values in different layouts, each library's own structure and so
 * part of the work compared; numbers kept as source text still owe their conversion; a visit keeps
 * nothing. Keyed by the hover sentence's label, so a kind cannot be named without its explanation.
 */
const RESULT_KINDS = {
  "every value parsed":
    "The call returns every value decoded, in a tree or a tape; reading it costs no more parsing.",
  "numbers left as text":
    "Numbers stay as their source text; a caller reading one still pays to convert it.",
  "nothing kept": "The call walks every value and returns nothing to read later.",
} as const;
const RESULT: Readonly<Record<Timed["representation"], keyof typeof RESULT_KINDS>> = {
  "Materialized tree": "every value parsed",
  "Tree with report": "every value parsed",
  "Borrowed tree": "every value parsed",
  "Borrowed tape": "every value parsed",
  "Source numbers": "numbers left as text",
  "Visit only": "nothing kept",
};
// The hover sentence of each representation, keyed by the record type so a new member cannot ship
// unexplained: the page falls back to no hover text at all for a value missing here.
const REPRESENTATION_EXPLAINED: Readonly<Record<Timed["representation"], string>> = {
  "Materialized tree": "A tree of every value that the caller owns; it outlives the input.",
  "Tree with report": "A tree of every value plus a report of each repair made.",
  "Borrowed tree":
    "A tree of every value whose strings point into the input, which must stay alive.",
  "Borrowed tape":
    "Every value parsed into the library's flat layout, borrowing the parser's or the input's storage.",
  "Source numbers": "A tree whose numbers stay as their source text until read.",
  "Visit only": "Every value visited in order; nothing is built.",
};
/** The hover sentence of every value `timedOf` can return. */
const TIMED_EXPLAINED: Readonly<Record<string, string>> = Object.fromEntries(
  (Object.keys(COPY) as Timed["copy"][]).flatMap((copy) =>
    (Object.keys(REUSE) as Timed["reuse"][]).map((reuse) => [
      timedWords({ copy, reuse }),
      [COPY[copy][1], REUSE[reuse][1]].filter(Boolean).join(" ") || ONLY_PARSE,
    ]),
  ),
);

/** Hover text for axis values that need one; reader-specific text comes from `Reader.about`. */
export const EXPLAIN: Readonly<Record<string, string>> = {
  clean: "A valid JSON array of records.",
  truncated:
    "The same rows cut off just after a complete row, as a stream or a length limit stops: the complete rows are the expected value.",
  unquoted:
    "The same rows with every name key written without quotes: the rows themselves are the expected value.",
  "unquoted-truncated":
    "Both damages at once, as model output often carries them: unquoted name keys and a cut just after a complete row. The complete rows are the expected value.",
  jsonl: "The rows as newline-delimited records: every record is the expected value.",
  jsonc: "Comments and trailing commas.",
  json5: "Comments, unquoted keys, single quotes and trailing commas.",
  [RETURNS.Tree]: "One whole value, built from the whole input.",
  [RETURNS["All roots"]]: "Every record of a multi-record input, each retained.",
  [RETURNS["Per record"]]: "Each record is read before the next replaces it.",
  [RETURNS.Visits]: "Every key and value is visited. No tree is retained.",
  [RETURNS.Frames]:
    "A read at each scheduled prefix, plus the final value. A frame may span several chunks.",
  [RETURNS["Final only"]]: "Chunks fed in, only the finished value returned: no value in between.",
  "JS string": "A JavaScript string: already decoded by the host.",
  "Python str": "A Python str: already decoded.",
  "&[u8]": "Bytes: the reader pays to validate UTF-8.",
  "&str": "A Rust &str: UTF-8 proven by the caller's type, nothing to validate.",
  "C buffer": "A byte buffer and its length.",
  Native: "Compiled code run directly: Rust, C and C++.",
  // The one Language value that is not a language name a reader already knows.
  "Built-in":
    "A parser the runtime ships with (JSON.parse, Bun.JSON5.parse), not an installed library.",
  ...TIMED_EXPLAINED,
  ...RESULT_KINDS,
  ...REPRESENTATION_EXPLAINED,
  Ours: "This package's own implementation: a public call, or its copy of a rival's engine measured apart from the public calls (its name says copy).",
  Rival: "Another library doing the same job.",
  // Every verdict's explanation, keyed by the label a view shows.
  ...Object.fromEntries(Object.values(VERDICTS).map(({ label, why }) => [label, why])),
};

const FAMILY_NAMES: Readonly<Record<string, string>> = {
  rust: "Rust",
  native: "C/C++",
  python: "Python",
  bun: "Bun",
  node: "Node",
  deno: "Deno",
  chromium: "Chromium",
  webkit: "WebKit",
  workerd: "workerd",
};

// One release still identifies the build when a row is read outside its capture.
// Native libraries share an environment, but each pin belongs to its reader.
export function runtimeOf(host: string) {
  const { family, release } = hostOf(host);
  const name = FAMILY_NAMES[family] ?? family;
  return {
    family: family === "rust" || family === "native" ? "Native" : family,
    // The runtime without its release: what a built-in parser belongs to (`library` below).
    name,
    runtime: release ? name + " " + release : name,
  };
}

/** What the timing covers besides the parse, in plain words (`TIMED_EXPLAINED` holds the sentence). */
const timedOf = (reader: Reader): string => timedWords(reader.timed);

// The fields whose values make two rates answer different caller jobs; with the input, the only
// ones a rate ranks within. Runtime, language, input type, copies and parser reuse are ways of
// doing one job: their cost is in the figure and the row names them, so they never split a ranking.
export const COMPARED = ["result", "delivery"] as const;
function workLabels(reader: Reader, job: string) {
  const {
    timed: [copy, reuse],
    delivery,
    form,
    representation,
  } = workOf(reader, job);
  return {
    timed: timedWords({ copy, reuse }),
    delivery: RETURNS[delivery],
    form,
    representation,
    result: RESULT[representation],
  };
}

/**
 * A reader's label, made unique among the readers one runtime shows: two records sharing a label
 * (`parse` on bytes and on `&str`) gain the record axes that tell them apart, so no two rows of
 * one runtime and input read alike. Taken from typed record fields, never from the id.
 */
function labelsOf(readers: readonly Reader[]): Map<Reader, string> {
  const groups = new Map<string, Reader[]>();
  for (const reader of readers)
    groups.set(reader.label, [...(groups.get(reader.label) ?? []), reader]);
  const labels = new Map<Reader, string>();
  for (const [label, group] of groups) {
    const differing = (["form", "delivery"] as const).filter(
      (axis) => new Set(group.map((reader) => reader[axis])).size > 1,
    );
    for (const reader of group)
      labels.set(
        reader,
        group.length < 2 || differing.length === 0
          ? label
          : [
              label,
              // A document reader declares no delivery (its input fixes it): nothing to add.
              ...differing.map((axis) =>
                axis === "form" ? reader.form : reader.delivery && RETURNS[reader.delivery],
              ),
            ]
              .filter(Boolean)
              .join(" · "),
      );
  }
  return labels;
}

/** A runner's failure as one readable line: the error sentence, without banners or stack frames. */
export function gapLine(reason: string): string {
  const lines = reason
    .split("\n")
    .map((line) =>
      line
        .replaceAll(/[\u2500-\u257F|]+/gu, " ")
        .replaceAll(/\s+/gu, " ")
        .trim(),
    )
    .filter(Boolean);
  const error = lines.find((line) => /error:/iu.test(line));
  // An absolute path names one machine's layout; its last component says what is missing.
  const line = (
    error === undefined ? (lines[0] ?? reason) : error.replace(/^.*?error:\s*/iu, "")
  ).replaceAll(/(?:\/[^\s/]+)+\/([^\s/]+)/gu, "$1");
  return line.length > 160 ? line.slice(0, 157) + "…" : line;
}

/** Every cell of an audited sample as a row, one per host, input and reader. */
export function throughputRows(sample: AuditedSample, pins: Pins): Row[] {
  const inputs = inputNames(sample.bytes);
  return Object.entries(sample.runs).flatMap(([host, rates]) => {
    // A runtime and its pinned readers are shared across all inputs.
    const { family, name: runtimeName, runtime } = runtimeOf(host);
    const readers = new Map(
      [...new Set(rates.map((r) => r.name))].map((id) => [id, readerOf(host, id)]),
    );
    const known = [...readers.values()].filter((r) => r !== undefined);
    const labels = labelsOf(known);
    const versions = new Map(known.map((r) => [r, versionOf(r, host, pins)]));
    return rates.map(({ job, name, rate, absent }) => {
      const reader = readers.get(name);
      const side = reader && sideOf(reader);
      const unknown = "Unregistered";
      return {
        host,
        id: name,
        job,
        reader,
        rate,
        absent,
        version: (reader && versions.get(reader)) ?? "",
        side,
        axes: {
          language: reader?.language ?? unknown,
          side: side ? SIDE_LABEL[side] : unknown,
          // A parser built into its runtime belongs to that runtime: JSON.parse on Bun sits with
          // Bun.JSON5 and Bun.JSONL, on Node with Node. One record serves every JS host, so its
          // own library field could only name them all ("host engine", which nobody could read).
          library: reader?.builtIn ? runtimeName : (reader?.library ?? unknown),
          engine: reader?.builtIn ? runtimeName : (reader?.engine ?? unknown),
          call: (reader && labels.get(reader)) ?? name,
          family,
          runtime,
          input: inputs.ofJob(job).label,
          ...(reader
            ? workLabels(reader, job)
            : {
                delivery: unknown,
                form: unknown,
                timed: unknown,
                representation: unknown,
                result: unknown,
              }),
        },
      };
    });
  });
}

/**
 * Table columns in display order, shared by the table and the sidebar comparison. The decision
 * columns only (who, where, on what, how fast, doing what work, delivering what): language,
 * engine and input type are constant per reader or already in its label, so they stay filters
 * and detail fields, never columns. Views look columns up by label, never by position.
 */
export const COLUMNS = [
  ["Reader", (r: Row) => r.axes.call],
  // Second, so the figure stays on screen in a narrow pane. Only rated rows reach the table.
  ["MB/s", (r: Row) => (r.rate === null ? Number.NaN : roundRate(r.rate))],
  ["Runtime", (r: Row) => r.axes.runtime],
  ["Input", (r: Row) => r.axes.input],
  ["Work timed", (r: Row) => r.axes.timed],
  ["Returns", (r: Row) => r.axes.delivery],
  ["Representation", (r: Row) => r.axes.representation],
] as const;

/** A reader named in a "not measured" line, with the runtimes where the reason holds. */
export type AbsentReader = {
  readonly label: string;
  readonly side: Side | undefined;
  /** Empty when the reason holds on every runtime this reader appears on: no list to read. */
  readonly runtimes: readonly string[];
  /** Lowest and highest MB/s timed before exclusion across this line's cells; undefined when none was timed. */
  readonly recorded: readonly [number, number] | undefined;
  /** Each distinct thing the runs saw for this reader on this line (an error, a differing path), kept beside the shared reason. */
  readonly seen: readonly string[];
};

/** One line of the "not measured" list: one reason, every reader and input it applies to. */
export type AbsentGroup = {
  readonly kind: Absence["kind"];
  readonly why: string;
  readonly inputs: readonly string[];
  readonly readers: readonly AbsentReader[];
};

/**
 * Cells without a rate, folded into one line per kind and reason across readers, runtimes and
 * inputs, in verdict order. They never join the rate table or its sort:
 * hundreds of unsupported inputs there bury the measured rows, while one line per reason keeps
 * every explanation and drops only the repetition. A different result's reason names what that
 * reader returned, so it stays one line per reader by itself.
 */
export function absencesOf(
  rows: readonly Row[],
  selection: Selection,
  /** The page's search text: it narrows this list exactly as it narrows the rate table. */
  query = "",
): AbsentGroup[] {
  const needle = query.trim().toLowerCase();
  const found = (row: Row) =>
    needle === "" ||
    [
      row.axes.call,
      row.axes.runtime,
      row.axes.input,
      row.job,
      row.id,
      row.host,
      row.axes.library,
      row.reader?.call,
      row.absent?.why,
    ]
      .join(" ")
      .toLowerCase()
      .includes(needle);
  // An unsupported input is the reader's job, not a finding about this capture: hundreds of strict
  // parsers handed dialects would bury the few lines that change a reading. The reader's
  // record shows them (`detailsOf`); this list keeps what a caller or maintainer must act on.
  const listed = (row: Row) => row.absent !== undefined && row.absent.kind !== "not supported";
  const everywhere = new Map<string, Set<string>>();
  for (const row of rows) {
    if (!matches(row, selection, "runtime")) continue;
    const seen = everywhere.get(row.axes.call) ?? new Set<string>();
    everywhere.set(row.axes.call, seen.add(row.axes.runtime));
  }
  type Entry = {
    kind: Absence["kind"];
    why: string;
    inputs: Set<string>;
    readers: Map<string, AbsentAcc>;
  };
  type AbsentAcc = {
    side: Side | undefined;
    runtimes: Set<string>;
    recorded?: [number, number];
    seen: Set<string>;
  };
  const groups = new Map<string, Entry>();
  for (const row of rows) {
    if (!listed(row) || row.absent === undefined || !matches(row, selection) || !found(row))
      continue;
    const key = row.absent.kind + "\u0000" + row.absent.why;
    const entry: Entry = groups.get(key) ?? {
      kind: row.absent.kind,
      why: row.absent.why,
      inputs: new Set<string>(),
      readers: new Map<string, AbsentAcc>(),
    };
    groups.set(key, entry);
    // The Input value every view shows and filters by, never the job key.
    entry.inputs.add(row.axes.input);
    const reader: AbsentAcc = entry.readers.get(row.axes.call) ?? {
      side: row.side,
      runtimes: new Set<string>(),
      seen: new Set<string>(),
    };
    if (row.absent.seen !== undefined) reader.seen.add(row.absent.seen);
    entry.readers.set(row.axes.call, reader);
    reader.runtimes.add(row.axes.runtime);
    const rate = row.absent.recorded;
    if (rate !== undefined)
      reader.recorded = reader.recorded
        ? [Math.min(reader.recorded[0], rate), Math.max(reader.recorded[1], rate)]
        : [rate, rate];
  }
  const order = Object.keys(VERDICTS);
  return [...groups.values()]
    .map(({ kind, why, inputs, readers }) => ({
      kind,
      why,
      inputs: [...inputs].toSorted(names.compare),
      readers: [...readers]
        .map(([label, { side, runtimes, recorded, seen }]) => ({
          label,
          side,
          recorded,
          seen: [...seen],
          runtimes:
            runtimes.size === everywhere.get(label)?.size
              ? []
              : [...runtimes].toSorted(names.compare),
        }))
        .toSorted((x, y) => names.compare(x.label, y.label)),
    }))
    .toSorted(
      (x, y) =>
        order.indexOf(x.kind) - order.indexOf(y.kind) ||
        names.compare(x.readers[0]?.label ?? "", y.readers[0]?.label ?? ""),
    );
}

/**
 * The selected reader's record fields worth reading: a field repeating the reader's own label
 * (library or engine named like the reader) is dropped, since the title already says it. `version`
 * is the row's (`Row.version`): the record names the library, the run decides which release ran.
 */
export function detailsOf(reader: Reader, label: string, version: string): [string, string][] {
  const same = (value: string) => value === label || value === reader.label;
  return (
    [
      ["Call", reader.call],
      [
        "Library",
        reader.builtIn ? "built into the runtime" : same(reader.library) ? "" : reader.library,
      ],
      ["Version", version],
      [
        "Engine",
        reader.builtIn || same(reader.engine) || reader.engine === reader.library
          ? ""
          : reader.engine,
      ],
      ["Language", reader.language],
      ["Input type", reader.form],
      ["Work timed", EXPLAIN[timedOf(reader)] ?? timedOf(reader)],
      ["Result", reader.timed.result],
      // Unsupported inputs live here, on the reader: they describe its job, never a run. Input
      // names in the page's words, never the job key ("jsonl").
      ...Object.entries(reader.unsupported ?? {}).map(([input, why]) => [
        "Not supported: " + inputLabel(input),
        why ?? "",
      ]),
      ...Object.entries(reader.differs ?? {}).map(([input, why]) => [
        "Different result: " + inputLabel(input),
        why ?? "",
      ]),
    ] as [string, string][]
  ).filter(([, value]) => value !== "");
}
export const cellsOf = (row: Row): (string | number)[] => COLUMNS.map(([, of]) => of(row));

/**
 * What a search may find a row by: only the row's own facts (its reader, call, every field value,
 * its library with that library's version, `yyjson 0.13.0`, and its runtime with that runtime's
 * release, `bun 1.4.5`). Never the run label itself: one native runner measures yyjson, RapidJSON
 * and simdjson in one process and is labelled with all three pins, so a search for one library or
 * its version would list every row of that runner.
 */
/**
 * What each library or engine is, for a reader who does not know it: its languages, the runtimes
 * it ran on, then each of its calls' own `about` sentence. Taken from the rows actually shown, so
 * a name standing for several readers (simdjson: the C++ library and its Node binding) lists each.
 * A matrix heading carried only the bare name, and the maintainer could not tell what the
 * libraries were, which language they are written in or where they ran.
 */
export function aboutValues(
  rows: readonly Row[],
  axis: "library" | "engine" | "call",
): Map<string, string> {
  const seen = new Map<
    string,
    { languages: Set<string>; runtimes: Set<string>; about: Set<string> }
  >();
  for (const row of rows) {
    if (row.reader === undefined) continue;
    const entry = seen.get(row.axes[axis]) ?? {
      languages: new Set(),
      runtimes: new Set(),
      about: new Set(),
    };
    entry.languages.add(row.reader.language);
    entry.runtimes.add(runtimeOf(row.host).name);
    entry.about.add(row.axes.call + ": " + row.reader.about);
    seen.set(row.axes[axis], entry);
  }
  return new Map(
    [...seen].map(([name, { languages, runtimes, about }]) => [
      name,
      [[...languages].join(", ") + ", run on " + [...runtimes].join(", ") + ".", ...about].join(
        "\n",
      ),
    ]),
  );
}

export const searchTermsOf = (row: Row): string[] => {
  const { family, release } = hostOf(row.host);
  return [
    row.id,
    row.reader?.call ?? "",
    ...Object.values(row.axes),
    row.version && row.axes.library + " " + row.version,
    release && family + " " + release,
  ];
};
export const columnOf = (label: (typeof COLUMNS)[number][0]): number =>
  COLUMNS.findIndex(([name]) => name === label);

/** Kept and hidden value sets per axis (`facets.ts`): `?language=Rust` keeps, `?-language=C` hides. */
type Selection = facets.Selection<Axis>;

const AXIS_KEYS: readonly Axis[] = AXES.map(([axis]) => axis);

/** Whether `row` passes every axis of `selection`, ignoring `except` (the axis a view fixes itself). */
export const matches = (row: Row, selection: Selection, except?: Axis): boolean =>
  facets.matches(row.axes, selection, AXIS_KEYS, except);

const names = new Intl.Collator("en", { numeric: true, sensitivity: "base" });

/**
 * One input as every view names it. Job names (`clean`, `stream-34k-c256`) are storage keys a
 * reader of the report has never seen: shown raw, a column read "stream-34k-c256" and nobody could
 * say what was measured. `label` is the Input field's value (menus, the Rows column, URLs);
 * `group` and `short` split it for a two-line matrix heading, so nine stream columns read as three
 * document sizes over their chunk lengths instead of nine rotated compound names; `job` says which
 * kind of work the column is, for the matrix caption.
 */
export type InputName = {
  readonly job: string;
  readonly label: string;
  readonly group: string | undefined;
  readonly short: string;
  readonly work: string;
  readonly about: string;
  /** Position in the owners' order: documents as `inspection-scope.ts` declares them, then streams small to large. */
  readonly rank: number;
};
const WHOLE = "Whole document, parsed in one call";
const STREAMED = "Document streamed in chunks, read as it arrives";
/**
 * Inputs no runner times any more, still keyed in committed baselines that History reads. Their
 * words say what was measured, so an old figure is never read as today's input.
 */
const RETIRED: ReadonlyMap<string, InputName> = new Map([
  [
    "malformed",
    {
      job: "malformed",
      label: "damaged JSON (retired)",
      group: undefined,
      short: "damaged JSON (retired)",
      work: WHOLE,
      about:
        "Unquoted keys plus a row cut inside a string, judged against this package's own answer, so a rival keeping a different part of the cut row had no figure. Replaced by cut-off JSON and unquoted keys, whose expected values come from the source rows.",
      rank: DOCUMENTS.length - 0.5,
    },
  ],
]);
/** An input a record names (a document, or every stream at once) in the page's words. */
const inputLabel = (input: string): string =>
  input === "stream" ? "streamed documents" : (DOCUMENT_NAMES[input as Document] ?? input);
/** KB = 1024 bytes: 3729 bytes read "3.6 KB", 976801 read "954 KB". */
const kilobytes = (bytes: number): string => {
  const kb = bytes / 1024;
  return (kb < 10 ? kb.toFixed(1) : String(Math.round(kb))) + " KB";
};
/**
 * Every input of a sample, keyed by job and by label. Stream sizes come from the bytes the runners
 * fed (`Sample.bytes`), never from the schedule's "4k"/"1m" tags, which are rounder than the
 * documents (the "4k" one is 3.6 KB); without a byte count the tag stands in.
 */
export function inputNames(bytes: Readonly<Record<string, number>> = {}): {
  readonly ofJob: (job: string) => InputName;
  readonly ofLabel: (label: string) => InputName | undefined;
} {
  const sized = (job: string, tag: string) =>
    bytes[job] === undefined ? tag : kilobytes(bytes[job]);
  const list: InputName[] = [
    ...DOCUMENTS.map((job, rank) => ({
      job,
      rank,
      label: DOCUMENT_NAMES[job],
      group: undefined,
      short: DOCUMENT_NAMES[job],
      work: WHOLE,
      about:
        (EXPLAIN[job] ?? "") + (bytes[job] === undefined ? "" : " " + kilobytes(bytes[job]) + "."),
    })),
    ...SIZES.flatMap((size, sizeAt) =>
      CHUNK_SIZES.map((chunk, chunkAt) => {
        const job = streamJob(size.label, chunk);
        const total = sized(job, size.label);
        return {
          job,
          rank: DOCUMENTS.length + sizeAt * CHUNK_SIZES.length + chunkAt,
          label: total + ", " + chunk + "-char chunks",
          group: total + " document",
          // A non-breaking hyphen: "4096-" alone on a line, "char" on the next, read as a broken word.
          short: chunk + "\u2011char chunks",
          work: STREAMED,
          about: `A ${total} document fed in chunks of ${chunk} UTF-16 units. Scheduled reads can span several chunks. Final-only calls deliver no intermediate view.`,
        };
      }),
    ),
  ];
  // The same rounded size can describe distinct schedules. Keep each label reversible
  // because both the picker and matrix use it to identify an input.
  const counts = new Map<string, number>();
  for (const { label } of list) counts.set(label, (counts.get(label) ?? 0) + 1);
  const byJob = new Map<string, InputName>();
  const byLabel = new Map<string, InputName>();
  for (const input of list) {
    const name =
      counts.get(input.label) === 1
        ? input
        : { ...input, label: input.label + " · " + input.job, short: input.job };
    byJob.set(name.job, name);
    byLabel.set(name.label, name);
  }
  return {
    // A job no owner lists keeps its name and sorts last, never hidden; a retired input saved in
    // an older baseline (History) gets the words that say what it was.
    ofJob: (job) =>
      byJob.get(job) ??
      RETIRED.get(job) ?? {
        job,
        label: job,
        group: undefined,
        short: job,
        work: "",
        about: "",
        rank: list.length,
      },
    ofLabel: (label) => byLabel.get(label),
  };
}
