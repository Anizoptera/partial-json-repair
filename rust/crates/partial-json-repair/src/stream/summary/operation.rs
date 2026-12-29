//! Keep terminal summary delivery on the owning cursor, without another queue or counting policy.

use super::{
    AzaJsonStreamEvent, AzaJsonStreamSummary, AzaJsonSummarized, SummaryDelivery, current_summary,
    whole_summary,
};
use crate::stream::operation::AzaJsonStreamOperation;
use crate::stream::{
    AzaJsonFragmentStreamOperation, AzaJsonFragments, AzaJsonMatches,
    AzaJsonSelectedStreamOperation, AzaJsonSourceFragmentStreamItem, AzaJsonSourceFragments,
    AzaJsonValues, AzaJsonViewed,
};
use crate::{AzaJsonAsChunk, AzaJsonSourceFragment};

impl SummaryDelivery for AzaJsonSourceFragmentStreamItem<'static> {
    fn selectors(&self) -> Option<&[usize]> {
        match self.as_ref().ok().map(|item| &item.value) {
            Some(AzaJsonSourceFragment::Start { selectors, .. }) => Some(selectors),
            _ => None,
        }
    }
}

// Concrete modes keep the existing item types and optional view storage; the macro shares only
// lifecycle forwarding. Both borrowed and owning delivery use SummaryState and whole_summary.
macro_rules! owning_summary {
    ($operation:ident, $mode:ty) => {
        impl $operation<$mode> {
            /// Requests a terminal account before the first input is attached.
            #[must_use]
            pub fn with_summary(self) -> AzaJsonSummarized<Self> {
                let selectors = self.summary_parts().1;
                AzaJsonSummarized::new(self, selectors)
            }
        }

        impl AzaJsonSummarized<$operation<$mode>> {
            /// Shares root progress with the owning recovery cursor.
            #[doc(hidden)]
            pub fn boundary_next_value_index(&self) -> usize {
                self.inner.summary_parts().0.delivered
            }

            /// Attaches input without reading ahead or replacing an active drain.
            pub fn feed<C: AzaJsonAsChunk>(&mut self, chunk: C) -> Result<(), C> {
                self.inner.feed(chunk)
            }

            /// Requests EOF after the current drain is exhausted.
            pub fn end(&mut self) -> bool {
                self.inner.end()
            }

            /// Terminal means the final summary, not merely recovery, has finished.
            #[must_use]
            pub fn is_closed(&self) -> bool {
                self.state.emitted && self.inner.is_closed()
            }

            /// Consumer exit suppresses further delivery, including a pending summary.
            pub fn close(&mut self) {
                self.state.emitted = true;
                self.inner.close();
            }

            /// Stops without EOF repair, retaining the current account for its transport.
            pub fn stop(&mut self) -> crate::AzaJsonCancelled<'static> {
                self.inner.stop()
            }

            /// Reads observed counts without advancing input or delivering the final item.
            #[must_use]
            pub fn summary(&self) -> AzaJsonStreamSummary {
                current_summary(self.inner.summary_parts().0.account(), &self.state)
            }
        }

        impl Iterator for AzaJsonSummarized<$operation<$mode>> {
            type Item = AzaJsonStreamEvent<<$operation<$mode> as Iterator>::Item>;

            fn next(&mut self) -> Option<Self::Item> {
                if self.state.emitted {
                    return None;
                }
                if let Some(item) = self.inner.next() {
                    self.state.delivered(&item);
                    return Some(AzaJsonStreamEvent::Item(item));
                }
                // A chunk's end is not source exhaustion; only the shared terminal rule emits.
                whole_summary(self.inner.summary_parts().0.account(), &mut self.state)
                    .map(AzaJsonStreamEvent::Summary)
            }
        }
    };
}

owning_summary!(AzaJsonStreamOperation, AzaJsonValues);
owning_summary!(AzaJsonStreamOperation, AzaJsonViewed<AzaJsonValues>);
owning_summary!(AzaJsonSelectedStreamOperation, AzaJsonMatches);
owning_summary!(
    AzaJsonSelectedStreamOperation,
    AzaJsonViewed<AzaJsonMatches>
);
owning_summary!(AzaJsonFragmentStreamOperation, AzaJsonFragments);
owning_summary!(AzaJsonFragmentStreamOperation, AzaJsonSourceFragments);

