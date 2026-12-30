//! Turns a recovered [`AzaJson`] into an application type, checking it on the way.
//!
//! `HLD.md` rules Serde optional and rules the recovery core free of required third-party
//! dependencies, so the whole module sits behind the `serde` feature and nothing above it knows it
//! exists.
//!
//! **Why not re-parse the repaired text with `serde_json` instead?** That route loses exactly what
//! this package exists to keep. [`crate::stringify()`] writes an exact number as the digits the source
//! spelled, which `serde_json` reads back rounded; a string holding an unpaired surrogate has no
//! round trip through any `&str` reader; and `undefined`, `NaN` and the infinities have no JSON text
//! at all. Reading the VALUE skips the text, so an exact integer reaches an `i128` field with its
//! digits intact and a lone surrogate becomes `MALFORMED_BYTE` with its path listed, never a silent
//! replacement.
//!
//! **Why not deserialize straight off the scan, with no `AzaJson` in between?** `docs/API.md` permits
//! that only if it preserves the same repair, duplicate-key and refusal semantics — and it cannot.
//! Recovery RETRACTS: a member already placed is withdrawn when later bytes reveal what the damage
//! was. A visitor already handed that member cannot be asked to give it back.

use crate::AzaJsonDocument;
use alloc::format;
use alloc::string::{String, ToString};
use alloc::vec::Vec;
use core::fmt;

use serde::de::{
    self, DeserializeSeed, Deserializer, EnumAccess, MapAccess, SeqAccess, Unexpected,
    VariantAccess, Visitor,
};
use serde::forward_to_deserialize_any;

use crate::report::{AzaJsonPathStep, AzaJsonSourcePath};
use crate::value::{AzaJson, AzaJsonItems, AzaJsonMembers, AzaJsonNumber, AzaJsonString};

#[cfg(feature = "std")]
mod read;
#[cfg(feature = "std")]
pub use read::from_reader;

#[cfg(feature = "schema")]
mod project;

mod error;
mod fill;
mod yy;
pub use error::AzaJsonConversionFailure;
use error::Unfit;
mod text;
use text::{BorrowText, SourceText, Text, ValueText};

impl<'d> crate::AzaJsonDocument<'d> {
    /// Converts the document's value into `T`, exactly as [`AzaJson::deserialize`] does.
    ///
    /// # Errors
    ///
    /// [`AzaJsonConversionFailure`] when the value does not fit the type.
    pub fn deserialize<'a, T: serde::Deserialize<'a>>(
        &'a self,
    ) -> Result<AzaJsonConverted<'a, T>, AzaJsonConversionFailure<'a>>
    where
        'd: 'a,
    {
        self.root().deserialize()
    }
}

impl<'a> AzaJson<'a> {
    /// Converts this recovered value into an application type, checking it.
    ///
    /// The borrow is the value's own lifetime, so `&str` fields borrow straight out of the source
    /// with no copy — the same reason the recovered value borrows in the first place. Detach the
    /// document with [`crate::AzaJsonDocument::into_owned`] first if the target must outlive the input.
    ///
    /// A number kept exact reaches the narrowest integer that holds it, and arrives as its digits
    /// otherwise, so a field declared `String` receives `1e400` unrounded rather than infinity.
    ///
    /// A recursive target (`serde_json::Value`, a tree type) recurses on the native stack once per
    /// nesting level, in its own `Deserialize`, which no deserializer can make iterative. The
    /// parser's `max_depth` cut bounds that depth; the default fits a spawned thread's stack. Raise
    /// it only together with the stack of the thread that converts.
    ///
    /// # Errors
    ///
    /// [`AzaJsonConversionFailure`] when the document does not fit the type: a wrong shape, a missing
    /// field, an out-of-range number, a value JSON never had — `undefined`, `NaN`, an infinity — or
    /// two keys that become one once unpaired surrogates are replaced. An unpaired surrogate alone
    /// becomes `MALFORMED_BYTE`, listed in [`AzaJsonConverted::replaced`].
    pub fn deserialize<T: serde::Deserialize<'a>>(
        self,
    ) -> Result<AzaJsonConverted<'a, T>, AzaJsonConversionFailure<'a>> {
        // Try strict conversion first to avoid a full surrogate walk on ordinary input.
        // Only a surrogate refusal triggers the checked replacement pass.
        match decode(self.clone(), false, ValueText).map_err(Unfit::told) {
            Err(failure) if failure.message == LONE_SURROGATE => {
                let replaced = lone_surrogates(self.clone())?;
                let value = T::deserialize(Node {
                    value: self,
                    lossy: true,
                    resolve: true,
                    text: ValueText,
                })
                .map_err(Unfit::told)?;
                Ok(AzaJsonConverted { value, replaced })
            }
            converted => converted.map(|value| AzaJsonConverted {
                value,
                replaced: Vec::new(),
            }),
        }
    }
}

/// A converted value and every place an unpaired surrogate became `MALFORMED_BYTE`.
///
/// Rust has no string type that holds an unpaired surrogate, so a `String` field receives `MALFORMED_BYTE`
/// for it. Listing each path keeps the conversion checked (the HLD rule for host types that cannot
/// hold the value): a caller that must not lose one reads `replaced`, or uses the strict door,
/// `T::deserialize(value)`, which refuses instead.
#[derive(Clone, Debug, PartialEq)]
pub struct AzaJsonConverted<'a, T> {
    /// The application value.
    pub value: T,
    /// Paths of the strings and keys that held an unpaired surrogate, in document order; empty
    /// when `T` asked for none of them. A key's path is its object's path plus the key.
    pub replaced: Vec<AzaJsonSourcePath<'a>>,
}

/// Converts a typed call's recovered value, which the call drops afterwards: only text that is
/// `input` may be lent to `T` (see [`SourceText`]); `None` when the input buffer is gone too.
pub(crate) fn convert_source<'source, T: de::Deserialize<'source>>(
    value: AzaJson<'_>,
    input: Option<crate::AzaJsonInput<'source>>,
    copy_base: Option<usize>,
    replace: bool,
) -> Result<AzaJsonConverted<'static, T>, AzaJsonConversionFailure<'static>> {
    // Share the same serde walk as a held value; only which string storage may be lent changes.
    let text = SourceText(input, copy_base);
    let converted =
        decode::<T, _>(value.clone(), false, text).map_err(|failure| failure.told().into_owned());
    match converted {
        Err(failure) if replace && failure.message == LONE_SURROGATE => {
            let replaced = lone_surrogates(value.clone())
                .map_err(AzaJsonConversionFailure::into_owned)?
                .into_iter()
                .map(|path| path.into_iter().map(AzaJsonPathStep::into_owned).collect())
                .collect();
            let value =
                decode::<T, _>(value, true, text).map_err(|failure| failure.told().into_owned())?;
            Ok(AzaJsonConverted { value, replaced })
        }
        other => other.map(|value| AzaJsonConverted {
            value,
            replaced: Vec::new(),
        }),
    }
}

