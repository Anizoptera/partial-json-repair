//! One whole-input operation shared by host transports.

#[cfg(feature = "select")]
use super::matched::{EveryMatch, FirstMatches};
use super::whole::{EveryValue, FirstCall, Verb};
use super::{AzaJsonInput, AzaJsonMatches};
use crate::AzaJsonDocument;
use crate::options::AzaJsonParser;
#[cfg(feature = "select")]
use crate::options::AzaJsonSelectedParser;
use crate::outcome::{AzaJsonFailed, AzaJsonMatch, AzaJsonOutcome, AzaJsonParseFailure, Report};
use crate::report::AzaJsonSpan;
use crate::value::AzaJsonString;
use alloc::boxed::Box;
use alloc::vec::Vec;
use core::task::Poll;

/// The projection one request asks the shared reader to produce.
#[derive(Clone, Copy)]
#[doc(hidden)]
pub enum BoundaryKind {
    /// The first recovered value.
    Parse,
    /// Every recovered value.
    ParseMany,
    /// Repaired source text for the first value.
    Repair,
    /// The first value's source extent.
    Span,
}

/// One typed result produced by [`BoundaryOperation`].
#[doc(hidden)]
pub enum BoundaryOutcome<'a> {
    /// One unselected parse result.
    Parse(AzaJsonOutcome<'a, AzaJsonDocument<'a>, AzaJsonParseFailure<'a>>),
    /// One selected parse result.
    Selected(AzaJsonOutcome<'a, AzaJsonMatches<'a>, AzaJsonParseFailure<'a, AzaJsonMatches<'a>>>),
    /// One unselected parse-many item.
    Many(AzaJsonOutcome<'a, AzaJsonDocument<'a>, AzaJsonParseFailure<'a>>),
    /// One selected parse-many item.
    SelectedMany(
        AzaJsonOutcome<
            'a,
            AzaJsonMatch<'a, AzaJsonDocument<'a>>,
            AzaJsonParseFailure<'a, AzaJsonMatches<'a>>,
        >,
    ),
    /// One unselected repair result.
    Repair(AzaJsonOutcome<'a, AzaJsonString<'a>, AzaJsonParseFailure<'a>>),
    /// One selected repair result.
    SelectedRepair(
        AzaJsonOutcome<
            'a,
            Vec<AzaJsonMatch<'a, AzaJsonString<'a>>>,
            AzaJsonParseFailure<'a, AzaJsonMatches<'a>>,
        >,
    ),
    /// One unselected span result.
    Span(AzaJsonOutcome<'a, AzaJsonSpan, AzaJsonParseFailure<'a>>),
    /// One selected span result.
    SelectedSpan(
        AzaJsonOutcome<
            'a,
            Vec<AzaJsonMatch<'a, AzaJsonSpan>>,
            AzaJsonParseFailure<'a, AzaJsonMatches<'a>>,
        >,
    ),
}

/// One bounded advance of a whole-input operation.
#[doc(hidden)]
pub enum BoundaryStep<'a> {
    /// More source remains after this safe point.
    Checkpoint,
    /// One result is ready for transport encoding.
    Item(BoundaryOutcome<'a>),
    /// No further result can complete.
    Complete,
}

/// State already recovered when an executor stops the operation.
#[doc(hidden)]
pub struct Stopped<'a> {
    /// Partial value built before cancellation.
    pub recovered: Option<AzaJsonDocument<'a>>,
    /// Source completion retained with the root or matches, even without a report.
    pub completion: Option<crate::AzaJsonCompletion>,
    /// Selected nodes retained instead of an unbuilt root placeholder.
    pub matches: Option<Vec<AzaJsonMatch<'a, AzaJsonDocument<'a>>>>,
    /// Diagnostics collected before cancellation, when requested.
    pub diagnostics: Report<'a>,
}

/// One host-owned request.
#[doc(hidden)]
pub struct BoundaryOperation<'a, 'p>(Request<'a, 'p>);

enum Request<'a, 'p> {
    Parse(Box<FirstCall<'a, 'p, AzaJsonDocument<'a>, AzaJsonParseFailure<'a>>>),
    Repair(Box<FirstCall<'a, 'p, AzaJsonString<'a>, AzaJsonParseFailure<'a>>>),
    Span(Box<FirstCall<'a, 'p, AzaJsonSpan, AzaJsonParseFailure<'a>>>),
    Many(Box<EveryValue<'a, 'p>>),
    #[cfg(feature = "select")]
    Matches(Box<Answered<'a, 'p, AzaJsonMatches<'a>>>),
    #[cfg(feature = "select")]
    MatchTexts(Box<Answered<'a, 'p, Vec<AzaJsonMatch<'a, AzaJsonString<'a>>>>>),
    #[cfg(feature = "select")]
    MatchSpans(Box<Answered<'a, 'p, Vec<AzaJsonMatch<'a, AzaJsonSpan>>>>),
    #[cfg(feature = "select")]
    EveryMatch(Box<EveryMatch<'a, 'p>>),
    Done,
}

#[cfg(feature = "select")]
type Answered<'a, 'p, T> = FirstMatches<'a, 'p, T, AzaJsonParseFailure<'a, AzaJsonMatches<'a>>>;

impl<'a, 'p> Request<'a, 'p> {
    fn new(options: &'p AzaJsonParser, input: AzaJsonInput<'a>, kind: BoundaryKind) -> Self {
        match kind {
            BoundaryKind::Parse => {
                Self::Parse(Box::new(FirstCall::new(options, input, Verb::PARSE)))
            }
            BoundaryKind::Repair => {
                Self::Repair(Box::new(FirstCall::new(options, input, Verb::REPAIR)))
            }
            BoundaryKind::Span => Self::Span(Box::new(FirstCall::new(options, input, Verb::SPAN))),
            BoundaryKind::ParseMany => Self::Many(Box::new(EveryValue::new(options, input))),
        }
    }

    #[cfg(feature = "select")]
    fn selected(
        parser: &'p AzaJsonSelectedParser,
        input: AzaJsonInput<'a>,
        kind: BoundaryKind,
    ) -> Self {
        use super::matched::Answer;
        match kind {
            BoundaryKind::Parse => {
                Self::Matches(Box::new(FirstMatches::new(parser, input, Answer::VALUES)))
            }
            BoundaryKind::Repair => {
                Self::MatchTexts(Box::new(FirstMatches::new(parser, input, Answer::TEXTS)))
            }
            BoundaryKind::Span => {
                Self::MatchSpans(Box::new(FirstMatches::new(parser, input, Answer::SPANS)))
            }
            BoundaryKind::ParseMany => Self::EveryMatch(Box::new(EveryMatch::new(parser, input))),
        }
    }

    fn advance(&mut self) -> BoundaryStep<'a> {
        const SLICE: usize = super::WHOLE_INPUT_SLICE;
        let read = match self {
            #[cfg(feature = "select")]
            Self::Matches(call) => call.step(SLICE).map(BoundaryOutcome::Selected),
            #[cfg(feature = "select")]
            Self::MatchTexts(call) => call.step(SLICE).map(BoundaryOutcome::SelectedRepair),
            #[cfg(feature = "select")]
            Self::MatchSpans(call) => call.step(SLICE).map(BoundaryOutcome::SelectedSpan),
            #[cfg(feature = "select")]
            Self::EveryMatch(matches) => {
                return match matches.step(SLICE) {
                    Poll::Pending => BoundaryStep::Checkpoint,
                    Poll::Ready(Some(item)) => {
                        BoundaryStep::Item(BoundaryOutcome::SelectedMany(item))
                    }
                    Poll::Ready(None) => BoundaryStep::Complete,
                };
            }
            Self::Parse(call) => call.step(SLICE).map(BoundaryOutcome::Parse),
            Self::Repair(call) => call.step(SLICE).map(BoundaryOutcome::Repair),
            Self::Span(call) => call.step(SLICE).map(BoundaryOutcome::Span),
            Self::Many(values) => {
                return match values.step(SLICE) {
                    Poll::Pending => BoundaryStep::Checkpoint,
                    Poll::Ready(Some(item)) => BoundaryStep::Item(BoundaryOutcome::Many(item)),
                    Poll::Ready(None) => BoundaryStep::Complete,
                };
            }
            Self::Done => return BoundaryStep::Complete,
        };
        let Poll::Ready(outcome) = read else {
            return BoundaryStep::Checkpoint;
        };
        *self = Self::Done;
        BoundaryStep::Item(outcome)
    }

    fn stop(&mut self) -> super::AzaJsonCancelled<'a> {
        match core::mem::replace(self, Self::Done) {
            Self::Parse(mut call) => call.cancel(),
            Self::Repair(mut call) => call.cancel(),
            Self::Span(mut call) => call.cancel(),
            Self::Many(mut values) => values.cancel(),
            #[cfg(feature = "select")]
            Self::Matches(call) => call.cancel(),
            #[cfg(feature = "select")]
            Self::MatchTexts(call) => call.cancel(),
            #[cfg(feature = "select")]
            Self::MatchSpans(call) => call.cancel(),
            #[cfg(feature = "select")]
            Self::EveryMatch(matches) => matches.cancel(),
            Self::Done => super::AzaJsonCancelled::nothing(None),
        }
    }
}

impl<'a> From<super::AzaJsonCancelled<'a>> for Stopped<'a> {
    fn from(cancelled: super::AzaJsonCancelled<'a>) -> Self {
        Self {
            recovered: cancelled.recovered,
            completion: cancelled.completion,
            matches: cancelled.matches,
            diagnostics: cancelled.diagnostics,
        }
    }
}

impl<'a> BoundaryOperation<'a, '_> {
    /// Whether this operation emits a collection of results.
    #[must_use]
    pub fn is_many(&self) -> bool {
        match &self.0 {
            #[cfg(feature = "select")]
            Request::EveryMatch(_) => true,
            call => matches!(call, Request::Many(_)),
        }
    }

    /// Advances to the next cancellation checkpoint or result.
    pub fn advance(&mut self) -> BoundaryStep<'a> {
        self.0.advance()
    }

    /// Stops without end-of-input repair and returns only state already built.
    pub fn stop(&mut self) -> Stopped<'a> {
        self.0.stop().into()
    }
}

