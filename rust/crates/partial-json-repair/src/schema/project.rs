//! Reading a recovered value against a schema: partial states while input arrives, and the value
//! with its departures from the shape once it ends.
//!
//! A partial is derived from the value plus its cut, which every stream snapshot and outcome
//! already carries. Open containers are exactly the cut path's ancestors (and, for a cut between
//! items, the container at the path), so nothing else is guessed: every other value is done.

use super::fit::Fitting;
use super::walk::Walk;
use super::{AzaJsonFit, AzaJsonSchema, AzaJsonSchemaReport, below_key};
use crate::AzaJsonDocument;
use crate::document::view::{Members, Place};
use crate::options::AzaJsonParser;
use crate::outcome::{AzaJsonOutcome, AzaJsonParseFailure};
use crate::parse::AzaJsonInput;
#[cfg(feature = "report")]
use crate::report::AzaJsonRepairKind;
use crate::report::{AzaJsonCut, AzaJsonCutKind, AzaJsonPathStep, AzaJsonSwitchableRepair};
use crate::value::{AzaJson, AzaJsonString};
use alloc::borrow::Cow;
use alloc::boxed::Box;
use alloc::vec::Vec;

/// One value's state while input arrives. `String`, `Array` and `Object` are values the input is
/// still writing, an open container with its children so far; a finished one is `Done`. One
/// `state()` call decides the state and hands over the children, so a renderer matches once and
/// nothing is decided twice.
pub enum AzaJsonPartialState<'r, 'v: 'r> {
    /// Not in the input yet: a member not written, or a number or literal the input ends inside.
    /// Never a made-up default.
    Absent,
    /// This occurrence is complete. Not final: a later duplicate key, a dropped member or a refused
    /// object can still change it, and each such change is reported.
    Done(AzaJson<'v>),
    /// A string still being written: its text so far.
    String(AzaJsonString<'v>),
    /// An array still being written: its elements so far, each with its own state.
    Array(AzaJsonPartialItems<'r, 'v>),
    /// An object still being written: every member the schema declares, in schema order, absent
    /// ones included and named by the schema, then the members the input holds that the schema does
    /// not declare, in source order.
    Object(AzaJsonPartialMembers<'r, 'v>),
}

impl<'v> core::fmt::Debug for AzaJsonPartialState<'_, 'v> {
    fn fmt(&self, f: &mut core::fmt::Formatter<'_>) -> core::fmt::Result {
        match self {
            Self::Absent => f.write_str("Absent"),
            Self::Done(value) => f.debug_tuple("Done").field(value).finish(),
            Self::String(text) => f.debug_tuple("String").field(text).finish(),
            Self::Array(_) => f.write_str("Array(..)"),
            Self::Object(_) => f.write_str("Object(..)"),
        }
    }
}

/// Where the input ends inside the value: the path there, and what it cut.
pub(crate) type Cut<'c> = Option<(&'c [AzaJsonPathStep<'static>], AzaJsonCutKind)>;

/// How `cut` stands to the values that are there. An item the value leaves out is none of them: under
/// its name may stand an earlier one, which is complete and stays shown.
pub(crate) fn shown_cut(cut: Option<&AzaJsonCut>) -> Cut<'_> {
    use AzaJsonCutKind::{Between, Discarded, Missing};
    let AzaJsonCut { path, kind, .. } = cut?;
    Some(match (path.split_last(), kind) {
        (Some((_, around)), Missing | Discarded) => (around, Between),
        _ => (path, *kind),
    })
}

type Reading = alloc::sync::Arc<AzaJsonSchema>;

/// A schema read once and held by the caller (`AzaJsonParser::read_schema`). Pass `&reading`
/// wherever a schema goes. The plain schema value is always correct too: the parser finds its
/// reading by comparing the whole schema with the ones it kept, which costs about as much as a
/// streamed view of a small record on every call. A caller projecting each delta of a stream holds
/// a reading so that comparison never runs. A cache keyed by the schema's address instead would be
/// O(1) without the caller's help, but freed memory reused for another schema would return the
/// wrong reading, a wrong answer that looks right.
#[derive(Clone, Debug)]
pub struct AzaJsonSchemaReading(Reading);

impl AzaJsonSchemaReading {
    pub(crate) fn schema(&self) -> &AzaJsonSchema {
        &self.0
    }

