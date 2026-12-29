//! Apply reusable field mappings without changing recovered source data.

use super::normalize_arithmetic::{AzaJsonNormalizationBounds, AzaJsonNormalizationScale};
use super::normalize_lookup::AzaJsonNormalizationLookup;
use super::normalize_split::AzaJsonNormalizationSplit;
use crate::AzaJsonDocument;
use alloc::boxed::Box;
use alloc::vec::Vec;

use crate::{AzaJson, AzaJsonPathStep, AzaJsonSourcePath, AzaJsonString};

/// A source path relative to the current input, or to the original reading.
#[derive(Clone, Copy)]
pub enum AzaJsonNormalizationSource<'a> {
    /// Read this path in each selected wrapper, in wrapper order.
    Current(&'a [AzaJsonPathStep<'a>]),
    /// Read this path once in the original reading, at its declared priority.
    Root(&'a [AzaJsonPathStep<'a>]),
}

/// One canonical field and its reusable mapping.
pub struct AzaJsonNormalizationField<'a> {
    /// The output key; UTF-16 keys retain lone surrogates.
    pub name: AzaJsonString<'a>,
    /// Borrowed because deep rule graphs must not acquire recursive clone or drop behavior.
    pub rule: &'a AzaJsonNormalizationRule<'a>,
}

/// The shape a caller explicitly asks a mapping to produce.
#[derive(Clone, Copy, Default)]
pub enum AzaJsonNormalizationKind<'a> {
    /// Preserve the first present value, including actual undefined.
    #[default]
    Value,
    /// Apply explicit scalar conversions to the first present source.
    Convert(&'a [AzaJsonNormalizationConversion<'a>]),
    /// Try source-specific mappings lazily, preserving the first failed value if none works.
    First(&'a [AzaJsonNormalizationRule<'a>]),
    /// Gather usable source-specific mappings, then optionally convert their array.
    Collect {
        /// Each usable mapping contributes one value, in declaration order.
        rules: &'a [AzaJsonNormalizationRule<'a>],
        /// Explicit conversions run on the collected contributors, including partial means.
        convert: &'a [AzaJsonNormalizationConversion<'a>],
    },
    /// Merge declared fields from the selected objects.
    Fields(&'a [AzaJsonNormalizationField<'a>]),
    /// Merge current array positions, then apply one reusable item rule.
    Items(&'a AzaJsonNormalizationRule<'a>),
}

/// Immutable caller data, reused directly without compiling or preparing a mapping.
#[derive(Clone, Copy, Default)]
pub struct AzaJsonNormalizationRule<'a> {
    /// Ordered alternatives; omission reads the canonical field or current root/item.
    pub from: Option<&'a [AzaJsonNormalizationSource<'a>]>,
    /// Requested value, object fields or array items.
    pub kind: AzaJsonNormalizationKind<'a>,
}

impl AzaJsonNormalizationKind<'_> {
    pub(super) fn is_value(self) -> bool {
        matches!(self, Self::Value | Self::Convert(_))
    }
}

/// Explicit conversions never change ordinary recovery or implicitly coerce text.
#[derive(Clone, Copy)]
pub enum AzaJsonNormalizationConversion<'a> {
    /// Decode an encoded field with the separately imported JSON reader.
    Json(AzaJsonNormalizationJson),
    /// Read a complete JSON numeric spelling, preserving exact magnitudes.
    Number,
    /// Render a scalar without turning containers into display strings.
    String,
    /// Remove outer JavaScript whitespace, preserving interior prose.
    Trim,
    /// Apply locale-independent Unicode lowercase without losing lone surrogates.
    Lowercase,
    /// Average completed numeric contributors without erasing subnormal values.
    Mean,
    /// Round to the nearest integer, with ties toward positive infinity and signed zero retained.
    Round,
    /// Round toward negative infinity.
    Floor,
    /// Round toward positive infinity.
    Ceil,
    /// Require an inclusive interval before later conversions; never clamp eligibility.
    Within(AzaJsonNormalizationBounds),
    /// Restrict a numeric value to declared inclusive bounds.
    Clamp(AzaJsonNormalizationBounds),
    /// Apply a validated linear mapping, including descending intervals.
    Scale(AzaJsonNormalizationScale),
    /// Join string items with literal text; a string source is already joined.
    Join(&'a AzaJsonString<'a>),
    /// Convert a record into key/value pairs, using JavaScript property enumeration order.
    Entries,
    /// Split text using a reusable literal declaration; no regular-expression interpretation.
    Split(&'a AzaJsonNormalizationSplit<'a>),
    /// Map a completed string through an explicit exact-key scalar table.
    Lookup(&'a AzaJsonNormalizationLookup<'a>),
}

