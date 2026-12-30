# Designs that measured worse

**A row belongs here only when the design measured WORSE on the very input and settings the row names.** Faster there but unfit for other input, other settings or one of our types ⇒ it is work for `rust/ROADMAP.md`: build it for the calls it wins and hand the others over.

Search here before proposing a design. Each line holds for the inputs named; reopen one only when its premise changed. Ratios are instructions, new over old, unless stated. Bounds per job are in `rust/bench/floors.ts`; reasons tied to one function sit beside it in the code.

## Recovery

| Design | Result |
|---|---|
| AArch64 first block of every untagged string, one vector mask for quote, backslash, zero and high bytes | On `ladder/65536` against `73a4bc7b`, 0.966 instructions but 1.695 cycles and slower delivery. Recheck if the next token can start without waiting for the mask |
| Repairs decided inside the clean loop | clean calls +10–15%; even a never-taken cold branch +2.6–4.5% |
| Guessing damage before reading | an extra pass on every clean call, and it cannot tell dense from light damage |
| Restarting in another reader after damage | the prefix is read twice |
| jsonrepair as the reader | 93–144 per byte on damage, and it failed outright on 144 of 794 known answers |
| Repairing the text, then parsing it | two passes, and positions are lost |
| Giving a paused reader's state to a different reader | about 15 private fields rebuilt by hand, and wrong answers on damage at container edges. From a stream's growing value to recovery, with one `Stop`: 1.02–1.06 on damaged input in chunks and tokens, because recovery then holds a short copy of the text |
| simd-json's first stage for damaged input | one stray quote corrupts the string mask to the end, and it needs the whole input. Raw byte-class positions stay correct on any bytes |
| Rewriting the recovered tree as `repair` text | loses the source's spelling |
| A stream's own node list (a tape) as carrier of `repair` | comments 252 against 208 per byte for the scanner, clean input 74 against 35 |
| Recording repairs in the shared read | taxes calls that asked for no report |

## Reading and building

| Design | Result |
|---|---|
| UTF-16 to UTF-8: from each block of eight units take the leading ones of one kind, however few | Against the blocks of one kind alone (`e82996ff`): `ours-utf16:poet` 0.85 instructions but 1.84 cycles on Arm, `ours-utf16:twitter` 0.93 but 1.16. The next block waits for the count, while eight single characters run on guessed branches |
| Calling the scan predicate through a function boundary per AVX2 block | Slower on 4 KB strings on the tested Intel and AMD CPUs. Inline the predicate inside the target-feature loop to avoid spilling each block. Check short runs separately with `kernel_costs`. |
| A rival's reader feeding our own builder | 1.10–1.45x against our reader; the rival's gain is in its storage |
| Copying a slice shorter than a vector into a zeroed block to scan it | about 160 per scan in calls that clear and copy memory, against 25 for its first and last eight bytes in one block |
| Structural index first, then events, on compact input | 15.2–15.7 per byte against 9.3 for the branching prototype (`ladder`). Unmeasured on indented input |
| Grammar checks by bitmask | 57–69 per byte |
| A high-byte test inside yy's string run | long ASCII strings 0.92, but `transcript` 1.10, `cjk` 1.06, `twitter` 1.03 |
| A flag computed by a test per string or value | whole parse +6–13% |
| Runs of three-byte characters that go on over an ASCII character | about 30 cycles a break, in which the general validator reads a hundred bytes: each block waits for the length found in the one before it |
| Current container's kind kept in a local | +3–7%: the loop has no free register |
| A second inlined value dispatch after a colon or comma | +4–10% |
| Presizing nodes from input length with one ratio | string-heavy input +0.5–19% |
| Eight digits per step in number text | `floats` 0.93, short numbers +2–3.5% |
| Decoding escapes from the untouched input into the copy, so that whole blocks can be stored behind the output without a branch | 5–10% fewer instructions, yet cycles rose on short strings (`jiter-sentence` 1.21, `sroot-esc/1024` 1.10) and whole `transcript` (1.04), stood still on views of it and fell only on its plain stream in 4 KB chunks (0.93). The branches in place are cheap, measured on repeated inputs, which a predictor can learn |
| Growing stream buffers fourfold up to 1, 4 or 16 MB instead of 32 KB, to touch less fresh memory | time in 4 KB chunks on Linux with the default glibc: `poet` 0.82, but `twitter` 1.40 and `citm_catalog` 1.5, as glibc then returned to the system what it had kept between calls |
| Letting go of the source of a growing value once its document holds the same text, and telling it back where recovery or a report needs it | Told from a note of each escape, text full of them took up to 1.34 times the instructions in 4 KB chunks. Told by comparing the source with the document before it goes, 1.02 to 1.06 on most streams. On Linux neither was faster than room the values never touch (`reserve_as_last`), which costs nothing and reconstructs nothing |
| Moving a short run behind an escape by a whole block, then writing back the unread bytes it covered | 5–9% fewer instructions and up to 1.3x the cycles: the next load waits for the store just made |
| One mask over 32 bytes for the end of such a run | more instructions and cycles on short runs and on `transcript` (1.25 a byte against 1.16) |
| Copy-on-write (`Arc::make_mut`) on each builder write | whole-input calls +2–9% |
| Sorting members with an unstable sort | 1.6–2.3x: it misses runs already in order |

