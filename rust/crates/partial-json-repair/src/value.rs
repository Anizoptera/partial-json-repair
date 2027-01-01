//! The recovered value, borrowed from the source wherever the source spelled it.
//!
//! Borrowing is the point: recovery reads a document once and most strings and numbers appear in it
//! verbatim, so copying them would double the work for every clean document — and clean documents
//! are the ordinary case this package is measured on. `into_owned()` is how a caller keeps a value
//! past the input.

use alloc::borrow::Cow;
use alloc::string::String;
use alloc::vec::Vec;
use core::cmp::Ordering;

#[cfg(any(test, feature = "conformance"))]
use crate::canonical::{AzaJsonCanonical, write_f64};
use crate::document::view::{Items, Members, Place};
use crate::number::AzaJsonDigits;
use crate::yy::{DocHandle, build::Written};

/// The text of a string or key, lent by the document it stands in: two words and a tag, nothing to drop.
///
/// What a value hands out never owns text. When it could, each value was built, moved and dropped as if it
/// did, which took as long as reading the value. [`AzaJsonString`] says the same where a caller brings text
/// of its own or keeps some; the two variants mean what they mean there.
#[derive(Clone, Copy, Debug, Eq)]
pub enum AzaJsonText<'v> {
    /// Valid UTF-8.
    Text(&'v str),
    /// WTF-8 holding at least one lone surrogate, so it has no `str` reading.
    Wtf8(&'v [u8]),
}

/// A JSON string, or a JavaScript one that JSON cannot spell.
///
/// One encoding, WTF-8 (UTF-8 that may also spell a lone surrogate), in two variants: a lone
/// surrogate is a valid parse result that Rust's `str` cannot hold, and lone surrogates are
/// preserved across engines, so refusing to represent them would lose data the JavaScript side
/// keeps. A string is `Wtf8` only when it holds a lone surrogate; the constructors keep that, so
/// equal content always has the same variant and bytes. Both variants borrow source storage when
/// no escape rewrote the text. WTF-8 byte order is code-point order (surrogates at their own
/// values), so comparison is a byte comparison.
#[derive(Clone, Debug, Eq)]
pub enum AzaJsonString<'a> {
    /// Valid UTF-8, borrowed from the source when no escape needed rewriting it.
    Text(Cow<'a, str>),
    /// WTF-8 holding at least one lone surrogate, so it has no `str` reading.
    Wtf8(Cow<'a, [u8]>),
}

/// The reference tokens of an RFC 6901 pointer, `~1` and `~0` unescaped; `None` when a non-empty
/// pointer lacks its leading `/`. The empty pointer yields no token: it names the root.
#[inline]
pub(crate) fn pointer_tokens(pointer: &str) -> Option<PointerTokens<'_>> {
    match pointer.as_bytes().first() {
        Some(b'/') => Some(PointerTokens {
            pointer,
            next: Some(1),
        }),
        Some(_) => None,
        None => Some(PointerTokens {
            pointer,
            next: None,
        }),
    }
}

/// See [`pointer_tokens`]. A pointer is read anew at every lookup, and its tokens are too short for a
/// search to repay its call: eight bytes at a time in one word tell where one ends and its escapes.
pub(crate) struct PointerTokens<'p> {
    pointer: &'p str,
    /// Where the next token starts; `None`: that was the last.
    next: Option<usize>,
}

impl PointerTokens<'_> {
    /// The eight bytes at `at`, zeros behind the end of the pointer.
    #[inline(always)]
    fn eight(&self, at: usize) -> u64 {
        let all = self.pointer.as_bytes();
        let rest = &all[at..];
        if let Some(eight) = rest.first_chunk::<8>() {
            return u64::from_le_bytes(*eight);
        }
        match all.last_chunk::<8>() {
            Some(last) => u64::from_le_bytes(*last)
                .checked_shr(8 * (8 - rest.len()) as u32)
                .unwrap_or(0),
            None => rest
                .iter()
                .rev()
                .fold(0, |word, &byte| word << 8 | u64::from(byte)),
        }
    }

    /// Where the token at `from` ends, and whether it holds an escape.
    #[inline(always)]
    fn end(&self, from: usize) -> (usize, bool) {
        /// The top bit of each byte of `word` that is `byte`: none is missed, and the lowest is right.
        const fn marks(word: u64, byte: u8) -> u64 {
            let ones = u64::MAX / 0xff;
            let word = word ^ (ones * byte as u64);
            word.wrapping_sub(ones) & !word & (ones << 7)
        }
        let (mut at, mut escaped) = (from, false);
        while at < self.pointer.len() {
            let word = self.eight(at);
            let (ends, escapes) = (marks(word, b'/'), marks(word, b'~'));
            if ends != 0 {
                let before = ends.isolate_lowest_one() - 1;
                return (
                    at + (ends.trailing_zeros() / 8) as usize,
                    escaped | (escapes & before != 0),
                );
            }
            escaped |= escapes != 0;
            at += 8;
        }
        (self.pointer.len(), escaped)
    }
}

impl<'p> Iterator for PointerTokens<'p> {
    type Item = Cow<'p, str>;

    #[inline]
    fn next(&mut self) -> Option<Self::Item> {
        let from = self.next?;
        let (end, escaped) = self.end(from);
        self.next = (end < self.pointer.len()).then_some(end + 1);
        let token = self.pointer.get(from..end)?;
        Some(if escaped {
            Cow::Owned(token.replace("~1", "/").replace("~0", "~"))
        } else {
            Cow::Borrowed(token)
        })
    }
}

/// Every pointer of up to seven letters, and those longer than a word: the tokens a plain split gives.
#[cfg(test)]
#[test]
fn a_pointer_falls_into_the_tokens_a_plain_split_gives() {
    let mut pointers = alloc::vec![String::new()];
    let mut from = 0;
    for _ in 0..7 {
        let to = pointers.len();
        for at in from..to {
            for letter in ["a", "/", "~", "\u{e9}"] {
                pointers.push(alloc::format!("{}{letter}", pointers[at]));
            }
        }
        from = to;
    }
    for front in ["", "/abcdefg", "/~1~0abcd/", "/statuses/entities/"] {
        for pointer in &pointers {
            let pointer = alloc::format!("{front}{pointer}");
            let tokens = pointer_tokens(&pointer).map(Iterator::collect::<Vec<_>>);
            let expected = match pointer.strip_prefix('/') {
                Some(rest) => {
                    let split = rest.split('/');
                    Some(
                        split
                            .map(|t| Cow::from(t.replace("~1", "/").replace("~0", "~")))
                            .collect(),
                    )
                }
                None => pointer.is_empty().then(Vec::new),
            };
            assert_eq!(tokens, expected, "{pointer}");
        }
    }
}

/// The array index a pointer token names: plain decimal digits, no leading zero (RFC 6901 §4).
/// `None` for anything else, so `"01"` or `"-"` never reads an element.
#[inline]
pub(crate) fn pointer_index(token: &str) -> Option<usize> {
    let digits = token.as_bytes();
    if digits.is_empty() || (digits.len() > 1 && digits[0] == b'0') {
        return None;
    }
    digits.iter().try_fold(0_usize, |index, digit| {
        let digit = digit.wrapping_sub(b'0');
        (digit < 10).then_some(())?;
        index.checked_mul(10)?.checked_add(digit.into())
    })
}

impl<'v> AzaJsonText<'v> {
    pub(crate) const EMPTY: Self = Self::Text("");

