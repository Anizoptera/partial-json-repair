//! The value shown last, grown in place by JSON that arrives behind it.
//!
//! A view closes what the text leaves open. Taking that back, reading a token and closing it again
//! costs recovery thousands of instructions, whatever arrived. Here every open container ends
//! at the document boundary. Only a closer or a hidden member gives it a separate end.
//!
//! It reads JSON and the damage that has one reading whatever follows: single quotes, line breaks in
//! a text, comments, a comma before a closer, a bare word as a key, Python's words. Going to recovery
//! for one of those costs a view several times what the rest of it does. What anything else means is
//! recovery's to say: it goes on from its own mark, which stands where this began
//! ([`BeforeGrowth::leave`]), and reads that text again. A value that held damage ends there too.

use alloc::{boxed::Box, string::String, vec::Vec};

use super::{
    Doc, Kind, NONE, PAD, PassedComments, Reader, Stop, Val, Want, check::number_end, kind_of,
    live::Balance,
};
use crate::AzaJsonParser;
use crate::chars::{CommentEnd, comment_end};
use crate::document::key_index::KeyIndex;
use crate::escapes::unfinished_escape;
use crate::report::{AzaJsonCut, AzaJsonCutKind, AzaJsonPathStep as Step};
use crate::stream::{News, Open};
use partial_json_repair_kernels::Seen;

/// What may stand at the cursor.
#[derive(Clone, Copy, PartialEq)]
enum Next {
    /// Behind an opening bracket: the first item or key, or the closer.
    First,
    /// Behind a comma: an item or a key.
    Item,
    /// Behind a key.
    Colon,
    /// Behind a colon.
    Value,
    /// Behind a value: a comma or the closer.
    Comma,
    /// The same behind a string that nothing but layout followed, so more text may still take its
    /// quote for a part of it.
    CommaOrText,
    /// Inside [`Growing::string`].
    Text,
}

/// A string whose closing quote has yet to arrive.
#[derive(Clone, Copy, PartialEq)]
struct Quoted {
    quote: u8,
    key: bool,
    /// Where its text starts, and how long that is so far.
    from: usize,
    len: usize,
    /// Only a literal line break can leave the end of the string in doubt.
    tail: LineTail,
    /// Up to where its source is read.
    read: usize,
}

/// A comma and trailing whitespace may belong to the next member. Keep their start even
/// before a newline arrives, so a view never scans the same indentation twice.
#[derive(Clone, Copy, PartialEq)]
struct LineTail {
    start: usize,
    checked: usize,
    newline: bool,
}

impl LineTail {
    /// An escape settles everything through its decoded end, including an escaped newline.
    const fn after(end: usize) -> Self {
        Self {
            start: end,
            checked: end,
            newline: false,
        }
    }
}

/// Recovery resumes from these slots when a view gives its document back.
/// The growing reader only needs the current stack, never the old one.
pub(super) struct BeforeGrowth {
    vals: usize,
    left: Vec<(usize, u64)>,
    waiting: Option<Val>,
}

pub(super) enum OpenContainers<'a> {
    /// The original needs its tags back when the view returns it.
    Borrowed(usize, &'a mut Option<BeforeGrowth>),
    /// A filtered copy already has its own stack and needs no rollback.
    Separate(Vec<usize>),
}

/// The grammar still expects the same item. Only a boundary can change the view.
#[derive(Clone, Copy)]
enum Unfinished {
    BareKey,
    Number,
    Comment,
    WordGap,
}

impl Unfinished {
    fn key_byte(byte: u8) -> bool {
        byte.is_ascii_alphanumeric() || byte == b'_'
    }

    fn number_byte(byte: u8) -> bool {
        matches!(byte, b'0'..=b'9' | b'-' | b'+' | b'.' | b'e' | b'E')
    }

    fn word_space(byte: u8) -> bool {
        matches!(byte, b' ' | b'\t')
    }

    fn continues(self, text: &[u8], at: usize, from: usize) -> bool {
        let mut new = text[from..].iter().copied();
        match self {
            Self::BareKey => new.all(Self::key_byte),
            Self::Number => new.all(Self::number_byte),
            Self::WordGap => new.all(Self::word_space),
            Self::Comment => {
                let kind = text[at + 1];
                // A trailing star can start the closer, except the star in the opener.
                let start = (from - usize::from(kind == b'*')).max(at + 2);
                matches!(comment_end(text, kind, start), CommentEnd::Open(_))
            }
        }
    }
}

/// Later feeds can extend a token without changing the document behind a snapshot.
#[derive(Clone, Copy)]
struct Pending {
    kind: Unfinished,
    /// The prefix already in the document. Later bytes live only in the stream.
    copied: usize,
}

/// What an open string took of a token ([`Growing::push_text`]), and how many bytes at its end more
/// text may change.
#[derive(Clone, Copy)]
pub(crate) enum Took {
    /// Nothing, and nothing changed.
    Nothing,
    /// All of it as it stands, so its source can be had back from there.
    Source(usize),
    /// All of it with its escapes read, which made the string this much longer.
    Decoded(usize, usize),
}

pub(crate) struct Growing {
    /// Where its root starts in the stream's text.
    pub(crate) start: usize,
    /// Input examined from there. A waiting token still lives in the stream buffer.
    pub(crate) held: usize,
    /// How wrong closers before it are read rests on the closers that follow.
    pub(super) balance: Option<Balance>,
    /// It may end the root itself: it began it, or recovery did and has nothing to judge.
    pub(crate) ends_here: bool,
    /// It met what it does not read.
    pub(super) refused: bool,
    /// The caller accepts every repair that is on by default, so damage with one reading is read here.
    mends: Mends,
    /// Damage was read, or a key the caller refuses.
    mended: bool,
    /// Up to where the text is read.
    at: usize,
    next: Next,
    unfinished: Option<Pending>,
    /// The last string that began.
    string: Quoted,
    /// Kept from piece to piece: a reader that knew nothing would guess anew at each.
    blocks_from: super::super::BlocksFrom,
    /// So many bytes behind it, held too, begin a character whose end has not come. Only between
    /// [`Self::push_text`] and [`Self::give_back`].
    begun: usize,
    /// The open containers from the root inwards.
    open: Vec<usize>,
    /// The key whose value has yet to arrive: no value shows it before.
    key: Option<Val>,
    max_depth: usize,
    /// It grows in a document of its own, which holds what the caller's settings leave of the value
    /// ([`super::Recovery::hand_over_acted`]).
    pub(super) apart: bool,
    /// What a caller of [`Self::news`] last saw, and saw before.
    looks: Option<Box<[Look; 2]>>,
    /// What the caller's settings change of what is shown. `None`: nothing, as for nearly every caller,
    /// who so pays for none of it.
    asked: Option<Box<Asked>>,
    /// Those that act on members wait for its end ([`Self::fresh`]): applied to all of it at once they
    /// cost a third of judging each member as it comes.
    pub(crate) settles_last: bool,
}

/// What a caller's settings change of a value while it is shown.
struct Asked {
    /// Some setting acts on keys.
    guards: bool,
    /// The bytes that stood where the caller's `cut_suffix` stands now ([`Growing::show_suffix`]).
    under: Vec<u8>,
    /// The keys of the wide objects that are open, where the caller wants each key once.
    names: Vec<Names>,
    /// Where the key stands of a member the caller skips or drops, or [`NONE`]. It is the last value of all, and
    /// the containers around it end in front of it, so nobody sees it; the next member takes its place.
    hidden: usize,
    /// Where the value stands whose key the hidden member repeats, or [`NONE`]: the caller sees the
    /// last value in the place of the first ([`Self::fill_in`]).
    repeated: usize,
    /// A value changed that a caller may have seen ([`Growing::news`]).
    changed: bool,
    /// The last look saw the text still writing a string in the place of an earlier one.
    repeating: bool,
    /// A key was met that the caller refuses. Recovery tells of it, which has to end the root then.
    refuses: bool,
    /// The paths the caller skips.
    #[cfg(feature = "select")]
    skips: Option<crate::selector::LeavesMember>,
}

impl Asked {
    #[inline]
    fn by(options: &AzaJsonParser) -> Option<Box<Self>> {
        let guards = !options.skips_nothing() || options.acts_on_keys();
        (guards || !options.cut_suffix.is_empty()).then(|| {
            Box::new(Self {
                guards,
                under: Vec::new(),
                names: Vec::new(),
                hidden: NONE,
                repeated: NONE,
                changed: false,
                repeating: false,
                refuses: false,
                #[cfg(feature = "select")]
                skips: options.leaves().map(|leaves| leaves.by_member()),
            })
        })
    }
}

/// Whether `paths` lead to the member `key` of the last one of `open`: the containers around it, from the
/// root inwards, among `vals`, whose keys stand in `text`.
#[cfg(feature = "select")]
pub(crate) fn leaves_member(
    paths: &crate::selector::PathWalk,
    key: &[u8],
    text: &[u8],
    vals: &[Val],
    open: &[usize],
) -> bool {
    use crate::selector::{Follow, Label};
    let state = open.windows(2).fold(paths.root(), |state, open| {
        let Val { tag, .. } = vals[open[0]];
        if kind_of(tag) == Kind::Array {
            // An item is never skipped, so each stands where it stood in the text.
            return paths.child(state, Label::Index((tag >> 8) as usize - 1));
        }
        let Val { tag, payload } = vals[open[1] - 1];
        paths.child_key(state, &text[payload as usize..][..(tag >> 8) as usize])
    });
    paths.done(paths.child_key(state, key))
}

