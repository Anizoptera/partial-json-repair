# Public API

Recover JSON with simple calls; request reports and selective output only when needed.

This document defines the current API; `README.md` shows the package at work. Unreleased interfaces change to better serve callers; only prior published releases establish compatibility obligations. Examples use caller-provided input and handlers.

## Design

Return explicit outcomes, preserve source content and keep diagnostics optional. Each language uses its own types and chooses the fastest, leanest default for each operation.

Recovery serves the caller's usable data, not standards conformance. JSON and schema specifications and host-parser behavior are reference material, never reasons to discard useful recovery. Explicit caller policies and resource limits still apply; losses and failures remain inspectable, and `repair` produces JSON text for callers that need to pass the result to a JSON reader.

## Rules every call follows

- Simple work needs no setup; reusable configuration does not remove per-call options.
- Repair diagnostics are collected only when requested.
- A call pays only for the capabilities it requests. Streaming, diagnostics, locations
  and selection are each opt-in and each cost something, so a call that asks for none of them must
  take the fastest route available for that set. This binds implementations, not just defaults: a
  whole-input `parse` built on top of the streaming parser would charge every caller for a resumable
  scanner they did not ask for, and is refused however tidy it looks.
- Existing API behavior: expected failures come back as typed values rather than exceptions.
- Compare the same operation on the same input under equivalent explicit settings. Defaults can differ. For example, Rust keeps repeated members by default. Choose `AzaJsonDuplicateKeys::Resolve` for last-value replacement.

Expected failure, recovered data, and optional explanation are different facts; an absent report
must not hide a refusal or stopped scan.

## Public calls

Keep the existing action names. Reporting changes requested output, not the action's name.

- `parse(text)` — the first value in the text; its success says `more: true` when a later value
  follows, without a report, and a requested report lists the later ones in `laterValues`.
  `repair` and `findJsonSpan` say `more` the same way.
- `parseMany(text)` — every JSON value in the text, lazily. A value showing no colon, no quoted
  string inside brackets and no second item (`1`, `"a"`, `[1]`) counts only when it stands alone,
  fills a fence, or sits in a run of values separated by line breaks: `[1]\n[2]` reads both,
  while `[1] [2]` on one line is declined as a citation. Values joined by a comma touching the
  first (`1,2,3`, `{..},\n{..}`) are one array, reported as `missing-brackets`; a list led by such
  a value must stand alone the same way, so `1, 2 and 3` stays prose.
- `repair(text)` — the repaired candidate as JSON text, preserving source spelling where no edit is needed.
- `parseStream(source)` — values as they complete, from a stream of chunks.
- `stringify(value)` — encode recovered values as JSON, including exact numbers.
- `findJsonSpan(text)` — locate the first candidate's source extent; useful for
  source extraction and indexing. Candidacy and boundaries still require scanning.
- `tryParsers(text, parsers, options?)` — supply synchronous callbacks to try in order and return the
  first value accepted by `isResult`. Parser exceptions and rejected values advance; detected Promise
  or thenable results, predicate exceptions, inspection failures and exhaustion return typed failures.
  Callbacks and their property/Promise-construction hooks run as application code in the caller's
  context. The async-result guards catch ordinary mistakes; they do not isolate hostile callbacks or
  guarantee classification of objects deliberately hiding their Promise identity.
- `createMetrics(options?)` — create a caller-owned accounting scope: a configured parser that
  every verb accepts in place of an `initParser` handle and that counts each outcome, with detached
  `read` snapshots and `reset`. It collects diagnostics inside that scope only.