    /// Whether `other` is the same reading.
    pub(crate) fn is(&self, other: &Self) -> bool {
        Reading::ptr_eq(&self.0, &other.0)
    }
}

mod sealed {
    pub trait Sealed {}
    impl Sealed for crate::value::AzaJson<'_> {}
    impl Sealed for &super::AzaJsonSchemaReading {}
}

/// A schema as the schema calls take it: its value, or a reading held with
/// `AzaJsonParser::read_schema`. Sealed: these two are the only forms.
pub trait AzaJsonSchemaSource: sealed::Sealed {
    #[doc(hidden)]
    fn reading(self, parser: &AzaJsonParser) -> AzaJsonSchemaReading;
}

impl AzaJsonSchemaSource for AzaJson<'_> {
    fn reading(self, parser: &AzaJsonParser) -> AzaJsonSchemaReading {
        parser.read_schema(self)
    }
}

impl AzaJsonSchemaSource for &AzaJsonSchemaReading {
    fn reading(self, _: &AzaJsonParser) -> AzaJsonSchemaReading {
        self.clone()
    }
}

/// A value read against a schema while input arrives (`AzaJsonParser::project_partial`).
///
/// Nothing is built up front: a node says where its value stands, and works out its state, items and
/// members when read. A caller re-reading the partial after every delta then pays only for the nodes
/// it reads, with no tree rebuilt and nothing allocated per node (a composing schema, `$ref`/`allOf`/`anyOf`/`oneOf`,
/// lists its applying nodes once per container read). A built tree cost every delta the whole
/// document so far in allocations, which made a streamed view quadratic.
pub struct AzaJsonPartial<'c, 'v> {
    reading: Reading,
    value: AzaJson<'v>,
    cut: Cut<'c>,
}

impl<'v> AzaJsonPartial<'_, 'v> {
    /// The top-level value.
    #[must_use]
    pub fn root(&self) -> AzaJsonPartialNode<'_, 'v> {
        AzaJsonPartialNode {
            schema: &self.reading,
            node: 0,
            value: Slot::Root(&self.value),
            cut: self.cut,
        }
    }
}

/// One value of a partial: its schema node, its value if the input holds one, and the rest of the
/// cut path when the input is still writing it.
#[derive(Clone, Copy)]
pub struct AzaJsonPartialNode<'r, 'v> {
    schema: &'r AzaJsonSchema,
    /// Its schema's node, or [`ANY`].
    node: usize,
    value: Slot<'r, 'v>,
    cut: Cut<'r>,
}

/// The node of a value the schema says nothing about. No schema has so many, so looking it up finds
/// no checks.
const ANY: usize = usize::MAX;

/// Where a node's value is: the one the caller passed, or a place in its document.
#[derive(Clone, Copy)]
enum Slot<'r, 'v> {
    Absent,
    Whole(&'v AzaJsonDocument<'static>),
    Root(&'r AzaJson<'v>),
    At(Place<'v>),
}

/// The schema nodes applying to one value: one when its node composes nothing, the usual case, so
/// reading it allocates nothing.
pub(crate) enum Applied {
    One(usize),
    Many(Vec<usize>),
}

impl Applied {
    pub(crate) fn nodes(&self) -> &[usize] {
        match self {
            Self::One(node) => core::slice::from_ref(node),
            Self::Many(nodes) => nodes,
        }
    }
}

impl<'r, 'v: 'r> AzaJsonPartialNode<'r, 'v> {
    /// The root of a document.
    pub(crate) fn of(
        schema: &'r AzaJsonSchema,
        document: &'v AzaJsonDocument<'static>,
        cut: Cut<'r>,
    ) -> Self {
        Self {
            schema,
            node: 0,
            value: Slot::Whole(document),
            cut,
        }
    }

