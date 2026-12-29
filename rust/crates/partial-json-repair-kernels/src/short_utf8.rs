//! Whether text of a few bytes, such as one token of a model's reply, is UTF-8. `simdutf8` hands what is
//! shorter than its block to the byte loop of `std`, which spends ten instructions a byte on Chinese.
//!
//! Three tables together refuse two bytes that cannot stand side by side, then the lead two or three
//! bytes back says where a character must go on (Keiser and Lemire, "Validating UTF-8 In Less Than One
//! Instruction Per Byte", 2021).

use crate::short;

/// A bit for each way a byte cannot follow the one before it.
const CUT_SHORT: u8 = 1 << 0;
const NO_LEAD: u8 = 1 << 1;
const LONG_FORM_OF_3: u8 = 1 << 2;
const PAST_THE_LAST: u8 = 1 << 3;
const SURROGATE: u8 = 1 << 4;
const LONG_FORM_OF_2: u8 = 1 << 5;
/// A byte of 80 to 8F: behind F0 a long form, behind F5 or more past the last character.
const FOUR_BEFORE_90: u8 = 1 << 6;
/// Right where a lead further back asks for it, and only there.
const BOTH_GO_ON: u8 = 1 << 7;

/// By the high half of the first byte.
const FIRST_HIGH: [u8; 16] = {
    let three = CUT_SHORT | LONG_FORM_OF_3 | SURROGATE;
    let four = CUT_SHORT | PAST_THE_LAST | FOUR_BEFORE_90;
    let two = CUT_SHORT | LONG_FORM_OF_2;
    let (a, on) = (NO_LEAD, BOTH_GO_ON);
    [
        a, a, a, a, a, a, a, a, on, on, on, on, two, CUT_SHORT, three, four,
    ]
};
/// By the low half of the first byte.
const FIRST_LOW: [u8; 16] = {
    let any = CUT_SHORT | NO_LEAD | BOTH_GO_ON;
    let past = any | PAST_THE_LAST | FOUR_BEFORE_90;
    let mut table = [past; 16];
    table[0x0] = any | LONG_FORM_OF_2 | LONG_FORM_OF_3 | FOUR_BEFORE_90;
    table[0x1] = any | LONG_FORM_OF_2;
    table[0x2] = any;
    table[0x3] = any;
    table[0x4] = any | PAST_THE_LAST;
    table[0xD] = past | SURROGATE;
    table
};
/// By the high half of the second byte.
const SECOND_HIGH: [u8; 16] = {
    let goes_on = NO_LEAD | LONG_FORM_OF_2 | BOTH_GO_ON;
    let mut table = [CUT_SHORT; 16];
    table[0x8] = goes_on | LONG_FORM_OF_3 | FOUR_BEFORE_90;
    table[0x9] = goes_on | LONG_FORM_OF_3 | PAST_THE_LAST;
    table[0xA] = goes_on | SURROGATE | PAST_THE_LAST;
    table[0xB] = table[0xA];
    table
};

/// Sixteen bytes in a register.
trait Bytes: Copy {
    fn load(bytes: &[u8; 16]) -> Self;
    fn and(self, other: Self) -> Self;
    fn or(self, other: Self) -> Self;
    fn xor(self, other: Self) -> Self;
    /// What each byte exceeds `by` by, or zero.
    fn above(self, by: u8) -> Self;
    fn low_halves(self) -> Self;
    fn high_halves(self) -> Self;
    /// The entry of this table for each byte of `at`, which are below 16.
    fn look_up(self, at: Self) -> Self;
    /// For each byte the one `N` before it, `before` being the sixteen in front.
    fn back<const N: usize>(self, before: Self) -> Self;
    fn is_zero(self) -> bool;
}

