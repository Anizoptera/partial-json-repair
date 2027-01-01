#!/usr/bin/env bun
// SPDX-License-Identifier: Apache-2.0

/**
 * Compares whole calls of the crate with an earlier commit: here within the minute, and on processors
 * this machine does not have.
 *
 * `here <commit> [<call>...]`
 *                   counts instructions and cycles of the working tree against `<commit>`, built for
 *                   this machine and for x86_64 with AVX2, which it translates: a gain on one that
 *                   costs the other shows at once. Without calls named, every published file through
 *                   every main call, and it fails when one costs more
 * `push`            sends the files of the checked commit to `origin` and collects what the free
 *                   runners print
 * `collect`         waits for the last run and prints it, pushing nothing
 * `remote <host> [<commit>]`
 *                   times the same calls on a Windows x86 machine reached by SSH, installing nothing
 * `answers`, `time` what a runner itself executes
 *
 * Pushing lives here so that every push meets the same conditions: `HLD.md` Permissions allows one
 * to run CI once the local gates passed for that commit, and nothing else. This never forces, never
 * pushes a tag and writes to no branch but its own.
 */
import { spawnSync } from "node:child_process";
import { copyFileSync, cpSync, linkSync, mkdirSync, readdirSync, writeFileSync } from "node:fs";
import { cpus } from "node:os";
import { basename, join } from "node:path";

import { benchFiles } from "../../rust/bench/bench-files";
import { checkedCommit } from "../owed";
import { findLeaks, leakReport, privateTokens } from "../private-tokens";
import { scratchDir } from "../scratch";

const ROOT = join(import.meta.dir, "..", "..");
/** The branch that holds only snapshots, and the workflow a push to it starts. */
const BRANCH = "cpus";
const WORKFLOW = "cpus.yml";
/** Each build, and what a processor must offer to run it. `again` is `default` under a second name:
 * what separates those two is noise. `before` is `default` of an earlier revision of the crates. */
const BUILDS = {
  default: { flags: "", needs: [] },
  again: { flags: "", needs: [] },
  before: { flags: "", needs: [] },
  avx2: { flags: "-Ctarget-cpu=x86-64-v3", needs: ["avx2", "bmi2"] },
} as const;
type Build = keyof typeof BUILDS;
/** A text of 4 MB with an escape about every hundred bytes, where no processor can learn its place. A
 * published file is read over and over, so there it learns every place, as it never does for a caller. */
const MESSAGE = "generated-message";
const generated = () => {
  let seed = 99;
  const below = (most: number) => {
    // oxlint-disable-next-line no-bitwise -- the generator every C library has, on 31 bits
    seed = (Math.imul(seed, 1_103_515_245) + 12_345) & 0x7f_ff_ff_ff;
    // oxlint-disable-next-line no-bitwise -- its low bits repeat soon
    return (seed >>> 9) % most;
  };
  const rare = [
    String.raw`\n`,
    String.raw`\n`,
    String.raw`\n`,
    String.raw`\"`,
    String.raw`\\`,
    "é",
  ];
  const text = Array.from(
    { length: 4 << 20 },
    () => rare[below(600)] ?? String.fromCharCode(97 + below(26)),
  );
  return `{"type":"user","content":"${text.join("")}"}`;
};
/** The files the calls read, in `into`. */
const caseFiles = async (into: string) => {
  const published = await benchFiles();
  for (const name of readdirSync(published))
    if (name.endsWith(".json"))
      try {
        linkSync(join(published, name), join(into, name));
      } catch {
        // The two folders may stand on different volumes.
        copyFileSync(join(published, name), join(into, name));
      }
  writeFileSync(join(into, `${MESSAGE}.json`), generated());
  return into;
};
/** Whole calls, `<call>:<published file>@<bytes a feed>`: text, numbers, escapes, short values,
 * indentation, a live view fed in tokens and in packets, text beyond ASCII, a search, a parse behind a
 * search, a write, and text as a JavaScript host holds it. */
