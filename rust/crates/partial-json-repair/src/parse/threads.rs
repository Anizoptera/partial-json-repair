//! `parse` and `parse_many` over several threads. How one value is shared out stands in
//! `yy/on_threads.rs`. For many values the text is cut where one starts a line, each thread reads those
//! from one cut on, and what they read is put together in the order of the text.
//!
//! Where a line starts a value is certain for JSON: within a value the byte before it is a comma, a
//! colon or an opening bracket, and a string holds no line break. Damaged text can mislead, so a cut
//! counts only once the reader before it arrives there between two values, with nothing left open
//! ([`EveryValue::rests_at`]). It reads on over a cut it does not arrive at, and what another thread
//! read from there is dropped. So the values are those one reader finds.

use super::AzaJsonInput;
use super::operation::AzaJsonManyOperation;
use super::verbs::clean_bytes;
use super::whole::{CallText, EveryValue, WholeText};
use crate::AzaJsonDocument;
use crate::options::AzaJsonParser;
use crate::outcome::{AzaJsonOutcome, AzaJsonParseFailure};
use alloc::vec::Vec;
use core::num::NonZeroUsize;
use core::sync::atomic::{AtomicUsize, Ordering};
use core::task::Poll;
use std::sync::{Mutex, PoisonError};

/// The least text worth a run of its own: starting a thread takes about as long as reading a tenth of it.
const RUN: usize = 256 << 10;

/// Runs for each thread, so that one with slow lines, or on a slow core, does not hold up the rest.
const RUNS_PER_THREAD: usize = 4;

/// How far a cut is looked for. Lines beyond it are values so large that few of them make the text.
const LONGEST_LINE: usize = RUN;

/// The values of a stretch of the input that one thread reads, in order: what
/// [`AzaJsonParser::parse_many_on_threads`] hands to its caller's function.
pub struct AzaJsonValueRun<'a, 'p> {
    many: AzaJsonManyOperation<'a, 'p>,
    /// `None` where this run is the whole input.
    share: Option<Share<'p>>,
}

/// Which part of the text a run reads.
struct Share<'p> {
    cuts: &'p [usize],
    /// The runs before this one are known to count, or to be dropped.
    proven: &'p AtomicUsize,
    own: usize,
    /// The cut read up to next.
    next: usize,
    /// Where the values of this run end.
    end: Option<End>,
}

#[derive(Clone, Copy)]
enum End {
    /// The run of this number goes on from here; one past the last where the input is read.
    At(usize),
    /// Another run read on over where this one started.
    Dropped,
}

type Item<'a> = AzaJsonOutcome<'a, AzaJsonDocument<'a>, AzaJsonParseFailure<'a>>;

impl<'a> Iterator for AzaJsonValueRun<'a, '_> {
    type Item = Item<'a>;

    #[inline]
    fn next(&mut self) -> Option<Item<'a>> {
        let Some(share) = &mut self.share else {
            return self.many.next();
        };
        let values = self.many.values()?;
        if let Some(item) = values.already_read() {
            return Some(item);
        }
        share.read_on(values)
    }
}

impl Share<'_> {
    #[inline(never)]
    fn read_on<'a>(&mut self, values: &mut EveryValue<'a, '_>) -> Option<Item<'a>> {
        while self.end.is_none() {
            // A value that ended behind a cut was read over it.
            while let Some(&cut) = self.cuts.get(self.next)
                && values.is_past(cut)
            {
                self.next += 1;
            }
            let cut = self.cuts.get(self.next);
            if cut.is_some_and(|&cut| values.rests_at(cut)) {
                self.end = Some(End::At(self.next));
                break;
            }
            if self.proven.load(Ordering::Relaxed) > self.own {
                self.end = Some(End::Dropped);
                break;
            }
            match values.step_to(cut.copied()) {
                Poll::Ready(None) => self.end = Some(End::At(self.cuts.len())),
                Poll::Ready(mut item) => {
                    if self.own > 0
                        && let Some(Err(failed)) = &mut item
                        && let AzaJsonParseFailure::PolicyRefused { issue, .. } =
                            &mut failed.failure
                    {
                        // The reader was told that one value stands before its first.
                        issue.value_index -= 1;
                    }
                    return item;
                }
                // It stands at the cut, within a value unless it rests there.
                Poll::Pending if cut.is_some_and(|&cut| !values.rests_at(cut)) => self.next += 1,
                Poll::Pending => {}
            }
        }
        None
    }
}

/// What the runs came to, by number.
struct Results<R> {
    runs: Vec<Option<(usize, R)>>,
}

