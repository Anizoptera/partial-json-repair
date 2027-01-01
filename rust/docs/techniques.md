# Interchangeable techniques, one job at a time

**Compare a technique with techniques for the same operation, never with an engine.** An engine is a structure plus a set of parts it could swap for another engine's: how it validates UTF-8, reads digits, finds the end of a string. A gap between two engines says who is ahead and never why. Before explaining a gap, choosing a rival's design or rejecting our own:

1. List the operations the row runs (its subject in `rust/bench/src/jobs.rs`) and what each side uses for each, from this page and the source.
2. Compare each swappable operation on identical bytes, settings and required output. Give both structures the fastest suitable part for that case and count again. Length, digits, share of non-ASCII and CPU can change the winner. If a swap is impossible, isolate its cost and leave any unexplained difference open.
3. Only what remains with equal parts belongs to the structure: storage, number of passes, what is skipped, how results are handed over. Judge a design by that remainder.

The candidates are every part listed here, a library no JSON engine uses included. "Best" is a result for one input on one CPU; an uncounted part is unknown, never worse. Found another technique, or an engine changed one? Add it to its row in the same commit, read from the source, never from memory or a README. Counts stay in `rust/bench/`; a part that lost goes to `rejected-designs.md` with its input.

Read from source: sonic-rs 0.5.12 with sonic-number 0.1.3, jiter 0.21.0, simd-json 0.19.0, serde_json 1.0.157, rsonpath 0.10.1, succinctly 0.8.0, yyjson 0.13.0, simdjson 5.0.1, zmij 1.0.23.

## Reading text

| Operation | Ours | Others | Counted alone by |
|---|---|---|---|
| Validate UTF-8 | `utf8_text` in the kernels crate: `simdutf8` above 64 bytes; below, a word test for ASCII, then the same three-table check in registers of 16 bytes (`short_utf8.rs`), since `simdutf8` hands so few bytes to the standard library; a parse checks the whole input once at its end, and only if a long run was seen | sonic-rs: `simdutf8`, whole input. simdjson, simd-json: vector check inside the first pass. yyjson: masks per sequence inside each string. jiter, serde_json: the standard library per string, jiter only for strings that are not ASCII. succinctly: its own vector and word checks. Library: simdutf (C++) | `jiter-unicode_dense`, `cjk`, `string_unicode` |
| Find the end of a string | `first_plain` in `yy.rs`: the first 16 bytes in one compare, the place told by branches; in lists `first_plain_unlearnt`: eight bytes per word, the place asked one by one, since a wrong guess is found sooner from a word; behind them `run_end`: 16 bytes per compare; `string_stop` in recovery and conversion (NEON: 16 bytes, then 64 at a time by a nibble table) | sonic-rs: 16 or 32 bytes, control bytes in the same mask. simdjson, simd-json: 32 bytes copied and searched in one step. yyjson: unrolled byte table. jiter: 16 bytes. serde_json: `memchr2` or eight bytes per word. Library: memchr | `string/1048576`, `jiter-string_array` |
| Decode escapes | `escaped` in `yy.rs`: in place: blocks of 16 bytes, and a shorter run in pieces of 8, 4, 2 and 1 behind a branch each | sonic-rs, yyjson: in place. simdjson, simd-json: copy and find in one step into a second buffer. jiter, serde_json: pieces into a scratch buffer | `string_escaped`, `twitterescaped` |
| Pass over whitespace | eight spaces per word, the end told by a branch for each half | sonic-rs: a 64-byte map kept between calls. simdjson, simd-json, rsonpath: absent from the index, so never met | `mesh.pretty`, `indented` |
| Mark structure in blocks | `stage1_masks` and `nesting` in the kernels crate; `Ahead` in `yy/at_path.rs` lists the places from `Blocks::marked` | simdjson, simd-json: nibble table lookup. rsonpath: classifiers switched per state. succinctly: a bit index with rank and select | `path-index`, `get-stop` |
| Tell which bytes stand in strings | six shift-and-xor steps | On ARM the same steps in simdjson, sonic-rs and simd-json, whose authors found carry-less multiplication slower there; that multiplication on x86. succinctly: bit deposit under SVE2 and BMI2 | nothing |
| UTF-16 to UTF-8 | `push_utf16`: blocks of ASCII and of three-byte characters, anything mixed one character at a time | Libraries: simdutf (C++), encoding_rs | `utf16` rows |

