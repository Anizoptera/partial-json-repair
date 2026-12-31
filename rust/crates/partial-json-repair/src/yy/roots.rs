//! Which values of an input are data, one after another: every whole-input call reads through here.
//!
//! Text people and models write is full of brackets that hold no data (`see [1]`, `{{name}}`).
//! A value that shows a mark of data (a member, a string in brackets, a second item) counts
//! wherever it stands. One without a mark counts only where nothing but values stands around it:
//! alone in the input, alone in a Markdown fence, or on lines of its own after another value.
//!
//! The state between two values is the cursor and what may stand alone next. Within a value it is
//! the reader itself, so a paused read goes on where it stopped and reads nothing twice.

#[cfg(feature = "select")]
use alloc::sync::Arc;
use alloc::{boxed::Box, vec::Vec};

#[cfg(feature = "select")]
use super::recover::{Handed, Picking};
use super::{
    Doc, DocHandle, Kind, Unfinished,
    recover::{ClosersAhead, End, Expected, Growing, Log, Look, Recovered, Recovery, Shown, Text},
};
use crate::{
    AzaJsonParser, AzaJsonResource, AzaJsonSwitchableRepair as Repair, chars::CommentEnd,
    report::AzaJsonRepairKind, scalars::form::Think,
};

/// The words and brackets of a sentence or two begin fewer values than this before the real one.
const FEW: u8 = 4;

/// A byte-order mark says how the text is encoded; it is no part of it.
const BOM: &[u8] = b"\xEF\xBB\xBF";

/// The values that follow one a report is about.
#[derive(Default)]
pub(crate) struct Later {
    pub(crate) spans: Vec<core::ops::Range<usize>>,
    /// More follow than the caller wanted listed.
    pub(crate) unlisted: bool,
}

/// Where a value stands in the text: the part its document's offsets count from, and its own bytes.
#[derive(Clone, Default)]
#[cfg_attr(
    not(feature = "select"),
    expect(dead_code, reason = "only a selection asks where a value stands")
)]
pub(crate) struct RootPlace {
    pub(crate) source: core::ops::Range<usize>,
    pub(crate) extent: core::ops::Range<usize>,
    /// Which value of the input it is.
    pub(crate) index: usize,
    /// Where each of its values starts and ends, when the text may be gone (`Log::values`).
    #[cfg(feature = "select")]
    pub(crate) values: Option<Vec<(usize, usize)>>,
    /// Its text is JSON as it stands, and the document holds what it spells.
    #[cfg(feature = "select")]
    pub(crate) undamaged: bool,
}

impl RootPlace {
    pub(crate) fn of(root: &Recovered) -> Self {
        Self {
            source: root.source.clone(),
            extent: root.extent.clone(),
            index: root.log.index,
            #[cfg(feature = "select")]
            values: root.log.values().cloned(),
            #[cfg(feature = "select")]
            undamaged: false,
        }
    }

    /// A view after each token tells this anew, so the list it told before is written over.
    #[cfg(feature = "select")]
    fn values_stand(&mut self, values: Option<&Vec<(usize, usize)>>) {
        match values {
            Some(values) => self.values.get_or_insert_default().clone_from(values),
            None => self.values = None,
        }
    }
}

/// What reading on came to.
#[expect(
    clippy::large_enum_variant,
    reason = "one per value read, taken apart at once: boxing it would cost each value an allocation"
)]
pub(crate) enum Step {
    /// The caller's bound was met; the next call goes on from there.
    Paused,
    Root(Recovered),
    /// What stands at this offset is longer than the caller takes, and they want to fail.
    TooLong(usize, AzaJsonResource),
    /// A root filter turned a value down.
    Dropped,
    /// No value is left.
    End,
    /// Only what has yet to arrive can tell whether, or where, the next value ends. The state is as
    /// if this step had not been taken.
    Waits,
}

/// What stands before the next value came to.
enum Found {
    /// The value about to be read stands in the caller's slot.
    Value,
    /// Nothing starts here: look again from the cursor.
    Nothing,
    /// The text that tells has yet to arrive.
    Waits,
}

/// A value being read, and what was known before its first byte. It is about 1 KB, so within
/// [`Roots::next`] it stays in one slot and each step borrows it: moving it from step to step cost
/// a small damaged input about 300 instructions per value.
struct Reading<'t, 'p> {
    reader: Recovery<'t, 'p>,
    start: usize,
    /// Its first byte.
    first: u8,
    /// Nothing but it stands here, so it needs no mark of data.
    alone: bool,
    /// It is the first content of the open fence.
    fenced: bool,
    /// The text ends here for it: the next record starts there ([`Roots::records`]).
    to: Option<usize>,
    /// How far it got, when it waits for more text.
    waits: Option<End>,
}

pub(crate) struct Roots<'t, 'p> {
    text: Text<'t>,
    json: &'t [u8],
    options: &'p AzaJsonParser,
    at: usize,
    /// Where to pause, unless a value is read to its end.
    reach: usize,
    /// The cursor stands inside prose that holds no value up to there.
    prose: bool,
    /// How many values were begun: the next one is then unlikely to fill the whole input.
    tried: u8,
    /// Values handed over or turned down by the caller's filter.
    pub(crate) read: usize,
    /// Where the first content stands: a value there can fill the whole input.
    content: usize,
    /// Where a value may follow the last one, and whether a line break stands between them.
    next: Option<usize>,
    pub(crate) line_break: bool,
    /// Where the content of the open Markdown fence starts.
    fence: Option<usize>,
    /// The closers behind some place, once a value had to know: the ones after it go on from there.
    ahead: Option<Box<ClosersAhead>>,
    /// Repairs made between values. They belong to the value after them.
    between: Vec<(AzaJsonRepairKind, usize)>,
    /// The value the last step paused in. Boxed: a view after each token goes on with it, and moving
    /// it cost more than reading the token.
    reading: Option<Box<Reading<'t, 'p>>>,
    /// The whole text is a root the clean loop began to read.
    pub(crate) left: Option<Unfinished>,
    errors_left: usize,
    /// How many malformed places are charged to a value that was handed over.
    malformed: usize,
    /// The first object that lacks a key the caller requires, in case none has them all.
    /// Boxed: few callers require keys, and every read moves this state.
    pub(crate) lacking: Option<Box<Recovered>>,
    /// The value handed over last.
    pub(crate) place: RootPlace,
    done: bool,
    /// More input may follow the text (a stream): no answer may rest on where the text ends.
    pub(crate) open: bool,
    /// Why the text is read while more may follow.
    pub(crate) look: Look,
    /// The caller reads records, one to a line: a line that is an object on its own starts the next
    /// one, however the last one was cut. Elsewhere such a line may as well be text of an open
    /// string, which is what models write.
    pub(crate) records: bool,
    /// The text is a stream's, whose caller may bound what it holds.
    pub(crate) streams: bool,
    /// Each object or list is over at its closer, as a stream of values wants it: it is handed out
    /// there, an object with damaged structure when the next token shows that no member follows. Elsewhere a comma behind it makes it the first item of a list without brackets.
    pub(crate) apart: bool,
    /// The last byte of the text closes its outermost bracket, so a line may end there too.
    pub(crate) closes: bool,
    /// The rest of a word too long to be a value is passed over.
    passing: bool,
    /// The caller gets the text of the next value.
    pub(crate) spells: bool,
    /// The caller asks where each match stands.
    #[cfg(feature = "select")]
    pub(crate) places_matches: bool,
    /// What the caller gets of each value while it is read, what of that waits for them, and the
    /// next free number for a fragment.
    #[cfg(feature = "select")]
    pub(crate) picking: Option<Arc<Picking>>,
    /// Another reader handed out something of the value that is read next, so what it is stands.
    #[cfg(feature = "select")]
    pub(crate) given: super::recover::Left,
    /// It is not looked for yet ([`Self::hold_nothing`]).
    #[cfg(feature = "select")]
    unpicked: bool,
    #[cfg(feature = "select")]
    pub(crate) picked: Vec<Handed>,
    #[cfg(feature = "select")]
    pub(crate) next_id: usize,
}

