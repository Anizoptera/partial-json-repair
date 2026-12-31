//! NEON backend, 16 lanes. NEON is part of the aarch64 baseline, so selection is static.
//!
//! Every intrinsic call is unsafe, not only the load: Rust 1.99 still requires the CALLING function
//! to list the feature in `#[target_feature]` even when the build enables it, and trait methods
//! cannot carry that attribute. The module compiles only when `target_feature = "neon"` is on, so
//! each non-load `SAFETY` comment rests on a compile-time fact, not on a runtime check.
//!
//! The kernels `simd-index` turns on (`text_stop`, `stage1_masks`, `nesting`) each won where they are
//! called. The rest of the tier, `string_stop`, `skip_ws`, `digit_run` and `classify64`, is not shown
//! to beat the safe `array::a16` tier, which this crate requires of every unsafe tier. Apple M4,
//! whole parses (`rust/bench/ab.ts`, 5 paired runs, the core built with and without `simd`): transcript
//! lines 1.04–1.07× SLOWER with this module, every other row within noise.
//! Other arm64 families (GitHub's arm64 Linux runners, Graviton) are unmeasured; delete each
//! kernel here once those agree, never on this one CPU alone (`rust/bench/AGENTS.md`).

use core::arch::aarch64::{
    uint8x16_t, vaddv_u8, vandq_u8, vceqq_u8, vcltq_s8, vcltq_u8, vdupq_n_s8, vdupq_n_u8,
    vdupq_n_u64, vget_high_u8, vget_lane_u64, vget_low_u8, vld1q_u8, vorrq_u8, vqtbl1q_u8,
    vreinterpret_u64_u8, vreinterpretq_s8_u8, vreinterpretq_u8_u64, vreinterpretq_u16_u8,
    vshrn_n_u16,
};

use crate::Vector;

#[derive(Clone, Copy)]
pub(crate) struct Neon(uint8x16_t);

impl Vector<16> for Neon {
    #[inline(always)]
    fn load(bytes: &[u8; 16]) -> Self {
        // SAFETY: `bytes` is a reference to exactly 16 initialised bytes, which is the read
        // `vld1q_u8` performs; it has no alignment requirement beyond `u8`.
        Self(unsafe { vld1q_u8(bytes.as_ptr()) })
    }

    #[inline(always)]
    fn eq(self, byte: u8) -> Self {
        // SAFETY: NEON is enabled for this build (module `cfg`).
        let splat = unsafe { vdupq_n_u8(byte) };
        // SAFETY: NEON is enabled for this build (module `cfg`).
        Self(unsafe { vceqq_u8(self.0, splat) })
    }

    #[inline(always)]
    fn lt(self, bound: u8) -> Self {
        // SAFETY: NEON is enabled for this build (module `cfg`).
        let splat = unsafe { vdupq_n_u8(bound) };
        // SAFETY: NEON is enabled for this build (module `cfg`).
        Self(unsafe { vcltq_u8(self.0, splat) })
    }

    #[inline(always)]
    fn beyond_ascii(self) -> Self {
        Self(below(self.0, 0))
    }

    #[inline(always)]
    fn or(self, other: Self) -> Self {
        // SAFETY: NEON is enabled for this build (module `cfg`).
        Self(unsafe { vorrq_u8(self.0, other.0) })
    }

    #[inline(always)]
    fn and(self, other: Self) -> Self {
        // SAFETY: NEON is enabled for this build (module `cfg`).
        Self(unsafe { vandq_u8(self.0, other.0) })
    }

    #[inline(always)]
    fn movemask(self) -> u64 {
        // NEON has no movemask. Keep lane i's weight 2^(i % 8) (the u64 splat puts bytes
        // 01 02 04 .. 80 in each half, little-endian), then a horizontal add per half sums
        // distinct powers of two, which is their OR.
        // SAFETY: NEON is enabled for this build (module `cfg`).
        let splat = unsafe { vdupq_n_u64(0x8040_2010_0804_0201) };
        // SAFETY: NEON is enabled for this build (module `cfg`).
        let weights = unsafe { vreinterpretq_u8_u64(splat) };
        // SAFETY: NEON is enabled for this build (module `cfg`).
        let weighted = unsafe { vandq_u8(self.0, weights) };
        // SAFETY: NEON is enabled for this build (module `cfg`).
        let low_half = unsafe { vget_low_u8(weighted) };
        // SAFETY: NEON is enabled for this build (module `cfg`).
        let high_half = unsafe { vget_high_u8(weighted) };
        // SAFETY: NEON is enabled for this build (module `cfg`).
        let low = u64::from(unsafe { vaddv_u8(low_half) });
        // SAFETY: NEON is enabled for this build (module `cfg`).
        let high = u64::from(unsafe { vaddv_u8(high_half) });
        low | (high << 8)
    }
}

