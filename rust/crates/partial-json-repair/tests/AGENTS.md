# Crate tests

Put public delivery checks in the existing contract target. A test confined to the benchmark workspace never runs under `rust:check`. Required external inputs must fail loudly when absent. Use the Cargo wrapper to supply pinned files.

**Derive expectations from the caller job, input and effective settings.** Preserve tests of every option, recovery kind, input form, useful content, typed refusal and stop. A new reader losing one is broken. Fix its decision. Never change expected data, add a decline or reroute the call to get green. Correct an incidental spelling only when the caller still gets the same required information. Isolate a genuinely unresolved failure during a route swap with `#[ignore = "BROKEN: <observable failure>"]`. Track the test by name. Restore it with the fix.

Before expecting refusal, check whether the setting instead chooses a reading or a schema projection. Toggle just that bit from the actual default. Turning off an already disabled guess proves nothing. See `rust/docs/conformance.md`.

Compare routes only for a shared requirement. A fallback must preserve its own route's answer. A different default alone proves no defect.

For async streams, distinguish a cooperative yield from waiting on the source or a timer. `Pending` alone proves none of them. Isolate work and publication budgets for ownership assertions. Exercise actual wakeups separately.

**Before dropping a direct test as duplicate coverage**, verify the seed reaches the same public call, input form, settings, feature build, reader and observed fields (`corpus/AGENTS.md#what-a-seed-replays`). Otherwise keep the distinguishing test. A disabled repair on ordinary Rust text or bytes, an every-split pause and a final handover can each escape recorded replay.
