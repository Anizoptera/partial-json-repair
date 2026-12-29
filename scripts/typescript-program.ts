// SPDX-License-Identifier: Apache-2.0

/**
 * The type checker's program as files, for checks that judge what a project REACHES rather than
 * whether it type-checks: `typecheck.ts` uses it to hold the root project off the build. Kept apart
 * from `typecheck.ts`, which runs its checks on import, so a test can drive the same code.
 */
import { spawn } from "node:child_process";
import { readFileSync } from "node:fs";
import { createRequire } from "node:module";
import { dirname, join } from "node:path";

/**
 * The latest compiler (`typescript`, 7.x), addressed through its PACKAGE MANIFEST rather than by a path.
 *
 * Two installed packages declare the same `tsc` bin name: `typescript` and `typescript-6` are both
 * npm aliases of `typescript`. Which one `node_modules/.bin/tsc` links to is therefore decided by
 * install order and can flip with no file in this repository changing. The 6.x line is kept
 * deliberately — 7.x ships no classic compiler API, which the AST-based checks parse source with, and
 * 6.x is a supported consumer version — so a flip would silently swap the checker.
 *
 * A hardcoded `./node_modules/typescript/bin/tsc` avoided the flip but assumed one layout:
 * it breaks under a different hoisting arrangement, in a workspace, or from any other directory.
 * Resolving the manifest and reading its own `bin` entry is correct under all of them, and it is why
 * this file knows where the compiler is instead of the caller having to.
 */
export const tsc = (): string => {
  const manifest = createRequire(import.meta.url).resolve("typescript/package.json");
  const { bin } = JSON.parse(readFileSync(manifest, "utf8")) as { bin: { tsc: string } };
  return join(dirname(manifest), bin.tsc);
};

/**
 * The files of `config`'s program that lie under `dir`, listed by the compiler without checking
 * (`--listFilesOnly`, about 0.1 s on the root project). `ok` is false when the compiler could not
 * list the program (a bad config); `out` is its own output then, so the caller can show it.
 *
 * A file under `dir` in the list means some import chain reached it, type-only imports included;
 * this is how a project's "does not depend on X" is proved, which a type checker cannot do while X
 * exists on disk: it resolves the import and reports nothing.
 */
export function filesUnder(
  config: string,
  dir: string,
): Promise<{ readonly ok: boolean; readonly files: readonly string[]; readonly out: string }> {
  return new Promise((resolve) => {
    const prefix = dir.endsWith("/") ? dir : dir + "/";
    const child = spawn(tsc(), ["-p", config, "--listFilesOnly"], {
      stdio: ["ignore", "pipe", "pipe"],
    });
    let out = "";
    const collect = (chunk: string): void => {
      out += chunk;
    };
    child.stdout.setEncoding("utf8");
    child.stderr.setEncoding("utf8");
    child.stdout.on("data", collect);
    child.stderr.on("data", collect);
    child.on("error", (e) => {
      resolve({ ok: false, files: [], out: String(e) });
    });
    child.on("close", (code) => {
      resolve({
        ok: code === 0,
        files: out.split("\n").filter((line) => line.startsWith(prefix)),
        out,
      });
    });
  });
}
