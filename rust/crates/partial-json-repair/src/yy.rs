//! yyjson's reader and document layout, rebuilt in Rust for the whole-parse rows yyjson leads.
//! Design taken from yyjson 0.13.0 `src/yyjson.c`
//! (`yyjson_read_opts`, `read_root_minify`, `read_str_opt`, `read_num_raw`, `is_utf8_seq*`; read
//! 2026-12-07); no C is copied or linked (`rust/docs/rival-copies.md`: rivals in other languages
//! are rebuilt from their design).
//!
//! What makes it fast, each kept on purpose:
//! - Every value is written ONCE, in preorder, into one array sized from the input length (one
//!   value per six input bytes, grown by half when short). sonic-rs instead pushes nodes on
//!   a stack and copies each container's children into a fresh arena block on close; switching
//!   that copy off priced it at about half of yyjson's lead.
//! - A container's value is written once too, when it closes, with its size in values, so skipping one is one
//!   add. What is open stands on a stack beside the loop ([`Open`]). yyjson keeps it in the values and has no
//!   stack: each closer then waits for the one before it, 1.3 times the cycles on deep lists on Arm.
//! - A state per position (array value, array separator, object key, colon, object value, object
//!   separator), so no step asks which container it is in; whitespace is tested only after the
//!   expected token misses, which suits minified input.
//! - Strings: sixteen table tests per round over plain bytes; non-ASCII checked by masks on a
//!   four-byte load, looping over runs of one sequence width (text in one script repeats a
//!   width); escapes unescaped in place in the padded copy.
//! - Numbers stay as their source text (the delivery `ours` gives), scanned by digit table.
//!
//! Not this reader's job: damaged input. It returns `None` at the first byte it cannot place and
//! the caller's recovering route reads the input. No check here exists to judge conformance: a
//! test stays only where the value depends on it (where a token ends, whether a byte sequence is
//! text), which is why control bytes inside strings are kept as text.

use alloc::string::String;
use alloc::vec::Vec;

use crate::chars::{CommentEnd, comment_end};
use crate::number::{Holds, NumberRead};
use kept::Becomes;

#[cfg(feature = "select")]
pub(crate) mod at_path;
mod batch;
pub(crate) mod build;
#[cfg(feature = "serde")]
pub(crate) mod escape;
#[cfg(feature = "select")]
mod excerpts;
#[cfg(feature = "select")]
pub(crate) mod found;
mod kept;
pub(crate) mod members;
pub(crate) mod names;
pub(crate) mod on_demand;
#[cfg(feature = "std")]
pub(crate) mod on_threads;
#[cfg(feature = "select")]
mod once;
mod places;
mod shared;
pub(crate) use batch::{Batch, Line};
pub(crate) use places::Name;
use shared::spare_buffers;
pub use shared::{DocHandle, SharedDoc};
pub(crate) mod precedent;
/// Damaged and cut input, read into the same document.
pub(crate) mod recover;
pub(crate) mod roots;
#[cfg(feature = "select")]
pub(crate) mod search;
#[cfg(feature = "select")]
pub(crate) mod stands;

/// Zero bytes after the copied input. The string loop reads sixteen bytes past a position still
/// inside the input and stops at a zero, the four-byte loads read three past one; 64 covers both
/// with room, so no read needs a bounds test.
const PAD: usize = 64;
/// yyjson's minified estimate: one value per six input bytes.
const BYTES_PER_VAL: usize = 6;
const NONE: usize = usize::MAX;
/// A flag in a string's kind byte: its bytes hold a lone surrogate escape (WTF-8).
const LONE: u8 = 0x80;
/// A flag in a string's kind byte: it holds no control byte, quote or backslash, so the writer copies
/// it with no escape test (yyjson's `NOESC`). Only the tagging read (`Reader<_, true>`), chosen by a
/// caller who will write, looks for control bytes.
const NOESC: u8 = 0x40;
/// A flag in a string's kind byte: it was read to its quote past no escape, so it holds no quote and
/// no backslash, and the writer looks for control bytes only. Free to every read: the scan stops at
/// both, and the flag is part of the constant the read writes.
const QUOTELESS: u8 = 0x20;
/// The same bit on a [`Kind::Float`] that [`fast_number`] answers: that double holds the number.
const HELD: u8 = LONE;
/// As [`HELD`]: no double does.
const LOST: u8 = NOESC;
/// Where the flags of a [`Kind::Kept`] stand, which are its [`Holds`].
const HOLDS: u32 = FLAGS.trailing_zeros();
/// What a kind byte holds beside the kind.
const FLAGS: u8 = LONE | NOESC | QUOTELESS;

#[cfg(test)]
std::thread_local! {
    static QUOTE_LOOKAHEAD: core::cell::Cell<usize> = const { core::cell::Cell::new(0) };
}

#[test]
fn a_clean_prefix_is_not_scanned_again_at_a_pause() {
    use crate::{AzaJsonParser, AzaJsonProgress};
    use core::num::NonZeroUsize;
    let slices = NonZeroUsize::new(4096_usize.div_ceil(crate::parse::WHOLE_INPUT_SLICE)).unwrap();
    for head in ["[1,", "[", "{\"key\":", "{"]
        .into_iter()
        .flat_map(|head| ["", "\\n"].map(|escape| alloc::format!("{head}\"{escape}")))
    {
        let source = alloc::format!("{head}{}\"", "x".repeat(8192));
        QUOTE_LOOKAHEAD.set(0);
        let parser = AzaJsonParser::default();
        let step = parser.operation(source.as_bytes()).step(slices);
        assert!(matches!(step, AzaJsonProgress::Paused(_)));
        assert_eq!(QUOTE_LOOKAHEAD.get(), 0, "{head}");
    }
}

/// Where the next unescaped delimiter stands. At a slice edge, return the first byte
/// still to inspect. A trailing backslash protects the next slice's first byte.
fn quote_or_resume(bytes: &[u8], mut at: usize, quote: u8) -> usize {
    #[cfg(test)]
    QUOTE_LOOKAHEAD.set(QUOTE_LOOKAHEAD.get() + bytes.len().saturating_sub(at));
    while at < bytes.len() {
        at += partial_json_repair_kernels::string_stop(&bytes[at..]);
        match bytes.get(at) {
            None => break,
            Some(&byte) if byte == quote => break,
            Some(b'\\') => at += 2,
            _ => at += 1,
        }
    }
    at
}

/// A value's kind, in the low byte of [`Val::tag`].
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
#[repr(u8)]
pub enum Kind {
    /// `null`.
    Null = 1,
    /// `false`.
    False = 2,
    /// `true`.
    True = 3,
    /// A number, kept as its source text.
    Number = 4,
    /// A string, unescaped.
    Str = 5,
    /// An array.
    Array = 6,
    /// An object: its members are key string then value, in order.
    Object = 7,
    /// A non-negative integer that fits `u64`: an answer of [`fast_number`], which no document holds.
    Uint = 8,
    /// A negative integer that fits `i64`, as the one before.
    Int = 9,
    /// Any number of a built value, or any other answer of [`fast_number`]: the nearest double.
    Float = 10,
    /// `undefined`, `NaN` or an infinity (`scalars::NonJson`), which only recovery reads.
    NonJson = 11,
    /// A number a double holds exactly, converted as it was read ([`crate::AzaJsonNumbers`]), and where its
    /// text stands ([`Val::converted`]).
    Double = 12,
    /// A number no double holds, looked at as it was read. Beside its text it keeps the integer it is or the
    /// nearest double, which the flags tell apart ([`Val::read`]).
    Kept = 13,
}

/// One 16-byte value. `tag`: kind in the low byte, above it the byte length of a string or
/// number, or a container's child count (members, for an object). `payload`: the offset of a
/// string's or number's bytes in the document text, or a container's subtree size in values
/// (itself included). Where a read stops an open container links to its parent. In a
/// growing document the stack owns those links and `NONE` means the current end.
///
/// A [`Kind::Double`] or [`Kind::Kept`] holds what it was read as in `payload`. Its text is told by the tag alone:
/// the length in the second byte, the offset in the six above.
#[derive(Clone, Copy, Debug)]
pub struct Val {
    tag: u64,
    payload: u64,
}

impl Val {
    /// `double`, spelled by the `len` bytes at `place`. `None`: the tag has no room for that length.
    #[inline(always)]
    fn converted(double: f64, len: u64, place: u64) -> Option<Self> {
        (len <= 0xff).then_some(Self {
            tag: place << 16 | len << 8 | Kind::Double as u64,
            payload: double.to_bits(),
        })
    }

    /// A number no double holds, spelled by the `len` bytes at `place`. `None`: nothing is known of it, or the tag
    /// has no room for that length.
    #[inline(always)]
    fn kept(read: NumberRead, len: u64, place: u64) -> Option<Self> {
        (len <= 0xff && read.holds != Holds::Unknown).then_some(Self {
            tag: place << 16 | len << 8 | (read.holds as u64) << HOLDS | Kind::Kept as u64,
            payload: read.bits(),
        })
    }

    /// What a [`Kind::Kept`] was read as.
    #[inline(always)]
    pub(crate) fn read(self) -> NumberRead {
        debug_assert!(self.kind() == Kind::Kept);
        let holds = match self.tag as u8 >> HOLDS {
            1 => Holds::Whole,
            2 => Holds::Negative,
            _ => Holds::Nearest,
        };
        NumberRead::from_bits(holds, self.payload)
    }

    /// Whether the tag tells where the text of the number stands: [`Kind::Double`] and [`Kind::Kept`].
    #[inline(always)]
    fn is_converted(self) -> bool {
        self.tag as u8 & !FLAGS >= Kind::Double as u8
    }

    /// A converted number whose text was moved `by` bytes on.
    #[cfg(feature = "std")]
    #[inline(always)]
    fn converted_behind(self, by: usize) -> Self {
        Self {
            tag: self.tag + ((by as u64) << 16),
            ..self
        }
    }

    /// What [`fast_number`] answered as the double an ordinary view gives, where nothing of the number is
    /// lost in it: the rule is that of `number::proven`.
    #[inline(always)]
    #[expect(clippy::cast_precision_loss, reason = "at most 2^53, so exact")]
    fn exact_double(self) -> Option<f64> {
        /// Every integer up to here is a double.
        const EXACT: u64 = 1 << 53;
        match self.tag as u8 {
            kind if kind & !HELD == Kind::Float as u8 => {
                let double = f64::from_bits(self.payload);
                (kind & HELD != 0 || crate::number::has_fraction(double)).then_some(double)
            }
            kind if kind == Kind::Uint as u8 => {
                (self.payload <= EXACT).then_some(self.payload as f64)
            }
            kind if kind == Kind::Int as u8 => {
                let size = self.payload.wrapping_neg();
                (size <= EXACT).then_some(-(size as f64))
            }
            _ => None,
        }
    }

    /// The kind of a value a document holds.
    #[inline(always)]
    pub(crate) fn kind(self) -> Kind {
        let kind = self.tag as u8 & !FLAGS;
        debug_assert!(kind == kind_of(self.tag) as u8, "a value of kind {kind}");
        // SAFETY: a reader writes the values of a document, and each from a `Kind`. [`kind_of`] is for a
        // number that may have been declined: mapping what stands for none cost every step of a walk
        // four instructions.
        unsafe { core::mem::transmute::<u8, Kind>(kind) }
    }

    /// The double of a [`Kind::Float`] or [`Kind::Double`].
    #[inline(always)]
    pub(crate) fn double(self) -> f64 {
        debug_assert!(matches!(self.kind(), Kind::Float | Kind::Double));
        f64::from_bits(self.payload)
    }

    /// How many children a container has: members, for an object.
    #[inline(always)]
    pub(crate) fn len(self) -> usize {
        (self.tag >> 8) as usize
    }

    /// Whether a string holds a lone surrogate.
    #[inline(always)]
    pub(crate) fn lone_surrogate(self) -> bool {
        self.tag as u8 & LONE != 0
    }

    /// The same value with a converted number as the text it was read from, the form every step knows
    /// that moves, copies or repairs values.
    #[inline(always)]
    fn as_text(self) -> Self {
        if !self.is_converted() {
            return self;
        }
        Self {
            tag: self.tag & 0xff00 | Kind::Number as u64,
            payload: self.tag >> 16,
        }
    }
}

/// A parsed document: the padded, unescaped text and the values in preorder (root first).
///
/// Nothing in it changes behind a shared reference, and nothing that does may be put in it: one such
/// field, and the compiler reads both addresses anew for every value in each loop that also writes.
/// What readers find out about a document stands beside it, in [`SharedDoc`].
#[derive(Clone, Debug, Default)]
pub struct Doc {
    text: Vec<u8>,
    vals: Vec<Val>,
}

impl Doc {
    /// The root's index.
    pub const ROOT: usize = 0;

    /// These values, whose bytes stand in `text`.
    #[inline(always)]
    pub(crate) fn of(text: Vec<u8>, vals: Vec<Val>) -> Self {
        Self { text, vals }
    }

    /// The kind of value `at`.
    #[must_use]
    #[inline(always)]
    pub fn kind(&self, at: usize) -> Kind {
        self.vals[at].kind()
    }

    /// Value `at` as it is stored.
    #[inline(always)]
    pub(crate) fn stored(&self, at: usize) -> Val {
        self.vals[at]
    }

    /// Whether value `at` is a list or an object.
    #[inline(always)]
    pub(crate) fn holds_members(&self, at: usize) -> bool {
        holds_children(self.vals[at].tag)
    }

    /// Value `at` with no bounds check, for walks over indices the reader wrote.
    ///
    /// # Safety
    /// `at` is below the document's value count.
    #[inline(always)]
    pub(crate) unsafe fn val(&self, at: usize) -> Val {
        debug_assert!(at < self.vals.len(), "no value stands at {at}");
        // SAFETY: the caller's contract.
        unsafe { *self.vals.get_unchecked(at) }
    }

    /// [`Self::bytes_of`] with no bounds check.
    ///
    /// # Safety
    /// `v` is a string or a number of this document.
    #[inline(always)]
    pub(crate) unsafe fn spelled(&self, v: Val) -> &[u8] {
        debug_assert!(matches!(v.kind(), Kind::Str | Kind::Number));
        let start = v.payload as usize;
        let end = start + v.len();
        debug_assert!(end <= self.text.len(), "a value ends at {end}");
        // SAFETY: the reader wrote where the bytes stand after it had written them, and a document that is
        // lent does not shrink.
        unsafe { self.text.get_unchecked(start..end) }
    }

    /// Where the value behind the container `v` at `at` stands.
    #[inline(always)]
    pub(crate) fn behind(&self, v: Val, at: usize) -> usize {
        debug_assert!(holds_children(v.tag));
        match v.payload as usize {
            NONE => self.vals.len(),
            size => at + size,
        }
    }
}

/// Whether a value's tag is an array's or an object's.
#[inline(always)]
fn holds_children(tag: u64) -> bool {
    matches!(tag as u8 & !FLAGS, 6 | 7)
}

/// The kind a value's tag holds.
#[inline(always)]
fn kind_of(tag: u64) -> Kind {
    {
        match tag as u8 & !FLAGS {
            1 => Kind::Null,
            2 => Kind::False,
            3 => Kind::True,
            4 => Kind::Number,
            5 => Kind::Str,
            6 => Kind::Array,
            7 => Kind::Object,
            8 => Kind::Uint,
            9 => Kind::Int,
            11 => Kind::NonJson,
            12 => Kind::Double,
            13 => Kind::Kept,
            _ => Kind::Float,
        }
    }
}

impl Doc {
    /// A converted number's bits (`Uint`: the `u64`; `Int`: the `i64` as `u64`; `Float`: the
    /// double's bits).
    #[must_use]
    pub fn number_bits(&self, at: usize) -> u64 {
        self.vals[at].payload
    }

    /// A string's or number's bytes (a string's unescaped; a lone surrogate escape is WTF-8).
    #[must_use]
    pub fn bytes(&self, at: usize) -> &[u8] {
        self.bytes_of(self.vals[at])
    }

    /// [`Self::bytes`] of a value taken from this document.
    #[inline(always)]
    pub(crate) fn bytes_of(&self, v: Val) -> &[u8] {
        // Any other kind keeps its value where these keep their place in the text.
        debug_assert!(matches!(kind_of(v.tag), Kind::Str | Kind::Number));
        let start = v.payload as usize;
        &self.text[start..start + (v.tag >> 8) as usize]
    }

    /// A container's child count (members, for an object).
    #[must_use]
    pub fn len(&self, at: usize) -> usize {
        (self.vals[at].tag >> 8) as usize
    }

    /// String `at` as text, or `None` when it holds a lone surrogate (read [`Self::bytes`], WTF-8).
    #[must_use]
    pub fn text(&self, at: usize) -> Option<&str> {
        // SAFETY: the reader accepts a string only when its bytes are UTF-8 (checked by masks while
        // reading) or it flags them as holding a lone surrogate.
        (!self.lone_surrogate(at))
            .then(|| unsafe { core::str::from_utf8_unchecked(self.bytes(at)) })
    }

    /// The value a [`Kind::NonJson`] literal names.
    pub(crate) fn non_json(&self, at: usize) -> crate::scalars::NonJson {
        crate::scalars::NonJson::from_tag(self.vals[at].payload)
    }

    /// Number `at` as its source token.
    #[must_use]
    pub fn number(&self, at: usize) -> &str {
        // SAFETY: a number token holds only ASCII digits, signs, `.` and `e`.
        unsafe { core::str::from_utf8_unchecked(self.bytes_of(self.vals[at].as_text())) }
    }

    /// The digits of number `v`, one of this document.
    #[inline(always)]
    pub(crate) fn digits_of(&self, v: Val) -> &str {
        // SAFETY: as in [`Self::number`].
        unsafe { core::str::from_utf8_unchecked(self.bytes_of(v)) }
    }

    /// The double of a [`Kind::Float`] or [`Kind::Double`].
    #[inline(always)]
    pub(crate) fn double(&self, at: usize) -> f64 {
        self.vals[at].double()
    }

    /// Number `at` as its digits convert, and whether they did to the last. A declined token has no
    /// length.
    #[inline(always)]
    fn number_read(&self, v: Val) -> (Val, bool) {
        let start = v.payload as usize;
        // SAFETY: `text` holds the input plus `PAD` zero bytes, where digit reads stop; the token
        // is one `Reader::number` accepted, and `fast_number` only reads through the pointer.
        let read = unsafe { fast_number(self.text.as_ptr().add(start).cast_mut()) };
        (read, read.tag >> 8 == v.tag >> 8)
    }

    /// Number `at` where its conversion lost nothing: a 64-bit integer or a double with a fraction, by
    /// its kind and bits.
    #[cfg(feature = "serde")]
    #[inline]
    pub(crate) fn plain_number(&self, at: usize) -> Option<(Kind, u64)> {
        let (read, whole) = self.number_read(self.vals[at].as_text());
        let kind = kind_of(read.tag);
        let keeps =
            kind != Kind::Float || crate::number::has_fraction(f64::from_bits(read.payload));
        (whole && keeps).then_some((kind, read.payload))
    }

    /// [`Self::plain_number`] of a [`Kind::Double`]. An integer is one to serde, and `-0` and `5.0` are not, so the
    /// text decides wherever there is no fraction.
    #[cfg(feature = "serde")]
    #[inline]
    pub(crate) fn plain_double_as_written(&self, at: usize) -> Option<(Kind, u64)> {
        if crate::number::has_fraction(self.double(at)) {
            return Some((Kind::Float, self.vals[at].payload));
        }
        self.plain_number(at)
    }

    /// [`Self::plain_number`] of a [`Kind::Kept`].
    #[cfg(feature = "serde")]
    #[inline]
    pub(crate) fn plain_kept(&self, at: usize) -> Option<(Kind, u64)> {
        let read = self.vals[at].read();
        let bits = read.bits();
        match read.holds {
            Holds::Whole => Some((Kind::Uint, bits)),
            Holds::Negative => {
                let below = 0_i64.checked_sub_unsigned(bits)?;
                Some((Kind::Int, below.cast_unsigned()))
            }
            _ => None,
        }
    }

