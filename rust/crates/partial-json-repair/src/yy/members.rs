//! What the caller's key policies leave of a finished document.
//!
//! A policy needs a member whole: a repeated key takes the last value, and a dangerous key may
//! cost its object. So both are settled in one pass after the read, and the reader tests no key.

use alloc::{string::String, vec::Vec};

use super::{
    Doc, Kind, LONE, NONE, Val,
    recover::{Log, Logged, Refusal},
};
use crate::{
    AzaJsonDangerousKeyPolicy as Dangerous, AzaJsonDuplicateKeys, AzaJsonParser, AzaJsonString,
    AzaJsonSwitchableRepair as Repair,
    report::{AzaJsonErrorKind, AzaJsonPathStep as Step, AzaJsonRepairKind, AzaJsonSourcePath},
};

/// Why a key's member did not stay as the source has it.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub(crate) enum KeyLoss {
    /// The key was there before, and this value replaced that one.
    Repeated,
    /// A dangerous key: its member is gone.
    Dropped,
    /// A dangerous key: its object is emptied.
    Rejected,
}

/// A key the policies acted on, by its index in the document they were applied to, and the key or
/// object there that stays in its place.
pub(crate) type LostKey = (KeyLoss, usize, usize);

/// What the key policies leave of a document.
pub(crate) struct Settled {
    pub(crate) vals: Vec<Val>,
    /// The keys they acted on, in source order.
    lost: Vec<LostKey>,
    /// Where each value of the document now stands, or `NONE`.
    moved: Vec<usize>,
}

/// One unit of the pass still to do.
enum Todo {
    Member { key: usize, value: usize },
    Item(usize),
    Close(usize),
}

impl Settled {
    #[cfg(feature = "select")]
    pub(crate) fn moved(&self) -> &[usize] {
        &self.moved
    }
}

impl Doc {
    /// The text of every string and key in it, decoded.
    pub(crate) fn decoded(&self) -> &[u8] {
        &self.text
    }

    /// Whether its text is searched for a key in less time than a walk over its values takes. A reply is
    /// a few keys and a long text.
    pub(crate) fn searches_faster(&self) -> bool {
        /// So many bytes are searched in the time the walk takes for a value.
        const SEARCHED: usize = 32;
        self.values().saturating_mul(SEARCHED) > self.text.len()
    }

    /// The document as `options` deliver it; `None` when its root is not one they ask for or a key
    /// is one they refuse.
    pub(crate) fn accepted(mut self, options: &AzaJsonParser) -> Option<Self> {
        #[cfg(feature = "safe-text")]
        if options.safe_text {
            self.clean_strings();
        }
        if !self.passes_root_filter(options) {
            return None;
        }
        if self.meets_key_policy(options) {
            if self.refuses_key(options) {
                return None;
            }
            self.vals = self.settled(options).vals;
        }
        Some(self)
    }

    /// Whether `options` ask for a key policy this document's keys call for.
    pub(crate) fn meets_key_policy(&self, options: &AzaJsonParser) -> bool {
        // The text holds decoded keys, so a name it lacks is no key.
        let ruled_out = || {
            options.custom_dangerous_keys.is_empty()
                && self.searches_faster()
                && partial_json_repair_kernels::lacks_all(&self.text, [b"__", b"constructor"])
        };
        options.duplicate_keys == AzaJsonDuplicateKeys::Resolve && self.repeats_key()
            || options.on_dangerous_key != Dangerous::Keep
                && !ruled_out()
                && self.any_key_in(0, self.values(), |key| options.is_dangerous_bytes(key))
    }

    /// Whether `options` leave out or move a member or item of this document, where it is known that
    /// they do not in front of the value `from`. `open`: the containers open there, from the root
    /// inwards, all of which may have gone on since.
    pub(crate) fn acted_on(&self, options: &AzaJsonParser, from: usize, open: &[usize]) -> bool {
        #[cfg(feature = "select")]
        if !options.skips_nothing()
            && let Some(leaves) = options.leaves()
            && leaves.stand_in(self, from, open)
        {
            return true;
        }
        if !options.acts_on_keys() {
            return false;
        }
        if open.is_empty() {
            return self.meets_key_policy(options);
        }
        // An open object is looked at whole: a new key may repeat one of its first.
        let new = core::iter::once((from.min(self.values()), self.values()));
        let mut parts = new.chain(open.iter().map(|&at| (at, at + 1)));
        parts.any(|(from, to)| {
            options.duplicate_keys == AzaJsonDuplicateKeys::Resolve && self.repeats_key_in(from, to)
                || options.on_dangerous_key != Dangerous::Keep
                    && self.any_key_in(from, to, |key| options.is_dangerous_bytes(key))
        })
    }

