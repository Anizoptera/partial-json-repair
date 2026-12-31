//! Recover usable data from JSON that is damaged, cut off, or buried in other text.
//!
//! Rust defaults favor speed and low resource use for each operation. Choose explicit settings
//! when you need a particular recovery policy across languages. Repair reports require the
//! `report` feature and a diagnostics request. Refusals remain visible without reports.
//!
//! The default `std` feature enables optimized readers. Disable default features for
//! freestanding targets with `alloc`.
// Smaller builds leave items unused that only selection or a hosted build calls; the full one flags
// what nothing calls.
#![cfg_attr(
    not(all(feature = "std", feature = "select", feature = "report")),
    allow(dead_code, unused_mut)
)]
#![no_std]
#![cfg_attr(
    test,
    allow(
        clippy::disallowed_methods,
        reason = "tests judge by the standard library"
    )
)]
// NOT A BAN ON UNSAFE (maintainer ruling): a design, fix or probe that needs unsafe gets it; this
// attribute only keeps it out of ordinary code. Organisation: unsafe code lives in one audited place (the kernels crate, or ONE
// dedicated module that opts in with `#[allow(unsafe_code)]` and proves each use in a `// SAFETY:`
// comment), never scattered here. `deny`, not `forbid`: `forbid` cannot be lifted for that module.
// A design that needs unsafe to reach its floor is built (`rust/docs/unsafe-and-targets.md`).
#![deny(unsafe_code)]

extern crate alloc;

// The crate README is the crates.io page; its examples run here so they cannot rot.
#[cfg(all(doctest, feature = "serde", feature = "std"))]
#[doc = include_str!("../README.md")]
pub struct ReadmeDoctests;
// Unit tests use thread-local counters even when the library targets no_std.
#[cfg(any(test, feature = "std"))]
extern crate std;

// yyjson's reader and preorder document rebuilt in Rust, for the
// whole-parse rows yyjson leads. Its unsafe reads rely on the zero padding after its input copy.
#[allow(unsafe_code)]
#[doc(hidden)]
pub mod yy;

// Where a delivered value lives: its unsafe packs the owner and its tags into one pointer.
#[allow(unsafe_code)]
mod stored;

// Fanning selections walked on a yy document.
#[cfg(feature = "select")]
mod yy_fan;

mod converted;
pub(crate) use converted::Converted;

mod canonical;
mod chars;
/// Application-type conversion. Behind the `serde` feature, which `HLD.md` rules optional so the
/// recovery core keeps no required third-party dependency.
#[cfg(feature = "serde")]
pub mod de;
mod document;
#[cfg(feature = "unread")]
mod unread;
#[cfg(feature = "unread")]
pub use unread::{AzaJsonReadInPart, AzaJsonUnreadMember};
#[cfg(feature = "edit")]
mod edit;
// Structural index, stage 1: the floor pass every job will read; its
// first consumer is the selected read (feature `select`); other builds read it only in tests.
mod errors;
mod escapes;
mod index;
#[cfg(any(feature = "schema", feature = "normalize", feature = "transfer-decode"))]
mod json_number_syntax;
#[cfg(feature = "merge")]
mod merge;
mod metrics;
#[cfg(feature = "normalize")]
mod normalize;
#[cfg(feature = "normalize")]
mod normalize_arithmetic;
#[cfg(feature = "normalize")]
mod normalize_completion;
#[cfg(feature = "normalize")]
mod normalize_convert;
#[cfg(feature = "normalize-json")]
mod normalize_json;
#[cfg(feature = "normalize")]
mod normalize_lookup;
#[cfg(feature = "normalize")]
mod normalize_numeric;
#[cfg(feature = "normalize")]
mod normalize_records;
#[cfg(feature = "normalize")]
mod normalize_source;
#[cfg(feature = "normalize")]
mod normalize_split;
#[cfg(feature = "normalize")]
mod normalize_text;
#[cfg(feature = "normalize")]
mod normalize_types;
pub(crate) mod number;
mod numbers;
mod options;
mod outcome;
mod parse;
mod place;
#[cfg(feature = "std")]
mod read;
#[cfg(all(feature = "serde", feature = "std"))]
mod records;
mod report;
pub(crate) mod scalars;
#[cfg(feature = "schema")]
mod schema;
// One-path read.
#[cfg(feature = "select")]
mod get;
#[cfg(feature = "select")]
pub use get::{AzaJsonGot, AzaJsonUnread};
// Every match as a value of a yy document.
#[cfg(feature = "select")]
mod query;
#[cfg(feature = "select")]
pub use query::{AzaJsonQueried, AzaJsonTreeHits};

