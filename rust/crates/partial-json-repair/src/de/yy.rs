//! Typed conversion straight off a yy document (`crate::yy`): each value is handed to the visitor
//! where it stands, keys as `&str`, and an ignored child is one add (`Doc::next`). The
//! `AzaJson` view would build an `AzaJsonString` per key and an `AzaJson` per value.
//! An integral double reaches integer fields, a struct refuses an array, a repeated key gives one
//! member at its first position with its last value, and a failure names its path.

use alloc::vec::Vec;

use serde::de::{DeserializeSeed, Deserializer, MapAccess, SeqAccess, Visitor};
use serde::forward_to_deserialize_any;

use super::text::{BorrowText, Text};
use super::{Key, Node, Unfit, visit_double, visit_exact};
use crate::report::AzaJsonPathStep;
use crate::stored::Reads;
use crate::yy::{Doc, Kind};

/// One value of a yy document under conversion.
#[derive(Clone, Copy)]
pub(super) struct Yy<'v, B> {
    pub(super) doc: &'v Doc,
    pub(super) at: usize,
    pub(super) reads: Reads,
    /// See [`super::decode`].
    pub(super) resolve: bool,
    /// What of the document may be lent to the target.
    pub(super) text: B,
}

/// `text` as the target may have it.
fn lent<'v, 'de>(policy: impl BorrowText<'v, 'de>, text: &'v str) -> Text<'v, 'de> {
    policy
        .lend(text)
        .map_or(Text::Transient(text), Text::Borrowed)
}

impl<'v, B> Yy<'v, B> {
    /// `null` or `undefined`: both fill an `Option` with `None`.
    fn absent(&self) -> bool {
        match self.doc.kind(self.at) {
            Kind::Null => true,
            Kind::NonJson => self.doc.non_json(self.at).number().is_none(),
            _ => false,
        }
    }

    /// The view of this value: the one owner of every answer this module does not shortcut
    /// (refusal wording, a lone surrogate, enums).
    fn view(self) -> Node<'v, B> {
        Node {
            value: crate::document::view::yy_value(self.doc, self.at, self.reads),
            lossy: false,
            resolve: self.resolve,
            text: self.text,
        }
    }
}

impl<'v, 'de, B: BorrowText<'v, 'de>> Deserializer<'de> for Yy<'v, B> {
    type Error = Unfit<'de>;

    fn deserialize_any<Vi: Visitor<'de>>(self, visitor: Vi) -> Result<Vi::Value, Self::Error> {
        let Self { doc, at, .. } = self;
        match doc.kind(at) {
            Kind::Null => visitor.visit_unit(),
            Kind::NonJson if self.absent() => visitor.visit_unit(),
            Kind::False => visitor.visit_bool(false),
            Kind::True => visitor.visit_bool(true),
            Kind::Str => match doc.text(at) {
                Some(text) => lent(self.text, text).deserialize_any(visitor),
                None => self.view().deserialize_any(visitor),
            },
            Kind::Number if self.reads.exact => {
                visit_exact(lent(self.text, doc.number(at)), visitor)
            }
            Kind::Number => match doc.plain_number(at) {
                Some((Kind::Uint, bits)) => visitor.visit_u64(bits),
                Some((Kind::Int, bits)) => visitor.visit_i64(bits.cast_signed()),
                Some((_, bits)) => visitor.visit_f64(f64::from_bits(bits)),
                None => visit_digits(doc.number(at), visitor),
            },
            Kind::Array => visit_items(self, visitor),
            Kind::Object => visit_pairs(self, visitor),
            _ => self.view().deserialize_any(visitor),
        }
    }

    /// The target copies what it is shown, so nobody asks whether it could be lent.
    fn deserialize_string<Vi: Visitor<'de>>(self, visitor: Vi) -> Result<Vi::Value, Self::Error> {
        let text = (self.doc.kind(self.at) == Kind::Str).then(|| self.doc.text(self.at));
        match text.flatten() {
            Some(text) => visitor.visit_str(text),
            None => self.deserialize_any(visitor),
        }
    }

    /// Nobody asked for it, so nothing in it is looked at.
    fn deserialize_ignored_any<Vi: Visitor<'de>>(
        self,
        visitor: Vi,
    ) -> Result<Vi::Value, Self::Error> {
        visitor.visit_unit()
    }

    fn deserialize_option<Vi: Visitor<'de>>(self, visitor: Vi) -> Result<Vi::Value, Self::Error> {
        if self.absent() {
            visitor.visit_none()
        } else {
            visitor.visit_some(self)
        }
    }

    fn deserialize_newtype_struct<Vi: Visitor<'de>>(
        self,
        _name: &'static str,
        visitor: Vi,
    ) -> Result<Vi::Value, Self::Error> {
        visitor.visit_newtype_struct(self)
    }

    /// Enums are rare in typed reads; the view owns their rules and wording.
    fn deserialize_enum<Vi: Visitor<'de>>(
        self,
        name: &'static str,
        variants: &'static [&'static str],
        visitor: Vi,
    ) -> Result<Vi::Value, Self::Error> {
        self.view().deserialize_enum(name, variants, visitor)
    }

    /// A struct reads only an object (`Node::deserialize_struct` says why).
    fn deserialize_struct<Vi: Visitor<'de>>(
        self,
        name: &'static str,
        fields: &'static [&'static str],
        visitor: Vi,
    ) -> Result<Vi::Value, Self::Error> {
        if self.doc.kind(self.at) == Kind::Object {
            return visit_pairs(self, visitor);
        }
        self.view().deserialize_struct(name, fields, visitor)
    }

    forward_to_deserialize_any! {
        bool i8 i16 i32 i64 i128 u8 u16 u32 u64 u128 f32 f64 char str
        bytes byte_buf unit unit_struct seq tuple tuple_struct map
        identifier
    }
}

