//! Shape summaries: what unknown JSON holds (paths, types, counts, lengths).
//!
//! Job: an agent or a program meets JSON it has never seen and must know its shape before writing a
//! selector or a type; today that is `jq keys`, `type` and `length`, run again per level, over a
//! value built whole. Here each value `parse_many` delivers folds into a trie keyed by path and is
//! released, array elements folded into one `items` path, every value of the input into one
//! summary (a JSONL file reads as one record shape). Memory follows the distinct paths plus one
//! root's value.
//!
//! Why an arena (`Vec` of nodes indexed by `u32`) and not a tree of boxes: a boxed tree drops
//! recursively, so a summary of input nested 100 000 deep would overflow the native stack on drop,
//! which aborts the process (`rust/AGENTS.md`: no walk recurses over input depth). The arena drops
//! flat, and a cursor into it is one `u32`.
//!
//! Children are found through a `BTreeMap` keyed by the key's WTF-8 bytes: ordered, so keys an
//! attacker chose cannot make inserts linear, and borrowed for lookup, so a member costs no copy
//! unless its path is new. Lone surrogates stay exact.

use alloc::boxed::Box;
use alloc::collections::BTreeMap;
use alloc::vec::Vec;
use core::num::NonZeroUsize;

use crate::report::AzaJsonCounts;
use crate::value::{AzaJson, AzaJsonString};

/// The JSON types a summary counts, in the order `types()` reports them.
#[derive(Clone, Copy, Debug, PartialEq, Eq, PartialOrd, Ord, Hash)]
pub enum AzaJsonShapeType {
    /// An object, open-ended or closed.
    Object,
    /// An array.
    Array,
    /// A string, its length in `string_length`.
    String,
    /// A number, exact or double.
    Number,
    /// `true` or `false`.
    Boolean,
    /// `null`.
    Null,
    /// A recovered JavaScript `undefined`: the value holds it, so the summary says so.
    Undefined,
}

impl AzaJsonShapeType {
    const ALL: [Self; 7] = [
        Self::Object,
        Self::Array,
        Self::String,
        Self::Number,
        Self::Boolean,
        Self::Null,
        Self::Undefined,
    ];
}

/// The smallest and largest of a length over every value at one path.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct AzaJsonLengthRange {
    /// The shortest.
    pub min: usize,
    /// The longest.
    pub max: usize,
}

impl AzaJsonLengthRange {
    fn widen(range: &mut Option<Self>, length: usize) {
        *range = Some(match *range {
            None => Self {
                min: length,
                max: length,
            },
            Some(Self { min, max }) => Self {
                min: min.min(length),
                max: max.max(length),
            },
        });
    }
}

#[derive(Clone, Debug, Default, PartialEq, Eq)]
struct Node {
    count: usize,
    types: [usize; AzaJsonShapeType::ALL.len()],
    strings: Option<AzaJsonLengthRange>,
    arrays: Option<AzaJsonLengthRange>,
    keys: BTreeMap<Box<[u8]>, u32>,
    items: Option<u32>,
}

/// What one shape pass found over every value in the input.
#[derive(Clone, Debug, PartialEq)]
pub struct AzaJsonShape {
    nodes: Vec<Node>,
    max_paths: usize,
    pub(crate) omitted: usize,
    complete: bool,
    damage: Option<AzaJsonShapeDamage>,
}

/// How much recovery the summarised values needed: present when the parser collects diagnostics,
/// so a caller can tell a summary of clean input from one of repaired input without a second pass.
#[derive(Clone, Copy, Debug, PartialEq)]
pub struct AzaJsonShapeDamage {
    /// Repairs and refusals over every summarised value.
    pub counts: AzaJsonCounts,
    /// The lowest confidence of any summarised value. The minimum, not the product: a product decays
    /// with the number of records, so a long clean-but-for-one file would read as garbled, while the
    /// worst record is the one a caller retries or inspects.
    pub confidence: f64,
}