/// Where the bracket stands behind `from` and layout.
pub(crate) fn opens_at(json: &[u8], from: usize) -> Option<usize> {
    let rest = json.get(from..)?;
    let at = rest
        .iter()
        .position(|b| !matches!(b, b' ' | b'\t' | b'\n' | b'\r'))?;
    matches!(rest[at], b'{' | b'[').then_some(from + at)
}

impl<'t, 'p> Roots<'t, 'p> {
    pub(crate) fn new(text: Text<'t>, options: &'p AzaJsonParser) -> Self {
        let json = text.bytes;
        let mut roots = Self {
            text,
            json,
            options,
            at: 0,
            reach: 0,
            prose: false,
            tried: 0,
            read: 0,
            content: 0,
            next: None,
            line_break: false,
            fence: None,
            ahead: None,
            between: Vec::new(),
            reading: None,
            left: None,
            errors_left: options.max_errors.get(),
            malformed: 0,
            lacking: None,
            place: RootPlace::default(),
            done: false,
            open: false,
            look: Look::Values,
            records: false,
            streams: false,
            apart: false,
            closes: false,
            passing: false,
            spells: false,
            #[cfg(feature = "select")]
            places_matches: options.locations && options.names_values(),
            #[cfg(feature = "select")]
            picking: None,
            #[cfg(feature = "select")]
            given: super::recover::Left::default(),
            #[cfg(feature = "select")]
            unpicked: false,
            #[cfg(feature = "select")]
            picked: Vec::new(),
            #[cfg(feature = "select")]
            next_id: 0,
        };
        if json.starts_with(BOM) {
            (roots.at, roots.content) = (BOM.len(), BOM.len());
            roots
                .between
                .push((AzaJsonRepairKind::Switchable(Repair::BomRemoved), 0));
        }
        roots
    }

    /// Goes on after `read` values that end before `at`, read by another reader.
    pub(crate) fn go_on(&mut self, at: usize, read: usize) {
        if read > 0 {
            self.reading = None;
            (self.at, self.read) = (at, read);
            (self.next, self.line_break) = (Some(at), false);
        }
    }

    /// Starts at `line`, which begins a value that others stand before, as the reader of the last of them
    /// would come there.
    #[cfg(feature = "std")]
    pub(crate) fn send_to(&mut self, line: usize) {
        // What stands at the start of the text belongs to its first value.
        self.between.clear();
        self.go_on(line - 1, 1);
    }

    /// Reads on over `text`, which holds the text read so far where it stood. In place, unlike
    /// [`Self::over`]: a stream does it for every token it is fed, and this state is large.
    pub(crate) fn lend(&mut self, text: Text<'t>, options: &'p AzaJsonParser) {
        (self.text, self.json, self.options) = (text, text.bytes, options);
        self.ahead = None;
        if let Some(reading) = &mut self.reading {
            let own = text.to(reading.to.unwrap_or(usize::MAX));
            reading.reader.lend(own.from(reading.start), options);
        }
    }

    /// The same read over the same input held elsewhere, or over none until it goes on.
    /// The state between two reads, which borrows nothing. The same allocation, so a stream moves none
    /// of it however often it is read.
    pub(crate) fn parked(mut self: Box<Self>) -> Box<Roots<'static, 'static>> {
        const NOTHING: &AzaJsonParser = &crate::options::DEFAULTS;
        (self.text, self.json, self.options) = (Text::EMPTY, &[], NOTHING);
        if let Some(reading) = &mut self.reading {
            reading.reader.lend(Text::EMPTY, NOTHING);
        }
        // SAFETY: the two types differ in lifetimes alone, so they share a layout. All that borrows
        // for `'t` or `'p` are the text and the options, here and in the reader, and each was just
        // replaced by a `'static` one.
        unsafe { Box::from_raw(Box::into_raw(self).cast()) }
    }

    pub(crate) fn over<'u, 'q>(self, text: Text<'u>, options: &'q AzaJsonParser) -> Roots<'u, 'q> {
        let Self {
            text: _,
            json: _,
            options: _,
            at,
            reach,
            prose,
            tried,
            read,
            content,
            next,
            line_break,
            fence,
            ahead,
            between,
            reading,
            left,
            errors_left,
            malformed,
            lacking,
            place,
            done,
            open,
            look,
            records,
            streams,
            apart,
            closes,
            passing,
            spells,
            #[cfg(feature = "select")]
            picking,
            #[cfg(feature = "select")]
            given,
            #[cfg(feature = "select")]
            unpicked,
            #[cfg(feature = "select")]
            picked,
            #[cfg(feature = "select")]
            next_id,
            #[cfg(feature = "select")]
            places_matches,
        } = self;
        Roots {
            #[cfg(feature = "select")]
            places_matches,
            text,
            json: text.bytes,
            options,
            at,
            reach,
            prose,
            tried,
            read,
            content,
            next,
            line_break,
            fence,
            ahead,
            between,
            left,
            reading: reading.map(|reading| {
                Box::new(Reading {
                    reader: reading.reader.over(
                        text.to(reading.to.unwrap_or(usize::MAX))
                            .from(reading.start),
                        options,
                    ),
                    start: reading.start,
                    first: reading.first,
                    alone: reading.alone,
                    fenced: reading.fenced,
                    to: reading.to,
                    waits: reading.waits,
                })
            }),
            errors_left,
            malformed,
            lacking,
            place,
            done,
            open,
            look,
            records,
            streams,
            apart,
            closes,
            passing,
            spells,
            #[cfg(feature = "select")]
            picking,
            #[cfg(feature = "select")]
            given,
            #[cfg(feature = "select")]
            unpicked,
            #[cfg(feature = "select")]
            picked,
            #[cfg(feature = "select")]
            next_id,
        }
    }

    /// Where reading goes on: nothing before the start of its line is looked at again.
    pub(crate) fn at(&self) -> usize {
        self.at
    }

    #[cfg(test)]
    pub(crate) fn kept_bytes(&self) -> usize {
        self.reading
            .as_ref()
            .map_or(0, |reading| reading.reader.kept_bytes())
    }

    /// Nothing more is read, whatever follows.
    pub(crate) fn is_done(&self) -> bool {
        self.done
    }

