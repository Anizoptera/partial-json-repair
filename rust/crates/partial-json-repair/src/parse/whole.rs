//! Whole-input calls on the foundation: about the first value (`parse`, `repair`,
//! `find_json_span`) or about every value (`parse_many`), read to the end at once or in steps.
//!
//! `yy::roots` finds and reads the values, and holds the whole state between two steps. Here stand
//! what a caller gets for a value, a refusal or an input without one, and what is left to look for
//! after the value they asked about.

use super::{AzaJsonCancelled, AzaJsonInput, StreamInput};
use crate::yy::recover::{Growing, Grown, Growth, Took};
#[cfg(feature = "select")]
use crate::yy::recover::{Handed, Left, Picked, Picking, UndamagedFound, UndamagedParts};
#[cfg(feature = "select")]
use crate::yy::roots::RootPlace;
use crate::yy::roots::opens_at;
use crate::{
    AzaJsonDocument, AzaJsonFailed, AzaJsonParser,
    outcome::{
        AzaJsonCompletion, AzaJsonOutcome, AzaJsonParseFailure, AzaJsonRecovery, AzaJsonSuccess,
    },
    report::AzaJsonSpan,
    value::AzaJsonString,
    yy::{
        Unfinished,
        recover::{KeptSource, Log, Recovered, Text},
        roots::{Later, Roots, Step},
    },
};
#[cfg(feature = "select")]
use alloc::sync::Arc;
use alloc::{boxed::Box, vec::Vec};
use core::{ops::Range, task::Poll};

type Outcome<'a, T, F = AzaJsonParseFailure<'a>> = AzaJsonOutcome<'a, T, F>;
type Failed<'a> = Box<AzaJsonFailed<'a, AzaJsonParseFailure<'a>>>;
/// How reading the first value ended.
type FirstRead<'a> = Result<ReadRoot, Failed<'a>>;

/// A value the caller takes. A refusal never becomes a successful one.
pub(super) struct ReadRoot {
    doc: crate::yy::Doc,
    extent: Range<usize>,
    /// What stands before the first damage, unless a setting changed the document since.
    kept: Option<Box<KeptSource>>,
    completion: AzaJsonCompletion,
    pub(crate) log: Log,
    more: bool,
    /// Where the values after it stand, when a report asked.
    later: Later,
    /// The part of the input the document's offsets count from.
    source: Range<usize>,
}

/// A whole input as text, and the input itself: UTF-16 is read as the text it was converted to, and
/// every position a caller gets back counts its own units.
#[derive(Clone, Copy)]
pub(super) struct WholeText<'a> {
    pub(super) text: Text<'a>,
    pub(super) input: AzaJsonInput<'a>,
    /// The text is what a stream holds, and positions name the chunk they stand in.
    pub(super) stream: Option<&'a StreamInput<'a>>,
    /// See [`super::Source::reached`].
    pub(super) reached: Option<Reached>,
}

/// A place in the input and its line and column.
type Reached = (usize, super::source::LineColumn);

impl<'a> WholeText<'a> {
    /// `Err` for bytes, which have to be decoded first.
    pub(super) fn of(input: AzaJsonInput<'a>) -> Result<Self, &'a [u8]> {
        let text = match input {
            AzaJsonInput::Text(text) => Text::from(text),
            AzaJsonInput::Utf16(units) => Text {
                bytes: units.bytes(),
                utf8: units.text().is_some(),
                malformed: &[],
            },
            AzaJsonInput::Bytes(bytes) => return Err(bytes),
        };
        Ok(Self {
            text,
            input,
            stream: None,
            reached: None,
        })
    }

    /// The input as positions, lines and excerpts of it are read, and where the text starts in it.
    pub(super) fn source(self) -> (super::Source<'a>, usize) {
        match self.stream {
            None => (
                super::Source {
                    reached: self.reached,
                    ..super::Source::new(self.input)
                },
                0,
            ),
            Some(held) => (
                super::Source {
                    input: held.input,
                    unit: held.unit,
                    chunks: held.chunks,
                    dropped: held.dropped,
                    start: held.start,
                    origin: held.origin,
                    reached: None,
                },
                held.start,
            ),
        }
    }

    /// The source text of a range that ends between characters.
    pub(super) fn slice(self, range: Range<usize>) -> AzaJsonString<'a> {
        let text = match self.input {
            AzaJsonInput::Text(text) => Some(text),
            AzaJsonInput::Utf16(units) => units.text(),
            AzaJsonInput::Bytes(_) => None,
        };
        if let Some(text) = text.and_then(|text| text.get(range.clone())) {
            return AzaJsonString::Text(text.into());
        }
        let bytes = &self.text.bytes[range];
        AzaJsonString::from_wtf8(bytes.into())
    }

    fn position(self, at: usize) -> crate::AzaJsonPosition {
        match (self.input, self.stream) {
            (_, Some(held)) => {
                let at = held.start.wrapping_add(at);
                held.position(at)
            }
            (AzaJsonInput::Utf16(_), None) => super::Source::new(self.input).position(at),
            _ => crate::AzaJsonPosition::new(at, crate::AzaJsonUnit::Byte, None),
        }
    }

    pub(super) fn span(self, extent: Range<usize>) -> AzaJsonSpan {
        AzaJsonSpan {
            start: self.position(extent.start),
            end: self.position(extent.end),
        }
    }
}

/// The text a call reads: the caller's, or the call's own where theirs has to be decoded.
pub(super) enum CallText<'a> {
    Given(WholeText<'a>),
    /// And the bytes it stands for.
    Decoded(Box<Decoded>, AzaJsonInput<'a>),
}

/// Bytes that are no UTF-8, decoded once.
pub(super) struct Decoded {
    spelling: Spelling,
    /// Where malformed ones stood, when the caller lists or counts them.
    malformed: alloc::vec::Vec<Range<usize>>,
}

enum Spelling {
    /// UTF-8 with each malformed byte overwritten by one other, so every offset stays the caller's.
    Malformed(alloc::string::String),
    /// Bytes a mark declares to be UTF-16 or UTF-32.
    Wide(super::AzaJsonUtf16),
}

/// The text a stream holds with each malformed byte in it overwritten by one other, so every offset
/// stays. It is kept until the last of those leaves and only takes in what arrives: decoded anew for
/// each read, one bad byte made live views cost the square of the text.
#[derive(Default)]
struct Mended {
    bytes: alloc::vec::Vec<u8>,
    /// Where malformed ones stood, when the caller lists or counts them.
    malformed: alloc::vec::Vec<Range<usize>>,
    /// Behind the last of them.
    to: usize,
}

impl Mended {
    /// Takes in `new`, and says whether a lone surrogate stands in it. In what a stream kept as
    /// received (`map`) one is malformed too; in what it converted only the byte that stands for a unit
    /// that is no character is.
    fn take(&mut self, new: &[u8], map: Option<&crate::units::Transcoder>, counts: bool) -> bool {
        let start = self.bytes.len();
        self.bytes.extend_from_slice(new);
        let (mut to, mut lone) = (start, false);
        for chunk in new.utf8_chunks() {
            let from = to + chunk.valid().len();
            to = from + chunk.invalid().len();
            if from == to {
                continue;
            }
            let stands = |map: &crate::units::Transcoder| {
                !map.raw(map.start() + from)
                    && new[from - start] != crate::units::Transcoder::INVALID
            };
            if map.is_some_and(stands) {
                lone = true;
                continue;
            }
            self.bytes[from..to].fill(partial_json_repair_kernels::MALFORMED_BYTE);
            self.to = to;
            if counts {
                self.malformed.push(from..to);
            }
        }
        lone
    }

    /// Lets go of the first `gone` bytes. `false`: nothing malformed is left.
    fn release(&mut self, gone: usize) -> bool {
        self.to = self.to.saturating_sub(gone);
        self.bytes.drain(..gone.min(self.bytes.len()));
        let past = self.malformed.partition_point(|bad| bad.end <= gone);
        self.malformed.drain(..past);
        for bad in &mut self.malformed {
            *bad = bad.start.saturating_sub(gone)..bad.end - gone;
        }
        self.to > 0
    }
}

impl Decoded {
    /// Bytes that hold malformed ones; `counts`: the caller lists or counts those.
    fn malformed(bytes: &[u8], counts: bool) -> Self {
        let mut malformed = alloc::vec::Vec::new();
        if counts {
            let mut to = 0;
            for chunk in bytes.utf8_chunks() {
                let from = to + chunk.valid().len();
                to = from + chunk.invalid().len();
                if from < to {
                    malformed.push(from..to);
                }
            }
        }
        let mut text = alloc::string::String::with_capacity(bytes.len());
        partial_json_repair_kernels::push_malformed(&mut text, bytes);
        Self {
            spelling: Spelling::Malformed(text),
            malformed,
        }
    }

    fn whole<'t>(&'t self, input: AzaJsonInput<'t>) -> WholeText<'t> {
        let (bytes, utf8, input) = match &self.spelling {
            Spelling::Malformed(text) => (text.as_bytes(), true, input),
            Spelling::Wide(units) => (units.bytes(), units.text().is_some(), units.into()),
        };
        WholeText {
            text: Text {
                bytes,
                utf8,
                malformed: &self.malformed,
            },
            input,
            stream: None,
            reached: None,
        }
    }
}

impl<'a> CallText<'a> {
    pub(super) fn of(input: AzaJsonInput<'a>, options: &AzaJsonParser) -> Self {
        Self::checked_by(input, options, partial_json_repair_kernels::utf8_text)
    }

    /// `utf8`: what tells whether bytes are text.
    pub(super) fn checked_by(
        input: AzaJsonInput<'a>,
        options: &AzaJsonParser,
        utf8: impl FnOnce(&'a [u8]) -> Option<&'a str>,
    ) -> Self {
        let bytes = match WholeText::of(input) {
            Ok(whole) => return Self::Given(whole),
            Err(bytes) => bytes,
        };
        let counts = options.counts_malformed();
        if let Some(encoding) = crate::outcome::AzaJsonEncoding::declared_by(bytes) {
            let (units, mut malformed) = super::AzaJsonUtf16::declared(bytes, encoding);
            if !counts {
                malformed.clear();
            }
            let decoded = Decoded {
                spelling: Spelling::Wide(units),
                malformed,
            };
            return Self::Decoded(Box::new(decoded), input);
        }
        if let Some(Ok(whole)) = utf8(bytes).map(|text| WholeText::of(AzaJsonInput::Text(text))) {
            return Self::Given(whole);
        }
        Self::Decoded(Box::new(Decoded::malformed(bytes, counts)), input)
    }

    fn whole(&self) -> WholeText<'_> {
        match self {
            Self::Given(whole) => *whole,
            Self::Decoded(decoded, input) => decoded.whole(*input),
        }
    }

    /// The text to read now.
    fn text(&self) -> Text<'_> {
        self.whole().text
    }

    /// The text a read may hold on to between two steps.
    fn kept(&self) -> Text<'a> {
        match self {
            Self::Given(whole) => whole.text,
            Self::Decoded(..) => Text::EMPTY,
        }
    }
}

fn paused<'a>() -> AzaJsonCancelled<'a> {
    AzaJsonCancelled::nothing(None)
}

/// The first value of an input: reading it, then looking for what else the caller is told about.
struct FirstValue<'t, 'p> {
    options: &'p AzaJsonParser,
    roots: Roots<'t, 'p>,
    root: Option<Recovered>,
    later: Later,
    more: bool,
    /// Nothing is left to look for after the root.
    settled: bool,
}

impl<'t, 'p> FirstValue<'t, 'p> {
    fn new(text: Text<'t>, options: &'p AzaJsonParser) -> Self {
        Self {
            options,
            roots: Roots::new(text, options),
            root: None,
            later: Later::default(),
            more: false,
            settled: false,
        }
    }

    fn over<'u>(self, text: Text<'u>) -> FirstValue<'u, 'p> {
        FirstValue {
            options: self.options,
            roots: self.roots.over(text, self.options),
            root: self.root,
            later: self.later,
            more: self.more,
            settled: self.settled,
        }
    }

    /// Reads on for `bytes` more; `Pending` when that did not get to the answer.
    fn read<'a>(&mut self, whole: WholeText<'a>, bytes: usize) -> Poll<FirstRead<'a>> {
        self.roots.allow(bytes);
        let options = self.options;
        if self.root.is_none() {
            let next = loop {
                match self.roots.next() {
                    Step::Dropped => {}
                    next => break next,
                }
            };
            match next {
                Step::Paused | Step::Waits => return Poll::Pending,
                Step::Root(root) => {
                    #[cfg(test)]
                    super::RECOVERED_READS.with(|count| count.set(count.get() + 1));
                    // Looking further is work a caller pays for only where something is left to look at.
                    let tail = whole.text.bytes[root.extent.end..].trim_ascii_start();
                    self.settled = tail.is_empty()
                        || tail == b"```"
                        || root.log.stopped
                        || !options.diagnostics.reporting() && !root.log.refusals.is_empty();
                    self.root = Some(root);
                    self.roots.spells = false;
                }
                Step::TooLong(at, resource) => {
                    return Poll::Ready(Err(options.too_long(whole, at, resource)));
                }
                Step::End | Step::Dropped => {
                    return Poll::Ready(Err(options.no_root(whole, &mut self.roots)));
                }
            }
        }
        // Only a call that reads to its end at once gains from reading on a batch at a time.
        let text = (bytes == usize::MAX).then_some(whole.text);
        if !self.look_past(text) {
            return Poll::Pending;
        }
        let later = core::mem::take(&mut self.later);
        Poll::Ready(match self.root.take() {
            Some(root) => options.accepted_root(whole, root, later, self.more),
            None => Err(options.no_root(whole, &mut self.roots)),
        })
    }

    /// Looks for the values after the root: a report lists them, any other caller learns whether
    /// there is one. `false`: not finished. `text`: undamaged lines of it may be read many at a time.
    fn look_past(&mut self, text: Option<Text<'_>>) -> bool {
        let reporting = self.options.diagnostics.reporting();
        if self.settled {
            return true;
        }
        let place = self.roots.place.clone();
        let mut lines = text
            .filter(|text| reporting && CleanLines::serve(self.options, *text))
            .map(|text| (text.bytes, CleanLines::starting(self.options)));
        let ended = loop {
            if self.settled {
                break true;
            }
            let line = lines.as_mut().and_then(|(text, lines)| {
                let line = lines.next(text, &mut self.roots, self.options, true)?;
                Some(line.2)
            });
            let extent = match line {
                Some(extent) => extent,
                None => match self.roots.next() {
                    Step::Paused => break false,
                    Step::Dropped => continue,
                    Step::Root(root) => root.extent,
                    Step::TooLong(..) | Step::End | Step::Waits => {
                        self.settled = true;
                        continue;
                    }
                },
            };
            self.more = true;
            if reporting && self.later.spans.len() < self.options.max_diagnostics {
                self.later.spans.push(extent);
            } else {
                self.later.unlisted = reporting;
                self.settled = true;
            }
        };
        self.roots.place = place;
        ended
    }

    /// Stops here: the value when it was read, else what there is of it.
    fn cancel<'a>(&mut self, whole: WholeText<'a>) -> AzaJsonCancelled<'a> {
        let root = self.root.take().or_else(|| self.roots.cancel());
        self.options.cancelled_root(whole, root, &self.later)
    }
}