const CALLS = [
  "ours:twitter",
  "ours:citm_catalog",
  "ours:canada",
  "ours:poet",
  "ours:github_events",
  "ours:twitterescaped",
  // One long text full of escapes, and many with few: both are read by blocks once long enough, which only
  // pays where the processor cannot foresee the escapes.
  "ours:event_stacktrace_10kb",
  "ours-stream:event_stacktrace_10kb@4096",
  "ours-stream:gsoc-2018@4096",
  `ours:${MESSAGE}`,
  `ours-stream:${MESSAGE}@4096`,
  `ours-skip:${MESSAGE}`,
  "ours-skip:event_stacktrace_10kb",
  "ours:jiter-string_array",
  "ours:jiter-short_numbers",
  "ours-repair:twitter",
  "ours-typed:twitter",
  "ours-skip:twitter",
  "ours-skip:jiter-string_array",
  "ours-stream:twitter@4096",
  "ours-view:github_events@4096",
  "ours-view:github_events@16",
  "ours-stream:poet@4096",
  "ours-view:poet@16",
  "ours-texts:twitter",
  "ours-last:twitter",
  // One member of each record: what helps a walk through a short text took this a fiftieth more.
  "path=statuses.*.user.name:twitter",
  "ours-last-parse:twitter",
  "ours-write:twitter",
  // Numbers are converted when a value is used, on each processor by steps of its own.
  "ours-walked:canada",
  "ours-walked:numbers",
  "ours-walked:twitter",
  // Every value used once with no document made. What each call prepares shows on the short text alone.
  "ours-gather:twitter",
  "ours-gather:canada",
  "ours-gather:gsoc-2018",
  "ours-gather:twitterescaped",
  "ours-gather:jiter-x100",
  // Into a value read before: one path, then a thousand records by place and by name.
  "ours-pointer:twitter",
  "ours-items:twitter",
  "ours-members:twitter",
  // The same text in another form took up to forty times as much, and no row showed it.
  "ours-utf16:poet",
  "ours-lone:twitter",
  "ours-utf16-stream:twitter@4096",
  "ours-utf16-stream:twitter@16",
  "ours-utf16-view:github_events@16",
  "ours-lone-view:github_events@16",
];
const ROUNDS = 7;
const MS = 60;

const run = (cmd: string[], options: { env?: Record<string, string>; quiet?: boolean } = {}) => {
  const [program = "", ...args] = cmd;
  const done = spawnSync(program, args, {
    cwd: ROOT,
    encoding: "utf8",
    env: { ...process.env, ...options.env },
    maxBuffer: 1 << 28,
    stdio: options.quiet === true ? "pipe" : ["ignore", "pipe", "inherit"],
  });
  if (done.error !== undefined) throw done.error;
  if (done.status !== 0)
    throw new Error(`${cmd.join(" ")} exited ${done.status}\n${done.stderr ?? ""}`);
  return done.stdout.trim();
};
const cargo = async (args: string[], flags: string) => {
  const status = await Bun.spawn([process.execPath, "scripts/rust/cargo.ts", ...args], {
    cwd: ROOT,
    env: { ...process.env, RUSTFLAGS: flags },
    stdio: ["ignore", "inherit", "inherit"],
  }).exited;
  if (status !== 0) throw new Error(`cargo ${args.join(" ")} exited ${status}`);
};

/** What this processor offers, as the compiler names it. */
const offered = () =>
  new Set(
    Array.from(
      run(["rustc", "--print", "cfg", "-Ctarget-cpu=native"]).matchAll(/target_feature="(.+)"/gu),
      ([, name]) => name,
    ),
  );
const runnable = (features: ReadonlySet<string | undefined>) =>
  (Object.keys(BUILDS) as Build[]).filter(
    (build) => build !== "before" && BUILDS[build].needs.every((feature) => features.has(feature)),
  );

/** What decides which vectors the crate finds at run time. */
const processor = (features: ReadonlySet<string | undefined>) =>
  `processor: ${cpus()[0]?.model}, ${["avx512bw", "avx2", "neon"].find((name) => features.has(name)) ?? "neither AVX2 nor NEON"}`;

