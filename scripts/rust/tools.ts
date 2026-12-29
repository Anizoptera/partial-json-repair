#!/usr/bin/env bun
// SPDX-License-Identifier: Apache-2.0

/**
 * Reports, and with `--install` installs, the tools the Rust proof, fuzz and WASM lanes need.
 *
 * Why a script: these tools are not cargo dependencies (they are binaries with their own pinned
 * toolchains), so nothing else notices when one is missing, and a lane that silently skips a missing
 * prover reads as a pass. `rust:prove` and `scripts/rust/wasm.ts` call `requireTools` first, which
 * fails with the exact install command instead.
 *
 * Installs run concurrently: each is an independent download or compile, and serially they take
 * the sum of the slowest ones. Latest releases on purpose (new tooling, no consumer to hold back);
 * the printed versions are the record of what ran.
 */
import { spawn, spawnSync } from "node:child_process";
import { homedir } from "node:os";
import { delimiter, join } from "node:path";
import { scratchDir } from "../scratch";

type Tool = {
  /** Executable probed on PATH. */
  readonly bin: string;
  /** Arguments that print a version and exit 0. */
  readonly version: readonly string[];
  /** Shell-free argv that installs it. */
  readonly install: readonly string[];
  /** Extra one-time step after install (Kani downloads its own CBMC toolchain). */
  readonly setup?: readonly string[];
};

const TOOLS: Readonly<Record<string, Tool>> = {
  "cargo-fuzz": {
    bin: "cargo-fuzz",
    version: ["--version"],
    install: ["cargo", "install", "--locked", "cargo-fuzz"],
  },
  kani: {
    bin: "cargo-kani",
    version: ["--version"],
    install: ["cargo", "install", "--locked", "kani-verifier"],
    setup: ["cargo-kani", "setup"],
  },
  // Verus ships only prebuilt rolling releases (no crate, no Homebrew formula), built against its own
  // pinned Rust toolchain, which `verus` names on first run; `--install-verus` unpacks the newest one.
  verus: {
    bin: "verus",
    version: ["--version"],
    install: ["bun", "scripts/rust/tools.ts", "--install-verus"],
  },
  "wasm-opt": { bin: "wasm-opt", version: ["--version"], install: ["brew", "install", "binaryen"] },
  wasmtime: { bin: "wasmtime", version: ["--version"], install: ["brew", "install", "wasmtime"] },
  "wasm-tools": {
    bin: "wasm-tools",
    version: ["--version"],
    install: ["cargo", "install", "--locked", "wasm-tools"],
  },
  twiggy: {
    bin: "twiggy",
    version: ["--version"],
    install: ["cargo", "install", "--locked", "twiggy"],
  },
};

// rustup's cargo first: Homebrew's cargo on PATH ignores rust-toolchain.toml (rust/AGENTS.md).
const env = {
  ...process.env,
  PATH: [join(homedir(), ".cargo", "bin"), process.env.PATH].join(delimiter),
};

function versionOf(tool: Tool): string | undefined {
  const probe = spawnSync(tool.bin, [...tool.version], { encoding: "utf8", env });
  return probe.status === 0 ? probe.stdout.trim().split("\n", 1)[0] : undefined;
}

/** Fails naming each missing tool and its install command; lanes call this before their work. */
export function requireTools(names: readonly string[]): void {
  const missing = names.filter((name) => {
    const tool = TOOLS[name];
    if (tool === undefined) throw new Error(`tools: unknown tool ${name}`);
    return versionOf(tool) === undefined;
  });
  if (missing.length === 0) return;
  const lines = missing.map((name) => `  ${name}: ${TOOLS[name]?.install.join(" ")}`);
  throw new Error(
    `missing Rust tools (or run \`bun scripts/rust/tools.ts --install\`):\n${lines.join("\n")}`,
  );
}

function run(argv: readonly string[]): Promise<number> {
  const [command, ...args] = argv;
  if (command === undefined) return Promise.resolve(1);
  return new Promise((resolve) => {
    const child = spawn(command, args, { env, stdio: "inherit" });
    child.on("close", (code) => {
      resolve(code ?? 1);
    });
    child.on("error", () => {
      resolve(1);
    });
  });
}

/** Unpacks the newest Verus release for this platform into ~/.local/share/verus, linked onto PATH. */
async function installVerus(): Promise<number> {
  const arch = process.arch === "arm64" ? "arm64" : "x86";
  const os =
    process.platform === "darwin" ? "macos" : process.platform === "win32" ? "win" : "linux";
  const home = join(homedir(), ".local", "share", "verus");
  using folder = scratchDir("pjr-verus-");
  const scratch = folder.path;
  {
    const [download, unpack, link] = [
      [
        "gh",
        "release",
        "download",
        "--repo",
        "verus-lang/verus",
        "--pattern",
        `*-${arch}-${os}.zip`,
        "--dir",
        scratch,
      ],
      [
        "sh",
        "-c",
        'rm -rf -- "$1" && mkdir -p "$1" && unzip -q "$2"/*.zip -d "$1"',
        "sh",
        home,
        scratch,
      ],
      [
        "sh",
        "-c",
        'ln -sf "$(find "$1" -name verus -type f -perm -u+x | head -1)" "$2/verus"',
        "sh",
        home,
        join(homedir(), ".cargo", "bin"),
      ],
    ] as const;
    // Each step needs the previous one; `||` runs the next only while the exit codes are 0.
    return (await run(download)) || (await run(unpack)) || (await run(link));
  }
}

if (import.meta.main) {
  if (process.argv.includes("--install-verus")) process.exit(await installVerus());
  const install = process.argv.includes("--install");
  const missing = Object.entries(TOOLS).filter(([, tool]) => versionOf(tool) === undefined);
  if (install && missing.length > 0) {
    const results = await Promise.all(
      missing.map(async ([name, tool]) => {
        const code = await run(tool.install);
        const setup = code === 0 && tool.setup !== undefined ? await run(tool.setup) : code;
        return [name, setup] as const;
      }),
    );
    for (const [name, code] of results)
      if (code !== 0) console.error(`tools: installing ${name} failed (${code})`);
  }
  let absent = 0;
  for (const [name, tool] of Object.entries(TOOLS)) {
    const version = versionOf(tool);
    if (version === undefined) absent++;
    console.log(`${name.padEnd(11)} ${version ?? `missing: ${tool.install.join(" ")}`}`);
  }
  process.exitCode = absent === 0 ? 0 : 1;
}
