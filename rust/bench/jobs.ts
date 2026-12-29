// SPDX-License-Identifier: Apache-2.0
import { peerRatio, resultOf } from "./candidates";

export const rustBench = "rust/bench/insn.ts";
export const wholeBench = "bench/whole-routes.ts";
export const internalBench = "bench/primitives.bench.ts";
export const unjudged = "unjudged benchmark";
export const repeatedDeclaration = "repeated benchmark declaration";
const control = "internal benchmark control";
const outcome = { matched: "benchmark outcome matched", differs: "benchmark outcome differs" };
const value = { matched: "benchmark value matched", differs: "benchmark value differs" };

// Archive spellings identify different evidence. The declared call selects
// the contract, so changing a label cannot turn a control into a delivery.
const judgments = (file: string) => (file === wholeBench ? value : outcome);
export const judgment = (file: string, matched: boolean) =>
  judgments(file)[matched ? "matched" : "differs"];
export const unanswered = (file: string) => (file === internalBench ? control : unjudged);
export const isReplayKind = (kind: string) =>
  kind === control ||
  kind === unjudged ||
  kind === repeatedDeclaration ||
  kind.startsWith("benchmark outcome") ||
  kind.startsWith("benchmark value");

export function judged({ file, kind }: Job) {
  const { matched, differs } = judgments(file);
  return file === internalBench ? kind === control : kind === matched || kind === differs;
}

// A feature changes the executable even when both calls use identical input bytes.
const variant = /^([^:+]+)\+([a-z0-9-]+)(:.*)?$/su;
export const buildVariant = (spec: string) => variant.exec(spec)?.[2] ?? "";
export const plain = (spec: string) => spec.replace(variant, "$1$3");

// Extended is another input set for the default executable. Lean is a separate binary.
export const executable = (suite: string) => (suite === "extended" ? "default" : suite);

export type ComparisonField = {
  declarations: { main: string[]; extended: string[]; lean: string[] };
  candidates: Record<string, string[]>;
};

// Several comparisons can share a peer. Deduplicate execution only after
// retaining the group membership needed to interpret each observation.
export function instructionJobs({ declarations, candidates }: ComparisonField) {
  const builds: Record<string, string[]> = {};
  const extra = new Set(declarations.extended);
  const jobs = new Set([...declarations.main, ...extra]);
  for (const peers of Object.values(candidates)) for (const peer of peers) jobs.add(peer);
  for (const job of jobs) {
    const build = buildVariant(job) || (extra.has(job) ? "extended" : "default");
    (builds[build] ??= []).push(job);
  }
  return { ...builds, lean: declarations.lean };
}

export const jobKey = (file: string, job: unknown, build = "default") =>
  JSON.stringify([file, executable(build), job]);

export type Job = { file: string; job: string | (string | number)[]; build?: string; kind: string };

// Neither the first nor the last delivery can settle a duplicated call.
// Keep the raw records separate so the discrepancy remains inspectable.
export function replayIndex<T extends Job>(jobs: readonly T[], file?: string) {
  const answers = new Map<string, T | null>();
  for (const answer of jobs) {
    if (file !== undefined && answer.file !== file) continue;
    const key = jobKey(answer.file, answer.job, answer.build);
    answers.set(key, answers.has(key) ? null : answer);
  }
  return answers;
}

// Equal counts do not detect a duplicate replacing a peer. Order follows cost.
export function samePeers(peers: string[] | undefined, entries: readonly { name: string }[]) {
  const expected = new Set(peers);
  return (
    peers !== undefined &&
    entries.length === expected.size &&
    entries.every(({ name }) => expected.delete(name))
  );
}

// A replay may veto a cost but cannot turn an unchecked counter into a checked delivery.
// Keep the rejection beside the raw measurement, including for archives predating revision stamps.
export function costEvidence(
  jobs: readonly Job[],
  candidates: ComparisonField["candidates"],
  costs: string,
  replay?: string,
  incompleteCache = false,
) {
  const answers = replayIndex(jobs, rustBench);
  return (spec: string, suite: string, measurement?: Parameters<typeof peerRatio>[1]) => {
    const changed = measurement !== undefined && !samePeers(candidates[spec], measurement.entries);
    const build = suite === "main" ? buildVariant(spec) || "default" : suite;
    const replayOf = (name: string) => answers.get(jobKey(rustBench, name, build));
    const answer = replayOf(spec);
    function rejection(name: string) {
      if (incompleteCache) return "Incomplete cost cache. Historical observation only.";
      if (changed) return "Peer group changed. Rebuild the comparison before ranking.";
      const row = replayOf(name);
      if (row === undefined) return "Missing replay for " + build;
      if (row === null) return "Duplicate replay answers";
      if (row.kind !== outcome.matched) return row.kind;
      if (replay === undefined || replay === "") return "Unknown replay revision";
      if (replay !== costs) return "Replay and cost revisions differ";
      return undefined;
    }
    const reason = rejection(spec);
    if (!measurement) return { answer, reason, status: "Not measured" };
    // Retain every cost and explain its exclusion beside the reader. A
    // missing rival cannot win or hide a slower, independently checked peer.
    const entries = measurement.entries.map((entry) => ({
      ...entry,
      result: resultOf(entry.name, entry.value),
      reason: entry.reason ?? rejection(entry.name),
    }));
    const current = { ...measurement, result: resultOf(spec, measurement.current), entries };
    const status = incompleteCache
      ? "Historical observation"
      : current.result.verdict === "checked" && reason !== undefined
        ? "Replay unverified"
        : current.result.label;
    return {
      answer,
      reason,
      current,
      status,
      ratio: reason === undefined ? peerRatio(spec, current) : undefined,
    };
  };
}
