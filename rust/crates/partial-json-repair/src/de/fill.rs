//! Fills a type straight from clean input: each value goes to its field as it is read.
//!
//! It answers only what the recovering route would answer the same way and refuses everything else
//! (damage, malformed UTF-8, a lone surrogate, a struct from an array, a repeated field), without
//! saying why: that route then reads the input again and names the failure and its path.

use serde::de::{
    DeserializeSeed, Deserializer, EnumAccess, IgnoredAny, IntoDeserializer, MapAccess, SeqAccess,
    VariantAccess, Visitor, value::StrDeserializer,
};

use super::error::Refused;
use super::number::{Asked, DIGITS, give_what_is_asked, visit_digits, visit_double, visit_exact};
use crate::yy::{
    Kind, ShortNumber,
    on_demand::{Allowed, OnDemand, Text, read_with, starts_clean},
};

/// `None` where the recovering route has to answer.
pub(super) fn fill<'de, T: serde::Deserialize<'de>>(
    input: &'de [u8],
    allowed: Allowed,
) -> Option<T> {
    // Nothing is written into such a text, so the input needs no copy.
    let lone = match crate::converted::lone_text(input) {
        Some(Ok(text)) => T::deserialize(LoneText(Text::Lent(text))).ok(),
        Some(Err(stop)) => fill_lone(input, allowed, stop),
        None => None,
    };
    if lone.is_some() || !starts_clean(input) {
        return lone;
    }
    read_with(input, allowed, |from| {
        T::deserialize(Filling { from, input }).ok()
    })
}

/// Fills `T` from an input that starts as one string, plain ASCII up to `stop`.
#[inline(never)]
fn fill_lone<'de, T: serde::Deserialize<'de>>(
    input: &'de [u8],
    allowed: Allowed,
    stop: usize,
) -> Option<T> {
    match crate::converted::lone_text_from(input, stop, allowed.utf8) {
        Ok(text) => T::deserialize(LoneText(Text::Lent(text))).ok(),
        Err(stop) => read_with(input, allowed, |from| {
            T::deserialize(LoneText(from.text_at_start(stop)?)).ok()
        }),
    }
}

macro_rules! refuse_numbers {
    ($($asked:ident)*) => {$(
        fn $asked<V: Visitor<'de>>(self, _: V) -> Result<V::Value, Refused> {
            Err(Refused)
        }
    )*};
}

/// An input that is one string. Answers each type as [`Filling`] does for one.
struct LoneText<'t, 'de>(Text<'t, 'de>);

impl<'de> Deserializer<'de> for LoneText<'_, 'de> {
    type Error = Refused;

    #[inline]
    fn deserialize_any<V: Visitor<'de>>(self, visitor: V) -> Result<V::Value, Refused> {
        match self.0 {
            Text::Lent(text) => visitor.visit_borrowed_str(text),
            Text::Unescaped(text) => visitor.visit_str(text),
        }
    }

    #[inline]
    fn deserialize_option<V: Visitor<'de>>(self, visitor: V) -> Result<V::Value, Refused> {
        visitor.visit_some(self)
    }

    #[inline]
    fn deserialize_newtype_struct<V: Visitor<'de>>(
        self,
        name: &'static str,
        visitor: V,
    ) -> Result<V::Value, Refused> {
        // Digits asked for as they stand: only [`Filling`] knows what else serves them.
        if name == DIGITS {
            return Err(Refused);
        }
        visitor.visit_newtype_struct(self)
    }

    fn deserialize_enum<V: Visitor<'de>>(
        self,
        _: &'static str,
        _: &'static [&'static str],
        visitor: V,
    ) -> Result<V::Value, Refused> {
        let (Text::Lent(name) | Text::Unescaped(name)) = self.0;
        let name: StrDeserializer<'_, Refused> = name.into_deserializer();
        visitor.visit_enum(name)
    }

    fn deserialize_struct<V: Visitor<'de>>(
        self,
        _: &'static str,
        _: &'static [&'static str],
        _: V,
    ) -> Result<V::Value, Refused> {
        Err(Refused)
    }

    #[inline]
    fn deserialize_ignored_any<V: Visitor<'de>>(self, visitor: V) -> Result<V::Value, Refused> {
        visitor.visit_unit()
    }

    refuse_numbers! {
        deserialize_i8 deserialize_i16 deserialize_i32 deserialize_i64 deserialize_i128 deserialize_u8
        deserialize_u16 deserialize_u32 deserialize_u64 deserialize_u128 deserialize_f32 deserialize_f64
    }

    serde::forward_to_deserialize_any! {
        bool char str string bytes byte_buf identifier unit unit_struct seq tuple tuple_struct map
    }
}