/// The keys of one open object that has too many to compare each new one with.
struct Names {
    object: usize,
    index: KeyIndex,
    /// The member behind those the index holds.
    next: usize,
}

/// So many members are compared one by one with a new key before an index is made of them.
const COMPARED: u64 = 16;

impl Asked {
    #[inline(never)]
    fn judge(
        &mut self,
        options: &AzaJsonParser,
        (key, value): (Val, Val),
        text: &[u8],
        vals: &mut Vec<Val>,
        open: &[usize],
    ) -> bool {
        use crate::{AzaJsonDangerousKeyPolicy as Dangerous, AzaJsonDuplicateKeys as Repeated};
        if !self.guards {
            return true;
        }
        let object = open[open.len() - 1];
        let key = &text[key.payload as usize..][..(key.tag >> 8) as usize];
        self.drop_hidden(vals, open);
        let skips = self.hidden == NONE && !options.skips_nothing();
        if options.on_dangerous_key != Dangerous::Keep && options.is_dangerous_bytes(key) {
            self.refuses |= options.on_dangerous_key == Dangerous::Reject;
            self.hide(vals, open);
            return true;
        }
        if (options.duplicate_keys != Repeated::Keep || skips)
            && let Some(first) = self.repeats(key, text, vals, object)
        {
            // Which of two members of one name a path means is for recovery, and so is a container in
            // the place of the first: it would take the place of all that stands behind that.
            let scalar = !matches!(kind_of(value.tag), Kind::Array | Kind::Object);
            let fits = scalar
                && options.duplicate_keys == Repeated::Resolve
                && options.skips_nothing()
                && options.cut_suffix.is_empty()
                && options
                    .recover
                    .allows(crate::AzaJsonSwitchableRepair::DuplicateKey);
            if fits && self.hidden == NONE {
                self.replace(vals, open, first + 1);
            }
            return fits;
        }
        if skips && self.skips(key, text, vals, open) {
            self.hide(vals, open);
        }
        true
    }

    /// Hides the member about to come, unless it is in a hidden one.
    fn hide(&mut self, vals: &mut [Val], open: &[usize]) {
        if self.hidden == NONE {
            self.hidden = vals.len();
            vals[open[open.len() - 1]].tag -= 1 << 8;
            // Until this member leaves, the visible end is fixed even as the
            // discarded subtree grows. Charge the change only at its boundaries.
            for &at in open {
                vals[at].payload = (self.hidden - at) as u64;
            }
        }
    }

    /// Hides the member about to come, whose value the one at `first` becomes.
    fn replace(&mut self, vals: &mut Vec<Val>, open: &[usize], first: usize) {
        if matches!(kind_of(vals[first].tag), Kind::Array | Kind::Object) {
            let size = vals[first].payload as usize;
            vals.drain(first + 1..first + size);
            // Its keys stand elsewhere now.
            self.names
                .retain(|names| names.object < open[open.len() - 1]);
        }
        self.repeated = first;
        self.hide(vals, open);
    }

    /// Has the value the hidden member repeats read as that does by now.
    fn fill_in(&mut self, vals: &mut [Val]) {
        if self.repeated != NONE
            && let Some(&value) = vals.get(self.hidden + 1)
        {
            let old = core::mem::replace(&mut vals[self.repeated], value);
            self.changed |= (old.tag, old.payload) != (value.tag, value.payload);
        }
    }

    /// Whether no setting acts on a key in `new`, whose first is whole and which the reader of clean input
    /// goes through. That a key repeats, only each object tells, and with one that a path may mean either.
    fn leaves(&self, options: &AzaJsonParser, new: &[u8]) -> bool {
        !self.guards
            || self.hidden == NONE
                && options.duplicate_keys == crate::AzaJsonDuplicateKeys::Keep
                && options.skips_nothing()
                && options.keeps_keys_of_json(new)
    }

    /// Drop the hidden member when its own object resumes. Closing a child keeps it hidden.
    #[inline]
    fn drop_hidden(&mut self, vals: &mut Vec<Val>, open: &[usize]) {
        if self.hidden != NONE && open[open.len() - 1] < self.hidden {
            self.fill_in(vals);
            self.repeated = NONE;
            vals.truncate(self.hidden);
            for &at in open {
                vals[at].payload = NONE as u64;
            }
            while self
                .names
                .last()
                .is_some_and(|last| last.object >= self.hidden)
            {
                self.names.pop();
            }
            self.hidden = NONE;
        }
    }

    /// Whether the caller skips the member `key` of the last one of `open`.
    #[cfg(feature = "select")]
    fn skips(&self, key: &[u8], text: &[u8], vals: &[Val], open: &[usize]) -> bool {
        let skips = self.skips.as_ref();
        skips.is_some_and(|skips| skips.leaves(key, text, vals, open))
    }

    #[cfg(not(feature = "select"))]
    #[expect(clippy::unused_self, reason = "without paths nothing is skipped")]
    fn skips(&self, _: &[u8], _: &[u8], _: &[Val], _: &[usize]) -> bool {
        false
    }

    /// Where the first member called `key` stands in the object at `object`.
    fn repeats(&mut self, key: &[u8], text: &[u8], vals: &[Val], object: usize) -> Option<usize> {
        let bytes = |at: usize| {
            let Val { tag, payload } = vals[at];
            &text[payload as usize..][..(tag >> 8) as usize]
        };
        // Every member in front of a key has ended.
        let behind = |member: usize| match kind_of(vals[member + 1].tag) {
            Kind::Array | Kind::Object => member + 1 + vals[member + 1].payload as usize,
            _ => member + 2,
        };
        if vals[object].tag >> 8 <= COMPARED {
            let mut member = object + 1;
            while member < vals.len() {
                if bytes(member) == key {
                    return Some(member);
                }
                member = behind(member);
            }
            return None;
        }
        let names = &mut self.names;
        while names.last().is_some_and(|last| last.object > object) {
            names.pop();
        }
        if names.last().is_none_or(|last| last.object != object) {
            names.push(Names {
                object,
                index: KeyIndex::default(),
                next: object + 1,
            });
        }
        let Names { index, next, .. } = names.last_mut()?;
        let name = |bytes| crate::AzaJsonString::Wtf8(alloc::borrow::Cow::Borrowed(bytes));
        let keys = |at: usize| Some(bytes(at));
        while *next < vals.len() {
            index.claim(&name(bytes(*next)), *next, &keys);
            *next = behind(*next);
        }
        index.get(&name(key), &keys)
    }
}

/// How far a look saw.
#[derive(Default)]
struct Look {
    /// How many values the document held.
    seen: usize,
    /// The open containers, each with how many members or items it had.
    open: Vec<Open>,
    /// How long the string was that the text was still writing.
    text: Option<usize>,
}

/// So many zeros are laid down at a time where text comes in tokens.
const ROOM: usize = 4096;

// Keep the gap between the decoded and source cursors initialized across
// feeds. Rebuilding it after every escape makes a long string quadratic.
#[cold]
fn grow_text(text: &mut Vec<u8>, end: usize) {
    partial_json_repair_kernels::reserve_feed(text, end, PAD);
    text.resize(text.capacity().min(end + ROOM), 0);
}

/// [`grow_text`] with `new` from `from` on. A long one is written once, not over zeros laid down for
/// it, which took a tenth of a stream in chunks of 4 KB.
#[cold]
fn grow_by(text: &mut Vec<u8>, from: usize, new: &[u8]) {
    let end = from + new.len();
    partial_json_repair_kernels::reserve_feed(text, end, PAD);
    text.truncate(from);
    text.extend_from_slice(new);
    let room = if new.len() < ROOM / 4 { ROOM } else { PAD };
    text.resize(text.capacity().min(end + room), 0);
}

/// A value of so many bytes may be too long for its buffers to be kept for the next one.
const LONG: usize = 1 << 19;

/// So many bytes are read by the loop that reads clean input first. To enter and leave it costs as
/// much as a few tokens read one by one.
const MANY: usize = 48;

/// Decide before obtaining a writable document. An unchanged view may be shared.
pub(crate) enum Growth {
    Wait,
    ReadFrom(usize),
    Recover,
}

/// How a value goes on over the text that arrived.
pub(crate) enum Grown {
    /// How many containers are open, and in an open string how many bytes at its end more text may
    /// change.
    Open(usize, Option<usize>),
    /// It ended before this place in the stream's text, and holds nothing of what stands there.
    Whole(usize),
}

impl Growing {
    /// A value that begins with the bracket at `start`, in front of which nothing is open or damaged.
    /// Recovery knows nothing of it, so where it is no JSON it is read from there.
    /// `mends`: damage with one reading is read here too, if the caller accepts it. `looked_at`: someone
    /// may see it before it ends, so the settings that act on members have to be applied to each.
    pub(crate) fn fresh(
        (start, object): (usize, bool),
        (mends, looked_at): (bool, bool),
        options: &AzaJsonParser,
    ) -> (Self, Doc) {
        let asked = Asked::by(options);
        let settles_last = !looked_at && asked.as_ref().is_some_and(|asked| asked.guards);
        let kind = [Kind::Array, Kind::Object][usize::from(object)];
        // Enough for most records, which so take one allocation.
        let (text, mut vals) = super::super::growing_buffers(16);
        vals.push(Val {
            tag: kind as u64,
            payload: NONE as u64,
        });
        let mut open = Vec::with_capacity(8);
        open.push(Doc::ROOT);
        let growing = Self {
            start,
            held: 0,
            balance: None,
            ends_here: true,
            refused: false,
            mends: if mends {
                Mends::of(options)
            } else {
                // The loop over whole tokens passes a line break in a text, so one the end cuts holds
                // it too: or all of the value is read again.
                Mends(Mends::accepted(options).0 & Mends::BREAKS).and_cleans(options)
            },
            mended: false,
            at: 1,
            next: Next::First,
            unfinished: None,
            string: Quoted::behind(0, b'"', false),
            blocks_from: super::super::BlocksFrom::default(),
            begun: 0,
            open,
            key: None,
            max_depth: options.max_depth.get(),
            apart: false,
            looks: None,
            asked: asked.filter(|_| !settles_last),
            settles_last,
        };
        (growing, Doc::of(text, vals))
    }

