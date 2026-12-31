// Physical floor per caller job and case: the ONE place a floor is written, read by `insn.ts --abs`
// so every row prints its gap to the floor beside its gap to the best rival. Rivals are waypoints;
// the floor is the finish line (rust/AGENTS.md "Speed aims at the physical limit").
//
// Change an entry only with a better derivation or a prototype run that beats it (a floor can only
// move DOWN on evidence: a lower prototype proves the old number was not the floor). Never raise a
// floor to make a row look close. A job without an entry prints `modeled floor unknown`: write its entry from the
// job before any speed work on that row.
//
// HOW A FLOOR IS DERIVED (a prototype of the current design is an UPPER BOUND, never the floor):
//   0. A floor is the SUM OF THE JOB'S STEPS end to end, never one number: list every step the
//      output needs (classify, write nodes, per-feed cost, per-view work, schema resolution, match
//      tests, repairs, item delivery), price each as a unit cost times the case's measured count
//      (`STEPS` below, counts from the bench's `stats:` mode), and let the sum be the floor. A
//      single figure hides the step it forgot (the schema view's 40/B priced rendering but not
//      resolving each node's schema), and every later row then chases an unreachable target.
//   1. Write the minimal information the job's OUTPUT depends on: which byte classes must be seen
//      everywhere, and which work is needed only CONDITIONALLY (on a hit, in a root that yields an
//      item, when no root exists). Validation, structure and building of regions the output does
//      not read are not floor work: make them lazy.
//   2. Probe the necessary operation alone. Its measured cost is an upper bound on
//      its optimum. Keep the assumptions and a way to disprove them beside the unit.
//      Distinguish item delivery from a full audit. Even without a matching label,
//      4.4% of one-to-three-byte mutations of framed inputs yielded failure items.
//      Preserve those where the caller receives them. A label callback neither
//      requests nor certifies the grammar of every skipped value.
//   3. Re-ask step 1 for each remaining step ("does the output depend on this here?") until no step
//      is left whose answer is no. A floor reached by a prototype that classifies, validates or
//      builds everything is the eager prior's number: it set search-rare at 2.19/B while the job
//      needs only quote, backslash and label-first-byte classes up front.
//   4. Account for what a prototype omits. A scan that finds candidates still owes
//      hit delivery. A grammar audit costs more than locating those candidates.
//
// Units: instructions retired per input byte (Apple M4 class core, NEON), the unit `insn.ts` counts.
// Shared unit costs every derivation uses (measured where marked):
//   - SIMD substring search (`memchr::memmem`): about 0.75-0.85 instructions per byte per pattern
//     (measured: `proto-search-rare`, two patterns, 1.48-1.71/B).
//   - Byte classification into quote, backslash and structural bitmaps with in-string masking
//     (simdjson stage 1): about 1 instruction per byte (64-byte blocks, a few dozen NEON ops each).
//   - One output node written (document entry, scalar converted): about 10-20 instructions.
//   - Per-call fixed cost (setup, result hand-back): tens of instructions; dominates only tiny inputs.

import { originOf, subjectOf } from "../../bench/prior-art/inspection-scope";

export type Floor = {
  /** Instructions per input byte at the floor. */
  perByte: number;
  /** `measured` = a throwaway prototype doing only the core job ran at this figure (an upper bound
   * on the true floor); `estimate` = derived from the unit costs above, no prototype yet. */
  basis: "measured" | "estimate";
  /** Why this is the floor: what the job must physically do, and what it can skip. */
  why: string;
  /** What would make this number wrong (and so what to try next). */
  invalidator: string;
};

/** EVIDENCE, not the floor: earlier single-figure derivations, kept for the measurements and refuted
 * designs they record. `insn.ts` prints the step model below (`floorOf`); when an entry here and
 * the model disagree, the model's missing or overpriced step is the thing to fix, with the entry's
 * measurement as its evidence. Keyed by `<job>:<case>`. */
