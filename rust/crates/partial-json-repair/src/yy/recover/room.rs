//! Limits on what a stream keeps of a root still arriving.
//!
//! The caller of a stream may bound how much recovered content it holds (`max_retained`). Each value
//! and key is charged as it is read; one that does not fit is left out with its key, and the ones
//! after it are read on. Under such a bound the text a value was read from goes too, once no later
//! byte can change how it was read: what is kept moves beside the text (`digits`), so an endless
//! root costs the bound and not its length.

use alloc::{string::String, vec::Vec};

use partial_json_repair_kernels::utf16_units;

use super::{
    Doc, KEYLESS, Kind, NONE, OTHER_CLOSER, Recovery, Repair, Val, Want, kind_of, live::NUMBERS,
    text::unescape,
};
use crate::{
    AzaJsonNumber, AzaJsonResource,
    report::{AzaJsonCut, AzaJsonCutKind, AzaJsonRepairKind, AzaJsonSourcePath},
};

/// The rest of a number or word too long to keep, passed over as it arrives.
#[derive(Clone, Copy, PartialEq)]
pub(super) enum Passing {
    Nothing,
    /// Unquoted text, noted when it was left out.
    Word,
    /// A JSON number so far, from this place in the whole input. What follows may still make it text.
    Number(usize, Digits),
}

/// How much of a JSON number was spelled.
#[derive(Clone, Copy, PartialEq)]
pub(super) enum Digits {
    Whole,
    Point,
    Fraction,
    Exponent,
    Sign,
    Power,
    /// Space follows a number that is whole.
    Spaced,
    /// What numbers are made of, in an order that spells none (`1.2.3`).
    Broken,
    /// Space follows a spelling that is no number.
    BrokenSpaced,
}

impl Digits {
    /// Reads `byte` on. `None`: it is text, no spelling of a number.
    fn then(self, byte: u8) -> Option<Self> {
        match (self, byte) {
            (Self::Whole, b'0'..=b'9') => Some(Self::Whole),
            (Self::Whole, b'.') => Some(Self::Point),
            (Self::Point | Self::Fraction, b'0'..=b'9') => Some(Self::Fraction),
            (Self::Whole | Self::Point | Self::Fraction, b'e' | b'E') => Some(Self::Exponent),
            (Self::Exponent, b'+' | b'-') => Some(Self::Sign),
            (Self::Exponent | Self::Sign | Self::Power, b'0'..=b'9') => Some(Self::Power),
            (_, b' ' | b'\t') if self.ends() => Some(Self::Spaced),
            (_, b' ' | b'\t') => Some(Self::BrokenSpaced),
            (Self::Spaced | Self::BrokenSpaced, _) => None,
            (_, b'0'..=b'9' | b'.' | b'e' | b'E') => Some(Self::Broken),
            _ => None,
        }
    }

    fn ends(self) -> bool {
        matches!(
            self,
            Self::Whole | Self::Point | Self::Fraction | Self::Power | Self::Spaced
        )
    }

    /// Reads a number from its start. One no JSON number starts as is `None`.
    fn of(spelled: &[u8]) -> Option<Self> {
        let digits = spelled.strip_prefix(b"-").unwrap_or(spelled);
        if !matches!(digits.first(), Some(b'1'..=b'9')) {
            return None;
        }
        digits.iter().try_fold(Self::Whole, |read, &b| read.then(b))
    }
}

pub(super) struct Room {
    limit: usize,
    /// What the values and keys kept take: one unit each value, and UTF-16 units of text.
    pub(super) used: usize,
    /// What was taken before each value.
    costs: Vec<usize>,
    /// How many of those are older than the last settled token and never changed since, and the
    /// ones that did, last one first (`live::Live::undo`).
    kept: usize,
    undo: Vec<usize>,
    /// The value read last is the end of one that did not fit.
    pub(super) passed: bool,
    /// The path of the value the text ends in, which did not fit.
    pub(super) cut: Option<AzaJsonSourcePath<'static>>,
    /// Where the caller's failure at the limit cut the value being read.
    pub(super) stopped: Option<AzaJsonCut>,
}

impl Room {
    pub(super) fn settle(&mut self) {
        self.kept = self.costs.len();
        self.undo.clear();
    }

    pub(super) fn undo(&mut self, used: usize) {
        self.costs.truncate(self.kept);
        self.costs.extend(self.undo.drain(..).rev());
        self.kept = self.costs.len();
        (self.used, self.passed) = (used, false);
    }

