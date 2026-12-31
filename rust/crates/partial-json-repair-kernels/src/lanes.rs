//! 64 bytes at once: what the work on whole blocks of a text is made of, and which processor does it how.

/// Work on blocks, the same whoever has the lanes.
pub(crate) trait Work {
    type Done;
    fn run<L: Lanes>(self, lanes: L) -> Self::Done;
}

/// `work` done on the lanes of this processor. `Err`: it has none that would pay.
#[inline(always)]
pub(crate) fn on_lanes<W: Work>(work: W) -> Result<W::Done, W> {
    #[cfg(all(
        any(feature = "simd", feature = "simd-index"),
        target_arch = "aarch64",
        target_feature = "neon"
    ))]
    return Ok(neon::run(work));
    #[cfg(all(feature = "simd", feature = "std", target_arch = "x86_64"))]
    return ssse3::run(work);
    #[allow(unreachable_code, reason = "on the targets without lanes")]
    Err(work)
}

/// The bytes of a block that a backslash escapes. `first`: 1 when its first byte is one, and then whether the
/// next block's is.
#[inline(always)]
pub(crate) fn behind_backslash(backslash: u64, first: &mut u64) -> u64 {
    const EVEN: u64 = 0x5555_5555_5555_5555;
    // One that is escaped itself starts nothing.
    let backslash = backslash & !*first;
    let follows = backslash << 1 | *first;
    let odd_starts = backslash & !EVEN & !follows;
    let (even, over) = odd_starts.overflowing_add(backslash);
    *first = u64::from(over);
    (EVEN ^ even << 1) & follows
}

/// For each set of the eight bytes of half a register, the places of those outside it, in order.
static KEPT: [[u8; 8]; 256] = {
    let mut kept = [[0; 8]; 256];
    let mut set = 0;
    while set < 256 {
        let (mut from, mut to) = (0, 0);
        while from < 8 {
            if set >> from & 1 == 0 {
                kept[set][to] = from;
                to += 1;
            }
            from += 1;
        }
        set += 1;
    }
    kept
};

/// The 64 bytes from place `64 - at` on: the lanes of a block from `at` on are set.
static FROM: [u8; 128] = {
    let mut set = [0; 128];
    let mut at = 64;
    while at < 128 {
        set[at] = 0xFF;
        at += 1;
    }
    set
};

/// Where a byte that may stand behind a backslash is looked up: its halves combined tell all but `\f` apart.
const fn place(byte: u8) -> usize {
    ((byte ^ byte >> 4) & 15) as usize
}

/// The bytes that spell an escape with the backslash before them, each at its [`place`], and what they stand
/// for. Not `\f`, which shares its place with `\"`, nor `\u`: whoever reads one escape at a time takes those.
pub(crate) const ESCAPES: ([u8; 16], [u8; 16]) = {
    // What stands nowhere else is found nowhere: no byte at place 1 is a zero.
    let (mut spelled, mut meant) = ([0; 16], [0; 16]);
    let pairs = *b"\"\"\\\\//b\x08n\nr\rt\t";
    let mut at = 0;
    while at < pairs.len() {
        let to = place(pairs[at]);
        assert!(spelled[to] == 0);
        (spelled[to], meant[to]) = (pairs[at], pairs[at + 1]);
        at += 2;
    }
    (spelled, meant)
};

/// The bytes that make a whole escape with a backslash before them, by their lower and their upper half: a byte
/// is one where the two have a bit in common.
const NAMES: ([u8; 16], [u8; 16]) = {
    let (mut low, mut high) = ([0; 16], [0; 16]);
    let bytes = *b"\"\\/bfnrt";
    let mut at = 0;
    while at < bytes.len() {
        let (starts, ends) = (bytes[at] as usize >> 4, bytes[at] as usize & 15);
        // One bit for each upper half: 2, 5, 6 and 7 differ in their last three bits.
        let bit = 1 << (starts & 7);
        low[ends] |= bit;
        high[starts] |= bit;
        at += 1;
    }
    (low, high)
};

/// What one kind of processor does with 64 bytes at once.
pub(crate) trait Lanes: Copy {
    type Block: Copy;

