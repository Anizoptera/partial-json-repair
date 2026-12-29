//! A recovered value a caller changes and writes back: insert, replace, remove, build.
//!
//! Job: rewrite part of a stored document (a setting, one field of a record). Only the containers on
//! the way to a change are unpacked; every other value stays where the parse put it, so opening a
//! large document for one edit costs its outer members, and writing copies the rest as it was read.

use alloc::string::String;
use alloc::vec::Vec;

use crate::document::key_index::KeyIndex;
use crate::document::store::INDEXED;
use crate::{AzaJson, AzaJsonBuilder, AzaJsonDocument, AzaJsonString};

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

#[derive(Clone, Debug)]
enum Part<'a> {
    /// As it was read: nothing under it has changed.
    Kept(AzaJsonDocument<'a>),
    /// A caller's own string, number, literal or `null`, never a container: a document for each
    /// would cost several allocations to hold one word.
    Scalar(AzaJson<'a>),
    Array(Vec<AzaJsonEditable<'a>>),
    Object(Members<'a>),
}

/// An unpacked object. A repeated key keeps every member, and its name means the last one, as in
/// every other read.
#[derive(Clone, Debug, Default)]
struct Members<'a> {
    list: Vec<(AzaJsonString<'a>, AzaJsonEditable<'a>)>,
    /// Finds a member of a wide object by key; `None` until enough lookups scanned the list to pay
    /// for it, and after a removal moved the members.
    index: Option<KeyIndex>,
    scans: usize,
}

impl<'a> Members<'a> {
    fn position(&mut self, key: &AzaJsonString<'_>) -> Option<usize> {
        let list = &self.list;
        let key_at = |at: usize| list.get(at).map(|(key, _)| key.bytes());
        if let Some(index) = &self.index {
            return index.get(key, &key_at);
        }
        self.scans += 1;
        if list.len() > INDEXED && self.scans > INDEXED {
            let mut index = KeyIndex::default();
            // A repeated key has two places and the index one: such an object is scanned.
            if list
                .iter()
                .enumerate()
                .all(|(at, (key, _))| index.claim(key, at, &key_at).is_none())
            {
                let at = index.get(key, &key_at);
                self.index = Some(index);
                return at;
            }
            self.scans = 0;
        }
        list.iter()
            .rposition(|(name, _)| name.bytes() == key.bytes())
    }

    fn append(&mut self, key: AzaJsonString<'a>, value: AzaJsonEditable<'a>) {
        let at = self.list.len();
        self.list.push((key, value));
        if let Some(index) = &mut self.index {
            let list = &self.list;
            index.claim(&list[at].0, at, &|at: usize| {
                list.get(at).map(|(key, _)| key.bytes())
            });
        }
    }
}

impl<'a> AzaJsonEditable<'a> {
    /// An empty array.
    #[must_use]
    pub const fn array() -> Self {
        Self(Part::Array(Vec::new()))
    }

    /// An empty object.
    #[must_use]
    pub fn object() -> Self {
        Self(Part::Object(Members::default()))
    }

    /// Unpacks this container, if it is one and still packed.
    fn unpack(&mut self) {
        let Part::Kept(document) = &self.0 else {
            return;
        };
        if let Some(part) = match document.root() {
            AzaJson::Array(_) => {
                let mut items = Vec::new();
                document.each_child(|_, item| items.push(Self(Part::Kept(item))));
                Some(Part::Array(items))
            }
            AzaJson::Object(_) => {
                let mut list = Vec::new();
                document.each_child(|key, value| {
                    list.push((key.unwrap_or(AzaJsonString::EMPTY), Self(Part::Kept(value))));
                });
                Some(Part::Object(Members {
                    list,
                    ..Members::default()
                }))
            }
            _ => None,
        } {
            self.0 = part;
        }
    }

    fn items(&mut self) -> Option<&mut Vec<Self>> {
        self.unpack();
        match &mut self.0 {
            Part::Array(items) => Some(items),
            _ => None,
        }
    }

    fn members(&mut self) -> Option<&mut Members<'a>> {
        self.unpack();
        match &mut self.0 {
            Part::Object(members) => Some(members),
            _ => None,
        }
    }

    /// The member under `key`, to change or replace (`*member = value.into()`); `None` when this is
    /// no object or has no such member.
    pub fn member_mut<'k>(&mut self, key: impl Into<AzaJsonString<'k>>) -> Option<&mut Self> {
        let members = self.members()?;
        let at = members.position(&key.into())?;
        members.list.get_mut(at).map(|(_, value)| value)
    }

    /// The array item at `at`, to change or replace.
    pub fn item_mut(&mut self, at: usize) -> Option<&mut Self> {
        self.items()?.get_mut(at)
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
        if let Some(at) = members.position(&key) {
            return Some(core::mem::replace(&mut members.list[at].1, value));
        }
        members.append(key, value);
        None
    }

    /// Removes the member `key`, every repeat of it included, and gives back the last one's value.
    pub fn remove<'k>(&mut self, key: impl Into<AzaJsonString<'k>>) -> Option<Self> {
        let key = key.into();
        let members = self.members()?;
        let mut gone = None;
        let removed = members
            .list
            .extract_if(.., |(name, _)| name.bytes() == key.bytes());
        for (_, value) in removed {
            gone = Some(value);
        }
        if gone.is_some() {
            (members.index, members.scans) = (None, 0);
        }
        gone
    }

    /// Adds an item to the end of this array; `None` when it is no array.
    pub fn push(&mut self, item: impl Into<Self>) -> Option<()> {
        self.items()?.push(item.into());
        Some(())
    }

    /// Puts `item` before the array item at `at`, or at the end when `at` is the length; `None` past
    /// it, or when this is no array.
    pub fn insert_item(&mut self, at: usize, item: impl Into<Self>) -> Option<()> {
        let items = self.items()?;
        (at <= items.len()).then(|| items.insert(at, item.into()))
    }

    /// Removes the array item at `at`.
    pub fn remove_item(&mut self, at: usize) -> Option<Self> {
        let items = self.items()?;
        (at < items.len()).then(|| items.remove(at))
    }

    /// Whether this is an object.
    #[must_use]
    pub fn is_object(&self) -> bool {
        match &self.0 {
            Part::Kept(document) => matches!(document.root(), AzaJson::Object(_)),
            Part::Object(_) => true,
            Part::Array(_) | Part::Scalar(_) => false,
        }
    }

    /// Whether this is an array.
    #[must_use]
    pub fn is_array(&self) -> bool {
        match &self.0 {
            Part::Kept(document) => matches!(document.root(), AzaJson::Array(_)),
            Part::Array(_) => true,
            Part::Object(_) | Part::Scalar(_) => false,
        }
    }

    /// The changed value as a document, to read, select from or keep. A value nothing changed is
    /// handed back as it was.
    #[must_use]
    pub fn into_document(self) -> AzaJsonDocument<'a> {
        enum Rest<'a> {
            Items(alloc::vec::IntoIter<AzaJsonEditable<'a>>),
            Members(alloc::vec::IntoIter<(AzaJsonString<'a>, AzaJsonEditable<'a>)>),
        }
        match self.0 {
            Part::Kept(document) => return document,
            Part::Scalar(value) => return value.into(),
            Part::Array(_) | Part::Object(_) => {}
        }
        let mut out = AzaJsonBuilder::default();
        let mut open: Vec<Rest<'a>> = Vec::new();
        let mut next = Some(self);
        loop {
            match next.take().map(|value| value.0) {
                Some(Part::Kept(document)) => out.document(document),
                Some(Part::Scalar(value)) => out.value(value),
                Some(Part::Array(items)) => {
                    out.open_array();
                    open.push(Rest::Items(items.into_iter()));
                }
                Some(Part::Object(members)) => {
                    out.open_object();
                    open.push(Rest::Members(members.list.into_iter()));
                }
                None => {}
            }
            next = match open.last_mut() {
                None => break,
                Some(Rest::Items(items)) => items.next(),
                Some(Rest::Members(members)) => members.next().map(|(key, value)| {
                    out.key(key);
                    value
                }),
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
        Self(if value.is_container() {
            Part::Kept(value.into())
        } else {
            Part::Scalar(value)
        })
    }
}

