//! A document shared by the values, matches and views that read from it.
//!
//! Why not an `Arc`: it counts weak handles too, and none is ever made of a document. That second count
//! took the word the found places now stand in, so the allocation is no larger than an `Arc`'s was. And a
//! handle of our own keeps the box for the next document on every way out, where an `Arc` gives it
//! back to the allocator wherever somebody forgets to ask for it: for a short record, or a view taken at
//! each token, that call costs more than the text.

use alloc::boxed::Box;
use alloc::vec::Vec;
#[cfg(feature = "std")]
use core::cell::Cell;
use core::mem::ManuallyDrop;
use core::ptr::NonNull;
use core::sync::atomic::{AtomicUsize, Ordering};

use super::{Doc, Val, places::Places};

/// A document its readers share, and what they found out about where its members stand.
///
/// That holds for the values as they are. Whoever is to change them gets the [`Doc`] from
/// [`DocHandle::alone`], [`DocHandle::for_change`] or [`DocHandle::into_doc`], which forget it, and there is
/// no other way to it.
///
/// Aligned to 8 on every target: `stored.rs` `Packed` keeps a tag in the low bits of its address.
#[derive(Debug, Default)]
#[repr(align(8))]
pub struct SharedDoc {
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
#[derive(Default)]
#[repr(C, align(8))]
struct Held {
    shared: SharedDoc,
    holders: AtomicUsize,
}

/// One of the holders of a [`SharedDoc`]. The last to go keeps the box, buffers and all, for the next.
pub struct DocHandle(NonNull<Held>);

// SAFETY: as for an `Arc`: a document may be read and dropped on any thread, and it is changed only by its
// only holder.
unsafe impl Send for DocHandle where SharedDoc: Send + Sync {}
// SAFETY: as above.
unsafe impl Sync for DocHandle where SharedDoc: Send + Sync {}

/// What a thread keeps of the documents that went, so that a steady stream of short ones asks the allocator for
/// nothing. All in one place, because a look at a thread's own memory is a call: for a text of a few bytes each such
/// look costs more than its values do.
#[cfg(feature = "std")]
struct Reserve {
    /// The box of the shared document that went last, its buffers still in it.
    held: Cell<Option<Box<Held>>>,
    /// Buffers of a document that went before it was shared, or whose box was needed for another: a stream that
    /// shows what it reads has two under way.
    loose: Cell<Buffers>,
}

type Buffers = (Vec<u8>, Vec<Val>);

#[cfg(feature = "std")]
std::thread_local! {
    static RESERVE: Reserve = const {
        Reserve {
            held: Cell::new(None),
            loose: Cell::new((Vec::new(), Vec::new())),
        }
    };
}

#[cfg(feature = "std")]
impl Reserve {
    /// A box for a document that is there already.
    #[inline(always)]
    fn around(&self, doc: Doc) -> Box<Held> {
        let mut held = self.held.take().unwrap_or_default();
        let (text, vals) = core::mem::replace(&mut held.shared.doc, doc).into_buffers();
        if text.capacity() != 0 {
            self.loose.set((text, vals));
        }
        held
    }

    /// A box to read a document into. What its buffers hold is stale.
    #[inline(always)]
    fn for_reading(&self) -> Box<Held> {
        match self.held.take() {
            Some(held) if held.shared.doc.text.capacity() != 0 => held,
            held => self.with_loose(held),
        }
    }

    #[cold]
    #[inline(never)]
    fn with_loose(&self, held: Option<Box<Held>>) -> Box<Held> {
        let mut held = held.unwrap_or_default();
        let (text, vals) = self.loose.take();
        held.shared.doc = Doc::of(text, vals);
        held
    }

