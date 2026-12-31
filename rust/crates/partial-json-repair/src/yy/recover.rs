//! Damaged and cut input read into the same document clean input becomes.
//!
//! The values are written once, in preorder, into the document's own array, and an open container
//! holds its parent's index there, so that array is also the reader's stack: closing, reopening and
//! dropping are one field write or one truncation. Every judgement reads the input as it was sent;
//! the document's text is a copy of it, where a string whose text differs (an escape, two joined
//! strings) is decoded over its own source, never longer than it. So a string's value also says
//! where it stands in the input. Only a normalized number is appended after the copy.
//!
//! One state (`Want`) says what the grammar expects at the cursor. Every repair is one of: read the
//! token as what was expected, close or reopen a container, or drop a key that got no value. Where
//! a quoted string starts and ends decides most answers, and `text.rs` owns that.

use alloc::{boxed::Box, string::String, vec::Vec};
use core::ops::Range;

use crate::chars::{CommentEnd, comment_end};
use crate::escapes::unfinished_escape;

pub(crate) use super::kept::KeptSource;
use super::{
    Doc, Kind, LONE, NONE, PAD, PassedComments, Reader, Stop, Unfinished, Val, Want, buffers,
    kept::{KeptPart, Noting},
    kind_of,
};
use crate::{
    AzaJsonParser, AzaJsonRecoverSwitches, AzaJsonSwitchableRepair as Repair,
    report::{
        AzaJsonCut, AzaJsonCutKind, AzaJsonErrorKind, AzaJsonPathStep as Step, AzaJsonRepairKind,
        AzaJsonSourcePath,
    },
    scalars::form,
};

mod check;
#[cfg(feature = "select")]
mod fragments_found;
mod grow;
mod identifier_ranges;
mod in_place;
mod live;
mod next_value;
#[cfg(feature = "select")]
mod pick;
mod room;
mod spelled;
mod text;
#[cfg(feature = "select")]
mod undamaged;

#[cfg(feature = "select")]
pub(crate) use check::is_json_to;
#[cfg(feature = "merge")]
pub(crate) use check::is_object;
pub(crate) use check::{is_json, is_json_value, plain_to, repair_container, string_end};
#[cfg(feature = "select")]
pub(crate) use fragments_found::Taken;
#[cfg(feature = "select")]
pub(crate) use grow::leaves_member;
pub(crate) use grow::{Growing, Grown, Growth, Took};
pub(crate) use live::{Look, Shown};
pub(crate) use next_value::{literal_words, value_starts};
#[cfg(feature = "select")]
pub(in crate::yy) use pick::hand_on;
#[cfg(feature = "select")]
pub(crate) use pick::{Delivery, Flowed, Handed, Picked, Picking, may_precede_end};
pub(crate) use spelled::TAKEN;
#[cfg(feature = "select")]
pub(crate) use spelled::marked;
pub(crate) use spelled::spelled;
#[cfg(feature = "select")]
pub(crate) use undamaged::{Found as UndamagedFound, Left, Read as UndamagedRead, UndamagedParts};

/// On an open container's kind byte: another byte than its own closes it. A tuple is an array
/// closed by `)`; an object holding members written straight into an array is closed by its `]`.
const OTHER_CLOSER: u64 = 0x40;
/// On an open container's kind byte: it stands where a key belongs, so closing it removes it.
const KEYLESS: u64 = 0x80;
/// On a finished root's kind byte: the source holds its items or members without brackets.
pub(super) const UNBRACED: u64 = 0x40;
/// On a number's kind byte: its text is not how the source spells it, so its offset does not tell where
/// it stands there. The offset alone cannot say so.
const BESIDE: u64 = 0x40;
/// Stands for the quote (`Recovery::within`) where the text starts in a word.
const WORD: u8 = 0;

/// The brackets of a root as its source has them.
#[derive(Clone, Copy, PartialEq, Eq)]
enum Brackets {
    Written,
    /// A list or object without any (`{..},{..}`, `"a": 1, "b": 2`).
    Missing,
    /// A list without any whose first item carries no mark of data: `1, 2 and 3` is prose.
    MissingAroundWords,
}

/// What was met in a root that its values do not show.
#[derive(Clone, Copy, PartialEq, Eq)]
enum Signs {
    None,
    /// A dropped bare name marks a possible list but cannot settle a root in prose.
    Bare,
    /// A quoted key that got no value, or an item a limit left out.
    Named,
    /// The root is no data, whatever else it holds: a template (a brace stands where the first key
    /// belongs, `{{name}}`), or quoted words in a sentence.
    Prose,
}

/// Something met that the caller does not accept, and the path being read there.
#[derive(Clone)]
pub(crate) struct Refusal {
    pub(crate) kind: AzaJsonErrorKind,
    /// The repair they switched off, where one was.
    pub(crate) repair: Option<Repair>,
    pub(crate) at: usize,
    pub(crate) path: AzaJsonSourcePath<'static>,
    /// The value it was met in, or the container around it once that is dropped: it still counts.
    pub(super) value: usize,
    /// How often, once the entries past those the caller wants listed were counted together.
    pub(super) times: usize,
}

/// One repair, kept only for a report.
#[derive(Clone)]
pub(crate) struct Logged {
    #[cfg_attr(
        not(any(feature = "report", feature = "select")),
        allow(dead_code, reason = "reports and what a selection leaves out read it")
    )]
    pub(crate) kind: AzaJsonRepairKind,
    pub(crate) at: usize,
    /// Empty past the number of entries the caller asked for: those are only counted.
    pub(crate) path: AzaJsonSourcePath<'static>,
    /// The value it was made for: what drops that value takes this along.
    pub(super) value: usize,
    /// How often, once the entries past those the caller wants listed were counted together.
    pub(crate) times: usize,
}

/// What was met on the way to a value. Repairs are kept only for a report; the first refusal always.
#[derive(Default)]
pub(crate) struct Log {
    /// Where the text being read starts in the input: every position here counts from the input's
    /// own start, every one inside the reader from this.
    ///
    /// Of a place before the text a stream still holds the count is below zero, as wrapping
    /// arithmetic writes it; the stream keeps what is told of it (`Buffer::keep_places`). Compare
    /// such counts signed.
    pub(crate) origin: usize,
    /// Where the root starts. The text being read may start later, once its start was let go.
    pub(crate) start: usize,
    pub(crate) repairs: Vec<Logged>,
    pub(crate) refusals: Vec<Refusal>,
    /// Refusals met. A report lists each; without one only the first that decides is kept, and the
    /// one the caller's limit ended the read at.
    pub(crate) refused: usize,
    /// One of them fails the call. Malformed bytes alone do not, they only count.
    pub(super) decided: bool,
    /// How many of the input's malformed places were listed up to here.
    pub(super) malformed: usize,
    /// Which value of the input it is about, counted from zero.
    pub(crate) index: usize,
    /// The caller's limit on errors, or a depth they want to fail at, ended the read here.
    pub(crate) stopped: bool,
    /// Something in it but a wrong closer was read by where the text ends.
    pub(super) rests_on_the_end: bool,
    /// Made once there is something to put there. The log goes with a value from its first byte to the
    /// caller's answer, and of a short one more was spent on moving empty lists than on reading it.
    pub(crate) seldom: Option<alloc::boxed::Box<Seldom>>,
}

/// What few values have something to say of.
#[derive(Clone, Default)]
pub(crate) struct Seldom {
    /// Where each value of the root starts and ends, for a caller who has selected values located
    /// and may not have their text any more.
    #[cfg(feature = "select")]
    pub(crate) values: Option<Vec<(usize, usize)>>,
    /// What a limit of the caller's cut: the first place of each kind.
    pub(crate) limited: Vec<(AzaJsonRepairKind, usize, AzaJsonSourcePath<'static>)>,
    /// The limit on kept content or on undecided text the caller wants to fail at, and where.
    pub(crate) limit: Option<(crate::AzaJsonResource, usize)>,
    /// Dangerous keys met, by their place among the parser's names, and how often.
    pub(crate) blocked: Vec<(usize, usize)>,
    /// How many repairs of each kind left with parts of the value handed out before.
    pub(crate) earlier: Vec<(AzaJsonRepairKind, usize)>,
    /// What wrong closers were read by, for the lines behind (`precedent`).
    pub(super) closers: ClosersAsked,
}

/// By which counts of the closers left in the text wrong ones were read. A count further on that
/// leads to the same answers has a line like this one read the same way.
#[derive(Clone, Copy, Default)]
pub(super) struct ClosersAsked {
    /// Where, whether fewer than how many are left, and the answer.
    asked: [(usize, i64, bool); 2],
    /// More than two: which ones is not kept.
    count: u8,
}

impl ClosersAsked {
    pub(super) fn is_empty(&self) -> bool {
        self.count == 0
    }

    #[cold]
    pub(super) fn note(&mut self, at: usize, than: i64, fewer: bool) {
        let known = usize::from(self.count).min(self.asked.len());
        // A stream asks again once more text arrived.
        let again = self.asked[..known]
            .iter()
            .position(|asked| (asked.0, asked.1) == (at, than));
        if let Some(asked) = self.asked.get_mut(again.unwrap_or(known)) {
            *asked = (at, than, fewer);
        }
        if again.is_none() {
            self.count = self.count.saturating_add(1);
        }
    }

    /// The least and the most closers left behind `end` for which each answer stays. `text`: what the
    /// places count from.
    pub(super) fn hold(&self, text: &[u8], end: usize) -> Option<(i64, i64)> {
        let (mut least, mut most) = (i64::MIN, i64::MAX);
        for &(at, than, fewer) in self.asked.get(..usize::from(self.count))? {
            // So many closers behind the end are as many as asked for behind the place.
            let edge = than - Closers::between(text, at, end)?;
            if fewer {
                most = most.min(edge - 1);
            } else {
                least = least.max(edge);
            }
        }
        Some((least, most))
    }
}

impl Log {
    /// For a change that puts something there.
    pub(crate) fn seldom_mut(&mut self) -> &mut Seldom {
        self.seldom.get_or_insert_default()
    }

    /// What a limit of the caller's cut.
    pub(crate) fn limited(&self) -> &[(AzaJsonRepairKind, usize, AzaJsonSourcePath<'static>)] {
        self.seldom.as_ref().map_or(&[], |seldom| &seldom.limited)
    }

    pub(crate) fn limit(&self) -> Option<(crate::AzaJsonResource, usize)> {
        self.seldom.as_ref()?.limit
    }

    /// See [`Seldom::values`].
    #[cfg(feature = "select")]
    pub(crate) fn values(&self) -> Option<&Vec<(usize, usize)>> {
        self.seldom.as_ref()?.values.as_ref()
    }

    /// What wrong closers were read by, if any was met.
    pub(super) fn closers(&self) -> Option<&ClosersAsked> {
        let closers = &self.seldom.as_ref()?.closers;
        (!closers.is_empty()).then_some(closers)
    }

    /// Whether it holds nothing a caller is told, and nothing in the value rests on where the text ends
    /// but how wrong closers were read.
    pub(super) fn is_silent(&self) -> bool {
        !(self.rests_on_the_end || self.stopped)
            && self.refused == 0
            && self.malformed == 0
            && self.repairs.is_empty()
            && self.refusals.is_empty()
            && self.seldom.as_ref().is_none_or(|seldom| {
                seldom.limited.is_empty()
                    && seldom.limit.is_none()
                    && seldom.blocked.is_empty()
                    && seldom.earlier.is_empty()
            })
    }

    /// Every place it holds but its own start, and whether it is told as a refusal.
    pub(super) fn places(&mut self, mut each: impl FnMut(&mut usize, bool)) {
        self.repairs.iter_mut().for_each(|r| each(&mut r.at, false));
        self.refusals.iter_mut().for_each(|r| each(&mut r.at, true));
        let Some(seldom) = &mut self.seldom else {
            return;
        };
        let limited = seldom.limited.iter_mut();
        limited.for_each(|(_, at, _)| each(at, false));
        if let Some((_, at)) = &mut seldom.limit {
            each(at, false);
        }
        #[cfg(feature = "select")]
        for (from, to) in seldom.values.iter_mut().flatten() {
            each(from, false);
            each(to, false);
        }
    }

    /// The values moved within their document, each to its place in `moved` or away (`NONE`).
    #[cfg(feature = "select")]
    pub(crate) fn values_moved(&mut self, moved: &[usize]) {
        let Some(values) = self
            .seldom
            .as_mut()
            .and_then(|seldom| seldom.values.as_mut())
        else {
            return;
        };
        let old = core::mem::take(values);
        for (place, &now) in old.into_iter().zip(moved) {
            if now != NONE {
                if values.len() <= now {
                    values.resize(now + 1, place);
                }
                values[now] = place;
            }
        }
    }

    /// Counts together the entries past the `listed` ones a report shows, for each value and kind: a
    /// root without end may need a repair in every item.
    fn count_unlisted(&mut self, listed: usize) {
        /// More kinds than one value needs repairs of.
        const NEAR: usize = 16;
        fn count<T>(all: &mut Vec<T>, listed: usize, joins: impl Fn(&mut T, &T) -> bool) {
            // The caller can allow usize::MAX entries. Only the actual
            // unlisted tail determines whether there is work to do.
            if all.len().saturating_sub(listed) <= NEAR {
                return;
            }
            // Compact in order. A merged slot is free for the next new
            // owner, so releasing source needs no second log.
            let mut end = listed;
            for at in listed..all.len() {
                let (kept, rest) = all.split_at_mut(at);
                let near = listed.max(end.saturating_sub(NEAR));
                if !kept[near..end].iter_mut().any(|k| joins(k, &rest[0])) {
                    if at != end {
                        all.swap(at, end);
                    }
                    end += 1;
                }
            }
            all.truncate(end);
        }
        count(&mut self.repairs, listed, |kept, next| {
            let same = (kept.kind, kept.value) == (next.kind, next.value);
            kept.times += if same { next.times } else { 0 };
            same
        });
        count(&mut self.refusals, listed, |kept, next| {
            let same = (kept.kind, kept.repair, kept.value) == (next.kind, next.repair, next.value);
            kept.times += if same { next.times } else { 0 };
            same
        });
    }

    /// Notes what a limit cut at `at`, unless something of the kind was cut before.
    fn cut_by_limit(
        &mut self,
        kind: AzaJsonRepairKind,
        at: usize,
        path: impl FnOnce() -> AzaJsonSourcePath<'static>,
    ) {
        if self.limited().iter().all(|(known, ..)| *known != kind) {
            self.seldom_mut().limited.push((kind, at, path()));
        }
    }

    pub(super) fn block(&mut self, options: &AzaJsonParser, key: &crate::AzaJsonString<'_>) {
        let Some(key) = options.dangerous_key_index(key) else {
            return;
        };
        let blocked = &mut self.seldom_mut().blocked;
        match blocked.iter_mut().find(|(seen, _)| *seen == key) {
            Some((_, count)) => *count += 1,
            None => blocked.push((key, 1)),
        }
    }

    #[cfg(feature = "select")]
    /// Takes out what was met in one of `gone`, which ascend, and the repeats of a key gone.
    pub(crate) fn without(&mut self, gone: &[Gone]) {
        let stays = |value: usize, repeats: bool| {
            let before = gone.partition_point(|gone| gone.from() <= value);
            match before.checked_sub(1).map(|at| &gone[at]) {
                Some(Gone::Key(key, _)) => !repeats || *key != value,
                Some(Gone::Container(_, to)) => *to <= value,
                None => true,
            }
        };
        let repeated = AzaJsonRepairKind::Switchable(Repair::DuplicateKey);
        self.repairs
            .retain(|repair| stays(repair.value, repair.kind == repeated));
        self.refusals
            .retain(|refusal| stays(refusal.value, refusal.repair == Some(Repair::DuplicateKey)));
        self.refused = self.refusals.iter().map(|refusal| refusal.times).sum();
    }

    /// The refusal that decides the failure. A depth the caller wanted to fail at outranks a
    /// switched-off repair wherever each was met: it is what shortened the value.
    pub(crate) fn decisive(&self) -> Option<Refusal> {
        self.refusals
            .iter()
            .find(|refusal| refusal.kind == AzaJsonErrorKind::DepthBudget)
            .or_else(|| {
                self.refusals
                    .iter()
                    .find(|refusal| refusal.kind != AzaJsonErrorKind::InvalidUtf8)
            })
            .or_else(|| self.refusals.last().filter(|_| self.stopped))
            .cloned()
    }
}

/// Whether `options` ask for the place of a key at the end of its root: what their policies did to
/// a key is known only then, and a stream may have let go of the text it stood in.
pub(crate) fn tells_keys(options: &AzaJsonParser) -> bool {
    let repeats = options.duplicate_keys == crate::AzaJsonDuplicateKeys::Resolve;
    options.on_dangerous_key == crate::AzaJsonDangerousKeyPolicy::Reject
        || repeats && !options.recover.allows(Repair::DuplicateKey)
        || options.diagnostics.reporting()
            && (repeats || options.on_dangerous_key != crate::AzaJsonDangerousKeyPolicy::Keep)
}

/// Whether `options` may refuse `text` where it is a key.
fn refuses_as_key(options: &AzaJsonParser, text: &[u8]) -> bool {
    options.duplicate_keys == crate::AzaJsonDuplicateKeys::Resolve
        && !options.recover.allows(Repair::DuplicateKey)
        || options.on_dangerous_key == crate::AzaJsonDangerousKeyPolicy::Reject
            && options.is_dangerous_bytes(text)
}

/// What the caller's settings left out of a document, by its values' indices there.
#[cfg(feature = "select")]
pub(crate) enum Gone {
    /// A key or item, and where its value ends.
    Key(usize, usize),
    /// A list or object, and where its values end.
    Container(usize, usize),
}

#[cfg(feature = "select")]
impl Gone {
    fn from(&self) -> usize {
        match *self {
            Self::Key(at, _) | Self::Container(at, _) => at,
        }
    }
}

/// What recovery read from the text.
pub(crate) struct Recovered {
    pub(crate) doc: Doc,
    /// The part of the input the document's text is a copy of: its offsets count from there.
    pub(crate) source: Range<usize>,
    /// The root's bytes in the input, past any prose before it.
    pub(crate) extent: Range<usize>,
    /// Where the end of input stopped the root.
    pub(crate) cut: Option<AzaJsonCut>,
    pub(crate) log: Log,
    /// For a caller who gets the text: what stands in the source already.
    pub(crate) kept: Option<Box<KeptSource>>,
    /// It passes the caller's root filter.
    pub(super) accepted: bool,
    /// What a caller gets of it as it is read, and the next free number for a fragment.
    #[cfg(feature = "select")]
    pub(super) picks: Option<Box<pick::Picks>>,
}

/// What a read reads: UTF-8, which may also spell the lone surrogates of UTF-16 input.
#[derive(Clone, Copy)]
pub(crate) struct Text<'t> {
    pub(crate) bytes: &'t [u8],
    /// It holds no lone surrogate.
    pub(crate) utf8: bool,
    /// Where the input was no UTF-8, counted from its start, for a caller who lists or counts
    /// that. Each bad byte is overwritten in `bytes`.
    pub(crate) malformed: &'t [Range<usize>],
}

impl<'t> Text<'t> {
    pub(crate) const EMPTY: Self = Self {
        utf8: true,
        bytes: &[],
        malformed: &[],
    };

