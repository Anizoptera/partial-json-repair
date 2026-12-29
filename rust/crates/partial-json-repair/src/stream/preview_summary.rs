//! Combine requested summaries with previews without wrapping every event in another envelope.

use super::preview_push::PreviewDrain;
use super::summary::{SummaryState, current_summary, whole_summary};
use super::{
    AzaJsonOwnedStreamItem, AzaJsonParsedStream, AzaJsonPreviewEvent, AzaJsonPreviewed,
    AzaJsonPreviews, AzaJsonStreamItem, AzaJsonStreamParser, AzaJsonStreamSummary,
    AzaJsonSummarized,
};
use crate::parse::{AzaJsonAsChunk, AzaJsonChunk};

#[cfg(all(feature = "std", feature = "async"))]
impl<S: futures_core::Stream, E, MakeTimer, Timer>
    AzaJsonSummarized<super::AzaJsonTimedPreviews<S, E, MakeTimer, Timer>>
{
    /// Return the producer for asynchronous cleanup and cancel the publication wait.
    pub fn into_source(self) -> S {
        self.inner.into_source()
    }
}

#[cfg(all(feature = "std", feature = "async"))]
impl<S, C, E, MakeTimer, Timer> futures_core::Stream
    for AzaJsonSummarized<super::AzaJsonTimedPreviews<S, E, MakeTimer, Timer>>
where
    S: futures_core::Stream<Item = Result<C, E>> + Unpin,
    C: AzaJsonAsChunk,
    MakeTimer: FnMut(core::time::Duration) -> Timer,
    Timer: core::future::Future<Output = ()>,
{
    type Item = AzaJsonPreviewEvent<AzaJsonOwnedStreamItem<E>>;
    fn poll_next(
        self: core::pin::Pin<&mut Self>,
        cx: &mut core::task::Context<'_>,
    ) -> core::task::Poll<Option<Self::Item>> {
        let this = self.get_mut();
        if this.state.emitted {
            return core::task::Poll::Ready(None);
        }
        let item = core::task::ready!(core::pin::Pin::new(&mut this.inner).poll_next(cx));
        core::task::Poll::Ready(item.or_else(|| {
            whole_summary(this.inner.inner.inner.stream.account(), &mut this.state)
                .map(AzaJsonPreviewEvent::Summary)
        }))
    }
}

impl<S: Iterator, E> AzaJsonSummarized<AzaJsonParsedStream<S, E>> {
    /// Add automatic previews while retaining the same summary state and source owner.
    #[must_use]
    pub fn with_previews(self) -> AzaJsonSummarized<AzaJsonPreviewed<AzaJsonParsedStream<S, E>>> {
        AzaJsonSummarized {
            inner: self.inner.with_previews(),
            state: self.state,
        }
    }
}

impl AzaJsonSummarized<AzaJsonStreamParser<super::AzaJsonValues>> {
    /// Add previews without resetting the account of already delivered roots.
    #[must_use]
    pub fn with_previews(self) -> AzaJsonSummarized<AzaJsonStreamParser<AzaJsonPreviews>> {
        AzaJsonSummarized {
            inner: self.inner.with_previews(),
            state: self.state,
        }
    }
}

#[cfg(feature = "async")]
impl<S: futures_core::Stream, E> AzaJsonSummarized<super::AzaJsonParsedAsyncStream<S, E>> {
    /// Add automatic previews without changing asynchronous cleanup ownership.
    #[must_use]
    pub fn with_previews(
        self,
    ) -> AzaJsonSummarized<AzaJsonPreviewed<super::AzaJsonParsedAsyncStream<S, E>>> {
        AzaJsonSummarized {
            inner: self.inner.with_previews(),
            state: self.state,
        }
    }
}

impl<S> AzaJsonPreviewed<S> {
    /// Append the final account without treating previews as additional roots.
    #[must_use]
    pub fn with_summary(self) -> AzaJsonSummarized<Self> {
        AzaJsonSummarized::new(self, 0)
    }
}

impl AzaJsonStreamParser<AzaJsonPreviews> {
    /// Append a summary when a drain ends or stops the source, never on abandonment.
    #[must_use]
    pub fn with_summary(self) -> AzaJsonSummarized<Self> {
        AzaJsonSummarized::new(self, 0)
    }
}

