// SPDX-License-Identifier: Apache-2.0

/**
 * The maintained speed baseline: every library, every case, every runtime on this machine, in one
 * committed file a release is checked against.
 *
 *     bun bench/prior-art/baseline.ts            # measure, and name the cells that moved
 *     bun bench/prior-art/baseline.ts --routes   # prove every registered command once
 *     bun bench/prior-art/baseline.ts --candidate <ignored-file>  # retain only for requested review
 *     bun bench/prior-art/baseline.ts --accept --candidate <same-file>
 *
 * **Every cell is a ratio against the runner’s clean reference.** An absolute rate
 * encodes the machine, its load and the engine build, so a figure recorded on a quiet laptop reads
 * as a regression when re-measured on a busy one. Measured: one node process ran EVERY library low
 * together — the box moved, not the code. Ratios reduce common slowdown, but contention can affect
 * the numerator and denominator differently. They describe relative cost on the measured host;
 * neither a ratio nor an absolute rate predicts every consumer's machine.
 *
 * **Each runtime is measured in several separate PROCESSES, and their spread is the error bar.**
 * Batches inside one process share a JIT profile and a heap, so their agreement is no evidence that
 * a re-run reproduces — measured, an in-process error bar came out six times too small. This is the
 * fork level, and it is why JMH forks the JVM rather than adding iterations.
 *
 * **Stored figures are rounded magnitudes, not regression verdicts.** Sampling variation or machine
 * state can move an estimate across a rung boundary without a code change. Read the process spread
 * and remeasure before attributing a move.
 *
 * Nothing here reads the machine's load. A `loadavg` threshold was tried: it passed at load 6.8
 * while 22 cells moved. A proxy for "is the box quiet" cannot beat rounding coarsely, and it added a
 * `--force` flag inviting the abuse it was meant to stop.
 *
 * **What this file CANNOT do: decide a small regression.** Measured, two immediate re-runs agreed
 * with each other and disagreed with the first while machine load climbed throughout — a state every
 * fork inside one run shares, which no arrangement of samples within a run can see. Interleaving the
 * forks across the whole run was tried and did not reduce the churn. The floor is a few percent on a
 * fast operation and roughly ten on a slow one, against a historical drift of 2-5% per commit, so
 * comparing today's number with one stored last week measures the week. That job needs the old and
 * new build measured against each other in ONE run; this file is the published comparison a READER
 * uses, and it is honest at the resolution it states and no finer.
 *
 * Deliberately NOT a gate, and it never runs in one — it runs for many minutes and cannot resolve
 * what a gate would need to catch.
 */
import { spawnSync } from "node:child_process";
import { readFileSync, writeFileSync } from "node:fs";
import { join } from "node:path";
import { parseArgs } from "node:util";

import { median } from "../estimator.ts";
import { acceptCandidate, prepareCandidate } from "./baseline-candidate.ts";
import { FILE, FORKS, publication, ratios, readBaseline, readPriorBaseline } from "./publication";
import { buildNative, NATIVE_LABEL } from "./native.ts";
import { JSON_REPAIR_PY, PYTHON, PYTHON_LABEL } from "./python.ts";
import { MEMORY_FILE, prepareTables, writeSpeedTables } from "./speed-tables";
import {
  supportedBunRuntimes,
  supportedDenoRuntime,
  supportedDenoVersion,
  supportedNodeRuntimes,
} from "./runtimes";
import type { InstalledRuntime } from "./runtimes";
import { collectThroughput, writeThroughput } from "./inspection";
import { owedBy, referenceOf, REFERENCE_CASE } from "./inspection-scope";
// The runners' wire format, imported rather than restated, so this file and every runner it
// spawns cannot disagree about a shape only a runtime failure would reveal.
import type { Emitted } from "./inspection-scope.ts";

