// SPDX-License-Identifier: Apache-2.0
import { isDeepStrictEqual } from "node:util";
import { subjectOf } from "../../bench/prior-art/inspection-scope";
import { buildVariant, rustBench } from "../../rust/bench/jobs";
import { jsonLines } from "./json-lines";
import { damagedBenchmark } from "./damaged-benchmark";
import { queryJudge } from "./source-selection";
import type { QueryBatch } from "./source-selection";
import { canonical } from "../corpus/canonical";
import { sourceData } from "./source-data";

export type BenchAnswer = {
  input?: string;
  job: string | string[];
  actual: string;
  expected: string | null;
  fixture?: string;
  query?: string;
};

/** Calls whose answer is all that `parse` tells: the value and whether it is complete. */
const WHOLE_PARSE: ReadonlySet<string> = new Set([
  "ours",
  "ours-str",
  "ours-walked",
  "ours-each",
  "ours-gather",
  "ours-converted",
  "ours-converted-walked",
  "ours-converted-each",
]);

// Pinned file targets come from the original bytes. Preserve exact tags
// on ordinary recovery, and compare the other engines' emitted digits.
export function matchesFile(answer: BenchAnswer, value: unknown) {
  // Repair carries the same completion as parse, but its value needs one more decode.
  const spec = String(answer.job);
  const subject = subjectOf(spec);
  // These calls change the source, so only the binary can say what they owe. An older one sends
  // no target: its answer stays unchecked, neither wrong nor a reason to lose the whole count.
  if (
    answer.expected === null &&
    (subject.includes("-edit-") || subject === "ours-write-sorted" || subject === "ours-exact")
  )
    return undefined;
  if (subject === "ours-repair") return matchesRecord(answer, { ok: true, value, complete: true });
  if (WHOLE_PARSE.has(subject) && !buildVariant(spec)) {
    const target = { ok: true, value, complete: true };
    // Two shortest decimals can denote the same double. Compare numbers
    // as values, retaining canonical markers for out-of-range integers.
    try {
      return isDeepStrictEqual(
        sourceData(answer.actual, { exact: false, nullPrototype: false }),
        target,
      );
    } catch (error) {
      if (error instanceof SyntaxError) return answer.actual === canonical(target);
      throw error;
    }
  }
  return matchesRecord(answer, { ok: true, value });
}

// The decoded value cannot show the layout the caller asked for. Walk the
// validated tokens.
function writerSpelling(text: string, subject: string) {
  const pretty = subject.endsWith("-pretty-only");
  let indented = false;
  let populated = false;
  for (const [token] of text.matchAll(
    /"(?:[^"\\]|\\.)*"(?:\s*:)?|\s+|[{}]|[a-z]+|-?\d+(?:\.\d+)?(?:[Ee][+-]?\d+)?/gu,
  )) {
    // Whitespace inside quoted data is invisible to the layout check.
    if (token.trim() === "") {
      if (!pretty) return false;
      if (token.includes("\n") && token.at(-1) !== "\n") indented = true;
      continue;
    }
    if (token !== "{" && token !== "}") populated = true;
  }
  // Empty containers and scalars need no line breaks.
  return !pretty || !populated || (!text.startsWith("{") && !text.startsWith("[")) || indented;
}

// Generated records carry a complete expectation including cuts.
// Compare all fields after decoding only successful repaired text.
export function matchesRecord(answer: BenchAnswer, expected?: object) {
  const spec = typeof answer.job === "string" ? answer.job : "";
  const subject = subjectOf(spec);
  const variant = buildVariant(spec);
  if (subject === "ours-exact" || variant === "arbitrary-precision") {
    if (answer.expected === null)
      throw new Error("Missing exact-number source for " + String(answer.job));
    const digits = (text: string) => sourceData(text, { exact: true, nullPrototype: false });
    const target = digits(answer.expected);
    return subject === "ours-exact"
      ? answer.actual === canonical(target)
      : isDeepStrictEqual(digits(answer.actual), target);
  }
  const decode = (text: string) => sourceData(text, { exact: false, nullPrototype: false });
  if (subject === "ours-write-sorted") {
    if (answer.expected === null) throw new Error("Missing sorted text for " + spec);
    const target = decode(answer.expected);
    const text = decode(answer.actual);
    if (typeof text !== "string" || typeof target !== "string") return false;
    // JS objects reorder integer keys and discard repeats. Preserve the token
    // sequence while comparing equivalent string and number spellings.
    const ordered = (json: string) => {
      JSON.parse(json);
      return json.replaceAll(/"(?:[^"\\]|\\.)*"|-?\d+(?:\.\d+)?(?:[eE][+-]?\d+)?/gu, (token) =>
        canonical(decode(token)),
      );
    };
    try {
      return ordered(text) === ordered(target);
    } catch (error) {
      if (error instanceof SyntaxError) return false;
      throw error;
    }
  }
  const actual = decode(answer.actual) as { ok: boolean; value: unknown } | null;
  if (actual === null) return false;
  if (
    (actual.ok && subject === "ours-repair") ||
    (subject.includes("-write-") && subject.endsWith("-only")) ||
    subject === "ours-write" ||
    subject === "serde_json-write" ||
    subject === "llm_json-repair" ||
    subject === "jsonrepair-rs"
  ) {
    if (typeof actual.value !== "string") return false;
    const text = actual.value;
    try {
      actual.value = decode(text);
    } catch {
      return false;
    }
    if (subject.endsWith("-only") && !writerSpelling(text, subject)) return false;
  }
  if (expected !== undefined) return isDeepStrictEqual(actual, expected);
  if (answer.expected === null) throw new Error("Missing file source for " + String(answer.job));
  let owed: unknown;
  try {
    owed = decode(answer.expected);
  } catch (error) {
    // The bench wrote this text itself, so the row's own target is wrong, not the reader.
    throw new Error("The bench owes unreadable JSON for " + spec, { cause: error });
  }
  return isDeepStrictEqual(actual, owed);
}