    /// Number `at`, exact when a double cannot hold it (`number::proven`'s verdict).
    #[must_use]
    #[inline(always)]
    pub(crate) fn number_value(&self, at: usize) -> crate::AzaJsonNumber<'_> {
        self.number_reads(self.vals[at]).number(|| self.number(at))
    }

    /// What number `v` reads as.
    ///
    /// Every spelling is answered here from one look at its digits. A chain of readers that each knew some
    /// spellings and passed on the rest read an id of eighteen digits five times.
    #[inline(always)]
    pub(crate) fn number_reads(&self, v: Val) -> NumberRead {
        let (start, len) = (v.payload as usize, v.len());
        if len <= 8 && start + 8 <= self.text.len() {
            // SAFETY: eight bytes from the start of the number on stand in the text, as was asked.
            let word = unsafe { load8(self.text.as_ptr().add(start)) };
            let negative = word as u8 == b'-';
            let sign = usize::from(negative);
            // Behind the sign the word ends in a zero, which is no part of the number.
            let first = (word >> (8 * sign)).to_le_bytes();
            if let Some(double) = partial_json_repair_kernels::short_number(&first, len - sign) {
                return NumberRead::double(if negative { -double } else { double });
            }
        }
        self.long_number(v)
    }

    /// [`Self::number_reads`] of a number of nine bytes and more, or with an exponent.
    ///
    /// Each other reader is called last and takes its arguments in registers. So a fraction, the usual long number,
    /// needs no stack frame.
    // By itself: it takes registers which the walk around it needs for every other kind of value.
    #[cfg(target_arch = "aarch64")]
    #[inline(never)]
    fn long_number(&self, v: Val) -> NumberRead {
        use partial_json_repair_kernels::{nearest_double, token_digits};
        /// A sign, nineteen digits and a point.
        const LONGEST: usize = 21;
        let (start, len) = (v.payload as usize, v.len());
        let end = start + len;
        if len > LONGEST || end < 32 || end > self.text.len() {
            return self.other_number(v);
        }
        // SAFETY: the thirty-two bytes before `end` stand in the text, as was asked, and so does the first of the
        // number, which is not empty.
        let (window, first) = unsafe {
            let text = self.text.as_ptr();
            (&*text.add(end - 32).cast::<[u8; 32]>(), *text.add(start))
        };
        let negative = first == b'-';
        let unsigned = len - usize::from(negative);
        // The known length spares the search for where the digits before and behind the point end.
        let Some((digits, places)) = (2..=20)
            .contains(&unsigned)
            .then(|| token_digits(window, unsigned))
            .flatten()
        else {
            return self.other_number(v);
        };
        if places != 0
            && let Some(double) = nearest_double(digits, places)
            && crate::number::has_fraction(double)
        {
            return NumberRead::double(if negative { -double } else { double });
        }
        if places == 0 && digits < 1 << 53 {
            return crate::number::Scaled::whole(digits, negative);
        }
        self.whole_number(v, digits, -(places as i32))
    }

    /// As on Arm, where the text has to tell where the digits end.
    #[cfg(not(target_arch = "aarch64"))]
    #[inline(never)]
    fn long_number(&self, v: Val) -> NumberRead {
        let from = self.text.get(v.payload as usize..).unwrap_or_default();
        let Some(scaled) = crate::number::Scaled::read(from, v.len()) else {
            return self.many_digits(v);
        };
        // Known by its size, as most integers are.
        if scaled.scale == 0 && scaled.digits < 1 << 53 {
            return crate::number::Scaled::whole(scaled.digits, scaled.negative);
        }
        match scaled.fraction() {
            Some(double) => NumberRead::double(double),
            None => self.whole_number(v, scaled.digits, scaled.scale),
        }
    }

    /// [`Self::number_reads`] of `v`, which is `digits` times ten to `scale` and whose double may be an integer.
    #[inline(never)]
    fn whole_number(&self, v: Val, digits: u64, scale: i32) -> NumberRead {
        let text = self.bytes_of(v);
        crate::number::Scaled {
            digits,
            scale,
            negative: text.first() == Some(&b'-'),
        }
        .reads(text)
    }

    /// [`Self::number_reads`] of a number with an exponent, or of many digits.
    #[cfg(target_arch = "aarch64")]
    #[inline(never)]
    fn other_number(&self, v: Val) -> NumberRead {
        let from = self.text.get(v.payload as usize..).unwrap_or_default();
        match crate::number::Scaled::read(from, v.len()) {
            Some(scaled) => scaled.reads(&from[..v.len()]),
            None => self.many_digits(v),
        }
    }

    /// [`Self::number_reads`] of a number of twenty digits and more.
    #[cold]
    #[inline(never)]
    fn many_digits(&self, v: Val) -> NumberRead {
        use sonic_number::ParserNumber;
        // SAFETY: a number token holds only ASCII digits, signs, `.` and `e`.
        let text = unsafe { core::str::from_utf8_unchecked(self.bytes_of(v)) };
        if crate::number::lost_by_its_end(text.as_bytes()) {
            return NumberRead::UNKNOWN;
        }
        let (read, whole) = self.number_read(v);
        // Most leave here with their text not looked at.
        if let Some(double) = read.exact_double().filter(|_| whole) {
            return NumberRead::double(double);
        }
        let parsed = Ok::<_, ()>(match kind_of(read.tag) {
            Kind::Uint => ParserNumber::Unsigned(read.payload),
            Kind::Int => ParserNumber::Signed(read.payload as i64),
            _ => ParserNumber::Float(f64::from_bits(read.payload)),
        });
        match crate::number::proven_parsed(text, parsed, whole) {
            crate::AzaJsonNumber::Double(double) => NumberRead::double(double),
            crate::AzaJsonNumber::Exact(_) => NumberRead::UNKNOWN,
        }
    }

    /// Whether string `at` holds a lone surrogate (its bytes are WTF-8, not UTF-8).
    #[must_use]
    pub fn lone_surrogate(&self, at: usize) -> bool {
        self.vals[at].lone_surrogate()
    }

    /// The index just past value `at` and its whole subtree: its next sibling, if any.
    #[must_use]
    pub fn next(&self, at: usize) -> usize {
        let val = self.vals[at];
        if holds_children(val.tag) {
            self.behind(val, at)
        } else {
            at + 1
        }
    }

    /// Whether some object names a key twice. Under `duplicate_keys: Resolve` a document with no
    /// repeat answers exactly as under `Keep`, so the yy routes serve `Resolve` and decline only
    /// when this is true.
    ///
    /// One pass over the values: each object's keys are compared pairwise up to 8 members (no
    /// allocation), else sorted once in a buffer reused across objects. A hash set would also be
    /// linear, but std's hasher costs more per short key than a sort of a few dozen slices.
    pub(crate) fn repeats_key(&self) -> bool {
        self.repeats_key_in(0, self.vals.len())
    }

    /// Which of the values `within` are strings that read `name`, keys included: nearly all others are told
    /// by their tag alone.
    #[inline(always)]
    pub(crate) fn that_read<'d>(
        &'d self,
        name: Name<'d>,
        within: core::ops::Range<usize>,
    ) -> impl Iterator<Item = usize> + 'd {
        let tag = (name.len() as u64) << 8 | Kind::Str as u64;
        let vals = within.clone().zip(&self.vals[within]);
        vals.filter(move |(_, val)| val.tag & !u64::from(FLAGS) == tag && self.reads(**val, name))
            .map(|(at, _)| at)
    }

    /// Whether some member key among values `from..to` passes `bad` (keys as their stored bytes).
    /// A selection under a dangerous-key policy tests only the keys it reads, never the document.
    pub(crate) fn any_key_in(&self, from: usize, to: usize, bad: impl Fn(&[u8]) -> bool) -> bool {
        for at in from..to {
            if self.kind(at) != Kind::Object {
                continue;
            }
            let mut member = at + 1;
            for _ in 0..self.len(at) {
                if bad(self.bytes(member)) {
                    return true;
                }
                member = self.next(member + 1);
            }
        }
        false
    }

    /// [`Self::repeats_key`] over the objects among values `from..to` only: a selection reads
    /// only the objects it enumerates and the subtrees it delivers, so only those can change its
    /// answer under `Resolve` (a whole-document scan held 23% of `sel-opt-resolve`).
    pub(crate) fn repeats_key_in(&self, from: usize, to: usize) -> bool {
        // More keys than this are sorted: with more, most would meet another one's mark.
        const MARKED: usize = 64;
        let mut keys: Vec<&[u8]> = Vec::new();
        let mut marks = [0u64; MARKED];
        // So many of them, from the first, are of the keys of one object that repeats none.
        let mut apart = 0;
        for at in from..to {
            let tag = self.vals[at].tag;
            if tag as u8 & !FLAGS != Kind::Object as u8 {
                continue;
            }
            let count = (tag >> 8) as usize;
            if count < 2 {
                continue;
            }
            let mut member = at + 1;
            // Most records name the keys the one before named, in the same order.
            if count <= apart {
                let same = marks[..count].iter().all(|&mark| {
                    let same = self.mark_of(member) == mark;
                    member = self.next(member + 1);
                    same
                });
                if same {
                    continue;
                }
                member = at + 1;
            }
            if count <= MARKED {
                // Keys that differ nearly always differ in their marks, so few objects have two of
                // their keys compared. A mark kept as one bit tells most of them apart at once.
                let mut met = [0u64; 8];
                let first = member;
                for nth in 0..count {
                    let mark = self.mark_of(member);
                    let bit = mark >> (64 - 9);
                    let word = &mut met[(bit >> 6) as usize];
                    if *word >> (bit & 63) & 1 != 0 && marks[..nth].contains(&mark) {
                        let mut before = first;
                        for _ in 0..nth {
                            if self.bytes(before) == self.bytes(member) {
                                return true;
                            }
                            before = self.next(before + 1);
                        }
                    }
                    *word |= 1 << (bit & 63);
                    marks[nth] = mark;
                    member = self.next(member + 1);
                }
                apart = count;
                continue;
            }
            keys.clear();
            for _ in 0..count {
                keys.push(self.bytes(member));
                member = self.next(member + 1);
            }
            keys.sort_unstable();
            if keys.windows(2).any(|pair| pair[0] == pair[1]) {
                return true;
            }
        }
        false
    }

    /// The same for equal strings, and hardly ever for others: made of the length, the first eight
    /// bytes and the last.
    #[inline(always)]
    fn mark_of(&self, at: usize) -> u64 {
        const MIX: u64 = 0x9e37_79b9_7f4a_7c15;
        let val = self.vals[at];
        let (len, start) = ((val.tag >> 8) as usize, val.payload as usize);
        let eight = |at: usize| {
            if let Some(bytes) = self.text[at..].first_chunk::<8>() {
                return u64::from_le_bytes(*bytes);
            }
            // A text that still grows has nothing behind its last string.
            let mut bytes = [0; 8];
            let rest = &self.text[at..];
            bytes[..rest.len()].copy_from_slice(rest);
            u64::from_le_bytes(bytes)
        };
        // What stands behind a short string in the text is none of it.
        let mixed = if len < 8 {
            eight(start) & ((1 << (8 * len)) - 1)
        } else {
            eight(start) ^ eight(start + len - 8).rotate_left(29)
        };
        (mixed ^ len as u64).wrapping_mul(MIX)
    }

    /// Whether one of `paths` names anything from the value `from` on. `open`: the containers in front
    /// of it that may have gone on since, from the root inwards, each the last value of the one before.
    #[cfg(feature = "select")]
    pub(crate) fn holds_any(
        &self,
        paths: &impl crate::selector::Follow,
        mut state: u64,
        from: usize,
        open: &[usize],
    ) -> bool {
        use crate::selector::Label::Index;
        let holds = |at: usize| matches!(self.kind(at), Kind::Array | Kind::Object);
        // Containers with their state, the first child to look at and its number.
        let mut left: Vec<(usize, u64, usize, usize)> = Vec::new();
        if open.is_empty() && holds(Self::ROOT) {
            left.push((Self::ROOT, state, Self::ROOT + 1, 0));
        }
        // What is new in the innermost of them stands from `from` on, and in each other behind the
        // one inside it.
        let mut new_from = from;
        for &at in open.iter().rev() {
            let (mut child, mut new) = (new_from, 0);
            while child < self.next(at) {
                child = self.next(child + usize::from(self.kind(at) == Kind::Object));
                new += 1;
            }
            left.push((at, state, new_from, self.len(at) - new));
            new_from = self.next(at);
        }
        for depth in (0..left.len()).rev() {
            let (at, .., first) = left[depth];
            left[depth].1 = state;
            if let Some(&(inner, ..)) = depth.checked_sub(1).map(|depth| &left[depth]) {
                state = match self.kind(at) {
                    Kind::Object => paths.child_key(state, self.bytes(inner - 1)),
                    _ => paths.child(state, Index(first - 1)),
                };
            }
        }
        while let Some((at, around, mut child, first)) = left.pop() {
            let object = self.kind(at) == Kind::Object;
            for index in first..self.len(at) {
                let state = if object {
                    paths.child_key(around, self.bytes(child))
                } else {
                    paths.child(around, Index(index))
                };
                if paths.done(state) {
                    return true;
                }
                let value = child + usize::from(object);
                if holds(value) && !paths.dead(state) {
                    left.push((value, state, value + 1, 0));
                }
                child = self.next(value);
            }
        }
        false
    }

    /// Drops every member and element the skip selector `skip` names, in one pass over the values:
    /// a subtree no skip path can reach is copied whole, a dropped one is jumped by its size, and
    /// each kept container gets its kept child count and new subtree size, compacted in place. `gone`
    /// receives the values of each dropped member or item.
    ///
    /// Why after the read and not inside it: the yy read is yyjson's loop with no per-key hook,
    /// and testing keys inside it would tax every parse; this pass runs only when `skip` is set,
    /// and yyjson (which reads everything) leads `skip-frequent` 1.6-1.8x over a parse
    /// that skips as it reads.
    #[cfg(feature = "select")]
    pub(crate) fn drop_skipped(
        &mut self,
        skip: &impl crate::selector::Follow,
        root: u64,
        gone: Option<&mut Vec<recover::Gone>>,
    ) {
        self.drop_skipped_in([&mut 0], skip, root, gone);
    }

    /// The same for each root at one of `roots`, in their order, which learn where theirs went. What
    /// stands between them goes too.
    #[cfg(feature = "select")]
    pub(crate) fn drop_skipped_in<'r>(
        &mut self,
        roots: impl IntoIterator<Item = &'r mut usize>,
        skip: &impl crate::selector::Follow,
        root: u64,
        mut gone: Option<&mut Vec<recover::Gone>>,
    ) {
        use crate::selector::key_sign;
        struct Open {
            at: usize,
            end: usize,
            state: u64,
            object: bool,
            kept: u64,
            index: usize,
            /// `Follow::unspelled`, or every sign where such a child may go too.
            spelled: u64,
            other: u64,
        }
        let Self { text, vals, .. } = self;
        let end_of = |vals: &[Val], at: usize| match vals[at] {
            Val { tag, payload } if holds_children(tag) => match payload as usize {
                NONE => vals.len(),
                size => at + size,
            },
            _ => at + 1,
        };
        let key_of = |key: Val| &text[key.payload as usize..][..(key.tag >> 8) as usize];
        let children = |state: u64, object: bool| {
            match object {
                true => skip.unspelled(state),
                false => skip.items(state).map(|other| (0, other)),
            }
            .filter(|&(_, other)| !skip.done(other))
            .unwrap_or((u64::MAX, 0))
        };
        // Neighbours of a kind nearly always stand in the same state.
        let mut known = [None; 2];
        // Compacts in place: `w` (the write cursor) never passes `i` (the read cursor), since the
        // pass only drops, so every value still to be read is untouched.
        let mut w = 0usize;
        let mut stack: Vec<Open> = Vec::new();
        // Places value `i` under `state`: a container a skip path can still enter is opened, any
        // other value is moved whole with its subtree.
        let mut place =
            |vals: &mut [Val], i: usize, state: u64, w: &mut usize, stack: &mut Vec<Open>| {
                let tag = vals[i].tag;
                if !holds_children(tag) {
                    vals[*w] = vals[i];
                    *w += 1;
                    return i + 1;
                }
                let end = end_of(vals, i);
                if end - i > 1 && !skip.dead(state) {
                    let object = tag as u8 & !FLAGS == Kind::Object as u8;
                    let known = &mut known[usize::from(object)];
                    let (spelled, other) = match *known {
                        Some((of, children)) if of == state => children,
                        _ => known.insert((state, children(state, object))).1,
                    };
                    // Nothing goes from a list of single values.
                    if object || spelled != 0 || end - i != (tag >> 8) as usize + 1 {
                        stack.push(Open {
                            at: *w,
                            end,
                            state,
                            object,
                            kept: 0,
                            index: 0,
                            spelled,
                            other,
                        });
                        vals[*w] = vals[i];
                        *w += 1;
                        return i + 1;
                    }
                }
                if end - i > 8 {
                    vals.copy_within(i..end, *w);
                    *w += end - i;
                } else {
                    for at in i..end {
                        vals[*w] = vals[at];
                        *w += 1;
                    }
                }
                end
            };
        let mut roots = roots.into_iter();
        let mut i = 0;
        loop {
            // The next value that stays, and the state it stands in.
            let (value, state) = if let Some(top) = stack.last_mut() {
                let spelled = |key: Val| {
                    let first = text.get(key.payload as usize).copied();
                    top.spelled >> key_sign(key.tag >> 8, first.unwrap_or(0)) & 1 != 0
                };
                // Nearly every member holds a single value under a key no path spells.
                if top.object && top.spelled != u64::MAX {
                    let members = &mut vals[..top.end];
                    while let Some(&[key, value]) = members[i..].first_chunk()
                        && !holds_children(value.tag)
                        && !spelled(key)
                    {
                        (members[w], members[w + 1]) = (key, value);
                        (i, w, top.kept) = (i + 2, w + 2, top.kept + 1);
                    }
                }
                if i == top.end {
                    let (at, kept) = (top.at, top.kept);
                    stack.pop();
                    let open = &mut vals[at];
                    open.tag = (kept << 8) | (open.tag & 0xFF);
                    open.payload = (w - at) as u64;
                    continue;
                }
                let (state, value) = if top.object {
                    let state = match spelled(vals[i]) {
                        true => skip.child_key(top.state, key_of(vals[i])),
                        false => top.other,
                    };
                    (state, i + 1)
                } else if top.spelled == 0 {
                    (top.other, i)
                } else {
                    top.index += 1;
                    (
                        skip.child(top.state, crate::selector::Label::Index(top.index - 1)),
                        i,
                    )
                };
                if skip.done(state) {
                    let end = end_of(vals, value);
                    if let Some(gone) = &mut gone {
                        gone.push(recover::Gone::Key(i, end));
                        // What was repaired in a single value was its spelling, and stays.
                        if holds_children(vals[value].tag) {
                            gone.push(recover::Gone::Container(value, end));
                        }
                    }
                    i = end;
                    continue;
                }
                top.kept += 1;
                if top.object {
                    vals[w] = vals[i];
                    w += 1;
                }
                (value, state)
            } else if let Some(at) = roots.next() {
                (core::mem::replace(at, w), root)
            } else {
                break;
            };
            i = place(vals, value, state, &mut w, &mut stack);
        }
        vals.truncate(w);
    }

    /// The values of the subtree at `root`, the members of each object in the byte order of their
    /// keys. A container's value holds only its sizes, which no order changes, so values are moved
    /// as they are.
    pub(crate) fn sorted(&self, root: usize) -> Vec<Val> {
        let mut out = Vec::with_capacity(self.next(root) - root);
        // What is left to write, last first: a key's index, or a value's with `VALUE`.
        const VALUE: usize = 1 << (usize::BITS - 1);
        let mut left = alloc::vec![root | VALUE];
        let mut keys: Vec<usize> = Vec::new();
        while let Some(next) = left.pop() {
            let at = next & !VALUE;
            out.push(self.vals[at]);
            if next & VALUE == 0 {
                continue;
            }
            let mut child = at + 1;
            match self.kind(at) {
                Kind::Array => {
                    // A list of scalars, the bulk of large documents, is moved whole.
                    if self.next(at) - at == self.len(at) + 1 {
                        out.extend_from_slice(&self.vals[child..self.next(at)]);
                        continue;
                    }
                    let from = left.len();
                    for _ in 0..self.len(at) {
                        left.push(child | VALUE);
                        child = self.next(child);
                    }
                    left[from..].reverse();
                }
                Kind::Object => {
                    keys.clear();
                    for _ in 0..self.len(at) {
                        keys.push(child);
                        child = self.next(child + 1);
                    }
                    keys.sort_by(|&a, &b| self.bytes(a).cmp(self.bytes(b)));
                    left.extend(keys.iter().rev().flat_map(|&key| [(key + 1) | VALUE, key]));
                }
                _ => {}
            }
        }
        out
    }

    /// Puts `vals`, read from this document, in the place of its own.
    pub(crate) fn replace_values(&mut self, vals: Vec<Val>) {
        self.vals = vals;
    }

    /// This document's text under other values read from it.
    pub(crate) fn with_values(&self, vals: Vec<Val>) -> Self {
        Self::of(self.text.clone(), vals)
    }

    /// The per-string overwrite, for a document where an escape made a lone surrogate (rare): a
    /// `LONE` string keeps its surrogate code points (`overwrite_malformed_wtf8`), every other
    /// string gets the plain overwrite, so raw surrogate bytes sent as UTF-8 still read as
    /// `MALFORMED_BYTE`.
    fn overwrite_malformed_strings(&mut self) {
        for at in 0..self.vals.len() {
            let Val { tag, payload } = self.vals[at];
            if tag as u8 & !FLAGS != Kind::Str as u8 {
                continue;
            }
            let bytes = &mut self.text[payload as usize..][..(tag >> 8) as usize];
            if tag as u8 & LONE == 0 {
                partial_json_repair_kernels::overwrite_malformed(bytes);
            } else {
                partial_json_repair_kernels::overwrite_malformed_wtf8(bytes);
            }
        }
    }

    /// The input's length in bytes (the padded text without its padding): the size a compact
    /// write of the whole document starts from.
    #[must_use]
    pub fn text_len(&self) -> usize {
        self.text.len() - PAD
    }

    /// About how long `values` are as compact text: the stretch of the text their strings and
    /// numbers come from. A guess, so a writer still tests its room: a few values are looked at from
    /// each end, and a value put together from parts may hold them in any order.
    #[cfg(feature = "serde")]
    pub(crate) fn extent(&self, values: core::ops::Range<usize>) -> usize {
        // What has no place in the text is a bracket or a short word: more of them in a row at an
        // end than this are rare, and then the count of values stands in for the text.
        const LOOKED_AT: usize = 8;
        if values.start == Self::ROOT {
            return self.text_len();
        }
        let place = |at: usize| {
            let Val { tag, payload } = self.vals[at].as_text();
            matches!(kind_of(tag), Kind::Str | Kind::Number)
                .then(|| (payload as usize, payload as usize + (tag >> 8) as usize))
        };
        let first = values.clone().take(LOOKED_AT).find_map(place);
        let last = values.clone().rev().take(LOOKED_AT).find_map(place);
        let placed = match (first, last) {
            (Some((from, _)), Some((_, to))) => to.saturating_sub(from),
            _ => 0,
        };
        // Four bytes a value hold its bracket or word, or its quotes, its comma and its colon.
        let bare = 4 * values.len();
        (placed + bare.min(8 * LOOKED_AT))
            .max(bare)
            .min(self.text_len())
    }

    /// The address of the text the strings and numbers point into (typed borrowing maps through it).
    #[must_use]
    pub fn text_addr(&self) -> usize {
        self.text.as_ptr() as usize
    }

    /// Writes value `root` and its subtree as JSON text onto `out` (compact, or indented two
    /// spaces per level from `pretty` levels), yyjson's writer design: one preorder walk with a
    /// stack of children left per open container, a raw cursor into reserved capacity checked
    /// once per token (never per byte pushed), strings through `escape.rs` straight into
    /// that capacity, numbers as their source token. `slow` writes the rare values this walk
    /// leaves to the general writer (a string holding a lone surrogate, a converted number).
    ///
    /// A `String` push per token pays a capacity check and a `memcpy` call each, and one past every
    /// token pays the check again for its comma: a token reserves the separators behind it.
    #[cfg(feature = "serde")]
    pub(crate) fn write(
        &self,
        out: &mut alloc::string::String,
        pretty: Option<usize>,
        root: usize,
        mut slow: impl FnMut(&mut alloc::string::String, usize),
    ) {
        use alloc::string::String;
        use sonic_simd::{BitMask as _, Mask as _, Simd as _, u8x16};

        /// The cursor: `p` writes into `s`'s spare capacity up to `end`; `s`'s length is stale until
        /// `settle`. What is out of line takes and returns the pointers, so they stay in registers.
        struct W<'o> {
            s: &'o mut String,
            p: *mut u8,
            end: *mut u8,
        }
        /// Bytes free past every finished token: room for the separators after it, so they are
        /// written with no test. Each token reserves it for its last block store.
        const SPARE: usize = 32;

        fn spare(s: &mut String) -> (*mut u8, *mut u8) {
            // SAFETY: only the pointers are taken here; what is written through them is UTF-8.
            let room = unsafe { s.as_mut_vec() }
                .spare_capacity_mut()
                .as_mut_ptr_range();
            (room.start.cast(), room.end.cast())
        }
        /// # Safety
        /// `p` lies in `s`'s allocation, and every byte before it was written.
        unsafe fn settle(s: &mut String, p: *mut u8) {
            // SAFETY: the caller's contract; only UTF-8 is ever written.
            unsafe {
                let v = s.as_mut_vec();
                v.set_len(p.offset_from(v.as_ptr()) as usize);
            }
        }
        /// # Safety
        /// As [`settle`].
        #[cold]
        #[inline(never)]
        unsafe fn grown(s: &mut String, p: *mut u8, n: usize) -> (*mut u8, *mut u8) {
            // SAFETY: the caller's contract.
            unsafe { settle(s, p) };
            s.reserve(n.max(s.len()));
            spare(s)
        }
        /// The `left` bytes at `src`, a long text where not each byte has the room of the longest
        /// escape. Room for that is not taken: a text holds few, and a caller who keeps what is
        /// written would keep all of it.
        ///
        /// # Safety
        /// As [`scanned`].
        #[cold]
        #[inline(never)]
        unsafe fn tight(
            s: &mut String,
            mut p: *mut u8,
            mut end: *mut u8,
            mut src: *const u8,
            mut left: usize,
        ) -> (*mut u8, *mut u8) {
            // SAFETY: as in `scanned`; before each part there is room for it, whatever it holds, for
            // the rest as it stands, a quote and one block more.
            unsafe {
                if (end.offset_from(p) as usize) < left + 1 + SPARE {
                    (p, end) = grown(s, p, escape::roomy(left));
                }
                let plain = escape::copy_plain(p, src, left);
                (src, p, left) = (src.add(plain), p.add(plain), left - plain);
                while left > 0 {
                    let part = escape::part(left);
                    let room = left + 5 * part + 1 + SPARE;
                    if (end.offset_from(p) as usize) < room {
                        (p, end) = grown(s, p, room);
                    }
                    p = escape::fill(p, src, part);
                    (src, left) = (src.add(part), left - part);
                }
            }
            (p, end)
        }
        /// Writes `v`, whose bytes stand at `src`, past its opening quote: `p` and the end of the room.
        ///
        /// # Safety
        /// As [`settle`]; `src` holds the string's bytes, with [`PAD`] readable ones behind them.
        #[inline(never)]
        unsafe fn scanned(
            s: &mut String,
            mut p: *mut u8,
            mut end: *mut u8,
            v: Val,
            mut src: *const u8,
        ) -> (*mut u8, *mut u8) {
            let mut left = (v.tag >> 8) as usize;
            // SAFETY: a block is loaded while text is left, so it ends inside the padding; the room
            // reserved holds every byte written and one block more.
            unsafe {
                let control = |block: &u8x16| block.le(&u8x16::splat(0x1f));
                if v.tag as u8 & QUOTELESS != 0 {
                    debug_assert!(
                        !core::slice::from_raw_parts(src, left)
                            .iter()
                            .any(|b| matches!(b, b'"' | b'\\')),
                        "a string flagged as read past no escape holds one"
                    );
                    if (end.offset_from(p) as usize) < left + 1 + SPARE {
                        (p, end) = grown(s, p, left + 1 + SPARE);
                    }
                    while left >= 64 {
                        let blocks = [0, 16, 32, 48].map(|at| u8x16::loadu(src.add(at)));
                        let [a, b, c, d] = &blocks;
                        if !((control(a) | control(b)) | (control(c) | control(d)))
                            .bitmask()
                            .all_zero()
                        {
                            break;
                        }
                        for (at, block) in blocks.iter().enumerate() {
                            block.storeu(p.add(16 * at));
                        }
                        (src, p, left) = (src.add(64), p.add(64), left - 64);
                    }
                    while left > 0 {
                        let block = u8x16::loadu(src);
                        block.storeu(p);
                        let here = left.min(16);
                        if !control(&block)
                            .bitmask()
                            .clear_high_bits(16 - here)
                            .all_zero()
                        {
                            break;
                        }
                        (src, p, left) = (src.add(here), p.add(here), left - here);
                    }
                }
                // An empty string reserves too: its closing quote takes from the last token's room.
                if (left > 0 || v.tag as u8 & QUOTELESS == 0)
                    && (end.offset_from(p) as usize) < left * 6 + 1 + SPARE
                {
                    if left > escape::SHORT || end.offset_from(p) as usize >= escape::roomy(left) {
                        return tight(s, p, end, src, left);
                    }
                    (p, end) = grown(s, p, left * 6 + 1 + SPARE);
                }
                p = escape::fill(p, src, left);
            }
            (p, end)
        }

        impl W<'_> {
            /// Room for `n` more bytes at `p`.
            #[inline(always)]
            fn need(&mut self, n: usize) {
                // SAFETY: both point into one allocation, and all before `p` is written.
                unsafe {
                    if (self.end.offset_from(self.p) as usize) < n {
                        (self.p, self.end) = grown(self.s, self.p, n);
                    }
                }
            }
            #[inline(always)]
            fn byte(&mut self, b: u8) {
                // SAFETY: room was reserved: by `need`, or as the last token's `SPARE`.
                unsafe {
                    *self.p = b;
                    self.p = self.p.add(1);
                }
            }
            /// A line break and `2 * level` spaces, when indenting; [`SPARE`] stays free behind it.
            #[inline(always)]
            fn newline(&mut self, pretty: Option<usize>, depth: usize) {
                if let Some(base) = pretty {
                    let spaces = 2 * (base + depth);
                    self.need(1 + spaces + SPARE);
                    self.byte(b'\n');
                    // Whole 16-byte stores of spaces into the reserved room, then the cursor
                    // moves by the count: `write_bytes` was a `memset` call per line.
                    // SAFETY: `need` reserved `spaces` rounded up to a block.
                    unsafe {
                        let block = u8x16::splat(b' ');
                        let mut at = 0;
                        while at < spaces {
                            block.storeu(self.p.add(at));
                            at += 16;
                        }
                        self.p = self.p.add(spaces);
                    }
                }
            }
            /// `len` bytes of the padded text at `src`, a block at a time: `len + SPARE` is free.
            ///
            /// # Safety
            /// `src` holds `len` bytes with [`PAD`] readable ones behind them.
            #[inline(always)]
            unsafe fn copy(&mut self, src: *const u8, len: usize) {
                // SAFETY: a load starts before the text's end, or at an empty text's start; a store
                // ends inside the room.
                unsafe {
                    // Nearly every key and number fits two blocks: no loop, no length test before
                    // it. After one, whether a number has more than sixteen characters is a guess
                    // the processor often gets wrong.
                    let (first, second) = (u8x16::loadu(src), u8x16::loadu(src.add(16)));
                    first.storeu(self.p);
                    second.storeu(self.p.add(16));
                    let mut at = 32;
                    while len >= at + 64 {
                        for block in 0..4 {
                            u8x16::loadu(src.add(at + 16 * block))
                                .storeu(self.p.add(at + 16 * block));
                        }
                        at += 64;
                    }
                    while at < len {
                        u8x16::loadu(src.add(at)).storeu(self.p.add(at));
                        at += 16;
                    }
                    self.p = self.p.add(len);
                }
            }
            /// What the caller's writer wrote at the end of `s`, or before it was asked to.
            #[cold]
            #[inline(never)]
            fn slow(
                s: &mut String,
                p: *mut u8,
                write: &mut dyn FnMut(&mut String, usize),
                at: usize,
            ) -> (*mut u8, *mut u8) {
                // SAFETY: every byte before `p` was written.
                unsafe { settle(s, p) };
                write(s, at);
                s.reserve(SPARE);
                spare(s)
            }
        }
        // Only UTF-8 is written: input tokens, ASCII punctuation and escaper output.
        // SAFETY: only its room changes.
        let bytes = unsafe { out.as_mut_vec() };
        escape::make_room(bytes, self.extent(root..self.next(root)) + SPARE);
        let (p, end) = spare(out);
        let mut w = W { s: out, p, end };
        let text = self.text.as_ptr();
        // One read of the value, no bounds checks: the walk visits only indices the reader wrote, and
        // each string's bytes lie inside the padded text.
        macro_rules! string {
            ($v:expr, $at:expr) => {{
                let v = $v;
                let len = (v.tag >> 8) as usize;
                if v.tag as u8 & NOESC != 0 {
                    debug_assert!(
                        self.text[v.payload as usize..][..len]
                            .iter()
                            .all(|&b| b >= 0x20 && !matches!(b, b'"' | b'\\')),
                        "a string flagged plain needs an escape"
                    );
                    w.need(len + 2 + SPARE);
                    w.byte(b'"');
                    // SAFETY: the string's own place in the text; `need` reserved the room.
                    unsafe { w.copy(text.add(v.payload as usize), len) };
                    w.byte(b'"');
                } else if v.tag as u8 & QUOTELESS != 0 && len <= 16 && {
                    w.need(len + 2 + SPARE);
                    // SAFETY: as above. The block goes past the quote's place: nothing counts as
                    // written until `p` moves.
                    unsafe {
                        let block = u8x16::loadu(text.add(v.payload as usize));
                        block.storeu(w.p.add(1));
                        let control = block.le(&u8x16::splat(0x1f)).bitmask();
                        // No control byte in the block: the first is at sixteen.
                        control.first_offset() >= len
                    }
                } {
                    w.byte(b'"');
                    // SAFETY: the bytes just stored.
                    w.p = unsafe { w.p.add(len) };
                    w.byte(b'"');
                } else if v.tag as u8 & LONE == 0 {
                    w.byte(b'"');
                    // SAFETY: as above; every byte before `p` was written.
                    (w.p, w.end) =
                        unsafe { scanned(w.s, w.p, w.end, v, text.add(v.payload as usize)) };
                    w.byte(b'"');
                } else {
                    (w.p, w.end) = W::slow(w.s, w.p, &mut slow, $at);
                }
            }};
        }
        macro_rules! number {
            ($v:expr) => {{
                let v: Val = $v;
                let len = (v.tag >> 8) as usize;
                w.need(len + SPARE);
                // SAFETY: the token's own place in the padded text; `need` reserved the room.
                unsafe { w.copy(text.add(v.payload as usize), len) };
            }};
        }
        // The open container: its children left, and whether it is an object. Around the root stands
        // one that is neither, with the root as its last child. `open` holds those further out. The thread
        // lends it: a small value written alone otherwise allocates twice.
        let (mut left, mut object) = (1_usize, false);
        // SAFETY: the caller names a value of this document.
        let mut open = match kind_of(unsafe { self.val(root) }.tag) {
            Kind::Array | Kind::Object => lent_open(),
            _ => Vec::new(),
        };
        let mut at = root;
        loop {
            if object {
                // SAFETY: the walk visits only indices the reader wrote.
                string!(unsafe { self.val(at) }, at);
                w.byte(b':');
                if pretty.is_some() {
                    w.byte(b' ');
                }
                at += 1;
            }
            // SAFETY: as above.
            let v = unsafe { self.val(at) };
            let kind = kind_of(v.tag);
            match kind {
                Kind::Str => string!(v, at),
                Kind::Number => number!(v),
                Kind::Double | Kind::Kept => number!(v.as_text()),
                Kind::Array | Kind::Object => {
                    let len = (v.tag >> 8) as usize;
                    let opens = kind == Kind::Object;
                    w.need(2 + SPARE);
                    w.byte(if opens { b'{' } else { b'[' });
                    if len > 0 {
                        open.push((left, object));
                        (left, object) = (len, opens);
                        w.newline(pretty, open.len());
                        at += 1;
                        continue;
                    }
                    w.byte(if opens { b'}' } else { b']' });
                }
                Kind::Null | Kind::True | Kind::False => {
                    // One 8-byte store of the padded word, then the cursor moves by its length.
                    // Looked up, not branched on: no predictor learns which word stands next in
                    // data, and each miss costs more than writing the word.
                    // By the two low bits of their kinds.
                    const WORDS: [[u8; 8]; 4] =
                        [[0; 8], *b"null\0\0\0\0", *b"false\0\0\0", *b"true\0\0\0\0"];
                    let word = WORDS[v.tag as usize & 3];
                    let len = 4 + usize::from(kind == Kind::False);
                    w.need(len + SPARE);
                    // SAFETY: `need` reserved more than the eight bytes stored.
                    unsafe {
                        w.p.cast::<[u8; 8]>().write_unaligned(word);
                        w.p = w.p.add(len);
                    }
                }
                Kind::Uint | Kind::Int | Kind::Float | Kind::NonJson => {
                    (w.p, w.end) = W::slow(w.s, w.p, &mut slow, at);
                }
            }
            at += 1;
            // A value ended: close every container it finished.
            left -= 1;
            while left == 0 {
                let Some(outer) = open.pop() else {
                    // SAFETY: every byte before `p` was written.
                    unsafe { settle(w.s, w.p) };
                    return give_back_open(open);
                };
                w.newline(pretty, open.len());
                w.need(1 + SPARE);
                w.byte(if object { b'}' } else { b']' });
                (left, object) = outer;
                left -= 1;
            }
            w.byte(b',');
            w.newline(pretty, open.len());
        }
    }

    /// The values in the document.
    #[must_use]
    pub fn values(&self) -> usize {
        self.vals.len()
    }
}

