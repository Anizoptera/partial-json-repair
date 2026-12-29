//! Runtime schemas: any JSON Schema draft, OpenAPI or Gemini object, or mix of them compiles into
//! one shape, which projects a partial value and reports where a value departs from it
//! (docs/API.md "Typed recovery").
//!
//! A schema is a map, not a law (root AGENTS.md): it steers recovery and never judges the input.
//! Recovery never reads it either: `parse` and `repair` answer the same with or without one, so the
//! bytes keep one meaning. Only shape keywords are read (types, members, items, enum/const,
//! combinators, local refs); value constraints such as lengths, ranges and patterns are ignored on
//! purpose, because a model that breaks them still wrote a value the caller needs. Every dialect's
//! spellings are read together, and what is not understood is listed in `unrecognized()` as
//! information about the schema, never a refusal.
//!
//! The spellings read are the ones LLM providers accept for structured output and tools, which is
//! the caller job (provider docs read 2026-10-31): OpenAI strict mode (`$defs`/`$ref` with
//! recursion, `anyOf`, every field required, `additionalProperties: false`); Anthropic
//! `output_config.format` and strict tools (no recursion, no numeric or length constraints,
//! `minItems` 0 or 1, `additionalProperties: false`); Gemini `response_json_schema` (`anyOf`, `$ref`,
//! `prefixItems`, `minimum`/`maximum`, type arrays with `null`, output keys in schema order) and its legacy
//! OpenAPI 3.0 `responseSchema` (uppercase types, `nullable`, `propertyOrdering`).

#[cfg(feature = "std")]
mod cache;
mod compile;
mod fit;
mod project;
mod recover;
mod walk;

#[cfg(feature = "std")]
pub use cache::AzaJsonSchemaCache;
pub use project::{
    AzaJsonPartial, AzaJsonPartialItems, AzaJsonPartialMembers, AzaJsonPartialNode,
    AzaJsonPartialState, AzaJsonSchemaReading, AzaJsonSchemaSource,
};
pub(crate) use project::{Cut, shown_cut};
pub use recover::{AzaJsonRecover, AzaJsonSchemaDefs, schema_of};

use crate::report::{AzaJsonPathStep, AzaJsonSourcePath, AzaJsonSwitchableRepair};
use crate::value::{AzaJson, AzaJsonDocument, AzaJsonNumber, AzaJsonString};
use alloc::boxed::Box;
use alloc::string::String;
use alloc::vec::Vec;

/// Something in the schema this package did not understand: an unknown keyword, a `$ref` it
/// cannot resolve (remote or dangling), or a `$ref` loop that reads no input, which is cut. The
/// rest of the schema still applies; this only tells the caller what was ignored.
#[derive(Clone, Debug, PartialEq)]
pub struct AzaJsonUnrecognizedKeyword {
    /// The keyword as written (`$ref` for references).
    pub keyword: String,
    /// The JSON Pointer of the schema object holding it.
    pub pointer: String,
    /// Its value as written.
    pub value: AzaJsonDocument<'static>,
}

/// What reading a value against a schema found, in a projected report (`project_with`). Every list
/// is information, never a verdict on the input. Not capped by `max_diagnostics`.
#[derive(Clone, Debug, Default, PartialEq)]
pub struct AzaJsonSchemaReport {
    /// Where the value departs from the schema's shape.
    pub departures: Vec<AzaJsonDeparture>,
    /// Schema-guided repairs applied (`schema-*` kinds the caller left on), with the value path each
    /// changed. Their kinds are also in the report's `kinds`, `counts` and `confidence`. Path, not
    /// source position: a fit changes the recovered value after the scan, where no offset exists.
    pub fits: Vec<AzaJsonFit>,
    /// What the schema held that steered nothing (its order is unspecified).
    pub unrecognized: Vec<AzaJsonUnrecognizedKeyword>,
}