## Numbers

| Operation | Ours | Others | Counted alone by |
|---|---|---|---|
| Read digits | `ShortNumber` in `yy.rs`: one digit per step for integers of up to eleven digits and for up to seven on each side of a point, without a branch on the sign. `long_number_to`: up to sixteen digits of any count in one step (`leading_digits` in the kernels crate: NEON, or eight per word elsewhere) | yyjson: the same. sonic-number: 16 digits of a fraction in one vector step. jiter: vector steps for integers. simdjson: eight digits per word in fractions. simd-json: eight per word. Library: lexical-parse-integer | `jiter-massive_ints_array`, `jiter-short_numbers`, `file/canada` |
| Digits to the nearest double | on Arm first two rounded sums of doubles that enclose the number, which ask nothing of the digits (`nearest_double` in the kernels crate); then, and first elsewhere, exact division up to 2^53, yyjson's 128-bit product, sonic-number's Eisel-Lemire | simdjson, sonic-rs: Eisel-Lemire. yyjson: 128-bit product, then big integers. jiter: lexical-parse-float. serde_json: division by powers of ten, not always the nearest unless `float_roundtrip` is on. The standard library: Eisel-Lemire | `jiter-long_significand_floats`, `jiter-short_floats` |
| Keep a number as text | the document stores the token; a read converts it and proves that nothing was lost | sonic-rs, yyjson: optional. simdjson on demand: converts when asked | `rawnumber` rows |
| Write a double | zmij | serde_json, sonic-rs, jiter: zmij. yyjson: its own Schubfach variant. simdjson: Dragonbox. Libraries: ryu, dtoa | `write-only:file/canada`, `write-only:file/mesh` |
| Write an integer | two digits per step from a table | yyjson: digit pairs by multiplication. serde_json, sonic-rs: itoa | `write-only:file/citm_catalog` |

## Finding and skipping

| Operation | Ours | Others | Counted alone by |
|---|---|---|---|
| Skip a container | `Ahead::close`: through the listed brackets, then `far_closer`: bit counts per 64 bytes, single marks only where it can end | sonic-rs: counts one kind of bracket, looping over its closers. simdjson: steps through its index. rsonpath: a depth classifier | `path-index`, `get` |
| Find a label anywhere | `next_key` in `yy/search.rs`: a quote before the first byte, 64 at a time | rsonpath: the same idea with its own search. Library: `memchr::memmem` | `search-rare` |
| Compare a key | decoded bytes; a tree of first and last eight bytes for wide objects | simdjson: raw bytes without decoding. sonic-rs: a hash map once an object is changed. simd-json: halfbrown. serde_json: an ordered tree or indexmap | `key-wide`, `edit-look-up` |

## Structure

These decide the remainder of step 3.

| Decision | Ours | Others |
|---|---|---|
| Store a value | 16 bytes each, in input order, in one array | yyjson: the same. sonic-rs: nodes in an arena. simdjson: a tape. simd-json: a tape, or a tree built from it. jiter, serde_json: a tree of owned nodes. simdjson on demand, rsonpath: nothing |
| Reuse memory between calls | one spare pair of buffers per thread up to 1 MB. A longer value in a stream makes room once for as much as the last one took, on glibc with enough that is never touched for it to keep the memory | simdjson, simd-json: held by the caller. sonic-rs: per thread. yyjson: the caller's pool |
| Read many records | one document per batch of lines | simdjson: one index per batch, optionally a second thread for the next |
| Write an escaped string | copy and look in one step, 16 bytes (from sonic-rs) | simdjson: 16-byte flags. serde_json: a byte table |

## JavaScript

The host's native calls are the fast parts here.

| Operation | Ours | Others |
|---|---|---|
| Read clean text | `JSON.parse` for the whole text or an undamaged container (`builtin-route.ts`, `native-slice.ts`) | partial-json: `JSON.parse` per string and number. best-effort-json-parser: `JSON.parse` first, then per token |
| Pass over a string | native `indexOf` for the quote (`closingQuote` in `chars.ts`) | jsonrepair, json5: one character at a time |
| Read bytes | decoded per window | @streamparser/json: a byte tokenizer over `Uint8Array`, decoded when its buffer fills |