    /// The clean loop may read it: every string in it is text, and nothing in it is to be listed.
    pub(crate) fn is_plain(self) -> bool {
        self.utf8 && self.malformed.is_empty()
    }

    pub(super) fn from(self, start: usize) -> Self {
        Self {
            bytes: self.bytes.get(start..).unwrap_or_default(),
            ..self
        }
    }

    /// The same text as far as `end`.
    pub(crate) fn to(self, end: usize) -> Self {
        Self {
            bytes: &self.bytes[..end.min(self.bytes.len())],
            ..self
        }
    }
}

impl<'t> From<&'t str> for Text<'t> {
    fn from(text: &'t str) -> Self {
        Self {
            bytes: text.as_bytes(),
            ..Self::EMPTY
        }
    }
}

/// How reading a root ended.
#[derive(Clone, Copy)]
pub(super) enum End {
    /// Its last byte is before this offset.
    Closed(usize),
    /// The input ended inside it. `string`: inside a quoted string.
    Cut { string: bool },
    /// The caller asked to stop here.
    Stopped,
    /// It has not: the read got to where it had to pause.
    Paused,
}

/// A bounded search may commit only when recovery itself saw the next record.
#[derive(Clone, Copy, PartialEq)]
enum ReadThrough {
    Root,
    Member,
    RecordBreak,
}

/// How far `Recovery::last_row_list` walked: the object, its member at `key`, and that member's
/// item at `row`, each counted from one.
#[derive(Clone, Copy)]
struct RowWalk {
    object: usize,
    member: u64,
    key: usize,
    item: u64,
    row: usize,
}

/// Closers minus openers in a stretch of text, strings left out.
#[derive(Clone, Copy)]
pub(super) struct Closers {
    to: usize,
    in_string: bool,
    net: i64,
}

impl Closers {
    /// Behind `at`, which stands in no string, to the end of `json`.
    pub(super) fn behind(json: &[u8], at: usize) -> i64 {
        let mut closers = Self::from(at);
        closers.count_on(json);
        closers.net
    }

    /// Between two places outside strings; `None`: the second stands in one.
    pub(super) fn between(json: &[u8], from: usize, to: usize) -> Option<i64> {
        let mut closers = Self::from(from);
        closers.count_on(&json[..to]);
        (!closers.in_string).then_some(closers.net)
    }

    fn from(from: usize) -> Self {
        Self {
            to: from,
            in_string: false,
            net: 0,
        }
    }

    /// Counts on up to the end of `json`, which starts with the text counted before.
    fn count_on(&mut self, json: &[u8]) {
        while let Some(block) = json.get(self.to..).and_then(<[u8]>::first_chunk::<64>) {
            let found = partial_json_repair_kernels::nesting(block);
            let mut carry = crate::index::Carry::at(self.in_string);
            let (_, _, inside) = carry.strings(found.quote, found.backslash);
            // Outside a string a backslash is a byte like any other, and one at the end reaches past it.
            if found.backslash & !inside != 0 || block[63] == b'\\' {
                self.count_bytes(&json[..self.to + 64]);
                continue;
            }
            self.net += i64::from((found.closes & !inside).count_ones());
            self.net -= i64::from((found.opens & !inside).count_ones());
            self.in_string = carry.inside_string();
            self.to += 64;
        }
        self.count_bytes(json);
    }

    /// The same byte by byte.
    fn count_bytes(&mut self, json: &[u8]) {
        while let Some(rest) = json.get(self.to..).filter(|rest| !rest.is_empty()) {
            if self.in_string {
                self.to += partial_json_repair_kernels::string_stop(rest);
                match json.get(self.to) {
                    Some(b'\\') => self.to += 1,
                    Some(b'"') => self.in_string = false,
                    Some(_) => {}
                    None => return,
                }
            } else {
                match rest[0] {
                    b'}' | b']' => self.net += 1,
                    b'{' | b'[' => self.net -= 1,
                    b'"' => self.in_string = true,
                    _ => {}
                }
            }
            self.to += 1;
        }
    }
}

/// Closers minus openers from a place to the end of a text that no longer grows, for the values behind
/// it too: counted for each value that has a wrong closer, a file of such lines costs its square.
pub(in crate::yy) struct ClosersAhead {
    at: usize,
    /// As counted from outside a string and from inside one. A lost
    /// quote has the first count take the text behind it for a string, and what a value is told is what
    /// a count that starts behind it would find. The second is made only then.
    outside: Counted,
    inside: Option<Counted>,
}

/// A count to the end of the text, told for a place further on.
struct Counted {
    /// Where the count stands for that place; `net`: what is left behind it.
    here: Closers,
    /// Where it stopped, to go on from there once more text arrived.
    end: Closers,
}

impl Counted {
    /// `end`: as counted from `at`, which stands in no string.
    fn new(at: usize, end: Closers) -> Self {
        Self {
            here: Closers {
                net: end.net,
                ..Closers::from(at)
            },
            end,
        }
    }

    fn move_by(&mut self, moved: impl Fn(usize) -> usize) {
        self.here.to = moved(self.here.to);
        self.end.to = moved(self.end.to);
    }
}

impl ClosersAhead {
    /// `counted`: from `at` to the end of the text.
    fn new(at: usize, counted: Closers) -> Self {
        Self {
            at,
            outside: Counted::new(at, counted),
            inside: None,
        }
    }

    /// Goes on to `to` in `json`; `false`: it is past that.
    pub(super) fn go_on(&mut self, json: &[u8], to: usize) -> bool {
        if to < self.at {
            return false;
        }
        for count in core::iter::once(&mut self.outside).chain(&mut self.inside) {
            let count = &mut count.here;
            let mut passed = Closers {
                in_string: count.in_string,
                ..Closers::from(count.to)
            };
            passed.count_on(&json[..to]);
            // An escape may reach past it.
            (count.to, count.in_string) = (passed.to, passed.in_string);
            count.net -= passed.net;
        }
        self.at = to;
        true
    }

    /// What a count from `at`, where no string is open, to the end of the text comes to.
    fn left(&mut self, json: &[u8]) -> Option<Closers> {
        let at = self.at;
        let fits = |count: &Counted| {
            let Counted { here, end } = *count;
            (!here.in_string && here.to == at).then_some(Closers {
                net: here.net,
                ..end
            })
        };
        if let Some(left) = fits(&self.outside) {
            return Some(left);
        }
        if self.inside.is_none() {
            let mut count = Closers::from(at);
            count.count_on(json);
            self.inside = Some(Counted::new(at, count));
        }
        self.inside.as_ref().and_then(fits)
    }

    /// The same in a text that starts `bytes` earlier.
    pub(super) fn behind(mut self: Box<Self>, bytes: usize) -> Box<Self> {
        self.at += bytes;
        for count in core::iter::once(&mut self.outside).chain(&mut self.inside) {
            count.move_by(|to| to + bytes);
        }
        self
    }

    /// The same in a text that starts at `from`; `None`: that is past it.
    pub(super) fn within(mut self: Box<Self>, from: usize) -> Option<Box<Self>> {
        self.at = self.at.checked_sub(from)?;
        for count in core::iter::once(&mut self.outside).chain(&mut self.inside) {
            count.move_by(|to| to - from);
        }
        Some(self)
    }
}

/// Where the read stands between two tokens. All that has to be put back to read on from there again
/// is in this one value or counted by `live::Mark`, so nothing can be forgotten when more text
/// takes tokens back: a field that reading a token changes belongs here, never beside it.
#[derive(Clone, Copy)]
pub(super) struct Stand {
    /// The cursor stands in a string opened by this quote, whose start was let go.
    within: Option<u8>,
    /// Where the token at the cursor starts, once its start was let go.
    began: Option<usize>,
    /// The rest of a word or number too long to keep is passed over.
    passing: room::Passing,
    /// Quotes before this are text: the caller's bound on undecided text settled them.
    text_to: usize,
    /// The innermost open container, or `NONE`.
    open: usize,
    depth: usize,
    /// Open containers another byte than their own closes, or that closing removes: the clean loop
    /// knows neither, so it runs inside them and never past them.
    flagged: usize,
    /// The depths, 1 lowest, whose open object has its brace doubled (`{{"a":1}}`), so its closer is
    /// too. Deeper than 64 a second closer is read as the next object's.
    doubled: u64,
    /// The outermost-known failures of the search for a container that `]` or `}` could close: from
    /// this one outwards there is none. A run of stray closers so walks the open containers once.
    unclosable: [Option<usize>; 2],
    rows: Option<RowWalk>,
    /// Recovery read a token since the clean loop last ran, so running it again gets further.
    ready: bool,
    /// How many tokens to read here before trying the clean loop again: each time it reads no value
    /// at all the wait doubles.
    wait: u8,
    backoff: u8,
    at: usize,
    want: Want,
    /// The comma after the last value, until the next one starts.
    comma: Option<usize>,
    /// Where the key last written starts.
    key_at: usize,
    /// Where the last token ended.
    last_end: usize,
    brackets: Brackets,
    /// An item of the root list closed the list too, so the next one that does is the same damage. To ask each
    /// time how many closers are left nests what was read whenever text that arrives has none for now.
    closed_by_items: bool,
    /// The root is spelled as JSON spells a value, so it can lead a list without brackets.
    pub(super) spelled: bool,
    signs: Signs,
    /// A decision rests on where the text ends: text that had yet to arrive could change it.
    at_the_end: bool,
    /// A repair was made that is more than `another_spelling` of JSON.
    broken: bool,
    /// The container standing past the depth limit that is being read only to drop it.
    dropping: Option<usize>,
    /// The last value is unquoted text the end of input may have cut.
    cut_word: bool,
}

impl Stand {
    /// In front of the root's first byte.
    const START: Self = Self {
        within: None,
        began: None,
        passing: room::Passing::Nothing,
        text_to: 0,
        open: NONE,
        depth: 0,
        flagged: 0,
        doubled: 0,
        unclosable: [None; 2],
        rows: None,
        ready: true,
        wait: 0,
        backoff: 0,
        at: 0,
        want: Want::Value,
        comma: None,
        key_at: 0,
        last_end: 0,
        brackets: Brackets::Written,
        closed_by_items: false,
        spelled: false,
        signs: Signs::None,
        at_the_end: false,
        broken: false,
        dropping: None,
        cut_word: false,
    };
}

pub(super) struct Recovery<'t, 'p> {
    /// The input from the root's first byte on.
    json: &'t [u8],
    source: Text<'t>,
    /// The clean loop may read what stands undamaged: nothing in the text is to be listed.
    unlisted: bool,
    /// Where the next malformed place to list stands.
    malformed_at: usize,
    options: &'p AzaJsonParser,
    /// The first `held` bytes of the input with strings decoded in place, then `PAD` zeros for the
    /// clean loop. It grows as the read goes on, so a small root in a long input costs its own size.
    text: Vec<u8>,
    held: usize,
    /// Where to pause.
    pub(super) reach: usize,
    /// No quote closes the string at the cursor before this: where to look on after a pause.
    unclosed_to: usize,
    /// With a decoded prefix, unclosed_to is the read cursor and this
    /// is the write cursor. Offsets survive a move of the text buffer.
    decoded_to: Option<core::num::NonZeroUsize>,
    /// Kept over a pause: a reader that knew nothing would guess anew at every piece of a stream.
    blocks_from: super::BlocksFrom,
    /// Every number recovery normalized. Its values stand past the input's end (`Self::digits_at`)
    /// until the document is finished.
    digits: Vec<u8>,
    vals: Vec<Val>,
    pub(super) stand: Stand,
    max_depth: usize,
    through: ReadThrough,
    /// The root fills a Markdown fence, so its writer meant it as a value.
    pub(super) fenced: bool,
    /// An object or list ends at its own closer: a comma behind it starts no list without brackets
    /// (`Roots::apart`).
    pub(super) apart: bool,
    /// The cursor is inside a call around one value (`ObjectId("5f1")`), so `)` ends that value.
    call: bool,
    /// For each place a backtick can stand (key or value, by container): no later one closes a string there.
    /// Without it every lone tick would read the rest of the input.
    lone_ticks: u8,
    /// Closers minus openers from this offset to the end, kept so a run of wrong closers reads the
    /// rest once.
    rest: Option<(usize, i64)>,
    /// The same for the values behind this one too.
    pub(super) ahead: Option<Box<ClosersAhead>>,
    /// Something looked past the end of the text since the last token (`live`).
    touched: core::cell::Cell<bool>,
    /// The text is still arriving.
    live: Option<alloc::boxed::Box<live::Live>>,
    switches: AzaJsonRecoverSwitches,
    /// How many more errors the caller takes.
    errors_left: usize,
    /// The damage the clean loop may read in place (`Stop::loose`).
    in_place: u8,
    pub(super) log: Log,
    /// Keep every repair for a report. The clean loop then repairs nothing in place, since it has
    /// no place to say so.
    logging: bool,
    /// What escapes JSON lacks the string being read holds.
    escapes: text::Escapes,
    /// For a caller who gets the text: the source it keeps.
    pub(super) kept: Option<Box<KeptSource>>,
    /// Where the clean loop gave the root up, and how much deeper it could have gone.
    left: Option<(Stop, usize)>,
    /// What the values kept may take, for a stream whose caller bounds that.
    room: Option<Box<room::Room>>,
    /// Where the token read last started, and whether one before it rests on text still to come.
    token_at: usize,
    token_rests: bool,
    /// Text of the root was let go, so it is not read again from its start.
    let_go: bool,
    /// Nothing is hidden within this part of the text ([`Self::clean_window`]).
    #[cfg(feature = "safe-text")]
    plain_within: core::ops::Range<usize>,
    /// Containers whose first values were let go, and how many items or members that were.
    before: Vec<(usize, u64)>,
    /// Where each value starts and ends in the text, for a caller who gets them one by one.
    places: Option<Vec<(usize, usize)>>,
    /// What the caller gets of the root as it is read.
    #[cfg(feature = "select")]
    picks: Option<Box<pick::Picks>>,
}

/// How the clean loop left off.
enum Clean {
    Closed,
    Refused,
    /// In a string that goes on behind the text held so far.
    CutByWindow,
}

/// How much of the input is taken in at first: a whole small one.
const WINDOW: usize = 1 << 16;
/// How much of what the first root behind prose starts it takes in at first: a string longer than
/// that is begun twice.
const BEHIND_WINDOW: usize = 1 << 13;
/// How much of it a later root takes in at first. There may be thousands of them, so each starts
/// with little and takes in more as it goes on.
const LATER_WINDOW: usize = 1 << 8;

/// How much of the text it is read from a root is likely to be.
#[derive(Clone, Copy, PartialEq)]
pub(super) enum Expected {
    WholeText,
    /// It is the first one, and other text stands before it.
    Behind,
    OneOfMany,
}
/// Fewer bytes than this left in the window are not worth starting the clean loop for.
const MAX_SHORT: usize = 16;