    fn load(self, block: &[u8; 64]) -> Self::Block;
    fn store(self, block: Self::Block, to: &mut [u8; 64]);
    /// Whether neither a quote nor a backslash is in it.
    fn is_plain(self, block: Self::Block) -> bool;
    /// The places of `byte`, the first one lowest.
    fn equal(self, block: Self::Block, byte: u8) -> u64;
    /// The places of quotes and of raw control bytes.
    fn quote_or_control(self, block: Self::Block) -> u64;
    /// The places of the bytes that make a whole escape with a backslash before them: all of them but `u`.
    fn names_escape(self, block: Self::Block) -> u64;
    /// The bytes at the places in `behind` as what they stand for behind a backslash; `None`: one of them
    /// is not among [`ESCAPES`].
    fn meant(self, block: Self::Block, behind: u64) -> Option<Self::Block>;
    /// `block` with the lanes from `at` on, 64 at most, out of `further`.
    fn joined(self, block: Self::Block, further: Self::Block, at: u32) -> Self::Block;
    /// Each eight bytes without those in `dropped`, moved together.
    fn closed_up(self, block: Self::Block, dropped: u64) -> [[u8; 8]; 8];
}

#[cfg(all(
    any(feature = "simd", feature = "simd-index"),
    target_arch = "aarch64",
    target_feature = "neon"
))]
#[allow(
    unsafe_code,
    clippy::multiple_unsafe_ops_per_block,
    reason = "NEON on registers, loads and stores of whole arrays; the feature is enabled at compile time"
)]
mod neon {
    use super::{ESCAPES, FROM, KEPT, NAMES};
    use core::arch::aarch64::{
        uint8x16_t, uint8x16x4_t, vandq_u8, vbicq_u8, vbslq_u8, vceqq_u8, vcltq_u8, vcreate_u8,
        vdupq_n_u8, vdupq_n_u64, veorq_u8, vget_lane_u64, vgetq_lane_u64, vld1q_u8, vld1q_u8_x4,
        vmaxvq_u8, vorrq_u8, vpaddq_u8, vqtbl1_u8, vqtbl1q_u8, vreinterpret_u64_u8,
        vreinterpretq_u8_u64, vreinterpretq_u64_u8, vshrq_n_u8, vst1q_u8_x4, vtstq_u8,
    };

    #[derive(Clone, Copy)]
    struct Neon;

    #[inline(always)]
    pub(super) fn run<W: super::Work>(work: W) -> W::Done {
        work.run(Neon)
    }

    const WEIGHTS: u64 = 0x8040_2010_0804_0201;

    /// Bit `n` tells whether lane `n` is set.
    #[inline(always)]
    fn bits(set: uint8x16x4_t) -> u64 {
        // SAFETY: registers alone; NEON is enabled for this build (module `cfg`).
        unsafe {
            let weights = vreinterpretq_u8_u64(vdupq_n_u64(WEIGHTS));
            let of = |set: uint8x16_t| vandq_u8(set, weights);
            let low = vpaddq_u8(of(set.0), of(set.1));
            let both = vpaddq_u8(low, vpaddq_u8(of(set.2), of(set.3)));
            vgetq_lane_u64::<0>(vreinterpretq_u64_u8(vpaddq_u8(both, both)))
        }
    }

    impl super::Lanes for Neon {
        type Block = uint8x16x4_t;

        #[inline(always)]
        fn load(self, block: &[u8; 64]) -> uint8x16x4_t {
            // SAFETY: the array holds the bytes read.
            unsafe { vld1q_u8_x4(block.as_ptr()) }
        }

        #[inline(always)]
        fn store(self, block: uint8x16x4_t, to: &mut [u8; 64]) {
            // SAFETY: the array has room for the bytes written.
            unsafe { vst1q_u8_x4(to.as_mut_ptr(), block) }
        }

        #[inline(always)]
        fn is_plain(self, block: uint8x16x4_t) -> bool {
            // SAFETY: registers alone; NEON is enabled for this build (module `cfg`).
            unsafe {
                let (quote, backslash) = (vdupq_n_u8(b'"'), vdupq_n_u8(b'\\'));
                let of = |lanes| vorrq_u8(vceqq_u8(lanes, quote), vceqq_u8(lanes, backslash));
                let any = vorrq_u8(
                    vorrq_u8(of(block.0), of(block.1)),
                    vorrq_u8(of(block.2), of(block.3)),
                );
                vmaxvq_u8(any) == 0
            }
        }

        #[inline(always)]
        fn equal(self, block: uint8x16x4_t, byte: u8) -> u64 {
            // SAFETY: registers alone; NEON is enabled for this build (module `cfg`).
            unsafe {
                let byte = vdupq_n_u8(byte);
                let of = |lanes| vceqq_u8(lanes, byte);
                bits(uint8x16x4_t(
                    of(block.0),
                    of(block.1),
                    of(block.2),
                    of(block.3),
                ))
            }
        }

