import { expect, test } from "bun:test";
import { damagedBenchmark } from "../../scripts/rust/damaged-benchmark";
import {
  assess,
  jobSubject,
  peerRatio,
  reduction,
  candidates,
  checkedJob,
  checkedText,
  replayedText,
  sameAnswer,
  checkedReport,
  comparableRuns,
  observedCalls,
  repeatBatches,
  resultOf,
  sameObservation,
  cheaperPeers,
} from "./candidates";
import { exactPair, measurementKeys, profile } from "./profile";

test("a feed-size comparison requires the size used by the measured loop", () => {
  const row = "ours-stream:transcript/32768";
  const recorded = {
    subject: "ours-stream",
    adapter: "stream",
    case: "transcript/32768",
    calls: 2,
    bytes: 32770,
    nanos: 153959,
    allocs: 26,
    allocated: 183704,
  };
  const old = JSON.stringify(recorded);
  expect(() => profile(old, row, 4)).toThrow(/feed/u);
  const delivery = { ...recorded, feed: 4 };
  const small = JSON.stringify(delivery);
  expect(() => profile(small, row, 4096)).toThrow(/feed/u);
  expect(() => profile(small, row, 4)).toThrow(/answer/u);
  const measured = { ...delivery, answer: 1, ok: true };
  expect(() => profile(JSON.stringify(measured), row, 4)).toThrow(/loop/u);
  const timed = JSON.stringify({ ...measured, loopInsn: 43200, loopCycles: 19800 });
  expect(profile(timed, row, 4).calls).toBe(2);
  expect(profile(old, row).calls).toBe(2);
});

test("a feature comparison cannot silently drop a view", () => {
  const spec = "ours-view:ladder/65536@4096";
  const full = { insn: 300, ok: true, answer: 18 };
  expect(comparableRuns(full, { ...full, answer: 17 }, "lean", spec)).toBe(false);
  expect(comparableRuns(full, { ...full, adapter: "view" }, "lean", spec)).toBe(true);
});

test("calibration checks delivery but its clock cannot change instruction cost", async () => {
  const attempts: (number | undefined)[] = [];
  let pilotAnswer = 4;
  const run = (limit?: number) => {
    attempts.push(limit);
    const calls = limit ?? 20;
    return Promise.resolve({
      calls,
      ok: true,
      answer: limit === undefined ? pilotAnswer : 4,
      retired: 500 + calls * (limit === undefined ? 107 : 100),
      cycles: 1000 + calls * 80,
    });
  };
  const first = await exactPair(run);
  expect(first).toMatchObject({ insn: 100, cyc: 80, ok: true });
  expect(await exactPair(run, first.pairCalls)).toEqual(first);
  expect(attempts).toEqual([undefined, 20, 60, 20, 60]);
  pilotAnswer = 5;
  expect((await exactPair(run)).ok).toBe(false);
});
import { type Counts, floorOf, jobOf } from "./floors";
import { costEvidence, judged, rustBench } from "./jobs";

