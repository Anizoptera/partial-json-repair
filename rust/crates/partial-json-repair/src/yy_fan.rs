//! One fanning selection path (`[*].meta.n`, `[*].<prefix n>`, `<prefix k1>`, optionally ending in
//! one value test) answered on a yy document (`crate::yy`): the yy parse, then one forward pass
//! over the preorder values that steps into exactly the children each segment names, as a yyjson
//! caller's `yyjson_arr_foreach` / `yyjson_obj_foreach` loops do. yyjson led every other
//! parse-then-walk on these rows (`key-prefix`, `rs-canada-coord`), and
//! a skipped child here costs one add (`Doc::next`), never a pointer chase.
//!
//! A fixed key takes the last member of that name, `*` and key patterns every child in order.

use crate::stored::Reads;
use crate::yy::{Doc, Kind, Name};
use crate::{AzaJsonPathSegment, AzaJsonValueTest};

/// The member test of one level, decided once when the level opens, never per member: the
/// rival's loop compares a literal inline, and a per-member segment lookup, pattern dispatch and
/// `memcmp` call were the extra our walk paid over it (`calltrace.ts` on `key-prefix`).
#[derive(Clone, Copy)]
pub(crate) enum Keys<'s> {
    All,
    /// A prefix of 1 to 8 bytes, compared as one word.
    Short(Name<'s>),
    Prefix(&'s [u8]),
    Pattern(&'s crate::AzaJsonKeyPattern<'s>),
}

impl<'s> Keys<'s> {
    /// The member test `segment` sets (every member, unless it is a key pattern).
    pub(crate) fn of(segment: &'s AzaJsonPathSegment<'s>) -> Self {
        match segment {
            AzaJsonPathSegment::KeyPattern(crate::AzaJsonKeyPattern::Prefix(text)) => {
                Self::prefix(text.bytes())
            }
            AzaJsonPathSegment::KeyPattern(pattern) => Self::Pattern(pattern),
            _ => Self::All,
        }
    }

    fn prefix(prefix: &'s [u8]) -> Self {
        match prefix.len() {
            0 => Self::All,
            1..=8 => Self::Short(Name::of(prefix)),
            _ => Self::Prefix(prefix),
        }
    }

    #[inline(always)]
    pub(crate) fn pass(self, name: &[u8]) -> bool {
        match self {
            Self::All => true,
            Self::Short(prefix) => prefix.starts(name),
            // A byte loop, not `starts_with`: prefixes are a few bytes, and `starts_with` on a
            // runtime slice is a `memcmp` call per key.
            Self::Prefix(prefix) => {
                name.len() >= prefix.len() && prefix.iter().zip(name).all(|(a, b)| a == b)
            }
            Self::Pattern(pattern) => pattern.matches(name),
        }
    }
}

/// One open segment that may name several children: the next one (a value, or a member's key), how
/// many remain, and the member test. A segment that names one child opens none ([`only`]).
#[derive(Clone, Copy)]
struct Level<'s> {
    next: usize,
    left: usize,
    object: bool,
    keys: Keys<'s>,
}

impl Level<'_> {
    /// The next child it names, if one is left.
    #[inline(always)]
    fn child(&mut self, doc: &Doc) -> Option<usize> {
        if self.left == 0 {
            return None;
        }
        if !self.object {
            let value = self.next;
            self.next = doc.next(value);
            self.left -= 1;
            return Some(value);
        }
        let found = match self.keys {
            Keys::All => doc.next_member(self.next, self.left, |_| true),
            Keys::Short(prefix) => {
                doc.next_member(self.next, self.left, |own| doc.starts_short(own, prefix))
            }
            keys => doc.next_member(self.next, self.left, |own| keys.pass(doc.bytes_of(own))),
        };
        let (key, next, left) = found.unwrap_or((0, 0, 0));
        (self.next, self.left) = (next, left);
        found.map(|_| key + 1)
    }
}

/// Levels kept inline; a longer selection takes a heap stack.
const INLINE: usize = 8;

/// Whether `segment` names one child at most.
const fn names_one(segment: &AzaJsonPathSegment<'_>) -> bool {
    matches!(
        segment,
        AzaJsonPathSegment::Key(_) | AzaJsonPathSegment::Index(_)
    )
}

/// The one child of value `at` that a segment names ([`names_one`]). Stepping there directly costs a
/// fraction of a [`Level`] opened for it and closed again, which each match under a `*` paid.
#[inline]
fn only(doc: &Doc, at: usize, segment: &AzaJsonPathSegment<'_>) -> Option<usize> {
    match (doc.kind(at), segment) {
        (Kind::Array, AzaJsonPathSegment::Index(index)) if *index < doc.len(at) => {
            let mut child = at + 1;
            for _ in 0..*index {
                child = doc.next(child);
            }
            Some(child)
        }
        (Kind::Object, AzaJsonPathSegment::Key(want)) => {
            // The LAST member of that name: `Keep` answers a fixed key as `JSON.parse` does, and
            // every other route (the recovering read, `frontier`, `each_query`) answers so too.
            let last = doc.last_named(at, doc.len(at), Name::of(want.bytes()));
            last.map(core::num::NonZeroUsize::get)
        }
        _ => None,
    }
}

