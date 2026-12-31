//! A recovered value a caller changes and writes back: insert, replace, remove, build.
//!
//! Job: rewrite part of a stored document (a setting, one field of a record). Only the containers on
//! the way to a change are unpacked; every other value stays where the parse put it, so opening a
//! large document for one edit costs its outer members, and writing copies the rest as it was read.
//!
//! An unpacked container names what it was read from by place, so opening it copies no key and makes no
//! value; a value of its own is made for the member a caller asks to change. Copies share the containers
//! that are unpacked until one of them changes, so a caller may keep a version per change: each costs the
//! members of the container it changed, never the document.

use alloc::borrow::Cow;
use alloc::boxed::Box;
use alloc::string::String;
use alloc::sync::Arc;
use alloc::vec::Vec;
use core::mem;
use core::sync::atomic::{Ordering, fence};

use crate::document::key_index::{INDEXED, KeyIndex, same_name};
use crate::stored::Reads;
use crate::yy::DocHandle;
use crate::{AzaJson, AzaJsonBuilder, AzaJsonDocument, AzaJsonNumber, AzaJsonString};

/// A value being changed. Made from any recovered value or from [`Self::array`] and
/// [`Self::object`]; written by any `Serialize` writer or turned back by [`Self::into_document`].
///
/// ```
/// use partial_json_repair::{AzaJsonEditable, parse};
/// let mut config = AzaJsonEditable::from(parse("{'port': 80, 'tags': ['a',]}")?.value);
/// config.insert("port", 8080.0);
/// config.member_mut("tags").and_then(|tags| tags.push("b"));
/// config.insert("on", true);
/// assert_eq!(
///     config.into_document(),
///     parse(r#"{"port":8080,"tags":["a","b"],"on":true}"#)?.value,
/// );
/// # Ok::<(), Box<partial_json_repair::AzaJsonFailed<'static, partial_json_repair::AzaJsonParseFailure<'static>>>>(())
/// ```
#[derive(Clone, Debug)]
pub struct AzaJsonEditable<'a>(Part<'a>);

