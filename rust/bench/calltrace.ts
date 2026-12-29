// Exact instructions of ONE call, split by function: `bun rust/bench/calltrace.ts <subject>:<case>
// <symbol-regex> [hit] [cap]`; `<case>@tokens` (any `PJR_BENCH_CHUNK` value) picks the chunks. It builds the bench with line
// tables, stops at the `hit`-th call of the first symbol matching the regex (default 300, at most 400, past
// warm-up) and single-steps until that call returns, counting instructions per function, inlined
// frames and system libraries (malloc, memmove) included.
// Fits calls of tens of thousands of instructions on code that is not being edited: each edit
// rebuilds the line-table profile (minutes), and lldb steps a few hundred instructions a second:
// 40k take over two minutes, and one call of a row that reads a whole batch (`ours-many:roots`) an
// hour. It tells its pace while it steps. For code under edit, price parts by `insn.ts` switch-off instead.
// Why: `lines.ts` samples time, so a stall or a mis-named library frame reads as a cost, and its
// per-feed shares cannot say what ONE call does. This answers "where do the N instructions of one
// `feed`/`open_view` go"; a step count is exact, so one call suffices.
import { rmSync } from "node:fs";
import { tmpdir } from "node:os";
import { join } from "node:path";
import { $ } from "bun";

import { matchedFunctions } from "./lldb-locations";
import { benchFiles, nativeSources } from "./bench-files";

// The `file/*` cases read sonic-rs's published files from the cache `insn.ts` also fills; without
// this every `file/*` row failed here as an unknown case.
process.env.BENCH_FILES ??= await benchFiles();
process.env.PJR_NATIVE_SRC ??= await nativeSources();

// `cap`: steps before the count is void. The default covers one 4 KiB feed of the densest stream
// row (about 180k instructions): a 60k default voided that
// ordinary call while still printing a plausible-looking partial table. Raise it for a whole stream.
const [row, symbol, asked = "300", cap = "1000000"] = process.argv.slice(2);
// lldb stops and resumes the process on every ignored hit, so a hit count in the thousands ran
// a token stream trace for over 40 minutes without output; a few hundred calls are past warm-up.
const hit = String(Math.min(Number(asked), 400));
if (hit !== asked) console.log(`hit: ${asked} clamped to ${hit} (each ignored hit costs a stop)`);
if (row === undefined || symbol === undefined) {
  console.error(
    "usage: bun rust/bench/calltrace.ts <subject>:<case>[@<chunk>] <symbol-regex> [hit] [cap]",
  );
  process.exit(2);
}
// The trace steps from the FIRST symbol the regex matches until it returns: a regex that also
// matches the program's entry (`.`, `main`, a bare letter) single-steps the whole bench loop and
// never ends (a `.` trace ran 10 minutes with no output). Refused before the build.
if (["main", "rust_prior_art::main", "_main"].some((name) => new RegExp(symbol, "u").test(name))) {
  console.error(
    `calltrace: the symbol regex "${symbol}" matches the program entry (main), so the trace would single-step the whole run and never finish. Name the ONE function whose call you want split, as its symbol part (e.g. stopped_by_index, open_view, feed).`,
  );
  process.exit(2);
}
// A row as `insn.ts` names it (`ours-stream:transcript/1024@tokens`) sets the chunk pattern:
// without it a stream trace silently ran the 4 KiB default, which no token-feed row measures.
const [target, chunk = process.env["PJR_BENCH_CHUNK"]] = row.split("@");
if (target?.includes(":") !== true)
  throw new Error("Expected <subject>:<case> before the chunk plan");
console.log(`chunks: ${chunk ?? "4096 (default)"}`);
const root = join(import.meta.dir, "../..");
const scratch = (await $`mktemp -d -t pjr-calltrace`.text()).trim();
// A stopped or timed-out trace ends by signal, which skips `finally`: remove scratch there too.
for (const signal of ["SIGINT", "SIGTERM"] as const)
  process.on(signal, () => {
    rmSync(scratch, { recursive: true, force: true });
    process.exit(signal === "SIGINT" ? 130 : 143);
  });
