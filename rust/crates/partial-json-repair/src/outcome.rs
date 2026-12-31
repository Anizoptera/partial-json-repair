//! The one outcome shape: the data, or a typed reason there is none.
//!
//! Status lives OUTSIDE the data, so `{"ok":false}` parses to a SUCCESS holding that object and a
//! failure never has a `value` to mistake for one. Recovered data on failure sits INSIDE the
//! failure, never beside it: `HLD.md` rules that a strict refusal or a stopped scan is never an
//! ordinary success, while the caller still gets what was read.
//!
//! A plain [`Result`] carries that, so `?` works and a Rust caller meets no bespoke enum. `span` and
//! `diagnostics` ride on the two arms rather than on a wrapper, which is what makes "a span on a
//! failure" unrepresentable instead of merely undocumented.
//!
//! The canonical forms below spell the JavaScript object literals the contract corpus records, field
//! order included — see the note at the top of [`crate::report`].

use crate::AzaJsonDocument;
#[cfg(any(test, feature = "conformance"))]
use alloc::string::String;
#[cfg(any(test, feature = "conformance"))]
use core::fmt::Write as _;

#[cfg(any(test, feature = "conformance"))]
use crate::canonical::{AzaJsonCanonical, write_str};
#[cfg(any(test, feature = "conformance"))]
use crate::report::write_list;
use crate::report::{
    AzaJsonCut, AzaJsonDiagnostics, AzaJsonLimited, AzaJsonParseError, AzaJsonPathStep,
    AzaJsonPosition, AzaJsonSourcePath, AzaJsonSpan,
};
use crate::selector::{AzaJsonSelectorField, AzaJsonSelectorReason};
use crate::value::AzaJsonString;

/// A report, kept behind a pointer so a call that did not ask for one does not carry its weight.
///
/// `HLD.md` P4: diagnostics are opt-in so ordinary calls do not pay for explanations they did not
/// request. A `AzaJsonDiagnostics` is three vectors, two counts and a score — over a hundred bytes moved
/// through every return on the DEFAULT path, where it is always absent. Behind a pointer the
/// default costs eight bytes and no allocation, and the caller who asked pays the one allocation
/// they asked for.
pub type Report<'a> = Option<alloc::boxed::Box<AzaJsonDiagnostics<'a>>>;

/// Whether the source finished a recovered value, and which limits cut it.
///
/// `complete` is derived from `cut`, so "complete with a cut" and "incomplete without one" cannot be
/// built. The value itself is never changed to show incompleteness.
///
/// Take a part out with `completion.cut.take()`: it cannot be moved out by a pattern.
#[derive(Clone, Debug, Default, Eq, PartialEq)]
pub struct AzaJsonCompletion {
    /// Where the source ended inside the value; `None` when the source finished it. Boxed because it
    /// is the cold arm: every complete outcome would otherwise carry a path and text's worth of space.
    pub cut: Option<alloc::boxed::Box<AzaJsonCut>>,
    /// The limits that cut content from the value, one entry per kind at its first occurrence;
    /// empty (no allocation) when none fired. On the outcome itself, not only in a requested report:
    /// a value missing members would otherwise read complete, exactly like intact input.
    pub limited: AzaJsonLimits,
    /// Set only when the caller asked to stop once every selector matched
    /// (`AzaJsonSelectedParser::stop_after_matches`): the source offset past which nothing was read,
    /// so nothing after it was checked. `None` whenever the whole input was read.
    pub unchecked_from: Option<usize>,
}

// As for the limits below: every outcome is dropped and nearly none holds a cut, yet the code that frees one
// saved six registers before it looked. Records of ten bytes took 5% longer.
impl Drop for AzaJsonCompletion {
    #[inline(always)]
    fn drop(&mut self) {
        #[cold]
        #[inline(never)]
        fn release(cut: alloc::boxed::Box<AzaJsonCut>) {
            drop(cut);
        }
        if let Some(cut) = self.cut.take() {
            release(cut);
        }
    }
}

/// The limits that cut content from a value, read as a slice.
///
/// One pointer, because nearly every outcome holds none and each carries this through every layer that
/// hands it over: with a `Vec` in place a third of the outcome of a ten-byte record was this field.
#[derive(Clone, Debug, Default, Eq, PartialEq)]
#[expect(clippy::box_collection, reason = "a boxed slice takes two words")]
pub struct AzaJsonLimits(Option<alloc::boxed::Box<alloc::vec::Vec<AzaJsonLimited>>>);

// Every outcome is dropped and nearly none holds a limit: the one test stays where the drop is, where the
// compiler otherwise calls a function for each layer around it.
impl Drop for AzaJsonLimits {
    #[inline(always)]
    fn drop(&mut self) {
        #[cold]
        #[inline(never)]
        #[expect(clippy::box_collection, reason = "the field as it is")]
        fn release(limits: alloc::boxed::Box<alloc::vec::Vec<AzaJsonLimited>>) {
            drop(limits);
        }
        if let Some(limits) = self.0.take() {
            release(limits);
        }
    }
}

impl core::ops::Deref for AzaJsonLimits {
    type Target = [AzaJsonLimited];
    fn deref(&self) -> &[AzaJsonLimited] {
        self.0.as_ref().map_or(&[], |limits| limits)
    }
}

impl FromIterator<AzaJsonLimited> for AzaJsonLimits {
    fn from_iter<I: IntoIterator<Item = AzaJsonLimited>>(limits: I) -> Self {
        let limits: alloc::vec::Vec<_> = limits.into_iter().collect();
        Self((!limits.is_empty()).then(|| alloc::boxed::Box::new(limits)))
    }
}

impl<'l> IntoIterator for &'l AzaJsonLimits {
    type Item = &'l AzaJsonLimited;
    type IntoIter = core::slice::Iter<'l, AzaJsonLimited>;
    fn into_iter(self) -> Self::IntoIter {
        self.iter()
    }
}

