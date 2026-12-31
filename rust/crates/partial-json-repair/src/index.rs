//! Structural index, stage 1: the one pass that reads every
//! input byte, so each job can then work from bitmaps at its own floor instead of tokenising.
//!
//! Why bitmaps: a 64-byte block becomes three words (real quotes, inside-string, structural outside
//! strings) in about 1.5 instructions per byte on NEON (`partial_json_repair_kernels::stage1_masks`),
//! against hundreds per byte for a token reader; search, skip, extents and root candidacy then read
//! words, not bytes (`rust/bench/floors.ts`).
//!
//! What it does NOT decide: meaning. The in-string mask is a parity over quotes, so one stray
//! quote in damaged input flips it for everything after; a consumer treats the mask as a claim to
//! confirm where it acts (a hit, a root end) and hands a root whose claims fail to recovery.
//!
//! State crosses blocks AND feeds (`Carry`), so a stream indexes each new byte once; only whole
//! 64-byte blocks are indexed before the end, and the caller keeps the shorter tail until more
//! input or the end arrives (`finish` pads it), because a padded partial block would advance the
//! state past bytes not yet received.

use partial_json_repair_kernels::{Stage1, stage1_masks, stage1_masks_search};

/// Alternating bits, used to tell odd backslash runs from even ones (simdjson `find_escaped`).
const EVEN: u64 = 0x5555_5555_5555_5555;

/// What one block hands to the next: whether its last backslash run escapes the next block's
/// first byte, and whether it ended inside a string.
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
pub(crate) struct Carry {
    /// 1 when the next block's first byte is escaped, else 0.
    escaped: u64,
    /// All ones when the previous block ended inside a string, else 0.
    in_string: u64,
}

/// One block's facts, bit `i` for byte `i`.
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
pub(crate) struct Block {
    /// Quotes not escaped by a backslash: the ones that open or close strings.
    pub(crate) quotes: u64,
    /// Bytes inside a string; an opening quote counts as inside, a closing one as outside.
    pub(crate) inside: u64,
    /// `{ } [ ] : ,` outside strings.
    pub(crate) structural: u64,
    /// JSON whitespace (space, tab, line feed, carriage return), anywhere.
    pub(crate) space: u64,
    /// Bytes below 0x20, anywhere: inside a string, or outside one when not whitespace, the root
    /// is not clean JSON.
    pub(crate) control: u64,
    /// Bytes escaped by a backslash run (the byte after an odd run), anywhere.
    pub(crate) escaped: u64,
}

/// Bit `i` is set where an odd number of bits of `quotes` stand at or before it.
#[inline(always)]
pub(crate) fn parity(quotes: u64) -> u64 {
    let mut inside = quotes;
    inside ^= inside << 1;
    inside ^= inside << 2;
    inside ^= inside << 4;
    inside ^= inside << 8;
    inside ^= inside << 16;
    inside ^= inside << 32;
    inside
}

/// The bytes of a block that a backslash escapes. `first`: 1 when its first byte is one, and then whether
/// the next block's is.
#[inline(always)]
pub(crate) fn escaped(backslash: u64, first: &mut u64) -> u64 {
    // A backslash escaped by the previous block's run is not the start of a new run.
    let backslash = backslash & !*first;
    let follows = (backslash << 1) | *first;
    let odd_starts = backslash & !EVEN & !follows;
    let (even_seq, overflow) = odd_starts.overflowing_add(backslash);
    *first = u64::from(overflow);
    (EVEN ^ (even_seq << 1)) & follows
}

impl Carry {
    /// The state in front of a value.
    pub(crate) const CLEAN: Self = Self {
        escaped: 0,
        in_string: 0,
    };

    /// The state before a byte no backslash escapes.
    pub(crate) fn at(in_string: bool) -> Self {
        Self {
            escaped: 0,
            in_string: 0_u64.wrapping_sub(u64::from(in_string)),
        }
    }

    /// The state within a string, in front of a byte that a backslash escapes or not.
    pub(crate) fn in_string(escaped: bool) -> Self {
        Self {
            escaped: u64::from(escaped),
            in_string: !0,
        }
    }

    /// Whether no backslash escapes the next byte.
    pub(crate) fn is_plain(&self) -> bool {
        self.escaped == 0
    }

    /// Indexes one 64-byte block and advances the carried state past it.
    pub(crate) fn block(&mut self, bytes: &[u8; 64]) -> Block {
        self.derive(stage1_masks(bytes))
    }

    /// The control bytes that stand raw inside strings: [`Carry::block`] for that alone.
    #[inline(always)]
    pub(crate) fn raw_controls(&mut self, bytes: &[u8; 64]) -> u64 {
        let block = self.derive(stage1_masks(bytes));
        block.control & block.inside
    }

    /// [`Carry::block`] plus, from the same vector pass, the bytes equal to `extra` and the
    /// brackets outside strings.
    pub(crate) fn block_search(&mut self, bytes: &[u8; 64], extra: u8) -> (Block, u64, u64) {
        let (masks, first, brackets) = stage1_masks_search(bytes, extra);
        let block = self.derive(masks);
        (block, first, brackets & !block.inside)
    }

