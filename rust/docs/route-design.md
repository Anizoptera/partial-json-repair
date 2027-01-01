# Designing and comparing Rust routes

Design each case from the least work its answer requires. Give it its own reader, layout or state machine where faster. Reuse, deduplication and maintenance cost never justify a slower case. All paths must coexist in one binary chosen per call. Measure every affected default before and after, alone and interleaved with other routes, with every public feature enabled as well as in the ordinary build. An isolated feature build can hide interference.

## Caller outcomes

Choose by facts available at the decision point. Settings exclude work up front. Start clean input on its fastest path. When damage changes the answer, use the fastest recovery allowed by those settings. Preserve the work already done and the caller's data. Do not pre-scan to choose a path. If combining two winners slows either case, change where they meet. Never average the loss away.

For each public call, distinguish the requested result, the attempts made and the result delivered. Compare content and types against the source, including unfinished values, before using costs. Equal counts can hide substitutions. Record which reader started, declined and finished outside timing. Charge the real call for every attempt. A branch in source proves neither a repeated read nor the benefit of passing state between engines.

Identify a strategy by its entry and the decisions it can actually make. Include every attempted reader, shared recovery and delivery step. Compare it with alternatives that can make their decisions from information available at that point. Picking a winner after seeing the answer gives an optimistic bound on cost, not a dispatch policy.

- A growing reply exposes each field as it arrives. Resume from the saved state. Held snapshots stay unchanged. Preserve available recovery on stop, cancellation and source failure.
- A finished reply can fill a Rust type or a provider schema. Keep failures at their paths. Never invent absent data. Keep Serde integration optional and compare equivalent clean decoding with serde_json.
- **Every job must be designed for correct, compliant JSON first and for damaged JSON second, selection by path above all (maintainer ruling).** Read what the answer needs and pass over the rest, as `get` does; hand over to recovery where the structure turns out broken. What a caller's settings rule out (a repair, a report, a view) costs that caller nothing.
- A damaged record retains usable content, completion and source positions. Collect the requested damage account without charging ordinary calls for it.
- Offer each meaningful recovery and setting in both packages. Honor the selected behavior on each target, including fallback. A fallback may cost more when a facility is unavailable. It cannot change the promised result.

Keep the parser shareable (`Send + Sync`), streams and operations movable (`Send`) and failures typed. Support cooperative budgets and drop without choosing an executor. Callers can process independent inputs in parallel, and only a call that names a number of threads starts any. Keep unrelated capabilities out of the binary and initialization path. See `rust/docs/pay-only-for-what-was-asked.md`.

## The foundation

**`yy.rs`, our rebuild of yyjson, is the foundation, recovery included (maintainer ruling).** Build each whole-input job there first: parse, `repair` text, typed filling, selection on a read document. It writes each value once into one array in input order, a container's when it closes, so there is no second copy. What is open stands on one stack beside the loop, the first 64 levels in its own frame and deeper ones at the far end of the array's room. Where a read stops, the stack is written into the values as links from each open container to its parent, and recovery, streams and views work from those alone. It is the cheapest reader on most clean input, and the same order lets recovery cut back to any earlier point.

- **Recovery is a separate cold loop entered with the clean loop's own state at the byte it refused**, returning to the clean loop after the repair. Never a branch in the clean loop, never a restart, never another reader. Judge each repair on the original input, because the working copy is unescaped in place.
- A refusal based on missing lookahead is provisional even when it spends the last allowed error. Keep it with the recovery checkpoint until the deciding byte arrives or input ends. Otherwise a chunk boundary can turn a recoverable value into a permanent stop.
- Classify an omitted member when it leaves the document. `Recovery::signs` carries that evidence through pause and rewind. A lone bare name in prose stays ambiguous. A value omitted by a limit still counts as evidence of data. A later key inside the omitted value cannot decide the outer root.
- The first string block belongs to the reader that owns the padded input. Its stop offset must preserve quote and escape boundaries, the UTF-8 check for high bytes and the writer's control-byte rule. A resumed single-quoted string uses its own delimiter. Compare whole calls separately before sharing a scan across these jobs.
- **Another reader keeps a case only by measurement on that case, through the public call.** "No test exists" is never a reason to keep or reject one: write the test. Before calling one of our own designs the best, measure it against the strongest outside library for that job, including ones the bench lacks.
- **An answer is judged against a known original** (a valid document broken on purpose), never against another of our readers.

**What recovery holds, each thing once:**