impl AzaJsonCompletion {
    /// Whether the source finished the value.
    #[must_use]
    pub const fn is_complete(&self) -> bool {
        self.cut.is_none()
    }

    pub(crate) fn of(cut: Option<AzaJsonCut>) -> Self {
        Self {
            cut: cut.map(alloc::boxed::Box::new),
            limited: AzaJsonLimits::default(),
            unchecked_from: None,
        }
    }

    /// Writes `,"complete":…`, `,"cut":…` when cut and `,"limited":…` when a limit cut the value.
    #[cfg(any(test, feature = "conformance"))]
    #[doc(hidden)]
    pub fn write_fields(&self, out: &mut String) {
        match &self.cut {
            None => out.push_str(",\"complete\":true"),
            Some(cut) => {
                out.push_str(",\"complete\":false,\"cut\":");
                cut.write_canonical(out);
            }
        }
        if !self.limited.is_empty() {
            out.push_str(",\"limited\":");
            write_list(&self.limited, out);
        }
    }
}

/// Data a failed operation still recovered, and whether the source finished it.
///
/// `T` is the verb's own answer type, so a failure hands back what success would have: the value
/// for plain verbs, the selected matches for selected ones (TypeScript's `AzaJsonRecoverSwitches<T>` wrapper).
#[derive(Clone, Debug, Eq, PartialEq)]
pub struct AzaJsonRecovery<T> {
    /// What had been built. The data is real; the status is not success.
    pub value: T,
    /// Whether the source finished it.
    pub completion: AzaJsonCompletion,
}

impl<T> AzaJsonRecovery<T> {
    /// The same recovery read through the verb's projection.
    pub fn map<U>(self, project: impl FnOnce(T) -> U) -> AzaJsonRecovery<U> {
        AzaJsonRecovery {
            value: project(self.value),
            completion: self.completion,
        }
    }
}

impl AzaJsonRecovery<AzaJsonDocument<'_>> {
    /// Detaches from the source. See [`crate::value::AzaJson::into_owned`].
    #[must_use]
    pub fn into_owned(self) -> AzaJsonRecovery<AzaJsonDocument<'static>> {
        AzaJsonRecovery {
            value: self.value.into_owned(),
            completion: self.completion,
        }
    }
}

/// A value, with whatever the options asked to be reported alongside it.
#[derive(Clone, Debug, PartialEq)]
pub struct AzaJsonSuccess<'a, T> {
    /// What was recovered.
    pub value: T,
    /// Whether the source finished the value. `None` where the value is not recovered data — a
    /// span answer or a fragment event — because those describe source, not a value that can be cut.
    pub completion: Option<AzaJsonCompletion>,
    /// The value's extent in the source. Present exactly when `locations` asked for it. Boxed
    /// because it is opt-in: inline, its 64 bytes rode every outcome and every selected item,
    /// moved through each iterator layer per match.
    pub span: Option<alloc::boxed::Box<AzaJsonSpan>>,
    /// A single-value verb found another value after this one (`parse_many` would deliver it), so
    /// a caller reading only `value` knows it may hold the first of two answers. Always `false` on
    /// many-value and stream items, whose later values arrive as items of their own.
    pub more: bool,
    /// Present exactly when `diagnostics` asked for a report.
    pub diagnostics: Report<'a>,
}

// Open per case: holding up to three steps in place (an `Inline` variant, 104 bytes against 24). It
// removed the per-match `Vec` (path-each, key-prefix, key-wide and search-frequent B/A
// 0.96-0.98), but this type is also what recovery's builder returns per placed node
// (`builder.rs` `classify_next`) and what every stream item carries, so view, fragments, merge
// and selected streams rose 2.7-7.2% (`insn.ts` against 9bf36b38). A per-match allocation is
// removed only by a representation that keeps this type small.
/// A match's concrete keys and indexes, read as a slice of steps.
///
/// Why not a `Vec`: a selector naming only keys and indexes names exactly one concrete path, so
/// every match it produces shares the steps compiled once with the selector (a reference count),
/// where a `Vec` cost an allocation plus an owned copy of every key per match. Wildcard and
/// pointer-token selectors still build their own steps, because the input decides them.
#[derive(Clone)]
pub struct AzaJsonMatchPath<'a>(MatchPath<'a>);