impl AzaJsonNormalizationConversion<'_> {
    pub(super) fn requires_complete(self) -> bool {
        matches!(
            self,
            Self::Number
                | Self::Mean
                | Self::Round
                | Self::Floor
                | Self::Ceil
                | Self::Within(_)
                | Self::Clamp(_)
                | Self::Scale(_)
                | Self::Lookup(_)
        )
    }
}

/// A failed conversion retains source data instead of committing an intermediate step.
#[derive(Clone, Copy, Debug, Eq, PartialEq)]
pub enum AzaJsonNormalizationConversionFailure {
    /// Nested recovery failed; the change carries its original typed cause.
    Json,
    /// Text did not spell a JSON number.
    NumberSyntax,
    /// The explicit conversion does not accept this value's shape.
    WrongType,
    /// An exact-number leaf has no lossless finite double representation.
    InexactNumber,
    /// Arithmetic input or output is not finite.
    NonFinite,
    /// No numeric contributor exists to average.
    EmptyMean,
    /// Configuration has a reversed bound or a zero-width scale source interval.
    InvalidRange,
    /// The source is outside the explicitly requested eligibility interval.
    OutOfRange,
    /// Empty split text must be the only separator; mixed empty alternatives cannot advance.
    InvalidSeparator,
    /// The completed string has no entry in the caller's domain table.
    UnmappedValue,
}

/// Completion determines whether content may already feed another mapping.
#[derive(Clone, Copy, Debug, Eq, PartialEq)]
pub enum AzaJsonNormalizationState {
    /// Usable content that later input may extend or revise.
    Open,
    /// An unfinished source token or deferred operation is not usable yet.
    Withheld,
}

/// A canonical completion path, retained even when its value is absent.
#[derive(Clone, Debug, Eq, PartialEq)]
pub struct AzaJsonNormalizationPending {
    /// Path in normalized output, never original source coordinates.
    pub path: AzaJsonSourcePath<'static>,
    /// Whether content is usable or withheld.
    pub state: AzaJsonNormalizationState,
}

/// Why an explicit mapping selected, merged or preserved source data.
#[derive(Clone, Copy, Debug, Eq, PartialEq)]
pub enum AzaJsonNormalizationChangeKind {
    /// An explicit source selection chose this output's content.
    Select,
    /// Several selected containers contributed fields or positions.
    Merge,
    /// An unmapped value of the wrong shape remains available.
    WrongShape,
    /// A rule revisited the same source; preserve it instead of looping.
    RuleCycle,
    /// An output index or its allocation cannot fit; other mapped data remains available.
    ArrayCapacity,
    /// A declared conversion chain produced the output.
    Convert,
    /// The chain failed; the selected original value remains available.
    ConversionFailed(AzaJsonNormalizationConversionFailure),
}

/// Paths explain mappings without retaining another source tree.
#[derive(Clone, Debug, Eq, PartialEq)]
pub struct AzaJsonNormalizationChange {
    /// Canonical output path.
    pub path: AzaJsonSourcePath<'static>,
    /// Selected source paths, in source priority order.
    pub sources: Vec<AzaJsonSourcePath<'static>>,
    /// Mapping or preservation reason.
    pub kind: AzaJsonNormalizationChangeKind,
    /// Decoded cuts, limits or typed failures; recovered values live only in output.
    pub json: Option<Box<Vec<AzaJsonNormalizationJsonReport>>>,
}

