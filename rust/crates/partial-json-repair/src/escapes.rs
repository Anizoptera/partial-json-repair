//! The escapes of a JSON string.

use alloc::string::String;

/// Decodes an escaped string's body in `source` from its first backslash at `at` through its
/// closing quote, appending to `text` (which already holds the body before `at`); returns the
/// offset past the closing quote. Free of the machine so the decoder can write into the Document's
/// arena while the machine holds the builder.
pub(crate) fn decode_rest(source: &str, text: &mut String, mut at: usize) -> Result<usize, ()> {
    let bytes = source.as_bytes();
    // Every caller already found the first escape. Skip empty runs
    // between adjacent escapes and before the closing quote too.
    loop {
        let (c, width) = escape(bytes, at)?;
        text.push(c);
        at += width;
        match bytes.get(at) {
            Some(b'"') => return Ok(at + 1),
            Some(b'\\') => continue,
            _ => {}
        }
        let run = at;
        // The delimiter is already known. Keep apostrophes in the same
        // run and skip the short head scan on each span between escapes.
        loop {
            at += partial_json_repair_kernels::string_stop(&bytes[at..]);
            if bytes.get(at) != Some(&b'\'') {
                break;
            }
            at += 1;
        }
        text.push_str(&source[run..at]);
        match bytes.get(at) {
            Some(b'"') => return Ok(at + 1),
            Some(b'\\') => {}
            _ => return Err(()),
        }
    }
}

// No two-byte JSON escape decodes to zero. Unicode escapes need the caller's
// surrogate policy, so both readers handle that case separately.
#[inline]
pub(crate) fn simple_escape(code: u8) -> Option<core::num::NonZeroU8> {
    const DECODE: [u8; 256] = {
        let mut table = [0; 256];
        table[b'"' as usize] = b'"';
        table[b'\\' as usize] = b'\\';
        table[b'/' as usize] = b'/';
        table[b'b' as usize] = 8;
        table[b'f' as usize] = 12;
        table[b'n' as usize] = b'\n';
        table[b'r' as usize] = b'\r';
        table[b't' as usize] = b'\t';
        table
    };
    core::num::NonZeroU8::new(DECODE[usize::from(code)])
}

/// One escape at `at` (its backslash): the character and the bytes it spans.
pub(crate) fn escape(bytes: &[u8], at: usize) -> Result<(char, usize), ()> {
    let code = *bytes.get(at + 1).ok_or(())?;
    if code != b'u' {
        return Ok((char::from(simple_escape(code).ok_or(())?.get()), 2));
    }
    let high = hex4(bytes, at + 2)?;
    if !(0xd800..0xdc00).contains(&high) {
        return char::from_u32(high).map(|c| (c, 6)).ok_or(());
    }
    if bytes.get(at + 6..at + 8) != Some(b"\\u") {
        return Err(());
    }
    let low = hex4(bytes, at + 8)?;
    if !(0xdc00..0xe000).contains(&low) {
        return Err(());
    }
    let scalar = 0x10000 + ((high - 0xd800) << 10) + (low - 0xdc00);
    char::from_u32(scalar).map(|c| (c, 12)).ok_or(())
}

fn hex4(bytes: &[u8], at: usize) -> Result<u32, ()> {
    let digits = bytes.get(at..at + 4).ok_or(())?;
    let mut value = 0u32;
    for &digit in digits {
        value = value * 16 + char::from(digit).to_digit(16).ok_or(())?;
    }
    Ok(value)
}

/// The escape the end of a string's source cut short: a lone `\`, or `\u` with under four digits.
/// The value leaves it out, and the cut names it.
pub(crate) fn unfinished_escape(source: &[u8]) -> &str {
    let digits = source.iter().rev().take_while(|b| b.is_ascii_hexdigit());
    let digits = digits.count();
    let before = &source[..source.len() - digits];
    let from = match before.last() {
        Some(b'\\') if digits == 0 => before.len() - 1,
        Some(b'u') if digits < 4 && before.len() > 1 => before.len() - 2,
        _ => return "",
    };
    let slashes = source[..=from].iter().rev().take_while(|&&b| b == b'\\');
    if slashes.count() % 2 == 0 {
        return "";
    }
    partial_json_repair_kernels::utf8_text(&source[from..]).unwrap_or_default()
}