impl AzaJsonShapeDamage {
    pub(crate) fn add(this: &mut Option<Self>, counts: AzaJsonCounts, confidence: f64) {
        let sum = this.get_or_insert(Self {
            counts: AzaJsonCounts::default(),
            confidence: 1.0,
        });
        sum.counts.repairs += counts.repairs;
        sum.counts.errors += counts.errors;
        sum.confidence = sum.confidence.min(confidence);
    }
}

/// Distinct paths a summary keeps unless the caller says otherwise: about a screen, so an agent
/// reading it gets a bounded answer. The bound is the caller's output size, never a guard: the
/// pass reads the whole input whatever it is.
pub(crate) const DEFAULT_MAX_PATHS: usize = 256;

/// A label a builder hands the trie: the member's key bytes, or any array element.
pub(crate) enum ShapeLabel<'k> {
    Key(&'k [u8]),
    Item,
}

impl AzaJsonShape {
    /// An empty summary for values added one at a time ([`Self::add`]). `max_paths` bounds the
    /// distinct paths kept (default 256, about a screen); a value past it counts in `omitted`.
    #[must_use]
    pub fn new(max_paths: Option<NonZeroUsize>) -> Self {
        Self {
            nodes: alloc::vec![Node::default()],
            max_paths: max_paths.map_or(DEFAULT_MAX_PATHS, NonZeroUsize::get),
            omitted: 0,
            complete: true,
            damage: None,
        }
    }

    /// The root, which every value of the input folds into.
    pub(crate) const ROOT: u32 = 0;

    /// The trie node for child `label` of `parent`, made within the bound; `None` when a new path
    /// would pass it. The caller counts what it left out: one value for a pass, a subtree's whole
    /// count for a merge.
    pub(crate) fn child(&mut self, parent: u32, label: ShapeLabel<'_>) -> Option<u32> {
        let parent = parent as usize;
        let known = match label {
            ShapeLabel::Item => self.nodes[parent].items,
            ShapeLabel::Key(key) => self.nodes[parent].keys.get(key).copied(),
        };
        if known.is_some() {
            return known;
        }
        // A trie past `u32::MAX` nodes holds more paths than any screen or memory serves; such a
        // path is left out like one past the caller's bound.
        let made = u32::try_from(self.nodes.len())
            .ok()
            .filter(|_| self.nodes.len() < self.max_paths)?;
        self.nodes.push(Node::default());
        match label {
            ShapeLabel::Item => self.nodes[parent].items = Some(made),
            ShapeLabel::Key(key) => {
                self.nodes[parent].keys.insert(key.into(), made);
            }
        }
        Some(made)
    }

    pub(crate) fn note(&mut self, at: u32, kind: AzaJsonShapeType) {
        let node = &mut self.nodes[at as usize];
        node.count += 1;
        node.types[kind as usize] += 1;
    }

    /// Folds one delivered value. A value whose path would pass the bound is counted once in
    /// `omitted` with everything inside it, and its subtree is not walked. An explicit stack,
    /// never recursion, so a deep value cannot overflow the native stack.
    pub(crate) fn fold(&mut self, value: AzaJson<'_>) {
        let mut work = alloc::vec![(Self::ROOT, value)];
        while let Some((at, value)) = work.pop() {
            let kind = match value {
                AzaJson::String(text) => {
                    AzaJsonLengthRange::widen(
                        &mut self.nodes[at as usize].strings,
                        text.bytes().len(),
                    );
                    AzaJsonShapeType::String
                }
                AzaJson::Number(_) => AzaJsonShapeType::Number,
                AzaJson::Bool(_) => AzaJsonShapeType::Boolean,
                AzaJson::Null => AzaJsonShapeType::Null,
                AzaJson::Undefined => AzaJsonShapeType::Undefined,
                AzaJson::Array(items) => {
                    AzaJsonLengthRange::widen(&mut self.nodes[at as usize].arrays, items.len());
                    for item in items.iter() {
                        match self.child(at, ShapeLabel::Item) {
                            Some(child) => work.push((child, item)),
                            None => self.omitted += 1,
                        }
                    }
                    AzaJsonShapeType::Array
                }
                AzaJson::Object(members) => {
                    for (key, item) in members.members() {
                        match self.child(at, ShapeLabel::Key(key.bytes())) {
                            Some(child) => work.push((child, item)),
                            None => self.omitted += 1,
                        }
                    }
                    AzaJsonShapeType::Object
                }
            };
            self.note(at, kind);
        }
    }

