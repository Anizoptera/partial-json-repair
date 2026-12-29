//! Convert radix integers without rounding their source digits through floating point.

use alloc::{string::String, vec::Vec};
use core::fmt::Write;

use crate::chars::digit_value;

// Each limb fits u32, and multiplying it by any u32 radix plus a carry fits u64.
const BASE: u64 = 1_000_000_000;

struct Digit {
    place: usize,
    carry: u64,
    radix: u32,
}

/// Keep the carry cursor so one source digit cannot hide an expanding integer walk.
pub(crate) struct RadixDecimal {
    places: Vec<u32>,
    digit: Option<Digit>,
    written: usize,
}

impl RadixDecimal {
    pub(crate) fn new() -> Self {
        Self {
            places: Vec::new(),
            digit: None,
            written: 0,
        }
    }

    pub(crate) fn append_digit(
        &mut self,
        digit: u32,
        radix: u32,
        mut work: impl FnMut() -> bool,
    ) -> bool {
        if self.digit.is_none() {
            if !work() {
                return false;
            }
            self.digit = Some(Digit {
                place: 0,
                carry: u64::from(digit),
                radix,
            });
        }
        while let Some(digit) = &mut self.digit {
            if digit.place < self.places.len() {
                if !work() {
                    return false;
                }
                let value =
                    u64::from(self.places[digit.place]) * u64::from(digit.radix) + digit.carry;
                self.places[digit.place] = (value % BASE) as u32;
                digit.carry = value / BASE;
                digit.place += 1;
            } else if digit.carry != 0 {
                if !work() {
                    return false;
                }
                self.places.push((digit.carry % BASE) as u32);
                digit.carry /= BASE;
                digit.place += 1;
            } else {
                self.digit = None;
            }
        }
        true
    }

    // Reject unavailable exact output before allocating it beyond a caller's retained bound.

    // Writing starts only after the last source digit; the caller owns the growing output.
    pub(crate) fn write(&mut self, out: &mut String, mut work: impl FnMut() -> bool) -> bool {
        if self.places.is_empty() {
            if self.written == 0 {
                if !work() {
                    return false;
                }
                out.push('0');
                self.written = 1;
            }
            return true;
        }
        while self.written < self.places.len() {
            if !work() {
                return false;
            }
            let place = self.places[self.places.len() - self.written - 1];
            // Formatting primitive digits into String cannot return fmt::Error; each limb
            // writes at most nine digits without allocating an intermediate string.
            let _ = if self.written == 0 {
                write!(out, "{place}")
            } else {
                write!(out, "{place:09}")
            };
            self.written += 1;
        }
        true
    }
}
/// Appends the decimal digits of a base-`radix` integer, exactly however long it is.
///
/// Integer multiply-and-carry avoids rounding values such as `0xffffffffffffffff` through a double.
/// The direct and cooperative readers share the same accumulator and output order.
pub(super) fn to_decimal(digits: &[u8], radix: u32, out: &mut String) {
    let mut decimal = RadixDecimal::new();
    for &d in digits {
        // The direct path never exhausts work; no second arithmetic implementation is needed.
        decimal.append_digit(digit_value(u32::from(d)), radix, || true);
    }
    decimal.write(out, || true);
}

#[cfg(test)]
mod tests {
    use alloc::{
        format,
        string::{String, ToString},
    };

    #[test]
    fn radix_accumulation_matches_integer_values_across_decimal_limbs() {
        // Standard integer formatting is independent of this accumulator; route agreement alone
        // cannot expose arithmetic shared by the direct and cooperative readers.
        for value in [
            0,
            1,
            999_999_999,
            1_000_000_000,
            1_000_000_001,
            u128::from(u64::MAX),
            u128::MAX,
        ] {
            for radix in [2, 8, 16] {
                let source = match radix {
                    2 => format!("{value:b}"),
                    8 => format!("{value:o}"),
                    _ => format!("{value:x}"),
                };
                let mut decimal = String::new();
                super::to_decimal(source.as_bytes(), radix, &mut decimal);
                assert_eq!(decimal, value.to_string());
            }
        }
    }
}
