//! Lines that were read together into one document, and are handed over one by one.

use alloc::vec::Vec;

use super::{Doc, DocHandle, shared::Handles};

/// The place of a line's value in the document of its batch, and where that value starts and ends in the
/// text the batch was read from.
pub(crate) type Line = (usize, usize, usize);

/// The lines not handed over yet, and a handle of their document for each.
///
/// The handles are counted once for all of them: to count each as it leaves would be a second atomic
/// step on a word the caller has just stepped on to let the last value go, and wait for that.
#[derive(Default)]
pub(crate) struct Batch {
    handles: Handles,
    lines: Vec<Line>,
    /// How many of them are handed over.
    next: usize,
    /// Where in the caller's text the batch was read from.
    from: usize,
}

impl Batch {
    /// The list for the lines of a new batch.
    pub(crate) fn begin(&mut self) -> &mut Vec<Line> {
        debug_assert!(self.is_empty(), "a line nobody took");
        self.lines.clear();
        self.next = 0;
        &mut self.lines
    }

    /// The lines begun, which stand in `doc`, itself read from the text behind `from`.
    pub(crate) fn finish(&mut self, doc: Doc, from: usize) {
        debug_assert!(self.next == 0, "a batch that was begun");
        self.handles = Handles::of(doc, self.lines.len());
        self.from = from;
    }

    #[inline]
    pub(crate) fn len(&self) -> usize {
        self.lines.len() - self.next
    }

    #[inline]
    pub(crate) fn is_empty(&self) -> bool {
        self.next == self.lines.len()
    }

    /// Where the values not handed over stand in the caller's text.
    pub(crate) fn extents(&self) -> impl DoubleEndedIterator<Item = core::ops::Range<usize>> {
        let from = self.from;
        let lines = self.lines[self.next..].iter();
        lines.map(move |&(_, start, end)| from + start..from + end)
    }

    /// The next line, its value and where it stands in the caller's text. The last one leaves nobody else
    /// with the document, so its buffers are free for the next batch.
    #[inline]
    pub(crate) fn next(&mut self) -> Option<(DocHandle, usize, core::ops::Range<usize>)> {
        let &(root, start, end) = self.lines.get(self.next)?;
        self.next += 1;
        let doc = self.handles.next()?;
        Some((doc, root, self.from + start..self.from + end))
    }

    /// The value handed over last, while others wait.
    pub(crate) fn last(&self) -> Option<(DocHandle, usize)> {
        let &(root, ..) = self.lines.get(self.next.checked_sub(1)?)?;
        Some((self.handles.another()?, root))
    }

    /// The values not handed over, by their places in the document, which nobody gets a handle of here.
    #[cfg(feature = "select")]
    pub(crate) fn take_places(&mut self) -> impl Iterator<Item = usize> + use<> {
        self.handles = Handles::default();
        let next = core::mem::take(&mut self.next);
        let lines = core::mem::take(&mut self.lines);
        lines.into_iter().skip(next).map(|line| line.0)
    }
}
