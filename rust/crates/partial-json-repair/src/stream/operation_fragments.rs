//! Retain the ordinary fragment cursor and its active input across foreign calls.

use super::fragments::FragmentCursor;
use super::operation_input::InputCursor;
use super::{
    AzaJsonFragmentStreamItem, AzaJsonFragments, AzaJsonSourceFragmentStreamItem,
    AzaJsonSourceFragments, AzaJsonStreamMode, AzaJsonStreamParser, FragmentStream,
};
use crate::AzaJsonAsChunk;
use core::marker::PhantomData;

// Both forms use the same scalar reader; only the host-visible event shape differs.
#[doc(hidden)]
pub trait AzaJsonFragmentOperationMode: AzaJsonStreamMode<State = FragmentStream> {
    type Item;
    fn project(item: AzaJsonFragmentStreamItem<'static>) -> Self::Item;
}

impl AzaJsonFragmentOperationMode for AzaJsonFragments {
    type Item = AzaJsonFragmentStreamItem<'static>;
    fn project(item: AzaJsonFragmentStreamItem<'static>) -> Self::Item {
        item
    }
}

impl AzaJsonFragmentOperationMode for AzaJsonSourceFragments {
    type Item = AzaJsonSourceFragmentStreamItem<'static>;
    fn project(item: AzaJsonFragmentStreamItem<'static>) -> Self::Item {
        super::sourced(item)
    }
}

/// Owns one selected scalar drain without buffering later roots or replaying source.
#[doc(hidden)]
pub struct AzaJsonFragmentStreamOperation<M: AzaJsonFragmentOperationMode = AzaJsonFragments> {
    stream: FragmentStream,
    input: InputCursor,
    cursor: FragmentCursor,
    mode: PhantomData<M>,
}

impl<M: AzaJsonFragmentOperationMode> AzaJsonFragmentStreamOperation<M> {
    pub(super) fn summary_parts(&self) -> (&super::ValueStream, usize) {
        (&self.stream.stream, self.stream.selectors)
    }

    /// Retains the compiled fragment selection and all parser settings without reading input.
    #[must_use]
    pub fn new(stream: AzaJsonStreamParser<M>) -> Self {
        Self {
            stream: stream.0,
            input: InputCursor::default(),
            cursor: FragmentCursor::default(),
            mode: PhantomData,
        }
    }

    /// Attaches one input owner only after the preceding drain is exhausted.
    pub fn feed<C: AzaJsonAsChunk>(&mut self, chunk: C) -> Result<(), C> {
        if self.cursor.has_pending() {
            return Err(chunk);
        }
        #[cfg(feature = "select")]
        {
            let piece = self.input.feed_fragments(&mut self.stream.stream, chunk)?;
            self.cursor = FragmentCursor::holding(piece);
        }
        #[cfg(not(feature = "select"))]
        {
            self.input.feed(&mut self.stream.stream, chunk)?;
            self.cursor = FragmentCursor::default();
        }
        Ok(())
    }

    /// Requests EOF without replacing pending events or active input.
    pub fn end(&mut self) -> bool {
        if self.cursor.has_pending() || !self.input.end(&self.stream.stream) {
            return false;
        }
        self.cursor = FragmentCursor::default();
        true
    }

    /// Whether processing stopped and every buffered event has been delivered.
    #[must_use]
    pub fn is_closed(&self) -> bool {
        // A terminal scan can produce fragments before its failure; those still belong to the drain.
        self.stream.stream.is_closed() && !self.cursor.has_pending()
    }

    /// Releases active input and undelivered events without finalizing syntax.
    pub fn close(&mut self) {
        self.cursor = FragmentCursor::default();
        self.input.close(&mut self.stream.stream);
    }

    /// Stops at the saved scalar cursor; already delivered content cannot be replayed.
    pub fn stop(&mut self) -> crate::AzaJsonCancelled<'static> {
        let stopped = self.input.stop(&mut self.stream.stream);
        self.cursor = FragmentCursor::default();
        stopped
    }
}

impl<M: AzaJsonFragmentOperationMode> Iterator for AzaJsonFragmentStreamOperation<M> {
    type Item = M::Item;
    fn next(&mut self) -> Option<Self::Item> {
        self.cursor
            .next(|capture| self.input.advance(&mut self.stream.stream, capture))
            .map(M::project)
    }
}

#[cfg(test)]
mod tests {
    use super::AzaJsonFragmentStreamOperation;
    use crate::{AzaJsonParser, AzaJsonPathSegment};
    use alloc::{vec, vec::Vec};
    use core::num::NonZeroUsize;

    #[test]
    fn owned_fragments_preserve_borrowed_delivery_and_failures_at_every_byte_split() {
        let source = "{\"msg\":\"a\\n😀longer text\"}".as_bytes();
        for fail_fast in [false, true] {
            let parser = AzaJsonParser {
                max_scalar: NonZeroUsize::new(12).expect("positive"),
                fail_fast,
                ..AzaJsonParser::default()
            }
            .select(vec![vec![AzaJsonPathSegment::Key("msg".into())]])
            .expect("selector")
            .fragments()
            .expect("decoded fragments");
            for split in 0..=source.len() {
                let mut reference = parser.stream_parser();
                let mut owned = AzaJsonFragmentStreamOperation::new(parser.stream_parser());
                let mut expected = Vec::new();
                let mut actual = Vec::new();
                for chunk in [&source[..split], &source[split..]] {
                    assert_eq!(owned.is_closed(), reference.boundary_closed());
                    if owned.is_closed() {
                        break;
                    }
                    let fed = reference.feed(chunk);
                    expected.extend(
                        fed.map(|item| item.map(|piece| piece.map(|value| value.into_owned()))),
                    );
                    owned.feed(chunk).expect("idle");
                    actual.extend(owned.by_ref());
                }
                if owned.end() {
                    actual.extend(owned.by_ref());
                    expected.extend(reference.end());
                }
                assert!(actual.iter().any(|item| matches!(item, Ok(item) if matches!(item.value, crate::AzaJsonFragment::Start { .. }))));
                assert_eq!(actual, expected, "split {split}, fail_fast {fail_fast}");
            }
        }
    }
}
