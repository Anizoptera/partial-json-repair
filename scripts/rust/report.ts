// SPDX-License-Identifier: Apache-2.0
/**
 * Opens the evidence explorer (`evidence/state.html`) in the default browser, first re-rendering it
 * around its own embedded data with the current templates, styles and row modules.
 *
 *     bun run report            re-render, then open
 *     bun run report --no-open  re-render only (`screenshot.ts` and `explorer-check.ts` render
 *                               the current code themselves and never need this first)
 *
 * Reuse recorded answers and costs. Reconcile them with current declarations
 * and refresh throughput from the local capture without running benchmarks.
 */
import { reportData, writePage } from "./inspection";

const page = await writePage(await reportData());
// The desktop's own opener: `open` on macOS, the shell's `start` on Windows, `xdg-open` elsewhere.
const opener =
  process.platform === "darwin"
    ? ["open"]
    : process.platform === "win32"
      ? ["cmd", "/c", "start", ""]
      : ["xdg-open"];
if (!process.argv.includes("--no-open")) {
  const opened = Bun.spawnSync([...opener, page]);
  if (opened.exitCode !== 0)
    throw new Error(`could not open ${page} with ${opener[0]}: open it in a browser by hand`);
}