    /// [`Self::fold`] over a yy document's own values: no number is converted and no view built. It
    /// visits them in [`Self::fold`]'s order, so both build the same arena.
    pub(crate) fn fold_document(&mut self, doc: &crate::yy::Doc, root: usize) {
        use crate::yy::Kind;
        #[cfg(test)]
        crate::parse::SHAPED_READS.with(|count| count.set(count.get() + 1));
        let mut work = alloc::vec![(Self::ROOT, root)];
        while let Some((node, at)) = work.pop() {
            let kind = match doc.kind(at) {
                Kind::Str => {
                    AzaJsonLengthRange::widen(
                        &mut self.nodes[node as usize].strings,
                        doc.bytes(at).len(),
                    );
                    AzaJsonShapeType::String
                }
                Kind::Number | Kind::Uint | Kind::Int | Kind::Float | Kind::Double | Kind::Kept => {
                    AzaJsonShapeType::Number
                }
                Kind::NonJson if doc.non_json(at).number().is_some() => AzaJsonShapeType::Number,
                Kind::NonJson => AzaJsonShapeType::Undefined,
                Kind::False | Kind::True => AzaJsonShapeType::Boolean,
                Kind::Null => AzaJsonShapeType::Null,
                Kind::Array => {
                    let len = doc.len(at);
                    AzaJsonLengthRange::widen(&mut self.nodes[node as usize].arrays, len);
                    let mut item = at + 1;
                    for _ in 0..len {
                        match self.child(node, ShapeLabel::Item) {
                            Some(child) => work.push((child, item)),
                            None => self.omitted += 1,
                        }
                        item = doc.next(item);
                    }
                    AzaJsonShapeType::Array
                }
                Kind::Object => {
                    let mut key = at + 1;
                    for _ in 0..doc.len(at) {
                        match self.child(node, ShapeLabel::Key(doc.bytes(key))) {
                            Some(child) => work.push((child, key + 1)),
                            None => self.omitted += 1,
                        }
                        key = doc.next(key + 1);
                    }
                    AzaJsonShapeType::Object
                }
            };
            self.note(node, kind);
        }
    }

    /// Folds `other` into this summary, as one pass over both inputs would have: counts, types and
    /// ranges add up, new paths join within this summary's bound and a subtree left out counts in
    /// `omitted` with its whole count. Job: summaries of shards, files or pieces read apart. Walks
    /// with an explicit stack, never recursion.
    pub fn merge(&mut self, other: &Self) {
        self.omitted += other.omitted;
        self.complete &= other.complete;
        if let Some(damage) = other.damage {
            AzaJsonShapeDamage::add(&mut self.damage, damage.counts, damage.confidence);
        }
        let mut work = alloc::vec![(Self::ROOT, Self::ROOT)];
        while let Some((from, into)) = work.pop() {
            let source = &other.nodes[from as usize];
            let target = &mut self.nodes[into as usize];
            target.count += source.count;
            for (sum, add) in target.types.iter_mut().zip(source.types) {
                *sum += add;
            }
            for (range, add) in [
                (&mut target.strings, source.strings),
                (&mut target.arrays, source.arrays),
            ] {
                if let Some(add) = add {
                    AzaJsonLengthRange::widen(range, add.min);
                    AzaJsonLengthRange::widen(range, add.max);
                }
            }
            let children = source
                .items
                .map(|at| (ShapeLabel::Item, at))
                .into_iter()
                .chain(
                    source
                        .keys
                        .iter()
                        .map(|(key, &at)| (ShapeLabel::Key(key), at)),
                );
            for (label, at) in children {
                match self.child(into, label) {
                    Some(made) => work.push((at, made)),
                    None => self.omitted += other.nodes[at as usize].count,
                }
            }
        }
    }