    /// Goes on where recovery stands between two tokens: at `at`, `open` innermost, with `want` to
    /// come, behind a comma or not. The document holds `held` bytes of the
    /// text. `None`, with nothing changed: it does not stand in plain JSON.
    pub(super) fn from(
        vals: &mut Vec<Val>,
        (at, held): (usize, usize),
        containers: OpenContainers<'_>,
        (want, comma): (Want, bool),
        (max_depth, options): (usize, &AzaJsonParser),
    ) -> Option<Self> {
        let open = match &containers {
            OpenContainers::Borrowed(open, _) => *open,
            OpenContainers::Separate(stack) => *stack.last()?,
        };
        let &Val { tag, .. } = vals.get(open)?;
        let object = kind_of(tag) == Kind::Object;
        let next = match want {
            Want::Comma => Next::Comma,
            Want::Colon => Next::Colon,
            Want::Value if object => Next::Value,
            _ if comma => Next::Item,
            _ if tag >> 8 == 0 => Next::First,
            _ => return None,
        };
        let waiting = match next {
            Next::Colon | Next::Value => vals.pop(),
            _ => None,
        };
        let (open, apart) = match containers {
            OpenContainers::Separate(stack) => (stack, true),
            OpenContainers::Borrowed(mut around, resume) => {
                let mut left = Vec::new();
                while around != NONE {
                    let Val { tag, payload } = vals[around];
                    left.push((around, tag));
                    around = payload as usize;
                }
                left.reverse();
                let stack = left.iter().map(|&(open, _)| open).collect();
                *resume = Some(BeforeGrowth {
                    vals: vals.len(),
                    left,
                    waiting,
                });
                (stack, false)
            }
        };
        // Recovery's parent links now live in the stack. A rollback rebuilds them
        // from BeforeGrowth, even if the caller retained a view of this prefix.
        for &at in &open {
            vals[at].payload = NONE as u64;
        }
        Some(Self {
            start: 0,
            held,
            balance: None,
            ends_here: false,
            refused: false,
            mends: Mends::of(options),
            mended: false,
            at,
            next,
            unfinished: None,
            string: Quoted::behind(at, b'"', false),
            blocks_from: super::super::BlocksFrom::default(),
            begun: 0,
            open,
            key: waiting,
            max_depth,
            apart,
            looks: None,
            asked: Asked::by(options),
            settles_last: false,
        })
    }
}

impl BeforeGrowth {
    /// Takes everything back it read: `vals` are as recovery left them.
    pub(super) fn leave(self, vals: &mut Vec<Val>) {
        vals.truncate(self.vals);
        let mut around = NONE;
        for (open, tag) in self.left {
            let payload = around as u64;
            vals[open] = Val { tag, payload };
            around = open;
        }
        vals.extend(self.waiting);
    }
}

impl Growing {
    /// Up to where its text is read.
    fn unread(&self) -> usize {
        match self.next {
            Next::Text => self.string.read,
            _ => self.at,
        }
    }

    /// Whether it stands in a string that is a value.
    pub(crate) fn in_text(&self) -> bool {
        self.next == Next::Text && !self.string.key
    }

    /// Where the string starts that it stands in, when that is a value and no half of an escape ends it.
    pub(crate) fn in_string(&self) -> Option<usize> {
        (self.in_text() && self.string.read == self.held).then_some(self.string.from)
    }

    /// Whether the last value anybody sees is a string that more text may make longer.
    fn writes(&self) -> bool {
        self.hidden() == NONE && (self.in_text() || self.next == Next::CommaOrText)
    }

    /// Whether a setting changes what is shown.
    #[inline(always)]
    pub(crate) fn asks(&self) -> bool {
        self.asked.is_some()
    }

    /// Whether the text is writing a string that stands in the place of an earlier one
    /// ([`Asked::repeated`]), and so not last.
    pub(crate) fn writes_repeated(&self) -> bool {
        let repeats = |asked: &Asked| asked.repeated != NONE;
        self.asked.as_deref().is_some_and(repeats)
            && (self.in_text() || self.next == Next::CommaOrText)
    }

    /// Whether what comes next is a part of what the caller does not see, or sees elsewhere.
    pub(crate) fn hides(&self) -> bool {
        self.hidden() != NONE
    }

    /// See [`Asked::hidden`].
    fn hidden(&self) -> usize {
        self.asked.as_ref().map_or(NONE, |asked| asked.hidden)
    }

    /// The open containers anybody sees.
    fn seen_open(&self) -> &[usize] {
        match self.hidden() {
            NONE => &self.open,
            hidden => &self.open[..self.open.partition_point(|&open| open < hidden)],
        }
    }

    /// Shows `suffix` behind the string the text is still writing, where the source of what follows
    /// may stand: [`Self::hide_suffix`] puts that back, and has to before anything is read.
    pub(crate) fn show_suffix(&mut self, suffix: &[u8], doc: &mut Doc) {
        if !self.writes() {
            return;
        }
        let Some(asked) = self.asked.as_mut().filter(|asked| asked.under.is_empty()) else {
            return;
        };
        let at = self.string.from + self.string.len;
        let to = at + suffix.len();
        if doc.text.len() < to + PAD {
            doc.text.resize(to + PAD, 0);
        }
        let place = &mut doc.text[at..to];
        asked.under.extend_from_slice(place);
        place.copy_from_slice(suffix);
        if let Some(last) = doc.vals.last_mut() {
            last.tag += (suffix.len() as u64) << 8;
        }
    }

    /// Takes back what [`Self::show_suffix`] did.
    pub(crate) fn hide_suffix(&mut self, doc: &mut Doc) {
        let Some(asked) = self.asked.as_mut().filter(|asked| !asked.under.is_empty()) else {
            return;
        };
        let at = self.string.from + self.string.len;
        doc.text[at..][..asked.under.len()].copy_from_slice(&asked.under);
        asked.under.clear();
        if let Some(last) = doc.vals.last_mut() {
            *last = self.string.value();
        }
    }

    /// Whether a suffix stands in the document.
    pub(crate) fn shows_suffix(&self) -> bool {
        self.asked
            .as_ref()
            .is_some_and(|asked| !asked.under.is_empty())
    }

    /// The source from `from` on, which a suffix may stand in.
    fn source(&self, from: usize, doc: &Doc) -> Vec<u8> {
        let mut source = doc.text[from..self.held].to_vec();
        let at = self.string.from + self.string.len;
        let under = self.asked.iter().flat_map(|asked| &asked.under);
        for (at, &byte) in (at..).zip(under) {
            if let Some(place) = at.checked_sub(from).and_then(|at| source.get_mut(at)) {
                *place = byte;
            }
        }
        source
    }

    /// Whether it stands in a string that takes in plain text as it comes ([`Self::push_text`]).
    #[inline(always)]
    pub(crate) fn takes_text(&self) -> bool {
        // A short one closes at one of the next tokens.
        self.in_text()
            && self.string.len >= 32
            && self.string.read == self.held
            && !self.refused
            && self.balance.is_none()
    }

    /// Goes on by `new` where [`Self::takes_text`] held and the string holds all of it as it stands;
    /// `text`: it is whole characters.
    #[inline(always)]
    pub(crate) fn push_text(&mut self, new: &[u8], text: bool, doc: &mut Doc) -> Took {
        let string = &mut self.string;
        let (at, to) = (string.from + string.len + self.begun, self.held + new.len());
        if doc.text.len() < to + PAD {
            grow_text(&mut doc.text, to);
        }
        let seen = partial_json_repair_kernels::copy_seen(&mut doc.text[at..], new);
        let seen = seen.unwrap_or(Seen::UNKNOWN);
        if !seen.is_text() || !(text || seen.is_ascii() && self.begun == 0) {
            if !text && (self.begun > 0 || seen.is_text()) {
                return self.push_characters(new, seen, doc);
            }
            return self.push_spelled(new, (seen, text), doc);
        }
        (self.held, string.read) = (to, to);
        string.len += new.len();
        if let Some(last) = doc.vals.last_mut() {
            *last = string.value();
        }
        // No line break stands in `new`. One the string ended in may still go with the spaces behind it.
        Took::Source(match new.last() {
            Some(b' ') if string.tail.newline => string.undecided(&doc.text),
            _ => 0,
        })
    }

