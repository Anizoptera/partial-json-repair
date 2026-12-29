//! Choose source stepping at the call site so ordinary sources never reference preview work.

use super::transport::Advance;
use super::values::{Capture, Cursor};
use super::{AzaJsonStreamItem, ValueStream};
use crate::parse::AzaJsonAsChunk;

pub(super) trait Driver {
    const RETAIN_CHUNK: bool;
    fn feed<C: AzaJsonAsChunk>(&mut self, stream: &mut ValueStream, chunk: &C) -> Cursor;
    fn step<C: AzaJsonAsChunk>(
        &mut self,
        stream: &mut ValueStream,
        cursor: &mut Option<Cursor>,
        chunk: Option<&C>,
    ) -> Advance<AzaJsonStreamItem<'static>>;
}

pub(super) struct Values<const COOPERATIVE: bool>;

impl<const COOPERATIVE: bool> Driver for Values<COOPERATIVE> {
    const RETAIN_CHUNK: bool = false;

    fn feed<C: AzaJsonAsChunk>(&mut self, stream: &mut ValueStream, chunk: &C) -> Cursor {
        Cursor::feed(stream, chunk)
    }

    fn step<C: AzaJsonAsChunk>(
        &mut self,
        stream: &mut ValueStream,
        cursor: &mut Option<Cursor>,
        _: Option<&C>,
    ) -> Advance<AzaJsonStreamItem<'static>> {
        let Some(current) = cursor.as_mut() else {
            return Advance::Done;
        };
        if let Some(item) = current.advance_with::<COOPERATIVE>(stream, Capture::Value) {
            return Advance::Item(item);
        }
        // Keep the same chunk and reader until work finishes; a pause asks for no input.
        #[cfg(any(feature = "async", feature = "preview"))]
        if current.work_paused() {
            return Advance::Checkpoint { chunk_ended: false };
        }
        *cursor = None;
        Advance::Done
    }
}

#[cfg(feature = "preview")]
impl Driver for super::preview::Progress {
    // A preview scans one source chunk in slices, including after the current cursor settles.
    const RETAIN_CHUNK: bool = true;

    fn feed<C: AzaJsonAsChunk>(&mut self, stream: &mut ValueStream, chunk: &C) -> Cursor {
        self.begin();
        Cursor::feed(stream, &self.slice(chunk))
    }

    fn step<C: AzaJsonAsChunk>(
        &mut self,
        stream: &mut ValueStream,
        cursor: &mut Option<Cursor>,
        chunk: Option<&C>,
    ) -> Advance<AzaJsonStreamItem<'static>> {
        self.step(stream, cursor, chunk)
    }
}
