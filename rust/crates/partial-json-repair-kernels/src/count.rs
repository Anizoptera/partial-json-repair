//! How many bytes of a kind a text holds, sixteen at a time.
//!
//! A stream counts the lines and UTF-16 units of every byte it lets go of, so errors behind it name
//! their place. The compiler widens a plain sum of comparisons by a dot product for each register
//! (80 instructions for 64 bytes of both counts on aarch64), and sums kept in an array of lanes it did
//! not vectorise at all. So the sums are spelled out where NEON is there, and plain folds elsewhere.

/// How many line breaks `bytes` holds.
#[must_use]
pub fn newlines(bytes: &[u8]) -> usize {
    lanes::newlines(bytes)
}

/// How many UTF-16 units WTF-8 `bytes` spell: one for every byte that starts a character, and one more
/// for a character of four bytes, which UTF-16 writes as a pair.
#[must_use]
pub fn utf16_units(bytes: &[u8]) -> usize {
    lanes::utf16_units(bytes)
}

/// How many bytes [`lines_and_units`] asks about at once.
const PLAIN: usize = 128;

/// [`newlines`] of all of `bytes`, and [`utf16_units`] of what stands behind the last of them.
///
/// In one pass that asks each block a single question, whether anything but plain characters stands
/// there. Looking for the last line break, counting the others and counting units took a third of a
/// view on chunks of the size a network delivers.
#[must_use]
pub fn lines_and_units(bytes: &[u8]) -> (usize, usize) {
    walk(bytes, |_| Some(())).unwrap_or_default()
}

/// `bytes` as text, and its [`lines_and_units`]. `None`: it is no UTF-8.
///
/// Plain blocks need neither a validator nor a count, so both answers cost less than validating did.
#[must_use]
pub fn text_lines_and_units(bytes: &[u8]) -> Option<(&str, (usize, usize))> {
    let place = walk(bytes, |stretch| crate::utf8_text(stretch).map(|_| ()))?;
    // SAFETY: a stretch begins and ends beside blocks of nothing but ASCII or at an end of `bytes`,
    // and each stretch is UTF-8 for itself. So all of them behind each other are.
    #[allow(unsafe_code)]
    let text = unsafe { core::str::from_utf8_unchecked(bytes) };
    Some((text, place))
}

/// [`lines_and_units`], with `judge` asked about every stretch that is neither plain blocks nor a run
/// of characters of three bytes.
#[inline(always)]
fn walk<'t>(bytes: &'t [u8], judge: impl Fn(&'t [u8]) -> Option<()>) -> Option<(usize, usize)> {
    let (mut lines, mut units, mut at) = (0, 0, 0);
    let mut search = crate::wide::Search::new();
    // Where the stretch begins that nothing has ended.
    let mut stretch = None;
    while at < bytes.len() {
        let rest = &bytes[at..];
        let part = match rest.first_chunk::<PLAIN>() {
            Some(block) if lanes::is_plain(block) => {
                if let Some(from) = stretch.take() {
                    judge(&bytes[from..at])?;
                }
                (units, at) = (units + PLAIN, at + PLAIN);
                continue;
            }
            Some(block) => &block[..],
            None => rest,
        };
        let run = search.run(bytes, at);
        let part = run.map_or(part, |(begins, _)| &bytes[at..begins]);
        stretch.get_or_insert(at);
        at += part.len();
        let (breaks, more) = match part.first_chunk() {
            Some(block) => lanes::breaks_and_units(block),
            None => (newlines(part), utf16_units(part)),
        };
        if breaks > 0 {
            (lines, units) = (lines + breaks, utf16_units(&part[lanes::last_line(part)..]));
        } else {
            units += more;
        }
        if let Some((_, run)) = run {
            let from = stretch.take().unwrap_or(at);
            if from < at {
                judge(&bytes[from..at])?;
            }
            units += run / 3;
            at += run;
        }
    }
    if let Some(from) = stretch {
        judge(&bytes[from..])?;
    }
    Some((lines, units))
}

fn is_newline(byte: u8) -> u8 {
    u8::from(byte == b'\n')
}