/// The next value of the input.
struct Filling<'r, 't, 'de> {
    from: &'r mut OnDemand<'t, 'de>,
    input: &'de [u8],
}

impl<'t, 'de> Filling<'_, 't, 'de> {
    #[inline]
    fn next(&mut self) -> Filling<'_, 't, 'de> {
        Filling {
            from: self.from,
            input: self.input,
        }
    }

    /// A number for a target that names no float: a whole double arrives as the integer it is, so
    /// `1e2` fills the same field in clean and in damaged input.
    #[inline]
    #[expect(
        clippy::cast_possible_truncation,
        clippy::cast_sign_loss,
        reason = "whole and within 2^53: the casts are exact"
    )]
    fn number<V: Visitor<'de>>(self, asked: Asked, visitor: V) -> Result<V::Value, Refused> {
        const EXACT: f64 = 9_007_199_254_740_992.0;
        let at = self.from.at();
        let double = 'double: {
            if asked != Asked::Text {
                match self.from.short_number() {
                    Some(ShortNumber::Whole {
                        size,
                        negative: false,
                        ..
                    }) => return visitor.visit_u64(size),
                    Some(ShortNumber::Whole { size, .. }) => {
                        return visitor.visit_i64(-size.cast_signed());
                    }
                    Some(ShortNumber::Fraction(double, _)) => break 'double double,
                    None => {}
                }
            }
            let (kind, bits) = self.from.number().ok_or(Refused)?;
            if asked == Asked::Text {
                return spelled(&self.input[at..], asked, visitor);
            }
            match kind {
                Kind::Uint => return visitor.visit_u64(bits),
                Kind::Int => return visitor.visit_i64(bits.cast_signed()),
                _ => f64::from_bits(bits),
            }
        };
        if asked.outgrows(double) {
            return Err(Refused);
        }
        if matches!(asked, Asked::Double | Asked::Single) || crate::number::has_fraction(double) {
            return visitor.visit_f64(double);
        }
        // Past 64 bits a double is what such a type gets, whatever digits stood there.
        if asked == Asked::Anything && double.abs() >= super::number::POW2_64 {
            return visitor.visit_f64(double);
        }
        // Past 2^53 the source may hold digits this double lost, and only its text tells. So it is with
        // a zero (`1e-400`), which matters to whoever takes no double.
        if double.abs() >= EXACT || (double == 0.0 && asked != Asked::Anything) {
            return large(&self.input[at..], double, asked, visitor);
        }
        if double == 0.0 && double.is_sign_negative() {
            return visitor.visit_f64(double);
        }
        if double < 0.0 {
            visitor.visit_i64(double as i64)
        } else {
            visitor.visit_u64(double as u64)
        }
    }

    #[inline]
    fn string<V: Visitor<'de>>(self, visitor: V) -> Result<V::Value, Refused> {
        match self.from.text().ok_or(Refused)? {
            Text::Lent(text) => visitor.visit_borrowed_str(text),
            Text::Unescaped(text) => visitor.visit_str(text),
        }
    }

    /// The items or members up to `close`. Those the visitor leaves are read too: what follows
    /// stands behind them.
    #[inline]
    fn container<T>(
        self,
        close: u8,
        visit: impl FnOnce(&mut Contents<'_, 't, 'de>) -> Result<T, Refused>,
    ) -> Result<T, Refused> {
        self.from.enter().ok_or(Refused)?;
        let mut contents = Contents {
            next: self,
            close,
            first: true,
            ended: false,
            owes_value: false,
        };
        let value = visit(&mut contents)?;
        if contents.ended {
            return Ok(value);
        }
        contents.pass_rest()?;
        Ok(value)
    }

    fn passes(&mut self, word: &[u8; 4]) -> Result<(), Refused> {
        self.from.word(word).then_some(()).ok_or(Refused)
    }
}