    /// What was seen as a JSON Schema: `type` lists every type met at a path, `required` the keys
    /// present in every object there. No length or count constraints: a sample's lengths are no
    /// rule and would refuse the next record. Job: hand found data's shape to a validator, a code
    /// generator or a model's structured output. Written with an explicit stack, never recursion.
    #[must_use]
    pub fn to_json_schema(&self) -> alloc::string::String {
        enum Emit<'s> {
            Node(u32),
            Text(&'static str),
            Key(&'s [u8]),
        }
        // JSON Schema has no `undefined`: it has no name here, so the zip below leaves it out of
        // `type`, and `required` discounts it (the member vanishes when serialised).
        const NAMES: [&str; 6] = ["object", "array", "string", "number", "boolean", "null"];
        let key_units = |key: &[u8]| {
            crate::value::AzaJsonString::Wtf8(key.into())
                .code_units()
                .collect::<Vec<u16>>()
        };
        let mut out = alloc::string::String::new();
        let mut work = alloc::vec![Emit::Node(Self::ROOT)];
        while let Some(emit) = work.pop() {
            let at = match emit {
                Emit::Text(text) => {
                    out.push_str(text);
                    continue;
                }
                Emit::Key(key) => {
                    crate::canonical::write_units(key_units(key), &mut out);
                    out.push(':');
                    continue;
                }
                Emit::Node(at) => at,
            };
            let node = &self.nodes[at as usize];
            let mut fields = 0;
            out.push('{');
            let seen: Vec<&str> = NAMES
                .iter()
                .zip(node.types)
                .filter(|&(_, n)| n > 0)
                .map(|(name, _)| *name)
                .collect();
            if !seen.is_empty() {
                fields += 1;
                out.push_str("\"type\":");
                if let [one] = seen[..] {
                    crate::canonical::write_str(one, &mut out);
                } else {
                    out.push('[');
                    for (i, name) in seen.iter().enumerate() {
                        if i > 0 {
                            out.push(',');
                        }
                        crate::canonical::write_str(name, &mut out);
                    }
                    out.push(']');
                }
            }
            let objects = node.types[AzaJsonShapeType::Object as usize];
            let required: Vec<&[u8]> = node
                .keys
                .iter()
                .filter(|&(_, &c)| {
                    let child = &self.nodes[c as usize];
                    child.count - child.types[AzaJsonShapeType::Undefined as usize] >= objects
                })
                .map(|(key, _)| &key[..])
                .collect();
            if !required.is_empty() {
                out.push_str(if fields > 0 {
                    ",\"required\":["
                } else {
                    "\"required\":["
                });
                fields += 1;
                for (i, key) in required.iter().enumerate() {
                    if i > 0 {
                        out.push(',');
                    }
                    crate::canonical::write_units(key_units(key), &mut out);
                }
                out.push(']');
            }
            // Children are written after this node's own fields, so they wait on the stack in
            // reverse: the closing brace first, then items, then properties.
            let mut tail = Vec::new();
            if !node.keys.is_empty() {
                tail.push(Emit::Text(if fields > 0 {
                    ",\"properties\":{"
                } else {
                    "\"properties\":{"
                }));
                fields += 1;
                for (i, (key, &child)) in node.keys.iter().enumerate() {
                    if i > 0 {
                        tail.push(Emit::Text(","));
                    }
                    tail.push(Emit::Key(key));
                    tail.push(Emit::Node(child));
                }
                tail.push(Emit::Text("}"));
            }
            if let Some(items) = node.items {
                tail.push(Emit::Text(if fields > 0 {
                    ",\"items\":"
                } else {
                    "\"items\":"
                }));
                tail.push(Emit::Node(items));
            }
            tail.push(Emit::Text("}"));
            work.extend(tail.into_iter().rev());
        }
        out
    }

    pub(crate) fn mark_incomplete(&mut self) {
        self.complete = false;
    }

    pub(crate) fn add_damage(&mut self, counts: AzaJsonCounts, confidence: f64) {
        AzaJsonShapeDamage::add(&mut self.damage, counts, confidence);
    }

    /// The summary's root: the shape every value of the input folded into.
    #[must_use]
    pub fn root(&self) -> AzaJsonShapeNode<'_> {
        AzaJsonShapeNode { shape: self, at: 0 }
    }

