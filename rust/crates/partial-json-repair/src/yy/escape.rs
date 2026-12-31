//! Strings as JSON spells them, for the writers.
//!
//! From sonic-rs 0.5 (cec949b), Apache-2.0: the licence stands beside this file.

use core::slice::from_raw_parts;

#[cfg(not(all(target_feature = "neon", target_arch = "aarch64")))]
use sonic_simd::u8x32;
use sonic_simd::{BitMask, Mask, Simd, u8x16};

#[inline(always)]
unsafe fn load<V: Simd>(ptr: *const u8) -> V {
    unsafe {
        let chunk = from_raw_parts(ptr, V::LANES);
        V::from_slice_unaligned_unchecked(chunk)
    }
}

const QUOTE_TAB: [(u8, [u8; 8]); 256] = [
    // 0x00 ~ 0x1f
    (6, *b"\\u0000\0\0"),
    (6, *b"\\u0001\0\0"),
    (6, *b"\\u0002\0\0"),
    (6, *b"\\u0003\0\0"),
    (6, *b"\\u0004\0\0"),
    (6, *b"\\u0005\0\0"),
    (6, *b"\\u0006\0\0"),
    (6, *b"\\u0007\0\0"),
    (2, *b"\\b\0\0\0\0\0\0"),
    (2, *b"\\t\0\0\0\0\0\0"),
    (2, *b"\\n\0\0\0\0\0\0"),
    (6, *b"\\u000b\0\0"),
    (2, *b"\\f\0\0\0\0\0\0"),
    (2, *b"\\r\0\0\0\0\0\0"),
    (6, *b"\\u000e\0\0"),
    (6, *b"\\u000f\0\0"),
    (6, *b"\\u0010\0\0"),
    (6, *b"\\u0011\0\0"),
    (6, *b"\\u0012\0\0"),
    (6, *b"\\u0013\0\0"),
    (6, *b"\\u0014\0\0"),
    (6, *b"\\u0015\0\0"),
    (6, *b"\\u0016\0\0"),
    (6, *b"\\u0017\0\0"),
    (6, *b"\\u0018\0\0"),
    (6, *b"\\u0019\0\0"),
    (6, *b"\\u001a\0\0"),
    (6, *b"\\u001b\0\0"),
    (6, *b"\\u001c\0\0"),
    (6, *b"\\u001d\0\0"),
    (6, *b"\\u001e\0\0"),
    (6, *b"\\u001f\0\0"),
    // 0x20 ~ 0x2f
    (0, [0; 8]),
    (0, [0; 8]),
    (2, *b"\\\"\0\0\0\0\0\0"),
    (0, [0; 8]),
    (0, [0; 8]),
    (0, [0; 8]),
    (0, [0; 8]),
    (0, [0; 8]),
    (0, [0; 8]),
    (0, [0; 8]),
    (0, [0; 8]),
    (0, [0; 8]),
    (0, [0; 8]),
    (0, [0; 8]),
    (0, [0; 8]),
    (0, [0; 8]),
    // 0x30 ~ 0x3f
    (0, [0; 8]),
    (0, [0; 8]),
    (0, [0; 8]),
    (0, [0; 8]),
    (0, [0; 8]),
    (0, [0; 8]),
    (0, [0; 8]),
    (0, [0; 8]),
    (0, [0; 8]),
    (0, [0; 8]),
    (0, [0; 8]),
    (0, [0; 8]),
    (0, [0; 8]),
    (0, [0; 8]),
    (0, [0; 8]),
    (0, [0; 8]),
    // 0x40 ~ 0x4f
    (0, [0; 8]),
    (0, [0; 8]),
    (0, [0; 8]),
    (0, [0; 8]),
    (0, [0; 8]),
    (0, [0; 8]),
    (0, [0; 8]),
    (0, [0; 8]),
    (0, [0; 8]),
    (0, [0; 8]),
    (0, [0; 8]),
    (0, [0; 8]),
    (0, [0; 8]),
    (0, [0; 8]),
    (0, [0; 8]),
    (0, [0; 8]),
    // 0x50 ~ 0x5f
    (0, [0; 8]),
    (0, [0; 8]),
    (0, [0; 8]),
    (0, [0; 8]),
    (0, [0; 8]),
    (0, [0; 8]),
    (0, [0; 8]),
    (0, [0; 8]),
    (0, [0; 8]),
    (0, [0; 8]),
    (0, [0; 8]),
    (0, [0; 8]),
    (2, *b"\\\\\0\0\0\0\0\0"),
    (0, [0; 8]),
    (0, [0; 8]),
    (0, [0; 8]),
    // 0x60 ~ 0xff
    (0, [0; 8]),
    (0, [0; 8]),
    (0, [0; 8]),
    (0, [0; 8]),
    (0, [0; 8]),
    (0, [0; 8]),
    (0, [0; 8]),
    (0, [0; 8]),
    (0, [0; 8]),
    (0, [0; 8]),
    (0, [0; 8]),
    (0, [0; 8]),
    (0, [0; 8]),
    (0, [0; 8]),
    (0, [0; 8]),
    (0, [0; 8]),
    (0, [0; 8]),
    (0, [0; 8]),
    (0, [0; 8]),
    (0, [0; 8]),
    (0, [0; 8]),
    (0, [0; 8]),
    (0, [0; 8]),
    (0, [0; 8]),
    (0, [0; 8]),
    (0, [0; 8]),
    (0, [0; 8]),
    (0, [0; 8]),
    (0, [0; 8]),
    (0, [0; 8]),
    (0, [0; 8]),
    (0, [0; 8]),
    (0, [0; 8]),
    (0, [0; 8]),
    (0, [0; 8]),
    (0, [0; 8]),
    (0, [0; 8]),
    (0, [0; 8]),
    (0, [0; 8]),
    (0, [0; 8]),
    (0, [0; 8]),
    (0, [0; 8]),
    (0, [0; 8]),
    (0, [0; 8]),
    (0, [0; 8]),
    (0, [0; 8]),
    (0, [0; 8]),
    (0, [0; 8]),
    (0, [0; 8]),
    (0, [0; 8]),
    (0, [0; 8]),
    (0, [0; 8]),
    (0, [0; 8]),
    (0, [0; 8]),
    (0, [0; 8]),
    (0, [0; 8]),
    (0, [0; 8]),
    (0, [0; 8]),
    (0, [0; 8]),
    (0, [0; 8]),
    (0, [0; 8]),
    (0, [0; 8]),
    (0, [0; 8]),
    (0, [0; 8]),
    (0, [0; 8]),
    (0, [0; 8]),
    (0, [0; 8]),
    (0, [0; 8]),
    (0, [0; 8]),
    (0, [0; 8]),
    (0, [0; 8]),
    (0, [0; 8]),
    (0, [0; 8]),
    (0, [0; 8]),
    (0, [0; 8]),
    (0, [0; 8]),
    (0, [0; 8]),
    (0, [0; 8]),
    (0, [0; 8]),
    (0, [0; 8]),
    (0, [0; 8]),
    (0, [0; 8]),
    (0, [0; 8]),
    (0, [0; 8]),
    (0, [0; 8]),
    (0, [0; 8]),
    (0, [0; 8]),
    (0, [0; 8]),
    (0, [0; 8]),
    (0, [0; 8]),
    (0, [0; 8]),
    (0, [0; 8]),
    (0, [0; 8]),
    (0, [0; 8]),
    (0, [0; 8]),
    (0, [0; 8]),
    (0, [0; 8]),
    (0, [0; 8]),
    (0, [0; 8]),
    (0, [0; 8]),
    (0, [0; 8]),
    (0, [0; 8]),
    (0, [0; 8]),
    (0, [0; 8]),
    (0, [0; 8]),
    (0, [0; 8]),
    (0, [0; 8]),
    (0, [0; 8]),
    (0, [0; 8]),
    (0, [0; 8]),
    (0, [0; 8]),
    (0, [0; 8]),
    (0, [0; 8]),
    (0, [0; 8]),
    (0, [0; 8]),
    (0, [0; 8]),
    (0, [0; 8]),
    (0, [0; 8]),
    (0, [0; 8]),
    (0, [0; 8]),
    (0, [0; 8]),
    (0, [0; 8]),
    (0, [0; 8]),
    (0, [0; 8]),
    (0, [0; 8]),
    (0, [0; 8]),
    (0, [0; 8]),
    (0, [0; 8]),
    (0, [0; 8]),
    (0, [0; 8]),
    (0, [0; 8]),
    (0, [0; 8]),
    (0, [0; 8]),
    (0, [0; 8]),
    (0, [0; 8]),
    (0, [0; 8]),
    (0, [0; 8]),
    (0, [0; 8]),
    (0, [0; 8]),
    (0, [0; 8]),
    (0, [0; 8]),
    (0, [0; 8]),
    (0, [0; 8]),
    (0, [0; 8]),
    (0, [0; 8]),
    (0, [0; 8]),
    (0, [0; 8]),
    (0, [0; 8]),
    (0, [0; 8]),
    (0, [0; 8]),
    (0, [0; 8]),
    (0, [0; 8]),
    (0, [0; 8]),
    (0, [0; 8]),
    (0, [0; 8]),
    (0, [0; 8]),
    (0, [0; 8]),
    (0, [0; 8]),
    (0, [0; 8]),
    (0, [0; 8]),
];