#[derive(Clone)]
enum MatchPath<'a> {
    Shared(alloc::sync::Arc<[AzaJsonPathStep<'static>]>),
    // Keys borrow the input on whole-input reads (no copy per hit: owned keys cost `path-each`
    // about 10 of 57/B); stream items, whose buffer is released, hold owned (`'static`) steps.
    Owned(AzaJsonSourcePath<'a>),
    // Of a fragment, noted by the stream until its next call.
    #[cfg(feature = "select")]
    Lent(&'a [AzaJsonPathStep<'a>]),
    // Match `n` of one query, whose path is built only when read (`yy::found`): a reference count
    // per match, never a copy of its steps. A thin `Arc` plus an index keeps this enum at 24 bytes;
    // a fat `(Arc<[step]>, start, len)` variant made it 32, and growing it taxes every stream and
    // view row, which return this type per placed node.
    #[cfg(feature = "select")]
    Found(alloc::sync::Arc<Found<'a>>, u32),
}

#[cfg(feature = "select")]
use crate::yy::found::Found;

impl<'a> AzaJsonMatchPath<'a> {
    pub(crate) fn shared(steps: alloc::sync::Arc<[AzaJsonPathStep<'static>]>) -> Self {
        Self(MatchPath::Shared(steps))
    }

    /// Steps the stream keeps until its next call.
    #[cfg(feature = "select")]
    pub(crate) const fn lent(steps: &'a [AzaJsonPathStep<'a>]) -> Self {
        Self(MatchPath::Lent(steps))
    }

    /// The path of match `hit` of a query, built when read.
    #[cfg(feature = "select")]
    pub(crate) fn found(found: alloc::sync::Arc<Found<'a>>, hit: u32) -> Self {
        Self(MatchPath::Found(found, hit))
    }

    /// The path detached from the input, for an item that outlives it (a stream releases its
    /// buffer): shared steps stay shared, borrowed keys are copied only here.
    #[must_use]
    pub fn into_owned(self) -> AzaJsonMatchPath<'static> {
        AzaJsonMatchPath(match self.0 {
            MatchPath::Shared(steps) => MatchPath::Shared(steps),
            MatchPath::Owned(steps) => {
                MatchPath::Owned(steps.into_iter().map(AzaJsonPathStep::into_owned).collect())
            }
            #[cfg(feature = "select")]
            MatchPath::Lent(steps) => {
                MatchPath::Owned(steps.iter().map(|step| step.clone().into_owned()).collect())
            }
            #[cfg(feature = "select")]
            MatchPath::Found(found, hit) => MatchPath::Owned(
                found
                    .path(hit as usize)
                    .iter()
                    .map(|step| step.clone().into_owned())
                    .collect(),
            ),
        })
    }

    /// The steps as an owned list: free for built steps, a copy for shared ones.
    #[must_use]
    pub fn into_vec(self) -> AzaJsonSourcePath<'a> {
        match self.0 {
            MatchPath::Shared(steps) => steps.to_vec(),
            MatchPath::Owned(steps) => steps,
            #[cfg(feature = "select")]
            MatchPath::Lent(steps) => steps.to_vec(),
            #[cfg(feature = "select")]
            MatchPath::Found(found, hit) => found.path(hit as usize).to_vec(),
        }
    }
}

impl Default for AzaJsonMatchPath<'_> {
    fn default() -> Self {
        Self(MatchPath::Owned(alloc::vec::Vec::new()))
    }
}

impl<'a> From<AzaJsonSourcePath<'a>> for AzaJsonMatchPath<'a> {
    fn from(steps: AzaJsonSourcePath<'a>) -> Self {
        Self(MatchPath::Owned(steps))
    }
}

impl<'a> core::ops::Deref for AzaJsonMatchPath<'a> {
    type Target = [AzaJsonPathStep<'a>];
    fn deref(&self) -> &Self::Target {
        match &self.0 {
            MatchPath::Shared(steps) => steps,
            MatchPath::Owned(steps) => steps,
            #[cfg(feature = "select")]
            MatchPath::Lent(steps) => steps,
            #[cfg(feature = "select")]
            MatchPath::Found(found, hit) => found.path(*hit as usize),
        }
    }
}

impl core::fmt::Debug for AzaJsonMatchPath<'_> {
    fn fmt(&self, f: &mut core::fmt::Formatter<'_>) -> core::fmt::Result {
        f.debug_list().entries(self.iter()).finish()
    }
}

impl PartialEq for AzaJsonMatchPath<'_> {
    fn eq(&self, other: &Self) -> bool {
        **self == **other
    }
}

impl PartialEq<AzaJsonSourcePath<'_>> for AzaJsonMatchPath<'_> {
    fn eq(&self, other: &AzaJsonSourcePath<'_>) -> bool {
        **self == other[..]
    }
}

impl<'s, 'a> IntoIterator for &'s AzaJsonMatchPath<'a> {
    type Item = &'s AzaJsonPathStep<'a>;
    type IntoIter = core::slice::Iter<'s, AzaJsonPathStep<'a>>;
    fn into_iter(self) -> Self::IntoIter {
        self.iter()
    }
}

/// A selected value with the source identity needed to place or explain it.
#[derive(Clone, Debug, PartialEq)]
pub struct AzaJsonMatch<'a, T> {
    /// The selected value, whole when it is a container.
    pub value: T,
    /// Concrete keys and indexes from its recognized root.
    pub path: AzaJsonMatchPath<'a>,
    /// Which recognized root contains this value.
    pub value_index: usize,
    /// Half-open source extent of the selected node, when the call asked for `locations`: a
    /// route reading a parsed tree holds no positions, so spans cost a positioned route and are
    /// paid only on request. Inline (48 bytes): a box cost a malloc and free per match, which a
    /// stopped one-field read pays whole (`get-stop:transcript` B/A 1.14 against inline).
    pub span: Option<AzaJsonSpan>,
    /// Indexes of every supplied selector that named this node.
    pub selectors: crate::AzaJsonSelectorIds,
}

impl<T> AzaJsonMatch<'_, T> {
    /// The match as a public verb delivers it: its span only when the call asked for
    /// `locations`. Applied where each selected verb hands matches out, so every route gives the
    /// same answer (HLD P3) whether it read positions or not (the document walk);
    /// internal steps that need the span (a span answer) read it before this.
    #[must_use]
    pub(crate) fn located(mut self, locations: bool) -> Self {
        if !locations {
            self.span = None;
        }
        self
    }
}

/// The kind of scalar whose contents a fragment stream is delivering.
#[derive(Clone, Copy, Debug, Eq, PartialEq)]
pub enum AzaJsonScalarKind {
    /// A decoded string.
    String,
    /// A JSON number spelling.
    Number,
    /// `true`, `false`, `null`, or an explicitly enabled JavaScript literal.
    Literal,
}

impl AzaJsonScalarKind {
    #[cfg(any(test, feature = "conformance"))]
    const fn as_str(self) -> &'static str {
        match self {
            Self::String => "string",
            Self::Number => "number",
            Self::Literal => "literal",
        }
    }
}

