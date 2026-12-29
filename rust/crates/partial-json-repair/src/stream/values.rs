//! Advance a manual value stream only when its caller requests another result.
//!
//! Detach each result before yielding so dropping a drain can release its source immediately.
//! The held text keeps the read's progress between pulls.

use super::{AzaJsonStreamItem, EndState, ValueStream};
use crate::outcome::AzaJsonParseFailure;
use crate::parse::{AzaJsonAsChunk, bare};

/// A drain owns the mutable stream borrow; abandoning it cannot replay unread input.
pub(super) struct Drain<'a> {
    pub(super) stream: &'a mut ValueStream,
    cursor: Cursor,
}

/// Capture only the selected output mode before its reader releases the input borrow.
pub(super) enum Capture<'a> {
    Value,
    Matches {
        values: &'a mut crate::parse::StreamMatches,
        /// The finished root's cut, as each of its matches reads it. Left empty for matches an
        /// open root delivers early: those closed before any cut.
        cuts: &'a mut Option<crate::parse::MatchCuts>,
        report: &'a mut crate::outcome::Report<'static>,
    },
    Fragments {
        items: &'a mut super::fragments::Pieces,
    },
}

impl Capture<'_> {
    /// Hands over a value read whole and what the caller selects of it, or only a part of that when
    /// the value goes on.
    fn take(&mut self, read: crate::parse::Arrival) -> Option<AzaJsonStreamItem<'static>> {
        match self {
            Capture::Value => {}
            Capture::Matches {
                values,
                cuts,
                report,
            } => {
                **cuts = read.item.as_ref().map(crate::parse::MatchCuts::of_item);
                **report = match &read.item {
                    Some(Ok(value)) => value.diagnostics.clone(),
                    Some(Err(failed)) => failed.diagnostics.clone(),
                    None => read.report,
                };
                **values = read.matches;
            }
            Capture::Fragments { items } => items.arrive(read.fragments),
        }
        read.item
    }
}

/// Keep drain progress separate from its borrow so an owning transport can retain it between pulls.
pub(super) struct Cursor {
    ending: bool,
    finished: bool,
    work_paused: bool,
    /// Read at `feed` with nothing pending: the first pull finishes at once. Kept apart from
    /// `finished` because dropping an unpulled drain still closes the stream (its contract).
    idle: bool,
}

impl Cursor {
    #[cfg(feature = "boundary")]
    pub(super) fn finished(&self) -> bool {
        self.finished
    }

    pub(super) fn feed<C: AzaJsonAsChunk + ?Sized>(stream: &mut ValueStream, chunk: &C) -> Self {
        // A stream that takes no input has something to say, or is closed.
        Self::fed(super::held::feed(
            stream,
            chunk.as_input(),
            chunk.final_slice(),
        ))
    }

    /// A drain over a chunk that is taken in; `idle` when nothing can come of it yet, so its first
    /// pull ends at once.
    pub(super) fn fed(idle: bool) -> Self {
        Self {
            ending: false,
            finished: false,
            work_paused: false,
            idle,
        }
    }

    /// Over what a chunk completed that was already taken in.
    pub(super) fn queued() -> Self {
        Self::fed(false)
    }

    /// Its caller pulls no more. Abandoning an unfinished drain closes the stream.
    pub(super) fn leave(&self, stream: &mut ValueStream) {
        if !self.finished {
            close(stream, EndState::Abandoned);
        }
    }

    pub(super) fn end() -> Self {
        Self {
            ending: true,
            ..Self::fed(false)
        }
    }
}

impl Iterator for Drain<'_> {
    type Item = AzaJsonStreamItem<'static>;

    fn next(&mut self) -> Option<Self::Item> {
        self.advance(Capture::Value)
    }
}

impl Drain<'_> {
    /// The output wrapper can still hold events after input scanning settled.
    pub(super) fn abandon(&mut self) {
        close(self.stream, EndState::Abandoned);
    }

    pub(super) fn advance(&mut self, capture: Capture<'_>) -> Option<AzaJsonStreamItem<'static>> {
        self.cursor.advance(self.stream, capture)
    }

    /// Whether the chunk gave nothing, which finishes the drain. Asked before anything is set up to
    /// capture what a pull gives: nearly every token of a reply gives nothing.
    #[inline]
    pub(super) fn gave_nothing(&mut self) -> bool {
        self.cursor.finished |= self.cursor.idle;
        self.cursor.idle
    }
}