    /// What `options` leave of this document.
    pub(crate) fn with_settings(self, options: &AzaJsonParser) -> Self {
        let doc = self.with_policies(options);
        #[cfg(feature = "select")]
        if let Some(leaves) = options.leaves() {
            let mut doc = doc;
            leaves.drop_from(&mut doc, None);
            return doc;
        }
        doc
    }

    /// This document, whose strings recovery cleaned as it read them, with every other setting applied that
    /// changes finished values.
    pub(crate) fn with_policies(mut self, options: &AzaJsonParser) -> Self {
        if self.meets_key_policy(options) {
            self.vals = self.settled(options).vals;
        }
        self
    }

    pub(crate) fn settled(&self, options: &AzaJsonParser) -> Settled {
        let mut out = Vec::with_capacity(self.vals.len());
        let mut moved = Vec::from_iter(core::iter::repeat_n(NONE, self.vals.len()));
        let mut lost = Vec::new();
        let mut todo = Vec::from([Todo::Item(Self::ROOT)]);
        let mut members = Vec::new();
        while let Some(next) = todo.pop() {
            let at = match next {
                Todo::Close(open) => {
                    let size = (out.len() - open) as u64;
                    let open: &mut Val = &mut out[open];
                    open.payload = size;
                    continue;
                }
                Todo::Member { key, value } => {
                    moved[key] = out.len();
                    // A repeated key keeps its first place in the object. In the source its value
                    // follows the key it was written with.
                    out.push(self.vals[value - 1]);
                    value
                }
                Todo::Item(at) => at,
            };
            let val = self.vals[at];
            let (open, first) = (out.len(), todo.len());
            moved[at] = open;
            out.push(val);
            let kept = match self.kind(at) {
                Kind::Object => {
                    self.kept_members(at, options, &mut members, &mut lost);
                    todo.push(Todo::Close(open));
                    todo.extend(
                        members
                            .iter()
                            .map(|&(key, value)| Todo::Member { key, value }),
                    );
                    members.len()
                }
                Kind::Array => {
                    todo.push(Todo::Close(open));
                    let mut item = at + 1;
                    for _ in 0..self.len(at) {
                        todo.push(Todo::Item(item));
                        item = self.next(item);
                    }
                    self.len(at)
                }
                _ => continue,
            };
            out[open].tag = (kept as u64) << 8 | val.tag & 0xff;
            // Taken from the end, so the children go in backwards.
            todo[first + 1..].reverse();
        }
        lost.sort_unstable_by_key(|&(_, key, _)| key);
        Settled {
            vals: out,
            lost,
            moved,
        }
    }

    /// Fills `members` with the members of the object at `at` that stay, as key and value.
    fn kept_members(
        &self,
        at: usize,
        options: &AzaJsonParser,
        members: &mut Vec<(usize, usize)>,
        lost: &mut Vec<LostKey>,
    ) {
        members.clear();
        let before = lost.len();
        let mut key = at + 1;
        for _ in 0..self.len(at) {
            members.push((key, key + 1));
            key = self.next(key + 1);
        }
        if options.duplicate_keys == AzaJsonDuplicateKeys::Resolve {
            self.last_values(members, lost);
        }
        if options.on_dangerous_key == Dangerous::Keep {
            return;
        }
        let governed = |key| options.is_dangerous_bytes(self.bytes(key));
        if options.on_dangerous_key == Dangerous::Drop {
            members.retain(|&(key, _)| {
                let drop = governed(key);
                if drop {
                    lost.push((KeyLoss::Dropped, key, at));
                }
                !drop
            });
        } else if let Some(&(key, _)) = members.iter().find(|&&(key, _)| governed(key)) {
            members.clear();
            // What the object lost before is no loss of its own now.
            lost.truncate(before);
            lost.push((KeyLoss::Rejected, key, at));
        }
    }

    /// The members of the object at `object` as key and value, each key once, where it stood first,
    /// with its last value.
    #[cfg(feature = "serde")]
    pub(crate) fn members_once(&self, object: usize) -> Vec<(usize, usize)> {
        let mut members = Vec::with_capacity(self.len(object));
        let mut key = object + 1;
        for _ in 0..self.len(object) {
            members.push((key, key + 1));
            key = self.next(key + 1);
        }
        self.last_values(&mut members, &mut Vec::new());
        members
    }