/// A number whose double does not say whether it lost something.
#[cold]
fn large<'de, V: Visitor<'de>>(
    from: &[u8],
    double: f64,
    asked: Asked,
    visitor: V,
) -> Result<V::Value, Refused> {
    if double != 0.0
        && let Some(len) = crate::number::lost_integer(from, double)
        && let Some(text) = partial_json_repair_kernels::utf8_text(&from[..len])
    {
        return visit_exact(super::Text::Transient(text), asked, visitor).map_err(|_| Refused);
    }
    let text = token(from)?;
    if crate::number::keeps(text, double) {
        visit_double(double, asked, visitor)
    } else {
        visit_exact(super::Text::Transient(text), asked, visitor)
    }
    .map_err(|_| Refused)
}

/// A number for a type that asked for text.
#[cold]
fn spelled<'de, V: Visitor<'de>>(
    from: &[u8],
    asked: Asked,
    visitor: V,
) -> Result<V::Value, Refused> {
    visit_digits(super::Text::Transient(token(from)?), asked, visitor).map_err(|_| Refused)
}

/// The number `from` starts with.
fn token(from: &[u8]) -> Result<&str, Refused> {
    let digits = |b: &u8| b.is_ascii_digit() || matches!(b, b'-' | b'+' | b'.' | b'e' | b'E');
    let to = from.iter().position(|b| !digits(b)).unwrap_or(from.len());
    partial_json_repair_kernels::utf8_text(&from[..to]).ok_or(Refused)
}

impl<'de> Filling<'_, '_, 'de> {
    /// The value, for a type that asked for `asked`.
    #[inline]
    fn give<V: Visitor<'de>>(mut self, asked: Asked, visitor: V) -> Result<V::Value, Refused> {
        // A field for a number is served by a number, so it carries no code for anything else.
        if asked.is_number() {
            return match self.from.peek() {
                b'-' | b'0'..=b'9' => self.number(asked, visitor),
                _ => Err(Refused),
            };
        }
        match self.from.peek() {
            b'"' => self.string(visitor),
            b'-' | b'0'..=b'9' => self.number(asked, visitor),
            b'{' => self.container(b'}', |members| visitor.visit_map(members)),
            b'[' => self.container(b']', |items| visitor.visit_seq(items)),
            b't' => {
                self.passes(b"true")?;
                visitor.visit_bool(true)
            }
            b'f' if self.from.word_false() => visitor.visit_bool(false),
            b'n' => {
                self.passes(b"null")?;
                visitor.visit_unit()
            }
            _ => Err(Refused),
        }
    }
}

