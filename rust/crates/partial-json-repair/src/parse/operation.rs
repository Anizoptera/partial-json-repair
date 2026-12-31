//! `parse`, `repair`, `find_json_span` and `parse_many` as resumable operations, so any executor
//! can slice the work and stop it.
//!
//! Rust has no host event loop, so instead of execution strategies the caller drives the work:
//! each `step` reads a budget of input and returns. No executor is chosen and nothing blocks (HLD).
//! An operation is the same call the one-call verb makes, so a stepped call returns the same
//! outcome (HLD P3).
//!
//! Reading pauses inside any token. Decoding the input, spelling a repaired text and collecting
//! selected matches run in one go once the value is read.

#[cfg(feature = "select")]
use super::matched::{Answer, FirstMatches};
#[cfg(feature = "std")]
use super::whole::{CallText, WholeText};
use super::whole::{EveryValue, FirstCall, Verb};
use super::{AzaJsonInput, WHOLE_INPUT_SLICE, bare};
use crate::AzaJsonDocument;
use crate::options::AzaJsonParser;
use crate::outcome::{AzaJsonCompletion, AzaJsonOutcome, AzaJsonParseFailure};
use crate::report::{AzaJsonDiagnostics, AzaJsonSpan};
use crate::value::AzaJsonString;
use alloc::boxed::Box;
use core::num::NonZeroUsize;
use core::task::Poll;

/// A `parse`, `repair` or `find_json_span` the caller advances with [`AzaJsonOperation::step`].
///
/// Dropping it releases everything it holds; [`AzaJsonOperation::cancel`] stops it and returns what
/// was recovered so far.
///
/// `F` is the verb's failure: the plain verbs fail with [`AzaJsonParseFailure`], the selected ones
/// carry their matches in it.
pub struct AzaJsonOperation<'a, 'p, T = AzaJsonDocument<'a>, F = AzaJsonParseFailure<'a>>(
    State<'a, 'p, T, F>,
);

enum State<'a, 'p, T, F> {
    /// The settings were refused before any reading; the next step returns it.
    Refused(AzaJsonOutcome<'a, T, F>),
    First(Box<FirstCall<'a, 'p, T, F>>),
    #[cfg(feature = "select")]
    Matches(Box<FirstMatches<'a, 'p, T, F>>),
}

/// What one [`AzaJsonOperation::step`] produced.
pub enum AzaJsonProgress<'a, 'p, T = AzaJsonDocument<'a>, F = AzaJsonParseFailure<'a>> {
    /// The budget ran out before the outcome; step again to continue, nothing is lost.
    Paused(AzaJsonOperation<'a, 'p, T, F>),
    /// The same outcome the one-call verb returns for this input.
    Done(AzaJsonOutcome<'a, T, F>),
}

/// What a cancelled operation had recovered, without end-of-input repair.
#[derive(Debug)]
pub struct AzaJsonCancelled<'a> {
    /// The partial value built before cancellation, if any.
    pub recovered: Option<AzaJsonDocument<'a>>,
    /// Source completion of the recovered root or selected matches, independent of reports.
    pub completion: Option<AzaJsonCompletion>,
    /// Selected nodes recovered so far; present instead of an unbuilt root placeholder.
    pub matches: Option<alloc::vec::Vec<crate::AzaJsonMatch<'a, AzaJsonDocument<'a>>>>,
    /// The report so far when diagnostics were requested; it says the scan did not complete.
    pub diagnostics: Option<Box<AzaJsonDiagnostics<'a>>>,
}

impl<'a> AzaJsonCancelled<'a> {
    /// Nothing was half read.
    pub(crate) const fn nothing(diagnostics: Option<Box<AzaJsonDiagnostics<'a>>>) -> Self {
        Self {
            recovered: None,
            completion: None,
            matches: None,
            diagnostics,
        }
    }
}

impl AzaJsonParser {
    /// Starts [`AzaJsonParser::parse`] as an operation the caller advances in bounded steps.
    pub fn operation<'a>(&self, input: impl Into<AzaJsonInput<'a>>) -> AzaJsonOperation<'a, '_> {
        AzaJsonOperation::first(self, input.into(), Verb::PARSE)
    }