    /// [`Self::push_text`] of bytes beyond ASCII, which stand behind the string and those that begin a
    /// character by now. One they only begin waits there for its end.
    #[inline(never)]
    fn push_characters(&mut self, new: &[u8], seen: Seen, doc: &mut Doc) -> Took {
        let shown = self.string.from + self.string.len;
        let to = shown + self.begun + new.len();
        let came = &doc.text[shown..to];
        let begun = crate::parse::split_character(came);
        let whole = came.len() - begun;
        if !seen.is_text() || partial_json_repair_kernels::utf8_text(&came[..whole]).is_none() {
            doc.text[to - new.len()..to].fill(0);
            return Took::Nothing;
        }
        self.begun = begun;
        self.held += new.len();
        self.string.read = self.held;
        self.string.len += whole;
        if let Some(last) = doc.vals.last_mut() {
            *last = self.string.value();
        }
        Took::Source(match new.last() {
            Some(b' ') => self.string.undecided(&doc.text),
            _ => 0,
        })
    }

    /// Lets go of the bytes that begin a character, for whoever reads on from the held text: how many.
    pub(crate) fn give_back(&mut self, doc: Option<&mut Doc>) -> usize {
        let begun = core::mem::take(&mut self.begun);
        self.held -= begun;
        self.string.read -= begun;
        // A caller may keep the document. They come again at this place, before anything else.
        if let Some(doc) = doc {
            let shown = self.string.from + self.string.len;
            doc.text[shown..shown + begun].fill(0);
        }
        begun
    }

    /// [`Self::push_text`] of what is not mere text, which stands behind the string by now. Taken back
    /// whole when it does more than make that longer.
    #[inline(never)]
    fn push_spelled(&mut self, new: &[u8], (seen, text): (Seen, bool), doc: &mut Doc) -> Took {
        let (from, to) = (self.held, self.held + new.len());
        let before = self.string;
        // Where a line break stands takes a look at the lines around it.
        let read = !seen.breaks()
            && (text || seen.is_ascii())
            && match self.string.spell_out(&mut doc.text, new) {
                Some(done) => done,
                // Read where its source would stand, as [`Self::go_on`] does.
                None => {
                    self.string = before;
                    doc.text[from..to].copy_from_slice(new);
                    self.string.take(&mut doc.text, to, self.mends) == Some(false)
                }
            };
        let Some(last) = doc.vals.last_mut().filter(|_| read) else {
            self.string = before;
            // Zeros stood there, or source that is read. What was tried spells no more than it reads, and
            // the source of all the text before it may stand between the two.
            let (shown, tried) = (before.from + before.len, to - before.read.min(from));
            doc.text[shown..to.min(shown + tried + PAD)].fill(0);
            doc.text[to - tried..to].fill(0);
            return Took::Nothing;
        };
        self.held = to;
        *last = self.string.value();
        let undecided = match new.last() {
            Some(b' ') => self.string.undecided(&doc.text),
            _ => 0,
        };
        if seen.escapes() {
            Took::Decoded(undecided, self.string.len - before.len)
        } else {
            Took::Source(undecided)
        }
    }

