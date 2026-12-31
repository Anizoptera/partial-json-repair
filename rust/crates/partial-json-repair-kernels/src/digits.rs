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

/// The number a token of at most eight bytes spells: most integers, and the short fractions of measured
/// things. `first` starts with the token, which JSON's grammar allows and which has no sign. `None`: it has
/// an exponent.
///
/// The length is known, so the token goes to the top of one word, and what stands before the point moves up
/// by a byte over it. Nothing asks whether there is a point, or where: in a list of mixed numbers a branch
/// on that guesses wrong every other time, and one wrong guess costs more than all of this.
#[must_use]
#[inline(always)]
pub fn short_number(first: &[u8; 8], len: usize) -> Option<f64> {
    /// By how many digits stand behind the point. Eight of them says there is none.
    const TENS: [f64; 9] = [1e0, 1e1, 1e2, 1e3, 1e4, 1e5, 1e6, 1e7, 1e0];
    const EVERY: u64 = 0x0101_0101_0101_0101;
    debug_assert!((1..=8).contains(&len) && is_plain_json(&first[..len]));
    let token = u64::from_le_bytes(*first) << (64 - 8 * len as u32);
    // Only a letter has this bit, and without one all that is no digit is the point.
    if token & (0x40 * EVERY) != 0 {
        return None;
    }
    // Of digits and the point only the point lacks this bit; so does what stands below the token.
    let digits = (token >> 4) & EVERY;
    let used = u64::MAX << (64 - 8 * len as u32);
    let point = !digits & EVERY & used;
    // All bytes before the point, or all there are.
    let before = point.wrapping_sub(1);
    let up = 8 * u32::from(point != 0);
    let values = token & (0x0f * EVERY);
    let digits = ((values & before) << up) | (values & !before & !(point * 0xff));
    let places = (point.leading_zeros() / 8) as usize;
    // Both are exact, so this is the nearest double.
    Some(f64::from(eight_digits(digits) as u32) / TENS[places])
}

/// Whether `token` is a number JSON's grammar allows, but for its sign and what stands behind an `e`.
fn is_plain_json(token: &[u8]) -> bool {
    let (plain, exponent) = match token.iter().position(|byte| byte | 0x20 == b'e') {
        Some(at) => (&token[..at], true),
        None => (token, false),
    };
    let mut parts = plain.split(|&byte| byte == b'.');
    let whole = parts.next().unwrap_or_default();
    let digits = |part: &[u8]| !part.is_empty() && part.iter().all(u8::is_ascii_digit);
    // A window can cut a token whose end is no concern of it.
    (digits(whole) && (whole[0] != b'0' || whole.len() == 1) || exponent && whole.is_empty())
        && parts.next().is_none_or(digits)
        && parts.next().is_none()
}

/// The digits of a token of at most twenty bytes at the end of `window`, and how many of them stand behind
/// its point. It has no sign, and JSON's grammar allows it. `None`: it has an exponent, or twenty digits.
///
/// As in [`short_number`] the known length saves the search for each end, and one step takes out the point,
/// so the digits before and behind it are put together at once.
#[cfg(all(
    any(feature = "simd", feature = "simd-index"),
    target_arch = "aarch64",
    target_feature = "neon"
))]
#[must_use]
#[inline(always)]
pub fn token_digits(window: &[u8; 32], len: usize) -> Option<(u64, usize)> {
    debug_assert!((2..=20).contains(&len) && is_plain_json(&window[32 - len..]));
    neon::token_digits(window, len)
}

