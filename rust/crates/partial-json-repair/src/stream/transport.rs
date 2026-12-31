//! Drive fallible sources through the manual parser while preserving source failures and cleanup.

use super::driver::{Driver, Values};
use super::values::Cursor;
use super::{AzaJsonStreamItem, EndState, ValueStream};
use crate::AzaJsonDocument;
use crate::options::AzaJsonParser;
use crate::outcome::{AzaJsonFailed, AzaJsonOutcome, AzaJsonParseFailure, AzaJsonRecovery, Report};
use crate::parse::AzaJsonAsChunk;
use alloc::boxed::Box;
use core::marker::PhantomData;

/// A bounded progress boundary stays internal; ordinary streams deliver only results.
pub(super) enum Advance<T> {
    Item(T),
    #[cfg(any(feature = "preview", feature = "async"))]
    Checkpoint {
        chunk_ended: bool,
    },
    Done,
}

impl<T> Advance<T> {
    pub(super) fn map<U>(self, convert: impl FnOnce(T) -> U) -> Advance<U> {
        match self {
            Self::Item(item) => Advance::Item(convert(item)),
            #[cfg(any(feature = "preview", feature = "async"))]
            Self::Checkpoint { chunk_ended } => Advance::Checkpoint { chunk_ended },
            Self::Done => Advance::Done,
        }
    }
}

/// Why a driven stream produced no value, when the reason is not the JSON.
///
/// Two members, because two are reachable here. The JavaScript union carries seven more, and every
/// one of them is a shape Rust's types refuse before a call exists: a source or chunk of the wrong
/// kind or a second drain while one is open. These are settled by
/// [`Iterator`] and the borrow checker — [`AzaJsonParsedStream`] owns its parser and hands out no
/// overlapping drain. Invalid selector settings arrive as ordinary parse failures before input
/// consumption. A member nothing can produce would teach a caller to handle an unreachable case.
///
/// Cancellation is likewise absent: a consumer stops by dropping the iterator, and there is nobody
/// left to hand an item to.
#[derive(Clone, Debug, PartialEq)]
pub enum AzaJsonStreamFailure<'a, E> {
    /// The chunks arrived; recovering them failed. Exactly what a whole-input parse would answer.
    Parse(AzaJsonParseFailure<'a>),
    /// The source stopped by failing.
    ///
    /// `recovered` is the root the input left open, closed under the recovery policy — `HLD.md`
    /// rules that a failed source exposes its recoverable prefix SEPARATELY rather than as a normal
    /// completion. Roots the source did finish were already delivered and are never repeated.
    SourceFailed {
        /// What the source failed with, kept at its own type rather than erased.
        cause: E,
        /// The undelivered root; it may already be closed, so retain its own completion metadata.
        recovered: Option<AzaJsonRecovery<AzaJsonDocument<'a>>>,
    },
}

/// One item of a driven stream, detached from the chunks that carried it.
///
/// [`AzaJsonStreamItem`] widened twice: it owns its content, and its failure arm can also say the SOURCE
/// stopped, which nothing feeding a [`ValueStream`] by hand can report. Named for the ownership
/// because that is the half a caller has to decide before choosing a door.
pub type AzaJsonOwnedStreamItem<E> =
    AzaJsonOutcome<'static, AzaJsonDocument<'static>, AzaJsonStreamFailure<'static, E>>;

/// Values pulled out of a fallible chunk source, one at a time.
///
/// The counterpart of [`ValueStream`] for a caller who HAS a source rather than one who is handed
/// chunks by somebody else's callback. Both drive the same drain, so neither is a second parser.
///
/// **Items are owned.** A borrowed item would have to name the buffer the next `next()` extends,
/// which no [`Iterator`] can express, and paying for the detach is what buys an ordinary iterator
/// that a caller can collect, filter and hold. Manual drains likewise return owned results.
///
/// **Dropping this stops the work.** The parser and the source are owned here, so leaving the loop
/// releases both with no `close` to remember — which is why cancellation needs no item and no flag.
pub struct AzaJsonParsedStream<S: Iterator, E> {
    pub(super) stream: ValueStream,
    /// The source until it is spent. `None` means no further chunk will ever be requested — after
    /// exhaustion, and after a failure, since a failed iterator owes nothing after its error.
    source: Option<S>,
    /// Retain progress, never a queue of results produced ahead of demand.
    cursor: Option<Cursor>,
    /// Keep the source's chunk alive while recovery borrows it between consumer pulls.
    active: Option<S::Item>,
    error: PhantomData<fn() -> E>,
}

