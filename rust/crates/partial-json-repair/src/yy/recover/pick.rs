//! Selected values handed out while the root around them is still arriving.
//!
//! A caller who selects source occurrences gets each value once it ended, and one who selects
//! fragments gets a scalar in pieces as its text arrives. The values read for good are walked once,
//! in order, with one selector state for each open container, so a key or index is judged once.
//! What was handed out, or is not selected, need not be kept (`Recovery::let_go`): a selected value
//! in an endless root costs its own size.
//!
//! What left is never taken back, so a piece ends before anything a later quote could still make the
//! end of its string.

use alloc::{sync::Arc, vec::Vec};
use core::ops::Range;

use super::{
    AzaJsonParser, AzaJsonSourcePath, BESIDE, Doc, KEYLESS, Kind, Left, Log, Logged, NONE, PAD,
    Recovery, Repair, Step, Want, kind_of,
    text::{Behind, OpenString, Place, unescape},
};
use crate::{
    AzaJsonDangerousKeyPolicy as Dangerous, AzaJsonDuplicateKeys, AzaJsonErrorKind,
    AzaJsonMatchPath, AzaJsonNumber, AzaJsonRepairKind, AzaJsonSelectorIds as Ids, AzaJsonString,
    outcome::AzaJsonScalarKind as Scalar,
    report::{AzaJsonCut, AzaJsonCutKind},
    scalars::{NonJson, form},
    selector::{Follow, Label, PathWalk, Paths, Selection, Tested},
};

/// How what a caller selects reaches them.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub(crate) enum Delivery {
    /// Each value once it ended.
    Values,
    /// Scalars only, in pieces of their decoded text.
    Text,
    /// Scalars only, in pieces of the text as the source spells it.
    Source,
}

/// What a caller selects of each root, and how it is handed out.
pub(crate) struct Picking {
    pub(super) selection: Selection<'static>,
    pub(super) skip: Option<Paths>,
    pub(super) delivery: Delivery,
    /// Nothing is let go: a view shows the open root whole, or a key the caller requires or whose
    /// policy acts on it has to be found at its end.
    pub(crate) keeps: bool,
    /// Nothing leaves before the end of its root, whose reader finds the values in it. Only they
    /// count as kept, and the rest is let go (`Recovery::leave_unselected`).
    at_the_end: bool,
    /// Some selector names one place, whose path is built already.
    names_a_place: bool,
    does: &'static HandsOut,
}

impl Picking {
    /// `None`: nothing is selected.
    pub(crate) fn new(
        selection: Selection<'static>,
        skip: Option<Paths>,
        delivery: Delivery,
        options: &AzaJsonParser,
    ) -> Option<Self> {
        selection.followed()?;
        Some(Self {
            names_a_place: selection.names_a_place(),
            selection,
            skip,
            delivery,
            // The end of the root is judged by the keys it holds, and an audit reports what the
            // policies did to every key.
            keeps: !options.required_keys.is_empty() || options.diagnostics.audits(),
            at_the_end: false,
            does: &HANDS_OUT,
        })
    }

    /// Has the values wait for the end of their root.
    pub(crate) fn with_roots(self) -> Self {
        Self {
            at_the_end: true,
            ..self
        }
    }

    /// The path of what `hits` name, where it was built with their selector: one of keys and indexes only
    /// names one place.
    #[inline]
    pub(super) fn built_path(&self, hits: &Ids) -> Option<AzaJsonMatchPath<'static>> {
        let steps = self
            .names_a_place
            .then(|| self.selection.concrete_path(hits))?;
        steps.map(AzaJsonMatchPath::shared)
    }

    /// Whether values leave while their root is read.
    pub(crate) fn hands_out(&self) -> bool {
        !self.at_the_end
    }

    pub(crate) fn is_source(&self) -> bool {
        self.delivery == Delivery::Source
    }
}

/// One thing handed out. Positions count from the start of the text the read got.
pub(crate) enum Picked {
    Value {
        doc: Doc,
        path: AzaJsonMatchPath<'static>,
        selectors: Ids,
        /// Known only where the caller asks for locations.
        extent: Option<Range<usize>>,
    },
    Start {
        id: usize,
        at: usize,
        path: AzaJsonMatchPath<'static>,
        selectors: Ids,
        scalar: Scalar,
    },
    Piece {
        id: usize,
        text: AzaJsonString<'static>,
        /// Not the first of one long piece, whose repairs came with the first.
        goes_on: bool,
    },
    End {
        id: usize,
        to: usize,
        complete: bool,
        /// `None`: the input ended before anything told what the token is.
        scalar: Option<Scalar>,
    },
    /// Fragments were asked of a list or object.
    NotScalar { path: AzaJsonSourcePath<'static> },
}

/// Something handed out, with the repairs made since the one before it for a caller who asked for a
/// report. Without them it left with the end of its root and shares that root's report.
pub(crate) struct Handed {
    pub(crate) what: Picked,
    pub(crate) log: Option<alloc::boxed::Box<Log>>,
    /// It left with the end of its root.
    pub(crate) late: bool,
    /// Something read up to its end fails the call.
    pub(crate) refused: bool,
    /// The caller has it already.
    pub(crate) gone: bool,
}

/// A container on the way to the value walked last.
struct Level {
    at: usize,
    state: u64,
    skip: u64,
    /// Which child of the container around it this is.
    nth: usize,
    /// How many children were walked.
    walked: usize,
    object: bool,
    /// Nothing in it is selected.
    dead: bool,
    /// The selectors that name it.
    hits: Ids,
}

/// A selected scalar whose pieces are being handed out.
pub(super) struct Begun {
    pub(super) id: usize,
    /// Up to where its source was handed out.
    pub(super) given: usize,
    /// How much of the text kept of it was handed out.
    pub(super) sent: usize,
    pub(super) selectors: Ids,
}

impl Begun {
    /// Its text up to `to` left as it stands.
    pub(super) fn gave(&mut self, to: usize) {
        self.sent += to - self.given;
        self.given = to;
    }
}

/// More of the string being handed out, found without a read (`Recovery::flow`).
pub(crate) struct Flowed {
    id: usize,
    /// Where it stands in the text, which the caller is lent.
    at: core::ops::Range<usize>,
    /// Its source spells an escape, and its text stands in the buffer lent for that.
    spelled: bool,
}

impl Flowed {
    pub(in crate::yy) fn behind(mut self, start: usize) -> Self {
        self.at = self.at.start + start..self.at.end + start;
        self
    }

    /// Text of the string `id` that stands at `at` as the caller gets it.
    pub(crate) const fn plain(id: usize, at: core::ops::Range<usize>) -> Self {
        Self {
            id,
            at,
            spelled: false,
        }
    }

    /// The same of text that spells an escape, which stands in the buffer lent for that.
    pub(crate) const fn spelled(id: usize, at: core::ops::Range<usize>) -> Self {
        Self {
            id,
            at,
            spelled: true,
        }
    }

    pub(crate) const fn id(&self) -> usize {
        self.id
    }

    /// Up to where in the text the string has left with it.
    pub(crate) const fn to(&self) -> usize {
        self.at.end
    }

    /// The piece, its text lent from the `held` one or from what [`Recovery::flow`] `spelled`. `None`:
    /// what arrived has to wait.
    pub(crate) fn lend<'a>(
        self,
        held: crate::units::Units<'a>,
        spelled: &'a [u8],
    ) -> Option<crate::AzaJsonFragment<'a>> {
        if self.at.is_empty() {
            return None;
        }
        let text = match (self.spelled, held) {
            (true, _) => partial_json_repair_kernels::utf8_text(spelled)?.into(),
            (false, crate::units::Units::Text(held)) => held.get(self.at)?.into(),
            (false, held) => {
                partial_json_repair_kernels::utf8_text(held.bytes_from(0)?.get(self.at)?)?.into()
            }
        };
        Some(crate::AzaJsonFragment::Data { id: self.id, text })
    }
}

pub(crate) struct Picks {
    what: Arc<Picking>,
    /// Which paths lead to each open container; `None`: nothing is selected.
    select: Option<PathWalk>,
    skip: Option<PathWalk>,
    /// The first value not walked yet.
    next: usize,
    levels: Vec<Level>,
    /// Something of the root was handed out.
    pub(super) given: bool,
    /// What of the root another reader handed out: all of it, and what was not met again yet.
    before: Left,
    unmet: Left,
    /// The root is data, whatever follows.
    certain: bool,
    begun: Option<Begun>,
    /// All of the string being handed out left, up to layout and separators at its end, and nothing
    /// in it may have closed it: plain text that follows leaves as it arrives (`Recovery::flow`).
    flows: bool,
    first_id: usize,
    pub(crate) next_id: usize,
    pub(crate) out: Vec<Handed>,
    /// Repairs that left with what was handed out: how many of each kind, and where those stood
    /// that the end of the root would find again.
    left: Vec<(AzaJsonRepairKind, usize)>,
    told: Vec<(AzaJsonRepairKind, usize)>,
}

/// Whether the end of a root finds a repair of this kind, which nothing met while reading.
fn found_at_the_end(kind: AzaJsonRepairKind) -> bool {
    matches!(kind, AzaJsonRepairKind::Switchable(Repair::DuplicateKey))
}

impl Picks {
    pub(crate) fn new(what: Arc<Picking>, next_id: usize, before: Left) -> Self {
        Self {
            select: what.selection.followed().map(Paths::walk),
            skip: what.skip.as_ref().map(Paths::walk),
            what,
            next: 0,
            levels: Vec::new(),
            given: before.any(next_id),
            before,
            unmet: before,
            certain: false,
            begun: None,
            flows: false,
            first_id: next_id,
            next_id,
            out: Vec::new(),
            left: Vec::new(),
            told: Vec::new(),
        }
    }

