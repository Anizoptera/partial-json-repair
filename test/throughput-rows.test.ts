// SPDX-License-Identifier: Apache-2.0

import { expect, it } from "vitest";
import { auditRates } from "../bench/prior-art/inspection";
import { DOCUMENTS, type Pins } from "../bench/prior-art/inspection-scope";
import {
  absencesOf,
  cellsOf,
  detailsOf,
  gapLine,
  inputNames,
  savedComparison,
  savedReaders,
  searchTermsOf,
  throughputRows,
} from "../scripts/rust/throughput-rows";

// The explorer's table and sidebar share these functions; the page only renders their result.

const sample = () =>
  auditRates({
    bytes: Object.fromEntries(DOCUMENTS.map((job) => [job, 10])),
    runs: {
      "rust 1.100.0": [
        { job: "clean", name: "port-yy", rate: 2000 },
        { job: "clean", name: "partial-json-repair", rate: 1900 },
        { job: "jsonc", name: "partial-json-repair", rate: 1200 },
        { job: "clean", name: "simd-json", rate: 450 },
      ],
      "native yyjson 0.13.0 rapidjson 1.1.0 simdjson 5.0.1": [
        { job: "clean", name: "simdjson", rate: 1900 },
        { job: "clean", name: "yyjson", rate: 2100 },
        { job: "clean", name: "rapidjson", rate: 800 },
      ],
      "bun 1.4.5": [{ job: "clean", name: "mystery-parser", rate: 10 }],
    },
    gaps: {},
  });
const PINS: Pins = { revision: "abc1234", npm: {}, crates: { "simd-json": "0.19.0" } };

it("keeps final roots but withholds unverified scheduled reads on both runtimes", () => {
  const job = "stream-4k-c16";
  const host = "stream bun 1.4.5";
  const rates = (...names: string[]) => names.map((name) => ({ job, name, rate: 10 }));
  const capture = auditRates({
    bytes: { [job]: 4096 },
    gaps: {},
    runs: {
      mystery: rates("partial-json-repair"),
      [host]: rates("partial-json-repair", "jsonriver", "@streamparser/json"),
      "rust 1.100.0": rates("viewed bytes", "viewed str", "final bytes", "final str"),
    },
  });
  const rows = throughputRows(capture, PINS);
  expect(
    rows
      .filter((r) => r.rate !== null)
      .map((r) => r.id)
      .toSorted(),
  ).toEqual(["@streamparser/json", "final bytes", "final str"]);
  for (const [runtime, id] of [
    [host, "jsonriver"],
    ["rust 1.100.0", "viewed bytes"],
    ["mystery", "partial-json-repair"],
  ] as const)
    expect(capture.runs[runtime]?.find((r) => r.job === job && r.name === id)).toMatchObject({
      rate: null,
      absent: { kind: "unverified" },
    });
  const history = (value: string | { ratio: string; delivery: "Frames" | "Final only" }) =>
    savedComparison(host, {
      "JSON.parse": { clean: "1" },
      "partial-json-repair": { [job]: { ratio: "1", delivery: "Frames" } },
      jsonriver: { [job]: value },
    }).forJob(job).rival;
  expect(history("2")).toBeUndefined();
  expect(history({ ratio: "2", delivery: "Final only" })).toBeUndefined();
  expect(history({ ratio: "2", delivery: "Frames" })).toEqual(["jsonriver", 2]);
  const { peer } = savedComparison("rust 1.100.0", {});
  expect(peer("port-yy", "clean")).toBe(true);
  expect(peer("ours-converted", "clean")).toBe(false);
});

it("reads engine, call and side from the record, so a copied engine is its own axis value", () => {
  const rows = throughputRows(sample(), PINS);
  const yy = rows.find((r) => r.id === "port-yy" && r.job === "clean");
  // A copy of a rival's engine is ours, never the rival and never a third side; its Call says copy.
  expect(yy?.axes).toMatchObject({ engine: "yyjson", call: "yyjson copy", side: "Ours" });
  expect(rows.find((r) => r.id === "partial-json-repair")?.axes.side).toBe("Ours");
  expect(rows.find((r) => r.id === "simd-json")?.axes.side).toBe("Rival");
  // Reading every line can produce three different caller outcomes.
  const delivery = (id: string) =>
    rows.find((r) => r.id === id && r.job === "jsonl")?.axes.delivery;
  const outcomes = [
    delivery("parse_many bytes"),
    delivery("yyjson"),
    delivery("simdjson ondemand"),
  ];
  expect(outcomes.every(Boolean)).toBe(true);
  expect(new Set(outcomes).size).toBe(3);
  // An unregistered reader stays visible, labelled, rather than being guessed or dropped.
  expect(rows.find((r) => r.id === "mystery-parser")?.axes.language).toBe("Unregistered");
  expect(rows.find((r) => r.id === "mystery-parser")?.absent?.kind).toBe("unverified");
});

