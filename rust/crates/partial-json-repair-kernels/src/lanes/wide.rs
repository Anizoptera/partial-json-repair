//! The same 64 bytes on x86 processors with wider registers: two of 32 bytes (AVX2), or one of 64 whose
//! comparisons are masks and whose bytes one instruction moves together (AVX-512 with VBMI2).

use super::{ESCAPES, FROM, KEPT, Lanes, NAMES, Work};
use core::arch::x86_64::{
    __m128i, __m256i, __m512i, _mm_loadu_si128, _mm256_and_si256, _mm256_andnot_si256,
    _mm256_blendv_epi8, _mm256_broadcastsi128_si256, _mm256_cmpeq_epi8, _mm256_loadu_si256,
    _mm256_min_epu8, _mm256_movemask_epi8, _mm256_or_si256, _mm256_set_epi64x, _mm256_set1_epi8,
    _mm256_set1_epi64x, _mm256_setzero_si256, _mm256_shuffle_epi8, _mm256_srli_epi16,
    _mm256_storeu_si256, _mm256_testz_si256, _mm256_xor_si256, _mm512_and_si512,
    _mm512_broadcast_i32x4, _mm512_cmpeq_epi8_mask, _mm512_cmplt_epu8_mask, _mm512_loadu_si512,
    _mm512_mask_blend_epi8, _mm512_mask_cmpneq_epi8_mask, _mm512_mask_shuffle_epi8,
    _mm512_maskz_compress_epi8, _mm512_set1_epi8, _mm512_shuffle_epi8, _mm512_srli_epi16,
    _mm512_storeu_si512, _mm512_test_epi8_mask, _mm512_xor_si512,
};

pub(super) fn on_avx2<W: Work>(work: W, _: crate::Wide) -> W::Done {
    #[target_feature(enable = "avx2,bmi1,bmi2,popcnt")]
    fn on<W: Work>(work: W) -> W::Done {
        work.run(Avx2(()))
    }
    // SAFETY: a `Wide` is made on such a CPU alone.
    unsafe { on(work) }
}

/// `Err`: this CPU cannot move bytes together in one step.
pub(super) fn on_avx512<W: Work>(work: W, _: crate::Widest) -> Result<W::Done, W> {
    #[target_feature(enable = "avx2,bmi1,bmi2,popcnt,avx512f,avx512bw,avx512vl,avx512vbmi2")]
    fn on<W: Work>(work: W) -> W::Done {
        work.run(Avx512(()))
    }
    if std::is_x86_feature_detected!("avx512vbmi2") {
        // SAFETY: that was the last one: a `Widest` is made on a CPU with the others alone.
        return Ok(unsafe { on(work) });
    }
    Err(work)
}

/// Made in [`on_avx2`] alone.
#[derive(Clone, Copy)]
struct Avx2(());

/// Made in [`on_avx512`] alone.
#[derive(Clone, Copy)]
struct Avx512(());

#[inline(always)]
fn table(bytes: &'static [u8; 16]) -> __m128i {
    // SAFETY: a load of a whole table, of the SSE2 every such CPU has.
    unsafe { _mm_loadu_si128(bytes.as_ptr().cast()) }
}

type Two = [__m256i; 2];

#[target_feature(enable = "avx2")]
#[inline]
fn bits([low, high]: Two) -> u64 {
    let of = |lanes| u64::from(_mm256_movemask_epi8(lanes).cast_unsigned());
    of(low) | of(high) << 32
}

#[target_feature(enable = "avx2")]
#[inline]
fn all_of(byte: u8) -> __m256i {
    _mm256_set1_epi8(byte.cast_signed())
}

/// Where [`ESCAPES`] holds each byte ([`super::place`]).
#[target_feature(enable = "avx2")]
#[inline]
fn place(lanes: __m256i) -> __m256i {
    // The bits a shift of two lanes at once brings in from the one beside are cut off with the rest.
    let halves = _mm256_xor_si256(lanes, _mm256_srli_epi16::<4>(lanes));
    _mm256_and_si256(halves, all_of(15))
}

#[target_feature(enable = "avx2")]
#[inline]
fn meant(block: Two, behind: u64) -> Option<Two> {
    const EACH: i64 = 0x0101_0101_0101_0101;
    let spelled = _mm256_broadcastsi128_si256(table(&ESCAPES.0));
    let stands = _mm256_broadcastsi128_si256(table(&ESCAPES.1));
    let weights = _mm256_set1_epi64x(0x8040_2010_0804_0201_u64.cast_signed());
    let behind = _mm256_set1_epi64x(behind.cast_signed());
    let mut wrong = _mm256_setzero_si256();
    let mut nth = 0;
    let all = block.map(|lanes| {
        // Each lane sees the byte of the mask that holds its own bit.
        let spread = _mm256_set_epi64x(
            (nth + 3) * EACH,
            (nth + 2) * EACH,
            (nth + 1) * EACH,
            nth * EACH,
        );
        nth += 4;
        let own = _mm256_and_si256(_mm256_shuffle_epi8(behind, spread), weights);
        let here = _mm256_cmpeq_epi8(own, weights);
        let place = place(lanes);
        let known = _mm256_cmpeq_epi8(_mm256_shuffle_epi8(spelled, place), lanes);
        wrong = _mm256_or_si256(wrong, _mm256_andnot_si256(known, here));
        _mm256_blendv_epi8(lanes, _mm256_shuffle_epi8(stands, place), here)
    });
    (_mm256_testz_si256(wrong, wrong) == 1).then_some(all)
}

