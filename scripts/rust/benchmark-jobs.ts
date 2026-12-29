// SPDX-License-Identifier: Apache-2.0
import {
  instructionJobs,
  type ComparisonField,
  internalBench,
  isReplayKind,
  jobKey,
  judged,
  repeatedDeclaration,
  replayIndex,
  rustBench,
  unjudged,
  wholeBench,
  type Job,
} from "../../rust/bench/jobs";
import type { Entry } from "./gap-records";

export const asyncBench = "bench/async.ts";

// Only enumerate names. The isolated source aliases keep reports usable
// after build cleanup without redirecting actual replay away from the package.
if (import.meta.main) {
  const { asyncWorkloadIds } = await import("../../bench/async-cases");
  const { asyncCells } = await import("../../bench/async-routes");
  console.log(
    JSON.stringify(asyncCells(asyncWorkloadIds).map(({ workload, route }) => [workload, route])),
  );
}

// Each runner enumerates its own declarations. Timing logs omit jobs that never ran.
export async function benchmarkJobs(field?: ComparisonField) {
  const standalone = [
    "bench/throughput.ts",
    ...Array.from(new Bun.Glob("bench/*.bench.ts").scanSync(".")).toSorted(),
  ].filter((file) => file !== internalBench);
  const files = [wholeBench, asyncBench, rustBench, internalBench, ...standalone];
  async function enumerate(file: string) {
    if (file === rustBench && field) return instructionJobs(field);
    const args =
      file === asyncBench
        ? ["--tsconfig-override", "tsconfig.typecheck.json", import.meta.path]
        : [file, "--jobs"];
    const child = Bun.spawn([process.execPath, ...args], { stderr: "inherit" });
    const raw = await new Response(child.stdout).text();
    if ((await child.exited) !== 0) throw new Error(`Cannot enumerate ${file} --jobs`);
    const result = JSON.parse(raw) as (string | (number | string)[])[] | Record<string, string[]>;
    return Array.isArray(result) ? { default: result } : result;
  }
  const inventories = await Promise.all(
    files.map(async (file) => {
      const groups = await enumerate(file);
      if (Object.keys(groups).length === 0) throw new Error("No benchmark builds from " + file);
      return Object.entries(groups).flatMap(([build, rows]) => {
        if (rows.length === 0) throw new Error(`No jobs from ${file} (${build})`);
        return rows.map((job) => ({ file, build, job }));
      });
    }),
  );
  // Every route, including in-process calls, must spend one declared key.
  const declared = new Map<string, (typeof inventories)[number][number]>();
  for (const group of inventories) {
    for (const request of group) {
      const key = jobKey(request.file, request.job, request.build);
      if (declared.has(key))
        throw new Error("Repeated benchmark declaration. Declare once: " + key);
      declared.set(key, request);
    }
  }
  function take(file: string, job: Job["job"], build = "default") {
    const key = jobKey(file, job, build);
    const request = declared.get(key);
    if (!request) throw new Error("Undeclared or repeated result " + key);
    declared.delete(key);
    return request;
  }
  return { declared, take, standalone };
}

// Reconcile at report generation too. A new combination can be absent
// from an archive even when each reader and workload occurs elsewhere.
export type { Job };
const missingReplay = "missing benchmark replay";
const duplicateReplay = "duplicate benchmark replay";

// A matched key can still point at another input. Use the job itself to
// check both adjacent archive records and indexed fixtures in saved pages.
export function usesFixture(answer: Job, fixture?: Entry) {
  const { file, job } = answer;
  if (!judged(answer) || (file !== wholeBench && file !== asyncBench)) return false;
  if (
    fixture?.file !== file ||
    !Array.isArray(job) ||
    (file === wholeBench
      ? fixture.count !== job[0] || fixture.name !== job[1]
      : fixture.workload !== job[0])
  )
    throw new Error(
      `Mismatched benchmark fixture for ${file} ${JSON.stringify(job)}. Rebuild the report from the matching input and delivery.`,
    );
  return true;
}

// Async archives store the two axes separately. Decode them at the boundary.
export function replayJob(row: Entry): Job | undefined {
  const { kind, file, route, workload, build } = row;
  if (!isReplayKind(kind)) return undefined;
  const job =
    row.job ?? (route !== undefined && workload !== undefined ? [workload, route] : undefined);
  if (file === undefined || job === undefined)
    throw new Error("Missing benchmark identity in " + file);
  return { kind, file, job, build: build ?? "default" };
}

export async function replayCoverage(answers: readonly Job[], field?: ComparisonField) {
  const { declared } = await benchmarkJobs(field);
  const missing: Job[] = [];
  const replayPending: Record<string, number> = {};
  // Older pages interleaved generated gaps with actual observations.
  const jobs: Job[] = [];
  for (const answer of answers) {
    if (answer.kind === missingReplay || answer.kind === duplicateReplay) continue;
    if (judged(answer) || answer.kind === unjudged || answer.kind === repeatedDeclaration) {
      jobs.push(answer);
      continue;
    }
    const observedKind = "observedKind" in answer ? answer.observedKind : answer.kind;
    const invalid = { ...answer, kind: "incompatible benchmark replay", observedKind };
    jobs.push(invalid);
  }
  const recorded = replayIndex(jobs);
  for (const [key, request] of declared) {
    const result = recorded.get(key);
    // Count each obligation once. A recorded refusal to judge is still a gap,
    // while a disagreement is a completed judgment.
    if (result && judged(result)) continue;
    const kind = result === null ? duplicateReplay : (result?.kind ?? missingReplay);
    if (!result) missing.push({ ...request, kind });
    replayPending[kind] = (replayPending[kind] ?? 0) + 1;
  }
  return { jobs, missing, replayPending };
}
