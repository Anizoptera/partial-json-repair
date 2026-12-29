# Stream bounds (Rust core streams and `js-adapters/` host drivers)

Native/WASM manual drivers must reuse `src/manual-delivery.ts` for unread-result ownership and limits; bindings supply pulls and fragment IDs/end markers so eviction removes whole occurrences, never a second queue policy.
Mark a host stream terminal only after buffered events, failure and requested summary are delivered. Owning cursors reuse the core summary counter; stopped scanning does not end delivery, and consumer close suppresses the summary.
Rejected manual-stream creation keeps the feed, end, close and requested view interface; deliver its typed failure without reading input or loading a recovery fallback.
Route every decoded fragment through the bounded piece emitter, including delayed root delivery and requested cut suffixes; synthetic suffixes must not advance source positions. Splitting one delivery must not multiply its repair entries across continuation pieces.
Decoded fragments use the recovered scalar's kind and text; source fragments keep its original spelling. Withhold decoded words until their kind is known and policy permits delivery; release delivered text, retain undecided trailing layout, and never classify that occurrence as a literal again.
An owning boundary cursor must detach its requested view before releasing recovery state; stop or close must not erase available recovery. Foreign-handle release drops the entire owner; the host manual driver keeps only its requested decoded view.

Every stream accepting parser settings must apply them before reading input, including compiling configured `skip` paths and delivering invalid-option failures without consuming a source. Selected and fragment streams reuse their already compiled selectors. Compare configured whole-input and streaming outcomes at every split when changing constructor wiring; a whole-input corpus row cannot prove that settings reached the stream.

Typed reader errors MUST retain available recovery and its completion/report beside the original I/O cause. Reuse the stream tail-recovery mechanism; do not discard a read buffer or close an unfinished record before capturing it.
Capture a deferred result's chunk-local coordinates when its extent becomes known; later input can own the same boundary, so reconstructing from the latest chunk index changes provenance. Source-position history MUST release origins no future undelivered result can reference; completed records must not leave a growing chunk index behind.

Before changing preview pacing or source scheduling, read `docs/streaming-invariants.md` whole: its separate checkpoint/yield/update purposes and public-route cost measurements also bind Rust.
Host pacing and preview publication belong to the shared source driver and imported feature hooks, not engine mode bits or a second scheduler.
Preserve the imported view's freezing policy across the boundary; shared ownership alone does not mean the caller requested frozen branches.
Before changing decoded snapshot ownership, read `src/AGENTS.md` "Outcomes, policy and cost" for completed-branch protection and unfrozen private containers, match records and lists.
Recovery decides whether a reading is still undelivered; the publisher controls cadence without interpreting parser or transport failures.

Preview completion is not delivery. Show closed candidates held for lookahead before waiting for input; suppress only roots already delivered.

Adding `feed` and `end` does not complete the streaming contract. `maxBuffer` must bound undecided
text, `maxRetained` must bound parser-owned recovered content, and `maxScalar` must cut an
undelimited scalar. Reaching a bound cuts and reports the excess; only `fail_fast` stops (root
`AGENTS.md` "Serve callers"). Releasing completed prefixes is part of the first bound, not a later
optimization. Keep the options documentation true after every stream change and test each limit on
an input that would otherwise grow past it.

A view taken on every chunk must cost O(depth plus what changed), never a copy of everything received:
a caller re-rendering streamed output would pay quadratically. Lend parser state (`open_view`) or
share it; a detached copy is the owned rung only. Prove a new view route equal to the snapshot on every prefix.

**A new or changed stream route is proven against the existing route PER FEED: the items each `feed` returns, at every split, equal what the reference route returns for that same feed, never only the concatenation after `end`.** A delivery delay passes a concatenation test and is still a regression: a live source (a log tail, a socket) can pause right after a record, and a record held until more bytes arrive is never shown. A route that must wait for lookahead says so in its doc comment with the bound on the wait (bytes or roots).
