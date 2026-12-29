//! Keep host cooperation independent of the cost of publishing a detached reading.

use core::num::NonZeroU32;
use core::time::Duration;

/// Independent active-work and preview budgets for standard-clock source streams.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct AzaJsonStreamPacing {
    /// Positive active-work budget; consumer suspension never spends it.
    pub work_microseconds: NonZeroU32,
    /// Minimum interval excluding consumer suspension; completed results never wait for it.
    pub publication: Duration,
}

impl Default for AzaJsonStreamPacing {
    fn default() -> Self {
        Self::UI
    }
}

impl AzaJsonStreamPacing {
    // Match the existing UI/network policy without binding its mechanism to an executor.
    pub(super) const UI: Self = Self {
        work_microseconds: match NonZeroU32::new(3000) {
            Some(value) => value,
            None => NonZeroU32::MIN,
        },
        publication: Duration::from_millis(4),
    };
    pub(super) const NETWORK: Self = Self {
        publication: Duration::from_millis(32),
        ..Self::UI
    };
}

impl<S: Iterator, E> super::AzaJsonPreviewed<super::AzaJsonParsedStream<S, E>> {
    /// Configure publication independently of source chunks and parser checkpoints.
    #[must_use]
    pub fn with_pacing(mut self, pacing: AzaJsonStreamPacing) -> Self {
        self.progress.pacing = pacing;
        self
    }
}

#[cfg(feature = "async")]
impl<S: futures_core::Stream, E> super::AzaJsonPreviewed<super::AzaJsonParsedAsyncStream<S, E>> {
    /// Configure active work and publication; attach a runtime timer to coalesce idle updates.
    #[must_use]
    pub fn with_pacing(mut self, pacing: AzaJsonStreamPacing) -> Self {
        self.progress.pacing = pacing;
        self
    }

    /// Use the application's cancellable sleep future to coalesce updates while input is pending.
    #[must_use]
    pub fn with_timer<MakeTimer, Timer>(
        self,
        make_timer: MakeTimer,
    ) -> AzaJsonTimedPreviews<S, E, MakeTimer, Timer>
    where
        MakeTimer: FnMut(Duration) -> Timer,
        Timer: core::future::Future<Output = ()>,
    {
        AzaJsonTimedPreviews {
            inner: self,
            make_timer,
            timer: None,
        }
    }
}

/// A preview stream borrowing its timer mechanism from the application's runtime.
#[cfg(feature = "async")]
pub struct AzaJsonTimedPreviews<S: futures_core::Stream, E, MakeTimer, Timer> {
    pub(super) inner: super::AzaJsonPreviewed<super::AzaJsonParsedAsyncStream<S, E>>,
    make_timer: MakeTimer,
    // Only a dirty, idle source needs a timer. Dropping this future cancels the owned wait.
    timer: Option<core::pin::Pin<alloc::boxed::Box<Timer>>>,
}

#[cfg(feature = "async")]
impl<S: futures_core::Stream, E, MakeTimer, Timer> AzaJsonTimedPreviews<S, E, MakeTimer, Timer> {
    /// Return the source for caller-owned asynchronous shutdown, dropping any pending timer.
    pub fn into_source(self) -> S {
        self.inner.into_source()
    }

    /// Append the source account without counting intermediate previews as roots.
    #[must_use]
    pub fn with_summary(self) -> super::AzaJsonSummarized<Self> {
        super::AzaJsonSummarized::new(self, 0)
    }
}

// The source already requires Unpin, and the timer stays pinned in its allocation when moved.
#[cfg(feature = "async")]
impl<S: futures_core::Stream + Unpin, E, MakeTimer, Timer> Unpin
    for AzaJsonTimedPreviews<S, E, MakeTimer, Timer>
{
}

#[cfg(feature = "async")]
impl<S, C, E, MakeTimer, Timer> futures_core::Stream
    for AzaJsonTimedPreviews<S, E, MakeTimer, Timer>
where
    S: futures_core::Stream<Item = Result<C, E>> + Unpin,
    C: crate::AzaJsonAsChunk,
    MakeTimer: FnMut(Duration) -> Timer,
    Timer: core::future::Future<Output = ()>,
{
    type Item = super::AzaJsonPreviewEvent<super::AzaJsonOwnedStreamItem<E>>;

    fn poll_next(
        self: core::pin::Pin<&mut Self>,
        cx: &mut core::task::Context<'_>,
    ) -> core::task::Poll<Option<Self::Item>> {
        use core::task::Poll;
        let this = self.get_mut();
        // Input completion and source failure take precedence over a publication deadline.
        if let Poll::Ready(item) = this.inner.poll_preview(cx, true) {
            this.timer = None;
            return Poll::Ready(item);
        }
        let progress = &mut this.inner.progress;
        if !progress.waiting {
            return Poll::Pending;
        }
        let Some(remaining) = progress.remaining() else {
            this.timer = None;
            return Poll::Pending;
        };
        let timer = this
            .timer
            .get_or_insert_with(|| alloc::boxed::Box::pin((this.make_timer)(remaining)));
        if timer.as_mut().poll(cx).is_pending() {
            return Poll::Pending;
        }
        this.timer = None;
        // Host timers may round or clamp: elapsed time, never timer readiness alone, permits output.
        if let Some(update) = progress.preview(&mut this.inner.inner.stream, false) {
            return Poll::Ready(Some(update));
        }
        cx.waker().wake_by_ref();
        Poll::Pending
    }
}
