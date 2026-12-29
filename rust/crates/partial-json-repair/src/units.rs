//! Text in the caller's encoding, read unit by unit where a position or an excerpt is asked for.

use alloc::vec::Vec;

pub(crate) mod decoded;
mod wtf8;
pub(crate) use wtf8::{Transcoder, decode as wtf8_decode, encode as wtf8_encode};

/// The most UTF-16 units one text fragment carries.
pub(crate) const FRAGMENT_UNITS: usize = 4096;

/// Borrow the original alphabet; indexes here are local to the retained slice.
#[derive(Clone, Copy, Debug)]
pub(crate) enum Units<'a> {
    // Keep Rust's UTF-8 proof for borrowing output; byte-indexed slices can discard it.
    Text(&'a str),
    Bytes(&'a [u8]),
    Wide(Wide<'a>),
    /// Declared UTF-16/32, converted UTF-16, or a stream holding UTF-16 chunks, as WTF-8;
    /// its transcoder maps back to original positions and decodes raw byte runs as strict UTF-8.
    /// The third field is the logical offset of the first byte, which locates raw runs.
    Wtf8(&'a [u8], &'a Transcoder, usize),
}

/// UTF-16 or UTF-32 bytes a byte-order mark declared, read in place.
///
/// Index `i` is code unit `i` (UTF-16) or scalar `i` (UTF-32), so access stays O(1), nothing is
/// transcoded, and the byte position of index `i` is `size * i`. A UTF-32 scalar past U+FFFF is
/// one index whose decoded value is that scalar; `Decoded::append_to` writes its surrogate pair.
/// A unit the bytes cannot complete (a cut tail), and a UTF-32 value that is no scalar, decode as
/// one `MALFORMED_BYTE` flagged invalid, which recovery reports as `invalid-utf8` at its bytes. Lone
/// UTF-16 surrogates are data, as in native UTF-16 input.
#[derive(Clone, Copy, Debug)]
pub(crate) struct Wide<'a> {
    bytes: &'a [u8],
    size: usize,
    little: bool,
}

impl<'a> Wide<'a> {
    pub(crate) fn new(bytes: &'a [u8], encoding: crate::outcome::AzaJsonEncoding) -> Self {
        use crate::outcome::AzaJsonEncoding as E;
        let (size, little) = match encoding {
            E::Utf16Be => (2, false),
            E::Utf16Le => (2, true),
            E::Utf32Be => (4, false),
            E::Utf32Le => (4, true),
        };
        Self {
            bytes,
            size,
            little,
        }
    }

    fn len(self) -> usize {
        self.bytes.len().div_ceil(self.size)
    }

    /// Byte position of index `at` in input whose first `start` units were released: every unit
    /// before a cut tail is `size` bytes, and the cap places the end after that tail.
    pub(crate) fn byte_position(self, start: usize, at: usize) -> usize {
        (at * self.size).min(start * self.size + self.bytes.len())
    }

    fn offset(self, at: usize) -> usize {
        (at * self.size).min(self.bytes.len())
    }

    fn decoded(self, at: usize) -> Option<decoded::Decoded> {
        let rest = self
            .bytes
            .get(at * self.size..)
            .filter(|rest| !rest.is_empty())?;
        let unit = &rest[..rest.len().min(self.size)];
        let value = match unit.len() == self.size {
            false => None,
            true if self.little => Some(unit.iter().rev().fold(0, |v, &b| v << 8 | u32::from(b))),
            true => Some(unit.iter().fold(0, |v, &b| v << 8 | u32::from(b))),
        }
        .filter(|&v| self.size == 2 || char::from_u32(v).is_some());
        Some(decoded::Decoded {
            value: value.unwrap_or(partial_json_repair_kernels::MALFORMED_BYTE.into()),
            width: 1,
        })
    }

    fn slice(self, range: core::ops::Range<usize>) -> Self {
        Self {
            bytes: &self.bytes[self.offset(range.start)..self.offset(range.end)],
            ..self
        }
    }
}

impl<'a> Units<'a> {
    /// Hold an incomplete UTF-8 sequence or native high surrogate until its continuation is known,
    /// so fragments never split a pair. Tail inspection is bounded independently of input length.
    pub(crate) fn ready_len(self) -> usize {
        let input = self;
        let length = input.len();
        if length == 0 {
            return length;
        }
        // A wide unit the next chunk completes is not a cut unit yet.
        if let Self::Wide(wide) = input
            && wide.bytes.len() % wide.size != 0
        {
            return length - 1;
        }
        let Some(last) = input.byte(length - 1) else {
            return length
                - usize::from(
                    input
                        .get(length - 1)
                        .is_some_and(|unit| (0xd800..0xdc00).contains(&unit)),
                );
        };
        if last.is_ascii() {
            return length;
        }
        // One rule for every byte storage: a tail sequence still short of the width its lead byte
        // announces waits for more input. A strict UTF-8 test would split WTF-8's lone surrogate
        // (`ED A0..BF xx`, damage to UTF-8) and decode its halves as three malformed bytes; for
        // UTF-8 storage, waiting costs nothing, since a truly malformed tail is decided once more
        // input or the end arrives.
        let bytes = input.bytes_from(0).unwrap_or_default();
        let Some(lead) = (length.saturating_sub(4)..length)
            .rev()
            .find(|&at| bytes[at] & 0xc0 != 0x80)
        else {
            return length;
        };
        let width = match bytes[lead] {
            0xc0..=0xdf => 2,
            0xe0..=0xef => 3,
            0xf0..=0xf7 => 4,
            _ => 1,
        };
        if lead + width > length {
            return lead;
        }
        length
    }

    pub(crate) fn slice(self, range: core::ops::Range<usize>) -> Self {
        match self {
            Self::Text(input) => input
                .get(range.clone())
                .map_or_else(|| Self::Bytes(&input.as_bytes()[range]), Self::Text),
            Self::Bytes(input) => Self::Bytes(&input[range]),
            Self::Wide(input) => Self::Wide(input.slice(range)),
            Self::Wtf8(input, map, base) => {
                Self::Wtf8(&input[range.clone()], map, base + range.start)
            }
        }
    }

    pub(crate) fn decode(self, at: usize) -> Option<decoded::Decoded> {
        match self {
            Self::Text(input) => decoded::decode_utf8(input.as_bytes().get(at..)?),
            Self::Bytes(input) => decoded::decode_utf8(input.get(at..)?),
            Self::Wide(input) => input.decoded(at),
            Self::Wtf8(input, map, base) => map.decode(input.get(at..)?, base + at),
        }
    }

    pub(crate) fn text(self) -> Vec<u16> {
        let mut text = Vec::new();
        let mut at = 0;
        while let Some(decoded) = self.decode(at) {
            decoded.append_to(&mut text);
            at += decoded.width;
        }
        text
    }

    pub(crate) fn is_bytes(self) -> bool {
        match self {
            Self::Text(_) | Self::Bytes(_) => true,
            Self::Wide(_) | Self::Wtf8(..) => false,
        }
    }

    /// The contiguous bytes from `at` to the end, for byte-run scans; `None` for code-unit input.
    #[inline]
    pub(crate) fn bytes_from(self, at: usize) -> Option<&'a [u8]> {
        match self {
            Self::Text(input) => input.as_bytes().get(at..),
            Self::Bytes(input) | Self::Wtf8(input, ..) => input.get(at..),
            Self::Wide(_) => None,
        }
    }

    #[inline]
    pub(crate) fn byte(self, at: usize) -> Option<u8> {
        match self {
            Self::Text(input) => input.as_bytes().get(at).copied(),
            Self::Bytes(input) | Self::Wtf8(input, ..) => input.get(at).copied(),
            Self::Wide(_) => None,
        }
    }

    // Inlined: recovery reads every unit through these accessors, and an out-of-line call per
    // byte led a release profile of node-dense input (re-test before removing).
    #[inline]
    pub(crate) fn get(self, at: usize) -> Option<u32> {
        match self {
            Self::Text(input) => input.as_bytes().get(at).copied().map(u32::from),
            Self::Bytes(input) | Self::Wtf8(input, ..) => input.get(at).copied().map(u32::from),
            Self::Wide(input) => input.decoded(at).map(|unit| unit.value),
        }
    }

    #[inline]
    pub(crate) fn len(self) -> usize {
        match self {
            Self::Text(input) => input.len(),
            Self::Bytes(input) => input.len(),
            Self::Wide(input) => input.len(),
            Self::Wtf8(input, ..) => input.len(),
        }
    }
}