impl<'de> Deserializer<'de> for Filling<'_, '_, 'de> {
    type Error = Refused;

    #[inline]
    fn deserialize_option<V: Visitor<'de>>(mut self, visitor: V) -> Result<V::Value, Refused> {
        if self.from.peek() == b'n' {
            self.passes(b"null")?;
            visitor.visit_none()
        } else {
            visitor.visit_some(self)
        }
    }

    #[inline]
    fn deserialize_newtype_struct<V: Visitor<'de>>(
        self,
        name: &'static str,
        visitor: V,
    ) -> Result<V::Value, Refused> {
        if name == DIGITS {
            return self.give(Asked::Digits, visitor);
        }
        visitor.visit_newtype_struct(self)
    }

    #[inline]
    fn deserialize_struct<V: Visitor<'de>>(
        self,
        _: &'static str,
        _: &'static [&'static str],
        visitor: V,
    ) -> Result<V::Value, Refused> {
        if self.from.peek() != b'{' {
            return Err(Refused);
        }
        self.container(b'}', |members| visitor.visit_map(members))
    }

    fn deserialize_enum<V: Visitor<'de>>(
        self,
        _: &'static str,
        _: &'static [&'static str],
        visitor: V,
    ) -> Result<V::Value, Refused> {
        match self.from.peek() {
            b'"' => {
                let (Text::Lent(name) | Text::Unescaped(name)) = self.from.text().ok_or(Refused)?;
                let name: StrDeserializer<'_, Refused> = name.into_deserializer();
                visitor.visit_enum(name)
            }
            // `{"Name": data}`, and no other member.
            b'{' => self.container(b'}', |members| {
                let value = visitor.visit_enum(&mut *members)?;
                match members.key(core::marker::PhantomData::<IgnoredAny>)? {
                    None => Ok(value),
                    Some(_) => Err(Refused),
                }
            }),
            _ => Err(Refused),
        }
    }

    #[inline]
    fn deserialize_ignored_any<V: Visitor<'de>>(self, visitor: V) -> Result<V::Value, Refused> {
        self.from.skip().ok_or(Refused)?;
        visitor.visit_unit()
    }

    give_what_is_asked!();
    give_what_is_asked! { Text: deserialize_string; }
}

/// What is left of an array or an object.
struct Contents<'r, 't, 'de> {
    next: Filling<'r, 't, 'de>,
    close: u8,
    first: bool,
    ended: bool,
    /// A key was read, and its value was not.
    owes_value: bool,
}

impl<'de> Contents<'_, '_, 'de> {
    #[inline]
    fn follows(&mut self) -> Result<bool, Refused> {
        if self.ended {
            return Ok(false);
        }
        let more = self.next.from.follows(self.close, self.first);
        let more = more.ok_or(Refused)?;
        self.first = false;
        self.ended = !more;
        Ok(more)
    }

    #[inline]
    fn take<S: DeserializeSeed<'de>>(&mut self, seed: S) -> Result<S::Value, Refused> {
        let taken = seed.deserialize(self.next.next());
        if taken.is_err() {
            // A visitor may swallow this and go on, from the middle of a value.
            self.next.from.lose();
        }
        taken
    }

    /// The next item, with its end told by failing to read one: a comma may stand before it, and
    /// asking that ahead of every item would cost every array.
    #[inline]
    fn item<S: DeserializeSeed<'de>>(&mut self, seed: S) -> Result<Option<S::Value>, Refused> {
        if !self.follows()? {
            return Ok(None);
        }
        let mark = self.next.from.mark();
        match seed.deserialize(self.next.next()) {
            Ok(item) => Ok(Some(item)),
            Err(_) if self.next.from.ends_behind_comma(mark, self.close) => {
                self.ended = true;
                Ok(None)
            }
            Err(refused) => {
                self.next.from.lose();
                Err(refused)
            }
        }
    }

    #[inline]
    fn key<S: DeserializeSeed<'de>>(&mut self, seed: S) -> Result<Option<S::Value>, Refused> {
        if !self.follows()? {
            return Ok(None);
        }
        if self.next.from.peek() != b'"' {
            let mark = self.next.from.mark();
            self.ended = self.next.from.ends_behind_comma(mark, self.close);
            return if self.ended { Ok(None) } else { Err(Refused) };
        }
        self.owes_value = true;
        self.take(seed).map(Some)
    }

    #[inline]
    fn value<S: DeserializeSeed<'de>>(&mut self, seed: S) -> Result<S::Value, Refused> {
        self.owes_value = false;
        self.next.from.colon().ok_or(Refused)?;
        self.take(seed)
    }

    fn pass_rest(&mut self) -> Result<(), Refused> {
        if self.owes_value {
            self.value(core::marker::PhantomData::<IgnoredAny>)?;
        }
        let rest = core::marker::PhantomData::<IgnoredAny>;
        if self.close == b'}' {
            while self.key(rest)?.is_some() {
                self.value(rest)?;
            }
        } else {
            while self.item(rest)?.is_some() {}
        }
        Ok(())
    }
}