export const FLOORS: Record<string, Floor> = {
  // A full grammar audit has a different result from a label search.
  // On ladder the validating prototype paid 10.45/B over the fused scan
  // (22.41 vs 11.96 on the safe tier). Token extents cost about 46 per token
  // and spelling checks about 8.7 per token byte. A branchless automaton
  // reached 15.2/B vs 7.1 for the branchy one. Mask equations cost about
  // 530 instructions/block plus a bracket walk. Neither prices BY_LABEL.
  "get-stop:transcript": {
    perByte: 470,
    basis: "measured",
    why: "Per call, as the `get` rows count (the key sits at byte 2 of a 32 KB record, so input size does not enter): read the root opener, the first key, compare it, read its string value and hand back an owned copy; nothing past the value is read, validated or classified. Prototype `proto-get-cursor` (a byte cursor over the root object's members, no recovery, the owned String included) ran at 470 instructions per call; sonic-rs's lazy `get` 777, the crate 7,320 (both through the same `/usr/bin/time -l` difference `insn.ts` takes).",
    invalidator:
      "Most of the 470 is the owned result (an allocation and copy) and the counting loop: a borrowed result, as a zero-copy span of the input, would cut it toward 100. A value off the path that must be skipped costs its bytes once (strings by a vector scan for quote and backslash, containers by depth), so a deep or late match moves the figure with the bytes before it, not the document.",
  },
  // Search-only controls for the same scan. The lazy probe needs only quotes,
  // escapes and a label initial (ladder 1.11/B, transcript 1.08/B).
  // By contrast the fused scan plus validation on transcript costs 2.34/B
  // plus 0.53/B. Dense matches still owe delivery even on sparse input.
  "view:ladder/65536@tokens": {
    perByte: 36,
    basis: "measured",
    why: "A view after every token-sized feed must classify only the new bytes (about 1/B) and hand back the open spine; per feed that is a fixed cost over a few bytes, so per byte it is dominated by the per-feed fixed cost divided by the feed size. A prototype with a reader and nodes of its own, for clean input alone, ran at this figure.",
    invalidator:
      "A per-feed fixed cost below the prototype's (fewer instructions to resume and to hand back a view); a view that is lazy until read costs only the feed.",
  },
  "view:transcript/32768@tokens": {
    perByte: 23,
    basis: "measured",
    why: "As ladder: new bytes classified once, open spine handed back; transcript tokens are longer string runs, so fewer feeds end inside structure. Same prototype.",
    invalidator: "As ladder.",
  },
  "schema-view:transcript/32768@tokens": {
    perByte: 40,
    basis: "estimate",
    why: "The view floor (23/B) plus the renderer touching each visible node once per view at about 15 instructions a node (a node index, a schema node, a state tag). Measured on this input: 9.5 nodes rendered per view at 9.1 bytes per token view (36,127 nodes over 3,618 views). A renderer comparing identities still iterates every visible child (reading state only on the open child measured 0.80x). Rivals doing this same job (a typed partial per delta): `deser-incomplete-typed-reparse` re-deserialises the whole buffer per delta, far above this floor. Token-event parsers (actson) answer another question (no schema, no view) and are no reference for this row.",
    invalidator:
      "A measured per-node read under 15 instructions, a different node count per view, or a listing a renderer resumes from its own position (then the floor is the view floor plus the open spine).",
  },
  "view:ladder/65536@4096": {
    perByte: 6,
    basis: "estimate",
    why: "A view after every 4 KiB feed, plus each finished root as an owned item: every new byte classified once into quote, backslash and structural bitmaps (about 1/B), the reader visiting only structural positions (a string body costs nothing per byte), one node write per value for the view and again for the item (ladder holds a value every 6 bytes or so: about 2.5/B per write, 5/B for both), and one open-spine view per feed (a few hundred instructions over 4,096 bytes, under 0.1/B).",
    invalidator:
      "A prototype (stage-1 bitmaps over each chunk driving the node writer at structural positions, items built from its nodes) measures it; items written lazily (only when the caller reads them) drop the second node write.",
  },
  "view:transcript/32768@4096": {
    perByte: 2,
    basis: "estimate",
    why: "A view after every 4 KiB feed, plus each finished root as an owned item: every new byte classified once into quote, backslash and structural bitmaps (about 1/B), the reader visiting only structural positions (a string body costs nothing per byte), one node write per value for the view and again for the item (transcript is string-dense (long content strings), so its values are few: about 1/B for both, an unmeasured estimate), and one open-spine view per feed (a few hundred instructions over 4,096 bytes, under 0.1/B).",
    invalidator:
      "A prototype (stage-1 bitmaps over each chunk driving the node writer at structural positions, items built from its nodes) measures it; items written lazily (only when the caller reads them) drop the second node write.",
  },
  "view:transcript/1024@4096": {
    perByte: 2,
    basis: "estimate",
    why: "A view after every 4 KiB feed, plus each finished root as an owned item: every new byte classified once into quote, backslash and structural bitmaps (about 1/B), the reader visiting only structural positions (a string body costs nothing per byte), one node write per value for the view and again for the item (transcript is string-dense (long content strings), so its values are few: about 1/B for both, an unmeasured estimate), and one open-spine view per feed (a few hundred instructions over 4,096 bytes, under 0.1/B).",
    invalidator:
      "A prototype (stage-1 bitmaps over each chunk driving the node writer at structural positions, items built from its nodes) measures it; items written lazily (only when the caller reads them) drop the second node write.",
  },
  "parse:ladder/65536": {
    perByte: 3.5,
    basis: "estimate",
    why: "Whole tree build of clean input: every byte classified once (about 1/B), plus one node write per value; ladder holds a value every 6 bytes or so (about 200 instructions per node at 34/B today), so 15 instructions per node add about 2.5/B. sonic-rs runs at 17.7/B.",
    invalidator:
      "A prototype (stage-1 bitmaps plus a node writer) measures it; a lazy tree that writes nothing until read makes the floor of `parse` itself the classification pass.",
  },
};

