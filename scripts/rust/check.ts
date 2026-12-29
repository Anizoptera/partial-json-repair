#!/usr/bin/env bun
// SPDX-License-Identifier: Apache-2.0

/** Qualify native callers, isolated features and every portable build before live conformance. */
import { spawn } from "bun";

// Most callers run Intel or AMD chips, where hand-written vector code of its own is compiled in. An
// Arm Mac never compiles it, so a comparison left unwritten there panicked on indented JSON and on
// long numbers while every local check passed. Rosetta runs these tests as x86. Elsewhere the first step does.
const asX86 =
  process.platform === "darwin" && process.arch === "arm64"
    ? [
        [
          "scripts/rust/cargo.ts",
          "test",
          "--target-dir=rust/target/commit",
          "--manifest-path=rust/Cargo.toml",
          "--target=x86_64-apple-darwin",
          "--all-features",
          "--package=partial-json-repair",
          "--package=partial-json-repair-kernels",
          "--package=sonic-simd",
        ],
      ]
    : [];

const steps: readonly (readonly string[])[] = [
  ["run", "rust:check:commit"],
  ...asX86,
  ["scripts/rust/check-features.ts"],
  ["scripts/rust/wasm.ts"],
  ["scripts/rust/conform.ts"],
];

for (const args of steps) {
  // A lane stopped at its deadline names only `rust:check`; the per-step time says which step held it.
  const started = performance.now();
  const child = spawn([process.execPath, ...args], {
    stdin: "inherit",
    stdout: "inherit",
    stderr: "inherit",
  });
  try {
    // eslint-disable-next-line no-await-in-loop -- Cargo steps share the toolchain-owned target root.
    const status = await child.exited;
    console.error(
      `rust:check: ${args.join(" ")} took ${Math.round(performance.now() - started)} ms`,
    );
    if (status !== 0) {
      process.exitCode = status;
      break;
    }
  } finally {
    if (child.exitCode === null) {
      child.kill();
      // eslint-disable-next-line no-await-in-loop -- Reap owned work before advancing or returning.
      await child.exited;
    }
  }
}