    /// Starts [`AzaJsonParser::repair`] as an operation the caller advances in bounded steps.
    pub fn repair_operation<'a>(
        &self,
        input: impl Into<AzaJsonInput<'a>>,
    ) -> AzaJsonOperation<'a, '_, AzaJsonString<'a>> {
        AzaJsonOperation::first(self, input.into(), Verb::REPAIR)
    }

    /// Starts [`AzaJsonParser::find_json_span`] as an operation the caller advances in bounded steps.
    pub fn span_operation<'a>(
        &self,
        input: impl Into<AzaJsonInput<'a>>,
    ) -> AzaJsonOperation<'a, '_, AzaJsonSpan> {
        AzaJsonOperation::first(self, input.into(), Verb::SPAN)
    }
}

/// The report of input read without damage: none unless asked for, else the clean one.
#[inline]
pub(super) fn clean_report<'a>(options: &AzaJsonParser) -> Option<Box<AzaJsonDiagnostics<'a>>> {
    #[cfg(feature = "report")]
    if options.diagnostics.reporting() {
        return Some(Box::new(AzaJsonDiagnostics {
            scope: options.report_scope(),
            ..crate::report::clean_diagnostics()
        }));
    }
    let _ = options;
    None
}

impl<'a, 'p, T> AzaJsonOperation<'a, 'p, T> {
    fn first(options: &'p AzaJsonParser, input: AzaJsonInput<'a>, verb: Verb<'a, T>) -> Self {
        Self(match options.invalid() {
            Some(failure) => State::Refused(Err(bare(failure, options.diagnostics))),
            None => State::First(Box::new(FirstCall::new(options, input, verb))),
        })
    }
}

impl<'a, 'p, T, F> AzaJsonOperation<'a, 'p, T, F> {
    #[cfg(feature = "select")]
    pub(super) fn selected(
        parser: &'p crate::AzaJsonSelectedParser,
        input: AzaJsonInput<'a>,
        answer: Answer<'a, T, F>,
    ) -> Self {
        Self(State::Matches(Box::new(FirstMatches::new(
            parser, input, answer,
        ))))
    }

    /// Advances at most `slices` work slices of 4,096 bytes of input.
    #[must_use]
    pub fn step(self, slices: NonZeroUsize) -> AzaJsonProgress<'a, 'p, T, F> {
        let bytes = slices.get().saturating_mul(WHOLE_INPUT_SLICE);
        let (read, state) = match self.0 {
            State::Refused(outcome) => return AzaJsonProgress::Done(outcome),
            State::First(mut call) => (call.step(bytes), State::First(call)),
            #[cfg(feature = "select")]
            State::Matches(mut call) => (call.step(bytes), State::Matches(call)),
        };
        match read {
            Poll::Ready(outcome) => AzaJsonProgress::Done(outcome),
            Poll::Pending => AzaJsonProgress::Paused(Self(state)),
        }
    }

    /// Stops the operation and returns the value and report built so far.
    #[must_use]
    pub fn cancel(self) -> AzaJsonCancelled<'a> {
        match self.0 {
            State::Refused(outcome) => {
                AzaJsonCancelled::nothing(outcome.err().and_then(|failed| failed.diagnostics))
            }
            State::First(mut call) => call.cancel(),
            #[cfg(feature = "select")]
            State::Matches(call) => call.cancel(),
        }
    }
}

/// Every value in the input, lazily: what [`AzaJsonParser::parse_many`] returns.
///
/// As an iterator, each `next` reads until the next value. [`AzaJsonManyOperation::step`] bounds
/// that read instead, so an executor can slice a large input; `next` is `step` without a bound, so
/// the two cannot yield different items.
pub struct AzaJsonManyOperation<'a, 'p>(Many<'a, 'p>);

enum Many<'a, 'p> {
    Values(Box<EveryValue<'a, 'p>>),
    /// Delivered through the iteration, so a caller meets every failure the same way.
    Refused(Option<AzaJsonOutcome<'a, AzaJsonDocument<'a>, AzaJsonParseFailure<'a>>>),
}

impl<'a, 'p> AzaJsonManyOperation<'a, 'p> {
    pub(super) fn start(options: &'p AzaJsonParser, input: AzaJsonInput<'a>) -> Self {
        Self(match options.invalid() {
            Some(failure) => Many::Refused(Some(Err(bare(failure, options.diagnostics)))),
            None => Many::Values(Box::new(EveryValue::new(options, input))),
        })
    }

