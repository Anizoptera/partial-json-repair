//! The borrowed view of a stream's open root (D7's cheapest rung): it lends the parser's own open
//! frames instead of copying them, so building one costs O(depth) however wide or long the open
//! value has grown, and a caller re-rendering on every chunk pays for what it reads, not for
//! everything received so far. Holding it borrows the stream, so `feed` cannot run meanwhile and the
//! view can never show a state the parser has moved past. `view()` remains the detached copy.
//!
//! It shows exactly what a snapshot shows: `to_owned()` equals the snapshot value on every prefix
//! (tested), including a repeated key (its own member where the stream keeps repeats, replacing
//! the earlier one in place where it resolves them) and a cut string's
//! `cut_suffix`.

use crate::value::{AzaJson, AzaJsonDocument, AzaJsonString};
use alloc::borrow::Cow;
use alloc::vec::Vec;

/// The open root of a stream, borrowed from the parser. See the module documentation.
#[derive(Debug)]
pub struct AzaJsonOpenView<'s>(&'s AzaJsonDocument<'static>, StillOpen<'s>);

/// What of a value read as far as it goes is still open: a value of a document whose every open
/// container is the last value of the one around it.
#[derive(Clone, Copy, Debug)]
struct StillOpen<'s> {
    /// How many containers, from this value inwards.
    levels: usize,
    /// The innermost one ends in an open string, and how many bytes of its text more input may
    /// still change.
    pending: Option<usize>,
    /// The caller's `cut_suffix`, which that string's text ends with.
    suffix: &'s AzaJsonString<'static>,
    /// The steps from this value to the open one, where it need not stand last.
    path: Option<&'s [crate::AzaJsonPathStep<'static>]>,
}

impl<'s> StillOpen<'s> {
    fn node(self, value: AzaJson<'s>) -> AzaJsonOpenNode<'s> {
        match value {
            AzaJson::Array(array) if self.levels > 0 => {
                AzaJsonOpenNode::Array(AzaJsonOpenArray(array, self))
            }
            AzaJson::Object(object) if self.levels > 0 => {
                AzaJsonOpenNode::Object(AzaJsonOpenObject(object, self))
            }
            AzaJson::String(text) if self.levels == 0 => match self.pending {
                Some(pending) => self.text(text, pending),
                None => AzaJsonOpenNode::Done(AzaJson::String(text)),
            },
            value => AzaJsonOpenNode::Done(value),
        }
    }

    /// A value in this one. `last`: none follows it. `is`: whether a step leads to it.
    fn child(
        self,
        value: AzaJson<'s>,
        last: bool,
        is: impl Fn(&crate::AzaJsonPathStep<'_>) -> bool,
    ) -> AzaJsonOpenNode<'s> {
        let (open, path) = match self.path {
            None => (last, None),
            Some([step, rest @ ..]) => (is(step), Some(rest)),
            Some([]) => (false, None),
        };
        if open && (self.levels > 1 || self.pending.is_some()) {
            let levels = self.levels - 1;
            Self {
                levels,
                path,
                ..self
            }
            .node(value)
        } else {
            AzaJsonOpenNode::Done(value)
        }
    }

    fn item(self, item: AzaJson<'s>, at: usize, len: usize) -> AzaJsonOpenNode<'s> {
        self.child(
            item,
            at + 1 == len,
            |step| matches!(step, crate::AzaJsonPathStep::Index(index) if *index == at),
        )
    }

    fn text(self, text: AzaJsonString<'s>, pending: usize) -> AzaJsonOpenNode<'s> {
        let suffix = self.suffix.bytes();
        // A suffix that joined the half of a character before it stands in the text.
        let split = |bytes: &[u8]| {
            let own = bytes.strip_suffix(suffix).unwrap_or(bytes).len();
            (own - pending.min(own), own, own < bytes.len())
        };
        let (prefix, pending, whole) = match text {
            AzaJsonString::Text(Cow::Borrowed(text)) => {
                let (mut to, own, whole) = split(text.as_bytes());
                while !text.is_char_boundary(to) {
                    to -= 1;
                }
                let part = |text| AzaJsonString::Text(Cow::Borrowed(text));
                (part(&text[..to]), part(&text[to..own]), whole)
            }
            text => (text, AzaJsonString::EMPTY, false),
        };
        AzaJsonOpenNode::Text {
            prefix,
            pending,
            suffix: if whole {
                self.suffix.lend()
            } else {
                AzaJsonString::EMPTY
            },
        }
    }
}

/// One position of an open view.
#[derive(Clone, Debug)]
pub enum AzaJsonOpenNode<'v> {
    /// A finished value.
    Done(AzaJson<'v>),
    /// A string still being written: its prefix, its pending text, then `suffix` (empty unless
    /// `cut_suffix` applies). The value is all three joined. Each borrows the parser where it can.
    Text {
        /// Decoded content that later input cannot change.
        prefix: AzaJsonString<'v>,
        /// Received text still being judged (a line break, comma, closer or other quote that may
        /// yet end the string), shown as the most likely reading; later input may revise it, so a
        /// display can mark it as unsettled.
        pending: AzaJsonString<'v>,
        /// The caller's `cut_suffix` when this string is the cut, else empty.
        suffix: AzaJsonString<'v>,
    },
    /// An array still being written.
    Array(AzaJsonOpenArray<'v>),
    /// An object still being written.
    Object(AzaJsonOpenObject<'v>),
}

/// An open array: finished items, then the open one, if any.
#[derive(Clone, Copy)]
pub struct AzaJsonOpenArray<'v>(crate::AzaJsonArray<'v>, StillOpen<'v>);

/// An open object: finished members, with the member being written shown in its place.
#[derive(Clone, Copy)]
pub struct AzaJsonOpenObject<'v>(crate::AzaJsonObject<'v>, StillOpen<'v>);

impl core::fmt::Debug for AzaJsonOpenArray<'_> {
    fn fmt(&self, f: &mut core::fmt::Formatter<'_>) -> core::fmt::Result {
        f.debug_list().entries(self.iter()).finish()
    }
}

impl core::fmt::Debug for AzaJsonOpenObject<'_> {
    fn fmt(&self, f: &mut core::fmt::Formatter<'_>) -> core::fmt::Result {
        f.debug_map().entries(self.iter()).finish()
    }
}

impl<'s> AzaJsonOpenView<'s> {
    /// The value still arriving as held text reads it.
    pub(super) fn arrived(
        arrived: &'s crate::parse::Arrived,
        suffix: &'s AzaJsonString<'static>,
    ) -> Self {
        Self(
            &arrived.value,
            StillOpen {
                levels: arrived.open,
                pending: arrived.pending,
                suffix,
                path: arrived
                    .completion
                    .cut
                    .as_deref()
                    .filter(|_| arrived.by_path)
                    .map(|cut| &cut.path[..]),
            },
        )
    }

    /// The root.
    #[must_use]
    pub fn root(&self) -> AzaJsonOpenNode<'_> {
        self.1.node(self.0.root())
    }

    /// A detached copy, equal to the stream's snapshot value. Costs the whole open value; read
    /// through [`Self::root`] to pay only for what is used.
    #[must_use]
    pub fn to_owned(&self) -> AzaJsonDocument<'static> {
        self.root().to_owned()
    }
}

impl AzaJsonOpenNode<'_> {
    /// A detached copy of this position.
    #[must_use]
    pub fn to_owned(&self) -> AzaJsonDocument<'static> {
        match self {
            Self::Done(value) => owned(value.clone()),
            Self::Text {
                prefix,
                pending,
                suffix,
            } => AzaJsonDocument::from(AzaJson::String(joined(prefix, pending, suffix))),
            Self::Array(array) => owned(AzaJson::Array(array.0)),
            Self::Object(object) => owned(AzaJson::Object(object.0)),
        }
    }
}

