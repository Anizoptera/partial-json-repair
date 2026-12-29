# Streaming invariants

Binds TypeScript stream code (`src/`) and the Rust stream code, whose `rust/crates/partial-json-repair/src/stream/AGENTS.md` points here. Read it whole before changing streaming, transport, pacing, cancellation, worker or snapshot code.

- **Each streaming use gets its own best result; one use's target NEVER limits another.** Model reply on screen: each field shows within 1-3 tokens or 16-32 ms of its bytes; faster is invisible to the user. Bulk JSONL or logs: large batches at maximum throughput. The caller picks chunk sizes: keep granularity under the caller's control, default tuned for model replies. NEVER batch feeds by byte count alone in the core: it has no clock, so when the model pauses, the last token waits indefinitely. Batch by time only in host wrappers (they have a clock) or when the caller pulls a view to draw.
- Preview completion is not delivery. Show closed candidates held for lookahead before waiting for input; suppress only roots already delivered.
- Keep checkpoints, host yields and publication separate. Consumer suspension MUST NOT accelerate updates. Follow `docs/API.md`'s pacing contract: configurable independent controls, ready UI/network presets, useful defaults. Measure tasks, updates, copies, throughput and latency on static/live input with cheap/expensive consumers before choosing values.

- Use shared-memory cancellation when available; otherwise service per-call cancellation messages through the existing cooperative executor. Missing shared memory alone does not make an available worker unusable, and a local stop must preserve siblings.
- **A transport adapter drives no scanner.** `transport.ts` alone owns source iteration, final tail,
  early closure, and abort. `parser.ts` owns build or refusal. Other stream shapes delegate to these
  paths. Keep imports from transport to parser type-only to avoid a cycle.
- **Check current platform bridges before adding an adapter.** Prefer standard composition when it
  preserves cancellation and backpressure. If it measures worse, first test whether this library
  breaks the bridge.
- **Every rewind retracts builder state to the same mark.** Pair the mark with the rewind target so
  replay cannot duplicate repairs or penalties.
- **Cancellation, host yielding, and backpressure are separate controls.** All executors check one
  operation-owned stop state. Same-thread work also yields for callbacks; pull acknowledgements bound
  demand. Apply the delivery budget to buffered EOF results too; consumer microtasks do not service
  host callbacks. Test cancellation from a queued host task, preserving unread recovery; synchronous
  abort inside the consumer does not prove callback liveness. Measure scheduler changes through
  `bench/async.ts` on public routes.
  Prefer an available explicit host-task wait over MessageChannel fallback; channel delivery alone
  does not prove queued timer service. Keep the packed browser/edge queued-cancellation case.
  Resumed callers must still share the host-task budget; resolving one wait must not grant every caller another scanner quantum. Bound admission without waking the whole backlog again on each turn.
  After creating a channel, a host yield MUST attempt both port closes before settling; preserve setup and cleanup failures.
  On host-yield failure, stop chunk and buffered-EOF delivery with typed unread recovery; NEVER run EOF repair, label it source-error or reject iteration.
- Capture an existing abort before listener setup; task wins an already-aborted tie. Unneeded host setup must not replace cancellation with a failure.
- Cancellation subscription or signal-read failures return typed `signal-failed` outcomes, including joined task/call signals. Setup failures consume no input; later failures preserve available recovery. Release partially acquired listeners and keep their cleanup causes; valid options must not turn host failures into thrown public calls.
- **Each async engine projects all whole-input verbs from one resumable operation.** A worker around
  a synchronous call cannot provide bounded cancellation; reparsing after progress can disagree with
  the stopped state.
  Charge validation stack unwinding and skipped inherited keys too; counting value visits alone
  leaves unbounded work after the last leaf or between own members.
- Nested mutable selected values must stay independent in failed recovery as in normal delivery.
  Use the resumable copier when stopped; an open container is not frozen merely because the mode
  freezes completed branches. Test parent writes against the separately selected child.