impl<'t, 'p> Recovery<'t, 'p> {
    /// Reads the root that starts `json`. `log`: what was met before it.
    pub(super) fn new(
        source: Text<'t>,
        options: &'p AzaJsonParser,
        log: Log,
        errors_left: usize,
        reach: usize,
        expected: Expected,
        left: Option<Unfinished>,
    ) -> Self {
        let json = source.bytes;
        let window = match expected {
            Expected::WholeText => WINDOW,
            Expected::Behind => BEHIND_WINDOW,
            Expected::OneOfMany => LATER_WINDOW,
        };
        let mut held = json.len().min(window).min(reach.max(1));
        let (text, vals, left) = if let Some(mut left) = left {
            held = json.len();
            let text = core::mem::take(&mut left.doc.text);
            let vals = core::mem::take(&mut left.doc.vals);
            (text, vals, Some((left.stop, left.depth_left)))
        } else {
            let (mut text, vals) = buffers(if expected == Expected::WholeText {
                json
            } else {
                &json[..held]
            });
            text.extend_from_slice(&json[..held]);
            text.resize(held + PAD, 0);
            (text, vals, None)
        };
        let switches = options.recover;
        Self {
            json,
            source,
            unlisted: source.malformed.is_empty(),
            malformed_at: usize::MAX,
            options,
            text,
            held,
            reach,
            unclosed_to: 0,
            decoded_to: None,
            blocks_from: super::BlocksFrom::default(),
            digits: Vec::new(),
            vals,
            stand: Stand::START,
            max_depth: options.max_depth.get(),
            through: ReadThrough::Root,
            fenced: false,
            apart: false,
            call: false,
            lone_ticks: 0,
            rest: None,
            ahead: None,
            touched: core::cell::Cell::new(false),
            live: None,
            errors_left,
            log,
            logging: options.diagnostics.reporting(),
            escapes: text::Escapes::default(),
            in_place: [
                (Repair::UnquotedKey, Stop::UNQUOTED_KEY),
                (Repair::SingleQuote, Stop::SINGLE_QUOTE),
                (Repair::LiteralCase, Stop::LITERAL_CASE),
                (Repair::NullAlias, Stop::NULL_ALIAS),
                (Repair::CommentRemoved, Stop::COMMENT),
            ]
            .into_iter()
            .filter(|&(kind, _)| switches.allows(kind))
            .fold(0, |loose, (_, bit)| loose | bit),
            switches,
            kept: None,
            left,
            room: None,
            token_at: 0,
            token_rests: false,
            let_go: false,
            #[cfg(feature = "safe-text")]
            plain_within: 0..0,
            before: Vec::new(),
            places: None,
            #[cfg(feature = "select")]
            picks: None,
        }
    }

    /// Reads on over `source`, which holds the text read so far where it stood.
    pub(super) fn lend(&mut self, source: Text<'t>, options: &'p AzaJsonParser) {
        (self.json, self.source, self.options) = (source.bytes, source, options);
        // More text holds more closers.
        self.ahead = None;
    }

    /// The same read over the same input held elsewhere, or over none until it goes on.
    pub(super) fn over<'u, 'q>(
        self,
        source: Text<'u>,
        options: &'q AzaJsonParser,
    ) -> Recovery<'u, 'q> {
        let Self {
            json: _,
            source: _,
            unlisted,
            malformed_at,
            options: _,
            blocks_from,
            text,
            held,
            reach,
            unclosed_to,
            decoded_to,
            digits,
            vals,
            stand,
            max_depth,
            through,
            fenced,
            apart,
            call,
            lone_ticks,
            rest,
            ahead,
            touched,
            live,
            switches,
            errors_left,
            in_place,
            log,
            logging,
            escapes,
            kept,
            left,
            room,
            token_at,
            token_rests,
            let_go,
            #[cfg(feature = "safe-text")]
            plain_within,
            before,
            places,
            #[cfg(feature = "select")]
            picks,
        } = self;
        Recovery {
            json: source.bytes,
            source,
            unlisted,
            malformed_at,
            options,
            blocks_from,
            text,
            held,
            reach,
            unclosed_to,
            decoded_to,
            digits,
            vals,
            stand,
            max_depth,
            through,
            fenced,
            apart,
            call,
            lone_ticks,
            rest,
            ahead,
            touched,
            live,
            switches,
            errors_left,
            in_place,
            log,
            logging,
            escapes,
            kept,
            left,
            room,
            token_at,
            token_rests,
            let_go,
            #[cfg(feature = "safe-text")]
            plain_within,
            before,
            places,
            #[cfg(feature = "select")]
            picks,
        }
    }

    // Continue the same in-place decode after a work pause. A closing
    // quote needs context before we can commit the value.
    fn resume_string(&mut self, written: usize) -> bool {
        let read = core::mem::take(&mut self.unclosed_to);
        self.hold(self.reach.min(self.json.len()));
        let base = self.text.as_mut_ptr();
        let mut reader = Growing::reader((base, self.held), &mut self.vals, 0, self.blocks_from);
        let at = |i| base.wrapping_add(i);
        let closed = reader.text_on(at(self.stand.at + 1), at(written), at(read));
        self.blocks_from = reader.blocks_from;
        if let Some((value, after)) = closed {
            let end = reader.offset(after) as usize;
            match (self.stand.want, self.json[..self.held].get(end)) {
                (Want::Key, Some(b':')) => self.write_key(self.stand.at, value, end),
                (Want::Value, Some(b',' | b']' | b'}')) => {
                    self.vals.push(value);
                    self.stand.at = end;
                    self.placed();
                }
                _ => {
                    self.restore(self.stand.at, end);
                    return false;
                }
            }
            self.stand.ready = true;
            self.stand.wait = 0;
        } else if !reader.lone && reader.stop.touched == self.held && self.held < self.json.len() {
            self.unclosed_to = self.held;
            self.decoded_to = core::num::NonZeroUsize::new(reader.stop.written);
            return true;
        } else {
            // Recovery may give this escape a different meaning.
            self.restore(self.stand.at, self.held);
        }
        false
    }

    /// Whether the read has to pause at the cursor. A token is read whole, so where a string starts
    /// it waits until a quote stands within reach: a long string is then no long step.
    fn must_pause(&mut self) -> bool {
        if self.stand.at >= self.reach {
            return true;
        }
        if self.reach >= self.json.len() {
            return false;
        }
        let quote = self.json[self.stand.at];
        if !matches!(quote, b'"' | b'\'') {
            return false;
        }
        let from = self.unclosed_to.max(self.stand.at + 1);
        let next = super::quote_or_resume(&self.json[..self.reach], from, quote);
        self.unclosed_to = if next < self.reach { 0 } else { next };
        next >= self.reach
    }

    /// The caller gives up while the read waits for a string to close: reads that string as if the
    /// text ended where the read had to pause. `None` where it waits for something else.
    pub(super) fn end_in_string(&mut self) -> Option<End> {
        let quote = *self.json.get(self.stand.at)?;
        let value =
            self.stand.want == Want::Value && self.stand.within.is_none() && self.live.is_none();
        // An apostrophe before any value is as likely how prose starts.
        if !value
            || self.stand.at >= self.reach
            || !(quote == b'"' || quote == b'\'' && self.started())
        {
            return None;
        }
        let mut to = self.reach.min(self.json.len());
        while self.json.get(to).is_some_and(|b| b & 0xC0 == 0x80) {
            to -= 1;
        }
        let (from, less) = (self.digits_at(), self.json.len() - to);
        if self.decoded_to.take().is_some() {
            // Cancellation can trim a partial UTF-8 character.
            self.restore(self.stand.at, self.held);
            self.unclosed_to = 0;
        }
        self.json = &self.json[..to];
        self.move_kept(from, |payload| payload - less);
        if self.held > to {
            self.text.truncate(to);
            self.text.resize(to + PAD, 0);
            self.held = to;
        }
        if self.started() {
            Some(self.members())
        } else {
            self.root(true)
        }
    }

    /// Takes in the input up to `to` at least.
    fn hold(&mut self, to: usize) {
        if to <= self.held {
            return;
        }
        // Twice as much each time, so growing costs no more than the input is long. A read that
        // pauses takes in what it may read and no more.
        let goal = if self.reach >= self.json.len() {
            self.held * 2
        } else {
            self.reach
        };
        let to = to.max(goal).min(self.json.len());
        self.text.truncate(self.held);
        self.text.extend_from_slice(&self.json[self.held..to]);
        self.text.resize(to + PAD, 0);
        self.held = to;
    }

    /// Where the normalized numbers stand while the root is read: past every byte of the input.
    fn digits_at(&self) -> usize {
        if self.live.is_some() {
            live::NUMBERS
        } else {
            self.json.len() + PAD
        }
    }

    /// The root in hand as a document, with every setting that changes a finished value applied.
    pub(super) fn finish(&mut self, end: End) -> Recovered {
        self.list_malformed();
        let (to, cut) = match end {
            End::Closed(at) => (at, None),
            End::Cut { string: true } => (self.json.len(), self.finish_cut(true)),
            End::Cut { .. } => (self.json.trim_ascii_end().len(), self.finish_cut(false)),
            End::Stopped | End::Paused => (self.stand.at, self.finish_stopped()),
        };
        self.hold(to);
        #[cfg(feature = "select")]
        let picks = {
            let ended = !matches!(end, End::Stopped | End::Paused);
            self.walk_rest(cut.as_ref(), ended, to);
            self.picks.take()
        };
        self.note_places();
        self.count_what_stayed();
        self.log.rests_on_the_end = self.stand.at_the_end && self.log.closers().is_none();
        #[cfg(feature = "select")]
        if let Some(picks) = &picks {
            picks.spell_out_left(self);
        }
        self.text.extend_from_slice(&self.digits);
        // The numbers follow what was taken in of the input, which may be less than all of it.
        let from = self.digits_at();
        let far = from - (self.held + PAD);
        if far > 0 && !self.digits.is_empty() {
            self.move_kept(from, |payload| payload - far);
        }
        let origin = self.log.origin;
        let (json, options, held, unbraced) =
            (self.json, self.options, self.held, self.is_unbraced());
        let text = core::mem::take(&mut self.text);
        let mut vals = core::mem::take(&mut self.vals);
        let mut log = core::mem::take(&mut self.log);
        let mut kept = self.kept.take();
        let places = self.places.take();
        #[cfg(feature = "select")]
        let locates = options.locations && picks.as_ref().is_some_and(|p| p.keeps_selected());
        if unbraced && let Some(root) = vals.first_mut() {
            root.tag |= UNBRACED;
        }
        let mut doc = Doc::of(text, vals);
        #[cfg(feature = "select")]
        if let Some(picks) = &picks {
            picks.forget_noted(&mut log);
        }
        let places: Option<Vec<_>> = places.map(|places| {
            let whole = |at: usize| origin.wrapping_add(at);
            let places = places.into_iter();
            places.map(|(from, to)| (whole(from), whole(to))).collect()
        });
        if cut
            .as_ref()
            .is_some_and(|cut| cut.kind == AzaJsonCutKind::String)
            && !options.cut_suffix.is_empty()
        {
            doc.extend_last_string(&options.cut_suffix);
        }
        let accepted = doc.passes_root_filter(options);
        if doc.meets_key_policy(options) {
            let settled = doc.settled(options);
            doc.log_keys(json, places.as_deref(), options, &settled, &mut log);
            #[cfg(feature = "select")]
            {
                if let Some(places) = places.filter(|_| locates) {
                    log.seldom_mut().values = Some(places);
                    log.values_moved(settled.moved());
                }
            }
            doc.vals = settled.vals;
            kept = None;
        } else {
            #[cfg(feature = "select")]
            if let Some(places) = places.filter(|_| locates) {
                log.seldom_mut().values = Some(places);
            }
        }
        #[cfg(feature = "select")]
        if let Some(picks) = &picks {
            picks.leave_told(&mut log);
        }
        if doc.text.len() == held + PAD {
            // Nothing stands behind the input, so its padding is the document's. More of it would
            // have the whole text move to where there is room.
            doc.text[held..].fill(0);
        } else {
            doc.text.resize(doc.text.len() + PAD, 0);
        }
        Recovered {
            doc,
            source: origin..origin + held,
            extent: log.start..origin + to,
            cut,
            log,
            kept,
            accepted,
            #[cfg(feature = "select")]
            picks,
        }
    }
}

/// The object member whose key starts `text`, alone in an object, and how many bytes it takes. It is
/// read from its key because what a quote, comma or closer means depends on what stands around it.
/// `None`: it has no value, or `options` refuse it.
#[cfg(feature = "select")]
pub(super) fn member_at(
    text: Text<'_>,
    options: &AzaJsonParser,
    bounded: bool,
) -> Option<(Doc, usize)> {
    text.bytes.first()?;
    let errors = options.max_errors.get();
    let mut reader = Recovery::new(
        text,
        options,
        Log::default(),
        errors,
        usize::MAX,
        Expected::OneOfMany,
        None,
    );
    reader.through = ReadThrough::Member;
    let end = reader.root(true)?;
    if bounded && reader.through != ReadThrough::RecordBreak {
        return None;
    }
    let read = reader.finish(end);
    let doc = read.doc;
    let member = doc.kind(Doc::ROOT) == Kind::Object && doc.len(Doc::ROOT) == 1;
    (member && read.log.refusals.is_empty()).then_some((doc, read.extent.end))
}

/// Whether `kind` reads what other languages write on purpose, so the structure around it can be
/// trusted. The clean loop repairs most of these in place and leaves no note (`Stop::loose`).
const fn another_spelling(kind: Repair) -> bool {
    matches!(
        kind,
        Repair::TrailingComma
            | Repair::CommentRemoved
            | Repair::NonJsonWhitespace
            | Repair::SingleQuote
            | Repair::UnquotedKey
            | Repair::NonJsonLiteral
            | Repair::LiteralCase
            | Repair::NullAlias
            | Repair::HexNumber
            | Repair::BinaryNumber
            | Repair::OctalNumber
            | Repair::NumericSeparator
            | Repair::LeadingZeroNumber
            | Repair::BomRemoved
            | Repair::DuplicateKey
    )
}

impl Recovery<'_, '_> {
    /// Records a repair; whether the caller allows it.
    fn note(&mut self, kind: Repair, at: usize) -> bool {
        self.note_for(kind, at, self.vals.len())
    }

    /// [`Self::note`] for the value at `value`: a repair to a container belongs to it.
    fn note_for(&mut self, kind: Repair, at: usize, value: usize) -> bool {
        self.stand.broken |= !another_spelling(kind);
        if self.switches.allows(kind) {
            if self.logging {
                self.keep(AzaJsonRepairKind::Switchable(kind), at, value);
            }
            return true;
        }
        self.refuse(AzaJsonErrorKind::UnparsableSpan, Some(kind), at, value);
        false
    }

    #[cold]
    fn keep(&mut self, kind: AzaJsonRepairKind, at: usize, value: usize) {
        let path = self.lists_more().then(|| self.path());
        self.log_repair(kind, self.place(at), path.unwrap_or_default(), value);
    }

    /// Whether the caller wants the next repair listed, or only counted.
    fn lists_more(&self) -> bool {
        self.log.repairs.len() < self.options.max_diagnostics
    }

    /// Lists a repair at `at` in the input.
    fn log_repair(
        &mut self,
        kind: AzaJsonRepairKind,
        at: usize,
        path: AzaJsonSourcePath<'static>,
        value: usize,
    ) {
        self.log.repairs.push(Logged {
            kind,
            at,
            path,
            value,
            times: 1,
        });
    }

    /// Where the byte at `at` stands in the input. The cursor stands for the start of its token.
    fn place(&self, at: usize) -> usize {
        let began = self.stand.began.filter(|_| at == self.stand.at);
        self.log.origin.wrapping_add(began.unwrap_or(at))
    }

    /// Notes where the values from `written` on stand, which the clean loop read from `at` up to the
    /// cursor, and where the containers it closed end. `opened`: those open before, innermost last.
    /// Where the token before the last closer ends, and the comma behind it.
    fn note_clean_places(
        &mut self,
        mut at: usize,
        written: usize,
        mut opened: Vec<usize>,
    ) -> (usize, Option<usize>) {
        let mut last = (self.stand.last_end, None);
        let mut before_closer = last;
        let Some(mut places) = self.places.take() else {
            return last;
        };
        places.resize(written, (at, at));
        let json = self.json;
        while at < self.stand.at {
            let from = at;
            match json[at] {
                b'}' | b']' => {
                    at += 1;
                    (before_closer, last) = (last, (at, None));
                    if let Some(place) = opened.pop().and_then(|closed| places.get_mut(closed)) {
                        place.1 = at;
                    }
                    continue;
                }
                b',' => {
                    last.1 = Some(at);
                    at += 1;
                    continue;
                }
                b':' | b' ' | b'\t' | b'\n' | b'\r' => {
                    at += 1;
                    continue;
                }
                b'/' => {
                    at = match comment_end(json, json[at + 1], at + 2) {
                        CommentEnd::Closed(end) => end,
                        CommentEnd::Open(_) => break,
                    };
                    continue;
                }
                _ => {}
            }
            let Some(&value) = self.vals.get(places.len()) else {
                break;
            };
            at = match kind_of(value.tag) {
                Kind::Array | Kind::Object => {
                    opened.push(places.len());
                    at + 1
                }
                _ => Self::token_end(json, at, value),
            };
            places.push((from, at));
            last = (at, None);
        }
        self.places = Some(places);
        before_closer
    }

    /// Where the token at `at` ends, which the clean loop read as the string, number or word `value`.
    fn token_end(json: &[u8], at: usize, value: Val) -> usize {
        let told = value.payload as usize + (value.tag >> 8) as usize;
        match kind_of(value.tag) {
            // Decoded in place, so its text may be shorter than its source.
            Kind::Str if json[at] == b'"' => {
                let mut end = at + 1;
                loop {
                    end += partial_json_repair_kernels::string_stop(&json[end..]);
                    match json.get(end) {
                        Some(b'\\') => end += 2,
                        Some(b'"') | None => break end + 1,
                        Some(_) => end += 1,
                    }
                }
            }
            Kind::Str if json[at] == b'\'' => told + 1,
            Kind::Str | Kind::Number => told,
            Kind::False => at + 5,
            _ => at + 4,
        }
    }

