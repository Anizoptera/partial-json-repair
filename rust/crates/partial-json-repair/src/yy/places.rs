//! Where the members of lists and objects stand, once a caller has looked for many.
//!
//! Values stand in reading order, which costs a read nothing and makes a lookup walk every member in
//! front of the answer. For one lookup that walk is the cheapest there is. A caller who asks for each of
//! `n` members would pay `n * n / 2` steps, so walks are added up, and once they cost as much as finding
//! all places, one pass finds them all. A caller thus never pays more than about twice the better choice,
//! and nobody has to know or say in advance how often a value will be read.

use alloc::boxed::Box;
use alloc::vec::Vec;
use core::num::NonZeroUsize;
use core::sync::atomic::{AtomicPtr, Ordering};

use super::{Doc, FLAGS, Kind, SharedDoc, Val, foreseen, holds_children};
use crate::document::key_index::{PROBE_LIMIT, mix, same_name};

/// A walk over so few members costs less than a table does.
pub(crate) const FEW: usize = 16;

/// Walked members per value of the document at which the table is built: to find a place takes that many
/// times the work of walking past a member.
const WALKS: usize = 4;

/// One word: an odd one is twice how many members were walked, and one; an even one leads to the table. So one
/// look at one bit tells whether there is a table.
#[derive(Debug)]
pub(super) struct Places(AtomicPtr<Table>);

/// No member was walked yet.
const NEW: *mut Table = core::ptr::without_provenance_mut(1);

impl Default for Places {
    #[inline(always)]
    fn default() -> Self {
        Self(AtomicPtr::new(NEW))
    }
}

/// A copy is read by someone else, and what they will look for nobody knows.
impl Clone for Places {
    fn clone(&self) -> Self {
        Self::default()
    }
}

impl Drop for Places {
    #[inline]
    fn drop(&mut self) {
        let held = *self.0.get_mut();
        if is_table(held) {
            free(held);
        }
    }
}

#[derive(Debug)]
struct Table {
    /// What is known of each value of the document.
    of: Vec<Known>,
    /// The parts of the lists and objects, one after the other: of a list its items in order, of an object a
    /// hash table of its members. The first item's `print` says which is the last.
    members: Vec<Member>,
}

/// What a table knows of a value: of a list or object where its own part of the table starts, of a number
/// its double, once somebody read it.
///
/// A list and an object are told by the first bits of doubles that are no number, and no text spells one of
/// those. So one look tells what a value is and where to go on, where its kind stood in another place of
/// memory than its part of the table.
///
/// Why the number: a caller who comes back to a value reads the same digits again, and that took as long as
/// to find them.
#[cfg(target_has_atomic = "64")]
#[derive(Debug)]
struct Known(core::sync::atomic::AtomicU64);
/// Where no 64 bits can be written at once, no number is remembered.
#[cfg(not(target_has_atomic = "64"))]
#[derive(Debug)]
struct Known(u64);

impl Known {
    const NOTHING: u64 = u64::MAX;
    /// The first sixteen bits of what is known of a list. The last 32 are where its part starts.
    const LIST: u64 = 0xfff8;
    /// The same of an object. The five bits in front of the start are how far to the right a print is to be
    /// moved to be a slot.
    const OBJECT: u64 = 0xfffc;

    fn list(start: usize) -> Self {
        Self::new(Self::LIST << 48 | start as u64)
    }

    /// Of an object whose part has so many `slots`, a power of two and more than one.
    fn object(start: usize, slots: usize) -> Self {
        let shift = u64::from(u32::BITS - slots.trailing_zeros());
        Self::new(Self::OBJECT << 48 | shift << 32 | start as u64)
    }

    fn new(known: u64) -> Self {
        Self(known.into())
    }

    #[inline(always)]
    fn get(&self) -> u64 {
        // Each word is whole in itself, and what it leads to was there before the table was shown.
        #[cfg(target_has_atomic = "64")]
        return self.0.load(Ordering::Relaxed);
        #[cfg(not(target_has_atomic = "64"))]
        return self.0;
    }