    /// The last `len` bytes that came by [`Self::push_text`], which `behind` more follow.
    pub(crate) fn last_text<'d>(&self, len: usize, behind: usize, doc: &'d Doc) -> &'d [u8] {
        let to = self.string.from + self.string.len + self.begun - behind;
        &doc.text[to - len..to]
    }

    /// Goes on by `new`, which a string holds, as it stands when it is `plain` and else with escapes in
    /// it. How much at its end more text may change; `None`: [`Self::go_on`] has to say. Nothing changed
    /// then, unless that was an escape JSON lacks.
    #[inline(always)]
    pub(crate) fn lengthen(&mut self, new: &[u8], plain: bool, doc: &mut Doc) -> Option<usize> {
        let string = &mut self.string;
        if self.next != Next::Text
            || string.key
            || plain && string.read != self.held
            || self.refused
            || self.balance.is_some()
        {
            return None;
        }
        let to = self.held + new.len();
        // Zeros stay behind it. Behind an escape the text stands before its source, which nothing
        // reads again.
        let last = doc.vals.last_mut()?;
        let at = if plain {
            string.from + string.len
        } else {
            self.held
        };
        if let Some(word) = partial_json_repair_kernels::short(new) {
            doc.text.get(to + PAD - 1)?;
            doc.text
                .get_mut(at..at + word.len())?
                .copy_from_slice(&word);
        } else if plain {
            if doc.text.len() < to + PAD {
                grow_text(&mut doc.text, to);
            }
            doc.text[at..at + new.len()].copy_from_slice(new);
        } else {
            return None;
        }
        self.held = to;
        if plain {
            string.len += new.len();
            string.read = to;
        } else if string.take(&mut doc.text, to, self.mends) != Some(false) {
            self.refused = true;
            return None;
        }
        *last = string.value();
        Some(match new.last() {
            None | Some(b' ') => string.undecided(&doc.text),
            _ => 0,
        })
    }

    fn wait_for(&mut self, kind: Unfinished) {
        self.unfinished = Some(Pending {
            kind,
            copied: self.held,
        });
    }

    pub(super) fn copied(&self) -> usize {
        self.unfinished.map_or(self.held, |pending| pending.copied)
    }

    #[inline]
    pub(crate) fn advance(&mut self, source: &[u8]) -> Growth {
        if self.refused {
            return Growth::Recover;
        }
        // Even a still-open token can invalidate an earlier repair.
        if self
            .balance
            .as_mut()
            .is_some_and(|balance| !balance.stands(source))
        {
            self.refused = true;
            return Growth::Recover;
        }
        let previous = core::mem::replace(&mut self.held, source.len());
        if let Some(pending) = self.unfinished {
            if pending.kind.continues(source, self.at, previous) {
                return Growth::Wait;
            }
            self.unfinished = None;
            return Growth::ReadFrom(pending.copied);
        }
        Growth::ReadFrom(previous)
    }

    /// Grows `doc` by what `source`, the root as it arrived, holds beyond it. `None`: it has to be read
    /// ([`super::Recovery::take_back`]).
    #[inline]
    pub(crate) fn go_on(
        &mut self,
        from: usize,
        source: &[u8],
        options: &AzaJsonParser,
        doc: &mut Doc,
    ) -> Option<Grown> {
        let Doc { text, vals, .. } = doc;
        let to = self.held;
        let new = &source[from..];
        #[cfg(test)]
        COPIED_BYTES.set(COPIED_BYTES.get() + new.len());
        if text.len() < to + PAD {
            if to >= LONG && to + PAD > text.capacity() {
                text.truncate(from);
                super::super::reserve_as_last(text, vals, to);
            }
            grow_by(text, from, new);
        } else if let Some(word) = partial_json_repair_kernels::short(new) {
            // A short word carries its own trailing zeros.
            text[from..from + word.len()].copy_from_slice(&word);
        } else {
            text[from..to].copy_from_slice(new);
        }
        // Read the complete spelling once. Recovery may reinterpret even its first byte.
        #[cfg(test)]
        TOKEN_BYTES.set(TOKEN_BYTES.get() + to - self.unread());
        self.refused = to - self.unread() >= MANY && !self.read_many(text, vals, (source, options));
        self.refused = self.refused || !self.open.is_empty() && !self.read(text, vals, options);
        if self.open.is_empty() {
            text.truncate(self.at);
            text.resize(self.at + PAD, 0);
            return Some(Grown::Whole(self.start + self.at));
        }
        (!self.refused).then(|| self.ends(text))
    }

    /// Reads `text` on to its end, where zeros stand; strings are decoded over their source. `false`:
    /// it met what is no JSON, a key that is for recovery, or the end of a root recovery has to judge.
    ///
    /// One loop over the bytes that begin a token, with what is asked for each of them at hand: a
    /// token of a model's reply is a few bytes, so what a call or a store costs counts for each.
    #[inline]
    fn read(&mut self, text: &mut [u8], vals: &mut Vec<Val>, options: &AzaJsonParser) -> bool {
        let (end, mends) = (self.held, self.mends);
        let (mut at, mut next) = (self.at, self.next);
        let Some(&(mut inner)) = self.open.last() else {
            return false;
        };
        let mut object = kind_of(vals[inner].tag) == Kind::Object;
        // A finished number or word, and what a value begins with.
        let ends = |byte: u8| matches!(byte, b',' | b'}' | b']' | b' ' | b'\t' | b'\n' | b'\r');
        loop {
            if next == Next::Text {
                let Some(closed) = self.string.take(text, end, mends) else {
                    return false;
                };
                let string = self.string;
                let value = string.value();
                if !string.key
                    && let Some(last) = vals.last_mut()
                {
                    *last = value;
                }
                if !closed {
                    break;
                }
                self.mended |= string.quote == b'\'';
                (at, next) = (string.read, Next::CommaOrText);
                if string.key {
                    (self.key, next) = (Some(value), Next::Colon);
                }
            }
            let byte = text[at];
            let begins = matches!(next, Next::First | Next::Item);
            let (value, to) = match byte {
                b' ' | b'\t' | b'\n' | b'\r' => {
                    at += 1;
                    continue;
                }
                b',' if matches!(next, Next::Comma | Next::CommaOrText) => {
                    (at, next) = (at + 1, Next::Item);
                    continue;
                }
                b':' if next == Next::Colon => {
                    (at, next) = (at + 1, Next::Value);
                    continue;
                }
                b'"' | b'\'' if byte == b'"' || mends.allows(Mends::QUOTES) => {
                    let key = object && begins;
                    if !(key || begins || next == Next::Value) {
                        return false;
                    }
                    let mut string = Quoted::behind(at, byte, key);
                    if !mends.allows(Mends::CLEANS) {
                        // Keep the scanned prefix even if this feed ends mid-string.
                        string.len = short_run(text, string.from);
                        string.read += string.len;
                    }
                    if text[string.read] == byte {
                        self.mended |= byte == b'\'';
                        if key {
                            self.key = Some(string.value());
                            (at, next) = (string.read + 1, Next::Colon);
                            continue;
                        }
                        // Until a delimiter rules out more text, the quote can be provisional.
                        if matches!(text[string.read + 1], b',' | b'}' | b']') {
                            next = Next::Comma;
                            (string.value(), string.read + 1)
                        } else {
                            string.read += 1;
                            self.string = string;
                            next = Next::CommaOrText;
                            (string.value(), string.read)
                        }
                    } else {
                        self.string = string;
                        next = Next::Text;
                        if key {
                            continue;
                        }
                        (self.string.value(), at + 1)
                    }
                }
                b'}' | b']' => {
                    let comma = next == Next::Item;
                    if matches!(next, Next::Colon | Next::Value)
                        || comma && !mends.allows(Mends::COMMAS)
                        || object != (byte == b'}')
                    {
                        return false;
                    }
                    self.mended |= comma;
                    if let Some(asked) = &mut self.asked {
                        asked.drop_hidden(vals, &self.open);
                    }
                    // Recovery judges a root that held damage or shows no sign of being data.
                    if self.open.len() == 1 && !(self.ends_here && !self.mended && shows_data(vals))
                    {
                        return false;
                    }
                    self.open.pop();
                    vals[inner].payload = (vals.len() - inner) as u64;
                    at += 1;
                    let Some(&around) = self.open.last() else {
                        self.at = at;
                        return true;
                    };
                    (inner, next) = (around, Next::Comma);
                    object = kind_of(vals[inner].tag) == Kind::Object;
                    continue;
                }
                0 if at == end => break,
                // Behind a quote a comment may be more of the text.
                b'/' if mends.allows(Mends::COMMENTS) && next != Next::CommaOrText => {
                    let kind = text[at + 1];
                    if !matches!(kind, b'/' | b'*') {
                        return false;
                    }
                    let CommentEnd::Closed(to) = comment_end(&text[..end], kind, at + 2) else {
                        self.wait_for(Unfinished::Comment);
                        break;
                    };
                    (at, self.mended) = (to, true);
                    continue;
                }
                b'a'..=b'z' | b'A'..=b'Z' | b'_'
                    if object && begins && mends.allows(Mends::KEYS) =>
                {
                    let len = text[at..]
                        .iter()
                        .take_while(|&&b| Unfinished::key_byte(b))
                        .count();
                    let to = at + len;
                    if to == end {
                        self.wait_for(Unfinished::BareKey);
                        break;
                    }
                    if text[to] != b':' {
                        return false;
                    }
                    self.key = Some(Val {
                        tag: (len as u64) << 8 | Kind::Str as u64,
                        payload: at as u64,
                    });
                    (at, next, self.mended) = (to, Next::Colon, true);
                    continue;
                }
                _ if !(next == Next::Value || begins && !object) => return false,
                b'{' | b'[' if self.open.len() < self.max_depth => {
                    let kind = [Kind::Array, Kind::Object][usize::from(byte == b'{')];
                    next = Next::First;
                    (
                        Val {
                            tag: kind as u64,
                            payload: NONE as u64,
                        },
                        at + 1,
                    )
                }
                b'0'..=b'9' | b'-' => {
                    let to = match number_end(text, at) {
                        Some(to) if ends(text[to]) => to,
                        // `1.` and `1e` may go on.
                        cut if cut == Some(end)
                            || text[at..end].iter().copied().all(Unfinished::number_byte) =>
                        {
                            self.wait_for(Unfinished::Number);
                            break;
                        }
                        _ => return false,
                    };
                    next = Next::Comma;
                    let tag = ((to - at) as u64) << 8 | Kind::Number as u64;
                    (
                        Val {
                            tag,
                            payload: at as u64,
                        },
                        to,
                    )
                }
                b't' | b'f' | b'n'
                    if let Some((kind, to)) = word_at(text, at)
                        && matches!(text[to], b',' | b'}' | b']' | b'\n') =>
                {
                    next = Next::Comma;
                    (
                        Val {
                            tag: kind as u64,
                            payload: 0,
                        },
                        to,
                    )
                }
                _ => {
                    let Some((word, kind)) =
                        word_of(byte).filter(|_| mends.allows(Mends::WORDS) || byte >= b'a')
                    else {
                        return false;
                    };
                    let same = text[at..].iter().zip(word).take_while(|(a, b)| a == b);
                    let to = at + same.count();
                    // Behind a space more words may follow and make it text, never behind a number.
                    if text[to..end].iter().copied().all(Unfinished::word_space) {
                        self.wait_for(Unfinished::WordGap);
                        break;
                    }
                    if to - at < word.len() || !ends(text[to]) {
                        return false;
                    }
                    self.mended |= byte < b'a';
                    next = Next::Comma;
                    (
                        Val {
                            tag: kind as u64,
                            payload: 0,
                        },
                        to,
                    )
                }
            };
            vals[inner].tag += 1 << 8;
            if let Some(key) = self.key.take() {
                // Asked here, as recovery may have left a key whose value had yet to arrive.
                if let Some(asked) = &mut self.asked {
                    if !asked.judge(options, (key, value), text, vals, &self.open) {
                        return false;
                    }
                    self.mended |= asked.refuses;
                }
                vals.push(key);
            }
            if next == Next::First {
                (inner, object) = (vals.len(), byte == b'{');
                self.open.push(inner);
            }
            vals.push(value);
            at = to;
        }
        (self.at, self.next) = (at, next);
        // One test for all a setting changes here: this runs once per token, so each more would cost
        // the callers who set nothing.
        if let Some(asked) = &mut self.asked {
            asked.fill_in(vals);
        }
        true
    }

    /// The reader of clean input over the text at `base`, which ends `end` bytes behind it.
    pub(super) fn reader(
        (base, end): (*mut u8, usize),
        vals: &mut Vec<Val>,
        depth_left: usize,
        blocks_from: super::super::BlocksFrom,
    ) -> Reader<'_, false, false> {
        Reader {
            base,
            end: base.wrapping_add(end),
            vals,
            depth_left,
            high: false,
            lone: false,
            last_length: super::super::LastLength::default(),
            blocks_from,
            trailing: false,
            stop: Stop::NEVER,
            comments: None,
            changes: super::Noting::Nothing,
        }
    }

    /// How many brackets have to close before the root ends.
    pub(crate) fn depth(&self) -> usize {
        self.open.len()
    }

    /// Has the loop that reads clean input read on over all whole tokens, several times faster than
    /// [`Self::read`], which goes on with the token the end cuts and with what is no plain JSON.
    /// `source`: the text as it arrived. `false`: as there.
    #[inline(never)]
    fn read_many(
        &mut self,
        text: &mut [u8],
        vals: &mut Vec<Val>,
        (source, options): (&[u8], &AzaJsonParser),
    ) -> bool {
        let Some((&inner, mut parents)) = self.open.split_last() else {
            return false;
        };
        // That loop cleans nothing.
        if self.mends.allows(Mends::CLEANS) && options.may_change_text(&source[self.unread()..]) {
            return true;
        }
        let end = self.held;
        assert!(text.len() >= end + PAD, "zeros stand behind the text");
        let base = text.as_mut_ptr();
        if self.next == Next::Text && self.string.quote != b'"' {
            let Some(closed) = self.string.take(text, end, self.mends) else {
                return false;
            };
            let value = self.string.value();
            if !self.string.key
                && let Some(last) = vals.last_mut()
            {
                *last = value;
            }
            if !closed {
                return true;
            }
            (self.at, self.next, self.mended) = (self.string.read, Next::CommaOrText, true);
            if self.string.key {
                (self.key, self.next) = (Some(value), Next::Colon);
            }
        } else if self.next == Next::Text {
            let Quoted {
                from, len, read, ..
            } = self.string;
            let mut reader = Self::reader((base, end), vals, 0, self.blocks_from);
            let at = |at: usize| base.wrapping_add(at);
            let closed = reader.text_on(at(from), at(from + len), at(read));
            self.blocks_from = reader.blocks_from;
            let (stop, lone) = (reader.stop, reader.lone);
            let Some((value, closed)) = closed else {
                if lone {
                    // The other half of a pair may follow.
                    text[read..stop.touched].copy_from_slice(&source[read..stop.touched]);
                    return true;
                }
                self.string.read = stop.touched;
                self.string.len = stop.written - from;
                if self.string.len != stop.touched - read + len {
                    self.string.tail = LineTail::after(self.string.len);
                }
                if !self.string.key
                    && let Some(last) = vals.last_mut()
                {
                    *last = self.string.value();
                }
                return true;
            };
            let read = reader.offset(closed) as usize;
            let len = (value.tag >> 8) as usize;
            (self.string.read, self.string.len) = (read, len);
            self.string.tail = LineTail::after(len);
            (self.at, self.next) = (read, Next::CommaOrText);
            if self.string.key {
                (self.key, self.next) = (Some(value), Next::Colon);
            } else if let Some(last) = vals.last_mut() {
                *last = value;
            }
        }
        // A key that waits for its value was not asked about.
        let unasked = self.key.map_or(self.at, |key| key.payload as usize);
        if let Some(asked) = &self.asked
            && !asked.leaves(options, &source[unasked..end])
        {
            return true;
        }
        let layout = |text: &[u8], at: usize| {
            let none = |b: &u8| !matches!(b, b' ' | b'\t' | b'\n' | b'\r');
            at + text[at..end].iter().position(none).unwrap_or(end - at)
        };
        let mut at = layout(text, self.at);
        if self.next == Next::Colon && text[at] == b':' {
            self.next = Next::Value;
            at = layout(text, at + 1);
            self.at = at;
        }
        let want = match self.next {
            Next::Text | Next::Colon => return true,
            Next::Comma | Next::CommaOrText => Want::Comma,
            Next::Value => Want::Value,
            _ if kind_of(vals[inner].tag) == Kind::Object => Want::Key,
            _ => Want::Value,
        };
        vals.extend(self.key.take());
        let from = Stop {
            at,
            open: inner,
            len: vals[inner].tag >> 8,
            want,
            ..Stop::NEVER
        };
        let depth_left = self.max_depth.saturating_sub(self.open.len());
        let base = text.as_mut_ptr();
        let before = vals.len();
        // It repairs what recovery's clean loop does, and as there only once what ends it has arrived.
        let loose = match self.asked.is_some() || self.mends.allows(Mends::CLEANS) {
            true => Mends::default(),
            false => self.mends,
        };
        let from = Stop {
            loose: loose.in_place(),
            ..from
        };
        let (mut passed, mut repaired) = (PassedComments::default(), 0);
        let mut reader = Self::reader((base, end), vals, depth_left, self.blocks_from);
        reader.trailing = loose.allows(Mends::COMMAS);
        reader.comments = Some(&mut passed);
        reader.changes = super::Noting::LastEnd(&mut repaired);
        // SAFETY: `at` is no further than `end`, behind which `PAD` zeros stand.
        let closed = reader.containers_in::<true, true, false>(
            unsafe { base.add(at) },
            &from,
            &mut parents,
            None,
        );
        let ended = closed.map(|closed| reader.offset(closed) as usize);
        self.blocks_from = reader.blocks_from;
        let (stop, lone) = (reader.stop, reader.lone);
        self.mended |= repaired != 0;
        if let Some(ended) = ended {
            // Recovery judges a root that held damage or shows no sign of being data.
            if !self.ends_here || self.mended || !shows_data(vals) {
                return false;
            }
            self.at = ended;
            self.open.clear();
            return true;
        }
        // The other half of a pair may follow, so that string is read again from its quote.
        if lone && stop.touched > stop.at {
            let cut = stop.at..stop.touched;
            text[cut.clone()].copy_from_slice(&source[cut]);
        }
        // Only children opened by this call carry temporary parent links.
        let first = parents.len() + 1;
        self.open.truncate(first);
        let mut around = stop.open;
        while around != self.open[first - 1] {
            self.open.push(around);
            around = core::mem::replace(&mut vals[around].payload, NONE as u64) as usize;
        }
        self.open[first..].reverse();
        let mut len = stop.len;
        let object = kind_of(vals[stop.open].tag) == Kind::Object;
        self.next = match stop.want {
            Want::Colon => Next::Colon,
            // It read nothing, but may have passed a comment.
            Want::Comma if vals.len() == before && stop.open == inner => self.next,
            Want::Comma => match &text[..passed.token_end(text, stop.at)] {
                [.., b'}' | b']'] => Next::Comma,
                [read @ .., b'"'] => {
                    let Val { tag, payload } = vals[vals.len() - 1];
                    let len = (tag >> 8) as usize;
                    self.string = Quoted {
                        len,
                        tail: LineTail::after(len),
                        read: read.len() + 1,
                        ..Quoted::behind(payload as usize - 1, b'"', false)
                    };
                    Next::CommaOrText
                }
                // More of a number or word may arrive.
                read => {
                    let last = vals.pop();
                    len -= 1;
                    at = match last {
                        Some(Val { tag, payload }) if kind_of(tag) == Kind::Number => {
                            payload as usize
                        }
                        Some(Val { tag, .. }) if kind_of(tag) == Kind::False => read.len() - 5,
                        _ => read.len() - 4,
                    };
                    match object {
                        true => Next::Value,
                        false if len == 0 => Next::First,
                        false => Next::Item,
                    }
                }
            },
            Want::Value if object => Next::Value,
            _ if len == 0 => Next::First,
            _ => Next::Item,
        };
        self.at = match (stop.want, self.next) {
            (Want::Comma, Next::Value | Next::First | Next::Item) => at,
            // Behind a quote a comment may be more of the text.
            (Want::Comma, Next::CommaOrText) => self.string.read,
            _ => stop.at,
        };
        if matches!(self.next, Next::Colon | Next::Value) {
            self.key = vals.pop();
        }
        // Behind a repair the loop also stops in front of a string it never read.
        let unread = |text: &[u8]| {
            let ends = |b: &u8| matches!(b, b'"' | b'\\' | ..b' ');
            repaired != 0 && stop.touched <= stop.at && text[stop.at + 1..end].iter().any(ends)
        };
        // It goes on in a string the end cuts.
        if stop.want != Want::Comma
            && stop.want != Want::Colon
            && text[stop.at] == b'"'
            && !lone
            && !unread(text)
        {
            let key = object && self.next != Next::Value;
            self.string = Quoted::behind(stop.at, b'"', key);
            let string = &mut self.string;
            if stop.touched > stop.at {
                (string.read, string.len) = (stop.touched, stop.written - string.from);
                string.tail = LineTail::after(string.len);
            } else {
                (string.read, string.len) = (end, end - string.from);
            }
            if !key {
                vals.extend(self.key.take());
                vals.push(string.value());
                len += 1;
            }
            self.next = Next::Text;
        }
        let tag = &mut vals[stop.open].tag;
        *tag = len << 8 | *tag & 0xFF;
        true
    }

    fn ends(&mut self, text: &[u8]) -> Grown {
        if self.asked.is_some() && self.hidden() != NONE {
            let writes = self.writes_repeated();
            let pending = writes.then(|| match self.next {
                Next::Text => self.string.undecided(text),
                _ => self.string.len,
            });
            return Grown::Open(self.seen_open().len(), pending);
        }
        let pending = match self.next {
            Next::Text if !self.string.key => Some(self.string.undecided(text)),
            Next::CommaOrText => Some(self.string.len),
            _ => None,
        };
        Grown::Open(self.open.len(), pending)
    }

    /// Forgets the last look where a setting has changed what it saw.
    #[inline(never)]
    fn take_back_looks(&mut self) {
        let repeats = self.writes_repeated();
        let Some(asked) = &mut self.asked else {
            return;
        };
        // A string that ended in the place of an earlier one reads as before, yet it is done now.
        let ended = core::mem::replace(&mut asked.repeating, repeats) && !repeats;
        if core::mem::take(&mut asked.changed) || ended {
            self.looks = None;
        }
    }

    /// What `doc`, which grew here, holds since this was last asked. As long as it grows here nothing
    /// told is taken back, so the values behind those a look saw are what is new.
    pub(crate) fn news<'v>(&'v mut self, doc: &'v Doc) -> News<'v> {
        let held = doc.vals.len().min(self.hidden());
        if self.asked.is_some() {
            self.take_back_looks();
        }
        // Without the suffix a view shows behind it.
        let text = self.writes().then_some(self.string.len);
        let first = self.looks.is_none();
        let open = self.seen_open().len();
        let open = &self.open[..open];
        let [last, before] = &mut **self.looks.get_or_insert_default();
        let mut news = News {
            first,
            open,
            seen: last.seen,
            held,
            text: last.text,
            writes: text,
            ..News::default()
        };
        // Nearly every token only makes a string longer, and all else stands as it was seen.
        if last.seen == held && last.open.len() == open.len() {
            last.text = text;
            news.around = &last.open;
            return news;
        }
        core::mem::swap(last, before);
        last.open.clear();
        let count = |&open: &usize| (open, doc.len(open));
        last.open.extend(open.iter().map(count));
        (last.seen, last.text) = (held, text);
        news.around = &before.open;
        news
    }

    /// Where the text ends in `doc`, which grew here. Few callers ask, so nothing is kept for it.
    pub(crate) fn cut(&self, doc: &Doc, held: &[u8]) -> AzaJsonCut {
        use AzaJsonCutKind::{Between, Missing, String as Text};
        let string = |bytes: &[u8]| crate::AzaJsonString::from_wtf8(bytes.to_vec().into());
        let step = |open: usize, value: usize| match doc.kind(open) {
            Kind::Object => Step::Key(string(doc.bytes(value - 1))),
            _ => Step::Index((doc.vals[open].tag >> 8) as usize - 1),
        };
        let around = self.open.windows(2);
        let mut path: Vec<_> = around.map(|open| step(open[0], open[1])).collect();
        let innermost = self.open[self.open.len() - 1];
        // A pending spelling belongs to the stream. Neither comments nor the
        // spaces after a word contribute to a cut, however long they get.
        let mut rest = match self.unfinished.map(|pending| pending.kind) {
            None | Some(Unfinished::Comment) => String::new(),
            Some(token) => {
                let bytes = &held[self.start + self.at..self.start + self.held];
                let len = match token {
                    Unfinished::WordGap => bytes
                        .iter()
                        .position(|&b| Unfinished::word_space(b))
                        .unwrap_or(bytes.len()),
                    _ => bytes.len(),
                };
                String::from_utf8_lossy(&bytes[..len]).into_owned()
            }
        };
        let kind = match self.next {
            Next::First | Next::Item if !rest.is_empty() && doc.kind(innermost) == Kind::Array => {
                path.push(Step::Index((doc.vals[innermost].tag >> 8) as usize));
                Missing
            }
            Next::First | Next::Item | Next::Comma => Between,
            Next::Colon | Next::Value => {
                let key = self.key.map(|Val { tag, payload }| {
                    string(&doc.text[payload as usize..][..(tag >> 8) as usize])
                });
                path.extend(key.map(Step::Key));
                Missing
            }
            Next::CommaOrText => {
                path.push(step(innermost, doc.vals.len() - 1));
                Text
            }
            Next::Text => {
                let quoted = &self.string;
                let kind = if quoted.key {
                    rest.push(char::from(quoted.quote));
                    let name = &doc.text[quoted.from..][..quoted.len];
                    rest.push_str(&String::from_utf8_lossy(name));
                    Between
                } else {
                    path.push(step(innermost, doc.vals.len() - 1));
                    Text
                };
                rest.push_str(unfinished_escape(&self.source(quoted.read, doc)));
                kind
            }
        };
        AzaJsonCut {
            path,
            kind,
            text: (!rest.is_empty()).then_some(rest),
        }
    }
}

