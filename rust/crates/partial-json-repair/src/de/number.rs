//! How a number reaches the type that asked for it. Every reader passes on what was asked, and only
//! the functions here decide: a reader that decided for itself gave a number as text to a type that
//! had asked for nothing.

use alloc::format;

use serde::de::{self, Deserializer, Unexpected, Visitor};

use super::error::{AzaJsonConversionFailure, Refused, Unfit};
use super::text::Text;

/// What a type said it wants. It decides nothing but the numbers a double or 64 bits cannot hold.
#[derive(Clone, Copy, PartialEq, Eq)]
pub(super) enum Asked {
    /// Nothing in particular (`serde_json::Value`, a flattened field).
    Anything,
    /// A double, so the nearest one is the answer whatever the source spelled.
    Double,
    /// The same as an `f32`, where a larger double would become infinity.
    Single,
    /// An integer of any width.
    Integer,
    /// A text, which holds every digit.
    Text,
    /// A value of ours, which holds every digit and still knows a number from a text ([`ask`]).
    Digits,
}

impl Asked {
    /// Whether nothing but a number serves the type.
    #[inline(always)]
    pub(super) fn is_number(self) -> bool {
        matches!(self, Self::Integer | Self::Double | Self::Single)
    }

    /// Whether a finite `double` would reach the type as infinity.
    #[inline(always)]
    pub(super) fn outgrows(self, double: f64) -> bool {
        // Half a step past `f32::MAX`, where rounding turns upwards.
        const ROUNDS_UP: f64 = 3.402_823_567_797_336_6e38;
        self == Self::Single && double.abs() >= ROUNDS_UP && double.is_finite()
    }
}

/// Writes a reader's `deserialize_*` calls that only differ in what they ask for, each as
/// `self.give(asked, visitor)`. One reader has its own `deserialize_string`, so each names that one.
macro_rules! give_what_is_asked {
    () => {
        $crate::de::number::give_what_is_asked! {
            Anything: deserialize_any deserialize_bool deserialize_char deserialize_unit
                deserialize_seq deserialize_map deserialize_identifier;
            Double: deserialize_f64;
            Single: deserialize_f32;
            Integer: deserialize_i8 deserialize_i16 deserialize_i32 deserialize_i64
                deserialize_i128 deserialize_u8 deserialize_u16 deserialize_u32 deserialize_u64
                deserialize_u128;
            Text: deserialize_str deserialize_bytes deserialize_byte_buf;
        }

        #[inline]
        fn deserialize_unit_struct<V: serde::de::Visitor<'de>>(
            self,
            _: &'static str,
            visitor: V,
        ) -> Result<V::Value, Self::Error> {
            self.give($crate::de::number::Asked::Anything, visitor)
        }

        #[inline]
        fn deserialize_tuple<V: serde::de::Visitor<'de>>(
            self,
            _: usize,
            visitor: V,
        ) -> Result<V::Value, Self::Error> {
            self.give($crate::de::number::Asked::Anything, visitor)
        }

        #[inline]
        fn deserialize_tuple_struct<V: serde::de::Visitor<'de>>(
            self,
            _: &'static str,
            _: usize,
            visitor: V,
        ) -> Result<V::Value, Self::Error> {
            self.give($crate::de::number::Asked::Anything, visitor)
        }
    };
    ($($asked:ident: $($method:ident)*;)*) => {$($(
        #[inline]
        fn $method<V: serde::de::Visitor<'de>>(self, visitor: V) -> Result<V::Value, Self::Error> {
            self.give($crate::de::number::Asked::$asked, visitor)
        }
    )*)*};
}
pub(super) use give_what_is_asked;

/// The newtype name a value of ours asks for its digits under.
pub(super) const DIGITS: &str = "$partial_json_repair::digits";

/// Reads any value into `visitor`. A reader of ours gives it a number whose digits nothing else holds
/// as `visit_bytes`, which no JSON value arrives as otherwise.
///
/// A foreign format may give a newtype name a meaning (RON writes one), so only a reader of ours is
/// asked by name. Its error type tells it apart, also behind a deserializer that wraps ours.
pub(crate) fn ask<'de, D: Deserializer<'de>, V: Visitor<'de>>(
    deserializer: D,
    visitor: V,
) -> Result<V::Value, D::Error> {
    if gives_digits::<D::Error>() {
        deserializer.deserialize_newtype_struct(DIGITS, visitor)
    } else {
        deserializer.deserialize_any(visitor)
    }
}

/// Whether a reader failing with `E` is ours.
pub(crate) fn gives_digits<E>() -> bool {
    use core::any::type_name;
    let error = type_name::<E>();
    error == type_name::<Unfit<'_>>()
        || error == type_name::<Refused>()
        || error == type_name::<AzaJsonConversionFailure<'_>>()
}

/// Exactly `2^64`. `u64::MAX as f64` rounds UP to this, so a bound written from `u64::MAX` would
/// admit `2^64` itself and the saturating cast would then answer `u64::MAX` — a silently wrong
/// number. The literal is exact in a double, so the comparison below is exact.
pub(super) const POW2_64: f64 = 18_446_744_073_709_551_616.0;
/// `-2^63`, exact in a double, so the cast it guards is exact too.
const I64_MIN: f64 = -9_223_372_036_854_775_808.0;
/// `2^128`, exact as well.
const POW2_128: f64 = POW2_64 * POW2_64;