    /// Everybody who reads a number finds the same double, so it does not matter who is last.
    #[inline(always)]
    fn number(&self, _double: f64) {
        #[cfg(target_has_atomic = "64")]
        self.0.store(_double.to_bits(), Ordering::Relaxed);
    }
}

/// A member of an object: the print of its name, which tells it from nearly every other, and the place of
/// its value, right behind its name's. That place is 0 where no member is: there stands the root. An item
/// of a list has no name, and only the first one a `print`.
#[derive(Clone, Copy, Debug, Default)]
struct Member {
    print: u32,
    value: u32,
}

impl Places {
    /// The document is about to change.
    #[inline]
    pub(super) fn forget(&mut self) {
        let held = core::mem::replace(self.0.get_mut(), NEW);
        if is_table(held) {
            free(held);
        }
    }

    /// The table, if there is one.
    #[inline(always)]
    fn table(&self, doc: &Doc) -> Option<&Table> {
        self.table_at(self.0.load(Ordering::Acquire), doc)
    }

    /// The table, where `held`, just read from here, leads to it.
    #[inline(always)]
    fn table_at(&self, held: *mut Table, doc: &Doc) -> Option<&Table> {
        if is_table(held) {
            // SAFETY: an even address is a table's, published whole. Only `&mut self` frees it.
            let table = unsafe { &*held };
            debug_assert_eq!(
                table.of.len(),
                doc.vals.len(),
                "a change that kept the places"
            );
            return Some(table);
        }
        None
    }

    /// The table, or `None` where walking past `members` more is still the cheaper choice.
    #[inline]
    fn after(&self, members: usize, doc: &Doc) -> Option<&Table> {
        self.table(doc).or_else(|| self.walk_or_build(members, doc))
    }

    #[cold]
    fn walk_or_build(&self, members: usize, doc: &Doc) -> Option<&Table> {
        let held = self.0.load(Ordering::Acquire);
        // Another thread may have built it since the caller looked.
        if let Some(table) = self.table_at(held, doc) {
            return Some(table);
        }
        let walked = (held.addr() >> 1) + members;
        let build = walked > WALKS * doc.vals.len() && u32::try_from(2 * doc.vals.len()).is_ok();
        let next = if build {
            Box::into_raw(Box::new(Table::of(doc)))
        } else {
            core::ptr::without_provenance_mut(walked << 1 | 1)
        };
        // Another thread may have been first. A lost count only delays the table.
        match self
            .0
            .compare_exchange(held, next, Ordering::AcqRel, Ordering::Acquire)
        {
            // SAFETY: published just now; see `after`.
            Ok(_) => build.then(|| unsafe { &*next }),
            Err(theirs) => {
                if build {
                    free(next);
                }
                // SAFETY: as above.
                is_table(theirs).then(|| unsafe { &*theirs })
            }
        }
    }
}

#[inline(always)]
fn is_table(held: *mut Table) -> bool {
    held.addr() & 1 == 0
}

/// `held` is a table, and the caller holds the only way to it.
#[cold]
fn free(held: *mut Table) {
    // SAFETY: a table's address came from `Box::into_raw`.
    drop(unsafe { Box::from_raw(held) });
}

#[expect(
    clippy::cast_possible_truncation,
    reason = "no table is built over more values than half of `u32`"
)]
impl Table {
    fn of(doc: &Doc) -> Self {
        let mut table = Self {
            of: (doc.vals.iter())
                .map(|_| Known::new(Known::NOTHING))
                .collect(),
            members: Vec::new(),
        };
        for (at, val) in doc.vals.iter().enumerate() {
            let len = (val.tag >> 8) as usize;
            if !holds_children(val.tag) || len == 0 {
                continue;
            }
            if val.tag as u8 & !FLAGS == Kind::Object as u8 {
                let (start, slots) = (table.members.len(), slots_for(len));
                table.members.resize(start + slots, Member::default());
                if hash_names(doc, at, len, &mut table.members[start..]) {
                    table.of[at] = Known::object(start, slots);
                } else {
                    table.members.truncate(start);
                }
            } else if !holds_no_containers(*val) {
                table.of[at] = Known::list(table.members.len());
                let mut item = at + 1;
                for nth in 0..len {
                    table.members.push(Member {
                        print: if nth == 0 { len as u32 - 1 } else { 0 },
                        value: item as u32,
                    });
                    item = doc.next(item);
                }
            }
        }
        table
    }

