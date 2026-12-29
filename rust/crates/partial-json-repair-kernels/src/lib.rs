//! Byte kernels for the partial-json-repair scanner.
//!
//! Each kernel answers only "how far" or "which bytes": where a string body stops, where
//! whitespace ends, how long a digit run is, and 64-byte class bitmaps. None holds or returns
//! scanner state. Masks stay correct on damaged bytes, and the one scalar scanner keeps the single
//! meaning of every byte; a kernel that tracked string state would become a second parser.
//!
//! Kernel logic is written once over a crate-private vector trait. A backend implements only
//! that trait, so a logic bug is fixed in one place and unsafe shrinks to a few primitive
//! operations per architecture. SWAR on `u64` is the reference every backend is tested against.
//!
//! Without the `simd` feature the only unsafe code turns bytes into text where the same body proved
//! them UTF-8; the SWAR and safe-array backends exist, and dispatch picks the best safe one.
#![no_std]
// `deny`, not `forbid`: such conversions of proven text allow it in every build.
#![deny(unsafe_code)]
#![deny(
    unsafe_op_in_unsafe_fn,
    clippy::undocumented_unsafe_blocks,
    clippy::multiple_unsafe_ops_per_block
)]

// `escape_into` writes into a `String`; the core crate links `alloc` already, so this adds nothing.
extern crate alloc;
#[cfg(any(test, feature = "std"))]
extern crate std;

use core::mem::MaybeUninit;

// Per-tier entry points are public so fuzz targets and benchmarks can compare tiers; the
// top-level functions below are the ones the scanner calls.
pub mod array;
mod count;
mod digits;
mod escape;
mod kernels;
mod push_seen;
mod short;
pub mod swar;
mod wide;

pub use count::{lines_and_units, newlines, text_lines_and_units, utf16_units};
pub use digits::{TEN_TO, digit_prefix, eight_digits, leading_digits};
pub use push_seen::{Seen, copy_seen, push_seen, push_seen_text, reserve_feed};
pub use short::{move_down, short};

// The workspace denies `unsafe_code`; these modules are the only place it is allowed, and only
// when `simd` is on (with `simd` off, the crate root forbids it outright).
#[cfg(all(
    any(feature = "simd", feature = "simd-index"),
    target_arch = "aarch64",
    target_feature = "neon"
))]
#[allow(
    unsafe_code,
    reason = "NEON intrinsics; the feature is enabled at compile time"
)]
pub mod neon;
#[cfg(all(feature = "simd", target_arch = "x86_64", target_feature = "sse2"))]
#[allow(
    unsafe_code,
    reason = "SSE2 intrinsics; the feature is enabled at compile time"
)]
pub mod sse2;
// AVX2 is runtime-selected. Until whole calls win on hardware, compile it only under
// `--cfg pjr_unverified_tiers`, so a default build never carries code dispatch could not select.
// Private: its entry points are sound only after detection, which only `dispatch` performs.
#[cfg(all(
    feature = "simd",
    feature = "std",
    pjr_unverified_tiers,
    target_arch = "x86_64",
    target_feature = "sse2"
))]
#[allow(
    unsafe_code,
    reason = "AVX2 intrinsics reachable only after runtime detection"
)]
mod avx2;

#[cfg(test)]
mod tests;

/// Class bitmaps of one 64-byte block: bit `i` describes byte `i`.
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
pub struct Masks {
    /// `"`.
    pub quote: u64,
    /// `\`.
    pub backslash: u64,
    /// One of `{ } [ ] : ,`.
    pub structural: u64,
    /// Any byte below 0x20, raw newline included.
    pub control: u64,
    /// `\n` only, so callers can count lines without re-deriving it from `control`.
    pub newline: u64,
    /// JSON whitespace: space, tab, line feed, carriage return.
    pub space: u64,
}