## Selection and summaries

| Design | Result |
|---|---|
| Dropping skipped members through a visitor around the parse | 1.16–1.17 against removing them afterwards; the forwarding alone costs more |
| One shared list of paths per query | 0.96 on 64 KB, 1.07 on 1 KB, and 13–19% more cycles |
| Skipping unmatched members lazily where most members match | 1.16–1.33. Where few match it wins, so it is the reader for those paths |
| Summaries folded from builder events | 2.5–3.4x, and wrong on one input in ten, because recovery takes values back |

## Streams

| Design | Result |
|---|---|
| Classifying 64-byte blocks on token-sized feeds | 110 per byte on `ladder`: a feed holds a few new bytes |
| Testing and copying bytes in one pass | 1.07 |
| Skipping the classification of a chunk above 128 bytes once its first bytes hold an escape, so the growing value reads all of it | `ours-view:transcript` 1.13 in 256-byte chunks and 1.02 to 1.05 in 1 KB ones, against 0.95 in 4 KB ones: every such chunk is then validated as UTF-8 |
| An optional step written into the feed every stream takes | +4.5% on streams that never use it: the feed grew too large to be inlined, which a probe with one caller does not show. Give the step a function of its own and count the plain row in the bench |
| Reading text of an open fragment again, in parts, so that the reader stands behind it | 14 per byte, more than taking it in. It was judged when it left: move the position (`Recovery::pass_over`) |
| Delaying the parse until a root may end | model output holds a quote, comma or bracket in almost every feed, so little is delayed |
| Schema view nodes that hold decoded values, generic over the value type | about 650 instructions a node, and each member decoded twice: 802 per byte in tokens against 64 for the plain view with its cut. Trimming that shape gave about a quarter a time |
| Reading each 4 KB chunk as it comes instead of counting its brackets | `dirty` 0.82 and `pretty` 0.73, but `transcript` 2.3, `jsonl` 1.11, `python` 1.04: a paused recovery keeps more state than the count costs |
| Growing a plain stream's value from its first byte | 2–3x on records and damaged input: most values end or break first. It pays from about 512 bytes on |
| Entering the string copy after structural tokens too | +2% on token feeds: the test fails at almost every one |
| A list of chunks stepped one byte at a time | +14 instructions a token against runs of equal chunks |
| Reading tokens one by one where many arrived | 21.7 per byte against 14.4 for the clean loop, `ladder` in 4 KB chunks with views |
| The token loop of a growing value compiled twice, for callers with and without settings that change a view | 1.00 for default callers and 1.03 for the others: the checks in the loop cost nothing, moving the settings out of the value and back did |
| A repair's path worked out only when asked for | a report costs 1,250–2,600 instructions a repair, spread over logging, paths and entries; a reply with a few repairs costs what it costs without a report |
| The settings applied to a copy of the document for each view | 60,000 per byte on 32 KB of records with a repeated key under `Resolve` against 127 now: each token copies and searches all that arrived |
| The settings applied by recovery to its own document as containers close | what it takes back when more text arrives, and what a report has to place, needs the values as they were read; each change would have the root read again from its start |
| A reader of its own for live views, whose strings are decoded when read (a tape) | reading the open text after each token of a 32 KB reply 27,300 per byte against 130, because each read decodes the whole string again; views of short values 1.1–2.7x. It won only views of long strings that nobody reads: 46 against 52 per byte in tokens, 3.4 against 5.7 in 4 KB chunks. Handing out its items by conversion: 1.09–1.67 against a borrowed parse |
| Guessing where a number ends only while guesses hold (a score kept where one failed), or only after two numbers of one length | against a guess from the last length alone: `parse` of `canada`, `mesh` and `marine_ik` 1–10% more cycles and up to 21% more instructions. Files whose lengths alternate lose too, as the score itself costs more than a wrong guess |