/// The word of JSON at `at`, with a zero or more behind it, and where it ends.
#[inline]
fn word_at(text: &[u8], at: usize) -> Option<(Kind, usize)> {
    match text[at..].first_chunk()? {
        b"true" => Some((Kind::True, at + 4)),
        b"null" => Some((Kind::Null, at + 4)),
        b"fals" if text[at + 4] == b'e' => Some((Kind::False, at + 5)),
        _ => None,
    }
}

/// The word that begins with `byte`, as JSON or Python spells it.
fn word_of(byte: u8) -> Option<(&'static [u8], Kind)> {
    Some(match byte {
        b't' => (b"true", Kind::True),
        b'f' => (b"false", Kind::False),
        b'n' => (b"null", Kind::Null),
        b'T' => (b"True", Kind::True),
        b'F' => (b"False", Kind::False),
        b'N' => (b"None", Kind::Null),
        _ => return None,
    })
}

/// Which damage with one reading the caller has repaired: a bit for each, as the loop over tokens has
/// one register to spare for all of them.
#[derive(Clone, Copy, Default)]
struct Mends(u8);

impl Mends {
    /// A string in single quotes.
    const QUOTES: u8 = 1;
    /// A comma before a closer.
    const COMMAS: u8 = 1 << 1;
    const COMMENTS: u8 = 1 << 2;
    /// A bare word as a key.
    const KEYS: u8 = 1 << 3;
    /// Python's words.
    const WORDS: u8 = 1 << 4;
    /// A line break in a text.
    const BREAKS: u8 = 1 << 5;
    const ALL: Self = Self((1 << 6) - 1);
    /// No damage: `safe_text` takes hidden characters out.
    const CLEANS: u8 = 1 << 6;

