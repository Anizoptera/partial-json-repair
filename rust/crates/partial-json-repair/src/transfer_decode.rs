//! Receive complete atomic frames while ownership and borrows enforce demand and view lifetimes.

use alloc::vec::Vec;
use core::marker::PhantomData;

use crate::transfer_apply::{apply, array, field, natural};
use crate::transfer_graph::{Graph, Name};
use crate::transfer_protocol::HEADER;
use crate::transfer_view::{AzaJsonTransferSnapshot, AzaJsonTransferValue};
use crate::{AzaJson, AzaJsonParser};

static FRAME_PARSER: AzaJsonParser = AzaJsonParser::strict();

/// A receipt failure, separate from the backend parser's outcome or source completion.
#[derive(Debug)]
pub enum AzaJsonTransferFailure<SourceError> {
    /// The wire stream is invalid, unsupported, interrupted or out of order.
    Invalid {
        /// What failed and which wire requirement must be met.
        reason: &'static str,
    },
    /// The owned source failed; its original cause remains available.
    Source {
        /// The source's unmodified error.
        cause: SourceError,
    },
}

/// A failure retains the last applied reading without publishing a partially applied frame.
#[derive(Debug)]
pub struct AzaJsonTransferFailed<'a, SourceError> {
    /// Why receipt stopped.
    pub failure: AzaJsonTransferFailure<SourceError>,
    /// The preceding complete wire update, independent of source JSON completion.
    pub last_update: Option<AzaJsonTransferValue<'a>>,
}

/// A single owned source and applied graph. `read` lends a value until its next mutable borrow.
pub struct AzaJsonDecodedUpdates<Source, Chunk, SourceError>
where
    Source: Iterator<Item = Result<Chunk, SourceError>>,
    Chunk: AsRef<[u8]>,
{
    source: Option<Source>,
    chunk: Option<Chunk>,
    offset: usize,
    pending: Vec<u8>,
    graph: Graph,
    path: Vec<Name>,
    count: usize,
    started: bool,
    ended: bool,
    error: PhantomData<fn() -> SourceError>,
}

/// Receive byte or UTF-8 text chunks without reading ahead of consumer demand.
///
/// Match failed results and inspect their available last update before retrying. Dropping the
/// receiver drops its producer, pending bytes and graph; reading a terminal frame releases input.
pub fn decode_updates<Source, Chunk, SourceError>(
    source: Source,
) -> AzaJsonDecodedUpdates<Source::IntoIter, Chunk, SourceError>
where
    Source: IntoIterator<Item = Result<Chunk, SourceError>>,
    Chunk: AsRef<[u8]>,
{
    AzaJsonDecodedUpdates {
        source: Some(source.into_iter()),
        chunk: None,
        offset: 0,
        pending: Vec::new(),
        graph: Graph::default(),
        path: Vec::new(),
        count: 0,
        started: false,
        ended: false,
        error: PhantomData,
    }
}

impl<Source, Chunk, SourceError> AzaJsonDecodedUpdates<Source, Chunk, SourceError>
where
    Source: Iterator<Item = Result<Chunk, SourceError>>,
    Chunk: AsRef<[u8]>,
{
    /// Read one applied value, or one terminal failure; no incomplete frame becomes a value.
    pub fn read(
        &mut self,
    ) -> Option<Result<AzaJsonTransferValue<'_>, AzaJsonTransferFailed<'_, SourceError>>> {
        if self.ended {
            return None;
        }
        loop {
            let result = self.frame_bytes().and_then(|frame| {
                let Some(frame) = frame else {
                    return Err(AzaJsonTransferFailure::Invalid {
                        reason: "The transfer ended before its terminal frame.",
                    });
                };
                self.apply_frame(&frame)
                    .map_err(|reason| AzaJsonTransferFailure::Invalid {
                        // Preserve the encoding-specific diagnosis on failure without a separate
                        // whole-frame UTF-8 pass before recovery decodes every valid frame.
                        reason: if partial_json_repair_kernels::utf8_checked(&frame).is_err() {
                            "The transfer frame contains invalid UTF-8."
                        } else {
                            reason
                        },
                    })
            });
            match result {
                Ok(Frame::Header) => {}
                Ok(Frame::End) => {
                    self.stop();
                    return None;
                }
                Ok(Frame::Update) => return Some(Ok(self.value()?)),
                Err(failure) => {
                    self.stop();
                    return Some(Err(AzaJsonTransferFailed {
                        failure,
                        last_update: self.value(),
                    }));
                }
            }
        }
    }

    /// Borrow the last applied value without consuming input.
    #[must_use]
    pub fn value(&self) -> Option<AzaJsonTransferValue<'_>> {
        self.graph.root.map(|id| AzaJsonTransferValue {
            graph: &self.graph,
            id,
        })
    }

    /// Detach the current reading only when it must survive further reads.
    #[must_use]
    pub fn snapshot(&self) -> Option<AzaJsonTransferSnapshot> {
        self.graph
            .root
            .map(|_| AzaJsonTransferSnapshot(self.graph.clone()))
    }

    fn stop(&mut self) {
        self.ended = true;
        self.source = None;
        self.chunk = None;
        self.pending = Vec::new();
        self.path.clear();
    }

    fn frame_bytes(&mut self) -> Result<Option<Vec<u8>>, AzaJsonTransferFailure<SourceError>> {
        loop {
            if self.chunk.is_none() {
                match self.source.as_mut().and_then(Iterator::next) {
                    Some(Ok(chunk)) => {
                        self.chunk = Some(chunk);
                        self.offset = 0;
                    }
                    Some(Err(cause)) => return Err(AzaJsonTransferFailure::Source { cause }),
                    None => return Ok(None),
                }
            }
            let Some(chunk) = &self.chunk else {
                continue;
            };
            let bytes = chunk.as_ref();
            let Some(rest) = bytes.get(self.offset..) else {
                return Err(AzaJsonTransferFailure::Invalid {
                    reason: "The source chunk changed its visible extent.",
                });
            };
            let end = partial_json_repair_kernels::find(rest, b"\n");
            if end < rest.len() {
                self.pending.extend_from_slice(&rest[..end]);
                self.offset += end + 1;
                if self.offset == bytes.len() {
                    self.chunk = None;
                }
                return Ok(Some(core::mem::take(&mut self.pending)));
            }
            self.pending.extend_from_slice(rest);
            self.chunk = None;
        }
    }

    fn apply_frame(&mut self, bytes: &[u8]) -> Result<Frame, &'static str> {
        // Recovery would find a value in a cut or damaged line too, and that is no frame.
        let result = partial_json_repair_kernels::utf8_text(bytes)
            .and_then(|text| FRAME_PARSER.yy_whole(text.as_bytes(), true, &mut None))
            .ok_or("The transfer frame must be complete JSON and nothing else.")?;
        let frame = array(result.value.root())?;
        if !self.started {
            if frame.len() != 1
                || !matches!(field(frame, 0)?, AzaJson::String(version) if version.text().is_some_and(|text| text == HEADER))
            {
                return Err("The stream must begin with the supported transfer header.");
            }
            self.started = true;
            return Ok(Frame::Header);
        }
        if natural(frame.get(0).ok_or("The transfer frame has no sequence.")?)? != self.count {
            return Err("A transfer frame is missing, repeated or out of order.");
        }
        match frame.len() {
            1 => Ok(Frame::End),
            2 => {
                apply(&mut self.graph, field(frame, 1)?, &mut self.path)?;
                self.count += 1;
                Ok(Frame::Update)
            }
            _ => Err("The transfer frame has invalid arity."),
        }
    }
}

