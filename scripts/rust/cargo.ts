#!/usr/bin/env bun
// SPDX-License-Identifier: Apache-2.0

/** Run the repository-pinned rustup toolchain with reproducible artifact source paths. */

import { spawnSync } from "node:child_process";
import { existsSync } from "node:fs";
import { homedir } from "node:os";
import { delimiter, dirname, join } from "node:path";

import { freshTarget } from "./target";

const executable = process.platform === "win32" ? "rustup.exe" : "rustup";
const standardCargoHome = join(homedir(), ".cargo");
const standardRustup = join(standardCargoHome, "bin", executable);
const cargoHome = existsSync(standardRustup)
  ? standardCargoHome
  : (process.env.CARGO_HOME ?? standardCargoHome);
const rustupHome = existsSync(standardRustup)
  ? join(homedir(), ".rustup")
  : process.env.RUSTUP_HOME;
// A package manager may keep it outside of Cargo's home.
const rustup =
  [standardRustup, join(cargoHome, "bin", executable)].find((path) => existsSync(path)) ??
  Bun.which("rustup") ??
  executable;
const environment: NodeJS.ProcessEnv = { ...process.env, CARGO_HOME: cargoHome };
if (rustupHome === undefined) delete environment.RUSTUP_HOME;
else environment.RUSTUP_HOME = rustupHome;
environment.PATH = [join(cargoHome, "bin"), process.env.PATH].filter(Boolean).join(delimiter);
delete environment.RUSTUP_TOOLCHAIN;

// Resolve from rust/, where rust-toolchain.toml lives, so the pin holds whatever directory the
// caller runs from (package scripts run from the repository root).
const active = spawnSync(rustup, ["show", "active-toolchain"], {
  cwd: join(import.meta.dir, "..", "..", "rust"),
  encoding: "utf8",
  env: environment,
});
if (active.error !== undefined) throw active.error;
const toolchain = active.stdout.trim().split(/\s/u, 1)[0];
if (active.status !== 0 || toolchain === undefined || toolchain === "")
  throw new Error(active.stderr.trim() || "rustup could not resolve the repository toolchain");
environment.RUSTUP_TOOLCHAIN = toolchain;

// Every build tree of the pinned toolchain lives under rust/target; a pin bump starts it fresh.
freshTarget(join(import.meta.dir, "..", "..", "rust", "target"), toolchain);

const which = (tool: "cargo" | "rustc" | "rustfmt"): string => {
  const result = spawnSync(rustup, ["which", "--toolchain", toolchain, tool], {
    encoding: "utf8",
    env: environment,
  });
  const resolved = result.stdout.trim();
  if (result.status !== 0 || resolved === "")
    throw new Error(result.stderr.trim() || `rustup could not resolve ${tool}`);
  return resolved;
};

const cargo = which("cargo");
const rustc = which("rustc");

// Running cargo and rustc by path bypasses the rustup proxy, which puts the toolchain's lib/ on the
// dynamic-library search path. Since 1.98 the toolchain's rust-objcopy and rust-lld link libLLVM
// dynamically with an rpath that misses lib/ (rust-lang/rust#164063), so without this rustc's
// debuginfo strip aborts, rustc only warns, and release binaries silently keep their debuginfo.
const toolchainLib = join(dirname(rustc), "..", "lib");
for (const key of ["DYLD_FALLBACK_LIBRARY_PATH", "LD_LIBRARY_PATH"] as const)
  environment[key] = [toolchainLib, process.env[key]].filter(Boolean).join(delimiter);

// Cargo reads one source of flags, and the remaps below are passed in `RUSTFLAGS`: flags set for one
// target would vanish, and a build meant for AVX2 would pass its tests as SSE2.
const unread = Object.keys(process.env).find((key) =>
  /^CARGO_(?:BUILD|TARGET_.+)_RUSTFLAGS$/u.test(key),
);
if (unread !== undefined)
  throw new Error(`${unread} would be ignored here: set RUSTFLAGS instead.`);
const inherited = process.env.RUSTFLAGS?.trim();
const remaps = [
  `--remap-path-prefix=${homedir()}=/build`,
  // The wrapper owns this source tree; an archived probe can be launched from another directory.
  `--remap-path-prefix=${join(import.meta.dir, "..", "..")}=/source`,
];
const targetIndex = process.argv.indexOf("--target");
const target = targetIndex < 0 ? undefined : process.argv[targetIndex + 1];
if (target?.endsWith("-musl") === true) remaps.push("-C", "target-feature=-crt-static");
// `rustfmt` as the first argument runs the pinned rustfmt directly: the commit hook formats single
// files and staged blobs over stdin, which `cargo fmt` (whole crates, files only) cannot do.
// The sonic-rs port's copied tests read upstream's benchmark files, which this repository never
// stores: every test run gets the pinned copies the bench fetches, so those tests run (and fail
// loudly when the files cannot be had) on every route, the commit hook and `rust:check` included.
if (process.argv[2] === "test" && environment.BENCH_FILES === undefined) {
  const { benchFiles } = await import("../../rust/bench/bench-files");
  environment.BENCH_FILES = await benchFiles();
}
const direct = process.argv[2] === "rustfmt";
const args = process.argv.slice(direct ? 3 : 2);
// The core crate's unit tests call feature-gated APIs, so `test -p partial-json-repair` with no
// feature flag never compiles (dozens of E0599s that read as broken code). Its only readable intent
// is "run this crate's tests", which needs every feature: added here, with a notice. Any explicit
// feature flag (`--features`, `--no-default-features`) is a deliberate reduced build and is kept.
const crateAt = args.findIndex((arg) => arg === "-p" || arg === "--package");
if (
  args[0] === "test" &&
  crateAt >= 0 &&
  args[crateAt + 1] === "partial-json-repair" &&
  !args.some((arg) => /^--(all-features|features|no-default-features)\b|^-F/u.test(arg))
) {
  args.splice(1, 0, "--all-features");
  console.error(
    "cargo.ts: added --all-features: this crate's tests compile only with every feature on (rust/docs/gate.md)",
  );
}
const result = spawnSync(direct ? which("rustfmt") : cargo, args, {
  env: {
    ...environment,
    RUSTC: rustc,
    RUSTFLAGS: inherited === undefined ? remaps.join(" ") : `${inherited} ${remaps.join(" ")}`,
  },
  stdio: "inherit",
});

if (result.error !== undefined) throw result.error;
process.exitCode = result.status ?? 1;
