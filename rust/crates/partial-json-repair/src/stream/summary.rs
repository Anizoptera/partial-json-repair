//! Append stream completion facts without changing ordinary result iteration or reading ahead.

#[cfg(feature = "boundary")]
mod operation;
mod source_fragments;

use super::views::{ViewedDrain, ViewedSelectedDrain};
use super::{
    Account, AzaJsonFragmentStreamItem, AzaJsonFragments, AzaJsonMatches, AzaJsonOwnedStreamItem,
    AzaJsonParsedStream, AzaJsonSelectedStreamItem, AzaJsonStreamItem, AzaJsonStreamParser,
    AzaJsonValues, AzaJsonViewed, EndState,
};
use super::{
    fragments::{FragmentDrain, ReadFragments},
    selected::SelectedDrain,
};
use crate::outcome::AzaJsonFragment;
use crate::parse::AzaJsonAsChunk;
use alloc::vec::Vec;

/// One ordinary result or the final account of the source examined.
#[derive(Clone, Debug, PartialEq)]
pub enum AzaJsonStreamEvent<T> {
    /// The original result, including its reports and failure data.
    Item(T),
    /// Emitted once after exhaustion or a delivered terminal failure, never by dropping a stream.
    Summary(AzaJsonStreamSummary),
}

impl<T> AzaJsonStreamEvent<T> {
    /// The same event with its item converted; a summary passes through.
    pub fn map<U>(self, convert: impl FnOnce(T) -> U) -> AzaJsonStreamEvent<U> {
        match self {
            Self::Item(item) => AzaJsonStreamEvent::Item(convert(item)),
            Self::Summary(summary) => AzaJsonStreamEvent::Summary(summary),
        }
    }
}

/// Counts describe observed input and delivery, not absence in unread or refused input.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct AzaJsonStreamSummary {
    /// Whether the whole source was examined.
    pub complete: bool,
    /// Recognized roots, including refused roots and a root salvaged at a limit.
    pub roots: usize,
    /// Successfully delivered matches, or started scalar occurrences; zero without selection.
    pub matches: usize,
    /// Selector indexes with no such delivery.
    pub unmatched: Vec<usize>,
}

/// An opt-in final summary over the same source driver, with no separate parser or result queue.
pub struct AzaJsonSummarized<S> {
    pub(super) inner: S,
    pub(super) state: SummaryState,
}

impl<S> AzaJsonSummarized<S> {
    pub(super) fn new(inner: S, selectors: usize) -> Self {
        Self {
            inner,
            state: SummaryState {
                emitted: false,
                matches: 0,
                hits: alloc::vec![false; selectors],
            },
        }
    }
}

pub(super) struct SummaryState {
    pub(super) emitted: bool,
    matches: usize,
    hits: Vec<bool>,
}

impl SummaryState {
    fn delivered(&mut self, item: &impl SummaryDelivery) {
        if let Some(selectors) = item.selectors() {
            self.matches += 1;
            for &selector in selectors {
                self.hits[selector] = true;
            }
        }
    }
}

pub(super) fn current_summary(account: Account, state: &SummaryState) -> AzaJsonStreamSummary {
    AzaJsonStreamSummary {
        complete: account.end_state == EndState::Complete,
        roots: account.roots,
        matches: state.matches,
        unmatched: state
            .hits
            .iter()
            .enumerate()
            .filter_map(|(index, hit)| (!hit).then_some(index))
            .collect(),
    }
}

pub(super) fn whole_summary(
    account: Account,
    state: &mut SummaryState,
) -> Option<AzaJsonStreamSummary> {
    if state.emitted || !matches!(account.end_state, EndState::Complete | EndState::Stopped) {
        return None;
    }
    state.emitted = true;
    Some(current_summary(account, state))
}

trait SummaryDelivery {
    fn selectors(&self) -> Option<&[usize]>;
}

impl SummaryDelivery for AzaJsonStreamItem<'static> {
    fn selectors(&self) -> Option<&[usize]> {
        None
    }
}

impl SummaryDelivery for AzaJsonSelectedStreamItem<'static> {
    fn selectors(&self) -> Option<&[usize]> {
        self.as_ref().ok().map(|item| &item.value.selectors[..])
    }
}

impl SummaryDelivery for AzaJsonFragmentStreamItem<'_> {
    fn selectors(&self) -> Option<&[usize]> {
        match self.as_ref().ok().map(|item| &item.value) {
            Some(AzaJsonFragment::Start { selectors, .. }) => Some(selectors),
            _ => None,
        }
    }
}