/// What a verb makes of the value that was read, or of the failure to.
pub(super) struct Verb<'a, T, F = AzaJsonParseFailure<'a>> {
    /// The answer is the text of the value.
    spells: bool,
    given: fn(&AzaJsonParser, WholeText<'a>, FirstRead<'a>) -> Outcome<'a, T, F>,
    /// The same, holding on to nothing of a text that is the call's own.
    decoded: fn(&AzaJsonParser, WholeText<'_>, FirstRead<'_>) -> Outcome<'a, T, F>,
}

impl<'a, T, F> Verb<'a, T, F> {
    // A synchronous call keeps its source alive throughout. No pause can require
    // detaching the reader from decoded storage or moving it into a FirstCall.
    pub(super) fn answer(
        self,
        options: &AzaJsonParser,
        text: CallText<'a>,
        left: Option<Unfinished>,
    ) -> Outcome<'a, T, F> {
        fn first<'t>(
            options: &AzaJsonParser,
            whole: WholeText<'t>,
            spells: bool,
            left: Option<Unfinished>,
        ) -> FirstRead<'t> {
            let mut reader = FirstValue::new(whole.text, options);
            reader.roots.spells = spells;
            reader.roots.left = left;
            loop {
                if let Poll::Ready(root) = reader.read(whole, usize::MAX) {
                    return root;
                }
            }
        }
        match text {
            CallText::Given(whole) => {
                (self.given)(options, whole, first(options, whole, self.spells, left))
            }
            CallText::Decoded(text, input) => {
                let whole = text.whole(input);
                (self.decoded)(options, whole, first(options, whole, self.spells, None))
            }
        }
    }
}

/// `parse`, `repair` or `find_json_span` on the foundation, in steps.
pub(super) struct FirstCall<'a, 'p, T, F> {
    text: CallText<'a>,
    options: &'p AzaJsonParser,
    read: Option<FirstValue<'a, 'p>>,
    verb: Verb<'a, T, F>,
}

impl<'a, 'p, T, F> FirstCall<'a, 'p, T, F> {
    pub(super) fn new(
        options: &'p AzaJsonParser,
        input: AzaJsonInput<'a>,
        verb: Verb<'a, T, F>,
    ) -> Self {
        Self::on(CallText::of(input, options), options, verb)
    }

    pub(super) fn on(text: CallText<'a>, options: &'p AzaJsonParser, verb: Verb<'a, T, F>) -> Self {
        let mut read = match &text {
            CallText::Given(whole) => FirstValue::new(whole.text, options),
            CallText::Decoded(..) => FirstValue::new(text.text(), options).over(text.kept()),
        };
        read.roots.spells = verb.spells;
        Self {
            read: Some(read),
            text,
            options,
            verb,
        }
    }

    /// The answer tells where each match stands, whatever the options say.
    #[cfg(feature = "select")]
    pub(super) fn placing_matches(mut self) -> Self {
        if let Some(read) = &mut self.read {
            read.roots.places_matches = true;
        }
        self
    }

    /// The value and its place, when it is all of the input and undamaged: as `parse` first reads one.
    /// `None` leaves this call as it was, but for what the reader got to.
    #[cfg(feature = "select")]
    pub(super) fn clean(
        &mut self,
        placed: bool,
    ) -> Option<(AzaJsonSuccess<'a, AzaJsonDocument<'a>>, RootPlace)> {
        let (CallText::Given(whole), Some(read)) = (&self.text, &mut self.read) else {
            return None;
        };
        let options = self.options;
        // A report of a selection is about less than the whole value, and where values stand is told
        // from one that still holds what the caller skips.
        if !whole.text.is_plain()
            || options.diagnostics.reporting()
            || (placed || options.locations) && !options.skips_nothing()
        {
            return None;
        }
        let bytes = whole.text.bytes;
        let mut success = options.yy_whole(bytes, true, &mut read.roots.left)?;
        let extent = bytes.len() - bytes.trim_ascii_start().len()..bytes.trim_ascii_end().len();
        let span = || Box::new(whole.span(extent.clone()));
        success.span = options.locations.then(span);
        let place = RootPlace {
            source: 0..bytes.len(),
            extent,
            undamaged: !options.filters_text(),
            ..RootPlace::default()
        };
        Some((success, place))
    }

    pub(super) fn step(&mut self, bytes: usize) -> Poll<Outcome<'a, T, F>> {
        let (outcome, read) = match &self.text {
            // Read in place: the state is large, and moving it out and back is paid by every call.
            CallText::Given(whole) => {
                let Some(read) = &mut self.read else {
                    return Poll::Pending;
                };
                let answer = read.read(*whole, bytes);
                return answer.map(|root| (self.verb.given)(self.options, *whole, root));
            }
            CallText::Decoded(text, input) => {
                let Some(read) = self.read.take() else {
                    return Poll::Pending;
                };
                let whole = text.whole(*input);
                let mut read = read.over(whole.text);
                let answer = read.read(whole, bytes);
                let answer = answer.map(|root| (self.verb.decoded)(self.options, whole, root));
                (answer, read.over(Text::EMPTY))
            }
        };
        self.read = Some(read);
        outcome
    }

    /// The value is read, and what follows it is being looked for.
    #[cfg(test)]
    pub(super) fn has_value(&self) -> bool {
        self.read.as_ref().is_some_and(|read| read.root.is_some())
    }

    pub(super) fn cancel(&mut self) -> AzaJsonCancelled<'a> {
        let Some(mut read) = self.read.take() else {
            return paused();
        };
        let (cancelled, read) = match &self.text {
            CallText::Given(whole) => (read.cancel(*whole), read),
            CallText::Decoded(text, input) => {
                let whole = text.whole(*input);
                let mut read = read.over(whole.text);
                let cancelled = own_cancelled(read.cancel(whole));
                (cancelled, read.over(Text::EMPTY))
            }
        };
        self.read = Some(read);
        cancelled
    }

    /// Only caller storage can outlive the operation. Malformed bytes and
    /// declared encodings can put the decoded text inside the call instead.
    #[cfg(feature = "select")]
    pub(super) fn given(&self) -> Option<WholeText<'a>> {
        match self.text {
            CallText::Given(whole) => Some(whole),
            CallText::Decoded(..) => None,
        }
    }

    #[cfg(feature = "select")]
    pub(super) fn whole(&self) -> WholeText<'_> {
        self.text.whole()
    }

    #[cfg(feature = "select")]
    pub(super) fn place(&self) -> Option<(WholeText<'_>, &RootPlace)> {
        Some((self.text.whole(), &self.read.as_ref()?.roots.place))
    }
}

fn own_cancelled(cancelled: AzaJsonCancelled<'_>) -> AzaJsonCancelled<'static> {
    AzaJsonCancelled {
        recovered: cancelled.recovered.map(AzaJsonDocument::into_owned),
        completion: cancelled.completion,
        matches: None,
        diagnostics: crate::outcome::own_report(cancelled.diagnostics),
    }
}

/// Lines that each hold one undamaged value, read many at a time into one document. A document for
/// each would cost its two allocations; an item so keeps its batch alive (`into_owned` copies one
/// value out), and a caller who stops early had up to one batch read ahead.
#[derive(Default)]
struct CleanLines {
    /// The values not handed over yet.
    waiting: crate::yy::Batch,
    /// How many values to read one by one before trying a batch again: each batch that gets no line
    /// doubles it.
    wait: u32,
    backoff: u32,
    /// How many times a batch is halved: a line a setting acts on ends it, so all behind that line was
    /// read for nothing.
    shrunk: u32,
    /// A batch left most of the text it was given unread, so the ones behind it get no more than theirs.
    near: bool,
    /// How long a line has to be to meet the caller's `max_retained`, which only streams keep to. No batch
    /// is meant to hold more either.
    pressed: Option<usize>,
    /// How damaged lines were read, for others damaged the same way.
    damaged: crate::yy::precedent::Precedents,
}

/// How much of `text` a batch of about `budget` bytes gets, which it copies: whole lines, since a
/// value ends with its line. A value written over many lines is larger than any budget, so where the
/// text goes on in the middle of one the batch gets all of it. That is given up (`near`) once a batch
/// left most of it, or each would copy the whole rest.
fn batch_end(text: &[u8], budget: usize, near: bool) -> usize {
    /// How far a line that ends is looked for before it is taken for the text of one large value.
    const LINE: usize = 4 << 10;
    let Some(behind) = text.get(budget..) else {
        return text.len();
    };
    let look = if near {
        behind
    } else {
        &behind[..behind.len().min(LINE)]
    };
    let line = partial_json_repair_kernels::find(look, b"\n") + 1;
    let ends = line <= look.len()
        && (near
            || matches!(
                behind.get(line),
                None | Some(b'{' | b'[' | b'"' | b'-' | b'0'..=b'9' | b'\r' | b'\n')
            ));
    if ends { budget + line } else { text.len() }
}

/// Enough input that a batch's allocations vanish per line, and little enough to read ahead.
const LINES_BATCH: usize = 64 << 10;

impl CleanLines {
    /// Whether a clean line needs nothing but its value: no entry, no filter, no changed document.
    fn serve(options: &AzaJsonParser, text: Text<'_>) -> bool {
        Self::keep_lines(options) && text.is_plain()
    }

    /// Whether a value needs nothing but itself, unless a setting acts on one of its keys.
    fn stand_alone(options: &AzaJsonParser) -> bool {
        Self::keep_values(options) && !options.diagnostics.reporting()
    }

    /// To read lines in batches; the first may be one a root filter turns down, and all behind it like that.
    fn starting(options: &AzaJsonParser) -> Self {
        Self {
            shrunk: if options.filters_roots() { 8 } else { 0 },
            ..Self::default()
        }
    }

    /// Whether the settings leave a clean line as it is, or tell by the line itself that they do not
    /// ([`Self::suits`]).
    fn keep_lines(options: &AzaJsonParser) -> bool {
        // What is skipped is taken out of a batch, while a selection names places in the whole value.
        Self::keep_values(options) && (options.skips_nothing() || !options.names_values())
    }

    /// The same, but for what the caller skips.
    fn keep_values(options: &AzaJsonParser) -> bool {
        // The lines of a batch do not know where their values stand.
        !(options.locations && options.names_values()) && !super::yy_off_for_test()
    }

    /// Whether no setting acts on the values `from..to` of a batch, one line. A setting that is no part
    /// of [`Self::keep_values`] is asked for here, or a clean line ignores it.
    fn suits(options: &AzaJsonParser, batch: &crate::yy::Doc, (from, to): (usize, usize)) -> bool {
        (options.duplicate_keys == crate::AzaJsonDuplicateKeys::Keep
            || !batch.repeats_key_in(from, to))
            && (options.on_dangerous_key == crate::AzaJsonDangerousKeyPolicy::Keep
                || !batch.any_key_in(from, to, |key| options.is_dangerous_bytes(key)))
    }

    /// Leaves the lines from the first on that a setting acts on, which the reader of roots has to
    /// take, and marks those a root filter turns down ([`Self::DROPPED`]). Up to where the text is
    /// read. `lacking`: a caller who gets no value at all is told of the first object turned down, so
    /// that one goes to the reader of roots too.
    fn keep_suiting(
        &mut self,
        options: &AzaJsonParser,
        (batch, lines): (&crate::yy::Doc, &mut Vec<crate::yy::Line>),
        (text, used): (&[u8], usize),
        (mut lacking, cleaned): (bool, bool),
    ) -> usize {
        // One search of the whole batch spares most of them the look at every key.
        let dangerous = options.on_dangerous_key != crate::AzaJsonDangerousKeyPolicy::Keep
            && !(options.custom_dangerous_keys.is_empty()
                && !cleaned
                && crate::options::no_builtin_dangerous_key(&text[..used]));
        // A caller who takes no broken text is told of a raw control character, which the reader of
        // clean lines takes for text, and a report names each string that was cleaned. Rare, so the
        // batch is left as a whole.
        if !options.repair_broken && batch.holds_raw_control(&text[..used])
            || cleaned && options.diagnostics.reporting()
        {
            self.shrunk = 8;
            lines.clear();
            return 0;
        }
        let presses = |line: usize| self.pressed.is_some_and(|most| line >= most);
        let asks = dangerous
            || presses(used)
            || options.duplicate_keys != crate::AzaJsonDuplicateKeys::Keep
            || options.filters_roots();
        if !asks {
            return used;
        }
        for at in 0..lines.len() {
            let (from, start, end) = lines[at];
            let to = lines.get(at + 1).map_or(batch.values(), |line| line.0);
            let passes = batch.passes_root_filter_at(from, options);
            let told = !passes && lacking && batch.kind(from) == crate::yy::Kind::Object;
            if told || presses(end - start) || !Self::suits(options, batch, (from, to)) {
                self.shrunk = 8;
                lines.truncate(at);
                return lines.last().map_or(0, |line| line.2);
            }
            lacking &= !passes;
            if !passes {
                lines[at].0 = Self::DROPPED;
            }
        }
        self.shrunk = self.shrunk.saturating_sub(3);
        used
    }

    /// Stands for the root of a line that is not handed out. It stays among those waiting, whose
    /// number tells which value of the text each is.
    const DROPPED: usize = usize::MAX;

    /// Takes what the caller skips out of every line, as [`AzaJsonParser::skipped`] does for one value.
    /// Behind the root filter, which asks for keys the caller may skip.
    #[cfg(feature = "select")]
    fn drop_skipped(
        options: &AzaJsonParser,
        batch: &mut crate::yy::Doc,
        lines: &mut [crate::yy::Line],
    ) {
        let Some(leaves) = options.leaves() else {
            return;
        };
        let roots = lines.iter_mut().map(|line| &mut line.0);
        let mut roots = roots.filter(|root| **root != Self::DROPPED);
        leaves.drop_in(batch, &mut roots, None);
    }

    /// The next value of a batch and its extent; `None` where the next line has to be read alone.
    fn next(
        &mut self,
        text: &[u8],
        roots: &mut Roots<'_, '_>,
        options: &AzaJsonParser,
        answered: bool,
    ) -> Option<(crate::yy::DocHandle, usize, Range<usize>)> {
        // More than once only where a root filter turned down all of a batch.
        loop {
            if let Some(line) = self.waiting() {
                return Some(line);
            }
            self.fill(text, roots, options, answered)?;
        }
    }

    /// Reads the next batch; `None` where the next line has to be read alone.
    fn fill(
        &mut self,
        text: &[u8],
        roots: &mut Roots<'_, '_>,
        options: &AzaJsonParser,
        answered: bool,
    ) -> Option<()> {
        {
            if self.wait > 0 {
                self.wait -= 1;
                return None;
            }
            let (mut from, to) = roots.lines()?;
            // The comma behind the last value, as recovery steps over it (`Roots::find`).
            let parted = roots.apart && !roots.line_break && text[from] == b',';
            from += usize::from(parted);
            let budget = (LINES_BATCH >> self.shrunk).min(self.pressed.unwrap_or(usize::MAX));
            let to = from + batch_end(&text[from..to], budget, self.near);
            use crate::yy::Behind;
            let behind = match text.get(to) {
                Some(b'{' | b'[' | b'"' | b'0'..=b'9') if text[to - 1] == b'\n' => Behind::Value,
                None if !roots.open => Behind::Nothing,
                None => Behind::Arrives,
                _ if text[to..].trim_ascii_start().starts_with(b",") => Behind::Comma,
                _ => Behind::Unknown,
            };
            let lacking = !answered && roots.lacking.is_none();
            let first = parted || roots.starts_a_line();
            // Where the bound is near, recovery charges each value from the first one on.
            let left = (from == 0 && to == text.len() && roots.read == 0)
                .then_some(&mut roots.left)
                .filter(|_| self.pressed.is_none_or(|most| to < most));
            let (read, used) = self.read(
                options,
                &text[from..to],
                crate::yy::Lines {
                    first,
                    behind,
                    apart: roots.apart,
                    bare: (!options.filters_roots()).then_some(options.max_scalar.get()),
                    max_depth: options.max_depth.get(),
                    budget,
                },
                left,
                (from, lacking),
                Some(text),
            );
            self.near |= to - from > 2 * used.max(budget);
            if !read {
                self.backoff = (self.backoff * 2 + 1).min(63);
                self.wait = self.backoff;
                return None;
            }
            self.backoff = 0;
            roots.go_on(from + used, roots.read + self.waiting.len());
        }
        Some(())
    }

    /// Recovery read `root`, so lines damaged like it can be read again.
    #[inline]
    fn learn(&mut self, root: &Recovered, text: &[u8]) {
        if self.damaged.learn(root, text) {
            (self.wait, self.backoff) = (0, 0);
        }
    }

    /// Reads `text`, which starts at `from`, into a batch. Whether any line waits now, and how much of the
    /// text those take. `lacking`: see [`Self::keep_suiting`].
    #[inline]
    fn read(
        &mut self,
        options: &AzaJsonParser,
        text: &[u8],
        lines: crate::yy::Lines,
        left: Option<&mut Option<crate::yy::Unfinished>>,
        (from, lacking): (usize, bool),
        whole: Option<&[u8]>,
    ) -> (bool, usize) {
        // Taken out, so that what is asked of the lines can change the rest of what is known.
        let mut waiting = core::mem::take(&mut self.waiting);
        let read = waiting.begin();
        #[cfg_attr(
            not(feature = "safe-text"),
            expect(unused_mut, reason = "nothing is cleaned")
        )]
        let (mut batch, used) = {
            let known = &mut self.damaged;
            let mut damaged = whole
                .filter(|_| !known.is_empty())
                .map(|text| crate::yy::DamagedLines { known, text, from });
            if let Some(damaged) = &mut damaged {
                damaged.known.lines_begin();
            }
            match options.converting() {
                Some(converting) => (converting.lines)(text, lines, read, left, damaged),
                None => crate::yy::read_lines::<false>(text, lines, read, left, damaged),
            }
        };
        // Before any setting reads a key.
        #[cfg(feature = "safe-text")]
        let cleaned =
            options.safe_text && batch.as_mut().is_some_and(crate::yy::Doc::clean_strings);
        #[cfg(not(feature = "safe-text"))]
        let cleaned = false;
        let used = batch.as_ref().map_or(used, |batch| {
            self.keep_suiting(
                options,
                (batch, &mut *read),
                (text, used),
                (lacking, cleaned),
            )
        });
        let batch = batch.filter(|_| !read.is_empty());
        let any = batch.is_some();
        if let Some(mut batch) = batch {
            #[cfg(feature = "select")]
            Self::drop_skipped(options, &mut batch, read);
            waiting.finish(batch, from);
        }
        self.waiting = waiting;
        (any, used)
    }

    /// [`EveryValue::take_batch`], where `read` values of the input are read, these among them.
    #[cfg(feature = "select")]
    fn take_rest(
        &mut self,
        options: &AzaJsonParser,
        read: usize,
    ) -> Option<(usize, impl Iterator<Item = (usize, usize)> + use<>)> {
        if self.waiting.is_empty() || options.diagnostics.reporting() {
            return None;
        }
        let first = read - self.waiting.len();
        let numbered = self.waiting.take_places().enumerate();
        let rest = numbered
            .filter(|&(_, root)| root != Self::DROPPED)
            .map(move |(nth, root)| (root, first + nth));
        Some((first - 1, rest))
    }

    /// The next value of the batch read last.
    #[inline]
    fn waiting(&mut self) -> Option<(crate::yy::DocHandle, usize, Range<usize>)> {
        loop {
            let line = self.waiting.next()?;
            if line.1 != Self::DROPPED {
                return Some(line);
            }
        }
    }
}