    /// The WTF-8 bytes, whichever variant holds them.
    #[inline]
    pub(crate) fn bytes(self) -> &'v [u8] {
        match self {
            Self::Text(text) => text.as_bytes(),
            Self::Wtf8(bytes) => bytes,
        }
    }

    pub(crate) fn is_empty(self) -> bool {
        self.bytes().is_empty()
    }

    /// The string as text; `None` only for a lone surrogate, which no `str` can hold.
    #[must_use]
    #[inline]
    pub fn as_str(self) -> Option<&'v str> {
        match self {
            Self::Text(text) => Some(text),
            Self::Wtf8(_) => None,
        }
    }

    /// Every UTF-16 code unit, lone surrogates included, without allocating.
    pub fn code_units(self) -> impl Iterator<Item = u16> + Clone + 'v {
        CodeUnits {
            bytes: self.bytes(),
            low: None,
        }
    }

    /// The text with each lone surrogate (one code unit, three WTF-8 bytes) written as ONE
    /// `MALFORMED_BYTE`, the default on every route (`partial_json_repair_kernels::
    /// overwrite_malformed` says why): one pass over
    /// the bytes, borrowed when none is lone, never a round trip through UTF-16. Any other malformed
    /// byte (none reach WTF-8 storage today) also becomes one `MALFORMED_BYTE`.
    pub(crate) fn lossy_text(self) -> Cow<'v, str> {
        let bytes = match self {
            Self::Text(text) => return Cow::Borrowed(text),
            Self::Wtf8(bytes) => bytes,
        };
        let mut out = String::with_capacity(bytes.len());
        // Bytes of the current lone surrogate still to drop: UTF-8 reads its three bytes as three
        // invalid ones, and an invalid 0xED in WTF-8 always opens a lone surrogate (0xED followed
        // by 0x80-0x9F is valid UTF-8).
        let mut tail = 0;
        for chunk in bytes.utf8_chunks() {
            out.push_str(chunk.valid());
            for &byte in chunk.invalid() {
                if tail > 0 {
                    tail -= 1;
                    continue;
                }
                out.push(partial_json_repair_kernels::MALFORMED_CHAR);
                tail = if byte == 0xED { 2 } else { 0 };
            }
        }
        Cow::Owned(out)
    }

    /// A copy that outlives the document.
    #[must_use]
    pub fn into_owned(self) -> AzaJsonString<'static> {
        AzaJsonString::from(self).into_owned()
    }

    /// Appends this string as a JSON string literal. Production spellings (a cut key's text, a
    /// conversion failure's path) and the canonical form share it, so they never disagree.
    pub(crate) fn write_json(self, out: &mut String) {
        match self {
            Self::Text(t) => crate::canonical::write_str(t, out),
            Self::Wtf8(_) => crate::canonical::write_units(self.code_units(), out),
        }
    }
}

impl<'v> From<&'v str> for AzaJsonText<'v> {
    fn from(text: &'v str) -> Self {
        Self::Text(text)
    }
}

impl<'v> From<&'v AzaJsonString<'_>> for AzaJsonText<'v> {
    fn from(text: &'v AzaJsonString<'_>) -> Self {
        text.lend()
    }
}

impl<'v> From<AzaJsonText<'v>> for AzaJsonString<'v> {
    fn from(text: AzaJsonText<'v>) -> Self {
        match text {
            AzaJsonText::Text(text) => Self::Text(Cow::Borrowed(text)),
            AzaJsonText::Wtf8(bytes) => Self::Wtf8(Cow::Borrowed(bytes)),
        }
    }
}

impl PartialEq for AzaJsonText<'_> {
    fn eq(&self, other: &Self) -> bool {
        self.bytes() == other.bytes()
    }
}

// By bytes, not derived: a derived order would rank the variant before the content.
impl Ord for AzaJsonText<'_> {
    fn cmp(&self, other: &Self) -> Ordering {
        self.bytes().cmp(other.bytes())
    }
}

impl PartialOrd for AzaJsonText<'_> {
    fn partial_cmp(&self, other: &Self) -> Option<Ordering> {
        Some(self.cmp(other))
    }
}

impl PartialEq<AzaJsonString<'_>> for AzaJsonText<'_> {
    fn eq(&self, other: &AzaJsonString<'_>) -> bool {
        *self == other.lend()
    }
}

impl PartialEq<AzaJsonText<'_>> for AzaJsonString<'_> {
    fn eq(&self, other: &AzaJsonText<'_>) -> bool {
        self.lend() == *other
    }
}

#[cfg(any(test, feature = "conformance"))]
impl AzaJsonCanonical for AzaJsonText<'_> {
    fn write_canonical(&self, out: &mut String) {
        self.write_json(out);
    }
}

impl<'a> AzaJsonString<'a> {
    pub(crate) const EMPTY: Self = Self::Text(Cow::Borrowed(""));

    /// The WTF-8 bytes, whichever variant holds them.
    pub(crate) fn bytes(&self) -> &[u8] {
        self.lend().bytes()
    }

    pub(crate) fn is_empty(&self) -> bool {
        self.bytes().is_empty()
    }

    /// The string as text; `None` only for a lone surrogate, which no `str` can hold.
    #[must_use]
    pub fn as_str(&self) -> Option<&str> {
        self.lend().as_str()
    }

    /// Every UTF-16 code unit, lone surrogates included, without allocating.
    pub fn code_units(&self) -> impl Iterator<Item = u16> + Clone + '_ {
        self.lend().code_units()
    }

    /// WTF-8 `bytes`, as `Text` unless they hold a lone surrogate. The bytes must be WTF-8
    /// (recovery's decoders and [`Self::from_units`] write only that).
    pub(crate) fn from_wtf8(bytes: Cow<'a, [u8]>) -> Self {
        match bytes {
            Cow::Borrowed(slice) => match partial_json_repair_kernels::utf8_checked(slice) {
                Ok(text) => Self::Text(Cow::Borrowed(text)),
                Err(_) => Self::Wtf8(Cow::Borrowed(slice)),
            },
            Cow::Owned(vec) => match partial_json_repair_kernels::utf8_string(vec) {
                Ok(text) => Self::Text(Cow::Owned(text)),
                Err(vec) => Self::Wtf8(Cow::Owned(vec)),
            },
        }
    }

    /// Appends `other`, joining a high surrogate at the end of `self` with a low one at the start
    /// of `other` into one scalar, as JavaScript concatenation does. Text plus text stays a
    /// plain push; otherwise the result keeps a lone surrogate unless that join consumed it, so
    /// only a join revalidates.
    pub fn push(&mut self, other: AzaJsonText<'_>) {
        if let (Self::Text(text), AzaJsonText::Text(more)) = (&mut *self, other) {
            text.to_mut().push_str(more);
            return;
        }
        let mut bytes = core::mem::replace(self, Self::EMPTY).into_bytes();
        let mut rest = other.bytes();
        let joined = match (bytes.as_slice(), rest) {
            ([.., 0xed, high @ 0xa0..=0xaf, x], [0xed, low @ 0xb0..=0xbf, y, ..]) => {
                let high = 0xd000 | u32::from(high & 0x3f) << 6 | u32::from(x & 0x3f);
                let low = 0xd000 | u32::from(low & 0x3f) << 6 | u32::from(y & 0x3f);
                Some(0x1_0000 + ((high - 0xd800) << 10) + (low - 0xdc00))
            }
            _ => None,
        };
        if let Some(scalar) = joined {
            bytes.truncate(bytes.len() - 3);
            rest = &rest[3..];
            let (spelled, len) = crate::units::wtf8_encode(scalar);
            bytes.extend_from_slice(&spelled[..len]);
        }
        bytes.extend_from_slice(rest);
        *self = match joined {
            Some(_) => Self::from_wtf8(Cow::Owned(bytes)),
            None => Self::Wtf8(Cow::Owned(bytes)),
        };
    }

    fn into_bytes(self) -> Vec<u8> {
        match self {
            Self::Text(text) => text.into_owned().into_bytes(),
            Self::Wtf8(bytes) => bytes.into_owned(),
        }
    }

    /// See [`AzaJsonText::lossy_text`].
    pub(crate) fn lossy_text(&self) -> Cow<'_, str> {
        self.lend().lossy_text()
    }

    /// Detaches from the source so the value can outlive the input.
    #[must_use]
    pub fn into_owned(self) -> AzaJsonString<'static> {
        match self {
            Self::Text(t) => AzaJsonString::Text(Cow::Owned(t.into_owned())),
            Self::Wtf8(b) => AzaJsonString::Wtf8(Cow::Owned(b.into_owned())),
        }
    }

    /// The same string borrowed from `self`, as a value holds one.
    #[must_use]
    #[inline]
    pub fn lend(&self) -> AzaJsonText<'_> {
        match self {
            Self::Text(text) => AzaJsonText::Text(text),
            Self::Wtf8(bytes) => AzaJsonText::Wtf8(bytes),
        }
    }
}

