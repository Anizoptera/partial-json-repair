//! Deliver one root's scalar events before requesting work on the next root.

use super::values::{Capture, Drain, close};
use super::{Account, AzaJsonFragmentStreamItem, EndState, FragmentStream, ValueStream};
use crate::outcome::AzaJsonFailed;
#[cfg(feature = "select")]
use crate::outcome::{AzaJsonFragment, AzaJsonSuccess};
use crate::parse::AzaJsonAsChunk;
use alloc::boxed::Box;
use alloc::collections::VecDeque;
use alloc::vec::Vec;

/// What a chunk gives.
pub(super) enum FragmentDrain<'a> {
    Read(ReadFragments<'a>),
    #[cfg(feature = "select")]
    Lent(LentFragment<'a>),
    #[cfg(feature = "select")]
    Found(LentFragments<'a>),
}

/// Keep undelivered events with the drain so abandoning it releases both events and source.
pub(super) struct ReadFragments<'a> {
    roots: Drain<'a>,
    cursor: FragmentCursor,
}

/// A chunk gave no more than one piece of the open string, lent from the stream's own text. Nothing
/// is left to read, so the drain needs the stream for no more than its end state.
#[cfg(feature = "select")]
pub(super) struct LentFragment<'a> {
    held: Option<&'a super::held::HeldText>,
    /// Where the piece stands. The piece itself is written once, for the caller who pulls it.
    place: Option<crate::yy::recover::Flowed>,
    finished: bool,
    end_state: &'a mut EndState,
    delivered: usize,
}

/// All a chunk gave stands in text the stream holds, from which each piece is written and lent when it
/// is pulled.
#[cfg(feature = "select")]
pub(super) struct LentFragments<'a> {
    held: Option<&'a super::held::HeldText>,
    next: usize,
    finished: bool,
    end_state: &'a mut EndState,
    delivered: &'a mut usize,
}

#[cfg(feature = "select")]
impl<'a> LentFragments<'a> {
    #[inline(never)]
    fn next(&mut self) -> Option<AzaJsonFragmentStreamItem<'a>> {
        use crate::yy::recover::Taken;
        loop {
            let found = self.held.and_then(|held| held.lend_found(self.next));
            self.next += 1;
            match found {
                Some(Taken::Item(item)) => return Some(item),
                Some(Taken::ValueEnded) => *self.delivered += 1,
                None => {
                    self.finished = true;
                    return None;
                }
            }
        }
    }
}

/// Events not handed over yet. Most feeds of a long string give one, which takes no list.
#[derive(Default)]
pub(super) struct Pieces {
    first: Option<AzaJsonFragmentStreamItem<'static>>,
    rest: VecDeque<AzaJsonFragmentStreamItem<'static>>,
}

impl Pieces {
    fn is_empty(&self) -> bool {
        self.first.is_none() && self.rest.is_empty()
    }

    fn pop(&mut self) -> Option<AzaJsonFragmentStreamItem<'static>> {
        self.first.take().or_else(|| self.rest.pop_front())
    }
}

impl Pieces {
    /// Takes over all of a read at once: the pieces are large, so their list stays the one it is.
    pub(super) fn arrive(&mut self, mut items: Vec<AzaJsonFragmentStreamItem<'static>>) {
        if self.is_empty() && items.len() == 1 {
            self.first = items.pop();
        } else if self.rest.is_empty() {
            self.rest = items.into();
        } else {
            self.rest.extend(items);
        }
    }
}

impl Extend<AzaJsonFragmentStreamItem<'static>> for Pieces {
    fn extend<I: IntoIterator<Item = AzaJsonFragmentStreamItem<'static>>>(&mut self, items: I) {
        let mut items = items.into_iter();
        if self.is_empty() {
            self.first = items.next();
        }
        self.rest.extend(items);
    }
}

// Borrowed drains and foreign owners share one delivery state and failure projection.
#[derive(Default)]
pub(super) struct FragmentCursor {
    pending: Pieces,
    finished: bool,
}

impl<'a> ReadFragments<'a> {
    fn new(roots: Drain<'a>) -> Self {
        Self {
            roots,
            cursor: FragmentCursor::default(),
        }
    }

    pub(super) fn end(stream: &'a mut ValueStream) -> Self {
        release_abandoned(stream);
        Self::new(Drain::end(stream))
    }

    pub(super) fn account(&self) -> Account {
        self.roots.stream.account()
    }
}