    /// Leaves each key once, where it stood first, with its last value.
    fn last_values(&self, members: &mut Vec<(usize, usize)>, lost: &mut Vec<LostKey>) {
        /// So few are compared with one another for less than the lists of a sort cost.
        const FEW: usize = 16;
        if members.len() <= FEW {
            let before = lost.len();
            for nth in 1..members.len() {
                let (key, value) = members[nth];
                let len = self.vals[key].tag >> 8;
                let stood = members[..nth].iter().position(|&(stood, value)| {
                    let same = value != NONE && self.vals[stood].tag >> 8 == len;
                    same && self.bytes(stood) == self.bytes(key)
                });
                if let Some(first) = stood {
                    lost.push((KeyLoss::Repeated, key, members[first].0));
                    members[first].1 = value;
                    members[nth].1 = NONE;
                }
            }
            if lost.len() > before {
                members.retain(|&(_, value)| value != NONE);
            }
            return;
        }
        let mut order: Vec<usize> = (0..members.len()).collect();
        order.sort_by_key(|&member| self.bytes(members[member].0));
        let same = |a: usize, b: usize| self.bytes(members[a].0) == self.bytes(members[b].0);
        let mut last = Vec::new();
        for run in order.chunk_by(|&a, &b| same(a, b)) {
            if let [first, .., end] = *run {
                last.push((first, members[end].1));
                lost.extend(
                    run[1..]
                        .iter()
                        .map(|&member| (KeyLoss::Repeated, members[member].0, members[first].0)),
                );
                last.extend(run[1..].iter().map(|&member| (member, NONE)));
            }
        }
        for (member, value) in last {
            members[member].1 = value;
        }
        members.retain(|&(_, value)| value != NONE);
    }

    /// Whether `options` refuse a document holding one of these keys.
    pub(crate) fn refuses_key(&self, options: &AzaJsonParser) -> bool {
        options.on_dangerous_key == Dangerous::Reject
            && self.any_key_in(0, self.values(), |key| options.is_dangerous_bytes(key))
            || options.duplicate_keys == AzaJsonDuplicateKeys::Resolve
                && !options.recover.allows(Repair::DuplicateKey)
                && self.repeats_key()
    }

    /// Brings `log` in line with what the key policies did: repairs to values that are gone leave it,
    /// and each lost key enters it. `places`: where each value stands in the input, for a read that
    /// may have let go of its text.
    pub(super) fn log_keys(
        &self,
        json: &[u8],
        places: Option<&[(usize, usize)]>,
        options: &AzaJsonParser,
        settled: &Settled,
        log: &mut Log,
    ) {
        log.repairs.retain_mut(|repair| {
            // One made after the last value belongs to no value that could go.
            let now = settled.moved.get(repair.value).copied();
            repair.value = now.unwrap_or(repair.value);
            now != Some(NONE)
        });
        for refusal in &mut log.refusals {
            let now = settled.moved.get(refusal.value).copied();
            refusal.value = now
                .filter(|&now| now != NONE)
                .unwrap_or(refusal.value.min(settled.vals.len()));
        }
        let reporting = options.diagnostics.reporting();
        let keys: Vec<usize> = settled.lost.iter().map(|&(_, key, _)| key).collect();
        let room = if reporting {
            options.max_diagnostics
        } else {
            1
        };
        let mut paths = self.paths_to(&keys[..keys.len().min(room)]).into_iter();
        // One that left before its root ended may stand behind the first of these.
        let mut left_early = !reporting
            && log.refusals.first().is_some_and(|refusal| {
                refusal.kind == AzaJsonErrorKind::DangerousKey && refusal.repair.is_none()
            });
        for &(loss, key, stays) in &settled.lost {
            let value = settled.moved[stays];
            let value = if value == NONE { Self::ROOT } else { value };
            let path = paths.next().unwrap_or_default();
            let (kind, repair, repaired) = match loss {
                KeyLoss::Repeated => (
                    AzaJsonErrorKind::UnparsableSpan,
                    Some(Repair::DuplicateKey),
                    options.recover.allows(Repair::DuplicateKey),
                ),
                KeyLoss::Dropped => (AzaJsonErrorKind::DangerousKey, None, true),
                KeyLoss::Rejected => (AzaJsonErrorKind::DangerousKey, None, false),
            };
            if loss != KeyLoss::Repeated && reporting {
                log.block(options, &self.owned_string(key));
            }
            if repaired && !reporting {
                continue;
            }
            let at = self.place_of(json, places, key, log.origin);
            if !repaired {
                log.refused += 1;
                if core::mem::take(&mut left_early)
                    && at.cast_signed() < log.refusals[0].at.cast_signed()
                {
                    log.refusals.clear();
                }
                if reporting || log.refusals.is_empty() {
                    log.refusals.push(Refusal {
                        kind,
                        repair,
                        at,
                        path,
                        value: Self::ROOT,
                        times: 1,
                    });
                }
            } else {
                log.repairs.push(Logged {
                    kind: repair.map_or(
                        AzaJsonRepairKind::DangerousKey,
                        AzaJsonRepairKind::Switchable,
                    ),
                    at,
                    path,
                    value,
                    times: 1,
                });
            }
        }
        log.repairs.sort_by_key(|repair| repair.at.cast_signed());
        log.refusals.sort_by_key(|refusal| refusal.at.cast_signed());
    }

