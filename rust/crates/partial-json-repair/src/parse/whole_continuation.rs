//! `parse_many` on whole input a foreign call owns: each pull borrows the input again, so nothing
//! borrows from itself between two pulls.

#[cfg(feature = "select")]
use super::matched::{EveryMatch, PausedMatches};
use super::whole::{EveryValue, PausedValues};
use super::{AzaJsonCancelled, AzaJsonOwnedInput, BoundaryOutcome, bare};
use crate::AzaJsonParser;
#[cfg(feature = "select")]
use crate::AzaJsonSelectedParser;
use alloc::boxed::Box;

/// Owns whole input between foreign pulls; each result borrows it only until transport encoding.
#[doc(hidden)]
pub struct AzaJsonOwnedManyOperation {
    read: ManyRead,
    input: Option<AzaJsonOwnedInput>,
    done: bool,
}

/// The settings of the call and where its read stands between two pulls; `None`: nothing is read
/// yet.
enum ManyRead {
    Values(AzaJsonParser, Option<Box<PausedValues>>),
    #[cfg(feature = "select")]
    Matches(AzaJsonSelectedParser, Option<Box<PausedMatches>>),
}

impl AzaJsonOwnedManyOperation {
    /// Captures configuration without reading source or building a result queue.
    #[must_use]
    pub fn new(options: AzaJsonParser) -> Self {
        Self::of(ManyRead::Values(options, None))
    }

    /// Owns compiled selection while leaving unrelated input unbuilt.
    #[cfg(feature = "select")]
    #[must_use]
    pub fn new_selected(options: AzaJsonSelectedParser) -> Self {
        Self::of(ManyRead::Matches(options, None))
    }

    const fn of(read: ManyRead) -> Self {
        Self {
            read,
            input: None,
            done: false,
        }
    }

    /// Attaches one complete input; an attached or closed operation cannot replace it and hands
    /// the input back. Boxed: a rejection is rare, and the input is too large to move by value.
    pub fn feed(&mut self, input: AzaJsonOwnedInput) -> Result<(), Box<AzaJsonOwnedInput>> {
        if self.done || self.input.is_some() {
            return Err(Box::new(input));
        }
        self.input = Some(match input {
            // Bytes that are text are text to every pull, so they are checked once here.
            AzaJsonOwnedInput::Bytes(bytes) => {
                match partial_json_repair_kernels::utf8_string(bytes) {
                    Ok(text) => AzaJsonOwnedInput::Text(text),
                    Err(bytes) => AzaJsonOwnedInput::Bytes(bytes),
                }
            }
            input => input,
        });
        Ok(())
    }

    /// Whether exhaustion or close has ended delivery.
    #[must_use]
    pub const fn is_closed(&self) -> bool {
        self.done
    }

    /// Releases unread source and scan state without parsing another root.
    pub fn close(&mut self) {
        self.done = true;
        self.input = None;
        match &mut self.read {
            ManyRead::Values(_, paused) => *paused = None,
            #[cfg(feature = "select")]
            ManyRead::Matches(_, paused) => *paused = None,
        }
    }