/// Hex digit values; 0xFF for any other byte.
const HEX: [u8; 256] = {
    let mut t = [0xFF; 256];
    let mut c = 0;
    while c < 10 {
        t[b'0' as usize + c] = c as u8;
        c += 1;
    }
    let mut c = 0;
    while c < 6 {
        t[b'a' as usize + c] = 10 + c as u8;
        t[b'A' as usize + c] = 10 + c as u8;
        c += 1;
    }
    t
};

/// Where the reader stands: the state machine of yyjson's `read_root_minify` labels. Unlike [`Want`]
/// it says which kind of container is open, since each has a loop of its own.
#[derive(Clone, Copy)]
enum At {
    ArrVal,
    ArrSep,
    ObjKey,
    ObjSep,
}

/// What the grammar expects at a position.
#[derive(Clone, Copy, PartialEq, Eq, Debug)]
enum Want {
    /// An object's key, after `{` or a comma.
    Key,
    /// The colon after a key.
    Colon,
    /// An array's item, or the value of the key last written.
    Value,
    /// A separator or closer, after a finished value.
    Comma,
}

/// Where the clean loop refused a byte. Everything before it is in the document already, so
/// recovery goes on from here and reads nothing twice.
#[derive(Clone, Copy)]
struct Stop {
    /// The refused token's offset.
    at: usize,
    /// The innermost open container and how many values it holds.
    open: usize,
    len: u64,
    want: Want,
    /// The end of the bytes an unfinished string changed in the text while unescaping, and where its
    /// own text ends.
    touched: usize,
    written: usize,
    /// Damage a resumed loop may read in place.
    loose: u8,
}

impl Stop {
    const UNQUOTED_KEY: u8 = 1;
    const SINGLE_QUOTE: u8 = 2;
    const LITERAL_CASE: u8 = 4;
    const NULL_ALIAS: u8 = 8;
    const COMMENT: u8 = 16;
    const NEVER: Self = Self {
        at: 0,
        open: NONE,
        len: 0,
        want: Want::Value,
        touched: 0,
        written: 0,
        loose: 0,
    };
}

/// Where the next values of a document go, held apart from the vector of values while a container is
/// read: a push through the vector reloads its three words for every value, about ten instructions
/// against two. The vector learns the new length by [`Slots::store`].
#[derive(Clone, Copy)]
struct Slots {
    next: *mut Val,
    /// The last place from which two values still fit.
    last: *mut Val,
}

impl Slots {
    /// For a key and its value, or for two values.
    const ROOM: usize = 2;

    /// Room for two more values behind those of `vals`.
    #[inline(always)]
    fn after(vals: &mut Vec<Val>) -> Self {
        vals.reserve(Self::ROOM);
        let (first, len, room) = (vals.as_mut_ptr(), vals.len(), vals.capacity());
        // SAFETY: both lie inside the vector's allocation, which has room for two.
        unsafe {
            Self {
                next: first.add(len),
                last: first.add(room - Self::ROOM),
            }
        }
    }

    /// Value `at` of `vals`, or null for `NONE`.
    #[inline(always)]
    fn at(vals: &mut Vec<Val>, at: usize) -> *mut Val {
        if at == NONE {
            return core::ptr::null_mut();
        }
        vals.as_mut_ptr().wrapping_add(at)
    }

    /// Which value of `vals` stands at `place`, `NONE` for null.
    #[inline(always)]
    fn index(vals: &mut Vec<Val>, place: *mut Val) -> usize {
        if place.is_null() {
            return NONE;
        }
        (place as usize - vals.as_mut_ptr() as usize) / size_of::<Val>()
    }

    /// Makes what was put into slots part of `vals`.
    #[inline(always)]
    fn store(&self, vals: &mut Vec<Val>) {
        let len = Self::index(vals, self.next);
        // SAFETY: every slot before `next` was written, and `next` is inside the allocation.
        unsafe { vals.set_len(len) }
    }

    /// Fills the next slot.
    ///
    /// # Safety
    /// It is one of the two there was room for.
    #[inline(always)]
    unsafe fn put(&mut self, value: Val) {
        // SAFETY: the caller's contract.
        unsafe {
            self.next.write(value);
            self.next = self.next.add(1);
        }
    }
}

/// A container being read: where its value will stand, and how many values it holds, above its kind as a tag has them.
/// The count is that up to the container open inside it; the innermost one's is not written here.
///
/// The loop that reads containers stacks these, and writes a container's own value when it closes, once. Kept in the
/// values instead, each opener wrote two of them and each closer read both back, the place of one out of the other, so
/// that it waited for the closer before it.
///
/// Recovery goes on from the values alone, so where a read stops all that is open is written there ([`Reader::link`]).
#[derive(Clone, Copy)]
struct Open {
    value: *mut Val,
    tag: u64,
}

impl Open {
    /// Stands below the outermost: what closes there closes the whole read. No container around another counts none.
    const NONE: Self = Self {
        value: core::ptr::null_mut(),
        tag: 0,
    };
}

const _: () =
    assert!(size_of::<Open>() == size_of::<Val>() && align_of::<Open>() == align_of::<Val>());

/// Where the open containers of a read have their places. Only an opener asks, so the loop leaves this in memory and its
/// registers to the values.
struct Nest {
    /// The place of [`Open::NONE`].
    below: *mut Open,
    /// The last place that may be taken: the last there is, or the last a caller's depth allows. It may stand too
    /// early, never too late: who meets it asks again.
    full: *mut Open,
    /// How many containers have places.
    places: usize,
}

impl Nest {
    /// So many are held in the loop's own frame, which few texts exceed. More have places at the end of the room for
    /// values: a list of their own costs fresh memory, more than reading the text does.
    const HELD: usize = 64;
}

/// Recovery can rewind a scalar, colon, key and comma before committing
/// the source to repair. Keep the comment run in each gap, including
/// both ends. Adjacent comments share the preceding token's end.
#[derive(Default)]
struct PassedComments {
    runs: [(usize, usize); 5],
    next: usize,
}

impl PassedComments {
    /// Where the token before `at` ends: white space and passed comments are none.
    fn token_end(&self, json: &[u8], at: usize) -> usize {
        let end = json[..at].trim_ascii_end().len();
        let run = self.runs.iter().find(|run| run.0 < end && end <= run.1);
        run.map_or(end, |run| run.0)
    }

    /// The reader advances monotonically and passes adjacent comments together.
    /// Only a rewind needs to search earlier gaps.
    fn add(&mut self, json: &[u8], at: usize, end: usize) {
        self.runs[self.next] = (json[..at].trim_ascii_end().len(), end);
        self.next = (self.next + 1) % self.runs.len();
    }
}

/// What the clean loop had read of a container root when it refused a byte, or met text after the
/// root (`stop.open` is `NONE`). Recovery goes on from here, so nothing is copied or read twice.
pub(crate) struct Unfinished {
    /// The text as copied, and the values so far. Dropped unused, it gives its buffers back.
    doc: Doc,
    stop: Stop,
    depth_left: usize,
}

impl Unfinished {
    /// `CONVERTED`: `doc` holds numbers that were converted. Recovery knows them as text.
    fn of<const CONVERTED: bool>(mut doc: Doc, stop: Stop, depth_left: usize) -> Self {
        if CONVERTED {
            for value in &mut doc.vals {
                *value = value.as_text();
            }
        }
        Self {
            doc,
            stop,
            depth_left,
        }
    }
}

/// Parses one whole JSON document; `None` at the first byte it cannot place, or when a string's
/// bytes are not UTF-8 (the recovering route then reads the input).
#[must_use]
pub fn parse(input: &[u8], max_depth: usize) -> Option<DocHandle> {
    parse_known(input, max_depth, false, true, false, false, &mut None)
}

/// [`parse`] over text the caller already holds as `&str`: its UTF-8 is known, so the read skips
/// the UTF-8 pass (`ours-str:cjk/32768` read B/A 2.90 with it at 636ef20e).
#[must_use]
pub(crate) fn parse_text(input: &str, max_depth: usize) -> Option<DocHandle> {
    parse_known(
        input.as_bytes(),
        max_depth,
        true,
        true,
        false,
        false,
        &mut None,
    )
}

/// [`parse`], or [`parse_text`] when `utf8` says the bytes came from a `&str`.
/// `lossy`: overwrite each malformed UTF-8 byte with `MALFORMED_BYTE` instead of declining; a caller counting
/// errors (`max_errors`) passes `false`, since each replacement is one. `trailing`: read a comma
/// before a closer (`[1,]`) as the recovering route repairs it, for a caller that allows repairs
/// and asks for no report (the outcome is then the clean one); strict callers pass `false`.
/// `left`: where a refused container root was given up, for recovery to go on from.
///
/// Read where it will stand: one string of 370 bytes that was boxed afterwards took a fifth more cycles, for the
/// three looks at what the thread keeps.
#[inline(always)]
pub(crate) fn parse_known(
    input: &[u8],
    max_depth: usize,
    utf8: bool,
    lossy: bool,
    trailing: bool,
    noesc: bool,
    left: &mut Option<Unfinished>,
) -> Option<DocHandle> {
    DocHandle::read(|doc| read_known(doc, input, max_depth, utf8, lossy, trailing, noesc, left))
}

#[inline(always)]
#[expect(clippy::too_many_arguments, reason = "what `parse_known` is told")]
fn read_known(
    doc: &mut Doc,
    input: &[u8],
    max_depth: usize,
    utf8: bool,
    lossy: bool,
    trailing: bool,
    noesc: bool,
    left: &mut Option<Unfinished>,
) -> bool {
    // `noesc`: the tagging read, for a caller that will write the document (`NOESC`); two
    // instances, so a plain parse runs the untagged code unchanged.
    if noesc {
        noesc_read(doc, input, max_depth, utf8, lossy, trailing)
    } else {
        read::<false, false>(doc, input, max_depth, utf8, lossy, trailing, left)
    }
}

/// The tagging read, out of line: inlined beside the plain read it grew `parse_known` and raised
/// plain `parse` on `file/twitter` by 0.7% instructions; a caller who writes pays one call.
#[inline(never)]
fn noesc_read(
    doc: &mut Doc,
    input: &[u8],
    max_depth: usize,
    utf8: bool,
    lossy: bool,
    trailing: bool,
) -> bool {
    read::<false, true>(doc, input, max_depth, utf8, lossy, trailing, &mut None)
}

/// [`parse_known`] for a caller who will read the numbers: each whose double is exact is converted where
/// the reader meets it ([`Kind::Double`]), so no digit is read twice.
///
/// Out of line and by itself: inside another reader it would take that one's registers.
#[inline(never)]
pub(crate) fn parse_converting(
    input: &[u8],
    max_depth: usize,
    utf8: bool,
    lossy: bool,
    trailing: bool,
    left: &mut Option<Unfinished>,
) -> Option<DocHandle> {
    DocHandle::read(|doc| read::<true, false>(doc, input, max_depth, utf8, lossy, trailing, left))
}

/// Whether the document of `input` may take over the buffer it came in ([`parse_given`]). Shorter ones are
/// copied into buffers a thread keeps ([`spare_buffers`]), which costs less than new ones for each document.
pub(crate) fn is_worth_taking(input: &[u8]) -> bool {
    input.len() > LONG && matches!(input.trim_ascii_start().first(), Some(b'{' | b'['))
}

/// The document of `text`, a list or object, in the buffer `text` came in. `Err`: it is damaged, and comes
/// back as it was. For `trailing` and `noesc` see [`parse_known`].
pub(crate) fn parse_given(
    text: String,
    max_depth: usize,
    trailing: bool,
    noesc: bool,
) -> Result<Doc, String> {
    if noesc {
        read_given::<false, true>(text, max_depth, trailing)
    } else {
        read_given::<false, false>(text, max_depth, trailing)
    }
}

/// [`parse_given`] as [`parse_converting`] reads.
pub(crate) fn parse_given_converting(
    text: String,
    max_depth: usize,
    trailing: bool,
) -> Result<Doc, String> {
    read_given::<true, false>(text, max_depth, trailing)
}

fn read_given<const CONVERT: bool, const TAG: bool>(
    text: String,
    max_depth: usize,
    trailing: bool,
) -> Result<Doc, String> {
    let mut text = text.into_bytes();
    let n = text.len();
    let mut vals = Vec::with_capacity(values_about(&text));
    text.reserve_exact(PAD);
    text.extend_from_slice(&[0; PAD]);
    let base = text.as_mut_ptr();
    let end = base.wrapping_add(n);
    let mut originals = kept::Originals::default();
    let mut r = Reader::<CONVERT, TAG, true>::whole(base, end, &mut vals, max_depth, trailing);
    r.changes = kept::Noting::Originals(&mut originals);
    let cur = r.ws(base);
    // SAFETY: as in `read`, the text is followed by `PAD` zeros, and `cur` is not behind the first.
    if matches!(unsafe { *cur }, b'{' | b'[') && r.whole_root(cur) {
        return Ok(Doc::of(text, vals));
    }
    text.truncate(n);
    originals.put_back(&mut text);
    // SAFETY: only what was kept had changed, so these are the bytes of the `String` again.
    Err(unsafe { String::from_utf8_unchecked(text) })
}

#[cfg(test)]
#[path = "yy/given_tests.rs"]
mod given_tests;

/// What stands behind the text a batch of values is read from.
#[derive(Clone, Copy, PartialEq, Eq)]
pub(crate) enum Behind {
    /// Nothing, ever.
    Nothing,
    /// A value that starts a line.
    Value,
    /// Nothing so far: more may arrive.
    Arrives,
    /// A comma, with nothing but layout before it.
    Comma,
    /// Something this read cannot tell.
    Unknown,
}

impl Behind {
    /// Whether it says that a value at the end is data.
    fn tells(self) -> bool {
        matches!(self, Self::Nothing | Self::Value)
    }
}

/// How [`read_lines`] is to take its text.
#[derive(Clone, Copy)]
pub(crate) struct Lines {
    /// It starts the caller's text, so no line break has to stand before the first value.
    pub(crate) first: bool,
    pub(crate) behind: Behind,
    /// An object or list is over at its closer, and a comma right behind it parts it from the next value
    /// (`roots::Roots::apart`).
    pub(crate) apart: bool,
    /// How long a number or literal may be; `None` takes only what is data wherever it stands (a
    /// filter of roots judges the others each on its own).
    pub(crate) bare: Option<usize>,
    pub(crate) max_depth: usize,
    /// About how many bytes to read.
    pub(crate) budget: usize,
}

/// What tells [`read_lines`] how to read a damaged line.
pub(crate) struct DamagedLines<'a> {
    pub(crate) known: &'a mut precedent::Precedents,
    /// All of the text, whose part from `from` on is read.
    pub(crate) text: &'a [u8],
    pub(crate) from: usize,
}

impl DamagedLines<'_> {
    #[cold]
    fn read(&mut self, start: usize, vals: &mut Vec<Val>) -> Option<usize> {
        let at = self.from + start;
        let end = self.known.read(self.text, (at, self.from), vals)?;
        Some(end - self.from)
    }
}

/// Clean values of `input` (UTF-8 text: the caller holds it as `&str`, so no UTF-8 pass runs), one
/// after another, read into ONE document until about `Lines::budget` bytes are read or something stands there
/// it cannot place (all of `input` is copied, so the caller passes no more than one batch may need):
/// each root's `(value index, start, end)` goes to `roots` (offsets into `input`); the document and the
/// bytes consumed come back. What it cannot place is left unread at the returned offset, where the
/// recovering route takes over.
///
/// It takes a root where recovery would (`roots::Roots::judge`), on the same grounds. An object or list
/// with a member, a string or a second item is data wherever it stands. `7`, `"s"`, `[1]` and `{}` may as
/// well be words of a sentence: one is data when it has its lines to itself and the text ends or a value
/// follows. So a value whose neighbour tells waits for that one to be read, and goes back if it is not.
///
/// `left`: `input` is all of the text, so a first root broken in its second half goes there with what
/// was read of it. One broken earlier is read again: it may be a short line, whose document would
/// hold the whole text.
///
/// Why one document per batch: simdjson's `parse_many` and sonic-rs's stream reuse one buffer
/// across roots; a document per root paid its two allocations each time.
///
/// `CONVERT`: numbers are read as by [`parse_converting`].
pub(crate) fn read_lines<const CONVERT: bool>(
    input: &[u8],
    lines: Lines,
    roots: &mut Vec<Line>,
    left: Option<&mut Option<Unfinished>>,
    mut damaged: Option<DamagedLines<'_>>,
) -> (Option<Doc>, usize) {
    let Lines {
        first,
        behind,
        apart,
        bare,
        max_depth,
        budget,
    } = lines;
    let (mut text, mut vals) = buffers(input);
    text.extend_from_slice(input);
    text.resize(input.len() + PAD, 0);
    let base = text.as_mut_ptr();
    // SAFETY: as in `parse`.
    let end = unsafe { base.add(input.len()) };
    let mut r = Reader::<CONVERT, false, false>::whole(base, end, &mut vals, max_depth, false);
    // Up to where every value read is a root, and the first value of the one that waits, if one does.
    let (mut at, mut waits) = (0, None);
    // Where the last value ends: who goes on there has to see what parts it from the next.
    let mut last = 0;
    let mut newline = first;
    let queued = roots.len();
    let until = base.wrapping_add(budget.min(input.len()));
    // SAFETY: every pointer below stays inside the input or at its end (see `parse`).
    unsafe {
        let mut p = base;
        while at < budget || waits.is_some() {
            while matches!(*p, b' ' | b'\t' | b'\r' | b'\n') {
                newline |= *p == b'\n';
                p = p.add(1);
            }
            if p == end {
                if waits.is_some() && behind.tells() {
                    (at, waits) = (last, None);
                }
                break;
            }
            let container = matches!(*p, b'{' | b'[');
            let before = roots.len();
            let mut on = OnLines {
                lines: &mut *roots,
                base,
                start: p,
                value: r.vals.len(),
                bare: bare.filter(|_| newline),
                until,
                waits: false,
            };
            let read = if container && before == queued {
                // Most texts hold one value, and the loop that goes on to the next line costs it more.
                r.containers::<false>(p, &Stop::NEVER)
            } else if container {
                r.containers_on_lines(&mut on)
            } else if let Some(most) = on.bare {
                r.scalars_on_lines(&mut on, most)
            } else {
                break;
            };
            let mark = on.value;
            let waiting = on.waits;
            p = on.start;
            if let &[.., (value, _, end)] = &roots[before..] {
                // Each tells that the one before it is data. The last may wait to be told.
                let told = roots.len().checked_sub(2).map_or(0, |told| roots[told].2);
                (at, waits) = if waiting {
                    (told, Some(value))
                } else {
                    (end, None)
                };
                (last, newline) = (end, true);
                // A line the loop is not for ends it, and the other one reads on. A line of its own kind was
                // tried, which may have moved the text of a string.
                let opens = matches!(*p, b'{' | b'[');
                let layout = matches!(*p, 0 | b' ' | b'\t' | b'\r' | b'\n');
                if read.is_none() && (layout || opens != container) {
                    continue;
                }
            }
            let read = read.or_else(|| {
                let damaged = damaged.as_mut().filter(|_| container)?;
                r.vals.truncate(mark);
                r.depth_left = max_depth;
                let start = p.offset_from(base) as usize;
                let end = damaged.read(start, r.vals)?;
                // The read that failed may have moved text of the line.
                let line = input.get(start..end)?;
                p.copy_from_nonoverlapping(line.as_ptr(), line.len());
                Some(base.add(end))
            });
            let Some(close) = read else {
                if let Some(left) = left
                    && container
                    && p == base
                    && r.stop.at > input.len() / 2
                {
                    let (stop, depth_left) = (r.stop, r.depth_left);
                    let doc = Doc::of(text, vals);
                    *left = Some(Unfinished::of::<CONVERT>(doc, stop, depth_left));
                    return (None, at);
                }
                r.vals.truncate(mark);
                break;
            };
            let tag = r.vals[mark].tag;
            let kind = kind_of(tag);
            let sure = container && tag >> 8 > u64::from(kind == Kind::Array);
            if sure && *close == b'\n' {
                let end = close.offset_from(base) as usize;
                roots.push((mark, p.offset_from(base) as usize, end));
                (at, waits, last, newline, p) = (end, None, end, true, close.add(1));
                continue;
            }
            let long = !container
                && kind != Kind::Str
                && bare.is_some_and(|most| close.offset_from(p) as usize > most);
            let mut q = close;
            while matches!(*q, b' ' | b'\t' | b'\r') {
                q = q.add(1);
            }
            // The comma stays unread until the value behind it is. A key behind it says that the object
            // was closed too early.
            let parted = apart && sure && *close == b',' && {
                let mut next = close.add(1);
                while matches!(*next, b' ' | b'\t' | b'\r' | b'\n') {
                    next = next.add(1);
                }
                next == end && behind == Behind::Arrives || matches!(*next, b'{' | b'[')
            };
            let ends = q == end || *q == b'\n' || parted;
            // The next value may share the line of one that is data by itself.
            if long
                || !sure && !(newline && bare.is_some() && ends)
                || !ends && !matches!(*q, b'{' | b'[')
            {
                r.vals.truncate(mark);
                break;
            }
            let start = p.offset_from(base) as usize;
            roots.push((mark, start, close.offset_from(base) as usize));
            if sure && ends || q == end && behind.tells() {
                (at, waits) = (q.offset_from(base) as usize, None);
            } else {
                (at, waits) = (last, Some(mark));
            }
            last = close.offset_from(base) as usize;
            (p, newline) = (q.add(usize::from(parted)), parted);
        }
        // A comma that starts a line says that the value before it may have been closed too early:
        // `{"a":1}`, then `,"b":2}`. Recovery tells, so that value is left to it.
        if !apart && waits.is_none() && roots.len() > queued {
            while matches!(*p, b' ' | b'\t' | b'\r' | b'\n') {
                p = p.add(1);
            }
            if (*p == b',' || p == end && behind == Behind::Comma)
                && let Some((mark, ..)) = roots.pop()
            {
                r.vals.truncate(mark);
                at = roots[queued..].last().map_or(0, |line| line.2);
            }
        }
    }
    if let Some(mark) = waits {
        roots.pop();
        vals.truncate(mark);
    }
    let read = roots.len() > queued;
    let doc = if read {
        Some(Doc::of(text, vals))
    } else {
        None
    };
    (doc, at)
}

