# bench/async.ts probes

Measure the full public call from invocation to settlement. Keep observer work outside that interval.

## Routes and sampling

Use the same workload and route pairs for launch, observation and replay. The launcher checks the returned identities and statuses against its request. A child can omit one concurrency level and repeat another without changing the count. Derive default levels from the observed host's parallelism. Keep synchronous parity separate from the independent source check because both package paths can lose the same value.

- Use `bench/async.ts` for async correctness, scheduling, cancellation, scaling, concurrency, and
  public-route timing. Its outer process builds, typechecks and packs the package; do not prebuild it. Only the `--observe` child
  measures. Bound each sample's time and gaps to invocation through promise settlement; observer setup, timer cleanup and post-call counters are outside that interval. Keep the launcher's default workload set equal to the selected observer mode's set; explicit workload filters may select other cases. Verify dispatch through the real CLI's per-case output. Add isolated-route axes there; benchmark logic never belongs in `src/`.
  Ordinary timings include WebKit/Chromium (iso and plain) and workerd (`--runtime platforms`). Use `--workload concurrent` for CONCURRENT_WORKLOADS; `--concurrency N` reports whole-batch completion and verifies each call, not per-call latency. Checkpoint, RSS concurrency, profile and CPU probes remain native-only. Qualify browser and edge async scheduling before final speed comparison; synchronous throughput and platform-correctness checks do not measure callback responsiveness.
- If a selected slow route cannot converge within the default budget, use `--sampling-budget <milliseconds>` with explicit runtime, workload and route selectors. It divides the budget between invocation-count warmup and convergence sampling, records the requested budget with `--json`, and retains the observer timeout. Check actual warmup calls and convergence before using throughput; a larger budget establishes neither convergence nor a met timing target by itself.
- Use `--route-concurrency --concurrency 1` to isolate one call's sampled process RSS. Keep the
  highest observed peak, including warmup; a minimum cannot establish a storage ceiling. RSS
  includes allocator and worker storage and can miss between-sample peaks; it is not a heap bound.
- **Judge the worker route's main-thread gap at 8 MB too:** `bun bench/async.ts --route
  typescript-worker --workload clean-array --size 8388608` (one workload: all of them overrun the
  observer's 30 s bound). The default 64 KB size cannot see a cost that grows with the result:
  receiving one whole 8 MB result blocked the main thread past 32 ms while every default cell passed.
- Measure one large object key separately from many nested keys: equal total input does not prove
  the same structured-clone or property-insertion cost. Use `single-long-key` alongside
  `deep-long-keys` before judging worker receipt bounds.
- Measure cancellation checks, host yields, and backpressure separately. For cooperative work, record
  event-loop delay, cancellation latency, complete-call latency, throughput, and scheduler cost.

## Observer isolation

- Give each runtime, workload and route a fresh observer so another cell cannot warm its first-call worker pool; reuse workers only within that cell's warmup and repeated calls.
  Construct the worker and attach readiness and error listeners in the same task, before yielding. A web worker's readiness event can otherwise be lost; require its acknowledgement before interpreting startup timings.
  Compute route oracles in a separate process using the same runtime and packed package; reuse each workload's digest across forks. Verify input, options and workload identity with the first result, after timing: hashing input beforehand warms the first measured read. An oracle in the measured process also leaves garbage that can pause later calls. Validate every result after timing; sample route memory before validation while results remain held.
  For ordinary timings, retain every sample output until sampling ends, then verify each. Require the captured count to equal first + warmup + timed calls; missing captures must fail. Verification between samples contaminates later calls with its garbage. Batch retention is not a footprint measure; memory probes keep their own lifecycle and sample before validation with results held.
  Pass option hashes in oracle arguments, not selector text; large literal paths can exceed the host's argument limit.

## Cancellation and counters

Use `--cancel-after-first --workload many-roots` to measure cancellation from the first
delivered value through terminal iteration and cleanup. The oracle requires that value once
followed by an aborted failure; cold settlement is separate, and the maximum includes cold,
warmup and timed calls. Abort runs in the consumer callback, so this measures settlement, not
queued-callback liveness, cancellation during startup or cancellation during an active token scan.
Use `--gap-cpu` only to pair a host gap with process CPU in that interval. CPU includes GC and workers;
low CPU can still mean synchronous blocking. It identifies no library frame and does not explain a timing miss.
Before trusting event-loop counters, require idle and blocking controls to differ. Omit optional probes from ordinary timings.
For CPU-counter qualification, budget the busy control in caller CPU time and bound hangs separately in wall time: a wall-time loop can expire while descheduled. Responsiveness still uses wall time. Do not call a remote counter delta an upper bound without bounding stale accounting; repeated caller-side CPU reads in the busy control can refresh what it should challenge. Read caller CPU at both callback-gap endpoints when attributing that interval.
Parse generated Bun preloads with `Bun.Transpiler` before launching a build; quoting errors must fail before setup work. For inherited preloads, use `BUN_OPTIONS=--preload=<path>` and require the observer's marker. The spaced form can make `bun run` print help and exit zero without running its script.
