//! Read access to a document: `AzaJson` views built where the values stand, without a tree.
//!
//! A container view is the place of the container, so it is `Copy`, costs nothing to hand out, and names one
//! stored container uniquely. Leaves are lent: a string or an exact number borrows the document's text.

pub(crate) use crate::stored::Place;
use crate::{AzaJson, AzaJsonNumber, AzaJsonText};

/// Where an array stands: its items follow it, each with all it holds.
#[derive(Clone, Copy)]
pub(crate) struct Items<'d>(pub(crate) Place<'d>);

/// Whoever goes several steps down walks places, and only the value at the end is built.
impl<'d> Place<'d> {
    #[inline]
    pub(crate) fn value(self) -> AzaJson<'d> {
        let (doc, at, reads) = self.open();
        yy_value(doc, at, reads)
    }

    /// Where the value of the last member named `key` stands, when an object stands here.
    // Inlined up to the caller, as [`crate::yy::Name::of`] is.
    #[inline(always)]
    pub(crate) fn named(self, key: &[u8]) -> Option<Self> {
        let (doc, at, _) = self.open();
        doc.value_of(at, crate::yy::Name::of(key))
            .map(|at| self.moved(at))
    }

    /// Where one token of a JSON Pointer leads from here.
    #[inline]
    pub(crate) fn step(self, token: &str) -> Option<Self> {
        let (doc, at, _) = self.open();
        if doc.kind(at) == crate::yy::Kind::Array {
            return self.item(crate::value::pointer_index(token)?);
        }
        self.named(token.as_bytes())
    }

    /// Where item `nth` stands, when a list as long as that stands here.
    #[inline(always)]
    pub(crate) fn item(self, nth: usize) -> Option<Self> {
        let (doc, at, _) = self.open();
        doc.item_at(at, nth).map(|at| self.moved(at))
    }
}

#[cfg(feature = "schema")]
impl<'d> Place<'d> {
    /// The name of the member whose key stands here.
    #[inline]
    pub(crate) fn key_bytes(self) -> &'d [u8] {
        let (doc, at, _) = self.open();
        doc.bytes(at)
    }

    pub(crate) fn key(self) -> AzaJsonText<'d> {
        let (doc, at, _) = self.open();
        yy_key(doc, at)
    }

    /// Where the item after the one here stands.
    #[inline]
    pub(crate) fn next_item(self) -> Self {
        let (doc, at, _) = self.open();
        self.moved(doc.next(at))
    }

    /// Where the key after the one here stands.
    #[inline]
    pub(crate) fn next_key(self) -> Self {
        let (doc, at, _) = self.open();
        self.moved(doc.next(at + 1))
    }

    /// The value of the member whose key stands here.
    #[inline]
    pub(crate) fn behind_key(self) -> Self {
        let (_, at, _) = self.open();
        self.moved(at + 1)
    }

    /// Where the first item or key of the container here stands, if it holds one.
    #[inline]
    pub(crate) fn first_child(self) -> Self {
        self.behind_key()
    }
}

/// Where an object stands: a key and then its value per member follow it.
#[derive(Clone, Copy)]
pub(crate) struct Members<'d>(pub(crate) Place<'d>);

impl<'d> Items<'d> {
    #[inline(always)]
    pub(crate) fn len(self) -> usize {
        self.0.val().len()
    }

    /// Item `nth`, if there are that many.
    // Inlined as `Members::get` is.
    #[inline(always)]
    pub(crate) fn get(self, nth: usize) -> Option<AzaJson<'d>> {
        let (doc, at, reads) = self.0.open();
        doc.item_at(at, nth).map(|at| yy_found(doc, at, reads))
    }

    /// Where an iterator's cursor starts: at the first item.
    #[inline]
    pub(crate) fn cursor(self) -> usize {
        let (_, at, _) = self.0.open();
        at + 1
    }

    /// The item at `cursor` (from [`Self::cursor`]) and the cursor of the one after it: one step per item,
    /// never a walk from the first.
    // The cursor goes in and out by value, so that an iterator can stand in registers.
    #[inline(always)]
    pub(crate) fn step(self, cursor: usize) -> (AzaJson<'d>, usize) {
        yy_step(self.0.moved(cursor))
    }

    /// The cursor of each of the `left` items from `cursor` on, for a walk from the end: values only lead
    /// forward.
    #[cold]
    pub(crate) fn cursors(self, mut cursor: usize, left: usize) -> alloc::vec::Vec<usize> {
        let (doc, ..) = self.0.open();
        let mut cursors = alloc::vec::Vec::with_capacity(left);
        for _ in 0..left {
            cursors.push(cursor);
            cursor = doc.next(cursor);
        }
        cursors
    }

    /// Names this container uniquely among the values of its tree.
    pub(crate) fn identity(self) -> usize {
        let (doc, at, _) = self.0.open();
        doc.text_addr() + at
    }
}

