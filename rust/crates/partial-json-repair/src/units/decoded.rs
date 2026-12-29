//! One decoded scalar (or original surrogate) with its source width, shared by every input kind.

use alloc::vec::Vec;

/// One decoded scalar or original surrogate, with its consumed source extent.
pub(crate) struct Decoded {
    pub(crate) value: u32,
    pub(crate) width: usize,
}

impl Decoded {
    pub(crate) fn append_to(&self, output: &mut Vec<u16>) {
        push_scalar(output, self.value);
    }
}

/// Write one decoded value as UTF-16: a BMP value (a lone surrogate included) as itself, a scalar
/// past U+FFFF as its pair.
pub(crate) fn push_scalar(output: &mut Vec<u16>, value: u32) {
    if let Ok(unit) = u16::try_from(value) {
        output.push(unit);
    } else if let Some(character) = char::from_u32(value) {
        output.extend_from_slice(character.encode_utf16(&mut [0; 2]));
    }
}

/// Decode at most one UTF-8 scalar from the start of `bytes` (only the first four are read).
/// A byte that starts no valid sequence decodes alone (width 1) as `MALFORMED_BYTE`: a malformed
/// subpart is a lead plus continuation bytes and a continuation never starts a valid sequence, so
/// byte by byte gives one `MALFORMED_BYTE` per bad byte, the default every route answers
/// (`partial_json_repair_kernels::overwrite_malformed`), with no subpart width to compute.
pub(crate) fn decode_utf8(bytes: &[u8]) -> Option<Decoded> {
    let first = *bytes.first()?;
    if first.is_ascii() {
        return Some(Decoded {
            value: first.into(),
            width: 1,
        });
    }
    let count = bytes.len().min(4);
    let valid = match partial_json_repair_kernels::utf8_checked(&bytes[..count]) {
        Ok(text) => text,
        Err(error) if error.valid_up_to() == 0 => {
            return Some(Decoded {
                value: partial_json_repair_kernels::MALFORMED_BYTE.into(),
                width: 1,
            });
        }
        Err(error) => partial_json_repair_kernels::utf8_text(&bytes[..error.valid_up_to()])?,
    };
    let character = valid.chars().next()?;
    Some(Decoded {
        value: character.into(),
        width: character.len_utf8(),
    })
}

/// The scalars of UTF-8 `bytes`, each malformed byte as `MALFORMED_BYTE` (`decode_utf8`).
pub(crate) fn utf8_scalars(bytes: &[u8]) -> impl Iterator<Item = u32> + Clone + '_ {
    let mut at = 0;
    core::iter::from_fn(move || {
        let decoded = decode_utf8(&bytes[at..])?;
        at += decoded.width;
        Some(decoded.value)
    })
}
