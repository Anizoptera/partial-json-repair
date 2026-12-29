//! Observe native preview delivery without routing it through the binding.

use core::{
    num::NonZeroU32,
    pin::Pin,
    sync::atomic::{AtomicBool, Ordering},
    task::{Context, Poll, Waker},
    time::Duration,
};
use futures_core::Stream;
use partial_json_repair::{
    AzaJsonOwnedStreamItem, AzaJsonParser, AzaJsonPreviewEvent as Event, AzaJsonStreamPacing,
    STREAMING_PREVIEW, boundary::AzaJsonStreamOperation, canonical_of,
};
use std::io::{self, BufRead};
use std::sync::Arc;
use std::task::Wake;

struct Ready<I>(I);
impl<I: Iterator + Unpin> Stream for Ready<I> {
    type Item = I::Item;
    fn poll_next(mut self: Pin<&mut Self>, _: &mut Context<'_>) -> Poll<Option<Self::Item>> {
        Poll::Ready(self.0.next())
    }
}

struct Turn(AtomicBool);
impl Wake for Turn {
    fn wake(self: Arc<Self>) {
        self.0.store(true, Ordering::Relaxed);
    }
}

fn report(event: Event<AzaJsonOwnedStreamItem<()>>) {
    match event {
        Event::Preview {
            value_index: 0,
            outcome: Ok(reading),
        } => println!("preview {}", canonical_of(&reading.value)),
        Event::Item(Ok(item)) if item.completion.as_ref().is_some_and(|c| c.is_complete()) => {
            println!("final {}", canonical_of(&item.value));
        }
        other => println!("unexpected {other:?}"),
    }
}

fn work<'a>(source: impl Iterator<Item = Result<&'a str, ()>> + Unpin, budget: NonZeroU32) {
    let turn = Arc::new(Turn(AtomicBool::new(false)));
    let waker = Waker::from(turn.clone());
    let mut context = Context::from_waker(&waker);
    let mut stream = STREAMING_PREVIEW
        .parse_stream_async(Ready(source))
        .with_pacing(AzaJsonStreamPacing {
            publication: Duration::from_secs(60),
            work_microseconds: budget,
        });
    let mut yields = 0;
    loop {
        turn.0.store(false, Ordering::Relaxed);
        match Pin::new(&mut stream).poll_next(&mut context) {
            Poll::Ready(Some(event)) => report(event),
            Poll::Ready(None) => break,
            Poll::Pending if turn.0.load(Ordering::Relaxed) => yields += 1,
            Poll::Pending => panic!("ready source stalled without waking executor"),
        }
    }
    println!("turns {yields}");
}

fn cancel(parser: AzaJsonParser, prefix: &str) -> Result<(), &'static str> {
    let mut op = AzaJsonStreamOperation::new_viewed(parser);
    op.feed(prefix.to_owned())
        .map_err(|_| "first feed rejected")?;
    if op.next().is_some() {
        return Err("incomplete prefix delivered as root");
    }
    let view = op
        .view()
        .map_err(|_| "view refused")?
        .ok_or("missing view")?;
    println!("view {}", canonical_of(&view.value));
    let stopped = op.stop();
    if !op.is_closed() || op.next().is_some() {
        return Err("stop left work pending");
    }
    if let Some(value) = stopped.recovered {
        println!("aborted {}", canonical_of(&value));
    }
    Ok(())
}

fn main() -> Result<(), Box<dyn core::error::Error>> {
    // Keep the drop observation separate. Only a pushed operation can
    // return recovery when stopped at the same ASCII prefix.
    let mut lines = io::stdin().lock().lines();
    let text = lines.next().ok_or("missing source")??;
    for request in lines {
        let request = request?;
        let stop = request == "stop";
        let parser = AzaJsonParser {
            cut_suffix: "…".into(),
            ..Default::default()
        };
        let mut pulls = 0;
        let source = [text.as_str(), " "]
            .into_iter()
            .inspect(|_| pulls += 1)
            .map(Ok::<_, ()>);
        if request == "off" {
            for item in parser.parse_stream(source) {
                report(Event::Item(item));
            }
        } else if request == "short" || request == "long" {
            work(
                source,
                if request == "short" {
                    NonZeroU32::MIN
                } else {
                    NonZeroU32::MAX
                },
            );
        } else {
            let publication = if stop {
                Duration::ZERO
            } else {
                Duration::from_millis(request.parse()?)
            };
            let stream = STREAMING_PREVIEW
                .parse_stream(source)
                .with_pacing(AzaJsonStreamPacing {
                    publication,
                    ..Default::default()
                });
            for event in stream {
                if stop {
                    if let Event::Preview {
                        outcome: Ok(reading),
                        ..
                    } = &event
                    {
                        let preview = canonical_of(&reading.value);
                        let prefix = preview.strip_suffix("…\"}").ok_or("expected cut string")?;
                        if !text.starts_with(prefix) {
                            return Err("preview lost source".into());
                        }
                        report(event);
                        cancel(parser, prefix)?;
                    } else {
                        report(event);
                    }
                    break;
                }
                report(event);
            }
        }
        println!("pulls {pulls}");
    }
    Ok(())
}
