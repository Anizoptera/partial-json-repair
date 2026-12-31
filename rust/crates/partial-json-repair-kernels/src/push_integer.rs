//! Integers as text.

use alloc::string::String;

/// Writes `magnitude` behind `out`, behind a minus sign if `negative`.
///
/// Eight digits come out of three multiplies, and the zeros before the first one are shifted out, so a
/// number of up to eight digits takes no branch on its length.
#[inline]
pub fn push_integer(out: &mut String, negative: bool, magnitude: u64) {
    const EIGHT: u64 = 100_000_000;
    if out.capacity() == 0 {
        // To grow what holds nothing costs more than to make it.
        *out = String::with_capacity(24);
    } else {
        out.reserve(24);
    }
    if negative {
        out.push('-');
    }
    if magnitude < EIGHT {
        return push_first(out, magnitude);
    }
    let (rest, last) = (magnitude / EIGHT, magnitude % EIGHT);
    if rest < EIGHT {
        push_first(out, rest);
    } else {
        push_first(out, rest / EIGHT);
        push_ascii(out, eight(rest % EIGHT) | ZEROS);
    }
    push_ascii(out, eight(last) | ZEROS);
}

/// Eight characters `0`.
const ZEROS: u64 = 0x3030_3030_3030_3030;

/// The digits of `number`, which has eight at most, without zeros before the first.
#[inline]
fn push_first(out: &mut String, number: u64) {
    let digits = eight(number);
    // Zero has one digit too.
    let zeros = (digits | 1 << 56).trailing_zeros() & !7;
    let len = out.len() + 8 - zeros as usize / 8;
    push_ascii(out, (digits | ZEROS) >> zeros);
    out.truncate(len);
}

/// The values of the eight digits of `number`, the first in the lowest byte.
#[inline]
const fn eight(number: u64) -> u64 {
    debug_assert!(number < 100_000_000);
    // Each step parts every lane in two of half the width: four digits each, two, one.
    let four = (number / 10_000) | ((number % 10_000) << 32);
    let hundreds = ((four * 10_486) >> 20) & 0x0000_007F_0000_007F;
    let two = hundreds | ((four - hundreds * 100) << 16);
    let tens = ((two * 103) >> 10) & 0x000F_000F_000F_000F;
    tens | ((two - tens * 10) << 8)
}

/// Writes the eight characters of `word`, the first in its lowest byte.
#[inline]
#[allow(unsafe_code, reason = "text of ASCII bytes")]
fn push_ascii(out: &mut String, word: u64) {
    debug_assert!(word & 0x8080_8080_8080_8080 == 0);
    let bytes = word.to_le_bytes();
    // SAFETY: the callers put digits and zero bytes in, all of them ASCII.
    out.push_str(unsafe { core::str::from_utf8_unchecked(&bytes) });
}

#[test]
fn every_length_of_an_integer_is_written_as_the_standard_library_does() {
    let mut numbers: alloc::vec::Vec<u64> = (0..20_000).collect();
    // Around each power of ten and of two, where a digit is won and a lane is full.
    let powers = (0..20).map(|n| 10_u64.pow(n));
    for power in powers.chain((0..64).map(|n| 1 << n)) {
        numbers.extend([power - 1, power, power.saturating_add(1), power / 3 * 2]);
    }
    numbers.extend([99_999_999, 9_999_999_999_999_999, u64::MAX, u64::MAX - 1]);
    let mut state = 7_u64;
    for _ in 0..20_000 {
        state = state.wrapping_mul(0x5851_F42D_4C95_7F2D).wrapping_add(1);
        numbers.push(state >> (state >> 58));
    }
    for number in crate::tests::thinned(numbers.into_iter(), 211) {
        for sign in ["", "-"] {
            let mut out = String::from("é");
            push_integer(&mut out, !sign.is_empty(), number);
            assert_eq!(out, alloc::format!("é{sign}{number}"));
        }
    }
}
