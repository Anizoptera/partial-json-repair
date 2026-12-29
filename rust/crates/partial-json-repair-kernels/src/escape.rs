//! JSON string escaping for writers: `text` appended to `out` as a string body (no quotes).
//!
//! Design (sonic-rs `util/string.rs` `format_string`, read at cec949b, where sonic-rs writes
//! untyped values 2.03x cheaper than the core crate on `write-only:file/twitter`): reserve the
//! worst case once per string, then COPY 16 bytes and only then test them, so a run with nothing
//! to escape costs one load, one store and one test per 16 bytes, and an escape is a table lookup.
//! The previous writer found each run with the scanner's `string_stop`, which also stops on `'`
//! (no escape needed, frequent in prose), and appended each run through a capacity-checked
//! `push_str`.
//!
//! Two tiers: a safe one on every target, and one loop over blocks whose test is SSE2 under `simd` or
//! NEON under `escape-neon` (the core turns each on for its own targets).

use alloc::string::String;

/// The escape for each byte below 0x80: empty for a byte copied as is.
const fn escape_of(byte: u8) -> &'static [u8] {
    match byte {
        b'"' => b"\\\"",
        b'\\' => b"\\\\",
        b'\n' => b"\\n",
        b'\r' => b"\\r",
        b'\t' => b"\\t",
        0x08 => b"\\b",
        0x0c => b"\\f",
        0x00..=0x1f => &CONTROL[byte as usize],
        _ => b"",
    }
}

/// `\u00XX` for every control byte, built at compile time.
const CONTROL: [[u8; 6]; 32] = {
    const HEX: &[u8; 16] = b"0123456789abcdef";
    let mut table = [[0u8; 6]; 32];
    let mut byte = 0;
    while byte < 32 {
        table[byte] = [b'\\', b'u', b'0', b'0', HEX[byte >> 4], HEX[byte & 15]];
        byte += 1;
    }
    table
};

/// Whether `byte` needs an escape.
#[inline(always)]
const fn needs(byte: u8) -> bool {
    byte < 0x20 || byte == b'"' || byte == b'\\'
}

/// Appends `text` escaped as a JSON string body to `out`.
#[inline]
pub fn escape_into(text: &str, out: &mut String) {
    #[cfg(any(
        all(
            feature = "escape-neon",
            target_arch = "aarch64",
            target_feature = "neon"
        ),
        all(feature = "simd", target_arch = "x86_64", target_feature = "sse2")
    ))]
    blocks::escape_into(text, out);
    #[cfg(not(any(
        all(
            feature = "escape-neon",
            target_arch = "aarch64",
            target_feature = "neon"
        ),
        all(feature = "simd", target_arch = "x86_64", target_feature = "sse2")
    )))]
    escape_safe(text, out);
}

/// The safe tier: runs between escapes copied whole, each escape from the table.
pub fn escape_safe(text: &str, out: &mut String) {
    let bytes = text.as_bytes();
    let mut run = 0;
    for (at, &byte) in bytes.iter().enumerate() {
        if needs(byte) {
            // Escapable bytes are ASCII, so both ends are character boundaries.
            out.push_str(&text[run..at]);
            for &b in escape_of(byte) {
                out.push(char::from(b));
            }
            run = at + 1;
        }
    }
    out.push_str(&text[run..]);
}

#[cfg(any(
    all(
        feature = "escape-neon",
        target_arch = "aarch64",
        target_feature = "neon"
    ),
    all(feature = "simd", target_arch = "x86_64", target_feature = "sse2")
))]
#[allow(unsafe_code, reason = "writes into reserved spare capacity")]
mod blocks {
    #[cfg(target_arch = "aarch64")]
    use super::neon::first_escape;
    use super::{String, escape_of, needs};

