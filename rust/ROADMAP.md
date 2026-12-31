# Rust roadmap

Deliver the Rust crate for review. Preserve useful source data, settings and typed failures. For each caller, remove repeated work before tuning the remaining steps. Judge the full call against its own floor, including delivery. A gain on one call cannot pay for a loss on another.

`HLD.md` owns the guarantees, `rust/docs/route-design.md` the design, `rust/docs/what-exists.md` the available calls and tradeoffs, and `rust/docs/planning.md` the queue rules. Keep the work under “Held until the maintainer authorizes it” separate.

Batch changes sharing a decision. Use the quick loop in `rust/docs/gate.md` and compare affected rows with built binaries. Follow `rust/bench/AGENTS.md` for isolated snapshots and live runs.

**Done** means: the named input returns the stated result through every public call the entry names, a test holds it and was seen red first, and the entry is deleted.

**THE QUEUE** holds the next work on the crate, correct JSON before damaged and the largest gap first.

1. **TypeScript lacks what the crate does.** The wrong values first. Limits on TypeScript work stand in the root `AGENTS.md`.
  - [ ] A selection over values joined by commas without brackets (`[1],[2]`) sees only the first; a whole read returns the list of both.
  - [ ] A list whose items each close it (`[[1]],[2]],[3]`) nests what came before the last item (`[[[1],[2]],[3]]`) when the last closer is missing. Rust keeps to its first decision (`Stand::closed_by_items`).
  - [ ] Reading a long log or one large document on several workers, as `parse_many_on_threads` and `parse_on_threads` do in Rust, is missing.
  - [ ] Using every value of a text once with no document made, as `gather` does in Rust, is missing.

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