    /// Whether the bytes indexed so far end inside a string.
    pub(crate) fn inside_string(&self) -> bool {
        self.in_string != 0
    }

    /// Escapes, real quotes and the in-string mask of one block's raw masks, advancing the carry.
    fn derive(&mut self, masks: Stage1) -> Block {
        let (escaped, quotes, inside) = self.strings(masks.quote, masks.backslash);
        Block {
            quotes,
            inside,
            structural: masks.structural & !inside,
            space: masks.space,
            control: masks.control,
            escaped,
        }
    }

    /// The bytes a backslash escapes, the real quotes and the bytes inside strings of one block.
    #[inline(always)]
    pub(crate) fn strings(&mut self, quote: u64, backslash: u64) -> (u64, u64, u64) {
        let escaped = escaped(backslash, &mut self.escaped);
        let quotes = quote & !escaped;
        // Prefix XOR of the real quotes: bit i is the parity of quotes at or before i, flipped
        // by the state carried in. Six shift-XORs; a carry-less multiply does it in one where the
        // tier has it (a per-CPU rung).
        let inside = parity(quotes) ^ self.in_string;
        self.in_string = 0u64.wrapping_sub(inside >> 63);
        (escaped, quotes, inside)
    }

    /// Indexes the final partial block at the end of input, padded with spaces (which change no
    /// state), and returns its facts with bits past `tail.len()` cleared; `None` for an empty tail.
    pub(crate) fn finish(&mut self, tail: &[u8]) -> Option<Block> {
        if tail.is_empty() {
            return None;
        }
        let mut padded = [b' '; 64];
        let len = tail.len().min(64);
        padded[..len].copy_from_slice(&tail[..len]);
        let block = self.block(&padded);
        let keep = if len == 64 {
            u64::MAX
        } else {
            (1u64 << len) - 1
        };
        Some(Block {
            quotes: block.quotes & keep,
            inside: block.inside & keep,
            structural: block.structural & keep,
            // Padding is spaces, and stays marked as whitespace so no reader takes it for a token.
            space: block.space | !keep,
            control: block.control & keep,
            escaped: block.escaped & keep,
        })
    }
}

#[cfg(test)]
mod tests {
    extern crate alloc;
    use alloc::vec::Vec;

    use super::{Block, Carry};

    /// Byte-by-byte reference: the same three facts from a plain state machine.
    fn naive(input: &[u8]) -> Vec<(bool, bool, bool)> {
        let (mut inside, mut escaped) = (false, false);
        input
            .iter()
            .map(|&b| {
                let real_quote = b == b'"' && !escaped;
                if real_quote && !inside {
                    inside = true;
                    escaped = false;
                    return (true, true, false);
                }
                if real_quote {
                    inside = false;
                    return (true, false, false);
                }
                escaped = !escaped && b == b'\\';
                let structural = !inside && matches!(b, b'{' | b'}' | b'[' | b']' | b':' | b',');
                (false, inside, structural)
            })
            .collect()
    }

    /// Index `input` fed in pieces of the given lengths, as a stream does (whole blocks per feed,
    /// the tail kept until the next feed or the end), and unpack the facts per byte.
    fn indexed(input: &[u8], cuts: &[usize]) -> Vec<(bool, bool, bool)> {
        let mut carry = Carry::default();
        let mut out = Vec::new();
        let mut push = |block: Block, len: usize| {
            for i in 0..len {
                let bit = 1u64 << i;
                out.push((
                    block.quotes & bit != 0,
                    block.inside & bit != 0,
                    block.structural & bit != 0,
                ));
            }
        };
        let mut pending: Vec<u8> = Vec::new();
        let mut start = 0;
        for &cut in cuts.iter().chain(core::iter::once(&input.len())) {
            let cut = cut.clamp(start, input.len());
            pending.extend_from_slice(&input[start..cut]);
            start = cut;
            let (chunks, _) = pending.as_chunks::<64>();
            for chunk in chunks {
                push(carry.block(chunk), 64);
            }
            let used = chunks.len() * 64;
            pending.drain(..used);
        }
        if let Some(block) = carry.finish(&pending) {
            push(block, pending.len());
        }
        out
    }

    #[test]
    fn every_split_matches_the_byte_reference() {
        // Escaped quotes and backslash runs straddling the 64-byte edge, a stray quote, nesting.
        let mut input = Vec::new();
        input.extend_from_slice(br#"{"a":"x\"y","b":[1,2,{"c":"\\"}],"d":"#);
        while input.len() < 62 {
            input.push(b' ');
        }
        input.extend_from_slice(br#""\\\"q",  "e" : "z\\\\" , "f":"stray " quote" , "g":[{}] }"#);
        input.extend_from_slice(&input.clone());
        let want = naive(&input);
        assert_eq!(indexed(&input, &[]), want, "whole");
        for cut in 0..=input.len() {
            assert_eq!(indexed(&input, &[cut]), want, "cut {cut}");
        }
        let small: Vec<usize> = (0..input.len()).step_by(7).collect();
        assert_eq!(indexed(&input, &small), want, "every 7 bytes");
    }
}
