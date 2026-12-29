// SPDX-License-Identifier: Apache-2.0

import { expect, it } from "vitest";
import {
  DOCUMENTS,
  type Rate,
  READERS,
  hostOf,
  readerOf,
  originOf,
  readersOn,
  sideOf,
  type Runner,
  type Sample,
  UNREGISTERED,
  versionOf,
} from "../bench/prior-art/inspection-scope";
import { NATIVE_LABEL } from "../bench/prior-art/native";
import { PYTHON_LABEL } from "../bench/prior-art/python";
import { VERDICTS } from "../bench/prior-art/verdicts";
import manifest from "../bench/prior-art/package.json";
import { auditRates, pairedRatios, ratesOf } from "../bench/prior-art/inspection";
// The throughput explorer may only show what these records declare (`rust/docs/conformance.md`).
// Each case below is a way a runner used to lose or mislabel a reader without anyone seeing it.

const bytes = Object.fromEntries(DOCUMENTS.map((job) => [job, 100]));

const sample = (runs: Record<string, Rate[]>): Sample => ({ bytes, runs, gaps: {} });
const cell = (s: Sample, host: string, job: string, name: string) =>
  s.runs[host]?.find((r) => r.job === job && r.name === name);

it("surfaces a dropped and a renamed reader instead of rendering fewer rows", () => {
  const rows = [{ name: "port-yyjson", job: "clean", rate: 10 }];
  const s = auditRates(sample({ "rust 1.100.0": rows }));
  expect(cell(s, "rust 1.100.0", "clean", "simd-json")?.absent?.kind).toBe("not run");
  expect(s.gaps["rust 1.100.0 clean simd-json"]).toBe("Missing call");
  expect(auditRates(structuredClone(s))).toEqual(s);
  expect(s.gaps["rust 1.100.0 port-yyjson"]).toBe(UNREGISTERED);
  expect(s.gaps["rust 1.100.0 clean port-yy"]).toBe("Missing call");
});

it("keeps required calls visible when their input is absent on every reader", () => {
  const host = "bun 1.4.5";
  const s = auditRates({ ...sample({ [host]: [] }), bytes: { clean: 100 } });
  expect(cell(s, host, "jsonc", "partial-json-repair")?.absent?.kind).toBe("not run");
});

it("keeps declared limits separate from unobserved answers and off-host calls", () => {
  const s = auditRates(
    sample({
      chromium: [
        { job: "clean", name: "partial-json", rate: null },
        { job: "unquoted", name: "partial-json", rate: null },
        // A rateless row where the reader cannot load (an older capture saved such rows).
        { job: "clean", name: "Bun.JSON5", rate: null },
      ],
      [PYTHON_LABEL]: [{ job: "unquoted", name: "json_repair", rate: null }],
      "rust 1.100.0": [{ name: "serde_json", job: "jsonc", rate: null }],
    }),
  );
  expect(cell(s, "rust 1.100.0", "jsonc", "serde_json")?.absent?.kind).toBe("not supported");
  expect(cell(s, "chromium", "unquoted", "partial-json")?.absent?.kind).toBe("not supported");
  expect(cell(s, PYTHON_LABEL, "unquoted", "json_repair")?.absent?.kind).toBe("unverified");
  expect(cell(s, "chromium", "clean", "partial-json")?.absent?.kind).toBe("unexplained");
  // A reader its record limits to other runtimes has no cell here: no row is invented, and a
  // saved one is dropped, since it measures nothing and explains nothing.
  expect(cell(s, "chromium", "clean", "simdjson")).toBeUndefined();
  expect(cell(s, "chromium", "clean", "Bun.JSON5")).toBeUndefined();
});

it("flags a record whose unsupported entry an accepted answer contradicts", () => {
  const row = { name: "serde_json", job: "jsonc", rate: 5 };
  const s = auditRates(sample({ "rust 1.100.0": [row] }));
  expect(s.gaps["rust 1.100.0 jsonc serde_json"]).toBeTruthy();
  expect(row.rate).toBeNull();
});

it("gives every record a unique key and distinct axes wherever two share a label", () => {
  const keys = READERS.map((r) => r.runner + " " + r.id);
  expect(new Set(keys).size).toBe(keys.length);
  const seen = new Map<string, string>();
  for (const r of READERS) {
    // The inputs count: a document reader and a JSON Lines reader sharing a label (struson) never
    // meet in one column, so the Input tells them apart.
    const shape = [r.runner, r.label, r.form, r.delivery, r.library, r.engine, r.inputs].join("|");
    expect(seen.get(shape), `${r.id} is indistinguishable from ${seen.get(shape)}`).toBeUndefined();
    seen.set(shape, r.id);
  }
});

it("keeps ownership independent of the original engine and refuses unknown copy schedules", () => {
  const copy = readerOf("rust", "port-yy");
  const original = READERS.find((r) => !r.ours && r.engine === "yyjson");
  if (!copy || !original) throw new Error("Missing yyjson reader");
  expect(copy.engine).toBe(original.engine);
  expect([sideOf(copy), sideOf(original)]).toEqual(["ours", "rival"]);
  expect(originOf("port-yy:clean")?.[1]).toBe("yyjson");
  expect(() => originOf("port-yyjson:clean")).toThrow(/origin/u);
  expect(originOf("port-yy-typed-struct")?.[1]).toBe("yyjson");
  expect(originOf("simd-json")).toBeUndefined();
});

