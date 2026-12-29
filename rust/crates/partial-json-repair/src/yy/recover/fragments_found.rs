//! The fragments found in undamaged text, until the caller takes them.
//!
//! Each is noted as a place in the text the stream holds, and written as the caller gets it only when
//! it is taken, its text and path lent. Written when found, a token that begins a fragment made five
//! allocations (its text, its path, the key in that, the list and the queue it left through), which cost
//! more than all the reading of it.

use alloc::{boxed::Box, vec::Vec};
use core::ops::Range;

use super::{AzaJsonSourcePath, Step, pick::piece_end};
use crate::{
    AzaJsonFragment as Fragment, AzaJsonFragmentStreamItem as Item, AzaJsonMatchPath,
    AzaJsonSelectorIds as Ids, AzaJsonSpan, AzaJsonString, outcome::AzaJsonScalarKind as Scalar,
    units::Units,
};

/// What a chunk gave of the values a caller selects.
#[derive(Default)]
pub(crate) struct FragmentsFound {
    events: Vec<Event>,
    /// The text of pieces the held text spells in another way.
    spelled: Vec<u8>,
    /// The paths of those that begin, the first [`Self::taken`] of them this chunk's. The others are from
    /// earlier chunks: items of one list differ in an index alone, so one of theirs mostly serves again.
    paths: Vec<AzaJsonSourcePath<'static>>,
    taken: usize,
    /// How many values ended, for a caller who takes them whole: only their number matters there.
    whole: usize,
}

enum Event {
    Start {
        id: usize,
        value_index: usize,
        path: StartPath,
        selectors: Ids,
        scalar: Scalar,
    },
    Data {
        id: usize,
        text: PieceText,
    },
    End {
        id: usize,
        span: AzaJsonSpan,
        scalar: Scalar,
    },
    /// A list or object was named, which is no scalar.
    Refused(StartPath),
    /// The value they stood in ended.
    ValueEnded,
}

/// Where the text of a piece stands.
enum PieceText {
    Held(Range<usize>),
    Spelled(Range<usize>),
}

/// The path to a fragment that begins.
pub(super) enum StartPath {
    /// Its selector names one place, whose path every fragment there shares.
    Shared(AzaJsonMatchPath<'static>),
    /// Which one of [`FragmentsFound::paths`].
    Noted(usize),
}

/// How much was found, to go back to.
#[derive(Clone, Copy)]
pub(crate) struct Mark {
    events: usize,
    spelled: usize,
    taken: usize,
}

/// What the caller gets next.
pub(crate) enum Taken<'a> {
    Item(Item<'a>),
    ValueEnded,
}

impl FragmentsFound {
    /// For the next chunk, once the caller has taken all.
    pub(crate) fn clear(&mut self) {
        self.go_back(Mark {
            events: 0,
            spelled: 0,
            taken: 0,
        });
    }

    pub(crate) const fn is_empty(&self) -> bool {
        self.events.is_empty() && self.whole == 0
    }

    pub(crate) const fn mark(&self) -> Mark {
        Mark {
            events: self.events.len(),
            spelled: self.spelled.len(),
            taken: self.taken,
        }
    }

    /// Forgets what was found since `mark`.
    pub(crate) fn go_back(&mut self, mark: Mark) {
        self.events.truncate(mark.events);
        self.spelled.truncate(mark.spelled);
        self.taken = mark.taken;
    }

    pub(super) fn start(
        &mut self,
        id: usize,
        value_index: usize,
        path: StartPath,
        (selectors, scalar): (Ids, Scalar),
    ) {
        self.events.push(Event::Start {
            id,
            value_index,
            path,
            selectors,
            scalar,
        });
    }