    /// Where the first byte of `block` stands that needs an escape.
    #[cfg(target_arch = "x86_64")]
    #[inline(always)]
    fn first_escape(block: &[u8; 16]) -> Option<usize> {
        use crate::{Vector, sse2::Sse2};
        let v = Sse2::load(block);
        let hits = v.lt(0x20).or(v.eq(b'"')).or(v.eq(b'\\')).movemask();
        (hits != 0).then(|| hits.trailing_zeros() as usize)
    }

    pub(super) fn escape_into(text: &str, out: &mut String) {
        let bytes = text.as_bytes();
        // Worst case: every byte a six-byte `\u00XX`, plus one 16-byte store past the last byte.
        out.reserve(bytes.len() * 6 + 16);
        // SAFETY: only ASCII escapes and whole runs of `text` (valid UTF-8, cut only before or
        // after an ASCII byte) are written, so the String stays UTF-8 once its length is set below.
        let vec = unsafe { out.as_mut_vec() };
        let start = vec.len();
        // Every write below lands inside the capacity reserved above: `written` never passes
        // `len * 6`, and a store reaches 16 bytes past it at most.
        let base = vec[start..].as_mut_ptr_range().start;
        let base = base.cast::<u8>();
        let mut written = 0usize;
        let mut at = 0usize;
        while let Some(block) = bytes.get(at..).and_then(|rest| rest.first_chunk()) {
            store(base, written, block);
            let Some(first) = first_escape(block) else {
                at += 16;
                written += 16;
                continue;
            };
            at += first;
            written += first;
            while at < bytes.len() && needs(bytes[at]) {
                written = put(base, written, escape_of(bytes[at]));
                at += 1;
            }
        }
        while at < bytes.len() {
            let byte = bytes[at];
            written = if needs(byte) {
                put(base, written, escape_of(byte))
            } else {
                put(base, written, &[byte])
            };
            at += 1;
        }
        // SAFETY: `start + written` bytes are initialised (the writes above) and fit the reserve.
        unsafe { vec.set_len(start + written) };
    }

    #[inline(always)]
    fn at(base: *mut u8, written: usize) -> *mut u8 {
        // `written` stays inside the reserved capacity (see `escape_into`); the writes check nothing.
        base.wrapping_add(written)
    }
    #[inline(always)]
    fn store(base: *mut u8, written: usize, block: &[u8; 16]) {
        let to = at(base, written).cast::<[u8; 16]>();
        // SAFETY: 16 bytes past `written` fit the reserve (see `escape_into`).
        unsafe { to.write_unaligned(*block) }
    }
    #[inline(always)]
    fn put(base: *mut u8, written: usize, run: &[u8]) -> usize {
        let to = at(base, written);
        // SAFETY: at most six bytes past `written`, inside the reserve; `run` cannot overlap the
        // String's spare capacity.
        unsafe { core::ptr::copy_nonoverlapping(run.as_ptr(), to, run.len()) };
        written + run.len()
    }
}

#[cfg(all(
    feature = "escape-neon",
    target_arch = "aarch64",
    target_feature = "neon"
))]
#[allow(
    unsafe_code,
    reason = "NEON intrinsics; the feature is enabled at compile time"
)]
mod neon {
    use core::arch::aarch64::{
        uint8x16_t, vceqq_u8, vcleq_u8, vdupq_n_u8, vget_lane_u64, vld1q_u8, vmaxvq_u8, vorrq_u8,
        vreinterpret_u64_u8, vreinterpretq_u16_u8, vshrn_n_u16,
    };