    /// The values of `text`, whose settings are known to stand.
    #[cfg(feature = "std")]
    pub(super) fn over(options: &'p AzaJsonParser, text: CallText<'a>) -> Self {
        Self(Many::Values(Box::new(EveryValue::over(options, text))))
    }

    /// Those from `line` on ([`EveryValue::starting_at`]).
    #[cfg(feature = "std")]
    pub(super) fn starting_at(
        options: &'p AzaJsonParser,
        text: WholeText<'a>,
        line: usize,
    ) -> Self {
        let values = EveryValue::starting_at(options, text, line);
        Self(Many::Values(Box::new(values)))
    }

    #[cfg(feature = "std")]
    pub(super) fn values(&mut self) -> Option<&mut EveryValue<'a, 'p>> {
        match &mut self.0 {
            Many::Values(values) => Some(values),
            Many::Refused(_) => None,
        }
    }
}

impl<'a> AzaJsonManyOperation<'a, '_> {
    /// Reads at most `slices` work slices (4,096 bytes of input each): `Pending` when the budget ran
    /// out, else the next item, or `None` once the input holds no more.
    #[inline]
    pub fn step(
        &mut self,
        slices: NonZeroUsize,
    ) -> Poll<Option<AzaJsonOutcome<'a, AzaJsonDocument<'a>, AzaJsonParseFailure<'a>>>> {
        match &mut self.0 {
            Many::Values(values) => values.step(slices.get().saturating_mul(WHOLE_INPUT_SLICE)),
            Many::Refused(item) => Poll::Ready(item.take()),
        }
    }

    /// Stops reading and returns the value and report built so far for the value in progress.
    #[must_use]
    pub fn cancel(mut self) -> AzaJsonCancelled<'a> {
        match &mut self.0 {
            Many::Values(values) => values.cancel(),
            Many::Refused(item) => {
                let failed = item.take().and_then(Result::err);
                AzaJsonCancelled::nothing(failed.and_then(|failed| failed.diagnostics))
            }
        }
    }
}

impl<'a> Iterator for AzaJsonManyOperation<'a, '_> {
    type Item = AzaJsonOutcome<'a, AzaJsonDocument<'a>, AzaJsonParseFailure<'a>>;

    #[inline]
    fn next(&mut self) -> Option<Self::Item> {
        if let Many::Values(values) = &mut self.0
            && let Some(item) = values.already_read()
        {
            return Some(item);
        }
        loop {
            if let Poll::Ready(item) = self.step(NonZeroUsize::MAX) {
                return item;
            }
        }
    }
}

#[cfg(test)]
#[path = "operation/number_tests.rs"]
mod number_tests;

#[cfg(test)]
#[path = "operation/word_tests.rs"]
mod word_tests;

#[cfg(test)]
#[path = "operation/repair_tests.rs"]
mod repair_tests;

#[cfg(test)]
#[path = "operation/lines_tests.rs"]
mod lines_tests;

#[cfg(test)]
mod tests {
    use super::{AzaJsonOperation, AzaJsonProgress, State};
    use crate::AzaJsonInput;
    use crate::options::{AzaJsonDiagnosticsMode, AzaJsonParser};
    use alloc::{format, vec, vec::Vec};
    use core::num::NonZeroUsize;

    const _: () = {
        const fn send<T: Send>() {}
        send::<AzaJsonOperation<'static, 'static>>();
    };