/// The primitive operations every backend provides, over `N` lanes of one byte.
///
/// A "mask" value is one returned by [`Vector::eq`] or [`Vector::lt`]; [`Vector::or`] and
/// [`Vector::movemask`] are only meaningful on masks. Lane representation inside a mask is the
/// backend's business (0xFF lanes for SIMD, 0x80 lanes for SWAR).
///
/// The trait is crate-private on purpose: the AVX2 implementation is sound only on a CPU that was
/// detected to have AVX2, and keeping the trait private lets the crate guarantee that its methods
/// are reached only through the detected dispatch path.
pub(crate) trait Vector<const N: usize>: Copy {
    /// Loads exactly `N` bytes. The array reference proves the bound, so no backend needs a
    /// runtime length check.
    fn load(bytes: &[u8; N]) -> Self;
    /// Lanes equal to `byte`.
    fn eq(self, byte: u8) -> Self;
    /// Lanes strictly below `bound`, compared unsigned. `bound` is in `1..=0x80`: the kernels need
    /// only 0x20, b'0' and b'9' + 1, and the SWAR form is exact only in that range.
    fn lt(self, bound: u8) -> Self;
    /// Lane-wise union of two masks.
    fn or(self, other: Self) -> Self;
    /// Lane-wise intersection of two masks.
    fn and(self, other: Self) -> Self;
    /// Bit `i` set when lane `i` of the mask is set; bits at and above `N` are zero.
    fn movemask(self) -> u64;
}

/// `core::str::from_utf8(bytes)` with the same result, validated by [`utf8_text`]; std runs only
/// on invalid input, to build the error (its `valid_up_to` and `error_len`). The one entry for
/// every site that reads the error position.
///
/// # Errors
/// As `core::str::from_utf8`.
#[inline]
pub fn utf8_checked(bytes: &[u8]) -> Result<&str, core::str::Utf8Error> {
    match utf8_text(bytes) {
        Some(text) => Ok(text),
        None => utf8_error(bytes),
    }
}

#[cold]
#[inline(never)]
fn utf8_error(bytes: &[u8]) -> Result<&str, core::str::Utf8Error> {
    core::str::from_utf8(bytes)
}

/// `bytes` as text when it is valid UTF-8, else `None`: `core::str::from_utf8(bytes).ok()` with
/// sonic-rs's validator (`simdutf8`) under `simd-utf8` on aarch64, and std's scalar check elsewhere
/// until an x86 tier is measured. Our own NEON lookup check read `ours:transcript/1024` 5.93/B
/// against 5.82/B for `simdutf8`, so it was replaced.
#[must_use]
#[inline]
pub fn utf8_text(bytes: &[u8]) -> Option<&str> {
    #[cfg(all(
        feature = "simd-utf8",
        target_arch = "aarch64",
        target_feature = "neon"
    ))]
    {
        // Per length, from one probe of instructions per byte (std / simdutf8 / this):
        // `simdutf8` sends inputs of 64 bytes or fewer to std's scalar loop (CJK 10.8/B at 64
        // against 1.3/B past 100), so short text is tested for ASCII by words (8 bytes: 2.5/B
        // against std 8.4/B), and short non-ASCII text from 32 bytes on is validated as a
        // zero-padded 80-byte block (64 bytes: 4.6/B against 10.8/B; zeros are ASCII). Below 32
        // bytes the block's fixed cost loses to std (8 bytes: 28.9/B against 10.1/B).
        // Up to 256 bytes one look for a high bit settles most text for a tenth of the validator.
        if bytes.len() > 256 {
            return long_text(bytes);
        }
        short_text(bytes)
    }
    #[cfg(not(all(
        feature = "simd-utf8",
        target_arch = "aarch64",
        target_feature = "neon"
    )))]
    {
        core::str::from_utf8(bytes).ok()
    }
}