    /// How many values the pass read: the root's count, since every value folds into the root
    /// once. Input without JSON, or a refusal that read no value, adds none.
    #[must_use]
    pub fn values(&self) -> usize {
        self.root().count()
    }

    /// Values not summarised because their path would have passed `max_paths`, each counted once
    /// with everything inside it. Nothing is refused; the pass still reads the whole input.
    #[must_use]
    pub const fn omitted(&self) -> usize {
        self.omitted
    }

    /// Every value ended in the input; `false` when one was cut or recovery stopped.
    #[must_use]
    pub const fn is_complete(&self) -> bool {
        self.complete
    }

    /// The recovery the summarised values needed; `None` unless the parser collects diagnostics.
    /// A merge adds counts and keeps the lowest confidence of the summaries that carry one.
    #[must_use]
    pub const fn damage(&self) -> Option<AzaJsonShapeDamage> {
        self.damage
    }
}

/// One path of a summary, read in place: no copy of the trie, so a caller walks it as deep as it
/// likes without allocating.
#[derive(Clone, Copy, Debug)]
pub struct AzaJsonShapeNode<'s> {
    shape: &'s AzaJsonShape,
    at: u32,
}

impl<'s> AzaJsonShapeNode<'s> {
    fn node(&self) -> &'s Node {
        &self.shape.nodes[self.at as usize]
    }

    /// How many values occurred at this path.
    #[must_use]
    pub fn count(&self) -> usize {
        self.node().count
    }

    /// How many of them had each type, types never seen left out.
    pub fn types(&self) -> impl Iterator<Item = (AzaJsonShapeType, usize)> + 's {
        let types = self.node().types;
        AzaJsonShapeType::ALL
            .into_iter()
            .zip(types)
            .filter(|&(_, count)| count > 0)
    }

    /// String lengths in BYTES (UTF-8, or WTF-8 for a lone surrogate) over every string here.
    ///
    /// Bytes, not the TypeScript package's UTF-16 units: the length is already stored, while
    /// counting UTF-16 units walked every string byte on every summary (`rust/AGENTS.md`:
    /// TypeScript never constrains Rust's units). Equal to UTF-16 units on ASCII text.
    #[must_use]
    pub fn string_length(&self) -> Option<AzaJsonLengthRange> {
        self.node().strings
    }

    /// Item counts over every array here.
    #[must_use]
    pub fn array_length(&self) -> Option<AzaJsonLengthRange> {
        self.node().arrays
    }

    /// The member path `key` under this one, if any object here held it.
    #[must_use]
    pub fn key(&self, key: &str) -> Option<Self> {
        let at = *self.node().keys.get(key.as_bytes())?;
        Some(Self {
            shape: self.shape,
            at,
        })
    }

    /// Every member path under this one, in key byte order.
    pub fn keys(&self) -> impl Iterator<Item = (AzaJsonString<'s>, Self)> + 's {
        let shape = self.shape;
        self.node().keys.iter().map(move |(key, &at)| {
            let text = match partial_json_repair_kernels::utf8_checked(key) {
                Ok(text) => AzaJsonString::Text(text.into()),
                // A key holding a lone surrogate stays exact, as the input spelled it.
                Err(_) => AzaJsonString::Wtf8(key[..].into()),
            };
            (text, Self { shape, at })
        })
    }

    /// The path every array element here folds into.
    #[must_use]
    pub fn items(&self) -> Option<Self> {
        Some(Self {
            shape: self.shape,
            at: self.node().items?,
        })
    }
}

