//! What a caller selects of undamaged text, taken from it as it arrives: fragments, or each value once
//! it ended.
//!
//! Text without damage can be cut into what a caller selects by reading it once: the open containers
//! say where each value stands, and nothing read before is ever read another way. Recovery cannot
//! know that of its text, so at every chunk it winds back what rested on where the text ended and
//! reads that again: thousands of instructions for a token of a few bytes.
//!
//! At the first byte that is no plain JSON this reader stops ([`Read::Doubtful`]). The stream still
//! holds the root, so recovery reads it from its first byte and hands out the same again, and what
//! has left already is taken out of that ([`Left`]). For this to hold, nothing may leave here before
//! recovery would let it go: how much of an open string may leave is asked of the function recovery
//! asks ([`text_to`]), and a quote ends its string only once the separator behind it arrived.

use alloc::{collections::VecDeque, sync::Arc, vec::Vec};
use core::ops::Range;

use super::{
    AzaJsonParser, AzaJsonSourcePath, Step,
    check::number_end,
    fragments_found::{FragmentsFound, StartPath},
    pick::{
        Begun, Delivery, Flowed, Picked, Picking, flow_on, is_begun, lossless, may_precede_end,
        spelled, spelled_by, text_to,
    },
    room::LOOK_BACK,
    text::Place,
};
use crate::{
    AzaJsonDangerousKeyPolicy as Dangerous, AzaJsonPosition, AzaJsonSelectorIds as Ids,
    outcome::AzaJsonScalarKind as Scalar,
    parse::{StreamInput, StreamMatch},
    selector::{Follow, Label, PathWalk, Paths},
};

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
    /// In a key.
    Key,
    /// In a string that is a value.
    Text,
}

/// An open container.
struct Level {
    /// The paths still followed in it.
    state: u64,
    /// Those to what the caller skips.
    skip: u64,
    object: bool,
    /// Nothing in it is selected.
    dead: bool,
    /// Either that, or the caller skips something, so the usual step does not serve it.
    apart: bool,
    /// The state of each of its items, where no path asks which one it is.
    items: Option<u64>,
    /// Which item of a list the cursor stands in.
    item: usize,
    /// Where the last key of an object stands, between its quotes.
    key: Range<usize>,
    /// That key holds an escape.
    escaped: bool,
}

impl Level {
    /// The step from it to where the cursor stands.
    fn step(&self, json: &[u8], options: &AzaJsonParser) -> Step<'static> {
        if !self.object {
            return Step::Index(self.item);
        }
        let key = &json[self.key.clone()];
        Step::Key(match partial_json_repair_kernels::utf8_text(key) {
            Some(key) => text_of(key, self.escaped, options),
            None => lossless(key),
        })
    }

    /// Whether `step` leads from it to where the cursor stands, but for the index, which is set.
    fn is_led_to_by(&self, json: &[u8], step: &mut Step<'static>) -> bool {
        match step {
            Step::Index(at) if !self.object => {
                *at = self.item;
                true
            }
            Step::Key(key) => {
                self.object && !self.escaped && key.bytes() == &json[self.key.clone()]
            }
            Step::Index(_) => false,
        }
    }
}

/// Whether the string the cursor stands in ends in the text.
enum Closes {
    /// At this quote.
    At(usize),
    Open,
    /// It holds what no string of JSON does.
    Doubtful,
}

/// How far the text was read.
pub(crate) enum Read {
    /// To its end, within the root.
    Open,
    /// The root ended before this place.
    Ended(usize),
    /// Recovery has to read the root.
    Doubtful,
}

/// What of a root left before recovery took it over, so that it leaves once.
#[derive(Clone, Copy, Default)]
pub(crate) struct Left {
    /// Every fragment with a smaller number began.
    next_id: usize,
    /// One of them goes on: which, and how much of its text left.
    open: Option<(usize, usize)>,
    /// How many selected containers were refused.
    refused: usize,
    /// How many values left.
    values: usize,
}

impl Left {
    /// Whether anything left.
    pub(crate) fn any(&self, first_id: usize) -> bool {
        self.next_id > first_id || self.values > 0
    }