/// [`utf8_text`] on more than 256 bytes: runs of characters of three bytes are looked at for
/// themselves, the text between them by `simdutf8`.
#[cfg(all(
    feature = "simd-utf8",
    target_arch = "aarch64",
    target_feature = "neon"
))]
#[inline(never)]
#[allow(unsafe_code, reason = "every part of it was found to be text")]
fn long_text(bytes: &[u8]) -> Option<&str> {
    let part = |text: &[u8]| {
        text.is_empty()
            || if text.len() > 256 {
                simdutf8::basic::from_utf8(text).is_ok()
            } else {
                short_text(text).is_some()
            }
    };
    let (mut from, mut search) = (0, wide::Search::new());
    while search.next < bytes.len() {
        if let Some((at, run)) = search.run(bytes, search.next) {
            if !part(&bytes[from..at]) {
                return None;
            }
            from = at + run;
        }
    }
    if !part(&bytes[from..]) {
        return None;
    }
    // SAFETY: a run is whole characters, and the text in front of, between and behind runs is UTF-8 for
    // itself, so all of it is.
    Some(unsafe { core::str::from_utf8_unchecked(bytes) })
}

/// [`utf8_text`] on 256 bytes or fewer; out of line so the inlined caller stays one length test
/// and the `simdutf8` call (inlined, it grew callers that never validate: `sroot/64` +3.4%).
#[cfg(all(
    feature = "simd-utf8",
    target_arch = "aarch64",
    target_feature = "neon"
))]
#[inline(never)]
#[allow(
    unsafe_code,
    reason = "unchecked str over bytes the word test or `simdutf8` validated"
)]
fn short_text(bytes: &[u8]) -> Option<&str> {
    {
        // Overlap the last word with the prefix. Repeating bytes cannot
        // change the high-bit test and avoids a byte loop for every tail.
        let ascii = if let Some(last) = bytes.last_chunk::<16>() {
            let (words, _) = bytes.as_chunks::<16>();
            let high = words.iter().fold(u128::from_le_bytes(*last), |high, word| {
                high | u128::from_le_bytes(*word)
            });
            high & (u128::MAX / 0xff * 0x80) == 0
        } else if let Some(last) = bytes.last_chunk::<8>() {
            let (words, tail) = bytes.as_chunks::<8>();
            let mut high = 0u64;
            for word in words {
                high |= u64::from_le_bytes(*word);
            }
            if !tail.is_empty() {
                high |= u64::from_le_bytes(*last);
            }
            high & 0x8080_8080_8080_8080 == 0
        } else if let (Some(first), Some(last)) =
            (bytes.first_chunk::<4>(), bytes.last_chunk::<4>())
        {
            (u32::from_le_bytes(*first) | u32::from_le_bytes(*last)) & 0x8080_8080 == 0
        } else {
            bytes.is_ascii()
        };
        if !ascii {
            if bytes.len() < 32 {
                return core::str::from_utf8(bytes).ok();
            }
            if bytes.len() > 64 {
                return simdutf8::basic::from_utf8(bytes).ok();
            }
            let mut block = [0u8; 80];
            block[..bytes.len()].copy_from_slice(bytes);
            simdutf8::basic::from_utf8(&block).ok()?;
        }
        // SAFETY: every byte is ASCII, or the padded block holding exactly these bytes followed
        // by ASCII zeros was valid UTF-8, so `bytes` (which ends before the zeros) is too: a
        // sequence cut at its end would have met a zero where a continuation byte is required.
        Some(unsafe { core::str::from_utf8_unchecked(bytes) })
    }
}

/// The byte that stands for each byte of a malformed UTF-8 sequence on every default route.
///
/// Why one ASCII byte, never U+FFFD by default: it replaces the bad byte where it sits, so text keeps
/// its length and layout, nothing is allocated, moved or read again, and the result is still UTF-8
/// (`str`'s type rule, the only reason anything is replaced at all). U+FFFD is three bytes, so it
/// grows the text; like refusing or reporting malformed input, it is an opt-in, never a default.
pub const MALFORMED_BYTE: u8 = b'?';

