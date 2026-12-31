# Changelog

Notable user-visible changes, newest first.
Revise unpublished sections when behaviour changes; keep released notes unchanged and write later changes under Unreleased.

## Unreleased

- Rust: reading a number gives what the type asks for. A number past 64 bits or 2^53 reached a type that says nothing about it (`serde_json::Value`, `flatten`, untagged enums) as text, or was refused; it is the nearest double now, as `serde_json` reads it. An `i128` or `u128` takes every whole number it can hold, `1e400` in an `AzaJsonRaw` or `AzaJsonDocument` field stays a number, and a number too large for an `f32` is an error, not infinity.
- Rust: `from_str`, `from_slice` and `from_reader` refuse half a surrogate pair, as `serde_json` does, and keep the value in the failure. They replaced it without saying so. `parse_typed` still replaces and lists it.
- Rust: an `f32` is written with its own shortest digits: `0.1`, not `0.10000000149011612`.
- Rust: a recovered value written through a serializer that wraps ours could read memory of another type and crash. It is written as an ordinary value now.
- TypeScript: repaired text holds the same value as `parse` when a list or object is ended by the wrong bracket and then goes on (`[1}, 2]`, `{"a":1], "b":2}`), when an empty list ends early (`[], 2]`) and when a stray colon follows a list item (`[1:]`). A table ended early by a brace keeps its later rows (`{"rows":[[1,2]}, [3,4]]}`).
- Both packages preserve the comma between array items when an object loses its closing brace. Repairing `[{"x":1, {"x":2}]` needs only `unclosed-object`, even when comma repairs are disabled.

- Text cut in the middle of a string keeps all that arrived when it holds code, in both packages. Before, the first quote of the other kind with a comma, closer or, in TypeScript, colon behind it ended the string: `{"a":"if (x == '}') { y(); }` gave `if (x == `. Such a quote closes a string now only where the document goes on behind it (`"v','k': 1`).
- Rust: escapes in JSON pasted into a string with its quotes unescaped are always decoded; before, only when another escape stood outside the pasted part. A character of several bytes behind a stray backslash no longer leaves a stream in halves.
- New repair kind `unescaped-quote`, in both packages: a quote inside a string read as text (`{"a":"he said "hi" ok"}`) is listed in the report and costs confidence. Switching the kind off refuses such input: `recover` without `UnescapedQuote` in Rust, `repairBroken: false` in TypeScript. Rust's `repair_broken` alone does not switch it.
- A log line cut inside a string (`{"a": "cut⏎{"b": 1}⏎`) ends at the record on the next line, in both packages, and that record is returned. Before, Rust read it into the cut string and TypeScript invented an empty key. JSON pasted on a line of its own inside a text is still text when the text goes on after it.
- A fragment stream whose selection names both a list and the text inside it (`..content` over `{"content": [{"content": "hi"}]}`) delivers the text, in both packages. Before, it refused the list and dropped everything selected inside it.
- Rust: a fragment stream fed in small pieces hands out a selected string as it arrives, also after a long string nobody selected; before, it could hold everything until the input ended.
- TypeScript: `repair` with a selection writes an object opened inside an array with its `{` (`["a": 1, "b": 2]`, first item), and an array that a key closed early ends at its last item, without the comma after it.
- Rust: a stream under `max_retained` stays within its bound when the caller also asks for a report, for locations or for a dangerous-key policy; before, it held the whole open value, and one with a dangerous key could panic.
- Rust: under `max_retained`, a selection over an endless list keeps nothing of the items it does not name; each cost at least 16 bytes. Walking a list or object from its end (`iter().rev()`, `members().rev()`) takes one step a value; it was quadratic.
- Rust: a stream of early matches (`occurrences`) no longer loses a match, returns it under a wrong path or returns a skipped one when a chunk ends right after a key.
- Rust: with `skip`, the place of a match that ends in a skipped member covers that member; it ended inside it. Without a report, a rejected value names its first dangerous key.
- Rust: a stream fed UTF-16 text places its matches in UTF-16 units; they were labelled as bytes.
- Rust: the cut beside a live view names what the view leaves out. A number or word still arriving is `missing` with its characters in `text`; before, `[1,true` said nothing was missing and `{"a":77` lost the `77`. An unquoted key still arriving is shown as text instead of naming a member.
- Rust: a stream that leaves out a value for `max_retained` still refuses or reports the damage inside it, and with `fail_fast` the cut names the string or word the read stopped in.
- Rust: `AzaJsonEditable` (feature `edit`) changes a recovered value and writes it back: insert, replace and remove members and items, or build a value from nothing. Parts nobody touched are written as they were read.
- Rust: `parse_typed_listing_unread` (feature `unread`) returns the typed value and every member the type has no field for, with its path, place and source text.
- Members can be written in sorted order, so equal values give equal text. TypeScript: `stringify(value, { keyOrder: sortedKeys })`, or your own comparison. Rust: `with_sorted_keys`. Both sort by code point.
- A path can take part of an array. TypeScript: `indexRange({ from, to })`, imported, so other selections ship none of it. Rust: `AzaJsonPathSegment::Slice { from, to }`.
- Rust: `records` yields `AzaJsonRecord` with the value, where its record ended and the diagnostics asked for, in place of a tuple.
- TypeScript selection reads a key written inside an array (`{"a": [1, 2, "b": 3}`, `["a": 1]`) as whole recovery does; before, the key and its value were selected as array items. Fragment streams keep the first reading where the string already left.
- TypeScript applies `maxScalar` to a root number or word of whole input, as streams did: the token is dropped and reported as `scalar-cut`.
- TypeScript locates a selected number or word without the spaces after it, and selected `repair` text no longer carries them.
- Rust recovery preserves bare phrases such as `true story` and accepts arrays containing only a comment when the fast reader hands them to the scanner.