    /// Whether all of `what` left; else what left of it is taken out.
    pub(crate) fn holds(&mut self, what: &mut Picked) -> bool {
        let open = self.open.map(|(id, _)| id);
        match what {
            Picked::Start { id, .. } => *id < self.next_id,
            Picked::End { id, .. } => *id < self.next_id && open != Some(*id),
            Picked::Piece { id, text, .. } => match &mut self.open {
                Some((open, sent)) if open == id => {
                    let all = text.bytes();
                    if all.len() <= *sent {
                        *sent -= all.len();
                        return true;
                    }
                    if *sent > 0 {
                        *text = lossless(&all[core::mem::take(sent)..]);
                    }
                    false
                }
                _ => *id < self.next_id,
            },
            Picked::NotScalar { .. } if self.refused > 0 => {
                self.refused -= 1;
                true
            }
            Picked::Value { .. } if self.values > 0 => {
                self.values -= 1;
                true
            }
            Picked::NotScalar { .. } | Picked::Value { .. } => false,
        }
    }
}

/// The value a read stands in, for what it finds there.
pub(crate) struct Found<'a> {
    /// The fragment that goes on, and where it started.
    pub(crate) begun: Option<(usize, AzaJsonPosition)>,
    pub(crate) source: &'a StreamInput<'a>,
    pub(crate) value_index: usize,
}

impl Found<'_> {
    /// Where `at` of the held text stands in the stream.
    fn place(&self, at: usize) -> AzaJsonPosition {
        self.source.position(self.source.start.wrapping_add(at))
    }
}

/// The reader of one root after the other. Places count from the start of the text that is held.
pub(crate) struct UndamagedParts {
    what: Arc<Picking>,
    select: PathWalk,
    skip: Option<PathWalk>,
    /// Only an object is the caller's data.
    objects_only: bool,
    max_depth: usize,
    /// How much text may be held before a limit of the caller or of ours is near, which recovery keeps.
    most: usize,
    /// How long a root may be before a limit of the caller is near, wherever its text was cut.
    longest: usize,
    /// Where the root starts.
    start: usize,
    /// Each malformed byte is an error the caller counts, in text nobody selects too.
    counts_malformed: bool,
    /// Up to where the text is known to hold none.
    checked: usize,
    /// The caller has some keys left out or refused.
    acts_on_keys: bool,
    /// A root is being read.
    reads: bool,
    /// How many roots before the first one that may begin: behind damage more of it is likely, and a
    /// root in doubt is read twice.
    pub(crate) begins_from: usize,
    /// How many roots in a row were in doubt.
    doubts: u32,
    /// Up to where the text is read. In a string: up to where it holds no closing quote.
    at: usize,
    next: Next,
    levels: Vec<Level>,
    /// The containers among them the caller gets as values: how many stand around each, where it starts,
    /// which selectors name it and where the paths to what is skipped stand.
    open: Vec<(usize, usize, Ids, u64)>,
    /// Where the token starts that the cursor stands in.
    token: usize,
    /// It holds an escape.
    escaped: bool,
    /// Some selector names it: which.
    named: bool,
    hits: Ids,
    /// Where the paths to what the caller skips stand at it.
    passing: u64,
    /// The token's fragment, once some of it left.
    begun: Option<Begun>,
    /// The root holds a key, so it is data and no word in brackets.
    certain: bool,
    refused: usize,
    /// How many values left.
    values: usize,
    /// The caller gets values, not fragments.
    gives_values: bool,
    /// The caller gets each scalar as the text spells it, quotes included.
    source: bool,
    /// The fragments the last chunk gave.
    pub(crate) found: FragmentsFound,
    /// Those found since the last ones were taken.
    pub(crate) matches: VecDeque<StreamMatch>,
    pub(crate) next_id: usize,
    /// What had left before the read whose finds were not handed out yet. In doubt they are dropped:
    /// recovery gives them, and may name them in another way (`{"a":1},` begins a list).
    before: Option<Left>,
}

