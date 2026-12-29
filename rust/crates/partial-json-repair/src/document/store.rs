//! Node storage: closed containers as contiguous immutable ranges, built through one reused stack.
//!
//! Why this shape (D0): a container's members are only final when it closes, because recovery may
//! still retract or revise them (truncate to a mark). So open containers collect member nodes on
//! ONE scratch stack shared by every depth, and closing moves that container's range into the
//! Document in one copy; the parent then receives one node pointing at the range. Closed ranges
//! never change, which is what lets previews share them and protects completed branches. No
//! container allocates on its own: allocations grow with the Document's capacity, not node count.

use super::key_index::{KeyIndex, PROBE_LIMIT, key_order, mix, prefix, probe};
use super::node::{DOUBLE, IN_BUFFER, KEPT, Kind, LONE_SURROGATE, NULL_PROTOTYPE, Node, SPAN};
use crate::value::{AzaJson, AzaJsonItems, AzaJsonMembers};
use crate::{AzaJsonNumber, AzaJsonString};
use alloc::boxed::Box;
use alloc::string::String;
use alloc::vec::Vec;

/// Parsed values as nodes. Index 0 onward holds closed ranges in closing order; a container node
/// names its members as `a` (first index) and `b` (count; an object counts key and value nodes).
///
/// Source text a string node names stays in the source (`SPAN`); other string text lives in the
/// `arena` and exact numbers in a side table, which a node indexes with `a`. A key is a string
/// node of kind `Key`. Arena and tables are append-only, so a retraction drops only nodes.
///
/// Aligned to 8 on every target: `stored.rs` `Packed` keeps a tag in the low bits of its address.
#[derive(Clone, Debug, Default)]
#[repr(align(8))]
pub(crate) struct Document<'a> {
    pub(crate) nodes: Vec<Node>,
    /// The whole input text when the parse has one (direct whole-text runs), else empty: `SPAN`
    /// string nodes index it. Borrowed, so it costs one pointer, never a copy.
    pub(crate) source: &'a str,
    pub(crate) arena: Arena,
    /// Exact-number text, owned, for exact numbers whose spelling is not a slice of `source`
    /// (recovered, streamed or detached ones). An exact number the strict reader meets in the input
    /// is a `SPAN` node instead (`DocumentBuilder::exact_number`): under `exact_numbers` every
    /// number is exact, and an owned entry each cost twice the whole parse.
    pub(crate) numbers: Vec<AzaJsonNumber<'static>>,
    /// Lookup index of each object wider than `INDEXED`, built once at close. Usually an
    /// open-addressing table of member numbers (two 16-bit slots per word, `EMPTY_SLOT` when free),
    /// whose build is also the duplicate check: one linear pass, no sort. An object whose keys
    /// probe past `PROBE_LIMIT` (crafted collisions under the fixed mix: the core has no entropy
    /// source) or with too many members for a 16-bit slot stores member numbers sorted by
    /// `key_order` instead, so crafted keys cost `n log n`, never a quadratic walk.
    pub(crate) member_index: Vec<u32>,
    /// `(first member node, start in member_index)` per indexed object, `SORTED` set in `start`
    /// for the sorted form. A table's slot count is not stored: [`table_slots`] derives it from
    /// the member count. Objects close in node order, so this list is sorted by its first field
    /// without sorting it.
    pub(crate) indexed: Vec<(usize, usize)>,
}

/// Objects with more members than this get a member index at close; a scan of up to this many
/// keys is cheaper than the index, as measured for the open-object duplicate check.
pub(crate) const INDEXED: usize = 16;

/// Marks an `indexed` start whose object holds the sorted form rather than a table; starts stay
/// far below it.
pub(crate) const SORTED: usize = 1 << (usize::BITS - 1);

/// Slot count of a table for `members` keys: a power of two at least twice the members, so the
/// load stays at or under half and probe runs stay short.
pub(crate) fn table_slots(members: usize) -> usize {
    (members * 2).next_power_of_two()
}

/// A Document's own string bytes: valid UTF-8 in `text`, strings holding a lone surrogate (WTF-8,
/// no `&str` reading) in `wtf8`; an `IN_BUFFER` node's `a`/`b` are its offset and length, and
/// `LONE_SURROGATE` says which buffer. One growable buffer each, never one heap string per string:
/// a stream detaches its value at every chunk boundary, and a per-string table made that one
/// allocation per string token plus a walk over every string read so far. Text is read back with
/// a char-boundary check only; a single byte buffer would need UTF-8 re-validation per read, a
/// second pass over bytes the reader already validated.
#[derive(Clone, Debug, Default)]
pub(crate) struct Arena {
    text: String,
    wtf8: Vec<u8>,
}