const NEED_ESCAPED: [u8; 256] = [
    1, 1, 1, 1, 1, 1, 1, 1, 1, 1, 1, 1, 1, 1, 1, 1, 1, 1, 1, 1, 1, 1, 1, 1, 1, 1, 1, 1, 1, 1, 1, 1,
    0, 0, 1, 0, 0, 0, 0, 0, 0, 0, 0, 0, 0, 0, 0, 0, 0, 0, 0, 0, 0, 0, 0, 0, 0, 0, 0, 0, 0, 0, 0, 0,
    0, 0, 0, 0, 0, 0, 0, 0, 0, 0, 0, 0, 0, 0, 0, 0, 0, 0, 0, 0, 0, 0, 0, 0, 0, 0, 0, 0, 1, 0, 0, 0,
    0, 0, 0, 0, 0, 0, 0, 0, 0, 0, 0, 0, 0, 0, 0, 0, 0, 0, 0, 0, 0, 0, 0, 0, 0, 0, 0, 0, 0, 0, 0, 0,
    0, 0, 0, 0, 0, 0, 0, 0, 0, 0, 0, 0, 0, 0, 0, 0, 0, 0, 0, 0, 0, 0, 0, 0, 0, 0, 0, 0, 0, 0, 0, 0,
    0, 0, 0, 0, 0, 0, 0, 0, 0, 0, 0, 0, 0, 0, 0, 0, 0, 0, 0, 0, 0, 0, 0, 0, 0, 0, 0, 0, 0, 0, 0, 0,
    0, 0, 0, 0, 0, 0, 0, 0, 0, 0, 0, 0, 0, 0, 0, 0, 0, 0, 0, 0, 0, 0, 0, 0, 0, 0, 0, 0, 0, 0, 0, 0,
    0, 0, 0, 0, 0, 0, 0, 0, 0, 0, 0, 0, 0, 0, 0, 0, 0, 0, 0, 0, 0, 0, 0, 0, 0, 0, 0, 0, 0, 0, 0, 0,
];