impl AzaJsonParser {
    /// Values pulled out of a fallible chunk source under these options.
    ///
    /// The source's error type rides through as `E` rather than being erased, so a caller matches on
    /// their own transport failure with no downcast.
    pub fn parse_stream<S, C, E>(&self, source: S) -> AzaJsonParsedStream<S, E>
    where
        S: Iterator<Item = Result<C, E>>,
        C: AzaJsonAsChunk,
    {
        AzaJsonParsedStream::from_parser(source, self.clone())
    }
}

/// Values pulled out of a fallible chunk source, under the shipped defaults.
/// [`AzaJsonParser::parse_stream`] is the configured door.
pub fn parse_stream<S, C, E>(source: S) -> AzaJsonParsedStream<S, E>
where
    S: Iterator<Item = Result<C, E>>,
    C: AzaJsonAsChunk,
{
    AzaJsonParsedStream::from_stream(source, ValueStream::default())
}

impl<S, C, E> AzaJsonParsedStream<S, E>
where
    S: Iterator<Item = Result<C, E>>,
    C: AzaJsonAsChunk,
{
    pub(super) fn from_parser(source: S, parser: AzaJsonParser) -> Self {
        // Source ownership accepts fresh settings directly; borrowing a reusable parser is a
        // separate call-site choice, not a reason to clone a temporary preset.
        Self::from_stream(source, ValueStream::new(parser))
    }

    /// Records, one to a line, of a source whose chunks are no caller's: they must not become a second
    /// source-position history in typed readers.
    #[cfg(all(feature = "serde", feature = "std"))]
    pub(crate) fn records(source: S, parser: AzaJsonParser) -> Self {
        let mut stream = ValueStream::new(parser);
        if let Some(held) = &mut stream.held {
            held.hold_records();
        }
        Self::from_stream(source, stream)
    }

    /// Where the last item of [`Self::records`] ends, when that is a record whose span is not told.
    #[cfg(all(feature = "serde", feature = "std"))]
    pub(crate) fn last_end(&self) -> Option<usize> {
        self.stream.held.as_ref()?.last_end()
    }

    pub(super) fn from_stream(source: S, stream: ValueStream) -> Self {
        // An initial configuration failure must enter the cursor before the source's first pull.
        let cursor = stream.invalid.is_some().then(Cursor::end);
        Self {
            stream,
            source: Some(source),
            cursor,
            active: None,
            error: PhantomData,
        }
    }

    pub(super) fn advance(&mut self) -> Advance<AzaJsonOwnedStreamItem<E>> {
        self.advance_with(&mut Values::<false>)
    }

    pub(super) fn advance_with<D: Driver>(
        &mut self,
        driver: &mut D,
    ) -> Advance<AzaJsonOwnedStreamItem<E>> {
        loop {
            if self.cursor.is_some() {
                let result = driver.step(
                    &mut self.stream,
                    &mut self.cursor,
                    self.active.as_ref().and_then(|item| item.as_ref().ok()),
                );
                if self.stream.is_closed() {
                    self.source = None;
                }
                if self.cursor.is_none() || self.stream.is_closed() {
                    self.active = None;
                }
                if !matches!(result, Advance::Done) {
                    return result.map(own);
                }
            }
            let Self {
                stream,
                source,
                cursor,
                active,
                ..
            } = self;
            let Some(upstream) = source.as_mut() else {
                return Advance::Done;
            };
            let chunk = upstream.next();
            match chunk {
                Some(Ok(chunk)) => {
                    let next = driver.feed(stream, &chunk);
                    let retained = D::RETAIN_CHUNK;
                    *active = retained.then_some(Ok(chunk));
                    *cursor = Some(next);
                }
                Some(Err(cause)) => {
                    *source = None;
                    let (recovered, diagnostics) = recover_source_tail(stream.end());
                    stream.end_state = EndState::Stopped;
                    return Advance::Item(Err(Box::new(AzaJsonFailed {
                        failure: AzaJsonStreamFailure::SourceFailed { cause, recovered },
                        diagnostics,
                    })));
                }
                None => {
                    *source = None;
                    *cursor = Some(Cursor::end());
                }
            }
        }
    }
}