impl Drain<'_> {
    /// The one synchronous feed every stream kind takes (values, views, fragments, selected,
    /// summaries). Its pulls read the chunk, so a drain dropped unpulled reads nothing.
    pub(super) fn feed<C: AzaJsonAsChunk>(stream: &mut ValueStream, chunk: C) -> Drain<'_> {
        let cursor = Cursor::feed(stream, &chunk);
        Drain { stream, cursor }
    }

    /// Over a chunk already taken in ([`Cursor::fed`]).
    pub(super) fn fed(stream: &mut ValueStream, idle: bool) -> Drain<'_> {
        Drain {
            stream,
            cursor: Cursor::fed(idle),
        }
    }

    pub(super) fn end(stream: &mut ValueStream) -> Drain<'_> {
        Drain {
            stream,
            cursor: Cursor::end(),
        }
    }
}

impl Cursor {
    /// Move matches out before suspending their reader; whole-value delivery requests no matches.
    pub(super) fn advance(
        &mut self,
        stream: &mut ValueStream,
        capture: Capture<'_>,
    ) -> Option<AzaJsonStreamItem<'static>> {
        self.advance_with::<false>(stream, capture)
    }

    #[cfg(feature = "preview")]
    pub(super) fn advance_cooperatively(
        &mut self,
        stream: &mut ValueStream,
        capture: Capture<'_>,
    ) -> Option<AzaJsonStreamItem<'static>> {
        self.advance_with::<true>(stream, capture)
    }

    #[cfg(any(feature = "async", feature = "preview"))]
    pub(super) fn work_paused(&self) -> bool {
        self.work_paused
    }

    pub(super) fn advance_with<const COOPERATIVE: bool>(
        &mut self,
        stream: &mut ValueStream,
        mut capture: Capture<'_>,
    ) -> Option<AzaJsonStreamItem<'static>> {
        if self.finished {
            return None;
        }
        if self.idle {
            self.finished = true;
            return None;
        }
        if stream.is_closed() {
            self.finished = true;
            return Some(Err(bare(
                AzaJsonParseFailure::StreamClosed,
                stream.parser.diagnostics,
            )));
        }
        if let Some(failure) = stream.invalid.take() {
            let failure = failure.with_recovered(None);
            // Settings are refused before the input is looked at: source adapters start this cursor
            // before their first pull, and manual feeds never inspect the refused chunk.
            self.finished = true;
            close(stream, EndState::Stopped);
            return Some(Err(bare(failure, stream.parser.diagnostics)));
        }
        use super::held::Next;
        self.work_paused = false;
        let work = if COOPERATIVE {
            crate::parse::WORK_SLICE
        } else {
            usize::MAX
        };
        match super::held::next(stream, self.ending, work) {
            Next::Item(read) => {
                let more = read.more;
                let item = capture.take(read)?;
                // An input without a value answers once, and delivers none.
                let none = matches!(&item, Err(failed) if matches!(failed.failure,
                    AzaJsonParseFailure::NoJsonFound | AzaJsonParseFailure::NoMatch { .. }));
                stream.delivered += usize::from(!none) + more;
                if stream.held.as_ref().is_some_and(|held| held.stopped()) {
                    self.finished = true;
                    close(stream, EndState::Stopped);
                }
                Some(item)
            }
            Next::Paused => {
                self.work_paused = true;
                None
            }
            Next::Nothing => {
                self.finished = true;
                if self.ending {
                    close(stream, EndState::Complete);
                }
                None
            }
        }
    }
}

pub(super) fn close(stream: &mut ValueStream, reason: EndState) {
    if !stream.is_closed() {
        stream.end_state = reason;
    }
    stream.invalid = None;
    #[cfg_attr(
        not(feature = "report"),
        expect(unused_variables, reason = "only its cost is told")
    )]
    if let Some(held) = stream.held.take() {
        #[cfg(feature = "report")]
        {
            stream.metrics = held.into_metrics();
        }
    }
}

