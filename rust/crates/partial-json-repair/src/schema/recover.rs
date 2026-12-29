//! Schemas from Rust types: `AzaJsonRecover` gives a type's JSON Schema, which compiles into the same
//! `AzaJsonSchema` a runtime schema does, so a derived type and a schema text can never disagree
//! about one shape (docs/API.md "Typed recovery"). `#[derive(AzaJsonRecover)]` writes the impl.

use crate::value::{AzaJson, AzaJsonBuilder, AzaJsonDocument, AzaJsonString};
use alloc::borrow::ToOwned;
use alloc::boxed::Box;
use alloc::collections::BTreeMap;
use alloc::string::String;
use alloc::vec::Vec;

/// A type whose JSON shape is known, as a JSON Schema value.
pub trait AzaJsonRecover {
    /// This type's schema. Named types register themselves in `defs` and return a `$ref`, so a
    /// recursive type (`struct Node { children: Vec<Node> }`) terminates.
    fn json_schema(defs: &mut AzaJsonSchemaDefs) -> AzaJsonDocument<'static>;
}

/// The named definitions collected while building one schema.
#[derive(Debug, Default)]
pub struct AzaJsonSchemaDefs {
    /// Keyed by type name. `None` while that type's schema is being built, so a recursive mention
    /// returns its `$ref` instead of recursing.
    defs: BTreeMap<String, Option<AzaJsonDocument<'static>>>,
}

fn object<K: Into<AzaJsonString<'static>>>(
    entries: impl IntoIterator<Item = (K, AzaJsonDocument<'static>)>,
) -> AzaJsonDocument<'static> {
    let mut out = AzaJsonBuilder::default();
    out.open_object();
    for (key, value) in entries {
        out.key(key.into());
        out.document(value);
    }
    out.close();
    out.finish().unwrap_or_else(|| AzaJson::Null.into())
}

fn array(items: impl IntoIterator<Item = AzaJsonDocument<'static>>) -> AzaJsonDocument<'static> {
    AzaJsonDocument::array_of(items)
}

fn text(value: &str) -> AzaJsonDocument<'static> {
    AzaJson::String(value.to_owned().into()).into()
}

fn typed(name: &str) -> AzaJsonDocument<'static> {
    object([("type", text(name))])
}

impl AzaJsonSchemaDefs {
    /// Registers `T` under its type name with the schema `body` builds, once, and returns its `$ref`.
    pub fn define<T: ?Sized>(
        &mut self,
        body: impl FnOnce(&mut Self) -> AzaJsonDocument<'static>,
    ) -> AzaJsonDocument<'static> {
        let name = core::any::type_name::<T>().to_owned();
        let reference = object([("$ref", text(&alloc::format!("#/$defs/{}", escape(&name))))]);
        if !self.defs.contains_key(&name) {
            self.defs.insert(name.clone(), None);
            let schema = body(self);
            self.defs.insert(name, Some(schema));
        }
        reference
    }

    /// An object with these members; `required` members must be present, `closed` forbids others.
    pub fn object(
        members: impl IntoIterator<Item = (&'static str, AzaJsonDocument<'static>, bool)>,
        closed: bool,
    ) -> AzaJsonDocument<'static> {
        let mut properties = Vec::new();
        let mut required = Vec::new();
        for (name, schema, needed) in members {
            if needed {
                required.push(text(name));
            }
            properties.push((name, schema));
        }
        let mut entries = alloc::vec![
            ("type", text("object")),
            ("properties", object(properties)),
            ("required", array(required)),
        ];
        if closed {
            entries.push(("additionalProperties", AzaJson::Bool(false).into()));
        }
        object(entries)
    }

    /// One of these strings (a unit-variant enum).
    pub fn enumeration(names: impl IntoIterator<Item = &'static str>) -> AzaJsonDocument<'static> {
        object([("enum", array(names.into_iter().map(text)))])
    }

    /// `schema`, which a partial shows only once complete (`#[recover(atomic)]`).
    #[must_use]
    pub fn atomic(schema: AzaJsonDocument<'static>) -> AzaJsonDocument<'static> {
        with(schema, "x-atomic", AzaJson::Bool(true).into())
    }

    /// An object `schema` that a partial shows only once these members are complete
    /// (`#[recover(gate)]` fields).
    pub fn gated(
        schema: AzaJsonDocument<'static>,
        names: impl IntoIterator<Item = &'static str>,
    ) -> AzaJsonDocument<'static> {
        let names: Vec<_> = names.into_iter().map(text).collect();
        if names.is_empty() {
            return schema;
        }
        with(schema, "x-gate", array(names))
    }

    /// `null` only (a unit struct).
    #[must_use]
    pub fn null() -> AzaJsonDocument<'static> {
        typed("null")
    }
}