// THE FLOOR MODEL (step 0 above): a floor is the sum of the job's steps, each a unit cost times a
// count measured on the row's own case and delivery (the bench's `stats` mode). One number per row
// hid which work it priced; here every part prints, so a missing or overpriced step is visible.

/** What a case holds under one delivery, from `rust-prior-art stats` (`case_stats` in main.rs). */
export type Counts = {
  bytes: number;
  strings: number;
  keys: number;
  scalars: number;
  containers: number;
  roots: number;
  stringBytes: number;
  /** Source end of [3].name on the generated array. Absent without a unique hit. */
  indexEnd?: number;
  /** The selection job returns the match count plus one. Require a checked delivery. */
  matches?: number;
  feeds: number;
  /** Repair sites our own report counts on the case (0 on clean input). */
  repairs: number;
};

/** `call`: once per measured call (one stream, one parse), for work a call pays whatever its input. */
type Unit =
  | "byte"
  | "outside"
  | "indexed"
  | "match"
  | "changedByte"
  | "value"
  | "key"
  | "scalar"
  | "root"
  | "feed"
  | "stringByte"
  | "repair"
  | "call";

/** One step of a job, priced per unit of a measured count. */
export type Step = { step: string; unit: Unit; cost: number; why: string };

const per = (counts: Counts, unit: Unit): number | undefined =>
  ({
    byte: counts.bytes,
    outside: counts.bytes - counts.stringBytes,
    indexed:
      counts.indexEnd !== undefined && counts.indexEnd > 0 && counts.indexEnd <= counts.bytes
        ? counts.indexEnd
        : undefined,
    match: counts.matches,
    changedByte: counts.repairs > 0 ? counts.bytes : 0,
    value: counts.strings + counts.keys + counts.scalars + counts.containers,
    key: counts.keys,
    scalar: counts.scalars,
    root: counts.roots,
    feed: counts.feeds,
    stringByte: counts.stringBytes,
    repair: counts.repairs,
    call: 1,
  })[unit];