/// A batch a stream hands out line by line. It leaves the reader as a whole, because an outcome of its
/// own for each line, moved through the queue of what waits, cost twice what reading the line does.
#[derive(Default)]
pub(crate) struct Run {
    waiting: crate::yy::Batch,
    told: Option<Box<Told>>,
}

/// What a caller asked to be told of each value of a run besides the value.
struct Told {
    places: Places,
}

/// Where the values of a run stand, found while the text is held.
enum Places {
    Unasked,
    Spans(alloc::vec::IntoIter<crate::AzaJsonSpan>),
    /// For the reader of typed records, which tells of each only where it ends: a span is an allocation
    /// for each value, twice what the rest of a short record costs.
    Ends {
        left: alloc::vec::IntoIter<usize>,
        last: usize,
    },
}

impl Told {
    #[cold]
    fn of(
        lines: &CleanLines,
        options: &AzaJsonParser,
        whole: WholeText<'_>,
        records: bool,
    ) -> Self {
        let extents = lines.waiting.extents();
        let places = if !options.locations {
            Places::Unasked
        } else if records {
            let ends = extents.map(|extent| whole.span(extent.end..extent.end).end.offset);
            Places::Ends {
                left: ends.collect::<Vec<_>>().into_iter(),
                last: 0,
            }
        } else {
            let spans = extents.map(|extent| whole.span(extent));
            Places::Spans(spans.collect::<Vec<_>>().into_iter())
        };
        Self { places }
    }

    fn tell<T>(&mut self, options: &AzaJsonParser, item: &mut AzaJsonSuccess<'static, T>) {
        match &mut self.places {
            Places::Unasked => {}
            Places::Spans(spans) => item.span = spans.next().map(Box::new),
            Places::Ends { left, last } => *last = left.next().unwrap_or(*last),
        }
        item.diagnostics = options.clean_report();
    }
}

impl Run {
    /// Whether the values of a batch are all handed out.
    pub(crate) fn serves(options: &AzaJsonParser) -> bool {
        !options.filters_roots()
    }

    #[inline]
    pub(crate) fn is_empty(&self) -> bool {
        self.waiting.is_empty()
    }

    /// `records`: see [`Self::last_end`].
    fn take_from(
        &mut self,
        lines: &mut CleanLines,
        options: &AzaJsonParser,
        whole: WholeText<'_>,
        records: bool,
    ) {
        let tells = options.locations || options.diagnostics.reporting();
        self.told = tells.then(|| Box::new(Told::of(lines, options, whole, records)));
        core::mem::swap(&mut self.waiting, &mut lines.waiting);
    }

    /// Where the value handed out last ends, in the caller's units. Only the reader of typed records asks.
    #[cfg(all(feature = "serde", feature = "std"))]
    pub(crate) fn last_end(&self) -> Option<usize> {
        match &self.told.as_ref()?.places {
            Places::Ends { last, .. } => Some(*last),
            Places::Unasked | Places::Spans(_) => None,
        }
    }

    /// The value handed out last, while others wait.
    pub(crate) fn last(&self, options: &AzaJsonParser) -> Option<AzaJsonDocument<'static>> {
        let (batch, root) = self.waiting.last()?;
        Some(clean_value(options, batch, root).value)
    }

    /// The next value, which a caller owns: its document is a copy of the text.
    #[inline]
    pub(crate) fn next(
        &mut self,
        options: &AzaJsonParser,
    ) -> Option<Outcome<'static, AzaJsonDocument<'static>>> {
        if self.told.is_some() {
            return self.next_told(options);
        }
        let (batch, root, _) = self.waiting.next()?;
        Some(Ok(clean_value(options, batch, root)))
    }

    /// [`Self::next`] for a caller who is told more of each value than the value. Out of line, since what is
    /// added to an item afterwards has the plain one built in memory too and copied from there.
    #[inline(never)]
    fn next_told(
        &mut self,
        options: &AzaJsonParser,
    ) -> Option<Outcome<'static, AzaJsonDocument<'static>>> {
        let (batch, root, _) = self.waiting.next()?;
        let mut item = clean_value(options, batch, root);
        self.told.as_mut()?.tell(options, &mut item);
        Some(Ok(item))
    }
}

/// An undamaged value nothing is told of.
#[inline]
fn clean_value(
    options: &AzaJsonParser,
    doc: crate::yy::DocHandle,
    root: usize,
) -> AzaJsonSuccess<'static, AzaJsonDocument<'static>> {
    AzaJsonSuccess {
        value: AzaJsonDocument::yy_shared(doc, root, crate::stored::Reads::of(options)),
        completion: Some(AzaJsonCompletion::default()),
        more: false,
        span: None,
        diagnostics: None,
    }
}

/// A clean line of a batch with what the caller asked to be told of it. Out of line, so that a loop
/// that asks for nothing stays small.
#[inline(never)]
fn told_line<'a>(
    options: &AzaJsonParser,
    whole: &WholeText<'a>,
    (doc, root, extent): (crate::yy::DocHandle, usize, Range<usize>),
) -> Outcome<'a, AzaJsonDocument<'a>> {
    Ok(AzaJsonSuccess {
        span: options.locations.then(|| Box::new(whole.span(extent))),
        diagnostics: options.clean_report(),
        ..clean_value(options, doc, root)
    })
}

/// `parse_many` on the foundation, in steps.
pub(super) struct EveryValue<'a, 'p> {
    text: CallText<'a>,
    options: &'p AzaJsonParser,
    roots: Option<Roots<'a, 'p>>,
    lines: Option<CleanLines>,
    /// Something was handed over. An input without a value answers so, else a caller could not tell
    /// it from one whose values are all read.
    answered: bool,
    /// Of a value read among many lines nothing is told but the value, and none is left out.
    plain: bool,
    /// Where the line of an error was counted to last: counted from the start for each, a file of
    /// refused lines costs its square.
    reached: Option<Reached>,
}

impl<'a, 'p> EveryValue<'a, 'p> {
    pub(super) fn new(options: &'p AzaJsonParser, input: AzaJsonInput<'a>) -> Self {
        Self::over(options, CallText::of(input, options))
    }

    /// The values of a text that is decoded already.
    pub(super) fn over(options: &'p AzaJsonParser, text: CallText<'a>) -> Self {
        Self {
            lines: CleanLines::serve(options, text.text()).then(|| CleanLines::starting(options)),
            plain: Self::hands_plain(&text, options),
            roots: Some(Roots::new(text.text(), options).over(text.kept(), options)),
            text,
            options,
            answered: false,
            reached: None,
        }
    }

    /// The values from `line` on, whose first byte starts one that others stand before.
    #[cfg(feature = "std")]
    pub(super) fn starting_at(
        options: &'p AzaJsonParser,
        whole: WholeText<'a>,
        line: usize,
    ) -> Self {
        let mut values = Self::over(options, CallText::Given(whole));
        if let Some(roots) = values.roots.as_mut().filter(|_| line > 0) {
            roots.send_to(line);
            values.answered = true;
        }
        values
    }

    /// Whether the values left are those [`Self::starting_at`] reads from `line` on.
    #[cfg(feature = "std")]
    pub(super) fn rests_at(&self, line: usize) -> bool {
        self.answered
            && self
                .roots
                .as_ref()
                .is_some_and(|roots| roots.rests_at(line))
    }

    /// Whether the value read last ends behind `line`.
    #[cfg(feature = "std")]
    pub(super) fn is_past(&self, line: usize) -> bool {
        self.roots.as_ref().is_some_and(|roots| roots.at() > line)
    }

    /// [`Self::step`] as far as `to`, or to the end of the text.
    #[cfg(feature = "std")]
    pub(super) fn step_to(
        &mut self,
        to: Option<usize>,
    ) -> Poll<Option<Outcome<'a, AzaJsonDocument<'a>>>> {
        let left = |to| self.roots.as_ref().map_or(0, |roots| roots.short_of(to));
        self.read_on(to.map_or(usize::MAX, left))
    }

    /// See [`Self::plain`].
    fn hands_plain(text: &CallText<'_>, options: &AzaJsonParser) -> bool {
        let tells = options.locations || options.diagnostics.reporting();
        matches!(text, CallText::Given(_)) && !tells && !options.filters_roots()
    }

    /// The text, and where the value handed over last stands in it. A value read among many lines
    /// has only its number.
    #[cfg(feature = "select")]
    pub(super) fn place(&self) -> Option<(WholeText<'_>, RootPlace)> {
        let roots = self.roots.as_ref()?;
        Some((self.text.whole(), place_of(roots, self.lines.as_ref())))
    }

    /// Which value of the input the one handed over last is, and those that share its document and are
    /// not handed over yet, now taken as handed over: the index of each there, and which value of the
    /// input it is. `None` where there are none, or a report is made for each on its own.
    #[cfg(feature = "select")]
    pub(super) fn take_batch(
        &mut self,
    ) -> Option<(usize, impl Iterator<Item = (usize, usize)> + use<>)> {
        let read = self.roots.as_ref()?.read;
        self.lines.as_mut()?.take_rest(self.options, read)
    }

    /// The next value read within `bytes` more, or `None` when no more is left.
    #[inline]
    pub(super) fn step(&mut self, bytes: usize) -> Poll<Option<Outcome<'a, AzaJsonDocument<'a>>>> {
        match self.already_read() {
            Some(item) => Poll::Ready(Some(item)),
            None => self.read_on(bytes),
        }
    }

    /// The next value of a batch read already. It needs nothing of what stands around it, whose move
    /// out and back in costs more than handing over a small one; so does each layer that wraps the
    /// item anew, which is why a caller's loop asks here first.
    #[inline]
    pub(super) fn already_read(&mut self) -> Option<Outcome<'a, AzaJsonDocument<'a>>> {
        let (doc, root, extent) = self.lines.as_mut()?.waiting.next()?;
        if !self.plain {
            return self.already_told((doc, root, extent));
        }
        Some(Ok(clean_value(self.options, doc, root)))
    }

    /// [`Self::already_read`] where the value is not all there is to hand over, or may not be.
    #[cold]
    #[inline(never)]
    fn already_told(
        &mut self,
        mut line: (crate::yy::DocHandle, usize, Range<usize>),
    ) -> Option<Outcome<'a, AzaJsonDocument<'a>>> {
        if line.1 == CleanLines::DROPPED {
            line = self.lines.as_mut()?.waiting()?;
        }
        match &self.text {
            CallText::Given(whole) => Some(told_line(self.options, whole, line)),
            CallText::Decoded(text, input) => {
                let told = told_line(self.options, &text.whole(*input), line);
                Some(
                    told.map(AzaJsonSuccess::into_owned)
                        .map_err(|failed| Box::new(failed.into_owned())),
                )
            }
        }
    }