#[cfg(all(feature = "std", feature = "serde"))]
std::thread_local! {
    static OPEN: core::cell::Cell<Vec<(usize, bool)>> = const { core::cell::Cell::new(Vec::new()) };
}

/// The list the writer keeps its open containers in, empty, from the last value written on this thread.
#[cfg(feature = "serde")]
#[inline]
fn lent_open() -> Vec<(usize, bool)> {
    #[cfg(feature = "std")]
    return OPEN.try_with(core::cell::Cell::take).unwrap_or_default();
    #[cfg(not(feature = "std"))]
    Vec::new()
}

/// Keeps `open` for [`lent_open`], unless a very deep value made it large.
#[cfg(feature = "serde")]
#[inline]
fn give_back_open(open: Vec<(usize, bool)>) {
    #[cfg(feature = "std")]
    if (1..=256).contains(&open.capacity()) {
        let _ = OPEN.try_with(|lent| lent.set(open));
    }
    #[cfg(not(feature = "std"))]
    drop(open);
}

/// Resume a lone string at its first escape. Its length says nothing about the
/// number of values to reserve, even for a multi-megabyte string.
///
/// Read where the document will stand, as [`parse_known`] does.
// Apart: inside its caller it cost a string without escapes, which needs no document, a tenth more.
#[inline(never)]
pub(crate) fn escaped_root(token: &str, slash: usize) -> Option<DocHandle> {
    let bytes = token.as_bytes();
    // Both ASCII delimiters establish UTF-8 boundaries for the prefix we keep.
    if bytes.first() != Some(&b'"') || bytes.get(slash) != Some(&b'\\') {
        return None;
    }
    DocHandle::read(|doc| {
        doc.make_room(bytes.len() + PAD, 1);
        let Doc { text, vals } = doc;
        text.extend_from_slice(bytes);
        text.extend_from_slice(&[0; PAD]);
        let base = text.as_mut_ptr();
        let end = base.wrapping_add(bytes.len());
        let mut reader = Reader::<false, false, false>::whole(base, end, vals, 0, false);
        let escape = base.wrapping_add(slash);
        let read = reader.escaped(base.wrapping_add(1), escape, escape);
        let Some((value, _)) = read.filter(|&(_, after)| after == end) else {
            return false;
        };
        vals.push(value);
        true
    })
}

#[cfg(feature = "std")]
std::thread_local! {
    /// How much text and how many values the last document held whose buffers were too large to keep.
    static LAST_LONG: core::cell::Cell<(usize, usize)> = const { core::cell::Cell::new((0, 0)) };
}

/// `doc` goes, and its buffers are too long to keep.
#[cfg(feature = "std")]
fn last_long_was(doc: &Doc) {
    let _ = LAST_LONG.try_with(|last| last.set((doc.text.len(), doc.vals.len())));
}

/// Makes room for a long value that has reached `held` bytes and goes on. The next long value on a thread
/// is mostly like the last, so room for that is made at once and not by doubling. Memory nobody writes to
/// costs nothing, but where the last was far longer that says little.
///
/// glibc gives freed memory back to the system once more than twice its largest freed block lies free at
/// the end of the heap, and every page of it then has to be fetched and zeroed again. A stream frees three
/// long blocks together: the source it held, which doubled up to twice its length, the text and the values.
/// So the values get room they never touch, enough to outweigh the other two, and glibc keeps all three.
/// Without it a long text in 4 KB pieces took up to twice as long (`ours-stream:poet@4096`). To double the
/// room is too little, and to give it to the text fails where the values take more (`ours-stream:canada`).
#[cold]
fn reserve_as_last(text: &mut Vec<u8>, vals: &mut Vec<Val>, held: usize) {
    #[cfg(feature = "std")]
    {
        let (bytes, values) = LAST_LONG
            .try_with(core::cell::Cell::get)
            .unwrap_or_default();
        if held < bytes && bytes / 8 <= held {
            let room = |last: usize, len: usize| (last + last / 8 + 2 * PAD).saturating_sub(len);
            text.reserve_exact(room(bytes, text.len()));
            let outweighs = if cfg!(all(target_os = "linux", target_env = "gnu")) {
                4 * bytes / size_of::<Val>()
            } else {
                0
            };
            vals.reserve_exact(room(values, vals.len()) + outweighs);
        }
    }
    #[cfg(not(feature = "std"))]
    let _ = (text, vals, held);
}

/// Buffers for a value whose length nobody knows yet, reused from [`spare_buffers`]: a stream of long values otherwise fetches both of them anew for each, one doubling after the other, and
/// glibc hands such memory back to the system in between.
fn growing_buffers(values: usize) -> (Vec<u8>, Vec<Val>) {
    reserve(0, values)
}

/// Empty buffers for the document of `input`, reused from [`spare_buffers`].
fn buffers(input: &[u8]) -> (Vec<u8>, Vec<Val>) {
    let mut doc = spare_buffers();
    doc.make_room_for(input);
    doc.into_buffers()
}

/// From this length on an input is looked at before room is made for its values: too little room for a
/// short one costs less than the look.
const LONG: usize = 1 << 20;

/// About how many values `text` has, by how close they stand in a few places, and a quarter more.
///
/// Values that outgrow their room are copied to another, and the system has to hand out fresh pages for
/// both: a quarter of the time the first read of a large file of small numbers took. Room nobody writes
/// to costs next to nothing.
#[cold]
fn values_about(text: &[u8]) -> usize {
    const PLACES: usize = 16;
    const LOOK: usize = 1 << 10;
    let (mut seen, mut looked) = (0, 0);
    for part in text.chunks(LOOK.max(text.len() / PLACES)) {
        let look = &part[..part.len().min(LOOK)];
        // Beside every value stands one of these: the comma or colon behind it, or its own bracket.
        let beside = |&byte: &u8| u8::from(matches!(byte, b',' | b':' | b'{' | b'['));
        // Added up in bytes, which the compiler does for sixteen of them at once.
        let counts = look
            .chunks(128)
            .map(|few| few.iter().map(beside).sum::<u8>());
        seen += counts.map(usize::from).sum::<usize>();
        looked += look.len();
    }
    let close = (seen * 1024).div_ceil(looked.max(1));
    (text.len() / 1024 + 1).saturating_mul(close + close / 4 + 16)
}

fn reserve_document(n: usize, values: usize) -> (Vec<u8>, Vec<Val>) {
    reserve(n + PAD, values)
}

fn reserve(bytes: usize, values: usize) -> (Vec<u8>, Vec<Val>) {
    let mut doc = spare_buffers();
    doc.make_room(bytes, values);
    doc.into_buffers()
}

impl Doc {
    /// Drops what the buffers hold and makes room for the document of `input`.
    #[inline(always)]
    fn make_room_for(&mut self, input: &[u8]) {
        let n = input.len();
        let values = if n > LONG {
            values_about(input)
        } else {
            n / BYTES_PER_VAL + 4
        };
        self.make_room(n + PAD, values);
    }

    #[inline(always)]
    fn make_room(&mut self, bytes: usize, values: usize) {
        self.text.clear();
        self.vals.clear();
        self.text.reserve(bytes);
        self.vals.reserve(values);
    }

    /// Its buffers, which so are not kept for the next document.
    #[inline(always)]
    fn into_buffers(mut self) -> (Vec<u8>, Vec<Val>) {
        let buffers = (
            core::mem::take(&mut self.text),
            core::mem::take(&mut self.vals),
        );
        // Nothing is left to be kept.
        core::mem::forget(self);
        buffers
    }
}

/// Whether `doc`, whose buffers are used and whose content is not, now is the document of `input`.
/// `utf8`: the caller knows `input` is UTF-8 (it held it as `&str`).
/// `lossy`: each malformed UTF-8 byte reads as `MALFORMED_BYTE` instead of declining.
///
/// Never inlined: inside a caller the loop shares its registers with that caller's code, so an edit
/// there raised every clean parse 1-2%.
#[inline(never)]
fn read<const CONVERT: bool, const TAG: bool>(
    doc: &mut Doc,
    input: &[u8],
    max_depth: usize,
    utf8: bool,
    lossy: bool,
    trailing: bool,
    left: &mut Option<Unfinished>,
) -> bool {
    // Validate the original bytes once below if a string could contain non-ASCII.
    let n = input.len();
    doc.make_room_for(input);
    let Doc { text, vals } = doc;
    text.extend_from_slice(input);
    // Of a fixed length, so it takes a few stores and no call, which a small input would feel.
    text.extend_from_slice(&[0; PAD]);
    // SAFETY (every raw read below): `cur` stays at or before `end` (each scan stops at the
    // padding's zeros or at `end`). Even a pair of string blocks fits in the padding.
    let base = text.as_mut_ptr();
    let end = unsafe { base.add(n) };
    let mut r = Reader::<CONVERT, TAG, false>::whole(base, end, vals, max_depth, trailing);
    let cur = r.ws(base);
    if cur == end {
        return false;
    }
    let ok = match unsafe { *cur } {
        b'{' | b'[' => r.whole_root(cur),
        _ => r.lone_scalar(cur).is_some_and(|c| r.ws(c) == end),
    };
    // One UTF-8 pass over the whole input where a string ran long enough to hold a byte above
    // 0x7F: measured cheaper than any per-run or in-scan check.
    // Invalid input is fixed in place by ONE resumed scan of the whole text copy: malformed bytes
    // can stand only inside strings (the reader declines non-ASCII anywhere else), every string
    // lives in `text` at its own offset, and a byte outside any string (the stale tail an
    // unescaped string leaves) is read by nobody, so overwriting it is harmless. A per-string
    // overwrite read every string a second time; it runs only when an escape made a lone
    // surrogate, whose bytes the whole-text scan would call malformed.
    if ok && r.high && !utf8 && partial_json_repair_kernels::utf8_text(input).is_none() {
        if !lossy {
            return false;
        }
        if r.lone {
            doc.overwrite_malformed_strings();
        } else {
            let len = doc.text.len() - PAD;
            partial_json_repair_kernels::overwrite_malformed(&mut doc.text[..len]);
        }
        return true;
    }
    // A closed root holds the whole text it was copied with, so a short one before much other text
    // is read again.
    if !ok && !TAG && (r.stop.open != NONE || r.stop.at > n / 2) {
        let (stop, depth_left) = (r.stop, r.depth_left);
        let doc = core::mem::take(doc);
        *left = Some(Unfinished::of::<CONVERT>(doc, stop, depth_left));
        return false;
    }
    ok
}

/// Whether no backslash takes the quote at `at` for text.
fn lone_quote(text: &[u8], at: usize) -> bool {
    let slashes = text[..at].iter().rev().take_while(|&&byte| byte == b'\\');
    slashes.count() % 2 == 0
}

/// Behind the quote that ends the string whose text starts at `at`.
fn end_of_string(text: &[u8], mut at: usize) -> Option<usize> {
    loop {
        at += partial_json_repair_kernels::find(text.get(at..)?, b"\"");
        if at >= text.len() {
            return None;
        }
        if lone_quote(text, at) {
            return Some(at + 1);
        }
        at += 1;
    }
}

/// How long the last number was, by which the reader guesses where the value behind the next one stands.
///
/// The digits of a number are counted in one step, so the place of the next value would wait for that
/// count, and in a list of numbers each for the one before it. Numbers that stand together are mostly
/// as long as each other: the processor takes that for given, reads on from there and checks later.
///
/// Guessing only while guesses hold, or after two numbers of one length, costs more than it saves.
#[derive(Clone, Copy, Default)]
struct LastLength(usize);

impl LastLength {
    /// Behind the number of `len` bytes at `start`.
    #[inline(always)]
    fn behind(&mut self, start: *mut u8, len: usize) -> *mut u8 {
        let last = &raw mut self.0;
        // SAFETY: the field is this value's own, and the number stands inside the input. The reads are
        // volatile because the compiler would take `len` for the second one, which it knows to be
        // the same, and the next place would wait for it again.
        unsafe {
            if last.read_volatile() == len {
                return start.add(last.read_volatile());
            }
            last.write(len);
            start.add(len)
        }
    }
}

/// How many bytes of a text with escapes are read before the rest is read by blocks
/// (`partial_json_repair_kernels::unescape`), as the texts before it tell.
///
/// Blocks take half the time where escapes stand at places no processor can guess, as in the messages of an
/// agent. Where to change over is itself a guess, though, which one short text does not pay back and text with
/// few escapes never does.
#[derive(Clone, Copy)]
struct BlocksFrom(usize);

impl BlocksFrom {
    const MANY_ESCAPES: Self = Self(1);
    const NOT_KNOWN: Self = Self(512);
    const FEW_ESCAPES: Self = Self(4096);
}

impl Default for BlocksFrom {
    fn default() -> Self {
        Self::NOT_KNOWN
    }
}

/// `GIVEN`: the text is the caller's own, and what changes in it is kept ([`kept::Originals`]). Any other
/// read is compiled without the question.
struct Reader<'v, const CONVERT: bool, const TAG: bool, const GIVEN: bool = false> {
    base: *mut u8,
    end: *mut u8,
    vals: &'v mut Vec<Val>,
    /// Containers that may still open: past the caller's `max_depth` the read declines and the
    /// recovering route answers, which cuts there.
    depth_left: usize,
    /// A string ran past the short-string table scan, so it may hold a byte above 0x7F: the input
    /// gets its one UTF-8 pass after the read.
    high: bool,
    /// An escape produced a lone surrogate (a `LONE` string): its WTF-8 bytes are a code point the
    /// input spelled, which a whole-text overwrite cannot tell from the same bytes sent raw.
    lone: bool,
    /// A comma before a closer closes the container (`parse_known` says when): damaged input of
    /// this kind otherwise read clean up to the comma, declined, and was read again from byte 0 by
    /// recovery (`ours:comma/65536` B/A 1.28 against 937a2280).
    trailing: bool,
    last_length: LastLength,
    blocks_from: BlocksFrom,
    /// Written only where a container's read is refused.
    stop: Stop,
    /// The comments a resumed loop passed; no other loop passes any.
    comments: Option<&'v mut PassedComments>,
    /// What a resumed loop changes, for a caller who gets the text.
    changes: kept::Noting<'v>,
}

impl<'v, const CONVERT: bool, const TAG: bool, const GIVEN: bool> Reader<'v, CONVERT, TAG, GIVEN> {
    #[inline]
    fn whole(
        base: *mut u8,
        end: *mut u8,
        vals: &'v mut Vec<Val>,
        depth_left: usize,
        trailing: bool,
    ) -> Self {
        Self {
            base,
            end,
            vals,
            depth_left,
            high: false,
            lone: false,
            last_length: LastLength::default(),
            blocks_from: BlocksFrom::default(),
            trailing,
            stop: Stop::NEVER,
            comments: None,
            changes: kept::Noting::Nothing,
        }
    }

    /// Reads the list or object at `cur`. Whether it is all of the text.
    #[inline(always)]
    fn whole_root(&mut self, cur: *mut u8) -> bool {
        match self.containers::<false>(cur, &Stop::NEVER) {
            Some(c) if self.ws(c) == self.end => true,
            Some(c) => {
                self.stop.at = self.offset(c) as usize;
                false
            }
            None => false,
        }
    }

    #[inline(always)]
    fn offset(&self, p: *const u8) -> u64 {
        // SAFETY: `p` points into the same buffer as `base`, at or after it.
        unsafe { p.offset_from(self.base) as u64 }
    }

    /// Skips JSON whitespace.
    ///
    /// Indentation goes eight spaces at a time, each step behind a branch the processor predicts, so
    /// that what follows is read ahead ([`foreseen`]). Counting the spaces out of one compare over
    /// sixteen bytes held every line back until its count was known: `apache_builds`, `instruments`
    /// and `mesh.pretty` took 1.4 to 1.6 times the cycles.
    #[inline(always)]
    fn ws(&self, mut p: *mut u8) -> *mut u8 {
        // SAFETY: see `parse`; the padding's zeros end the loop, and a word reaches seven bytes
        // past a space, inside the padding.
        unsafe {
            if *p > b' ' {
                return p;
            }
            if *p == b'\n' {
                p = p.add(1);
            }
            loop {
                let word = load8(p) ^ 0x2020_2020_2020_2020;
                if word == 0 {
                    p = p.add(8);
                } else {
                    p = past_zeros(p, word);
                    if *p <= b' ' {
                        // No space, so a line break or a tab, or a byte that is no whitespace.
                        if !is_ws(*p) {
                            return p;
                        }
                        p = p.add(1);
                        while *p == b'\t' {
                            p = p.add(1);
                        }
                    }
                }
                if *p > b' ' {
                    return p;
                }
            }
        }
    }

    /// [`Self::ws`] as a call.
    #[cold]
    #[inline(never)]
    fn ws_apart(&self, p: *mut u8) -> *mut u8 {
        self.ws(p)
    }

    /// The first byte of the next token from `p` on, and its place. Writers put nothing or one space
    /// before it, which this tells by one look at each byte.
    #[inline(always)]
    fn token(&self, p: *mut u8) -> (*mut u8, u8) {
        // SAFETY: see `parse`; the padding's zeros end the look ahead.
        unsafe {
            let c = *p;
            if c > b' ' {
                return (p, c);
            }
            let second = *p.add(1);
            if c == b' ' && second > b' ' {
                return (p.add(1), second);
            }
            core::hint::cold_path();
            let p = self.ws(p);
            (p, *p)
        }
    }

    /// Puts the string, number or literal at `p` into the next slot, for which the caller made room; the
    /// position past it.
    #[inline(always)]
    fn scalar(&mut self, p: *mut u8, slots: &mut Slots) -> Option<*mut u8> {
        // SAFETY: see `parse`.
        unsafe {
            // One look for a sign and a digit alike: two would tell them apart, and where signs come at random one
            // guess in two is wrong. The point and the stroke between them start no number, which its reader finds.
            // Without a conversion the sign has its branch anyway, and as an arm below this question cost that parse an
            // instruction for each sign.
            if CONVERT {
                match *p {
                    b'"' => return self.string::<false>(p, slots),
                    b'-'..=b'9' => return self.number(p, slots),
                    _ => {}
                }
            }
            match *p {
                b'"' => self.string::<false>(p, slots),
                b'-' | b'0'..=b'9' => self.number(p, slots),
                b't' if load4(p) == u32::from_le_bytes(*b"true") => {
                    slots.put(Val {
                        tag: Kind::True as u64,
                        payload: 0,
                    });
                    Some(p.add(4))
                }
                b'n' if load4(p) == u32::from_le_bytes(*b"null") => {
                    slots.put(Val {
                        tag: Kind::Null as u64,
                        payload: 0,
                    });
                    Some(p.add(4))
                }
                b'f' if load4(p.add(1)) == u32::from_le_bytes(*b"alse") => {
                    slots.put(Val {
                        tag: Kind::False as u64,
                        payload: 0,
                    });
                    Some(p.add(5))
                }
                _ => None,
            }
        }
    }

    /// A raw number (`read_num_raw`): sign, digits, fraction, exponent; the position past it.
    /// The grammar is followed only to find where the token ends.
    #[inline(always)]
    /// Declines (`None`) a token whose value the view could not read: a part with no digit, or a
    /// leading zero before a digit (`01`), which the recovering route reads its own way.
    fn number(&mut self, start: *mut u8, slots: &mut Slots) -> Option<*mut u8> {
        if CONVERT {
            // Every token is read once, digit by digit from its start: finding its end first and reading it
            // then as a number is read later took a fifth more cycles on coordinates. One that is malformed or
            // beyond all doubles is kept as text below, which decides.
            // SAFETY: see `parse`; digit reads stop at the padding's zeros.
            if let Some(short) = unsafe { ShortNumber::at(start) } {
                let (double, end) = short.double();
                // SAFETY: as above, and see `scalar`.
                unsafe {
                    slots.put(Val {
                        tag: self.offset(start) << 16
                            | (end.offset_from(start) as u64) << 8
                            | Kind::Double as u64,
                        payload: double.to_bits(),
                    });
                }
                return Some(end);
            }
            // SAFETY: as above.
            let behind = |len| self.last_length.behind(start, len);
            let (number, end) = unsafe { long_number_to(start, behind) };
            if let Some(double) = number.exact_double()
                && let Some(value) = Val::converted(double, number.tag >> 8, self.offset(start))
            {
                // SAFETY: see `scalar`.
                unsafe { slots.put(value) };
                return Some(end);
            }
            // SAFETY: a number of this length was read here, and `PAD` bytes stand behind all text.
            let value = unsafe { settled(start, number, self.offset(start)) };
            if value.tag != 0 {
                // SAFETY: see `scalar`.
                unsafe { slots.put(value) };
                return Some(end);
            }
        }
        // SAFETY: see `parse`; the padding's zeros are not digits.
        unsafe {
            let (len, end) = past_number(start)?;
            slots.put(Val {
                tag: ((len as u64) << 8) | Kind::Number as u64,
                payload: self.offset(start),
            });
            Some(end)
        }
    }

    /// The string whose quote is at `q` (`read_str_opt`), unescaped in place; the position past it.
    /// `UNLEARNT`: it stands among others of a list, see [`first_plain_unlearnt`].
    #[inline(always)]
    fn string<const UNLEARNT: bool>(&mut self, q: *mut u8, slots: &mut Slots) -> Option<*mut u8> {
        // SAFETY: see `parse`.
        unsafe {
            let start = q.add(1);
            // Short ASCII strings (keys, most values) end inside the first block;
            // anything longer, or holding non-ASCII, goes to the block scan.
            let mut src = if UNLEARNT {
                first_plain_unlearnt::<TAG>(start)
            } else {
                first_plain::<TAG>(start)
            };
            // One constant for every plain exit stays in a register across the loop: a second one
            // costs each string an instruction. `TAG` is a constant too.
            let mut flag = QUOTELESS;
            if *src == b'"' {
                if TAG {
                    flag = NOESC;
                }
            } else {
                // The tagging read tags long strings too, as yyjson's skip loop does: its block scan
                // also stops at a control byte, and only a quote stop tags.
                let clean = if TAG {
                    let (stop, quote) = self.run_end_noesc(src)?;
                    src = if quote { stop } else { self.run_end(stop)? };
                    quote
                } else {
                    let Some(stop) = self.run_end(src) else {
                        return self.cut_in_string();
                    };
                    src = stop;
                    false
                };
                if *src == b'\\' {
                    let (value, end) = self.escaped(start, src, src)?;
                    slots.put(value);
                    return Some(end);
                }
                if clean {
                    flag = NOESC;
                }
            }
            let len = src.offset_from(start) as u64;
            slots.put(Val {
                tag: (len << 8) | Kind::Str as u64 | u64::from(flag),
                payload: self.offset(start),
            });
            Some(src.add(1))
        }
    }

    /// Reads the strings of a list that follow each other from the comma at `comma` on. The place behind the last one,
    /// the slot behind its value and whether all could be read: if not, the place is where the one stands that could not.
    ///
    /// Apart from [`Self::containers`], whose records cost up to a tenth more with this loop inside.
    ///
    /// # Safety
    /// `comma` stands inside padded text.
    #[inline(never)]
    unsafe fn more_strings(
        &mut self,
        mut comma: *mut u8,
        mut slots: Slots,
    ) -> (*mut u8, *mut Val, bool) {
        // SAFETY: the caller's contract; each slot is asked for before it is filled.
        unsafe {
            while slots.next <= slots.last
                && let Some(quote) = string_behind(comma)
            {
                let Some(next) = self.string::<true>(quote, &mut slots) else {
                    return (quote, slots.next, false);
                };
                comma = next;
            }
        }
        (comma, slots.next, true)
    }

    /// Refuses a string that goes on where the text ends. All of it was read, and stands as it came.
    #[cold]
    fn cut_in_string<T>(&mut self) -> Option<T> {
        let end = self.offset(self.end) as usize;
        (self.stop.touched, self.stop.written) = (end, end);
        None
    }

    /// Find the first `"` or `\\` at or after `p`. Only the end of the window returns
    /// `None`, so a paused reader can skip that prefix. UTF-8 is checked separately.
    ///
    /// Long strings decide the string-heavy rows, where the byte-at-a-time table and per-sequence
    /// masks read 2-3.6x the replaced route (`string/1048576`, `cjk/32768` at 0b205ece): sixteen
    /// bytes per compare (sonic-rs's `StringBlock` scan, minus the control test this reader
    /// does not need) find the end.
    #[inline(always)]
    fn run_end(&mut self, mut p: *mut u8) -> Option<*mut u8> {
        use sonic_simd::{BitMask as _, Mask as _, Simd as _, u8x16};
        // SAFETY: see `parse`; each load starts before `end`, and 16 bytes from there stay inside
        // the 64-byte padding.
        unsafe {
            // A long run may hold non-ASCII: the whole input is checked once at the end
            // (`Reader::high`), as sonic-rs checks it, instead of a test per block and a
            // validator call per run.
            loop {
                let v = u8x16::loadu(p);
                let hits = (v.eq(&u8x16::splat(b'"')) | v.eq(&u8x16::splat(b'\\'))).bitmask();
                if !hits.all_zero() {
                    p = p.add(hits.first_offset());
                    break;
                }
                p = p.add(16);
                if p >= self.end {
                    return None;
                }
            }
            if p >= self.end {
                return None;
            }
            self.high = true;
            Some(p)
        }
    }

    /// [`Self::run_end`] for the tagging read: the block scan also stops at a control byte, and
    /// the flag says the stop is a quote or backslash (nothing before it needs escaping on write).
    /// A control stop hands the rest to `run_end`, untagged. Only `Reader<_, true>` calls it, so
    /// plain `parse` pays nothing for the added compare.
    #[inline(always)]
    fn run_end_noesc(&mut self, mut p: *mut u8) -> Option<(*mut u8, bool)> {
        use sonic_simd::{BitMask as _, Mask as _, Simd as _, u8x16};
        // SAFETY: as `run_end`.
        unsafe {
            loop {
                let v = u8x16::loadu(p);
                let hits = (v.eq(&u8x16::splat(b'"'))
                    | v.eq(&u8x16::splat(b'\\'))
                    | v.le(&u8x16::splat(0x1f)))
                .bitmask();
                if !hits.all_zero() {
                    p = p.add(hits.first_offset());
                    break;
                }
                p = p.add(16);
                if p >= self.end {
                    return None;
                }
            }
            if p >= self.end {
                return None;
            }
            self.high = true;
            Some((p, *p >= 0x20))
        }
    }