// The steady loops bound one step, never a whole call. A cheaper block scan
// replaces only its own price. Leave scalar tails optimistic on short inputs.
const STRING_BODY: Step = {
  step: "find stops inside strings",
  unit: "stringByte",
  cost: 36 / 64,
  why: "NEON text_stop at fd61eea1 retires 36 instructions per clear 64 bytes, including loads, nibble lookup, reduction and loop control. Escapes need more work. A cheaper stop test lowers this estimate.",
};
const CLASSIFY: Step = {
  step: "classify bytes outside strings",
  unit: "outside",
  cost: 0.94,
  why: "at most what `ours:string/1048576` pays for its WHOLE job (UTF-8 check of the bytes, string scan with one combined quote/backslash/control mask per two 16-byte blocks, one node): 0.94/B, below the 1/B this step was priced at from simdjson stage 1; how much of that the UTF-8 check holds is unsplit, so the step may be lower still. simdjson stage 1: quote, backslash and structural bitmaps in 64-byte NEON blocks. Token feeds (a few bytes each) cannot fill a block per feed; what a scalar resumable machine pays there, measured on dirty/32768 (bench `proto-byte-table`): a transition table `T[state][CLASS[byte]]` with actions as flag bits costs about 17.5/B plus about 36 per feed, nearly all of the per-byte part being node writes on that token-dense case, so a match-based loop and a scalar skip to the next quote inside strings measured the same (no lever there); a per-byte test of side state (an `Option` judge, a bounds-checked read through `self`) adds about 5/B, and the doubt judge run as a separate stepper adds about 5/B more, so judge phases belong in the same table as plain states over a local slice: folded so, the judged machine costs about 19.6/B plus about 80 per feed (24.6/B @16, 3x under the product's 74), the extra per-feed cost over 36 being the stream buffer's append and growth (switched off, reading each chunk in place: about 32 per feed plus 17.5/B); a view reads finished spans after their chunk is gone, so the one copy per kept byte stays, and reserving ahead or a fixed-width small copy measured no gain: the excess is the copy call per feed. A walk classifying 64-byte blocks per few-byte feed measured 1.25-1.69x worse than the per-byte reader, so SIMD serves token feeds only over bytes a later feed has not yet read; a transition-table reader built in the crate from this prototype measured 1.18x slower than the crate's loop (its string loop already skips with one load), so the prototype's lead is its lighter per-token work, not the table (stored natively with no per-feed state round trip it still measured 137.6/B @4 and 66.9/B @16 against the loop's 133.7 and 64.6 on `dirty/32768` with a view per feed)",
};
const SCAN = [CLASSIFY, STRING_BODY];
const NODE: Step = {
  step: "write each value",
  unit: "value",
  cost: 15,
  why: "one document entry, scalar converted (10-20 by the unit costs above)",
};
const EVENT: Step = {
  step: "validate each value",
  unit: "value",
  cost: 6,
  why: "a table automaton step per grammar event, no node written (search-rare evidence: about 6 reachable)",
};
const USE: Step = {
  step: "use each value",
  unit: "value",
  cost: 6,
  why: "one load of the entry, a branch on its kind, an addition and the step to the next entry; the end of a list or object is known from its count. Invalid if a walk is counted below it",
};
const KEY_TEST: Step = {
  step: "test each key",
  unit: "key",
  cost: 0,
  why: "a selector step: length then bytes against the wanted label. Measured free beyond classification: `proto-select-fused`, where the label test rides the stage-1 pass, reads 2.19-2.34/B on ladder, wide and transcript, below `proto-select-stage1` with separate label passes (2.99-3.21/B), and `insn.ts --units` fits no per-key cost (-0.7 per value). The typed 5 per key overstated the floor",
};
const FILL: Step = {
  step: "fill each field",
  unit: "value",
  cost: 10,
  why: "a typed field set from a scalar, no tree node",
};
const ROOT: Step = {
  step: "deliver each root",
  unit: "root",
  cost: 50,
  why: "an item handed back per root (outcome, completion)",
};
const FEED: Step = {
  step: "take each feed",
  unit: "feed",
  cost: 20,
  why: "first principles: append the chunk (about 10: a length check and a short copy), test the reader's state for the plain lane and move one end offset (about 5), return (about 5); classifying the bytes is the per-byte step, not this one. A prototype paid 78 per viewed feed with SPINE, an upper bound from a design that resumed a full automaton per feed. Invalidator: a lane whose measured per-feed cost on ours-view at tokens stays above 20 once per-feed bookkeeping runs only when a root finishes",
};
const SPINE: Step = {
  step: "hand back the open spine per feed",
  unit: "feed",
  cost: 10,
  why: "a view borrows the document being written (a handle over the stream, no copy), so per feed only the handle is built and the innermost open level found: O(1), not one read per open level. The earlier 40 priced reading about four levels from the open stack, which a borrowed view never does. Invalidator: a view contract that must copy or walk the spine per feed",
};
const RENDER: Step = {
  step: "read the visible nodes per view",
  unit: "feed",
  cost: 120,
  why: "about 10 visible nodes (measured 9.5 per view on transcript@tokens) at 12 each: a prototype that renders paid 198 per viewed feed against 78 without (15 rows at tokens, 16 and 4096); the typed 15 per node overstated it",
};
const SCHEMA: Step = {
  step: "resolve each value's schema once",
  unit: "value",
  cost: 21,
  why: "its key matched against the declared names and its child schema looked up, once per value: a prototype that looks them up paid 92.3 per value against 71.4 without at equal 2.39 per byte (string/1048576, floats/4096, wide/4096, ladder/65536, transcript/32768; fit within 6%); the typed 30 overstated it",
};
const SCHEMA_READ: Step = {
  step: "read the schema once per stream",
  unit: "call",
  cost: 1100,
  why: "a stream on a fresh parser has no kept reading, so it reads its schema once: the bench schema (`TRANSCRIPT_SCHEMA`: 301 bytes, 22 keys, 13 objects) classified once (about 300), each key matched to its meaning or stored as a name (about 20 each, 440) and each object written (about 30 each, 390); derived, unmeasured. Invalidator: a prototype compile measuring less, or a caller job holding its reading across streams (then the step leaves the job)",
};
const FRAGMENT: Step = {
  step: "emit the fragments per feed",
  unit: "feed",
  cost: 20,
  why: "the new text of the open value handed back as a slice",
};
const COPY: Step = {
  step: "copy every byte out",
  unit: "byte",
  cost: 1,
  why: "repaired or written text: a bulk copy",
};
const WRITE_TEXT: Step = {
  step: "copy text up to what needs an escape",
  unit: "byte",
  cost: 18 / 32,
  why: "32 bytes loaded, compared with a quote, a backslash and the controls, the comparisons joined and tested, the bytes stored and both cursors moved: about 18 instructions. Invalidator: a wider vector or a comparison that tells all three at once",
};
const TRANSCODE: Step = {
  step: "transcode every byte",
  unit: "byte",
  cost: 1,
  why: "UTF-16 to UTF-8 by SIMD",
};
const FIND_MEMBER: Step = {
  step: "find each member by key",
  unit: "key",
  cost: 20,
  why: "hash or compare a short key, then compare its bytes with the one member it can be; unmeasured",
};
const SHARE: Step = {
  step: "share the value",
  unit: "call",
  cost: 10,
  why: "a copy nobody changes needs only another owner of the same storage: one counted reference",
};
const ORDER_KEYS: Step = {
  step: "order each key",
  unit: "key",
  cost: 10,
  why: "about two comparisons per key at the few members an object usually holds; unmeasured",
};
const EXACT: Step = {
  step: "convert each number exactly",
  unit: "scalar",
  cost: 40,
  why: "an exact decimal conversion per number",
};
const REPARSE_NESTED: Step = {
  step: "read nested JSON in strings",
  unit: "stringByte",
  cost: 1,
  why: "each string body classified again as JSON",
};

