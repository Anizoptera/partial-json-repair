//! Check exact arithmetic inputs without rounding preserved digits or expanding their exponents.

use super::normalize_types::AzaJsonNormalizationConversionFailure as Failure;
use crate::{AzaJson, AzaJsonNumber};

pub(super) fn finite(value: &AzaJson<'_>) -> Result<f64, Failure> {
    match value {
        AzaJson::Number(AzaJsonNumber::Double(number)) => {
            if number.is_finite() {
                Ok(*number)
            } else {
                Err(Failure::NonFinite)
            }
        }
        AzaJson::Number(AzaJsonNumber::Exact(text)) => exact(text).ok_or(Failure::InexactNumber),
        _ => Err(Failure::WrongType),
    }
}

fn exact(text: &str) -> Option<f64> {
    if !crate::json_number_syntax::plain_number(text) {
        return None;
    }
    let source = Decimal::new(text)?;
    if source.is_zero() {
        return Some(if text.starts_with('-') { -0.0 } else { 0.0 });
    }
    let number = text
        .parse::<f64>()
        .ok()
        .filter(|number| number.is_finite() && *number != 0.0)?;
    // A finite double is an integer mantissa times a power of two. Cancelling its
    // trailing zero bits leaves the exact number of decimal places needed, at most
    // the IEEE subnormal exponent; no source-sized exponent allocation is involved.
    let fraction_bits = f64::MANTISSA_DIGITS - 1;
    let bits = number.to_bits();
    let exponent =
        ((bits >> fraction_bits) & ((1 << (u64::BITS - f64::MANTISSA_DIGITS)) - 1)) as i32;
    let mut mantissa = bits & ((1 << fraction_bits) - 1);
    let binary_scale = if exponent == 0 {
        f64::MIN_EXP - f64::MANTISSA_DIGITS as i32
    } else {
        mantissa |= 1 << fraction_bits;
        exponent - (f64::MAX_EXP - 1) - fraction_bits as i32
    };
    let precision = (-(binary_scale + mantissa.trailing_zeros() as i32)).max(0) as usize;
    let full = alloc::format!("{number:.precision$}");
    let represented = Decimal::new(&full)?;
    (source.scale == represented.scale && source.digits().eq(represented.digits()))
        .then_some(number)
}

// Boundaries point into existing ASCII spellings; coefficient comparison allocates nothing.
struct Decimal<'a> {
    text: &'a str,
    start: usize,
    end: usize,
    scale: i128,
}
impl<'a> Decimal<'a> {
    fn new(text: &'a str) -> Option<Self> {
        let (text, exponent) = text.split_once(['e', 'E']).unwrap_or((text, "0"));
        let mut first = None;
        let mut end = 0;
        let mut trailing = 0usize;
        for (index, byte) in text.bytes().enumerate() {
            if matches!(byte, b'1'..=b'9') {
                first.get_or_insert(index);
                end = index + 1;
                trailing = 0;
            } else if byte == b'0' {
                trailing += 1;
            }
        }
        let Some(start) = first else {
            return Some(Self {
                text,
                start: 0,
                end: 0,
                scale: 0,
            });
        };
        let fraction = text.find('.').map_or(0, |dot| text.len() - dot - 1);
        // Supported pointer widths bound addressable digit counts below i128, so an
        // overflowing exponent cannot cancel into a finite nonzero double. Never wrap.
        let scale = exponent
            .parse::<i128>()
            .ok()?
            .checked_sub(i128::try_from(fraction).ok()?)?
            .checked_add(i128::try_from(trailing).ok()?)?;
        Some(Self {
            text,
            start,
            end,
            scale,
        })
    }
    fn is_zero(&self) -> bool {
        self.start == self.end
    }
    fn digits(&self) -> impl Iterator<Item = u8> + '_ {
        self.text.as_bytes()[self.start..self.end]
            .iter()
            .copied()
            .filter(u8::is_ascii_digit)
    }
}
