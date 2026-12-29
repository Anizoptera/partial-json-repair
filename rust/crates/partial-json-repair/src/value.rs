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
use crate::document::node::{Kind, Node};
use crate::document::store::{Document, DocumentBuilder, Open};
use crate::document::view::{Items, Members};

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
pub(crate) fn pointer_tokens(pointer: &str) -> Option<impl Iterator<Item = Cow<'_, str>>> {
    let rest = if pointer.is_empty() {
        None
    } else {
        Some(pointer.strip_prefix('/')?)
    };
    Some(
        rest.into_iter()
            .flat_map(|rest| rest.split('/'))
            .map(|token| {
                if token.contains('~') {
                    Cow::Owned(token.replace("~1", "/").replace("~0", "~"))
                } else {
                    Cow::Borrowed(token)
                }
            }),
    )
}

/// The array index a pointer token names: plain decimal digits, no leading zero (RFC 6901 §4).
/// `None` for anything else, so `"01"` or `"-"` never reads an element.
pub(crate) fn pointer_index(token: &str) -> Option<usize> {
    let plain = !token.is_empty()
        && token.bytes().all(|b| b.is_ascii_digit())
        && (token.len() == 1 || !token.starts_with('0'));
    if plain { token.parse().ok() } else { None }
}

impl<'a> AzaJsonString<'a> {
    pub(crate) const EMPTY: Self = Self::Text(Cow::Borrowed(""));

    /// The WTF-8 bytes, whichever variant holds them.
    pub(crate) fn bytes(&self) -> &[u8] {
        match self {
            Self::Text(text) => text.as_bytes(),
            Self::Wtf8(bytes) => bytes,
        }
    }

    pub(crate) fn is_empty(&self) -> bool {
        self.bytes().is_empty()
    }

    /// Borrow a UTF-8 view; `None` only for a string holding a lone surrogate.
    #[must_use]
    pub fn as_str(&self) -> Option<&str> {
        match self {
            Self::Text(text) => Some(text),
            Self::Wtf8(_) => None,
        }
    }

