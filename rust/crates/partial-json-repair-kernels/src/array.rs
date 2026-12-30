//! Safe chunked-array backends: `[u8; 16]` and `[u8; 32]` with lane-wise loops that LLVM
//! auto-vectorises. They exist so every unsafe backend has a safe rival on the same CPU; an unsafe
//! tier is kept only while it measurably beats the best of these.
//!
//! A mask holds 0xFF in each true lane, matching what SIMD compares produce, so `movemask` reads
//! bit 7 of each lane.

use crate::Vector;

#[derive(Clone, Copy)]
pub(crate) struct Arr<const N: usize>([u8; N]);

impl<const N: usize> Vector<N> for Arr<N> {
    #[inline(always)]
    fn load(bytes: &[u8; N]) -> Self {
        Self(*bytes)
    }

    #[inline(always)]
    fn eq(self, byte: u8) -> Self {
        Self(self.0.map(|lane| if lane == byte { 0xff } else { 0 }))
    }

    #[inline(always)]
    fn lt(self, bound: u8) -> Self {
        Self(self.0.map(|lane| if lane < bound { 0xff } else { 0 }))
    }

    #[inline(always)]
    fn beyond_ascii(self) -> Self {
        Self(self.0.map(|lane| if lane.is_ascii() { 0 } else { 0xff }))
    }

    #[inline(always)]
    fn or(self, other: Self) -> Self {
        let mut out = self.0;
        for (lane, extra) in out.iter_mut().zip(other.0) {
            *lane |= extra;
        }
        Self(out)
    }

    #[inline(always)]
    fn and(self, other: Self) -> Self {
        let mut out = self.0;
        for (lane, extra) in out.iter_mut().zip(other.0) {
            *lane &= extra;
        }
        Self(out)
    }

    #[inline(always)]
    fn movemask(self) -> u64 {
        let mut bits = 0u64;
        for (i, lane) in self.0.iter().enumerate() {
            bits |= u64::from(lane >> 7) << i;
        }
        bits
    }
}

/// 16-lane safe arrays.
pub mod a16 {
    crate::kernels::entry_points!(super::Arr<16>, 16);
}

/// 32-lane safe arrays.
pub mod a32 {
    crate::kernels::entry_points!(super::Arr<32>, 32);
}