impl AzaJsonString<'static> {
    /// UTF-16 code units as a string: `Text` when they pair up, else WTF-8 keeping each lone
    /// surrogate.
    pub fn from_units(units: impl IntoIterator<Item = u16>) -> Self {
        let mut bytes = Vec::new();
        for unit in char::decode_utf16(units) {
            let value = unit.map_or_else(|error| u32::from(error.unpaired_surrogate()), u32::from);
            let (spelled, len) = crate::units::wtf8_encode(value);
            bytes.extend_from_slice(&spelled[..len]);
        }
        Self::from_wtf8(Cow::Owned(bytes))
    }
}

/// WTF-8 read back as UTF-16 code units; a supplementary scalar yields its surrogate pair.
#[derive(Clone)]
struct CodeUnits<'s> {
    bytes: &'s [u8],
    low: Option<u16>,
}

impl Iterator for CodeUnits<'_> {
    type Item = u16;

    fn next(&mut self) -> Option<u16> {
        if let Some(low) = self.low.take() {
            return Some(low);
        }
        let decoded = crate::units::wtf8_decode(self.bytes)?;
        self.bytes = &self.bytes[decoded.width..];
        match u16::try_from(decoded.value) {
            Ok(unit) => Some(unit),
            Err(_) => {
                let value = decoded.value - 0x1_0000;
                self.low = Some(0xdc00 | (value & 0x3ff) as u16);
                Some(0xd800 | (value >> 10) as u16)
            }
        }
    }
}

impl<'a> From<&'a str> for AzaJsonString<'a> {
    fn from(text: &'a str) -> Self {
        Self::Text(Cow::Borrowed(text))
    }
}

impl From<String> for AzaJsonString<'static> {
    fn from(text: String) -> Self {
        Self::Text(Cow::Owned(text))
    }
}

impl From<&[u16]> for AzaJsonString<'static> {
    fn from(units: &[u16]) -> Self {
        Self::from_units(units.iter().copied())
    }
}

impl From<Vec<u16>> for AzaJsonString<'static> {
    fn from(units: Vec<u16>) -> Self {
        Self::from_units(units)
    }
}

impl PartialEq for AzaJsonString<'_> {
    fn eq(&self, other: &Self) -> bool {
        self.bytes() == other.bytes()
    }
}

// By bytes, not derived: a derived order would rank the variant before the content.
impl Ord for AzaJsonString<'_> {
    fn cmp(&self, other: &Self) -> Ordering {
        self.bytes().cmp(other.bytes())
    }
}

impl PartialOrd for AzaJsonString<'_> {
    fn partial_cmp(&self, other: &Self) -> Option<Ordering> {
        Some(self.cmp(other))
    }
}

impl AzaJsonString<'_> {
    /// See [`AzaJsonText::write_json`].
    pub(crate) fn write_json(&self, out: &mut String) {
        self.lend().write_json(out);
    }
}

#[cfg(any(test, feature = "conformance"))]
impl AzaJsonCanonical for AzaJsonString<'_> {
    fn write_canonical(&self, out: &mut String) {
        self.write_json(out);
    }
}

/// A number, kept exact when a double cannot hold what the source wrote.
///
/// `HLD.md`: overflow, underflow and integers that cannot be represented exactly return an exact
/// number rather than a rounded one, because silently rounding a value the source spelled correctly
/// is the one loss this package must never inflict.
#[derive(Clone, Copy, Debug, PartialEq)]
pub enum AzaJsonNumber<'a> {
    /// Ordinary fractional arithmetic. Also carries `NaN` and `±Infinity`, which the JavaScript
    /// leniency can produce and which canonicalise as markers rather than as numbers.
    Double(f64),
    /// The digits as the source spelled them, because rounding them would lose data.
    Exact(AzaJsonDigits<'a>),
}

impl AzaJsonNumber<'_> {
    /// The nearest double, for a caller to whom rounding is no loss: an average, a chart. It is infinite
    /// where the digits are beyond all doubles.
    ///
    /// Mostly the parse has it at hand, and else it takes a third of the time of `str::parse` on the digits.
    #[must_use]
    #[inline]
    pub fn nearest(self) -> f64 {
        match self {
            Self::Double(double) => double,
            Self::Exact(digits) => digits.nearest(),
        }
    }

    /// The integer it is, for an id or a count, however it is written. `None`: a fraction, below zero or too large.
    ///
    /// ```
    /// let read = partial_json_repair::parse("[7, 1234567890123456789, 0.5]").unwrap().value;
    /// let numbers = read.walk().filter_map(|met| match met.value {
    ///     partial_json_repair::AzaJson::Number(number) => Some(number.as_u64()),
    ///     _ => None,
    /// });
    /// assert!(numbers.eq([Some(7), Some(1_234_567_890_123_456_789), None]));
    /// ```
    #[must_use]
    #[inline]
    #[expect(
        clippy::cast_possible_truncation,
        clippy::cast_precision_loss,
        clippy::cast_sign_loss,
        clippy::float_cmp,
        reason = "it counts only where it converts back"
    )]
    pub fn as_u64(self) -> Option<u64> {
        match self {
            Self::Double(double) => {
                let whole = double as u64;
                (whole as f64 == double && whole < u64::MAX).then_some(whole)
            }
            Self::Exact(digits) => match digits.whole()? {
                (whole, false) => Some(whole),
                (_, true) => None,
            },
        }
    }

    /// [`Self::as_u64`] for an integer that may be below zero.
    #[must_use]
    #[inline]
    #[expect(
        clippy::cast_possible_truncation,
        clippy::cast_precision_loss,
        clippy::float_cmp,
        reason = "it counts only where it converts back"
    )]
    pub fn as_i64(self) -> Option<i64> {
        match self {
            Self::Double(double) => {
                let whole = double as i64;
                (whole as f64 == double && whole < i64::MAX).then_some(whole)
            }
            Self::Exact(digits) => match digits.whole()? {
                (whole, false) => i64::try_from(whole).ok(),
                (whole, true) => 0_i64.checked_sub_unsigned(whole),
            },
        }
    }
}

#[cfg(any(test, feature = "conformance"))]
impl AzaJsonCanonical for AzaJsonNumber<'_> {
    fn write_canonical(&self, out: &mut String) {
        match self {
            Self::Exact(text) => {
                out.push_str("#exact:");
                out.push_str(text);
            }
            Self::Double(n) if n.is_nan() => out.push_str("#nan"),
            Self::Double(n) if n.is_infinite() => {
                out.push_str(if *n > 0.0 { "#inf" } else { "#-inf" });
            }
            // `-0.0 == 0.0`, so the sign has to be read off the bit pattern. `JSON.parse` preserves
            // it, therefore so must this.
            Self::Double(n) if *n == 0.0 && n.is_sign_negative() => out.push_str("#-0"),
            Self::Double(n) => write_f64(*n, out),
        }
    }
}