    /// Out of line, so that a caller's loop holds only the hand-over of a value read already, and
    /// drops of it only what it holds.
    #[inline(never)]
    fn read_on(&mut self, bytes: usize) -> Poll<Option<Outcome<'a, AzaJsonDocument<'a>>>> {
        let options = self.options;
        let (lines, answered) = (&mut self.lines, &mut self.answered);
        let reached = &mut self.reached;
        let (item, roots) = match &self.text {
            // Read where the state stands: moved out and back in it costs as much as a short value.
            CallText::Given(whole) => {
                let Some(roots) = &mut self.roots else {
                    return Poll::Ready(None);
                };
                let whole = WholeText {
                    reached: *reached,
                    ..*whole
                };
                let item = next_value(options, roots, lines, true, answered, whole, bytes);
                reach_on(&item, whole, roots.at(), reached);
                return item;
            }
            CallText::Decoded(text, input) => {
                let Some(roots) = self.roots.take() else {
                    return Poll::Ready(None);
                };
                let whole = WholeText {
                    reached: *reached,
                    ..text.whole(*input)
                };
                let mut roots = roots.over(whole.text, options);
                let item = next_value(options, &mut roots, lines, true, answered, whole, bytes);
                reach_on(&item, whole, roots.at(), reached);
                let item = item.map(|item| {
                    item.map(|item| match item {
                        Ok(success) => Ok(success.into_owned()),
                        Err(failed) => Err(Box::new(failed.into_owned())),
                    })
                });
                (item, roots.over(Text::EMPTY, options))
            }
        };
        self.roots = Some(roots);
        item
    }

    pub(super) fn cancel(&mut self) -> AzaJsonCancelled<'a> {
        let Some(mut roots) = self.roots.take() else {
            return paused();
        };
        let (options, later) = (self.options, Later::default());
        let (cancelled, roots) = match &self.text {
            CallText::Given(whole) => {
                let root = roots.cancel();
                (options.cancelled_root(*whole, root, &later), roots)
            }
            CallText::Decoded(text, input) => {
                let whole = text.whole(*input);
                let mut roots = roots.over(whole.text, options);
                let root = roots.cancel();
                let cancelled = own_cancelled(options.cancelled_root(whole, root, &later));
                (cancelled, roots.over(Text::EMPTY, options))
            }
        };
        self.roots = Some(roots);
        cancelled
    }
}

/// Counts the lines on to `to`, behind an item that told where an error stands.
fn reach_on(
    item: &Poll<Option<Outcome<'_, AzaJsonDocument<'_>>>>,
    whole: WholeText<'_>,
    to: usize,
    reached: &mut Option<Reached>,
) {
    let told = match item {
        Poll::Ready(Some(Err(_))) => true,
        Poll::Ready(Some(Ok(success))) => success
            .diagnostics
            .as_ref()
            .is_some_and(|report| report.counts != crate::AzaJsonCounts::default()),
        _ => false,
    };
    if told {
        *reached = whole.source().0.reach(to);
    }
}

/// [`EveryValue`] between two calls that each lend it the input.
#[cfg(feature = "boundary")]
pub(super) struct PausedValues {
    roots: Roots<'static, 'static>,
    /// The call's own text, so the input is decoded once and not for every value.
    decoded: Option<Box<Decoded>>,
    lines: Option<CleanLines>,
    answered: bool,
    reached: Option<Reached>,
}

#[cfg(feature = "boundary")]
impl PausedValues {
    pub(super) fn resume<'a, 'p>(
        self,
        options: &'p AzaJsonParser,
        input: AzaJsonInput<'a>,
    ) -> EveryValue<'a, 'p> {
        let text = match self.decoded {
            Some(decoded) => CallText::Decoded(decoded, input),
            None => CallText::of(input, options),
        };
        EveryValue {
            plain: EveryValue::hands_plain(&text, options),
            roots: Some(self.roots.over(text.kept(), options)),
            text,
            options,
            lines: self.lines,
            answered: self.answered,
            reached: self.reached,
        }
    }
}

#[cfg(feature = "boundary")]
impl<'a> EveryValue<'a, '_> {
    pub(super) fn next(&mut self) -> Option<Outcome<'a, AzaJsonDocument<'a>>> {
        loop {
            if let Poll::Ready(item) = self.step(usize::MAX) {
                return item;
            }
        }
    }

    pub(super) fn pause(self) -> PausedValues {
        let roots = self
            .roots
            .unwrap_or_else(|| Roots::new(Text::EMPTY, self.options));
        PausedValues {
            decoded: match self.text {
                CallText::Decoded(decoded, _) => Some(decoded),
                CallText::Given(_) => None,
            },
            roots: roots.over(Text::EMPTY, &crate::options::DEFAULTS),
            lines: self.lines,
            answered: self.answered,
            reached: self.reached,
        }
    }
}

fn next_value<'a>(
    options: &AzaJsonParser,
    roots: &mut Roots<'_, '_>,
    lines: &mut Option<CleanLines>,
    // Whether they are to be read first, or were by the caller.
    asks: bool,
    answered: &mut bool,
    whole: WholeText<'a>,
    bytes: usize,
) -> Poll<Option<Outcome<'a, AzaJsonDocument<'a>>>> {
    roots.allow(bytes);
    let step = loop {
        if asks
            && let Some(lines) = lines
            && let Some(line) = lines.next(whole.text.bytes, roots, options, *answered)
        {
            *answered = true;
            return Poll::Ready(Some(told_line(options, &whole, line)));
        }
        match roots.next() {
            Step::Dropped => {}
            step => break step,
        }
    };
    if let (Step::Root(root), Some(lines)) = (&step, lines)
        && !options.diagnostics.reporting()
    {
        lines.learn(root, whole.text.bytes);
    }
    let outcome = match step {
        Step::Paused => return Poll::Pending,
        Step::Root(root) => options
            .accepted_root(whole, root, Later::default(), false)
            .and_then(|root| options.read_value(whole, root)),
        Step::TooLong(at, resource) => Err(options.too_long(whole, at, resource)),
        Step::Waits => return Poll::Ready(None),
        Step::End if *answered => return Poll::Ready(None),
        Step::End | Step::Dropped => Err(options.no_root(whole, roots)),
    };
    *answered = true;
    Poll::Ready(Some(outcome))
}

/// Where the value handed over last stands. `lines` may have read further ahead.
#[cfg(feature = "select")]
fn place_of(roots: &Roots<'_, '_>, lines: Option<&CleanLines>) -> RootPlace {
    let waiting = lines.map_or(0, |lines| lines.waiting.len());
    RootPlace {
        index: (roots.read - waiting).saturating_sub(1),
        ..roots.place.clone()
    }
}

/// The matches of one value of a stream that are not taken yet; none without a selection.
#[derive(Clone)]
pub(crate) enum StreamMatches {
    /// In a value read whole: each is made when it is taken.
    #[cfg(feature = "select")]
    Inside(super::matched::Matches),
    /// Handed out one by one as each ended.
    Each(alloc::collections::VecDeque<StreamMatch>),
}

pub(crate) type StreamMatch = crate::AzaJsonMatch<'static, AzaJsonDocument<'static>>;

impl Default for StreamMatches {
    fn default() -> Self {
        Self::Each(alloc::collections::VecDeque::new())
    }
}

impl Iterator for StreamMatches {
    type Item = StreamMatch;

    #[inline]
    fn next(&mut self) -> Option<StreamMatch> {
        match self {
            #[cfg(feature = "select")]
            Self::Inside(matches) => matches.next(),
            Self::Each(matches) => matches.pop_front(),
        }
    }

    fn size_hint(&self) -> (usize, Option<usize>) {
        let left = match self {
            #[cfg(feature = "select")]
            Self::Inside(matches) => matches.left(),
            Self::Each(matches) => matches.len(),
        };
        (left, Some(left))
    }
}

impl ExactSizeIterator for StreamMatches {}

/// The values of a stream, each read once from the text the stream holds. A value is handed over
/// only when nothing that has yet to arrive could change it, except that one nothing damaged is
/// complete at its own closer: a caller sees it at once, and what follows a comma is the next value.
pub(crate) struct StreamValues {
    /// The stream holds one record to a line (`Roots::records`).
    records: bool,
    /// See `Roots::apart`.
    pub(crate) apart: bool,
    /// Someone looked at a value before it ended, and may again.
    pub(crate) looked_at: bool,
    /// `None` until text arrives: how it starts belongs to the state.
    roots: Option<Box<Roots<'static, 'static>>>,
    lines: Option<CleanLines>,
    /// No setting asks more of a value than itself (`CleanLines::stand_alone`), so one that grows may
    /// end itself. Keys a setting acts on it leaves to recovery.
    alone: bool,
    answered: bool,
    /// The held text while something malformed stands in it.
    mended: Option<Mended>,
    /// The last byte of the held text closes its outermost bracket.
    pub(crate) closes: bool,
    /// How much of the held text is known to be UTF-8, but for lone surrogates up to `lone_to`.
    checked: usize,
    lone_to: usize,
    /// Where its malformed places start, when the caller counts them.
    malformed: alloc::vec::Vec<usize>,
    /// The value still arriving, as the last read for a view left it.
    pub(crate) arrived: Option<Arrived>,
    /// That value has been growing since without the reader, which waits for it to come back.
    growing: Option<Growing>,
    /// What the caller gets of each value while it is read.
    #[cfg(feature = "select")]
    picking: Option<Arc<Picking>>,
    /// Nothing that arrived holds a part, so a clean value needs no reader that looks for them.
    #[cfg(feature = "select")]
    pub(crate) unpicked: bool,
    /// [`Self::hand_out`], where something is picked: whoever picks nothing links none of it.
    #[cfg(feature = "select")]
    hands: Option<HandsPicked>,
    /// Each match handed out comes as JSON text too.
    #[cfg(feature = "select")]
    pub(crate) spells: bool,
    /// How much of the held text a caller who gets values in parts let the read see.
    #[cfg(feature = "select")]
    seen: usize,
    /// The fragments whose end is still to come, and where each started.
    #[cfg(feature = "select")]
    pub(crate) begun: Option<(usize, crate::AzaJsonPosition)>,
    /// What of the value being read left before recovery took it over.
    #[cfg(feature = "select")]
    left: Option<Left>,
}

pub(crate) use crate::yy::recover::Look;

/// [`StreamValues::hand_out`].
#[cfg(feature = "select")]
type HandsPicked = fn(
    &mut StreamValues,
    &AzaJsonParser,
    WholeText<'_>,
    usize,
    alloc::vec::Vec<Handed>,
    &Poll<Option<Outcome<'_, AzaJsonDocument<'_>>>>,
    &mut dyn FnMut(Arrival),
) -> Arrival;

/// One value of a stream, or a part of it handed out before its end.
pub(crate) struct Arrival {
    /// `None`: the value is not read to its end yet.
    pub(crate) item: Option<Outcome<'static, AzaJsonDocument<'static>>>,
    /// What a selection names in it.
    pub(crate) matches: StreamMatches,
    /// How many more values `matches` stand in: undamaged lines read at once, which are looked up at
    /// once.
    pub(crate) more: usize,
    /// The JSON text of each match, for a caller who asked (`StreamValues::spells`).
    #[cfg(feature = "select")]
    pub(crate) texts: alloc::vec::Vec<crate::AzaJsonString<'static>>,
    /// Something read up to the end of the last match fails the call.
    #[cfg(feature = "select")]
    pub(crate) refused: bool,
    pub(crate) fragments: alloc::vec::Vec<crate::stream::AzaJsonFragmentStreamItem<'static>>,
    /// Of the repairs since the part before, when the caller asked.
    pub(crate) report: crate::outcome::Report<'static>,
}

impl Arrival {
    pub(crate) fn whole(item: Outcome<'static, AzaJsonDocument<'static>>) -> Self {
        Self {
            item: Some(item),
            matches: StreamMatches::default(),
            more: 0,
            #[cfg(feature = "select")]
            texts: alloc::vec::Vec::new(),
            #[cfg(feature = "select")]
            refused: false,
            fragments: alloc::vec::Vec::new(),
            report: None,
        }
    }
}

/// The value still arriving, as far as it is read.
pub(crate) struct Arrived {
    pub(crate) value: AzaJsonDocument<'static>,
    pub(crate) completion: AzaJsonCompletion,
    /// The failure that already stands against it, without the value: a second holder of that would
    /// have every read copy the document.
    pub(crate) standing: Option<AzaJsonParseFailure<'static, ()>>,
    /// What a selected stream picks from it.
    #[cfg(feature = "select")]
    pub(crate) matches: StreamMatches,
    /// What was met in it, for the report of a caller who stops here.
    #[cfg(any(feature = "boundary", feature = "preview", feature = "select"))]
    pub(crate) log: Log,
    #[cfg(any(feature = "boundary", feature = "preview", feature = "select"))]
    pub(crate) diagnostics: Option<Box<crate::AzaJsonDiagnostics<'static>>>,
    /// How many containers are open from the root inwards, each the last value of the one before.
    pub(crate) open: usize,
    /// The innermost open container ends in an open string, or the root is one: how many bytes of
    /// its text more input may change.
    pub(crate) pending: Option<usize>,
    /// The settings left members out or moved them, so the open value stands where the cut's path
    /// says and not last.
    pub(crate) by_path: bool,
}

impl Arrived {
    /// A value read whole, which waits only to be handed out.
    pub(crate) fn whole(value: AzaJsonDocument<'static>, completion: AzaJsonCompletion) -> Self {
        Self {
            value,
            completion,
            standing: None,
            #[cfg(feature = "select")]
            matches: StreamMatches::default(),
            #[cfg(any(feature = "boundary", feature = "preview", feature = "select"))]
            log: Log::default(),
            #[cfg(any(feature = "boundary", feature = "preview", feature = "select"))]
            diagnostics: None,
            open: 0,
            pending: None,
            by_path: false,
        }
    }

    #[cfg(any(feature = "boundary", feature = "preview", feature = "select"))]
    fn with_report(mut self, options: &AzaJsonParser, whole: WholeText<'_>) -> Self {
        self.log.stopped = true;
        let report = options.log_report(whole, &mut self.log, &Later::default());
        self.diagnostics = report.map(|report| Box::new(report.into_owned()));
        self
    }
}

impl StreamValues {
    pub(crate) fn new(options: &AzaJsonParser) -> Self {
        let alone = CleanLines::stand_alone(options);
        let lines = CleanLines::serve(options, Text::EMPTY);
        Self {
            roots: None,
            lines: lines.then(|| CleanLines {
                pressed: options.unpressed().checked_add(1),
                ..CleanLines::starting(options)
            }),
            alone,
            answered: false,
            mended: None,
            apart: false,
            looked_at: false,
            closes: false,
            checked: 0,
            lone_to: 0,
            malformed: alloc::vec::Vec::new(),
            arrived: None,
            growing: None,
            records: false,
            #[cfg(feature = "select")]
            picking: None,
            #[cfg(feature = "select")]
            unpicked: true,
            #[cfg(feature = "select")]
            hands: None,
            #[cfg(feature = "select")]
            spells: false,
            #[cfg(feature = "select")]
            seen: 0,
            #[cfg(feature = "select")]
            begun: None,
            #[cfg(feature = "select")]
            left: None,
        }
    }