impl<'de> SeqAccess<'de> for &mut Contents<'_, '_, 'de> {
    type Error = Refused;

    #[inline]
    fn next_element_seed<S: DeserializeSeed<'de>>(
        &mut self,
        seed: S,
    ) -> Result<Option<S::Value>, Refused> {
        self.item(seed)
    }
}

impl<'de> MapAccess<'de> for &mut Contents<'_, '_, 'de> {
    type Error = Refused;

    #[inline]
    fn next_key_seed<S: DeserializeSeed<'de>>(
        &mut self,
        seed: S,
    ) -> Result<Option<S::Value>, Refused> {
        self.key(seed)
    }

    #[inline]
    fn next_value_seed<S: DeserializeSeed<'de>>(&mut self, seed: S) -> Result<S::Value, Refused> {
        self.value(seed)
    }
}

impl<'de> EnumAccess<'de> for &mut Contents<'_, '_, 'de> {
    type Error = Refused;
    type Variant = Self;

    fn variant_seed<S: DeserializeSeed<'de>>(self, seed: S) -> Result<(S::Value, Self), Refused> {
        Ok((self.key(seed)?.ok_or(Refused)?, self))
    }
}

impl<'de> VariantAccess<'de> for &mut Contents<'_, '_, 'de> {
    type Error = Refused;

    fn unit_variant(self) -> Result<(), Refused> {
        Err(Refused)
    }

    fn newtype_variant_seed<S: DeserializeSeed<'de>>(self, seed: S) -> Result<S::Value, Refused> {
        self.value(seed)
    }

    fn tuple_variant<V: Visitor<'de>>(self, _: usize, visitor: V) -> Result<V::Value, Refused> {
        self.next.from.colon().ok_or(Refused)?;
        self.next.next().deserialize_any(visitor)
    }

    fn struct_variant<V: Visitor<'de>>(
        self,
        _: &'static [&'static str],
        visitor: V,
    ) -> Result<V::Value, Refused> {
        self.next.from.colon().ok_or(Refused)?;
        self.next.next().deserialize_any(visitor)
    }
}

#[cfg(test)]
mod tests {
    use super::{Allowed, fill};
    use alloc::{collections::BTreeMap, format, string::String, vec::Vec};
    use serde_json::Value;

    const STRICT: Allowed = Allowed {
        max_depth: 1024,
        utf8: true,
        raw_controls: false,
        trailing_commas: false,
        malformed_unread: false,
    };

    fn strict<'de, T: serde::Deserialize<'de>>(input: &'de str) -> Option<T> {
        fill(input.as_bytes(), STRICT)
    }

    /// Exact: bits, so a zero's sign too.
    #[test]
    fn numbers_are_those_of_serde_json() {
        let numbers: Vec<String> = (0..400)
            .map(|i| format!("-{i}.{:09}e-3", i * 7919))
            .chain(["-0.0", "0", "18446744073709551616", "5e-324", "1e308"].map(String::from))
            .collect();
        let text = format!("[{}]", numbers.join(","));
        let expected: Vec<f64> = serde_json::from_str(&text).unwrap();
        let got: Vec<f64> = strict(&text).unwrap();
        assert_eq!(got.len(), expected.len());
        for (g, e) in got.iter().zip(&expected) {
            assert_eq!(g.to_bits(), e.to_bits(), "{g} against {e}");
        }
    }