impl Drop for Drain<'_> {
    fn drop(&mut self) {
        self.cursor.leave(self.stream);
    }
}

impl ValueStream {
    /// Yield owned values as requested; abandoning an unfinished drain closes the stream. Only
    /// tests feed recovery's stream directly: public streams feed it through their own drains.
    #[cfg(test)]
    pub fn feed<'a, C: AzaJsonAsChunk + 'a>(
        &'a mut self,
        chunk: C,
    ) -> impl Iterator<Item = AzaJsonStreamItem<'static>> + 'a {
        Drain::feed(self, chunk)
    }

    /// Recover the unfinished tail once, closing the stream when this drain finishes or is dropped.
    pub fn end(&mut self) -> impl Iterator<Item = AzaJsonStreamItem<'static>> + '_ {
        Drain::end(self)
    }
}

#[cfg(test)]
mod tests {
    use super::{Drain, ValueStream};
    use crate::outcome::AzaJsonParseFailure;
    use crate::stream::EndState;

    /// Bytes the stream retains.
    fn retained(stream: &ValueStream) -> usize {
        stream.held.as_ref().map_or(0, |held| held.held_bytes())
    }

    #[test]
    fn completion_retains_its_cause_after_storage_release_and_repeated_calls() {
        let mut complete = ValueStream::default();
        complete.feed("{}").for_each(drop);
        complete.end().for_each(drop);
        assert_eq!(complete.end_state, EndState::Complete);
        complete.end().for_each(drop);
        assert_eq!(complete.end_state, EndState::Complete);

        let mut abandoned = ValueStream::default();
        drop(abandoned.feed("{} {}"));
        assert_eq!(abandoned.end_state, EndState::Abandoned);
        abandoned.end().for_each(drop);
        assert_eq!(abandoned.end_state, EndState::Abandoned);

        let mut refused = ValueStream::new(crate::AzaJsonParser {
            recover: crate::AzaJsonParser::default()
                .recover
                .without(crate::report::AzaJsonSwitchableRepair::UnquotedKey),
            max_errors: core::num::NonZeroUsize::new(1).expect("positive bound"),
            ..crate::AzaJsonParser::default()
        });
        // A stop reached while feeding survives the later `end()`.
        refused.feed("{a:1} {}").for_each(drop);
        assert_eq!(refused.end_state, EndState::Stopped);
        refused.end().for_each(drop);
        assert_eq!(refused.end_state, EndState::Stopped);
    }

    #[test]
    fn completed_roots_release_their_input_and_only_unfinished_input_stays() {
        let mut stream = ValueStream::default();
        let input = alloc::format!("{{\"text\":\"{}\"}} {{\"next\":2}} ", "x".repeat(8192));
        let mut drain = Drain::feed(&mut stream, input);
        assert!(drain.next().expect("first root").is_ok());
        assert!(drain.next().expect("second root").is_ok());
        assert!(drain.next().is_none());
        drop(drain);
        // What stands right before the cursor stays: it tells whether a line begins there.
        let before = retained(&stream);
        assert!(before < 512, "{before} bytes of delivered values stay");

        let tail = "{\"next\":";
        stream.feed(tail).for_each(drop);
        assert_eq!(retained(&stream), before + tail.len());
        stream.feed("3").for_each(drop);
        assert_eq!(retained(&stream), before + tail.len() + 1);
        assert!(stream.feed("} ").next().expect("continued root").is_ok());
    }

    #[test]
    fn abandoned_drains_do_not_scan_unrequested_roots_or_retain_input() {
        for pulls in [0, 1] {
            let mut stream = ValueStream::default();
            let mut drain = stream.feed(r#"{"a":"kept"} {"b":"unrequested"}"#);
            let held = (pulls == 1).then(|| drain.next().expect("first root").expect("valid"));
            drop(drain);
            assert_eq!(stream.delivered, pulls);
            assert_eq!(retained(&stream), 0);
            assert!(
                matches!(stream.end().next(), Some(Err(failed)) if failed.failure == AzaJsonParseFailure::StreamClosed)
            );
            if let Some(held) = held {
                assert_eq!(
                    held.value,
                    crate::parse(r#"{"a":"kept"}"#).expect("expected").value
                );
            }
        }
    }
}
