//! Publish revisable prefixes through the existing source owner, without another parser or pump.

use super::transport::Advance;
use super::values::{Capture, Cursor};
use super::{AzaJsonOwnedStreamItem, AzaJsonParsedStream, ValueStream};
use crate::outcome::{AzaJsonParseFailure, AzaJsonRecovery};
use crate::parse::{AzaJsonAsChunk, AzaJsonChunk};
use alloc::borrow::Cow;
use alloc::boxed::Box;

/// A revisable prefix or an ordinary completed result. A preview is never another root.
#[derive(Clone, Debug, PartialEq)]
pub enum AzaJsonPreviewEvent<T> {
    /// The requested terminal source account; revisable prefixes never increase its root count.
    Summary(super::AzaJsonStreamSummary),
    /// The current root's available content, with its own completion or refusal.
    Preview {
        /// The recognized root being updated.
        value_index: usize,
        /// Available recovery or its standing refusal, kept separate from completed results.
        // A preview has no finalized source span or terminal repair report.
        outcome: Result<
            AzaJsonRecovery<crate::AzaJsonDocument<'static>>,
            Box<AzaJsonParseFailure<'static>>,
        >,
    },
    /// An ordinary result, including source failures and their available recovery.
    Item(T),
}

/// Opt-in progress on an ordinary stream; dropping it releases the same source and parser.
pub struct AzaJsonPreviewed<S> {
    pub(super) inner: S,
    pub(super) progress: Progress,
}

/// Ready-to-render source streams; ordinary preview calls keep source text unmarked.
pub struct AzaJsonPreviewPreset {
    cut_suffix: &'static str,
    #[cfg(feature = "std")]
    pacing: super::AzaJsonStreamPacing,
}

/// Automatic partial delivery with `…` on unfinished strings, using the ordinary source driver.
pub const STREAMING_PREVIEW: AzaJsonPreviewPreset = AzaJsonPreviewPreset {
    cut_suffix: "…",
    #[cfg(feature = "std")]
    pacing: super::AzaJsonStreamPacing::UI,
};

/// Network previews retain unmarked text and coalesce intermediate publication.
pub const NETWORK_PREVIEW: AzaJsonPreviewPreset = AzaJsonPreviewPreset {
    cut_suffix: "",
    #[cfg(feature = "std")]
    pacing: super::AzaJsonStreamPacing::NETWORK,
};

impl AzaJsonPreviewPreset {
    /// Render pushed chunks with the same marker and delivery as source streams.
    pub fn stream_parser(&self) -> super::AzaJsonStreamParser<super::AzaJsonPreviews> {
        super::AzaJsonStreamParser(super::views::ViewedStream::new(self.stream())).with_previews()
    }

    fn stream(&self) -> ValueStream {
        // Presets change only the suffix; selector compilation has no caller job here.
        ValueStream::reading(Cow::Owned(crate::AzaJsonParser {
            cut_suffix: self.cut_suffix.into(),
            ..crate::AzaJsonParser::default()
        }))
    }
    /// Render a fallible source before its roots finish, without marker processing or polling.
    pub fn parse_stream<S, C, E>(&self, source: S) -> AzaJsonPreviewed<AzaJsonParsedStream<S, E>>
    where
        S: Iterator<Item = Result<C, E>>,
        C: AzaJsonAsChunk,
    {
        let stream = AzaJsonParsedStream::from_stream(source, self.stream()).with_previews();
        #[cfg(feature = "std")]
        let stream = stream.with_pacing(self.pacing);
        stream
    }

    /// Render an asynchronous source without choosing an executor or owning a second input pump.
    #[cfg(feature = "async")]
    pub fn parse_stream_async<S, C, E>(
        &self,
        source: S,
    ) -> AzaJsonPreviewed<super::AzaJsonParsedAsyncStream<S, E>>
    where
        S: futures_core::Stream<Item = Result<C, E>>,
        C: AzaJsonAsChunk,
    {
        let stream =
            super::AzaJsonParsedAsyncStream::from_stream(source, self.stream()).with_previews();
        #[cfg(feature = "std")]
        let stream = stream.with_pacing(self.pacing);
        stream
    }
}