test("a conflicting replay vetoes an otherwise eligible cost only on its own build", () => {
  const spec = "ours-skip:x@4096";
  const current = { ok: true, wholeSkip: true, bytes: 10, answer: 1, spread: 0, insn: 10 };
  const row = {
    current,
    disputed: false,
    entries: [{ name: "jiter-skip:x@4096", value: current }],
  };
  const match = { file: rustBench, job: spec, build: "default", kind: "benchmark outcome matched" };
  const conflict = { ...match, kind: "benchmark outcome differs" };
  const lean = { ...conflict, build: "lean" };
  const peer = { ...match, job: "jiter-skip:x@4096" };
  const field = { [spec]: [peer.job] };
  const reassigned = { [spec]: ["serde_json-skip:x@4096"] };
  expect(
    costEvidence([match, peer], reassigned, "a", "a")(spec, "main", row).ratio,
  ).toBeUndefined();
  // Replacing a peer's answer can preserve every job key and count.
  // A real disagreement settles coverage but must still veto ranking.
  expect(judged(conflict)).toBe(true);
  for (const kind of ["internal benchmark control", "benchmark value matched"]) {
    const substituted = { ...peer, kind };
    expect(judged(substituted)).toBe(false);
    expect(
      costEvidence([match, substituted], field, "a", "a")(spec, "main", row).ratio,
    ).toBeUndefined();
  }
  expect(costEvidence([lean, match, peer], field, "a", "a")(spec, "main", row).ratio).toBe(1);
  expect(
    costEvidence([match, peer], field, "a", "a", true)(spec, "main", row).ratio,
  ).toBeUndefined();
  for (const peers of [
    [],
    [peer, peer],
    [{ ...peer, kind: conflict.kind }],
    [{ ...peer, kind: "unjudged benchmark" }],
  ])
    expect(
      costEvidence([match, ...peers], field, "a", "a")(spec, "main", row).ratio,
    ).toBeUndefined();
  for (const jobs of [
    [lean],
    [match, conflict],
    [conflict],
    [{ ...match, job: "ours-skip:x@16" }],
  ]) {
    expect(costEvidence([...jobs, peer], field, "a", "a")(spec, "main", row).ratio).toBeUndefined();
  }
  expect(costEvidence([match, peer], field, "a", "b")(spec, "main", row).ratio).toBeUndefined();
  expect(costEvidence([match, peer], field, "a", "b")(spec, "main", row).status).toBe(
    "Replay unverified",
  );
});

test("the work to reach an early answer stays fixed when the input grows", () => {
  const first = {
    bytes: 512,
    roots: 1,
    containers: 5,
    strings: 4,
    keys: 4,
    scalars: 8,
    stringBytes: 240,
    repairs: 0,
    feeds: 1,
    indexEnd: 380,
    matches: 1,
  };
  const more = { ...first, bytes: 65536, keys: 1024, scalars: 8192 };
  const work = (job: string, c: Counts) => {
    const model = floorOf("ours-" + job + ":ladder/65536", c, true);
    if (!model) throw new Error("Missing model for " + job);
    return model.perByte;
  };
  for (const suffix of ["", "-text"]) {
    const path = "path-index" + suffix;
    expect(work(path, first)).toBeGreaterThan(0);
    expect(work(path, more)).toBe(work(path, first));
    const search = "search-rare" + suffix;
    expect(work(search, more)).toBeGreaterThan(work(search, first));
    expect(work(search, more)).toBe(work(search, { ...more, keys: 10, scalars: 1 }));
    expect(work(search, { ...more, matches: 0 })).toBeLessThan(work(search, more));
  }
  expect(work("iter", more)).toBeGreaterThan(work("iter", first));
  expect(work("repair", first)).toBe(work("iter", first));
  expect(work("repair", { ...first, repairs: 1 })).toBeGreaterThan(
    work("iter", first) + first.bytes,
  );
  expect(work("str", first)).toBeLessThan(work("str", { ...first, stringBytes: 2 }));
  expect(floorOf("ours-path-index:ladder/65536", { ...first, indexEnd: 999 })).toBeUndefined();
});

test("only comparable model ratios can order inspection", () => {
  const current = { insn: 12, bytes: 1, answer: 1, sourceMatch: true, ok: true, spread: 0 };
  const row = { spec: "ours:x", current, ours: 12, rival: 11, refused: false, disputed: false };
  for (const change of [
    { spread: undefined },
    { spread: NaN },
    { spread: 1 },
    { sourceMatch: undefined },
  ])
    expect(assess({ ...row, current: { ...current, ...change } }, 6, 3).score).toBeUndefined();
  expect(assess(row, 6, 3).score).toBe(6);
  for (const ours of [NaN, Infinity, 0])
    expect(assess({ ...row, ours }, 6, 3).score).toBeUndefined();
  for (const floor of [undefined, 0, NaN, 13, 11.5])
    expect(assess(row, floor, 3).score).toBeUndefined();
  expect(assess({ ...row, refused: true }, 6, 3).outcome).toBe("failed");
  expect(assess({ ...row, disputed: true }, 6, 3).score).toBeUndefined();
});

