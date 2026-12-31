//! Where a string ends that is not read, found 64 bytes at a time.
//!
//! What a caller leaves out is mostly long text, and where its escapes stand no processor can guess: going from
//! one to the next, the messages of an agent took longer to pass over than to read. Here a guess is made only
//! where the string ends or something in it is wrong.

use crate::lanes::{Lanes, Work, behind_backslash, on_lanes};

/// The first quote at or behind `from` that no backslash escapes, whatever else stands before it; the length of
/// `bytes` where there is none. At `from` stands no byte behind a backslash.
#[inline(never)]
#[must_use]
pub fn closing_quote(bytes: &[u8], from: usize) -> usize {
    match on_lanes(End::<false, true> { bytes, from }) {
        Ok(end) => end,
        Err(_) => one_by_one::<false, true>(bytes, from),
    }
}

/// How far the text of a JSON string goes from `from` on: to its closing quote, to a raw control byte, to a
/// backslash that begins no escape, or to the end of `bytes`, whichever is first.
#[inline(never)]
#[must_use]
pub fn text_end(bytes: &[u8], from: usize) -> usize {
    match on_lanes(End::<true, false> { bytes, from }) {
        Ok(end) => end,
        Err(_) => one_by_one::<true, false>(bytes, from),
    }
}

/// [`text_end`] of a string that may hold raw control bytes.
#[inline(never)]
#[must_use]
pub fn text_end_past_controls(bytes: &[u8], from: usize) -> usize {
    match on_lanes(End::<true, true> { bytes, from }) {
        Ok(end) => end,
        Err(_) => one_by_one::<true, true>(bytes, from),
    }
}

/// `ESCAPES`: each one has to be whole. `CONTROLS`: raw control bytes may stand there.
struct End<'b, const ESCAPES: bool, const CONTROLS: bool> {
    bytes: &'b [u8],
    from: usize,
}

impl<const ESCAPES: bool, const CONTROLS: bool> Work for End<'_, ESCAPES, CONTROLS> {
    type Done = usize;

    #[inline(always)]
    fn run<L: Lanes>(self, lanes: L) -> usize {
        let Self { bytes, mut from } = self;
        let mut escaped = 0;
        while let Some(rest) = bytes.get(from..).filter(|rest| !rest.is_empty()) {
            let mut last = [b' '; 64];
            let block = rest.first_chunk::<64>().unwrap_or_else(|| {
                last[..rest.len()].copy_from_slice(rest);
                &last
            });
            let block = lanes.load(block);
            let ends = if CONTROLS {
                lanes.equal(block, b'"')
            } else {
                lanes.quote_or_control(block)
            };
            let behind = behind_backslash(lanes.equal(block, b'\\'), &mut escaped);
            let mut stops = ends & !behind;
            if ESCAPES {
                stops |= behind & !lanes.names_escape(block);
            }
            while stops != 0 {
                let place = stops.trailing_zeros() as usize;
                let at = from + place;
                if behind >> place & 1 == 0 || at >= bytes.len() {
                    return at.min(bytes.len());
                }
                // Four digits more make this one whole too.
                if bytes[at] != b'u' || !four_digits(bytes, at + 1) {
                    return at - 1;
                }
                stops &= stops - 1;
            }
            from += 64;
        }
        bytes.len()
    }
}

fn four_digits(bytes: &[u8], at: usize) -> bool {
    let digits = bytes.get(at..at + 4);
    digits.is_some_and(|digits| digits.iter().all(u8::is_ascii_hexdigit))
}

/// The same without lanes.
fn one_by_one<const ESCAPES: bool, const CONTROLS: bool>(bytes: &[u8], mut at: usize) -> usize {
    while at < bytes.len() {
        at += crate::string_stop(&bytes[at..]);
        at += match bytes.get(at) {
            Some(b'"') => return at,
            Some(b'\\') => match bytes.get(at + 1) {
                Some(b'"' | b'\\' | b'/' | b'b' | b'f' | b'n' | b'r' | b't') => 2,
                Some(b'u') if ESCAPES && four_digits(bytes, at + 2) => 6,
                Some(_) if ESCAPES => return at,
                _ => 2,
            },
            Some(0..0x20) if !CONTROLS => return at,
            _ => 1,
        };
    }
    bytes.len()
}

#[cfg(test)]
mod tests {
    use super::one_by_one;
    use crate::tests::thinned;
    use std::vec::Vec;

    /// Every kind of end at every place of a block, behind text with escapes of every kind.
    #[test]
    fn blocks_end_where_single_steps_do() {
        let pieces: [&[u8]; 12] = [
            b"a",
            b"some plain words ",
            b"\\n",
            b"\\\\",
            b"\\\"",
            b"\\u00e9",
            b"\\/",
            b"\\f\\b\\r\\t",
            b"'",
            b"\xC3\xA9",
            b"u",
            b"BRNT'2,.",
        ];
        let ends: [&[u8]; 12] = [
            b"\"",
            b"\\x",
            b"\\u12",
            b"\\u12g4\"",
            b"\n\"",
            b"\x1f",
            b"\\",
            b"",
            b"\\\n\"",
            b"\\N\"",
            b"\\\x00",
            b"\\u\"\"",
        ];
        let mut seed = 5_u32;
        for round in thinned(0..6000, 97) {
            let mut below = |most: usize| {
                seed = seed.wrapping_mul(1_103_515_245).wrapping_add(12345);
                (seed >> 8) as usize % most
            };
            let mut text = Vec::new();
            let length = below(200);
            while text.len() < length {
                text.extend_from_slice(pieces[below(12)]);
            }
            text.extend_from_slice(ends[round % 12]);
            text.extend_from_slice(&b"tail \" of \\n more"[..below(17)]);
            let told = std::format!("{}", text.escape_ascii());
            for from in [0, 0].into_iter().chain((text[0] != b'\\').then_some(1)) {
                assert_eq!(
                    super::closing_quote(&text, from),
                    one_by_one::<false, true>(&text, from),
                    "{told}"
                );
                assert_eq!(
                    super::text_end(&text, from),
                    one_by_one::<true, false>(&text, from),
                    "{told}"
                );
                assert_eq!(
                    super::text_end_past_controls(&text, from),
                    one_by_one::<true, true>(&text, from),
                    "{told}"
                );
            }
        }
    }
}