try {
  // A full release build with line tables, then single-stepping: minutes of silence otherwise read
  // as a hang, so say what runs and how long it may take before the caller's timeout kills it.
  console.error(
    "calltrace: building the bench with line tables (incremental after the first run), then single-stepping",
  );
  // The line-table build lives in its own rebuildable cache under $TMPDIR (RAM), kept between
  // runs: a fresh target per run rebuilt every dependency each time, minutes before the first
  // step, which made every trace a multi-minute wait. Its own directory, because the profile
  // differs (`CARGO_PROFILE_RELEASE_DEBUG`) and would invalidate the plain release build's cache.
  const cache = join(tmpdir(), "pjr-calltrace-target");
  // A variant row (`<subject>+<variant>:<case>`) lives in the bench `feat-<variant>` build, as
  // `insn.ts` runs it; the binary knows only the plain name.
  const variant = /^[^:+]+\+([a-z0-9-]+):/u.exec(target)?.[1] ?? "";
  const port = variant === "" ? [] : ["--features", `feat-${variant}`];
  const build =
    await $`bun ${join(root, "scripts/rust/cargo.ts")} build --release --bin rust-prior-art --message-format=json-render-diagnostics --manifest-path ${join(root, "rust/bench/Cargo.toml")} --target-dir ${cache} ${port}`
      .env({ ...process.env, CARGO_PROFILE_RELEASE_DEBUG: "line-tables-only" })
      // Diagnostics render to stderr, which this buffers: a failed build throws them below, and not
      // a ShellError dumping the whole JSON artifact stream.
      .nothrow()
      .quiet();
  const binary = build.stdout
    .toString()
    .split("\n")
    .filter((line) => line.startsWith("{"))
    .map((line) => JSON.parse(line) as { executable?: string | null })
    .find((entry) => typeof entry.executable === "string")?.executable;
  if (typeof binary !== "string")
    throw new TypeError(
      `cargo named no bench executable, the build failed:\n${build.stderr.toString()}`,
    );
  // LLDB skips prologues by default. From the first instruction a leaf and its
  // caller can have the same stack pointer, so only the saved return identifies the exit.
  const breakpoint = `breakpoint set -K false -r '${symbol}'`;
  const script = `import lldb, collections, re, sys, time
GENERIC = re.compile(r"alloc|__rust|grow|reserve|capacity|try_fold|closure|call_mut|find_map|^next|^fold|for_each|extend|push|into_owned|to_vec|clone|copy|from_iter|collect")
CAP = ${Number(cap)}
STD = re.compile(r"/rustlib/|/library/(alloc|core|std)/")
def count(debugger, command, result, d):
    t = debugger.GetSelectedTarget().GetProcess().GetSelectedThread()
    # The first instruction may belong to code inlined there: the call itself is the frame around it.
    at = 0
    while t.GetFrameAtIndex(at).IsInlined(): at += 1
    entry, caller = t.GetFrameAtIndex(at), t.GetFrameAtIndex(at + 1)
    if entry.GetPC() != entry.GetSymbol().GetStartAddress().GetLoadAddress(debugger.GetSelectedTarget()):
        print("VOID: stopped at", entry, "and not at the first instruction of a physical call. Trace its out-of-line caller.")
        return
    pc, sp = caller.GetPC(), caller.GetSP()
    if not caller.IsValid() or lldb.LLDB_INVALID_ADDRESS in (pc, sp):
        print("VOID: LLDB cannot unwind this call. Trace its enclosing function.")
        return
    main = debugger.GetSelectedTarget().GetModuleAtIndex(0)
    hist = collections.Counter(); n = 0
    # Per source line of the innermost frame, so one function's own cost splits into its lines.
    lines = collections.Counter()
    # System library time per library function, whatever crate frame called it.
    sysfn = collections.Counter()
    allocs = collections.Counter()
    began = time.time()
    while n < CAP:
        # A call of a batch row steps for many minutes. Without a word until its end that reads as a hang.
        if n and n % 20000 == 0:
            print("calltrace: %d of at most %d steps, %d a second" % (n, CAP, n / (time.time() - began)), file=sys.stderr, flush=True)
        f = t.GetFrameAtIndex(0)
        name = (f.GetFunctionName() or f.GetSymbol().GetName() or "?")[:90]
        if f.GetModule() != main:
            # A system library (malloc, memmove) is charged to the crate frame that called it, so
            # an allocation names its owner.
            # Allocator shims and std wrappers (alloc, into_owned) say nothing: name the
            # first three crate frames, innermost first.
            owners = []
            for i in range(1, t.GetNumFrames()):
                caller = t.GetFrameAtIndex(i)
                fn = (caller.GetFunctionName() or "?").split("<")[0][:40]
                # Inlined standard-library frames (Vec::drain, append_elements) live in the main
                # module too and lldb names them without a path; their source file tells them apart.
                if caller.GetModule() == main and not STD.search(str(caller.GetLineEntry().GetFileSpec())) and not GENERIC.search(fn):
                    owners.append(fn)
                    if len(owners) == 3: break
            # The library function's own name too: over half of a short view call ran here, and
            # malloc, free, memmove, memchr and memset need different fixes.
            sym = (f.GetSymbol().GetName() or "?")[:24]
            name = "[sys " + sym + "] <- " + " < ".join(owners)
            sysfn[sym] += 1
            # One entry per allocation (the allocator entry point), named by its crate callers.
            if sym == "_malloc_zone_malloc" and f.GetPC() == f.GetSymbol().GetStartAddress().GetLoadAddress(debugger.GetSelectedTarget()): allocs[" < ".join(owners)] += 1
        hist[name] += 1
        entry = f.GetLineEntry()
        lines[str(entry.GetFileSpec().GetFilename()) + ":" + str(entry.GetLine())] += 1
        n += 1
        t.StepInstruction(False)
        frame = t.GetFrameAtIndex(0)
        if (frame.GetPC(), frame.GetSP()) == (pc, sp): break
        if not frame.IsValid() or frame.GetSP() > sp:
            print("VOID: execution left the caller without reaching its return address. Trace its enclosing function.")
            return
    else:
        print("VOID: the call did not return within", CAP, "steps, so its shares would not be its cost and none are printed; rerun with a larger [cap] (4th argument)")
        return
    print("TOTAL", n)
    for k, v in hist.most_common(30): print(v, k)
    print("SYSTEM LIBRARY (per function)")
    for k, v in sysfn.most_common(15): print(v, k)
    print("ALLOCATIONS (calls, by crate caller)")
    for k, v in allocs.most_common(25): print(v, k)
    print("LINES (innermost frame)")
    for k, v in lines.most_common(40): print(v, k)
def at_entry(debugger, command, result, d):
    # A breakpoint by name also stops at blocks inside the function, and the first of those to run is
    # mostly not its entry.
    target = debugger.GetSelectedTarget()
    spots = target.GetBreakpointAtIndex(0)
    starts = {}
    for i in range(spots.GetNumLocations()):
        start = spots.GetLocationAtIndex(i).GetAddress().GetSymbol().GetStartAddress()
        starts[start.GetFileAddress()] = start
    target.BreakpointDelete(spots.GetID())
    for start in starts.values(): target.BreakpointCreateBySBAddress(start).SetIgnoreCount(int(command))
def __lldb_init_module(debugger, d):
    debugger.HandleCommand("command script add -f calltrace.at_entry atentry")
    debugger.HandleCommand("command script add -f calltrace.count countinsn")
`;
  await Bun.write(join(scratch, "calltrace.py"), script);
  // A regex matching no symbol (a function inlined away) leaves a pending breakpoint, and the
  // `profile:` loop never ends, so lldb would run forever without a word: resolve it first.
  const probe = await $`lldb -b -o ${breakpoint} -o ${"breakpoint list"} -- ${binary}`
    .nothrow()
    .text();
  // lldb prints `N locations` for several and `where = …` for exactly one.
  if (!/Breakpoint 1: (?:[1-9]\d* locations?|where = )/u.test(probe)) {
    console.error(
      probe
        .split("\n")
        .filter((line) => line.includes("Breakpoint"))
        .join("\n"),
    );
    throw new Error(
      `calltrace: no function matches '${symbol}' (inlined or misspelt); pick an out-of-line caller`,
    );
  }
  // The trace steps the first location that FIRES, so a regex reaching two functions traces
  // whichever runs first and prints a clean split of the wrong call (`Lines.*::next` traced std's
  // `str::Lines::next` in the case builder instead of the crate's route).
  const functions = matchedFunctions(probe, symbol);
  if (functions.length > 1) {
    throw new Error(
      `calltrace: '${symbol}' matches ${String(functions.length)} different functions (${functions.join(", ")}); the trace would split whichever fires first. Narrow the regex (a module path, a type) until ONE out-of-line function remains. An anchored exact name ("^name$") that still lists others was INLINED into them: it has no call of its own to trace, so trace the one caller whose cost you want instead.`,
    );
  }
  // One match can still be the wrong function (a closure inside the one meant, which may never run),
  // so name it before the wait: a trace that never fires prints nothing until its timeout.
  console.error(`calltrace: tracing ${functions.join("")}`);
  const steps = [
    `command script import ${join(scratch, "calltrace.py")}`,
    breakpoint,
    `atentry ${hit}`,
    "run",
    "breakpoint disable",
    "countinsn",
    "kill",
  ].flatMap((step) => ["-o", step]);
  const traced = `profile:${target.replace(/\+[a-z0-9-]+:/u, ":")}`;
  // Not by the shell of Bun, whose `.text()` keeps back what tells how far it is until all of it ran.
  const lldb = Bun.spawn(["lldb", "-b", ...steps, "--", binary, traced], {
    cwd: scratch,
    env: chunk === undefined ? process.env : { ...process.env, PJR_BENCH_CHUNK: chunk },
    stderr: "inherit",
  });
  const out = await new Response(lldb.stdout).text();
  await lldb.exited;
  const at = out.indexOf("TOTAL");
  const voided = out.match(/VOID: .*/u);
  if (voided) {
    console.log(voided[0]);
    process.exitCode = 1;
  } else if (at < 0) {
    console.error(out);
    throw new Error("calltrace: the breakpoint never fired; check the symbol regex and hit count");
  }
  // A void count prints no shares: they would read as the call's cost.
  if (!voided) console.log(out.slice(at).split("\n(lldb)")[0]);
  // Each name above is the symbol lldb resolved for a step's address, and the linker merges
  // functions with identical machine code (identical code folding), so one body carries whichever
  // name was kept: one feed's trace listed repair functions it never calls. Printed every time, since the trace cannot tell a folded
  // name from a real one.
  // The one-sample warning goes in the output because the rule that owns it (`rust/docs/profiling.md`)
  // is reached only through `rust/bench/AGENTS.md`, which never loads when the trace runs from a shell.
  if (!voided)
    console.log(
      "ONE CALL IS ONE SAMPLE: this call's byte count is unknown, so its TOTAL never prices a row and never compares with another trace (two subjects' Nth calls, or two `@tokens` runs, hold different chunks). To split a row into per-feed and per-byte cost, run `insn.ts` (or the `profile:` line) on the same case at two fixed chunk sizes (`@8`, `@32`) and solve total = feeds x C + bytes x P (`rust/docs/profiling.md`). To compare two subjects call by call, trace both at the same fixed `@<n>`.",
    );
  if (!voided)
    console.log(
      "NAMES ARE UNPROVEN: a function outside the traced call's own code may be another body merged with it (identical code folding). Before building a change on a name, confirm its callers with `bun rust/bench/lines.ts <same row> <part of that symbol>` (FOLDED there means the instructions belong to other code), or price the work by switching it off (`insn.ts`). The TOTAL and the per-call split are exact; only the names may be wrong.",
    );
} finally {
  await $`rm -rf ${scratch}`.quiet();
}
