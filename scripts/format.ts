#!/usr/bin/env bun
// SPDX-License-Identifier: Apache-2.0

/**
 * The one formatter entry point: Rust files go to the pinned rustfmt, everything else to oxfmt.
 *
 * `format <paths…>` rewrites files in place; `format --stdin-filepath <path>` formats stdin to stdout
 * and picks the formatter by that path. The commit hook calls both, so a committed `.rs` file is
 * formatted like any other instead of waiting for a hand-run `format:rust`. Oxfmt does not read Rust,
 * and rustfmt per file costs a fraction of a second, so this fits the hook's budget.
 */

import { spawnSync } from "node:child_process";

const cargo = `${import.meta.dir}/rust/cargo.ts`;
// rust/Cargo.toml sets edition 2024; a lone rustfmt call does not read the manifest.
const rustfmt = (args: readonly string[]): number =>
  spawnSync("bun", [cargo, "rustfmt", "--edition", "2024", ...args], { stdio: "inherit" }).status ??
  1;
// A spawn that never ran (oxfmt missing from PATH outside `bun run`) has no status; say so, or the
// caller sees exit 1 with no output and cannot tell a missing tool from a formatting failure.
const oxfmt = (args: readonly string[]): number => {
  const run = spawnSync("oxfmt", args, { stdio: "inherit" });
  if (run.error !== undefined) {
    console.error(
      `format: oxfmt did not start (${run.error.message}); run through \`bun run format\`.`,
    );
  }
  return run.status ?? 1;
};

const args = process.argv.slice(2);
const isRust = (path: string): boolean => path.endsWith(".rs");

if (args[0] === "--stdin-filepath") {
  const path = args[1] ?? "";
  process.exitCode = isRust(path) ? rustfmt(["--emit", "stdout"]) : oxfmt(args);
} else {
  const rust = args.filter((arg) => isRust(arg));
  const rest = args.filter((arg) => !isRust(arg));
  // Oxfmt given no path formats the whole tree, so skip it when every path was Rust.
  const restHasPaths = rest.some((arg) => !arg.startsWith("-"));
  const status = [
    rust.length > 0 ? rustfmt(rust) : 0,
    restHasPaths || rust.length === 0 ? oxfmt(rest) : 0,
  ];
  process.exitCode = status.find((code) => code !== 0) ?? 0;
}