/// The children of value `at` that `segment` steps into, where it may name several; `None` when the
/// kinds do not meet.
fn level<'s>(doc: &Doc, at: usize, segment: &'s AzaJsonPathSegment<'s>) -> Option<Level<'s>> {
    let len = match doc.kind(at) {
        Kind::Array | Kind::Object => doc.len(at),
        _ => return None,
    };
    let object = doc.kind(at) == Kind::Object;
    let first = at + 1;
    let (next, left) = match (object, segment) {
        (false, AzaJsonPathSegment::Slice { from, to }) => {
            let to = to.map_or(len, |to| to.min(len));
            if *from >= to {
                return None;
            }
            let mut child = first;
            for _ in 0..*from {
                child = doc.next(child);
            }
            (child, to - from)
        }
        (false, AzaJsonPathSegment::Any) => (first, len),
        (true, AzaJsonPathSegment::Any | AzaJsonPathSegment::KeyPattern(_)) => (first, len),
        _ => return None,
    };
    Some(Level {
        next,
        left,
        object,
        keys: Keys::of(segment),
    })
}

/// Whether leaf `at` passes `test`. A number is tested on the value every route hands out for it
/// (`yy_value` under the call's `reads`), whose text is its canonical spelling, so this walk never
/// declines a tested leaf and test selections need no collecting first.
fn passes(doc: &Doc, at: usize, test: &AzaJsonValueTest<'_>, reads: Reads) -> bool {
    match doc.kind(at) {
        Kind::Str => test.text_passes(doc.bytes(at)),
        Kind::True => test.text_passes(b"true"),
        Kind::False => test.text_passes(b"false"),
        Kind::Null => test.text_passes(b"null"),
        Kind::Number | Kind::Uint | Kind::Int | Kind::Float | Kind::Double | Kind::Kept => {
            test.passes(&crate::document::view::yy_scalar(doc, at, reads))
        }
        Kind::Array | Kind::Object | Kind::NonJson => false,
    }
}