    /// Reads on in a string whose text starts at `start`, stands decoded before `dst` and is read
    /// before `src`: the string and the position past it. `None`: it does not end here, and
    /// [`Stop`] says how far it was read.
    fn text_on(&mut self, start: *mut u8, dst: *mut u8, src: *mut u8) -> Option<(Val, *mut u8)> {
        if dst < src {
            return self.escaped(start, dst, src);
        }
        let Some(stop) = self.run_end(src) else {
            return self.cut_in_string();
        };
        // SAFETY: `run_end` stops inside the text.
        if unsafe { *stop } == b'\\' {
            return self.escaped(start, stop, stop);
        }
        let len = self.offset(stop) - self.offset(start);
        let value = Val {
            tag: (len << 8) | Kind::Str as u64,
            payload: self.offset(start),
        };
        // SAFETY: as above.
        Some((value, unsafe { stop.add(1) }))
    }

    /// Takes the escapes from `src` on out by blocks: how far the text is read and written then. The same
    /// places come back where a block holds an escape that only [`Self::escaped`] takes.
    ///
    /// # Safety
    ///
    /// As for every read here; `dst < src`, and no backslash stands open before `src`.
    #[inline(never)]
    unsafe fn by_blocks(&mut self, src: *mut u8, dst: *mut u8) -> (*mut u8, *mut u8) {
        let (from, to) = (self.offset(src) as usize, self.offset(dst) as usize);
        let all = self.offset(self.end) as usize + PAD;
        // SAFETY: the text up to the end of its padding is one initialised block, which this reader alone holds.
        let text = unsafe { core::slice::from_raw_parts_mut(self.base, all) };
        let done = partial_json_repair_kernels::unescape(text, from, to);
        // Fewer bytes say little.
        if done.read - from >= 256 {
            self.blocks_from = if done.mostly_plain {
                BlocksFrom::FEW_ESCAPES
            } else {
                BlocksFrom::MANY_ESCAPES
            };
        }
        // SAFETY: both places are inside the text.
        unsafe { (self.base.add(done.read), self.base.add(done.written)) }
    }

    /// The rest of a string from its first escape at `src`, unescaped down behind the read
    /// position (yyjson's `copy_ascii` path): plain runs move with one copy each. A refused one
    /// has changed the text up to where it stopped.
    #[inline(never)]
    fn escaped(
        &mut self,
        start: *mut u8,
        mut dst: *mut u8,
        mut src: *mut u8,
    ) -> Option<(Val, *mut u8)> {
        macro_rules! refuse {
            () => {{
                let read = src.min(self.end);
                self.stop.touched = self.offset(read) as usize;
                // A whole block was moved, zeros behind the end with it.
                self.stop.written =
                    (self.offset(dst) - (self.offset(src) - self.offset(read))) as usize;
                return None;
            }};
        }
        if GIVEN && let kept::Noting::Originals(originals) = &mut self.changes {
            // SAFETY: the text up to its end is one initialised block, which this reader alone holds.
            let (text, from) = unsafe {
                let len = self.end.offset_from(self.base) as usize;
                let from = src.offset_from(self.base) as usize;
                (core::slice::from_raw_parts(self.base, len), from)
            };
            originals.keep(text, from);
        }
        // Behind an escape stands a run of plain text, often empty, and behind that the closing quote or the
        // next escape: the padding holds neither, so what a mask finds needs one test and not one for every
        // byte that may stand there. The processor starts about one straight piece of code a cycle, and with
        // such tests an escape took seven.
        //
        // SAFETY: see `parse`; `dst <= src` always, since an escape is at least as long as the
        // bytes it decodes to.
        unsafe {
            use sonic_simd::{BitMask as _, Mask as _, Simd as _, u8x16};
            let stops = |v: &u8x16| v.eq(&u8x16::splat(b'"')) | v.eq(&u8x16::splat(b'\\'));
            // What runs hold beyond ASCII is checked with the whole input.
            self.high = true;
            let mut lone = 0;
            'text: loop {
                // Most runs between two escapes end within one block. `dst < src` once an escape shrank the
                // text, so a clean block is stored whole. At a stop, never overwrite the delimiter or the
                // following text.
                let first = u8x16::loadu(src);
                let hits = stops(&first).bitmask();
                if hits.all_zero() {
                    if src >= self.end {
                        refuse!();
                    }
                    first.storeu(dst);
                    src = src.add(16);
                    dst = dst.add(16);
                    // Little text left never pays for the change: that of a short document, or of a
                    // stream's piece.
                    if src.offset_from(start) as usize >= self.blocks_from.0
                        && self.end as usize >= src as usize + 512
                    {
                        let before = src;
                        (src, dst) = self.by_blocks(src, dst);
                        if src != before {
                            continue 'text;
                        }
                    }
                    // Only the no-hit branch can reach the zero padding.
                    let n = loop {
                        // Load both halves before moving either. They overlap the
                        // destination and the 64 zero bytes cover a final short pair.
                        let first = u8x16::loadu(src);
                        let second = u8x16::loadu(src.add(16));
                        if !(stops(&first) | stops(&second)).bitmask().all_zero() {
                            let low = stops(&first).bitmask();
                            if !low.all_zero() {
                                break low.first_offset();
                            }
                            first.storeu(dst);
                            src = src.add(16);
                            dst = dst.add(16);
                            break stops(&second).bitmask().first_offset();
                        }
                        first.storeu(dst);
                        second.storeu(dst.add(16));
                        src = src.add(32);
                        dst = dst.add(32);
                        if src >= self.end {
                            refuse!();
                        }
                    };
                    (src, dst) = move_run(src, dst, n);
                } else {
                    (src, dst) = move_run(src, dst, hits.first_offset());
                }
                loop {
                    if *src == b'"' {
                        break 'text;
                    }
                    let code = *src.add(1);
                    if let Some(byte) = crate::escapes::simple_escape(code) {
                        *dst = byte.get();
                        // Each arm its own way on: joined, they had the next place wait for a sum.
                        (src, dst) = (foreseen(src.add(2)), dst.add(1));
                    } else {
                        if code != b'u' {
                            refuse!();
                        }
                        let Some((cp, used)) = self.unicode(src) else {
                            refuse!()
                        };
                        if (0xD800..0xE000).contains(&cp) {
                            lone = u64::from(LONE);
                            self.lone = true;
                        }
                        dst = dst.add(wtf8(cp, dst));
                        src = src.add(used);
                    }
                    // One escape often follows another: a blank line, or text of another script.
                    if *src != b'\\' {
                        break;
                    }
                }
            }
            let len = dst.offset_from(start) as u64;
            let value = Val {
                tag: (len << 8) | Kind::Str as u64 | lone,
                payload: self.offset(start),
            };
            Some((value, src.add(1)))
        }
    }

    /// The code point of the `\u` escape at `p` (a surrogate pair joined) and the bytes it used.
    fn unicode(&self, p: *const u8) -> Option<(u32, usize)> {
        // SAFETY: see `parse`; a cut escape reads padding zeros, which are not hex digits.
        unsafe {
            let hex = |at: *const u8| -> Option<u32> {
                let mut v = 0;
                let mut bad = 0;
                for k in 0..4 {
                    let d = HEX[usize::from(*at.add(k))];
                    bad |= d;
                    v = v * 16 + u32::from(d);
                }
                // Any non-hex byte (0xFF) shows in the OR as a value above 15.
                (bad <= 15).then_some(v)
            };
            let hi = hex(p.add(2))?;
            if (0xD800..0xDC00).contains(&hi) && *p.add(6) == b'\\' && *p.add(7) == b'u' {
                let lo = hex(p.add(8))?;
                if (0xDC00..0xE000).contains(&lo) {
                    return Some((0x10000 + ((hi - 0xD800) << 10) + (lo - 0xDC00), 12));
                }
            }
            Some((hi, 6))
        }
    }

    /// Writes the `open` containers above the place `below`, the innermost of `kind`, as open ones stand in the values: what each holds so far, and
    /// in place of its size the index of the one around it. The outermost has that already.
    ///
    /// # Safety
    /// All of them have places in the values, and the first one's is written.
    #[cold]
    #[inline(never)]
    unsafe fn link(&mut self, below: *mut Open, open: usize, kind: Kind) {
        let mut parent = NONE as u64;
        // SAFETY: the caller's contract.
        unsafe {
            for depth in 1..=open {
                let place = below.add(depth);
                let value = (*place).value;
                // How many the innermost holds stands with the loop alone: the tag of its place is not written.
                let tag = if depth == open {
                    kind as u64
                } else {
                    (*place).tag
                };
                if depth == 1 {
                    (*value).tag = tag;
                } else {
                    value.write(Val {
                        tag,
                        payload: parent,
                    });
                }
                parent = Slots::index(self.vals, value) as u64;
            }
        }
    }

    /// More room for values, and for open containers if all places of `nest` are taken: in `held`, or behind the values
    /// when it has too few. The `open` ones are put there again from what [`Self::link`] wrote of them. Returns where
    /// values go on and the place of the innermost.
    ///
    /// Behind the values both get room for as much as they hold, so that where each value opens another list both run
    /// out at once: in steps of their own all that is open moved twice as often.
    ///
    /// # Safety
    /// They are linked, and all before `slots.next` is written.
    #[cold]
    #[inline(never)]
    unsafe fn grown(
        &mut self,
        slots: Slots,
        nest: &mut Nest,
        held: *mut Open,
        innermost: *mut Open,
    ) -> (Slots, *mut Open) {
        slots.store(self.vals);
        // SAFETY: the room is there, and each link is the index of a value.
        unsafe {
            let open = innermost.offset_from(nest.below) as usize;
            let mut at = Slots::index(self.vals, (*innermost).value);
            if open == nest.places {
                nest.places = (open * 2).max((self.vals.capacity() - self.vals.len()) / 2);
            }
            let (behind, more) = if nest.places > Nest::HELD {
                (nest.places + 1, open)
            } else {
                (0, 0)
            };
            self.vals.reserve(Slots::ROOM + behind + more);
            let mut slots = Slots::after(self.vals);
            slots.last = slots.last.sub(behind);
            nest.below = if behind == 0 {
                held
            } else {
                slots.last.add(Slots::ROOM).cast()
            };
            nest.below.write(Open::NONE);
            for depth in (1..=open).rev() {
                nest.below.add(depth).write(Open {
                    value: Slots::at(self.vals, at),
                    tag: self.vals[at].tag,
                });
                at = self.vals[at].payload as usize;
            }
            // They moved, so the next opener asks how far it may go.
            nest.full = nest.below.add(open);
            (slots, nest.full)
        }
    }

    /// Keeps where the container loop stopped, for recovery to go on from. Out of line: clean input
    /// never comes here.
    #[cold]
    #[inline(never)]
    fn stopped(&mut self, cur: *mut u8, open: usize, len: u64, want: Want) -> Option<*mut u8> {
        self.stop = Stop {
            at: self.offset(cur) as usize,
            open,
            len,
            want,
            touched: self.stop.touched,
            written: self.stop.written,
            loose: 0,
        };
        None
    }

    /// Past the comments at `cur` and the white space around them; `None` where none stands that also
    /// ends inside the text.
    #[cold]
    #[inline(never)]
    fn pass_comments(&mut self, mut cur: *mut u8, allowed: u8) -> Option<*mut u8> {
        let first = cur;
        let mut passed = None;
        // SAFETY: the text up to `end` is one initialised block, read here and written nowhere, and
        // its padding ends every look ahead.
        let text = unsafe {
            core::slice::from_raw_parts(self.base, self.end.offset_from(self.base) as usize)
        };
        if allowed & Stop::COMMENT == 0 {
            return None;
        }
        loop {
            let at = self.offset(cur) as usize;
            let Some([b'/', kind @ (b'/' | b'*')]) = text.get(at..at + 2) else {
                break;
            };
            let CommentEnd::Closed(end) = comment_end(text, *kind, at + 2) else {
                if let kept::Noting::Edits(changes) = &mut self.changes {
                    changes.open_comment = kept::OpenComment::Window(at..text.len());
                }
                break;
            };
            self.changes.note(at, end, Becomes::Nothing);
            // SAFETY: `end` is inside the text.
            cur = self.ws(unsafe { self.base.add(end) });
            passed = Some(cur);
        }
        if let Some(after) = passed {
            let start = self.offset(first) as usize;
            let end = self.offset(after) as usize;
            if let Some(history) = &mut self.comments {
                history.add(text, start, end);
            }
        }
        passed
    }

    /// Writes the text from `from` to `to`.
    #[inline(always)]
    fn loose_text(&mut self, from: *mut u8, to: *mut u8, becomes: Becomes, slots: &mut Slots) {
        if self.changes.is_wanted() {
            self.note(from, to, becomes);
        }
        // Match recovery's string storage. The spelling walk needs the consumed
        // delimiter even when the caller did not request a repair log.
        if matches!(becomes, Becomes::Requoted) {
            // SAFETY: both loose readers verified the closing quote at `to`
            // in the writable document and resume at its following separator.
            unsafe { to.write(recover::TAKEN) };
        }
        // SAFETY: both point into the text, `to` not before `from`.
        let len = unsafe { to.offset_from(from) } as u64;
        let value = Val {
            tag: len << 8 | Kind::Str as u64,
            payload: self.offset(from),
        };
        // SAFETY: see `scalar`.
        unsafe { slots.put(value) };
    }

    /// Out of line: only a caller who gets the text asks for it.
    #[cold]
    #[inline(never)]
    fn note(&mut self, from: *mut u8, to: *mut u8, becomes: Becomes) {
        let (from, to) = (self.offset(from) as usize, self.offset(to) as usize);
        self.changes.note(from, to, becomes);
    }

    /// A container closes at `cur` behind a comma.
    #[cold]
    #[inline(never)]
    fn note_comma(&mut self, cur: *mut u8) {
        let closer = self.offset(cur) as usize;
        // SAFETY: as in `pass_comments`.
        let text = unsafe { core::slice::from_raw_parts(self.base, closer) };
        match &mut self.changes {
            kept::Noting::Nothing | kept::Noting::Originals(_) => {}
            kept::Noting::LastEnd(end) => **end = closer,
            kept::Noting::Edits(changes) => changes.without_comma(text, closer),
        }
    }

    /// The end of the single-quoted text at `from`: its first quote, no backslash before it.
    #[inline(always)]
    fn single_quoted(&self, from: *mut u8) -> Option<*mut u8> {
        // A zero in the padding ends the block. A literal zero in the input is data.
        const PLAIN_SINGLE: [bool; 256] = {
            let mut plain = [true; 256];
            plain[0] = false;
            plain[b'\'' as usize] = false;
            plain[b'\\' as usize] = false;
            plain
        };
        let mut p = from;
        // SAFETY: `from` is past a byte of the text, and the padding's zeros follow its end.
        unsafe {
            loop {
                for _ in 0..16 {
                    if !PLAIN_SINGLE[usize::from(*p)] {
                        break;
                    }
                    p = p.add(1);
                }
                match *p {
                    b'\'' => return Some(p),
                    b'\\' => return None,
                    0 if p >= self.end => return None,
                    _ => p = p.add(1),
                }
            }
        }
    }

    /// An identifier or single-quoted key with its colon right after it, as recovery reads it: the
    /// position of the colon. Every other key goes to recovery. Damage of one kind usually fills a
    /// whole document, and leaving this loop at each token costs more than reading the token.
    #[inline(always)]
    fn loose_key(&mut self, cur: *mut u8, allowed: u8, slots: &mut Slots) -> Option<*mut u8> {
        // SAFETY: `cur` is inside the text or at its padding, whose zeros end every scan.
        unsafe {
            let first = *cur;
            if first == b'\'' && allowed & Stop::SINGLE_QUOTE != 0 {
                let from = cur.add(1);
                let to = self.single_quoted(from)?;
                if *to.add(1) != b':' {
                    return None;
                }
                self.loose_text(from, to, Becomes::Requoted, slots);
                return Some(to.add(1));
            }
            if allowed & Stop::UNQUOTED_KEY == 0 || !(first.is_ascii_alphabetic() || first == b'_')
            {
                return None;
            }
            let mut p = cur.add(1);
            while (*p).is_ascii_alphanumeric() || *p == b'_' {
                p = p.add(1);
            }
            if *p != b':' {
                return None;
            }
            self.loose_text(cur, p, Becomes::Quoted, slots);
            Some(p)
        }
    }

    /// A single-quoted string or Python literal with a separator right after it, as recovery reads
    /// it: the position of the separator. Every other value goes to recovery.
    #[inline(always)]
    fn loose_value(&mut self, cur: *mut u8, allowed: u8, slots: &mut Slots) -> Option<*mut u8> {
        // SAFETY: as for `loose_key`; the padding holds the bytes past a word the end cuts.
        unsafe {
            let ends = |p: *mut u8| matches!(*p, b',' | b'}' | b']');
            let (kind, met, len) = match *cur {
                b'\'' if allowed & Stop::SINGLE_QUOTE != 0 => {
                    let from = cur.add(1);
                    let to = self.single_quoted(from)?;
                    if !ends(to.add(1)) {
                        return None;
                    }
                    self.loose_text(from, to, Becomes::Requoted, slots);
                    return Some(to.add(1));
                }
                b'T' if load4(cur) == u32::from_le_bytes(*b"True") => {
                    (Kind::True, Stop::LITERAL_CASE, 4)
                }
                b'F' if load4(cur.add(1)) == u32::from_le_bytes(*b"alse") => {
                    (Kind::False, Stop::LITERAL_CASE, 5)
                }
                b'N' if load4(cur) == u32::from_le_bytes(*b"None") => {
                    (Kind::Null, Stop::NULL_ALIAS, 4)
                }
                _ => return None,
            };
            let end = cur.add(len);
            if allowed & met == 0 || !ends(end) {
                return None;
            }
            if self.changes.is_wanted() {
                let becomes = match kind {
                    Kind::True => Becomes::True,
                    Kind::False => Becomes::False,
                    _ => Becomes::Null,
                };
                self.note(cur, end, becomes);
            }
            slots.put(Val {
                tag: kind as u64,
                payload: 0,
            });
            Some(end)
        }
    }

    /// The one string, number or literal at `p`, appended to the values; the position past it.
    fn lone_scalar(&mut self, p: *mut u8) -> Option<*mut u8> {
        let mut slots = Slots::after(self.vals);
        let end = self.scalar(p, &mut slots);
        slots.store(self.vals);
        end
    }

    /// Reads the strings, numbers and literals from `on.start` on that each fill a line into `on.lines`, as
    /// [`read_lines`] has them. The last value is read too, but not told to fill its line: its end comes
    /// back, `None` where none could be read.
    ///
    /// A loop of its own, because what a line of a few bytes costs is not its value but all that is asked
    /// of a value that may be of any kind and share its line.
    #[inline(never)]
    fn scalars_on_lines(&mut self, on: &mut OnLines<'_>, most: usize) -> Option<*mut u8> {
        let mut slots = Slots::after(self.vals);
        // Apart from `on`, or the place of each value would wait for the last one's to be stored.
        let (mut p, mut value) = (on.start, on.value);
        let base = on.base;
        // SAFETY: as in `read_lines`, whose text this is; room for two is made before each value.
        let read = unsafe {
            loop {
                if slots.next > slots.last {
                    slots.store(self.vals);
                    slots = Slots::after(self.vals);
                }
                let quoted = *p == b'"';
                let Some(end) = self.scalar(p, &mut slots) else {
                    break None;
                };
                let breaks = end.add(usize::from(*end == b'\r'));
                if *breaks != b'\n' || !quoted && end.offset_from(p) as usize > most {
                    break Some(end);
                }
                let (start, to) = (p.offset_from(base), end.offset_from(base));
                on.lines.push((value, start as usize, to as usize));
                value += 1;
                p = breaks.add(1);
            }
        };
        slots.store(self.vals);
        on.waits = value > on.value;
        (on.start, on.value) = (p, value);
        read
    }

    /// Reads the lists and objects from `on.start` on that each fill a line, as [`Self::scalars_on_lines`]
    /// does scalars. Never a part of its caller, whose values would push the loop's own out of registers.
    #[inline(never)]
    fn containers_on_lines(&mut self, on: &mut OnLines<'_>) -> Option<*mut u8> {
        let start = on.start;
        self.containers_in::<false, false, true>(start, &Stop::NEVER, &mut &[][..], Some(on))
    }

    /// One root container at `cur`, appended to the values; the position just past its closer.
    /// `RESUME` goes on inside the containers recovery left open instead (`from`), a second
    /// instance so a clean read carries no test for it.
    fn containers<const RESUME: bool>(&mut self, cur: *mut u8, from: &Stop) -> Option<*mut u8> {
        self.containers_in::<RESUME, false, false>(cur, from, &mut &[][..], None)
    }

    // A growing document already owns the stack above `from`. Read it only at
    // closers. Specialize that case so recovery on an ordinary document carries
    // no second stack through its whole loop (measurable on dirty streams).
    //
    // `LINES`: a root that fills its line is put on the list, and the one that begins the next line is read
    // without leaving the loop. To call it for each root costs a short record more than its text does.
    fn containers_in<const RESUME: bool, const GROWING: bool, const LINES: bool>(
        &mut self,
        mut cur: *mut u8,
        from: &Stop,
        parents: &mut &[usize],
        mut lines: Option<&mut OnLines<'_>>,
    ) -> Option<*mut u8> {
        let mut slots = Slots::after(self.vals);
        let mut ctn_len = from.len;
        let mut at = At::ArrVal;
        // `depth_left` learns of what was opened here only where the read stops: what closes again changes nothing.
        let mut held = [const { core::mem::MaybeUninit::<Open>::uninit() }; Nest::HELD + 1];
        let held = held.as_mut_ptr().cast::<Open>();
        let mut nest = Nest {
            below: held,
            full: held.wrapping_add(
                self.depth_left
                    .saturating_add(usize::from(RESUME))
                    .min(Nest::HELD),
            ),
            places: Nest::HELD,
        };
        // The innermost open container.
        let mut top = held;
        // SAFETY: see `parse`; what is open has a slot before `slots.next`, and `room!` runs before each key and item, so
        // that the two values a member may take have their slots. `top` stays among the places: `open_in!` asks for `full`
        // and `close!` for the place below the outermost before they move it.
        unsafe {
            top.write(Open::NONE);
            if RESUME {
                top = top.add(1);
                (*top).value = Slots::at(self.vals, from.open);
            }
            // How many are open, the one a resumed read began in among them.
            macro_rules! open {
                () => {
                    top.offset_from(nest.below) as usize
                };
            }
            // Writes what is open into the values, which then may move or be left.
            macro_rules! link {
                () => {{
                    let kind = match at {
                        At::ArrVal | At::ArrSep => Kind::Array,
                        At::ObjKey | At::ObjSep => Kind::Object,
                    };
                    self.link(nest.below, open!(), kind);
                }};
            }
            // Room for values, and places for what is open if all are taken.
            macro_rules! grow {
                () => {{
                    link!();
                    // By value: a loan of them would keep them in memory through the whole loop.
                    (slots, top) = self.grown(slots, &mut nest, held, top);
                }};
            }
            macro_rules! room {
                () => {
                    if slots.next > slots.last {
                        core::hint::cold_path();
                        grow!();
                    }
                };
            }
            macro_rules! stop {
                ($want:expr) => {{
                    link!();
                    self.depth_left -= open!() - usize::from(RESUME);
                    slots.store(self.vals);
                    let open = Slots::index(self.vals, (*top).value);
                    return self.stopped(cur, open, ctn_len, $want);
                }};
            }
            // The list or object at `cur` is the one being read from now on.
            macro_rules! enter {
                () => {{
                    at = if *cur == b'{' { At::ObjKey } else { At::ArrVal };
                    top = top.add(1);
                    (*top).value = slots.next;
                    ctn_len = 0;
                    cur = cur.add(1);
                }};
            }
            // Opens the root at `cur`.
            macro_rules! open_root {
                () => {{
                    if self.depth_left == 0 {
                        stop!(Want::Value);
                    }
                    let kind = if *cur == b'{' {
                        Kind::Object
                    } else {
                        Kind::Array
                    };
                    enter!();
                    slots.put(Val {
                        tag: kind as u64,
                        payload: NONE as u64,
                    });
                }};
            }
            // Opens the container at `cur` inside the innermost one, which is of `$kind`.
            macro_rules! open_in {
                ($kind:expr) => {{
                    if top == nest.full {
                        core::hint::cold_path();
                        let may = self.depth_left.saturating_add(usize::from(RESUME));
                        if open!() == may {
                            stop!(Want::Value);
                        }
                        if open!() == nest.places {
                            grow!();
                        }
                        nest.full = nest.below.add(may.min(nest.places));
                    }
                    debug_assert!(open!() < nest.places, "no place left");
                    (*top).tag = ((ctn_len + 1) << 8) | $kind as u64;
                    enter!();
                    // Written when it closes, or by `link!`.
                    slots.next = slots.next.add(1);
                }};
            }
            // Closes the innermost container at its closer; returns from the whole read at the root's close.
            macro_rules! close {
                ($kind:expr) => {
                    'closed: {
                        cur = cur.add(1);
                        let ctn = (*top).value;
                        let around = (*top.sub(1)).tag;
                        if around != Open::NONE.tag {
                            ctn.write(Val {
                                tag: (ctn_len << 8) | $kind as u64,
                                payload: slots.next.offset_from(ctn) as u64,
                            });
                            top = top.sub(1);
                            ctn_len = around >> 8;
                            at = if around as u8 == Kind::Object as u8 {
                                At::ObjSep
                            } else {
                                At::ArrSep
                            };
                            break 'closed;
                        }
                        // A root, or one that was open before this read.
                        let v = &mut *ctn;
                        let mut parent = if RESUME { v.payload as usize } else { NONE };
                        if RESUME {
                            self.depth_left += 1;
                        }
                        v.tag = (ctn_len << 8) | $kind as u64;
                        v.payload = slots.next.offset_from(ctn) as u64;
                        if parent == NONE {
                            if GROWING && let Some((&outer, rest)) = parents.split_last() {
                                // Unlike a link written by open! above, this index comes
                                // from the caller and must name an initialized slot.
                                assert!(outer < self.vals.len());
                                *parents = rest;
                                parent = outer;
                            } else {
                                if LINES
                                    && let Some(on) = lines.as_deref_mut()
                                    && on.next_begins(
                                        cur,
                                        ctn_len > u64::from(v.tag as u8 == Kind::Array as u8),
                                    )
                                {
                                    cur = on.start;
                                    top = top.sub(1);
                                    ctn_len = 0;
                                    room!();
                                    on.value = Slots::index(self.vals, slots.next);
                                    open_root!();
                                    break 'closed;
                                }
                                slots.store(self.vals);
                                return Some(cur);
                            }
                        }
                        (*top).value = self.vals.as_mut_ptr().add(parent);
                        let t = (*(*top).value).tag;
                        ctn_len = t >> 8;
                        at = if t as u8 == Kind::Object as u8 {
                            At::ObjSep
                        } else {
                            At::ArrSep
                        };
                    }
                };
            }
            // What stands at `cur` is no clean scalar: a loose value is counted in `ctn`.
            // `$again`: what to do where a comment stood instead, with `cur` past it.
            macro_rules! unread {
                ($again:expr) => {{
                    core::hint::cold_path();
                    if RESUME && let Some(next) = self.loose_value(cur, from.loose, &mut slots) {
                        cur = next;
                        ctn_len += 1;
                    } else {
                        core::hint::cold_path();
                        if RESUME && let Some(next) = self.pass_comments(cur, from.loose) {
                            cur = next;
                            $again
                        }
                        stop!(Want::Value);
                    }
                }};
            }
            // Reads the scalar at `cur` and counts it in `ctn`; `$again` as above.
            macro_rules! scalar {
                ($again:expr) => {{
                    if let Some(next) = self.scalar(cur, &mut slots) {
                        cur = next;
                        ctn_len += 1;
                    } else {
                        unread!($again);
                    }
                }};
            }
            // Punctuation decides the next state directly. Only layout or a comment
            // can keep the reader in the same separator state.
            //
            // A comma right behind the value is asked for once ahead of the loop, so that the code of a
            // member runs on into the next one. As the first question of the loop it was jumped to from
            // every value: 2% to 5% more instructions, up to 10% more cycles.
            macro_rules! separator {
                ($closer:literal, $kind:expr, $again:pat, $leave:lifetime) => {
                    if *cur == b',' {
                        cur = cur.add(1);
                    } else {
                        loop {
                            // Alone, so that it is tested before the layout bytes.
                            if *cur == b',' {
                                cur = cur.add(1);
                                break;
                            }
                            match *cur {
                                $closer => {
                                    close!($kind);
                                    if !matches!(at, $again) {
                                        break $leave;
                                    }
                                }
                                c if is_ws(c) => {
                                    core::hint::cold_path();
                                    cur = self.ws(cur);
                                }
                                _ => {
                                    core::hint::cold_path();
                                    if RESUME
                                        && let Some(next) = self.pass_comments(cur, from.loose)
                                    {
                                        cur = next;
                                        continue;
                                    }
                                    stop!(Want::Comma);
                                }
                            }
                        }
                    }
                };
            }
            room!();
            if RESUME {
                let object = (*(*top).value).tag as u8 == Kind::Object as u8;
                // Before the next opener: what it is opened in has a kind.
                at = if object { At::ObjKey } else { At::ArrVal };
                at = match (from.want, object) {
                    (Want::Comma, true) => At::ObjSep,
                    (Want::Comma, false) => At::ArrSep,
                    // The value of a key recovery read.
                    (Want::Value, true) if matches!(*cur, b'{' | b'[') => {
                        open_in!(Kind::Object);
                        at
                    }
                    (Want::Value, true) => {
                        // Recovery stands at a value, never at a comment.
                        scalar!({});
                        At::ObjSep
                    }
                    (_, true) => At::ObjKey,
                    (_, false) => At::ArrVal,
                };
            } else {
                open_root!();
            }
            // Each container kind runs as one straight loop (yyjson's goto chain): after a value
            // the separator is tested inline and the next key or value read at once, so the state
            // dispatch below runs only when a container opens or closes, never per token.
            //
            // `cold_path` keeps a member with a string, number or literal in few straight runs of
            // code: the processor starts about one run a cycle, whatever stands in it. An opener or
            // closer has more to do and does not feel its jump. Lists of short items took 1.1x to
            // 1.2x the cycles with those arms between the items.
            loop {
                match at {
                    At::ObjKey | At::ObjSep => 'object: {
                        // After a value: the comma before the next key, past every object that
                        // closes here. Leaves for the state dispatch where an array goes on.
                        macro_rules! next_key {
                            () => {
                                separator!(b'}', Kind::Object, At::ObjSep, 'object)
                            };
                        }
                        if matches!(at, At::ObjSep) {
                            next_key!();
                        }
                        'member: loop {
                            room!();
                            let c;
                            (cur, c) = self.token(cur);
                            if c != b'"' {
                                core::hint::cold_path();
                                if c == b'}' && (ctn_len == 0 || self.trailing) {
                                    if RESUME && ctn_len > 0 && self.changes.is_wanted() {
                                        self.note_comma(cur);
                                    }
                                    close!(Kind::Object);
                                    if !matches!(at, At::ObjSep) {
                                        break 'object;
                                    }
                                    next_key!();
                                    continue;
                                }
                                let key = if RESUME {
                                    self.loose_key(cur, from.loose, &mut slots)
                                } else {
                                    None
                                };
                                let Some(next) = key else {
                                    if RESUME
                                        && let Some(next) = self.pass_comments(cur, from.loose)
                                    {
                                        cur = next;
                                        continue;
                                    }
                                    stop!(Want::Key);
                                };
                                cur = next;
                            } else {
                                let Some(next) = self.string::<false>(cur, &mut slots) else {
                                    stop!(Want::Key);
                                };
                                cur = next;
                            }
                            if *cur != b':' {
                                core::hint::cold_path();
                                cur = self.ws(cur);
                                if RESUME && let Some(next) = self.pass_comments(cur, from.loose) {
                                    cur = next;
                                }
                                if *cur != b':' {
                                    stop!(Want::Colon);
                                }
                            }
                            cur = cur.add(1);
                            let c;
                            (cur, c) = self.token(cur);
                            if c == b'{' || c == b'[' {
                                core::hint::cold_path();
                                open_in!(Kind::Object);
                                if matches!(at, At::ObjKey) {
                                    continue 'member;
                                }
                                break 'object;
                            }
                            scalar!({
                                if matches!(*cur, b'{' | b'[') {
                                    open_in!(Kind::Object);
                                    break 'object;
                                }
                                if let Some(next) = self.scalar(cur, &mut slots) {
                                    cur = next;
                                    ctn_len += 1;
                                    next_key!();
                                    continue;
                                }
                            });
                            next_key!();
                        }
                    }
                    At::ArrVal | At::ArrSep => 'array: {
                        // After an item: as `next_key` for lists.
                        macro_rules! next_item {
                            () => {
                                separator!(b']', Kind::Array, At::ArrSep, 'array)
                            };
                        }
                        if matches!(at, At::ArrSep) {
                            next_item!();
                        }
                        'item: loop {
                            room!();
                            let c;
                            (cur, c) = self.token(cur);
                            if c == b'{' || c == b'[' {
                                core::hint::cold_path();
                                open_in!(Kind::Array);
                                if matches!(at, At::ArrVal) {
                                    continue;
                                }
                                break 'array;
                            }
                            if c == b']' && (ctn_len == 0 || self.trailing) {
                                core::hint::cold_path();
                                if RESUME && ctn_len > 0 && self.changes.is_wanted() {
                                    self.note_comma(cur);
                                }
                                close!(Kind::Array);
                                if !matches!(at, At::ArrSep) {
                                    break 'array;
                                }
                                next_item!();
                                continue;
                            }
                            // What follows a number in a list mostly is another one.
                            if CONVERT && matches!(c, b'-'..=b'9') {
                                loop {
                                    let Some(next) = self.number(cur, &mut slots) else {
                                        // None, or a comment.
                                        core::hint::cold_path();
                                        scalar!(continue 'item);
                                        next_item!();
                                        continue 'item;
                                    };
                                    cur = next;
                                    ctn_len += 1;
                                    if *cur != b',' {
                                        next_item!();
                                        continue 'item;
                                    }
                                    cur = cur.add(1);
                                    room!();
                                    let c;
                                    (cur, c) = self.token(cur);
                                    if !matches!(c, b'-'..=b'9') {
                                        continue 'item;
                                    }
                                }
                            }
                            if CONVERT {
                                // SAFETY: `c` is this byte, and with one of these the loop above goes on to the next item.
                                core::hint::assert_unchecked(!matches!(*cur, b'-'..=b'9'));
                            }
                            let quoted = c == b'"';
                            scalar!(continue);
                            // A long list of strings goes on with strings. Lists of two or three, as the tags of a record, would
                            // pay for the call and the step back out of it and gain nothing.
                            if ctn_len >= 4 && quoted && string_behind(cur).is_some() {
                                let filled = slots.next;
                                let all;
                                (cur, slots.next, all) = self.more_strings(cur, slots);
                                ctn_len += slots.next.offset_from(filled) as u64;
                                if !all {
                                    unread!(continue);
                                }
                            }
                            next_item!();
                        }
                    }
                }
            }
        }
    }
}