impl AzaJsonParser {
    /// Starts a transport operation over the same reader used by direct Rust calls.
    #[doc(hidden)]
    pub fn boundary_operation<'a>(
        &self,
        input: impl Into<AzaJsonInput<'a>>,
        kind: BoundaryKind,
    ) -> Result<BoundaryOperation<'a, '_>, Box<BoundaryOutcome<'a>>> {
        if let Some(failure) = self.invalid() {
            let failure = super::bare(failure, self.diagnostics);
            return Err(Box::new(initial_outcome(failure, kind)));
        }
        Ok(BoundaryOperation(Request::new(self, input.into(), kind)))
    }
}

#[cfg(feature = "select")]
impl AzaJsonSelectedParser {
    /// Starts a selected transport operation over the same reader used by direct Rust calls.
    #[doc(hidden)]
    pub fn boundary_operation<'a>(
        &self,
        input: impl Into<AzaJsonInput<'a>>,
        kind: BoundaryKind,
    ) -> Result<BoundaryOperation<'a, '_>, Box<BoundaryOutcome<'a>>> {
        let call = Request::selected(self, input.into(), kind);
        Ok(BoundaryOperation(call))
    }
}

/// Only invalid options fail before reading, and a selected parser validated its options when it
/// was built, so only the plain parser reaches this.
fn initial_outcome<'a>(
    failure: Box<AzaJsonFailed<'a, AzaJsonParseFailure<'a>>>,
    kind: BoundaryKind,
) -> BoundaryOutcome<'a> {
    match kind {
        BoundaryKind::Parse => BoundaryOutcome::Parse(Err(failure)),
        BoundaryKind::Repair => BoundaryOutcome::Repair(Err(failure)),
        BoundaryKind::Span => BoundaryOutcome::Span(Err(failure)),
        BoundaryKind::ParseMany => BoundaryOutcome::Many(Err(failure)),
    }
}

