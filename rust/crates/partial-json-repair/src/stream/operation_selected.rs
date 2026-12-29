//! Keep selected delivery state alive across foreign calls without borrowing its own input.

use super::operation_input::InputCursor;
use super::selected::MatchCursor;
use super::{
    AzaJsonMatches, AzaJsonSelectedStreamItem, AzaJsonStreamMode, AzaJsonStreamParser,
    AzaJsonViewed, SelectedStream, ViewedSelectedStream,
};
use crate::AzaJsonAsChunk;

// Compile-time modes keep snapshot storage out of ordinary selected handles.
#[doc(hidden)]
pub trait AzaJsonSelectedOperationMode: AzaJsonStreamMode {
    fn selected(state: &Self::State) -> &SelectedStream;
    fn selected_mut(state: &mut Self::State) -> &mut SelectedStream;
    fn remember(
        _state: &mut Self::State,
        _item: Option<&AzaJsonSelectedStreamItem<'static>>,
        _completion: &crate::AzaJsonCompletion,
    ) {
    }
    fn detach(_state: &mut Self::State) {}
}

impl AzaJsonSelectedOperationMode for AzaJsonMatches {
    fn selected(state: &SelectedStream) -> &SelectedStream {
        state
    }
    fn selected_mut(state: &mut SelectedStream) -> &mut SelectedStream {
        state
    }
}

impl AzaJsonSelectedOperationMode for AzaJsonViewed<AzaJsonMatches> {
    fn selected(state: &ViewedSelectedStream) -> &SelectedStream {
        state.selected()
    }
    fn selected_mut(state: &mut ViewedSelectedStream) -> &mut SelectedStream {
        state.selected_mut()
    }
    fn remember(
        state: &mut ViewedSelectedStream,
        item: Option<&AzaJsonSelectedStreamItem<'static>>,
        completion: &crate::AzaJsonCompletion,
    ) {
        state.remember(item, completion);
    }
    fn detach(state: &mut ViewedSelectedStream) {
        state.detach();
    }
}

impl AzaJsonSelectedStreamOperation<AzaJsonViewed<AzaJsonMatches>> {
    /// Keeps the configured view on the same selected reader and input owner.
    #[must_use]
    pub fn new_viewed(stream: AzaJsonStreamParser<AzaJsonViewed<AzaJsonMatches>>) -> Self {
        Self {
            stream: stream.0,
            input: InputCursor::default(),
            cursor: MatchCursor::default(),
        }
    }

    /// Borrows the current selected reading without advancing input.
    pub fn view(&mut self) -> super::views::AzaJsonSelectedViewResult<'_> {
        self.stream.view()
    }
}

/// A transport-owned selected drain reusing the ordinary reader and match cursor.
#[doc(hidden)]
pub struct AzaJsonSelectedStreamOperation<M: AzaJsonSelectedOperationMode = AzaJsonMatches> {
    stream: M::State,
    input: InputCursor,
    cursor: MatchCursor,
}

impl AzaJsonSelectedStreamOperation {
    /// Retains configured selectors and occurrence policy without recompiling either.
    #[must_use]
    pub fn new(stream: AzaJsonStreamParser<AzaJsonMatches>) -> Self {
        Self {
            stream: stream.0,
            input: InputCursor::default(),
            cursor: MatchCursor::default(),
        }
    }
}

impl<M: AzaJsonSelectedOperationMode> AzaJsonSelectedStreamOperation<M> {
    pub(super) fn summary_parts(&self) -> (&super::ValueStream, usize) {
        let selected = M::selected(&self.stream);
        (&selected.stream, selected.selectors)
    }

    /// Root progress cannot be inferred from eager member deliveries or unmatched selectors.
    #[doc(hidden)]
    pub fn boundary_next_value_index(&self) -> usize {
        M::selected(&self.stream).stream.delivered
    }

    /// Attaches input only after the preceding match drain is exhausted.
    pub fn feed<C: AzaJsonAsChunk>(&mut self, chunk: C) -> Result<(), C> {
        // A finished root cursor can still hold selected matches waiting for demand.
        if self.cursor.has_pending() {
            return Err(chunk);
        }
        let selected = M::selected_mut(&mut self.stream);
        self.input.feed(&mut selected.stream, chunk)
    }

    /// Requests EOF without replacing undelivered matches or active input.
    pub fn end(&mut self) -> bool {
        !self.cursor.has_pending() && self.input.end(&M::selected(&self.stream).stream)
    }

    /// Whether processing stopped, independently of remaining output and handle release.
    #[must_use]
    pub fn is_closed(&self) -> bool {
        M::selected(&self.stream).stream.is_closed()
    }

    /// Discards pending deliveries and reading without reading ahead or repairing EOF.
    pub fn close(&mut self) {
        M::detach(&mut self.stream);
        self.cursor = MatchCursor::default();
        self.input
            .close(&mut M::selected_mut(&mut self.stream).stream);
    }

    /// Keeps undelivered matches from the completed root separate from the next unread root.
    pub fn stop(&mut self) -> crate::AzaJsonCancelled<'static> {
        M::detach(&mut self.stream);
        let mut stopped = self
            .input
            .stop(&mut M::selected_mut(&mut self.stream).stream);
        self.cursor.preserve_pending(&mut stopped);
        self.cursor = MatchCursor::default();
        stopped
    }
}

impl<M: AzaJsonSelectedOperationMode> Iterator for AzaJsonSelectedStreamOperation<M> {
    type Item = AzaJsonSelectedStreamItem<'static>;

    fn next(&mut self) -> Option<Self::Item> {
        let selected = M::selected_mut(&mut self.stream);
        let item = self.cursor.next(selected.occurrences, |capture| {
            self.input.advance(&mut selected.stream, capture)
        });
        M::remember(
            &mut self.stream,
            item.as_ref(),
            self.cursor.delivered_completion(),
        );
        item
    }
}

#[cfg(test)]
mod tests {
    use super::AzaJsonSelectedStreamOperation;
    use crate::{AzaJsonParser, AzaJsonPathSegment};
    use alloc::{format, vec};
    use core::num::NonZeroUsize;

    #[test]
    fn ignored_strings_do_not_spend_selected_retention_or_hide_later_matches() {
        let parser = AzaJsonParser {
            max_retained: NonZeroUsize::new(16).expect("positive"),
            max_buffer: NonZeroUsize::new(128).expect("positive"),
            ..AzaJsonParser::default()
        }
        .select(vec![
            vec![AzaJsonPathSegment::Key("a".into())],
            vec![AzaJsonPathSegment::Key("c".into())],
        ])
        .expect("selectors");
        for spelling in ["x", "\\n", "\\u0061", "\\q"] {
            let source = format!("{{\"a\":1,\"b\":\"{}", spelling.repeat(512));
            for width in [7, source.len()] {
                let mut stream =
                    AzaJsonSelectedStreamOperation::new_viewed(parser.stream_parser().viewed());
                for chunk in source.as_bytes().chunks(width) {
                    stream.feed(chunk).expect("idle");
                    assert_eq!(stream.by_ref().count(), 0);
                }
                let view = stream
                    .view()
                    .expect("view succeeds")
                    .expect("selected prefix");
                assert_eq!(view.value.len(), 1);
                assert_eq!(crate::value::canonical_of(&view.value[0].value), "1");
                stream.feed(b"\",\"c\":2}".as_slice()).expect("idle");
                let mut values: alloc::vec::Vec<_> = stream.by_ref().collect();
                assert!(stream.end());
                values.extend(stream.by_ref());
                assert_eq!(values.len(), 2);
                assert!(values.iter().all(Result::is_ok));
            }
        }
    }
}
