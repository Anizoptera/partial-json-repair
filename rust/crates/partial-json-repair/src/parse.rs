//! The whole-input verbs: `parse` takes the first value, `parse_many` every one, `find_json_span`
//! where the first stands, and `repair` its text.
//!
//! All four read a value the same way, so they cannot disagree about what counts as one, and an
//! untouched document comes back from `repair` byte for byte.

use alloc::vec::Vec;

use crate::AzaJsonDocument;
use crate::outcome::{AzaJsonCompletion, AzaJsonMatch};

#[cfg(feature = "boundary")]
mod boundary;
#[cfg(feature = "boundary")]
mod whole_continuation;
#[cfg(feature = "boundary")]
#[doc(hidden)]
pub use boundary::{BoundaryKind, BoundaryOperation, BoundaryOutcome, BoundaryStep, Stopped};
#[cfg(feature = "boundary")]
#[doc(hidden)]
pub use whole_continuation::AzaJsonOwnedManyOperation;
mod diagnostics;
#[cfg(feature = "select")]
mod early;
mod input;
#[cfg(feature = "select")]
mod matched;
mod operation;
#[cfg(feature = "select")]
pub(crate) mod selected;
#[cfg(feature = "shape")]
mod shape;
mod source;
#[cfg(feature = "std")]
mod threads;
mod verbs;
mod whole;

#[cfg(feature = "boundary")]
pub use input::InputSlice;
pub use input::{AzaJsonAsChunk, AzaJsonBytes};
#[cfg(feature = "select")]
pub(crate) use matched::MatchLookup;
pub use operation::{AzaJsonCancelled, AzaJsonManyOperation, AzaJsonOperation, AzaJsonProgress};
#[cfg(feature = "select")]
pub use selected::AzaJsonSelectedManyOperation;
#[cfg(feature = "boundary")]
#[doc(hidden)]
pub use source::AzaJsonOwnedInput;
pub use source::{AzaJsonChunk, AzaJsonInput, AzaJsonUtf16};
pub(crate) use source::{Chunks, DroppedPlace, LineColumn, StreamInput, last_newline};
#[cfg(feature = "std")]
pub use threads::AzaJsonValueRun;
pub(crate) use verbs::clean_bytes;
pub use verbs::{find_json_span, parse, parse_many, repair};
#[cfg(feature = "select")]
pub(crate) use whole::StreamMatch;
#[cfg(feature = "select")]
pub(crate) use whole::place_unskipped;
pub(crate) use whole::{Arrival, Arrived, Look, Run, StreamMatches, StreamValues, split_character};

use source::Source;

pub use diagnostics::AzaJsonDiagnosticsMode;
pub(crate) use diagnostics::bare;

/// What a selected verb answers and recovers: the selected nodes with their decoded values.
pub(crate) type AzaJsonMatches<'a> = Vec<AzaJsonMatch<'a, AzaJsonDocument<'a>>>;

/// A root's cut, projected onto each match selected from it.
pub(crate) struct MatchCuts(AzaJsonCompletion);

impl MatchCuts {
    /// The cuts of a root with this completion.
    #[cfg(feature = "select")]
    pub(crate) const fn new(root: AzaJsonCompletion) -> Self {
        Self(root)
    }

    /// The cuts of a root a stream delivered as `item`: its completion, or its recovery's.
    pub(crate) fn of_item(item: &crate::stream::AzaJsonStreamItem<'static>) -> Self {
        Self(match item {
            Ok(success) => success.completion.clone().unwrap_or_default(),
            Err(failed) => failed
                .failure
                .recovered()
                .map(|recovered| recovered.completion.clone())
                .unwrap_or_default(),
        })
    }

    /// The root's own completion, which its view keeps after delivery.
    pub(crate) const fn root(&self) -> &AzaJsonCompletion {
        &self.0
    }

    /// Only a cut or limit at or below a match's path touches that match: every other match closed
    /// before the source ended, and a limit elsewhere dropped nothing it holds.
    pub(crate) fn of(&self, path: &crate::AzaJsonMatchPath<'_>) -> AzaJsonCompletion {
        // A path is built when it is first read, so an undamaged match leaves it alone.
        if self.0.cut.is_none() && self.0.limited.is_empty() {
            return self.0.clone();
        }
        let inside = |at: &[crate::report::AzaJsonPathStep<'_>]| {
            at.len() >= path.len() && at.iter().zip(path).all(|(a, b)| a == b)
        };
        AzaJsonCompletion {
            cut: self.0.cut.clone().filter(|cut| inside(&cut.path)),
            limited: self
                .0
                .limited
                .iter()
                .filter(|entry| inside(&entry.path))
                .cloned()
                .collect(),
            // An early stop leaves every match's bytes read; what follows is unchecked for all.
            unchecked_from: self.0.unchecked_from,
        }
    }
}

