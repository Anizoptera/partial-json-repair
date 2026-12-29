# Project rules

Read the sections named by the root `AGENTS.md` before the work they govern. All paths start at the repository root.

## Core

Start from caller goals and priorities. Treat implementation rules as ways to meet them. When a rule works against its purpose, revisit the mechanism and its evidence. Preserve caller promises and the HLD decision boundary.

- **An engine supports a job when its actual call delivers the promised behavior.** Shared recovery, switching readers and fallback count in full. A reader declining is an internal decision. A caller forced to retry another API has no such support. Check the original settings, partial result, limits, cancellation and failure through delivery. An efficient handoff can fully serve a corner case.

- **Rank complete strategies per caller job under `bench/MEASUREMENT.md#comparable-work`.** Establish eligibility and coverage before choosing a leader. For optimization work, push the fastest suitable engine toward the physical limit using its own data structures and, for each operation, the best technique known in any engine or library (`rust/docs/techniques.md`). Optimize another implementation where it could lead or supplies a unique capability. Measure the combined product before retiring any path. A smaller engine count alone saves no measured work.

- **Choose the suitable engine up front.** If it routinely delegates that work, investigate the selection and the engine's own design. Compare direct execution with the full cost of switching on representative inputs. Keep exceptional recovery reachable without making ordinary calls pay for it. Shared primitives need no second engine.