/// Three words: a list grows and goes by moving and dropping these, one for each item. So what a caller puts
/// in most often stands here itself, and what takes more room, which is rare, in a box.
#[derive(Clone, Debug)]
enum Part<'a> {
    /// As it was read: nothing under it has changed.
    Kept(AzaJsonDocument<'a>),
    Null,
    Bool(bool),
    Number(f64),
    Text(Cow<'a, str>),
    /// Any other scalar: a number of exact digits, a text with half a surrogate pair, `undefined`.
    Rare(Box<AzaJson<'a>>),
    Array(Arc<Items<'a>>),
    Object(Arc<Members<'a>>),
}

#[cfg(target_pointer_width = "64")]
const _: () = assert!(size_of::<Slot<'static>>() == 24 && size_of::<Key<'static>>() == 24);

/// The only holder's way in. Where versions share `held`, this one gets a copy of its own first.
///
/// `Arc::make_mut` does that for any `Arc`, by two exchanges with memory, since a weak holder could come
/// back at any moment. There is none here, and a list built item by item asked for each.
#[expect(unsafe_code, reason = "two exchanges with memory for each change")]
#[inline(always)]
fn make_own<T: Clone>(held: &mut Arc<T>) -> &mut T {
    if Arc::strong_count(held) != 1 {
        core::hint::cold_path();
        *held = Arc::new(T::clone(held));
    }
    // What a holder on another thread did before it let go is seen from here on, as in `Arc::get_mut`.
    fence(Ordering::Acquire);
    // SAFETY: nobody else holds it, and `held` is borrowed mutably, so nobody can start to. No code
    // here makes a weak holder.
    unsafe { &mut *Arc::as_ptr(held).cast_mut() }
}

/// The document a container was read from: where its [`Slot::At`] and [`Key::At`] stand.
#[derive(Clone, Debug)]
struct ReadFrom {
    doc: DocHandle,
    reads: Reads,
}

/// A member's value.
#[derive(Clone, Debug)]
enum Slot<'a> {
    /// Nobody asked to change it: the value at this place of the document it was read from.
    At(usize),
    Own(AzaJsonEditable<'a>),
}

/// A member's key.
#[derive(Clone, Debug)]
enum Key<'a> {
    At(usize),
    Text(Cow<'a, str>),
    /// One with half a surrogate pair.
    Rare(Box<AzaJsonString<'a>>),
}

impl<'a> Part<'a> {
    /// The scalar this is. What a container holds is not asked for.
    #[cfg(feature = "serde")]
    fn scalar(&self) -> AzaJson<'_> {
        match self {
            Self::Bool(value) => AzaJson::Bool(*value),
            Self::Number(value) => AzaJson::Number(AzaJsonNumber::Double(*value)),
            Self::Text(text) => AzaJson::String(AzaJsonString::Text(Cow::Borrowed(text))),
            Self::Rare(value) => value.as_ref().clone(),
            Self::Null | Self::Kept(_) | Self::Array(_) | Self::Object(_) => AzaJson::Null,
        }
    }

    /// [`Self::scalar`], handed over.
    fn into_scalar(self) -> AzaJson<'a> {
        match self {
            Self::Bool(value) => AzaJson::Bool(value),
            Self::Number(value) => AzaJson::Number(AzaJsonNumber::Double(value)),
            Self::Text(text) => AzaJson::String(AzaJsonString::Text(text)),
            Self::Rare(value) => *value,
            Self::Null | Self::Kept(_) | Self::Array(_) | Self::Object(_) => AzaJson::Null,
        }
    }
}

/// The value at a place in the document of its container, which has one when a place is named.
fn read_at<'a>(from: Option<&ReadFrom>, at: usize) -> AzaJsonDocument<'a> {
    match from {
        Some(from) => AzaJsonDocument::yy_shared(from.doc.clone(), at, from.reads),
        None => AzaJson::Null.into(),
    }
}

impl<'a> Slot<'a> {
    /// Where it stands in the document it was read from, if nobody changed it.
    #[cfg(feature = "serde")]
    const fn read(&self) -> Option<usize> {
        match self {
            Self::At(at) => Some(*at),
            Self::Own(_) => None,
        }
    }

    /// The value, to change: from here on it is one of its own.
    #[inline]
    fn make_own(&mut self, from: Option<&ReadFrom>) -> &mut AzaJsonEditable<'a> {
        if let Self::At(at) = *self {
            *self = Self::Own(AzaJsonEditable(Part::Kept(read_at(from, at))));
        }
        match self {
            Self::Own(value) => value,
            Self::At(_) => unreachable!("made its own above"),
        }
    }

    #[inline]
    fn into_value(self, from: Option<&ReadFrom>) -> AzaJsonEditable<'a> {
        match self {
            Self::Own(value) => value,
            Self::At(at) => AzaJsonEditable(Part::Kept(read_at(from, at))),
        }
    }
}

impl<'a> Key<'a> {
    #[inline]
    fn bytes<'k>(&'k self, from: Option<&'k ReadFrom>) -> &'k [u8] {
        match (self, from) {
            (Self::Text(key), _) => key.as_bytes(),
            (Self::Rare(key), _) => key.bytes(),
            (Self::At(at), Some(from)) => from.doc.bytes(*at),
            (Self::At(_), None) => &[],
        }
    }

    fn into_text(self, from: Option<&ReadFrom>) -> AzaJsonString<'a> {
        match self {
            Self::Text(key) => AzaJsonString::Text(key),
            Self::Rare(key) => *key,
            Self::At(_) => AzaJsonString::from_wtf8(self.bytes(from).to_vec().into()),
        }
    }
}

impl<'a> From<AzaJsonString<'a>> for Key<'a> {
    #[inline]
    fn from(key: AzaJsonString<'a>) -> Self {
        match key {
            AzaJsonString::Text(key) => Self::Text(key),
            AzaJsonString::Wtf8(_) => Self::Rare(Box::new(key)),
        }
    }
}

/// An unpacked array.
#[derive(Clone, Debug, Default)]
struct Items<'a> {
    from: Option<ReadFrom>,
    list: Vec<Slot<'a>>,
}

/// An unpacked object. A repeated key keeps every member, and its name means the last one, as in
/// every other read.
#[derive(Clone, Debug, Default)]
struct Members<'a> {
    from: Option<ReadFrom>,
    list: Vec<(Key<'a>, Slot<'a>)>,
    /// Finds a member of a wide object by key; `None` until enough lookups scanned the list to pay
    /// for it, and after a removal moved the members.
    index: Option<Box<KeyIndex>>,
    scans: usize,
}