        #[inline(always)]
        fn quote_or_control(self, block: uint8x16x4_t) -> u64 {
            // SAFETY: as above.
            unsafe {
                let (quote, space) = (vdupq_n_u8(b'"'), vdupq_n_u8(b' '));
                let of = |lanes| vorrq_u8(vceqq_u8(lanes, quote), vcltq_u8(lanes, space));
                bits(uint8x16x4_t(
                    of(block.0),
                    of(block.1),
                    of(block.2),
                    of(block.3),
                ))
            }
        }

        #[inline(always)]
        fn names_escape(self, block: uint8x16x4_t) -> u64 {
            // SAFETY: as above, and loads of whole tables.
            unsafe {
                let (low, high) = (vld1q_u8(NAMES.0.as_ptr()), vld1q_u8(NAMES.1.as_ptr()));
                let of = |lanes: uint8x16_t| {
                    let ends = vqtbl1q_u8(low, vandq_u8(lanes, vdupq_n_u8(15)));
                    vtstq_u8(ends, vqtbl1q_u8(high, vshrq_n_u8::<4>(lanes)))
                };
                bits(uint8x16x4_t(
                    of(block.0),
                    of(block.1),
                    of(block.2),
                    of(block.3),
                ))
            }
        }

        #[inline(always)]
        fn meant(self, block: uint8x16x4_t, behind: u64) -> Option<uint8x16x4_t> {
            // SAFETY: registers alone, and loads of whole tables.
            unsafe {
                let (spelled, stands) =
                    (vld1q_u8(ESCAPES.0.as_ptr()), vld1q_u8(ESCAPES.1.as_ptr()));
                let weights = vreinterpretq_u8_u64(vdupq_n_u64(WEIGHTS));
                let behind = vreinterpretq_u8_u64(vdupq_n_u64(behind));
                let mut wrong = vdupq_n_u8(0);
                let mut of = |lanes: uint8x16_t, first: u64| {
                    let spread = vreinterpretq_u8_u64(vcombine(first));
                    let here = vtstq_u8(vqtbl1q_u8(behind, spread), weights);
                    let place = vandq_u8(veorq_u8(lanes, vshrq_n_u8::<4>(lanes)), vdupq_n_u8(15));
                    let known = vceqq_u8(vqtbl1q_u8(spelled, place), lanes);
                    wrong = vorrq_u8(wrong, vbicq_u8(here, known));
                    vbslq_u8(here, vqtbl1q_u8(stands, place), lanes)
                };
                let all = uint8x16x4_t(
                    of(block.0, 0),
                    of(block.1, 2),
                    of(block.2, 4),
                    of(block.3, 6),
                );
                (vmaxvq_u8(wrong) == 0).then_some(all)
            }
        }

        #[inline(always)]
        fn joined(self, block: uint8x16x4_t, further: uint8x16x4_t, at: u32) -> uint8x16x4_t {
            debug_assert!(at <= 64);
            // SAFETY: `at` is 64 at most, so the 64 bytes read are inside the table; else registers alone.
            unsafe {
                let set = vld1q_u8_x4(FROM.as_ptr().add(64 - at as usize));
                uint8x16x4_t(
                    vbslq_u8(set.0, further.0, block.0),
                    vbslq_u8(set.1, further.1, block.1),
                    vbslq_u8(set.2, further.2, block.2),
                    vbslq_u8(set.3, further.3, block.3),
                )
            }
        }

        #[inline(always)]
        fn closed_up(self, block: uint8x16x4_t, dropped: u64) -> [[u8; 8]; 8] {
            // SAFETY: registers alone; NEON is enabled for this build (module `cfg`).
            unsafe {
                let of = |lanes: uint8x16_t, nth: u32| {
                    let kept = u64::from_le_bytes(KEPT[(dropped >> (8 * nth) & 0xFF) as usize]);
                    let kept = kept
                        | if nth % 2 == 1 {
                            0x0808_0808_0808_0808
                        } else {
                            0
                        };
                    let eight = vqtbl1_u8(lanes, vcreate_u8(kept));
                    vget_lane_u64::<0>(vreinterpret_u64_u8(eight)).to_le_bytes()
                };
                [
                    of(block.0, 0),
                    of(block.0, 1),
                    of(block.1, 2),
                    of(block.1, 3),
                    of(block.2, 4),
                    of(block.2, 5),
                    of(block.3, 6),
                    of(block.3, 7),
                ]
            }
        }
    }

