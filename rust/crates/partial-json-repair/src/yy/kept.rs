//! The source text a repaired value keeps as it stands, noted while it is read, for `repair` alone.
//!
//! Damaged input is clean between its damages, and the clean loop repairs the commonest of them in
//! passing. It knows there what the writer would have to find out again token by token: so it notes
//! each change, a few instructions beside sixty for every token, and the writer copies the rest as
//! one block. Any other call notes nothing.

use alloc::vec::Vec;

/// One change between the source and the text made of it.
#[derive(Clone, Copy)]
pub(super) struct Change {
    /// The source bytes it is about.
    pub(super) from: usize,
    pub(super) to: usize,
    pub(super) becomes: Becomes,
}

/// What a changed stretch of the source becomes.
#[derive(Clone, Copy, PartialEq, Eq)]
pub(super) enum Becomes {
    /// A string that holds it. Behind `Requoted` a quote of another kind stands on each side.
    Quoted,
    Requoted,
    Nothing,
    True,
    False,
    Null,
}

/// Source read at one go, with its changes.
#[derive(Clone, Copy)]
pub(super) struct KeptPart {
    /// Where it starts in the source, and the first value in it.
    pub(super) at: usize,
    pub(super) first: usize,
    /// The container open there.
    pub(super) inside: usize,
    /// A comma or closer starts it, else a key or value whose separator stands before it.
    pub(super) after_value: bool,
    /// Where it ends in the source, and the first value after it.
    pub(super) to: usize,
    pub(super) values: usize,
    /// The innermost container open at both ends. `NONE`: the root closed.
    pub(super) around: usize,
    /// The separator due at the end.
    pub(super) separator: Option<u8>,
    /// How many changes and opened containers there are up to its end.
    changes: usize,
    opened: usize,
}

#[derive(Default)]
pub(crate) struct KeptSource {
    pub(super) parts: Vec<KeptPart>,
    pub(super) changes: Changes,
    /// Containers opened in a part and still open at its end, innermost first.
    opened: Vec<usize>,
}

#[derive(Default)]
pub(super) struct Changes {
    edits: Vec<Change>,
    // A window can end inside a comment that closes in the next window.
    // Only recovery can confirm the suffix after resolving a provisional token.
    pub(super) open_comment: OpenComment,
}

#[derive(Default)]
pub(super) enum OpenComment {
    #[default]
    None,
    Window(core::ops::Range<usize>),
    Trailing(core::ops::Range<usize>),
}

/// What a caller of the clean loop wants to know of its changes.
pub(super) enum Noting<'a> {
    Nothing,
    /// Where the last one ends, nothing while there is none.
    LastEnd(&'a mut usize),
    Edits(&'a mut Changes),
    /// For a text its caller gets back as it was if it proves damaged.
    Originals(&'a mut Originals),
}

/// What stood in a text where its escapes were taken out: nothing else changes in clean text.
#[derive(Default)]
pub(super) struct Originals {
    bytes: Vec<u8>,
    /// Where each stretch of them starts in the text, and how long it is.
    places: Vec<(usize, usize)>,
}

impl Originals {
    /// Keeps the string that goes on at `from`, up to its end.
    pub(super) fn keep(&mut self, text: &[u8], from: usize) {
        let end = super::end_of_string(text, from).unwrap_or(text.len());
        self.bytes.extend_from_slice(&text[from..end]);
        self.places.push((from, end - from));
    }

    pub(super) fn put_back(&self, text: &mut [u8]) {
        let mut bytes = &self.bytes[..];
        for &(from, len) in &self.places {
            let (original, behind) = bytes.split_at(len);
            text[from..from + len].copy_from_slice(original);
            bytes = behind;
        }
    }
}

impl Noting<'_> {
    #[inline(always)]
    pub(super) fn is_wanted(&self) -> bool {
        !matches!(self, Self::Nothing | Self::Originals(_))
    }

    #[inline(always)]
    pub(super) fn note(&mut self, from: usize, to: usize, becomes: Becomes) {
        match self {
            Self::Nothing | Self::Originals(_) => {}
            Self::LastEnd(end) => **end = to,
            Self::Edits(changes) => changes.note(from, to, becomes),
        }
    }
}

impl Changes {
    #[inline(always)]
    pub(super) fn note(&mut self, from: usize, to: usize, becomes: Becomes) {
        self.edits.push(Change { from, to, becomes });
    }

    /// Takes out the comma before the closer at `closer`, with the layout and comments between them.
    pub(super) fn without_comma(&mut self, text: &[u8], closer: usize) {
        let mut at = closer;
        loop {
            at = text[..at].trim_ascii_end().len();
            match self.edits.last() {
                // The space at the end of a line comment is part of it.
                Some(gone)
                    if gone.becomes == Becomes::Nothing && gone.from < at && at <= gone.to =>
                {
                    at = gone.from;
                    self.edits.pop();
                }
                _ => break,
            }
        }
        self.note(at.saturating_sub(1), closer, Becomes::Nothing);
    }

    /// Forgets those from `at` on.
    fn end_at(&mut self, at: usize) {
        while self.edits.last().is_some_and(|change| change.from >= at) {
            self.edits.pop();
        }
    }
}

impl KeptSource {
    /// Adds `part`, in which `opened` were opened and not closed, innermost first. The changes met
    /// since the part before are its own.
    pub(super) fn add(&mut self, mut part: KeptPart, opened: impl Iterator<Item = usize>) {
        self.changes.end_at(part.to);
        self.opened.extend(opened);
        (part.changes, part.opened) = (self.changes.edits.len(), self.opened.len());
        self.parts.push(part);
    }

    /// Forgets what was met since the last part.
    pub(super) fn add_nothing(&mut self) {
        let (changes, opened) = self
            .parts
            .last()
            .map_or((0, 0), |part| (part.changes, part.opened));
        self.changes.edits.truncate(changes);
        self.opened.truncate(opened);
    }

    /// Forgets every part that ends behind value `at`: it was dropped, or its closer was no closer.
    /// What a part still being read has met stays.
    #[cold]
    pub(super) fn forget_from(&mut self, at: usize) {
        let parts = self.parts.len();
        while self.parts.last().is_some_and(|part| part.values > at) {
            self.parts.pop();
        }
        if self.parts.len() < parts {
            self.add_nothing();
        }
    }

    /// The changes in part `index`, and the containers it leaves open, outermost first.
    pub(super) fn of(&self, index: usize) -> (&[Change], impl Iterator<Item = usize> + '_) {
        let (changes, opened) = index.checked_sub(1).map_or((0, 0), |last| {
            (self.parts[last].changes, self.parts[last].opened)
        });
        let part = &self.parts[index];
        (
            &self.changes.edits[changes..part.changes],
            self.opened[opened..part.opened].iter().rev().copied(),
        )
    }
}

impl KeptPart {
    /// A part from `at`, where value `first` comes next in the container `inside`.
    pub(super) fn from(at: usize, first: usize, inside: usize, after_value: bool) -> Self {
        Self {
            at,
            first,
            inside,
            after_value,
            to: at,
            values: first,
            around: inside,
            separator: None,
            changes: 0,
            opened: 0,
        }
    }
}
