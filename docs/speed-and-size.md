# Speed and size of the TypeScript package

What bounds each cost, what was measured, and which designs lost. Search here before proposing a speed or size change.

## Targets: the physical limit, not the next rival

Aim for 50–100× where the required work allows it. Derive the theoretical floor per job. Test the assumptions behind it before ranking work by the gap. A faster rival demonstrates a reachable cost only for equivalent delivery. Reaching a rival or a round number does not finish the job. Keep or replace each approach on measured evidence.

- Clean bytes: use native `JSON.parse` as a whole-input reference on the same runtime. A stream must also deliver intermediate results.
- Per stream frame: work proportional to the new chunk and to what the caller reads, never to what was already read.
- Consumer size: the bytes of the capabilities a call actually reaches. A caller using no option pays for no option machinery, and a stream-only caller pays for no whole-input path (and the reverse).
- Memory: one copy of the input at most, plus the value being built.

## Speed

Streamed model output comes first within TypeScript speed work. Compare partial updates with partial updates on each runtime. Keep final-only throughput separate. Check intermediate values and final output before comparing costs. Match or beat the fastest equivalent rival per cell, then pursue the theoretical floor. Preserve every other default. Why the lever is routing, not scanning: no scanner function exceeds ~18% of a profile, and the scanner costs ~19x `JSON.parse`. So undamaged containers go to `JSON.parse` (`src/native-slice.ts`, also in streams without a report, selection or shared view), and the walks that guard `JSON.parse` skip string content with native `indexOf` (`closingQuote` in `src/chars.ts`), which brought clean and cut long-string input to near `JSON.parse`. Measured residue (Bun 1.4.4, 640 KB records with short strings): clean ~1.8x and missing comma ~3.7x `JSON.parse`; the walk over number tokens and the scanner remain. Contract costs that stay: freezing closed branches (~8% of a stream profile) and owning each string (~6%; `structuredClone` beats rebuilding from code units on Bun at every length). Rejected inside the scanner (within `ab.ts` noise or slower): bulk-skipping plain string content in `readString`, which decodes as it reads, and hoisting its mismatch closure.

## Consumer size

A `parse`-only app is ~105 KB minified, ~33 KB gzip (README "What each import costs"); rivals are 0.8–6 KB gzip with far fewer capabilities (`docs/PRIOR-ART.md`). Unused opt-in features already cost zero bytes (`size:check`). Every capability in a `parse` app sits on the HLD default path (byte input ~4%, exact numbers ~3%, options validation ~6%, refusal context ~7%, the proved `JSON.parse` route ~10%), so none can leave; the bulk is the three recovery lexers (`scalar-reader`, `candidate-reader`, `lexical-window`: ~35%) plus scanner and builder. Measured non-levers: string literals ~8% of raw bytes; property renaming ≤7% gzip; merging repeated statements inside `scalar-reader` saved 20 B gzip, since gzip already folds repetition. So halving needs fewer lexers, which reopens the lexer row under Rejected designs. Judge any size change on the packed matrix (six bundlers, raw/gzip/Brotli/zstd), speed and allocation; reject a win that slows the hot path or grows compressed output.

## Rejected designs

Reopen one only for a complete public call that reaches the changed branch, preserves its contracts and benefits; reopen a measured kill only when a new measurement moves the figure that killed it.