/// `T` from `value` with repeated keys passed through, redone with one member per key only when
/// `T` refused a repeat (`visit_object` says why). A refusal the redo cannot cure (two aliases of
/// one field) returns from the redo unchanged.
fn decode<'v, 'de, T: de::Deserialize<'de>, B: BorrowText<'v, 'de>>(
    value: AzaJson<'v>,
    lossy: bool,
    text: B,
) -> Result<T, Unfit<'de>> {
    let node = |resolve| Node {
        value: value.clone(),
        lossy,
        resolve,
        text,
    };
    match T::deserialize(node(false)) {
        Err(failure) if failure.0.message.starts_with(error::DUPLICATE_FIELD) => {
            T::deserialize(node(true))
        }
        other => other,
    }
}

/// Every string and key holding an unpaired surrogate, by path.
///
/// Iterative, with one path pushed and popped as the walk moves, so it is linear in the value and
/// copies a path only for a hit. A key collision after replacement fails: two members would merge
/// into one, which changes the value, and that is worse than a refusal.
fn lone_surrogates<'a>(
    root: AzaJson<'a>,
) -> Result<Vec<AzaJsonSourcePath<'a>>, AzaJsonConversionFailure<'a>> {
    enum Level<'a> {
        Items(core::iter::Enumerate<AzaJsonItems<'a>>),
        Members(AzaJsonMembers<'a>),
    }
    let lone = |s: &AzaJsonString<'_>| match s {
        AzaJsonString::Wtf8(_) => true,
        AzaJsonString::Text(_) => false,
    };
    let mut found = Vec::new();
    let mut path: AzaJsonSourcePath<'a> = Vec::new();
    let mut levels: Vec<Level<'a>> = Vec::new();
    let mut next = Some(root);
    loop {
        if let Some(value) = next.take() {
            let container = value.is_container();
            match value {
                AzaJson::String(s) if lone(&s) => found.push(path.clone()),
                AzaJson::Array(items) => levels.push(Level::Items(items.iter().enumerate())),
                AzaJson::Object(object) => {
                    let entries = object.members();
                    if entries.clone().any(|(key, _)| lone(&key)) {
                        let mut texts: Vec<(String, usize, AzaJsonString<'_>)> = entries
                            .clone()
                            .enumerate()
                            .map(|(at, (key, _))| (host_text_lossy(&key), at, key))
                            .collect();
                        texts.sort();
                        if let Some(pair) = texts.windows(2).find(|pair| pair[0].0 == pair[1].0) {
                            let (first, second) = (&pair[0].2, &pair[1].2);
                            let mut failure = AzaJsonConversionFailure::refuse(format!(
                                "keys {first:?} and {second:?} both become {:?} once unpaired \
                                 surrogates are replaced, which would merge two members",
                                pair[0].0
                            ));
                            failure.path = path.clone();
                            return Err(failure);
                        }
                    }
                    levels.push(Level::Members(entries));
                }
                _ => {}
            }
            if !container {
                path.pop();
            }
            continue;
        }
        let Some(level) = levels.last_mut() else {
            return Ok(found);
        };
        match level {
            Level::Items(items) => match items.next() {
                Some((at, item)) => {
                    path.push(AzaJsonPathStep::Index(at));
                    next = Some(item);
                }
                None => {
                    levels.pop();
                    path.pop();
                }
            },
            Level::Members(members) => match members.next() {
                Some((key, member)) => {
                    path.push(AzaJsonPathStep::Key(key.clone()));
                    if lone(&key) {
                        found.push(path.clone());
                    }
                    next = Some(member);
                }
                None => {
                    levels.pop();
                    path.pop();
                }
            },
        }
    }
}

/// One value under conversion, and whether an unpaired surrogate becomes `MALFORMED_BYTE`.
///
/// `lossy` is set only on the second pass of [`AzaJson::deserialize`], after a walk has listed
/// every replacement, so a replacement is never silent. The serde-native door
/// (`T::deserialize(&value)`) stays strict and refuses.
#[derive(Clone)]
struct Node<'v, B = ValueText> {
    value: AzaJson<'v>,
    lossy: bool,
    resolve: bool,
    text: B,
}

/// The value itself is the deserializer: nothing is copied and no intermediate tree is built.
/// Strict: an unpaired surrogate is refused, as Serde-native callers expect of a host string.
impl<'de> Deserializer<'de> for AzaJson<'de> {
    type Error = AzaJsonConversionFailure<'de>;

    fn deserialize_any<V: Visitor<'de>>(self, visitor: V) -> Result<V::Value, Self::Error> {
        Node::strict(self)
            .deserialize_any(visitor)
            .map_err(Unfit::told)
    }

    fn deserialize_option<V: Visitor<'de>>(self, visitor: V) -> Result<V::Value, Self::Error> {
        Node::strict(self)
            .deserialize_option(visitor)
            .map_err(Unfit::told)
    }

    fn deserialize_newtype_struct<V: Visitor<'de>>(
        self,
        name: &'static str,
        visitor: V,
    ) -> Result<V::Value, Self::Error> {
        Node::strict(self)
            .deserialize_newtype_struct(name, visitor)
            .map_err(Unfit::told)
    }

    fn deserialize_enum<V: Visitor<'de>>(
        self,
        name: &'static str,
        variants: &'static [&'static str],
        visitor: V,
    ) -> Result<V::Value, Self::Error> {
        Node::strict(self)
            .deserialize_enum(name, variants, visitor)
            .map_err(Unfit::told)
    }

    fn deserialize_struct<V: Visitor<'de>>(
        self,
        name: &'static str,
        fields: &'static [&'static str],
        visitor: V,
    ) -> Result<V::Value, Self::Error> {
        Node::strict(self)
            .deserialize_struct(name, fields, visitor)
            .map_err(Unfit::told)
    }

    forward_to_deserialize_any! {
        bool i8 i16 i32 i64 i128 u8 u16 u32 u64 u128 f32 f64 char str string
        bytes byte_buf unit unit_struct seq tuple tuple_struct map
        identifier
    }

    /// Nobody asked for it, so nothing in it is looked at.
    fn deserialize_ignored_any<V: Visitor<'de>>(self, visitor: V) -> Result<V::Value, Self::Error> {
        visitor.visit_unit()
    }
}

