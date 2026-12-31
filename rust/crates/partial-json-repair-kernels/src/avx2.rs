//! Kernels for the x86_64 CPUs found at run time to have AVX2 or AVX-512, each where its text is long
//! enough to pay for the question. A build of the whole reader for either gains nothing beyond them, and
//! reads whole documents slower on AMD (`rust/bench/per-cpu.md`).

use crate::{
    Blocks, FirstBytes, Marked, Nesting,
    push_seen::halves::{HIGH, LOW},
};
use core::arch::x86_64::{
    __m256i, _mm_clmulepi64_si128, _mm_cvtsi128_si64, _mm_loadu_si128, _mm_set_epi64x,
    _mm_set1_epi8, _mm256_and_si256, _mm256_broadcastsi128_si256, _mm256_cmpeq_epi8,
    _mm256_loadu_si256, _mm256_min_epu8, _mm256_movemask_epi8, _mm256_or_si256, _mm256_set1_epi8,
    _mm256_setzero_si256, _mm256_shuffle_epi8, _mm256_srli_epi16, _mm256_storeu_si256,
    _mm512_and_si512, _mm512_broadcast_i32x4, _mm512_cmpeq_epi8_mask, _mm512_cmpgt_epu8_mask,
    _mm512_loadu_si512, _mm512_or_si512, _mm512_set1_epi8, _mm512_shuffle_epi8,
};

/// AVX2 and what came with it: `avx2,bmi1,bmi2,popcnt,pclmulqdq`.
#[derive(Clone, Copy, Debug)]
pub struct Wide(());

/// AVX-512 beside them, whose comparisons are masks: also `avx512f,avx512bw,avx512vl`.
#[derive(Clone, Copy, Debug)]
pub struct Widest(Wide);

impl Wide {
    /// `None`: this CPU lacks one of them.
    #[must_use]
    #[inline]
    pub fn found() -> Option<Self> {
        (std::is_x86_feature_detected!("avx2")
            && std::is_x86_feature_detected!("popcnt")
            && std::is_x86_feature_detected!("pclmulqdq")
            && std::is_x86_feature_detected!("bmi1")
            && std::is_x86_feature_detected!("bmi2"))
        .then_some(Self(()))
    }
}

impl Widest {
    /// `None`: this CPU lacks one of them.
    #[must_use]
    #[inline]
    pub fn found() -> Option<Self> {
        (std::is_x86_feature_detected!("avx512f")
            && std::is_x86_feature_detected!("avx512bw")
            && std::is_x86_feature_detected!("avx512vl"))
        .then(Wide::found)
        .flatten()
        .map(Self)
    }
}

impl Blocks for Wide {
    #[inline(always)]
    fn nesting(self, block: &[u8; 64]) -> Nesting {
        // SAFETY: `found` alone makes a `Wide`.
        unsafe { nesting(block) }
    }
    #[inline(always)]
    fn marked(self, block: &[u8; 64], names: &FirstBytes) -> Marked {
        // SAFETY: `found` alone makes a `Wide`.
        unsafe { marked(block, names) }
    }
    #[inline(always)]
    fn between_quotes(self, quotes: u64) -> u64 {
        // SAFETY: `found` alone makes a `Wide`.
        unsafe { between_quotes(quotes) }
    }
}

impl Blocks for Widest {
    #[inline(always)]
    fn nesting(self, block: &[u8; 64]) -> Nesting {
        // SAFETY: `found` alone makes a `Widest`.
        unsafe { nesting_of_masks(block) }
    }
    #[inline(always)]
    fn marked(self, block: &[u8; 64], names: &FirstBytes) -> Marked {
        // SAFETY: `found` alone makes a `Widest`.
        unsafe { marked_of_masks(block, names) }
    }
    #[inline(always)]
    fn between_quotes(self, quotes: u64) -> u64 {
        self.0.between_quotes(quotes)
    }
}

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