impl Arena {
    fn push(&mut self, kind: Kind, text: AzaJsonString<'_>) -> Node {
        let (flags, at, len) = match text {
            // A decoded string arriving at an empty arena becomes the arena: its buffer is taken,
            // not copied (a long model-output body with escapes is one such string, and a copy
            // held it twice).
            AzaJsonString::Text(alloc::borrow::Cow::Owned(text)) if self.text.is_empty() => {
                let len = text.len();
                self.text = text;
                (IN_BUFFER, 0, len)
            }
            AzaJsonString::Text(text) => {
                let at = self.text.len();
                self.text.push_str(&text);
                (IN_BUFFER, at, text.len())
            }
            AzaJsonString::Wtf8(bytes) => {
                let at = self.wtf8.len();
                self.wtf8.extend_from_slice(&bytes);
                (IN_BUFFER | LONE_SURROGATE, at, bytes.len())
            }
        };
        // An empty string owns no bytes, so it holds no position either: written at the end, it
        // pointed past the text once an earlier tail was released or truncated (a pending key
        // released after the cut empty value placed behind it).
        let at = if len == 0 { 0 } else { at };
        Node::new(kind, flags, at as u64, len as u64)
    }

    fn bytes(&self, node: Node) -> &[u8] {
        let (at, len) = (node.a() as usize, node.b() as usize);
        if node.has(LONE_SURROGATE) {
            &self.wtf8[at..at + len]
        } else {
            &self.text.as_bytes()[at..at + len]
        }
    }

    fn get(&self, node: Node) -> AzaJsonString<'_> {
        let (at, len) = (node.a() as usize, node.b() as usize);
        if node.has(LONE_SURROGATE) {
            AzaJsonString::Wtf8(alloc::borrow::Cow::Borrowed(&self.wtf8[at..at + len]))
        } else {
            AzaJsonString::Text(alloc::borrow::Cow::Borrowed(&self.text[at..at + len]))
        }
    }

    /// Drops `node`'s text when it is the last thing written to its buffer; otherwise keeps it (an
    /// unreferenced entry, as for any retracted value).
    fn release_tail(&mut self, node: Node) {
        let (at, len) = (node.a() as usize, node.b() as usize);
        if node.has(LONE_SURROGATE) {
            if self.wtf8.len() == at + len {
                self.wtf8.truncate(at);
            }
        } else if self.text.len() == at + len {
            self.text.truncate(at);
        }
    }

    const fn lengths(&self) -> (usize, usize) {
        (self.text.len(), self.wtf8.len())
    }
}

/// Member key bytes of an object whose key and value nodes start at `start` in `nodes`, by member
/// number (`None` past the members on hand): what a key index reads instead of storing the keys.
fn member_keys<'s>(
    nodes: &'s [Node],
    start: usize,
    document: &'s Document<'_>,
) -> impl Fn(usize) -> Option<&'s [u8]> + 's {
    move |member| {
        nodes
            .get(start + 2 * member)
            .map(|&node| document.text_bytes(node))
    }
}

fn unspan(
    source: &str,
    arena: &mut Arena,
    numbers: &mut Vec<AzaJsonNumber<'static>>,
    node: Node,
) -> Node {
    if !node.has(SPAN) {
        return node;
    }
    let (start, len) = (node.a() as usize, node.b() as usize);
    // A number span (`exact_number`) becomes the owned side entry every non-span reader expects;
    // pushed into the arena it would read as a `numbers` index.
    if node.kind() == Kind::Number {
        let at = numbers.len() as u64;
        numbers.push(AzaJsonNumber::Exact(alloc::borrow::Cow::Owned(
            source[start..start + len].into(),
        )));
        return Node::new(Kind::Number, 0, at, 0);
    }
    let text = AzaJsonString::Text(alloc::borrow::Cow::Borrowed(&source[start..start + len]));
    arena.push(node.kind(), text)
}

/// A string or key node's bytes from the parts of a Document, for code that holds another part
/// mutably (the index build writes `member_index` while reading keys).
fn node_bytes<'d>(source: &'d str, arena: &'d Arena, node: Node) -> &'d [u8] {
    if node.has(SPAN) {
        let (start, len) = (node.a() as usize, node.b() as usize);
        return &source.as_bytes()[start..start + len];
    }
    arena.bytes(node)
}