test("the baseline decides what a reduction proves", () => {
  const value = { ok: true, wholeSkip: true, insn: 10, spread: 0, bytes: 42, answer: 1 };
  const base = { name: "ours-skip:x", value };
  const fast = { ...base, value: { ...value, insn: 8 } };
  const peer = { ...fast, name: "jiter-skip:x" };
  expect(reduction(base, fast, ["a", "b"])?.label).toBe("Proven actual reduction");
  expect(reduction(base, peer)?.label).toBe("Proven possible reduction");
  expect(reduction(base, peer, ["a", "b"])).toBeUndefined();
  expect(reduction(base, fast, ["a", "a"])).toBeUndefined();
  expect(
    reduction(
      { ...base, value: { ...value, adapter: "parse" } },
      { ...fast, value: { ...fast.value, adapter: "get" } },
      ["a", "b"],
    ),
  ).toBeUndefined();
  expect(
    comparableRuns(
      { ...value, parts: ["parse", "view"] },
      { ...value, parts: ["view", "parse"] },
      "revision",
      base.name,
    ),
  ).toBe(false);
});

test("one independent sample per unstable local side, including cache hits", () => {
  const spec = "ours-repair:dirty/32768";
  const first = { ok: true, insn: 100, spread: 0.006 };
  const schedule = (change: Partial<typeof first> & { initialSpread?: number }) => [
    ...repeatBatches(
      [spec],
      (_, side) => (side === "A" ? { ...first, ...change } : { ...first, spread: 0 }),
      false,
    ),
  ];
  expect(schedule({})).toEqual([[{ spec, side: "A" }]]);
  expect(schedule({ initialSpread: first.spread })).toEqual([]);
  expect(schedule({ ok: false })).toEqual([]);
  expect(schedule({ spread: 0.005 })).toEqual([]);
});

test("a repeated copy can bring its base into the noise band, even across a restart", () => {
  const spec = "port-yy:cjk/32768";
  const a = { insn: 100 };
  const b: { insn: number; spread?: number } = { insn: 110 };
  const pending = () => repeatBatches([spec], (_, side) => (side === "A" ? a : b), false);
  const running = pending();
  expect(running.next().value).toEqual([{ spec, side: "B" }]);
  Object.assign(b, { insn: 101, spread: 0 });
  const base = [{ spec, side: "A" as const }];
  expect(running.next().value).toEqual(base);
  expect(pending().next().value).toEqual(base);
  Object.assign(a, { spread: 0 });
  expect(running.next().done).toBe(true);
  expect(pending().next().done).toBe(true);
  const checked = { insn: 10, bytes: 42, ok: true, sourceMatch: true, answer: 1 };
  expect([
    ...repeatBatches(
      ["ours:cut"],
      (_, side) => (side === "A" ? { ...checked, insn: 20 } : checked),
      false,
    ),
  ]).toEqual([
    [
      { spec: "ours:cut", side: "A" },
      { spec: "ours:cut", side: "B" },
    ],
  ]);
});

test("copy groups and floors preserve raw versus converted numbers", () => {
  const calls = ["port-yy", "ours", "ours-converted"].map((name) => ({
    spec: name + ":x",
    current: { insn: 10 },
    refused: false,
    disputed: false,
  }));
  const groups = observedCalls(calls);
  // The converting call has no second implementation, so it stands in no group.
  expect(groups).toHaveLength(1);
  expect(groups[0]).toContain("port-yy:x");
  expect(groups[0]).not.toContain("ours-converted:x");
  expect(jobOf("ours-converted:x")).toBe("converted");
  expect(jobOf("port-yy:x")).toBe("parse");
  for (const suffix of [":cut/65536", "+feature:cut/65536@16", ""]) {
    expect(jobSubject("port-yy" + suffix)).toBe("ours" + suffix);
    expect(jobSubject("port-yy-typed-struct" + suffix)).toBe("ours-typed-struct" + suffix);
  }
});