/// Puts `text` behind what `out` holds, the single quote at `open` and the one it ends in written as
/// double quotes. One copy, where a copy up to each quote takes two and grows `out` four times.
///
/// # Panics
///
/// Where no single quote stands at either place.
#[inline]
pub fn push_requoted(out: &mut alloc::string::String, text: &str, open: usize) {
    let (bytes, close) = (text.as_bytes(), text.len() - 1);
    assert!(
        bytes[open] == b'\'' && bytes[close] == b'\'',
        "a quote stands there"
    );
    write_behind(out, text.len(), |space| {
        put(space, text);
        space[open].write(b'"');
        space[close].write(b'"');
    });
}

/// Puts `before` and then `name` in double quotes behind what `out` holds, in one step.
#[inline]
pub fn push_quoted(out: &mut alloc::string::String, before: &str, name: &str) {
    let (open, close) = (before.len(), before.len() + 1 + name.len());
    write_behind(out, close + 1, |space| {
        put(space, before);
        space[open].write(b'"');
        put(&mut space[open + 1..], name);
        space[close].write(b'"');
    });
}

/// Writes `text`, a few bytes of it as one register, with whatever behind it.
#[inline(always)]
fn put(space: &mut [MaybeUninit<u8>], text: &str) {
    if let Some(word) = short(text.as_bytes()) {
        space[..16].write_copy_of_slice(&word);
    } else {
        space[..text.len()].write_copy_of_slice(text.as_bytes());
    }
}

/// Has `write` put `len` bytes of text behind what `out` holds. It gets space for a register more.
#[inline(always)]
#[allow(
    unsafe_code,
    reason = "both callers above write whole texts and ASCII quotes over all of `len`"
)]
fn write_behind(
    out: &mut alloc::string::String,
    len: usize,
    write: impl FnOnce(&mut [MaybeUninit<u8>]),
) {
    out.reserve(len + 16);
    // SAFETY: only whole texts and ASCII bytes are put behind the text it holds.
    let to = unsafe { out.as_mut_vec() };
    write(to.spare_capacity_mut());
    let len = to.len() + len;
    // SAFETY: the space was reserved, and both callers wrote every byte of it.
    unsafe { to.set_len(len) };
}

/// [`MALFORMED_BYTE`] as a `char`, for code that builds `char`s or `String`s.
pub const MALFORMED_CHAR: char = MALFORMED_BYTE as char;

/// Overwrites every byte of each malformed UTF-8 sequence in `bytes` with [`MALFORMED_BYTE`], in
/// place. A malformed sequence is what std's `Utf8Error` names (`simdutf8`'s `compat` check gives
/// the same answers); each search resumes after the sequence it replaced, so the bytes are read once.
pub fn overwrite_malformed(mut bytes: &mut [u8]) {
    while let Some((from, len)) = first_malformed(bytes) {
        let to = len.map_or(bytes.len(), |len| from + len);
        bytes[from..to].fill(MALFORMED_BYTE);
        bytes = &mut bytes[to..];
    }
}

/// Where the first malformed sequence of `bytes` starts and how long it is (`None`: cut off at the
/// end), or `None` when `bytes` is UTF-8. Only callers about to overwrite call it, so it runs on
/// input already known or likely to be invalid: `simdutf8`'s `compat` check reports the position
/// at vector speed, where std's scalar `from_utf8` rescanned every valid prefix byte by byte.
#[inline]
fn first_malformed(bytes: &[u8]) -> Option<(usize, Option<usize>)> {
    #[cfg(all(
        feature = "simd-utf8",
        target_arch = "aarch64",
        target_feature = "neon"
    ))]
    {
        simdutf8::compat::from_utf8(bytes)
            .err()
            .map(|error| (error.valid_up_to(), error.error_len()))
    }
    #[cfg(not(all(
        feature = "simd-utf8",
        target_arch = "aarch64",
        target_feature = "neon"
    )))]
    {
        core::str::from_utf8(bytes)
            .err()
            .map(|error| (error.valid_up_to(), error.error_len()))
    }
}

