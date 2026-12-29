#!/usr/bin/env bun
// SPDX-License-Identifier: Apache-2.0

/**
 * Git's commit-msg hook: refuses a message that names something private, a `perf` message citing no
 * numeric B/A ratio (`scripts/perf-claim.ts`), and a commit changing crate
 * code (a `.rs` file under `rust/crates/`, the conformance runner excepted) whose message names no live item of THE QUEUE (`Queue-Item: <n>` or
 * `Queue-Item: defect`; `scripts/queue.ts` says why).
 *
 * Commit messages are published with the history and are never rewritten, so they need the same
 * guard as file content (scripts/private-tokens.ts). The pre-commit hook cannot do this: Git writes
 * the message only after pre-commit has run. The launcher forwards Git's message path as
 * the first argument. Ignore comment lines that Git strips before committing.
 */
import { execFileSync } from "node:child_process";
import { readFileSync } from "node:fs";

import { findLeaks, leakReport, privateTokens } from "./private-tokens";
import { owed } from "./owed";
import { uncitedPerfClaim } from "./perf-claim";
import { PLAN, queueReport, stagedQueue } from "./queue";

const messageFile = process.argv[2];
if (messageFile === undefined) {
  console.error("commit-msg: Git passed no message file, so the message could not be checked.");
  process.exit(1);
}
const lines = readFileSync(messageFile, "utf8")
  .split("\n")
  .map((text, index) => [`commit message:${String(index + 1)}`, text] as const)
  .filter(([, text]) => !text.startsWith("#"));
const message = lines.map(([, text]) => text).join("\n");
const leaks = findLeaks(lines, privateTokens());
if (leaks.length > 0) {
  for (const line of leakReport("commit-msg", leaks)) console.error(line);
  console.error(`  Your message is kept in ${messageFile}; fix it and commit again with -F.`);
  process.exit(1);
}

// Report only what the hook checks. The author may already have the counts.
if (uncitedPerfClaim(message)) {
  console.error(
    [
      "commit-msg: missing numeric B/A ratio for `perf`. Cite each measured row and baseline.",
      "  Already counted the same work? Write B/A followed by new instructions divided by baseline instructions.",
      "  Otherwise measure the change with `bun rust/bench/insn.ts --units <base> <rows>` or `bun bench/ab.ts HEAD`.",
      "  For unmeasured work use `refactor` or `feat` and say it is uncounted. A speed claim needs evidence.",
      `  Your message is kept in ${messageFile}; fix it and commit again with -F.`,
    ].join("\n"),
  );
  process.exit(1);
}

// Only crate changes need a work label. The conformance runner measures results
// and ships no recovery code.
const staged = execFileSync("git", ["diff", "--cached", "--name-only", "-z"], {
  encoding: "utf8",
}).split("\0");
const crateCode = staged.some(
  (path) =>
    path.startsWith("rust/crates/") &&
    !path.startsWith("rust/crates/conformance/") &&
    path.endsWith(".rs"),
);
if (crateCode) {
  const items = stagedQueue();
  const named = /^Queue-Item:\s*(\d+[a-z]*|defect)\s*$/mu.exec(message)?.[1];
  const live = named === "defect" || items.some((item) => item.label === named);
  if (!live) {
    console.error(
      [
        named === undefined
          ? "commit-msg: this commit changes crate code but names no queue item."
          : `commit-msg: \`Queue-Item: ${named}\` is not an item of THE QUEUE.`,
        `  Use the staged work list in ${PLAN} so this commit points to the job it advances.`,
        "  Add a trailer line naming what this commit advances:",
        "    `Queue-Item: <n>` for an item below, or",
        "    `Queue-Item: defect` ONLY for a wrong value, data loss, a leak or broken cancellation on a shipped route.",
        "  If neither fits, put the work under the job it serves before committing.",
        items.length === 0
          ? `  Restore the missing queue in the staged ${PLAN} first.`
          : queueReport(items),
        `  Your message is kept in ${messageFile}; add the trailer and commit again with -F.`,
      ].join("\n"),
    );
    process.exit(1);
  }
  if (staged.includes(PLAN)) {
    // HEAD still excludes this commit. A fresh count cannot cover it yet.
    const debt = owed();
    if (debt.length > 0)
      console.error(["commit-msg: checks before this commit", ...debt].join("\n"));
  } else {
    // A partial change need not close a task. Only the author can judge completion.
    console.error(
      `commit-msg: if this changes the status of ${named} in ${PLAN}, update it in this commit. Leave it alone for partial work that changes no task.`,
    );
  }
}
