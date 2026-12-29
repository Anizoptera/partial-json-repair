// SPDX-License-Identifier: Apache-2.0

import { mkdirSync, realpathSync, writeFileSync } from "node:fs";
import { join } from "node:path";
import { afterAll, expect, it } from "vitest";
import { scratchDir } from "../scripts/scratch";
import { filesUnder } from "../scripts/typescript-program";

// `typecheck.ts` proves the root project never reaches the build with `filesUnder`. The case it
// exists for is a TYPE-ONLY import of a module under `dist/`: the type checker resolves it and
// reports nothing while a build exists, so only the program's file list shows it. Driven on a real
// two-file project with the real compiler, so a broken prefix, a wrong flag or a compiler that
// stops listing declaration files turns this red instead of making the guard silently vacuous.

// Real path: the compiler lists resolved paths, and macOS's temp directory is a symlink.
const scratch = scratchDir("pjr-program-");
const root = realpathSync(scratch.path);
afterAll(() => {
  scratch[Symbol.dispose]();
});
mkdirSync(join(root, "dist"));
writeFileSync(join(root, "dist", "index.d.ts"), "export interface Built { readonly x: number }\n");
writeFileSync(
  join(root, "reaches.ts"),
  'import type { Built } from "./dist/index.js";\nexport type T = Built;\n',
);
writeFileSync(join(root, "clean.ts"), "export const y = 1;\n");
const project = (name: string, file: string): string => {
  const config = join(root, name);
  writeFileSync(
    config,
    JSON.stringify({
      compilerOptions: { noEmit: true, module: "esnext", moduleResolution: "bundler", types: [] },
      files: [file],
    }),
  );
  return config;
};

it("lists a build file a type-only import reaches", async () => {
  const listed = await filesUnder(project("reaches.json", "reaches.ts"), join(root, "dist"));
  expect(listed.ok).toBe(true);
  expect(listed.files).toEqual([join(root, "dist", "index.d.ts")]);
});

it("lists nothing under the build for a project that never imports it", async () => {
  const listed = await filesUnder(project("clean.json", "clean.ts"), join(root, "dist"));
  expect(listed.ok).toBe(true);
  expect(listed.files).toEqual([]);
});

it("reports a project the compiler cannot list instead of an empty, passing list", async () => {
  const listed = await filesUnder(join(root, "missing.json"), join(root, "dist"));
  expect(listed.ok).toBe(false);
});
