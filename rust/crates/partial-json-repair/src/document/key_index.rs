//! Key to member position for an object wider than `INDEXED`, open or closed.
//!
//! Why not a `BTreeMap` keyed by the string: every step of its walk is a byte comparison call
//! (`memcmp`), and a wide object pays two walks per member (duplicate check, then claim); that was
//! the largest share of a release profile of wide objects. Here the tree is keyed by a [`Probe`] of
//! integers (the first and last eight bytes and the length), so a walk compares integers inline,
//! and keys sharing a probe share a bucket compared by bytes.
//!
//! Why the bucket turns into a byte-ordered tree past `INDEXED` keys: keys are attacker-chosen
//! input. Many keys with the same ends and length are cheap to craft; a scanned or sorted-`Vec`
//! bucket would make them quadratic, while a tree keeps today's ordered worst case. No hash is
//! involved, so nothing an input predicts can degrade it (rust/AGENTS.md: bounds hold in the worst
//! case).
//!
//! Lookup order is [`key_order`]: probe first, then bytes. Not lexicographic, which nothing needs:
//! the closed object's sorted `member_index` and its binary search use the same function, so the
//! open index can hand its order to close without re-sorting.

use super::store::INDEXED;
use crate::AzaJsonString;
use alloc::collections::BTreeMap;
use alloc::collections::btree_map::Entry;
use alloc::vec::Vec;
use core::cmp::Ordering;

/// First eight bytes, last eight bytes (big-endian, zero-padded) and length: distinct for almost
/// every pair of real keys, and comparable without touching the rest of the string.
pub(crate) type Probe = (u64, u64, usize);

pub(crate) fn probe(bytes: &[u8]) -> Probe {
    // Runs on every comparison of a sort, so no copy: a full word loads directly, and a short key
    // (the usual case) shifts its bytes in. A padded-array copy compiled to a `memcpy` call per
    // probe and was the top cost of closing wide objects.
    let word = |part: &[u8]| match <[u8; 8]>::try_from(part) {
        Ok(full) => u64::from_be_bytes(full),
        Err(_) => {
            // Under eight bytes: at most one 4-, one 2- and one 1-byte load by the length's bits,
            // not a loop over every byte.
            let length = part.len();
            let mut packed = 0u64;
            let mut at = 0;
            if length & 4 != 0 {
                packed = u64::from(
                    part.get(..4)
                        .and_then(|four| <[u8; 4]>::try_from(four).ok())
                        .map_or(0, u32::from_be_bytes),
                );
                at = 4;
            }
            if length & 2 != 0 {
                let two = part
                    .get(at..at + 2)
                    .and_then(|two| <[u8; 2]>::try_from(two).ok());
                packed = (packed << 16) | u64::from(two.map_or(0, u16::from_be_bytes));
                at += 2;
            }
            if length & 1 != 0 {
                packed = (packed << 8) | u64::from(part.get(at).copied().unwrap_or(0));
            }
            // An empty key shifts by 64, which `checked_shl` turns into the zero word it is.
            let shift = u32::try_from(8 * (8 - part.len())).unwrap_or(64);
            packed.checked_shl(shift).unwrap_or(0)
        }
    };
    let first = word(&bytes[..bytes.len().min(8)]);
    // Up to eight bytes the last eight ARE the first eight: reuse the word instead of building
    // the same one again, which halves the probe cost for short keys (most keys).
    let last = if bytes.len() <= 8 {
        first
    } else {
        word(&bytes[bytes.len() - 8..])
    };
    (first, last, bytes.len())
}

/// A key's first four bytes, big-endian and zero-padded: the top half of its probe's first word,
/// so ordering by it never contradicts [`key_order`]. Loaded directly, without the whole probe,
/// because a sort calls it on every comparison.
pub(crate) fn prefix(bytes: &[u8]) -> u32 {
    match bytes.first_chunk::<4>() {
        Some(four) => u32::from_be_bytes(*four),
        None => {
            let mut padded = [0u8; 4];
            padded[..bytes.len()].copy_from_slice(bytes);
            u32::from_be_bytes(padded)
        }
    }
}

/// The one order of indexed keys, open and closed: probe, then bytes.
pub(crate) fn key_order(a: &[u8], b: &[u8]) -> Ordering {
    probe(a).cmp(&probe(b)).then_with(|| a.cmp(b))
}