#[cfg(test)]
mod tests {
    use super::{AzaJsonParser, BoundaryKind, BoundaryStep};
    use crate::options::AzaJsonDiagnosticsMode;
    use alloc::vec;

    #[test]
    fn a_later_value_sets_more_as_the_direct_verb_does() {
        let parser = AzaJsonParser::default();
        let input = b"{\"a\":1} {\"b\":2}".as_slice();
        let Ok(mut operation) = parser.boundary_operation(input, BoundaryKind::Parse) else {
            panic!("valid parser configuration must start an operation");
        };
        let outcome = loop {
            match operation.advance() {
                BoundaryStep::Item(super::BoundaryOutcome::Parse(outcome)) => break outcome,
                BoundaryStep::Checkpoint => {}
                _ => panic!("parse yields one parse outcome"),
            }
        };
        assert!(outcome.is_ok_and(|success| success.more));
        assert!(parser.parse(input).is_ok_and(|success| success.more));
    }

    #[test]
    fn stopping_marks_requested_diagnostics_incomplete() {
        let parser = AzaJsonParser {
            diagnostics: AzaJsonDiagnosticsMode::On,
            ..AzaJsonParser::default()
        };
        let source = [b"{\"open\":\"".as_slice(), &vec![b'x'; 10_000]].concat();
        let Ok(mut operation) = parser.boundary_operation(source.as_slice(), BoundaryKind::Parse)
        else {
            panic!("valid parser configuration must start an operation");
        };
        assert!(matches!(operation.advance(), BoundaryStep::Checkpoint));

        assert!(!operation.stop().diagnostics.unwrap().scan_complete);
    }