impl<S: Iterator, E> AzaJsonParsedStream<S, E> {
    /// Append one summary through iteration. Dropping this wrapper stops work without emitting it.
    #[must_use]
    pub fn with_summary(self) -> AzaJsonSummarized<Self> {
        AzaJsonSummarized::new(self, 0)
    }
}

impl AzaJsonStreamParser<AzaJsonValues> {
    /// Append a summary to the drain that ends or stops this stream.
    #[must_use]
    pub fn with_summary(self) -> AzaJsonSummarized<Self> {
        AzaJsonSummarized::new(self, 0)
    }
}

impl AzaJsonStreamParser<AzaJsonMatches> {
    /// Append one summary after selected-match delivery finishes or stops.
    #[must_use]
    pub fn with_summary(self) -> AzaJsonSummarized<Self> {
        let selectors = self.0.selectors;
        AzaJsonSummarized::new(self, selectors)
    }
}

impl AzaJsonStreamParser<AzaJsonFragments> {
    /// Append one summary after selected scalar delivery finishes or stops.
    #[must_use]
    pub fn with_summary(self) -> AzaJsonSummarized<Self> {
        let selectors = self.0.selectors;
        AzaJsonSummarized::new(self, selectors)
    }
}

impl AzaJsonStreamParser<AzaJsonViewed<AzaJsonValues>> {
    /// Appends a terminal summary while retaining pull-based whole-value views.
    #[must_use]
    pub fn with_summary(self) -> AzaJsonSummarized<Self> {
        AzaJsonSummarized::new(self, 0)
    }
}

impl AzaJsonStreamParser<AzaJsonViewed<AzaJsonMatches>> {
    /// Appends a terminal summary while retaining pull-based selected views.
    #[must_use]
    pub fn with_summary(self) -> AzaJsonSummarized<Self> {
        let selectors = self.0.selectors();
        AzaJsonSummarized::new(self, selectors)
    }
}

impl AzaJsonSummarized<AzaJsonStreamParser<AzaJsonMatches>> {
    /// Returns the current source account without ending or advancing the stream.
    #[must_use]
    pub fn summary(&self) -> AzaJsonStreamSummary {
        current_summary(self.inner.0.account(), &self.state)
    }

    /// Stops the stream without emitting a summary and releases retained input.
    pub fn close(&mut self) {
        self.state.emitted = true;
        self.inner.0.close();
    }

    /// Yield selected matches from this chunk, followed by a terminal summary when applicable.
    pub fn feed<'a, C: AzaJsonAsChunk + 'a>(
        &'a mut self,
        chunk: C,
    ) -> impl Iterator<Item = AzaJsonStreamEvent<AzaJsonSelectedStreamItem<'static>>> + 'a {
        DeliverySummaryDrain {
            inner: self.inner.0.feed_drain(chunk),
            state: &mut self.state,
            finished: false,
        }
    }

    /// Recover the selected tail, then emit the terminal summary once.
    pub fn end(
        &mut self,
    ) -> impl Iterator<Item = AzaJsonStreamEvent<AzaJsonSelectedStreamItem<'static>>> + '_ {
        DeliverySummaryDrain {
            inner: self.inner.0.end_drain(),
            state: &mut self.state,
            finished: false,
        }
    }
}

impl AzaJsonSummarized<AzaJsonStreamParser<AzaJsonFragments>> {
    /// Returns the current source account without ending or advancing the stream.
    #[must_use]
    pub fn summary(&self) -> AzaJsonStreamSummary {
        current_summary(self.inner.0.stream.account(), &self.state)
    }

    /// Stops the stream without emitting a summary and releases retained input.
    pub fn close(&mut self) {
        self.state.emitted = true;
        self.inner.0.close();
    }

    /// Yield scalar events from this chunk, followed by a terminal summary when applicable.
    pub fn feed<'a, C: AzaJsonAsChunk + 'a>(
        &'a mut self,
        chunk: C,
    ) -> impl Iterator<Item = AzaJsonStreamEvent<AzaJsonFragmentStreamItem<'a>>> + 'a {
        DeliverySummaryDrain {
            inner: FragmentDrain::feed(&mut self.inner.0.stream, &chunk),
            state: &mut self.state,
            finished: false,
        }
    }

