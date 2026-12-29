// SPDX-License-Identifier: Apache-2.0

/**
 * Type-checks every project in the repository at once, and reports EVERY failure.
 *
 *     bun run typecheck
 *
 * The projects are independent, so they run CONCURRENTLY and each one's verdict is reported whatever
 * the others did. The `&&` chain this replaces stopped at the first failure, which meant an error in
 * `src` hid every error everywhere else and a developer paid one round trip per project to find them
 * all — the same reasoning `scripts/check.ts` already applies to the lane it owns.
 *
 * The configs cannot be merged. `tsconfig.json` is also the BUILD config, so it cannot carry
 * `allowImportingTsExtensions` (TypeScript permits that only when nothing is emitted) which `bench/`
 * needs, and `bench/prior-art/` has its own dependency tree.
 */
import { spawn, spawnSync } from "node:child_process";
import { existsSync } from "node:fs";
import { join } from "node:path";
import { filesUnder, tsc } from "./typescript-program";

const PROJECTS: readonly (readonly string[])[] = [
  // The root config is also the build config; this one adds `noEmit` and resolves the package's
  // own name to source (its comment says why), so it needs no build.
  ["tsconfig.typecheck.json"],
  ["tsconfig.bench.json"],
  ["bench/prior-art/tsconfig.json"],
];

const compiler = tsc();
/**
 * Two checkers. `tsc` is the compiler consumers run, so it is the reference. `bun check` (the Bun
 * binary running this script) is several times faster (measured 0.11 s against 0.47 s on the root
 * project), so the commit hook asks for it alone with `--bun`. A full run uses BOTH, concurrently:
 * Bun's checker is not proven to report what `tsc` does, and a full run is where a disagreement
 * must surface. An error only `tsc` reports would otherwise pass the hook unseen; one only Bun
 * reports would block a commit that the reference accepts. `--no-script` because a `check` script
 * in `package.json` would otherwise run in its place.
 */
const CHECKERS = {
  tsc: (path: string, extra: readonly string[]) => [compiler, "-p", path, ...extra],
  bun: (path: string, extra: readonly string[]) => [
    process.execPath,
    "check",
    "--no-script",
    "-p",
    path,
    ...extra,
  ],
} as const;
type Checker = keyof typeof CHECKERS;
const checkers: readonly Checker[] = process.argv.includes("--bun") ? ["bun"] : ["tsc", "bun"];

const run = (
  checker: Checker,
  project: readonly string[],
): Promise<{ project: string; ok: boolean; out: string }> =>
  new Promise((resolve) => {
    const [path = "", ...extra] = project;
    const [command = "", ...argv] = CHECKERS[checker](path, extra);
    const label = `${path} (${checker})`;
    const child = spawn(command, argv, { stdio: ["ignore", "pipe", "pipe"] });
    let out = "";
    // Both streams: tsc reports diagnostics on stdout and its own failures (a missing config, a bad
    // flag) on stderr, and a run that reported neither would look identical to a clean one.
    const collect = (chunk: string): void => {
      out += chunk;
    };
    child.stdout.setEncoding("utf8");
    child.stderr.setEncoding("utf8");
    child.stdout.on("data", collect);
    child.stderr.on("data", collect);
    child.on("error", (e) => {
      resolve({ project: label, ok: false, out: String(e) });
    });
    child.on("close", (code) => {
      resolve({ project: label, ok: code === 0, out });
    });
  });

// The commit hook names the projects its change reaches; a config it names that is not listed here
// is a typo that would otherwise check nothing and pass.
const named = process.argv.slice(2).filter((arg) => arg !== "--bun");
const unknown = named.filter((name) => !PROJECTS.some(([path]) => path === name));
if (unknown.length > 0) throw new Error(`typecheck: unknown project ${unknown.join(", ")}`);
const selected =
  named.length === 0 ? PROJECTS : PROJECTS.filter(([path = ""]) => named.includes(path));
// The bench projects import the shipped `dist/`, which `clean-generated.sh` deletes. Without it
// they report dozens of TS2307 "cannot find module" errors that read as source defects, so a
// standalone run builds first. The gate never reaches this: its `build` edge runs before it.
if (
  selected.some(([path = ""]) => path.startsWith("bench/") || path === "tsconfig.bench.json") &&
  !existsSync(join(import.meta.dirname, "..", "dist", "index.d.ts"))
) {
  console.log("typecheck: dist/ is absent (cleanup removes it); building it first");
  const built = spawnSync(process.execPath, ["run", "build"], { stdio: "inherit" });
  if (built.status !== 0) throw new Error("typecheck: bun run build failed; fix the build first");
}
/**
 * The root project promises no dependency on `dist/` (its config's comment), and the commit hook
 * relies on it: it builds only for `bench/` paths. A type checker cannot keep that promise alone,
 * because a stray import of the build (even type-only, through a `bench/` module a test imports)
 * resolves whenever an earlier run left `dist/` in place, so the hook passed while a build lay
 * around and failed only on a freshly cleaned tree. With `dist/` absent the checkers report such
 * an import as an unresolved module; with it present, this fails on any file under `dist/` in the
 * root program (`filesUnder`), naming the files so the import can be found.
 */
const distFree = async (): Promise<{ project: string; ok: boolean; out: string }> => {
  const { ok, files, out } = await filesUnder(
    "tsconfig.typecheck.json",
    join(import.meta.dirname, "..", "dist"),
  );
  return {
    project: "tsconfig.typecheck.json (no dist/ in its program)",
    ok: ok && files.length === 0,
    out: ok
      ? files.slice(0, 3).join("\n") +
        `\n(${String(files.length)} files under dist/ in the root program)` +
        "\nThe root project reached the build. `tsc -p tsconfig.typecheck.json --explainFiles`" +
        " names the file importing dist/index.d.ts; follow that chain to the `bench/` module" +
        " that imports `dist/` (type-only imports count) and move the shape the root project" +
        " needs into a module that does not, as `Emitted` lives in `inspection-scope.ts`."
      : out,
  };
};
const results = await Promise.all([
  ...checkers.flatMap((checker) => selected.map((project) => run(checker, project))),
  ...(selected.some(([path]) => path === "tsconfig.typecheck.json") &&
  existsSync(join(import.meta.dirname, "..", "dist"))
    ? [distFree()]
    : []),
]);
const failed = results.filter((r) => !r.ok);

for (const r of failed) console.log(`--- ${r.project}\n${r.out.trimEnd()}`);
console.log(
  failed.length === 0
    ? `typecheck: ${String(selected.length)} projects passed (${checkers.join(" + ")})`
    : `typecheck: FAILED — ${failed.map((r) => r.project).join(", ")}`,
);
process.exitCode = failed.length === 0 ? 0 : 1;