/// One bounded piece of a selected scalar source occurrence.
#[derive(Clone, Debug, PartialEq)]
pub enum AzaJsonFragment<'a> {
    /// Announces a selected scalar before its contents.
    Start {
        /// Unique within this stream.
        id: usize,
        /// Recognized root containing the scalar.
        value_index: usize,
        /// Location in that root. Shared by every occurrence where the selector names keys and
        /// indexes only. It may be lent by the stream until its next call; [`Self::into_owned`] keeps it.
        path: AzaJsonMatchPath<'a>,
        /// Selector indexes naming this occurrence.
        selectors: crate::AzaJsonSelectorIds,
        /// How the data pieces should be interpreted.
        scalar: AzaJsonScalarKind,
    },
    /// A nonempty bounded piece of decoded scalar content.
    Data {
        /// The matching start event's identifier.
        id: usize,
        /// Decoded string content or source spelling for numbers and literals. It may be lent by
        /// the stream until its next call; [`Self::into_owned`] keeps it.
        text: AzaJsonString<'a>,
    },
    /// Confirms that the source occurrence completed.
    End {
        /// The matching start event's identifier.
        id: usize,
        /// Half-open source extent of the scalar.
        span: AzaJsonSpan,
        /// False only for the scalar the end of input cut: its text is what arrived, not a
        /// finished token.
        complete: bool,
        /// What the token turned out to be; `None` when the end of input left nothing recoverable.
        scalar: Option<AzaJsonScalarKind>,
    },
}

/// One bounded piece of a selected scalar's ORIGINAL spelling, from
/// [`crate::AzaJsonSelectedParser::source_fragments`].
///
/// Unlike [`AzaJsonFragment`], the start names no type: the source is handed out before recovery
/// has decided what the token is, so only the end can say it.
#[derive(Clone, Debug, PartialEq)]
pub enum AzaJsonSourceFragment<'a> {
    /// Announces a selected scalar before its spelling.
    Start {
        /// Unique within this stream.
        id: usize,
        /// Recognized root containing the scalar.
        value_index: usize,
        /// Location in that root. Shared by every occurrence where the selector names keys and
        /// indexes only. It may be lent by the stream until its next call; [`Self::into_owned`] keeps it.
        path: AzaJsonMatchPath<'a>,
        /// Selector indexes naming this occurrence.
        selectors: crate::AzaJsonSelectorIds,
    },
    /// A nonempty piece of the original spelling: quotes and escapes kept, never repaired.
    Data {
        /// The matching start event's identifier.
        id: usize,
        /// Source text, decoded from bytes with the usual replacement. It may be lent by the
        /// stream until its next call; [`Self::into_owned`] keeps it.
        text: AzaJsonString<'a>,
    },
    /// Confirms the occurrence ended and says what it was.
    End {
        /// The matching start event's identifier.
        id: usize,
        /// Half-open source extent of the scalar.
        span: AzaJsonSpan,
        /// False only for the scalar the end of input cut.
        complete: bool,
        /// What the token turned out to be; `None` when nothing recoverable arrived.
        scalar: Option<AzaJsonScalarKind>,
    },
}

impl AzaJsonFragment<'_> {
    /// Copies lent text, so the piece outlives the stream's next call.
    #[must_use]
    pub fn into_owned(self) -> AzaJsonFragment<'static> {
        match self {
            Self::Start {
                id,
                value_index,
                path,
                selectors,
                scalar,
            } => AzaJsonFragment::Start {
                id,
                value_index,
                path: path.into_owned(),
                selectors,
                scalar,
            },
            Self::Data { id, text } => AzaJsonFragment::Data {
                id,
                text: text.into_owned(),
            },
            Self::End {
                id,
                span,
                complete,
                scalar,
            } => AzaJsonFragment::End {
                id,
                span,
                complete,
                scalar,
            },
        }
    }
}

impl AzaJsonSourceFragment<'_> {
    /// Copies lent text, so the piece outlives the stream's next call.
    #[must_use]
    pub fn into_owned(self) -> AzaJsonSourceFragment<'static> {
        match self {
            Self::Start {
                id,
                value_index,
                path,
                selectors,
            } => AzaJsonSourceFragment::Start {
                id,
                value_index,
                path: path.into_owned(),
                selectors,
            },
            Self::Data { id, text } => AzaJsonSourceFragment::Data {
                id,
                text: text.into_owned(),
            },
            Self::End {
                id,
                span,
                complete,
                scalar,
            } => AzaJsonSourceFragment::End {
                id,
                span,
                complete,
                scalar,
            },
        }
    }
}

impl<'a> From<AzaJsonFragment<'a>> for AzaJsonSourceFragment<'a> {
    fn from(fragment: AzaJsonFragment<'a>) -> Self {
        match fragment {
            AzaJsonFragment::Start {
                id,
                value_index,
                path,
                selectors,
                ..
            } => Self::Start {
                id,
                value_index,
                path,
                selectors,
            },
            AzaJsonFragment::Data { id, text } => Self::Data { id, text },
            AzaJsonFragment::End {
                id,
                span,
                complete,
                scalar,
            } => Self::End {
                id,
                span,
                complete,
                scalar,
            },
        }
    }
}

/// Detaches an optional report from the source it read.
///
/// The box is rebuilt rather than reused: `Box<Diagnostics<'a>>` and `Box<Diagnostics<'static>>` are
/// different types, so there is no cast that keeps the allocation, and detaching is the point at
/// which a caller has already accepted owning the content.
#[inline]
pub(crate) fn own_report(report: Report<'_>) -> Report<'static> {
    report.map(|d| alloc::boxed::Box::new(d.into_owned()))
}

impl<'a> AzaJsonSuccess<'a, AzaJsonDocument<'a>> {
    /// Detaches from the source. See [`crate::value::AzaJson::into_owned`].
    #[must_use]
    pub fn into_owned(self) -> AzaJsonSuccess<'static, AzaJsonDocument<'static>> {
        AzaJsonSuccess {
            value: self.value.into_owned(),
            completion: self.completion,
            span: self.span,
            more: self.more,
            diagnostics: own_report(self.diagnostics),
        }
    }
}

