// SPDX-License-Identifier: Apache-2.0

import { spawn } from "node:child_process";
import { existsSync, writeFileSync } from "node:fs";
import { join, resolve } from "node:path";
import { expect, it } from "vitest";
import { scratchDir } from "../scripts/scratch";

const helper = resolve(import.meta.dirname, "../scripts/scratch.ts");

/** Runs `body` in a Bun child holding two scratch folders, SIGTERMs it once both exist. */
const terminated = async (work: string, body: string) => {
  const child = join(work, "child.ts");
  writeFileSync(
    child,
    `import { scratchDir } from ${JSON.stringify(helper)};
const a = scratchDir("pjr-scratch-a-");
const b = scratchDir("pjr-scratch-b-");
const timer = setInterval(() => {}, 1000);
${body}
console.log(JSON.stringify([a.path, b.path]));
`,
  );
  // Bun runs the child under either test runner: the helper is TypeScript with extensionless imports.
  const proc = spawn(process.versions.bun === undefined ? "bun" : process.execPath, [child], {
    stdio: ["ignore", "pipe", "inherit"],
  });
  // Readiness is the child's own report that both folders exist, never a delay.
  const folders = await new Promise<string[]>((done, fail) => {
    proc.stdout.once("data", (line: Buffer) => {
      done(JSON.parse(line.toString()) as string[]);
    });
    proc.once("exit", (code) => {
      fail(new Error(`child exited ${String(code)} before reporting`));
    });
  });
  expect(folders.every((dir) => existsSync(dir))).toBe(true);
  const exit = new Promise<number | null>((done) => {
    proc.once("exit", done);
  });
  proc.kill("SIGTERM");
  return { code: await exit, left: folders.filter((dir) => existsSync(dir)) };
};

// A stopped gate SIGTERMs every child (`check.ts`), and a signal skips `finally` and `using`, so the
// signal path is the only one that can leak. One process often holds several folders at once.
it("removes every live scratch folder when SIGTERM ends the process", async () => {
  using work = scratchDir("pjr-scratch-test-");
  expect(await terminated(work.path, "")).toEqual({ code: 143, left: [] });
});

// `check.ts` handles SIGTERM itself to report which steps were stuck; the helper must not exit
// under it, and the owner's own disposal removes the folders.
it("leaves a signal the process handles itself to that handler", async () => {
  using work = scratchDir("pjr-scratch-test-");
  const owner = `process.on("SIGTERM", () => {
  a[Symbol.dispose]();
  b[Symbol.dispose]();
  clearInterval(timer);
  process.exitCode = 7;
});`;
  expect(await terminated(work.path, owner)).toEqual({ code: 7, left: [] });
});