impl<'a> Members<'a> {
    /// Builds the index once enough lookups scanned the list to pay for it.
    fn index_when_worth_it(&mut self) {
        if self.index.is_some() || self.list.len() <= INDEXED {
            return;
        }
        self.scans += 1;
        if self.scans <= INDEXED {
            return;
        }
        self.scans = 0;
        let (list, from) = (&self.list, self.from.as_ref());
        let key_at = |at: usize| list.get(at).map(|(key, _)| key.bytes(from));
        let mut index = KeyIndex::default();
        // A repeated key has two places and the index one: such an object is scanned.
        let single = (0..list.len()).all(|at| {
            let key = key_at(at).unwrap_or_default();
            let key = AzaJsonString::from_wtf8(key.into());
            index.claim(&key, at, &key_at).is_none()
        });
        if single {
            self.index = Some(Box::new(index));
        }
    }

    fn position(&mut self, key: &AzaJsonString<'_>) -> Option<usize> {
        self.index_when_worth_it();
        let (list, from) = (&self.list, self.from.as_ref());
        if let Some(index) = &self.index {
            return index.get(key, &|at| list.get(at).map(|(key, _)| key.bytes(from)));
        }
        self.scan(key)
    }

    #[inline]
    fn scan(&self, key: &AzaJsonString<'_>) -> Option<usize> {
        let from = self.from.as_ref();
        (self.list.iter()).rposition(|(name, _)| same_name(name.bytes(from), key.bytes()))
    }

    /// Where the member `key` is; when there is none, the place the next one added takes is its own. One
    /// search serves both, where looking first and adding then would make two.
    fn position_or_claim(&mut self, key: &AzaJsonString<'_>) -> Option<usize> {
        self.index_when_worth_it();
        let (list, from) = (&self.list, self.from.as_ref());
        if let Some(index) = &mut self.index {
            return index.claim(key, list.len(), &|at| {
                list.get(at).map(|(key, _)| key.bytes(from))
            });
        }
        self.scan(key)
    }
}

impl<'a> AzaJsonEditable<'a> {
    /// An empty array.
    #[must_use]
    pub fn array() -> Self {
        Self(Part::Array(Arc::default()))
    }

    /// An empty object.
    #[must_use]
    pub fn object() -> Self {
        Self(Part::Object(Arc::default()))
    }

    /// Unpacks this container, if it is one and still packed.
    #[inline]
    fn unpack(&mut self) {
        if matches!(self.0, Part::Kept(_)) {
            self.unpack_kept();
        }
    }

    fn unpack_kept(&mut self) {
        let object = self.is_object();
        if !object && !self.is_array() {
            return;
        }
        let Part::Kept(document) = mem::replace(&mut self.0, Part::Null) else {
            unreachable!("asked above");
        };
        let Ok((doc, at, reads)) = document.into_yy() else {
            unreachable!("a list or an object stands in a document");
        };
        let (count, mut next) = (doc.len(at), at + 1);
        self.0 = if object {
            let mut list = Vec::with_capacity(count);
            for _ in 0..count {
                list.push((Key::At(next), Slot::At(next + 1)));
                next = doc.next(next + 1);
            }
            Part::Object(Arc::new(Members {
                from: Some(ReadFrom { doc, reads }),
                list,
                ..Members::default()
            }))
        } else {
            let mut list = Vec::with_capacity(count);
            for _ in 0..count {
                list.push(Slot::At(next));
                next = doc.next(next);
            }
            Part::Array(Arc::new(Items {
                from: Some(ReadFrom { doc, reads }),
                list,
            }))
        };
    }

