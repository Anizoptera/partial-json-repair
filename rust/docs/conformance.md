# Rust conformance and reports

Replay measures agreement on recorded inputs. Both implementations can lose the same content. Use [the joint report rules](../../bench/MEASUREMENT.md#recovery-evidence) for correctness and capability claims.

**Read `complete` as “no pending judgments in this export.”** Report delivery differences by route alongside setting effects, blocked calls and missing capabilities. An effect can pass while both arms lose a field. Never sum overlapping counts or call a profile an option. Inspect the input, requested setting, expected field and actual result before attributing a defect.

Keep the input, call, requested settings, applicable routes and expected fields together in the case. Link variants to their control at creation. The comparator alone assigns verdicts. Derive the option matrix and details from those verdicts. A viewer must never reconstruct which results were required from observed differences or profile numbers.

Read the option matrix with `bun scripts/rust/gap-view.ts <report.jsonl.gz>` or pass an uncompressed report. Append a setting such as `recover.single-quote` for its comparisons, or `--all` for every delivery, including inputs without isolated controls. Filter by input with `--id <id>`. Keep the report private. **For a question the viewer cannot answer, read records ONLY through `jsonLines` (`scripts/rust/json-lines.ts`), NEVER `node:readline`:** readline also splits at U+2028 inside JSON strings, so records vanish from your totals. Check your count per kind against the final `summary` record before using any figure.

Before claiming coverage, trace a caller question from its declaration through the comparison to the displayed answer. Remove a required observation and change another in memory. Both gaps must remain visible. Repeatable output and successful rendering alone would also pass with an incorrect verdict.

Generate the offline inspection report with `bun scripts/rust/gap-view.ts <report.jsonl.gz> --html <measured-revision>`. Open `evidence/state.html` locally. Never publish or commit it. The examples contain real input. Reuse the same archive, generator checkout, baseline files and pinned observation cache to reproduce it.

An incomplete counter cache must leave the answer report usable. Keep the runner's failure status and declared rows. A saved page for the same cost revision can supply historical observations only. Label them and withhold rankings. Never reuse costs from another revision or infer a missing build from its name.

On generation and reload, compare the live schedule with recorded answers. Keep missing jobs separate so a saved gap can never count as an answer. The offline page shows the schedule at generation. The browser check must use the same reconciliation as a rebuild.

Read selected examples against the route totals. Use the input ID for the full evidence. A selected example illustrates one judgment. A required repair, a reported diagnostic and a changed setting answer different questions. Count each separately. A missing, pending or blocked call leaves the comparison incomplete even when another call differs. Show both facts. A declaration without a comparison stays untested.

Keep the build in the benchmark identity. A measurement for one build cannot fill another build’s empty cell. Keep correctness and cost revisions separate. Join the measured subject to one matching answer by revision, executable build and full job including settings and chunk plan. An archive name proves no revision. Preserve unpaired observations and show why they cannot rank. A rival that returned different data cannot establish a speed win. A modeled instruction floor is an estimate, and a measurement below it challenges the model.

Cost reports must identify the actual benchmark call, input, delivery and configuration. Display measured instructions and cycles in the same normalization, with totals available per call. Separate the call's result from its eligibility for comparison. Explain rejection, an unrepresentable answer, unverified delivery and missing evidence separately, without inferring an unsupported library capability from a failed adapter. An absent tree alone cannot distinguish rejection from a conversion failure. A nonpositive counter difference supplies no usable cost. Put step-model estimates and their assumptions in separate details, outside the measured competitor table.

Apply `bench/MEASUREMENT.md#comparable-work` to every ranking, including historical ratios and folded cells. A single parse cannot stand in for all JSONL records or for a stream with intermediate reads. Keep one result per runtime, workload and actual call, including excluded answers. Show readers and rivals together in MB/s. Keep instructions and historical rounded ratios separate. Name each clean reference and group equal bands because rounding destroys their order. Pair readers only under `rust/docs/bench-rows.md` apples to apples: a reader timed under a lighter contract than its peers (input padded once outside the timing, a parser reused across calls, a tape instead of a tree) is a defect in that subject, never a lead.

Use the [throughput owners](../../bench/prior-art/AGENTS.md) for all reader and schedule facts. Reject unknown ids during capture. Group by the underlying work, never by display text. A wording change must leave every comparison intact. Derive axes and labels from records. Derive the engine and ownership of each copy through `originOf`. Baseline, explorer and Rust tools must never infer identity from spelling.

Use the same `auditRates` result for local rates and candidate ratios. Keep observed rejections separate from the record’s declared limitations. Divide by the recorded runner reference within each fork before aggregation. Preserve the reference observations with the capture, including calibration-only calls. Recompute ratios at acceptance before writing. A matching source revision cannot vouch for a changed review file. Keep that denominator in History. Require every scheduled release, runner, input schedule and applicable reader at capture and reload. Omit impossible runtime combinations. A sibling release, published ratio or another reader cannot fill a gap.

Derive expected values from the source, including complete records before a cut. Time unambiguous damage alone and in combination because interactions can reverse the result. Check the source, expectation and adapter on disagreement. Preserve the difference even if every parser agrees. Judge ambiguous damage in `bench/prior-art/compare.ts` and `test/rival-differences.ts`, outside speed rankings.

Every required cell needs a rate or a reason. Separate declared limits from observed differences, omissions and failed runs. Silence cannot prove disagreement. Preserve actual outcomes per release, input and attempt through reload. Explain the loss in context, such as a reader returning only the first record. Investigate unexplained output before citing it.

Show both packages and all rivals on the selected input. Keep absences outside the rate sort. Group by reason below the rates, naming affected readers, inputs and runtimes. Highlight unexplained differences first, then explained differences. Keep unsupported inputs in reader details. In matrices name each absence in its cell. Mark a pair never owed only when the inventory proves it.

Keep the runtime release even when only one appears. A saved result must identify its subject alone. Omit redundant labels only when identity survives. Share independent axis filters between table and details across input changes. Allow family and version filtering. Group C, C++ and Rust under Native while naming language, toolchain, build and input ownership on each row and in filters; validated text and bytes are different entry conditions named there too, never separate rankings (`bench/MEASUREMENT.md#comparable-work`).

Speed runs replace `evidence/throughput.json` with local median rates. `--inspection` uses a single fork for magnitudes only. History preserves ratios embedded at export. Label each source by its own capture and distinguish later accepted or local data. Require matching artifacts, inputs, schedules, runtime pins and observations before linking results. Reuse the same inputs to reproduce a view.

Check unavailable hosts before drawing conclusions. Set `BUN_CHROME_PATH` to the Chrome executable if the Playwright browser is absent. For pins outside asdf, `PJR_RUNTIME_PATHS` accepts a JSON map from runtime family to version to executable path. The installed Bun sample cannot fill a different release’s row.

Keep every filtered row in one continuous table so browser Find reaches distant results. Compact rows, keep headings visible and retain the selected record across sorts. Summary and detail tables share one ordering rule. Sort names naturally and quantities before rounding, grouping incompatible units separately. Missing cells come last in either direction. Verify the record order against the original quantities, since distinct values can display identically.

Use `duplicate_keys` or `for_writing` to see the shared native writer comparisons. The binding fixes these choices. TypeScript supplies a default result only.

Count a writer as blocked only when its own parse returned a typed refusal and supplied no root. Keep the refusal visible. Require a separate writer comparison on the same value and check its input survived transport. Never credit the blocked pipeline with that result. A missing parse or a missing write after success leaves coverage open.

Build the required setting set from TypeScript options, stream controls and the exhaustive Rust constructor comparison. Profiles may add cases. They cannot remove a setting. Route binding-fixed fields to native writer controls. A report loaded from an older run must expose newly required settings without inventing evidence.

Count a delivery once per setting even when several controls share it. A failure on one arm belongs to that input and profile. Only an isolated effect check tests the setting itself. Read TypeScript, Rust binding and native recovery separately. A decision check covers acceptance or refusal only. Missing evidence and untested capabilities stay visible even when all observed answers agree.

Use `repair:single-quote` for deliveries that require or exhibit the repair and `recover.single-quote` for the switch comparison. Read source requirements separately from observed witnesses. Older archives contain only witnesses, which cannot expose a repair omitted by both implementations. Keep unjudged calls in the full view.

The recorder designates the first observed example for each requirement. Strict replay requires all witnesses. A survey must report missing witnesses and continue judging the other calls. Check the expected effect on each side, including retained content on refusal. One failed witness cannot disprove every example.

Choose the field the caller controls before comparing answers. Both calls can succeed while changing a cut, a selected value or a delivery. Check each arm against its own source expectation. Keep the comparison open if either input, setting or answer is missing. A different field changing cannot satisfy it.

For forgiving quote replay, compare unresolved raw input at each feed boundary with `maxBuffer`. A long suffix resolved in the same feed costs no carry. Escapes can shorten the decoded value without reducing the replay source.

Keep the source and delivery distinct when judging loss.

- Count raw scalar units before rounding, nesting separately from length, and retained content separately from released fragments. Decode escapes before cleaning keys. Keep original spans through edits and byte replacement.
- Check ordered occurrences before resolving duplicate keys. Later replacement can change final selection without erasing a published match. Check each fragment's new entries and cumulative counts.
- Judge each live prefix before EOF. A split character, pending number or doubtful closing quote can still change. Compare shape against delivered values, including retained data on refusal, and repair against the source.
- Check each build and route directly. A child fragment cannot prove outer array delivery. Dropping an iterator shows whether pulls stop, never what cancellation returns.

Start with the matching private export under `evidence/recovery-gaps-*.jsonl.gz`. Check its revision against the affected code. For stale or missing evidence, replay the failing public call and its control. If the field is recorded but unjudged, fix its comparison. Regenerate a requested full report once on settled inputs with `bun run build && bun run rust:conform --gaps evidence/recovery-gaps-<revision>.jsonl`, then delete the superseded archive once the new page is built: conform never overwrites a report, and nothing else prunes them. Join observations to profiles by index.

Use a fresh private path because rows contain inputs and answers. Preserve owner-only access when compressing. Shell redirection creates a separate file with its own permissions, so set `umask 077` in the compression subshell before redirecting to a new archive.

Each Rust replay owes one answer per observed call and delivery. A match reuses the recorded answer. A difference carries the Rust answer. Reject repeated results before deduplication, even identical matches. A duplicate can hide a missing call. Never replace the baseline with conflicting evidence.

Check the final summary. Its absence means interruption. Count unresolved judgments by package, call, input, settings, build and delivery. A value check leaves cuts and reports open. A paired example leaves other calls open. With `complete: false`, continue from the missing judgments. Never present partial coverage as a finished batch. Report confirmed defects separately from untested capabilities and replay differences.

Compare the union of public capabilities in both directions. Keep a missing counterpart open even when the mechanism is platform-specific. A wire translation, fixed field or missing replay leaves native support unverified. Defaults may differ. Derive the setting list from declarations, then attach profiles. Missing profiles for pacing, previews or cancellation require direct stream calls.

Read each paired setting by package. Check both selection and retention. Removing repair diagnostics must leave the required comparisons intact. Equal TypeScript answers must survive joint replay because Rust may change. A changed answer shows an effect, which may be confined to diagnostics. An unchanged answer needs an input with a known required difference before calling the setting ignored.

Compare runs by input, operation, delivery and actual settings on both arms. Resolve profile numbers within each file. Link the original request to its effective profile. Pass flags and individual overrides as requested because expanding them before the call bypasses the behavior under test. For Rust, map the requested groups to their member switches, apply individual overrides last and compare with the binding before running the native switch set. This checks equivalent settings, not the presence of a native group API. Keep builds distinct. Report missing arms separately from changed outcomes.

Run both Rust switch sets on the same calls. Equal named bits can still dispatch differently. Read an omitted `rust` answer on agreement as the TypeScript answer and an omitted `nativeRecovery` as the binding answer. A missing judgment overrides either shorthand. Judge each against the source. For `parseBare`, call TypeScript directly with diagnostics and locations disabled. Removing fields after parsing cannot observe a different reader.

For streaming, compare revisions with source prefixes and the final value with the whole source. Vary publication independently of work. Count updates without assuming a fixed chunk size or elapsed time. On cancellation distinguish stopping source reads, releasing ownership and returning retained content. Dropping an iterator alone proves no recovery.

For whole-input benchmarks compare each route with the records before damage. At a cut, check every fully written record in order, the retained fields of the partial tail, the cut path and completion. A matching prefix cannot certify the tail or diagnostics.

Use the benchmark's input generator and build for direct Rust observations. Repeated declarations share an answer only within the same build, subject, input and chunk schedule. Compare a repaired document as JSON, retaining the actual text for inspection. A leaf count cannot distinguish replaced values or lost structure.

Join each recorded row to its Rust observations by ID and surface. Parse every successful whole and selected repair text independently of the recovery engines. Reuse an identical observation for both sides. Report unreadable output by row, side and selection index.

A refusal emits no successful repair text. Check the failure kind and the retained value independently. Even for repair, `failure.recovered.value` is already a value. Decoding it again can turn a retained string into a number. Keep missing recovery distinct from recovered null. When parse refuses, report dependent stringify calls as unexecuted. A skipped call supplies no evidence. Keep expanded comparisons out of the ordinary replay baseline because their extra rows would look like gains.

Every text or byte row requires one TypeScript repair observation and exactly one Rust match or differing answer. Chunk feeds do not call repair. Fail ordinary replay on missing, conflicting or unreadable results after reporting all failures. `--writers` additionally requires at least one writer row. This checks JSON readability only. Compare content, ordered paths, number spellings, completion and failures against source and effective options separately. For benchmarks check the timed public route outside timing. A parse result cannot certify repair.

Matching option names proves vocabulary coverage only. Check behavior at the public call with the option on and off, including fallback and refusal. Derive required outputs from the call before comparing answers. If either recording omits a requested output, name it and keep the pair incomplete. Enabling views adds snapshots even if feed and end stay identical. Separate missing observations from differences. Resolve suspected loss against the original input before using that call as a speed reference. A caller flag can govern several recovery bits. Change the flag alone at the public call and check the resulting bits together. Include parser routing in the same inventory. Prove the chosen route directly because equal values cannot distinguish readers.

Read from `rust/AGENTS.md` §Conformance before changing conformance, report completion or refusal paths, selection cancellation, or the canonical form.

**Reports have completion and refusal paths.** Test report scope, entries, counts, and completeness
through both; a completed value says nothing about a budget stop.

Cancellation of selection must retain selected matches through the Rust result and byte boundary, never expose an unbuilt root's `null` placeholder as recovered data. Keep the requested root separate from any later root being inspected.

At EOF test a lone word both with and without a final space. When `UnquotedRootString` is enabled, keep the spelling even if it could have grown into a literal or number. With it off, check that a lone unfinished token gives `no-json-found` across selection, whole and split input. A refusal with a recovered word invents a candidate. A prefix in prose still supplies no evidence of JSON. Nested values use the cut rules. On cancellation keep a pending number, literal or key in `cut.text` at its live path. Ending the stream would commit a reading the caller never received.

When a dropped member has no leading comma, its following comma goes with it. A later object can start another record. Check that record by path at every split, including after consecutive drops. A real separator between retained members still belongs to the next member. A test that only rejects an invented empty key cannot detect a lost record.

Selecting a later row must recover it even if the earlier rows were skipped. An early array closer before another row changes the enclosing list only. A delivered row keeps its index and value. A list already emitted as a source occurrence stays closed. Check the same path alone and alongside its ancestor, since only the latter retains the entire subtree.
Place stopped scalar recovery at its decoded cursor; a grammar rewind offset is only a re-entry point. Check selected spans against consumed source in each input unit.

The recorded contract (`scripts/corpus/record.ts`) compares canonical strings so implementations need no shared type system.
Rust is another producer for the observation defined in TypeScript, not another harness. Read
`corpus/AGENTS.md` before changing conformance.
Keep native cross-thread replay; on WASI, resume the same stepped operations on the current thread because its standard library cannot spawn threads. Missing host facilities must not skip corpus observations.

**Canonical strings never cross production bindings.** They contain non-JSON test markers. Bindings
use the typed binary protocol; only conformance uses `canonical_of`.

**Changing foreign, async or stepped calls (boundary, native, WASM, `Reader::finish`, owned operations)? Read `crates/boundary/AGENTS.md` first:** it owns how they resume, pause, finish and cancel.

**Background cancellation does not require scheduler yielding.** Each operation checks one stop
state at bounded safe points. Demand pauses remain separate. A message is a stop state only when the
worker services the channel that delivers it.

Run `bun run rust:conform` for a summary and `bun scripts/rust/conform.ts --only <seed>` for full pairs. A binding refusal leaves those rows untested. A panic or unreadable record must fail the run and leave the last comparison intact. Differences alone are diagnostic. Each package picks its own fastest defaults. Compare behavior under equivalent explicit settings. Sampling limits
display only. Feed JavaScript chunks as UTF-16, including lone surrogates; `&str` cannot preserve
them. Rust strings and bytes use byte positions; UTF-16 uses code-unit positions.

**Check a configuration claim at the public entry that consumes it.** INVENTORY counts whole answers on recorded rows. A mismatch can come from another field. A skipped wire name can denote a translated switch, a host control or a missing option. Trace the resolved setting into the crate before reporting a gap. A blank actual answer means the runner emitted no observation for that surface. Check upstream refusal before blaming the serializer.

For whole parse, collect reader attempts in order on the call that produces the answer. Record entry at the read, after eligibility checks, and identify the reader that returned the outcome, including refusals. Keep this trace local to the test call. A candidate rejected before reading has no attempt, and a read that declines is distinct from delivery.

**Classify the setting by its effect before choosing an expected result.** Start from the public default and flip one bit. Disabling a repair of recognized damage must identify the first refused kind and preserve available recovery. An optional reading instead needs evidence for both values. With `LeadingZeroNumber` off, `0123` keeps its digits as text under `InvalidNumber`. With it on, the numeric reading is allowed. With `GuessedStringEnd` off, a doubtful break can stay text. Check schema fits on the typed projection and preserve the original input value.

Include a clean control and earlier damage. For refusals, check kind, source position, path and partial data independently of diagnostics. Check each affected verb and input representation directly, including text and bytes with reports and locations off. Exercise optional reporting separately. Verify reader reach around each call. A counter spanning two verbs still passes when one silently falls back. A default may use a cheaper reader than a refusal. Check the readers eligible for each outcome. A text replay uses UTF-16. Its `parseBare` variant clears reporting and locations for parse only. A byte baseline does not replay every disabled switch.

For streaming, check the growing value, delivery across feed and end, and stopped recovery separately. A prefix replay checks whole input. It cannot prove a view, split or cancellation. Read the actual kind, position, path, damage and completion when the comparison summary omits them. For a retained limit, count the decoded result independently and try the exact bound and one less after a discarded member. Comparing splits alone misses a charge that survives every split.

**Citing a stream result for an implementation?** Verify the profile reaches it, including every option that affects dispatch. If no profile does, test the public call directly. Use `bun scripts/rust/conform.ts --clusters` to group differences by field. Report the changed count and surface. Rank by caller harm, never the number of rows.

## A conformance row differs

Read the full pair with `bun scripts/rust/conform.ts --only <id>`. Derive the answer from source content, effective settings and the caller's job. Compare a stream with the joined input in both languages to isolate chunk handling. Respect provisional views and already delivered data. Neither whole-input parser is an oracle. Trace the decision that loses content, invents a value, misstates completion or ignores a setting and correct that mechanism on every affected path. Keep other readings for the canonical choice across routes. Never force agreement by adding default checks.

## Recovery and the recorded corpus

**Root Core decides recovery.** TypeScript, serde and rivals cannot constrain Rust's types, offsets or defaults. Run equivalent explicit settings where available. Record a missing capability in the package that lacks it. Choose canonical readings after each case reaches its physical limit. A different unit or default alone never fails conformance.

**A difference where one side drops input text or a value the input spelled (TypeScript `[{},"b"]` against Rust `{"b":2}` for `{"a":1}, "b":2}`) is a defect on the side that drops it, in either package, never a recorded difference: read that side's guard and its stated reason (a delivered match cannot be taken back), check whether the case meets it (a `skip` delivers nothing early), and fix it there in the same job.** Why: a TypeScript guard written for delivering selections also covered `skip`, and the loss was first filed as "Rust's answer stands".

## Replacement code and differential tests

**Derive expectations from caller needs.** Compare replacement and existing paths to find differences, then decide each from the input, requested policies and delivery contract. Preserve tests of useful recovery. Change an expectation only when it enforces an incidental reading. Never add validation to force agreement. Promote each correct case through the public entry once it also wins that case on cost. Keep faster call shapes on their winner. Prioritize jobs callers rely on, including unfinished views, over inputs the replacement finds easy.
