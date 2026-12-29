#!/usr/bin/env bun
// SPDX-License-Identifier: Apache-2.0

/**
 * Read the same queue for the session banner and crate commit labels. A numbered item
 * may have a letter suffix and indented sub-tasks. Ignore paragraph spacing until
 * the next unindented block so Markdown formatting cannot hide the remaining jobs.
 */
import { spawnSync } from "node:child_process";
import { readFileSync } from "node:fs";

import { owed } from "./owed";

export const PLAN = "rust/ROADMAP.md";
const root = new URL("..", import.meta.url);

// The hook must see the candidate even when the working file has later edits.
export function stagedQueue(): QueueItem[] {
  const result = spawnSync("git", ["show", `:${PLAN}`], { cwd: root, encoding: "utf8" });
  if (result.status !== 0) {
    console.error(
      `Cannot read staged ${PLAN}. Restore the queue in the index before committing.\n${result.error?.message ?? result.stderr.trim()}`,
    );
    process.exit(1);
  }
  return queueItems(result.stdout);
}

/** `open` is the lead of the item's first unticked sub-task (`- [ ]`), if any. */
export type QueueItem = { readonly label: string; readonly text: string; open?: string };

// Show the title and first unresolved task. Repeating each job's full instructions
// buries the work a reader needs to see first.
function lead(task: string): string {
  const bold = /^\*\*(.+?)\*\*/u.exec(task);
  const text = bold?.[1] ?? task.split(": ")[0] ?? task;
  return text.length > 200 ? `${text.slice(0, 200)}…` : text;
}

export function queueItems(plan = readFileSync(new URL(PLAN, root), "utf8")): QueueItem[] {
  const lines = plan.split("\n");
  const start = lines.findIndex((line) => line.startsWith("**THE QUEUE"));
  if (start === -1) return [];
  const items: QueueItem[] = [];
  for (const line of lines.slice(start + 1)) {
    if (line.trim() === "") continue;
    // An indented line is a sub-task of the item above, never the list's end: stopping there hid
    // every item after the first one with sub-tasks.
    if (/^\s/u.test(line)) {
      const task = /^\s+- \[ \] (.+)$/u.exec(line)?.[1];
      const last = items.at(-1);
      if (task !== undefined && last !== undefined && last.open === undefined)
        last.open = lead(task);
      continue;
    }
    const match = /^(\d+[a-z]*)\. (.+)$/u.exec(line);
    if (match === null) break;
    items.push({ label: match[1] ?? "", text: match[2] ?? "" });
  }
  return items;
}

/** One line per OPEN item plus its first open sub-task, for a reader with no context. */
export function queueReport(items: readonly QueueItem[], limit?: number): string {
  // Keep closed labels available to commits that finish a job.
  return (
    items
      .filter((item) => !item.text.startsWith("[x]"))
      // Limit only the startup hint. A commit can belong to any open job.
      .slice(0, limit)
      .map((item) => {
        const head = `  ${item.label}. ${lead(item.text)}`;
        return item.open === undefined ? head : `${head}\n      first open sub-task: ${item.open}`;
      })
      .join("\n")
  );
}

if (import.meta.main && process.argv.includes("--session")) {
  const items = queueItems();
  if (items.length === 0) {
    console.log(
      "partial-json-repair: rust/ROADMAP.md has no THE QUEUE list; restore it before choosing work.",
    );
  } else {
    console.log(
      [
        "Finish the current request. Correct guidance and specs before plans before code. While checks run, advance independent requested work without changing their inputs. Report losses separately.",
        "Comparison audit? Follow bench/MEASUREMENT.md#who-decides-each-fact. A queued task or pending count never authorizes switching objectives.",
        "Crate commits need Queue-Item: <n> or Queue-Item: defect.",
        "Read rust/AGENTS.md and rust/ROADMAP.md before Rust work. Use this suggestion only if asked to choose.",
        queueReport(items, 1),
        ...owed().map((notice) => "For affected changes only · " + notice.trim()),
      ].join("\n"),
    );
  }
}