    /// The value at `place`, `depth` steps below the root and read by `node`; `open`: the text is
    /// still writing it, and `cut` is where it stands in the root.
    #[inline]
    pub(crate) fn at(
        schema: &'r AzaJsonSchema,
        node: usize,
        (place, open): (Place<'v>, bool),
        depth: usize,
        cut: Cut<'r>,
    ) -> Self {
        let below = |(path, kind): (&'r [_], _)| (path.get(depth..).unwrap_or_default(), kind);
        Self {
            schema,
            node,
            value: Slot::At(place),
            cut: cut.filter(|_| open).map(below),
        }
    }

    pub(crate) const fn schema_node(&self) -> usize {
        self.node
    }

    /// Out of line: every node asks for its state, and only one of them is the root.
    #[cold]
    #[inline(never)]
    fn root_value(&self) -> AzaJson<'v> {
        match self.value {
            Slot::Root(value) => value.clone(),
            Slot::Whole(document) => document.root(),
            Slot::At(place) => place.value(),
            Slot::Absent => AzaJson::Null,
        }
    }

    /// What the input holds here now.
    #[must_use]
    #[inline]
    pub fn state(&self) -> AzaJsonPartialState<'r, 'v> {
        let value = match self.value {
            Slot::At(place) => place.value(),
            Slot::Absent => return AzaJsonPartialState::Absent,
            Slot::Root(_) | Slot::Whole(_) => self.root_value(),
        };
        match self.cut {
            None => AzaJsonPartialState::Done(value),
            Some((rest, kind)) => self.open(value, rest, kind),
        }
    }

    /// The state of a value the input is still writing.
    #[inline]
    fn open(
        &self,
        value: AzaJson<'v>,
        rest: &'r [AzaJsonPathStep<'static>],
        kind: AzaJsonCutKind,
    ) -> AzaJsonPartialState<'r, 'v> {
        if self.schema.composes_or_hides(self.node) {
            return self.open_composed(value, rest, kind);
        }
        self.list(value, rest, kind, None)
    }

    /// [`Self::open`] under a node that composes others or can show its value as absent.
    #[cold]
    #[inline(never)]
    fn open_composed(
        &self,
        value: AzaJson<'v>,
        rest: &'r [AzaJsonPathStep<'static>],
        kind: AzaJsonCutKind,
    ) -> AzaJsonPartialState<'r, 'v> {
        let applied = self.schema.applying(self.node, || (value.clone(), rest));
        if self.schema.hides(&applied, &value, rest) {
            return AzaJsonPartialState::Absent;
        }
        match applied {
            Applied::One(_) => self.list(value, rest, kind, None),
            Applied::Many(nodes) => self.list(value, rest, kind, Some(Box::new(nodes))),
        }
    }

    /// Its text so far or its children, under the `composed` nodes or this one alone.
    #[inline]
    #[expect(clippy::box_collection, reason = "see `AzaJsonPartialItems::composed`")]
    fn list(
        &self,
        value: AzaJson<'v>,
        rest: &'r [AzaJsonPathStep<'static>],
        kind: AzaJsonCutKind,
        composed: Option<Box<Vec<usize>>>,
    ) -> AzaJsonPartialState<'r, 'v> {
        let schema = self.schema;
        match value {
            // The value holds the number as written, but more digits may follow.
            _ if rest.is_empty()
                && matches!(
                    kind,
                    AzaJsonCutKind::Number | AzaJsonCutKind::Missing | AzaJsonCutKind::Discarded
                ) =>
            {
                AzaJsonPartialState::Absent
            }
            AzaJson::String(text) if rest.is_empty() && matches!(kind, AzaJsonCutKind::String) => {
                AzaJsonPartialState::String(text)
            }
            AzaJson::Array(list) => {
                let (open, rest) = match rest.split_first() {
                    Some((AzaJsonPathStep::Index(at), rest)) => (*at, rest),
                    _ => (usize::MAX, rest),
                };
                AzaJsonPartialState::Array(AzaJsonPartialItems {
                    schema,
                    node: self.node,
                    composed,
                    at: 0,
                    len: list.0.len(),
                    place: list.0.first_place(),
                    open,
                    cut: (rest, kind),
                })
            }
            AzaJson::Object(object) => {
                let properties = schema.properties(self.node);
                let list = match composed {
                    None => match in_order(properties, object.0, rest) {
                        Some((held, open)) => Listing::InOrder(InOrder {
                            declared: properties.iter(),
                            held,
                            open,
                            key: object.0.first_place(),
                        }),
                        None => LookedUp::list(schema, Applied::One(self.node), object.0),
                    },
                    Some(nodes) => LookedUp::list(schema, Applied::Many(*nodes), object.0),
                };
                AzaJsonPartialState::Object(AzaJsonPartialMembers {
                    schema,
                    rest,
                    kind,
                    list,
                })
            }
            value => AzaJsonPartialState::Done(value),
        }
    }

    /// The member under `key` of an object still being written. `None` when this is not an open
    /// object or it lists no such member.
    #[must_use]
    pub fn get(&self, key: &str) -> Option<Self> {
        match self.state() {
            AzaJsonPartialState::Object(mut members) => members
                .find(|(name, _)| name.bytes() == key.as_bytes())
                .map(|(_, node)| node),
            _ => None,
        }
    }
}

