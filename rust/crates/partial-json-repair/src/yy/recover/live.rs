//! A read that goes on over text still arriving.
//!
//! What a quote, a comma or a closer means can rest on what follows it, so a token read where the
//! text ends may read another way once more has arrived. The state before the first such token is
//! kept (`Mark`), with every older value written since. More text undoes those tokens and reads
//! them again; everything before them is read once. What the end leaves open is closed the same
//! way, so the value can be shown at any moment and reading goes on as if it had not been.

use alloc::vec::Vec;

use super::{
    Brackets, Closers, Doc, End, Kind, Log, Logged, NONE, PAD, Recovery, RowWalk, Signs, Val, Want,
    grow::{BeforeGrowth, Growing, OpenContainers},
    kind_of,
    text::OpenString,
};
use crate::report::AzaJsonCut;

/// Why text that arrives in pieces is read.
#[derive(Clone, Copy, PartialEq, Eq)]
pub(crate) enum Look {
    /// No more follows: the end of the input settles what is left.
    End,
    /// For the values that ended.
    Values,
    /// To show the value still arriving too.
    View,
    /// The caller stops: what is left is handed over, though the input did not end here.
    Stop,
}

/// How much text may be read again for one view. Past it a token that still rests on the end is
/// taken as read, and the value is read again from its start before it is delivered.
const FAR: usize = 1 << 12;

/// Where normalized numbers stand while the text can still grow: past any input.
pub(super) const NUMBERS: usize = 1 << if usize::BITS > 32 { 40 } else { 31 };

pub(super) struct Live {
    mark: Mark,
    /// Values older than the mark, as they were before each change since.
    undo: Vec<(usize, Val)>,
    /// How many of the values older than the mark never left their place.
    kept: usize,
    /// Repairs older than the mark that were taken back, last one first.
    gone: Vec<Logged>,
    /// How much text there was at the last read.
    seen: usize,
    /// More text may follow.
    open: bool,
    /// For a view no more than [`FAR`] is read again.
    look: Look,
    /// A token was taken as read though it rests on where the text ended.
    forced: bool,
    /// What was read since the mark cannot be undone: the root is read from its start.
    again: bool,
    /// The values as they stood before a list was put around them, which moved them all.
    unwrapped: Option<alloc::boxed::Box<Unwrapped>>,
    tail: StringTail,
    /// What the wrong closers read so far rest on, and the same up to the mark.
    balance: Option<Balance>,
    settled_balance: Option<Balance>,
    /// How often one of them turned out to be read wrong.
    misread: u8,
    /// The document a view reads, and by how much its normalized numbers moved.
    lent: Option<(crate::yy::DocHandle, usize)>,
    /// Only a view borrowing our own document must undo its growth.
    before_growth: Option<BeforeGrowth>,
    /// It was tried up to here, and met what is no JSON or the end of the root.
    barred: usize,
    untouched: Untouched,
}

/// How far no setting leaves out or moves a value, all of them settled, so a view looks only at those
/// behind it: to look at all of them each time costs the square of the text.
#[derive(Default)]
struct Untouched {
    to: usize,
    /// The containers open there, from the root inwards. Each may hold more values since, and may have
    /// closed behind them, so what is open later does not tell them. `None`: the read still has to go
    /// back to its mark, where they are the open ones ([`Recovery::undo`]).
    within: Option<Vec<usize>>,
}

/// What putting a list around the values read so far changes. Reading the root again instead costs
/// each view the whole text when every item closes that list too early (`[[0]],[1]],[2]]`).
struct Unwrapped {
    vals: Vec<Val>,
    places: Option<Vec<(usize, usize)>>,
    /// What the log says of values.
    repairs: Vec<Logged>,
    refusals: Vec<super::Refusal>,
    limited: Vec<(
        crate::AzaJsonRepairKind,
        usize,
        crate::AzaJsonSourcePath<'static>,
    )>,
    undo: Vec<(usize, Val)>,
    kept: usize,
    gone: Vec<Logged>,
    owners: Vec<(usize, usize)>,
}

/// How often a root is read from its start because a wrong closer was read wrong. After that what
/// follows such a closer is read again each time instead, as a text can change its mind at every token.
const MISREADS: u8 = 4;

/// By how few closers an answer may hold and still count as read for good, in a root where one turned
/// out wrong before. In `[[0]],[1]],[2]],` each item closes the list too early, and only the last few
/// of any piece are in doubt: reading those again costs less than the root.
const NEAR_THE_EDGE: i64 = 2;

#[cfg(test)]
#[test]
fn closers_that_change_their_mind_read_alike_in_pieces_of_any_size() {
    let items = |item: &str| {
        let all = (0..90).map(|i| item.replace('N', &alloc::format!("{i}")));
        all.collect::<Vec<_>>().join(",")
    };
    let shapes = [
        items("[N]]"),
        items("{\"a\":[N}"),
        items("{\"a\":N}]"),
        // The balance goes up, down and up again: answers given early come close to the edge late.
        [items("[N]]"), items("{\"a\":[[N]"), items("[N]]]")].join(","),
    ];
    for text in shapes.map(|items| alloc::format!("[{items}]")) {
        // A stream does not join marked roots as a whole read does, so it is held against itself.
        let read = |size: usize, views: bool| {
            let mut stream =
                crate::AzaJsonStreamParser::new(crate::AzaJsonParser::default()).viewed();
            let mut roots = Vec::new();
            for piece in text.as_bytes().chunks(size) {
                roots.extend(stream.feed(piece).map(|root| alloc::format!("{root:?}")));
                if views {
                    let _ = stream.view();
                }
            }
            roots.extend(stream.end().map(|root| alloc::format!("{root:?}")));
            roots
        };
        let whole = read(text.len(), false);
        for size in [1, 2, 3, 5, 7, 16, 61, 256, 1024] {
            for views in [false, true] {
                assert!(
                    read(size, views) == whole,
                    "{size} {views}: {}",
                    &text[..40]
                );
            }
        }
    }
}