#[target_feature(enable = "avx512f,avx512bw")]
#[inline]
fn marked_of_masks(block: &[u8; 64], names: &FirstBytes) -> Marked {
    // SAFETY: the array holds the 64 bytes read, at any alignment.
    let block = unsafe { _mm512_loadu_si512(block.as_ptr().cast()) };
    let either = _mm512_or_si512(block, _mm512_set1_epi8(0x20));
    let is = |bytes, byte: u8| _mm512_cmpeq_epi8_mask(bytes, _mm512_set1_epi8(byte.cast_signed()));
    // SAFETY: the array holds the sixteen bytes read, at any alignment.
    let first = unsafe { _mm_loadu_si128(names.by_low_half.as_ptr().cast()) };
    let half = _mm512_and_si512(block, _mm512_set1_epi8(15));
    let there = _mm512_shuffle_epi8(_mm512_broadcast_i32x4(first), half);
    Marked {
        quote: is(block, b'"'),
        backslash: is(block, b'\\'),
        brackets: is(either, b'{') | is(either, b'}'),
        firsts: _mm512_cmpeq_epi8_mask(there, block),
    }
}

#[target_feature(enable = "avx2")]
#[inline]
fn marked(block: &[u8; 64], names: &FirstBytes) -> Marked {
    let load = |at: usize| {
        let half: &[u8; 32] = &block.as_chunks().0[at];
        // SAFETY: the array holds the 32 bytes read, at any alignment.
        unsafe { _mm256_loadu_si256(half.as_ptr().cast()) }
    };
    let (low, high) = (load(0), load(1));
    let mask = |low: __m256i, high: __m256i| {
        let (low, high) = (_mm256_movemask_epi8(low), _mm256_movemask_epi8(high));
        u64::from(low.cast_unsigned()) | u64::from(high.cast_unsigned()) << 32
    };
    let is =
        |half: __m256i, byte: u8| _mm256_cmpeq_epi8(half, _mm256_set1_epi8(byte.cast_signed()));
    let is_bracket = |half: __m256i| {
        let either = _mm256_or_si256(half, _mm256_set1_epi8(0x20));
        _mm256_or_si256(is(either, b'{'), is(either, b'}'))
    };
    let first = twice(&names.by_low_half);
    let is_first = |half: __m256i| {
        let place = _mm256_and_si256(half, _mm256_set1_epi8(15));
        _mm256_cmpeq_epi8(_mm256_shuffle_epi8(first, place), half)
    };
    Marked {
        quote: mask(is(low, b'"'), is(high, b'"')),
        backslash: mask(is(low, b'\\'), is(high, b'\\')),
        brackets: mask(is_bracket(low), is_bracket(high)),
        firsts: mask(is_first(low), is_first(high)),
    }
}

#[target_feature(enable = "avx512f,avx512bw")]
#[inline]
fn nesting_of_masks(block: &[u8; 64]) -> Nesting {
    // SAFETY: the array holds the 64 bytes read, at any alignment.
    let block = unsafe { _mm512_loadu_si512(block.as_ptr().cast()) };
    let space = _mm512_set1_epi8(0x20);
    // Maps `[` onto `{` and `]` onto `}`, and nothing else onto either.
    let either = _mm512_or_si512(block, space);
    let is = |bytes, byte: u8| _mm512_cmpeq_epi8_mask(bytes, _mm512_set1_epi8(byte.cast_signed()));
    Nesting {
        quote: is(block, b'"'),
        opens: is(either, b'{'),
        closes: is(either, b'}'),
        commas: is(block, b','),
        backslash: is(block, b'\\'),
        breaks: is(block, b'\n'),
        text: _mm512_cmpgt_epu8_mask(block, space),
    }
}

#[target_feature(enable = "avx2")]
#[inline]
fn nesting(block: &[u8; 64]) -> Nesting {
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

/// A product without carries by all ones adds up the bits below each.
#[target_feature(enable = "pclmulqdq")]
#[inline]
fn between_quotes(quotes: u64) -> u64 {
    let product =
        _mm_clmulepi64_si128::<0>(_mm_set_epi64x(0, quotes.cast_signed()), _mm_set1_epi8(-1));
    _mm_cvtsi128_si64(product).cast_unsigned()
}
