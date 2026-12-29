# corpus/ — the conformance contract

Declare the input, requested settings and expected effect before recording. Keep the link to each control through deduplication. Never use the first observed repair to decide which inputs require it. Both parsers can miss it.

Use `scripts/corpus/record.ts` to record TypeScript observations from both input banks under resolved options. Canonical strings let readers compare answers without sharing types. Compare under the same explicit settings. Judge each package against the caller's expected outcome before crediting a repair or option. A witness shows what ran. A difference between defaults does not decide which answer serves callers.
Keep deduplication local to one seed, including its joined and chunked forms. Merge seeds in bank order because first use determines profile numbers and coverage witnesses. A scheduling change must reproduce the accepted hash without updating it.
For joint replay, select required comparisons before scanning. A reported repair can suggest extra examples, but an absent diagnostic cannot rule out a required case. Keep both arms even when TypeScript answers match. Report missing comparisons separately.
Git stores only `contract.sha256`. `corpus:conform` records in memory and compares the hash, and on a mismatch re-records the accepted commit to print what moved.
**Read what `bun run corpus:conform` says moved BEFORE you run `corpus:record`:** accepting replaces the hash, and nothing compares with the old answers any more. `corpus:record` accepts the current behaviour; `bun scripts/corpus/record.ts --out <file>` writes
the full contract for a port or a reviewer.

- **RED means CHANGED, not broken.** It records behaviour, including WRONG behaviour. Decide which
  side is right, then either fix the code or re-record and changelog the difference. **Re-recording
  without that decision buys green by deleting the evidence.**
- **Keep the caller request separate from the resolved profile.** Exercise the original switches on the public API. Use resolved values for cross-language replay because preset names omit inherited defaults. Passing those values back as explicit overrides can hide a broken group flag.
- Encode selector wildcards through `scripts/corpus/selectors.ts`. Direct JSON serialization turns
  wildcard symbols into `null`, producing a false cross-language agreement on `invalid-options`.
- **Read a recorded contract's header (its profiles and coverage) ONLY through `contractHeader` (`scripts/corpus/selectors.ts`); never `JSON.parse` line 1 yourself.** A plain parse skips the wildcard reviver, so a profile's selector reaches Rust as `null` and the row is judged under settings nobody recorded.
- Record diagnostics and keep the quiet variant. Diagnostics cover reports; quiet covers the default
  `JSON.parse` route.
- For a limit witness, inspect its resolved profile and leave competing limits unspent; `maxBuffer` also supplies `maxRetained` by default, so a decoded-value refusal can mask missing raw-source accounting.
- Only the compact TypeScript recording may collapse equal answers against their own baseline. Retain the exact parent profile. Flip each switch alone on the same input. A preset can also change key policy. Do not prune distinct observations for file size;
  each pins behavior and offsets.
- For a removed compact row, replay it through current `observeCase` and require an equivalent retained observation on the same input. Verify inputs and resolved profiles separately. For joint replay, compare the actual calls and settings across runs. Profile numbers depend on insertion order.
- **What is observed is defined ONCE**, in `scripts/corpus/observe.ts`, used by recorder and verifier
  alike. A second copy drifts, and then the comparison cannot separate harness drift from a real
  behaviour difference. A Rust conformance runner is a different PRODUCER for the same comparison,
  never a second harness. For joint coverage, inspect existing evidence under `rust/docs/conformance.md` before rerunning. For binding comparisons use `bun scripts/rust/parity.ts [--only <ids>]`. It exercises generated option variants on the binding and recorded profiles on the crate. Identify the settings and surfaces each actually reached before using the result. Inspect the option definition in each package. A binding refusal leaves the crate behavior untested. Never cite a replay that stopped on its first unsupported profile as a survey.
- Keep `observe()` as the flat canonical-result API used by focused tests; recorder-only metadata
  belongs in `observeCase()` so extending the contract cannot silently change those callers.
- **Record an output whose order the contract leaves unspecified in a sorted order** (in `observe.ts` and the Rust runner alike); a recorded fill order makes every port that fills differently fail on order alone.
- **Use resolved options and the generated wire layout.** `resolvedProfile` in `scripts/corpus/profile.ts` records keys checked against `ResolvedProfile`. Derive kinds from `src/kinds.ts`, defaults from `DEFAULT_OPTIONS` and repairs from `REPAIR_PENALTY`. A missing field name can represent a host setting or a group of repair switches. Check translation and the direct call before assigning a capability gap.
- **Keep the TypeScript witness inventory in `REQUIRED_COVERAGE` (`scripts/corpus/observe.ts`).** Require witnesses for verbs, input forms, delivery, options, limits, repairs, errors and cuts. Include every capability outside that inventory in the joint report, even stream and per-call controls no profile can express. A missing witness is a coverage gap. `rust:conform` counts whole matching rows by exercised entry. Read mismatches before assigning a cause. Never infer support or failure of a particular switch solely from those counts.
- **A verifier that cannot go red is worth nothing.** Control both signs before trusting a green:
  mutate a value the corpus should watch, see it fail, revert, see it pass.

## The two input banks

Sanitize fixtures before saving them: replace private identities and credentials while preserving
tested syntax and relationships. Use reserved domains. Keep provenance, legal names, and required
notices. Review source banks before regenerating observations. `fixtures:check` catches literal email
domains only; it does not replace review for names, secrets, or encoded data.

- `corpus.jsonl` preserves inherited input IDs, order, text and chunk boundaries. Keep only those inputs, not obsolete parser options or outputs; current option profiles and observations belong to the recorded contract. Historical implementation details remain in Git. Some inputs are json24's (MIT); its notice lives in `NOTICE.md` and must stay while any of them remain.
- `seeds.jsonl` — hand-authored cases. The inherited suite captured only what it happened to
  exercise, so a capability with no test was invisible to it and is now indistinguishable from
  absent. Each seed states the gap it closes. Use lowercase hex `bytes` for malformed encoding;
  decoding it into `text` destroys the input. Verify that every added seed produces observations.
  Put option variants in the recorder's profile owners, not seed metadata. Reject unsupported input-bank fields instead of silently recording a different case from the one its author intended.
- **Edit the input banks as text, with the edit tool.** Rows hold lone-surrogate escapes that some
  JSON libraries refuse or rewrite, and a script that opens the bank for writing before serializing
  every row empties it when one row fails. A scripted change writes a new file, compares its row
  count and unchanged rows with the original, and only then replaces it.

## Searching these files

When locating a seed's recorded rows, use the recorder's case IDs derived from bank filename and line position; optional input `id` metadata is provenance and does not choose the recorded identifier.

Write control characters as escapes. A raw NUL makes recursive searches omit the file. Use
`rg --binary` or `grep --binary-files=binary`; avoid text mode because it dumps binary content.
Check `type grep` first because agent shells may wrap it.

## What a seed replays

A behavior change needs a seed. Inspect `scripts/corpus/record.ts` for the actual variants. Check text and bytes separately even when they share settings. Replay proper code-point prefixes of hand-authored text as whole inputs. Chunk seeds exercise stream profiles. Add every-split tests for decisions that wait across chunks. Check workers through packed calls and ordinary Rust text and byte calls directly where replay changes settings, delivery or reader (`rust/docs/conformance.md`).