/// Calls `hit` with the index of each value `path` (and `test` on the leaf, numbers read under
/// `reads`) selects under the root, in document order. `None`, before any hit, when `path` is
/// empty or when `guard` declines an object the walk reads ([`Guard`]).
pub(crate) fn each_hit(
    doc: &Doc,
    path: &[AzaJsonPathSegment<'_>],
    test: Option<&AzaJsonValueTest<'_>>,
    reads: Reads,
    guard: Guard,
    hit: &mut impl FnMut(usize),
) -> Option<()> {
    path.first()?;
    if !guard.active() {
        return walk_hits(doc, Doc::ROOT, path, test, reads, guard, hit);
    }
    // A key the path names that the policy drops: the answer differs, so decline at once.
    if guard.dangerous
        && path.iter().any(|segment| {
            matches!(segment, AzaJsonPathSegment::Key(key)
                if crate::options::DANGEROUS_KEYS.iter().any(|name| name.as_bytes() == key.bytes()))
        })
    {
        return None;
    }
    // Hits are collected first, so a decline found late hands nothing out.
    let mut found = alloc::vec::Vec::new();
    walk_hits(doc, Doc::ROOT, path, test, reads, guard, &mut |at| {
        found.push(at);
    })?;
    for at in found {
        hit(at);
    }
    Some(())
}

/// The key policies a fan walk settles on only the objects it reads, never the whole document:
/// `resolve` (`Resolve`: a key named twice declines) and `dangerous` (a built-in dangerous key
/// under a drop or refuse policy declines). Only an object a `*` enumerates, a delivered subtree
/// and the key a step names can change the answer, since a key step already answers the last
/// repeat (`Resolve`'s value) and never reads a sibling's name.
#[derive(Clone, Copy, Default)]
pub(crate) struct Guard {
    pub(crate) resolve: bool,
    pub(crate) dangerous: bool,
}

impl Guard {
    fn active(self) -> bool {
        self.resolve || self.dangerous
    }

    /// Whether values `from..to` hold an object this guard declines.
    fn declines(self, doc: &Doc, from: usize, to: usize) -> bool {
        (self.resolve && doc.repeats_key_in(from, to))
            || (self.dangerous
                && doc.any_key_in(from, to, |key| {
                    crate::options::DANGEROUS_KEYS
                        .iter()
                        .any(|name| name.as_bytes() == key)
                }))
    }
}

/// Whether `segment` lists every member of object `at`: an object it enumerates under `Resolve`.
fn enumerates(doc: &Doc, at: usize, segment: &AzaJsonPathSegment<'_>) -> bool {
    doc.kind(at) == Kind::Object
        && matches!(
            segment,
            AzaJsonPathSegment::Any | AzaJsonPathSegment::KeyPattern(_)
        )
}

/// [`each_hit`] under the value at `root`, which an empty path names itself.
pub(crate) fn walk_hits(
    doc: &Doc,
    root: usize,
    path: &[AzaJsonPathSegment<'_>],
    test: Option<&AzaJsonValueTest<'_>>,
    reads: Reads,
    guard: Guard,
    hit: &mut impl FnMut(usize),
) -> Option<()> {
    let empty = (
        Level {
            next: 0,
            left: 0,
            object: false,
            keys: Keys::All,
        },
        0,
    );
    let mut inline = [empty; INLINE];
    let mut heap = alloc::vec::Vec::new();
    let stack: &mut [(Level<'_>, usize)] = if path.len() <= INLINE {
        &mut inline
    } else {
        heap.resize(path.len(), empty);
        &mut heap
    };
    // The value the walk stands at, the path's segment to take from there, and the open levels.
    let (mut child, mut next, mut depth) = (root, 0, 0);
    let passes = |at| test.is_none_or(|test| passes(doc, at, test, reads));
    loop {
        'down: {
            while let Some(segment) = path.get(next)
                && names_one(segment)
            {
                let Some(named) = only(doc, child, segment) else {
                    break 'down;
                };
                (child, next) = (named, next + 1);
            }
            if let Some(segment) = path.get(next) {
                if guard.active()
                    && enumerates(doc, child, segment)
                    && guard.declines(doc, child, child + 1)
                {
                    return None;
                }
                if let Some(mut open) = level(doc, child, segment) {
                    if next + 1 == path.len() && !guard.active() {
                        // Nothing is entered from here, so no level is kept for later.
                        while let Some(leaf) = open.child(doc) {
                            if passes(leaf) {
                                hit(leaf);
                            }
                        }
                        break 'down;
                    }
                    stack[depth] = (open, next + 1);
                    depth += 1;
                }
                break 'down;
            }
            if !passes(child) {
                break 'down;
            }
            if guard.active() && guard.declines(doc, child, doc.next(child)) {
                return None;
            }
            hit(child);
        }
        // The next child of the innermost level that has one left.
        loop {
            let Some((top, behind)) = depth.checked_sub(1).map(|at| &mut stack[at]) else {
                return Some(());
            };
            let Some(at) = top.child(doc) else {
                depth -= 1;
                continue;
            };
            (child, next) = (at, *behind);
            break;
        }
    }
}

/// One open container of [`each_query`]: the next child (a value, or a member's key), how many
/// remain, and the automaton state that reached it.
struct Open {
    next: usize,
    left: usize,
    object: bool,
    /// The index of the next element (arrays) or member (objects), for `Label::Index` and repeats.
    index: usize,
    first: usize,
    len: usize,
    state: u64,
    /// Whether a member a later repeat of its key replaces must name nothing (Keep answers the
    /// last repeat through a fixed key).
    repeats: bool,
    /// For a wide object, which members a later one of the same key replaces, built once at its
    /// first live member (`superseded`).
    gone: Option<alloc::vec::Vec<bool>>,
}

/// Every value `selection` names under `root`, in document order or, for occurrences, closing order, as `keep`
/// makes it from its index and the selectors that name it. Any selection the automaton answers goes
/// here, descendant segments (`..`) included, which the fan walks decline.
pub(crate) fn each_query<T>(
    doc: &Doc,
    root: usize,
    selection: &crate::selector::Selection<'_>,
    bits: &impl crate::selector::Follow,
    occurrences: bool,
    reads: Reads,
    keep: impl Fn(usize, crate::AzaJsonSelectorIds) -> T,
) -> alloc::vec::Vec<T> {
    use crate::selector::{Label, Pick};
    let mut stack: alloc::vec::Vec<Open> = alloc::vec::Vec::new();
    let mut found: alloc::vec::Vec<T> = alloc::vec::Vec::new();
    let emit = |at: usize, state: u64, found: &mut alloc::vec::Vec<T>| {
        if bits.done(state) {
            let mut selectors = bits.hits(state);
            selection.passing_input(&mut selectors, || {
                use crate::selector::Tested;
                match doc.kind(at) {
                    Kind::Str => match doc.text(at) {
                        Some(text) => Tested::Text(text.as_bytes()),
                        None => Tested::Value(crate::document::view::yy_scalar(doc, at, reads)),
                    },
                    Kind::True => Tested::Text(b"true"),
                    Kind::False => Tested::Text(b"false"),
                    Kind::Null => Tested::Text(b"null"),
                    Kind::Number
                    | Kind::Uint
                    | Kind::Int
                    | Kind::Float
                    | Kind::Double
                    | Kind::Kept => Tested::Value(crate::document::view::yy_scalar(doc, at, reads)),
                    Kind::Array | Kind::Object | Kind::NonJson => Tested::Nothing,
                }
            });
            if !selectors.is_empty() {
                found.push(keep(at, selectors));
            }
        }
    };
    let descend = |at: usize, state: u64, stack: &mut alloc::vec::Vec<Open>| -> Option<()> {
        let object = match doc.kind(at) {
            Kind::Array => false,
            Kind::Object => true,
            _ => return Some(()),
        };
        let len = doc.len(at);
        let first = at + 1;
        let (mut next, mut index, mut left) = (first, 0, len);
        match bits.pick(state, object) {
            Pick::All => {}
            Pick::Index(want) if !object && want < len => {
                for _ in 0..want {
                    next = doc.next(next);
                }
                (index, left) = (want, 1);
                return {
                    stack.push(Open {
                        next,
                        left,
                        object,
                        index,
                        first,
                        len,
                        state,
                        repeats: false,
                        gone: None,
                    });
                    Some(())
                };
            }
            Pick::Key(key) if object && !occurrences => {
                // The last member of that name (Keep's answer through a fixed key).
                let key = Name::of(key);
                let mut last = None;
                let mut k = first;
                for i in 0..len {
                    if doc.is_named(k, key) {
                        last = Some((k, i));
                    }
                    k = doc.next(k + 1);
                }
                let (k, i) = last?;
                stack.push(Open {
                    next: k,
                    left: 1,
                    object,
                    index: i,
                    first,
                    len,
                    state,
                    repeats: false,
                    gone: None,
                });
                return Some(());
            }
            Pick::Key(_) if object => {}
            _ => return Some(()),
        }
        stack.push(Open {
            next,
            left,
            object,
            index,
            first,
            len,
            state,
            repeats: !occurrences && bits.steps_fixed(state),
            gone: None,
        });
        Some(())
    };
    // The open frame already holds the value and selector state. Delay
    // only matches whose children can finish before them.
    let visit = |at, state, stack: &mut alloc::vec::Vec<Open>, found: &mut alloc::vec::Vec<T>| {
        let depth = stack.len();
        let _ = descend(at, state, stack);
        if !occurrences || stack.len() == depth {
            emit(at, state, found);
        }
    };
    visit(root, bits.root(), &mut stack, &mut found);
    while let Some(top) = stack.last_mut() {
        if top.left == 0 {
            if occurrences {
                emit(top.first - 1, top.state, &mut found);
            }
            stack.pop();
            continue;
        }
        top.left -= 1;
        let index = top.index;
        top.index += 1;
        let (mut state, child, key) = if top.object {
            let key = top.next;
            top.next = doc.next(key + 1);
            let state = bits.child_key(top.state, doc.bytes(key));
            (state, key + 1, Some(key))
        } else {
            let value = top.next;
            top.next = doc.next(value);
            (bits.child(top.state, Label::Index(index)), value, None)
        };
        if state != 0
            && top.repeats
            && let Some(key) = key
            && superseded(doc, top.first, top.len, index, key, &mut top.gone)
        {
            let name = match doc.text(key) {
                Some(text) => crate::AzaJsonString::Text(text.into()),
                None => crate::AzaJsonString::Wtf8(doc.bytes(key).into()),
            };
            state = bits.child_superseded(top.state, Label::Key(&name));
        }
        if state == 0 {
            continue;
        }
        visit(child, state, &mut stack, &mut found);
    }
    found
}

/// Whether a later member of the object whose members start at `first` repeats the key of member
/// `at` (key index `key`): a narrow object scans its
/// later keys; a wide one marks every replaced member once, sorted by key, so it stays
/// `n log n`, never a scan per member.
fn superseded(
    doc: &Doc,
    first: usize,
    len: usize,
    at: usize,
    key: usize,
    gone: &mut Option<alloc::vec::Vec<bool>>,
) -> bool {
    if len <= crate::document::key_index::INDEXED {
        let name = doc.bytes(key);
        let mut k = doc.next(key + 1);
        for _ in at + 1..len {
            if doc.bytes(k) == name {
                return true;
            }
            k = doc.next(k + 1);
        }
        return false;
    }
    gone.get_or_insert_with(|| {
        let mut keys = alloc::vec::Vec::with_capacity(len);
        let mut k = first;
        for _ in 0..len {
            keys.push(doc.bytes(k));
            k = doc.next(k + 1);
        }
        let mut order: alloc::vec::Vec<usize> = (0..len).collect();
        order.sort_by(|&a, &b| keys[a].cmp(keys[b]).then(a.cmp(&b)));
        let mut gone = alloc::vec![false; len];
        for pair in order.windows(2) {
            gone[pair[0]] = keys[pair[0]] == keys[pair[1]];
        }
        gone
    })[at]
}

/// The member values named `key` beneath the value at `root`, itself included, into `out` in the
/// order of the input, behind what stands there; of a name an object repeats, the last (as `Keep` answers a lookup).
///
/// Every value is only compared with the key by its tag. What holds a string that spells it is found
/// from there, by a walk that goes on from the last one found, so a name that is rare or absent costs
/// nothing but the comparison. `around` is scratch space.
pub(crate) fn members_named(
    doc: &Doc,
    root: usize,
    key: &[u8],
    around: &mut alloc::vec::Vec<Around>,
    out: &mut alloc::vec::Vec<usize>,
) {
    const REPLACED: usize = usize::MAX;
    around.clear();
    let (start, mut replaced) = (out.len(), false);
    for at in doc.that_read(Name::of(key), root + 1..doc.next(root)) {
        let Some(object) = object_with(doc, root, at, around) else {
            continue;
        };
        if let Some(before) = object.found.replace(out.len()) {
            out[before] = REPLACED;
            replaced = true;
        }
        out.push(at + 1);
    }
    if replaced {
        // Those of an earlier call are no part of it.
        let mut kept = start;
        for nth in start..out.len() {
            if out[nth] != REPLACED {
                out[kept] = out[nth];
                kept += 1;
            }
        }
        out.truncate(kept);
    }
}

/// The member values named by the last of `keys` that stand in a value named by the one before it, and so
/// on: `..a..b..c`, beneath the value at `root`, itself included, into `out` behind what stands there. Each once,
/// in no order that is promised.
///
/// One pass however many names. Inside a value named `a` only `b` is looked for: another `a` in there leads to
/// nothing the first does not.
fn members_in_turn(
    doc: &Doc,
    root: usize,
    keys: &[&[u8]],
    around: &mut alloc::vec::Vec<Around>,
    out: &mut alloc::vec::Vec<usize>,
) {
    if let [key] = keys {
        return members_named(doc, root, key, around, out);
    }
    around.clear();
    let start = out.len();
    // Where the values named so far end, each inside the one before it.
    let mut ends = alloc::vec![doc.next(root)];
    let mut from = root + 1;
    while let Some(&end) = ends.last() {
        let mut met = doc.that_read(Name::of(keys[ends.len() - 1]), from..end);
        let Some(at) = met.next() else {
            ends.pop();
            from = end;
            continue;
        };
        from = at + 1;
        let Some(object) = object_with(doc, root, at, around) else {
            continue;
        };
        if object.found.replace(at).is_some() {
            // An object repeats a name, and its last member alone counts: what was found below another is
            // taken back, and one name is looked for after the other.
            out.truncate(start);
            return members_one_by_one(doc, root, keys, around, out);
        }
        if ends.len() == keys.len() {
            out.push(at + 1);
        } else {
            ends.push(doc.next(at + 1));
        }
    }
}

/// [`members_in_turn`] with a pass for each name over what lies below the values of the one before.
#[cold]
fn members_one_by_one(
    doc: &Doc,
    root: usize,
    keys: &[&[u8]],
    around: &mut alloc::vec::Vec<Around>,
    out: &mut alloc::vec::Vec<usize>,
) {
    let mut roots = alloc::vec![root];
    for key in keys {
        let mut found = alloc::vec::Vec::new();
        // A value inside another one here is searched with it.
        let mut covered = 0;
        for root in roots {
            if root >= covered {
                covered = doc.next(root);
                members_named(doc, root, key, around, &mut found);
            }
        }
        roots = found;
    }
    out.extend(roots);
}

/// The object a member of which has its key at `at`, beneath the value at `root`; `None`: the string there is
/// a value. `around` holds the way to the place asked for before, which does not stand behind this one.
#[inline]
fn object_with<'a>(
    doc: &Doc,
    root: usize,
    at: usize,
    around: &'a mut alloc::vec::Vec<Around>,
) -> Option<&'a mut Around> {
    while around.last().is_some_and(|top| doc.next(top.at) <= at) {
        around.pop();
    }
    if around.is_empty() {
        around.push(Around::of(root));
    }
    loop {
        let top = around.last_mut()?;
        let name = usize::from(doc.kind(top.at) == Kind::Object);
        while doc.next(top.child + name) <= at {
            top.child = doc.next(top.child + name);
        }
        let value = top.child + name;
        if top.child == at && name == 1 {
            return around.last_mut();
        }
        if value == at {
            return None;
        }
        around.push(Around::of(value));
    }
}