/// A number whose conversion may have lost something (`-0`, a whole double, an integer past 64 bits):
/// `number::proven` is the one owner of that verdict.
#[inline(never)]
fn visit_digits<'de, Vi: Visitor<'de>>(digits: &str, visitor: Vi) -> Result<Vi::Value, Unfit<'de>> {
    match crate::number::proven(digits) {
        crate::value::AzaJsonNumber::Double(double) => visit_double(double, visitor),
        exact => Node::strict(crate::value::AzaJson::Number(exact)).deserialize_any(visitor),
    }
}

pub(super) fn visit_items<'v, 'de, B: BorrowText<'v, 'de>, Vi: Visitor<'de>>(
    array: Yy<'v, B>,
    visitor: Vi,
) -> Result<Vi::Value, Unfit<'de>> {
    #[cfg(test)]
    crate::parse::TYPED_READS.with(|count| count.set(count.get() + 1));
    visitor.visit_seq(Items {
        node: array,
        next: array.at + 1,
        left: array.doc.len(array.at),
        index: 0,
    })
}

/// Out of line: the object arm's state must not grow each recursion frame.
#[inline(never)]
pub(super) fn visit_pairs<'v, 'de, B: BorrowText<'v, 'de>, Vi: Visitor<'de>>(
    object: Yy<'v, B>,
    visitor: Vi,
) -> Result<Vi::Value, Unfit<'de>> {
    #[cfg(test)]
    crate::parse::TYPED_READS.with(|count| count.set(count.get() + 1));
    let len = object.doc.len(object.at);
    visitor.visit_map(Members {
        node: object,
        next: object.at + 1,
        left: len,
        resolved: (object.resolve)
            .then(|| resolved(object.doc, object.at))
            .flatten()
            .map(Vec::into_iter),
        value: None,
    })
}

/// The key text of the member whose key sits at `key` (a lone-surrogate key is refused before
/// any read, so empty never reaches a caller).
fn key_text(doc: &Doc, key: usize) -> &str {
    doc.text(key).unwrap_or_default()
}

/// One member per key, at its first position with its last value, as `(key, value)` indices;
/// `None` when keys are distinct.
#[inline(never)]
fn resolved(doc: &Doc, object: usize) -> Option<Vec<(usize, usize)>> {
    doc.repeats_key_in(object, object + 1)
        .then(|| doc.members_once(object))
}

/// A key, lent only where the target asks for more than its text: a field's name is compared and gone.
struct KeyAt<'v, B>(&'v str, B);

macro_rules! as_a_key {
    ($($method:ident)*) => {$(
        fn $method<Vi: Visitor<'de>>(self, visitor: Vi) -> Result<Vi::Value, Self::Error> {
            Key(lent(self.1, self.0)).$method(visitor)
        }
    )*};
}

impl<'v, 'de, B: BorrowText<'v, 'de>> Deserializer<'de> for KeyAt<'v, B> {
    type Error = Unfit<'de>;