    /// Recover the scalar tail, then emit the terminal summary once.
    pub fn end(
        &mut self,
    ) -> impl Iterator<Item = AzaJsonStreamEvent<AzaJsonFragmentStreamItem<'static>>> + '_ {
        DeliverySummaryDrain {
            inner: ReadFragments::end(&mut self.inner.0.stream),
            state: &mut self.state,
            finished: false,
        }
    }
}

impl AzaJsonSummarized<AzaJsonStreamParser<AzaJsonViewed<AzaJsonValues>>> {
    /// Returns the current source account without ending or advancing the stream.
    #[must_use]
    pub fn summary(&self) -> AzaJsonStreamSummary {
        current_summary(self.inner.0.account(), &self.state)
    }

    /// Stops the stream without emitting a summary and releases its retained view.
    pub fn close(&mut self) {
        self.state.emitted = true;
        self.inner.0.close();
    }

    /// Yields whole-value deltas while keeping the current view available between drains.
    pub fn feed<'a, C: AzaJsonAsChunk + 'a>(
        &'a mut self,
        chunk: C,
    ) -> impl Iterator<Item = AzaJsonStreamEvent<AzaJsonStreamItem<'static>>> + 'a {
        DeliverySummaryDrain {
            inner: self.inner.0.feed_drain(chunk),
            state: &mut self.state,
            finished: false,
        }
    }

    /// Finishes the source and appends its single terminal summary.
    pub fn end(
        &mut self,
    ) -> impl Iterator<Item = AzaJsonStreamEvent<AzaJsonStreamItem<'static>>> + '_ {
        DeliverySummaryDrain {
            inner: self.inner.0.end_drain(),
            state: &mut self.state,
            finished: false,
        }
    }

    /// Borrows the current whole-value view without advancing the stream.
    pub fn view(&mut self) -> super::views::AzaJsonViewResult<'_> {
        self.inner.0.view()
    }
}

impl AzaJsonSummarized<AzaJsonStreamParser<AzaJsonViewed<AzaJsonMatches>>> {
    /// Returns the current source account without ending or advancing the stream.
    #[must_use]
    pub fn summary(&self) -> AzaJsonStreamSummary {
        current_summary(self.inner.0.account(), &self.state)
    }

    /// Stops the stream without emitting a summary and releases its retained view.
    pub fn close(&mut self) {
        self.state.emitted = true;
        self.inner.0.close();
    }

    /// Yields selected deltas while keeping the current view available between drains.
    pub fn feed<'a, C: AzaJsonAsChunk + 'a>(
        &'a mut self,
        chunk: C,
    ) -> impl Iterator<Item = AzaJsonStreamEvent<AzaJsonSelectedStreamItem<'static>>> + 'a {
        DeliverySummaryDrain {
            inner: self.inner.0.feed_drain(chunk),
            state: &mut self.state,
            finished: false,
        }
    }

    /// Finishes the source and appends its single terminal summary.
    pub fn end(
        &mut self,
    ) -> impl Iterator<Item = AzaJsonStreamEvent<AzaJsonSelectedStreamItem<'static>>> + '_ {
        DeliverySummaryDrain {
            inner: self.inner.0.end_drain(),
            state: &mut self.state,
            finished: false,
        }
    }

    /// Borrows the current selected view without advancing the stream.
    pub fn view(&mut self) -> super::views::AzaJsonSelectedViewResult<'_> {
        self.inner.0.view()
    }
}

impl AzaJsonSummarized<AzaJsonStreamParser<AzaJsonValues>> {
    /// Returns the current source account without ending or advancing the stream.
    #[must_use]
    pub fn summary(&self) -> AzaJsonStreamSummary {
        current_summary(self.inner.0.account(), &self.state)
    }

    /// Stops the stream without emitting a summary and releases retained input.
    pub fn close(&mut self) {
        self.state.emitted = true;
        self.inner.0.close();
    }

    /// Yield this chunk's results; a terminal failure is followed by the single summary.
    pub fn feed<'a, C: AzaJsonAsChunk + 'a>(
        &'a mut self,
        chunk: C,
    ) -> impl Iterator<Item = AzaJsonStreamEvent<AzaJsonStreamItem<'static>>> + 'a {
        DeliverySummaryDrain {
            inner: self.inner.0.feed_drain(chunk),
            state: &mut self.state,
            finished: false,
        }
    }