    #[inline]
    fn items(&mut self) -> Option<&mut Items<'a>> {
        self.unpack();
        match &mut self.0 {
            Part::Array(items) => Some(make_own(items)),
            _ => None,
        }
    }

    #[inline]
    fn members(&mut self) -> Option<&mut Members<'a>> {
        self.unpack();
        match &mut self.0 {
            Part::Object(members) => Some(make_own(members)),
            _ => None,
        }
    }

    /// The member under `key`, to change or replace (`*member = value.into()`); `None` when this is
    /// no object or has no such member.
    pub fn member_mut<'k>(&mut self, key: impl Into<AzaJsonString<'k>>) -> Option<&mut Self> {
        let members = self.members()?;
        let at = members.position(&key.into())?;
        let (_, value) = members.list.get_mut(at)?;
        Some(value.make_own(members.from.as_ref()))
    }

    /// The array item at `at`, to change or replace.
    pub fn item_mut(&mut self, at: usize) -> Option<&mut Self> {
        let items = self.items()?;
        Some(items.list.get_mut(at)?.make_own(items.from.as_ref()))
    }

    /// The value an RFC 6901 pointer (`"/items/0/name"`) names; the empty pointer is this value.
    pub fn pointer_mut(&mut self, pointer: &str) -> Option<&mut Self> {
        let mut at = self;
        for token in crate::value::pointer_tokens(pointer)? {
            at.unpack();
            at = match &at.0 {
                Part::Array(_) => at.item_mut(crate::value::pointer_index(&token)?)?,
                _ => at.member_mut(&*token)?,
            };
        }
        Some(at)
    }

    /// Sets the member `key` of this object: in place when it exists, else at the end. Gives back
    /// the value it replaced. A value that is no object is left as it is and nothing is inserted;
    /// [`Self::is_object`] tells.
    pub fn insert(
        &mut self,
        key: impl Into<AzaJsonString<'a>>,
        value: impl Into<Self>,
    ) -> Option<Self> {
        let (key, value) = (key.into(), value.into());
        let members = self.members()?;
        if let Some(at) = members.position_or_claim(&key) {
            let before = mem::replace(&mut members.list[at].1, Slot::Own(value));
            return Some(before.into_value(members.from.as_ref()));
        }
        members.list.push((key.into(), Slot::Own(value)));
        None
    }

    /// Removes the member `key`, every repeat of it included, and gives back the last one's value.
    pub fn remove<'k>(&mut self, key: impl Into<AzaJsonString<'k>>) -> Option<Self> {
        let key = key.into();
        let members = self.members()?;
        let mut gone = None;
        let from = members.from.as_ref();
        let removed = members
            .list
            .extract_if(.., |(name, _)| same_name(name.bytes(from), key.bytes()));
        for (_, value) in removed {
            gone = Some(value);
        }
        let gone = gone.map(|value| value.into_value(from));
        if gone.is_some() {
            (members.index, members.scans) = (None, 0);
        }
        gone
    }

    /// Adds an item to the end of this array; `None` when it is no array.
    #[inline]
    pub fn push(&mut self, item: impl Into<Self>) -> Option<()> {
        self.items()?.list.push(Slot::Own(item.into()));
        Some(())
    }

    /// Puts `item` before the array item at `at`, or at the end when `at` is the length; `None` past
    /// it, or when this is no array.
    pub fn insert_item(&mut self, at: usize, item: impl Into<Self>) -> Option<()> {
        let items = self.items()?;
        (at <= items.list.len()).then(|| items.list.insert(at, Slot::Own(item.into())))
    }

    /// Removes the array item at `at`.
    pub fn remove_item(&mut self, at: usize) -> Option<Self> {
        let items = self.items()?;
        let item = (at < items.list.len()).then(|| items.list.remove(at))?;
        Some(item.into_value(items.from.as_ref()))
    }

    /// Whether this is an object.
    #[must_use]
    pub fn is_object(&self) -> bool {
        match &self.0 {
            Part::Kept(document) => matches!(document.root(), AzaJson::Object(_)),
            Part::Object(_) => true,
            _ => false,
        }
    }

    /// Whether this is an array.
    #[must_use]
    pub fn is_array(&self) -> bool {
        match &self.0 {
            Part::Kept(document) => matches!(document.root(), AzaJson::Array(_)),
            Part::Array(_) => true,
            _ => false,
        }
    }

    /// The changed value as a document, to read, select from or keep. A value nothing changed is
    /// handed back as it was.
    #[must_use]
    pub fn into_document(self) -> AzaJsonDocument<'a> {
        enum Rest<'a> {
            Items(Option<ReadFrom>, alloc::vec::IntoIter<Slot<'a>>),
            Members(Option<ReadFrom>, alloc::vec::IntoIter<(Key<'a>, Slot<'a>)>),
        }
        match self.0 {
            Part::Kept(document) => return document,
            Part::Array(_) | Part::Object(_) => {}
            scalar => return scalar.into_scalar().into(),
        }
        let mut out = AzaJsonBuilder::default();
        let mut open: Vec<Rest<'a>> = Vec::new();
        let mut next = Some(self);
        loop {
            match next.take().map(|value| value.0) {
                Some(Part::Kept(document)) => out.document(document),
                Some(Part::Array(items)) => {
                    out.open_array();
                    let items = Arc::unwrap_or_clone(items);
                    open.push(Rest::Items(items.from, items.list.into_iter()));
                }
                Some(Part::Object(members)) => {
                    // It holds a name twice only where what was read did.
                    out.open_as(true, false, false);
                    let members = Arc::unwrap_or_clone(members);
                    open.push(Rest::Members(members.from, members.list.into_iter()));
                }
                Some(scalar) => out.value(scalar.into_scalar()),
                None => {}
            }
            next = match open.last_mut() {
                None => break,
                Some(Rest::Items(from, items)) => {
                    // What nobody changed goes over in one piece.
                    if let (Some(from), Some(&Slot::At(at))) = (&*from, items.as_slice().first()) {
                        let (mut count, mut end) = (0, at);
                        while let Some(&Slot::At(at)) = items.as_slice().get(count)
                            && at == end
                        {
                            (count, end) = (count + 1, from.doc.next(at));
                        }
                        out.stretch(&from.doc, at..end, count, from.reads);
                        items.nth(count - 1);
                    }
                    items.next().map(|item| item.into_value(from.as_ref()))
                }
                Some(Rest::Members(from, members)) => {
                    let first = members.as_slice().first();
                    if let (Some(from), Some(&(Key::At(key), Slot::At(_)))) = (&*from, first) {
                        let (mut count, mut end) = (0, key);
                        while let Some(&(Key::At(key), Slot::At(value))) =
                            members.as_slice().get(count)
                            && key == end
                        {
                            (count, end) = (count + 1, from.doc.next(value));
                        }
                        out.stretch(&from.doc, key..end, count, from.reads);
                        members.nth(count - 1);
                    }
                    members.next().map(|(key, value)| {
                        out.key(key.into_text(from.as_ref()));
                        value.into_value(from.as_ref())
                    })
                }
            };
            if next.is_none() {
                out.close();
                open.pop();
                if open.is_empty() {
                    break;
                }
            }
        }
        out.finish().unwrap_or_else(|| AzaJson::Null.into())
    }
}

