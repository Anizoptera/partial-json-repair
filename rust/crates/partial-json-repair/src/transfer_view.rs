//! Borrow applied values, including graph links the owned JSON tree cannot represent.

use alloc::borrow::Cow;
use alloc::vec::Vec;
use core::fmt;
use core::hash::{Hash, Hasher};

use crate::transfer_graph::{Graph, Id, Node, array_index};
use crate::{AzaJsonNumber, AzaJsonPathStep, AzaJsonString};

/// The value kinds preserved by receipt, without coercing absent values or exact numbers.
#[derive(Clone, Copy, Debug, Eq, PartialEq)]
pub enum AzaJsonTransferKind {
    /// JSON null.
    Null,
    /// JavaScript undefined, distinct from a missing member.
    Undefined,
    /// A Boolean.
    Boolean,
    /// An ordinary or exact number; inspect it with `as_number`.
    Number,
    /// UTF-16 text, including lone surrogates.
    String,
    /// An array with a declared extent and possibly missing slots.
    Array,
    /// A record with ordered own members.
    Object,
}

/// One applied graph node. Its borrow prevents advancing receipt; equality and hashing compare node identity.
#[derive(Clone, Copy)]
pub struct AzaJsonTransferValue<'a> {
    pub(crate) graph: &'a Graph,
    pub(crate) id: Id,
}

impl<'a> AzaJsonTransferValue<'a> {
    fn node(self) -> &'a Node {
        &self.graph.nodes[&self.id].node
    }

    /// Inspect the node without attempting a value conversion.
    #[must_use]
    pub fn kind(self) -> AzaJsonTransferKind {
        match self.node() {
            Node::Null => AzaJsonTransferKind::Null,
            Node::Undefined => AzaJsonTransferKind::Undefined,
            Node::Bool(_) => AzaJsonTransferKind::Boolean,
            Node::Double(_) | Node::Exact(_) => AzaJsonTransferKind::Number,
            Node::Text(_) => AzaJsonTransferKind::String,
            Node::Array { .. } => AzaJsonTransferKind::Array,
            Node::Object { .. } => AzaJsonTransferKind::Object,
        }
    }
    /// Read a Boolean only when that is the received kind.
    #[must_use]
    pub fn as_bool(self) -> Option<bool> {
        if let Node::Bool(value) = self.node() {
            Some(*value)
        } else {
            None
        }
    }
    /// Read a number, retaining exact spelling and exceptional floating-point values.
    #[must_use]
    pub fn as_number(self) -> Option<AzaJsonNumber<'a>> {
        match self.node() {
            Node::Double(value) => Some(AzaJsonNumber::Double(*value)),
            Node::Exact(text) => Some(AzaJsonNumber::Exact(Cow::Borrowed(text))),
            _ => None,
        }
    }
    /// The string, lone surrogates kept (the receiver stores UTF-16, so this converts).
    #[must_use]
    pub fn as_string(self) -> Option<AzaJsonString<'a>> {
        if let Node::Text(text) = self.node() {
            Some(AzaJsonString::from_units(text.data.iter().copied()))
        } else {
            None
        }
    }
    /// Read an own member; a received undefined value remains present.
    #[must_use]
    pub fn get<'key>(self, key: impl Into<AzaJsonString<'key>>) -> Option<Self> {
        self.node().get(&key.into()).map(|id| Self {
            graph: self.graph,
            id,
        })
    }
    /// Read an array slot without allocating its decimal key; holes remain absent.
    #[must_use]
    pub fn at(self, index: u32) -> Option<Self> {
        if let Node::Array { length, entries } = self.node()
            && index < *length
        {
            return entries.get(&index).map(|id| Self {
                graph: self.graph,
                id: *id,
            });
        }
        None
    }
    /// Array extent or record member count; scalar values have no container length.
    #[must_use]
    pub fn len(self) -> Option<usize> {
        match self.node() {
            Node::Array { length, .. } => Some(*length as usize),
            Node::Object { members, .. } => Some(members.index.len()),
            _ => None,
        }
    }
    /// Whether a container has no slots or members; scalar values have no container length.
    #[must_use]
    pub fn is_empty(self) -> Option<bool> {
        self.len().map(|length| length == 0)
    }
    /// The received record's prototype disposition, absent for other kinds.
    #[must_use]
    pub fn null_prototype(self) -> Option<bool> {
        if let Node::Object { null_prototype, .. } = self.node() {
            Some(*null_prototype)
        } else {
            None
        }
    }
    /// Iterate present own members only; array holes require no traversal or allocation.
    pub fn entries(self) -> impl Iterator<Item = (AzaJsonPathStep<'a>, Self)> + 'a {
        let (array, object) = match self.node() {
            Node::Array { entries, .. } => (Some(entries), None),
            Node::Object { members, .. } => (None, Some(members)),
            _ => (None, None),
        };
        let arrays =
            array
                .into_iter()
                .flat_map(|entries| entries.iter())
                .map(move |(index, id)| {
                    (
                        AzaJsonPathStep::Index(*index as usize),
                        Self {
                            graph: self.graph,
                            id: *id,
                        },
                    )
                });
        // Match JavaScript's record enumeration: integer-index keys precede named keys. Derive
        // this only for iteration; field lookup and receipt need no second order registry.
        let mut numeric: Vec<_> = object
            .into_iter()
            .flat_map(|members| members.slots.iter())
            .filter_map(|slot| {
                let (key, id) = slot.as_ref()?;
                array_index(key, u32::MAX).map(|index| (index, key, *id))
            })
            .collect();
        numeric.sort_unstable_by_key(|(index, _, _)| *index);
        let integers = numeric
            .into_iter()
            .map(move |(_, key, id)| self.object_entry(key, id));
        let objects = object
            .into_iter()
            .flat_map(|members| members.slots.iter())
            .filter_map(move |slot| {
                let (key, id) = slot.as_ref()?;
                if array_index(key, u32::MAX).is_some() {
                    return None;
                }
                Some(self.object_entry(key, *id))
            });
        arrays.chain(integers).chain(objects)
    }
    fn object_entry(self, key: &'a AzaJsonString<'static>, id: Id) -> (AzaJsonPathStep<'a>, Self) {
        let key = key.lend();
        (
            AzaJsonPathStep::Key(key),
            Self {
                graph: self.graph,
                id,
            },
        )
    }
}

