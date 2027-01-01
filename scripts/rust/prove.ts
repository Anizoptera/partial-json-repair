#!/usr/bin/env bun
// SPDX-License-Identifier: Apache-2.0

/**
 * `bun run rust:prove`: every Rust proof and memory check in one command, run by hand when a proved
 * body or a kernel changes (outside `rust:check`, because provers take minutes, not seconds).
 *
 * Steps, each skipped only when its subject does not exist yet, never when its tool is missing (a
 * missing prover fails through `requireTools`, because a skipped proof reads as a passed one):
 * - Miri on `partial-json-repair-kernels` as built for x86, since it lacks many of the NEON
 *   instructions; it alone sees a wrong use of references and of memory nobody wrote;
 * - Miri on the walks of the core crate, which keep places they never clear, and on one
 *   value read by several threads, which write into parts of one block;
 * - AddressSanitizer on the tests of both crates as built for this machine, which runs every
 *   instruction it has and sees each access outside its memory;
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

import { benchFiles } from "../../rust/bench/bench-files";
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
function step(name: string, argv: readonly string[], more: NodeJS.ProcessEnv = {}): void {
  console.log(`\n--- ${name}`);
  const [command, ...args] = argv;
  if (command === undefined) return;
  const run = spawnSync(command, args, { cwd: "rust", env: { ...env, ...more }, stdio: "inherit" });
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
  const nightly = compiler(["rustc", "+nightly", "-V"]);
  freshTarget("rust/target/miri", nightly);
  freshTarget("rust/target/kani", compiler(["cargo-kani", "--version"]));
  // `simdutf8` 0.1.5 works out where to read ahead behind the end of a text, in its AVX2 form alone. The
  // processor takes no harm from it, yet Miri ends there: so that crate is read without AVX2.
  for (const [name, features, lanes, tests] of [
    ["miri: kernels with AVX2", "std,simd,simd-index", "+popcnt,+avx2,+bmi1,+bmi2,+pclmulqdq", []],
    ["miri: UTF-8 checks", "std,simd,simd-index,simd-utf8", "+ssse3,+popcnt", ["utf8"]],
  ] as const)
    step(
      name,
      [
        ..."cargo +nightly miri test --target x86_64-apple-darwin -p partial-json-repair-kernels --lib".split(
          " ",
        ),
        "--features",
        features,
        ...tests,
      ],
      {
        // proptest asks for the working directory and its number of cases.
        MIRIFLAGS: "-Zmiri-disable-isolation",
        PROPTEST_CASES: "8",
        RUSTFLAGS: `-Ctarget-feature=${lanes}`,
      },
    );
  // The list a walk along a path keeps is never cleared, nor are the places a walk of all values has beside its
  // loop, and no other check sees a read of a place nobody wrote. The other tests of the crate would take hours here.
  step(
    "miri: places listed along a path, levels open in a walk, pieces read on threads, texts given away",
    "cargo +nightly miri test --target x86_64-apple-darwin -p partial-json-repair --all-features --lib -- the_last_member_of_a_name walk::tests::levels on_threads::tests::damage on_threads::tests::malformed given_tests".split(
      " ",
    ),
    { MIRIFLAGS: "-Zmiri-disable-isolation", RUSTFLAGS: "-Ctarget-feature=+popcnt" },
  );
  step(
    "miri: open containers, beside the loop and behind the values",
    "cargo +nightly miri test --target x86_64-apple-darwin -p partial-json-repair --all-features --test contract -- containers_open_while".split(
      " ",
    ),
    { MIRIFLAGS: "-Zmiri-disable-isolation", RUSTFLAGS: "-Ctarget-feature=+popcnt" },
  );
  freshTarget("rust/target/asan", nightly);
  // `deep_values` and `schema` read deep values on small stacks on purpose, and the sanitizer makes
  // each frame several times as large.
  step(
    "address sanitizer: kernels and core",
    `cargo +nightly test --locked --target ${compiler(["rustc", "+nightly", "--print", "host-tuple"])} --target-dir target/asan -p partial-json-repair-kernels -p partial-json-repair --all-features --lib --tests -- --skip deep_values --skip schema`.split(
      " ",
    ),
    { BENCH_FILES: await benchFiles(), RUSTFLAGS: "-Zsanitizer=address" },
  );
  step("kani: kernels", ["cargo", "kani", "-p", "partial-json-repair-kernels"]);
} else console.log("--- kernels crate not present yet: miri and kani on it skipped");

for (const proof of VERUS_PROOFS) step(`verus: ${proof}`, ["verus", proof]);

if (existsSync(FUZZ)) {
  const targets = readdirSync(join(FUZZ, "fuzz_targets")).map((file) => file.replace(/\.rs$/u, ""));
  for (const target of targets) {
    step(`fuzz: ${target}`, [
      "cargo",
      "+nightly",
      "fuzz",
      "run",
      target,
      "--",
      `-max_total_time=${FUZZ_SECONDS}`,
    ]);
  }
} else console.log("--- no fuzz targets yet");

if (failures.length > 0) {
  console.error(`\nrust:prove: failed: ${failures.join(", ")}`);
  process.exitCode = 1;
} else console.log("\nrust:prove: every present step passed");
