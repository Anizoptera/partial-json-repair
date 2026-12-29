//! Members the caller leaves out of every value.
//!
//! The paths come with the functions that act on them, and no reader names one of those itself: a
//! program that skips nothing links none of that code, though every reader asks whether it should.

#[cfg(feature = "select")]
use alloc::{sync::Arc, vec::Vec};

#[cfg(feature = "select")]
use super::{
    AzaJsonPathSegment, AzaJsonSelectorFailure, AzaJsonSelectorField, AzaJsonSelectorPath,
    Compiled,
    follow::{Follow, PathWalk, Paths},
};
#[cfg(feature = "select")]
use crate::yy::{Doc, Val, names::json_lacks, recover::Log, roots::RootPlace};

/// The members to leave out ([`AzaJsonParser::skip`](crate::AzaJsonParser::skip)): the paths that lead
/// to them, compiled once however many calls read with them.
///
/// Each path ends in a key: leaving out an item would move every one behind it. A path that does not is
/// told by the first call that reads with it. Paths come with the `select` feature.
///
#[cfg_attr(feature = "select", doc = "```")]
#[cfg_attr(not(feature = "select"), doc = "```ignore")]
/// use partial_json_repair::{AzaJsonParser, AzaJsonPathSegment::Key};
///
/// let parser = AzaJsonParser {
///     skip: [vec![Key("embedding".into())]].into(),
///     ..AzaJsonParser::default()
/// };
/// let read = parser.parse(r#"{"text":"hi","embedding":[0.1,0.2]}"#).unwrap();
/// assert!(read.value.root().get("embedding").is_none());
/// ```
#[derive(Clone, Default)]
pub struct AzaJsonSkip {
    #[cfg(feature = "select")]
    asked: Option<Arc<Skipping>>,
    /// What a selected call names, which its report covers.
    #[cfg(feature = "select")]
    pub(crate) selected: Option<Selected>,
}

impl AzaJsonSkip {
    /// Nothing is left out.
    #[must_use]
    pub const fn new() -> Self {
        Self {
            #[cfg(feature = "select")]
            asked: None,
            #[cfg(feature = "select")]
            selected: None,
        }
    }

    /// Whether nothing is left out.
    #[must_use]
    pub const fn is_empty(&self) -> bool {
        #[cfg(feature = "select")]
        return self.asked.is_none();
        #[cfg(not(feature = "select"))]
        true
    }

    /// The paths of the members left out.
    #[cfg(feature = "select")]
    #[must_use]
    pub fn paths(&self) -> &[AzaJsonSelectorPath<'static>] {
        self.asked.as_ref().map_or(&[], |asked| &asked.paths)
    }

    /// `None`: nothing is left out. An error: a path does not end in a key.
    #[cfg(feature = "select")]
    pub(crate) fn asked(&self) -> Option<Result<Leaves<'_>, AzaJsonSelectorFailure>> {
        let asked = self.asked.as_deref()?;
        Some(match &asked.compiled {
            Ok(compiled) => Ok(Leaves { compiled, asked }),
            Err(failure) => Err(*failure),
        })
    }
}

impl core::fmt::Debug for AzaJsonSkip {
    fn fmt(&self, formatter: &mut core::fmt::Formatter<'_>) -> core::fmt::Result {
        #[cfg(feature = "select")]
        return self.paths().fmt(formatter);
        #[cfg(not(feature = "select"))]
        formatter.write_str("[]")
    }
}

#[cfg(feature = "select")]
impl From<Vec<AzaJsonSelectorPath<'static>>> for AzaJsonSkip {
    fn from(paths: Vec<AzaJsonSelectorPath<'static>>) -> Self {
        let skipping = |paths: Vec<_>| Skipping {
            compiled: Compiled::compile(AzaJsonSelectorField::Skip, paths.iter().cloned()),
            paths,
            drop: drop_left,
            lack: |paths, json| end_nowhere(paths, |key| json_lacks(json, key)),
            holds: |paths, doc, from, open| match paths.walk() {
                PathWalk::Few(paths) => doc.holds_any(&*paths, paths.root(), from, open),
                PathWalk::Many(paths) => doc.holds_any(&*paths, paths.root(), from, open),
            },
            by_member: |paths| LeavesMember {
                paths: paths.walk(),
                leaves: crate::yy::recover::leaves_member,
            },
            place: crate::parse::place_unskipped,
        };
        Self {
            asked: (!paths.is_empty()).then(|| Arc::new(skipping(paths))),
            selected: None,
        }
    }
}