crate::kernels::entry_points!(Neon, 16);

/// The three stage-1 masks of one 64-byte block (`crate::stage1_masks`), at the cost the
/// structural index needs: only the classes stage 1 reads, and ONE
/// reduction per mask over all four 16-byte vectors (the pairwise-add tree simdjson uses on NEON),
/// where `classify64` reduces each vector separately and builds five masks. NEON has no movemask,
/// so the reduction is most of a classification's cost; the tree turns 4 x 6 horizontal ops per mask
/// into 4 ANDs and 4 pairwise adds.
#[inline]
pub(crate) fn stage1_masks(block: &[u8; 64]) -> crate::Stage1 {
    // Lane i of each vector carries weight 2^(i % 8); four pairwise adds fold 4 x 16 lanes into
    // 8 bytes, each byte the OR of 8 distinct powers of two, so the 64-bit lane IS the bitmask.
    const WEIGHTS: [u8; 16] = [1, 2, 4, 8, 16, 32, 64, 128, 1, 2, 4, 8, 16, 32, 64, 128];
    let weights = Neon::load(&WEIGHTS).0;
    let (chunks, _) = block.as_chunks::<16>();
    let v: [uint8x16_t; 4] = core::array::from_fn(|i| Neon::load(&chunks[i]).0);
    let reduce = |m: [uint8x16_t; 4]| -> u64 {
        let a = pairwise(and(m[0], weights), and(m[1], weights));
        let b = pairwise(and(m[2], weights), and(m[3], weights));
        let c = pairwise(a, b);
        low_u64(pairwise(c, c))
    };
    let structural = |x: uint8x16_t| {
        // `| 0x20` maps `[` onto `{` and `]` onto `}` and nothing else onto either, so two
        // compares cover the four brackets.
        let folded = or(x, splat(0x20));
        or(
            or(eq(folded, b'{'), eq(folded, b'}')),
            or(eq(x, b':'), eq(x, b',')),
        )
    };
    crate::Stage1 {
        quote: reduce(v.map(|x| eq(x, b'"'))),
        backslash: reduce(v.map(|x| eq(x, b'\\'))),
        structural: reduce(v.map(structural)),
        space: reduce(v.map(|x| {
            or(
                or(eq(x, b' '), eq(x, b'\t')),
                or(eq(x, b'\n'), eq(x, b'\r')),
            )
        })),
        control: reduce(v.map(|x| lt(x, 0x20))),
    }
}

/// [`stage1_masks`] plus one caller-chosen byte class in the same pass (`crate::stage1_masks_with`):
/// a search tests a label's first byte in the vector, so only an opening quote followed by that
/// byte reaches the scalar label compare (a per-quote compare cost more than two memmem passes on
/// string-dense input: `proto-select-fused` 3.74/B against 3.21/B on ladder/65536).
#[inline]
pub(crate) fn stage1_masks_with(block: &[u8; 64], extra: u8) -> (crate::Stage1, u64) {
    const WEIGHTS: [u8; 16] = [1, 2, 4, 8, 16, 32, 64, 128, 1, 2, 4, 8, 16, 32, 64, 128];
    let weights = Neon::load(&WEIGHTS).0;
    let (chunks, _) = block.as_chunks::<16>();
    let v: [uint8x16_t; 4] = core::array::from_fn(|i| Neon::load(&chunks[i]).0);
    let reduce = |m: [uint8x16_t; 4]| -> u64 {
        let a = pairwise(and(m[0], weights), and(m[1], weights));
        let b = pairwise(and(m[2], weights), and(m[3], weights));
        let c = pairwise(a, b);
        low_u64(pairwise(c, c))
    };
    (stage1_masks(block), reduce(v.map(|x| eq(x, extra))))
}

