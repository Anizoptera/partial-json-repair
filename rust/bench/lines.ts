// Line-level profile of one bench case: `[LINES_FUNCTIONS=n] bun rust/bench/lines.ts <subject>:<case>[@<chunk>] [function-symbol-part]`.
// `@<chunk>` (the row name `insn.ts` prints, any `PJR_BENCH_CHUNK` value) picks the delivery, as in `calltrace.ts`.
//
// Why this exists: macOS `sample` and other function-level profiles attribute inlined code to the
// caller's row, so they name the wrong function to optimise. This records the `profile:` loop with
// samply, then resolves sample addresses with `atos -i`, which reports each INLINED frame's file
// and line from the debug line tables.
//
// Without a second argument it prints the hottest leaf lines. With a symbol part (for example
// `Window3get`, an out-of-line accessor) it prints the caller lines of samples whose leaf is
// inside that function, which is what tells you which loop re-reads.
//
// Builds the shipped release profile plus line tables only (`CARGO_PROFILE_RELEASE_DEBUG`), so the
// code generation timed is the one callers get. Needs `samply` (`cargo install --locked samply`).

import { $ } from "bun";
import { tmpdir } from "node:os";
import { join, resolve } from "node:path";
import { scratchDir } from "../../scripts/scratch";
import { benchFiles, nativeSources } from "./bench-files";

// The `file/*` cases read sonic-rs's published files from the cache `insn.ts` also fills; without
// this every `file/*` row failed here as an unknown case.
process.env.BENCH_FILES ??= await benchFiles();
process.env.PJR_NATIVE_SRC ??= await nativeSources();

const args = process.argv.slice(2);
const lean = args[0] === "--lean";
const [row, symbol = ""] = lean ? args.slice(1) : args;
const [target, chunk = process.env["PJR_BENCH_CHUNK"]] = (row ?? "").split("@");
if (target?.includes(":") !== true)
  throw new Error(
    "usage: bun rust/bench/lines.ts [--lean] <subject>:<case>[@<chunk>] [symbol-part]",
  );
const root = resolve(import.meta.dir, "../..");
// A timed-out or interrupted profile ends by signal; `scratchDir` removes the folder then too.
using folder = scratchDir("pjr-lines-");
const scratch = folder.path;
// Mach-O executables load __TEXT at this address; samply records addresses relative to it.
const BASE = 0x100000000;

type Frames = { address: number[]; func: number[] };
type Stacks = { frame: number[]; prefix: (number | null)[] };
type Thread = { frameTable: Frames; stackTable: Stacks; samples: { stack: (number | null)[] } };

// Missing frames must not turn into NaN addresses attributed to a real symbol.
function lookup<T>(table: readonly T[], index: number): T {
  const value = table[index];
  if (value === undefined)
    throw new Error(`Profile index ${index} missing in table of length ${table.length}`);
  return value;
}