impl<'a, T> AzaJsonSuccess<'a, T> {
    /// The same success with its value converted: `success.map(AzaJsonFragment::into_owned)` keeps a
    /// lent fragment past the stream's next call.
    pub fn map<U>(self, convert: impl FnOnce(T) -> U) -> AzaJsonSuccess<'a, U> {
        AzaJsonSuccess {
            value: convert(self.value),
            completion: self.completion,
            span: self.span,
            more: self.more,
            diagnostics: self.diagnostics,
        }
    }
}

/// Why there is no value, with the report if one was asked for.
#[derive(Clone, Debug, PartialEq)]
pub struct AzaJsonFailed<'a, F> {
    /// The typed reason.
    pub failure: F,
    /// Present exactly when `diagnostics` asked for a report. Empty rather than absent for a failure
    /// that reached no reader, so a caller whose type promises a report finds one on every branch.
    pub diagnostics: Report<'a>,
}

impl<'a> AzaJsonFailed<'a, AzaJsonParseFailure<'a>> {
    /// Detaches from the source. See [`crate::value::AzaJson::into_owned`].
    #[must_use]
    pub fn into_owned(self) -> AzaJsonFailed<'static, AzaJsonParseFailure<'static>> {
        AzaJsonFailed {
            failure: self.failure.into_owned(),
            diagnostics: own_report(self.diagnostics),
        }
    }
}

/// The one outcome shape, for any verb.
///
/// A plain [`Result`], so `?` works and a Rust caller meets no bespoke enum. The failure arm is
/// BOXED because it is the cold one: a `Result` is as large as its widest arm, and a refusal
/// carrying its issue and what was recovered would otherwise be moved through every SUCCESSFUL
/// return. `Box` derefs, so a caller still writes `e.failure` and never sees the indirection.
pub type AzaJsonOutcome<'a, T, F> =
    Result<AzaJsonSuccess<'a, T>, alloc::boxed::Box<AzaJsonFailed<'a, F>>>;

/// Byte-order marks that declare UTF-16 or UTF-32 bytes, which are then read in that encoding.
///
/// Only a declared encoding is honoured: guessing one from unmarked bytes would misread UTF-8 that
/// happens to hold NUL bytes. Positions stay in bytes of the original input.
#[derive(Clone, Copy, Debug, Eq, PartialEq)]
pub(crate) enum AzaJsonEncoding {
    /// `FE FF`.
    Utf16Be,
    /// `FF FE`, not followed by the UTF-32LE tail.
    Utf16Le,
    /// `00 00 FE FF`.
    Utf32Be,
    /// `FF FE 00 00`.
    Utf32Le,
}

impl AzaJsonEncoding {
    const MARKS: &'static [(&'static [u8], Self)] = &[
        (&[0x00, 0x00, 0xfe, 0xff], Self::Utf32Be),
        (&[0xff, 0xfe, 0x00, 0x00], Self::Utf32Le),
        (&[0xfe, 0xff], Self::Utf16Be),
        (&[0xff, 0xfe], Self::Utf16Le),
    ];

    /// A longer declared mark can still change the encoding decision.
    pub(crate) fn declaration_pending(bytes: &[u8]) -> bool {
        Self::MARKS
            .iter()
            .any(|(mark, _)| bytes.len() < mark.len() && mark.starts_with(bytes))
    }

    /// The UTF-16 or UTF-32 encoding these bytes declare, if any.
    ///
    /// UTF-32LE is tested BEFORE UTF-16LE because its mark begins with the UTF-16LE mark: checking
    /// the shorter one first would report every UTF-32LE document as UTF-16LE, which is a wrong
    /// answer rather than a missing one. A UTF-8 mark is not here: UTF-8 is the default reading,
    /// and its mark is stripped as a repair.
    #[must_use]
    pub(crate) fn declared_by(bytes: &[u8]) -> Option<Self> {
        // The first byte of each mark. No JSON text and no UTF-8 begins with one, and four comparisons take
        // longer than the shortest documents do.
        if !matches!(bytes.first(), Some(0 | 0xFE | 0xFF)) {
            return None;
        }
        Self::MARKS
            .iter()
            .find_map(|(mark, encoding)| bytes.starts_with(mark).then_some(*encoding))
    }
}

/// What a resource bound was bounding when it stopped the scan.
///
/// Every resource whose configured bound can stop recovery.
#[derive(Clone, Copy, Debug, Eq, PartialEq)]
pub enum AzaJsonResource {
    /// Decoder or policy errors exhausted `max_errors`.
    Errors,
    /// Source bytes a stream still needs.
    Buffer,
    /// Container nesting past `max_depth`.
    Depth,
    /// One unfinished scalar token.
    Scalar,
    /// Logical content held in the in-progress value tree.
    Retained,
}

impl AzaJsonResource {
    /// The wire name, identical to the TypeScript union member.
    #[must_use]
    pub const fn as_str(self) -> &'static str {
        match self {
            Self::Errors => "errors",
            Self::Buffer => "buffer",
            Self::Depth => "depth",
            Self::Scalar => "scalar",
            Self::Retained => "retained",
        }
    }
}

