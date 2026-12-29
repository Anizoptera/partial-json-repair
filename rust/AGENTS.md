# Rust crate

**Before trying a design**, check `rust/docs/rejected-designs.md`. Retry a loss only on a changed premise. **Choosing a reader or judging a probe?** Apply `bench/MEASUREMENT.md#comparable-work` and `rust/docs/techniques.md`. Derive jobs from both APIs. Expose missing comparisons when a profile or implementation disappears. Judge each delivery independently of replay.

**Before choosing work or changing a route**, name the caller's result, default cost and optional work. Include copies, fallbacks and feature builds. Preserve content, settings, refusals and stops. Invent nothing. **Always ship the fastest correct JSON path even if it loses on damage.** Keep the fastest recovery for each setting. Disabled repairs and unused options cost nothing. If combining winners slows either call, redesign the handoff.

**Before recommending or starting work, read THE QUEUE in `rust/ROADMAP.md`.** The request sets scope and completion. Choose from the queue only when asked to choose work. Never start the next job automatically. Before writing a reader or feature, search `rust/docs/what-exists.md`. Check the real public call before promoting a forced-reader failure. HLD P3 permits independent routes to differ. Fallback within a route must preserve its answer. Fix exposed wrong outcomes, leaks and broken cancellation in the implementation that will serve the call. Distinguish choosing an engine from falling back after entry. Credit delegated recovery, then check what each engine does itself on ordinary inputs. When asked to choose an engine, choose the fastest complete strategy per case, charging it for every attempt. Concentrate floor work on the leader for that job. Require a concrete caller gain before extending slower variants. Compare explicit settings separately. Never spend default work on matching another reader.

**For each option and repair, start with the expected caller result.** Match both APIs to the bindings. Exercise every applicable public call. Use the existing joint verdicts under `docs/conformance.md` to locate the failure. Reproduce it with its control before changing the shared decision. Retain separate implementations where costs differ. Judge the full request independently of speed.

**Before changing configuration, recovery, diagnostics or dispatch**, read `rust/docs/pay-only-for-what-was-asked.md` and `rust/docs/conformance.md`. Identify what the switch changes first. Disabling an optional interpretation can preserve literal text. Refusing a recognized repair must retain useful data. Check both settings on the actual call with reports off and protect every affected default. A replay cannot judge a call it never makes.

**Before editing the Rust work order**, read `rust/docs/planning.md` in full.

**Before planning, proposing or changing a route, judging a difference or citing performance**, read `rust/docs/route-design.md`. Derive the structure from the job. Public types follow the fastest useful result. No internal conversions. Profile before naming a cause. Compare each public route, copy and rival on the same job.

**Before changing a parser, recovery or options**, pin the pre-batch commit through every fix. Loop in seconds on the compiler and known answers (`rust/docs/gate.md`). Readers can share a mistake. NEVER time that loop. Run `bun rust/bench/shapes.ts <base>` after every reader change and `balance.ts <base>` ONCE per settled batch. Check every axis on clean, damaged and cut input and every feed size (`--feeds` alone between batches). Batch `rust/bench/src` separately to avoid full rebuilds. **Keep each win where it applies.** If the fastest clean reader loses on damage, fix the handoff. Select by settings before reading. Never pre-scan for damage, charge defaults for unused features or trade losses against wins. **Supply missing tests or measurements before deciding.** Verify the actual reader for each public verb.

**Recovery, selection or repair? Run `bun run rust:conform` before benchmarks.** Check values, settings and features on affected calls first. Commit reminders cover settled batches.

Before any temporary edit read `rust/docs/speed-targets.md#the-switch-off`.

