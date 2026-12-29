// Paired A/B timing of two builds of this bench: `bun rust/bench/ab.ts [base-ref] [repetitions]`.
//
// `AB_CASES=ladder/65536,wide/512 bun rust/bench/ab.ts` times only those cases (exact names, comma-separated), for a loop that answers in seconds; the base ref must already contain the filter, or A times every case.
//
// Why concurrent pairs: this machine is never idle (other agents, builds and models), and back-to-back
// runs of one build differ by up to about half. Each repetition starts A and B as fresh processes AT
// THE SAME TIME (Duet benchmarking), so both arms take the same interference and the per-pair
// ratio cancels it; sequential A-then-B pairs let load change between the arms. The arms are two
// builds of one workload, the case where shared interference cancels; they do compete for the
// shared caches, which is why the A/A band below is read under the same schedule. The verdict is the
// geometric mean of the per-pair ratios with their range. Executed work per call, which load barely moves, comes from
// `insn.ts`: this bench loops until its timing converges, so a whole-process instruction count
// depends on how many iterations ran and differs between identical builds.
//
// A is `base-ref` (default HEAD) exported with `git archive`, B is the working tree. Allocation
// counts repeat exactly, so they are compared once, not paired.
//
// Read a ratio against the layout-noise band of an A/A run (`ab.ts` on a clean tree: B equals A).

import { $ } from "bun";
import { join, resolve } from "node:path";
import { pinRepositoryRuntimes } from "../../bench/prior-art/runtimes";
import { scratchDir } from "../../scripts/scratch";

// Measured A/A band under this schedule, one line per CPU that produced it; a B/A ratio inside it is
// no evidence. Apple M4 Max, concurrent pairs, 5 repetitions at load average 48-70: per-case geomeans
// 0.984-1.010, single pairs 0.971-1.024 (read 2026-11-28).
const NOISE =
  "geomean about ±2%, single pairs about ±3% on Apple M4 Max under load; unmeasured on other CPUs";

type Row = { case: string; ns: number; allocs: number; allocBytes: number };

// Ratios multiply, so their central value is the geometric mean: a 0.5 and a 2.0 cancel to 1.
const geomean = (values: number[]): number =>
  Math.exp(values.reduce((sum, value) => sum + Math.log(value), 0) / values.length);

const root = resolve(import.meta.dir, "../..");
const usage = "usage: bun rust/bench/ab.ts [base-ref] [repetitions]";
const base = process.argv[2] ?? "HEAD";
// A flag or a mistyped ref used to reach `git archive` and fail inside `tar` with an archive-format
// error that names neither the argument nor the usage.
if (base === "-h" || base === "--help") {
  console.log(usage);
  process.exit(0);
}
if (
  (await $`git -C ${root} rev-parse --verify --quiet ${`${base}^{commit}`}`.nothrow().quiet())
    .exitCode !== 0
) {
  console.error(`ab.ts: ${base} is not a commit\n${usage}`);
  process.exit(2);
}
const repetitions = Number(process.argv[3] ?? 3);
if (!Number.isInteger(repetitions) || repetitions < 1) {
  console.error(`ab.ts: repetitions must be a positive integer, got ${process.argv[3]}\n${usage}`);
  process.exit(2);
}
using folder = scratchDir("pjr-ab-");
const scratch = folder.path;

const build = async (tree: string, target: string): Promise<string> => {
  // Cargo names the executable it built; a guessed path breaks when a wrapper relocates outputs.
  const messages =
    await $`bun ${join(root, "scripts/rust/cargo.ts")} build --release --bin rust-prior-art --message-format=json --manifest-path ${join(tree, "rust/bench/Cargo.toml")} --target-dir ${target}`.text();
  const executables = messages
    .split("\n")
    .filter((line) => line.startsWith("{"))
    .map((line) => JSON.parse(line) as { reason?: string; executable?: string | null })
    .filter((entry) => entry.reason === "compiler-artifact" && typeof entry.executable === "string")
    .map((entry) => entry.executable as string);
  const [binary] = executables;
  if (binary === undefined || binary === "" || executables.length !== 1)
    throw new Error(`expected one bench executable, got ${executables.length}`);
  return binary;
};

