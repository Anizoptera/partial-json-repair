//! Compare owned readings without serializing their unchanged payload or copying ancestor paths.

use alloc::collections::BTreeMap;
use alloc::vec;
use alloc::vec::Vec;

use crate::{AzaJson, AzaJsonNumber, AzaJsonString};

#[derive(Clone, Eq, PartialEq, Ord, PartialOrd)]
pub(crate) enum Key<'a> {
    Name(AzaJsonString<'a>),
    Index(usize),
}

pub(crate) struct Node<'a> {
    pub value: AzaJson<'a>,
    pub parent: Option<(usize, Key<'a>)>,
    pub children: Vec<(Key<'a>, usize)>,
    pub identity: usize,
}

pub(crate) struct Index<'a> {
    pub nodes: Vec<Node<'a>>,
}

// Container signatures contain identifiers, never their descendants. Scalar content is borrowed;
// interning compares exact content, so a hash collision cannot cause a wrong value to be reused.
#[derive(Eq, PartialEq, Ord, PartialOrd)]
pub(crate) enum Signature<'a> {
    Null,
    Undefined,
    Bool(bool),
    Double(u64),
    Exact(alloc::borrow::Cow<'a, str>),
    Text(AzaJsonString<'a>),
    Array(Vec<usize>),
    Object(bool, Vec<(AzaJsonString<'a>, usize)>),
}

impl<'a> Index<'a> {
    pub fn new(value: AzaJson<'a>, signatures: &mut BTreeMap<Signature<'a>, usize>) -> Self {
        let mut nodes: Vec<Node<'a>> = Vec::new();
        let parent: Option<(usize, Key<'a>)> = None;
        let mut pending = vec![(value, parent)];
        while let Some((value, parent)) = pending.pop() {
            let at = nodes.len();
            if let Some((parent, key)) = parent.clone() {
                nodes[parent].children.push((key, at));
            }
            nodes.push(Node {
                value: value.clone(),
                parent,
                children: Vec::new(),
                identity: 0,
            });
            match value {
                AzaJson::Array(items) => {
                    for (position, item) in items.iter().enumerate().rev() {
                        pending.push((item, Some((at, Key::Index(position)))));
                    }
                }
                AzaJson::Object(object) => {
                    for (key, item) in object.members().rev() {
                        pending.push((item, Some((at, Key::Name(key)))));
                    }
                }
                _ => {}
            }
        }
        // Children follow parents in preorder, so reverse order settles each signature once.
        for at in (0..nodes.len()).rev() {
            let node = &nodes[at];
            let signature = match &node.value {
                AzaJson::Null => Signature::Null,
                AzaJson::Undefined => Signature::Undefined,
                AzaJson::Bool(value) => Signature::Bool(*value),
                AzaJson::String(value) => Signature::Text(value.clone()),
                AzaJson::Number(AzaJsonNumber::Exact(text)) => Signature::Exact(text.clone()),
                AzaJson::Number(AzaJsonNumber::Double(value)) => {
                    // JavaScript observes every NaN as the same number, but distinguishes -0.
                    Signature::Double(if value.is_nan() {
                        f64::NAN.to_bits()
                    } else {
                        value.to_bits()
                    })
                }
                AzaJson::Array(_) => Signature::Array(
                    node.children
                        .iter()
                        .map(|(_, child)| nodes[*child].identity)
                        .collect(),
                ),
                AzaJson::Object(object) => Signature::Object(
                    object.null_prototype(),
                    node.children
                        .iter()
                        .filter_map(|(key, child)| match key {
                            Key::Name(name) => Some((name.clone(), nodes[*child].identity)),
                            Key::Index(_) => None,
                        })
                        .collect(),
                ),
            };
            let next = signatures.len();
            nodes[at].identity = *signatures.entry(signature).or_insert(next);
        }
        Self { nodes }
    }

    pub fn path(&self, mut at: usize) -> Vec<Key<'a>> {
        let mut path = Vec::new();
        while let Some((parent, key)) = self.nodes[at].parent.clone() {
            path.push(key);
            at = parent;
        }
        path.reverse();
        path
    }
}