Whole `repair` needs only text when a single closed container needs local spelling changes and the settings require no other decisions. Use the container checker's existing nesting state and copy untouched ranges into the result only from the first edit. Keep the clean result borrowed. If the checker cannot establish the complete answer, discard provisional edits and let recovery decide from the original source. Stepped calls keep their resumable state.

Mixed spellings can share that output. Use recovery's identifier, literal and number rules. Only commit a token with a known boundary. Ambiguous quotes, missing values and open comments still need recovery. Keep edit decisions off the strict loop because testing them on each clean token adds work even to borrowed results.

Carry the source as `&str` through local edits. Append unchanged text at character boundaries and insert only text. A `String` then preserves UTF-8 without checking the entire result again. Input with lone surrogates still needs the lossless recovery path.

Inside a quoted value, preserve raw line breaks and tabs using the writer's JSON escapes. A backslash followed by a line break is a continuation and contributes no character. The difference decides whether a value loses data.

An unfinished comment can consume the rest of the input. Keep its scanned range with the spelling changes so recovery can reuse it at the same offset and input length. Only a confirmed trailing comment can bound the writer. Keep the original extent for locations and completion.

| Structure | Holds | Built by |
|---|---|---|
| `Val` array and text of `yy::Doc` | the answer, in the form `parse` returns | both loops; the cold loop appends values, and appends decoded text after a copy of the input that it never changes |
| stop state | what was expected, the open container, values written, offsets in the input and in the text, damage read in place | the clean loop, at the byte it refuses |
| original input | the bytes as sent; every guess looks ahead here before a value is written, so only a key left without a value is ever taken back | the caller |
| repair sink | kind, position and path of each repair, refusals, limits; costs nothing unless asked for | the cold loop |

**Whatever leaves a value out (a retained bound, a depth limit, a dropped member) keeps the repairs and refusals met in it.** They tell the caller about the input, not about what was kept; dropping them accepts damage as success.

**What a stream holds.** The same recovery reads it (`yy/roots.rs`, `yy/recover/live.rs`):

| Structure | Holds | Built by |
|---|---|---|
| held text (`stream/held.rs`) | undecided input and the prefix needed for positions | each chunk |
| chunk positions (`parse/source.rs`) | Equal byte feeds from zero need only their spacing and count. Build an index when a boundary breaks the pattern or a release must preserve the covering chunk. Keep runs for regular spans, explicit offsets for variable feeds. The last chunk at a shared offset owns it. | `Chunks` on receipt, before a feed can split a character |
| outline | bracket depth, open quote: only *when* a value may have ended | each byte once |
| `Roots`, open at the end | the same state whole input uses; it answers "wait" where a decision rests on text still to come | whole-input recovery |
| growing value (`yy/recover/grow.rs`) | the document of undamaged text still arriving, which a view borrows | the clean loop, going on where the text stopped |

**Search is chosen per shape** (`query.rs` `for_each_match`, each choice beside its dispatch): `..key` jumps from label to label (`yy/search.rs`), a fixed path skips to its value (`get.rs`), every other shape walks a parsed document (`yy_fan.rs`). A bitmap engine copied from rsonpath answered no measured call and lost up to 4x where it was forced, so NEVER add one back without a row it wins.

## Choosing a representation