#[cfg(all(test, feature = "report"))]
#[test]
fn log_survives_checkpoint_rollback() {
    let mut parser = crate::AzaJsonParser {
        diagnostics: crate::AzaJsonDiagnosticsMode::On,
        ..Default::default()
    };
    parser.recover = parser
        .recover
        .without(crate::AzaJsonSwitchableRepair::SingleQuote);
    let text = alloc::format!("[{}0]", "{\"a\":'x'},\n".repeat(256));
    let expected = parser
        .parse(text.as_str())
        .unwrap_err()
        .diagnostics
        .unwrap();
    let mut stream = crate::AzaJsonStreamParser::new(parser).viewed();
    let mut items = alloc::vec::Vec::new();
    for chunk in text.as_bytes().chunks(text.len() - 3) {
        items.extend(stream.feed(chunk));
        let _ = stream.view();
    }
    items.extend(stream.end());
    assert_eq!(items.len(), 1);
    let report = items.pop().unwrap().unwrap_err().diagnostics.unwrap();
    assert_eq!(report.errors.len(), 256);
    for (a, b) in report.errors.iter().zip(&expected.errors) {
        assert_eq!((a.line, a.column, &a.path), (b.line, b.column, &b.path));
    }
}

/// What a wrong closer means rests on how many closers the text has left. The read goes on past it
/// all the same: it is taken back only when text that arrives changes the answer.
#[derive(Clone, Copy)]
pub(super) struct Balance {
    /// The first wrong closer itself is provisional. A refusal at
    /// that byte can still disappear when another closer arrives.
    from: usize,
    /// Counts start just after that closer, which is already consumed.
    all: Closers,
    passed: Closers,
    /// Each of them is read the same way while `all` is in here.
    holds: (i64, i64),
}

impl Balance {
    /// Whether every wrong closer is still read as it was, now that the text is `json`.
    pub(super) fn stands(&mut self, json: &[u8]) -> bool {
        self.all.count_on(json);
        (self.holds.0..self.holds.1).contains(&self.all.net)
    }
}

/// The state of a read between two tokens.
struct Mark {
    vals: usize,
    digits: usize,
    repairs: usize,
    refusals: usize,
    /// Dropping an item moves its refusals to its parent. Only the
    /// owner can change in a settled entry, never its path or position.
    owners: Vec<(usize, usize)>,
    refused: usize,
    decided: bool,
    malformed: usize,
    malformed_at: usize,
    stopped: bool,
    limited: usize,
    /// How much the values took.
    used: usize,
    within: Option<u8>,
    began: Option<usize>,
    passing: super::room::Passing,
    text_to: usize,
    open: usize,
    depth: usize,
    flagged: usize,
    doubled: u64,
    unclosable: [Option<usize>; 2],
    rows: Option<RowWalk>,
    ready: bool,
    wait: u8,
    backoff: u8,
    at: usize,
    want: Want,
    comma: Option<usize>,
    key_at: usize,
    last_end: usize,
    brackets: Brackets,
    spelled: bool,
    signs: Signs,
    at_the_end: bool,
    broken: bool,
    dropping: Option<usize>,
    cut_word: bool,
}

/// The value still arriving, as far as it is read.
pub(crate) struct Shown {
    pub(crate) doc: crate::yy::DocHandle,
    /// The part of the input its text is a copy of.
    pub(crate) source: core::ops::Range<usize>,
    /// Where the text stops it; `None`: it is whole, and what follows decides whether it stands.
    pub(crate) cut: Option<AzaJsonCut>,
    /// How many containers are open, from the root inwards.
    pub(crate) open: usize,
    /// How many bytes at the end of the open string more text may still change.
    pub(crate) pending: usize,
    /// Some setting leaves out or moves a part of it ([`Doc::acted_on`]).
    pub(crate) acted_on: bool,
    /// What was met in it, without what only its unfinished end is to blame for.
    pub(crate) log: Log,
}

/// Only a settled read may release source or hand a caller part of a string.
#[derive(Default)]
enum StringTail {
    #[default]
    Reread,
    Reading(OpenString),
    // The entire shown value is provisional. Its offset identifies the last slot in case
    // a filter or a limit dropped the string before the view was built.
    Preview {
        from: usize,
        quote: u8,
    },
}

impl Live {
    pub(super) fn preview(&mut self, from: usize, quote: u8) {
        if self.open && self.look == Look::View {
            self.tail = StringTail::Preview { from, quote };
        }
    }

    pub(super) fn continue_string(&mut self, string: OpenString) {
        self.tail = StringTail::Reading(string);
    }

    pub(super) fn string_over_limit(&mut self) {
        if let StringTail::Reading(string) = &mut self.tail {
            string.over = true;
        }
    }

    pub(super) fn string(&self) -> Option<&OpenString> {
        match &self.tail {
            StringTail::Reading(string) => Some(string),
            StringTail::Reread | StringTail::Preview { .. } => None,
        }
    }

    pub(super) fn take_string(&mut self) -> Option<OpenString> {
        match core::mem::take(&mut self.tail) {
            StringTail::Reading(string) => Some(string),
            StringTail::Reread | StringTail::Preview { .. } => None,
        }
    }

    pub(super) fn save_refusal_owner(&mut self, index: usize, value: usize) {
        if index < self.mark.refusals {
            self.mark.owners.push((index, value));
        }
    }

    #[cfg(feature = "select")]
    pub(super) fn settled_repairs(&self) -> usize {
        self.mark.repairs - self.gone.len()
    }

    /// Settled repairs left with what was handed out; `left` of all stay.
    #[cfg(feature = "select")]
    pub(super) fn handed_repairs(&mut self, left: usize) {
        if self.gone.is_empty() {
            self.mark.repairs = self.mark.repairs.min(left);
        }
    }

    /// A settled value turned out to need another repair: `all` of them stand.
    #[cfg(feature = "select")]
    pub(super) fn noted_repairs(&mut self, all: usize) {
        self.mark.repairs = all + self.gone.len();
    }

    /// Of the bound, `used` is taken by what is settled.
    pub(super) fn kept_room(&mut self, used: usize) {
        self.mark.used = used;
    }

    /// A settled value was handed out: `used` is what the ones before it take.
    #[cfg(feature = "select")]
    pub(super) fn made_room(&mut self, used: usize) {
        self.mark.used = used;
    }

    /// Up to where the text is read for good, within the string it ends in.
    pub(super) fn settled_text(&self) -> usize {
        let within = self.string().map_or(0, OpenString::read_to);
        self.certain(self.mark.at.max(within))
    }

    /// Nothing behind a wrong closer is certain, though it is read once.
    fn certain(&self, to: usize) -> usize {
        self.settled_balance
            .map_or(to, |balance| to.min(balance.from))
    }
}