/// The double nearest to `digits`, nineteen at most, with a point before the last `places` of them. `None`:
/// two doubles are too close to call.
///
/// Doubles alone decide it, in half the instructions of the usual way over 128-bit products, and whatever the
/// number of digits, so no branch has to foresee that.
#[cfg(all(
    any(feature = "simd", feature = "simd-index"),
    target_arch = "aarch64",
    target_feature = "neon"
))]
#[must_use]
#[inline(always)]
pub fn nearest_double(digits: u64, places: usize) -> Option<f64> {
    neon::nearest_double(digits, places)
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
        vandq_u8, vbslq_u8, vceqq_u8, vcgtq_u8, vdup_n_f64, vdupq_n_u8, vextq_u8, vfma_f64,
        vfms_f64, vget_lane_f64, vget_lane_u64, vgetq_lane_u32, vgetq_lane_u64, vld1q_u8,
        vld1q_u8_x2, vld1q_u16, vld1q_u32, vmaxq_u8, vmaxvq_u8, vmulq_u8, vmulq_u16, vmulq_u32,
        vpaddlq_u8, vpaddlq_u16, vpaddlq_u32, vqtbl1q_u8, vreinterpret_u64_u8,
        vreinterpretq_u16_u8, vreinterpretq_u32_u8, vshrn_n_u16, vsubq_u8,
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

    /// From `32 - n` on, thirty-two bytes that are set from the `n`th before their end on.
    static LAST: [u8; 64] = {
        let mut last = [0xff; 64];
        let mut at = 0;
        while at < 32 {
            last[at] = 0;
            at += 1;
        }
        last
    };

    #[inline(always)]
    #[expect(
        clippy::multiple_unsafe_ops_per_block,
        reason = "as for `leading_digits`"
    )]
    pub(super) fn token_digits(window: &[u8; 32], len: usize) -> Option<(u64, usize)> {
        let c = &CONSTANTS;
        // SAFETY: NEON is enabled for this build (module `cfg`). The loads read whole arrays, and
        // thirty-two bytes from a place that is at most 32, out of 64.
        unsafe {
            let last = |n: usize| vld1q_u8_x2(LAST.as_ptr().add(n & 63));
            let zero = vdupq_n_u8(b'0');
            let (text, token) = (vld1q_u8_x2(window.as_ptr()), last(len));
            let high = vandq_u8(vsubq_u8(text.0, zero), token.0);
            let low = vandq_u8(vsubq_u8(text.1, zero), token.1);
            // Four bits per byte, set where the point stands.
            let point = |values| {
                let points = vceqq_u8(values, vdupq_n_u8(b'.'.wrapping_sub(b'0')));
                let points = vshrn_n_u16::<4>(vreinterpretq_u16_u8(points));
                u128::from(vget_lane_u64::<0>(vreinterpret_u64_u8(points)))
            };
            // Thirty-two says there is none, and then every byte stays where it is.
            let places = ((point(low) << 64 | point(high)).leading_zeros() / 4) as usize;
            let stay = last(places);
            let none = vdupq_n_u8(0);
            let high_up = vextq_u8::<15>(none, high);
            let low_up = vextq_u8::<15>(high, low);
            let high = vbslq_u8(stay.0, high, high_up);
            let low = vbslq_u8(stay.1, low, low_up);
            // The letter and sign of an exponent still stand here.
            if vmaxvq_u8(vmaxq_u8(high, low)) > 9 || (places == 32 && len > 19) {
                return None;
            }
            let pairs = vpaddlq_u8(vmulq_u8(low, vld1q_u8(c.tens.as_ptr())));
            let fours = vpaddlq_u16(vmulq_u16(pairs, vld1q_u16(c.hundreds.as_ptr())));
            let eights = vpaddlq_u32(vmulq_u32(fours, vld1q_u32(c.ten_thousands.as_ptr())));
            let low = vgetq_lane_u64::<0>(eights) * 100_000_000 + vgetq_lane_u64::<1>(eights);
            // The first of more than sixteen digits, four at most.
            let four = u64::from(vgetq_lane_u32::<3>(vreinterpretq_u32_u8(high)));
            let pairs = four * 10 + (four >> 8);
            let high = (pairs & 0xff) * 100 + (pairs >> 16 & 0xff);
            Some((high * 10_000_000_000_000_000 + low, places & 31))
        }
    }

    /// Each power of ten that is a double, beside the double nearest to its inverse.
    static POWERS: [(f64, f64); 20] = {
        let mut powers = [(1.0, 1.0); 20];
        let (mut at, mut power) = (1, 1_u64);
        while at < powers.len() {
            power *= 10;
            // Five to the 19th power has 45 bits, so this is exact.
            powers[at] = (power as f64, 1.0 / power as f64);
            at += 1;
        }
        powers
    };

    /// A guess `near`, and what it leaves over, which one fused step gives exactly: guess and power have
    /// no more bits together than the difference can hold. So the number is `near` plus a small `rest`
    /// known to 2^-50 of itself. Taken a little too large and a little too small, and rounded once each,
    /// the two sums enclose it. Where both are the same double, that double is the nearest.
    #[inline(always)]
    #[expect(
        clippy::multiple_unsafe_ops_per_block,
        clippy::cast_precision_loss,
        clippy::cast_possible_truncation,
        clippy::cast_possible_wrap,
        clippy::float_cmp,
        reason = "one computation; the loss is what `lost` holds, at most 2^11 either way; equal doubles are the point"
    )]
    pub(super) fn nearest_double(digits: u64, places: usize) -> Option<f64> {
        const WIDER: f64 = 1.0 + 1.0 / (1_u64 << 48) as f64;
        const NARROWER: f64 = 1.0 - 1.0 / (1_u64 << 48) as f64;
        let &(power, inverse) = POWERS.get(places)?;
        // Twenty digits could round to 2^64, which does not come back.
        debug_assert!(digits < 10_000_000_000_000_000_000, "nineteen digits");
        let whole = digits as f64;
        let lost = digits.wrapping_sub(whole as u64) as i64 as f64;
        let near = whole * inverse;
        // SAFETY: NEON is enabled for this build (module `cfg`), and these work on registers alone.
        unsafe {
            let one = |double: f64| vdup_n_f64(double);
            let left = vget_lane_f64::<0>(vfms_f64(one(whole), one(near), one(power)));
            let rest = (left + lost) * inverse;
            let above = vget_lane_f64::<0>(vfma_f64(one(near), one(rest), one(WIDER)));
            let below = vget_lane_f64::<0>(vfma_f64(one(near), one(rest), one(NARROWER)));
            (above == below).then_some(above)
        }
    }
}