test("a slow copy adds a cost, a different delivery cannot join its group", () => {
  const call = (spec: string, insn: number) => ({
    spec,
    current: { insn },
    refused: false,
    disputed: false,
  });
  const rows = observedCalls([
    call("port-yy-skip:x", 20),
    call("ours-skip:x", 15),
    call("ours-skip:x@1", 1),
    call("ours-skip+other:x", 2),
    { ...call("port-yy-skip:x", 10), disputed: true },
  ]);
  expect(rows).toHaveLength(1);
  expect(rows[0]).toContain(
    "port-yy-skip:x 10.00 disputed | ours-skip:x 15.00 | port-yy-skip:x 20.00",
  );
});

test("adapter changes invalidate both measurements, parser changes only ours", () => {
  const tree = "a\trust/crates/parser.rs\0b\trust/bench/src/trees.rs\0";
  const keys = (files = tree, flags = "", pins = "one") =>
    measurementKeys(files, flags, pins, "rust/bench/best.json");
  const original = keys();
  const changed = keys(tree.replace("a\t", "c\t"));
  expect(changed.rival).toBe(original.rival);
  expect(changed.ours).not.toBe(original.ours);
  for (const other of [
    keys(tree.replace("b\t", "c\t")),
    keys(tree, "all"),
    keys(tree, "", "two"),
  ]) {
    expect(other.ours).not.toBe(original.ours);
    expect(other.rival).not.toBe(original.rival);
  }
  expect(keys(tree + "d\trust/bench/best.json\0")).toEqual(original);
});

test("the same rival observation faces the current recovery, even on a cache hit", () => {
  const row = { subject: "jiter", case: "cut", calls: 1, ok: true, answer: 1 };
  const read = (leaves: number | null, exact: boolean | null) =>
    profile(JSON.stringify({ ...row, leaves, exact }), "jiter:cut");
  const observation = read(2, null);
  const compare = (current: number | null) =>
    candidates(
      "ours:cut",
      { insn: 10, ...observation, recovery: undefined },
      ["jiter:cut"],
      () => ({ ...observation, insn: 5 }),
      "unchecked",
      () => current,
    );
  expect(compare(2).cheapest).toBeUndefined();
  expect(compare(2).entries[0]?.conflict).toBe(false);
  for (const current of [1, 3, null]) {
    const result = compare(current);
    expect(result.cheapest).toBeUndefined();
    expect(result.entries[0]?.conflict).toBe(true);
  }
  expect(sameObservation(observation, read(1, null))).toBe(false);
  expect(sameObservation(observation, read(2, true))).toBe(false);
  expect(read(null, null).ok).toBe(false);
  expect(read(0, null).ok).toBe(true);
  expect(read(2, false).ok).toBe(false);
  expect(() => profile(JSON.stringify({ ...row, leaves: 1 }), "jiter:cut")).toThrow();
});

test("a profile cannot borrow identity, counters or delivery from a different call", () => {
  const row = "ours:large";
  const out = JSON.stringify({
    subject: "ours",
    case: "large",
    adapter: "parse",
    answer: 1,
    ok: true,
    calls: 8,
  });
  expect(() => profile(out, "ours:small")).toThrow();
  expect(() => profile(out + out, row)).toThrow();
  const result = profile(out, row);
  expect(result.adapter).toBe("parse");
  expect(sameObservation(result, { ...result, adapter: "get" })).toBe(false);
  expect(sameObservation(result, { ...result, deliveredBy: "yy" })).toBe(false);
  expect(sameObservation(result, { ...result, bytes: 42 })).toBe(false);
});