**Public API types and structures never shape or delay floor work (maintainer ruling): until every case reaches its physical floor, the contract is FUNCTIONALITY (the answers, options and recovery callers get), never the current public types (`AzaJsonDocument`, `AzaJson` views, `AzaJsonMatch`, outcome wrappers) or their data shapes; a route may deliver through whatever type its floor design needs, and the public API is redesigned once the floors are reached.** THE TELL: your design keeps a slower structure, adds a conversion, or defers a build because a public type "needs" our stored form or a field. Why: keeping the current types forces every fast route through the store and wrappers they were built on. **Our names, types, shapes and data structures, the current meaning of our flags and options, and a copied rival's conventions carry NO weight anywhere (maintainer ruling, repeated many times; THE TELL: "what flag X means" or "how the port behaves" as the reason for an answer): only the physical limit of efficiency while delivering the caller's value counts; the public API is shaped LAST, from whatever design reaches that limit.** THE TELLS, each a violation: your route returns its result inside an `Aza*` type it did not need (`AzaJsonSuccess`, `AzaJsonMatch`, `AzaJsonDocument`, a `Vec` of matches, a completion record) while the rival hands back its own value; you resize, box or slim one of our types so our wrapper costs less (fa29f73c boxed a span to shrink our match, and the box cost a malloc per match); you keep an older reader of ours first because it beat the rival's code wrapped in our types (a62ae01e); the fast path's own value is converted to fit the type a fallback of ours returns (hand each back as itself, e.g. one enum whose fast arm IS the rival's value). The fix is always the rival's or the floor design's own output handed to the caller, our functionality moved onto it.

**Writing a diagnosis, critique, design report or plan line about structure (how many readers, formats, layers or hand-overs)? Read `rust/docs/planning.md#a-count-of-parts-is-never-a-finding` first.**

The stream reader finds the complete UTF-8 prefix once per advance. Both an open string and the general reader consume that same slice. A short escape path can decline a long chunk, so letting each path validate it repeats work. Keep split bytes for the next feed and return invalid bytes to recovery.

For a view after each chunk, keep the decoded prefix once in the shown document. The reader that recognizes an open string owns its continuation. Extend the view only while new text preserves that reading. Keep the original spelling available for recovery. A preview alone cannot settle a quote, release a fragment or commit a refusal.

Quoted keys need continuation state only while open. A closed value still needs it until the next delimiter rules out more text. Keep cleaning, escape handling and key policy on the same path for short and long feeds.

When a view waits on a token, `Growing` owns the reason and the checked end. Inspect only new bytes and a possible split delimiter. Mark whether all input is in the document or more arrived in the stream buffer. Share the document while waiting. Read pending text from the buffer only when asked. Resume from the last copied byte when the boundary arrives.

An open container is the last child of its parent. All visible open containers therefore end at the same document boundary. Store a size only when a container closes. Derive the open end at lookup, keeping an explicit earlier boundary when settings hide a member. The bulk reader resumes inside the innermost open container. It must leave the links above it untouched until a closer reaches it.

For growing text, double the payload budget. Keep one short token of spare room and any mandatory reader padding separate. Doubling spare room magnifies the accident of the first feed size. Reserve once at the write, since a second capacity check charges even the smallest tokens. The original spelling must survive a failed read and later calls must get their correct positions.

When a growing value ends exactly at the input boundary, only another feed can need the next line and column. Use the existing read cursor to postpone compaction until that feed, before adding bytes. Release immediately if waiting would retain extra capacity, affect accounting or change a limit.

Start with bytes read, nodes written and state retained for each whole, damaged, selected, stopped or streamed call. Include recovery and typed outcomes in that design. Merge paths only when every affected case measures at least as fast and lean. A whole call implemented as feed plus end must meet the same bar. Compare every split to find differences. Judge them by caller value and preserve the answer across fallbacks inside a route.

**Replacing existing code, choosing what a replacement serves next, or writing a meter, oracle or differential test between two routes? Read `rust/docs/conformance.md#replacement-code-and-differential-tests` first:** the expected side is the answer derived from the caller job, NEVER the route being replaced, and a difference between routes is never fixed by a check added to the faster one.

**Judging a recorded-corpus difference, a TypeScript answer against a Rust one, or whether another implementation's limit (TypeScript's host, serde, a rival) binds Rust? Read `rust/docs/conformance.md#recovery-and-the-recorded-corpus` first.**
`src/AGENTS.md` owns design invariants, `docs/API.md` the contract, and `HLD.md` the guarantees.
**Cite the evidence for the claim.** Reproduce the public call under its effective options and feature build before saying a defect reaches callers. Derive the expected result from the source and caller contract. A code branch shows possibility, a fixture shows an input and a run shows what happened. Cite the predicate or reach observation for dispatch and the matching run, base and control for costs. State the unmeasured cases. Follow `docs/RELEASE.md` for release claims and changelog scope.

An excerpt grows for the selected value. End a speculative copy at a token boundary inside its budget. Only a token the reader actually reaches may require looking farther. A large unselected sibling must never set the allocation size for a tiny match.

For damaged matches, search owns the input range and recovery owns the decision. A quoted value can end at a record break only when recovery confirms the following object and what follows it. Validate text through that evidence, then resume at the recovered end. If the boundary is uncertain, share the remaining text across matches. Preserve whole-input checks when settings require them.

**Before proposing, ranking or rejecting a mechanism**, search `rust/docs/rejected-designs.md` and read `rust/docs/planning.md#plan-claims-levers-and-rejections`. Check the crate, measured alternatives and floors under all names the mechanism uses. Verify any claimed cause on its own case. Keep reasons with the code and cost bounds in `rust/bench/floors.ts`. Use a live count to rank speed work only within the selected job. Never tune a reader the design removes.
**Before a speed edit**, require a judged row with each viable rival for the affected job. Test route reach over dumped cases, use direct public calls for values and replay for breadth. Profile the actual row with `lines.ts` before changing code or explaining a missed gain. Isolate the operation on a focused input (floats for digit work, strings for decoding) and iterate with targeted `insn.ts` rows. A mixed document cannot isolate that cost.