impl<'d> Members<'d> {
    #[inline(always)]
    pub(crate) fn len(self) -> usize {
        self.0.val().len()
    }

    /// See [`Items::cursor`].
    #[inline]
    pub(crate) fn cursor(self) -> usize {
        let (_, at, _) = self.0.open();
        at + 1
    }

    /// See [`Items::step`].
    #[inline(always)]
    pub(crate) fn step(self, cursor: usize) -> ((AzaJsonText<'d>, AzaJson<'d>), usize) {
        let key = self.0.moved(cursor);
        let (value, behind) = yy_step(self.0.moved(cursor + 1));
        ((key.string(key.val()), value), behind)
    }

    /// See [`Items::cursors`].
    #[cold]
    pub(crate) fn cursors(self, mut cursor: usize, left: usize) -> alloc::vec::Vec<usize> {
        let (doc, ..) = self.0.open();
        let mut cursors = alloc::vec::Vec::with_capacity(left);
        for _ in 0..left {
            cursors.push(cursor);
            cursor = doc.next(cursor + 1);
        }
        cursors
    }

    /// The value of the member named `key`; the last repeat, as Keep reads it.
    // Inlined with `AzaJson::get`: a step whose value stays in registers, matched by the next step or by
    // the caller at once, costs a third of one handed over in memory.
    #[inline(always)]
    pub(crate) fn get(self, key: &[u8]) -> Option<AzaJson<'d>> {
        let (doc, at, reads) = self.0.open();
        doc.value_of(at, crate::yy::Name::of(key))
            .map(|at| yy_found(doc, at, reads))
    }

    pub(crate) fn null_prototype(self) -> bool {
        self.0.open().2.null_prototype
    }

    /// Names this container uniquely among the values of its tree.
    pub(crate) fn identity(self) -> usize {
        let (doc, at, _) = self.0.open();
        doc.text_addr() + at
    }
}

/// A yy object key: always a string value.
fn yy_key(doc: &crate::yy::Doc, at: usize) -> AzaJsonText<'_> {
    yy_string(doc, at)
}

#[inline]
pub(crate) fn yy_string(doc: &crate::yy::Doc, at: usize) -> AzaJsonText<'_> {
    match doc.text(at) {
        Some(text) => AzaJsonText::Text(text),
        None => AzaJsonText::Wtf8(doc.bytes(at)),
    }
}

/// The value at `at` of a yy document, read in place. A number is its
/// token under `exact_numbers`, else our default answer, decided here on read: a double, except a
/// spelling a double would hold as a different value, which keeps its digits.
#[inline]
pub(crate) fn yy_value(
    doc: &crate::yy::SharedDoc,
    at: usize,
    reads: crate::stored::Reads,
) -> AzaJson<'_> {
    use crate::yy::Kind;
    match doc.kind(at) {
        Kind::Array => AzaJson::Array(crate::value::AzaJsonArray(Items(Place::in_yy(
            doc, at, reads,
        )))),
        Kind::Object => AzaJson::Object(crate::value::AzaJsonObject(Members(Place::in_yy(
            doc, at, reads,
        )))),
        Kind::Str => AzaJson::String(yy_string(doc, at)),
        // A number read once: where its text stands (`yy::InPlace`), or while parsing.
        Kind::Float | Kind::Double => AzaJson::Number(AzaJsonNumber::Double(doc.double(at))),
        _ => yy_scalar(doc, at, reads),
    }
}

