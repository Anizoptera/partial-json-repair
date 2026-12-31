//! Text of a host that keeps UTF-16, such as JavaScript, written as UTF-8. One character at a time took
//! about fifty instructions each; most text is a run of one kind, which eight units tell at once.

use alloc::{string::String, vec::Vec};
use core::mem::MaybeUninit;

/// No unit takes more. The two halves of a pair take four together.
const LONGEST: usize = 3;
/// Whole registers are stored, with zeros or nothing of worth behind the text.
const PAST: usize = 16;

/// Appends `units` as UTF-8 up to the first half of a pair that stands alone, or whose other half may
/// still come: how many were taken. Reserves the most they can take, so a caller hands over a long text
/// in pieces.
#[allow(unsafe_code, reason = "the length of what was written")]
pub fn push_utf16(out: &mut Vec<u8>, units: &[u16]) -> usize {
    out.reserve(LONGEST * units.len() + PAST);
    let (used, written) = convert(units, out.spare_capacity_mut());
    let len = out.len() + written;
    // SAFETY: `convert` wrote that many bytes behind the text, one after the other.
    unsafe { out.set_len(len) };
    used
}

/// [`push_utf16`] on text, which stays text: nobody has to check it again.
#[allow(
    unsafe_code,
    reason = "whole characters are appended to the bytes of a text"
)]
pub fn push_utf16_text(text: &mut String, units: &[u16]) -> usize {
    // SAFETY: `push_utf16` appends the characters that the units spell and nothing else.
    push_utf16(unsafe { text.as_mut_vec() }, units)
}

/// The ways to write eight units a processor has.
trait Eight: Copy {
    /// Writes them where each takes three bytes; `false`: one does not.
    fn three_each(self, units: &[u16; 8], to: &mut [MaybeUninit<u8>; 32]) -> bool;
}

/// How many units were taken, and how many bytes written from the start of `to`, which has room for
/// [`LONGEST`] a unit and [`PAST`].
#[inline(always)]
fn write<E: Eight>(eight: E, units: &[u16], to: &mut [MaybeUninit<u8>]) -> (usize, usize) {
    let (mut used, mut at) = (0, 0);
    while used < units.len() {
        let rest = &units[used..];
        if let Some(units) = rest.first_chunk::<64>()
            && units.iter().fold(0, |all, unit| all | unit) < 0x80
        {
            to[at..at + 64].write_copy_of_slice(&units.map(|unit| unit as u8));
            (used, at) = (used + 64, at + 64);
            continue;
        }
        let end = units.len().min(used + 64);
        while used < end {
            if let Some(units) = units[used..].first_chunk::<8>() {
                if units.iter().fold(0, |all, unit| all | unit) < 0x80 {
                    to[at..at + 8].write_copy_of_slice(&units.map(|unit| unit as u8));
                    (used, at) = (used + 8, at + 8);
                    continue;
                }
                if let Some(to) = to[at..].first_chunk_mut()
                    && eight.three_each(units, to)
                {
                    (used, at) = (used + 8, at + 24);
                    continue;
                }
            }
            for _ in 0..8 {
                let Some(&unit) = units.get(used) else {
                    break;
                };
                let (word, len) = match unit {
                    0..0x80 => (u32::from(unit), 1),
                    0x80..0x800 => (
                        0x80C0 | u32::from(unit >> 6) | u32::from(unit & 0x3F) << 8,
                        2,
                    ),
                    0xD800..0xE000 => {
                        let low = units.get(used + 1).map_or(0, |low| low ^ 0xDC00);
                        if unit >= 0xDC00 || low >= 0x400 || used + 1 == units.len() {
                            return (used, at);
                        }
                        let value = 0x10000 + (u32::from(unit & 0x3FF) << 10 | u32::from(low));
                        used += 1;
                        (
                            0x8080_80F0
                                | value >> 18
                                | (value >> 12 & 0x3F) << 8
                                | (value >> 6 & 0x3F) << 16
                                | (value & 0x3F) << 24,
                            4,
                        )
                    }
                    _ => (three(unit), 3),
                };
                to[at..at + 4].write_copy_of_slice(&word.to_le_bytes());
                (used, at) = (used + 1, at + len);
            }
        }
    }
    (used, at)
}

/// The three bytes of one unit, the first lowest.
#[inline(always)]
const fn three(unit: u16) -> u32 {
    let unit = unit as u32;
    0x0080_80E0 | unit >> 12 | (unit >> 6 & 0x3F) << 8 | (unit & 0x3F) << 16
}

