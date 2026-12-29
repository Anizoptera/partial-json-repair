//! Reuse opaque stream ownership for whole-input host polling, not stream parsing semantics.
//!
//! Read 4 returns an ordinary encoded outcome followed by one terminal byte; an empty collection
//! means a checkpoint or exhaustion. Appending control state avoids copying the encoded payload.

use alloc::vec::Vec;
use core::task::Poll;
use partial_json_repair::boundary::{BoundaryKind, InputSlice};

use crate::cooperative::CooperativeOperation;
use crate::pull::{Chunk, PullInput};
use crate::{ConfiguredParser, ConfiguredStream, invalid, many};

/// Configuration waits without input; the future owns source and reading state after attachment.
pub struct CooperativeStream {
    parser: Option<ConfiguredParser>,
    kind: BoundaryKind,
    operation: Option<CooperativeOperation>,
    closed: bool,
}

pub(super) fn create(parser: &ConfiguredParser, mode: u8) -> Result<ConfiguredStream, Vec<u8>> {
    let kind = match mode {
        64 => BoundaryKind::Parse,
        65 => BoundaryKind::ParseMany,
        66 => BoundaryKind::Repair,
        67 => BoundaryKind::Span,
        _ => return Err(invalid(7)),
    };
    Ok(ConfiguredStream::Cooperative(CooperativeStream {
        parser: Some(parser.clone()),
        kind,
        operation: None,
        closed: false,
    }))
}

impl PullInput for CooperativeStream {
    fn attach(&mut self, input: InputSlice<Chunk>) -> bool {
        if self.closed {
            return false;
        }
        let Some(parser) = self.parser.take() else {
            return false;
        };
        self.operation = Some(CooperativeOperation::new(
            parser,
            input.into_chunk().into_whole(),
            self.kind,
        ));
        true
    }
    fn finish(&mut self) -> bool {
        // The single attachment is the whole source, including EOF.
        false
    }
}

impl CooperativeStream {
    pub(super) fn advance(&mut self) -> Vec<u8> {
        let mut output = match self.operation.as_mut() {
            Some(operation) => {
                let progress = operation.advance();
                self.closed = operation.is_closed();
                match progress {
                    Poll::Ready(Some(output)) => output,
                    Poll::Pending | Poll::Ready(None) => many(core::iter::empty()),
                }
            }
            None if self.closed => many(core::iter::empty()),
            None => invalid(7),
        };
        output.push(u8::from(self.closed));
        output
    }

    pub(super) fn stop(&mut self) -> Vec<u8> {
        self.closed = true;
        self.parser = None;
        self.operation
            .as_mut()
            .and_then(CooperativeOperation::stop)
            .unwrap_or_else(super::cooperative::empty_stop)
    }

    pub(super) fn close(&mut self) {
        self.closed = true;
        self.parser = None;
        self.operation = None;
    }

    pub(super) fn is_closed(&self) -> bool {
        self.closed
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::{MANY, VERSION};
    use partial_json_repair::AzaJsonParser;

    #[test]
    fn foreign_whole_calls_pause_in_place_and_preserve_each_projection() {
        let parser = ConfiguredParser::Whole(AzaJsonParser::default());
        let source = alloc::format!(
            "{{\"ready\":1,\"body\":\"{}\"}} {{\"later\":2}}",
            "x".repeat(20_000)
        );
        for verb in 0..=3 {
            let mut request = alloc::vec![VERSION, verb, 0];
            request.extend_from_slice(source.as_bytes());
            let expected = parser.execute(&request);
            let mut stream = parser.stream(64 | verb).expect("cooperative whole mode");
            let mut feed = alloc::vec![VERSION, 1, 0];
            feed.extend_from_slice(source.as_bytes());
            let acknowledged = stream.feed(&feed);
            assert_eq!(
                acknowledged[1], MANY,
                "attachment cannot finish or parse input"
            );
            assert!(stream.end()[1] != MANY, "whole input already includes EOF");
            let mut checkpoints = 0;
            let mut items = Vec::new();
            loop {
                let mut frame = stream.read(4);
                let terminal = frame.pop().expect("terminal flag");
                if frame == many(core::iter::empty()) {
                    if terminal == 1 {
                        break;
                    }
                    checkpoints += 1;
                } else {
                    items.push(frame);
                    if terminal == 1 {
                        break;
                    }
                }
            }
            assert!(
                checkpoints > 0,
                "the owner must expose intra-root checkpoints"
            );
            if verb != crate::PARSE_MANY {
                assert_eq!(items, alloc::vec![expected]);
            } else {
                assert_eq!(items.len(), 2, "one frame per root, never a running total");
            }
            stream.close();
            assert_eq!(stream.read(4).last(), Some(&1));
        }
    }
}
