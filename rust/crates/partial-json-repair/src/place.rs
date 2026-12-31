//! Steps into a parsed value that build nothing on the way.

use crate::document::view::Place;
use crate::{AzaJson, AzaJsonDocument, AzaJsonNumber};

/// Where a value of a document stands, for a caller who looks for one inside another.
///
/// Two words that own nothing. An [`AzaJson`] is what is found there, ready to match on, and to build one at
/// each step of a longer way costs more than to find the next. So go by places and ask the last one for
/// what it holds:
///
/// ```
/// let order = partial_json_repair::parse(r#"{"items":[{"id":7,"name":"tea"}]}"#)?.value;
/// let item = order.get("items").and_then(|items| items.item(0));
/// assert_eq!(item.and_then(|item| item.get("id")?.number()), Some(7.0));
/// assert_eq!(item.and_then(|item| item.get("name")?.text()), Some("tea"));
/// # Ok::<(), Box<partial_json_repair::AzaJsonFailed<'static, partial_json_repair::AzaJsonParseFailure<'static>>>>(())
/// ```
#[derive(Clone, Copy)]
pub struct AzaJsonPlace<'v>(Place<'v>);

impl AzaJsonDocument<'_> {
    /// Where the value of member `key` stands (the last one when it repeats), when this is an object.
    #[must_use]
    #[inline(always)]
    pub fn get(&self, key: &str) -> Option<AzaJsonPlace<'_>> {
        self.place()?.named(key.as_bytes()).map(AzaJsonPlace)
    }

    /// Where item `index` stands, when this is an array.
    #[must_use]
    #[inline(always)]
    pub fn item(&self, index: usize) -> Option<AzaJsonPlace<'_>> {
        self.place()?.item(index).map(AzaJsonPlace)
    }
}

impl<'v> AzaJsonPlace<'v> {
    /// Where the value of member `key` stands (the last one when it repeats), when an object stands here.
    // Inlined: the print of a constant name is then worked out by the compiler.
    #[must_use]
    #[inline(always)]
    pub fn get(self, key: &str) -> Option<Self> {
        self.0.named(key.as_bytes()).map(Self)
    }

    /// Where item `index` stands, when an array stands here.
    #[must_use]
    #[inline(always)]
    pub fn item(self, index: usize) -> Option<Self> {
        self.0.item(index).map(Self)
    }

    /// The value here, to match on and read.
    #[must_use]
    #[inline]
    pub fn value(self) -> AzaJson<'v> {
        self.0.value()
    }

    /// The number here. `None` for any other value, and for a number a double does not hold: its digits are
    /// in [`Self::value`].
    #[must_use]
    #[inline(always)]
    pub fn number(self) -> Option<f64> {
        let (doc, at, reads) = self.0.open();
        if !reads.exact {
            return doc.double_at(at);
        }
        self.written_double()
    }

    #[cold]
    fn written_double(self) -> Option<f64> {
        match self.value() {
            AzaJson::Number(AzaJsonNumber::Double(double)) => Some(double),
            _ => None,
        }
    }

    /// The text of the string here. `None` for any other value, and for a string holding a lone surrogate.
    #[must_use]
    #[inline]
    pub fn text(self) -> Option<&'v str> {
        let (doc, at, _) = self.0.open();
        (doc.kind(at) == crate::yy::Kind::Str)
            .then(|| doc.text(at))
            .flatten()
    }
}

/// As the value that stands here.
impl core::fmt::Debug for AzaJsonPlace<'_> {
    fn fmt(&self, f: &mut core::fmt::Formatter<'_>) -> core::fmt::Result {
        self.value().fmt(f)
    }
}

#[cfg(test)]
mod tests {
    use alloc::format;

    use super::AzaJsonPlace;
    use crate::{AzaJson, AzaJsonDocument, AzaJsonParser, canonical_of};

    /// Every place says what the value there says, and leads where it leads.
    fn same(place: Option<AzaJsonPlace<'_>>, value: Option<&AzaJson<'_>>, met: &mut usize) {
        let (Some(place), Some(value)) = (place, value) else {
            assert!(
                place.is_none() && value.is_none(),
                "{place:?} for {value:?}"
            );
            return;
        };
        *met += 1;
        assert_eq!(canonical_of(&place.value()), canonical_of(value));
        assert_eq!(place.text(), value.text().as_deref());
        let double = match value {
            AzaJson::Number(crate::AzaJsonNumber::Double(double)) => Some(*double),
            _ => None,
        };
        assert_eq!(place.number(), double);
        for key in ["a", "b", "a longer name", "", "none"] {
            same(place.get(key), value.get(key).as_ref(), met);
        }
        for index in 0..4 {
            same(place.item(index), value.item(index).as_ref(), met);
        }
    }

    fn places_of(document: &AzaJsonDocument<'_>) -> usize {
        let (root, mut met) = (document.root(), 0);
        for key in ["a", "b", "a longer name", "", "none"] {
            same(document.get(key), root.get(key).as_ref(), &mut met);
        }
        for index in 0..4 {
            same(document.item(index), root.item(index).as_ref(), &mut met);
        }
        met
    }

    #[test]
    fn a_place_says_what_the_value_there_says() {
        let item = r#"{"a":1,"b":"x","a longer name":[1.5,"\ud800",{"":null}],"a":[true,-2e300]}"#;
        let clean = format!("[{item},{{\"b\":{item}}},\"y\"]");
        // Read in place, and by the reader for damage, which stores what it reads another way.
        for text in [clean.clone(), clean.replace("null", "None")] {
            for exact_numbers in [false, true] {
                let parser = AzaJsonParser {
                    exact_numbers,
                    ..AzaJsonParser::default()
                };
                let read = parser.parse(text.as_str()).expect("a value").value;
                assert_eq!(places_of(&read), 22, "{text}");
                assert_eq!(places_of(&read.into_owned()), 22, "{text}");
            }
        }
        // Enough lookups for a table, which then answers.
        let read = crate::parse(clean.as_str()).expect("clean").value;
        for _ in 0..50 {
            assert_eq!(places_of(&read), 22);
        }
    }

    #[test]
    fn nothing_stands_inside_a_scalar() {
        for text in ["1", "\"a\"", "null", "[]", "{}"] {
            let read = crate::parse(text).expect("clean").value;
            assert_eq!(places_of(&read), 0, "{text}");
        }
    }
}
