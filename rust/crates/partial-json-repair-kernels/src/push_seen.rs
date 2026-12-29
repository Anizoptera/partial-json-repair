//! A token, appended and looked at in one go.
//!
//! Most feeds of a model's reply are a few bytes inside an open string. Tested by a table one byte
//! at a time and copied by a library call, nine bytes took about 200 instructions; here one load is
//! both what is tested and what is stored.

use alloc::{string::String, vec::Vec};

/// Keep room for the incoming prefix and any padding needed to read past it.
#[inline]
pub fn reserve_feed(out: &mut Vec<u8>, end: usize, padding: usize) {
    if end.saturating_add(padding) > out.capacity() {
        grow(out, end, padding);
    }
}

#[cold]
fn grow(out: &mut Vec<u8>, end: usize, padding: usize) {
    // Multiply the payload budget alone. A full batch followed by a short
    // closing token should fit without another copy of the entire prefix.
    const TOKEN: usize = 128;
    // A reply of 32 KB doubled its way there by copying as much again, twice: once for its source
    // and once for its text. Below this size four times the room costs little memory.
    const SMALL: usize = 32 << 10;
    // On the first short feeds the usual Vec growth already covers the next
    // append. For padded reads one more block avoids growing at every byte.
    if end <= TOKEN && padding <= TOKEN {
        return out.reserve(end + 2 * padding - out.len());
    }
    let tail = TOKEN.saturating_add(padding);
    let payload = out.capacity().saturating_sub(tail);
    let times = if payload < SMALL { 4 } else { 2 };
    let room = end.max(times * payload).max(TOKEN * 2).saturating_add(tail);
    out.reserve_exact(room - out.len());
}

/// What stands somewhere in the bytes of a token. A stream asks about a token once, when it is
/// appended; whoever reads on asks what was seen.
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
pub struct Seen(u8);

impl Seen {
    const QUOTE: u8 = 1 << 0;
    const ESCAPE: u8 = 1 << 1;
    const NOT_ASCII: u8 = 1 << 2;
    const CLOSER: u8 = 1 << 3;
    const CONTROL: u8 = 1 << 4;
    /// Nobody looked.
    pub const UNKNOWN: Self = Self(u8::MAX);
    /// Part of a character stands there.
    pub const SPLIT: Self = Self(Self::NOT_ASCII);

    const fn of(byte: u8) -> Self {
        Self(match byte {
            b'"' | b'\'' => Self::QUOTE,
            b'\\' => Self::ESCAPE,
            0x80.. => Self::NOT_ASCII,
            b']' | b'}' => Self::CLOSER,
            ..0x20 => Self::CONTROL,
            _ => 0,
        })
    }

    /// Whether an open string holds all of it as it stands: no quote, no escape and nothing that
    /// [`Self::decides`].
    #[must_use]
    #[inline]
    pub const fn is_text(self) -> bool {
        self.0 & !Self::NOT_ASCII == 0
    }

    /// Whether an open string holds all of it, escapes read: no quote and nothing that
    /// [`Self::decides`].
    #[must_use]
    #[inline]
    pub const fn is_quoted_text(self) -> bool {
        self.0 & !(Self::NOT_ASCII | Self::ESCAPE) == 0
    }

    /// Whether a quote of either kind stands there.
    #[must_use]
    #[inline]
    pub const fn quotes(self) -> bool {
        self.0 & Self::QUOTE != 0
    }

    /// Whether a backslash stands there.
    #[must_use]
    #[inline]
    pub const fn escapes(self) -> bool {
        self.0 & Self::ESCAPE != 0
    }

    /// Whether no part of a character that is not ASCII stands there.
    #[must_use]
    #[inline]
    pub const fn is_ascii(self) -> bool {
        self.0 & Self::NOT_ASCII == 0
    }

    /// Whether a closing bracket stands there.
    #[must_use]
    #[inline]
    pub const fn closes(self) -> bool {
        self.0 & Self::CLOSER != 0
    }

    /// Whether a line may end there.
    #[must_use]
    #[inline]
    pub const fn breaks(self) -> bool {
        self.0 & Self::CONTROL != 0
    }

    /// Whether it may end a value or start a line, whatever it stands in: a control byte or a closing
    /// bracket.
    #[must_use]
    #[inline]
    pub const fn decides(self) -> bool {
        self.0 & (Self::CLOSER | Self::CONTROL) != 0
    }
}

impl core::ops::BitOrAssign for Seen {
    #[inline]
    fn bitor_assign(&mut self, other: Self) {
        self.0 |= other.0;
    }
}

/// [`push_seen`] for text, which stays text.
#[inline]
#[allow(unsafe_code, reason = "whole text appended to text")]
pub fn push_seen_text(out: &mut String, text: &str) -> Seen {
    // SAFETY: all of `text`, which is UTF-8, goes behind what is there.
    push_seen(unsafe { out.as_mut_vec() }, text.as_bytes())
}