impl<S, C, E> Iterator for AzaJsonParsedStream<S, E>
where
    S: Iterator<Item = Result<C, E>>,
    C: AzaJsonAsChunk,
{
    type Item = AzaJsonOwnedStreamItem<E>;
    #[inline]
    fn next(&mut self) -> Option<Self::Item> {
        // One of many values read together needs nothing of what the next chunk will.
        if let Some(item) = self.stream.next_of_run() {
            return Some(own(item));
        }
        self.advance_to_item()
    }
}

impl<S, C, E> AzaJsonParsedStream<S, E>
where
    S: Iterator<Item = Result<C, E>>,
    C: AzaJsonAsChunk,
{
    /// Out of line, so that a caller's loop holds only the hand-over of a value read already.
    #[inline(never)]
    fn advance_to_item(&mut self) -> Option<AzaJsonOwnedStreamItem<E>> {
        #[cfg(not(any(feature = "preview", feature = "async")))]
        return match self.advance() {
            Advance::Item(item) => Some(item),
            Advance::Done => None,
        };
        #[cfg(any(feature = "preview", feature = "async"))]
        loop {
            match self.advance() {
                Advance::Item(item) => return Some(item),
                Advance::Done => return None,
                #[cfg(any(feature = "preview", feature = "async"))]
                Advance::Checkpoint { .. } => {}
            }
        }
    }
}

/// Values polled out of a fallible asynchronous chunk source, one at a time.
///
/// The asynchronous twin of [`AzaJsonParsedStream`], and deliberately not a second parser: both drive the
/// same [`ValueStream`], so a chunk read from a socket and the same chunk handed over by hand
/// produce the same answers. Only where the chunks come from differs.
///
/// **No executor is chosen.** `futures_core::Stream` is a trait, not a runtime, so this composes
/// with whatever the caller already runs. Ordinary scans run between polls; requested previews
/// pause at bounded input slices so the caller's executor can service other work.
///
/// **`S: Unpin`.** Polling an owned source requires either a pinning projection, which needs
/// `unsafe` that this workspace FORBIDS, or an outside crate for the same. A source that is not
/// `Unpin` — an `async_stream!` generator, say — becomes one with `Box::pin`, which is one line at
/// the call site and is already what `BoxStream` is.
///
/// **Dropping stops the work**, exactly as it does for the synchronous twin: parser and source are
/// owned here, so leaving the loop releases both. A source needing ASYNCHRONOUS cleanup cannot be
/// closed by `Drop` — no `Drop` can await — so [`Self::into_source`] hands it back to be awaited.
#[cfg(feature = "async")]
pub struct AzaJsonParsedAsyncStream<S: futures_core::Stream, E> {
    pub(super) stream: ValueStream,
    /// Kept even once finished, unlike the synchronous twin which drops it. A source that ended
    /// normally may still owe an awaited close, and dropping it here would take that away.
    source: S,
    /// Whether the source has answered for the last time. Guards both re-polling a finished source,
    /// which its contract does not allow, and closing the tail twice.
    spent: bool,
    /// Retain progress across polls without producing unrequested results.
    cursor: Option<Cursor>,
    /// The chunk is owned here but never pinned or borrowed across a poll call.
    active: Option<S::Item>,
    error: PhantomData<fn() -> E>,
}

#[cfg(feature = "async")]
impl AzaJsonParser {
    /// Values polled out of a fallible asynchronous chunk source under these options.
    ///
    /// The source's error type rides through as `E` rather than being erased, so a caller matches on
    /// their own transport failure with no downcast.
    pub fn parse_stream_async<S, C, E>(&self, source: S) -> AzaJsonParsedAsyncStream<S, E>
    where
        S: futures_core::Stream<Item = Result<C, E>>,
        C: AzaJsonAsChunk,
    {
        AzaJsonParsedAsyncStream::from_parser(source, self.clone())
    }
}

/// Values polled out of a fallible asynchronous chunk source, under the shipped defaults.
/// [`AzaJsonParser::parse_stream_async`] is the configured door.
#[cfg(feature = "async")]
pub fn parse_stream_async<S, C, E>(source: S) -> AzaJsonParsedAsyncStream<S, E>
where
    S: futures_core::Stream<Item = Result<C, E>>,
    C: AzaJsonAsChunk,
{
    AzaJsonParsedAsyncStream::from_stream(source, ValueStream::default())
}