const here = import.meta.dirname;
const { values } = parseArgs({
  options: {
    routes: { type: "boolean" },
    inspection: { type: "boolean" },
    accept: { type: "boolean" },
    candidate: { type: "string" },
    memory: { type: "boolean" },
  },
});
const COMPARE = join(here, "compare.ts");
const STREAM = join(here, "stream.ts");
const WEB = join(here, "web.ts");

/**
 * Denominator for every ratio in a JavaScript row, and the only row that is 1 by construction.
 *
 * A ratio reduces shared machine effects, though it does not cancel them all. That makes
 * the denominator per-RUNTIME rather than global — Rust has no `JSON.parse`, and its standard parser
 * is `serde_json`. Two rows therefore carry different denominators and their cells are NOT directly
 * comparable; what bridges them is this package itself, which appears in every JavaScript and Rust
 * row, so "how do we compare to the best in each language" is answered by reading our own cell in
 * each. The Python and native rows carry no such bridge: their cells compare rivals within one
 * language only.
 */
// Each runner's reference is its reader record's `reference` flag (`inspection-scope.ts`), the one
// owner every view of these ratios reads too.
const REFERENCE = referenceOf("js");

if (values.accept === true) {
  if (values.candidate === undefined)
    throw new Error("Pass --candidate <reviewed-file>; normal benchmark runs save no candidate.");
  const publish = acceptCandidate(values.candidate, FILE, (review) => {
    const { accepted, now } = publication(review);
    return { stored: accepted, result: prepareTables(now) };
  });
  if (publish())
    console.log("docs/PRIOR-ART.md speed tables rewritten: review the prose that quotes them");
  process.exit(0);
}

export type Runner = {
  /** The command. It need not be JavaScript — anything printing {@link Emitted} belongs here. */
  readonly argv: readonly string[];
  /** The runtime string this runner must report. A pin that silently fell back is caught by it. */
  readonly expect: string;
  /** The library whose {@link REFERENCE_CASE} rate divides this runner's cells. */
  readonly reference: string;
  /**
   * The baseline row, when it differs from {@link expect}: two runners on one runtime (the shared
   * cases and the streaming workload) report the same runtime string but must not share a row,
   * because their `JSON.parse` reference samples would merge.
   */
  readonly row?: string;
  /** Fed to the runner's stdin. Non-JavaScript runners receive the case documents this way. */
  readonly input?: string;
};

/**
 * A registered member that cannot run on this machine, and the exact reason — a missing tool or a
 * runtime release outside the pinned set. Reported by `--routes` and refused by a measuring run,
 * never skipped: a member that silently vanished would read as one that was never registered.
 */
export type Unavailable = { readonly label: string; readonly unavailable: string };
export type Member = Runner | Unavailable;

const rowOf = (runner: Runner): string => runner.row ?? runner.expect;

/**
 * The pinned releases of one asdf-managed runtime, or why they cannot be resolved. The reason
 * becomes an unavailable member, so a missing pin costs only its own rows, as a missing Deno does,
 * instead of aborting the run before `--routes` can report the rest.
 */
const pinnedRuntimes = (
  resolve: () => readonly InstalledRuntime[],
): readonly InstalledRuntime[] | string => {
  try {
    return resolve();
  } catch (cause) {
    return cause instanceof Error ? cause.message : String(cause);
  }
};

/** One runner per pinned release, or one unavailable member named `label` for the family. */
const each = (
  runtimes: readonly InstalledRuntime[] | string,
  label: string,
  runner: (runtime: InstalledRuntime) => Runner,
): Member[] =>
  typeof runtimes === "string"
    ? [{ label, unavailable: runtimes }]
    : runtimes.map((runtime) => runner(runtime));

/** The exact Deno candidate; unlike Bun and Node it is not managed by asdf here. */
/** Deno's command prefix and label, or why it cannot run: the one place its flags are spelled. */
const denoCommand = (): { argv: readonly string[]; label: string } | string => {
  let runtime;
  try {
    runtime = supportedDenoRuntime();
  } catch (cause) {
    return cause instanceof Error ? cause.message : String(cause);
  }
  return {
    argv: [
      ...runtime.argv,
      "run",
      "--node-modules-dir=manual",
      "--allow-read",
      "--allow-env",
      "--allow-sys",
      "--no-config",
    ],
    label: runtime.label,
  };
};