#[inline]
fn convert(units: &[u16], to: &mut [MaybeUninit<u8>]) -> (usize, usize) {
    #[cfg(all(
        any(feature = "simd", feature = "simd-index"),
        target_arch = "aarch64",
        target_feature = "neon"
    ))]
    {
        write(neon::Neon, units, to)
    }
    #[cfg(not(all(
        any(feature = "simd", feature = "simd-index"),
        target_arch = "aarch64",
        target_feature = "neon"
    )))]
    {
        #[cfg(all(feature = "simd", feature = "std", target_arch = "x86_64"))]
        if let Some(done) = ssse3::convert(units, to) {
            return done;
        }
        write(Plain, units, to)
    }
}

/// Without vectors.
#[cfg(any(
    test,
    not(all(
        any(feature = "simd", feature = "simd-index"),
        target_arch = "aarch64",
        target_feature = "neon"
    ))
))]
#[derive(Clone, Copy)]
struct Plain;

#[cfg(any(
    test,
    not(all(
        any(feature = "simd", feature = "simd-index"),
        target_arch = "aarch64",
        target_feature = "neon"
    ))
))]
impl Eight for Plain {
    #[inline(always)]
    fn three_each(self, units: &[u16; 8], to: &mut [MaybeUninit<u8>; 32]) -> bool {
        if units
            .iter()
            .any(|&unit| unit < 0x800 || unit & 0xF800 == 0xD800)
        {
            return false;
        }
        for (nth, &unit) in units.iter().enumerate() {
            to[3 * nth..3 * nth + 4].write_copy_of_slice(&three(unit).to_le_bytes());
        }
        true
    }
}

#[cfg(all(
    any(feature = "simd", feature = "simd-index"),
    target_arch = "aarch64",
    target_feature = "neon"
))]
#[allow(
    unsafe_code,
    reason = "NEON on registers, a load and a store of whole arrays; the feature is enabled at compile time"
)]
mod neon {
    use core::arch::aarch64::{
        uint8x8x3_t, vand_u8, vandq_u16, vceqq_u16, vceqzq_u16, vdup_n_u8, vdupq_n_u16, vld1q_u16,
        vmaxvq_u16, vmovn_u16, vorr_u8, vorrq_u16, vshrn_n_u16, vshrq_n_u16, vst3_u8,
    };
    use core::mem::MaybeUninit;

    #[derive(Clone, Copy)]
    pub(super) struct Neon;

    impl super::Eight for Neon {
        #[inline(always)]
        #[allow(
            clippy::multiple_unsafe_ops_per_block,
            reason = "register-only operations of one conversion"
        )]
        fn three_each(self, units: &[u16; 8], to: &mut [MaybeUninit<u8>; 32]) -> bool {
            // SAFETY: the array holds the eight units read.
            let units = unsafe { vld1q_u16(units.as_ptr()) };
            // SAFETY: registers alone; NEON is enabled for this build (module `cfg`).
            let (other, bytes) = unsafe {
                let top = vandq_u16(units, vdupq_n_u16(0xF800));
                let half = vceqq_u16(top, vdupq_n_u16(0xD800));
                let six = vdup_n_u8(0x3F);
                let goes_on = vdup_n_u8(0x80);
                (
                    vmaxvq_u16(vorrq_u16(vceqzq_u16(top), half)),
                    uint8x8x3_t(
                        vorr_u8(vmovn_u16(vshrq_n_u16::<12>(units)), vdup_n_u8(0xE0)),
                        vorr_u8(vand_u8(vshrn_n_u16::<6>(units), six), goes_on),
                        vorr_u8(vand_u8(vmovn_u16(units), six), goes_on),
                    ),
                )
            };
            if other != 0 {
                return false;
            }
            // SAFETY: the array has room for the 24 bytes written.
            unsafe { vst3_u8(to.as_mut_ptr().cast(), bytes) };
            true
        }
    }
}

#[cfg(all(feature = "simd", feature = "std", target_arch = "x86_64"))]
#[allow(
    unsafe_code,
    reason = "SSSE3 on registers, once the CPU has said it has it, a load and stores of whole arrays"
)]
mod ssse3 {
    use core::arch::x86_64::{
        _mm_and_si128, _mm_cmpeq_epi16, _mm_loadu_si128, _mm_movemask_epi8, _mm_or_si128,
        _mm_set1_epi16, _mm_setr_epi8, _mm_setzero_si128, _mm_shuffle_epi8, _mm_slli_epi16,
        _mm_srli_epi16, _mm_storeu_si128, _mm_unpackhi_epi16, _mm_unpacklo_epi16,
    };
    use core::mem::MaybeUninit;

