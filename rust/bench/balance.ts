// SPDX-License-Identifier: Apache-2.0
// What a parser change costs everyone, while it is being written:
//   bun rust/bench/balance.ts [base-ref] [--feeds]        (default HEAD, all rows)
//
// A change that helps one kind of input often slows another, so every kind stands in one table:
// clean input small and large (what most calls send), then one repair per document, many repairs,
// cut input and surrounding prose, whole, repaired to text and streamed. Every axis stands beside
// the others for the same reason: instructions (steady on a busy machine), cycles and time (stalls
// and mispredicted branches instructions miss), allocations and bytes (memory callers pay for).
//
// It links only our crate (`lean/`), so both sides build in seconds where the full bench takes
// minutes. `insn.ts` adds the rivals and every other row once per finished batch.
import { existsSync, mkdirSync, renameSync, rmSync } from "node:fs";
import { $ } from "bun";
import { leanDelivery, leanReplay } from "../../scripts/rust/lean-answers";
import { sameObservation } from "./candidates";
import { exactPair, fixedFeedRows, profile } from "./profile";

const CLEAN = ["transcript/1024", "transcript/32768", "ladder/1024", "ladder/65536", "wide/4096"];
const SHAPES = ["floats/4096", "string/1048576", "cjk/32768"];
const DAMAGED = ["comma/65536", "dirty/32768", "cut/65536", "prose/4096"];
const KINDS = ["trailing-commas", "single-quotes", "unquoted-keys", "comments", "python-literals"];
const FEEDS = [
  ...fixedFeedRows,
  "ours-stream:dirty/32768",
  ...["roots/4096", "records-number/32768", "records-comma/32768", "damage-list-closer/32768"].map(
    (name) => `ours-stream:${name}`,
  ),
  "ours-view:damage-list-number/262144",
  "ours-stream:damage-records-closer/262144",
  // A values-only stream can skip the open text. Views must expose it even when
  // a character or an escape crosses the 4096-byte feed boundary.
  ...["ladder/65536", "cjk/32768", "transcript/32768"].flatMap((name) => [
    `ours-stream:${name}`,
    `ours-view:${name}`,
  ]),
];
const ROWS = [
  ...[...CLEAN, ...SHAPES, ...DAMAGED].map((name) => `ours:${name}`),
  ...KINDS.map((kind) => `ours:damage-${kind}/16384`),
  ...["transcript/32768", "dirty/32768", "cut/65536"].map((name) => `ours-repair:${name}`),
  // Records whose cost rests on what stands around each (`jobs.rs` `record_shapes`).
  ...["roots/4096", "records-number/32768", "records-list/32768"].map(
    (name) => `ours-many:${name}`,
  ),
  ...["damage-records-closer/262144", "damage-records-refused/262144"].map(
    (name) => `ours-many:${name}`,
  ),
  ...FEEDS,
];
const RUNS = 3;
/** A ratio past this on its axis is marked: about twice what two builds of one source differ by. */
const NOISE = { insn: 0.005, cycles: 0.05, time: 0.08, allocs: 0, bytes: 0 };
/** Cycles and time each wander on a busy machine, so a loss there counts when both show it. */
const PAIRED = ["cycles", "time"];

const args = process.argv.slice(2);
const base = args.find((arg) => arg !== "--feeds") ?? "HEAD";
// Git would report a flag as an unknown revision, long after the call.
if (base.startsWith("-")) {
  console.error("usage: bun rust/bench/balance.ts [base-ref] [--feeds]");
  process.exit(2);
}
const rows = args.includes("--feeds") ? FEEDS : ROWS;
const repo = (await $`git rev-parse --show-toplevel`.text()).trim();
// Asked before the case files, whose build takes minutes.
const served = await Bun.file(`${repo}/rust/bench/lean/src/main.rs`).text();
const unknown = rows.filter((row) => !served.includes(`"${row.split(":")[0]}" => bind!(`));
if (unknown.length > 0) {
  throw new Error(`lean/src/main.rs binds no call for ${unknown.join(", ")}: add its arm there`);
}
const home = `${process.env.TMPDIR ?? "/tmp"}/pjr-balance`;
const sides = { A: base, B: "working tree" };
type Side = keyof typeof sides;

/** The source of what makes the case files: the functions and constants `dump:` reaches, by name.
 * The rest of those files changes with every benchmark row, and rebuilding for that takes minutes. */
