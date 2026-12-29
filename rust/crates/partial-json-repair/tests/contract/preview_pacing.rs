//! Exercise publication waits through a real executor and real channel wakeups.
#![cfg(all(feature = "preview", feature = "async", feature = "std"))]

use core::cell::Cell;
use core::future::{Future, poll_fn};
use core::pin::Pin;
use core::task::{Context, Poll};
use futures_core::Stream;
use partial_json_repair::{
    AzaJsonPreviewEvent, AzaJsonStreamPacing, NETWORK_PREVIEW, canonical_of,
};
use std::rc::Rc;
use tokio::sync::mpsc;

struct Input(mpsc::UnboundedReceiver<Result<&'static str, &'static str>>);
impl Stream for Input {
    type Item = Result<&'static str, &'static str>;
    fn poll_next(mut self: Pin<&mut Self>, cx: &mut Context<'_>) -> Poll<Option<Self::Item>> {
        self.0.poll_recv(cx)
    }
}

#[cfg(feature = "select")]
#[test]
fn invalid_skip_does_not_poll_an_asynchronous_source() {
    use partial_json_repair::{
        AzaJsonParseFailure, AzaJsonParser, AzaJsonPathSegment, AzaJsonStreamFailure,
    };
    let parser = AzaJsonParser {
        skip: vec![vec![AzaJsonPathSegment::Index(0)]].into(),
        ..AzaJsonParser::default()
    };
    let (sender, receiver) = mpsc::unbounded_channel();
    sender.send(Ok("{}")).expect("open channel");
    let mut stream = parser.parse_stream_async(Input(receiver));
    let mut context = Context::from_waker(core::task::Waker::noop());
    let Poll::Ready(Some(Err(failed))) = Pin::new(&mut stream).poll_next(&mut context) else {
        panic!("invalid options must fail before polling input");
    };
    assert!(matches!(
        failed.failure,
        AzaJsonStreamFailure::Parse(AzaJsonParseFailure::InvalidOptions { .. })
    ));
    assert!(matches!(
        Pin::new(&mut stream).poll_next(&mut context),
        Poll::Ready(None)
    ));
    let mut source = stream.into_source().0;
    assert_eq!(
        source.try_recv(),
        Ok(Ok("{}")),
        "the native channel remains unread"
    );
}

// A cooperative checkpoint can return Pending before the channel runs dry. For direct
// polls isolate source waits from both that yield and publication while descheduled.
const SOURCE_WAITS: AzaJsonStreamPacing = AzaJsonStreamPacing {
    work_microseconds: core::num::NonZeroU32::MAX,
    publication: core::time::Duration::MAX,
};

struct Timer {
    sleep: Pin<Box<tokio::time::Sleep>>,
    active: Rc<Cell<usize>>,
}

fn counted_timer(timers: Rc<Cell<usize>>) -> impl Fn(core::time::Duration) -> Timer {
    move |delay| {
        timers.set(timers.get() + 1);
        assert_eq!(timers.get(), 1, "only one publication wait may be owned");
        Timer {
            sleep: Box::pin(tokio::time::sleep(delay)),
            active: timers.clone(),
        }
    }
}

#[cfg(feature = "select")]
#[test]
fn invalid_skip_preview_does_not_poll_an_asynchronous_source() {
    use partial_json_repair::{
        AzaJsonParseFailure, AzaJsonParser, AzaJsonPathSegment, AzaJsonStreamFailure,
    };
    let parser = AzaJsonParser {
        skip: vec![vec![AzaJsonPathSegment::Index(0)]].into(),
        ..AzaJsonParser::default()
    };
    let (sender, receiver) = mpsc::unbounded_channel();
    sender.send(Ok("{}")).expect("open channel");
    let mut source = Input(receiver);
    {
        let mut stream = parser.parse_stream_async(&mut source).with_previews();
        let mut context = Context::from_waker(core::task::Waker::noop());
        let Poll::Ready(Some(AzaJsonPreviewEvent::Item(Err(failed)))) =
            Pin::new(&mut stream).poll_next(&mut context)
        else {
            panic!("invalid options must precede input or previews");
        };
        assert!(matches!(
            failed.failure,
            AzaJsonStreamFailure::Parse(AzaJsonParseFailure::InvalidOptions { .. })
        ));
        assert!(matches!(
            Pin::new(&mut stream).poll_next(&mut context),
            Poll::Ready(None)
        ));
    }
    assert_eq!(
        source.0.try_recv(),
        Ok(Ok("{}")),
        "the native channel remains unread"
    );
}
impl Future for Timer {
    type Output = ();
    fn poll(mut self: Pin<&mut Self>, cx: &mut Context<'_>) -> Poll<()> {
        self.sleep.as_mut().poll(cx)
    }
}
impl Drop for Timer {
    fn drop(&mut self) {
        self.active.set(self.active.get() - 1);
    }
}