/** Every process of a comparison, each round in the reverse order of the last, so that a machine
 * that slows down or speeds up meets each build alike. */
const plan = (builds: readonly Build[]) =>
  Array.from({ length: ROUNDS }, (_, round) =>
    CALLS.flatMap((call) =>
      (round % 2 === 0 ? builds : builds.toReversed()).map((build) => ({ build, call })),
    ),
  ).flat();
/** The program's arguments for a call. */
const argumentsOf = (call: string) => {
  const [spec = "", feed] = call.split("@");
  return feed === undefined ? [`profile:${spec}`] : [`profile:${spec}`, feed];
};
const lean = async (build: Build, target: string[], sources = ROOT) => {
  const dir = `rust/target/cpus/${build}`;
  const { flags } = BUILDS[build];
  const manifest = join(sources, "rust/bench/lean/Cargo.toml");
  const command = `build --release --target-dir ${dir} --features jobs`;
  await cargo([...command.split(" "), "--manifest-path", manifest, ...target], flags);
  return join(ROOT, dir, target[1] ?? "", "release", "rust-lean");
};

/** The crates of `commit` in a folder of their own, under the program that times today's. */
const earlier = (commit: string, into: string) => {
  const parts = ["rust/Cargo.toml", "rust/crates"];
  const archive = spawnSync("git", ["archive", commit, ...parts], {
    cwd: ROOT,
    maxBuffer: 1 << 28,
  });
  if (archive.status !== 0) throw new Error(archive.stderr.toString());
  const untar = spawnSync("tar", ["-x"], { cwd: into, input: archive.stdout });
  if (untar.status !== 0) throw new Error(untar.stderr.toString());
  cpSync(join(ROOT, "rust/bench/lean"), join(into, "rust/bench/lean"), {
    recursive: true,
    filter: (path) => basename(path) !== "target",
  });
  return into;
};

/** The last snapshot with other crates than this one: the same ones again would only show noise. */
const lastOther = () => {
  const cratesOf = (commit: string) => run(["git", "rev-parse", `${commit}:rust/crates`]);
  const before = run(["git", "rev-list", "HEAD^"]).split("\n");
  const now = cratesOf("HEAD");
  return before.find((commit) => cratesOf(commit) !== now) ?? "HEAD^";
};
/** What the program prints for a call. */
interface Measured {
  readonly nanos: number;
  readonly calls: number;
  readonly bytes: number;
  readonly answer: number;
}
const middle = (values: readonly number[]) =>
  values.toSorted((a, b) => a - b)[values.length >> 1] ?? Number.NaN;
/** Each build's time against `default`, paired within a round. */
const compare = (
  builds: readonly Build[],
  taken: { build: Build; call: string; line: string }[],
) => {
  const times = new Map<string, number[]>();
  const answers = new Map<string, Set<number>>();
  for (const { build, call, line } of taken) {
    const { nanos, calls, bytes, answer } = JSON.parse(line) as Measured;
    // A call that answers nothing counts 0.
    const time = answer === 0 ? Number.NaN : nanos / calls / bytes;
    if (!(time > 0)) throw new Error(`no measurement: ${call} ${line}`);
    const key = `${build} ${call}`;
    times.set(key, [...(times.get(key) ?? []), time]);
    answers.set(call, (answers.get(call) ?? new Set()).add(answer));
  }
  for (const [call, given] of answers)
    if (given.size !== 1) throw new Error(`the builds answer ${call} differently`);
  console.log(`${"call".padEnd(42)} ns/byte  ${builds.slice(1).join("  ")}  (time / default)`);
  for (const call of CALLS) {
    const base = times.get(`default ${call}`) ?? [];
    const ratios = builds.slice(1).map((build) => {
      const own = times.get(`${build} ${call}`) ?? [];
      const each = own.map((time, round) => time / (base[round] ?? Number.NaN));
      return `${middle(each).toFixed(3)} [${Math.min(...each).toFixed(2)}-${Math.max(...each).toFixed(2)}]`;
    });
    console.log(`${call.padEnd(42)} ${middle(base).toFixed(3)}  ${ratios.join("  ")}`);
  }
};

