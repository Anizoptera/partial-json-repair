//! A document shared by the values, matches and views that read from it.
//!
//! Why not an `Arc`: it counts weak handles too, and none is ever made of a document. That second count
//! took the word the found places now stand in, so the allocation is no larger than an `Arc`'s was. And a
//! handle of our own keeps the empty box for the next document on every way out, where an `Arc` gives it
//! back to the allocator wherever somebody forgets to ask for it: for a short record, or a view taken at
//! each token, that call costs more than the text.

use alloc::boxed::Box;
use core::mem::{ManuallyDrop, MaybeUninit};
use core::ptr::NonNull;
use core::sync::atomic::{AtomicUsize, Ordering};

use super::{Doc, places::Places};

/// A document its readers share, and what they found out about where its members stand.
///
/// That holds for the values as they are. Whoever is to change them gets the [`Doc`] from
/// [`DocHandle::alone`], [`DocHandle::for_change`] or [`DocHandle::into_doc`], which forget it, and there is
/// no other way to it.
///
/// Aligned to 8 on every target: `stored.rs` `Packed` keeps a tag in the low bits of its address.
#[derive(Debug, Default)]
#[repr(align(8))]
pub(crate) struct SharedDoc {
    pub(super) doc: Doc,
    pub(super) places: Places,
}

impl From<Doc> for SharedDoc {
    #[inline(always)]
    fn from(doc: Doc) -> Self {
        Self {
            doc,
            places: Places::default(),
        }
    }
}

impl From<SharedDoc> for Doc {
    #[inline(always)]
    fn from(shared: SharedDoc) -> Self {
        shared.doc
    }
}

impl core::ops::Deref for SharedDoc {
    type Target = Doc;

    #[inline(always)]
    fn deref(&self) -> &Doc {
        &self.doc
    }
}

/// What a handle leads to. The document stands first, so its address is the allocation's; aligned to 8, so
/// that address has free low bits for the tag of `stored.rs` `Packed`.
#[repr(C, align(8))]
struct Held {
    shared: SharedDoc,
    holders: AtomicUsize,
}

/// One of the holders of a [`SharedDoc`]. The last to go empties the box and keeps it for the next.
pub(crate) struct DocHandle(NonNull<Held>);

// SAFETY: as for an `Arc`: a document may be read and dropped on any thread, and it is changed only by its
// only holder.
unsafe impl Send for DocHandle where SharedDoc: Send + Sync {}
// SAFETY: as above.
unsafe impl Sync for DocHandle where SharedDoc: Send + Sync {}

#[cfg(feature = "std")]
std::thread_local! {
    /// The box of the document that went last, with nothing in it.
    static SPARE: core::cell::Cell<Option<Box<MaybeUninit<Held>>>> = const { core::cell::Cell::new(None) };
}

/// A box of nobody's document: the one [`keep_box`] kept, when there is one.
#[inline(always)]
fn empty_box() -> Box<MaybeUninit<Held>> {
    #[cfg(feature = "std")]
    if let Ok(Some(spare)) = SPARE.try_with(core::cell::Cell::take) {
        return spare;
    }
    Box::new_uninit()
}

/// Only a thread can keep one, and without `std` there is none to name.
#[inline(always)]
fn keep_box(empty: Box<MaybeUninit<Held>>) {
    #[cfg(feature = "std")]
    let _ = SPARE.try_with(|spare| spare.set(Some(empty)));
    #[cfg(not(feature = "std"))]
    drop(empty);
}

impl DocHandle {
    /// `doc` with one holder.
    #[inline]
    pub(crate) fn new(doc: Doc) -> Self {
        let held = Box::write(
            empty_box(),
            Held {
                shared: doc.into(),
                holders: AtomicUsize::new(1),
            },
        );
        Self(NonNull::from(Box::leak(held)))
    }

    #[inline(always)]
    fn holders(&self) -> &AtomicUsize {
        // SAFETY: the allocation lives as long as a holder does. Not by way of a reference to all of it:
        // the only holder may have lent the document to be written.
        unsafe { &(*self.0.as_ptr()).holders }
    }

    /// Whether nobody else holds the document. Whatever another holder did with it has then happened.
    #[inline(always)]
    fn is_alone(&self) -> bool {
        self.holders().load(Ordering::Acquire) == 1
    }