// Only the measured executable can vouch for a call. A missing row stays
// unchecked. Repeating a row cannot replace its first answer.
export async function measuredAnswers(binary: string, dir: string, jobs: string[]) {
  const pending = new Set(jobs);
  const results = new Map<string, boolean>();
  await benchmarkAnswers(
    rustBench,
    jobs,
    "default",
    dir,
    (answer, matched) => {
      if (typeof answer.job !== "string" || !pending.delete(answer.job))
        throw new Error("Unexpected or repeated delivery for " + String(answer.job));
      results.set(answer.job, matched);
    },
    binary,
  );
  return results;
}

export async function benchmarkAnswers(
  file: string,
  nativeJobs: string[],
  build: string,
  dir: string | undefined,
  accept: (answer: BenchAnswer, matched: boolean) => void,
  binary?: string,
) {
  const command =
    binary === undefined
      ? file === rustBench
        ? [
            "bun",
            "scripts/rust/cargo.ts",
            "run",
            "--quiet",
            "--locked",
            "--manifest-path",
            "rust/bench/Cargo.toml",
            "--profile",
            "conform",
            "--bin",
            "rust-prior-art",
            ...(build === "default" ? [] : ["--features", "feat-" + build]),
            "--",
            "answers",
            ...nativeJobs,
          ]
        : ["bun", file, "--answers"]
      : [binary, "answers", ...nativeJobs];
  const child = Bun.spawn(command, {
    stderr: "inherit",
    env: dir === undefined ? process.env : { ...process.env, BENCH_FILES: dir },
  });
  let fixture: string | undefined;
  let value: unknown;
  const checkQuery = queryJudge((text, target) => {
    try {
      return isDeepStrictEqual(sourceData(text, { exact: false, nullPrototype: false }), target);
    } catch (error) {
      if (error instanceof SyntaxError) return false;
      throw error;
    }
  });
  try {
    for await (const line of jsonLines(child.stdout)) {
      const answer = JSON.parse(line) as BenchAnswer | QueryBatch;
      if (!("hits" in answer) && typeof answer.actual !== "string")
        throw new Error("Missing observation in " + file);
      if (
        answer.fixture !== undefined &&
        dir !== undefined &&
        ("hits" in answer || typeof answer.expected !== "string")
      ) {
        if (
          !/^file\/[\w.-]+$/u.test(answer.fixture) ||
          !String(answer.job).endsWith(":" + answer.fixture)
        )
          throw new Error("Benchmark source does not match job " + String(answer.job));
        if (fixture !== answer.fixture) {
          fixture = answer.fixture;
          const text = await Bun.file(dir + "/" + fixture.slice(5) + ".json").text();
          value = sourceData(text, { exact: false, nullPrototype: false });
        }
        if ("hits" in answer) {
          const result = checkQuery(answer, value);
          if (result) accept(result, result.actual === result.expected);
        } else {
          const matched = matchesFile(answer, value);
          if (matched !== undefined) accept(answer, matched);
        }
      } else {
        if ("hits" in answer || typeof answer.expected !== "string")
          throw new Error("Missing target in " + file);
        const damage =
          file === rustBench && typeof answer.job === "string" && answer.input !== undefined
            ? damagedBenchmark(answer.job, answer.input, answer.actual)
            : undefined;
        if (damage) answer.expected = damage.expected;
        accept(
          answer,
          damage?.matched ??
            (file === rustBench ? matchesRecord(answer) : answer.actual === answer.expected),
        );
      }
    }
    if ((await child.exited) !== 0) throw new Error("Delivery failed for " + file);
  } finally {
    if (child.exitCode === null) child.kill();
  }
}