/** The tests of the crate and its kernels in every build this processor runs. */
const answers = async () => {
  console.log(processor(offered()));
  const builds = runnable(offered()).filter((build) => build !== "again");
  console.log(`answers of the builds: ${builds.join(", ")}`);
  // Once, in front of the builds that each ask for them.
  await benchFiles();
  await Promise.all(
    builds.map((build) => {
      const command = `test --manifest-path rust/Cargo.toml --target-dir rust/target/cpus/tests-${build}`;
      return cargo(
        `${command} -p partial-json-repair-kernels -p partial-json-repair --all-features`.split(
          " ",
        ),
        BUILDS[build].flags,
      );
    }),
  );
};
/** Whole calls in each build. */
const time = async () => {
  const builds = runnable(offered());
  console.log(`${processor(offered())}; builds: ${builds.join(", ")}`);
  using files = scratchDir("pjr-cpus-");
  const cases = await caseFiles(files.path);
  using old = scratchDir("pjr-cpus-");
  // A runner holds the last two snapshots.
  if (spawnSync("git", ["cat-file", "-e", "HEAD^:rust/bench/lean"], { cwd: ROOT }).status === 0)
    builds.push("before");
  const programs = new Map(
    await Promise.all(
      builds.map(async (build) => {
        const sources = build === "before" ? earlier(lastOther(), old.path) : ROOT;
        return [build, await lean(build, [], sources)] as const;
      }),
    ),
  );
  // The allocator keeps its default settings, as a caller has them: tuned ones hid that a long stream
  // waited on Linux for memory it had just given back (`reserve_as_last` in `yy.rs`).
  const env = { PJR_BENCH_CASES: cases, PJR_PROFILE_MS: String(MS) };
  compare(
    builds,
    plan(builds).map(({ build, call }) => ({
      build,
      call,
      line: run([programs.get(build) ?? "", ...argumentsOf(call)], { env, quiet: true }),
    })),
  );
};

/** What one call costs (`least` in `rust/bench/lean/src/rusage.rs`). For this machine's own processor
 * it repeats to a few thousandths of a percent under any load. Translated x86 code does not: one program
 * counted twice can differ by several percent. */
interface Cost {
  readonly insn: number;
  readonly cycles: number;
  readonly answer: number;
}
/** Every published file through the calls most work goes through, and one row of each other call. */
const everyCall = (cases: string) => [
  ...new Set([
    ...readdirSync(cases)
      .filter((name) => name.endsWith(".json"))
      .map((name) => name.slice(0, -".json".length))
      .flatMap((name) =>
        [
          "ours:",
          // Loops of their own around the same steps: what `parse` gains, these have lost.
          "ours-iter:",
          "ours-walked:",
          "ours-repair:",
          "ours-stream:|@4096",
          "ours-stream:|@16",
          "ours-view:|@4096",
        ].map((call) => (call.includes("|") ? call.replace("|", name) : call + name)),
      ),
    ...CALLS,
  ]),
];
/** Below this a ratio is the last digit of the count. */
const LEVEL = 0.0005;
/** How often a call that looks dearer is counted again. */
const TURNS = 12;
/** The same program counted again and again lands on both sides of its middle count, so another whose
 * every count lies above that middle is dearer. One whose least count lies below it may be the same. */
const dearer = (after: Cost, before: readonly number[]) =>
  after.insn > middle(before) * (1 + LEVEL);
const least = (a: Cost, b: Cost): Cost => ({
  insn: Math.min(a.insn, b.insn),
  cycles: Math.min(a.cycles, b.cycles),
  answer: a.answer === b.answer ? a.answer : Number.NaN,
});

/** The loop while a change is made: only the crate is built, no rival, so an answer takes a minute.
 * Without calls named, all of them, and what moved. */
