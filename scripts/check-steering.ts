// SPDX-License-Identifier: Apache-2.0

// Check what readers can load. A missing link, truncated guide or unreadable queue
// silently hides work. Searching source and prose for keywords cannot detect these.
import { execFileSync } from "node:child_process";
import { lstatSync, readlinkSync } from "node:fs";
import { join, posix } from "node:path";
import { fileURLToPath } from "node:url";
import { queueItems, stagedQueue } from "./queue";

const ROOT = fileURLToPath(new URL("..", import.meta.url));
const MAX_BYTES = 32 * 1024;

const problems: string[] = [];
const staged = process.argv.includes("--index");
const sizes = new Map<string, number>();
const links = new Set<string>();
const paths = ["AGENTS.md", "CLAUDE.md", "*/AGENTS.md", "*/CLAUDE.md"];

// Both names must exist together. A copy can drift, and a symlinked guide can
// redirect readers outside the directory or hide the bytes they actually load.
function record(path: string, size: number, correctLink: boolean): void {
  if (posix.basename(path) === "AGENTS.md") {
    if (size <= 0) problems.push(`${path}: store the guide in a nonempty regular file here.`);
    sizes.set(path, size);
  } else {
    if (!correctLink)
      problems.push(
        `${path}: link directly to the sibling AGENTS.md so both readers load the same rules.`,
      );
    links.add(path);
  }
}

function list(...args: string[]): string[] {
  return execFileSync("git", ["ls-files", "-z", ...args, "--", ...paths], {
    cwd: ROOT,
    encoding: "utf8",
  })
    .split("\0")
    .filter(Boolean);
}

if (staged) {
  // Compare Git identities so no checkout, per-file subprocess or assumed hash format is needed.
  const link = execFileSync("git", ["hash-object", "--stdin"], {
    cwd: ROOT,
    encoding: "utf8",
    input: "AGENTS.md",
  }).trim();
  const fields = list("--format=%(objectmode)%x00%(objectsize)%x00%(objectname)%x00%(path)");
  for (let i = 0; i < fields.length; i += 4) {
    const [mode, size, hash, path] = fields.slice(i, i + 4);
    if (path === undefined || mode === undefined || !Number.isFinite(Number(size)))
      throw new Error("Cannot read staged guide metadata from git ls-files");
    record(path, mode.startsWith("100") ? Number(size) : 0, mode === "120000" && hash === link);
  }
} else {
  // A new local guide counts immediately. A tracked file deleted on disk no longer loads.
  for (const path of list("--cached", "--others", "--exclude-standard")) {
    const file = join(ROOT, path);
    const stat = lstatSync(file, { throwIfNoEntry: false });
    if (stat)
      record(
        path,
        stat.isFile() ? stat.size : 0,
        stat.isSymbolicLink() && readlinkSync(file) === "AGENTS.md",
      );
  }
}

if (!sizes.has("AGENTS.md")) problems.push("Restore the repository root AGENTS.md.");
// The largest chain is printed with its guide: the byte count alone sends a reader shrinking the
// guide they happen to be editing, which may not be on that chain at all.
let largest = 0;
let largestGuide = "AGENTS.md";
for (const path of sizes.keys()) {
  // Include ancestors even across directories with no guide. Siblings never load together.
  let size = 0;
  for (let dir = posix.dirname(path); ; dir = posix.dirname(dir)) {
    size += sizes.get(posix.join(dir, "AGENTS.md")) ?? 0;
    if (dir === ".") break;
  }
  if (size > largest) {
    largest = size;
    largestGuide = path;
  }
  if (size > MAX_BYTES) {
    problems.push(
      `${path}: the guide chain uses ${size} bytes, above ${MAX_BYTES}. Move details from this guide or its parents into docs and keep a read trigger at the decision. An oversized parent can hide this guide.`,
    );
  }

  const link = posix.join(posix.dirname(path), "CLAUDE.md");
  if (!links.has(link))
    problems.push(`${link}: create the missing link with \`ln -s AGENTS.md "${link}"\`.`);
}

for (const link of links) {
  const guide = posix.join(posix.dirname(link), "AGENTS.md");
  if (!sizes.has(guide)) problems.push(`${link}: restore ${guide} or remove both files together.`);
}

// Read through the actual session and commit reader. A visible heading alone can hide an empty list.
const queue = staged ? stagedQueue() : queueItems();
if (queue.length === 0)
  problems.push(
    "rust/ROADMAP.md: put numbered jobs directly under **THE QUEUE. Run bun scripts/queue.ts --session to check which jobs agents see.",
  );
const labels = new Set<string>();
for (const { label } of queue) {
  if (labels.has(label))
    problems.push(
      `rust/ROADMAP.md: duplicate queue label ${label}. Give each job its own label so Queue-Item identifies one job.`,
    );
  labels.add(label);
}

if (problems.length > 0) {
  for (const p of problems) console.error(p);
  process.exit(1);
}
console.log(
  `steering: ${sizes.size} linked guides, largest chain ${largest}/${MAX_BYTES} bytes (${largestGuide}), ${labels.size} distinct queue labels`,
);