/// `schema` with one more keyword. A `$ref` schema takes it as a sibling, which JSON Schema 2020-12 reads
/// alongside the reference.
fn with(
    schema: AzaJsonDocument<'static>,
    keyword: &str,
    value: AzaJsonDocument<'static>,
) -> AzaJsonDocument<'static> {
    let mut out = AzaJsonBuilder::default();
    {
        // A copy only for a schema that is no object (a boolean schema), which takes no keyword.
        let AzaJson::Object(members) = schema.root() else {
            return schema.clone();
        };
        out.open_object();
        for (key, member) in members.members() {
            out.key(key.clone());
            out.value(member);
        }
        out.key(keyword.to_owned().into());
        out.value(value.root());
        out.close();
    }
    // Detached because it borrowed `schema`; building a type's schema runs once per reading.
    out.finish()
        .map_or_else(|| AzaJson::Null.into(), AzaJsonDocument::into_owned)
}

/// A type name as one JSON Pointer token.
fn escape(name: &str) -> String {
    name.replace('~', "~0").replace('/', "~1")
}

/// `T`'s JSON Schema as a value, for the parser's schema calls (`project_with`, `project_partial`).
/// A parser keeps readings by content, so building it again per call costs a comparison, not a
/// reading.
#[must_use]
pub fn schema_of<T: AzaJsonRecover + ?Sized>() -> AzaJsonDocument<'static> {
    let mut defs = AzaJsonSchemaDefs::default();
    let root = T::json_schema(&mut defs);
    let named = defs
        .defs
        .into_iter()
        .filter_map(|(name, schema)| Some((name, schema?)));
    object([("allOf", array([root])), ("$defs", object(named))])
}

macro_rules! typed_impl {
    ($name:literal: $($ty:ty),+) => {$(
        impl AzaJsonRecover for $ty {
            fn json_schema(_: &mut AzaJsonSchemaDefs) -> AzaJsonDocument<'static> {
                typed($name)
            }
        }
    )+};
}

typed_impl!("boolean": bool);
typed_impl!("integer": i8, i16, i32, i64, i128, isize, u8, u16, u32, u64, u128, usize);
typed_impl!("number": f32, f64);
typed_impl!("string": str, String, char);

impl<T: AzaJsonRecover + ?Sized> AzaJsonRecover for &T {
    fn json_schema(defs: &mut AzaJsonSchemaDefs) -> AzaJsonDocument<'static> {
        T::json_schema(defs)
    }
}

impl<T: AzaJsonRecover + ?Sized> AzaJsonRecover for Box<T> {
    fn json_schema(defs: &mut AzaJsonSchemaDefs) -> AzaJsonDocument<'static> {
        T::json_schema(defs)
    }
}

impl<T: AzaJsonRecover> AzaJsonRecover for Option<T> {
    /// `null` or `T`: serde reads `null` as `None`.
    fn json_schema(defs: &mut AzaJsonSchemaDefs) -> AzaJsonDocument<'static> {
        object([("anyOf", array([typed("null"), T::json_schema(defs)]))])
    }
}

impl<T: AzaJsonRecover> AzaJsonRecover for Vec<T> {
    fn json_schema(defs: &mut AzaJsonSchemaDefs) -> AzaJsonDocument<'static> {
        object([("type", text("array")), ("items", T::json_schema(defs))])
    }
}

impl<T: AzaJsonRecover> AzaJsonRecover for [T] {
    fn json_schema(defs: &mut AzaJsonSchemaDefs) -> AzaJsonDocument<'static> {
        Vec::<T>::json_schema(defs)
    }
}

impl<K, V: AzaJsonRecover> AzaJsonRecover for BTreeMap<K, V> {
    /// Any keys, each value a `V`.
    fn json_schema(defs: &mut AzaJsonSchemaDefs) -> AzaJsonDocument<'static> {
        object([
            ("type", text("object")),
            ("additionalProperties", V::json_schema(defs)),
        ])
    }
}

#[cfg(feature = "std")]
impl<K, V: AzaJsonRecover, S> AzaJsonRecover for std::collections::HashMap<K, V, S> {
    fn json_schema(defs: &mut AzaJsonSchemaDefs) -> AzaJsonDocument<'static> {
        BTreeMap::<K, V>::json_schema(defs)
    }
}