impl<'de> Node<'de> {
    const fn strict(value: AzaJson<'de>) -> Self {
        Self {
            value,
            lossy: false,
            resolve: true,
            text: ValueText,
        }
    }
}

impl<'v, 'de, B: BorrowText<'v, 'de>> Deserializer<'de> for Node<'v, B> {
    type Error = Unfit<'de>;

    fn deserialize_any<V: Visitor<'de>>(self, visitor: V) -> Result<V::Value, Self::Error> {
        // Such a document converts on its own values, unless what no Rust string holds is replaced.
        if !self.lossy {
            let Self { resolve, text, .. } = self;
            match self.value {
                AzaJson::Array(crate::value::AzaJsonArray(crate::document::view::Items::Yy(
                    doc,
                    at,
                    _,
                    reads,
                ))) => {
                    let list = yy::Yy {
                        doc,
                        at,
                        reads,
                        resolve,
                        text,
                    };
                    return yy::visit_items(list, visitor);
                }
                AzaJson::Object(crate::value::AzaJsonObject(
                    crate::document::view::Members::Yy(doc, at, _, reads),
                )) => {
                    let object = yy::Yy {
                        doc,
                        at,
                        reads,
                        resolve,
                        text,
                    };
                    return yy::visit_pairs(object, visitor);
                }
                _ => {}
            }
        }
        match self.value {
            AzaJson::Null => visitor.visit_unit(),
            AzaJson::Bool(b) => visitor.visit_bool(b),
            AzaJson::Number(AzaJsonNumber::Double(n)) => visit_double(n, visitor),
            AzaJson::Number(AzaJsonNumber::Exact(text)) => {
                visit_exact(text::text(self.text, &text), visitor)
            }
            AzaJson::String(s) => text_value(&s, self.lossy, self.text)?.deserialize_any(visitor),
            AzaJson::Array(items) => visitor.visit_seq(Elements {
                iter: items.iter(),
                at: 0,
                lossy: self.lossy,
                resolve: self.resolve,
                text: self.text,
            }),
            AzaJson::Object(object) => {
                visit_object(object, self.lossy, self.resolve, self.text, visitor)
            }
            // Reachable only under `allow_javascript`, and only `Option` has anywhere to put it —
            // which `deserialize_option` below handles. Anywhere else it is a real mismatch.
            AzaJson::Undefined => Err(de::Error::invalid_type(unexpected(&self.value), &visitor)),
        }
    }

    /// `null` and `undefined` are both absence here. JavaScript distinguishes them and so does
    /// [`AzaJson`]; `Option` has one empty case, and mapping either onto `Some` would hand the caller
    /// a value the document did not contain.
    fn deserialize_option<V: Visitor<'de>>(self, visitor: V) -> Result<V::Value, Self::Error> {
        match self.value {
            AzaJson::Null | AzaJson::Undefined => visitor.visit_none(),
            _ => visitor.visit_some(self),
        }
    }

    /// A newtype adds no JSON structure, so it reads whatever it wraps.
    fn deserialize_newtype_struct<V: Visitor<'de>>(
        self,
        _name: &'static str,
        visitor: V,
    ) -> Result<V::Value, Self::Error> {
        visitor.visit_newtype_struct(self)
    }

    /// Externally tagged enums — the shape `serde_json` writes and therefore the shape a model
    /// imitating JSON produces: a bare string for a unit variant, a one-member object otherwise.
    fn deserialize_enum<V: Visitor<'de>>(
        self,
        _name: &'static str,
        _variants: &'static [&'static str],
        visitor: V,
    ) -> Result<V::Value, Self::Error> {
        match self.value {
            AzaJson::String(tag) => visitor.visit_enum(Variant {
                tag,
                value: None,
                lossy: self.lossy,
                resolve: self.resolve,
                text: self.text,
            }),
            AzaJson::Object(object) => {
                let mut members = object.members();
                match (members.next(), members.next()) {
                    (Some((tag, value)), None) => visitor.visit_enum(Variant {
                        tag,
                        value: Some(value),
                        lossy: self.lossy,
                        resolve: self.resolve,
                        text: self.text,
                    }),
                    _ => Err(Unfit::refuse(format!(
                        "expected one member naming the variant, found {}",
                        object.len()
                    ))),
                }
            }
            other => Err(de::Error::invalid_type(unexpected(&other), &visitor)),
        }
    }

    forward_to_deserialize_any! {
        bool i8 i16 i32 i64 i128 u8 u16 u32 u64 u128 f32 f64 char str string
        bytes byte_buf unit unit_struct seq tuple tuple_struct map
        identifier
    }

    /// Nobody asked for it, so nothing in it is looked at.
    fn deserialize_ignored_any<V: Visitor<'de>>(self, visitor: V) -> Result<V::Value, Self::Error> {
        visitor.visit_unit()
    }

    /// A struct reads only an object. Serde's derive also accepts a sequence, filling fields by
    /// position, so a model that wrote `[10, 20]` where `{x, y}` belongs would land values in fields
    /// the document never named: a wrong value that looks right. `serde_json` accepts it; this does
    /// not.
    fn deserialize_struct<V: Visitor<'de>>(
        self,
        _name: &'static str,
        _fields: &'static [&'static str],
        visitor: V,
    ) -> Result<V::Value, Self::Error> {
        match self.value {
            AzaJson::Array(_) => Err(de::Error::invalid_type(unexpected(&self.value), &visitor)),
            _ => self.deserialize_any(visitor),
        }
    }
}

/// Exactly `2^64`. `u64::MAX as f64` rounds UP to this, so a bound written from `u64::MAX` would
/// admit `2^64` itself and the saturating cast would then answer `u64::MAX` — a silently wrong
/// number. The literal is exact in a double, so the comparison below is exact.
const POW2_64: f64 = 18_446_744_073_709_551_616.0;
/// `-2^63`, exact in a double, so the cast it guards is exact too.
const I64_MIN: f64 = -9_223_372_036_854_775_808.0;

/// A double, handed to the widest visitor that loses nothing.
///
/// JSON spells `1` and `1.0` as the same double, so a `u32` field must accept the first — visiting
/// every number as `f64` would reject it, because Serde's integer visitors refuse a float. The
/// reverse costs nothing: Serde's float impls accept integer visits. Negative zero is excluded from
/// the integer path because `0u64` would drop the sign the parser was careful to keep.
fn visit_double<'de, V: Visitor<'de>>(n: f64, visitor: V) -> Result<V::Value, Unfit<'de>> {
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
    }
    visitor.visit_f64(n)
}