    /// The value at `at` is kept no longer: what the ones before it take.
    #[cfg(feature = "select")]
    pub(super) fn make(&mut self, at: usize) -> Option<usize> {
        self.used = *self.costs.get(at)?;
        Some(self.used)
    }

    pub(super) fn clear(&mut self) {
        (self.costs, self.undo) = (Vec::new(), Vec::new());
        (self.used, self.kept) = (0, 0);
    }

    pub(super) fn drop_from(&mut self, to: usize) {
        let Some(&used) = self.costs.get(to) else {
            return;
        };
        self.used = used;
        while self.kept > to {
            self.kept -= 1;
            self.undo.push(self.costs[self.kept]);
        }
        self.costs.truncate(to);
    }

    /// A list or object was put around everything read.
    pub(super) fn wrap_root(&mut self) {
        self.costs.iter_mut().for_each(|cost| *cost += 1);
        self.costs.insert(0, 0);
        self.used += 1;
    }
}

/// Fewer settled bytes than this are not worth letting go.
pub(super) const RELEASE: usize = 1 << 12;

/// How much of the settled text a decision may look back at: the line, the last separators.
pub(super) const LOOK_BACK: usize = 1 << 8;

impl Recovery<'_, '_> {
    /// Bounds what is kept, where the read stands between two tokens. A stream asks for it once its
    /// text is long enough to meet the bound, as each token then costs more; before, what the reader
    /// has to tell of its keys (`tells_keys`) is known only if it was asked at the start.
    pub(in crate::yy) fn bound(&mut self, limit: usize) {
        if self.room.is_some() {
            return;
        }
        if super::tells_keys(self.options) {
            self.places = Some(Vec::new());
        }
        self.room = Some(alloc::boxed::Box::new(Room {
            limit,
            used: 0,
            costs: Vec::new(),
            kept: 0,
            undo: Vec::new(),
            passed: false,
            cut: None,
            stopped: None,
        }));
        if self.vals.is_empty() {
            return;
        }
        self.charge(false);
        if let (Some(room), Some(live)) = (&mut self.room, &mut self.live) {
            room.settle();
            live.kept_room(room.used);
        }
    }

    /// How much text it has to read.
    pub(in crate::yy) fn json_len(&self) -> usize {
        self.json.len()
    }

    #[cfg(test)]
    pub(in crate::yy) fn kept_bytes(&self) -> usize {
        let notes = self.log.repairs.iter().map(|r| (r.path.len() + 1) * 64);
        let refusals = self.log.refusals.iter().map(|r| (r.path.len() + 1) * 64);
        let places = self.places.as_ref().map_or(0, Vec::len) * 16;
        self.text.len()
            + self.digits.len()
            + self.vals.len() * size_of::<Val>()
            + notes.chain(refusals).sum::<usize>()
            + places
    }

    /// What the value or key at `at` takes. `begun`: a value still arriving, which is none yet.
    fn cost(&self, at: usize, key: bool, begun: bool) -> usize {
        #[cfg(feature = "select")]
        if !self.counts(at, key) || self.text_leaves(self.token_at) {
            return 0;
        }
        let value = usize::from(!key && !begun);
        match kind_of(self.vals[at].tag) {
            Kind::Str => value + utf16_units(self.bytes_of(at)),
            Kind::Number => {
                let digits =
                    partial_json_repair_kernels::utf8_text(self.bytes_of(at)).unwrap_or_default();
                match crate::number::exactness(digits, self.options.exact_numbers) {
                    AzaJsonNumber::Exact(_) => value + digits.len(),
                    AzaJsonNumber::Double(_) => value,
                }
            }
            _ => value,
        }
    }

