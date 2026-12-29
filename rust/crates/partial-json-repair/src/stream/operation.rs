//! Keep a manual value drain alive across host calls without borrowing its own storage.

use super::operation_input::InputCursor;
use super::values::Capture;
use super::{
    AzaJsonStreamItem, AzaJsonStreamMode, AzaJsonValues, AzaJsonViewed, ValueStream, ViewedStream,
};
use crate::{AzaJsonAsChunk, AzaJsonParser};

/// One transport-owned reader, active chunk and pull cursor.
///
/// Unlike a borrowed Rust drain, a foreign handle survives between calls. Store ownership beside
/// the cursor and lend the chunk only during an advance; no self-reference or source replay is needed.
#[doc(hidden)]
pub struct AzaJsonStreamOperation<M: AzaJsonStreamOperationMode = AzaJsonValues> {
    stream: M::State,
    input: InputCursor,
}

// The existing stream mode fixes storage at compile time; ordinary handles carry no view state.
#[doc(hidden)]
pub trait AzaJsonStreamOperationMode: AzaJsonStreamMode {
    fn stream(state: &Self::State) -> &ValueStream;
    fn stream_mut(state: &mut Self::State) -> &mut ValueStream;
    fn remember(_state: &mut Self::State, _item: &AzaJsonStreamItem<'static>) {}
    fn detach(_state: &mut Self::State) {}
}

impl AzaJsonStreamOperationMode for AzaJsonValues {
    fn stream(state: &ViewedStream) -> &ValueStream {
        state.stream()
    }
    fn stream_mut(state: &mut ViewedStream) -> &mut ValueStream {
        state.stream_mut()
    }
}

impl AzaJsonStreamOperationMode for AzaJsonViewed<AzaJsonValues> {
    fn stream(state: &ViewedStream) -> &ValueStream {
        state.stream()
    }
    fn stream_mut(state: &mut ViewedStream) -> &mut ValueStream {
        state.stream_mut()
    }
    fn remember(state: &mut ViewedStream, item: &AzaJsonStreamItem<'static>) {
        state.remember(item);
    }
    fn detach(state: &mut ViewedStream) {
        state.detach();
    }
}

impl AzaJsonStreamOperation {
    /// Starts a value stream without reading input or allocating a result queue.
    #[must_use]
    pub fn new(parser: AzaJsonParser) -> Self {
        Self {
            stream: ViewedStream::new(ValueStream::new(parser)),
            input: InputCursor::default(),
        }
    }
}

impl AzaJsonStreamOperation<AzaJsonViewed<AzaJsonValues>> {
    /// Starts the same pull stream with the existing explicit snapshot mechanism.
    #[must_use]
    pub fn new_viewed(parser: AzaJsonParser) -> Self {
        Self {
            stream: ViewedStream::new(ValueStream::new(parser)),
            input: InputCursor::default(),
        }
    }

    /// Reads a configured snapshot without consuming another result or running EOF recovery.
    pub fn view(&mut self) -> super::AzaJsonViewResult<'_> {
        self.stream.view()
    }
}

impl<M: AzaJsonStreamOperationMode> AzaJsonStreamOperation<M> {
    pub(super) fn summary_parts(&self) -> (&ValueStream, usize) {
        (M::stream(&self.stream), 0)
    }

    /// Root progress stays separate from the number of values a selected or viewed host receives.
    #[doc(hidden)]
    pub fn boundary_next_value_index(&self) -> usize {
        M::stream(&self.stream).delivered
    }

    /// Attaches input without scanning it. An active or closed stream returns its chunk unchanged.
    ///
    /// The host must settle its previous drain before attaching another chunk; retaining unread
    /// results and applying their budget is the host manual driver's responsibility.
    pub fn feed<C: AzaJsonAsChunk>(&mut self, chunk: C) -> Result<(), C> {
        self.input.feed(M::stream_mut(&mut self.stream), chunk)
    }

    /// Requests EOF only between drains; false leaves an active or closed stream unchanged.
    pub fn end(&mut self) -> bool {
        self.input.end(M::stream(&self.stream))
    }

    /// Whether input processing has ended, independently of the foreign handle's lifetime.
    #[must_use]
    pub fn is_closed(&self) -> bool {
        M::stream(&self.stream).is_closed()
    }

    /// Stops at the saved cursor, preserving available recovery without reading the remaining chunk.
    pub fn stop(&mut self) -> crate::AzaJsonCancelled<'static> {
        M::detach(&mut self.stream);
        self.input.stop(M::stream_mut(&mut self.stream))
    }

    /// Abandons reading and releases the active chunk without running EOF recovery.
    pub fn close(&mut self) {
        M::detach(&mut self.stream);
        self.input.close(M::stream_mut(&mut self.stream));
    }
}

impl<M: AzaJsonStreamOperationMode> Iterator for AzaJsonStreamOperation<M> {
    type Item = AzaJsonStreamItem<'static>;

    fn next(&mut self) -> Option<Self::Item> {
        self.advance(Capture::Value)
    }
}

impl<M: AzaJsonStreamOperationMode> AzaJsonStreamOperation<M> {
    pub(super) fn advance(&mut self, capture: Capture<'_>) -> Option<AzaJsonStreamItem<'static>> {
        let item = self.input.advance(M::stream_mut(&mut self.stream), capture);
        if let Some(item) = &item {
            M::remember(&mut self.stream, item);
        }
        item
    }
}

#[cfg(test)]
mod tests {
    use super::AzaJsonStreamOperation;
    use crate::{AzaJsonChunk, AzaJsonParseFailure, AzaJsonParser, canonical_of};
    use alloc::string::String;
    use alloc::vec::Vec;
    use core::num::NonZeroUsize;