    /// Takes out of `log` what was noted early for a part that never left: the end finds it again.
    fn forget_noted_parts(&self, log: &mut Log) {
        log.repairs.retain(|repair| !found_at_the_end(repair.kind));
    }

    /// Takes out of `log` what a part of the root told already, which leaves the number.
    fn leave_told_parts(&self, log: &mut Log) {
        let told = |repair: &Logged| self.told.contains(&(repair.kind, repair.at));
        log.repairs.retain(|repair| !told(repair));
        if !self.left.is_empty() {
            log.seldom_mut().earlier.clone_from(&self.left);
        }
    }

    /// See [`HandsOut::forget_noted`].
    pub(super) fn forget_noted(&self, log: &mut Log) {
        (self.what.does.forget_noted)(self, log);
    }

    /// See [`HandsOut::leave_told`].
    pub(super) fn leave_told(&self, log: &mut Log) {
        (self.what.does.leave_told)(self, log);
    }

    /// Whoever selects nothing has left nothing out of a list to spell out.
    pub(super) fn spell_out_left(&self, read: &mut Recovery<'_, '_>) {
        (self.what.does.spell_out_left)(read);
    }

    /// The root is read again from its start.
    pub(super) fn start_over(&mut self) {
        *self = (self.what.does.begin)(Arc::clone(&self.what), self.first_id, self.before);
    }

    /// Whether the caller needs to know where each value stands.
    /// Up to where the string being handed out left, where more of it leaves without a read and what
    /// was handed out need not be kept.
    pub(super) fn flows_to(&self) -> Option<usize> {
        let begun = self.begun.as_ref().filter(|_| self.flows)?;
        (self.lets_go() && self.certain).then_some(begun.given)
    }

    fn needs_places(&self, options: &AzaJsonParser) -> bool {
        self.what.delivery != Delivery::Values || options.locations || super::tells_keys(options)
    }

    /// Every place in what waits to be handed out, or was, and whether it is told as a refusal.
    pub(super) fn places(&mut self, mut each: impl FnMut(&mut usize, bool)) {
        for (_, at) in &mut self.told {
            each(at, false);
        }
        for handed in &mut self.out {
            match &mut handed.what {
                Picked::Value {
                    extent: Some(extent),
                    ..
                } => {
                    each(&mut extent.start, false);
                    each(&mut extent.end, false);
                }
                Picked::Start { at, .. } | Picked::End { to: at, .. } => each(at, false),
                _ => {}
            }
            if let Some(log) = &mut handed.log {
                log.places(&mut each);
            }
        }
    }

    /// Whether settled text may be let go: what stands in a value still open that the caller selected
    /// is handed out whole at its end.
    pub(super) fn lets_go(&self) -> bool {
        !self.what.keeps && !self.what.at_the_end && !self.is_inside()
    }

    /// Whether what nobody selected is let go, and the rest stays up to the end of the root.
    pub(super) fn keeps_selected(&self) -> bool {
        self.what.at_the_end
    }

    pub(super) fn keeps(&self) -> bool {
        self.what.keeps
    }

    /// Whether the scalar at the cursor is being handed out, so it can be no key.
    pub(super) fn has_begun(&self) -> bool {
        self.begun.is_some()
    }

    /// `settled`: how many of the repairs in `log` stand, whatever follows; `None`: no report.
    fn push(&mut self, log: &mut Log, mut what: Picked, late: bool, settled: Option<usize>) {
        // Repairs stay for what leaves next.
        let gone = self.unmet.holds(&mut what);
        let mut refusals = log.refusals.iter();
        let refused = refusals.any(|refusal| refusal.kind != AzaJsonErrorKind::InvalidUtf8);
        let goes_on = matches!(what, Picked::Piece { goes_on: true, .. });
        let settled = settled.filter(|_| !gone && (!late || goes_on));
        let log = settled.map(|settled| {
            let earlier = self.left.clone();
            let mut repairs = Vec::new();
            if !goes_on {
                repairs.extend(log.repairs.drain(..settled.min(log.repairs.len())));
            }
            for repair in &repairs {
                match self.left.iter_mut().find(|(kind, _)| *kind == repair.kind) {
                    Some((_, count)) => *count += repair.times,
                    None => self.left.push((repair.kind, repair.times)),
                }
                if found_at_the_end(repair.kind) {
                    self.told.push((repair.kind, repair.at));
                }
            }
            alloc::boxed::Box::new(Log {
                repairs,
                seldom: (!earlier.is_empty()).then(|| {
                    alloc::boxed::Box::new(super::Seldom {
                        earlier,
                        ..super::Seldom::default()
                    })
                }),
                index: log.index,
                ..Log::default()
            })
        });
        self.out.push(Handed {
            what,
            log,
            late,
            refused,
            gone,
        });
    }

    /// Whether the value walked last stands in one that is selected.
    fn is_inside(&self) -> bool {
        self.levels.iter().any(|level| !level.hits.is_empty())
    }

    /// The states of the root.
    fn root(&self) -> (u64, u64) {
        let root = |paths: &Option<PathWalk>| paths.as_ref().map_or(0, Follow::root);
        (root(&self.select), root(&self.skip))
    }

    fn child(&self, level: &Level, key: Option<&[u8]>) -> (u64, u64) {
        let step = |paths: &Option<PathWalk>, state: u64| {
            paths.as_ref().map_or(0, |bits| match key {
                Some(key) => bits.child_key(state, key),
                None => bits.child(state, Label::Index(level.walked)),
            })
        };
        (
            step(&self.select, level.state),
            step(&self.skip, level.skip),
        )
    }

    /// The selectors that name a value in `state`, unless the caller skips it.
    fn hits(&self, state: u64, skip: u64) -> Ids {
        let skipped = self.skip.as_ref().is_some_and(|bits| bits.done(skip));
        match &self.select {
            Some(bits) if bits.done(state) && !skipped => bits.hits(state),
            _ => Ids::default(),
        }
    }

    fn is_dead(&self, state: u64, skip: u64) -> bool {
        self.select.as_ref().is_none_or(|bits| bits.dead(state))
            || self.skip.as_ref().is_some_and(|bits| bits.done(skip))
    }
}

/// What recovery runs only for a caller who selects something.
///
/// The selection brings it: recovery reaches these functions through the one it was given and names none
/// of them, so a program that selects nothing links none, though every reader asks whether to.
pub(super) struct HandsOut {
    begin: fn(Arc<Picking>, usize, Left) -> Picks,
    /// Takes out of the log of a finished root what its parts told, before the end of the root adds what
    /// it finds and after.
    forget_noted: fn(&Picks, &mut Log),
    leave_told: fn(&Picks, &mut Log),
    spell_out_left: fn(&mut Recovery<'_, '_>),
    walk: fn(&mut Recovery<'_, '_>),
    walk_rest: fn(&mut Recovery<'_, '_>, Option<&AzaJsonCut>, bool, usize),
    pick_arriving: fn(&mut Recovery<'_, '_>, bool),
    was_handed: fn(&Recovery<'_, '_>, usize) -> bool,
    counts: fn(&Recovery<'_, '_>, usize, bool) -> bool,
    text_leaves: fn(&Recovery<'_, '_>, usize) -> bool,
    leave_unselected: fn(&mut Recovery<'_, '_>) -> Vec<usize>,
    settle_left_keys: fn(&mut Recovery<'_, '_>, &[usize], usize),
    passed_what_leaves: fn(&Recovery<'_, '_>) -> bool,
    awaits_part: fn(&Recovery<'_, '_>) -> bool,
    passes_string: fn(&Recovery<'_, '_>) -> bool,
    let_go: fn(&mut Recovery<'_, '_>, usize, &[usize], bool),
    flow: fn(&mut Recovery<'_, '_>, &[u8], usize, &mut Vec<u8>) -> Option<Flowed>,
}

static HANDS_OUT: HandsOut = HandsOut {
    begin: Picks::new,
    forget_noted: Picks::forget_noted_parts,
    leave_told: Picks::leave_told_parts,
    spell_out_left: |read| read.spell_out_left(),
    walk: |read| read.walk_picking(),
    walk_rest: |read, cut, ended, to| read.walk_rest_picking(cut, ended, to),
    pick_arriving: |read, string| read.pick_arriving_picking(string),
    was_handed: |read, at| read.was_handed_picking(at),
    counts: |read, at, key| read.counts_picking(at, key),
    text_leaves: |read, at| read.text_leaves_picking(at),
    leave_unselected: |read| read.leave_unselected_picking(),
    settle_left_keys: |read, kept, open| read.settle_left_keys_picking(kept, open),
    passed_what_leaves: |read| read.passed_what_leaves_picking(),
    awaits_part: |read| read.awaits_part_picking(),
    passes_string: |read| read.passes_string_picking(),
    let_go: |read, from, kept, within| read.picks_let_go_picking(from, kept, within),
    flow: |read, json, plain, spelled| read.flow_picking(json, plain, spelled),
};