    fn buffers(&self) -> Buffers {
        let loose = self.loose.take();
        if loose.0.capacity() != 0 {
            return loose;
        }
        let Some(mut held) = self.held.take() else {
            return loose;
        };
        let doc = core::mem::take(&mut held.shared.doc);
        self.held.set(Some(held));
        doc.into_buffers()
    }
}

/// Buffers of a longer text are freed, not kept: a default that bounds the memory a thread pins after one
/// large document, at no cost to the small ones the reuse is for. The text of a stream doubles, and its last
/// step ends a little above a power of two.
#[cfg(feature = "std")]
const SPARE_MAX: usize = (1 << 20) + (1 << 10);

/// Only a thread can keep one, and without `std` there is none to name.
#[inline(always)]
fn keep(held: Box<Held>) {
    #[cfg(feature = "std")]
    {
        let mut held = held;
        if held.shared.doc.text.capacity() > SPARE_MAX {
            free_long(&mut held.shared.doc);
        }
        let _ = RESERVE.try_with(|reserve| reserve.held.set(Some(held)));
    }
    #[cfg(not(feature = "std"))]
    drop(held);
}

#[cfg(feature = "std")]
#[cold]
#[inline(never)]
fn free_long(doc: &mut Doc) {
    drop(core::mem::take(doc));
}

/// The buffers of a document that went, for one that nobody shares yet; empty ones when none are kept. What they
/// hold is stale.
pub(super) fn spare_buffers() -> Doc {
    #[cfg(feature = "std")]
    if let Ok((text, vals)) = RESERVE.try_with(Reserve::buffers) {
        return Doc::of(text, vals);
    }
    Doc::default()
}

#[cfg(feature = "std")]
impl Drop for Doc {
    #[inline]
    fn drop(&mut self) {
        // One whose buffers went elsewhere has nothing to keep.
        if self.text.capacity() != 0 {
            leave_buffers(self);
        }
    }
}

/// The buffers of a document that was never shared are kept.
#[cfg(feature = "std")]
#[inline(never)]
fn leave_buffers(doc: &mut Doc) {
    if doc.text.capacity() > SPARE_MAX {
        super::last_long_was(doc);
        return;
    }
    let buffers = core::mem::take(doc).into_buffers();
    let _ = RESERVE.try_with(|reserve| reserve.loose.set(buffers));
}

impl DocHandle {
    /// `doc` with one holder.
    #[inline]
    pub(crate) fn new(doc: Doc) -> Self {
        #[cfg(feature = "std")]
        {
            // The document goes with the closure where a thread that ends has no reserve left, so it waits here.
            let mut doc = Some(doc);
            let held = RESERVE.try_with(|reserve| doc.take().map(|doc| reserve.around(doc)));
            if let Ok(Some(held)) = held {
                return Self::hold(held);
            }
            Self::hold(Self::boxed_new(doc.unwrap_or_default()))
        }
        #[cfg(not(feature = "std"))]
        Self::hold(Self::boxed_new(doc))
    }

    /// The document `read` makes in the buffers it is given, whose content is stale; `None`: it makes none.
    ///
    /// Read where it is to stay, a document is never moved, and the reserve is asked once.
    #[inline(always)]
    pub(super) fn read(read: impl FnOnce(&mut Doc) -> bool) -> Option<Self> {
        #[cfg(feature = "std")]
        let mut held = RESERVE.try_with(Reserve::for_reading).unwrap_or_default();
        #[cfg(not(feature = "std"))]
        let mut held = Box::<Held>::default();
        if read(&mut held.shared.doc) {
            return Some(Self::hold(held));
        }
        keep(held);
        None
    }

    fn boxed_new(doc: Doc) -> Box<Held> {
        Box::new(Held {
            shared: doc.into(),
            holders: AtomicUsize::new(1),
        })
    }

    #[inline(always)]
    fn hold(mut held: Box<Held>) -> Self {
        *held.holders.get_mut() = 1;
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
            let mut held = unsafe { boxed(ManuallyDrop::new(self).0) };
            let doc = core::mem::take(&mut held.shared.doc);
            keep(held);
            return doc;
        }
        self.doc.clone()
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

/// The box of a document that is held no more, which forgot where its members stand.
///
/// # Safety
/// `held` is a box `DocHandle::hold` leaked, and no holder is used or dropped after it.
#[inline(always)]
unsafe fn boxed(held: NonNull<Held>) -> Box<Held> {
    // SAFETY: the caller's.
    let mut held = unsafe { Box::from_raw(held.as_ptr()) };
    held.shared.places.forget();
    held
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
        // SAFETY: nobody holds it, says the caller.
        keep(unsafe { boxed(held) });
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
        super::super::parse(text.as_bytes(), 8)
            .expect("a document")
            .into_doc()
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