    fn deserialize_identifier<Vi: Visitor<'de>>(
        self,
        visitor: Vi,
    ) -> Result<Vi::Value, Self::Error> {
        visitor.visit_str(self.0)
    }

    fn deserialize_string<Vi: Visitor<'de>>(self, visitor: Vi) -> Result<Vi::Value, Self::Error> {
        visitor.visit_str(self.0)
    }

    fn deserialize_ignored_any<Vi: Visitor<'de>>(
        self,
        visitor: Vi,
    ) -> Result<Vi::Value, Self::Error> {
        visitor.visit_unit()
    }

    as_a_key! {
        deserialize_any deserialize_bool deserialize_i8 deserialize_i16 deserialize_i32
        deserialize_i64 deserialize_i128 deserialize_u8 deserialize_u16 deserialize_u32
        deserialize_u64 deserialize_u128 deserialize_f32 deserialize_f64 deserialize_char
        deserialize_str deserialize_bytes deserialize_byte_buf deserialize_option deserialize_unit
        deserialize_seq deserialize_map
    }

    fn deserialize_unit_struct<Vi: Visitor<'de>>(
        self,
        name: &'static str,
        visitor: Vi,
    ) -> Result<Vi::Value, Self::Error> {
        Key(lent(self.1, self.0)).deserialize_unit_struct(name, visitor)
    }

    fn deserialize_newtype_struct<Vi: Visitor<'de>>(
        self,
        name: &'static str,
        visitor: Vi,
    ) -> Result<Vi::Value, Self::Error> {
        Key(lent(self.1, self.0)).deserialize_newtype_struct(name, visitor)
    }

    fn deserialize_tuple<Vi: Visitor<'de>>(
        self,
        len: usize,
        visitor: Vi,
    ) -> Result<Vi::Value, Self::Error> {
        Key(lent(self.1, self.0)).deserialize_tuple(len, visitor)
    }

    fn deserialize_tuple_struct<Vi: Visitor<'de>>(
        self,
        name: &'static str,
        len: usize,
        visitor: Vi,
    ) -> Result<Vi::Value, Self::Error> {
        Key(lent(self.1, self.0)).deserialize_tuple_struct(name, len, visitor)
    }

    fn deserialize_struct<Vi: Visitor<'de>>(
        self,
        name: &'static str,
        fields: &'static [&'static str],
        visitor: Vi,
    ) -> Result<Vi::Value, Self::Error> {
        Key(lent(self.1, self.0)).deserialize_struct(name, fields, visitor)
    }

    fn deserialize_enum<Vi: Visitor<'de>>(
        self,
        name: &'static str,
        variants: &'static [&'static str],
        visitor: Vi,
    ) -> Result<Vi::Value, Self::Error> {
        Key(lent(self.1, self.0)).deserialize_enum(name, variants, visitor)
    }
}

struct Items<'v, B> {
    node: Yy<'v, B>,
    next: usize,
    left: usize,
    index: usize,
}

impl<'v, 'de, B: BorrowText<'v, 'de>> SeqAccess<'de> for Items<'v, B> {
    type Error = Unfit<'de>;

    fn next_element_seed<T: DeserializeSeed<'de>>(
        &mut self,
        seed: T,
    ) -> Result<Option<T::Value>, Self::Error> {
        if self.left == 0 {
            return Ok(None);
        }
        self.left -= 1;
        let at = self.next;
        self.next = self.node.doc.next(at);
        let index = self.index;
        self.index += 1;
        seed.deserialize(Yy { at, ..self.node })
            .map(Some)
            .map_err(|failure| failure.under(AzaJsonPathStep::Index(index)))
    }

    fn size_hint(&self) -> Option<usize> {
        Some(self.left)
    }
}

struct Members<'v, B> {
    node: Yy<'v, B>,
    next: usize,
    left: usize,
    resolved: Option<alloc::vec::IntoIter<(usize, usize)>>,
    /// The member whose key was handed out: `(key, value)` indices.
    value: Option<(usize, usize)>,
}

impl<'v, 'de, B: BorrowText<'v, 'de>> MapAccess<'de> for Members<'v, B> {
    type Error = Unfit<'de>;

    fn next_key_seed<K: DeserializeSeed<'de>>(
        &mut self,
        seed: K,
    ) -> Result<Option<K::Value>, Self::Error> {
        let doc = self.node.doc;
        let entry = match &mut self.resolved {
            Some(resolved) => resolved.next(),
            None if self.left == 0 => None,
            None => {
                self.left -= 1;
                let key = self.next;
                self.next = doc.next(key + 1);
                Some((key, key + 1))
            }
        };
        let Some(entry) = entry else {
            return Ok(None);
        };
        self.value = Some(entry);
        // The strict view refuses a lone-surrogate key: no Rust string carries it.
        if doc.lone_surrogate(entry.0) {
            return Err(super::lone_surrogate());
        }
        let key = KeyAt(key_text(doc, entry.0), self.node.text);
        seed.deserialize(key).map(Some)
    }

    fn next_value_seed<T: DeserializeSeed<'de>>(
        &mut self,
        seed: T,
    ) -> Result<T::Value, Self::Error> {
        let (key, value) = self.value.take().expect("a key is read before its value");
        seed.deserialize(Yy {
            at: value,
            ..self.node
        })
        .map_err(|failure| {
            failure.under(AzaJsonPathStep::Key(crate::value::AzaJsonString::Text(
                alloc::borrow::Cow::Owned(key_text(self.node.doc, key).into()),
            )))
        })
    }

    fn size_hint(&self) -> Option<usize> {
        Some(
            self.resolved
                .as_ref()
                .map_or(self.left, ExactSizeIterator::len),
        )
    }
}

