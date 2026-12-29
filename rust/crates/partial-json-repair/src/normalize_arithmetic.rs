//! Validate arithmetic declarations once and preserve finite endpoint semantics during conversion.

use super::normalize_types::AzaJsonNormalizationConversionFailure as Failure;

/// A finite inclusive interval, shared by eligibility and clamping conversions.
#[derive(Clone, Copy, Debug, PartialEq)]
pub struct AzaJsonNormalizationBounds {
    min: f64,
    max: f64,
}

impl AzaJsonNormalizationBounds {
    /// Reject non-finite or reversed bounds before reading any source value.
    pub fn new(min: f64, max: f64) -> Result<Self, Failure> {
        if !min.is_finite() || !max.is_finite() {
            return Err(Failure::NonFinite);
        }
        if min > max {
            return Err(Failure::InvalidRange);
        }
        Ok(Self { min, max })
    }

    pub(super) fn contains(self, number: f64) -> bool {
        number >= self.min && number <= self.max
    }

    pub(super) fn clamp(self, number: f64) -> f64 {
        // JavaScript max prefers +0 and min prefers -0; comparison alone loses that contract.
        let number = if number < self.min
            || (number == 0.0 && self.min == 0.0 && !self.min.is_sign_negative())
        {
            self.min
        } else {
            number
        };
        if number > self.max || (number == 0.0 && self.max == 0.0 && self.max.is_sign_negative()) {
            self.max
        } else {
            number
        }
    }
}

/// A finite linear mapping; either interval may descend and the output may be constant.
#[derive(Clone, Copy, Debug, PartialEq)]
pub struct AzaJsonNormalizationScale {
    from: [f64; 2],
    to: [f64; 2],
}

impl AzaJsonNormalizationScale {
    /// Reject non-finite endpoints or a zero-width source interval before reading source values.
    pub fn new(from: [f64; 2], to: [f64; 2]) -> Result<Self, Failure> {
        if from.iter().chain(&to).any(|endpoint| !endpoint.is_finite()) {
            return Err(Failure::NonFinite);
        }
        if from[0] == from[1] {
            return Err(Failure::InvalidRange);
        }
        Ok(Self { from, to })
    }

    pub(super) fn read(self, number: f64) -> Result<f64, Failure> {
        let [low, high] = self.from;
        let [start, end] = self.to;
        // Direct endpoints preserve configured signed zeros and avoid unnecessary arithmetic.
        if start.to_bits() == end.to_bits() || number == low {
            return Ok(start);
        }
        if number == high {
            return Ok(end);
        }
        let span = high - low;
        let offset = number - low;
        let fraction = if span.is_finite() && offset.is_finite() {
            offset / span
        } else {
            // Scaling both differences equally preserves the ratio while bounding subtraction.
            (number / 2.0 - low / 2.0) / (high / 2.0 - low / 2.0)
        };
        let result = if fraction.is_finite() {
            if super::normalize_convert::sign(start) == super::normalize_convert::sign(end) {
                let value = start + fraction * (end - start);
                if value.is_finite() {
                    value
                } else {
                    // A finite start can cancel a product up to twice the largest finite double.
                    (start / 2.0 + fraction * ((end - start) / 2.0)) * 2.0
                }
            } else {
                start * (1.0 - fraction) + end * fraction
            }
        } else {
            // A subnormal source span can overflow the ratio even for an identity mapping.
            let delta = end - start;
            let slope = delta / span;
            start
                + if slope.is_finite() {
                    offset * slope
                } else {
                    (offset * delta) / span
                }
        };
        if result.is_finite() {
            Ok(result)
        } else {
            Err(Failure::NonFinite)
        }
    }
}
