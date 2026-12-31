# Rust core constraints

Keep recovery, projection and conversion separate. Recovery owns the source value, damage, refusal, limits and cut state. Projection reads that value against a declared shape with only the requested schema repairs. Conversion may run caller code, fail, apply defaults or transform data. Report it separately so callers can distinguish what the source held from what their code produced.

`HLD.md` rules, deferred with native and WASM, that Rust programs use this as an ORDINARY Rust
library, not only as the engine behind the JavaScript package. The core crate is the product; every
binding is a wrapper over it.

Read whole before adding a public item, a stored field, flag, map or copy, a `std` use in core, mutable state outside an explicit context, a recursive walk, a hashed index over input keys, or a byte-ABI entry point. They bind every crate under `rust/`.

- **Every public item names the caller job that fails without it** (`src/AGENTS.md` "API shape",
  which never loads here). A capability any rival library offers (sonic-rs, serde_json, simd-json, jiter, rsonpath, a jq engine) IS a caller job: build it, with its row against that rival. **NOTHING written (a plan line, a design section, an earlier rejection, a layout such as immutable ranges, a ban on `unsafe` or a dependency, "no caller job") rules out a design or feature that serves speed, memory or a capability (maintainer ruling): only a measured cost on a row or a wrong value rejects one, and a rejection without that number is an open candidate.** A specification or the TypeScript twin having it is evidence, never the job by itself. Callers never NEED to compile or prepare what a call can derive from the value it receives: the plain value always works. A held handle (`AzaJsonSchemaReading`) is allowed only as an optional fast path where finding the derived state from the value costs O(value) on every call of a repeated route; a cache keyed by address is never that path, since reused memory returns the wrong state. And no
  option or failure judges the input. What cannot be handled is listed as an issue and recovery
  continues (root `AGENTS.md` "Serve callers"). No walk recurses UNBOUNDED over input or schema depth: a
  native stack overflow aborts the process, so nothing is recovered or reported. Recursion bounded by a fixed default tier is allowed and preferred where it is fastest (to 254 levels, say); a caller raising the limit past the tier gets a heap-stack tier chosen once per call by a const generic, so the default instance compiles exactly as before (a cold call left in the shared match alone cost `wide/4096` 2.6%). Every walk is linear
  in what it visits: no per-level path or pointer copy, map lookups by name, cached branch verdicts
  (`src/AGENTS.md` "Every walk is linear", which never loads here). Bounds hold in the WORST case over
  input an attacker chose: an index hashing input keys with a fixed seed lets crafted
  keys make every insert linear, so use an ordered index or a hash no input can predict.
- **Store nothing derivable.** Before adding a field, flag, map or copy, show the structure cannot
  recompute it at the needed cost: a per-node copy of a per-parse option, or
  a position map a byte count rebuilds, is state every writer must keep true. Same rule, other shapes: state per
  open container is ONE record on ONE stack, never parallel stacks that "must stay aligned"; a result refers to
  Document nodes (a path is key-node indices), never copies keys, paths or values; no owned mirror of a borrowed
  type: stop the borrowed memory moving instead; no interim glue written only for a later step to delete:
  reorder the steps.
- **Core is `no_std` plus `alloc`.** Keep `std`, WASI, and host bindings in thin wrappers.
- **All scan state on an explicit context; no global mutable state.** Two instances in one host must
  not be able to see each other.
- **One byte-buffer ABI across variants:** pointer and length in, pointer and length out. Keep
  JavaScript-specific glue outside the ordinary Rust library.
- **`js-adapters/` holds the parked JavaScript side of native and WASM: read `rust/js-adapters/AGENTS.md` before touching it or qualifying a loader, codec or pull source.**

## Adding an item to an existing file

**Adding an item to an existing Rust file, in ANY crate here (core, kernels, bench)? Insert it ABOVE the target item's `///` doc block and EVERY attribute it carries (`#[inline]`, `#[cold]`, `#[cfg]`, `#[expect]`, any `#[...]` line, present even when the item has no doc), never between them and their `fn`, and never after a `#[cfg(test)] mod tests` block.** Why: those lines belong to the item below them, so an insert between them silently moves a `#[cfg(feature = ..)]` onto your item (the old item then breaks every build without that feature) and moves the doc onto the wrong function (a `pub use` placed between `string_stop`'s doc and its `fn` in the kernels crate, where the core crate's guide never loads); items after the test module fail Clippy (`items_after_test_module`). Anchor every insert on the doc block's first line, never on the `fn` or attribute line: a script's pattern and an Edit tool `old_string` alike (an Edit that prepends your item to an `old_string` starting at `fn` or `#[` took `next_item`'s doc and `#[cold]` twice in one session); read the five lines above the insert point before writing, and after it read the item below yours to confirm its doc and attributes still sit on it. **Adding a method to a type (`DocumentBuilder`, `Document`, a kernel)? `rg -n "fn <verb>" ` over its whole `impl` first:** `push_root` and `into_document` were written a second time beside the originals.

## Writers and strictness

**Every JSON writer (`to_string*`, `to_vec*`, `repair` and equivalents) must emit strict JSON.** Never emit non-finite numbers, invalid number spellings, bare or single-quoted strings, raw controls or trailing commas. Reuse a source token verbatim only where it is already a strict spelling.

**A serde name proves nothing about the value under it.** Any type may carry any name, and a serializer or deserializer that wraps ours passes the name on around a value of its own. Before reading a reference as a type of ours, ask the type itself (`src/ser/own.rs`, the only place that casts). A reader answers what the type asked for, and `src/de/number.rs` alone decides how a number reaches it: every reader passes on what was asked and never decides, because a number handed over as text to a type that did not ask for text is a wrong value nobody is told of.

**Readers and in-memory values default to the fastest, leanest useful recovery on each implementation.** Keep recovery on that path when it costs nothing extra. Any added cost for precision, stricter checks or alternatives requires opt-in. Honor explicit settings, including refusal and limits, without requiring reports. Never add a check just to match a standard or another reading. A fallback inside a route preserves the answer.

Measure the complete clean and damaged calls before and after a change to recognition, precision or strictness. Include configured calls and those leaving the option unused. If the default pays for a stricter answer, separate the work. If it loses required data, redesign the reader.