    /// A white space in front sends the same text to the reader of everything else.
    #[test]
    fn a_lone_text_fills_every_type_as_the_reader_does() {
        #[derive(Debug, PartialEq, serde::Deserialize)]
        enum Named {
            Plain,
        }
        #[derive(Debug, PartialEq, serde::Deserialize)]
        struct Wrapped(Named);
        #[derive(Debug, PartialEq, serde::Deserialize)]
        struct Record {
            field: Option<String>,
        }
        fn same<'de, T: serde::Deserialize<'de> + PartialEq + core::fmt::Debug>(
            plain: &'de str,
            behind: &'de str,
        ) -> Option<T> {
            let got = strict::<T>(plain);
            assert_eq!(got, strict::<T>(behind), "{plain:?}");
            got
        }
        for text in [
            "\"Plain\"",
            "\"Plain\"\r\n ",
            "\"P\"",
            "\"\"",
            "\"\"\"",
            "\"",
            "\"a",
            "\"a\" x",
            "\"a\"\"",
            "\"it's\"",
            "\"a\\n\"",
            "\"a\tb\"",
            "\"é\"",
            "\"é\"\n",
            "\"é\" x",
            "\"é\"\"",
            "\"é",
            "\"aé it's 語\"",
            "\"é\\n\"",
            "\"é\tb\"",
            "\"17\"",
            "\"1.5\"",
            "\"\\u0050lain\"",
        ] {
            let behind = format!(" {text}");
            same::<String>(text, &behind);
            same::<&str>(text, &behind);
            same::<Option<String>>(text, &behind);
            same::<Option<Named>>(text, &behind);
            same::<Wrapped>(text, &behind);
            same::<char>(text, &behind);
            same::<Value>(text, &behind);
            same::<Record>(text, &behind);
            same::<Vec<String>>(text, &behind);
            same::<BTreeMap<String, String>>(text, &behind);
            same::<u64>(text, &behind);
            same::<f64>(text, &behind);
            same::<bool>(text, &behind);
            same::<()>(text, &behind);
            same::<serde::de::IgnoredAny>(text, &behind)
                .map(drop)
                .unwrap_or_default();
        }
        // Cut inside a letter, and a byte no letter has.
        let unknown = Allowed {
            utf8: false,
            ..STRICT
        };
        for bytes in [&b"\"a\xC3\""[..], b"\"\xC3\xA9\xFF b\""] {
            assert!(fill::<String>(bytes, unknown).is_none(), "{bytes:?}");
        }
        assert_eq!(
            same("\"Plain\"\n", " \"Plain\""),
            Some(Wrapped(Named::Plain))
        );
    }

    #[test]
    fn text_is_lent_where_the_input_spells_it() {
        let input = r#"{"plain":"a b","escaped":"a\nb"}"#;
        let lent: BTreeMap<&str, Value> = strict(input).expect("keys without escapes");
        assert_eq!(lent["escaped"], "a\nb");
        assert!(
            input
                .as_bytes()
                .as_ptr_range()
                .contains(&lent.keys().next().unwrap().as_ptr())
        );
        assert!(strict::<BTreeMap<&str, &str>>(input).is_none());
    }

    /// Digits a double loses, and those it keeps, arrive as the recovering route hands them over.
    #[test]
    fn numbers_of_every_length_are_those_of_the_recovering_route() {
        fn same<T: serde::de::DeserializeOwned + PartialEq + core::fmt::Debug>(text: &str) {
            let parsed = crate::parse(text).expect("clean").value;
            assert_eq!(
                strict::<T>(text),
                T::deserialize(parsed.root()).ok(),
                "{text}"
            );
        }
        for number in [
            "9007199254740992.0",
            "9007199254740993.0",
            "18446744073709551616",
            "18446744073709551617",
            "-9223372036854775809",
            "340282366920938463463374607431768211456",
            "123456789012345678901234567890",
            "123e45",
            "1e22",
            "1e23",
            "-1e300",
        ] {
            for text in [format!("[{number}]"), format!("[ 1.5, {number} , \"é\"]")] {
                same::<Value>(&text);
                same::<Vec<serde::de::IgnoredAny>>(&text);
                same::<Vec<String>>(&text);
                same::<Vec<i128>>(&text);
                same::<Vec<u64>>(&text);
            }
        }
        // At each length where a number goes from one of its readers to the next.
        for sign in ["", "-"] {
            for whole in [
                "0",
                "7",
                "1234567",
                "12345678",
                "12345678901",
                "123456789012",
            ] {
                for rest in ["", ".0", ".5", ".1234567", ".12345678", "e2", ".5e1"] {
                    let text = format!("[{sign}{whole}{rest},{sign}{whole}{rest}]");
                    same::<Value>(&text);
                    same::<Vec<String>>(&text);
                    same::<Vec<i64>>(&text);
                    same::<Vec<u64>>(&text);
                    same::<Vec<i128>>(&text);
                    same::<Vec<f32>>(&text);
                    same::<Vec<f64>>(&text);
                }
            }
        }
    }