it("preserves release identity whether a sibling release ran or not", () => {
  const rows = throughputRows(
    auditRates({
      bytes: { clean: 10 },
      runs: {
        "rust 1.100.0": [{ job: "clean", name: "serde_json", rate: 1 }],
        "bun 1.4.5": [{ job: "clean", name: "JSON.parse", rate: 1 }],
        "bun 1.4.4": [{ job: "clean", name: "JSON.parse", rate: 1 }],
      },
      gaps: {},
    }),
    PINS,
  );
  const runtimes = new Set(rows.map((r) => r.axes.runtime));
  expect(runtimes).toEqual(new Set(["Rust 1.100.0", "Bun 1.4.5", "Bun 1.4.4"]));
});

it("gives two readers of one runtime distinct labels from the record axis that differs", () => {
  const rows = throughputRows(
    auditRates({
      bytes: { clean: 10 },
      runs: {
        "rust 1.100.0": [
          { job: "clean", name: "partial-json-repair", rate: 2 },
          { job: "clean", name: "ours-str", rate: 2 },
          { job: "clean", name: "port-yy", rate: 2 },
        ],
      },
      gaps: {},
    }),
    PINS,
  ).filter((r) => r.job === "clean" && r.rate !== null);
  expect(rows.map((r) => r.axes.call).toSorted()).toEqual([
    "parse · &[u8]",
    "parse · &str",
    "yyjson copy",
  ]);
});

it("shows a runner failure as its error sentence, without banners or stack frames", () => {
  const raw =
    "const x = 1;\nerror: launch: Executable doesn't exist at /tmp/chrome\n╔════╗\n║ npx playwright install ║\n  at web.ts:54:18";
  expect(gapLine(raw)).toBe("launch: Executable doesn't exist at chrome");
  expect(gapLine("bun requires 1.4.4, 1.3.14")).toBe("bun requires 1.4.4, 1.3.14");
});

it("lists cells without a rate apart from the rates, one line per reader and reason, unexplained differences first", () => {
  const rows = throughputRows(sample(), PINS);
  const groups = absencesOf(rows, {});
  // The rate table holds rated rows only; every unrated cell lands in exactly one group.
  const unrated = rows.filter((r) => r.rate === null).length;
  expect(unrated).toBeGreaterThan(0);
  expect(rows.filter((r) => r.absent !== undefined).length).toBe(unrated);
  const kinds = groups.map((g) => g.kind);
  // A dropped call needs attention before an observed but unverified one.
  expect(kinds).toContain("not run");
  expect(kinds.indexOf("not run")).toBeLessThan(kinds.indexOf("unverified"));
  // One line per kind and reason; unsupported inputs stay on the reader's record, off the list.
  const keys = groups.map((g) => g.kind + "|" + g.why);
  expect(new Set(keys).size).toBe(keys.length);
  expect(kinds).not.toContain("not supported");
  const serde = rows.find((r) => r.axes.call === "serde_json · &str")?.reader;
  if (!serde) throw new Error("missing serde_json");
  expect(detailsOf(serde, "serde_json · &str", "")).toContainEqual([
    "Not supported: JSONC",
    serde.unsupported?.jsonc,
  ]);
  // The search text narrows the list as it narrows the table.
  expect(absencesOf(rows, {}, "no reader is called this")).toEqual([]);
  const one = groups[0]?.readers[0]?.label;
  if (one === undefined) throw new Error("no listed reader");
  expect(absencesOf(rows, {}, one).every((g) => g.readers.some((r) => r.label === one))).toBe(true);
  // A filter narrows the list exactly as it narrows the table.
  const valid = inputNames().ofJob("clean").label;
  const kept = absencesOf(rows, { input: new Set([valid]) });
  expect(kept.length).toBeGreaterThan(0);
  expect(kept.every((g) => g.inputs.every((i) => i === valid))).toBe(true);
});