/// Appends `bytes` to `out`, and says what stands in them.
#[inline]
pub fn push_seen(out: &mut Vec<u8>, bytes: &[u8]) -> Seen {
    #[cfg(all(
        any(feature = "simd", feature = "simd-index"),
        target_arch = "aarch64",
        target_feature = "neon"
    ))]
    {
        Seen(neon::push(out, bytes))
    }
    #[cfg(not(all(
        any(feature = "simd", feature = "simd-index"),
        target_arch = "aarch64",
        target_feature = "neon"
    )))]
    {
        reserve_feed(out, out.len() + bytes.len(), 0);
        out.extend_from_slice(bytes);
        Seen(bytes.iter().fold(0, |seen, &byte| seen | Seen::of(byte).0))
    }
}

/// Copies `bytes` to the start of `room`, and says what stands in them. `None`: they do not fit.
#[inline]
pub fn copy_seen(room: &mut [u8], bytes: &[u8]) -> Option<Seen> {
    let room = room.get_mut(..bytes.len())?;
    #[cfg(all(
        any(feature = "simd", feature = "simd-index"),
        target_arch = "aarch64",
        target_feature = "neon"
    ))]
    {
        Some(Seen(neon::copy(room, bytes)))
    }
    #[cfg(not(all(
        any(feature = "simd", feature = "simd-index"),
        target_arch = "aarch64",
        target_feature = "neon"
    )))]
    {
        room.copy_from_slice(bytes);
        Some(Seen(
            bytes.iter().fold(0, |seen, &byte| seen | Seen::of(byte).0),
        ))
    }
}

#[cfg(all(
    any(feature = "simd", feature = "simd-index"),
    target_arch = "aarch64",
    target_feature = "neon"
))]
#[allow(
    unsafe_code,
    reason = "overlapping loads and stores inside both slices, and text proved ASCII"
)]
mod neon {
    use alloc::vec::Vec;
    use core::arch::aarch64::{
        uint8x16_t, vandq_u8, vdupq_n_u8, vld1q_u8, vmaxvq_u8, vorrq_u8, vqtbl1q_u8, vshrq_n_u8,
        vst1q_u8,
    };

    /// The bits the entries of a byte's two halves share are those of [`super::Seen`].
    const LOW: [u8; 16] = table(false);
    const HIGH: [u8; 16] = table(true);

    const fn table(high: bool) -> [u8; 16] {
        let mut table = [0; 16];
        let mut byte = 0;
        while byte < 256 {
            let (top, low) = (byte >> 4, byte & 15);
            // Each kind of byte is every pair of its high and low halves.
            table[if high { top } else { low }] |= super::Seen::of(byte as u8).0;
            byte += 1;
        }
        table
    }

    #[inline(always)]
    fn find(bytes: [u8; 16]) -> u8 {
        any(kinds(bytes))
    }

    /// The bits of each byte.
    #[inline(always)]
    fn kinds(bytes: [u8; 16]) -> uint8x16_t {
        let bytes = load(&bytes);
        let low = look_up(&LOW, and(bytes, splat(15)));
        let high = look_up(&HIGH, high_halves(bytes));
        and(low, high)
    }

    /// The bits of all the bytes, which are appended.
    #[inline(always)]
    pub(super) fn push(out: &mut Vec<u8>, bytes: &[u8]) -> u8 {
        let len = bytes.len();
        super::reserve_feed(out, out.len() + len, 0);
        let at = out.len();
        let found = write(out.as_mut_ptr().wrapping_add(at), bytes);
        {
            // SAFETY: all `len` bytes behind the text are written, inside the room reserved.
            unsafe { out.set_len(at + len) };
        }
        found
    }

    /// The bits of all the bytes, which are copied over `room`.
    #[inline]
    pub(super) fn copy(room: &mut [u8], bytes: &[u8]) -> u8 {
        assert_eq!(room.len(), bytes.len(), "room for all");
        write(room.as_mut_ptr(), bytes)
    }

    /// Writes the bytes to `to`, where each caller has room for all of them.
    #[inline(always)]
    fn write(to: *mut u8, bytes: &[u8]) -> u8 {
        let len = bytes.len();
        if len > 16 {
            let last = len - 16;
            let (mut from, mut found) = (0, 0);
            // A chunk of many tokens asks what was found once, not every 16 bytes.
            if len >= 128 {
                let mut all = splat(0);
                while from + 64 <= last {
                    for from in [from, from + 16, from + 32, from + 48] {
                        let block = part::<16>(bytes, from);
                        all = or(all, kinds(block));
                        store(to, from, block, len);
                    }
                    from += 64;
                }
                found = any(all);
            }
            loop {
                let block = part::<16>(bytes, from);
                found |= find(block);
                store(to, from, block, len);
                if from == last {
                    break found;
                }
                from = last.min(from + 16);
            }
        } else if len >= 8 {
            // The first and the last bytes, which overlap or meet; so below too.
            let (first, last) = (part::<8>(bytes, 0), part::<8>(bytes, len - 8));
            store(to, 0, first, len);
            store(to, len - 8, last, len);
            find(pair(u64::from_le_bytes(first), u64::from_le_bytes(last)))
        } else if len >= 4 {
            let (first, last) = (part::<4>(bytes, 0), part::<4>(bytes, len - 4));
            store(to, 0, first, len);
            store(to, len - 4, last, len);
            let both =
                u64::from(u32::from_le_bytes(first)) | u64::from(u32::from_le_bytes(last)) << 32;
            find(pair(both, both))
        } else if len > 0 {
            let (first, middle, last) = (bytes[0], bytes[len / 2], bytes[len - 1]);
            store(to, 0, [first], len);
            store(to, len / 2, [middle], len);
            store(to, len - 1, [last], len);
            let all = u64::from(u32::from_le_bytes([first, middle, last, first]));
            find(pair(all | all << 32, all | all << 32))
        } else {
            0
        }
    }

