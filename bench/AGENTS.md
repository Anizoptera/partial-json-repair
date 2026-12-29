# Benchmarks and measurement

Resolve runtime pins in the launcher. Packed observers run outside the checkout. Keep repository reads behind launcher-only imports and exercise the packed command before relying on its results.

Before adding a recovery job, read [Recovery evidence](MEASUREMENT.md#recovery-evidence). Supply its source expectation alongside the job so a route cannot enter the inventory with only a timing or a reference implementation's answer.

Before changing a workload, trace the timed call and the replay to the same executable operation. Schedule by name and construct the selected input once per group. Vary one route or input there. Both consumers must follow it and an independent expectation must still catch a wrong delivery.

**Before scheduling or ranking, apply [Who decides each fact](MEASUREMENT.md#who-decides-each-fact) and [Comparable work](MEASUREMENT.md#comparable-work).** Remove competing definitions. Remove a candidate, drop a job from every side and change a delivery separately. Trace the gap and rejection through reload to the decision. A copy adds an implementation of ours, never another caller job. Use [the reduction labels](MEASUREMENT.md#reporting-cost-reductions) beside every saving.

Read this file before producing, changing, or citing any number; for the Rust bench also read `rust/bench/AGENTS.md`, which a shell run never auto-loads. Benchmarks do not gate commits, so a
green `bun run check` says nothing about a performance claim. Read `MEASUREMENT.md` before changing
sampling, error bars, convergence, or rounding.

Benchmark instruction counts and emulated x86 tests may use a local Linux container when the target and counters are qualified. Never label local measurements as remote CI evidence.

Timing misses are optimization work, never development, review or release blockers. Keep raw slow
samples and unknown causes visible. An `excluded` or `ineligible` timing label describes the speed
comparison, not unusable functionality or failed release acceptance. Separate outcome, resource
ownership and cancellation failures from latency; do not require pause attribution to finish other work.

## Choose the instrument

For the offline report use `bun bench/prior-art/baseline.ts --inspection` per `rust/docs/conformance.md`. Check each runner against its required readers and input schedule, including rivals. Preserve missing calls separately from calls without an accepted rate. Rank by what the caller gets and its delivery ([Comparable work](MEASUREMENT.md#comparable-work)); input ownership, copies and reuse are named on the row, never a separate ranking. Verify each scheduled read against the prefix then available, including missing and late reads. Final-only delivery qualifies only for its own job. **Adding, renaming or changing what a throughput reader times, in any runner (JS, Rust, C, C++)? Change its record in `bench/prior-art/inspection-scope.ts` in the same commit** (`rust/docs/conformance.md`): the record is the only place its identity and timed work are declared.

Read [test/AGENTS.md#Memory](../test/AGENTS.md#memory) before collecting or interpreting heap-retention results; collection timing, caller roots and value reads change what the counter can prove.

- Before running, changing or interpreting async routes, workers, cancellation, counters or preloads, read [ASYNC-PROBES.md](ASYNC-PROBES.md). Use `bench/async.ts` for public-route timing and scheduling. Include large worker results and browser and edge delivery.
- Use `bench/prior-art/baseline.ts` for cross-runtime and cross-language comparisons. Run the normal
  baseline once: it validates each returned measurement before aggregation. Do not run a
  separate `bench:baseline:routes` preflight that repeats those timings. Use that command to isolate
  route failures. Every registered member must pass, fail, or report unavailable.
  Empty output proves nothing. WebKit, Chromium and workerd are members through `prior-art/web.ts`,
  which bundles the same documents and adapters; a host that cannot start fails its member.
- Before measuring or publishing RSS, apply [Process memory](MEASUREMENT.md#process-memory). Identify the processes sampled and verify the result after sampling.
- Native and WASM route measurement (startup, peak memory, artifact bytes) is parked with the adapters in
  `rust/js-adapters/bench/`, which the package does not build; it has no script until those routes return.
- After a behaviour change or rival update, run `EMIT=differences bun bench/prior-art/compare.ts`
  (rebuild first). It fails on any rival difference that `test/rival-differences.ts` cannot explain or
  whose cause moved. Judge each against `HLD.md` priorities, and judge what our result tells the
  caller there (`complete`, the report, confidence): values alone cannot show a silent loss, such as
  `parse` returning the first of several values at full confidence. Add or widen a cause with a pinned case,
  then rerun with `ACCEPT=1`. `EMIT=disagreements` prints raw per-input records for inspection.
- Use `bench/ab.ts <git-ref>` for small regressions. It compares old and new source in one process;
  stored figures cannot isolate a later code change from machine drift.
  JIT size limits make cost non-linear in code size, so a few behaviour-preserving lines can slow every scan with all gates green. Record material slowdowns beyond clean-control variation as later optimization work. `jit:check` diagnoses JavaScriptCore's inlining limit; speed alone never gates development, review or release.
- **Before profiling, naming a hot frame, correlating profiles with host gaps, capturing native traces or archiving profiles, read [PROFILING.md](PROFILING.md):** timing alone shows cost, not cause.

- **Before running, changing or citing `bench/prior-art/http.ts` (SDK decoding and parsing under real HTTP traffic, raw damaged request bodies, loopback probe listeners), read [HTTP-PROBES.md](HTTP-PROBES.md).**

## Build and identify the subject

- Rebuild before direct `compare.ts` calls or other `dist` readers: a previous packing or gate step can remove those outputs.
- For archive-based controls, link the installed dependency homes of every project checked by `scripts/typecheck.ts`, including `bench/prior-art/node_modules`. A root-only dependency link cannot validate the complete benchmark harness.
  Use the measured tree's Cargo wrapper so source remapping binds that tree rather than the caller's launch directory; source-path spellings can change binary payload sizes.
  When a copied-tree probe inventories untracked source, exclude each dependency-directory symlink
  through a task-local Git excludes file: a directory-only ignore does not hide a symlink. Before
  launch, check every dependency link is excluded and a known tracked source file remains listed.

- Build the instrument before the code change it must watch. Re-measure on the exact source and
  artifact being shipped.
- Identify a reusable baseline by all non-Markdown contents before building and again on completion. Reject untracked code and changed contents. A commit id misses edits and invalidates harmless prose changes. Edit only Markdown during any `baseline.ts` run. Commit generated inputs such as `memory.json` before the next run. Report each active runner before its fork.
- Derive a failure replay's runtime, workload, route, input digest and concurrency from its failing row, then check them in the replay output. HTTP model inputs contain repository documents: use `--fixture-ref <revision>` to recover their recorded bytes; the same fixture name or approximate size does not identify the input.
- Verify documented package commands and direct launchers with build output absent; testing only
  the launcher misses wrapper prerequisites. Build declarations before checking harness types, then
  load public fixtures; a gate that builds first cannot prove this ordering.
- Run Rust benchmarks through `bun scripts/rust/cargo.ts run --release --manifest-path
  rust/bench/Cargo.toml -- [mode]`; direct target binaries may be stale.
- Measure each variant as a production artifact. Include Rust optimization, `wasm-opt`, and the
  variant's allowed WASM features. Never optimize a fallback with instructions its hosts cannot run.
- Pin historical toolchains and engines. Use absolute runtime paths, link the current build tools into
  temporary worktrees, assert runtime versions, and prove one known build before a bisection.
- Build shared artifacts once. Parallelize only work that cannot contend for the measured resource.
  Import feature factories from the measured revision; structural option checks cannot prove version identity.
- Resolve runtime executables through `prior-art/runtimes.ts`; do not construct installation paths
  from version labels, because runtime families use different installation layouts.
  Before release measurements, refresh channel pins through their version managers; readback proves a version, not freshness. Requalify changed releases without repeating unchanged members.
  For releases installed outside asdf, set `PJR_RUNTIME_PATHS` to the family's release-to-executable map; the resolver checks each binary's reported version.
- Check workerd itself for edge freshness; stable Miniflare may pin an older engine. Verify any engine override through the existing workerd platform member before treating that runtime as qualified.
- Choose an isolated test browser before changing a shared installation. Inspect configured paths, application homes and managed browser caches; read the actual engine version, since user agents can hide it. Qualify the engine named by HLD; identify a WebKit test build as that engine, never as a Safari application release. Do not add a stable-Safari gate absent from HLD.
- Identify the renderer executable and mapped engine libraries when a browser runs page code in another process; the UI process's framework alone does not identify that engine.
- Open benchmark browsers through scripts/browser.ts so platform proof and timing use the same engine-selection and cleanup path.

## Prove correctness before timing

- Compare every measured result with the public oracle. Reject a timing cell whose structural digest
  differs; stopping early is not speed.
- Require identical input digests and units across hosts. A runtime-local oracle can agree with a
  route while both consume a different document; reject those timings before comparing them.
- Keep valid JSON beside damaged input. Ordinary input must not pay for recovery features.
- Generate complete tokens for clean workloads at every accepted size; check odd and even sizes with `JSON.parse`, because a recovery oracle can agree on malformed input.
- [Compare each pair](MEASUREMENT.md#comparable-work) on its dialect against that runtime's standard parser. Require one source-derived answer per timed repair. Check each rival against it before timing (`rust/docs/conformance.md`). Time damage alone AND combined (unquoted keys plus a cut) because fast individual repairs can interact badly. Keep the original row and add a fair comparison alongside it.
- Keep one comparison matrix. New JavaScript, Rust, native, WASM, or rival subjects implement the
  registered runner protocol and use the shared cases.
- A runtime probe does not typecheck a harness. Run the repository typecheck before keeping it.

## Control the machine and estimator

- **The maintainer's machines are never idle (other agents, builds and models run all the time): NEVER wait for a quiet host, gate a run on load, or write "rerun when quiet".** Design each comparison to survive load: pair the exposure (both versions in one process, as `bench/ab.ts` does, or interleaved fresh processes; never A's batch then B's), count executed work beside wall time where the platform offers it (`rust/bench/insn.ts` for Rust), read today's noise band from an A/A run, and report an unsettled difference as inconclusive with its spread. Record `uptime` beside instruments that do not keep host load; native async JSON observations keep load and parallelism. Retain slow observations and do not infer their cause from load alone.
- **For speed, take the minimum within each process and the median across fresh processes, and report cross-process spread, all through `bench/estimator.ts` everywhere, probes, tests and `rust/bench/*.ts` included:** `estimate`/`estimateAsync` (one subject), `estimateEach` (subjects compared in one process), `combine`/`median` (across processes or repeats), `stable` (a published figure). A hand-written timing loop or `median` skips the estimator's invocation-count warm-up and convergence stop within a wall-clock budget, and two copies of one statistic print two answers from the same samples. `MEASUREMENT.md` owns the rationale and cross-language translation.
- Compare ratios against the same runtime's standard parser in the same process. Absolute throughput
  describes one machine state.
- Change microbenchmark inputs each iteration; check that the final values differ so the optimizer cannot remove the operation.
- Source checkpoints do not bound final conversion or assembly. Vary total input and time indivisible
  finalizers separately.
- Explore numeric policy geometrically from mechanism boundaries. Expand until two consecutive values
  on each side lose across every decision metric or hit a contract boundary; then test interactions
  where frontiers cross.

## Publish a claim

- Re-run `bun run bench:baseline` after scanner, builder, or repair-path changes and before citing
  speed. A normal speed run replaces `evidence/throughput.json` even without a candidate. It leaves accepted ratios unchanged until acceptance. Updating the baseline is ordinary work, never a question to the maintainer: run with `--candidate <ignored-file>`, accept with `bun run bench:baseline:accept --candidate <same-file>` (which re-renders the tables) before any other non-Markdown edit, since accept refuses a changed tree, then delete that file. Accept only after recording changed measurements and material slowdowns
  as optimization work; mark an unknown cause as unknown rather than require attribution before release.
- Re-run `bun bench/prior-art/compare.ts` after behavior changes and before citing prior-art tables;
  its agreement column depends on this package's current answers.
- Publish speed on the fixed log-uniform ladder owned by `bench/estimator.ts`. Do not copy exact
  intermediate timings into docs.
- Treat size and peak memory as separate instruments. Size is deterministic and may be exact; memory
  gets its own repeated-run precision. Do not apply speed rounding to either.
- Before trusting a retention bound, require the same heap counter to detect a deliberately retained
  control of the same shape on that runtime; a counter can omit owned backing storage.
- Put the measured runtime, machine, workload, artifact, and command beside a claim. State the
  uncertainty and the strongest control that could still change the conclusion.
- A sentence saying a rival lacks a mode, an input type or a report is a measurement. Read the rival's
  shipped declarations first, register every such mode as a `compare.ts` adapter, and write the
  sentence from the resulting row.
- **Never type a measured figure into a doc: render it from its stored measurement and gate it.** `bench/prior-art/speed-tables.ts` renders the `docs/PRIOR-ART.md` speed, stream, Python, C/C++ and memory tables from `baseline.json` and `memory.json`, and the README import-cost table from `bench/size-baseline.json`; `bench:baseline:accept`, `--memory` and `size-check.ts --write-baseline` run it, and `bench:tables` in `bun run check` fails on any difference. `bundle-size.ts` writes its own table and provenance. Each hand copy here drifted (a stream table on Bun 1.4.4, C/C++ prose saying "clean only" while the runner timed JSONC, a README `parse` size 25% low). Prose beside a table states magnitudes or points at the table, never its cells.