impl Recovery<'_, '_> {
    /// Expects more text than there is.
    pub(in crate::yy) fn go_live(&mut self) {
        let live = Live {
            mark: self.mark(),
            undo: Vec::new(),
            kept: self.vals.len(),
            gone: Vec::new(),
            seen: self.json.len(),
            open: true,
            look: Look::Values,
            forced: false,
            again: false,
            unwrapped: None,
            tail: StringTail::Reread,
            balance: None,
            settled_balance: None,
            misread: 0,
            lent: None,
            before_growth: None,
            barred: 0,
            untouched: Untouched::default(),
        };
        self.live = Some(alloc::boxed::Box::new(live));
        self.touched.set(false);
    }

    /// Whether more text may follow.
    pub(super) fn arriving(&self) -> bool {
        self.live.as_ref().is_some_and(|live| live.open)
    }

    /// Whether the caller stops here.
    pub(super) fn stops(&self) -> bool {
        self.live
            .as_ref()
            .is_some_and(|live| live.look == Look::Stop)
    }

    /// Whether it was taken further than the text that arrived settles.
    pub(in crate::yy) fn is_forced(&self) -> bool {
        self.live.as_ref().is_some_and(|live| live.forced)
    }

    /// An inferred closer can spend the last error without moving the cursor.
    /// Only a checkpoint that keeps the stop can commit it before input ends.
    pub(in crate::yy) fn stop_stands(&self) -> bool {
        self.live
            .as_ref()
            .is_none_or(|live| live.mark.stopped && live.certain(live.mark.at) == self.at)
            || self.log.limit().is_some()
    }

    /// Up to where the next read starts, within the string the text ends in.
    pub(in crate::yy) fn read_to(&self) -> usize {
        self.live
            .as_ref()
            .map_or(self.at, |live| live.settled_text())
    }

    /// The key that is settled while its value is not, and the object it stands in.
    #[cfg(feature = "select")]
    pub(super) fn settled_key(&self) -> Option<(usize, usize)> {
        let mark = &self.live.as_ref()?.mark;
        let object = self.vals.get(mark.open)?;
        let waits = mark.want == Want::Colon
            || mark.want == Want::Value && kind_of(object.tag) == Kind::Object;
        waits.then(|| (mark.vals - 1, mark.open))
    }

    /// How much of the text is read for good.
    pub(in crate::yy) fn settled_to(&self) -> usize {
        self.live
            .as_ref()
            .map_or(self.at, |live| live.certain(live.mark.at))
    }

    /// Closers minus openers in the text behind the cursor, which counts only what arrived since the
    /// last time. `None`: what follows cannot be taken back, or was too often.
    pub(super) fn closers_so_far(&mut self) -> Option<i64> {
        #[cfg(feature = "select")]
        let selects = self.picks.is_some();
        #[cfg(not(feature = "select"))]
        let selects = false;
        if self.let_go || self.room.is_some() || selects {
            return None;
        }
        let live = self.live.as_ref()?;
        // A final or speculative read can stop recording decisions, but
        // must continue the count from the first wrong closer. Starting
        // again here can put the same brackets on the other side of a quote.
        if live.balance.is_none() && (!live.open || live.misread >= MISREADS || self.touched.get())
        {
            return None;
        }
        if live.balance.is_none() {
            let first = Balance {
                from: self.at - 1,
                all: self.count_closers(),
                passed: Closers::from(self.at),
                holds: (i64::MIN, i64::MAX),
            };
            self.live.as_mut()?.balance = Some(first);
        }
        let balance = self.live.as_mut()?.balance.as_mut()?;
        if balance.passed.to > self.at {
            return None;
        }
        balance.passed.count_on(&self.json[..self.at]);
        balance.passed = Closers {
            net: balance.passed.net,
            ..Closers::from(self.at)
        };
        balance.all.count_on(self.json);
        Some(balance.all.net - balance.passed.net)
    }

    /// Whether the `left` closers are fewer than `than`, which decides how a wrong one is read.
    pub(super) fn fewer(&mut self, left: i64, than: i64) -> bool {
        let fewer = left < than;
        self.log.seldom_mut().closers.note(self.at, than, fewer);
        if let Some(live) = &self.live
            && live.open
            && live.misread > 0
            && (left - than).abs() <= NEAR_THE_EDGE
        {
            self.touched.set(true);
        }
        if !self.touched.get()
            && let Some(balance) = self.live.as_mut().and_then(|live| live.balance.as_mut())
        {
            let edge = balance.passed.net + than;
            let (from, to) = &mut balance.holds;
            if fewer {
                *to = edge.min(*to);
            } else {
                *from = edge.max(*from);
            }
        }
        fewer
    }

    fn mark(&self) -> Mark {
        Mark {
            vals: self.vals.len(),
            digits: self.digits.len(),
            repairs: self.log.repairs.len(),
            refusals: self.log.refusals.len(),
            owners: Vec::new(),
            refused: self.log.refused,
            decided: self.log.decided,
            malformed: self.log.malformed,
            malformed_at: self.malformed_at,
            stopped: self.log.stopped,
            limited: self.log.limited().len(),
            used: self.room.as_ref().map_or(0, |room| room.used),
            within: self.within,
            began: self.began,
            passing: self.passing,
            text_to: self.text_to,
            open: self.open,
            depth: self.depth,
            flagged: self.flagged,
            doubled: self.doubled,
            unclosable: self.unclosable,
            rows: self.rows,
            ready: self.ready,
            wait: self.wait,
            backoff: self.backoff,
            at: self.at,
            want: self.want,
            comma: self.comma,
            key_at: self.key_at,
            last_end: self.last_end,
            brackets: self.brackets,
            spelled: self.spelled,
            signs: self.signs,
            at_the_end: self.at_the_end,
            broken: self.broken,
            dropping: self.dropping,
            cut_word: self.cut_word,
        }
    }

    /// Between two tokens: what was read up to here stands, unless it rests on where the text ends.
    #[inline]
    pub(super) fn settle(&mut self) {
        if self.live.is_some() {
            self.settle_live();
        }
    }

