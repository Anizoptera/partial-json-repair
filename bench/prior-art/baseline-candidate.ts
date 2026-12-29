// SPDX-License-Identifier: Apache-2.0

/** Bind measurements and requested review files to their exact tracked tree. */

import { spawnSync } from "node:child_process";
import { createHash } from "node:crypto";
import { existsSync, mkdirSync, readFileSync, writeFileSync } from "node:fs";
import { dirname, join } from "node:path";

type Candidate = { readonly state: string; readonly value: unknown };

// The state is the CONTENT of every tracked non-Markdown file as it sits on disk: each path with
// its blob hash, the worktree's where it differs from the index. Markdown is left out because no
// runner reads it, and a run lasts long enough that a guide or roadmap edit, or a commit of one,
// would otherwise void every measurement for a change that cannot move one; the commit id is left
// out for the same reason (a Markdown-only commit moves it). Committing code changes nothing here
// either, since the bytes on disk stay the same. Any code or data change still voids the run.
const MEASURED = [".", ":(exclude)*.md"];
const ROOT = join(import.meta.dirname, "..", "..");

const git = (root: string, ...args: string[]): string => {
  // From the repository root, so `.` in the pathspec is the whole tree wherever the run starts, and
  // without inherited GIT_* variables (a hook exports GIT_INDEX_FILE), so `root` alone names the tree.
  const env = Object.fromEntries(
    Object.entries(process.env).filter(([k]) => !k.startsWith("GIT_")),
  );
  const r = spawnSync("git", args, {
    cwd: root,
    env,
    encoding: "utf8",
    maxBuffer: 256 * 1024 * 1024,
  });
  if (r.status !== 0) throw new Error(`could not identify benchmarked tree: git ${args.join(" ")}`);
  return r.stdout;
};

/** The state of the tree at `root`; exported so a test can drive it on a scratch repository. */
export const stateOfTree = (root = ROOT): string => {
  const status = git(root, "status", "--porcelain=v1", "--untracked-files=all", "--", ...MEASURED);
  if (status.split("\n").some((line) => line.startsWith("?? ")))
    throw new Error(
      "commit or remove untracked files before measuring a reusable candidate: a runner could import one, so the result would describe code no commit holds",
    );
  const blobs = new Map<string, string>();
  for (const entry of git(root, "ls-files", "-s", "-z", "--", ...MEASURED).split("\0")) {
    const tab = entry.indexOf("\t");
    if (tab > 0) blobs.set(entry.slice(tab + 1), entry.slice(0, tab).split(" ")[1] ?? "");
  }
  const changed = git(root, "diff", "--name-only", "-z", "--", ...MEASURED)
    .split("\0")
    .filter(Boolean);
  const present = changed.filter((path) => existsSync(join(root, path)));
  const hashes =
    present.length > 0
      ? git(root, "hash-object", "--", ...present)
          .trim()
          .split("\n")
      : [];
  for (const path of changed) blobs.set(path, "deleted");
  for (const [i, path] of present.entries()) blobs.set(path, hashes[i] ?? "");
  const hash = createHash("sha256");
  for (const path of [...blobs.keys()].toSorted())
    hash.update(`${path}\0${blobs.get(path) ?? ""}\n`);
  return hash.digest("hex");
};

export const prepareCandidate = (file?: string): ((value: unknown) => void) => {
  // Capture before the build, so later edits cannot be stamped onto earlier measurements.
  const state = stateOfTree();
  return (value) => {
    if (stateOfTree() !== state)
      throw new Error("the tree changed during measurement; rerun before using these results");
    // Ordinary measurements still bind their source, but own no persistent review artifact.
    if (file === undefined) return;
    mkdirSync(dirname(file), { recursive: true });
    writeFileSync(file, `${JSON.stringify({ state, value } satisfies Candidate)}\n`);
  };
};

type Projection<T> = (review: unknown) => { stored: unknown; result: T };
export function acceptCandidate(candidateFile: string, outputFile: string): unknown;
export function acceptCandidate<T>(
  candidateFile: string,
  outputFile: string,
  derive: Projection<T>,
): T;
export function acceptCandidate(
  candidateFile: string,
  outputFile: string,
  derive?: Projection<unknown>,
) {
  const candidate = JSON.parse(readFileSync(candidateFile, "utf8")) as Candidate;
  if (candidate.state !== stateOfTree())
    throw new Error("the measured tree changed; rerun the measurement before accepting it");
  // Source identity says nothing about completeness. Validate before replacing accepted data.
  const accepted = derive?.(candidate.value) ?? {
    stored: candidate.value,
    result: candidate.value,
  };
  writeFileSync(outputFile, `${JSON.stringify(accepted.stored, undefined, 2)}\n`);
  return accepted.result;
}