    /// Recover the tail, then emit the summary; abandoning this drain suppresses later summaries.
    pub fn end(
        &mut self,
    ) -> impl Iterator<Item = AzaJsonStreamEvent<AzaJsonStreamItem<'static>>> + '_ {
        DeliverySummaryDrain {
            inner: self.inner.0.end_drain(),
            state: &mut self.state,
            finished: false,
        }
    }
}

trait StreamBacked: Iterator {
    fn account(&self) -> Account;
}

impl StreamBacked for SelectedDrain<'_> {
    fn account(&self) -> Account {
        self.stream().account()
    }
}

impl StreamBacked for ReadFragments<'_> {
    fn account(&self) -> Account {
        self.account()
    }
}

impl StreamBacked for FragmentDrain<'_> {
    fn account(&self) -> Account {
        self.account()
    }
}

impl StreamBacked for ViewedDrain<'_> {
    fn account(&self) -> Account {
        self.account()
    }
}

impl StreamBacked for ViewedSelectedDrain<'_> {
    fn account(&self) -> Account {
        self.stream().account()
    }
}

struct DeliverySummaryDrain<'a, I> {
    inner: I,
    state: &'a mut SummaryState,
    finished: bool,
}

impl<I> Iterator for DeliverySummaryDrain<'_, I>
where
    I: StreamBacked,
    I::Item: SummaryDelivery,
{
    type Item = AzaJsonStreamEvent<I::Item>;

    fn next(&mut self) -> Option<Self::Item> {
        if self.finished {
            return None;
        }
        if let Some(item) = self.inner.next() {
            self.state.delivered(&item);
            return Some(AzaJsonStreamEvent::Item(item));
        }
        self.finished = true;
        whole_summary(self.inner.account(), self.state).map(AzaJsonStreamEvent::Summary)
    }
}

impl<I> Drop for DeliverySummaryDrain<'_, I> {
    fn drop(&mut self) {
        if !self.finished {
            self.state.emitted = true;
        }
    }
}

impl<S, C, E> Iterator for AzaJsonSummarized<AzaJsonParsedStream<S, E>>
where
    S: Iterator<Item = Result<C, E>>,
    C: AzaJsonAsChunk,
{
    type Item = AzaJsonStreamEvent<AzaJsonOwnedStreamItem<E>>;

    fn next(&mut self) -> Option<Self::Item> {
        if self.state.emitted {
            return None;
        }
        if let Some(item) = self.inner.next() {
            return Some(AzaJsonStreamEvent::Item(item));
        }
        whole_summary(self.inner.stream.account(), &mut self.state).map(AzaJsonStreamEvent::Summary)
    }
}

#[cfg(feature = "async")]
impl<S: futures_core::Stream, E> super::AzaJsonParsedAsyncStream<S, E> {
    /// Append one summary after asynchronous exhaustion or failure, preserving pending polls.
    #[must_use]
    pub fn with_summary(self) -> AzaJsonSummarized<Self> {
        AzaJsonSummarized::new(self, 0)
    }
}

#[cfg(feature = "async")]
impl<S: futures_core::Stream, E> AzaJsonSummarized<super::AzaJsonParsedAsyncStream<S, E>> {
    /// Stop delivery and return the producer for caller-owned asynchronous cleanup.
    pub fn into_source(self) -> S {
        self.inner.into_source()
    }
}

#[cfg(feature = "async")]
impl<S, C, E> futures_core::Stream for AzaJsonSummarized<super::AzaJsonParsedAsyncStream<S, E>>
where
    S: futures_core::Stream<Item = Result<C, E>> + Unpin,
    C: AzaJsonAsChunk,
{
    type Item = AzaJsonStreamEvent<AzaJsonOwnedStreamItem<E>>;

    fn poll_next(
        self: core::pin::Pin<&mut Self>,
        cx: &mut core::task::Context<'_>,
    ) -> core::task::Poll<Option<Self::Item>> {
        let this = self.get_mut();
        if this.state.emitted {
            return core::task::Poll::Ready(None);
        }
        let item = core::task::ready!(core::pin::Pin::new(&mut this.inner).poll_next(cx));
        core::task::Poll::Ready(match item {
            Some(item) => Some(AzaJsonStreamEvent::Item(item)),
            None => whole_summary(this.inner.stream.account(), &mut this.state)
                .map(AzaJsonStreamEvent::Summary),
        })
    }
}