    pub(super) fn finish<'a, T, F>(
        mut operation: AzaJsonOperation<'a, '_, T, F>,
    ) -> crate::AzaJsonOutcome<'a, T, F> {
        loop {
            match operation.step(NonZeroUsize::MIN) {
                AzaJsonProgress::Paused(next) => operation = next,
                AzaJsonProgress::Done(outcome) => return outcome,
            }
        }
    }

    #[test]
    fn finishing_preserves_reports_and_source_projection_on_every_input_alphabet() {
        let tail = format!("{{\"first\":1}} {{\"later\":\"{}\"}}", "x".repeat(8193));
        for diagnostics in [
            AzaJsonDiagnosticsMode::Off,
            AzaJsonDiagnosticsMode::On,
            AzaJsonDiagnosticsMode::All,
        ] {
            for cap in [0, 1] {
                let parser = AzaJsonParser {
                    diagnostics,
                    max_diagnostics: cap,
                    ..Default::default()
                };
                for text in ["", "[1],[2]", "{'a':1} {a:", "{\"a\":1} 2 3", tail.as_str()] {
                    let wide: Vec<_> = text.encode_utf16().collect();
                    for input in [
                        AzaJsonInput::Text(text),
                        AzaJsonInput::Bytes(text.as_bytes()),
                        AzaJsonInput::Utf16(&crate::AzaJsonUtf16::new(&wide)),
                    ] {
                        assert_eq!(finish(parser.operation(input)), parser.parse(input));
                        assert_eq!(finish(parser.repair_operation(input)), parser.repair(input));
                        assert_eq!(
                            finish(parser.span_operation(input)),
                            parser.find_json_span(input)
                        );
                        #[cfg(feature = "select")]
                        {
                            let selected =
                                parser.clone().select(vec![vec![]]).expect("root selector");
                            assert_eq!(finish(selected.operation(input)), selected.parse(input));
                            assert_eq!(
                                finish(selected.repair_operation(input)),
                                selected.repair(input)
                            );
                            assert_eq!(
                                finish(selected.span_operation(input)),
                                selected.find_json_span(input)
                            );
                        }
                    }
                }
            }
        }
    }

    #[cfg(feature = "select")]
    #[test]
    fn whole_occurrences_share_one_document_in_closing_order() {
        use crate::AzaJsonPathSegment::{AnyDepth, Key};
        let selected = AzaJsonParser::default()
            .select(vec![vec![AnyDepth, Key("n".into())]])
            .unwrap()
            .occurrences();
        let text = r#"{"n":{"n":"a\nb","n":2},"n":3}"#;
        let count = || super::super::CLEAN_READS.with(core::cell::Cell::get);
        let before = count();
        let values = selected.parse(text);
        let spans = selected.find_json_span(text.as_bytes());
        let texts = selected.repair(text);
        let reads = count() - before;
        assert_eq!(values, finish(selected.operation(text)));
        assert_eq!(spans, finish(selected.span_operation(text.as_bytes())));
        assert_eq!(texts, finish(selected.repair_operation(text)));
        assert_eq!(
            texts
                .unwrap()
                .value
                .iter()
                .map(|m| m.value.as_str().unwrap())
                .collect::<Vec<_>>(),
            [r#""a\nb""#, "2", r#"{"n":"a\nb","n":2}"#, "3"]
        );
        assert_eq!(reads, 3);
        for damaged in [
            r#"{"n":[{"name":"Jane","age":"#,
            r#"{"n":[[1,2]], [3,4]], "x":1}"#,
        ] {
            assert_eq!(selected.parse(damaged), finish(selected.operation(damaged)));
            assert_eq!(
                selected.repair(damaged),
                finish(selected.repair_operation(damaged))
            );
            assert_eq!(
                selected.find_json_span(damaged),
                finish(selected.span_operation(damaged))
            );
        }
        // Each ancestor includes the same large leaf. Copying these slices
        // makes the output storage grow with depth times the leaf length.
        let nested = format!(
            "{}\"{}\"{}",
            "{\"n\":".repeat(64),
            "a".repeat(4096),
            "}".repeat(64)
        );
        for input in [
            crate::AzaJsonInput::from(nested.as_str()),
            nested.as_bytes().into(),
        ] {
            let answers = selected.repair(input).unwrap().value;
            assert_eq!(answers.len(), 64);
            for (depth, found) in answers.iter().enumerate() {
                let offset = (64 - depth) * 5;
                let expected = &nested[offset..nested.len() - (64 - depth)];
                let actual = found.value.as_str().unwrap();
                assert_eq!(actual, expected);
                assert_eq!(actual.as_ptr(), expected.as_ptr());
            }
        }
    }

    #[test]
    fn fixed_defaults_preserve_configured_verb_outcomes() {
        // The configured entry still validates options. Compare complete outcomes so bypassing
        // that entry cannot lose source edits, empty-input failure, later values or cut metadata.
        let parser = AzaJsonParser::default();
        let long = format!("{{\"text\":\"{}\"}}", "x".repeat(8193));
        for text in [
            "",
            "[1],[2]",
            "{'a':1,'open':'x",
            "prose {\"x\":1} {\"x\":2}",
            &long,
        ] {
            let wide: Vec<_> = text.encode_utf16().collect();
            for input in [
                AzaJsonInput::Text(text),
                AzaJsonInput::Bytes(text.as_bytes()),
                AzaJsonInput::Utf16(&crate::AzaJsonUtf16::new(&wide)),
            ] {
                assert_eq!(crate::parse(input), parser.parse(input));
                assert_eq!(crate::repair(input), parser.repair(input));
                assert_eq!(crate::find_json_span(input), parser.find_json_span(input));
                assert_eq!(
                    crate::parse_many(input).collect::<Vec<_>>(),
                    parser.parse_many(input).collect::<Vec<_>>()
                );
            }
        }
    }

    #[test]
    fn many_pauses_within_a_value_and_then_yields_every_value() {
        let parser = AzaJsonParser::default();
        let source = [b"[\"".as_slice(), &vec![b'x'; 10_000], b"\"] {\"b\":2}"].concat();
        let mut many = parser.parse_many(source.as_slice());
        assert!(many.step(NonZeroUsize::MIN).is_pending());
        let mut values = 0;
        loop {
            match many.step(NonZeroUsize::MIN) {
                core::task::Poll::Pending => {}
                core::task::Poll::Ready(Some(item)) => {
                    assert!(item.is_ok());
                    values += 1;
                }
                core::task::Poll::Ready(None) => break,
            }
        }
        assert_eq!(values, 2);
    }

    #[test]
    fn cancel_returns_the_recovery_so_far() {
        let parser = AzaJsonParser {
            diagnostics: AzaJsonDiagnosticsMode::On,
            ..AzaJsonParser::default()
        };
        let source = [b"{\"done\":1,\"open\":\"".as_slice(), &vec![b'x'; 10_000]].concat();
        let AzaJsonProgress::Paused(operation) =
            parser.operation(source.as_slice()).step(NonZeroUsize::MIN)
        else {
            panic!("a 10 KB input must not finish in one slice");
        };
        let cancelled = operation.cancel();
        assert!(cancelled.recovered.is_some());
        assert!(
            cancelled
                .diagnostics
                .is_some_and(|report| !report.scan_complete)
        );
    }

    #[test]
    fn escaped_quotes_never_release_the_unread_suffix() {
        let parser = AzaJsonParser::default();
        let slice = super::WHOLE_INPUT_SLICE;
        for slash in [1, slice - 2, slice - 1, slice] {
            let prefix = "x".repeat(slash - 1);
            let source = format!("\"{prefix}\\\"{}unread\"", "y".repeat(3 * slice));
            let mut operation = parser.operation(source.as_bytes());
            for step in 1..=2 {
                let AzaJsonProgress::Paused(next) = operation.step(NonZeroUsize::MIN) else {
                    panic!("escaped quote after {slash} bytes ended step {step}");
                };
                operation = next;
            }
            let doc = operation.cancel().recovered.expect("quoted prefix");
            let crate::AzaJson::String(text) = doc.root() else {
                panic!("lost the quoted prefix");
            };
            let suffix = "y".repeat(2 * slice - slash - 2);
            assert_eq!(text.as_str(), Some(format!("{prefix}\"{suffix}").as_str()));
        }
    }

    #[test]
    fn cancellation_keeps_quoted_root_content_but_never_invents_a_pending_key_value() {
        let parser = AzaJsonParser::default();
        let source = format!("\"{}\"", "x".repeat(8193));
        let AzaJsonProgress::Paused(next) =
            parser.operation(source.as_str()).step(NonZeroUsize::MIN)
        else {
            panic!("quoted root must pause before completion");
        };
        let cancelled = next.cancel();
        let Some(crate::AzaJson::String(text)) =
            cancelled.recovered.as_ref().map(|document| document.root())
        else {
            panic!("cancelled quoted root lost its prefix");
        };
        assert!(!text.text().expect("valid source text").is_empty());
        let body = "\\n猫".repeat(8193);
        let source = format!(r#"["{body}"]"#);
        let AzaJsonProgress::Paused(next) =
            parser.operation(source.as_str()).step(NonZeroUsize::MIN)
        else {
            panic!("nested text must pause before completion");
        };
        let recovered = next.cancel().recovered.expect("partial array");
        let prefix = recovered.root().item(0).expect("partial string");
        let text = prefix.text().expect("valid prefix");
        assert!(text.starts_with("\n猫") && "\n猫".repeat(8193).starts_with(&*text));
        let source = format!("{{\"{}\":1}}", "k".repeat(8193));
        let AzaJsonProgress::Paused(next) =
            parser.operation(source.as_str()).step(NonZeroUsize::MIN)
        else {
            panic!("quoted key must pause before completion");
        };
        let cancelled = next.cancel();
        let Some(crate::AzaJson::Object(object)) =
            cancelled.recovered.as_ref().map(|document| document.root())
        else {
            panic!("cancelled key lost its enclosing object");
        };
        assert!(object.is_empty());
    }

    /// A stepped read (`State::First`) pauses inside large input, answers what `parse` answers at
    /// every budget, and a cancel returns the prefix it read.
    #[test]
    fn a_stepped_read_answers_what_parse_answers() {
        let wide = format!(
            "[{}]",
            (0..6000)
                .map(|i| format!(
                    "{{\"k{i}\":\"v\\u00e9\\n{i}\",\"n\":-{i}.5e3,\"t\":[true,null]}}"
                ))
                .collect::<Vec<_>>()
                .join(",")
        );
        let deep = format!("{}1{}", "[".repeat(240), "]".repeat(240));
        let cases = [
            wide.clone(),
            format!(
                r#"{{"{}":"{}","end":true}}"#,
                "x".repeat(18000),
                "\\n猫".repeat(8000)
            ),
            format!(r#"["{}"more",1]"#, "\\u00e9".repeat(9000)),
            format!(r#"["{}"#, "\\n".repeat(17000)),
            deep,
            format!("{wide} trailing prose"),
            format!("{wide}{wide}"),
            format!("{}, ]", &wide[..wide.len() - 1]),
            format!("{} {}", "\n".repeat(9000), wide),
            alloc::string::String::from("{\"a\":1}"),
        ];
        let parser = AzaJsonParser::default();
        for case in &cases {
            let want = parser.parse(case.as_str());
            for input in [
                AzaJsonInput::Text(case),
                AzaJsonInput::Bytes(case.as_bytes()),
            ] {
                for budget in [1, 2, 7] {
                    let mut operation = parser.operation(input);
                    let mut paused = 0;
                    let got = loop {
                        match operation.step(NonZeroUsize::new(budget).expect("budget")) {
                            AzaJsonProgress::Paused(next) => {
                                paused += usize::from(matches!(next.0, State::First(_)));
                                operation = next;
                            }
                            AzaJsonProgress::Done(outcome) => break outcome,
                        }
                    };
                    assert_eq!(
                        got,
                        want,
                        "budget {budget}, case starting {:?}",
                        &case[..20]
                    );
                    if case.len() > 100_000 && budget == 1 && case == &wide {
                        assert!(paused > 10, "paused only {paused} times");
                    }
                }
            }
        }
        let mut operation = parser.operation(wide.as_str());
        for _ in 0..3 {
            let AzaJsonProgress::Paused(next) = operation.step(NonZeroUsize::MIN) else {
                panic!("a large input pauses");
            };
            operation = next;
        }
        // Whole items and whole members of the last one, in order, each as `parse` reads it.
        let State::First(call) = &mut operation.0 else {
            panic!("read on the foundation");
        };
        assert!(call.step(20_000).is_pending());
        let cancelled = operation.cancel().recovered.expect("read so far");
        let whole = parser.parse(wide.as_str()).expect("clean").value;
        let (crate::AzaJson::Array(read), crate::AzaJson::Array(all)) =
            (cancelled.root(), whole.root())
        else {
            panic!("both are lists");
        };
        assert!(read.len() > 100 && read.len() < all.len());
        for i in 0..read.len() - 1 {
            assert_eq!(read.get(i), all.get(i));
        }
    }
}