test("decoded JSON decides repair comparisons across spellings and revisions", () => {
  const name = "ours-repair:file/json5-valid";
  const input = String.raw`{sig\u03A3ma:"Σ"}`;
  const entry = (text: string) => {
    const actual = JSON.stringify({ ok: true, value: text, complete: true });
    const sourceMatch = damagedBenchmark(name, input, actual)?.matched;
    return {
      name,
      value: {
        ok: true,
        answer: Buffer.byteLength(text),
        bytes: Buffer.byteLength(input),
        sourceMatch,
        insn: 300,
        spread: 0,
      },
    };
  };
  const before = entry('{"sigΣma":"Σ"}');
  const after = entry(String.raw`{"sig\u03A3ma":"\u03a3"}`);
  expect(before.value.sourceMatch).toBe(true);
  expect(after.value.sourceMatch).toBe(true);
  after.value.insn = 100;
  expect(reduction(before, after, ["a", "b"])).toBeDefined();
  const record = { answer: before.value.answer, textJob: checkedText(name, before.value) };
  expect(sameAnswer(record, name, after.value)).toBe(true);
  expect(sameAnswer({ answer: record.answer }, name, after.value)).toBe(false);
  expect(sameAnswer({ answer: record.answer }, name, before.value)).toBe(false);
  const legacy = { commit: "12345678", adapter: "repair", answer: before.value.answer };
  const measured = { ...before.value, adapter: "repair" };
  const replay = (change: Partial<typeof measured>) =>
    replayedText(name, legacy, "12345678", { ...measured, ...change });
  expect(replay({})).toBe(record.textJob);
  expect(replayedText(name, legacy, "12345679", measured)).toBeUndefined();
  expect(replay({ adapter: "other" })).toBeUndefined();
  expect(replay({ answer: after.value.answer })).toBeUndefined();
  expect(replay({ sourceMatch: false })).toBeUndefined();
  expect(replay({ ok: false })).toBeUndefined();
  expect(
    comparableRuns({ ...before.value, sourceMatch: undefined }, before.value, "revision", name),
  ).toBe(false);
  expect(sameAnswer(record, name, { ...after.value, sourceMatch: undefined })).toBe(false);
  expect(sameAnswer(record, name, { ...before.value, sourceMatch: false })).toBe(false);
  const peer = "llm_json-repair:file/json5-valid";
  const field = candidates(name, before.value, [peer], () => after.value, "count");
  expect(field.cheapest?.name).toBe(peer);
  const other = "jsonrepair-rs:file/json5-valid";
  const mixed = candidates(
    name,
    before.value,
    [peer, other],
    (job) => (job === peer ? after.value : { ...after.value, sourceMatch: false, insn: 1 }),
    "count",
  );
  expect(mixed.conflict).toBe(true);
  expect(mixed.disputed).toBe(false);
  const reports = checkedReport([{ spec: name, current: before.value, ...mixed }]);
  expect(reports.join(" ")).toContain(peer);
  expect(reports.join(" ")).not.toContain(other);
  expect(peerRatio(name, { ...mixed, current: before.value })).toBe(3);
  for (const bad of [
    String.raw`{"sig\\u03A3ma":"Σ"}`,
    '{"sigσma":"Σ"}',
    '{"sigΣma":0,"sigΣma":"Σ"}',
  ]) {
    const wrong = entry(bad);
    wrong.value.insn = 100;
    expect(wrong.value.sourceMatch).toBe(false);
    expect(sameAnswer(record, name, wrong.value)).toBe(false);
    expect(reduction(before, wrong, ["a", "b"])).toBeUndefined();
  }
});

test("a reader switch can be compared but a cheaper partial result cannot", () => {
  const a = { insn: 300, ok: true, bytes: 42, answer: 3, deliveredBy: "yy" };
  const b = { ...a, insn: 100, deliveredBy: "borrowed text" };
  expect(comparableRuns(a, b, "revision", "ours:x")).toBe(true);
  expect(
    comparableRuns({ ...a, adapter: "parse" }, { ...b, adapter: "get" }, "revision", "ours:x"),
  ).toBe(false);
  for (const change of [{ answer: 2 }, { ok: false }, { bytes: undefined }]) {
    expect(comparableRuns(a, { ...b, ...change }, "revision", "ours:x")).toBe(false);
  }
});