/// A container around the place [`object_with`] came to.
pub(crate) struct Around {
    at: usize,
    /// The child reached in it: a member's key, an item.
    child: usize,
    /// Which of the values found is a member of it, as who looks for it counts them.
    found: Option<usize>,
}

impl Around {
    const fn of(at: usize) -> Self {
        Self {
            at,
            child: at + 1,
            found: None,
        }
    }
}

/// yyjson's query pipeline on the yy document (`rust/bench/native/shim.cpp` `walk`): one list of
/// node ids per path step from the value at `root` on, each step mapping the list to the next one (a key looks up its member,
/// an index its element, `*` lists children, `..` lists every node beneath and the node itself in
/// document order), then each id of the last list handed to `hit`. `None` for a path ending in
/// `..`, which this walk does not state; the automaton walk answers it.
///
/// Why: the automaton walk (`each_query`) tests every node against bit states and builds a
/// selector-id list per hit, and read 1.7-6.7x yyjson's walk on the same document
/// (`rs-first-index` 23.7/B against 8.3, with our parse already ahead of yyjson's).
/// A fixed key answers its LAST repeat, as `Keep` answers a lookup. After a `..` the last list is
/// sorted by id and deduplicated: yy stores nodes in preorder, so id order is document order (the
/// order `parse_many` delivers; a node's own member found after `..` comes after its subtree's
/// earlier members), and two `..` steps can reach one node twice.
pub(crate) fn frontier(
    doc: &Doc,
    root: usize,
    path: &[AzaJsonPathSegment<'_>],
    hit: &mut impl FnMut(usize),
) -> Option<()> {
    if matches!(path.last(), Some(AzaJsonPathSegment::AnyDepth)) {
        return None;
    }
    // What the path names is met in document order, and once: no list is needed to tell that.
    if let [AzaJsonPathSegment::AnyDepth, below] = path {
        let nth = match below {
            AzaJsonPathSegment::Any => Some(None),
            AzaJsonPathSegment::Index(nth) => Some(Some(*nth)),
            _ => None,
        };
        if let Some(nth) = nth {
            each_below(doc, root, nth, hit);
            return Some(());
        }
    }
    struct Frame {
        end: usize,
        object: bool,
        key_next: bool,
    }
    let mut nodes: alloc::vec::Vec<usize> = alloc::vec![root];
    let mut next: alloc::vec::Vec<usize> = alloc::vec::Vec::new();
    let mut stack: alloc::vec::Vec<Frame> = alloc::vec::Vec::new();
    let mut around = alloc::vec::Vec::new();
    let mut deep = 0;
    let mut step = 0;
    while let Some(segment) = path.get(step) {
        step += 1;
        next.clear();
        match segment {
            AzaJsonPathSegment::Key(key) => {
                let key = Name::of(key.as_str()?.as_bytes());
                for &node in &nodes {
                    if doc.kind(node) != Kind::Object {
                        continue;
                    }
                    let last = doc.last_named(node, doc.len(node), key);
                    next.extend(last.map(core::num::NonZeroUsize::get));
                }
            }
            AzaJsonPathSegment::Index(want) => {
                for &node in &nodes {
                    if doc.kind(node) != Kind::Array || *want >= doc.len(node) {
                        continue;
                    }
                    let mut item = node + 1;
                    for _ in 0..*want {
                        item = doc.next(item);
                    }
                    next.push(item);
                }
            }
            AzaJsonPathSegment::Any => {
                for &node in &nodes {
                    children(doc, node, &mut next);
                }
            }
            AzaJsonPathSegment::AnyDepth => {
                deep += 1;
                // Preorder ids make `[node, next(node))` exactly the subtree, so one linear scan
                // lists it in document order; the only ids to leave out are object keys, which the
                // flat layout stores beside their values: each open object frame remembers whether
                // its next child is a key.
                //
                // `..` then `Key(k)` is one search for the key: a list of every node would hold nearly
                // all of them for nothing.
                // Names with nothing but another `..` between them are looked for in the same pass.
                let mut keys = alloc::vec::Vec::new();
                while let Some(AzaJsonPathSegment::Key(key)) = path.get(step) {
                    keys.push(key.as_str()?.as_bytes());
                    step += 1;
                    if !matches!(
                        path.get(step..step + 2),
                        Some([AzaJsonPathSegment::AnyDepth, AzaJsonPathSegment::Key(_)])
                    ) {
                        break;
                    }
                    step += 1;
                }
                // After an earlier `..` the list holds nodes inside each other's subtrees; scanning
                // each one's range read nested subtrees once per enclosing listed node (89% of
                // `rs-ast-nested-inner`). Sorted ids are document order, so a node below the end of
                // the last scanned range is already covered: each id is read once per `..`.
                nodes.sort_unstable();
                let mut covered = 0;
                for &node in &nodes {
                    if node < covered {
                        continue;
                    }
                    let end = doc.next(node);
                    covered = end;
                    if !keys.is_empty() {
                        members_in_turn(doc, node, &keys, &mut around, &mut next);
                        continue;
                    }
                    stack.clear();
                    let mut at = node;
                    while at < end {
                        while let Some(frame) = stack.last()
                            && at >= frame.end
                        {
                            stack.pop();
                        }
                        if let Some(frame) = stack.last_mut()
                            && frame.object
                        {
                            // Flips on every child: key, value, key, value.
                            frame.key_next = !frame.key_next;
                            if frame.key_next {
                                at += 1;
                                continue;
                            }
                        }
                        next.push(at);
                        match doc.kind(at) {
                            Kind::Object | Kind::Array if doc.len(at) > 0 => stack.push(Frame {
                                end: doc.next(at),
                                object: doc.kind(at) == Kind::Object,
                                key_next: false,
                            }),
                            _ => {}
                        }
                        at += 1;
                    }
                }
            }
            _ => return None,
        }
        core::mem::swap(&mut nodes, &mut next);
    }
    if deep == 0 {
        for &node in &nodes {
            hit(node);
        }
        return Some(());
    }
    // After `..` the list can be out of document order and name a node twice; a bitset over the ids
    // orders and deduplicates in one linear pass, where a sort costs `n log n` on `$..*`.
    // Of the value alone: the document may hold a thousand others beside it.
    let mut seen = alloc::vec![0u64; (doc.next(root) - root).div_ceil(64)];
    for node in nodes.iter().map(|node| node - root) {
        seen[node / 64] |= 1 << (node % 64);
    }
    for (word_at, &word) in seen.iter().enumerate() {
        let mut bits = word;
        while bits != 0 {
            hit(root + word_at * 64 + bits.trailing_zeros() as usize);
            bits &= bits - 1;
        }
    }
    Some(())
}

/// Hands `hit` every value below the one at `root`, at any depth, or of each list only item `nth`. In one
/// pass: values stand in reading order, a key in front of its value.
fn each_below(doc: &Doc, root: usize, nth: Option<usize>, hit: &mut impl FnMut(usize)) {
    /// A container the scan is in.
    #[derive(Clone, Copy)]
    struct Inside {
        end: usize,
        object: bool,
        /// Of a list, how many of its items were passed.
        items: usize,
    }
    let enter = |at: usize| {
        let kind = doc.kind(at);
        matches!(kind, Kind::Array | Kind::Object).then(|| Inside {
            end: doc.next(at),
            object: kind == Kind::Object,
            items: 0,
        })
    };
    let Some(mut inside) = enter(root) else {
        return;
    };
    let mut around: alloc::vec::Vec<Inside> = alloc::vec::Vec::new();
    let mut at = root + 1;
    loop {
        while at >= inside.end {
            let Some(outer) = around.pop() else {
                return;
            };
            inside = outer;
        }
        at += usize::from(inside.object);
        match nth {
            None => hit(at),
            Some(nth) => {
                if !inside.object {
                    if inside.items == nth {
                        hit(at);
                    }
                    inside.items += 1;
                }
            }
        }
        if let Some(inner) = enter(at) {
            around.push(core::mem::replace(&mut inside, inner));
        }
        at += 1;
    }
}

/// The ids of `node`'s children (an object's member values), in order; nothing for a scalar.
fn children(doc: &Doc, node: usize, out: &mut alloc::vec::Vec<usize>) {
    let object = match doc.kind(node) {
        Kind::Object => true,
        Kind::Array => false,
        _ => return,
    };
    let mut at = node + 1;
    for _ in 0..doc.len(node) {
        if object {
            at += 1;
        }
        out.push(at);
        at = doc.next(at);
    }
}

#[cfg(test)]
mod tests {
    use alloc::{format, string::String, vec::Vec};

    use crate::yy::{Doc, Kind};
    use crate::{AzaJson, AzaJsonParser, AzaJsonPathSegment as Segment, canonical_of};

    /// What the paths mean, told by walking the value a caller gets.
    fn below(value: &AzaJson<'_>, nth: Option<usize>, found: &mut Vec<String>) {
        let mut take = |at: Option<usize>, child: &AzaJson<'_>| {
            if nth.is_none() || nth == at {
                found.push(canonical_of(child));
            }
            below(child, nth, found);
        };
        match value {
            AzaJson::Array(items) => {
                items
                    .iter()
                    .enumerate()
                    .for_each(|(at, item)| take(Some(at), &item));
            }
            AzaJson::Object(members) => members
                .members()
                .for_each(|(_, member)| take(None, &member)),
            _ => {}
        }
    }

    #[test]
    fn every_value_below_is_met_once_and_in_order() {
        let small = [
            "1",
            "[]",
            "{}",
            "\"a\"",
            "[2,[3]]",
            "{\"b\":[4,{}],\"c\":{\"d\":5}}",
        ];
        for first in small {
            for second in small {
                for text in [
                    String::from(first),
                    format!("[{first},{second}]"),
                    format!("{{\"x\":{first},\"y\":[[{second},{first}],{second}]}}"),
                ] {
                    let value = crate::parse(text.as_str()).expect("clean").value;
                    for (step, nth) in [
                        (Segment::Any, None),
                        (Segment::Index(0), Some(0)),
                        (Segment::Index(1), Some(1)),
                    ] {
                        let mut want = Vec::new();
                        below(&value.root(), nth, &mut want);
                        let path = Vec::from([Segment::AnyDepth, step]);
                        let selected = AzaJsonParser::default().select(Vec::from([path]));
                        let selected = selected.expect("a path");
                        let mut found = Vec::new();
                        let left = selected.for_each_match(text.as_bytes(), |value| {
                            found.push(canonical_of(&value))
                        });
                        assert!(left.is_none(), "{text} is clean");
                        assert_eq!(found, want, "{nth:?} of {text}");
                    }
                }
            }
        }
    }

    /// What the steps of a path lead to, each worked out for every value alone: `None` for `..`.
    fn steps(doc: &Doc, root: usize, path: &[Option<&str>]) -> Vec<usize> {
        // The members and items of each value, a repeated name told by its last member.
        let children = |at: usize| -> Vec<(Option<&[u8]>, usize)> {
            let mut children: Vec<(Option<&[u8]>, usize)> = Vec::new();
            let mut child = at + 1;
            for _ in 0..doc.len(at) {
                let key = (doc.kind(at) == Kind::Object).then(|| doc.bytes(child));
                child += usize::from(key.is_some());
                children.retain(|(own, _)| key.is_none() || *own != key);
                children.push((key, child));
                child = doc.next(child);
            }
            children
        };
        let children = |at| match doc.kind(at) {
            Kind::Object | Kind::Array => children(at),
            _ => Vec::new(),
        };
        let mut nodes = Vec::from([root]);
        for step in path {
            let mut next = Vec::new();
            for &node in &nodes {
                match step {
                    None => next.extend(node..doc.next(node)),
                    Some(name) => next.extend(
                        (children(node).iter())
                            .filter(|(key, _)| *key == Some(name.as_bytes()))
                            .map(|(_, value)| value),
                    ),
                }
            }
            next.sort_unstable();
            next.dedup();
            nodes = next;
        }
        nodes
    }

    /// Objects and lists of three names, three deep: names inside each other, repeated, and as values.
    #[test]
    fn names_below_each_other_are_found_as_one_step_after_the_other_finds_them() {
        fn write(random: &mut u32, depth: usize, text: &mut String) {
            let mut below = |most: u32| {
                *random = random.wrapping_mul(1_103_515_245).wrapping_add(12_345);
                (*random >> 16) % most
            };
            let (kind, len) = (if depth == 0 { 2 } else { below(3) }, below(4));
            let names = [0; 3].map(|_| ["\"a\"", "\"b\"", "\"c\""][below(3) as usize]);
            if kind == 2 {
                text.push_str(["1", "\"a\"", "\"b\"", "[]"][len as usize]);
                return;
            }
            text.push(['{', '['][kind as usize]);
            for (nth, name) in names.iter().take(len as usize).enumerate() {
                text.push_str(if nth > 0 { "," } else { "" });
                if kind == 0 {
                    text.push_str(name);
                    text.push(':');
                }
                write(random, depth - 1, text);
            }
            text.push(['}', ']'][kind as usize]);
        }
        let (a, b, c, deep) = (Some("a"), Some("b"), Some("c"), None);
        let paths: [&[Option<&str>]; 7] = [
            &[deep, a],
            &[deep, a, deep, b],
            &[deep, a, deep, a],
            &[deep, a, deep, a, deep, b],
            &[deep, a, deep, b, c],
            &[a, deep, b, deep, c],
            &[deep, a, b, deep, c, deep, a],
        ];
        let (mut random, mut met, mut repeated) = (7, 0, 0);
        for _ in 0..20_000 {
            let mut text = String::new();
            write(&mut random, 5, &mut text);
            let read = crate::parse(text.as_str()).expect("clean").value;
            let Some(doc) = read.yy_doc() else { continue };
            repeated += usize::from(doc.repeats_key());
            for path in paths {
                let segments: Vec<Segment<'_>> = (path.iter())
                    .map(|step| step.map_or(Segment::AnyDepth, |name| Segment::Key(name.into())))
                    .collect();
                let mut found = Vec::new();
                super::frontier(doc, Doc::ROOT, &segments, &mut |at| found.push(at));
                met += found.len();
                assert_eq!(found, steps(doc, Doc::ROOT, path), "{path:?} in {text}");
            }
        }
        assert!(
            met > 10_000 && repeated > 1_000,
            "{met} found, {repeated} repeat a name"
        );
    }
}