fn units_of(byte: u8) -> u8 {
    u8::from(byte.cast_signed() >= -0x40) + u8::from(byte >= 0xf0)
}

/// A fold for each 64 bytes, whose sum of 2 at most for each byte a byte holds.
#[cfg_attr(
    all(
        feature = "simd-index",
        target_arch = "aarch64",
        target_feature = "neon"
    ),
    allow(dead_code, reason = "the tests compare it with the other")
)]
mod folds {
    fn sum(bytes: &[u8], of: impl Fn(u8) -> u8) -> usize {
        let blocks = bytes.chunks(64);
        blocks
            .map(|block| usize::from(block.iter().fold(0, |sum, &byte| sum + of(byte))))
            .sum()
    }

    pub(super) fn breaks_and_units(block: &[u8; super::PLAIN]) -> (usize, usize) {
        (newlines(block), utf16_units(block))
    }

    /// Where the last line of `part` begins.
    pub(super) fn last_line(part: &[u8]) -> usize {
        part.iter()
            .rposition(|&b| b == b'\n')
            .map_or(0, |at| at + 1)
    }

    pub(super) fn is_plain(block: &[u8; super::PLAIN]) -> bool {
        let plain = |&b: &u8| b.cast_signed() >= 0x20;
        block.iter().fold(true, |all, b| all & plain(b))
    }

    pub(super) fn newlines(bytes: &[u8]) -> usize {
        sum(bytes, super::is_newline)
    }

    pub(super) fn utf16_units(bytes: &[u8]) -> usize {
        sum(bytes, super::units_of)
    }
}

#[cfg(not(all(
    feature = "simd-index",
    target_arch = "aarch64",
    target_feature = "neon"
)))]
use folds as lanes;

#[cfg(all(
    feature = "simd-index",
    target_arch = "aarch64",
    target_feature = "neon"
))]
#[allow(unsafe_code)]
mod lanes {
    use super::PLAIN;
    use core::arch::aarch64::{
        uint8x16_t, vaddlvq_u8, vaddq_u8, vceqq_u8, vcgeq_s8, vcgeq_u8, vcltq_s8, vdupq_n_s8,
        vdupq_n_u8, vget_lane_u64, vld1q_u8, vmaxq_u8, vmaxvq_u8, vminq_s8, vminvq_s8,
        vreinterpret_u64_u8, vreinterpretq_s8_u8, vreinterpretq_u16_u8, vshrn_n_u16, vsubq_u8,
    };

    /// Rows whose lanes add up without overflow, at 2 at most for each byte.
    const ROWS: usize = 127;

    /// The sum of `of` for each byte, with lanes that hold it below zero, as a comparison leaves them.
    /// `one` tells the same of a single byte.
    #[inline(always)]
    fn sum(bytes: &[u8], of: impl Fn(uint8x16_t) -> uint8x16_t, one: fn(u8) -> u8) -> usize {
        let (rows, rest) = bytes.as_chunks::<16>();
        let mut all = rest.iter().map(|&byte| usize::from(one(byte))).sum();
        for part in rows.chunks(ROWS) {
            // SAFETY: register-only NEON op; NEON is enabled for this build (module `cfg`).
            let mut lanes = unsafe { vdupq_n_u8(0) };
            for row in part {
                // SAFETY: `row` is sixteen initialised bytes, and the load asks for no alignment.
                let row = unsafe { vld1q_u8(row.as_ptr()) };
                // SAFETY: register-only NEON op; NEON is enabled for this build (module `cfg`).
                lanes = unsafe { vsubq_u8(lanes, of(row)) };
            }
            // SAFETY: as above.
            all += usize::from(unsafe { vaddlvq_u8(lanes) });
        }
        all
    }