/// What of [`HandsOut`] the rest of recovery asks for. Each says what holds where nothing is selected.
impl Recovery<'_, '_> {
    #[inline]
    fn hands_out(&self) -> Option<&'static HandsOut> {
        Some(self.picks.as_ref()?.what.does)
    }

    /// Hands out what `what` names as the read goes on. `before`: what of it left already.
    pub(in crate::yy) fn pick(&mut self, what: Arc<Picking>, next_id: usize, before: Left) {
        let picks = (what.does.begin)(what, next_id, before);
        if picks.needs_places(self.options) && self.places.is_none() {
            self.places = Some(Vec::new());
        }
        self.picks = Some(alloc::boxed::Box::new(picks));
    }

    /// Walks the values read for good since the last call.
    #[inline]
    pub(super) fn walk(&mut self) {
        if let Some(does) = self.hands_out() {
            (does.walk)(self);
        }
    }

    /// The root is read whole: hands out what is left of it. `cut`: where the input ended in it.
    #[inline]
    pub(super) fn walk_rest(&mut self, cut: Option<&AzaJsonCut>, ended: bool, to: usize) {
        if let Some(does) = self.hands_out() {
            (does.walk_rest)(self, cut, ended, to);
        }
    }

    /// The text ends in a scalar: hands out what is read of it for good.
    #[inline]
    pub(super) fn pick_arriving(&mut self, string: bool) {
        if let Some(does) = self.hands_out() {
            (does.pick_arriving)(self, string);
        }
    }

    /// Whether the container at `at` was handed out: nothing more can go into it.
    #[inline]
    pub(super) fn was_handed(&self, at: usize) -> bool {
        self.hands_out()
            .is_some_and(|does| (does.was_handed)(self, at))
    }

    /// Whether what the caller lets the stream keep counts the value or key at `at`, the last one or the
    /// one to come: where something is selected only that is kept.
    #[inline]
    pub(super) fn counts(&self, at: usize, key: bool) -> bool {
        self.hands_out()
            .is_none_or(|does| (does.counts)(self, at, key))
    }

    /// Whether the text of the token that starts at `at` leaves as it arrives, so none is kept.
    #[inline]
    pub(super) fn text_leaves(&self, at: usize) -> bool {
        self.hands_out()
            .is_some_and(|does| (does.text_leaves)(self, at))
    }

    /// Lets go of the values that ended and hold nothing selected: the indices of those that stay.
    #[inline]
    pub(super) fn leave_unselected(&mut self) -> Vec<usize> {
        match self.hands_out() {
            Some(does) => (does.leave_unselected)(self),
            None => (0..self.vals.len()).collect(),
        }
    }

    /// Applies the caller's policy on dangerous keys to the members that leave: of the values only `kept`
    /// stay. `open`: the innermost open container among the values as they still stand.
    #[inline]
    pub(super) fn settle_left_keys(&mut self, kept: &[usize], open: usize) {
        if let Some(does) = self.hands_out() {
            (does.settle_left_keys)(self, kept, open);
        }
    }

    /// Whether every value that [`Self::let_go`] would drop was handed out or is known to be no part.
    #[inline]
    pub(super) fn passed_what_leaves(&self) -> bool {
        self.hands_out()
            .is_none_or(|does| (does.passed_what_leaves)(self))
    }

    /// Whether what is settled ends in something selected or behind its key, or a part is held back.
    #[inline]
    pub(in crate::yy) fn awaits_part(&self) -> bool {
        self.hands_out()
            .is_some_and(|does| (does.awaits_part)(self))
    }

    /// Whether the string at the cursor is not selected and stands in nothing selected.
    #[inline]
    pub(super) fn passes_string(&self) -> bool {
        self.hands_out()
            .is_some_and(|does| (does.passes_string)(self))
    }

    /// The first `from` bytes of the text are gone, and of the values only `kept` stay. `within`: the
    /// text now starts in the scalar being handed out.
    #[inline]
    pub(super) fn picks_let_go(&mut self, from: usize, kept: &[usize], within: bool) {
        if let Some(does) = self.hands_out() {
            (does.let_go)(self, from, kept, within);
        }
    }

    /// The next piece of the string being handed out, in the longer text `json`: what the read would
    /// give, without the read ([`Self::flow_picking`]).
    #[inline]
    pub(in crate::yy) fn flow(
        &mut self,
        json: &[u8],
        plain: usize,
        spelled: &mut Vec<u8>,
    ) -> Option<Flowed> {
        (self.hands_out()?.flow)(self, json, plain, spelled)
    }
}

impl Recovery<'_, '_> {
    /// Walks the values read for good since the last call.
    #[cold]
    fn walk_picking(&mut self) {
        // What rests on text still to come may yet read another way.
        if self.arriving() && self.touched.get() {
            return;
        }
        self.walk_to(None);
    }

    fn walk_to(&mut self, cut: Option<&Ending<'_>>) {
        let Some(mut picks) = self.picks.take() else {
            return;
        };
        picks.certain |= self.fenced || self.is_settled();
        let mut end = self.vals.len();
        if cut.is_none() && self.key_pending() {
            end -= 1;
        }
        end = end.min(self.stand.dropping.unwrap_or(end));
        // The end of a scalar the caller stopped in is no end of it.
        if cut.is_some_and(|cut| !cut.ended)
            && picks.what.delivery != Delivery::Values
            && self
                .live
                .as_ref()
                .is_some_and(|live| live.string().is_some())
        {
            end -= 1;
        }
        self.walk_values(&mut picks, end, cut);
        self.picks = Some(picks);
    }

    /// How many repairs stand, whatever follows; `None` when nobody asks.
    fn repairs_stand(&self) -> Option<usize> {
        self.logging.then(|| match &self.live {
            Some(live) if self.arriving() => live.settled_repairs(),
            _ => self.log.repairs.len(),
        })
    }

    fn put_out(&mut self, picks: &mut Picks, what: Picked, late: bool) {
        let settled = self.repairs_stand();
        picks.push(&mut self.log, what, late, settled);
        if let Some(live) = &mut self.live
            && !late
            && settled.is_some()
        {
            live.handed_repairs(self.log.repairs.len());
        }
    }

    fn walk_values(&mut self, picks: &mut Picks, end: usize, cut: Option<&Ending<'_>>) {
        let late = cut.is_some();
        let waits = !late && self.last_scalar_waits(picks);
        // The open containers not walked yet, and the innermost one that is.
        let mut opened = Vec::new();
        let mut older = self.stand.open;
        while older != NONE && older >= picks.next {
            opened.push(older);
            older = self.vals[older].payload as usize;
        }
        let known = picks.levels.binary_search_by_key(&older, |level| level.at);
        if older != NONE && known.is_err() {
            self.walk_back(picks, older);
        }
        let is_open = |at: usize| {
            older != NONE && at <= older || opened.binary_search_by(|o| at.cmp(o)).is_ok()
        };
        let mut at = picks.next;
        loop {
            while let Some(level) = picks.levels.last() {
                // A root that closed may open again until it is delivered.
                let closed = !is_open(level.at)
                    && at >= level.at + self.vals[level.at].payload as usize
                    && (late || level.at != Doc::ROOT);
                if !closed {
                    break;
                }
                self.leave(picks, cut);
            }
            if at >= end {
                break;
            }
            let mut key = None;
            let (mut state, mut skip, mut dead) = (0, 0, false);
            let mut nth = 0;
            if let Some(level) = picks.levels.last_mut() {
                if self.vals[at].tag & KEYLESS != 0 && level.object {
                    break;
                }
                key = level.object.then_some(at);
                at += usize::from(level.object);
                if at >= end {
                    at -= usize::from(level.object);
                    break;
                }
                if waits && level.at == self.stand.open && self.is_last_scalar(at) {
                    at -= usize::from(level.object);
                    break;
                }
                nth = level.walked;
                dead = level.dead;
                if let Some(key) = key
                    && self.options.on_dangerous_key != Dangerous::Keep
                    && self.options.is_dangerous_bytes(self.bytes_of(key))
                {
                    dead = true;
                    // The object goes with it.
                    level.dead |= self.options.on_dangerous_key == Dangerous::Reject;
                }
            } else {
                if waits && self.is_last_scalar(at) {
                    break;
                }
                (state, skip) = picks.root();
            }
            if !dead && let Some(level) = picks.levels.last() {
                let key = key.map(|key| self.bytes_of(key));
                (state, skip) = picks.child(level, key);
            }
            let hits = if dead {
                Ids::default()
            } else {
                picks.hits(state, skip)
            };
            if let Some(key) = key
                && !late
                && !hits.is_empty()
            {
                self.note_repeated(picks, key, (at, nth));
            }
            if let Some(level) = picks.levels.last_mut() {
                level.walked += 1;
            }
            let kind = kind_of(self.vals[at].tag);
            if matches!(kind, Kind::Array | Kind::Object) {
                dead = dead || picks.is_dead(state, skip);
                picks.levels.push(Level {
                    at,
                    state,
                    skip,
                    nth,
                    walked: 0,
                    object: kind == Kind::Object,
                    dead,
                    hits: Ids::default(),
                });
                self.enter(picks, hits, late);
                let level = picks.levels.last();
                let dead = level.is_some_and(|level| level.dead && level.hits.is_empty());
                at = match dead {
                    true if is_open(at) => end,
                    true => self.after(at),
                    false => at + 1,
                };
                continue;
            }
            if !hits.is_empty() && !picks.what.at_the_end {
                self.pick_scalar(picks, at, nth, hits, cut);
            }
            at += 1;
        }
        picks.next = at;
    }

    /// Whether the last value waits for more text, if it is a scalar no container closed behind. Only the
    /// walk can tell that, as it knows the container of each value it meets.
    fn last_scalar_waits(&self, picks: &Picks) -> bool {
        // A colon after it would make it a key.
        let may_be_key = self.stand.want == Want::Comma
            && !self.in_object()
            && picks.begun.is_none()
            && self
                .vals
                .last()
                .is_some_and(|val| kind_of(val.tag) == Kind::Str);
        // The end of the input may have cut it: that is told with the root.
        let may_be_cut =
            !self.arriving() && self.stand.last_end >= self.json.trim_ascii_end().len();
        may_be_key || may_be_cut && !self.key_pending()
    }

    fn is_last_scalar(&self, at: usize) -> bool {
        at + 1 == self.vals.len()
            && !matches!(kind_of(self.vals[at].tag), Kind::Array | Kind::Object)
    }