impl AzaJsonSummarized<AzaJsonStreamOperation<AzaJsonViewed<AzaJsonValues>>> {
    /// Borrows the same requested view without consuming a delivery.
    pub fn view(&mut self) -> crate::stream::AzaJsonViewResult<'_> {
        self.inner.view()
    }
}

impl AzaJsonSummarized<AzaJsonSelectedStreamOperation<AzaJsonViewed<AzaJsonMatches>>> {
    /// Borrows the same selected view without consuming a delivery.
    pub fn view(&mut self) -> crate::stream::views::AzaJsonSelectedViewResult<'_> {
        self.inner.view()
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::{AzaJsonParser, AzaJsonPathSegment, AzaJsonStreamParser};
    use alloc::{string::String, vec, vec::Vec};
    use core::num::NonZeroUsize;

    #[test]
    fn owning_summaries_match_borrowed_modes_at_every_split() {
        let input = "{\"a\":\"body\"} {\"a\":{\"nested\":1}} ";
        // The second root can stop under the bound; its failure must precede one summary.
        for fail_fast in [false, true] {
            let parser = AzaJsonParser {
                max_depth: NonZeroUsize::new(1).expect("bound"),
                fail_fast,
                ..AzaJsonParser::default()
            };
            let selected = parser
                .clone()
                .select(vec![
                    vec![AzaJsonPathSegment::Key("a".into())],
                    vec![AzaJsonPathSegment::Key("missing".into())],
                ])
                .expect("selectors");
            macro_rules! compare {
                ($reference:expr, $owned:expr) => {
                    compare!($reference, $owned, core::convert::identity)
                };
                ($reference:expr, $owned:expr, $kept:expr) => {
                    for split in 0..=input.len() {
                        let mut reference = $reference.with_summary();
                        let mut owned = $owned.with_summary();
                        let mut expected = Vec::new();
                        let mut actual = Vec::new();
                        for chunk in [&input[..split], &input[split..]] {
                            if owned.is_closed() {
                                break;
                            }
                            expected.extend(reference.feed(chunk).map($kept));
                            owned.feed(String::from(chunk)).expect("idle");
                            actual.extend(owned.by_ref());
                        }
                        if owned.end() {
                            expected.extend(reference.end());
                            actual.extend(owned.by_ref());
                        }
                        assert!(expected.len() >= 2, "a result and summary must be observed");
                        assert!(matches!(
                            expected.last(),
                            Some(AzaJsonStreamEvent::Summary(_))
                        ));
                        assert_eq!(actual, expected, "split {split}, fail_fast {fail_fast}");
                        assert!(owned.is_closed());
                        assert!(owned.next().is_none());
                    }
                };
            }
            compare!(
                AzaJsonStreamParser::new(parser.clone()),
                AzaJsonStreamOperation::new(parser.clone())
            );
            compare!(
                AzaJsonStreamParser::new(parser.clone()).viewed(),
                AzaJsonStreamOperation::new_viewed(parser.clone())
            );
            compare!(
                selected.stream_parser(),
                AzaJsonSelectedStreamOperation::new(selected.stream_parser())
            );
            compare!(
                selected.stream_parser().viewed(),
                AzaJsonSelectedStreamOperation::new_viewed(selected.stream_parser().viewed())
            );
            let fragments = selected.clone().fragments().expect("fragments");
            compare!(
                fragments.stream_parser(),
                AzaJsonFragmentStreamOperation::new(fragments.stream_parser()),
                |event| event.map(|item| item.map(|piece| piece.map(|value| value.into_owned())))
            );
            let source = selected.source_fragments().expect("source fragments");
            compare!(
                source.stream_parser(),
                AzaJsonFragmentStreamOperation::new(source.stream_parser()),
                |event| event.map(|item| item.map(|piece| piece.map(|value| value.into_owned())))
            );
        }
    }
}