    /// Member `at` of all parts.
    ///
    /// # Safety
    /// It belongs to a part of a value, as `of` tells.
    #[inline(always)]
    unsafe fn member(&self, at: usize) -> Member {
        debug_assert!(at < self.members.len());
        // SAFETY: a part is noted once all of it stands in `members`, which nothing is taken from.
        unsafe { *self.members.get_unchecked(at) }
    }

    /// Where item `nth` of the list at `at` stands, 0 behind its end. `None`: it is to be walked, or is no
    /// list.
    #[inline(always)]
    fn item(&self, at: usize, nth: usize) -> Option<usize> {
        let known = self.of[at].get();
        if known >> 48 != Known::LIST {
            return None;
        }
        let start = known as u32 as usize;
        // SAFETY: a list with a part has a first item, and `nth` is not behind the last.
        unsafe {
            if nth > self.member(start).print as usize {
                return Some(0);
            }
            Some(self.member(start + nth).value as usize)
        }
    }

    /// Where the value of the member `name` stands in the object at `at`, 0 where none is. `None`: it is to be
    /// walked, or is no object.
    #[inline(always)]
    fn value(&self, doc: &Doc, at: usize, name: Name<'_>) -> Option<usize> {
        let known = self.of[at].get();
        if known >> 48 != Known::OBJECT {
            return None;
        }
        let (start, shift) = (known as u32 as usize, (known >> 32) as u32 % u32::BITS);
        let print = name.print();
        let mut slot = Name::slot(print, shift);
        loop {
            // SAFETY: a print moved by `shift` is a slot of this object.
            let member = unsafe { self.member(start + slot as usize) };
            let value = member.value as usize;
            // SAFETY: the name in front of a value of this document, which a table never outlives a change of.
            let reads = || doc.reads(unsafe { doc.val(value - 1) }, name);
            // At most half of the slots are taken, so the search ends at a free one.
            if value == 0 || member.print == print && (print & Name::HASHED == 0 || reads()) {
                return Some(value);
            }
            slot = (slot + 1) & (u32::MAX >> shift);
        }
    }
}

/// Whether each item of the list `own` is one value: then item `n` stands `n` behind the first.
#[inline(always)]
fn holds_no_containers(own: Val) -> bool {
    own.payload == (own.tag >> 8) + 1
}

/// `at`, foreseen where a branch leads to it: chosen by a computation instead, each member waited for the
/// size of the one before it, and a pointer of six steps took a tenth more cycles.
#[inline(always)]
fn foreseen_at(at: usize) -> usize {
    foreseen(core::ptr::without_provenance_mut(at)).addr()
}

/// How many slots the keys of so many members share.
fn slots_for(members: usize) -> usize {
    (2 * members).next_power_of_two()
}

/// Whether each name found a slot near its own. Names made to collide do not, and such an object is walked.
#[expect(
    clippy::cast_possible_truncation,
    reason = "no table is built over more values than half of `u32`"
)]
fn hash_names(doc: &Doc, object: usize, len: usize, slots: &mut [Member]) -> bool {
    let shift = u32::BITS - slots.len().trailing_zeros();
    let mut at = object + 1;
    for _ in 0..len {
        // The last member of an object still open may have no value yet.
        if at + 1 >= doc.vals.len() {
            return false;
        }
        let name = doc.bytes(at);
        let print = Name::of(name).print();
        let Some(slot) = (0..PROBE_LIMIT)
            .map(|step| (Name::slot(print, shift) as usize + step) & (slots.len() - 1))
            .find(|&slot| {
                let Member { print: own, value } = slots[slot];
                value == 0 || own == print && doc.bytes(value as usize - 1) == name
            })
        else {
            return false;
        };
        // A repeated name means its last member.
        let value = at as u32 + 1;
        slots[slot] = Member { print, value };
        at = doc.next(at + 1);
    }
    true
}

