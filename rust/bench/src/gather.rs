//! Every value of a text used once while it is read, with no document made: `ours-gather` and the same
//! by the readers of other libraries that keep nothing. What is made of the values is what the `walked`
//! rows make of a document (`walk`), so both kinds of row judge each other.

use partial_json_repair::{AzaJsonPassingValue as Passing, AzaJsonText};
use serde::de::{DeserializeSeed, Deserializer, Error, MapAccess, SeqAccess, Visitor};

use crate::{Digest, OPTIONS, used};

pub fn ours(input: &[u8]) -> usize {
    let len = |text: AzaJsonText<'_>| match text {
        AzaJsonText::Text(text) => text.len() as u64,
        AzaJsonText::Wtf8(bytes) => bytes.len() as u64,
    };
    let read = OPTIONS.gather(input, Digest::default, |d, met| {
        d.nodes += 1;
        if let Some(key) = met.key {
            d.text += len(key);
        }
        match met.value {
            Passing::String(text) => d.text += len(text),
            Passing::Number(number) => d.sum += number.nearest(),
            _ => {}
        }
    });
    used(read.ok().map(|read| read.value))
}

pub fn serde_json(input: &[u8]) -> usize {
    let mut d = Digest::default();
    let mut from = serde_json::Deserializer::from_slice(input);
    let read = Every(&mut d).deserialize(&mut from).is_ok() && from.end().is_ok();
    used(read.then_some(d))
}

pub fn sonic(input: &[u8]) -> usize {
    let mut d = Digest::default();
    let mut from = sonic_rs::Deserializer::from_slice(input);
    let read = Every(&mut d).deserialize(&mut from).is_ok() && from.end().is_ok();
    used(read.then_some(d))
}

pub fn jiter(input: &[u8]) -> usize {
    use jiter::Peek;
    fn value(from: &mut jiter::Jiter<'_>, peek: Peek, d: &mut Digest) -> Option<()> {
        d.nodes += 1;
        match peek {
            Peek::Null => from.known_null().ok()?,
            Peek::True | Peek::False => {
                from.known_bool(peek).ok()?;
            }
            Peek::String => d.text += from.known_str().ok()?.len() as u64,
            Peek::Array => {
                let mut next = from.known_array().ok()?;
                while let Some(peek) = next {
                    value(from, peek, d)?;
                    next = from.array_step().ok()?;
                }
            }
            Peek::Object => {
                let mut key = from.known_object().ok()?.map(str::len);
                while let Some(len) = key {
                    d.text += len as u64;
                    let peek = from.peek().ok()?;
                    value(from, peek, d)?;
                    key = from.next_key().ok()?.map(str::len);
                }
            }
            _ => d.sum += from.known_float(peek).ok()?,
        }
        Some(())
    }
    let mut from = jiter::Jiter::new(input);
    let mut d = Digest::default();
    let read = from
        .peek()
        .ok()
        .and_then(|peek| value(&mut from, peek, &mut d));
    used((read.is_some() && from.finish().is_ok()).then_some(d))
}

struct Every<'d>(&'d mut Digest);
struct Key<'d>(&'d mut Digest);

impl<'de> DeserializeSeed<'de> for Every<'_> {
    type Value = ();
    #[inline]
    fn deserialize<D: Deserializer<'de>>(self, from: D) -> Result<(), D::Error> {
        self.0.nodes += 1;
        from.deserialize_any(self)
    }
}

impl<'de> DeserializeSeed<'de> for Key<'_> {
    type Value = ();
    #[inline]
    fn deserialize<D: Deserializer<'de>>(self, from: D) -> Result<(), D::Error> {
        from.deserialize_str(self)
    }
}

impl Visitor<'_> for Key<'_> {
    type Value = ();
    fn expecting(&self, to: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        to.write_str("a key")
    }
    #[inline]
    fn visit_str<E: Error>(self, key: &str) -> Result<(), E> {
        self.0.text += key.len() as u64;
        Ok(())
    }
}

macro_rules! numbers {
    ($($visit:ident: $number:ty),*) => {
        $(#[inline]
        fn $visit<E: Error>(self, number: $number) -> Result<(), E> {
            self.0.sum += number as f64;
            Ok(())
        })*
    };
}

impl<'de> Visitor<'de> for Every<'_> {
    type Value = ();
    fn expecting(&self, to: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        to.write_str("a value")
    }
    #[inline]
    fn visit_unit<E: Error>(self) -> Result<(), E> {
        Ok(())
    }
    #[inline]
    fn visit_bool<E: Error>(self, _: bool) -> Result<(), E> {
        Ok(())
    }
    numbers!(visit_u64: u64, visit_i64: i64, visit_u128: u128, visit_i128: i128, visit_f64: f64);
    #[inline]
    fn visit_str<E: Error>(self, text: &str) -> Result<(), E> {
        self.0.text += text.len() as u64;
        Ok(())
    }
    #[inline]
    fn visit_seq<A: SeqAccess<'de>>(self, mut items: A) -> Result<(), A::Error> {
        while items.next_element_seed(Every(self.0))?.is_some() {}
        Ok(())
    }
    #[inline]
    fn visit_map<A: MapAccess<'de>>(self, mut members: A) -> Result<(), A::Error> {
        while members.next_key_seed(Key(self.0))?.is_some() {
            members.next_value_seed(Every(self.0))?;
        }
        Ok(())
    }
}
