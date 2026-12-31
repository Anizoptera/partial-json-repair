//! `threads:<case>`: how long `parse_many` and `parse_many_on_threads` take for one text, by number of
//! threads. Elapsed time is all that can judge the second: a count of instructions adds up the threads.

use crate::OPTIONS;
use partial_json_repair::{AzaJsonDocument, AzaJsonFailed, AzaJsonParseFailure, AzaJsonSuccess};
use std::{hint::black_box, num::NonZeroUsize, time::Instant};

/// Enough that one of them meets no other work of the machine.
const ROUNDS: usize = 15;

type Item<'a> = Result<
    AzaJsonSuccess<'a, AzaJsonDocument<'a>>,
    Box<AzaJsonFailed<'a, AzaJsonParseFailure<'a>>>,
>;

/// What a caller gets of an item but the number of the value in a refusal, which counts within a run.
fn told(item: Item<'_>) -> String {
    match item {
        Ok(read) => format!("{:?}", read.value.root()),
        Err(_) => "refused".into(),
    }
}

fn least(mut read: impl FnMut() -> usize) -> f64 {
    let time = |_| {
        let start = Instant::now();
        black_box(read());
        start.elapsed().as_secs_f64()
    };
    (0..ROUNDS).map(time).fold(f64::MAX, f64::min)
}

pub(crate) fn run(text: &[u8]) {
    let most = std::thread::available_parallelism().unwrap_or(NonZeroUsize::MIN);
    let one: Vec<_> = OPTIONS.parse_many(text).map(told).collect();
    let all = OPTIONS.parse_many_on_threads(text, most, |run| run.map(told).collect::<Vec<_>>());
    assert!(
        all.iter().flatten().eq(&one),
        "the threads read other values"
    );
    let speed = |seconds: f64| text.len() as f64 / f64::from(1 << 30) / seconds;
    let alone = least(|| OPTIONS.parse_many(text).filter(Result::is_ok).count());
    println!("{} values, one reader: {:.2} GB/s", one.len(), speed(alone));
    let doubled = core::iter::successors(Some(1), |threads| Some(threads * 2));
    let counts = doubled.take_while(|&threads| threads < most.get());
    for threads in counts.chain([most.get()]) {
        let threads = NonZeroUsize::new(threads).expect("one or more");
        let time = least(|| {
            let read = |run: &mut partial_json_repair::AzaJsonValueRun<'_, '_>| {
                run.filter(Result::is_ok).count()
            };
            OPTIONS
                .parse_many_on_threads(text, threads, read)
                .iter()
                .sum()
        });
        println!(
            "{threads:3} threads: {:.2} GB/s, {:.1} times",
            speed(time),
            alone / time
        );
    }
}