/// An object, in source order, with the prototype disposition the options asked for.
///
/// A view: copying it copies a reference, and its members are lent by value
/// ([`Self::members`], [`Self::get`]), so a reader never clones a subtree to read it. Prototype
/// pollution is unrepresentable here — there is no prototype to walk — which is a property of the
/// Rust value shape, not a guard that could be forgotten.
///
/// **Source order is kept even where JavaScript cannot keep it, and the CONFORMANCE COMPARISON is
/// what gives way.** JavaScript reorders integer-like keys by specification — integer indices
/// ascending, then the rest in insertion order — so `{"2":"b","1":"a"}` is `1,2` there on every
/// engine and under every object shape; only a `Map` preserves it, and the shipped JavaScript value
/// is a plain object. The two implementations therefore cannot both be faithful and identical.
///
/// This is not a free choice. `HLD.md` Impact fixes plain objects for the JavaScript side, which
/// rules out returning `Map`s; Topology rules that Rust programs use this as an ordinary Rust
/// library, which rules out reordering here for a reason that exists only in JavaScript. One option
/// is left: the canonical form adopts JavaScript's order for integer-like keys, computed for the
/// comparison alone, and neither API changes. The cost is stated rather than hidden — the corpus
/// stops watching key order for exactly those keys, which is the one ordering JavaScript cannot
/// express anyway.
#[derive(Clone, Copy)]
pub struct AzaJsonObject<'v>(pub(crate) Members<'v>);

impl<'v> AzaJsonObject<'v> {
    /// Whether the JavaScript side would have produced a null-prototype object for these options.
    /// Carried so the canonical form and the byte boundary keep that shape; it means nothing to a
    /// Rust reader, so it is not public.
    pub(crate) fn null_prototype(&self) -> bool {
        self.0.null_prototype()
    }

    /// Whether a member under this key is here.
    #[must_use]
    pub fn contains_key(&self, key: &AzaJsonString<'_>) -> bool {
        self.0.get(key.bytes()).is_some()
    }

    /// The value of a member, by UTF-8 text or UTF-16 code units, without allocating a lookup key.
    /// The same key comparison serves lookup and duplicate replacement, including lone surrogates.
    #[must_use]
    pub fn get<'key>(&self, key: impl Into<AzaJsonString<'key>>) -> Option<AzaJson<'v>> {
        self.0.get(key.into().bytes())
    }

    /// Two keys replacing unpaired surrogates would make one, where some two are. A name the source gave twice
    /// is no such pair.
    pub(crate) fn merged_by_replacement(&self) -> Option<(AzaJsonText<'v>, AzaJsonText<'v>)> {
        let lone = |key: &AzaJsonText<'_>| matches!(key, AzaJsonText::Wtf8(_));
        if !self.members().any(|(key, _)| lone(&key)) {
            return None;
        }
        let mut keys: Vec<_> = (self.members().enumerate())
            .map(|(nth, (key, _))| (key.lossy_text().into_owned(), nth, key))
            .collect();
        keys.sort_unstable_by(|a, b| (&a.0, a.1).cmp(&(&b.0, b.1)));
        keys.windows(2).find_map(|pair| match pair {
            [(one, _, first), (other, _, second)] if one == other && first != second => {
                Some((*first, *second))
            }
            _ => None,
        })
    }

    /// The members, in source order. An iterator rather than a slice, because members are stored
    /// as key and value nodes of one range, which has no `(key, value)` pairs to lend.
    #[must_use]
    pub fn members(&self) -> AzaJsonMembers<'v> {
        AzaJsonMembers {
            range: self.0,
            cursor: self.0.cursor(),
            left: self.0.len(),
            back: Vec::new(),
        }
    }

    /// How many members the object has.
    #[must_use]
    pub fn len(&self) -> usize {
        self.0.len()
    }

    /// Whether the object has no members.
    #[must_use]
    pub fn is_empty(&self) -> bool {
        self.0.len() == 0
    }
}

/// Members only; each value prints through [`AzaJson`]'s own iterative `Debug`, so this recurses
/// one level whatever the depth.
impl core::fmt::Debug for AzaJsonObject<'_> {
    fn fmt(&self, f: &mut core::fmt::Formatter<'_>) -> core::fmt::Result {
        f.debug_map().entries(self.members()).finish()
    }
}

/// An object's members in source order, as [`AzaJsonObject::members`] lends them.
#[derive(Clone)]
pub struct AzaJsonMembers<'v> {
    range: Members<'v>,
    // Where the next member's key stands (`Members::cursor`), so a walk steps once per member.
    cursor: usize,
    left: usize,
    // The cursors of the members left, once the walk goes from the end (`Members::cursors`).
    back: Vec<usize>,
}

impl core::fmt::Debug for AzaJsonMembers<'_> {
    fn fmt(&self, f: &mut core::fmt::Formatter<'_>) -> core::fmt::Result {
        f.debug_list().entries(self.clone()).finish()
    }
}

impl<'v> Iterator for AzaJsonMembers<'v> {
    type Item = (AzaJsonText<'v>, AzaJson<'v>);

    // As for [`AzaJsonItems`]: inlined, the iterator stands in registers while the walk goes on.
    #[inline(always)]
    fn next(&mut self) -> Option<Self::Item> {
        self.left = self.left.checked_sub(1)?;
        let (member, cursor) = self.range.step(self.cursor);
        self.cursor = cursor;
        Some(member)
    }

    fn size_hint(&self) -> (usize, Option<usize>) {
        (self.left, Some(self.left))
    }
}

impl DoubleEndedIterator for AzaJsonMembers<'_> {
    fn next_back(&mut self) -> Option<Self::Item> {
        if self.left == 0 {
            return None;
        }
        if self.back.is_empty() {
            self.back = self.range.cursors(self.cursor, self.left);
        }
        self.left -= 1;
        Some(self.range.step(self.back.pop()?).0)
    }
}

impl ExactSizeIterator for AzaJsonMembers<'_> {}

/// The items of an array, in source order: a view whose items are lent by value.
#[derive(Clone, Copy)]
pub struct AzaJsonArray<'v>(pub(crate) Items<'v>);

impl<'v> AzaJsonArray<'v> {
    /// How many items the array has.
    #[must_use]
    pub fn len(&self) -> usize {
        self.0.len()
    }

    /// Whether the array has no items.
    #[must_use]
    pub fn is_empty(&self) -> bool {
        self.0.len() == 0
    }

    /// The item at `index`, or `None` past the end.
    #[must_use]
    #[inline]
    pub fn get(&self, index: usize) -> Option<AzaJson<'v>> {
        self.0.get(index)
    }

    /// The items, in source order.
    #[must_use]
    #[inline]
    pub fn iter(&self) -> AzaJsonItems<'v> {
        AzaJsonItems {
            range: self.0,
            cursor: self.0.cursor(),
            left: self.0.len(),
            back: Vec::new(),
        }
    }
}

impl core::fmt::Debug for AzaJsonArray<'_> {
    fn fmt(&self, f: &mut core::fmt::Formatter<'_>) -> core::fmt::Result {
        f.debug_list().entries(self.iter()).finish()
    }
}

impl<'v> IntoIterator for AzaJsonArray<'v> {
    type Item = AzaJson<'v>;
    type IntoIter = AzaJsonItems<'v>;

