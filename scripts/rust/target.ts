// SPDX-License-Identifier: Apache-2.0

import { existsSync, mkdirSync, readFileSync, rmSync, writeFileSync } from "node:fs";
import { join } from "node:path";

/**
 * Deletes a Cargo build tree that a different compiler built, then stamps it with `compiler`.
 *
 * A new compiler hashes every artifact anew and Cargo never deletes the old ones, so each toolchain
 * change would otherwise leave a whole dead tree behind. `compiler` is whatever names the compiler
 * exactly: a pinned toolchain name, or the version line of a moving one such as the nightly. Callers
 * run one build per tree at a time, so no concurrent build can lose its tree to this.
 */
export function freshTarget(dir: string, compiler: string): void {
  const stamp = join(dir, ".compiler");
  if (existsSync(dir) && (existsSync(stamp) ? readFileSync(stamp, "utf8") : "") !== compiler)
    rmSync(dir, { recursive: true });
  mkdirSync(dir, { recursive: true });
  writeFileSync(stamp, compiler);
}