    /// The reader of what is selected that needs no recovery, where the caller's settings allow it.
    #[cfg(feature = "select")]
    pub(crate) fn undamaged_parts(
        &self,
        options: &AzaJsonParser,
        most: usize,
    ) -> Option<Box<UndamagedParts>> {
        UndamagedParts::of(self.picking.as_ref()?, options, most).map(Box::new)
    }

    /// The number of the next fragment.
    #[cfg(feature = "select")]
    pub(crate) fn next_fragment(&self) -> usize {
        self.roots.as_ref().map_or(0, |roots| roots.next_id)
    }

    /// What [`UndamagedParts`] has to know of the value that arrives for what it finds there.
    #[cfg(feature = "select")]
    pub(crate) fn finds<'a>(&self, source: &'a StreamInput<'a>) -> UndamagedFound<'a> {
        UndamagedFound {
            begun: self.begun,
            source,
            value_index: self.progress().0,
        }
    }

    /// That value ended before `at`, and so did its line; `next_id`: the number of the next fragment.
    #[cfg(feature = "select")]
    pub(crate) fn pass_undamaged(&mut self, options: &AzaJsonParser, at: usize, next_id: usize) {
        self.pass(options, at, true, 1);
        self.seen = at;
        if let Some(roots) = &mut self.roots {
            roots.next_id = next_id;
        }
    }

    /// Recovery reads that value from its start. What `left` of it does not leave again.
    #[cfg(feature = "select")]
    pub(crate) fn recover_undamaged(&mut self, left: Left) {
        self.left = Some(left);
    }

    /// Hands out what `picking` names of each value while it is read.
    #[cfg(feature = "select")]
    pub(crate) fn pick(&mut self, picking: Picking) {
        self.picking = Some(Arc::new(picking));
        self.hands = Some(Self::hand_out);
        self.unpicked = false;
    }

    #[cfg(feature = "select")]
    fn hands_out(&self) -> bool {
        self.picking.as_ref().is_some_and(|what| what.hands_out())
    }

    /// The caller also asks for what arrived so far of the value, so all of it stays.
    #[cfg(feature = "select")]
    pub(crate) fn keep_picked(&mut self) {
        if let Some(picking) = self.picking.as_mut().and_then(Arc::get_mut) {
            picking.keeps = true;
        }
    }

    /// Each line that is an object on its own starts a record.
    #[cfg(all(feature = "serde", feature = "std"))]
    pub(crate) fn hold_records(&mut self) {
        self.records = true;
    }

    /// How many values were read, and where in the held text reading goes on.
    pub(crate) fn progress(&self) -> (usize, usize) {
        self.roots
            .as_ref()
            .map_or((0, 0), |roots| (roots.read, roots.at()))
    }

    /// How much the value still arriving takes, its text and its values.
    #[cfg(test)]
    pub(crate) fn kept_bytes(&self) -> usize {
        self.roots.as_ref().map_or(0, |roots| roots.kept_bytes())
    }

    /// Whether a limit the caller stops at ended the read.
    pub(crate) fn stopped(&self) -> bool {
        self.roots.as_ref().is_some_and(|roots| roots.is_done())
    }

    /// How much of `held` bytes of text no read for parts was shown.
    #[cfg(feature = "select")]
    pub(crate) fn unseen(&self, held: usize) -> usize {
        held - self.seen.min(held)
    }

    /// See [`Roots::flows`].
    #[cfg(feature = "select")]
    pub(crate) fn flows(&self) -> bool {
        self.roots.as_ref().is_some_and(|roots| roots.flows())
    }

    /// The next piece of the open fragment in `text`, when it takes no read to find
    /// ([`Roots::flow`]).
    #[cfg(feature = "select")]
    pub(crate) fn flow(
        &mut self,
        text: &[u8],
        plain: usize,
        spelled: &mut alloc::vec::Vec<u8>,
    ) -> Option<crate::yy::recover::Flowed> {
        self.roots.as_mut()?.flow(text, plain, spelled)
    }

    /// See [`Roots::gave`].
    #[cfg(feature = "select")]
    pub(crate) fn gave(&mut self, to: usize) {
        if let Some(roots) = &mut self.roots {
            roots.gave(to);
        }
    }

    /// Has the next read go on behind what left without one ([`Roots::pass_over`]), in the text
    /// `held`. Up to where; `None`: it has to be read.
    #[cfg(feature = "select")]
    pub(crate) fn pass_over(
        &mut self,
        options: &AzaJsonParser,
        held: &StreamInput<'_>,
    ) -> Option<usize> {
        use crate::units::Units;
        // The text that is held still has the malformed bytes.
        if self.mended.is_some() || !self.malformed.is_empty() {
            return None;
        }
        let text = match held.input {
            Units::Text(text) => Text::from(text),
            Units::Wtf8(..) => return None,
            _ => Text {
                bytes: held.input.bytes_from(0)?,
                ..Text::EMPTY
            },
        };
        let mut roots: Box<Roots<'_, '_>> = self.roots.take()?;
        roots.lend(text, options);
        let to = roots.pass_over();
        self.roots = Some(roots.parked());
        let to = to?;
        (self.seen, self.checked) = (to, self.checked.max(to));
        Some(to)
    }

    /// Whether the text ends in a selected value, or before one whose key was read.
    #[cfg(feature = "select")]
    pub(crate) fn awaits_part(&self) -> bool {
        self.roots.as_ref().is_some_and(|roots| roots.awaits_part())
    }

    /// Up to where the next read starts: within a string it goes on from there.
    pub(crate) fn read_to(&self) -> usize {
        self.roots.as_ref().map_or(0, |roots| roots.read_to())
    }

    /// See [`Roots::holds_closed`].
    pub(crate) fn holds_closed(&self) -> bool {
        self.roots
            .as_ref()
            .is_some_and(|roots| roots.holds_closed())
    }

    /// Whether a value was handed out, so an end without another is no failure.
    pub(crate) fn answered(&self) -> bool {
        self.answered
    }

    /// See [`Roots::takes_line`].
    pub(crate) fn takes_line(&self) -> bool {
        self.roots.as_ref().is_none_or(|roots| roots.takes_line())
    }

    /// Whether the last value ended on the line where reading goes on.
    pub(crate) fn line_begun(&self) -> bool {
        let begun = |roots: &Roots<'_, '_>| roots.read > 0 && !roots.line_break;
        self.roots.as_ref().is_some_and(|roots| begun(roots))
    }

    /// The next value of a stream, read from `text` as whole input is. `None`: that takes the reader of
    /// streams, for damage or for a root that shows no sign of data; `told`: what follows does.
    pub(crate) fn whole(
        options: &AzaJsonParser,
        text: &str,
        told: bool,
    ) -> Option<AzaJsonSuccess<'static, AzaJsonDocument<'static>>> {
        let success = options.yy_whole(text.as_bytes(), true, &mut None)?;
        (told || success.value.yy_doc()?.shows_data()).then_some(success)
    }

    /// Whether undamaged values may be read many at a time ([`Self::whole_lines`]).
    pub(crate) const fn takes_lines(&self) -> bool {
        self.lines.is_some()
    }

    /// Has `run` hand out the undamaged values in `from..to` of the held text, of which a value on a
    /// line that follows tells the last to be data, if `told`. How many those are and where the last one
    /// ends; `None`: the first is damaged, or a setting acts on it.
    pub(crate) fn whole_lines(
        &mut self,
        options: &AzaJsonParser,
        held: &StreamInput<'_>,
        (from, to, told): (usize, usize, bool),
        run: &mut Run,
    ) -> Option<(usize, usize)> {
        use crate::yy::{Behind, Lines};
        let bytes = held.input.bytes_from(0)?;
        let text = bytes.get(from..to)?;
        partial_json_repair_kernels::utf8_text(text)?;
        let lines = self.lines.as_mut()?;
        let settings = Lines {
            first: true,
            behind: if told { Behind::Value } else { Behind::Nothing },
            apart: true,
            bare: Some(options.max_scalar.get()),
            max_depth: options.max_depth.get(),
            budget: text.len(),
        };
        lines.damaged.text_changed();
        lines.read(options, text, settings, None, (from, false), Some(bytes));
        let read = (
            lines.waiting.len(),
            lines.waiting.extents().next_back()?.end,
        );
        let whole = WholeText {
            text: Text {
                bytes,
                ..Text::EMPTY
            },
            input: AzaJsonInput::Bytes(bytes),
            stream: Some(held),
            reached: None,
        };
        run.take_from(lines, options, whole, self.records);
        Some(read)
    }

    /// Whether another reader may take the next line though this one began to read it: nobody was shown
    /// any of it.
    #[inline]
    pub(crate) fn gives_line(&self) -> bool {
        self.arrived.is_none()
            && self.growing.is_none()
            && self.roots.as_ref().is_some_and(|roots| roots.gives_line())
    }

    /// Whether damaged lines were read that others may be like.
    #[inline]
    pub(crate) fn knows_damage(&self) -> bool {
        let known = self.lines.as_ref().map(|lines| &lines.damaged);
        known.is_some_and(|known| !known.is_empty())
    }

    /// See [`crate::yy::precedent::Precedents::follows`].
    pub(crate) fn follows(&mut self, text: &[u8], at: usize) -> crate::yy::precedent::Fit {
        let known = self.lines.as_mut().map(|lines| &mut lines.damaged);
        known.map_or(crate::yy::precedent::Fit::No, |known| {
            known.follows(text, at)
        })
    }

    /// How many values of the stream were read.
    #[cfg(feature = "select")]
    pub(crate) fn read_values(&self) -> usize {
        self.roots.as_ref().map_or(0, |roots| roots.read)
    }

    /// The count of the values and errors so far, where no read began it. The caller's settings say how
    /// many errors are left, whichever reader takes the first value.
    #[cold]
    fn first_roots(options: &AzaJsonParser) -> Box<Roots<'static, 'static>> {
        let roots = Roots::new(Text::EMPTY, options);
        Box::new(roots.over(Text::EMPTY, &crate::options::DEFAULTS))
    }

    /// Another reader read the next `values`, which ended before `at`; `line_break`: so did their line.
    pub(crate) fn pass(
        &mut self,
        options: &AzaJsonParser,
        at: usize,
        line_break: bool,
        values: usize,
    ) {
        self.answered = true;
        let roots = self.roots.get_or_insert_with(|| Self::first_roots(options));
        roots.go_on(at, roots.read + values);
        roots.line_break = line_break;
    }

    /// How much of the held text was found to be UTF-8.
    pub(crate) fn checked_to(&self) -> usize {
        self.checked
    }

    /// How much of the held text is read for good.
    pub(crate) fn settled_to(&self) -> usize {
        self.roots.as_ref().map_or(0, |roots| roots.settled_to())
    }

    /// Every place the caller may still be told of the values not handed over yet
    /// (`Buffer::keep_places`).
    pub(crate) fn places(&mut self, options: &AzaJsonParser) -> alloc::vec::Vec<(usize, bool)> {
        let mut places = alloc::vec::Vec::new();
        if let Some(roots) = &mut self.roots {
            roots.places(options, &mut |at, refused| places.push((at, refused)));
        }
        places
    }

    /// The stream dropped the first `bytes` of the held text.
    pub(crate) fn release(&mut self, bytes: usize) {
        self.checked = self.checked.saturating_sub(bytes);
        self.lone_to = self.lone_to.saturating_sub(bytes);
        if let Some(mended) = &mut self.mended
            && !mended.release(bytes)
        {
            self.checked = mended.bytes.len();
            self.mended = None;
        }
        #[cfg(feature = "select")]
        {
            self.seen = self.seen.saturating_sub(bytes);
        }
        let malformed = self.malformed.partition_point(|&at| at < bytes);
        if let Some(roots) = &mut self.roots {
            roots.release(bytes, malformed);
        }
    }

    /// Brings the value last shown up to date where all that arrived since is text of the string it
    /// ends in, or JSON that goes on in it. `false`: it has to be read ([`Self::read`]).
    /// `mends`: see [`Growing::fresh`].
    pub(crate) fn lengthen(
        &mut self,
        options: &AzaJsonParser,
        held: &StreamInput<'_>,
        mends: bool,
    ) -> bool {
        use crate::units::Units;
        let bytes = &held.input.bytes_from(0).unwrap_or_default()[..held.ready];
        // The rest of a split character has yet to arrive.
        let bytes = &bytes[..bytes.len() - split_character(bytes)];
        // What grows is read as plain text. A lone surrogate may stand only in front of it.
        let lone = self.lone_to > 0
            && self.growing.is_none()
            && (self.arrived.is_none() || self.lone_to > self.settled_to());
        if lone || self.mended.is_some() {
            return false;
        }
        let utf8 = match held.input {
            Units::Text(_) => true,
            _ => {
                let new = &bytes[self.checked.min(bytes.len())..];
                new.is_ascii() || partial_json_repair_kernels::utf8_text(new).is_some()
            }
        };
        let bound = options.max_buffer.min(options.max_scalar).get();
        let bound = bound.min(options.unpressed());
        if !utf8 || bytes.len() > bound {
            return false;
        }
        // Only text can stand behind text in one string.
        let crate::AzaJsonString::Text(suffix) = &options.cut_suffix else {
            return false;
        };
        #[cfg(feature = "select")]
        if self.picking.is_some() {
            return false;
        }
        if self.arrived.is_none() {
            return self.begin(options, bytes, mends);
        }
        let Some(arrived) = &mut self.arrived else {
            return false;
        };
        let value = &mut arrived.value;
        if self.growing.is_none() {
            let Some(cut) = &arrived.completion.cut else {
                return false;
            };
            let text = cut.kind == crate::AzaJsonCutKind::String && cut.text.is_none();
            let Some(mut roots) = self.roots.take() else {
                return false;
            };
            // Text still to come may take back a refusal behind the last settled token.
            let changes = arrived.standing.is_some() && !roots.settled_refusals();
            if changes
                || text
                    && suffix.is_empty()
                    && !(arrived.by_path || options.filters_text())
                    && arrived.pending.as_mut().is_some_and(|pending| {
                        value.change_yy(|doc| roots.lengthen(bytes, doc, pending))
                    })
            {
                self.roots = Some(roots);
                if !changes && !matches!(held.input, Units::Text(_)) {
                    self.checked = bytes.len();
                }
                return !changes;
            }
            let mut roots: Box<Roots<'_, '_>> = roots;
            let text = Text {
                bytes,
                ..Text::EMPTY
            };
            roots.lend(text, options);
            value.change_yy(|doc| {
                self.growing = roots.hand_over(doc, arrived.by_path);
                true
            });
            arrived.by_path &= self.growing.is_none();
            let alone = self.stands_alone();
            if let Some(growing) = &mut self.growing {
                growing.ends_here &= alone;
            }
            self.roots = Some(roots.parked());
        }
        if self.growing.is_none() {
            return false;
        }
        let grown = self.grow(options, bytes) == Some(None);
        if grown && !matches!(held.input, Units::Text(_)) {
            self.checked = bytes.len();
        }
        grown
    }