    fn into_iter(self) -> Self::IntoIter {
        self.iter()
    }
}

impl<'v> IntoIterator for &AzaJsonArray<'v> {
    type Item = AzaJson<'v>;
    type IntoIter = AzaJsonItems<'v>;

    fn into_iter(self) -> Self::IntoIter {
        self.iter()
    }
}

/// An array's items in source order, as [`AzaJsonArray::iter`] lends them.
#[derive(Clone)]
pub struct AzaJsonItems<'v> {
    range: Items<'v>,
    // Where the next item stands (`Items::cursor`), so a walk steps once per item.
    cursor: usize,
    left: usize,
    // The cursors of the items left, once the walk goes from the end (`Items::cursors`).
    back: Vec<usize>,
}

impl core::fmt::Debug for AzaJsonItems<'_> {
    fn fmt(&self, f: &mut core::fmt::Formatter<'_>) -> core::fmt::Result {
        f.debug_list().entries(self.clone()).finish()
    }
}

impl<'v> Iterator for AzaJsonItems<'v> {
    type Item = AzaJson<'v>;

    // Inlined on purpose: every array walk (the writer, `PartialEq`, callers) calls this per item,
    // and with more code in the crate (the `select` copy) LLVM stopped inlining it into the
    // writer, which then paid a call per item (8.5% of `ours-write-only:file/canada` samples). Asked for
    // rather than hinted: a caller's own walk got a call per item too, and `back`, which only a walk from
    // the end fills, then stood in memory with code to free it.
    #[inline(always)]
    fn next(&mut self) -> Option<Self::Item> {
        self.left = self.left.checked_sub(1)?;
        let (item, cursor) = self.range.step(self.cursor);
        self.cursor = cursor;
        Some(item)
    }

    fn size_hint(&self) -> (usize, Option<usize>) {
        (self.left, Some(self.left))
    }
}

impl DoubleEndedIterator for AzaJsonItems<'_> {
    fn next_back(&mut self) -> Option<Self::Item> {
        if self.left == 0 {
            return None;
        }
        if self.back.is_empty() {
            self.back = self.range.cursors(self.cursor, self.left);
        }
        self.left -= 1;
        Some(self.range.step(self.back.pop()?).0)
    }
}

impl ExactSizeIterator for AzaJsonItems<'_> {}

/// One recovered value, as a reader matches on it.
///
/// Containers are views into the storage of the [`AzaJsonDocument`] that owns them and lend their
/// children by value, so matching, cloning and passing a value around never copies a subtree.
/// Leaves carry their payload; a string or exact number read from a document borrows that
/// document's text.
///
/// **No walk of this type recurses over its depth**, because a native stack overflow aborts the
/// process and loses everything recovered. `PartialEq`, `Debug`, the canonical writer, `stringify`
/// and every copy loop over [`AzaJson::events`], whose stack lives on the heap.
#[derive(Clone, Copy)]
pub enum AzaJson<'v> {
    /// `null`.
    Null,
    /// `true` or `false`.
    Bool(bool),
    /// A number, exact where a double would round.
    Number(AzaJsonNumber<'v>),
    /// A string or key.
    String(AzaJsonText<'v>),
    /// An array, in source order.
    Array(AzaJsonArray<'v>),
    /// An object, in source order.
    Object(AzaJsonObject<'v>),
    /// JavaScript's `undefined`, reachable only under `allowJavaScript`. It is a distinct value
    /// from `null` and from the string `"undefined"`, and collapsing it would invent data.
    Undefined,
}

impl<'v> AzaJson<'v> {
    /// The value a JSON Pointer names (`""` is this value, `"/a/0"` member `a`, then item 0), for
    /// a caller holding a pointer string, as serde_json's `pointer` reads. `~1` spells `/` and `~0`
    /// spells `~` inside a token. `None` when a step is missing, an index is not a plain decimal
    /// (`01`, `-`), or the pointer does not start with `/`. A repeated key answers its last
    /// member, as [`AzaJsonObject::get`] does.
    #[must_use]
    pub fn pointer(&self, pointer: &str) -> Option<Self> {
        // Shares `pointer_tokens` and `pointer_index` with the raw-input path
        // (`AzaJsonPathSegment::pointer`), so a pointer names the same value on both routes.
        let mut tokens = pointer_tokens(pointer)?;
        if tokens.next.is_none() {
            return Some(*self);
        }
        let here = match self {
            Self::Object(object) => object.0.0,
            Self::Array(items) => items.0.0,
            _ => return None,
        };
        // Places are walked, and the one value at the end is built.
        let there = tokens.try_fold(here, |place, token| place.step(&token))?;
        Some(there.value())
    }

    /// The value of member `key` (the last one when it repeats), when this is an object.
    #[must_use]
    #[inline]
    pub fn get(&self, key: &str) -> Option<Self> {
        match self {
            Self::Object(object) => object.0.get(key.as_bytes()),
            _ => None,
        }
    }

    /// Item `index`, when this is an array.
    #[must_use]
    #[inline]
    pub fn item(&self, index: usize) -> Option<Self> {
        match self {
            Self::Array(items) => items.get(index),
            _ => None,
        }
    }

    /// A string's text. `None` for any other value, and for a string holding a lone surrogate.
    #[must_use]
    #[inline]
    pub fn text(&self) -> Option<&'v str> {
        match self {
            Self::String(text) => text.as_str(),
            _ => None,
        }
    }

    /// Follow the last item or member value down to a scalar. An empty
    /// container ends the search with `None`. Order is the visible order
    /// after any skips, key policy and duplicate resolution.
    #[must_use]
    pub fn last_leaf(&self) -> Option<Self> {
        // A chat view asks on every token. Preorder puts the answer just
        // before the subtree end, even for a subtree of a larger batch.
        // The last slot cannot be a key since every visible key has a value.
        let Some(place) = self.container() else {
            return Some(*self);
        };
        let (doc, at, reads) = place.open();
        let leaf = crate::document::view::yy_value(doc, doc.next(at) - 1, reads);
        (!leaf.is_container()).then_some(leaf)
    }

    pub(crate) fn is_container(&self) -> bool {
        self.container().is_some()
    }

    /// Where it stands, when it is a list or an object.
    #[inline]
    pub(crate) fn container(&self) -> Option<Place<'v>> {
        match self {
            Self::Array(AzaJsonArray(Items(place)))
            | Self::Object(AzaJsonObject(Members(place))) => Some(*place),
            _ => None,
        }
    }

    #[cfg(any(feature = "schema", feature = "normalize"))]
    /// Which stored container this is, for caches keyed by position; `None` for a leaf, which has
    /// no stable identity. Two views of one container agree, and distinct containers differ while
    /// their document lives (each sits in its own storage slot, even when empty).
    pub(crate) fn identity(&self) -> Option<usize> {
        match self {
            Self::Array(items) => Some(items.0.identity()),
            Self::Object(object) => Some(object.0.identity()),
            _ => None,
        }
    }

    /// A walk that tells where each list and object ends, which what is written about them needs. All else
    /// goes by [`Self::walk`].
    pub(crate) fn events(&self) -> Events<'v> {
        Events {
            next: Some(*self),
            open: Vec::new(),
        }
    }

    /// An owned copy that outlives the source, for producers that keep a value as their output
    /// (normalization slots). Copied once through the builder; owned leaves then move.
    #[cfg(feature = "normalize")]
    pub(crate) fn detach(self) -> AzaJsonDocument<'static> {
        AzaJsonDocument::from(self).into_owned()
    }

    /// Replaces every unpaired surrogate with `MALFORMED_BYTE`, so the value fits Rust strings.
    ///
    /// Lossy, and unlisted: for a caller who wants a whole value that fits Rust strings.
    /// [`AzaJsonDocument::deserialize`] replaces the same way during conversion and lists each path;
    /// the serde-native door, `T::deserialize(value)`, refuses. Paired surrogates are untouched.
    ///
    /// # Errors
    /// [`AzaJsonKeyCollision`] when replacement would make two keys of one object equal
    /// (`{"\ud800":1,"\ud801":2}`): permission to replace a character is not permission to drop
    /// a member, so the caller keeps the lossless value instead.
    pub fn replace_lone_surrogates(&self) -> Result<AzaJsonDocument<'static>, AzaJsonKeyCollision> {
        let mut out = AzaJsonBuilder::default();
        for event in self.events() {
            match event {
                Event::Value(Self::Array(_)) => out.open_array(),
                Event::Value(Self::Object(object)) => {
                    if let Some((first, second)) = object.merged_by_replacement() {
                        return Err(AzaJsonKeyCollision {
                            first: first.into_owned(),
                            second: second.into_owned(),
                        });
                    }
                    out.open_as(true, object.null_prototype(), false);
                }
                Event::Value(Self::String(text)) => {
                    out.value(AzaJson::String(AzaJsonText::Text(&text.lossy_text())));
                }
                Event::Value(leaf) => out.value(leaf),
                Event::Key(_, key) => out.key(key.lossy_text().into_owned().into()),
                Event::Item(_) => {}
                Event::End(_) => out.close(),
            }
        }
        Ok(out
            .finish()
            .unwrap_or_else(|| AzaJsonDocument::from(AzaJson::Null)))
    }
}

