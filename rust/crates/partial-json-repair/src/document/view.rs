//! Read access to a Document: `AzaJson` views built straight from nodes, without a tree.
//!
//! A container view is the Document plus the index of the container's own node, so it is `Copy`,
//! costs nothing to hand out, and names one stored container uniquely (two empty containers can
//! share a first-member index, never a node index). Leaves are lent: a string or exact number
//! borrows the Document's table entry, which itself borrows the source when nothing was decoded.

use super::node::{DOUBLE, Kind, NULL_PROTOTYPE, Node, SPAN};
use super::store::Document;
use crate::{AzaJson, AzaJsonNumber, AzaJsonString};
use alloc::borrow::Cow;

impl<'d> Document<'d> {
    /// The value stored at node `at`.
    pub(crate) fn value(&'d self, at: usize) -> AzaJson<'d> {
        self.node_value(self.nodes[at])
    }

    /// An exact number lent as a span (`DocumentBuilder::exact_number`). Out of line and cold so
    /// the scalar match every view walk runs keeps its shape: inline, this arm cost view rows up
    /// to 4% that hold no exact number.
    #[cold]
    #[inline(never)]
    fn span_number(&'d self, node: Node) -> AzaJsonNumber<'d> {
        AzaJsonNumber::Exact(Cow::Borrowed(
            &self.source[node.a() as usize..][..node.b() as usize],
        ))
    }

    /// The value `node` names, placed or not: a leaf reads its table entry, a container its own
    /// slot.
    // Inlined on purpose: walks (`shape`, views) call it per node, and with the `select` copy in
    // the crate LLVM stopped inlining it (5.6% of `lines.ts ours-shape:ladder/65536` samples as
    // its own function).
    #[inline]
    pub(crate) fn node_value(&'d self, node: Node) -> AzaJson<'d> {
        match node.kind() {
            Kind::Null => AzaJson::Null,
            Kind::False => AzaJson::Bool(false),
            Kind::True => AzaJson::Bool(true),
            Kind::Undefined => AzaJson::Undefined,
            Kind::Number if node.has(DOUBLE) => {
                AzaJson::Number(AzaJsonNumber::Double(node.double_value()))
            }
            Kind::Number if node.has(SPAN) => AzaJson::Number(self.span_number(node)),
            Kind::Number => AzaJson::Number(match &self.numbers[node.a() as usize] {
                AzaJsonNumber::Double(n) => AzaJsonNumber::Double(*n),
                AzaJsonNumber::Exact(text) => AzaJsonNumber::Exact(Cow::Borrowed(text)),
            }),
            Kind::String | Kind::Key => AzaJson::String(self.text(node)),
            Kind::Array => AzaJson::Array(crate::value::AzaJsonArray(Items::Doc(Range::new(
                self, node,
            )))),
            Kind::Object => AzaJson::Object(crate::value::AzaJsonObject(Members::Doc(Range::new(
                self, node,
            )))),
        }
    }
}

/// A closed container: its Document and the index of its own slot (right after its members),
/// whose `a`/`b` are the first member node and the member node count (an object counts key and
/// value nodes, alternating).
#[derive(Clone, Copy)]
pub(crate) struct Range<'d> {
    pub(crate) document: &'d Document<'d>,
    pub(crate) node: usize,
}

impl<'d> Range<'d> {
    pub(crate) fn new(document: &'d Document<'d>, node: Node) -> Self {
        Self {
            document,
            node: (node.a() + node.b()) as usize,
        }
    }

    pub(crate) fn first(self) -> usize {
        self.document.nodes[self.node].a() as usize
    }

    /// Member nodes: items of an array, key and value nodes of an object.
    pub(crate) fn count(self) -> usize {
        self.document.nodes[self.node].b() as usize
    }

    pub(crate) fn null_prototype(self) -> bool {
        self.document.nodes[self.node].has(NULL_PROTOTYPE)
    }

    /// Whether this object may hold a key twice (`KEPT`).
    pub(crate) fn repeats_kept(self) -> bool {
        self.document.nodes[self.node].has(super::node::KEPT)
    }

    /// Whether this object names a key twice, read from its key nodes' bytes with no member
    /// handles: pairwise for a narrow object, one key-index claim per key for a wide one, so the
    /// test stays linear. A `KEPT` object without a repeat answers `false`.
    pub(crate) fn repeats(self) -> bool {
        if !self.repeats_kept() {
            return false;
        }
        let (document, first, members) = (self.document, self.first(), self.count() / 2);
        let key = |m: usize| document.text_bytes(document.nodes[first + 2 * m]);
        if members <= super::store::INDEXED {
            return (1..members).any(|m| (0..m).any(|earlier| key(earlier) == key(m)));
        }
        let mut index = super::key_index::KeyIndex::default();
        (0..members).any(|member| {
            let name = document.text(document.nodes[first + 2 * member]);
            index
                .claim(&name, member, &|m: usize| (m < members).then(|| key(m)))
                .is_some()
        })
    }

    pub(crate) fn key(self, at: usize) -> AzaJsonString<'d> {
        let node = self.document.nodes[at];
        debug_assert_eq!(node.kind(), Kind::Key);
        self.document.text(node)
    }

    /// The node index of the value of the member named `key`: a probe of the close-time table of
    /// a wide object (a binary search when crafted keys forced the sorted form), else a scan. The
    /// builder already kept one member per key.
    pub(crate) fn position(self, key: &AzaJsonString<'_>) -> Option<usize> {
        let (document, first, count) = (self.document, self.first(), self.count());
        if let Ok(at) = document
            .indexed
            .binary_search_by_key(&first, |&(first, _)| first)
        {
            let start = document.indexed[at].1;
            if start & super::store::SORTED == 0 {
                let slots = super::store::table_slots(count / 2);
                let table = &document.member_index[start..start + slots / 2];
                let mask = slots - 1;
                let bytes = key.bytes();
                let mut slot = super::store::slot_of(bytes, mask);
                // The build placed every key within `PROBE_LIMIT` slots of its start.
                for _ in 0..super::key_index::PROBE_LIMIT {
                    let held = super::store::read_slot(table, slot);
                    if held == super::store::EMPTY_SLOT {
                        return None;
                    }
                    let at = first + 2 * usize::from(held);
                    if self.key(at).bytes() == bytes {
                        return Some(at + 1);
                    }
                    slot = (slot + 1) & mask;
                }
                return None;
            }
            let start = start & !super::store::SORTED;
            let sorted = &document.member_index[start..start + count / 2];
            // `key_order`, as `sort_members` emits it.
            let found = sorted.binary_search_by(|&member| {
                super::key_index::key_order(
                    self.document
                        .text_bytes(self.document.nodes[first + 2 * member as usize]),
                    key.bytes(),
                )
            });
            return found.ok().map(|at| first + 2 * sorted[at] as usize + 1);
        }
        // From the end: an object read with `AzaJsonDuplicateKeys::Keep` holds every repeat and
        // answers the LAST one, as `JSON.parse` does. WTF-8 spells each code point one way, so byte
        // equality is key equality.
        let bytes = key.bytes();
        (first..first + count)
            .step_by(2)
            .rev()
            .find(|&at| self.key(at).bytes() == bytes)
            .map(|at| at + 1)
    }
}

/// Where an array's items live: our Document, or a yy document, whose routes deliver straight from
/// what they parsed (`rust/AGENTS.md`: public types never force a route through our store).
#[derive(Clone, Copy)]
pub(crate) enum Items<'d> {
    Doc(Range<'d>),
    /// A yy document's array at index `.1` (items follow it in preorder; `.2` counts them).
    Yy(&'d crate::yy::Doc, usize, usize, crate::stored::Reads),
}

/// Where one value of a document stands. Handing it on costs three words; it is decoded when read.
#[cfg(feature = "schema")]
#[derive(Clone, Copy)]
pub(crate) enum Place<'d> {
    Doc(&'d Document<'d>, usize),
    Yy(&'d crate::yy::Doc, usize, crate::stored::Reads),
}

#[cfg(feature = "schema")]
impl<'d> Place<'d> {
    #[inline]
    pub(crate) fn value(self) -> AzaJson<'d> {
        match self {
            Self::Doc(document, node) => document.value(node),
            Self::Yy(doc, at, reads) => yy_value(doc, at, reads),
        }
    }

    /// The name of the member whose key stands here.
    #[inline]
    pub(crate) fn key_bytes(self) -> &'d [u8] {
        match self {
            Self::Doc(document, node) => document.text_bytes(document.nodes[node]),
            Self::Yy(doc, at, _) => doc.bytes(at),
        }
    }