// Split QUOTE_TAB into two aligned tables for faster indexing:
// - QUOTE_LEN: 1 byte/entry (direct index, no multiply)
// - QUOTE_ESC: 8 bytes/entry (ch << 3 shift index, no multiply)
static QUOTE_LEN: [u8; 256] = {
    let mut t = [0u8; 256];
    let mut i = 0;
    while i < 256 {
        t[i] = QUOTE_TAB[i].0;
        i += 1;
    }
    t
};

static QUOTE_ESC: [[u8; 8]; 256] = {
    let mut t = [[0u8; 8]; 256];
    let mut i = 0;
    while i < 256 {
        t[i] = QUOTE_TAB[i].1;
        i += 1;
    }
    t
};

// only check the src length.
#[inline(always)]
pub(crate) unsafe fn escape_unchecked(src: &mut *const u8, nb: &mut usize, dst: &mut *mut u8) {
    unsafe {
        debug_assert!(*nb >= 1);
        loop {
            let ch = *(*src);
            // Fast path: " and \ are the most common escaped chars.
            // Emit directly without table lookup.
            if ch == b'"' {
                *(*dst) = b'\\';
                *(*dst).add(1) = b'"';
                *dst = (*dst).add(2);
            } else if ch == b'\\' {
                *(*dst) = b'\\';
                *(*dst).add(1) = b'\\';
                *dst = (*dst).add(2);
            } else {
                // Slow path: control chars → table lookup with aligned tables.
                let cnt = QUOTE_LEN[ch as usize] as usize;
                debug_assert!(cnt != 0);
                core::ptr::copy_nonoverlapping(QUOTE_ESC[ch as usize].as_ptr(), *dst, 8);
                *dst = (*dst).add(cnt);
            }
            *src = (*src).add(1);
            *nb -= 1;
            if *nb == 0 || NEED_ESCAPED[*(*src) as usize] == 0 {
                return;
            }
        }
    }
}