impl UndamagedParts {
    /// `None`: a setting asks more than the text of what is selected. `most`: how much text may be held.
    pub(crate) fn of(what: &Arc<Picking>, options: &AzaJsonParser, most: usize) -> Option<Self> {
        let plain = what.hands_out()
            && !what.keeps
            && !what.selection.tested()
            && options.required_keys.is_empty()
            && !options.filters_text()
            // A repeated key is told of, which only the end of its object finds.
            && !(options.diagnostics.reporting()
                && options.duplicate_keys == crate::AzaJsonDuplicateKeys::Resolve);
        // What acts on damage alone (repairs refused, errors counted, a stop at the first) needs no
        // word here: at damage recovery takes over. The rest is asked where the text meets it.
        let bounds = options.max_buffer.min(options.max_scalar).get() / 2;
        let longest = bounds.min(options.unpressed());
        Some(Self {
            what: Arc::clone(what),
            select: what
                .selection
                .followed()
                .filter(|_| plain)
                .map(Paths::walk)?,
            skip: what.skip.as_ref().map(Paths::walk),
            objects_only: options.object_only,
            max_depth: options.max_depth.get(),
            most: most.min(longest),
            longest,
            start: 0,
            counts_malformed: options.counts_malformed(),
            checked: 0,
            acts_on_keys: options.on_dangerous_key != Dangerous::Keep,
            reads: false,
            begins_from: 0,
            doubts: 0,
            at: 0,
            next: Next::First,
            levels: Vec::new(),
            open: Vec::new(),
            token: 0,
            escaped: false,
            named: false,
            hits: Ids::default(),
            passing: 0,
            begun: None,
            certain: false,
            refused: 0,
            values: 0,
            gives_values: what.delivery == Delivery::Values,
            source: what.is_source(),
            found: FragmentsFound::default(),
            matches: VecDeque::new(),
            next_id: 0,
            before: None,
        })
    }

    /// The first `to` bytes of the held text are let go of: values before the root that is read.
    pub(crate) fn release(&mut self, to: usize) {
        for at in [
            &mut self.start,
            &mut self.at,
            &mut self.token,
            &mut self.checked,
        ] {
            *at = at.saturating_sub(to);
        }
        for level in &mut self.levels {
            level.key = level.key.start.saturating_sub(to)..level.key.end.saturating_sub(to);
        }
        for open in &mut self.open {
            open.1 -= to;
        }
        if let Some(begun) = &mut self.begun {
            begun.given -= to;
        }
    }

    /// How much more text may be held.
    pub(crate) fn room(&self, json: &[u8]) -> usize {
        self.most.saturating_sub(json.len())
    }

    /// Whether what came since this was last asked holds a malformed byte.
    fn is_malformed(&mut self, json: &[u8]) -> bool {
        let new = &json[self.checked..];
        let new = &new[..new.len() - crate::parse::split_character(new)];
        self.checked += new.len();
        !new.is_ascii() && partial_json_repair_kernels::utf8_text(new).is_none()
    }

    /// Whether the caller has the key between these quotes left out or refused.
    fn acts_on(&self, key: &[u8], escaped: bool, options: &AzaJsonParser) -> bool {
        if !self.acts_on_keys {
            return false;
        }
        if !escaped {
            return options.is_dangerous_bytes(key);
        }
        let mut text = Vec::new();
        spelled_by(key, &mut text, options);
        options.is_dangerous_bytes(&text)
    }

    /// Whether the root that ended before `end` is as long as a limit of the caller allows for one, which
    /// recovery keeps wherever the text was cut. In text no longer than that none is.
    pub(crate) const fn is_long(&self, end: usize) -> bool {
        end - self.start > self.longest
    }

    /// Whether a root is being read.
    pub(crate) const fn reads(&self) -> bool {
        self.reads
    }

    /// A root begins with the bracket at `at` of `json`, whose fragments are numbered from `next_id` on.
    /// `false`: what it is decides whether the caller gets any of it.
    pub(crate) fn begin(&mut self, json: &[u8], at: usize, next_id: usize) -> bool {
        if self.objects_only && json.get(at) != Some(&b'{') {
            return false;
        }
        (self.reads, self.start, self.at, self.next_id) = (true, at, at, next_id);
        self.checked = at;
        (self.certain, self.refused, self.values) = (false, 0, 0);
        self.levels.clear();
        self.open.clear();
        self.begun = None;
        (self.next, self.named) = (Next::Value, false);
        self.before = None;
        true
    }

    /// Up to where the text holds no damage. A closer that ended the root may have come early.
    pub(crate) fn read_to(&self) -> usize {
        self.ended().map_or(self.at, |end| end - 1)
    }

    /// Where the root ended, if it did: what follows it may still change what it is.
    pub(crate) fn ended(&self) -> Option<usize> {
        (self.next == Next::Comma && self.levels.is_empty()).then_some(self.at)
    }

    /// The root ended, and all of it left.
    pub(crate) fn finish(&mut self) {
        (self.reads, self.doubts) = (false, 0);
    }

    /// The root, behind `index` others, is recovery's. What of it left.
    pub(crate) fn leave(&mut self, index: usize) -> Left {
        self.reads = false;
        self.doubts = (self.doubts + 1).min(10);
        self.begins_from = index + (1 << self.doubts);
        self.before.take().unwrap_or_else(|| self.left())
    }