impl<'a> FragmentDrain<'a> {
    pub(super) fn feed<C: AzaJsonAsChunk>(stream: &'a mut ValueStream, chunk: &C) -> Self {
        release_abandoned(stream);
        #[cfg(feature = "select")]
        {
            use super::held::{Fed, feed_selected};
            match feed_selected(stream, chunk.as_input(), chunk.final_slice()) {
                Fed::Found => Self::Found(LentFragments {
                    held: stream.held.as_deref(),
                    next: 0,
                    finished: false,
                    end_state: &mut stream.end_state,
                    delivered: &mut stream.delivered,
                }),
                Fed::Read { idle } => Self::Read(ReadFragments::new(Drain::fed(stream, idle))),
                Fed::Flowed(flowed) => Self::Lent(LentFragment {
                    held: stream.held.as_deref(),
                    place: Some(flowed),
                    finished: false,
                    end_state: &mut stream.end_state,
                    delivered: stream.delivered,
                }),
            }
        }
        #[cfg(not(feature = "select"))]
        Self::Read(ReadFragments::new(Drain::feed(stream, chunk)))
    }

    pub(super) fn account(&self) -> Account {
        match self {
            Self::Read(read) => read.account(),
            #[cfg(feature = "select")]
            Self::Lent(lent) => Account {
                roots: lent.delivered,
                end_state: *lent.end_state,
            },
            #[cfg(feature = "select")]
            Self::Found(found) => Account {
                roots: *found.delivered,
                end_state: *found.end_state,
            },
        }
    }
}

/// A drain that lent the text could not let go of it when it was abandoned.
fn release_abandoned(stream: &mut ValueStream) {
    if stream.is_closed() {
        close(stream, EndState::Abandoned);
    }
}

/// A piece found without a read, as the read hands it out.
#[cfg(feature = "select")]
pub(crate) fn flowed(piece: AzaJsonFragment<'_>) -> AzaJsonFragmentStreamItem<'_> {
    Ok(AzaJsonSuccess {
        value: piece,
        completion: None,
        span: None,
        more: false,
        diagnostics: None,
    })
}

impl Iterator for ReadFragments<'_> {
    type Item = AzaJsonFragmentStreamItem<'static>;

    fn next(&mut self) -> Option<Self::Item> {
        if self.roots.gave_nothing() {
            self.cursor.finished = true;
            return None;
        }
        self.cursor.next(|capture| self.roots.advance(capture))
    }
}

impl<'a> Iterator for FragmentDrain<'a> {
    type Item = AzaJsonFragmentStreamItem<'a>;

    fn next(&mut self) -> Option<Self::Item> {
        match self {
            Self::Read(read) => read.next(),
            #[cfg(feature = "select")]
            Self::Lent(lent) => {
                let Some(place) = lent.place.take() else {
                    lent.finished = true;
                    return None;
                };
                let piece = lent.held.and_then(|held| super::held::lend(held, place));
                lent.finished |= piece.is_none();
                piece.map(flowed)
            }
            #[cfg(feature = "select")]
            Self::Found(found) => found.next(),
        }
    }
}

impl FragmentCursor {
    /// Hands out a piece a feed found before anything else.
    #[cfg(all(feature = "boundary", feature = "select"))]
    pub(super) fn holding(piece: Option<AzaJsonFragmentStreamItem<'static>>) -> Self {
        let mut cursor = Self::default();
        cursor.pending.extend(piece);
        cursor
    }

    #[cfg(feature = "boundary")]
    pub(super) fn has_pending(&self) -> bool {
        !self.pending.is_empty()
    }

    pub(super) fn next(
        &mut self,
        mut advance: impl FnMut(Capture<'_>) -> Option<super::AzaJsonStreamItem<'static>>,
    ) -> Option<AzaJsonFragmentStreamItem<'static>> {
        if self.finished {
            return None;
        }
        loop {
            if let Some(item) = self.pending.pop() {
                return Some(item);
            }
            let root = advance(Capture::Fragments {
                items: &mut self.pending,
            });
            let finished = root.is_none();
            if let Some(Err(failed)) = root {
                self.pending.extend([Err(Box::new(AzaJsonFailed {
                    failure: failed
                        .failure
                        .map_recovered(|_| Vec::new())
                        .after_eager_delivery(),
                    diagnostics: failed.diagnostics,
                }))]);
            }
            if finished && self.pending.is_empty() {
                self.finished = true;
                return None;
            }
        }
    }
}