    fn part<const N: usize>(bytes: &[u8], from: usize) -> [u8; N] {
        debug_assert!(from + N <= bytes.len());
        let from = bytes.as_ptr().wrapping_add(from).cast::<[u8; N]>();
        // SAFETY: each caller names `N` bytes inside `bytes`.
        unsafe { from.read_unaligned() }
    }
    /// Writes behind the text, into the room reserved for `len` bytes.
    #[inline(always)]
    fn store<const N: usize>(to: *mut u8, at: usize, part: [u8; N], len: usize) {
        debug_assert!(at + N <= len);
        let to = to.wrapping_add(at).cast::<[u8; N]>();
        // SAFETY: `at + N` is within the `len` bytes reserved at `to`.
        unsafe { to.write_unaligned(part) };
    }
    #[inline(always)]
    fn pair(first: u64, last: u64) -> [u8; 16] {
        (u128::from(first) | u128::from(last) << 64).to_le_bytes()
    }
    #[inline(always)]
    fn load(bytes: &[u8; 16]) -> uint8x16_t {
        // SAFETY: the array holds the sixteen bytes read.
        unsafe { vld1q_u8(bytes.as_ptr()) }
    }
    #[inline(always)]
    fn look_up(table: &[u8; 16], at: uint8x16_t) -> uint8x16_t {
        let table = load(table);
        // SAFETY: register-only NEON op; NEON is enabled for this build (module `cfg`).
        unsafe { vqtbl1q_u8(table, at) }
    }
    #[inline(always)]
    fn splat(byte: u8) -> uint8x16_t {
        // SAFETY: register-only NEON op; NEON is enabled for this build (module `cfg`).
        unsafe { vdupq_n_u8(byte) }
    }
    #[inline(always)]
    fn and(a: uint8x16_t, b: uint8x16_t) -> uint8x16_t {
        // SAFETY: register-only NEON op; NEON is enabled for this build (module `cfg`).
        unsafe { vandq_u8(a, b) }
    }
    #[inline(always)]
    fn or(a: uint8x16_t, b: uint8x16_t) -> uint8x16_t {
        // SAFETY: register-only NEON op; NEON is enabled for this build (module `cfg`).
        unsafe { vorrq_u8(a, b) }
    }
    #[inline(always)]
    fn high_halves(a: uint8x16_t) -> uint8x16_t {
        // SAFETY: register-only NEON op; NEON is enabled for this build (module `cfg`).
        unsafe { vshrq_n_u8::<4>(a) }
    }
    #[inline(always)]
    fn any(a: uint8x16_t) -> u8 {
        // SAFETY: register-only NEON op; NEON is enabled for this build (module `cfg`).
        if unsafe { vmaxvq_u8(a) } == 0 {
            return 0;
        }
        let mut all = [0; 16];
        // SAFETY: the array holds the sixteen bytes written.
        unsafe { vst1q_u8(all.as_mut_ptr(), a) };
        let all = u128::from_ne_bytes(all);
        let all = all as u64 | (all >> 64) as u64;
        let all = all | all >> 32;
        let all = all | all >> 16;
        (all | all >> 8) as u8
    }
}

#[cfg(test)]
mod tests {
    use super::{Seen, copy_seen, push_seen};
    use std::vec::Vec;

    #[test]
    fn a_token_is_appended_with_what_stands_in_it() {
        for len in (0..70).chain([127, 128, 144, 145, 200]) {
            let text: Vec<u8> = (0..len).map(|n| b'a' + n as u8 % 26).collect();
            for at in 0..len {
                for byte in 0..=255 {
                    let mut text = text.clone();
                    text[at] = byte;
                    let whole = [b"x", &text[..]].concat();
                    let mut out = b"x".to_vec();
                    let seen = Seen::of(byte);
                    assert_eq!(push_seen(&mut out, &text), seen, "{byte:#x} at {at}");
                    assert_eq!(out, whole);
                    let mut room = [0; 201];
                    assert_eq!(copy_seen(&mut room, &text), Some(seen));
                    assert_eq!((&room[..len], room[len]), (&text[..], 0));
                    assert_eq!(copy_seen(&mut room[..len - 1], &text), None);
                }
            }
        }
    }
}