impl<'r, 'v: 'r> AzaJsonPartialNode<'r, 'v> {
    /// A finished value converted into the caller's type, so a renderer reads `title` as a `String`
    /// the moment it is done. `None` while the value is absent or still being written; a `Done`
    /// value that does not fit `T` is the conversion failure, never a made-up default.
    ///
    /// # Errors
    /// The value is done but `T` cannot hold it.
    #[cfg(feature = "serde")]
    pub fn done<T: serde::de::DeserializeOwned>(
        &self,
    ) -> Option<Result<T, crate::AzaJsonConversionFailure<'static>>> {
        match self.state() {
            AzaJsonPartialState::Done(value) => {
                Some(T::deserialize(value).map_err(crate::AzaJsonConversionFailure::into_owned))
            }
            _ => None,
        }
    }
}

impl<'v> core::fmt::Debug for AzaJsonPartialNode<'_, 'v> {
    fn fmt(&self, f: &mut core::fmt::Formatter<'_>) -> core::fmt::Result {
        f.debug_tuple("AzaJsonPartialNode")
            .field(&self.state())
            .finish()
    }
}

/// The elements of an open array (`AzaJsonPartialState::Array`).
pub struct AzaJsonPartialItems<'r, 'v: 'r> {
    schema: &'r AzaJsonSchema,
    /// The array's schema node, unless it composes others.
    node: usize,
    #[expect(
        clippy::box_collection,
        reason = "rare, and every state is as large as this list"
    )]
    composed: Option<Box<Vec<usize>>>,
    at: usize,
    len: usize,
    /// Of item `at`.
    place: Place<'v>,
    /// The item still being written, and its share of the cut.
    open: usize,
    cut: (&'r [AzaJsonPathStep<'static>], AzaJsonCutKind),
}

impl<'r, 'v: 'r> Iterator for AzaJsonPartialItems<'r, 'v> {
    type Item = AzaJsonPartialNode<'r, 'v>;

    #[inline]
    fn next(&mut self) -> Option<Self::Item> {
        let (at, place) = (self.at, self.place);
        if at == self.len {
            return None;
        }
        self.at += 1;
        self.place = place.next_item();
        let applied = match &self.composed {
            Some(nodes) => nodes,
            None => core::slice::from_ref(&self.node),
        };
        Some(AzaJsonPartialNode {
            schema: self.schema,
            node: self.schema.item(applied, at).unwrap_or(ANY),
            value: Slot::At(place),
            cut: (self.open == at).then_some(self.cut),
        })
    }
}

/// The members of an open object (`AzaJsonPartialState::Object`).
pub struct AzaJsonPartialMembers<'r, 'v: 'r> {
    schema: &'r AzaJsonSchema,
    rest: &'r [AzaJsonPathStep<'static>],
    kind: AzaJsonCutKind,
    list: Listing<'r, 'v>,
}

enum Listing<'r, 'v> {
    InOrder(InOrder<'r, 'v>),
    LookedUp(Box<LookedUp<'v>>),
}

/// Lists an object whose members are only declared ones, in schema order and none twice, under a
/// schema that composes nothing: models write them so. Each name is compared once, before listing.
struct InOrder<'r, 'v> {
    /// The declared properties to come.
    declared: core::slice::Iter<'r, (AzaJsonString<'static>, usize)>,
    /// A bit for each of them the object holds, the next one first. An object holding one past the
    /// 64th is listed by looking up.
    held: u64,
    /// How many come before the one still being written.
    open: usize,
    /// The key of the next one held.
    key: Place<'v>,
}

