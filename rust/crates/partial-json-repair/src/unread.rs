//! What a typed read left unread: the members the type has no field for.
//!
//! Job: a reader of someone else's log must see a format change the day it ships, while its types
//! go on reading the fields they know. Only a type's own `Deserialize` knows what it skips, so the
//! read runs through `serde_ignored`, and the skipped places are then located by an ordinary
//! selection, which costs nothing when there are none.

use alloc::vec::Vec;

use serde_ignored::Path;

use crate::report::AzaJsonSourcePath;
use crate::{
    AzaJsonConverted, AzaJsonInput, AzaJsonParser, AzaJsonPathSegment, AzaJsonPathStep,
    AzaJsonSpan, AzaJsonSuccess, AzaJsonTypedFailure,
};

/// A member the type has no field for.
#[derive(Clone, Debug, PartialEq)]
pub struct AzaJsonUnreadMember<'a> {
    /// The keys and indexes that lead to it.
    pub path: AzaJsonSourcePath<'static>,
    /// Where its value stands in the input; `None` when it could not be found again.
    pub span: Option<AzaJsonSpan>,
    /// Its value exactly as the input spells it; `None` when the input is not UTF-8 or `span` is.
    pub source: Option<&'a str>,
}

/// A typed value and what its type did not take.
#[derive(Clone, Debug, PartialEq)]
pub struct AzaJsonReadInPart<'a, T> {
    /// The typed value, as `parse_typed` gives it.
    pub converted: AzaJsonConverted<'static, T>,
    /// The members the type has no field for, in source order. A member inside one of them is not
    /// listed again. A type that buffers what it reads (`#[serde(flatten)]`, an untagged or
    /// internally tagged enum) skips members without telling, so nothing under it is listed.
    pub unread: Vec<AzaJsonUnreadMember<'a>>,
}

impl AzaJsonParser {
    /// [`Self::parse_typed`], and every member the type has no field for: its path, its place and
    /// its text. For JSON held in a string field, call it again on that string.
    ///
    /// ```
    /// #[derive(serde::Deserialize)]
    /// struct Event {
    ///     id: u32,
    /// }
    /// let read = partial_json_repair::AzaJsonParser::default()
    ///     .parse_typed_listing_unread::<Event>(r#"{"id":1,"usage":{"cached":3}}"#)?;
    /// assert_eq!(read.value.converted.value.id, 1);
    /// assert_eq!(read.value.unread[0].source, Some(r#"{"cached":3}"#));
    /// # Ok::<(), partial_json_repair::AzaJsonTypedFailure<'static>>(())
    /// ```
    ///
    /// # Errors
    /// As [`Self::parse_typed`].
    pub fn parse_typed_listing_unread<'a, T: serde::de::DeserializeOwned>(
        &self,
        input: impl Into<AzaJsonInput<'a>>,
    ) -> Result<AzaJsonSuccess<'a, AzaJsonReadInPart<'a, T>>, AzaJsonTypedFailure<'a>> {
        let input = input.into();
        let mut skipped: Vec<AzaJsonSourcePath<'static>> = Vec::new();
        let read = self.parse_typed::<Listing<T>>(input)?;
        let AzaJsonConverted { value, replaced } = read.value;
        skipped.extend(value.skipped);
        let unread = if skipped.is_empty() {
            Vec::new()
        } else {
            self.located(input, &skipped)
        };
        Ok(AzaJsonSuccess {
            value: AzaJsonReadInPart {
                converted: AzaJsonConverted {
                    value: value.value,
                    replaced,
                },
                unread,
            },
            completion: read.completion,
            span: read.span,
            more: read.more,
            diagnostics: read.diagnostics,
        })
    }

    /// Where the members at `paths` stand in `input`.
    fn located<'a>(
        &self,
        input: AzaJsonInput<'a>,
        paths: &[AzaJsonSourcePath<'static>],
    ) -> Vec<AzaJsonUnreadMember<'a>> {
        let segment = |step: &AzaJsonPathStep<'static>| match step {
            AzaJsonPathStep::Key(key) => AzaJsonPathSegment::Key(key.clone()),
            AzaJsonPathStep::Index(at) => AzaJsonPathSegment::Index(*at),
        };
        let whole = self.parse(input).ok();
        let paths: Vec<_> = paths
            .iter()
            .map(|path| match &whole {
                Some(whole) => with_variants(&whole.value.root(), path),
                None => path.clone(),
            })
            .collect();
        let selected = Self {
            locations: true,
            ..self.clone()
        }
        .select(
            paths
                .iter()
                .map(|path| path.iter().map(segment).collect())
                .collect(),
        )
        .ok()
        .and_then(|selected| selected.parse(input).ok());
        let bytes = match input {
            AzaJsonInput::Text(text) => text.as_bytes(),
            AzaJsonInput::Bytes(bytes)
                if crate::outcome::AzaJsonEncoding::declared_by(bytes).is_none() =>
            {
                bytes
            }
            _ => &[],
        };
        let mut spans = alloc::vec![None; paths.len()];
        for member in selected.map(|found| found.value).unwrap_or_default() {
            for &nth in &member.selectors {
                spans[nth] = member.span;
            }
        }
        paths
            .into_iter()
            .zip(spans)
            .map(|(path, span)| AzaJsonUnreadMember {
                path,
                span,
                source: span.and_then(|span| {
                    let bytes = bytes.get(span.start.offset..span.end.offset)?;
                    partial_json_repair_kernels::utf8_text(bytes)
                }),
            })
            .collect()
    }
}

