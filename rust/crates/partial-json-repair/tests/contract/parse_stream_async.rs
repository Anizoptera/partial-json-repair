//! Driving the parser from an asynchronous source, with no executor anywhere.
//!
//! The stream is polled by hand against `Waker::noop`. That is not a shortcut around a runtime — it
//! is the only way to pin what happens on a `Pending`, which is the whole difference between this
//! door and the synchronous one. An executor would hide exactly the behaviour under test by
//! retrying until something was ready.

#![cfg(feature = "async")]

use core::pin::Pin;
use core::task::{Context, Poll, Waker};
use std::collections::VecDeque;

use futures_core::Stream;
use partial_json_repair::{
    AzaJsonOwnedStreamItem, AzaJsonParser, AzaJsonStreamFailure, canonical_of, parse_stream_async,
};

/// A source that hands back one scripted answer per poll, `Pending` included, and reports its end
/// once the script runs out. A real `Stream` implementation, not a stand-in: the trait IS the seam
/// this door is defined against, so implementing it is what the test is supposed to exercise.
struct Scripted<C = &'static str>(VecDeque<Poll<Option<Result<C, &'static str>>>>);

/// Pending preserves the source; failure emits its result before the single incomplete summary.
#[test]
fn summary_waits_for_a_terminal_poll_and_preserves_cleanup_access() {
    use partial_json_repair::AzaJsonStreamEvent;
    let source = Scripted::new([
        Poll::Ready(Some(Ok("{\"a\":1"))),
        Poll::Pending,
        Poll::Ready(Some(Err("offline"))),
        Poll::Ready(Some(Ok("unread"))),
    ]);
    let mut stream = parse_stream_async(source).with_summary();
    let mut cx = Context::from_waker(Waker::noop());
    assert!(Pin::new(&mut stream).poll_next(&mut cx).is_pending());
    assert!(matches!(
        Pin::new(&mut stream).poll_next(&mut cx),
        Poll::Ready(Some(AzaJsonStreamEvent::Item(Err(_))))
    ));
    assert!(matches!(Pin::new(&mut stream).poll_next(&mut cx),
        Poll::Ready(Some(AzaJsonStreamEvent::Summary(summary))) if !summary.complete && summary.roots == 1));
    assert!(matches!(
        Pin::new(&mut stream).poll_next(&mut cx),
        Poll::Ready(None)
    ));
    let mut source = stream.into_source();
    assert_eq!(
        Pin::new(&mut source).poll_next(&mut cx),
        Poll::Ready(Some(Ok("unread")))
    );
}

impl<C> Scripted<C> {
    fn new<const N: usize>(script: [Poll<Option<Result<C, &'static str>>>; N]) -> Self {
        Self(script.into_iter().collect())
    }
}

/// Input past one step of work yields before it is read on, a number in it included, and never pulls
/// another chunk before that.
#[test]
fn retained_numeric_work_yields_without_reading_ahead() {
    let room = f64::MAX_EXP as usize;
    let parser = AzaJsonParser {
        max_retained: core::num::NonZeroUsize::new(room).expect("binary64 exponent range"),
        diagnostics: partial_json_repair::AzaJsonDiagnosticsMode::All,
        ..AzaJsonParser::default()
    };
    let input = format!(
        "{{\"kept\":true,\"n\":0x{}{}}} []",
        "0".repeat(room * 8),
        "f".repeat(room / 2)
    );
    let expected = parser.parse(input.as_str()).expect("direct recovery");
    for cancel in [false, true] {
        let source = Scripted::new([
            Poll::Ready(Some(Ok(input.clone()))),
            Poll::Ready(Some(Ok("unread".to_owned()))),
        ]);
        let mut stream = parser.parse_stream_async(source);
        let mut cx = Context::from_waker(Waker::noop());
        assert!(
            Pin::new(&mut stream).poll_next(&mut cx).is_pending(),
            "numeric conversion must yield within the active chunk"
        );
        if !cancel {
            loop {
                match Pin::new(&mut stream).poll_next(&mut cx) {
                    Poll::Pending => {}
                    Poll::Ready(Some(Ok(actual))) => {
                        assert_eq!(actual.value, expected.value);
                        assert_eq!(actual.completion, expected.completion);
                        break;
                    }
                    other => panic!("numeric recovery was lost: {other:?}"),
                }
            }
        }
        assert_eq!(
            Pin::new(&mut stream.into_source()).poll_next(&mut cx),
            Poll::Ready(Some(Ok("unread".to_owned())))
        );
    }
}

/// A producer failure still owes interruptible recovery of a token that was waiting for EOF.
#[test]
fn source_failure_yields_while_recovering_its_numeric_tail() {
    // Longer than one poll may read, so a poll that reads it all shows.
    let input = format!(
        "{{\"kept\":[{}true],\"n\":0x{}",
        "true,".repeat(4096),
        "f".repeat(f64::MAX_EXP as usize / 2)
    );
    let expected = AzaJsonParser::default()
        .parse(input.as_str())
        .expect("EOF recovery")
        .into_owned();
    let source = Scripted::new([
        Poll::Ready(Some(Ok(input))),
        Poll::Pending,
        Poll::Ready(Some(Err("offline"))),
        Poll::Ready(Some(Ok("unread".to_owned()))),
    ]);
    let mut stream = parse_stream_async(source);
    let mut cx = Context::from_waker(Waker::noop());
    assert!(Pin::new(&mut stream).poll_next(&mut cx).is_pending());
    assert!(
        Pin::new(&mut stream).poll_next(&mut cx).is_pending(),
        "source failure must not bypass conversion checkpoints"
    );
    loop {
        match Pin::new(&mut stream).poll_next(&mut cx) {
            Poll::Pending => {}
            Poll::Ready(Some(Err(failed))) => {
                let AzaJsonStreamFailure::SourceFailed { cause, recovered } = failed.failure else {
                    panic!("original source failure");
                };
                assert_eq!(cause, "offline");
                assert_eq!(recovered.expect("available recovery").value, expected.value);
                break;
            }
            other => panic!("source failure was lost: {other:?}"),
        }
    }
    assert_eq!(
        Pin::new(&mut stream.into_source()).poll_next(&mut cx),
        Poll::Ready(Some(Ok("unread".to_owned())))
    );
}

impl<C: Unpin> Stream for Scripted<C> {
    type Item = Result<C, &'static str>;