/// A double, handed to the widest visitor that loses nothing.
///
/// JSON spells `1` and `1.0` as the same double, so a `u32` field must accept the first — visiting
/// every number as `f64` would reject it, because Serde's integer visitors refuse a float. The
/// reverse costs nothing: Serde's float impls accept integer visits. Negative zero is excluded from
/// the integer path because `0u64` would drop the sign the parser was careful to keep.
pub(super) fn visit_double<'de, V: Visitor<'de>>(
    n: f64,
    asked: Asked,
    visitor: V,
) -> Result<V::Value, Unfit<'de>> {
    // `%` is the only integrality test `core` has: `fract` and `trunc` are `std`, and the tidier
    // `n as u64 as f64 == n` is WRONG at the boundary — the cast saturates, so `2^64` round-trips
    // through `u64::MAX` and passes. Hence the explicit bounds below rather than a cast round trip.
    if n.is_finite() && n % 1.0 == 0.0 {
        if !n.is_sign_negative() && n < POW2_64 {
            return visitor.visit_u64(n as u64);
        }
        if (I64_MIN..0.0).contains(&n) {
            return visitor.visit_i64(n as i64);
        }
        if asked == Asked::Integer && (-POW2_128..POW2_128).contains(&n) {
            return visit_whole(n < 0.0, n.abs() as u128, asked, visitor);
        }
    }
    if asked.outgrows(n) {
        return Err(out_of_range(&n));
    }
    visitor.visit_f64(n)
}

/// A number whose reader did not say whether a double holds it: `number::proven` is the one owner
/// of that verdict.
#[inline(never)]
pub(super) fn visit_digits<'de, V: Visitor<'de>>(
    digits: Text<'_, 'de>,
    asked: Asked,
    visitor: V,
) -> Result<V::Value, Unfit<'de>> {
    match crate::number::proven(digits.as_str()) {
        crate::value::AzaJsonNumber::Double(double) => visit_double(double, asked, visitor),
        crate::value::AzaJsonNumber::Exact(_) => visit_exact(digits, asked, visitor),
    }
}

/// A number kept as its digits, because a double would change it or the caller asked for all of them.
///
/// A type that can hold the digits gets them. An integer gets the number or an error, never a rounded
/// one. Everybody else asked for a number and gets the nearest double, as `serde_json` gives it: its
/// digits as a text would be a value of another kind. No double is near `1e400`, so that is refused.
pub(super) fn visit_exact<'de, V: Visitor<'de>>(
    text: Text<'_, 'de>,
    asked: Asked,
    visitor: V,
) -> Result<V::Value, Unfit<'de>> {
    match asked {
        Asked::Text => return text.deserialize_any(visitor),
        Asked::Digits => return visitor.visit_bytes(text.as_str().as_bytes()),
        Asked::Integer | Asked::Double | Asked::Single | Asked::Anything => {}
    }
    let digits = text.as_str();
    if let Some((negative, magnitude)) = crate::number::whole(digits) {
        return visit_whole(negative, magnitude, asked, visitor);
    }
    match digits.parse::<f64>() {
        _ if asked == Asked::Integer => Err(de::Error::invalid_value(
            Unexpected::Other(&format!("number `{digits}`")),
            &visitor,
        )),
        Ok(double) if double.is_finite() && !asked.outgrows(double) => visitor.visit_f64(double),
        _ => Err(out_of_range(&digits)),
    }
}

#[cold]
fn out_of_range<'de>(number: &dyn core::fmt::Display) -> Unfit<'de> {
    Unfit::refuse(format!(
        "number `{number}` is out of range; a `String` or an `AzaJsonDocument` holds its digits"
    ))
}

/// A whole number, to the NARROWEST integer that holds it, because Serde's integer impls WIDEN but
/// never NARROW: a `u64` field handed `visit_i128(u64::MAX)` answers `invalid type`, it does not
/// range-check. Past 64 bits only a type that asked for an integer takes one.
fn visit_whole<'de, V: Visitor<'de>>(
    negative: bool,
    magnitude: u128,
    asked: Asked,
    visitor: V,
) -> Result<V::Value, Unfit<'de>> {
    let integer = asked == Asked::Integer;
    if let (false, Ok(n)) = (negative, u64::try_from(magnitude)) {
        return visitor.visit_u64(n);
    }
    // No integer holds the sign of `-0`.
    if negative && (integer || magnitude != 0) {
        let signed = 0_i128.checked_sub_unsigned(magnitude);
        if let Some(n) = signed.and_then(|n| i64::try_from(n).ok()) {
            return visitor.visit_i64(n);
        }
        if let (true, Some(n)) = (integer, signed) {
            return visitor.visit_i128(n);
        }
    } else if integer {
        return visitor.visit_u128(magnitude);
    }
    #[expect(
        clippy::cast_precision_loss,
        reason = "the nearest double is the answer"
    )]
    let double = magnitude as f64;
    visitor.visit_f64(if negative { -double } else { double })
}
