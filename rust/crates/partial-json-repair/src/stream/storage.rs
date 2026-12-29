//! Keep homogeneous input in native storage; anything else becomes WTF-8 with a position map.

use crate::outcome::AzaJsonEncoding;
use crate::parse::AzaJsonChunk;
use crate::units::{Transcoder, Units};
use alloc::string::String;
use alloc::vec::Vec;
use partial_json_repair_kernels::Seen;

/// `Text` while only text came, `Bytes` from the first chunk of bytes, `Wtf8` once encodings mix.
/// Bytes are kept as they came: the reader checks all that is new at once when it reads
/// (`StreamValues::read`), which costs less than a check of each token.
#[derive(Clone)]
pub(super) enum Storage {
    Text(String),
    Bytes(Vec<u8>),
    /// Bytes a UTF-16 or UTF-32 mark declared, or any stream holding UTF-16 chunks, as WTF-8
    /// (the one alphabet recovery reads); the transcoder maps buffer offsets back to the
    /// original positions reports use.
    Wtf8(Vec<u8>, Transcoder),
}

impl Default for Storage {
    fn default() -> Self {
        Self::Text(String::new())
    }
}

impl Storage {
    #[cfg(feature = "report")]
    pub(super) fn retained_bytes(&self) -> usize {
        match self {
            Self::Text(text) => text.len(),
            Self::Bytes(input) | Self::Wtf8(input, _) => input.len(),
        }
    }

    /// Whether received input is held outside the readable units (half a unit, a high surrogate
    /// awaiting its pair): an empty buffer is then not "nothing received".
    pub(super) fn holding(&self) -> bool {
        match self {
            Self::Text(_) | Self::Bytes(_) => false,
            Self::Wtf8(_, transcoder) => transcoder.holding(),
        }
    }

    /// Drops `Text` to `Bytes`, for input text storage cannot take.
    fn drop_to_bytes(&mut self) {
        if let Self::Text(text) = self {
            *self = Self::Bytes(core::mem::take(text).into_bytes());
        }
    }

    pub(super) fn bytes(&self) -> &[u8] {
        match self {
            Self::Text(text) => text.as_bytes(),
            Self::Bytes(input) | Self::Wtf8(input, _) => input,
        }
    }