impl<'a> Document<'a> {
    /// A string or key node's text, borrowed from the source or the arena.
    pub(crate) fn text(&self, node: Node) -> AzaJsonString<'_> {
        if node.has(SPAN) {
            return AzaJsonString::Text(alloc::borrow::Cow::Borrowed(self.span(node)));
        }
        self.arena.get(node)
    }

    /// A string or key node's bytes (WTF-8), for equality tests.
    pub(crate) fn text_bytes(&self, node: Node) -> &[u8] {
        node_bytes(self.source, &self.arena, node)
    }

    /// A string or key node's text at the source lifetime, for a reader that keeps it while the
    /// Document changes: free for a span, an owned copy for arena text.
    pub(crate) fn text_value(&self, node: Node) -> AzaJsonString<'a> {
        if node.has(SPAN) {
            let (start, len) = (node.a() as usize, node.b() as usize);
            let source: &'a str = self.source;
            return AzaJsonString::Text(alloc::borrow::Cow::Borrowed(&source[start..start + len]));
        }
        self.arena.get(node).into_owned()
    }

    fn span(&self, node: Node) -> &str {
        let (start, len) = (node.a() as usize, node.b() as usize);
        &self.source[start..start + len]
    }
}

impl Document<'_> {
    /// Detaches the Document from the source: span text is copied into the arena. Only a Document
    /// over a whole input has spans; arena text is already owned, so a stream value crossing many
    /// chunk boundaries walks and copies nothing here.
    pub(crate) fn into_owned(mut self) -> Document<'static> {
        if !self.source.is_empty() {
            let (source, arena, numbers) = (self.source, &mut self.arena, &mut self.numbers);
            for node in &mut self.nodes {
                *node = unspan(source, arena, numbers, *node);
            }
        }
        Document {
            nodes: self.nodes,
            source: "",
            arena: self.arena,
            numbers: self.numbers,
            member_index: self.member_index,
            indexed: self.indexed,
        }
    }
}

impl Open {
    pub(crate) fn is_object(&self) -> bool {
        self.kind == Kind::Object
    }
}

/// Builds a Document; `stack` holds the members of every open container, outermost first.
///
/// The open-container records are the CALLER's: recovery keeps each in its frame beside the
/// selection state of that container, so no second stack has to stay aligned with the frames.
/// Every operation that reads or changes an open container takes its record.
#[derive(Default)]
pub(crate) struct DocumentBuilder<'a> {
    /// Owned and written in place with no check: every route writes through here, so sharing
    /// costs nothing here (`src/AGENTS.md` "A shared type serves every route"). A stream view
    /// lends it out whole (`lend`) and the stream `Builder` gives it back (`restore`) before
    /// recovery writes again; it sits empty meanwhile.
    owned: Document<'a>,
    /// Debug builds only: set while the Document is lent, so a write a stream entry point forgot
    /// to precede with `Builder::settle` fails every test instead of vanishing into the empty slot.
    #[cfg(debug_assertions)]
    lent: bool,
    stack: Vec<Node>,
    /// `AzaJsonDuplicateKeys::Keep`: every member is pushed as written, with no lookup, open index
    /// or close-time table, and lookups scan from the end. False (resolve repeats) for the default,
    /// which value construction and other non-parse producers use.
    keep: bool,
}

/// An open container: where its members start on the stack, and what an object needs while its
/// members can still change.
#[derive(Clone, Debug)]
pub(crate) struct Open {
    start: usize,
    kind: Kind,
    null_prototype: bool,
    /// Close marks the object `KEPT`: read under `AzaJsonDuplicateKeys::Keep`, or copied from one.
    kept: bool,
    /// Key to member position once an object outgrows `INDEXED`: a scan per member would make a
    /// wide object quadratic, and keys are attacker-controlled input.
    /// Boxed: only wide objects have one, and every open container carries this field.
    index: Option<Box<KeyIndex>>,
    /// The member whose value the next value replaces: a repeated key keeps its first position and
    /// takes the last value, as JavaScript assignment does.
    replace: Option<usize>,
}

impl<'a> DocumentBuilder<'a> {
    /// Debug builds: fails when the Document is lent to a view (see `lent`); nothing in release.
    #[cfg(debug_assertions)]
    fn check_owned(&self) {
        assert!(
            !self.lent,
            "Document written while lent to a view: settle the stream Builder first"
        );
    }