    /// Delivers one whole-input result without inspecting the next root.
    /// Projection cannot borrow source, so terminal delivery releases input before returning.
    pub fn pull<Output>(
        &mut self,
        project: impl for<'input> FnOnce(BoundaryOutcome<'input>) -> Output,
    ) -> Option<Output> {
        let input = self.input.as_ref().filter(|_| !self.done)?.as_input();
        let output = match &mut self.read {
            ManyRead::Values(options, paused) => {
                if let Some(failure) = options.invalid() {
                    self.done = true;
                    Some(project(BoundaryOutcome::Many(Err(bare(
                        failure,
                        options.diagnostics,
                    )))))
                } else {
                    let mut values = match paused.take() {
                        None => EveryValue::new(options, input),
                        Some(paused) => paused.resume(options, input),
                    };
                    let item = values.next();
                    self.done = item.is_none();
                    *paused = Some(Box::new(values.pause()));
                    item.map(|item| project(BoundaryOutcome::Many(item)))
                }
            }
            #[cfg(feature = "select")]
            ManyRead::Matches(parser, paused) => {
                let mut matches = match paused.take() {
                    None => EveryMatch::new(parser, input),
                    Some(paused) => paused.resume(parser, input),
                };
                let item = matches.next();
                self.done = item.is_none();
                *paused = Some(Box::new(matches.pause()));
                item.map(|item| project(BoundaryOutcome::SelectedMany(item)))
            }
        };
        if self.done {
            self.close();
        }
        output
    }

    /// Stops at the last delivered root without EOF repair or reading later input.
    pub fn stop<Output>(
        &mut self,
        project: impl for<'input> FnOnce(AzaJsonCancelled<'input>) -> Output,
    ) -> Output {
        self.done = true;
        let output = match (&mut self.read, &self.input) {
            #[cfg(feature = "select")]
            (ManyRead::Matches(parser, paused), Some(input)) if paused.is_some() => {
                let paused = paused.take().unwrap_or_else(|| unreachable!("asked above"));
                project(paused.resume(parser, input.as_input()).cancel())
            }
            // Between two values nothing is half read.
            _ => project(AzaJsonCancelled::nothing(None)),
        };
        self.close();
        output
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::{AzaJsonInput, AzaJsonParser};
    use alloc::vec::Vec;
    use core::num::NonZeroUsize;

    /// The owned copy a foreign call makes of the same input the borrowing verbs read.
    fn owned(input: AzaJsonInput<'_>) -> super::super::AzaJsonOwnedInput {
        use super::super::AzaJsonOwnedInput as Owned;
        match input {
            AzaJsonInput::Text(text) => Owned::Text(text.into()),
            AzaJsonInput::Bytes(bytes) => Owned::Bytes(bytes.to_vec()),
            AzaJsonInput::Utf16(units) => Owned::Utf16(units.clone()),
        }
    }

    #[test]
    fn owned_selection_preserves_pending_matches_reports_and_cancellation() {
        for occurrences in [false, true] {
            for fail_fast in [false, true] {
                let options = AzaJsonParser {
                    diagnostics: crate::AzaJsonDiagnosticsMode::On,
                    fail_fast,
                    on_dangerous_key: crate::AzaJsonDangerousKeyPolicy::Reject,
                    ..AzaJsonParser::default()
                };
                let selected = options
                    .select(alloc::vec![alloc::vec![crate::AzaJsonPathSegment::Any]])
                    .expect("selector");
                let selected = if occurrences {
                    selected.occurrences()
                } else {
                    selected
                };
                for text in [
                    "",
                    "no JSON",
                    "{\"a\":1,\"b\":2} {\"c\":[1,2",
                    "{\"a\":\"old\",\"a\":\"new\",\"b\":true}",
                    "{\"a\":1} {\"constructor\":2,\"b\":3}",
                ] {
                    let units: Vec<_> = text.encode_utf16().collect();
                    let utf16 = crate::AzaJsonUtf16::new(&units);
                    for input in [
                        AzaJsonInput::Text(text),
                        AzaJsonInput::Bytes(text.as_bytes()),
                        AzaJsonInput::Utf16(&utf16),
                    ] {
                        let mut operation =
                            AzaJsonOwnedManyOperation::new_selected(selected.clone());
                        operation.feed(owned(input)).expect("input");
                        for expected in selected.parse_many(input) {
                            assert!(
                                operation
                                    .pull(|item| {
                                        let super::super::BoundaryOutcome::SelectedMany(actual) =
                                            item
                                        else {
                                            panic!("selected shape");
                                        };
                                        assert_eq!(
                                            actual, expected,
                                            "{text:?}, occurrences {occurrences}"
                                        );
                                    })
                                    .is_some()
                            );
                        }
                        assert!(operation.pull(|_| panic!("extra selected item")).is_none());
                        assert!(operation.is_closed());
                        let mut operation =
                            AzaJsonOwnedManyOperation::new_selected(selected.clone());
                        operation.feed(owned(input)).expect("input");
                        let mut direct = selected.parse_many(input);
                        if direct.next().is_some() {
                            assert!(operation.pull(|_| ()).is_some());
                            let expected = direct.cancel();
                            operation.stop(|actual| {
                                assert_eq!(actual.recovered, expected.recovered);
                                assert_eq!(actual.matches, expected.matches);
                                assert_eq!(actual.completion, expected.completion);
                                assert_eq!(actual.diagnostics, expected.diagnostics);
                            });
                        }
                    }
                }
            }
        }
    }

    #[test]
    fn owned_many_pulls_preserve_whole_outcomes_and_stop_without_replay() {
        for fail_fast in [false, true] {
            let options = AzaJsonParser {
                diagnostics: crate::AzaJsonDiagnosticsMode::On,
                max_retained: NonZeroUsize::new(8).expect("bound"),
                fail_fast,
                ..AzaJsonParser::default()
            };
            for text in [
                "",
                "no JSON here",
                "42",
                "{\"a\":1} {\"b\":\"longer than retained\"}",
                "{\"a\":1} {\"b\":[1,2",
            ] {
                let units: Vec<_> = text.encode_utf16().collect();
                let utf16 = crate::AzaJsonUtf16::new(&units);
                for input in [
                    AzaJsonInput::Text(text),
                    AzaJsonInput::Bytes(text.as_bytes()),
                    AzaJsonInput::Utf16(&utf16),
                ] {
                    let mut operation = AzaJsonOwnedManyOperation::new(options.clone());
                    operation.feed(owned(input)).expect("first input");
                    assert!(
                        operation.feed(owned(input)).is_err(),
                        "input ownership cannot be replaced"
                    );
                    for expected in options.parse_many(input) {
                        assert!(
                            operation
                                .pull(|item| {
                                    let super::super::BoundaryOutcome::Many(actual) = item else {
                                        panic!("wrong whole-input item");
                                    };
                                    assert_eq!(actual, expected, "input {text:?}");
                                })
                                .is_some()
                        );
                    }
                    assert!(
                        operation
                            .pull(|_| panic!("unexpected extra item"))
                            .is_none()
                    );
                    assert!(operation.is_closed());
                    assert!(
                        operation.input.is_none(),
                        "exhaustion releases the whole source"
                    );
                    operation.close();
                    assert!(operation.input.is_none());
                }
            }
        }
        let text = "{\"a\":1} {\"b\":[1,2";
        let options = AzaJsonParser::default();
        let mut operation = AzaJsonOwnedManyOperation::new(options.clone());
        operation
            .feed(owned(AzaJsonInput::Text(text)))
            .expect("input");
        assert!(
            operation
                .pull(|item| assert!(matches!(item, super::super::BoundaryOutcome::Many(Ok(_)))))
                .is_some()
        );
        operation.stop(|stopped| {
            assert!(
                stopped.recovered.is_none(),
                "never repeat the delivered root or read its successor"
            )
        });
        assert!(
            operation
                .pull(|_| panic!("stopped operation resumed"))
                .is_none()
        );
    }
}