    /// Whether the walk passed every value that [`Recovery::let_go`] would drop. All that may be left is what
    /// stays: a key without its value, the last scalar, and what the caller's policy drops. A value that
    /// left before the walk met it would be missing from what the caller gets, and nothing would tell.
    fn passed_what_leaves_picking(&self) -> bool {
        let Some(picks) = &self.picks else {
            return true;
        };
        let end = self.vals.len() - usize::from(self.key_pending());
        let end = end.min(self.stand.dropping.unwrap_or(end));
        let object = self.in_object();
        picks.next >= end
            || self.is_last_scalar(end - 1)
                && picks.next + usize::from(object) >= end - 1
                && self.last_child(self.stand.open, object) == Some(end - 1)
    }

    /// Finds the levels of the open containers up to `to`, which were walked before.
    fn walk_back(&self, picks: &mut Picks, to: usize) {
        let mut chain = Vec::new();
        let mut at = to;
        while at != NONE {
            chain.push(at);
            at = self.vals[at].payload as usize;
        }
        let known = picks
            .levels
            .iter()
            .zip(chain.iter().rev())
            .take_while(|(level, at)| level.at == **at)
            .count();
        picks.levels.truncate(known);
        let top = picks.root();
        for &at in chain.iter().rev().skip(known) {
            let count = |at: usize| (self.vals[at].tag >> 8) as usize;
            let object = kind_of(self.vals[at].tag) == Kind::Object;
            // What stands in a value that is left out is left out with it.
            let mut dead = picks.levels.last().is_some_and(|level| level.dead);
            let (state, skip, nth) = match picks.levels.last_mut() {
                None => (top.0, top.1, 0),
                Some(level) => {
                    level.walked = count(level.at) - 1;
                    let nth = level.walked;
                    let key = level.object.then(|| at - 1);
                    let level = &picks.levels[picks.levels.len() - 1];
                    let key = key.map(|key| self.bytes_of(key));
                    dead |= self.options.on_dangerous_key != Dangerous::Keep
                        && key.is_some_and(|key| self.options.is_dangerous_bytes(key));
                    let (state, skip) = picks.child(level, key);
                    (state, skip, nth)
                }
            };
            if let Some(level) = picks.levels.last_mut() {
                level.walked += 1;
            }
            let hits = if picks.what.delivery == Delivery::Values && !dead {
                picks.hits(state, skip)
            } else {
                Ids::default()
            };
            let dead = dead || picks.is_dead(state, skip);
            picks.levels.push(Level {
                at,
                state,
                skip,
                nth,
                walked: count(at),
                object,
                dead,
                hits,
            });
        }
    }

    /// Whether the container at `at` was handed out: nothing more can go into it.
    fn was_handed_picking(&self, at: usize) -> bool {
        let Some(picks) = &self.picks else {
            return false;
        };
        // The key before a member names it; only a member's list is opened again.
        let Some(level) = picks.levels.last().filter(|level| level.object) else {
            return false;
        };
        let (state, skip) = picks.child(level, Some(self.bytes_of(at - 1)));
        !picks.hits(state, skip).is_empty()
    }

    /// A container starts that `hits` name.
    fn enter(&mut self, picks: &mut Picks, mut hits: Ids, late: bool) {
        picks
            .what
            .selection
            .passing_input(&mut hits, || Tested::Nothing);
        if hits.is_empty() {
            return;
        }
        if picks.what.delivery == Delivery::Values {
            if let Some(level) = picks.levels.last_mut() {
                level.hits = hits;
            }
            return;
        }
        // What stands in it may be selected on its own (`..content` in a list of blocks).
        let path = self.path_at(picks, None);
        self.put_out(picks, Picked::NotScalar { path }, late);
    }

    /// The container walked last ends.
    fn leave(&mut self, picks: &mut Picks, cut: Option<&Ending<'_>>) {
        let hits = picks
            .levels
            .last_mut()
            .map(|level| core::mem::take(&mut level.hits))
            .unwrap_or_default();
        if !hits.is_empty() && !picks.what.at_the_end {
            let path = self.path_of(picks, None, &hits);
            let level = &picks.levels[picks.levels.len() - 1];
            let (at, skip) = (level.at, level.skip);
            self.give_value(picks, at, skip, path, hits, cut);
            self.make_room(picks, at, cut.is_some());
        }
        picks.levels.pop();
    }