/// `path` with the key of each enum variant on the way, which `serde_ignored` leaves out: a variant
/// with contents is the one member of its object. A member named as its own variant reads as the
/// variant, so the whole variant is listed.
fn with_variants(
    root: &crate::AzaJson<'_>,
    path: &[AzaJsonPathStep<'static>],
) -> AzaJsonSourcePath<'static> {
    let mut whole = Vec::with_capacity(path.len());
    let mut at = Some(root.clone());
    for step in path {
        while let Some(crate::AzaJson::Object(object)) = &at
            && object.len() == 1
            && let Some((only, value)) = object.members().next()
            && !matches!(step, AzaJsonPathStep::Key(key) if *key == only)
        {
            whole.push(AzaJsonPathStep::Key(only.into_owned()));
            at = Some(value);
        }
        at = match (at, step) {
            (Some(crate::AzaJson::Object(object)), AzaJsonPathStep::Key(key)) => {
                object.members().fold(
                    None,
                    |last, (name, value)| if name == *key { Some(value) } else { last },
                )
            }
            (Some(crate::AzaJson::Array(items)), AzaJsonPathStep::Index(at)) => {
                items.iter().nth(*at)
            }
            _ => None,
        };
        whole.push(step.clone());
    }
    whole
}

/// `T` and the paths its `Deserialize` skipped.
struct Listing<T> {
    value: T,
    skipped: Vec<AzaJsonSourcePath<'static>>,
}

impl<'de, T: serde::Deserialize<'de>> serde::Deserialize<'de> for Listing<T> {
    fn deserialize<D: serde::Deserializer<'de>>(from: D) -> Result<Self, D::Error> {
        let mut skipped = Vec::new();
        let value = serde_ignored::deserialize(from, |path| skipped.push(steps(&path)))?;
        Ok(Self { value, skipped })
    }
}

fn steps(path: &Path<'_>) -> AzaJsonSourcePath<'static> {
    let mut steps = Vec::new();
    let mut at = path;
    loop {
        at = match at {
            Path::Root => break,
            Path::Seq { parent, index } => {
                steps.push(AzaJsonPathStep::Index(*index));
                parent
            }
            Path::Map { parent, key } => {
                steps.push(AzaJsonPathStep::Key(key.clone().into()));
                parent
            }
            Path::Some { parent }
            | Path::NewtypeStruct { parent }
            | Path::NewtypeVariant { parent } => parent,
        };
    }
    steps.reverse();
    steps.into_iter().collect()
}

#[cfg(all(test, feature = "std"))]
mod tests {
    use super::*;
    use alloc::collections::BTreeMap;
    use alloc::string::{String, ToString};

    #[derive(serde::Deserialize)]
    #[expect(dead_code, reason = "only what is left unread is asked for")]
    struct Row {
        id: u32,
        #[serde(default)]
        parts: Vec<Part>,
        by_name: Option<BTreeMap<String, Part>>,
        kind: Option<Kind>,
    }

    #[derive(serde::Deserialize)]
    #[expect(dead_code, reason = "as above")]
    struct Part {
        n: Option<u32>,
    }

    #[derive(serde::Deserialize)]
    #[expect(dead_code, reason = "as above")]
    enum Kind {
        Sized { w: u32 },
    }

    #[test]
    fn every_member_without_a_field_is_listed_with_its_text() {
        let list = |text: &str| -> Vec<(String, String)> {
            let read = AzaJsonParser::default()
                .parse_typed_listing_unread::<Row>(text)
                .expect("reads");
            read.value
                .unread
                .iter()
                .map(|member| {
                    let path = member.path.iter().map(|step| match step {
                        AzaJsonPathStep::Key(key) => key.as_str().unwrap_or_default().to_string(),
                        AzaJsonPathStep::Index(at) => at.to_string(),
                    });
                    (
                        path.collect::<Vec<_>>().join("."),
                        member.source.unwrap_or_default().to_string(),
                    )
                })
                .collect()
        };
        assert_eq!(list(r#"{"id":1,"parts":[{"n":1}]}"#), []);
        let row = r#"{"new":"é","id":1,"parts":[{},{"n":2,"extra":[1, {"n":3}]}],"by_name":{"a":{"x":null}},"kind":{"Sized":{"w":1,"h":2}},"last":1.50}"#;
        let want = [
            ("new", "\"é\""),
            ("parts.1.extra", r#"[1, {"n":3}]"#),
            ("by_name.a.x", "null"),
            ("kind.Sized.h", "2"),
            ("last", "1.50"),
        ]
        .map(|(path, text)| (path.to_string(), text.to_string()));
        assert_eq!(list(row), want);
        // Damaged text lists the member as the input spells it.
        assert_eq!(
            list("{id: 1, 'new': 'x', // note\n}"),
            [("new".to_string(), "'x'".to_string())]
        );
    }
}
