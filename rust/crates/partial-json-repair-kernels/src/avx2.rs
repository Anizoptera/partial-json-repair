//! AVX2 backend, 32 lanes, selected at run time.
//!
//! Soundness rests on one invariant: no `Avx2` value is created and no `Avx2` method runs unless
//! the CPU was detected to support AVX2. The trait and this module are crate-private, and the only
//! callers are the `#[target_feature(enable = "avx2")]` entry points below, which [`dispatch`]
//! reaches only after `is_x86_feature_detected!("avx2")` returned true. Every intrinsic call is
//! therefore unsafe (the trait methods cannot carry `target_feature`) and its `SAFETY` comment
//! cites that invariant.
//!
//! Short scans can lose to SSE2. Keep this tier behind `--cfg pjr_unverified_tiers` until
//! the caller wins too. Miri: not covered (Miri does not implement AVX2 on an
//! aarch64 host, and the tier cannot run there).

use core::arch::x86_64::{
    __m256i, _mm256_and_si256, _mm256_cmpeq_epi8, _mm256_loadu_si256, _mm256_min_epu8,
    _mm256_movemask_epi8, _mm256_or_si256, _mm256_set1_epi8,
};

use crate::Vector;

#[derive(Clone, Copy)]
pub(crate) struct Avx2(__m256i);

impl Vector<32> for Avx2 {
    #[inline(always)]
    fn load(bytes: &[u8; 32]) -> Self {
        // SAFETY: `bytes` is a reference to exactly 32 initialised bytes, the read
        // `_mm256_loadu_si256` performs, with no alignment requirement; AVX2 is present per the
        // module invariant.
        Self(unsafe { _mm256_loadu_si256(bytes.as_ptr().cast()) })
    }

    #[inline(always)]
    fn eq(self, byte: u8) -> Self {
        // SAFETY: AVX is present per the module invariant (AVX2 implies AVX).
        let splat = unsafe { _mm256_set1_epi8(byte.cast_signed()) };
        // SAFETY: AVX2 is present per the module invariant.
        Self(unsafe { _mm256_cmpeq_epi8(self.0, splat) })
    }

    #[inline(always)]
    fn lt(self, bound: u8) -> Self {
        // Unsigned `x < bound` as `min(x, bound - 1) == x`; `bound >= 1` per the trait contract.
        // SAFETY: AVX is present per the module invariant (AVX2 implies AVX).
        let ceiling = unsafe { _mm256_set1_epi8(bound.wrapping_sub(1).cast_signed()) };
        // SAFETY: AVX2 is present per the module invariant.
        let low = unsafe { _mm256_min_epu8(self.0, ceiling) };
        // SAFETY: AVX2 is present per the module invariant.
        Self(unsafe { _mm256_cmpeq_epi8(low, self.0) })
    }

    #[inline(always)]
    fn or(self, other: Self) -> Self {
        // SAFETY: AVX2 is present per the module invariant.
        Self(unsafe { _mm256_or_si256(self.0, other.0) })
    }

    #[inline(always)]
    fn and(self, other: Self) -> Self {
        // SAFETY: AVX2 is present per the module invariant.
        Self(unsafe { _mm256_and_si256(self.0, other.0) })
    }

    #[inline(always)]
    fn movemask(self) -> u64 {
        // SAFETY: AVX2 is present per the module invariant.
        u64::from(unsafe { _mm256_movemask_epi8(self.0) }.cast_unsigned())
    }
}

/// The kernels compiled with AVX2 enabled. `#[target_feature]` makes calling them unsafe from any
/// context without the feature; the kernels are `#[inline(always)]`, so the whole loop is
/// generated with AVX2 instructions.
mod with_avx2 {
    use super::Avx2;
    use crate::{Masks, kernels};

    #[target_feature(enable = "avx2")]
    pub(super) fn string_stop(bytes: &[u8]) -> usize {
        kernels::string_stop::<Avx2, 32>(bytes)
    }
    #[target_feature(enable = "avx2")]
    pub(super) fn skip_ws(bytes: &[u8]) -> usize {
        kernels::skip_ws::<Avx2, 32>(bytes)
    }
    #[target_feature(enable = "avx2")]
    pub(super) fn digit_run(bytes: &[u8]) -> usize {
        kernels::digit_run::<Avx2, 32>(bytes)
    }
    #[target_feature(enable = "avx2")]
    pub(super) fn classify64(block: &[u8; 64]) -> Masks {
        kernels::classify64::<Avx2, 32>(block)
    }
}

/// Safe wrappers over [`with_avx2`]. They must only be stored or called after detection; the
/// detection is in [`dispatch`], and tests call them only behind the same check.
pub(crate) mod checked {
    use super::with_avx2;
    use crate::Masks;

    pub(crate) fn string_stop(bytes: &[u8]) -> usize {
        // SAFETY: reached only after AVX2 detection (module invariant and `checked` doc).
        unsafe { with_avx2::string_stop(bytes) }
    }
    pub(crate) fn skip_ws(bytes: &[u8]) -> usize {
        // SAFETY: reached only after AVX2 detection (module invariant and `checked` doc).
        unsafe { with_avx2::skip_ws(bytes) }
    }
    pub(crate) fn digit_run(bytes: &[u8]) -> usize {
        // SAFETY: reached only after AVX2 detection (module invariant and `checked` doc).
        unsafe { with_avx2::digit_run(bytes) }
    }
    pub(crate) fn classify64(block: &[u8; 64]) -> Masks {
        // SAFETY: reached only after AVX2 detection (module invariant and `checked` doc).
        unsafe { with_avx2::classify64(block) }
    }
}

/// Detect once, then call through a table of function pointers: one indirect call per kernel
/// invocation instead of a feature test.
pub(crate) mod dispatch {
    use std::sync::OnceLock;

    use crate::Masks;

    struct Table {
        string_stop: fn(&[u8]) -> usize,
        skip_ws: fn(&[u8]) -> usize,
        digit_run: fn(&[u8]) -> usize,
        classify64: fn(&[u8; 64]) -> Masks,
    }

    static TABLE: OnceLock<Table> = OnceLock::new();

    fn table() -> &'static Table {
        TABLE.get_or_init(|| {
            if std::is_x86_feature_detected!("avx2") {
                use super::checked as k;
                Table {
                    string_stop: k::string_stop,
                    skip_ws: k::skip_ws,
                    digit_run: k::digit_run,
                    classify64: k::classify64,
                }
            } else {
                use crate::sse2 as k;
                Table {
                    string_stop: k::string_stop,
                    skip_ws: k::skip_ws,
                    digit_run: k::digit_run,
                    classify64: k::classify64,
                }
            }
        })
    }

    #[inline]
    pub(crate) fn string_stop(bytes: &[u8]) -> usize {
        (table().string_stop)(bytes)
    }
    #[inline]
    pub(crate) fn skip_ws(bytes: &[u8]) -> usize {
        (table().skip_ws)(bytes)
    }
    #[inline]
    pub(crate) fn digit_run(bytes: &[u8]) -> usize {
        (table().digit_run)(bytes)
    }
    #[inline]
    pub(crate) fn classify64(block: &[u8; 64]) -> Masks {
        (table().classify64)(block)
    }
}