    /// What the last read found was handed out.
    pub(crate) fn handed_out(&mut self) {
        self.before = None;
    }

    fn left(&self) -> Left {
        Left {
            next_id: self.next_id,
            open: self.begun.as_ref().map(|begun| (begun.id, begun.sent)),
            refused: self.refused,
            values: self.values,
        }
    }

    /// The caller took text of the open string up to `to`, whose source is `longer` than it.
    pub(crate) fn gave(&mut self, to: usize, longer: usize) {
        if let Some(begun) = &mut self.begun {
            begun.gave(to);
            begun.sent -= longer;
        }
    }

    /// What of the open string may leave without a read, as [`super::Recovery::flow`] finds it.
    pub(crate) fn flow(
        &mut self,
        json: &[u8],
        plain: usize,
        spelled: &mut Vec<u8>,
        options: &AzaJsonParser,
    ) -> Option<Flowed> {
        let given = self.begun.as_ref()?.given;
        // Text that is lent carries no report, and a word may end at any byte.
        if options.diagnostics.reporting() || self.next != Next::Text {
            return None;
        }
        let judged = json.len() - plain;
        let calm = json.get(given..judged.max(given))?;
        // It would be taken for one that waits for more, where the string has ended.
        let doubtful = if calm.len() <= LOOK_BACK / 8 {
            calm.contains(&b'\'')
        } else {
            !calm.iter().all(|&b| may_precede_end(b))
        };
        if doubtful && !matches!(self.closes(json), Closes::Open) {
            return None;
        }
        let (place, decodes) = (self.place(), self.decodes());
        let begun = self.begun.as_mut()?;
        flow_on(json, plain, begun, place, (decodes, options), spelled)
    }

    /// Reads on to the end of `json` or of the root. `out` gets what left.
    pub(crate) fn read(
        &mut self,
        json: &[u8],
        options: &AzaJsonParser,
        out: &mut Found<'_>,
    ) -> Read {
        self.before = Some(self.left());
        if self.counts_malformed && self.is_malformed(json) {
            return Read::Doubtful;
        }
        if let Some(end) = self.ended() {
            return Read::Ended(end);
        }
        loop {
            if matches!(self.next, Next::Key | Next::Text) {
                match self.string(json, options, out) {
                    Some(true) => {}
                    Some(false) => return Read::Open,
                    None => return Read::Doubtful,
                }
            }
            let Some(&byte) = json.get(self.at) else {
                return Read::Open;
            };
            let object = self.levels.last().is_some_and(|level| level.object);
            let begins = matches!(self.next, Next::First | Next::Item);
            let value = self.next == Next::Value || begins && !object;
            match byte {
                b' ' | b'\t' | b'\n' | b'\r' => {
                    let layout = json[self.at..].iter().take_while(|b| is_layout(b));
                    self.at += layout.count();
                }
                b',' if self.next == Next::Comma => {
                    if let Some(level) = self.levels.last_mut() {
                        level.item += 1;
                    }
                    (self.at, self.next) = (past_space(json, self.at + 1), Next::Item);
                }
                b':' if self.next == Next::Colon => {
                    let at = past_space(json, self.at + 1);
                    (self.at, self.next, self.certain) = (at, Next::Value, true);
                }
                b'"' if value => {
                    if self.name(json, options).is_none() {
                        return Read::Doubtful;
                    }
                    if !self.named
                        && let Some(end) = string_passed(json, self.at)
                    {
                        (self.at, self.next) = (end, Next::Comma);
                        continue;
                    }
                    (self.token, self.at, self.next) = (self.at, self.at + 1, Next::Text);
                    self.escaped = false;
                }
                b'"' if begins => {
                    let body = self.at + 1;
                    let to = body + partial_json_repair_kernels::string_stop(&json[body..]);
                    if json[to..].starts_with(b"\":") {
                        if self.acts_on(&json[body..to], false, options) {
                            return Read::Doubtful;
                        }
                        let Some(level) = self.levels.last_mut() else {
                            return Read::Doubtful;
                        };
                        (level.key, level.escaped) = (body..to, false);
                        let at = past_space(json, to + 2);
                        (self.at, self.next, self.certain) = (at, Next::Value, true);
                        continue;
                    }
                    (self.token, self.at, self.next) = (self.at, body, Next::Key);
                    self.escaped = false;
                }
                b'{' | b'[' if value && self.levels.len() < self.max_depth => {
                    let Some(state) = self.name(json, options) else {
                        return Read::Doubtful;
                    };
                    if self.named && self.gives_values() {
                        let hits = core::mem::take(&mut self.hits);
                        self.open
                            .push((self.levels.len(), self.at, hits, self.passing));
                    } else if self.named {
                        // A list or object is no scalar, and what stands in it may be selected.
                        self.refused += 1;
                        let path = self.noted_path(json, options);
                        self.found.refuse(path);
                    }
                    let (object, dead) = (byte == b'{', self.select.dead(state));
                    let items = match (object, dead) {
                        (true, _) => None,
                        (false, true) => Some(state),
                        (false, false) => self.select.items(state),
                    };
                    self.levels.push(Level {
                        state,
                        skip: self.passing,
                        object,
                        dead,
                        apart: dead || self.skip.is_some(),
                        items,
                        item: 0,
                        key: 0..0,
                        escaped: false,
                    });
                    (self.at, self.next) = (self.at + 1, Next::First);
                }
                b'}' | b']'
                    if matches!(self.next, Next::First | Next::Comma)
                        && object == (byte == b'}') =>
                {
                    self.levels.pop();
                    (self.at, self.next) = (self.at + 1, Next::Comma);
                    let level = self.levels.len();
                    if let Some((_, from, hits, skip)) = self.open.pop_if(|open| open.0 == level)
                        && self
                            .value(json, from..self.at, (hits, skip), options, out)
                            .is_none()
                    {
                        return Read::Doubtful;
                    }
                    if self.levels.is_empty() {
                        // Prose holds brackets too (`arr[i]`).
                        return match self.certain {
                            true => Read::Ended(self.at),
                            false => Read::Doubtful,
                        };
                    }
                }
                _ if !value || self.levels.is_empty() => return Read::Doubtful,
                _ => match self.word(json, options, out) {
                    Some(true) => {}
                    Some(false) => return Read::Open,
                    None => return Read::Doubtful,
                },
            }
        }
    }

