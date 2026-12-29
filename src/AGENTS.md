# src/ — design invariants

These rules protect the core design. Root `AGENTS.md` wins on conflict; `HLD.md` owns guarantees and
`docs/API.md` owns the public contract. Use the corpus to compare caller outcomes under matching explicit settings. Rust and TypeScript choose defaults independently.

## Reading input

- Apply root Core before adopting grammar or host restrictions; reference-parser agreement is evidence, not a caller job.

- Read byte brands, dimensions and windows through native storage access, never caller-overridable methods or getters; direct, streaming and worker routes must consume the same visible bytes.
- Reject detached or out-of-bounds byte views through the existing typed input failure. Their brand survives and their native length can be zero; that must not make unreadable storage an empty chunk. Validate without caller hooks or writes, including when a shared view grows.
  Capture the initial visible byte count for resumed reads; stay inside it and fail if that range becomes unreadable. Keep available decoded and built recovery rather than treating a shrunken window as EOF or letting a native exception escape.
- **Scan once. The scanner calls the builder DIRECTLY.** No event bus: one consumer is a seam where
  nothing varies, paid per token in the hottest loop.
- **The scan buffer also owns diagnostic context.** Rewind by moving the cursor; keep the bytes.
  Streams and incremental whole-input byte scans may release consumed prefixes while preserving diagnostic context. Keeping bytes must not copy them: never grow a
  retained string with `+=` per slice, since each next `charCodeAt` flattens the whole rope again
  (quadratic: enough to exhaust V8's heap on a 4 MB input). Whole input re-slices its complete source
  (`LexicalWindow.append`); incremental byte scans compact between slices and retain decoded context separately.
- **No regex decides structure.** It cannot match nested delimiters. The scanner counts them;
  `invariants:check` enforces this on the AST. Run it before retaining new regex syntax: its ban
  covers every runtime module, including host adapters.
- **Detection is conservative; recovery is forgiving.** Detection evidence cannot depend on enabled
  repairs. A budget stop means unread input remains; it does not mean the source contains no JSON.
  A candidate rejected as prose takes its errors with it, and an error budget spent before the
  candidate shows a mark of data waits for that mark; `test/prose-candidacy.test.ts` holds both.
- **Brackets inside prose need a data mark.** A standalone or fenced value is a candidate. Inside
  prose, require a source colon, a quoted string, or multiple values. This is candidacy, not repair.
- **An input made only of values holds no prose, so every root stands alone.** A markless root may
  follow another across a line break when both are spelled as JSON spells values (plus JavaScript
  literals the policy reads). Never on one line otherwise: `[1] {"n":1}` is a label and `[1] [2]`
  a citation. Track the gap while it is consumed; its bytes can leave the buffer before the next
  root starts.
- **Values joined by a comma touching the first are one array (`missing-brackets`).** Every root
  waits for its next character, because a delivered value cannot be withdrawn; requiring the comma
  to touch keeps that wait to one character, so whitespace after a value settles it at once. Wrap
  the root only when a second value begins (`scan.ts` `wrapList`): a list of one must never exist,
  or a view shows `[root]` and then takes the brackets back.
- **An opener in a root object's first key position is a template marker, not JSON.** This overrides
  data marks. Apply it only to the first key at the candidate root; nested openers remain recovery.

## Building values

- When cleaning text, preserve gaps between the ranges in `docs/API.md` (`safeText`). Test keys differing only inside a gap. Dropping one extra unit can merge two fields before duplicate-key policy runs.

- **Writing code that derives an answer from what the builder places (a filter, a fold, a count, a summary)? Commit only where the builder commits, never at placement.** **First, measure the simple route: run `parse_many` and fold each delivered value (a failure's recovered value included). It is exact by construction and keeps every fast path on; a placement-event fold was 2.5-3.4x slower than it and wrong on one input in ten (`shape`). Build on placement only when that measurement shows a cost a caller job cannot pay, and name the job.** Placement is not the value: a root candidate can still be rejected as prose, key policy drops or refuses members after their contents were read, root filters refuse finished roots, and a stopped root unwinds its open frames without closing them. Fold into per-root scratch committed when the root is delivered; take a member's key verdict from the builder before folding it (never restate the policy); handle every route a frame closes by. **List the take-back routes before writing the fold, never from memory: every builder call into `picks?.delivery` (`truncate` inside `retract`, `refused`, `close`) and `discardOpenRoot`; `reject` empties a refused object in place WITHOUT a retraction, so an undo log alone misses it.** **Prove the answer against what `parse_many` delivers, never against the other package:** derive the same answer by walking every delivered value over every corpus input, a failure's recovered value included, and require equality. A corpus surface only compares TypeScript with Rust, and both carry the same mechanism's defect, so it stays green on a summary listing members the caller never received.
- **One insertion point for keys.** Apply dangerous-key policy there and use
  `Object.defineProperty`; assignment invokes the `__proto__` setter. Drop or reject only the
  dangerous member unless the public policy says otherwise.
- **Path reads require own-property checks.** `obj["__proto__"]` resolves through the prototype, so
  bracket lookup can leave the recovered tree even when writes are guarded. Walk with
  `Object.hasOwn` and stop on a missing member.
- **Identify data descriptors by their own `value` field.** Descriptor objects inherit from
  `Object.prototype`; `"value" in descriptor` can accept an accessor or invoke a polluted getter.
- Give attribute-only native descriptors a null prototype; inherited `value` fields can replace the data whose attributes are being changed.
- **Snapshots expose string prefixes only.** Number prefixes change value; key prefixes name none, and neither does a word prefix below a literal's cut floor (`tr`): rewind them. From the floor (`tru`) the cut word is the literal it spells, shown with a `literal` cut (`src/literal.ts`). Graft strings onto the copy, never the live tree. Clear finished-token waits; gaps stay `between`.
- Refund retained content only against its matching ownership charge. Decoder tails remain parser-owned after fragment delivery; completing them must not create credit that bypasses a later storage limit.
- Apply retained-storage limits during stream scalar decoding, before banking a caller-sized chunk. In whole-input and stream calls, selection must not retain full decoded unrelated values; edits, root candidacy and cut metadata still keep the spelling they need.
- Bound root storage; preserve candidacy, report cuts, continue: `docs/DESIGN-REVIEW.md` numeric recovery.
- Selection's cut metadata is output too. Preserve withheld token text under the retained-storage bound; removing that text requires an HLD ruling, even when the token's value is unselected. Delivered fragments already belong to the caller and are not withheld text; repeating them would defeat bounded delivery.
- Bound retained text's backing storage independently of output limits. Own small input windows at entry and detach pieces and contexts from larger sources, even when output capacity is unlimited; a caller's short slice can hide arbitrarily large storage. Whole-input batching must preserve the smaller stream backing-store bound. Measure sparse selected results too: fewer copies can retain more neighboring source. Never copy the accumulated token prefix on every feed. Test numeric-to-word continuations, sliced input and closed views.
  A primitive `structuredClone` may return its input string unchanged. Prove backing-store release through retained-string controls on the host; clone availability alone proves no copy.
- Keep stopped string prefixes in failed recovery even without a view; eager occurrence delivery must not publish those prefixes as successful values. Cut metadata describes consumed unfinished content, never the caller-sized unread suffix.
- Fragment delivery cannot be retracted. Keep an ambiguous quote suffix unpublished until its interpretation settles; EOF must not replay already delivered content. That suffix is unread input carry (`maxBuffer` bounds it), never recovered content: charging it against `maxRetained` failed the whole stream on a long doubtful tail, which root Core forbids. Only a string whose pieces already left cannot be cut; a key or an unselected value past `maxRetained` in a fragment stream is cut as `retained-cut` like any stream member, and the stream reads on.
- An unquoted value may deliver existing recovered-string fragments once no literal interpretation remains. Keep trailing whitespace and a possible high surrogate pending, preserve policy/report order and source offsets, and bound both active-chunk work and withheld storage. Keys and undecided root candidates keep their existing retention; this does not choose a source-fragment API.
- Keep fragment-only word draining in Picks. LexicalWindow owns word grammar and delegates delivery accounting. Check selection before constructing a drain prefix; repeatedly testing an unselected growing word copies its accumulated text.
- Keep decoded-fragment banking, word-tail finalization, state and delivery in its own selection implementation; StreamScalarReader delegates only for a streaming selection. Ordinary selected matches and streams without selection must not retain fragment emission or decoder-tail accounting. Share candidacy and match ordering through Picks rather than duplicating selection.
- Choose decoded delivery through imported decodedFragments, as source spelling uses sourceFragments; a Boolean switch on select makes its unused constructor reachable. Keep serialized corpus and worker mode flags unchanged.
- Raw quote-replay source remains input carry under `maxBuffer` after window compaction. Count only its released range outside the live window; decoded-value charges cannot bound retained escape spellings.
- **Append nothing to mark incompleteness unless the caller set `cutSuffix`.** An appended marker
  manufactures source content callers cannot tell from input; the `cut` record says where the value
  ended. The suffix goes only onto a cut STRING, at one insertion point per route, and only into a
  copy — never the live tree.
- **Retraction removes stale reports, then records the loss.** Otherwise a dropped member disappears
  from both the value and diagnostics.
- **Use one closer predicate in every parser state.** A mismatched closer still closes the current
  container, emits one edit, and reports one repair. Changed source meaning is never silent.

## Outcomes, policy and cost

- **No function recurses over input or schema depth.** Each level costs a host stack frame, so deep
  enough input throws `RangeError` instead of answering, which `SECURITY.md` calls a defect. Walk
  with an explicit stack of frames, as the scanner does. `invariants:check` rejects every call cycle
  between named functions in one file. A cycle whose depth cannot grow with input (re-reading one
  byte, a retry after `await`, a walk over pieces already capped at `PIECE_DEPTH`) gets a leading
  `// recursion bounded: <the bound and why>` comment; a cycle that follows input depth gets a stack.
- **Every walk is linear in what it visits.** No per-level copy (a path, a JSON Pointer string, a
  sliced cut path): at depth d each costs O(d), so the walk costs O(d²). Link parent steps and build
  the full path only for an entry that is reported. Look names up in a `Map`, never by scanning a list
  per member. Cache a verdict a walk would otherwise recompute at every level (union branch fits).

- **Branch on typed tags, not prose.** Outcomes use `ok`; failures use literal `kind` fields. No
  `any`, exceptions for control flow, bare `Error`, or message parsing. Format English at the edge.
- When stopped processing has no live recovery, preserve the stored fallback from root filtering until a root has been accepted. Do not replace it with empty selected recovery or repeat earlier delivered roots.
  Keep its requested report before later candidates release the scanner logs; returning that value with an empty report hides its repairs.
- **A leniency flag OFF does not mean "unrecognised".** The construct is still CONSUMED, reported as
  an `unparsable-span` error instead of a repair. Refusing to recognise it would build a different
  tree per preset from the same bytes, so tightening a flag would change the VALUE too. Recognition
  preserves recoverable data, but any policy refusal fails the outcome even with diagnostics off.
  `maxErrors: 1` stops at the first policy error. Exceptions exist only where two values cannot both
  be produced: `allowJavaScript` for LITERALS (`undefined` or `"undefined"`), and the opt-in
  `leading-zero-number` (`0123` as 123, else its text through `invalid-number`, or at the root
  `unquoted-root-string`). A new one needs the same proof.
- **Compatibility follows legacy defaults, not preset names.** Read `docs/MIGRATION.md` before
  changing compatibility presets.
- Settle a numeric token's follower before converting its value or applying numeric policy. A prefix that continues as a word is governed by word recovery; abandoned numeric errors must not consume its error budget or stop the scan.
- Decide decimal syntax in the numeric token loop, including across chunks; value conversion must consume that verdict rather than serve as a second syntax recognizer. Source-only fragments need the same decision after delivered digits have been released.
- A number token the end of input cut reads as the same token reads mid-input, marked cut where more may follow: a trailing dot (`0.`) is a number mid-input, so at the end it is its value with the `number` cut (complete at the root), never dropped. A trailing separator, sign or exponent marker (`1_`, `-`, `1e+`) spells no number mid-input, so at the end keep the token missing and preserve its source in the cut: a string would change its type, a number would be a reading mid-input never makes. Hexadecimal `e` and `b` are completed digits, but that exception must not accept a trailing underscore or spend numeric-policy errors on an unfinished value.
- **Report and selector state live only in imported feature owners.** `Report` owns diagnostics,
  `Picks` owns selected delivery, and `SkipFilter` owns skip-only path matching. Each
  is built only when asked for and reached through one optional field (`report?.`, `picks?.`). A
  report or selection field on `Builder` or `ScanDiagnostics` puts that work back on every parse and
  its code into every bundle.
  Keep filtering separate from delivery so importing `skip` cannot retain selected matches, fragments or views.
  Carry fragment-position history through the selection feature too; importing its implementation from the general stream owner retains it in streams that never select fragments.
  Report projection and overflow accounting also belong to the imported diagnostics feature;
  collection alone being optional still leaves report-only code in default outcomes. The
  tree-shaking owner must reject projection in default calls and retain it in the full control.
- **An engine must honour every requested capability.** `JSON.parse` collapses duplicate keys before
  a reviver sees them, so it cannot serve requested duplicate diagnostics. Decline that path when
  reports or numeric fidelity need more. Measure the COMPLETE path: a ratio on a tiny object measures
  fixed overhead, not throughput.
- Use a canonical integer token's digit count to prove certain overflow; preserve sign, leading-zero, separator and policy guards.
- **A call pays only for requested capabilities.** Keep streaming, reports, locations, edits, and
  selection out of paths that do not request them. Whole-input `parse` is not a one-chunk stream.
  Preserve the eligible `JSON.parse` fast path and measure complete public routes. A refusal or limit
  is not a report: with diagnostics off a refusal's `issue` still carries `line`, `column`, `context`
  and a byte- or chunk-unit offset, and a limit its `at` offset when the scanner knows it, so
  verdicts, budgets and position code stay on the default path.
- Close each whole-input reader in `finally` after projection, releasing its source, fallback, scanner and source-owned callback state. Returned values and positions must remain readable without that state; native frames can retain finished readers.
- Resolve stable host capabilities once into a concrete function; hot loops call it directly. Keep unused selection removable, so importing another feature does no setup work.
- **Freeze completed shared branches once at close; `unfrozenSharedView` delegates read-only use to callers.** Snapshots always copy open containers. Live inspection must reject writes and identify changing values. Keep private copies and match lists unfrozen; see `snapshot.ts` for costs.
- **Copy containers with built-ins, never key by key.** `slice`, spread, and `Object.assign` onto a
  null-prototype target define own properties, so a `__proto__` member stays data; a loop through
  `defineOwn` makes a wide snapshot 50-100x slower.
- Append unbounded result batches with a loop, never call-argument spreading such as `push(...matches)`: host argument limits must not become hidden selection limits. Spreading into an array literal does not use call arguments.
- **Run `bun bench/ab.ts HEAD` before committing any scanner or reader edit, however small.** Read `bench/AGENTS.md` for JIT effects, controls and interpretation; record material slowdowns as later work. Speed alone never gates development, review or release.
- **A built-in parser may take input only after the pre-scan proves it gives the scanner's answer.**
  The differential test over the corpus and its prefixes is the proof; a route it does not cover
  stays on the scanner.

## Repairing text

**Before changing `repair`, its edits or its projection, read `docs/repair-text.md` whole.**

## Streaming

**Before changing any stream, transport, pacing, cancellation, worker, snapshot or fragment-delivery code, read `docs/streaming-invariants.md` whole:** it holds this tree's streaming rules (every case at its own best outcome, exactly-once delivery, separate cancellation/yield/backpressure, worker failure handling, bounded history).

## API shape

Before adding a public call, run existing calls on the caller's input and demonstrate the missing capability; a roadmap or another implementation's API proves no need. Ordinary parse and stream calls MUST preserve incomplete content, including growing strings, and report completion separately so a UI can mark unfinished nodes without changing or dropping content.

- **Async execution is chosen before input is consumed and never changes afterwards.** `execution`
  is required and takes an imported strategy (`auto`, `cooperative`, `worker`), never a string, so an
  app ships only the strategies it names. Never add an omitted default: every verb would reference it
  and every app would ship its executor. Each strategy value carries its own executor; verbs import
  none. Inline is `auto`'s automatic optimisation, not a forceable value. A later native engine or automatic worker placement
  arrives the same way, as another imported value, so adding it breaks no caller and costs no other app a byte.
- **Every public part names the caller job that fails without it, written beside it.** An export,
  parameter, option, accepted input form, failure kind or outcome field. A specification defining
  it, the Rust twin or another library having it, a plan item, or "for completeness" is not a job;
  a part that cannot name one is deleted, never documented. Two rules follow from it:
  - **Callers never prepare what the call can derive.** No compile, init or handle step for data the
    call already receives: take the caller's own value (a schema object, a path list) and cache any
    derived form inside, keyed by identity, created lazily.
  - **No option or failure may make the library judge the input** (root AGENTS.md "A schema is a
    map"). A count of how wrong the input is (`departures`) is information the caller reads, never a
    stop. A part the library cannot handle is listed as an issue and recovery continues; a cap added
    to stop a stack overflow or runaway is FORBIDDEN: fix the mechanism (root AGENTS.md "Serve
    callers").

- **`null` means absent wherever an input may be absent, on every public surface.** Every optional
  parameter and every optional field of a public input type (options, settings, feature settings,
  snapshots and cuts passed back in) accepts `null` and treats it exactly as omitted or `undefined`.
  Write it in the type (`options?: X | null`, `maxDepth?: number | null`) and read it with
  `?? default` or `== null`, never `=== undefined`. Callers and agents get `null` from JSON,
  databases and other libraries; refusing it adds a branch to every caller and buys no safety. The
  one exception: where `null` is data (a recovered JSON value, an `enum` or `const` member, a value
  given to `stringify`), it is a value, never absence. Outputs keep their documented shape.
- Derive public settings from public types, then extend them with internal state. Omitting internal keys from an internal type still ships that type's reachable declaration graph.

- Capture every own named option once, including nonenumerable settings; wrappers must not use spread to discard a limit or policy before validation. Reuse the resolver for inherited settings and `copyOwnOptions` when separating execution or stream settings.
- Anchor patches to the enclosing function or block when branch text repeats; an identical condition does not identify its owner. Read the changed block and diff before verification.
- Commit added modules and callers affected by an internal interface change together. When the hook reports other dirty files, its pass covers the working tree; verify the committed dependency chain from a Git archive before claiming that revision builds.
- **Three objects, three lifetimes.** `Parser` holds immutable validated options. `StreamParser` is
  mutable and single-use for push sources. `ParsedStream` owns one pull operation, its view, and its
  cancellation. Keep counters outside shared parsers. `Parser` is a validation checkpoint, not an
  options cache; caching mutable option objects can return stale resolution.
- Reusable configuration must not import every operation. Pass its handle to the same imported verbs used for ordinary calls, preserving overrides and closed-parser failures; verify configured consumers separately from free calls. A returned method bundle keeps unrelated operations reachable and violates D5 even when free calls shake correctly.
- Configuration cleanup must remain usable as a detached callback. Moving state behind a class must not add a receiver requirement; keep that case in the lifecycle test.
- **A closed async parser must release its task signal without cancelling existing calls.** Keep
  execution closures separate from caller options and the original plan; clearing one signal
  binding can leave another reference alive. Measure retention with the closed parser still reachable.
- **Finished streams and whole-input iterators release caller input, signals and stored reasons.** Keep
  reasons until terminal delivery and cleanup; handles then drop their private generator.
  An unstarted generator skips `finally`, so its `return` and `throw` paths must release it too.
- Keep the same operation name for ordinary and configured calls (HLD D3); `test/envelope.types.ts`
  verifies configured result shapes and override inference through those imported verbs.
- **`init` creates shared immutable configuration; `create` creates mutable single-use state.** Keep
  the verbs distinct because they teach the object's lifetime.
- **Returned object methods are retained together by bundlers.** Each imported verb must invoke only
  its resolved operation, including calls with reusable configuration. `treeshake:check` gates unused repair and streaming code.
  Keep reader projections as free functions too: a retained state class keeps unrelated prototype
  methods in consumers that never call them.
  This covers every handle a feature returns, not only parser configuration: the handle is data,
  and each operation over it is a free function in the module of the capability it serves. A schema
  is passed as is to `project` or `projectPartial`, each its own module; as methods on one object,
  the stream-partial walk would ship to every caller who only projects. Rust can attach methods because
  its features remove them at compile time; a transliterated method API breaks this rule in TypeScript.
- **A module does no work at import; only the worker entry may.** A bundler keeps every statement
  that runs on load, so a module with one ships in apps that never call it (HLD D5). Build a value in
  a function called once as `/* @__PURE__ */ f(...)` with literal arguments; `invariants:check`
  enforces this on the AST.
  Keep composed setup, including optional subclasses and imported factory calls, inside one pure factory so Rspack can remove its dependencies; check packed unused-import and no-metadata consumers for new features.
- Declare URL-loaded modules as explicit producer entries; source-runtime resolution does not prove that the packed package emits them.
- Check worker host prerequisites before loading deployment assets; a missing asset must not turn an unsupported host into a loading failure. Verify both causes through packed platform calls.