    /// Whether a string holds a control character JSON wants escaped. The clean loop reads one as
    /// text without a word, so a caller who takes no repairs has to be told here.
    pub(crate) fn holds_raw_control(&self, json: &[u8]) -> bool {
        // By blocks without a stop inside: one that ends at the first is read byte by byte.
        json.chunks(64)
            .any(|block| block.iter().fold(false, |any, &b| any | (b < 0x20)))
            && self.vals.iter().any(|val| {
                super::kind_of(val.tag) == Kind::Str
                    && super::recover::string_end(json, val.payload as usize).is_none()
            })
    }

    /// Where the token of the string at `at` starts in the input: before its opening quote.
    fn place_of(
        &self,
        json: &[u8],
        places: Option<&[(usize, usize)]>,
        at: usize,
        origin: usize,
    ) -> usize {
        match places.and_then(|places| places.get(at)) {
            Some(&(from, _)) => from,
            None => origin + quote_start(json, self.vals[at].payload as usize),
        }
    }

    /// Writes the last string, which the input cut, anew with `suffix` after it.
    pub(super) fn extend_last_string(&mut self, suffix: &AzaJsonString<'_>) {
        let Some(at) = self.vals.len().checked_sub(1) else {
            return;
        };
        if self.kind(at) != Kind::Str {
            return;
        }
        let mut text = self.owned_string(at);
        text.push(suffix);
        let lone = if text.as_str().is_some() { 0 } else { LONE };
        self.vals[at] = Val {
            tag: (text.bytes().len() as u64) << 8 | Kind::Str as u64 | u64::from(lone),
            payload: self.text.len() as u64,
        };
        self.text.extend_from_slice(text.bytes());
    }

    /// The containers no path of `paths` leads into and none has named, each with the end of its
    /// values: what happened in them is no part of a selection's answer.
    #[cfg(feature = "select")]
    pub(crate) fn beside(&self, paths: &impl crate::selector::Follow) -> Vec<super::recover::Gone> {
        let mut beside = Vec::new();
        // Each open container: where its values end, its state, whether it is an object, and which
        // child comes next.
        let mut open: Vec<(usize, u64, bool, usize)> = Vec::new();
        let (mut at, mut state) = (Self::ROOT, paths.root());
        loop {
            let end = self.next(at);
            let kind = self.kind(at);
            if !matches!(kind, Kind::Array | Kind::Object) || paths.done(state) {
                at = end;
            } else if paths.dead(state) {
                beside.push(super::recover::Gone::Container(at, end));
                at = end;
            } else {
                open.push((end, state, kind == Kind::Object, 0));
                at += 1;
            }
            while open.last().is_some_and(|top| top.0 == at) {
                open.pop();
            }
            let Some((_, around, object, child)) = open.last_mut() else {
                return beside;
            };
            state = if *object {
                at += 1;
                paths.child_key(*around, self.bytes(at - 1))
            } else {
                paths.child(*around, crate::selector::Label::Index(*child))
            };
            *child += 1;
        }
    }