/// A name to look for. Its first eight bytes stand in one word, so a key is compared without a loop over
/// its bytes and without a call, which would cost more than the comparison: most keys are no longer.
#[derive(Clone, Copy)]
pub(crate) struct Name<'k> {
    bytes: &'k [u8],
    first: u64,
}

impl<'k> Name<'k> {
    /// Inlined up to the caller, whose name is mostly a constant: then nothing of this is left to do.
    #[inline(always)]
    pub(crate) fn of(bytes: &'k [u8]) -> Self {
        let first = if let Some(eight) = bytes.first_chunk::<8>() {
            u64::from_le_bytes(*eight)
        } else if let (Some(low), Some(high)) = (bytes.first_chunk::<4>(), bytes.last_chunk::<4>())
        {
            let high = u64::from(u32::from_le_bytes(*high));
            u64::from(u32::from_le_bytes(*low)) | high << (8 * (bytes.len() - 4))
        } else {
            let rest = bytes.iter().rev();
            rest.fold(0, |word, &byte| word << 8 | u64::from(byte))
        };
        Self { bytes, first }
    }

    /// Its first eight bytes as one word, low byte first; those it does not have are zero.
    pub(super) const fn first_eight(&self) -> u64 {
        self.first
    }

    pub(super) const fn len(&self) -> usize {
        self.bytes.len()
    }

    /// Whether `other` starts with it.
    #[inline(always)]
    pub(crate) fn starts(self, other: &[u8]) -> bool {
        // A loop over bytes: names are short, and `starts_with` is a call.
        let same = self.bytes.iter().zip(other).all(|(a, b)| a == b);
        same && other.len() >= self.bytes.len()
    }

    /// What tells it from nearly every other name.
    ///
    /// One of up to four ASCII bytes, as so many keys are, from every other: it is those bytes, with its
    /// length in two of the bits no such byte needs. So the text of the member need not be looked at. Any other
    /// has the first bit set, and the rest is from the words a name is compared by, its first and last eight
    /// bytes and its length.
    #[expect(clippy::cast_possible_truncation, reason = "four bytes at most")]
    #[inline(always)]
    fn print(self) -> u32 {
        let len = self.bytes.len();
        if len.wrapping_sub(1) < 4 && self.first & 0x8080_8080 == 0 {
            let before = len as u32 - 1;
            return self.first as u32 | (before & 1) << 7 | (before >> 1) << 15;
        }
        let last = self.bytes.last_chunk::<8>();
        let last = last.map_or(self.first, |last| u64::from_le_bytes(*last));
        (mix((self.first, last, len)) >> 32) as u32 | Self::HASHED
    }

    const HASHED: u32 = 1 << 31;

    /// The slot a print is looked for from, where `shift` leaves as many bits as slots need.
    #[inline(always)]
    const fn slot(print: u32, shift: u32) -> u32 {
        print.wrapping_mul(0x9e37_79b9) >> shift
    }
}

impl Doc {
    /// Whether the member whose key stands at `at` has the name `name`.
    #[inline(always)]
    pub(crate) fn is_named(&self, at: usize, name: Name<'_>) -> bool {
        self.reads(self.vals[at], name)
    }

    /// Whether the string `own` reads `name`: most others are told by their length.
    #[inline(always)]
    pub(super) fn reads(&self, own: Val, name: Name<'_>) -> bool {
        if (own.tag >> 8) as usize != name.bytes.len() {
            return false;
        }
        if name.bytes.len().wrapping_sub(1) < 8 {
            return self.reads_short(own, name.first, name.bytes.len());
        }
        let start = own.payload as usize;
        same_name(&self.text[start..][..name.bytes.len()], name.bytes)
    }