#[cfg(feature = "async")]
impl<S: futures_core::Stream, E> AzaJsonParsedAsyncStream<S, E> {
    pub(super) fn from_parser(source: S, parser: AzaJsonParser) -> Self {
        // Keep the async source's ownership policy, including retrieval for awaited cleanup.
        Self::from_stream(source, ValueStream::new(parser))
    }

    pub(super) fn from_stream(source: S, stream: ValueStream) -> Self {
        // Deliver invalid configuration without polling a source that may already be ready.
        let cursor = stream.invalid.is_some().then(Cursor::end);
        Self {
            stream,
            source,
            spent: false,
            cursor,
            active: None,
            error: PhantomData,
        }
    }

    /// The source, so a caller who must close it asynchronously can await their own shutdown.
    ///
    /// The counterpart of `close` on a JavaScript stream. It exists because `Drop` cannot await, so
    /// releasing the stream is enough for a source whose cleanup is synchronous and is not enough
    /// for one whose cleanup is not.
    pub fn into_source(self) -> S {
        self.source
    }
}

// Only the source is polled through Pin; no pinning promise is made for a retained chunk.
#[cfg(feature = "async")]
impl<S: futures_core::Stream + Unpin, E> Unpin for AzaJsonParsedAsyncStream<S, E> {}

#[cfg(feature = "async")]
impl<S, C, E> AzaJsonParsedAsyncStream<S, E>
where
    S: futures_core::Stream<Item = Result<C, E>> + Unpin,
    C: AzaJsonAsChunk,
{
    pub(super) fn poll_advance(
        self: core::pin::Pin<&mut Self>,
        cx: &mut core::task::Context<'_>,
    ) -> core::task::Poll<Advance<AzaJsonOwnedStreamItem<E>>> {
        self.poll_advance_with(cx, &mut Values::<true>)
    }

    pub(super) fn poll_advance_with<D: Driver>(
        self: core::pin::Pin<&mut Self>,
        cx: &mut core::task::Context<'_>,
        driver: &mut D,
    ) -> core::task::Poll<Advance<AzaJsonOwnedStreamItem<E>>> {
        // Only the source has a pinning obligation; retained chunks are never structurally pinned.
        let this = self.get_mut();
        loop {
            if this.cursor.is_some() {
                let result = driver.step(
                    &mut this.stream,
                    &mut this.cursor,
                    this.active.as_ref().and_then(|item| item.as_ref().ok()),
                );
                // A failed source owns its cause until the same EOF cursor finishes recovery.
                // Work checkpoints preserve that cause and never poll the producer again.
                if !matches!(result, Advance::Checkpoint { .. })
                    && matches!(&this.active, Some(Err(_)))
                    && let Some(Err(cause)) = this.active.take()
                {
                    let tail = match result {
                        Advance::Item(item) => Some(item),
                        _ => None,
                    };
                    let (recovered, diagnostics) = recover_source_tail(tail.into_iter());
                    this.cursor = None;
                    super::values::close(&mut this.stream, EndState::Stopped);
                    this.stream.end_state = EndState::Stopped;
                    return core::task::Poll::Ready(Advance::Item(Err(Box::new(AzaJsonFailed {
                        failure: AzaJsonStreamFailure::SourceFailed { cause, recovered },
                        diagnostics,
                    }))));
                }
                this.spent |= this.stream.is_closed();
                if this.cursor.is_none() || this.stream.is_closed() {
                    this.active = None;
                }
                if !matches!(result, Advance::Done) {
                    return core::task::Poll::Ready(result.map(own));
                }
            }
            if this.spent {
                return core::task::Poll::Ready(Advance::Done);
            }
            let chunk = core::task::ready!(core::pin::Pin::new(&mut this.source).poll_next(cx));
            let Self {
                stream,
                spent,
                cursor,
                active,
                ..
            } = this;
            match chunk {
                Some(Ok(chunk)) => {
                    let next = driver.feed(stream, &chunk);
                    let retained = D::RETAIN_CHUNK;
                    *active = retained.then_some(Ok(chunk));
                    *cursor = Some(next);
                }
                Some(Err(cause)) => {
                    *spent = true;
                    *active = Some(Err(cause));
                    *cursor = Some(Cursor::end());
                }
                None => {
                    *spent = true;
                    *cursor = Some(Cursor::end());
                }
            }
        }
    }
}

