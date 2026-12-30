//! SWAR backend: eight byte lanes in one `u64`. Always compiled, safe, and the reference every
//! other backend must equal. It is also the body the planned Kani harnesses (P1, P2) prove, which
//! is why it uses only integer arithmetic and no recent language features.
//!
//! A mask holds 0x80 in each true lane and 0 elsewhere. Both comparisons are the EXACT forms: the
//! common "has zero byte" trick `(x - 0x01..) & !x & 0x80..` lets a borrow from a true lane flip a
//! higher lane, which is harmless for "is there any" but wrong for "which lane", and kernels need
//! the lane.

use crate::Vector;

const LOW7: u64 = 0x7f7f_7f7f_7f7f_7f7f;
const HIGH: u64 = 0x8080_8080_8080_8080;
const ONES: u64 = 0x0101_0101_0101_0101;

#[derive(Clone, Copy)]
pub(crate) struct Swar(u64);

impl Vector<8> for Swar {
    #[inline(always)]
    fn load(bytes: &[u8; 8]) -> Self {
        // Little-endian so lane `i` is byte `i` on every target, big-endian ones included.
        Self(u64::from_le_bytes(*bytes))
    }

    #[inline(always)]
    fn eq(self, byte: u8) -> Self {
        let y = self.0 ^ (ONES * u64::from(byte));
        // Per lane, `(y & 0x7f) + 0x7f` sets bit 7 iff the low seven bits are non-zero, and the
        // sum is at most 0xfe, so no carry crosses into the next lane. OR-ing `y` adds its own
        // bit 7. A lane ends with bit 7 clear exactly when it was zero, i.e. equal to `byte`.
        Self(!(((y & LOW7) + LOW7) | y) & HIGH)
    }

    #[inline(always)]
    fn lt(self, bound: u8) -> Self {
        debug_assert!(
            (1..=0x80).contains(&bound),
            "SWAR lt is exact only for bounds 1..=0x80"
        );
        // For a lane value v < 0x80, `v + (0x80 - bound)` sets bit 7 iff v >= bound; the sum is at
        // most 0x7f + 0x7f, so no carry crosses lanes. A lane with bit 7 already set is >= 0x80
        // >= bound, so OR-ing `x` excludes it.
        let add = ONES * u64::from(0x80 - bound);
        Self(!(((self.0 & LOW7) + add) | self.0) & HIGH)
    }

    #[inline(always)]
    fn beyond_ascii(self) -> Self {
        Self(self.0 & HIGH)
    }

    #[inline(always)]
    fn or(self, other: Self) -> Self {
        Self(self.0 | other.0)
    }

    #[inline(always)]
    fn and(self, other: Self) -> Self {
        Self(self.0 & other.0)
    }

    #[inline(always)]
    fn movemask(self) -> u64 {
        // `>> 7` leaves bit 8i for true lane i. Multiplying by this constant (byte j holds
        // 2^(7-j)) lands lane i's bit at 63 - j for i + j = 7, i.e. at bit 56 + i; every other
        // product falls below bit 56 or above 63, and no two products share a bit, so nothing
        // carries into the top byte.
        ((self.0 >> 7).wrapping_mul(0x0102_0408_1020_4080)) >> 56
    }
}

crate::kernels::entry_points!(Swar, 8);
crate::kernels::block_entry_points!(Swar, 8);