/**
 * The `compare.ts` member of every JavaScript runtime. The speed matrix and `--memory` both take
 * their commands from here, so a runtime pin or a Deno flag cannot differ between the two tables.
 */
const compareRunners = (): Member[] => {
  const shared = (runtime: InstalledRuntime): Runner => ({
    argv: [...runtime.argv, COMPARE],
    expect: runtime.label,
    reference: REFERENCE,
  });
  const deno = denoCommand();
  return [
    ...each(pinnedRuntimes(supportedBunRuntimes), "bun", shared),
    ...each(pinnedRuntimes(supportedNodeRuntimes), "node", shared),
    typeof deno === "string"
      ? { label: `deno ${supportedDenoVersion}`, unavailable: deno }
      : { argv: [...deno.argv, COMPARE], expect: deno.label, reference: REFERENCE },
  ];
};

/**
 * The Rust subjects, as one more runner in the same matrix.
 *
 * Rust is measured HERE rather than by a report of its own. A second comparison system would need a
 * second estimator, a second rounding rule and a second set of documents, and the two would drift
 * with nothing to reveal it — the same failure this repository records for a CI step that cannot be
 * run locally. Making it a runner is also why {@link Runner.argv} was never JavaScript-only.
 *
 * The binary is built here rather than assumed present: a stale artifact would report an older
 * revision's speed under this revision's name, which is the quiet version of measuring nothing.
 * Rust stays outside the TypeScript release gate; this cross-language comparison explicitly needs
 * its toolchain.
 *
 * The case documents and their expected values are fetched once from `compare.ts` and fed on stdin,
 * so the cases keep one owner and cannot diverge between languages. The expected values matter
 * on the damaged case: without them the Rust runner could only judge this crate by its own answer.
 */
const rustRunner = (cases: string, sessions: string): Runner => {
  const dir = join(here, "..", "..", "rust", "bench");
  const built = spawnSync(
    process.execPath,
    ["scripts/rust/cargo.ts", "build", "--release", "--manifest-path", join(dir, "Cargo.toml")],
    {
      encoding: "utf8",
    },
  );
  if (built.status !== 0) throw new Error(`rust bench build failed:\n${built.stderr.slice(-800)}`);
  // The emitted compiler identity catches a wrapper or environment that bypasses the repository pin.
  const pin = /channel\s*=\s*"([^"]+)"/u.exec(
    readFileSync(join(here, "..", "..", "rust-toolchain.toml"), "utf8"),
  )?.[1];
  if (pin === undefined) throw new Error("no channel pin in rust-toolchain.toml");
  return {
    argv: [join(dir, "target", "release", "rust-prior-art"), "baseline"],
    expect: `rust ${pin}`,
    reference: referenceOf("rust"),
    input: JSON.stringify({
      cases: JSON.parse(cases) as unknown,
      wants: JSON.parse(caseWants()) as unknown,
      sessions: JSON.parse(sessions) as unknown,
      owed: owedBy("rust"),
    }),
  };
};

/** The shared case documents from the JavaScript runner. */
const caseDocuments = (): string => {
  const r = spawnSync(process.execPath, [COMPARE], {
    encoding: "utf8",
    env: { ...process.env, EMIT: "cases" },
    maxBuffer: 32 * 1024 * 1024,
  });
  if (r.status !== 0) throw new Error(`could not read case documents: ${r.stderr.slice(0, 500)}`);
  return r.stdout;
};

/**
 * The streaming sessions (text and feed plans) every stream reader replays, from their one owner
 * (`stream.ts`). The Rust member carries them in its input so its stream readers are timed in
 * every capture, not only the explorer's.
 */