| Candidate | Why it loses |
| --- | --- |
| Skipping whole-text passes one defect already condemns | Missing-comma reply, best of 15: the failed `JSON.parse` attempt (0.5x) and pre-scan (1.2x) that find the damage, plus sibling runs (~2x), leave ~3.5x even with every failed ancestor attempt (~1.5x) skipped, above the 3x goal set for it; skipping needs opener offsets recorded at ~40 pre-scan decline sites, in a module every `parse` bundle ships. |
| Cutting fixed per-feed overhead | ~400 ns per feed stays under a tenth of a 4 ms frame until a thousand feeds land in one frame (16,000 characters at 16 per chunk), far past any model's output rate. |
| Scan state in locals | Ceiling with every `this.cursor` (~400 uses) as a one-letter local: 189 B gzip (0.6%), 117 B Brotli on a `parse`-only esbuild app; compression already folds the repeated name. |
| Lazy worker/client/repair/codec imports; descriptor tricks | Unused output, extra chunks, startup disagreement or larger complete consumers. Keep the production private-worker boundary. |
| View assembly in Picks; shared edit mutation in Builder | Adds view work to selection-only/worker callers or repair work to default callers. |
| Merging the lexers (`pre-scan`, `candidate-reader`, `scalar-reader`, `lexical-window`) | jscpd at 40 tokens finds 1.8% of the engine duplicated and no clone between these four; character classes already have one owner (`chars.ts`). The walks differ by contract: `pre-scan` is strict to prove the `JSON.parse` handoff, `candidate-reader` tracks quotes without decoding, `scalar-reader` decodes resumably and leniently, `lexical-window` handles escaped delimiters; one walk would mix conservative detection with forgiving recovery. `pre-scan`'s fixed local copies of `chars.ts` constants fix no defect if imported, and the hot-path cost of module-binding loads is unmeasured. |
| Producer minification, annotation changes or internal-property renaming at our build | Minification and annotation changes lose matrix members or retain unused code; let consumers minify. Consumers already minify whitespace and locals; property names are all a producer pass adds. Ceiling on a `parse`-only esbuild app: 103.0 → 85.7 KB raw but 32.2 → 29.9 KB gzip (~7%), since gzip back-references repeated names. Opt-out renaming (reserve list of public declarations, host built-ins, identifier-shaped literals) failed 69 packed tests and the packed corpus: host members differ per runtime and source-built objects reach renamed copies, so it is unsafe by construction. Opt-in renaming is safe but marks ~450 names by hand and binds contributors and the Rust port to it, for at most 7% gzip. Reopen with a cheaper safe mechanism, never a longer reserve list; judge any build transform with `test:packed` and `corpus:conform:packed`. |
| Shared source blocks for sparse fields | Can retain unrelated backing. Bounded slice reuse added state without a material matched-call gain; replacement ownership needs its own proof. |
| Shared error tables, manual-feed facade, mode injection, empty flush/view/EOF helpers | No proved complete-call benefit to justify mixed or larger consumers. |
| Metrics registry/exit rebinding changes; shared packet literals or numeric keys | Smaller source/raw output does not offset compressed growth without runtime benefit. |
| Native-private hot scanner/transport fields | Bun slowdowns or compressed growth; cold-only privacy does not justify converting hot fields. |
| Automatic worker placement beyond the current planner | Warm-worker gains lose to cold startup, and length or options cannot tell long scans from early selected roots before input is consumed; reopen only with such a classifier and a complete-call benefit (docs/DESIGN-REVIEW.md F7b). |
| Profiling old wide-repair and workerd dense-repair pauses | Worker swaps, forced GC and copy-primitive swaps did not resolve them, and they have not recurred; reopen on a reproducible recurrence through a public call. |
| An options-free entry point | Callers passing no options already skip validation at run time (`DEFAULT_OPTIONS`); a bundler cannot drop the validator from a function that may receive options, so removing its ~9 KB needs a second entry point (HLD D2). |
| Byte input as an imported feature | Saves 4 KB (`utf8`, `byte-positions`) of a 104 KB `parse` bundle, but a caller passing bytes without the import gets a refusal it cannot predict: a second call shape (HLD D2) for 4%. |
| Every value of a multi-value input as one array | No caller needs it: callers read fields off one object, `parseMany` reads each value and `laterValues` names what `parse` left out (`rival-wraps-roots-in-array`). |
| Ending a string at a new root on the next line (`{"a":"cu⏎{"b":1}`) | No caller concatenates documents in one input; inside an object a `{` is no member, so the line stays text. |