    /// [`Self::path_at`] of what `hits` name.
    fn path_of(
        &self,
        picks: &Picks,
        last: Option<(usize, usize)>,
        hits: &Ids,
    ) -> AzaJsonMatchPath<'static> {
        let built = picks.what.built_path(hits);
        built.unwrap_or_else(|| self.path_at(picks, last).into())
    }

    /// Where the container walked last stands, or its child `last` there.
    fn path_at(&self, picks: &Picks, last: Option<(usize, usize)>) -> AzaJsonSourcePath<'static> {
        let levels = picks.levels.iter().map(|level| (level.at, level.nth));
        let inner = levels.skip(1).chain(last);
        picks
            .levels
            .iter()
            .zip(inner)
            .map(|(level, (at, nth))| {
                if level.object {
                    let key = self.string(at - 1);
                    Step::Key(key)
                } else {
                    Step::Index(nth)
                }
            })
            .collect()
    }

    /// Notes a repair the end of the root would find, for the part that leaves next. `value`: the
    /// value it was made for, or whose key it was, and which child it is.
    fn note_found(
        &mut self,
        picks: &Picks,
        kind: AzaJsonRepairKind,
        string: usize,
        value: (usize, usize),
    ) {
        let path = if picks.levels.is_empty() {
            Vec::new()
        } else {
            self.path_at(picks, Some(value))
        };
        self.log.repairs.push(Logged {
            kind,
            at: self.log.origin.wrapping_add(self.place_of(string).0),
            path,
            value: string,
            times: 1,
        });
        let count = self.log.repairs.len();
        if let Some(live) = &mut self.live {
            live.noted_repairs(count);
        }
    }

    /// Notes a key its object held before, where the caller wants each once.
    fn note_repeated(&mut self, picks: &Picks, key: usize, value: (usize, usize)) {
        if !self.logging
            || self.options.duplicate_keys != AzaJsonDuplicateKeys::Resolve
            || !self.switches.allows(Repair::DuplicateKey)
        {
            return;
        }
        let Some(level) = picks.levels.last() else {
            return;
        };
        let mut older = level.at + 1;
        while older < key && self.bytes_of(older) != self.bytes_of(key) {
            older = self.after(older + 1);
        }
        if older < key {
            let kind = AzaJsonRepairKind::Switchable(Repair::DuplicateKey);
            self.note_found(picks, kind, key, value);
        }
    }

    fn give_value(
        &mut self,
        picks: &mut Picks,
        at: usize,
        skip: u64,
        path: AzaJsonMatchPath<'static>,
        selectors: Ids,
        cut: Option<&Ending<'_>>,
    ) {
        let to = self.after(at);
        let place = self.places.as_ref().filter(|_| self.options.locations);
        let place = place.and_then(|places| places.get(at)).copied();
        let mut doc = match place.filter(|_| picks.keeps() && !self.let_go) {
            Some(place) => self.stretch(at, to, place),
            None => self.excerpt(at, to),
        };
        if to == self.vals.len() && cut.is_some_and(Ending::cuts_string) {
            doc.extend_last_string(&self.options.cut_suffix);
        }
        if let Some(bits) = &picks.skip
            && !bits.dead(skip)
        {
            doc.drop_skipped(bits, skip, None);
        }
        let mut doc = doc.with_policies(self.options);
        doc.text.resize(doc.text.len() + PAD, 0);
        let origin = self.log.origin;
        let extent = place.map(|(from, to)| origin.wrapping_add(from)..origin.wrapping_add(to));
        let value = Picked::Value {
            doc,
            path,
            selectors,
            extent,
        };
        self.put_out(picks, value, cut.is_some());
    }

    /// The same as [`Self::excerpt`], for a caller who has the value written as its source spells it:
    /// the text is that stretch of the source, so each string and number stands at its place in it.
    fn stretch(&self, at: usize, to: usize, (start, end): (usize, usize)) -> Doc {
        // A number or literal may stand past what was taken in of the source.
        let text = self.text.get(start..end.min(self.held)).unwrap_or_default();
        let mut doc = Doc::of(text.to_vec(), self.vals[at..to].to_vec());
        doc.text.resize(end - start, 0);
        for (val, at) in doc.vals.iter_mut().zip(at..) {
            match kind_of(val.tag) {
                Kind::Number if val.tag & BESIDE != 0 => {
                    val.payload = doc.text.len() as u64;
                    doc.text.extend_from_slice(self.bytes_of(at));
                    // The number is parsed from this text up to its first byte that is no digit.
                    doc.text.push(b',');
                }
                Kind::Str | Kind::Number => val.payload -= start as u64,
                _ => {}
            }
        }
        doc
    }

    /// The closed value at `at`, which ends before `to`, as a document of its own.
    fn excerpt(&self, at: usize, to: usize) -> Doc {
        let mut doc = Doc::of(Vec::new(), self.vals[at..to].to_vec());
        for (val, at) in doc.vals.iter_mut().zip(at..) {
            if matches!(kind_of(val.tag), Kind::Str | Kind::Number) {
                val.payload = doc.text.len() as u64;
                doc.text.extend_from_slice(self.bytes_of(at));
                // The number is parsed from this text up to its first byte that is no digit.
                doc.text.push(b',');
            }
        }
        doc
    }

    /// The scalar at `at`, which `hits` name, is read.
    fn pick_scalar(
        &mut self,
        picks: &mut Picks,
        at: usize,
        nth: usize,
        mut hits: Ids,
        cut: Option<&Ending<'_>>,
    ) {
        let begun = picks.begun.take();
        if begun.is_none() {
            picks
                .what
                .selection
                .passing_input(&mut hits, || self.tested(at));
            if hits.is_empty() {
                return;
            }
        }
        let late = cut.is_some();
        let path = |of: &Self, picks: &Picks, hits: &Ids| {
            if picks.levels.is_empty() {
                AzaJsonMatchPath::default()
            } else {
                of.path_of(picks, Some((at, nth)), hits)
            }
        };
        if picks.what.delivery == Delivery::Values {
            let path = path(self, picks, &hits);
            self.give_value(picks, at, 0, path, hits, cut);
            return self.make_room(picks, at, late);
        }
        let source = picks.what.delivery == Delivery::Source;
        let last = at + 1 == self.vals.len();
        let ends_here = last && cut.is_some_and(Ending::cuts_scalar);
        let (from, to) = self.place_of(at);
        let (scalar, text) = self.scalar_text(at, source);
        let mut begun = begun.unwrap_or_else(|| {
            let id = picks.next_id;
            picks.next_id += 1;
            let start = Picked::Start {
                id,
                at: self.log.origin.wrapping_add(from),
                path: path(self, picks, &hits),
                selectors: hits,
                scalar,
            };
            self.put_out(picks, start, late);
            Begun {
                id,
                given: from,
                sent: 0,
                selectors: Ids::default(),
            }
        });
        if source {
            let rest = &self.json[begun.given.min(to)..to];
            let rest = lossless(rest);
            self.give_text(picks, &mut begun, rest, late);
        } else {
            let rest = match begun.sent {
                0 => text,
                sent => lossless(text.bytes().get(sent..).unwrap_or_default()),
            };
            self.give_text(picks, &mut begun, rest, late);
            if last && cut.is_some_and(Ending::cuts_string) {
                let suffix = self.options.cut_suffix.clone();
                self.give_text(picks, &mut begun, suffix, late);
            }
        }
        let end = Picked::End {
            id: begun.id,
            to: self.log.origin + to,
            complete: !ends_here,
            scalar: Some(scalar),
        };
        self.put_out(picks, end, late);
        self.make_room(picks, at, late);
    }

    /// The value at `at` left: what it took is free again.
    fn make_room(&mut self, picks: &Picks, at: usize, late: bool) {
        if late || picks.is_inside() {
            return;
        }
        if let Some(used) = self.room.as_mut().and_then(|room| room.make(at))
            && let Some(live) = &mut self.live
        {
            live.made_room(used);
        }
    }

    /// Whether what the caller lets the stream keep counts the value or key at `at`, the last one
    /// or the one to come: only what is selected is kept.
    fn counts_picking(&self, at: usize, key: bool) -> bool {
        let Some(picks) = &self.picks else {
            return true;
        };
        if picks.is_inside() {
            return true;
        }
        let parent = match self.vals.get(at) {
            Some(val) if at == self.stand.open => val.payload as usize,
            _ => self.stand.open,
        };
        if key {
            return false;
        }
        let (state, skip) = if parent == NONE {
            picks.root()
        } else {
            let Some(level) = picks.levels.last().filter(|level| level.at == parent) else {
                return false;
            };
            if level.dead {
                return false;
            }
            let key = level.object.then(|| self.bytes_of(at - 1));
            picks.child(level, key)
        };
        !picks.hits(state, skip).is_empty()
    }

    /// Whether the text of the token that starts at `at` leaves as it arrives, so none is kept. A
    /// number leaves at its end, and so does a word until it can be no literal.
    fn text_leaves_picking(&self, at: usize) -> bool {
        let pieces = |picks: &Picks| picks.what.delivery != Delivery::Values;
        if !self.picks.as_deref().is_some_and(pieces) {
            return false;
        }
        let word = &self.json[at.min(self.json.len())..];
        let starts = word.first();
        if self.stand.began.is_some() || matches!(starts, Some(b'"' | b'\'' | b'`' | b'&' | 0x80..))
        {
            return true;
        }
        let number = starts.is_some_and(|b| b.is_ascii_digit() || matches!(b, b'-' | b'+' | b'.'));
        let first = word.split(|&b| b == b' ' || b == b'\t' || super::ends_text(b));
        let first = first.into_iter().next().unwrap_or_default();
        !number
            && matches!(
                crate::scalars::cut_literal(first, true),
                crate::scalars::Cut::Text
            )
    }

    /// Lets go of the values that ended and hold nothing selected. Items that stand together leave one
    /// `null` that counts them, so those after it keep their place (`spell_out_left`). The last one of the innermost open container may turn into a key
    /// or be opened again, so it stays. The indices of the values that stay.
    fn leave_unselected_picking(&mut self) -> Vec<usize> {
        let everything = || (0..self.vals.len()).collect();
        let Some(picks) = &self.picks else {
            return everything();
        };
        let Some(bits) = &picks.select else {
            return everything();
        };
        let whole = |bits: &PathWalk, state: u64| bits.done(state);
        let last = {
            let object = self.in_object();
            self.last_child(self.stand.open, object)
                .unwrap_or(self.vals.len())
        };
        let innermost = self.stand.open;
        let mut open = Vec::new();
        let mut at = innermost;
        while at != NONE {
            open.push(at);
            at = self.vals[at].payload as usize;
        }
        let (mut kept, mut vals) = (Vec::new(), Vec::new());
        // The containers around the value in hand: where each stands now, where its values end, its
        // state, and how many children it had and has.
        struct Around {
            here: usize,
            to: usize,
            state: u64,
            object: bool,
            nth: usize,
            stay: u64,
            open: bool,
            /// The items just before the one in hand left: where the value stands that counts them.
            run: Option<usize>,
            /// The same in the container around it, before this one.
            run_before: Option<usize>,
            /// Something in it stays.
            holds: bool,
        }
        impl Around {
            /// `items` of it, the first at `at`, leave.
            fn leave(
                &mut self,
                at: usize,
                items: u64,
                kept: &mut Vec<usize>,
                vals: &mut Vec<super::Val>,
            ) {
                if self.object {
                    return;
                }
                self.stay += items;
                if let Some(run) = self.run {
                    vals[run].tag += items << 8;
                    return;
                }
                self.run = Some(vals.len());
                kept.push(at);
                vals.push(super::Val {
                    tag: (items - 1) << 8 | Kind::Null as u64,
                    payload: 0,
                });
            }
        }
        let mut around: Vec<Around> = Vec::new();
        let mut at = 0;
        loop {
            while let Some(level) = around.pop_if(|level| at >= level.to) {
                let stays = level.open || level.holds;
                if stays {
                    let val: &mut super::Val = &mut vals[level.here];
                    val.tag = level.stay << 8 | val.tag & 0xff;
                    if !level.open {
                        val.payload = (kept.len() - level.here) as u64;
                    }
                }
                let Some(outer) = around.last_mut() else {
                    continue;
                };
                outer.holds |= stays;
                if !stays {
                    let was = kept[level.here];
                    let here = level.here - usize::from(outer.object);
                    kept.truncate(here);
                    vals.truncate(here);
                    (outer.stay, outer.run) = (outer.stay - 1, level.run_before);
                    outer.leave(was, 1, &mut kept, &mut vals);
                }
            }
            if at >= self.vals.len() {
                break;
            }
            let mut state = bits.root();
            let mut key = None;
            if let Some(level) = around.last_mut() {
                // A key whose value has yet to come, or a value past the depth limit without one.
                let lone =
                    level.object && (at + 1 == self.vals.len() || self.vals[at].tag & KEYLESS != 0);
                if lone {
                    level.holds = true;
                    kept.push(at);
                    vals.push(self.vals[at]);
                    at += 1;
                    if self.vals.get(at).is_none() && kind_of(self.vals[at - 1].tag) == Kind::Str {
                        continue;
                    }
                    // Nothing in it stays anyway.
                    while at < self.vals.len() {
                        kept.push(at);
                        vals.push(self.vals[at]);
                        at += 1;
                    }
                    continue;
                }
                key = level.object.then_some(at);
                state = match key {
                    Some(key) => bits.child_key(level.state, self.bytes_of(key)),
                    None => bits.child(level.state, Label::Index(level.nth)),
                };
                level.nth += self.items_at(at) as usize;
                at += usize::from(level.object);
            }
            let is_open = open.contains(&at);
            let val = self.vals[at];
            let container = matches!(kind_of(val.tag), Kind::Array | Kind::Object);
            let end = if is_open {
                self.vals.len()
            } else {
                self.after(at)
            };
            let stays = is_open || at == last || whole(bits, state);
            if !stays && (!container || bits.dead(state)) {
                if let Some(level) = around.last_mut() {
                    level.leave(at, self.items_at(at), &mut kept, &mut vals);
                }
                at = end;
                continue;
            }
            let mut run_before = None;
            if let Some(level) = around.last_mut() {
                level.stay += 1;
                run_before = level.run.take();
                level.holds |= stays;
            }
            if let Some(key) = key {
                kept.push(key);
                vals.push(self.vals[key]);
            }
            if is_open || container && !stays {
                let here = vals.len();
                let parent = around.last().map_or(NONE as u64, |level| level.here as u64);
                kept.push(at);
                vals.push(super::Val {
                    tag: val.tag,
                    payload: parent,
                });
                if at == self.stand.open {
                    self.stand.open = here;
                }
                around.push(Around {
                    here,
                    to: end,
                    state,
                    object: kind_of(val.tag) == Kind::Object,
                    nth: 0,
                    stay: 0,
                    run: None,
                    run_before,
                    holds: false,
                    open: is_open,
                });
                at += 1;
                continue;
            }
            kept.extend(at..end);
            vals.extend_from_slice(&self.vals[at..end]);
            at = end;
        }
        self.settle_left_keys(&kept, innermost);
        self.vals = vals;
        self.stay_only(&kept);
        kept
    }

    /// Applies the caller's policy on dangerous keys to the members that leave: of the values only
    /// `kept` stay, and the end of the root judges the keys among those. `open`: the innermost open
    /// container among the values as they still stand.
    fn settle_left_keys_picking(&mut self, kept: &[usize], open: usize) {
        struct Around {
            at: usize,
            end: usize,
            object: bool,
            /// Its child in hand: the key, or which item it is.
            child: usize,
        }
        let policy = self.options.on_dangerous_key;
        if policy == Dangerous::Keep {
            return;
        }
        let mut around: Vec<Around> = Vec::new();
        let mut left = Vec::new();
        let mut at = Doc::ROOT;
        while at < self.vals.len() {
            while around.last().is_some_and(|level| at >= level.end) {
                around.pop();
            }
            if let Some(level) = around.last_mut() {
                if !level.object {
                    level.child += self.items_at(at) as usize;
                } else if self.vals[at].tag & KEYLESS == 0 {
                    level.child = at;
                    at += 1;
                    if at == self.vals.len() {
                        break;
                    }
                    if self.options.is_dangerous_bytes(self.bytes_of(at - 1)) {
                        if kept.binary_search(&(at - 1)).is_err() {
                            let steps = around.iter().map(|level| {
                                if level.object {
                                    return Step::Key(self.string(level.child));
                                }
                                let gone = self.before.iter().find(|gone| gone.0 == level.at);
                                Step::Index(
                                    level.child - 1 + gone.map_or(0, |gone| gone.1 as usize),
                                )
                            });
                            left.push((at - 1, steps.collect::<Vec<_>>()));
                        }
                        // What stands in it goes with it.
                        at = self.after_open(at, open);
                        continue;
                    }
                }
            }
            let kind = kind_of(self.vals[at].tag);
            if matches!(kind, Kind::Array | Kind::Object) {
                around.push(Around {
                    at,
                    end: self.after_open(at, open),
                    object: kind == Kind::Object,
                    child: 0,
                });
            }
            at += 1;
        }
        for (key, path) in left {
            let at = self.log.origin.wrapping_add(self.place_of(key).0);
            let kind = AzaJsonErrorKind::DangerousKey;
            if self.logging {
                self.log.block(self.options, &self.string(key));
            }
            if policy == Dangerous::Reject {
                self.log.refused += 1;
                self.log.stopped |= self.log.refused >= self.errors_left;
                if self.logging || !self.log.decided {
                    self.log.refusals.push(super::Refusal {
                        kind,
                        repair: None,
                        at,
                        path,
                        value: Doc::ROOT,
                        times: 1,
                    });
                }
                self.log.decided = true;
            } else if self.logging {
                let dropped = Logged {
                    kind: AzaJsonRepairKind::DangerousKey,
                    at,
                    path,
                    value: Doc::ROOT,
                    times: 1,
                };
                // Before those of later values, which may be taken back with their value.
                self.log.repairs.insert(0, dropped);
            }
        }
    }

    /// Where the values of the one at `at` end, which may be `open` or around it.
    fn after_open(&self, at: usize, mut open: usize) -> usize {
        while open != NONE && open > at {
            open = self.vals[open].payload as usize;
        }
        if open == at {
            self.vals.len()
        } else {
            self.after(at)
        }
    }

    /// The item read last was left out: those after it keep their place.
    pub(super) fn passes_item(&mut self) {
        let open = self.stand.open;
        if let Some(level) = self
            .picks
            .as_mut()
            .and_then(|picks| picks.levels.last_mut())
            && level.at == open
            && !level.object
        {
            level.walked += 1;
        }
    }

    /// Where each value stands in the input, for a caller who has the selected ones located when the
    /// root ends.
    pub(super) fn located_values(&self) -> Option<Vec<(usize, usize)>> {
        let picks = self.picks.as_ref()?;
        if !self.options.locations || !picks.keeps_selected() {
            return None;
        }
        let whole = |at: usize| self.log.origin.wrapping_add(at);
        let places = self.places.as_ref()?.iter();
        Some(places.map(|&(from, to)| (whole(from), whole(to))).collect())
    }

    fn place_of(&self, at: usize) -> (usize, usize) {
        let places = self.places.as_ref();
        places
            .and_then(|places| places.get(at))
            .copied()
            .unwrap_or_default()
    }

    /// Hands out `text` in pieces a caller can bound their memory by.
    fn give_text(
        &mut self,
        picks: &mut Picks,
        begun: &mut Begun,
        text: AzaJsonString<'static>,
        late: bool,
    ) {
        let bytes = text.bytes();
        if bytes.is_empty() {
            return;
        }
        let first = piece_end(bytes, 0);
        if first == bytes.len() {
            let piece = Picked::Piece {
                id: begun.id,
                text,
                goes_on: false,
            };
            return self.put_out(picks, piece, late);
        }
        let (mut from, mut to) = (0, first);
        while from < bytes.len() {
            let piece = Picked::Piece {
                id: begun.id,
                text: lossless(&bytes[from..to]),
                goes_on: from > 0,
            };
            self.put_out(picks, piece, late);
            (from, to) = (to, piece_end(bytes, to));
        }
    }

    /// What a value test reads of the scalar at `at`.
    fn tested(&self, at: usize) -> Tested<'_> {
        match kind_of(self.vals[at].tag) {
            Kind::Str => Tested::Text(self.bytes_of(at)),
            Kind::True => Tested::Text(b"true"),
            Kind::False => Tested::Text(b"false"),
            Kind::Null => Tested::Text(b"null"),
            Kind::NonJson => Tested::Value(self.non_json_at(at)),
            Kind::Array | Kind::Object => Tested::Nothing,
            // Recovery writes no converted number.
            _ => Tested::Value(crate::AzaJson::Number(self.number_at(at))),
        }
    }

    fn number_at(&self, at: usize) -> AzaJsonNumber<'static> {
        let digits = partial_json_repair_kernels::utf8_text(self.bytes_of(at)).unwrap_or_default();
        crate::number::exactness(digits, self.options.exact_numbers).into_owned()
    }

    fn non_json_at(&self, at: usize) -> crate::AzaJson<'static> {
        match NonJson::from_tag(self.vals[at].payload).number() {
            Some(number) => crate::AzaJson::Number(AzaJsonNumber::Double(number)),
            None => crate::AzaJson::Undefined,
        }
    }

    /// The scalar at `at` as fragments spell it. `source`: they say how the source spells it, so
    /// `NaN` is a word there and a number elsewhere.
    fn scalar_text(&self, at: usize, source: bool) -> (Scalar, AzaJsonString<'static>) {
        let word = |text: &'static str| (Scalar::Literal, AzaJsonString::Text(text.into()));
        match kind_of(self.vals[at].tag) {
            // A caller who gets the source gets it from there.
            Kind::Str if source => (Scalar::String, AzaJsonString::Text("".into())),
            Kind::Str => (Scalar::String, self.string(at)),
            Kind::True => word("true"),
            Kind::False => word("false"),
            Kind::Null | Kind::Array | Kind::Object => word("null"),
            Kind::NonJson => match self.non_json_at(at) {
                crate::AzaJson::Number(number) if !source => (Scalar::Number, spelled(&number)),
                _ => word("undefined"),
            },
            _ => (Scalar::Number, spelled(&self.number_at(at))),
        }
    }

    /// The root is read whole: hands out what is left of it. `cut`: where the input ended in it.
    fn walk_rest_picking(&mut self, cut: Option<&AzaJsonCut>, ended: bool, to: usize) {
        if self.picks.is_none() {
            return;
        }
        self.note_places();
        self.walk_to(Some(&Ending { cut, ended }));
        let Some(mut picks) = self.picks.take() else {
            return;
        };
        // A token of which nothing could be read; what its caller holds of it is all there was.
        if let Some(mut begun) = picks.begun.take()
            && ended
        {
            if picks.what.delivery == Delivery::Source {
                let rest = lossless(&self.json[begun.given.min(to)..to]);
                self.give_text(&mut picks, &mut begun, rest, true);
            }
            let end = Picked::End {
                id: begun.id,
                to: self.log.origin + to,
                complete: false,
                scalar: None,
            };
            self.put_out(&mut picks, end, true);
        }
        picks.given = true;
        self.picks = Some(picks);
    }

    /// The text ends in a scalar: hands out what is read of it for good.
    #[cold]
    fn pick_arriving_picking(&mut self, string: bool) {
        // Something before it may yet read another way.
        if self.token_rests || self.stand.dropping.is_some() || !self.arriving() {
            return;
        }
        let Some(mut picks) = self.picks.take() else {
            return;
        };
        if picks.what.delivery != Delivery::Values {
            picks.certain |= self.fenced || self.is_settled();
            let to = if string {
                self.live
                    .as_ref()
                    .and_then(|live| live.string())
                    .and_then(|string| self.string_to(string, &picks))
            } else {
                self.word_to(&picks).map(|to| (to, true))
            };
            if let Some((to, doubted)) = to {
                self.give_arriving(&mut picks, string, to);
                let live = self.live.as_ref().and_then(|live| live.string());
                if let Some(begun) = &picks.begun {
                    let held = self.json.get(begun.given..).unwrap_or_default();
                    picks.flows = !doubted
                        && (held.iter().copied().all(may_precede_end)
                            || live.is_some_and(|string| {
                                text_to(self.json, begun.given, self.place_quoted(string.quote))
                                    .is_some()
                            }));
                }
            }
        }
        self.picks = Some(picks);
    }

    fn give_arriving(&mut self, picks: &mut Picks, string: bool, to: usize) {
        let Some(level) = picks
            .levels
            .last()
            .filter(|level| level.at == self.stand.open)
        else {
            return;
        };
        if level.dead {
            return;
        }
        let source = picks.what.delivery == Delivery::Source;
        let mut begun = match picks.begun.take() {
            Some(begun) => begun,
            None => {
                // A string is written already, a word is not yet.
                let at = self.vals.len() - usize::from(string);
                let key = level.object.then(|| at - 1);
                let key = key.map(|key| self.bytes_of(key));
                let (state, skip) = picks.child(level, key);
                let mut hits = picks.hits(state, skip);
                // A tested path waits for the whole scalar: a piece cannot be taken back.
                picks.what.selection.untested(&mut hits);
                let from = self.token_at;
                // One nothing asks for may have begun before the text that is held.
                let given = from.wrapping_add(usize::from(string && !source));
                if hits.is_empty() || to <= given {
                    return;
                }
                let id = picks.next_id;
                picks.next_id += 1;
                let start = Picked::Start {
                    id,
                    at: self.log.origin.wrapping_add(from),
                    path: self.path_of(picks, Some((at, level.walked)), &hits),
                    selectors: hits.clone(),
                    scalar: Scalar::String,
                };
                self.put_out(picks, start, false);
                Begun {
                    id,
                    given,
                    sent: 0,
                    selectors: hits,
                }
            }
        };
        debug_assert!(!begun.selectors.is_empty(), "nothing asks for it");
        if to > begun.given {
            let piece = &self.json[begun.given..to];
            if source {
                self.give_text(picks, &mut begun, lossless(piece), false);
            } else {
                let mut text = Vec::with_capacity(piece.len());
                if string {
                    spelled_by(piece, &mut text, self.options);
                } else {
                    text.extend_from_slice(piece);
                }
                begun.sent += text.len();
                self.give_text(picks, &mut begun, lossless(&text), false);
            }
            begun.given = to;
        }
        picks.begun = Some(begun);
    }

    /// Whether more of the string being handed out may leave without a read ([`Self::flow`]).
    pub(in crate::yy) fn flows(&self) -> bool {
        self.picks.as_ref().is_some_and(|picks| picks.flows)
    }

    pub(in crate::yy) fn flows_to(&self) -> Option<usize> {
        self.picks.as_ref()?.flows_to()
    }

    /// The next piece of the string being handed out, in the longer text `json`: what the read would
    /// give, without the read. `None`: only the read can tell. An empty piece: what arrived may
    /// stand before the end of the string.
    ///
    /// Models stream long strings a few bytes at a time, and winding the read back and on again cost
    /// each of those feeds thousands of instructions to find that nothing but letters came.
    ///
    /// The last `plain` bytes are whole characters without a quote, an escape or a control byte, as
    /// whoever appended them saw, so they are not looked at again.
    ///
    /// Text with an escape in it goes to `spelled`, which the stream keeps: a buffer made for each such
    /// token cost more than all else about it.
    fn flow_picking(&mut self, json: &[u8], plain: usize, spelled: &mut Vec<u8>) -> Option<Flowed> {
        let quote = self.live.as_ref()?.string()?.quote;
        let place = self.place_quoted(quote);
        let picks = self.picks.as_mut().filter(|picks| picks.flows)?;
        let begun = picks.begun.as_mut()?;
        let decodes = picks.what.delivery == Delivery::Text;
        flow_on(json, plain, begun, place, (decodes, self.options), spelled)
    }

    /// The caller took text of the string being handed out up to `to` as it stands.
    pub(in crate::yy) fn gave(&mut self, to: usize) {
        if let Some(begun) = self.picks.as_mut().and_then(|picks| picks.begun.as_mut()) {
            begun.gave(to);
        }
    }

    /// The text is read: only that read may tell that its string goes on.
    pub(super) fn stop_flow(&mut self) {
        if let Some(picks) = &mut self.picks {
            picks.flows = false;
        }
    }

    /// Up to where nothing still to come can end the string sooner, and whether something in it
    /// already may have.
    fn string_to(&self, string: &OpenString, picks: &Picks) -> Option<(usize, bool)> {
        if string.is_key() {
            return None;
        }
        let json = self.json;
        let starts = string.starts();
        // What left is the caller's: a doubt about it would only hold back what follows.
        let given = picks.begun.as_ref().map(|begun| begun.given);
        let from = given.unwrap_or(starts).max(starts);
        let read = string.read_to();
        let mut to = read.min(string.first_inner_quote().unwrap_or(read));
        let mut doubted = to < read;
        let from = from.min(to);
        // The quote of the other kind may have closed it.
        let other = if string.quote == b'"' { b'\'' } else { b'"' };
        let mut at = from;
        loop {
            at += partial_json_repair_kernels::find(&json[at..to], &[other]) + 1;
            if at > to {
                break;
            }
            let is_text = is_text(self.place_quoted(string.quote), json, at - 1);
            if is_text != Some(true) {
                doubted |= is_text.is_some();
                to = at - 1;
                break;
            }
        }
        if self.switches.allows(Repair::GuessedStringEnd) {
            for line in [b"\n", b"\r"] {
                let end = from + partial_json_repair_kernels::find(&json[from..to], line);
                doubted |= end < to;
                to = end;
            }
        }
        // So may a separator or closer the next quote follows.
        while to > from
            && matches!(
                json[to - 1],
                b',' | b'{' | b'}' | b'[' | b']' | b' ' | b'\t' | b'\n' | b'\r'
            )
        {
            to -= 1;
        }
        // An escape before what was taken off is whole or none of it.
        if to < read && escapes(&json[from..to]) {
            to -= 1;
        }
        // The first half of a surrogate pair waits for the other.
        if let [.., 0xed, 0xa0..=0xaf, _] = json[from..to] {
            to -= 3;
        } else if let [
            before @ ..,
            b'\\',
            b'u',
            b'd' | b'D',
            b'8'..=b'9' | b'a'..=b'b' | b'A'..=b'B',
            _,
            _,
        ] = &json[from..to]
            && !escapes(before)
        {
            to -= 6;
        }
        // No doubt holds back more than this; past it what left settles what the string is.
        if self.lets_go_strings(picks)
            && let Some(settled) = string.lets_go(json, false, super::room::LOOK_BACK)
            && settled >= super::room::RELEASE
        {
            to = to.max(settled + 1);
        }
        Some((to, doubted))
    }

    /// Up to where the source of the scalar being handed out left.
    pub(in crate::yy) fn given(&self) -> Option<usize> {
        let begun = self.picks.as_ref()?.begun.as_ref()?;
        Some(begun.given)
    }

    fn lets_go_strings(&self, picks: &Picks) -> bool {
        picks.lets_go() && picks.certain
    }

    /// Up to where the word the text ends in is text whatever follows. In a source every token is.
    fn word_to(&self, picks: &Picks) -> Option<usize> {
        let (at, json) = (self.stand.at, self.json);
        let key = self.in_object() && !self.key_pending() || self.stand.want == Want::Comma;
        if key && picks.begun.is_none() || at >= json.len() {
            return None;
        }
        let word = &json[at..];
        let begun = picks.begun.is_some();
        // Dots alone stand for what was left out, and a slash may start a comment.
        if !begun
            && (word.iter().all(|&b| b == b'.')
                || b"\xE2\x80\xA6".starts_with(word)
                || matches!(word[0], b'/' | b'"' | b'\'' | b'`' | b'&' | b'\\' | b'(')
                || matches!(word, [0xE2, 0x80, ..]))
        {
            return None;
        }
        if picks.what.delivery == Delivery::Text && !begun {
            let calls = || {
                (word[0].is_ascii_uppercase() || word[0] == b'n')
                    && form::wrapper_call(word.iter().map(|&b| u32::from(b)), false) != Some(0)
            };
            let first = word.split(|b| matches!(b, b' ' | b'\t')).next();
            let literal = matches!(first, Some(b"true" | b"false" | b"null"));
            let text = matches!(
                crate::scalars::cut_literal(word.trim_ascii_end(), true),
                crate::scalars::Cut::Text
            );
            if self.number_starts() || literal || !text || calls() {
                return None;
            }
        }
        // Layout after it is none of it, nor a comment or a stray escape.
        let mut to = json.len();
        loop {
            to -= Self::space_before(&json[at..to]);
            match json[at..to].last() {
                Some(b'/' | b'\\' | b' ' | b'\t' | 0x0b | 0x0c) => to -= 1,
                _ => break,
            }
        }
        while json.get(to).is_some_and(|b| b & 0xC0 == 0x80) && to > at {
            to -= 1;
        }
        (to > at).then_some(to)
    }

    /// What the caller may have of the root now. Nothing, while the caller may still reject the root
    /// for a key it lacks.
    pub(in crate::yy) fn take_picked(&mut self, to: &mut Vec<Handed>) {
        if let Some(picks) = &mut self.picks
            && picks.certain
            && !picks.out.is_empty()
            && self.options.required_keys.is_empty()
            && !(self.options.object_only && kind_of(self.vals[Doc::ROOT].tag) != Kind::Object)
        {
            picks.given = true;
            hand_on(&mut picks.out, to);
        }
    }

    pub(super) fn has_handed(&self) -> bool {
        self.picks.as_ref().is_some_and(|picks| picks.given)
    }

    /// Whether what is settled ends in something selected or behind its key, or a part is held back.
    fn awaits_part_picking(&self) -> bool {
        self.picks.as_ref().is_some_and(|picks| {
            picks.begun.is_some()
                || picks.is_inside()
                || !picks.out.is_empty()
                || self.settled_key().is_some_and(|(key, object)| {
                    let level = picks.levels.last().filter(|level| level.at == object);
                    // Reading on may have taken the key back, which the next read undoes.
                    let stands = self
                        .vals
                        .get(key)
                        .is_some_and(|key| kind_of(key.tag) == Kind::Str);
                    level.filter(|_| stands).is_none_or(|level| {
                        let (state, skip) = picks.child(level, Some(self.bytes_of(key)));
                        !picks.hits(state, skip).is_empty()
                    })
                })
        })
    }

    /// Whether the string at the cursor is not selected and stands in nothing selected.
    fn passes_string_picking(&self) -> bool {
        let Some(picks) = &self.picks else {
            return false;
        };
        let Some(level) = picks
            .levels
            .last()
            .filter(|level| level.at == self.stand.open)
        else {
            return false;
        };
        if level.object && !self.key_pending() {
            return false;
        }
        if level.dead || picks.begun.is_some() {
            return true;
        }
        let at = self.vals.len();
        let key = level.object.then(|| at.checked_sub(1)).flatten();
        let key = key.map(|key| self.bytes_of(key));
        let (state, skip) = picks.child(level, key);
        picks.hits(state, skip).is_empty()
    }

    /// The first `from` bytes of the text are gone, and of the values only `kept` stay. `within`: the
    /// text now starts in the scalar being handed out.
    fn picks_let_go_picking(&mut self, from: usize, kept: &[usize], within: bool) {
        let Some(picks) = &mut self.picks else {
            return;
        };
        let now = |at: usize| kept.partition_point(|&old| old < at);
        // A container that closed since the last walk may be gone, with all in it.
        let stay = picks.levels.iter();
        let stay = stay.take_while(|level| kept.binary_search(&level.at).is_ok());
        let stay = stay.count();
        picks.levels.truncate(stay);
        for level in &mut picks.levels {
            level.at = now(level.at);
        }
        picks.next = now(picks.next);
        if let Some(begun) = &mut picks.begun {
            begun.given = begun.given.saturating_sub(from);
            if within && self.stand.within == Some(super::WORD) {
                begun.sent = begun.given;
            } else if within {
                // The first byte stands for the opening quote.
                let again = self.json.get(1..begun.given).unwrap_or_default();
                let mut text = Vec::new();
                spelled_by(again, &mut text, self.options);
                begun.sent = text.len();
            }
        }
    }
}