export const streamSessions = (cases: string): string => {
  const r = spawnSync(process.execPath, [STREAM], {
    encoding: "utf8",
    input: cases,
    env: { ...process.env, EMIT: "sessions" },
    maxBuffer: 32 * 1024 * 1024,
  });
  if (r.status !== 0) throw new Error(`could not read stream sessions: ${r.stderr.slice(0, 500)}`);
  return r.stdout;
};

/** The expected value of every case, for runners in languages with no oracle of their own. */
const caseWants = (): string => {
  const r = spawnSync(process.execPath, [COMPARE], {
    encoding: "utf8",
    env: { ...process.env, EMIT: "wants" },
    maxBuffer: 32 * 1024 * 1024,
  });
  if (r.status !== 0) throw new Error(`could not read case oracles: ${r.stderr.slice(0, 500)}`);
  return r.stdout;
};

/**
 * The streaming workload on one JavaScript runtime. Its own row, because its cells are a different
 * workload from the shared cases, and every streaming subject must produce a correct cell: a rival
 * whose final value never matches the oracle is a failed member, not a quiet empty row.
 */
const streamRunner = (argv: readonly string[], label: string, cases: string): Runner => ({
  argv,
  expect: label,
  row: `stream ${label}`,
  reference: REFERENCE,
  input: cases,
});

/**
 * Python's `json_repair`, run through `uv` with the interpreter minor and the package pinned, so the
 * resolved environment is the one the label names. Fed the cases AND their expected values, since
 * Python has no oracle for the damaged case. Unavailable — never provisioned — without `uv`.
 */
const pythonRunner = (cases: string): Member => {
  const uv = Bun.which("uv");
  if (uv === null) return { label: `python ${PYTHON}`, unavailable: "uv is not on PATH" };
  return {
    argv: [
      uv,
      "run",
      "--no-project",
      "--python",
      PYTHON,
      "--with",
      `json_repair==${JSON_REPAIR_PY}`,
      "python",
      join(here, "python", "runner.py"),
    ],
    expect: PYTHON_LABEL,
    // The standard library's parser, the same role `JSON.parse` plays in a JavaScript row.
    reference: referenceOf("python"),
    input: JSON.stringify({
      cases: JSON.parse(cases) as unknown,
      wants: JSON.parse(caseWants()) as unknown,
      owed: owedBy("python"),
    }),
  };
};

/**
 * yyjson, RapidJSON and simdjson as native C/C++ subjects built from pinned sources (`native.ts`).
 *
 * C++ has no standard JSON parser, so this row's denominator is a CHOICE: RapidJSON, the
 * longest-established of the three. Its cells therefore compare the three with each other and
 * bridge to no other row; a reader comparing languages must say so.
 */
const nativeRunner = async (cases: string): Promise<Member> => {
  const built = await buildNative();
  if ("unavailable" in built) return { label: NATIVE_LABEL, ...built };
  return {
    ...built,
    reference: referenceOf("native"),
    // Expected values judge the jsonc and jsonl answers, which cannot round-trip byte for byte.
    input: JSON.stringify({
      cases: JSON.parse(cases) as unknown,
      wants: JSON.parse(caseWants()) as unknown,
      owed: owedBy("native"),
    }),
  };
};

const webLabel = (host: string): string => {
  const r = spawnSync(process.execPath, [WEB, host, "--label"], { encoding: "utf8" });
  if (r.status !== 0)
    throw new Error(`${host}: could not read its engine version: ${r.stderr.slice(-800)}`);
  return r.stdout.trim();
};