/// Why a parse did not succeed.
///
/// None of these panics, and each says what to do next. `NoJsonFound` is NOT the same as parsing the
/// literal `null`, which succeeds with a null value: absence and a null value stay distinguishable
/// without inspecting the value.
///
/// `InvalidInput` from the TypeScript union has no member here: its only cause is a JavaScript
/// caller passing something that is neither a string nor a byte view, and Rust's types refuse that
/// before a call exists.
///
/// `T` is what a failure recovers, the verb's own answer type (see [`AzaJsonRecovery`]).
#[derive(Clone, Debug, Eq, PartialEq)]
pub enum AzaJsonParseFailure<'a, T = AzaJsonDocument<'a>> {
    /// The text held no candidate value.
    NoJsonFound,
    /// Candidate roots existed, but none satisfied the configured root filter.
    NoMatch {
        /// Own keys every accepted object must contain.
        required_keys: alloc::vec::Vec<AzaJsonString<'static>>,
        /// The first object root, when one existed but lacked required keys.
        recovered: Option<AzaJsonRecovery<T>>,
    },
    /// A terminal failure already closed this push stream.
    StreamClosed,
    /// A selector list could not be compiled. Nothing was read: the options describe a parser that
    /// cannot exist, so answering with a value would be answering a different question.
    InvalidOptions {
        /// Which option held the unusable path.
        field: AzaJsonSelectorField,
        /// What was wrong with it.
        reason: AzaJsonSelectorReason,
    },
    /// Fragment delivery selected a container, whose contents cannot be one scalar stream.
    NonScalarSelection {
        /// Concrete selected container path.
        path: AzaJsonSourcePath<'static>,
    },
    /// A construct the configured policy does not accept.
    PolicyRefused {
        /// The FIRST refusal. Later ones are in the report, when one was asked for.
        issue: AzaJsonParseError<'a>,
        /// What had been built when the refusal happened. The data is real; the status is not
        /// success.
        recovered: Option<AzaJsonRecovery<T>>,
    },
    /// A resource bound stopped processing.
    LimitReached {
        /// Which bound.
        resource: AzaJsonResource,
        /// Its value, so a caller can raise it without consulting the documentation.
        limit: usize,
        /// Where, when recovery knows.
        at: Option<AzaJsonPosition>,
        /// What had been built when it stopped.
        recovered: Option<AzaJsonRecovery<T>>,
    },
}

impl<'a, T> AzaJsonParseFailure<'a, T> {
    /// A refusal after eager delivery (occurrences, fragments) carries no recovery: what the root
    /// held already left as items (TypeScript `rootItems`). A limit stop keeps what it holds.
    #[must_use]
    pub(crate) fn after_eager_delivery(self) -> Self {
        match self {
            Self::PolicyRefused { issue, .. } => Self::PolicyRefused {
                issue,
                recovered: None,
            },
            other => other,
        }
    }

    /// What had been built when it failed.
    pub(crate) const fn recovered(&self) -> Option<&AzaJsonRecovery<T>> {
        match self {
            Self::NoMatch { recovered, .. }
            | Self::PolicyRefused { recovered, .. }
            | Self::LimitReached { recovered, .. } => recovered.as_ref(),
            _ => None,
        }
    }

    /// The same failure with `recovered` as what had been built. One that never carries a value stays
    /// as it is.
    pub(crate) fn with_recovered<U>(
        self,
        recovered: Option<AzaJsonRecovery<U>>,
    ) -> AzaJsonParseFailure<'a, U> {
        match self {
            Self::NoJsonFound => AzaJsonParseFailure::NoJsonFound,
            Self::NoMatch { required_keys, .. } => AzaJsonParseFailure::NoMatch {
                required_keys,
                recovered,
            },
            Self::StreamClosed => AzaJsonParseFailure::StreamClosed,
            Self::InvalidOptions { field, reason } => {
                AzaJsonParseFailure::InvalidOptions { field, reason }
            }
            Self::NonScalarSelection { path } => AzaJsonParseFailure::NonScalarSelection { path },
            Self::PolicyRefused { issue, .. } => {
                AzaJsonParseFailure::PolicyRefused { issue, recovered }
            }
            Self::LimitReached {
                resource,
                limit,
                at,
                ..
            } => AzaJsonParseFailure::LimitReached {
                resource,
                limit,
                at,
                recovered,
            },
        }
    }

    /// The same failure and what it recovered, apart.
    pub(crate) fn split_recovered(
        mut self,
    ) -> (AzaJsonParseFailure<'a, ()>, Option<AzaJsonRecovery<T>>) {
        let recovered = match &mut self {
            Self::NoMatch { recovered, .. }
            | Self::PolicyRefused { recovered, .. }
            | Self::LimitReached { recovered, .. } => recovered.take(),
            _ => None,
        };
        (self.with_recovered(None), recovered)
    }

    /// The same failure with its recovery read through the verb's projection.
    pub fn map_recovered<U>(self, project: impl FnOnce(T) -> U) -> AzaJsonParseFailure<'a, U> {
        let (failure, recovered) = self.split_recovered();
        failure.with_recovered(recovered.map(|kept| kept.map(project)))
    }
}

impl AzaJsonParseFailure<'_, ()> {
    pub(crate) fn into_owned_reason(self) -> AzaJsonParseFailure<'static, ()> {
        match self {
            Self::PolicyRefused { issue, .. } => AzaJsonParseFailure::PolicyRefused {
                issue: issue.into_owned(),
                recovered: None,
            },
            Self::NoJsonFound => AzaJsonParseFailure::NoJsonFound,
            Self::NoMatch { required_keys, .. } => AzaJsonParseFailure::NoMatch {
                required_keys,
                recovered: None,
            },
            Self::StreamClosed => AzaJsonParseFailure::StreamClosed,
            Self::InvalidOptions { field, reason } => {
                AzaJsonParseFailure::InvalidOptions { field, reason }
            }
            Self::NonScalarSelection { path } => AzaJsonParseFailure::NonScalarSelection { path },
            Self::LimitReached {
                resource,
                limit,
                at,
                ..
            } => AzaJsonParseFailure::LimitReached {
                resource,
                limit,
                at,
                recovered: None,
            },
        }
    }
}

impl AzaJsonParseFailure<'_> {
    /// Detaches from the source. See [`crate::value::AzaJson::into_owned`].
    #[must_use]
    pub fn into_owned(self) -> AzaJsonParseFailure<'static> {
        let (failure, recovered) = self.split_recovered();
        failure
            .into_owned_reason()
            .with_recovered(recovered.map(AzaJsonRecovery::into_owned))
    }
}