/// Nested recovery metadata without a duplicate recovered value tree.
pub type AzaJsonNormalizationJsonReport =
    Result<crate::AzaJsonCompletion, crate::AzaJsonParseFailure<'static, ()>>;

/// An imported reader prevents ordinary normalization from retaining the decoder.
#[derive(Clone, Copy)]
pub struct AzaJsonNormalizationJson {
    pub(crate) read: fn(&AzaJsonString<'_>, bool) -> JsonReading,
}

// Keep the rare failure's recovery and location payload off the reader's successful return path.
pub(crate) type JsonReading = Result<
    Option<crate::AzaJsonRecovery<AzaJsonDocument<'static>>>,
    Box<crate::AzaJsonParseFailure<'static>>,
>;

/// Owned output can survive later stream updates and feed another mapping.
#[derive(Debug)]
pub struct AzaJsonNormalized {
    /// Absence is separate from actual `AzaJson::Undefined` data.
    pub value: Option<AzaJsonDocument<'static>>,
    /// Canonical eligibility and completion, including absent withheld members.
    pub pending: Vec<AzaJsonNormalizationPending>,
    /// Source selections and preservation issues; ordering is unspecified.
    pub changes: Vec<AzaJsonNormalizationChange>,
    /// Original source cut, retained for inspection rather than canonical traversal.
    pub source_cut: Option<crate::AzaJsonCut>,
}

/// Borrow a parser result, failed recovery or a normalized result without discarding completion.
pub struct AzaJsonNormalizationReading<'a> {
    /// The current value; `None` means absent, never undefined data.
    pub value: Option<AzaJson<'a>>,
    /// Source cut when canonical pending paths have not already been supplied.
    pub cut: Option<&'a crate::AzaJsonCut>,
    /// Canonical completion takes precedence over the source cut during composition.
    pub pending: Option<&'a [AzaJsonNormalizationPending]>,
}

impl<'a> From<AzaJson<'a>> for AzaJsonNormalizationReading<'a> {
    fn from(value: AzaJson<'a>) -> Self {
        Self {
            value: Some(value),
            cut: None,
            pending: None,
        }
    }
}

/// Borrowed like the outcome readings below; a view copies cheaply, so this only spares a clone.
impl<'a> From<&AzaJson<'a>> for AzaJsonNormalizationReading<'a> {
    fn from(value: &AzaJson<'a>) -> Self {
        value.clone().into()
    }
}

impl<'a> From<&'a crate::AzaJsonRecovery<AzaJsonDocument<'a>>> for AzaJsonNormalizationReading<'a> {
    fn from(reading: &'a crate::AzaJsonRecovery<AzaJsonDocument<'a>>) -> Self {
        Self {
            value: Some(reading.value.root()),
            cut: reading.completion.cut.as_deref(),
            pending: None,
        }
    }
}

impl<'a> From<&'a crate::AzaJsonSuccess<'a, AzaJsonDocument<'a>>>
    for AzaJsonNormalizationReading<'a>
{
    fn from(reading: &'a crate::AzaJsonSuccess<'a, AzaJsonDocument<'a>>) -> Self {
        Self {
            value: Some(reading.value.root()),
            cut: reading
                .completion
                .as_ref()
                .and_then(|completion| completion.cut.as_deref()),
            pending: None,
        }
    }
}

impl<'a> From<&'a AzaJsonNormalized> for AzaJsonNormalizationReading<'a> {
    fn from(reading: &'a AzaJsonNormalized) -> Self {
        Self {
            value: reading.value.as_ref().map(AzaJsonDocument::root),
            cut: reading.source_cut.as_ref(),
            pending: Some(&reading.pending),
        }
    }
}

impl<'a> From<&'a crate::AzaJsonSnapshot<AzaJsonDocument<'a>>> for AzaJsonNormalizationReading<'a> {
    fn from(reading: &'a crate::AzaJsonSnapshot<AzaJsonDocument<'a>>) -> Self {
        Self {
            value: Some(reading.value.root()),
            cut: reading.completion.cut.as_deref(),
            pending: None,
        }
    }
}
