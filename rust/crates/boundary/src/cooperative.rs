//! Own source and its borrowing reader across explicit host checkpoints without detaching values.

use alloc::boxed::Box;
use alloc::sync::Arc;
use alloc::vec::Vec;
use core::future::Future;
use core::pin::Pin;
use core::task::{Context, Poll, Waker};
use partial_json_repair::boundary::AzaJsonOwnedInput;
use partial_json_repair::boundary::{BoundaryKind, BoundaryStep, Stopped};
use spin::Mutex;

use crate::{ConfiguredParser, VERSION, aborted, encode_initial};

#[derive(Default)]
struct Delivery {
    stopped: bool,
    output: Option<Vec<u8>>,
}

// This future is polled only by its owning host handle, never submitted to a runtime executor.
// One suspension exposes one checkpoint or result; the next host call explicitly resumes it.
struct Checkpoint(bool);

impl Future for Checkpoint {
    type Output = ();
    fn poll(mut self: Pin<&mut Self>, context: &mut Context<'_>) -> Poll<()> {
        if self.0 {
            Poll::Ready(())
        } else {
            self.0 = true;
            context.waker().wake_by_ref();
            Poll::Pending
        }
    }
}

/// One owned whole-input call, advanced by the host without an executor or source replay.
pub struct CooperativeOperation {
    future: Option<Pin<Box<dyn Future<Output = ()> + Send>>>,
    delivery: Arc<Mutex<Delivery>>,
}

impl CooperativeOperation {
    /// Own configuration and source without reading them until the first advance.
    #[must_use]
    pub fn new(parser: ConfiguredParser, input: AzaJsonOwnedInput, kind: BoundaryKind) -> Self {
        let delivery = Arc::new(Mutex::new(Delivery::default()));
        let publish = Arc::clone(&delivery);
        let future = Box::pin(async move {
            // The compiler pins source and reader together; no self-borrow escapes this future.
            // Constructing the reader consumes no source; its stop path owns the requested empty
            // report too, so cancellation before the first scan must use that same projection.
            let operation = match &parser {
                ConfiguredParser::Whole(parser) => {
                    parser.boundary_operation(input.as_input(), kind)
                }
                ConfiguredParser::Selected(parser) => {
                    parser.boundary_operation(input.as_input(), kind)
                }
            };
            let mut operation = match operation {
                Ok(operation) => operation,
                Err(item) => {
                    publish.lock().output = Some(encode_initial(*item));
                    return;
                }
            };
            loop {
                if publish.lock().stopped {
                    let mut output = alloc::vec![VERSION];
                    aborted(&operation.stop(), &mut output);
                    publish.lock().output = Some(output);
                    return;
                }
                match operation.advance() {
                    BoundaryStep::Checkpoint => {}
                    BoundaryStep::Item(item) => {
                        publish.lock().output = Some(encode_initial(item));
                        if !operation.is_many() {
                            return;
                        }
                    }
                    BoundaryStep::Complete => return,
                }
                // No lock or borrowed transport result crosses the suspension. The single slot
                // forces demand before another item and encoding finishes before source release.
                Checkpoint(false).await;
            }
        });
        Self {
            future: Some(future),
            delivery,
        }
    }

    /// Pending is a safe checkpoint; ready contains one encoded result or final exhaustion.
    pub fn advance(&mut self) -> Poll<Option<Vec<u8>>> {
        let Some(future) = self.future.as_mut() else {
            return Poll::Ready(None);
        };
        let finished = future
            .as_mut()
            .poll(&mut Context::from_waker(Waker::noop()))
            .is_ready();
        if finished {
            self.future = None;
        }
        let output = self.delivery.lock().output.take();
        match output {
            Some(output) => Poll::Ready(Some(output)),
            None if finished => Poll::Ready(None),
            None => Poll::Pending,
        }
    }

    /// Stop before another reader advance and return only recovery not already delivered.
    pub fn stop(&mut self) -> Option<Vec<u8>> {
        self.delivery.lock().stopped = true;
        match self.advance() {
            Poll::Ready(output) => output,
            Poll::Pending => unreachable!("a resumed checkpoint observes cancellation first"),
        }
    }

    /// Release source, reader, pending result and configuration without EOF repair.
    pub fn close(&mut self) {
        self.future = None;
        self.delivery.lock().output = None;
    }

    /// Whether terminal delivery or explicit closure released the owned operation.
    #[must_use]
    pub fn is_closed(&self) -> bool {
        self.future.is_none()
    }
}

pub(super) fn empty_stop() -> Vec<u8> {
    let mut output = alloc::vec![VERSION];
    aborted(
        &Stopped {
            recovered: None,
            completion: None,
            matches: None,
            diagnostics: None,
        },
        &mut output,
    );
    output
}

#[cfg(test)]
mod tests {
    use super::*;
    use alloc::string::String;
    use partial_json_repair::{AzaJsonDiagnosticsMode, AzaJsonParser, AzaJsonPathSegment};

    fn parser(selected: bool) -> ConfiguredParser {
        let parser = AzaJsonParser {
            diagnostics: AzaJsonDiagnosticsMode::On,
            ..Default::default()
        };
        if selected {
            ConfiguredParser::Selected(
                parser
                    .select(alloc::vec![alloc::vec![AzaJsonPathSegment::Any]])
                    .expect("selector"),
            )
        } else {
            ConfiguredParser::Whole(parser)
        }
    }