impl<'a> From<&'a str> for AzaJsonEditable<'a> {
    fn from(text: &'a str) -> Self {
        AzaJson::String(text.into()).into()
    }
}

impl From<String> for AzaJsonEditable<'_> {
    fn from(text: String) -> Self {
        AzaJson::String(AzaJsonString::Text(text.into())).into()
    }
}

impl From<bool> for AzaJsonEditable<'_> {
    fn from(value: bool) -> Self {
        AzaJson::Bool(value).into()
    }
}

impl From<f64> for AzaJsonEditable<'_> {
    fn from(value: f64) -> Self {
        AzaJson::Number(crate::AzaJsonNumber::Double(value)).into()
    }
}

/// Every digit is kept: an integer no double holds is kept as its digits.
impl From<i64> for AzaJsonEditable<'_> {
    fn from(value: i64) -> Self {
        #[expect(
            clippy::cast_precision_loss,
            clippy::cast_possible_truncation,
            reason = "the comparison tests the loss"
        )]
        // In i128, because 2^63 cast to i64 saturates to `i64::MAX`, which would pass as exact.
        let double = (value as f64, (value as f64) as i128 == i128::from(value));
        AzaJson::Number(match double {
            (double, true) => crate::AzaJsonNumber::Double(double),
            (_, false) => crate::AzaJsonNumber::Exact(alloc::format!("{value}").into()),
        })
        .into()
    }
}

#[cfg(feature = "serde")]
impl serde::Serialize for AzaJsonEditable<'_> {
    fn serialize<S: serde::Serializer>(&self, serializer: S) -> Result<S::Ok, S::Error> {
        use serde::ser::SerializeMap;
        match &self.0 {
            Part::Kept(document) => document.serialize(serializer),
            Part::Scalar(value) => value.serialize(serializer),
            Part::Array(items) => serializer.collect_seq(items),
            Part::Object(members) => {
                let mut map = serializer.serialize_map(Some(members.list.len()))?;
                for (key, value) in &members.list {
                    map.serialize_entry(&crate::ser::Text(key), value)?;
                }
                map.end()
            }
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