#[inline(always)]
fn holds<V: Bytes>(bytes: &[u8]) -> bool {
    let (parts, rest) = bytes.as_chunks();
    // Behind the text stands at least one zero, which cuts short a character that lacks its end.
    let Some(rest) = short(rest) else {
        return false;
    };
    let zeros = V::load(&[0; 16]);
    let (mut before, mut wrong) = (zeros, zeros);
    let (first_high, first_low) = (V::load(&FIRST_HIGH), V::load(&FIRST_LOW));
    let (second_high, go_on) = (V::load(&SECOND_HIGH), V::load(&[BOTH_GO_ON; 16]));
    for part in parts.iter().chain([&rest]) {
        let part = V::load(part);
        let first = part.back::<1>(before);
        let pairs = first_high
            .look_up(first.high_halves())
            .and(first_low.look_up(first.low_halves()))
            .and(second_high.look_up(part.high_halves()));
        // Leads of three bytes or more, and of four, leave their top bit set.
        let third = part.back::<2>(before).above(0xE0 - 0x80);
        let fourth = part.back::<3>(before).above(0xF0 - 0x80);
        wrong = wrong.or(third.or(fourth).and(go_on).xor(pairs));
        before = part;
    }
    wrong.is_zero()
}

/// Whether `bytes` are UTF-8.
#[inline]
pub(crate) fn is_text(bytes: &[u8]) -> bool {
    #[cfg(all(
        any(feature = "simd", feature = "simd-index"),
        target_arch = "aarch64",
        target_feature = "neon"
    ))]
    {
        holds::<neon::Register>(bytes)
    }
    #[cfg(not(all(
        any(feature = "simd", feature = "simd-index"),
        target_arch = "aarch64",
        target_feature = "neon"
    )))]
    {
        #[cfg(all(feature = "simd", feature = "std", target_arch = "x86_64"))]
        if let Some(verdict) = ssse3::is_text(bytes) {
            return verdict;
        }
        core::str::from_utf8(bytes).is_ok()
    }
}

#[cfg(all(
    any(feature = "simd", feature = "simd-index"),
    target_arch = "aarch64",
    target_feature = "neon"
))]
#[allow(
    unsafe_code,
    reason = "NEON on registers, and loads of whole arrays; the feature is enabled at compile time"
)]
mod neon {
    use core::arch::aarch64::{
        uint8x16_t, vandq_u8, vdupq_n_u8, veorq_u8, vextq_u8, vld1q_u8, vmaxvq_u8, vorrq_u8,
        vqsubq_u8, vqtbl1q_u8, vshrq_n_u8,
    };

    #[derive(Clone, Copy)]
    pub(super) struct Register(uint8x16_t);

    impl super::Bytes for Register {
        #[inline(always)]
        fn load(bytes: &[u8; 16]) -> Self {
            // SAFETY: the array holds the sixteen bytes read, at any alignment.
            Self(unsafe { vld1q_u8(bytes.as_ptr()) })
        }
        #[inline(always)]
        fn and(self, other: Self) -> Self {
            // SAFETY: registers alone.
            Self(unsafe { vandq_u8(self.0, other.0) })
        }
        #[inline(always)]
        fn or(self, other: Self) -> Self {
            // SAFETY: registers alone.
            Self(unsafe { vorrq_u8(self.0, other.0) })
        }
        #[inline(always)]
        fn xor(self, other: Self) -> Self {
            // SAFETY: registers alone.
            Self(unsafe { veorq_u8(self.0, other.0) })
        }
        #[inline(always)]
        fn above(self, by: u8) -> Self {
            // SAFETY: registers alone.
            let by = unsafe { vdupq_n_u8(by) };
            // SAFETY: registers alone.
            Self(unsafe { vqsubq_u8(self.0, by) })
        }
        #[inline(always)]
        fn low_halves(self) -> Self {
            // SAFETY: registers alone.
            self.and(Self(unsafe { vdupq_n_u8(15) }))
        }
        #[inline(always)]
        fn high_halves(self) -> Self {
            // SAFETY: registers alone.
            Self(unsafe { vshrq_n_u8::<4>(self.0) })
        }
        #[inline(always)]
        fn look_up(self, at: Self) -> Self {
            // SAFETY: registers alone.
            Self(unsafe { vqtbl1q_u8(self.0, at.0) })
        }
        #[inline(always)]
        fn back<const N: usize>(self, before: Self) -> Self {
            let (before, own) = (before.0, self.0);
            Self(match N {
                // SAFETY: registers alone.
                1 => unsafe { vextq_u8::<15>(before, own) },
                // SAFETY: registers alone.
                2 => unsafe { vextq_u8::<14>(before, own) },
                // SAFETY: registers alone.
                _ => unsafe { vextq_u8::<13>(before, own) },
            })
        }
        #[inline(always)]
        fn is_zero(self) -> bool {
            // SAFETY: registers alone.
            unsafe { vmaxvq_u8(self.0) == 0 }
        }
    }
}