#[cfg(any(test, feature = "conformance"))]
impl<T: AzaJsonCanonical> AzaJsonCanonical for AzaJsonParseFailure<'_, T> {
    fn write_canonical(&self, out: &mut String) {
        out.push_str("{\"kind\":");
        match self {
            Self::NoJsonFound => write_str("no-json-found", out),
            Self::NoMatch {
                required_keys,
                recovered,
            } => {
                write_str("no-match", out);
                out.push_str(",\"expected\":\"object\",\"requiredKeys\":");
                required_keys.write_canonical(out);
                write_recovered(recovered.as_ref(), out);
            }
            Self::StreamClosed => write_str("stream-closed", out),
            Self::InvalidOptions { field, reason } => {
                write_str("invalid-options", out);
                out.push_str(",\"field\":");
                write_str(field.as_str(), out);
                out.push_str(",\"reason\":");
                write_str(reason.as_str(), out);
            }
            Self::NonScalarSelection { path } => {
                write_str("non-scalar-selection", out);
                out.push_str(",\"path\":");
                path.write_canonical(out);
            }
            Self::PolicyRefused { issue, recovered } => {
                write_str("policy-refused", out);
                out.push_str(",\"issue\":");
                issue.write_canonical(out);
                write_recovered(recovered.as_ref(), out);
            }
            Self::LimitReached {
                resource,
                limit,
                at,
                recovered,
            } => {
                write_str("limit-reached", out);
                out.push_str(",\"resource\":");
                write_str(resource.as_str(), out);
                let _ = write!(out, ",\"limit\":{limit}");
                if let Some(at) = at {
                    out.push_str(",\"at\":");
                    at.write_canonical(out);
                }
                write_recovered(recovered.as_ref(), out);
            }
        }
        out.push('}');
    }
}

/// A value the scan recovered that JSON TEXT has no spelling for.
///
/// Reachable only where a leniency produced it: `allowJavaScript` reads `undefined`, `NaN` and
/// `Infinity` as the values JavaScript means by them, and each is a real value a caller may keep.
/// `repair` must hand back text something else can parse, so it refuses rather than inventing a
/// spelling — writing `null` would be a value the source never held, and quoting it a string.
#[derive(Clone, Copy, Debug, Eq, PartialEq)]
pub enum AzaJsonNonJsonKind {
    /// JavaScript's `undefined`.
    Undefined,
    /// A `NaN` double.
    Nan,
    /// A `±Infinity` double.
    Infinity,
}

impl AzaJsonNonJsonKind {
    /// The tag the corpus and a JavaScript caller both spell.
    #[must_use]
    pub const fn as_str(self) -> &'static str {
        match self {
            Self::Undefined => "undefined",
            Self::Nan => "nan",
            Self::Infinity => "infinity",
        }
    }
}

#[cfg(any(test, feature = "conformance"))]
impl AzaJsonCanonical for crate::stringify::AzaJsonEncodingFailure<'_> {
    fn write_canonical(&self, out: &mut String) {
        out.push_str("{\"kind\":");
        match self {
            Self::NonJsonValue { value_kind, path } => {
                write_str("non-json-value", out);
                out.push_str(",\"valueKind\":");
                write_str(value_kind.as_str(), out);
                out.push_str(",\"path\":");
                write_list(path, out);
            }
            Self::LimitReached { limit } => {
                write_str("limit-reached", out);
                let _ = write!(out, ",\"resource\":\"output\",\"limit\":{limit}");
            }
            // Only `stringify_to` reaches it, and the corpus records `stringify`, which owns its sink.
            Self::WriteFailed => write_str("write-failed", out),
        }
        out.push('}');
    }
}

/// Data a failed operation still recovered, spelled as the JavaScript `AzaJsonRecoverSwitches` wrapper.
///
/// The wrapper exists so that "recovered nothing" and "recovered `null`" stay distinguishable: an
/// absent field is the first, `{"value":null}` the second. Flattening it would make a recovered
/// `null` unrepresentable.
#[cfg(any(test, feature = "conformance"))]
fn write_recovered<T: AzaJsonCanonical>(recovered: Option<&AzaJsonRecovery<T>>, out: &mut String) {
    if let Some(recovered) = recovered {
        out.push_str(",\"recovered\":{\"value\":");
        recovered.value.write_canonical(out);
        recovered.completion.write_fields(out);
        out.push('}');
    }
}

#[cfg(any(test, feature = "conformance"))]
impl<T: AzaJsonCanonical> AzaJsonCanonical for AzaJsonSuccess<'_, T> {
    fn write_canonical(&self, out: &mut String) {
        out.push_str("{\"ok\":true,\"value\":");
        self.value.write_canonical(out);
        if let Some(completion) = &self.completion {
            completion.write_fields(out);
        }
        if let Some(span) = &self.span {
            out.push_str(",\"span\":");
            span.write_canonical(out);
        }
        write_report(&self.diagnostics, out);
        if self.more {
            out.push_str(",\"more\":true");
        }
        out.push('}');
    }
}

#[cfg(any(test, feature = "conformance"))]
impl<T: AzaJsonCanonical> AzaJsonCanonical for AzaJsonMatch<'_, T> {
    fn write_canonical(&self, out: &mut String) {
        out.push_str("{\"value\":");
        self.value.write_canonical(out);
        out.push_str(",\"path\":");
        self.path.write_canonical(out);
        let _ = write!(out, ",\"valueIndex\":{},\"span\":", self.value_index);
        match &self.span {
            Some(span) => span.write_canonical(out),
            None => out.push_str("null"),
        }
        out.push_str(",\"selectors\":[");
        for (at, selector) in self.selectors.iter().enumerate() {
            if at > 0 {
                out.push(',');
            }
            let _ = write!(out, "{selector}");
        }
        out.push_str("]}");
    }
}

