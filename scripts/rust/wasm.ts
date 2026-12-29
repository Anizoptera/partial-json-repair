#!/usr/bin/env bun
// SPDX-License-Identifier: Apache-2.0

/** Build the portable targets; optionally replay one shared recorded corpus on both WASI hosts. */
import { spawnSync } from "node:child_process";
import { readFileSync } from "node:fs";
import { dirname, basename, resolve } from "node:path";
import { LANE_DEADLINE_MS } from "../run-script";
import { requireTools } from "./tools";
import { replayWasmCorpus } from "./wasm-corpus";

const pin: unknown = Bun.TOML.parse(
  readFileSync(new URL("../../rust/rust-toolchain.toml", import.meta.url), "utf8"),
);
if (typeof pin !== "object" || pin === null || !("toolchain" in pin))
  throw new Error("wasm: rust-toolchain.toml needs a toolchain table");
const toolchain = pin.toolchain;
if (
  typeof toolchain !== "object" ||
  toolchain === null ||
  !("targets" in toolchain) ||
  !Array.isArray(toolchain.targets) ||
  !toolchain.targets.every((target): target is string => typeof target === "string")
)
  throw new Error("wasm: rust-toolchain.toml needs a string list of targets");
// The installation owner also owns the target inventory; a second build list would silently drift.
const targets = toolchain.targets.filter((target) => target.startsWith("wasm"));
if (targets.length === 0)
  throw new Error("wasm: no portable targets are pinned in rust-toolchain.toml");

function build(target: string, product: "wrapper" | "replay"): string {
  // Resolve each target independently: WASI's std feature must not leak into freestanding builds.
  const result = spawnSync(
    process.execPath,
    [
      "scripts/rust/cargo.ts",
      "build",
      "--profile",
      "conform",
      "--manifest-path",
      "rust/Cargo.toml",
      "--target-dir",
      "rust/target/wasm",
      "--target",
      target,
      "-p",
      product === "wrapper" ? "partial-json-repair-wasm" : "conformance",
      ...(product === "replay" ? ["--bin", "conformance"] : []),
      "--message-format=json",
    ],
    { encoding: "utf8" },
  );
  if (result.status !== 0)
    throw new Error(
      `wasm: ${target} ${product} build failed\n${result.error?.message ?? ""}\n${result.stderr}\n${result.stdout}`,
    );
  const files: string[] = [];
  for (const line of result.stdout.trim().split("\n")) {
    // Cargo owns output paths; never infer an artifact from a target-directory layout.
    const row: unknown = JSON.parse(line);
    if (
      typeof row !== "object" ||
      row === null ||
      !("reason" in row) ||
      row.reason !== "compiler-artifact"
    )
      continue;
    if (product === "replay") {
      if ("executable" in row && typeof row.executable === "string") files.push(row.executable);
    } else if ("filenames" in row && Array.isArray(row.filenames)) {
      for (const file of row.filenames)
        if (typeof file === "string" && file.endsWith(".wasm")) files.push(file);
    }
  }
  if (files.length !== 1 || files[0] === undefined)
    throw new Error(`wasm: ${target} ${product} returned ${files.length} artifacts, expected one`);
  console.log(`wasm: built ${target} ${product}`);
  return files[0];
}

function replay(target: string, executable: string, corpus: string): void {
  // Use the same producer and observations as native replay. WASI receives only the corpus directory.
  const result = spawnSync(
    "wasmtime",
    ["run", "--dir", `${dirname(corpus)}::/corpus`, executable, `/corpus/${basename(corpus)}`],
    { encoding: "utf8", timeout: LANE_DEADLINE_MS, killSignal: "SIGKILL" },
  );
  if (result.status !== 0)
    throw new Error(
      `wasm: ${target} corpus replay failed\n${result.error?.message ?? ""}\n${result.stdout}\n${result.stderr}`,
    );
  // Zero exit alone cannot establish that a component exported and ran the actual producer.
  if (!/^conformance: [1-9]\d* rows$/mu.test(result.stdout))
    throw new Error(`wasm: ${target} exited without its corpus summary\n${result.stdout}`);
  console.log(`wasm: ${target} corpus passed\n${result.stdout.trimEnd()}`);
}

const args = process.argv.slice(2);
if (args.length > 0 && (args.length !== 2 || args[0] !== "--corpus" || args[1] === undefined))
  throw new Error("Usage: bun scripts/rust/wasm.ts [--corpus recorded.jsonl]");
const corpus = args[1] === undefined ? undefined : resolve(args[1]);
if (corpus !== undefined) requireTools(["wasmtime"]);
process.chdir(resolve(import.meta.dir, "..", ".."));

for (const target of targets) {
  const wrapper = build(target, "wrapper");
  if (corpus !== undefined && target === "wasm32-unknown-unknown") {
    // eslint-disable-next-line no-await-in-loop -- Fail the byte replay before paying for later target builds.
    await replayWasmCorpus(wrapper, corpus);
  }
  if (target.includes("-wasi")) {
    // WASI commands exercise ordinary Rust callers. Raw C exports are not component-model exports.
    const executable = build(target, "replay");
    if (corpus !== undefined) replay(target, executable, corpus);
  }
}
console.log(
  corpus === undefined
    ? "wasm: target builds passed; corpus execution not requested"
    : "wasm: byte-ABI and WASI corpus replays passed",
);
