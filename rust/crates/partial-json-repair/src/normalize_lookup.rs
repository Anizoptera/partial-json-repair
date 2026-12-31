//! Resolve explicit domain names without application defaults, coercion or truthy-value filtering.

use crate::{AzaJson, AzaJsonDocument, AzaJsonNumber, AzaJsonString, AzaJsonText};
use alloc::collections::BTreeMap;
use alloc::string::String;

/// A caller-declared scalar replacement; containers and undefined cannot enter a lookup table.
#[derive(Clone, Debug)]
pub enum AzaJsonNormalizationLiteral<'a> {
    /// An explicit null replacement, distinct from an unmapped source.
    Null,
    /// A boolean replacement, including false.
    Bool(bool),
    /// A numeric replacement, preserving exact magnitudes when declared as exact numbers.
    Number(AzaJsonNumber<'a>),
    /// Text, including empty text or lone UTF-16 surrogates.
    String(AzaJsonString<'a>),
}

impl AzaJsonNormalizationLiteral<'_> {
    fn to_owned_value(&self) -> AzaJsonDocument<'static> {
        // Returned readings own their data; the reusable declaration never lends output storage.
        AzaJsonDocument::from(match self {
            Self::Null => AzaJson::Null,
            Self::Bool(value) => AzaJson::Bool(*value),
            Self::Number(value) => AzaJson::Number(*value),
            Self::String(value) => AzaJson::String(value.lend()),
        })
        .into_owned()
    }
}

impl<'a> From<&'a str> for AzaJsonNormalizationLiteral<'a> {
    fn from(value: &'a str) -> Self {
        Self::String(value.into())
    }
}
impl From<String> for AzaJsonNormalizationLiteral<'_> {
    fn from(value: String) -> Self {
        Self::String(AzaJsonString::from(value))
    }
}
impl<'a> From<AzaJsonString<'a>> for AzaJsonNormalizationLiteral<'a> {
    fn from(value: AzaJsonString<'a>) -> Self {
        Self::String(value)
    }
}
impl<'a> From<AzaJsonNumber<'a>> for AzaJsonNormalizationLiteral<'a> {
    fn from(value: AzaJsonNumber<'a>) -> Self {
        Self::Number(value)
    }
}
impl From<bool> for AzaJsonNormalizationLiteral<'_> {
    fn from(value: bool) -> Self {
        Self::Bool(value)
    }
}
impl From<f64> for AzaJsonNormalizationLiteral<'_> {
    fn from(value: f64) -> Self {
        Self::Number(AzaJsonNumber::Double(value))
    }
}
impl From<i32> for AzaJsonNormalizationLiteral<'_> {
    fn from(value: i32) -> Self {
        Self::from(f64::from(value))
    }
}
impl From<u32> for AzaJsonNormalizationLiteral<'_> {
    fn from(value: u32) -> Self {
        Self::from(f64::from(value))
    }
}

/// An immutable exact-key lookup table; duplicate declarations keep their last replacement.
#[derive(Debug)]
pub struct AzaJsonNormalizationLookup<'a> {
    values: BTreeMap<AzaJsonString<'a>, AzaJsonNormalizationLiteral<'a>>,
}

impl<'a> AzaJsonNormalizationLookup<'a> {
    /// Declare a table without copying borrowed keys or scalar text.
    pub fn new<'key: 'a, 'value: 'a, Key, Value>(
        values: impl IntoIterator<Item = (Key, Value)>,
    ) -> Self
    where
        Key: Into<AzaJsonString<'key>>,
        Value: Into<AzaJsonNormalizationLiteral<'value>>,
    {
        // Independent loans allow owned keys with borrowed values, and the reverse.
        let values = values
            .into_iter()
            .map(
                |(key, value)| -> (AzaJsonString<'a>, AzaJsonNormalizationLiteral<'a>) {
                    (key.into(), value.into())
                },
            )
            .collect();
        Self { values }
    }

    pub(super) fn read(&self, key: AzaJsonText<'_>) -> Option<AzaJsonDocument<'static>> {
        self.values
            .get(&AzaJsonString::from(key))
            .map(AzaJsonNormalizationLiteral::to_owned_value)
    }
}