    /// Whether the string `own`, of `len` bytes, 1 to 8, reads as those of `first`.
    #[inline(always)]
    fn reads_short(&self, own: Val, first: u64, len: usize) -> bool {
        let start = own.payload as usize;
        let eight = match self.text.get(start..).and_then(<[u8]>::first_chunk::<8>) {
            Some(eight) => u64::from_le_bytes(*eight),
            None => self.last_eight(start),
        };
        // What stands behind the string goes out at the top.
        (eight ^ first) << (64 - 8 * len) == 0
    }

    /// Whether the string `own` starts with `name`, of 1 to 8 bytes.
    #[inline(always)]
    pub(crate) fn starts_short(&self, own: Val, name: Name<'_>) -> bool {
        (own.tag >> 8) as usize >= name.len() && self.reads_short(own, name.first, name.len())
    }

    /// Where the value of the last of the `members` of the object at `at` stands that is named `name`, by a walk
    /// past all of them.
    #[inline(always)]
    pub(crate) fn last_named(
        &self,
        at: usize,
        members: usize,
        name: Name<'_>,
    ) -> Option<NonZeroUsize> {
        let len = name.len();
        let (mut from, mut left, mut found) = (at + 1, members, 0);
        macro_rules! last {
            ($is:expr) => {
                while let Some((key, next, behind)) = self.next_member(from, left, $is) {
                    (found, from, left) = (foreseen_at(key + 1), next, behind);
                }
            };
        }
        // Two loops: the names of most members are short, and to tell those takes no call.
        if len.wrapping_sub(1) < 8 {
            last!(|own: Val| {
                (own.tag >> 8) as usize == len && self.reads_short(own, name.first, len)
            });
        } else {
            last!(|own| self.reads(own, name));
        }
        NonZeroUsize::new(found)
    }

    /// The first member whose key `is` one looked for, of the `left` ones from the key at `from` on: where its
    /// key stands, where the next member's does and how many there are from that one on.
    ///
    /// The one loop past members of every walk: what it needs stays in registers, and each step is foreseen.
    #[inline(always)]
    pub(crate) fn next_member(
        &self,
        from: usize,
        mut left: usize,
        is: impl Fn(Val) -> bool,
    ) -> Option<(usize, usize, usize)> {
        let mut key = from;
        // Where the last key can stand that has a value.
        let last = self.vals.len().checked_sub(2)?;
        while left > 0 {
            if key > last {
                return None;
            }
            // SAFETY: `key` is at least two short of the end.
            let (name, value) = unsafe { (self.val(key), self.val(key + 1)) };
            let next = if holds_children(value.tag) {
                // A value still open is the last there is, so nothing is read behind it.
                key.wrapping_add(1).wrapping_add(value.payload as usize)
            } else {
                foreseen_at(key + 2)
            };
            left -= 1;
            if is(name) {
                return Some((key, next, left));
            }
            key = next;
        }
        None
    }

    /// The bytes from `start` on, fewer than eight, with zeros behind them.
    #[cold]
    #[inline(never)]
    fn last_eight(&self, start: usize) -> u64 {
        let rest = self.text.get(start..).unwrap_or_default().iter().rev();
        rest.fold(0, |word, &byte| word << 8 | u64::from(byte))
    }
}

impl SharedDoc {
    /// Number `at`, for a caller who looked for it; `None` where a double does not hold what it says, and for
    /// any other value.
    #[inline(always)]
    pub(crate) fn double_at(&self, at: usize) -> Option<f64> {
        let known = self.places.table(self).map(|table| &table.of[at]);
        if let Some(double) = known.map(|known| f64::from_bits(known.get()))
            && !double.is_nan()
        {
            return Some(double);
        }
        if self.kind(at) != Kind::Number {
            return self.written_double(at);
        }
        let double = self.short_integer(at).or_else(|| self.any_double(at));
        if let (Some(known), Some(double)) = (known, double) {
            known.number(double);
        }
        double
    }

    /// Double `at` of a value that was built, or of a word JSON has not.
    #[cold]
    #[inline(never)]
    fn written_double(&self, at: usize) -> Option<f64> {
        match self.kind(at) {
            Kind::Float => Some(f64::from_bits(self.number_bits(at))),
            Kind::NonJson => self.non_json(at).number(),
            _ => None,
        }
    }

