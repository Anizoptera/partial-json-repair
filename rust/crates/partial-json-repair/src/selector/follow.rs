//! Which of the caller's paths lead to the value a walk stands at.
//!
//! Every path segment is a position. The positions reached at a value are one number the walk keeps
//! for each open container: up to 64 of them are the bits of that number ([`BitSelector`]), more
//! are a set the walk remembers under it ([`ManyWalk`]). So a selection of any size is judged key by
//! key, and the common small one costs a few word operations.

use alloc::{boxed::Box, collections::BTreeMap, sync::Arc, vec::Vec};
use core::cell::RefCell;

use super::{
    AzaJsonPathSegment, AzaJsonSelectorIds, AzaJsonSelectorPath, BitSelector, Label, Pick,
    owned_segment, terminal,
};

/// The paths of a `select` or `skip`, as every read of them shares it.
#[derive(Clone, Debug)]
pub(crate) enum Paths {
    Few(Arc<BitSelector>),
    Many(Arc<ManyPaths>),
}

impl Paths {
    pub(super) fn of(paths: &[AzaJsonSelectorPath<'_>]) -> Self {
        match super::bit_selector(paths) {
            Some(bits) => Self::Few(Arc::new(bits)),
            None => Self::Many(Arc::new(ManyPaths::of(paths))),
        }
    }

    pub(super) fn bits(&self) -> Option<&Arc<BitSelector>> {
        match self {
            Self::Few(bits) => Some(bits),
            Self::Many(_) => None,
        }
    }

    /// Starts one walk along them.
    pub(crate) fn walk(&self) -> PathWalk {
        match self {
            Self::Few(bits) => PathWalk::Few(Arc::clone(bits)),
            Self::Many(paths) => PathWalk::Many(Box::new(ManyWalk::new(Arc::clone(paths)))),
        }
    }
}

/// A number below 64 that tells most keys apart: of one with `len` bytes, `first` in front.
#[inline(always)]
pub(crate) const fn key_sign(len: u64, first: u8) -> u64 {
    (len.wrapping_mul(11) ^ first as u64) & 63
}

/// What a walk asks at each value. A state is the number that stands for the paths still followed;
/// `0`: none.
pub(crate) trait Follow {
    /// The state of the value the walk starts at.
    fn root(&self) -> u64;
    /// The state of the child reached by `label`.
    fn child(&self, state: u64, label: Label<'_, '_>) -> u64;
    /// The same for a key given as its bytes, a lone surrogate among them as WTF-8.
    fn child_key(&self, state: u64, key: &[u8]) -> u64;
    /// The same for a member a later one of its key replaces: a path that spells the key names only
    /// the later one, while `*`, patterns and `..` go on into both.
    fn child_superseded(&self, state: u64, label: Label<'_, '_>) -> u64;
    /// Whether some path spells a key here, so a replaced member has to be told apart.
    fn steps_fixed(&self, state: u64) -> bool;
    /// Which children any path leads to, where that is known without asking for each.
    fn pick(&self, state: u64, object: bool) -> Pick<'_>;
    /// The state of every item of a list in `state`, where no path asks which item it is.
    fn items(&self, state: u64) -> Option<u64>;
    /// The signs ([`key_sign`]) of the keys any path spells, a bit for each, and the state of a member
    /// whose key has another. `None`: each key has to be asked about.
    fn unspelled(&self, state: u64) -> Option<(u64, u64)>;
    /// Whether some path ends here.
    fn done(&self, state: u64) -> bool;
    /// Whether no path ends here or goes on.
    fn dead(&self, state: u64) -> bool;
    /// The paths that end here, ascending.
    fn hits(&self, state: u64) -> AzaJsonSelectorIds;
}

/// One walk along [`Paths`].
#[derive(Debug)]
pub(crate) enum PathWalk {
    Few(Arc<BitSelector>),
    Many(Box<ManyWalk>),
}

macro_rules! either {
    ($($name:ident($($arg:ident: $type:ty),*) -> $out:ty;)*) => {
        impl Follow for PathWalk {
            $(#[inline]
            fn $name(&self, $($arg: $type),*) -> $out {
                match self {
                    Self::Few(bits) => bits.$name($($arg),*),
                    Self::Many(many) => many.$name($($arg),*),
                }
            })*
        }

        impl Follow for BitSelector {
            $(#[inline(always)]
            fn $name(&self, $($arg: $type),*) -> $out {
                self.$name($($arg),*)
            })*
        }
    };
}
either! {
    root() -> u64;
    child(state: u64, label: Label<'_, '_>) -> u64;
    child_key(state: u64, key: &[u8]) -> u64;
    child_superseded(state: u64, label: Label<'_, '_>) -> u64;
    steps_fixed(state: u64) -> bool;
    pick(state: u64, object: bool) -> Pick<'_>;
    items(state: u64) -> Option<u64>;
    unspelled(state: u64) -> Option<(u64, u64)>;
    done(state: u64) -> bool;
    dead(state: u64) -> bool;
    hits(state: u64) -> AzaJsonSelectorIds;
}

/// Paths with more than 64 positions together.
#[derive(Debug)]
pub(crate) struct ManyPaths {
    paths: Vec<AzaJsonSelectorPath<'static>>,
}

impl ManyPaths {
    fn of(paths: &[AzaJsonSelectorPath<'_>]) -> Self {
        let owned = |path: &AzaJsonSelectorPath<'_>| path.iter().map(owned_segment).collect();
        Self {
            paths: paths.iter().map(owned).collect(),
        }
    }
}

/// A path and how many of its segments were followed.
type Position = (usize, usize);

/// A walk along [`ManyPaths`]: each set of positions it meets gets the next number.
#[derive(Debug)]
pub(crate) struct ManyWalk {
    paths: Arc<ManyPaths>,
    met: RefCell<Met>,
}

#[derive(Debug, Default)]
struct Met {
    sets: Vec<Arc<[Position]>>,
    numbers: BTreeMap<Arc<[Position]>, u64>,
}

impl ManyWalk {
    fn new(paths: Arc<ManyPaths>) -> Self {
        let walk = Self {
            paths,
            met: RefCell::default(),
        };
        // `0` names no path.
        walk.number(Vec::new());
        walk
    }

