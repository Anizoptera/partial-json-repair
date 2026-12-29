//! The digits a number goes on with, up to sixteen, read together instead of one per step.

/// The number spelled by the digits `text` starts with, and how many there are.
///
/// Its cost does not depend on their count: about 25 instructions under NEON, where a loop pays five
/// per digit. So ask it only where several more digits are known to follow.
#[must_use]
#[inline(always)]
pub fn leading_digits(text: &[u8; 16]) -> (u64, usize) {
    #[cfg(all(
        any(feature = "simd", feature = "simd-index"),
        target_arch = "aarch64",
        target_feature = "neon"
    ))]
    {
        neon::leading_digits(text)
    }
    #[cfg(not(all(
        any(feature = "simd", feature = "simd-index"),
        target_arch = "aarch64",
        target_feature = "neon"
    )))]
    {
        by_words(text)
    }
}

/// The powers of ten that move a number past `count` more digits.
pub const TEN_TO: [u64; 17] = {
    let mut powers = [1; 17];
    let mut at = 1;
    while at < powers.len() {
        powers[at] = powers[at - 1] * 10;
        at += 1;
    }
    powers
};

/// Digit values and stop bits in a little-endian word. Only the first stop is exact.
#[must_use]
#[inline(always)]
pub const fn digit_prefix(word: u64) -> (u64, u64) {
    // XOR maps digits to 0..9. Adding 0x76 sets bit 7 from 10 through 127.
    // Larger bytes already have that bit set. Only a non-digit can carry
    // into the next byte, so the first stop is exact even for non-ASCII.
    let values = word ^ 0x3030_3030_3030_3030;
    let stops = (values.wrapping_add(0x7676_7676_7676_7676) | values) & 0x8080_8080_8080_8080;
    (values, stops)
}

/// The number eight digit values spell, the first in the lowest byte (simdjson's three multiplies).
#[must_use]
#[inline(always)]
pub const fn eight_digits(values: u64) -> u64 {
    const MASK: u64 = 0x0000_00FF_0000_00FF;
    let pairs = values.wrapping_mul(10).wrapping_add(values >> 8);
    (pairs & MASK)
        .wrapping_mul(0x000F_4240_0000_0064)
        .wrapping_add(((pairs >> 16) & MASK).wrapping_mul(0x0000_2710_0000_0001))
        >> 32
}

/// [`leading_digits`] eight at a time in a plain register: every CPU without its own kernel, and the
/// reference the others must equal.
#[cfg(any(
    test,
    not(all(
        any(feature = "simd", feature = "simd-index"),
        target_arch = "aarch64",
        target_feature = "neon"
    ))
))]
#[inline(always)]
pub(crate) fn by_words(text: &[u8; 16]) -> (u64, usize) {
    let words = text.as_chunks::<8>().0;
    let word = |at: usize| digit_prefix(u64::from_le_bytes(words[at]));
    // Fewer than eight digits move to the top of the word, where the zeros below read as leading ones.
    let part = |values: u64, stops: u64| {
        let count = (stops.trailing_zeros() / 8) as usize;
        match count {
            0 => (0, 0),
            _ => (eight_digits(values << (64 - 8 * count)), count),
        }
    };
    let (values, stops) = word(0);
    if stops != 0 {
        return part(values, stops);
    }
    let first = eight_digits(values);
    let (values, stops) = word(1);
    let (rest, count) = if stops == 0 {
        (eight_digits(values), 8)
    } else {
        part(values, stops)
    };
    (first * TEN_TO[count] + rest, 8 + count)
}

#[cfg(all(
    any(feature = "simd", feature = "simd-index"),
    target_arch = "aarch64",
    target_feature = "neon"
))]
#[allow(
    unsafe_code,
    reason = "NEON intrinsics; the feature is enabled at compile time"
)]
mod neon {
    use core::arch::aarch64::{
        vcgtq_u8, vdupq_n_u8, vget_lane_u64, vgetq_lane_u64, vld1q_u8, vld1q_u16, vld1q_u32,
        vmulq_u8, vmulq_u16, vmulq_u32, vpaddlq_u8, vpaddlq_u16, vpaddlq_u32, vqtbl1q_u8,
        vreinterpret_u64_u8, vreinterpretq_u16_u8, vshrn_n_u16, vsubq_u8,
    };

    /// One place for every constant, so one address serves all of them.
    #[repr(C, align(16))]
    struct Constants {
        tens: [u8; 16],
        hundreds: [u16; 8],
        ten_thousands: [u32; 4],
        /// Sixteen places from `count` on move `count` digits to the end of a vector. A place no
        /// vector has reads as 0, which stands there as a leading zero.
        places: [u8; 32],
    }

    static CONSTANTS: Constants = Constants {
        tens: [10, 1, 10, 1, 10, 1, 10, 1, 10, 1, 10, 1, 10, 1, 10, 1],
        hundreds: [100, 1, 100, 1, 100, 1, 100, 1],
        ten_thousands: [10_000, 1, 10_000, 1],
        places: {
            let mut places = [0xff; 32];
            let mut at = 0;
            while at < 16 {
                places[16 + at] = at as u8;
                at += 1;
            }
            places
        },
    };

    #[inline(always)]
    #[expect(
        clippy::multiple_unsafe_ops_per_block,
        reason = "a function with `target_feature` is not inlined, and a call costs as much as the work"
    )]
    pub(super) fn leading_digits(text: &[u8; 16]) -> (u64, usize) {
        let c = &CONSTANTS;
        // SAFETY: NEON is enabled for this build (module `cfg`). The loads read whole arrays, and
        // sixteen places from `count`, which is at most 16, out of 32.
        unsafe {
            let values = vsubq_u8(vld1q_u8(text.as_ptr()), vdupq_n_u8(b'0'));
            // Four bits per byte, set where no digit stands.
            let others = vreinterpretq_u16_u8(vcgtq_u8(values, vdupq_n_u8(9)));
            let others = vget_lane_u64::<0>(vreinterpret_u64_u8(vshrn_n_u16::<4>(others)));
            let count = (others.trailing_zeros() / 4) as usize;
            let values = vqtbl1q_u8(values, vld1q_u8(c.places.as_ptr().add(count)));
            // Neighbours join: 16 digits, 8 pairs, 4 fours, 2 eights. A pair is at most 99 and fits
            // a byte.
            let pairs = vpaddlq_u8(vmulq_u8(values, vld1q_u8(c.tens.as_ptr())));
            let fours = vpaddlq_u16(vmulq_u16(pairs, vld1q_u16(c.hundreds.as_ptr())));
            let eights = vpaddlq_u32(vmulq_u32(fours, vld1q_u32(c.ten_thousands.as_ptr())));
            let number = vgetq_lane_u64::<0>(eights) * 100_000_000 + vgetq_lane_u64::<1>(eights);
            (number, count)
        }
    }
}