    pub(crate) fn key(self) -> AzaJsonString<'d> {
        match self {
            Self::Doc(document, node) => document.text(document.nodes[node]),
            Self::Yy(doc, at, _) => yy_key(doc, at),
        }
    }

    /// Where the item after the one here stands.
    #[inline]
    pub(crate) fn next_item(self) -> Self {
        match self {
            Self::Doc(document, node) => Self::Doc(document, node + 1),
            Self::Yy(doc, at, reads) => Self::Yy(doc, doc.next(at), reads),
        }
    }

    /// Where the key after the one here stands.
    #[inline]
    pub(crate) fn next_key(self) -> Self {
        match self {
            Self::Doc(document, node) => Self::Doc(document, node + 2),
            Self::Yy(doc, at, reads) => Self::Yy(doc, doc.next(at + 1), reads),
        }
    }

    /// The value of the member whose key stands here.
    #[inline]
    pub(crate) fn behind_key(self) -> Self {
        match self {
            Self::Doc(document, node) => Self::Doc(document, node + 1),
            Self::Yy(doc, at, reads) => Self::Yy(doc, at + 1, reads),
        }
    }
}

/// Where an object's members live (see [`Items`]).
#[derive(Clone, Copy)]
pub(crate) enum Members<'d> {
    Doc(Range<'d>),
    /// A yy document's object at index `.1` (key then value per member; `.2` counts members).
    Yy(&'d crate::yy::Doc, usize, usize, crate::stored::Reads),
}

impl<'d> Items<'d> {
    pub(crate) fn len(self) -> usize {
        match self {
            Self::Doc(range) => range.count(),
            Self::Yy(_, _, len, _) => len,
        }
    }

    /// Item `at`, which the caller keeps below `len`.
    pub(crate) fn get(self, at: usize) -> AzaJson<'d> {
        match self {
            Self::Doc(range) => range.document.value(range.first() + at),
            // A walk from the first item, as yyjson's own `arr_get`; iterators step by cursor.
            Self::Yy(doc, node, _, reads) => {
                let mut child = node + 1;
                for _ in 0..at {
                    child = doc.next(child);
                }
                yy_value(doc, child, reads)
            }
        }
    }

    /// Where an iterator's cursor starts: the first item's node for a yy array, else unused.
    #[inline]
    pub(crate) fn cursor(self) -> usize {
        match self {
            Self::Yy(_, node, _, _) => node + 1,
            _ => 0,
        }
    }

    /// Item `at`, where `cursor` (from [`Self::cursor`], advanced by each call) is its node in a
    /// yy array: one step per item, never a walk from the first.
    #[inline]
    pub(crate) fn step(self, cursor: &mut usize, at: usize) -> AzaJson<'d> {
        // Only a yy container (a `std` build) steps by cursor.
        match self {
            Self::Yy(doc, _, _, reads) => {
                let node = *cursor;
                *cursor = doc.next(node);
                yy_value(doc, node, reads)
            }
            _ => self.get(at),
        }
    }

    /// Where the first item stands, if there is one.
    #[cfg(feature = "schema")]
    #[inline]
    pub(crate) fn first_place(self) -> Place<'d> {
        match self {
            Self::Doc(range) => Place::Doc(range.document, range.first()),
            Self::Yy(doc, node, _, reads) => Place::Yy(doc, node + 1, reads),
        }
    }

    /// The cursor of each of the `left` items from `cursor` on, for a walk from the end: values of a
    /// yy document only lead forward. None: a Document finds any item at once.
    #[cold]
    pub(crate) fn cursors(self, mut cursor: usize, left: usize) -> alloc::vec::Vec<usize> {
        let Self::Yy(doc, ..) = self else {
            return alloc::vec::Vec::new();
        };
        let mut cursors = alloc::vec::Vec::with_capacity(left);
        for _ in 0..left {
            cursors.push(cursor);
            cursor = doc.next(cursor);
        }
        cursors
    }

    /// Names this container uniquely among the values of its tree.
    pub(crate) fn identity(self) -> usize {
        match self {
            Self::Doc(range) => range.node,
            Self::Yy(doc, node, _, _) => doc.text_addr() + node,
        }
    }
}