/// Appends the text that `piece` of a string spells, as the caller gets it.
pub(super) fn spelled_by(piece: &[u8], text: &mut Vec<u8>, options: &AzaJsonParser) {
    #[cfg(feature = "safe-text")]
    let from = text.len();
    unescape(piece, text, options.keep_script_escapes, false);
    #[cfg(feature = "safe-text")]
    if options.safe_text {
        let end = text.len();
        let to = crate::chars::clean(text, from, end);
        text.truncate(to);
    }
}

/// How the root ended.
struct Ending<'c> {
    cut: Option<&'c AzaJsonCut>,
    /// The input ended, or the root did; not the caller's patience.
    ended: bool,
}

impl Ending<'_> {
    fn cuts_string(&self) -> bool {
        self.cut
            .is_some_and(|cut| cut.kind == AzaJsonCutKind::String)
    }

    fn cuts_scalar(&self) -> bool {
        self.cut.is_some_and(|cut| {
            matches!(
                cut.kind,
                AzaJsonCutKind::String | AzaJsonCutKind::Number | AzaJsonCutKind::Literal
            )
        })
    }
}

/// Whether a separator or closer the next quote may follow, or a space around one.
pub(crate) fn may_precede_end(byte: u8) -> bool {
    matches!(byte, b',' | b'{' | b'}' | b'[' | b']' | b' ' | b'\t')
}