    /// The Document. While lent to a view it is empty: the stream `Builder` reads it from there.
    #[inline]
    pub(crate) fn document(&self) -> &Document<'a> {
        &self.owned
    }

    /// A leaf value's node, its payload appended to the side tables; not yet placed anywhere, so a
    /// value read and then discarded leaves only an unreferenced table entry (tables are
    /// append-only; nodes are what retraction drops).
    pub(crate) fn leaf(&mut self, value: AzaJson<'_>) -> Node {
        #[cfg(debug_assertions)]
        self.check_owned();
        match value {
            AzaJson::Null => Node::new(Kind::Null, 0, 0, 0),
            AzaJson::Bool(false) => Node::new(Kind::False, 0, 0, 0),
            AzaJson::Bool(true) => Node::new(Kind::True, 0, 0, 0),
            AzaJson::Undefined => Node::new(Kind::Undefined, 0, 0, 0),
            AzaJson::Number(AzaJsonNumber::Double(n)) => Node::double(n),
            AzaJson::Number(number) => {
                let at = self.document().numbers.len() as u64;
                self.owned.numbers.push(number.into_owned());
                Node::new(Kind::Number, 0, at, 0)
            }
            AzaJson::String(text) => self.string(Kind::String, text),
            // A container view is copied through `copy`, never stored as a leaf.
            AzaJson::Array(_) | AzaJson::Object(_) => {
                debug_assert!(false, "leaf() takes scalars");
                Node::new(Kind::Null, 0, 0, 0)
            }
        }
    }

    fn string(&mut self, kind: Kind, text: AzaJsonString<'_>) -> Node {
        #[cfg(debug_assertions)]
        self.check_owned();
        // Text the source lends becomes a span: found by address, so no reader has to say where
        // its slice came from (recovery's window, the strict reader's text and the lookahead
        // are all slices of the one source). The address test is plain integer arithmetic.
        if let AzaJsonString::Text(alloc::borrow::Cow::Borrowed(slice)) = &text {
            let source = self.document().source;
            let offset = (slice.as_ptr() as usize).wrapping_sub(source.as_ptr() as usize);
            if offset <= source.len() && slice.len() <= source.len() - offset {
                return Node::new(kind, SPAN, offset as u64, slice.len() as u64);
            }
        }
        self.owned.arena.push(kind, text)
    }

    /// Adds a value to `open` (`None`: the root), or writes it over the member a repeated key named.
    /// Returns the value a repeated key's member held before, so its storage can be refunded.
    pub(crate) fn place(&mut self, open: Option<&mut Open>, node: Node) -> Option<Node> {
        if let Some(open) = open
            && let Some(at) = open.replace.take()
        {
            return Some(core::mem::replace(
                &mut self.stack[open.start + 2 * at + 1],
                node,
            ));
        }
        self.stack.push(node);
        None
    }

    /// Forgets an unplaced key node: its arena text is dropped when it is the arena's last entry.
    /// An unbuilt (skipped) object writes nothing else, so its pending key always is, and skipped
    /// objects keep memory bounded by depth however many keys they hold.
    pub(crate) fn release_key(&mut self, node: Node) {
        #[cfg(debug_assertions)]
        self.check_owned();
        if node.has(IN_BUFFER) {
            self.owned.arena.release_tail(node);
        }
    }

    /// The position of `open`'s member named `key`, by index once one exists. `open` is the
    /// innermost open container: only it receives keys, so its members run to the stack's end.
    pub(crate) fn member(&self, open: &Open, key: &AzaJsonString<'_>) -> Option<usize> {
        if let Some(index) = &open.index {
            return index.get(key, &member_keys(&self.stack, open.start, self.document()));
        }
        let members = &self.stack[open.start..];
        (0..members.len() / 2)
            .find(|&at| self.document().text_bytes(members[2 * at]) == key.bytes())
    }

    /// Claims `key` at member `at` in `open`'s index. A claim left by a member that was checked
    /// and then dropped (refused, governed, retracted) is never released; it is recognised here
    /// instead: a real prior member sits below `at` and its key node spells `key`. Checking on the
    /// rare hit is cheaper than releasing on every drop path, and no drop path can be missed.
    fn claim_indexed(&self, open: &mut Open, key: &AzaJsonString<'_>, at: usize) -> Option<usize> {
        let index = open.index.as_mut()?;
        let found = index.claim(
            key,
            at,
            &member_keys(&self.stack, open.start, self.document()),
        )?;
        let node = self.stack.get(open.start + 2 * found).copied();
        let real =
            found < at && node.is_some_and(|node| self.document().text_bytes(node) == key.bytes());
        if real {
            return Some(found);
        }
        index.reassign(key, at);
        None
    }

    /// Starts `open`'s next member with `key`'s text. A key already present keeps its position,
    /// and the value that follows replaces that member's value.
    pub(crate) fn push_key(&mut self, open: &mut Open, key: AzaJsonString<'_>) {
        let node = self.string(Kind::Key, key);
        self.push_key_node(open, node);
    }

    /// `push_key` for a key already written as a node (a pending member's key). A repeat drops
    /// the node again (its arena text, when last written), since the member keeps its old key.
    pub(crate) fn push_key_node(&mut self, open: &mut Open, key: Node) {
        match self.existing(open, key) {
            Some(found) => {
                self.release_key(key);
                open.replace = Some(found);
            }
            None => self.stack.push(key),
        }
    }

    /// The member `key` repeats, if any, building the object's index once it outgrows `INDEXED`.
    fn existing(&self, open: &mut Open, key: Node) -> Option<usize> {
        if self.keep {
            return None;
        }
        let at = (self.stack.len() - open.start) / 2;
        let text = self.document().text(key);
        if open.index.is_some() {
            return self.claim_indexed(open, &text, at);
        }
        if let Some(found) = self.member(open, &text) {
            return Some(found);
        }
        if at + 1 > INDEXED {
            let mut index = KeyIndex::default();
            let keys = member_keys(&self.stack, open.start, self.document());
            for member in 0..at {
                index.claim(
                    &self.document().text(self.stack[open.start + 2 * member]),
                    member,
                    &keys,
                );
            }
            index.claim(&text, at, &keys);
            open.index = Some(Box::new(index));
        }
        None
    }

    /// A record for a container whose members start now; the caller keeps it until `close`.
    pub(crate) fn open(&self, kind: Kind, null_prototype: bool) -> Open {
        debug_assert!(matches!(kind, Kind::Array | Kind::Object));
        Open {
            start: self.stack.len(),
            kind,
            null_prototype,
            kept: self.keep && kind == Kind::Object,
            index: None,
            replace: None,
        }
    }

    /// Moves `open`'s members into the Document in one copy; the caller places the returned node.
    pub(crate) fn close(&mut self, open: Open) -> Node {
        #[cfg(debug_assertions)]
        self.check_owned();
        let first = self.document().nodes.len();
        let count = self.stack.len() - open.start;
        // One memcpy: `extend(drain(..))` moved the members one by one (about 4 instructions
        // each, `calltrace.ts` on a view spine).
        self.owned
            .nodes
            .extend_from_slice(&self.stack[open.start..]);
        self.stack.truncate(open.start);
        if !self.keep && open.kind == Kind::Object && count / 2 > INDEXED {
            self.index_members(first, count / 2);
        }
        let flags = if open.null_prototype {
            NULL_PROTOTYPE
        } else {
            0
        };
        let flags = if open.kept { flags | KEPT } else { flags };
        let node = Node::new(open.kind, flags, first as u64, count as u64);
        // The container's own slot, right after its members (`a + b`): a view of the node reads
        // from here whether or not a parent has received it, and no two containers share it,
        // which makes it the container's identity even when empty.
        self.owned.nodes.push(node);
        node
    }

    /// Indexes the closed object whose `members` key/value pairs start at node `first`. When two
    /// members share a key no index is kept, and lookups scan.
    fn index_members(&mut self, first: usize, members: usize) {
        let document = &mut self.owned;
        let start = document.member_index.len();
        if members < usize::from(EMPTY_SLOT) {
            let slots = table_slots(members);
            document.member_index.resize(start + slots / 2, u32::MAX);
            let (nodes, arena, source) = (&document.nodes, &document.arena, document.source);
            let key = |member: usize| node_bytes(source, arena, nodes[first + 2 * member]);
            let table = &mut document.member_index[start..];
            let mask = slots - 1;
            let mut verdict = Some(true);
            'members: for member in 0..members {
                let bytes = key(member);
                let mut slot = slot_of(bytes, mask);
                for _ in 0..PROBE_LIMIT {
                    let held = read_slot(table, slot);
                    if held == EMPTY_SLOT {
                        write_slot(table, slot, member as u16);
                        continue 'members;
                    }
                    if key(usize::from(held)) == bytes {
                        verdict = Some(false);
                        break 'members;
                    }
                    slot = (slot + 1) & mask;
                }
                verdict = None;
                break;
            }
            match verdict {
                Some(true) => {
                    document.indexed.push((first, start));
                    return;
                }
                Some(false) => {
                    document.member_index.truncate(start);
                    return;
                }
                // Crafted collisions: the sorted form below.
                None => document.member_index.truncate(start),
            }
        }
        self.sort_members(first, members);
    }

    fn sort_members(&mut self, first: usize, members: usize) {
        // `key_order` derives each key's whole probe on every comparison, so a comparison sort
        // over it repeated that derivation O(n log n) times: most of a wide object's close. Each
        // member's sort key is computed once instead: its first four bytes (`prefix`, the top of
        // the probe) beside its number, sorted as plain integers; only runs sharing a prefix then
        // pay the full `key_order`. The result is exactly `key_order`, which compares the probe
        // first. Measured on wide/64-4096: 0.70-0.88x time; comparing the prefix inside the old
        // sort gained only 4-7%.
        //
        // The keys sit in temporary nodes on `self.stack` (a = prefix, b = member): the object's
        // 2n member nodes were just drained from it, and `drain` keeps capacity, so the n
        // temporaries never allocate. A separate scratch array cost 3-4% more bytes per parse.
        let base = self.stack.len();
        let document = &mut self.owned;
        let (nodes, arena, source) = (&document.nodes, &document.arena, document.source);
        let key = |member: u32| node_bytes(source, arena, nodes[first + 2 * member as usize]);
        self.stack.extend((0..members as u32).map(|member| {
            Node::new(
                Kind::Null,
                0,
                u64::from(prefix(key(member))),
                u64::from(member),
            )
        }));
        let packed = &mut self.stack[base..];
        packed.sort_unstable_by_key(|node| (node.a(), node.b()));
        let start = document.member_index.len();
        document
            .member_index
            .extend(packed.iter().map(|node| node.b() as u32));
        let mut run = 0;
        while run < packed.len() {
            let head = packed[run].a();
            let length = packed[run..]
                .iter()
                .take_while(|node| node.a() == head)
                .count();
            if length > 1 {
                document.member_index[start + run..start + run + length]
                    .sort_by(|&x, &y| key_order(key(x), key(y)));
            }
            run += length;
        }
        self.stack.truncate(base);
        let sorted = &document.member_index[start..];
        if sorted.windows(2).any(|pair| key(pair[0]) == key(pair[1])) {
            document.member_index.truncate(start);
            return;
        }
        document.indexed.push((first, start | SORTED));
    }
}