pub(super) struct Progress {
    pub(super) start: usize,
    pub(super) end: usize,
    dirty: bool,
    #[cfg(not(feature = "std"))]
    units: usize,
    #[cfg(not(feature = "std"))]
    next_at: usize,
    #[cfg(feature = "std")]
    delivered_at: Option<std::time::Instant>,
    #[cfg(feature = "std")]
    pub(super) pacing: super::AzaJsonStreamPacing,
    #[cfg(feature = "std")]
    paused: bool,
    #[cfg(all(feature = "std", feature = "async"))]
    pub(super) waiting: bool,
}

impl Progress {
    // One cursor step serves push, sync-source and async-source delivery. None owns a second scan.
    pub(super) fn step<C: AzaJsonAsChunk>(
        &mut self,
        stream: &mut ValueStream,
        cursor: &mut Option<Cursor>,
        chunk: Option<&C>,
    ) -> Advance<super::AzaJsonStreamItem<'static>> {
        let Some(current) = cursor.as_mut() else {
            return Advance::Done;
        };
        if let Some(item) = current.advance_cooperatively(stream, Capture::Value) {
            self.completed();
            return Advance::Item(item);
        }
        if current.work_paused() {
            return Advance::Checkpoint { chunk_ended: false };
        }
        self.advanced();
        *cursor = chunk
            .filter(|chunk| !stream.is_closed() && self.start < chunk.as_input().len())
            .map(|chunk| Cursor::feed(stream, &self.slice(chunk)));
        Advance::Checkpoint {
            chunk_ended: cursor.is_none(),
        }
    }

    pub(super) fn enable(stream: &mut ValueStream) -> Self {
        stream.enable_views();
        Self {
            start: 0,
            end: 0,
            dirty: false,
            #[cfg(not(feature = "std"))]
            units: 0,
            #[cfg(not(feature = "std"))]
            next_at: 0,
            #[cfg(feature = "std")]
            delivered_at: None,
            #[cfg(feature = "std")]
            pacing: super::AzaJsonStreamPacing::default(),
            #[cfg(feature = "std")]
            paused: false,
            #[cfg(all(feature = "std", feature = "async"))]
            waiting: false,
        }
    }

    #[cfg(feature = "std")]
    pub(super) fn resume(&mut self) {
        // Time spent handling a delivered reading is not parser work or publication credit.
        if self.paused {
            self.delivered_at = Some(std::time::Instant::now());
            self.paused = false;
        }
    }

    #[cfg(all(feature = "std", feature = "async"))]
    pub(super) fn remaining(&self) -> Option<core::time::Duration> {
        self.dirty.then(|| {
            self.delivered_at.map_or(core::time::Duration::ZERO, |at| {
                self.pacing.publication.saturating_sub(at.elapsed())
            })
        })
    }

    pub(super) fn begin(&mut self) {
        self.start = 0;
        self.end = 0;
    }

    pub(super) fn completed(&mut self) {
        self.dirty = false;
        #[cfg(feature = "std")]
        {
            self.delivered_at = None;
            self.paused = false;
        }
        #[cfg(not(feature = "std"))]
        {
            self.units = 0;
            self.next_at = 0;
        }
    }

    pub(super) fn slice<'a, C: AzaJsonAsChunk + ?Sized>(&mut self, chunk: &'a C) -> Slice<'a> {
        let input = chunk.as_input();
        self.end = self.start.saturating_add(512).min(input.len());
        let value = self.input(input);
        Slice {
            value,
            final_slice: self.end == input.len() && chunk.final_slice(),
        }
    }

    pub(super) fn input<'a>(&self, input: AzaJsonChunk<'a>) -> AzaJsonChunk<'a> {
        // Text and bytes share byte coordinates; byte slices may end inside a UTF-8 sequence.
        match input {
            AzaJsonChunk::Text(text) => AzaJsonChunk::Bytes(&text.as_bytes()[self.start..self.end]),
            AzaJsonChunk::Bytes(bytes) => AzaJsonChunk::Bytes(&bytes[self.start..self.end]),
            AzaJsonChunk::Utf16(units) => AzaJsonChunk::Utf16(&units[self.start..self.end]),
        }
    }

    pub(super) fn advanced(&mut self) {
        #[cfg(not(feature = "std"))]
        {
            self.units = self.units.saturating_add(self.end - self.start);
        }
        self.dirty |= self.end != self.start;
        self.start = self.end;
    }

    pub(super) fn preview<T>(
        &mut self,
        stream: &mut ValueStream,
        flush: bool,
    ) -> Option<AzaJsonPreviewEvent<T>> {
        if !self.dirty {
            return None;
        }
        #[cfg(feature = "std")]
        let due = self
            .delivered_at
            .is_none_or(|at| at.elapsed() >= self.pacing.publication);
        // Without a host clock, geometrically spaced checkpoints bound repeated owned copying.
        #[cfg(not(feature = "std"))]
        let due = self.units >= self.next_at;
        // A closed candidate is available now; source lookahead must not hide that completion.
        if !flush && !due && !stream.holds_root() {
            return None;
        }
        self.dirty = false;
        // A closed candidate still held for lookahead is visible but not delivered as a root yet.
        let (value, completion) = stream.open_reading()?;
        let outcome = if let Some(failure) = stream.standing() {
            let recovered = Some(AzaJsonRecovery { value, completion });
            Err(Box::new(failure.clone().with_recovered(recovered)))
        } else {
            Ok(AzaJsonRecovery { value, completion })
        };
        #[cfg(feature = "std")]
        {
            self.delivered_at = Some(std::time::Instant::now());
            self.paused = true;
        }
        #[cfg(not(feature = "std"))]
        {
            self.next_at = self.units.saturating_mul(2).max(512);
        }
        Some(AzaJsonPreviewEvent::Preview {
            value_index: stream.delivered,
            outcome,
        })
    }
}