const REPAIR: Step = {
  step: "repair each damage site",
  unit: "repair",
  cost: 40,
  why: "the damaged byte re-read by the recovery decision and its fix applied (counted by our report; 0 on clean input)",
};

// A descendant label can rule out a region without validating its grammar.
// Charge the candidate search once, then only values handed to the caller.
const DELIVER_MATCH: Step = { ...NODE, step: "deliver each hit", unit: "match" };
const LABEL_SCAN: Step = {
  step: "find candidate keys",
  unit: "byte",
  cost: 46 / 64,
  why: "NEON next_key at fd61eea1 retires 46 instructions per clear 64 bytes. It tests a quote followed by the initial or an escape. A cheaper candidate mask lowers this cost. Confirming candidates and resolving damage can add work.",
};
const INDEX_SCAN: Step = {
  step: "reach the indexed value",
  unit: "indexed",
  cost: CLASSIFY.cost,
  why: "Through the chosen value the reader needs boundaries and the requested key. The rest of the array cannot affect this fixed path on the generated records. A cheaper structural scan lowers the prefix cost.",
};
const BY_LABEL = [LABEL_SCAN, DELIVER_MATCH];
const BY_INDEX = [INDEX_SCAN, DELIVER_MATCH];

const PARSE = [...SCAN, NODE, REPAIR];
const SELECT = [...SCAN, EVENT, KEY_TEST, REPAIR];
const STREAM = [...SCAN, NODE, FEED, ROOT];
const VIEW = [...STREAM, SPINE];

/** Every job's steps end to end, keyed by the row's subject without `ours-`/`proto-` (`ours:` is
 * `parse`). A subject missing here fails `insn.ts`. */