/// One step of a depth-first walk over a value, from [`AzaJson::events`].
pub(crate) enum Event<'v> {
    /// A value begins. A leaf is whole; a container's members follow, then [`Event::End`].
    Value(AzaJson<'v>),
    /// The next item of the innermost array, by position.
    Item(usize),
    /// The next member of the innermost object, by position and key.
    Key(usize, AzaJsonText<'v>),
    /// The innermost container ends.
    End(AzaJson<'v>),
}

/// The walk behind the writers of values; its stack lives on the heap, one entry per open container.
pub(crate) struct Events<'v> {
    next: Option<AzaJson<'v>>,
    /// Each open container, how many of its members were handed over, and its cursor
    /// (`Items::cursor`).
    open: Vec<(AzaJson<'v>, usize, usize)>,
}

impl<'v> Iterator for Events<'v> {
    type Item = Event<'v>;

    fn next(&mut self) -> Option<Self::Item> {
        if let Some(value) = self.next.take() {
            let cursor = match &value {
                AzaJson::Array(items) => Some(items.0.cursor()),
                AzaJson::Object(object) => Some(object.0.cursor()),
                _ => None,
            };
            if let Some(cursor) = cursor {
                self.open.push((value, 0, cursor));
            }
            return Some(Event::Value(value));
        }
        let (container, at, cursor) = self.open.last_mut()?;
        let step = *at;
        match container {
            AzaJson::Array(items) if step < items.len() => {
                *at += 1;
                let (value, behind) = items.0.step(*cursor);
                *cursor = behind;
                self.next = Some(value);
                return Some(Event::Item(step));
            }
            AzaJson::Object(object) if step < object.len() => {
                *at += 1;
                let ((key, value), behind) = object.0.step(*cursor);
                *cursor = behind;
                self.next = Some(value);
                return Some(Event::Key(step, key));
            }
            _ => {}
        }
        self.open.pop().map(|(container, ..)| Event::End(container))
    }
}

/// Lists and objects are compared by kind and size, and what they hold follows in both walks: as long as all
/// sizes agree, both are inside the same ones, and both end together.
impl PartialEq for AzaJson<'_> {
    fn eq(&self, other: &Self) -> bool {
        self.walk().zip(other.walk()).all(|(mine, theirs)| {
            mine.key == theirs.key
                && match (mine.value, theirs.value) {
                    (Self::Null, Self::Null) | (Self::Undefined, Self::Undefined) => true,
                    (Self::Bool(a), Self::Bool(b)) => a == b,
                    (Self::Number(a), Self::Number(b)) => a == b,
                    (Self::String(a), Self::String(b)) => a == b,
                    (Self::Array(a), Self::Array(b)) => a.len() == b.len(),
                    (Self::Object(a), Self::Object(b)) => {
                        a.len() == b.len() && a.null_prototype() == b.null_prototype()
                    }
                    _ => false,
                }
        })
    }
}

/// The derive's shape (`Array([Null, Bool(true)])`), written through [`Events`].
impl core::fmt::Debug for AzaJson<'_> {
    fn fmt(&self, f: &mut core::fmt::Formatter<'_>) -> core::fmt::Result {
        for event in self.events() {
            match event {
                Event::Value(Self::Null) => f.write_str("Null")?,
                Event::Value(Self::Undefined) => f.write_str("Undefined")?,
                Event::Value(Self::Bool(b)) => write!(f, "Bool({b})")?,
                Event::Value(Self::Number(n)) => write!(f, "Number({n:?})")?,
                Event::Value(Self::String(s)) => write!(f, "String({s:?})")?,
                Event::Value(Self::Array(_)) => f.write_str("Array([")?,
                Event::Value(Self::Object(_)) => f.write_str("Object({")?,
                Event::Item(at) if at > 0 => f.write_str(", ")?,
                Event::Item(_) => {}
                Event::Key(at, key) => write!(f, "{}{key:?}: ", if at > 0 { ", " } else { "" })?,
                Event::End(Self::Array(_)) => f.write_str("])")?,
                Event::End(_) => f.write_str("})")?,
            }
        }
        Ok(())
    }
}

/// Builds a value in preorder: open a container, add its members (an object's as key then value),
/// close it, and [`Self::finish`] returns the [`AzaJsonDocument`]. A repeated key keeps its first position
/// and takes the last value, as JavaScript assignment does.
#[derive(Default)]
pub struct AzaJsonBuilder<'a> {
    written: Written,
    /// Open containers, outermost first.
    open: Vec<Opened<'a>>,
}

/// A container a builder is in.
struct Opened<'a> {
    at: usize,
    count: usize,
    object: bool,
    /// Whether a name given twice is one member.
    once: bool,
    /// It has no place: it was opened in an object before a key was given.
    lost: bool,
    /// The key awaiting its value. It is written only when that arrives, so a key with no value never
    /// leaves a member half-made.
    key: Option<AzaJsonString<'a>>,
}

impl<'a> AzaJsonBuilder<'a> {
    /// Opens an array; its items follow, then [`Self::close`].
    pub fn open_array(&mut self) {
        self.open_as(false, false, false);
    }

    /// Opens an object; each member follows as [`Self::key`] then its value, then [`Self::close`].
    pub fn open_object(&mut self) {
        self.open_as(true, false, true);
    }

    /// [`Self::open_object`] or [`Self::open_array`]. `null_prototype`: a copied object's JavaScript prototype
    /// shape, which only the canonical form and the byte boundary read; a Rust caller never chooses it.
    /// `once`: a name given twice is one member.
    pub(crate) fn open_as(&mut self, object: bool, null_prototype: bool, once: bool) {
        let lost = !self.begins();
        self.open.push(Opened {
            at: self.written.open(object, null_prototype),
            count: 0,
            object,
            once,
            lost,
            key: None,
        });
    }

    /// The key of the next member of the innermost object.
    pub fn key(&mut self, key: AzaJsonString<'a>) {
        if let Some(open) = self.open.last_mut() {
            open.key = Some(key);
        }
    }