impl<'a> From<AzaJsonDocument<'a>> for AzaJsonEditable<'a> {
    fn from(value: AzaJsonDocument<'a>) -> Self {
        Self(Part::Kept(value))
    }
}

impl<'a> From<AzaJson<'a>> for AzaJsonEditable<'a> {
    fn from(value: AzaJson<'a>) -> Self {
        Self(match value {
            AzaJson::Null => Part::Null,
            AzaJson::Bool(value) => Part::Bool(value),
            AzaJson::Number(AzaJsonNumber::Double(value)) => Part::Number(value),
            AzaJson::String(AzaJsonString::Text(text)) => Part::Text(text),
            value if value.is_container() => Part::Kept(value.into()),
            value => Part::Rare(Box::new(value)),
        })
    }
}

impl<'a> From<&'a str> for AzaJsonEditable<'a> {
    fn from(text: &'a str) -> Self {
        Self(Part::Text(text.into()))
    }
}

impl From<String> for AzaJsonEditable<'_> {
    fn from(text: String) -> Self {
        Self(Part::Text(text.into()))
    }
}

impl From<bool> for AzaJsonEditable<'_> {
    fn from(value: bool) -> Self {
        Self(Part::Bool(value))
    }
}

impl From<f64> for AzaJsonEditable<'_> {
    fn from(value: f64) -> Self {
        Self(Part::Number(value))
    }
}

/// Handed over as one word: by way of memory, every other number would take that way too.
#[cold]
#[inline(never)]
fn digits_of(value: i64) -> Box<AzaJson<'static>> {
    let digits = AzaJsonNumber::Exact(alloc::format!("{value}").into());
    Box::new(AzaJson::Number(digits))
}

/// Every digit is kept: an integer no double holds is kept as its digits.
impl From<i64> for AzaJsonEditable<'_> {
    #[inline]
    fn from(value: i64) -> Self {
        const EXACT: u64 = 1 << f64::MANTISSA_DIGITS;
        #[expect(clippy::cast_precision_loss, reason = "the comparisons test the loss")]
        let double = value as f64;
        // Beyond that only a round integer is a double. In i128, because 2^63 cast to i64 saturates to
        // `i64::MAX`, which would pass as exact.
        #[expect(clippy::cast_possible_truncation, reason = "it is the test")]
        let exact = value.unsigned_abs() <= EXACT || double as i128 == i128::from(value);
        if exact {
            return Self(Part::Number(double));
        }
        Self(Part::Rare(digits_of(value)))
    }
}