    /// Never through memory: what a call writes there keeps all a lookup found from staying in registers.
    #[inline(never)]
    fn any_double(&self, at: usize) -> Option<f64> {
        match self.number_value(at) {
            crate::AzaJsonNumber::Double(double) => Some(double),
            crate::AzaJsonNumber::Exact(_) => None,
        }
    }

    /// Where item `nth` of the value at `at` stands, if that is a list and holds that many.
    #[inline(always)]
    pub(crate) fn item_at(&self, at: usize, nth: usize) -> Option<usize> {
        let table = self.places.table(self);
        if let Some(item) = table.and_then(|table| table.item(at, nth)) {
            return (item != 0).then_some(item);
        }
        let list = self.vals[at];
        if super::kind_of(list.tag) != Kind::Array {
            return None;
        }
        if nth >= (list.tag >> 8) as usize {
            return None;
        }
        Some(if holds_no_containers(list) {
            at + 1 + nth
        } else {
            self.item_among(at, nth)
        })
    }

    /// [`Self::item_at`] by a walk, or by the table where that was one walk too many.
    fn item_among(&self, at: usize, nth: usize) -> usize {
        if nth > FEW
            && let Some(table) = self.places.after(nth, self)
            && let Some(item) = table.item(at, nth)
        {
            return item;
        }
        (0..nth).fold(at + 1, |item, _| self.next(item))
    }

    /// Where the value of the last member named `name` stands, in the value at `at`, if that is an object.
    ///
    /// Only what a table answers stands in the caller. To walk the members takes a call's time many times over.
    #[inline(always)]
    pub(crate) fn value_of(&self, at: usize, name: Name<'_>) -> Option<usize> {
        let table = self.places.table(self);
        if let Some(value) = table.and_then(|table| table.value(self, at, name)) {
            return (value != 0).then_some(value);
        }
        // The root is nobody's member.
        self.value_met(at, name.bytes, name.first)
            .map(NonZeroUsize::get)
    }

    /// [`Self::value_of`] by a walk past the members, or by the table where that was one walk too many. All
    /// it is asked fits in registers.
    #[inline(never)]
    fn value_met(&self, at: usize, bytes: &[u8], first: u64) -> Option<NonZeroUsize> {
        if self.kind(at) != Kind::Object {
            return None;
        }
        let members = self.len(at);
        let name = Name { bytes, first };
        if members > FEW
            && let Some(table) = self.places.after(members, self)
            && let Some(value) = table.value(self, at, name)
        {
            return NonZeroUsize::new(value);
        }
        self.last_named(at, members, name)
    }
}

#[cfg(test)]
mod tests {
    use alloc::format;
    use alloc::string::String;
    use alloc::vec::Vec;

    use super::{FEW, Kind, Known, Name, Table};
    use crate::yy::Doc;

    /// Every width around the bound, flat and nested, with repeats: the table answers as a walk does.
    #[test]
    fn a_table_finds_what_a_walk_finds() {
        for members in [0, 1, FEW - 1, FEW, FEW + 1, 40, 300] {
            for value in ["1", "\"x\"", "[1,2]", "{\"k0\":[]}", "[]"] {
                let object: Vec<String> = (0..members)
                    .map(|nth| format!("\"k{}\":{value}", nth % 250))
                    .collect();
                let list = alloc::vec![value; members].join(",");
                let text = format!("[{{{}}},[{list}]]", object.join(","));
                let read = crate::parse(&*text).unwrap().value;
                let doc = read.yy_doc().expect("read in place");
                let (object, list) = (1, doc.next(1));
                let walked: Vec<_> = (0..members)
                    .filter_map(|nth| doc.item_at(list, nth))
                    .collect();
                assert_eq!(walked.len(), members);
                let named = |nth: usize| format!("k{nth}");
                let found: Vec<_> = (0..members + 2)
                    .map(|nth| doc.value_of(object, Name::of(named(nth).as_bytes())))
                    .collect();
                // Enough lookups for the table, which then answers.
                for _ in 0..40 {
                    for (nth, &item) in walked.iter().enumerate() {
                        assert_eq!(doc.item_at(list, nth), Some(item));
                    }
                    assert_eq!(doc.item_at(list, members), None);
                    for (nth, &at) in found.iter().enumerate() {
                        let name = named(nth);
                        assert_eq!(doc.value_of(object, Name::of(name.as_bytes())), at);
                    }
                }
                // And it answers for all but a list whose items need no finding.
                let table = Table::of(doc);
                for (nth, &item) in walked.iter().enumerate() {
                    let flat = !value.starts_with(['[', '{']) || value == "[]";
                    assert_eq!(table.item(list, nth), (!flat).then_some(item));
                }
                for (nth, &at) in found.iter().enumerate().take(members * 3) {
                    let name = named(nth);
                    let value = table.value(doc, object, Name::of(name.as_bytes()));
                    assert_eq!(value, Some(at.unwrap_or(0)), "{name}");
                }
                assert!(found.iter().take(members.min(250)).all(Option::is_some));
                assert!(found[members..].iter().all(Option::is_none) || members > 250);
            }
        }
    }