    pub(super) fn units(&self) -> Units<'_> {
        match self {
            Self::Text(text) => Units::Text(text),
            Self::Bytes(input) => Units::Bytes(input),
            Self::Wtf8(input, transcoder) => Units::Wtf8(input, transcoder, transcoder.start()),
        }
    }

    /// Read the bytes retained so far, the declaring mark included, as `encoding`.
    pub(super) fn widen(&mut self, encoding: AzaJsonEncoding) {
        self.drop_to_bytes();
        if let Self::Bytes(bytes) = self {
            let mut transcoder = Transcoder::new(encoding);
            let mut output = Vec::with_capacity(bytes.len());
            transcoder.push(&mut output, AzaJsonChunk::Bytes(bytes));
            *self = Self::Wtf8(output, transcoder);
        }
    }

    /// End of input: flush a unit the transcoder still held for its continuation.
    pub(super) fn finish(&mut self) {
        if let Self::Wtf8(output, transcoder) = self {
            transcoder.finish(output);
        }
    }

    /// Whether `push_text` applies. Other storage takes the general `append`.
    pub(super) fn takes_text(&self) -> bool {
        matches!(self, Self::Text(_))
    }

    /// Appends valid text where `takes_text` holds.
    pub(super) fn push_text(&mut self, chunk: &str) {
        if let Self::Text(text) = self {
            text.push_str(chunk);
        }
    }

    #[inline]
    pub(super) fn takes_as_it_came(&self, chunk: AzaJsonChunk<'_>) -> bool {
        matches!(
            (self, chunk),
            (Self::Bytes(_), AzaJsonChunk::Bytes(_)) | (Self::Text(_), AzaJsonChunk::Text(_))
        )
    }

    /// Appends `chunk`, which [`Self::takes_as_it_came`] took.
    #[inline]
    pub(super) fn keep(&mut self, chunk: AzaJsonChunk<'_>) {
        match (self, chunk) {
            (Self::Bytes(held), AzaJsonChunk::Bytes(chunk)) => held.extend_from_slice(chunk),
            (Self::Text(held), AzaJsonChunk::Text(chunk)) => held.push_str(chunk),
            _ => {}
        }
    }

    /// Appends `text`, whose chunks [`Self::takes_as_it_came`] took.
    pub(super) fn settle(&mut self, text: &[u8]) {
        match self {
            Self::Text(held) => {
                held.push_str(partial_json_repair_kernels::utf8_text(text).unwrap_or_default())
            }
            Self::Bytes(held) | Self::Wtf8(held, _) => held.extend_from_slice(text),
        }
    }

    /// Appends `chunk` when it comes as all the text before it did, and says what stands in it. `None`:
    /// nothing was appended.
    #[inline(always)]
    pub(super) fn push_open(&mut self, chunk: AzaJsonChunk<'_>) -> Option<Seen> {
        use partial_json_repair_kernels::{push_seen, push_seen_text};
        match (self, chunk) {
            (Self::Bytes(bytes), AzaJsonChunk::Bytes(chunk)) => Some(push_seen(bytes, chunk)),
            (Self::Text(text), AzaJsonChunk::Text(chunk)) => Some(push_seen_text(text, chunk)),
            _ => None,
        }
    }

    /// `start`: logical offset of the first retained unit, where a stream that starts mixing
    /// switches to WTF-8 (positions so far count one per unit).
    pub(super) fn append(&mut self, input: AzaJsonChunk<'_>, start: usize) {
        if input.is_empty() {
            return;
        }
        if let Self::Text(text) = self {
            if let AzaJsonChunk::Text(chunk) = input {
                return text.push_str(chunk);
            }
            self.drop_to_bytes();
        }
        match (&mut *self, input) {
            (Self::Text(..), _) => {
                unreachable!("text storage took the input or dropped to bytes")
            }
            (Self::Wtf8(buffer, transcoder), input) => transcoder.push(buffer, input),
            (Self::Bytes(buffer), AzaJsonChunk::Text(text)) => {
                buffer.extend_from_slice(text.as_bytes())
            }
            (Self::Bytes(buffer), AzaJsonChunk::Bytes(bytes)) => buffer.extend_from_slice(bytes),
            (storage, input) if storage.units().len() == 0 => {
                *storage = match input {
                    AzaJsonChunk::Text(text) => Self::Bytes(text.as_bytes().to_vec()),
                    AzaJsonChunk::Bytes(bytes) => Self::Bytes(bytes.to_vec()),
                    AzaJsonChunk::Utf16(units) => {
                        let mut transcoder = Transcoder::mixed(start, false);
                        let mut buffer = Vec::with_capacity(units.len());
                        transcoder.push(&mut buffer, AzaJsonChunk::Utf16(units));
                        Self::Wtf8(buffer, transcoder)
                    }
                };
            }
            (_, input) => {
                let (mut buffer, mut transcoder) = match core::mem::take(self) {
                    // Retained bytes stay where they are, as the first raw run.
                    Self::Bytes(bytes) => {
                        let mut transcoder = Transcoder::mixed(start, true);
                        transcoder.adopt(&bytes);
                        (bytes, transcoder)
                    }
                    Self::Text(..) | Self::Wtf8(..) => {
                        unreachable!("text dropped to bytes and WTF-8 took every input above")
                    }
                };
                transcoder.push(&mut buffer, input);
                *self = Self::Wtf8(buffer, transcoder);
            }
        }
    }

    /// `live`: positions live state can still report, which declared streams resolve before
    /// their bytes go (see `Transcoder::release`).
    pub(super) fn release(&mut self, count: usize, live: impl Iterator<Item = usize>) {
        if let Self::Text(text) = self
            && !text.is_char_boundary(count.min(text.len()))
        {
            // Releases follow token boundaries; one inside a character would split it, so that
            // input is kept as bytes instead.
            self.drop_to_bytes();
        }
        match self {
            Self::Text(text) => {
                text.drain(..count.min(text.len()));
            }
            Self::Bytes(input) => {
                input.drain(..count);
            }
            Self::Wtf8(input, transcoder) => {
                let count = count.min(input.len());
                transcoder.release(input, count, live);
                input.drain(..count);
            }
        }
    }
}