export const STEPS = {
  parse: PARSE,
  // `proto-parse-grammar`: the one-pass prototype plus grammar legality (R-damaged).
  "parse-grammar": PARSE,
  "parse-words": PARSE,
  "parse-escapes": PARSE,
  "parse-prose": PARSE,
  unbounded: PARSE,
  "opt-locations": PARSE,
  "opt-resolve": PARSE,
  "opt-drop-dangerous": PARSE,
  "opt-object-only": PARSE,
  "opt-diagnostics": PARSE,
  stepped: PARSE,
  span: PARSE,
  malformed: PARSE,
  reported: PARSE,
  utf16: [TRANSCODE, ...PARSE],
  // `&str` in: the caller already holds checked text, so no UTF-8 step; the rest is the parse.
  str: PARSE,
  // Numbers converted while parsing: the conversion is part of writing each number node.
  converted: PARSE,
  // Parsed, then every value used once: a load, a test of its kind and what is done with it.
  walked: [...PARSE, USE],
  "converted-walked": [...PARSE, USE],
  each: [...PARSE, USE],
  "converted-each": [...PARSE, USE],
  // The same uses while the text is read: nothing is written.
  gather: [...SCAN, EVENT, USE, REPAIR],
  exact: [...PARSE, EXACT],
  nested: [...PARSE, REPARSE_NESTED],
  typed: [...SCAN, FILL],
  "typed-recover": [...SCAN, FILL, REPAIR],
  // A reply filled into the caller's type: no tree, fixes applied on the way (0 on clean input).
  "typed-reply": [...SCAN, FILL, REPAIR],
  "typed-tree": [FILL],
  // A published file filled into derived structs (sonic-rs `deserialize_struct`): every byte classified, every field filled.
  "typed-struct": [...SCAN, FILL],
  "typed-struct-str": [...SCAN, FILL],
  // Check a whole document, keep nothing: classify every byte.
  skip: SCAN,
  // Pull and decode every token, build nothing.
  iter: [...SCAN, EVENT],
  // A foreign tree (`serde_json::Value`): the parse's work.
  "serde-value": PARSE,
  // An unchanged result can borrow the input. After edits, input length
  // approximates the output size until the census measures the actual splices.
  repair: [...SCAN, EVENT, REPAIR, { ...COPY, step: "copy changed text", unit: "changedByte" }],
  many: [...PARSE, ROOT],
  reader: [...PARSE, ROOT],
  merge: [...PARSE, FILL],
  // Per call: `PER_CALL` holds what one call touches.
  "edit-read": [FIND_MEMBER],
  "edit-push": [NODE],
  "edit-clone": [SHARE],
  "edit-change": [FIND_MEMBER, NODE, SHARE],
  "edit-build": [NODE],
  "edit-look-up": [FIND_MEMBER],
  "edit-items": [FIND_MEMBER],
  "edit-members": [FIND_MEMBER],
  "write-sorted": [...PARSE, ORDER_KEYS, FILL, WRITE_TEXT],
  write: [FILL, WRITE_TEXT],
  // The same emit with the tree parsed before the counted calls (sonic-rs `serialize_value`).
  "write-only": [FILL, WRITE_TEXT],
  // Pretty: the same emit plus indentation bytes, which WRITE_TEXT prices per input byte too low; the
  // floor stays a lower bound until a row needs the indent bytes counted.
  "write-pretty-only": [FILL, WRITE_TEXT],
  stream: STREAM,
  "text-stream": STREAM,
  view: VIEW,
  "read-view": VIEW,
  "change-view": VIEW,
  "open-view": VIEW,
  fragments: [...STREAM, FRAGMENT],
  "selected-stream": [...SELECT, FEED],
  "schema-view": [...VIEW, RENDER, SCHEMA, SCHEMA_READ],
  // Only the nodes on the way to a change are matched, so the view alone bounds it from below.
  "schema-change": VIEW,
  "search-rare": BY_LABEL,
  "search-frequent": BY_LABEL,
  "path-each": SELECT,
  "sel-opt-locations": SELECT,
  "sel-opt-resolve": SELECT,
  "sel-opt-drop-dangerous": SELECT,
  "sel-opt-diagnostics": SELECT,
  "path-index": BY_INDEX,
  "key-prefix": SELECT,
  "key-wide": SELECT,
  "value-prefix": SELECT,
  "value-equals": SELECT,
  occurrences: SELECT,
  "skip-frequent": SELECT,
  "skip-subtree": SELECT,
  shape: SELECT,
  "shape-records": SELECT,
  // Record shape fingerprints: read every byte, touch each event once, hash each key's bytes (the
  // per-byte cost a key test pays), and one per-record step (sorting the entries, one fold).
  "record-shape": [...SCAN, EVENT, KEY_TEST, ROOT],
  "select-records": SELECT,
  get: SELECT,
  "get-stop": SELECT,
  // The `-text` twins (`rust/bench/AGENTS.md`): the read plus writing each match as text. Only the
  // matches are written, and no count holds their bytes, so the writing is left out and the floor
  // stays below the job. Pricing a copy of the whole input put it above calls that were measured.
  "get-stop-text": SELECT,
  "get-text": SELECT,
  "search-rare-text": BY_LABEL,
  "rs-canada-second": SELECT,
  "rs-canada-second-text": SELECT,
  "rs-canada-coord": SELECT,
  "rs-canada-coord-text": SELECT,
  "rs-citm-seat": SELECT,
  "rs-citm-seat-text": SELECT,
  "rs-twitter-count": SELECT,
  "rs-twitter-count-text": SELECT,
  "rs-twitter-any-count": BY_LABEL,
  "rs-twitter-any-count-text": BY_LABEL,
  "rs-user-mention": SELECT,
  "rs-user-mention-text": SELECT,
  "rs-first-index": SELECT,
  "rs-first-index-text": SELECT,
  "rs-ast-nested-inner": SELECT,
  "rs-ast-nested-inner-text": SELECT,
  "rs-ast-inner-first": SELECT,
  "rs-ast-inner-first-text": SELECT,
  "rs-bestbuy-video": SELECT,
  "rs-bestbuy-video-text": SELECT,
  "rs-bestbuy-any-video": BY_LABEL,
  "rs-bestbuy-any-video-text": BY_LABEL,
  "rs-bestbuy-all": SELECT,
  "rs-bestbuy-all-text": SELECT,
  "rs-google-steps": SELECT,
  "rs-google-steps-text": SELECT,
  "rs-google-modes": SELECT,
  "rs-google-modes-text": SELECT,
  "rs-google-any-modes": BY_LABEL,
  "rs-google-any-modes-text": BY_LABEL,
  "rs-walmart-names": SELECT,
  "rs-walmart-names-text": SELECT,
  "rs-walmart-stock": SELECT,
  "rs-walmart-stock-text": SELECT,
  "search-frequent-text": BY_LABEL,
  "path-each-text": SELECT,
  "path-index-text": BY_INDEX,
  "key-prefix-text": SELECT,
  "key-wide-text": SELECT,
  "value-prefix-text": SELECT,
  "value-equals-text": SELECT,
  "occurrences-text": SELECT,
} satisfies Record<string, Step[]>;