    /// Keys of every length, one byte apart at every place, each found and no other.
    #[test]
    fn a_name_is_told_from_one_that_differs_in_any_byte() {
        for len in 0..=40 {
            let name: String = "abcdefghijklmnopqrstuvwxyzABCDEFGHIJKLMN"[..len].into();
            let mut keys = alloc::vec![name.clone(), format!("{name}+")];
            for at in 0..len {
                let mut other = name.clone();
                other.replace_range(at..=at, "_");
                keys.push(other);
            }
            for wide in [false, true] {
                // Alone among few, or all of them in one object with a table.
                let objects = if wide {
                    alloc::vec![keys.clone()]
                } else {
                    keys.iter()
                        .map(|key| alloc::vec![name.clone(), key.clone()])
                        .collect()
                };
                for held in objects {
                    let members: Vec<_> = held
                        .iter()
                        .enumerate()
                        .map(|(nth, key)| format!("\"{key}\":[{nth}]"))
                        .collect();
                    let text = format!("{{{}}}", members.join(","));
                    let read = crate::parse(&*text).unwrap().value;
                    let doc = read.yy_doc().expect("read in place");
                    for _ in 0..12 {
                        for key in &keys {
                            let last = held.iter().rposition(|own| own == key);
                            let found = doc.value_of(Doc::ROOT, Name::of(key.as_bytes()));
                            // Each member takes three values: its key, a list and what is in it.
                            assert_eq!(found, last.map(|nth| 2 + 3 * nth), "{key} in {held:?}");
                        }
                    }
                }
            }
        }
    }

    /// Every integer of up to eight digits at the ends of each length, and what is none.
    #[test]
    fn a_short_integer_reads_as_its_digits() {
        let tens = (0..9).map(|digits| 10_u32.pow(digits));
        let near =
            tens.flat_map(|ten| [ten - 1, ten, ten + 1, ten / 3 * 2, ten.wrapping_mul(7) / 9]);
        let whole = near
            .filter(|&n| n < 100_000_000)
            .map(|n| (format!("{n}"), Some(f64::from(n))));
        let other = [
            "-1",
            "-0",
            "1.5",
            "1e3",
            "1E3",
            "0.25",
            "123456789",
            "-1234567",
            "12345.67",
        ];
        let other = other.map(|text| (String::from(text), None));
        for (text, short) in whole.chain(other) {
            let list = format!("[{text}]");
            let read = crate::parse(&*list).unwrap().value;
            assert_eq!(
                read.yy_doc().expect("read in place").short_integer(1),
                short,
                "{text}"
            );
            let crate::AzaJson::Array(items) = read.root() else {
                panic!("{text}")
            };
            let double = crate::AzaJsonNumber::Double(text.parse().unwrap());
            assert_eq!(items.get(0), Some(crate::AzaJson::Number(double)), "{text}");
        }
    }

