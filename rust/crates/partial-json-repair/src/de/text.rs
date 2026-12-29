//! Lend text only from storage that outlives the caller's converted value.

use alloc::borrow::Cow;
use alloc::string::String;
use serde::de::value::{BorrowedStrDeserializer, StrDeserializer, StringDeserializer};
use serde::de::{Deserializer, Visitor};
use serde::forward_to_deserialize_any;

use super::Unfit;

pub(super) enum Text<'value, 'source> {
    Borrowed(&'source str),
    Transient(&'value str),
    Owned(String),
}

impl Text<'_, '_> {
    pub(super) fn as_str(&self) -> &str {
        match self {
            Self::Borrowed(text) => text,
            Self::Transient(text) => text,
            Self::Owned(text) => text,
        }
    }
}

/// Which text a conversion may lend for `'de`: a value read with lifetime `'v` lends its strings
/// for as long as the storage behind it lives, so each policy names which storage outlives the
/// converted value.
pub(super) trait BorrowText<'v, 'de>: Copy {
    /// `text`, lent by the value for `'v`, re-borrowed for `'de` when this policy allows it.
    fn lend(self, text: &'v str) -> Option<&'de str>;
}

/// The one place a string's storage decides lending: lent text asks the policy, and text the value
/// owns outright (a string the caller built) is visited in passing.
#[expect(
    clippy::ptr_arg,
    reason = "the Cow variant decides lending, so `&str` would lose it"
)]
pub(super) fn text<'x, 'v: 'x, 'de>(
    policy: impl BorrowText<'v, 'de>,
    text: &'x Cow<'v, str>,
) -> Text<'x, 'de> {
    match text {
        Cow::Borrowed(text) => policy
            .lend(text)
            .map_or(Text::Transient(text), Text::Borrowed),
        Cow::Owned(text) => Text::Transient(text),
    }
}

/// The caller holds the value, so everything it lends (decoded strings included) outlives the
/// converted value. A string the value owns outright (one the caller built) is visited in passing.
#[derive(Clone, Copy)]
pub(super) struct ValueText;

impl<'v> BorrowText<'v, 'v> for ValueText {
    fn lend(self, text: &'v str) -> Option<&'v str> {
        Some(text)
    }
}

/// A typed call drops its recovered value after converting, so only text that IS the input may be
/// lent for the input's lifetime. A lent string is input text exactly when its bytes lie inside the
/// input buffer: decoded strings live in their own allocations, which never overlap the input, so
/// the address test cannot mistake one for the other. Slicing the input at that offset recovers
/// the input's lifetime with no copy and no `unsafe`. Anything else is visited in passing, so owned
/// targets copy it and ignored fields copy nothing.
#[derive(Clone, Copy)]
pub(super) struct SourceText<'de>(
    pub(super) Option<crate::AzaJsonInput<'de>>,
    /// The address of the padded input copy the strings point into, when the adopted parse built
    /// them: a string there lies at its input offset, but an escaped one was unescaped in place,
    /// so its bytes no longer match the input's and it is not lent.
    pub(super) Option<usize>,
);

impl<'v, 'de> BorrowText<'v, 'de> for SourceText<'de> {
    fn lend(self, text: &'v str) -> Option<&'de str> {
        let input = self.0?;
        let Some(base) = self.1 else {
            return input_text(input, text);
        };
        let at = (text.as_ptr() as usize).checked_sub(base)?;
        let lent = match input {
            crate::AzaJsonInput::Text(source) => source.get(at..at.checked_add(text.len())?)?,
            crate::AzaJsonInput::Bytes(source) => partial_json_repair_kernels::utf8_checked(
                source.get(at..at.checked_add(text.len())?)?,
            )
            .ok()?,
            crate::AzaJsonInput::Utf16(_) => return None,
        };
        (lent == text).then_some(lent)
    }
}

/// `text` as a slice of `input` when that is where its bytes are; `None` otherwise.
fn input_text<'de>(input: crate::AzaJsonInput<'de>, text: &str) -> Option<&'de str> {
    let offset = |base: *const u8| (text.as_ptr() as usize).checked_sub(base as usize);
    match input {
        crate::AzaJsonInput::Text(source) => {
            let at = offset(source.as_ptr())?;
            source.get(at..at.checked_add(text.len())?)
        }
        // Byte input was validated as UTF-8 where the string was read; checking the slice again
        // is the safe way to hand it out as `str`, and costs one pass over text a target keeps.
        crate::AzaJsonInput::Bytes(source) => {
            let at = offset(source.as_ptr())?;
            partial_json_repair_kernels::utf8_checked(source.get(at..at.checked_add(text.len())?)?)
                .ok()
        }
        // UTF-16 input holds no UTF-8 text to lend.
        crate::AzaJsonInput::Utf16(_) => None,
    }
}

impl<'de> Deserializer<'de> for Text<'_, 'de> {
    type Error = Unfit<'de>;

    fn deserialize_any<V: Visitor<'de>>(self, visitor: V) -> Result<V::Value, Self::Error> {
        match self {
            Self::Borrowed(text) => BorrowedStrDeserializer::new(text).deserialize_any(visitor),
            Self::Transient(text) => StrDeserializer::new(text).deserialize_any(visitor),
            Self::Owned(text) => StringDeserializer::new(text).deserialize_any(visitor),
        }
    }

    fn deserialize_enum<V: Visitor<'de>>(
        self,
        name: &'static str,
        variants: &'static [&'static str],
        visitor: V,
    ) -> Result<V::Value, Self::Error> {
        match self {
            Self::Borrowed(text) => {
                BorrowedStrDeserializer::new(text).deserialize_enum(name, variants, visitor)
            }
            Self::Transient(text) => {
                StrDeserializer::new(text).deserialize_enum(name, variants, visitor)
            }
            Self::Owned(text) => {
                StringDeserializer::new(text).deserialize_enum(name, variants, visitor)
            }
        }
    }

    forward_to_deserialize_any! {
        bool i8 i16 i32 i64 i128 u8 u16 u32 u64 u128 f32 f64 char str string
        bytes byte_buf option unit unit_struct newtype_struct seq tuple tuple_struct map struct
        identifier ignored_any
    }
}
