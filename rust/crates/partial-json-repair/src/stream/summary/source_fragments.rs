//! Count source occurrences through the same drain as decoded fragments, then translate their shape.

use super::{
    AzaJsonStreamEvent, AzaJsonStreamSummary, AzaJsonSummarized, DeliverySummaryDrain,
    current_summary,
};
use crate::parse::AzaJsonAsChunk;
use crate::stream::fragments::{FragmentDrain, ReadFragments};
use crate::stream::{
    AzaJsonFragmentStreamItem, AzaJsonSourceFragmentStreamItem, AzaJsonSourceFragments,
    AzaJsonStreamParser, sourced,
};

impl AzaJsonStreamParser<AzaJsonSourceFragments> {
    /// Append one summary after source-spelling delivery finishes or stops.
    #[must_use]
    pub fn with_summary(self) -> AzaJsonSummarized<Self> {
        let selectors = self.0.selectors;
        AzaJsonSummarized::new(self, selectors)
    }
}

// Count before translation: one source start and one decoded start denote the same occurrence.
fn source_event(
    event: AzaJsonStreamEvent<AzaJsonFragmentStreamItem<'_>>,
) -> AzaJsonStreamEvent<AzaJsonSourceFragmentStreamItem<'_>> {
    match event {
        AzaJsonStreamEvent::Item(item) => AzaJsonStreamEvent::Item(sourced(item)),
        AzaJsonStreamEvent::Summary(summary) => AzaJsonStreamEvent::Summary(summary),
    }
}

impl AzaJsonSummarized<AzaJsonStreamParser<AzaJsonSourceFragments>> {
    /// Return the current source account without advancing the stream.
    #[must_use]
    pub fn summary(&self) -> AzaJsonStreamSummary {
        current_summary(self.inner.0.stream.account(), &self.state)
    }

    /// Release retained input without emitting a summary.
    pub fn close(&mut self) {
        self.state.emitted = true;
        self.inner.0.close();
    }

    /// Deliver original spelling from this chunk and any terminal summary.
    pub fn feed<'a, C: AzaJsonAsChunk + 'a>(
        &'a mut self,
        chunk: C,
    ) -> impl Iterator<Item = AzaJsonStreamEvent<AzaJsonSourceFragmentStreamItem<'a>>> + 'a {
        DeliverySummaryDrain {
            inner: FragmentDrain::feed(&mut self.inner.0.stream, &chunk),
            state: &mut self.state,
            finished: false,
        }
        .map(source_event)
    }

    /// Recover the unfinished source tail, then emit its summary exactly once.
    pub fn end(
        &mut self,
    ) -> impl Iterator<Item = AzaJsonStreamEvent<AzaJsonSourceFragmentStreamItem<'static>>> + '_
    {
        DeliverySummaryDrain {
            inner: ReadFragments::end(&mut self.inner.0.stream),
            state: &mut self.state,
            finished: false,
        }
        .map(source_event)
    }
}