    /// Whether the next value may end itself: no line behind it is read yet.
    fn stands_alone(&self) -> bool {
        let read_on = |lines: &CleanLines| !lines.waiting.is_empty();
        self.alone && !self.lines.as_ref().is_some_and(read_on)
    }

    /// Has the next value grow from its opening bracket on; `false`: it has to be read.
    fn begin(&mut self, options: &AzaJsonParser, bytes: &[u8], mends: bool) -> bool {
        // Elsewhere a value waits at its closer for what may join it to a list.
        if !self.apart {
            return false;
        }
        if !self.stands_alone() || self.growing.is_some() {
            return false;
        }
        let start = match &self.roots {
            None => opens_at(bytes, 0),
            Some(roots) => roots.next_begins(bytes),
        };
        let Some(start) = start else {
            return false;
        };
        // One who stops at an error is told of a refused key as it arrives.
        let looked_at = mends || self.looked_at || options.stops_at_errors();
        let begins = (start, bytes[start] == b'{');
        let (growing, doc) = Growing::fresh(begins, (mends, looked_at), options);
        let value = AzaJsonDocument::yy(doc, crate::stored::Reads::of(options));
        self.growing = Some(growing);
        self.arrived = Some(Arrived::whole(value, AzaJsonCompletion::default()));
        let grows = self.grow(options, bytes) == Some(None);
        if grows {
            self.checked = bytes.len();
        } else {
            (self.growing, self.arrived) = (None, None);
        }
        grows
    }

    /// Someone looks at values before they end. Whether the one that grows now has to be read again,
    /// since it does not show yet what the caller's settings change.
    pub(crate) fn look_from_now_on(&mut self) -> bool {
        self.looked_at = true;
        let again = self
            .growing
            .as_ref()
            .is_some_and(|growing| growing.settles_last);
        if again {
            (self.growing, self.arrived) = (None, None);
        }
        again
    }

    /// How many brackets have to close before the value that grows ends.
    pub(crate) fn depth(&self) -> usize {
        self.growing.as_ref().map_or(0, Growing::depth)
    }

    /// Up to where the value that grows holds the text.
    pub(crate) fn grown_to(&self) -> usize {
        self.growing
            .as_ref()
            .map_or(0, |growing| growing.start + growing.held)
    }

    /// Goes on by what `held` holds beyond that value, text a string holds, as it stands when it is
    /// `plain`. `false`: it takes more than that ([`Self::grow`]).
    #[inline(always)]
    pub(crate) fn lengthen_text(&mut self, held: &[u8], plain: bool) -> bool {
        let (Some(growing), Some(arrived)) = (&mut self.growing, &mut self.arrived) else {
            return false;
        };
        let new = &held[growing.start + growing.held..];
        let Some(doc) = arrived.value.yy_alone() else {
            return false;
        };
        let Some(undecided) = growing.lengthen(new, plain, doc) else {
            return false;
        };
        arrived.pending = Some(undecided);
        self.checked = held.len();
        true
    }

    /// Goes on in the value that grows by what `held` holds beyond it. Where in the text it ended, if it
    /// did ([`Self::finish`]). `None`: it has to be read.
    #[expect(clippy::option_option, reason = "the outer one refuses")]
    #[inline]
    pub(crate) fn grow(&mut self, options: &AzaJsonParser, held: &[u8]) -> Option<Option<usize>> {
        let (Some(growing), Some(arrived)) = (&mut self.growing, &mut self.arrived) else {
            return None;
        };
        let source = &held[growing.start..];
        let from = match growing.advance(source) {
            Growth::Wait => return Some(None),
            Growth::Recover => return None,
            Growth::ReadFrom(from) => from,
        };
        let doc = match arrived.value.yy_alone() {
            Some(doc) => doc,
            None => {
                // Only a changed document needs its own copy behind a retained snapshot.
                arrived.value.change_yy(|doc| {
                    doc.for_change();
                    true
                });
                arrived.value.yy_alone()?
            }
        };
        if growing.asks() {
            growing.hide_suffix(doc);
        }
        match growing.go_on(from, source, options, doc)? {
            Grown::Open(open, pending) => {
                (arrived.open, arrived.pending) = (open, pending);
                if growing.asks() {
                    // The open string is found by its path where it is not the last value.
                    arrived.by_path = growing.writes_repeated();
                    let cut = arrived.by_path.then(|| growing.cut(doc, held));
                    arrived.completion = AzaJsonCompletion::of(cut);
                }
                Some(None)
            }
            // Recovery drops it, or tells of the first of them where none is left.
            Grown::Whole(_) if !doc.passes_root_filter(options) => None,
            Grown::Whole(_) if growing.settles_last && doc.refuses_key(options) => None,
            Grown::Whole(end) => Some(Some(end)),
        }
    }

    /// Hands over the value that grew up to `end`.
    pub(crate) fn finish(
        &mut self,
        options: &AzaJsonParser,
        #[cfg(feature = "select")] selected: Option<&super::MatchLookup>,
        held: &StreamInput<'_>,
        end: usize,
    ) -> Option<Arrival> {
        let mut doc = None;
        self.arrived.take()?.value.change_yy(|grown| {
            doc = Some(grown.clone());
            true
        });
        let Growing {
            start,
            settles_last,
            ..
        } = self.growing.take()?;
        let mut doc = doc?;
        if settles_last {
            doc = crate::yy::DocHandle::new(doc.into_doc().with_settings(options));
        }
        let bytes = held.input.bytes_from(0).unwrap_or_default();
        let whole = WholeText {
            text: Text {
                bytes,
                ..Text::EMPTY
            },
            input: AzaJsonInput::Bytes(bytes),
            stream: Some(held),
            reached: None,
        };
        let item = told_line(options, &whole, (doc, crate::yy::Doc::ROOT, start..end));
        let roots = self.roots.get_or_insert_with(|| Self::first_roots(options));
        #[cfg(feature = "select")]
        let place = RootPlace {
            source: start..end,
            extent: start..end,
            index: roots.read,
            values: None,
            undamaged: false,
        };
        roots.go_on(end, roots.read + 1);
        self.answered = true;
        let item = match item {
            Ok(success) => Ok(success.into_owned()),
            Err(failed) => Err(Box::new(failed.into_owned())),
        };
        #[cfg(feature = "select")]
        let matches = match (selected, &item) {
            (Some(selected), Ok(success)) => selected.at(whole, place, success.value.clone()),
            _ => StreamMatches::default(),
        };
        Some(Arrival {
            #[cfg(feature = "select")]
            matches,
            ..Arrival::whole(item)
        })
    }

    /// Has the value that grew show the caller's `cut_suffix` until it grows on.
    pub(crate) fn show_suffix(&mut self, options: &AzaJsonParser) {
        if let (Some(growing), Some(arrived)) = (&mut self.growing, &mut self.arrived)
            && let Some(doc) = arrived.value.yy_alone()
        {
            growing.show_suffix(options.cut_suffix.bytes(), doc);
        }
    }

    /// Whether the value that grows does so where the caller does not see it, or not at its end.
    pub(crate) fn hides(&self) -> bool {
        self.growing.as_ref().is_some_and(Growing::hides)
    }

    /// Whether the value a view showed ends in a string that takes in plain text as it comes.
    #[inline(always)]
    pub(crate) fn takes_text(&self) -> bool {
        self.growing.as_ref().is_some_and(Growing::takes_text)
    }

    /// Has it take in `new` (`Growing::push_text`).
    #[inline]
    pub(crate) fn push_text(&mut self, new: &[u8], text: bool) -> Took {
        let (Some(growing), Some(arrived)) = (&mut self.growing, &mut self.arrived) else {
            return Took::Nothing;
        };
        // A caller who kept that view goes on with it as it was.
        let Some(doc) = arrived.value.yy_to_lengthen() else {
            return Took::Nothing;
        };
        let took = growing.push_text(new, text, doc);
        if let Took::Source(undecided) | Took::Decoded(undecided, _) = took {
            arrived.pending = Some(undecided);
        }
        took
    }

    /// The last `len` bytes that came by [`Self::push_text`].
    /// `behind`: so many came after them.
    pub(crate) fn last_text(&self, len: usize, behind: usize) -> &[u8] {
        let arrived = self
            .arrived
            .as_ref()
            .and_then(|arrived| arrived.value.yy_doc());
        self.growing
            .as_ref()
            .zip(arrived)
            .map_or(&[], |(growing, doc)| growing.last_text(len, behind, doc))
    }

    /// Has the value let go of a character that is cut at the end of those bytes: how many of them.
    pub(crate) fn give_back(&mut self) -> usize {
        let doc = self
            .arrived
            .as_mut()
            .and_then(|arrived| arrived.value.yy_alone());
        self.growing
            .as_mut()
            .map_or(0, |growing| growing.give_back(doc))
    }

    /// The held text is UTF-8 as far as `to`.
    pub(crate) fn note_checked(&mut self, to: usize) {
        self.checked = to;
    }

    /// The value still arriving grew since it was read, so what the read said of its end is over.
    pub(crate) fn has_grown(&self) -> bool {
        self.growing.is_some()
    }

    /// The value that grows and what it holds since this was last asked. `None`: what is shown was read
    /// anew.
    pub(crate) fn news(&mut self) -> Option<(&crate::yy::SharedDoc, crate::stream::News<'_>)> {
        let doc = self.arrived.as_ref()?.value.yy_doc()?;
        Some((doc, self.growing.as_mut()?.news(doc)))
    }

    /// See [`Growing::in_string`].
    pub(crate) fn in_string(&self) -> Option<usize> {
        self.growing.as_ref()?.in_string()
    }

    /// Where the text ends in the value still arriving, and what limits cut of it.
    pub(crate) fn completion(&self, held: &[u8]) -> Option<AzaJsonCompletion> {
        let arrived = self.arrived.as_ref()?;
        let Some((growing, doc)) = self.growing.as_ref().zip(arrived.value.yy_doc()) else {
            return Some(arrived.completion.clone());
        };
        Some(AzaJsonCompletion {
            limited: arrived.completion.limited.clone(),
            cut: Some(Box::new(growing.cut(doc, held))),
            unchecked_from: None,
        })
    }