#[inline(always)]
fn check_cross_page(ptr: *const u8, step: usize) -> bool {
    #[cfg(any(target_os = "linux", target_os = "macos"))]
    {
        let page_size = 4096;
        ((ptr as usize & (page_size - 1)) + step) > page_size
    }

    #[cfg(not(any(target_os = "linux", target_os = "macos")))]
    {
        // not check page cross in fallback envs, always true
        let (_, _) = (ptr, step);
        true
    }
}

/// A text up to this long takes the room of the longest escape for each byte in one step.
pub(crate) const SHORT: usize = 1024;

/// How much of the `left` bytes of a long text to write on one test of the room, which counts the longest
/// escape for each of these: few tests, in what [`roomy`] leaves free.
#[inline(always)]
pub(crate) fn part(left: usize) -> usize {
    left.min(192.max(left / 16))
}

/// The room to take for `left` bytes of a long text at once. Half as much again as they are, and a
/// little, holds the escapes of nearly every text and the test of each [`part`], so it is taken once.
#[inline(always)]
pub(crate) const fn roomy(left: usize) -> usize {
    left + left / 2 + SHORT
}

/// Which bytes of `block` need an escape.
#[inline(always)]
fn escaped<V: Simd<Element = u8>>(block: &V) -> <V::Mask as Mask>::BitMask
where
    V::Mask: core::ops::BitOr<Output = V::Mask>,
{
    (block.le(&V::splat(0x1f)) | block.eq(&V::splat(b'"')) | block.eq(&V::splat(b'\\'))).bitmask()
}

/// Writes the `left` bytes at `src` to `p`, escaped: where they end.
///
/// # Safety
/// Sixteen bytes behind the text can be read. At `p` there is room for six times the text and sixteen
/// bytes more.
#[inline(always)]
pub(crate) unsafe fn fill(mut p: *mut u8, mut src: *const u8, mut left: usize) -> *mut u8 {
    // SAFETY: a block is loaded while text is left, so it ends inside what can be read; the room
    // holds every byte written and one block more.
    unsafe {
        // Full blocks test no length; the last partial block is masked once.
        while left > 0 {
            let block = u8x16::loadu(src);
            block.storeu(p);
            let mut hits = escaped(&block);
            if left >= 16 {
                if hits.all_zero() {
                    (src, p, left) = (src.add(16), p.add(16), left - 16);
                    continue;
                }
            } else {
                hits = hits.clear_high_bits(16 - left);
                if hits.all_zero() {
                    return p.add(left);
                }
            }
            let at = hits.first_offset();
            (src, p, left) = (src.add(at), p.add(at), left - at);
            escape_unchecked(&mut src, &mut left, &mut p);
        }
    }
    p
}

