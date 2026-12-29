//! Drive asynchronous previews within their work budget without a second input pump.

use super::preview::Progress;
use super::transport::Advance;
use super::{AzaJsonOwnedStreamItem, AzaJsonPreviewEvent, AzaJsonPreviewed};
use crate::parse::AzaJsonAsChunk;

#[cfg(feature = "async")]
impl<S: futures_core::Stream, E> super::AzaJsonParsedAsyncStream<S, E> {
    /// Deliver partial nodes through the same asynchronous source owner and bounded cursor.
    #[must_use]
    pub fn with_previews(mut self) -> AzaJsonPreviewed<Self> {
        let progress = Progress::enable(&mut self.stream);
        AzaJsonPreviewed {
            inner: self,
            progress,
        }
    }
}

#[cfg(feature = "async")]
impl<S: futures_core::Stream, E> AzaJsonPreviewed<super::AzaJsonParsedAsyncStream<S, E>> {
    /// Return the producer for caller-owned asynchronous cleanup, discarding parser state.
    pub fn into_source(self) -> S {
        self.inner.into_source()
    }

    /// Stops here and returns what was recovered of the value still arriving, with the producer for
    /// its own cleanup.
    pub fn cancel(mut self) -> (crate::AzaJsonCancelled<'static>, S) {
        let stopped = self.inner.stream.stop_active(false);
        (stopped, self.inner.into_source())
    }
}

#[cfg(feature = "async")]
impl<S, C, E> futures_core::Stream for AzaJsonPreviewed<super::AzaJsonParsedAsyncStream<S, E>>
where
    S: futures_core::Stream<Item = Result<C, E>> + Unpin,
    C: AzaJsonAsChunk,
{
    type Item = AzaJsonPreviewEvent<AzaJsonOwnedStreamItem<E>>;
    fn poll_next(
        self: core::pin::Pin<&mut Self>,
        cx: &mut core::task::Context<'_>,
    ) -> core::task::Poll<Option<Self::Item>> {
        self.get_mut().poll_preview(cx, false)
    }
}

#[cfg(feature = "async")]
impl<S, C, E> AzaJsonPreviewed<super::AzaJsonParsedAsyncStream<S, E>>
where
    S: futures_core::Stream<Item = Result<C, E>> + Unpin,
    C: AzaJsonAsChunk,
{
    pub(super) fn poll_preview(
        &mut self,
        cx: &mut core::task::Context<'_>,
        wait_for_publication: bool,
    ) -> core::task::Poll<Option<AzaJsonPreviewEvent<AzaJsonOwnedStreamItem<E>>>> {
        use core::task::Poll;
        let this = self;
        #[cfg(feature = "std")]
        let started = std::time::Instant::now();
        #[cfg(feature = "std")]
        {
            this.progress.resume();
            this.progress.waiting = false;
        }
        loop {
            match core::pin::Pin::new(&mut this.inner).poll_advance_with(cx, &mut this.progress) {
                Poll::Ready(Advance::Item(item)) => {
                    return Poll::Ready(Some(AzaJsonPreviewEvent::Item(item)));
                }
                Poll::Ready(Advance::Done) => return Poll::Ready(None),
                Poll::Ready(Advance::Checkpoint { .. }) => {
                    let update = this.progress.preview(&mut this.inner.stream, false);
                    if update.is_some() {
                        return Poll::Ready(update);
                    }
                    #[cfg(feature = "std")]
                    if started.elapsed()
                        < core::time::Duration::from_micros(u64::from(
                            this.progress.pacing.work_microseconds.get(),
                        ))
                    {
                        continue;
                    }
                    // The next slice is ready, but let the caller's executor service other work first.
                    cx.waker().wake_by_ref();
                    return Poll::Pending;
                }
                Poll::Pending => {
                    #[cfg(feature = "std")]
                    {
                        this.progress.waiting = true;
                    }
                    // Without a runtime timer, flush useful recovery before waiting for source input.
                    let update = this
                        .progress
                        .preview(&mut this.inner.stream, !wait_for_publication);
                    if update.is_some() {
                        return Poll::Ready(update);
                    } else {
                        return Poll::Pending;
                    }
                }
            }
        }
    }
}