const runners = async (cases: string, sessions: string): Promise<Member[]> => {
  const stream = (runtime: InstalledRuntime): Runner =>
    streamRunner([...runtime.argv, STREAM], runtime.label, cases);
  const deno = denoCommand();
  const all: Member[] = [
    ...compareRunners(),
    ...each(pinnedRuntimes(supportedBunRuntimes), "stream bun", stream),
    ...each(pinnedRuntimes(supportedNodeRuntimes), "stream node", stream),
    typeof deno === "string"
      ? { label: `stream deno ${supportedDenoVersion}`, unavailable: deno }
      : streamRunner([...deno.argv, STREAM], deno.label, cases),
    // Browsers and workerd, which no command line reaches: `web.ts` runs the same documents there.
    // A host that cannot start fails its member, as in `platform:check`; the package ships to them.
    // Each label carries the installed engine's version, read by `web.ts --label` before the fork,
    // so `fork` refuses a run that reports another engine, as it does for a pinned runtime.
    ...(["webkit", "chromium", "workerd"] as const).map((host) => ({
      argv: [process.execPath, WEB, host],
      expect: webLabel(host),
      reference: REFERENCE,
    })),
    rustRunner(cases, sessions),
    pythonRunner(cases),
    await nativeRunner(cases),
  ];
  // Zero runners would write an empty baseline and call it a clean run, which is the one outcome
  // indistinguishable from every library having vanished.
  if (all.length === 0)
    throw new Error("no runtimes found; check `asdf list bun` and `asdf list nodejs`");
  return all;
};

const fork = (runner: Runner): Emitted => {
  const [cmd = "", ...args] = runner.argv;
  const r = spawnSync(cmd, args, {
    encoding: "utf8",
    env: { ...process.env, EMIT: "json" },
    input: runner.input,
    // Leave room for per-call diagnostics. Truncation would look like a parser failure.
    maxBuffer: 32 * 1024 * 1024,
  });
  if (r.status !== 0)
    throw new Error(`${runner.expect}: ${r.error?.message ?? r.stderr.slice(-1600)}`);
  // A member's stderr is its diagnostics; passed through on success too, so a warning a run printed
  // is not lost with the output that made it pass.
  process.stderr.write(r.stderr);
  const emitted = JSON.parse(r.stdout) as Emitted;
  // Version pinning through the environment can fall back to whatever is on PATH, which would file
  // one engine's numbers under another engine's name and make the whole row a quiet lie.
  if (emitted.runtime !== runner.expect)
    throw new Error(`asked for ${runner.expect}, ran ${emitted.runtime}`);
  return emitted;
};

/**
 * One fork of every runner. Keep raw observations until the full schedule is audited.
 *
 * **Called once per ROUND, so a row's samples are spread across the whole run rather than taken
 * back to back.** Five consecutive forks of one runtime occupy about ten seconds and therefore share
 * whatever the machine was doing during them; their agreement then describes that window, not
 * whether a re-run reproduces — the same correlation trap as batches inside one process, one level
 * up. It is kept because it is the correct design, NOT because it bought anything: measured, churn
 * was 18, 21 and 22 cells across three runs with and without it. What the samples cannot reach is a
 * machine state lasting the whole run, and widening the bar to three deviations is what actually
 * brought those to 5 and 1. Interleaving costs nothing — the same forks in a different order — so it
 * stays rather than leaving a known bias in for no gain.
 *
 */
const round = (
  targets: readonly Runner[],
  raw: Map<string, Emitted["rates"][]>,
  failed: Map<string, string>,
): void => {
  for (const runner of targets) {
    const row = rowOf(runner);
    if (failed.has(row)) continue;
    try {
      console.log(`measuring ${row}`);
      const { rates } = fork(runner);
      // One missing call must not erase the other readers' evidence. Audit cells together below.
      raw.set(row, [...(raw.get(row) ?? []), rates]);
      referenceRate(runner, rates);
    } catch (cause) {
      // One unusable runtime must not cost the whole matrix: the run takes many minutes, and the
      // rows that DID measure are still worth reading. Writing is refused instead, below.
      const reason = cause instanceof Error ? cause.message : String(cause);
      failed.set(row, reason);
      console.log(`! ${row}: ${reason}`);
    }
  }
};

const failed = new Map<string, string>();