/// [`yy_value`] where a list or an object stands.
#[inline(always)]
pub(crate) fn yy_container(
    doc: &crate::yy::SharedDoc,
    at: usize,
    reads: crate::stored::Reads,
) -> Option<AzaJson<'_>> {
    // Asked for itself: as two kinds of all of them this became a jump through a table.
    if !doc.holds_members(at) {
        return None;
    }
    let place = Place::in_yy(doc, at, reads);
    Some(if doc.kind(at) == crate::yy::Kind::Object {
        AzaJson::Object(crate::value::AzaJsonObject(Members(place)))
    } else {
        AzaJson::Array(crate::value::AzaJsonArray(Items(place)))
    })
}

/// [`yy_value`] for a caller who looked for this one value and reads it next.
///
/// Each kind is made here and none by a call that hands it over in memory: one such arm, and all the others
/// go through memory too, which took a lookup of two steps as long as the lookup itself.
#[inline(always)]
fn yy_found(doc: &crate::yy::SharedDoc, at: usize, reads: crate::stored::Reads) -> AzaJson<'_> {
    use crate::yy::Kind;
    if let Some(container) = yy_container(doc, at, reads) {
        return container;
    }
    match doc.kind(at) {
        Kind::Str => AzaJson::String(yy_string(doc, at)),
        Kind::Number | Kind::Kept => AzaJson::Number(if reads.exact {
            AzaJsonNumber::Exact(doc.number(at).into())
        } else {
            doc.number_at(at).number(|| doc.number(at))
        }),
        Kind::Null => AzaJson::Null,
        Kind::False => AzaJson::Bool(false),
        Kind::True => AzaJson::Bool(true),
        Kind::Float | Kind::Double => AzaJson::Number(AzaJsonNumber::Double(doc.double(at))),
        Kind::NonJson => doc.non_json(at).number().map_or(AzaJson::Undefined, |n| {
            AzaJson::Number(AzaJsonNumber::Double(n))
        }),
        Kind::Uint | Kind::Int | Kind::Array | Kind::Object => {
            unreachable!("no document holds the first two, and a container is handed out above")
        }
    }
}

/// [`yy_value`] for a caller who is handed one value after the other: many are numbers, so these are
/// read at once.
#[inline(always)]
pub(crate) fn yy_each(
    doc: &crate::yy::SharedDoc,
    at: usize,
    reads: crate::stored::Reads,
) -> AzaJson<'_> {
    use crate::yy::Kind;
    match doc.kind(at) {
        // Made here in one piece: joined with a number from a call, each went through memory three times.
        Kind::Number => AzaJson::Number(yy_number(doc, doc.stored(at), reads)),
        _ => yy_value(doc, at, reads),
    }
}

/// [`yy_each`] and where the value behind it stands.
///
/// Where that is follows from the kind of the value, which the processor foresees. Worked out from the size
/// of each value instead (`Doc::next`), every value waited for the one before it.
#[inline(always)]
pub(crate) fn yy_step(here: Place<'_>) -> (AzaJson<'_>, usize) {
    use crate::yy::Kind;
    let (doc, at, reads) = here.open();
    let v = here.val();
    let value = match v.kind() {
        Kind::Number => AzaJson::Number(yy_number(doc, v, reads)),
        Kind::Str => AzaJson::String(here.string(v)),
        Kind::Array => {
            return (
                AzaJson::Array(crate::value::AzaJsonArray(Items(here))),
                doc.behind(v, at),
            );
        }
        Kind::Object => {
            return (
                AzaJson::Object(crate::value::AzaJsonObject(Members(here))),
                doc.behind(v, at),
            );
        }
        Kind::Null => AzaJson::Null,
        Kind::False => AzaJson::Bool(false),
        Kind::True => AzaJson::Bool(true),
        Kind::Double => AzaJson::Number(AzaJsonNumber::Double(v.double())),
        Kind::Kept => AzaJson::Number(v.read().number(|| doc.number(at))),
        _ => yy_rare(doc, at),
    };
    (value, at + 1)
}