    /// Byte `first` in the lower eight lanes, the one behind it in the others.
    #[inline(always)]
    fn vcombine(first: u64) -> core::arch::aarch64::uint64x2_t {
        const EACH: u64 = 0x0101_0101_0101_0101;
        // SAFETY: registers alone.
        unsafe {
            core::arch::aarch64::vcombine_u64(
                core::arch::aarch64::vcreate_u64(first * EACH),
                core::arch::aarch64::vcreate_u64((first + 1) * EACH),
            )
        }
    }
}

#[cfg(all(feature = "simd", feature = "std", target_arch = "x86_64"))]
#[allow(
    unsafe_code,
    clippy::multiple_unsafe_ops_per_block,
    reason = "SSSE3 on registers, loads and stores of whole arrays; the CPU was asked first"
)]
mod ssse3 {
    use super::{ESCAPES, FROM, KEPT, NAMES};
    use core::arch::x86_64::{
        __m128i, _mm_and_si128, _mm_andnot_si128, _mm_cmpeq_epi8, _mm_cvtsi128_si64,
        _mm_loadl_epi64, _mm_loadu_si128, _mm_min_epu8, _mm_movemask_epi8, _mm_or_si128,
        _mm_set_epi64x, _mm_set1_epi8, _mm_set1_epi64x, _mm_setzero_si128, _mm_shuffle_epi8,
        _mm_srli_epi16, _mm_storeu_si128, _mm_xor_si128,
    };

    /// `Err`: this CPU cannot.
    #[inline]
    pub(super) fn run<W: super::Work>(work: W) -> Result<W::Done, W> {
        #[target_feature(enable = "ssse3,popcnt")]
        fn on<W: super::Work>(work: W) -> W::Done {
            work.run(Ssse3(()))
        }
        if std::is_x86_feature_detected!("ssse3") && std::is_x86_feature_detected!("popcnt") {
            // SAFETY: the CPU has just been found to have both.
            return Ok(unsafe { on(work) });
        }
        Err(work)
    }

    /// Made in `run` alone.
    #[derive(Clone, Copy)]
    struct Ssse3(());

    type Block = [__m128i; 4];

    #[target_feature(enable = "ssse3")]
    #[inline]
    fn bits(block: Block) -> u64 {
        let [a, b, c, d] = block.map(|lanes| u64::from(_mm_movemask_epi8(lanes).cast_unsigned()));
        a | b << 16 | c << 32 | d << 48
    }

    #[target_feature(enable = "ssse3")]
    #[inline]
    fn picked(set: __m128i, one: __m128i, other: __m128i) -> __m128i {
        _mm_or_si128(_mm_and_si128(set, one), _mm_andnot_si128(set, other))
    }

    #[target_feature(enable = "ssse3")]
    #[inline]
    fn meant(block: Block, behind: u64) -> Option<Block> {
        // SAFETY: loads of whole tables.
        let (spelled, stands) = unsafe {
            (
                _mm_loadu_si128(ESCAPES.0.as_ptr().cast()),
                _mm_loadu_si128(ESCAPES.1.as_ptr().cast()),
            )
        };
        const EACH: i64 = 0x0101_0101_0101_0101;
        let weights = _mm_set1_epi64x(0x8040_2010_0804_0201_u64.cast_signed());
        let behind = _mm_set1_epi64x(behind.cast_signed());
        let mut wrong = _mm_setzero_si128();
        let mut nth = 0;
        let all = block.map(|lanes| {
            // Each lane sees the byte of the mask that holds its own bit.
            let spread = _mm_set_epi64x((nth + 1) * EACH, nth * EACH);
            nth += 2;
            let own = _mm_and_si128(_mm_shuffle_epi8(behind, spread), weights);
            let here = _mm_cmpeq_epi8(own, weights);
            // The bits a shift of eight lanes at once brings in from the one beside are cut off with the rest.
            let place = _mm_xor_si128(lanes, _mm_srli_epi16::<4>(lanes));
            let place = _mm_and_si128(place, _mm_set1_epi8(15));
            let known = _mm_cmpeq_epi8(_mm_shuffle_epi8(spelled, place), lanes);
            wrong = _mm_or_si128(wrong, _mm_andnot_si128(known, here));
            picked(here, _mm_shuffle_epi8(stands, place), lanes)
        });
        (_mm_movemask_epi8(wrong) == 0).then_some(all)
    }

    #[target_feature(enable = "ssse3")]
    #[inline]
    fn names_escape(block: Block) -> u64 {
        // SAFETY: loads of whole tables.
        let (low, high) = unsafe {
            (
                _mm_loadu_si128(NAMES.0.as_ptr().cast()),
                _mm_loadu_si128(NAMES.1.as_ptr().cast()),
            )
        };
        let half = _mm_set1_epi8(15);
        !bits(block.map(|lanes| {
            let ends = _mm_shuffle_epi8(low, _mm_and_si128(lanes, half));
            let starts = _mm_and_si128(_mm_srli_epi16::<4>(lanes), half);
            let both = _mm_and_si128(ends, _mm_shuffle_epi8(high, starts));
            _mm_cmpeq_epi8(both, _mm_setzero_si128())
        }))
    }

