//! What a live view gained since its caller last looked, so that a screen redraws what a token
//! changed and nothing walks the whole value again.
//!
//! A value that grows where it stands is only added to, and its values stand in the order the text
//! has them. So what is new is each value behind the last one the caller saw, whole subtrees at a
//! time, and the text at the end of the string it stood in. How far the caller saw is kept by the
//! value that grows (`Growing::news`): once recovery has read the text another way, nobody knows it
//! any more, and the whole value is told again.

use crate::document::view::{yy_string, yy_value};
use crate::yy::{Doc, Kind, SharedDoc};
use crate::{AzaJson, AzaJsonPathStep, AzaJsonString};
use alloc::borrow::Cow;

#[cfg(feature = "schema")]
mod partial;
#[cfg(feature = "schema")]
pub use partial::AzaJsonPartialChange;
#[cfg(feature = "schema")]
pub(super) use partial::{Drawn, PartialChanges};

/// One change of a stream's live view, from `AzaJsonStreamParser::changes`.
///
/// Applying all of them in order to what a caller holds gives what `view` shows.
#[derive(Clone, Debug)]
pub struct AzaJsonChange<'v> {
    /// What changed.
    pub kind: AzaJsonChangeKind<'v>,
    place: Place<'v>,
}

/// What a change does.
#[derive(Clone, Debug)]
pub enum AzaJsonChangeKind<'v> {
    /// This is the whole value now, in place of all that was told before: the first look at a value,
    /// one that ended, or damage that later text had read another way.
    Whole(AzaJson<'v>),
    /// A new member or item, behind those told before. Its own later members, items and text are
    /// changes of their own.
    Added {
        /// The value so far.
        value: AzaJson<'v>,
        /// Whether the text is still writing it.
        open: bool,
    },
    /// A string got longer or ended.
    Text {
        /// What came behind the text told before, without the parser's `cut_suffix`; empty when only
        /// its end arrived.
        added: AzaJsonString<'v>,
        /// All of it so far as the view shows it, so with the `cut_suffix` while it is open.
        text: AzaJsonString<'v>,
        /// Whether the text is still writing it.
        open: bool,
    },
    /// An object or list ended.
    Closed(AzaJson<'v>),
}

impl<'v> AzaJsonChange<'v> {
    /// Where it changed: the steps from the root. Empty for the root itself.
    pub fn path(&self) -> impl Iterator<Item = AzaJsonPathStep<'v>> + 'v {
        let place = self.place;
        (0..place.steps()).map(move |at| place.step(at))
    }

    /// The last step of [`Self::path`]: the member's key or the item's index. `None` for the root.
    #[must_use]
    pub fn step(&self) -> Option<AzaJsonPathStep<'v>> {
        let last = self.place.steps().checked_sub(1)?;
        Some(self.place.step(last))
    }

    /// How many steps [`Self::path`] has.
    #[must_use]
    pub fn depth(&self) -> usize {
        self.place.steps()
    }
}

/// An open object or list as a look left it, and how many members or items it had.
pub(crate) type Open = (usize, usize);

/// Where a value stands: the containers around it from the root inwards, then its own index in the
/// document and in the innermost of them. `None`: it is the root.
#[derive(Clone, Copy)]
struct Place<'v> {
    doc: Option<&'v SharedDoc>,
    around: &'v [Open],
    value: usize,
    index: usize,
}

impl core::fmt::Debug for Place<'_> {
    fn fmt(&self, f: &mut core::fmt::Formatter<'_>) -> core::fmt::Result {
        f.debug_list()
            .entries((0..self.steps()).map(|at| self.step(at)))
            .finish()
    }
}

impl<'v> Place<'v> {
    const ROOT: Self = Self {
        doc: None,
        around: &[],
        value: 0,
        index: 0,
    };

    const fn steps(&self) -> usize {
        self.around.len()
    }

    fn step(&self, at: usize) -> AzaJsonPathStep<'v> {
        let (open, count) = self.around[at];
        let (value, index) = match self.around.get(at + 1) {
            // An open one is the last of the one around it.
            Some(&(inner, _)) => (inner, count - 1),
            None => (self.value, self.index),
        };
        match self.doc {
            Some(doc) if doc.kind(open) == Kind::Object => {
                AzaJsonPathStep::Key(yy_string(doc, value - 1))
            }
            _ => AzaJsonPathStep::Index(index),
        }
    }
}