/// [`crate::stage1_masks_search`]: the extra byte and `byte & 0xD9 == 0x59` (brackets once
/// intersected with the structural mask) in the same pass.
pub(crate) fn stage1_masks_search(block: &[u8; 64], extra: u8) -> (crate::Stage1, u64, u64) {
    const WEIGHTS: [u8; 16] = [1, 2, 4, 8, 16, 32, 64, 128, 1, 2, 4, 8, 16, 32, 64, 128];
    let weights = Neon::load(&WEIGHTS).0;
    let (chunks, _) = block.as_chunks::<16>();
    let v: [uint8x16_t; 4] = core::array::from_fn(|i| Neon::load(&chunks[i]).0);
    let reduce = |m: [uint8x16_t; 4]| -> u64 {
        let a = pairwise(and(m[0], weights), and(m[1], weights));
        let b = pairwise(and(m[2], weights), and(m[3], weights));
        let c = pairwise(a, b);
        low_u64(pairwise(c, c))
    };
    let stage1 = stage1_masks(block);
    let brackets = reduce(v.map(|x| eq(and(x, splat(0xD9)), 0x59))) & stage1.structural;
    (stage1, reduce(v.map(|x| eq(x, extra))), brackets)
}

/// [`crate::string_stop`] of sixteen bytes or more: one block of sixteen, where most strings end, then
/// 64 at a time, asked once whether any of them stops. Out of line, since some twenty scans call it.
/// `ASCII`: a byte beyond ASCII stops it too, as one below a space does in a signed comparison.
#[inline(never)]
pub(crate) fn text_stop<const ASCII: bool>(bytes: &[u8]) -> usize {
    // Each stop byte stands at its low half. The others name a byte whose low half is another, so
    // nothing equals them.
    const STOPS: [u8; 16] = {
        let mut stops = [0xff; 16];
        stops[0xf] = 0;
        stops[0x2] = b'"';
        stops[0x7] = b'\'';
        stops[0xc] = b'\\';
        stops
    };
    let stops = Neon::load(&STOPS).0;
    let hits = |x: uint8x16_t| {
        let low = if ASCII { below(x, 0x20) } else { lt(x, 0x20) };
        or(low, equal(x, look_up(stops, and(x, splat(0xf)))))
    };
    let Some(last) = bytes.len().checked_sub(16) else {
        // The first bytes and the last ones, which meet or overlap, in one block. A block padded to
        // sixteen took a dozen times the scan, in calls that clear and copy memory.
        let (block, half) =
            if let (Some(first), Some(last)) = (bytes.first_chunk(), bytes.last_chunk()) {
                let (first, last) = (u64::from_le_bytes(*first), u64::from_le_bytes(*last));
                (u128::from(first) | u128::from(last) << 64, 8)
            } else if let (Some(first), Some(last)) = (bytes.first_chunk(), bytes.last_chunk()) {
                let (first, last) = (u32::from_le_bytes(*first), u32::from_le_bytes(*last));
                let both = u64::from(first) | u64::from(last) << 32;
                // The bytes behind them stop nothing.
                (
                    u128::from(both) | u128::from(u64::MAX / 0xff * 0x7f) << 64,
                    4,
                )
            } else {
                let stop =
                    |&b: &u8| b < 0x20 || ASCII && b >= 0x80 || matches!(b, b'"' | b'\'' | b'\\');
                return bytes.iter().position(stop).unwrap_or(bytes.len());
            };
        return match first_lane(hits(Neon::load(&block.to_le_bytes()).0)) {
            Some(lane) if lane < half => lane,
            Some(lane) => bytes.len() + lane - 2 * half,
            None => bytes.len(),
        };
    };
    let hit_at = |at: usize| {
        let block = bytes[at..].first_chunk().map(|block| Neon::load(block).0);
        block.and_then(|block| first_lane(hits(block)).map(|lane| at + lane))
    };
    if let Some(hit) = hit_at(0) {
        return hit;
    }
    let mut at = 16;
    while let Some(block) = bytes.get(at..).and_then(|rest| rest.first_chunk::<64>()) {
        let (parts, _) = block.as_chunks::<16>();
        let found: [uint8x16_t; 4] = core::array::from_fn(|i| hits(Neon::load(&parts[i]).0));
        let any = or(or(found[0], found[1]), or(found[2], found[3]));
        if low_u64(pairwise(any, any)) != 0 {
            for (part, found) in found.into_iter().enumerate() {
                if let Some(lane) = first_lane(found) {
                    return at + 16 * part + lane;
                }
            }
        }
        at += 64;
    }
    while at < last {
        if let Some(hit) = hit_at(at) {
            return hit;
        }
        at += 16;
    }
    // The last sixteen again reach over bytes that stop nothing.
    hit_at(last).unwrap_or(bytes.len())
}