/// Where a recovered value departs from a schema's shape, and how: information, never a refusal.
/// It has no source position, so it sits apart from `errors` and never counts toward `max_errors`.
#[derive(Clone, Debug, PartialEq)]
pub struct AzaJsonDeparture {
    /// The value's location.
    pub path: AzaJsonSourcePath<'static>,
    /// What is wrong there.
    pub kind: AzaJsonDepartureKind,
    /// Which delivered root, as in a report error's `value_index`.
    pub value_index: usize,
}

/// What a value did wrong.
#[derive(Clone, Copy, Debug, Eq, PartialEq)]
pub enum AzaJsonDepartureKind {
    /// A required member is absent.
    Missing,
    /// The schema allows nothing here (`false`, or an extra member under
    /// `additionalProperties: false`).
    NotAllowed,
    /// The value has the wrong type.
    Type,
    /// The value is not one of `enum`.
    Enum,
    /// The value differs from `const`.
    Const,
    /// No `anyOf` or `oneOf` branch fits.
    NoBranch,
    /// More than one `oneOf` branch fits.
    SeveralBranches,
}

impl AzaJsonDepartureKind {
    /// The kind as the TypeScript twin spells it.
    #[must_use]
    pub const fn as_str(self) -> &'static str {
        match self {
            Self::Missing => "missing",
            Self::NotAllowed => "not-allowed",
            Self::Type => "type",
            Self::Enum => "enum",
            Self::Const => "const",
            Self::NoBranch => "no-branch",
            Self::SeveralBranches => "several-branches",
        }
    }
}

/// One schema-guided repair: which kind, and where in the value it changed something.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct AzaJsonFit {
    /// The `schema-*` kind applied.
    pub kind: AzaJsonSwitchableRepair,
    /// The value it changed: a renamed member at its NEW key, a cast value, or a dropped member at
    /// its old key.
    pub path: AzaJsonSourcePath<'static>,
    /// Which delivered root, as in a report error's `value_index`.
    pub value_index: usize,
}

#[cfg(any(test, feature = "conformance"))]
mod canonical {
    use super::{AzaJsonDeparture, AzaJsonFit, AzaJsonUnrecognizedKeyword};
    use crate::canonical::AzaJsonCanonical;
    use crate::report::write_list;
    use alloc::string::String;
    use core::fmt::Write as _;

    // Key order matches the TypeScript records exactly; the corpus compares strings.
    impl AzaJsonCanonical for AzaJsonDeparture {
        fn write_canonical(&self, out: &mut String) {
            out.push_str("{\"path\":");
            write_list(&self.path, out);
            let _ = write!(
                out,
                ",\"kind\":\"{}\",\"valueIndex\":{}}}",
                self.kind.as_str(),
                self.value_index
            );
        }
    }

    impl AzaJsonCanonical for AzaJsonFit {
        fn write_canonical(&self, out: &mut String) {
            let _ = write!(out, "{{\"kind\":\"{}\",\"path\":", self.kind.as_str());
            write_list(&self.path, out);
            let _ = write!(out, ",\"valueIndex\":{}}}", self.value_index);
        }
    }

    impl AzaJsonCanonical for AzaJsonUnrecognizedKeyword {
        fn write_canonical(&self, out: &mut String) {
            out.push_str("{\"keyword\":");
            self.keyword.as_str().write_canonical(out);
            out.push_str(",\"pointer\":");
            self.pointer.as_str().write_canonical(out);
            out.push_str(",\"value\":");
            self.value.write_canonical(out);
            out.push('}');
        }
    }
}

/// What `schema` holds that steers nothing, for the conformance runner's `schema` record, which
/// TypeScript records from the schema alone (a report carries the same list per call).
#[cfg(feature = "conformance")]
#[must_use]
pub fn unrecognized_of(schema: AzaJson<'_>) -> Vec<AzaJsonUnrecognizedKeyword> {
    compile::build(&schema).unrecognized
}

