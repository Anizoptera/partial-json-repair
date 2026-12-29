// Standalone tool rivals: `bun rust/bench/tools.ts [job,...]`. Runs every installed command-line
// tool that serves a caller job over JSON or JSONL on the bench's own case files (`profile` binary
// `dump:` mode, the same bytes the in-process rows of `insn.ts` read) and prints instructions
// retired per input byte, start-up subtracted, beside those rows.
// Why: a tool can win a case the libraries lose, and choosing the reference by name instead of by
// measurement hides that case. Tools answering a job must agree on
// its answer (a match or record count) or they answer another question, so the answer most of
// them give is the job's and a tool giving another is dropped from that case. Jobs whose outputs
// differ by design (a shape, a schema) are judged by exit status alone.
// Counts come from `/usr/bin/time -l` ("instructions retired"); start-up is the same tool on an
// input with no work (`[]`, or one empty-object line for JSONL).
import { readdirSync, readFileSync } from "node:fs";
import { join } from "node:path";
import { $ } from "bun";
import { median } from "../../bench/estimator";

type Tool = { name: string; argv: (file: string) => string[] };
type Job = {
  name: string;
  // `doc`: each clean case document; `jsonl`: 256 records of a small case, one per line.
  input: "doc" | "jsonl";
  // Whether outputs are comparable answers (counts) or only exit status counts.
  answers: boolean;
  tools: Tool[];
};

// Sample statistics. Every figure printed is derived from raw samples at print time, so a new
// statistic never needs a re-measurement.
const INSN = "instructions_retired";
const relativeMad = (values: number[]) => {
  const center = median(values);
  return median(values.map((v) => Math.abs(v - center))) / Math.abs(center || 1);
};
// Paired work-minus-start-up differences of one metric.
const diffsOf = (base: Record<string, number>[], work: Record<string, number>[], metric: string) =>
  work.map((sample, i) => (sample[metric] ?? 0) - (base[i]?.[metric] ?? 0));

const sql = (query: string) => (file: string) => [
  "duckdb",
  "-noheader",
  "-list",
  "-c",
  query.replaceAll("FILE", () => `'${file}'`),
];
// The jq language's engines: jq itself, its reimplementations jaq and gojq, qj (a port of jq on
// simdjson that evaluates simple filters on the parse tape) and succinctly (jq over a structural
// semi-index, extracting values lazily). Every one takes jq's arguments.
const jqLike = (program: string, ...flags: string[]) => [
  ...["jq", "jaq", "gojq", "qj"].map((name) => ({
    name,
    argv: (file: string) => [name, ...flags, program, file],
  })),
  {
    name: "succinctly",
    argv: (file: string) => ["succinctly", "jq", ...flags, program, file],
  },
];

// Selection queries, as jq programs counting matches and as JSONPath for rsonpath's `rq`.
const query = (name: string, jq: string, jsonpath: string, more: Tool[] = []): Job => ({
  name,
  input: "doc",
  answers: true,
  tools: [
    ...jqLike(jq),
    { name: "rq", argv: (file) => ["rq", jsonpath, file, "--result", "count"] },
    ...more,
  ],
});

// jq-family tools beyond the jq engines above that answer a count: yq (jq syntax over JSON) and fx
// (JavaScript). jql has no count, and tidwall's jj ships only through a third-party Homebrew tap
// (the core `jj` formula is the Jujutsu version control tool), so both are unmeasured here.
const counting = (yq: string, fx: string): Tool[] => [
  { name: "yq", argv: (file) => ["yq", "-p", "json", "-o", "json", yq, file] },
  { name: "fx", argv: (file) => ["fx", file, fx] },
];