impl<'d> Members<'d> {
    pub(crate) fn len(self) -> usize {
        match self {
            Self::Doc(range) => range.count() / 2,
            Self::Yy(_, _, len, _) => len,
        }
    }

    /// Member `at` in source order, which the caller keeps below `len`.
    pub(crate) fn member(self, at: usize) -> (AzaJsonString<'d>, AzaJson<'d>) {
        match self {
            Self::Doc(range) => {
                let node = range.first() + 2 * at;
                (range.key(node), range.document.value(node + 1))
            }
            Self::Yy(doc, node, _, reads) => {
                let mut key = node + 1;
                for _ in 0..at {
                    key = doc.next(key + 1);
                }
                (yy_key(doc, key), yy_value(doc, key + 1, reads))
            }
        }
    }

    /// See [`Items::cursor`].
    #[inline]
    pub(crate) fn cursor(self) -> usize {
        match self {
            Self::Yy(_, node, _, _) => node + 1,
            _ => 0,
        }
    }

    /// See [`Items::step`].
    #[inline]
    pub(crate) fn step(self, cursor: &mut usize, at: usize) -> (AzaJsonString<'d>, AzaJson<'d>) {
        // Only a yy container (a `std` build) steps by cursor.
        match self {
            Self::Yy(doc, _, _, reads) => {
                let key = *cursor;
                *cursor = doc.next(key + 1);
                (yy_key(doc, key), yy_value(doc, key + 1, reads))
            }
            _ => self.member(at),
        }
    }