/// [`overwrite_malformed`] for WTF-8 text: each surrogate sequence (`ED A0..=BF 80..=BF`) stays as
/// it is, since it is a code point the input spelled (a `\ud800` escape), and the caller gets it
/// back whole; every other malformed byte becomes [`MALFORMED_BYTE`]. Still one read.
pub fn overwrite_malformed_wtf8(mut bytes: &mut [u8]) {
    while let Some((from, len)) = first_malformed(bytes) {
        let to = if let [0xED, 0xA0..=0xBF, 0x80..=0xBF, ..] = bytes[from..] {
            from + 3
        } else {
            let to = len.map_or(bytes.len(), |len| from + len);
            bytes[from..to].fill(MALFORMED_BYTE);
            to
        };
        bytes = &mut bytes[to..];
    }
}

/// Appends `bytes` to `out` with each malformed byte overwritten by [`MALFORMED_BYTE`], WITHOUT a
/// validity check first: for a caller whose own check already failed. Valid bytes come out
/// unchanged, so it is never wrong.
#[allow(
    unsafe_code,
    reason = "the appended bytes are made UTF-8 by overwrite_malformed before the String is read"
)]
pub fn push_malformed(out: &mut alloc::string::String, bytes: &[u8]) {
    // SAFETY: the bytes appended here are overwritten into UTF-8 before `out` is used again, and
    // the bytes before them are untouched UTF-8.
    let vec = unsafe { out.as_mut_vec() };
    let start = vec.len();
    vec.extend_from_slice(bytes);
    overwrite_malformed(&mut vec[start..]);
}

/// `bytes` as text: borrowed when valid; otherwise ONE copy of the same length with each malformed
/// byte overwritten by [`MALFORMED_BYTE`] ([`overwrite_malformed`]). A caller that owns its bytes
/// calls `overwrite_malformed` itself and copies nothing.
#[must_use]
#[allow(
    unsafe_code,
    reason = "converts bytes overwrite_malformed has just made UTF-8"
)]
pub fn utf8_lossy(bytes: &[u8]) -> alloc::borrow::Cow<'_, str> {
    if let Some(text) = utf8_text(bytes) {
        return alloc::borrow::Cow::Borrowed(text);
    }
    let mut out = bytes.to_vec();
    overwrite_malformed(&mut out);
    // SAFETY: `overwrite_malformed` leaves no malformed sequence.
    alloc::borrow::Cow::Owned(unsafe { alloc::string::String::from_utf8_unchecked(out) })
}

pub use escape::{escape_into, escape_safe};

/// Index of the first backslash or the first start of `label` in `bytes`, whichever comes first,
/// else `bytes.len()`; `label` must not be empty. With no backslash before it, a found index is a
/// literal occurrence of the label; `bytes.len()` proves the input holds neither, which a search
/// for that label uses to answer "no match" without reading the input as JSON (a key can spell the
/// label without its literal bytes only through an escape).
#[must_use]
#[inline]
pub fn label_or_backslash(bytes: &[u8], label: &[u8]) -> usize {
    dispatch::label_or_backslash(bytes, label)
}

/// Index of the first occurrence of `needle` in `bytes`, else `bytes.len()` (an empty needle
/// answers 0): a vector search on the needle's first and last bytes, each lane confirmed exactly.
#[must_use]
#[inline]
pub fn find(bytes: &[u8], needle: &[u8]) -> usize {
    dispatch::find(bytes, needle)
}

/// Whether none of `needles` stands in `bytes` ([`find`] of each, in one pass).
#[must_use]
#[inline]
pub fn lacks_all<const K: usize>(bytes: &[u8], needles: [&[u8]; K]) -> bool {
    dispatch::lacks_all(bytes, needles)
}

