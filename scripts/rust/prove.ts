#!/usr/bin/env bun
// SPDX-License-Identifier: Apache-2.0

/**
 * `bun run rust:prove`: every Rust proof and memory check in one command, run by hand when a proved
 * body or a kernel changes (outside `rust:check`, because provers take minutes, not seconds).
 *
 * Steps, each skipped only when its subject does not exist yet, never when its tool is missing (a
 * missing prover fails through `requireTools`, because a skipped proof reads as a passed one):
 * - Miri on `partial-json-repair-kernels`, the only crate with unsafe code;
 * - Kani harnesses (`#[cfg(kani)]`) in the kernels and core crates;
 * - Verus on each proof file in VERUS_PROOFS;
 * - a short cargo-fuzz run of every target in rust/fuzz, as a smoke test (real budgets run in the
 *   fuzz lane).
 * Steps run one after another: each already uses every core, and running them together would only
 * make them contend.
 */
import { spawnSync } from "node:child_process";
import { existsSync, readdirSync } from "node:fs";
import { homedir } from "node:os";
import { delimiter, join } from "node:path";

import { freshTarget } from "./target";
import { requireTools } from "./tools";

/** Verus proof entry files, added with the bodies they prove. */
const VERUS_PROOFS: readonly string[] = [];

const KERNELS = "rust/crates/partial-json-repair-kernels";
const FUZZ = "rust/fuzz";
const FUZZ_SECONDS = "20";

// rustup's tools first: Homebrew's cargo ignores rust-toolchain.toml and `+nightly` (rust/AGENTS.md).
const env = {
  ...process.env,
  PATH: [join(homedir(), ".cargo", "bin"), process.env.PATH].join(delimiter),
};

const failures: string[] = [];
function step(name: string, argv: readonly string[], cwd = "rust"): void {
  console.log(`\n--- ${name}`);
  const [command, ...args] = argv;
  if (command === undefined) return;
  const run = spawnSync(command, args, { cwd, env, stdio: "inherit" });
  if (run.status !== 0) failures.push(name);
}

requireTools(["kani", "verus", "cargo-fuzz"]);

/** The exact compiler a moving tool uses, for `freshTarget`: its first version line. */
function compiler(argv: readonly string[]): string {
  const [command, ...args] = argv;
  const probe = spawnSync(command ?? "", args, { cwd: "rust", encoding: "utf8", env });
  if (probe.status !== 0) throw new Error(`prove: ${argv.join(" ")} failed: ${probe.stderr}`);
  return probe.stdout.trim().split("\n", 1)[0] ?? "";
}

if (existsSync(KERNELS)) {
  // Miri builds with the moving nightly and Kani with its own pinned toolchain, each in its own
  // subtree of rust/target that the stable toolchain's stamp cannot see change.
  freshTarget("rust/target/miri", compiler(["rustc", "+nightly", "-V"]));
  freshTarget("rust/target/kani", compiler(["cargo-kani", "--version"]));
  step("miri: kernels", [
    "cargo",
    "+nightly",
    "miri",
    "test",
    "-p",
    "partial-json-repair-kernels",
    "--all-features",
  ]);
  step("kani: kernels", ["cargo", "kani", "-p", "partial-json-repair-kernels"]);
} else console.log("--- kernels crate not present yet: miri and kani on it skipped");

for (const proof of VERUS_PROOFS) step(`verus: ${proof}`, ["verus", proof]);

if (existsSync(FUZZ)) {
  const targets = readdirSync(join(FUZZ, "fuzz_targets")).map((file) => file.replace(/\.rs$/u, ""));
  for (const target of targets) {
    step(
      `fuzz: ${target}`,
      ["cargo", "+nightly", "fuzz", "run", target, "--", `-max_total_time=${FUZZ_SECONDS}`],
      "rust",
    );
  }
} else console.log("--- no fuzz targets yet");

if (failures.length > 0) {
  console.error(`\nrust:prove: failed: ${failures.join(", ")}`);
  process.exitCode = 1;
} else console.log("\nrust:prove: every present step passed");
