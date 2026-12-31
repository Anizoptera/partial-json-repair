//! The escapes of a long text, taken out 64 bytes at a time.
//!
//! Where the escapes of a text stand, no processor can guess. A loop that goes from one to the next guesses the
//! length of each run between them, and prose with an escape every hundred bytes spent four fifths of its time
//! on wrong guesses. So nothing here depends on where in a block they stand: a table closes the gaps the
//! backslashes leave, another one turns each byte behind a backslash into what it stands for.

use crate::lanes::{ESCAPES, Lanes, Work, behind_backslash, on_lanes};

/// What each byte behind a backslash stands for; zero where the blocks do not take it.
static MEANT: [u8; 256] = {
    let mut meant = [0; 256];
    let mut at = 0;
    while at < 16 {
        meant[ESCAPES.0[at] as usize] = ESCAPES.1[at];
        at += 1;
    }
    meant[0] = 0;
    meant
};

/// How many bits are set in each byte.
#[inline(always)]
const fn set_in_each(bits: u64) -> u64 {
    let bits = bits - (bits >> 1 & 0x5555_5555_5555_5555);
    let bits = (bits & 0x3333_3333_3333_3333) + (bits >> 2 & 0x3333_3333_3333_3333);
    (bits + (bits >> 4)) & 0x0F0F_0F0F_0F0F_0F0F
}

/// After so many blocks in a row without an escape the next one is expected to have none either.
const QUIET: u32 = 2;

/// How far [`unescape`] came, and what it saw on the way.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct Unescaped {
    /// Up to where the text is read.
    pub read: usize,
    /// Up to where it is written.
    pub written: usize,
    /// Most of it had no escape near. Such text a loop from one escape to the next reads as fast, or faster.
    pub mostly_plain: bool,
}

impl Unescaped {
    const fn none(read: usize, written: usize) -> Self {
        Self {
            read,
            written,
            mostly_plain: false,
        }
    }
}

/// `at`, which the compiler takes for any place: it would work one out of two such by a sum, for which the
/// next block would wait. Behind a branch the processor goes on before it knows.
#[inline(always)]
#[allow(unsafe_code, reason = "no instruction at all")]
fn foreseen(at: usize) -> usize {
    #[cfg(all(any(target_arch = "aarch64", target_arch = "x86_64"), not(miri)))]
    {
        let mut at = at;
        // SAFETY: no instruction at all; the register keeps its value.
        unsafe {
            core::arch::asm!("/* {0} */", inout(reg) at, options(pure, nomem, nostack, preserves_flags));
        }
        at
    }
    #[cfg(not(all(any(target_arch = "aarch64", target_arch = "x86_64"), not(miri))))]
    at
}

/// How many bytes are read behind the end of the text.
const BEHIND: usize = 64;

#[inline(always)]
fn unescape_with<L: Lanes>(lanes: L, text: &mut [u8], mut from: usize, mut to: usize) -> Unescaped {
    let Some(end) = text.len().checked_sub(BEHIND).filter(|_| to < from) else {
        return Unescaped::none(from, to);
    };
    let first = from;
    let (mut quiet, mut plain) = (0, 0);
    while let Some([block, next]) = twice(text, from) {
        let (block, next) = (lanes.load(block), lanes.load(next));
        if quiet == QUIET {
            if from + 64 <= end && lanes.is_plain(block) {
                if let Some(out) = text[to..].first_chunk_mut() {
                    lanes.store(block, out);
                }
                (from, to) = (from + 64, to + 64);
                plain += 64;
                continue;
            }
            quiet = 0;
        }
        let (backslash, quote) = (lanes.equal(block, b'\\'), lanes.equal(block, b'"'));
        // No block starts behind a backslash that is none's escape itself, and one alone is none's. To tell
        // that saves x86 an eighth of the steps, and Arm none.
        let behind = if cfg!(target_arch = "x86_64")
            && !L::SQUEEZES
            && backslash & backslash.wrapping_sub(1) == 0
        {
            backslash << 1
        } else {
            behind_backslash(backslash, &mut 0)
        };
        let dropped = backslash & !behind;
        let closing = quote & !behind;
        if closing != 0 {
            // Apart: with a length counted here, the next block would wait for the count of this one.
            let own = closing.wrapping_sub(1) & !closing;
            let ends = from + closing.trailing_zeros() as usize;
            // What stands from the quote on is written over with the block, so it is put back.
            let Some(rest) = text[ends..].first_chunk() else {
                break;
            };
            let rest = lanes.load(rest);
            let masks = (dropped & own, behind & own, own);
            if let Some(more) = write_block(lanes, text, (from, to), (block, next), masks) {
                (from, to) = (ends, to + more);
                if let Some(place) = text[ends..].first_chunk_mut() {
                    lanes.store(rest, place);
                }
            }
            break;
        }
        if from + 64 > end {
            break;
        }
        let masks = (dropped, behind, u64::MAX);
        let Some(more) = write_block(lanes, text, (from, to), (block, next), masks) else {
            break;
        };
        to += more;
        quiet = if dropped == 0 { quiet + 1 } else { 0 };
        // A backslash at the end of the block stands there still. The next one starts with it.
        from = if dropped >> 63 != 0 {
            core::hint::cold_path();
            foreseen(from + 63)
        } else {
            foreseen(from + 64)
        };
    }
    Unescaped {
        read: from,
        written: to,
        mostly_plain: 2 * plain > from - first,
    }
}