Before comparing or reusing binaries, read `rust/bench/AGENTS.md` and `rust/docs/speed-targets.md#chasing-a-regression`. Count the settled commits once before closing. Speed alone never blocks release or review.
**For standings**, start with `bun rust/bench/insn.ts --cached`. Separate missing measurements, disputed answers and speed findings. **For a measured range**, replay `bun rust/bench/insn.ts --cached=<end> <base>` first. Use the recorded revisions even if HEAD moved. Check missing evidence before measuring. For a regression (B/A above 1), read `rust/docs/speed-targets.md#chasing-a-regression` before the SECOND A/B round.
For rival leads, copies, Cargo features, predicates and promotions, follow `rust/docs/rival-copies.md`. Treat a slower public call as a reason to trace it. Before switching readers, verify which one answered, what else ran and whether the replacement delivers every requested outcome faster through the public call. For floors and speed choices read `rust/docs/speed-targets.md`. For writers, strictness, precision or value representation read `rust/docs/core-constraints.md`.

## Core constraints

**Adding a public item, a stored field, flag, map or copy, a `std` use in core, state outside an explicit context, a recursive walk, a hashed index over input keys, or a byte-ABI entry point? Read `rust/docs/core-constraints.md` whole first:** it owns the caller-job test for public items, "store nothing derivable", `no_std`, linear non-recursive walks, crafted-key bounds and the one byte-buffer ABI.

**Adding an item (fn, impl, `pub use`, a method) to an existing Rust file? Read `rust/docs/core-constraints.md#adding-an-item-to-an-existing-file` first: an insert (Edit or script) anchored on an item's `fn` or `#[` line steals its doc and `#[cfg]` and compiles clean.**

## Gate

**Running `rust:check`, a Cargo test, Clippy or a reduced-feature build, writing an `#[expect(…)]`, or changing a public item's shape (signature, `pub` field, variant, option) or a feature-gated item? Read `rust/docs/gate.md` whole first:** it owns the narrow test loop, which feature builds `--all-features` cannot see, the bench and `size.ts` consumers no gate compiles, test failures and formatting.

Before building or packaging Rust release artifacts, read `docs/RELEASE.md#rust-release-artifacts`.

## Workspace shape

- **Adding or changing a workspace member, its manifest or lint opt-in? Read `rust/docs/workspace-members.md` first.**
- **Adding unsafe code, a SIMD tier or kernel, or a `no_std`/WASM/WASI target? Read `rust/docs/unsafe-and-targets.md` whole first:** it owns how unsafe is confined (allowed wherever a floor needs it, isolated in the kernels crate behind a safe function by default; never a reason to keep a slower path), the per-CPU ladder, kernel stop sets and the freestanding-target rules.

## Chunk boundaries

**Changing how a reader pauses, resumes, slices whole input or waits on lookahead at a chunk edge, or adding any verdict or gate that can answer "wait" or decide on a unit that may not have arrived? Read `rust/docs/chunk-boundaries.md` whole first:** it owns missing-lookahead pauses, aligned differential tests, slice edges and unfinished-token release.

## Stream bounds

Before changing stream code (`crates/partial-json-repair/src/stream/`, or a `js-adapters/` host driver, cursor or pull source), read `crates/partial-json-repair/src/stream/AGENTS.md`: it owns the bounds, delivery ownership, preview and settings rules.

## Pay only for what was asked

**Writing or changing code that records repairs, errors or reports, or any per-token copy, count or index whose only reader is optional (fragments, a retained bound, reports, selection), or anything behind a feature or a diagnostics mode? Read `rust/docs/pay-only-for-what-was-asked.md` whole first, BEFORE the first line, and that includes the moment you add a sink parameter (`Option<&mut Vec<_>>`), a const flag that turns recording on, or an `if options.diagnostics.reporting()` branch to shared code:** THE TELL: shared parse code now names a report-only function or instantiates a recording copy of a reader.

## Conformance

**Changing conformance (`scripts/rust/conform.ts`, `canonical_of`), report completion or refusal paths, selection cancellation or what a stream profile checks? Read `rust/docs/conformance.md` whole first:** it owns those rules (report scope on both paths, cancelled selections never exposing an unbuilt root's `null`, canonical strings never crossing bindings).