    /// Notes where the values of the token read last stand.
    #[cold]
    fn note_places(&mut self) {
        let place = (self.token_at, self.stand.last_end);
        if let Some(places) = &mut self.places {
            places.truncate(self.vals.len());
            places.resize(self.vals.len(), place);
        }
    }

    #[cold]
    fn refuse(&mut self, kind: AzaJsonErrorKind, repair: Option<Repair>, at: usize, value: usize) {
        // What is met while closing after the last error allowed counts no more.
        if self.log.stopped {
            return;
        }
        self.log.refused += 1;
        self.log.stopped = self.log.refused >= self.errors_left;
        let malformed = kind == AzaJsonErrorKind::InvalidUtf8;
        let first = !malformed && !self.log.decided;
        self.log.decided |= first;
        if self.logging || first || self.log.stopped {
            let listed = first || self.log.refusals.len() < self.options.max_diagnostics;
            let path = match listed {
                false => Vec::new(),
                // It is met once the token it stands in is read.
                true if malformed => self.path_of_last(at),
                true => self.path(),
            };
            self.log.refusals.push(Refusal {
                kind,
                repair,
                at: self.place(at),
                path,
                value,
                times: 1,
            });
        }
    }

    /// Takes back the repairs made for the values from `value` on, which are dropped.
    fn forget(&mut self, value: usize) {
        while self
            .log
            .repairs
            .last()
            .is_some_and(|repair| repair.value >= value)
        {
            self.drop_repair();
        }
        for (index, refusal) in self.log.refusals.iter_mut().enumerate().rev() {
            if refusal.value < value {
                break;
            }
            if let Some(live) = &mut self.live {
                live.save_refusal_owner(index, refusal.value);
            }
            refusal.value = if self.stand.open == NONE {
                Doc::ROOT
            } else {
                self.stand.open
            };
        }
    }

    /// Lists the malformed bytes before the root, from place `first` on: they belong to it.
    pub(super) fn list_malformed_from(&mut self, first: usize) {
        self.log.malformed = first;
        let origin = core::mem::replace(&mut self.log.origin, 0);
        while let Some(bad) = self.source.malformed.get(self.log.malformed) {
            if bad.start >= origin {
                self.malformed_at = bad.start - origin;
                break;
            }
            self.refuse(AzaJsonErrorKind::InvalidUtf8, None, bad.start, Doc::ROOT);
            self.log.malformed += 1;
        }
        self.log.origin = origin;
    }

    /// Lists the malformed bytes in what was read since the last call.
    #[cold]
    fn list_malformed(&mut self) {
        while self.malformed_at < self.stand.at {
            let value = self.vals.len().saturating_sub(1);
            let at = self.malformed_at;
            self.refuse(AzaJsonErrorKind::InvalidUtf8, None, at, value);
            self.log.malformed += 1;
            let next = self.source.malformed.get(self.log.malformed);
            self.malformed_at = next.map_or(usize::MAX, |bad| bad.start - self.log.origin);
        }
    }

    /// The root shows that it is data, and not only by one bare word in brackets: people write those
    /// too (`arr[i]`, `[link](…)`, `[[note]]`, `{name}`).
    pub(super) fn is_settled(&self) -> bool {
        self.let_go || self.marked() && !self.holds_one_word()
    }

    fn starts_quoted_word(byte: u8) -> bool {
        matches!(byte, b'"' | b'\'' | b'`' | b';' | 0x80..)
    }

    fn holds_one_word(&self) -> bool {
        for (at, val) in self.vals.iter().enumerate() {
            match kind_of(val.tag) {
                Kind::Array if val.tag >> 8 == 1 => {}
                Kind::Object => {
                    // Only a pending key belongs to this object. After a depth cut
                    // the cursor can point into an entirely different, discarded child.
                    return val.tag >> 8 == 0
                        && self.stand.signs != Signs::Named
                        && if self.stand.open == at && self.key_pending() {
                            self.stand.want == Want::Colon
                                && !Self::starts_quoted_word(self.json[self.stand.key_at])
                        } else {
                            self.stand.signs == Signs::Bare
                        };
                }
                Kind::Str => return !Self::starts_quoted_word(self.json[val.payload as usize - 1]),
                _ => return false,
            }
        }
        false
    }