    /// How much of the text is read for good.
    pub(crate) fn settled_to(&self) -> usize {
        self.reached(Recovery::settled_to)
    }

    /// Up to where the next read starts: within a string it goes on from there.
    pub(crate) fn read_to(&self) -> usize {
        self.reached(Recovery::read_to)
    }

    fn reached(&self, within: impl Fn(&Recovery<'t, 'p>) -> usize) -> usize {
        self.reading.as_ref().map_or(self.at, |reading| {
            // A view took it too far, so it is read from its start.
            let forced = reading.reader.is_forced();
            reading.start + if forced { 0 } else { within(&reading.reader) }
        })
    }

    /// Whether what is read holds nothing to hand out, as far as it arrived. Once it may, the value
    /// being read is read again from its first byte, all of which is still held: noting where its
    /// values stand all along, for a key that may never come, would keep the clean loop off it.
    #[cfg(feature = "select")]
    pub(crate) fn hold_nothing(&mut self, unpicked: bool) {
        if self.reading.is_some() && !self.unpicked {
            return;
        }
        let begins = self.unpicked && !unpicked;
        self.unpicked = unpicked;
        if begins && let Some(reading) = self.reading.take() {
            let mut slot = None;
            let Reading {
                start,
                alone,
                fenced,
                to,
                ..
            } = *reading;
            self.start(&mut slot, start, alone, fenced, to);
            self.reading = slot.map(Box::new);
        }
    }

    /// See [`Recovery::flows`].
    #[cfg(feature = "select")]
    pub(crate) fn flows(&self) -> bool {
        self.reading
            .as_ref()
            .is_some_and(|reading| reading.reader.flows())
    }

    /// The next piece of the string being handed out ([`Recovery::flow`]).
    #[cfg(feature = "select")]
    pub(crate) fn flow(
        &mut self,
        text: &[u8],
        plain: usize,
        spelled: &mut Vec<u8>,
    ) -> Option<super::recover::Flowed> {
        let reading = self.reading.as_mut()?;
        let own = text.get(reading.start..)?;
        let flowed = reading.reader.flow(own, plain, spelled)?;
        Some(flowed.behind(reading.start))
    }

    /// Up to where in the text the string being handed out left.
    #[cfg(feature = "select")]
    pub(crate) fn given(&self) -> usize {
        self.reading.as_ref().map_or(0, |reading| {
            reading.start + reading.reader.given().unwrap_or(0)
        })
    }

    /// See [`Recovery::gave`].
    #[cfg(feature = "select")]
    pub(crate) fn gave(&mut self, to: usize) {
        if let Some(reading) = &mut self.reading {
            reading.reader.gave(to - reading.start);
        }
    }

    /// Goes on over text of the string being handed out that left ([`Recovery::pass_over`]). Up to
    /// where in the text; `None`: it has to be read.
    #[cfg(feature = "select")]
    pub(crate) fn pass_over(&mut self) -> Option<usize> {
        let reading = self.reading.as_mut().filter(|_| !self.done)?;
        let given = reading.reader.flows_to()?;
        let to = reading.start + given;
        let gone = reading.reader.pass_over();
        reading.start += gone;
        self.at = reading.start;
        (gone > 0).then_some(to)
    }

    /// Whether what is still arriving may be handed out, or was read and waits to be.
    #[cfg(feature = "select")]
    pub(crate) fn awaits_part(&self) -> bool {
        let reading = self.reading.as_ref();
        reading.is_some_and(|reading| reading.reader.awaits_part())
    }

