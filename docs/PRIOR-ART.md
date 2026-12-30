# Prior art

Other libraries parse or repair broken JSON, and the runtimes ship parsers of their own. This
document measures them against this one, so choosing is a matter of reading a table rather than
trying each.

The tables below cover JavaScript repair and dialect libraries, runtime parsers, and Rust parsers.
The `simdjson` row in them is its npm binding, which sends short input directly to the engine. The
streaming rivals, Python `json_repair`, the standalone C/C++ parsers and bundle size have their own
section: [Streaming, other languages and bundle size](#streaming-other-languages-and-bundle-size).

**The canonical parsers are rivals too.** Most JSON a consumer streams or parses is well-formed, so
on the ordinary path this package competes with `JSON.parse`, `Bun.JSONL`, `simdjson` and the dialect
parsers, not only with the repair libraries.

Everything here is measured, and you can run it yourself:

```sh
cd bench/prior-art && bun install     # the rivals, pinned, outside this package's lockfile
bun ../../bench/prior-art/fetch-suite.ts
cd ../.. && bun run build
bun bench/prior-art/compare.ts        # capability, coverage, strictness, memory
bun run bench:baseline                # speed, on every installed runtime AND the Rust subjects
```

`bench:baseline` builds and drives the Rust binary as one more runner, so a Rust regression arrives
in the same diff, at the same rounding, against the same documents as a JavaScript one. Adding an
implementation — a WASM rung, a native binding, a rival in another language — means making it print
the agreed shape on stdout and registering it; it does not mean a second report.

**Machine and versions.** Apple M4 Max, macOS 26.5.2. Rounding limits displayed precision; it does
not remove sampling variation or host-load effects. Each table's named run governs its figures.
`baseline.json` holds the accepted run. New captures retain paired samples. Older tables contain rounded ratios alone and cannot establish repeatability. `bench/prior-art/package.json` pins the current
comparison adapters.

Each library is driven through **its own best entry point** — `jsonrepair` repairs text, so it is
scored as repair-then-`JSON.parse`; `partial-json` gets its most permissive mask;
`best-effort-json-parser` has its console logging turned off first, or the numbers would price its
error reporting.

Two rules keep this from being marketing. The input set was fixed before the comparison ran — it is
the conformance corpus, recorded from a different implementation entirely. And where a rival wins,
the row says so.

## What each library can do

Every cell is decided by parsing a probe input and comparing the value, never by reading a README.
Each library is scored at its most permissive setting, so this compares capability rather than
defaults. The comparison is strict: `NaN` is not `null`, and a key holding `undefined` is not a
missing key. `best-effort-json-parser` fails the truncated object because `{"a":1,"b":` returns
`{ a: 1, b: undefined }`, a member the source never finished.

| Capability | partial-json-repair | JSON.parse | jsonrepair | partial-json | best-effort-json-parser | json-repair-js | untruncate-json | repair-json-stream | simdjson | json5 | jsonc-parser | secure-json-parse | json-bigint | Bun.JSON5 | Bun.JSONL |
| --- | --- | --- | --- | --- | --- | --- | --- | --- | --- | --- | --- | --- | --- | --- | --- |
| truncated object | ✓ | ✗ | ✗ | ✓ | ✗ | ✗ | ✓ | ✗ | ✗ | ✗ | ✓ | ✗ | ✗ | ✗ | ✗ |
| truncated string | ✓ | ✗ | ✓ | ✓ | ✓ | ✓ | ✓ | ✓ | ✗ | ✗ | ✓ | ✗ | ✗ | ✗ | ✗ |
| truncated array | ✓ | ✗ | ✓ | ✓ | ✓ | ✓ | ✓ | ✓ | ✗ | ✗ | ✓ | ✗ | ✗ | ✗ | ✗ |
| trailing comma | ✓ | ✗ | ✓ | ✓ | ✓ | ✓ | ✗ | ✓ | ✗ | ✓ | ✓ | ✗ | ✗ | ✓ | ✗ |
| single quotes | ✓ | ✗ | ✓ | ✗ | ✓ | ✓ | ✗ | ✓ | ✗ | ✓ | ✗ | ✗ | ✗ | ✓ | ✗ |
| unquoted keys | ✓ | ✗ | ✓ | ✗ | ✓ | ✓ | ✗ | ✓ | ✗ | ✓ | ✗ | ✗ | ✗ | ✓ | ✗ |
| comments | ✓ | ✗ | ✓ | ✗ | ✓ | ✓ | ✗ | ✓ | ✗ | ✓ | ✓ | ✗ | ✗ | ✓ | ✗ |
| JS literals | ✓ | ✗ | ✗ | ✓ | ✗ | ✗ | ✗ | ✗ | ✗ | ✓ | ✗ | ✗ | ✗ | ✓ | ✗ |
| JSON in prose | ✓ | ✗ | ✗ | ✗ | ✗ | ✓ | ✗ | ✗ | ✗ | ✗ | ✗ | ✗ | ✗ | ✗ | ✗ |
| fenced block | ✓ | ✗ | ✓ | ✗ | ✓ | ✓ | ✗ | ✓ | ✗ | ✗ | ✓ | ✗ | ✗ | ✗ | ✗ |
| prose is not JSON | ✓ | ✓ | ✓ | ✓ | ✗ | ✗ | ✓ | ✓ | ✓ | ✓ | ✗ | ✓ | ✓ | ✓ | ✓ |
| Python literals | ✓ | ✗ | ✓ | ✗ | ✗ | ✓ | ✗ | ✓ | ✗ | ✗ | ✗ | ✗ | ✗ | ✗ | ✗ |
| missing comma | ✓ | ✗ | ✓ | ✗ | ✓ | ✓ | ✗ | ✗ | ✗ | ✗ | ✓ | ✗ | ✗ | ✗ | ✗ |
| missing open quote | ✓ | ✗ | ✓ | ✗ | ✗ | ✗ | ✗ | ✗ | ✗ | ✗ | ✗ | ✗ | ✗ | ✗ | ✗ |
| typographic quotes | ✓ | ✗ | ✓ | ✗ | ✗ | ✓ | ✗ | ✓ | ✗ | ✗ | ✗ | ✗ | ✗ | ✗ | ✗ |
| apostrophe in single-quoted text | ✓ | ✗ | ✗ | ✗ | ✗ | ✓ | ✗ | ✗ | ✗ | ✗ | ✗ | ✗ | ✗ | ✗ | ✗ |
| escaped document | ✓ | ✗ | ✓ | ✗ | ✗ | ✗ | ✗ | ✓ | ✗ | ✗ | ✗ | ✗ | ✗ | ✗ | ✗ |
| HTML-entity quotes | ✓ | ✗ | ✓ | ✗ | ✗ | ✗ | ✗ | ✗ | ✗ | ✗ | ✗ | ✗ | ✗ | ✗ | ✗ |
| doubled quote as escape | ✓ | ✗ | ✗ | ✗ | ✗ | ✗ | ✗ | ✗ | ✗ | ✗ | ✗ | ✗ | ✗ | ✗ | ✗ |
| triple-quoted string | ✓ | ✗ | ✗ | ✗ | ✗ | ✗ | ✗ | ✓ | ✗ | ✗ | ✗ | ✗ | ✗ | ✗ | ✗ |
| fenced code as a value | ✓ | ✗ | ✗ | ✗ | ✗ | ✗ | ✗ | ✗ | ✗ | ✗ | ✗ | ✗ | ✗ | ✗ | ✗ |
| string concatenation | ✓ | ✗ | ✓ | ✗ | ✗ | ✗ | ✗ | ✓ | ✗ | ✗ | ✗ | ✗ | ✗ | ✗ | ✗ |
| line continuation | ✓ | ✗ | ✗ | ✗ | ✗ | ✗ | ✗ | ✗ | ✗ | ✓ | ✓ | ✗ | ✗ | ✓ | ✗ |
| JSON5 escapes | ✓ | ✗ | ✗ | ✗ | ✗ | ✗ | ✗ | ✗ | ✗ | ✓ | ✗ | ✗ | ✗ | ✓ | ✗ |
| zero-width space | ✓ | ✗ | ✓ | ✗ | ✗ | ✗ | ✗ | ✗ | ✗ | ✗ | ✗ | ✗ | ✗ | ✗ | ✗ |
| # comment | ✓ | ✗ | ✗ | ✗ | ✗ | ✗ | ✗ | ✗ | ✗ | ✗ | ✓ | ✗ | ✗ | ✗ | ✗ |
| HTML comment | ✓ | ✗ | ✗ | ✗ | ✓ | ✗ | ✗ | ✗ | ✗ | ✗ | ✓ | ✗ | ✗ | ✗ | ✗ |
| ellipsis | ✓ | ✗ | ✓ | ✓ | ✗ | ✗ | ✗ | ✓ | ✗ | ✗ | ✓ | ✗ | ✗ | ✗ | ✗ |
| wrapper call | ✓ | ✗ | ✓ | ✗ | ✗ | ✗ | ✗ | ✓ | ✗ | ✗ | ✓ | ✗ | ✗ | ✗ | ✗ |
| Python tuple | ✓ | ✗ | ✗ | ✗ | ✗ | ✓ | ✗ | ✗ | ✗ | ✗ | ✗ | ✗ | ✗ | ✗ | ✗ |
| empty value | ✓ | ✗ | ✗ | ✗ | ✗ | ✗ | ✗ | ✗ | ✗ | ✗ | ✓ | ✗ | ✗ | ✗ | ✗ |
| key without value | ✓ | ✗ | ✗ | ✗ | ✗ | ✗ | ✗ | ✗ | ✗ | ✗ | ✗ | ✗ | ✗ | ✗ | ✗ |
| members without braces | ✓ | ✗ | ✗ | ✗ | ✗ | ✗ | ✗ | ✗ | ✗ | ✗ | ✗ | ✗ | ✗ | ✗ | ✗ |
| premature root close | ✓ | ✗ | ✗ | ✗ | ✗ | ✗ | ✗ | ✗ | ✗ | ✗ | ✗ | ✗ | ✗ | ✗ | ✗ |
| array closed by a member | ✓ | ✗ | ✗ | ✗ | ✗ | ✗ | ✗ | ✗ | ✗ | ✗ | ✗ | ✗ | ✗ | ✗ | ✗ |
| members inside an array | ✓ | ✗ | ✗ | ✗ | ✗ | ✗ | ✗ | ✗ | ✗ | ✗ | ✗ | ✗ | ✗ | ✗ | ✗ |
| row after a closed array | ✓ | ✗ | ✗ | ✗ | ✗ | ✗ | ✗ | ✗ | ✗ | ✗ | ✗ | ✗ | ✗ | ✗ | ✗ |
| answer after a thinking block | ✓ | ✗ | ✗ | ✗ | ✗ | ✗ | ✗ | ✗ | ✗ | ✗ | ✗ | ✗ | ✗ | ✗ | ✗ |
| string cut before a closer | ✓ | ✗ | ✓ | ✗ | ✗ | ✗ | ✗ | ✗ | ✗ | ✗ | ✗ | ✗ | ✗ | ✗ | ✗ |
| bare members without braces | ✗ | ✗ | ✗ | ✗ | ✗ | ✗ | ✗ | ✗ | ✗ | ✗ | ✗ | ✗ | ✗ | ✗ | ✗ |
| premature close in an array | ✓ | ✗ | ✗ | ✗ | ✗ | ✗ | ✗ | ✗ | ✗ | ✗ | ✗ | ✗ | ✗ | ✗ | ✗ |
| `__proto__` survives as data | ✓ | ✓ | ✓ | ✗ | ✓ | ✓ | ✓ | ✓ | ✓ | ✓ | ✗ | ✗ | ✗ | ✓ | ✓ |

The rows from "Python literals" down are rules other repair libraries recover, found by reading their source: `jsonrepair`, Python `json_repair` (doubled quotes, `#` comments, tuples, row continuation, members inside an array, empty and keyless values), BAML's jsonish parser (triple quotes, fenced code as a value), `safe-json-repair` (a root closed too early), `vexy-json` (members without braces) and the JSON5 parsers (line continuation, `\x` escapes). Each probe's `want` is the value the input spells. Where `partial-json-repair` shows `✗` on those rows, it does not recover that form yet.

Two rows are worth more than the ticks suggest.

**"Prose is not JSON"** asks what `see [1] for the citation` returns. Every library marked `✗` on
that row answers `[1]`. Recovering JSON out of text and refusing to invent it out of punctuation pull
in opposite directions, and a library that only does the first will manufacture data from a citation
marker.

**`__proto__`** asks what `{"__proto__":{"x":1},"a":2}` returns. **Nothing here pollutes a
prototype on this input** — checked by parsing that document and reading `({}).x` for each library
in the table. The `✗` cells mean three different
safe things. `secure-json-parse` and `json-bigint` **reject** the document. `partial-json` and
`jsonc-parser` silently **drop** the key while keeping its siblings, so a document that used
`__proto__` as an ordinary name loses it with nothing said. Everything else keeps it as data, as
`JSON.parse` does. This package keeps it by default and offers `drop` and `reject` as policies, all
three keeping the key's siblings and all three saying which one applied.

Three other libraries in this table report part of what they did, none with a path.
`json-repair-js` called with `{ logging: true }` returns `[value, log]`, each entry a message and a
source excerpt of up to 20 characters around the repair; read from its source, the only repair that
writes an entry is a missing colon after a key, and input `JSON.parse` accepts returns the bare value
with no log. `best-effort-json-parser` sends messages to a logger set with `setErrorLogger` and keeps
the unparsed tail in `parse.lastParseReminding`, which reports dropped trailing content, not the
repairs that produced the value. `repair-json-stream` reports repairs through a callback (see
[below](#streaming-other-languages-and-bundle-size)). Of the other libraries in this table, two
accept bytes: `secure-json-parse` a Node `Buffer` (`types/index.d.ts`), and `Bun.JSONL.parse` a
typed array, `DataView` or `ArrayBuffer` (`bun-types`). Three do read more than one value from a
document: `Bun.JSONL`, which is built for exactly that and is far faster at it, and `jsonrepair` and
`repair-json-stream`, which get there by wrapping the values into a single array.

## Agreement over the corpus

Every recorded input — real malformed output captured from a different implementation before this
comparison was written — runs through each library.

| Library | agrees with us | differs | throws |
| --- | --- | --- | --- |
| partial-json-repair | 530 | 0 | 35 |
| JSON.parse | 207 | 2 | 356 |
| jsonrepair | 390 | 100 | 75 |
| partial-json | 317 | 193 | 55 |
| best-effort-json-parser | 366 | 191 | 8 |
| json-repair-js | 441 | 124 | 0 |
| untruncate-json | 270 | 15 | 280 |
| repair-json-stream | 343 | 45 | 177 |
| simdjson | 207 | 2 | 356 |
| json5 | 300 | 2 | 263 |
| jsonc-parser | 358 | 207 | 0 |
| secure-json-parse | 194 | 2 | 369 |
| json-bigint | 184 | 12 | 369 |
| Bun.JSON5 | 300 | 2 | 263 |
| Bun.JSONL | 223 | 118 | 224 |

Read this as a map of disagreement, not a scoreboard: the corpus is what THIS package targets, so
"agrees with us" is not a measure of correctness. **Our own row uses default settings.** Its declines
are inputs with no candidate value (prose, empty input, whitespace, template placeholders such as
`{{name}}`) and the lone unquoted words or non-number tokens it refuses by default, which `COMPAT`
reads as strings.

Every rival's count is measured against our output, so a change on our side can move every row. This
column is the comparison that detects that movement; the capability and strictness tables answer
different questions.

The two inputs where `JSON.parse` differs from us are one document recorded twice, `{"num":1e308}`:
the double cannot hold that integer exactly, so we return an `AzaJsonExactNumber` carrying the source token
and the comparison sees `1e308` against `1e+308`. That is the exact-number contract working, not a
disagreement about the value.

Every column here is read against our own output, so a change in THIS package moves every rival's
numbers without any rival changing. Nothing else watches that: the corpus gate compares the corpus
to the implementation it was recorded from, never to this one.

`json-repair-js` and `jsonc-parser` never throw at all, and `best-effort-json-parser` almost never.
All three achieve that partly by returning a value for text that holds none — `jsonc-parser` differs
from us on more inputs than any other library here, and it is the one that never fails.

`Bun.JSON5` and `json5` return identical verdicts on the recorded corpus. `simdjson` matches
`JSON.parse` exactly there.

The figures above are Bun's. `Bun.JSON5` and `Bun.JSONL` are built into that runtime and have no
Node row at all — a capability difference, not a gap in the measurement.

Coverage is otherwise behaviour and should not depend on the runtime. `untruncate-json` ships a
CommonJS build under `main` and an ES module under `module`: Bun loads the module, while Node and
Deno load the CommonJS build, whose default import is the `exports` object rather than the
function. `libs.ts` unwraps that object, so a Node or Deno `untruncate-json` dash in this
document is a harness gap rather than a library failure, and filling it needs a re-run of
`compare.ts` and `bench:baseline`.

## Where we differ, and why

`test/rival-differences.ts` records every cause of disagreement, each with its verdict, the priority
that decides it and pinned example inputs that `test/rival-differences.test.ts` runs, so a
change that reverses a verdict fails the suite. Most causes favour our answer: a rival drops written
members, invents values for empty places, truncates number spellings, splits or merges strings, reads
a prose word instead of the JSON in it, or wraps several roots in one array. Strict parsers refusing
damage and `Bun.JSONL` holding back an unfinished last line are intended differences. A root opened
by an apostrophe that never closes (`'tis the season`) shows no JSON evidence, so we refuse it with
its text in `recovered` where the recovering rivals return a string. When a string is still open at
the end of input and only closers follow its raw line break, we end the string before them, as
jsonrepair does, unless the string itself opened what they close: cut code keeps its `}`. A
bare-word key line (`b: 2`) stays in the string, because prose writes `Note: ...` lines the same
way. jsonrepair ends the string at the line break in both cases;
`recover: { "guessed-string-end": true }` does the same here. No recorded cause favours a rival.

`EMIT=differences bun bench/prior-art/compare.ts` classifies every place where a rival's answer
differs from ours, input by input, and fails on any difference no cause explains or whose cause moved
since `differences.json` was accepted. One input can differ from one rival in several places for
unrelated causes, so each place gets its own verdict. Judge each such pair, add or widen a cause with a pinned case, then rerun with `ACCEPT=1`.

## Strictness

`STRICT` sets every leniency off and stops at the first error, and is scored against
[nst/JSONTestSuite](https://github.com/nst/JSONTestSuite) — 95 documents that must be accepted and
188 that must be rejected. Two lenient rivals have a strict configuration, scored the same way:
`jsonc-parser` with comments, trailing commas and empty content disallowed, refusing on any
collected error, and `partial-json` with an `Allow` mask of `0`.

| Library | accepts valid | rejects invalid | wrong |
| --- | --- | --- | --- |
| partial-json-repair (`STRICT`) | 95/95 | 176/188 | 12 |
| `JSON.parse` | 95/95 | 188/188 | **0** |
| `jsonc-parser` (strict options) | 95/95 | 188/188 | **0** |
| `partial-json` (`Allow` 0) | 95/95 | 154/188 | 34 |

**`JSON.parse` and strict `jsonc-parser` win this outright; use one when it fits.** The twelve we get wrong are all
the same case: a valid value followed by trailing content — `{"a": true} "x"`, stray closers
(`1]`, `{}}`, `[1]]`, `["x"]]`), `[""],`, and six variants ending in a comment or a `#`. This package is defined
to return the FIRST value in a text and to ignore what surrounds it — that is what makes recovery
from prose possible at all — so it accepts those twelve by design rather than by oversight. If your
input is supposed to be strictly valid JSON and nothing else, `JSON.parse` is the right tool, and
`STRICT` exists for the case where you want strict diagnostics while retaining first-value
extraction. Use `JSON.parse` when the whole input must satisfy RFC 8259.

## Speed

Compare cells within the same document and runtime. The [workloads](../bench/prior-art/speed-docs.ts)
define each input and expected answer. A cut asks for the complete records preceding it.
JSON Lines asks for every record. Damage in combination can change which call succeeds.
These default calls exclude optional diagnostics and cannot establish the best route for a caller who needs them.

**Relative to each runtime's own `JSON.parse`**, measured on the machine above with the newest Bun
and Node releases, named above the table; [Browsers and workerd](#browsers-and-workerd) gives those hosts.
`bun bench/prior-art/speed-tables.ts` writes both tables from the accepted `bench/prior-art/baseline.json`.
Ratios reduce shared slowdown but do not remove host effects. A dash marks an excluded call.
“missing” means an expected ratio or its reference is absent or unusable. Neither tells you
what a particular attempt returned. `bun run bench:baseline` measures the matrix.

**Figures are rounded to five rungs per decade, roughly 1.6× apart.** Rounding hides small
differences; sampling and machine state add uncertainty. Cells on the same rung are not
distinguishable here. Read `0.25` and `0.40` as different rounded estimates, never a third digit into
either. A one-rung move alone does not establish a regression; check the process spread and remeasure.

<!-- speed-table:runtimes -->
Cells: bun 1.5.0 / node 26.15.1.

| Library | valid JSON | cut-off JSON | unquoted keys | unquoted keys, cut off | JSON Lines | JSONC | JSON5 |
| --- | --- | --- | --- | --- | --- | --- | --- |
| partial-json-repair | 0.63 / 0.63 | 0.63 / 0.63 | 0.40 / 0.63 | 0.040 / 0.063 | 0.040 / 0.10 | 0.40 / 0.63 | 0.25 / 0.25 |
| `JSON.parse` | 1.0 / 1.0 | — | — | — | — | — | — |
| jsonrepair | 0.10 / 0.16 | 0.063 / 0.10 | 0.10 / 0.16 | 0.063 / 0.16 | 0.063 / 0.10 | 0.10 / 0.16 | 0.063 / 0.10 |
| partial-json | 0.25 / 0.40 | 0.25 / 0.40 | — | — | — | — | — |
| best-effort-json-parser | 0.25 / 0.25 | 0.063 / 0.10 | 0.063 / 0.16 | 0.063 / 0.16 | — | 0.10 / 0.16 | 0.10 / 0.16 |
| json-repair-js | 1.0 / 1.0 | 0.16 / 0.16 | 0.16 / 0.16 | 0.16 / 0.16 | — | 0.25 / 0.25 | 0.16 / 0.16 |
| untruncate-json | 0.25 / 0.40 | 0.25 / 0.40 | — | — | — | — | — |
| repair-json-stream | 0.25 / 0.25 | 0.25 / 0.25 | 0.16 / 0.25 | 0.16 / 0.25 | 0.16 / 0.25 | 0.25 / 0.25 | 0.16 / 0.25 |
| simdjson | 1.0 / 1.0 | — | — | — | — | — | — |
| json5 | 0.10 / 0.10 | — | 0.10 / 0.10 | — | — | 0.10 / 0.10 | 0.063 / 0.063 |
| jsonc-parser | 0.25 / 0.40 | 0.25 / 0.40 | — | — | — | 0.25 / 0.40 | — |
| secure-json-parse | 1.0 / 1.0 | — | — | — | — | — | — |
| json-bigint | 0.40 / 0.63 | — | — | — | — | — | — |
| `Bun.JSON5` | 0.16 / — | — | 0.16 / — | — | — | 0.25 / — | 0.25 / — |
| `Bun.JSONL` | — | — | — | — | 0.63 / — | — | — |
<!-- /speed-table -->

For valid newline-delimited records on Bun, compare the built-in `Bun.JSONL` row.
Recovery from a damaged record is a separate job.

**`json-repair-js` and `simdjson` sitting level with `JSON.parse` is not a win over it.** Read from
source, `json-repair-js` calls `JSON.parse` first and returns that result untouched, so on clean
input it _is_ `JSON.parse` plus a `try`/`catch`. The `simdjson` binding likewise hands short input
straight to the engine.

The clean route screens input before using `JSON.parse` so it can preserve number fidelity.
The JSON5 workload unquotes every key and single-quotes every string. Nearly every token
requires repair. The result says little about an otherwise clean document with one unusual token.

A rate for a repaired value does not establish equivalent diagnostics. For example,
`repair-json-stream` can report actions at positions in preprocessed text. This package can
report paths and original positions. Compare those calls separately if the distinction matters.

**Engine versions move individual libraries independently.** The supported-release rows in
`baseline.json` keep that engine effect visible instead of presenting one runtime as a property of
the library.

### Browsers and workerd

`bench/prior-art/web.ts` bundles the same documents and adapters, minified, and runs them in
WebKit through `Bun.WebView`, Chromium through Playwright, both on a cross-origin isolated page, and workerd through
miniflare. Each is one more `bench:baseline` member, measured on the machine above; each column
names the engine build it ran (WebKit's is the system framework `Bun.WebView` loads).
<!-- speed-table:web -->
Cells: webkit 22625.2.8.11.9 / chromium 160.0.8195.19 / workerd 1.20261026.1.

| Library | valid JSON | cut-off JSON | unquoted keys | unquoted keys, cut off | JSON Lines | JSONC | JSON5 |
| --- | --- | --- | --- | --- | --- | --- | --- |
| partial-json-repair | 0.63 / 0.63 / 0.63 | 0.40 / 0.63 / 0.63 | 0.40 / 0.40 / 0.63 | 0.040 / 0.025 / 0.063 | 0.040 / 0.063 / 0.10 | 0.40 / 0.63 / 0.63 | 0.16 / 0.25 / 0.25 |
| `JSON.parse` | 1.0 / 1.0 / 1.0 | — | — | — | — | — | — |
| jsonrepair | 0.10 / 0.10 / 0.10 | 0.10 / 0.10 / 0.10 | 0.10 / 0.10 / 0.10 | 0.10 / 0.10 / 0.10 | 0.063 / 0.10 / 0.10 | 0.10 / 0.10 / 0.16 | 0.10 / 0.10 / 0.10 |
| partial-json | 0.25 / 0.25 / 0.25 | 0.25 / 0.25 / 0.25 | — | — | — | — | — |
| best-effort-json-parser | 0.25 / 0.25 / 0.25 | 0.10 / 0.10 / 0.10 | 0.10 / 0.10 / 0.10 | 0.10 / 0.10 / 0.10 | — | 0.10 / 0.10 / 0.10 | 0.10 / 0.16 / 0.16 |
| json-repair-js | 1.0 / 1.0 / 1.0 | 0.16 / 0.16 / 0.16 | 0.25 / 0.16 / 0.16 | 0.25 / 0.16 / 0.16 | — | 0.40 / 0.16 / 0.25 | 0.25 / 0.16 / 0.16 |
| untruncate-json | 0.25 / 0.40 / 0.40 | 0.25 / 0.40 / 0.40 | — | — | — | — | — |
| repair-json-stream | 0.25 / 0.25 / 0.25 | 0.25 / 0.25 / 0.25 | 0.25 / 0.25 / 0.25 | 0.25 / 0.25 / 0.25 | 0.10 / 0.25 / 0.25 | 0.25 / 0.25 / 0.25 | 0.25 / 0.16 / 0.25 |
| json5 | 0.10 / 0.063 / 0.063 | — | 0.10 / 0.063 / 0.063 | — | — | 0.10 / 0.063 / 0.10 | 0.10 / 0.063 / 0.063 |
| jsonc-parser | 0.25 / 0.25 / 0.25 | 0.25 / 0.25 / 0.25 | — | — | — | 0.25 / 0.25 / 0.25 | — |
| secure-json-parse | 1.0 / 1.0 / 1.0 | — | — | — | — | — | — |
| json-bigint | 0.40 / 0.40 / 0.40 | — | — | — | — | — | — |
<!-- /speed-table -->

**Allow for workerd's coarse clock.** Its `performance.now()` moves in 1 ms steps, so timed
batches last at least 25 ms. This reduces clock rounding but leaves fewer samples within the
budget. Read process spread before ranking close estimates; rounding does not remove uncertainty.

### JavaScript engine routes

The release ships the TypeScript implementation only; native and WASM builds come later, so
every JavaScript figure here is the TypeScript route. `bench:baseline` has no native or WASM member;
their harness is parked with the adapters in `rust/js-adapters/bench/` until those builds return by
meeting the current recorded cases.

## Memory

Sampled peak RSS while one adapter parses the clean document 400 times. Each process loads the
shared comparison adapters and corpus; this is not a standalone consumer's footprint.

`bun bench/prior-art/baseline.ts --memory` measures every library on every JavaScript runtime the
speed table uses, five fresh processes per cell interleaved by round, on the machine above, writes
`bench/prior-art/memory.json` and renders this table from it. Medians round to whole MiB; range ends
round outward. An em dash marks a library the runtime cannot load (Bun-only built-ins).

<!-- memory-table -->
| Library | bun 1.5.0, MiB | bun 1.4.5, MiB | node 24.24.0, MiB | node 26.15.1, MiB | deno 2.9.9, MiB |
| --- | --- | --- | --- | --- | --- |
| `Bun.JSONL` | 32 (31–34) | 30 (29–30) | — | — | — |
| simdjson | 32 (31–34) | 29 (26–30) | 117 (113–118) | 110 (107–113) | 54 (53–55) |
| `JSON.parse` | 33 (27–36) | 30 (29–31) | 117 (114–118) | 112 (108–113) | 54 (53–54) |
| secure-json-parse | 33 (29–34) | 29 (27–30) | 116 (113–118) | 112 (107–113) | 54 (53–55) |
| json-repair-js | 34 (32–36) | 29 (27–30) | 117 (114–118) | 112 (111–113) | 54 (54–55) |
| partial-json | 39 (38–40) | 35 (33–37) | 118 (115–119) | 111 (111–113) | 68 (67–69) |
| untruncate-json | 39 (37–42) | 35 (34–38) | 118 (115–119) | 112 (110–113) | 60 (59–63) |
| best-effort-json-parser | 43 (42–45) | 41 (40–42) | 148 (143–150) | 142 (139–144) | 96 (95–97) |
| json-bigint | 44 (43–45) | 43 (43–45) | 135 (131–135) | 128 (127–129) | 83 (82–83) |
| jsonc-parser | 45 (43–47) | 41 (40–42) | 121 (119–123) | 113 (112–115) | 68 (67–69) |
| partial-json-repair | 45 (44–46) | 40 (37–47) | 116 (115–118) | 112 (109–113) | 57 (56–57) |
| `Bun.JSON5` | 47 (45–47) | 45 (42–47) | — | — | — |
| repair-json-stream | 52 (51–54) | 57 (52–59) | 138 (134–139) | 146 (144–150) | 101 (98–104) |
| json5 | 53 (52–54) | 50 (49–53) | 136 (131–137) | 129 (128–130) | 88 (87–88) |
| jsonrepair | 58 (56–61) | 55 (52–58) | 137 (134–138) | 129 (128–131) | 91 (89–91) |
<!-- /memory-table -->

Observed ranges are not confidence bounds and do not support small memory rankings. RSS sampling
can miss peaks between samples, and resident memory is not a heap-retention bound.

Compare rows only within the same runtime and harness. The common imports, corpus, allocator and
runtime contribute to every cell; a difference does not by itself identify an allocation owner.

`compare.ts` samples `memoryUsage().rss` in bytes and converts to MiB. Collected heap deltas answer
a different question; they do not replace the resident working-set measurement above.

### Browser and edge processes

The portable adapters and speed documents share one bundle and the native table's clean document,
parse count and sampling interval. Each adapter uses five fresh owned hosts; final values are
checked after the last sample, and each counter detects a deliberately retained control.
WebKit measures one renderer. Chromium sums its owned renderers, including idle ones; shared pages
can count more than once. Both exclude UI/network processes. Workerd measures its owned subprocess,
excluding the controller. Compare only within a column, not across these scopes or the native table.

Measured 2026-10-17 on Apple M4 Max: WebKit recovery source `ab9b54d`, Chromium/workerd harness `7733126`.
Build first. For WebKit, set `DYLD_FRAMEWORK_PATH` and `DYLD_LIBRARY_PATH` to the managed engine
directory and run `bun bench/prior-art/webkit-memory.ts`. For Chromium, set `BUN_CHROME_PATH` to
the measured isolated binary and run `bun bench/prior-art/host-memory.ts chromium`; for workerd,
run `bun bench/prior-art/host-memory.ts workerd`. These macOS counters read
`proc_taskinfo.pti_resident_size`; a missing owned process or failed sample fails the measurement.
Cells show whole-MiB medians and outward-rounded observed ranges, not confidence bounds.
Sampling can miss intervening peaks; differences do not identify allocation owners.

| Library | WebKit webkit-2370 renderer, MiB | Chromium 156.0.8078.36 renderer sum, MiB | workerd 2026-10-16 process, MiB |
| --- | --- | --- | --- |
| partial-json-repair | 143 (142–144) | 431 (424–436) | 74 (69–86) |
| JSON.parse | 142 (140–151) | 429 (424–439) | 73 (71–81) |
| jsonrepair | 171 (169–191) | 449 (441–451) | 96 (86–97) |
| partial-json | 148 (147–155) | 430 (425–446) | 78 (74–85) |
| best-effort-json-parser | 154 (152–166) | 448 (437–452) | 88 (84–97) |
| json-repair-js | 141 (140–145) | 433 (429–435) | 74 (71–83) |
| untruncate-json | 144 (141–153) | 432 (431–433) | 74 (69–80) |
| repair-json-stream | 177 (175–188) | 445 (438–453) | 93 (83–101) |
| json5 | 197 (189–238) | 446 (445–453) | 90 (86–94) |
| jsonc-parser | 156 (150–178) | 440 (437–444) | 80 (77–86) |
| secure-json-parse | 142 (138–149) | 434 (428–446) | 80 (74–83) |
| json-bigint | 163 (156–169) | 439 (433–452) | 91 (85–93) |

## Streaming, other languages and bundle size

These members are registered in `bench/prior-art/baseline.ts` and measured by the same
`bun run bench:baseline` run as the speed table, on the same fixed rungs (Apple M4 Max, 2026-12-30, source `bb7bc98e`).

```sh
bun run bench:baseline:routes                     # every member: ok, fail, or unavailable with the reason
EMIT=cases bun bench/prior-art/compare.ts > cases.json
bun bench/prior-art/stream.ts < cases.json   # one process, no error bar; the baseline forks it
bun bench/prior-art/native.ts                     # builds the C/C++ runner from pinned sources
bun bench/prior-art/bundle-size.ts                # minified and gzip bytes per import
```

**Streaming** (`stream.ts`, one row per JavaScript runtime). Each document arrives in chunks of 16,
256 or 4096 characters, at three sizes built from the shared clean records. The schedule requests
up to 60 reads, at most one per chunk. Each library uses its own API. This
package feeds `createStreamParser({ view: "shared" })` and reads `snapshot()`. `jsonriver` consumes an
async iterable and yields the value so far. `@streamparser/json` delivers only finished values at the
root, so its frames read nothing and its cell prices feeding alone. The AI SDK's `parsePartialJson`,
the OpenAI and Anthropic SDKs' vendored `partialParse`, and `partial-json` re-parse the whole buffer
at every frame. A cell is rejected unless the final value equals the one-shot oracle under a strict
structural comparison. For scheduled views, compare each live read with the source prefix before feeding more input. These historical rates establish neither the content nor the timing of intermediate views. The input is valid JSON arriving in pieces.

Each figure is the session's throughput divided by the same process's `JSON.parse` throughput on
the shared clean document, on the same five-rung ladder as the speed table. Each library is measured through its own entry: this package `createStreamParser`, `feed` and `snapshot()` per frame; `jsonriver` `parse(asyncIterable)`; `@streamparser/json` `new JSONParser({ paths: ["$"] })` and `write`; the AI SDK `parsePartialJson(text)`, the OpenAI and Anthropic SDKs their vendored `partialParse`, and `partial-json` `parse(text, ALL)`, each per frame. The re-parsing readers have rates only on the 4 KB document.

<!-- speed-table:stream -->
Cells: stream bun 1.5.0 / stream node 26.15.1.

| Library | 4 KB, 16-char chunks | 4 KB, 256-char chunks | 4 KB, 4096-char chunks | 34 KB, 16-char chunks | 34 KB, 256-char chunks | 34 KB, 4096-char chunks | 1 MB, 16-char chunks | 1 MB, 256-char chunks | 1 MB, 4096-char chunks |
| --- | --- | --- | --- | --- | --- | --- | --- | --- | --- |
| partial-json-repair | 0.016 / 0.040 | 0.040 / 0.063 | 0.040 / 0.10 | 0.025 / 0.040 | 0.040 / 0.10 | 0.040 / 0.10 | 0.025 / 0.040 | 0.040 / 0.10 | 0.040 / 0.10 |
| jsonriver | — | 0.10 / 0.25 | 0.16 / 0.40 | 0.063 / 0.16 | 0.16 / 0.40 | 0.16 / 0.40 | — | — | — |
| @streamparser/json | 0.10 / 0.16 | 0.16 / 0.25 | 0.16 / 0.25 | 0.16 / 0.16 | 0.16 / 0.25 | 0.16 / 0.25 | 0.10 / 0.16 | 0.10 / 0.25 | 0.10 / 0.25 |
| ai parsePartialJson | — | 0.025 / 0.040 | 0.63 / 0.40 | — | — | — | — | — | — |
| openai partialParse | — | 0.016 / 0.025 | 0.10 / 0.10 | — | — | — | — | — | — |
| anthropic partialParse | — | — | 0.063 / 0.10 | — | — | — | — | — | — |
| partial-json | — | 0.025 / 0.025 | 0.10 / 0.16 | — | — | — | — | — | — |
<!-- /speed-table -->

Choose by what the renderer needs. This package copies the open path so held snapshots stay stable.
`jsonriver` can mutate a previously yielded object. A caller retaining earlier frames would have to
pay for preserving them. A final-only reader cannot supply those frames.

**`repair-json-stream`** repairs text, and `repairJson(input, onRepair)` passes each repair to the
callback as an action, a position and a message. Its types declare ten actions; read from its
`dist/index.js`, seven are ever reported (`closed_array`, `closed_object`, `inserted_value`,
`missing_comma`, `inserted_quote`, `fixed_literal`, `synthetic_key`), and `closed_string`,
`removed_comma` and `unescaped_char` never are. `repairJson` runs `preprocessJson` (fences, JSONP,
escaped JSON) first and repairs its output, so a reported position counts characters of the
preprocessed text, which can differ from the caller's input. Its capability, coverage, disagreement,
memory and speed figures sit in the tables above.

**Python** (`python/runner.py`, run through `uv` with the interpreter minor and `json_repair` pinned).
The denominator is the standard library's `json.loads`. Every cell is checked against the shared
expected values with a type-strict comparison; those values come from the rows each input was built
from, never from any parser's answer.

<!-- speed-table:python -->
Cells: python 3.14 json_repair 0.64.10.

| Library | valid JSON | cut-off JSON | unquoted keys | unquoted keys, cut off | JSON Lines | JSONC | JSON5 |
| --- | --- | --- | --- | --- | --- | --- | --- |
| json | 1.0 | — | — | — | — | — | — |
| json_repair | 1.0 | 0.025 | — | — | — | 0.025 | — |
<!-- /speed-table -->

**C and C++** (`native/runner.cpp`): yyjson, RapidJSON and simdjson as direct native code, built from
sources pinned by commit into the gitignored `bench/prior-art/.native-build/`, never through npm
bindings. Clean JSON, JSONC (yyjson and RapidJSON through their comment and trailing-comma flags) and JSON Lines (one record per call; simdjson through `parse_many`). Each library builds a full DOM; simdjson On-Demand walks every value, since it parses nothing it is not asked for. "yyjson, raw numbers" reads clean JSON with `YYJSON_READ_NUMBER_AS_RAW`, keeping numbers as source text the way this package's yyjson copy does, so that copy has a same-work peer. A rate counts only when the answer equals the expected value, both written through yyjson so number spelling cannot differ. C++ has no standard parser, so the row divides by RapidJSON and its cells compare these libraries with each other only.

<!-- speed-table:native -->
Cells: native yyjson 0.13.0 rapidjson 1.1.0 simdjson 5.0.1.

| Library | valid JSON | cut-off JSON | unquoted keys | unquoted keys, cut off | JSON Lines | JSONC | JSON5 |
| --- | --- | --- | --- | --- | --- | --- | --- |
| yyjson | 4.0 | — | — | — | 1.0 | 4.0 | — |
| yyjson raw numbers | 4.0 | — | — | — | — | — | — |
| rapidjson | 1.0 | — | — | — | 0.16 | 1.0 | — |
| simdjson | 4.0 | — | — | — | 2.5 | — | — |
| simdjson ondemand | 1.6 | — | — | — | 1.6 | — | — |
<!-- /speed-table -->

**Bundle size** (`bun bench/prior-art/bundle-size.ts` after `bun run build`, which rewrites the table below): `Bun.build` with minification bundles exactly
the import each row needs from the pinned rivals, then gzips it at level 9. Size is deterministic.

<!-- bundle-table -->
Measured with Bun 1.5.0 on 2026-12-20, source `124481e5`.

| Import | minified bytes | gzip bytes |
| --- | --- | --- |
| partial-json-repair (parse) | 137506 | 41500 |
| partial-json-repair (createStreamParser) | 141453 | 42783 |
| jsonrepair | 7982 | 2916 |
| partial-json | 4539 | 1826 |
| best-effort-json-parser | 5328 | 2139 |
| json-repair-js | 8351 | 2991 |
| repair-json-stream | 6682 | 2261 |
| untruncate-json | 2372 | 776 |
| jsonriver | 13184 | 3108 |
| @streamparser/json | 23952 | 5944 |
| ai parsePartialJson | 21018 | 6529 |
| openai partialParse | 2736 | 1139 |
| anthropic partialParse | 2423 | 999 |
| json5 | 32755 | 9337 |
| jsonc-parser | 9951 | 3291 |
<!-- /bundle-table -->

**The parse import is substantially larger than the small repair libraries.** The packed-package
`size:check` matrix (`bench/size-baseline.json`, the `parse` rows) measures about 40 KB gzip across Vite, webpack, Rspack,
esbuild, Rolldown and `Bun.build`; the export-only comparison above measures a different consumer.
The small repair, partial-JSON and JSONC rivals in the table above stay under 3.5 KB gzip. Our core includes
prose and fence candidacy that declines `see [1]`, `complete` and `cut` on every result,
refusals with line, column and context when no report was asked for, dangerous-key policy, exact
numbers, every spelling repair, and the pre-scan that sends clean, cut-off and comment-only input to
`JSON.parse`. The packed matrix verifies that unused report, span and selector implementations are
absent. These capabilities do not justify every byte. Judge per-import growth against the chosen
recovery and ownership contract in `DESIGN-REVIEW.md`; a size reference does not waive later
regressions, unused feature retention, memory costs or responsiveness failures.

## The Rust engine question

This study concerns the deferred Rust implementation, not a shipped engine. Its named probes and
versions must be rerun before adopting a parser; the observations below do not exclude future adapters.

Should the Rust half build on an existing parser instead of its own? The honest answer needs three
different measurements, and only the first one is about speed.

The standing speed numbers come from `bun run bench:baseline`, which drives the Rust subjects as one
more runner. The three diagnostics below are separate because they answer questions a fixed-case
table cannot: `bun scripts/rust/cargo.ts run --release --manifest-path rust/bench/Cargo.toml` takes `walked` for the traversal control,
`conformance` and `healing` for the two correctness probes, and `dump:<dir>` to write the ladder
documents out for `rust/js-adapters/bench/engine-ladder.ts <dir>` (parked with the native adapters)
under each runtime.

**The instrument, and what it cannot see.** Apple M4 Max, arm64, load 4-7 of 16 cores; five
processes per subject, minimum within a process and median across them. The process spread reaches
16% on the slowest cells, which is why the figures sit on the same five-rung ladder as everything
else here. A rung is a display interval. It does not establish significance. **Every figure is arm64 only
and says nothing about x86 consumers** — which matters most for `simd-json`, whose runtime dispatch
is x86-only while NEON is unconditional here. Release builds at the shipping profile, NOT
`target-cpu=native`, so `sonic-rs` is measured below what its own documentation asks for. The
documents come from one generator; a test corpus is evidence about the tests, never about traffic.

**Why a size ladder rather than the usual corpus.** Every published JSON benchmark measures the same
three large files, so they answer "how fast is a megabyte". This package's inputs are model output
and damaged fragments — the recorded corpus has a median of 25 bytes and 97.7% of it under 1 KB —
and a two-stage SIMD parser amortises a per-block cost over length. A ladder finds where the
crossover is instead of assuming one.

Historical direct calls, rounded relative to `serde_json` on each generated input.
The scanner estimates conflicted across captures. No scanner ratio or cross-runtime
winner follows from this ladder. The accepted ratios are in [the baseline](../bench/prior-art/baseline.json).

| bytes | serde_json | simd-json | sonic-rs | JSC | V8 | ours (rs) |
| --- | --- | --- | --- | --- | --- | --- |
| 111 | 1.0 | 1.0 | 2.5 | 2.5 | 1.6 | not published |
| 1 026 | 1.0 | 1.6 | 4.0 | 2.5 | 1.6 | not published |
| 16 447 | 1.0 | 2.5 | 4.0 | 2.5 | 1.6 | not published |
| 1 048 620 | 1.0 | 2.5 | 4.0 | 2.5 | 1.6 | not published |

Across the sampled sizes, `sonic-rs` stays above `serde_json` on the ladder.
This does not locate a crossover outside those sizes or include the cost of matching recovery,
number fidelity, source order or ownership. An isolated call cannot settle a dispatch choice.

**These direct parser calls do not meet the recovery contract on every probe.** The differences
exclude an unchecked replacement; an adapter or a checked fast path needs its own proof:

| input | this package | serde_json | simd-json | sonic-rs |
| --- | --- | --- | --- | --- |
| `1e400` | exact `1e400` | error | error | error |
| `-0` | `-0` | `-0.0` | `0` — sign lost | `0.0` — sign lost |
| `{"a":1,"a":2}` | `{"a":2}` | `{"a":2}` | two `a` entries | two `a` entries |
| `{"2":"b","1":"a"}` | source order | reordered | source order | source order |
| `"\ud800"` | preserved | error | `"\0"` — corrupted | error |

An error is a safe answer, because a fast path can fall back on it. A wrong answer is not.
`simd-json` turns a lone surrogate into a NUL byte with no diagnostic, and both SIMD parsers hand
back an object with two members under one key, which a consumer indexing the map cannot detect.
`serde_json` also changes key order and number representation. Check `preserve_order` and
`arbitrary_precision` on the same calls before relying on either option.

A fast path needs an eligibility check or adapter that handles each disagreement, with its coverage
and cost measured. TypeScript's pre-scan checks the source for numeric fidelity; options exclude
requests such as reports and selection that `JSON.parse` cannot serve. These probes do not rule out
a similar Rust design.

**The tested `jiter` partial mode disagrees on these recovery cases.**
`{"a":1 "b":2}` gives `{"a":1}` with no error, `[1,2,{"x":` gives `[1,2,{}]`, and `{"a":0x1F}` gives
`{"a":0}` — a value the source never wrote, delivered as success. Fenced blocks and prose-wrapped
JSON are refused in those probes. `biome_json_parser` has no rate in this study. Recheck the
reported `SyntaxKind` mismatch between `biome_rowan` 0.5.7/0.5.8 and `biome_parser` 0.5.8 before
treating compatibility as an exclusion; this is not proof that no compatible versions exist.

**What that means for depending on upstream.** These measurements do not establish a drop-in
replacement. Composition, an adapter or a fork need separate coverage and complete-route costs;
the direct-call results do not decide which would be worthwhile.

## Where this leaves the choice

- Input is supposed to be valid JSON → **`JSON.parse`**, and this document is why.
- You want a lenient parse with a `JSON.parse` fast path → compare **`json-repair-js`** on your damage patterns.
- You only ever need to close a truncated document → **`untruncate-json`** is one
  dependency-free function and does that.
- You need repaired **text** and nothing more → **`jsonrepair`** is the established choice, and its
  repair-to-text behaviour differs from ours in ways that may suit you better.
- You need a report of **what was changed and lost, with the path of each change**, or a
  prototype-pollution policy on input that also needs repair → this package. `json-repair-js` and
  `repair-json-stream` report some repairs without paths, and `secure-json-parse` offers
  `protoAction: "error" | "remove" | "ignore"` on input `JSON.parse` accepts.
- Your JSONL is **valid** and you are on Bun → **`Bun.JSONL`**.
- You need to read **damaged JSONL** → frame each line before recovery. On the benchmark’s valid records,
  `jsonrepair` reaches the same values by repairing the text into one array. That does not
  establish recovery at damaged record boundaries.

## On attribution

The parser this package was extracted from carried a one-line JSDoc credit saying an idea had been
taken from [json24](https://github.com/yeargun/json24). No code came with it — measured, the two
parsers share zero source lines, even though json24 has a file of the same name. The tests did:
the inherited suite is json24's own cases, and the corpus recorded from that suite holds 17 of its
41 inputs. json24 is MIT, © 2024 yeargun; its notice sits beside those inputs in
`corpus/NOTICE.md`.

None of it reaches this package. Checked against the packed tarball rather than the source tree, the
package contains no json24-derived string, so a third-party notice shipped with it would claim
material that is not there.

The two parsers share no implementation, so a credit line suggesting otherwise would mislead. What
somebody choosing between these libraries needs is a measured comparison, which is the rest of this
document.