    fn poll_next(mut self: Pin<&mut Self>, _cx: &mut Context<'_>) -> Poll<Option<Self::Item>> {
        self.0.pop_front().unwrap_or(Poll::Ready(None))
    }
}

/// A source wait must publish received progress without turning it into completion.
#[cfg(feature = "preview")]
#[test]
fn previews_flush_before_more_input_and_preserve_source_failure() {
    use partial_json_repair::AzaJsonPreviewEvent;
    let source = Scripted::new([
        Poll::Ready(Some(Ok("{\"body\":\"Hel"))),
        Poll::Ready(Some(Ok("lo"))),
        Poll::Pending,
        Poll::Ready(Some(Err("offline"))),
    ]);
    let mut stream = partial_json_repair::STREAMING_PREVIEW
        .parse_stream_async(source)
        .with_summary();
    let mut cx = Context::from_waker(Waker::noop());
    let Poll::Ready(Some(AzaJsonPreviewEvent::Preview { outcome, .. })) =
        Pin::new(&mut stream).poll_next(&mut cx)
    else {
        panic!("the first prefix must be visible");
    };
    let held = outcome.expect("prefix");
    assert_eq!(canonical_of(&held.value), "{\"body\":\"Hel…\"}");
    loop {
        match Pin::new(&mut stream).poll_next(&mut cx) {
            Poll::Pending => continue,
            Poll::Ready(Some(AzaJsonPreviewEvent::Preview { outcome, .. })) => {
                assert_eq!(
                    canonical_of(&outcome.expect("latest prefix").value),
                    "{\"body\":\"Hello…\"}"
                );
                break;
            }
            other => panic!("progress was lost before the source wait: {other:?}"),
        }
    }
    let mut failure = None;
    while failure.is_none() {
        match Pin::new(&mut stream).poll_next(&mut cx) {
            Poll::Ready(Some(AzaJsonPreviewEvent::Item(Err(failed)))) => failure = Some(failed),
            Poll::Pending => {}
            other => panic!("expected source failure: {other:?}"),
        }
    }
    let AzaJsonStreamFailure::SourceFailed { cause, recovered } = failure.expect("failure").failure
    else {
        panic!("source cause");
    };
    assert_eq!(cause, "offline");
    let recovered = recovered.expect("available prefix");
    assert!(!recovered.completion.is_complete());
    assert_eq!(canonical_of(&recovered.value), "{\"body\":\"Hello…\"}");
    assert_eq!(canonical_of(&held.value), "{\"body\":\"Hel…\"}");
    assert!(matches!(Pin::new(&mut stream).poll_next(&mut cx),
        Poll::Ready(Some(AzaJsonPreviewEvent::Summary(summary))) if !summary.complete && summary.roots == 1));
    assert!(matches!(
        Pin::new(&mut stream).poll_next(&mut cx),
        Poll::Ready(None)
    ));
    assert!(stream.into_source().0.is_empty());
}

/// One poll of a stream, so a test reads as the sequence of answers it expects.
fn poll(
    stream: &mut Pin<&mut impl Stream<Item = AzaJsonOwnedStreamItem<&'static str>>>,
) -> Poll<Option<AzaJsonOwnedStreamItem<&'static str>>> {
    stream
        .as_mut()
        .poll_next(&mut Context::from_waker(Waker::noop()))
}