Optional features are values the caller imports and passes under their option key; see
[Optional features](#optional-features). Everything is exported from `partial-json-repair`; the only
other entry is `partial-json-repair/async`.

Import whole-input async work from `partial-json-repair/async`. The entry exports `parseAsync`,
`parseManyAsync`, `repairAsync`, `findJsonSpanAsync`, `initAsyncParser`, and the execution strategies
`auto`, `cooperative` and `worker`. Each async verb returns
the same logical outcome as its synchronous peer and accepts `signal?: AbortSignal`. The async entry
may load scheduling adapters such as the worker; importing the core entry must not load them.

`initAsyncParser(options)` validates configuration once; pass its handle to the same imported verb,
such as `parseAsync(input, parser, overrides?)`, so unrelated operations remain removable.
One operation chooses one execution strategy before consuming input and
keeps it through completion, failure, or cancellation. `execution` is required and takes an imported
strategy, never a string, so an app ships only the strategies it names: without `worker` imported,
no worker code reaches the bundle, and with only `worker` imported, no same-thread engine does. An
omitted default would be referenced by every verb and so ship in every app. `auto` runs small work
inline and the rest cooperatively on the calling thread. A missing or unrecognised strategy throws
the `invalid-options` `TypeError`, whose message names the imports. Automatic worker placement requires measured policy for the host and workload, including
startup and transfer costs; that policy is not established, and will arrive as its own imported
strategy. Pass `{ execution: worker }` when other work keeps the calling thread busy. A forced worker the host cannot start returns
`execution-unavailable` without consuming input.
Execution changes scheduling and placement only, never recovered data or diagnostics.
An abort stops additional scanning at checkpoints; receiving computed recovery can continue until the failed call settles.
Parse, parse-many, repair and span derive from the same resumable operation; cancellation
never turns streamed progress into a second whole-input parse. Cooperative cancellation and host
scheduling are separate: every executor checks one cancellation state at bounded safe points, while
only same-thread work must yield to the host task queue so callbacks can update that state. A worker
whose cancellation arrives through its event loop must keep servicing that channel until an
independently observable cancellation state replaces it.

Synchronous whole-input calls remain direct TypeScript calls and do not accept `signal` or
`execution`. A signal cannot interrupt a same-thread call while it owns the JavaScript thread, so
accepting one would promise cancellation the implementation cannot perform.

```
parse(input)                       no setup; explicit outcome and data
parse(input, options)              one call with explicit options
initParser(options)                validate once; bad options throw here
parse(input, parser, overrides?)   reuse that configuration without importing other operations
```

`initParser` amortizes option validation and selector compilation and returns the parser. Invalid
options are the caller's bug: constructors and verbs validate them before reading input. Invalid
options produce a `TypeError`, with the typed `AzaJsonConfigurationFailure` (`invalid-options`, `field`, `reason`) as
its `cause`. Promise-returning async verbs reject with it; `parseManyAsync` throws when the iterator
is created, before its first pull. The option types are exact, so a key a verb does not
take is a compile error whether it is written inline or passed in a variable; the `TypeError` covers
what types cannot say, such as numeric ranges and options loaded at run time. Every other failure is
a returned result. A parser holds immutable settings; each call or stream owns its mutable state.
`createStreamParser(options)` builds one stream from one configuration. Many streams over the SAME
configuration go through `createStreamParser(parser, streamOptions?)`, which is what that amortisation promises:
one validation and one compiled selector set, shared. That form takes the stream-only options
(`view`, `summary`) because they cannot be settled earlier — `view` decides whether containers are
frozen as they close. It takes ONLY those: a parse option there is refused with `parse-option-on-stream`, never ignored, because the
parse options are already fixed and a dropped one would run the stream under settings nobody chose.
A `fragments` selection is therefore passed to `parseStream` or the free `createStreamParser`; a
parser's selection cannot change per stream.
Rust generic mode types and associated outputs can preserve precise types without a new verb.

### Optional features

A feature whose code most calls do not need is a value the caller imports and passes under its
existing option key. Its code is then reachable only through that import, so an optimized build that
never imports it contains none of it, with no bundler configuration and no import-time work.

| Import | Passed as | Adds |
| --- | --- | --- |
| `diagnostics` | `{ diagnostics }` or `{ diagnostics: diagnostics({ maxEntries?, scope? }) }` | `diagnostics` on both result branches |
| `locations` | `{ locations }` | `span` on every successful whole value |
| `safeText` | `{ safeText }` | Keys and strings without the characters that hide or forge content |
| `select` | `{ select: select(paths, { occurrences?, fragments? }) }` | Matches instead of whole values |
| `decodedFragments` | `{ select: select(paths, { fragments: decodedFragments }) }` on a stream | Decoded scalar contents in bounded pieces |
| `sourceFragments` | `{ select: select(paths, { fragments: sourceFragments }) }` on a stream | Original scalar spelling in bounded pieces |
| `skip` | `{ skip: skip(paths) }` | Named object members are not built |
| `ownedView` | `{ view: ownedView }` on a stream | Independent mutable snapshots |
| `sharedView` | `{ view: sharedView }` on a stream | Read-only snapshots sharing frozen completed branches |
| `liveView` | `{ view: liveView }` on a stream | Read-only changing containers through `current()` |
| `LIVE_PREVIEW` | Stream options | Automatic live readings, with completion separate from content |

- The option key keeps its name; only its value changes. A feature value is the feature itself, or
  the feature called with its settings. Settings travel with the feature, because a setting for a
  feature that is not loaded would type-check and do nothing.
- `maxEntries` (default 1 000 000, far above what a large damaged document produces) caps the entries one report retains; `entriesComplete` says whether
  that cap left any out. `scope: "all"` also audits skipped and unselected content; the default
  covers the selected results and the recovery needed to find them.
- `select` and `skip` are factories because their paths are compiled behind the import; a path that
  cannot be compiled throws the configuration `TypeError` at the factory call. `skip` is its own
  value so a skip-only call needs no selection.
- `fragments` is stream-only: a selection built with `fragments: decodedFragments` is accepted by
  the free `parseStream` and `createStreamParser`, and refused at compile time by the one-shot verbs
  and at run time with `fragments-stream`. Streams built from reusable configuration keep its
  selection, which cannot change per stream.
- Views are imported values so a stream without snapshots retains no snapshot implementation;
  select the required ownership through `ownedView` or `sharedView`, never a string option.
- `locations` is its own feature, never a report setting, so a caller who wants spans pays for no
  report.
- `safeText` is for text from an untrusted source that a caller shows or stores. Every decoded key and string, on every route (values, `repair` text, stream values, decoded fragments, every view), loses C0 controls but tab and line breaks, DEL and C1 controls, the soft hyphen, zero-width spaces, joiners and directional marks (U+200B-U+200F), bidirectional overrides and isolates (U+202A-U+202E, U+2066-U+2069), the word joiner and invisible operators (U+2060-U+2064) and the byte order mark; a lone surrogate becomes U+FFFD. Each changed key or string is reported once as `unsafe-text` at its path, and the cleaning runs before key policy reads a key. It is opt-in because the built-in parser reads clean text without visiting each character, and the check costs a pass over the input; text holding nothing to clean still takes the built-in route. Source fragments deliver the source as spelled and are not cleaned.
- Passing `true` where a feature belongs is a compile error, and at run time a `TypeError` whose
  message names the import to use and whose `cause` is the typed `invalid-options` reason.
- `exactNumbers`, `keepScriptEscapes`, `cutSuffix`, `builtinParsers`, `recover`, the limits and the root filters stay plain
  options: each is a branch inside code that default parsing needs anyway, so an import would remove
  nothing.
- `keepScriptEscapes: true` keeps the JavaScript string escapes JSON lacks (`\x41`, `\v`, `\0`, a backslash before a line break) as their source text, backslash included, instead of decoding them, on every route; each is reported as an invalid escape, and `repair` writes the backslash escaped, so its text still parses to the same value. Beside `safeText`, it serves untrusted text where a decoded NUL or control must never appear, while keeping what the writer spelled.
- Worker execution rebuilds each feature from a serialisable descriptor it carries, so the async
  entry accepts the same values.
- A later native engine arrives the same way, as an imported value from its own entry; adding it
  breaks no caller.

Handing a source to the transport and feeding chunks by hand are different jobs, so they have
different verbs and neither is a spelling of the other. `parseStream(source, options?)` is the
transport; `parseStream(source, parser, streamOptions?)` reuses validated configuration through the
same imported verb, so unrelated operations remain removable. `createStreamParser(parser, streamOptions?)` is for the caller who owns the chunk boundaries
and drives `feed`/`end` themselves. Both transport doors run one `drive`, which is why cancellation,
cleanup and the terminal-item rules cannot differ between them.

The transport doors carry `snapshot()` when `view` was requested, because the caller rendering
partial JSON as it arrives needs the stream and the view together, and holding the parser separately
to get one is what made them re-drive the transport by hand.

### Results

Keep status outside parsed data so one `ok` check distinguishes success from failure.
Typed failure values need no `Error` subclass, identity helper, or dependency.

<!-- not-compiled -->
```ts
type AzaJsonResult<T, F> =
  { readonly ok: true; readonly value: T } | { readonly ok: false; readonly failure: F };

type AzaJsonCut = {
  readonly path: AzaJsonSourcePath;
  readonly kind: "string" | "number" | "missing" | "discarded" | "between" | "literal";
  readonly text?: string;
};
type AzaJsonCompletion =
  | { readonly complete: true; readonly cut?: undefined }
  | { readonly complete: false; readonly cut: AzaJsonCut };

type AzaJsonRecovery<T> = { readonly value: T } & AzaJsonCompletion;

type MaybeReported<T, F> = AzaJsonResult<T, F> & {
  readonly diagnostics?: AzaJsonDiagnostics;
};
type AzaJsonReported<T, F> = AzaJsonResult<T, F> & { readonly diagnostics: AzaJsonDiagnostics };
```

Parsing `{"ok":false}` succeeds with that object in `value`. Success requires `value`, even when
it is null or a supported undefined value. Failure may carry `recovered: { value, complete, cut? }`;
omitting `recovered` means nothing was recovered. Partial data never occupies the success field.

### Completion and the cut

Recovered values and repaired text carry `complete` and, exactly when `complete` is false, `cut`:
successes of `parse`, `repair` and `parseMany`, retained stream values, snapshots, and
`failure.recovered`. Incomplete recovery may accompany success or failure; inspect `ok` separately
to distinguish accepted recovery from refusal or stopped processing.

The same records carry `limited` when a limit cut content the caller receives: `depth-cut`, `scalar-cut`, `replay-cut` or `retained-cut`, one entry per kind with the `path` and `at` of its first occurrence, with or without `diagnostics`. Without it, a value that lost members to a limit (or to the internal cap standing in for an unset one) would read `ok: true, complete: true` exactly like intact input. `complete` still describes the source only. Totals and every occurrence are the report's job. A cut inside unselected input is not listed, and a selected match lists only the cuts at or below its path. A root token dropped whole has no outcome of its own, so its `scalar-cut` is listed on the next value, where its report entry lands too.

- **One cut per value.** Text is written front to back, so the cut is at the end, and every container
  on `cut.path` may be missing later items.
- **`path` names an item only when the source made it addressable.** An array index or a complete
  key names that item: `[1, tr` gives `{ path: [1], kind: "missing" }`, and `{"a":1,"b":` gives
  `{ path: ["b"], kind: "missing" }`. Input ending inside a key names no item: `{"a":1,"ke` gives
  `{ path: [], kind: "between", text: '"ke' }`. A key is never invented.
- **`kind`**: `string`, the string at `path` was still arriving and holds every character written,
  quoted or not (`{"status": complet`, and `01`, which is kept as its text);
  `number`, a number cut where it is already a valid token, which may be short; `literal`, a literal
  cut short of every form it is written in, but long enough to name one value (`tru`, `nul`, `fals`,
  `Infi`, `undef`), is in the value as that literal and `text` holds its spelling; `missing`, the item
  at `path` was started but is not in the value (an unfinished number such as `1e`, `-` or a trailing
  digit separator in any radix, a shorter prefix of a literal such as `tr`, another word that may
  still become a value, a member whose value never arrived);
  `discarded`, the item is still missing and its unfinished source spelling was discarded under a storage bound, so `text` is unavailable;
  `between`, the source ended between
  items of the container at `path`, and nothing it wrote was dropped. A complete literal the end
  touched (`[1, true`) counts as finished, so its cut is `between`: no continuation extends `true`.
- **`text`** is the unfinished token the value leaves out or, for `literal`, completes (`tru`, `"ke`, `\u00`), never a delimiter
  or whitespace, and is absent when there is none. An incomplete escape is never placed in a value;
  it is in `text`.
  Selection preserves this text too while it fits the caller's bound. When retained source is discarded, `kind: "discarded"` identifies the loss and `limited` names its path; recovery continues unless `failFast` was requested. Skipping a value does not authorize silently dropping its cut metadata.
- **A consumer's test**: a path that prefixes `cut.path` identifies the source occurrence still
  being extended. A closed occurrence is not final membership: later duplicate keys or ancestors
  may replace it. Final selected matches wait for their root to complete.
- **`cutSuffix`** (`true` for `…`, or a string) is appended to a cut string, and only to a cut string:
  never to a number, which would become a string, and never as a placeholder for a missing item.
  It is applied at one point per route, so the value is the same through `parse`, a stream's final
  item, a snapshot (the copy, never the live tree), `repair()` text (escaped inside the literal) and
  the last `data` fragment. Off by default, because a suffix is text the source never wrote.
- The value is never changed to mark a cut unless `cutSuffix` asks for it.

Diagnostics are optional on either outcome. Turning them on does not change the success check
or move the data. The outer object needs no tree copy, report arrays, or confidence calculation.
`readonly` helps TypeScript callers; it does not protect live parser state at runtime.

```ts
import { parse } from "partial-json-repair";

const result = parse(text);
if (result.ok) {
  useValue(result.value);
} else {
  handleFailure(result.failure);
}
```

`AzaJson` includes every supported recovered type, including exact numbers. Parsing does not validate
an application type: no unchecked `parse<T>()`. `AzaJsonResult<T, F>` describes the container only.

Stream failures preserve the source's cause or abort reason as `unknown`. A source failure may
carry the unfinished recovered prefix, but never repeats delivered values. Expose only failures
an operation can encounter; configuration, parsing, streaming, and manual feeding need distinct unions.

Branch on `failure.kind`, not message text. Format messages when needed; refused input does not
require a stack trace. Transport must handle causes, exact numbers, and JavaScript-only values
explicitly; wrapping them in an object does not make them serializable.

### Call results and selection

`AzaJsonInput` is `string | Uint8Array`; `AzaJson` is the recovered value domain, not a caller-supplied type.
An absent `select` returns whole values. A present `select` returns matches, including for `[]`.
A match carries its value WHOLE: selecting a container gives everything beneath it, to any depth.
Only what lies outside every match goes unbuilt.
Passing an `AzaJsonParser` to the same imported verb reuses its validated settings and compiled selectors;
the table names each operation once because its recovery behavior is unchanged.

| Call | Without `select` | With `select` |
| --- | --- | --- |
| `parse(input, options?)` | `AzaJsonResult<AzaJson, AzaJsonParseFailure>` | `AzaJsonResult<readonly AzaJsonMatch<AzaJson>[], AzaJsonParseFailure>` |
| `repair(input, options?)` | `AzaJsonResult<string, AzaJsonRepairFailure>` | `AzaJsonResult<readonly AzaJsonMatch<string>[], AzaJsonRepairFailure>` |
| `findJsonSpan(input, options?)` | `AzaJsonResult<AzaJsonSpan, AzaJsonParseFailure>` | `AzaJsonResult<readonly AzaJsonMatch<AzaJsonSpan>[], AzaJsonParseFailure>` |
| `parseMany(input, options?)` | iterator of value results | iterator of match results |
| `parseStream(source, options?)` | async iterator of value results | async iterator of match results |
| `initParser(options?)` | validated `AzaJsonParser` configuration | selection reflected in calls using that handle |
| `createStreamParser(options?)` | `AzaJsonStreamParser` | same, with selection reflected in drain results |
| `stringify(value, options?)` | `AzaJsonStringifyResult` | selection is not an encoding option |

The async entry preserves those payload shapes while making progress and cancellation explicit:

| Call | Result |
| --- | --- |
| `parseAsync(input, options)` | `Promise` of the corresponding `parse` result |
| `repairAsync(input, options)` | `Promise` of the corresponding `repair` result |
| `findJsonSpanAsync(input, options)` | `Promise` of the corresponding `findJsonSpan` result |
| `parseManyAsync(input, options)` | async iterator of the corresponding `parseMany` results; invalid options throw at the call |
| `initAsyncParser(options)` | `AzaJsonAsyncParser`, synchronously |

`options` always holds `execution`; a configured parser holds it instead, and its per-call overrides
may replace it. `execution` belongs to async configuration and per-call async options. A constructor `signal`
cancels current and future operations on that parser; a per-call signal cancels only that call.
Local cancellation cannot bypass task cancellation. The first observed reason wins; when both
signals are already aborted at the call, the task reason wins. Operation subscriptions are released
on settlement. `close()` prevents new calls; cancel the task to stop running calls.

```ts
type AzaJsonSourcePath = readonly (string | number)[];
type AzaJsonPosition = {
  readonly offset: number;
  readonly unit: "utf16" | "byte";
  readonly chunk?: number;
};
type AzaJsonSpan = { readonly start: AzaJsonPosition; readonly end: AzaJsonPosition }; // half-open
type AzaJsonMatch<T> = {
  readonly value: T;
  readonly path: AzaJsonSourcePath;
  readonly valueIndex: number;
  readonly span: AzaJsonSpan;
  readonly selectors: readonly number[];
};
```

`valueIndex` counts recognized roots, including refused roots, from zero. Selector indexes refer
to the supplied list. Concrete output paths contain only keys and indexes, never wildcards.
Whole-value results add `span` only with the `locations` feature; diagnostics carry their own positions.
Optional report and location fields stay outside `value` on both branches where applicable.

### Configured reporting

Reaching the report is one option, not a second verb:

```ts
import { diagnostics, initParser, parse } from "partial-json-repair";

const p = initParser({ diagnostics });
const r = parse(text, p);
if (r.ok) console.log(r.value);
else console.error(r.failure);
console.log(r.diagnostics.repairs, r.diagnostics.confidence);
```

In Rust, enable the `report` Cargo feature and request a report on the parser. The feature alone leaves reporting off.

```rust
use partial_json_repair::{AzaJsonDiagnosticsMode, AzaJsonParser};

let parser = AzaJsonParser { diagnostics: AzaJsonDiagnosticsMode::On, ..Default::default() };
let result = parser.parse("[1,]").unwrap();
let report = result.diagnostics.expect("requested above");
assert!(!report.repairs.is_empty());
```

Use struct update syntax to change just the settings you need. Rust checks the field types at compile time. TypeScript's `initParser` validates settings at runtime.

The same Rust parser type accepts settings from native code and bindings. `AzaJsonOutcome` carries optional diagnostics on success and failure so a caller can select reporting at runtime. Failure still carries available recovery when reporting is off.

Use `AzaJsonDiagnosticsMode::Off` for ordinary calls. With `report` enabled, `On` describes the result and `All` also audits skipped content. These are opaque values. Inspect them with `reporting()` and `audits()`.

Rust's optional `report.schema` is boxed so enabling schema support does not place its vectors inline in ordinary reports. Field access borrows through the box; use `*details` to move the complete schema report out when a by-value `AzaJsonSchemaReport` is needed.

Use one `diagnostics` feature for repairs, errors, and confidence so callers need not coordinate
separate report switches. Scan limits, policy checks, refusals and their positions still run when
reports are off: a `policy-refused` failure, or `limit-reached` under `failFast`, carries its `issue` or `at`
with line, column and context.

### Caller-owned metrics

`createMetrics(options?)` validates parse options once and returns a mutable accounting scope: a configured parser with `read` and `reset`. It
always reads a report, so passing `diagnostics` throws `metrics-report` instead of being overridden.
Every verb given the scope (`parse(text, measured)`, `parseMany`, `repair`, `findJsonSpan`,
`parseStream(source, measured)`, `createStreamParser(measured)`) accumulates outcome counts and repair counts
keyed by `AzaJsonRepairKind`; `security.blockedKeys` counts blocked occurrences per dangerous key, dropped
or refused with the document under `reject`, one entry per configured key, so it cannot grow with
the input (a null-prototype record, so `__proto__` is an ordinary entry). `read(reset?)` returns
detached nested records, and `reset()` begins a new interval without changing an active stream.

`parseDuration` is the elapsed time of the last consumed parse or stream drain. Retained-input peak
and compaction counts come from the stream scanner's cursor; buffer refusals come from its typed
terminal outcome. Metrics expose no engine counters because automatic routing is intentionally
invisible. The ordinary parser has no counter owner, and a supported bundler drops the metrics
module when its export is unused.

Rust's caller-owned `AzaJsonMetrics` records outcomes with requested diagnostics. Repair and blocked-key totals remain exact after `max_diagnostics` omits detail; `entries_complete` describes stored entries, not total-count accuracy. `new`, `default` and `reset` start an empty, complete interval. Blocked-key summary storage has one counter per configured name, never one entry per occurrence.

Rust manual streams collect buffer statistics only after `with_buffer_metrics()`. `buffer_metrics()` then reports current and peak retained input bytes and the number of releases that removed retained input. They include the chunk being drained, which a stream copies into its buffer and releases as roots complete; they exclude recovered values, allocation headroom and caller-held snapshots; they measure carry storage, not process memory. Statistics survive end, failure and close, where current retained bytes become zero.

Set `objectOnly` / `object_only` to accept only object roots. `requiredKeys` / `required_keys`
also requires every named own key, so inherited JavaScript properties never qualify. Every verb
skips earlier candidates in source order: single-result verbs use the first match and multi-result
verbs yield every match. Exhaustion after candidates is `no-match`, with the required keys and the
first object candidate when one was available; refusal and resource failures still take precedence.
Source occurrences and scalar fragments cannot be combined with root filters, because both deliver
a match before its root closes and a filter accepts the root only once it has. Any verb given
`select(paths, { occurrences: true })` with `objectOnly` or a non-empty `requiredKeys` throws
`invalid-options` with reason `root-filter`, and so does a stream given a `fragments` selection with
them; final matches combine freely.

### The same actions everywhere

Rust uses `parse`, `parse_many`, `repair`, `parse_stream`, and `find_json_span`. Keep the same
actions, plus `stringify` for encoding recovered values, but use Rust's naming, `Result`,
ownership, and iterator conventions.

Native and WASM adapters preserve behavior, not JavaScript signatures. Reuse configuration and
batch results to reduce crossings. Define handle lifetime, buffer ownership, release, and typed
failure before fixing a binary boundary; byte ranges alone do not specify an incremental parser.

### Names

One table for both languages; code in either follows it, and nothing else restates it.

**Rule.** Every exported type, trait, interface and derive is `AzaJson` plus its concept
(`AzaJsonParser`: "Aza's JSON parser"). Functions, values, enum variants, fields and modules keep
plain names. Why: the brand shows at sight, and a generic noun (`Parser`, `Error`, `Result`) would
collide with another library's export in the same file; the `Json` part keeps every name readable on
its own, so there is no exception to remember. The recovered value itself is `AzaJson`, because the
value IS recovered JSON.

**Verbs** (plain, one canonical name per action; aliases only where an ecosystem standardised one):

| Action | TypeScript | Rust | Aliases |
|---|---|---|---|
| recover one value | `parse` | `parse` | |
| recover every root | `parseMany` | `parse_many` | |
| repaired JSON text | `repair` | `repair` | |
| where the JSON is | `findJsonSpan` | `find_json_span` | |
| encode a value | `stringify` | `stringify` | |
| first parser that accepts | `tryParsers` | `try_parsers` | |
| read against a declared shape | `project` | `project`, `project_with(&schema)` | |
| convert into a serde type | — (no serde) | `parse_typed` | `from_str`, `from_slice`, `from_reader` |
| stream | `createStreamParser`, `parseStream` | `AzaJsonStreamParser::new`, `parse_stream`, `parse_stream_async` | |

`project` and `parse_typed` are separate verbs on purpose: a type often implements both
`AzaJsonRecover` and `Deserialize`, and choosing by trait would change defaults, repairs and error
lists when a derive or feature is added.

`from_str`, `from_slice` and `from_reader` keep serde_json's promise: strict JSON, whole input. A repair, prose or a second value returns `AzaJsonTypedFailure::NotStrict` with the recovered value and the first repair's kind and path, so code that swaps serde_json imports never accepts damaged input silently. `parse_typed` accepts the same input; ask for a report to see what changed. Both allow whitespace, a byte-order mark (UTF-16 and UTF-32 bytes included) and duplicate keys. No Rust string holds an unpaired surrogate: the strict calls refuse one with `AzaJsonTypedFailure::Conversion`, which keeps the value, and `parse_typed` replaces it and lists its path in `replaced`.

Rust typed readers keep the original I/O error and any available recovery, including completion and requested diagnostics. `from_reader` retains the first recovered value; `records` retains its undelivered record and never repeats records already returned. A failed read never returns an ordinary typed success.

Rust `records` positions are absolute byte offsets in the reader, including requested diagnostics; internal read-block boundaries are not caller-visible chunks. Offset tracking must not retain a history of reads.

**TypeScript types.** Every exported type takes the prefix and keeps its concept:
`X` → `AzaJsonX` for `AbortedFailure`, `AsyncExecution`, `AsyncFailure`, `AsyncOptions`,
`AsyncOverrides`, `AsyncParser`, `AsyncRepairFailure`, `AutoExecution`, `BigIntConversionFailure`,
`ChunkSource`, `CleanupFailure`, `CloseFailure`, `Completed`, `Completion`, `ConfigurationFailure`,
`CooperativeExecution`, `CustomParser`, `Cut`, `CutKind`, `DangerousKeyPolicy`,
`DecodedFragmentsFeature`, `Diagnostics`, `DiagnosticsFeature`, `DiagnosticsSettings`,
`EncodingFailure`, `ErrorKind`, `ExactNumber`, `ExecutionUnavailableFailure`, `FailureKind`, `Fragment`, `Input`,
`LocationsFeature`, `ManyOutcome`, `Match`, `MetricsParser`, `NonJsonValueFailure`,
`NumberConversionFailure`, `ParsedStream`, `ParseError`, `ParseFailure`, `ParseMetrics`,
`ParseOutcome`, `Parser`, `ParserClosedFailure`, `ParserOptions`, `ParserSettings`, `PathSegment`,
`Position`, `Recovery`, `Repair`, `RepairFailure`, `RepairKind`, `RepairOutcome`, `Reportable`,
`Reported`, `Result`, `SchedulingFailure`, `Selected`, `SelectFeature`, `SelectorPath`,
`SelectSettings`, `Shaped`, `SignalFailure`, `SkipFeature`, `Snapshot`, `SnapshotFailure`,
`SnapshotResult`, `SourceFragment`, `SourceFragmentsFeature`, `SourcePath`, `Span`, `SpanOutcome`,
`StopSignal`, `StreamFailure`, `StreamItem`, `StreamOnlyOptions`, `StreamOptions`, `StreamParser`,
`StreamParserOptions`, `StreamSummary`, `StringifyOptions`, `SwitchableRepair`,
`TryParsersFailure`, `TryParsersOptions`, `ViewFeature`, `ViewMode`, `WorkerExecution`.
One exception to "keep the concept": `Value` → `AzaJson`, the same name as Rust's value.
Values (`auto`, `diagnostics`, `LLM_BALANCED`, `ANY`, …) and functions keep their names.

**Rust types.** Concepts shared with TypeScript take the same name as there (`Parser` →
`AzaJsonParser`, `Diagnostics` → `AzaJsonDiagnostics`, `Value` → `AzaJson`, `Span` → `AzaJsonSpan`, and so on
for `DangerousKeyPolicy`, `Fragment`, `Match`, `ParseError`, `ParseFailure`, `PathSegment`,
`Position`, `Repair`, `RepairKind`, `SelectorPath`, `SourcePath`,
`StreamFailure`, `StreamItem`, `StreamParser`, `StreamSummary`, `StringifyOptions`,
`SwitchableRepair`, `EncodingFailure`, `ErrorKind`, `Snapshot`, `CustomParser`, `TryParsersFailure`). Rust-only concepts take the prefix the same way: `AsInput`, `Input`, `JsonString` →
`AzaJsonString`, `Number` → `AzaJsonNumber`, `Object` → `AzaJsonObject`, `Array` → `AzaJsonArray` (a `Vec` with an iterative `Drop`, so a deep value never overflows the stack when released), `Outcome`, `Success`,
`Failed`, `Counts`, `Scope`, `Unit`, `NonJsonKind`, `Resource`, `ScalarKind`,
`DiagnosticsMode`, `PathStep`, `StreamEvent`, `Summarized`, `ParsedStream`, `ParsedAsyncStream`,
`ViewFailure`, `SelectorFailure`, `SelectorField`, `SelectorReason`, `ConversionFailure`,
`Report`. Rust's `options::Recovery` is the per-kind `recover` switch set, a different concept from
TypeScript's `Recovery` (data a failure still holds): it becomes `AzaJsonRecoverSwitches`, and the
failure data (Rust's `RecoveredAs<T>`, with `Recovered` its plain-value form) becomes
`AzaJsonRecovery<T>` in both languages.

Merged by the generic stream mode (the mode type fixes the item type at compile time):

| Today | Becomes |
|---|---|
| `StreamParser`, `SelectedStreamParser`, `FragmentStreamParser`, `ViewedStreamParser`, `ViewedSelectedStreamParser` | `AzaJsonStreamParser<M>` |

Kept as separate types: `AzaJsonSelectedParser` and `AzaJsonFragmentedParser` (from
`AzaJsonParser::select` and `.fragments()`), because their verbs return matches or fragments instead
of values, and a runtime setting must not change a return type; and one item alias per mode
(`AzaJsonStreamItem`, `AzaJsonSelectedStreamItem`, `AzaJsonFragmentStreamItem`), which already name
each mode's item without a generic.

Mode types: `AzaJsonValues`, `AzaJsonMatches`, `AzaJsonFragments`, `AzaJsonTyped<T>`,
`AzaJsonProjected`, and `AzaJsonViewed<M>` for a mode plus borrowed views (so `snapshot()` exists only
there), all implementing the sealed `AzaJsonStreamMode` trait.

No longer public (internal machinery that leaked through `pub mod`): `scan::{Scanner, ScanError,
ScanErrorKind, Edit, IssueKind, RawIssue, RawRepair, Refused, Spanned, Suspended}`, `chars::Expect`,
`selector::{Compiled, Label, Placement, Selection}`, `parse::{Reader, SelectedIter}`. `Canonical`
and `canonical_of` move behind a `conformance` feature that only the conformance runner enables:
canonical strings carry test markers and must never reach a production caller.

New types, both languages unless marked: `AzaJsonCut`, `AzaJsonCutKind`, `AzaJsonMetrics`,
`AzaJsonSchema` (TS: the type of a schema value; Rust takes `AzaJson`), `AzaJsonSchemaCache` (Rust: a parser's schema readings), `AzaJsonRecover` (trait and derive; Rust), `AzaJsonPartial<T>`,
`AzaJsonField<T>`, `AzaJsonPartialValue`, `AzaJsonDeparture`, `AzaJsonUnrecognizedKeyword`, `AzaJsonOperation` and
`AzaJsonProgress`, `AzaJsonManyOperation`, `AzaJsonCancelled` (Rust; TS keeps its execution strategies), `AzaJsonScratch` (Rust),
`AzaJsonTryParsersFailure`.

### Rust defaults and opt-in costs

Rust callers get the fastest, leanest implementation for the requested result. Enabling another capability in the same binary must leave ordinary calls just as efficient. Request extra processing explicitly. When a recognized repair is refused, the call still returns the refusal and available recovery with reporting off. Some settings choose how to read ambiguous text. For example, `LeadingZeroNumber` lets `0123` become a number instead of keeping the digits as text.

Rust callers need typed errors, explicit ownership, and optional application-type validation;
matching JavaScript method names alone does not provide those contracts.

**Serde is optional integration, not the recovery core.** A Rust caller may recover a dynamic
value or deserialize it into an application type. Deserialization checks that type; unlike a
TypeScript assertion, it may fail. Keep its typed failure distinct from failed recovery.

An application struct can omit unwanted fields, but this does not by itself prove recovery avoided
building those fields. Selection also supports dynamic paths, source locations, and scalar fragments.

**Choose scanner control flow by measured integration costs.** A resumable state machine can serve
pull and push consumers without a thread or coroutine. Serde's ignored-value facility can skip
unwanted values; it is not a capability missing from `serde_json`. A recovered-value adapter is
simple but may materialize more; direct typed recovery can avoid that work only if it preserves
the same repair, duplicate-key, and refusal semantics. Neither control-flow style wins by definition.
See [Serde's ignored-value interface](https://serde.rs/ignored-any.html).

**Borrow while input lives; own results that must outlive it.** Rust values borrow unchanged source slices and own decoded or repaired content; `into_owned()` releases the source dependency. Stream lifetimes must make ownership or bounded backing storage clear. `Cow<str>` cannot preserve lone surrogates.

`parse_typed`, `from_str` and `from_slice` can lend unchanged UTF-8 strings to borrowed fields. A field that needs decoding cannot lend temporary storage: use an owned field, or recover a dynamic value and borrow its decoded content through `AzaJson::deserialize`. A conversion failure keeps that recovered value.

**Malformed input is an expected typed failure, not a reason to panic.** Lints catch some panic
sites, not stack exhaustion, allocation failure, or every panic in called code. Test malformed
inputs, depth limits, cleanup, and native boundary behavior; do not call a lint ban proof of safety.

### Rust call sites and ownership

`value.last_leaf()` follows the last item or member value at each level. It returns the scalar itself, or `None` if it reaches an empty container. A chat view can read `view.value.last_leaf().and_then(|v| v.text())` after each feed. This follows visible order, so resolving a duplicate in an earlier slot does not move it to the end. Use `changes()` for updates elsewhere.

Cancelling a stepped Rust operation preserves available root data in `recovered`, or selected nodes in `matches` when selection is active; a selection placeholder is never recovered JSON. Requested diagnostics mark stopped inspection incomplete. Later-value inspection can pause at scanner checkpoints, with or without reports, while retaining the first root's projection state without copying its value. Quoted decoding, numeric and bare-word extent scanning, decimal and radix conversion, line lookahead, depth-limited container skips and container boundaries also pause over already available input; cancellation retains decoded value prefixes without finalizing numeric prefixes. Numeric conversion caches decoded source across pauses and builds full spelling only for an exact value or requested repair edit. Radix carry propagation and decimal output share one resumable arithmetic implementation with direct parsing. Async value sources and previews use scanner checkpoints within a received chunk, retaining that chunk without pulling more input on a work pause. Bare-word checkpoints retain unbanked source instead of decoding the same prefix repeatedly; their retained bounds count malformed-byte replacements as decoded units. Owned repair output from source edits or malformed UTF-8 pauses during planning, sizing and writing, including selected matches and host transports; cancellation retains decoded values and original paths rather than unfinished repaired text. Borrowed UTF-8 validation, other decoding and terminal projection metadata still have indivisible work, and so does each scalar of clean text the default parse route reads: it pauses between values, and one string or number is a single linear pass of the same kind as validation.

Rust selected `parse_many` projects match metadata and copies requested reports only as each item is requested. Cancellation preserves undelivered selected nodes with source completion and an incomplete requested report; nodes already returned are not repeated.

The Rust crate is `partial-json-repair` (`partial_json_repair` in code). Defaults favor speed and low resource use per operation. The default `std` feature includes optimized readers and their dependencies. Set `default-features = false` for `no_std` with `alloc`. Enable `serde` for checked application-type conversion and `async` for standard async streams.

```rust
use partial_json_repair::AzaJsonParser;

let value = partial_json_repair::parse(input)?.value; // shipped defaults, no setup
let owned = value.into_owned();
let parser = AzaJsonParser { exact_numbers: true, ..AzaJsonParser::default() };
let value = parser.parse(input)?.value;
let order: Order = value.deserialize()?.value; // serde feature, .replaced lists replacement paths
```

Call `parse` for the defaults or `AzaJsonParser::parse` for configured recovery. Both return a document on success.

Rust calls by job. A free function uses the defaults, the method of the same name on a configured parser its settings. The feature stands in brackets.

| Job | Call | Gives |
| --- | --- | --- |
| Read one value | `parse` | `AzaJsonDocument` with its completion |
| Read text and use most of its numbers | `AzaJsonParser { numbers: AzaJsonNumbers::WHILE_PARSING, ..AzaJsonParser::default() }`, then any call that returns documents: `parse`, `parse_many`, a stream, a read on threads | The answer of the same call. Each number is converted once, as it is parsed. Parsing and reading coordinates then takes about a tenth fewer cycles on Arm and a fifth to a half fewer on x86. On Arm one large list of records with short whole numbers takes up to a tenth more. Without the setting a number stays text until read, which suits a caller who reads few: parsing alone is then the faster way. Damaged text, and a value shown before all of it arrived, convert when read |
| Read one large text you no longer need | `parse_taking` | The answer of `parse`. The document takes over the buffer of a `String` above 1 MB, so the text stands in memory once. The first read of 2 to 100 MB in a program took up to 30% less time on an Arm Mac and on Windows mostly 10 to 50% less. Text full of escapes gained nothing and took up to a tenth more on the Mac |
| Do something with every value (add up, count, collect texts, look for a word) | `AzaJsonDocument::walk`, or `AzaJson::walk` for a part, best with `for_each`, `sum`, `count` or `fold` | Each value in source order with its `key` and `depth`. Values stand in that order already, so it takes about half the cycles of a function that calls itself for each list and object, and no nesting ends your stack |
| Use every value of a text once and keep no document | `gather` | What your function made of all values, met in the same order and with the same `key` and `depth` as in a walk. One pass, no document: small texts, numbers and records take a tenth to a half fewer cycles than `parse` and `walk`, long prose and lists of words as many. If the text proves damaged after values were handed out, your start is made anew and they all come again, so keep what you learn in it. Settings that need a document (`exact_numbers`, a policy for repeated keys, required keys, a report) go through one |
| Take an exact number as a double all the same | `AzaJsonNumber::nearest` | The nearest double, mostly at hand from the parse |
| Take an id or a count as an integer | `AzaJsonNumber::as_u64`, `AzaJsonNumber::as_i64` | The integer, however it is written, or `None` for a fraction or one that does not fit. No digit of an id is read twice. `AzaJsonNumber::Exact` lends the digits as `AzaJsonDigits`, which reads as a `str` |
| Look something up in a parsed value | `AzaJsonDocument::get` and `item`, then `number`, `text` or `value` | An `AzaJsonPlace`: two words, so a way of many steps builds nothing |
| Read every value of a text | `parse_many` | An iterator of outcomes, each value read when it is asked for |
| Read one large document on all cores | `parse_on_threads` [`std`] | The answer of `parse`. In a program that reads one text, 25 to 100 MB take about a third of the time on 8 cores of an Arm Mac and 0.4 of it on 6 x86 cores under Windows, 2 MB about half. Most of what is left goes to fresh memory: where the memory of the last document is used again, 100 MB take a sixth on 12 cores. Damaged text and text under half a megabyte are read on one |
| Read a long log on all cores | `parse_many_on_threads` [`std`] | What your function makes of each stretch of values, in order. In a program that reads one log, 87 MB of records take about a sixth of the time on 8 Arm or 6 x86 cores |
| Get clean JSON text | `repair` | The source itself where nothing had to change |
| Locate a value in prose | `find_json_span` | Its extent |
| Fill a struct from a damaged reply | `parse_typed` [`serde`] | The struct and the paths of replaced text. A cut value is a failure that carries what was recovered |
| Replace serde_json | `from_str`, `from_slice`, `from_reader`, `to_string`, `to_vec`, `to_writer`, their `_pretty` forms, `to_value` [`serde`] | Strict JSON only. `NotStrict` carries the recovered value |
| Learn what a struct left out | `parse_typed_listing_unread` [`unread`] | The struct and each member it has no field for, with path and source |
| Read records of a log | `records` [`serde`, `std`] | Each record converted alone, with the offset behind it |
| Read one field | `select(…)?.get` [`select`] | `AzaJsonGot`: the value's source text, unread, or recovery's answer. `value()` gives the value of either |
| Find every match | `query`, or `for_each_match` to collect nothing [`select`] | Values of one document, whose paths are built when read, or the recovering `parse_many` |
| Show a reply while it arrives | `AzaJsonStreamParser::viewed`, then `view`, `open_view` or `changes` after each `feed` | The current reading, or only what the chunk changed |
| Pass long text on while it arrives | `select(…)?.fragments()?`, or `source_fragments` for the original spelling [`select`] | `Start`, `Data` and `End` of each selected scalar |
| Read a source of chunks | `parse_stream`, `read_chunks` for a reader, `parse_stream_async` [`async`] | Values as they complete |
| Steer recovery by a schema | `#[derive(AzaJsonRecover)]` and `project`, or a JSON Schema [`derive`, `schema`] | Values shaped as the schema says, with what departs from it listed |
| Update a stored object | `merge_objects`, `merge_objects_with` [`merge`] | JSON text: stored order kept, new values win, the rest copied |
| Change a value | `AzaJsonEditable` [`edit`] | A value to insert into, remove from and write back |
| Build a value | `AzaJsonBuilder`, `AzaJsonDocument::array` and `object` | A document |
| Describe unknown data | `AzaJsonShape` [`shape`], `record_shape` [`record-shape`] | Counts per path and a JSON Schema, or one fingerprint per record |
| Stop a long read half way | `AzaJsonParser::operation`, then `step` until it is done; an iterator of `parse_many` steps too | Bounded work per step. Cancelling keeps what was read |

`AzaJsonDocument::root()` returns an `AzaJson<'_>` view of null, booleans, numbers, lossless strings, arrays, ordered objects, or
explicitly enabled undefined. `AzaJsonNumber<'a>` distinguishes ordinary floating point from exact
tokens. Deserializing gives a number as the type asks for it. An integer field, 128 bits wide included,
gets every digit or an error. A `String`, an `AzaJsonDocument` or an `AzaJsonRaw` gets the digits of an exact number. A float, and a type that asks for
nothing in particular (`serde_json::Value`), gets the nearest double, and an error past what that float can hold. A value lends its strings and keys as `AzaJsonText<'a>`, which is copied freely and owns nothing. `AzaJsonString<'a>` borrows or owns: it carries what a caller brings or keeps, repaired text and diagnostic context. `lend()` and `into_owned()` lead from one to the other. Both expose
checked `as_str()` and lossless `code_units()`. Object lookup accepts text or code units, so a lone surrogate key remains addressable.
`into_owned()` releases the result's dependency on source storage. Public wrappers hide storage
layout; they do not expose a particular hash table or string encoding as a permanent contract.

Borrow unchanged one-shot input through `AzaJsonInput<'a>` conversions from `&str`, `&[u8]`, or `&AzaJsonUtf16`.
UTF-16 is converted once into `AzaJsonUtf16` (`AzaJsonUtf16::new(&units)`), which the caller owns and every verb borrows, lazy ones included: the scanner reads one alphabet, and lone surrogates survive.
Rust text and UTF-8 bytes use byte positions; UTF-16 input uses code-unit positions.
Stream chunks implement `AzaJsonAsChunk` and lend an `AzaJsonChunk` with strings, byte and UTF-16 slices or buffers, raw, because a surrogate pair may straddle two chunks. `feed` copies each chunk
into the stream buffer once, so the drain holds no borrow of the caller's chunk and positions stay
contiguous across chunks. Use `AzaJsonChunk` when successive chunks have different representations. Custom transport
wrappers implement `as_input(&self) -> AzaJsonChunk<'_>` without decoding or copying their contents.
Streaming results are owned. A manual `feed` drain borrows the stream mutably, preventing another
feed while active; a borrowed view likewise prevents mutation until that view is released.

`parse_many` accepts fixed input and returns an iterator. `parse_stream` accepts a fallible chunk
iterator; `parse_stream_async`, behind the `async` feature, accepts a standard fallible `Stream` and
returns a `Stream` of typed results without choosing an executor. It is a sibling verb rather than an
`async` module because `async` is a keyword: a module of that name is only reachable as `r#async`,
a wart every call site would pay. Preserve the source error type as a generic parameter.

Reading a JSON Lines file in Rust: map it into memory (the `memmap2` crate) and call `parse_many` on the mapped bytes. That is the cheapest route and keeps memory flat at any file size, since the page cache holds the bytes; reading the file into a `String` or `Vec` first costs a few percent more work and memory equal to the file. `parse_many_on_threads` lets several cores read the same bytes at once. A source that is not a file (a socket, a pipe) goes through `parse_stream(read_chunks(reader))`: memory stays flat too, at about 1.7 times the work of the mapped read.
Drop stops parser-owned work; callers needing asynchronous source cleanup explicitly await `close` —
in Rust `into_source` hands the source back for that, since no `Drop` can await.
The same drain core serves synchronous, asynchronous, and manual callers.

Rust source failures carry `AzaJsonRecovery` with the recovered value and its completion metadata, plus requested diagnostics on the failed outcome. A disconnect must not hide which node was cut or how its prefix was repaired; completed roots are not repeated.

Cancelled Rust operations carry `completion` beside `recovered` or selected `matches`, even without diagnostics. It describes the requested root, including when cancellation stops inspection of later roots or production of repaired text.

Rust manual source-fragment streams support `with_summary()`. The summary counts source occurrences, including replaced duplicates, without changing their original spelling or reading ahead; closing or abandoning a drain does not invent a terminal summary.

The optional Rust `preview` feature provides `with_previews()` on ordinary source streams. Preview events revise the current root; completed results still arrive once. The same cursor scans bounded slices within large chunks, and asynchronous polling yields between slices without choosing an executor. With `std`, previews coalesce by elapsed time between deliveries; without a host clock they use geometrically spaced input checkpoints. Synchronous sources flush received progress before the next potentially blocking read; asynchronous sources flush when that read returns `Pending`. Iterator previews own their data so they can be held; they copy current content. Use the existing borrowed `open_view` when data need not outlive the current parser borrow. A screen that redraws only what one chunk changed calls `changes()` on a viewed stream after each `feed`: each `AzaJsonChange` carries its `path()` and is `Whole`, `Added`, `Text` (with the text that was added) or `Closed`, and none of them walks or copies what was told before.

For ready-to-render Rust streams, use `STREAMING_PREVIEW.parse_stream(source)` or `STREAMING_PREVIEW.parse_stream_async(source)`: they select automatic delivery and `…` on unfinished strings. Ordinary `with_previews()` keeps source text unmarked unless the parser explicitly sets `cut_suffix`. `AzaJsonPreviewEvent::Preview` carries the root index and a `Result` containing `AzaJsonRecovery` or its standing refusal; `Item` carries the ordinary completed result or source failure.

Rust `cut_suffix` uses `AzaJsonString`: set ordinary text with `"marker".into()` or preserve arbitrary UTF-16 with `Vec<u16>.into()`. Open text nodes lend it as `AzaJsonText`; read `code_units()` when a marker contains lone surrogates. Repair output escapes those units instead of replacing or refusing them.

For Rust push sources, call `with_previews()` on `AzaJsonStreamParser`, or use `STREAMING_PREVIEW.stream_parser()`, then consume each `feed` and `end` drain. An unread input suffix is abandoned when its drain is dropped. Add `with_summary()` to receive the final account as `AzaJsonPreviewEvent::Summary`; previews do not count as completed roots.

Call `with_summary()` on a Rust stream to append its completion account. Source iteration or manual
`feed`/`end` drains yield `StreamEvent::Item(result)`, then one `StreamEvent::Summary(StreamSummary)`
when the source ends or stops. The summary follows the counting and terminal rules below;
the async `Summarized` wrapper retains `into_source()` for caller-owned cleanup.

### Native and WASM contracts (deferred)

The first npm release ships the TypeScript engine only; the
parked adapters live in `rust/js-adapters/`. The rules below bind native and WASM when they return as
an imported feature from their own subpath — additive, so no caller breaks. They describe no entry
the current package has.

Native JavaScript bindings return the same plain results and value types as TypeScript. No binding
may turn a typed refusal into a thrown host error or round an exact number during conversion.

WASM exports the same logical operations with checked linear-memory ranges and handles. Return
typed failures for invalid ranges or stale handles; do not use traps for expected input failures.
Do not retain a host view across memory growth without recreating it from its offset and length.
Bulk value export and scalar-fragment batches avoid a host callback for every scanner token.

Ship a portable scalar WASM build. Ship other WASM variants only when their full startup, transfer,
size and fallback costs show a useful advantage. Probe required host features before instantiation;
unsupported variants fall back without changing results.

Core imports perform no optional engine loading. Synchronous whole-input calls use TypeScript and
perform no worker, native, or WASM initialization. A returning engine is an imported feature value
from its own entry, passed under its own option key like every other feature, so its arrival
changes no existing call. Loading a module is explicit at that import; the caller supplies a
compiled module or bytes, or explicitly requests the bundled artifact.
Load once per configured engine, not once per value; browser use never requires a native package.
Configured JavaScript parsers release engine state through idempotent `close()` or
`[Symbol.dispose]()`. `close()` returns and preserves the first typed cleanup result; disposal
performs the same release without returning it. Later calls return `parser-closed`; Rust parsers
rely on ownership and `Drop`.
Eligibility follows from those rules: Node and Bun may use the native binding when its package is
installed; Deno may use it only when the permission it needs is already granted, checked by a query
and never a request; browsers and edge runtimes choose between WASM and TypeScript; TypeScript is
eligible everywhere.

Here, a native target is one OS, CPU, and, on Linux, libc combination. Its optional package contains
exactly one OS-loadable native library file for the TypeScript API. That file exposes N-API and the
shared FFI ABI. A loaded adapter declares eligibility by exposing only the operations it can safely
run on the current host; selection joins those capabilities and advances when one is absent. A
runtime matrix proves this behavior but never becomes production version policy. A runtime with no
eligible native route remains supported through TypeScript. Rust callers use the Rust crate rather
than these host bindings. Evidence from one target, runtime, version, or loader does not establish
another.

The native package matrix covers macOS, Linux, and Windows on arm64 and x64, with separate glibc and
musl packages on Linux.

Node checks N-API before its flag-gated experimental FFI. Bun checks FFI before N-API. Deno checks
permissioned FFI before Node-API compatibility. Each loader performs a startup self-check before
reading input. Automatic selection advances after a reported load or self-check failure and
ultimately reaches TypeScript. Forced native selection tries every applicable native route, then
returns the typed load, permission, ABI, initialization, or capability cause. One configured parser
or stream keeps its selected engine until it closes.

A fallback within a call must preserve its result. Success therefore carries no engine identifier.

An automatic engine may decline a capability before consuming input. Once a stream starts, keep
one authoritative state; do not switch engines by silently rescanning its consumed prefix.
Measure startup, conversion, output construction, steady-state calls, and retained memory separately.

## Failure and diagnostic vocabulary

`src/types.ts` owns the published declarations. Every outcome a
caller branches on is a tagged name from a closed set, never prose: `AzaJsonRepairKind`, `AzaJsonErrorKind`, and
the `Failure` kinds. English belongs to a formatter at the edge, because a caller branching on
wording breaks when the wording improves. Each union maps one-for-one onto a Rust `enum`.

Three outcomes that are easy to confuse and MUST stay distinguishable without inspecting the value:

- A **repair** describes a recovery change. Repairs may explain a successful value or recovered
  data attached to a failed operation; their presence does not prove the operation succeeded.
- A **diagnostic error** explains rejected syntax or another observed problem; it does not by
  itself say whether processing continued, stopped, or produced usable data.
- A **failure** means the requested operation did not succeed. It may contain recovered data,
  but not as ordinary success. `no-json-found` differs from successfully parsing `null`.

`confidence` summarizes repair penalties, not the probability that the answer is correct. If report
entries are capped, distinguish the aggregate's coverage from the entries retained for inspection.
Formatting repairs cost nothing — a trailing comma or a single quote says the input was sloppy, not
that anything was guessed.

### Failure fields

Use operation-specific unions drawn from these cases; do not make a synchronous parse handle a
source-cleanup failure it cannot produce. Include `recovered: { value, complete, cut? }` only where
data exists; `cut` is present exactly when `complete` is false. Recovery does not make the call succeed.
If processing stops before a root passes the requested filter and no unfinished value is available,
recovery keeps the stored fallback candidate. Earlier delivered roots are never repeated as recovery.
Its requested report still describes that candidate's repairs after later candidates were inspected.

| `kind` | Required information | Caller action |
| --- | --- | --- |
| `invalid-options` | `field`, typed `reason`; thrown as a `TypeError`'s `cause`, never returned | Correct the named option. |
| `execution-unavailable` | `execution: "worker"`, typed `reason` (`unsupported`: the host has no worker; `failed`: the worker did not start or stopped answering), `message` saying what failed and what to do; interrupted delivery retains received recovery and any source refusal or abort as `cause` | Inspect recovery before retrying; pass `auto`, deploy the worker file, or restore the required host capability. |
| `scheduling-failed` | original `cause`, optional recovery and independent `cleanupFailure` | Inspect recovery and retry only after restoring host scheduling; processing stopped without consuming more source. |
| `signal-failed` | original signal-provider `cause`, available `recovered`, optional `cleanupFailure` | Repair the signal provider before retrying; subscription failure consumes no input, later failure preserves available data. |
| `invalid-input` | received input type; optional recovery when borrowed bytes become unreadable, and any failure while recovering that prefix as `cause` | Supply text or a readable byte view. |
| `no-json-found` | none | Provide a candidate; null is a successful value. |
| `no-match` | expected object kind, required own keys, optional first compatible object | Change the filter or inspect the recovered candidate. |
| `policy-refused` | source issue, optional recovery | Inspect recovery or change the requested policy. |
| `limit-reached` | resource, configured limit, source position when known, optional recovery | Only with `failFast` or a set `maxErrors`: raise the bound or drop `failFast`. |
| `invalid-source` | invalid iterator, reader, or chunk shape, optional unfinished recovery | Inspect recovery and supply the documented source interface. |
| `source-failed` | original cause, optional unfinished recovery | Repair or retry the source; completed results are not repeated. |
| `aborted` | original reason, optional recovery | Inspect recovery; treat the operation as stopped, not complete. |
| `cleanup-failed` | original cause; a successful single-result async operation retains `completed` | Inspect retained output and resolve cleanup through the resource owner. |
| `stream-closed` | none | Create a parser for a new stream. |
| `parser-closed` | none | Create a new parser; this one was released by `close()`. |
| `async-parser`, `acceptance-failed`, `result-inspection-failed`, `parsers-exhausted` | `parserIndex` for the first three, plus `cause` for the middle two; only `attempts` for the last (`tryParsers`) | Pass synchronous parsers, fix the `isResult` check, or add a parser for the format. |
| `non-json-value` | value kind and path (`stringify` under `failFast`; otherwise a `replaced` entry) | Correct the value before encoding, or drop `failFast` to have it written as `null` and listed. |
| `overflow`, `underflow`, `inexact` | none (`toNumber`) | Keep the exact number, or pass `allowRounding` when `inexact` is acceptable. |
| `not-integer`, `digits-exceeded` | `digits` and `maxDigits` for the second (`toBigInt`) | Keep the exact number or raise `maxDigits`. |
| `cycle`, `accessor`, `invalid-value` | `path`, plus the thrown `cause` for `invalid-value` (`stringify` under `failFast`; otherwise a `replaced` entry) | Remove the cycle, accessor, or unsupported value before encoding, or drop `failFast`. |
| `non-scalar-selection` | selected path | Select scalar contents when requesting fragments. |

An independent cleanup failure accompanies an earlier failure as `cleanupFailure`; it never replaces
the original cause. A cleanup failure after otherwise normal exhaustion is itself a terminal failure.
For single-result async calls, that failure retains the successful operation as `failure.completed`,
including its requested report, selection, location and completion fields. Inspect that operation's
output; repaired text and spans are not recovered source values. The call itself remains failed.
Expected failures use these values; process termination, allocation failure, and arbitrary runtime
defects are not promises the library can turn into ordinary results.

Interrupted worker delivery can retain only the data that reached the caller. Its recovery's
`complete` and `cut` still describe the source; they do not promise that the whole value arrived.
Requested reports describe source recovery and arrive before that data, so a delivery failure does
not turn a missing report into a clean report. Successful repaired text and spans are projections,
not source recovery. An aborted cause keeps the caller's original cancellation reason, including
its identity; that value may not be cloneable.

### Options and defaults

Per-call options override reusable settings without changing the parser. Validate unknown keys,
types, positive integer bounds, selector paths, and incompatible options before consuming input.
On configured one-shot calls, supplied fields replace configured fields, including the `recover`
map; a field set to `undefined` is not supplied and keeps the configured value. Snapshot caller-owned settings before lazy iteration; calls without overrides reuse validation.

- Keep the independent leniency flags: comments, single quotes, trailing commas, unquoted keys,
  JavaScript extensions, and broken-input repair. The presets are `LLM_BALANCED` (the default),
  `LLM_FULL`, `STRICT`, and `COMPAT`. The default enables `allowJavaScript` to recover useful literal
  and non-decimal forms. `repair` fails exactly when `parse` fails: a recovered value with no JSON
  spelling is written as `null` in place and reported as `non-json-literal`. Read `docs/MIGRATION.md` before
  replacing a legacy preset with diagnostics-off defaults.
- `recover` overrides a single repair kind, winning over whichever flag would otherwise decide it,
  in both directions: switch on a recovery the preset leaves off, or switch off one it allows. It
  exists because one flag decides a family — a caller whose model never truncates cannot decline
  truncation-healing while keeping comma and bracket repair. Disabling a recognized repair changes the verdict and preserves available recovery. Disabling a guess can change the value. With `leading-zero-number` off, `0123` stays text. With `guessed-string-end` off, an ambiguous line break can stay in the string. Validate each key against the
  repair kinds and each value as a boolean, naming the offending key rather than the object. Kinds
  no flag governs are switchable too; `dangerous-key` is not, because `onDangerousKey` governs it.
- Refusing `duplicate-key` declines the `JSON.parse` fast path, because that path collapses a
  duplicate before any reviver sees it and would answer success for a document the scanner refuses.
  It is the only repair valid JSON can produce silently; every other needs syntax `JSON.parse`
  rejects, so refusing one costs nothing.
- An error that refused a recovery names it as `refused`. Every refusal reports as
  `unparsable-span`, so without it a caller who declined several kinds cannot tell which one fired,
  and that is the only thing they can act on. Absent where no kind was declined.
- A disabled spelling remains recognizable but produces `policy-refused`; preserve recoverable
  data under that failure. `STRICT` stops at its first refusal; it still extracts candidates from prose,
  because a refusal inside prose it rejects leaves with that prose.
- With JavaScript extensions off, `undefined`, `NaN`, and `Infinity` retain their source spelling
  as strings rather than becoming non-JSON values. Non-decimal number spellings retain their numeric
  value but report refused syntax when that leniency is off.
- Optional features are imported values passed under their option key: `diagnostics`, `locations`,
  `select(paths, settings)` and `skip(paths)`. An app that never imports one never bundles its code.
  `false` turns a parser's feature off for one call; `true` fails to compile and throws
  `invalid-options` with reason `import-required`, naming the import.
- `diagnostics` reports requested recovery; `diagnostics({ scope: "all" })` also audits skipped
  content. Passing the feature requires `diagnostics` in the return type; a dynamic option makes
  that property optional without changing `ok` or `value`.
- `maxErrors` bounds policy errors before stopping. A budget spent inside a root candidate that has
  not yet shown a mark of data (a quoted token, a colon, a second value) stops the scan only once it
  shows one or is accepted, and a candidate rejected as prose takes its errors with it: detection
  must not depend on which repairs are enabled. `diagnostics({ maxEntries })` caps the entries
  each report retains, per root, without stopping recovery; it defaults to 1 000 000 and is what bounds a
  report's memory. `maxErrors` has no limit by default: a stop is a caller's choice, any negative
  value or `Infinity` also means none, and `STRICT` sets 1. Schema departures never count toward it and never stop anything.
- **Limits never fail a call by default.** `maxDepth`, `maxScalar`, `maxBuffer` and `maxRetained` are
  unset by default. Unset, each runs at an internal cap set far above what real input reaches, so it
  only stops runaway growth and corrupt state; each cap's value and reason sit beside it in the code.
  Reaching the cap, or the caller's value, skips the part past it, reports it (`depth-cut`,
  `scalar-cut`, `replay-cut`, `retained-cut`, with its path) and recovery continues with the rest. A
  caller's value replaces the cap: lower to protect their own code, higher, or any negative value
  (`-1`; `Infinity` too) to remove it at their own risk; `null` means unset. A negative value is the
  spelling JSON options can carry; Rust's limits are `NonZeroUsize`, where `NonZeroUsize::MAX`
  removes the cap. The text caps (`maxBuffer`, `maxRetained`, `maxScalar`) are 2^29 units, the
  largest string Node holds, so no text a host string carries reaches them; `maxDepth` is 512, far
  above real JSON and well inside the ~3 000 levels Node's `structuredClone` (the worker route)
  survives.
  `failFast` (off; `STRICT` sets it) makes reaching any limit end the call as `limit-reached` with the
  recovered data.
- `maxBuffer` binds streams only and counts scanner-owned input carry in original units, not a
  borrowed active chunk; depth counts nested containers, including skipped ones. `maxScalar` also
  bounds an unfinished top-level bare token while candidacy is undecided.
- `maxRetained` bounds stream-owned recovered content, including selected values pending finality.
  A member that does not fit the room left is dropped whole (`retained-cut`, with its path) and read
  on unbuilt, so later members still recover: `{"big":"…","done":true}` keeps `done`. A member
  closed whole counts everything it holds on every route, so reporting on or off gives one answer. A
  token longer than the whole bound is consumed without retaining the excess; it must not stop recovery of later members or records. Only `failFast` turns a storage cut into a terminal `limit-reached` failure.
  Charge one unit per value and container entry, plus UTF-16 code units
  in strings and keys and characters in exact-number tokens, numbers still being read, or retained
  repaired text. These are
  logical units, not allocator bytes. In Rust the source text of an open root is released with what
  it was read into, except where a report or locations are asked for, which need it. Delivered values and caller-held snapshots are excluded.
  Whole-input calls do not enforce `maxBuffer` or `maxRetained`; callers must bound their input separately.
- `exactNumbers: false`, no selection, no skip, `summary: false`, and no locations are the defaults.
  Passing a `select` value requests selection, even when its path list is empty.
- Async streams accept `signal?: AbortSignal`; an already aborted signal prevents source reads.
  Once a terminal failure is observed, later cancellation does not replace its cause.
- Async whole-input calls accept `signal?: AbortSignal`; an already aborted signal prevents input
  consumption, and later cancellation stops at a scanner safe point or the chosen executor's
  cancellation boundary. Return any recovery available at that boundary under an `aborted` failure.
  Same-thread execution batches work between measured host-task yields. Background execution checks
  cancellation without yielding when its cancellation state is independently observable; receiving
  cancellation as an event still requires servicing that executor's event loop.
- `auto` runs cooperatively and keeps small work inline. Forcing `worker` returns
  `execution-unavailable` when the host cannot start one; the operation never falls through to
  another strategy. `cooperative` needs no worker, but depends on host-task scheduling; a failed
  yield returns `scheduling-failed` with its cause and available recovery, including unread stream EOF results. Unlike `auto`, it slices
  scanner work at every input size instead of running small input inline. Input
  shorter than one slice finishes before its first checkpoint, and text `parseAsync` or
  `repairAsync` hands to `JSON.parse` (see `builtinParsers`) is read in one unsliced call.
- `select(paths, { occurrences: true })` permits delivery before ancestor finality; output records
  source occurrences even when later duplicate ancestors replace them. It defaults to false. In Rust, call `occurrences()` on the selected parser to preserve those occurrences through whole-input verbs and its streams; a stream-only call changes only that stream.
- Keep `onDangerousKey: "keep"`, `customDangerousKeys`, and `nullPrototype: false`; `drop` removes
  only matching members, while `reject` refuses their containing object without erasing unrelated recovery.
- `builtinParsers` (default `true`) lets whole input reach the host's `JSON.parse` where that is
  proved to give the scanner's answer: clean text as it is, and cut-off text or text with comments
  or trailing commas after a one-pass rewrite; `false` keeps every input on the scanner. Only the route
  changes, never the outcome. The async `parseAsync` and `repairAsync` take it only for text up to
  64 Ki units, because `JSON.parse` cannot be sliced or stopped; longer text stays on the sliced
  scanner.
- `cutSuffix` (default off) appends a marker to a string the source cut off: `true` appends `…`, a
  string appends itself. Only a cut string gets it, because on a number or a missing item it would
  change the value's type or invent an item. Every route shows the same value: `parse`, a stream's
  `end()`, each snapshot, the last fragment piece, and `repair()` text, where it is escaped inside
  the literal. It is off by default because a caller cannot tell an appended marker from source
  text; `cut` already says where the value ended.

`AzaJsonDiagnostics` contains repairs, errors, their total counts, `entriesComplete`, `scanComplete`,
`scope`, and confidence. Count and score all issues in the requested scope even when entry storage
is capped. `entriesComplete: false` does not mean scanning stopped; `scanComplete: false` does.
Confidence uses the shared repair-penalty table, not just retained entries, and is not a probability. Compute its product from counts grouped by ascending penalty, independently of event order and entry storage; this can change floating-point rounding from a sequential event fold. Rust reports expose exact `repairs_by_kind` totals instead of an uncapped kind history.
`laterValues` lists the source span of each value after the one `parse`, `repair` or `findJsonSpan`
returned: what `parseMany` with the same options would deliver next. Verbs that deliver every value
leave it empty. It holds at most `maxEntries` spans (`entriesComplete: false` past that), and the scan
that finds them runs only for a requested report and only when non-whitespace follows the value.
Without a report, the success sets `more: true` exactly when `laterValues` would be non-empty. Cost:
the call reads past the value up to the next one, so text after the value that holds no later value
is read to its end.

## Selective work

Without selection, `parse(text)` builds the first recovered value. Requested features determine
additional work; reusable configuration can validate and compile options once for repeated calls.

**Measure dispatch where it runs.** The existing call-site microbenchmark motivates avoiding
needless polymorphism; it does not predict a whole-parser slowdown or rule out specialization.
Compare optimized complete paths, including calls that do not request selection.

The implementation must decide whether to build a subtree before allocating its contents.
This omits unrelated branches from the recovered tree; it does not promise zero temporary
allocations while decoding tokens or enforcing policies on excluded content.
Path changes are a possible place to update selection state. Keep duplicate and dangerous-key
policy at the insertion point; a selector is not a second authority for key handling.
Concrete matcher and dispatch choices remain measurable implementation decisions.

### Picking what gets built

`select` names the parts you want. `skip` names parts you do not. Both are lists of paths, and a
path is a list of segments:

```ts
import { ANY, ANY_DEPTH, initParser, select, skip } from "partial-json-repair";

initParser({ select: select([["items", ANY, "name"]]) }); // just the names
initParser({ skip: skip([["response", "embedding"]]) }); // everything except the huge one
initParser({ select: select([[ANY_DEPTH, "id"]]) }); // every id, wherever it turns up
```

Segments are values, not a string somebody has to parse. A string is an object key, a number is an
array index, and the two sentinels are the wildcards. Nothing needs escaping, nothing needs
splitting, and a document with a key literally called `*`, or one called `items.name`, still works —
without an escaping grammar. Encode wildcard sentinels explicitly when crossing native or WASM
boundaries; a JavaScript symbol is not a portable wire value.

`ANY` matches one key or index; `ANY_DEPTH` matches zero or more. `[]` as a path selects the root,
whereas `select([])` selects nothing. Index segments must be nonnegative safe integers; string
`"0"` matches an object key, not array index `0`. Match decoded keys without Unicode normalization.

JSONPath is a live alternative when callers need filters or an existing query language. Segment
paths avoid that grammar for key/index selection, but give up those expressions. This choice does
not claim every JSONPath implementation evaluates expressions per token or parses on every call.

`ANY_DEPTH` can require more active matches than a fixed path. Bound matcher work by selector
complexity and nesting depth; preserve parent state when descending and restoring siblings.
An automaton is a candidate, not evidence that recursive wildcards are free.

Use `ANY_DEPTH` when a field's ancestors are unknown; use fixed paths when they are known.

`keyMatch({ contains | prefix | suffix: text })` matches an object member whose decoded key passes, so `select([[ANY_DEPTH, keyMatch({ suffix: "Id" })]])` finds every `...Id` member with its path, never a string value that spells it; a `skip` path may end in one. `valueMatch({ equals | contains | prefix | suffix: text })` ends a path and matches a completed scalar whose text passes: strings by decoded text, numbers, booleans and null by their JavaScript spelling (`String(value)`). A value-matched path never matches a container, and never shows an unfinished scalar or streams its fragments before it completes, because a prefix could still fail the test. Both are imported functions, so an app that selects exact keys ships no text matching; each serialises to its plain spelling (`{ contains }`, `{ value: { equals } }`) for workers. `skip` paths cannot end in a `valueMatch`.

`indexRange({ from?, to? })` matches the array elements from `from` up to, not including, `to`, so `select([["rows", indexRange({ from: 1 })]])` takes every row after the first. `from` omitted starts at the first element, `to` omitted runs to the end. It never matches an object member, and a `skip` path cannot end in one because removing elements would shift the rest. It is imported like the text tests. Rust: `AzaJsonPathSegment::Slice { from, to }`.

### What selection does to each verb

**`select` yields matches. It does not hand back a trimmed copy of the document.** Every value it
produces carries the path it came from, because a caller who selected two things otherwise cannot
tell which one arrived.

Matches retain source paths without inventing array placeholders or changing index meanings.
Compacted arrays are possible, but require a different, explicitly index-changing contract.

`skip` is the other operation and it does trim, because removing an object member raises none of
that. **A skip path may not end in a wildcard or an index**, so it can never target an array
element; that is checked when `skip(paths)` is called, and it is the whole reason skipping needs no rule
about holes. Skipping the huge field inside every record is `skip([["items", ANY, "embedding"]])`,
which ends in a key and is exactly the case that matters.

Where they overlap, **`skip` wins**, so selecting a parent cannot force an excluded member to be built.
Skipping controls output and allocation; it is not a security boundary for downstream use of other data.

Per verb:

- `parse`, `repair`, and `findJsonSpan` return matches from the first recovered root as an array;
  an existing root with no matches succeeds with an empty array. No root is `no-json-found`.
- `parseMany` and `parseStream` yield individual matches with their root index, path, and source span.
  `repair` matches contain repaired JSON text; `findJsonSpan` matches contain original source spans.
- Order matches by root, then source start, with ancestors before descendants. Source-occurrence
  mode delivers each match when it closes instead, so a descendant precedes its ancestor; holding
  descendants back for the ancestor would undo the early delivery that mode exists for. Merge
  repeated selectors at the same source occurrence and include all matching selector indexes on
  that match.
- Overlapping matches remain distinct. Returned mutable values must not alias another match or
  parser state; copying overlapping output is part of the work explicitly requested by those selectors.
- **Final matches may need retention until their ancestors close.** A later duplicate `items`
  member can replace every previously observed match beneath it. In Rust, under the default
  `AzaJsonDuplicateKeys::Keep`, a selected read answers what reading the whole value and then
  the path answers: a fixed-key step (`a`, `..a`) reads the last repeat, as `get` does, while
  `*`, a key pattern and `..` itself enumerate every repeat, so a match under an earlier repeat
  stays when an enumerating selector reaches it. Rust `query` with a lone `..a` searches the bytes
  for the key without building the value, so it lists every repeat. Explicit source-occurrence mode
  can release matches earlier, but those matches need not belong to the final recovered object.
  A large selected scalar still requires storage unless scalar fragments are requested.
- The live view follows the same selection, so a UI can track one part of a large document. It
  shows the match still being written — a selected container or a selected string — after the
  held ones, its span ending where it starts.

### Diagnostics describe the requested recovery

Skipping materialization does not skip the structural work needed to find the next selected value.
When requested, default diagnostics cover selected results and the recovery needed to find them;
whole-source auditing is a separate opt-in. State that coverage with the report.
Requested syntax and key policies still apply to the whole candidate. Report scope changes which
explanations are collected, not whether an unselected policy violation is accepted. Validation may
therefore scan skipped contents without constructing their values.
A selected read by default proves only what its matches depend on: string and bracket structure everywhere, and full grammar in every root that holds a match. Damage confined to a root with no match is neither checked nor reported, so it yields no failure item; auditing skipped content checks it.
Scanning delimiters does not imply that every skipped scalar was decoded, converted, or audited;
do not report numeric-conversion loss where no conversion took place.

The depth budget applies inside a skipped subtree too, for the same reason: the budget protects the
scanner, which is still working, not the tree, which is not being built.

The one thing NOT reported is the skipping itself. A dangerous key dropped by policy gets a repair
because the caller did not ask for it; a subtree you selected away needs no record, because you
wrote the selector. Recording one per skipped member would also be unbounded on exactly the input
skipping exists to make cheap.

### Selectors that never match are reported

A path that matched nothing belongs in the requested stream summary, not only in diagnostics.
Deliver the summary through ordinary iteration, even when no values match. At early termination,
an unmatched path means not found in examined input, not absent from unread input. A final absence
cannot be known while the source is still open.

### The two ends of the same API

Choose the operation and requested output, not a separate fast-versus-capable API.

**Nothing declared** requests no repair report or selection. Use a measured suitable engine;
availability alone does not make a native crossing faster. A fast path must preserve requested
semantics, including exact-number handling and duplicate reporting when diagnostics are requested.

Text and byte paths have different conversion costs. `JSON.parse` accepts text; that does not
describe every API in each host. Compare complete paths for the actual input representation,
including decoding, native crossings, output construction, and valid as well as damaged input.

**Additional requests** may include reports, selectors, and live views. Each must justify its work.
Live views do not inherently require a TypeScript scanner; boundary cost depends on the view protocol.

Options change requested work without multiplying action names. Verify that disabled features
do not perform their optional work; an attractive option surface is not evidence of this property.

### Shape of unknown input

`shape(input, options?)` tells a caller (often an agent) what JSON holds before they write a selector. It summarises exactly the values `parseMany` delivers with the same options (a failure's recovered value included), holding one value at a time. For every path it gives how often it occurred, its types (`undefined` counts where a recovered JavaScript `undefined` sits), and the length ranges of its strings (UTF-16 units) and arrays; array elements fold into one `items` path, and every value in the input folds into one summary, so a JSONL file reads as one record shape. Recovery, policy and limits are `parse`'s, so damaged or cut input is summarised as far as it reads and `complete` says whether every value ended.

```ts
import { shape } from "partial-json-repair";

const summary = shape('{"id":1,"tags":["a","bc"]}\n{"id":2}');
// summary.values === 2; summary.shape.keys?.id?.count === 2; summary.shape.keys?.tags?.items?.stringLength?.max === 2
```

`maxPaths` (default 256, about a screen; `null` means the default and `Infinity` none) bounds the distinct paths so the answer fits where the caller reads it. A value whose path would pass it is counted in `omitted` once with everything inside it, and the pass still reads the whole input. Every parse option applies as it does to `parseMany`: `select` summarises the selected values, root filters the roots they keep.

With the `diagnostics` option the summary also carries `damage`: the repairs and refusals over every summarised value, and the lowest `confidence` of any of them (the minimum, because a product would decay with the record count and the worst record is the one to retry). Without it there is no `damage` and no report cost. `shapeAccumulator({ maxPaths? })` summarises values as they arrive, for a stream or a log read in chunks: `add` each item of `parseStream` (or of `parseManyAsync`) and read `summary()`, which equals `shape` over the whole text; each value can be released once added. It is its own import, so a stream caller ships no whole-input reader. Rust: `AzaJsonShape::new(max_paths)` and `add(&item)` do the same for `parse_many` and stream items. `mergeShapes(summaries, { maxPaths? })` folds summaries from separate calls (shards, files, pieces of a stream) into the summary one call over all of them gives, `values`, `complete` and `damage` included. `shapeToJsonSchema(shape)` writes what was seen as a JSON Schema: `type` lists every type met at a path and `required` the keys present in every object there. It writes no length or count constraints, because a sample's lengths are no rule and would refuse the next record. Each is its own import, so an app that only summarises ships neither.

### What we deliberately do not build

- **A mandatory token visitor.** Ordinary callers should not assemble tokens. Selected scalar
  fragments remain in scope because one selected string can exceed memory; fragment batches can
  cross native boundaries without a callback per token.
- **Deferred source-backed access.** It can avoid work when fields are chosen after parsing starts,
  but retains input and adds lifetime rules. The first API excludes it; getters and indexes are
  possible mechanisms, not inherent requirements or sufficient reasons to reject the capability.
- **Value substitution during recovery.** It can avoid intermediate data, but couples recovery to
  caller code and its failures. The first API keeps transformations separate; this does not claim
  a later caller transformation always has the same memory cost.
- **Restorable parser checkpoints.** The first API excludes saving state across process restarts.
  Ordinary incremental feeding and pausing between pulls are different and remain in scope.

## Streaming

Two different jobs live here, and treating them as one is the mistake to avoid:

- **Values as they finish** — a log of JSON lines, a model emitting one object after another.
- **The value while it is still being written** — showing a form filling in as the model types it.

### Values as they finish

Chunk boundaries do not frame JSONL records. `parseStream` uses the same root detection as `parseMany`, so `[1]\n[2]` yields two arrays; a root with no mark of data is held until the next root or the end of input shows it stands alone, so the last one arrives at the end. JSONL whose lines may be cut off needs complete-line framing followed by `parse` per line, because a line cut inside a string otherwise continues into the next. Rust `records` does that framing itself: when a value is still open and the next line is a JSON object on its own, that line starts the next record.

Default iteration yields ordinary `AzaJsonResult<T, AzaJsonStreamFailure<T>>` items. Root-local policy refusal
yields a failed result and permits the next root; limits, invalid input, source failure, and abort
are terminal. A source with no recognized root yields `no-json-found` once; an unmatched selector
over recognized roots does not. Never return partial recovery as a successful item.

With `summary: true`, append one `{ kind: "summary", complete, roots, matches, unmatched }` item
after normal exhaustion or a delivered terminal failure. `unmatched` contains selector indexes;
`complete` means the whole source was examined. Summary items have no `ok` field, so an ordinary
result cannot collide with them. Consumer exit suppresses further items, including the summary.

`roots` counts recognized roots, including refused roots. `matches` counts successfully delivered
matches, or started scalar occurrences in fragment mode; without selection it is zero. `unmatched`
lists selectors with no such delivery, not keys proven absent from refused or unread source.

```ts
import { parseStream, select } from "partial-json-repair";

for await (const result of parseStream(chunks)) {
  if (result.ok) useValue(result.value);
  else handleFailure(result.failure);
}

for await (const item of parseStream(chunks, { select: select([["id"]]), summary: true })) {
  if ("kind" in item) showUnmatched(item.unmatched, item.complete);
  else if (item.ok) useValue(item.value);
  else handleFailure(item.failure);
}
```

### HTTP frameworks and native streams

Read original request bytes, never through a framework's JSON body parser. `request.text()` can
decode a UTF-16 or UTF-32 body as UTF-8 and garble it before recovery sees it. For an already bounded whole request,
recover asynchronously and use checked serialization to keep exact digits:

```ts
import { auto, parseAsync } from "partial-json-repair/async";
import { stringify } from "partial-json-repair";

export async function recoverRequest(request: Request): Promise<Response> {
  const bytes = new Uint8Array(await request.arrayBuffer());
  const result = await parseAsync(bytes, { execution: auto, signal: request.signal });
  if (!result.ok) return new Response(result.failure.kind, { status: 422 });
  const encoded = stringify(result.value);
  return new Response(encoded.ok ? encoded.value : encoded.failure.kind, {
    status: encoded.ok ? 200 : 422,
    headers: { "content-type": encoded.ok ? "application/json" : "text/plain" },
  });
}
```

For incremental consumption, pass `request.body` directly to `parseStream` with `request.signal`.
Await each downstream write before requesting the next item; always await `call.close()` in `finally`
and handle its typed failure. Native `ReadableStream` pull/cancel callbacks can expose the result
iterator without a background pump. This works when `ReadableStream.from` is absent too. Node
`Readable` and `IncomingMessage` inputs already implement the iterable protocol; no conversion is needed.

Wire either handler before framework body parsing:

| Framework | Raw request binding |
| --- | --- |
| Hono | `app.post("/recover", c => recoverRequest(c.req.raw))` |
| Elysia | `app.post("/recover", ({ request }) => recoverRequest(request), { parse: "none" })` |
| Fastify | Create `dispatch = getRequestListener(recoverRequest)` from `@hono/node-server`; call `reply.hijack()` and await `dispatch(request.raw, reply.raw)` in `onRequest`, before its JSON parser. Register the route too. |

The executable bindings in `bench/prior-art/http-server.ts` and request contracts in
`test/http-request-probe.ts` exercise real local HTTP requests and streamed responses. Framework
adapters own socket disconnect propagation; the library owns parser and source cleanup. Do not
buffer a streaming body with `.text()` first or decode byte chunks independently.

### Stream ownership

The iterable is single-consumer. `close()` stops delivery and returns the cleanup outcome;
repeated calls share the same cleanup attempt. Async streams also accept `close({ signal })` to
bound the wait: aborting that wait does not prove upstream cleanup completed. Early iterator
`return()` requests cleanup without waiting on a non-cooperative producer; callers needing its
acknowledgement await `close()`. Cleanup failures remain observable there even after iteration ends.
A close-wait signal failure returns `signal-failed` for that wait; other callers still observe the shared cleanup result.

Manual streams expose `feed(chunk)` and `end()` as lazy result iterators, `snapshot()` when a view
was configured, and idempotent `close()`. Each active drain owns its input until exhausted or closed.
With a requested view, `close()` releases scanner work but keeps the detached final view readable
through `snapshot()`, so abandoning input does not discard useful recovery. Release the stream handle
when that view is no longer needed; closing it does not erase snapshots the caller already holds.
Calling `end()` twice, feeding after end, or calling either after a failure that stopped reading
(a resource limit, or a refusal that ends the scan) returns `stream-closed`; no values are replayed.

```ts
import { createStreamParser, sharedView } from "partial-json-repair";

const stream = createStreamParser({ view: sharedView });
try {
  for (const result of stream.feed(chunk)) handleResult(result);
  const snapshot = stream.snapshot();
  if (snapshot.ok && snapshot.value !== undefined) render(snapshot.value.value);
  else if (!snapshot.ok) handleFailure(snapshot.failure);
  for (const result of stream.end()) handleResult(result);
} finally {
  stream.close();
}
```

An abort does not run normal EOF repair. Return only recovery already available without consuming
more source. A source exception may finish its retained prefix under the recovery policy, attached
to `source-failed`; this distinguishes failed delivery from an explicit request to stop work.

- `feed(chunk)` yields the results its chunk completed, after any an earlier unread `feed()`
  completed; `end()` yields only what is still undelivered. Each value arrives exactly once. A
  root completes when the character after it arrives (a touching comma would start a list), so a
  root that ends its chunk arrives with the next `feed()` or with `end()`; a stop before then
  returns it as complete recovery.
- Release delivered roots when no pending selected result or snapshot needs them; do not retain a history.
- Leaving early requests source cleanup and stops parser-owned delivery; it does not prove an
  arbitrary producer stopped or its underlying resource closed.

Feeding in slices limits one synchronous call, not total event-loop occupation. A loop over
immediately available chunks may still starve other work; yield cooperatively or use a worker
when responsiveness requires it. A pending producer read needs a cancellation-aware adapter.

**Responsiveness needs a measured work bound.** Synchronous `parse()` occupies its caller until
it returns; an abort scheduled on that same thread cannot interrupt it. Measure clean and damaged
inputs, wide and deep trees, large scalars, and requested reports on the actual runtime. Historical
single-shape timings do not establish a universal input-size threshold or repair-cost ratio.
Main-loop work targets at most 4 ms between yields, warns above 8 ms, and flags optimization above
32 ms. These targets guide later optimization; slowness alone never blocks development, review or
release. Measure event-loop delay, cancellation latency, complete-call latency, throughput and CPU
together, and record timing misses without disguising them as correctness or cleanup failures.
The same-thread async driver must yield after a measured work quantum even when a large skipped value
produces no result. It should do enough useful work between yields to avoid scheduler overhead; input
units alone cannot define that quantum because syntax, enabled features and terminal projection change
its cost. `auto` keeps small work inline and schedules the rest cooperatively; a forced worker runs
it in a lazily started worker, reused on Node, Bun and Deno and ended when idle in browsers.
Background executors poll cancellation without host-task yields when they own an independently
observable cancellation state. The execution strategy is fixed once before consumption. A planner
that lets `auto` choose a worker must measure scheduling, transfer, startup, queueing, cancellation
transport, worker readiness and finalization (`docs/DESIGN-REVIEW.md` F7b). Synchronous calls remain
explicitly synchronous.

### The value while it is still being written

`view: sharedView` or `view: ownedView` enables JavaScript `snapshot()`; no view is built by default, and a
stream parser built without one has no `snapshot` member in its type, so the omission is a compile
error rather than a runtime failure. A `shared` snapshot is read-only by contract: its open-container
copy is unfrozen only for speed, and pulls with no input between them return the same object, so a
caller's change shows in the next pull. Modify an `owned` snapshot instead.
It returns a typed result containing `undefined` before a root is available, otherwise a snapshot
`{ value, valueIndex, complete, cut }`. A refused or stopped root returns a failed result
with any snapshot under `failure.recovered`. A recovered null is not absence. `cut` is present
exactly when `complete` is false: `path` (keys and indexes from the root), `kind` (`string`,
`number`, `missing`, `discarded`, `between` or `literal`) and, when the source left a token unfinished, `text`. Mid-stream a number or word still arriving is held back: its item is `missing` with its characters in `text`, or `discarded` without text when a storage bound discarded that spelling. `complete` is root finality, not source exhaustion.
Retain only the current root for views; a delivered root is released when the next root begins,
unless the caller holds a detached snapshot. No hidden stream history is promised.

**A plain view is pulled when the caller is about to draw; requested automatic previews are coalesced through ordinary iteration.** A model can emit tokens faster than a screen paints, so producing a view per source chunk wastes copies and consumer work. Both routes must preserve demand rather than queue a snapshot for every token.

Which view, declared once when the stream parser is built — the same rule as the report, and for the
same reason: the choice changes what the parser does internally and cannot flip mid-stream.

- **shared** — stable protected snapshots reuse unchanged branches. Finished branches are frozen
  once, as they close, because they are shared. The per-snapshot copy of the open containers is
  never frozen, on any runtime: it belongs to that snapshot alone, so a caller's write to it cannot
  reach parser state. Copying an open container costs its width as well as depth. A pull with no
  `feed` or `end` since the previous pull returns the same object. Sharing helps reference-based UI
  checks, but does not guarantee the rendering cost.
- **owned** — a full copy the caller may keep and modify. Cost is the whole tree, every time; never
  reused between pulls, because the caller may have modified the previous one.
- **unfrozen sharing** — pass `view: unfrozenSharedView` to share completed branches without freezing them. Open containers are still copied, so later input preserves held snapshots; callers MUST keep shared branches read-only. This changes caller-write protection only, never recovery, dangerous-key handling, limits or cancellation. Use `{ ...STREAMING_PREVIEW, view: unfrozenSharedView }` for marked previews or override `NETWORK_PREVIEW` the same way. Ordinary parsing already skips freezing; this option removes only requested shared-view protection.
- **live inspection** — pass `view: liveView` and read `current()`, or use `LIVE_PREVIEW` for ordinary push/pull updates tagged `kind: "live"`. Containers follow parser progress; scalar values and completion metadata describe the reading when taken. Lazy read-only proxies prevent writes, including through nested properties and descriptors, without copying or freezing the value tree. Growing strings remain visible. Each accessed container needs a cached proxy and reads pass through traps; use stable snapshots when retaining past states or relying on changed-branch identities. Live inspection exposes no `snapshot()` method; cut paths, failed recovery, cancellation and source cleanup keep their ordinary meanings. These proxies are for same-thread reading, not structured cloning; use `ownedView` when transferring a snapshot.
- **borrowed** — Rust can express a scoped borrow. A JavaScript callback cannot prevent retaining
  its argument or mutating a nested object. Do not expose an unprotected live tree there; a shared
  protected snapshot or enforced read-only view must preserve parser state. Rust alone exposes
  `view()` as a borrow tied to the parser; feeding requires that borrow to end. A failed view is an
  `AzaJsonViewFailure` with the `failure` and what is `recovered` so far; `detach()` returns
  the failure with that value in it, to keep.

**What is still arriving is reported beside the value.** By default, nothing is appended to mark
incompleteness: the snapshot's `cut` identifies the unfinished path so a renderer can show it without
changing the recovered content. An explicit `cutSuffix` adds the caller's chosen marker to cut
strings; `cut` remains available to distinguish that marker from source content.

For ready-to-render values through the normal stream API, pass `STREAMING_PREVIEW` to `createStreamParser`, or spread it into `parseStream` options. It enables shared snapshots and `cutSuffix: true`: strings show received content before their closing quote, already marked with `…`, so the renderer needs no path lookup or string processing. The marker disappears when that string closes, even while its parent remains open; completion metadata stays available. No separate recovery call is required. Default calls preserve source text without a marker.

The preset delivers revisable previews through the ordinary iteration as `{ kind: "preview", outcome }`; `outcome` uses the normal `{ ok, value }` or `{ ok, failure }` envelope, with completion metadata and refused or stopped recovery. A preview is distinct from a completed value, so it must not be accumulated as another root. Pull streams coalesce updates across ready chunks and deliver available progress while awaiting input, including within one large chunk, without caller polling; push streams deliver previews as their feeds are consumed. Default streams still deliver only their requested values, fragments and summary. Preview cadence is automatic; snapshots retain their existing copying cost for open containers, so preview delivery alone does not provide changed-content network transfer.

A preview may have `complete: true` when its closing delimiter has arrived but lookahead still holds its delivery. Render that available root immediately; only an ordinary root outcome counts as completed-value delivery. Later context may still revise a held candidate.

A view, preview or stopped recovery shows an open string's most likely reading: bytes the parser is still judging (a quote of the other kind, a raw line break, comma or closer that may end the string, a CR before its LF) appear as text, because most input is closer to correct JSON than not. Later input revises that reading when it proves the bytes were structure, so treat each reading as a replacement. Fragments never revise delivered text: they withhold judged bytes until the input decides.

Scanner checkpoints, host cooperation and publication have different jobs: checkpoints bound resumable work, host yields let callbacks run, and publication asks the consumer to process new state. Streaming and already-available input must use bounded cooperative work without publishing every checkpoint or source chunk. Provide ready presets for real-time UI use and network publication, with independently configurable work budgets and publication intervals. Defaults must work without tuning; coalesce pending previews, respect demand, and measure copying, scheduling, throughput and latency across the whole call before choosing their values. Network publication must not delay completed values, failures or cancellation.

Pass `pacing: streamPacing({ workMilliseconds, publicationMilliseconds })` to tune a stream. Import `streamPacing` from the package; it validates and captures the settings once, keeping configuration code out of consumers that use only defaults. `workMilliseconds` is a positive finite active-work budget between host yields; `publicationMilliseconds` is a nonnegative finite interval between requested previews. Omitted or null fields use defaults. Publication settings do nothing unless previews are requested; neither setting changes scanner slices, recovered content or completed-value delivery. Concurrent operations share host time and honor the smallest active work budget, so a throughput-oriented stream cannot override another active stream's responsiveness request. These are scheduling targets, not hard real-time guarantees: an indivisible host operation can overrun them.

Publication timers must preserve requested intervals across native rounding and delay limits; a timer clamp must never turn a long interval into rapid updates. Manual synchronous feeds flush requested previews as their drains are consumed; cooperative work budgets apply to the asynchronous pull driver.

| Preset | Caller job | Host-work target | Preview interval |
| --- | --- | --- | --- |
| `STREAMING_PREVIEW` | Show growing strings in a UI, marking unfinished text with `…`. | 3 ms | 4 ms |
| `NETWORK_PREVIEW` | Publish less frequent snapshots, preserving unmarked source text and completion metadata. | 3 ms | 32 ms |

Both presets deliver the first useful preview promptly and completed results immediately. The network preset reduces intermediate serialization and consumer work; it does not select a transport or encode changed-content messages. A larger host-work budget is available through `streamPacing`, but a slower publication interval alone is no reason to delay cancellation and other requests. Full snapshots still copy open containers; the work target cannot bound an indivisible native copy or the caller's rendering work.

Rust's `preview` feature offers the same UI and unmarked network presets. With `std`, `.with_pacing(AzaJsonStreamPacing { work_microseconds, publication })` separates a positive work budget from the publication `Duration`. For asynchronous network input, use `NETWORK_PREVIEW.parse_stream_async(source).with_timer(tokio::time::sleep)`: the application supplies its runtime's cancellable sleep future, and the library owns at most one pending wait. Completed results and source failures bypass that wait; dropping the stream cancels it, and `into_source()` returns a producer that needs asynchronous shutdown. Without a timer, previews flush before waiting for more input; without a clock, checkpoint-based cooperation and geometrically spaced snapshots remain available.

A string snapshot shows recovered content available so far; requested diagnostics identify any
reinterpretation. Hold incomplete escapes rather than invent missing digits. Do not show unfinished
numbers, bare words, or keys: `1` of `123` is a different number and `tr` of `true` is not a value.

#### A held snapshot stays stable; a later one can differ

After `{"a":1,`, a snapshot may contain `a: 1`; the later suffix `"a":2}` changes the next
snapshot to `a: 2`. The earlier snapshot must still contain `a: 1`. Duplicate-key handling and
recovery can revise unfinished data, so snapshot stability must not imply finality.

A root with no mark of data (`[1]`, `"top"`) stays in view after it closes, with `complete: false`,
until what follows shows it stands alone; prose after it (`"top" today`) withdraws it from the next
snapshot, as the whole parse refuses it.

#### What changed since you last looked

In TypeScript compare shared branch identities between retained snapshots: an unchanged branch is the
same object. A Rust view is borrowed and has no such identities, so there call `changes()` on the stream
after each `feed`: it tells the text a string gained, each new member or item, and each container that
closed since the last call. Damage read another way can change what was shown before; the call then
tells the whole value again, so applying every change always gives the current view.

### Going at the consumer's pace

- `parseStream` requests the next chunk only after draining the current chunk's output and receiving
  another consumer pull. This bounds parser-owned prefetch, not buffering inside an upstream source.
- `feed(chunk)` returns a lazy iterator, not an eager result array. A later `feed`, `end` or
  `snapshot` first finishes an unread drain into a held queue; the next iteration read delivers the
  held items first, so every value is delivered exactly once. Held items count toward `maxRetained`;
  past it the oldest unread items are dropped and reported, so an unread stream cannot grow memory
  without bound. One non-terminal `{ ok: false, failure: { kind: "unread-dropped", count, limit } }`
  stands where they would have been, and the stream goes on; a fragment occurrence goes whole, its
  later pieces through its `end` with it, because a lone later piece would be wrong text; under `failFast` the stream ends with `limit-reached` / `unread` after every held item.
- Retain a supplied byte view unchanged until its drain finishes. Breaking that drain closes the
  manual parser and releases its pending input; resuming requires a new parser, not an implicit replay.
- Check cancellation before delivering another buffered result. Request `return()` or `cancel()`
  once and distinguish that request from acknowledged cleanup. Consumer exit does not authorize
  draining the remaining source merely to obtain a final summary.
- `maxBuffer` bounds scanner-owned input carry, not the borrowed active chunk, recovered tree,
  diagnostics, snapshots, selected pending values, or caller-retained results. Describe each category's
  release condition; do not advertise a total-memory bound supplied by only one category.
  Raw text retained for quote replay counts even after it leaves the scanner window.
  Only two things grow that carry: the replay a doubtful quote or line break inside a string keeps
  until a later quote decides it, and a top-level bare token still undecided. Past the bound the
  first is decided as content, which keeps every character of the string and gives up only the
  reading that the string ended there (`replay-cut`); the second is dropped whole (`scalar-cut`).

### Selected scalar fragments

Import `decodedFragments` and use `parseStream(source, { select: select(paths, { fragments: decodedFragments }) })`, or the same options on
`createStreamParser`, to process selected scalar contents. Quoted strings and proven unquoted strings
leave incrementally; trailing whitespace and a possible high surrogate stay pending. Numeric and literal
candidates buffer until their recovered type and spelling settle. Use source-text fragments below
when those candidates must leave without retaining their complete spelling. Fragments are
a selection setting, so they cannot be requested without one; a whole-input verb refuses them with
`fragments-stream`. They imply source-occurrence delivery, and cannot request final matches or live snapshots at the same
time. A selected container yields `non-scalar-selection` and nothing of its own; scalars selected
inside it are still delivered, so one selector may name both.

Each successful decoded-content result contains one fragment with `kind: "start" | "data" | "end"`:
`start` supplies an occurrence ID, root index, path,
matching selector indexes, and scalar kind; `data` supplies that ID and a bounded text piece;
`end` supplies that ID, the final source span, and `complete`, which is `false` when the input
ended inside the value: a string without its closing quote, or a number more input could extend.
Strings yield decoded content, numbers their recovered spelling (`1.5000` becomes `1.5`), and
literals their spelling. An `end` confirms only that occurrence, not that a
later duplicate ancestor will preserve it. A terminal failure closes every unfinished occurrence
without fabricating successful end fragments.

Keep received fragments when handling a terminal failure. For example, after delivering decoded
text, a source failure can return cut metadata with an empty match list; it does not rebuild
the emitted prefix.

A decoded-content start fragment must name the recovered scalar kind. More input can turn a bare number prefix
into a string, so wait until its kind is known.

Do not split a completed surrogate pair between string fragments. Hold only the decoder tail,
escape state, and the bounded pending piece; large selected strings must not create a hidden full
value. Numeric fragments are not partial numbers callers can use in arithmetic. Fragment sizing
is an internal batching choice, and chunk boundaries are not part of the value contract.

An apparent mismatched quote can change where a value ends. Its undecided suffix counts toward
`maxRetained` and leaves only when that interpretation is settled.
The decoded prefix shared by both interpretations leaves immediately; settlement never repeats it.

Large final text still arrives in bounded pieces at EOF. Splitting delivery preserves the scalar
type, source span and completion, including requested `cutSuffix` content.

Emit scalar fragments only after JSON candidacy is established. An undecided top-level bare token
still obeys `maxScalar`; bounded early delivery cannot also wait for unlimited future context.
Incremental delivery inside an established object or array must not retain the whole scalar.

#### Bounded source-text delivery

Use `fragments: decodedFragments` for decoded strings and recovered numeric spelling. Use
`fragments: sourceFragments`, importing `sourceFragments` from the package, for copying an oversized
selected scalar without assembling it in memory. The imported capability keeps its implementation
out of consumers that use ordinary selection or decoded fragments.
Source pieces must contain its original spelling, including quotes and escapes; they are not repaired
JSON. Byte input follows the same UTF-8 decoding and replacement rules as every other call.
Do not append a generated `cutSuffix` to source pieces.

A source start must identify the occurrence without guessing its recovered type. Report that type
at completion, or an incomplete missing value if EOF leaves nothing recoverable. Preserve occurrence
IDs, chunk-local positions, policy refusals and bounded ambiguity carry. Cancellation or source
failure must preserve already delivered pieces and return typed failure without a successful end.
Classify the token through the shared scanner without constructing its complete recovered value.
The source representation must remain removable from consumers that do not request it.

### Which core serves which stream

Measure complete-value delivery and live snapshots separately. Slow model output is one workload;
buffered bursts, replay, large values, and requested reports can have different costs. Native
snapshot adapters can transfer changes or shared representations instead of rebuilding the whole
tree on each read; their added complexity must earn its place in measured caller workloads.

Use one authoritative recovery state per stream. Choose an engine that can honor its requested
outputs; unsupported capabilities require fallback or a typed refusal when the caller forces an
engine. A TypeScript live-view path is a valid baseline, not a proven universal winner or an
excuse to run a second scanner over the same stream.

## Transferring repaired values

Use `encodeUpdateBytes(readings, onFailure, options?)` when a network body needs bytes directly. The required handler receives backend failures locally; recovered data remains transferable. The returned async iterator owns encoder cleanup, including early exit and a pending source read. A throwing handler stops transmission and releases the source. The optional signal has the same meaning as on `encodeUpdates`.

For Fetch handlers, wrap the bytes with `ReadableStream.from`: `new Response(ReadableStream.from(encodeUpdateBytes(readings, onFailure)))`. In Node, import `ReadableStream` from `node:stream/web`; a Hono handler returns the response directly. Node HTTP pipelines use `pipeline(Readable.from(encodeUpdateBytes(readings, onFailure)), response)`. These native bridges own network backpressure and cancellation; no manual result filtering, byte queue or framework-specific codec is needed. Use `application/octet-stream` for the response body, and pass `response.body` directly to `decodeUpdates` on the client.

Do not pass an async iterator directly to Node 24.22.2's `Response`: cancelling a pending read can throw an uncaught closed-stream error in its native body adapter. The Web-stream bridge above preserves cancellation on that runtime; it also avoids relying on the async-iterator body extension.

Create the source inside each request handler; share immutable rules, never an active iterator. `openSource` and `openReadings` below stand for the application's per-request producer, and `onFailure` handles failures on the server. Await or catch a Node pipeline's promise, including expected client disconnects.

| Server | Body integration |
| --- | --- |
| Native Bun | A `Bun.serve` fetch handler returns `updateResponse(openSource(request), request.signal)`. |
| Elysia | A route returns `updateResponse(openSource(request), request.signal)` using its `request` context field. |
| Hono | A route returns `updateResponse(openSource(c.req.raw), c.req.raw.signal)`. |
| Fastify | A route uses `reply.type("application/octet-stream").send(Readable.from(encodeUpdateBytes(openReadings(request), onFailure)))`. |
| Native Node HTTP | Use `pipeline(Readable.from(encodeUpdateBytes(openReadings(request), onFailure)), response)`. |

```ts
import { ReadableStream } from "node:stream/web";
import { encodeUpdateBytes, parseStream, NETWORK_PREVIEW } from "partial-json-repair";
import type { AzaJsonChunkSource } from "partial-json-repair";

export function updateResponse(source: AzaJsonChunkSource, signal: AbortSignal) {
  const readings = parseStream(source, { ...NETWORK_PREVIEW, signal });
  const bytes = encodeUpdateBytes(readings, failure => console.error(failure), { signal });
  // Node and DOM declarations disagree on BYOB reader types; this native bridge emits only bytes.
  const body = ReadableStream.from(bytes) as globalThis.ReadableStream<Uint8Array>;
  return new Response(body, {
    headers: { "content-type": "application/octet-stream" },
  });
}
```

`encodeUpdates(parseStream(source, NETWORK_PREVIEW))` yields typed local results whose successful values are UTF-8 wire bytes. Send those bytes through the application's transport. Only repaired values cross the wire: parser errors, repair diagnostics, source positions, summaries and completion metadata stay on the backend, with no option to transfer them. Handle failed encoder results locally; an input failure's available recovered value can still produce a subsequent wire update. The parsed source's outcomes and reports remain unchanged.

`decodeUpdates(response.body)` accepts the same text/byte source shapes as `parseStream` and yields protected, stable values. Use them directly for rendering; held readings remain unchanged, so copying every update is unnecessary. Treat previews as replacement readings for the current display. Both calls accept `{ signal }`; omitted or null settings use defaults. Consume failed outcomes and call `close()` in `finally`; separately close a parsed source when its cleanup acknowledgement matters.

```ts
import { decodeUpdates, encodeUpdates, parseStream, NETWORK_PREVIEW } from "partial-json-repair";
import type { AzaJsonChunkSource } from "partial-json-repair";

export async function* responseBytes(source: AzaJsonChunkSource) {
  const parsed = parseStream(source, NETWORK_PREVIEW);
  const encoded = encodeUpdates(parsed);
  try {
    for await (const packet of encoded) {
      if (packet.ok) yield packet.value;
      else console.error(packet.failure); // Backend only; send no error packet to the client.
    }
  } finally { await encoded.close(); await parsed.close(); }
}

export async function receiveValues(body: AzaJsonChunkSource) {
  const received = decodeUpdates(body);
  try {
    for await (const result of received) {
      if (result.ok) console.log(result.value); // Replace the displayed reading.
      else console.error(result.failure); // A local receipt or transport failure.
    }
  } finally { await received.close(); }
}
```

Receipt applies each ordered frame before publication and preserves held readings. An incomplete, repeated or out-of-order frame fails with `invalid-transfer-value`; failures retain the last fully applied reading as `failure.lastUpdate?.value`. This describes transport progress, not whether the original JSON source completed. Exact-number values, undefined, non-finite numbers and lone surrogates keep their existing meanings; no ordinary JSON serialization is applied to recovered values themselves.

Every transfer must send only changed content, including corrections within values; unchanged content must not be retransmitted. Source completion alone does not repeat a value. Changed object member order remains observable in the received record, including when no field value changed.

The wire header identifies the protocol independently of the package version. Only one wire version is supported; unsupported headers fail before any update is applied. Unreleased formats may be replaced without compatibility support; compatibility applies only to formats in prior published releases. Operations use compact tuples and relative paths, retaining only the preceding path so repeated nested updates do not resend ancestor keys. Keep a stream's frames together and in order; paths and sequence numbers are local to that stream.

With Rust's separate `transfer-encode` feature, `encode_updates(readings)` takes an iterator of owned `AzaJson` values and yields UTF-8 packets for the same receiver. Supply recovered or normalized values after handling their source outcomes locally; errors and reports are not wire input. The encoder takes ownership of its source and retains only the preceding reading. Dropping it stops consumption and releases that state; consuming it to the end releases the source and emits the terminal frame. Equal readings produce no repeated update.

Rust's separate `transfer-decode` feature provides `decode_updates(source)` for an iterator of `Result<Chunk, SourceError>` chunks implementing `AsRef<[u8]>`. Call `read()` to borrow each applied value; the borrow prevents advancing while that view is in use. Request `snapshot()` only when a reading must survive later reads. Values preserve UTF-16 text, exact numbers, aliases, cycles, sparse array extents and object member order through typed accessors. Failed receipt exposes the original source cause or an invalid-frame reason together with `last_update`; no partially applied frame becomes visible. Dropping the receiver releases its source, pending bytes and applied graph; a terminal frame releases the source while keeping the final value available.

## Normalizing recovered readings

`normalize(rule, reading)` transforms a recovered `{ value, cut? }` without changing it. Declare `fields` for an object, `items` for an array, or `{}` for an unchanged value; no kind tag is needed. Use `from: "heading"` for one source key or `from: ["title", "heading"]` for ordered alternatives. Nested paths use segment arrays, such as `from: [["payload", "title"]]`; dots in string keys stay literal. Use the same immutable rule object for every update; its own fields and conversion settings are captured once. Value rules choose the first present source path, including null, false, zero and empty text. Object rules merge declared fields from matching sources; array rules merge current candidates by index. Missing fields stay absent, and later corrections retract fields rather than retaining stale earlier output. Paths are relative to the current source; omission or null means the canonical field name, or the current value for a root or array item. `[[]]` explicitly selects the current value. Wrapper priority precedes alias priority. A preferred source of the wrong shape is preserved with a `wrong-shape` entry, including a null wrapper. Explicit kind tags remain accepted and must agree with the rule's fields.

The result has `present`, `value`, canonical `pending` records, `open` paths, `changes` with source paths, and the original `sourceCut` when present. Each pending record has a `path` and `state`: `open` means usable content that may change, and `withheld` means an unfinished source token or deferred conversion that is not usable yet. `open` is the path-only view, computed when inspected. These are local normalization facts, not parser success or validation. Check `present` before consuming a root; undefined can also be actual data. Source content stays in the original reading. Output owns selected containers, so later live updates cannot change a held result. Change order is unspecified.

Pass a normalized result directly to another `normalize` call to reuse a mapping in stages. Canonical `pending` records carry completion and token eligibility through renamed or duplicated fields and copied containers; `sourceCut` remains in the original input coordinates. A path-only `open` input describes growing usable content but cannot identify provisional source numbers. Passing only `.value` discards completion and is appropriate only for data already known to be complete.

Use `first: [rule, ...]` when alternatives need different conversions. It tries rules in order and stops at the first present value whose own shape or conversion succeeds. Null, false, zero and empty text remain present values. If every available alternative fails, its first source value remains available with issues; nested field issues do not reject an otherwise usable object. Use `collect: [rule, ...]` to gather usable values in order, optionally followed by `convert: "mean"` or another conversion chain. Missing or unusable branches do not become array entries; their issues remain inspectable. A collection can aggregate completed inputs while other inputs are still arriving, and marks that result open. Alternatives and collections select from the current scope unless their own `from` selects another container. Reuse the same child rule in several declarations; no preparation or per-update rule rebuilding is needed.

Inside a field, an alternative without `from` reads that field's canonical name. Setting `from` on `first` or `collect` selects the child's current input instead. Collection `open` paths use accepted output indexes, so later item conversions still recognize growing strings; scalar aggregates carry only the scalar's open path.

Object fields can explicitly select a scalar's current value with `from: [[]]` or an array member with an indexed path. For example, `{ fields: { text: { from: [[]] } } }` maps `"hello"` to `{ text: "hello" }`. Without a mapped field or pending conversion, a source of the wrong shape remains available with its issue. Use `first` to combine an ordinary object mapping with this scalar form.

Read shared outer metadata with `from: { root: "locale" }` or a nested root path such as `from: { root: ["metadata", "locale"] }`. Root means the reading passed to this call, before wrapper selection. `from: ["locale", { root: "locale" }]` prefers the current item's locale, then the shared one. A root alternative is read once at its declared priority, retains its actual source path, and preserves growing or withheld completion. It never inserts missing parent containers.

For list-or-singleton input, reuse one `itemRule` with `{ from: "rows", first: [{ items: itemRule }, { collect: [itemRule] }] }`. An existing array maps its items; a singleton becomes one mapped item. Explicit field selection keeps missing input absent, and present zero, false, empty text and null remain data.

Use `{ kind: "split", separator: "," }` or `separator: [",", ";"]` to turn text into a list. Separators are literal, with declaration order breaking ties; no regular-expression syntax is interpreted. Empty pieces and whitespace are preserved, so trim items explicitly if wanted. An empty separator string splits UTF-16 code units; separator lists require nonempty strings, and an empty list keeps the whole text as one item. Growing input keeps its final item open while earlier delimited items can feed later conversions. Multiple multi-character alternatives and splits of joined mutable inputs conservatively keep every item open because later input can change earlier boundaries.

An open path can name a withheld value that is absent from `.value`. Later normalization preserves and remaps that path without inserting placeholder data. A present alias still wins over a withheld candidate; actual own `undefined` remains present data.

Use `{ kind: "within", min: 0, max: 1 }` before scaling a fractional source. The inclusive check keeps eligible numbers unchanged and reports `out-of-range` otherwise; it does not clamp them. In `first`, a later branch can interpret another declared scale; in `collect`, an ineligible source contributes no value. If every branch fails, the original selected value remains available with its issues. Numeric strings require an explicit preceding `number` conversion, and growing numeric strings still wait for completion.

Explicit `number` conversion reads the whole completed string, including surrounding layout, leading plus or zeros, leading or trailing decimal points, exponents, hexadecimal/binary/octal prefixes and digit separators. For example, `"+2"`, `".5"`, `"2."`, `"0x10"` and `"1_000"` convert without caller-side cleanup. It keeps negative zero and uses exact numbers for magnitudes or integers that a double would change. Empty, unfinished or mixed text remains available with `number-syntax`; conversion never accepts just a numeric prefix. Source recovery remains unchanged.

Use `convert: "entries"` to turn a record's own enumerable data properties into `[key, value]` pairs, then map them with ordinary `items` rules and indexed selectors. Each key is complete; its value keeps the source's growing or withheld completion. Arrays and accessor properties are not converted. `convert: "string"` renders explicit scalar values, preserving exact-number digits and negative zero; it never turns a container into `[object Object]`. Compose pair selection with `collect` and `join` when a display needs `key: value` text, and keep container values structured instead.

Use imported `json` in `convert: json` to recover structured content encoded inside a string. Growing strings use streaming recovery, so unfinished numeric tokens stay withheld while partial text remains available. Finished strings use whole-input recovery; non-string values pass through unchanged. Inner completion follows the decoded paths through later normalization. A refused decode records `conversion-failed` with reason `json` and its typed `cause`, retaining available recovery. Ordinary normalization does not import the decoder or a parser.

Argument-free conversions are `"number"`, `"mean"`, `"trim"` and `"lowercase"`; their `{ kind: ... }` forms also work. Use one `{ kind, ...settings }` object for a configured conversion, or an ordered list for a chain. Configured steps are `lookup` with an exact string-keyed scalar table, `scale` with source and target endpoint pairs, `clamp`, `round` with `nearest`/`floor`/`ceil`, and `join` with a separator. Text cleanup is explicit: `trim` removes outer whitespace and `lowercase` applies locale-independent case conversion. Ordinary fields preserve prose, code, whitespace and case. Numeric strings must spell JSON numbers; exact magnitudes stay exact, and arithmetic refuses an inexact exact-number conversion. A failed chain preserves the original selected value and reports `conversion-failed` with its reason. Text joins and cleanup may show growing text; a numeric or lookup step still waits for completion. A calculated number from a partial collection can feed later arithmetic while retaining its open marker; incomplete source numeric tokens remain withheld. Invalid rules throw a configuration TypeError before the reading is accessed; recursive rules that revisit the same source preserve that source and report `rule-cycle`.

```ts
import { normalize, parse } from "partial-json-repair";
import type { AzaJsonNormalizationRule } from "partial-json-repair";

const rule: AzaJsonNormalizationRule = {
  from: ["payload", []],
  fields: {
    title: { from: ["title", "heading"] },
    score: { convert: "number" },
  },
};
const recovered = parse('{"payload":{"heading":"Hello","score":"12"}}');
if (recovered.ok) {
  const normalized = normalize(rule, recovered);
  if (normalized.present) console.log(normalized.value); // { title: "Hello", score: 12 }
}
```

For transfer, yield `{ ok: true, value: normalized.value }` for each present reading to `encodeUpdates`. Keep `changes`, `open`, source outcomes and errors in backend handling; none belongs in the transferred value. When a source fails, normalize its available `failure.recovered` separately without labeling that source successful.

Use the same rules with `parse`, `parseAsync`, stream readings, or another normalized result. Run conversions that depend on token completion before value-only transfer: a received string alone cannot reveal whether its source quote has closed. Receipt promises applied value updates, not source completion. Pure field remapping after receipt remains possible; do not treat omitted completion metadata as evidence that received source content is complete.

Rust's optional `normalize` feature exposes the same `normalize` verb for field and array mappings. Borrow an `AzaJsonNormalizationRule` with `Value`, `Fields`, `Items`, `Convert`, `First` or `Collect` shape and explicit `Current`/`Root` source paths; pass a successful parser outcome, stream snapshot, available `AzaJsonRecovery`, complete `AzaJson` value or prior `AzaJsonNormalized` by reference. Output owns its values and canonical pending paths; `value: None` means absent, while `Some(AzaJson::Undefined)` remains actual data. Rule links borrow their children, so deep mappings introduce no recursive configuration ownership.

`Convert` takes an ordered slice of explicit conversion steps; a failed chain retains its original selected value with a typed `ConversionFailed` reason. `Number`, `String`, `Trim` and `Lowercase` handle scalar conversion and cleanup. Growing numeric strings and unfinished arrays awaiting a mean remain withheld. `Mean` accepts finite numeric arrays; an exact-number leaf must have an exactly equal finite double representation, otherwise the original array survives with `InexactNumber`.

`First` tries rules lazily, accepts an otherwise usable object despite its child-field issues, and keeps the first failed source if no alternative works. `Collect { rules, convert }` gathers usable mappings in declaration order, omits rejected branches while retaining their issues, and applies explicit conversions to the collected array. Partial means remain usable and open as more contributors arrive; failed aggregate conversion preserves the collected array.

Enable Rust's separate `normalize-json` feature and import `JSON` as a conversion step to recover JSON-encoded fields. Growing strings use unfinished stream recovery; finished strings use ordinary parsing. Structured values pass through unchanged. Decoded completion follows canonical output paths, and each affected change's `json` report retains decoded cuts, limits or a typed failure; failed recovery data belongs to the normalized value rather than a second retained tree. Other conversions still preserve their original selected source on failure.

Rust conversion chains also accept `Round`, `Floor` and `Ceil`. `Round` uses ties toward positive infinity, matching JavaScript rather than Rust's away-from-zero tie rule; all three preserve negative zero and reject non-finite or inexact arithmetic input without discarding its source.

Use `AzaJsonNormalizationBounds::new(min, max)` for finite ordered inclusive bounds and `AzaJsonNormalizationScale::new([from_start, from_end], [to_start, to_end])` for finite endpoints with distinct source endpoints. These constructors return a typed error for invalid configuration; scale intervals may descend. `Within(bounds)` rejects out-of-range contributors before later conversions, `Clamp(bounds)` restricts a value to those bounds, and `Scale(scale)` maps it linearly. Failed chains preserve their original selected source. Reuse these validated configurations across readings.

`Join(&separator)` borrows an `AzaJsonString` separator, joins an array of strings, and preserves an existing string. Non-string items fail the chain without discarding its original source. Joined output preserves lone surrogates and carries one open root while any contributor is unfinished; later numeric conversion withholds that unfinished joined text until its source completes.

`Entries` converts a record into `[key, value]` pairs. Canonical array-index keys appear first in ascending order, followed by other keys in source order, matching JavaScript property enumeration; the original Rust object keeps its source order. Each entry key is complete, while its value retains the original member's completion under `[entry_index, 1]`.

Declare literal splitting with `AzaJsonNormalizationSplit::new([",", ";"])`, then borrow it in `Split(&declaration)`. The earliest match wins, with declaration order breaking ties. A single empty separator splits UTF-16 code units, including surrogate halves; an empty list keeps the text as one part, while mixed empty alternatives return `InvalidSeparator`. Finished pieces may feed later mappings while the final growing piece stays open. Contextual lowercase, joins and multiple separators containing longer alternatives keep all pieces open because later text can revise their boundaries.

Declare an exact string-keyed domain table with `AzaJsonNormalizationLookup::new([("yes", true), ("no", false)])` and borrow it in `Lookup(&table)`. Cleanup remains explicit; unfinished names stay withheld, and an unknown name preserves the selected source with `UnmappedValue`. Replacements use `AzaJsonNormalizationLiteral`: strings, numbers, booleans or explicit `Null`, including false, zero and empty text. Strings and ordinary numeric literals infer their scalar forms; exact-number replacements accept `AzaJsonNumber::Exact`. Containers and undefined cannot be replacements. Keys and text values can borrow independent owners; output always owns its data.

## Typed recovery

Recovery says what the bytes hold. Projection reads that recovered value against a shape the caller
declares. Conversion builds the caller's own value. They stay separate so a caller can always tell
what the input said from what a schema or their own code made of it.

**A schema is a map, not a law.** It steers recovery: which fields a partial lists, which union
branch it shows, which opt-in schema repair fits. It never refuses input, never fails or withholds a
value because the input breaks it, and never enforces value constraints (lengths, ranges, patterns,
counts, uniqueness): a model that ignores its schema still gets its value recovered, with the
mismatches reported. A caller who wants enforcement runs a validator of their choice on the result.

**Shapes.** A JSON Schema of any draft, an OpenAPI or Gemini schema object, any mix of them, in
TypeScript a Standard JSON Schema object (Zod, ArkType, Valibot), and in Rust a type with
`#[derive(AzaJsonRecover)]`. Each is read into one forgiving reading for every dialect, cached per
schema so repeated calls pay nothing; callers pass their schema as is and never compile it. It reads what shapes a value (`type` in
any case, `nullable`, `properties`, `required`, `additionalProperties`, tuple `items` or `prefixItems`,
`items`, `enum`, `const`, `anyOf`, `oneOf`, `allOf`, local `$ref` through `$defs` or `definitions`) and
ignores the rest. Keyword and type names are read the way people and models misspell them: case,
`_` and `-` are ignored (`anyof`, `additional_properties`), common aliases resolve (`props`, `defs`,
`$def`, `min`/`max`, `maxProps`, `minLen`), and so do type names (`int`, `long`, `float`, `double`,
`str`, `text`, `bool`, `list`, `dict`, `map`, `none`, `nil`). No schema is refused. Keywords it does not
recognize, `$ref`s it cannot resolve and `$ref` loops that read no input are listed as unrecognized,
as information about the schema; the rest still applies. The order of `unrecognized` entries is unspecified; each names its location by `pointer`.

**While input arrives**, every field is `absent`, `growing` (strings and arrays) or `done`. Numbers,
booleans and null are never shown until complete, so a partial never shows `12` that becomes `123`.
`null` is `done(null)`, never `absent`: missing and null stay different. `done` means this
occurrence is complete, not final: a later duplicate key, a dropped member or a refused object can
still change it, and each such change is reported. Final membership exists only when the input ends.
For `anyOf`/`oneOf` the partial shows the first branch, in declaration order, that the current
members fit; it may switch while its object is open.

**At the end**, the outcome is exactly `parse`'s: the recovered value, its completion, span and
report. Every place the value departs from the shape (a missing required field, a wrong type, a value
outside `enum`/`const`, no fitting or several `oneOf` branches, a member a `false` schema allows) is a
recovery error of its own kind, listed in the report's `departures` with its value path and value
index, when a report is requested. A departure has no source position, so it never sits among the
source-located `errors` and never counts toward `maxErrors`; it never fails, withholds or alters the
value: a caller who wants to retry a garbled reply reads `departures`. A caller-declared default
fills only a field that is still absent at the end, and the outcome lists every defaulted path, so a
default never looks like input. Converting into a Rust type that cannot hold the value (a missing
field without a default, a cut value) is a conversion failure that keeps the recovered value.

**Schema repairs** are switchable recovery kinds that typed projection applies, each listed in the
report's `fits` with its value path and counted in `confidence`: `schema-key-alias` (an unknown key
equal to exactly one field after case and `_`/`-` folding), `schema-key-typo` (an unknown key of four
or more characters one edit from exactly one field), `schema-number-cast` (a string spelling a plain
JSON number, to a field that wants a number and no string), `schema-extra-key` (drop a member the
shape forbids: `additionalProperties: false` or a closed type), `schema-candidate` (of several roots,
the first in source order that fits, when the first does not). All are on by default except
`schema-key-typo`: a typo match can put a value in a field the input never named (`prize` into
`price`). A field the input already spelled is never a match target, and two candidates match
nothing. Plain `parse` and `repair` never use them, and a build that never projects compiles none of it.

**Streaming hints** shape what a partial shows: `x-atomic: true` hides a value until it is complete
(a URL or id useless half-written), and `x-gate: ["kind"]` hides an object until those members are
complete (a tag that decides how the rest renders). Derived types write them with
`#[recover(atomic)]` and `#[recover(gate)]`.

**TypeScript** has two calls, each its own import, so an app ships only the walk it uses. Both take
the schema itself: a JSON Schema object, or a Standard JSON Schema object (Zod, ArkType,
Valibot), read through its input schema so partials show what the model wrote before any transform.
Nothing is compiled by the caller. A configured parser keeps the reading of each schema object it is given, so a renderer projecting every chunk reads one schema once (treat a schema as immutable once passed to a parser); a call without a parser keeps nothing and reads the schema per call. `project(schema, input, options?)` or `project(schema, input, parser, overrides?)` returns `parse`'s outcome after the schema
repairs, with `fits`, `departures` and `unrecognized` (what the schema held that steered nothing) in
the report. When a refusal retains a value, report how that value fits and preserve the original failure. Projection accepts `parse`'s options except `select`. `projectPartial(schema,
snapshot, parser?)` takes a stream snapshot or an outcome and returns the `AzaJsonPartialValue` a screen
should show. The package never runs a validator: enforcement is the caller's choice, so pass
`outcome.value` to theirs (a Standard Schema's `validate`, for one).

```ts
import { createStreamParser, ownedView, project, projectPartial } from "partial-json-repair";

const schema = { type: "object", properties: { title: { type: "string" } } };
const done = project(schema, '{"Title":"Hi"}'); // schema-key-alias: { title: "Hi" }
const stream = createStreamParser({ view: ownedView });
for (const _ of stream.feed('{"title":"Hel')) {
  // values completed by this chunk
}
const shown = stream.snapshot();
if (shown.ok && shown.value !== undefined) {
  const partial = projectPartial(schema, shown.value); // title: { kind: "string", text: "Hel" }
}
```

**Rust** takes the schema as a value too: `project_with(&schema, input)` and `project_partial(&schema, &value, cut)` on a parser, with `schema_of::<T>()` giving a derived type's schema; a parser keeps the readings of the schemas it was given (`schemas`), so projecting every chunk reads one schema once, while free functions keep nothing. A screen that redraws only what a chunk changed calls `partial_changes(&reading)` on a viewed stream after each `feed`, with the schema held by `read_schema`: each `AzaJsonPartialChange` carries the `node` to draw, its `path()` and, for a string that got longer, the text `added`. The node is the value that changed, or the one around it that the change can show, hide or read by another branch (`x-gate`, `x-atomic`, `anyOf`, `oneOf`). `project::<T>` (derived types) and `project_with` are distinct
from serde conversion, `parse_typed::<T: Deserialize>`: projection gives partials, schema repairs and
every departure from the shape; serde runs the caller's `Deserialize` and stops at its first error. A conversion failure
carries the recovered `AzaJson` value beside the serde error. Typed projection returns `AzaJsonSuccess<AzaJsonConverted<T>>`: `value.value` holds the application value and `value.replaced` lists lone-surrogate replacement paths, independently of requested diagnostics; `fail_fast` refuses those conversions. Serde's `flatten`, internally tagged and
untagged enums buffer through serde's private content type, which holds no 128-bit integer and no exact
number, so those arrive as the nearest double; such types should derive `AzaJsonRecover`.

## Inputs

One-shot input is `string | Uint8Array`. Streams produce chunks of those types; transports need
only expose the iteration or reader contract, not a parser-specific adapter.

- Accept sync and async iterables, or a Web Streams reader obtained through `getReader()`;
  validate returned chunks and reader results. A method name alone does not establish that contract.
- Pass a file's iterable or readable stream, not a file handle merely because it owns a file.
- Preserve decoder and token state across chunks, including split UTF-8, surrogate pairs, and escapes.
- Honour each byte view's offset and length; reading its whole backing buffer can expose unrelated data.
- Reject detached or out-of-bounds byte views with `invalid-input`, or `invalid-source` for an invalid producer chunk. Readable empty views remain valid input.
- Async byte calls read the initial visible window. If that range becomes unreadable between slices, return `invalid-input` with available prefix recovery; do not read later growth beyond the original window.

## Encoding

The byte-input contract is UTF-8, not a claim that every producer sends it. Validate
encoding and preserve the position of malformed bytes; converting into host strings can still cost work.

Accept the caller's existing representation. Avoid whole-input encoding or decoding merely to
reach another engine unless the measured complete path justifies that conversion.

- **Remove a leading UTF-8 BOM from repaired output.** Requested diagnostics report `bom-removed`
  at zero confidence cost; otherwise successful repaired text could still be refused by `JSON.parse`.
- **Decode UTF-16 and UTF-32 input marked by a BOM.** Recognize the longest mark first; do not mistake
  UTF-32 for UTF-16 or guess an unmarked encoding from arbitrary bytes. Positions stay in original
  byte units, and the mark is reported as a `bom-removed` repair at offset 0.
- Recognize a BOM only at the start of the logical source, allowing its bytes to span chunks;
  a later U+FEFF inside a string is data, not another encoding declaration.
- **Recover malformed UTF-8 with each package's cheapest replacement, while preserving byte provenance and useful surrounding content.** Rust replaces each malformed byte with `?` in the decoded text. This preserves byte positions and allows in-place replacement in owned storage. Borrowed input may require a copy. TypeScript uses the platform decoder's U+FFFD. Preserve surrounding content and report positions in the caller's input units. Requested
  diagnostics report `invalid-utf8` at the original bytes. The replacement is a recovery, not a
  refusal, so the value succeeds; it fails only when the errors it counts exhaust a set `maxErrors`, and
  then as `limit-reached` for `errors` with recovery attached. A genuine encoded U+FFFD or `?` in the input is not a
  repair.
- **A stream may mix text and byte chunks.** A position identifies the source chunk and its local
  offset in that chunk's units. Keep an incomplete UTF-8 tail across empty chunks; a nonempty text
  chunk cannot supply the missing continuation byte: finish that byte sequence with the malformed
  encoding policy before consuming the text. Never insert text into an unfinished byte sequence.

### Strings one language can hold and the other cannot

`"\ud800"` is legal JSON text, and `JSON.parse` gives you a JavaScript string holding half a
character. Rust's `String` cannot hold that at all — it is not a limitation of any parser, it is
what the type is.

Preserve the original code units, including lone surrogates. Check representability when a caller needs `str`.
The same issue applies to object keys, where replacement could merge previously distinct members.

This is a representation choice, not an impossibility: `serde_json` documents accepting unpaired
surrogates through its byte deserializer as WTF-8 while rejecting them for UTF-8 string targets.
See [the byte-deserializer contract](https://docs.rs/serde_json/latest/serde_json/struct.Deserializer.html#method.deserialize_bytes).

## Recovered values

- Objects, arrays, strings, numbers, booleans and null, with lossless representations where a host's
  ordinary type cannot preserve the required value.
- Repeated keys in TypeScript use last-value-wins replacement at the first position, matching native `JSON.parse` without retaining duplicate history; requested diagnostics identify overwrites. Rust keeps every member as written by default (`AzaJsonDuplicateKeys::Keep`: no check or index while reading, and nothing the input spelled is lost); `get` answers the last member of a name, iteration yields every member in source order, and stringify writes them as read. `AzaJsonDuplicateKeys::Resolve` gives the TypeScript answer and its report. Typed decoding hands a map target every member (a map insert keeps the last value; an insertion-ordered map keeps the first position too) and gives a target that refuses a repeat, such as serde's derived struct, one member per key at its first position with its last value.
- Ordinary fractional arithmetic uses floating point; exact mode preserves decimal values.
  Integer precision loss, overflow, and underflow instead produce an exact-number value.
- Apply dangerous-key policy where a key enters the tree; requested diagnostics report dropped
  members so callers can distinguish policy removal from source absence.
- Nothing found is `no-json-found`, returned as a failure value — never silent, never a guess. P2
  says be strict about whether the text holds JSON at all and P1 says never invent content, so "I
  found nothing" has to be something the caller can branch on rather than an empty object that reads
  like data. `parse` of the text `null` is a different thing entirely: it SUCCEEDS, with the value
  null, and the tagged failure is what keeps the two apart without anybody inspecting the value.
  At the root, an unfinished spelling such as `tru`, `-`, `1e` or `-In` alone supplies no
  evidence of JSON. With bare root words off, return `no-json-found` even with selection.
  Inside a recognized container the enclosing structure supplies that evidence, so cut rules apply.

### Exact numbers and JSON output

- **Preserve integer values and numeric range by default.** `9007199254740993`,
  `9007199254740993.0`, and `9007199254740993e0` are the same mathematical integer and need the
  same protection. `1e400` must not become infinity, nor `1e-400` zero.
- **Use `AzaJsonExactNumber` for exact values.** It retains a validated JSON number token, including
  signed zero and decimal spelling. Exact mode uses it for every number; ordinary mode uses it
  only where the numeric policy requires protection. `bigint` alone cannot preserve fractions.

`AzaJsonExactNumber` is a library-created type, not an object recognized by its JSON fields. Export
`isExactNumber(value)` for narrowing; a parsed object with a `text` field remains an ordinary object.
This identity is necessary inside arbitrary JSON data, unlike the outer result's structural `ok` tag.

Expose `text`, `toNumber({ allowRounding?: boolean })`, and `toBigInt({ maxDigits: number })`.
Conversions return typed results: number conversion is exact unless rounding is explicitly allowed;
overflow and nonzero underflow remain failures in either mode. Exactly representable integers may
remain ordinary numbers even outside the safe-integer range; parsing is not an arithmetic guarantee.
Integer conversion requires an integral value and a caller-supplied expansion bound. It converts
negative zero to `0n`, since BigInt represents integers, not numeric spelling. No implicit coercion.

`stringify(value, { maxOutput?, failFast?, keyOrder? })` returns `AzaJsonStringifyResult` and emits exact-number
tokens unquoted on every runtime. Its output bound, unset, is the text cap the stream limits share
(2^29 units, the largest string Node holds), so only output no host string could carry fails, typed
instead of a host throw; a value replaces it and any negative value or `Infinity` removes it. A part JSON cannot spell (a cycle, an accessor, `undefined`, `NaN`, a bigint, a function, a non-plain object, a value whose inspection threw) is written as `null`, keeping its key or index, and listed in `replaced` with its path and reason, so one bad field never costs the caller the whole document; `replaced` is absent when nothing was replaced. `failFast: true` refuses at the first such part instead. Exceeding the output bound always fails: no shorter text is the value.
`keyOrder: sortedKeys` writes the members of every object in the code point order of their keys, so equal values give equal text; it is an import, and any `(left, right) => number` of your own works in its place. A plain object cannot hold that order itself, because JavaScript lists integer-like keys first. Rust: `value.with_sorted_keys()`.
To change a recovered value, edit the plain objects and arrays `parse` returned and pass them to `stringify`: with `exactNumbers: true` every number nobody touched keeps its digits. Rust: `AzaJsonEditable`.
To list the members a schema has no property for, give it `additionalProperties: false` and call `project(schema, input, { diagnostics })`: each is named with its path as `schema-extra-key`. Rust's typed reads: `parse_typed_listing_unread`.
Do not call getters, custom coercion, or caller-defined `toJSON`. Proxy inspection can run traps;
convert their thrown errors to `invalid-value`, without claiming control over a nonreturning trap.
This is value encoding; `repair(input)` instead preserves source spelling.

Rust keeps `stringify(&value)` for defaults. Set `AzaJsonStringifyOptions::max_output` to a
`NonZeroUsize`, then call `options.stringify(&value)` for an explicit limit. The bound counts
encoded UTF-16 code units, including escapes and punctuation. Match
`AzaJsonEncodingFailure::NonJsonValue { value_kind, path }` or `AzaJsonEncodingFailure::LimitReached { limit }`
on failure; a success carries the text and `replaced`, and `fail_fast` restores the refusal.

Native `JSON.stringify` may use an exact number's `toJSON` only when `JSON.rawJSON` is supported;
otherwise it must fail visibly, never round, quote the number, or expose its fields. Use the library's
`stringify` for portable typed failures. The raw-number capability is defined in the
[ECMAScript JSON contract](https://tc39.es/ecma262/2026/multipage/structured-data.html#sec-json.rawjson).

Explicit JavaScript extensions `undefined`, `Infinity`, and `NaN` are distinct from numeric
overflow in JSON text. JSON output cannot represent those extensions unchanged: `repair` writes each as `null` in place
and reports it as `non-json-literal`, while `stringify` of a caller's value returns `non-json-value`.

### JSON inside a JSON string

Tool calls put JSON in a string: `{"tool":{"arguments":"{\"city\":\"Paris\"}"}}`. Cut a model off
mid-argument and the damage is nested — a truncated string in the outer document holding a truncated
document of its own.

Parse the outer value, check its outcome and field type, then parse the embedded string.
Keep the two outcomes separate: recovering the outer string does not prove its contents are JSON.
No recursive option is needed, and ordinary strings remain strings unless the caller asks to parse them.

## Source positions

`at` on a repair or an error, and `start`/`end` on a span, are positions: an `offset` into the
input the caller handed us, the `unit` it is counted in, and for streams the `chunk` it belongs to.
Hand us a JavaScript string and the offset indexes that string. Hand us bytes and it is a byte
offset.

The purpose is to locate the caller's own source without requiring a second representation.
String offsets count UTF-16 code units in JavaScript; byte offsets count bytes. A byte position
inside an invalid sequence is not automatically a valid Rust string-slice boundary. All streams
use chunk-local positions, including empty chunks in the chunk count, because later chunks may
change representation. A span may have endpoints in different chunks; never revise an emitted position.

For the comma in `{"é":1,}`, the text offset is 6 and the byte offset is 7; for `{"🙂":1,}`,
they are 7 and 9. ASCII-only tests cannot establish that an adapter preserves these units.

Preserve caller-visible input even when an adapter changes its physical representation.
JavaScript text can reach Rust through a lossless encoding; an adapter must not replace lone
surrogates or return byte offsets when the caller supplied a string.

Two things follow for whoever builds this:

- Conformance needs text, bytes, and mixed chunk boundaries, not only a byte-input happy path.
- Native adapters must map reported positions to the original input units. Do not prescribe a
  per-character counter or an unconditional transcoding pass before measuring the actual adapter.

`AzaJsonParseError` includes line, column and bounded context, also in typed refusals without reports.
Configuration and source failures need no source position; do not invent one.

## Key order

JavaScript returns ordinary objects, with integer-index keys enumerated in numeric order and other
keys in insertion order. Rust preserves insertion order and supplies a JavaScript-compatible traversal
for cross-runtime comparison. Updating a duplicate key changes its value, not its first insertion position.
Do not substitute a `Map` or normalize away order in the conformance comparison.

Use `repair()` when original member order or numeric spelling matters. It edits source text instead
of serializing a value, so untouched source spans retain their spelling and order.

## Implementation acceptance

Check each implementation through its public calls. Measure the default with optional paths present but unused, then measure the requested behavior separately. An average across routes can hide a regression.

- Test public calls on clean, damaged, refused, empty, limited, and cancelled input, with reports on and off.
- Compare text, bytes, mixed chunks, and every split of short adversarial inputs across engines.
- Check repaired output with an independent strict parser; compare exact-number tokens without rounding.
- Compile real TypeScript and Rust callers, including invalid calls that must fail type checking.
- Exercise installed artifacts through their actual Node, Bun, Deno, browser, native, and WASM entry points.
- Measure optimized builds on clean and repaired input, including copying, crossings, selection, and reports.
- Check retained memory after delivery, early exit, retained snapshots, and large scalar fragments.
- A green TypeScript suite alone does not establish Rust, native, WASM, browser, or performance conformance.