const JOBS: Job[] = [
  // Whole-input parse of a clean document: read and validate every byte.
  {
    name: "parse",
    input: "doc",
    answers: false,
    tools: [
      ...jqLike("empty"),
      { name: "mlr", argv: (file) => ["mlr", "--ijson", "--ojson", "cat", file] },
      { name: "yq", argv: (file) => ["yq", "-p", "json", "-o", "json", ".", file] },
      { name: "fx", argv: (file) => ["fx", file, "."] },
      { name: "gron", argv: (file) => ["gron", file] },
      { name: "duckdb", argv: sql("select count(*) from read_json_auto(FILE)") },
    ],
  },
  // JSONL records read and counted.
  {
    name: "records",
    input: "jsonl",
    answers: true,
    tools: [
      ...jqLike("[inputs] | length", "-n"),
      {
        name: "mlr",
        argv: (file) => ["mlr", "--ijsonl", "--ojson", "count", "then", "cut", "-f", "count", file],
      },
      { name: "duckdb", argv: sql("select count(*) from read_ndjson_auto(FILE)") },
    ],
  },
  // Shape exploration: the structure of every path, without knowing it first.
  {
    name: "shape",
    input: "doc",
    answers: false,
    tools: [
      { name: "genson-rs", argv: (file) => ["genson-rs", file] },
      ...jqLike('[paths | map(if type == "number" then 0 else . end)] | unique | length'),
      { name: "duckdb", argv: sql("describe select * from read_json_auto(FILE)") },
    ],
  },
  {
    name: "shape-records",
    input: "jsonl",
    answers: false,
    tools: [
      { name: "genson-rs", argv: (file) => ["genson-rs", "--delimiter", "newline", file] },
      { name: "duckdb", argv: sql("describe select * from read_ndjson_auto(FILE)") },
    ],
  },
  query("search-frequent", '[.. | objects | select(has("name")) | .name] | length', "$..name", [
    {
      name: "yq",
      argv: (file) => [
        "yq",
        "-p",
        "json",
        "-o",
        "json",
        '[.. | select(tag == "!!map" and has("name"))] | length',
        file,
      ],
    },
  ]),
  query(
    "search-rare",
    '[.. | objects | select(has("content")) | .content] | length',
    "$..content",
    [
      {
        name: "yq",
        argv: (file) => [
          "yq",
          "-p",
          "json",
          "-o",
          "json",
          '[.. | select(tag == "!!map" and has("content"))] | length',
          file,
        ],
      },
    ],
  ),
  query(
    "path-each",
    '[.[]? | .meta? | objects | select(has("n")) | .n] | length',
    "$[*].meta.n",
    counting(
      "[.[] | .meta.n | select(. != null)] | length",
      "x => x.filter((r) => r?.meta?.n !== undefined).length",
    ),
  ),
  query(
    "path-index",
    '[.[3]? | objects | select(has("name")) | .name] | length',
    "$[3].name",
    counting(
      "[.[3].name | select(. != null)] | length",
      "x => (x?.[3]?.name === undefined ? 0 : 1)",
    ),
  ),
];

// Damaged cases: these tools refuse them, so a count there measures a refusal (recovering rivals
// are in-process, `insn.ts`).
const DAMAGED = ["cut-", "comma-", "prose-"];
const JSONL_FROM = ["transcript-1024.json", "ladder-1024.json"];

// `bun rust/bench/tools.ts [job,...] [--data <file.jsonl>]`: `--data` writes every raw sample.
const dataAt = process.argv.indexOf("--data");
const dataFile = dataAt === -1 ? undefined : process.argv[dataAt + 1];
const wanted = process.argv
  .slice(2)
  .find((arg, i, all) => !arg.startsWith("--") && all[i - 1] !== "--data")
  ?.split(",");
