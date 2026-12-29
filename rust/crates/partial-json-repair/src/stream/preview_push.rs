//! Feed callbacks share the source drivers' bounded cursor and keep no second result queue.

use super::preview::Progress;
use super::transport::Advance;
use super::values::Cursor;
use super::{
    AzaJsonPreviewEvent, AzaJsonStreamItem, AzaJsonStreamMode, AzaJsonStreamParser, AzaJsonValues,
    ValueStream, sealed,
};
use crate::parse::{AzaJsonAsChunk, AzaJsonChunk};

/// Whole results and revisable prefixes, delivered while a manual feed is consumed.
pub struct AzaJsonPreviews {
    pub(super) stream: ValueStream,
    progress: Progress,
}

impl sealed::Sealed for AzaJsonPreviews {}
impl AzaJsonStreamMode for AzaJsonPreviews {
    type State = Self;
}
impl sealed::Close for AzaJsonPreviews {
    fn close(&mut self) {
        self.stream.close();
    }
}

impl AzaJsonStreamParser<AzaJsonValues> {
    /// Deliver available prefixes through each ordinary feed, without snapshot polling.
    #[must_use]
    pub fn with_previews(self) -> AzaJsonStreamParser<AzaJsonPreviews> {
        let mut stream = self.0.into_stream();
        let progress = Progress::enable(&mut stream);
        AzaJsonStreamParser(AzaJsonPreviews { stream, progress })
    }
}

impl AzaJsonStreamParser<AzaJsonPreviews> {
    /// Scan on demand, flushing received progress before this chunk's drain finishes.
    pub fn feed<'a, C: AzaJsonAsChunk + 'a>(
        &'a mut self,
        chunk: C,
    ) -> impl Iterator<Item = AzaJsonPreviewEvent<AzaJsonStreamItem<'static>>> + 'a {
        PreviewDrain::feed(&mut self.0, chunk)
    }

    /// Finish recovery; only ordinary items count as completed root delivery.
    pub fn end(
        &mut self,
    ) -> impl Iterator<Item = AzaJsonPreviewEvent<AzaJsonStreamItem<'static>>> + '_ {
        PreviewDrain::<AzaJsonChunk<'static>>::end(&mut self.0)
    }
}

pub(super) struct PreviewDrain<'a, C: AzaJsonAsChunk> {
    pub(super) state: &'a mut AzaJsonPreviews,
    cursor: Option<Cursor>,
    chunk: Option<C>,
}

impl<'a, C: AzaJsonAsChunk> PreviewDrain<'a, C> {
    pub(super) fn feed(state: &'a mut AzaJsonPreviews, chunk: C) -> Self {
        state.progress.begin();
        if state.stream.invalid.is_some() {
            // Slicing calls the caller's input adapter. Reject settings before that call, just as
            // an ordinary feed and a source driver do; the terminal cursor owns the failure.
            return Self {
                state,
                cursor: Some(Cursor::end()),
                chunk: None,
            };
        }
        let cursor = Cursor::feed(&mut state.stream, &state.progress.slice(&chunk));
        Self {
            state,
            cursor: Some(cursor),
            chunk: Some(chunk),
        }
    }

    pub(super) fn end(state: &'a mut AzaJsonPreviews) -> Self {
        state.progress.begin();
        Self {
            state,
            cursor: Some(Cursor::end()),
            chunk: None,
        }
    }
}

impl<C: AzaJsonAsChunk> Iterator for PreviewDrain<'_, C> {
    type Item = AzaJsonPreviewEvent<AzaJsonStreamItem<'static>>;
    fn next(&mut self) -> Option<Self::Item> {
        loop {
            match self.state.progress.step(
                &mut self.state.stream,
                &mut self.cursor,
                self.chunk.as_ref(),
            ) {
                Advance::Item(item) => return Some(AzaJsonPreviewEvent::Item(item)),
                Advance::Done => return None,
                Advance::Checkpoint { chunk_ended } => {
                    if chunk_ended {
                        self.chunk = None;
                    }
                    if let Some(item) = self
                        .state
                        .progress
                        .preview(&mut self.state.stream, chunk_ended)
                    {
                        return Some(item);
                    }
                }
            }
        }
    }
}

impl<C: AzaJsonAsChunk> Drop for PreviewDrain<'_, C> {
    fn drop(&mut self) {
        // No later feed may replay an unread suffix of a caller-owned chunk.
        if self.cursor.is_some() {
            self.state.stream.close();
        }
    }
}
