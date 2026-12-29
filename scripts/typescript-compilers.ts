import { resolve } from "node:path";

// HLD's compiler matrix also governs packed consumers; a new supported major enters here once.
export const TYPESCRIPT_PACKAGES = ["typescript-6", "typescript"] as const;
export const typeScriptCheckers = TYPESCRIPT_PACKAGES.map((name): string[] => [
  "node",
  resolve("node_modules", name, "bin/tsc"),
  "-p",
  ".",
  "--pretty",
  "false",
]);

// Bun's built-in checker judges types in fast lanes; it starts in about 0.15 s where a cold
// `node tsc` takes seconds. The matrix above stays for release analysis and packed consumers,
// which must answer for each supported compiler. `--no-script` keeps a `check` package script
// from replacing the checker; `--pretty false` prints the `file(line,col): error TS…` lines
// `api-compatibility.ts` parses. Under Node (vitest) the running binary is not Bun, so the
// repository's pinned `bun` on `PATH` checks instead.
export const bunChecker = [
  process.versions.bun === undefined ? "bun" : process.execPath,
  "check",
  "--no-script",
  "--pretty",
  "false",
];
