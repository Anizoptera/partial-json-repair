//! One fanning selection path (`[*].meta.n`, `[*].<prefix n>`, `<prefix k1>`, optionally ending in
//! one value test) answered on a yy document (`crate::yy`): the yy parse, then one forward pass
//! over the preorder values that steps into exactly the children each segment names, as a yyjson
//! caller's `yyjson_arr_foreach` / `yyjson_obj_foreach` loops do. yyjson led every other
//! parse-then-walk on these rows (`key-prefix`, `rs-canada-coord`), and
//! a skipped child here costs one add (`Doc::next`), never a pointer chase.
//!
//! A fixed key takes the last member of that name, `*` and key patterns every child in order.

use crate::stored::Reads;
use crate::yy::{Doc, Kind};
use crate::{AzaJsonPathSegment, AzaJsonValueTest};

/// The member test of one level, decided once when the level opens, never per member: the
/// rival's loop compares a literal inline, and a per-member segment lookup, pattern dispatch and
/// `memcmp` call were the extra our walk paid over it (`calltrace.ts` on `key-prefix`).
#[derive(Clone, Copy)]
pub(crate) enum Keys<'s> {
    All,
    /// A one- or two-byte prefix, compared as one load: the shape the rival's `starts_with("n")`
    /// or `starts_with("k1")` literal compiles to. The general byte loop was about 4% of
    /// `ours-key-wide:wide/4096` samples (`lines.ts`, `fan.rs` prefix loop) and the row's lead gap.
    Prefix1(u8),
    Prefix2([u8; 2]),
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
        match *prefix {
            [] => Self::All,
            [a] => Self::Prefix1(a),
            [a, b] => Self::Prefix2([a, b]),
            _ => Self::Prefix(prefix),
        }
    }

    #[inline(always)]
    pub(crate) fn pass(self, name: &[u8]) -> bool {
        match self {
            Self::All => true,
            Self::Prefix1(a) => name.first() == Some(&a),
            Self::Prefix2(ab) => name.first_chunk::<2>() == Some(&ab),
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
            let want = want.bytes();
            let mut key = at + 1;
            let mut last = None;
            for _ in 0..doc.len(at) {
                if doc.bytes(key) == want {
                    last = Some(key + 1);
                }
                key = doc.next(key + 1);
            }
            last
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
        Kind::Number | Kind::Uint | Kind::Int | Kind::Float => {
            test.passes(&crate::document::view::yy_value(doc, at, reads))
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
                if let Some(open) = level(doc, child, segment) {
                    stack[depth] = (open, next + 1);
                    depth += 1;
                }
                break 'down;
            }
            if let Some(test) = test
                && !passes(doc, child, test, reads)
            {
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
            if top.left == 0 {
                depth -= 1;
                continue;
            }
            top.left -= 1;
            child = if top.object {
                let key = top.next;
                top.next = doc.next(key + 1);
                if !top.keys.pass(doc.bytes(key)) {
                    continue;
                }
                key + 1
            } else {
                let value = top.next;
                top.next = doc.next(value);
                value
            };
            next = *behind;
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
                        None => Tested::Value(crate::document::view::yy_value(doc, at, reads)),
                    },
                    Kind::True => Tested::Text(b"true"),
                    Kind::False => Tested::Text(b"false"),
                    Kind::Null => Tested::Text(b"null"),
                    Kind::Number | Kind::Uint | Kind::Int | Kind::Float => {
                        Tested::Value(crate::document::view::yy_value(doc, at, reads))
                    }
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
                let mut last = None;
                let mut k = first;
                for i in 0..len {
                    if doc.bytes(k) == key {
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
    if len <= crate::document::store::INDEXED {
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
/// order of the input; of a name an object repeats, the last (as `Keep` answers a lookup).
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
    let mut replaced = false;
    for at in root + 1..doc.next(root) {
        if !doc.spells(at, key) {
            continue;
        }
        while around.last().is_some_and(|top| doc.next(top.at) <= at) {
            around.pop();
        }
        if around.is_empty() {
            around.push(Around::of(root));
        }
        while let Some(top) = around.last_mut() {
            let name = usize::from(doc.kind(top.at) == Kind::Object);
            while doc.next(top.child + name) <= at {
                top.child = doc.next(top.child + name);
            }
            if top.child == at && name == 1 {
                if let Some(before) = top.found.replace(out.len()) {
                    out[before] = REPLACED;
                    replaced = true;
                }
                out.push(at + 1);
                break;
            }
            let value = top.child + name;
            if value == at {
                break;
            }
            around.push(Around::of(value));
        }
    }
    if replaced {
        out.retain(|&at| at != REPLACED);
    }
}

/// A container around the place [`members_named`] came to.
pub(crate) struct Around {
    at: usize,
    /// The child reached in it: a member's key, an item.
    child: usize,
    /// Which of the values found is a member of it.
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
    struct Frame {
        end: usize,
        object: bool,
        key_next: bool,
        /// `..` fused with the `Key` after it: this object's latest member value under that key.
        last: Option<usize>,
    }
    let mut nodes: alloc::vec::Vec<usize> = alloc::vec![root];
    let mut next: alloc::vec::Vec<usize> = alloc::vec::Vec::new();
    let mut stack: alloc::vec::Vec<Frame> = alloc::vec::Vec::new();
    let mut deep = 0;
    let mut step = 0;
    while let Some(segment) = path.get(step) {
        step += 1;
        next.clear();
        match segment {
            AzaJsonPathSegment::Key(key) => {
                let key = key.as_str()?.as_bytes();
                for &node in &nodes {
                    if doc.kind(node) != Kind::Object {
                        continue;
                    }
                    let (mut member, mut last) = (node + 1, None);
                    for _ in 0..doc.len(node) {
                        if doc.bytes(member) == key {
                            last = Some(member + 1);
                        }
                        member = doc.next(member + 1);
                    }
                    next.extend(last);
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
                // `..` then `Key(k)` is fused: the `Key` step would keep only values under `k` from
                // a list of every node, so the scan compares each member key instead and lists only
                // those values (`rs-user-mention` spent a third of its row listing every node).
                // `Keep` answers an object's LAST repeat, so a frame holds its latest match and
                // emits it when the frame closes.
                let fused = match path.get(step) {
                    Some(AzaJsonPathSegment::Key(key)) => {
                        step += 1;
                        Some(key.as_str()?.as_bytes())
                    }
                    _ => None,
                };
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
                    stack.clear();
                    let mut at = node;
                    while at < end {
                        while let Some(frame) = stack.last()
                            && at >= frame.end
                        {
                            next.extend(frame.last);
                            stack.pop();
                        }
                        if let Some(frame) = stack.last_mut()
                            && frame.object
                        {
                            // Flips on every child: key, value, key, value.
                            frame.key_next = !frame.key_next;
                            if frame.key_next {
                                if let Some(key) = fused
                                    && doc.bytes(at) == key
                                {
                                    frame.last = Some(at + 1);
                                }
                                at += 1;
                                continue;
                            }
                        }
                        if fused.is_none() {
                            next.push(at);
                        }
                        match doc.kind(at) {
                            Kind::Object | Kind::Array if doc.len(at) > 0 => stack.push(Frame {
                                end: doc.next(at),
                                object: doc.kind(at) == Kind::Object,
                                key_next: false,
                                last: None,
                            }),
                            _ => {}
                        }
                        at += 1;
                    }
                    while let Some(frame) = stack.pop() {
                        next.extend(frame.last);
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