it("reads every run-label shape in one place", () => {
  expect(hostOf("stream bun 1.4.5")).toEqual({
    runner: "stream",
    family: "bun",
    release: "1.4.5",
    pins: {},
  });
  expect(hostOf("webkit")).toEqual({ runner: "js", family: "webkit", release: "", pins: {} });
  // Each pin belongs to one library: the label names several, the runtime release none of them.
  expect(hostOf("native yyjson 0.13.0 rapidjson 1.1.0")).toEqual({
    runner: "native",
    family: "native",
    release: "",
    pins: { yyjson: "0.13.0", rapidjson: "1.1.0" },
  });
  expect(hostOf("python 3.14 json_repair 0.63.5")).toMatchObject({
    release: "3.14",
    pins: { json_repair: "0.63.5" },
  });
  expect(hostOf("perl 5").runner).toBeUndefined();
  expect(hostOf("stream perl 5").runner).toBeUndefined();
});

it("names the version of every registered reader from the owner that pins it", () => {
  // The real owners: a reader added without a pin, or a pin renamed away from its record, fails
  // here. Rust crates come from `Cargo.lock`, which Node cannot parse: the report lists any
  // measured row whose version no lock names (`scripts/rust/inspection.ts`).
  const pins = {
    revision: "abc1234",
    npm: { ...manifest.dependencies, ...manifest.devDependencies },
    crates: {},
  };
  const hostOfRunner: Record<Runner, string> = {
    js: "bun 1.4.5",
    stream: "stream node 26.15.0",
    python: PYTHON_LABEL,
    native: NATIVE_LABEL,
    rust: "rust 1.100.0",
  };
  const unversioned = READERS.filter((r) => r.runner !== "rust" || r.ours)
    .filter((r) => versionOf(r, hostOfRunner[r.runner], pins) === "")
    .map((r) => r.runner + " " + r.id);
  expect(unversioned).toEqual([]);
  // One source per runner: the C++ simdjson is never labelled with its Node binding's version.
  const cpp = READERS.find((r) => r.runner === "native" && r.library === "simdjson");
  if (!cpp) throw new Error("no native simdjson record");
  expect(versionOf(cpp, NATIVE_LABEL, pins)).toBe(hostOf(NATIVE_LABEL).pins.simdjson);
  expect(versionOf(cpp, "native", pins)).toBe("");
});

it("owes every record of a runner that can load on the host, the route proof included", () => {
  // Off its host a reader is owed nothing; on it, nothing outside the records is owed.
  const ids = (host: string) => readersOn(host).map((reader) => reader.id);
  expect(ids("node 24.22.2")).not.toContain("Bun.JSON5");
  expect(ids("bun 1.4.5")).toContain("Bun.JSON5");
  expect(ids("native yyjson 0.13.0")).toContain("yyjson");
});

it("rates a cell by the median across forks, and only when every fork answered correctly", () => {
  // `throughput.json` and the ratio table come from the same forks; a cell one fork could not
  // answer is partial evidence, and a plausible MB/s from the forks that did would hide it.
  const reference = "partial-json-repair";
  const forks = [{ clean: 1, jsonl: 4 }, { clean: 9 }, { clean: 5, jsonl: 6 }].map((cells) => ({
    [reference]: cells,
  }));
  const rows = ratesOf(new Map([["bun 1.4.5", forks]]), forks.length)["bun 1.4.5"] ?? [];
  const rate = (job: string) => rows.find((row) => row.job === job)?.rate;
  expect(rate("clean")).toBe(5);
  const clean = rows.find((row) => row.job === "clean");
  if (!clean) throw new Error("No clean call");
  expect(pairedRatios(clean, [1, 3, 10])).toEqual([1, 3, 0.5]);
  expect(rate("jsonl")).toBeNull();
  const saved = auditRates({
    ...sample({ "bun 1.4.5": rows }),
    forks: forks.length,
    scheduled: ["bun 1.4.5", "bun 1.4.4"],
  });
  expect(saved.gaps["bun 1.4.4"]).toBe("Missing runtime");
  const partial = cell(auditRates(structuredClone(saved)), "bun 1.4.5", "jsonl", reference);
  expect(partial?.samples).toEqual([4, null, 6]);
  const stopped = ratesOf(new Map([["bun 1.4.5", forks.slice(0, 2)]]), forks.length);
  const incomplete = cell(auditRates(sample(stopped)), "bun 1.4.5", "clean", reference);
  expect(incomplete?.rate).toBeNull();
  expect(incomplete?.samples).toEqual([1, 9, null]);
  expect(incomplete?.absent?.why).toContain("2 of 3");
  if (!incomplete) throw new Error("Missing partial call");
  expect(() => pairedRatios(incomplete, [1, 3, 10])).toThrow(/missing/u);
  expect(partial?.absent?.why).toContain("2 of 3");
  expect(cell(saved, "bun 1.4.5", "jsonc", reference)?.absent?.kind).toBe("not run");
});