// Here and not in the method: a closure there has no such feature, so each block took a call and a way
// through memory.
#[target_feature(enable = "avx2")]
#[inline]
fn joined(block: Two, further: Two, at: u32) -> Two {
    debug_assert!(at <= 64);
    let set = FROM.as_ptr().wrapping_add(64 - at as usize);
    let of = |nth: usize| {
        // SAFETY: `at` is 64 at most, so the 64 bytes read are inside the table.
        let set = unsafe { _mm256_loadu_si256(set.wrapping_add(32 * nth).cast()) };
        _mm256_blendv_epi8(block[nth], further[nth], set)
    };
    [of(0), of(1)]
}

#[target_feature(enable = "avx2")]
#[inline]
fn names_escape(block: Two) -> u64 {
    let low = _mm256_broadcastsi128_si256(table(&NAMES.0));
    let high = _mm256_broadcastsi128_si256(table(&NAMES.1));
    let half = all_of(15);
    !bits(block.map(|lanes| {
        let ends = _mm256_shuffle_epi8(low, _mm256_and_si256(lanes, half));
        let starts = _mm256_and_si256(_mm256_srli_epi16::<4>(lanes), half);
        let both = _mm256_and_si256(ends, _mm256_shuffle_epi8(high, starts));
        _mm256_cmpeq_epi8(both, _mm256_setzero_si256())
    }))
}

#[target_feature(enable = "avx2")]
#[inline]
fn quote_or_control(block: Two) -> u64 {
    let (quote, last) = (all_of(b'"'), all_of(0x1F));
    bits(block.map(|lanes| {
        let control = _mm256_cmpeq_epi8(_mm256_min_epu8(lanes, last), lanes);
        _mm256_or_si256(_mm256_cmpeq_epi8(lanes, quote), control)
    }))
}

#[target_feature(enable = "avx2")]
#[inline]
fn closed_up(block: Two, dropped: u64) -> [[u8; 8]; 8] {
    // A shuffle sees sixteen bytes: every other eight are the upper half of theirs.
    const UPPER: i64 = 0x0808_0808_0808_0808;
    let kept = |nth: u32| i64::from_le_bytes(KEPT[(dropped >> (8 * nth) & 0xFF) as usize]);
    let of = |lanes: __m256i, nth: u32| {
        let (low, high) = (kept(nth + 1) | UPPER, kept(nth + 3) | UPPER);
        _mm256_shuffle_epi8(
            lanes,
            _mm256_set_epi64x(high, kept(nth + 2), low, kept(nth)),
        )
    };
    let mut out = [[0; 8]; 8];
    let to = out.as_mut_ptr();
    // SAFETY: eight times eight bytes have room for the 64 written.
    unsafe {
        _mm256_storeu_si256(to.cast(), of(block[0], 0));
        _mm256_storeu_si256(to.wrapping_add(4).cast(), of(block[1], 4));
    }
    out
}

// SAFETY of every call below: only `on_avx2` makes an `Avx2`, on a CPU that has it.
impl Lanes for Avx2 {
    type Block = Two;

    #[inline(always)]
    fn load(self, block: &[u8; 64]) -> Two {
        // SAFETY: the array holds the bytes read, at any alignment.
        unsafe { [0, 32].map(|at| _mm256_loadu_si256(block.as_ptr().add(at).cast())) }
    }

    #[inline(always)]
    fn store(self, block: Two, to: &mut [u8; 64]) {
        for (lanes, to) in block.into_iter().zip(to.as_chunks_mut::<32>().0) {
            // SAFETY: the array has room for the bytes written.
            unsafe { _mm256_storeu_si256(to.as_mut_ptr().cast(), lanes) }
        }
    }

    #[inline(always)]
    fn is_plain(self, block: Two) -> bool {
        // SAFETY: as above.
        unsafe {
            let of = |lanes| {
                _mm256_or_si256(
                    _mm256_cmpeq_epi8(lanes, all_of(b'"')),
                    _mm256_cmpeq_epi8(lanes, all_of(b'\\')),
                )
            };
            let any = _mm256_or_si256(of(block[0]), of(block[1]));
            _mm256_testz_si256(any, any) == 1
        }
    }