/// A number kept exact because a double would change it.
///
/// It reaches the NARROWEST integer that holds it and otherwise arrives as the digits themselves. It
/// is never handed to a float visitor: rounding here would undo the one decision that made the value
/// exact, so `1e400` fits a `String` field and refuses an `f64` one rather than becoming infinity.
///
/// Narrowest, not widest, because Serde's integer impls WIDEN but never NARROW. MEASURED against
/// serde 1.0.229: a `u64` field handed `visit_i128(u64::MAX)` answers `invalid type: integer … as
/// i128, expected u64` — it does not range-check. Reaching for `i128` first would therefore refuse
/// every exact number that fits an ordinary field, which is most of them.
fn visit_exact<'de, V: Visitor<'de>>(
    text: Text<'_, 'de>,
    visitor: V,
) -> Result<V::Value, Unfit<'de>> {
    let (negative, digits) = match text.as_str().strip_prefix('-') {
        Some(digits) => (true, digits),
        None => (false, text.as_str()),
    };
    // No 128-bit integer has more digits, so a longer one is not read to find out.
    let magnitude = (digits.trim_start_matches('0').len() <= 39
        && digits.bytes().all(|b| b.is_ascii_digit()))
    .then(|| digits.parse::<u128>().ok())
    .flatten();
    let Some(magnitude) = magnitude else {
        return text.deserialize_any(visitor);
    };
    let signed = if negative {
        0_i128.checked_sub_unsigned(magnitude)
    } else {
        i128::try_from(magnitude).ok()
    };
    match signed {
        Some(n) => match (i64::try_from(n), u64::try_from(n)) {
            (Ok(n), _) => visitor.visit_i64(n),
            (_, Ok(n)) => visitor.visit_u64(n),
            _ => visitor.visit_i128(n),
        },
        None if negative => text.deserialize_any(visitor),
        None => visitor.visit_u128(magnitude),
    }
}

/// Borrow UTF-8 strings; convert UTF-16 only when the requested host string can represent it.
///
/// The borrow policy distinguishes a caller-held value from a temporary typed-call tree; only the
/// former can lend strings that decoding allocated.
///
/// UTF-16 requires an owned conversion. An unpaired surrogate is refused by name unless `lossy`,
/// which [`AzaJson::deserialize`] sets only after listing every replacement.
fn text_value<'x, 'v: 'x, 'de, B: BorrowText<'v, 'de>>(
    text: &'x AzaJsonString<'v>,
    lossy: bool,
    borrowing: B,
) -> Result<Text<'x, 'de>, Unfit<'de>> {
    match text {
        AzaJsonString::Text(t) => Ok(text::text(borrowing, t)),
        // `Wtf8` holds a lone surrogate, so only the lossy conversion has a Rust string for it.
        AzaJsonString::Wtf8(_) if lossy => Ok(Text::Owned(text.lossy_text().into_owned())),
        AzaJsonString::Wtf8(_) => Err(lone_surrogate()),
    }
}

/// UTF-16 as a host string: `MALFORMED_BYTE` for each unpaired surrogate when `lossy`, else the refusal.
/// The one refusal with no Serde equivalent: Rust has no string type that holds the value.
fn lone_surrogate<'a>() -> Unfit<'a> {
    Unfit::refuse(LONE_SURROGATE.to_string())
}

/// The refusal's message, which [`AzaJson::deserialize`] also reads to know when to replace.
const LONE_SURROGATE: &str =
    "string holds an unpaired surrogate, which no Rust string type can carry";

/// How a value describes itself when it is the wrong one, so Serde's message names what it found.
fn unexpected<'x>(value: &'x AzaJson<'_>) -> Unexpected<'x> {
    match value {
        AzaJson::Null => Unexpected::Unit,
        AzaJson::Undefined => Unexpected::Other("undefined"),
        AzaJson::Bool(b) => Unexpected::Bool(*b),
        AzaJson::Number(AzaJsonNumber::Double(n)) => Unexpected::Float(*n),
        AzaJson::Number(AzaJsonNumber::Exact(text)) => Unexpected::Other(text),
        AzaJson::String(AzaJsonString::Text(t)) => Unexpected::Str(t),
        AzaJson::String(AzaJsonString::Wtf8(_)) => {
            Unexpected::Other("string with a lone surrogate")
        }
        AzaJson::Array(_) => Unexpected::Seq,
        AzaJson::Object(_) => Unexpected::Map,
    }
}

/// An object key or an enum tag. Both are strings, so Serde's own string deserializer serves both —
/// it already routes `deserialize_enum` to a unit variant, which a hand-written one would have to
/// reimplement. Only the surrogate refusal is ours.
///
/// A key type asking for an integer or a bool (`HashMap<u32, _>`, as `serde_json` allows) gets one
/// only from its canonical spelling: `"42"` and `"true"`, never `"042"`, `"+42"` or `"4.2e1"`. Two
/// different JSON keys therefore never become one map key, which inferring numbers loosely would do.
fn tag<'v, 'de, B: BorrowText<'v, 'de>, S: DeserializeSeed<'de>>(
    key: &AzaJsonString<'v>,
    lossy: bool,
    borrowing: B,
    seed: S,
) -> Result<S::Value, Unfit<'de>> {
    seed.deserialize(Key(text_value(key, lossy, borrowing)?))
}

/// One object key or enum tag, read as text unless the type asks for a canonical number or bool.
struct Key<'value, 'de>(Text<'value, 'de>);

impl<'de> Key<'_, 'de> {
    fn canonical<T: core::str::FromStr + fmt::Display>(&self) -> Result<T, Unfit<'de>> {
        match self.0.as_str().parse::<T>() {
            Ok(n) if n.to_string() == self.0.as_str() => Ok(n),
            _ => Err(Unfit::refuse(format!(
                "key {:?} is not the canonical spelling the key type needs",
                self.0.as_str()
            ))),
        }
    }
}

macro_rules! canonical_keys {
    ($($method:ident $visit:ident $ty:ty),*) => {$(
        fn $method<V: Visitor<'de>>(self, visitor: V) -> Result<V::Value, Self::Error> {
            visitor.$visit(self.canonical::<$ty>()?)
        }
    )*};
}

impl<'de> Deserializer<'de> for Key<'_, 'de> {
    type Error = Unfit<'de>;