    /// Where the first key stands, if there is one.
    #[cfg(feature = "schema")]
    #[inline]
    pub(crate) fn first_place(self) -> Place<'d> {
        match self {
            Self::Doc(range) => Place::Doc(range.document, range.first()),
            Self::Yy(doc, node, _, reads) => Place::Yy(doc, node + 1, reads),
        }
    }

    /// See [`Items::cursors`].
    #[cold]
    pub(crate) fn cursors(self, mut cursor: usize, left: usize) -> alloc::vec::Vec<usize> {
        let Self::Yy(doc, ..) = self else {
            return alloc::vec::Vec::new();
        };
        let mut cursors = alloc::vec::Vec::with_capacity(left);
        for _ in 0..left {
            cursors.push(cursor);
            cursor = doc.next(cursor + 1);
        }
        cursors
    }

    /// Where the value of the member named `key` stands; see [`Self::get`].
    #[cfg(feature = "schema")]
    pub(crate) fn find(self, key: &AzaJsonString<'_>) -> Option<Place<'d>> {
        match self {
            Self::Doc(range) => {
                let at = range.position(key)?;
                Some(Place::Doc(range.document, at))
            }
            Self::Yy(doc, node, len, reads) => {
                yy_position(doc, node, len, key).map(|at| Place::Yy(doc, at, reads))
            }
        }
    }

    /// The value of the member named `key`; the last repeat, as Keep reads it.
    pub(crate) fn get(self, key: &AzaJsonString<'_>) -> Option<AzaJson<'d>> {
        match self {
            Self::Doc(range) => range.position(key).map(|at| range.document.value(at)),
            Self::Yy(doc, node, len, reads) => {
                yy_position(doc, node, len, key).map(|at| yy_value(doc, at, reads))
            }
        }
    }

    /// Whether this object names a key twice (`Range::repeats` on our store).
    pub(crate) fn repeats(self) -> bool {
        match self {
            Self::Doc(range) => range.repeats(),
            Self::Yy(doc, node, len, _) => {
                let mut keys = alloc::vec::Vec::with_capacity(len);
                let mut at = node + 1;
                for _ in 0..len {
                    keys.push(doc.bytes(at));
                    at = doc.next(at + 1);
                }
                keys.sort_unstable();
                keys.windows(2).any(|w| w[0] == w[1])
            }
        }
    }

    pub(crate) fn null_prototype(self) -> bool {
        match self {
            Self::Doc(range) => range.null_prototype(),
            Self::Yy(_, _, _, reads) => reads.null_prototype,
        }
    }

    /// Names this container uniquely among the values of its tree.
    pub(crate) fn identity(self) -> usize {
        match self {
            Self::Doc(range) => range.node,
            Self::Yy(doc, node, _, _) => doc.text_addr() + node,
        }
    }
}

/// Where the value of the last member named `key` stands, in the object at `node` of `len` members.
#[inline]
fn yy_position(
    doc: &crate::yy::Doc,
    node: usize,
    len: usize,
    key: &AzaJsonString<'_>,
) -> Option<usize> {
    let bytes = key.bytes();
    let mut at = node + 1;
    let mut found = None;
    for _ in 0..len {
        if doc.bytes(at) == bytes {
            found = Some(at + 1);
        }
        at = doc.next(at + 1);
    }
    found
}

/// A yy object key: always a string value.
fn yy_key(doc: &crate::yy::Doc, at: usize) -> AzaJsonString<'_> {
    yy_string(doc, at)
}