    /// The path of the last value written when `at` stands in it, else of what is being read.
    fn path_of_last(&self, at: usize) -> AzaJsonSourcePath<'static> {
        let mut path = self.path();
        if !self.key_pending()
            && self.stand.last_end > at
            && let Some((step, _)) = self.last_item()
        {
            if !self.in_object() {
                path.pop();
            }
            path.push(step);
        }
        path
    }

    /// The path of the value being read.
    #[cold]
    fn path(&self) -> AzaJsonSourcePath<'static> {
        let mut steps = Vec::new();
        let (mut open, mut child) = (self.stand.open, NONE);
        while open != NONE {
            let Val { tag, payload } = self.vals[open];
            let count = (tag >> 8) as usize;
            if child != NONE && self.vals[child].tag & KEYLESS != 0 {
                // What is read only to be dropped has no path: the one around it stands for it.
                steps.clear();
            } else if kind_of(tag) == Kind::Object {
                let key = match child {
                    NONE if matches!(self.stand.want, Want::Colon | Want::Value) => {
                        Some(self.vals.len() - 1)
                    }
                    NONE => None,
                    child => Some(child - 1),
                };
                if let Some(key) = key {
                    steps.push(Step::Key(self.string(key)));
                }
            } else {
                steps.push(Step::Index(if child == NONE { count } else { count - 1 }));
            }
            child = open;
            open = payload as usize;
        }
        steps.reverse();
        steps
    }

    fn string(&self, at: usize) -> crate::AzaJsonString<'static> {
        let bytes = self.bytes_of(at);
        crate::AzaJsonString::from_wtf8(bytes.to_vec().into())
    }

    /// The text of the string at `at`, or the digits of the number there.
    fn bytes_of(&self, at: usize) -> &[u8] {
        let Val { tag, payload } = self.vals[at];
        let (from, len) = (payload as usize, (tag >> 8) as usize);
        match from.checked_sub(self.digits_at()) {
            Some(from) => &self.digits[from..][..len],
            None => &self.text[from..][..len],
        }
    }

    /// Records what was met before the root, at `at` in the input.
    pub(super) fn note_before(&mut self, kind: AzaJsonRepairKind, at: usize) {
        if !matches!(kind, AzaJsonRepairKind::Switchable(_)) {
            self.log.cut_by_limit(kind, at, Vec::new);
        }
        let origin = core::mem::replace(&mut self.log.origin, 0);
        match kind {
            AzaJsonRepairKind::Switchable(kind) => {
                self.note_for(kind, at, Doc::ROOT);
            }
            kind if self.logging => self.keep(kind, at, Doc::ROOT),
            _ => {}
        }
        self.log.origin = origin;
    }

    /// Something of the root was read.
    pub(super) fn started(&self) -> bool {
        self.left.is_none() && !self.vals.is_empty()
    }

    /// A partial opener can become a quoted root even with bare strings disabled.
    pub(super) fn text_arrives(&self) -> bool {
        self.touched.get()
            && (self.fenced
                || matches!(self.json[0], b'\\' | b'`')
                || self.switches.allows(Repair::UnquotedRootString))
    }

    /// How much of the text is read.
    pub(super) fn passed(&self) -> usize {
        self.stand.at
    }

    /// The root is a placeholder such as `{{name}}`, or words of a sentence.
    pub(super) fn is_prose(&self) -> bool {
        self.stand.signs == Signs::Prose
    }

    /// The root is a list or object the source never bracketed.
    fn is_unbraced(&self) -> bool {
        self.stand.brackets != Brackets::Written
    }

    /// The root holds more than its values show: a key without a value, an item a limit left out.
    fn found_key(&mut self) {
        if matches!(self.stand.signs, Signs::None | Signs::Bare) {
            self.stand.signs = Signs::Named;
        }
    }

    /// A brace where the first key of the root belongs makes the root a template.
    fn judge_template(&mut self) {
        if self.stand.open == 0 && self.vals.len() == 1 {
            self.stand.signs = Signs::Prose;
        }
    }

    /// A record in a list without brackets makes it data, whatever its first item is.
    fn judge_list(&mut self) {
        let record = |val: &Val| kind_of(val.tag) == Kind::Object && val.tag >> 8 > 0;
        if self.stand.brackets == Brackets::MissingAroundWords && self.vals.iter().any(record) {
            self.stand.brackets = Brackets::Missing;
        }
    }

    fn in_object(&self) -> bool {
        self.stand.open != NONE && kind_of(self.vals[self.stand.open].tag) == Kind::Object
    }

    fn in_tuple(&self) -> bool {
        self.stand.open != NONE
            && self.vals[self.stand.open].tag as u8 == Kind::Array as u8 | OTHER_CLOSER as u8
    }

    /// A key stands written and waits for its value.
    fn key_pending(&self) -> bool {
        matches!(self.stand.want, Want::Colon) || self.stand.want == Want::Value && self.in_object()
    }

    /// Whether the root carries a mark of data: a member, a string, or more than one value. Follows
    /// the chain of only children, so `[[[1]]]` in prose stays prose.
    pub(super) fn marked(&self) -> bool {
        if self.stand.brackets == Brackets::MissingAroundWords || self.stand.signs == Signs::Prose {
            return false;
        }
        let mut at = 0;
        loop {
            let tag = self.vals[at].tag;
            match kind_of(tag) {
                // A limit left an item out.
                Kind::Array if self.stand.signs == Signs::Named => return true,
                Kind::Object => {
                    return tag >> 8 > 0 || self.stand.signs != Signs::None || self.key_pending();
                }
                Kind::Array => match tag >> 8 {
                    0 => return false,
                    1 if at + 1 < self.vals.len() => at += 1,
                    _ => return true,
                },
                Kind::Str => return at > 0,
                _ => return false,
            }
        }
    }

    /// Reads the root. `alone`: a word, a number or a string counts too, since nothing but it stands
    /// here. `None`: nothing starts here.
    pub(super) fn root(&mut self, alone: bool) -> Option<End> {
        match self.json[0] {
            byte @ (b'{' | b'[') => {
                self.stand.spelled = true;
                if let Some((stop, depth_left)) = self.left.take() {
                    self.stand.depth = self.max_depth - depth_left;
                    // It read trailing commas where the caller allows that repair.
                    if stop.open == NONE {
                        (self.stand.at, self.stand.last_end) = (stop.at, stop.at);
                        self.stand.want = Want::Comma;
                        if self.closed_early(stop.at - 1) {
                            return Some(self.members());
                        }
                    } else {
                        self.stopped(&stop, &PassedComments::default(), 0);
                    }
                } else {
                    self.open(byte == b'{', 0);
                }
            }
            _ if !alone => return None,
            byte => {
                if self.must_pause() {
                    return Some(End::Paused);
                }
                if let Some(read) = self.quoted(false) {
                    self.stand.spelled = byte == b'"';
                    self.vals.push(read.value);
                    self.stand.at = read.end;
                    self.stand.last_end = read.end;
                    if read.cut {
                        // An apostrophe nothing closes is how prose starts: `'tis the season`.
                        // More text may still close it.
                        if byte == b'\'' && !(self.arriving() && !self.stops()) {
                            if !self.switches.allows(Repair::UnquotedRootString) {
                                return None;
                            }
                            self.note_for(Repair::UnquotedRootString, 0, Doc::ROOT);
                        }
                        return Some(End::Cut { string: true });
                    }
                } else {
                    let read = self.scalar();
                    if matches!(read, Read::Cut { .. }) || self.stand.at == 0 {
                        return None;
                    }
                    // Where the text ends decides whether `a"/` holds a comment or goes on.
                    self.stand.at_the_end |= self.text_arrives();
                    // `NaN` switched off is one text, and the value it names.
                    self.stand.spelled = self.item_at(0)
                        && (kind_of(self.vals[0].tag) != Kind::Str
                            || !self.log.refusals.is_empty());
                }
            }
        }
        if self.stand.open == NONE && !self.reopen_root() {
            return Some(End::Closed(self.stand.at));
        }
        Some(self.members())
    }

    /// Whether the root that was read is over at its closer, whatever follows.
    pub(super) fn ends_apart(&self) -> bool {
        self.apart
            && matches!(self.json[0], b'{' | b'[')
            && !self.looked_past_the_text()
            && self.is_settled()
    }

    /// Whether the root may have met its closer too early (`{"a"=:1}, b: 2}`): an object whose
    /// structure was damaged. One spelled as another language spells it was closed on purpose.
    pub(super) fn may_have_closed_early(&self) -> bool {
        self.json[0] == b'{' && (self.stand.broken || !self.log.refusals.is_empty())
    }

    /// The finished root is the first item of a list, or the first key of an object, that the source
    /// never bracketed (`{..},{..}`, `"a": 1, "b": 2`).
    fn reopen_root(&mut self) -> bool {
        // Its values move, and what they were read from is gone or was handed out.
        #[cfg(feature = "select")]
        let handed = self.has_handed();
        #[cfg(not(feature = "select"))]
        let handed = false;
        if self.let_go || handed || self.ends_apart() {
            return false;
        }
        // A root filter judges each root alone.
        let list = self.byte(self.stand.at) == Some(b',')
            && self.stand.spelled
            && !self.options.filters_roots()
            && self.item_at(self.stand.at + 1);
        let key = !list
            && !self.options.filters_roots()
            && kind_of(self.vals[0].tag) == Kind::Str
            && matches!(self.json[0], b'"' | b'\'')
            && form::colon_follows(self.units(self.stand.at), true) == Some(true);
        if !list && !key {
            return false;
        }
        // `[{..}], {..}]`: a closer is left for the list, so its first one came early.
        if list
            && self.json[0] == b'['
            && self.vals[0].tag as u8 == Kind::Array as u8
            && (self.stand.closed_by_items || {
                let left = self.closers_left();
                !self.fewer(left, 1)
            })
        {
            self.stand.closed_by_items = true;
            self.reopen(0);
            self.note(Repair::PrematureClose, self.stand.at - 1);
            self.stand.want = Want::Comma;
            self.stand.last_end = self.stand.at;
            return true;
        }
        self.wrapping();
        self.stand.brackets = if list && !self.marked() {
            Brackets::MissingAroundWords
        } else {
            Brackets::Missing
        };
        let kind = if list { Kind::Array } else { Kind::Object };
        let log = &mut self.log;
        // Only the old value moves. Layout before the root still belongs to
        // the root, including when a later chunk undoes this wrapper.
        let inside = |at: usize| at.cast_signed() >= log.start.cast_signed();
        let repairs = log
            .repairs
            .iter_mut()
            .filter(|r| inside(r.at))
            .map(|r| (&mut r.value, &mut r.path));
        let refusals = log
            .refusals
            .iter_mut()
            .filter(|r| inside(r.at))
            .map(|r| (&mut r.value, &mut r.path));
        for (value, path) in repairs.chain(refusals) {
            *value += 1;
            if list {
                path.insert(0, Step::Index(0));
            }
        }
        let limited = log.seldom.iter_mut().flat_map(|seldom| &mut seldom.limited);
        for (.., path) in limited.filter(|(_, at, _)| list && inside(*at)) {
            path.insert(0, Step::Index(0));
        }
        // Closed containers hold their size, not positions, so the values may move together.
        #[cfg(feature = "select")]
        if let Some(picks) = &mut self.picks {
            picks.start_over();
        }
        if let Some(places) = &mut self.places {
            places.insert(0, (0, 0));
        }
        if let Some(room) = &mut self.room {
            room.wrap_root();
        }
        self.vals.insert(
            0,
            Val {
                tag: u64::from(list) << 8 | kind as u64,
                payload: NONE as u64,
            },
        );
        self.note_for(Repair::MissingBrackets, 0, Doc::ROOT);
        self.stand.open = 0;
        self.stand.depth = 1;
        self.stand.unclosable = [None; 2];
        self.stand.rows = None;
        self.forget_kept_from(0);
        self.stand.want = if list { Want::Comma } else { Want::Colon };
        self.stand.key_at = 0;
        self.stand.last_end = self.stand.at;
        true
    }

    /// A backslash before structure (`\,`, `\]`) outside a string.
    fn escapes_delimiter(&self, at: usize) -> bool {
        self.json[at] == b'\\'
            && matches!(
                self.byte(at + 1),
                Some(b'[' | b']' | b'{' | b'}' | b',' | b':')
            )
    }

    /// Whether a value JSON spells starts at `at`, past layout.
    fn item_at(&self, at: usize) -> bool {
        crate::yy::recover::value_starts(
            |i| self.byte(i).map(u32::from),
            at,
            true,
            crate::yy::recover::literal_words(),
        ) == Some(true)
    }

    fn open(&mut self, object: bool, flags: u64) {
        if self.stand.open != NONE && flags & KEYLESS == 0 {
            self.save(self.stand.open);
            self.vals[self.stand.open].tag += 1 << 8;
        }
        let kind = if object { Kind::Object } else { Kind::Array };
        self.vals.push(Val {
            tag: kind as u64 | flags,
            payload: self.stand.open as u64,
        });
        self.stand.open = self.vals.len() - 1;
        self.stand.depth += 1;
        self.stand.flagged += usize::from(flags != 0);
        if flags & KEYLESS != 0 && self.stand.dropping.is_none() {
            self.stand.dropping = Some(self.stand.open);
        }
        self.stand.want = if object { Want::Key } else { Want::Value };
        self.stand.comma = None;
        if flags & OTHER_CLOSER == 0 || !object {
            self.stand.at += 1;
        }
    }

    fn close(&mut self) {
        let at = self.stand.open;
        let Val { tag, payload } = self.vals[at];
        self.save(at);
        if let Some(place) = self.places.as_mut().and_then(|places| places.get_mut(at)) {
            // Compared signed: its start may have been let go.
            let least = place.0.wrapping_add(1).cast_signed();
            place.1 = self.stand.last_end.cast_signed().max(least).cast_unsigned();
        }
        self.stand.flagged -= usize::from(tag & (OTHER_CLOSER | KEYLESS) != 0);
        self.vals[at] = Val {
            tag: tag & !(OTHER_CLOSER | KEYLESS),
            payload: (self.vals.len() - at) as u64,
        };
        self.stand.open = payload as usize;
        if self.is_doubled() {
            self.stand.doubled &= !(1 << (self.stand.depth - 1));
        }
        self.stand.depth -= 1;
        self.stand.want = Want::Comma;
        self.stand.comma = None;
        if tag & KEYLESS != 0 {
            self.drop_from(at);
            self.stand.rows = None;
            self.forget(at);
            self.stand.dropping = self.stand.dropping.filter(|&dropping| dropping != at);
        }
    }

    /// Opens the container at the cursor, or reads it only to drop it where it stands too deep:
    /// a `{}` in its place would be a value the input never had.
    fn open_value(&mut self, object: bool, flags: u64) {
        if self.stand.depth < self.max_depth || self.stand.dropping.is_some() {
            return self.open(object, flags);
        }
        let at = self.stand.at;
        if self.options.fail_fast {
            self.refuse(AzaJsonErrorKind::DepthBudget, None, at, self.vals.len());
            self.log.stopped = true;
        } else {
            self.cut_by_limit(AzaJsonRepairKind::DepthCut, at, self.path());
        }
        if self.in_object() {
            self.forget(self.vals.len() - 1);
            self.drop_from(self.vals.len() - 1);
            self.found_key();
        }
        self.open(object, flags | KEYLESS);
    }

    /// Notes that a limit of the caller's cut what stands at `at` out of the open container.
    fn cut_by_limit(
        &mut self,
        kind: AzaJsonRepairKind,
        at: usize,
        path: AzaJsonSourcePath<'static>,
    ) {
        let at = self.place(at);
        self.log.cut_by_limit(kind, at, || path.clone());
        if self.logging {
            let path = if self.lists_more() { path } else { Vec::new() };
            self.log_repair(kind, at, path, self.stand.open);
        }
    }

    /// Opens the last value, a closed container, again: its closer came early.
    fn reopen(&mut self, at: usize) {
        // Its closer is no text of the answer.
        self.forget_kept_from(self.after(at) - 1);
        self.save(at);
        self.vals[at].payload = self.stand.open as u64;
        self.stand.open = at;
        self.stand.depth += 1;
        self.stand.unclosable = [None; 2];
    }

    /// A scalar was written: it counts in the open container.
    fn placed(&mut self) {
        if self.stand.open != NONE {
            self.save(self.stand.open);
            self.vals[self.stand.open].tag += 1 << 8;
        }
        self.stand.want = Want::Comma;
        self.stand.comma = None;
        self.stand.last_end = self.stand.at;
        // A comma right after the value is read at once: the usual case, one trip round the loop
        // saved. A root without brackets decides at its commas whether it goes on.
        if self.byte(self.stand.at) == Some(b',') && !self.is_unbraced() && self.stand.open != NONE
        {
            self.comma();
        }
    }

    /// Reads the comma at the cursor after a finished value.
    fn comma(&mut self) {
        self.stand.comma = Some(self.stand.at);
        self.stand.want = if self.in_object() {
            Want::Key
        } else {
            Want::Value
        };
        self.stand.at += 1;
    }

    /// Removes the key that got no value.
    fn drop_key(&mut self) {
        self.forget(self.vals.len() - 1);
        if self.stand.open == Doc::ROOT {
            if self.stand.signs == Signs::None
                && !Self::starts_quoted_word(self.json[self.stand.key_at])
            {
                self.stand.signs = Signs::Bare;
            } else {
                self.found_key();
            }
        }
        self.note_for(Repair::DroppedMember, self.stand.key_at, self.stand.open);
        self.drop_from(self.vals.len() - 1);
        self.stand.want = Want::Comma;
    }

    /// Skips spaces and comments. `false`: the input ended.
    fn layout(&mut self) -> bool {
        use crate::chars::{KeyComment, key_comment};
        while let Some(&byte) = self.json.get(self.stand.at) {
            let get = |i: usize| self.byte(i).map(u32::from);
            let comment = match byte {
                b' ' | b'\t' | b'\n' | b'\r' => {
                    self.stand.at += 1;
                    continue;
                }
                // Where a value belongs these are text: a colour, markup.
                b'#' | b'<' if self.in_object() && !self.key_pending() => {
                    match key_comment(get, self.stand.at) {
                        KeyComment::Comment(end) => end,
                        KeyComment::No | KeyComment::Cut => return true,
                    }
                }
                b'/' => match self.byte(self.stand.at + 1) {
                    Some(b'/' | b'*') if self.kept.as_ref().is_some_and(|kept|
                        matches!(&kept.changes.open_comment, super::kept::OpenComment::Window(range)
                            if *range == (self.stand.at..self.json.len()))) => CommentEnd::Open(self.json.len()),
                    Some(kind @ (b'/' | b'*')) => comment_end(self.json, kind, self.stand.at + 2),
                    _ => return true,
                },
                0x21..=0x7f => return true,
                _ => match crate::chars::extra_whitespace_len(&self.json[self.stand.at..]) {
                    0 => return true,
                    n => {
                        self.note(Repair::NonJsonWhitespace, self.stand.at);
                        self.stand.at += n;
                        continue;
                    }
                },
            };
            let owner = if self.stand.want == Want::Comma && self.stand.open != NONE {
                self.stand.open
            } else {
                self.vals.len()
            };
            self.note_for(Repair::CommentRemoved, self.stand.at, owner);
            match comment {
                CommentEnd::Closed(end) => self.stand.at = end,
                CommentEnd::Open(end) => {
                    if let Some(kept) = &mut self.kept {
                        kept.changes.open_comment =
                            super::kept::OpenComment::Trailing(self.stand.at..end);
                    }
                    self.touched.set(true);
                    self.stand.at = end;
                    return false;
                }
            }
        }
        false
    }

    /// What is due between two tokens for a caller who asked for more than the value. `false`: a
    /// number or word that is left out may go on.
    #[inline(never)]
    fn between_tokens(&mut self) -> bool {
        if self.malformed_at < self.stand.at {
            self.list_malformed();
        }
        if self.room.is_some() {
            self.charge(false);
        }
        let passed = self.stand.passing == room::Passing::Nothing || self.pass();
        if self.places.is_some() {
            self.note_places();
        }
        self.settle();
        #[cfg(feature = "select")]
        if self.picks.is_some() {
            self.walk();
        }
        passed
    }

    /// Reads members and items until the root closes or the input ends.
    pub(super) fn members(&mut self) -> End {
        if let Some(written) = self.decoded_to.take()
            && self.resume_string(written.get())
        {
            return End::Paused;
        }
        // What a caller has to ask for, or damage brings, is asked about once and not per token:
        // none of it begins while members are read.
        #[cfg(feature = "select")]
        let picks = self.picks.is_some();
        #[cfg(not(feature = "select"))]
        let picks = false;
        let extra = picks
            || self.live.is_some()
            || self.room.is_some()
            || self.places.is_some()
            || self.malformed_at != usize::MAX;
        debug_assert!(
            extra || self.stand.within.is_none() && self.stand.passing == room::Passing::Nothing
        );
        loop {
            let passed = !extra || self.between_tokens();
            // Whether this is data at all may still be open: then the read goes on to find out.
            if self.log.stopped && (self.log.limit().is_some() || self.is_settled()) {
                return End::Stopped;
            }
            if !passed {
                return End::Cut { string: false };
            }
            // A list or object without brackets goes on only while a comma joins the next item.
            if self.is_unbraced() && self.stand.depth == 1 && self.stand.want == Want::Comma {
                if self.through != ReadThrough::Root {
                    self.judge_list();
                    self.close();
                    return End::Closed(self.stand.last_end);
                }
                let touching = self.byte(self.stand.last_end) == Some(b',');
                let closer = if self.in_object() { b'}' } else { b']' };
                let rest = self.json[self.stand.last_end..].trim_ascii_start();
                let goes_on = if self.in_object() {
                    // The end may cut the next key before its colon: `"a": 1, "b`.
                    form::early_brace(self.units(self.stand.last_end), false).unwrap_or_else(|| {
                        self.touched.set(true);
                        rest.len() > 1 && !rest[1..].trim_ascii_start().is_empty()
                    })
                } else {
                    touching && self.item_at(self.stand.last_end + 1)
                };
                if !goes_on && rest.first() != Some(&closer) {
                    if touching && rest[1..].trim_ascii_start().is_empty() {
                        self.touched.set(true);
                        return End::Cut { string: false };
                    }
                    self.judge_list();
                    self.close();
                    return End::Closed(self.stand.last_end);
                }
            }
            let allowed = !self.log.stopped;
            let within = extra && self.stand.within.is_some();
            let before = self.stand.at;
            if !within && !self.layout() {
                return End::Cut { string: false };
            }
            // Past the comment that stopped it the clean loop gets further.
            self.stand.ready |= self.stand.at > before;
            // A comment was the last error allowed: stop here, wherever a paused read goes on.
            if allowed && self.log.stopped && self.is_settled() {
                return End::Stopped;
            }
            if self.stand.at >= self.reach {
                return End::Paused;
            }
            let at = self.stand.at;
            if extra {
                if !within {
                    self.stand.began = None;
                }
                self.token_at = self.stand.began.unwrap_or(at);
                if let Some(room) = &mut self.room {
                    room.cut = None;
                }
                self.token_rests = self.touched.get();
            }
            if self.stand.wait == 0
                && self.stand.ready
                // Once the error budget runs out, only read enough to
                // distinguish data from prose. A clean run could consume
                // an arbitrary number of extra items up to the chunk edge.
                && !self.log.stopped
                && self.unlisted
                && self.options.repair_broken
                && (!extra || self.room.is_none() && !within)
                && self.clean_from(self.json[at])
            {
                self.stand.ready = false;
                let written = self.vals.len();
                let closed = if extra && self.places.is_some() {
                    self.clean_with_places()
                } else if self.logging {
                    self.clean_logged()
                } else {
                    self.clean(None)
                };
                if !self.source.utf8 {
                    self.mark_lone(written);
                }
                if self.decoded_to.is_some() {
                    return End::Paused;
                }
                self.stand.backoff = if self.vals.len() <= written {
                    (self.stand.backoff * 2 + 1).min(31)
                } else {
                    0
                };
                self.stand.wait = self.stand.backoff;
                if closed {
                    if self.closed_early(self.stand.at - 1) || self.reopen_root() {
                        continue;
                    }
                    return End::Closed(self.stand.at);
                }
                continue;
            }
            // The clean reader already respects the window. Only recovery
            // needs to look for a delimiter before taking a token whole.
            if self.must_pause() {
                return End::Paused;
            }
            self.stand.ready = true;
            self.stand.wait = self.stand.wait.saturating_sub(1);
            match self.json[at] {
                _ if within => {
                    if let Read::Cut { string } = self.value() {
                        if self.room.is_some() {
                            self.charge(true);
                        }
                        #[cfg(feature = "select")]
                        if self.picks.is_some() {
                            self.pick_arriving(string);
                        }
                        return End::Cut { string };
                    }
                }
                b',' => {
                    if self.key_pending() {
                        self.drop_key();
                        // The comma joins what follows to it, as it would behind a value.
                        self.stand.last_end = self.json[..at].trim_ascii_end().len();
                    }
                    if self.stand.want == Want::Comma {
                        self.comma();
                    } else {
                        self.note(Repair::TrailingComma, at);
                        self.stand.at += 1;
                    }
                }
                b':' => self.colon(),
                b'=' if self.stand.want == Want::Colon => {
                    self.note(Repair::MissingColon, at);
                    self.stand.at += 1 + usize::from(self.byte(at + 1) == Some(b'>'));
                    self.stand.want = Want::Value;
                }
                byte @ (b'}' | b']') => {
                    if self.closer(byte) {
                        if !self.reopen_root() {
                            return End::Closed(self.stand.at);
                        }
                        self.stand.last_end = self.stand.at;
                    }
                }
                // A delimiter escaped as if it stood in a string.
                b'\\' if self.escapes_delimiter(at) => {
                    self.note(Repair::EscapedDelimiter, at);
                    self.stand.at += 1;
                }
                b')' if self.in_tuple() => {
                    self.before_close();
                    self.stand.at += 1;
                    self.stand.last_end = self.stand.at;
                    self.close();
                }
                byte => {
                    let read = if self.in_object() && !self.key_pending() {
                        if matches!(byte, b'{' | b'[') {
                            if let Some(end) = self.keyless(byte) {
                                return end;
                            }
                            continue;
                        }
                        if byte == b'"'
                            && let Some(brace) = self.key_cut_by_a_new_start()
                        {
                            self.note_for(Repair::DroppedMember, at, self.stand.open);
                            return self.end_before(brace);
                        }
                        self.key()
                    } else {
                        self.value()
                    };
                    match read {
                        Read::Done if self.stand.at > at || self.stand.open == NONE => {}
                        // No rule reads this byte: a stray mark between tokens.
                        Read::Done => {
                            self.note_for(Repair::DroppedMember, at, self.stand.open);
                            self.stand.at += 1;
                        }
                        Read::Cut { string } => {
                            if !extra {
                                return End::Cut { string };
                            }
                            if self.room.is_some() {
                                self.charge(true);
                                if self.log.limit().is_some() {
                                    return End::Stopped;
                                }
                            }
                            if self.stand.passing != room::Passing::Nothing {
                                continue;
                            }
                            #[cfg(feature = "select")]
                            if self.picks.is_some() {
                                self.pick_arriving(string);
                            }
                            return End::Cut { string };
                        }
                    }
                }
            }
        }
    }

    fn colon(&mut self) {
        let at = self.stand.at;
        self.stand.at += 1;
        if self.stand.want == Want::Colon {
            self.stand.want = Want::Value;
            return;
        }
        let item = self.vals.len() - 1;
        // A string item with a colon after it is a key. An array an object's member left open ends
        // before it (`{"a":[1,"b":2}`); else one object holds the members until the array's `]`.
        #[cfg(feature = "select")]
        let begun = self.picks.as_ref().is_some_and(|picks| picks.has_begun());
        #[cfg(not(feature = "select"))]
        let begun = false;
        if self.stand.want == Want::Comma
            && !begun
            && !self.in_object()
            && kind_of(self.vals[item].tag) == Kind::Str
            // A comment can end in a quote while the last slot belongs
            // to a closed child. Only the token boundary identifies the item.
            && self.json[..at].trim_ascii_end().len() == self.stand.last_end
            && self.json[..self.stand.last_end].last() == Some(&b'"')
        {
            let key = self.vals[item];
            self.drop_from(item);
            self.save(self.stand.open);
            self.vals[self.stand.open].tag -= 1 << 8;
            let parent = self.vals[self.stand.open].payload as usize;
            if parent != NONE && kind_of(self.vals[parent].tag) == Kind::Object {
                self.note(Repair::UnclosedArray, at);
                if let Some(&(key, _)) = self.places.as_ref().and_then(|places| places.get(item)) {
                    self.stand.last_end = match self.json.get(..key).map(<[u8]>::trim_ascii_end) {
                        Some(items) => items.strip_suffix(b",").unwrap_or(items).len(),
                        // The text before the key was let go.
                        None => key,
                    };
                }
                self.close();
            } else {
                self.note(Repair::MembersInArray, at);
                self.stand.at -= 1;
                self.open(true, OTHER_CLOSER);
                self.stand.at += 1;
            }
            self.vals.push(key);
            self.stand.want = Want::Value;
            return;
        }
        self.note(Repair::ExtraColon, at);
    }

    /// What stands unfinished before a closer: a key with no value, a comma with no item.
    fn before_close(&mut self) {
        if self.key_pending() {
            self.drop_key();
        }
        if let Some(comma) = self.stand.comma {
            self.note_for(Repair::TrailingComma, comma, self.stand.open);
        }
    }

    /// Reads `}` or `]`; whether the root closed.
    fn closer(&mut self, byte: u8) -> bool {
        let at = self.stand.at;
        let before = self.stand.last_end;
        let object = self.in_object();
        let tag = self.vals[self.stand.open].tag;
        // A comma promised another item and the input ends here: nothing shows the text is whole.
        let promised = self.stand.comma.is_some() && self.json[at + 1..].trim_ascii().is_empty();
        if promised {
            self.touched.set(true);
        }
        self.before_close();
        self.stand.at += 1;
        if self.is_doubled() && byte == b'}' {
            let next = self.byte(self.stand.at);
            if next.is_none() {
                self.touched.set(true);
            }
            self.stand.at += usize::from(next == Some(b'}'));
        }
        self.stand.last_end = self.stand.at;
        if byte == b'}' && object || byte == b']' && !object && tag & OTHER_CLOSER == 0 {
            self.close();
            return self.stand.open == NONE && !self.closed_early(at);
        }
        if byte == b']' && object && tag & OTHER_CLOSER != 0 {
            self.close();
            self.close();
            return self.stand.open == NONE;
        }
        // The closer of another container. Either the inner ones lost theirs, or this one is
        // mistyped, or it is stray: the closers left in the input decide which reading balances.
        let left = self.closers_left();
        let wanted = |tag: u64| (kind_of(tag) == Kind::Object) == (byte == b'}');
        let (mut outer, mut levels) = (self.vals[self.stand.open].payload as usize, 2);
        let none = &mut self.stand.unclosable[usize::from(byte == b'}')];
        while outer != NONE && !wanted(self.vals[outer].tag) {
            outer = if none.is_some_and(|known| outer <= known) {
                NONE
            } else {
                self.vals[outer].payload as usize
            };
            levels += 1;
        }
        if outer == NONE {
            *none = Some(self.stand.open);
        }
        if !promised && outer != NONE && self.fewer(left, self.stand.depth as i64 - levels + 1) {
            while self.stand.open != outer {
                let kind = if self.in_object() {
                    Repair::UnclosedObject
                } else {
                    Repair::UnclosedArray
                };
                self.note_for(kind, at, self.stand.open);
                self.stand.last_end = before;
                self.close();
            }
            self.stand.last_end = self.stand.at;
            self.close();
            return self.stand.open == NONE && !self.closed_early(at);
        }
        self.note_for(Repair::BracketMismatch, at, self.stand.open);
        if self.fewer(left, self.stand.depth as i64) {
            self.close();
        } else {
            self.stand.want = Want::Comma;
            self.stand.comma = None;
        }
        self.stand.open == NONE
    }

    /// The root object's `}` at `at` came early: a member follows it. Opens the root again.
    fn closed_early(&mut self, at: usize) -> bool {
        if kind_of(self.vals[0].tag) != Kind::Object || !self.member_follows() {
            return false;
        }
        self.reopen(0);
        self.note(Repair::PrematureClose, at);
        self.stand.last_end = self.stand.at;
        true
    }

    /// Whether a quoted key or the closer comes next at `at`, past white space.
    fn holds_members(&self, at: usize) -> bool {
        let next = self.json[at..].trim_ascii_start().first();
        if next.is_none() {
            self.touched.set(true);
        }
        matches!(next, Some(b'"' | b'\'' | b'}'))
    }

    /// Whether the open container's brace was doubled.
    fn is_doubled(&self) -> bool {
        self.stand.doubled != 0
            && self.stand.depth <= 64
            && self.stand.doubled >> (self.stand.depth - 1) & 1 != 0
    }

    /// Whether the clean loop can read on from the cursor, where `byte` stands.
    fn clean_from(&self, byte: u8) -> bool {
        // Inside a container it does not know, or at the top of a root without brackets, it may
        // only read a container of its own.
        let own = self.vals[self.stand.open].tag & (OTHER_CLOSER | KEYLESS) == 0
            && !self.is_doubled()
            && !(self.is_unbraced() && self.stand.depth == 1);
        own && match self.stand.want {
            Want::Comma => matches!(byte, b',' | b'}' | b']'),
            Want::Key => matches!(byte, b'"' | b'\'' | b'_' | b'a'..=b'z' | b'A'..=b'Z'),
            Want::Value => matches!(
                byte,
                b'"' | b'\'' | b'{' | b'[' | b'-' | b'0'
                    ..=b'9' | b't' | b'f' | b'n' | b'T' | b'F' | b'N'
            ),
            Want::Colon => false,
        }
    }

    /// Reads on with the clean loop until it refuses a byte, and takes over its state there.
    /// `true`: the root closed. `last_repair` learns where the last one it
    /// repaired in passing ends.
    #[inline(never)]
    fn clean(&mut self, mut last_repair: Option<&mut usize>) -> bool {
        loop {
            match self.clean_held(last_repair.as_deref_mut()) {
                Clean::Closed => return true,
                Clean::Refused => return false,
                // A long string is most of a model's reply, and the clean loop reads one several times
                // faster than [`Self::judged`]. It starts such a string over, so eight times as much
                // is held each time: what it reads again is a seventh of the string.
                Clean::CutByWindow => self.hold(self.held.saturating_mul(8).min(self.reach)),
            }
        }
    }

    /// [`Self::clean`] over the text held now.
    #[inline(always)]
    fn clean_held(&mut self, last_repair: Option<&mut usize>) -> Clean {
        // Among containers it does not know it reads the innermost one alone, as if a root.
        let alone = self.stand.flagged > 0 || self.stand.doubled != 0 || self.is_unbraced();
        self.save_open();
        let (top, parent) = (self.stand.open, self.vals[self.stand.open].payload);
        if alone {
            self.vals[top].payload = NONE as u64;
        }
        let written = self.vals.len();
        // The loop refuses the token the window's end cuts, which is then read from the input: the
        // cursor stands near that end when it is time to take in more.
        self.hold(
            (self.stand.at + MAX_SHORT)
                .min(self.json.len())
                .min(self.reach),
        );
        let window = self.clean_window().min(self.reach);
        if window < self.held {
            self.text[window..window + PAD].fill(0);
        }
        let base = self.text.as_mut_ptr();
        // SAFETY: `text` starts with `held` bytes of the input and `PAD` zeros, and nothing grows it
        // while the reader holds these pointers. The cursor is inside those bytes, and in front of the
        // window's end, behind which `PAD` zeros stand too.
        let (cur, end) = unsafe { (base.add(self.stand.at), base.add(window)) };
        // What is read to be dropped has no depth to keep to.
        let depth_left = if self.stand.dropping.is_some() {
            usize::MAX / 2
        } else {
            self.max_depth.saturating_sub(self.stand.depth)
        };
        let mut passed = PassedComments::default();
        // What the loop repairs in passing is told afterwards or to nobody. Others who follow the read
        // token by token have it stop at each.
        let in_place = !self.logging || last_repair.is_some();
        let mut reader = Reader::<false, false, false> {
            base,
            end,
            vals: &mut self.vals,
            depth_left,
            high: false,
            lone: false,
            last_length: super::LastLength::default(),
            blocks_from: self.blocks_from,
            trailing: in_place && self.switches.allows(Repair::TrailingComma),
            stop: Stop::NEVER,
            comments: Some(&mut passed),
            changes: match (&mut self.kept, last_repair) {
                (Some(kept), _) => Noting::Edits(&mut kept.changes),
                (None, Some(end)) => Noting::LastEnd(end),
                (None, None) => Noting::Nothing,
            },
        };
        let from = Stop {
            at: self.stand.at,
            open: top,
            len: reader.vals[top].tag >> 8,
            want: self.stand.want,
            touched: 0,
            written: 0,
            loose: if in_place { self.in_place } else { 0 },
        };
        let closed = reader.containers::<true>(cur, &from);
        let (stop, left, lone) = (reader.stop, reader.depth_left, reader.lone);
        self.blocks_from = reader.blocks_from;
        self.restore(window, self.held.min(window + PAD));
        self.stand.depth = self.stand.depth + depth_left - left;
        let before = (self.stand.comma.take(), self.stand.last_end);
        if let Some(cur) = closed {
            // SAFETY: the clean loop returns a position inside the text it was given.
            self.stand.at = unsafe { cur.offset_from(base) } as usize;
            self.stand.last_end = self.stand.at;
            self.stand.want = Want::Comma;
            self.stand.open = if alone { parent as usize } else { NONE };
            if self.kept.is_some() {
                self.keep_source(&from, written, &passed);
            }
            return if self.stand.open == NONE {
                Clean::Closed
            } else {
                Clean::Refused
            };
        }
        if alone {
            self.vals[top].payload = parent;
        }
        // Only a work budget leaves an unfinished token in our custody.
        // Views, source edits and filters need their own original bytes.
        if window == self.reach
            && window == self.held
            && window < self.json.len()
            && stop.touched == window
            && stop.at < stop.written
            && matches!(stop.want, Want::Key | Want::Value)
            && self.json[stop.at] == b'"'
            && !lone
            && self.live.is_none()
            && self.kept.is_none()
            && !self.options.filters_text()
        {
            self.decoded_to = core::num::NonZeroUsize::new(stop.written);
        }
        self.stopped(&stop, &passed, written);
        if stop.at == from.at {
            // It read nothing. Looking back meets the comment before the cursor, which may hide a
            // comma or end in one.
            self.stand.comma = before.0;
            if self.stand.comma.is_some() {
                self.stand.last_end = before.1;
            }
        }
        if self.kept.is_some() {
            self.keep_source(&from, written, &passed);
        }
        // Text a setting hides ends the window earlier, and a read that pauses may take in no more.
        let more = window == self.held && window < self.reach.min(self.json.len());
        if more && stop.touched >= window && self.json[self.stand.at] == b'"' {
            Clean::CutByWindow
        } else {
            Clean::Refused
        }
    }

    /// [`Self::clean`] for a caller who is told where values stand, which the loop itself does not
    /// note: what it read is walked once more, and that costs a tenth of reading it by tokens.
    #[cold]
    #[inline(never)]
    fn clean_with_places(&mut self) -> bool {
        let mut opened = Vec::new();
        let mut around = self.stand.open;
        while around != NONE {
            opened.push(around);
            around = self.vals[around].payload as usize;
        }
        opened.reverse();
        let (at, written) = (self.stand.at, self.vals.len());
        let closed = self.clean(None);
        let (last_end, comma) = self.note_clean_places(at, written, opened);
        #[cfg(feature = "select")]
        if closed && self.picks.is_some() {
            // Behind its closer the root may yet turn out to be prose, and what it holds would wait
            // for that. So the parts leave first, and the closer is read by itself.
            self.reopen(0);
            self.stand.at -= 1;
            (self.stand.last_end, self.stand.comma) = (last_end, comma);
            if comma.is_some() {
                self.stand.want = if self.in_object() {
                    Want::Key
                } else {
                    Want::Value
                };
            }
            return false;
        }
        let _ = (last_end, comma);
        closed
    }

    /// Notes what the clean loop read from `from` on, where `written` values stood, as text the
    /// answer keeps.
    #[cold]
    #[inline(never)]
    fn keep_source(&mut self, from: &Stop, written: usize, passed: &PassedComments) {
        let mut part = KeptPart::from(from.at, written, from.open, from.want == Want::Comma);
        // A key still without its value may yet be dropped, its comma with it.
        let key = self.stand.open != NONE && self.key_pending();
        part.to = self.stand.last_end;
        if key {
            part.to = passed.token_end(self.json, self.stand.key_at);
            if self.json[..part.to].last() == Some(&b',') {
                part.to = passed.token_end(self.json, part.to - 1);
            }
        }
        part.values = self.vals.len() - usize::from(key);
        let mut around = self.stand.open;
        while around != NONE && around >= written {
            around = self.vals[around].payload as usize;
        }
        part.around = around;
        let filled = self.stand.open == NONE || self.vals[self.stand.open].tag >> 8 > 0;
        part.separator = filled.then_some(b',');
        let (vals, mut inner) = (&self.vals, self.stand.open);
        let opened = core::iter::from_fn(|| {
            let at = inner;
            (at != around).then(|| {
                inner = vals[at].payload as usize;
                at
            })
        });
        let Some(kept) = &mut self.kept else {
            return;
        };
        if part.to > part.at && part.values >= written {
            kept.add(part, opened);
        } else {
            kept.add_nothing();
        }
    }

    /// The values from `at` on are no longer what the source spells.
    #[inline(always)]
    fn forget_kept_from(&mut self, at: usize) {
        if let Some(kept) = &mut self.kept {
            kept.forget_from(at);
        }
    }

    /// Takes over where the clean loop stopped, having found `written` values.
    fn stopped(&mut self, stop: &Stop, passed: &PassedComments, written: usize) {
        self.stand.open = stop.open;
        self.stand.want = stop.want;
        self.stand.at = stop.at;
        let tag = &mut self.vals[self.stand.open].tag;
        *tag = stop.len << 8 | *tag & 0xff;
        if self.decoded_to.is_some() {
            self.unclosed_to = stop.touched;
        } else if stop.written != stop.touched {
            self.restore(stop.at, stop.touched);
        } else if stop.touched == self.reach && stop.at < stop.touched {
            // An unescaped run reached the budget. Its bytes are intact
            // and none can close the token, even on cancellation.
            self.unclosed_to = stop.touched;
        }
        let json = self.json;
        self.stand.last_end = passed.token_end(json, self.stand.at);
        let before = &json[..self.stand.last_end];
        // What follows a string decides where it ended, and what follows a word or number whether
        // it was one: such a token is read again here. One recovery had read itself stays.
        let scalar = self.stand.want == Want::Comma && !matches!(before.last(), Some(b'}' | b']'));
        if self.vals.len() > written && (scalar || self.stand.want == Want::Colon) {
            let Val { tag, payload } = self.vals[self.vals.len() - 1];
            let (from, len) = (payload as usize, (tag >> 8) as usize);
            self.stand.at = match kind_of(tag) {
                Kind::Str => {
                    if from + len + 1 != before.len() {
                        self.restore(from, before.len());
                    }
                    from - 1
                }
                Kind::Number => from,
                Kind::False => before.len() - 5,
                _ => before.len() - 4,
            };
            self.drop_from(self.vals.len() - 1);
            if scalar {
                self.save(self.stand.open);
                self.vals[self.stand.open].tag -= 1 << 8;
                self.stand.want = Want::Value;
            } else {
                self.stand.want = Want::Key;
            }
            self.stand.last_end = passed.token_end(json, self.stand.at);
        }
        if self.key_pending() {
            // The text of a key from before may have been let go, and where it stood is known.
            if self.vals.len() == written {
                return;
            }
            let text = self.vals[self.vals.len() - 1].payload as usize;
            self.stand.key_at = text - usize::from(matches!(json[text - 1], b'"' | b'\''));
        } else if self.stand.want != Want::Comma
            && json[..self.stand.last_end].last() == Some(&b',')
        {
            let comma = self.stand.last_end - 1;
            self.stand.comma = Some(comma);
            self.stand.last_end = passed.token_end(json, comma);
        }
    }

    /// Puts back the source bytes of a string decoded in place.
    fn restore(&mut self, from: usize, to: usize) {
        if from < to {
            self.text[from..to].copy_from_slice(&self.json[from..to]);
        }
    }

    /// Whether a comma, a key and its colon follow the cursor.
    fn member_follows(&self) -> bool {
        let rest = self.json[self.stand.at..].trim_ascii_start();
        form::early_brace(self.units(self.json.len() - rest.len()), true) == Some(true)
    }

    /// Whether how the value was read rests on where the text ends, a list or object without
    /// brackets included: a comma may yet join its next item.
    pub(super) fn looked_past_the_text(&self) -> bool {
        self.stand.at_the_end || self.is_unbraced()
    }

    /// Closers minus openers after the cursor, strings left out.
    fn closers_left(&mut self) -> i64 {
        self.stand.at_the_end = true;
        if let Some(left) = self.closers_so_far() {
            return left;
        }
        self.touched.set(true);
        let left = match self.rest {
            Some((from, net)) if from <= self.stand.at => {
                let mut passed = Closers::from(from);
                passed.count_on(&self.json[..self.stand.at]);
                net - passed.net
            }
            _ => self.count_closers().net,
        };
        self.rest = Some((self.stand.at, left));
        left
    }

    /// The closers from the cursor to the end of the text, or what a value before this one counted.
    fn count_closers(&mut self) -> Closers {
        if let Some(ahead) = &mut self.ahead
            && ahead.go_on(self.json, self.stand.at)
            && let Some(left) = ahead.left(self.json)
        {
            return left;
        }
        let mut closers = Closers::from(self.stand.at);
        closers.count_on(self.json);
        self.ahead = Some(Box::new(ClosersAhead::new(self.stand.at, closers)));
        closers
    }

    /// An opener where a key belongs. `Some`: it starts another root, so this one ends before it.
    fn keyless(&mut self, byte: u8) -> Option<End> {
        let at = self.stand.at;
        let before = self.json[..at].trim_ascii_end();
        // `{"rows":[[1,2]], [3,4]]}`: the rows' own `]` came early.
        if byte == b'['
            && let Some(early) = before.strip_suffix(b",").map(<[u8]>::trim_ascii_end)
            && early.last() == Some(&b']')
            && let Some(rows) = self.last_row_list()
        {
            self.note(Repair::PrematureClose, early.len() - 1);
            self.reopen(rows);
            self.stand.want = Want::Value;
            return None;
        }
        let parent = self.vals[self.stand.open].payload as usize;
        // `[{{"a":1}}]`, as a prompt template spells one object. A root is judged apart (`{{name}}`).
        if byte == b'{'
            && parent != NONE
            && self.vals[self.stand.open].tag >> 8 == 0
            && self.stand.depth <= 64
            && self.json[at - 1] == b'{'
            && self.holds_members(at + 1)
        {
            self.note_for(Repair::DroppedMember, at, self.stand.open);
            self.stand.doubled |= 1 << (self.stand.depth - 1);
            self.stand.at += 1;
            return None;
        }
        let in_array = parent != NONE && kind_of(self.vals[parent].tag) == Kind::Array;
        if !in_array
            && form::keyless_line(self.json[..at].iter().rev().map(|&b| u32::from(b)), true)
            && !self.holds_only_dropped()
        {
            self.judge_template();
            if self.is_prose() {
                // No data itself, it ends here: what the opener starts may be a value.
                self.close();
                return Some(End::Closed(at));
            }
            if byte == b'{' && self.starts_again(at) {
                return Some(self.end_before(at));
            }
            self.note_for(Repair::DroppedMember, at, self.stand.open);
            self.open(byte == b'{', KEYLESS);
            return None;
        }
        self.judge_template();
        // The object lost its `}`: the opener is the next item of the array around it, or a new root.
        // A comma already consumed before that opener separates array items.
        // Looking it up at last_end loses it when layout follows the last value.
        let separated = in_array && self.stand.comma.take().is_some();
        self.before_close();
        loop {
            self.note_for(Repair::UnclosedObject, at, self.stand.open);
            self.close();
            if self.stand.open == NONE {
                return Some(End::Closed(self.stand.last_end));
            }
            if !self.in_object() {
                if separated {
                    self.stand.want = Want::Value;
                }
                return None;
            }
        }
    }

    /// Whether the `{` at `brace` begins the whole root once more, as where a caller joins a reply that
    /// broke off and the next attempt: the first key in it is the root's own.
    fn starts_again(&self, brace: usize) -> bool {
        if kind_of(self.vals[0].tag) != Kind::Object || self.vals.len() < 3 {
            return false;
        }
        let name = self.bytes_of(1);
        let begun = self.json[brace + 1..].trim_ascii_start();
        let spelled = begun
            .strip_prefix(b"\"")
            .and_then(|key| key.strip_prefix(name));
        let Some(behind) = spelled.and_then(|key| key.strip_prefix(b"\"")) else {
            if begun.len() < name.len() + 2 {
                self.touched.set(true);
            }
            return false;
        };
        let colon = self.separates(self.json.len() - behind.len(), true);
        colon.is_some_and(|at| at < self.json.len())
    }

    /// Where the root begins once more inside the key at the cursor, whose quote the first key there
    /// seems to close (`{"id":1,"na{"id":1,"name":2}`): the text broke off in it. One that holds a colon
    /// lost no more than its closing quote.
    fn key_cut_by_a_new_start(&self) -> Option<usize> {
        let from = self.stand.at + 1;
        let quote = from + self.json[from..].iter().position(|&b| b == b'"')?;
        let cut = self.json[from..quote].trim_ascii_end();
        let key = cut.strip_suffix(b"{")?;
        let brace = from + key.len();
        (!key.contains(&b':') && self.starts_again(brace)).then_some(brace)
    }

    /// Closes all that is open before `at`, where the next root begins.
    fn end_before(&mut self, at: usize) -> End {
        self.before_close();
        while self.stand.open != NONE {
            let lost = if self.in_object() {
                Repair::UnclosedObject
            } else {
                Repair::UnclosedArray
            };
            self.note_for(lost, at, self.stand.open);
            self.close();
        }
        End::Closed(at)
    }

    /// Whether the caller drops every member of the open object: then the comma after them goes too,
    /// and what follows it is no member that lost its key.
    fn holds_only_dropped(&self) -> bool {
        if self.options.on_dangerous_key != crate::AzaJsonDangerousKeyPolicy::Drop {
            return false;
        }
        let mut key = self.stand.open + 1;
        while key < self.vals.len() && self.options.is_dangerous_bytes(self.bytes_of(key)) {
            key = self.after(key + 1);
        }
        key > self.stand.open + 1 && key >= self.vals.len()
    }

    /// The last member's value when it is an array whose last item is an array.
    fn last_row_list(&mut self) -> Option<usize> {
        let object = self.stand.open;
        let members = self.vals[object].tag >> 8;
        // Values hold no link to the one before, so the last is found by walking from the first,
        // or from where the last walk in this object ended.
        let gone = |at: usize| {
            let before = self.before.iter().find(|before| before.0 == at);
            before.map_or(0, |before| before.1)
        };
        let mut walk = self
            .stand
            .rows
            .filter(|walk| walk.object == object && walk.member <= members)
            .unwrap_or(RowWalk {
                object,
                member: 1 + gone(object),
                key: object + 1,
                item: self.items_at(object + 3) + gone(object + 2),
                row: object + 3,
            });
        if members == 0 {
            return None;
        }
        while walk.member < members {
            walk.key = self.after(walk.key + 1);
            walk.member += 1;
            walk.row = walk.key + 2;
            walk.item = self.items_at(walk.row) + gone(walk.key + 1);
        }
        let list = walk.key + 1;
        let Val { tag, .. } = *self.vals.get(list)?;
        if kind_of(tag) != Kind::Array || tag >> 8 == 0 {
            return None;
        }
        while walk.item < tag >> 8 {
            walk.row = self.after(walk.row);
            walk.item += self.items_at(walk.row);
        }
        self.stand.rows = Some(walk);
        // An item let go was no list, else its husk would stand here.
        let item = (walk.item == tag >> 8 && walk.row < self.after(list)).then_some(walk.row)?;
        #[cfg(feature = "select")]
        if self.was_handed(list) {
            return None;
        }
        (kind_of(self.vals[item].tag) == Kind::Array).then_some(list)
    }

    fn after(&self, at: usize) -> usize {
        let Val { tag, payload } = self.vals[at];
        match kind_of(tag) {
            Kind::Array | Kind::Object => at + payload as usize,
            _ => at + 1,
        }
    }

    fn missing_comma(&mut self) {
        if self.stand.want == Want::Comma {
            self.note(Repair::MissingComma, self.stand.at);
        }
    }

    fn key(&mut self) -> Read {
        let at = self.stand.at;
        self.missing_comma();
        if let Some(read) = self.quoted(true) {
            self.write_key(at, read.value, read.end);
            return if read.cut {
                Read::Cut { string: true }
            } else {
                Read::Done
            };
        }
        let end = self.word_end(true);
        if end == at {
            return Read::Done;
        }
        self.note(Repair::UnquotedKey, at);
        // `{a":1}`: the quote before the colon closes a key that lost its opening one.
        let stray = self.byte(end) == Some(b'"') && self.separates(end + 1, true).is_some();
        let after = end + usize::from(stray);
        let value = self.bare_key(end, after);
        self.write_key(at, value, after);
        Read::Done
    }

    fn write_key(&mut self, at: usize, value: Val, end: usize) {
        self.vals.push(value);
        self.stand.key_at = at;
        self.stand.at = end;
        self.stand.want = Want::Colon;
        self.stand.comma = None;
        if self.json.get(end) == Some(&b':') {
            self.stand.at += 1;
            self.stand.want = Want::Value;
        }
    }

    fn value(&mut self) -> Read {
        let at = self.stand.at;
        let byte = self.json[at];
        let object = self.in_object();
        if byte.is_ascii_digit() && self.stand.within.is_none() {
            self.expected();
            return self.scalar();
        }
        // Strings first: one followed by a colon is the next key, and the one waiting got no value.
        if let Some(read) = self.quoted(false) {
            #[cfg(feature = "select")]
            let begun = self.picks.as_ref().is_some_and(|picks| picks.has_begun());
            #[cfg(not(feature = "select"))]
            let begun = false;
            if object
                && !read.cut
                && !begun
                && !matches!(self.byte(read.end), Some(b',' | b'}'))
                && self
                    .separates(read.end, true)
                    .is_some_and(|i| i < self.json.len())
            {
                self.drop_key();
                self.restore(at, read.end);
                return self.key();
            }
            self.expected();
            self.vals.push(read.value);
            self.stand.at = read.end;
            self.placed();
            return if read.cut {
                Read::Cut { string: true }
            } else {
                Read::Done
            };
        }
        #[cfg(feature = "select")]
        if self.stand.within == Some(WORD) {
            return self.rest_of_word();
        }
        self.expected();
        match byte {
            b'{' | b'[' => {
                self.open_value(byte == b'{', 0);
                return Read::Done;
            }
            b'(' => {
                self.note(Repair::Tuple, at);
                self.open_value(false, OTHER_CLOSER);
                return Read::Done;
            }
            _ => {}
        }
        // Three bytes in either spelling.
        if matches!(byte, b'.' | 0xE2) {
            let _ = self.byte(at + 2);
        }
        if matches!(self.json.get(at..at + 3), Some(b"..." | b"\xE2\x80\xA6"))
            && self.separates(at + 3, false).is_some()
        {
            self.note(Repair::EllipsisRemoved, at);
            self.stand.at += 3;
            if object {
                self.drop_key();
            }
            self.stand.want = Want::Comma;
            return Read::Done;
        }
        if (byte.is_ascii_uppercase() || byte == b'n')
            && let Some(prefix @ 1..) = form::wrapper_call(self.units(at), true)
        {
            self.note(Repair::WrapperCall, at);
            self.stand.at += prefix;
            self.token_at = self.stand.at;
            self.call = true;
            let quoted = self.quoted(false);
            self.call = false;
            if let Some(read) = quoted {
                self.vals.push(read.value);
                self.stand.at = read.end;
                self.placed();
            } else {
                self.scalar();
            }
            self.note_places();
            while self.byte(self.stand.at).is_some_and(|b| b != b')') {
                self.stand.at += 1;
            }
            self.stand.at = (self.stand.at + 1).min(self.json.len());
            self.stand.last_end = self.stand.at;
            return Read::Done;
        }
        self.scalar()
    }

    /// A value starts where a colon or comma was expected.
    fn expected(&mut self) {
        if self.stand.want == Want::Colon {
            self.note(Repair::MissingColon, self.stand.at);
        }
        self.missing_comma();
    }

    /// A number, literal or bare word at the cursor.
    fn scalar(&mut self) -> Read {
        // What arrives next may go on with it: `1` of `12`, `tr` of `true`.
        if self.arriving() && !self.json[self.stand.at..].iter().any(ends_token) {
            self.touched.set(true);
            let begun = crate::scalars::cut_literal(&self.json[self.stand.at..], true);
            if !self.stops() || self.number_starts() || !matches!(begun, crate::scalars::Cut::Text)
            {
                self.arrives();
                return Read::Cut { string: false };
            }
        }
        if let Some(end) = self.number() {
            self.stand.at = end;
            self.placed();
            return Read::Done;
        }
        self.word()
    }

    fn write_number(&mut self, end: usize) {
        self.hold(end);
        self.vals.push(Val {
            tag: ((end - self.stand.at) as u64) << 8 | Kind::Number as u64,
            payload: self.stand.at as u64,
        });
    }

    fn number_starts(&self) -> bool {
        matches!(self.json[self.stand.at], b'0'..=b'9' | b'-' | b'+' | b'.')
    }

    /// Where the token at the cursor ends, spelled with what numbers in any language are made of.
    fn number_token(&self) -> Option<usize> {
        let at = self.stand.at;
        let get = |i: usize| self.byte(i).map_or(0, u32::from);
        let end = crate::number::token_end(self.json.len(), at, get);
        let follower = self.byte(end).map(u32::from);
        if !crate::chars::ends_scalar(follower)
            && crate::chars::extra_whitespace_len(&self.json[end..]) == 0
            && follower != Some(0x29)
            && !(follower.is_some() && self.escapes_delimiter(end))
        {
            return None;
        }
        Some(end)
    }

    /// Writes the number at the cursor and returns its end; `None` when a word stands there.
    fn number(&mut self) -> Option<usize> {
        let at = self.stand.at;
        if !self.number_starts() {
            return None;
        }
        let plain = check::number_end(self.json, at);
        if let Some(end) = plain
            && matches!(self.byte(end), Some(b',' | b'}' | b']' | b'\n'))
        {
            self.write_number(end);
            return plain;
        }
        let end = self.number_token()?;
        if plain == Some(end) {
            self.write_number(end);
            return plain;
        }
        let raw = partial_json_repair_kernels::utf8_text(&self.json[at..end])?;
        if end == self.json.len() && crate::number::unfinished(raw) {
            return None;
        }
        let (digits, mut kinds) = crate::number::normalized(raw)?;
        let as_text = crate::number::leading_zero_as_text(&mut kinds, self.switches);
        if as_text && self.stand.open == NONE {
            kinds[2] = Some(Repair::UnquotedRootString);
        }
        for kind in kinds.into_iter().flatten() {
            self.note(kind, at);
        }
        if as_text {
            let value = self.source_text(at, end);
            self.vals.push(value);
            self.stand.cut_word = end == self.json.len();
            return Some(end);
        }
        let start = self.spell_number(end, digits.as_bytes());
        self.vals.push(Val {
            tag: (digits.len() as u64) << 8 | BESIDE | Kind::Number as u64,
            payload: start as u64,
        });
        Some(end)
    }

    /// Writes how JSON spells the number that ends at `end`, and tells where that stands. In its own
    /// place in the text where it fits: what stands behind the text has to move whenever more of the
    /// text arrives, for each number and at each view, and a value that has any does not grow in place.
    fn spell_number(&mut self, end: usize, digits: &[u8]) -> usize {
        let at = self.stand.at;
        // A leading point needs a byte more. The one before belongs to no value, and
        // a number that ends there then reads as a longer one, which its length tells.
        let from = match (end - at).checked_sub(digits.len()) {
            Some(_) => Some(at),
            None if at + digits.len() == end + 1 => at.checked_sub(1),
            None => None,
        };
        if let Some(from) = from {
            self.hold(end);
            let to = from + digits.len();
            self.text[from..to].copy_from_slice(digits);
            if to < end {
                self.text[to] = b',';
            }
            return from;
        }
        let start = self.digits_at() + self.digits.len();
        self.digits.extend_from_slice(digits);
        // The number is parsed from this text up to its first byte that is no digit.
        self.digits.push(b',');
        start
    }

    fn write_literal(&mut self, value: crate::scalars::Literal) {
        use crate::scalars::Literal;
        let (kind, payload) = match value {
            Literal::Null => (Kind::Null, 0),
            Literal::Bool(false) => (Kind::False, 0),
            Literal::Bool(true) => (Kind::True, 0),
            Literal::NonJson(value) => (Kind::NonJson, value as u64),
        };
        self.vals.push(Val {
            tag: kind as u64,
            payload,
        });
    }

    /// Every string recovery reads passes here once it is decoded, so whatever asks for one (a path, a key
    /// policy, a view, a selection) gets it as the caller does: `text[from..to]` without what `safe_text`
    /// takes out. Where it ends then; `None`: nothing changed.
    fn clean_text(&mut self, from: usize, to: usize) -> Option<usize> {
        #[cfg(feature = "safe-text")]
        if self.options.safe_text && crate::chars::hides(&self.text[from..to]) {
            let end = crate::chars::clean(&mut self.text, from, to);
            self.text[end..to].fill(spelled::TAKEN);
            // The source spells another text.
            self.kept = None;
            return Some(end);
        }
        let _ = (from, to);
        None
    }

    /// Lists that [`Self::clean_text`] changed the string at the cursor, `text[from..end]` now.
    fn note_cleaned(&mut self, from: usize, end: usize) {
        if self.logging {
            self.keep(
                AzaJsonRepairKind::UnsafeText,
                self.stand.at,
                self.vals.len(),
            );
            // The path of a key ends in it.
            let named = (self.in_object() && self.stand.want == Want::Key).then(|| {
                Step::Key(crate::AzaJsonString::from_wtf8(
                    self.text[from..end].to_vec().into(),
                ))
            });
            let listed = self.log.repairs.len() <= self.options.max_diagnostics;
            if let Some(note) = self.log.repairs.last_mut()
                && listed
            {
                note.path.extend(named);
            }
        }
    }

    /// How far the loop that reads clean input may see, which cleans nothing: up to a hidden character or
    /// an escape that may spell one. That token is then read here.
    fn clean_window(&mut self) -> usize {
        #[cfg(feature = "safe-text")]
        if self.options.safe_text {
            if !self.plain_within.contains(&self.stand.at) {
                self.plain_within = self.stand.at
                    ..self.stand.at + crate::chars::plain_to(&self.json[self.stand.at..]);
            }
            return self.held.min(self.plain_within.end);
        }
        self.held
    }

    /// Marks the strings from value `from` on that hold a lone surrogate. The clean loop takes every
    /// string for text, and one such string must not have recovery read all the others.
    #[cold]
    fn mark_lone(&mut self, from: usize) {
        for val in &mut self.vals[from..] {
            let (at, len) = (val.payload as usize, (val.tag >> 8) as usize);
            if kind_of(val.tag) == Kind::Str
                && partial_json_repair_kernels::utf8_text(&self.text[at..at + len]).is_none()
            {
                val.tag |= u64::from(LONE);
            }
        }
    }

    /// Text exactly as the source spells it, but for [`Self::clean_text`].
    fn source_text(&mut self, from: usize, to: usize) -> Val {
        self.hold(to);
        let cleaned = self.clean_text(from, to);
        let end = cleaned.unwrap_or(to);
        if cleaned.is_some() {
            self.note_cleaned(from, end);
        }
        let lone = !self.source.utf8
            && partial_json_repair_kernels::utf8_text(&self.text[from..end]).is_none();
        Val {
            tag: ((end - from) as u64) << 8
                | Kind::Str as u64
                | if lone { u64::from(LONE) } else { 0 },
            payload: from as u64,
        }
    }

    /// Where the bare word at the cursor ends. A key also ends at a space, colon or `=`. A value runs
    /// to the end of its line or member, and over a call's balanced arguments.
    fn word_end(&self, key: bool) -> usize {
        let json = self.json;
        let mut end = self.stand.at;
        if key {
            // An identifier before its colon: the usual unquoted key.
            end += json[end..]
                .iter()
                .take_while(|&&c| c.is_ascii_alphanumeric() || c == b'_')
                .count();
            if json.get(end) == Some(&b':') {
                return end;
            }
        }
        let tuple = self.in_tuple();
        while let Some(c) = self.byte(end) {
            let stop = match c {
                b'\n' | b'\r' | b',' | b'"' | b'{' | b'}' | b'[' | b']' => true,
                b' ' | b'\t' | b':' | b'=' => key,
                b')' => tuple,
                b'/' => {
                    end > self.stand.at
                        && matches!(self.byte(end + 1), Some(b'/' | b'*'))
                        && (Self::space_before(&json[self.stand.at..end]) > 0
                            || matches!(&json[self.stand.at..end], b"true" | b"false" | b"null"))
                }
                // A stray escape before punctuation belongs to neither.
                b'\\' => self.byte(end + 1).is_some_and(|n| {
                    matches!(n, b'\n' | b'\r' | b',' | b'"' | b'{' | b'}' | b'[' | b']')
                        || key && n == b':'
                }),
                0x0b | 0x0c | 0x80.. => key && crate::chars::extra_whitespace_len(&json[end..]) > 0,
                _ => false,
            };
            if stop {
                break;
            }
            end += 1;
        }
        if key || tuple {
            return end;
        }
        // `new Date(2020, 0, 1)` stays one text: its commas are the call's.
        let parens = |bytes: &[u8]| {
            bytes.iter().fold(0_i32, |depth, &c| match c {
                b'(' => depth + 1,
                b')' => depth - 1,
                _ => depth,
            })
        };
        let mut depth = parens(&json[self.stand.at..end]);
        let mut i = end;
        while depth > 0 && i < json.len() && !matches!(json[i], b'\n' | b'\r') {
            depth += parens(&json[i..=i]);
            i += 1;
        }
        if i > end && (depth == 0 || i == json.len()) {
            end = i;
        }
        // The parenthesis scan uses raw bytes and can reach the edge
        // exactly at ')'. The next chunk can still extend the word.
        if end == json.len() {
            self.touched.set(true);
        }
        end
    }

    /// Length of the space `bytes` ends with, any spelling.
    fn space_before(bytes: &[u8]) -> usize {
        match bytes.last() {
            Some(b' ' | b'\t' | 0x0b | 0x0c) => 1,
            Some(0x80..=0xbf) => (2..=3)
                .find(|&n| {
                    bytes.len() >= n
                        && crate::chars::extra_whitespace_len(&bytes[bytes.len() - n..]) == n
                })
                .unwrap_or(0),
            _ => 0,
        }
    }

    /// A word where a value belongs: a literal in any spelling, else unquoted text.
    fn word(&mut self) -> Read {
        let json = self.json;
        let at = self.stand.at;
        let mut end = self.word_end(false);
        let touches_end = end == json.len();
        if touches_end && self.arriving() && !self.stops() {
            self.arrives();
            return Read::Cut { string: false };
        }
        let mut to = end;
        while let n @ 1.. = Self::space_before(&json[at..to]) {
            to -= n;
        }
        if to == at {
            return Read::Done;
        }
        let mut word = &json[at..to];
        // `[true false]`, `{"a":true b:2}`: a complete literal before the next item or key is one.
        if let Some(space) = word.iter().position(|b| matches!(b, b' ' | b'\t'))
            && matches!(&word[..space], b"true" | b"false" | b"null")
        {
            let next = at + space + word[space..].iter().take_while(|b| **b <= b' ').count();
            let piece = json[next..to]
                .iter()
                .position(|b| matches!(b, b' ' | b'\t'))
                .map_or(to, |n| next + n);
            let key = json[next..piece].contains(&b':')
                || self.in_object() && self.separates(piece, true).is_some_and(|i| i < json.len());
            if key
                || json.get(next).is_some_and(u8::is_ascii_digit)
                || crate::scalars::literal_of(&json[next..piece]).is_some()
            {
                word = &word[..space];
                end = at + space;
                to = end;
            }
        }
        // `- Infinity`: a sign set apart from its word still belongs to it.
        let sign_gap = match word {
            [b'-' | b'+', rest @ ..] => {
                let mut gap = 0;
                while let n @ 1.. = match rest.get(gap) {
                    Some(b' ' | b'\t') => 1,
                    Some(_) => crate::chars::extra_whitespace_len(&rest[gap..]),
                    None => 0,
                } {
                    gap += n;
                }
                gap
            }
            _ => 0,
        };
        let joined;
        if sign_gap > 0 {
            joined = [&word[..1], &word[1 + sign_gap..]].concat();
            if crate::scalars::literal_of(&joined).is_some() {
                word = &joined;
            }
        }
        let spaced = word.iter().any(|b| matches!(b, b' ' | b'\t'));
        let cut = touches_end && to == json.len();
        let mut read = None;
        // A bare root can keep even an unfinished word as text. Complete
        // literals retain their type with or without trailing layout.
        let any = self.stand.open == NONE && self.switches.allows(Repair::UnquotedRootString);
        if cut && !any && !spaced {
            // The end may have cut a number or literal: undecided, it holds no value yet.
            if partial_json_repair_kernels::utf8_text(word).is_some_and(crate::number::unfinished) {
                return Read::Cut { string: false };
            }
            match crate::scalars::cut_literal(word, true) {
                crate::scalars::Cut::Undecided => return Read::Cut { string: false },
                // Nothing around a lone `tru` says that it is a value.
                crate::scalars::Cut::Value(_)
                    if self.stand.open == NONE && crate::scalars::literal_of(word).is_none() =>
                {
                    return Read::Cut { string: false };
                }
                crate::scalars::Cut::Value(value) => read = Some(value),
                crate::scalars::Cut::Text => {}
            }
        } else if !spaced {
            read = crate::scalars::literal_of(word);
        }
        // `NaN` switched off keeps its spelling as text; `True` or `None` keep their JSON value.
        let mut refused = false;
        if let Some(kind) = read.as_ref().and_then(|read| read.kind)
            && !self.note(kind, at)
            && kind == Repair::NonJsonLiteral
        {
            (read, refused) = (None, true);
        }
        // The space after the word is layout, read and judged as such.
        if let Some(read) = read {
            self.stand.at = to;
            self.write_literal(read.value);
        } else {
            if !refused {
                // `1.2.3` is a number no language spells, not a word.
                let number = self.number_starts() && self.number_token() == Some(to);
                let kind = if self.stand.open == NONE {
                    // Words with nothing around them are prose, not a value to refuse.
                    if !any && !self.fenced {
                        return Read::Cut { string: false };
                    }
                    Repair::UnquotedRootString
                } else if number {
                    Repair::InvalidNumber
                } else {
                    Repair::UnquotedString
                };
                self.note(kind, at);
            }
            self.write_word(to, end);
        }
        self.placed();
        Read::Done
    }

    /// Reads on in a word whose start was handed out and let go: it stays text.
    #[cfg(feature = "select")]
    fn rest_of_word(&mut self) -> Read {
        let end = self.word_end(false);
        if end == self.json.len() && self.arriving() && !self.stops() {
            self.touched.set(true);
            return Read::Cut { string: false };
        }
        let mut to = end;
        while let n @ 1.. = Self::space_before(&self.json[self.stand.at..to]) {
            to -= n;
        }
        self.stand.within = None;
        self.write_word(to, end);
        self.placed();
        Read::Done
    }

    /// Length of a closing quote at `end` that a separator follows, else 0.
    fn stray_close(&self, end: usize) -> usize {
        let n = match self.byte(end) {
            Some(b'"') => 1,
            Some(b'\\') if self.byte(end + 1) == Some(b'"') => 2,
            _ => return 0,
        };
        if self.separates(end + n, false).is_some() {
            n
        } else {
            0
        }
    }

    /// Closes what is open where the caller asked to stop, and says where that was.
    #[cold]
    fn finish_stopped(&mut self) -> Option<AzaJsonCut> {
        let mut path = self.path();
        let key = self.key_pending();
        if key {
            self.forget(self.vals.len() - 1);
            self.drop_from(self.vals.len() - 1);
        } else if self.stand.dropping.is_none() && self.stand.open != NONE && !self.in_object() {
            path.pop();
        }
        let open = self.stand.open != NONE;
        while self.stand.open != NONE {
            self.close();
        }
        let stopped = self.room.as_mut().and_then(|room| room.stopped.take());
        stopped.or(open.then_some(AzaJsonCut {
            path,
            kind: if key {
                AzaJsonCutKind::Missing
            } else {
                AzaJsonCutKind::Between
            },
            text: None,
        }))
    }

    /// Closes what the end of input left open and says where it stopped.
    fn finish_cut(&mut self, string: bool) -> Option<AzaJsonCut> {
        let json = self.json.trim_ascii_end();
        // An object or list the source never bracketed is whole after a finished member.
        if self.is_unbraced() && self.stand.depth == 1 && !string && self.stand.want == Want::Comma
        {
            self.close();
            return None;
        }
        let cut = self.cut_at(string, json);
        if self.key_pending() {
            self.drop_key();
        }
        // A string the end cut took the layout there into its text.
        self.stand.last_end = if string { self.json.len() } else { json.len() };
        while self.stand.open != NONE {
            let kind = if self.in_object() {
                Repair::UnclosedObject
            } else {
                Repair::UnclosedArray
            };
            self.note_for(kind, json.len(), self.stand.open);
            self.close();
        }
        Some(cut)
    }

    /// The last value of the innermost open container and the step naming it.
    fn last_item(&self) -> Option<(Step<'static>, usize)> {
        if self.stand.open == NONE {
            return None;
        }
        let tag = self.vals[self.stand.open].tag;
        let count = (tag >> 8) as usize;
        let last = self.vals.len() - 1;
        if count == 0 {
            return None;
        }
        // Only a scalar can be what the end cut, and a scalar last value is the last one written.
        // After a closed container that one stands inside it, where no key need be before it.
        Some(if kind_of(tag) == Kind::Object {
            let key = last.checked_sub(1)?;
            if kind_of(self.vals[key].tag) != Kind::Str {
                return None;
            }
            (Step::Key(self.string(key)), last)
        } else {
            (Step::Index(count - 1), last)
        })
    }

    #[cold]
    fn cut_at(&self, string: bool, json: &[u8]) -> AzaJsonCut {
        use AzaJsonCutKind as K;
        if let Some(path) = self.room.as_ref().and_then(|room| room.cut.clone()) {
            return AzaJsonCut {
                path,
                kind: K::Discarded,
                text: None,
            };
        }
        let mut path = self.path();
        // Inside what is dropped for standing too deep the path names the container around it.
        if self.stand.dropping.is_some() {
            return AzaJsonCut {
                path,
                kind: K::Between,
                text: None,
            };
        }
        // A key the end cut names nothing: the rest of its name is unknown.
        if string && self.stand.want == Want::Colon {
            path.pop();
            let source = &self.json[self.stand.key_at.min(self.json.len())..];
            let mut text = String::new();
            if let Some(quote @ (b'"' | b'\'')) = source.first() {
                text.push(char::from(*quote));
            }
            text.push_str(&self.string(self.vals.len() - 1).lossy_text());
            text.push_str(unfinished_escape(source));
            return AzaJsonCut {
                path,
                kind: K::Between,
                text: Some(text),
            };
        }
        // An unquoted key at the end may go on: it names nothing yet either.
        if !string
            && self.arriving()
            && self.stand.want == Want::Colon
            && self
                .vals
                .last()
                .is_some_and(|key| (key.payload + (key.tag >> 8)) as usize == self.json.len())
        {
            path.pop();
            return AzaJsonCut {
                path,
                kind: K::Between,
                text: Some(self.string(self.vals.len() - 1).lossy_text().into_owned()),
            };
        }
        // The word the end cut, read from the bytes there: no value may hold it.
        // One still arriving starts at the cursor and may hold spaces: `word wo`.
        let arrives = json.get(self.stand.at..).filter(|rest| {
            self.arriving()
                && rest
                    .first()
                    .is_some_and(|b| !ends_token(b) && !matches!(b, b'\'' | b'\\' | b':' | b'/'))
        });
        let word_len = if string {
            0
        } else if let Some(rest) = arrives {
            rest.len()
        } else if self.arriving() && self.stand.at >= json.len() {
            // It was read, so it stands in the value: `[1 `.
            0
        } else {
            json.iter()
                .rev()
                .take_while(|&&c| {
                    c >= 0x80
                        || c.is_ascii_alphanumeric()
                        || matches!(c, b'.' | b'-' | b'+' | b'_' | b'(')
                })
                .count()
        };
        let word = &json[json.len() - word_len..];
        // One that may still go on was not read, so it stands in no value.
        let number = word_len > 0
            && !self.arriving()
            && word
                .iter()
                .all(|c| matches!(c, b'0'..=b'9' | b'.' | b'-' | b'+' | b'e' | b'E'))
            && partial_json_repair_kernels::utf8_text(word)
                .is_some_and(|word| !crate::number::unfinished(word));
        let text = || (word_len > 0 && !number).then(|| String::from_utf8_lossy(word).into_owned());
        if self.key_pending() {
            return AzaJsonCut {
                path,
                kind: K::Missing,
                // A key without its colon is named by the path; its value may have begun.
                text: text().filter(|_| self.stand.want == Want::Value || arrives.is_some()),
            };
        }
        // `path` names the next item; every other kind names the container or its last item.
        let array = self.stand.open != NONE && !self.in_object();
        let item = self.last_item();
        // Text may still follow a closing quote and take it into the string.
        let closed = self.arriving()
            && self.stand.want == Want::Comma
            && self.stand.last_end == json.len()
            && json.last().is_some_and(|b| matches!(b, b'"' | b'\''))
            && matches!(&item, Some((_, at)) if kind_of(self.vals[*at].tag) == Kind::Str);
        if (self.stand.cut_word || closed)
            && let Some((step, _)) = item
        {
            if array {
                path.pop();
            }
            path.push(step);
            return AzaJsonCut {
                path,
                kind: K::String,
                text: None,
            };
        }
        if !word.is_empty()
            && !self.arriving()
            && !number
            && let crate::scalars::Cut::Value(read) = crate::scalars::cut_literal(word, true)
            && let Some((step, _)) = item.as_ref().filter(|(_, at)| {
                matches!(
                    kind_of(self.vals[*at].tag),
                    Kind::Null | Kind::True | Kind::False | Kind::NonJson
                )
            })
        {
            if array {
                path.pop();
            }
            if !read.cut {
                return AzaJsonCut {
                    path,
                    kind: K::Between,
                    text: None,
                };
            }
            path.push(step.clone());
            return AzaJsonCut {
                path,
                kind: K::Literal,
                text: text(),
            };
        }
        if let Some(text) = text() {
            return AzaJsonCut {
                path,
                kind: K::Missing,
                text: Some(text),
            };
        }
        if array {
            path.pop();
        }
        let last = item.as_ref().map_or_else(
            || (self.stand.open == NONE).then(|| kind_of(self.vals[0].tag)),
            |&(_, at)| Some(kind_of(self.vals[at].tag)),
        );
        let kind = match last {
            Some(Kind::Str) if string => K::String,
            Some(Kind::Number) if number => K::Number,
            _ => K::Between,
        };
        if kind != K::Between
            && let Some((step, _)) = item
        {
            path.push(step);
        }
        let escape = if kind == K::String {
            unfinished_escape(self.json)
        } else {
            ""
        };
        AzaJsonCut {
            path,
            kind,
            text: (!escape.is_empty()).then(|| escape.into()),
        }
    }
}

