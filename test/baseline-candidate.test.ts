// SPDX-License-Identifier: Apache-2.0
/**
 * The tree state that binds a long baseline run to the code it measured. Every route by which the
 * tree can change during a run is driven on a scratch repository, because a state that missed one
 * route voided a whole 5-fork run (a Markdown-only COMMIT moved the commit id the state hashed),
 * and one that ignored a code route would label measurements with source nobody committed.
 */
import { spawnSync } from "node:child_process";
import { rmSync, writeFileSync } from "node:fs";
import { devNull } from "node:os";
import { join } from "node:path";
import { afterEach, beforeEach, expect, test } from "vitest";
import { stateOfTree } from "../bench/prior-art/baseline-candidate";
import { type Scratch, scratchDir } from "../scripts/scratch";

let scratch: Scratch | undefined;
let root = "";
// Git exports GIT_INDEX_FILE, GIT_DIR and friends to hooks, so under the commit hook an inherited
// variable would point these calls at the repository being committed instead of the scratch one.
// Scratch commits must also be independent of personal signing keys and global hooks.
const env = {
  ...Object.fromEntries(Object.entries(process.env).filter(([k]) => !k.startsWith("GIT_"))),
  GIT_CONFIG_GLOBAL: devNull,
  GIT_CONFIG_NOSYSTEM: "1",
};
const git = (...args: string[]) => {
  const r = spawnSync("git", ["-c", "user.name=t", "-c", "user.email=t@t", ...args], {
    cwd: root,
    encoding: "utf8",
    env,
  });
  if (r.status !== 0) throw new Error(`git ${args.join(" ")}: ${r.stderr}`);
};
const write = (path: string, text: string) => {
  writeFileSync(join(root, path), text);
};

beforeEach(() => {
  scratch = scratchDir("pjr-candidate-");
  root = scratch.path;
  git("init", "-q");
  write("code.ts", "export const a = 1;\n");
  write("notes.md", "# notes\n");
  git("add", ".");
  git("commit", "-qm", "start", "--no-verify");
});
afterEach(() => {
  scratch?.[Symbol.dispose]();
});

test("Markdown edits and Markdown commits keep the state", () => {
  const start = stateOfTree(root);
  write("notes.md", "# notes\nmore\n");
  expect(stateOfTree(root)).toBe(start);
  git("commit", "-qam", "docs", "--no-verify");
  expect(stateOfTree(root)).toBe(start);
});

test("a code edit changes it, and committing that edit keeps the changed state", () => {
  const start = stateOfTree(root);
  write("code.ts", "export const a = 2;\n");
  const edited = stateOfTree(root);
  expect(edited).not.toBe(start);
  git("commit", "-qam", "code", "--no-verify");
  expect(stateOfTree(root)).toBe(edited);
});

test("a deleted code file changes it; an untracked code file refuses", () => {
  const start = stateOfTree(root);
  rmSync(join(root, "code.ts"));
  expect(stateOfTree(root)).not.toBe(start);
  write("code.ts", "export const a = 1;\n");
  write("new.ts", "export {};\n");
  expect(() => stateOfTree(root)).toThrow(/untracked/u);
});