it("preserves observed failure and disagreement beside an omitted call after reload", () => {
  const host = "bun 1.4.5";
  const name = "partial-json-repair";
  const runs = ratesOf(
    new Map([[host, [{ [name]: { clean: "call failed", jsonl: "answer differs" } }] as const]]),
    1,
  );
  const saved = auditRates(structuredClone(auditRates(sample(runs))));
  const why = (job: string) => cell(saved, host, job, name)?.absent?.kind;
  expect([why("clean"), why("jsonl"), why("jsonc")]).toEqual([
    "call failed",
    "answer differs",
    "not run",
  ]);
});

it("shows a refusal or another answer on a declared input as that declared limit, keeping what the run saw", () => {
  // A strict parser throwing on an unquoted key is what its record says it does; shown bare as
  // "failed" it read as broken, with no reason. The observation stays so a stale declaration shows.
  const host = "bun 1.4.5";
  const runs = ratesOf(
    new Map([
      [host, [{ "JSON.parse": { unquoted: "call failed", jsonc: "answer differs" } }] as const],
    ]),
    1,
  );
  const saved = auditRates(structuredClone(auditRates(sample(runs))));
  const unquoted = cell(saved, host, "unquoted", "JSON.parse")?.absent;
  const jsonc = cell(saved, host, "jsonc", "JSON.parse")?.absent;
  expect([unquoted?.kind, jsonc?.kind]).toEqual(["not supported", "not supported"]);
  expect(unquoted?.why).toMatch(/unquoted key.*This run: no answer\.$/u);
  expect(jsonc?.why).toMatch(/This run: a different answer\.$/u);
});

it("describes a different answer the record already explains, instead of a bare differs", () => {
  const host = "python 3.14 json_repair 0.64.10";
  const runs = ratesOf(
    new Map([[host, [{ json_repair: { unquoted: "answer differs" } }] as const]]),
    1,
  );
  const absent = cell(auditRates(sample(runs)), host, "unquoted", "json_repair")?.absent;
  expect(absent?.kind).toBe("answer differs");
  expect(absent?.why).toContain('Returns numbers as strings ("id": "0")');
});

it("keeps what a run saw in a rejected cell beside its shared reason, through reload", () => {
  // A bare "answer differs" left the reader asking how; the observation must survive the audit
  // and a saved reload, and stay out of `why`, which every view folds cells by.
  const host = "bun 1.4.5";
  const name = "partial-json-repair";
  const seen = '$[0].id: source 0, got "0"';
  const runs = ratesOf(
    new Map([
      [
        host,
        [{ [name]: { clean: { verdict: "answer differs", seen }, jsonl: "call failed" } }] as const,
      ],
    ]),
    1,
  );
  const saved = auditRates(structuredClone(auditRates(sample(runs))));
  const clean = cell(saved, host, "clean", name)?.absent;
  expect([clean?.kind, clean?.seen]).toEqual(["answer differs", seen]);
  expect(clean?.why).not.toContain(seen);
  expect(cell(saved, host, "jsonl", name)?.absent?.seen).toBeUndefined();
});

it("withholds a plausible cached median when a fork vanished or contradicts the samples", () => {
  const host = "bun 1.4.5";
  const name = "JSON.parse";
  for (const samples of [
    undefined,
    [5, 5],
    [null, null, null],
    [1, 2, 3],
    [5, -1, 5],
    [5, { rate: 5, frames: 1 }, 5],
  ]) {
    const rowData = { job: "clean", name, rate: 5, ...(samples && { samples }) };
    const raw = { ...sample({ [host]: [rowData] }), scheduled: [host], forks: 3 };
    const saved = auditRates(raw);
    const row = cell(auditRates(structuredClone(saved)), host, "clean", name);
    expect(row?.rate).toBeNull();
    expect(row?.samples).toEqual(samples);
    expect(saved.gaps[host + " clean " + name]).toBeTruthy();
  }
});

it("withholds a rate from a host that cannot load the reader", () => {
  const s = auditRates(sample({ chromium: [{ name: "Bun.JSON5", job: "clean", rate: 50 }] }));
  expect(cell(s, "chromium", "clean", "Bun.JSON5")?.rate).toBeNull();
  expect(s.gaps["chromium clean Bun.JSON5"]).toBeTruthy();
});

// A verdict's short word stands alone in a matrix cell. If it is another verdict's name, label or
// short word, the reader sees one cause where there are two: `refused`, a second verdict for "no
// answer", once showed "call failed". One fact takes one verdict (`verdicts.ts`).
it("each verdict's short word names only that verdict", () => {
  const entries = Object.entries(VERDICTS);
  for (const [key, { short }] of entries)
    for (const [other, o] of entries)
      if (other !== key)
        expect([other, o.short, o.label.toLowerCase()], `${key} short "${short}"`).not.toContain(
          short.toLowerCase(),
        );
});