/// The values of [`read_lines`] that fill their lines, while a loop reads one after another.
struct OnLines<'l> {
    lines: &'l mut Vec<Line>,
    base: *mut u8,
    /// Where the value being read starts, and its place among the values.
    start: *mut u8,
    value: usize,
    /// How long a number or literal may be. `None`: nothing is taken that only its neighbours tell is data.
    bare: Option<usize>,
    /// No value is begun behind this.
    until: *mut u8,
    /// The last of `lines` is data only if the value behind it can be read.
    waits: bool,
}

impl OnLines<'_> {
    /// Puts the list or object that ended before `cur` on the list, if the next line begins with another:
    /// that one is then being read. `sure`: it is data wherever it stands.
    ///
    /// # Safety
    /// `cur` is a place in the text `base` starts, or its end.
    #[inline(always)]
    unsafe fn next_begins(&mut self, cur: *mut u8, sure: bool) -> bool {
        // SAFETY: the caller's contract; padding follows the text.
        unsafe {
            if *cur != b'\n'
                || !matches!(*cur.add(1), b'{' | b'[')
                || cur >= self.until
                || !sure && self.bare.is_none()
            {
                return false;
            }
            self.waits = !sure;
            let (start, end) = (
                self.start.offset_from(self.base),
                cur.offset_from(self.base),
            );
            self.lines.push((self.value, start as usize, end as usize));
            self.start = cur.add(1);
        }
        true
    }
}

/// Eight bytes at `p`, first byte lowest.
///
/// # Safety
/// `p + 7` is inside the padded buffer.
#[inline(always)]
unsafe fn load8(p: *const u8) -> u64 {
    // SAFETY: the caller's contract.
    unsafe { u64::from_le_bytes(p.cast::<[u8; 8]>().read_unaligned()) }
}

/// A number token at `start` converted as yyjson's `read_num` does: as a document holds it, with the
/// length of the token above the kind. [`NO_NUMBER`] for a malformed token (no digit, a leading zero
/// before a digit) or one no double comes near (`1e400`, `1e-400`); answers equal sonic-rs's and
/// core's correctly rounded parse (`fast_number_answers_as_the_general_parser`):
/// - an integer of at most 20 digits that fits: `Uint` when positive, `Int` when negative and
///   within i64; `-0` and larger magnitudes are floats;
/// - otherwise the digits are read once, keeping the first 19 significant ones (zeros after `0.`
///   are skipped first); zero is a signed zero; a significand up to 2^53 with exponent within
///   +-22 takes Clinger's exact multiply or divide, the rest go to the exact finish
///   (yyjson's 128-bit multiply, then Eisel-Lemire, then the long-mantissa path); exponents
///   saturate past 1000, as sonic-rs's do.
///
/// Why these parts: number code inlined into the loop that reads every value takes registers the
/// other values need (5 to 15% on each of them). So only integers of up to twelve digits are read
/// here, and each further part ends by calling the next one last. Then the common ones need no stack
/// frame, and a [`Val`] comes back in two registers.
///
/// # Safety
/// `start` points at a number token inside padded text: reads stop at the padding's zeros.
#[inline(always)]
unsafe fn fast_number(start: *mut u8) -> Val {
    // SAFETY: the caller's contract.
    unsafe { fast_number_to(start, |_| start).0 }
}

/// A number of at most seven digits in front of a point and seven behind it, or an integer of at most eleven, as
/// most are that people and programs write, and where it ends. A double holds each of them exactly.
pub(crate) enum ShortNumber {
    /// An integer other than `-0`.
    Whole {
        size: u64,
        negative: bool,
        end: *mut u8,
    },
    Fraction(f64, *mut u8),
}

impl ShortNumber {
    /// The number at `start`. `None`: another token, which [`fast_number_to`] reads from its start.
    ///
    /// Nothing here branches on the sign. Signs of coordinates and differences come at random, so a processor
    /// guesses half of them wrong, and one wrong guess costs as much as reading the number: lists of them took
    /// twice the cycles. Each digit does have its branch, as in yyjson: how many there are tells where the next
    /// value starts before they are put together.
    ///
    /// Longer numbers are turned away by a look that does not wait for the sign: past the fifth byte they have
    /// eight digits in a row whether one or three stand in front of the point, which no short one has. In those the sign has its branch:
    /// the place of every digit would wait for it, a wrong guess of their length be noticed later, and lists of
    /// long floats took a tenth to a quarter more cycles.
    ///
    /// # Safety
    /// As [`fast_number`].
    #[inline(always)]
    unsafe fn at(start: *mut u8) -> Option<Self> {
        // SAFETY: the caller's contract; thirteen bytes from a byte of the text on are inside the padded text, and each
        // digit read stands behind another or behind the point.
        unsafe {
            if eight_digits(start.add(5)) {
                return None;
            }
            let negative = *start == b'-';
            let int = start.add(usize::from(negative));
            let mut sig = digit_value(int);
            if sig > 9 {
                return None;
            }
            macro_rules! digits {
                ($end:lifetime $at:ident $($i:literal)*; $most:literal) => {
                    $(
                        let digit = digit_value($at.add($i));
                        if digit > 9 {
                            break $end $i;
                        }
                        sig = sig * 10 + digit;
                    )*
                    if digit_value($at.add($most)) > 9 {
                        break $end $most;
                    }
                };
            }
            let count = 'int: {
                digits!('int int 1 2 3 4 5 6 7 8 9 10; 11);
                return None;
            };
            let end = int.add(count);
            // A zero stands alone or in front of a point, and `-0` is a float.
            let zero_fits = count == 1 && (*end == b'.' || !negative);
            if *end | 0x20 == b'e' || (*int == b'0' && !zero_fits) {
                return None;
            }
            if *end != b'.' {
                return Some(Self::Whole {
                    size: sig,
                    negative,
                    end,
                });
            }
            if count > 7 {
                return None;
            }
            let fraction = end.add(1);
            let places = 'fraction: {
                digits!('fraction fraction 0 1 2 3 4 5 6; 7);
                return None;
            };
            let end = fraction.add(places);
            if places == 0 || *end | 0x20 == b'e' {
                return None;
            }
            #[expect(
                clippy::cast_precision_loss,
                reason = "fourteen digits at most, so exact"
            )]
            let size = sig as f64 / POW10[places];
            Some(Self::Fraction(signed(size, negative), end))
        }
    }

    #[inline(always)]
    #[expect(
        clippy::cast_precision_loss,
        reason = "eleven digits at most, so exact"
    )]
    fn double(self) -> (f64, *mut u8) {
        match self {
            Self::Whole {
                size,
                negative,
                end,
            } => (signed(size as f64, negative), end),
            Self::Fraction(double, end) => (double, end),
        }
    }
}

/// `size` with its sign, without a branch on it.
#[inline(always)]
fn signed(size: f64, negative: bool) -> f64 {
    f64::from_bits(size.to_bits() | u64::from(negative) << 63)
}

/// [`fast_number`], and where the token ends.
///
/// For an integer that is the place its digits led to. Taken from the length in the tag, the place of
/// the next value waits for the number to be put together, and a list of them for each in turn. So
/// where only the length tells it, `behind` says how to get there.
///
/// # Safety
/// As [`fast_number`].
#[inline(always)]
unsafe fn fast_number_to(start: *mut u8, behind: impl FnOnce(usize) -> *mut u8) -> (Val, *mut u8) {
    // SAFETY: the caller's contract.
    match unsafe { ShortNumber::at(start) } {
        Some(ShortNumber::Whole {
            size,
            negative,
            end,
        }) => {
            let number = if negative {
                Val::number(Kind::Int, size.wrapping_neg(), start, end)
            } else {
                Val::number(Kind::Uint, size, start, end)
            };
            (number, end)
        }
        Some(ShortNumber::Fraction(double, end)) => (Val::float(double, HELD, start, end), end),
        // SAFETY: the caller's contract.
        None => unsafe { long_number_to(start, behind) },
    }
}

/// [`fast_number_to`] of what is no [`ShortNumber`]. It reads any number.
///
/// # Safety
/// As [`fast_number`].
#[inline(always)]
unsafe fn long_number_to(start: *mut u8, behind: impl FnOnce(usize) -> *mut u8) -> (Val, *mut u8) {
    // SAFETY: the caller's contract.
    unsafe {
        let told = |number: Val| (number, behind((number.tag >> 8) as usize));
        let int = past_minus(start);
        let mut sig = digit_value(int);
        if sig > 9 {
            return (NO_NUMBER, start);
        }
        let end = 'end: {
            // yyjson's `read_num` shape: one unrolled step per digit, so its place needs no counter.
            macro_rules! int_digits {
                ($($i:literal)*) => {$(
                    let digit = digit_value(int.add($i));
                    if digit > 9 {
                        break 'end int.add($i);
                    }
                    sig = sig * 10 + digit;
                )*};
            }
            int_digits!(1 2 3 4 5 6 7);
            // Thirteen digits at least: the rest in one step, if a `u64` always holds them.
            if four_digits(int.add(9)) {
                if (*int.add(19)).is_ascii_digit() {
                    let number = long_integer(start, int);
                    // A loop found the end of so many digits, which tells
                    // it in time, and their count differs from one number to the next.
                    if number.tag >> 8 > 24 {
                        return (number, start.add((number.tag >> 8) as usize));
                    }
                    return told(number);
                }
                break 'end int.add(8 + more_digits(int.add(8), &mut sig));
            }
            int_digits!(8 9 10 11);
            int.add(12)
        };
        if *end == b'.' || *end | 0x20 == b'e' {
            return told(integer(start, sig, end));
        }
        (whole_number(start, sig, end), end)
    }
}

/// An input whose numbers are read where they stand.
#[cfg(feature = "select")]
#[derive(Clone, Copy)]
struct InPlace<'a> {
    input: &'a [u8],
    /// A byte that is no digit, with `PAD` bytes behind it: reads of several digits that start
    /// before it stay inside the input. 0 when there is none.
    stop: usize,
}

#[cfg(feature = "select")]
impl<'a> InPlace<'a> {
    fn of(input: &'a [u8]) -> Self {
        let last = input.len().saturating_sub(PAD);
        let stop = input[..last].iter().rposition(|b| !b.is_ascii_digit());
        Self {
            input,
            stop: stop.unwrap_or(0),
        }
    }

    /// Where the number at `at` ends.
    fn number_end(&self, at: usize) -> Option<usize> {
        if at >= self.stop {
            return None;
        }
        // SAFETY: as in `double`.
        let read = unsafe { fast_number(self.input.as_ptr().add(at).cast_mut()) };
        (read.tag != 0).then_some(at + (read.tag >> 8) as usize)
    }

    /// The number at `at`, and where it ends. `None`: it is no number, a double does not hold it,
    /// or the input ends too soon behind it.
    #[inline(always)]
    fn double(&self, at: usize) -> Option<(f64, usize)> {
        if at >= self.stop {
            return None;
        }
        // SAFETY: digit reads stop at `stop` at the latest, and `PAD` bytes are there behind it;
        // `fast_number` only reads through the pointer.
        let read = unsafe { fast_number(self.input.as_ptr().add(at).cast_mut()) };
        #[expect(
            clippy::cast_precision_loss,
            clippy::cast_possible_truncation,
            clippy::cast_sign_loss,
            reason = "a converted integer counts only when it converts back"
        )]
        let double = match kind_of(read.tag) {
            _ if read.tag == 0 => return None,
            Kind::Float => {
                Some(f64::from_bits(read.payload)).filter(|&f| crate::number::has_fraction(f))?
            }
            Kind::Uint => Some(read.payload)
                .filter(|&n| n < 1 << 63 && (n as f64) as u64 == n)
                .map(|n| n as f64)?,
            _ => Some(read.payload as i64)
                .filter(|&n| (n as f64) as i64 == n)
                .map(|n| n as f64)?,
        };
        Some((double, at + (read.tag >> 8) as usize))
    }
}

/// [`fast_number`] once its integer is read up to `end`: `sig`.
///
/// # Safety
/// As [`fast_number`].
#[inline(always)]
unsafe fn integer(start: *mut u8, sig: u64, end: *mut u8) -> Val {
    // SAFETY: the caller's contract.
    unsafe {
        if *end == b'.' || *end | 0x20 == b'e' {
            let int = past_minus(start);
            if *int == b'0' && end != int.add(1) {
                return NO_NUMBER;
            }
            if *end == b'.' {
                return decimal(start, sig, end.add(1));
            }
            return scaled(start, sig, 0, false, end);
        }
        whole_number(start, sig, end)
    }
}

/// [`integer`] with neither a fraction nor an exponent behind it.
///
/// # Safety
/// As [`fast_number`].
#[inline(always)]
unsafe fn whole_number(start: *mut u8, sig: u64, end: *mut u8) -> Val {
    // SAFETY: the caller's contract.
    unsafe {
        let negative = *start == b'-';
        let int = start.add(usize::from(negative));
        if *int == b'0' && end != int.add(1) {
            return NO_NUMBER;
        }
        if !negative {
            return Val::number(Kind::Uint, sig, start, end);
        }
        // `-0` and a magnitude past `i64` are floats, as sonic-rs answers them.
        if sig == 0 || sig > 1 << 63 {
            #[expect(clippy::cast_precision_loss, reason = "rounds to nearest")]
            let f = -(sig as f64);
            return Val::number(Kind::Float, f.to_bits(), start, end);
        }
        Val::number(Kind::Int, sig.wrapping_neg(), start, end)
    }
}

/// [`fast_number`] for an integer of twenty digits or more, which starts at `int`.
///
/// # Safety
/// As [`fast_number`].
#[inline(never)]
unsafe fn long_integer(start: *mut u8, int: *mut u8) -> Val {
    // SAFETY: the caller's contract.
    unsafe {
        let mut sig = 0;
        let mut read = more_digits(int, &mut sig);
        // Nineteen digits, as many as a `u64` always holds.
        while read < 19 && (*int.add(read)).is_ascii_digit() {
            sig = sig * 10 + u64::from(*int.add(read) - b'0');
            read += 1;
        }
        let c = *int.add(read);
        if !c.is_ascii_digit() {
            return integer(start, sig, int.add(read));
        }
        if *int == b'0' {
            return NO_NUMBER;
        }
        // yyjson `digi_intg_more`: exactly 20 digits may still fit a u64.
        let c20 = *int.add(20);
        if !c20.is_ascii_digit()
            && c20 != b'.'
            && c20 | 0x20 != b'e'
            && let Some(v) = sig
                .checked_mul(10)
                .and_then(|v| v.checked_add(u64::from(c - b'0')))
        {
            return integer(start, v, int.add(20));
        }
        // Longer: `sig` keeps the first 19 digits, the rest scale the exponent and only
        // whether one is nonzero matters (yyjson `sig_cut`); a fraction is all truncated.
        // Truncation is assumed, as sonic-rs does: the exact finish compares `sig` with
        // `sig + 1`, so a per-digit nonzero test buys nothing.
        let mut end = digit_run(int.add(19));
        let exp10 = end.offset_from(int.add(19)) as i32;
        if *end == b'.' {
            end = end.add(1);
            if !(*end).is_ascii_digit() {
                return NO_NUMBER;
            }
            end = digit_run(end);
        } else if *end | 0x20 != b'e' {
            let mut number = scaled(start, sig, exp10, true, end);
            let last = &*end.sub(16).cast::<[u8; 16]>();
            // Asked again behind the reader, the same verdict took all digits once more.
            if number.tag != 0
                && crate::number::ends_beside_doubles(last, end.offset_from(int) as usize)
            {
                number.tag |= u64::from(LOST);
            }
            return number;
        }
        scaled(start, sig, exp10, true, end)
    }
}

/// The part of [`fast_number`] behind the point, whose first digit stands at `fraction`; `sig` holds
/// the integer's digits, nineteen at most.
///
/// # Safety
/// As [`fast_number`], of a token with a point before `fraction`.
#[inline(never)]
unsafe fn decimal(start: *mut u8, mut sig: u64, fraction: *mut u8) -> Val {
    // SAFETY: the caller's contract.
    unsafe {
        let mut p = fraction;
        let float = |f: f64, held: u8, end: *mut u8| {
            let f = if *start == b'-' { -f } else { f };
            Val::float(f, held, start, end)
        };
        // Significant digits so far. Zeros before the first one are not.
        let int = past_minus(start);
        let mut read = fraction.offset_from(int) as usize - 1;
        if sig == 0 {
            read = 0;
            while *p == b'0' {
                p = p.add(1);
            }
        }
        let mut trunc = false;
        'digits: {
            if read <= 3 {
                let count = more_digits(p, &mut sig);
                p = p.add(count);
                read += count;
                if count < 16 {
                    break 'digits;
                }
            }
            while read < 19 && (*p).is_ascii_digit() {
                sig = sig * 10 + u64::from(*p - b'0');
                p = p.add(1);
                read += 1;
            }
            if (*p).is_ascii_digit() {
                // Over 19 significant digits: only whether any later digit is nonzero matters
                // (yyjson: `digi_trunc`).
                let exp10 = -(p.offset_from(fraction) as i32);
                loop {
                    // Eight bytes per load: the digit bytes before the first non-digit, any not '0'.
                    let (x, stops) = partial_json_repair_kernels::digit_prefix(load8(p));
                    let k = (stops.trailing_zeros() / 8) as usize;
                    let digits = if k == 8 {
                        u64::MAX
                    } else {
                        (1u64 << (8 * k)) - 1
                    };
                    trunc |= x & digits != 0;
                    p = p.add(k);
                    if k < 8 {
                        break;
                    }
                }
                return scaled(start, sig, exp10, trunc, p);
            }
        }
        // No digit at all behind the point (`1.`, `0.x`) is no number; `0.000` is zero.
        if p == fraction {
            return NO_NUMBER;
        }
        let places = p.offset_from(fraction) as usize;
        if *p | 0x20 != b'e'
            && let Some(double) = nearest_double(sig, places)
        {
            return float(double, 0, p);
        }
        scaled(start, sig, -(places as i32), trunc, p)
    }
}

/// The double nearest to `digits`, nineteen at most, with a point before the last `places` of them. `None`:
/// too close to call, or too small.
#[inline(always)]
pub(crate) fn nearest_double(digits: u64, places: usize) -> Option<f64> {
    // First, since it asks nothing of the digits. The sixteen or seventeen of a double some program computed lie
    // on both sides of 2^53, and shorter ones stand among them, so any branch on that guesses wrong for one
    // number in ten or more, as in `canada`. Division first saves lists of numbers that all have about twelve
    // digits a few percent, and costs such coordinates a seventh. To remember which kind a text holds took a
    // register from every reader, which cost more than either.
    #[cfg(target_arch = "aarch64")]
    if let Some(double) = partial_json_repair_kernels::nearest_double(digits, places) {
        return Some(double);
    }
    if digits <= 1 << 53 && places < POW10.len() {
        #[expect(clippy::cast_precision_loss, reason = "at most 2^53, so exact")]
        return Some(digits as f64 / POW10[places]);
    }
    // Zero has no first digit to start from.
    if digits == 0 || places >= 307 {
        return None;
    }
    sonic_number::parse_floating_normal_fast(-(places as i32), digits).map(f64::from_bits)
}

