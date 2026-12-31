//! Values of ours that our writer writes from the document instead of through one serde call per
//! value.
//!
//! Serde hands a serializer a newtype's value only as some `&T`. Its name proves nothing: any type may
//! carry any name, and a serializer that wraps ours passes the name on around a value of its own. So
//! the type itself is asked, here and nowhere else, before a reference is read as one of ours.
#![allow(unsafe_code)]

use core::any::TypeId;
use core::marker::PhantomData;

use crate::yy::Doc;

/// A container of a document, and where it stands.
pub(super) struct Tree<'v>(pub(super) &'v Doc, pub(super) usize);

/// A number of a document, as the source spelled it.
pub(super) struct NumberToken<'v>(pub(super) &'v str);

/// The type of `T` with every lifetime in it erased. `TypeId::of` asks for `'static`, which a value
/// that borrows a document is not.
fn erased<T: ?Sized>() -> TypeId {
    trait Named {
        fn id(&self) -> TypeId
        where
            Self: 'static;
    }
    impl<T: ?Sized> Named for PhantomData<T> {
        fn id(&self) -> TypeId
        where
            Self: 'static,
        {
            TypeId::of::<T>()
        }
    }
    let named: &dyn Named = &PhantomData::<T>;
    // SAFETY: only the lifetime bound of the trait object changes, which has no layout. `id` reads no
    // value and hands out no reference, so nothing outlives what `T` borrows.
    let named = unsafe { core::mem::transmute::<&dyn Named, &(dyn Named + 'static)>(named) };
    named.id()
}

/// `value`, when it is a [`Tree`].
#[inline]
pub(super) fn tree<T: ?Sized>(value: &T) -> Option<&Tree<'_>> {
    // SAFETY: `T` is `Tree` up to its lifetime, which outlives this borrow and may shrink to it.
    (erased::<T>() == erased::<Tree<'_>>())
        .then(|| unsafe { &*core::ptr::from_ref(value).cast::<Tree<'_>>() })
}

/// The spelling, when `value` is a [`NumberToken`].
#[inline]
pub(super) fn number_token<T: ?Sized>(value: &T) -> Option<&str> {
    // SAFETY: as in [`tree`].
    (erased::<T>() == erased::<NumberToken<'_>>())
        .then(|| unsafe { (*core::ptr::from_ref(value).cast::<NumberToken<'_>>()).0 })
}

/// About how many bytes the text of a changed container takes, when `value` is one: written in pieces,
/// each asks only for its own room.
#[cfg(feature = "edit")]
#[inline]
pub(super) fn room<T: ?Sized>(value: &T) -> Option<usize> {
    use crate::edit::Changed;
    // SAFETY: as in [`tree`]; only a number is read.
    (erased::<T>() == erased::<Changed<'_, '_>>())
        .then(|| unsafe { (*core::ptr::from_ref(value).cast::<Changed<'_, '_>>()).room })
}