    /// Adds a whole value: the root, the next array item, or the value of the pending key. A
    /// container is copied in with the text it names.
    pub fn value(&mut self, value: AzaJson<'_>) {
        if !self.begins() {
            return;
        }
        match value.container() {
            Some(place) => {
                let (doc, at, reads) = place.open();
                self.written.copy(doc, at..doc.next(at), reads);
            }
            None => self.written.scalar(value),
        }
    }

    /// Adds a text, whose memory a document that holds nothing yet takes over.
    pub(crate) fn text(&mut self, text: AzaJsonString<'_>) {
        if self.begins() {
            self.written.text(text);
        }
    }

    /// Counts the value about to be written where it belongs, behind its key; whether it belongs anywhere.
    fn begins(&mut self) -> bool {
        let Some(open) = self.open.last_mut() else {
            // Another root takes the place of the one before.
            self.written.clear();
            return true;
        };
        if open.object {
            debug_assert!(open.key.is_some(), "an object member without a key");
            let Some(key) = open.key.take() else {
                return false;
            };
            self.written.text(key);
        }
        open.count += 1;
        true
    }

    /// Adds a whole document.
    #[cfg(any(feature = "schema", feature = "normalize", feature = "edit"))]
    pub(crate) fn document(&mut self, value: AzaJsonDocument<'a>) {
        match value.0.into_store() {
            Store::Scalar(scalar) => self.value(scalar.value()),
            Store::Yy { doc, at, reads } => {
                if self.begins() {
                    self.written.copy(&doc, at..doc.next(at), reads);
                }
            }
        }
    }

    /// Adds `count` items or members to the innermost container as they stand together in `doc`.
    #[cfg(feature = "edit")]
    pub(crate) fn stretch(
        &mut self,
        doc: &crate::yy::Doc,
        whole: core::ops::Range<usize>,
        count: usize,
        reads: crate::stored::Reads,
    ) {
        if let Some(open) = self.open.last_mut() {
            open.count += count;
            self.written.copy(doc, whole, reads);
        }
    }

    /// Closes the innermost open container.
    pub fn close(&mut self) {
        if let Some(open) = self.open.pop() {
            if open.lost {
                self.written.leave_out(open.at);
            } else {
                self.written.close(open.at, open.count, open.once);
            }
        }
    }

    /// The built value; `None` when nothing was added, or a container is still open.
    #[must_use]
    pub fn finish(self) -> Option<AzaJsonDocument<'a>> {
        debug_assert!(self.open.is_empty(), "finish with an open container");
        if !self.open.is_empty() || self.written.is_empty() {
            return None;
        }
        let (doc, reads) = self.written.finish();
        Some(AzaJsonDocument::yy(doc, reads))
    }
}

/// A recovered value together with the storage it is read from; read it through [`Self::root`].
///
/// Every verb hands out recovered values as this owner rather than as a bare [`AzaJson`], because
/// [`AzaJson`] is the view a reader matches on, borrowed from this storage. `root` is a method
/// rather than a `Deref`, since the view is lent by value and a `Deref` must return a reference.
#[derive(Clone)]
pub struct AzaJsonDocument<'a>(Packed<'a>);

// Outcomes, snapshots and match lists carry documents by value: keep the owner two words on every
// build (`stored::Packed` says why the plain enum is not).
const _: () =
    assert!(core::mem::size_of::<AzaJsonDocument<'static>>() == 2 * core::mem::size_of::<usize>());

use crate::stored::{Packed, StoreRef};

/// Where the value lives.
#[derive(Clone)]
pub(crate) enum Store<'a> {
    /// One string, word or number, borrowed.
    Scalar(crate::stored::SourceScalar<'a>),
    /// A value of a document (`crate::yy`), read in place.
    Yy {
        doc: DocHandle,
        at: usize,
        reads: crate::stored::Reads,
    },
}

impl<'a> AzaJsonDocument<'a> {
    #[inline]
    fn of(store: Store<'a>) -> Self {
        Self(store.into())
    }

    pub(crate) fn scalar(scalar: crate::stored::SourceScalar<'a>) -> Self {
        Self::of(Store::Scalar(scalar))
    }

    /// The root of a yy document (`parse/verbs.rs` `yy_whole`).
    pub(crate) fn yy(doc: crate::yy::Doc, reads: crate::stored::Reads) -> Self {
        Self::of(Store::Yy {
            doc: crate::yy::DocHandle::new(doc),
            at: crate::yy::Doc::ROOT,
            reads,
        })
    }

    /// The value a search found spelled as `text`. A lone string, number or word is lent from there: most
    /// picked values are one, and a document to hold it costs several times what finding it does.
    pub(crate) fn picked(
        text: &'a str,
        max_depth: usize,
        reads: crate::stored::Reads,
    ) -> Option<Self> {
        if !text.starts_with(['{', '['])
            && let Some(value) =
                crate::stored::SourceScalar::read(text.as_bytes(), Some(text), reads, true)
        {
            return Some(value);
        }
        let doc = crate::yy::parse_text(text, max_depth)?;
        Some(Self::yy_shared(doc, crate::yy::Doc::ROOT, reads))
    }

    /// The yy document this value stands in, its index there, and how it reads; the value itself when it
    /// stands in none.
    #[cfg(any(feature = "select", feature = "edit"))]
    pub(crate) fn into_yy(
        self,
    ) -> Result<(crate::yy::DocHandle, usize, crate::stored::Reads), Self> {
        match self.0.into_store() {
            Store::Yy { doc, at, reads } => Ok((doc, at, reads)),
            store => Err(Self::of(store)),
        }
    }

    /// A root of a yy document other roots share (one `parse_many` batch).
    #[inline]
    pub(crate) fn yy_shared(
        doc: crate::yy::DocHandle,
        at: usize,
        reads: crate::stored::Reads,
    ) -> Self {
        Self::of(Store::Yy { doc, at, reads })
    }

    /// The yy document it is a value of; `None`: it is a scalar with none around it.
    pub(crate) fn yy_doc(&self) -> Option<&crate::yy::SharedDoc> {
        match self.0.store() {
            crate::stored::StoreRef::Yy(doc, ..) => Some(doc),
            StoreRef::Scalar(_) => None,
        }
    }

    /// See [`crate::stored::Packed::yy_alone`].
    #[inline]
    pub(crate) fn yy_alone(&mut self) -> Option<&mut crate::yy::Doc> {
        self.0.yy_alone()
    }

    /// See [`crate::yy::DocHandle::alone_to_lengthen`].
    #[inline]
    pub(crate) fn yy_to_lengthen(&mut self) -> Option<&mut crate::yy::Doc> {
        self.0.yy_to_lengthen()
    }

    /// Has `change` write in the yy document it is a value of; whether it did.
    pub(crate) fn change_yy(
        &mut self,
        change: impl FnOnce(&mut crate::yy::DocHandle) -> bool,
    ) -> bool {
        self.0.change_yy(change)
    }

    /// An array of `items`, in order.
    #[must_use]
    pub fn array(items: impl IntoIterator<Item = AzaJson<'a>>) -> Self {
        let mut out = AzaJsonBuilder::default();
        out.open_array();
        for item in items {
            out.value(item);
        }
        out.close();
        out.finish().unwrap_or_else(|| AzaJson::Null.into())
    }

    /// An array of whole documents.
    #[cfg(any(feature = "schema", feature = "normalize"))]
    pub(crate) fn array_of(items: impl IntoIterator<Item = AzaJsonDocument<'a>>) -> Self {
        let mut out = AzaJsonBuilder::default();
        out.open_array();
        for item in items {
            out.document(item);
        }
        out.close();
        out.finish().unwrap_or_else(|| AzaJson::Null.into())
    }

    /// An object of `members`, in order; a repeated key keeps its first position and takes the last
    /// value, as parsing does.
    #[must_use]
    pub fn object(members: impl IntoIterator<Item = (AzaJsonString<'a>, AzaJson<'a>)>) -> Self {
        let mut out = AzaJsonBuilder::default();
        out.open_object();
        for (key, value) in members {
            out.key(key);
            out.value(value);
        }
        out.close();
        out.finish().unwrap_or_else(|| AzaJson::Null.into())
    }

    /// The yy document this value lives in, and its index there.
    #[cfg(feature = "shape")]
    pub(crate) fn yy_value(&self) -> Option<(&crate::yy::Doc, usize)> {
        match self.0.store() {
            StoreRef::Yy(doc, at, _) => Some((doc, at)),
            StoreRef::Scalar(_) => None,
        }
    }

    #[cfg(feature = "serde")]
    /// The address of the padded input copy the adopted parse's strings point into; `None` when
    /// they point into the input itself. Typed borrowing maps through it.
    pub(crate) fn copy_base(&self) -> Option<usize> {
        self.0.copy_base()
    }

    /// The same value with the members of every object in the byte order of their keys, as
    /// `serde_json` writes them by default, so equal values are written as equal text. Repeats of a
    /// key keep their order.
    #[must_use]
    pub fn with_sorted_keys(self) -> Self {
        match self.0.into_store() {
            Store::Scalar(scalar) => Self::scalar(scalar),
            Store::Yy { mut doc, at, reads } => {
                let sorted = doc.sorted(at);
                match doc.alone() {
                    Some(own) => own.replace_values(sorted),
                    None => doc = crate::yy::DocHandle::new(doc.with_values(sorted)),
                }
                Self::of(Store::Yy {
                    doc,
                    at: crate::yy::Doc::ROOT,
                    reads,
                })
            }
        }
    }

    /// Where the value stands, unless it is a scalar with no document around it.
    #[inline(always)]
    pub(crate) fn place(&self) -> Option<Place<'_>> {
        self.0.place()
    }

    /// The value, to match on and read.
    #[must_use]
    #[inline]
    pub fn root(&self) -> AzaJson<'_> {
        // Most roots are lists or objects, which are found further into at once.
        if let Some((doc, at, reads)) = self.0.yy()
            && let Some(value) = crate::document::view::yy_container(doc, at, reads)
        {
            return value;
        }
        self.any_root()
    }

    fn any_root(&self) -> AzaJson<'_> {
        match self.0.store() {
            StoreRef::Scalar(scalar) => scalar.value(),
            StoreRef::Yy(doc, at, reads) => crate::document::view::yy_value(doc, at, reads),
        }
    }

    /// The value with every unpaired surrogate replaced by `MALFORMED_BYTE`, as
    /// [`AzaJson::replace_lone_surrogates`] does.
    ///
    /// # Errors
    /// [`AzaJsonKeyCollision`] when replacement would make two keys of one object equal.
    pub fn replace_lone_surrogates(&self) -> Result<AzaJsonDocument<'static>, AzaJsonKeyCollision> {
        self.root().replace_lone_surrogates()
    }

    /// Detaches the value from the source it borrows.
    ///
    /// What a consumer keeping a value past the parse needs. Only a lone string or number borrows it: any
    /// other value stands in a text of its own, and nothing is copied.
    #[must_use]
    pub fn into_owned(self) -> AzaJsonDocument<'static> {
        match self.0.into_store() {
            Store::Scalar(scalar) => match scalar.value() {
                AzaJson::Null => AzaJson::Null.into(),
                AzaJson::Bool(value) => AzaJson::Bool(value).into(),
                value => {
                    let mut out = Written::default();
                    out.scalar(value);
                    let (doc, reads) = out.finish();
                    AzaJsonDocument::yy(doc, reads)
                }
            },
            // The document owns its text.
            Store::Yy { doc, at, reads } => AzaJsonDocument::of(Store::Yy { doc, at, reads }),
        }
    }
}