/// The powers of ten a double holds exactly.
pub(crate) const POW10: [f64; 23] = [
    1e0, 1e1, 1e2, 1e3, 1e4, 1e5, 1e6, 1e7, 1e8, 1e9, 1e10, 1e11, 1e12, 1e13, 1e14, 1e15, 1e16,
    1e17, 1e18, 1e19, 1e20, 1e21, 1e22,
];

/// The end of [`fast_number`] for a token with an exponent at `p`, or one whose digits no exact
/// division covers: the double nearest to `sig` times ten to `exp10`. `trunc`: further digits of it
/// were left out of `sig`.
///
/// # Safety
/// As [`fast_number`], with every digit before `p` read.
#[inline(never)]
unsafe fn scaled(start: *mut u8, sig: u64, mut exp10: i32, trunc: bool, mut p: *mut u8) -> Val {
    // SAFETY: the caller's contract.
    unsafe {
        let negative = *start == b'-';
        let digits = start.add(usize::from(negative));
        if *p | 0x20 == b'e' {
            p = p.add(1);
            let minus = *p == b'-';
            p = p.add(usize::from(minus || *p == b'+'));
            let at = p;
            let mut e: i32 = 0;
            // Saturates past 1000, as sonic-rs's `parse_exponent`: any larger exponent already
            // makes every 19-digit significand zero or infinite.
            while e < 1000 && (*p).is_ascii_digit() {
                e = e * 10 + i32::from(*p - b'0');
                p = p.add(1);
            }
            if p == at {
                return NO_NUMBER;
            }
            while (*p).is_ascii_digit() {
                p = p.add(1);
            }
            exp10 += if minus { -e } else { e };
        }
        if sig == 0 {
            let zero: f64 = if negative { -0.0 } else { 0.0 };
            return Val::float(zero, HELD, start, p);
        }
        // Here the digits are at hand, and a fraction needs no proof.
        let held = |f: f64| {
            if trunc || crate::number::has_fraction(f) {
                0
            } else if crate::number::Scaled::with_exponent(sig, exp10).holds() {
                HELD
            } else {
                LOST
            }
        };
        if !trunc && let Some(f) = crate::number::by_one_step(sig, exp10) {
            return Val::float(if negative { -f } else { f }, held(f), start, p);
        }
        let raw = core::slice::from_raw_parts(digits, p.offset_from(digits) as usize);
        // Digits too small for any double are declined like those too large: zero is another value.
        match sonic_number::float_from_parts(sig, exp10, negative, trunc, raw) {
            Some(f) if f != 0.0 => Val::float(f, held(f), start, p),
            // A branch, as in `past_minus`: a selected answer keeps the place of the next value
            // waiting for this conversion.
            _ => {
                core::hint::cold_path();
                NO_NUMBER
            }
        }
    }
}

/// The value a document holds for `number`, which [`fast_number`] read at `start` and whose double alone does not
/// prove that it holds it. The caller asks for it sooner or later, so it is settled while the digits are at hand.
/// [`NO_NUMBER`]: its text decides. `place`: where that stands in the document.
///
/// # Safety
/// As [`fast_number`].
#[inline(never)]
unsafe fn settled(start: *const u8, number: Val, place: u64) -> Val {
    // SAFETY: the caller's contract.
    let told = unsafe { all_told(start, number) };
    settled_as(told, number.tag >> 8, place)
}

/// All that `number`, which [`fast_number`] read at `start`, tells of it. [`NumberRead::UNKNOWN`]: its text
/// decides.
///
/// # Safety
/// As [`fast_number`].
#[inline(always)]
unsafe fn all_told(start: *const u8, number: Val) -> NumberRead {
    use crate::number::Scaled;
    // Ids are told here, with no stack frame: they are most of what comes.
    match number.tag as u8 {
        kind if kind == Kind::Uint as u8 => Scaled::whole(number.payload, false),
        kind if kind == Kind::Int as u8 => Scaled::whole(number.payload.wrapping_neg(), true),
        kind if kind == Kind::Float as u8 | LOST => {
            NumberRead::nearest(f64::from_bits(number.payload))
        }
        // SAFETY: the caller's contract.
        _ => unsafe { told_by_its_text(start, number) },
    }
}

/// The value a document holds for a number of `len` bytes at `place`, or [`NO_NUMBER`]: there is no room for that.
#[inline(always)]
fn settled_as(read: NumberRead, len: u64, place: u64) -> Val {
    let value = match read.as_double() {
        Some(double) => Val::converted(double, len, place),
        None => Val::kept(read, len, place),
    };
    value.unwrap_or(NO_NUMBER)
}

/// [`all_told`] of a number whose digits have to be read again, or of none.
///
/// # Safety
/// As [`fast_number`].
#[inline(never)]
unsafe fn told_by_its_text(start: *const u8, number: Val) -> NumberRead {
    use crate::number::Scaled;
    let len = number.tag >> 8;
    if number.tag == 0 || len > 0xff {
        return NumberRead::UNKNOWN;
    }
    // SAFETY: the caller's contract.
    let from = unsafe { core::slice::from_raw_parts(start, len as usize + PAD / 2) };
    let text = &from[..len as usize];
    match Scaled::read(from, len as usize) {
        Some(scaled) => scaled.reads(text),
        None => {
            let double = f64::from_bits(number.payload);
            // SAFETY: a number token holds only ASCII digits, signs, `.` and `e`.
            match unsafe { core::str::from_utf8_unchecked(text) } {
                text if crate::number::keeps(text, double) => NumberRead::double(double),
                _ => NumberRead::nearest(double),
            }
        }
    }
}

/// What [`fast_number`] answers for a token it declines.
const NO_NUMBER: Val = Val { tag: 0, payload: 0 };

impl Val {
    /// A converted number as [`fast_number`] answers it.
    #[inline(always)]
    fn number(kind: Kind, payload: u64, start: *mut u8, end: *mut u8) -> Self {
        Self {
            tag: ((end as usize - start as usize) as u64) << 8 | kind as u64,
            payload,
        }
    }

    /// [`Self::number`] of a double. `held`: [`HELD`], [`LOST`], or 0 where neither is known.
    #[inline(always)]
    fn float(double: f64, held: u8, start: *mut u8, end: *mut u8) -> Self {
        let mut float = Self::number(Kind::Float, double.to_bits(), start, end);
        float.tag |= u64::from(held);
        float
    }
}

/// The digit at `at`, or more than 9 where none stands.
///
/// # Safety
/// `at` is inside the padded text.
#[inline(always)]
unsafe fn digit_value(at: *const u8) -> u64 {
    // SAFETY: the caller's contract.
    u64::from(unsafe { *at }).wrapping_sub(u64::from(b'0'))
}

/// Whether digits stand at all four places from `at` (or `:` to `?`, which end a number). One look
/// further on would meet the next number of a dense array.
///
/// # Safety
/// `at + 3` is inside the padded text.
#[inline(always)]
unsafe fn four_digits(at: *const u8) -> bool {
    // SAFETY: the caller's contract.
    unsafe { load4(at) & 0xf0f0_f0f0 == 0x3030_3030 }
}

/// [`four_digits`] of eight.
///
/// # Safety
/// `at + 7` is inside the padded text.
#[inline(always)]
unsafe fn eight_digits(at: *const u8) -> bool {
    // SAFETY: the caller's contract.
    unsafe { load8(at) & 0xf0f0_f0f0_f0f0_f0f0 == 0x3030_3030_3030_3030 }
}

/// Up to sixteen digits at `at` in one step, put behind those of `sig`; how many.
///
/// # Safety
/// `at + 15` is inside the padded text, and all digits together are nineteen at most.
#[inline(always)]
unsafe fn more_digits(at: *const u8, sig: &mut u64) -> usize {
    use partial_json_repair_kernels::{TEN_TO, leading_digits};
    // SAFETY: the caller's contract.
    let (rest, count) = leading_digits(unsafe { &*at.cast::<[u8; 16]>() });
    *sig = *sig * TEN_TO[count] + rest;
    count
}

/// Behind the minus sign at `p`, or `p` itself.
///
/// The hint keeps it a branch. As an addition the place of every number hangs on a byte loaded from the place of
/// the one before it, so none can be read ahead: unsigned integers whose lengths vary take up to a quarter more
/// cycles to pass. Signed ones would take less, but most numbers have no sign. [`ShortNumber`] does without.
///
/// # Safety
/// `p` is inside the input.
#[inline(always)]
unsafe fn past_minus(p: *mut u8) -> *mut u8 {
    // SAFETY: the caller's contract, and the padding stands behind the last byte.
    unsafe {
        if *p == b'-' {
            core::hint::cold_path();
            return p.add(1);
        }
    }
    p
}

/// How long the number at `start` is, and where it ends. `None`: a part with no digit, or a zero before
/// a digit.
///
/// # Safety
/// As [`digit_run`].
#[inline(always)]
unsafe fn past_number(start: *mut u8) -> Option<(usize, *mut u8)> {
    // SAFETY: the caller's contract.
    unsafe {
        let int = past_minus(start);
        let mut p = short_digit_run(int);
        if p == int || (*int == b'0' && p > int.add(1)) {
            return None;
        }
        if *p == b'.' {
            let digits = p.add(1);
            p = digit_run_wide(digits);
            if p == digits {
                return None;
            }
        }
        if *p | 0x20 == b'e' {
            p = p.add(1 + usize::from(matches!(*p.add(1), b'+' | b'-')));
            let digits = p;
            p = digit_run(p);
            if p == digits {
                return None;
            }
        }
        Some((p.offset_from(start) as usize, p))
    }
}

/// [`digit_run`] where few digits are likely: the first ones by a branch each.
///
/// # Safety
/// As [`digit_run`].
#[inline(always)]
unsafe fn short_digit_run(p: *mut u8) -> *mut u8 {
    // SAFETY: the caller's contract.
    unsafe {
        macro_rules! digits {
            ($($i:literal)*) => {$(
                if !(*p.add($i)).is_ascii_digit() {
                    return p.add($i);
                }
            )*};
        }
        digits!(0 1 2 3 4);
        digit_run_wide(p.add(5))
    }
}

/// Past the ASCII digits at `p`, eight per load (SWAR): long integers and significands are where
/// a byte-at-a-time table read 1.3-3.4x the replaced route (`jiter-massive_ints_array`,
/// `long_significand_floats`, `bigints`, `doubles` in the full count at b1fc09af).
///
/// # Safety
/// `p` is inside the input; the padding's zeros stop the run within eight bytes of its end.
#[inline(always)]
unsafe fn digit_run(p: *mut u8) -> *mut u8 {
    // SAFETY: the caller's contract.
    unsafe {
        // Test the mask directly. Full words need no bit count.
        let (_, stops) = partial_json_repair_kernels::digit_prefix(load8(p));
        if stops == 0 {
            // Past eight digits in a row (long integers, significands): sixteen per compare.
            return digit_run_wide(p.add(8));
        }
        past_zeros(p, stops)
    }
}

/// [`digit_run`] past its first eight digits: sixteen bytes per compare, as sonic-rs scans long
/// numbers (`jiter-massive_ints_array` read 3.08/B on eight per load against sonic-rs 2.41/B).
///
/// # Safety
/// As [`digit_run`]; a load reaches 15 bytes past an input byte, inside the padding.
#[inline(always)]
unsafe fn digit_run_wide(mut p: *mut u8) -> *mut u8 {
    use sonic_simd::{BitMask as _, Mask as _, Simd as _, u8x16};
    // SAFETY: the caller's contract; the padding's zeros are not digits.
    unsafe {
        loop {
            let v = u8x16::loadu(p);
            let other = (v.gt(&u8x16::splat(b'9')) | v.le(&u8x16::splat(b'0' - 1))).bitmask();
            if !other.all_zero() {
                return behind(p, other.first_offset());
            }
            p = p.add(16);
        }
    }
}

/// Four bytes at `p`, first byte lowest.
///
/// # Safety
/// `p + 3` is inside the padded buffer.
#[inline(always)]
unsafe fn load4(p: *const u8) -> u32 {
    // SAFETY: the caller's contract.
    unsafe { u32::from_le_bytes(p.cast::<[u8; 4]>().read_unaligned()) }
}

/// Moves the `n` bytes at `src` down to `dst`: the places past both. Eight, four, two and one at a
/// time, each behind its own bit of `n`, so the branch that moves a piece also tells the processor
/// where the text goes on, and it reads ahead ([`foreseen`]). Adding `n` made each run wait for the
/// count of the run before: a text with an escape every 16 bytes took 2.5 times the cycles.
///
/// # Safety
/// `n < 16`, `dst <= src` in one allocation, and what lies before `src` is spent.
#[inline(always)]
unsafe fn move_run(mut src: *mut u8, mut dst: *mut u8, n: usize) -> (*mut u8, *mut u8) {
    // SAFETY: the pieces add up to `n`; one is loaded whole before its store, which ends at or
    // before the next one's bytes.
    unsafe {
        macro_rules! piece {
            ($word:ty) => {{
                const SIZE: usize = size_of::<$word>();
                if n & SIZE != 0 {
                    let bytes = src.cast::<$word>().read_unaligned();
                    dst.cast::<$word>().write_unaligned(bytes);
                    src = src.add(SIZE);
                    dst = dst.add(SIZE);
                }
            }};
        }
        piece!(u64);
        piece!(u32);
        piece!(u16);
        piece!(u8);
        (src, dst)
    }
}

/// Past the zero bytes that `word`, not itself zero, begins with, for a `word` read at `p`. Halved
/// by branches and not counted, so that the processor foresees the place ([`foreseen`]).
///
/// # Safety
/// The eight bytes at `p` are inside the padded buffer.
#[inline(always)]
unsafe fn past_zeros(p: *mut u8, word: u64) -> *mut u8 {
    macro_rules! from {
        ($at:literal) => {
            // SAFETY: the caller's contract.
            foreseen(unsafe { p.add($at) })
        };
        ($at:literal, $mask:literal: $far:tt, $near:tt) => {
            if word & ($mask << ($at * 8)) == 0 {
                from! $far
            } else {
                from! $near
            }
        };
    }
    from!(0, 0xFFFF_FFFF:
        (4, 0xFFFF: (6, 0xFF: (7), (6)), (4, 0xFF: (5), (4))),
        (0, 0xFFFF: (2, 0xFF: (3), (2)), (0, 0xFF: (1), (0))))
}

/// Behind the bytes at `p` whose `BITS` bits in `mask` are clear, sixteen at most. By branches, as in [`past_zeros`].
///
/// # Safety
/// The sixteen bytes at `p` are inside the padded buffer.
#[inline(always)]
unsafe fn past_clear<const BITS: u32>(p: *mut u8, mask: u64) -> *mut u8 {
    /// The bits of `count` bytes from `at` on. Of one byte the first alone: all of them are the same.
    const fn of_bytes(at: u32, count: u32, bits: u32) -> u64 {
        let held = if count == 1 { 1 } else { count * bits };
        (u64::MAX >> (64 - held)) << (at * bits)
    }
    macro_rules! from {
        // Asked last, since most strings are shorter.
        ($at:literal, all: $far:tt, $near:tt) => {
            if mask == 0 {
                from! $far
            } else {
                from! $near
            }
        };
        ($at:literal) => {
            // SAFETY: the caller's contract.
            foreseen(unsafe { p.add($at) })
        };
        ($at:literal, $count:literal: $far:tt, $near:tt) => {
            if mask & of_bytes($at, $count, BITS) == 0 {
                from! $far
            } else {
                from! $near
            }
        };
    }
    from!(0, 8:
        (8, all:
            (16),
            (8, 4:
                (12, 2: (14, 1: (15), (14)), (12, 1: (13), (12))),
                (8, 2: (10, 1: (11), (10)), (8, 1: (9), (8))))),
        (0, 4:
            (4, 2: (6, 1: (7), (6)), (4, 1: (5), (4))),
            (0, 2: (2, 1: (3), (2)), (0, 1: (1), (0)))))
}

/// `n` bytes behind `p`, reached by a branch for each bit of `n`, so that the processor foresees the
/// place ([`foreseen`]).
///
/// # Safety
/// `n` is below 16, and `p + n` is inside the padded buffer.
#[inline(always)]
unsafe fn behind(mut p: *mut u8, n: usize) -> *mut u8 {
    // SAFETY: the caller's contract.
    unsafe {
        // Written out: as a loop the compiler keeps it one.
        macro_rules! step {
            ($bit:literal) => {
                if n & $bit != 0 {
                    p = foreseen(p.add($bit));
                }
            };
        }
        step!(8);
        step!(4);
        step!(2);
        step!(1);
        p
    }
}

/// `p` as it is, kept apart by the compiler from the places other branches lead to. Merged into one
/// computed address, it would have to be known before the next byte is read. As the outcome of a
/// branch the processor guesses it and reads ahead.
#[inline(always)]
#[cfg_attr(
    not(all(any(target_arch = "aarch64", target_arch = "x86_64"), not(miri))),
    expect(
        clippy::missing_const_for_fn,
        reason = "only these builds have no assembly in it"
    )
)]
fn foreseen(p: *mut u8) -> *mut u8 {
    #[cfg(all(any(target_arch = "aarch64", target_arch = "x86_64"), not(miri)))]
    {
        let mut p = p;
        // SAFETY: no instruction at all; the register keeps its value.
        #[expect(
            clippy::pointers_in_nomem_asm_block,
            reason = "nothing is read through it"
        )]
        unsafe {
            core::arch::asm!("/* {0} */", inout(reg) p, options(pure, nomem, nostack, preserves_flags));
        }
        p
    }
    #[cfg(not(all(any(target_arch = "aarch64", target_arch = "x86_64"), not(miri))))]
    p
}

#[test]
fn escaped_runs_preserve_the_next_escape_and_the_rest_of_the_object() {
    let parser = crate::AzaJsonParser::default();
    for gap in 1..=16 {
        for len in 0..32 {
            let run = &"abcdefghijklmnopqrstuvwxyz012345"[..len];
            let text = alloc::format!(r#"{{"a":"{}{run}\t{run}","b":1}}"#, "\\n".repeat(gap));
            let got = parser.parse(text.as_str()).unwrap();
            assert_eq!(crate::to_string(&got.value.root()).unwrap(), text);
        }
    }
}

/// The quote of the string behind the comma at `comma`, with a space between them or none.
///
/// # Safety
/// `comma` stands inside the padded buffer.
#[inline(always)]
unsafe fn string_behind(comma: *mut u8) -> Option<*mut u8> {
    // SAFETY: the caller's contract; the padding's zeros are neither of the first two.
    unsafe {
        if *comma != b',' {
            return None;
        }
        let mut quote = comma.add(1);
        if *quote == b' ' {
            // Or the place of every string would wait for this byte to be read.
            quote = foreseen(quote.add(1));
        }
        (*quote == b'"').then_some(quote)
    }
}

/// Marks those of the eight bytes at `p` that end a run of plain string bytes, as [`first_plain`] has them, each at its
/// highest bit. Right up to the first mark: a byte behind it may be marked wrongly.
///
/// # Safety
/// The eight bytes at `p` are inside the padded buffer.
#[inline(always)]
unsafe fn ends_in_word<const CONTROLS: bool>(p: *const u8) -> u64 {
    const EACH: u64 = 0x0101_0101_0101_0101;
    // SAFETY: the caller's contract.
    let text = unsafe { load8(p) };
    // Less than what is taken away leaves the highest bit set, and only then a byte borrows from the next.
    let quotes = if CONTROLS {
        // With this bit turned a quote is right above the control bytes.
        (text ^ (2 * EACH)).wrapping_sub(0x21 * EACH)
    } else {
        (text ^ (u64::from(b'"') * EACH)).wrapping_sub(EACH)
    };
    let backslashes = (text ^ (u64::from(b'\\') * EACH)).wrapping_sub(EACH);
    // A byte beyond ASCII keeps its highest bit in one of the two at least: 0xDC alone loses it beside a backslash.
    (quotes | backslashes) & (0x80 * EACH)
}

/// [`first_plain`] for strings whose lengths follow no order a processor could learn, as the items of a list.
///
/// There every string costs a wrong guess, and what it costs is how late it is found. From a word in an ordinary
/// register the answer comes sooner than from a vector, and asked place by place only the last
/// question is guessed wrong, where the halves of [`past_clear`] miss about two. Lists of random words take half to
/// two thirds of the cycles so. Keys and the values of records repeat, and are foreseen there: on x86 this costs them
/// up to a tenth. On Arm it costs a typed read none of them, and saves it up to a twentieth.
///
/// # Safety
/// As [`first_plain`].
#[inline(always)]
unsafe fn first_plain_unlearnt<const CONTROLS: bool>(p: *mut u8) -> *mut u8 {
    macro_rules! first_of {
        ($ends:ident, $from:literal: $($at:literal)*) => {$(
            if $ends & (0x80 << (8 * $at)) != 0 {
                return foreseen(p.add($from + $at));
            }
        )*};
    }
    // SAFETY: the caller's contract.
    unsafe {
        let near = ends_in_word::<CONTROLS>(p);
        first_of!(near, 0: 0 1 2 3 4 5 6 7);
        let far = ends_in_word::<CONTROLS>(p.add(8));
        first_of!(far, 8: 0 1 2 3 4 5 6 7);
        foreseen(p.add(16))
    }
}

/// Past the plain string bytes among the sixteen at `p`: the first that is a quote, a backslash or beyond ASCII,
/// else `p + 16`. `CONTROLS`: a control byte is none of them either, for who writes the string or reads it strictly.
///
/// All sixteen are looked at together, and the place is then told by branches ([`past_clear`]). Byte by byte took a
/// quarter of the read of indented records. Reached by counting in the mask instead, the next token waits for it: that
/// took 1.7 times the cycles.
///
/// # Safety
/// The sixteen bytes at `p` are inside the padded buffer.
#[inline(always)]
unsafe fn first_plain<const CONTROLS: bool>(p: *mut u8) -> *mut u8 {
    // With this bit turned a quote is right above the control bytes, and nothing else comes to be there. As signed
    // numbers the bytes beyond ASCII are below them all, so that one compare finds the three.
    const TURN: i8 = 2;
    const BELOW: i8 = (b'"' ^ 2) as i8 + 1;
    #[cfg(all(target_arch = "aarch64", target_feature = "neon", not(miri)))]
    // SAFETY: NEON is enabled for this build, and the caller's contract.
    unsafe {
        use core::arch::aarch64::{
            vceqq_u8, vcltq_s8, vcltzq_s8, vdupq_n_s8, vdupq_n_u8, veorq_u8, vget_lane_u64,
            vld1q_u8, vorrq_u8, vreinterpret_u64_u8, vreinterpretq_s8_u8, vreinterpretq_u16_u8,
            vshrn_n_u16,
        };
        let text = vld1q_u8(p);
        let backslashes = vceqq_u8(text, vdupq_n_u8(b'\\'));
        let others = if CONTROLS {
            let turned = vreinterpretq_s8_u8(veorq_u8(text, vdupq_n_u8(TURN as u8)));
            vcltq_s8(turned, vdupq_n_s8(BELOW))
        } else {
            let quotes = vceqq_u8(text, vdupq_n_u8(b'"'));
            vorrq_u8(quotes, vcltzq_s8(vreinterpretq_s8_u8(text)))
        };
        let stops = vorrq_u8(backslashes, others);
        let stops = vshrn_n_u16::<4>(vreinterpretq_u16_u8(stops));
        past_clear::<4>(p, vget_lane_u64::<0>(vreinterpret_u64_u8(stops)))
    }
    #[cfg(all(target_arch = "x86_64", target_feature = "sse2"))]
    // SAFETY: SSE2 is enabled for this build, and the caller's contract.
    unsafe {
        use core::arch::x86_64::{
            _mm_cmpeq_epi8, _mm_cmplt_epi8, _mm_loadu_si128, _mm_movemask_epi8, _mm_or_si128,
            _mm_set1_epi8, _mm_xor_si128,
        };
        let text = _mm_loadu_si128(p.cast());
        let backslashes = _mm_cmpeq_epi8(text, _mm_set1_epi8(b'\\' as i8));
        let others = if CONTROLS {
            let turned = _mm_xor_si128(text, _mm_set1_epi8(TURN));
            _mm_cmplt_epi8(turned, _mm_set1_epi8(BELOW))
        } else {
            // A byte beyond ASCII has the bit the mask is made of.
            _mm_or_si128(_mm_cmpeq_epi8(text, _mm_set1_epi8(b'"' as i8)), text)
        };
        let stops = _mm_movemask_epi8(_mm_or_si128(backslashes, others));
        past_clear::<1>(p, u64::from(stops.cast_unsigned()))
    }
    #[cfg(not(any(
        all(target_arch = "aarch64", target_feature = "neon", not(miri)),
        all(target_arch = "x86_64", target_feature = "sse2")
    )))]
    // SAFETY: the caller's contract.
    unsafe {
        for k in 0..16 {
            let byte = *p.add(k);
            let signed = byte.cast_signed();
            let other = if CONTROLS {
                signed ^ TURN < BELOW
            } else {
                byte == b'"' || signed < 0
            };
            if byte == b'\\' || other {
                return p.add(k);
            }
        }
        p.add(16)
    }
}

/// Writes `cp` as UTF-8 at `out` (a lone surrogate as WTF-8); returns the bytes written.
///
/// # Safety
/// `out` has four writable bytes.
unsafe fn wtf8(cp: u32, out: *mut u8) -> usize {
    // The bytes as one little-endian word, stored whole: the four bytes at `out` lie inside the
    // consumed escape (at least six bytes, read before this write), so the store spills only
    // over bytes already read, and the next write starts `n` bytes on.
    let (word, n) = if cp < 0x80 {
        (cp, 1)
    } else if cp < 0x800 {
        (0x80C0 | (cp >> 6) | ((cp & 0x3F) << 8), 2)
    } else if cp < 0x10000 {
        (
            0x0080_80E0 | (cp >> 12) | (((cp >> 6) & 0x3F) << 8) | ((cp & 0x3F) << 16),
            3,
        )
    } else {
        (
            0x8080_80F0
                | (cp >> 18)
                | (((cp >> 12) & 0x3F) << 8)
                | (((cp >> 6) & 0x3F) << 16)
                | ((cp & 0x3F) << 24),
            4,
        )
    };
    // SAFETY: the caller's contract, and the spill argument above.
    unsafe { out.cast::<[u8; 4]>().write_unaligned(word.to_le_bytes()) };
    n
}

#[cfg(test)]
mod tests {
    use super::{Doc, Kind, parse};
    use alloc::string::String;