// Identity keys let callers traverse shared or cyclic values once without quadratic searches.
impl PartialEq for AzaJsonTransferValue<'_> {
    fn eq(&self, other: &Self) -> bool {
        core::ptr::eq(self.graph, other.graph) && self.id == other.id
    }
}
impl Eq for AzaJsonTransferValue<'_> {}
impl Hash for AzaJsonTransferValue<'_> {
    fn hash<H: Hasher>(&self, state: &mut H) {
        core::ptr::hash(self.graph, state);
        self.id.hash(state);
    }
}

impl fmt::Debug for AzaJsonTransferValue<'_> {
    fn fmt(&self, formatter: &mut fmt::Formatter<'_>) -> fmt::Result {
        formatter
            .debug_struct("AzaJsonTransferValue")
            .field("kind", &self.kind())
            .finish_non_exhaustive()
    }
}

/// An explicitly detached reading; subsequent receipt cannot change its values or graph links.
#[derive(Clone)]
pub struct AzaJsonTransferSnapshot(pub(crate) Graph);

impl AzaJsonTransferSnapshot {
    /// Borrow the snapshot root, with the same accessors as ordinary receipt.
    #[must_use]
    pub fn value(&self) -> Option<AzaJsonTransferValue<'_>> {
        self.0
            .root
            .map(|id| AzaJsonTransferValue { graph: &self.0, id })
    }
}

impl fmt::Debug for AzaJsonTransferSnapshot {
    fn fmt(&self, formatter: &mut fmt::Formatter<'_>) -> fmt::Result {
        formatter
            .debug_struct("AzaJsonTransferSnapshot")
            .field("value", &self.value())
            .finish()
    }
}
