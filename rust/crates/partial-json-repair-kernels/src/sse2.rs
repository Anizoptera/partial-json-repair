//! SSE2 backend, 16 lanes. SSE2 is part of the x86_64 baseline, so selection is static.
//!
//! Every intrinsic call is unsafe, not only the load: Rust 1.99 still requires the CALLING function
//! to list the feature in `#[target_feature]` even when the build enables it, and trait methods
//! cannot carry that attribute. The module compiles only when `target_feature = "sse2"` is on, so
//! each non-load `SAFETY` comment rests on a compile-time fact, not on a runtime check.

use core::arch::x86_64::{
    __m128i, _mm_and_si128, _mm_cmpeq_epi8, _mm_loadu_si128, _mm_min_epu8, _mm_movemask_epi8,
    _mm_or_si128, _mm_set1_epi8,
};

use crate::Vector;

#[derive(Clone, Copy)]
pub(crate) struct Sse2(__m128i);

impl Vector<16> for Sse2 {
    #[inline(always)]
    fn load(bytes: &[u8; 16]) -> Self {
        // SAFETY: `bytes` is a reference to exactly 16 initialised bytes, which is the read
        // `_mm_loadu_si128` performs; the unaligned form has no alignment requirement.
        Self(unsafe { _mm_loadu_si128(bytes.as_ptr().cast()) })
    }

    #[inline(always)]
    fn eq(self, byte: u8) -> Self {
        // SAFETY: SSE2 is enabled for this build (module `cfg`).
        let splat = unsafe { _mm_set1_epi8(byte.cast_signed()) };
        // SAFETY: SSE2 is enabled for this build (module `cfg`).
        Self(unsafe { _mm_cmpeq_epi8(self.0, splat) })
    }

    #[inline(always)]
    fn lt(self, bound: u8) -> Self {
        // SSE2 compares bytes only as signed. Unsigned `x < bound` is `min(x, bound - 1) == x`;
        // `bound >= 1` per the trait contract, so `bound - 1` cannot wrap.
        // SAFETY: SSE2 is enabled for this build (module `cfg`).
        let ceiling = unsafe { _mm_set1_epi8(bound.wrapping_sub(1).cast_signed()) };
        // SAFETY: SSE2 is enabled for this build (module `cfg`).
        let low = unsafe { _mm_min_epu8(self.0, ceiling) };
        // SAFETY: SSE2 is enabled for this build (module `cfg`).
        Self(unsafe { _mm_cmpeq_epi8(low, self.0) })
    }

    #[inline(always)]
    fn beyond_ascii(self) -> Self {
        // `movemask` reads the top bit of a lane alone, which is what such a byte has.
        self
    }

    #[inline(always)]
    fn or(self, other: Self) -> Self {
        // SAFETY: SSE2 is enabled for this build (module `cfg`).
        Self(unsafe { _mm_or_si128(self.0, other.0) })
    }

    #[inline(always)]
    fn and(self, other: Self) -> Self {
        // SAFETY: SSE2 is enabled for this build (module `cfg`).
        Self(unsafe { _mm_and_si128(self.0, other.0) })
    }

    #[inline(always)]
    fn movemask(self) -> u64 {
        // Only the low 16 bits of the result can be set.
        // SAFETY: SSE2 is enabled for this build (module `cfg`).
        u64::from(unsafe { _mm_movemask_epi8(self.0) }.cast_unsigned())
    }
}

crate::kernels::entry_points!(Sse2, 16);
crate::kernels::block_entry_points!(Sse2, 16);