    /// [`newlines`] and [`utf16_units`] of a block. Its units are its bytes without those that go on with
    /// a character, and one more for each character of four, which few blocks hold.
    #[inline(always)]
    pub(super) fn breaks_and_units(block: &[u8; PLAIN]) -> (usize, usize) {
        // SAFETY: register-only NEON op; NEON is enabled for this build (module `cfg`).
        let bound = unsafe { vdupq_n_s8(-0x40) };
        // SAFETY: as above.
        let zeros = unsafe { vdupq_n_u8(0) };
        // SAFETY: as above.
        let newline = unsafe { vdupq_n_u8(b'\n') };
        let (mut most, mut on, mut breaks) = (zeros, zeros, zeros);
        let (rows, _) = block.as_chunks::<16>();
        for row in rows {
            // SAFETY: `row` is sixteen initialised bytes, and the load asks for no alignment.
            let row = unsafe { vld1q_u8(row.as_ptr()) };
            // SAFETY: as above.
            most = unsafe { vmaxq_u8(most, row) };
            // SAFETY: as above.
            let signed = unsafe { vreinterpretq_s8_u8(row) };
            // SAFETY: as above.
            let goes_on = unsafe { vcltq_s8(signed, bound) };
            // SAFETY: as above. A lane counts one for each row.
            on = unsafe { vsubq_u8(on, goes_on) };
            // SAFETY: as above.
            let ends = unsafe { vceqq_u8(row, newline) };
            // SAFETY: as above.
            breaks = unsafe { vsubq_u8(breaks, ends) };
        }
        // SAFETY: as above.
        let breaks = usize::from(unsafe { vaddlvq_u8(breaks) });
        // SAFETY: as above.
        if (unsafe { vmaxvq_u8(most) }) >= 0xf0 {
            return (breaks, utf16_units(block));
        }
        // SAFETY: as above.
        (breaks, PLAIN - usize::from(unsafe { vaddlvq_u8(on) }))
    }

    /// Where the last line of `part` begins.
    #[inline(always)]
    pub(super) fn last_line(part: &[u8]) -> usize {
        let (rest, rows) = part.as_rchunks::<16>();
        // SAFETY: register-only NEON op; NEON is enabled for this build (module `cfg`).
        let newline = unsafe { vdupq_n_u8(b'\n') };
        for (before, row) in rows.iter().enumerate().rev() {
            // SAFETY: `row` is sixteen initialised bytes, and the load asks for no alignment.
            let row = unsafe { vld1q_u8(row.as_ptr()) };
            // SAFETY: as above.
            let breaks = unsafe { vceqq_u8(row, newline) };
            // SAFETY: as above.
            let breaks = unsafe { vreinterpretq_u16_u8(breaks) };
            // SAFETY: as above. Four bits for each byte.
            let breaks = unsafe { vshrn_n_u16::<4>(breaks) };
            // SAFETY: as above.
            let breaks = unsafe { vreinterpret_u64_u8(breaks) };
            // SAFETY: as above.
            let breaks = unsafe { vget_lane_u64::<0>(breaks) };
            if breaks != 0 {
                return rest.len() + 16 * before + 16 - breaks.leading_zeros() as usize / 4;
            }
        }
        rest.iter()
            .rposition(|&b| b == b'\n')
            .map_or(0, |at| at + 1)
    }

    /// Whether nothing stands there but ASCII from the space on, which holds no line break.
    #[inline(always)]
    pub(super) fn is_plain(block: &[u8; PLAIN]) -> bool {
        let (rows, _) = block.as_chunks::<16>();
        let row = |i: usize| {
            // SAFETY: a row is sixteen initialised bytes, and the load asks for no alignment.
            let row = unsafe { vld1q_u8(rows[i].as_ptr()) };
            // SAFETY: register-only NEON op; NEON is enabled for this build (module `cfg`).
            unsafe { vreinterpretq_s8_u8(row) }
        };
        // SAFETY: as above.
        let least = |a, b| unsafe { vminq_s8(a, b) };
        let half = |i| least(least(row(i), row(i + 1)), least(row(i + 2), row(i + 3)));
        // As signed numbers the bytes beyond ASCII are the least of all.
        // SAFETY: as above.
        (unsafe { vminvq_s8(least(half(0), half(4))) }) >= 0x20
    }

    pub(super) fn newlines(bytes: &[u8]) -> usize {
        // SAFETY: register-only NEON op; NEON is enabled for this build (module `cfg`).
        let newline = unsafe { vdupq_n_u8(b'\n') };
        // SAFETY: as above.
        sum(
            bytes,
            |row| unsafe { vceqq_u8(row, newline) },
            super::is_newline,
        )
    }