    /// `None`: this CPU cannot.
    #[inline]
    pub(super) fn convert(units: &[u16], to: &mut [MaybeUninit<u8>]) -> Option<(usize, usize)> {
        #[target_feature(enable = "ssse3")]
        fn write(units: &[u16], to: &mut [MaybeUninit<u8>]) -> (usize, usize) {
            super::write(Ssse3(()), units, to)
        }
        // SAFETY: the CPU has just been found to have it.
        std::is_x86_feature_detected!("ssse3").then(|| unsafe { write(units, to) })
    }

    /// Made in `convert` alone.
    #[derive(Clone, Copy)]
    struct Ssse3(());

    impl super::Eight for Ssse3 {
        #[inline(always)]
        fn three_each(self, units: &[u16; 8], to: &mut [MaybeUninit<u8>; 32]) -> bool {
            // SAFETY: only `convert` makes one, on a CPU with SSSE3.
            unsafe { three_each(units, to) }
        }
    }

    #[target_feature(enable = "ssse3")]
    #[inline]
    fn three_each(units: &[u16; 8], to: &mut [MaybeUninit<u8>; 32]) -> bool {
        // SAFETY: the array holds the sixteen bytes read, at any alignment.
        let units = unsafe { _mm_loadu_si128(units.as_ptr().cast()) };
        let top = _mm_and_si128(units, _mm_set1_epi16(0xF800_u16.cast_signed()));
        let half = _mm_cmpeq_epi16(top, _mm_set1_epi16(0xD800_u16.cast_signed()));
        let short = _mm_cmpeq_epi16(top, _mm_setzero_si128());
        if _mm_movemask_epi8(_mm_or_si128(half, short)) != 0 {
            return false;
        }
        let six = _mm_set1_epi16(0x3F);
        // The first two bytes of each, then the third with a zero behind it.
        let second = _mm_slli_epi16::<8>(_mm_and_si128(_mm_srli_epi16::<6>(units), six));
        let lead = _mm_or_si128(_mm_srli_epi16::<12>(units), second);
        let lead = _mm_or_si128(lead, _mm_set1_epi16(0x80E0_u16.cast_signed()));
        let third = _mm_or_si128(_mm_and_si128(units, six), _mm_set1_epi16(0x80));
        let no_zeros = _mm_setr_epi8(0, 1, 2, 4, 5, 6, 8, 9, 10, 12, 13, 14, -1, -1, -1, -1);
        let first = _mm_shuffle_epi8(_mm_unpacklo_epi16(lead, third), no_zeros);
        let last = _mm_shuffle_epi8(_mm_unpackhi_epi16(lead, third), no_zeros);
        let to: *mut MaybeUninit<u8> = to.as_mut_ptr();
        // SAFETY: the array has room for the sixteen bytes written.
        unsafe { _mm_storeu_si128(to.cast(), first) };
        // SAFETY: and for sixteen from the twelfth on.
        unsafe { _mm_storeu_si128(to.wrapping_add(12).cast(), last) };
        true
    }
}

#[cfg(test)]
mod tests {
    use super::{Plain, push_utf16, write};
    use crate::tests::thinned;
    use core::mem::MaybeUninit;
    use std::vec::Vec;

    /// Every kind of unit at every place around a register and a run, against the standard library.
    #[test]
    fn units_become_the_text_they_spell_up_to_a_lone_half() {
        let odd = [
            0x41, 0x7F, 0x80, 0x7FF, 0x800, 0x9FFF, 0xD7FF, 0xD800, 0xDBFF, 0xDC00, 0xDFFF, 0xE000,
            0xFFFF,
        ];
        for of in [0x61_u16, 0x416, 0x65E5] {
            for len in thinned((0..40).chain([63, 64, 65, 72, 130]), 11) {
                for at in thinned(0..len, 7) {
                    for first in thinned(odd.into_iter(), 5) {
                        for second in [of, 0xD83D, 0xDE42] {
                            let mut units = std::vec![of; len];
                            units[at] = first;
                            if at + 1 < len {
                                units[at + 1] = second;
                            }
                            check(&units);
                        }
                    }
                }
            }
        }
    }

    fn check(units: &[u16]) {
        let (mut text, mut used) = (std::string::String::from("x"), 0);
        for read in char::decode_utf16(units.iter().copied()) {
            let Ok(read) = read else {
                break;
            };
            text.push(read);
            used += read.len_utf16();
        }
        let mut out = b"x".to_vec();
        assert_eq!(push_utf16(&mut out, units), used, "{units:x?}");
        assert_eq!(out, text.as_bytes(), "{units:x?}");
        if units.len() < 100 {
            let mut plain: Vec<MaybeUninit<u8>> = std::vec![MaybeUninit::new(0); 400];
            assert_eq!(write(Plain, units, &mut plain), (used, text.len() - 1));
        }
    }
}