/// Writes what the 64 bytes at `from` spell to `to`, which is before `from`; how many bytes that is. `next`:
/// the block one place further on. The masks tell the bytes dropped, those behind them, and all that are of
/// the text. `None`: one of its escapes is not among [`ESCAPES`]. The last byte of the block is not written over.
#[inline(always)]
#[allow(
    unsafe_code,
    clippy::multiple_unsafe_ops_per_block,
    reason = "stores at places counted from the block, which a check each would cost more than"
)]
fn write_block<L: Lanes>(
    lanes: L,
    text: &mut [u8],
    (from, to): (usize, usize),
    (block, next): (L::Block, L::Block),
    (dropped, behind, own): (u64, u64, u64),
) -> Option<usize> {
    debug_assert!(to < from && from + 64 <= text.len());
    let out = text.as_mut_ptr().wrapping_add(to);
    if L::SQUEEZES {
        // The same steps for any number of escapes, few enough that no way around them pays.
        let kept = !dropped & own;
        let block = lanes.squeezed(lanes.meant(block, behind)?, kept);
        // SAFETY: `to` is before `from`, so 64 bytes from there end inside the block read, before its last byte.
        unsafe { lanes.store(block, &mut *out.cast::<[u8; 64]>()) };
        return Some(kept.count_ones() as usize);
    }
    let own_bytes = own.count_ones() as usize;
    if dropped & dropped.wrapping_sub(1) == 0 && dropped >> 63 == 0 {
        // The same steps for none and one, since which it is no processor can guess: behind the escape the text
        // moves by one place, and the place of none is 64.
        let place = dropped.trailing_zeros();
        let code = text.get(from + place as usize + 1).copied().unwrap_or(0);
        let meant = MEANT[code as usize];
        if (meant == 0) & (dropped != 0) {
            return None;
        }
        // SAFETY: `to` is before `from`, so 64 bytes from there end inside the block read, and one more is the
        // block's last. Where no escape stands that one is written over later.
        unsafe {
            lanes.store(
                lanes.joined(block, next, place),
                &mut *out.cast::<[u8; 64]>(),
            );
            out.add(place as usize).write(meant);
        }
        return Some(own_bytes - usize::from(dropped != 0));
    }
    let block = lanes.meant(block, behind)?;
    // How many are kept up to and with each eight.
    let kept = set_in_each(!dropped & own).wrapping_mul(0x0101_0101_0101_0101);
    let mut before = 0;
    for (nth, eight) in lanes.closed_up(block, dropped).into_iter().enumerate() {
        // SAFETY: at most `8 * nth` are kept before these eight, so they end inside the block read, and
        // before its last byte, since `to` is before `from`.
        unsafe { out.add(before).cast::<[u8; 8]>().write(eight) };
        before = (kept >> (8 * nth) & 0xFF) as usize;
    }
    Some(before)
}

/// The 64 bytes from `at` on, and those from one place further.
#[inline(always)]
fn twice(text: &[u8], at: usize) -> Option<[&[u8; 64]; 2]> {
    let bytes = text.get(at..)?.first_chunk::<65>()?;
    Some([bytes.first_chunk()?, bytes.last_chunk()?])
}