impl PartialEq for AzaJsonDocument<'_> {
    fn eq(&self, other: &Self) -> bool {
        self.root() == other.root()
    }
}

/// Compares the document's value with a value, so a check against an expected value needs no
/// `root()` call.
impl<'b> PartialEq<AzaJson<'b>> for AzaJsonDocument<'_> {
    fn eq(&self, other: &AzaJson<'b>) -> bool {
        self.root() == *other
    }
}

impl<'b> PartialEq<AzaJsonDocument<'b>> for AzaJson<'_> {
    fn eq(&self, other: &AzaJsonDocument<'b>) -> bool {
        *self == other.root()
    }
}

/// Prints as the value itself: the storage around it is not information a reader wants.
impl core::fmt::Debug for AzaJsonDocument<'_> {
    fn fmt(&self, f: &mut core::fmt::Formatter<'_>) -> core::fmt::Result {
        self.root().fmt(f)
    }
}

/// Copies the value into a document of its own; a text it borrows stays where it is.
impl<'a> From<AzaJson<'a>> for AzaJsonDocument<'a> {
    fn from(value: AzaJson<'a>) -> Self {
        if let Some(scalar) = crate::stored::SourceScalar::of(&value) {
            return Self::scalar(scalar);
        }
        let mut out = AzaJsonBuilder::default();
        out.value(value);
        out.finish().expect("the value just added")
    }
}

/// A document of one text, which takes over the memory of an owned one.
impl<'a> From<AzaJsonString<'a>> for AzaJsonDocument<'a> {
    fn from(text: AzaJsonString<'a>) -> Self {
        if let AzaJsonString::Text(Cow::Borrowed(text)) = text {
            return AzaJson::String(text.into()).into();
        }
        let mut out = AzaJsonBuilder::default();
        out.text(text);
        out.finish().expect("the text just added")
    }
}

#[cfg(any(test, feature = "conformance"))]
impl AzaJsonCanonical for AzaJsonDocument<'_> {
    fn write_canonical(&self, out: &mut String) {
        self.root().write_canonical(out);
    }
}

#[cfg(any(test, feature = "conformance"))]
impl AzaJsonCanonical for AzaJson<'_> {
    fn write_canonical(&self, out: &mut String) {
        for event in self.events() {
            match event {
                Event::Value(Self::Null) => out.push_str("null"),
                Event::Value(Self::Undefined) => out.push_str("#undef"),
                Event::Value(Self::Bool(b)) => out.push_str(if b { "true" } else { "false" }),
                Event::Value(Self::Number(n)) => n.write_canonical(out),
                Event::Value(Self::String(s)) => s.write_canonical(out),
                Event::Value(Self::Array(_)) => out.push('['),
                Event::Value(Self::Object(object)) => {
                    out.push_str(if object.null_prototype() { "#np{" } else { "{" });
                }
                Event::Item(at) => {
                    if at > 0 {
                        out.push(',');
                    }
                }
                Event::Key(at, key) => {
                    if at > 0 {
                        out.push(',');
                    }
                    key.write_canonical(out);
                    out.push(':');
                }
                Event::End(Self::Array(_)) => out.push(']'),
                Event::End(_) => out.push('}'),
            }
        }
    }
}

/// The canonical form of any observable value, as one string.
#[cfg(any(test, feature = "conformance"))]
#[must_use]
pub fn canonical_of(value: &impl AzaJsonCanonical) -> String {
    let mut out = String::new();
    value.write_canonical(&mut out);
    out
}

/// Two object keys that differ only in lone surrogates, which replacement would turn into one key.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct AzaJsonKeyCollision {
    /// The first key as the source spelled it.
    pub first: AzaJsonString<'static>,
    /// The later key that would replace it.
    pub second: AzaJsonString<'static>,
}