    /// Notes the path whose steps `is` tells one by one, `len` of them, and [`Step`]s `step` writes: one
    /// noted for an earlier chunk that has the same keys, with the indexes of this one.
    pub(super) fn path(
        &mut self,
        len: usize,
        is: impl Fn(usize, &mut Step<'static>) -> bool,
        step: impl Fn(usize) -> Step<'static>,
    ) -> StartPath {
        /// Among how many it is looked for: about as many as fragments of one item have keys.
        const LOOKED_AT: usize = 8;
        let at = self.taken;
        self.taken += 1;
        let earlier = &mut self.paths[at..];
        let same = earlier.iter_mut().take(LOOKED_AT).position(|path| {
            path.len() == len && path.iter_mut().enumerate().all(|(nth, step)| is(nth, step))
        });
        if let Some(same) = same {
            earlier.swap(0, same);
            return StartPath::Noted(at);
        }
        let path = (0..len).map(step).collect();
        if let Some(oldest) = earlier.get_mut(LOOKED_AT - 1) {
            *oldest = path;
            earlier.swap(0, LOOKED_AT - 1);
        } else {
            self.paths.push(path);
            let last = self.paths.len() - 1;
            self.paths.swap(at, last);
        }
        StartPath::Noted(at)
    }

    /// The text of `json` at `place` as it stands there.
    pub(super) fn held(&mut self, id: usize, json: &[u8], place: Range<usize>) {
        let text = &json[place.clone()];
        let mut from = 0;
        while from < text.len() {
            let to = piece_end(text, from);
            let text = PieceText::Held(place.start + from..place.start + to);
            self.events.push(Event::Data { id, text });
            from = to;
        }
    }

    /// Where text goes that [`Self::spelled`] then hands out from `from` on.
    pub(super) const fn spells(&mut self) -> (usize, &mut Vec<u8>) {
        (self.spelled.len(), &mut self.spelled)
    }

    pub(super) fn spelled(&mut self, id: usize, mut from: usize) {
        while from < self.spelled.len() {
            let to = piece_end(&self.spelled, from);
            let text = PieceText::Spelled(from..to);
            self.events.push(Event::Data { id, text });
            from = to;
        }
    }

    pub(super) fn end(&mut self, id: usize, span: AzaJsonSpan, scalar: Scalar) {
        self.events.push(Event::End { id, span, scalar });
    }

    pub(super) fn refuse(&mut self, path: StartPath) {
        self.events.push(Event::Refused(path));
    }

    pub(crate) fn value_ended(&mut self) {
        self.events.push(Event::ValueEnded);
    }

    /// [`Self::value_ended`] for a caller who takes whole values, of which no fragments are found.
    pub(crate) const fn whole_ended(&mut self) {
        self.whole += 1;
    }

    /// The `nth` thing found in the text `held`, lent.
    #[inline]
    pub(crate) fn lend<'a>(&'a self, nth: usize, held: &Units<'a>) -> Option<Taken<'a>> {
        self.written(self.events.get(nth)?, held, |nth| {
            self.paths.get(nth).map(|path| AzaJsonMatchPath::lent(path))
        })
    }

    /// What `event` tells the caller, with the path `noted` gives for one of [`Self::paths`].
    #[inline]
    fn written<'a>(
        &'a self,
        event: &Event,
        held: &Units<'a>,
        noted: impl FnOnce(usize) -> Option<AzaJsonMatchPath<'a>>,
    ) -> Option<Taken<'a>> {
        let path_at = |path: &StartPath| match path {
            StartPath::Shared(path) => Some(path.clone()),
            StartPath::Noted(nth) => noted(*nth),
        };
        let fragment = match event {
            Event::Start {
                id,
                value_index,
                path,
                selectors,
                scalar,
            } => Fragment::Start {
                id: *id,
                value_index: *value_index,
                path: path_at(path)?,
                selectors: selectors.clone(),
                scalar: *scalar,
            },
            Event::Data { id, text } => Fragment::Data {
                id: *id,
                text: match (text, held) {
                    (PieceText::Held(at), Units::Text(held)) => held.get(at.clone())?.into(),
                    (PieceText::Held(at), held) => {
                        AzaJsonString::from_wtf8(held.bytes_from(0)?.get(at.clone())?.into())
                    }
                    (PieceText::Spelled(at), _) => {
                        AzaJsonString::from_wtf8(self.spelled.get(at.clone())?.into())
                    }
                },
            },
            Event::End { id, span, scalar } => Fragment::End {
                id: *id,
                span: *span,
                complete: true,
                scalar: Some(*scalar),
            },
            Event::Refused(path) => {
                let failure = crate::AzaJsonParseFailure::NonScalarSelection {
                    path: path_at(path)?.into_owned().into_vec(),
                };
                return Some(Taken::Item(Err(Box::new(crate::AzaJsonFailed {
                    failure,
                    diagnostics: None,
                }))));
            }
            Event::ValueEnded => return Some(Taken::ValueEnded),
        };
        Some(Taken::Item(crate::stream::flowed(fragment)))
    }

    /// All of it for a caller who gets it later, and in how many values it stood that ended.
    #[inline]
    pub(crate) fn take_all(&mut self, held: &Units<'_>) -> (Vec<Item<'static>>, usize) {
        let whole = core::mem::take(&mut self.whole);
        if self.events.is_empty() {
            return (Vec::new(), whole);
        }
        self.take_events(held)
    }

    #[inline(never)]
    fn take_events(&mut self, held: &Units<'_>) -> (Vec<Item<'static>>, usize) {
        let (mut items, mut ended) = (Vec::with_capacity(self.events.len()), 0);
        let events = core::mem::take(&mut self.events);
        let mut paths = core::mem::take(&mut self.paths);
        for event in &events {
            // Each is named by one event, so it leaves as it is: a copy would allocate every key again.
            let noted = |nth: usize| Some(core::mem::take(paths.get_mut(nth)?).into());
            match self.written(event, held, noted) {
                Some(Taken::Item(item)) => {
                    items.push(item.map(|item| item.map(Fragment::into_owned)));
                }
                Some(Taken::ValueEnded) => ended += 1,
                None => {}
            }
        }
        (self.events, self.paths) = (events, paths);
        self.clear();
        (items, ended)
    }
}