/// Number `v` of `doc`.
#[inline(always)]
fn yy_number(
    doc: &crate::yy::Doc,
    v: crate::yy::Val,
    reads: crate::stored::Reads,
) -> AzaJsonNumber<'_> {
    if reads.exact {
        return AzaJsonNumber::Exact(doc.digits_of(v).into());
    }
    doc.number_reads(v).number(|| doc.digits_of(v))
}

/// A word JSON has not, or a number of a built value.
#[inline(always)]
fn yy_rare(doc: &crate::yy::Doc, at: usize) -> AzaJson<'_> {
    match rare(doc, at) {
        Some(double) => AzaJson::Number(AzaJsonNumber::Double(double)),
        None => AzaJson::Undefined,
    }
}

/// [`yy_rare`]; `None`: `undefined`. In two registers, for the reason [`crate::number::NumberRead`] gives.
#[cold]
#[inline(never)]
fn rare(doc: &crate::yy::Doc, at: usize) -> Option<f64> {
    match doc.kind(at) {
        crate::yy::Kind::Float => Some(doc.double(at)),
        kind => {
            debug_assert_eq!(
                kind,
                crate::yy::Kind::NonJson,
                "every other kind is read by its walk"
            );
            doc.non_json(at).number()
        }
    }
}

/// [`yy_value`] of what is no container, out of line: a caller who walks strings and containers needs
/// none of it at hand.
pub(crate) fn yy_scalar(
    doc: &crate::yy::Doc,
    at: usize,
    reads: crate::stored::Reads,
) -> AzaJson<'_> {
    use crate::yy::Kind;
    match doc.kind(at) {
        Kind::Null => AzaJson::Null,
        Kind::False => AzaJson::Bool(false),
        Kind::True => AzaJson::Bool(true),
        Kind::Number => AzaJson::Number(yy_number(doc, doc.stored(at), reads)),
        Kind::Kept => AzaJson::Number(doc.stored(at).read().number(|| doc.number(at))),
        Kind::NonJson => doc.non_json(at).number().map_or(AzaJson::Undefined, |n| {
            AzaJson::Number(AzaJsonNumber::Double(n))
        }),
        Kind::Uint | Kind::Int => unreachable!("no document holds one"),
        Kind::Str => AzaJson::String(yy_string(doc, at)),
        Kind::Float | Kind::Double => AzaJson::Number(AzaJsonNumber::Double(doc.double(at))),
        Kind::Array | Kind::Object => unreachable!("read by `yy_value`"),
    }
}

#[cfg(test)]
mod tests {
    use alloc::format;
    use alloc::string::String;
    use alloc::vec::Vec;

    use crate::{AzaJson, AzaJsonBuilder, AzaJsonNumber, canonical_of, parse};