    /// The document, to change in any way; `None`: somebody else holds it too.
    #[inline(always)]
    pub(crate) fn alone(&mut self) -> Option<&mut Doc> {
        let shared = self.alone_as_it_is()?;
        shared.places.forget();
        Some(&mut shared.doc)
    }

    /// [`Self::alone`] for more text of the string that is the last value: no other value moves and no key
    /// changes, so what was found of their places stays right.
    #[inline(always)]
    pub(crate) fn alone_to_lengthen(&mut self) -> Option<&mut Doc> {
        self.alone_as_it_is().map(|shared| &mut shared.doc)
    }

    #[inline(always)]
    fn alone_as_it_is(&mut self) -> Option<&mut SharedDoc> {
        if !self.is_alone() {
            return None;
        }
        // SAFETY: this is the only holder and it is borrowed, so nothing else reaches the document.
        Some(unsafe { &mut (*self.0.as_ptr()).shared })
    }

    /// The document, to write in: a copy of its own where somebody else holds it too.
    pub(crate) fn for_change(&mut self) -> &mut Doc {
        if !self.is_alone() {
            *self = Self::new(self.doc.clone());
        }
        // SAFETY: this is the only holder now, and it is borrowed.
        let shared = unsafe { &mut (*self.0.as_ptr()).shared };
        shared.places.forget();
        &mut shared.doc
    }

    /// The document itself, or a copy where somebody else holds it too.
    #[inline]
    pub(crate) fn into_doc(self) -> Doc {
        if self.is_alone() {
            // SAFETY: this is the only holder, and it is not used again.
            return unsafe { ManuallyDrop::new(self).take_out() }.doc;
        }
        self.doc.clone()
    }

    /// # Safety
    /// Nobody else holds the document, and this handle is neither used nor dropped after it.
    #[inline(always)]
    unsafe fn take_out(&self) -> SharedDoc {
        // SAFETY: the document is read out once and the count needs no drop, so the box, which `new` made,
        // holds nothing more.
        unsafe {
            let shared = self.0.cast::<SharedDoc>().read();
            keep_box(Box::from_raw(self.0.as_ptr().cast()));
            shared
        }
    }

    /// The address of the document, for as long as somebody holds it.
    #[inline(always)]
    pub(crate) fn address(&self) -> *const () {
        self.0.as_ptr().cast_const().cast()
    }

    /// The document's address, which takes the place of this holder in its count.
    #[inline(always)]
    pub(crate) fn into_address(self) -> *const () {
        ManuallyDrop::new(self).address()
    }

    /// # Safety
    /// `address` came from [`Self::into_address`] and stands for one holder, which this one takes over.
    #[inline(always)]
    pub(crate) unsafe fn from_address(address: *const ()) -> Self {
        // SAFETY: the address of an allocation is never null.
        Self(unsafe { NonNull::new_unchecked(address.cast_mut().cast()) })
    }
}

impl core::ops::Deref for DocHandle {
    type Target = SharedDoc;

    #[inline(always)]
    fn deref(&self) -> &SharedDoc {
        // SAFETY: the document lives as long as a holder does, and changes only by a `&mut` of the only one.
        unsafe { &(*self.0.as_ptr()).shared }
    }
}

impl core::fmt::Debug for DocHandle {
    fn fmt(&self, f: &mut core::fmt::Formatter<'_>) -> core::fmt::Result {
        SharedDoc::fmt(self, f)
    }
}

impl Clone for DocHandle {
    #[inline]
    fn clone(&self) -> Self {
        // As in `Arc`: who has a handle keeps the document alive, so nothing has to be seen by anybody.
        // A count of handles that were all leaked would have to pass half the address space to be wrong.
        let before = self.holders().fetch_add(1, Ordering::Relaxed);
        assert!(
            isize::try_from(before).is_ok(),
            "too many holders of one document"
        );
        Self(self.0)
    }
}

impl Drop for DocHandle {
    #[inline]
    fn drop(&mut self) {
        // SAFETY: this holder goes.
        unsafe { leave(self.0, 1) };
    }
}