- Use cloned parent references and registered slots for worker metadata; repeating root paths grows with depth and key length. Freeze reference slots only after their identity links land. A settled scalar prefix may become readonly earlier, while its array is still packet-sized; the first readonly index can otherwise trigger width-sized native work. Counted property calls do not prove bounded native cost. Verify storage and receipt costs through installed routes.
  Worker byte requests must own only the caller's visible window and transfer that copy; never clone unrelated backing storage or detach caller-owned bytes.
  Exact numbers are leaf objects, not primitive scalars: restore each shared clone once and keep
  aliases across batches, including a selected parent and its separately selected numeric child.
  Once a shared container has a registered destination, later batches send a shell and identity
  link rather than cloning its payload again; light containers need this rule too.
  Batch identity links under the piece budget; one message per alias adds needless host turns.
- Before changing transfer planning for a synthetic graph, reproduce its alias identity and delivery
  order through a public caller; same-thread recovery is the oracle, not the fixture's assumptions.
- **Test worker failure through packed public calls on every host.** Observe errors and terminal
  events, including per-port `messageerror`; discard that call's worker state without stopping siblings.
  Restore caller-owned cancellation reasons at reception, including nested causes; structured clone
  cannot preserve functions, symbols or local object identity.
  Retain early failures until subscribers attach, close both channel ends, and settle every
  active call with a typed failure.
  Port listener registration and startup can fail before a request is sent; guard both through
  the same cleanup, release without waiting for acknowledgement, and prove the next call is usable.
  Retain startup release handles until the host release succeeds, so failure cleanup can retry.
  Allocate the shared stop cell before owning a channel so allocation failure cannot strand ports.
  If allocation, listener setup or request posting fails, return the typed failure with any cleanup cause; termination must not escape as a rejected public call.
  Cache only successful worker startup; failed attempts must preserve their typed reason and permit a later retry. Clear a failed cache entry only if it is still that attempt, so older waiters cannot erase a newer load.
  Own a worker until termination completes or its exit is observed; an error alone proves neither. After failed termination, unref an idle server worker so a settled failure cannot keep the process alive, and retain a live worker for cleanup retry before replacement.
  When the host reports port closure, stop that call without waiting for an impossible discard
  acknowledgement; the packed regression must settle without its fallback and preserve siblings.
- **Bound async scans with source slices, not a masked cursor length.** Lookahead reads retained text
  directly. Keep complete source only for diagnostics and compare every observable with one-shot
  parsing.
- **A stream holds what it has not delivered, never what it has seen.** Per-root facts live in one
  `FinishedRoot` record in a `RootLog`, released by the reader once delivered; a new array indexed
  by `valueIndex` grows forever on an endless stream. `test/stream-memory.test.ts` guards it.
  Clear delivered payload references immediately; deferred array compaction must not retain them.
- Fragment delivery must release obsolete source-position history too. Keep positions needed by open values, diagnostics and replay without retaining an entry for every delivered chunk; a single large scalar must not make mapping storage grow with everything already emitted. Preserve chunk-local byte/UTF-16 offsets at completion and on failure. Keep optional history traversal in stream code; methods on the shared lexical class can survive in ordinary parse bundles.
- A closed stream with a requested view keeps detached recovery readable through `snapshot()`.
  Detach that view when a limit stops processing, before clearing scanner state; preserving recovery must not retain the abandoned decoder or replay source until an explicit `close()`.
  Owned snapshots must copy mutable match records, spans and cut metadata from stored state, not only value trees.
  Retention checks must distinguish that view from abandoned scanner state; callers release the
  stream handle when they no longer need it. Preserve snapshots already held by the caller.
- **Deliver every completed value exactly once.** Share manual drain ownership and unread-result accounting across engines. `feed()` yields its chunk's results after earlier unread results; `end()` yields only undelivered results. Unread values count toward `maxRetained`. Test multiple roots across both drains: replay duplicates consumer work; dropping unread results silently loses data.
- **A manual async-iterator wrapper calls `return()` in `finally`.** A `next()` loop does not inherit
  `for await` cleanup. Worker abandonment discards, waits for acknowledgement, then releases or
  terminates; signal cancellation still returns available recovery.
  Preserve a consumer's thrown cause even when disposal fails: aggregate the consumer cause first and cleanup second, with cleanup as `cause`; thrown `undefined` is still a cause.
- Caller listener removal must not prevent parser closure or producer cleanup. Attempt independent releases even when one throws, preserve each cause, and verify terminal iteration plus the shared `close()` result. Iteration reports removal failure before its final summary, secondary to any source failure or abort; later `close()` retains that cause.