    /// Notes which selectors name the value that begins, and says which paths go on in it. `None`:
    /// recovery has to read it.
    #[inline]
    fn name(&mut self, json: &[u8], options: &AzaJsonParser) -> Option<u64> {
        self.named = false;
        let level = self.levels.last();
        if level.is_none_or(|level| level.apart) {
            if let Some(level) = level
                && level.dead
            {
                return Some(level.state);
            }
            if let Some(skip) = &self.skip {
                self.passing = passing(skip, level, json, options);
                if skip.done(self.passing) {
                    // No path goes on in it.
                    return Some(0);
                }
            }
        }
        let state = match level {
            None => self.select.root(),
            Some(level) if level.object => {
                let key = &json[level.key.clone()];
                if !key.is_ascii() {
                    partial_json_repair_kernels::utf8_text(key)?;
                }
                if level.escaped {
                    let mut text = Vec::new();
                    spelled_by(key, &mut text, options);
                    self.select.child_key(level.state, &text)
                } else {
                    self.select.child_key(level.state, key)
                }
            }
            Some(level) => match level.items {
                Some(state) => state,
                None => self.select.child(level.state, Label::Index(level.item)),
            },
        };
        if self.select.done(state) {
            // Whether the root is data has to be known before anything of it leaves.
            if !self.certain {
                return None;
            }
            self.named = true;
            self.hits = self.select.hits(state);
        }
        Some(state)
    }

    pub(crate) const fn gives_values(&self) -> bool {
        self.gives_values
    }

    /// Whether the caller gets what the text spells, not the text itself.
    pub(crate) const fn decodes(&self) -> bool {
        !self.source
    }

    /// From where on nothing of the token left yet. The source of a string begins with its quote.
    fn ungiven(&self, string: bool) -> usize {
        let from = self.token + usize::from(string && !self.source);
        self.begun.as_ref().map_or(from, |begun| begun.given)
    }

    /// Hands out the value that stands at `place`, which `hits` name. `None`: recovery has to read it.
    fn value(
        &mut self,
        json: &[u8],
        place: Range<usize>,
        (hits, skip): (Ids, u64),
        options: &AzaJsonParser,
        out: &mut Found<'_>,
    ) -> Option<()> {
        let source = &json[place.clone()];
        let mut doc = crate::yy::parse_known(
            source,
            self.max_depth,
            false,
            false,
            false,
            false,
            &mut None,
        )?;
        if let Some(paths) = &self.skip
            && !paths.dead(skip)
        {
            doc.for_change().drop_skipped(paths, skip, None);
        }
        if doc.meets_key_policy(options) {
            let own = doc.for_change();
            *own = core::mem::take(own).with_policies(options);
        }
        self.values += 1;
        self.matches.push_back(crate::AzaJsonMatch {
            value: crate::AzaJsonDocument::yy_shared(
                doc,
                crate::yy::Doc::ROOT,
                crate::stored::Reads::of(options),
            ),
            path: match self.what.built_path(&hits) {
                Some(path) => path,
                None => self.path(json, options).into(),
            },
            value_index: out.value_index,
            span: options.locations.then(|| crate::AzaJsonSpan {
                start: out.place(place.start),
                end: out.place(place.end),
            }),
            selectors: hits,
        });
        Some(())
    }