/// Whether `lacks` holds of the key each path ends in.
#[cfg(feature = "select")]
fn end_nowhere(paths: &[AzaJsonSelectorPath<'static>], lacks: impl Fn(&[u8]) -> bool) -> bool {
    paths
        .iter()
        .all(|path| matches!(path.last(), Some(AzaJsonPathSegment::Key(key)) if lacks(key.bytes())))
}

/// Takes the members `leaves` tells of out of `doc`, and out of `log` what was met in them.
#[cfg(feature = "select")]
fn drop_left(
    leaves: Leaves<'_>,
    doc: &mut Doc,
    roots: &mut dyn Iterator<Item = &mut usize>,
    log: Option<&mut Log>,
) {
    let text = doc.decoded();
    let absent =
        |key: &[u8]| !key.is_empty() && partial_json_repair_kernels::find(text, key) == text.len();
    // Where asking costs less than the walk to those paths.
    if doc.searches_faster() && end_nowhere(&leaves.asked.paths, absent) {
        return;
    }
    let mut gone = Vec::new();
    let lost = log.is_some().then_some(&mut gone);
    match leaves.compiled.followed.walk() {
        PathWalk::Few(paths) => doc.drop_skipped_in(roots, &*paths, paths.root(), lost),
        PathWalk::Many(paths) => doc.drop_skipped_in(roots, &*paths, paths.root(), lost),
    }
    if let Some(log) = log {
        log.without(&gone);
    }
}

#[cfg(feature = "select")]
impl<const N: usize> From<[AzaJsonSelectorPath<'static>; N]> for AzaJsonSkip {
    fn from(paths: [AzaJsonSelectorPath<'static>; N]) -> Self {
        Vec::from(paths).into()
    }
}

#[cfg(feature = "select")]
impl FromIterator<AzaJsonSelectorPath<'static>> for AzaJsonSkip {
    fn from_iter<I: IntoIterator<Item = AzaJsonSelectorPath<'static>>>(paths: I) -> Self {
        Vec::from_iter(paths).into()
    }
}

/// The caller's paths and what is done with them.
#[cfg(feature = "select")]
struct Skipping {
    paths: Vec<AzaJsonSelectorPath<'static>>,
    compiled: Result<Compiled<'static>, AzaJsonSelectorFailure>,
    drop: DropLeft,
    holds: fn(&Paths, &Doc, usize, &[usize]) -> bool,
    lack: fn(&[AzaJsonSelectorPath<'static>], &[u8]) -> bool,
    by_member: fn(&Paths) -> LeavesMember,
    place: fn(&Paths, &Doc, &[u8], &mut RootPlace),
}

#[cfg(feature = "select")]
type DropLeft = fn(Leaves<'_>, &mut Doc, &mut dyn Iterator<Item = &mut usize>, Option<&mut Log>);

/// [`LeavesMember::leaves`], for the paths a walk follows.
#[cfg(feature = "select")]
type TellsMember = fn(&PathWalk, &[u8], &[u8], &[Val], &[usize]) -> bool;

/// What the caller leaves out, by paths that each end in a key.
#[cfg(feature = "select")]
#[derive(Clone, Copy)]
pub(crate) struct Leaves<'s> {
    compiled: &'s Compiled<'static>,
    asked: &'s Skipping,
}

#[cfg(feature = "select")]
impl<'s> Leaves<'s> {
    pub(crate) fn compiled(self) -> &'s Compiled<'static> {
        self.compiled
    }

    /// Takes those members out of `doc`, and out of `log` what was met in them.
    pub(crate) fn drop_from(self, doc: &mut Doc, log: Option<&mut Log>) {
        self.drop_in(doc, &mut core::iter::once(&mut 0), log);
    }

    /// Whether none of them stands in `json`, or in what is read only if it is JSON.
    pub(crate) fn lack_in(self, json: &[u8]) -> bool {
        (self.asked.lack)(&self.asked.paths, json)
    }

    /// The same for each root at one of `roots` ([`Doc::drop_skipped_in`]).
    pub(crate) fn drop_in(
        self,
        doc: &mut Doc,
        roots: &mut dyn Iterator<Item = &mut usize>,
        log: Option<&mut Log>,
    ) {
        (self.asked.drop)(self, doc, roots, log);
    }

    /// See [`Doc::holds_any`].
    pub(crate) fn stand_in(self, doc: &Doc, from: usize, open: &[usize]) -> bool {
        (self.asked.holds)(&self.compiled.followed, doc, from, open)
    }

    /// See [`crate::parse::place_unskipped`].
    pub(crate) fn place_others(self, doc: &Doc, json: &[u8], place: &mut RootPlace) {
        (self.asked.place)(&self.compiled.followed, doc, json, place);
    }

    /// For a reader that asks of each key it meets.
    pub(crate) fn by_member(self) -> LeavesMember {
        (self.asked.by_member)(&self.compiled.followed)
    }
}

/// Tells of each member that arrives whether it is left out.
#[cfg(feature = "select")]
pub(crate) struct LeavesMember {
    paths: PathWalk,
    leaves: TellsMember,
}

#[cfg(feature = "select")]
impl LeavesMember {
    /// Whether the member `key` of the last one of `open` is. `open`: the containers around it, from
    /// the root inwards, among `vals`, whose keys stand in `text`.
    pub(crate) fn leaves(&self, key: &[u8], text: &[u8], vals: &[Val], open: &[usize]) -> bool {
        (self.leaves)(&self.paths, key, text, vals, open)
    }
}

/// What a selected call names.
#[cfg(feature = "select")]
#[derive(Clone)]
pub(crate) struct Selected {
    paths: Paths,
    tell_only: fn(&Paths, &Doc, &mut Log),
}

#[cfg(feature = "select")]
impl Selected {
    pub(crate) fn new(paths: Paths) -> Self {
        Self {
            paths,
            tell_only: |paths, doc, log| log.without(&doc.beside(&paths.walk())),
        }
    }

    /// Takes out of `log` what was met beside those values of `doc`.
    pub(crate) fn tell_only(&self, doc: &Doc, log: &mut Log) {
        (self.tell_only)(&self.paths, doc, log);
    }
}