const dataset: Record<string, unknown>[] = [];
const jobs = JOBS.filter((job) => wanted === undefined || wanted.includes(job.name));
const repo = (await $`git rev-parse --show-toplevel`.text()).trim();
const scratch = (await $`mktemp -d -t pjr-tools`.text()).trim();
try {
  await $`bun ${repo}/scripts/rust/cargo.ts run --release --manifest-path ${repo}/rust/bench/Cargo.toml -- dump:${scratch}`.quiet();
  const empty = { doc: join(scratch, "empty.json"), jsonl: join(scratch, "empty.jsonl") };
  await Bun.write(empty.doc, "[]");
  await Bun.write(empty.jsonl, "{}\n");
  await Promise.all(
    JSONL_FROM.map(async (name) => {
      const line = (await Bun.file(join(scratch, name)).text()).replaceAll("\n", " ");
      await Bun.write(join(scratch, name.replace(/\.json$/u, ".jsonl")), `${line}\n`.repeat(256));
    }),
  );
  // One run: EVERY counter `/usr/bin/time -l` prints, keyed by its own label (instructions
  // retired, cycles elapsed, maximum resident set size, peak memory footprint, page reclaims and
  // faults, voluntary and involuntary context switches, block I/O, signals...) plus real, user
  // and sys seconds, the one-minute load average when it ran and a timestamp. Everything is kept
  // raw because a metric not captured now costs a full re-measurement later; the derived figures
  // (work per byte, throughput, memory) come from these samples, never replace them.
  type Sample = Record<string, number>;
  const measure = async (argv: string[]) => {
    const load = Number(/load averages?: ([\d.]+)/u.exec(await $`uptime`.text())?.[1]);
    const at = Date.now();
    const started = Bun.nanoseconds();
    const run = await $`/usr/bin/time -l ${argv}`.quiet().nothrow();
    // `time -l` prints real time in 10 ms steps, too coarse for small cases; spawn overhead in this
    // clock cancels in the paired difference.
    const wall_ns = Bun.nanoseconds() - started;
    const err = run.stderr.toString();
    const sample: Sample = { at, load, wall_ns };
    const times = /([\d.]+)\s+real\s+([\d.]+)\s+user\s+([\d.]+)\s+sys/u.exec(err);
    if (times) {
      sample["real"] = Number(times[1]);
      sample["user"] = Number(times[2]);
      sample["sys"] = Number(times[3]);
    }
    for (const [, value, label] of err.matchAll(/^\s*(\d+)\s+([a-z][a-z ()/-]*?)\s*$/gmu)) {
      if (label !== undefined) sample[label.replaceAll(" ", "_")] = Number(value);
    }
    return {
      ok: run.exitCode === 0,
      sample,
      out: run.stdout.toString().replaceAll(/\D+/gu, " ").trim(),
    };
  };
  const names = [
    ...new Set(jobs.flatMap((job) => job.tools.map((tool) => tool.argv("")[0] ?? ""))),
  ];
  const installed = new Set<string>();
  for (const name of names) {
    // oxlint-disable-next-line eslint/no-await-in-loop -- a handful of lookups, once.
    if ((await $`command -v ${name}`.nothrow().quiet()).exitCode === 0) installed.add(name);
  }
  // A tool's counts are a function of its build, the CPU and the case bytes, so they are measured
  // deeply once and reused until one changes (maintainer ruling: the best rival per case is settled
  // by a careful run once, then cached). The build is the hash of the executable itself, since a
  // local rebuild can keep its version string; the version is stored beside it for reading.
  const cpu = (await $`sysctl -n machdep.cpu.brand_string`.text()).trim();
  const builds = new Map(
    await Promise.all(
      [...installed].map(async (name) => {
        const path = (await $`command -v ${name}`.text()).trim();
        const real = (await $`realpath ${path}`.text()).trim();
        const version = (await $`${name} --version`.nothrow().quiet()).text().trim().split("\n")[0];
        return [name, { hash: Bun.hash(readFileSync(real)).toString(36), version }] as const;
      }),
    ),
  );
  const cacheFile = `${process.env.TMPDIR ?? "/tmp"}/pjr-tools-cache.json`;
  type Deep = { base: Sample[]; work: Sample[]; out: string };
  const cache = (await Bun.file(cacheFile).exists())
    ? ((await Bun.file(cacheFile).json()) as Record<string, Deep>)
    : {};
  // One warm-up pair (page cache, dynamic loader, a JIT's first run), then pairs of the start-up
  // input and the case in alternating order (ABBA: drift in host load cancels instead of biasing
  // one side), at least MIN_PAIRS and more until the instruction differences' relative median
  // absolute deviation falls under 2% or MAX_PAIRS is reached: small cases, where start-up
  // dominates, get the samples they need and stable ones stop early. One process at a time: counts
  // taken beside other processes rise with contention (`insn.ts` caps its concurrency for the same
  // reason); each sample stores the load average so a contaminated one can be filtered later. An
  // answer that changes between runs, or a failed run, is no measurement.
  const MIN_PAIRS = 5;
  const MAX_PAIRS = 25;
  const deep = async (baseArgv: string[], workArgv: string[]): Promise<Deep | null> => {
    await measure(baseArgv);
    await measure(workArgv);
    const base: Sample[] = [];
    const work: Sample[] = [];
    let out: string | undefined;
    for (let i = 0; i < MAX_PAIRS; i += 1) {
      const order = i % 2 === 0 ? [baseArgv, workArgv] : [workArgv, baseArgv];
      // oxlint-disable-next-line eslint/no-await-in-loop -- sequential on purpose, see above.
      const first = await measure(order[0] ?? []);
      // oxlint-disable-next-line eslint/no-await-in-loop -- sequential on purpose, see above.
      const second = await measure(order[1] ?? []);
      const [start, run] = i % 2 === 0 ? [first, second] : [second, first];
      if (!run.ok || !start.ok) return null;
      if (out !== undefined && out !== run.out) return null;
      out = run.out;
      base.push(start.sample);
      work.push(run.sample);
      if (i + 1 >= MIN_PAIRS && relativeMad(diffsOf(base, work, INSN)) < 0.02) break;
    }
    return { base, work, out: out ?? "" };
  };
  const missing = names.filter((name) => !installed.has(name));
  if (missing.length > 0) console.log(`not installed, unmeasured: ${missing.join(", ")}`);
  const files = readdirSync(scratch);
  for (const job of jobs) {
    const cases = files.filter(
      (name) =>
        !name.startsWith("empty") &&
        name.endsWith(job.input === "doc" ? ".json" : ".jsonl") &&
        !DAMAGED.some((prefix) => name.startsWith(prefix)) &&
        // Under 16 KiB a process's start-up varies more than the work costs: the subtraction
        // went negative (gojq -12,291/B on 8 bytes), so those cases carry no signal.
        Bun.file(join(scratch, name)).size >= 16384,
    );
    // oxlint-disable-next-line unicorn/no-array-sort -- a fresh array; toSorted exceeds the compiler library floor.
    cases.sort();
    for (const name of cases) {
      const file = join(scratch, name);
      const bytes = Bun.file(file).size;
      const rows: {
        tool: string;
        perByte: number;
        minPerByte: number;
        spread: number;
        cyclesPerByte: number;
        mbPerS: number;
        peakMb: number;
        pairs: number;
        answer: string;
      }[] = [];
      const content = Bun.hash(readFileSync(file)).toString(36);
      for (const tool of job.tools.filter((t) => installed.has(t.argv("")[0] ?? ""))) {
        const program = tool.argv("")[0] ?? "";
        const build = builds.get(program);
        const key = [cpu, build?.hash, JSON.stringify(tool.argv("FILE")), content].join("|");
        // oxlint-disable-next-line eslint/no-await-in-loop -- sequential on purpose, see `deep`.
        const result = cache[key] ?? (await deep(tool.argv(empty[job.input]), tool.argv(file)));
        if (result === null) continue;
        cache[key] = result;
        const insn = diffsOf(result.base, result.work, INSN);
        const wall = median(diffsOf(result.base, result.work, "wall_ns"));
        const peak = median(diffsOf(result.base, result.work, "peak_memory_footprint"));
        // Every sample, raw, for exploratory analysis (`--data <file>` writes them as JSONL).
        for (const [i, sample] of result.work.entries()) {
          dataset.push({
            job: job.name,
            case: name,
            bytes,
            tool: tool.name,
            version: build?.version,
            cpu,
            pair: i,
            answer: result.out,
            base: result.base[i],
            work: sample,
          });
        }
        rows.push({
          tool: tool.name,
          perByte: median(insn) / bytes,
          minPerByte: Math.min(...insn) / bytes,
          spread: relativeMad(insn),
          cyclesPerByte: median(diffsOf(result.base, result.work, "cycles_elapsed")) / bytes,
          mbPerS: wall > 0 ? bytes / 1048576 / (wall / 1e9) : Number.NaN,
          peakMb: peak / 1048576,
          pairs: insn.length,
          answer: job.answers ? result.out : "ok",
        });
      }
      // The answer most tools agree on is the job's; a tool answering otherwise is dropped here.
      const votes = new Map<string, number>();
      for (const row of rows) votes.set(row.answer, (votes.get(row.answer) ?? 0) + 1);
      const ranked = [...votes];
      // oxlint-disable-next-line unicorn/no-array-sort -- a fresh array; toSorted exceeds the compiler library floor.
      ranked.sort((a, b) => b[1] - a[1]);
      const agreed = ranked[0]?.[0] ?? "none";
      const kept = rows.filter((row) => row.answer === agreed);
      // oxlint-disable-next-line unicorn/no-array-sort -- a fresh array; toSorted exceeds the compiler library floor.
      kept.sort((a, b) => a.perByte - b.perByte);
      const dropped = rows
        .filter((row) => row.answer !== agreed)
        .map((row) => `${row.tool} (${row.answer})`);
      const cells = kept
        .map((row) =>
          // Work under the start-up noise (spread past 10%, or a wall difference of zero or less)
          // has no trustworthy figure on this case: read that tool's per-byte cost from a larger
          // case. The raw samples stay in the data either way.
          row.spread > 0.1 || !(row.mbPerS > 0)
            ? `${row.tool} <noise> (${row.perByte.toFixed(2)}/B ±${(row.spread * 100).toFixed(0)}%, n=${row.pairs})`
            : `${row.tool} ${row.perByte.toFixed(2)}/B (min ${row.minPerByte.toFixed(2)}, ±${(row.spread * 100).toFixed(1)}%, n=${row.pairs}) ${row.cyclesPerByte.toFixed(2)}cyc/B ${row.mbPerS.toFixed(0)}MB/s +${row.peakMb.toFixed(1)}MB`,
        )
        .join("  ");
      console.log(
        `${`${job.name}:${name.replace(/\.jsonl?$/u, "")}`.padEnd(40)} ${agreed.padEnd(8)} ${cells}${dropped.length > 0 ? `  [answered otherwise: ${dropped.join(", ")}]` : ""}`,
      );
    }
  }
  await Bun.write(cacheFile, JSON.stringify(cache));
  if (dataFile !== undefined) {
    await Bun.write(dataFile, dataset.map((row) => JSON.stringify(row)).join("\n") + "\n");
    console.log(`samples: ${dataset.length} rows in ${dataFile}`);
  }
} finally {
  await $`rm -rf ${scratch}`.quiet();
}