#[cfg(test)]
mod tests {
    use crate::AzaJsonParser;
    use crate::shape::{AzaJsonLengthRange, AzaJsonShapeType};
    use alloc::vec::Vec;
    use core::num::NonZeroUsize;

    /// String lengths count bytes on both routes: one clean root's document and
    /// `parse_many` (damage, several roots). `"é"` is two bytes, one UTF-16 unit; `"😀"` four
    /// bytes, two units.
    #[test]
    fn string_lengths_count_bytes_on_every_route() {
        for input in [r#"["é","😀"]"#, r#"["é","😀""#, "[\"é\"] [\"😀\"]"] {
            let shape = AzaJsonParser::default().shape(input, None);
            let items = shape.root().items().expect("an array");
            assert_eq!(
                items.string_length(),
                Some(AzaJsonLengthRange { min: 2, max: 4 }),
                "{input}"
            );
        }
    }

    fn shape(input: &str, max: Option<usize>) -> super::AzaJsonShape {
        AzaJsonParser::default().shape(input, max.and_then(NonZeroUsize::new))
    }

    #[test]
    fn summarises_paths_types_counts_and_lengths() {
        let s = shape(r#"{"a":1,"b":[1,"xy",[]],"c":{"d":null}}"#, None);
        assert_eq!((s.values(), s.omitted(), s.is_complete()), (1, 0, true));
        let b = s.root().key("b").unwrap();
        assert_eq!(
            b.array_length(),
            Some(AzaJsonLengthRange { min: 3, max: 3 })
        );
        let items = b.items().unwrap();
        let types: Vec<_> = items.types().collect();
        assert_eq!(
            types,
            [
                (AzaJsonShapeType::Array, 1),
                (AzaJsonShapeType::String, 1),
                (AzaJsonShapeType::Number, 1)
            ]
        );
        assert_eq!(
            items.string_length(),
            Some(AzaJsonLengthRange { min: 2, max: 2 })
        );
        assert_eq!(
            items.array_length(),
            Some(AzaJsonLengthRange { min: 0, max: 0 })
        );
        assert_eq!(s.root().key("c").unwrap().key("d").unwrap().count(), 1);
    }

    #[test]
    fn folds_jsonl_and_counts_no_values_without_json() {
        let s = shape("{\"a\":1}\n{\"a\":\"xy\",\"e\":true}\n", None);
        assert_eq!(s.values(), 2);
        assert_eq!(s.root().key("a").unwrap().count(), 2);
        for input in ["", "no json here"] {
            let s = shape(input, None);
            assert_eq!((s.values(), s.is_complete()), (0, true));
        }
    }

    #[test]
    fn damaged_input_is_summarised_and_incomplete() {
        let s = shape(r#"Reply: {"a":"hel"#, None);
        assert!(!s.is_complete());
        assert_eq!(
            s.root().key("a").unwrap().types().next(),
            Some((AzaJsonShapeType::String, 1))
        );
    }

    #[test]
    #[cfg(feature = "report")]
    fn damage_is_reread_only_when_diagnostics_are_collected() {
        assert_eq!(shape("{'a':1,}", None).damage(), None);
        let parser = AzaJsonParser {
            diagnostics: crate::AzaJsonDiagnosticsMode::On,
            ..AzaJsonParser::default()
        };
        let clean = parser.shape("{\"a\":1}\n{\"a\":2}", None).damage().unwrap();
        assert_eq!((clean.counts.repairs, clean.confidence), (0, 1.0));
        // The worst record sets the confidence; repairs add up across records.
        let one = parser.shape("{\"a\":1}\n{a: tru}", None);
        let damage = one.damage().unwrap();
        assert!(damage.counts.repairs >= 2 && damage.confidence < 1.0);
        let mut merged = parser.shape("{\"a\":1}", None);
        merged.merge(&parser.shape("{a: tru}", None));
        assert_eq!(merged.damage(), one.damage());
    }

    #[test]
    fn merge_equals_one_pass_and_schema_lists_what_was_seen() {
        let whole = shape("{\"a\":1}\n{\"a\":\"xy\",\"e\":true}", None);
        let mut merged = shape("{\"a\":1}", None);
        merged.merge(&shape("{\"a\":\"xy\",\"e\":true}", None));
        assert_eq!(merged, whole);
        assert_eq!(
            whole.to_json_schema(),
            r#"{"type":"object","required":["a"],"properties":{"a":{"type":["string","number"]},"e":{"type":"boolean"}}}"#
        );
    }

    #[test]
    fn deep_input_walks_without_the_stack() {
        let deep = "{\"k\":".repeat(30_000) + "1";
        let parser = AzaJsonParser {
            max_depth: NonZeroUsize::MAX,
            ..AzaJsonParser::default()
        };
        let mut s = parser.shape(deep.as_str(), NonZeroUsize::new(usize::MAX));
        let copy = s.clone();
        s.merge(&copy);
        assert!(s.to_json_schema().len() > 100_000);
    }

    #[test]
    fn bound_counts_each_left_out_value_once() {
        let s = shape(r#"{"a":1,"b":2,"c":{"d":3}}"#, Some(2));
        assert_eq!(s.root().keys().count(), 1);
        assert_eq!(s.omitted(), 2);
    }

    /// One clean root is summarised from its yy document; the summary must equal the fold of our own
    /// Document for text and bytes under every bound, and the yy fold must have run.
    #[test]
    fn a_root_summarised_from_its_yy_document_equals_the_fold_of_our_own() {
        let inputs = [
            r#"{"a":1,"b":[1,"xy",[]],"c":{"d":null},"e":[{"f":1},{"f":"g","h":true}]}"#,
            r#"[1,2.5,-3e2,"s",{"k":[[]]},null,true]"#,
            r#""just a string""#,
            "42",
            "  {\"a\":{\"b\":{\"c\":[1,2,3]}}}\n",
            r#"{"__proto__":1,"a":2}"#,
            r#"{"a":1,"a":2}"#,
            // Several roots, a cut one, and one in prose: `parse_many` reads these.
            "{\"a\":1}\n{\"a\":\"xy\"}\n",
            r#"{"a":1,"b":"#,
            "prose then {\"a\":1}",
        ];
        // The whole summary (every node's counts, types and length ranges, in arena order), so a
        // fold that differs in anything a caller can read is red.
        let summary = |s: &super::AzaJsonShape| alloc::format!("{s:?}");
        let mut read = 0;
        for input in inputs {
            for max in [None, Some(1), Some(3)] {
                let bound = max.and_then(NonZeroUsize::new);
                crate::parse::YY_OFF.with(|off| off.set(true));
                let fold = summary(&AzaJsonParser::default().shape(input, bound));
                crate::parse::YY_OFF.with(|off| off.set(false));
                let before = crate::parse::SHAPED_READS.with(core::cell::Cell::get);
                let text = summary(&AzaJsonParser::default().shape(input, bound));
                let bytes = summary(&AzaJsonParser::default().shape(input.as_bytes(), bound));
                read += crate::parse::SHAPED_READS.with(core::cell::Cell::get) - before;
                assert_eq!(text, fold, "{input:?} max {max:?}");
                assert_eq!(bytes, fold, "{input:?} bytes max {max:?}");
            }
        }
        // Seven clean single roots, three bounds, text and bytes, at least.
        assert!(read >= 42, "roots summarised from a yy document: {read}");
    }
}
