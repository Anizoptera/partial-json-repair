//! A number as its digits and a power of ten, which tell both its double and whether that loses anything.

use partial_json_repair_kernels::{TEN_TO, leading_digits};

use super::read::NumberRead;

/// A number of at most nineteen digits as JSON spells it: `digits` times ten to `scale`.
#[derive(Clone, Copy)]
pub(crate) struct Scaled {
    pub(crate) digits: u64,
    pub(crate) scale: i32,
    pub(crate) negative: bool,
}

impl Scaled {
    /// What the integer `digits` reads as.
    #[inline(always)]
    #[expect(
        clippy::cast_precision_loss,
        reason = "a double holds it, as was asked"
    )]
    pub(crate) fn whole(digits: u64, negative: bool) -> NumberRead {
        // The twos in it cost a double nothing.
        if digits >= 1 << 53 && digits >> digits.trailing_zeros() >= 1 << 53 {
            return NumberRead::whole(digits, negative);
        }
        let double = digits as f64;
        NumberRead::double(if negative { -double } else { double })
    }

    /// `digits` times ten to `scale`, for [`Self::holds`] alone.
    #[inline(always)]
    pub(crate) fn with_exponent(digits: u64, scale: i32) -> Self {
        Self {
            digits,
            scale,
            negative: false,
        }
    }

    /// The number of `len` bytes `from` starts with. `None`: it has more digits, or it is no plain spelling.
    ///
    /// Text behind the number spares a step for each of its last digits.
    #[inline(always)]
    pub(crate) fn read(from: &[u8], len: usize) -> Option<Self> {
        /// A sign, nineteen digits, a point and an exponent of three.
        const LONGEST: usize = 26;
        if len > LONGEST {
            return None;
        }
        let negative = from.first() == Some(&b'-');
        let mut at = usize::from(negative);
        let (mut digits, whole) = digits_at(from, at)?;
        // A zero in front of other digits is no JSON: what it means is decided elsewhere.
        if whole == 0 || whole > 1 && from[at] == b'0' {
            return None;
        }
        at += whole;
        let mut scale = 0;
        if from.get(at) == Some(&b'.') {
            let (fraction, count) = digits_at(from, at + 1)?;
            // A digit less than fits, since a zero in front counts here too.
            let up = TEN_TO
                .get(count)
                .filter(|_| whole + count <= 19 && count > 0)?;
            digits = digits * up + fraction;
            scale = -i32::try_from(count).ok()?;
            at += 1 + count;
        }
        if at < len && matches!(from[at], b'e' | b'E') {
            at += 1;
            let down = from.get(at) == Some(&b'-');
            at += usize::from(matches!(from.get(at), Some(b'-' | b'+')));
            // One digit at least.
            digit(*from.get(at)?)?;
            let mut exponent = 0;
            // A longer one leaves a digit over, and with it the length does not fit.
            for &byte in from.get(at..len)?.iter().take(4) {
                exponent = exponent * 10 + i32::from(digit(byte)?);
                at += 1;
            }
            scale += if down { -exponent } else { exponent };
        }
        (at == len).then_some(Self {
            digits,
            scale,
            negative,
        })
    }

    /// Whether a double holds it as a caller means it: any fraction may round, an integer has to be that
    /// integer. Asked of its spelling alone; [`Self::reads`] adds what is too large or small for a double.
    ///
    /// The twos in an integer cost a double nothing, so what counts is the odd rest of `digits` times the
    /// power of five in the power of ten.
    #[inline]
    pub(crate) fn holds(self) -> bool {
        /// Every larger one is beyond the 53 bits of a double by itself.
        const FIVES: [u64; 23] = {
            let mut powers = [1; 23];
            let mut at = 1;
            while at < powers.len() {
                powers[at] = powers[at - 1] * 5;
                at += 1;
            }
            powers
        };
        let Self {
            mut digits,
            mut scale,
            ..
        } = self;
        // With at most 53 bits of digits a fraction stays one: from an integer it is further away than half the
        // space between two doubles there.
        if digits == 0 || scale < 0 && digits < 1 << 53 {
            return true;
        }
        while scale < 0 {
            if digits % 10 != 0 {
                return true;
            }
            digits /= 10;
            scale += 1;
        }
        let odd = digits >> digits.trailing_zeros();
        let fives = usize::try_from(scale).ok().and_then(|at| FIVES.get(at));
        fives.is_some_and(|&fives| u128::from(odd) * u128::from(fives) < 1 << 53)
    }

    /// The nearest double. `None`: it is beyond all doubles. `text`: the number itself.
    #[inline]
    #[expect(clippy::cast_precision_loss, reason = "to the nearest, as is asked")]
    pub(crate) fn nearest(self, text: &[u8]) -> Option<f64> {
        let signed = |double: f64| if self.negative { -double } else { double };
        if self.scale == 0 || self.digits == 0 {
            return Some(signed(self.digits as f64));
        }
        if self.scale < 0
            && let Some(double) =
                crate::yy::nearest_double(self.digits, self.scale.unsigned_abs() as usize)
        {
            return Some(signed(double));
        }
        let unsigned = &text[usize::from(self.negative)..];
        sonic_number::float_from_parts(self.digits, self.scale, self.negative, false, unsigned)
            .filter(|double| double.is_finite())
    }

    /// The integer it is without its sign, if it is one that fits.
    pub(crate) fn integer(self) -> Option<u64> {
        let tens = |power: i32| 10_u64.checked_pow(power.unsigned_abs());
        if self.digits == 0 {
            return Some(0);
        }
        if self.scale >= 0 {
            return self.digits.checked_mul(tens(self.scale)?);
        }
        let parts = tens(self.scale)?;
        self.digits
            .is_multiple_of(parts)
            .then(|| self.digits / parts)
    }

    /// Its double, where that has a fraction and is found at once: it lost no integer then.
    #[cfg(not(target_arch = "aarch64"))]
    #[inline(always)]
    pub(crate) fn fraction(self) -> Option<f64> {
        if self.scale >= 0 {
            return None;
        }
        crate::yy::nearest_double(self.digits, self.scale.unsigned_abs() as usize)
            .filter(|&double| crate::number::has_fraction(double))
            .map(|double| if self.negative { -double } else { double })
    }

    /// All that the number `text` tells.
    #[inline]
    pub(crate) fn reads(self, text: &[u8]) -> NumberRead {
        if self.scale == 0 {
            return Self::whole(self.digits, self.negative);
        }
        let Some(double) = by_one_step(self.digits, self.scale)
            .map(|double| if self.negative { -double } else { double })
            .or_else(|| self.nearest(text))
        else {
            return NumberRead::UNKNOWN;
        };
        // One too small for any double reads as zero.
        let kept = double != 0.0 || self.digits == 0;
        if crate::number::has_fraction(double) || kept && self.holds() {
            NumberRead::double(double)
        } else {
            NumberRead::nearest(double)
        }
    }
}