it("finds a row by its own library and version, never by a library its runner also times", () => {
  const rows = throughputRows(sample(), PINS);
  // The page's search text: visible cells plus `searchTermsOf`, lower-cased, matched as a substring.
  // One entry per reader: `auditRates` adds a row for every input a reader owes.
  const found = (query: string) =>
    [
      ...new Set(
        rows
          .filter((r) =>
            [...cellsOf(r), ...searchTermsOf(r)].join(" ").toLowerCase().includes(query),
          )
          .map((r) => r.id),
      ),
    ].toSorted();
  // The native run label pins all three libraries; only the rows of yyjson's code match it:
  // yyjson, our copy, and our parses whose engine names that copy. RapidJSON and simdjson never.
  expect(found("yyjson")).toEqual([
    "ours-converted",
    "ours-str",
    "partial-json-repair",
    "port-yy",
    "yyjson",
    "yyjson raw numbers",
  ]);
  expect(found("yyjson 0.13.0")).toEqual(["yyjson", "yyjson raw numbers"]);
  // Both simdjson front ends run the one pinned library; the Node binding never matches it.
  expect(found("simdjson 5.0.1")).toEqual(["simdjson", "simdjson ondemand"]);
  // A crate's version from the lock keeps every reader of that crate and nothing else.
  expect(found("simd-json 0.19.0")).toContain("simd-json tape");
  expect(found("simd-json 0.19.0")).toEqual(found("simd-json"));
  // A runtime release finds exactly that run's readers.
  expect(found("bun 1.4.5")).toEqual(
    [...new Set(rows.filter((r) => r.host === "bun 1.4.5").map((r) => r.id))].toSorted(),
  );
  // Our rows carry the revision that was measured.
  expect(rows.find((r) => r.id === "partial-json-repair")?.version).toBe("abc1234");
});

it("frames a saved ratio row by the records: its reference and our call on that input", () => {
  const saved = {
    serde_json: { clean: "1" },
    "partial-json-repair": { clean: "2" },
    "port-yy": { clean: "3" },
  };
  const rust = savedComparison("rust 1.100.0", saved);
  const { own, rival } = rust.forJob("clean");
  expect(own).toEqual(["partial-json-repair", 2]);
  expect(rival).toBeUndefined(); // A faster copy is ours. The calibration call does different work.
  expect(savedComparison("bun 1.4.5", saved).calibrated).toBe(false);
  const stream = savedComparison("stream node 24.22.2", {});
  expect(stream.calls.get("partial-json-repair")?.get("stream-4k-c4096")?.reader.label).toBe(
    "createStreamParser",
  );
  // The Rust runner times stream jobs with its stream readers, never with `parse`: naming
  // `parse` as our call there would label a row with a call that never ran on that input.
  expect(rust.calls.get("partial-json-repair")?.has("stream-4k-c4096")).toBe(false);
  expect(savedComparison("python 3.14 json_repair 0.63.5", {}).reference).toBe("json");
});

it("sides a saved ratio row's ids by their records, so History ranks only rivals as rivals", () => {
  // The real Rust runner's ids: our other call and our copies once ranked as History's best rival.
  const who = savedReaders("rust 1.100.0", [
    "partial-json-repair",
    "ours-converted",
    "port-yy",
    "sonic-rs",
    "nobody-registered-this",
  ]);
  expect(who.get("ours-converted")?.side).toBe("ours");
  expect(who.get("port-yy")).toEqual({ label: "yyjson copy", side: "ours" });
  expect(who.get("sonic-rs")?.side).toBe("rival");
  // An id no record claims is unknown, never counted as a rival.
  expect(who.get("nobody-registered-this")).toEqual({
    label: "nobody-registered-this (unregistered)",
    side: undefined,
  });
});

it("uses the supplied byte count and orders stream documents by size", () => {
  // Rounded sizes can coincide. A selection must still resolve to the original schedule.
  const first = "stream-4k-c16";
  const second = "stream-34k-c16";
  const tied = inputNames({ [first]: 4096, [second]: 4097 });
  for (const job of [first, second]) expect(tied.ofLabel(tied.ofJob(job).label)?.job).toBe(job);
  // Stream inputs take their size from the bytes the runners fed, in KB of 1024 bytes.
  const names = inputNames({ "stream-4k-c16": 3729 });
  expect(names.ofJob("stream-4k-c16")).toMatchObject({
    label: "3.6 KB, 16-char chunks",
    group: "3.6 KB document",
  });
  // The owners' order: documents first, then streams small to large, whatever the names say.
  expect(names.ofJob("stream-1m-c16").rank).toBeGreaterThan(names.ofJob("stream-4k-c4096").rank);
  expect(names.ofLabel(names.ofJob("jsonl").label)?.job).toBe("jsonl");
});