    #[cold]
    fn settle_live(&mut self) {
        let Some(mut live) = self.live.take() else {
            return;
        };
        if live.open {
            let touched = self.touched.get();
            // Reading a root again needs its text from the start.
            #[cfg(feature = "select")]
            let handed = self.has_handed();
            #[cfg(not(feature = "select"))]
            let handed = false;
            let force = touched
                && live.look == Look::View
                && !(self.let_go || handed)
                && self.at - live.mark.at > FAR
                // A list put around the values for now is not to stay. Where it always is there, it does.
                && (live.unwrapped.is_none() || self.at - live.mark.at > 2 * FAR);
            if !touched || force {
                live.forced |= force;
                live.mark = self.mark();
                live.settled_balance = live.balance;
                live.undo.clear();
                live.gone.clear();
                (live.kept, live.again) = (self.vals.len(), false);
                live.unwrapped = None;
                self.touched.set(false);
                if let Some(room) = &mut self.room {
                    room.settle();
                }
            }
        }
        self.live = Some(live);
    }

    /// The value at `at` is about to change.
    #[inline]
    pub(super) fn save(&mut self, at: usize) {
        if self.live.is_some() {
            self.save_live(at);
        }
    }

    #[cold]
    fn save_live(&mut self, at: usize) {
        if let Some(live) = &mut self.live
            && at < live.kept
        {
            live.undo.push((at, self.vals[at]));
        }
    }

    /// Every open container is about to change.
    #[inline]
    pub(super) fn save_open(&mut self) {
        if self.live.is_some() {
            let mut at = self.open;
            while at != NONE {
                self.save(at);
                at = self.vals[at].payload as usize;
            }
        }
    }

    /// Drops the values from `to` on.
    #[inline]
    pub(super) fn drop_from(&mut self, to: usize) {
        if self.live.is_some() || self.room.is_some() {
            self.drop_kept(to);
        }
        self.vals.truncate(to);
        self.forget_kept_from(to);
    }

    #[cold]
    fn drop_kept(&mut self, to: usize) {
        if let Some(live) = &mut self.live {
            if to < live.untouched.to {
                live.untouched = Untouched::default();
            }
            while live.kept > to {
                live.kept -= 1;
                live.undo.push((live.kept, self.vals[live.kept]));
            }
        }
        if let Some(room) = &mut self.room {
            room.drop_from(to);
        }
    }

    /// Takes the last repair back.
    pub(super) fn drop_repair(&mut self) {
        let last = self.log.repairs.pop();
        if let Some(live) = &mut self.live
            && self.log.repairs.len() < live.mark.repairs - live.gone.len()
        {
            live.gone.extend(last);
        }
    }

    /// A list or object is about to be put around the values. Undoing that restores them, or reads the
    /// root again where more than them would have to be.
    pub(super) fn wrapping(&mut self) {
        #[cfg(feature = "select")]
        let selects = self.picks.is_some();
        #[cfg(not(feature = "select"))]
        let selects = false;
        let restores = !selects && self.room.is_none();
        let Some(live) = &mut self.live else {
            return;
        };
        if live.unwrapped.is_some() {
            return;
        }
        if !live.open || live.again || !restores {
            live.again = true;
            return;
        }
        live.unwrapped = Some(alloc::boxed::Box::new(Unwrapped {
            vals: self.vals.clone(),
            places: self.places.clone(),
            repairs: self.log.repairs.clone(),
            refusals: self.log.refusals.clone(),
            limited: self.log.limited().to_vec(),
            undo: core::mem::take(&mut live.undo),
            // Nothing that changes from here on has to be kept.
            kept: core::mem::take(&mut live.kept),
            gone: core::mem::take(&mut live.gone),
            owners: core::mem::take(&mut live.mark.owners),
        }));
        live.untouched = Untouched::default();
    }

    /// Takes the list around the values away again.
    fn unwrap(&mut self, live: &mut Live) {
        let Some(before) = live.unwrapped.take() else {
            return;
        };
        (self.vals, self.places) = (before.vals, before.places);
        self.log.repairs = before.repairs;
        self.log.refusals = before.refusals;
        if let Some(seldom) = &mut self.log.seldom {
            seldom.limited = before.limited;
        }
        (live.undo, live.kept) = (before.undo, before.kept);
        (live.gone, live.mark.owners) = (before.gone, before.owners);
        self.forget_kept_from(0);
    }

    /// Goes on over the text as it is now. `open`: more may follow. Whether that takes anything
    /// back: over the same text the read stands where it stopped.
    /// The second: how much of the text before the cursor was let go.
    pub(in crate::yy) fn resume(&mut self, open: bool, look: Look) -> (bool, usize) {
        let Some(mut live) = self.live.take() else {
            return (false, 0);
        };
        live.look = look;
        let same = live.seen == self.json.len() && live.open == open;
        // A stop also takes the word at the end, which every other read leaves for more text.
        if same && live.lent.is_none() && matches!(look, Look::Values | Look::View) {
            self.live = Some(live);
            return (false, 0);
        }
        if let Some((lent, moved)) = live.lent.take() {
            // It may have grown by text this read is not to see yet.
            self.held = self.held.min(self.json.len());
            let mut doc = lent.into_doc();
            self.text = core::mem::take(&mut doc.text);
            self.vals = core::mem::take(&mut doc.vals);
            self.text.truncate(self.held + PAD);
            self.text[self.held..].fill(0);
            if !self.digits.is_empty() {
                let numbers = NUMBERS - moved;
                self.move_kept(numbers, |payload| payload + moved);
            }
            if let Some(before) = live.before_growth.take() {
                before.leave(&mut self.vals);
                self.restore(live.mark.at, self.held);
            }
        }
        #[cfg(feature = "select")]
        self.stop_flow();
        (live.seen, live.open) = (self.json.len(), open);
        self.unlisted = self.source.malformed.is_empty();
        if let Some(balance) = &mut live.settled_balance
            && !balance.stands(self.json)
        {
            (live.again, live.misread) = (true, live.misread + 1);
        }
        self.undo(&mut live);
        // The malformed places were counted in a shorter text.
        let next = self.source.malformed.get(self.log.malformed);
        self.malformed_at = next.map_or(usize::MAX, |bad| bad.start - self.log.origin);
        let gone = self.let_go_of(live);
        if let Some(live) = &mut self.live {
            live.seen = self.json.len();
        }
        (true, gone)
    }

    /// Lets go of settled text, right after everything later was undone.
    fn let_go_of(&mut self, mut live: alloc::boxed::Box<Live>) -> usize {
        if !self.stood_at_mark(&live) {
            self.live = Some(live);
            return 0;
        }
        let mut string = live.take_string();
        // What is kept beside the text is found only while more text may follow.
        self.live = Some(live);
        let gone = self.let_go(string.as_mut());
        let mark = (gone > 0).then(|| self.mark());
        if let Some(live) = &mut self.live {
            // One whose own text stays is read again: where it stood in the longer text is no place now.
            if let Some(string) = string.filter(|_| gone == 0 || self.within.is_some()) {
                live.continue_string(string);
            }
            if let Some(mark) = mark {
                (live.mark, live.kept) = (mark, self.vals.len());
                if let Some(room) = &mut self.room {
                    room.settle();
                }
            }
        }
        gone
    }

