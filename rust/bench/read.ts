#!/usr/bin/env bun
// Read-route rows: how a caller gets a JSONL store's bytes, end to end.
// Each route runs in its own process ONE AT A TIME (routes compete for the page cache and RAM, and
// a 2 GB file at a time is the budget): one pass warms the page cache, then three fresh processes
// are counted and each figure is their minimum, so every route is judged on a cached file and one
// slow process (other load on the host) does not decide a row. Whole-process counts are right here: loading IS the job.
// Usage: PJR_BENCH_REAL=<file.jsonl> bun rust/bench/read.ts (the variable `insn.ts` real rows read, its
// first entry here), or bun rust/bench/read.ts <file.jsonl>.
import { $ } from "bun";

const file = process.argv[2] ?? process.env.PJR_BENCH_REAL?.split(":")[0];
if (file === undefined || file === "")
  throw new Error("usage: PJR_BENCH_REAL=<file.jsonl> bun rust/bench/read.ts");
const bench = import.meta.dir;
await $`bun ${bench}/../../scripts/rust/cargo.ts build -q --release --manifest-path ${bench}/Cargo.toml`;
const binary = `${bench}/target/release/rust-prior-art`;
const field = (out: string, pattern: RegExp) => Number(pattern.exec(out)?.[1] ?? Number.NaN);
const size = Bun.file(file).size;
console.log(
  `route   records  insn/B  wall ms  peak MiB  page faults (${(size / 2 ** 20).toFixed(0)} MiB file, cached)`,
);
const answers = new Map<string, number>();
for (const route of ["string", "bytes", "mmap", "stream"]) {
  const passes: string[] = [];
  for (const pass of [0, 1, 2, 3]) {
    // oxlint-disable-next-line no-await-in-loop -- one process at a time is the point (header).
    const run = await $`/usr/bin/time -l ${binary} read:${route}:${file}`.nothrow().quiet();
    const out = run.stdout.toString() + run.stderr.toString();
    if (run.exitCode !== 0)
      throw new Error(`read:${route} pass ${pass}: exit ${run.exitCode}\n${out}`);
    if (pass > 0) passes.push(out);
  }
  const least = (pattern: RegExp, scale = 1) => {
    const values = passes.map((out) => field(out, pattern) * scale);
    if (values.some((v) => !Number.isFinite(v)))
      throw new Error(`read:${route}: no ${pattern} in /usr/bin/time output`);
    return Math.min(...values);
  };
  const records = least(/"records":(\d+)/u);
  answers.set(route, records);
  const insn = least(/(\d+)\s+instructions retired/u);
  const wall = least(/([\d.]+) real/u, 1000);
  const peak = least(/(\d+)\s+peak memory footprint/u, 1 / 2 ** 20);
  const faults = least(/(\d+)\s+page faults/u) + least(/(\d+)\s+page reclaims/u);
  console.log(
    `${route.padEnd(7)} ${String(records).padStart(8)}  ${(insn / size).toFixed(2).padStart(6)}  ${wall.toFixed(0).padStart(7)}  ${peak.toFixed(0).padStart(8)}  ${faults}`,
  );
}
// Same input, same answer on every route (HLD P3): a route that counts differently is a defect.
if (new Set(answers.values()).size !== 1) {
  console.error(
    `read: routes disagree on the record count: ${[...answers].map(([route, n]) => `${route} ${n}`).join(", ")}`,
  );
  process.exitCode = 1;
}