    fn number(value: f64) -> AzaJson<'static> {
        AzaJson::Number(AzaJsonNumber::Double(value))
    }

    /// `{"a":[1,true],"b":"x"}` read back: member order, nested items and a lookup by key.
    #[test]
    fn a_built_value_reads_as_a_parsed_one() {
        let mut out = AzaJsonBuilder::default();
        out.open_object();
        out.key("a".into());
        out.open_array();
        out.value(number(1.0));
        out.value(AzaJson::Bool(true));
        out.close();
        out.key("b".into());
        out.value(AzaJson::String("x".into()));
        out.close();
        let built = out.finish().expect("a value");
        let parsed = parse(r#"{"a":[1,true],"b":"x"}"#).expect("clean").value;
        assert_eq!(built, parsed);
        assert_eq!(built.get("a").and_then(|a| a.item(0)?.number()), Some(1.0));
        assert_eq!(built.get("b").and_then(|b| b.text()), Some("x"));
        assert!(built.get("c").is_none());
        assert_eq!(built.root().last_leaf(), Some(AzaJson::String("x".into())));
    }

    /// Wide objects, their names plain or all alike to a quick look, found by each name and by none else.
    #[test]
    fn every_member_of_a_wide_object_is_found() {
        for name in [
            &(|n: usize| format!("aaaaaaaa{n:04}zzzzzzzz")) as &dyn Fn(usize) -> String,
            &|n| format!("k{n}"),
        ] {
            let mut out = AzaJsonBuilder::default();
            out.open_object();
            for n in 0..100 {
                out.key(name(n).into());
                out.value(number(n as f64));
            }
            out.close();
            let built = out.finish().expect("a value");
            for _ in 0..50 {
                for n in 0..100 {
                    let found = built.get(&name(n)).and_then(|value| value.number());
                    assert_eq!(found, Some(n as f64));
                }
                assert!(built.get(&name(100)).is_none());
            }
        }
    }

    /// A name given again keeps its first place and takes the last value, whatever either holds. Members of a
    /// value copied in stay as they were read.
    #[test]
    fn a_repeated_name_keeps_its_first_place_and_its_last_value() {
        for wide in [0, 100] {
            let mut out = AzaJsonBuilder::default();
            out.open_object();
            let values = ["[1,{\"in\":2}]", "3", "{}", "[[4],5]", "\"last\""];
            let read: Vec<_> = values.map(|text| parse(text).expect("clean").value).into();
            for (nth, value) in read.iter().enumerate() {
                out.key(["a", "b", "a", "c", "b"][nth].into());
                out.value(value.root());
                for n in 0..wide {
                    out.key(format!("{nth}-{n}").into());
                    out.value(AzaJson::Null);
                }
            }
            let twice = parse(r#"{"x":1,"x":2}"#).expect("clean").value;
            out.key("twice".into());
            out.value(twice.root());
            out.close();
            let built = out.finish().expect("a value");
            let AzaJson::Object(object) = built.root() else {
                panic!("an object")
            };
            let named = |name: &str| canonical_of(&object.get(name).expect("a member"));
            assert_eq!(object.len(), 4 + 5 * wide);
            assert_eq!(
                [named("a"), named("b")],
                ["{}", "\"last\""].map(|text| { canonical_of(&parse(text).expect("clean").value) })
            );
            assert_eq!(named("c"), canonical_of(&read[3]));
            assert_eq!(built.root().last_leaf(), twice.root().last_leaf());
            assert_eq!(named("twice"), canonical_of(&twice));
            let first = object.members().next().expect("a member").0;
            assert_eq!(first.as_str(), Some("a"));
        }
    }

    /// Values read by their digits and values read as doubles in one document: each still says what it said.
    #[test]
    fn numbers_of_both_readings_stand_together() {
        let text = r#"[1.10,"é",2e0,[12345678901234567890123,-0,7]]"#;
        let by_digits = crate::AzaJsonParser {
            exact_numbers: true,
            ..crate::AzaJsonParser::default()
        };
        let (plain, digits) = (parse(text), by_digits.parse(text));
        let (plain, digits) = (plain.expect("clean").value, digits.expect("clean").value);
        for order in [[&plain, &digits], [&digits, &plain]] {
            for lone in [
                None,
                Some("1.0"),
                Some("99999999999999999999"),
                Some("no number"),
            ] {
                let mut out = AzaJsonBuilder::default();
                out.open_array();
                let mut said = Vec::new();
                for value in order {
                    if let Some(lone) = lone {
                        let lone = AzaJson::Number(AzaJsonNumber::Exact(lone.into()));
                        said.push(canonical_of(&lone));
                        out.value(lone);
                    }
                    out.value(value.root());
                    out.value(number(0.5));
                    said.extend([canonical_of(value), canonical_of(&number(0.5))]);
                }
                out.close();
                let built = out.finish().expect("a value");
                let AzaJson::Array(items) = built.root() else {
                    panic!("a list")
                };
                let says: Vec<_> = items.iter().map(|item| canonical_of(&item)).collect();
                assert_eq!(says, said);
            }
        }
    }

    /// A small part of a long text brings that part along, not the text.
    #[test]
    fn a_part_brings_only_its_own_text() {
        let long = "x".repeat(100_000);
        let text = format!(r#"[["a",1],"{long}",{{"k":[2]}}]"#);
        let read = parse(&*text).expect("clean").value;
        for nth in [0, 2] {
            let part = crate::AzaJsonDocument::from(read.root().item(nth).expect("an item"));
            assert!(part.yy_doc().expect("a list").text_len() < 32);
            assert_eq!(
                canonical_of(&part),
                canonical_of(&read.root().item(nth).unwrap())
            );
        }
    }
}