    #[inline(always)]
    fn equal(self, block: Two, byte: u8) -> u64 {
        // SAFETY: as above.
        unsafe { bits(block.map(|lanes| _mm256_cmpeq_epi8(lanes, all_of(byte)))) }
    }

    #[inline(always)]
    fn quote_or_control(self, block: Two) -> u64 {
        // SAFETY: as above.
        unsafe { quote_or_control(block) }
    }

    #[inline(always)]
    fn names_escape(self, block: Two) -> u64 {
        // SAFETY: as above.
        unsafe { names_escape(block) }
    }

    #[inline(always)]
    fn meant(self, block: Two, behind: u64) -> Option<Two> {
        // SAFETY: as above.
        unsafe { meant(block, behind) }
    }

    #[inline(always)]
    fn joined(self, block: Two, further: Two, at: u32) -> Two {
        // SAFETY: as above.
        unsafe { joined(block, further, at) }
    }

    #[inline(always)]
    fn closed_up(self, block: Two, dropped: u64) -> [[u8; 8]; 8] {
        // SAFETY: as above.
        unsafe { closed_up(block, dropped) }
    }
}

#[target_feature(enable = "avx512f,avx512bw")]
#[inline]
fn all_64_of(byte: u8) -> __m512i {
    _mm512_set1_epi8(byte.cast_signed())
}

#[target_feature(enable = "avx512f,avx512bw")]
#[inline]
fn meant_64(block: __m512i, behind: u64) -> Option<__m512i> {
    let spelled = _mm512_broadcast_i32x4(table(&ESCAPES.0));
    let stands = _mm512_broadcast_i32x4(table(&ESCAPES.1));
    let halves = _mm512_xor_si512(block, _mm512_srli_epi16::<4>(block));
    let place = _mm512_and_si512(halves, all_64_of(15));
    let unknown = _mm512_mask_cmpneq_epi8_mask(behind, _mm512_shuffle_epi8(spelled, place), block);
    (unknown == 0).then(|| _mm512_mask_shuffle_epi8(block, behind, stands, place))
}

#[target_feature(enable = "avx512f,avx512bw")]
#[inline]
fn names_escape_64(block: __m512i) -> u64 {
    let low = _mm512_broadcast_i32x4(table(&NAMES.0));
    let high = _mm512_broadcast_i32x4(table(&NAMES.1));
    let half = all_64_of(15);
    let ends = _mm512_shuffle_epi8(low, _mm512_and_si512(block, half));
    let starts = _mm512_and_si512(_mm512_srli_epi16::<4>(block), half);
    _mm512_test_epi8_mask(ends, _mm512_shuffle_epi8(high, starts))
}

// SAFETY of every call below: only `on_avx512` makes an `Avx512`, on a CPU that has all it takes.
impl Lanes for Avx512 {
    type Block = __m512i;
    const SQUEEZES: bool = true;

    #[inline(always)]
    fn load(self, block: &[u8; 64]) -> __m512i {
        // SAFETY: the array holds the bytes read, at any alignment.
        unsafe { _mm512_loadu_si512(block.as_ptr().cast()) }
    }

    #[inline(always)]
    fn store(self, block: __m512i, to: &mut [u8; 64]) {
        // SAFETY: the array has room for the bytes written.
        unsafe { _mm512_storeu_si512(to.as_mut_ptr().cast(), block) }
    }

    #[inline(always)]
    fn is_plain(self, block: __m512i) -> bool {
        self.equal(block, b'"') | self.equal(block, b'\\') == 0
    }

    #[inline(always)]
    fn equal(self, block: __m512i, byte: u8) -> u64 {
        // SAFETY: as above.
        unsafe { _mm512_cmpeq_epi8_mask(block, all_64_of(byte)) }
    }

    #[inline(always)]
    fn quote_or_control(self, block: __m512i) -> u64 {
        // SAFETY: as above.
        self.equal(block, b'"') | unsafe { _mm512_cmplt_epu8_mask(block, all_64_of(b' ')) }
    }

    #[inline(always)]
    fn names_escape(self, block: __m512i) -> u64 {
        // SAFETY: as above.
        unsafe { names_escape_64(block) }
    }

    #[inline(always)]
    fn meant(self, block: __m512i, behind: u64) -> Option<__m512i> {
        // SAFETY: as above.
        unsafe { meant_64(block, behind) }
    }

    #[inline(always)]
    fn joined(self, block: __m512i, further: __m512i, at: u32) -> __m512i {
        // SAFETY: as above.
        unsafe { _mm512_mask_blend_epi8(u64::MAX.checked_shl(at).unwrap_or(0), block, further) }
    }

    #[inline(always)]
    fn squeezed(self, block: __m512i, kept: u64) -> __m512i {
        // SAFETY: as above.
        unsafe { _mm512_maskz_compress_epi8(kept, block) }
    }
}
