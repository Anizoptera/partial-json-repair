//! Decide declared byte encodings once, allowing a leading mark to span source chunks.

use crate::outcome::AzaJsonEncoding;
use crate::parse::AzaJsonChunk;

#[derive(Clone, Default)]
pub(super) enum Declaration {
    #[default]
    Start,
    Prefix {
        bytes: [u8; 4],
        length: usize,
    },
    Finished(Option<AzaJsonEncoding>),
}

impl Declaration {
    pub(super) fn append(&mut self, input: AzaJsonChunk<'_>) {
        if input.is_empty() {
            return;
        }
        if matches!(self, Self::Start) {
            *self = if matches!(input, AzaJsonChunk::Bytes(_)) {
                Self::Prefix {
                    bytes: [0; 4],
                    length: 0,
                }
            } else {
                Self::Finished(None)
            };
        }
        if let Self::Prefix { bytes, length } = self {
            if let AzaJsonChunk::Bytes(chunk) = input {
                let take = chunk.len().min(bytes.len() - *length);
                bytes[*length..*length + take].copy_from_slice(&chunk[..take]);
                *length += take;
                if AzaJsonEncoding::declaration_pending(&bytes[..*length]) {
                    return;
                }
            }
            *self = Self::Finished(AzaJsonEncoding::declared_by(&bytes[..*length]));
        }
    }

    /// The end of input decides a mark a longer one could still have extended (`FF FE` alone is
    /// UTF-16LE once no `00 00` can follow).
    pub(super) fn settle(&mut self) {
        if let Self::Prefix { bytes, length } = self {
            *self = Self::Finished(AzaJsonEncoding::declared_by(&bytes[..*length]));
        }
    }

    /// The UTF-16 or UTF-32 encoding the stream's bytes declared, once decided.
    pub(super) fn declared(&self) -> Option<AzaJsonEncoding> {
        match self {
            Self::Finished(encoding) => *encoding,
            Self::Start | Self::Prefix { .. } => None,
        }
    }

    /// Decided as UTF-8 (no mark, or text input): appends change nothing here.
    pub(super) const fn is_utf8(&self) -> bool {
        matches!(self, Self::Finished(None))
    }

    /// `false` means recovery must wait: the units depend on a mark still undecided.
    pub(super) const fn ready(&self) -> bool {
        !matches!(self, Self::Prefix { .. })
    }
}