#[cfg(feature = "async")]
impl<S, C, E> futures_core::Stream for AzaJsonParsedAsyncStream<S, E>
where
    S: futures_core::Stream<Item = Result<C, E>> + Unpin,
    C: AzaJsonAsChunk,
{
    type Item = AzaJsonOwnedStreamItem<E>;
    fn poll_next(
        mut self: core::pin::Pin<&mut Self>,
        cx: &mut core::task::Context<'_>,
    ) -> core::task::Poll<Option<Self::Item>> {
        match core::task::ready!(self.as_mut().poll_advance(cx)) {
            Advance::Item(item) => core::task::Poll::Ready(Some(item)),
            Advance::Done => core::task::Poll::Ready(None),
            Advance::Checkpoint { .. } => {
                cx.waker().wake_by_ref();
                core::task::Poll::Pending
            }
        }
    }
}

/// Widen an already owned result's failure without traversing its recovered tree again.
fn own<E>(item: AzaJsonStreamItem<'static>) -> AzaJsonOwnedStreamItem<E> {
    match item {
        Ok(success) => Ok(success),
        Err(failed) => Err(Box::new(AzaJsonFailed {
            failure: AzaJsonStreamFailure::Parse(failed.failure),
            diagnostics: failed.diagnostics,
        })),
    }
}

/// The root a tail drain closed, whichever arm carries it. At most one root can still be open.
pub(crate) fn recover_source_tail(
    mut tail: impl Iterator<Item = AzaJsonStreamItem<'static>>,
) -> (
    Option<AzaJsonRecovery<AzaJsonDocument<'static>>>,
    Report<'static>,
) {
    // Keep the drain's completion and report: transport failure cannot decide where JSON was cut.
    match tail.next() {
        Some(Ok(success)) => (
            Some(AzaJsonRecovery {
                value: success.value,
                completion: success.completion.unwrap_or_default(),
            }),
            success.diagnostics,
        ),
        Some(Err(failed)) => {
            let recovered = match failed.failure {
                AzaJsonParseFailure::PolicyRefused { recovered, .. }
                | AzaJsonParseFailure::LimitReached { recovered, .. } => recovered,
                _ => None,
            };
            (recovered, failed.diagnostics)
        }
        None => (None, None),
    }
}

#[cfg(test)]
mod tests {
    use super::parse_stream;

    const CHUNK: &str = r#"{"a":1} {"b":2} {"c":3}"#;

    #[test]
    fn source_failure_remains_stopped_after_recovering_its_prefix() {
        let mut stream = parse_stream([Ok("{\"a\":1"), Err("disconnected")].into_iter());
        assert!(stream.next().expect("source failure").is_err());
        assert_eq!(stream.stream.end_state, super::EndState::Stopped);
        assert!(stream.next().is_none());
        assert_eq!(stream.stream.end_state, super::EndState::Stopped);
    }

    #[test]
    fn synchronous_pulls_do_not_parse_later_roots_in_the_same_chunk() {
        let mut stream = parse_stream(core::iter::once(Ok::<_, ()>(CHUNK)));
        for delivered in 1..=3 {
            assert!(stream.next().expect("root").is_ok());
            assert_eq!(stream.stream.delivered, delivered);
        }
        assert!(stream.next().is_none());
        assert!(stream.next().is_none());
    }

    #[cfg(feature = "async")]
    #[test]
    fn asynchronous_pulls_do_not_parse_later_roots_in_the_same_chunk() {
        use core::pin::Pin;
        use core::task::{Context, Poll, Waker};
        use futures_core::Stream;

        struct Chunk(Option<&'static str>);
        impl Stream for Chunk {
            type Item = Result<&'static str, ()>;
            fn poll_next(
                mut self: Pin<&mut Self>,
                _: &mut Context<'_>,
            ) -> Poll<Option<Self::Item>> {
                Poll::Ready(self.0.take().map(Ok))
            }
        }

        let mut stream = super::parse_stream_async(Chunk(Some(CHUNK)));
        let mut context = Context::from_waker(Waker::noop());
        for delivered in 1..=3 {
            assert!(matches!(
                Pin::new(&mut stream).poll_next(&mut context),
                Poll::Ready(Some(Ok(_)))
            ));
            assert_eq!(stream.stream.delivered, delivered);
        }
        assert!(matches!(
            Pin::new(&mut stream).poll_next(&mut context),
            Poll::Ready(None)
        ));
        assert!(stream.into_source().0.is_none());
    }
}
