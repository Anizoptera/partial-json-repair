//! Fills a Rust type from a yy document whose numbers were converted while reading: the direct
//! measure of the foundation on typed input, beside the readers that fill without a tree.
//!
//! Does every step the job needs: whole read with its grammar check, unescaped strings, exact
//! conversion of numbers, and a refusal when a value does not fit. It leaves out what
//! `partial_json_repair::from_slice` adds on failure only: the path and the recovered value.

use partial_json_repair::yy::{Doc, Kind, parse_converted};
use serde::de::{
    DeserializeOwned, DeserializeSeed, Deserializer, Error as _, IntoDeserializer, MapAccess,
    SeqAccess, Visitor, value::Error,
};

#[derive(Clone, Copy)]
struct Value<'de> {
    doc: &'de Doc,
    at: usize,
}

pub fn from_slice<T: DeserializeOwned>(input: &[u8]) -> Result<T, Error> {
    let doc = parse_converted(input, usize::MAX).ok_or_else(|| Error::custom("not strict JSON"))?;
    T::deserialize(Value {
        doc: &doc,
        at: Doc::ROOT,
    })
}

impl<'de> Value<'de> {
    fn text(self) -> Result<&'de str, Error> {
        self.doc
            .text(self.at)
            .ok_or_else(|| Error::custom("lone surrogate"))
    }

    fn children(self) -> Children<'de> {
        Children {
            doc: self.doc,
            next: self.at + 1,
            left: self.doc.len(self.at),
        }
    }
}

impl<'de> Deserializer<'de> for Value<'de> {
    type Error = Error;

    #[inline]
    fn deserialize_any<V: Visitor<'de>>(self, visitor: V) -> Result<V::Value, Error> {
        match self.doc.kind(self.at) {
            Kind::Null => visitor.visit_unit(),
            Kind::False => visitor.visit_bool(false),
            Kind::True => visitor.visit_bool(true),
            Kind::Str => visitor.visit_borrowed_str(self.text()?),
            Kind::Uint => visitor.visit_u64(self.doc.number_bits(self.at)),
            Kind::Int => visitor.visit_i64(self.doc.number_bits(self.at).cast_signed()),
            Kind::Float => visitor.visit_f64(f64::from_bits(self.doc.number_bits(self.at))),
            Kind::Number => Err(Error::custom("a converted read holds no number text")),
            Kind::NonJson => Err(Error::custom("only recovery reads such a literal")),
            Kind::Array => visitor.visit_seq(self.children()),
            Kind::Object => visitor.visit_map(self.children()),
        }
    }

    #[inline]
    fn deserialize_option<V: Visitor<'de>>(self, visitor: V) -> Result<V::Value, Error> {
        if self.doc.kind(self.at) == Kind::Null {
            visitor.visit_none()
        } else {
            visitor.visit_some(self)
        }
    }

    #[inline]
    fn deserialize_newtype_struct<V: Visitor<'de>>(
        self,
        _name: &'static str,
        visitor: V,
    ) -> Result<V::Value, Error> {
        visitor.visit_newtype_struct(self)
    }

    fn deserialize_enum<V: Visitor<'de>>(
        self,
        _name: &'static str,
        _variants: &'static [&'static str],
        visitor: V,
    ) -> Result<V::Value, Error> {
        // The three published files hold no enum with data, so a name is all this needs.
        visitor.visit_enum(self.text()?.into_deserializer())
    }

    /// The subtree is already behind its size, so an unread value costs nothing.
    #[inline]
    fn deserialize_ignored_any<V: Visitor<'de>>(self, visitor: V) -> Result<V::Value, Error> {
        visitor.visit_unit()
    }

    serde::forward_to_deserialize_any! {
        bool i8 i16 i32 i64 i128 u8 u16 u32 u64 u128 f32 f64 char str string bytes byte_buf
        unit unit_struct seq tuple tuple_struct map struct identifier
    }
}

/// The values of one container in order; an object alternates key and value.
struct Children<'de> {
    doc: &'de Doc,
    next: usize,
    left: usize,
}

impl<'de> SeqAccess<'de> for Children<'de> {
    type Error = Error;

    #[inline]
    fn next_element_seed<S: DeserializeSeed<'de>>(
        &mut self,
        seed: S,
    ) -> Result<Option<S::Value>, Error> {
        if self.left == 0 {
            return Ok(None);
        }
        self.left -= 1;
        self.next_value_seed(seed).map(Some)
    }

    fn size_hint(&self) -> Option<usize> {
        Some(self.left)
    }
}

impl<'de> MapAccess<'de> for Children<'de> {
    type Error = Error;

    #[inline]
    fn next_key_seed<S: DeserializeSeed<'de>>(
        &mut self,
        seed: S,
    ) -> Result<Option<S::Value>, Error> {
        if self.left == 0 {
            return Ok(None);
        }
        self.left -= 1;
        self.next_value_seed(seed).map(Some)
    }

    #[inline]
    fn next_value_seed<S: DeserializeSeed<'de>>(&mut self, seed: S) -> Result<S::Value, Error> {
        let at = self.next;
        self.next = self.doc.next(at);
        seed.deserialize(Value { doc: self.doc, at })
    }

    fn size_hint(&self) -> Option<usize> {
        Some(self.left)
    }
}