pub(crate) fn yy_string(doc: &crate::yy::Doc, at: usize) -> AzaJsonString<'_> {
    match doc.text(at) {
        Some(text) => AzaJsonString::Text(Cow::Borrowed(text)),
        None => AzaJsonString::Wtf8(Cow::Borrowed(doc.bytes(at))),
    }
}

/// The value at `at` of a yy document, read in place. A number is its
/// token under `exact_numbers`, else our default answer, decided here on read: a double, except a
/// spelling a double would hold as a different value, which keeps its digits.
#[inline]
pub(crate) fn yy_value(
    doc: &crate::yy::Doc,
    at: usize,
    reads: crate::stored::Reads,
) -> AzaJson<'_> {
    use crate::yy::Kind;
    match doc.kind(at) {
        Kind::Array => AzaJson::Array(crate::value::AzaJsonArray(Items::Yy(
            doc,
            at,
            doc.len(at),
            reads,
        ))),
        Kind::Object => AzaJson::Object(crate::value::AzaJsonObject(Members::Yy(
            doc,
            at,
            doc.len(at),
            reads,
        ))),
        Kind::Str => AzaJson::String(yy_string(doc, at)),
        // A number read once, where its text stands (`yy::InPlace`).
        Kind::Float => AzaJson::Number(AzaJsonNumber::Double(f64::from_bits(doc.number_bits(at)))),
        _ => yy_scalar(doc, at, reads),
    }
}

/// [`yy_value`] for a caller who is handed one value after the other: many are numbers, so these are
/// read at once.
#[inline(always)]
pub(crate) fn yy_each(doc: &crate::yy::Doc, at: usize, reads: crate::stored::Reads) -> AzaJson<'_> {
    if doc.kind(at) == crate::yy::Kind::Number && !reads.exact {
        return AzaJson::Number(doc.number_value(at));
    }
    yy_value(doc, at, reads)
}

/// [`yy_value`] of what is neither string nor container, out of line: a caller who walks those needs
/// none of it at hand.
fn yy_scalar(doc: &crate::yy::Doc, at: usize, reads: crate::stored::Reads) -> AzaJson<'_> {
    use crate::yy::Kind;
    match doc.kind(at) {
        Kind::Null => AzaJson::Null,
        Kind::False => AzaJson::Bool(false),
        Kind::True => AzaJson::Bool(true),
        Kind::Number => AzaJson::Number(if reads.exact {
            AzaJsonNumber::Exact(Cow::Borrowed(doc.number(at)))
        } else {
            doc.number_value(at)
        }),
        Kind::NonJson => doc.non_json(at).number().map_or(AzaJson::Undefined, |n| {
            AzaJson::Number(AzaJsonNumber::Double(n))
        }),
        // Converted documents are handed back as `Converted::Document`, never viewed.
        Kind::Uint | Kind::Int => {
            unreachable!("a converted yy document is never viewed")
        }
        Kind::Str | Kind::Array | Kind::Object | Kind::Float => {
            unreachable!("read by `yy_value`")
        }
    }
}

#[cfg(test)]
mod tests {
    use super::super::store::{DocumentBuilder, INDEXED};
    use super::*;
    use alloc::vec::Vec;