    fn deserialize_any<V: Visitor<'de>>(self, visitor: V) -> Result<V::Value, Self::Error> {
        self.0.deserialize_any(visitor)
    }

    canonical_keys!(
        deserialize_bool visit_bool bool, deserialize_i8 visit_i8 i8, deserialize_i16 visit_i16 i16,
        deserialize_i32 visit_i32 i32, deserialize_i64 visit_i64 i64,
        deserialize_i128 visit_i128 i128, deserialize_u8 visit_u8 u8,
        deserialize_u16 visit_u16 u16, deserialize_u32 visit_u32 u32,
        deserialize_u64 visit_u64 u64, deserialize_u128 visit_u128 u128
    );

    /// Unit-variant tags: Serde's own string deserializers already route a tag to its variant.
    fn deserialize_enum<V: Visitor<'de>>(
        self,
        name: &'static str,
        variants: &'static [&'static str],
        visitor: V,
    ) -> Result<V::Value, Self::Error> {
        self.0.deserialize_enum(name, variants, visitor)
    }

    forward_to_deserialize_any! {
        f32 f64 char str string bytes byte_buf option unit unit_struct newtype_struct seq tuple
        tuple_struct map struct identifier ignored_any
    }
}

/// Array elements, numbered so a failure inside one can say which.
struct Elements<'v, B> {
    iter: AzaJsonItems<'v>,
    at: usize,
    lossy: bool,
    resolve: bool,
    text: B,
}

impl<'v, 'de, B: BorrowText<'v, 'de>> SeqAccess<'de> for Elements<'v, B> {
    type Error = Unfit<'de>;

    fn next_element_seed<T: DeserializeSeed<'de>>(
        &mut self,
        seed: T,
    ) -> Result<Option<T::Value>, Self::Error> {
        let Some(value) = self.iter.next() else {
            return Ok(None);
        };
        let at = self.at;
        self.at += 1;
        seed.deserialize(Node {
            value,
            lossy: self.lossy,
            resolve: self.resolve,
            text: self.text,
        })
        .map(Some)
        .map_err(|failure| failure.under(AzaJsonPathStep::Index(at)))
    }

    fn size_hint(&self) -> Option<usize> {
        Some(self.iter.len())
    }
}

/// Repeated keys reach the visitor as they are unless `resolve` is set: a map target already keeps
/// the last value (an insert overwrites), and only a target that refuses a repeat (serde's derived
/// struct, through `duplicate_field`) needs one member per key, so `decode` redoes the conversion
/// with `resolve` on after that refusal alone. Screening every object up front instead cost the
/// typed reads of `Keep` documents about 20% of their samples (`lines.ts
/// ours-typed-recover:damage-comments/16384`: the screen and the key reads it made).
/// An object's members for `visitor`, out of line: a frame is sized for every arm of its match,
/// so the object arm's state inlined into `deserialize_any` would grow each recursion level, arrays
/// included (`deep_values` decodes the default depth on a small stack).
#[inline(never)]
fn visit_object<'v, 'de, B: BorrowText<'v, 'de>, V: Visitor<'de>>(
    object: crate::value::AzaJsonObject<'v>,
    lossy: bool,
    resolve: bool,
    text: B,
    visitor: V,
) -> Result<V::Value, Unfit<'de>> {
    visitor.visit_map(Members {
        iter: object.members(),
        resolved: if resolve {
            resolved_members(&object).map(|members| alloc::boxed::Box::new(members.into_iter()))
        } else {
            None
        },
        entry: None,
        lossy,
        resolve,
        text,
    })
}

/// One member per key, at the key's first position with its last value, as
/// `AzaJsonDuplicateKeys::Resolve` would have built it; `None` when keys are already distinct.
// Out of line: typed decoding recurses once per nesting level, so this rare path must not grow
// every level's frame (`deep_values` decodes the default depth on a small stack).
#[inline(never)]
fn resolved_members<'v>(
    object: &crate::value::AzaJsonObject<'v>,
) -> Option<Vec<(AzaJsonString<'v>, AzaJson<'v>)>> {
    // Held values resolve every object (`Node::strict`), so the screen reads key nodes' bytes and
    // builds no member handles: screening through `members()` cost `typed-tree:ladder` 42 of
    // 103/B (switch-off of this function: 60.9/B).
    if !object.0.repeats() {
        return None;
    }
    let all: Vec<_> = object.members().collect();
    let mut index = crate::document::key_index::KeyIndex::default();
    // `last[at]`: where the member first named at `at` is last named; `usize::MAX` marks a repeat.
    let mut last: Vec<usize> = (0..all.len()).collect();
    let mut repeated = false;
    for (at, (key, _)) in all.iter().enumerate() {
        if let Some(first) = index.claim(key, at, &|m: usize| all.get(m).map(|(k, _)| k.bytes())) {
            last[first] = at;
            last[at] = usize::MAX;
            repeated = true;
        }
    }
    repeated.then(|| {
        last.iter()
            .enumerate()
            .filter(|&(_, &to)| to != usize::MAX)
            .map(|(at, &to)| (all[at].0.clone(), all[to].1.clone()))
            .collect()
    })
}

/// Object members in source order, one per key (`resolved_members`), so nothing here re-decides
/// which of two same-named members wins.
struct Members<'v, B> {
    iter: AzaJsonMembers<'v>,
    /// Set when the object repeats a key; read instead of `iter`.
    /// Boxed so the common case adds one word to each recursion level's frame.
    resolved: Option<alloc::boxed::Box<alloc::vec::IntoIter<(AzaJsonString<'v>, AzaJson<'v>)>>>,
    /// The member whose key was just read, held until its value is asked for.
    entry: Option<(AzaJsonString<'v>, AzaJson<'v>)>,
    lossy: bool,
    resolve: bool,
    text: B,
}

impl<'v, 'de, B: BorrowText<'v, 'de>> MapAccess<'de> for Members<'v, B> {
    type Error = Unfit<'de>;

    fn next_key_seed<K: DeserializeSeed<'de>>(
        &mut self,
        seed: K,
    ) -> Result<Option<K::Value>, Self::Error> {
        let next = match &mut self.resolved {
            Some(resolved) => resolved.next(),
            None => self.iter.next(),
        };
        let Some(entry) = next else {
            return Ok(None);
        };
        let key = entry.0.clone();
        self.entry = Some(entry);
        tag(&key, self.lossy, self.text, seed).map(Some)
    }

    fn next_value_seed<V: DeserializeSeed<'de>>(
        &mut self,
        seed: V,
    ) -> Result<V::Value, Self::Error> {
        // Serde's contract is that a value is only ever requested after its key was read.
        let entry = self.entry.take().expect("a key is read before its value");
        seed.deserialize(Node {
            value: entry.1,
            lossy: self.lossy,
            resolve: self.resolve,
            text: self.text,
        })
        // Owned: the failure outlives the value whose key this is. Built only on failure.
        .map_err(|failure| failure.under(AzaJsonPathStep::Key(entry.0.clone().into_owned())))
    }

    fn size_hint(&self) -> Option<usize> {
        Some(
            self.resolved
                .as_ref()
                .map_or(self.iter.len(), ExactSizeIterator::len),
        )
    }
}