test("source evidence travels with the call and only compares the same delivery", () => {
  const value = { ok: true, sourceMatch: true, bytes: 10, answer: 1, insn: 10 };
  const job = checkedJob("ours:cut", value);
  expect(checkedJob("ours-view:cut@16", value)).toBeUndefined();
  const verified = { ...value, sourceMatch: "prefixes" as const };
  expect(checkedJob("ours-view:cut@16", verified)).toBeDefined();
  const read = "ours-read-view:transcript/1024@16";
  expect(checkedJob(read, value)).toBeUndefined();
  expect(checkedJob(read, verified)).toBeDefined();
  expect(checkedJob(read, verified)).not.toBe(checkedJob("ours-view:transcript/1024@16", verified));
  expect(checkedJob("ours:cut@16", verified)).toBeUndefined();
  expect(job).toContain("recovered tree");
  expect(checkedJob("jsonrepair-rs-parse:cut", value)).toBe(job);
  for (const role of ["ours-reported", "ours-repair", "ours-view", "ours-span"])
    expect(checkedJob(role + ":cut", value)).not.toBe(job);
  for (const sourceMatch of [false, undefined]) {
    const other = { ...value, sourceMatch };
    expect(sameObservation(value, other)).toBe(false);
    expect(checkedJob("ours:cut", other)).toBeUndefined();
  }
});

test("a slower copy, a missing repeat or a different case cannot prove savings", () => {
  const skip = { ok: true, wholeSkip: true, bytes: 10, answer: 1, spread: 0, insn: 10 };
  const rival = { name: "yyjson-skip:x", value: { ...skip, insn: 8 } };
  const slow = { spec: "port-yy-skip:x", current: skip, entries: [rival] };
  // Selecting the upstream implementation first must not reverse the saving.
  expect(
    checkedReport([
      { spec: rival.name, current: rival.value, entries: [{ name: slow.spec, value: skip }] },
    ]),
  ).toEqual(checkedReport([slow]));
  const fast = { spec: "port-yy-skip:x", current: { ...skip, insn: 7 }, entries: [rival] };
  expect(checkedReport([slow, fast])).toHaveLength(1);
  expect(peerRatio(slow.spec, { ...slow, disputed: false })).toBe(1.25);
  expect(peerRatio(slow.spec, { ...slow, disputed: true })).toBeUndefined();
  expect(
    peerRatio(slow.spec, { ...slow, disputed: false, current: { ...skip, spread: undefined } }),
  ).toBeUndefined();
  const separate = checkedReport([slow, { ...fast, spec: "ours-skip:x" }]);
  expect(separate).toHaveLength(3);
  expect(separate[1]).toContain("isolated copy");
  expect(separate[1]).toContain("10.00");
  expect(separate[1]).toContain("8.00");
  expect(checkedReport([slow])[1]).toContain("20.00%");
  const failed = { ...skip, recovery: { leaves: 1, exact: false } };
  expect(checkedReport([{ ...slow, current: failed }])).toHaveLength(0);
  expect(checkedJob("ours:x", skip)).toBeUndefined();
  const unstable = { ...fast, current: { ...fast.current, spread: undefined } };
  expect(checkedReport([slow, unstable])[1]).toContain("20.00%");
  expect(checkedReport([{ ...slow, disputed: true }])).toHaveLength(0);
  expect(
    checkedReport([{ ...slow, entries: [{ ...rival, reason: "different delivery" }] }]),
  ).toHaveLength(1);
  for (const change of [
    { wholeSkip: false },
    { recovery: failed.recovery },
    { spread: undefined },
    { spread: 0.1 },
    { bytes: 9 },
  ]) {
    expect(
      checkedReport([{ ...slow, entries: [{ ...rival, value: { ...rival.value, ...change } }] }]),
    ).toHaveLength(1);
  }
  expect(checkedReport([{ ...slow, spec: "port-yy-skip:y" }])).toHaveLength(1);
});

test("a cheaper incomplete read loses even when the complete peer is not the origin", () => {
  const full = { wholeSkip: true, ok: true, bytes: 42, spread: 0 };
  const field = new Map([
    ["yyjson-skip:case", { ...full, insn: 12, answer: 2 }],
    ["jiter-skip:case", { ...full, insn: 8, answer: 2 }],
    ["partial", { ...full, insn: 4, answer: 1 }],
    ["missing", { ...full, insn: 2, answer: undefined }],
  ]);
  const result = candidates(
    "port-yy-skip:case",
    { ...full, insn: 10, answer: 2 },
    [...field.keys()],
    (name) => {
      const peer = field.get(name);
      if (!peer) throw new Error(name);
      return peer;
    },
    "count",
  );
  expect(result.cheapest?.name).toBe("jiter-skip:case");
  expect(result.origin?.name).toBe("yyjson-skip:case");
  expect(result.entries.filter((entry) => entry.conflict).map((entry) => entry.name)).toEqual([
    "partial",
  ]);
  expect(result.entries.find((entry) => entry.name === "partial")?.reason).toBeDefined();
  expect(result.entries).toHaveLength(field.size);
});