    fn text(value: &str) -> AzaJsonString<'static> {
        AzaJsonString::Text(alloc::string::String::from(value).into())
    }

    // `{"a": [1, true], "b": "x"}` read back through the view: member order, nested items and a
    // lookup by key all come from ranges, with no collection built per container.
    #[test]
    fn reads_members_items_and_lookups_from_ranges() {
        let mut builder = DocumentBuilder::default();
        let mut object = builder.open(Kind::Object, false);
        builder.push_key(&mut object, text("a"));
        let mut items = builder.open(Kind::Array, false);
        let one = builder.leaf(AzaJson::Number(AzaJsonNumber::Double(1.0)));
        builder.place(Some(&mut items), one);
        let yes = builder.leaf(AzaJson::Bool(true));
        builder.place(Some(&mut items), yes);
        let items = builder.close(items);
        builder.place(Some(&mut object), items);
        builder.push_key(&mut object, text("b"));
        let x = builder.leaf(AzaJson::String(text("x")));
        builder.place(Some(&mut object), x);
        let root = builder.close(object);
        let (document, root) = builder.finish(root);
        let AzaJson::Object(object) = document.value(root) else {
            panic!("an object")
        };
        let keys: Vec<_> = object
            .members()
            .map(|(key, _)| key.text().map(alloc::borrow::Cow::into_owned))
            .collect();
        assert_eq!(keys, [Some("a".into()), Some("b".into())]);
        let Some(AzaJson::Array(items)) = object.get("a") else {
            panic!("member a is an array")
        };
        let items: Vec<_> = items.iter().collect();
        assert!(matches!(
            items[..],
            [
                AzaJson::Number(AzaJsonNumber::Double(1.0)),
                AzaJson::Bool(true)
            ]
        ));
        assert!(
            matches!(object.get("b"), Some(AzaJson::String(s)) if s.text().as_deref() == Some("x"))
        );
        assert!(object.get("c").is_none());
    }

    // A wide object goes through the sorted index; every key, the first and last in sort order
    // included, finds its own value, and an absent key between two present ones finds nothing.
    #[test]
    fn wide_objects_look_up_through_the_index() {
        let mut builder = DocumentBuilder::default();
        let mut object = builder.open(Kind::Object, false);
        let members = INDEXED as u32 + 4;
        for n in (0..members).rev() {
            builder.push_key(&mut object, text(&alloc::format!("k{n:02}")));
            let value = builder.leaf(AzaJson::Number(AzaJsonNumber::Double(f64::from(n))));
            builder.place(Some(&mut object), value);
        }
        let root = builder.close(object);
        let (document, root) = builder.finish(root);
        assert_eq!(document.indexed.len(), 1);
        let AzaJson::Object(object) = document.value(root) else {
            panic!("an object")
        };
        for n in 0..members {
            let found = object.get(alloc::format!("k{n:02}").as_str());
            assert!(
                matches!(found, Some(AzaJson::Number(AzaJsonNumber::Double(v))) if v == f64::from(n))
            );
        }
        assert!(object.get("k05x").is_none());
    }

    // Keys sharing their first and last eight bytes and length share a probe, so they collide in
    // the table; past `PROBE_LIMIT` the object must take the sorted form and still find every key.
    #[test]
    fn colliding_wide_keys_fall_back_to_the_sorted_form() {
        let colliding = |n: usize| text(&alloc::format!("aaaaaaaa{n:04}zzzzzzzz"));
        let plain = |n: usize| text(&alloc::format!("k{n}"));
        for (key, members) in [(&colliding as &dyn Fn(usize) -> _, 40), (&plain, 40)] {
            let mut builder = DocumentBuilder::default();
            let mut object = builder.open(Kind::Object, false);
            for n in 0..members {
                builder.push_key(&mut object, key(n));
                let value = builder.leaf(AzaJson::Number(AzaJsonNumber::Double(n as f64)));
                builder.place(Some(&mut object), value);
            }
            let root = builder.close(object);
            let (document, root) = builder.finish(root);
            let AzaJson::Object(object) = document.value(root) else {
                panic!("an object")
            };
            for n in 0..members {
                let found = object.get(key(n));
                assert!(
                    matches!(found, Some(AzaJson::Number(AzaJsonNumber::Double(v))) if v == n as f64)
                );
            }
            assert!(object.get(key(members)).is_none());
        }
    }
}