const here = async (commit: string, named: readonly string[]) => {
  using files = scratchDir("pjr-cpus-");
  const cases = await caseFiles(files.path);
  using old = scratchDir("pjr-cpus-");
  const sources = earlier(commit, old.path);
  const targets = [[], ["--target", "x86_64-apple-darwin"]];
  const programs = await Promise.all(
    targets.map((target) =>
      Promise.all([lean("before", target, sources), lean("default", target)]),
    ),
  );
  const env = {
    ...process.env,
    PJR_BENCH_CASES: cases,
    PJR_LEAST: "1",
    ROSETTA_ADVERTISE_AVX: "1",
  };
  const cost = async (program: string, call: string) => {
    const child = Bun.spawn([program, ...argumentsOf(call)], { env, stderr: "pipe" });
    const [out, err, code] = await Promise.all([
      child.stdout.text(),
      child.stderr.text(),
      child.exited,
    ]);
    if (code !== 0) throw new Error(`${call}: ${err}`);
    return JSON.parse(out) as Cost;
  };
  // `insn.ts` writes a published file `file/<name>`, here it is the name alone.
  const calls =
    named.length > 0 ? named.map((call) => call.replace(":file/", ":")) : everyCall(cases);
  const left = [...calls.entries()];
  const lines: { text: string; most: number; fewest: number; worse: boolean }[] = [];
  const refused: string[] = [];
  // A few at a time: more would only wait for each other.
  const work = async () => {
    for (let next = left.shift(); next !== undefined; next = left.shift()) {
      const [nth, call] = next;
      const pairs: [Cost, Cost][] = [];
      let worse = false;
      for (const [before, after] of programs) {
        // oxlint-disable-next-line no-await-in-loop -- one program at a time: both at once would slow each other
        let pair: [Cost, Cost] = [await cost(before, call), await cost(after, call)];
        const counted = [pair[0].insn];
        // Fresh memory and the translation of x86 move some counts by a few percent.
        for (let turn = 0; turn < TURNS && pair[1].insn > pair[0].insn * (1 + LEVEL); turn++) {
          // oxlint-disable-next-line no-await-in-loop -- as above
          const again = await cost(before, call);
          counted.push(again.insn);
          // oxlint-disable-next-line no-await-in-loop -- as above
          pair = [least(pair[0], again), least(pair[1], await cost(after, call))];
        }
        worse ||= dearer(pair[1], counted);
        pairs.push(pair);
      }
      // A file no value stands in is no work to compare.
      if (pairs.every(([before, after]) => before.answer === 0 && after.answer === 0)) {
        refused.push(call);
        continue;
      }
      const ratios = pairs.map(([before, after]) => after.insn / before.insn);
      const text = pairs.map(([before, after], cpu) => {
        const differs = before.answer === after.answer ? "" : ", ANSWERS DIFFER";
        return `B/A ${ratios[cpu]?.toFixed(4)} instructions, ${(after.cycles / before.cycles).toFixed(4)} cycles${differs}`;
      });
      const differs = text.some((each) => each.includes("DIFFER"));
      lines[nth] = {
        text: `\`${call}\` ${text.join("; x86 ")}`,
        most: differs ? Infinity : Math.max(...ratios),
        fewest: Math.min(...ratios),
        worse: worse || differs,
      };
    }
  };
  await Promise.all(Array.from({ length: 4 }, work));
  const all = lines.filter(Boolean);
  if (named.length > 0) {
    for (const { text } of all) console.log(text);
    if (refused.length > 0) throw new Error(`no answer: ${refused.join(" ")}`);
    return;
  }
  const byMost = all.filter(({ most }) => most > 1 + LEVEL).toSorted((a, b) => b.most - a.most);
  const worse = byMost.filter((line) => line.worse);
  const unsettled = byMost.filter((line) => !line.worse);
  const better = all.filter(({ most, fewest }) => most <= 1 + LEVEL && fewest < 1 - LEVEL);
  console.log(
    `WORSE ${worse.length}, better ${better.length}, within what the old program varies by ${unsettled.length}, of ${all.length} calls; ${refused.length} without an answer`,
  );
  for (const { text } of worse) console.log(`worse ${text}`);
  for (const { text } of unsettled) console.log(`unsettled ${text}`);
  for (const { text } of better.toSorted((a, b) => a.fewest - b.fewest).slice(0, 12))
    console.log(`better ${text}`);
  if (worse.length > 0) process.exitCode = 1;
};