/// A member's value, written where its container was read.
#[cfg(feature = "serde")]
struct Written<'s, 'a>(&'s Slot<'a>, Option<&'s ReadFrom>);

#[cfg(feature = "serde")]
impl serde::Serialize for Written<'_, '_> {
    fn serialize<S: serde::Serializer>(&self, serializer: S) -> Result<S::Ok, S::Error> {
        match (self.0, self.1) {
            (Slot::Own(value), _) => value.serialize(serializer),
            (&Slot::At(at), Some(from)) => {
                crate::document::view::yy_value(&from.doc, at, from.reads).serialize(serializer)
            }
            (Slot::At(_), None) => serializer.serialize_unit(),
        }
    }
}

#[cfg(feature = "serde")]
impl serde::Serialize for AzaJsonEditable<'_> {
    fn serialize<S: serde::Serializer>(&self, serializer: S) -> Result<S::Ok, S::Error> {
        // What a caller put in is not counted: it grows the text as it comes.
        let room = match &self.0 {
            Part::Kept(document) => return document.serialize(serializer),
            Part::Array(items) => {
                let mut read = items.list.iter().filter_map(Slot::read);
                items.from.as_ref().zip(read.next()).map(|(from, first)| {
                    let last = read.next_back().unwrap_or(first);
                    from.doc.extent(first..from.doc.next(last))
                })
            }
            Part::Object(members) => {
                let mut read = members.list.iter().filter_map(|(key, value)| match key {
                    Key::At(key) => Some((*key, value.read().unwrap_or(*key))),
                    Key::Text(_) | Key::Rare(_) => None,
                });
                members.from.as_ref().zip(read.next()).map(|(from, first)| {
                    let last = read.next_back().unwrap_or(first);
                    from.doc.extent(first.0..from.doc.next(last.1))
                })
            }
            scalar => return scalar.scalar().serialize(serializer),
        };
        let changed = Changed {
            from: self,
            room: room.unwrap_or(0),
        };
        serializer.serialize_newtype_struct(crate::ser::OWN, &changed)
    }
}

/// A container somebody changed, written part by part.
#[cfg(feature = "serde")]
pub(crate) struct Changed<'s, 'a> {
    from: &'s AzaJsonEditable<'a>,
    /// About how many bytes its text takes, as our own writer reads it (`ser::own`).
    pub(crate) room: usize,
}

