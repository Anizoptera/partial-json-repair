//! Runs of characters of three bytes, the text of most East Asian replies.
//!
//! A validator of any UTF-8 looks up every byte three times, since any may begin a character. Here one
//! load splits 48 bytes into leads and the two bytes behind them, which takes a third of the work.

/// Looks for runs in a text, ever more seldom where it meets none.
pub(crate) struct Search {
    /// Where it looks next.
    pub(crate) next: usize,
    apart: usize,
}

impl Search {
    const APART: usize = 256;

    pub(crate) const fn new() -> Self {
        Self {
            next: 0,
            apart: Self::APART,
        }
    }

    /// Where a run begins in the first bytes behind `at`, and its length: of valid characters. To go
    /// round one takes as long as a hundred bytes of any text, so a short one is left where it is.
    #[inline]
    pub(crate) fn run(&mut self, bytes: &[u8], at: usize) -> Option<(usize, usize)> {
        if at < self.next {
            return None;
        }
        let near = bytes.get(at..at + 4).unwrap_or_default();
        if let Some(lead) = near.iter().position(|byte| byte & 0xf0 == 0xe0) {
            let run = run(&bytes[at + lead..]);
            if run >= 240 {
                *self = Self {
                    next: at + lead + run,
                    apart: Self::APART,
                };
                return Some((at + lead, run));
            }
        }
        self.next = at + self.apart;
        self.apart *= 2;
        None
    }
}

/// Without a load that splits them they are left to the reader of any text.
#[cfg(not(all(target_arch = "aarch64", target_feature = "neon")))]
fn run(_: &[u8]) -> usize {
    0
}

/// How many of the first `bytes` are such characters, whole and valid. Fewer than sixteen of them at the
/// end of `bytes` are not looked at.
#[cfg(all(target_arch = "aarch64", target_feature = "neon"))]
#[inline(never)]
fn run(bytes: &[u8]) -> usize {
    let mut at = 0;
    while let Some(block) = bytes[at..].first_chunk() {
        let wide = neon::wide(block);
        // A step the processor can foresee: one that adds `wide` has each block wait for the one before
        // it, which took ten times as long.
        if wide < 16 {
            return at + 3 * wide;
        }
        at += 48;
    }
    at
}

#[cfg(all(target_arch = "aarch64", target_feature = "neon"))]
#[allow(unsafe_code)]
mod neon {
    use core::arch::aarch64::{
        uint8x16_t, vandq_u8, vbicq_u8, vceqq_u8, vcltq_s8, vdupq_n_s8, vdupq_n_u8, vget_lane_u64,
        vld3q_u8, vmaxq_s8, vorrq_u8, vreinterpret_u64_u8, vreinterpretq_s8_u8,
        vreinterpretq_u16_u8, vshrn_n_u16, vtstq_u8,
    };

    /// Four bits for each lane of a comparison.
    #[inline(always)]
    fn bits(lanes: uint8x16_t) -> u64 {
        // SAFETY: register-only NEON op; NEON is enabled for this build (module `cfg`).
        let pairs = unsafe { vreinterpretq_u16_u8(lanes) };
        // SAFETY: as above.
        let halves = unsafe { vshrn_n_u16::<4>(pairs) };
        // SAFETY: as above.
        let bits = unsafe { vreinterpret_u64_u8(halves) };
        // SAFETY: as above.
        unsafe { vget_lane_u64::<0>(bits) }
    }

    #[inline(always)]
    fn is(a: uint8x16_t, byte: u8) -> uint8x16_t {
        // SAFETY: register-only NEON op; NEON is enabled for this build (module `cfg`).
        let b = unsafe { vdupq_n_u8(byte) };
        // SAFETY: as above.
        unsafe { vceqq_u8(a, b) }
    }

    /// How many characters of three bytes `block` begins with, all valid.
    #[inline(always)]
    pub(super) fn wide(block: &[u8; 48]) -> usize {
        // SAFETY: the block is 48 initialised bytes, and the load asks for no alignment.
        let parts = unsafe { vld3q_u8(block.as_ptr()) };
        let (lead, second, third) = (parts.0, parts.1, parts.2);
        // SAFETY: register-only NEON op; NEON is enabled for this build (module `cfg`).
        let and = |a, b| unsafe { vandq_u8(a, b) };
        // SAFETY: as above.
        let splat = |byte| unsafe { vdupq_n_u8(byte) };
        // SAFETY: as above.
        let signed = |a| unsafe { vreinterpretq_s8_u8(a) };
        let begins = is(and(lead, splat(0xf0)), 0xe0);
        // The bytes from 0x80 to 0xbf are the least as signed numbers.
        // SAFETY: as above.
        let most = unsafe { vmaxq_s8(signed(second), signed(third)) };
        // SAFETY: as above.
        let bound = unsafe { vdupq_n_s8(-0x40) };
        // SAFETY: as above.
        let follow = unsafe { vcltq_s8(most, bound) };
        // Behind 0xe0 the lower half spells what two bytes can, behind 0xed the upper one surrogates.
        // SAFETY: as above.
        let upper = unsafe { vtstq_u8(second, splat(0x20)) };
        // SAFETY: as above.
        let short = unsafe { vbicq_u8(is(lead, 0xe0), upper) };
        let surrogate = and(is(lead, 0xed), upper);
        // SAFETY: as above.
        let refused = unsafe { vorrq_u8(short, surrogate) };
        // SAFETY: as above.
        let valid = unsafe { vbicq_u8(and(begins, follow), refused) };
        bits(valid).trailing_ones() as usize / 4
    }
}