/** The programs run from a folder of their own on the other machine, which is removed with them. */
const remote = async (host: string, commit?: string) => {
  const target = "x86_64-pc-windows-gnu";
  run(["rustup", "target", "add", target]);
  using files = scratchDir("pjr-cpus-");
  const cases = await caseFiles(files.path);
  // This machine's processor cannot say what that one offers; one that lacks AVX2 fails at once.
  const builds: Build[] = [
    "default",
    "again",
    ...(commit === undefined ? [] : ["before" as const]),
    "avx2",
  ];
  const dir = `pjr-cpus-${process.pid}`;
  using scratch = scratchDir("pjr-cpus-");
  using old = scratchDir("pjr-cpus-");
  mkdirSync(join(scratch.path, dir));
  await Promise.all(
    builds.map(async (build) => {
      const sources = build === "before" && commit !== undefined ? earlier(commit, old.path) : ROOT;
      const program = await lean(build, ["--target", target], sources);
      copyFileSync(`${program}.exe`, join(scratch.path, dir, `${build}.exe`));
    }),
  );
  for (const name of new Set(CALLS.map((call) => call.replaceAll(/^[^:]+:|@.*$/gu, ""))))
    copyFileSync(join(cases, `${name}.json`), join(scratch.path, dir, `${name}.json`));
  const steps = plan(builds);
  const script = [
    "$ErrorActionPreference = 'Stop'",
    `Set-Location "$HOME/${dir}"`,
    `$env:PJR_BENCH_CASES = '.'; $env:PJR_PROFILE_MS = '${MS}'`,
    ...steps.map(({ build, call }) => `& ./${build}.exe ${argumentsOf(call).join(" ")}`),
    "",
  ].join("\n");
  await Bun.write(join(scratch.path, dir, "run.ps1"), script);
  try {
    run(["scp", "-q", "-r", join(scratch.path, dir), `${host}:${dir}`]);
    const lines = run([
      "ssh",
      host,
      `powershell -NoProfile -ExecutionPolicy Bypass -File "$HOME/${dir}/run.ps1"`,
    ])
      .split(/\r?\n/u)
      .filter((line) => line.startsWith("{"));
    if (lines.length !== steps.length)
      throw new Error(`${lines.length} of ${steps.length} calls answered`);
    compare(
      builds,
      steps.map(({ build, call }, at) => ({ build, call, line: lines[at] ?? "" })),
    );
  } finally {
    run(["ssh", host, `Remove-Item -Recurse -Force "$HOME/${dir}" -ErrorAction SilentlyContinue`]);
  }
};

const git = (...args: string[]) => run(["git", ...args]);
/** The snapshot the runners were last given. */
const published = () => {
  const listed = git("ls-remote", "origin", `refs/heads/${BRANCH}`);
  return listed === "" ? undefined : listed.split("\t")[0];
};
/** The runners test files, so one commit of the checked files is all that is published: the commits
 * behind them stay here, with every name an old one may hold. It follows the last snapshot, so no push
 * replaces anything. */