    /// The value still arriving, as far as it is read.
    pub(crate) fn show(&mut self) -> Option<(Shown, RootPlace)> {
        let index = self.read;
        let reading = self.reading.as_mut()?;
        // Brackets within prose show nothing until something in them is data.
        let data = reading.alone
            || reading.fenced
            || reading.reader.started() && reading.reader.is_settled();
        if !data || !reading.reader.started() || reading.reader.is_prose() {
            return None;
        }
        // Without one the read stands where its caller's bound paused it.
        let end = reading.waits.take().unwrap_or(End::Paused);
        let extent = reading.reader.log.start..reading.start + reading.reader.passed();
        reading.reader.log.index = index;
        #[cfg_attr(
            not(feature = "select"),
            expect(unused_mut, reason = "nothing is selected")
        )]
        let mut shown = reading.reader.show(end);
        let source = shown.source.clone();
        #[cfg_attr(
            not(feature = "select"),
            expect(unused_mut, reason = "nothing is selected")
        )]
        let mut place = RootPlace {
            source,
            extent,
            index,
            #[cfg(feature = "select")]
            values: None,
            #[cfg(feature = "select")]
            undamaged: false,
        };
        #[cfg(feature = "select")]
        if self.places_matches && !self.hands_out() {
            self.place_shown(&mut shown, &mut place);
        }
        Some((shown, place))
    }

    /// See [`Recovery::settled_refusals`].
    pub(crate) fn settled_refusals(&self) -> bool {
        self.reading
            .as_ref()
            .is_some_and(|reading| reading.reader.settled_refusals())
    }

    /// See [`Recovery::lengthen`].
    pub(crate) fn lengthen(
        &mut self,
        text: &[u8],
        doc: &mut DocHandle,
        pending: &mut usize,
    ) -> bool {
        let Some(reading) = &mut self.reading else {
            return false;
        };
        let own = text.get(reading.start..).unwrap_or_default();
        reading.to.is_none()
            && reading.waits.is_none()
            && reading.reader.lengthen(own, doc, pending)
    }

    /// Where the bracket stands in `json` that begins the next value, when nothing but layout is in
    /// front of it and nothing that was read bears on it.
    pub(crate) fn next_begins(&self, json: &[u8]) -> Option<usize> {
        let open = self.reading.is_some() || self.left.is_some() || self.fence.is_some();
        let first = self.read == 0 && self.at <= self.content;
        if open || self.done || self.prose || !self.between.is_empty() {
            return None;
        }
        (first || self.next == Some(self.at)).then(|| opens_at(json, self.at))?
    }

    /// See [`Recovery::hand_over`]. A value that is undamaged and follows the one before it directly is
    /// one [`Self::next_begins`] would have found: `Growing` may end it.
    /// `acted`: the settings leave out or move a part of it (`Recovery::hand_over_acted`).
    pub(crate) fn hand_over(&mut self, doc: &mut DocHandle, acted: bool) -> Option<Growing> {
        let around = self.left.is_some() || self.fence.is_some() || self.done || self.prose;
        let placed = !around && self.between.is_empty();
        let reading = self.reading.as_mut()?;
        if reading.to.is_some() || reading.waits.is_some() {
            return None;
        }
        let mut growing = if acted {
            let (growing, shown) = reading.reader.hand_over_acted()?;
            *doc = crate::yy::DocHandle::new(shown);
            growing
        } else {
            reading.reader.hand_over(doc)?
        };
        growing.start = reading.start;
        let follows = self
            .next
            .map_or(self.read == 0, |next| next <= reading.start);
        growing.ends_here = self.apart
            && placed
            && follows
            && matches!(reading.first, b'{' | b'[')
            && reading.reader.undamaged();
        Some(growing)
    }

    /// See [`Recovery::take_back`].
    pub(crate) fn take_back(&mut self, doc: &DocHandle, growing: Growing) {
        if let Some(reading) = &mut self.reading {
            reading.reader.take_back(doc, growing);
        }
    }

    /// Has `place` tell where each value stands that `shown` holds once the caller's settings are
    /// applied to it. The value still arriving keeps what they leave out, as the read goes on over it.
    #[cfg(feature = "select")]
    fn place_shown(&self, shown: &mut Shown, place: &mut RootPlace) {
        let options = self.options;
        if options.skips_nothing() && !shown.doc.meets_key_policy(options) {
            place.values_stand(shown.log.values());
            return;
        }
        let mut doc = Doc::clone(&shown.doc);
        if doc.meets_key_policy(options) {
            let settled = doc.settled(options);
            shown.log.values_moved(settled.moved());
            doc.vals = settled.vals;
        }
        place.values_stand(shown.log.values());
        options.place_unskipped(&doc, self.json, place);
    }

    /// Tells `each` place in the text a caller may still be told of, and whether as a refusal.
    pub(crate) fn places(&mut self, options: &AzaJsonParser, each: &mut impl FnMut(usize, bool)) {
        for &(_, at) in &self.between {
            each(at, true);
        }
        if let Some(root) = &mut self.lacking {
            each(root.extent.start, false);
            each(root.extent.end, false);
            root.log.places(|at, refused| each(*at, refused));
        }
        if let Some(reading) = &mut self.reading {
            reading.reader.places(options, each);
        }
    }

    /// The caller drops the first `bytes` of the text, all of them before [`Self::at`], with
    /// `malformed` bad places in them.
    pub(crate) fn release(&mut self, bytes: usize, malformed: usize) {
        self.malformed -= malformed.min(self.malformed);
        if let Some(reading) = &mut self.reading {
            reading.start = reading.start.saturating_sub(bytes);
            reading.reader.release(bytes, malformed);
        }
        for at in [&mut self.at, &mut self.content] {
            *at = at.saturating_sub(bytes);
        }
        for at in [&mut self.next, &mut self.fence].into_iter().flatten() {
            *at = at.saturating_sub(bytes);
        }
        for (_, at) in &mut self.between {
            *at = at.wrapping_sub(bytes);
        }
        if let Some(root) = &mut self.lacking {
            root.extent.start = root.extent.start.wrapping_sub(bytes);
            root.extent.end = root.extent.end.wrapping_sub(bytes);
            root.log.places(|at, _| *at = at.wrapping_sub(bytes));
        }
    }

    /// Lets the read go on for `bytes` more.
    pub(crate) fn allow(&mut self, bytes: usize) {
        self.reach = self.allowed().saturating_add(bytes);
    }

    /// Up to where a read may go already.
    fn allowed(&self) -> usize {
        let at = self
            .reading
            .as_ref()
            .map_or(self.at, |reading| reading.start + reading.reader.passed());
        self.reach.max(at)
    }

    /// How much to [`Self::allow`] so that the read goes as far as `to`.
    #[cfg(feature = "std")]
    pub(crate) fn short_of(&self, to: usize) -> usize {
        to.saturating_sub(self.allowed())
    }

    /// Whether a reader sent to `line` ([`Self::send_to`]) reads what this one would from there on: this
    /// one arrived there behind a value, and nothing it met before bears on what comes. What the caller counts over all values is not asked for.
    #[cfg(feature = "std")]
    pub(crate) fn rests_at(&self, line: usize) -> bool {
        let settled = self.read > 0
            && !(self.done || self.prose)
            && self.between.is_empty()
            && self.fence.is_none();
        settled
            && match &self.reading {
                None => {
                    let between = self.json.get(self.at..line);
                    self.follows_a_value()
                        && between.is_some_and(|b| b.iter().all(u8::is_ascii_whitespace))
                }
                // It began to read there, as the other one will.
                Some(reading) => reading.start == line && reading.alone,
            }
    }

    /// Whether another reader may take the next line: this one stands neither in a value nor behind
    /// something met on the way to one.
    pub(crate) fn takes_line(&self) -> bool {
        let begins = self.read == 0 && self.at <= self.content;
        !(self.reading.is_some() || self.done || self.prose)
            && self.between.is_empty()
            && (begins || self.follows_a_value())
    }

    /// The same where this one began to read that line: what it read is dropped ([`Self::go_on`]).
    pub(crate) fn gives_line(&self) -> bool {
        !(self.done || self.prose) && self.between.is_empty() && self.starts_a_line()
    }

    /// Whether only white space stands between the last value and where the next one may start, which
    /// is known already where that told that the last one is data ([`Self::stands_alone`]).
    fn follows_a_value(&self) -> bool {
        self.next.is_some_and(|next| {
            let between = self.json.get(self.at..next);
            next == self.at || between.is_some_and(|b| b.iter().all(u8::is_ascii_whitespace))
        })
    }

    /// Whether the next value starts a line, as far as the text before the cursor tells.
    pub(crate) fn starts_a_line(&self) -> bool {
        self.read == 0 || self.line_break && self.next == Some(self.at)
    }

    /// The whole lines another reader may take on from here, as far as this read may go; none in
    /// the middle of a value or of a line, or after something met on the way to one.
    pub(crate) fn lines(&self) -> Option<(usize, usize)> {
        if !self.takes_line() {
            return None;
        }
        let rest = self.json.get(self.at..self.reach.min(self.json.len()))?;
        let to = if self.reach >= self.json.len() && (!self.open || self.closes) {
            rest.len()
        } else if let Some(line) = crate::parse::last_newline(rest) {
            line + 1
        } else if self.apart
            && self.next == Some(self.at)
            && (rest.starts_with(b",") || self.line_break && matches!(rest, [b'{' | b'[', ..]))
        {
            // The next of a list whose bracket is missing or closed too early, all on one line. Its
            // comma may be passed already (`Self::judge`).
            rest.len()
        } else {
            return None;
        };
        // The break behind the last value alone is no line.
        let begins = rest[..to].iter().any(|b| !b.is_ascii_whitespace());
        begins.then_some((self.at, self.at + to))
    }

    /// The next value the caller accepts, or refuses with its reason, read as far as `allow` lets.
    pub(crate) fn next(&mut self) -> Step {
        let reach = self.reach;
        // One that paused stays where it is, one begun here is moved only if it pauses.
        let (mut slot, mut paused) = (None, self.reading.take());
        loop {
            if slot.is_none() && paused.is_none() {
                if self.done {
                    return Step::End;
                }
                if self.at >= reach && self.at < self.json.len() {
                    return Step::Paused;
                }
                match self.find(&mut slot) {
                    Found::Value => {}
                    Found::Nothing if self.done => return Step::End,
                    Found::Nothing => continue,
                    Found::Waits => return Step::Waits,
                }
            }
            let Some(reading) = paused.as_deref_mut().or(slot.as_mut()) else {
                continue;
            };
            // `{` and then a fence that holds JSON: the bracket was no value.
            if self.read == 0 && reading.start == self.content && reading.to.is_none() {
                match self.fences_json(reading.start) {
                    Some(false) => {}
                    Some(true) => {
                        self.at = reading.start;
                        (slot, paused) = (None, None);
                        continue;
                    }
                    None => {
                        self.at = reading.start;
                        self.reading = paused.or_else(|| slot.map(Box::new));
                        return Step::Waits;
                    }
                }
            }
            let (undone, gone) = reading.reader.resume(self.open, self.look);
            let stays = !undone;
            reading.start += gone;
            if self.streams && undone && reading.reader.json_len() > self.options.unpressed() {
                reading.reader.bound(self.options.max_retained.get());
            }
            reading.reader.reach = reach.saturating_sub(reading.start);
            let end = if let Some(end) = reading.waits.take().filter(|_| stays) {
                Some(end)
            } else if reading.reader.started() {
                Some(reading.reader.members())
            } else {
                reading.reader.root(reading.alone)
            };
            match end {
                Some(End::Paused) => {
                    #[cfg(feature = "select")]
                    reading.reader.take_picked(&mut self.picked);
                    self.reading = paused.or_else(|| slot.map(Box::new));
                    return Step::Paused;
                }
                Some(end) if self.waits(reading, end) => {
                    if reading.reader.undecided() > self.max_carry() {
                        let at = reading.reader.settled_to();
                        reading.reader.stop_at(AzaJsonResource::Buffer, at);
                        if let Some(step) = self.judge(reading, End::Stopped) {
                            return step;
                        }
                        (slot, paused) = (None, None);
                        continue;
                    }
                    reading.waits = Some(end);
                    #[cfg(feature = "select")]
                    if !self.unpicked && self.hands_out() {
                        reading.reader.take_picked(&mut self.picked);
                        // A view still wants what the text ends in.
                        if self.look == Look::Values {
                            reading.start += reading.reader.rest();
                        }
                    }
                    self.at = reading.start;
                    self.reading = paused.or_else(|| slot.map(Box::new));
                    return Step::Waits;
                }
                // A view took it further than what had arrived could settle.
                Some(_) if reading.reader.is_forced() => {
                    self.look = Look::Values;
                    let again = (reading.start, reading.alone, reading.fenced, reading.to);
                    paused = None;
                    self.start(&mut slot, again.0, again.1, again.2, again.3);
                }
                Some(end) => {
                    if let Some(next) = self.next_record(reading) {
                        let again = (reading.start, reading.alone, reading.fenced);
                        paused = None;
                        self.start(&mut slot, again.0, again.1, again.2, next);
                        continue;
                    }
                    match self.judge(reading, end) {
                        Some(Step::Waits) => {
                            reading.waits = Some(end);
                            self.reading = paused.or_else(|| slot.map(Box::new));
                            return Step::Waits;
                        }
                        Some(step) => return step,
                        None => (slot, paused) = (None, None),
                    }
                }
                // A word cut by the edge of the text may be a value yet: `t`, `-`, `0x`.
                None if self.open
                    && (word_arrives(&self.json[reading.start..])
                        || reading.reader.text_arrives()) =>
                {
                    self.at = reading.start;
                    let rest = &self.json[reading.start..];
                    // The layout behind it is no part of it.
                    let word = rest.iter().position(ends_word).unwrap_or(rest.len());
                    let scalar = word > self.options.max_scalar.get();
                    if !scalar && rest.len() <= self.max_carry() {
                        return Step::Waits;
                    }
                    if self.options.fail_fast {
                        self.done = true;
                        let resource = if scalar {
                            AzaJsonResource::Scalar
                        } else {
                            AzaJsonResource::Buffer
                        };
                        return Step::TooLong(reading.start, resource);
                    }
                    self.between
                        .push((AzaJsonRepairKind::ScalarCut, reading.start));
                    self.passing = true;
                    (slot, paused) = (None, None);
                }
                None => {
                    self.at = reading.start + 1;
                    (slot, paused) = (None, None);
                }
            }
        }
    }

    /// Steps over what stands before the next value, which goes into `slot`.
    fn find(&mut self, slot: &mut Option<Reading<'t, 'p>>) -> Found {
        let json = self.json;
        if self.passing {
            let rest = &json[self.at..];
            let end = rest.iter().position(ends_word);
            self.at += end.unwrap_or(rest.len());
            self.passing = end.is_none() && self.open;
            if self.passing {
                return Found::Waits;
            }
        }
        // The comma that arrives after a value judged alone was handed over ([`Self::judge`]).
        let listed = self.judges_each() && self.next == Some(self.at);
        if listed && !self.line_break && json.get(self.at) == Some(&b',') {
            self.at += 1;
            (self.next, self.line_break) = (Some(self.at), true);
        }
        let from = self.at;
        if core::mem::take(&mut self.prose) {
            return self.past_prose(from, slot);
        }
        let noted = self.between.len();
        self.at = self.skip_layout(from, true);
        // A comment may not have ended, nor its `/*` arrived whole.
        if self.open && self.runs_out(self.at) {
            self.at = from;
            self.between.truncate(noted);
            return Found::Waits;
        }
        if self.read == 0 && from <= self.content {
            self.content = self.at;
        }
        if self.next.is_some_and(|next| from <= next && self.at > next) {
            self.line_break |= breaks(&json[from..self.at]);
            self.next = Some(self.at);
        }
        let Some(&byte) = json.get(self.at) else {
            self.done = true;
            return Found::Nothing;
        };
        if byte == b'`' && self.starts_line(self.at) {
            if self.fence_arrives() {
                return Found::Waits;
            }
            self.read_fence();
            return Found::Nothing;
        }
        if byte == b'<' {
            let get = |i: usize| json.get(i).map(|&b| u32::from(b));
            match crate::scalars::form::think_block(get, self.at, self.at, !self.open) {
                // The answer after a reasoning block opens the document.
                Think::Skip(next) => {
                    self.at = next;
                    self.content = self.content.max(next);
                    return Found::Nothing;
                }
                Think::Inside(open) => {
                    self.at = open;
                    return Found::Nothing;
                }
                Think::Wait { .. } => return Found::Waits,
                Think::No => {}
            }
        }
        let start = self.at;
        let opens = self.read == 0 && start == self.content;
        // Brackets drawn around a whole fenced block hold nothing of their own.
        if opens && self.fences_json(start) == Some(true) {
            self.at += 1;
            self.read_fence();
            return Found::Nothing;
        }
        let fenced = self
            .fence
            .is_some_and(|content| json[content..start].iter().all(u8::is_ascii_whitespace));
        // After another value one must be spelled as JSON spells it: the `then` in `{"a":1}` and a
        // new line with `then` is the sentence going on.
        let alone = opens
            || fenced
            || self.line_break
                && self.next == Some(start)
                && match self.value_at(start) {
                    Some(value) => value,
                    None => return Found::Waits,
                };
        if !alone && !matches!(byte, b'{' | b'[') {
            return self.past_prose(start + 1, slot);
        }
        self.start(slot, start, alone, fenced, None);
        Found::Value
    }

    /// Where the next record starts within what was read as one ([`Self::records`]). Only a value
    /// over several lines is looked at, so whole records cost nothing.
    #[expect(
        clippy::option_option,
        reason = "the inner one is where the text ends, if it does"
    )]
    fn next_record(&self, reading: &Reading<'_, '_>) -> Option<Option<usize>> {
        let (start, to) = (reading.start, reading.start + reading.reader.passed());
        if !self.records || reading.to.is_some() || self.json[start] != b'{' {
            return None;
        }
        let mut at = start;
        loop {
            // Asked at every pause of a long record, from its start.
            at += partial_json_repair_kernels::find(&self.json[at..to], b"\n") + 1;
            if at > to {
                return None;
            }
            let line = self.json[at..].split(|&b| b == b'\n').next()?;
            // A member's value or a list's item may stand on a line of its own.
            let before = self.json[start..at].trim_ascii_end().last();
            if line.starts_with(b"{")
                && !matches!(before, Some(b':' | b',' | b'[' | b'{'))
                && super::recover::is_json(line.trim_ascii_end(), self.options.max_depth.get())
            {
                return Some(Some(at));
            }
        }
    }

    /// Looks from `from` on for what may be a value within prose, or for a fence.
    fn past_prose(&mut self, from: usize, slot: &mut Option<Reading<'t, 'p>>) -> Found {
        let json = self.json;
        let to = self.reach.min(json.len()).max(from.min(json.len()));
        let mut at = from;
        loop {
            at += opener(json.get(at..to).unwrap_or_default());
            match json.get(at) {
                None if self.open => {
                    (self.at, self.prose) = (at, true);
                    return Found::Waits;
                }
                None => {
                    self.done = true;
                    return Found::Nothing;
                }
                // The caller's bound was met.
                Some(_) if at >= to => {
                    (self.at, self.prose) = (at, true);
                    return Found::Nothing;
                }
                Some(b'`') if !self.starts_line(at) => at += 1,
                Some(&byte) => {
                    self.at = at;
                    return if byte == b'`' {
                        Found::Nothing
                    } else {
                        self.start(slot, at, false, false, None);
                        Found::Value
                    };
                }
            }
        }
    }

    /// Begins to read the value at `start` in `slot`, where it stays: its state is large, and each
    /// move of it costs as much as a short value.
    fn start<'s>(
        &mut self,
        slot: &'s mut Option<Reading<'t, 'p>>,
        start: usize,
        alone: bool,
        fenced: bool,
        to: Option<usize>,
    ) -> &'s mut Reading<'t, 'p> {
        let log = Log {
            origin: start,
            start,
            ..Log::default()
        };
        let first = self.read == 0 && self.next.is_none();
        let expected = if first && self.tried == 0 && self.content <= start {
            Expected::WholeText
        } else if first && self.tried < FEW {
            Expected::Behind
        } else {
            Expected::OneOfMany
        };
        self.tried = self.tried.saturating_add(1);
        let reader = Recovery::new(
            self.text.to(to.unwrap_or(usize::MAX)).from(start),
            self.options,
            log,
            self.errors_left,
            self.reach.saturating_sub(start),
            expected,
            // What the reader of clean input read is not cleaned, and it says nothing of the raw
            // control characters a strict caller is told of.
            self.left.take().filter(|left| {
                start == 0
                    && to.is_none()
                    && !self.options.may_change_text(self.text.bytes)
                    && (self.options.repair_broken || !left.doc.holds_raw_control(self.text.bytes))
            }),
        );
        let reading = slot.insert(Reading {
            reader,
            start,
            first: self.json[start],
            alone,
            fenced,
            to,
            waits: None,
        });
        let reader = &mut reading.reader;
        reader.fenced = fenced;
        reader.apart = self.apart;
        // The text has to be the same up to its end.
        if let Some(mut ahead) = self.ahead.take_if(|_| to.is_none()) {
            ahead.go_on(self.json, start);
            reader.ahead = ahead.within(start);
        }
        if self.spells {
            reader.kept = Some(Box::default());
        }
        let room = self.options.max_retained.get();
        let told = crate::yy::recover::tells_keys(self.options);
        if self.streams
            && (told && room != usize::MAX || reader.json_len() > self.options.unpressed())
        {
            reader.bound(room);
        }
        for &(kind, at) in &self.between {
            reader.note_before(kind, at);
        }
        reader.list_malformed_from(self.malformed);
        if self.open {
            reader.go_live();
        }
        #[cfg(feature = "select")]
        if let Some(picking) = self.picking.as_ref().filter(|_| !self.unpicked) {
            reader.log.index = self.read;
            reader.pick(Arc::clone(picking), self.next_id, self.given);
        }
        reading
    }

    /// How much undecided text the caller lets a stream hold.
    fn max_carry(&self) -> usize {
        if self.streams {
            self.options.max_buffer.get()
        } else {
            usize::MAX
        }
    }

    /// Whether a value was read to its closer and waits only for what tells that it is data.
    pub(crate) fn holds_closed(&self) -> bool {
        self.reading
            .as_ref()
            .is_some_and(|reading| matches!(reading.waits, Some(End::Closed(_))))
    }

    /// Decides whether the value that was read is data. `None`: it is prose, or the caller's filter
    /// turned it down. `Step::Waits`: what tells has yet to arrive, so the reading is still needed.
    fn judge(&mut self, reading: &mut Reading<'t, 'p>, end: End) -> Option<Step> {
        let &mut Reading {
            ref mut reader,
            start,
            first,
            alone,
            fenced,
            to: cut_at,
            waits: _,
        } = reading;
        if let Some(ahead) = reader.ahead.take().filter(|_| cut_at.is_none()) {
            self.ahead = Some(ahead.behind(start));
        }
        let to = start + reader.passed();
        let container = matches!(first, b'{' | b'[');
        let bare = !container && !matches!(first, b'"' | b'\'' | b'`' | b'\\' | b'&' | 0xE2);
        if bare && to - start > self.options.max_scalar.get() {
            // Part of a number is another number, so it goes whole.
            if self.options.fail_fast {
                self.done = true;
                return Some(Step::TooLong(start, AzaJsonResource::Scalar));
            }
            self.between.push((AzaJsonRepairKind::ScalarCut, start));
            self.at = to;
            return None;
        }
        if reader.root_overflows() {
            if self.options.fail_fast {
                self.done = true;
                return Some(Step::TooLong(start, AzaJsonResource::Retained));
            }
            self.between.push((AzaJsonRepairKind::RetainedCut, start));
            self.at = to;
            return None;
        }
        // A word is only looked past: `callback({"a":1})` has a value in it.
        let word = bare && !reader.stand.spelled;
        self.at = if word { start + 1 } else { to.max(start + 1) };
        let whole = matches!(end, End::Cut { .. } | End::Stopped | End::Paused);
        // Text around brackets is no value; what they hold may be: `callback({"a":1})`.
        let around = word
            && self.json[start..to]
                .iter()
                .any(|b| matches!(b, b'{' | b'['));
        let accepted = !(reader.is_prose() || around)
            && (reader.is_settled() && container
                || fenced && container
                || alone
                    && (whole
                        || match self.stands_alone(reader, to, first) {
                            Some(alone) => alone,
                            None => {
                                self.at = start;
                                return Some(Step::Waits);
                            }
                        })
                || container
                    && !whole
                    && self.call_opens_before(start)
                    && matches!(
                        self.json[to..].trim_ascii_start().first(),
                        None | Some(b')')
                    ));
        if !accepted {
            // Nor is a quoted part of a sentence, and what it holds may be:
            // `"see {"a":1} here" and more`.
            let holds = |b: &u8| matches!(b, b'{' | b'[');
            // Doubled braces, as a prompt template spells one: `{{"a":1}}`.
            let doubled = self.json[start..to].starts_with(b"{{");
            if doubled || !container && self.json[start..to].iter().any(holds) {
                self.at = start + 1;
            }
            return None;
        }
        self.between.clear();
        self.at = to;
        let mut root = reader.finish(end);
        root.log.index = self.read;
        self.take_rest(&mut root);
        self.malformed = root.log.malformed;
        self.errors_left = self.errors_left.saturating_sub(root.log.refused);
        self.done = root.log.stopped || self.errors_left == 0;
        self.read += 1;
        if self.next.is_none_or(|next| next < to) {
            (self.next, self.line_break) = (Some(to), false);
        }
        // A filter judges each value of `{..},{..}` alone, so the comma between them is no prose.
        if (self.options.filters_roots() || container && self.apart)
            && self.json.get(self.at) == Some(&b',')
        {
            self.at += 1;
            (self.next, self.line_break) = (Some(self.at), true);
        }
        // Malformed bytes that a report lists refuse nothing.
        if !root.accepted && !root.log.decided {
            let object = root.doc.kind(Doc::ROOT) == Kind::Object;
            if object && self.lacking.is_none() {
                self.lacking = Some(Box::new(root));
            }
            // Nothing of it left yet (`Recovery::take_picked`), so nothing has to be taken back.
            #[cfg(feature = "select")]
            self.picked.clear();
            // The reader of clean lines may take the next one.
            return Some(Step::Dropped);
        }
        self.place = self.place_of(&root);
        Some(Step::Root(root))
    }

    /// Whether what has yet to arrive could change what was read of the value.
    fn waits(&mut self, reading: &Reading<'_, '_>, end: End) -> bool {
        let to = reading.start + reading.reader.passed();
        self.open
            && reading.to.is_none()
            && (self.may_go_on(&reading.reader, to, end)
            // A filter can decide at the closer only after we know this
            // is data. In prose, an unfinished call still needs its ')'.
            || !reading.alone && !reading.fenced && matches!(end, End::Closed(_))
                && matches!(reading.first, b'{' | b'[') && self.call_opens_before(reading.start)
                && self.json[to..].trim_ascii_start().is_empty()
                && !reading.reader.is_settled())
    }

    fn may_go_on(&mut self, reader: &Recovery<'_, '_>, to: usize, end: End) -> bool {
        let json = self.json;
        if matches!(end, End::Cut { .. }) {
            return true;
        }
        // The caller's limit ends the read, unless more text could still take back what met it.
        if matches!(end, End::Stopped) {
            return !reader.stop_stands();
        }
        if reader.looked_past_the_text() {
            // A quote or closer still to come may read it another way, up to where the next value
            // starts a line of its own, or the fence around it closes.
            let next = self.skip_layout(to, false);
            let ticks = json.get(next) == Some(&b'`');
            return self.runs_out(next)
                || !breaks(&json[to..next])
                || !ticks && self.value_at(next) != Some(true);
        }
        // The next token tells whether a member follows.
        if reader.ends_apart() && !reader.may_have_closed_early() {
            return false;
        }
        let container = matches!(json[to - 1], b'}' | b']');
        // A comma right after it may join it with the next value or member.
        if json.get(to) == Some(&b',') {
            let units = crate::scalars::form::byte_units(&json[to..]);
            let next = self.skip_layout(to + 1, false);
            return self.runs_out(next)
                // Each value of a filtered list is judged alone.
                || !self.options.filters_roots() && self.value_at(next).is_none()
                || crate::scalars::form::early_brace(units, false).is_none();
        }
        // Each value of a filtered list is judged alone, and [`Self::find`] steps over its comma.
        if container && self.options.filters_roots() {
            return false;
        }
        let next = self.skip_layout(to, false);
        // Any byte after its closer settles a value.
        self.runs_out(next) && (next == to || !container)
    }

    /// Whether a comma may part two values instead of joining them into a list.
    fn judges_each(&self) -> bool {
        self.apart || self.options.filters_roots()
    }

    /// Whether the text ends at `at`, or in what may become a comment.
    fn runs_out(&self, at: usize) -> bool {
        matches!(self.json.get(at..), None | Some([] | [b'/']))
    }

    /// Whether only closers, layout and values follow the value that ends at `to`. `None`: the text
    /// that tells has yet to arrive.
    fn stands_alone(&mut self, reader: &Recovery<'_, '_>, to: usize, first: u8) -> Option<bool> {
        let json = self.json;
        let mut at = to;
        // Each value of a filtered list is judged alone.
        let mut broke = self.options.filters_roots() && json.get(at) == Some(&b',');
        at += usize::from(broke);
        loop {
            let from = at;
            at = self.skip_layout(at, false);
            broke |= breaks(&json[from..at]);
            if self.open && self.runs_out(at) {
                return None;
            }
            match json.get(at) {
                Some(b'}' | b']') => at += 1,
                // A separator with nothing after it leaves the value alone.
                Some(b',') if json[at + 1..].trim_ascii().is_empty() => {
                    return (!self.open).then_some(true);
                }
                None => return Some(true),
                _ => break,
            }
        }
        if self.fence.is_some() && json[at] == b'`' && self.starts_line(at) {
            if self.open && b"```".starts_with(&json[at..]) {
                return None;
            }
            if json[at..].starts_with(b"```") {
                return Some(true);
            }
        }
        if broke && reader.stand.spelled && self.value_at(at)? {
            (self.next, self.line_break) = (Some(at), true);
            return Some(true);
        }
        // Quotes mark a string as data where it ends its line.
        Some(broke && first == b'"')
    }

    /// A name and `(` can introduce a value in prose, as in `callback([1])`.
    fn call_opens_before(&self, start: usize) -> bool {
        let before = self.json[..start].trim_ascii_end().strip_suffix(b"(");
        before
            .and_then(|before| before.trim_ascii_end().last())
            .is_some_and(|&b| b.is_ascii_alphanumeric() || matches!(b, b'_' | b'$'))
    }

    /// Whether a value JSON spells stands at `at`. `None`: the text that tells has yet to arrive.
    fn value_at(&self, at: usize) -> Option<bool> {
        let get = |i: usize| self.json.get(i).map(|&b| u32::from(b));
        crate::yy::recover::value_starts(get, at, !self.open, crate::yy::recover::literal_words())
    }

    /// Past white space and comments from `at`. `note`: they stand before the next value.
    fn skip_layout(&mut self, mut at: usize, note: bool) -> usize {
        let json = self.json;
        while let Some(&byte) = json.get(at) {
            let (end, kind) = match byte {
                b' ' | b'\t' | b'\n' | b'\r' => {
                    at += 1;
                    continue;
                }
                b'/' => {
                    let Some(&kind @ (b'/' | b'*')) = json.get(at + 1) else {
                        break;
                    };
                    let (CommentEnd::Closed(end) | CommentEnd::Open(end)) =
                        crate::chars::comment_end(json, kind, at + 2);
                    (end, Repair::CommentRemoved)
                }
                0x21..=0x7e => break,
                _ => match crate::chars::extra_whitespace_len(&json[at..]) {
                    0 => break,
                    n => (at + n, Repair::NonJsonWhitespace),
                },
            };
            if note {
                self.between.push((AzaJsonRepairKind::Switchable(kind), at));
            }
            at = end;
        }
        at
    }

    /// Whether only spaces and tabs stand between the start of the line and `at`.
    fn starts_line(&self, at: usize) -> bool {
        let before = &self.json[..at];
        let before = before
            .strip_prefix(BOM)
            .unwrap_or(before)
            .iter()
            .rev()
            .find(|b| !matches!(b, b' ' | b'\t'));
        matches!(before, None | Some(b'\n'))
    }

    /// Whether a bracket at `at` stands right before a fenced block that holds an object or list.
    /// `None`: the text that tells has yet to arrive.
    fn fences_json(&self, at: usize) -> Option<bool> {
        let [b'{' | b'[', rest @ ..] = &self.json[at..] else {
            return Some(false);
        };
        let Some(block) = rest.strip_prefix(b"```") else {
            let begun = self.open && !rest.is_empty() && b"```".starts_with(rest);
            return (!begun).then_some(false);
        };
        let name = block
            .iter()
            .take_while(|&&b| crate::chars::is_info_char(u32::from(b)))
            .count();
        match block[name..].trim_ascii_start().first() {
            None => (!self.open).then_some(false),
            Some(byte) => Some(matches!(byte, b'{' | b'[')),
        }
    }

    /// How many backticks stand at the cursor, and how long the language's name behind three is.
    fn fence_at(&self) -> (usize, usize) {
        let rest = &self.json[self.at..];
        let ticks = rest.iter().take_while(|&&b| b == b'`').count();
        let name = rest[ticks..]
            .iter()
            .take_while(|&&b| ticks >= 3 && crate::chars::is_info_char(u32::from(b)))
            .count();
        (ticks, name)
    }

    /// Whether the backticks at the cursor or the name behind them may go on in text to come. The
    /// first byte behind them settles both.
    fn fence_arrives(&self) -> bool {
        let (ticks, name) = self.fence_at();
        self.open && self.at + ticks + name == self.json.len()
    }

    /// Reads the backticks at the cursor, which start a line: three open or close a block, with the
    /// language's name after them; fewer are prose.
    fn read_fence(&mut self) {
        let (ticks, name) = self.fence_at();
        self.at += ticks + name;
        if ticks < 3 {
            return;
        }
        if self.json.get(self.at) == Some(&b'\n') {
            self.at += 1;
        }
        self.fence = match self.fence {
            Some(_) => None,
            None => Some(self.at),
        };
    }

    /// Stops here: what was read of the value in hand, when it is data or may still be.
    pub(crate) fn cancel(&mut self) -> Option<Recovered> {
        self.done = true;
        let mut reader = self.reading.take()?.reader;
        reader.log.index = self.read;
        let end = reader.end_in_string().unwrap_or(End::Paused);
        let mut root = reader.started().then(|| reader.finish(end))?;
        self.take_rest(&mut root);
        self.place = self.place_of(&root);
        Some(root)
    }

    /// Stops here like [`Self::cancel`], with the token the text ends in as far as it goes.
    #[cfg(feature = "select")]
    pub(crate) fn stop(&mut self) -> Option<Recovered> {
        let reading = self.reading.as_mut()?;
        let end = reading.waits.take().unwrap_or(End::Paused);
        if matches!(end, End::Paused) {
            return self.cancel();
        }
        let mut reader = self.reading.take()?.reader;
        if !reader.started() || reader.is_prose() {
            return None;
        }
        reader.log.index = self.read;
        let mut root = reader.finish(end);
        self.take_rest(&mut root);
        self.place = self.place_of(&root);
        Some(root)
    }

    /// Whether each match leaves with its place while its root is read: the end of the root has none
    /// to place, and its text may be gone.
    #[cfg(feature = "select")]
    fn hands_out(&self) -> bool {
        let picking = self.picking.as_ref();
        picking.is_some_and(|picking| picking.hands_out())
    }

    /// Where `root` stands. What the caller skips is found in it only now: a match that ends in a
    /// skipped member ends with that member's text.
    pub(crate) fn place_of(&self, root: &Recovered) -> RootPlace {
        #[cfg_attr(
            not(feature = "select"),
            expect(unused_mut, reason = "nothing is selected")
        )]
        let mut place = RootPlace::of(root);
        #[cfg(feature = "select")]
        if self.places_matches && !self.hands_out() {
            self.options
                .place_unskipped(&root.doc, self.json, &mut place);
        }
        place
    }

    /// Takes what the caller gets of `root` beside the value itself.
    #[cfg_attr(
        not(feature = "select"),
        expect(clippy::unused_self, reason = "nothing is selected")
    )]
    fn take_rest(&mut self, root: &mut Recovered) {
        #[cfg(feature = "select")]
        if let Some(picks) = &mut root.picks {
            self.next_id = picks.next_id;
            super::recover::hand_on(&mut picks.out, &mut self.picked);
        }
        #[cfg(not(feature = "select"))]
        let _ = root;
    }
}