async function generators() {
  const sources = await Array.fromAsync(new Bun.Glob("rust/bench/src/**/*.rs").scan(repo));
  const texts = await Promise.all(
    sources.toSorted().map((file) => Bun.file(`${repo}/${file}`).text()),
  );
  // An item starts at the margin and ends where the next line closes it there.
  const items = texts.flatMap((text) =>
    Array.from(
      text.matchAll(
        /^(?:pub(?:\([^)]*\))? )?(?:const fn|fn|const|static) (\w+)(?:[^\n]*[;}]$|[^]*?^[}\]]\S*$)/gmu,
      ),
    ),
  );
  const wanted = new Set(["all_cases_with_large", "byte_cases"]);
  const taken = new Set<string>();
  for (let grown = true; grown;) {
    grown = false;
    for (const [source, name] of items) {
      if (name === undefined || !wanted.has(name) || taken.has(source)) continue;
      grown = true;
      taken.add(source);
      // Functions it calls and constants it reads: no word of a string or comment, no method.
      const code = source.replaceAll(/\/\/.*|r?#*"(?:\\[^]|[^"\\])*"#*/gu, "");
      for (const [word] of code.matchAll(/(?<![.\w])(?:[A-Z][A-Z_]+\b|[a-z_]\w*(?=\())/gu))
        wanted.add(word);
    }
  }
  if (taken.size < 10) throw new Error("balance: the case generators were not found by name");
  return [...taken].toSorted();
}

/** The case files, written once per version of their generators by the full bench. */
async function cases() {
  const hasher = new Bun.CryptoHasher("sha256");
  for (const source of await generators()) hasher.update(source);
  const dir = `${home}/cases-${hasher.digest("hex").slice(0, 12)}`;
  if (existsSync(dir)) return dir;
  console.error("balance: writing the case files once (the full bench builds, minutes)");
  await $`bun scripts/rust/cargo.ts run --release --manifest-path rust/bench/Cargo.toml -- dump:${dir}.part`
    .cwd(repo)
    .quiet();
  for (const old of new Bun.Glob("cases-*").scanSync({ cwd: home, onlyFiles: false }))
    if (`${home}/${old}` !== `${dir}.part`) rmSync(`${home}/${old}`, { recursive: true });
  renameSync(`${dir}.part`, dir);
  return dir;
}

/** Copies one side, so later edits touch nothing being measured, and builds it. */
async function build(side: Side) {
  const tree = `${home}/${side}`;
  mkdirSync(tree, { recursive: true });
  const parts = ["crates", "Cargo.toml", "Cargo.lock", "rust-toolchain.toml"];
  if (side === "A") {
    await $`rm -rf ${home}/base && mkdir -p ${home}/base`;
    await $`git -C ${repo} archive ${base} ${parts.map((part) => `rust/${part}`)} | tar -x -C ${home}/base`;
  }
  const from = side === "A" ? `${home}/base/rust` : `${repo}/rust`;
  // By content: an unchanged file keeps its time, so Cargo rebuilds only what changed.
  await $`rsync -rlc --delete --exclude target ${parts.map((part) => `${from}/${part}`)} ${tree}/rust/`;
  // The harness is this tree's on both sides, so only the crate differs.
  await $`rsync -rlc --delete --exclude target ${repo}/rust/bench/lean ${tree}/rust/bench/`;
  const done =
    await $`bun ${repo}/scripts/rust/cargo.ts build --release --manifest-path ${tree}/rust/bench/lean/Cargo.toml --target-dir ${tree}/target`
      .quiet()
      .nothrow();
  if (done.exitCode === 0) return;
  console.error(done.stderr.toString());
  console.error(`balance: FAILED, ${sides[side]} did not build; nothing was measured`);
  process.exit(1);
}

mkdirSync(home, { recursive: true });
const dir = await cases();
await Promise.all([build("A"), build("B")]);

type Reading = { calls: number; insn: number; cycles: number; time: number };
const binary = (side: Side) => `${home}/${side}/target/release/rust-lean`;
async function run(side: Side, row: string, calls?: number) {
  const [job = "", feed = "4096"] = row.split("@");
  const out = await $`${binary(side)} profile:${job} ${feed}`
    .env({
      ...process.env,
      PJR_BENCH_CASES: dir,
      PJR_PROFILE_MS: rows === FEEDS ? "4" : "20",
      PJR_PROFILE_CALLS: String(calls ?? ""),
    })
    .quiet()
    .nothrow();
  const text = out.stderr.toString();
  if (out.exitCode !== 0) throw new Error(`${row} on ${sides[side]}: ${text}`);
  const result = profile(out.stdout.toString(), job, Number(feed));
  const { bytes, nanos, allocs, allocated, loopInsn, loopCycles } = result;
  if (
    bytes === undefined ||
    bytes === 0 ||
    nanos === undefined ||
    nanos === 0 ||
    allocs === undefined ||
    allocated === undefined ||
    loopInsn === undefined ||
    loopCycles === undefined ||
    (calls !== undefined && result.calls !== calls)
  )
    throw new Error(
      `${row}: missing cost or wrong call count. Check rust-lean output before comparing.`,
    );
  return {
    ...result,
    bytes,
    nanos,
    allocs,
    allocated,
    retired: loopInsn,
    cycles: loopCycles,
  };
}

async function cost(
  side: Side,
  row: string,
  calls: number,
  first: Awaited<ReturnType<typeof run>>,
): Promise<Reading> {
  const { long, ok, insn, cyc } = await exactPair((n) => run(side, row, n), calls);
  if (!ok || !sameObservation(first, long) || !(insn > 0 && cyc > 0))
    throw new Error(
      `${row} on ${sides[side]}: unstable answer or counters. Check both exact runs.`,
    );
  return { calls, insn, cycles: cyc, time: long.nanos / long.calls };
}

const least = (readings: Reading[], axis: "insn" | "cycles" | "time") =>
  Math.min(...readings.map((reading) => reading[axis]));
/* oxlint-disable no-await-in-loop -- one process at a time: a neighbour moves cycles and time */
const worse: string[] = [];
console.log(
  `B/A, ${base} to the working tree; * = worse past noise\n${"row".padEnd(38)}insn/B    insn  cycles    time  allocs   bytes`,
);
for (const row of rows) {
  const sized = await run("B", row);
  const before = await run("A", row, 1);
  const calls = sized.calls;
  // Lengths can disagree on equal JSON, or agree on two different values.
  let matches = sameObservation(before, sized);
  if (row.startsWith("ours-repair:")) {
    const name = row.slice("ours-repair:".length).replaceAll("/", "-");
    const input = await Bun.file(`${dir}/${name}.json`).text();
    const prior = leanDelivery(binary("A"), row, input);
    matches = prior !== undefined && leanReplay(binary("B"))(row, input, prior)?.matched === true;
  }
  if (!matches || before.bytes !== sized.bytes) {
    worse.push(`${row} (delivery changed, replay both answers before ranking)`);
    continue;
  }
  const readings: Record<Side, Reading[]> = { A: [], B: [] };
  for (let i = 0; i < RUNS; i++)
    for (const side of ["A", "B"] as const)
      readings[side].push(await cost(side, row, calls, side === "A" ? before : sized));
  const ratio = {
    insn: least(readings.B, "insn") / least(readings.A, "insn"),
    cycles: least(readings.B, "cycles") / least(readings.A, "cycles"),
    time: least(readings.B, "time") / least(readings.A, "time"),
    // Both calls can borrow the input. Show zero cost on both sides explicitly.
    allocs: sized.allocs === 0 && before.allocs === 0 ? null : sized.allocs / before.allocs,
    bytes:
      sized.allocated === 0 && before.allocated === 0 ? null : sized.allocated / before.allocated,
  };
  const past = Object.entries(ratio)
    .filter(([axis, value]) => value !== null && value > 1 + NOISE[axis as keyof typeof NOISE])
    .map(([axis]) => axis);
  const slower = PAIRED.every((axis) => past.includes(axis));
  const lost = past.filter((axis) => slower || !PAIRED.includes(axis));
  if (lost.length > 0) worse.push(`${row} (${lost.join(", ")})`);
  const cells = Object.entries(ratio).map(([axis, value]) =>
    `${value === null ? "0→0" : value.toFixed(3)}${lost.includes(axis) ? "*" : " "}`.padStart(8),
  );
  const perByte = (least(readings.B, "insn") / sized.bytes).toFixed(2);
  console.log(`${row.padEnd(36)}${perByte.padStart(8)}${cells.join("")}`);
}
console.log(
  worse.length === 0
    ? `balance: no flagged losses on ${rows.length} ${rows === FEEDS ? "fixed-feed" : "measured"} rows`
    : `balance: WORSE ${worse.join(", ")}`,
);
process.exit(worse.length === 0 ? 0 : 1);