    /// The caller took what it gets of the text so far: takes back what rests on where the text ends,
    /// and lets go of what nothing needs. How much text that was; the next read goes on after it.
    #[cfg(feature = "select")]
    pub(in crate::yy) fn rest(&mut self) -> usize {
        if self.json.len() < super::room::RELEASE {
            return 0;
        }
        let Some(mut live) = self.live.take() else {
            return 0;
        };
        self.undo(&mut live);
        let gone = self.let_go_of(live);
        // Nothing stands for the end of this text any more.
        if let Some(live) = &mut self.live {
            live.seen = usize::MAX;
        }
        gone
    }

    /// Moves the read on over the text of the open string that left without one (`Self::flow`), and
    /// lets go of what nothing needs, as [`Self::rest`] does. How much text that was; zero: only a read
    /// can tell where it stands.
    ///
    /// All of that text was judged when it left. Reading it once more, only to have the read stand
    /// behind it, cost a long reply as much as taking it in.
    #[cfg(feature = "select")]
    pub(in crate::yy) fn pass_over(&mut self) -> usize {
        use super::room::{LOOK_BACK, RELEASE};
        let Some(given) = self.flows_to() else {
            return 0;
        };
        let Some(mut live) = self.live.take() else {
            return 0;
        };
        let stands = !live.again && live.lent.is_none() && live.settled_balance.is_none();
        if stands {
            self.undo(&mut live);
            live.seen = usize::MAX;
        }
        let settled = stands && self.open != NONE && self.is_settled() && self.stood_at_mark(&live);
        let json = self.json;
        let moved = match &mut live.tail {
            StringTail::Reading(string) if settled => {
                string.pass_over(json, given, LOOK_BACK, RELEASE)
            }
            _ => false,
        };
        if !moved {
            self.live = Some(live);
            return 0;
        }
        self.let_go_of(live)
    }

    /// Whether the read is back at the last settled token and not at the root's start.
    fn stood_at_mark(&self, live: &Live) -> bool {
        self.at == live.mark.at && self.vals.len() == live.mark.vals && live.undo.is_empty()
    }

    /// Moves what is kept beside the text: normalized numbers, and strings whose text was let go.
    pub(super) fn move_kept(&mut self, from: usize, to: impl Fn(usize) -> usize) {
        for val in &mut self.vals {
            if matches!(kind_of(val.tag), Kind::Number | Kind::Str) && val.payload as usize >= from
            {
                val.payload = to(val.payload as usize) as u64;
            }
        }
    }

    fn undo(&mut self, live: &mut Live) {
        self.touched.set(false);
        live.balance = live.settled_balance;
        // What was counted to the end of a shorter text.
        (self.rest, self.lone_ticks, self.unclosed_to) = (None, 0, 0);
        self.call = false;
        if live.again {
            // The values moved, so none of the older ones stands where the mark knows it.
            self.start_over(live);
            return;
        }
        self.unwrap(live);
        self.vals.truncate(live.kept);
        for (at, val) in live.undo.drain(..).rev() {
            if at == self.vals.len() {
                self.vals.push(val);
            } else {
                self.vals[at] = val;
            }
        }
        self.log
            .repairs
            .truncate(live.mark.repairs - live.gone.len());
        self.log.repairs.extend(live.gone.drain(..).rev());
        live.kept = live.mark.vals;
        let mark = &mut live.mark;
        self.digits.truncate(mark.digits);
        self.log.refusals.truncate(mark.refusals);
        for (index, value) in mark.owners.drain(..).rev() {
            self.log.refusals[index].value = value;
        }
        self.log.refused = mark.refused;
        self.log.decided = mark.decided;
        self.log.malformed = mark.malformed;
        self.malformed_at = mark.malformed_at;
        self.log.stopped = mark.stopped;
        if let Some(seldom) = &mut self.log.seldom {
            seldom.limited.truncate(mark.limited);
        }
        (self.within, self.began, self.passing) = (mark.within, mark.began, mark.passing);
        self.text_to = mark.text_to;
        if let Some(room) = &mut self.room {
            room.undo(mark.used);
            if self.passing == super::room::Passing::Nothing {
                room.cut = None;
            }
        }
        self.open = mark.open;
        self.depth = mark.depth;
        self.flagged = mark.flagged;
        self.doubled = mark.doubled;
        self.unclosable = mark.unclosable;
        self.rows = mark.rows;
        self.ready = mark.ready;
        self.wait = mark.wait;
        self.backoff = mark.backoff;
        self.at = mark.at;
        self.want = mark.want;
        self.comma = mark.comma;
        self.key_at = mark.key_at;
        self.last_end = mark.last_end;
        self.brackets = mark.brackets;
        self.spelled = mark.spelled;
        self.signs = mark.signs;
        self.at_the_end = mark.at_the_end;
        self.broken = mark.broken;
        self.dropping = mark.dropping;
        self.cut_word = mark.cut_word;
        if live.untouched.within.is_none() {
            let (mut within, mut at) = (Vec::new(), self.open);
            while live.untouched.to > 0 && at != NONE {
                if at < live.untouched.to {
                    within.push(at);
                }
                at = self.vals[at].payload as usize;
            }
            within.reverse();
            live.untouched.within = Some(within);
        }
        // Strings read since stand decoded over their source. One still open stays as it is.
        let (mut from, to) = (self.at.min(self.held), self.held);
        if let Some(string) = live.string() {
            let over = string.written_over();
            self.restore(from, over.start.min(to));
            from = over.end.min(to);
        }
        self.restore(from, to);
    }