/// Where the first byte stands that may open a value or a fence within prose, else the length.
fn opener(bytes: &[u8]) -> usize {
    let opens = |byte: u8| matches!(byte, b'{' | b'[' | b'`');
    // A whole block is one vector test each; prose is long and brackets in it are rare.
    let (blocks, rest) = bytes.as_chunks::<64>();
    let at = blocks
        .iter()
        .position(|block| block.iter().fold(false, |met, &byte| met | opens(byte)))
        .map_or(bytes.len() - rest.len(), |block| block * 64);
    at + bytes[at..]
        .iter()
        .position(|&byte| opens(byte))
        .unwrap_or(bytes.len() - at)
}

/// Whether `text` ends in a bare word that stands alone in it, so more may make it a value or
/// show that it is prose: `t`, `- Inf`, `NaN `.
fn word_arrives(text: &[u8]) -> bool {
    let word = text.strip_prefix(b"-").or(text.strip_prefix(b"+"));
    let word = word.map_or(text, <[u8]>::trim_ascii_start);
    let end = word.iter().position(ends_word).unwrap_or(word.len());
    let mut rest = word[end..].trim_ascii_start();
    while let n @ 1.. = crate::chars::extra_whitespace_len(rest) {
        rest = rest[n..].trim_ascii_start();
    }
    // The end may cut a character or the start of a comment.
    rest.is_empty() || rest == b"/" || rest.len() < 3 && rest[0] >= 0xC0
}

/// Whether a bare word ends before `byte`.
fn ends_word(byte: &u8) -> bool {
    byte.is_ascii_whitespace() || matches!(byte, b',' | b'"' | b'{' | b'}' | b'[' | b']')
}

fn breaks(bytes: &[u8]) -> bool {
    bytes.iter().any(|b| matches!(b, b'\n' | b'\r'))
}