    /// Charges what was read since the last call, and leaves the last value out if it does not fit.
    /// `cut`: the text ends in it.
    #[cold]
    pub(super) fn charge(&mut self, cut: bool) {
        let Some(mut room) = self.room.take() else {
            return;
        };
        let key = self.key_pending().then(|| self.vals.len() - 1);
        let first = room.costs.len();
        for at in first..self.vals.len() {
            room.costs.push(room.used);
            // What is read only to be dropped takes nothing.
            if self.stand.dropping.is_none_or(|dropping| at < dropping) {
                // A string is no value yet while it arrives.
                let begun = cut && self.arriving();
                room.used += self.cost(at, key == Some(at), begun);
            }
        }
        let read = first < self.vals.len();
        let passed = core::mem::take(&mut room.passed) || self.stand.within.is_some();
        #[cfg(feature = "select")]
        let passed = passed
            && self.counts(self.vals.len() - 1, key.is_some())
            && !self.text_leaves(self.token_at);
        let over = read && self.stand.dropping.is_none() && (room.used > room.limit || passed);
        let left = room
            .limit
            .saturating_sub(room.costs.last().copied().unwrap_or(0));
        self.room = Some(room);
        if !over || self.log.limit().is_some() {
            return;
        }
        if self.options.fail_fast {
            self.stop_within(left, key.is_some());
        } else if key.is_none() && self.vals.len() > 1 {
            self.leave_last();
        }
    }

    /// The value just read does not fit: it goes with its key, whole.
    fn leave_last(&mut self) {
        let last = self.vals.len() - 1;
        let tag = self.vals[last].tag;
        let at = self.token_at;
        let opened = self.stand.open == last;
        let path = self.take_last();
        #[cfg(feature = "select")]
        self.passes_item();
        // A scalar may have consumed its comma before it was charged.
        // The limit still belongs to it, but the cursor has moved on.
        if !opened
            && self.stand.comma.is_none()
            && let Some(room) = &mut self.room
        {
            room.cut = Some(path.clone());
        }
        self.cut_by_limit(AzaJsonRepairKind::RetainedCut, at, path);
        if opened {
            // Read on, only to be dropped.
            let object = kind_of(tag) == Kind::Object;
            let flags = tag & OTHER_CLOSER;
            if flags == 0 || !object {
                self.stand.at -= 1;
            }
            self.open(object, flags | KEYLESS);
        }
        if let Some(live) = &mut self.live {
            live.string_over_limit();
        }
    }