/// The double nearest to `digits` times ten to `scale`. `None`: too close to call, or not told this way.
///
/// An exact division takes fewer steps, and one product serves every count of digits and every power. The two are
/// parted at fifteen digits: people write fewer, a computed double has sixteen or seventeen. At the 2^53 up to
/// which a division is exact those stand on both sides, and each wrong guess costs more than either way.
#[inline(always)]
pub(crate) fn by_one_step(digits: u64, scale: i32) -> Option<f64> {
    const FEW: u64 = 1_000_000_000_000_000;
    if digits < FEW
        && let Some(power) = crate::yy::POW10.get(scale.unsigned_abs() as usize)
    {
        #[expect(clippy::cast_precision_loss, reason = "below 2^53, so exact")]
        let whole = digits as f64;
        return Some(if scale < 0 {
            whole / power
        } else {
            whole * power
        });
    }
    if digits == 0 || !(-306..288).contains(&scale) {
        return None;
    }
    sonic_number::parse_floating_normal_fast(scale, digits).map(f64::from_bits)
}

/// The digits at `at` as a number, and how many there are. `None`: more than nineteen.
#[inline(always)]
fn digits_at(from: &[u8], at: usize) -> Option<(u64, usize)> {
    let rest = from.get(at..)?;
    let (mut number, mut count) = match rest.first_chunk::<16>() {
        Some(first) => leading_digits(first),
        None => (0, 0),
    };
    // A second step and no loop: how many of the seventeen or so digits of a computed double stand here differs
    // from one to the next, and each wrong guess costs more than the step.
    if count == 16
        && let Some(second) = rest[16..].first_chunk::<16>()
    {
        let (more, further) = leading_digits(second);
        return (further <= 3).then(|| (number * TEN_TO[further] + more, 16 + further));
    }
    if rest.len() < 16 || count == 16 {
        while let Some(digit) = rest.get(count).copied().and_then(digit) {
            if count == 19 {
                return None;
            }
            number = number * 10 + u64::from(digit);
            count += 1;
        }
    }
    Some((number, count))
}

#[inline(always)]
fn digit(byte: u8) -> Option<u8> {
    byte.checked_sub(b'0').filter(|digit| *digit <= 9)
}