#[derive(Clone, Debug)]
enum Bucket {
    /// The usual case: one key per probe, stored inline so a member allocates nothing.
    One(AzaJsonString<'static>, usize),
    /// Up to `INDEXED` keys sharing a probe, kept sorted by bytes so `positions` emits
    /// [`key_order`] without sorting.
    Few(Vec<(AzaJsonString<'static>, usize)>),
    /// More: a byte-ordered tree, so crafted collisions stay logarithmic.
    Many(BTreeMap<AzaJsonString<'static>, usize>),
}

/// The fallback tier: ordered by [`key_order`], logarithmic whatever keys an input crafts. It owns
/// copies of its keys: only keys crafted to collide (or past a 16-bit member count) reach it, so
/// the copy is paid under attack, never by ordinary objects.
#[derive(Clone, Debug, Default)]
struct Ordered {
    map: BTreeMap<Probe, Bucket>,
}

impl Ordered {
    pub(crate) fn get(&self, key: &AzaJsonString<'_>) -> Option<usize> {
        match self.map.get(&probe(key.bytes()))? {
            Bucket::One(k, at) => (k == key).then_some(*at),
            Bucket::Few(keys) => keys.iter().find(|(k, _)| k == key).map(|&(_, at)| at),
            Bucket::Many(keys) => keys.get(key).copied(),
        }
    }

    /// The position already held by `key`, or `None` after recording `at` for it: one walk.
    pub(crate) fn claim(&mut self, key: &AzaJsonString<'_>, at: usize) -> Option<usize> {
        let bucket = match self.map.entry(probe(key.bytes())) {
            Entry::Vacant(slot) => {
                slot.insert(Bucket::One(key.clone().into_owned(), at));
                return None;
            }
            Entry::Occupied(slot) => slot.into_mut(),
        };
        match bucket {
            Bucket::One(held, position) if held.bytes() == key.bytes() => Some(*position),
            Bucket::One(..) => {
                // An empty Vec does not allocate, so the placeholder costs nothing.
                if let Bucket::One(held, position) =
                    core::mem::replace(bucket, Bucket::Few(Vec::new()))
                {
                    let mut keys = alloc::vec![(held, position), (key.clone().into_owned(), at)];
                    keys.sort_by(|a, b| a.0.bytes().cmp(b.0.bytes()));
                    *bucket = Bucket::Few(keys);
                }
                None
            }
            Bucket::Few(keys) => match keys.binary_search_by(|(k, _)| k.bytes().cmp(key.bytes())) {
                Ok(found) => Some(keys[found].1),
                Err(place) if keys.len() < INDEXED => {
                    keys.insert(place, (key.clone().into_owned(), at));
                    None
                }
                Err(_) => {
                    let mut many: BTreeMap<_, _> = keys.drain(..).collect();
                    many.insert(key.clone().into_owned(), at);
                    *bucket = Bucket::Many(many);
                    None
                }
            },
            Bucket::Many(keys) => match keys.entry(key.clone().into_owned()) {
                Entry::Occupied(found) => Some(*found.get()),
                Entry::Vacant(slot) => {
                    slot.insert(at);
                    None
                }
            },
        }
    }

    /// Points an already claimed `key` at `at`: the claim it holds belonged to a member that was
    /// dropped after its duplicate check.
    pub(crate) fn reassign(&mut self, key: &AzaJsonString<'_>, at: usize) {
        match self.map.get_mut(&probe(key.bytes())) {
            Some(Bucket::One(held, position)) if held.bytes() == key.bytes() => *position = at,
            Some(Bucket::Few(keys)) => {
                if let Some(entry) = keys
                    .iter_mut()
                    .find(|(held, _)| held.bytes() == key.bytes())
                {
                    entry.1 = at;
                }
            }
            Some(Bucket::Many(keys)) => {
                keys.insert(key.clone().into_owned(), at);
            }
            _ => {}
        }
    }
}

/// Slots one lookup may probe before the object moves to [`Ordered`]. Ordinary keys almost never
/// probe more than a few; only keys sharing a probe, or crafted to collide under the fixed mix,
/// reach this, and each lookup before the switch costs at most this many steps, so the total stays
/// linear and the tree's worst case holds after it.
pub(crate) const PROBE_LIMIT: usize = 32;

/// Empty slot marker; entry indices stay far below it (a member count fits `u32`).
const EMPTY: u32 = u32::MAX;

/// The usual tier: open addressing over entries in insertion order. Why: the ordered tree walked
/// about `log n` nodes per claim and was a third of a wide object's scan time; a hash answers in
/// one or two probes. Why no secret seed: the core is `no_std` with no entropy source, so the mix
/// is fixed and an input can craft collisions; `PROBE_LIMIT` turns those into the ordered tier
/// instead of a quadratic walk (rust/AGENTS.md: bounds hold in the worst case).
///
/// Why entries hold member numbers, not keys: the keys already sit in the object's own nodes, so a
/// copy here was a second store of each key, and a borrowed copy tied the index (and with it all
/// paused scan state) to the input's lifetime. A lookup reads a member's bytes through `keys`.
/// An entry can go stale (its member dropped after the check, another key later at that number):
/// it then only matches when the query equals the key now at that number, which is the right
/// answer, so no drop path needs to clean the table; a member not on the stack yet reads `None`
/// and matches nothing.
#[derive(Clone, Debug, Default)]
struct Hashed {
    /// Entry index per slot, or `EMPTY`; length is zero or a power of two at least twice the
    /// entries, so a probe run always ends.
    slots: Vec<u32>,
    /// Member number and full probe (kept to regrow without rereading the bytes).
    entries: Vec<(usize, Probe)>,
}

/// Where a lookup ended: the entry holding the key, or the empty slot it would take.
enum Found {
    Entry(usize),
    Vacant(usize),
    /// The probe run passed `PROBE_LIMIT`.
    TooLong,
}

pub(crate) fn mix((first, last, length): Probe) -> u64 {
    (first ^ last.rotate_left(29) ^ (length as u64).rotate_left(51))
        .wrapping_mul(0x9e37_79b9_7f4a_7c15)
}

impl Hashed {
    fn find<'k>(
        &self,
        key: &[u8],
        probed: Probe,
        keys: &impl Fn(usize) -> Option<&'k [u8]>,
    ) -> Found {
        if self.slots.is_empty() {
            return Found::Vacant(0);
        }
        let mask = self.slots.len() - 1;
        let mut slot = (mix(probed) >> 32) as usize & mask;
        for _ in 0..PROBE_LIMIT {
            let held = self.slots[slot];
            if held == EMPTY {
                return Found::Vacant(slot);
            }
            let (member, h) = self.entries[held as usize];
            if h == probed && keys(member) == Some(key) {
                return Found::Entry(held as usize);
            }
            slot = (slot + 1) & mask;
        }
        Found::TooLong
    }

    /// Rebuilds the slots for the current entries at a size keeping the load under half.
    fn rebuild(&mut self) {
        let size = (self.entries.len() * 2).next_power_of_two().max(32);
        self.slots.clear();
        self.slots.resize(size, EMPTY);
        let mask = size - 1;
        for (index, &(_, probed)) in self.entries.iter().enumerate() {
            let mut slot = (mix(probed) >> 32) as usize & mask;
            while self.slots[slot] != EMPTY {
                slot = (slot + 1) & mask;
            }
            self.slots[slot] = index as u32;
        }
    }

    /// The ordered tier holding every live entry: one whose member is on the stack and still
    /// spells the key it was filed under (stale and pending entries are dropped).
    fn ordered<'k>(self, keys: &impl Fn(usize) -> Option<&'k [u8]>) -> Ordered {
        let mut ordered = Ordered::default();
        for (member, probed) in self.entries {
            if let Some(bytes) = keys(member).filter(|bytes| probe(bytes) == probed) {
                ordered.claim(
                    &AzaJsonString::from_wtf8(alloc::borrow::Cow::Borrowed(bytes)),
                    member,
                );
            }
        }
        ordered
    }
}

#[derive(Clone, Debug)]
enum Tier {
    Hashed(Hashed),
    Ordered(Ordered),
}

impl Default for Tier {
    fn default() -> Self {
        Self::Hashed(Hashed::default())
    }
}

/// The index of one wide object. Every method takes `keys`, the object's member key bytes by
/// member number (`None` for a member not on the stack): the index itself stores no key text in
/// its usual tier.
#[derive(Clone, Debug, Default)]
pub(crate) struct KeyIndex {
    tier: Tier,
}

impl KeyIndex {
    pub(crate) fn get<'k>(
        &self,
        key: &AzaJsonString<'_>,
        keys: &impl Fn(usize) -> Option<&'k [u8]>,
    ) -> Option<usize> {
        match &self.tier {
            Tier::Hashed(table) => match table.find(key.bytes(), probe(key.bytes()), keys) {
                Found::Entry(index) => Some(table.entries[index].0),
                Found::Vacant(_) => None,
                // Inserts switch tiers before a run gets this long, so no stored key lies past it.
                Found::TooLong => None,
            },
            Tier::Ordered(ordered) => ordered.get(key),
        }
    }

    /// The position already held by `key`, or `None` after recording `at` for it: one lookup.
    pub(crate) fn claim<'k>(
        &mut self,
        key: &AzaJsonString<'_>,
        at: usize,
        keys: &impl Fn(usize) -> Option<&'k [u8]>,
    ) -> Option<usize> {
        let Tier::Hashed(table) = &mut self.tier else {
            let Tier::Ordered(ordered) = &mut self.tier else {
                unreachable!("two tiers")
            };
            return ordered.claim(key, at);
        };
        let probed = probe(key.bytes());
        if (table.entries.len() + 1) * 2 > table.slots.len() {
            table.rebuild();
        }
        match table.find(key.bytes(), probed, keys) {
            Found::Entry(index) => Some(table.entries[index].0),
            Found::Vacant(slot) => {
                table.slots[slot] = table.entries.len() as u32;
                table.entries.push((at, probed));
                None
            }
            Found::TooLong => {
                let mut ordered = core::mem::take(table).ordered(keys);
                let prior = ordered.claim(key, at);
                self.tier = Tier::Ordered(ordered);
                prior
            }
        }
    }