mod gather;
#[cfg(feature = "record-shape")]
mod record_shape;
mod selector;
/// JSON output for `Serialize` types and serde interop for recovered values, behind the same
/// optional `serde` feature as decoding.
#[cfg(feature = "serde")]
pub mod ser;
#[cfg(feature = "shape")]
mod shape;
mod stream;
mod stringify;
#[cfg(feature = "transfer-decode")]
mod transfer_apply;
#[cfg(feature = "transfer-decode")]
mod transfer_decode;
#[cfg(feature = "transfer-encode")]
mod transfer_encode;
#[cfg(feature = "transfer-decode")]
mod transfer_graph;
#[cfg(feature = "transfer-encode")]
mod transfer_index;
#[cfg(any(feature = "transfer-encode", feature = "transfer-decode"))]
mod transfer_protocol;
#[cfg(feature = "transfer-encode")]
mod transfer_text;
#[cfg(feature = "transfer-decode")]
mod transfer_view;
#[cfg(feature = "transfer-encode")]
mod transfer_write;
mod try_parsers;
mod units;
mod value;
mod walk;

#[cfg(feature = "conformance")]
#[doc(hidden)]
pub use canonical::AzaJsonCanonical;
#[cfg(all(feature = "serde", feature = "std"))]
pub use de::from_reader;
#[cfg(feature = "serde")]
pub use de::{
    AzaJsonConversionFailure, AzaJsonConverted, AzaJsonNotStrict, AzaJsonTypedFailure, from_slice,
    from_str, parse_typed,
};
#[cfg(feature = "edit")]
pub use edit::AzaJsonEditable;
pub use gather::{AzaJsonPassing, AzaJsonPassingValue, gather};
#[cfg(feature = "merge")]
pub use merge::{AzaJsonMergeFailure, merge_objects, merge_objects_with};
pub use metrics::{AzaJsonBufferMetrics, AzaJsonMetrics};
#[cfg(feature = "normalize")]
pub use normalize::normalize;
#[cfg(feature = "normalize")]
pub use normalize_arithmetic::{AzaJsonNormalizationBounds, AzaJsonNormalizationScale};
#[cfg(feature = "normalize-json")]
pub use normalize_json::JSON;
#[cfg(feature = "normalize")]
pub use normalize_lookup::{AzaJsonNormalizationLiteral, AzaJsonNormalizationLookup};
#[cfg(feature = "normalize")]
pub use normalize_split::AzaJsonNormalizationSplit;
#[cfg(feature = "normalize")]
pub use normalize_types::{
    AzaJsonNormalizationChange, AzaJsonNormalizationChangeKind, AzaJsonNormalizationConversion,
    AzaJsonNormalizationConversionFailure, AzaJsonNormalizationField, AzaJsonNormalizationJson,
    AzaJsonNormalizationJsonReport, AzaJsonNormalizationKind, AzaJsonNormalizationPending,
    AzaJsonNormalizationReading, AzaJsonNormalizationRule, AzaJsonNormalizationSource,
    AzaJsonNormalizationState, AzaJsonNormalized,
};
pub use number::AzaJsonDigits;
pub use numbers::AzaJsonNumbers;
pub use options::{
    AzaJsonDangerousKeyPolicy, AzaJsonDiagnosticsMode, AzaJsonDuplicateKeys,
    AzaJsonFragmentedParser, AzaJsonParser, AzaJsonRecoverSwitches, AzaJsonSchemaCache,
    AzaJsonSelectedParser, AzaJsonSourceFragmentedParser,
};
pub use outcome::{
    AzaJsonCompletion, AzaJsonFailed, AzaJsonFragment, AzaJsonLimits, AzaJsonMatch,
    AzaJsonMatchPath, AzaJsonNonJsonKind, AzaJsonOutcome, AzaJsonParseFailure, AzaJsonRecovery,
    AzaJsonResource, AzaJsonScalarKind, AzaJsonSourceFragment, AzaJsonSuccess,
};
#[cfg(feature = "select")]
pub use parse::AzaJsonSelectedManyOperation;
#[cfg(feature = "std")]
pub use parse::AzaJsonValueRun;
#[cfg(feature = "slice-edges")]
#[doc(hidden)]
pub use parse::WHOLE_INPUT_SLICE;
pub use parse::{
    AzaJsonAsChunk, AzaJsonBytes, AzaJsonCancelled, AzaJsonChunk, AzaJsonInput,
    AzaJsonManyOperation, AzaJsonOperation, AzaJsonProgress, AzaJsonUtf16, find_json_span, parse,
    parse_many, repair,
};
#[cfg(feature = "derive")]
pub use partial_json_repair_derive::AzaJsonRecover;
pub use place::AzaJsonPlace;
#[cfg(feature = "std")]
pub use read::{AzaJsonReadChunks, read_chunks};
#[cfg(feature = "record-shape")]
pub use record_shape::{AzaJsonRecordShapes, record_shape};
#[cfg(all(feature = "serde", feature = "std"))]
pub use records::{AzaJsonRecord, AzaJsonRecords};
pub use report::{
    AzaJsonCounts, AzaJsonCut, AzaJsonCutKind, AzaJsonDiagnostics, AzaJsonErrorKind,
    AzaJsonLimited, AzaJsonParseError, AzaJsonPathStep, AzaJsonPosition, AzaJsonRepair,
    AzaJsonRepairKind, AzaJsonScope, AzaJsonSourcePath, AzaJsonSpan, AzaJsonSwitchableRepair,
    AzaJsonUnit,
};
#[cfg(all(feature = "schema", feature = "conformance"))]
#[doc(hidden)]
pub use schema::unrecognized_of;
#[cfg(feature = "schema")]
pub use schema::{
    AzaJsonDeparture, AzaJsonDepartureKind, AzaJsonFit, AzaJsonPartial, AzaJsonPartialItems,
    AzaJsonPartialMembers, AzaJsonPartialNode, AzaJsonPartialState, AzaJsonRecover,
    AzaJsonSchemaDefs, AzaJsonSchemaReading, AzaJsonSchemaReport, AzaJsonSchemaSource,
    AzaJsonUnrecognizedKeyword, schema_of,
};
pub use selector::{
    AzaJsonKeyPattern, AzaJsonPathSegment, AzaJsonSelectorFailure, AzaJsonSelectorField,
    AzaJsonSelectorIds, AzaJsonSelectorPath, AzaJsonSelectorReason, AzaJsonSkip, AzaJsonValueTest,
};
#[cfg(feature = "serde")]
pub use ser::{
    AzaJsonRaw, AzaJsonSerializeError, to_string, to_string_into, to_string_pretty, to_value,
    to_vec, to_vec_pretty,
};
#[cfg(all(feature = "serde", feature = "std"))]
pub use ser::{to_writer, to_writer_pretty};
#[cfg(feature = "shape")]
pub use shape::{
    AzaJsonLengthRange, AzaJsonShape, AzaJsonShapeDamage, AzaJsonShapeNode, AzaJsonShapeType,
};
#[cfg(feature = "schema")]
pub use stream::AzaJsonPartialChange;
#[cfg(all(feature = "preview", feature = "std"))]
pub use stream::AzaJsonStreamPacing;
#[cfg(all(feature = "preview", feature = "std", feature = "async"))]
pub use stream::AzaJsonTimedPreviews;
pub use stream::{
    AzaJsonChange, AzaJsonChangeKind, AzaJsonFragmentStreamItem, AzaJsonFragments, AzaJsonMatches,
    AzaJsonOpenArray, AzaJsonOpenNode, AzaJsonOpenObject, AzaJsonOpenView, AzaJsonOwnedStreamItem,
    AzaJsonParsedStream, AzaJsonSelectedSnapshot, AzaJsonSelectedStreamItem,
    AzaJsonSelectedViewResult, AzaJsonSnapshot, AzaJsonSourceFragmentStreamItem,
    AzaJsonSourceFragments, AzaJsonStreamEvent, AzaJsonStreamFailure, AzaJsonStreamItem,
    AzaJsonStreamMode, AzaJsonStreamParser, AzaJsonStreamSummary, AzaJsonSummarized, AzaJsonValues,
    AzaJsonViewFailure, AzaJsonViewResult, AzaJsonViewSnapshot, AzaJsonViewed, parse_stream,
};
#[cfg(feature = "async")]
pub use stream::{AzaJsonParsedAsyncStream, parse_stream_async};
#[cfg(feature = "preview")]
pub use stream::{
    AzaJsonPreviewEvent, AzaJsonPreviewPreset, AzaJsonPreviewed, AzaJsonPreviews, NETWORK_PREVIEW,
    STREAMING_PREVIEW,
};
pub use stringify::{
    AzaJsonEncodingFailure, AzaJsonEncodingIssue, AzaJsonStringified, AzaJsonStringifyOptions,
    stringify, stringify_to,
};
#[cfg(feature = "transfer-decode")]
pub use transfer_decode::{
    AzaJsonDecodedUpdates, AzaJsonTransferFailed, AzaJsonTransferFailure, decode_updates,
};
#[cfg(feature = "transfer-encode")]
pub use transfer_encode::{AzaJsonEncodedUpdates, encode_updates};
#[cfg(feature = "transfer-decode")]
pub use transfer_view::{AzaJsonTransferKind, AzaJsonTransferSnapshot, AzaJsonTransferValue};
pub use try_parsers::{AzaJsonCustomParser, AzaJsonTryParsersFailure, try_parsers};
#[cfg(feature = "conformance")]
#[doc(hidden)]
pub use value::canonical_of;
pub use value::{
    AzaJson, AzaJsonArray, AzaJsonBuilder, AzaJsonDocument, AzaJsonItems, AzaJsonKeyCollision,
    AzaJsonMembers, AzaJsonNumber, AzaJsonObject, AzaJsonString, AzaJsonText,
};
pub use walk::{AzaJsonMet, AzaJsonWalk};

/// The native and WebAssembly transport crates resume one operation through these; ordinary Rust
/// callers use the verbs.
#[cfg(feature = "boundary")]
#[doc(hidden)]
pub mod boundary {
    pub use crate::parse::{
        AzaJsonOwnedInput, AzaJsonOwnedManyOperation, BoundaryKind, BoundaryOperation,
        BoundaryOutcome, BoundaryStep, InputSlice, Stopped,
    };
    pub use crate::stream::operation::{AzaJsonStreamOperation, AzaJsonStreamOperationMode};
    pub use crate::stream::{AzaJsonFragmentOperationMode, AzaJsonFragmentStreamOperation};
    pub use crate::stream::{AzaJsonSelectedOperationMode, AzaJsonSelectedStreamOperation};

    /// Checks the skip paths up front, so a transport can refuse bad options before any input.
    ///
    /// # Errors
    /// Which selector field is invalid, and why.
    pub fn check_selection(
        parser: &crate::AzaJsonParser,
    ) -> Result<(), crate::AzaJsonSelectorFailure> {
        parser.skip_failure().map_or(Ok(()), Err)
    }
}