impl<R> Results<R> {
    /// Takes in what run `own` came to and tells up to which run it is now known what counts.
    fn take(&mut self, own: usize, end: usize, result: R, mut proven: usize) -> usize {
        self.runs[own] = Some((end, result));
        while let Some(Some((end, _))) = self.runs.get(proven) {
            proven = *end;
        }
        proven
    }

    /// The results of the runs that count, in order.
    fn in_order(mut self) -> Vec<R> {
        let mut at = 0;
        let mut results = Vec::new();
        while let Some((end, result)) = self.runs.get_mut(at).and_then(Option::take) {
            results.push(result);
            at = end;
        }
        results
    }
}

/// How many looks for a first cut may find none. The text is one long value then, and to look on all along
/// it costs a tenth of reading it.
const LOOKS: usize = 2;

/// Where a value starts a line, about every `run` bytes, the start of the text first.
fn cuts(text: &[u8], run: usize) -> Vec<usize> {
    let mut cuts = alloc::vec![0];
    let (mut from, mut looks) = (run, LOOKS);
    while from < text.len() && (looks > 0 || cuts.len() > 1) {
        let to = text.len().min(from + LONGEST_LINE);
        let Some(cut) = line_of_a_value(text, from, to) else {
            from += run;
            looks = looks.saturating_sub(1);
            continue;
        };
        cuts.push(cut);
        from = cut + run;
    }
    cuts
}

/// The first line that starts a value of its own in `from..to`.
fn line_of_a_value(text: &[u8], mut from: usize, to: usize) -> Option<usize> {
    loop {
        let line = from + partial_json_repair_kernels::find(&text[from..to], b"\n");
        if line >= to {
            return None;
        }
        let before = text[..line].trim_ascii_end().last();
        let within = matches!(before, None | Some(b',' | b':' | b'[' | b'{'));
        from = line + 1;
        if !within && matches!(text.get(from), Some(b'{' | b'[')) {
            return Some(from);
        }
    }
}