/// The canonical form of a delivered value, so a case names the answer rather than its shape.
fn delivered(polled: Poll<Option<AzaJsonOwnedStreamItem<&'static str>>>) -> String {
    let Poll::Ready(Some(item)) = polled else {
        panic!("expected a value to have been delivered");
    };
    canonical_of(&item.expect("a value, not a refusal").value)
}

/// A chunk that has not arrived yet is not the end of the stream, and it costs no value.
///
/// The defect this exists to catch: reading `Pending` as exhaustion, which closes the tail early and
/// answers a repaired value nobody asked for. Nothing about the types prevents it.
#[test]
fn a_pending_source_is_not_an_ended_one() {
    let source = Scripted::new([
        Poll::Pending,
        Poll::Ready(Some(Ok("{\"a\":1} [2"))),
        Poll::Pending,
        Poll::Ready(Some(Ok(",3]"))),
        Poll::Ready(None),
    ]);
    let mut stream = core::pin::pin!(parse_stream_async(source));

    assert!(poll(&mut stream).is_pending(), "no chunk had arrived yet");
    // The first chunk completes one root and leaves a second open; only the finished one is handed
    // over, because a value that could still grow is not judged early.
    assert_eq!(delivered(poll(&mut stream)), "{\"a\":1}");
    assert!(poll(&mut stream).is_pending(), "the rest had not arrived");
    assert_eq!(delivered(poll(&mut stream)), "[2,3]");
    assert!(
        matches!(poll(&mut stream), Poll::Ready(None)),
        "the source is spent"
    );
}

/// A source that stops by failing still gives up whatever its chunks had already built.
///
/// `HLD.md` rules the recoverable prefix exposed SEPARATELY rather than as a normal completion, so
/// the failure arm carries it and the caller cannot mistake it for a document that ended.
#[test]
fn a_failed_source_exposes_its_prefix() {
    let source = Scripted::new([
        Poll::Ready(Some(Ok("{'a':1,'b':"))),
        Poll::Ready(Some(Err("socket closed"))),
    ]);
    let parser = AzaJsonParser {
        diagnostics: partial_json_repair::AzaJsonDiagnosticsMode::All,
        ..AzaJsonParser::default()
    };
    let mut stream = core::pin::pin!(parser.parse_stream_async(source));

    let Poll::Ready(Some(Err(failed))) = poll(&mut stream) else {
        panic!("the source failed, so the stream must say so");
    };
    let AzaJsonStreamFailure::SourceFailed { cause, recovered } = failed.failure else {
        panic!("transport failure must remain separate from JSON repairs");
    };
    assert_eq!(cause, "socket closed");
    let recovered = recovered.expect("the prefix built a root");
    assert!(!recovered.completion.is_complete());
    assert_eq!(
        recovered.completion.cut.as_ref().expect("cut field").kind,
        partial_json_repair::AzaJsonCutKind::Missing
    );
    assert!(
        !failed
            .diagnostics
            .expect("requested report")
            .repairs
            .is_empty()
    );
    assert_eq!(canonical_of(&recovered.value), "{\"a\":1}");
    assert!(
        matches!(poll(&mut stream), Poll::Ready(None)),
        "a failed source owes nothing further and must not be polled again"
    );
}

#[test]
fn parser_refusal_preserves_the_unpolled_source_for_cleanup() {
    // `strict()` stops at the first policy error, so the first chunk ends the stream unread.
    let source = Scripted::new([
        Poll::Ready(Some(Ok(b"{a:1}".to_vec()))),
        Poll::Ready(Some(Ok(vec![b'0']))),
    ]);
    let mut stream = AzaJsonParser::strict().parse_stream_async(source);
    assert!(matches!(
        poll(&mut Pin::new(&mut stream)),
        Poll::Ready(Some(Err(_)))
    ));
    assert!(matches!(
        poll(&mut Pin::new(&mut stream)),
        Poll::Ready(None)
    ));
    assert!(matches!(
        poll(&mut Pin::new(&mut stream)),
        Poll::Ready(None)
    ));
    assert_eq!(
        stream.into_source().0.len(),
        1,
        "unread chunk remains available for cleanup"
    );
}

#[test]
fn owned_native_chunks_preserve_lone_units() {
    let source = Scripted::new([
        Poll::Ready(Some(Ok(vec![0x22u16, 0xd800]))),
        Poll::Pending,
        Poll::Ready(Some(Ok(vec![0xdc00, 0xd800, 0x22]))),
        Poll::Ready(None),
    ]);
    let mut stream = core::pin::pin!(parse_stream_async(source));
    assert!(poll(&mut stream).is_pending());
    let Poll::Ready(Some(Ok(item))) = poll(&mut stream) else {
        panic!("native value")
    };
    let partial_json_repair::AzaJson::String(text) = item.value.root() else {
        panic!("string")
    };
    assert_eq!(
        text.code_units().collect::<Vec<_>>(),
        [0xd800, 0xdc00, 0xd800]
    );
    assert!(matches!(poll(&mut stream), Poll::Ready(None)));
}