**Before building for a rival-led gap**, check the research for that row against both implementations. Require the rival mechanism and measured split on both sides for that row. Resolve missing evidence only where it changes this design. Unrelated gaps never preempt the current request or a wrong outcome.
**Before designing or building for a rival lead, copying code, choosing Cargo features, changing predicates or promoting a route, read `rust/docs/rival-copies.md` whole.** Open the exact job in `rust/bench/src/jobs.rs` and the rival source. Give both sides equal parts first (`rust/docs/techniques.md`). If the rival still leads, start with its entire pipeline on its own structures. Group cases sharing the missing code. Split by job if one pays for another. Measure the public verb, direct copy and best rival, including delivery.

**Preserve every recovery, option and useful value when replacing a path.** Design each excluded case into the winning structure, including disabled repairs. Derive tests from caller jobs. Never rewrite a test to hide a lost capability. An alternative reading can stand only if it preserves content and honors the caller's settings. Retire a path only after the replacement serves and wins every case that depends on it. Keep distinct case winners together.
**NO internal conversion, anywhere (maintainer ruling): no route, feature or row may turn one internal form into another (a tree into a view type, text into a number on read, one node format into another, a path into a copied path, one string encoding into another between our own steps). A conversion exists only at the edge with something external: a third-party type the caller asks for, or input and output in a foreign format. Found an internal conversion on any route? Its fix is a design that removes it from first principles (the producer writes the form the consumer reads), never a cheaper conversion.** **Writing code that converts between a copied rival's tree and our structures (a BRIDGE: a view built per node, a fallback rerunning our reader after the copy refuses, a per-hit copy into our types, a number converted from source text on read)? STOP and read `rust/docs/rival-copies.md#bridges` first: speeding, sizing, caching or extending a bridge is FORBIDDEN (maintainer ruling).**
Within speed work, close rival leads before tuning winning rows. Use the winning structure for the job. Never tune code being replaced or fit a faster pipeline to slower structures. Before editing a row we lead read `rust/docs/speed-targets.md#rows-we-already-lead` for the switch-off, floor and redesign thresholds.

**A rival's lead needs `unsafe`, another layout or a convention changed? Read `rust/docs/unsafe-and-targets.md` first: nothing here forbids an approach a rival's lead requires.**
**Before relying on a prototype or floor design**, read `rust/docs/planning.md` for the measurement and replacement criteria. A prototype can omit delivery work that determines the public cost.
**A floor is the minimal information the OUTPUT depends on, with every other step lazy (done only where the output reads it: on a hit, in a root that yields an item); a prototype of the current design, however fast, is an upper bound. Before writing or citing a floor, follow `bench/floors.ts` "HOW A FLOOR IS DERIVED".** **A floor is NEVER one number: it is the sum of the job's steps end to end (classify bytes, write each output node, each feed's fixed cost, and every job-specific step such as schema resolution, a match test or a repair), each a unit cost times the case's measured count, so a reader can see which work it priced. A floor missing a step the job does is too low, and every row then chases a target no design can reach.** Why: the schema view's single 40/B priced rendering but not resolving each node's schema, and 135 rows had no floor at all, so work was chosen blind. `insn.ts` fails on a row without a floor and on a floor key no row reads. Why: eager steps (classify every class, validate every root, build every node) look physical because every rival does them, so a floor measured from them caps the design at the rivals' shape.
**Studying a rival, writing or citing a floor, or aiming a speed design at any figure (a rival, the plain parse, another of our rows)? Read `rust/docs/speed-targets.md` whole FIRST:** it owns why the physical limit, never a rival, is the target; why the cheapest rival doing the EXACT job is the starting point of the design; when a rival study is VOID (it must explain the gap by measurement); and why a prototype lead proves no single cause.

**Writing or changing a writer (`to_string*`, `to_vec*`, `repair`, any route emitting JSON text), choosing a strict or lenient default for reading or the in-memory form, or changing what a route RETURNS or checks for precision, verification, conformance or strictness? Read `rust/docs/core-constraints.md#writers-and-strictness` whole first:** writers emit strict JSON only, reading defaults are the fastest leanest answer, and a stricter answer that costs any clean-row instructions is an option.
**Explaining a rival's lead by our features (recovery, options, reports), choosing a default or building a speed preset? Read `rust/docs/speed-targets.md#features-never-excuse-a-lead` first.** Compare one setting at a time. A preset can change both recovery and stopping.