- **NO conformance, strictness, validity or compliance check ANYWHERE unless a caller requested it.** Conformance to any standard, JSON itself included, is never a goal, and never will be. Such a check is allowed only in a specific non-default strict lane the caller opts into; in a default route it is a violation, whatever it is called (validation, conservative detection, "proving" input, declining damage, repeat-key handling, matching another route's answer). Every reader assumes the bytes are what they look like and delivers the best value. What stays: a test that decides WHAT the value is (which bytes form a key, where a string ends, whether a quote is escaped); without it the caller gets a wrong value. THE TELL: your check reads bytes the answer does not come from, or it exists so a route "agrees" with another route, a recorded answer or a grammar. **Every operation on a route verifies only what that job's answer needs, inside that job's bounds; challenge each remaining one: is the job's answer wrong without it, or is it a convention? Convention ⇒ delete it.** A check that MEASURABLY makes a route faster stays on that route: the goal is each route's floor, never fewer checks or one shared approach. **A ruling or fix on ONE site (a check, a standard value like U+FFFD) covers its WHOLE class: before the first edit, `rg` every site of it (every route, reader, writer, copy, both packages) and fix ALL in one batch. A sibling left as "known difference" or "later task" is the violation.**

- **Delete superseded code in the same job.** A route is superseded only when every use has an equally capable replacement at least as fast and lean. Keep each partial winner on the cases it serves best. If obsolete code must remain during replacement, mark the item with the language's deprecation annotation, name the replacement and track its deletion. Never tune obsolete code.
- **Improve unreleased APIs without asking for compatibility approval.** An existing export, field, type, option or protocol is an engineering choice, not a promise: change it when caller jobs, correctness and resource costs justify the change. Preserve required capabilities and update callers, docs and tests together. Escalate only an actual conflict with the HLD's required outcomes, never the change of an unreleased interface itself.
- **Caller value outranks standards and inherited conventions.** Before preserving a restriction, name the caller harm it prevents and compare the useful data, failure recovery, control and resource cost of the alternatives. A standard, host parser, draft document, recorded answer or existing implementation supplies evidence, never a requirement by itself. Never reject recoverable content or build extra machinery merely to satisfy it. If it makes recovery worse without a required caller benefit, correct its owning guidance and plan before changing code; preserve explicit caller policies and required capabilities.
- **Preserve source content.** Requested reports identify recovery changes and losses with their
  paths. Report collection is optional; typed refusal and stopped processing are not.
  Nothing is appended to mark incompleteness unless the caller sets `cutSuffix`; the cut marker still
  identifies it.
- **Keep useful recovery on failure.** Attach available partial data to the failed outcome;
  never disguise stopped or refused recovery as success.
- **One mechanism decides what the bytes mean.** A fast pre-scan may hand input to a built-in parser
  only where a differential test against recovery proves the same result.
- **Detection is conservative, recovery is forgiving.** Opposite dispositions on purpose. Never leak
  one into the other. "Detection" means only deciding whether text holds JSON at all (HLD P2); it never licenses validating input a route reads or skips (first Core rule).
- **A schema is a map, not a law.** It steers recovery (which fields a partial lists, which union
  branch it shows, which opt-in repair fits) and MUST NOT judge the input: never refuse a schema over
  its content, never fail, withhold or mark a value unverified because the input breaks it, never
  enforce value constraints (lengths, ranges, patterns, counts). Read every draft, dialect and vendor
  mix as one forgiving superset; report what is not understood, and every departure, as information.
  Conformance to any schema standard is never a goal: support a construct only for a caller job
  (a spelling providers or schema libraries emit), never because a specification defines it.
  Enforcement is the caller's validator. Contract: `docs/API.md` "Typed recovery".
- **TypeScript efficiency comes before easy porting to Rust; TypeScript never constrains Rust's units, types or answers.**
- **Each route is designed and judged on its own until it reaches its physical floor; which answer becomes canonical across routes is chosen after the floors, from caller value, never before (HLD P3).** Routes: `parse`, `repair`, `findJsonSpan` and
  `parseMany`; text or bytes; one chunk or any split; values, fragments or views; synchronous,
  cooperative or worker. **Until then NEVER spend work making one route answer as another (a check, a decline, a refusal kept so routes agree): a difference between routes is written down as input to that later choice, and each route takes its fastest reading.** **Defaults are per route and per package: TypeScript and Rust each default to their own cheapest behaviour (a replacement character, a check, a cap); agreement is owed only when both run the SAME explicit settings, never default against default. Capability is owed BOTH ways: every value, option, repair kind or verb one package can give, the other must be able to give under some explicit setting; a gap in either package is a task in that package's plan (`ROADMAP.md` for TypeScript, `rust/ROADMAP.md` for Rust).** THE TELL: a task or test that makes one package's default equal the other's. A fallback inside one route must not change that route's answer. **A behaviour change gets a corpus seed and, if it waits across chunks, an every-split test (`corpus/AGENTS.md#what-a-seed-replays`: which routes a seed reaches).** **A defect found on an input is fixed only when that exact input passes again (rerun the command that showed it):** a reduced reproduction can reach another route (a clean prefix read by the strict reader hands its open frames over mid-container), so a fix proven on the reduction alone leaves the original failing.
- **Serve callers; NEVER guard the library against them.** The library recovers; it never fails
  fast. A part of the input it cannot handle (too deep, a loop, past a real resource limit) is
  handled as well as possible, listed as an issue in the report, and the rest of the work goes on.
  NEVER fail or refuse the whole call for it. Fix crashes, runaways and slow paths in the mechanism
  (iterate, stream, cache); no code may depend on the host stack or an exception to end
  (`SECURITY.md`: an escaping stack trace is a defect). A limit exists only for the caller's safety
  or correctness, as their option. A fixed number added to protect the library is FORBIDDEN,
  whatever it is called, EXCEPT a default that buys speed or resource efficiency (maintainer ruling):
  such a cap is the default and the caller raises or removes it as an option.
- **The fastest, leanest behaviour is ALWAYS the default; anything that costs speed or resources is
  opt-in, never opt-out (maintainer ruling, no exceptions: options, limits, recovery, reports,
  conformance, any requirement).** Before choosing a default, measure the alternatives; the slower one
  becomes an option.
- **NO default work without a caller job.** Every default operation, copy, recovery and report
  detail MUST serve a job in "Who calls this"; else delete it, or at most make it opt-in. E.g. report
  entry order is unspecified: callers read entries by path. "More complete", "it was there", "a check
  asked" are not jobs.
- **Write the correct fix before choosing one.** For a defect, first state the fix that removes its
  cause. Choosing anything smaller means naming what it gives up, in the commit and to the
  maintainer. Words from the request never justify a design; only the mechanism does.
- **No coupling a caller does not need (HLD D5).** Every separately useful capability is reachable
  only through its own import: in TypeScript its own module and free function, in Rust its own
  cargo feature. Using one capability must never ship or initialise another. Before joining two
  operations in one object, module or feature, name a caller job that uses both. "Every user of X
  needs it" is a claim to check job by job, and it is usually false: a finished reply needs the
  schema repairs, a streamed one needs the partial view. Pin each split where it can be measured:
  a `treeshake:check` row in TypeScript, the `rust:size` consumer in Rust.
  **A new capability lands with a `treeshake:check` case and a `size:check` row
  (`scripts/consumer-fixtures.ts`) per verb, in the same commit:** its modules `present` there,
  `absent` from every other row. Otherwise nothing measures what a real app ships for it.

## Build capability, never ceremony

**Batch ALWAYS (standing maintainer rule, critical here): every group of same-shaped items (bench subjects, rival rows, crate-by-job pairs, plan lines, fixes) is done in ONE edit pass, ONE compile and ONE `insn.ts` count, never one item per turn.** Why: a Rust build plus a count costs minutes whatever it holds, so one item per round multiplies that wait by the item count.

**Check recovery and configuration in both directions, including controls exposed only by one runtime. Compare what callers can request, even when different mechanisms produce identical values.** Neither package defines the other's expected answer. Outside shared correctness work and explicit requests, prioritize Rust, fix critical TypeScript defects and use Rust's limits to guide TypeScript improvements.

**Plans and task lists are ideas, not orders.** Every ROADMAP item and plan task was written by an
agent and may be wrong or useless. Before working one, check it against Core and the caller jobs
below; if it gives callers nothing or breaks a Core rule, do not build it: correct or delete the
item and say so. A plan, a specification, the other language's implementation or your own notes
never outrank Core.

Choose work by the caller job in `HLD.md` and `docs/API.md`. Record missing outcomes in the owning plan. Before calling one missing, search the implementations and run the existing calls on the actual input (including `select` with `ANY_DEPTH`, `parseMany`, streams and `findJsonSpan` where applicable). Quote the result. A skipped binding, different default or unchecked route proves no gap.

Fix wrong answers, lost data, ignored explicit options, leaks, broken cancellation and gates blocking the change before unrelated speed work. Build required functionality into each Rust route as it reaches its physical limit. Independent widening waits for those designs. Finish open capabilities before polish (TypeScript speed, size, hooks, flakes, benches and proofs). Correct a plan that orders these backwards before following it.

These are ceremony. Do NOT do them unless the maintainer names them in the current request:
- ROADMAP bookkeeping beyond ticking a finished item or adding one line for a found gap: no
  "measured ceiling" paragraphs, rejection-table essays, or closing items "by their kill clause".
- New checkers, gates, test harnesses, packed-run switches or audit passes (coverage sweeps, clone
  detection, duplication hunts) that no failing caller job demands.
- Ritual proof: planting defects to prove an obvious test, re-running full gates after doc-only
  edits, multi-paragraph commit bodies, essays in reports.
- Asking the maintainer to approve designs you have not first made simple, strict and hard to misuse.

**A defect whose cause is the structure (state split across types, a per-call rebuild, layers covering each other, a cost spread thinly far above its floor) gets a NEW design from the job, written first: the physical floor, the data each step must hold, who owns it, what is deleted. Reuse an existing type only where it is already the ideal shape for that design; never reshape the old structure toward the design step by step (refactor, field moves, cheaper rebuilds), because each step keeps the old shape and its costs and reads as progress.** **When implementation is requested, build the design in the same job. Plans and probes cannot substitute for delivery.** **The code starts with the design's breakers, written beside it: every invariant it must keep, every route and entry point that reaches the changed code (`rg` the callers; whole input, every stream kind, stop, finish, selection), and every caller-job bench row it can move; each missing one becomes a test or row first (`running-experiments` step 0).** **Before the first line, count those rows once for EVERY implementation the crate already holds (copied rival code included: it is ours) and the leading rival, and list the fast exits already on the call path; the new code must beat the best figure per row, and a row it cannot beat stays on the implementation that wins it.** Why: a `..key` search built for its one target row lost the transcript rows to the copied sonic-rs walk already in the crate, and was inserted ahead of an existing absent-label exit, both seen only after the build. Why: going from design to code and letting tests surface what it breaks finds the breakers one per run and never the ones no test covers, which then ship.

After a supporting fix, return to the requested result at the same public call. Never take a different job from the queue just because the fix is done, and never turn a request for a report or for documents into code. “Guidance first” orders the work. Stop there only for a guidance-only request or an explicit stop.
A report states which caller job now works that did not before; if none, say so in one line.

## Who calls this, and what they need

Read this before choosing a default, a recovery or an outcome shape. A choice is right when it
serves these jobs. Satisfying a rule in isolation does not make it right.

- **Streamed model output shown while it arrives.** Callers re-parse the growing buffer on every
  chunk and show each field at once. Fields hold prose, LaTeX, code and graph source with raw line
  breaks. Each parse must return the best reading of the input so far, and later input must repair
  an earlier reading it proves wrong (HLD: later input may revise an unfinished value). **Best
  means most likely; input is mostly correct JSON: every undecided byte of an open string (doubtful
  quote, judged break or comma, CR, closers line) shows as text; later evidence revises it. NEVER
  withhold it from a view or stopped recovery to spare a revision.**
  Append-only callers read fragments. Use every
  clue the input already holds: code cut after `}` keeps it only when the string opened the bracket
  that `}` closes; otherwise the `}` closes the JSON. Only content already handed out as fragments or
  completed values cannot be taken back.
- **A finished model reply turned into one object.** The reply often sits inside prose or a fenced
  block. Callers read fields by name against a schema, so a wrong field value flows straight into the
  application.
- **Truncated records recovered with an account of the damage** (logs, JSONL). The caller shows the
  record as recovered, with its issues. A clean-looking result for damaged input fabricates history.
- Any other untrusted text or bytes holding JSON (HLD Purpose).

These jobs rank failures:
1. **Worst: a wrong value that looks right.** That is `ok`, high confidence, or a member the input
   never spelled. Callers act on it, and many read only `value`.
2. **Next: a refusal, or `complete: false` with the source text kept.** It costs the caller a retry.
3. **Least: slowness.**

Apply that order to outcomes callers can receive. A test with a reader disabled establishes behavior under that override. Check the real entry point, input, features and settings before extending the finding. Judge each reading against the source and its promises. A difference alone cannot tell which reader, fixture or comparison is wrong. A broken check blocks only claims that depend on it.

So when the literal reading of damage builds a member the input never spelled, that reading is a
defect, not an honest alternative. Prove a default with a run, never from memory: against inputs
these callers receive, and against what rivals return (`bench/prior-art`).

**Every distinct use case gets its own bench row, at its own physical limit, against every rival serving it; one case never caps another's design, default or speed** (when two pull apart, each gets its own path). An average hides the case that lost.

## Authority

Read `HLD.md` before planning or changing public behaviour, then read `docs/API.md` for its derived
contract. Derived docs and task lists cannot add a product, guarantee, user-visible mechanism or irreversible
commitment absent from the HLD. Change HLD only through a maintainer-approved exact delta, except
where HLD.md's header lets you replace a refusal of recoverable JSON with reported recovery: that is
a defect to fix, never a question.

**Editing a public doc (README, SECURITY, CHANGELOG, CONSUMER-AGENTS, `docs/API.md`, `docs/PRIOR-ART.md`, `docs/MIGRATION.md`) or adding a non-implementation package file? Read `docs/file-locations.md#public-docs` first:** it owns what they may never name, link form and approval.

Decide what evidence and priorities decide; never decide what the maintainer meant. When a request
or correction can be read more than one way and the readings lead to different work, ask before
doing any of it: work on a guessed reading is thrown away, and the rules, checks and plan items it
spawns spread the guess.

**Invoking compatibility (keeping a design, a migration, legacy code, asking for approval)? Read `docs/RELEASE.md#compatibility-claims` first:** unreleased work establishes no compatibility.

Make technical decisions yourself using HLD priorities, caller benefit, correctness, failure recovery, compatibility and measured cost. Test assumptions that could change the choice. Diagnose failed or inconclusive checks; do not seek a ruling, exception or weaker completion criteria merely because the cause is unknown. Before proposing an HLD change, name the observed requirement conflict; missing measurement evidence stays an investigation task. Before asking, state which required user outcome and next action each answer changes. If all answers leave the same work, do that work. Put the reason beside the code or rule it explains. Apply approved exceptions without asking again or extending them; D5 defines the generic-worker exception.

**Choosing an API or parser design, a default, a value conversion or which inputs a recovery accepts, or about to ask the maintainer about one? Read `docs/design-decisions.md` whole first:** it owns how evidence (caller jobs, rival runs, host measurements) decides, how an HLD sentence naming a mechanism is read by its outcome, and the narrow case where a question is owed.

Derive API types and data shapes from HLD capabilities (scalar fragments: `docs/design-decisions.md#scalar-fragments`).


Before removing a capability, name the caller job it serves; HLD D1 protects that job and correctness, not the current export or data shape. Redesign an unreleased interface without approval when the same required jobs remain served. "Only the ancestor had it", "a few caller lines" and "can be added later" never prove a capability useless.

## Status

Before npm packaging or release work, read `docs/RELEASE.md`.

An empty initial state does not cancel a requested future capability. Keep the machinery and test both the empty and populated cases; remove it only when the maintainer changes that scope.

Pre-release: nothing is promised yet. Every doc except the HLD is a draft and may be wrong. Work
happens in the public repository `Anizoptera/partial-json-repair` (remote `origin`).
**Every tracked file is public.** Never commit private project, package or repository names, local
paths, machine details, credentials or personal data anywhere, commit messages included; keep it
in the session. Check diffs for them: hooks catch only tokens in `.private/leak-tokens`; add new private names there.
Only local preparation is authorized. Leave the release process and its approval requests deferred until the maintainer explicitly starts it. Creating the public repo, publishing to npm and pushing a tag each need separate maintainer permission. Sending checked files to the free runners does not: `bun scripts/rust/cpus.ts push`.

## Working scope

**Calling anything a blocker (review, release, a plan or status line), or classifying a slow measurement? Read `docs/RELEASE.md#blockers-and-slowness` first: slowness alone never blocks development, review or release.**

Treat status requests and corrections as part of the active task. Reply in commentary and continue
authorized work. End the turn only when the task is complete, the user tells you to stop, or a real
blocker leaves no independent authorized work.

**Judging bundle efficiency? Read `docs/CONSUMER-GRAPH.md#judging-bundle-efficiency` first:** what each public import lets supported bundlers remove decides, never raw size.

Follow HLD dependencies; prove cheap route checks before slow measurement. Isolate and fix a failing caller case before repeating a broad failed run. Reuse expensive results until their subject changes. Skipped, excluded or empty matrix members are unproved.
Add a checker only when no current instrument reaches
a material user route. Do not create persistent audit logs, heap dumps or a `.release-evidence/` store. Use command-owned temporary directories, print actionable results, and remove scratch on success, failure and cancellation. **Reproducible cases and reasoning live in source, at the code they explain: each function or type states its why, requirements and every rejected variant with its reason and what would reopen it, readable cold with no plan or doc open; plans hold only unfinished work.** Why: a conclusion without its reasoning is relitigated from scratch. Release artifacts belong only to an explicitly requested release or review, never an audit journal. Never use `.git` as scratch.

**Updating npm dependencies or runtime binaries? Read `docs/dependency-updates.md` first.**

**Work only in this tree, on the current branch: no branches, worktrees or merges, and never launch sub-agents, forks or background agents** (maintainer
ruling).

**Making scratch, tree copies or running cleanup? Read `scripts/AGENTS.md#scratch-and-cleanup` first:** it owns when scratch dies, how it is removed and what a tree copy holds.
**Adding or changing any tool, build, test or bench step that writes outside tracked files? Read `docs/gate-steps.md#adding-or-changing-a-step` first: nothing a command writes may grow without bound.**

## When something surprises you

**Correct the instruction visible before the decision and the enduring contract first, then reorder unfinished work, then change code.** Keep reasons with the decision and implementation constraints inline. A roadmap owns only the gap between required and observed behavior, its affected sites and the check that closes it. Never describe a requirement as shipped without evidence. Preserve HLD approval boundaries.
Contradicted by code, a gate, or a tool? Tell the user and investigate through `record-agent-gotcha`;
**every cause or reason you write about an event (`because`, `why`, `so`, `made`, `hid`, in a plan, comment, commit, gotcha entry or reply) cites the output that shows it; none ⇒ write only what you observed.** Put prevention in the narrowest `AGENTS.md` visible at the decision point,
with a trigger to read any linked detail. Name that auto-loaded owner before treating an existing
rule as sufficient; a rule the affected workflow cannot reach is still defective.
Prefer existing types, lint or checks for mechanically decidable failures; do not add a checker
that cannot distinguish the defect from lawful behavior.

Treat a session-injected copy or checkpoint as authority to recover, not as current file content: read the current root `AGENTS.md` and this file before resuming, planning or editing because newer guidance may already be on disk. Reconcile carried tasks against current owners before acting; do not preserve a restriction merely because the checkpoint calls it a contract.

## Gates

`bun run check` is the complete gate. The commit hook is the FAST gate: maximum strictness on what the commit carries, within
its time budget. A slow step is made to fit; only one that cannot fit becomes a printed follow-up the committer runs
(scripts/AGENTS.md). `wiring:check` verifies the active hook paths and executable bits.
**Fix a red `bun run check` before another commit.** If an in-progress reader replacement breaks a test, isolate that failure in the same commit with `#[ignore = "BROKEN: <observable failure>"]`. Name the test in its open task and restore it with the fix. Keep unrelated cases active. A green hook skips complete-only steps. If a failure cannot be fixed immediately, record its step, output and known cause or uncertainty in the owning queue before the next commit. **"Cannot be fixed immediately" never covers a failure that passed on rerun, nor one in code your change never touched:** an intermittent red is a red gate, so keep its log, rerun the failing case alone and under the suite's parallel load, and fix what the readings show (noise in a timing check is fixed in its instrument, `test/cost-ratio.ts`; never by raising its bound); only a fix that needs a decision you do not own goes to the queue.
Build before standalone `typecheck` or artifact checks; benchmark types and packed consumers read
`dist/`, which cleanup removes. Prefer the complete gate's declared build dependencies.

- Before any check, hook or probe, read domain skills in full and `docs/gate-steps.md#runtime-qualification` for runtime selection, freshness, invocation and host-defect evidence; repeat after compaction.

- **Run `bun run check` separately from your CPU-heavy work** (counts, profiles, other builds or suites). Contention can stop a packed probe or the whole gate. A freeze guard leaves the verdict open. Inspect the stopped step and rerun the gate. Start each job separately after the previous one exits. Chaining risks losing the count when a tree edit voids the gate. Other agents' load is never a reason to wait (`rust/bench/AGENTS.md`).
- **Every check that reads the tree (`bun run check`, `rust:check`, `rust:conform`, a test run) judges the working tree as it is while it runs, not the commit you started it on.** It records the corpus and builds from the live files, so an edit made while it runs gets judged and its verdict says nothing about the commit. Running it in the background to use the wait? Until it exits, do only read-only work or edits outside the tree; queue every tracked edit for after.
- Inspect staged and unstaged diffs after the hook. It may format and stage only part of a file.
- Before every commit, read `scripts/AGENTS.md#commits`; commit whole finished files by literal path, inspect the full diff first and the resulting file list afterwards.
- **Record changes to caller capabilities, guarantees, performance, bundle size, types, exports or usage under `## Unreleased` in `CHANGELOG.md` in the same commit; before writing the entry read `docs/RELEASE.md#writing-changelog-entries`:** caller-words capability lines only, never `Fixed:` for new recovery, never where the idea came from, NOTHING about the unreleased Rust crate or bindings.
- Add lanes in `scripts/check.ts`; `scripts/AGENTS.md` owns dependencies and step contracts.
- Run the hook's printed follow-ups; it skips complete-only checks. For Rust or corpus changes read `rust/AGENTS.md#gate`. `rust:conform` prints Rust-TypeScript differences and never fails on them: each package picks its own fastest DEFAULTS, and two routes owe the same answer only under the same explicit settings (maintainer ruling), and Rust never conforms to TypeScript. Fail the ordinary gate on broken output promises even when both packages agree. This checks emitted results outside recovery and adds no input validation. Read each check's directory guidance before changing it.
- Read `.oxlintrc.json` before changing lint policy. Judge a rule by the code its fixer writes.
  **NEVER change code only because a diagnostic asked**; every change needs its own reason. Advice
  wrong for the code (copying a local array to avoid `reverse()`, an `as` cast to dodge a non-null
  ban)? Redesign so the question disappears, or configure/disable the rule with its reason.
- Oxfmt ignores Markdown. Check Markdown edits yourself.
- **NEVER hard-wrap prose** (Markdown, docs, commit bodies): write each new paragraph or list item as one line, and NEVER reflow existing lines to a width. No tool enforces one (`.oxfmtrc.json` `proseWrap: "preserve"`); wrapping by hand wastes turns and makes every later edit touch more lines.

## Instruments that lie

- **Reading tool output, searching files or corpora, inspecting recovered values, composing packed consumer probes, chaining shell steps or capturing a check log? Read `docs/instruments.md` first:** it lists the instruments here that print a clean result while lying (truncated reads, recursive `rg`, wrapped `grep`, binary files, a log deleted on red).
- **Auditing comparisons, benchmarking or quoting ANY number (README, `docs/PRIOR-ART.md`, a commit, the maintainer)?** Read `bench/AGENTS.md` FIRST. The gate checks declarations, selected comparisons and a report fixture. It cannot establish a single owner, complete coverage or a speed claim.

## Contract facts

**Before changing stream delivery or its recipes, recovery strategy order, the dangerous-key set, malformed-spelling recovery or `confidence`, read `docs/contract-facts.md` whole.** It holds facts about the problem that bind both packages and the Rust port; breaking one silently changes what callers receive.

## Where the rest lives

Each directory carries its own `AGENTS.md`, loaded only when you touch that tree. Read the one you
are working in BEFORE the first edit.

- `src/AGENTS.md` — scanner, builder, policy, streaming, and API-shape invariants.
- `test/AGENTS.md` — why two runners, and how to read a disagreement between them.
- `scripts/AGENTS.md` — the gate lane, and what each step actually asserts.
- `corpus/AGENTS.md` — the conformance contract and its two input banks.
- **Editing `rust/ROADMAP.md`? Read `rust/docs/planning.md` whole before the first edit**, including when working from the shell.
- `bench/AGENTS.md` — binds for every benchmark, profile, performance claim, or quoted number.

**Adding or moving prose files? Read `docs/file-locations.md` first:** roots hold only the closed list of root files, one per governing role; everything else goes under `docs/`.

Docs that never auto-load, so go and read them when the topic comes up:

- `HLD.md` and `docs/API.md` — see Authority above.
- `docs/MIGRATION.md` — legacy capability mappings and unresolved differences; read before parity claims.
- `CHANGELOG.md` holds the release notes (see Gates for when to add a line); `docs/DESIGN-REVIEW.md`
  holds settled API reasoning.
- `docs/PRIOR-ART.md` — measured comparison against rival libraries, and what this package owes
  json24. READ IT before answering "why not just use X" or touching attribution.
- `SECURITY.md` — draft resource bounds of the `max*` options.
- `docs/speed-and-size.md` — what bounds the TypeScript package's speed and size, and the designs that lost. READ IT before proposing a speed or size change there.
- `docs/CONSUMER-GRAPH.md` — the rules for exports, build output, `sideEffects`, PURE annotations,
  minification and the size harness. READ IT before changing any of them.