/// Whether a word with spaces in it ends before `byte`.
fn ends_text(byte: u8) -> bool {
    matches!(
        byte,
        b'\n' | b'\r' | b',' | b'"' | b'{' | b'}' | b'[' | b']'
    )
}

/// Whether a number or a word may end at `byte`.
fn ends_token(byte: &u8) -> bool {
    byte.is_ascii_whitespace() || matches!(byte, b',' | b'"' | b'{' | b'}' | b'[' | b']')
}

/// How reading one key or value ended.
enum Read {
    Done,
    Cut { string: bool },
}

#[cfg(test)]
mod closers_ahead_tests {
    use alloc::{boxed::Box, vec::Vec};

    use super::{Closers, ClosersAhead};

    /// What a value is told has to be what a count from its own closer finds, however many quotes the
    /// values before it lost.
    #[test]
    fn a_count_carried_on_is_a_fresh_one() {
        let mut seed = 7_u64;
        for _ in 0..4000 {
            let text: Vec<u8> = (0..40)
                .map(|_| {
                    seed = seed.wrapping_mul(6_364_136_223_846_793_005).wrapping_add(1);
                    b"{}[]\"\"\\a, "[(seed >> 33) as usize % 10]
                })
                .collect();
            let count = |at: usize| {
                let mut count = Closers::from(at);
                count.count_on(&text);
                count
            };
            let told = |count: Closers| (count.net, count.to, count.in_string);
            let mut ahead = Box::new(ClosersAhead::new(0, count(0)));
            let mut at = 0;
            while at < text.len() {
                assert!(ahead.go_on(&text, at));
                if let Some(left) = ahead.left(&text) {
                    assert_eq!(
                        told(left),
                        told(count(at)),
                        "{:?} at {at}",
                        text.escape_ascii()
                    );
                }
                // Each value counts in a text of its own.
                let own = ahead.within(at).expect("it stands there");
                ahead = own.behind(at);
                seed = seed.wrapping_mul(6_364_136_223_846_793_005).wrapping_add(1);
                at += 1 + (seed >> 33) as usize % 5;
            }
        }
    }
}