/** What a job hands its caller. A rival is a reference for a row only when it delivers the same
 * kind (`insn.ts` refuses any other): a full tree costs more than matches, text less than a tree,
 * so a cross-kind figure is neither a target nor a bound. Each kind has its own steps above and
 * so its own floor: one kind's design never caps another's.
 * - `tree`: a navigable value of the whole (or skipped/spanned) input.
 * - `typed`: a caller's own struct filled from the input.
 * - `text`: JSON text out (repaired or serialised), no tree kept.
 * - `values`: each finished root, delivered as it completes.
 * - `partial`: the best whole partial value after every delta.
 * - `typed-partial`: a partial of the caller's schema/type after every delta.
 * - `fragments`: append-only pieces of the values as they arrive.
 * - `matches`: only the selected values, counts or paths. */
export type Output =
  | "tree"
  | "typed"
  | "text"
  | "values"
  | "partial"
  | "typed-partial"
  | "fragments"
  | "matches";

/** Every job's output kind; the type makes a job without one, or a stray key, a compile error. */
export const OUTPUT: Record<keyof typeof STEPS, Output> = {
  parse: "tree",
  "parse-grammar": "tree",
  "parse-words": "tree",
  "parse-escapes": "tree",
  "parse-prose": "tree",
  unbounded: "tree",
  "opt-locations": "tree",
  "opt-resolve": "tree",
  "opt-drop-dangerous": "tree",
  "opt-object-only": "tree",
  "opt-diagnostics": "tree",
  stepped: "tree",
  span: "tree",
  malformed: "tree",
  reported: "tree",
  utf16: "tree",
  // The unchecked parse (`&str` in): the same tree as `ours`, minus UTF-8 validation.
  str: "tree",
  // The parse with numbers converted at parse (insn.ts `ours-converted`).
  converted: "tree",
  walked: "values",
  "converted-walked": "values",
  each: "values",
  "converted-each": "values",
  gather: "values",
  exact: "tree",
  nested: "tree",
  "typed-reply": "typed",
  typed: "typed",
  "typed-recover": "typed",
  "typed-tree": "typed",
  "typed-struct": "typed",
  "typed-struct-str": "typed",
  skip: "values",
  iter: "values",
  "serde-value": "tree",
  repair: "text",
  many: "values",
  reader: "values",
  merge: "tree",
  "edit-read": "matches",
  "edit-push": "tree",
  "edit-clone": "tree",
  "edit-change": "tree",
  "edit-build": "tree",
  "edit-look-up": "matches",
  "edit-items": "matches",
  "edit-members": "matches",
  "write-sorted": "text",
  write: "text",
  "write-only": "text",
  "write-pretty-only": "text",
  stream: "values",
  "text-stream": "values",
  view: "partial",
  "read-view": "partial",
  "change-view": "partial",
  "open-view": "partial",
  fragments: "fragments",
  "selected-stream": "matches",
  "schema-view": "typed-partial",
  "schema-change": "typed-partial",
  "search-rare": "matches",
  "search-frequent": "matches",
  "path-each": "matches",
  "sel-opt-locations": "matches",
  "sel-opt-resolve": "matches",
  "sel-opt-drop-dangerous": "matches",
  "sel-opt-diagnostics": "matches",
  "path-index": "matches",
  "key-prefix": "matches",
  "key-wide": "matches",
  "value-prefix": "matches",
  "value-equals": "matches",
  occurrences: "matches",
  "skip-frequent": "tree",
  "skip-subtree": "tree",
  shape: "matches",
  "shape-records": "matches",
  "record-shape": "matches",
  "select-records": "matches",
  get: "matches",
  "get-stop": "matches",
  "get-stop-text": "matches",
  "get-text": "matches",
  "search-rare-text": "matches",
  "rs-canada-second": "matches",
  "rs-canada-second-text": "matches",
  "rs-canada-coord": "matches",
  "rs-canada-coord-text": "matches",
  "rs-citm-seat": "matches",
  "rs-citm-seat-text": "matches",
  "rs-twitter-count": "matches",
  "rs-twitter-count-text": "matches",
  "rs-twitter-any-count": "matches",
  "rs-twitter-any-count-text": "matches",
  "rs-user-mention": "matches",
  "rs-user-mention-text": "matches",
  "rs-first-index": "matches",
  "rs-first-index-text": "matches",
  "rs-ast-nested-inner": "matches",
  "rs-ast-nested-inner-text": "matches",
  "rs-ast-inner-first": "matches",
  "rs-ast-inner-first-text": "matches",
  "rs-bestbuy-video": "matches",
  "rs-bestbuy-video-text": "matches",
  "rs-bestbuy-any-video": "matches",
  "rs-bestbuy-any-video-text": "matches",
  "rs-bestbuy-all": "matches",
  "rs-bestbuy-all-text": "matches",
  "rs-google-steps": "matches",
  "rs-google-steps-text": "matches",
  "rs-google-modes": "matches",
  "rs-google-modes-text": "matches",
  "rs-google-any-modes": "matches",
  "rs-google-any-modes-text": "matches",
  "rs-walmart-names": "matches",
  "rs-walmart-names-text": "matches",
  "rs-walmart-stock": "matches",
  "rs-walmart-stock-text": "matches",
  "search-frequent-text": "matches",
  "path-each-text": "matches",
  "path-index-text": "matches",
  "key-prefix-text": "matches",
  "key-wide-text": "matches",
  "value-prefix-text": "matches",
  "value-equals-text": "matches",
  "occurrences-text": "matches",
};