    /// Reads the root from its first byte again.
    fn start_over(&mut self, live: &mut Live) {
        self.vals.clear();
        self.digits.clear();
        #[cfg(feature = "select")]
        if let Some(picks) = &mut self.picks {
            picks.start_over();
        }
        self.restore(0, self.held);
        live.undo.clear();
        live.gone.clear();
        live.tail = StringTail::Reread;
        (live.balance, live.settled_balance) = (None, None);
        (live.again, live.unwrapped) = (false, None);
        (live.kept, live.untouched) = (0, Untouched::default());
        let origin = self.log.origin.cast_signed();
        let before = |at: usize| at.cast_signed() < origin;
        // What was met before the root was noted before it had a value.
        self.log
            .repairs
            .retain(|r| r.value == Doc::ROOT && before(r.at));
        self.log
            .refusals
            .retain(|r| r.value == Doc::ROOT && before(r.at));
        self.log.refused = self.log.refusals.len();
        self.log.decided = self.log.decisive().is_some();
        self.log.stopped = false;
        if let Some(seldom) = &mut self.log.seldom {
            seldom.limited.retain(|(_, at, _)| before(*at));
        }
        (self.within, self.began) = (None, None);
        (self.passing, self.text_to) = (super::room::Passing::Nothing, 0);
        if let Some(room) = &mut self.room {
            room.clear();
        }
        (self.open, self.depth, self.flagged, self.at) = (NONE, 0, 0, 0);
        self.doubled = 0;
        (self.unclosable, self.rows, self.dropping) = ([None; 2], None, None);
        (self.ready, self.wait, self.backoff) = (true, 0, 0);
        (self.want, self.comma, self.key_at, self.last_end) = (Want::Value, None, 0, 0);
        (self.brackets, self.signs) = (Brackets::Written, Signs::None);
        (self.spelled, self.at_the_end) = (false, false);
        self.broken = false;
        self.cut_word = false;
        self.forget_kept_from(0);
        live.mark = self.mark();
    }

    /// Every place it holds that counts from the start of the text the read got, and whether the
    /// caller may be told of it as a refusal.
    fn noted_places(&mut self, mut each: impl FnMut(&mut usize, bool)) {
        use super::room::Passing;
        each(&mut self.log.start, false);
        self.log.places(&mut each);
        let mut passed = |passing: &mut Passing| {
            if let Passing::Number(from, _) = passing {
                each(from, true);
            }
        };
        passed(&mut self.passing);
        if let Some(live) = &mut self.live {
            passed(&mut live.mark.passing);
            live.gone.iter_mut().for_each(|r| each(&mut r.at, false));
            if let Some(before) = &mut live.unwrapped {
                before
                    .repairs
                    .iter_mut()
                    .for_each(|r| each(&mut r.at, false));
                before
                    .refusals
                    .iter_mut()
                    .for_each(|r| each(&mut r.at, true));
                let limited = before.limited.iter_mut();
                limited.for_each(|(_, at, _)| each(at, false));
                before.gone.iter_mut().for_each(|r| each(&mut r.at, false));
            }
        }
        #[cfg(feature = "select")]
        if let Some(picks) = &mut self.picks {
            picks.places(&mut each);
        }
    }

    /// Tells `each` place in the text a caller may still be told of, and whether as a refusal.
    pub(in crate::yy) fn places(
        &mut self,
        options: &crate::AzaJsonParser,
        each: &mut impl FnMut(usize, bool),
    ) {
        self.noted_places(|at, refused| each(*at, refused));
        let origin = self.log.origin;
        let mut inside = |at: usize, refused: bool| each(origin.wrapping_add(at), refused);
        inside(self.key_at, true);
        self.began.into_iter().for_each(|at| inside(at, true));
        if let Some(live) = &self.live {
            inside(live.mark.key_at, true);
            let began = live.mark.began.into_iter();
            began.for_each(|at| inside(at, true));
        }
        let Some(places) = &self.places else {
            return;
        };
        let lent = self.live.as_ref().and_then(|live| live.lent.as_ref());
        let values = lent.map_or(self.vals.len(), |(doc, _)| doc.values());
        for (value, &(from, to)) in places.iter().enumerate().take(values) {
            let text = match lent {
                Some((doc, _)) => (doc.kind(value) == Kind::Str).then(|| doc.bytes(value)),
                None => (kind_of(self.vals[value].tag) == Kind::Str).then(|| self.bytes_of(value)),
            };
            if options.locations || text.is_some() {
                inside(
                    from,
                    text.is_some_and(|text| super::refuses_as_key(options, text)),
                );
            }
            if options.locations {
                inside(to, false);
            }
        }
    }

    /// The caller dropped the first `bytes` of its text, with `malformed` bad places in them.
    pub(in crate::yy) fn release(&mut self, bytes: usize, malformed: usize) {
        self.log.malformed -= malformed;
        if let Some(live) = &mut self.live {
            live.mark.malformed -= malformed;
        }
        self.log.origin -= bytes;
        self.noted_places(|at, _| *at = at.wrapping_sub(bytes));
    }

    /// Lengthens the string the shown value `doc` ends in by what `json` got since: `false` where
    /// more than that may have changed, and nothing was done. It costs the new text alone, which is
    /// what a view of a long answer taken at each token needs.
    pub(in crate::yy) fn lengthen(
        &mut self,
        json: &[u8],
        doc: &mut crate::yy::DocHandle,
        pending: &mut usize,
    ) -> bool {
        #[cfg(feature = "select")]
        let selects = self.picks.is_some();
        #[cfg(not(feature = "select"))]
        let selects = false;
        // Normalized numbers stand behind the text.
        if selects || self.room.is_some() || self.places.is_some() || !self.digits.is_empty() {
            return false;
        }
        let held = self.held;
        let Some(live) = &mut self.live else {
            return false;
        };
        let Some(new) = json.get(held..).filter(|_| live.open && live.seen == held) else {
            return false;
        };
        let at = match &live.tail {
            StringTail::Reading(string) => string.takes_at(held),
            StringTail::Preview { from, .. } => doc.vals.last().and_then(|v| {
                (kind_of(v.tag) == Kind::Str
                    && v.payload as usize == *from
                    && (v.tag >> 8) as usize == *pending)
                    .then_some(*from + *pending)
            }),
            StringTail::Reread => None,
        };
        let Some(at) = at else { return false };
        // The count takes quotes as they come, so a bracket in the text may change it.
        if live
            .balance
            .as_mut()
            .is_some_and(|balance| !balance.stands(json))
        {
            return false;
        }
        // The read and the caller's view are the two that hold it.
        if live.lent.take().is_none() {
            return false;
        }
        let taken = doc.alone().is_some_and(|shown| {
            let Doc { text, vals, .. } = shown;
            text.truncate(held);
            text.extend_from_slice(new);
            // What it spells is written behind it first: where it goes the source may stand still.
            let taken = match &mut live.tail {
                StringTail::Reading(string) => string.take(new, held, text),
                StringTail::Preview { quote, .. } => {
                    OpenString::append(new, *quote, held, text, &mut [None; 2])
                        .inspect(|len| *pending += len)
                }
                StringTail::Reread => None,
            };
            if let Some(len) = taken {
                let from = text.len() - len;
                text.copy_within(from.., at);
                self.held += new.len();
                if let Some(value) = vals.last_mut() {
                    value.tag += (len as u64) << 8;
                }
            }
            text.truncate(self.held);
            text.resize(self.held + PAD, 0);
            taken.is_some()
        });
        live.seen = self.held;
        live.lent = Some((doc.clone(), NUMBERS - (self.held + PAD)));
        taken
    }