    /// Hands every value to `each` that `held` completes; at the end of the input (`ended`) also what
    /// is left, or why there was nothing. `false`: `work` bytes were read and more is left, and the
    /// next call goes on over the same text.
    ///
    /// With `selected` each value comes with its matches. To look at a read that paused, without
    /// reading on, takes no `work`.
    pub(crate) fn read(
        &mut self,
        options: &AzaJsonParser,
        #[cfg(feature = "select")] selected: Option<&super::MatchLookup>,
        held: &StreamInput<'_>,
        (look, work): (Look, usize),
        mut run: Option<&mut Run>,
        mut each: impl FnMut(Arrival),
    ) -> bool {
        use crate::units::Units;
        let ended = look == Look::End;
        let bytes = &held.input.bytes_from(0).unwrap_or_default()[..held.ready];
        // The rest of a split character has yet to arrive.
        let split = if ended { 0 } else { split_character(bytes) };
        let bytes = &bytes[..bytes.len() - split];
        let mut mended = self.mended.take();
        let text = if let Units::Text(text) = held.input {
            Text::from(&text[..bytes.len()])
        } else {
            let known = mended
                .as_ref()
                .map_or(self.checked, |held| held.bytes.len());
            let known = known.min(bytes.len());
            let new = &bytes[known..];
            let map = match held.input {
                Units::Wtf8(_, map, _) => Some(map),
                _ => None,
            };
            if mended.is_none() && partial_json_repair_kernels::utf8_text(new).is_none() {
                if map.is_some_and(|map| map.spells(new, map.start() + known)) {
                    self.lone_to = bytes.len();
                } else {
                    mended = Some(Mended {
                        bytes: bytes[..known].to_vec(),
                        ..Mended::default()
                    });
                }
            }
            match &mut mended {
                None => self.checked = bytes.len(),
                Some(held) => {
                    if held.take(new, map, options.counts_malformed()) {
                        self.lone_to = bytes.len();
                    }
                }
            }
            Text {
                bytes: mended.as_ref().map_or(bytes, |held| &held.bytes),
                utf8: self.lone_to == 0,
                malformed: mended.as_ref().map_or(&[], |held| &held.malformed),
            }
        };
        if text.bytes.is_empty() && !ended {
            return true;
        }
        // A caller who gets values in parts pulls them: each pull reads a slice of what arrived.
        #[cfg(feature = "select")]
        let (text, ended, look, work, more) = if self.hands_out() {
            // Not less than left already: a read that stops before it would hand that out again.
            let given = self.roots.as_ref().map_or(0, |roots| roots.given());
            let to = self.seen.saturating_add(work).max(given);
            let mut to = to.min(text.bytes.len());
            while text.bytes.get(to).is_some_and(|b| b & 0xC0 == 0x80) {
                to += 1;
            }
            self.seen = to;
            let more = to < text.bytes.len();
            let look = if more { Look::Values } else { look };
            (text.to(to), ended && !more, look, usize::MAX, more)
        } else {
            (text, ended, look, work, false)
        };
        #[cfg(not(feature = "select"))]
        let more = false;
        self.malformed.clear();
        self.malformed
            .extend(text.malformed.iter().map(|bad| bad.start));
        let mut roots: Box<Roots<'_, '_>> = match self.roots.take() {
            Some(roots) => roots,
            None => Box::new(Roots::new(text, options)),
        };
        roots.lend(text, options);
        (roots.open, roots.records, roots.streams) = (!ended, self.records, true);
        roots.apart = self.apart;
        roots.closes = self.closes && !more && split == 0;
        #[cfg(feature = "select")]
        {
            roots.picking.clone_from(&self.picking);
            roots.given = self.left.unwrap_or_default();
            roots.hold_nothing(self.unpicked && self.picking.is_some());
        }
        roots.look = look;
        // One without the settings applied is read from its start.
        let growing = self.growing.take().filter(|growing| !growing.settles_last);
        if let (Some(mut growing), Some(mut arrived)) = (growing, self.arrived.take()) {
            arrived.value.change_yy(|doc| {
                if growing.shows_suffix() {
                    growing.hide_suffix(doc.for_change());
                }
                roots.take_back(doc, growing);
                true
            });
        }
        self.arrived = None;
        let whole = WholeText {
            text,
            input: AzaJsonInput::Bytes(text.bytes),
            stream: Some(held),
            reached: None,
        };
        let mut lines = if text.is_plain() {
            self.lines.take()
        } else {
            None
        };
        if let Some(lines) = &mut lines {
            lines.damaged.text_changed();
        }
        #[cfg(feature = "select")]
        let mut parked = None;
        // Lines that arrived whole are read together, and each match looked up in them: one that ended
        // earlier than its line left with an earlier feed only where the line was cut.
        #[cfg(feature = "select")]
        let by_lines = selected.filter(|lookup| {
            let parser = &lookup.parser;
            self.hands_out()
                && !(self.spells || self.unpicked)
                && parser.occurrences
                && parser.shapes_no_clean_item()
        });
        let mut work = work;
        let shows_only = work == 0 && !matches!(look, Look::Values | Look::End);
        let finished = !shows_only
            && loop {
                // What was read ahead is handed out before what may hold a part.
                #[cfg(feature = "select")]
                if !self.unpicked
                    && by_lines.is_none()
                    && lines.as_ref().is_some_and(|lines| lines.waiting.is_empty())
                {
                    parked = lines.take();
                }
                #[cfg(feature = "select")]
                if let (Some(lookup), Some(lines)) = (by_lines, &mut lines) {
                    roots.allow(work);
                    let answered = self.answered;
                    if let Some(line) = lines.next(text.bytes, &mut roots, options, answered) {
                        self.answered = true;
                        let line = told_line(options, &whole, line)
                            .unwrap_or_else(|_| unreachable!("a clean line"));
                        let value = line.value.clone();
                        let (matches, more) = match lines.take_rest(options, roots.read) {
                            Some((first, mut rest)) => lookup.of_all(first, value, &mut rest),
                            None => (lookup.alone(roots.read - 1, value), 0),
                        };
                        each(Arrival {
                            matches,
                            more,
                            ..Arrival::whole(Ok(line.into_owned()))
                        });
                        work = if work == usize::MAX { work } else { 0 };
                        continue;
                    }
                }
                // What it holds is behind every value read before it, and in front of the next read.
                if let (Some(run), Some(lines)) = (&mut run, &mut lines) {
                    roots.allow(work);
                    let answered = self.answered;
                    if lines
                        .fill(text.bytes, &mut roots, options, answered)
                        .is_some()
                    {
                        run.take_from(lines, options, whole, self.records);
                        self.answered = true;
                        break false;
                    }
                    work = if work == usize::MAX { work } else { 0 };
                }
                #[cfg(feature = "select")]
                let asked = by_lines.is_some();
                #[cfg(not(feature = "select"))]
                let asked = false;
                let next = next_value(
                    options,
                    &mut roots,
                    &mut lines,
                    !(run.is_some() || asked),
                    &mut self.answered,
                    whole,
                    work,
                );
                #[cfg(feature = "select")]
                let picked = core::mem::take(&mut roots.picked);
                #[cfg(feature = "select")]
                let rest = if let Some(hands) = self.hands.filter(|_| !picked.is_empty()) {
                    let index = match &next {
                        Poll::Ready(Some(_)) => roots.place.index,
                        _ => roots.read,
                    };
                    Some(hands(self, options, whole, index, picked, &next, &mut each))
                } else {
                    None
                };
                match next {
                    #[cfg(feature = "select")]
                    Poll::Ready(Some(item)) if self.hands_out() => {
                        self.left = None;
                        roots.given = Left::default();
                        let item = match item {
                            Ok(success) => Ok(success.into_owned()),
                            Err(failed) => Err(Box::new(failed.into_owned())),
                        };
                        each(Arrival {
                            item: Some(item),
                            ..rest.unwrap_or_else(Arrival::nothing)
                        });
                    }
                    Poll::Ready(Some(item)) => {
                        #[cfg(feature = "select")]
                        let (matches, more) = selected
                            .and_then(|lookup| {
                                let value = match &item {
                                    Ok(success) => success.value.clone(),
                                    Err(failed) => failed.failure.recovered()?.value.clone(),
                                };
                                let place = place_of(&roots, lines.as_ref());
                                let rest = lines
                                    .as_mut()
                                    .and_then(|lines| lines.take_rest(options, roots.read));
                                let Some((first, mut rest)) = rest else {
                                    return Some((lookup.at(whole, place, value), 0));
                                };
                                Some(lookup.of_all(first, value, &mut rest))
                            })
                            .unwrap_or_default();
                        #[cfg(not(feature = "select"))]
                        let (matches, more) = (StreamMatches::default(), 0);
                        let item = match item {
                            Ok(success) => Ok(success.into_owned()),
                            Err(failed) => Err(Box::new(failed.into_owned())),
                        };
                        each(Arrival {
                            matches,
                            more,
                            ..Arrival::whole(item)
                        });
                    }
                    Poll::Ready(None) => break true,
                    Poll::Pending => break false,
                }
                // What was allowed holds for every value within it.
                work = if work == usize::MAX { work } else { 0 };
            };
        #[cfg(feature = "select")]
        let lines = lines.or(parked);
        if lines.is_some() {
            self.lines = lines;
        }
        #[cfg(feature = "select")]
        if look == Look::Stop
            && self.hands_out()
            && let Some(hands) = self.hands
            && let Some(root) = roots.stop()
        {
            let picked = core::mem::take(&mut roots.picked);
            let nothing = Poll::Ready(None);
            let index = roots.place.index;
            let rest = hands(self, options, whole, index, picked, &nothing, &mut each);
            let mut log = root.log;
            let completion = AzaJsonParser::completion_of(whole, root.cut, &log);
            let value = options.document(root.doc, &mut log);
            self.arrived = Some(
                Arrived {
                    matches: rest.matches,
                    log,
                    ..Arrived::whole(value, completion)
                }
                .with_report(options, whole),
            );
        }
        if !matches!(look, Look::Values | Look::End)
            && let Some((shown, place)) = roots.show()
        {
            let arrived = options.arrived(whole, shown);
            #[cfg(any(feature = "boundary", feature = "preview", feature = "select"))]
            let arrived = match look {
                Look::Stop => arrived.with_report(options, whole),
                _ => arrived,
            };
            #[cfg(feature = "select")]
            let arrived = Arrived {
                matches: selected
                    .map(|lookup| lookup.at(whole, place, arrived.value.clone()))
                    .unwrap_or_default(),
                ..arrived
            };
            #[cfg(not(feature = "select"))]
            let _ = place;
            self.arrived = Some(arrived);
        }
        self.roots = Some(roots.parked());
        let finished = finished && !more;
        self.mended = mended;
        finished
    }

    /// Gives `each` what was picked before the value's end, one by one; what left with its end is
    /// returned, to go with the value itself.
    #[cfg(feature = "select")]
    fn hand_out(
        &mut self,
        options: &AzaJsonParser,
        whole: WholeText<'_>,
        value_index: usize,
        picked: alloc::vec::Vec<Handed>,
        value: &Poll<Option<Outcome<'_, AzaJsonDocument<'_>>>>,
        each: &mut dyn FnMut(Arrival),
    ) -> Arrival {
        use crate::AzaJsonFragment as Fragment;
        // The report of the root covers all that left with its end.
        let shared = match value {
            Poll::Ready(Some(Ok(read))) => read.diagnostics.clone(),
            Poll::Ready(Some(Err(failed))) => failed.diagnostics.clone(),
            _ => None,
        };
        let shared = shared.map(|report| Box::new(report.into_owned()));
        // A token that ends after what the caller refuses is not said to have ended.
        let refused = match value {
            Poll::Ready(Some(Err(failed)))
                if self
                    .picking
                    .as_ref()
                    .is_some_and(|picking| picking.is_source()) =>
            {
                match &failed.failure {
                    AzaJsonParseFailure::PolicyRefused { issue, .. } => Some(issue.at),
                    _ => None,
                }
            }
            _ => None,
        };
        let mut rest = Arrival::nothing();
        rest.fragments.reserve(picked.len());
        for Handed {
            what,
            log,
            late,
            refused: fails,
            gone,
        } in picked
        {
            if gone {
                if let Picked::Start { id, at, .. } = what {
                    self.begun = Some((id, whole.position(at)));
                }
                continue;
            }
            let report = match log {
                Some(mut log) => {
                    log.index = value_index;
                    options
                        .log_report(whole, &mut log, &Later::default())
                        .map(|report| Box::new(report.into_owned()))
                }
                None => shared.clone(),
            };
            let mut arrival = Arrival::nothing();
            let fragment = match what {
                Picked::Value {
                    doc,
                    path,
                    selectors,
                    extent,
                } => {
                    let of = if late { &mut rest } else { &mut arrival };
                    if self.spells
                        && let Some(extent) = &extent
                    {
                        let source = &whole.text.bytes[extent.clone()];
                        let all = 0..source.len();
                        let text = crate::yy::recover::spelled(&doc, source, all, None);
                        let text = text.unwrap_or_else(|| source.to_vec());
                        of.texts.push(crate::AzaJsonString::from_wtf8(text.into()));
                    }
                    let value = AzaJsonDocument::yy(doc, crate::stored::Reads::of(options));
                    let matched = crate::AzaJsonMatch {
                        value,
                        path,
                        value_index,
                        span: extent.map(|extent| whole.span(extent)),
                        selectors,
                    };
                    if let StreamMatches::Each(each) = &mut of.matches {
                        each.push_back(matched);
                    }
                    (of.report, of.refused) = (report, fails);
                    if !late {
                        each(arrival);
                    }
                    continue;
                }
                Picked::Start {
                    id,
                    at,
                    path,
                    selectors,
                    scalar,
                } => {
                    self.begun = Some((id, whole.position(at)));
                    Ok(Fragment::Start {
                        id,
                        value_index,
                        path,
                        selectors,
                        scalar,
                    })
                }
                Picked::Piece { id, text, .. } => Ok(Fragment::Data { id, text }),
                Picked::End {
                    id,
                    to,
                    complete,
                    scalar,
                } => {
                    let end = whole.position(to);
                    if refused.is_some_and(|at| (end.chunk(), end.offset) > (at.chunk(), at.offset))
                    {
                        continue;
                    }
                    let begun = self.begun.take().filter(|(begun, _)| *begun == id);
                    let start = begun.map_or(end, |(_, start)| start);
                    Ok(Fragment::End {
                        id,
                        span: AzaJsonSpan { start, end },
                        complete,
                        scalar,
                    })
                }
                Picked::NotScalar { path } => Err(AzaJsonParseFailure::NonScalarSelection { path }),
            };
            let item = match fragment {
                Ok(value) => Ok(AzaJsonSuccess {
                    value,
                    completion: None,
                    span: None,
                    more: false,
                    diagnostics: report,
                }),
                Err(failure) => Err(Box::new(AzaJsonFailed {
                    failure,
                    diagnostics: report,
                })),
            };
            rest.fragments.push(item);
        }
        if !matches!(value, Poll::Ready(Some(_))) && !rest.fragments.is_empty() {
            each(core::mem::replace(&mut rest, Arrival::nothing()));
        }
        rest
    }
}

impl Arrival {
    #[cfg(feature = "select")]
    pub(crate) fn nothing() -> Self {
        Self {
            item: None,
            matches: StreamMatches::default(),
            more: 0,
            texts: alloc::vec::Vec::new(),
            refused: false,
            fragments: alloc::vec::Vec::new(),
            report: None,
        }
    }
}

/// How many bytes at the end start a character the next ones may complete: 0 where they stand complete or
/// can never become one. Each piece of a stream asks this, whatever its language, and an answer by
/// validation cost text beyond ASCII up to 5% of a live view fed 16 bytes at a time. The lead and the byte
/// behind it decide alone.
#[inline]
pub(crate) fn split_character(bytes: &[u8]) -> usize {
    // Which bytes may follow a lead of three or four: not one that spells a shorter character again, a
    // surrogate or a number past the last character.
    let goes_on = |lead: u8, next: u8| match lead {
        0xE0 => next >= 0xA0,
        0xED => next < 0xA0,
        0xF0 => next >= 0x90,
        0xF4 => next < 0x90,
        _ => true,
    };
    match *bytes {
        [.., 0xC2..=0xF4] => 1,
        [.., lead @ 0xE0..=0xF4, next @ 0x80..=0xBF] => 2 * usize::from(goes_on(lead, next)),
        [.., lead @ 0xF0..=0xF4, next @ 0x80..=0xBF, 0x80..=0xBF] => {
            3 * usize::from(goes_on(lead, next))
        }
        _ => 0,
    }
}

/// Has `place`, of a root in `json` read as `doc`, tell where each value stands that is left without the
/// members at the end of `paths`.
#[cfg(feature = "select")]
pub(crate) fn place_unskipped(
    paths: &crate::selector::Paths,
    doc: &crate::yy::Doc,
    json: &[u8],
    place: &mut RootPlace,
) {
    use crate::selector::Follow;
    let start = place.source.start;
    let extent = place.extent.start - start..place.extent.end - start;
    let source = place.source.clone();
    let values = place.values.get_or_insert_with(|| {
        let (_, marks) = crate::yy::recover::marked(doc, &json[source], extent.clone());
        let mut values: alloc::vec::Vec<_> = marks
            .into_iter()
            .map(|mark| (start + mark.source.start, start + mark.source.end))
            .collect();
        if let Some(root) = values.first_mut() {
            *root = (start + extent.start, start + extent.end);
        }
        values
    });
    let mut gone = alloc::vec::Vec::new();
    doc.clone()
        .drop_skipped(&paths.walk(), paths.walk().root(), Some(&mut gone));
    for gone in gone.into_iter().rev() {
        if let crate::yy::recover::Gone::Key(from, to) = gone {
            values.drain(from..to.min(values.len()));
        }
    }
}

impl AzaJsonParser {
    /// Whether malformed bytes are listed or spend the caller's errors.
    pub(crate) fn counts_malformed(&self) -> bool {
        self.diagnostics.reporting() || self.max_errors != core::num::NonZeroUsize::MAX
    }