/// The next piece of the string `begun`, which stands at `place` ([`Recovery::flow`]). `decodes`: the caller
/// gets what the source spells, by the caller's `options`.
#[inline(always)]
pub(super) fn flow_on(
    json: &[u8],
    plain: usize,
    begun: &mut Begun,
    place: Place,
    (decodes, options): (bool, &AzaJsonParser),
    spelled: &mut Vec<u8>,
) -> Option<Flowed> {
    let rest = json.get(begun.given..)?;
    let waited = &rest[..rest.len().saturating_sub(plain)];
    let calm = waited.iter().all(|&b| may_precede_end(b));
    let (to, escaped) = if calm {
        (rest.len(), false)
    } else {
        let (to, escaped) = text_to(json, begun.given, place)?;
        // The rest of a character arrives with the next text.
        (to - crate::parse::split_character(&rest[..to]), escaped)
    };
    let held = rest[..to].iter().rev();
    let held = held.take_while(|&&b| may_precede_end(b)).count();
    if held > super::room::LOOK_BACK {
        return None;
    }
    let piece = &rest[..to - held];
    if !calm {
        partial_json_repair_kernels::utf8_text(piece)?;
    }
    let escaped = escaped && decodes;
    if escaped {
        spelled.clear();
        // Nearly every escape is one letter.
        let simple = OpenString::append(piece, place.quote, 0, spelled, &mut [None; 2]);
        if simple.is_none() || spelled.is_empty() {
            spelled.clear();
            spelled_by(piece, spelled, options);
            // Half a character waits for the read.
            partial_json_repair_kernels::utf8_text(spelled)?;
        }
    }
    let at = begun.given..begun.given + piece.len();
    begun.given = at.end;
    begun.sent += if escaped { spelled.len() } else { at.len() };
    Some(Flowed {
        id: begun.id,
        at,
        spelled: escaped,
    })
}