    /// Whether the value shown last may grow by the text behind the mark.
    fn grows(&self) -> bool {
        use super::{Brackets::Written, room::Passing::Nothing};
        #[cfg(feature = "select")]
        let selects = self.picks.is_some();
        #[cfg(not(feature = "select"))]
        let selects = false;
        // Normalized numbers stand behind the text.
        let plain = !selects
            && self.room.is_none()
            && self.places.is_none()
            && self.digits.is_empty()
            && !self.let_go
            && self.through == super::ReadThrough::Root
            && self.log.limit().is_none();
        let Some(live) = self.live.as_ref().filter(|live| plain && live.open) else {
            return false;
        };
        let mark = &live.mark;
        live.lent.is_some()
            && !live.again
            && live.unwrapped.is_none()
            && live.barred <= mark.at
            && mark.open != NONE
            && (mark.flagged, mark.doubled) == (0, 0)
            && mark.brackets == Written
            && (mark.within, mark.began, mark.dropping) == (None, None, None)
            && mark.passing == Nothing
            && !(mark.stopped || mark.cut_word)
            && mark.limited == self.log.limited().len()
    }

    /// Whether every refusal was met in front of the mark, so no text to come takes one back.
    pub(in crate::yy) fn settled_refusals(&self) -> bool {
        self.live
            .as_ref()
            .is_some_and(|live| live.mark.refused == self.log.refused)
    }

    /// Whether nothing was repaired or left out so far that JSON does not say in another spelling.
    pub(in crate::yy) fn undamaged(&self) -> bool {
        let log = &self.log;
        let settled = !self.broken && !self.let_go && self.spelled;
        settled
            && log.refused == 0
            && log.limited().is_empty()
            && log
                .seldom
                .as_ref()
                .is_none_or(|seldom| seldom.blocked.is_empty())
    }

    /// Hands the shown value `doc` over to grow by the JSON behind the mark, where the read stands
    /// until [`Self::take_back`]. `None`: it has to be read on ([`Self::resume`]).
    pub(in crate::yy) fn hand_over(&mut self, doc: &mut crate::yy::DocHandle) -> Option<Growing> {
        if !self.grows() {
            return None;
        }
        let mut live = self.live.take()?;
        let json = self.json;
        let balance = &mut live.settled_balance;
        if balance
            .as_mut()
            .is_some_and(|balance| !balance.stands(json))
        {
            self.live = Some(live);
            return None;
        }
        // Only a caller who kept an earlier view still holds it then.
        live.lent = None;
        let shown = doc.for_change();
        core::mem::swap(&mut self.text, &mut shown.text);
        core::mem::swap(&mut self.vals, &mut shown.vals);
        live.tail = StringTail::Reread;
        self.undo(&mut live);
        if !self.options.cut_suffix.is_empty() {
            // The suffix the view showed stands behind the source, where a growing value has zeros.
            self.text.truncate(self.held);
            self.text.resize(self.held + PAD, 0);
        }
        // Whatever comes next, it is another text than the one read last.
        live.seen = usize::MAX;
        // Layout behind a quote leaves the string open for more, and a bare word may end in one too.
        let quoted = self.want == Want::Comma && matches!(json[self.last_end - 1], b'"' | b'\'');
        let to_come = (self.want, self.comma.is_some());
        let growing = if quoted {
            None
        } else {
            let limits = (self.max_depth, self.options);
            Growing::from(
                &mut self.vals,
                (self.at, self.held),
                OpenContainers::Borrowed(self.open, &mut live.before_growth),
                to_come,
                limits,
            )
        };
        core::mem::swap(&mut self.text, &mut shown.text);
        core::mem::swap(&mut self.vals, &mut shown.vals);
        let growing = growing.map(|mut growing| {
            growing.balance = live.settled_balance;
            growing
        });
        if growing.is_none() {
            live.barred = json.len();
            live.lent = Some((doc.clone(), 0));
        }
        self.live = Some(live);
        growing
    }

    /// [`Self::hand_over`] of a value the caller's settings leave out or move a part of. This read
    /// keeps its own document, with all it read, and what the settings leave of that grows in another.
    /// To make that takes as long as the value is, so it is done where the read stops at damage, and
    /// not for each view. `None`: the open value is none of those that stay, or not the last.
    pub(in crate::yy) fn hand_over_acted(&mut self) -> Option<(Growing, Doc)> {
        if !self.grows() {
            return None;
        }
        let mut live = self.live.take()?;
        let json = self.json;
        let balance = &mut live.settled_balance;
        let stands = balance.as_mut().is_none_or(|balance| balance.stands(json));
        let lent = live.lent.take().filter(|_| stands);
        let Some((lent, moved)) = lent else {
            self.live = Some(live);
            return None;
        };
        let mut own = lent.into_doc();
        self.text = core::mem::take(&mut own.text);
        self.vals = core::mem::take(&mut own.vals);
        debug_assert!(
            moved == NUMBERS - (self.held + PAD),
            "no number stands behind"
        );
        // The suffix a view showed may stand behind the source.
        self.text.truncate(self.held);
        self.text.resize(self.held + PAD, 0);
        live.tail = StringTail::Reread;
        self.undo(&mut live);
        live.seen = usize::MAX;
        let quoted = self.want == Want::Comma && matches!(json[self.last_end - 1], b'"' | b'\'');
        let shown = (!quoted).then(|| self.shown_apart()).flatten();
        if shown.is_none() {
            live.barred = json.len();
        }
        let doc = Doc::of(
            core::mem::take(&mut self.text),
            core::mem::take(&mut self.vals),
        );
        live.lent = Some((crate::yy::DocHandle::new(doc), NUMBERS - (self.held + PAD)));
        let balance = live.settled_balance;
        self.live = Some(live);
        shown.map(|(mut growing, doc)| {
            growing.balance = balance;
            (growing, doc)
        })
    }