#[cfg(feature = "serde")]
impl serde::Serialize for Changed<'_, '_> {
    fn serialize<S: serde::Serializer>(&self, serializer: S) -> Result<S::Ok, S::Error> {
        use serde::ser::SerializeMap;
        match &self.from.0 {
            Part::Kept(document) => document.serialize(serializer),
            Part::Array(items) => {
                let from = items.from.as_ref();
                serializer.collect_seq(items.list.iter().map(|item| Written(item, from)))
            }
            Part::Object(members) => {
                let from = members.from.as_ref();
                let mut map = serializer.serialize_map(Some(members.list.len()))?;
                for (key, value) in &members.list {
                    let key = AzaJsonString::from_wtf8(key.bytes(from).into());
                    map.serialize_entry(&crate::ser::Text(&key), &Written(value, from))?;
                }
                map.end()
            }
            scalar => scalar.scalar().serialize(serializer),
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use alloc::collections::BTreeMap;

    fn read(text: &str) -> AzaJsonEditable<'_> {
        crate::parse(text).expect("a value").value.into()
    }

    #[test]
    fn a_change_keeps_everything_else_where_it_was() {
        let mut root = read(r#"{"a":[1,{"b":[2,3]}],"k":"v","a2":null}"#);
        *root.pointer_mut("/a/1/b/0").expect("named") = "x".into();
        assert!(root.item_mut(0).is_none(), "an object has no items");
        assert_eq!(
            root.insert("k", 5_i64).map(AzaJsonEditable::into_document),
            Some(crate::parse("\"v\"").unwrap().value)
        );
        assert!(root.remove("a2").is_some() && root.remove("a2").is_none());
        root.insert("new", AzaJsonEditable::array());
        let new = root.member_mut("new").expect("inserted");
        assert!(new.push(9_007_199_254_740_993_i64).is_some());
        assert!(new.insert_item(0, false).is_some() && new.insert_item(3, false).is_none());
        #[cfg(feature = "serde")]
        assert_eq!(
            crate::to_string(&root).unwrap(),
            r#"{"a":[1,{"b":["x",3]}],"k":5,"new":[false,9007199254740993]}"#
        );
        assert_eq!(
            root.into_document(),
            crate::parse(r#"{"a":[1,{"b":["x",3]}],"k":5,"new":[false,9007199254740993]}"#)
                .unwrap()
                .value
        );
    }

    /// Whichever way it is stored: what a caller puts in is what the changed value holds.
    #[test]
    fn every_scalar_is_kept_as_it_was_put_in() {
        let text = r#"[null,true,"x","\ud800",1.5,123456789012345678901234567890,{"\udc00":2}]"#;
        let parser = crate::AzaJsonParser {
            exact_numbers: true,
            ..crate::AzaJsonParser::default()
        };
        let read = parser.parse(text).expect("a value").value;
        let mut built = AzaJsonEditable::array();
        let AzaJson::Array(items) = read.root() else {
            panic!("a list");
        };
        for item in items.iter() {
            built.push(item).expect("a list");
        }
        let half = AzaJsonString::from_wtf8(b"\xed\xb0\x80"[..].into());
        let mut object = AzaJsonEditable::object();
        let two = AzaJson::Number(AzaJsonNumber::Exact("2".into()));
        object.insert(half.clone(), two);
        assert!(object.member_mut(half).is_some());
        *built.item_mut(6).expect("the object") = object;
        let copy = built.clone();
        for built in [built, copy] {
            #[cfg(feature = "serde")]
            assert_eq!(
                crate::to_string(&built).unwrap(),
                crate::to_string(&read).unwrap()
            );
            assert_eq!(built.into_document(), read);
        }
    }

    #[test]
    fn a_name_means_its_last_repeat_and_removing_takes_all() {
        let mut root = read(r#"{"a":1,"b":2,"a":3}"#);
        assert_eq!(
            root.member_mut("a")
                .cloned()
                .map(AzaJsonEditable::into_document),
            Some(crate::parse("3").unwrap().value)
        );
        root.remove("a");
        assert_eq!(
            root.into_document(),
            crate::parse(r#"{"b":2}"#).unwrap().value
        );
    }

    /// A copy shares what is unpacked, so each must still read as it was when it was taken.
    #[test]
    fn a_kept_version_never_sees_a_later_change() {
        let text =
            |value: &AzaJsonEditable<'_>| alloc::format!("{:?}", value.clone().into_document());
        let mut root = read(r#"{"a":{"b":[1,2]},"k":1}"#);
        let mut versions = Vec::new();
        for step in 0..4_i64 {
            let before = text(&root);
            versions.push((root.clone(), before));
            match step {
                0 => assert!(root.insert("k", step).is_some()),
                1 => root
                    .pointer_mut("/a/b")
                    .and_then(|list| list.push(step))
                    .expect("a list"),
                2 => assert!(root.pointer_mut("/a").and_then(|a| a.remove("b")).is_some()),
                _ => *root.member_mut("a").expect("a member") = "gone".into(),
            }
            for (version, then) in &versions {
                assert_eq!(&text(version), then);
                assert_ne!(&text(&root), then);
            }
        }
    }

    /// Narrow and wide objects, built and read, against a map given the same calls.
    #[test]
    fn a_wide_object_answers_as_a_map_does() {
        let mut object = AzaJsonEditable::object();
        let mut map: BTreeMap<String, i64> = BTreeMap::new();
        let mut seed = 0x51_7cc1_b727_220a_u64;
        for step in 0..4000_i64 {
            seed ^= seed << 13;
            seed ^= seed >> 7;
            seed ^= seed << 17;
            let key = alloc::format!("k{}", seed % 90);
            if seed >> 40 & 7 == 0 {
                assert_eq!(object.remove(&*key).is_some(), map.remove(&key).is_some());
            } else {
                let replaced = object.insert(key.clone(), step).is_some();
                assert_eq!(replaced, map.insert(key, step).is_some());
            }
        }
        let document = object.into_document();
        let AzaJson::Object(members) = document.root() else {
            panic!("an object");
        };
        assert_eq!(members.len(), map.len());
        for (key, value) in members.members() {
            #[expect(clippy::cast_precision_loss, reason = "small")]
            let want = map[key.as_str().unwrap()] as f64;
            assert_eq!(value, AzaJson::Number(crate::AzaJsonNumber::Double(want)));
        }
    }
}