const run = async (binary: string): Promise<Row[]> =>
  (await $`${binary} ab`.text())
    .trim()
    .split("\n")
    // An `AB_CASES` naming no case prints nothing; `"".split` still yields one empty line.
    .filter((line) => line !== "")
    .map((line) => JSON.parse(line) as Row);
// A misspelt name is otherwise silently dropped, and the run times fewer cases than were asked for.
const requested = (process.env.AB_CASES ?? "").split(",").filter((name) => name !== "");
const refuseUnknownCases = (rows: readonly Row[]): void => {
  const missing = requested.filter((name) => !rows.some((row) => row.case === name));
  if (missing.length > 0)
    throw new Error(
      `AB_CASES names no bench case: ${missing.join(", ")}. Names are exact, as the bench prints them (${rows[0]?.case ?? "ladder/65536"}); unset AB_CASES to list every case.`,
    );
};

{
  const cpu =
    process.platform === "darwin"
      ? (await $`sysctl -n machdep.cpu.brand_string`.text()).trim()
      : (await $`lscpu`.text()).match(/Model name:\s*(.+)/u)?.[1];
  console.log(
    `cpu ${cpu}; A=${base}, B=working tree; ${repetitions} repetitions; noise band: ${NOISE}`,
  );
  const treeA = join(scratch, "a");
  await $`mkdir -p ${treeA}`;
  await $`git -C ${root} archive ${base} | tar -x -C ${treeA}`;
  // The archive holds tracked files only; the bench builds without node_modules.
  pinRepositoryRuntimes(scratch);
  // Separate target directories, so the two builds share no lock and run at once.
  const [binaryA, binaryB] = await Promise.all([
    build(treeA, join(scratch, "target-a")),
    build(root, join(scratch, "target-b")),
  ]);
  // Pair within each repetition before aggregating. A duplicate or missing
  // case in an earlier run must not disappear behind a complete final pair.
  const samples = new Map<string, { a: Row; b: Row; ratios: number[] }>();
  for (let repetition = 0; repetition < repetitions; repetition++) {
    // oxlint-disable-next-line no-await-in-loop -- repetitions run one after another; within one, both arms run at once.
    const [left, right] = await Promise.all([run(binaryA), run(binaryB)]);
    refuseUnknownCases(right);
    if (
      left.length === 0 ||
      left.length !== right.length ||
      (repetition > 0 && left.length !== samples.size)
    )
      throw new Error(`Incomplete A/B case set in repetition ${repetition + 1}`);
    for (const [index, a] of left.entries()) {
      const b = right[index];
      const ratios = samples.get(a.case)?.ratios ?? [];
      if (!a.case || !b || b.case !== a.case || ratios.length !== repetition)
        throw new Error(`Unpaired or duplicate case ${a.case} in repetition ${repetition + 1}`);
      if (![a.ns, b.ns].every((n) => Number.isFinite(n) && n > 0))
        throw new Error(`Invalid timing for ${a.case} in repetition ${repetition + 1}`);
      ratios.push(b.ns / a.ns);
      samples.set(a.case, { a, b, ratios });
    }
  }
  for (const { a: row, b, ratios } of samples.values()) {
    const alloc = row.allocs === b.allocs ? `${row.allocs}` : `${row.allocs}->${b.allocs}`;
    const bytes =
      row.allocBytes === b.allocBytes ? `${row.allocBytes}` : `${row.allocBytes}->${b.allocBytes}`;
    console.log(
      `${row.case.padEnd(22)} B/A geomean ${geomean(ratios).toFixed(3)} [${ratios.map((r) => r.toFixed(3)).join(" ")}]  allocs ${alloc}  bytes ${bytes}`,
    );
  }
}