#[cfg(test)]
mod tests {
    use super::Scaled;
    use alloc::{format, string::String, vec::Vec};

    /// Cut after nineteen digits, an integer keeps its double, the closest calls between two doubles included.
    #[test]
    fn the_first_digits_of_an_id_tell_its_double() {
        let mut ids: Vec<u128> =
            Vec::from([u128::MAX, 10_u128.pow(38), 99_999_999_999_999_999_999]);
        let mut seed = 0x2545_f491_4f6c_dd1d_u64;
        for _ in 0..20_000 {
            seed ^= seed << 13;
            seed ^= seed >> 7;
            seed ^= seed << 17;
            // Half way from one double to the next, a step beside it, and anywhere.
            let half = u128::from(seed >> 10 | 1 << 53 | 1) << (14 + seed % 60);
            let any = u128::from(seed) * u128::from(seed.rotate_left(29));
            ids.extend([half - 1, half, half + 1, any]);
        }
        let mut told = 0;
        for id in ids {
            for text in [
                format!("{id}"),
                format!("-{id}"),
                format!("{id}{}", id >> 3),
            ] {
                let double: f64 = text.parse().unwrap();
                assert_eq!(crate::number::nearest(&text), double, "{text}");
                if let Some(nearest) = crate::number::nearest_to_id(&text) {
                    assert_eq!(nearest, double, "{text}");
                    told += 1;
                }
            }
        }
        assert!(told > 200_000, "{told}");
    }

    /// Every spelling has the double of the standard library, and is kept where printing that double in full
    /// gives the integer that was written, or none was.
    #[test]
    fn a_number_reads_as_its_text_says() {
        let wholes = [
            "0",
            "1",
            "5",
            "10",
            "42",
            "125",
            "1024",
            "9007199254740992",
            "9007199254740993",
            "1000000000000000000",
            "1234567890123456789",
            "9999999999999999999",
        ];
        let fractions = [
            "",
            ".0",
            ".5",
            ".50",
            ".000",
            ".125",
            ".0009765625",
            ".1234567890123456",
        ];
        let exponents = [
            "", "e0", "E1", "e+3", "e-1", "e-03", "e15", "e19", "e22", "e23", "e34", "e-20",
            "e290", "e308", "e-308", "e-330", "e400", "e-400", "e9999",
        ];
        let mut read = 0;
        let mut texts = Vec::new();
        for (whole, fraction) in wholes.iter().flat_map(|a| fractions.map(|b| (a, b))) {
            for exponent in exponents {
                texts.push(format!("{whole}{fraction}{exponent}"));
                texts.push(format!("-{whole}{fraction}{exponent}"));
            }
        }
        for text in texts {
            let double: f64 = text.parse().unwrap();
            // Alone, and with more text behind it.
            let longer = format!("{text},1234567890123456789");
            for from in [&text, &longer] {
                let Some(scaled) = Scaled::read(from.as_bytes(), text.len()) else {
                    let digits = text.split(['e', 'E']).next().unwrap();
                    assert!(digits.trim_matches('-').len() > 17, "{text}");
                    continue;
                };
                read += 1;
                let nearest = scaled.nearest(text.as_bytes());
                assert_eq!(nearest, Some(double).filter(|double| double.is_finite()));
                let zero = !text
                    .split(['e', 'E'])
                    .next()
                    .unwrap()
                    .contains(|c| ('1'..='9').contains(&c));
                let integer = crate::number::denoted_integer(&text);
                let fits = integer
                    .as_ref()
                    .and_then(|integer| integer.trim_start_matches(['-', '0']).parse().ok());
                let kept = double.is_finite()
                    && if double == 0.0 {
                        zero
                    } else {
                        integer.is_none_or(|integer| format!("{double:.0}") == integer)
                    };
                let want = kept.then_some(double.to_bits());
                let told = scaled.reads(text.as_bytes());
                assert_eq!(told.as_double().map(f64::to_bits), want, "{text}");
                let crate::AzaJsonNumber::Exact(digits) = told.number(|| &text) else {
                    continue;
                };
                assert_eq!(digits.nearest().to_bits(), double.to_bits(), "{text}");
                assert_eq!(digits.whole().map(|(whole, _)| whole), fits, "{text}");
            }
        }
        assert!(read > 3000, "{read}");
        let no_number: Vec<String> = ["", "-", ".5", "1.", "1e", "1e+", "1x", "1e5x", "1.5.5"]
            .map(String::from)
            .into();
        for text in no_number {
            assert!(
                Scaled::read(text.as_bytes(), text.len()).is_none(),
                "{text}"
            );
        }
    }
}