/// How much whole input one step reads, so a long input can be paused, cancelled and
/// resumed like a stream. The `slice-edges` test build reads 7 units at a time: corpus inputs are
/// shorter than a production slice, so only a small slice puts edges inside them and lets the
/// recorded answers prove that an edge changes nothing. It is its own feature, never part of
/// `conformance`: the benchmark needs canonical strings, and a build that sliced by 7 timed a
/// test setting instead of the shipped crate.
#[cfg(not(feature = "slice-edges"))]
pub(crate) const WHOLE_INPUT_SLICE: usize = WORK_SLICE;
// Source-edge slicing must not change async stream scheduling.
pub(crate) const WORK_SLICE: usize = 4096;
#[cfg(feature = "slice-edges")]
#[doc(hidden)]
pub const WHOLE_INPUT_SLICE: usize = 7;

/// Whether a test switched the clean loop off (always `false` outside tests).
#[inline]
pub(crate) fn yy_off_for_test() -> bool {
    #[cfg(test)]
    return YY_OFF.with(core::cell::Cell::get);
    #[cfg(not(test))]
    false
}

#[cfg(all(test, feature = "serde", feature = "select", feature = "report"))]
mod settings_tests;

#[cfg(test)]
std::thread_local! {
    /// Counts whole answers read by the clean loop.
    pub(crate) static CLEAN_READS: core::cell::Cell<usize> = const { core::cell::Cell::new(0) };
    /// Turns the clean loop off on this thread, so recovery reads clean input too.
    pub(crate) static YY_OFF: core::cell::Cell<bool> = const { core::cell::Cell::new(false) };
    /// Counts repaired roots and refusals served by recovery, including span lookups.
    pub(crate) static RECOVERED_READS: core::cell::Cell<usize> = const { core::cell::Cell::new(0) };
    /// Counts values summarised straight from a yy document (`AzaJsonShape::fold_document`).
    pub(crate) static SHAPED_READS: core::cell::Cell<usize> = const { core::cell::Cell::new(0) };
    /// Counts containers typed conversion read straight off a yy document (`de::yy`).
    pub(crate) static TYPED_READS: core::cell::Cell<usize> = const { core::cell::Cell::new(0) };
}

#[cfg(all(test, feature = "select"))]
std::thread_local! {
    /// Counts selected reads answered from the whole document (`AzaJsonSelectedParser::found`), so a
    /// test proves the route it compares actually ran.
    pub(crate) static WALKED_READS: core::cell::Cell<usize> = const { core::cell::Cell::new(0) };
    /// Counts those answered by the direct one-path walk (`yy_fan::each_hit`).
    pub(crate) static PATHED: core::cell::Cell<usize> = const { core::cell::Cell::new(0) };
    /// Turns that route off on this thread: the walk or recovery then answers as the oracle.
    pub(crate) static DOCUMENT_WALK_OFF: core::cell::Cell<bool> = const { core::cell::Cell::new(false) };
    /// Counts selected reads the absent-label exit answered, so a test proves the exit ran.
    pub(crate) static ABSENT: core::cell::Cell<usize> = const { core::cell::Cell::new(0) };
}

#[cfg(test)]
mod tests {
    use crate::AzaJsonParser;

    /// Byte input with malformed UTF-8 reads each malformed byte as `?`, overwritten in place by the
    /// one read (the simplest default, maintainer ruling), on every malformed shape: a lone
    /// continuation byte, a run of them, a sequence the end cut, Latin-1 inside a word, one in a
    /// key, a cut four-byte sequence, an encoded surrogate and an overlong form. The expected value
    /// is that text parsed as text.
    #[test]
    fn malformed_bytes_read_as_one_question_mark_each() {
        let shapes: [&[u8]; 8] = [
            b"[\"a\xFFb\"]",
            b"[\"\x80\x80\"]",
            b"[\"cut \xE6\x97\"]",
            b"[\"caf\xE9 x\"]",
            b"{\"k\xFF\": 1}",
            b"[\"\xF0\x9F\x98\"]",
            b"[\"\xED\xA0\x80\"]",
            b"[\"\xC0\xAF\"]",
        ];
        for shape in shapes {
            let mut fixed = shape.to_vec();
            partial_json_repair_kernels::overwrite_malformed(&mut fixed);
            let text = partial_json_repair_kernels::utf8_text(&fixed)
                .expect("every malformed byte replaced");
            let expected = AzaJsonParser::default()
                .parse(text)
                .expect("recovers")
                .value;
            assert_eq!(
                AzaJsonParser::default()
                    .parse(shape)
                    .expect("recovers")
                    .value,
                expected
            );
        }
    }
}