pub(super) struct Slice<'a> {
    value: AzaJsonChunk<'a>,
    final_slice: bool,
}
impl AzaJsonAsChunk for Slice<'_> {
    fn as_input(&self) -> AzaJsonChunk<'_> {
        self.value
    }
    fn final_slice(&self) -> bool {
        self.final_slice
    }
}

impl<S: Iterator, E> AzaJsonParsedStream<S, E> {
    /// Deliver incomplete nodes automatically, preserving source text unless a suffix is configured.
    #[must_use]
    pub fn with_previews(mut self) -> AzaJsonPreviewed<Self> {
        let progress = Progress::enable(&mut self.stream);
        AzaJsonPreviewed {
            inner: self,
            progress,
        }
    }
}

impl<S: Iterator, E> AzaJsonPreviewed<AzaJsonParsedStream<S, E>> {
    /// Stops here and returns what was recovered of the value still arriving, read as it stands and
    /// not as if the input had ended. Dropping the stream instead loses it.
    pub fn cancel(mut self) -> crate::AzaJsonCancelled<'static> {
        self.inner.stream.stop_active(false)
    }
}

impl<S, C, E> Iterator for AzaJsonPreviewed<AzaJsonParsedStream<S, E>>
where
    S: Iterator<Item = Result<C, E>>,
    C: AzaJsonAsChunk,
{
    type Item = AzaJsonPreviewEvent<AzaJsonOwnedStreamItem<E>>;
    fn next(&mut self) -> Option<Self::Item> {
        #[cfg(feature = "std")]
        self.progress.resume();
        loop {
            match self.inner.advance_with(&mut self.progress) {
                Advance::Item(item) => return Some(AzaJsonPreviewEvent::Item(item)),
                Advance::Done => return None,
                Advance::Checkpoint { chunk_ended } => {
                    // A synchronous next() may block; publish received data before invoking it.
                    if let Some(item) = self.progress.preview(&mut self.inner.stream, chunk_ended) {
                        return Some(item);
                    }
                }
            }
        }
    }
}