    #[cfg(feature = "select")]
    pub(crate) fn leaves(&self) -> Option<crate::selector::Leaves<'_>> {
        self.skip.asked()?.ok()
    }

    #[cfg(feature = "select")]
    pub(crate) fn skip_paths(&self) -> Option<crate::selector::Paths> {
        Some(self.leaves()?.compiled().followed.clone())
    }

    /// See the function of that name. Nothing skipped: the place of the root tells enough.
    #[cfg(feature = "select")]
    pub(crate) fn place_unskipped(&self, doc: &crate::yy::Doc, json: &[u8], place: &mut RootPlace) {
        if let Some(leaves) = self.leaves() {
            leaves.place_others(doc, json, place);
        }
    }

    /// `doc` without the members `skip` names, and `log` without the repairs made in them or beside
    /// a call's selection, unless the report covers those too.
    #[cfg_attr(
        not(feature = "select"),
        expect(unused_mut, reason = "nothing is skipped")
    )]
    pub(super) fn skipped(&self, mut doc: crate::yy::Doc, log: Option<&mut Log>) -> crate::yy::Doc {
        #[cfg(feature = "select")]
        let mut log = log.filter(|_| self.diagnostics.reporting() && !self.diagnostics.audits());
        #[cfg(feature = "select")]
        if let Some(log) = &mut log
            && let Some(selected) = &self.skip.selected
        {
            selected.tell_only(&doc, log);
        }
        #[cfg(feature = "select")]
        if let Some(leaves) = self.leaves() {
            leaves.drop_from(&mut doc, log);
        }
        #[cfg(not(feature = "select"))]
        let _ = log;
        doc
    }

    fn completion_of(
        whole: WholeText<'_>,
        cut: Option<crate::report::AzaJsonCut>,
        log: &Log,
    ) -> AzaJsonCompletion {
        let mut completion = AzaJsonCompletion::of(cut);
        let limited = log.limited().iter();
        completion.limited = limited
            .map(|(kind, at, path)| crate::report::AzaJsonLimited {
                kind: *kind,
                at: whole.position(*at),
                path: path.clone(),
            })
            .collect();
        completion
    }

    /// The report of a root and of the values after it, when the caller asked for one.
    fn log_report<'a>(
        &self,
        whole: WholeText<'a>,
        log: &mut Log,
        later: &Later,
    ) -> Option<Box<crate::AzaJsonDiagnostics<'a>>> {
        if !self.diagnostics.reporting() {
            return None;
        }
        self.diagnostics.recovered(self, whole, log, later)
    }

    /// The failure `refusal` makes of the recovered value.
    #[cold]
    fn refusal_failure<'a>(
        &self,
        whole: WholeText<'a>,
        refusal: &mut crate::yy::recover::Refusal,
        index: usize,
    ) -> AzaJsonParseFailure<'a, ()> {
        use crate::{AzaJsonResource, report::AzaJsonErrorKind};
        let (source, start) = whole.source();
        let limit = match refusal.kind {
            AzaJsonErrorKind::DepthBudget => Some((AzaJsonResource::Depth, self.max_depth.get())),
            // The caller allows malformed bytes, only not this many.
            AzaJsonErrorKind::InvalidUtf8 => Some((AzaJsonResource::Errors, self.max_errors.get())),
            _ => None,
        };
        if let Some((resource, limit)) = limit {
            AzaJsonParseFailure::LimitReached {
                resource,
                limit,
                at: Some(source.position(start.wrapping_add(refusal.at))),
                recovered: None,
            }
        } else {
            AzaJsonParseFailure::PolicyRefused {
                issue: super::diagnostics::logged_errors(index, &source, start)(refusal),
                recovered: None,
            }
        }
    }

    /// `root` as the caller gets it: the value, or the failure a refusal in it makes.
    // Behind a call of its own, the root and its log are copied in and out once more, which a
    // document of a few bytes feels.
    #[inline(always)]
    fn accepted_root<'a>(
        &self,
        whole: WholeText<'a>,
        root: Recovered,
        later: Later,
        more: bool,
    ) -> FirstRead<'a> {
        let Recovered {
            doc,
            source,
            extent,
            cut,
            mut log,
            kept,
            ..
        } = root;
        let completion = Self::completion_of(whole, cut, &log);
        if let Some((resource, at)) = log.limit() {
            let recovered = AzaJsonRecovery {
                value: self.document(doc, &mut log),
                completion,
            };
            return Err(Box::new(AzaJsonFailed {
                failure: AzaJsonParseFailure::LimitReached {
                    resource,
                    limit: self.limit_on(resource),
                    at: Some(whole.position(at)),
                    recovered: Some(recovered),
                },
                diagnostics: self.log_report(whole, &mut log, &later),
            }));
        }
        // Taken before `skip`: a refusal in what it leaves out fails the call and is not listed.
        if let Some(mut refusal) = log.decisive() {
            let recovered = AzaJsonRecovery {
                value: self.document(doc, &mut log),
                completion,
            };
            let failure = self.refusal_failure(whole, &mut refusal, log.index);
            return Err(Box::new(AzaJsonFailed {
                failure: failure.with_recovered(Some(recovered)),
                diagnostics: self.log_report(whole, &mut log, &later),
            }));
        }
        Ok(ReadRoot {
            doc,
            source,
            extent,
            kept,
            completion,
            log,
            more,
            later,
        })
    }

    /// The value still arriving as its caller sees it.
    fn arrived(&self, whole: WholeText<'_>, shown: crate::yy::recover::Shown) -> Arrived {
        let crate::yy::recover::Shown {
            doc,
            source: _,
            cut,
            open,
            pending,
            acted_on,
            mut log,
        } = shown;
        let string = cut
            .as_ref()
            .is_some_and(|cut| cut.kind == crate::AzaJsonCutKind::String);
        let pending = string.then_some(pending);
        let completion = Self::completion_of(whole, cut, &log);
        // The read goes on over the members and text these settings leave out: they act on a copy.
        // Where they change nothing the reader's own value is shown, and goes on growing.
        let value = if acted_on {
            let doc = crate::yy::Doc::clone(&doc).with_policies(self);
            self.document(doc, &mut log)
        } else {
            AzaJsonDocument::yy_shared(doc, crate::yy::Doc::ROOT, crate::stored::Reads::of(self))
        };
        let standing = log.decisive().map(|mut refusal| {
            let failure = self.refusal_failure(whole, &mut refusal, log.index);
            failure.into_owned_reason()
        });
        Arrived {
            standing,
            #[cfg(any(feature = "boundary", feature = "preview", feature = "select"))]
            log,
            open,
            pending,
            by_path: acted_on,
            ..Arrived::whole(value, completion)
        }
    }

    /// `doc` as `parse` hands it over, without what the caller skips.
    fn document<'a>(&self, doc: crate::yy::Doc, log: &mut Log) -> AzaJsonDocument<'a> {
        AzaJsonDocument::yy(self.skipped(doc, Some(log)), crate::stored::Reads::of(self))
    }

    /// What a stopped call hands over of the value it was reading.
    fn cancelled_root<'a>(
        &self,
        whole: WholeText<'a>,
        root: Option<Recovered>,
        later: &Later,
    ) -> AzaJsonCancelled<'a> {
        let (mut recovered, mut completion, mut log) = (None, None, Log::default());
        if let Some(root) = root {
            log = root.log;
            completion = Some(Self::completion_of(whole, root.cut, &log));
            recovered = Some(self.document(root.doc, &mut log));
        }
        log.stopped = true;
        AzaJsonCancelled {
            recovered,
            completion,
            matches: None,
            diagnostics: self.log_report(whole, &mut log, later),
        }
    }

    /// The failure of an input that holds no value the caller accepts.
    #[cold]
    fn no_root<'a>(&self, whole: WholeText<'a>, roots: &mut Roots<'_, '_>) -> Failed<'a> {
        // More malformed bytes than the caller takes: it may be no JSON because of them.
        if roots.read == 0
            && let Some(last) = whole.text.malformed.get(self.max_errors.get() - 1)
        {
            return super::bare(
                AzaJsonParseFailure::LimitReached {
                    resource: crate::AzaJsonResource::Errors,
                    limit: self.max_errors.get(),
                    at: Some(whole.position(last.start)),
                    recovered: Some(AzaJsonRecovery {
                        value: whole.slice(0..whole.text.bytes.len()).into(),
                        completion: AzaJsonCompletion::default(),
                    }),
                },
                self.diagnostics,
            );
        }
        if !self.filters_roots() || roots.read == 0 {
            return super::bare(AzaJsonParseFailure::NoJsonFound, self.diagnostics);
        }
        let (mut recovered, mut log) = (None, Log::default());
        if let Some(root) = roots.lacking.take() {
            roots.place = roots.place_of(&root);
            log = root.log;
            recovered = Some(AzaJsonRecovery {
                completion: Self::completion_of(whole, root.cut, &log),
                value: self.document(root.doc, &mut log),
            });
        }
        Box::new(AzaJsonFailed {
            failure: AzaJsonParseFailure::NoMatch {
                required_keys: self.required_keys.clone(),
                recovered,
            },
            diagnostics: self.log_report(whole, &mut log, &Later::default()),
        })
    }

    fn limit_on(&self, resource: crate::AzaJsonResource) -> usize {
        use crate::AzaJsonResource as Limit;
        match resource {
            Limit::Errors => self.max_errors.get(),
            Limit::Buffer => self.max_buffer.get(),
            Limit::Depth => self.max_depth.get(),
            Limit::Scalar => self.max_scalar.get(),
            Limit::Retained => self.max_retained.get(),
        }
    }

    /// The failure of a root at `at` that is longer than the caller takes, under `fail_fast`.
    #[cold]
    fn too_long<'a>(
        &self,
        whole: WholeText<'a>,
        at: usize,
        resource: crate::AzaJsonResource,
    ) -> Failed<'a> {
        super::bare(
            AzaJsonParseFailure::LimitReached {
                resource,
                limit: self.limit_on(resource),
                at: Some(whole.position(at)),
                recovered: None,
            },
            self.diagnostics,
        )
    }

    /// `parse` of a value that was read.
    pub(super) fn read_value<'a>(
        &self,
        whole: WholeText<'a>,
        mut root: ReadRoot,
    ) -> Outcome<'a, AzaJsonDocument<'a>> {
        Ok(AzaJsonSuccess {
            value: self.document(root.doc, &mut root.log),
            completion: Some(root.completion),
            more: root.more,
            span: self.locations.then(|| Box::new(whole.span(root.extent))),
            diagnostics: self.log_report(whole, &mut root.log, &root.later),
        })
    }

    /// `repair` of a value that was read: its text, from the document and the source, so the two verbs
    /// cannot disagree about a value. `skip` names values not to build and leaves the text whole.
    pub(super) fn read_text<'a>(
        &self,
        whole: WholeText<'a>,
        mut root: ReadRoot,
    ) -> Outcome<'a, AzaJsonString<'a>> {
        let origin = root.source.start;
        let text = crate::yy::recover::spelled(
            &root.doc,
            &whole.text.bytes[root.source],
            root.extent.start - origin..root.extent.end - origin,
            root.kept.as_deref(),
        );
        Ok(AzaJsonSuccess {
            value: match text {
                Some(text) => AzaJsonString::from_wtf8(text.into()),
                None => whole.slice(root.extent.clone()),
            },
            completion: Some(root.completion),
            more: root.more,
            span: self.locations.then(|| Box::new(whole.span(root.extent))),
            diagnostics: self.log_report(whole, &mut root.log, &root.later),
        })
    }

    /// `find_json_span` of a value that was read.
    pub(super) fn read_span<'a>(
        &self,
        whole: WholeText<'a>,
        mut root: ReadRoot,
    ) -> Outcome<'a, AzaJsonSpan> {
        Ok(AzaJsonSuccess {
            value: whole.span(root.extent),
            completion: None,
            more: root.more,
            span: None,
            diagnostics: self.log_report(whole, &mut root.log, &root.later),
        })
    }
}

fn owned<'a, T, U>(outcome: Outcome<'_, T>, own: impl FnOnce(T) -> U) -> Outcome<'a, U> {
    match outcome {
        Ok(success) => Ok(AzaJsonSuccess {
            value: own(success.value),
            completion: success.completion,
            more: success.more,
            span: success.span,
            diagnostics: crate::outcome::own_report(success.diagnostics),
        }),
        Err(failed) => Err(Box::new(failed.into_owned())),
    }
}

impl<'a> Verb<'a, AzaJsonDocument<'a>> {
    pub(super) const PARSE: Self = Self {
        spells: false,
        given: |options, whole, root| options.read_value(whole, root?),
        decoded: |options, whole, root| {
            let read = root.and_then(|root| options.read_value(whole, root));
            owned(read, AzaJsonDocument::into_owned)
        },
    };
}

impl<'a> Verb<'a, AzaJsonString<'a>> {
    pub(super) const REPAIR: Self = Self {
        spells: true,
        given: |options, whole, root| options.read_text(whole, root?),
        decoded: |options, whole, root| {
            let read = root.and_then(|root| options.read_text(whole, root));
            owned(read, AzaJsonString::into_owned)
        },
    };
}

impl Verb<'_, AzaJsonSpan> {
    pub(super) const SPAN: Self = Self {
        spells: false,
        given: |options, whole, root| options.read_span(whole, root?),
        decoded: |options, whole, root| {
            let read = root.and_then(|root| options.read_span(whole, root));
            owned(read, |span| span)
        },
    };
}

#[cfg(test)]
mod tests {
    use super::*;
    use alloc::vec::Vec;

    #[test]
    #[expect(
        clippy::disallowed_methods,
        reason = "the validator says what is cut and what is wrong"
    )]
    fn a_split_character_is_one_more_bytes_can_complete() {
        for lead in 0..=u8::MAX {
            for next in 0..=u8::MAX {
                for last in [
                    0, 0x7F, 0x80, 0x8F, 0x90, 0x9F, 0xA0, 0xBF, 0xC2, 0xE1, 0xF0, 0xFF,
                ] {
                    let tail = [lead, next, last];
                    for from in 0..3 {
                        let tail = &tail[from..];
                        let cut = (0..tail.len()).find(|&at| {
                            tail[at] >= 0xC0
                                && core::str::from_utf8(&tail[at..]).is_err_and(|error| {
                                    error.valid_up_to() == 0 && error.error_len().is_none()
                                })
                        });
                        let told = super::split_character(tail);
                        assert_eq!(told, cut.map_or(0, |at| tail.len() - at), "{tail:x?}");
                    }
                }
            }
        }
    }

    /// Steps of any length give the answer of one read: a pause may fall into every token.
    #[test]
    fn a_step_may_end_anywhere() {
        let inputs = [
            "{\"a\":1,\"b\":[true,null,\"x\\u00e9\"]}",
            "{'a':'it's',b:01,\"c\":[1 2,\"open",
            "see [1] and {\"a\":\"b\"}, then {\"c\":2} http://x.org/{\"d\":3}",
            "```json\n{\"a\": 1,}\n```\nand\n```\n[1]\n```",
            "<think>{\"no\":1}</think>\n{\"yes\":2}",
            "callback({\"a\":[1,2})",
            "// one\n{\"a\":1}\n/* two */ {\"b\":2}\n3\n\"four\"",
            "{\"a\":1},{\"a\":2},{\"a\":3}",
            "\"a\": 1, \"b\": 2",
            "\u{feff}[[1,2],[3,4]",
            "'quoted ' text' ",
            "tru",
            "no value at all",
            "{\"key\": \"value\", /* comment */ \"number\": 42}",
            "{\"b\":true\u{feff}\u{feff}}\n{\"ok\":1}\n",
            "{{name}} {\"n\":{{\"x\":1}}}",
        ];
        let mut parsers = Vec::from([AzaJsonParser::default(), AzaJsonParser::strict()]);
        parsers.push(AzaJsonParser {
            object_only: true,
            ..AzaJsonParser::default()
        });
        #[cfg(feature = "report")]
        for base in [AzaJsonParser::default(), AzaJsonParser::strict()] {
            parsers.push(AzaJsonParser {
                diagnostics: crate::AzaJsonDiagnosticsMode::On,
                locations: true,
                ..base
            });
        }
        for parser in &parsers {
            for text in inputs {
                let mut malformed = Vec::from(text.as_bytes());
                malformed.push(0xff);
                for input in [AzaJsonInput::Text(text), AzaJsonInput::Bytes(&malformed)] {
                    let (whole, all) = (parser.parse(input), parser.parse_many(input));
                    let all: Vec<_> = all.collect();
                    for bytes in [1, 2, 7] {
                        let mut call = FirstCall::new(parser, input, Verb::PARSE);
                        let read = loop {
                            if let Poll::Ready(read) = call.step(bytes) {
                                break read;
                            }
                        };
                        assert_eq!(read, whole, "{text:?} in steps of {bytes}");
                        let mut every = EveryValue::new(parser, input);
                        let mut read = Vec::new();
                        loop {
                            match every.step(bytes) {
                                Poll::Pending => {}
                                Poll::Ready(Some(item)) => read.push(item),
                                Poll::Ready(None) => break,
                            }
                        }
                        assert_eq!(read, all, "{text:?} in steps of {bytes}");
                    }
                }
            }
        }
    }
}
