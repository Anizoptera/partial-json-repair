//! What one look at a number tells, and the digits handed to a caller together with that.
//!
//! One record goes from the reader through a stored value to the caller. Each step used to pass on less than it
//! knew (that no double holds the number, but not which integer it is), and the next one read the digits again.

use core::marker::PhantomData;
use core::ptr::NonNull;

use crate::AzaJsonNumber;

/// Whether a double holds a number, and what [`NumberRead::value`] is.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
#[repr(u8)]
pub(crate) enum Holds {
    /// The double that holds it.
    Double,
    /// No double does: it is the integer with these bits.
    Whole,
    /// As before, and below zero.
    Negative,
    /// No double does: the nearest one.
    Nearest,
    /// No double does, and more was not looked for.
    Unknown,
}

/// What a number was read as.
///
/// It fits two registers: a whole [`crate::AzaJson`] handed back by a call goes through memory, and then every
/// other value of the walk around it does too.
#[derive(Clone, Copy, Debug)]
pub(crate) struct NumberRead {
    pub(crate) holds: Holds,
    /// A double and no plain bits: nearly every number is one, and each way between the two kinds of register
    /// costs a list of short numbers a tenth of its cycles.
    value: f64,
}

impl NumberRead {
    pub(crate) const UNKNOWN: Self = Self {
        holds: Holds::Unknown,
        value: 0.0,
    };

    #[inline(always)]
    pub(crate) fn from_bits(holds: Holds, bits: u64) -> Self {
        Self {
            holds,
            value: f64::from_bits(bits),
        }
    }

    /// The bits of the double or the integer, as [`Self::holds`] says.
    #[inline(always)]
    pub(crate) fn bits(self) -> u64 {
        self.value.to_bits()
    }

    #[inline(always)]
    pub(crate) fn double(double: f64) -> Self {
        Self {
            holds: Holds::Double,
            value: double,
        }
    }

    /// Of a number no double holds.
    #[inline(always)]
    pub(crate) fn nearest(double: f64) -> Self {
        Self {
            holds: Holds::Nearest,
            value: double,
        }
    }

    /// An integer no double holds, by its digits without the sign.
    #[inline(always)]
    pub(crate) fn whole(digits: u64, negative: bool) -> Self {
        Self::from_bits(
            if negative {
                Holds::Negative
            } else {
                Holds::Whole
            },
            digits,
        )
    }

    /// The double that holds the number.
    #[inline(always)]
    pub(crate) fn as_double(self) -> Option<f64> {
        (self.holds == Holds::Double).then_some(self.value)
    }

    /// The number a caller gets. `text`: its digits, which only an exact one needs.
    #[inline(always)]
    pub(crate) fn number<'a>(self, text: impl FnOnce() -> &'a str) -> AzaJsonNumber<'a> {
        match self.as_double() {
            Some(double) => AzaJsonNumber::Double(double),
            None => AzaJsonNumber::Exact(AzaJsonDigits::told(text(), self)),
        }
    }
}

/// The digits of a number as the source spells them, with what the parse found out about them.
///
/// It reads as a `str`, and two are equal when their digits are.
#[derive(Clone, Copy)]
pub struct AzaJsonDigits<'a> {
    // A `&str` in one word: beside the bits a length of its own would make every value a word longer.
    start: NonNull<u8>,
    /// The length, above it in the low byte the [`Holds`] of `bits`.
    len_and_holds: u64,
    bits: u64,
    _text: PhantomData<&'a str>,
}

// SAFETY: it stands for a `&str`.
unsafe impl Send for AzaJsonDigits<'_> {}
// SAFETY: as above.
unsafe impl Sync for AzaJsonDigits<'_> {}

impl<'a> AzaJsonDigits<'a> {
    #[inline(always)]
    fn told(text: &'a str, read: NumberRead) -> Self {
        Self {
            start: NonNull::from(text).cast(),
            len_and_holds: (text.len() as u64) << 8 | read.holds as u64,
            bits: read.bits(),
            _text: PhantomData,
        }
    }

    /// The digits, with sign, point and exponent as they were written.
    #[must_use]
    #[inline(always)]
    pub fn as_str(self) -> &'a str {
        let len = (self.len_and_holds >> 8) as usize;
        // SAFETY: start and length are those of a `&'a str`, see `told`.
        unsafe {
            core::str::from_utf8_unchecked(core::slice::from_raw_parts(self.start.as_ptr(), len))
        }
    }

    #[inline(always)]
    #[expect(clippy::cast_precision_loss, reason = "to the nearest, as is asked")]
    pub(crate) fn nearest(self) -> f64 {
        const WHOLE: u8 = Holds::Whole as u8;
        const NEGATIVE: u8 = Holds::Negative as u8;
        const NEAREST: u8 = Holds::Nearest as u8;
        match self.len_and_holds as u8 {
            WHOLE => self.bits as f64,
            NEGATIVE => -(self.bits as f64),
            NEAREST => f64::from_bits(self.bits),
            _ => crate::number::nearest(self.as_str()),
        }
    }

    /// The integer without its sign and whether it is below zero, if it is one that fits.
    #[inline(always)]
    pub(crate) fn whole(self) -> Option<(u64, bool)> {
        let holds = self.len_and_holds as u8;
        if holds == Holds::Whole as u8 || holds == Holds::Negative as u8 {
            return Some((self.bits, holds == Holds::Negative as u8));
        }
        crate::number::integer(self.as_str())
    }
}

/// The digits of any number, looked at when they are asked.
impl<'a> From<&'a str> for AzaJsonDigits<'a> {
    #[inline]
    fn from(digits: &'a str) -> Self {
        Self::told(digits, NumberRead::UNKNOWN)
    }
}

impl core::ops::Deref for AzaJsonDigits<'_> {
    type Target = str;
    #[inline(always)]
    fn deref(&self) -> &str {
        self.as_str()
    }
}

impl PartialEq for AzaJsonDigits<'_> {
    fn eq(&self, other: &Self) -> bool {
        self.as_str() == other.as_str()
    }
}

impl Eq for AzaJsonDigits<'_> {}

impl core::fmt::Debug for AzaJsonDigits<'_> {
    fn fmt(&self, formatter: &mut core::fmt::Formatter<'_>) -> core::fmt::Result {
        core::fmt::Debug::fmt(self.as_str(), formatter)
    }
}