impl Drop for ReadFragments<'_> {
    fn drop(&mut self) {
        // Exhausted input does not settle an output iterator the caller has not finished.
        if !self.cursor.finished {
            self.roots.abandon();
        }
    }
}

#[cfg(feature = "select")]
impl Drop for LentFragments<'_> {
    fn drop(&mut self) {
        if !self.finished {
            *self.end_state = EndState::Abandoned;
        }
    }
}

#[cfg(feature = "select")]
impl Drop for LentFragment<'_> {
    fn drop(&mut self) {
        if !self.finished {
            *self.end_state = EndState::Abandoned;
        }
    }
}

impl FragmentStream {
    /// Yield scalar events without scanning a later root ahead of demand. The text of one may be lent
    /// from what the stream holds.
    /// Abandoning the drain closes the parser and releases its source and undelivered events.
    pub fn feed<'a, C: AzaJsonAsChunk>(
        &'a mut self,
        chunk: C,
    ) -> impl Iterator<Item = AzaJsonFragmentStreamItem<'a>> {
        FragmentDrain::feed(&mut self.stream, &chunk)
    }

    /// Recover the unfinished tail once; finishing or abandoning its drain closes the parser.
    pub fn end(&mut self) -> impl Iterator<Item = AzaJsonFragmentStreamItem<'static>> + '_ {
        ReadFragments::end(&mut self.stream)
    }
}

#[cfg(all(test, feature = "select"))]
mod tests {
    use crate::{AzaJsonFragment, AzaJsonParseFailure, AzaJsonParser, AzaJsonPathSegment};
    use alloc::vec;

    type Item<'a> = crate::AzaJsonFragmentStreamItem<'a>;