    /// A key an object repeats is found at any distance, among few and many others, and keys that are
    /// alike in length, start and end are not taken for one.
    #[test]
    fn a_repeated_key_is_found_among_keys_alike() {
        use alloc::{format, vec::Vec};
        for stem in ["", "k", "seven", "profile_", "profile_background_image_url"] {
            for count in [2, 3, 8, 9, 40, 64, 65, 200] {
                let mut keys: Vec<String> = (0..count)
                    .map(|nth| format!("{stem}{nth:04}{stem}"))
                    .collect();
                let repeats = |keys: &[String]| {
                    let members: Vec<_> = keys.iter().map(|key| format!("\"{key}\":[1]")).collect();
                    let text = format!("[{{{}}}]", members.join(","));
                    parse(text.as_bytes(), 254).expect("clean").repeats_key()
                };
                assert!(!repeats(&keys), "{stem} {count}");
                for (from, to) in [(0, count - 1), (count / 2, count - 1), (0, 1)] {
                    let own = core::mem::take(&mut keys[to]);
                    keys[to] = keys[from].clone();
                    assert_eq!(repeats(&keys), from != to, "{stem} {count} {from} {to}");
                    keys[to] = own;
                }
            }
        }
    }

    /// Writes the document back as compact JSON, so a test compares it with serde_json's.
    fn write(doc: &Doc, at: usize, out: &mut String) {
        match doc.kind(at) {
            Kind::Null => out.push_str("null"),
            Kind::False => out.push_str("false"),
            Kind::True => out.push_str("true"),
            Kind::Number => {
                out.push_str(partial_json_repair_kernels::utf8_checked(doc.bytes(at)).unwrap())
            }
            Kind::Uint | Kind::Int | Kind::Float | Kind::NonJson | Kind::Double | Kind::Kept => {
                unreachable!("clean input, numbers kept as text")
            }
            Kind::Str => {
                let s = partial_json_repair_kernels::utf8_checked(doc.bytes(at)).unwrap();
                out.push_str(&serde_json::to_string(s).unwrap());
            }
            Kind::Array | Kind::Object => {
                let object = doc.kind(at) == Kind::Object;
                out.push(if object { '{' } else { '[' });
                let mut child = at + 1;
                for k in 0..doc.len(at) {
                    if k > 0 {
                        out.push(',');
                    }
                    if object {
                        write(doc, child, out);
                        out.push(':');
                        child += 1;
                    }
                    write(doc, child, out);
                    child = doc.next(child);
                }
                out.push(if object { '}' } else { ']' });
            }
        }
    }

    #[test]
    fn writes_back_what_serde_json_reads() {
        let long =
            "x".repeat(40) + "é" + &"y".repeat(33) + "日本語のテキスト" + "\\n" + &"z".repeat(20);
        let long_doc = alloc::format!("[\"{long}\",{{\"{long}\":-0.5e+3}}]");
        for text in [
            r#"{"a":[1,-2.5e3,true,false,null],"b":{"c":"x\"y\\zé😀"},"d":[],"e":{}}"#,
            " [ 1 , [ [ ] , { } ] , \"t\\n\" ] ",
            r#"[{"k":[{"k":[{"k":"deep"}]}]},"A"]"#,
            "\"root string\"",
            "123",
            " true ",
            "{\"emoji\":\"😀 non-ascii é ü 日本\"}",
            "[\"\\u00e9\\ud83d\\ude00\\u0041\"]",
            "[\"é😀日é😀日\"]",
            long_doc.as_str(),
        ] {
            let doc = parse(text.as_bytes(), usize::MAX).expect(text);
            let mut out = String::new();
            write(&doc, Doc::ROOT, &mut out);
            let want: serde_json::Value = serde_json::from_str(text).unwrap();
            let got: serde_json::Value = serde_json::from_str(&out).expect(&out);
            assert_eq!(got, want, "{text} wrote {out}");
            assert_eq!(doc.next(Doc::ROOT), doc.values());
        }
    }

    #[test]
    fn reads_line_roots_into_one_document() {
        let mut roots = alloc::vec::Vec::new();
        let mut read = |input: &str, behind| {
            roots.clear();
            let input = input.as_bytes();
            let (_, used) = super::read_lines::<false>(
                input,
                super::Lines {
                    first: true,
                    behind,
                    apart: false,
                    bare: Some(usize::MAX),
                    max_depth: usize::MAX,
                    budget: 1 << 16,
                },
                &mut roots,
                None,
                None,
            );
            (roots.len(), used)
        };
        use super::Behind::{Nothing, Unknown, Value};
        for behind in [Nothing, Value, Unknown] {
            assert_eq!(
                read("{\"i\":1}\n  [2, 3]\n{\"a\":1} {\"b\":2}\n", behind),
                (4, 32)
            );
            // What follows on the line may belong to it.
            assert_eq!(read("{\"i\":1}\n{\"a\":1} 2\n", behind), (1, 7));
            // A word behind it makes it a part of a sentence.
            assert_eq!(read("{\"i\":1}\n[1]\nwords\n", behind), (1, 7));
            assert_eq!(read("{\"i\":1}\n7\nwords\n", behind), (1, 7));
        }
        // What stands behind the text says whether a value with nothing to show for itself is data.
        for alone in ["{}\n", "[]\n", "[1]\n", "7\n", "\"s\"\n", "null\n"] {
            assert_eq!(read(alone, Unknown), (0, 0), "{alone}");
            assert_eq!(read(alone, Value).0, 1, "{alone}");
            assert_eq!(read(alone, Nothing).0, 1, "{alone}");
        }
    }

    /// Compare runs across both halves of a block pair against serde_json. The escapes
    /// vary the distance between the read and write positions.
    #[test]
    fn escaped_runs_decode_as_serde_json_does() {
        use alloc::{format, string::String};
        for run in 0..=40 {
            for (esc, tail) in [(r"\n", "é"), (r#"\""#, "z"), (r"é", "\\t"), (r"\\", "")] {
                let plain: String = (0..run)
                    .map(|k| char::from(b'a' + (k % 26) as u8))
                    .collect();
                let text = format!(r#"["{esc}{plain}{esc}{plain}x{tail}{esc}"]"#);
                let want: alloc::vec::Vec<String> = serde_json::from_str(&text).unwrap();
                let doc = parse(text.as_bytes(), usize::MAX).unwrap();
                assert_eq!(doc.text(Doc::ROOT + 1), Some(want[0].as_str()), "{text}");
            }
        }
    }

    /// The tagging read (`NOESC`) writes exactly what the untagged read writes, minified and pretty,
    /// on every string shape: plain, raw control bytes (must still be escaped), escapes, quotes,
    /// runs past the first sixteen bytes, non-ASCII. And it does tag: a plain key and value carry
    /// the flag, so the plain copy really runs.
    #[test]
    fn tagged_strings_write_as_untagged_ones_do() {
        use alloc::string::String;
        let long = "x".repeat(40);
        let inputs = [
            alloc::format!(
                r#"{{"k":"v","c":"a{c}b","e":"a\nb","q":"a\"b","l":"{long}","u":"é{long}"}}"#,
                c = '\u{1}'
            ),
            alloc::format!(r#"["{long}\t","","plain","{c}"]"#, c = '\u{1f}'),
        ];
        for input in &inputs {
            for pretty in [None, Some(0)] {
                let write = |noesc: bool| {
                    let doc = super::parse_known(
                        input.as_bytes(),
                        usize::MAX,
                        true,
                        true,
                        false,
                        noesc,
                        &mut None,
                    )
                    .unwrap();
                    let mut out = String::new();
                    doc.write(&mut out, pretty, Doc::ROOT, |_, _| {
                        unreachable!("no lone surrogate")
                    });
                    out
                };
                assert_eq!(write(true), write(false), "{input} {pretty:?}");
            }
        }
        let doc = super::parse_known(
            br#"{"k":"v"}"#,
            usize::MAX,
            true,
            true,
            false,
            true,
            &mut None,
        )
        .unwrap();
        assert!(
            (1..3).all(|at| doc.vals[at].tag as u8 & super::NOESC != 0),
            "plain key and value tagged"
        );
    }

    /// Every length a string may have, with a byte the writer must escape at every place, or none:
    /// each flag's scan writes what `serde_json` writes, whatever room the text before it left.
    #[test]
    fn strings_of_every_length_write_with_their_escapes() {
        use alloc::string::String;
        let run = "abcdefghijklmnopqrstuvwxyz".repeat(6);
        for len in 0..run.len() {
            for (at, mark) in (0..len)
                .step_by(1 + len / 40)
                .flat_map(|at| {
                    ["\u{1}", "\u{1f}", "\"", "\\", "é", "\u{7f}"].map(|mark| (at, mark))
                })
                .chain([(0, "")])
            {
                let text = alloc::format!("{}{mark}{}", &run[..at], &run[at..len]);
                let want = serde_json::to_string(&[&text, "", "", &text]).unwrap();
                // Raw, as a lenient read takes it, where JSON would escape a control byte.
                let raw = match mark {
                    "\u{1}" | "\u{1f}" => alloc::format!("[\"{text}\",\"\",\"\",\"{text}\"]"),
                    _ => want.clone(),
                };
                for (input, noesc) in [(&want, false), (&want, true), (&raw, false), (&raw, true)] {
                    let doc = super::parse_known(
                        input.as_bytes(),
                        usize::MAX,
                        true,
                        true,
                        false,
                        noesc,
                        &mut None,
                    )
                    .unwrap();
                    let mut out = String::new();
                    doc.write(&mut out, None, Doc::ROOT, |_, _| {
                        unreachable!("no lone surrogate")
                    });
                    assert_eq!(out, want, "{input}");
                }
            }
        }
        // Empty strings recovery read carry no flag, and must not use up the room behind a token.
        let many = alloc::format!("[{}'']", "'',".repeat(399));
        let got = crate::AzaJsonParser::default()
            .parse(many.as_str())
            .unwrap();
        let written = crate::to_string(&got.value.root()).unwrap();
        assert_eq!(written, alloc::format!("[{}\"\"]", "\"\",".repeat(399)));
    }

    #[test]
    fn declines_what_it_cannot_place() {
        // Invalid UTF-8 in a string reads as `?` per malformed byte, overwritten in place.
        let bad = parse(b"[\"a\xff\"]", usize::MAX);
        assert_eq!(
            bad.unwrap().text(Doc::ROOT + 1),
            Some(alloc::format!("a{m}", m = partial_json_repair_kernels::MALFORMED_CHAR).as_str())
        );
        // Several rewritten strings (a key, an escaped value) leave every other value in place.
        let many = parse(b"{\"k\xff\":\"\\nv\xfe\",\"ok\":\"\xc3\xa9\"}", usize::MAX).unwrap();
        let texts: alloc::vec::Vec<_> = (1..5).map(|at| many.text(at)).collect();
        assert_eq!(
            texts,
            [
                Some(
                    alloc::format!("k{m}", m = partial_json_repair_kernels::MALFORMED_CHAR)
                        .as_str()
                ),
                Some(
                    alloc::format!("\nv{m}", m = partial_json_repair_kernels::MALFORMED_CHAR)
                        .as_str()
                ),
                Some("ok"),
                Some("é")
            ]
        );
        // A lone-surrogate escape beside a malformed byte: the surrogate stays the code point the
        // input spelled (as on clean input), only the malformed byte is overwritten; no decline.
        let lone = parse(b"[\"\\ud800\xff\"]", usize::MAX).unwrap();
        assert!(lone.lone_surrogate(Doc::ROOT + 1));
        assert_eq!(
            lone.bytes(Doc::ROOT + 1),
            [
                0xED,
                0xA0,
                0x80,
                partial_json_repair_kernels::MALFORMED_BYTE
            ]
        );
        for (bad, why) in [
            (&b"[\"a\\n\xc3\"]"[..], "invalid UTF-8 after an escape"),
            (b"[\"\xed\xa0\x80\"]", "a surrogate encoded as UTF-8"),
            (b"[\"\xc0\x80\"]", "an overlong form"),
        ] {
            let read = parse(bad, usize::MAX);
            assert!(
                read.is_some_and(|doc| doc
                    .text(Doc::ROOT + 1)
                    .unwrap()
                    .contains(partial_json_repair_kernels::MALFORMED_CHAR)),
                "{why}"
            );
        }
        assert!(parse(b"[[1]]", 1).is_none(), "nested past max_depth");
        assert!(parse(b"[[1]]", 2).is_some(), "nested at max_depth");
        for text in [
            "[-]",
            "[1.]",
            "[1e]",
            "[01]",
            "",
            "[1,",
            "{\"a\" 1}",
            "[1]x",
            "\"open",
            "{1:2}",
            "[tru]",
            "[\"cut\\",
        ] {
            assert!(parse(text.as_bytes(), usize::MAX).is_none(), "{text}");
        }
    }
}

/// JSON whitespace.
#[inline(always)]
fn is_ws(c: u8) -> bool {
    matches!(c, b' ' | b'\n' | b'\r' | b'\t')
}

/// A comma before a closer is read by the yy route under defaults (one pass, counted by
/// `CLEAN_READS`) with the recovering route's value and outcome; a strict parser and a reporting
/// one still go to the recovering route, which refuses or reports it.
#[cfg(test)]
#[test]
fn trailing_comma_reads_on_the_yy_route_as_recovery_answers() {
    use crate::parse::{CLEAN_READS, YY_OFF};
    for text in ["[1,2,]", r#"{"a":[1,],"b":{"c":2,},}"#, "[[],{},]"] {
        let before = CLEAN_READS.with(core::cell::Cell::get);
        let ours = crate::AzaJsonParser::default()
            .parse(text)
            .expect("recovered");
        assert_eq!(
            CLEAN_READS.with(core::cell::Cell::get),
            before + 1,
            "{text}: yy route"
        );
        YY_OFF.with(|off| off.set(true));
        let theirs = crate::AzaJsonParser::default()
            .parse(text)
            .expect("recovered");
        YY_OFF.with(|off| off.set(false));
        assert_eq!(
            crate::to_string(&ours.value.root()).unwrap(),
            crate::to_string(&theirs.value.root()).unwrap(),
            "{text}"
        );
        assert_eq!(ours.completion, theirs.completion, "{text}");
        let before = CLEAN_READS.with(core::cell::Cell::get);
        let _ = crate::AzaJsonParser::strict().parse(text);
        assert_eq!(
            CLEAN_READS.with(core::cell::Cell::get),
            before,
            "{text}: strict declines"
        );
        let reporting = crate::AzaJsonParser {
            diagnostics: crate::AzaJsonDiagnosticsMode::On,
            ..crate::AzaJsonParser::default()
        };
        let report = reporting.parse(text).expect("recovered");
        assert_eq!(
            CLEAN_READS.with(core::cell::Cell::get),
            before,
            "{text}: reports decline"
        );
        assert!(
            report.diagnostics.is_some(),
            "{text}: the repair is reported"
        );
    }
}

#[test]
fn yy_writer_answers_as_the_general_writer() {
    use crate::parse::{CLEAN_READS, YY_OFF};
    use alloc::{borrow::ToOwned, format};
    let long = "\u{5b8b}\u{592a}\u{7956}".repeat(40);
    let inputs = [
        r#"{"a":[1,-2.5e3,true,false,null],"b":{},"c":[],"d":{"e":[[],{}]}}"#.to_owned(),
        r#"["q\"b\\s\/n\nt\tué😀", "\ud800", "x"]"#.to_owned(),
        format!(r#"{{"k{long}":"{long}","n":18446744073709551616}}"#),
        "[\"raw\u{1}ctl\"]".to_owned(),
        // Raw controls the writer must escape: past the first sixteen bytes, in a block before
        // the one holding the quote, and with the quote at the first lane of its block.
        format!("[\"{}\u{1f}{}\"]", "a".repeat(20), "b".repeat(20)),
        format!("[\"{}\n{}\"]", "a".repeat(3), "c".repeat(28)),
        format!("[\"{}\t{}\"]", "a".repeat(16), "d".repeat(15)),
        "  [ 1 , [ 2 , { \"x\" : 3 } ] ]  ".to_owned(),
        r#""top""#.to_owned(),
    ];
    for text in &inputs {
        let before = CLEAN_READS.with(core::cell::Cell::get);
        let ours = crate::AzaJsonParser::default()
            .parse(text.as_str())
            .expect("parsed");
        assert_eq!(
            CLEAN_READS.with(core::cell::Cell::get),
            before + 1,
            "{text}: yy route"
        );
        YY_OFF.with(|off| off.set(true));
        let theirs = crate::AzaJsonParser::default()
            .parse(text.as_str())
            .expect("parsed");
        YY_OFF.with(|off| off.set(false));
        assert_eq!(
            crate::to_string(&ours.value.root()).unwrap(),
            crate::to_string(&theirs.value.root()).unwrap(),
            "{text}"
        );
        assert_eq!(
            crate::to_string_pretty(&ours.value.root()).unwrap(),
            crate::to_string_pretty(&theirs.value.root()).unwrap(),
            "pretty {text}"
        );
    }
}

/// The fast number path must answer bit for bit as the general parser on every token it accepts,
/// and it must accept the common shapes (else the route never runs and the test proves nothing).
#[test]
fn fast_number_answers_as_the_general_parser() {
    use alloc::{format, string::String, vec::Vec};
    use sonic_number::ParserNumber;
    let mut tokens: Vec<String> = [
        "0",
        "-0",
        "1",
        "-1",
        "0.5",
        "-0.5",
        "1e5",
        "1E-5",
        "1e+22",
        "1e23",
        "1e-22",
        "9007199254740992",
        "9007199254740993.0",
        "18446744073709551615",
        "9223372036854775808",
        "-9223372036854775808",
        "-9223372036854775809",
        "1234567890123456789",
        "12345678901234567890",
        "0.1",
        "0.30000000000000004",
        "123.456e-7",
        "1.7976931348623157e308",
        "5e-324",
        "01",
        "1.",
        "1e",
        "1e00001",
        "0.000000000000000000001",
        "-65.613616999999977",
        "3.141592653589793238462643383279",
        "0.12345678901234567890123",
        "1.00000000000000011102230246251565404236316680908203125",
        "1.00000000000000011102230246251565404236316680908203124",
        "9007199254740993.00000000000000000001",
        "2.2250738585072011e-308",
        "4.9406564584124654e-324",
        "123456789012345678.5",
        "0.0000000000000000000000000000001234567890123456789012",
        "-0",
        "-0.0",
        "0.000",
        "0e5",
        "-0.000e-3",
        "0.",
        "0.e1",
        "12345678901234567890",
        "18446744073709551615",
        "18446744073709551616",
        "-12345678901234567890",
        "-9223372036854775808",
        "-9223372036854775809",
        "100000000000000000000",
        "123456789012345678901234.5e3",
        "1234567890123456789.5",
        "1234567890123456789.",
        "1e400",
        "-1e400",
        "1e-400",
        "4.9e-324",
        "1e99999999999",
        "1e-99999999999",
        "1.5e00000000000000000003",
    ]
    .iter()
    .map(|s| (*s).into())
    .collect();
    let mut x: u64 = 0x9E37_79B9_7F4A_7C15;
    for _ in 0..200_000 {
        x ^= x << 13;
        x ^= x >> 7;
        x ^= x << 17;
        let int = x % 10u64.pow((x >> 8) as u32 % 12);
        let frac = (x >> 20) % 1_000_000;
        let e = ((x >> 40) % 60) as i64 - 30;
        // Digits of any length on both sides of the point, across every step that reads several.
        let wide = format!("{x:020}{:021}", x.rotate_left(17));
        let (left, right) = ((x >> 8) as usize % 20, (x >> 14) as usize % 20);
        tokens.push(format!("{}.{}", &wide[..=left], &wide[left..=left + right]));
        tokens.push(format!("-{}", &wide[..=left]));
        tokens.push(format!("{}e{}", &wide[..=left], right % 9));
        tokens.push(format!(
            "{}.{}E-7",
            &wide[..=left],
            &wide[left..=left + right]
        ));
        tokens.push(format!("0.{}{}", &"000000"[..right % 7], &wide[..=left]));
        tokens.push(match x % 4 {
            0 => format!("{int}"),
            1 => format!("-{int}.{frac:06}"),
            2 => format!("{int}.{frac}e{e}"),
            _ => format!("-{int}e{e}"),
        });
    }
    let mut fast = 0;
    for t in &tokens {
        let mut buf: Vec<u8> = t.as_bytes().into();
        buf.extend_from_slice(&[0; 64]);
        let negative = buf[0] == b'-';
        // SAFETY: the token sits in a zero-padded buffer.
        let mut index = usize::from(negative);
        // SAFETY: the same padded buffer.
        let parsed = unsafe { sonic_number::parse_number_unchecked(&buf, &mut index, negative) };
        let read = unsafe { fast_number(buf.as_mut_ptr()) };
        let (kind, bits, end) = (kind_of(read.tag), read.payload, read.tag >> 8);
        if read.tag == 0 {
            // Only a malformed number or one out of range is declined (a token the general parser reads
            // only part of, `01`, is malformed: the document read fails at its next byte anyway).
            assert!(
                index < t.len()
                    || !matches!(parsed, Ok(ParserNumber::Float(f)) if f.is_finite() && f != 0.0)
                        && !matches!(
                            parsed,
                            Ok(ParserNumber::Signed(_) | ParserNumber::Unsigned(_))
                        ),
                "{t}: declined a number the general parser reads as {parsed:?}"
            );
            continue;
        };
        fast += 1;
        let parsed = parsed.unwrap();
        let (want_kind, want) = match parsed {
            ParserNumber::Unsigned(u) => (Kind::Uint, u),
            ParserNumber::Signed(i) => (Kind::Int, i as u64),
            ParserNumber::Float(f) => (Kind::Float, f.to_bits()),
        };
        assert_eq!((kind, bits), (want_kind, want), "{t}");
        // A second, correctly rounded oracle: sonic is only another implementation.
        if kind == Kind::Float {
            assert_eq!(bits, t.parse::<f64>().unwrap().to_bits(), "{t}: core parse");
        }
        assert_eq!(end as usize, index, "{t}");
    }
    assert!(
        fast > tokens.len() / 2,
        "fast path ran on {fast} of {}",
        tokens.len()
    );
}

/// `skip` on the yy route (`Doc::drop_skipped`) answers as the recovering read does, on every
/// shape of skip path (fixed keys, `*`, an index, `..`; a skip path ends in a key) and on nested and empty containers. Each
/// input holds a trailing comma, which the clean loop repairs itself, so a count of one proves it answered
/// and recovery did not.
#[cfg(all(test, feature = "select"))]
#[test]
fn skip_on_the_yy_route_answers_as_recovery_does() {
    use crate::AzaJsonPathSegment as S;
    use crate::parse::{CLEAN_READS, YY_OFF};
    let key = |k: &'static str| S::Key(k.into());
    let inputs = [
        r#"[{"tags":[1,2,],"n":1},{"n":2,"tags":{"a":[]}},{"m":{"tags":3}},[],{}]"#,
        r#"{"a":{"b":[{"c":1,"d":[1,{"c":2}]},{"c":3},],"c":4},"c":[{},{"c":{}}]}"#,
        r#"[[1,[2,3]],[4],{"x":[5,6,]}]"#,
    ];
    let skips = [
        alloc::vec![S::Any, key("tags")],
        alloc::vec![S::AnyDepth, key("c")],
        alloc::vec![S::Index(1), key("n")],
        alloc::vec![S::Any, S::Any, key("x")],
        alloc::vec![key("a"), key("b"), S::Any, key("d")],
    ];
    for skip in &skips {
        let parser = crate::AzaJsonParser {
            skip: alloc::vec![skip.clone()].into(),
            ..crate::AzaJsonParser::default()
        };
        for input in inputs {
            let before = CLEAN_READS.with(core::cell::Cell::get);
            let ours = parser.parse(input).expect("clean");
            let ran = CLEAN_READS.with(core::cell::Cell::get) - before;
            YY_OFF.with(|off| off.set(true));
            let want = parser.parse(input).expect("clean");
            YY_OFF.with(|off| off.set(false));
            assert_eq!(ran, 1, "{skip:?} on {input}: the yy route did not answer");
            assert_eq!(
                crate::to_string(&ours.value.root()).unwrap(),
                crate::to_string(&want.value.root()).unwrap(),
                "{skip:?} on {input}"
            );
        }
    }
}

/// `duplicate_keys: Resolve` on the yy routes answers as the recovering read: a document naming
/// no key twice (the count proves the clean loop
/// answered) and one with a repeat (`Doc::settled`), small and wide objects both.
#[cfg(all(test, feature = "select"))]
#[test]
fn resolve_on_the_yy_routes_answers_as_recovery_does() {
    use crate::AzaJsonPathSegment as S;
    use crate::parse::{CLEAN_READS, YY_OFF};
    let wide = |repeat: bool| {
        let mut text = alloc::string::String::from("[{");
        for k in 0..20 {
            text.push_str(&alloc::format!("\"k{k}\":{{\"n\":{k}}},"));
        }
        text.push_str(if repeat {
            "\"k3\":{\"n\":99}}]"
        } else {
            "\"z\":{\"n\":0},}]"
        });
        text
    };
    let cases = [
        alloc::string::String::from(r#"[{"n":1,"m":{"n":2},},{"n":3}]"#),
        alloc::string::String::from(r#"[{"n":1,"x":{"n":2,"n":5}},{"n":3},]"#),
        wide(false),
        wide(true),
    ];
    let resolve = crate::AzaJsonParser {
        duplicate_keys: crate::AzaJsonDuplicateKeys::Resolve,
        ..crate::AzaJsonParser::default()
    };
    for input in &cases {
        let before = CLEAN_READS.with(core::cell::Cell::get);
        let ours = resolve.parse(input.as_str()).expect("clean");
        let ran = CLEAN_READS.with(core::cell::Cell::get) - before;
        YY_OFF.with(|off| off.set(true));
        let want = resolve.parse(input.as_str()).expect("clean");
        YY_OFF.with(|off| off.set(false));
        assert_eq!(ran, 1, "{input}: yy route");
        assert_eq!(
            crate::to_string(&ours.value.root()).unwrap(),
            crate::to_string(&want.value.root()).unwrap(),
            "{input}"
        );
        let selected = resolve
            .clone()
            .select(alloc::vec![alloc::vec![S::Any, S::Key("n".into())]])
            .expect("selector");
        let mut got = alloc::vec::Vec::new();
        let declined = selected.for_each_match(input.as_bytes(), |value| {
            got.push(crate::to_string(&value).unwrap());
        });
        let want: alloc::vec::Vec<_> = selected
            .parse_many(input.as_str())
            .map(|item| crate::to_string(&item.expect("clean").value.value.root()).unwrap())
            .collect();
        // Served by a walk (the document walk): it answers as `parse_many`.
        if declined.is_none() {
            assert_eq!(got, want, "{input}: selection");
        }
    }
}