fn owned(value: AzaJson<'_>) -> AzaJsonDocument<'static> {
    AzaJsonDocument::from(value).into_owned()
}

impl<'v> AzaJsonOpenArray<'v> {
    /// Items so far, the open one included.
    #[must_use]
    pub fn len(&self) -> usize {
        self.0.len()
    }

    /// Whether no item has started.
    #[must_use]
    pub fn is_empty(&self) -> bool {
        self.len() == 0
    }

    /// The item at `index`.
    #[must_use]
    pub fn get(&self, index: usize) -> Option<AzaJsonOpenNode<'v>> {
        let Self(array, open) = *self;
        let item = array.get(index)?;
        Some(open.item(item, index, array.len()))
    }

    /// Every item in order, the open one last.
    pub fn iter(&self) -> impl Iterator<Item = AzaJsonOpenNode<'v>> + 'v {
        let Self(array, open) = *self;
        let (len, items) = (array.len(), array.iter().enumerate());
        items.map(move |(at, item)| open.item(item, at, len))
    }
}

impl<'v> AzaJsonOpenObject<'v> {
    /// The member named `key`. The member being written wins over an earlier duplicate: it is the
    /// last member of that name, and under resolved repeats it replaces the earlier one.
    #[must_use]
    pub fn get(&self, key: &str) -> Option<AzaJsonOpenNode<'v>> {
        self.iter()
            .filter(|(name, _)| name.code_units().eq(key.encode_utf16()))
            .last()
            .map(|(_, node)| node)
    }

    /// Members in order. A member being written comes last; where the stream resolves repeated
    /// keys (`AzaJsonDuplicateKeys::Resolve`) it takes an earlier duplicate's position instead.
    pub fn iter(&self) -> impl Iterator<Item = (AzaJsonString<'v>, AzaJsonOpenNode<'v>)> + 'v {
        let Self(object, open) = *self;
        let (len, members) = (object.len(), object.members().enumerate());
        members.map(move |(at, (key, value))| {
            let node = open.child(value, at + 1 == len, |step| {
                matches!(step, crate::AzaJsonPathStep::Key(name) if name.bytes() == key.bytes())
            });
            (key, node)
        })
    }
}

/// `prefix` then `suffix`, keeping lone surrogates: text stays text, units stay units.
fn joined(
    prefix: &AzaJsonString<'_>,
    pending: &AzaJsonString<'_>,
    suffix: &AzaJsonString<'_>,
) -> AzaJsonString<'static> {
    if pending.is_empty() {
        return joined_pair(prefix, suffix);
    }
    joined_pair(&joined_pair(prefix, pending), suffix)
}

fn joined_pair(prefix: &AzaJsonString<'_>, suffix: &AzaJsonString<'_>) -> AzaJsonString<'static> {
    if suffix.is_empty() {
        return prefix.clone().into_owned();
    }
    match (prefix, suffix) {
        (AzaJsonString::Text(text), AzaJsonString::Text(suffix)) => {
            let mut out = alloc::string::String::with_capacity(text.len() + suffix.len());
            out.push_str(text);
            out.push_str(suffix);
            out.into()
        }
        _ => {
            let mut out: Vec<_> = prefix.code_units().collect();
            out.extend(suffix.code_units());
            out.into()
        }
    }
}
