import { expect, test } from "bun:test";
import { matchesFile, matchesRecord } from "../../scripts/rust/benchmark-answer";
import { damagedBenchmark } from "../../scripts/rust/damaged-benchmark";

test("a complete repair has the same contract with either source carrier", () => {
  const target = { ok: true, complete: true, value: { Σ: 1 } };
  for (const complete of [true, false, undefined]) {
    const record = {
      job: "ours-repair:file/control",
      expected: JSON.stringify(target),
      actual: JSON.stringify({ ok: true, complete, value: String.raw`{"\u03a3":1.0}` }),
    };
    expect(matchesRecord(record)).toBe(complete === true);
    expect(matchesFile({ ...record, expected: null }, target.value)).toBe(complete === true);
  }
});

test("repair peers owe decoded JSON even when their API returns only text", () => {
  const input = "[/* example */{name:'Σ',},]";
  for (const peer of ["llm_json-repair", "jsonrepair-rs"]) {
    const check = (value: string) =>
      damagedBenchmark(peer + ":file/json5-structure", input, JSON.stringify({ ok: true, value }))
        ?.matched;
    expect(check(String.raw`[{"name":"\u03a3"}]`)).toBe(true);
    expect(check('[{"name":"σ"}]')).toBe(false);
    expect(check('[{"name":0,"name":"Σ"}]')).toBe(false);
    expect(check('[{"name":"Σ",}]')).toBe(false);
  }
});

test("sorted output must keep nested key order and exact IDs across decimal spellings", () => {
  const check = (text: string) =>
    matchesRecord({
      job: "ours-write-sorted:ladder/65536",
      expected: JSON.stringify('{"a":{"10":1,"2":9007199254740993}}'),
      actual: JSON.stringify(text),
    });
  expect(check('{"a":{"10":1.0,"2":9007199254740993}}')).toBe(true);
  expect(check('{"a":{"2":9007199254740993,"10":1}}')).toBe(false);
  expect(check('{"a":{"10":1,"2":9007199254740992}}')).toBe(false);
  expect(check('{"a":{"10":0,"10":1,"2":9007199254740993}}')).toBe(false);
});

test("a call that changes the file stays unchecked when its binary names no target", () => {
  const source = { b: 1, a: 2 };
  for (const [job, actual] of [
    ["ours-write-sorted:file/control", JSON.stringify(JSON.stringify({ a: 2, b: 1 }))],
    ["ours-edit-change:file/control", JSON.stringify({ ok: true, value: { ...source, c: 3 } })],
  ] as const)
    expect(matchesFile({ job, actual, expected: null }, source)).toBeUndefined();
  // A call that returns the file itself is still judged against the file.
  const read = { job: "ours-str:file/control", expected: null };
  const answer = (value: object) => JSON.stringify({ ok: true, value, complete: true });
  expect(matchesFile({ ...read, actual: answer(source) }, source)).toBe(true);
  expect(matchesFile({ ...read, actual: answer({ b: 1 }) }, source)).toBe(false);
});

test("a writer must honor layout even when key order and value match", () => {
  const tree = { a: "a b", b: [1] };
  const compact = JSON.stringify(tree);
  const pretty = JSON.stringify(tree, null, 2);
  for (const [mode, right, wrong] of [
    ["write-only", compact, pretty],
    ["write-pretty-only", pretty, compact],
  ] as const) {
    const accepts = (value: string) =>
      matchesRecord({
        job: "ours-" + mode + ":file/control",
        expected: JSON.stringify({ ok: true, value: tree }),
        actual: JSON.stringify({ ok: true, value }),
      });
    expect(accepts(right)).toBe(true);
    expect(accepts(wrong)).toBe(false);
  }
});

test("repair must preserve every record and the cut even at equal counts", () => {
  const cut = { path: [1, "n"], kind: "number" };
  const value = [{ n: 9 }, { n: 5 }];
  const result = { ok: true, complete: false, cut, value };
  const check = (text: string, path = cut.path) =>
    matchesRecord({
      job: "ours-repair:cut/65536",
      expected: JSON.stringify(result),
      actual: JSON.stringify({ ...result, cut: { ...cut, path }, value: text }),
    });
  expect(check(JSON.stringify(value))).toBe(true);
  expect(check('[{"n":9},{"n":9}]')).toBe(false);
  expect(check(JSON.stringify(value), [0, "n"])).toBe(false);
  expect(check("[] trailing")).toBe(false);
});

test("converted numbers keep 64-bit integers and round larger magnitudes to doubles", () => {
  const check = (source: string, result: string) =>
    matchesRecord({
      job: "ours-converted:file/control",
      expected: '{"ok":true,"value":' + source + "}",
      actual: '{"ok":true,"value":' + result + "}",
    });
  expect(check("18446744073709551615", "18446744073709551614")).toBe(false);
  expect(check("-9223372036854775808", "-9223372036854775807")).toBe(false);
  expect(check("18446744073709551617", "1.8446744073709552e19")).toBe(true);
  expect(check("-9223372036854775809", "-9.223372036854776e18")).toBe(true);
  expect(check("18446744073709551617", "1.8446744073709556e19")).toBe(false);
});

test("adjacent integer IDs must stay distinct across the benchmark boundary", () => {
  const expected = '{"ok":true,"value":9007199254740993}';
  const job = "ours-converted:file/jiter-bigints_array";
  expect(matchesRecord({ job, expected, actual: expected })).toBe(true);
  expect(matchesRecord({ job, expected, actual: '{"ok":true,"value":9007199254740992}' })).toBe(
    false,
  );
});