    fn path(&self, json: &[u8], options: &AzaJsonParser) -> AzaJsonSourcePath<'static> {
        let steps = self.levels.iter().map(|level| level.step(json, options));
        steps.collect()
    }

    fn place(&self) -> Place {
        Place {
            quote: b'"',
            object: self.levels.last().is_some_and(|level| level.object),
            called: false,
        }
    }

    /// Looks for the closing quote of the string the cursor stands in.
    #[inline]
    fn closes(&mut self, json: &[u8]) -> Closes {
        // What left was judged.
        let given = self.begun.as_ref().map_or(0, |begun| begun.given);
        let mut at = self.at.max(given);
        loop {
            at += partial_json_repair_kernels::string_stop(json.get(at..).unwrap_or_default());
            self.at = at;
            at += match json.get(at) {
                None => return Closes::Open,
                Some(b'"') => return Closes::At(at),
                Some(b'\'') => 1,
                Some(b'\\') => match crate::escapes::escape(json, at) {
                    Ok((_, len)) => {
                        self.escaped = true;
                        len
                    }
                    // Its rest has yet to arrive.
                    Err(()) if is_begun(&json[at..]) => return Closes::Open,
                    Err(()) => return Closes::Doubtful,
                },
                Some(_) => return Closes::Doubtful,
            };
        }
    }

    /// Reads the string the cursor stands in on: whether it ended. `None`: recovery has to read it.
    #[inline]
    fn string(
        &mut self,
        json: &[u8],
        options: &AzaJsonParser,
        out: &mut Found<'_>,
    ) -> Option<bool> {
        let key = self.next == Next::Key;
        let at = match self.closes(json) {
            Closes::At(at) => at,
            Closes::Open => return self.lengthen(json, options, out).map(|()| false),
            Closes::Doubtful => return None,
        };
        // Only what follows says that this quote is no part of the text.
        match json[at + 1..].iter().find(|b| !is_layout(b)) {
            // Each feed looks through that layout again.
            None => return (json.len() - at <= LOOK_BACK).then_some(false),
            Some(b':') if key => {}
            Some(b',' | b'}' | b']') if !key => {}
            Some(_) => return None,
        }
        self.at += 1;
        if key {
            self.next = Next::Colon;
            let key = self.token + 1..at;
            if self.acts_on(&json[key.clone()], self.escaped, options) {
                return None;
            }
            let level = self.levels.last_mut()?;
            (level.key, level.escaped) = (key, self.escaped);
            return Some(true);
        }
        self.next = Next::Comma;
        if !self.named {
            return Some(true);
        }
        if self.gives_values() {
            let hits = core::mem::take(&mut self.hits);
            self.value(json, self.token..at + 1, (hits, self.passing), options, out)?;
            return Some(true);
        }
        let from = self.ungiven(true);
        self.give(json, from..at + usize::from(self.source), options, out)?;
        self.end(at + 1, Scalar::String, out);
        Some(true)
    }

    /// Hands out what may leave of the open string the text ends in.
    fn lengthen(
        &mut self,
        json: &[u8],
        options: &AzaJsonParser,
        out: &mut Found<'_>,
    ) -> Option<()> {
        if self.next == Next::Key || !self.named || self.gives_values() {
            return Some(());
        }
        let given = self.ungiven(true);
        let from = given.max(self.token + 1);
        let (to, _) = text_to(json, from, self.place())?;
        let rest = &json[from..from + to];
        let rest = &rest[..to - crate::parse::split_character(rest)];
        let held = rest.iter().rev();
        let held = held.take_while(|&&b| may_precede_end(b)).count();
        if held > LOOK_BACK {
            return None;
        }
        let to = from + rest.len() - held;
        // The quote alone may yet turn out to be more of what stands before it.
        if to > given && json.len() > self.token + 1 {
            self.give(json, given..to, options, out)?;
        }
        Some(())
    }

    /// Hands out the text that `piece` of the open string spells, behind its start.
    fn give(
        &mut self,
        json: &[u8],
        piece: Range<usize>,
        options: &AzaJsonParser,
        out: &mut Found<'_>,
    ) -> Option<()> {
        partial_json_repair_kernels::utf8_text(&json[piece.clone()])?;
        #[cfg(feature = "safe-text")]
        let spells = self.escaped || options.safe_text;
        #[cfg(not(feature = "safe-text"))]
        let spells = self.escaped;
        let id = self.start(json, Scalar::String, options, out);
        let sent = if spells && !self.source {
            let (from, text) = self.found.spells();
            text.reserve(piece.len());
            spelled_by(&json[piece.clone()], text, options);
            let sent = text.len() - from;
            self.found.spelled(id, from);
            sent
        } else {
            self.found.held(id, json, piece.clone());
            piece.len()
        };
        if let Some(begun) = &mut self.begun {
            begun.sent += sent;
            begun.given = piece.end;
        }
        Some(())
    }

    /// The path to where the cursor stands, for what is lent.
    fn noted_path(&mut self, json: &[u8], options: &AzaJsonParser) -> StartPath {
        let levels = &self.levels;
        self.found.path(
            levels.len(),
            |nth, step| levels[nth].is_led_to_by(json, step),
            |nth| levels[nth].step(json, options),
        )
    }

    /// Begins the fragment of the token the cursor stands in, unless some of it left already: its number.
    fn start(
        &mut self,
        json: &[u8],
        scalar: Scalar,
        options: &AzaJsonParser,
        out: &mut Found<'_>,
    ) -> usize {
        if let Some(begun) = &self.begun {
            return begun.id;
        }
        let id = self.next_id;
        self.next_id += 1;
        self.begun = Some(Begun {
            id,
            given: self.token,
            sent: 0,
            selectors: Ids::default(),
        });
        out.begun = Some((id, out.place(self.token)));
        let path = match self.what.built_path(&self.hits) {
            Some(path) => StartPath::Shared(path),
            None => self.noted_path(json, options),
        };
        let named = (self.hits.clone(), scalar);
        self.found.start(id, out.value_index, path, named);
        id
    }

    fn end(&mut self, to: usize, scalar: Scalar, out: &mut Found<'_>) {
        if let Some(Begun { id, .. }) = self.begun.take() {
            let end = out.place(to);
            let begun = out.begun.take().filter(|(begun, _)| *begun == id);
            let start = begun.map_or(end, |(_, start)| start);
            self.found
                .end(id, crate::AzaJsonSpan { start, end }, scalar);
        }
    }

    /// Reads the number or word at the cursor: whether it ended. `None`: it is none of JSON's.
    fn word(&mut self, json: &[u8], options: &AzaJsonParser, out: &mut Found<'_>) -> Option<bool> {
        self.name(json, options)?;
        if !self.named
            && let Some(end) = scalar_passed(json, self.at)
        {
            (self.at, self.next) = (end, Next::Comma);
            return Some(true);
        }
        let at = self.at;
        let rest = &json[at..];
        let literal = match rest[0] {
            b't' => "true",
            b'f' => "false",
            b'n' => "null",
            b'-' | b'0'..=b'9' => {
                let part = |b: &u8| matches!(b, b'0'..=b'9' | b'-' | b'+' | b'.' | b'e' | b'E');
                // More of it may arrive.
                return match rest.iter().position(|b| !part(b)) {
                    Some(len) => self.number(json, at + len, options, out),
                    None => self.unended(json, json.len(), options, out),
                };
            }
            _ => return None,
        };
        let word = &rest[..literal.len().min(rest.len())];
        if !literal.as_bytes().starts_with(word) {
            return None;
        }
        let to = at + word.len();
        // Behind a space more words may follow and make it text.
        match json[to..].iter().find(|b| !matches!(b, b' ' | b'\t')) {
            None => return self.unended(json, to, options, out),
            Some(b',' | b'}' | b']' | b'\n' | b'\r') if word.len() == literal.len() => {}
            Some(_) => return None,
        }
        self.scalar(json, to, options, out, Scalar::Literal, |_| Some(None))
    }

    /// The text ends in the number or word at the cursor, or in the layout behind it. Of its source all
    /// up to `to` may leave: that stands whatever it turns out to be.
    fn unended(
        &mut self,
        json: &[u8],
        to: usize,
        options: &AzaJsonParser,
        out: &mut Found<'_>,
    ) -> Option<bool> {
        if json.len() - self.at > LOOK_BACK {
            return None;
        }
        self.token = self.at;
        let from = self.ungiven(false);
        if self.source && self.named && to > from {
            self.give(json, from..to, options, out)?;
        }
        Some(false)
    }

    fn number(
        &mut self,
        json: &[u8],
        to: usize,
        options: &AzaJsonParser,
        out: &mut Found<'_>,
    ) -> Option<bool> {
        let ends = matches!(json[to], b',' | b'}' | b']' | b' ' | b'\t' | b'\n' | b'\r');
        if !ends || number_end(json, self.at) != Some(to) {
            return None;
        }
        self.scalar(json, to, options, out, Scalar::Number, |digits| {
            let digits = partial_json_repair_kernels::utf8_text(digits)?;
            let number = crate::number::exactness(digits, options.exact_numbers);
            Some(Some(spelled(&number)))
        })
    }

    /// The number or word at the cursor ends before `to`. `text`: what it spells where that is not what
    /// stands there.
    fn scalar(
        &mut self,
        json: &[u8],
        to: usize,
        options: &AzaJsonParser,
        out: &mut Found<'_>,
        kind: Scalar,
        text: impl FnOnce(&[u8]) -> Option<Option<crate::AzaJsonString<'static>>>,
    ) -> Option<bool> {
        self.token = self.at;
        if self.named && self.gives_values() {
            let hits = core::mem::take(&mut self.hits);
            self.value(json, self.at..to, (hits, self.passing), options, out)?;
        } else if self.named {
            let from = self.ungiven(false);
            let spelled = if self.source {
                None
            } else {
                text(&json[self.at..to])?
            };
            let id = self.start(json, kind, options, out);
            match spelled {
                Some(text) => {
                    let (from, spells) = self.found.spells();
                    spells.extend_from_slice(text.bytes());
                    self.found.spelled(id, from);
                }
                None => self.found.held(id, json, from..to),
            }
            self.end(to, kind, out);
        }
        (self.at, self.next) = (to, Next::Comma);
        Some(true)
    }
}