/// [`InOrder::held`] and [`InOrder::open`], or `None` for an object to list by looking up.
#[inline(never)]
fn in_order(
    properties: &[(AzaJsonString<'static>, usize)],
    object: Members<'_>,
    rest: &[AzaJsonPathStep<'static>],
) -> Option<(u64, usize)> {
    let (mut key, mut held, mut declared) = (object.first_place(), 0, properties.iter().take(64));
    for at in 0..object.len() {
        if at > 0 {
            key = key.next_key();
        }
        let written = key.key_bytes();
        let left = declared.len();
        let skipped = declared.position(|(name, _)| same_name(name.bytes(), written))?;
        held |= 1 << (properties.len().min(64) - left + skipped);
    }
    let Some(AzaJsonPathStep::Key(open)) = rest.first() else {
        return Some((held, usize::MAX));
    };
    // The member being written is the last, unless a repeated key replaced an earlier value.
    let is = |at: &usize| same_name(properties[*at].0.bytes(), open.bytes());
    let last = held.checked_ilog2().map(|last| last as usize).filter(is);
    let open = last.or_else(|| (0..properties.len()).find(is));
    Some((held, open.unwrap_or(usize::MAX)))
}

/// Whether two names are equal. Names of 4 to 16 bytes, nearly all, are compared as two words that
/// may overlap, without a call.
#[inline]
fn same_name(a: &[u8], b: &[u8]) -> bool {
    if a.len() != b.len() {
        return false;
    }
    match a.len() {
        8..=16 => a.first_chunk::<8>() == b.first_chunk() && a.last_chunk::<8>() == b.last_chunk(),
        4..8 => a.first_chunk::<4>() == b.first_chunk() && a.last_chunk::<4>() == b.last_chunk(),
        _ => a == b,
    }
}

/// Lists any other object. Declared names repeated across applying nodes and declared names among
/// the input's members are found by scanning the declared lists, which are the schema's and small.
struct LookedUp<'v> {
    applied: Applied,
    additional: usize,
    object: Members<'v>,
    /// The next member to list as it stands, and its key.
    at: usize,
    key: Place<'v>,
    /// The next declared property: applying node, then property within it.
    declared: (usize, usize),
    /// Every declared property is listed; the input's members come next.
    listed: bool,
}

impl<'v> LookedUp<'v> {
    #[cold]
    #[inline(never)]
    fn list<'r>(schema: &AzaJsonSchema, applied: Applied, object: Members<'v>) -> Listing<'r, 'v> {
        Listing::LookedUp(Box::new(Self {
            additional: schema.additional(applied.nodes()).unwrap_or(ANY),
            applied,
            object,
            at: 0,
            key: object.first_place(),
            declared: (0, 0),
            listed: false,
        }))
    }
}

impl<'r, 'v: 'r> Iterator for AzaJsonPartialMembers<'r, 'v> {
    type Item = (Cow<'r, AzaJsonString<'v>>, AzaJsonPartialNode<'r, 'v>);

    #[inline]
    fn next(&mut self) -> Option<Self::Item> {
        let Listing::InOrder(list) = &mut self.list else {
            return self.next_looked_up();
        };
        let (name, node) = list.declared.next()?;
        let mut value = Slot::Absent;
        if list.held & 1 == 1 {
            value = Slot::At(list.key.behind_key());
            list.key = list.key.next_key();
        }
        list.held >>= 1;
        let mut cut = None;
        if list.open == 0 {
            cut = Some((&self.rest[1..], self.kind));
        }
        list.open = list.open.wrapping_sub(1);
        Some((
            Cow::Borrowed(name),
            AzaJsonPartialNode {
                schema: self.schema,
                node: *node,
                value,
                cut,
            },
        ))
    }
}

impl<'r, 'v: 'r> AzaJsonPartialMembers<'r, 'v> {
    #[inline(never)]
    fn next_looked_up(&mut self) -> Option<<Self as Iterator>::Item> {
        let Listing::LookedUp(list) = &mut self.list else {
            return None;
        };
        let node = |node, value, cut: Option<&'r [_]>| AzaJsonPartialNode {
            schema: self.schema,
            node,
            value,
            cut: cut.map(|rest| (rest, self.kind)),
        };
        if !list.listed {
            if let Some((name, child)) =
                self.schema.next_declared(&list.applied, &mut list.declared)
            {
                // The object's own lookup: its key index past the small-object threshold, and the
                // last of repeated keys, which is the value a finished parse keeps.
                let value = list.object.find(name).map_or(Slot::Absent, Slot::At);
                let cut = below_key(Some(self.rest), name);
                return Some((Cow::Borrowed(name), node(*child, value, cut)));
            }
            list.listed = true;
        }
        while list.at < list.object.len() {
            list.at += 1;
            let place = list.key;
            list.key = place.next_key();
            let key = place.key();
            if self.schema.is_declared(&list.applied, &key) {
                continue;
            }
            let cut = below_key(Some(self.rest), &key);
            let value = Slot::At(place.behind_key());
            return Some((Cow::Owned(key), node(list.additional, value, cut)));
        }
        None
    }
}

