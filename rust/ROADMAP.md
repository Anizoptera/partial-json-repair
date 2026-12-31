# Rust roadmap

Deliver the Rust crate for review. Preserve useful source data, settings and typed failures. For each caller, remove repeated work before tuning the remaining steps. Judge the full call against its own floor, including delivery. A gain on one call cannot pay for a loss on another.

`HLD.md` owns the guarantees, `rust/docs/route-design.md` the design, `rust/docs/what-exists.md` the available calls and tradeoffs, and `rust/docs/planning.md` the queue rules. Keep the work under “Held until the maintainer authorizes it” separate.

Batch changes sharing a decision. Use the quick loop in `rust/docs/gate.md` and compare affected rows with built binaries. Follow `rust/bench/AGENTS.md` for isolated snapshots and live runs.

**Done** means: the named input returns the stated result through every public call the entry names, a test holds it and was seen red first, and the entry is deleted.

**THE QUEUE** holds the next work on the crate, correct JSON before damaged and the largest gap first.

1. **Rows where a rival costs less, the largest ratio first.** Judge each by cycles as well as instructions: a row can take fewer instructions and still wait (`rust/docs/reader-work.md#where-the-next-read-begins`). Every fix is counted on Arm and x86, and no other row may cost more.
  - [ ] Text read with its numbers converted (`ours-converted`): 1.2 times the cycles of simdjson on `apache_builds` and of yyjson on `marine_ik` and `jiter-big`, 1.03 to 1.08 on `canada`, `poet`, `instruments`, `jiter-pass1` and `random`, with fewer instructions on all. The time goes to wrong guesses of where a string or a number ends. `rust/docs/rejected-designs.md` lists what lost already, so this needs a new premise.
  - [ ] Small nested input (`jiter-pass2`, 52 bytes): `parse` 1.1 times yyjson, `ours-iter` 1.2 times the instructions of jiter, `ours-skip` 1.5 times its cycles.
  - [ ] `ours-many:records-string`, records of one string each: the instructions of simdjson and 1.2 times its cycles. Ours leave as an outcome each, simdjson's as a cursor.
  - [ ] Looking up an item in a parsed value (`ours-edit-items`): 1.4 times the instructions of simd-json, cycles 1.06. Making a list item by item (`ours-edit-push`): 1.2 times the instructions of serde_json, fewer cycles.
  - [ ] `ours-rs-canada-second`, the second number of each point: 1.1 times the instructions of simdjson, cycles 1.03. `ours-rs-google-steps` and `ours-search-rare`: 1.1 times the instructions, fewer cycles.
  - [ ] Passing over one string of 261 bytes that mixes Cyrillic, Chinese and Latin (`ours-skip:file/jiter-unicode_dense`): 1.07 times the instructions of sonic-rs, which checks its UTF-8 too, and 5 cycles more a call. Both check it by `simdutf8`; ours looks for the end of the string at 16 bytes a step, sonic-rs at 32.
  - [ ] Lines that are refused one by one (`ours-many:damage-records-refused`, `0012` a line): about 6,000 instructions and 2 allocations each, several times those of a line that is repaired. sonic-rs takes less than half, but reads each as several numbers. What is left goes to setting up the state of recovery for each line, moving it once, and the two allocations: the list of refusals and the failure itself.

## Small oddities

- [ ] Rust: `parse` of a list of literals (`ours:jiter-true_array`) takes 2.3% more instructions and 5 to 6% more cycles on Arm than at `115259cd`, and about 10% fewer instructions on x86. `ac642af2` already gave back most of the cycles that reading ahead had lost.
- [ ] Rust: `$..entities.user_mentions[1]` in `twitter` (`ours-rs-user-mention`) takes 1.05 times the instructions and 1.08 times the cycles on Arm of `5081264b`, and 0.86 of the cycles on x86. About half came with `5ecb46dd`, the list of places a scan writes ahead, the rest by `bd886184`. `rust/docs/rejected-designs.md` has what was tried at its start.
- [ ] Rust: a list of long integers read with its numbers converted (`ours-converted:jiter-massive_ints_array`) takes 1.06 times the cycles on Arm and 1.02 on x86 of `5081264b`. It came with `b5ff0d5f`, which made the plain `parse` of that file take 0.76 to 0.85 of the cycles on Arm.
- [ ] Rust: a live view of `[[1]],[2]],…`, a list whose items each close it once too often, copies all values at each feed (`damaged/extra-close` in `rust/bench/shapes.ts`): 3,200 instructions a byte in 192 KB, 980 in 24 KB. Every view tries a list around the root and takes it away again.
- [ ] TypeScript: reading a long log or one large document on several workers, as `parse_many_on_threads` and `parse_on_threads` do in Rust, is missing.
- [ ] TypeScript: a selection over values joined by commas without brackets (`[1],[2]`) sees only the first; a whole read returns the list of both.

## Rivals not counted yet

- [ ] **Rivals' own benchmark cases:** add each input file and operation they publish that serves a caller job and is missing here.
- [ ] **Benchmark JSONSki** ([Rust wrapper](https://github.com/automatalab/jsonski)) on direct paths, first match and all matches. It needs an x86 processor with AVX2, so only a runner can time it.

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