#[cfg(any(test, feature = "conformance"))]
impl AzaJsonCanonical for AzaJsonFragment<'_> {
    fn write_canonical(&self, out: &mut String) {
        match self {
            Self::Start {
                id,
                value_index,
                path,
                selectors,
                scalar,
            } => {
                out.push_str("{\"kind\":\"start\",\"id\":");
                let _ = write!(out, "{id},\"valueIndex\":{value_index},\"path\":");
                path.write_canonical(out);
                out.push_str(",\"selectors\":[");
                for (at, selector) in selectors.iter().enumerate() {
                    if at > 0 {
                        out.push(',');
                    }
                    let _ = write!(out, "{selector}");
                }
                out.push_str("],\"scalar\":");
                write_str(scalar.as_str(), out);
                out.push('}');
            }
            Self::Data { id, text } => {
                out.push_str("{\"kind\":\"data\",\"id\":");
                let _ = write!(out, "{id},\"text\":");
                text.write_canonical(out);
                out.push('}');
            }
            Self::End {
                id, span, complete, ..
            } => {
                out.push_str("{\"kind\":\"end\",\"id\":");
                let _ = write!(out, "{id},\"span\":");
                span.write_canonical(out);
                let _ = write!(out, ",\"complete\":{complete}");
                out.push('}');
            }
        }
    }
}

#[cfg(any(test, feature = "conformance"))]
impl AzaJsonCanonical for AzaJsonSourceFragment<'_> {
    fn write_canonical(&self, out: &mut String) {
        match self {
            Self::Start {
                id,
                value_index,
                path,
                selectors,
            } => {
                out.push_str("{\"kind\":\"start\",\"id\":");
                let _ = write!(out, "{id},\"valueIndex\":{value_index},\"path\":");
                path.write_canonical(out);
                out.push_str(",\"selectors\":[");
                for (at, selector) in selectors.iter().enumerate() {
                    if at > 0 {
                        out.push(',');
                    }
                    let _ = write!(out, "{selector}");
                }
                out.push_str("]}");
            }
            Self::Data { id, text } => {
                out.push_str("{\"kind\":\"data\",\"id\":");
                let _ = write!(out, "{id},\"text\":");
                text.write_canonical(out);
                out.push('}');
            }
            Self::End {
                id,
                span,
                complete,
                scalar,
            } => {
                out.push_str("{\"kind\":\"end\",\"id\":");
                let _ = write!(out, "{id},\"span\":");
                span.write_canonical(out);
                out.push_str(",\"scalar\":");
                write_str(scalar.map_or("missing", AzaJsonScalarKind::as_str), out);
                let _ = write!(out, ",\"complete\":{complete}");
                out.push('}');
            }
        }
    }
}

#[cfg(any(test, feature = "conformance"))]
impl<F: AzaJsonCanonical> AzaJsonCanonical for AzaJsonFailed<'_, F> {
    fn write_canonical(&self, out: &mut String) {
        out.push_str("{\"ok\":false,\"failure\":");
        self.failure.write_canonical(out);
        write_report(&self.diagnostics, out);
        out.push('}');
    }
}

#[cfg(any(test, feature = "conformance"))]
fn write_report(diagnostics: &Report<'_>, out: &mut String) {
    if let Some(report) = diagnostics {
        out.push_str(",\"diagnostics\":");
        report.write_canonical(out);
    }
}

/// A boxed value records as the value. Needed because the failure arm of an [`AzaJsonOutcome`] is boxed:
/// where the pointer lives is a layout decision, and the contract records values.
#[cfg(any(test, feature = "conformance"))]
impl<T: AzaJsonCanonical + ?Sized> AzaJsonCanonical for alloc::boxed::Box<T> {
    fn write_canonical(&self, out: &mut String) {
        (**self).write_canonical(out);
    }
}

/// Either arm of an outcome, so `Result` needs no wrapper to be recorded.
#[cfg(any(test, feature = "conformance"))]
impl<A: AzaJsonCanonical, B: AzaJsonCanonical> AzaJsonCanonical for Result<A, B> {
    fn write_canonical(&self, out: &mut String) {
        match self {
            Ok(value) => value.write_canonical(out),
            Err(failure) => failure.write_canonical(out),
        }
    }
}

/// A list, spelled as a JSON array. What `parse_many` is recorded as.
#[cfg(any(test, feature = "conformance"))]
impl<T: AzaJsonCanonical> AzaJsonCanonical for alloc::vec::Vec<T> {
    fn write_canonical(&self, out: &mut String) {
        out.push('[');
        for (at, item) in self.iter().enumerate() {
            if at > 0 {
                out.push(',');
            }
            item.write_canonical(out);
        }
        out.push(']');
    }
}

#[cfg(any(test, feature = "conformance"))]
impl AzaJsonCanonical for AzaJsonMatchPath<'_> {
    fn write_canonical(&self, out: &mut String) {
        out.push('[');
        for (at, item) in self.iter().enumerate() {
            if at > 0 {
                out.push(',');
            }
            item.write_canonical(out);
        }
        out.push(']');
    }
}

/// Repaired source text, which `repair` hands back as a JSON string.
#[cfg(any(test, feature = "conformance"))]
impl AzaJsonCanonical for &str {
    fn write_canonical(&self, out: &mut String) {
        write_str(self, out);
    }
}

/// Repaired text, which is borrowed while nothing has been spliced and owned once something has.
/// Which of the two it is, is a cost the caller may care about and never a difference the contract
/// records, so both spell the same string.
#[cfg(any(test, feature = "conformance"))]
impl AzaJsonCanonical for alloc::borrow::Cow<'_, str> {
    fn write_canonical(&self, out: &mut String) {
        write_str(self, out);
    }
}

#[cfg(any(test, feature = "conformance"))]
impl AzaJsonCanonical for String {
    fn write_canonical(&self, out: &mut String) {
        write_str(self, out);
    }
}