    fn request(verb: u8, text: &str, wide: bool) -> Vec<u8> {
        let mut request = alloc::vec![VERSION, verb, u8::from(wide)];
        if wide {
            for unit in text.encode_utf16() {
                request.extend_from_slice(&unit.to_le_bytes());
            }
        } else {
            request.extend_from_slice(text.as_bytes());
        }
        request
    }

    fn finish(operation: &mut CooperativeOperation) -> Vec<u8> {
        loop {
            match operation.advance() {
                Poll::Pending => {}
                Poll::Ready(Some(output)) => {
                    assert!(
                        operation.is_closed(),
                        "single result releases its source before delivery"
                    );
                    assert!(matches!(operation.advance(), Poll::Ready(None)));
                    return output;
                }
                Poll::Ready(None) => panic!("single operation owes an outcome"),
            }
        }
    }

    #[test]
    fn owned_future_preserves_single_verbs_and_selected_outcomes_in_both_alphabets() {
        for selected in [false, true] {
            for (verb, kind) in [
                (crate::PARSE, BoundaryKind::Parse),
                (crate::REPAIR, BoundaryKind::Repair),
                (crate::FIND_JSON_SPAN, BoundaryKind::Span),
            ] {
                for text in [
                    String::from("no JSON"),
                    String::from("{\"a\":1,} {\"later\":2}"),
                    alloc::format!("{{\"a\":\"{}", "hé".repeat(10_000)),
                ] {
                    for wide in [false, true] {
                        let expected = parser(selected).execute(&request(verb, &text, wide));
                        let actual = if wide {
                            let mut operation = CooperativeOperation::new(
                                parser(selected),
                                AzaJsonOwnedInput::Utf16(partial_json_repair::AzaJsonUtf16::new(
                                    &text.encode_utf16().collect::<Vec<_>>(),
                                )),
                                kind,
                            );
                            finish(&mut operation)
                        } else {
                            let mut operation = CooperativeOperation::new(
                                parser(selected),
                                AzaJsonOwnedInput::Bytes(text.clone().into_bytes()),
                                kind,
                            );
                            finish(&mut operation)
                        };
                        assert_eq!(
                            actual, expected,
                            "selected {selected}, verb {verb}, wide {wide}"
                        );
                    }
                }
            }
        }
    }

    #[test]
    fn cancellation_keeps_the_original_reader_and_releases_the_owner() {
        let text = alloc::format!("{{\"ready\":1,\"body\":\"{}\"}}", "x".repeat(20_000));
        for selected in [false, true] {
            for (verb, kind) in [
                (crate::PARSE, BoundaryKind::Parse),
                (crate::REPAIR, BoundaryKind::Repair),
                (crate::FIND_JSON_SPAN, BoundaryKind::Span),
            ] {
                let mut operation = CooperativeOperation::new(
                    parser(selected),
                    AzaJsonOwnedInput::Bytes(text.clone().into_bytes()),
                    kind,
                );
                assert!(
                    matches!(operation.advance(), Poll::Pending),
                    "must pause inside the root"
                );
                let mut reads = 0;
                let expected =
                    parser(selected).execute_controlled(&request(verb, &text, false), || {
                        reads += 1;
                        reads > 1
                    });
                assert_eq!(operation.stop(), Some(expected));
                assert!(operation.is_closed());
                assert!(
                    operation.stop().is_none(),
                    "stopped recovery is delivered once"
                );
                operation.close();
                assert!(matches!(operation.advance(), Poll::Ready(None)));
            }
        }
    }

    #[test]
    fn cancellation_before_scanning_preserves_the_requested_empty_report() {
        let text = "{\"ready\":1}";
        let mut operation = CooperativeOperation::new(
            parser(false),
            AzaJsonOwnedInput::Bytes(text.as_bytes().to_vec()),
            BoundaryKind::Parse,
        );
        let expected =
            parser(false).execute_controlled(&request(crate::PARSE, text, false), || true);
        assert_eq!(operation.stop(), Some(expected));
    }

    #[test]
    fn many_pulls_preserve_source_order_without_a_result_batch_or_replay() {
        let text = "{\"a\":1,\"b\":2} {\"c\":[1,2";
        for selected in [false, true] {
            let expected = match parser(selected) {
                ConfiguredParser::Whole(parser) => parser
                    .parse_many(text)
                    .map(|item| encode_initial(crate::BoundaryOutcome::Many(item)))
                    .collect::<Vec<_>>(),
                ConfiguredParser::Selected(parser) => parser
                    .parse_many(text)
                    .map(|item| encode_initial(crate::BoundaryOutcome::SelectedMany(item)))
                    .collect(),
            };
            let mut operation = CooperativeOperation::new(
                parser(selected),
                AzaJsonOwnedInput::Bytes(text.as_bytes().to_vec()),
                BoundaryKind::ParseMany,
            );
            let mut actual = Vec::new();
            loop {
                match operation.advance() {
                    Poll::Pending => {}
                    Poll::Ready(Some(item)) => {
                        assert!(
                            !operation.is_closed(),
                            "many delivery must suspend before reading the successor"
                        );
                        actual.push(item);
                    }
                    Poll::Ready(None) => break,
                }
            }
            assert_eq!(actual, expected);
            assert!(operation.is_closed());
            assert!(
                operation.stop().is_none(),
                "exhausted delivery cannot replay a root"
            );
        }
    }
}