/// Index of the first `"`, `'`, `\` or byte below 0x20 (raw newline included) in `bytes`, else
/// `bytes.len()`: the end of a plain run inside a string body. The single quote is in the set
/// because the scanner reads single-quoted strings and judges a stray one inside a double-quoted
/// body; a kernel narrower than the loop calling it would skip a byte the loop must see.
#[must_use]
#[inline]
pub fn string_stop(bytes: &[u8]) -> usize {
    #[cfg(all(
        any(feature = "simd", feature = "simd-index"),
        target_arch = "aarch64",
        target_feature = "neon"
    ))]
    {
        crate::neon::text_stop::<false>(bytes)
    }
    #[cfg(not(all(
        any(feature = "simd", feature = "simd-index"),
        target_arch = "aarch64",
        target_feature = "neon"
    )))]
    {
        dispatch::string_stop(bytes)
    }
}

/// The text `bytes` begin with that a JSON string spells as it is: up to the first byte
/// [`string_stop`] stops at, or the first beyond ASCII. One pass, where the end of a string and its
/// encoding took two.
#[must_use]
#[inline]
pub fn ascii_run(bytes: &[u8]) -> &str {
    #[cfg(all(
        feature = "simd-index",
        target_arch = "aarch64",
        target_feature = "neon"
    ))]
    {
        let run = &bytes[..crate::neon::text_stop::<true>(bytes)];
        debug_assert!(run.is_ascii());
        // SAFETY: the scan stops at the first byte beyond ASCII, so none stands in `run`.
        #[allow(unsafe_code)]
        unsafe {
            core::str::from_utf8_unchecked(run)
        }
    }
    #[cfg(not(all(
        feature = "simd-index",
        target_arch = "aarch64",
        target_feature = "neon"
    )))]
    {
        let run = &bytes[..string_stop(bytes)];
        let ascii = run.iter().position(|byte| !byte.is_ascii());
        core::str::from_utf8(&run[..ascii.unwrap_or(run.len())]).unwrap_or_default()
    }
}

/// Index of the first byte that is not space, `\t`, `\n` or `\r`, else `bytes.len()`.
#[must_use]
#[inline]
pub fn skip_ws(bytes: &[u8]) -> usize {
    dispatch::skip_ws(bytes)
}

/// Length of the leading run of ASCII digits `0`..=`9`.
#[must_use]
#[inline]
pub fn digit_run(bytes: &[u8]) -> usize {
    dispatch::digit_run(bytes)
}

/// Class bitmaps of one 64-byte block.
#[must_use]
#[inline]
pub fn classify64(block: &[u8; 64]) -> Masks {
    dispatch::classify64(block)
}

/// The three bitmaps the structural index reads from one 64-byte block:
/// bit i set when byte i is that class.
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
pub struct Stage1 {
    /// `"`.
    pub quote: u64,
    /// `\\`.
    pub backslash: u64,
    /// One of `{ } [ ] : ,`.
    pub structural: u64,
    /// JSON whitespace: space, tab, line feed, carriage return. With `structural` and the in-string
    /// mask it leaves exactly the scalar token bytes, so a reader never walks whitespace.
    pub space: u64,
    /// Any byte below 0x20: inside a string it marks damage the scanner judges.
    pub control: u64,
}

/// [`Stage1`] of one 64-byte block: what stage 1 of the structural index needs, and nothing else.
/// NEON builds have their own kernel (one reduction per mask over the block); every other build
/// derives it from [`classify64`] until its own tier is measured against that.
#[must_use]
#[inline]
pub fn stage1_masks(block: &[u8; 64]) -> Stage1 {
    #[cfg(all(
        any(feature = "simd", feature = "simd-index"),
        target_arch = "aarch64",
        target_feature = "neon"
    ))]
    {
        crate::neon::stage1_masks(block)
    }
    #[cfg(not(all(
        any(feature = "simd", feature = "simd-index"),
        target_arch = "aarch64",
        target_feature = "neon"
    )))]
    {
        let masks = classify64(block);
        Stage1 {
            quote: masks.quote,
            backslash: masks.backslash,
            structural: masks.structural,
            space: masks.space,
            control: masks.control,
        }
    }
}