/// `count` holders go. Of the many values of a batch all but the last only leave the count, so that much
/// stands where each is dropped, and the rest out of line.
///
/// # Safety
/// So many holders of the document are neither used nor dropped after it.
#[inline(always)]
unsafe fn leave(held: NonNull<Held>, count: usize) {
    /// # Safety
    /// Nobody holds the document.
    #[inline(never)]
    unsafe fn let_go(held: NonNull<Held>) {
        // SAFETY: this handle stands for the holder that went last, and is never dropped.
        drop(unsafe { ManuallyDrop::new(DocHandle(held)).take_out() });
    }
    // SAFETY: the allocation lives until `let_go`, which only the last holder calls.
    unsafe {
        let holders = &(*held.as_ptr()).holders;
        // The only holder need not leave the count: nobody is left to look at it.
        if holders.load(Ordering::Acquire) != count {
            if holders.fetch_sub(count, Ordering::Release) != count {
                return;
            }
            // Whatever the others did with the document happened before their counts went.
            core::sync::atomic::fence(Ordering::Acquire);
        }
        let_go(held);
    }
}

/// Holders of one document that are counted already and wait to be handed out.
pub(super) struct Handles {
    /// Dangling where none are left.
    held: NonNull<Held>,
    left: usize,
}

// SAFETY: as for the [`DocHandle`]s it stands for.
unsafe impl Send for Handles where SharedDoc: Send + Sync {}
// SAFETY: as above.
unsafe impl Sync for Handles where SharedDoc: Send + Sync {}

impl Default for Handles {
    fn default() -> Self {
        Self {
            held: NonNull::dangling(),
            left: 0,
        }
    }
}

impl Handles {
    /// `count` handles of `doc`.
    pub(super) fn of(doc: Doc, count: usize) -> Self {
        if count == 0 {
            return Self::default();
        }
        let first = ManuallyDrop::new(DocHandle::new(doc));
        first.holders().store(count, Ordering::Relaxed);
        Self {
            held: first.0,
            left: count,
        }
    }

    #[inline(always)]
    pub(super) fn next(&mut self) -> Option<DocHandle> {
        self.left = self.left.checked_sub(1)?;
        Some(DocHandle(self.held))
    }

    /// One more, beside those that wait; `None`: none does.
    pub(super) fn another(&self) -> Option<DocHandle> {
        let one = (self.left > 0).then(|| ManuallyDrop::new(DocHandle(self.held)))?;
        Some(DocHandle::clone(&one))
    }
}

impl Drop for Handles {
    #[inline]
    fn drop(&mut self) {
        if self.left > 0 {
            // SAFETY: those that wait go, and nobody gets one of them now.
            unsafe { leave(self.held, self.left) };
        }
    }
}

#[cfg(test)]
mod tests {
    use super::super::{Doc, Kind};
    use super::DocHandle;

    fn doc(text: &str) -> Doc {
        super::super::parse(text.as_bytes(), 8).expect("a document")
    }

    #[test]
    fn each_holder_reads_what_it_had_when_another_changes_its_own() {
        let first = DocHandle::new(doc("[1,2]"));
        let mut second = first.clone();
        assert!(second.alone().is_none() && second.alone_to_lengthen().is_none());
        *second.for_change() = doc("{}");
        assert_eq!((first.kind(0), second.kind(0)), (Kind::Array, Kind::Object));
        // Each has its own now.
        let mut first = first;
        assert!(first.alone().is_some() && second.alone().is_some());
        let third = first.clone();
        assert_eq!(first.into_doc().kind(0), Kind::Array);
        assert_eq!(third.into_doc().kind(0), Kind::Array);
    }

    #[test]
    fn an_address_stands_for_its_holder() {
        let handle = DocHandle::new(doc("[1]"));
        let address = handle.clone().into_address();
        assert_eq!(address, handle.address());
        drop(handle);
        // SAFETY: the clone's own address, taken back once.
        let mut back = unsafe { DocHandle::from_address(address) };
        assert!(back.alone().is_some());
        assert_eq!(back.number(1), "1");
    }

    #[cfg(feature = "std")]
    #[test]
    fn holders_on_many_threads_leave_one_document_to_the_last() {
        for _ in 0..200 {
            let handle = DocHandle::new(doc("[[1],[2],[3]]"));
            let threads: alloc::vec::Vec<_> = (0..4)
                .map(|_| {
                    let mut own = handle.clone();
                    std::thread::spawn(move || {
                        let kind = own.clone().kind(1);
                        own.for_change();
                        kind
                    })
                })
                .collect();
            drop(handle);
            for thread in threads {
                assert_eq!(thread.join().unwrap(), Kind::Array);
            }
        }
    }
}