impl AzaJsonSchema {
    /// The node to draw for a change `depth` steps below the root, and how deep it stands: the value
    /// that changed, or the outermost one around it whose showing the change can turn. `value` gives
    /// the value so many steps down and whether the text is still writing it, `step` the way from it
    /// to the next.
    pub(crate) fn drawn_for<'v>(
        &'v self,
        cut: Cut<'v>,
        depth: usize,
        value: impl Fn(usize) -> (Place<'v>, bool),
        step: impl Fn(usize) -> AzaJsonPathStep<'v>,
    ) -> (usize, AzaJsonPartialNode<'v, 'v>) {
        let (mut at, mut node) = (0, 0);
        loop {
            let here = AzaJsonPartialNode::at(self, node, value(at), at, cut);
            if at == depth {
                return (at, here);
            }
            // Nothing is known of what stands under a value the schema does not describe.
            if self.checks(node).is_none() {
                (at, node) = (depth, ANY);
                continue;
            }
            let step = step(at);
            let mut applied = Applied::One(node);
            if self.composes_or_hides(node) {
                match self.always(node) {
                    Some(nodes) => applied = Applied::Many(nodes),
                    None => return (at, here),
                }
                if self.turns(&applied, &here, &step) {
                    return (at, here);
                }
            }
            node = self.child(&applied, &step).unwrap_or(ANY);
            at += 1;
        }
    }

    /// Whether a change behind `step` can show or hide the value `here` stands for.
    fn turns(
        &self,
        applied: &Applied,
        here: &AzaJsonPartialNode<'_, '_>,
        step: &AzaJsonPathStep<'_>,
    ) -> bool {
        let mut gates = (applied.nodes().iter())
            .filter_map(|&node| self.checks(node))
            .flat_map(|checks| checks.gate.iter());
        matches!(step, AzaJsonPathStep::Key(key) if gates.any(|gate| gate.bytes() == key.bytes()))
            || matches!(here.value, Slot::At(place) if {
                self.hides(applied, &place.value(), here.cut.map_or(&[], |(rest, _)| rest))
            })
    }

    /// The node of the value behind `step`, as listing the children gives it.
    fn child(&self, applied: &Applied, step: &AzaJsonPathStep<'_>) -> Option<usize> {
        let key = match step {
            AzaJsonPathStep::Index(at) => return self.item(applied.nodes(), *at),
            AzaJsonPathStep::Key(key) => key.bytes(),
        };
        let declared = (applied.nodes().iter())
            .flat_map(|&node| self.properties(node))
            .find(|(name, _)| same_name(name.bytes(), key));
        declared
            .map(|&(_, node)| node)
            .or_else(|| self.additional(applied.nodes()))
    }

    pub(crate) fn item(&self, members: &[usize], at: usize) -> Option<usize> {
        members
            .iter()
            .filter_map(|&m| self.checks(m))
            .find_map(|checks| checks.prefix.get(at).copied().or(checks.items))
    }

    pub(crate) fn additional(&self, members: &[usize]) -> Option<usize> {
        members
            .iter()
            .filter_map(|&m| self.checks(m))
            .find_map(|checks| checks.additional)
    }