    /// What of it the loop that reads clean input repairs in passing ([`Stop::loose`]).
    fn in_place(self) -> u8 {
        [
            (Self::QUOTES, Stop::SINGLE_QUOTE),
            (Self::KEYS, Stop::UNQUOTED_KEY),
            (Self::WORDS, Stop::LITERAL_CASE | Stop::NULL_ALIAS),
            (Self::COMMENTS, Stop::COMMENT),
        ]
        .into_iter()
        .filter(|&(mend, _)| self.allows(mend))
        .fold(0, |loose, (_, bit)| loose | bit)
    }

    fn of(options: &AzaJsonParser) -> Self {
        Self::accepted(options).and_cleans(options)
    }

    #[inline]
    fn and_cleans(self, options: &AzaJsonParser) -> Self {
        match options.filters_text() {
            true => Self(self.0 | Self::CLEANS),
            false => self,
        }
    }

    fn accepted(options: &AzaJsonParser) -> Self {
        use crate::AzaJsonSwitchableRepair as Repair;
        if options.max_errors != core::num::NonZeroUsize::MAX {
            // Recovery counts them.
            return Self::default();
        }
        // Asked for every value of a stream, and nearly every caller leaves these as they are.
        if options.repair_broken && options.recover == crate::options::DEFAULTS.recover {
            return Self::ALL;
        }
        let own: [(u8, &[Repair]); 5] = [
            (Self::QUOTES, &[Repair::SingleQuote]),
            (Self::COMMAS, &[Repair::TrailingComma]),
            (Self::COMMENTS, &[Repair::CommentRemoved]),
            (Self::KEYS, &[Repair::UnquotedKey]),
            (
                Self::WORDS,
                &[
                    Repair::NonJsonLiteral,
                    Repair::LiteralCase,
                    Repair::NullAlias,
                ],
            ),
        ];
        let (mut mends, mut others) = (0, options.recover);
        for (bit, repairs) in own {
            if repairs.iter().all(|&one| options.recover.allows(one)) {
                mends |= bit;
            }
            others = repairs.iter().fold(others, |others, &one| others.with(one));
        }
        // How a text with a line break in it ends rests on every other repair.
        if options.repair_broken && others == crate::options::DEFAULTS.recover {
            mends |= Self::BREAKS;
        }
        Self(mends)
    }

    #[inline(always)]
    const fn allows(self, damage: u8) -> bool {
        self.0 & damage != 0
    }
}

/// Whether a finished root shows that it is data: a member, a string or more than one value in it.
/// Follows the only children, so `[[[1]]]` in prose stays prose.
fn shows_data(vals: &[Val]) -> bool {
    let only = |val: &&Val| kind_of(val.tag) == Kind::Array && val.tag >> 8 == 1;
    let at = vals.iter().take_while(only).count();
    vals.get(at).is_some_and(|val| match kind_of(val.tag) {
        Kind::Object => val.tag >> 8 > 0,
        Kind::Array => val.tag >> 8 > 1,
        Kind::Str => true,
        _ => false,
    })
}

/// How many of the eight bytes at `at` stand before the first a string does not hold as it stands.
/// Most strings that arrive in tokens end within them, before a longer look has begun.
#[inline]
fn short_run(text: &[u8], at: usize) -> usize {
    const ONES: u64 = u64::MAX / 0xFF;
    let Some(word) = text[at..].first_chunk() else {
        return 0;
    };
    let word = u64::from_le_bytes(*word);
    // The lowest byte below the bound is found for sure.
    let below = |value: u64, bound: u64| value.wrapping_sub(ONES * bound) & !value;
    let is = |byte: u8| below(word ^ (ONES * u64::from(byte)), 1);
    let stops = below(word, 0x20) | is(b'"') | is(b'\'') | is(b'\\');
    (stops & (ONES * 0x80)).trailing_zeros() as usize / 8
}

impl Doc {
    /// See [`shows_data`].
    pub(crate) fn shows_data(&self) -> bool {
        shows_data(&self.vals)
    }
}

#[cfg(test)]
std::thread_local!(static COPIED_BYTES: core::cell::Cell<usize> = const { core::cell::Cell::new(0) });

#[cfg(test)]
std::thread_local!(static TOKEN_BYTES: core::cell::Cell<usize> = const { core::cell::Cell::new(0) });

#[test]
fn open_ancestors_keep_their_metadata_until_their_closer() {
    let mut stream = crate::AzaJsonStreamParser::default().viewed();
    let depth = 96;
    let start = alloc::format!("{}0,", "[".repeat(depth));
    assert_eq!(stream.feed(start.as_str()).count(), 0);
    let mut first = None;
    let mut children = 1;
    for count in [1, 32, 1, 128, 24] {
        let more = "1,".repeat(count);
        assert_eq!(stream.feed(more.as_str()).count(), 0);
        children += count;
        let view = stream.view().unwrap().unwrap();
        let doc = view.document().yy_doc().unwrap();
        for at in 0..depth {
            assert_eq!(doc.next(at), depth + children);
        }
        let root = doc.vals[0].payload;
        assert_eq!(
            *first.get_or_insert(root),
            root,
            "changed an untouched ancestor"
        );
    }
    let tail = alloc::format!("2]{},[3,", ",4".repeat(40));
    assert_eq!(stream.feed(tail.as_str()).count(), 0);
    let view = stream.view().unwrap().unwrap();
    let doc = view.document().yy_doc().unwrap();
    let closed = depth + children + 1;
    assert_eq!(doc.next(depth - 1), closed);
    assert_eq!(doc.next(closed + 40), closed + 42);
    assert_eq!(doc.next(0), closed + 42);
}

#[test]
fn unfinished_tokens_share_the_document_but_report_the_latest_cut() {
    let mut stream = crate::AzaJsonStreamParser::default().viewed();
    assert_eq!(stream.feed("[1,2,3,4,0.12").count(), 0);
    let kept = stream.view().unwrap().unwrap().detach();
    let mut number = String::from("0.12");
    for _ in 0..128 {
        number.push('3');
        assert_eq!(stream.feed("3").count(), 0);
        let view = stream.view().unwrap().unwrap();
        let cut = view.completion().cut.as_ref().unwrap();
        assert_eq!(cut.text.as_deref(), Some(number.as_str()));
        assert!(
            core::ptr::eq(
                view.document().yy_doc().unwrap(),
                kept.value.yy_doc().unwrap()
            ),
            "a later cut must not copy a document whose values did not change"
        );
    }
    let ended = stream.end().next().unwrap().unwrap();
    assert_eq!(crate::canonical_of(&kept.value), "[1,2,3,4]");
    let cut = kept.completion.cut.as_ref().unwrap();
    assert_eq!(cut.text.as_deref(), Some("0.12"));
    assert!(crate::canonical_of(&ended.value).starts_with("[1,2,3,4,0.123"));
}