/// How much of `json` behind `from` is text of the open string whatever follows, and whether an escape
/// stands in it. `None`: only the read can tell.
pub(super) fn text_to(json: &[u8], from: usize, place: Place) -> Option<(usize, bool)> {
    let rest = &json[from..];
    let (mut to, mut escaped) = (0, false);
    loop {
        to += partial_json_repair_kernels::string_stop(&rest[to..]);
        match rest[to..] {
            // The rest of the escape arrives with the next text.
            [] | [b'\\'] => return Some((to, escaped)),
            // A whole one, whatever follows it: the judging steps over an escaped quote too. Of any
            // other only the read can tell.
            [b'\\', ..] => {
                let Ok((_, len)) = crate::escapes::escape(rest, to) else {
                    // The rest of the escape, or the other half of its character, arrives later too.
                    return is_begun(&rest[to..]).then_some((to, escaped));
                };
                (to, escaped) = (to + len, true);
            }
            [b'\'', ..] if place.quote == b'"' => match is_text(place, json, from + to) {
                None => return Some((to, escaped)),
                Some(true) => to += 1,
                Some(false) => return None,
            },
            _ => return None,
        }
    }
}

/// Whether `escape` may become one of four digits, or a pair of them that spells one character.
pub(super) fn is_begun(escape: &[u8]) -> bool {
    let digits = |of: &[u8]| of.iter().all(u8::is_ascii_hexdigit);
    match escape {
        [b'\\'] => true,
        [b'\\', b'u', begun @ ..] if begun.len() < 4 => digits(begun),
        [
            b'\\',
            b'u',
            b'd' | b'D',
            b'8' | b'9' | b'a' | b'b' | b'A' | b'B',
            c,
            d,
            low @ ..,
        ] => {
            digits(&[*c, *d])
                && match low {
                    [] | [b'\\'] => true,
                    [b'\\', b'u', begun @ ..] if begun.len() < 4 => digits(begun),
                    _ => false,
                }
        }
        _ => false,
    }
}

/// Whether the quote of the other kind at `at` is text whatever follows. `None`: what tells has yet to
/// arrive.
fn is_text(place: Place, json: &[u8], at: usize) -> Option<bool> {
    match place.behind(json, at, |_| true) {
        Behind::Text => Some(true),
        Behind::Json => Some(false),
        Behind::End | Behind::Begun => None,
    }
}

/// Whether `text` ends in the backslash of an escape.
fn escapes(text: &[u8]) -> bool {
    text.iter().rev().take_while(|&&b| b == b'\\').count() % 2 == 1
}

/// Where the piece of `text` from `from` on ends: after so many units, never within a character.
pub(super) fn piece_end(text: &[u8], from: usize) -> usize {
    // A byte is one unit at most, so as many bytes as units are left always fit: they are counted as
    // a block, and what they leave as a smaller one.
    let (mut at, mut left) = (from, crate::units::FRAGMENT_UNITS);
    while left > 0 {
        let Some(block) = text.get(at..at + left) else {
            return text.len();
        };
        let units = partial_json_repair_kernels::utf16_units(block);
        at += left;
        // Its last byte starts a character of two units, of which one fits.
        if units > left {
            return at - 1;
        }
        left -= units;
    }
    let behind = text[at..].iter().position(|byte| byte & 0xC0 != 0x80);
    behind.map_or(text.len(), |more| at + more)
}

/// Moves all of `from` behind what `to` holds. The list as a whole where that is nothing: its items
/// are large, and each passes several lists on its way to the caller.
pub(in crate::yy) fn hand_on(from: &mut Vec<Handed>, to: &mut Vec<Handed>) {
    if to.is_empty() {
        core::mem::swap(from, to);
    } else {
        to.append(from);
    }
}

pub(super) fn lossless(text: &[u8]) -> AzaJsonString<'static> {
    AzaJsonString::from_wtf8(text.to_vec().into())
}

pub(super) fn spelled(number: &AzaJsonNumber<'_>) -> AzaJsonString<'static> {
    let mut text = alloc::string::String::new();
    match number {
        AzaJsonNumber::Exact(digits) => text.push_str(digits),
        AzaJsonNumber::Double(number) if number.is_nan() => text.push_str("NaN"),
        AzaJsonNumber::Double(number) if number.is_infinite() => {
            text.push_str(if *number > 0.0 {
                "Infinity"
            } else {
                "-Infinity"
            });
        }
        AzaJsonNumber::Double(number) => crate::canonical::write_f64(*number, &mut text),
    }
    AzaJsonString::Text(text.into())
}