    #[test]
    fn finishing_keeps_the_requested_root_on_transport_cancellation() {
        for diagnostics in [AzaJsonDiagnosticsMode::Off, AzaJsonDiagnosticsMode::On] {
            let parser = AzaJsonParser {
                diagnostics,
                ..Default::default()
            };
            let source = alloc::format!("{{\"first\":1}} {{\"later\":\"{}\"}}", "x".repeat(20_000));
            let selected = parser
                .clone()
                .select(vec![vec![crate::AzaJsonPathSegment::Key("first".into())]])
                .expect("field selector");
            for selecting in [false, true] {
                for kind in [
                    BoundaryKind::Parse,
                    BoundaryKind::Repair,
                    BoundaryKind::Span,
                ] {
                    let mut operation = if selecting {
                        selected.boundary_operation(source.as_str(), kind)
                    } else {
                        parser.boundary_operation(source.as_str(), kind)
                    }
                    .ok()
                    .expect("operation");
                    loop {
                        assert!(
                            matches!(operation.advance(), BoundaryStep::Checkpoint),
                            "finishing must pause"
                        );
                        let finishing = match &operation.0 {
                            super::Request::Parse(call) => call.has_value(),
                            super::Request::Repair(call) => call.has_value(),
                            super::Request::Span(call) => call.has_value(),
                            super::Request::Matches(call) => call.has_value(),
                            super::Request::MatchTexts(call) => call.has_value(),
                            super::Request::MatchSpans(call) => call.has_value(),
                            _ => true,
                        };
                        if finishing {
                            break;
                        }
                    }
                    let stopped = operation.stop();
                    if selecting {
                        assert!(stopped.recovered.is_none());
                        assert_eq!(
                            stopped.matches,
                            Some(
                                selected
                                    .parse("{\"first\":1}")
                                    .expect("selected first root")
                                    .value
                            )
                        );
                    } else {
                        assert_eq!(
                            stopped.recovered,
                            Some(crate::parse("{\"first\":1}").expect("first root").value)
                        );
                        assert!(stopped.matches.is_none());
                    }
                    match stopped.diagnostics {
                        Some(report) => assert!(!report.scan_complete),
                        None => assert!(!diagnostics.reporting()),
                    }
                    assert!(matches!(operation.advance(), BoundaryStep::Complete));
                }
            }
        }
    }
}