/// The first lane of a mask that is set. Half a byte of each lane is kept, which is what NEON has for a
/// movemask.
#[inline(always)]
fn first_lane(mask: uint8x16_t) -> Option<usize> {
    // SAFETY: register-only NEON op; NEON is enabled for this build (module `cfg`).
    let pairs = unsafe { vreinterpretq_u16_u8(mask) };
    // SAFETY: as above.
    let halves = unsafe { vshrn_n_u16::<4>(pairs) };
    // SAFETY: as above.
    let word = unsafe { vreinterpret_u64_u8(halves) };
    // SAFETY: as above; lane 0 of 1 exists.
    let bits = unsafe { vget_lane_u64::<0>(word) };
    (bits != 0).then(|| bits.trailing_zeros() as usize / 4)
}

#[inline(always)]
fn equal(a: uint8x16_t, b: uint8x16_t) -> uint8x16_t {
    // SAFETY: register-only NEON op; NEON is enabled for this build (module `cfg`).
    unsafe { vceqq_u8(a, b) }
}
#[inline(always)]
fn look_up(table: uint8x16_t, at: uint8x16_t) -> uint8x16_t {
    // SAFETY: register-only NEON op; NEON is enabled for this build (module `cfg`).
    unsafe { vqtbl1q_u8(table, at) }
}

// One intrinsic per helper, so each `unsafe` carries one justification (Clippy
// `multiple_unsafe_ops_per_block`). None touches memory; NEON is enabled for this build (module
// `cfg`), which is the only precondition of each.
#[inline(always)]
fn and(a: uint8x16_t, b: uint8x16_t) -> uint8x16_t {
    // SAFETY: register-only NEON op; NEON is enabled for this build (module `cfg`).
    unsafe { vandq_u8(a, b) }
}
#[inline(always)]
fn or(a: uint8x16_t, b: uint8x16_t) -> uint8x16_t {
    // SAFETY: register-only NEON op; NEON is enabled for this build (module `cfg`).
    unsafe { vorrq_u8(a, b) }
}
#[inline(always)]
fn splat(byte: u8) -> uint8x16_t {
    // SAFETY: register-only NEON op; NEON is enabled for this build (module `cfg`).
    unsafe { vdupq_n_u8(byte) }
}
#[inline(always)]
fn eq(a: uint8x16_t, byte: u8) -> uint8x16_t {
    let b = splat(byte);
    // SAFETY: register-only NEON op; NEON is enabled for this build (module `cfg`).
    unsafe { vceqq_u8(a, b) }
}
#[inline(always)]
fn lt(a: uint8x16_t, byte: u8) -> uint8x16_t {
    let b = splat(byte);
    // SAFETY: register-only NEON op; NEON is enabled for this build (module `cfg`).
    unsafe { vcltq_u8(a, b) }
}
/// Below `byte` as signed numbers, which a byte beyond ASCII is of any `byte` within it.
#[inline(always)]
fn below(a: uint8x16_t, byte: i8) -> uint8x16_t {
    // SAFETY: register-only NEON ops; NEON is enabled for this build (module `cfg`).
    let (a, b) = (unsafe { vreinterpretq_s8_u8(a) }, unsafe {
        vdupq_n_s8(byte)
    });
    // SAFETY: as above.
    unsafe { vcltq_s8(a, b) }
}
#[inline(always)]
fn pairwise(a: uint8x16_t, b: uint8x16_t) -> uint8x16_t {
    // SAFETY: register-only NEON op; NEON is enabled for this build (module `cfg`).
    unsafe { core::arch::aarch64::vpaddq_u8(a, b) }
}
#[inline(always)]
fn low_u64(a: uint8x16_t) -> u64 {
    // SAFETY: register-only NEON op; NEON is enabled for this build (module `cfg`).
    let wide = unsafe { core::arch::aarch64::vreinterpretq_u64_u8(a) };
    // SAFETY: register-only NEON op, lane 0 of 2 exists; NEON is enabled for this build.
    unsafe { core::arch::aarch64::vgetq_lane_u64::<0>(wide) }
}
#[inline(always)]
fn high_u64(a: uint8x16_t) -> u64 {
    // SAFETY: register-only NEON op; NEON is enabled for this build (module `cfg`).
    let wide = unsafe { core::arch::aarch64::vreinterpretq_u64_u8(a) };
    // SAFETY: register-only NEON op, lane 1 of 2 exists; NEON is enabled for this build.
    unsafe { core::arch::aarch64::vgetq_lane_u64::<1>(wide) }
}

