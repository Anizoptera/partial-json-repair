//! Borrow stream chunks in their existing representation without requiring caller-side conversion.

use super::AzaJsonChunk;
use alloc::borrow::{Cow, ToOwned};
use alloc::boxed::Box;
use alloc::rc::Rc;
use alloc::string::String;
#[cfg(target_has_atomic = "ptr")]
use alloc::sync::Arc;
use alloc::vec::Vec;

/// A text, byte or UTF-16 chunk that can lend its original input while its drain is active.
///
/// Implement this for a transport's chunk wrapper to preserve its encoding and slice boundaries.
/// Use [`AzaJsonChunk`] directly when successive chunks have different representations.
/// A wrapper implementing only `AsRef<str>` can return `AzaJsonChunk::Text(self.as_ref())` here.
/// A blanket `AsRef<str>` implementation would overlap byte-buffer implementations; keeping one
/// trait avoids an extra representation parameter on every generic transport type and call.
pub trait AzaJsonAsChunk {
    /// Borrow the chunk without decoding, copying or changing its original position units.
    fn as_input(&self) -> AzaJsonChunk<'_>;

    /// Whether this slice ends its caller-visible chunk.
    #[doc(hidden)]
    fn final_slice(&self) -> bool {
        true
    }
}

#[cfg(feature = "boundary")]
/// One bounded transport slice that retains its caller-visible chunk boundary.
#[doc(hidden)]
pub struct InputSlice<C> {
    chunk: C,
    final_slice: bool,
}

#[cfg(feature = "boundary")]
impl<C> InputSlice<C> {
    /// Binds a source slice to its finality within one logical chunk.
    #[must_use]
    pub const fn new(chunk: C, final_slice: bool) -> Self {
        Self { chunk, final_slice }
    }

    /// The chunk without its finality, for a whole-input call whose one slice is all input.
    #[must_use]
    pub fn into_chunk(self) -> C {
        self.chunk
    }
}

#[cfg(feature = "boundary")]
impl<C: AzaJsonAsChunk> AzaJsonAsChunk for InputSlice<C> {
    fn as_input(&self) -> AzaJsonChunk<'_> {
        self.chunk.as_input()
    }

    fn final_slice(&self) -> bool {
        self.final_slice
    }
}

impl AzaJsonAsChunk for AzaJsonChunk<'_> {
    fn as_input(&self) -> AzaJsonChunk<'_> {
        *self
    }
}

impl AzaJsonAsChunk for str {
    fn as_input(&self) -> AzaJsonChunk<'_> {
        AzaJsonChunk::Text(self)
    }
}

impl AzaJsonAsChunk for [u8] {
    fn as_input(&self) -> AzaJsonChunk<'_> {
        AzaJsonChunk::Bytes(self)
    }
}

impl AzaJsonAsChunk for [u16] {
    fn as_input(&self) -> AzaJsonChunk<'_> {
        AzaJsonChunk::Utf16(self)
    }
}

impl<T: AzaJsonAsChunk + ?Sized> AzaJsonAsChunk for &T {
    fn as_input(&self) -> AzaJsonChunk<'_> {
        (**self).as_input()
    }
}

impl<T: AzaJsonAsChunk + ?Sized> AzaJsonAsChunk for &mut T {
    fn as_input(&self) -> AzaJsonChunk<'_> {
        (**self).as_input()
    }
}

impl AzaJsonAsChunk for String {
    fn as_input(&self) -> AzaJsonChunk<'_> {
        self.as_str().as_input()
    }
}

impl<T> AzaJsonAsChunk for Vec<T>
where
    [T]: AzaJsonAsChunk,
{
    fn as_input(&self) -> AzaJsonChunk<'_> {
        self.as_slice().as_input()
    }
}

impl<T, const N: usize> AzaJsonAsChunk for [T; N]
where
    [T]: AzaJsonAsChunk,
{
    fn as_input(&self) -> AzaJsonChunk<'_> {
        self.as_slice().as_input()
    }
}

/// Any byte container as a chunk, for types this crate cannot name (`bytes::Bytes`, a pooled buffer).
/// A wrapper rather than a blanket impl over `AsRef<[u8]>`, which `String` also implements and would
/// read as bytes instead of text.
#[derive(Clone, Debug)]
pub struct AzaJsonBytes<B>(pub B);

impl<B: AsRef<[u8]>> AzaJsonAsChunk for AzaJsonBytes<B> {
    fn as_input(&self) -> AzaJsonChunk<'_> {
        self.0.as_ref().as_input()
    }
}

impl<T: AzaJsonAsChunk + ?Sized> AzaJsonAsChunk for Box<T> {
    fn as_input(&self) -> AzaJsonChunk<'_> {
        (**self).as_input()
    }
}

impl<T: AzaJsonAsChunk + ?Sized> AzaJsonAsChunk for Rc<T> {
    fn as_input(&self) -> AzaJsonChunk<'_> {
        (**self).as_input()
    }
}

#[cfg(target_has_atomic = "ptr")]
impl<T: AzaJsonAsChunk + ?Sized> AzaJsonAsChunk for Arc<T> {
    fn as_input(&self) -> AzaJsonChunk<'_> {
        (**self).as_input()
    }
}

impl<T: AzaJsonAsChunk + ToOwned + ?Sized> AzaJsonAsChunk for Cow<'_, T> {
    fn as_input(&self) -> AzaJsonChunk<'_> {
        self.as_ref().as_input()
    }
}
