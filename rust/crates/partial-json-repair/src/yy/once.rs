//! A value built at the first read and kept: `std`'s cell, or its stand-in where only `alloc` is.

#[cfg(feature = "std")]
pub(crate) use std::sync::OnceLock;

#[cfg(not(feature = "std"))]
pub(crate) use alone::OnceLock;

#[cfg(any(test, not(feature = "std")))]
#[cfg_attr(feature = "std", allow(dead_code))]
mod alone {
    use alloc::boxed::Box;
    use core::{
        marker::PhantomData,
        ptr,
        sync::atomic::{AtomicPtr, Ordering},
    };

    /// Two threads may both build the value; the first to store it wins and the other's is dropped.
    /// `std`'s cell lets the second wait instead, which takes an operating system.
    pub(crate) struct OnceLock<T> {
        kept: AtomicPtr<T>,
        owned: PhantomData<Box<T>>,
    }

    // SAFETY: a shared cell hands out `&T` to every thread (`Sync`), and moves a `T` built on one
    // thread into a cell another may drop (`Send`).
    unsafe impl<T: Send + Sync> Sync for OnceLock<T> {}

    impl<T> OnceLock<T> {
        pub(crate) const fn new() -> Self {
            Self {
                kept: AtomicPtr::new(ptr::null_mut()),
                owned: PhantomData,
            }
        }

        pub(crate) fn get_or_init(&self, build: impl FnOnce() -> T) -> &T {
            let mut at = self.kept.load(Ordering::Acquire);
            if at.is_null() {
                let built = Box::into_raw(Box::new(build()));
                at = match self.kept.compare_exchange(
                    ptr::null_mut(),
                    built,
                    Ordering::AcqRel,
                    Ordering::Acquire,
                ) {
                    Ok(_) => built,
                    Err(first) => {
                        // SAFETY: `built` was never shared, so this is its only owner.
                        drop(unsafe { Box::from_raw(built) });
                        first
                    }
                };
            }
            // SAFETY: a stored pointer came from `Box::into_raw`, is never replaced, and lives until
            // `drop`, which needs the cell exclusively.
            unsafe { &*at }
        }
    }

    impl<T> Drop for OnceLock<T> {
        fn drop(&mut self) {
            let at = *self.kept.get_mut();
            if !at.is_null() {
                // SAFETY: as in `get_or_init`; nothing borrows the cell any more.
                drop(unsafe { Box::from_raw(at) });
            }
        }
    }

    #[cfg(test)]
    mod tests {
        use super::OnceLock;
        use alloc::sync::Arc;

        #[test]
        fn the_first_value_stays_and_is_dropped_once() {
            let count = Arc::new(());
            let cell = OnceLock::new();
            assert!(Arc::ptr_eq(cell.get_or_init(|| Arc::clone(&count)), &count));
            assert!(Arc::ptr_eq(cell.get_or_init(|| Arc::new(())), &count));
            assert_eq!(Arc::strong_count(&count), 2);
            drop(cell);
            assert_eq!(Arc::strong_count(&count), 1);
            drop(OnceLock::<Arc<()>>::new());
        }
    }
}