test("two missing answers cannot establish agreement", () => {
  const subject = { insn: 1 };
  const row = candidates("ours", subject, ["rival"], () => subject, "count");
  expect(row.refused).toBe(true);
  expect(row.cheapest).toBeUndefined();
});

test("failed observations cannot outrank a checked delivery", () => {
  const value = { insn: 10, answer: 1, ok: true };
  const noTree = { ...value, recovery: { leaves: null, exact: false }, ok: false };
  expect(resultOf("ours:x", noTree).label).not.toBe(
    resultOf("ours:x", { ...noTree, answer: 0 }).label,
  );
  const checked = { ...value, sourceMatch: true, bytes: 10, spread: 0 };
  for (const bad of [noTree, { ...noTree, answer: 0 }, { ...value, sourceMatch: false }]) {
    const compared = candidates(
      "ours:x",
      checked,
      ["bad:x", "jsonrepair-rs-parse:x"],
      (name) => (name === "bad:x" ? bad : { ...checked, insn: 20 }),
      "count",
    );
    expect(compared.cheapest?.name).toBe("jsonrepair-rs-parse:x");
    expect(compared.entries.find((entry) => entry.name === "bad:x")?.reason).toBeDefined();
  }
});

test("a rival that costs less is named, and why it is no proof yet", () => {
  const peer = (name: string, insn: number, more: object = {}) => ({
    name,
    value: { insn, ok: true, ...more },
    result: { verdict: "unverified", label: "", detail: "" },
    reason: "same delivery not established",
  });
  const row = (spec: string, insn: number, entries: object[]) => ({
    spec,
    current: { insn, ok: true },
    entries,
  });
  const rows = [
    row("ours-a:x", 300, [peer("b-a:x", 200), peer("c-a:x", 250)]),
    // One that failed, or answered otherwise than the source, leads nobody.
    row("ours-b:x", 100, [
      peer("b-b:x", 1, { ok: false }),
      peer("c-b:x", 2, { sourceMatch: false }),
    ]),
    row("ours-c:x", 700, [peer("b-c:x", 100)]),
    row("ours-d:x", 100, [peer("b-d:x", 100)]),
  ];
  const named = cheaperPeers(rows as unknown as Parameters<typeof cheaperPeers>[0]);
  expect(named.map(({ spec, times, name }) => [spec, times, name])).toEqual([
    ["ours-c:x", 7, "b-c:x"],
    ["ours-a:x", 1.5, "b-a:x"],
  ]);
  expect(named[0]?.reason).toBe("same delivery not established");
  // A rival known to do less stays in view and never hides one that does the same work.
  const lesser = (_: string, name: string) => (name === "b-a:x" ? "keeps less" : undefined);
  const told = cheaperPeers(rows as unknown as Parameters<typeof cheaperPeers>[0], lesser);
  expect(told.map(({ name, times, reason }) => [name, times, reason])).toEqual([
    ["b-c:x", 7, "same delivery not established"],
    ["b-a:x", 1.5, "does less: keeps less"],
    ["c-a:x", 1.2, "same delivery not established"],
  ]);
});

test("the least of many batches is one call's cost, and half of it is none", () => {
  const recorded = { subject: "ours", case: "x", calls: 1, bytes: 9, answer: 1, ok: true };
  const counted = JSON.stringify({ ...recorded, insn: 4491.8, cycles: 700.5 });
  expect(profile(counted, "ours:x").least).toEqual({ insn: 4491.8, cycles: 700.5 });
  expect(profile(JSON.stringify(recorded), "ours:x").least).toBeUndefined();
  expect(() => profile(JSON.stringify({ ...recorded, insn: 5 }), "ours:x")).toThrow(/incomplete/u);
});