// Every JavaScript runner, and the damaged case's expected value, import the BUILT package, so a
// `dist/` older than `src/` would report a previous revision's answers and speed under this one's
// name. Built here for the reason `rustRunner` builds its binary; a modification-time check would
// miss a changed build config or dependency, which a build cannot.
const retain = values.routes || values.inspection ? undefined : prepareCandidate(values.candidate);
const built = spawnSync(process.execPath, ["run", "build"], {
  cwd: join(here, "..", ".."),
  encoding: "utf8",
});
if (built.status !== 0) throw new Error(`package build failed:\n${built.stderr.slice(-800)}`);

/**
 * `--memory`: sampled peak RSS per library and JavaScript runtime, written to `memory.json` and
 * rendered into `docs/PRIOR-ART.md`, so the memory table has one recorded capture like the ratios.
 *
 * Each sample is `compare.ts`'s `ONLY=<lib>` child (that file says why a peak needs a fresh process
 * per library) run through the speed matrix's own command for the runtime. Samples are interleaved
 * round by round, as the speed forks are, so a machine state lasting a few seconds lands on every
 * library rather than on one. Stored in MiB as the median and the outward-rounded range of the
 * rounds: RSS includes the runtime and the shared harness, so a row means its distance from
 * `JSON.parse` on the same runtime, never an absolute footprint.
 */
if (values.memory === true) {
  const finish = prepareCandidate();
  const targets = compareRunners().filter((m): m is Runner => "argv" in m);
  const missing = compareRunners().filter((m): m is Unavailable => "unavailable" in m);
  if (missing.length > 0)
    throw new Error(
      `cannot measure ${missing.map((m) => `${m.label} (${m.unavailable})`).join(", ")}`,
    );
  const run = (runner: Runner, env: Record<string, string>): string => {
    const [cmd = "", ...args] = runner.argv;
    const r = spawnSync(cmd, args, { encoding: "utf8", env: { ...process.env, ...env } });
    if (r.status !== 0) throw new Error(`${runner.expect}: ${r.stderr.slice(-800)}`);
    return r.stdout.trim();
  };
  const libsOf = new Map(
    targets.map((runner) => {
      const { runtime, libs } = JSON.parse(run(runner, { EMIT: "libs" })) as {
        runtime: string;
        libs: string[];
      };
      if (runtime !== runner.expect) throw new Error(`asked for ${runner.expect}, ran ${runtime}`);
      return [runner, libs] as const;
    }),
  );
  const peaks = new Map<string, Map<string, number[]>>();
  for (let r = 0; r < FORKS; r++)
    for (const [runner, libs] of libsOf) {
      console.log(`memory round ${String(r + 1)}/${String(FORKS)} ${runner.expect}`);
      const byLib = peaks.get(runner.expect) ?? new Map<string, number[]>();
      peaks.set(runner.expect, byLib);
      for (const lib of libs) {
        const out = run(runner, { ONLY: lib });
        // `NaN` is the child's own word for "this library cannot run here"; anything else must be
        // a positive size, since `Number("")` is 0 and would publish an empty reply as a footprint.
        if (out === "NaN") continue;
        const mib = Number(out);
        if (!Number.isFinite(mib) || mib <= 0)
          throw new Error(`${runner.expect} ${lib}: memory child printed ${JSON.stringify(out)}`);
        byLib.set(lib, [...(byLib.get(lib) ?? []), mib]);
      }
    }
  const memory = Object.fromEntries(
    [...peaks].map(([label, byLib]) => [
      label,
      Object.fromEntries(
        [...byLib]
          // A library that ran in only some rounds has no stable figure; it is left out rather
          // than published from fewer samples than its neighbours.
          .filter(([, xs]) => xs.length === FORKS)
          .map(([lib, xs]) => [
            lib,
            {
              median: Math.round(median(xs)),
              low: Math.floor(Math.min(...xs)),
              high: Math.ceil(Math.max(...xs)),
            },
          ]),
      ),
    ]),
  );
  finish(memory);
  writeFileSync(MEMORY_FILE, `${JSON.stringify(memory, undefined, 2)}\n`);
  console.log(`written: ${MEMORY_FILE}`);
  if (writeSpeedTables(await readBaseline()))
    console.log("docs/PRIOR-ART.md tables rewritten: review the prose that quotes them");
  process.exit(0);
}