    pub(super) fn utf16_units(bytes: &[u8]) -> usize {
        // SAFETY: register-only NEON op; NEON is enabled for this build (module `cfg`).
        let start = unsafe { vdupq_n_s8(-0x40) };
        // SAFETY: as above.
        let pair = unsafe { vdupq_n_u8(0xf0) };
        let units = |row| {
            // SAFETY: as above.
            let signed = unsafe { vreinterpretq_s8_u8(row) };
            // SAFETY: as above.
            let starts = unsafe { vcgeq_s8(signed, start) };
            // SAFETY: as above.
            let pairs = unsafe { vcgeq_u8(row, pair) };
            // SAFETY: as above.
            unsafe { vaddq_u8(starts, pairs) }
        };
        sum(bytes, units, super::units_of)
    }
}

#[cfg(test)]
mod tests {
    use crate::tests::thinned;
    use std::vec::Vec;

    /// A line break and a character of several bytes at every place of plain text, and both.
    #[test]
    fn plain_blocks_count_for_the_last_line_alone() {
        for at in thinned(0..300, 67) {
            for (odd, lines) in [("\n", 1), ("é", 0), ("😀", 0), ("é\n😀", 1)] {
                let text = std::format!("{}{odd}{}", "a".repeat(at), "b".repeat(299 - at));
                let last = text.rsplit('\n').next().unwrap_or_default();
                let units = last.encode_utf16().count();
                assert_eq!(super::lines_and_units(text.as_bytes()), (lines, units));
            }
        }
        for at in 0..super::PLAIN {
            for byte in [b'\n', 0x80, 0xff, b'a'] {
                let mut block = [b' '; super::PLAIN];
                block[at] = byte;
                assert_eq!(super::lanes::is_plain(&block), byte == b'a');
                assert_eq!(super::folds::is_plain(&block), byte == b'a');
            }
        }
    }

    /// Text with a bad or cut character at every place, against the validator of std.
    #[test]
    fn text_is_what_std_takes_for_text() {
        let odd: [&[u8]; 7] = [
            b"a",
            "é".as_bytes(),
            "😀\n語".as_bytes(),
            b"\xe2\x82",
            b"\x80",
            b"\xed\xa0\x80",
            b"\xf0\x9f\x98",
        ];
        for len in [0, 5, 127, 128, 129, 300, 520] {
            for at in thinned(0..=len, 101) {
                for odd in odd {
                    let mut text = std::vec![b'x'; len];
                    text.splice(at..at, odd.iter().copied());
                    let want = core::str::from_utf8(&text).ok();
                    let want = want.map(|valid| (valid, super::lines_and_units(&text)));
                    assert_eq!(
                        super::text_lines_and_units(&text),
                        want,
                        "{odd:x?} at {at} of {len}"
                    );
                }
            }
        }
    }

    /// Every length past the most rows a lane adds up, of the bytes that add most and of all kinds.
    #[test]
    fn counts_are_those_of_one_byte_after_the_other() {
        let mixed: Vec<u8> = (0..4200_u32).map(|i| ((i * 167) >> 3) as u8).collect();
        for text in [mixed, std::vec![0xf4; 4200], std::vec![b'\n'; 4200]] {
            for len in thinned(0..=text.len(), 4111) {
                let text = &text[text.len() - len..];
                let newlines = text.iter().filter(|&&b| b == b'\n').count();
                let units: usize = text
                    .iter()
                    .map(|&b| usize::from(b & 0xc0 != 0x80) + usize::from(b >= 0xf0))
                    .sum();
                assert_eq!(super::newlines(text), newlines);
                assert_eq!(super::utf16_units(text), units);
                assert_eq!(super::folds::newlines(text), newlines);
                assert_eq!(super::folds::utf16_units(text), units);
                let line = text
                    .iter()
                    .rposition(|&b| b == b'\n')
                    .map_or(0, |at| at + 1);
                let last = super::utf16_units(&text[line..]);
                assert_eq!(super::lines_and_units(text), (newlines, last), "{len}");
            }
        }
    }
}