#[test]
fn unfinished_tokens_only_return_to_the_reader_at_a_boundary() {
    for (head, byte, end) in [
        ("[1,2,3,4,0.", "1", ",5]"),
        ("[1,2,3,4,/*", "a", "*/5]"),
        ("[1,2,3,4,//", "a", "\n5]"),
        (r#"{"a":2,"#, "d", ":5}"),
        ("[1,2,3,4,true", " ", ",5]"),
    ] {
        let mut stream = crate::AzaJsonStreamParser::default().viewed();
        let input = alloc::format!("{head}{}", byte.repeat(8192));
        let (first, rest) = input.as_bytes().split_at(32);
        assert_eq!(stream.feed(first).count(), 0);
        assert!(stream.view().unwrap().is_some());
        TOKEN_BYTES.set(0);
        COPIED_BYTES.set(0);
        for part in rest.chunks(32) {
            assert_eq!(stream.feed(part).count(), 0);
            assert!(stream.view().unwrap().is_some());
        }
        // A closed root can bypass the open reader. Force it to publish the next value.
        let (next, closer) = end.split_at(end.len() - 1);
        assert_eq!(stream.feed(next.as_bytes()).count(), 0);
        assert!(stream.view().unwrap().is_some());
        let copied = COPIED_BYTES.get();
        assert_eq!(
            copied,
            rest.len() + next.len(),
            "{head} copied {copied} bytes"
        );
        let bytes = TOKEN_BYTES.get();
        assert!(
            (1..=2 * input.len()).contains(&bytes),
            "{head} offered {bytes} bytes"
        );
        assert_eq!(stream.feed(closer.as_bytes()).count(), 1);
    }
}

#[cfg(test)]
std::thread_local!(static INDENT_BYTES: core::cell::Cell<usize> = const { core::cell::Cell::new(0) });

/// Whichever reader shows it, and wherever the text is cut.
#[test]
fn a_view_never_shows_half_a_character() {
    let source = r#"{"a":"x\ud83d\ude00y \ud83c\udf89","b":1}"#;
    let whole = "x\u{1f600}y \u{1f389}";
    for step in 1..source.len() {
        let mut stream = crate::AzaJsonStreamParser::default().viewed();
        for part in source.as_bytes().chunks(step) {
            stream.feed(part).for_each(drop);
            let Ok(Some(view)) = stream.view() else {
                continue;
            };
            let shown = crate::to_string(&view.document().root()).unwrap();
            let shown = serde_json::from_str::<serde_json::Value>(&shown).unwrap();
            if let Some(text) = shown["a"].as_str() {
                assert!(whole.starts_with(text), "{step}: {text:?}");
            }
        }
    }
}

#[test]
fn indentation_inside_a_string_is_linear() {
    let mut stream = crate::AzaJsonStreamParser::new(crate::AzaJsonParser::default()).viewed();
    assert_eq!(
        stream
            .feed("{\"a\":\"abcdefghijklmnopqrstuvwxyz0123456789,\n")
            .count(),
        0
    );
    assert!(stream.view().unwrap().is_some());
    INDENT_BYTES.set(0);
    for _ in 0..1024 {
        assert_eq!(stream.feed(" ").count(), 0);
        assert!(stream.view().unwrap().is_some());
    }
    let visits = INDENT_BYTES.get();
    assert_eq!(visits, 1024, "only new indentation needs inspection");
}

/// The code unit that `spelled` writes as a backslash, a `u` and four digits. `Some(None)`: it goes on
/// behind what is there; `None`: it is no such escape.
fn code_unit(spelled: &[u8]) -> Option<Option<u32>> {
    let begins = spelled.iter().zip(b"\\u").all(|(byte, of)| byte == of);
    let code = spelled.iter().skip(2).try_fold(0, |code, &digit| {
        Some(code << 4 | char::from(digit).to_digit(16)?)
    });
    code.filter(|_| begins)
        .map(|code| (spelled.len() == 6).then_some(code))
}

impl Quoted {
    fn behind(at: usize, quote: u8, key: bool) -> Self {
        Self {
            quote,
            key,
            from: at + 1,
            len: 0,
            tail: LineTail::after(0),
            read: at + 1,
        }
    }

    /// How much text at its end goes when the next line shows that its quote is lost: a line break and
    /// a comma before it.
    fn undecided(&mut self, text: &[u8]) -> usize {
        let tail = &mut self.tail;
        let new = &text[self.from..][tail.checked..self.len];
        let line = new.trim_ascii_end();
        if !line.is_empty() {
            tail.start = tail.checked + line.strip_suffix(b",").unwrap_or(line).len();
            tail.newline = false;
        }
        let layout = &new[line.len()..];
        #[cfg(test)]
        INDENT_BYTES.with(|n| n.set(n.get() + layout.len()));
        tail.newline = tail.newline || layout.contains(&b'\n');
        tail.checked = self.len;
        if tail.newline {
            self.len - tail.start
        } else {
            0
        }
    }

    fn value(&self) -> Val {
        Val {
            tag: (self.len as u64) << 8 | Kind::Str as u64,
            payload: self.from as u64,
        }
    }

    /// Goes on by `new`, a copy of which stands behind it, in one step for each escape: a token holds
    /// one or two. `Some(false)`: it closes there. `None`: for [`Self::take`] to read. The string is as
    /// it was only behind `Some(true)`.
    #[inline(always)]
    fn spell_out(&mut self, text: &mut [u8], new: &[u8]) -> Option<bool> {
        use partial_json_repair_kernels::string_stop;
        let mut at = string_stop(new);
        self.len += at;
        while let Some(&byte) = new.get(at) {
            let mut to = at + 1;
            if byte == b'\\' {
                let shown = crate::escapes::simple_escape(*new.get(to)?)?.get();
                text[self.from + self.len] = shown;
                self.len += 1;
                self.tail = LineTail::after(self.len);
                to += 1;
                let rest = &new[to..];
                text[self.from + self.len..][..rest.len()].copy_from_slice(rest);
            } else if byte == self.quote {
                return Some(false);
            } else {
                self.len += 1;
            }
            let run = string_stop(&new[to..]);
            self.len += run;
            at = to + run;
        }
        self.read += new.len();
        Some(true)
    }

    /// Reads on to its closing quote or to `end`, where zeros stand, and decodes it over its source.
    /// Whether it closed. `None`: it holds what JSON lacks, or half a surrogate pair without the other.
    ///
    /// Always inline: a call for each string costs the loop over tokens 4% of all it does.
    #[inline(always)]
    fn take(&mut self, text: &mut [u8], end: usize, mends: Mends) -> Option<bool> {
        loop {
            let from = self.read;
            let run = short_run(text, from);
            let mut to = from + run;
            if run == 8 {
                to += partial_json_repair_kernels::string_stop(&text[to..]);
            }
            loop {
                // The other quote is text, and so is a line break in one that is no key: where a quote
                // may be lost, what follows the next one says so.
                match text[to] {
                    b'"' | b'\'' if text[to] != self.quote => {}
                    b'\n' | b'\r' | b'\t' if mends.allows(Mends::BREAKS) && !self.key => {}
                    _ => break,
                }
                to += 1;
                to += partial_json_repair_kernels::string_stop(&text[to..]);
            }
            let at = self.from + self.len;
            // Until the first escape its text is its source.
            partial_json_repair_kernels::move_down(text, from, to, at);
            (self.read, self.len) = (to, self.len + (to - from));
            if mends.allows(Mends::CLEANS) {
                self.clean(text, at);
            }
            match text[to] {
                b'"' | b'\'' => {
                    self.read += 1;
                    return Some(true);
                }
                b'\\' => {}
                _ => return (to == end).then_some(false),
            }
            let at = self.from + self.len;
            let letter = text[to + 1];
            if to + 1 == end {
                return Some(false);
            }
            if letter != b'u' {
                text[at] = crate::escapes::simple_escape(letter)?.get();
                (self.read, self.len) = (to + 2, self.len + 1);
                if mends.allows(Mends::CLEANS) {
                    self.clean(text, at);
                }
                self.tail = LineTail::after(self.len);
                continue;
            }
            let Some(mut code) = code_unit(&text[to..end.min(to + 6)])? else {
                return Some(false);
            };
            let mut read = to + 6;
            // The first half of a pair, as every emoji is spelled.
            if (0xD800..0xDC00).contains(&code) {
                let Some(low) = code_unit(&text[read..end.min(read + 6)])? else {
                    return Some(false);
                };
                if !(0xDC00..0xE000).contains(&low) {
                    return None;
                }
                code = 0x10000 + ((code - 0xD800) << 10) + (low - 0xDC00);
                read += 6;
            }
            let mut spelled = [0; 4];
            let spelled = char::from_u32(code)?.encode_utf8(&mut spelled).as_bytes();
            text[at..at + spelled.len()].copy_from_slice(spelled);
            (self.read, self.len) = (read, self.len + spelled.len());
            if mends.allows(Mends::CLEANS) {
                self.clean(text, at);
            }
            self.tail = LineTail::after(self.len);
        }
    }

    /// Takes out of its text from `at` on what the caller does not want to see.
    #[cold]
    fn clean(&mut self, text: &mut [u8], at: usize) {
        #[cfg(feature = "safe-text")]
        {
            self.len = crate::chars::clean(text, at, self.from + self.len) - self.from;
        }
        #[cfg(not(feature = "safe-text"))]
        let _ = (text, at);
    }
}