    /// Points an already claimed `key` at `at`. Only the ordered tier keeps claims by key; the
    /// hashed tier reads live bytes, so a dropped member's claim already matches nothing.
    pub(crate) fn reassign(&mut self, key: &AzaJsonString<'_>, at: usize) {
        if let Tier::Ordered(ordered) = &mut self.tier {
            ordered.reassign(key, at);
        }
    }
}

#[cfg(test)]
mod tests {
    use super::{KeyIndex, probe};
    use crate::AzaJsonString;
    use alloc::format;

    /// The probe must equal the zero-padded big-endian words it replaced at every length, or
    /// recovery's index and the document's lookups would order the same keys differently.
    #[test]
    fn probe_words_equal_the_padded_big_endian_reading() {
        let padded = |part: &[u8]| {
            let mut word = [0u8; 8];
            word[..part.len()].copy_from_slice(part);
            u64::from_be_bytes(word)
        };
        let source = b"\x01\xfeabcdefghijklmnop";
        for length in 0..=source.len() {
            let bytes = &source[..length];
            let expected = (
                padded(&bytes[..length.min(8)]),
                padded(&bytes[length.saturating_sub(8)..]),
                length,
            );
            assert_eq!(probe(bytes), expected, "length {length}");
        }
    }

    // Same first and last eight bytes and length, so every key lands in one bucket and the bucket
    // must outgrow `INDEXED` into a tree without losing or duplicating a key.
    fn colliding(n: usize) -> AzaJsonString<'static> {
        AzaJsonString::Text(format!("aaaaaaaa{n:04}zzzzzzzz").into())
    }

    #[test]
    fn colliding_keys_stay_findable_and_unique_past_the_bucket_limit() {
        // The object's members, which the index reads by member number instead of storing.
        let members: alloc::vec::Vec<_> = (0..40).map(colliding).collect();
        let keys = |m: usize| members.get(m).map(AzaJsonString::bytes);
        let mut index = KeyIndex::default();
        for n in 0..40 {
            assert_eq!(
                index.claim(&colliding(n), n, &keys),
                None,
                "key {n} claimed fresh"
            );
        }
        for n in 0..40 {
            assert_eq!(index.get(&colliding(n), &keys), Some(n));
            assert_eq!(
                index.claim(&colliding(n), 99, &keys),
                Some(n),
                "repeat keeps its position"
            );
        }
    }
}