    fn kept(item: Item<'_>) -> Item<'static> {
        item.map(|piece| piece.map(|value| value.into_owned()))
    }

    /// Text that came inside an open string is lent, and a drain left early closes the stream as any
    /// other does.
    #[test]
    fn more_of_an_open_string_is_lent_and_leaving_it_closes_the_stream() {
        use crate::AzaJsonString::Text;
        use alloc::borrow::Cow;
        let parser = AzaJsonParser::default()
            .select(vec![vec![AzaJsonPathSegment::Key("msg".into())]])
            .expect("selector")
            .fragments()
            .expect("decoded fragments");
        for (more, want) in [("more", "more"), ("a\\nb", "a\nb")] {
            for pulls in 0..=2 {
                let mut stream = parser.stream_parser();
                stream.feed("{\"msg\":\"text").for_each(drop);
                let mut drain = stream.feed(more);
                for pull in 0..pulls {
                    let piece = drain.next().map(|item| item.expect("a piece").value);
                    if pull > 0 {
                        assert_eq!(piece, None);
                        continue;
                    }
                    let Some(AzaJsonFragment::Data { id: 0, text }) = piece else {
                        panic!("{piece:?}");
                    };
                    assert_eq!(text.as_str(), Some(want));
                    assert!(matches!(text, Text(Cow::Borrowed(_))));
                }
                drop(drain);
                let left = pulls < 2;
                assert_eq!(stream.0.stream.is_closed(), left);
                let mut end = stream.end();
                let first = end.next().expect("an end");
                let closed = matches!(&first, Err(failed) if failed.failure == AzaJsonParseFailure::StreamClosed);
                assert_eq!(closed, left, "{first:?}");
                drop(end);
                assert!(stream.0.stream.held.is_none(), "the text is released");
            }
        }
    }

    #[test]
    fn pulls_yield_string_prefixes_before_root_completion() {
        let parser = AzaJsonParser::default()
            .select(vec![vec![AzaJsonPathSegment::Key("msg".into())]])
            .expect("selector")
            .fragments()
            .expect("fragment mode is compatible");
        let text = "a😀".repeat(8192);
        let input = alloc::format!("{{\"msg\":\"{text}\"}}");
        for pulls in [1, 2] {
            let mut stream = parser.stream_parser();
            let mut drain = stream.feed(&input);
            let held: alloc::vec::Vec<_> = drain.by_ref().take(pulls).map(kept).collect();
            drop(drain);
            assert_eq!(stream.0.stream.delivered, 0, "unrequested root completion");
            assert!(matches!(
                &held[0].as_ref().expect("start").value,
                AzaJsonFragment::Start { .. }
            ));
            if pulls == 2 {
                let AzaJsonFragment::Data { text: piece, .. } =
                    &held[1].as_ref().expect("data").value
                else {
                    panic!("expected bounded content");
                };
                let piece = piece.as_str().expect("valid UTF-8");
                assert!(!piece.is_empty() && piece.len() < text.len());
                assert!(text.starts_with(piece));
            }
        }
    }

    #[test]
    fn delayed_roots_and_cut_suffixes_keep_bounded_content_and_reports() {
        let payload = "x😀".repeat(crate::units::FRAGMENT_UNITS);
        for root in [false, true] {
            let parser = AzaJsonParser {
                diagnostics: crate::AzaJsonDiagnosticsMode::On,
                cut_suffix: if root {
                    "".into()
                } else {
                    payload.clone().into()
                },
                ..AzaJsonParser::default()
            }
            .select(vec![if root {
                vec![]
            } else {
                vec![AzaJsonPathSegment::Key("a".into())]
            }])
            .expect("selector")
            .fragments()
            .expect("decoded fragments");
            let input = if root {
                alloc::format!("\"{payload}\"")
            } else {
                "{\"a\":\"body".into()
            };
            let mut stream = parser.stream_parser();
            let mut items: alloc::vec::Vec<_> = stream.feed(input.as_str()).map(kept).collect();
            items.extend(stream.end());
            let mut text = alloc::string::String::new();
            let mut repairs = 0;
            for item in items {
                let item = item.expect("fragment");
                repairs += item.diagnostics.expect("requested report").repairs.len();
                if let AzaJsonFragment::Data { text: piece, .. } = item.value {
                    assert!(piece.code_units().count() <= crate::units::FRAGMENT_UNITS);
                    text.push_str(piece.as_str().expect("valid UTF-16"));
                }
            }
            assert_eq!(
                text,
                if root {
                    payload.clone()
                } else {
                    alloc::format!("body{payload}")
                }
            );
            // The suffix's first piece and its end each carry the two EOF repairs.
            assert_eq!(repairs, if root { 0 } else { 4 });
        }
    }

    #[test]
    fn raw_and_escaped_surrogates_share_a_fragment_when_they_form_a_pair() {
        let parser = AzaJsonParser::default()
            .select(vec![vec![AzaJsonPathSegment::Key("msg".into())]])
            .expect("selector")
            .fragments()
            .expect("fragment mode is compatible");
        for content in [
            vec![0xd83d, 0x5c, 0x75, 0x64, 0x65, 0x30, 0x30],
            vec![0x5c, 0x75, 0x64, 0x38, 0x33, 0x64, 0xde00],
        ] {
            let mut input: alloc::vec::Vec<_> = "{\"msg\":\"".encode_utf16().collect();
            input.extend(content);
            input.extend("\"}".encode_utf16());
            let mut stream = parser.stream_parser();
            let mut data = alloc::vec::Vec::new();
            for item in stream.feed(input.as_slice()) {
                if let AzaJsonFragment::Data { text, .. } = item.expect("fragment").value {
                    let piece: alloc::vec::Vec<_> = text.code_units().collect();
                    assert!(
                        !(data
                            .last()
                            .is_some_and(|unit| (0xd800..0xdc00).contains(unit))
                            && piece
                                .first()
                                .is_some_and(|unit| (0xdc00..0xe000).contains(unit))),
                        "split surrogate pair"
                    );
                    data.extend(piece);
                }
            }
            assert_eq!(data, [0xd83d, 0xde00]);
        }
    }

    #[test]
    fn abandonment_releases_pending_events_without_scanning_later_roots() {
        let parser = AzaJsonParser::default()
            .select(vec![vec![AzaJsonPathSegment::Key("msg".into())]])
            .expect("selector")
            .fragments()
            .expect("fragment mode is compatible");
        for input in [r#"{"msg":"kept"} {"msg":"unrequested"}"#, r#"{"msg":"kept"#] {
            for pulls in [0, 1, 2] {
                let mut stream = parser.stream_parser();
                let mut drain = stream.feed(input);
                let held: alloc::vec::Vec<_> = drain.by_ref().take(pulls).map(kept).collect();
                drop(drain);
                assert!(stream.0.stream.delivered <= 1, "later root was scanned");
                assert!(
                    matches!(stream.end().next(), Some(Err(failed)) if failed.failure == AzaJsonParseFailure::StreamClosed)
                );
                assert!(stream.0.stream.held.is_none(), "the text is released");
                if pulls == 2 {
                    let fragment = &held[1].as_ref().expect("data").value;
                    assert!(
                        matches!(fragment, AzaJsonFragment::Data { text, .. } if text.as_str() == Some("kept"))
                    );
                }
            }
        }
    }
}