/** A row's output kind; `undefined` for a job with no steps (which fails `insn.ts`). */
export const outputOf = (spec: string): Output | undefined =>
  (OUTPUT as Record<string, Output>)[jobOf(spec)];

const touched = (some: Partial<Counts>): Omit<Counts, "feeds"> => ({
  bytes: 1,
  strings: 0,
  keys: 0,
  scalars: 0,
  containers: 0,
  roots: 0,
  stringBytes: 0,
  repairs: 0,
  ...some,
});

/** Rows counted per call (`get-stop`, no input size): what one call must touch, so `floorOf` gets
 * these counts with `bytes: 1` and returns instructions per call. Transcript: the match is the
 * record's first member (`{"type":"…"`, about 20 bytes, one key, one string). Ladder: the match is
 * in the last array element, so the whole `ladder/65536` case is passed (`case` = its stats row). */
export const PER_CALL: Record<string, { case: string } | Omit<Counts, "feeds">> = {
  "get-stop:transcript": {
    bytes: 20,
    strings: 1,
    keys: 1,
    scalars: 0,
    containers: 1,
    roots: 1,
    stringBytes: 10,
    repairs: 0,
  },
  "get-stop:ladder": { case: "ladder/65536" },
  // sonic-rs `get_from`: the match follows the whole `statuses` array, so the full file is passed.
  "get-stop:file/twitter": { case: "file/twitter" },
  "get-stop-text:transcript": {
    bytes: 20,
    strings: 1,
    keys: 1,
    scalars: 0,
    containers: 1,
    roots: 1,
    stringBytes: 10,
    repairs: 0,
  },
  "get-stop-text:ladder": { case: "ladder/65536" },
  "get-stop-text:file/twitter": { case: "file/twitter" },
  // The counts `src/jobs/editing.rs` fixes for one call.
  "edit-read:file/twitter": touched({ keys: 4 }),
  "edit-push:transcript/1024": touched({ scalars: 100, containers: 1 }),
  "edit-clone:file/twitter": touched({}),
  "edit-change:file/twitter": touched({ keys: 10, scalars: 10 }),
  "edit-build:transcript/1024": touched({ keys: 100_500, scalars: 100_000, containers: 501 }),
  "edit-look-up:transcript/1024": touched({ keys: 10_000 }),
  "edit-items:transcript/1024": touched({ keys: 10_000 }),
  "edit-members:transcript/1024": touched({ keys: 20_000 }),
  // `get` reads its case to the last element's `meta.n`, counted per call like `get-stop`.
  "get:ladder/65536": { case: "ladder/65536" },
  "get-text:ladder/65536": { case: "ladder/65536" },
};

// A copy inherits its job's answer check, even when only the copy was scheduled.
// The common suffix does not establish equivalent delivery.
export function jobSubject(spec: string) {
  const copy = originOf(spec);
  if (!copy) return spec;
  return "ours" + spec.slice(copy[0].length);
}

/** The job a row spec measures (`ours-view:transcript/1024@tokens` is `view`). */
export function jobOf(spec: string): string {
  const subject = jobSubject(subjectOf(spec));
  return subject === "ours" ? "parse" : subject.replace(/^(?:ours|proto)-/u, "");
}

/** A row's floor: each step's share per input byte (per call when `perCall`, as `get-stop` rows
 * are counted) and their sum; `undefined` when its job has no steps (which fails `insn.ts`). */
export function floorOf(
  spec: string,
  counts: Counts,
  perCall = false,
): { perByte: number; parts: { step: string; perByte: number; why: string }[] } | undefined {
  const steps = (STEPS as Record<string, Step[]>)[jobOf(spec)];
  const divisor = perCall ? 1 : counts.bytes;
  if (steps === undefined || divisor === 0) return undefined;
  const parts = [];
  for (const { step, why, unit, cost } of steps) {
    const n = per(counts, unit);
    // Missing evidence never stands for zero work, especially on old snapshots.
    if (n === undefined || !Number.isSafeInteger(n) || n < 0) return undefined;
    parts.push({ step, why, perByte: (cost * n) / divisor });
  }
  return { perByte: parts.reduce((sum, p) => sum + p.perByte, 0), parts };
}