    /// Where the first byte of `block` stands that needs an escape.
    #[inline(always)]
    pub(super) fn first_escape(block: &[u8; 16]) -> Option<usize> {
        // SAFETY: the array holds the sixteen bytes read, at any alignment.
        let v = unsafe { vld1q_u8(block.as_ptr()) };
        let hit = or(
            le(v, splat(0x1f)),
            or(eq(v, splat(b'"')), eq(v, splat(b'\\'))),
        );
        (max(hit) != 0).then(|| first_hit(hit))
    }
    #[inline(always)]
    fn splat(byte: u8) -> uint8x16_t {
        // SAFETY: register-only NEON op; NEON is enabled for this build (module `cfg`).
        unsafe { vdupq_n_u8(byte) }
    }
    #[inline(always)]
    fn or(a: uint8x16_t, b: uint8x16_t) -> uint8x16_t {
        // SAFETY: register-only NEON op; NEON is enabled for this build (module `cfg`).
        unsafe { vorrq_u8(a, b) }
    }
    #[inline(always)]
    fn eq(a: uint8x16_t, b: uint8x16_t) -> uint8x16_t {
        // SAFETY: register-only NEON op; NEON is enabled for this build (module `cfg`).
        unsafe { vceqq_u8(a, b) }
    }
    #[inline(always)]
    fn le(a: uint8x16_t, b: uint8x16_t) -> uint8x16_t {
        // SAFETY: register-only NEON op; NEON is enabled for this build (module `cfg`).
        unsafe { vcleq_u8(a, b) }
    }
    #[inline(always)]
    fn max(a: uint8x16_t) -> u8 {
        // SAFETY: register-only NEON op; NEON is enabled for this build (module `cfg`).
        unsafe { vmaxvq_u8(a) }
    }
    /// Index of the first set lane: four bits per lane after the narrowing shift.
    #[inline(always)]
    fn first_hit(hit: uint8x16_t) -> usize {
        let nibbles = narrow(hit);
        (nibbles.trailing_zeros() / 4) as usize
    }
    #[inline(always)]
    fn narrow(hit: uint8x16_t) -> u64 {
        // SAFETY: register-only NEON op; NEON is enabled for this build (module `cfg`).
        let wide = unsafe { vreinterpretq_u16_u8(hit) };
        // SAFETY: register-only NEON op; NEON is enabled for this build (module `cfg`).
        let half = unsafe { vshrn_n_u16(wide, 4) };
        // SAFETY: register-only NEON op; NEON is enabled for this build (module `cfg`).
        let lanes = unsafe { vreinterpret_u64_u8(half) };
        // SAFETY: register-only NEON op; NEON is enabled for this build (module `cfg`).
        unsafe { vget_lane_u64(lanes, 0) }
    }
}

#[cfg(test)]
mod tests {
    use super::{escape_into, escape_safe};
    use alloc::string::String;
    /// Every tier against the plain per-byte definition, at every length up to past two vectors,
    /// with each byte class (plain ASCII, quote, backslash, each control, multi-byte UTF-8) at
    /// every position, so a lane, a vector edge or the tail cannot hide a miss.
    #[test]
    fn tiers_escape_as_the_definition() {
        let reference = |text: &str| {
            let mut out = String::new();
            for c in text.chars() {
                match c {
                    '"' => out.push_str("\\\""),
                    '\\' => out.push_str("\\\\"),
                    '\n' => out.push_str("\\n"),
                    '\r' => out.push_str("\\r"),
                    '\t' => out.push_str("\\t"),
                    '\u{8}' => out.push_str("\\b"),
                    '\u{c}' => out.push_str("\\f"),
                    c if (c as u32) < 0x20 => out.push_str(&alloc::format!("\\u{:04x}", c as u32)),
                    c => out.push(c),
                }
            }
            out
        };
        let specials: [&str; 6] = ["\"", "\\", "\n", "\u{1}", "\u{1f}", "é"];
        for len in 0..40 {
            for special in specials {
                for at in 0..=len {
                    let mut text = String::new();
                    for i in 0..len {
                        if i == at {
                            text.push_str(special);
                        } else {
                            text.push(char::from(b'a' + (i % 26) as u8));
                        }
                    }
                    let want = reference(&text);
                    let (mut fast, mut safe) = (String::from("x"), String::from("x"));
                    escape_into(&text, &mut fast);
                    escape_safe(&text, &mut safe);
                    assert_eq!(fast[1..], want, "{text:?}");
                    assert_eq!(safe[1..], want, "{text:?}");
                }
            }
        }
    }
}