/// [`stage1_masks`] plus the mask of one caller-chosen byte, from the same block (a label's first
/// byte for a search). Bit i of the second value is set when byte i equals `extra`.
#[must_use]
#[inline]
pub fn stage1_masks_with(block: &[u8; 64], extra: u8) -> (Stage1, u64) {
    #[cfg(all(
        any(feature = "simd", feature = "simd-index"),
        target_arch = "aarch64",
        target_feature = "neon"
    ))]
    {
        crate::neon::stage1_masks_with(block, extra)
    }
    #[cfg(not(all(
        any(feature = "simd", feature = "simd-index"),
        target_arch = "aarch64",
        target_feature = "neon"
    )))]
    {
        let mut mask = 0u64;
        for (i, &byte) in block.iter().enumerate() {
            mask |= u64::from(byte == extra) << i;
        }
        (stage1_masks(block), mask)
    }
}

/// [`stage1_masks_with`] plus the mask of brackets alone (`{ } [ ]`, wherever they occur): a search
/// read checks bracket structure everywhere but grammar only where a match is, so its loop visits
/// brackets and label candidates, never commas or colons. A bracket is the one structural byte with
/// `byte & 0xD9 == 0x59`; other bytes passing that test are not structural, so intersect with
/// `Stage1::structural`.
#[must_use]
#[inline]
pub fn stage1_masks_search(block: &[u8; 64], extra: u8) -> (Stage1, u64, u64) {
    #[cfg(all(
        any(feature = "simd", feature = "simd-index"),
        target_arch = "aarch64",
        target_feature = "neon"
    ))]
    {
        crate::neon::stage1_masks_search(block, extra)
    }
    #[cfg(not(all(
        any(feature = "simd", feature = "simd-index"),
        target_arch = "aarch64",
        target_feature = "neon"
    )))]
    {
        let (stage1, first) = stage1_masks_with(block, extra);
        let mut brackets = 0u64;
        for (i, &byte) in block.iter().enumerate() {
            brackets |= u64::from(matches!(byte, b'{' | b'}' | b'[' | b']')) << i;
        }
        (stage1, first, brackets)
    }
}

/// What decides in one 64-byte block whether an open value may end there, bit i for byte i,
/// inside strings too.
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
pub struct Nesting {
    /// `"`.
    pub quote: u64,
    /// `{` or `[`.
    pub opens: u64,
    /// `}` or `]`.
    pub closes: u64,
    /// `,`.
    pub commas: u64,
    /// `\\`.
    pub backslash: u64,
    /// A line feed.
    pub breaks: u64,
    /// Neither white space nor a control byte.
    pub text: u64,
}

/// [`Nesting`] of one block, in less than half the work of [`stage1_masks_search`].
#[must_use]
#[inline]
pub fn nesting(block: &[u8; 64]) -> Nesting {
    #[cfg(all(
        any(feature = "simd", feature = "simd-index"),
        target_arch = "aarch64",
        target_feature = "neon"
    ))]
    {
        crate::neon::nesting(block)
    }
    #[cfg(not(all(
        any(feature = "simd", feature = "simd-index"),
        target_arch = "aarch64",
        target_feature = "neon"
    )))]
    {
        let mut found = Nesting::default();
        for (i, &byte) in block.iter().enumerate() {
            found.quote |= u64::from(byte == b'"') << i;
            found.opens |= u64::from(byte | 0x20 == b'{') << i;
            found.closes |= u64::from(byte | 0x20 == b'}') << i;
            found.commas |= u64::from(byte == b',') << i;
            found.backslash |= u64::from(byte == b'\\') << i;
            found.breaks |= u64::from(byte == b'\n') << i;
            found.text |= u64::from(byte > b' ') << i;
        }
        found
    }
}