/// A schema as read: its nodes, and what it held that was not understood. Callers hold it only as
/// an opaque `AzaJsonSchemaReading`; passing the schema value works everywhere (a parser caches).
#[derive(Clone, Debug)]
pub(crate) struct AzaJsonSchema {
    nodes: Vec<Node>,
    unrecognized: Vec<AzaJsonUnrecognizedKeyword>,
}

#[derive(Clone, Debug)]
enum Node {
    /// `true` accepts anything, `false` nothing.
    Bool(bool),
    Checks(Box<Checks>),
}

const NULL: u8 = 1;
const BOOLEAN: u8 = 2;
const OBJECT: u8 = 4;
const ARRAY: u8 = 8;
const NUMBER: u8 = 16;
const INTEGER: u8 = 32;
const STRING: u8 = 64;

#[derive(Clone, Debug, Default)]
struct Checks {
    /// Allowed types as a bit set; `None` allows every type.
    types: Option<u8>,
    /// The `enum` array as written.
    enumeration: Option<AzaJsonDocument<'static>>,
    constant: Option<AzaJsonDocument<'static>>,
    /// Declared properties in schema order, which is the order a projection lists them in.
    properties: Vec<(AzaJsonString<'static>, usize)>,
    required: Vec<AzaJsonString<'static>>,
    /// The schema for undeclared members; `None` allows any.
    additional: Option<usize>,
    prefix: Vec<usize>,
    items: Option<usize>,
    all_of: Vec<usize>,
    any_of: Vec<usize>,
    one_of: Vec<usize>,
    reference: Option<usize>,
    /// `x-atomic`: a partial shows this value only once complete (a URL or id that is useless half-written).
    atomic: bool,
    /// `x-gate`: members that must be complete before a partial shows this object at all (a tag that
    /// decides how the rest renders).
    gate: Vec<AzaJsonString<'static>>,
}

impl AzaJsonSchema {
    /// Reads a schema held as a value. Never fails: whatever it does not understand is listed in
    /// [`AzaJsonSchema::unrecognized`], and the reading walks its own stack, so no schema depth
    /// reaches the host stack. No bound applies; a schema is the caller's own input, read once.
    #[must_use]
    pub(crate) fn compile(schema: &AzaJson<'_>) -> Self {
        compile::build(schema)
    }

    /// What the schema holds that was not understood and so ignored; empty when everything was read.
    #[must_use]
    pub(crate) fn unrecognized(&self) -> &[AzaJsonUnrecognizedKeyword] {
        &self.unrecognized
    }

    /// Every place `value` departs from the shape, as information; empty when it fits.
    #[must_use]
    pub(crate) fn departures(&self, value: &AzaJson<'_>) -> Vec<AzaJsonDeparture> {
        let mut issues = Vec::new();
        walk::Walk::new(self, None).check(0, value.clone(), None, &mut issues);
        issues
    }

