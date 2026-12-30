# Rust roadmap

Deliver the Rust crate for review. Preserve useful source data, settings and typed failures. For each caller, remove repeated work before tuning the remaining steps. Judge the full call against its own floor, including delivery. A gain on one call cannot pay for a loss on another.

`HLD.md` owns the guarantees, `rust/docs/route-design.md` the design, `rust/docs/what-exists.md` the available calls and tradeoffs, and `rust/docs/planning.md` the queue rules. Keep the work under “Held until the maintainer authorizes it” separate.

Batch changes sharing a decision. Use the quick loop in `rust/docs/gate.md` and compare affected rows with built binaries. Follow `rust/bench/AGENTS.md` for isolated snapshots and live runs.

**Done** means: the named input returns the stated result through every public call the entry names, a test holds it and was seen red first, and the entry is deleted.

**THE QUEUE** holds the next work on the crate. The last batch passed its closing checks.

1. **A list whose items each have one closer too many costs more a byte the longer it is.** For `[[1]],[2]],…` typed records take 221 instructions a byte in 24 KB and 454 in 192 KB, and a live view fed 64 bytes at a time takes 18 times what other damage costs (`damaged/extra-close` in `rust/bench/shapes.ts`). A caller with a long damaged reply waits for it.
  - [ ] Name what is read again for each closer, and read it once. The sweep then lists `extra-close` under neither heading.

## Small oddities

- [ ] Rust: `parse` of a list of literals (`ours:jiter-true_array`) takes 2.3% more instructions and 5 to 6% more cycles on Arm than at `115259cd`, and about 10% fewer instructions on x86. `ac642af2` already gave back most of the cycles that reading ahead had lost.
- [ ] Rust: `ours:jiter-string_array` takes about 11% longer on the AMD EPYC 9V45 than at `e9391052`, in two runs. Instructions and cycles are level on Arm and in the x86 translation, so where the code lies in memory is the likely cause, not a proven one.
- [ ] TypeScript: a selection over values joined by commas without brackets (`[1],[2]`) sees only the first; a whole read returns the list of both.

## Rivals not counted yet

None of these decides open work: the search design is chosen. Give new ones their own count of just their rows, since `insn.ts` refuses to compare builds whose dependencies differ.

- [ ] **Check the answers of rivals on clean input.** 2,359 calls are recorded without a verdict.
- [ ] **Rivals' own benchmark cases:** add each input file and operation they publish that serves a caller job and is missing here.
- [ ] **Benchmark deltajson.** Read from its source: it stops at the first syntax error and copies every finished value for each snapshot, so it can only be a rival for clean live views. The release is younger than Cargo's publish cooldown; count it once that has passed.
- [ ] **Benchmark JSONSki** ([Rust wrapper](https://github.com/automatalab/jsonski)) on direct paths, first match and all matches. It skips containers without reading their members.
- [ ] **Benchmark the rsonpath author's lookup-table design** ([paper](https://gienieczko.com/rsonpath-lut-paper)) if its code runs; otherwise price its table from the paper on our inputs.

## Held until the maintainer authorizes it

- [ ] Obtain approval before changing which repeated labels match `$..entities.user_mentions[1]` or extending first-label search to new routes. Check `query.rs::below_keys` first. Eligible paths already search by label.
- [ ] Capabilities rivals have and we lack, each waiting for a caller: a field that keeps its raw text in a typed read (serde_json `RawValue`), JSON Patch and Merge Patch (yyjson), filters and negative indexes in paths (JSONPath), a pull reader a caller steps through (jiter, struson).
- [ ] Publish the crate and verify clean consumers for each supported feature set.
- [ ] Return native and WASM as an imported feature on the shared native-boundary library. The parked adapters are in `rust/js-adapters/`.
  - [ ] Make `rust/js-adapters/` typecheck against today's public types; no gate covers it.
  - [ ] Send answers as one flat record (tags, numbers, one text, a key table), with our matches, paths and reports on it.
  - [ ] Send ASCII input through `encodeInto` and other text through `napi_get_value_string_utf16`. Measure the crossover below 1 KB.
  - [ ] Make a stale or closed handle return an error value.
  - [ ] Hand responses over in one call without a copy.
  - [ ] Run async work on one worker with cancellation and one clean shutdown.
  - [ ] Choose napi or `bun:ffi` per payload on Bun from measurements.
  - [ ] Compare each carrier with the same Rust call in `scripts/rust/wasm-corpus.ts`; record a refusal as untested.
  - [ ] Test Windows arm64 and x64.
  - [ ] Publish and read the artifacts back against tested digests.
- [ ] Cut the WASM download with [wasmshake](https://github.com/sudo-kw/wasmshake) (read at `4941b31`), keeping every repair. Report raw, gzip and Brotli bytes, with the full corpus replaying equal.
  - [ ] Remove unreachable code with `--emit-relocs` and `--gc-relocs`.
  - [ ] Drop panic text if it proves large. Keep every bounds check.
  - [ ] Load rare repairs from a second file. Judge the delay of the first repair. Never delete unrecorded code or data: damaged input is open-ended, and missing data reads as zero.
- [ ] Judge [Blood](https://github.com/anomalyco/blood/tree/f88be25) (pre-alpha; publisher's figures only) and close each use with a verdict.
  - [ ] As a rival on clean input only; it refuses damage. Compare its `Framer` with our stream retention.
  - [ ] As technique, from rows it leads and calls qualified (`citm_catalog` typed decoding 1.28x yyjson).
  - [ ] As a WASM compiler, against our `no_std` build. Its checker "still accepts some unsafe programs", which weighs against a port.