const cases = caseDocuments();
const sessions = streamSessions(cases);
const members = await runners(cases, sessions);

function referenceRate(runner: Runner, rates: Emitted["rates"]) {
  const reference = rates[runner.reference]?.[REFERENCE_CASE];
  if (typeof reference !== "number" || !Number.isFinite(reference) || reference <= 0)
    throw new Error(`no ${runner.reference} ${REFERENCE_CASE} rate`);
  return reference;
}

const all: Runner[] = [];
for (const member of members) {
  if ("unavailable" in member) {
    // A measuring run cannot leave a registered member out and still write a complete baseline.
    failed.set(member.label, member.unavailable);
    console.log(`! ${member.label}: unavailable — ${member.unavailable}`);
  } else all.push(member);
}
const raw = new Map<string, Emitted["rates"][]>();
// `--inspection` is this same run with one fork: a quick local look whose file records the count,
// so it can never pass for the multi-process figures, and which leaves `baseline.json` untouched.
const forks = values.inspection || values.routes ? 1 : FORKS;
const audit = (rounds: number) =>
  collectThroughput(
    cases,
    sessions,
    // Keep the successful rounds before a failure. Missing rounds prevent a median.
    raw,
    rounds,
    Object.fromEntries(failed),
    members.map((member) => ("unavailable" in member ? member.label : rowOf(member))),
  );
let rounds = 0;
while (rounds < forks) {
  round(all, raw, failed);
  rounds++;
  // No gap the first round shows can clear later: a missing or unscheduled call stays so, a
  // rejection followed by rates becomes "inconsistent outcomes", a missing rate "accepted in k of
  // n". So a first round with gaps ends the run here, with an honest one-fork local capture, instead
  // of timing every host again for a candidate the audit must withhold.
  if (rounds === 1 && forks > 1 && Object.keys(audit(1).report.gaps).length > 0) break;
}
const { report: audited, capture: observations } = audit(rounds);
const gaps = Object.entries(audited.gaps);
for (const [key, reason] of gaps)
  console.error(`${key}: ${reason}. Check the runner and input schedule, then rerun.`);
for (const [host, rows] of Object.entries(audited.runs))
  for (const row of rows)
    if (row.absent?.kind === "prefix differs")
      console.error(`${host} ${row.name} ${row.job}: ${row.absent.why}`);
if (values.routes) {
  // The same evidence gate applies. A route check must never replace a local capture.
  for (const runner of all) {
    const host = rowOf(runner);
    const failedHost = gaps.some(([key]) => key === host || key.startsWith(host + " "));
    console.log(`${failedHost ? "fail" : "ok"} ${host}`);
  }
  process.exit(gaps.length === 0 ? 0 : 1);
}
writeThroughput(observations);
// A diagnostic capture remains useful even when it cannot supply a baseline.
// Never retain a partial candidate that a later --accept could promote.
if (gaps.length > 0) {
  console.error(
    "Incomplete comparison. Local evidence saved, baseline candidate withheld. Resolve the gaps above.",
  );
  process.exit(1);
}
if (values.inspection === true) process.exit(0);

const { moved: changes } = ratios(audited, await readPriorBaseline());
for (const line of changes) console.log(line);
retain?.(observations);
if (values.candidate !== undefined)
  console.log(
    "\ncandidate retained; inspect the movements, then use --accept with the same --candidate path",
  );
console.log(changes.length === 0 ? "\nunchanged" : `\n${changes.length} cell(s) moved`);
process.exitCode = changes.length === 0 ? 0 : 1;
