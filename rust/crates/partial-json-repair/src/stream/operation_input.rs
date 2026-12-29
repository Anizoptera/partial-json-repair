//! Own active input independently of the value or selected-view state observing its reader.

use super::values::{Capture, Cursor};
#[cfg(feature = "select")]
use super::{AzaJsonFragmentStreamItem, fragments::flowed};
use super::{AzaJsonStreamItem, EndState, ValueStream};
use crate::AzaJsonAsChunk;

#[derive(Default)]
pub(super) struct InputCursor {
    cursor: Option<Cursor>,
}

impl InputCursor {
    /// The stream copies the chunk, so the caller keeps it; a busy or closed stream hands it back.
    pub(super) fn feed<C: AzaJsonAsChunk>(
        &mut self,
        stream: &mut ValueStream,
        chunk: C,
    ) -> Result<(), C> {
        if self.cursor.is_some() || stream.is_closed() {
            return Err(chunk);
        }
        self.cursor = Some(Cursor::feed(stream, &chunk));
        Ok(())
    }

    /// [`Self::feed`] for fragments: more of the open one comes at once, its text copied, since a
    /// foreign caller pulls it later.
    #[cfg(feature = "select")]
    pub(super) fn feed_fragments<C: AzaJsonAsChunk>(
        &mut self,
        stream: &mut ValueStream,
        chunk: C,
    ) -> Result<Option<AzaJsonFragmentStreamItem<'static>>, C> {
        use super::held::{Fed, feed_selected, lend};
        if self.cursor.is_some() || stream.is_closed() {
            return Err(chunk);
        }
        let (idle, piece) = match feed_selected(stream, chunk.as_input(), chunk.final_slice()) {
            Fed::Read { idle } => (idle, None),
            Fed::Found => {
                if let Some(held) = &mut stream.held {
                    held.queue_found(&stream.parser);
                }
                (false, None)
            }
            Fed::Flowed(piece) => (
                true,
                stream.held.as_deref().and_then(|held| lend(held, piece)),
            ),
        };
        self.cursor = Some(Cursor::fed(idle));
        Ok(piece.map(|piece| flowed(piece.into_owned())))
    }

    pub(super) fn end(&mut self, stream: &ValueStream) -> bool {
        if self.cursor.is_some() || stream.is_closed() {
            return false;
        }
        self.cursor = Some(Cursor::end());
        true
    }

    pub(super) fn advance(
        &mut self,
        stream: &mut ValueStream,
        capture: Capture<'_>,
    ) -> Option<AzaJsonStreamItem<'static>> {
        let cursor = self.cursor.as_mut()?;
        let item = cursor.advance(stream, capture);
        if cursor.finished() {
            self.cursor = None;
        }
        item
    }

    pub(super) fn stop(&mut self, stream: &mut ValueStream) -> crate::AzaJsonCancelled<'static> {
        // Resume only the consumed prefix; EOF or another pull would invent work after a stop.
        let stopped = stream.stop_active(self.cursor.is_none());
        self.cursor = None;
        stopped
    }

    pub(super) fn close(&mut self, stream: &mut ValueStream) {
        self.cursor = None;
        super::values::close(stream, EndState::Abandoned);
    }
}