#[cfg(all(feature = "simd", feature = "std", target_arch = "x86_64"))]
#[allow(
    unsafe_code,
    reason = "SSSE3 on registers, once the CPU has said it has it, and loads of whole arrays"
)]
mod ssse3 {
    use core::arch::x86_64::{
        __m128i, _mm_alignr_epi8, _mm_and_si128, _mm_cmpeq_epi8, _mm_loadu_si128,
        _mm_movemask_epi8, _mm_or_si128, _mm_set1_epi8, _mm_shuffle_epi8, _mm_srli_epi16,
        _mm_subs_epu8, _mm_xor_si128,
    };

    /// `None`: this CPU cannot say.
    #[inline]
    pub(super) fn is_text(bytes: &[u8]) -> Option<bool> {
        #[target_feature(enable = "ssse3")]
        fn holds(bytes: &[u8]) -> bool {
            super::holds::<Register>(bytes)
        }
        // SAFETY: the CPU has just been found to have it.
        std::is_x86_feature_detected!("ssse3").then(|| unsafe { holds(bytes) })
    }

    /// Made in `holds` alone.
    #[derive(Clone, Copy)]
    struct Register(__m128i);

    impl super::Bytes for Register {
        #[inline(always)]
        fn load(bytes: &[u8; 16]) -> Self {
            // SAFETY: the array holds the sixteen bytes read, at any alignment.
            Self(unsafe { _mm_loadu_si128(bytes.as_ptr().cast()) })
        }
        #[inline(always)]
        fn and(self, other: Self) -> Self {
            // SAFETY: SSE2, which every x86_64 CPU has.
            Self(unsafe { _mm_and_si128(self.0, other.0) })
        }
        #[inline(always)]
        fn or(self, other: Self) -> Self {
            // SAFETY: SSE2, which every x86_64 CPU has.
            Self(unsafe { _mm_or_si128(self.0, other.0) })
        }
        #[inline(always)]
        fn xor(self, other: Self) -> Self {
            // SAFETY: SSE2, which every x86_64 CPU has.
            Self(unsafe { _mm_xor_si128(self.0, other.0) })
        }
        #[inline(always)]
        fn above(self, by: u8) -> Self {
            // SAFETY: SSE2, which every x86_64 CPU has.
            let by = unsafe { _mm_set1_epi8(by.cast_signed()) };
            // SAFETY: SSE2, which every x86_64 CPU has.
            Self(unsafe { _mm_subs_epu8(self.0, by) })
        }
        #[inline(always)]
        fn low_halves(self) -> Self {
            // SAFETY: SSE2, which every x86_64 CPU has.
            self.and(Self(unsafe { _mm_set1_epi8(15) }))
        }
        #[inline(always)]
        fn high_halves(self) -> Self {
            // SAFETY: SSE2, which every x86_64 CPU has.
            Self(unsafe { _mm_srli_epi16::<4>(self.0) }).low_halves()
        }
        #[inline(always)]
        fn look_up(self, at: Self) -> Self {
            // SAFETY: only `holds` makes a register, on a CPU with SSSE3.
            Self(unsafe { _mm_shuffle_epi8(self.0, at.0) })
        }
        #[inline(always)]
        fn back<const N: usize>(self, before: Self) -> Self {
            let (before, own) = (before.0, self.0);
            Self(match N {
                // SAFETY: only `holds` makes a register, on a CPU with SSSE3.
                1 => unsafe { _mm_alignr_epi8::<15>(own, before) },
                // SAFETY: only `holds` makes a register, on a CPU with SSSE3.
                2 => unsafe { _mm_alignr_epi8::<14>(own, before) },
                // SAFETY: only `holds` makes a register, on a CPU with SSSE3.
                _ => unsafe { _mm_alignr_epi8::<13>(own, before) },
            })
        }
        #[inline(always)]
        fn is_zero(self) -> bool {
            // SAFETY: SSE2, which every x86_64 CPU has.
            let zeros = unsafe { _mm_cmpeq_epi8(self.0, self.xor(self).0) };
            // SAFETY: SSE2, which every x86_64 CPU has.
            unsafe { _mm_movemask_epi8(zeros) == 0xFFFF }
        }
    }
}