/// One enum variant: its tag, and the payload when the tag came from an object member.
struct Variant<'v, B> {
    tag: AzaJsonString<'v>,
    value: Option<AzaJson<'v>>,
    lossy: bool,
    resolve: bool,
    text: B,
}

impl<'v, 'de, B: BorrowText<'v, 'de>> EnumAccess<'de> for Variant<'v, B> {
    type Error = Unfit<'de>;
    type Variant = Self;

    fn variant_seed<V: DeserializeSeed<'de>>(
        self,
        seed: V,
    ) -> Result<(V::Value, Self), Self::Error> {
        Ok((tag(&self.tag, self.lossy, self.text, seed)?, self))
    }
}

impl<'v, 'de, B: BorrowText<'v, 'de>> VariantAccess<'de> for Variant<'v, B> {
    type Error = Unfit<'de>;

    fn unit_variant(self) -> Result<(), Self::Error> {
        match self.value {
            None => Ok(()),
            Some(_) => Err(Unfit::refuse(
                "expected a bare string naming a unit variant, found one carrying a value"
                    .to_string(),
            )),
        }
    }

    fn newtype_variant_seed<T: DeserializeSeed<'de>>(
        self,
        seed: T,
    ) -> Result<T::Value, Self::Error> {
        seed.deserialize(self.payload()?)
    }

    /// A tuple variant's payload is an array and a struct variant's is an object, which
    /// `deserialize_any` already routes to the right visitor — so both read the payload directly.
    fn tuple_variant<V: Visitor<'de>>(
        self,
        _len: usize,
        visitor: V,
    ) -> Result<V::Value, Self::Error> {
        self.payload()?.deserialize_any(visitor)
    }

    fn struct_variant<V: Visitor<'de>>(
        self,
        _fields: &'static [&'static str],
        visitor: V,
    ) -> Result<V::Value, Self::Error> {
        self.payload()?.deserialize_any(visitor)
    }
}

impl<'v, B: Copy> Variant<'v, B> {
    /// The payload, or the refusal saying a bare tag has none.
    fn payload<'de>(self) -> Result<Node<'v, B>, Unfit<'de>> {
        let (lossy, resolve) = (self.lossy, self.resolve);
        self.value
            .map(|value| Node {
                value,
                lossy,
                resolve,
                text: self.text,
            })
            .ok_or_else(|| {
                Unfit::refuse(
                    "variant carries data, but the document spelled it as a bare string"
                        .to_string(),
                )
            })
    }
}

/// Why typed decoding returned no `T`. Every arm keeps what the input said, so a caller whose type
/// rejects the document can still show or salvage it (HLD: failed outcomes keep useful recovery).
#[derive(Debug)]
pub enum AzaJsonTypedFailure<'a> {
    /// Recovery itself failed: no JSON, a policy refusal or a limit. Carries the parse failure.
    Recovery(alloc::boxed::Box<crate::AzaJsonFailed<'a, crate::AzaJsonParseFailure<'a>>>),
    /// The input ended inside the value. Converting the recovered prefix would hand the caller a
    /// cut string or a missing tail as if the document said it, the worst failure a caller can get;
    /// a caller that wants truncated records salvaged reads the plain value instead.
    Cut {
        /// What was recovered before the cut.
        recovered: AzaJsonDocument<'a>,
        /// Where the input stopped.
        cut: alloc::boxed::Box<crate::AzaJsonCut>,
    },
    /// The document recovered whole but does not fit `T`.
    Conversion {
        /// What the type objected to, and where.
        failure: AzaJsonConversionFailure<'static>,
        /// The value the type rejected.
        recovered: AzaJsonDocument<'a>,
    },
    /// A strict door (`from_str`, `from_slice`, `from_reader`) met input serde_json would refuse.
    /// These names promise serde_json's call, so a repaired or extracted value must not pass as
    /// clean: a bare `T` cannot show a repair. `parse_typed` accepts the same input and lists what
    /// it changed.
    NotStrict {
        /// What strict JSON does not allow here.
        reason: AzaJsonNotStrict<'a>,
        /// What a lenient parse would have built up to that point.
        recovered: Option<AzaJsonDocument<'a>>,
    },
    /// Reading the source failed before recovery could finish.
    #[cfg(feature = "std")]
    Io {
        /// The original source error, never replaced by a recovery or conversion error.
        cause: std::io::Error,
        /// Available source data, with its own completion rather than an ordinary typed success.
        recovered: Option<crate::AzaJsonRecovery<AzaJsonDocument<'a>>>,
        /// Requested repairs remain inspectable even when the source fails.
        diagnostics: crate::outcome::Report<'a>,
    },
}

/// Why a strict door refused input.
#[derive(Clone, Debug, PartialEq)]
pub enum AzaJsonNotStrict<'a> {
    /// The first repair strict JSON needed: its kind (`refused`) and path.
    Repair(alloc::boxed::Box<crate::report::AzaJsonParseError<'a>>),
    /// Text other than JSON whitespace lies outside the value (prose, or a second value); the
    /// span is the value's extent.
    TextOutside(alloc::boxed::Box<crate::AzaJsonSpan>),
}

impl AzaJsonNotStrict<'_> {
    fn into_owned(self) -> AzaJsonNotStrict<'static> {
        match self {
            Self::Repair(issue) => {
                AzaJsonNotStrict::Repair(alloc::boxed::Box::new(issue.into_owned()))
            }
            Self::TextOutside(span) => AzaJsonNotStrict::TextOutside(span),
        }
    }
}

impl fmt::Display for AzaJsonTypedFailure<'_> {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        match self {
            Self::Recovery(failed) => write!(f, "no value recovered: {:?}", failed.failure),
            Self::Cut { cut, .. } => write!(
                f,
                "input ended inside the value at {:?}; parse it plainly to salvage the prefix",
                cut.path
            ),
            Self::Conversion { failure, .. } => {
                write!(f, "recovered value does not fit: {failure}")
            }
            Self::NotStrict { reason, .. } => {
                match reason {
                    AzaJsonNotStrict::Repair(issue) => {
                        let mut path = String::new();
                        error::write_path(&issue.path, &mut path);
                        // A stray closer or a second colon declines no named recovery.
                        let kind = issue
                            .refused
                            .map_or("a syntax repair", |kind| kind.as_str());
                        write!(f, "not strict JSON: {kind} needed at {path}")?;
                    }
                    AzaJsonNotStrict::TextOutside(span) => write!(
                        f,
                        "not strict JSON: text outside the value at {}..{}",
                        span.start.offset, span.end.offset
                    )?,
                }
                f.write_str("; use parse_typed to accept repairs and see what changed")
            }
            #[cfg(feature = "std")]
            Self::Io { cause, .. } => write!(f, "reading the source failed: {cause}"),
        }
    }
}

