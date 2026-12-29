//! Kernels that ask an x86_64 CPU for AVX2 at run time, each where its text is long enough to pay for the
//! question. A build of the whole reader for AVX2 gains nothing beyond them, and reads whole documents
//! slower on AMD (`rust/bench/per-cpu.md`).

use crate::{
    Nesting,
    push_seen::halves::{HIGH, LOW},
};
use core::arch::x86_64::{
    __m256i, _mm_clmulepi64_si128, _mm_cvtsi128_si64, _mm_loadu_si128, _mm_set_epi64x,
    _mm_set1_epi8, _mm256_and_si256, _mm256_broadcastsi128_si256, _mm256_cmpeq_epi8,
    _mm256_loadu_si256, _mm256_min_epu8, _mm256_movemask_epi8, _mm256_or_si256, _mm256_set1_epi8,
    _mm256_setzero_si256, _mm256_shuffle_epi8, _mm256_srli_epi16, _mm256_storeu_si256,
};

#[target_feature(enable = "avx2")]
fn twice(table: &[u8; 16]) -> __m256i {
    // SAFETY: the array holds the sixteen bytes read, at any alignment.
    _mm256_broadcastsi128_si256(unsafe { _mm_loadu_si128(table.as_ptr().cast()) })
}

/// The bits of all the bytes, which are 32 or more.
#[target_feature(enable = "avx2")]
pub(crate) fn kinds(bytes: &[u8]) -> u8 {
    let (low, high, half) = (twice(&LOW), twice(&HIGH), _mm256_set1_epi8(15));
    let mut all = _mm256_setzero_si256();
    for part in bytes.as_chunks::<32>().0.iter().chain(bytes.last_chunk()) {
        // SAFETY: the array holds the 32 bytes read, at any alignment.
        let part = unsafe { _mm256_loadu_si256(part.as_ptr().cast()) };
        let top = _mm256_and_si256(_mm256_srli_epi16::<4>(part), half);
        let low = _mm256_shuffle_epi8(low, _mm256_and_si256(part, half));
        let kinds = _mm256_and_si256(low, _mm256_shuffle_epi8(high, top));
        all = _mm256_or_si256(all, kinds);
    }
    let mut lanes = [0; 32];
    // SAFETY: the array holds the 32 bytes written, at any alignment.
    unsafe { _mm256_storeu_si256(lanes.as_mut_ptr().cast(), all) };
    lanes.iter().fold(0, |all, kinds| all | kinds)
}

/// [`crate::nesting`].
#[target_feature(enable = "avx2")]
#[inline]
pub(crate) fn nesting(block: &[u8; 64]) -> Nesting {
    let load = |at: usize| {
        let half: &[u8; 32] = &block.as_chunks().0[at];
        // SAFETY: the array holds the 32 bytes read, at any alignment.
        unsafe { _mm256_loadu_si256(half.as_ptr().cast()) }
    };
    // Both halves are named each time: what an array's `map` calls is not compiled for AVX2.
    let (low, high) = (load(0), load(1));
    let mask = |low: __m256i, high: __m256i| {
        let (low, high) = (_mm256_movemask_epi8(low), _mm256_movemask_epi8(high));
        u64::from(low.cast_unsigned()) | u64::from(high.cast_unsigned()) << 32
    };
    let is = |low: __m256i, high: __m256i, byte: u8| {
        let byte = _mm256_set1_epi8(byte.cast_signed());
        mask(_mm256_cmpeq_epi8(low, byte), _mm256_cmpeq_epi8(high, byte))
    };
    let space = _mm256_set1_epi8(0x20);
    let layout = |half: __m256i| _mm256_cmpeq_epi8(_mm256_min_epu8(half, space), half);
    // Maps `[` onto `{` and `]` onto `}`, and nothing else onto either.
    let (low_or, high_or) = (_mm256_or_si256(low, space), _mm256_or_si256(high, space));
    Nesting {
        quote: is(low, high, b'"'),
        opens: is(low_or, high_or, b'{'),
        closes: is(low_or, high_or, b'}'),
        commas: is(low, high, b','),
        backslash: is(low, high, b'\\'),
        breaks: is(low, high, b'\n'),
        text: !mask(layout(low), layout(high)),
    }
}

/// [`crate::between_quotes`]: a product without carries by all ones adds up the bits below each.
#[target_feature(enable = "pclmulqdq")]
#[inline]
pub(crate) fn between_quotes(quotes: u64) -> u64 {
    let product =
        _mm_clmulepi64_si128::<0>(_mm_set_epi64x(0, quotes.cast_signed()), _mm_set1_epi8(-1));
    _mm_cvtsi128_si64(product).cast_unsigned()
}
