# Writing the Rust plan

`rust/ROADMAP.md` is the live truth about open Rust work. A cold reader must be able to pick any entry, do it and know it is done.

## Entries

- **One checkbox per problem, finding, decision, measurement or idea. NEVER collapse tasks**, not even when one fix, reader or command covers several: a lumped entry hides the parts nobody finished. Related entries sit under one item; each keeps its own box.
- **Each entry names** the input or caller job, what happens now, what must happen, and the site to edit when its item does not. It reads without the conversation that produced it. A count of parts or a bare difference is no entry.
- **Write it the moment you find it, before the next edit:** a wrong answer, a gap, a decision, a dead end, a correction of your own claim. Correct the existing entry in place. NEVER append beside a sentence it replaces, and never keep a history.
- **A speed entry names the public call its row times: open the subject in `rust/bench/src/` and find that call in `docs/API.md`.** A `#[doc(hidden)]` function is no public call: its row shows what a design could reach, and queueing it spends the work where no caller gains. **Before deleting such a function, count its design on the whole job of a caller (parse and use the answer, or parse and write) against the public call. It wins there: give callers a way to it. Only one that loses there goes.** The job includes using the answer, so a value kept cheap by leaving work for its first use is judged by parsing and using it.
- **Search by symptom, input and function before adding**, and correct the entry that already owns the problem.
- **Finished work shrinks to one short line; a finished item is deleted.** A parent with an open entry stays open. The lasting reason, with its figure, goes to the code comment, `rust/bench/floors.ts` or `rust/docs/rejected-designs.md` in the same commit.
- **Fix caller harm and broken evidence first.** Correct an invalid test or fixture immediately. If blocked, mark that case broken in its runner, keep valid controls active and track the fix. Never let a disputed target select a route or set a best.
- Order dependencies before the decisions they affect. Rank ready work by caller harm, then removable work per effort. Prefer eliminating a pass, copy or repeated decision over tuning it. Keep separate winners by input and setting. Finish the public calls before the final count and checks. A rival that decides nothing now waits. Move lines whole and update every priority pointer together.
- **Name the data structures in the item before its code:** what is stored, once, and who builds it. Mark a design nobody accepted or measured as a proposal, with the result that would drop it.
- Lasting rules, designs, lists of what is built and behaviour callers notice never live in the plan (`rust/docs/route-design.md`, `rust/docs/rejected-designs.md` and `rust/docs/what-exists.md` own them), and lasting documents never cite an item number.

Keep the `**THE QUEUE` marker, numbered items at column one and entries indented: an unindented entry silently ends the list. The banner shows the first open entry of the first item. After an edit run `bun scripts/queue.ts --session` and check that `queueItems()` reaches the last item.

## Doing the work

- **Fix at the shared decision, close per entry.** One change may close several entries; each is checked on its own input with its own neighbours.
- **NEVER patch a reader the plan replaces.** Its wrong answers become entries of the replacement. A crash, leak or lost value reaching callers before the replacement lands is the exception: fix it where it is.
- A batch includes pending changes to the caller, engine and answer check. List those files under `Edits:`. Use focused tests and `bun scripts/rust/cpus.ts here` (`rust/bench/AGENTS.md`) until they land. Run the full count and check separately once the batch settles.
- Close on the requested result in the named call. A smaller difference count, a green unrelated check or a faster row closes nothing. A speed entry closes only when `insn.ts` shows its row moved.
- Tell a wrong result from a missing setting and from a different default. Reproduce the exact call with its settings, input form and features first.
- Regressions keep their original base and rows as their own entries. Regressions in code the plan deletes die with it.

## A count of parts is never a finding

**The NUMBER of readers, node formats, layers, modules or hand-overs is NEVER a finding (maintainer ruling).** Name one of three things or write nothing: work done twice that no caller needs twice (name both passes and the bytes they share), a measured gap between a case's row and its floor, or a wrong answer. A count reads as a verdict, and the next agent merges paths to lower it even where the merge slows a case.

## Plan claims, levers and rejections

**Every sentence about the code is a claim: check it where it is decided before writing it.**

- Before "implement X": list `rust/crates/` and search the job's verbs. X may ship already.
- Before naming the reader a row runs, a decline's reason or where a cost sits: read the subject in `rust/bench/src/jobs.rs` and every guard on its path, or quote a `lines.ts` total. A row's name never says which reader answers.
- Before ranking a row against an older figure, or saying why an older reader is gone: `git log -S` its name and read the body of the commit that deleted it. An old low figure can stand for less work (a view that never decoded its text), and the answer count beside it does not show that.
- Before "X is costly, so build Y": switch off exactly the work Y removes and quote the B/A. A profile shows where cost sits, never what removing it gains. Not measured ⇒ write `Premise unmeasured: <the switch-off>`; that measurement is the next entry.
- Before "cannot borrow", "decided at this byte" or "needs X first": compile a minimal probe (`rust/docs/type-probes.md`), and check every input kind the design names: plain, escaped, nested, the root.
- A split of two rows holds only when both run the same options and route.
- A prototype prices a design only if it delivers what callers receive: each value with its path, location and report. Its lead measures all its differences at once, never one of them.
- A constraint one route needs binds that route only.

**Before proposing or trying a design anywhere, a reply included, search `rust/docs/rejected-designs.md`, `rust/bench/floors.ts` and the crate's comments (`rg -n -i rejected rust/crates`) for its mechanism under every name.** Measured out ⇒ propose it only with the premise that changed. A rejection holds against the baseline and the inputs it was measured on: name the rows it lost AND every row it won. A win on some input or setting is work for exactly those calls, never a rejection: a loss on damaged input rejects nothing for correct input.

**Choose between designs yourself** from `HLD.md` and caller cost; write the choice, its reason and what it gives up. A list of candidates is no question for the maintainer.

**A public call that lets callers do their job with less work MUST be designed and built as part of the work that found it, never held as a proposal (maintainer ruling): such calls are always wanted.**