    #[test]
    fn one_pull_does_not_process_a_later_failing_root() {
        let parser = AzaJsonParser {
            max_depth: NonZeroUsize::new(1).expect("positive bound"),
            fail_fast: true,
            ..AzaJsonParser::default()
        };
        let mut stream = AzaJsonStreamOperation::new(parser);
        stream
            .feed(String::from("{\"a\":1} {\"b\":[[1]]} "))
            .expect("idle");
        let first = stream.next().expect("first root").expect("recovered");
        assert_eq!(canonical_of(&first.value), "{\"a\":1}");
        assert!(!stream.is_closed(), "the next root must remain unread");
        assert!(
            matches!(stream.next(), Some(Err(failed)) if matches!(failed.failure, AzaJsonParseFailure::LimitReached { .. }))
        );
        assert!(stream.is_closed());
        assert!(stream.next().is_none());
    }

    #[test]
    fn stop_marks_only_the_interrupted_string() {
        let mut stream = AzaJsonStreamOperation::new(AzaJsonParser {
            cut_suffix: "…".into(),
            ..Default::default()
        });
        stream.feed(String::from(r#"{"a":"x"#)).unwrap();
        assert!(stream.next().is_none());
        let stopped = stream.stop();
        assert_eq!(canonical_of(&stopped.recovered.unwrap()), r#"{"a":"x…"}"#);
    }

    #[test]
    fn view_and_stop_observe_only_the_pulled_prefix() {
        let mut stream = AzaJsonStreamOperation::new_viewed(AzaJsonParser {
            diagnostics: crate::AzaJsonDiagnosticsMode::On,
            ..AzaJsonParser::default()
        });
        stream
            .feed(String::from("{\"a\":1} {\"b\":\"unread\"} "))
            .expect("idle");
        stream.next().expect("first root").expect("recovered");
        assert_eq!(
            canonical_of(&stream.view().expect("view").expect("delivered root").value),
            "{\"a\":1}"
        );
        let stopped = stream.stop();
        assert!(
            stopped.recovered.is_none(),
            "stop cannot read the next root or repeat the delivered one"
        );
        assert!(!stopped.diagnostics.expect("report").scan_complete);
        assert!(stream.next().is_none());
        assert_eq!(
            canonical_of(&stream.view().expect("view").expect("held root").value),
            "{\"a\":1}"
        );
    }

    #[test]
    fn closing_or_stopping_keeps_the_unfinished_requested_view() {
        for close in [false, true] {
            let mut stream = AzaJsonStreamOperation::new_viewed(AzaJsonParser::default());
            stream.feed(String::from("{\"a\":\"prefix")).expect("idle");
            assert!(stream.next().is_none());
            if close {
                stream.close();
            } else {
                stream.stop();
            }
            let view = stream.view().expect("view").expect("available prefix");
            assert_eq!(canonical_of(&view.value), "{\"a\":\"prefix\"}");
            assert!(!view.completion().is_complete());
        }
    }

    #[test]
    fn every_split_preserves_text_bytes_and_utf16_without_replacing_an_active_chunk() {
        let source = "{\"a\":1} {\"b\":\"tail\"}";
        let wide: Vec<_> = source.encode_utf16().collect();
        for input in [
            AzaJsonChunk::Text(source),
            AzaJsonChunk::Bytes(source.as_bytes()),
            AzaJsonChunk::Utf16(&wide),
        ] {
            for split in 0..=source.len() {
                let (left, right) = match input {
                    AzaJsonChunk::Text(text) => (
                        AzaJsonChunk::Text(&text[..split]),
                        AzaJsonChunk::Text(&text[split..]),
                    ),
                    AzaJsonChunk::Bytes(bytes) => (
                        AzaJsonChunk::Bytes(&bytes[..split]),
                        AzaJsonChunk::Bytes(&bytes[split..]),
                    ),
                    AzaJsonChunk::Utf16(units) => (
                        AzaJsonChunk::Utf16(&units[..split]),
                        AzaJsonChunk::Utf16(&units[split..]),
                    ),
                };
                let mut stream = AzaJsonStreamOperation::new(AzaJsonParser::default());
                stream.feed(left).expect("first chunk");
                assert!(
                    stream.feed(right).is_err(),
                    "active input cannot be replaced"
                );
                assert!(!stream.end(), "EOF cannot replace an active drain");
                let mut values: Vec<_> = stream
                    .by_ref()
                    .map(|item| canonical_of(&item.expect("recovered").value))
                    .collect();
                stream.feed(right).expect("second chunk");
                values.extend(
                    stream
                        .by_ref()
                        .map(|item| canonical_of(&item.expect("recovered").value)),
                );
                assert!(stream.end());
                values.extend(
                    stream
                        .by_ref()
                        .map(|item| canonical_of(&item.expect("EOF recovery").value)),
                );
                assert_eq!(values, ["{\"a\":1}", "{\"b\":\"tail\"}"], "split {split}");
                assert!(stream.is_closed());
                assert!(stream.feed(right).is_err());
            }
        }
    }
}
