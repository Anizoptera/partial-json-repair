//! What a call selects and what it skips, compiled once per parser.
//!
//! Paths are lists of segments rather than a string grammar: a key is a string, an index a number,
//! and the two wildcards are their own variants, so a document whose key is literally `*` or
//! `items.name` needs no escaping. Segment matching is exact and typed — the string `"0"` is a key,
//! never index `0`.

use alloc::vec::Vec;

use crate::value::AzaJsonString;

#[cfg(feature = "select")]
mod follow;
mod skip;
#[cfg(feature = "select")]
pub(crate) use follow::{Follow, PathWalk, Paths, key_sign};
pub use skip::AzaJsonSkip;
#[cfg(feature = "select")]
pub(crate) use skip::{Leaves, LeavesMember, Selected};

/// One segment of a selector path.
///
/// The JavaScript API spells the two wildcards as unique symbols so no literal key can collide with
/// them. Rust needs no such trick: a distinct variant IS the guarantee, which is why this is an enum
/// rather than a string grammar with an escape.
#[derive(Clone, Debug, PartialEq, Eq)]
pub enum AzaJsonPathSegment<'a> {
    /// An object member, matched exactly. Never an array index, whatever its digits spell.
    Key(AzaJsonString<'a>),
    /// An array element by position.
    Index(usize),
    /// The array elements from `from` up to, not including, `to`; `None` runs to the end.
    Slice {
        /// The first position named.
        from: usize,
        /// The position after the last one named.
        to: Option<usize>,
    },
    /// A JSON Pointer token: an object member with this key, or the array element whose plain
    /// decimal index it spells (`"0"`, never `"00"`). A pointer does not say which container it
    /// expects, so this is the one segment that matches both. A `skip` path cannot end in one,
    /// since it may name an array element.
    Token(AzaJsonString<'a>),
    /// Exactly one key or index.
    Any,
    /// Zero or more keys or indexes.
    AnyDepth,
    /// An object member whose key contains, starts with or ends with the text: key search without
    /// knowing the exact key. It names only object members, so a `skip` path may end in one.
    KeyPattern(AzaJsonKeyPattern<'a>),
    /// Only as a path's LAST segment: the matched scalar's text must pass this test, so search finds
    /// values, not only keys. Strings test their decoded text; numbers, booleans and null their
    /// JavaScript spelling (`String(value)`, so both packages read the same text). A tested path never
    /// matches a container or an unfinished scalar: a prefix shown before the test can decide could
    /// fail it later, a value that looks right and is not.
    ValueTest(AzaJsonValueTest<'a>),
}

/// How a `ValueTest` segment tests a scalar's text.
#[derive(Clone, Debug, PartialEq, Eq)]
pub enum AzaJsonValueTest<'a> {
    /// The text is exactly this.
    Equals(AzaJsonString<'a>),
    /// The text contains this.
    Contains(AzaJsonString<'a>),
    /// The text starts with this.
    Prefix(AzaJsonString<'a>),
    /// The text ends with this.
    Suffix(AzaJsonString<'a>),
}

impl AzaJsonValueTest<'_> {
    /// Whether the scalar passes; containers and exact-digit numbers carry no text and never pass,
    /// as in TypeScript, which tests only strings, doubles, booleans and null.
    pub(crate) fn passes(&self, value: &crate::AzaJson<'_>) -> bool {
        let mut spelled = alloc::string::String::new();
        let text: &[u8] = match value {
            crate::AzaJson::String(text) => text.bytes(),
            crate::AzaJson::Number(crate::AzaJsonNumber::Double(n)) => {
                if n.is_nan() {
                    spelled.push_str("NaN");
                } else if n.is_infinite() {
                    spelled.push_str(if *n > 0.0 { "Infinity" } else { "-Infinity" });
                } else {
                    crate::canonical::write_f64(*n, &mut spelled);
                }
                spelled.as_bytes()
            }
            crate::AzaJson::Bool(true) => b"true",
            crate::AzaJson::Bool(false) => b"false",
            crate::AzaJson::Null => b"null",
            _ => return false,
        };
        self.text_passes(text)
    }

    /// The test itself, on the scalar's text (a string's own bytes, `true`/`false`/`null`, a
    /// number's canonical spelling): routes that hold that text test it here directly.
    pub(crate) fn text_passes(&self, text: &[u8]) -> bool {
        match self {
            Self::Equals(want) => text == want.bytes(),
            Self::Contains(want) => {
                let want = want.bytes();
                want.is_empty() || text.windows(want.len()).any(|window| window == want)
            }
            Self::Prefix(want) => text.starts_with(want.bytes()),
            Self::Suffix(want) => text.ends_with(want.bytes()),
        }
    }
}

/// What a value test reads from a node (`Selection::passing_input`).
#[cfg(feature = "select")]
pub(crate) enum Tested<'v> {
    /// The scalar's text as the test reads it.
    Text(&'v [u8]),
    /// A value whose text the test derives (a number's canonical spelling).
    Value(crate::AzaJson<'v>),
    /// A container: never a value test's match.
    Nothing,
}

/// How a `KeyPattern` segment tests a key. Data, not a closure, so a path stays `Clone + PartialEq`
/// and crosses the same wire as every other segment.
#[derive(Clone, Debug, PartialEq, Eq)]
pub enum AzaJsonKeyPattern<'a> {
    /// The key contains this text.
    Contains(AzaJsonString<'a>),
    /// The key starts with this text.
    Prefix(AzaJsonString<'a>),
    /// The key ends with this text.
    Suffix(AzaJsonString<'a>),
}

impl AzaJsonKeyPattern<'_> {
    /// Compares stored WTF-8 bytes directly. A valid UTF-8 pattern cannot match inside a lone
    /// surrogate's three bytes (UTF-8 never spells `ED A0..BF`), so no decode pass is needed. The one
    /// difference from TypeScript's UTF-16 test: a pattern holding a lone surrogate never matches half
    /// of a paired character here.
    #[inline]
    pub(crate) fn matches(&self, key: &[u8]) -> bool {
        match self {
            Self::Contains(text) => {
                let text = text.bytes();
                text.is_empty() || key.windows(text.len()).any(|window| window == text)
            }
            // The first byte rejects most keys inline; `starts_with` alone is a `memcmp` call per
            // key (about a thirtieth of `key-prefix:ladder/1024` in `calltrace.ts`).
            Self::Prefix(text) => {
                let text = text.bytes();
                text.first().is_none_or(|first| key.first() == Some(first)) && key.starts_with(text)
            }
            Self::Suffix(text) => key.ends_with(text.bytes()),
        }
    }
}

/// One `select` or `skip` entry: the segments from the root down, `[]` being the root itself.
pub type AzaJsonSelectorPath<'a> = Vec<AzaJsonPathSegment<'a>>;

/// Which option was unusable, and why. Mirrors the JavaScript `invalid-options` failure so a caller
/// reading either implementation is told the same thing.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct AzaJsonSelectorFailure {
    /// Which of the two options held the unusable path.
    pub field: AzaJsonSelectorField,
    /// What was wrong with it.
    pub reason: AzaJsonSelectorReason,
}

/// The option a failure came from. Named rather than a boolean so a message can quote it.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum AzaJsonSelectorField {
    /// `select` — what to keep.
    Select,
    /// `skip` — what to remove.
    Skip,
    /// `fragments` — eager scalar delivery.
    Fragments,
}

impl AzaJsonSelectorField {
    /// The name a report spells, matching the reference's `field` exactly — the corpus compares
    /// these as strings, so a different spelling IS a different answer.
    #[must_use]
    pub const fn as_str(self) -> &'static str {
        match self {
            Self::Select => "select",
            Self::Skip => "skip",
            Self::Fragments => "fragments",
        }
    }
}

/// Why a path was refused.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum AzaJsonSelectorReason {
    /// A path or a segment was not one of the four segment kinds.
    Selector,
    /// A `skip` path did not end in a key.
    SkipTail,
    /// Root acceptance cannot be known before fragment delivery begins.
    RootFilter,
}

impl AzaJsonSelectorReason {
    /// The name a report spells. See [`AzaJsonSelectorField::as_str`].
    #[must_use]
    pub const fn as_str(self) -> &'static str {
        match self {
            Self::Selector => "selector",
            Self::SkipTail => "skip-tail",
            Self::RootFilter => "root-filter",
        }
    }
}

/// Paths with consecutive `AnyDepth` collapsed, and what every read of them needs.
#[derive(Clone, Debug)]
pub(crate) struct Compiled<'a> {
    /// Shared, never copied: calls clone their parser's selection.
    paths: alloc::sync::Arc<[AzaJsonSelectorPath<'a>]>,
    /// Per path: the one concrete path it names when every segment is a key or an index, shared
    /// by all its matches (`AzaJsonMatchPath`); `None` when the input decides the steps.
    concrete: alloc::sync::Arc<[Option<ConcretePath>]>,
    /// Per path, the value test moved off its end; `None` when no path has one, so untested
    /// selections skip every check.
    tests: Option<alloc::sync::Arc<[Option<AzaJsonValueTest<'a>>]>>,
    /// The paths as a walk follows them, built once here and shared, so no read rebuilds it.
    #[cfg(feature = "select")]
    pub(crate) followed: Paths,
    /// The search reader's label table when every path is `..key` (`AnyDepth`), built once
    /// here: built per read it cost `search-rare:ladder/1024` 7% (`insn.ts`).
    #[cfg(feature = "select")]
    any_depth: Option<alloc::sync::Arc<AnyDepth>>,
}

/// What the search needs of a selection whose every path is `..key` with a UTF-8 key: each distinct
/// label's bytes with the selector ids of its value.
#[cfg(feature = "select")]
#[derive(Debug)]
pub(crate) struct AnyDepth {
    pub(crate) labels: Vec<(Vec<u8>, AzaJsonSelectorIds)>,
}

#[cfg(feature = "select")]
fn any_depth(paths: &[AzaJsonSelectorPath<'_>], bits: &BitSelector) -> Option<AnyDepth> {
    let labels: Vec<&[u8]> = paths
        .iter()
        .map(|path| match &path[..] {
            [AzaJsonPathSegment::AnyDepth, AzaJsonPathSegment::Key(key)] => {
                key.as_str().map(str::as_bytes)
            }
            _ => None,
        })
        .collect::<Option<_>>()?;
    let mut table: Vec<(Vec<u8>, AzaJsonSelectorIds)> = Vec::new();
    for &label in &labels {
        if table.iter().all(|(known, _)| known[..] != *label) {
            // Every label is UTF-8 here (`as_str`); one whose value no selector finishes on
            // never matches.
            if let Ok(text) = partial_json_repair_kernels::utf8_checked(label) {
                let state = bits.child_key(bits.root(), text.as_bytes());
                if bits.done(state) {
                    table.push((label.to_vec(), bits.hits(state)));
                }
            }
        }
    }
    Some(AnyDepth { labels: table })
}

type ConcretePath = alloc::sync::Arc<[crate::report::AzaJsonPathStep<'static>]>;

/// The steps a key-and-index path names, or `None` for wildcards and pointer tokens (a token is a
/// key or an index depending on the container the input holds there).
#[cfg(feature = "select")]
fn concrete_of(path: &[AzaJsonPathSegment<'_>]) -> Option<ConcretePath> {
    path.iter()
        .map(|segment| match segment {
            AzaJsonPathSegment::Key(key) => Some(crate::report::AzaJsonPathStep::Key(
                key.clone().into_owned(),
            )),
            AzaJsonPathSegment::Index(index) => Some(crate::report::AzaJsonPathStep::Index(*index)),
            _ => None,
        })
        .collect()
}

impl<'a> Compiled<'a> {
    /// Validates and normalises one path list.
    ///
    /// A `skip` path must end in a key: a wildcard or index tail could name an array element, and
    /// removing one would shift every later index, which the contract refuses to do silently. `[]`
    /// cannot be skipped for the same reason it cannot be a member — it is the root.
    #[cfg(feature = "select")]
    pub fn compile(
        field: AzaJsonSelectorField,
        paths: impl IntoIterator<Item = AzaJsonSelectorPath<'a>>,
    ) -> Result<Self, AzaJsonSelectorFailure> {
        let mut out: Vec<AzaJsonSelectorPath<'a>> = Vec::new();
        let mut tests: Vec<Option<AzaJsonValueTest<'a>>> = Vec::new();
        for path in paths {
            let mut segments: AzaJsonSelectorPath<'a> = Vec::with_capacity(path.len());
            let mut test = None;
            for segment in path {
                // A value test ends a path: nothing follows a scalar, and `skip` removes by key.
                if test.is_some() {
                    return Err(AzaJsonSelectorFailure {
                        field,
                        reason: AzaJsonSelectorReason::Selector,
                    });
                }
                if let AzaJsonPathSegment::ValueTest(value) = segment {
                    if field == AzaJsonSelectorField::Skip {
                        return Err(AzaJsonSelectorFailure {
                            field,
                            reason: AzaJsonSelectorReason::SkipTail,
                        });
                    }
                    test = Some(value);
                    continue;
                }
                // A run of `AnyDepth` matches exactly what one does, and each extra copy is a state
                // per level for the rest of the scan.
                if segment == AzaJsonPathSegment::AnyDepth
                    && segments.last() == Some(&AzaJsonPathSegment::AnyDepth)
                {
                    continue;
                }
                segments.push(segment);
            }
            if field == AzaJsonSelectorField::Skip
                && !matches!(
                    segments.last(),
                    Some(AzaJsonPathSegment::Key(_) | AzaJsonPathSegment::KeyPattern(_))
                )
            {
                return Err(AzaJsonSelectorFailure {
                    field,
                    reason: AzaJsonSelectorReason::SkipTail,
                });
            }
            out.push(segments);
            tests.push(test);
        }
        #[cfg(feature = "select")]
        let followed = Paths::of(&out);
        // Whether some path has a value test, moved off its end above.
        #[cfg(feature = "select")]
        let tested = tests.iter().any(Option::is_some);
        #[cfg(feature = "select")]
        // A label hit cannot decide a value test. Leave tested paths to a walk that
        // inspects the value before it commits a match, including an early stop.
        let any_depth = followed
            .bits()
            .filter(|_| !tested)
            .and_then(|bits| any_depth(&out, bits))
            .map(alloc::sync::Arc::new);
        Ok(Self {
            #[cfg(feature = "select")]
            followed,
            #[cfg(feature = "select")]
            any_depth,
            tests: tested.then(|| tests.into()),
            concrete: out.iter().map(|path| concrete_of(path)).collect(),
            paths: out.into(),
        })
    }

    /// How many paths were compiled — the denominator of the unmatched-selector tally.
    #[cfg(feature = "select")]
    #[must_use]
    pub fn len(&self) -> usize {
        self.paths.len()
    }
}

/// What a node is called by its parent: an object key or an array index.
#[derive(Clone, Copy, Debug)]
pub(crate) enum Label<'key, 'source> {
    /// An object member's lossless key.
    Key(&'key AzaJsonString<'source>),
    /// An array element's position.
    Index(usize),
}

impl AzaJsonPathSegment<'_> {
    /// Whether this segment names `label`. Typed, so the key `"0"` never matches index `0`.
    fn matches(&self, label: Label<'_, '_>) -> bool {
        match (self, label) {
            (Self::Any, _) => true,
            (_, Label::Key(name)) => self.matches_key(name.bytes()),
            (Self::Index(i), Label::Index(at)) => *i == at,
            (Self::Slice { from, to }, Label::Index(at)) => {
                *from <= at && to.is_none_or(|to| at < to)
            }
            (Self::Token(token), Label::Index(at)) => {
                token.as_str().and_then(crate::value::pointer_index) == Some(at)
            }
            _ => false,
        }
    }
}

impl AzaJsonPathSegment<'_> {
    /// Whether this segment names the object key spelled by `key` (stored WTF-8 or UTF-8 bytes;
    /// string equality is byte equality). Takes bytes so a walk over a tree's `&str` keys tests
    /// each key without building a string per key.
    #[inline]
    fn matches_key(&self, key: &[u8]) -> bool {
        match self {
            Self::Any => true,
            Self::Key(name) | Self::Token(name) => name.bytes() == key,
            Self::KeyPattern(pattern) => pattern.matches(key),
            _ => false,
        }
    }
}

impl AzaJsonPathSegment<'static> {
    /// The selector path an RFC 6901 JSON Pointer names (`"/a/0"`, `""` for the root), for
    /// `select` over raw input; `None` when a non-empty pointer lacks its leading `/`. Reads the
    /// same value `AzaJson::pointer` reads on a parsed one.
    #[must_use]
    pub fn pointer(pointer: &str) -> Option<AzaJsonSelectorPath<'static>> {
        Some(
            crate::value::pointer_tokens(pointer)?
                .map(|token| Self::Token(AzaJsonString::from(token.into_owned())))
                .collect(),
        )
    }
}

/// Whether a path is complete once its first `at` segments are matched.
#[cfg(feature = "select")]
fn terminal(path: &[AzaJsonPathSegment<'_>], at: usize) -> bool {
    at >= path.len() || (at + 1 == path.len() && path[at] == AzaJsonPathSegment::AnyDepth)
}

/// Indexes of the selectors that named one node, ascending, read as a slice.
///
/// One index lives inline, more on the heap (one inline slot keeps the set the size of a `Vec`). Why not `Vec<usize>`: every matched node
/// carries this set from placement to the caller's match, and nearly every call names a node with
/// one or two selectors, so a `Vec` was one or two heap allocations per match on the shortest reads
/// (a stopped first-key read made two of its five).
#[derive(Clone, Default)]
pub struct AzaJsonSelectorIds(Ids);

#[derive(Clone)]
enum Ids {
    Inline(u8, [usize; 1]),
    Heap(Vec<usize>),
}

impl Default for Ids {
    fn default() -> Self {
        Self::Inline(0, [0; 1])
    }
}

impl AzaJsonSelectorIds {
    /// Appends an index; callers push in ascending order, so the set stays sorted.
    pub(crate) fn push(&mut self, id: usize) {
        match &mut self.0 {
            Ids::Inline(len, ids) if usize::from(*len) < ids.len() => {
                ids[usize::from(*len)] = id;
                *len += 1;
            }
            Ids::Inline(_, ids) => {
                let mut heap = Vec::with_capacity(ids.len() * 2);
                heap.extend_from_slice(ids);
                heap.push(id);
                self.0 = Ids::Heap(heap);
            }
            Ids::Heap(heap) => heap.push(id),
        }
    }

    /// One tag compare, not a slice built through `Deref`: the builder asks this several times
    /// per placed node. A heap set is never empty, since only `push` makes one.
    #[must_use]
    pub fn is_empty(&self) -> bool {
        matches!(self.0, Ids::Inline(0, _))
    }
}

impl core::ops::Deref for AzaJsonSelectorIds {
    type Target = [usize];
    fn deref(&self) -> &[usize] {
        match &self.0 {
            Ids::Inline(len, ids) => &ids[..usize::from(*len)],
            Ids::Heap(heap) => heap,
        }
    }
}

impl FromIterator<usize> for AzaJsonSelectorIds {
    fn from_iter<I: IntoIterator<Item = usize>>(iter: I) -> Self {
        // Most placed nodes are no hit: answer the empty set before any push is set up (measured
        // on a 64 KB path read, where pushing through an empty loop cost about 0.5% more).
        let mut iter = iter.into_iter();
        let mut ids = Self::default();
        let Some(first) = iter.next() else {
            return ids;
        };
        ids.push(first);
        iter.for_each(|id| ids.push(id));
        ids
    }
}

impl core::fmt::Debug for AzaJsonSelectorIds {
    fn fmt(&self, f: &mut core::fmt::Formatter<'_>) -> core::fmt::Result {
        f.debug_list().entries(self.iter()).finish()
    }
}

impl PartialEq for AzaJsonSelectorIds {
    fn eq(&self, other: &Self) -> bool {
        **self == **other
    }
}

impl Eq for AzaJsonSelectorIds {}

impl<const N: usize> PartialEq<[usize; N]> for AzaJsonSelectorIds {
    fn eq(&self, other: &[usize; N]) -> bool {
        **self == other[..]
    }
}

impl PartialEq<Vec<usize>> for AzaJsonSelectorIds {
    fn eq(&self, other: &Vec<usize>) -> bool {
        **self == other[..]
    }
}

impl<'s> IntoIterator for &'s AzaJsonSelectorIds {
    type Item = &'s usize;
    type IntoIter = core::slice::Iter<'s, usize>;
    fn into_iter(self) -> Self::IntoIter {
        self.iter()
    }
}

/// What a call selects and what it skips.
///
/// `select` absent means everything is wanted except what `skip` removes; `select` present means
/// nothing is wanted except what it names, `skip` still winning where the two overlap.
#[derive(Clone, Debug)]
pub(crate) struct Selection<'a> {
    select: Option<Compiled<'a>>,
    skip: Option<Compiled<'a>>,
    /// How many `select` paths there are, for the tally of the ones that never matched.
    pub selectors: usize,
    /// Stop reading once every `select` path has a completed match
    /// (`AzaJsonSelectedParser::stop_after_matches`).
    pub stop_when_matched: bool,
}

impl<'a> Selection<'a> {
    #[cfg(feature = "select")]
    #[must_use]
    pub fn new(select: Option<Compiled<'a>>, skip: Option<Compiled<'a>>) -> Self {
        Self {
            selectors: select.as_ref().map_or(0, Compiled::len),
            stop_when_matched: false,
            select,
            skip,
        }
    }

    /// One untested path whose key and index steps the raw reader understands.
    /// A trailing test lives outside the path, so segment kinds alone cannot decide. What is skipped
    /// is for the caller to ask of the value found.
    #[cfg(feature = "select")]
    pub(crate) fn single_plain_path(&self) -> Option<&[AzaJsonPathSegment<'a>]> {
        if self.tested() {
            return None;
        }
        let [path] = &*self.select.as_ref()?.paths else {
            return None;
        };
        path.iter()
            .all(|step| match step {
                AzaJsonPathSegment::Key(key) => key.as_str().is_some(),
                AzaJsonPathSegment::Index(_) => true,
                _ => false,
            })
            .then_some(path.as_slice())
    }

    /// Every `select` path, where nothing is skipped, no value is tested and every key is text.
    #[cfg(feature = "select")]
    pub(crate) fn untested_paths(&self) -> Option<&[AzaJsonSelectorPath<'a>]> {
        if self.skip.is_some() || self.tested() {
            return None;
        }
        let paths = &self.select.as_ref()?.paths;
        paths
            .iter()
            .flatten()
            .all(|step| !matches!(step, AzaJsonPathSegment::Key(key) if key.as_str().is_none()))
            .then_some(&**paths)
    }

    /// The one `select` path when it is the only one, nothing is skipped, and every segment is a
    /// text key, an index, `*` or `..`: the shapes the yy frontier walk (`yy_fan::frontier`)
    /// answers. Key patterns and value tests go to the automaton walk (`yy_fan::each_query`).
    #[cfg(feature = "select")]
    pub(crate) fn single_walk_path(&self) -> Option<&[AzaJsonPathSegment<'a>]> {
        self.skip.is_none().then(|| self.walk_path()).flatten()
    }

    /// The same for a value that what is skipped was taken out of.
    #[cfg(feature = "select")]
    pub(crate) fn walk_path(&self) -> Option<&[AzaJsonPathSegment<'a>]> {
        // A value test is moved off the path at compile, so the path alone looks untested.
        if self.tested() {
            return None;
        }
        let [path] = &*self.select.as_ref()?.paths else {
            return None;
        };
        path.iter()
            .all(|s| match s {
                AzaJsonPathSegment::Key(key) => key.as_str().is_some(),
                AzaJsonPathSegment::Index(_)
                | AzaJsonPathSegment::Any
                | AzaJsonPathSegment::AnyDepth => true,
                _ => false,
            })
            .then_some(path.as_slice())
    }

    /// The one `select` path when it is the only one, nothing is skipped, and every segment is a
    /// text key, an index, `*` or a key pattern (a value test, moved off the end at compile, is
    /// allowed): the selections a direct tree walk answers with the test inlined per step
    /// (`yy_fan::each_hit`), the loop sonic-rs callers write by hand.
    #[cfg(feature = "select")]
    pub(crate) fn single_fan_path(&self) -> Option<&[AzaJsonPathSegment<'a>]> {
        self.skip.is_none().then(|| self.fan_path()).flatten()
    }

    /// The same for a value that what is skipped was taken out of.
    #[cfg(feature = "select")]
    pub(crate) fn fan_path(&self) -> Option<&[AzaJsonPathSegment<'a>]> {
        let [path] = &*self.select.as_ref()?.paths else {
            return None;
        };
        path.iter()
            .all(|s| match s {
                AzaJsonPathSegment::Key(key) => key.as_str().is_some(),
                AzaJsonPathSegment::Index(_)
                | AzaJsonPathSegment::Slice { .. }
                | AzaJsonPathSegment::Any
                | AzaJsonPathSegment::KeyPattern(_) => true,
                _ => false,
            })
            .then_some(path.as_slice())
    }

    /// The value test moved off the end of the one `select` path (`single_fan_path`), if any.
    #[cfg(feature = "select")]
    pub(crate) fn single_test(&self) -> Option<&AzaJsonValueTest<'a>> {
        self.select.as_ref()?.tests.as_ref()?.first()?.as_ref()
    }

    /// Whether any `select` path ends in a value test.
    #[cfg(feature = "select")]
    pub(crate) fn tested(&self) -> bool {
        self.select.as_ref().is_some_and(|s| s.tests.is_some())
    }

    /// Drops hits of paths with a value test: a container, a scalar still growing, or a view of an
    /// unfinished string is never their match.
    pub(crate) fn untested(&self, hits: &mut AzaJsonSelectorIds) {
        self.retain(hits, || (), |test, ()| test.is_none());
    }

    /// [`Self::passing`] for a route that hands over the scalar's text where it holds it: the document
    /// walk passes a string's bytes and the spellings of booleans and null straight from the tree
    /// node, so no value is built for them. A number still comes as a value, since the test
    /// compares its canonical spelling, which only the number's own reading defines.
    #[cfg(feature = "select")]
    pub(crate) fn passing_input<'v>(
        &self,
        hits: &mut AzaJsonSelectorIds,
        input: impl FnOnce() -> Tested<'v>,
    ) {
        self.retain(hits, input, |test, input| {
            test.is_none_or(|test| match input {
                Tested::Text(text) => test.text_passes(text),
                Tested::Value(value) => test.passes(value),
                Tested::Nothing => false,
            })
        });
    }

    /// The one filter both use: a selection with no value test (nearly all) returns at the first
    /// check, and `input` is computed only when some hit is tested.
    fn retain<T>(
        &self,
        hits: &mut AzaJsonSelectorIds,
        input: impl FnOnce() -> T,
        keep: impl Fn(Option<&AzaJsonValueTest<'a>>, &T) -> bool,
    ) {
        if let Some(tests) = self.select.as_ref().and_then(|s| s.tests.as_ref())
            && hits.iter().any(|&hit| tests[hit].is_some())
        {
            let input = input();
            *hits = hits
                .iter()
                .copied()
                .filter(|&hit| keep(tests[hit].as_ref(), &input))
                .collect();
        }
    }

    /// Whether some selector names keys and indexes only ([`Self::concrete_path`]).
    pub(crate) fn names_a_place(&self) -> bool {
        let select = self.select.as_ref();
        select.is_some_and(|select| select.concrete.iter().any(Option::is_some))
    }

    /// The shared concrete path of a node `hits` named, when one of those selectors names keys and
    /// indexes only: a node has one concrete path, so any such selector's steps are it.
    pub(crate) fn concrete_path(&self, hits: &[usize]) -> Option<ConcretePath> {
        let select = self.select.as_ref()?;
        hits.iter()
            .find_map(|&hit| select.concrete.get(hit).cloned().flatten())
    }
}

/// The children of a container a [`BitSelector`] state can step into ([`BitSelector::pick`]).
// Read only by the document walk (`yy_fan::each_query`), which `std` compiles.
#[cfg(feature = "select")]
#[derive(Clone, Copy, PartialEq, Eq, Debug)]
pub(crate) enum Pick<'s> {
    /// Each child must be tested.
    All,
    /// No child.
    Nothing,
    /// Only members with this exact key (UTF-8 bytes).
    Key(&'s [u8]),
    /// Only the element at this index.
    Index(usize),
}

/// The `select` automaton as one bit-parallel NFA (shift-and over Glushkov positions), for walks
/// that ask it once per key or index.
///
/// Every path's positions are packed into one `u64` (bit `i` set = "the first `i` segments are
/// matched", one bit past each path's end for "matched whole"), so a step is a few word operations
/// plus one label test per segment, the state per open container is one `u64`, and nothing is
/// allocated. `..` consumes the label and stays, or consumes nothing so the next segment takes the
/// label (`i + 2`); a trailing `..` is terminal. Selections needing more than 64 positions are
/// followed by `follow.rs`.
#[cfg(feature = "select")]
#[derive(Debug)]
pub(crate) struct BitSelector {
    /// First bit of each path, in path order; the last entry is the total.
    offsets: Vec<u32>,
    /// Positions holding `..`.
    any_depth: u64,
    /// Positions after which a path is complete: its end, or a trailing `..`.
    terminal: u64,
    /// Positions holding a segment, so the state can still consume a label.
    continuing: u64,
    /// The root's state: every path at position 0.
    start: u64,
    /// Positions holding `*` (any label).
    any: u64,
    /// Positions holding a fixed key (`Key`, `Token`): a step through one (direct, or `..`'s jump)
    /// into a member a later repeat replaces names nothing under Keep (`Selection::past_repeats`).
    fixed: u64,
    /// Positions holding an exact UTF-8 key, as (range in `key_bytes`, position bit): a key label
    /// is tested by a byte compare, with no string built per key. The keys are copied once so the
    /// selector borrows nothing: a stream keeps it between feeds beside the selection it came from.
    keys: Vec<(u32, u32, u64)>,
    key_bytes: Vec<u8>,
    /// Positions holding an exact index.
    indexes: Vec<(usize, u64)>,
    /// Positions whose test needs the general `matches` (key patterns, pointer tokens, keys that
    /// are not UTF-8): rare, so a key reaching them builds its string once.
    general: Vec<(AzaJsonPathSegment<'static>, u64)>,
}

#[cfg(feature = "select")]
impl BitSelector {
    /// The state of the child reached from a container in state `state` by `label`.
    pub(crate) fn child(&self, state: u64, label: Label<'_, '_>) -> u64 {
        Self::advance(state, self.step(label), self.any_depth)
    }

    /// The positions whose segment names `label`.
    #[inline(always)]
    fn step(&self, label: Label<'_, '_>) -> u64 {
        let mut step = self.any;
        for (segment, bit) in &self.general {
            let bit = *bit;
            if segment.matches(label) {
                step |= bit;
            }
        }
        match label {
            Label::Key(key) => {
                for &(from, to, bit) in &self.keys {
                    if &self.key_bytes[from as usize..to as usize] == key.bytes() {
                        step |= bit;
                    }
                }
            }
            Label::Index(at) => {
                for &(index, bit) in &self.indexes {
                    if index == at {
                        step |= bit;
                    }
                }
            }
        }
        step
    }

    /// The child state for a key given as its bytes, a lone surrogate among them as WTF-8: the walks' per-key call, which tests
    /// every segment on the bytes and builds no string (`AzaJsonPathSegment::matches_key`).
    pub(crate) fn child_key(&self, state: u64, key: &[u8]) -> u64 {
        let mut step = self.any;
        for &(from, to, bit) in &self.keys {
            // Length, then an inline byte loop: keys are short, and a slice `==` called `memcmp`
            // per member (530 of about 5k instructions the skip walk spends on `skip-frequent:ladder/1024`).
            let want = &self.key_bytes[from as usize..to as usize];
            if want.len() == key.len() && want.iter().zip(key).all(|(a, b)| a == b) {
                step |= bit;
            }
        }
        for (segment, bit) in &self.general {
            if segment.matches_key(key) {
                step |= *bit;
            }
        }
        Self::advance(state, step, self.any_depth)
    }

    /// One NFA step: `..` stays on any label; a segment at `i` naming the label moves to `i + 1`;
    /// `..` at `i` whose next segment names the label moves to `i + 2`.
    const fn advance(state: u64, step: u64, any_depth: u64) -> u64 {
        let stay = state & any_depth;
        stay | ((state & step & !any_depth) << 1) | ((stay & (step >> 1)) << 2)
    }

    /// Whether a member reached from `state` can need the repeat check: some position can step
    /// through a fixed key, directly or by `..`'s jump to the position after it.
    pub(crate) const fn steps_fixed(&self, state: u64) -> bool {
        (state | ((state & self.any_depth) << 1)) & self.fixed != 0
    }

    /// The state of a member a later repeat of its key replaces: the child step with every
    /// fixed-key label test removed, so only enumerating positions (`*`, patterns, `..` staying)
    /// carry on (`Selection::past_repeats` holds the rule).
    pub(crate) fn child_superseded(&self, state: u64, label: Label<'_, '_>) -> u64 {
        Self::advance(state, self.step(label) & !self.fixed, self.any_depth)
    }

    /// The state of every item of a list in `state`, where no position asks which item it is.
    pub(crate) fn items(&self, state: u64) -> Option<u64> {
        let general = self.general.iter().map(|(_, bit)| bit);
        let asks = general.chain(self.indexes.iter().map(|(_, bit)| bit));
        // A `..` also steps through the position after it.
        let stands = state | ((state & self.any_depth) << 1);
        (stands & asks.fold(0, |bits, bit| bits | bit) == 0)
            .then(|| self.child(state, Label::Index(0)))
    }

    /// See [`Follow::unspelled`].
    pub(crate) fn unspelled(&self, state: u64) -> Option<(u64, u64)> {
        // An empty key has no first byte of its own.
        if !self.general.is_empty() || self.keys.iter().any(|&(from, to, _)| from == to) {
            return None;
        }
        let sign = |signs: u64, &(from, to, _): &(u32, u32, u64)| {
            signs | 1 << key_sign(u64::from(to - from), self.key_bytes[from as usize])
        };
        let signs = self.keys.iter().fold(0, sign);
        Some((signs, Self::advance(state, self.any, self.any_depth)))
    }

    /// Whether some selector names a node in `state`: one word test, so `hits` builds its id set
    /// only for an actual match.
    pub(crate) const fn done(&self, state: u64) -> bool {
        state & self.terminal != 0
    }

    /// The root's state.
    pub(crate) const fn root(&self) -> u64 {
        self.start
    }

    /// Which children of a container in `state` any position can step into, when that is decided
    /// without testing each label: a tree walk then looks the one key or index up directly (the
    /// rival walks' `member("name")`) instead of stepping the automaton on every member.
    /// `All` whenever `*`, `..` or a general segment (pattern, pointer token) is live.
    pub(crate) fn pick(&self, state: u64, object: bool) -> Pick<'_> {
        let general = self.general.iter().fold(0, |bits, (_, bit)| bits | bit);
        if state & (self.any | self.any_depth | general) != 0 {
            return Pick::All;
        }
        let mut found = Pick::Nothing;
        if object {
            for &(from, to, bit) in &self.keys {
                if state & bit == 0 {
                    continue;
                }
                let key = &self.key_bytes[from as usize..to as usize];
                match found {
                    Pick::Nothing => found = Pick::Key(key),
                    Pick::Key(seen) if seen == key => {}
                    _ => return Pick::All,
                }
            }
        } else {
            for &(index, bit) in &self.indexes {
                if state & bit == 0 {
                    continue;
                }
                match found {
                    Pick::Nothing => found = Pick::Index(index),
                    Pick::Index(seen) if seen == index => {}
                    _ => return Pick::All,
                }
            }
        }
        found
    }

    /// The selectors naming a node in `state`, ascending.
    pub(crate) fn hits(&self, state: u64) -> AzaJsonSelectorIds {
        let mut ids = AzaJsonSelectorIds::default();
        let done = state & self.terminal;
        if done != 0 {
            for (p, window) in self.offsets.windows(2).enumerate() {
                let width = window[1] - window[0];
                let mask = (u64::MAX >> (64 - width)) << window[0];
                if done & mask != 0 {
                    ids.push(p);
                }
            }
        }
        ids
    }

    /// Whether no selector can match this node or anything beneath it (`Placement::dead`).
    pub(crate) const fn dead(&self, state: u64) -> bool {
        state & (self.terminal | self.continuing) == 0
    }
}

impl<'a> Selection<'a> {
    /// The labels of a selection whose every path is `..key`, else `None`; a label no selector
    /// finishes on is left out, since it never matches.
    #[cfg(feature = "select")]
    pub(crate) fn any_depth_labels(&self) -> Option<impl Iterator<Item = &[u8]>> {
        let table = self.select.as_ref()?.any_depth.as_deref()?;
        Some(table.labels.iter().map(|(label, _)| &label[..]))
    }

    /// The key every `select` path ends in; `None` when one ends in something else.
    #[cfg(feature = "select")]
    pub(crate) fn last_keys(&self) -> Option<Vec<&[u8]>> {
        let paths = self.select.as_ref()?.paths.iter();
        paths
            .map(|path| match path.last()? {
                AzaJsonPathSegment::Key(key) => key.as_str().map(str::as_bytes),
                _ => None,
            })
            .collect()
    }

    /// Whether some `select` path fans out (`*` or a key pattern) and none searches at any depth:
    /// the shape where a whole strict parse plus a document walk (`yy_fan`) beats the readers
    /// that skip. Fixed paths (keys and indexes only) are read by the walk up to the named members,
    /// and `..key` by the search reader, both far below a whole parse: with a document walk serving them,
    /// `insn.ts` read `path-index` 1.3-2.2x, `search-frequent` 1.7-1.8x, `search-rare` 6-8x and
    /// `select-records` 1.02-1.10x worse (ladder, transcript and JSONL cases). DEPRECATED figures:
    /// they priced the walk WRAPPED per hit (`parse_many` items); `query` hands back the document's
    /// own nodes and serves `..key` too, where the bare walk wins (`parse/selected.rs` `document_walk_serves`).
    #[cfg(feature = "select")]
    pub(crate) fn fans_out(&self) -> bool {
        self.select.as_ref().is_some_and(|select| {
            let paths = &select.paths;
            !paths
                .iter()
                .flatten()
                .any(|s| matches!(s, AzaJsonPathSegment::AnyDepth))
                && paths.iter().flatten().any(|s| {
                    matches!(
                        s,
                        AzaJsonPathSegment::Any
                            | AzaJsonPathSegment::Slice { .. }
                            | AzaJsonPathSegment::KeyPattern(_)
                    )
                })
        })
    }

    /// The label table of a selection whose every path is `..key` with a UTF-8 key (no `skip`),
    /// the shape the walk's search reader serves: its state is the same at every level.
    #[cfg(feature = "select")]
    pub(crate) fn any_depth(&self) -> Option<&alloc::sync::Arc<AnyDepth>> {
        if self.skip.is_some() {
            return None;
        }
        self.select.as_ref()?.any_depth.as_ref()
    }

    /// The bit-parallel form of `select` ([`BitSelector`]), when there is a `select`, no `skip`
    /// and every path fits in 64 positions together.
    #[cfg(feature = "select")]
    pub(crate) fn bits(&self) -> Option<&alloc::sync::Arc<BitSelector>> {
        if self.skip.is_some() {
            return None;
        }
        self.select_bits()
    }

    /// The same selection that also names `paths`, numbered after its own.
    #[cfg(feature = "select")]
    pub(crate) fn beside(&self, paths: impl Iterator<Item = AzaJsonSelectorPath<'static>>) -> Self {
        let Some(own) = &self.select else {
            unreachable!("a selected call names its paths")
        };
        let more = Compiled::compile(AzaJsonSelectorField::Select, paths)
            .unwrap_or_else(|_| unreachable!("a key is a path"));
        if more.paths.is_empty() {
            return self.clone();
        }
        let all: Vec<_> = own.paths.iter().chain(&*more.paths).cloned().collect();
        let compiled = Compiled {
            concrete: own
                .concrete
                .iter()
                .chain(&*more.concrete)
                .cloned()
                .collect(),
            tests: own.tests.as_ref().map(|tests| {
                let none = core::iter::repeat_n(None, more.paths.len());
                tests.iter().cloned().chain(none).collect()
            }),
            followed: Paths::of(&all),
            any_depth: None,
            paths: all.into(),
        };
        let mut both = Self::new(Some(compiled), None);
        both.skip.clone_from(&self.skip);
        both
    }

    /// The paths of `select`, as a walk follows them.
    #[cfg(feature = "select")]
    pub(crate) fn followed(&self) -> Option<&Paths> {
        Some(&self.select.as_ref()?.followed)
    }

    /// [`Self::bits`] for a reader that settles `skip` itself.
    #[cfg(feature = "select")]
    pub(crate) fn select_bits(&self) -> Option<&alloc::sync::Arc<BitSelector>> {
        self.followed()?.bits()
    }
}

/// [`BitSelector`] of `paths`, when every path fits in 64 positions together.
#[cfg(feature = "select")]
fn bit_selector(paths: &[AzaJsonSelectorPath<'_>]) -> Option<BitSelector> {
    {
        let mut offsets = Vec::with_capacity(paths.len() + 1);
        let (mut any_depth, mut ends, mut continuing, mut start) = (0u64, 0u64, 0u64, 0u64);
        let (mut any, mut fixed, mut keys, mut indexes, mut general) =
            (0u64, 0u64, Vec::new(), Vec::new(), Vec::new());
        let mut key_bytes = Vec::new();
        let mut base = 0usize;
        for path in paths {
            if base + path.len() + 1 > 64 {
                return None;
            }
            offsets.push(base as u32);
            start |= 1 << base;
            for (i, segment) in path.iter().enumerate() {
                let bit = 1u64 << (base + i);
                continuing |= bit;
                match segment {
                    AzaJsonPathSegment::AnyDepth => any_depth |= bit,
                    AzaJsonPathSegment::Any => any |= bit,
                    AzaJsonPathSegment::Key(key) if key.as_str().is_some() => {
                        let from = key_bytes.len() as u32;
                        key_bytes.extend_from_slice(key.bytes());
                        keys.push((from, key_bytes.len() as u32, bit));
                    }
                    AzaJsonPathSegment::Index(index) => indexes.push((*index, bit)),
                    _ => general.push((owned_segment(segment), bit)),
                }
                if matches!(
                    segment,
                    AzaJsonPathSegment::Key(_) | AzaJsonPathSegment::Token(_)
                ) {
                    fixed |= bit;
                }
                if terminal(path, i) {
                    ends |= 1 << (base + i);
                }
            }
            ends |= 1 << (base + path.len());
            base += path.len() + 1;
        }
        offsets.push(base as u32);
        Some(BitSelector {
            offsets,
            any_depth,
            terminal: ends,
            continuing,
            start,
            any,
            fixed,
            keys,
            key_bytes,
            indexes,
            general,
        })
    }
}

/// A general segment as the selector keeps it: owned, so the selector borrows nothing.
#[cfg(feature = "select")]
fn owned_segment(segment: &AzaJsonPathSegment<'_>) -> AzaJsonPathSegment<'static> {
    use AzaJsonKeyPattern as P;
    match segment {
        AzaJsonPathSegment::Key(key) => AzaJsonPathSegment::Key(key.clone().into_owned()),
        AzaJsonPathSegment::Token(token) => AzaJsonPathSegment::Token(token.clone().into_owned()),
        AzaJsonPathSegment::Index(at) => AzaJsonPathSegment::Index(*at),
        AzaJsonPathSegment::Slice { from, to } => AzaJsonPathSegment::Slice {
            from: *from,
            to: *to,
        },
        AzaJsonPathSegment::Any => AzaJsonPathSegment::Any,
        AzaJsonPathSegment::AnyDepth => AzaJsonPathSegment::AnyDepth,
        AzaJsonPathSegment::KeyPattern(pattern) => AzaJsonPathSegment::KeyPattern(match pattern {
            P::Contains(text) => P::Contains(text.clone().into_owned()),
            P::Prefix(text) => P::Prefix(text.clone().into_owned()),
            P::Suffix(text) => P::Suffix(text.clone().into_owned()),
        }),
        // A value test only ends a tested path, which the bit selector never serves
        // (`Selection::tested` declines first); it names no label, so it matches nothing here.
        AzaJsonPathSegment::ValueTest(_) => AzaJsonPathSegment::AnyDepth,
    }
}

#[cfg(all(test, feature = "select"))]
mod plain_tests {
    use super::{AzaJsonPathSegment as Seg, AzaJsonSelectorField, Compiled, Label};
    use crate::value::AzaJsonString;
    use alloc::vec::Vec;

    /// How many leading segments of `path` `labels` may match, by the rule itself: `..` takes any
    /// run of labels, none included.
    fn matched(path: &[Seg<'_>], labels: &[Label<'_, '_>]) -> Vec<usize> {
        let skip = |mut at: Vec<usize>| {
            for (i, segment) in path.iter().enumerate() {
                if at.contains(&i) && *segment == Seg::AnyDepth {
                    at.push(i + 1);
                }
            }
            at
        };
        labels.iter().fold(skip(alloc::vec![0]), |at, &label| {
            let step = |i: usize| match path.get(i)? {
                Seg::AnyDepth => Some(i),
                segment => segment.matches(label).then_some(i + 1),
            };
            skip(at.into_iter().filter_map(step).collect())
        })
    }

    /// `BitSelector` names the nodes the rule names (ids, in order), and calls a node dead where
    /// nothing can match any more, on random selections and random depth-first walks.
    #[test]
    fn bit_selector_names_what_the_paths_name() {
        use super::{AzaJsonKeyPattern, Selection};
        let keys: Vec<AzaJsonString<'static>> =
            ["a", "b", "0", "ab"].map(AzaJsonString::from).into();
        let segment = |n: u64| match n % 8 {
            7 => Seg::Slice {
                from: (n / 8 % 2) as usize,
                to: (n / 16).is_multiple_of(2).then_some((n / 32 % 3) as usize),
            },
            0 => Seg::Key(keys[0].clone()),
            1 => Seg::Key(keys[1].clone()),
            2 => Seg::Index((n / 7 % 2) as usize),
            3 => Seg::Token(keys[2].clone()),
            4 => Seg::Any,
            5 => Seg::AnyDepth,
            _ => Seg::KeyPattern(AzaJsonKeyPattern::Prefix("a".into())),
        };
        let mut seed = 0x51_7cc1_b727_220a_u64;
        let mut next = move || {
            seed ^= seed << 13;
            seed ^= seed >> 7;
            seed ^= seed << 17;
            seed
        };
        let mut compared = 0usize;
        for _ in 0..2000 {
            let paths: Vec<Vec<Seg<'static>>> = (0..1 + next() % 3)
                .map(|_| (0..next() % 5).map(|_| segment(next())).collect())
                .collect();
            let Ok(compiled) = Compiled::compile(AzaJsonSelectorField::Select, paths.clone())
            else {
                continue;
            };
            let selection = Selection::new(Some(compiled), None);
            let bits = selection
                .bits()
                .expect("small selections fit in 64 positions");
            let want = |labels: &[Label<'_, '_>]| {
                let at: Vec<_> = paths.iter().map(|path| matched(path, labels)).collect();
                let ends = |(path, at): (&Vec<Seg<'_>>, &Vec<usize>)| {
                    at.iter()
                        .any(|&i| path[i..].iter().all(|s| *s == Seg::AnyDepth))
                };
                let hits: Vec<usize> = (0..paths.len())
                    .filter(|&p| ends((&paths[p], &at[p])))
                    .collect();
                (hits, at.iter().all(Vec::is_empty))
            };
            let mut labels: Vec<Label<'_, '_>> = Vec::new();
            let mut states = alloc::vec![bits.root()];
            assert_eq!(
                (bits.hits(states[0]).to_vec(), bits.dead(states[0])),
                want(&labels)
            );
            for _ in 0..24 {
                let from = (next() as usize) % states.len();
                let n = next();
                let key = &keys[(n % 4) as usize];
                let label = if n % 2 == 0 {
                    Label::Key(key)
                } else {
                    Label::Index((n / 2 % 3) as usize)
                };
                labels.truncate(from);
                labels.push(label);
                let state = bits.child(states[from], label);
                states.truncate(from + 1);
                states.push(state);
                assert_eq!((bits.hits(state).to_vec(), bits.dead(state)), want(&labels));
                compared += 1;
            }
        }
        assert!(compared > 20_000, "compared {compared}");
    }
}