/// Takes the escapes out of a string that is read as far as `from`, at no byte behind a backslash, and written
/// as far as `to`. It goes on to the quote that ends the string, which it leaves, and
/// stops before the 64 bytes that hold an escape [`ESCAPES`] does not name or the end of the text. The last 64
/// bytes of `text` are none of it and hold no quote. Nothing is done where nothing was taken out yet (`to` is
/// `from`).
#[inline(never)]
#[must_use]
pub fn unescape(text: &mut [u8], from: usize, to: usize) -> Unescaped {
    struct Unescape<'t>(&'t mut [u8], usize, usize);
    impl Work for Unescape<'_> {
        type Done = Unescaped;
        #[inline(always)]
        fn run<L: Lanes>(self, lanes: L) -> Unescaped {
            unescape_with(lanes, self.0, self.1, self.2)
        }
    }
    on_lanes(Unescape(text, from, to)).unwrap_or_else(|_| Unescaped::none(from, to))
}

#[cfg(test)]
mod tests {
    use crate::{lanes::has_lanes, tests::thinned};
    use std::vec::Vec;

    /// One escape at a time, as the standard has it, up to where the blocks stop.
    fn plainly(text: &[u8], mut from: usize, stop: usize) -> Vec<u8> {
        let mut out = Vec::new();
        while from < stop {
            if text[from] == b'\\' {
                out.push(match text[from + 1] {
                    b'n' => b'\n',
                    b'r' => b'\r',
                    b't' => b'\t',
                    b'b' => 8,
                    byte => byte,
                });
                from += 2;
            } else {
                out.push(text[from]);
                from += 1;
            }
        }
        out
    }

    /// Escapes of every kind at every place of a block, few and many, alone and side by side.
    #[test]
    fn blocks_of_escapes_become_what_they_spell() {
        let pieces: [&[u8]; 13] = [
            b"a",
            b"bc",
            b"\\n",
            b"\\\"",
            b"\\\\",
            b"\\/",
            b"\\b",
            b"\\r",
            b"\\t",
            b"\xC3\xA9",
            b"nrt/b",
            b"some longer run of text ",
            b"u",
        ];
        let mut seed = 7_u32;
        for round in thinned(0..4000, 101) {
            let mut below = |most: usize| {
                seed = seed.wrapping_mul(1_103_515_245).wrapping_add(12345);
                (seed >> 8) as usize % most
            };
            let mut text = b"\\n".to_vec();
            let most = [3, 9, 13][round % 3];
            while text.len() < 300 {
                text.extend_from_slice(pieces[(below(most) * 5 + round) % 13]);
            }
            let odd: &[u8] = [&b"\\u0041"[..], b"\"", b"\\f", b"\\x", b"\\u"][round % 5];
            let at = 200 + below(80);
            // Not between a backslash and what it escapes.
            let at = (at..).find(|&at| {
                let before = text[..at]
                    .iter()
                    .rev()
                    .take_while(|&&byte| byte == b'\\')
                    .count();
                before % 2 == 0
            });
            let at = at.expect("a place");
            text.splice(at..at, odd.iter().copied());
            text.extend_from_slice(&[0; 64]);
            let given = text.clone();
            text[0] = b'\n';
            let super::Unescaped {
                read: from,
                written: to,
                ..
            } = super::unescape(&mut text, 2, 1);
            if !has_lanes() {
                assert_eq!((from, to), (2, 1));
                continue;
            }
            assert!(
                from == at || odd != b"\"" && from < at && at - from <= 65,
                "{from} of {at}"
            );
            assert!(from > 100, "{from}");
            assert_eq!(
                text[1..to],
                plainly(&given, 2, from),
                "{}",
                given.escape_ascii()
            );
            assert_eq!(text[from..], given[from..]);
        }
    }

    #[test]
    fn nothing_is_taken_before_a_first_escape_or_from_less_than_a_block() {
        let mut text = [b'a'; 129];
        let none = super::Unescaped::none;
        assert_eq!(super::unescape(&mut text, 0, 0), none(0, 0));
        assert_eq!(super::unescape(&mut text, 2, 1), none(2, 1));
        assert_eq!(super::unescape(&mut text[..63], 2, 1), none(2, 1));
    }

    #[test]
    fn a_text_with_few_escapes_is_told_from_one_with_many() {
        for (every, mostly_plain) in [(900, true), (60, false)] {
            let mut text = b"\\n".to_vec();
            while text.len() < 4000 {
                text.extend(core::iter::repeat_n(b'a', every));
                text.extend_from_slice(b"\\n");
            }
            text.extend_from_slice(b"\"");
            text.extend_from_slice(&[0; 64]);
            let told = super::unescape(&mut text, 2, 1).mostly_plain;
            assert!(told == mostly_plain || !has_lanes());
        }
    }
}