/// The bytes from each opening quote to before its closing one, where the block starts outside a
/// string: bit i is the parity of `quotes` up to it.
#[must_use]
#[inline]
pub fn between_quotes(quotes: u64) -> u64 {
    #[cfg(all(
        any(feature = "simd", feature = "simd-index"),
        target_arch = "aarch64",
        target_feature = "neon",
        target_feature = "aes"
    ))]
    {
        crate::neon::between_quotes(quotes)
    }
    #[cfg(not(all(
        any(feature = "simd", feature = "simd-index"),
        target_arch = "aarch64",
        target_feature = "neon",
        target_feature = "aes"
    )))]
    {
        [1, 2, 4, 8, 16, 32]
            .into_iter()
            .fold(quotes, |inside, shift| inside ^ inside << shift)
    }
}

/// Compile-time choice of backend. Each arm re-exports four functions with the public signatures.
mod dispatch {
    // aarch64 always has NEON, so selection is static.
    #[cfg(all(feature = "simd", target_arch = "aarch64", target_feature = "neon"))]
    pub(crate) use crate::neon::{
        classify64, digit_run, find, label_or_backslash, lacks_all, skip_ws,
    };

    // x86_64 with runtime detection: AVX2 when the CPU has it, else the SSE2 baseline.
    #[cfg(all(
        feature = "simd",
        feature = "std",
        pjr_unverified_tiers,
        target_arch = "x86_64",
        target_feature = "sse2"
    ))]
    pub(crate) use crate::avx2::dispatch::{classify64, digit_run, skip_ws, string_stop};
    // The AVX2 table has no entry for this kernel yet, so it runs at SSE2 width on AVX2 CPUs: half
    // the lanes per compare, still one pass.
    #[cfg(all(
        feature = "simd",
        feature = "std",
        pjr_unverified_tiers,
        target_arch = "x86_64",
        target_feature = "sse2"
    ))]
    pub(crate) use crate::sse2::{find, label_or_backslash, lacks_all};

    #[cfg(all(
        feature = "simd",
        target_arch = "x86_64",
        target_feature = "sse2",
        not(all(feature = "std", pjr_unverified_tiers))
    ))]
    pub(crate) use crate::sse2::{
        classify64, digit_run, find, label_or_backslash, lacks_all, skip_ws, string_stop,
    };

    // Every other target, and any build without `simd`: the fastest safe backend per kernel. The
    // array loop wins the run kernels (string_stop on string bodies: about 1.5x faster than SWAR on
    // arm64); its per-lane movemask loop was judged about 3x slower than SWAR for classify64, so
    // classify64 comes from SWAR. That classify64 figure has no recorded run: re-measure it before
    // changing this choice.
    #[cfg(not(all(
        feature = "simd",
        any(
            all(target_arch = "aarch64", target_feature = "neon"),
            all(target_arch = "x86_64", target_feature = "sse2")
        )
    )))]
    pub(crate) use crate::array::a16::{digit_run, find, label_or_backslash, lacks_all, skip_ws};
    // `crate::string_stop` has its own reader where NEON serves the index alone.
    #[cfg(not(all(
        feature = "simd",
        any(
            all(target_arch = "aarch64", target_feature = "neon"),
            all(target_arch = "x86_64", target_feature = "sse2")
        )
    )))]
    #[cfg(not(all(
        feature = "simd-index",
        target_arch = "aarch64",
        target_feature = "neon"
    )))]
    pub(crate) use crate::array::a16::string_stop;
    #[cfg(not(all(
        feature = "simd",
        any(
            all(target_arch = "aarch64", target_feature = "neon"),
            all(target_arch = "x86_64", target_feature = "sse2")
        )
    )))]
    pub(crate) use crate::swar::classify64;
}