/// [`crate::between_quotes`]: a product without carries by all ones adds up the bits below each.
#[cfg(target_feature = "aes")]
#[inline(always)]
pub(crate) fn between_quotes(quotes: u64) -> u64 {
    // SAFETY: register-only op; the feature is enabled for this build (function `cfg`).
    let product = unsafe { core::arch::aarch64::vmull_p64(quotes, u64::MAX) };
    #[expect(
        clippy::cast_possible_truncation,
        reason = "the low half is the answer"
    )]
    let low = product as u64;
    low
}

/// [`crate::Blocks::marked`]: four masks, two to a reduction as in [`nesting`].
#[inline(always)]
pub(crate) fn marked(block: &[u8; 64], names: &crate::FirstBytes) -> crate::Marked {
    const WEIGHTS: [u8; 16] = [1, 2, 4, 8, 16, 32, 64, 128, 1, 2, 4, 8, 16, 32, 64, 128];
    let weights = Neon::load(&WEIGHTS).0;
    let (chunks, _) = block.as_chunks::<16>();
    let v: [uint8x16_t; 4] = core::array::from_fn(|i| Neon::load(&chunks[i]).0);
    let tree = |m: [uint8x16_t; 4]| -> uint8x16_t {
        let a = pairwise(and(m[0], weights), and(m[1], weights));
        let b = pairwise(and(m[2], weights), and(m[3], weights));
        pairwise(a, b)
    };
    let pair = |x: uint8x16_t, y: uint8x16_t| -> (u64, u64) {
        let both = pairwise(x, y);
        (low_u64(both), high_u64(both))
    };
    let first = Neon::load(&names.by_low_half);
    let is_first = |x: uint8x16_t| {
        let half = and(x, splat(15));
        // SAFETY: NEON is enabled for this build (module `cfg`).
        let there = unsafe { vqtbl1q_u8(first.0, half) };
        // SAFETY: NEON is enabled for this build (module `cfg`).
        unsafe { vceqq_u8(there, x) }
    };
    let is_bracket = |x: uint8x16_t| {
        let folded = or(x, splat(0x20));
        or(eq(folded, b'{'), eq(folded, b'}'))
    };
    let (quote, backslash) = pair(tree(v.map(|x| eq(x, b'"'))), tree(v.map(|x| eq(x, b'\\'))));
    let (brackets, firsts) = pair(tree(v.map(is_bracket)), tree(v.map(is_first)));
    crate::Marked {
        quote,
        backslash,
        brackets,
        firsts,
    }
}

/// [`crate::nesting`]. The last pairwise add of a lone reduction folds a vector onto itself and wastes
/// half its lanes, so two masks share it: one vector carries both, low and high 64 bits.
#[inline]
pub(crate) fn nesting(block: &[u8; 64]) -> crate::Nesting {
    const WEIGHTS: [u8; 16] = [1, 2, 4, 8, 16, 32, 64, 128, 1, 2, 4, 8, 16, 32, 64, 128];
    let weights = Neon::load(&WEIGHTS).0;
    let (chunks, _) = block.as_chunks::<16>();
    let v: [uint8x16_t; 4] = core::array::from_fn(|i| Neon::load(&chunks[i]).0);
    let folded = v.map(|x| or(x, splat(0x20)));
    let tree = |m: [uint8x16_t; 4]| -> uint8x16_t {
        let a = pairwise(and(m[0], weights), and(m[1], weights));
        let b = pairwise(and(m[2], weights), and(m[3], weights));
        pairwise(a, b)
    };
    let pair = |x: uint8x16_t, y: uint8x16_t| -> (u64, u64) {
        let both = pairwise(x, y);
        (low_u64(both), high_u64(both))
    };
    let (quote, backslash) = pair(tree(v.map(|x| eq(x, b'"'))), tree(v.map(|x| eq(x, b'\\'))));
    let (breaks, layout) = pair(tree(v.map(|x| eq(x, b'\n'))), tree(v.map(|x| lt(x, b'!'))));
    let (opens, closes) = pair(
        tree(folded.map(|x| eq(x, b'{'))),
        tree(folded.map(|x| eq(x, b'}'))),
    );
    let commas = tree(v.map(|x| eq(x, b',')));
    crate::Nesting {
        quote,
        opens,
        closes,
        commas: low_u64(pairwise(commas, commas)),
        backslash,
        breaks,
        text: !layout,
    }
}