    fn checks(&self, node: usize) -> Option<&Checks> {
        match self.nodes.get(node) {
            Some(Node::Checks(checks)) => Some(checks),
            _ => None,
        }
    }
}

/// The rest of the cut path below `value`, or `None` when the value is not being written.
type Open<'c> = Option<&'c [AzaJsonPathStep<'static>]>;

/// A member's share of the cut path: open only when the cut runs through member `name`.
fn below_key<'c>(open: Open<'c>, name: &AzaJsonString<'_>) -> Open<'c> {
    match open?.split_first()? {
        // Equal WTF-8 bytes are equal code units (the string's own equality), with no decoding.
        (AzaJsonPathStep::Key(key), rest) if key.bytes() == name.bytes() => Some(rest),
        _ => None,
    }
}

/// An item's share of the cut path: open only when the cut runs through item `at`.
fn below_index(open: Open<'_>, at: usize) -> Open<'_> {
    match open?.split_first()? {
        (AzaJsonPathStep::Index(index), rest) if *index == at => Some(rest),
        _ => None,
    }
}

/// JSON Schema equality, as `enum` and `const` define it: member order is ignored and numbers
/// compare by value (`1` is `1.0`).
///
/// Both values are input (the schema's `enum`/`const` and the instance), so depth is unbounded: an
/// explicit stack of pending pairs replaces recursion, and a member is found by name (the object's
/// own index past its small-object threshold), so the walk is linear in the nodes it compares.
fn same(a: &AzaJson<'_>, b: &AzaJson<'_>) -> bool {
    let mut pending = alloc::vec![(a.clone(), b.clone())];
    while let Some((a, b)) = pending.pop() {
        match (&a, &b) {
            (AzaJson::Number(x), AzaJson::Number(y)) if as_f64(x) == as_f64(y) => {}
            (AzaJson::Array(x), AzaJson::Array(y)) if x.len() == y.len() => {
                pending.extend(x.iter().zip(y.iter()));
            }
            (AzaJson::Object(x), AzaJson::Object(y)) if x.len() == y.len() => {
                for (key, value) in x.members() {
                    let Some(theirs) = y.get(key) else {
                        return false;
                    };
                    pending.push((value, theirs));
                }
            }
            (AzaJson::Null, AzaJson::Null) | (AzaJson::Undefined, AzaJson::Undefined) => {}
            (AzaJson::Bool(x), AzaJson::Bool(y)) if x == y => {}
            (AzaJson::String(x), AzaJson::String(y)) if x == y => {}
            _ => return false,
        }
    }
    true
}

/// A string still arriving fits `enum` or `const` while it is a prefix of an allowed string.
fn is_prefix_of_any<'o>(
    value: &AzaJson<'_>,
    mut options: impl Iterator<Item = AzaJson<'o>>,
) -> bool {
    let AzaJson::String(text) = value else {
        return false;
    };
    options.any(|option| match option {
        AzaJson::String(allowed) => {
            let mut allowed = allowed.code_units();
            text.code_units().all(|unit| allowed.next() == Some(unit))
        }
        _ => false,
    })
}

fn type_bits(value: &AzaJson<'_>) -> u8 {
    match value {
        AzaJson::Null => NULL,
        AzaJson::Bool(_) => BOOLEAN,
        AzaJson::Object(_) => OBJECT,
        AzaJson::Array(_) => ARRAY,
        AzaJson::String(_) => STRING,
        AzaJson::Number(number) if integral(number) => NUMBER | INTEGER,
        AzaJson::Number(_) => NUMBER,
        // `undefined` exists only under the JavaScript leniency and is no JSON Schema type.
        AzaJson::Undefined => 0,
    }
}

fn as_f64(number: &AzaJsonNumber<'_>) -> f64 {
    match number {
        AzaJsonNumber::Double(value) => *value,
        AzaJsonNumber::Exact(text) => text.parse().unwrap_or(f64::NAN),
    }
}

/// Every finite double at or past 2^53 is an integer; below it, a round trip through `i64` decides.
/// (`f64::trunc` is not in `core`.)
fn integral_f64(value: f64) -> bool {
    value.is_finite() && (value.abs() >= 9_007_199_254_740_992.0 || (value as i64) as f64 == value)
}

/// JSON Schema's `integer` is a number with no fractional part, whatever its spelling: `1.0` and
/// `1e2` are integers. An exact number is decided from its digits, so a value past `f64` still is.
fn integral(number: &AzaJsonNumber<'_>) -> bool {
    match number {
        AzaJsonNumber::Double(value) => integral_f64(*value),
        AzaJsonNumber::Exact(text) => {
            let (mantissa, exponent) = match text.find(['e', 'E']) {
                Some(at) => (
                    &text[..at],
                    text[at + 1..].parse::<i64>().unwrap_or(i64::MAX),
                ),
                None => (&text[..], 0),
            };
            let fraction = mantissa.split_once('.').map_or("", |(_, f)| f);
            let significant = fraction.trim_end_matches('0').len();
            i64::try_from(significant).is_ok_and(|digits| exponent >= digits)
        }
    }
}