/// Marks a free 16-bit slot; member numbers stay below it (`index_members` checks the count).
pub(crate) const EMPTY_SLOT: u16 = u16::MAX;

/// The table slot a key's probe starts at, for a power-of-two table of `mask + 1` slots.
pub(crate) fn slot_of(bytes: &[u8], mask: usize) -> usize {
    (mix(probe(bytes)) >> 32) as usize & mask
}

/// Slot `slot` of a table packing two 16-bit slots per word, low half first.
pub(crate) fn read_slot(table: &[u32], slot: usize) -> u16 {
    (table[slot / 2] >> (16 * (slot & 1))) as u16
}

fn write_slot(table: &mut [u32], slot: usize, member: u16) {
    let shift = 16 * (slot & 1);
    let word = &mut table[slot / 2];
    *word = (*word & !(0xffff << shift)) | (u32::from(member) << shift);
}

impl<'a> DocumentBuilder<'a> {
    /// Copies `value` (a view of another Document) into this one and returns its unplaced node.
    /// Iterative, because a value is as deep as its input. Keys are pushed without the duplicate
    /// check: a built object already holds one member per key, and `close` indexes wide objects.
    pub(crate) fn copy(&mut self, value: AzaJson<'_>) -> Node {
        enum Walk<'v> {
            Items(AzaJsonItems<'v>),
            Members(AzaJsonMembers<'v>),
        }
        let mut frames: Vec<(Walk<'_>, Open)> = Vec::new();
        let mut next = Some(value);
        loop {
            if let Some(value) = next.take() {
                let node = match value {
                    AzaJson::Array(items) => {
                        frames.push((Walk::Items(items.iter()), self.open(Kind::Array, false)));
                        None
                    }
                    AzaJson::Object(object) => {
                        let open = self.open(Kind::Object, object.null_prototype());
                        frames.push((Walk::Members(object.members()), open));
                        None
                    }
                    leaf => Some(self.leaf(leaf)),
                };
                if let Some(node) = node {
                    match frames.last_mut() {
                        Some(_) => self.stack.push(node),
                        None => return node,
                    }
                }
            }
            let Some((walk, _)) = frames.last_mut() else {
                unreachable!("the root returns before its frames run out");
            };
            let child = match walk {
                Walk::Items(items) => items.next(),
                Walk::Members(members) => members.next().map(|(key, value)| {
                    let key = self.string(Kind::Key, key);
                    self.stack.push(key);
                    value
                }),
            };
            if child.is_some() {
                next = child;
                continue;
            }
            let (_, open) = frames
                .pop()
                .unwrap_or_else(|| unreachable!("checked above"));
            let node = self.close(open);
            if frames.is_empty() {
                return node;
            }
            self.stack.push(node);
        }
    }

    /// Copies the value `node` names in `source` (placed or not) into this Document and returns
    /// its unplaced node. Table entries are cloned at their source lifetime, so text borrowed from
    /// the input stays borrowed and only decoded text is copied: what a delivered match, snapshot
    /// or preview needs to outlive the builder it came from. Iterative: values are input-deep.
    pub(crate) fn copy_from(&mut self, source: &Document<'a>, node: Node) -> Node {
        #[cfg(debug_assertions)]
        self.check_owned();
        // (next member node, end, record) per open container being copied.
        let mut frames: Vec<(usize, usize, Open)> = Vec::new();
        let mut next = Some(node);
        loop {
            if let Some(node) = next.take() {
                let copied = match node.kind() {
                    Kind::Array | Kind::Object => {
                        let first = node.a() as usize;
                        let mut open = self.open(node.kind(), node.has(NULL_PROTOTYPE));
                        open.kept |= node.has(KEPT);
                        frames.push((first, first + node.b() as usize, open));
                        None
                    }
                    Kind::String | Kind::Key => {
                        Some(self.string(node.kind(), source.text_value(node)))
                    }
                    Kind::Number if node.has(DOUBLE) => Some(node),
                    Kind::Number if node.has(SPAN) => {
                        let at = self.document().numbers.len() as u64;
                        let text = &source.source[node.a() as usize..][..node.b() as usize];
                        self.owned
                            .numbers
                            .push(AzaJsonNumber::Exact(alloc::borrow::Cow::Owned(text.into())));
                        Some(Node::new(Kind::Number, 0, at, 0))
                    }
                    Kind::Number => {
                        let at = self.document().numbers.len() as u64;
                        self.owned
                            .numbers
                            .push(source.numbers[node.a() as usize].clone());
                        Some(Node::new(Kind::Number, 0, at, 0))
                    }
                    Kind::Null | Kind::False | Kind::True | Kind::Undefined => Some(node),
                };
                if let Some(copied) = copied {
                    if frames.is_empty() {
                        return copied;
                    }
                    self.stack.push(copied);
                }
            }
            let Some((cursor, end, _)) = frames.last_mut() else {
                unreachable!("the root returns before its frames run out");
            };
            if *cursor < *end {
                next = Some(source.nodes[*cursor]);
                *cursor += 1;
                continue;
            }
            let (_, _, open) = frames
                .pop()
                .unwrap_or_else(|| unreachable!("checked above"));
            let closed = self.close(open);
            if frames.is_empty() {
                return closed;
            }
            self.stack.push(closed);
        }
    }

    /// Moves `other` (a finished Document and its root node index) into this one and returns the
    /// root's unplaced node: tables move, and node indices shift by this Document's sizes, so no
    /// text is copied. Closed ranges stay contiguous because they move as one block.
    pub(crate) fn append(&mut self, mut other: Document<'a>, root: usize) -> Node {
        #[cfg(debug_assertions)]
        self.check_owned();
        // Spans stay valid only over the same source; any other copies its span text to the arena.
        let other_text = other.source;
        if !core::ptr::eq(other_text, self.document().source) && !other_text.is_empty() {
            let (source, arena, numbers) = (other_text, &mut other.arena, &mut other.numbers);
            for node in &mut other.nodes {
                *node = unspan(source, arena, numbers, *node);
            }
        }
        let (nodes, (text, wtf8), numbers) = (
            self.document().nodes.len(),
            self.document().arena.lengths(),
            self.document().numbers.len(),
        );
        let index = self.document().member_index.len();
        let shift = |node: Node| {
            let offset = match node.kind() {
                Kind::Array | Kind::Object => nodes,
                Kind::String | Kind::Key if node.has(SPAN) => return node,
                Kind::String | Kind::Key if node.has(LONE_SURROGATE) => wtf8,
                Kind::String | Kind::Key => text,
                Kind::Number if node.has(DOUBLE) || node.has(SPAN) => return node,
                Kind::Number => numbers,
                Kind::Null | Kind::False | Kind::True | Kind::Undefined => return node,
            };
            node.with_a(node.a() + offset as u64)
        };
        let document = &mut self.owned;
        document
            .nodes
            .extend(other.nodes.iter().map(|&node| shift(node)));
        document.arena.text.push_str(&other.arena.text);
        document.arena.wtf8.extend_from_slice(&other.arena.wtf8);
        document.numbers.extend(other.numbers);
        document.member_index.extend(other.member_index);
        document.indexed.extend(
            other
                .indexed
                .into_iter()
                .map(|(first, start)| (first + nodes, start + index)),
        );
        // The root moves into the parent's range when placed, so it leaves the block: its slot
        // stays as an unreferenced node rather than shifting every index after it.
        document.nodes[nodes + root]
    }

    pub(crate) fn finish(mut self, root: Node) -> (Document<'a>, usize) {
        debug_assert!(self.stack.is_empty(), "finish with open containers");
        let document = &mut self.owned;
        document.nodes.push(root);
        let at = document.nodes.len() - 1;
        (self.owned, at)
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn number<'a>(builder: &mut DocumentBuilder<'a>, open: &mut Open, n: u32) {
        let node = builder.leaf(AzaJson::Number(AzaJsonNumber::Double(f64::from(n))));
        builder.place(Some(open), node);
    }

    fn value(document: &Document<'_>, node: Node) -> f64 {
        if node.has(DOUBLE) {
            return node.double_value();
        }
        match document.numbers[node.a() as usize] {
            AzaJsonNumber::Double(n) => n,
            AzaJsonNumber::Exact(_) => f64::NAN,
        }
    }

    // `[1, [2, 3], 4]`: the inner array closes into one contiguous range before its parent, and
    // the parent's range lists the inner array as a single node.
    #[test]
    fn closing_moves_each_range_once() {
        let mut builder = DocumentBuilder::default();
        let mut outer = builder.open(Kind::Array, false);
        number(&mut builder, &mut outer, 1);
        let mut inner = builder.open(Kind::Array, false);
        number(&mut builder, &mut inner, 2);
        number(&mut builder, &mut inner, 3);
        let inner = builder.close(inner);
        builder.place(Some(&mut outer), inner);
        number(&mut builder, &mut outer, 4);
        let outer = builder.close(outer);
        let (document, root) = builder.finish(outer);
        let nodes = &document.nodes;
        let outer = nodes[root];
        assert_eq!((outer.kind(), outer.b()), (Kind::Array, 3));
        let members = &nodes[outer.a() as usize..][..3];
        assert_eq!(value(&document, members[0]), 1.0);
        assert_eq!(value(&document, members[2]), 4.0);
        let inner = members[1];
        assert_eq!((inner.kind(), inner.b()), (Kind::Array, 2));
        let items: Vec<f64> = nodes[inner.a() as usize..][..2]
            .iter()
            .map(|&n| value(&document, n))
            .collect();
        assert_eq!(items, [2.0, 3.0]);
    }

    // A repeated key keeps its first position and takes the last value, both below the index
    // threshold (scan) and above it (index).
    #[test]
    fn repeated_keys_replace_in_place_narrow_and_wide() {
        for width in [2, INDEXED + 4] {
            let mut builder = DocumentBuilder::default();
            let mut object = builder.open(Kind::Object, false);
            for n in 0..width {
                builder.push_key(
                    &mut object,
                    AzaJsonString::Text(alloc::format!("k{n}").into()),
                );
                number(&mut builder, &mut object, n as u32);
            }
            builder.push_key(&mut object, AzaJsonString::Text("k0".into()));
            number(&mut builder, &mut object, 99);
            let object = builder.close(object);
            let (document, root) = builder.finish(object);
            let object = document.nodes[root];
            assert_eq!(object.b() as usize, 2 * width);
            let first = document.nodes[object.a() as usize + 1];
            assert_eq!(value(&document, first), 99.0);
        }
    }

    // `{"k": null}`: an object's range holds key and value nodes in pairs, and the key's text sits
    // in the string table borrowed, never copied into the Document.
    #[test]
    fn object_members_are_key_value_pairs() {
        let mut builder = DocumentBuilder::default();
        let mut object = builder.open(Kind::Object, false);
        builder.push_key(&mut object, AzaJsonString::Text("k".into()));
        let null = builder.leaf(AzaJson::Null);
        builder.place(Some(&mut object), null);
        let object = builder.close(object);
        let (document, root) = builder.finish(object);
        let object = document.nodes[root];
        assert_eq!((object.kind(), object.b()), (Kind::Object, 2));
        let pair = &document.nodes[object.a() as usize..][..2];
        assert_eq!((pair[0].kind(), pair[1].kind()), (Kind::Key, Kind::Null));
        assert_eq!(document.text(pair[0]).text().as_deref(), Some("k"));
    }
}