const push = async () => {
  if (git("status", "--porcelain", "--untracked-files=no") !== "")
    throw new Error("commit the working tree first: the runners test the commit");
  const head = git("rev-parse", "HEAD");
  if (checkedCommit() !== head)
    throw new Error(
      `run \`bun run check\` on ${head.slice(0, 8)} first: only a green commit is sent`,
    );
  git("fetch", "--quiet", "origin", "main");
  const last = published();
  if (last !== undefined) git("fetch", "--quiet", "origin", last);
  const parent = last ?? git("rev-parse", "origin/main");
  if (git("rev-parse", `${parent}^{tree}`) !== git("rev-parse", `${head}^{tree}`)) {
    const tokens = privateTokens();
    if (tokens.length === 0) throw new Error("no private names to look for: .private is missing");
    const added = git("diff", "-U0", "--no-color", parent, head).split("\n");
    const leaks = findLeaks(
      added.filter((line) => !line.startsWith("-")).map((line) => ["files", line]),
      tokens,
    );
    if (leaks.length > 0) throw new Error(leakReport("push", leaks).join("\n"));
    const message = "test: the files of one checked commit, for the runners";
    const snapshot = git("commit-tree", "-S", "-p", parent, "-m", message, `${head}^{tree}`);
    git("push", "--no-follow-tags", "origin", `${snapshot}:refs/heads/${BRANCH}`);
  }
  await collect();
};

interface Run {
  readonly databaseId: number;
  readonly url: string;
}
interface Job {
  readonly databaseId: number;
  readonly name: string;
  readonly conclusion: string;
}
/** Waits for the run of the last snapshot and keeps what it printed. */
const collect = async () => {
  const snapshot = published();
  if (snapshot === undefined) throw new Error("nothing was pushed yet");
  const find = () =>
    (
      JSON.parse(
        run(
          `gh run list --workflow ${WORKFLOW} --commit ${snapshot} --json databaseId,url --limit 1`.split(
            " ",
          ),
        ),
      ) as Run[]
    )[0];
  let started = find();
  // GitHub lists a run some seconds after the push that starts it.
  for (let wait = 2; started === undefined; wait *= 2) {
    if (wait > 256) throw new Error("GitHub never listed a run for the push");
    // oxlint-disable-next-line no-await-in-loop -- each look waits for the one before it
    await Bun.sleep(wait * 1000);
    started = find();
  }
  const id = String(started.databaseId);
  console.log(started.url);
  const watched = spawnSync("gh", ["run", "watch", id, "--exit-status", "--interval", "30"], {
    cwd: ROOT,
    stdio: "ignore",
  });
  // One job at a time: a job that never got a machine has no log, and asking for all of them at once
  // then answers with none.
  const { jobs } = JSON.parse(
    run(["gh", "run", "view", id, "--json", "jobs"], { quiet: true }),
  ) as {
    readonly jobs: readonly Job[];
  };
  const log = jobs
    .filter((job) => job.conclusion !== "cancelled")
    .map((job) =>
      run(["gh", "run", "view", "--job", String(job.databaseId), "--log"], { quiet: true }),
    )
    .join("\n");
  const file = join(ROOT, "evidence", "cpus", `${snapshot.slice(0, 8)}.log`);
  await Bun.write(file, log);
  console.log(`whole log: ${file}`);
  for (const line of log.split("\n")) {
    const [job = "", , text = ""] = line.split("\t");
    const shown = text.replace(/^\S+Z /u, "");
    if (/^(?:processor|answers of|call |ours|test result|error|panicked)/u.test(shown))
      console.log(`${job}: ${shown}`);
  }
  const failed = jobs.filter((job) => job.conclusion !== "success");
  for (const job of failed) console.log(`${job.name}: ${job.conclusion}`);
  if (watched.status !== 0) throw new Error(`not every job passed: ${started.url}`);
};

const [verb, host, commit, ...calls] = process.argv.slice(2);
if (verb === "push") await push();
else if (verb === "collect") await collect();
else if (verb === "here" && host !== undefined)
  await here(host, commit === undefined ? [] : [commit, ...calls]);
else if (verb === "answers") await answers();
else if (verb === "time") await time();
else if (verb === "remote" && host !== undefined) await remote(host, commit);
else {
  console.error(
    "usage: bun scripts/rust/cpus.ts here <commit> [<call>...] | push | collect | remote <host> [<commit>] | answers | time",
  );
  process.exit(2);
}