/// Where the paths to what the caller skips stand at the value that begins in `level`.
#[inline(never)]
fn passing(skip: &PathWalk, level: Option<&Level>, json: &[u8], options: &AzaJsonParser) -> u64 {
    let Some(level) = level else {
        return skip.root();
    };
    if !level.object {
        return skip.child(level.skip, Label::Index(level.item));
    }
    let key = &json[level.key.clone()];
    if !level.escaped {
        return skip.child_key(level.skip, key);
    }
    let mut text = Vec::new();
    spelled_by(key, &mut text, options);
    skip.child_key(level.skip, &text)
}

/// Behind a comma or colon stands one space or nothing, seldom more.
#[inline(always)]
fn past_space(json: &[u8], at: usize) -> usize {
    at + usize::from(json.get(at) == Some(&b' '))
}

const fn is_layout(byte: &u8) -> bool {
    matches!(byte, b' ' | b'\t' | b'\n' | b'\r')
}

/// Where the string at `at` ends, if it is a plain one whose separator stands right behind it.
#[inline(always)]
fn string_passed(json: &[u8], at: usize) -> Option<usize> {
    let to = at + 1 + partial_json_repair_kernels::string_stop(&json[at + 1..]);
    matches!(json.get(to..to + 2), Some([b'"', b',' | b'}' | b']'])).then_some(to + 1)
}

/// The same of a number or word.
#[inline(always)]
fn scalar_passed(json: &[u8], at: usize) -> Option<usize> {
    let to = match json.get(at..at + 4) {
        Some(b"null" | b"true") => at + 4,
        Some(b"fals") if json.get(at + 4) == Some(&b'e') => at + 5,
        _ => number_end(json, at)?,
    };
    matches!(json.get(to), Some(b',' | b'}' | b']')).then_some(to)
}

/// The text that `piece` of a string spells; `escaped`: it holds a backslash.
#[inline]
fn text_of(piece: &str, escaped: bool, options: &AzaJsonParser) -> crate::AzaJsonString<'static> {
    #[cfg(feature = "safe-text")]
    let escaped = escaped || options.safe_text;
    if !escaped {
        return alloc::string::String::from(piece).into();
    }
    let mut text = Vec::with_capacity(piece.len());
    spelled_by(piece.as_bytes(), &mut text, options);
    crate::AzaJsonString::from_wtf8(text.into())
}