    /// Takes the last value back, a container just opened too, with its key. Its path.
    fn take_last(&mut self) -> AzaJsonSourcePath<'static> {
        let last = self.vals.len() - 1;
        let Val { tag, payload } = self.vals[last];
        if self.stand.open == last {
            (self.stand.open, self.stand.want) = (payload as usize, Want::Comma);
            self.stand.depth -= 1;
            self.stand.flagged -= usize::from(tag & OTHER_CLOSER != 0);
        }
        let want = core::mem::replace(&mut self.stand.want, Want::Value);
        self.leave_repairs(last);
        self.drop_from(last);
        self.save(self.stand.open);
        self.vals[self.stand.open].tag -= 1 << 8;
        let path = self.path();
        self.leave_key();
        self.stand.want = want;
        path
    }

    fn leave_key(&mut self) {
        self.found_key();
        if self.in_object() {
            let key = self.vals.len() - 1;
            self.leave_repairs(key);
            self.drop_from(key);
        }
    }

    /// The values from `value` on are left out. What was repaired or refused in them was read all the
    /// same, so it stays with the container around them.
    fn leave_repairs(&mut self, value: usize) {
        let open = self.stand.open;
        let from = self
            .log
            .repairs
            .iter()
            .rposition(|repair| repair.value < value)
            .map_or(0, |at| at + 1);
        let mut left: Vec<_> = self.log.repairs[from..].to_vec();
        for _ in &left {
            self.drop_repair();
        }
        for repair in &mut left {
            repair.value = open;
        }
        self.log.repairs.extend(left);
        // Only refusals are left to move.
        self.forget(value);
    }

    /// The caller fails at the limit: keeps of the value just read what the `left` units hold.
    fn stop_within(&mut self, left: usize, key: bool) {
        let last = self.vals.len() - 1;
        let val = self.vals[last];
        let mut at = self.token_at;
        if kind_of(val.tag) == Kind::Str && !key {
            let text = self.bytes_of(last);
            let mut units = 0;
            let fits = text.iter().position(|b| {
                units += usize::from(b & 0xC0 != 0x80) + usize::from(*b >= 0xF0);
                units > left
            });
            if let Some(fits) = fits {
                self.stop_inside(last);
                at = self.source_of(val.payload as usize, left);
                self.save(last);
                self.vals[last].tag = (fits as u64) << 8 | val.tag & 0xff;
            }
        } else if !key && last > 0 {
            let number = kind_of(val.tag) == Kind::Number;
            let digits = &self.bytes_of(last)[..if number {
                left.min((val.tag >> 8) as usize)
            } else {
                0
            }];
            let text = String::from_utf8_lossy(digits).into_owned();
            let path = self.take_last();
            if number {
                at += text.len();
                self.stop_cut(path, AzaJsonCutKind::Missing, Some(text));
            }
        }
        self.stop_at(AzaJsonResource::Retained, at);
    }

    /// The caller fails at the limit inside the string at `last`, which stays as far as it fits.
    fn stop_inside(&mut self, last: usize) {
        let mut path = self.path();
        if let Some((step, _)) = self.last_item().filter(|(_, at)| *at == last) {
            if !self.in_object() {
                path.pop();
            }
            path.push(step);
        }
        self.stop_cut(path, AzaJsonCutKind::String, None);
    }

    fn stop_cut(
        &mut self,
        path: AzaJsonSourcePath<'static>,
        kind: AzaJsonCutKind,
        text: Option<String>,
    ) {
        let text = text.filter(|text| !text.is_empty());
        if let Some(room) = &mut self.room {
            room.stopped = Some(AzaJsonCut { path, kind, text });
        }
    }

    /// The caller fails at the limit inside the number or word at the cursor, still arriving and so
    /// no value yet: the cut keeps the `left` units of its spelling that fit.
    fn stop_before(&mut self, left: usize) {
        let spelled = String::from_utf8_lossy(&self.json[self.stand.at..]);
        let mut units = 0;
        let fits = |c: &char| {
            units += c.len_utf16();
            units <= left
        };
        let text: String = spelled.trim_end().chars().take_while(fits).collect();
        let path = self.path();
        self.stop_cut(path, AzaJsonCutKind::Missing, Some(text));
        self.stop_at(AzaJsonResource::Retained, self.stand.at);
    }

    /// Where in the source the unit after the first `units` of the string at `from` starts.
    fn source_of(&self, from: usize, units: usize) -> usize {
        let source = self.json.get(from..).unwrap_or_default();
        let (mut low, mut high) = (0, source.len());
        while low < high {
            let middle = usize::midpoint(low, high);
            let mut text = Vec::new();
            unescape(&source[..middle], &mut text, false, true);
            if utf16_units(&text) > units {
                high = middle;
            } else {
                low = middle + 1;
            }
        }
        from + low.saturating_sub(1)
    }

    /// Ends the read at the limit on `resource`, met at `at`.
    pub(in crate::yy) fn stop_at(&mut self, resource: AzaJsonResource, at: usize) {
        let place = self.place(at);
        self.log.seldom_mut().limit = Some((resource, place));
        self.log.stopped = true;
    }

    /// Whether the root is one value too large to keep.
    pub(in crate::yy) fn root_overflows(&self) -> bool {
        self.room.as_ref().is_some_and(|room| {
            let container = matches!(
                kind_of(self.vals[Doc::ROOT].tag),
                Kind::Array | Kind::Object
            );
            !container && self.cost(Doc::ROOT, false, false) > room.limit
        })
    }

    /// The number or word at the cursor is still arriving. A long one that takes more than is left
    /// is passed over to its end. A number or literal takes one unit once it is read, so only a
    /// caller who fails at the limit has the spelling of a short one counted before.
    pub(super) fn arrives(&mut self) {
        let Some(room) = &self.room else {
            return;
        };
        let spelled = self.json[self.stand.at..].trim_ascii_end();
        let units = utf16_units(spelled);
        let dropping = self.stand.dropping.is_some();
        // What is not kept around it takes nothing, and neither does it before its end.
        #[cfg(feature = "select")]
        let value = usize::from(self.picks.is_none());
        #[cfg(not(feature = "select"))]
        let value = 1;
        let over = room.used + value + units > room.limit;
        // One that may name a call still to come (`ObjectId("5f")`) is no text yet either.
        let calls = spelled
            .first()
            .is_some_and(|b| b.is_ascii_uppercase() || *b == b'n');
        let number = self.number_starts();
        let word = !calls
            && !number
            && matches!(
                crate::scalars::cut_literal(spelled, true),
                crate::scalars::Cut::Text
            );
        if self.stand.open == NONE {
            return;
        }
        #[cfg(feature = "select")]
        if !self.counts(self.vals.len(), false) || self.text_leaves(self.stand.at) {
            return;
        }
        // A call holds its value in brackets, and may be one until its name is too long for any.
        if calls && (units < RELEASE || spelled.contains(&b'(')) {
            return;
        }
        if over && !dropping && self.options.fail_fast {
            let left = room.limit.saturating_sub(room.used);
            return self.stop_before(left);
        }
        if !(over || dropping) || units < RELEASE && !(word && over) {
            return;
        }
        let passing = if number {
            // Any other spelling needs its end to tell what it is.
            let Some(digits) = Digits::of(spelled) else {
                return;
            };
            Passing::Number(self.log.origin + self.stand.at, digits)
        } else {
            Passing::Word
        };
        self.stand.want = Want::Value;
        if !number {
            self.note(Repair::UnquotedString, self.stand.at);
        }
        if !dropping {
            let path = self.path();
            self.cut_by_limit(AzaJsonRepairKind::RetainedCut, self.stand.at, path.clone());
            if let Some(room) = &mut self.room {
                room.cut = Some(path);
            }
        }
        self.leave_key();
        #[cfg(feature = "select")]
        self.passes_item();
        (self.stand.want, self.stand.comma) = (Want::Comma, None);
        (self.stand.at, self.stand.last_end) = (self.json.len(), self.json.len());
        self.stand.passing = passing;
        self.touched.set(self.token_rests);
    }

    /// Steps over the rest of a number or word that is left out. `false`: more of it may follow.
    pub(super) fn pass(&mut self) -> bool {
        while let Some(&byte) = self.json.get(self.stand.at)
            && !super::ends_text(byte)
        {
            if let Passing::Number(from, digits) = self.stand.passing {
                if let Some(next) = digits.then(byte) {
                    if digits == Digits::Point && next == Digits::Spaced {
                        self.note_left_out(from, Repair::TrailingDotNumber);
                    }
                    self.stand.passing = Passing::Number(from, next);
                } else if digits == Digits::Spaced || byte == b'/' && digits.ends() {
                    // The number is over: a comment or another item follows.
                    break;
                } else {
                    self.stand.passing = Passing::Word;
                    self.note_left_out(from, Repair::UnquotedString);
                }
            }
            self.stand.at += 1;
        }
        self.stand.last_end = self.stand.at;
        if self.stand.at == self.json.len() && self.arriving() {
            return false;
        }
        if let Passing::Number(from, digits) = self.stand.passing {
            if digits == Digits::Point {
                self.note_left_out(from, Repair::TrailingDotNumber);
            } else if !digits.ends() {
                self.note_left_out(from, Repair::InvalidNumber);
            }
        }
        self.stand.passing = Passing::Nothing;
        true
    }

    /// Notes how the number from `from` in the whole input on, which was left out, is spelled.
    fn note_left_out(&mut self, from: usize, kind: Repair) {
        let (repairs, refusals) = (self.log.repairs.len(), self.log.refusals.len());
        let origin = core::mem::replace(&mut self.log.origin, 0);
        self.note_for(kind, from, self.stand.open);
        self.log.origin = origin;
        let path = self.room.as_ref().and_then(|room| room.cut.clone());
        let path = path.unwrap_or_default();
        if let Some(repair) = self.log.repairs.get_mut(repairs) {
            repair.path.clone_from(&path);
        }
        if let Some(refusal) = self.log.refusals.get_mut(refusals) {
            refusal.path = path;
        }
    }

    /// How many bytes of the text at its end no reading is settled for.
    pub(in crate::yy) fn undecided(&self) -> usize {
        let Some(live) = &self.live else {
            return 0;
        };
        let from = live.settled_text();
        // A number or word is no doubt about where it ends, only not there yet.
        let word = self.json.get(from).is_some_and(|b| {
            b.is_ascii_alphanumeric() || matches!(b, b'-' | b'+' | b'.' | b'_' | 0x80..)
        });
        if word { 0 } else { self.json.len() - from }
    }

    /// Lets go of the text before the last settled token, right after everything later was undone.
    /// How many bytes that were.
    pub(super) fn let_go(&mut self, string: Option<&mut super::text::OpenString>) -> usize {
        #[cfg(feature = "select")]
        let (goes, prunes, passes, word) = match &self.picks {
            Some(picks) => (
                picks.lets_go() || self.room.is_some() && !picks.keeps(),
                picks.lets_go(),
                self.passes_string(),
                self.given(),
            ),
            None => (self.room.is_some(), false, false, None),
        };
        #[cfg(not(feature = "select"))]
        let (goes, prunes, passes, word) = (self.room.is_some(), false, false, None::<usize>);
        if !goes || self.stand.open == NONE || !self.is_settled() {
            return 0;
        }
        let json = self.json;
        let mut from = self.stand.at.min(self.stand.last_end);
        if let Some(comma) = self.stand.comma {
            from = from.min(comma);
        }
        from = from.saturating_sub(LOOK_BACK);
        let word = word.filter(|_| string.is_none());
        let within = string.and_then(|string| {
            let value = self.stand.within.is_none() && !passes;
            let from = string.lets_go(json, value, LOOK_BACK)?;
            Some((from, string))
        });
        if let Some((within, _)) = &within {
            from = *within;
        }
        let word = word
            .and_then(|given| given.checked_sub(LOOK_BACK))
            .filter(|&given| given > self.stand.at);
        from = word.unwrap_or(from);
        while from > 0 && json[from] & 0xC0 == 0x80 {
            from -= 1;
        }
        if from < RELEASE {
            return 0;
        }
        #[cfg(feature = "select")]
        if prunes && !self.passed_what_leaves() {
            return 0;
        }
        #[cfg(feature = "select")]
        let read = self.vals.len();
        let kept = match self.stand.dropping {
            _ if prunes => Some(self.leave_closed(Doc::ROOT)),
            #[cfg(feature = "select")]
            _ if self
                .picks
                .as_ref()
                .is_some_and(|picks| picks.keeps_selected()) =>
            {
                Some(self.leave_unselected())
            }
            Some(dropping) => Some(self.leave_closed(dropping)),
            None => None,
        };
        self.move_beside();
        #[cfg(feature = "select")]
        let cuts_token = within.is_some() || word.is_some();
        let began = self
            .stand
            .began
            .or((within.is_some() || word.is_some()).then_some(self.stand.at));
        self.stand.began = began.map(|at| at.wrapping_sub(from));
        if let Some((_, string)) = within {
            string.leaves(&json[self.stand.at..from]);
            self.stand.within = Some(string.quote);
            string.start_at(from);
            self.stand.at = from;
        } else if word.is_some() {
            self.stand.within = Some(super::WORD);
            self.stand.at = from;
        }
        let gone = from.min(self.held);
        self.text.drain(..gone);
        self.ahead = None;
        self.held -= gone;
        for at in [
            &mut self.stand.at,
            &mut self.stand.last_end,
            &mut self.stand.text_to,
        ] {
            *at = at.saturating_sub(from);
        }
        self.stand.key_at = self.stand.key_at.wrapping_sub(from);
        #[cfg(feature = "safe-text")]
        {
            self.plain_within = 0..0;
        }
        if let Some(places) = &mut self.places {
            if let Some(kept) = &kept {
                *places = kept
                    .iter()
                    .map(|&at| places.get(at).copied().unwrap_or_default())
                    .collect();
            }
            for (start, end) in places {
                (*start, *end) = (start.wrapping_sub(from), end.wrapping_sub(from));
            }
        }
        self.log.count_unlisted(self.options.max_diagnostics);
        for at in [
            &mut self.reach,
            &mut self.unclosed_to,
            &mut self.malformed_at,
        ] {
            if *at != usize::MAX {
                *at = at.saturating_sub(from);
            }
        }
        self.stand.comma = self.stand.comma.map(|at| at.saturating_sub(from));
        self.source = self.source.from(from);
        self.json = self.source.bytes;
        self.log.origin += from;
        self.stand.unclosable = [None; 2];
        (self.stand.rows, self.let_go) = (None, true);
        // An open string starts over from what is left of its text.
        let to = self.held;
        self.restore(self.stand.at.min(to), to);
        #[cfg(feature = "select")]
        if self.picks.is_some() {
            let kept = kept.unwrap_or_else(|| (0..read).collect());
            self.picks_let_go(from, &kept, cuts_token);
        }
        #[cfg(not(feature = "select"))]
        drop(kept);
        from
    }

    /// Moves the text of what is kept beside the text the read goes on in.
    fn move_beside(&mut self) {
        let texts = |tag: u64| matches!(kind_of(tag), Kind::Str | Kind::Number);
        let kept = self.vals.iter().filter(|val| texts(val.tag));
        let kept: usize = kept.map(|val| (val.tag >> 8) as usize + 1).sum();
        // What moved there before may be gone since.
        let old = if self.digits.len() > kept * 2 + RELEASE {
            core::mem::take(&mut self.digits)
        } else {
            Vec::new()
        };
        for val in &mut self.vals {
            let (at, len) = (val.payload as usize, (val.tag >> 8) as usize);
            if !texts(val.tag) || at >= NUMBERS && old.is_empty() {
                continue;
            }
            val.payload = (NUMBERS + self.digits.len()) as u64;
            let text = match at.checked_sub(NUMBERS) {
                Some(at) => &old[at..at + len],
                None => &self.text[at..at + len],
            };
            self.digits.extend_from_slice(text);
            // The number is parsed from this text up to its first byte that is no digit.
            self.digits.push(b',');
        }
    }

    /// Lets go of the values that ended in the open containers from `top` inwards: each was handed out,
    /// or nobody asked for it. The last one of the innermost stays as far as it names the path, may
    /// turn into a key or be opened again. The indices of those that stay.
    fn leave_closed(&mut self, top: usize) -> Vec<usize> {
        #[cfg(feature = "select")]
        let innermost = self.stand.open;
        // Asked while `open` still names a place among the values as they stood.
        let key_pending = self.key_pending();
        let mut open = Vec::new();
        let mut at = self.stand.open;
        while at != NONE && at >= top {
            open.push(at);
            at = self.vals[at].payload as usize;
        }
        open.reverse();
        let mut kept: Vec<usize> = (0..top).collect();
        let mut vals: Vec<Val> = self.vals[..top].to_vec();
        let mut before: Vec<_> = self.before.iter().copied().filter(|b| b.0 < top).collect();
        let mut parent = self.vals[top].payload;
        for (nth, &at) in open.iter().enumerate() {
            let here = vals.len();
            let Val { tag, .. } = self.vals[at];
            let object = kind_of(tag) == Kind::Object;
            kept.push(at);
            vals.push(Val {
                tag,
                payload: parent,
            });
            parent = here as u64;
            let inner = open.get(nth + 1).copied();
            let last = inner.or_else(|| self.last_child(at, object));
            // What stands where a key belongs has none, and is not counted.
            let counts = last.is_some_and(|last| self.vals[last].tag & KEYLESS == 0);
            if (tag >> 8) > u64::from(counts) {
                before.push((here, (tag >> 8) - u64::from(counts)));
            }
            if let Some(last) = last.filter(|_| object && counts) {
                kept.push(last - 1);
                vals.push(self.vals[last - 1]);
            }
            if inner.is_none() {
                self.stand.open = here;
                if let Some(last) = last {
                    self.leave_husk(last, &mut kept, &mut vals, &mut before);
                }
                if key_pending {
                    kept.push(self.vals.len() - 1);
                    vals.push(self.vals[self.vals.len() - 1]);
                }
            }
        }
        #[cfg(feature = "select")]
        if self.picks.is_some() {
            // Without a selection these values were left out before any policy saw them.
            self.settle_left_keys(&kept, innermost);
        }
        self.vals = vals;
        self.before = before;
        self.stay_only(&kept);
        kept
    }

    /// Of the values only those at `kept` stayed: what else knows them by their place follows.
    pub(super) fn stay_only(&mut self, kept: &[usize]) {
        let now = |at: usize| kept.partition_point(|&old| old < at);
        self.stand.dropping = self.stand.dropping.map(now);
        if let Some(room) = &mut self.room {
            room.costs = kept
                .iter()
                .map(|&at| room.costs.get(at).copied().unwrap_or(room.used))
                .collect();
        }
        for refusal in &mut self.log.refusals {
            refusal.value = now(refusal.value);
        }
        for repair in &mut self.log.repairs {
            repair.value = now(repair.value);
        }
    }

    /// How many items of their list the value at `at` stands for: a `null` that items left behind may
    /// stand for many (`leave_unselected`).
    pub(super) fn items_at(&self, at: usize) -> u64 {
        match self.vals.get(at) {
            Some(val) if kind_of(val.tag) == Kind::Null => 1 + (val.tag >> 8),
            _ => 1,
        }
    }

    /// The root ended: gives each item that left a `null` of its own, for the readers that find a
    /// value by its place.
    #[cfg(feature = "select")]
    pub(super) fn spell_out_left(&mut self) {
        if !self.let_go {
            return;
        }
        // Each value that stands for more than one item, and how many values stand before it then.
        let mut runs: Vec<(usize, usize)> = Vec::new();
        let mut more = 0;
        for at in 0..self.vals.len() {
            let items = self.items_at(at) as usize;
            if items > 1 {
                runs.push((at, more));
                more += items - 1;
            }
        }
        if runs.is_empty() {
            return;
        }
        let now = |at: usize| match runs.partition_point(|run| run.0 < at) {
            0 => at,
            _ if at >= self.vals.len() => at + more,
            nth => {
                let (run, before) = runs[nth - 1];
                at + before + (self.vals[run].tag >> 8) as usize
            }
        };
        let mut vals = Vec::with_capacity(self.vals.len() + more);
        let mut places = self
            .places
            .as_ref()
            .map(|_| Vec::with_capacity(self.vals.len() + more));
        for (at, &Val { tag, payload }) in self.vals.iter().enumerate() {
            let (val, times) = match kind_of(tag) {
                Kind::Null => {
                    let tag = tag & 0xff;
                    (Val { tag, payload }, self.items_at(at) as usize)
                }
                Kind::Array | Kind::Object => {
                    let payload = (now(at + payload as usize) - now(at)) as u64;
                    (Val { tag, payload }, 1)
                }
                _ => (Val { tag, payload }, 1),
            };
            vals.extend(core::iter::repeat_n(val, times));
            if let (Some(places), Some(old)) = (&mut places, &self.places) {
                let place = old.get(at).copied().unwrap_or_default();
                places.extend(core::iter::repeat_n(place, times));
            }
        }
        for refusal in &mut self.log.refusals {
            refusal.value = now(refusal.value);
        }
        for repair in &mut self.log.repairs {
            repair.value = now(repair.value);
        }
        (self.vals, self.places) = (vals, places);
    }

    /// The root ended: a container that let go of values holds as many as stayed.
    pub(super) fn count_what_stayed(&mut self) {
        for (at, _) in core::mem::take(&mut self.before) {
            let Some(&Val { tag, .. }) = self.vals.get(at) else {
                continue;
            };
            if !matches!(kind_of(tag), Kind::Array | Kind::Object) {
                continue;
            }
            let key = usize::from(kind_of(tag) == Kind::Object);
            let (mut child, mut stayed) = (at + 1, 0);
            while child < self.after(at) {
                stayed += self.items_at(child + key);
                child = self.after(child + key);
            }
            self.vals[at].tag = stayed << 8 | tag & 0xff;
        }
    }

    /// The last value that ended in the open container at `at`.
    pub(super) fn last_child(&self, at: usize, object: bool) -> Option<usize> {
        let end = self.vals.len() - usize::from(self.key_pending());
        let (mut next, mut last) = (at + 1, None);
        while next < end {
            let value = next + usize::from(object);
            last = Some(value);
            next = self.after(value);
        }
        last
    }

    /// Keeps of the value at `at` what opening it again needs: that it is a list, and whether its last
    /// item is one.
    fn leave_husk(
        &self,
        at: usize,
        kept: &mut Vec<usize>,
        vals: &mut Vec<Val>,
        before: &mut Vec<(usize, u64)>,
    ) {
        let here = vals.len();
        let val = self.vals[at];
        kept.push(at);
        vals.push(val);
        if !matches!(kind_of(val.tag), Kind::Array | Kind::Object) {
            return;
        }
        vals[here].payload = 1;
        let count = val.tag >> 8;
        // Its items stand one after another; the walk to the last costs what let them go saves.
        let (mut item, end) = (at + 1, self.after(at));
        let mut last = None;
        while kind_of(val.tag) == Kind::Array && item < end {
            last = Some(item);
            item = self.after(item);
        }
        let last = last.filter(|&last| kind_of(self.vals[last].tag) == Kind::Array);
        if let Some(last) = last {
            vals[here].payload = 2;
            kept.push(last);
            vals.push(Val {
                tag: self.vals[last].tag,
                payload: 1,
            });
        }
        if count > u64::from(last.is_some()) {
            before.push((here, count - u64::from(last.is_some())));
        }
        if last.is_some() && self.vals[kept[kept.len() - 1]].tag >> 8 > 0 {
            before.push((here + 1, self.vals[kept[kept.len() - 1]].tag >> 8));
        }
    }
}