    fn number(&self, mut set: Vec<Position>) -> u64 {
        set.sort_unstable();
        set.dedup();
        let met = &mut *self.met.borrow_mut();
        if let Some(&number) = met.numbers.get(&set[..]) {
            return number;
        }
        let set: Arc<[Position]> = set.into();
        let number = met.sets.len() as u64;
        met.sets.push(Arc::clone(&set));
        met.numbers.insert(set, number);
        number
    }

    fn set(&self, state: u64) -> Arc<[Position]> {
        let at = usize::try_from(state).unwrap_or(0);
        Arc::clone(&self.met.borrow().sets[at])
    }

    fn path(&self, id: usize) -> &[AzaJsonPathSegment<'static>] {
        &self.paths.paths[id]
    }

    /// The positions reached by `step`, which says where a position goes on to.
    fn onward(
        &self,
        state: u64,
        step: impl Fn(&[AzaJsonPathSegment<'static>], usize) -> [Option<usize>; 2],
    ) -> u64 {
        let set = self.set(state);
        let reached = set.iter().flat_map(|&(id, at)| {
            let next = step(self.path(id), at);
            next.into_iter().flatten().map(move |at| (id, at))
        });
        self.number(reached.collect())
    }
}

fn spells_key(segment: Option<&AzaJsonPathSegment<'_>>) -> bool {
    matches!(
        segment,
        Some(AzaJsonPathSegment::Key(_) | AzaJsonPathSegment::Token(_))
    )
}

impl Follow for ManyWalk {
    fn root(&self) -> u64 {
        self.number((0..self.paths.paths.len()).map(|id| (id, 0)).collect())
    }

    fn child(&self, state: u64, label: Label<'_, '_>) -> u64 {
        self.onward(state, |path, at| successors(path, at, label))
    }

    fn child_key(&self, state: u64, key: &[u8]) -> u64 {
        self.onward(state, |path, at| match path.get(at) {
            Some(AzaJsonPathSegment::AnyDepth) => [
                Some(at),
                path.get(at + 1)
                    .filter(|next| next.matches_key(key))
                    .map(|_| at + 2),
            ],
            Some(segment) => [segment.matches_key(key).then_some(at + 1), None],
            None => [None, None],
        })
    }

    fn child_superseded(&self, state: u64, label: Label<'_, '_>) -> u64 {
        self.onward(state, |path, at| {
            // The last segment a step went through is the one that named the member.
            successors(path, at, label).map(|next| {
                next.filter(|&next| next == at || !spells_key(path.get(next.saturating_sub(1))))
            })
        })
    }

    fn steps_fixed(&self, state: u64) -> bool {
        self.set(state).iter().any(|&(id, at)| {
            let path = self.path(id);
            spells_key(path.get(at))
                || path.get(at) == Some(&AzaJsonPathSegment::AnyDepth)
                    && spells_key(path.get(at + 1))
        })
    }

    fn pick(&self, _: u64, _: bool) -> Pick<'_> {
        Pick::All
    }

    fn items(&self, _: u64) -> Option<u64> {
        None
    }

    fn unspelled(&self, _: u64) -> Option<(u64, u64)> {
        None
    }

    fn done(&self, state: u64) -> bool {
        let mut set = self.set(state).to_vec().into_iter();
        set.any(|(id, at)| terminal(self.path(id), at))
    }

    fn dead(&self, state: u64) -> bool {
        let set = self.set(state);
        // A path that was followed to its end ends here.
        set.is_empty()
    }

    fn hits(&self, state: u64) -> AzaJsonSelectorIds {
        let mut ids = AzaJsonSelectorIds::default();
        let mut last = None;
        for &(id, at) in &*self.set(state) {
            if last != Some(id) && terminal(self.path(id), at) {
                ids.push(id);
                last = Some(id);
            }
        }
        ids
    }
}

/// The segments of `path` that may be matched once `label` follows its first `at` segments.
fn successors(
    path: &[AzaJsonPathSegment<'_>],
    at: usize,
    label: Label<'_, '_>,
) -> [Option<usize>; 2] {
    // AnyDepth either consumes this label itself or consumes nothing before its next segment.
    match path.get(at) {
        Some(AzaJsonPathSegment::AnyDepth) => [
            Some(at),
            path.get(at + 1)
                .filter(|next| next.matches(label))
                .map(|_| at + 2),
        ],
        Some(segment) => [segment.matches(label).then_some(at + 1), None],
        None => [None, None],
    }
}

#[cfg(test)]
mod tests {
    use super::{Follow, ManyPaths, ManyWalk, Paths};
    use crate::{
        AzaJsonString,
        selector::{AzaJsonKeyPattern, AzaJsonPathSegment as Seg, Label, bit_selector},
    };
    use alloc::{format, sync::Arc, vec::Vec};

    /// The two forms name the same values along every walk.
    #[test]
    fn many_paths_are_followed_as_few_are() {
        let mut state = 0x9E37_79B9_7F4A_7C15_u64;
        let mut roll = |n: u64| {
            state ^= state << 13;
            state ^= state >> 7;
            state ^= state << 17;
            state % n
        };
        let name = |n: u64| AzaJsonString::from(format!("k{n}"));
        let mut met = 0;
        for _ in 0..2_000 {
            let paths: Vec<Vec<Seg<'static>>> = (0..1 + roll(4))
                .map(|_| {
                    let mut path: Vec<Seg<'static>> = Vec::new();
                    for _ in 0..roll(4) {
                        let next = match roll(7) {
                            0 => Seg::Any,
                            1 if path.last() != Some(&Seg::AnyDepth) => Seg::AnyDepth,
                            2 => Seg::Index(roll(2) as usize),
                            3 => Seg::Token(AzaJsonString::from("1")),
                            4 => Seg::KeyPattern(AzaJsonKeyPattern::Prefix("k".into())),
                            _ => Seg::Key(name(roll(3))),
                        };
                        path.push(next);
                    }
                    path
                })
                .collect();
            let few = bit_selector(&paths).expect("few");
            let many = ManyWalk::new(Arc::new(ManyPaths::of(&paths)));
            let (mut a, mut b) = (few.root(), many.root());
            for _ in 0..5 {
                assert_eq!(few.done(a), many.done(b), "{paths:?}");
                assert_eq!(few.dead(a), many.dead(b), "{paths:?}");
                assert_eq!(few.steps_fixed(a), many.steps_fixed(b), "{paths:?}");
                assert_eq!(few.hits(a), many.hits(b), "{paths:?}");
                met += usize::from(few.done(a));
                let key = name(roll(3));
                let label = if roll(4) == 0 {
                    Label::Index(roll(2) as usize)
                } else {
                    Label::Key(&key)
                };
                (a, b) = match (roll(4), label) {
                    (0, _) => (
                        few.child_superseded(a, label),
                        many.child_superseded(b, label),
                    ),
                    (1, Label::Key(key)) => (
                        few.child_key(a, key.bytes()),
                        many.child_key(b, key.bytes()),
                    ),
                    _ => (few.child(a, label), many.child(b, label)),
                };
            }
        }
        assert!(met > 1_000, "{met} matches");
    }

    #[test]
    fn paths_past_64_positions_take_the_other_form() {
        let path = |n: usize| -> Vec<Seg<'static>> { (0..n).map(Seg::Index).collect() };
        assert!(matches!(Paths::of(&[path(63)]), Paths::Few(_)));
        assert!(matches!(Paths::of(&[path(64)]), Paths::Many(_)));
    }
}