enum Frame {
    Header,
    Update,
    End,
}

#[cfg(test)]
mod tests {
    use super::decode_updates;
    use alloc::{format, string::String};

    #[cfg(feature = "transfer-encode")]
    #[test]
    fn invalid_utf8_never_becomes_repaired_wire_content() {
        // Mutate actual encoder output; the independent UTF-8 validator identifies corruptions
        // even when a decoder could replace them with plausible string content.
        let wire: alloc::vec::Vec<u8> =
            crate::encode_updates([crate::AzaJson::String("kept☃".into()).into()])
                .flatten()
                .collect();
        let mut valid = decode_updates([Ok::<_, ()>(wire.as_slice())]);
        assert!(valid.read().is_some_and(|item| item.is_ok()));
        assert!(valid.read().is_none());
        for at in 0..wire.len() {
            for byte in 128..=255 {
                let mut damaged = wire.clone();
                damaged[at] = byte;
                if partial_json_repair_kernels::utf8_text(&damaged).is_some() {
                    continue;
                }
                let mut receiver = decode_updates([Ok::<_, ()>(damaged.as_slice())]);
                let mut refused = false;
                while let Some(item) = receiver.read() {
                    if item.is_err() {
                        refused = true;
                        break;
                    }
                }
                assert!(refused, "invalid UTF-8 byte {byte} at {at}");
            }
        }
    }

    #[test]
    fn damaged_headers_are_not_repaired_into_valid_streams() {
        // Each repair would produce the supported header. A valid terminal frame distinguishes
        // strict rejection from accepting the repair and then failing only because EOF arrived.
        for header in [
            "['partial-json-repair/2']\n",
            "[\"partial-json-repair/2\",]\n",
            "[/*comment*/\"partial-json-repair/2\"]\n",
            "[\"partial-json-repair/2\"\n",
        ] {
            let wire = format!("{header}[0]\n");
            let mut receiver = decode_updates([Ok::<_, ()>(wire.as_bytes())]);
            assert!(
                receiver.read().is_some_and(|item| item.is_err()),
                "{header}"
            );
        }
        for header in [
            " [\"partial-json-repair/2\"] \n",
            "[\"partial-json-repair/\\u0032\"]\n",
        ] {
            let wire = format!("{header}[0]\n");
            let mut receiver = decode_updates([Ok::<_, ()>(wire.as_bytes())]);
            assert!(receiver.read().is_none(), "valid JSON header: {header}");
        }
    }

    #[test]
    fn replaced_cycles_and_unused_payload_slots_do_not_accumulate() {
        // Repeated graph replacement must reclaim both formerly reachable cycles and unused
        // cyclic payload slots; value equality alone cannot detect either ownership defect.
        let mut wire = String::from("[\"partial-json-repair/2\"]\n");
        for sequence in 0..64 {
            wire.push_str(&format!(
                "[{sequence},[[0,[0],[[\"object\",false,[[\"self\",0],[\"text\",1]]],[\"string\",\"kept\"],[\"object\",false,[[\"unused\",2]]]]]]]\n"
            ));
        }
        wire.push_str("[64]\n");
        let mut receiver = decode_updates([Ok::<_, ()>(wire.as_bytes())]);
        for _ in 0..64 {
            let value = receiver.read().expect("update").expect("valid wire");
            assert_eq!(value.get("self"), Some(value));
            assert_eq!(receiver.graph.nodes.len(), 2);
        }
        assert!(receiver.read().is_none());
        assert_eq!(receiver.graph.nodes.len(), 2);
        assert!(receiver.source.is_none());
    }
}