fn run(test: impl Future<Output = ()>) {
    tokio::runtime::Builder::new_current_thread()
        .enable_time()
        .build()
        .expect("native timer runtime")
        .block_on(test);
}

#[cfg(feature = "select")]
#[test]
fn asynchronous_skip_previews_and_eof_keep_only_requested_content() {
    use partial_json_repair::{AzaJson, AzaJsonParser, AzaJsonPathSegment};
    run(async {
        let parser = AzaJsonParser {
            skip: vec![vec![AzaJsonPathSegment::Key("a".into())]].into(),
            ..AzaJsonParser::default()
        };
        let (sender, receiver) = mpsc::unbounded_channel();
        sender.send(Ok(r#"{"b":2,"a":"#)).expect("open channel");
        sender.send(Ok(r#"{"open":"text"#)).expect("open channel");
        drop(sender);
        let mut stream = parser.parse_stream_async(Input(receiver)).with_previews();
        let mut completed = Vec::new();
        while let Some(event) = poll_fn(|cx| Pin::new(&mut stream).poll_next(cx)).await {
            match event {
                AzaJsonPreviewEvent::Preview { outcome, .. } => {
                    let shown = outcome.expect("partial recovery");
                    let AzaJson::Object(object) = shown.value.root() else {
                        panic!("object prefix");
                    };
                    assert!(
                        object.get("a").is_none(),
                        "excluded content cannot appear temporarily"
                    );
                }
                AzaJsonPreviewEvent::Item(item) => {
                    let item = item.expect("EOF recovery");
                    completed.push((
                        canonical_of(&item.value),
                        item.completion.expect("completion").is_complete(),
                    ));
                }
                _ => {}
            }
        }
        assert_eq!(completed, vec![(r#"{"b":2}"#.into(), false)]);
    });
}

#[test]
fn closing_a_held_candidate_bypasses_idle_publication_pacing() {
    run(async {
        let (sender, receiver) = mpsc::unbounded_channel();
        let mut stream = NETWORK_PREVIEW
            .parse_stream_async(Input(receiver))
            .with_pacing(SOURCE_WAITS)
            .with_timer(tokio::time::sleep);
        sender.send(Ok("{\"body\":\"first")).expect("open source");
        assert!(
            poll_fn(|cx| Pin::new(&mut stream).poll_next(cx))
                .await
                .is_some()
        );
        sender.send(Ok("\"}")).expect("open source");
        poll_fn(|cx| {
            let Poll::Ready(Some(AzaJsonPreviewEvent::Preview {
                outcome: Ok(shown), ..
            })) = Pin::new(&mut stream).poll_next(cx)
            else {
                panic!("a closed candidate must be visible before waiting for lookahead");
            };
            assert!(shown.completion.is_complete());
            assert_eq!(canonical_of(&shown.value), "{\"body\":\"first\"}");
            Poll::Ready(())
        })
        .await;
    });
}

#[test]
fn idle_updates_coalesce_before_copying_and_drop_their_runtime_timer() {
    run(async {
        let (sender, receiver) = mpsc::unbounded_channel();
        let active = Rc::new(Cell::new(0));
        let mut stream = NETWORK_PREVIEW
            .parse_stream_async(Input(receiver))
            .with_pacing(SOURCE_WAITS)
            .with_timer(counted_timer(active.clone()));
        sender.send(Ok("{\"body\":\"first")).expect("open source");
        let first = poll_fn(|cx| Pin::new(&mut stream).poll_next(cx)).await;
        let Some(AzaJsonPreviewEvent::Preview {
            outcome: Ok(first), ..
        }) = first
        else {
            panic!("first useful content must not wait for a timer");
        };
        assert_eq!(active.get(), 0);
        for chunk in [" second", " third"] {
            sender.send(Ok(chunk)).expect("open source");
            poll_fn(|cx| {
                assert!(Pin::new(&mut stream).poll_next(cx).is_pending());
                Poll::Ready(())
            })
            .await;
            assert_eq!(active.get(), 1, "dirty idle state owns one wait");
        }
        assert_eq!(canonical_of(&first.value), "{\"body\":\"first\"}");
        drop(stream);
        assert_eq!(active.get(), 0, "consumer exit cancels the runtime wait");
        assert!(sender.is_closed(), "consumer exit releases its producer");
    });
}

#[test]
fn network_timer_publishes_without_another_source_chunk() {
    run(async {
        let (sender, receiver) = mpsc::unbounded_channel();
        let active = Rc::new(Cell::new(0));
        let mut stream = NETWORK_PREVIEW
            .parse_stream_async(Input(receiver))
            .with_timer(counted_timer(active.clone()));
        for (chunk, expected) in [
            (r#"{"body":"first"#, r#"{"body":"first"}"#),
            (" second", r#"{"body":"first second"}"#),
        ] {
            sender.send(Ok(chunk)).expect("open source");
            let Some(AzaJsonPreviewEvent::Preview {
                outcome: Ok(shown), ..
            }) = poll_fn(|cx| Pin::new(&mut stream).poll_next(cx)).await
            else {
                panic!("publish the pending reading while the channel stays open");
            };
            assert_eq!(canonical_of(&shown.value), expected);
            assert_eq!(active.get(), 0, "publication releases its timer");
        }
    });
}

#[test]
fn terminal_input_bypasses_a_pending_publication_deadline() {
    for tail in [Ok("\"} "), Err("disconnected")] {
        run(async {
            let (sender, receiver) = mpsc::unbounded_channel();
            let mut stream = NETWORK_PREVIEW
                .parse_stream_async(Input(receiver))
                .with_pacing(SOURCE_WAITS)
                .with_timer(tokio::time::sleep);
            sender.send(Ok("{\"body\":\"first")).expect("open source");
            assert!(matches!(
                poll_fn(|cx| Pin::new(&mut stream).poll_next(cx)).await,
                Some(AzaJsonPreviewEvent::Preview { .. })
            ));
            sender.send(Ok(" second")).expect("open source");
            poll_fn(|cx| {
                assert!(Pin::new(&mut stream).poll_next(cx).is_pending());
                Poll::Ready(())
            })
            .await;
            sender.send(Ok(" third")).expect("open source");
            sender.send(tail).expect("open source");
            // A direct poll must return the real terminal item, without waiting for any clock.
            let item = poll_fn(|cx| {
                let Poll::Ready(Some(AzaJsonPreviewEvent::Item(item))) =
                    Pin::new(&mut stream).poll_next(cx)
                else {
                    panic!("completion and source failure must bypass publication pacing");
                };
                Poll::Ready(item)
            })
            .await;
            match tail {
                Ok(_) => assert_eq!(
                    canonical_of(&item.expect("completed value").value),
                    "{\"body\":\"first second third\"}"
                ),
                Err(_) => {
                    let failed = item.expect_err("a source failure is never completion");
                    let partial_json_repair::AzaJsonStreamFailure::SourceFailed {
                        cause,
                        recovered,
                    } = failed.failure
                    else {
                        panic!("preserve the original transport failure");
                    };
                    assert_eq!(cause, "disconnected");
                    let recovered = recovered.expect("pending content remains available");
                    assert!(!recovered.completion.is_complete());
                    assert_eq!(
                        canonical_of(&recovered.value),
                        "{\"body\":\"first second third\"}"
                    );
                }
            }
        });
    }
}

#[test]
fn consumer_suspension_does_not_buy_a_preview_and_early_timers_do_not_publish() {
    run(async {
        let (sender, receiver) = mpsc::unbounded_channel();
        let pacing = partial_json_repair::AzaJsonStreamPacing::default();
        let mut stream = NETWORK_PREVIEW
            .parse_stream_async(Input(receiver))
            .with_pacing(pacing)
            // A real timer that answers early must not override the requested publication interval.
            .with_timer(|_| tokio::time::sleep(core::time::Duration::ZERO));
        sender.send(Ok("{\"body\":\"first")).expect("open source");
        assert!(
            poll_fn(|cx| Pin::new(&mut stream).poll_next(cx))
                .await
                .is_some()
        );
        // Model a consumer handling its reading; this delay is the input under test, not readiness.
        tokio::time::sleep(pacing.publication * 2).await;
        sender.send(Ok(" second")).expect("open source");
        let resumed = std::time::Instant::now();
        poll_fn(|cx| {
            assert!(
                Pin::new(&mut stream).poll_next(cx).is_pending(),
                "consumer suspension must not accelerate the next publication"
            );
            Poll::Ready(())
        })
        .await;
        let next = poll_fn(|cx| Pin::new(&mut stream).poll_next(cx)).await;
        assert!(
            resumed.elapsed() >= pacing.publication,
            "an early host timer must be rearmed rather than shorten the interval"
        );
        let Some(AzaJsonPreviewEvent::Preview {
            outcome: Ok(next), ..
        }) = next
        else {
            panic!("publish the pending reading");
        };
        assert_eq!(canonical_of(&next.value), "{\"body\":\"first second\"}");
        sender.send(Ok("\"} ")).expect("open source");
        drop(sender);
        let mut stream = stream.with_summary();
        let mut roots = 0;
        let mut summaries = 0;
        while let Some(event) = poll_fn(|cx| Pin::new(&mut stream).poll_next(cx)).await {
            match event {
                AzaJsonPreviewEvent::Item(Ok(_)) => roots += 1,
                AzaJsonPreviewEvent::Summary(summary) => {
                    assert!(summary.complete);
                    assert_eq!(summary.roots, 1);
                    summaries += 1;
                }
                other => panic!("unexpected terminal event: {other:?}"),
            }
        }
        assert_eq!((roots, summaries), (1, 1));
    });
}