impl AzaJsonParser {
    /// Reads every value of a long input on up to `threads` threads, the calling one among them. `read`
    /// is handed the values of one stretch of the input after another, on the thread that reads them, and
    /// its results come back in the order of the input. Together the runs hold the items
    /// [`Self::parse_many`] yields, in the same order.
    ///
    /// The input is shared out where an object or list starts a line, as in JSON Lines. Input without such
    /// lines, or of less than half a megabyte, is one run on the calling thread. So is input that has to be
    /// decoded first (UTF-16, malformed UTF-8), and any input under `diagnostics` or a `max_errors`, since
    /// both count over all values.
    ///
    /// A refusal tells its place in the whole input, but its `value_index` counts from the start of its
    /// run: how many values stand before that is known only once all threads are through.
    ///
    /// `read` may be called for a stretch whose result is then thrown away: where damage hides that a line
    /// lies within a value, a thread starts there for nothing. Let it return what it finds, and change
    /// nothing else. It need not take every value of its run.
    ///
    /// To take single fields, look them up in each value ([`AzaJsonDocument::get`]):
    ///
    /// ```
    /// # use partial_json_repair::AzaJsonParser;
    /// # use std::num::NonZeroUsize;
    /// let log = "{\"ms\":3,\"ok\":true}\n{\"ms\":4,\"ok\":true}\n".repeat(20_000);
    /// let threads = std::thread::available_parallelism().unwrap_or(NonZeroUsize::MIN);
    /// let sums = AzaJsonParser::default().parse_many_on_threads(&*log, threads, |values| {
    ///     let read = values.filter_map(Result::ok);
    ///     read.filter_map(|item| item.value.get("ms")?.number()).sum::<f64>()
    /// });
    /// assert_eq!(sums.iter().sum::<f64>(), 140_000.0);
    /// ```
    ///
    /// # Panics
    /// Where `read` does.
    pub fn parse_many_on_threads<'a, R: Send>(
        &self,
        input: impl Into<AzaJsonInput<'a>>,
        threads: NonZeroUsize,
        read: impl Fn(&mut AzaJsonValueRun<'a, '_>) -> R + Sync,
    ) -> Vec<R> {
        let input = input.into();
        let alone = |many| alloc::vec![read(&mut AzaJsonValueRun { many, share: None })];
        if self.invalid().is_some() {
            return alone(self.parse_many(input));
        }
        let text = CallText::checked_by(input, self, |bytes| {
            partial_json_repair_kernels::utf8_text_on_threads(bytes, threads)
        });
        if let CallText::Given(whole) = text
            && threads.get() > 1
            && !self.counts_malformed()
        {
            let bytes = whole.text.bytes;
            let share = bytes.len() / threads.get().saturating_mul(RUNS_PER_THREAD);
            let cuts = cuts(bytes, share.max(RUN));
            if cuts.len() > 1 {
                return self.read_runs(whole, &cuts, threads, &read);
            }
        }
        alone(AzaJsonManyOperation::over(self, text))
    }

    /// [`Self::parse`] on up to `threads` threads, the calling one among them. The answer is the same.
    ///
    /// The text is cut into pieces at commas, wherever they stand, so its shape does not matter: one long
    /// list, one long object or many of both inside each other. It takes the memory of [`Self::parse`] and
    /// about 1 MB for each thread while they read.
    ///
    /// Much of the time of a program that reads one large text goes to the memory the system hands out, which
    /// more threads do not get faster: beyond about eight they gain little, and can lose some of it.
    ///
    /// The calling thread alone reads input of less than half a megabyte, UTF-16, and any input where
    /// `repair_broken` is off. It also reads damaged input, once the threads have found the damage: where
    /// that stands near the end, their time comes on top of that of [`Self::parse`]. For a log use
    /// [`Self::parse_many_on_threads`].
    ///
    /// ```
    /// # use partial_json_repair::AzaJsonParser;
    /// # use std::num::NonZeroUsize;
    /// let points = format!("[{}[0,0]]", "[3.5,4],".repeat(200_000));
    /// let threads = std::thread::available_parallelism().unwrap_or(NonZeroUsize::MIN);
    /// let read = AzaJsonParser::default().parse_on_threads(&*points, threads);
    /// assert_eq!(read, AzaJsonParser::default().parse(&*points));
    /// ```
    ///
    /// # Errors
    /// As [`Self::parse`].
    pub fn parse_on_threads<'a>(
        &self,
        input: impl Into<AzaJsonInput<'a>>,
        threads: NonZeroUsize,
    ) -> AzaJsonOutcome<'a, AzaJsonDocument<'a>, AzaJsonParseFailure<'a>> {
        let input = input.into();
        if let Some((text, utf8)) = clean_bytes(input)
            && !matches!(input, AzaJsonInput::Utf16(_))
            && text.len() >= 2 * RUN
            // Raw control characters are looked up by their place, which the pieces do not keep.
            && self.repair_broken
            && self.may_read_clean(text)
            && let Some(doc) = {
                let (depth, utf8) = (self.max_depth.get(), utf8.is_some());
                match self.converting() {
                    Some(converting) => (converting.on_threads)(text, depth, utf8, threads),
                    None => crate::yy::on_threads::parse_on_threads::<false>(
                        text, depth, utf8, threads,
                    ),
                }
            }
            && let Some(read) = self.delivered(text, crate::yy::DocHandle::new(doc))
        {
            return Ok(read);
        }
        self.parse(input)
    }

    fn read_runs<'a, R: Send>(
        &self,
        whole: WholeText<'a>,
        cuts: &[usize],
        threads: NonZeroUsize,
        read: &(impl Fn(&mut AzaJsonValueRun<'a, '_>) -> R + Sync),
    ) -> Vec<R> {
        let (taken, proven) = (AtomicUsize::new(0), AtomicUsize::new(0));
        let runs = cuts.iter().map(|_| None).collect();
        let results = Mutex::new(Results { runs });
        let work = || {
            loop {
                let own = taken.fetch_add(1, Ordering::Relaxed);
                let Some(&cut) = cuts.get(own) else { return };
                if proven.load(Ordering::Relaxed) > own {
                    continue;
                }
                let mut run = AzaJsonValueRun {
                    many: AzaJsonManyOperation::starting_at(self, whole, cut),
                    share: Some(Share {
                        cuts,
                        proven: &proven,
                        own,
                        next: own + 1,
                        end: None,
                    }),
                };
                let result = read(&mut run);
                // Where its values end tells whether the next run counts, however few the caller took.
                run.by_ref().for_each(drop);
                let Some(Share {
                    end: Some(End::At(end)),
                    ..
                }) = run.share
                else {
                    continue;
                };
                let mut results = results.lock().unwrap_or_else(PoisonError::into_inner);
                let now = results.take(own, end, result, proven.load(Ordering::Relaxed));
                proven.store(now, Ordering::Relaxed);
            }
        };
        std::thread::scope(|scope| {
            for _ in 1..threads.get().min(cuts.len()) {
                scope.spawn(work);
            }
            work();
        });
        let results = results.into_inner().unwrap_or_else(PoisonError::into_inner);
        results.in_order()
    }
}

#[cfg(test)]
#[path = "threads/tests.rs"]
pub(super) mod tests;