#[cfg(test)]
mod tests {
    use alloc::collections::BTreeMap;
    use alloc::format;
    use alloc::string::String;
    use alloc::vec::Vec;

    use serde::Deserialize;

    use crate::AzaJsonParser;

    #[derive(Debug, Deserialize)]
    #[allow(dead_code, reason = "read through Debug")]
    struct Meta {
        small: Option<u8>,
        tag: Option<Kind>,
    }

    #[derive(Debug, Deserialize)]
    #[allow(dead_code, reason = "read through Debug")]
    enum Kind {
        A,
        B(u32),
        C(u8, u8),
        D { x: u8 },
    }

    #[derive(Debug, Deserialize)]
    #[allow(dead_code, reason = "read through Debug")]
    struct Record {
        id: u64,
        name: String,
        score: f64,
        tags: Vec<String>,
        meta: Meta,
    }

    /// Every target over every input: the yy document and our own give the same answer, failures and
    /// their paths included, and the yy document's route ran.
    #[test]
    fn typed_conversion_answers_alike_on_both_documents() {
        let inputs = [
            r#"[{"id":1,"name":"a","score":1.5,"tags":["x"],"meta":{"small":7,"tag":"A"}}]"#,
            r#"[{"id":2.0,"name":"b","score":-0.0,"tags":[],"meta":{"small":null,"tag":{"B":9}}}]"#,
            r#"[{"id":1,"id":5,"name":"dup","score":1,"tags":[],"meta":{}}]"#,
            r#"[{"id":-1,"name":"neg","score":1,"tags":[],"meta":{}}]"#,
            r#"[{"id":18446744073709551615,"name":"max","score":1e300,"tags":[],"meta":{"small":300}}]"#,
            r#"[{"id":1,"name":"x","score":1,"tags":["a",2],"meta":{}}]"#,
            r#"[{"id":1,"name":"x","score":1,"tags":[],"meta":[1,2]}]"#,
            r#"[{"id":1,"name":"\u00e9\n","score":1,"tags":[],"meta":{"tag":"C"}}]"#,
            r#"[{"id":12345678901234567890123,"name":"x","score":1,"tags":[],"meta":{}}]"#,
            r#"{"a":1,"b":[true,null,"s"],"c":{"d":1.25}}"#,
            r#"[1,2.5,-3,"x",null,{}]"#,
            // Enum tags in every spelling and every refusal (`Kind` below, the `Vec<Kind>` target).
            r#"["A",{"B":1},{"C":[1,2]},{"D":{"x":1}}]"#,
            r#"[{"B":1,"B":2}]"#,
            r#"[{"A":1,"B":2}]"#,
            r#"[{}]"#,
            r#"[5]"#,
            r#"["B"]"#,
            r#"[{"A":null}]"#,
            r#"["Z"]"#,
        ];
        let parser = AzaJsonParser::default();
        let run = |input: &str, off: bool| -> Vec<String> {
            crate::parse::YY_OFF.with(|o| o.set(off));
            let parsed = parser.parse(input).expect("clean input").value;
            let root = parsed.root();
            let out = alloc::vec![
                format!("{:?}", Vec::<Record>::deserialize(root.clone())),
                format!(
                    "{:?}",
                    BTreeMap::<String, Vec<u8>>::deserialize(root.clone())
                ),
                format!("{:?}", Vec::<Option<f64>>::deserialize(root.clone())),
                format!("{:?}", serde_json::Value::deserialize(root.clone())),
                format!("{:?}", Vec::<Kind>::deserialize(root.clone())),
                format!("{:?}", <(u8, f32)>::deserialize(root)),
            ];
            crate::parse::YY_OFF.with(|o| o.set(false));
            out
        };
        let mut read = 0;
        for input in inputs {
            let theirs = run(input, true);
            let before = crate::parse::TYPED_READS.with(core::cell::Cell::get);
            let ours = run(input, false);
            read += crate::parse::TYPED_READS.with(core::cell::Cell::get) - before;
            assert_eq!(ours, theirs, "{input}");
        }
        assert!(read >= inputs.len() * 4, "the yy route ran {read} times");
    }
}