impl<S, C, E> Iterator for AzaJsonSummarized<AzaJsonPreviewed<AzaJsonParsedStream<S, E>>>
where
    S: Iterator<Item = Result<C, E>>,
    C: AzaJsonAsChunk,
{
    type Item = AzaJsonPreviewEvent<AzaJsonOwnedStreamItem<E>>;
    fn next(&mut self) -> Option<Self::Item> {
        if self.state.emitted {
            return None;
        }
        self.inner.next().or_else(|| {
            whole_summary(self.inner.inner.stream.account(), &mut self.state)
                .map(AzaJsonPreviewEvent::Summary)
        })
    }
}

impl AzaJsonSummarized<AzaJsonStreamParser<AzaJsonPreviews>> {
    /// Inspect the account without reading input or generating a preview.
    #[must_use]
    pub fn summary(&self) -> AzaJsonStreamSummary {
        current_summary(self.inner.0.stream.account(), &self.state)
    }

    /// Stop work and suppress terminal delivery, retaining no source or snapshot.
    pub fn close(&mut self) {
        self.state.emitted = true;
        self.inner.close();
    }

    /// Deliver this chunk's previews and results, then a summary only if processing stopped.
    pub fn feed<'a, C: AzaJsonAsChunk + 'a>(
        &'a mut self,
        chunk: C,
    ) -> impl Iterator<Item = AzaJsonPreviewEvent<AzaJsonStreamItem<'static>>> + 'a {
        PreviewSummaryDrain {
            inner: PreviewDrain::feed(&mut self.inner.0, chunk),
            state: &mut self.state,
            finished: false,
        }
    }

    /// Finish recovery and deliver the terminal account once.
    pub fn end(
        &mut self,
    ) -> impl Iterator<Item = AzaJsonPreviewEvent<AzaJsonStreamItem<'static>>> + '_ {
        PreviewSummaryDrain {
            inner: PreviewDrain::<AzaJsonChunk<'static>>::end(&mut self.inner.0),
            state: &mut self.state,
            finished: false,
        }
    }
}

struct PreviewSummaryDrain<'a, C: AzaJsonAsChunk> {
    inner: PreviewDrain<'a, C>,
    state: &'a mut SummaryState,
    finished: bool,
}

impl<C: AzaJsonAsChunk> Iterator for PreviewSummaryDrain<'_, C> {
    type Item = AzaJsonPreviewEvent<AzaJsonStreamItem<'static>>;
    fn next(&mut self) -> Option<Self::Item> {
        if self.finished {
            return None;
        }
        if let Some(item) = self.inner.next() {
            return Some(item);
        }
        self.finished = true;
        whole_summary(self.inner.state.stream.account(), self.state)
            .map(AzaJsonPreviewEvent::Summary)
    }
}

impl<C: AzaJsonAsChunk> Drop for PreviewSummaryDrain<'_, C> {
    fn drop(&mut self) {
        // A terminal failure's undelivered summary must not escape an abandoned drain later.
        if !self.finished {
            self.state.emitted = true;
        }
    }
}

#[cfg(feature = "async")]
impl<S: futures_core::Stream, E>
    AzaJsonSummarized<AzaJsonPreviewed<super::AzaJsonParsedAsyncStream<S, E>>>
{
    /// Return the producer for caller-owned asynchronous cleanup.
    pub fn into_source(self) -> S {
        self.inner.into_source()
    }
}

#[cfg(feature = "async")]
impl<S, C, E> futures_core::Stream
    for AzaJsonSummarized<AzaJsonPreviewed<super::AzaJsonParsedAsyncStream<S, E>>>
where
    S: futures_core::Stream<Item = Result<C, E>> + Unpin,
    C: AzaJsonAsChunk,
{
    type Item = AzaJsonPreviewEvent<AzaJsonOwnedStreamItem<E>>;
    fn poll_next(
        self: core::pin::Pin<&mut Self>,
        cx: &mut core::task::Context<'_>,
    ) -> core::task::Poll<Option<Self::Item>> {
        let this = self.get_mut();
        if this.state.emitted {
            return core::task::Poll::Ready(None);
        }
        let item = core::task::ready!(core::pin::Pin::new(&mut this.inner).poll_next(cx));
        core::task::Poll::Ready(item.or_else(|| {
            whole_summary(this.inner.inner.stream.account(), &mut this.state)
                .map(AzaJsonPreviewEvent::Summary)
        }))
    }
}