impl de::StdError for AzaJsonTypedFailure<'_> {}

impl crate::AzaJsonParser {
    /// Recovers one value and converts it into `T`, checking it.
    ///
    /// Recovery runs exactly as [`crate::AzaJsonParser::parse`] does, then `T::deserialize` reads
    /// the recovered value; a cut input is a failure, never a `T` built from a prefix.
    ///
    /// An unpaired surrogate reaches a host string as `MALFORMED_BYTE`, listed in `replaced`; under
    /// `fail_fast` it is refused instead.
    /// Unchanged strings may borrow the input; decoded strings require an owning target field.
    ///
    /// The outcome is the one every verb returns, so a report asked for through `diagnostics`
    /// says whether the typed value needed repairs: vendor JSON with comments or trailing commas
    /// is kept and flagged rather than refused (the strict doors, `from_str` and kin, refuse it).
    #[cfg_attr(
        feature = "report",
        doc = r#"
```
use partial_json_repair::{AzaJsonDiagnosticsMode, AzaJsonParser};
#[derive(serde::Deserialize)]
struct Config {
    port: u16,
}
let parser = AzaJsonParser {
    diagnostics: AzaJsonDiagnosticsMode::On,
    ..AzaJsonParser::default()
};
let read = parser.parse_typed::<Config>("{\"port\": 8080, // local\n}")?;
let repaired = read.diagnostics.is_some_and(|report| !report.repairs.is_empty());
assert_eq!((read.value.value.port, repaired), (8080, true));
# Ok::<(), partial_json_repair::AzaJsonTypedFailure<'static>>(())
```"#
    )]
    ///
    /// # Errors
    /// [`AzaJsonTypedFailure`], keeping the recovered value on every arm that has one.
    pub fn parse_typed<'a, T: de::Deserialize<'a>>(
        &self,
        input: impl Into<crate::AzaJsonInput<'a>>,
    ) -> Result<crate::AzaJsonSuccess<'a, AzaJsonConverted<'static, T>>, AzaJsonTypedFailure<'a>>
    {
        self.typed(input, !self.fail_fast, false)
    }

    /// `parse_typed` with the replacement chosen by the caller. `whole`: the strict doors' rule
    /// that a refusal and any text outside the value are `NotStrict`, never a quiet success.
    fn typed<'a, T: de::Deserialize<'a>>(
        &self,
        input: impl Into<crate::AzaJsonInput<'a>>,
        replace: bool,
        whole: bool,
    ) -> Result<crate::AzaJsonSuccess<'a, AzaJsonConverted<'static, T>>, AzaJsonTypedFailure<'a>>
    {
        let input = input.into();
        // Clean input needs no value a caller could hold in between.
        if !whole
            && let Some(bytes) = match input {
                crate::AzaJsonInput::Text(text) => Some(text.as_bytes()),
                crate::AzaJsonInput::Bytes(bytes)
                    if crate::outcome::AzaJsonEncoding::declared_by(bytes).is_none() =>
                {
                    Some(bytes)
                }
                _ => None,
            }
            && self.clean_route_eligible(bytes)
            && let utf8 = matches!(input, crate::AzaJsonInput::Text(_))
            && let Some(value) = fill::fill::<T>(
                bytes,
                crate::yy::on_demand::Allowed {
                    max_depth: self.max_depth.get(),
                    utf8,
                    // Both are repairs: a caller who refuses them or asks for a report is told.
                    raw_controls: self.repair_broken && !self.diagnostics.reporting(),
                    trailing_commas: !self.diagnostics.reporting()
                        && self
                            .recover
                            .allows(crate::AzaJsonSwitchableRepair::TrailingComma),
                    malformed_unread: self.mends_malformed_untold(),
                },
            )
            && self.leaves_json(bytes)
        {
            return Ok(self.clean_value(
                bytes,
                AzaJsonConverted {
                    value,
                    replaced: Vec::new(),
                },
            ));
        }
        let success = match self.parse(input) {
            Ok(success) => success,
            Err(failed) => {
                return Err(match failed.failure {
                    crate::AzaJsonParseFailure::PolicyRefused { issue, recovered } if whole => {
                        AzaJsonTypedFailure::NotStrict {
                            reason: AzaJsonNotStrict::Repair(alloc::boxed::Box::new(issue)),
                            recovered: recovered.map(|recovery| recovery.value),
                        }
                    }
                    _ => AzaJsonTypedFailure::Recovery(failed),
                });
            }
        };
        if let Some(crate::AzaJsonCompletion { cut: Some(cut), .. }) = success.completion {
            return Err(AzaJsonTypedFailure::Cut {
                recovered: success.value,
                cut,
            });
        }
        let value = success.value;
        if whole
            && let Some(span) = success.span.as_deref()
            && !whitespace_outside(input, span)
        {
            return Err(AzaJsonTypedFailure::NotStrict {
                reason: AzaJsonNotStrict::TextOutside(alloc::boxed::Box::new(*span)),
                recovered: Some(value),
            });
        }
        match convert_source(value.root(), Some(input), value.copy_base(), replace) {
            Ok(converted) => Ok(crate::AzaJsonSuccess {
                value: converted,
                completion: success.completion,
                span: success.span,
                more: success.more,
                diagnostics: success.diagnostics,
            }),
            Err(failure) => Err(AzaJsonTypedFailure::Conversion {
                failure,
                recovered: value,
            }),
        }
    }
}

/// [`crate::AzaJsonParser::parse_typed`] under the shipped defaults.
///
/// # Errors
/// [`AzaJsonTypedFailure`].
pub fn parse_typed<'a, T: de::Deserialize<'a>>(
    input: impl Into<crate::AzaJsonInput<'a>>,
) -> Result<crate::AzaJsonSuccess<'a, AzaJsonConverted<'static, T>>, AzaJsonTypedFailure<'a>> {
    // `Keep`, not `Resolve`: the decoder resolves repeats itself where a target needs it (`decode`), and
    // `Resolve` declines the clean-input descent, so resolving in the parse sent every call
    // through the slower strict machine to do work the decoder repeats.
    crate::options::DEFAULTS.parse_typed(input)
}

/// Strict JSON for the serde_json-named doors: every repair refused but a BOM and a duplicate key
/// (RFC 8259 allows both), the first refusal stops, and `locations` gives the span the whole-input
/// check reads.
static STRICT_DOOR: crate::AzaJsonParser = {
    let mut options = crate::AzaJsonParser::strict();
    options.locations = true;
    // Repeats stay `Keep`: the decoder resolves them (`resolved_members`), and `Resolve` would
    // decline the clean-input descent for every call.
    options
};