    /// What the caller's settings leave of the value read so far, ready to grow.
    fn shown_apart(&self) -> Option<(Growing, Doc)> {
        let mut around = Vec::new();
        let mut at = self.open;
        while at != NONE {
            around.push(at);
            at = self.vals[at].payload as usize;
        }
        around.reverse();
        let mut whole = Doc::of(self.text.clone(), self.vals.clone());
        let waits = matches!(self.want, Want::Colon | Want::Value)
            && kind_of(self.vals[self.open].tag) == Kind::Object;
        let waiting = waits.then(|| whole.vals.pop()).flatten();
        let len = whole.vals.len();
        for &at in &around {
            whole.vals[at].payload = (len - at) as u64;
        }
        let mut doc = Doc::of(Vec::new(), whole.vals.clone());
        doc.text = core::mem::take(&mut whole.text);
        let mut doc = doc.with_settings(self.options);
        // Each open container has to be the last value of the one around it here too.
        let mut open = alloc::vec![Doc::ROOT];
        for (of, inner) in around.windows(2).map(|pair| (pair[0], pair[1])) {
            let at = open[open.len() - 1];
            let object = usize::from(doc.kind(at) == Kind::Object);
            let (mut child, end) = (at + 1, doc.next(at));
            while child < end && doc.next(child + object) < end {
                child = doc.next(child + object);
            }
            let same = child < end
                && doc.kind(child + object) == whole.kind(inner)
                && match object {
                    0 => doc.len(at) == whole.len(of),
                    // A key stands once in what is left, or all of its name went.
                    _ => {
                        let Val { tag, payload } = whole.vals[inner - 1];
                        doc.bytes(child) == &doc.text[payload as usize..][..(tag >> 8) as usize]
                    }
                };
            if !same {
                return None;
            }
            open.push(child + object);
        }
        let mut before = NONE;
        for &at in &open {
            doc.vals[at].payload = before as u64;
            before = at;
        }
        doc.vals.extend(waiting);
        let growing = Growing::from(
            &mut doc.vals,
            (self.at, self.held),
            OpenContainers::Separate(open),
            (self.want, self.comma.is_some()),
            (self.max_depth, self.options),
        )?;
        Some((growing, doc))
    }

    /// Takes back what grew: the next [`Self::resume`] goes on from the mark.
    pub(in crate::yy) fn take_back(&mut self, doc: &crate::yy::DocHandle, grown: Growing) {
        if let Some(live) = &mut self.live {
            if grown.refused {
                live.barred = grown.held;
            }
            // This read's own document stands as it did.
            if grown.apart {
                return;
            }
            // The token still waiting on a delimiter may never have entered the document.
            self.held = grown.copied();
            live.lent = Some((doc.clone(), 0));
            debug_assert!(live.before_growth.is_some());
        }
    }

    /// The value as far as it is read, which ended there as `end` says. It is lent: the next
    /// [`Self::resume`] takes it back, or copies it when a view still holds it.
    pub(in crate::yy) fn show(&mut self, end: End) -> Shown {
        // The place of the value reaches to the cursor, so the text it is looked up in must too.
        self.hold(self.at);
        let mut log = Log {
            refusals: self.log.refusals.clone(),
            stopped: self.log.stopped,
            index: self.log.index,
            ..Log::default()
        };
        if !self.log.limited().is_empty() || self.log.limit().is_some() {
            let shown = log.seldom_mut();
            shown.limited = self.log.limited().to_vec();
            shown.limit = self.log.limit();
        }
        #[cfg(feature = "select")]
        if let Some(values) = self.located_values() {
            log.seldom_mut().values = Some(values);
        }
        let open = match (end, self.dropping) {
            (End::Closed(_), _) => 0,
            (_, None) => self.depth,
            // What is read only to be dropped is no part of the value.
            (_, Some(dropping)) => {
                let (mut at, mut open) = (self.open, 0);
                while at != NONE {
                    open += usize::from(at < dropping);
                    at = self.vals[at].payload as usize;
                }
                open
            }
        };
        let cut = match end {
            End::Closed(_) => None,
            End::Cut { string } => self.finish_cut(string),
            End::Stopped | End::Paused => self.finish_stopped(),
        };
        self.text.extend_from_slice(&self.digits);
        let moved = NUMBERS - (self.held + PAD);
        if !self.digits.is_empty() {
            self.move_kept(NUMBERS, |payload| payload - moved);
        }
        let mut doc = Doc::of(
            core::mem::take(&mut self.text),
            core::mem::take(&mut self.vals),
        );
        let suffix = &self.options.cut_suffix;
        let mut pending = 0;
        if cut
            .as_ref()
            .is_some_and(|cut| cut.kind == crate::AzaJsonCutKind::String)
        {
            let string = self.live.as_ref().and_then(|live| live.string());
            pending = string.map_or_else(
                || doc.vals.last().map_or(0, |val| (val.tag >> 8) as usize),
                OpenString::unsettled,
            );
            if !suffix.is_empty() {
                doc.extend_last_string(suffix);
            }
        }
        doc.text.extend_from_slice(&[0; PAD]);
        let acts = self.options.acts_on_keys() || !self.options.skips_nothing();
        let acted_on = acts && {
            let known = self.live.as_ref().map(|live| &live.untouched);
            let within = known.and_then(|known| known.within.as_deref());
            let from = known.map_or(0, |known| known.to);
            doc.acted_on(self.options, from, within.unwrap_or_default())
        };
        let doc = crate::yy::DocHandle::new(doc);
        if let Some(live) = &mut self.live {
            if acts && !acted_on {
                let mark = &live.mark;
                // What is read only to be dropped is not shown: other values take its place.
                let to = mark.dropping.unwrap_or_else(|| {
                    // A key whose value has yet to arrive is not shown.
                    let waits = matches!(mark.want, Want::Colon | Want::Value)
                        && mark.open != NONE
                        && doc.kind(mark.open) == Kind::Object;
                    mark.vals - usize::from(waits)
                });
                live.untouched = Untouched { to, within: None };
            }
            live.lent = Some((doc.clone(), moved));
        }
        Shown {
            doc,
            source: self.log.origin..self.log.origin + self.held,
            cut,
            open,
            pending,
            acted_on,
            log,
        }
    }
}
