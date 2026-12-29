#!/usr/bin/env bun
// SPDX-License-Identifier: Apache-2.0

// Git silently skips non-executable hooks. Verify both the active directory and each executable.
import { execFileSync } from "node:child_process";
import { accessSync, constants, existsSync, lstatSync, readlinkSync, realpathSync } from "node:fs";

// Compare resolved directories so absolute and relative core.hooksPath settings both work.
const dir = execFileSync("git", ["rev-parse", "--git-path", "hooks"], { encoding: "utf8" }).trim();
const target = "../scripts/git-hook.sh";

let broken = false;
const report = (problem: string, fix: string) => {
  broken = true;
  console.error(problem);
  console.error(`  Fix: ${fix}`);
};

if (!existsSync(dir) || !existsSync(".githooks") || realpathSync(dir) !== realpathSync(".githooks"))
  report(`Git uses ${dir} instead of the project hooks.`, "git config core.hooksPath .githooks");

for (const name of ["pre-commit", "commit-msg"]) {
  const HOOK = `.githooks/${name}`;
  const actual =
    lstatSync(HOOK, { throwIfNoEntry: false })?.isSymbolicLink() === true
      ? readlinkSync(HOOK)
      : undefined;
  if (actual !== target) {
    report(
      `${HOOK} must be a symlink to ${target}, but is ${actual === undefined ? "a regular file or missing" : `a symlink to ${actual}`}.`,
      `ln -sfn ${target} ${HOOK}`,
    );
  }

  // Git ignores non-executable hooks. Following the link checks both target existence and permission;
  // a correctly spelled dangling link must fail too.
  try {
    accessSync(HOOK, constants.X_OK);
  } catch {
    report(
      `${HOOK} is not executable, so Git skips it with a hint and commits anyway — ungating this repository.`,
      `chmod +x ${target.slice(3)}`,
    );
  }

  // A working launcher alone cannot check a commit without the matching event handler.
  try {
    accessSync(`scripts/${name}.ts`, constants.R_OK);
  } catch {
    report(`Missing handler for ${HOOK}.`, `Restore scripts/${name}.ts before committing.`);
  }
}

if (broken) process.exit(1);