/// The serde_json-shaped door: the value alone, so nothing a repair changed may pass as clean
/// (HLD D3: whoever swaps imports must get no new silent acceptance). An unpaired surrogate
/// escape still becomes `MALFORMED_BYTE`, matching TypeScript strings and caller A's job.
fn serde_json_shaped<'a, T: de::Deserialize<'a>>(
    input: impl Into<crate::AzaJsonInput<'a>>,
) -> Result<T, AzaJsonTypedFailure<'a>> {
    STRICT_DOOR
        .typed(input, true, true)
        .map(|success| success.value.value)
}

/// Whether everything outside `span` is JSON whitespace, after a leading byte-order mark. Read in
/// the input's own units, the ones span positions count: bytes, UTF-16 units, or the bytes of a
/// declared UTF-16/32 encoding.
fn whitespace_outside(input: crate::AzaJsonInput<'_>, span: &crate::AzaJsonSpan) -> bool {
    use crate::AzaJsonInput as I;
    let (start, end) = (span.start.offset, span.end.offset);
    match input {
        I::Text(text) => bytes_blank(text.as_bytes(), start, end),
        // Offsets count UTF-16 units, the buffer holds WTF-8: JSON whitespace is ASCII, one byte
        // per unit, so an all-blank run of k units is exactly k bytes; anything else fails the
        // test either way. A leading mark is one unit spelled in three bytes.
        I::Utf16(input) => {
            let bytes = input.bytes();
            let mark = bytes.starts_with(&[0xef, 0xbb, 0xbf]) && start > 0;
            let before = start + if mark { 2 } else { 0 };
            let after = input.len().saturating_sub(end);
            bytes.len() >= before + after && bytes_blank(bytes, before, bytes.len() - after)
        }
        I::Bytes(bytes) => match crate::outcome::AzaJsonEncoding::declared_by(bytes) {
            None => bytes_blank(bytes, start, end),
            Some(encoding) => {
                use crate::outcome::AzaJsonEncoding as E;
                let (size, little) = match encoding {
                    E::Utf16Be => (2, false),
                    E::Utf16Le => (2, true),
                    E::Utf32Be => (4, false),
                    E::Utf32Le => (4, true),
                };
                // A cut final unit is not whitespace, so chunks_exact must not drop it.
                let unit = |chunk: &[u8]| match (chunk.len() == size, little) {
                    (false, _) => u32::MAX,
                    (true, true) => chunk.iter().rev().fold(0, |v, &b| v << 8 | u32::from(b)),
                    (true, false) => chunk.iter().fold(0, |v, &b| v << 8 | u32::from(b)),
                };
                blank(bytes[size.min(start)..start].chunks(size).map(unit))
                    && blank(bytes[end..].chunks(size).map(unit))
            }
        },
    }
}

fn blank(mut units: impl Iterator<Item = u32>) -> bool {
    units.all(crate::chars::is_ws)
}

fn bytes_blank(bytes: &[u8], start: usize, end: usize) -> bool {
    let before = &bytes[..start];
    let before = before
        .strip_prefix(&[0xef, 0xbb, 0xbf][..])
        .unwrap_or(before);
    before
        .iter()
        .chain(&bytes[end..])
        .all(|&b| crate::chars::is_ws(b.into()))
}

/// What the strict doors take as clean.
const fn strict_json(utf8: bool) -> crate::yy::on_demand::Allowed {
    crate::yy::on_demand::Allowed {
        max_depth: STRICT_DOOR.max_depth.get(),
        utf8,
        raw_controls: false,
        trailing_commas: false,
        malformed_unread: false,
    }
}

/// `serde_json::from_str`'s call: strict JSON, whole input. Repairs, prose and a second value are
/// [`AzaJsonTypedFailure::NotStrict`] carrying the recovered value; [`parse_typed`] accepts them
/// and lists what changed. An unpaired surrogate escape becomes `MALFORMED_BYTE`.
///
/// # Errors
/// [`AzaJsonTypedFailure`].
pub fn from_str<'a, T: de::Deserialize<'a>>(text: &'a str) -> Result<T, AzaJsonTypedFailure<'a>> {
    if let Some(value) = fill::fill(text.as_bytes(), strict_json(true)) {
        return Ok(value);
    }
    serde_json_shaped(text)
}

/// `serde_json::from_slice`'s call, strict as [`from_str`] is. A UTF-8, UTF-16 or UTF-32
/// byte-order mark is read as a declaration; malformed UTF-8 is a repair, so it is refused.
///
/// # Errors
/// [`AzaJsonTypedFailure`].
pub fn from_slice<'a, T: de::Deserialize<'a>>(
    bytes: &'a [u8],
) -> Result<T, AzaJsonTypedFailure<'a>> {
    // A refusal is read twice: the second read finds why.
    if let Some(value) = fill::fill(bytes, strict_json(false)) {
        return Ok(value);
    }
    serde_json_shaped(bytes)
}

impl AzaJsonTypedFailure<'_> {
    /// Detaches the recovered value from the input.
    #[must_use]
    pub fn into_owned(self) -> AzaJsonTypedFailure<'static> {
        match self {
            Self::Recovery(failed) => {
                AzaJsonTypedFailure::Recovery(alloc::boxed::Box::new(failed.into_owned()))
            }
            Self::Cut { recovered, cut } => AzaJsonTypedFailure::Cut {
                recovered: recovered.into_owned(),
                cut,
            },
            Self::Conversion { failure, recovered } => AzaJsonTypedFailure::Conversion {
                failure,
                recovered: recovered.into_owned(),
            },
            Self::NotStrict { reason, recovered } => AzaJsonTypedFailure::NotStrict {
                reason: reason.into_owned(),
                recovered: recovered.map(AzaJsonDocument::into_owned),
            },
            #[cfg(feature = "std")]
            Self::Io {
                cause,
                recovered,
                diagnostics,
            } => AzaJsonTypedFailure::Io {
                cause,
                recovered: recovered.map(crate::AzaJsonRecovery::into_owned),
                diagnostics: diagnostics.map(|report| alloc::boxed::Box::new(report.into_owned())),
            },
        }
    }
}

/// A key as the lossy pass will spell it, for the collision check.
fn host_text_lossy(key: &AzaJsonString<'_>) -> String {
    match key {
        AzaJsonString::Text(t) => t.to_string(),
        AzaJsonString::Wtf8(_) => key.lossy_text().into_owned(),
    }
}