/// Copies the text at `src` to `p` up to its first escape: how many of its `left` bytes.
///
/// # Safety
/// As [`fill`], with room for the text as it stands and sixteen bytes more.
#[inline(always)]
pub(crate) unsafe fn copy_plain(p: *mut u8, src: *const u8, left: usize) -> usize {
    let mut at = 0;
    // SAFETY: a block is loaded while text is left.
    unsafe {
        while at < left {
            let block = u8x16::loadu(src.add(at));
            block.storeu(p.add(at));
            let hits = escaped(&block);
            if !hits.all_zero() {
                return left.min(at + hits.first_offset());
            }
            at += 16;
        }
    }
    left
}

#[cfg(all(target_arch = "aarch64", target_feature = "neon"))]
type Block = u8x16;
#[cfg(not(all(target_arch = "aarch64", target_feature = "neon")))]
type Block = u8x32;
const LANES: usize = Block::LANES;

/// [`fill`] on a text with nothing to read behind it.
///
/// # Safety
/// At `dptr` there is room for six times the `nb` bytes of the text at `sptr` and [`LANES`] more.
#[inline(always)]
unsafe fn fill_from_text(mut dptr: *mut u8, mut sptr: *const u8, mut nb: usize) -> *mut u8 {
    let mut v: Block;
    // SAFETY: a block is loaded from inside the text, or where the rest of its page can be read, or
    // from a copy; the room holds every byte written and one block more.
    unsafe {
        while nb >= LANES {
            v = load(sptr);
            v.write_to_slice_unaligned_unchecked(core::slice::from_raw_parts_mut(dptr, LANES));
            let mask = escaped(&v);
            if mask.all_zero() {
                nb -= LANES;
                dptr = dptr.add(LANES);
                sptr = sptr.add(LANES);
            } else {
                let cn = mask.first_offset();
                nb -= cn;
                dptr = dptr.add(cn);
                sptr = sptr.add(cn);
                escape_unchecked(&mut sptr, &mut nb, &mut dptr);
            }
        }

        let mut temp: [u8; LANES] = [0u8; LANES];
        while nb > 0 {
            v = if check_cross_page(sptr, LANES) {
                core::ptr::copy_nonoverlapping(sptr, temp[..].as_mut_ptr(), nb);
                load(temp[..].as_ptr())
            } else {
                #[cfg(not(debug_assertions))]
                {
                    // disable memory sanitizer here
                    load(sptr)
                }
                #[cfg(debug_assertions)]
                {
                    core::ptr::copy_nonoverlapping(sptr, temp[..].as_mut_ptr(), nb);
                    load(temp[..].as_ptr())
                }
            };
            v.write_to_slice_unaligned_unchecked(core::slice::from_raw_parts_mut(dptr, LANES));

            let mask = escaped(&v).clear_high_bits(LANES - nb);
            if mask.all_zero() {
                dptr = dptr.add(nb);
                break;
            } else {
                let cn = mask.first_offset();
                nb -= cn;
                dptr = dptr.add(cn);
                sptr = sptr.add(cn);
                escape_unchecked(&mut sptr, &mut nb, &mut dptr);
            }
        }
    }
    dptr
}

/// Room for `more` bytes behind `out`. One that holds nothing yet is made anew: to grow it passes through
/// code for every other case, which costs a small value written alone as much as the memory does.
#[inline]
pub(super) fn make_room(out: &mut alloc::vec::Vec<u8>, more: usize) {
    if out.capacity() == 0 {
        *out = alloc::vec::Vec::with_capacity(more);
    } else {
        out.reserve(more);
    }
}