{
  // A variant row (`<subject>+<variant>:<case>`) lives in the bench `feat-<variant>` build, as
  // `insn.ts` runs it; the binary knows only the plain name.
  const variant = /^[^:+]+\+([a-z0-9-]+):/u.exec(target)?.[1] ?? "";
  const port = variant === "" ? [] : ["--features", `feat-${variant}`];
  // The line-table build shares calltrace.ts's cache under $TMPDIR (same profile settings, so the
  // same artifacts): a fresh target per run rebuilt every dependency with LTO, several minutes
  // before the first sample.
  // A row `balance.ts` counts is profiled in the small bench it counts in, which links only our
  // crate and builds in seconds.
  const [cases] = new Bun.Glob("cases-*").scanSync({
    cwd: join(tmpdir(), "pjr-balance"),
    onlyFiles: false,
    absolute: true,
  });
  const [subject = "", input = ""] = target.split(":");
  const small =
    (chunk === undefined ||
      (lean && /^[1-9][0-9]*$/u.test(chunk) && ["ours-view", "ours-stream"].includes(subject))) &&
    cases !== undefined &&
    /^ours(?:-repair|-stream|-view)?$/u.test(subject) &&
    (await Bun.file(join(cases, `${input.replace("/", "-")}.json`)).exists());
  if (lean && !small)
    throw new Error(
      "Use --lean with a cached balance case and a fixed byte count for ours-view or ours-stream. Omit --lean for the full bench.",
    );
  const bench = small
    ? { bin: "rust-lean", manifest: "rust/bench/lean/Cargo.toml", dir: "pjr-lines-target" }
    : { bin: "rust-prior-art", manifest: "rust/bench/Cargo.toml", dir: "pjr-calltrace-target" };
  const build =
    await $`bun ${join(root, "scripts/rust/cargo.ts")} build --release --bin ${bench.bin} --message-format=json-render-diagnostics --manifest-path ${join(root, bench.manifest)} --target-dir ${join(tmpdir(), bench.dir)} ${port}`
      .env({ ...process.env, CARGO_PROFILE_RELEASE_DEBUG: "line-tables-only" })
      // Diagnostics render to stderr, which this buffers: a failed build throws them below, and not
      // a ShellError dumping the whole JSON artifact stream.
      .nothrow()
      .quiet();
  const binary = build.stdout
    .toString()
    .split("\n")
    .filter((line) => line.startsWith("{"))
    .map((line) => JSON.parse(line) as { reason?: string; executable?: string | null })
    .find(
      (entry) => entry.reason === "compiler-artifact" && typeof entry.executable === "string",
    )?.executable;
  if (typeof binary !== "string" || binary === "")
    throw new Error(
      `cargo named no bench executable, the build failed:\n${build.stderr.toString()}`,
    );
  const profilePath = join(scratch, "prof.json.gz");
  const size = small && chunk !== undefined ? [chunk] : [];
  if (small) console.error(`Profiling rust-lean for ${target} (default features)`);
  await $`samply record --save-only -o ${profilePath} ${binary} profile:${target.replace(/\+[a-z0-9-]+:/u, ":")} ${size}`
    .env({
      ...process.env,
      ...(chunk === undefined ? {} : { PJR_BENCH_CHUNK: chunk }),
      ...(small ? { PJR_BENCH_CASES: cases } : {}),
    })
    .cwd(scratch)
    .quiet();
  const profile = JSON.parse(
    new TextDecoder().decode(Bun.gunzipSync(await Bun.file(profilePath).arrayBuffer())),
  ) as { threads: Thread[] };

  // The symbol table, sorted by address. rustc merges functions whose machine code is identical
  // (`merge-functions=aliases`), so one body carries several names and the debug lines of only one
  // of them: a hot loop of ours can read as `core::fmt` code. Every name at a function's start
  // address is therefore listed, never the single name `atos` picks.
  const table = (await $`nm -n ${binary}`.text())
    .split("\n")
    .map((line) => line.split(" "))
    .filter((parts): parts is [string, string, string] => parts.length === 3)
    .map(([hex, , name]) => ({ at: parseInt(hex, 16) - BASE, name }));
  const startOf = (address: number) => {
    let low = 0;
    let high = table.length - 1;
    while (low < high) {
      const mid = (low + high + 1) >> 1;
      if (lookup(table, mid).at <= address) low = mid;
      else high = mid - 1;
    }
    return table[low]?.at ?? 0;
  };
  // A v0-mangled name keeps its identifiers as `<length><text>`; the last two say which function.
  const readable = (name: string) =>
    (name.match(/\d+[A-Za-z_][A-Za-z0-9_]*/gu) ?? [])
      .map((part) => part.replace(/^\d+/u, () => ""))
      .filter((part) => part.length > 2)
      .slice(-2)
      .join("::") || name.slice(-40);
  const ours = new Set(
    table.filter((entry) => entry.name.includes("partial_json_repair")).map((entry) => entry.at),
  );
  const namesAt = (address: number) => {
    const start = startOf(address);
    const names = table.filter((entry) => entry.at === start).map((entry) => readable(entry.name));
    return [...new Set(names)].slice(0, 4).join(" | ");
  };

  // A function's address range, from the symbol table, when callers of that function are wanted.
  let range: [number, number] | undefined;
  if (symbol) {
    const start = table.find((entry) => entry.name.includes(symbol));
    if (!start) throw new Error(`no symbol containing ${symbol}`);
    const end = table.find((entry) => entry.at > start.at)?.at ?? Number.MAX_SAFE_INTEGER;
    range = [start.at, end];
  }

  const counts = new Map<number, number>();
  const callers = new Map<number, Map<number, number>>();
  let total = 0;
  for (const thread of profile.threads) {
    const { frameTable: frames, stackTable: stacks } = thread;
    const address = (stack: number) => lookup(frames.address, lookup(stacks.frame, stack));
    for (const stack of thread.samples.stack) {
      if (stack == null) continue;
      total++;
      const leaf = address(stack);
      const parent = lookup(stacks.prefix, stack);
      if (!range) {
        counts.set(leaf, (counts.get(leaf) ?? 0) + 1);
        // The calling line: the nearest ancestor in this crate, because the direct parent of a
        // copy or allocation is usually more library code (`slice`, `RawVec`) that names no cause.
        if (parent != null) {
          let caller = address(parent) - 1;
          let up: number | null = parent;
          for (let hops = 0; up != null && hops < 24; hops++) {
            const at = address(up) - 1;
            if (ours.has(startOf(at))) {
              caller = at;
              break;
            }
            up = lookup(stacks.prefix, up);
          }
          const seen = callers.get(leaf) ?? new Map<number, number>();
          seen.set(caller, (seen.get(caller) ?? 0) + 1);
          callers.set(leaf, seen);
        }
        continue;
      }
      if (leaf < range[0] || leaf >= range[1] || parent == null) continue;
      // A return address points after the call; one byte back lands on the call's own line.
      const caller = address(parent) - 1;
      counts.set(caller, (counts.get(caller) ?? 0) + 1);
    }
  }
  const byCount = (a: [unknown, number], b: [unknown, number]) => b[1] - a[1];
  const hottest = Array.from(counts);
  // oxlint-disable-next-line unicorn/no-array-sort -- Array.from returned a fresh array; toSorted exceeds the compiler library floor.
  hottest.sort(byCount);
  const top = hottest.slice(0, 60);
  console.log(
    `${total} samples; ${[...counts.values()].reduce((a, b) => a + b, 0)} attributed${symbol ? ` to callers of ${symbol}` : ""}`,
  );
  if (top.length === 0) {
    if (symbol) {
      // A leaf the profile names but whose samples resolve to no caller is a folded body: the
      // linker merged identical machine code, and the name is just one of the merged functions.
      console.log(
        `FOLDED: no sample of ${symbol} resolves to a caller, so its share belongs to other code merged with it (identical code folding). Its share is NOT its cost: do not build a change on it. Price the work you suspect by switching it off on the row (\`insn.ts\`, \`rust/AGENTS.md\` switch-off rule).`,
      );
    }
    // `process.exit` skips `using` disposal, so the folder goes first.
    folder[Symbol.dispose]();
    process.exit(0);
  }
  // Totals per function over EVERY sampled leaf, printed first: a flat profile spreads one cost
  // over many lines, so the top lines alone can each look small while one function or layer holds
  // half the time. Inlined callees count under their out-of-line caller, so a total names the
  // layer; the lines below split it.
  const byFunction = new Map<string, number>();
  for (const [leaf, count] of hottest) {
    const name = namesAt(leaf);
    byFunction.set(name, (byFunction.get(name) ?? 0) + count);
  }
  const functions = Array.from(byFunction);
  // oxlint-disable-next-line unicorn/no-array-sort -- Array.from returned a fresh array; toSorted exceeds the compiler library floor.
  functions.sort(byCount);
  console.log("per function (all leaves):");
  // A flat profile spreads over many functions; `LINES_FUNCTIONS=60` lists more of them.
  for (const [name, count] of functions.slice(0, Number(process.env.LINES_FUNCTIONS ?? 20))) {
    console.log(
      String(count).padStart(6),
      `${((100 * count) / total).toFixed(1).padStart(5)}%`,
      name,
    );
  }
  // A release build folds functions with identical machine code, so a standard-library leaf
  // (`core`, `alloc`, `std`) may be another body under a borrowed name: a memory move once showed
  // as `core::num::bignum::mul_digits` in a parse with no float slow path. Printed here because this
  // output, not `rust/bench/AGENTS.md`, is what an agent running the tool from a shell reads.
  const crateOf = (name: string) => {
    const at = /_(\d+)/u.exec(name);
    return at
      ? name.slice(at.index + at[0].length, at.index + at[0].length + Number(at[1]))
      : undefined;
  };
  const library = functions.filter(
    ([name, count]) =>
      count / total >= 0.02 &&
      // Standard-library leaves, and leaves of crates our subject never calls (a rival's
      // `aho_corasick` inside our own row), are where folded bodies land.
      (["core", "alloc", "std"].includes(crateOf(name) ?? "") ||
        !/partial_json_repair|rust_prior_art/u.test(name)),
  );
  for (const [name] of symbol ? [] : library) {
    console.log(
      `UNPROVEN LEAF: ${name} may be a folded body (identical code merged under one name), so its share is NOT evidence of its cost. Before building any change on it, run \`bun rust/bench/lines.ts <same case> <part of that symbol>\`: callers listed name the real owner; FOLDED means the share is someone else's. Then price the suspected work by switching it off (\`insn.ts\`).`,
    );
  }
  console.log("hottest lines:");
  // Each leaf's most frequent calling line, resolved in the same atos call as the leaves.
  const topCaller = top.map(([leaf]) => {
    const seen = Array.from(callers.get(leaf) ?? []);
    // oxlint-disable-next-line unicorn/no-array-sort -- Array.from returned a fresh array; toSorted exceeds the compiler library floor.
    seen.sort(byCount);
    return seen[0]?.[0];
  });
  const addresses = [...top.map(([a]) => a), ...topCaller.filter((a) => a !== undefined)];
  const resolved = (
    await $`atos -i -o ${binary} -l ${"0x" + BASE.toString(16)} ${addresses.map((a) => "0x" + (BASE + a).toString(16))}`.text()
  )
    .trim()
    .split("\n\n");
  const lineOf = (block: string | undefined) =>
    (block ?? "")
      .split("\n")
      .map((line) => line.match(/\(([\w.]+\.rs:\d+)\)/u)?.[1])
      .filter(Boolean);
  let callerSlot = top.length;
  // Key: the innermost three inline frames, innermost first, so `peek < walk-line` shows who reads.
  const byLines = new Map<string, number>();
  top.forEach(([leaf, count], i) => {
    const lines = lineOf(resolved[i]);
    // The calling line, innermost inline frame first: where our code entered this leaf.
    const caller =
      topCaller[i] === undefined
        ? []
        : lineOf(resolved[callerSlot++]).slice(0, Number(process.env["LINES_CALLER_DEPTH"] ?? 2));
    const via = caller.length > 0 ? ` <= ${caller.join(" < ")}` : "";
    const key = `${namesAt(leaf)} @ ${lines.slice(0, 3).join(" < ") || "?"}${via}`;
    byLines.set(key, (byLines.get(key) ?? 0) + count);
  });
  const ranked = Array.from(byLines);
  // oxlint-disable-next-line unicorn/no-array-sort -- Array.from returned a fresh array; toSorted exceeds the compiler library floor.
  ranked.sort(byCount);
  for (const [key, count] of ranked.slice(0, 30)) {
    console.log(String(count).padStart(6), key);
  }
}