    /// What a visitor leaves is read past, and one that swallows a refusal does not get to answer.
    #[test]
    fn a_visitor_that_stops_early_leaves_nothing_behind() {
        struct Firsts(Vec<u64>);
        impl<'de> serde::Deserialize<'de> for Firsts {
            fn deserialize<D: serde::Deserializer<'de>>(from: D) -> Result<Self, D::Error> {
                struct Take;
                impl<'de> serde::de::Visitor<'de> for Take {
                    type Value = Firsts;
                    fn expecting(&self, f: &mut core::fmt::Formatter<'_>) -> core::fmt::Result {
                        f.write_str("numbers")
                    }
                    fn visit_seq<A: serde::de::SeqAccess<'de>>(
                        self,
                        mut items: A,
                    ) -> Result<Firsts, A::Error> {
                        let mut kept = Vec::new();
                        while let Ok(Some(n)) = items.next_element() {
                            kept.push(n);
                            if n == 0 {
                                break;
                            }
                        }
                        Ok(Firsts(kept))
                    }
                }
                from.deserialize_seq(Take)
            }
        }
        let all: Vec<Firsts> = strict(r#"[[1,0,{"a":[2]},"]"],[3 ],[ ]]"#).expect("clean");
        let kept: Vec<_> = all.into_iter().map(|firsts| firsts.0).collect();
        assert_eq!(kept, [alloc::vec![1, 0], alloc::vec![3], alloc::vec![]]);
        assert!(strict::<Vec<Firsts>>("[[1,[2,3],4]]").is_none());
        assert!(
            strict::<Vec<Firsts>>("[[0,\"a\tb\"]]").is_none(),
            "strict in what is left"
        );
        assert!(strict::<Vec<Firsts>>("[[0,tru]]").is_none());
    }

    /// What nobody wants is checked like what is read, however deep and wherever its blocks end.
    #[test]
    fn an_ignored_value_is_checked_and_passed() {
        #[derive(serde::Deserialize, Debug, PartialEq)]
        struct Wanted {
            n: u8,
        }
        let deep = format!("{}1{}", "[{\"a\":".repeat(100), "}]".repeat(100));
        let clean = [
            "-0.5e+3",
            "0",
            "1e999",
            "[]",
            "{ }",
            "[[],[ ],{},\"\"]",
            r#"{"a":[true,false,null,{"b":"]}\"\\"}],"c":"\u00e9 \ud83d\ude00é"}"#,
            &deep,
        ];
        let damaged = [
            "",
            "01",
            "-",
            "1.",
            "1e",
            ".5",
            "tru",
            "nul",
            "fals",
            "[1 2]",
            "[1,]",
            "{\"a\"}",
            "{\"a\":1,}",
            "{a:1}",
            "[1}",
            "\"\\x\"",
            "\"\\u12g4\"",
            "\"a\tb\"",
            "\"a",
            "[",
            "]",
        ];
        for pad in 0..70 {
            let pad = " ".repeat(pad);
            let wrap = |value: &str| format!("{{\"x\":{pad}{value},\"y\":\"{pad}\",\"n\":7}}");
            for value in clean {
                assert_eq!(strict(&wrap(value)), Some(Wanted { n: 7 }), "{value}");
                assert!(
                    serde_json::from_str::<Wanted>(&wrap(value)).is_ok(),
                    "{value}"
                );
            }
            for value in damaged {
                assert_eq!(strict::<Wanted>(&wrap(value)), None, "{value}");
            }
        }
        let cut = &deep[..deep.len() - 1];
        assert!(strict::<serde::de::IgnoredAny>(cut).is_none());
        let shallow = Allowed {
            max_depth: 199,
            ..STRICT
        };
        assert!(fill::<serde::de::IgnoredAny>(deep.as_bytes(), shallow).is_none());
    }

    /// Bytes that are no text cost a lenient read nothing where no field takes them. Whoever counts errors,
    /// asks for a report or is strict hears of them.
    #[test]
    fn malformed_text_nobody_takes_is_an_error_only_where_errors_count() {
        #[derive(serde::Deserialize, Debug, PartialEq)]
        struct Wanted {
            n: u8,
            name: Option<String>,
        }
        let read = |malformed_unread, input: &'static [u8]| {
            let allowed = Allowed {
                utf8: false,
                malformed_unread,
                ..STRICT
            };
            fill::<Wanted>(input, allowed)
        };
        let left = b"{\"x\":\"twelve bytes \xff\",\"n\":7}";
        assert_eq!(read(true, left), Some(Wanted { n: 7, name: None }));
        assert_eq!(read(false, left), None);
        let taken = b"{\"name\":\"twelve bytes \xff\",\"n\":7}";
        let name = Some(format!(
            "twelve bytes {}",
            partial_json_repair_kernels::MALFORMED_CHAR
        ));
        assert_eq!(read(true, taken), None, "recovery replaces the byte");
        let mended = crate::parse_typed::<Wanted>(&taken[..]).unwrap();
        assert_eq!(mended.value.value, Wanted { n: 7, name });
        assert!(crate::AzaJsonParser::default().mends_malformed_untold());
        let counting = crate::AzaJsonParser {
            max_errors: core::num::NonZeroUsize::MIN,
            ..Default::default()
        };
        assert!(!counting.mends_malformed_untold());
        assert!(crate::from_slice::<Wanted>(left).is_err());
    }

    #[test]
    fn what_the_recovering_route_answers_another_way_is_refused() {
        for input in [
            "[1,]",
            "[1] x",
            "{'a':1}",
            "[\"a\tb\"]",
            "[\"\\n\tb\"]",
            "[\"\\ud800\"]",
            "",
            "[tru]",
        ] {
            assert!(strict::<Value>(input).is_none(), "{input:?}");
        }
        assert_eq!(strict::<Vec<u8>>("[1.0, 2e1]"), Some(alloc::vec![1, 20]));
        assert_eq!(strict::<Value>("[\n\t\"a\\tb\"\n]").unwrap()[0], "a\tb");
        let lenient = Allowed {
            utf8: false,
            raw_controls: true,
            trailing_commas: true,
            ..STRICT
        };
        let lent =
            |input: &'static [u8]| fill::<Value>(input, lenient).map(|v| alloc::format!("{v}"));
        assert_eq!(lent(b"[\"a\tb\"]").as_deref(), Some(r#"["a\tb"]"#));
        assert_eq!(lent(b"[\"\xff\"]"), None);
        assert_eq!(
            lent(b"[[1 , ], {\"a\":[2,],\n} , ]").as_deref(),
            Some(r#"[[1],{"a":[2]}]"#)
        );
        for damaged in [
            "[,]",
            "{,}",
            "[1,,]",
            "[1,}",
            "[[1],",
            "{\"a\":1,]",
            "{\"a\",}",
        ] {
            assert_eq!(lent(damaged.as_bytes()), None, "{damaged}");
        }
        assert_eq!(fill::<Vec<u8>>(b"[1,\"2\"]", lenient), None);
    }
}