/// Appends `text` to `out` as a quoted JSON string.
#[inline]
pub(crate) fn push_quoted(text: &str, out: &mut alloc::string::String) {
    if text.len() > SHORT {
        return push_long(text, out);
    }
    // SAFETY: the room is reserved for the longest escape of each byte; only the text's own
    // characters, ASCII escapes and quotes are written, all up to the new length.
    unsafe {
        let out = out.as_mut_vec();
        make_room(out, text.len() * 6 + 2 + LANES);
        let to = out.as_mut_ptr().add(out.len());
        *to = b'"';
        let end = fill_from_text(to.add(1), text.as_ptr(), text.len());
        *end = b'"';
        out.set_len(end.add(1).offset_from(out.as_ptr()) as usize);
    }
}

/// [`push_quoted`] for a long text. It takes the text's own length, and past the first escape room for
/// one part at a time: a caller who keeps the string would keep room for six times the text.
#[inline(never)]
fn push_long(text: &str, out: &mut alloc::string::String) {
    // SAFETY: as in `push_quoted`; before each part there is room for it, whatever it holds, for the
    // rest as it stands, a quote and one block more.
    unsafe {
        let out = out.as_mut_vec();
        make_room(out, roomy(text.len()));
        let mut to = out.as_mut_ptr().add(out.len());
        *to = b'"';
        to = to.add(1);
        let (mut from, mut left) = (text.as_ptr(), text.len());
        while left >= LANES {
            let block: Block = load(from);
            block.storeu(to);
            if !escaped(&block).all_zero() {
                break;
            }
            (from, to, left) = (from.add(LANES), to.add(LANES), left - LANES);
        }
        while left > 0 {
            let part = part(left);
            let room = left + 5 * part + 1 + LANES;
            let written = to.offset_from(out.as_ptr()) as usize;
            if out.capacity() - written < room {
                out.set_len(written);
                out.reserve(room);
                to = out.as_mut_ptr().add(written);
            }
            to = fill_from_text(to, from, part);
            (from, left) = (from.add(part), left - part);
        }
        *to = b'"';
        out.set_len(to.add(1).offset_from(out.as_ptr()) as usize);
    }
}

#[cfg(test)]
mod test {
    use super::*;
    use alloc::string::String;

    fn quoted(text: &str) -> String {
        let mut out = String::new();
        push_quoted(text, &mut out);
        out
    }

    #[test]
    fn what_stands_behind_a_short_text_changes_nothing() {
        // The last block of the text is loaded whole (when that does not cross a page), so the bytes
        // behind a short text are read. `serialize_char` passes a string that lives in a 4-byte
        // local; with 0x80 in the bytes after it, `'"'` came out as `"\x80"` (invalid UTF-8).
        for junk in [0x00u8, 0x80, 0xff] {
            for c in ['"', '\\', '\n', '\0', 'a'] {
                // the char at the start of a 64-byte aligned buffer filled with `junk`, as in
                // `serialize_char` with whatever the stack held
                #[repr(align(64))]
                struct Buf([u8; 64]);
                let mut buf = Buf([junk; 64]);
                assert_eq!(
                    quoted(c.encode_utf8(&mut buf.0)),
                    serde_json::to_string(&c).unwrap(),
                    "{c:?} with 0x{junk:02x} behind it"
                );
            }
        }
    }

    /// Runs of escapes of every length around that of one test of the room, at every place of a
    /// block, behind text that fills the room there was: what is stored must stay inside.
    #[test]
    fn a_text_is_quoted_as_serde_json_quotes_it() {
        for plain in 0..=2 * 32 + 1 {
            for run in (0..=33).chain([SHORT - 1, SHORT, 12 * SHORT]) {
                for escape in ["\"", "\\", "\u{1}", "\n"] {
                    let text =
                        ["é".repeat(plain % 3), "a".repeat(plain), escape.repeat(run)].concat();
                    let text = [&*text, "tail", &*text].concat();
                    let mut out = String::from("before");
                    out.shrink_to_fit();
                    push_quoted(&text, &mut out);
                    let theirs = serde_json::to_string(&text).unwrap();
                    assert_eq!(out.strip_prefix("before"), Some(&*theirs));
                }
            }
        }
    }
}