    /// The path of each value or key in `targets`, which ascend. One walk serves them all.
    #[cold]
    pub(crate) fn paths_to(&self, targets: &[usize]) -> Vec<AzaJsonSourcePath<'static>> {
        self.paths_under(Self::ROOT, targets.iter().copied(), |key| {
            self.owned_string(key)
        })
    }

    /// The path from `root` to each target in opening or closing order. One walk
    /// serves them all. `name`: the key at an index, for the caller who can borrow it.
    #[cold]
    pub(super) fn paths_under<'n>(
        &self,
        root: usize,
        targets: impl ExactSizeIterator<Item = usize>,
        name: impl Fn(usize) -> AzaJsonString<'n>,
    ) -> Vec<AzaJsonSourcePath<'n>> {
        // The containers around the target, each with the child reached in it and its position.
        let mut around: Vec<(usize, usize, usize)> = Vec::new();
        let mut paths = Vec::with_capacity(targets.len());
        for target in targets {
            while around
                .last()
                // In closing order the next target may be an ancestor.
                .is_some_and(|&(at, ..)| at >= target || self.next(at) <= target)
            {
                around.pop();
            }
            if around.is_empty() && target > root {
                around.push((root, root + 1, 0));
            }
            while let Some((at, child, index)) = around.last_mut() {
                // An object's child runs from its key to the end of its value.
                let key = usize::from(self.kind(*at) == Kind::Object);
                while self.next(*child + key) <= target {
                    *child = self.next(*child + key);
                    *index += 1;
                }
                let value = *child + key;
                if value >= target {
                    break;
                }
                around.push((value, value + 1, 0));
            }
            paths.push(
                around
                    .iter()
                    .map(|&(at, child, index)| match self.kind(at) {
                        Kind::Object => Step::Key(name(child)),
                        _ => Step::Index(index),
                    })
                    .collect(),
            );
        }
        paths
    }

    pub(super) fn owned_string(&self, at: usize) -> AzaJsonString<'static> {
        let bytes = self.bytes(at);
        match self.text(at) {
            Some(text) => AzaJsonString::Text(String::from(text).into()),
            None => AzaJsonString::Wtf8(bytes.to_vec().into()),
        }
    }

    /// Whether the root is an object holding every key `options` require.
    pub(crate) fn passes_root_filter(&self, options: &AzaJsonParser) -> bool {
        self.passes_root_filter_at(Self::ROOT, options)
    }

    /// The same for the root at `root`, one of several in this document.
    pub(crate) fn passes_root_filter_at(&self, root: usize, options: &AzaJsonParser) -> bool {
        if !options.filters_roots() {
            return true;
        }
        let object = self.kind(root) == Kind::Object;
        object
            && options.required_keys.iter().all(|required| {
                let mut key = root + 1;
                (0..self.len(root)).any(|_| {
                    let at = key;
                    key = self.next(at + 1);
                    self.bytes(at) == required.bytes()
                })
            })
    }

    /// Whether a string may hold what `safe_text` takes out. One look at all the text, as nearly none does.
    #[cfg(feature = "safe-text")]
    pub(crate) fn hides_text(&self) -> bool {
        let padding = self.text.iter().rev().take_while(|&&b| b == 0).count();
        crate::chars::hides(&self.text[..self.text.len() - padding])
    }

    /// Takes the hidden characters out of every string and key the reader of clean input wrote; recovery
    /// takes them out as it reads. Whether there was one.
    #[cfg(feature = "safe-text")]
    pub(crate) fn clean_strings(&mut self) -> bool {
        let mut changed = false;
        if !self.hides_text() {
            return changed;
        }
        for at in 0..self.vals.len() {
            if self.kind(at) != Kind::Str {
                continue;
            }
            let Val { tag, payload } = self.vals[at];
            let (from, len) = (payload as usize, (tag >> 8) as usize);
            if !crate::chars::hides(&self.text[from..from + len]) {
                continue;
            }
            let end = crate::chars::clean(&mut self.text, from, from + len);
            self.text[end..from + len].fill(super::recover::TAKEN);
            self.vals[at].tag = ((end - from) as u64) << 8 | Kind::Str as u64;
            changed = true;
        }
        changed
    }
}

/// Where the token of the string whose text stands at `text` starts: before its opening quote.
pub(super) fn quote_start(json: &[u8], text: usize) -> usize {
    let before = &json[..text];
    let quote = match before {
        [.., 0xE2, 0x80, 0x98 | 0x9c..=0x9e] => 3,
        [.., b'"' | b'\'' | b'`'] => 1,
        _ => return text,
    };
    let slashes = before[..text - quote]
        .iter()
        .rev()
        .take_while(|&&b| b == b'\\')
        .count();
    text - quote - slashes
}