    #[target_feature(enable = "ssse3")]
    #[inline]
    fn closed_up(block: Block, dropped: u64) -> [[u8; 8]; 8] {
        let mut out = [[0; 8]; 8];
        let sets = dropped.to_le_bytes();
        for (nth, eight) in out.iter_mut().enumerate() {
            // SAFETY: a load of a whole table entry.
            let kept = unsafe { _mm_loadl_epi64(KEPT[usize::from(sets[nth])].as_ptr().cast()) };
            let kept = _mm_or_si128(kept, _mm_set1_epi8(if nth % 2 == 1 { 8 } else { 0 }));
            let moved = _mm_shuffle_epi8(block[nth / 2], kept);
            *eight = _mm_cvtsi128_si64(moved).to_le_bytes();
        }
        out
    }

    // SAFETY of every call below: only `run` makes an `Ssse3`, on a CPU that has it.
    impl super::Lanes for Ssse3 {
        type Block = Block;

        #[inline(always)]
        fn load(self, block: &[u8; 64]) -> Block {
            let at = |nth: usize| block.as_ptr().wrapping_add(16 * nth).cast();
            // SAFETY: the array holds the bytes read, at any alignment.
            unsafe { [0, 1, 2, 3].map(|nth| _mm_loadu_si128(at(nth))) }
        }

        #[inline(always)]
        fn store(self, block: Block, to: &mut [u8; 64]) {
            for (nth, lanes) in block.into_iter().enumerate() {
                // SAFETY: the array has room for the bytes written.
                unsafe { _mm_storeu_si128(to.as_mut_ptr().add(16 * nth).cast(), lanes) }
            }
        }

        #[inline(always)]
        fn is_plain(self, block: Block) -> bool {
            // SAFETY: registers alone, of the SSE2 every such CPU has.
            unsafe {
                let of = |lanes| {
                    _mm_or_si128(
                        _mm_cmpeq_epi8(lanes, _mm_set1_epi8(b'"'.cast_signed())),
                        _mm_cmpeq_epi8(lanes, _mm_set1_epi8(b'\\'.cast_signed())),
                    )
                };
                let [a, b, c, d] = block;
                let any = _mm_or_si128(_mm_or_si128(of(a), of(b)), _mm_or_si128(of(c), of(d)));
                _mm_movemask_epi8(any) == 0
            }
        }

        #[inline(always)]
        fn equal(self, block: Block, byte: u8) -> u64 {
            // SAFETY: as above.
            unsafe {
                let byte = _mm_set1_epi8(byte.cast_signed());
                bits(block.map(|lanes| _mm_cmpeq_epi8(lanes, byte)))
            }
        }

        #[inline(always)]
        fn quote_or_control(self, block: Block) -> u64 {
            // SAFETY: as above.
            unsafe {
                let (quote, last) = (_mm_set1_epi8(b'"'.cast_signed()), _mm_set1_epi8(0x1F));
                bits(block.map(|lanes| {
                    let control = _mm_cmpeq_epi8(_mm_min_epu8(lanes, last), lanes);
                    _mm_or_si128(_mm_cmpeq_epi8(lanes, quote), control)
                }))
            }
        }

        #[inline(always)]
        fn names_escape(self, block: Block) -> u64 {
            // SAFETY: as above.
            unsafe { names_escape(block) }
        }

        #[inline(always)]
        fn meant(self, block: Block, behind: u64) -> Option<Block> {
            // SAFETY: as above.
            unsafe { meant(block, behind) }
        }

        #[inline(always)]
        fn joined(self, block: Block, next: Block, at: u32) -> Block {
            debug_assert!(at <= 64);
            // SAFETY: `at` is 64 at most, so the 64 bytes read are inside the table; else as above.
            unsafe {
                let set = FROM.as_ptr().add(64 - at as usize);
                [0, 1, 2, 3].map(|nth| {
                    let set = _mm_loadu_si128(set.add(16 * nth).cast());
                    picked(set, next[nth], block[nth])
                })
            }
        }

        #[inline(always)]
        fn closed_up(self, block: Block, dropped: u64) -> [[u8; 8]; 8] {
            // SAFETY: as above.
            unsafe { closed_up(block, dropped) }
        }
    }
}