    /// A print that says the whole name says no other one: all names of up to two bytes, longer ones that share
    /// bytes, and a few beyond ASCII.
    #[test]
    fn a_short_name_is_told_by_its_print_alone() {
        let mut names: Vec<Vec<u8>> = alloc::vec![Vec::new()];
        for a in 0..=255 {
            names.push(alloc::vec![a]);
            for b in 0..=255 {
                names.push(alloc::vec![a, b]);
            }
        }
        for len in 3..=5 {
            for nth in 0..4_usize.pow(len) {
                let byte = |at| [0, b'a', 0x7f, 0x80][nth / 4_usize.pow(at) % 4];
                names.push((0..len).map(byte).collect());
            }
        }
        let prints = names.iter().map(|name| (Name::of(name).print(), name));
        let mut short: Vec<_> = prints.filter(|(print, _)| print >> 31 == 0).collect();
        assert_eq!(short.len(), 128 + 128 * 128 + 27 + 81);
        short.sort_unstable();
        short.dedup_by_key(|(print, _)| *print);
        assert_eq!(short.len(), 128 + 128 * 128 + 27 + 81);
    }

    /// Keys that share both ends and the length share a slot: such an object is walked, and right.
    #[test]
    fn keys_made_to_collide_are_walked() {
        let keys: Vec<String> = (0..200)
            .map(|nth| format!("same-end{nth:03}same-end"))
            .collect();
        let text = format!(
            "{{{}}}",
            keys.iter()
                .map(|key| format!("\"{key}\":\"{key}\""))
                .collect::<Vec<_>>()
                .join(",")
        );
        let read = crate::parse(&*text).unwrap().value;
        let doc = read.yy_doc().expect("read in place");
        for _ in 0..20 {
            for key in &keys {
                let at = doc.value_of(Doc::ROOT, Name::of(key.as_bytes())).unwrap();
                assert_eq!(doc.bytes(at), key.as_bytes());
            }
        }
        assert_eq!(Table::of(doc).of[Doc::ROOT].get(), Known::NOTHING);
        assert_eq!(doc.kind(Doc::ROOT), Kind::Object);
    }

    /// A stream shows a value, a caller looks into it often enough for a table, and the value grows on.
    #[test]
    fn a_value_that_grows_on_forgets_its_places() {
        let mut stream = crate::AzaJsonStreamParser::new(crate::AzaJsonParser::default()).viewed();
        let mut asked = 0;
        let _ = stream.feed(b"{\"ids\":[").count();
        for nth in 0..200 {
            let _ = stream
                .feed(format!("{{\"id\":{nth},\"in\":[{nth}]}},").as_bytes())
                .count();
            let view = stream.view().unwrap().expect("a view");
            let root = view.value.clone();
            let ids = root.get("ids").expect("shown");
            let mut held = 0;
            while let Some(item) = ids.item(held) {
                if let Some(crate::AzaJson::Number(id)) = item.get("id") {
                    assert_eq!(id, crate::AzaJsonNumber::Double(f64::from(held as u32)));
                    asked += 1;
                }
                held += 1;
            }
            assert!(held >= nth, "{held} of {nth}");
        }
        assert!(asked > 19_000, "{asked}");
        // The text of the last value alone grows: the table built for one view serves the next.
        let _ = stream.feed(b"{\"id\":200,\"text\":\"").count();
        for nth in 0..60 {
            let _ = stream
                .feed([&b"plain te"[..], b"xt \\n", "\u{e9}".as_bytes()][nth % 3])
                .count();
            let root = stream.view().unwrap().expect("a view").value.clone();
            let ids = root.get("ids").expect("shown");
            for at in 0..=200 {
                let item = ids.item(at).expect("shown");
                let id = item.get("id").expect("shown");
                assert_eq!(
                    id,
                    crate::AzaJson::Number(crate::AzaJsonNumber::Double(f64::from(at as u32)))
                );
            }
            let text = ids
                .item(200)
                .and_then(|last| last.get("text"))
                .expect("shown");
            assert!(
                text.text()
                    .is_some_and(|text| text.len() >= 8 * (nth / 3 + 1))
            );
        }
    }
}