/// The bytes `part` of string `at`.
#[inline]
fn part_of(doc: &Doc, at: usize, part: core::ops::Range<usize>) -> AzaJsonString<'_> {
    match doc.text(at) {
        Some(text) => AzaJsonString::Text(Cow::Borrowed(&text[part])),
        None => AzaJsonString::Wtf8(Cow::Borrowed(&doc.bytes(at)[part])),
    }
}

/// What the value that grows knows of a look (`Growing::news`).
#[derive(Clone, Copy, Default)]
pub(crate) struct News<'v> {
    /// Nobody looked before.
    pub(crate) first: bool,
    /// The containers that were open at the last look.
    pub(crate) around: &'v [Open],
    /// Those that are open now.
    pub(crate) open: &'v [usize],
    /// How many values the document held then, and holds now.
    pub(crate) seen: usize,
    pub(crate) held: usize,
    /// How long the string was that the last look ended in.
    pub(crate) text: Option<usize>,
    /// How long the last value now is, without the caller's `cut_suffix`, when it is a string the
    /// text is still writing.
    pub(crate) writes: Option<usize>,
}

/// The changes since the last look, in the order of the text.
pub(super) struct Changes<'v> {
    whole: Option<AzaJson<'v>>,
    /// The value that grows, until all of it is told.
    grown: Option<(&'v SharedDoc, crate::stored::Reads)>,
    news: News<'v>,
    /// Up to where the document is told, and which of its container's values comes next.
    at: usize,
    index: usize,
}

impl<'v> Changes<'v> {
    /// `value` stands for all told before; `None`: nothing changed.
    pub(super) fn whole(value: Option<AzaJson<'v>>) -> Self {
        Self {
            whole: value,
            grown: None,
            news: News::default(),
            at: 0,
            index: 0,
        }
    }

    pub(super) fn grown(doc: &'v SharedDoc, reads: crate::stored::Reads, news: News<'v>) -> Self {
        if news.first {
            return Self::whole(Some(yy_value(doc, Doc::ROOT, reads)));
        }
        Self {
            whole: None,
            grown: Some((doc, reads)),
            at: news.seen,
            index: news.around.last().map_or(0, |&(_, count)| count),
            news,
        }
    }

    fn change(&self, kind: AzaJsonChangeKind<'v>, value: usize, index: usize) -> AzaJsonChange<'v> {
        AzaJsonChange {
            kind,
            place: Place {
                doc: self.grown.map(|(doc, _)| doc),
                around: self.news.around,
                value,
                index,
            },
        }
    }
}

impl<'v> Iterator for Changes<'v> {
    type Item = AzaJsonChange<'v>;

    fn next(&mut self) -> Option<Self::Item> {
        if let Some(value) = self.whole.take() {
            return Some(AzaJsonChange {
                kind: AzaJsonChangeKind::Whole(value),
                place: Place::ROOT,
            });
        }
        let (doc, reads) = self.grown?;
        let News { held, writes, .. } = self.news;
        if let Some(before) = self.news.text.take() {
            let at = self.news.seen - 1;
            let writing = writes.filter(|_| self.news.seen == held);
            let (open, len) = (writing.is_some(), writing.unwrap_or_else(|| doc.len(at)));
            if len > before || !open {
                let kind = AzaJsonChangeKind::Text {
                    added: part_of(doc, at, before..len),
                    text: yy_string(doc, at),
                    open,
                };
                let change = self.change(kind, at, self.index - 1);
                if open {
                    // The text is still writing it, so nothing stands behind it.
                    self.grown = None;
                }
                return Some(change);
            }
        }
        let (&(inner, _), around) = self.news.around.split_last()?;
        if self.at < doc.next(inner) {
            let value = self.at + usize::from(doc.kind(inner) == Kind::Object);
            self.at = doc.next(value);
            self.index += 1;
            let open = self.news.open.contains(&value) || writes.is_some() && value + 1 == held;
            let kind = AzaJsonChangeKind::Added {
                value: yy_value(doc, value, reads),
                open,
            };
            return Some(self.change(kind, value, self.index - 1));
        }
        if self.news.open.get(around.len()) == Some(&inner) {
            // It and all around it are open, and nothing stands behind it.
            self.grown = None;
            return None;
        }
        self.news.around = around;
        self.index = around.last().map_or(0, |&(_, count)| count);
        let kind = AzaJsonChangeKind::Closed(yy_value(doc, inner, reads));
        Some(self.change(kind, inner, self.index.saturating_sub(1)))
    }
}