    /// The string as text; `None` only for a lone surrogate, which no `str` can hold.
    #[must_use]
    pub fn text(&self) -> Option<Cow<'_, str>> {
        self.as_str().map(Cow::Borrowed)
    }

    /// Every UTF-16 code unit, lone surrogates included, without allocating.
    pub fn code_units(&self) -> impl Iterator<Item = u16> + Clone + '_ {
        CodeUnits {
            bytes: self.bytes(),
            low: None,
        }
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
    pub fn push(&mut self, other: &AzaJsonString<'_>) {
        if let (Self::Text(text), AzaJsonString::Text(more)) = (&mut *self, other) {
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

    /// The text with each lone surrogate (one code unit, three WTF-8 bytes) written as ONE
    /// `MALFORMED_BYTE`, the default on every route (`partial_json_repair_kernels::
    /// overwrite_malformed` says why): one pass over
    /// the bytes, borrowed when none is lone, never a round trip through UTF-16. Any other malformed
    /// byte (none reach WTF-8 storage today) also becomes one `MALFORMED_BYTE`.
    pub(crate) fn lossy_text(&self) -> Cow<'_, str> {
        let Self::Wtf8(bytes) = self else {
            return Cow::Borrowed(self.as_str().unwrap_or_default());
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

    /// Detaches from the source so the value can outlive the input.
    #[must_use]
    pub fn into_owned(self) -> AzaJsonString<'static> {
        match self {
            Self::Text(t) => AzaJsonString::Text(Cow::Owned(t.into_owned())),
            Self::Wtf8(b) => AzaJsonString::Wtf8(Cow::Owned(b.into_owned())),
        }
    }

    /// The same string borrowed from `self`, so a stored string is read without copying it.
    pub(crate) fn lend(&self) -> AzaJsonString<'_> {
        match self {
            Self::Text(text) => AzaJsonString::Text(Cow::Borrowed(text)),
            Self::Wtf8(bytes) => AzaJsonString::Wtf8(Cow::Borrowed(bytes)),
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
    /// Appends this string as a JSON string literal. Production spellings (a cut key's text, a
    /// conversion failure's path) and the canonical form share it, so they never disagree.
    pub(crate) fn write_json(&self, out: &mut String) {
        match self {
            Self::Text(t) => crate::canonical::write_str(t, out),
            Self::Wtf8(_) => crate::canonical::write_units(self.code_units(), out),
        }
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
#[derive(Clone, Debug, PartialEq)]
pub enum AzaJsonNumber<'a> {
    /// Ordinary fractional arithmetic. Also carries `NaN` and `±Infinity`, which the JavaScript
    /// leniency can produce and which canonicalise as markers rather than as numbers.
    Double(f64),
    /// The digits as the source spelled them, because rounding them would lose data.
    Exact(Cow<'a, str>),
}

impl AzaJsonNumber<'_> {
    /// Detaches from the source. See [`AzaJsonDocument::into_owned`].
    #[must_use]
    pub fn into_owned(self) -> AzaJsonNumber<'static> {
        match self {
            Self::Double(d) => AzaJsonNumber::Double(d),
            Self::Exact(t) => AzaJsonNumber::Exact(Cow::Owned(t.into_owned())),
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
        self.0.get(key).is_some()
    }

    /// The value of a member, by UTF-8 text or UTF-16 code units, without allocating a lookup key.
    /// The same key comparison serves lookup and duplicate replacement, including lone surrogates.
    #[must_use]
    pub fn get<'key>(&self, key: impl Into<AzaJsonString<'key>>) -> Option<AzaJson<'v>> {
        self.0.get(&key.into())
    }

    /// The member at `position` in source order, for walks that step through members by index.
    pub(crate) fn member(&self, position: usize) -> (AzaJsonString<'v>, AzaJson<'v>) {
        self.0.member(position)
    }

    /// The members, in source order. An iterator rather than a slice, because members are stored
    /// as key and value nodes of one range, which has no `(key, value)` pairs to lend.
    #[must_use]
    pub fn members(&self) -> AzaJsonMembers<'v> {
        AzaJsonMembers {
            range: self.0,
            cursor: self.0.cursor(),
            next: 0,
            end: self.0.len(),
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

/// An object's members in source order, as [`AzaJsonObject::members`] lends them: key and value
/// node pairs `next..end` of one range.
#[derive(Clone)]
pub struct AzaJsonMembers<'v> {
    range: Members<'v>,
    // The next member's key node in a yy object (`Members::cursor`), so a walk steps once per member.
    cursor: usize,
    // Member ordinals, so both stores count the same way.
    next: usize,
    end: usize,
    // The cursors of the members left, once the walk goes from the end (`Members::cursors`).
    back: Vec<usize>,
}

impl core::fmt::Debug for AzaJsonMembers<'_> {
    fn fmt(&self, f: &mut core::fmt::Formatter<'_>) -> core::fmt::Result {
        f.debug_list().entries(self.clone()).finish()
    }
}

impl<'v> Iterator for AzaJsonMembers<'v> {
    type Item = (AzaJsonString<'v>, AzaJson<'v>);

    fn next(&mut self) -> Option<Self::Item> {
        (self.next < self.end).then(|| {
            self.next += 1;
            self.range.step(&mut self.cursor, self.next - 1)
        })
    }

    fn size_hint(&self) -> (usize, Option<usize>) {
        let left = self.end - self.next;
        (left, Some(left))
    }

    fn nth(&mut self, n: usize) -> Option<Self::Item> {
        if self.range.cursor() != 0 {
            // A yy cursor moves one value at a time.
            for _ in 0..n {
                self.next()?;
            }
            return self.next();
        }
        self.next = self.next.saturating_add(n).min(self.end);
        self.next()
    }
}

impl DoubleEndedIterator for AzaJsonMembers<'_> {
    fn next_back(&mut self) -> Option<Self::Item> {
        if self.next >= self.end {
            return None;
        }
        if self.back.is_empty() {
            self.back = self.range.cursors(self.cursor, self.end - self.next);
        }
        self.end -= 1;
        Some(match self.back.pop() {
            Some(mut cursor) => self.range.step(&mut cursor, self.end),
            None => self.range.member(self.end),
        })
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
    pub fn get(&self, index: usize) -> Option<AzaJson<'v>> {
        (index < self.0.len()).then(|| self.0.get(index))
    }

    /// The items, in source order.
    #[must_use]
    #[inline]
    pub fn iter(&self) -> AzaJsonItems<'v> {
        AzaJsonItems {
            range: self.0,
            cursor: self.0.cursor(),
            next: 0,
            end: self.0.len(),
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

/// An array's items in source order, as [`AzaJsonArray::iter`] lends them: item nodes
/// `next..end` of one range.
#[derive(Clone)]
pub struct AzaJsonItems<'v> {
    range: Items<'v>,
    // The next item's node in a yy array (`Items::cursor`), so a walk steps once per item.
    cursor: usize,
    next: usize,
    end: usize,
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
    // writer, which then paid a call per item (8.5% of `ours-write-only:file/canada` samples).
    #[inline]
    fn next(&mut self) -> Option<Self::Item> {
        (self.next < self.end).then(|| {
            self.next += 1;
            self.range.step(&mut self.cursor, self.next - 1)
        })
    }

    fn size_hint(&self) -> (usize, Option<usize>) {
        let left = self.end - self.next;
        (left, Some(left))
    }

    fn nth(&mut self, n: usize) -> Option<Self::Item> {
        if self.range.cursor() != 0 {
            // A yy cursor moves one value at a time.
            for _ in 0..n {
                self.next()?;
            }
            return self.next();
        }
        self.next = self.next.saturating_add(n).min(self.end);
        self.next()
    }
}

impl DoubleEndedIterator for AzaJsonItems<'_> {
    fn next_back(&mut self) -> Option<Self::Item> {
        if self.next >= self.end {
            return None;
        }
        if self.back.is_empty() {
            self.back = self.range.cursors(self.cursor, self.end - self.next);
        }
        self.end -= 1;
        Some(match self.back.pop() {
            Some(mut cursor) => self.range.step(&mut cursor, self.end),
            None => self.range.get(self.end),
        })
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
#[derive(Clone)]
pub enum AzaJson<'v> {
    /// `null`.
    Null,
    /// `true` or `false`.
    Bool(bool),
    /// A number, exact where a double would round.
    Number(AzaJsonNumber<'v>),
    /// A string or key.
    String(AzaJsonString<'v>),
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
        let mut value = self.clone();
        for token in pointer_tokens(pointer)? {
            value = match &value {
                Self::Object(object) => object.get(token.as_ref())?,
                Self::Array(items) => items.get(pointer_index(&token)?)?,
                _ => return None,
            };
        }
        Some(value)
    }

    /// The value of member `key` (the last one when it repeats), when this is an object.
    #[must_use]
    pub fn get(&self, key: &str) -> Option<Self> {
        match self {
            Self::Object(object) => object.get(key),
            _ => None,
        }
    }

    /// Item `index`, when this is an array.
    #[must_use]
    pub fn item(&self, index: usize) -> Option<Self> {
        match self {
            Self::Array(items) => items.get(index),
            _ => None,
        }
    }

    /// A string's text. `None` for any other value, and for a string holding a lone surrogate.
    #[must_use]
    pub fn text(&self) -> Option<Cow<'v, str>> {
        match self {
            Self::String(AzaJsonString::Text(text)) => Some(text.clone()),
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
        let mut value = self.clone();
        loop {
            value = match value {
                Self::Array(AzaJsonArray(Items::Yy(doc, at, _, reads)))
                | Self::Object(AzaJsonObject(Members::Yy(doc, at, _, reads))) => {
                    let leaf = crate::document::view::yy_value(doc, doc.next(at) - 1, reads);
                    return (!leaf.is_container()).then_some(leaf);
                }
                // A built document stores siblings together in index order.
                Self::Array(items) => items.iter().next_back()?,
                Self::Object(object) => object.members().next_back()?.1,
                leaf => return Some(leaf),
            };
        }
    }

    pub(crate) fn is_container(&self) -> bool {
        matches!(self, Self::Array(_) | Self::Object(_))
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

    /// The depth-first walk every read of this value is written over.
    pub(crate) fn events(&self) -> Events<'v> {
        Events {
            next: Some(self.clone()),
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
        // The source objects being copied, innermost last: a collision names the earlier source
        // key, which sits at the position the replaced key collided with.
        let mut objects: Vec<AzaJsonObject<'_>> = Vec::new();
        for event in self.events() {
            match event {
                Event::Value(Self::Array(_)) => out.open_array(),
                Event::Value(Self::Object(object)) => {
                    objects.push(object);
                    out.open_object_like(object.null_prototype());
                }
                Event::Value(Self::String(text)) => out.value(AzaJson::String(lossy(text))),
                Event::Value(leaf) => out.value(leaf_owned(leaf)),
                Event::Key(_, key) => {
                    let replaced = lossy(key.clone());
                    // A duplicate the source itself wrote was already resolved by recovery, so any
                    // equality here is replacement's doing.
                    if let Some(at) = out.position(&replaced)
                        && let Some(object) = objects.last()
                    {
                        return Err(AzaJsonKeyCollision {
                            first: object.member(at).0.clone().into_owned(),
                            second: key.clone().into_owned(),
                        });
                    }
                    out.key(replaced);
                }
                Event::Item(_) => {}
                Event::End(end) => {
                    if matches!(end, Self::Object(_)) {
                        objects.pop();
                    }
                    out.close();
                }
            }
        }
        Ok(out
            .finish()
            .unwrap_or_else(|| AzaJsonDocument::from(AzaJson::Null)))
    }
}

/// A leaf detached from the source; containers never reach this (callers open them).
fn leaf_owned(leaf: AzaJson<'_>) -> AzaJson<'static> {
    match leaf {
        AzaJson::Number(n) => AzaJson::Number(n.into_owned()),
        AzaJson::String(s) => AzaJson::String(s.into_owned()),
        AzaJson::Bool(b) => AzaJson::Bool(b),
        AzaJson::Undefined => AzaJson::Undefined,
        // `Null`, and containers, which every caller opens before reaching here; writing the arm
        // out keeps this function total without a panic path.
        AzaJson::Null | AzaJson::Array(_) | AzaJson::Object(_) => AzaJson::Null,
    }
}

/// One step of a depth-first walk over a value, from [`AzaJson::events`].
pub(crate) enum Event<'v> {
    /// A value begins. A leaf is whole; a container's members follow, then [`Event::End`].
    Value(AzaJson<'v>),
    /// The next item of the innermost array, by position.
    Item(usize),
    /// The next member of the innermost object, by position and key.
    Key(usize, AzaJsonString<'v>),
    /// The innermost container ends.
    End(AzaJson<'v>),
}

/// The depth-first walk behind every read of a value; its stack lives on the heap, one entry per
/// open container.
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
                self.open.push((value.clone(), 0, cursor));
            }
            return Some(Event::Value(value));
        }
        let (container, at, cursor) = self.open.last_mut()?;
        let step = *at;
        match container {
            AzaJson::Array(items) if step < items.len() => {
                *at += 1;
                self.next = Some(items.0.step(cursor, step));
                return Some(Event::Item(step));
            }
            AzaJson::Object(object) if step < object.len() => {
                *at += 1;
                let (key, value) = object.0.step(cursor, step);
                self.next = Some(value);
                return Some(Event::Key(step, key));
            }
            _ => {}
        }
        self.open.pop().map(|(container, ..)| Event::End(container))
    }
}

/// Zips the two walks: equal when every step matches, comparing containers by kind and size (their
/// members follow as later steps) and leaves by value.
impl PartialEq for AzaJson<'_> {
    fn eq(&self, other: &Self) -> bool {
        let mut theirs = other.events();
        for mine in self.events() {
            let same = match (mine, theirs.next()) {
                (Event::Value(a), Some(Event::Value(b))) => match (a, b) {
                    (Self::Null, Self::Null) | (Self::Undefined, Self::Undefined) => true,
                    (Self::Bool(a), Self::Bool(b)) => a == b,
                    (Self::Number(a), Self::Number(b)) => a == b,
                    (Self::String(a), Self::String(b)) => a == b,
                    (Self::Array(a), Self::Array(b)) => a.len() == b.len(),
                    (Self::Object(a), Self::Object(b)) => {
                        a.len() == b.len() && a.null_prototype() == b.null_prototype()
                    }
                    _ => false,
                },
                (Event::Key(_, a), Some(Event::Key(_, b))) => a == b,
                (Event::Item(_), Some(Event::Item(_))) | (Event::End(_), Some(Event::End(_))) => {
                    true
                }
                _ => false,
            };
            if !same {
                return false;
            }
        }
        theirs.next().is_none()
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
/// close it, and [`Self::finish`] returns the [`AzaJsonDocument`]. Producers write through this
/// instead of editing built values, because the Document that replaces the heap tree (D0) builds
/// the same way and never edits a closed range. A repeated key keeps its first position and takes
/// the last value, as JavaScript assignment does.
#[derive(Default)]
pub struct AzaJsonBuilder<'a> {
    nodes: DocumentBuilder<'a>,
    /// Open containers, outermost first, each with the key awaiting its value. A key is written
    /// only when its value arrives, so a key with no value never leaves a member half-made.
    open: Vec<(Open, Option<AzaJsonString<'a>>)>,
    root: Option<Node>,
}

impl<'a> AzaJsonBuilder<'a> {
    /// Opens an array; its items follow, then [`Self::close`].
    pub fn open_array(&mut self) {
        let open = self.nodes.open(Kind::Array, false);
        self.open.push((open, None));
    }

    /// Opens an object; each member follows as [`Self::key`] then its value, then [`Self::close`].
    pub fn open_object(&mut self) {
        self.open_object_like(false);
    }

    /// [`Self::open_object`] keeping a copied object's JavaScript prototype shape, which only
    /// the canonical form and the byte boundary read; a Rust caller never chooses it.
    pub(crate) fn open_object_like(&mut self, null_prototype: bool) {
        let open = self.nodes.open(Kind::Object, null_prototype);
        self.open.push((open, None));
    }

    /// The key of the next member of the innermost object.
    pub fn key(&mut self, key: AzaJsonString<'a>) {
        if let Some((_, slot)) = self.open.last_mut() {
            *slot = Some(key);
        }
    }

    /// Adds a whole value: the root, the next array item, or the value of the pending key. A
    /// container is copied in, borrowing its text from the document it came from.
    pub fn value(&mut self, value: AzaJson<'a>) {
        let node = if value.is_container() {
            self.nodes.copy(value)
        } else {
            self.nodes.leaf(value)
        };
        self.place(node);
    }

    fn place(&mut self, node: Node) {
        let Some((open, key)) = self.open.last_mut() else {
            self.root = Some(node);
            return;
        };
        if open.is_object() {
            debug_assert!(key.is_some(), "an object member without a key");
            let Some(key) = key.take() else {
                return;
            };
            self.nodes.push_key(open, key);
        }
        self.nodes.place(Some(open), node);
    }

    /// Adds a whole document by moving its tables in: its text is never copied.
    #[cfg(any(feature = "schema", feature = "normalize", feature = "edit"))]
    pub(crate) fn document(&mut self, value: AzaJsonDocument<'a>) {
        let node = match value.0.into_store() {
            Store::Scalar(scalar) => return self.value(scalar.value()),
            Store::Doc { document, root } => self
                .nodes
                .append(alloc::sync::Arc::unwrap_or_clone(document), root),
            // A yy value is read through its view and copied in.
            Store::Yy { doc, at, reads } => {
                let owned = AzaJsonDocument::from(crate::document::view::yy_value(&doc, at, reads))
                    .into_owned();
                let Store::Doc { document, root } = owned.0.into_store() else {
                    return;
                };
                self.nodes.append(
                    alloc::sync::Arc::unwrap_or_clone(document).into_owned(),
                    root,
                )
            }
        };
        self.place(node);
    }

    /// Where `key` already sits in the innermost open object, before it is added.
    pub(crate) fn position(&self, key: &AzaJsonString<'_>) -> Option<usize> {
        let (open, _) = self.open.last()?;
        open.is_object()
            .then(|| self.nodes.member(open, key))
            .flatten()
    }

    /// Closes the innermost open container.
    pub fn close(&mut self) {
        if let Some((open, _)) = self.open.pop() {
            let node = self.nodes.close(open);
            self.place(node);
        }
    }

    /// The built value; `None` when nothing was added. Containers still open are dropped.
    #[must_use]
    pub fn finish(self) -> Option<AzaJsonDocument<'a>> {
        debug_assert!(self.open.is_empty(), "finish with an open container");
        let root = self.root?;
        let (document, root) = self.nodes.finish(root);
        Some(AzaJsonDocument::from_parts(document, root))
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

/// Where the value lives: a source slice, our Document, or a yy document delivered without
/// converting (public types never shape a route, `rust/AGENTS.md`).
#[derive(Clone)]
pub(crate) enum Store<'a> {
    Scalar(crate::stored::SourceScalar<'a>),
    Doc {
        /// Behind a pointer: outcomes and failures carry a document by value, and five tables
        /// inline would make every one of them large to move. Shared (`Arc`, not `Box`) so the
        /// matches of one selected parse can all read the parse's own Document instead of each
        /// copying its value into a new one (`Builder::share`); clones are then a reference
        /// count, and `into_owned` copies only this root's subtree when the Document is shared.
        document: alloc::sync::Arc<Document<'a>>,
        /// The root's node index in `document`.
        root: usize,
    },
    /// A value of a yy document (`crate::yy`): whole input the yy reader parsed, read in place.
    Yy {
        doc: alloc::sync::Arc<crate::yy::Doc>,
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

    pub(crate) fn from_parts(document: Document<'a>, root: usize) -> Self {
        Self::of(Store::Doc {
            document: alloc::sync::Arc::new(document),
            root,
        })
    }

    /// The root of a yy document (`parse/verbs.rs` `yy_whole`).
    pub(crate) fn yy(doc: crate::yy::Doc, reads: crate::stored::Reads) -> Self {
        Self::of(Store::Yy {
            doc: crate::yy::shared(doc),
            at: crate::yy::Doc::ROOT,
            reads,
        })
    }

    /// The yy document this value stands in, its index there, and how it reads.
    #[cfg(feature = "select")]
    pub(crate) fn into_yy(
        self,
    ) -> Option<(
        alloc::sync::Arc<crate::yy::Doc>,
        usize,
        crate::stored::Reads,
    )> {
        match self.0.into_store() {
            Store::Yy { doc, at, reads } => Some((doc, at, reads)),
            Store::Doc { .. } | Store::Scalar(_) => None,
        }
    }

    /// A root of a yy document other roots share (one `parse_many` batch).
    #[inline]
    pub(crate) fn yy_shared(
        doc: alloc::sync::Arc<crate::yy::Doc>,
        at: usize,
        reads: crate::stored::Reads,
    ) -> Self {
        Self::of(Store::Yy { doc, at, reads })
    }

    /// The yy document it is a value of; `None`: it is one of our own.
    pub(crate) fn yy_doc(&self) -> Option<&crate::yy::Doc> {
        match self.0.store() {
            crate::stored::StoreRef::Yy(doc, ..) => Some(doc),
            crate::stored::StoreRef::Doc { .. } | StoreRef::Scalar(_) => None,
        }
    }

    /// See [`crate::stored::Packed::yy_alone`].
    #[inline]
    pub(crate) fn yy_alone(&mut self) -> Option<&mut crate::yy::Doc> {
        self.0.yy_alone()
    }

    /// Has `change` write in the yy document it is a value of; whether it did.
    pub(crate) fn change_yy(
        &mut self,
        change: impl FnOnce(&mut alloc::sync::Arc<crate::yy::Doc>) -> bool,
    ) -> bool {
        self.0.change_yy(change)
    }

    fn null() -> Self {
        let mut nodes = DocumentBuilder::default();
        let root = nodes.leaf(AzaJson::Null);
        let (document, root) = nodes.finish(root);
        Self::from_parts(document, root)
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

    /// An array of whole documents, moved in, so producers composing owned values copy nothing.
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
            StoreRef::Doc { .. } | StoreRef::Scalar(_) => None,
        }
    }

    #[cfg(feature = "serde")]
    /// The address of the padded input copy the adopted parse's strings point into; `None` when
    /// they point into the input itself (our reader's Document). Typed borrowing maps through it.
    pub(crate) fn copy_base(&self) -> Option<usize> {
        self.0.copy_base()
    }

    /// Hands each item or member of this container over as a document of its own, sharing this one's
    /// storage.
    #[cfg(feature = "edit")]
    pub(crate) fn each_child(&self, mut take: impl FnMut(Option<AzaJsonString<'a>>, Self)) {
        match self.clone().0.into_store() {
            Store::Scalar(_) => {}
            Store::Yy { doc, at, reads } => {
                let object = doc.kind(at) == crate::yy::Kind::Object;
                let mut child = at + 1;
                for _ in 0..doc.len(at) {
                    let key = object.then(|| {
                        let key = AzaJsonString::from_wtf8(doc.bytes(child).to_vec().into());
                        child += 1;
                        key
                    });
                    take(key, Self::yy_shared(doc.clone(), child, reads));
                    child = doc.next(child);
                }
            }
            Store::Doc { document, root } => {
                let node = document.nodes[root];
                let range = crate::document::view::Range::new(&document, node);
                let object = node.kind() == Kind::Object;
                let step = if object { 2 } else { 1 };
                for at in (range.first()..range.first() + range.count()).step_by(step) {
                    let key = object.then(|| document.text_value(document.nodes[at]));
                    take(key, Self::shared(document.clone(), at + step - 1));
                }
            }
        }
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
                match alloc::sync::Arc::get_mut(&mut doc) {
                    Some(own) => own.replace_values(sorted),
                    None => doc = alloc::sync::Arc::new(doc.with_values(sorted)),
                }
                Self::of(Store::Yy {
                    doc,
                    at: crate::yy::Doc::ROOT,
                    reads,
                })
            }
            Store::Doc { document, root } => {
                let mut out = AzaJsonBuilder::default();
                let object = |node: usize| document.nodes[node].kind() == Kind::Object;
                // What is left to write, last first: a value, a member's key, or a closer.
                enum Left {
                    Value(usize),
                    Key(usize),
                    Close,
                }
                let mut left = alloc::vec![Left::Value(root)];
                while let Some(next) = left.pop() {
                    let at = match next {
                        Left::Value(at) => at,
                        Left::Key(at) => {
                            out.key(document.text_value(document.nodes[at]));
                            continue;
                        }
                        Left::Close => {
                            out.close();
                            continue;
                        }
                    };
                    let node = document.nodes[at];
                    if !matches!(node.kind(), Kind::Object | Kind::Array) {
                        let node = out.nodes.copy_from(&document, node);
                        out.place(node);
                        continue;
                    }
                    let range = crate::document::view::Range::new(&document, node);
                    let nodes = range.first()..range.first() + range.count();
                    left.push(Left::Close);
                    if object(at) {
                        out.open_object_like(range.null_prototype());
                        let mut keys: Vec<usize> = nodes.step_by(2).collect();
                        keys.sort_by(|&a, &b| {
                            let name = |at: usize| document.text_bytes(document.nodes[at]);
                            name(a).cmp(name(b))
                        });
                        left.extend(
                            keys.iter()
                                .rev()
                                .flat_map(|&key| [Left::Value(key + 1), Left::Key(key)]),
                        );
                    } else {
                        out.open_array();
                        left.extend(nodes.rev().map(Left::Value));
                    }
                }
                out.finish().unwrap_or_else(Self::null)
            }
        }
    }

    /// The value, to match on and read.
    #[must_use]
    #[inline]
    pub fn root(&self) -> AzaJson<'_> {
        match self.0.store() {
            StoreRef::Scalar(scalar) => scalar.value(),
            StoreRef::Doc { document, root } => document.value(root),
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
    /// What a consumer keeping a value past the parse needs, and what a STREAM needs at every chunk
    /// boundary: the buffer grows, so nothing may still borrow it when it does. Already-owned parts
    /// move rather than copy, so a value crossing many boundaries is copied once, not once per
    /// chunk.
    #[must_use]
    pub fn into_owned(self) -> AzaJsonDocument<'static> {
        let (document, root) = match self.0.into_store() {
            Store::Scalar(scalar) => {
                let mut out = DocumentBuilder::default();
                let root = out.leaf(scalar.value());
                let (document, root) = out.finish(root);
                return AzaJsonDocument::from_parts(document, root);
            }
            Store::Doc { document, root } => (document, root),
            // The port tree owns its bytes (a padded copy of the input), so it borrows nothing.
            // The yy document owns its text (a padded copy of the input).
            Store::Yy { doc, at, reads } => {
                return AzaJsonDocument::of(Store::Yy { doc, at, reads });
            }
        };
        match alloc::sync::Arc::try_unwrap(document) {
            Ok(document) => AzaJsonDocument::of(Store::Doc {
                document: alloc::sync::Arc::new(document.into_owned()),
                root,
            }),
            // Other matches still read this Document: copy only this root's subtree, never the
            // whole Document once per match.
            Err(shared) => {
                let mut out = DocumentBuilder::default();
                let root = out.copy_from(&shared, shared.nodes[root]);
                let (document, root) = out.finish(root);
                AzaJsonDocument::from_parts(document, root).into_owned()
            }
        }
    }

    /// A root inside a Document other documents also read (`Builder::share`).
    pub(crate) fn shared(document: alloc::sync::Arc<Document<'a>>, root: usize) -> Self {
        Self::of(Store::Doc { document, root })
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

/// Copies the value into a document of its own, borrowing its text from where it came from.
impl<'a> From<AzaJson<'a>> for AzaJsonDocument<'a> {
    fn from(value: AzaJson<'a>) -> Self {
        let mut out = AzaJsonBuilder::default();
        out.value(value);
        // `value` always adds the root, so `finish` has one; `null` only satisfies the type.
        out.finish().unwrap_or_else(Self::null)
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

/// Text stays as it is; WTF-8 converts, with `MALFORMED_BYTE` for each byte of an unpaired surrogate.
fn lossy(text: AzaJsonString<'_>) -> AzaJsonString<'static> {
    match text {
        AzaJsonString::Wtf8(_) => AzaJsonString::Text(Cow::Owned(text.lossy_text().into_owned())),
        text => text.into_owned(),
    }
}