    /// The schema nodes applying at `node` to a value still being written: the node alone unless it
    /// composes (`$ref`, `allOf`, `anyOf`, `oneOf`), then what the walk picks for the value so far.
    /// `input` yields the value and its cut path only for a composing node.
    pub(crate) fn applying<'v, 'c>(
        &self,
        node: usize,
        input: impl FnOnce() -> (AzaJson<'v>, &'c [AzaJsonPathStep<'static>]),
    ) -> Applied {
        if self.composes(node) {
            let (value, rest) = input();
            Applied::Many(Walk::new(self, None).members(node, value, Some(rest)))
        } else {
            Applied::One(node)
        }
    }

    /// Whether `node` composes (`$ref`, `allOf`, `anyOf`, `oneOf`), so what applies under it
    /// depends on the value so far and is chosen per view; any other node applies alone.
    pub(crate) fn composes(&self, node: usize) -> bool {
        self.checks(node).is_some_and(|checks| {
            checks.reference.is_some()
                || !checks.all_of.is_empty()
                || !checks.any_of.is_empty()
                || !checks.one_of.is_empty()
        })
    }

    /// Whether a value still being written under `node` needs more than the node alone: what it
    /// composes, or a reason to show it as absent.
    #[inline]
    fn composes_or_hides(&self, node: usize) -> bool {
        self.checks(node)
            .is_some_and(|checks| checks.atomic || !checks.gate.is_empty() || self.composes(node))
    }

    /// The properties `node` declares, in schema order.
    pub(crate) fn properties(&self, node: usize) -> &[(AzaJsonString<'static>, usize)] {
        self.checks(node)
            .map_or(&[][..], |checks| &checks.properties[..])
    }

    /// Whether a value still being written shows as absent. `x-atomic`: hidden until complete, so a
    /// screen never shows half a URL or id. `x-gate` (objects only): hidden until each gate member
    /// is present and complete, so a renderer that branches on a tag never starts on the wrong one.
    pub(crate) fn hides(
        &self,
        applied: &Applied,
        value: &AzaJson<'_>,
        rest: &[AzaJsonPathStep<'static>],
    ) -> bool {
        let checks = || applied.nodes().iter().filter_map(|&node| self.checks(node));
        let mut gates = checks().flat_map(|checks| checks.gate.iter());
        checks().any(|checks| checks.atomic)
            || matches!(value, AzaJson::Object(object) if gates.any(|name| {
                object.0.get(name).is_none() || below_key(Some(rest), name).is_some()
            }))
    }

    /// The declared properties of applying node `at`; `None` past the last one.
    fn declared_list(
        &self,
        applied: &Applied,
        at: usize,
    ) -> Option<&[(AzaJsonString<'static>, usize)]> {
        let node = *applied.nodes().get(at)?;
        Some(
            self.checks(node)
                .map_or(&[][..], |checks| &checks.properties[..]),
        )
    }

    /// The next declared property an open object lists, in schema order from cursor `at` (applying
    /// node, property within it). A name an earlier applying node or property already listed is
    /// shown once; with one applying node the schema's own properties never repeat.
    pub(crate) fn next_declared(
        &self,
        applied: &Applied,
        at: &mut (usize, usize),
    ) -> Option<&(AzaJsonString<'static>, usize)> {
        while let Some(list) = self.declared_list(applied, at.0) {
            let Some(property) = list.get(at.1) else {
                *at = (at.0 + 1, 0);
                continue;
            };
            let here = *at;
            at.1 += 1;
            let repeated = applied.nodes().len() > 1
                && (0..=here.0).any(|index| {
                    let earlier = self.declared_list(applied, index).unwrap_or_default();
                    let end = if index == here.0 {
                        here.1
                    } else {
                        earlier.len()
                    };
                    earlier[..end]
                        .iter()
                        .any(|(seen, _)| seen.bytes() == property.0.bytes())
                });
            if !repeated {
                return Some(property);
            }
        }
        None
    }

    /// Whether `key` is a declared property of any applying node (else the object lists it after
    /// the declared ones, under `additionalProperties`).
    pub(crate) fn is_declared(&self, applied: &Applied, key: &AzaJsonString<'_>) -> bool {
        (0..applied.nodes().len())
            .filter_map(|at| self.declared_list(applied, at))
            .flatten()
            .any(|(name, _)| name.bytes() == key.bytes())
    }
}

impl AzaJsonParser {
    /// `schema` read once, to hold and pass to the schema calls (`AzaJsonSchemaReading`): from this
    /// parser's memory with `std`, read anew otherwise (no_std has no lock to share one safely).
    #[must_use]
    pub fn read_schema(&self, schema: AzaJson<'_>) -> AzaJsonSchemaReading {
        #[cfg(feature = "std")]
        return AzaJsonSchemaReading(self.schemas.read(&schema));
        #[cfg(not(feature = "std"))]
        AzaJsonSchemaReading(Reading::new(AzaJsonSchema::compile(&schema)))
    }

    /// The partial state of `value`, read against `schema`. Pass a stream snapshot's `value` and
    /// `cut`, or an outcome's value and its cut; `None` means the input finished the value. The
    /// parser keeps the schema's reading, so projecting every chunk against one schema reads it once.
    ///
    /// Numbers, booleans and null show only when complete, so a partial never shows `12` that
    /// becomes `123`. For `anyOf`/`oneOf` an object lists the members of the first branch the
    /// current members can still fit; the shown branch may change while the object is open.
    #[must_use]
    pub fn project_partial<'c, 'v>(
        &self,
        schema: impl AzaJsonSchemaSource,
        value: AzaJson<'v>,
        cut: Option<&'c AzaJsonCut>,
    ) -> AzaJsonPartial<'c, 'v> {
        AzaJsonPartial {
            reading: schema.reading(self).0,
            value,
            cut: shown_cut(cut),
        }
    }

    /// Recovers one value and reads it against `schema`. The outcome is `parse`'s, so value,
    /// completion, cut, `more`, span and diagnostics mean exactly what they mean there; departures
    /// are added to the report's `departures` when a report is requested. A schema never fails the
    /// call: departures are information.
    ///
    /// # Errors
    /// The parse failure, with whatever it recovered; a requested report lists the departures of
    /// that too.
    pub fn project_with<'a>(
        &self,
        schema: impl AzaJsonSchemaSource,
        input: impl Into<AzaJsonInput<'a>>,
    ) -> AzaJsonOutcome<'a, AzaJsonDocument<'a>, AzaJsonParseFailure<'a>> {
        let schema = schema.reading(self).0;
        let input = input.into();
        let mut success = self.parse(input).map_err(|mut failed| {
            // The caller may still use what was recovered, so its report tells how it departs too.
            if let Some(recovered) = failed.failure.recovered()
                && let Some(report) = &mut failed.diagnostics
            {
                report.schema = Some(Box::new(AzaJsonSchemaReport {
                    departures: schema.departures(&recovered.value.root()),
                    fits: Vec::new(),
                    unrecognized: schema.unrecognized().to_vec(),
                }));
            }
            failed
        })?;
        let mut fits = Vec::new();
        // Root choice reads later roots only when there are some (`more`) and the first departs, so
        // a single-value reply, or one whose first root already fits, pays nothing for it.
        if self
            .recover
            .allows(AzaJsonSwitchableRepair::SchemaCandidate)
            && success.more
            && !schema.departures(&success.value.root()).is_empty()
        {
            let fitting = self
                .parse_many(input)
                .enumerate()
                .skip(1)
                // A refused root ends the scan (`parse_many` cannot resume past one).
                .map_while(|(at, outcome)| outcome.ok().map(|found| (at, found)))
                .find(|(_, found)| schema.departures(&found.value.root()).is_empty());
            if let Some((value_index, found)) = fitting {
                success = found;
                fits.push(AzaJsonFit {
                    kind: AzaJsonSwitchableRepair::SchemaCandidate,
                    path: Vec::new(),
                    value_index,
                });
            }
        }
        let how = Fitting {
            key_alias: self.recover.allows(AzaJsonSwitchableRepair::SchemaKeyAlias),
            key_typo: self.recover.allows(AzaJsonSwitchableRepair::SchemaKeyTypo),
            number_cast: self
                .recover
                .allows(AzaJsonSwitchableRepair::SchemaNumberCast),
            extra_key: self.recover.allows(AzaJsonSwitchableRepair::SchemaExtraKey),
            exact_numbers: self.exact_numbers,
        };
        if how.any() {
            fits.extend(schema.fit(&mut success.value, how));
        }
        if let Some(report) = success.diagnostics.as_mut() {
            #[cfg(feature = "report")]
            for fit in &fits {
                self.diagnostics
                    .add_repair(report, AzaJsonRepairKind::Switchable(fit.kind));
            }
            report.schema = Some(Box::new(AzaJsonSchemaReport {
                departures: Vec::new(),
                fits,
                unrecognized: schema.unrecognized().to_vec(),
            }));
        }
        // Departures are information for a report reader, never a verdict: without a report nobody
        // reads them, so the walk is skipped.
        if let Some(found) = success
            .diagnostics
            .as_mut()
            .and_then(|report| report.schema.as_mut())
        {
            found.departures = schema.departures(&success.value.root());
        }
        Ok(success)
    }
}