- Both repair writers keep separators between surviving members when a key is dropped or an object reopens. Rust selected repairs include inferred brackets and exclude sibling commas.
- TypeScript closes cut objects without leaving unfinished comments, stray commas or valueless keys. Occurrence selection skips unnamed members and still matches real empty keys.
- When input ends inside a member that has no name to report (its key was cut by `maxRetained`, or the input wrote none: `{"a":1, [2`), the cut now points at that member's object as `discarded`, instead of at an empty key `""` the input never wrote.
- A stream with a small `maxBuffer` no longer hangs when a chunk holding only a backslash follows a word the buffer bound cut (`[-Infinity` then `\`).
- `project` on input it refuses now returns the schema report (`fits`, `departures`, `unrecognized`) and the schema repairs on the recovered value, as it does on success.
- A call of several arguments written as a value (`{"m": new Date(2020, 0, 1)}`) is kept whole as text, `"new Date(2020, 0, 1)"`, instead of being cut at its first comma.
- Strings joined by `+`, as JavaScript source writes long text (`{"a": "x" +\n "y"}`), are read as one string, `"xy"`, reported as the new repair kind `string-concatenation`.
- A key written without a value (`{"a": , "b": 2}`, `{"a" "b": 2}`) is dropped and reported, and the members after it are read as written.
- `#` and `<!-- -->` comments between members are removed and reported; a `#` inside a value (`#fff`) stays text.
- A zero-width space or word joiner before a value is read as whitespace.
- A reasoning model's `<think>…</think>` block before its answer is skipped, so the answer is returned rather than the draft; a block with nothing after it is read.
- Strings quoted with typographic quotes (`“a”`, `‘a’`), with `&quot;` from HTML, with `"""` around a text, or with `\"` throughout, as a JSON document pasted inside another string writes them, are read as strings, reported as the new repair kind `foreign-quote`.
- A quote doubled beside a space inside a string (`"he said ""hi"""`) is read as one quote, reported as the new repair kind `doubled-quote`; `["a""b"]` is still two strings.
- An apostrophe inside a single-quoted text (`'it's'`) stays text, and a key missing its opening quote (`{a":1}`) reads as the key `a`.
- A missing comma before an unquoted key (`{"a":"x" b:"y"}`) keeps both members; before, `b` was read into `a`'s text.
- Under `skip`, a key written inside a skipped array that was left open (`{"a": [1, 2, "b": 3}`, skipping `a`) keeps the members after it; before, they were lost.
- A bare key after an object closed too early (`{"a":1}, b: 2}`) is read as a member of that object; before, `b` was dropped and the object reported complete.
- JavaScript string escapes (`\x41`, `\v`, `\0`) decode to their characters, and a backslash at the end of a line inside a string continues the line, reported as the new repair kind `javascript-escape`.
- An ellipsis where a value belongs (`[1, 2, ...]`, `"a": ...`), which marks items left out, is removed rather than returned as the string `"..."`, reported as the new repair kind `ellipsis-removed`.
- A value wrapped in a call of one string or number argument, as database shells and JavaScript write it (`ObjectId("5f1")`, `NumberLong(5)`, `ISODate("…")`, `new Date(1)`), reads as that argument, reported as the new repair kind `wrapper-call`.
- A Python tuple where a value belongs (`(1, 2)`) reads as an array, reported as the new repair kind `tuple`.
- New `safeText` feature for text from untrusted sources: pass `{ safeText }` and every decoded key and string loses the characters that hide or forge content (control characters other than tab and line breaks, bidirectional overrides and isolates, zero-width and other invisible formatting), with a lone surrogate replaced by U+FFFD, on every route including repaired text, stream values, decoded fragments and views. Keys that differ by U+2065 stay distinct. Each change is reported as `unsafe-text` with its path. Off by default; callers who do not import it ship none of it.
- New `keepScriptEscapes` option: JavaScript string escapes JSON lacks (`\x41`, `\v`, `\0`, a backslash before a line break) stay as written, backslash included, instead of being decoded, so no hidden control or NUL reaches the value; `repair` keeps its output valid JSON. Off by default.
- Code a model wrote as a Markdown fence where a value belongs is read as that value: `{"code": ```py\nx=1\n```}` reads as `{"code": "x=1"}`, the language line and closing fence dropped and the code kept as written, backslashes included. Before, its words became members the input never spelled.
- Members written without the surrounding braces are read as one object: `"a": 1, "b": 2` reads as `{"a": 1, "b": 2}`, reported as `missing-brackets`, with a `skip` filter too. Before, the input held no JSON.
- A closer that came too early no longer cuts the value short: a member after the root object's `}` joins that object (`{"a":1}, "b":2}` reads as `{"a": 1, "b": 2}`), items after an array's `]` that end on a `]` join that array (`[{"a":1}], {"b":2}]` reads as `[{"a": 1}, {"b": 2}]`), and a row after a member holding rows joins it (`{"rows":[[1,2]], [3,4]]}` reads as `{"rows": [[1, 2], [3, 4]]}`), each reported as the new repair kind `premature-close`, with a `skip` filter too.
- A key written inside an array no longer turns into items: an array an object member left open closes before it (`{"a": [1, 2, "b": 3}` reads as `{"a": [1, 2], "b": 3}`), and members written inside an array are held by one object (`["a": 1, "b": 2]` reads as `[{"a": 1, "b": 2}]`, reported as the new repair kind `members-in-array`), with a `skip` filter too.
- An object or array written where a key belongs, on the same line, no longer ends the object: `{"a": 1, [2], "b": 3}` reads as `{"a": 1, "b": 3}` with the keyless value reported as `dropped-member`, as a keyless number already was. Before, every member after it was lost while the result read as a success. After a line break it still starts the next record, as a JSONL record cut short does.
- A string the input ends inside, right before a closer it never opened, ends before that closer: `["hello]` reads as `["hello"]`, as a stream already showed it while more might follow.

- A number the end of input cuts right after its decimal point (`[1, 0.`, `{"a": -10.`, a lone `0.`) is now read as that number, marked as cut, instead of being dropped; the same text with anything after it was already read that way. A number written with a trailing decimal point (`5.`, `1.e2`) now reports its own repair kind `trailing-dot-number`, the counterpart of `leading-dot-number`, instead of the catch-all `invalid-number`, so it can be allowed or refused on its own.
- Literal values in the spellings printers and models really write are read as values inside JSON: Python's `None`, `nan` and `inf`, C's `nan`, `inf` and `-nan(ind)`, older Microsoft C runtimes' `1.#INF00`, `-1.#IND00` and `1.#QNAN0`, Go's `+Inf`, Ruby's and Lua's `nil`, YAML's `~`, `.nan` and `.inf`, and `∞`, in any letter case, with a sign on NaN and infinity (`-inf`). A literal the end of input cut short (`tru`, `nul`, `fals`, `Infi`, `undef`) now shows as the value it spells, with the new cut kind `literal` keeping its spelling, and `repair` writes it whole; shorter cuts (`tr`) are still held back, a lone cut word at the top level still finds no JSON, and a short form the input finished (`[tru, 1]`) stays text. The repair kind `js-literal` is renamed `non-json-literal`, since it now covers more than JavaScript's spellings.

- Fixed: a double quote inside a string value followed by a word (`{"t": "He said "no"."}`) no longer ends the string. It used to split the text into members or items the input never spelled (`{"t":"He said ","no":"."}`), reported as a clean parse; the quote now stays text, in both packages and on every route. A missing comma (`{"a":"x" "b":1}`) still separates the values. While streaming, a string whose last received character is a closing quote stays open in views until the next character shows what follows it, so a field can read as still being written for one more chunk.

- Streams under `maxBuffer` or `maxRetained`, in both packages: a word or number inside a container that is still undecided when its spelling outgrows `maxBuffer` (such as `-Infinity` arriving in pieces) is dropped and reported as `scalar-cut`, and the stream goes on; it used to fail the whole call. A key the retained bound cut is never named in a later path (it used to appear as `""` or as the whole oversized key), and a root after a cut key no longer inherits that cut. A string the bound dropped at the end is cut `discarded`, not `string`. An unselected member is never reported as `retained-cut`, since nothing of it was kept. Rust: these streams now run on the push reader too, and a selected root that fits the bound exactly is no longer dropped.
- Streams: a `maxErrors` stop inside a bare word holding malformed bytes is delivered on the feed that decides it, with the word kept as cut text, as `parse` returns it; it used to wait for `end()` and drop the word. A stop after a doubled colon (`{"a"::`) now names the member whose value is missing in its `cut`.
- Fragment streams under `maxRetained`, in both packages: a key, an unselected value or a doubtful quote's unread tail that outgrows the bound no longer fails the whole stream; the member is cut and reported as `retained-cut` (a doubtful tail is bounded by `maxBuffer` instead), and later records arrive. With `failFast`, a doubtful quote's tail past `maxBuffer` stops at the first character past the bound, the same at every chunk split, instead of reading the rest of the chunk first. Rust: fragment streams, decoded and source, now run on the push reader; source fragments hand out a pending token's spelling as it arrives, and a refused root's fragments no longer end with an `end` that claims a finished value.

- Shape summaries: `shape(input)` returns the paths, JSON types, counts and string and array length ranges of everything in the input, summarising exactly the values `parseMany` delivers with the same options, bounded by `maxPaths` (default 256) with what it left out counted. JSONL records fold into one shape, and damaged input is summarised as far as it reads; with `diagnostics` the summary says how much recovery it needed (`damage`: repair and refusal counts, lowest confidence). `shapeAccumulator` summarises a stream item by item as values arrive (Rust: `AzaJsonShape::new` and `add`), `mergeShapes` combines separate summaries and `shapeToJsonSchema` exports one as a JSON Schema; each is its own import. Rust: `AzaJsonParser::shape` behind the `shape` cargo feature, read in place through `AzaJsonShapeNode`.
- Structural search in both packages: `keyMatch({ contains | prefix | suffix })` selects members by part of their key and `valueMatch({ equals | contains | prefix | suffix })` ends a path to select scalars by their text, each match with its path. A value-matched match is held until its scalar completes, so a stream never shows text that later fails the test. Both are imported, so exact-key selection ships no text matching. Rust: `AzaJsonPathSegment::KeyPattern` and `AzaJsonPathSegment::ValueTest`.
- Streams release consumed input in batches (after 4096 units or 64 chunks, or sooner near `maxBuffer`) instead of after every chunk, in both packages: Rust streams fed 16-byte chunks run about 24% fewer instructions and 18% fewer cycles. Saved positions are completed from the input still held, so a refusal or report context in a stream can quote more of the surrounding source than before; positions, lines and columns are unchanged.

- `normalize` with `fields` builds the output object in the declared field order; it was reversed. Rust normalization reports a `select` change wherever a value moved, including fields read through a removed wrapper and array items, as TypeScript does; naming the canonical field in `from` is no longer reported, and `first`/`collect` leave selection to their alternatives.

- Native/WASM whole-input operations can use the shared `auto`/`cooperative` host scheduler alongside source streams, preserving selected outcomes, cancellation reasons and available recovery without another executor or recovery fallback.

- Native/WASM streams publish partial previews through the shared cadence controls without repeating completed values. Shared snapshots preserve held readings, freeze only completed data branches, honor `unfrozenSharedView`, and reuse readings when no input changes.

- Native/WASM source streams honor `streamPacing` host-work settings through the shared transport, preserving unfinished scalar recovery when host scheduling fails.

- Native/WASM manual streams deliver requested summaries through their owning pull cursor after buffered results and terminal failures, without eager draining or a separate unread queue.

- Streaming snapshots clear a completed quoted token's wait state, so a following container gap is reported as `between` rather than a missing item.

- Native/WASM manual fragment streams apply unread limits to whole scalar occurrences, preserving queued pieces and counting each discarded occurrence once.

- Returning or throwing into a manual stream drain before its first pull closes the stream and releases pending input and unread deliveries, including terminal queues.

- Standalone native/WASM adapters support pull sources through the shared source transport, retaining failed recovery, selected scalar fragments, requested views and summaries.

- Cancelling a selected pull stream after one match preserves the remaining built matches from that root, their completion and requested diagnostics, without repeating the delivered match.

- Pull streams preserve typed or thrown parser-cleanup failures through terminal iteration and repeated `close()` calls, release the parser once, and still attempt independent source cleanup. Pull-stream bundles include this cleanup handling; selected streams also retain the unread-match recovery state required to prevent data loss.

- Native/WASM carrier ladders load fallback engines only when needed, expose carrier demotion, retry pure whole calls after transport failures, and preserve a stream's original engine after input begins. Deno retains its FFI and Node-API routes with WASM fallback; hosts without native discovery use WASM directly.

- Native async calls return typed signal and cleanup failures instead of rejected promises, preserve completed results when listener cleanup fails, and keep `parseMany` outcomes in their array envelope after closure.
- Controlled FFI calls accept an omitted abort signal without allocating a cancellation handle; Deno's background executor preserves the same results with or without that signal.

- Native and WASM shared previews preserve signed-zero corrections and deeply nested values without exhausting the JavaScript stack; unchanged branches retain their identity.

- Native and WASM shared snapshots retain source completion and limit metadata beside recovered values on failure.

- Streams recover bounded root numbers independently of their source length and drop unavailable root scalars without closing the stream, including exact values whose conversion expands beyond fitting source storage. Later records still recover, and retained cuts keep their original positions even with diagnostics off.

- Dropped roots retract their own repairs before reporting the loss, so their conversion cannot reduce a later record's confidence or change its report across chunk boundaries.

- Radix-number streams preserve small hexadecimal, binary and octal magnitudes and exactly representable large integers after source spelling exceeds retained storage. Unavailable exact values are dropped whole while later members and records continue recovering.

- Streams preserve literal values across oversized trailing layout under a retained bound and continue recovering later fields and records. If later text makes discarded layout part of a word, the whole member is reported as lost instead of inventing a literal. Unfinished literal prefixes remain missing at EOF; decoded unquoted strings still leave incrementally before the source bound applies.

- Decoded scalar fragments recover small decimals after numeric source exceeds the retained bound and continue after unavailable numeric content; complete caller chunks follow the same source bound as split input. Rust fragment reports exclude repairs from earlier roots that emitted no fragments.

- Whole-value selection preserves small numbers and later matches after oversized source, drops unavailable strings and words before publishing placeholders, and refunds replaced matches instead of charging retired content against later values.

- Ordinary value streams recover small decimal values from oversized numeric source without retaining that source or losing later records; exact spellings that do not fit remain reported cuts. Rust keeps undecided numeric separators in input carry so a later word suffix cannot rewind into released source.

- Stream previews distinguish discarded unfinished source with `cut.kind: "discarded"` and a retained-cut marker, keeping the missing field absent instead of presenting empty source as intact.

- Explicit numeric normalization accepts complete nonstandard decimal, radix and digit-separated spellings in TypeScript and Rust, preserving exact magnitudes, negative zero and failed source values.

- TypeScript numeric normalization reuses native radix validation and rounding instead of scanning and converting the same magnitude again.

- Ordinary streams keep later members and records after discarding an oversized unquoted string under a retained bound with `failFast: false`; the existing limit metadata reports the lost member.

- WASI wrapper builds use the platform standard library; freestanding WASM keeps its allocator and panic handler.

- TypeScript builds issue paths only for the outcome's first refusal and retained report entries; omitted detail keeps its error totals without extra path walks.

### Added

- The README and coding-agent guide explain changed-value transfer, native server integration, direct rendering and normalization result shapes.

- TypeScript transfer text comparisons yield through the shared cooperative scheduler, allowing queued cancellation to close the producer before a correction is published.

- Transfer text corrections compare retained edges in native blocks while preserving resumable UTF-16 boundaries.

- Closing a transfer encoder discards pending source results before inspecting their values, preventing late results from recreating released state.

- Closed and completed stream handles release their internal execution frames, preventing Bun from retaining an obsolete packet while preserving recovery, cleanup acknowledgement and native async disposal.

- TypeScript transfer matches fresh equal subtrees by content, reusing their member layout and scalar payloads while preserving requested object identities.

- Transfer text corrections retain unchanged intervals across beginning, middle and separated edits in both languages, using one corrected wire format without support for its unreleased predecessor. JavaScript single edits avoid the parts array and join needed for multiple edits.

- TypeScript transfer reuses prior scalar payloads across renamed fields, shifted arrays and newly allocated subtrees without changing the wire protocol.

- Transfer receipt uses readonly native containers so ordinary values support structured cloning without proxy errors.

- Transfer copies preserve independent nested containers while retaining aliases and cycles inside each copied value.

- Transfer encoders forward materialized frames without parser checkpoint slicing, avoiding redundant byte views and network-body deliveries without changing wire bytes.

- Transfer recipes cover native Bun and Node HTTP, Elysia, Hono and Fastify using their native response-body interfaces and per-request producers.

- `encodeUpdateBytes` sends recovered updates through native Fetch streams and Node pipelines without handwritten result filtering, keeping backend failures local and releasing pending sources on cancellation.

- Transfer receipt avoids redundant own-element checks on arrays produced by parsing complete JSON frames; change application retains its independent property validation.

- Transfer preserves insertion order when several record members first appear in the same update.

- Transfer uses compact operation tuples and relative paths, avoiding repeated ancestor keys across updates while preserving atomic receipt and held values.

- Transfer suppresses duplicate values from completion-only source changes and preserves changed object member order without retransmitting those values.

- Transfer text patches use native prefix comparison for appended and truncated readings, preserving existing corrections and UTF-16 wire semantics.

- Imported `json` normalization recovers nested encoded values with inner completion and typed failure recovery, while ordinary normalization remains parser-free.

- Normalization ignores inherited completion and conversion flags, preserving held container ownership and preventing inherited metadata from hiding source values.

- Record-entry normalization composes with indexed item rules and scalar text conversion, preserving unfinished values, exact numeric digits, negative zero and detached nested data.

- Explicit `within` numeric eligibility composes with source-specific scaling, alternatives and aggregates, preserving out-of-range input instead of clamping it into another interpretation.

- Declared literal text splitting supports one or several separators, preserves empty entries and whitespace, and carries growing-item completion through later normalization without copying the generated list again.

- Normalization can read shared root metadata from nested wrappers and items with explicit fallback priority, source paths and pending completion. Existing `first` and `collect` rules also compose singleton/list mappings without another option.

- Object normalization can construct declared fields from scalar or indexed array input through existing selectors, while retaining unmapped wrong-shape sources and growing completion.

- Composed normalization preserves whether pending content is usable or withheld, so passing through a container cannot promote an unfinished source number into a completed value. Pending state remains local; transfer still sends values only.

- Scale normalization preserves constant targets and signed endpoints, and avoids false conversion failures when an intermediate ratio overflows but the result is finite.

- Explicit `trim` and locale-independent `lowercase` normalization steps compose with lookups and growing text. Default recovery preserves original text; joined prose keeps string completion without stale array-item paths. Reused rules resolve completion requirements once.

- Normalization rules support reusable `first` alternatives with per-source conversions and `collect` with aggregate conversions. Unusable alternatives retain issues, zero values remain usable, and partial collections can update as inputs arrive.

- Composed collection rules keep completion at the accepted array indexes; conversion-only alternatives inherit their field's source without repeating its name.

- Withheld normalized members keep their open paths through later aliases and array mappings. Available fallback values remain usable without inserting placeholders or confusing own `undefined` with absence.

- Value normalization stops reading aliases after finding its first present source; field and array merges still read every required source.

- Scalar normalization bypasses graph-copy bookkeeping; selected containers still detach live data and preserve aliases.

- Normalized readings can feed another normalization without converting unfinished renamed strings into completed numbers; original source cuts remain available locally.

- `normalize` applies aliases, wrapper removal, array/field merges and scalar conversions through compact rules: object/array kinds are inferred, source keys can be strings, and a single conversion needs no list. Explicit forms remain supported. Source recovery stays unchanged; normalized readings detach selected data, identify open canonical paths and explain mappings or conversion failures. `encodeUpdates` also accepts value-only results for normalized output.

- `encodeUpdates` and `decodeUpdates` transfer changed repaired values as UTF-8, preserving exact numbers and held readings. Parser errors and metadata remain on the backend; failed sources can still supply recovered data. Receipt rejects truncated or repeated frames and retains the last applied update on interruption.

- `liveView` exposes read-only live containers through `current()` without copying or freezing the value tree. `LIVE_PREVIEW` delivers them automatically with growing strings and a distinct `live` tag; use owned or shared snapshots when retaining past states.

- `unfrozenSharedView` skips completed-branch freezing while retaining stable shared snapshots. Callers must keep shared branches read-only; recovery, dangerous-key handling, resource limits and cancellation are unchanged.

- `streamPacing` configures host-work and preview-publication intervals independently, without changing scanner checkpoints or completed results. Concurrent calls honor the smallest active work budget; publication intervals retain one cancellable timer and survive native rounding and delay limits.
- `NETWORK_PREVIEW` coalesces unmarked snapshots for network consumers. UI/default cooperation targets 3 ms of work; UI previews retain their 4 ms interval and network previews use 32 ms. First useful progress and completed results do not wait for that interval.

- `STREAMING_PREVIEW` delivers tagged previews through ordinary stream iteration, including within one large source chunk, without caller polling. Growing strings have `…`, removed when they close; completion and failed recovery remain available. Closed candidates are shown before waiting for more input. Unread previews are superseded rather than queued as completed values.

- **`stringify` writes what it can.** A cycle, accessor, `undefined`, `NaN`, bigint, function or other part JSON cannot spell no longer fails the whole call: it is written as `null` with its key or index kept, and listed in the result's `replaced` with its path and reason. `failFast: true` restores the refusal. Exceeding `maxOutput` still fails.
- **A limit that cuts a value is named on the outcome, even with diagnostics off.** Every recovered value (success, `failure.recovered`, stream item, snapshot) carries `limited` when `maxDepth`, `maxScalar`, `maxBuffer` or `maxRetained` (or the internal cap for an unset one) dropped content from it: one entry per kind with the path and position of the first. Before, such a value read `complete: true` with members silently missing.
- **Read a reply against a schema: `project` and `projectPartial`, which take the schema as is.** A JSON Schema of
  any draft, an OpenAPI or Gemini schema, or a Standard JSON Schema (Zod, ArkType, Valibot) steers
  recovery and never refuses input. `project` returns `parse`'s outcome after the schema repairs
  (`schema-key-alias`, `schema-number-cast`, `schema-extra-key`, `schema-candidate` on by default;
  `schema-key-typo` opt-in), with `fits`, `departures` and `unrecognized` in the report. `projectPartial` shows a
  streamed value as absent, growing or done, and honours `x-atomic` and `x-gate`. Each call is its own
  import, so an app ships only what it calls. Pass an `initParser` handle (`project(schema, input, parser, overrides?)`, `projectPartial(schema, snapshot, parser)`) to read each schema object once across calls; a call without one keeps nothing and reads the schema anew.

### Changed

- Stream cleanup accepts null options and null signals as omitted settings.

- Host-scheduling failures preserve unfinished tokens as cut source text instead of finalizing numeric prefixes into different values.

- Unused network presets no longer retain snapshot setup in Rspack's import-only consumer without package side-effect metadata.

- Preview pacing excludes consumer handling time, so expensive processing of an update does not accelerate the next snapshot.
- Streaming and whole-input async calls share a work-time budget for host yields. Small scanner checkpoints no longer require a host task each; cancellation still checks each checkpoint, and preview delivery keeps its separate cadence.

- Incomplete nodes use normal parse and stream results. The separate `salvage` APIs, their damage types, and the writer-damage presets are removed; unfinished content stays available with completion metadata instead of being dropped.

- **Limits are unset by default and their caps are far above real input.** `maxBuffer`, `maxRetained`, `maxScalar` and `stringify`'s `maxOutput` used to default to 10 MB, 10 MB, 1 KB and 10 MB, which a big normal payload could reach; unset, each now runs at 2^29 units (the largest string Node holds), and `diagnostics` keeps up to 1 000 000 entries per report instead of 1000. `maxDepth` stays 512. A value replaces a cap, any negative value or `Infinity` removes it, and `null` means unset. `maxRetained` no longer follows `maxBuffer`.
- **A stream member past `maxRetained` is dropped, not fatal.** A member that does not fit is dropped whole and reported as `retained-cut`, and later members still recover: `{"big":"…","done":true}` keeps `done`. A root, or one token longer than the whole bound, still stops; `failFast` restores every stop.
- **Unread stream results past `maxRetained` are dropped, not fatal.** Results that earlier `feed()` calls completed and nobody read used to end the stream with `limit-reached` / `unread`; now the oldest go, one non-terminal `unread-dropped` result (with `count`) stands where they were, and the stream continues. Under `fragments` an occurrence goes whole. `failFast` restores the stop.
- **A stream past `maxBuffer` recovers instead of failing.** A quote or line break inside a string whose meaning waits on a later quote is read as part of the string once deciding it would hold more than `maxBuffer`: every character is kept, and the repair `replay-cut` says the other reading (the string ended there) was given up. A top-level bare word held past `maxBuffer` is dropped as `scalar-cut`. `failFast` restores `limit-reached`.
- **A root token past `maxScalar` is cut, not fatal.** A bare word or number still arriving at the end of the buffered input and longer than `maxScalar` is dropped whole (never a prefix, which would be a different value), reported as `scalar-cut` on the next root, and scanning goes on; `failFast` restores `limit-reached`.
- **Nesting past `maxDepth` is cut, not fatal.** The too-deep member or item is dropped whole and reported as the repair `depth-cut` (with its path), and the rest of the value is recovered; the call no longer fails with `limit-reached`. The new `failFast` option (set by `STRICT`) restores the failure.
- **Breaking: every exported type is named `AzaJson` plus its concept** (`Parser` → `AzaJsonParser`,
  `ParseOutcome` → `AzaJsonParseOutcome`, `Value` → `AzaJson`), so the names match the Rust crate and
  never collide with another library's `Parser` or `Result` in the same file. Functions and values
  (`parse`, `auto`, `LLM_BALANCED`) keep their names. `docs/MIGRATION.md` gives the rule and the one exception.
- **`maxErrors` has no limit by default.** Damaged input is no longer stopped after 1000 policy
  errors; set `maxErrors` to stop earlier (`STRICT` still sets 1). Report memory stays bounded by
  `diagnostics({ maxEntries })`.

### Fixed

- Stream views under `select` keep the undecided tail of a string no match shows (a doubtful quote and what follows it, as `',`) in `cut.text`, as they already did for an undecided line break; the tail was dropped.
- Stream views under `skip` no longer show the unfinished source of a skipped value as `cut.text` (an open string's held line, a number or word still being read): content the caller skipped is neither shown nor kept for the cut. The cut still names the path and kind.
- Reports under `skip` no longer list a `duplicate-key` repair for a repeated key the caller skipped: the replaced member was never part of the result, so the default report (selected results and the recovery needed to find them) has nothing to explain and `confidence` no longer drops for it. `diagnostics({ scope: "all" })` still lists it, and with `duplicate-key` recovery switched off the repeat is still refused.
- `skip` no longer splits values joined by a comma into separate roots: `{"a":1,"b":2},{"c":3}` with `skip: [["a"]]` is one array, `[{"b":2},{"c":3}]`, as without `skip`, where `parse` returned only `{"b":2}` and streams two roots. Skipping drops members, never roots; selection and root filters still judge each root alone (TypeScript and Rust).
- Stream views, previews and stopped recoveries show every received byte of an open string as text, including bytes still being judged (a doubtful quote such as `"body',` …, a line break, comma or closer run, a CR before its LF), because the input is most likely correct JSON; a later quote that proves the string ended there revises the view. `cut.text` holds only the bytes not shown. Append-only callers keep reading fragments, which still withhold undecided text. In Rust, `AzaJsonOpenNode::Text` gains `pending`, the received text still being judged, so a display can mark it as unsettled. A string that opened a bracket keeps a line holding only its closers at once instead of waiting for the end of input (TypeScript and Rust).

- **A member dropped by `onDangerousKey: "drop"` no longer changes how the rest of its object reads.** In `{"__proto__":[] , {"a":1}}` the comma that went with the dropped member was forgotten, so the next `{` read as a template marker (`no-json-found`) or as a keyless member the input never wrote (`{"":{"a":1}}`), depending on internal routing. It now closes the object as after any comma.

- **A stream gives the same answer with reporting on or off under `maxRetained`.** A member closed whole and handed to `JSON.parse` was counted as one unit whatever it held, so with reporting off a stream could hold far more than `maxRetained`; it now counts all it holds, and the scanner builds a member that does not fit.
- **A `maxRetained` stop no longer copies the unread rest of the chunk into `cut.text`.** It could carry kilobytes of input the stream never read.
- **UTF-16 and UTF-32 bytes are decoded instead of refused.** Bytes starting with a UTF-16 or UTF-32 byte-order mark returned `unsupported-encoding` and recovered nothing; they now parse like any other input, with positions in bytes of the original input and the mark reported as `bom-removed`. The `unsupported-encoding` failure kind is gone.
- **Schema repairs apply inside `anyOf` and `oneOf`.** `project` chose a union branch only when the value fitted it with no departures, so `{"n":"5"}` against a branch wanting a number at `n` chose none and kept `"5"`. It now chooses the first branch the value fits after the switched-on repairs (number cast, key alias, extra-key drop), so `{"kind":"box","w":"5"}` takes the box branch and `w` becomes `5`.
- **A quoted root on its own line survives the prose after it.** `"x"` followed by a line of text returned `no-json-found` and lost the value; it now returns `"x"`, on every route and chunk split. A quoted string followed by prose on the same line (`"x" and more`) is still a quotation in a sentence, not JSON.
- **A stream delivers a root string as soon as it is decided, even when it spans chunks.** After
  `1\n"x` + `"\ntrue\n-2`, `"x"` and `true` now arrive with the second chunk instead of waiting for
  `end()`, as they already did when the chunk boundary fell elsewhere.
- **`repair` now removes a dropped dangerous member whose value ends the input.** `{"__proto__":1`
  repaired to `{"__proto__":1}`, which parses back with the key the recovery removed, and a cut
  string member (`{"__proto__":"x`) left text that did not parse at all. Both now repair to `{}`.
- **A comma-separated run whose last string the input cut off now says so.** `"ab","cd` returned
  `["ab","cd"]` as `complete: true`; it now reports `complete: false` with the cut string, as
  `["ab","cd` and a lone `"cd` already did.

## 0.1.1 — 2026-10-31

Faster parsing; values, reports and the API are unchanged.

### Changed

- **Long strings no longer slow `parse` down.** Clean or cut-off input whose strings run to
  kilobytes was up to ~8x slower than `JSON.parse`; it now runs at about `JSON.parse` speed
  (measured on Bun 1.4.4).
- **Streams are about 4x faster on records of short fields.** `parseStream` and
  `createStreamParser` hand each container that closed undamaged to `JSON.parse` instead of reading
  it character by character (Bun 1.4.4, 4096-character chunks). Streams with `diagnostics`,
  `select` or `sharedView` still read every character. Stream bundles grow by about 0.9 KB gzip.
- The README lists the gzip bytes each import adds to a bundle.

## 0.1.0 — 2026-10-30

First release. `partial-json-repair` recovers values from damaged or still-streaming JSON, such as
model output, truncated logs and JSON inside prose, and tells you what it changed. The npm package
contains the TypeScript implementation, with zero runtime dependencies; one ESM build runs in Node,
Bun, Deno, browsers and edge runtimes.

### What you get

- **`parse(text)`** returns the first value in the text. It recovers truncated strings, unclosed
  containers, single quotes, comments, unquoted keys, trailing commas, missing commas and quotes,
  values inside prose or code fences, and common JavaScript and Python spellings. Clean input is
  handed to `JSON.parse` wherever that gives the same answer.
- **`parseMany`** returns every value in a text (JSONL, multi-document replies); **`repair`**
  returns the repaired JSON text, splicing your source so untouched parts stay byte-identical;
  **`findJsonSpan`** says where the value sits.
- **Honest results.** Every call returns `{ ok: true, value }` or `{ ok: false, failure }` with
  literal-tagged kinds; nothing throws for anything the input did. Each value carries `complete`,
  and `cut` says where the source stopped. `more: true` warns that another value follows. A failure
  still carries what was recovered.
- **Reports on request.** `diagnostics` lists every repair and refusal with its path and source
  position, plus a `confidence` score; `locations` adds source spans. Optional features are imports,
  so an app that does not use them does not ship them.
- **Streaming.** `parseStream` consumes any async source and honours an abort signal;
  `createStreamParser` gives manual `feed()`/`end()`. Each completed value is delivered exactly
  once, `snapshot()` shows the value being built, and `select` delivers only the paths you name,
  optionally as string fragments while they arrive.
- **Async whole-input calls** from `partial-json-repair/async` run inline, cooperatively or in a
  worker, chosen by an imported `execution` strategy, and can be cancelled.
- **Bytes as input** everywhere, with correct handling of characters split across chunks and of
  malformed UTF-8.
- **Exact numbers.** Integers past 2^53, overflow and underflow come back as `ExactNumber` rather
  than a rounded value; `stringify` writes them back.
- **Control and safety.** Presets (`LLM_BALANCED` default, `LLM_FULL`, `STRICT`, `COMPAT`), per-kind
  `recover` switches, a prototype-pollution policy (`onDangerousKey`), and resource limits
  (`maxBuffer`, `maxDepth`, `maxErrors`, `maxScalar`, `maxRetained`) that fail with
  `limit-reached` instead of crashing.

The same library is also published as `@anizoptera/recover-json`, at the same version. See the
[README](README.md) for usage and limitations, and
[docs/API.md](docs/API.md) for the full
contract.
