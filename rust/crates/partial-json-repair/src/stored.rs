//! Keep a delivered value in two words, borrowing a lone scalar or sharing a document.
//!
//! Only document owners hold a count. A scalar keeps its input's lifetime and provenance.

use core::marker::PhantomData;
use core::mem::ManuallyDrop;
use core::ptr::NonNull;

use crate::value::Store;
use crate::yy::{Doc, DocHandle, SharedDoc};

/// The parser options that decide how a value of a yy document reads: `exact_numbers` (every number
/// its token) and `null_prototype` (every object reports a null prototype).
#[derive(Clone, Copy, Debug, Default)]
pub(crate) struct Reads {
    pub(crate) exact: bool,
    pub(crate) null_prototype: bool,
}

impl Reads {
    #[inline]
    pub(crate) fn of(options: &crate::AzaJsonParser) -> Self {
        Self {
            exact: options.exact_numbers,
            // The option exists only in the builds that expose it (boundary, conformance).
            #[cfg(any(feature = "boundary", feature = "conformance"))]
            null_prototype: options.null_prototype,
            #[cfg(not(any(feature = "boundary", feature = "conformance")))]
            null_prototype: false,
        }
    }

    #[inline(always)]
    fn bits(self) -> usize {
        (if self.exact { EXACT } else { 0 })
            | if self.null_prototype {
                NULL_PROTOTYPE
            } else {
                0
            }
    }

    #[inline(always)]
    fn from_bits(owner: usize) -> Self {
        Self {
            exact: owner & EXACT != 0,
            null_prototype: owner & NULL_PROTOTYPE != 0,
        }
    }
}

/// The low three pointer bits select the representation. The second word holds a node index
/// or the source length and displaced address bits. Outcomes, snapshots and match lists carry documents
/// by value, so the larger enum made routes that never use the second form read 2-7% more
/// instructions.
pub(crate) struct Packed<'a> {
    owner: NonNull<()>,
    slot: usize,
    _owns: PhantomData<(DocHandle, &'a str)>,
}

/// The owner is a document. What a `DocHandle` leads to is aligned to 8, so the lowest three bits of its
/// address are free.
const YY: usize = 1;
const EXACT: usize = 2;
const NULL_PROTOTYPE: usize = 4;
const TAG: usize = YY | EXACT | NULL_PROTOTYPE;
const _: () = assert!(align_of::<SharedDoc>() >= 8);

// All odd tags belong to documents, and no owner has none. Nonzero even tags cannot turn a
// short or unaligned source pointer into null when its low bits move to the length.
const STRING: usize = 2;
const BARE: usize = 4;
const DIGITS: usize = 6;

#[derive(Clone, Copy)]
pub(crate) struct SourceScalar<'a> {
    text: &'a str,
    tag: usize,
}

impl<'a> SourceScalar<'a> {
    /// The value, where it borrows all it says.
    pub(crate) fn of(value: &crate::AzaJson<'a>) -> Option<Self> {
        use crate::{AzaJson, AzaJsonText};
        let (text, tag) = match value {
            AzaJson::Null => ("null", BARE),
            AzaJson::Bool(true) => ("true", BARE),
            AzaJson::Bool(false) => ("false", BARE),
            AzaJson::String(AzaJsonText::Text(text)) if text.len() <= usize::MAX >> 3 => {
                (*text, STRING)
            }
            _ => return None,
        };
        Some(Self { text, tag })
    }

    /// Borrow an unchanged token, or decode escapes into one string slot.
    /// Longer slices than the packed length permits use the general reader.
    /// `raw_controls`: a control character may stand in a string as it is.
    #[inline(always)]
    pub(crate) fn read(
        input: &'a [u8],
        known: Option<&'a str>,
        reads: Reads,
        raw_controls: bool,
    ) -> Option<crate::AzaJsonDocument<'a>> {
        let lone = crate::converted::lone_text(input);
        if let Some(Ok(text)) = lone
            && text.len() <= usize::MAX >> 3
        {
            return Some(crate::AzaJsonDocument::scalar(Self { text, tag: STRING }));
        }
        let mut token = input;
        // Form feed is ASCII whitespace but recovery decides what it means here.
        while let [first, rest @ ..] = token
            && crate::chars::is_ws(u32::from(*first))
        {
            token = rest;
        }
        let start = input.len() - token.len();
        while let [rest @ .., last] = token
            && crate::chars::is_ws(u32::from(*last))
        {
            token = rest;
        }
        if token.len() > usize::MAX >> 3 {
            return None;
        }
        let (text, tag) = match token {
            [b'"', ..] => {
                let known = known.and_then(|s| s.get(start..start + token.len()));
                let plain = lone.and_then(Result::err);
                match crate::converted::string_root(token, known, plain)? {
                    crate::Converted::Text(body) => (body, STRING),
                    crate::Converted::Document(doc) => {
                        if !raw_controls && doc.holds_raw_control(token) {
                            return None;
                        }
                        return Some(crate::AzaJsonDocument::yy_shared(
                            doc,
                            crate::yy::Doc::ROOT,
                            reads,
                        ));
                    }
                }
            }
            b"true" | b"false" | b"null" => (partial_json_repair_kernels::utf8_text(token)?, BARE),
            [b'-' | b'0'..=b'9', ..] if crate::number::rfc_number(token)? == token.len() => (
                partial_json_repair_kernels::utf8_text(token)?,
                if reads.exact { DIGITS } else { BARE },
            ),
            _ => return None,
        };
        Some(crate::AzaJsonDocument::scalar(Self { text, tag }))
    }

    pub(crate) fn value(self) -> crate::AzaJson<'a> {
        use crate::{AzaJson, AzaJsonNumber};
        match (self.tag, self.text) {
            (STRING, text) => AzaJson::String(text.into()),
            (BARE, "true") => AzaJson::Bool(true),
            (BARE, "false") => AzaJson::Bool(false),
            (BARE, "null") => AzaJson::Null,
            (_, text) => AzaJson::Number(
                if self.tag == BARE
                    && let Some(value) = crate::number::kept_double(text)
                {
                    AzaJsonNumber::Double(value)
                } else {
                    AzaJsonNumber::Exact(text.into())
                },
            ),
        }
    }
}

/// Where a value of a document stands, in the two words a [`Packed`] keeps it in.
///
/// A view of a container is made at every step down and handed on by value. With the document, the
/// place, the count and two flags side by side it took five words, written in pieces and copied in
/// wide loads that had to wait for them: half the cycles of a lookup.
#[derive(Clone, Copy)]
pub(crate) struct Place<'d> {
    owner: NonNull<()>,
    at: usize,
    _lent: PhantomData<&'d SharedDoc>,
}

// SAFETY: the reference it stands for.
unsafe impl<'d> Send for Place<'d> where &'d SharedDoc: Send {}
// SAFETY: as above.
unsafe impl<'d> Sync for Place<'d> where &'d SharedDoc: Sync {}

impl<'d> Place<'d> {
    #[inline(always)]
    pub(crate) fn in_yy(doc: &'d SharedDoc, at: usize, reads: Reads) -> Self {
        let owner = NonNull::from(doc).cast::<()>();
        Self {
            owner: owner.map_addr(|addr| addr | (YY | reads.bits())),
            at,
            _lent: PhantomData,
        }
    }

    /// Place `at` of the same document.
    #[inline(always)]
    pub(crate) const fn moved(self, at: usize) -> Self {
        Self { at, ..self }
    }

    /// The document, the place there, and how its values read.
    #[inline(always)]
    pub(crate) fn open(self) -> (&'d SharedDoc, usize, Reads) {
        let owner = self.owner.as_ptr();
        let document = owner.map_addr(|addr| addr & !TAG).cast::<SharedDoc>();
        // SAFETY: `in_yy` made the address from a reference that lasts for `'d`.
        let document = unsafe { &*document };
        (document, self.at, Reads::from_bits(owner.addr()))
    }

    /// The value here, looked up once with no bounds check: a walk over all values paid more for two to
    /// four checks a value than for the rest of its step.
    ///
    /// A place is made where a value stands. The one exception, the place behind the last child, is never
    /// read: whoever walks counts the children.
    #[inline(always)]
    pub(crate) fn val(self) -> crate::yy::Val {
        // SAFETY: as above; the indices are those the reader wrote into the document, which is lent.
        unsafe { self.open().0.val(self.at) }
    }

    /// The text of string `v`, which is the value here.
    #[inline(always)]
    pub(crate) fn string(self, v: crate::yy::Val) -> crate::AzaJsonText<'d> {
        // SAFETY: `v` is a string of this document.
        let bytes = unsafe { self.open().0.spelled(v) };
        if v.lone_surrogate() {
            return crate::AzaJsonText::Wtf8(bytes);
        }
        // SAFETY: the reader keeps a string that is no UTF-8 only where it says so, which was asked.
        crate::AzaJsonText::Text(unsafe { core::str::from_utf8_unchecked(bytes) })
    }
}

/// What a [`Packed`] holds, borrowed.
pub(crate) enum StoreRef<'s, 'a> {
    Scalar(SourceScalar<'a>),
    /// A value of a yy document, by index, and how it reads.
    Yy(&'s SharedDoc, usize, Reads),
}

// SAFETY: a shared str is Send + Sync. The other form is a holder of a document, which it changes only
// where it is the only one.
unsafe impl Send for Packed<'_> where DocHandle: Send {}
// SAFETY: as above.
unsafe impl Sync for Packed<'_> where DocHandle: Sync {}

impl<'a> Packed<'a> {
    #[cfg(feature = "serde")]
    /// The address of the text a document's strings point into; `None` for a lone scalar, which points into
    /// the input itself.
    pub(crate) fn copy_base(&self) -> Option<usize> {
        match self.store() {
            StoreRef::Yy(doc, ..) => Some(doc.text_addr()),
            StoreRef::Scalar(_) => None,
        }
    }

    fn is_yy(&self) -> bool {
        self.owner.as_ptr() as usize & YY != 0
    }

    fn tag(&self) -> usize {
        self.owner.as_ptr().addr() & TAG
    }

    fn untagged(&self) -> *const () {
        self.owner.as_ptr().map_addr(|addr| addr & !TAG)
    }

    fn scalar(&self) -> Option<SourceScalar<'a>> {
        let tag = self.tag();
        if !matches!(tag, STRING | BARE | DIGITS) {
            return None;
        }
        let start = self
            .owner
            .as_ptr()
            .cast::<u8>()
            .map_addr(|addr| (addr & !TAG) | (self.slot & TAG));
        // SAFETY: only From<Store> creates these tags, from a str valid for 'a. map_addr
        // preserves provenance and restores every displaced bit. The checked length fits
        // above those bits. No write can change the bytes during the borrow.
        let text = unsafe {
            core::str::from_utf8_unchecked(core::slice::from_raw_parts(start, self.slot >> 3))
        };
        Some(SourceScalar { text, tag })
    }

    /// The value, borrowed, where it is one of a yy document.
    #[inline(always)]
    pub(crate) fn yy(&self) -> Option<(&SharedDoc, usize, Reads)> {
        self.is_yy().then(|| {
            // SAFETY: a `YY` owner is the address of the yy document this keeps alive.
            let doc = unsafe { &*self.untagged().cast::<SharedDoc>() };
            (
                doc,
                self.slot,
                Reads::from_bits(self.owner.as_ptr() as usize),
            )
        })
    }

    /// Where the value stands, unless it is a scalar with no document around it.
    #[inline(always)]
    pub(crate) fn place(&self) -> Option<Place<'_>> {
        self.yy()
            .map(|(doc, at, reads)| Place::in_yy(doc, at, reads))
    }

    /// The value, borrowed.
    #[inline]
    pub(crate) fn store(&self) -> StoreRef<'_, 'a> {
        match self.scalar() {
            Some(scalar) => StoreRef::Scalar(scalar),
            None => {
                let (doc, at, reads) = self.yy().expect("a scalar or a document");
                StoreRef::Yy(doc, at, reads)
            }
        }
    }

    /// The document, to change; `None`: there is none, or somebody else holds it too.
    #[inline]
    pub(crate) fn yy_alone(&mut self) -> Option<&mut Doc> {
        self.yy_handle(DocHandle::alone)
    }

    /// See [`crate::yy::DocHandle::alone_to_lengthen`].
    #[inline]
    pub(crate) fn yy_to_lengthen(&mut self) -> Option<&mut Doc> {
        self.yy_handle(DocHandle::alone_to_lengthen)
    }

    #[inline(always)]
    fn yy_handle(
        &mut self,
        alone: impl FnOnce(&mut DocHandle) -> Option<&mut Doc>,
    ) -> Option<&mut Doc> {
        if !self.is_yy() {
            return None;
        }
        // SAFETY: a `YY` owner is `Arc::into_raw` of a `Doc` whose count `self` holds; this copy of it
        // is never dropped.
        let mut doc = ManuallyDrop::new(unsafe { DocHandle::from_address(self.untagged()) });
        // SAFETY: the count is `self`'s, so the document outlives this copy of the handle for as long
        // as `self` is borrowed.
        alone(&mut doc).map(|doc| unsafe { &mut *core::ptr::from_mut(doc) })
    }

    /// Has `change` work on the owner of a document; `false` where there is none.
    pub(crate) fn change_yy(&mut self, change: impl FnOnce(&mut DocHandle) -> bool) -> bool {
        /// Puts the owner back even when `change` panics, as it may have put another one there.
        struct Back<'s, 'a>(&'s mut Packed<'a>, ManuallyDrop<DocHandle>, usize);
        impl Drop for Back<'_, '_> {
            fn drop(&mut self) {
                let owner = self.1.address();
                // SAFETY: an `Arc`'s address is never null, and setting low bits keeps it so. The
                // count `self.1` holds goes back to the document: it is never dropped.
                self.0.owner = unsafe {
                    NonNull::new_unchecked(owner.map_addr(|addr| addr | self.2).cast_mut())
                };
            }
        }
        if !self.is_yy() {
            return false;
        }
        let bits = self.owner.as_ptr() as usize & (YY | EXACT | NULL_PROTOTYPE);
        // SAFETY: a `YY` owner is `Arc::into_raw` of a `Doc` whose count `self` holds. Until `Back`
        // is dropped that count is the guard's, and `self` is borrowed, so nothing reads it.
        let doc = ManuallyDrop::new(unsafe { DocHandle::from_address(self.untagged()) });
        let mut back = Back(self, doc, bits);
        change(&mut back.1)
    }

    /// The owned form, giving the `Arc` back without touching its count.
    pub(crate) fn into_store(self) -> Store<'a> {
        let this = ManuallyDrop::new(self);
        if let Some(scalar) = this.scalar() {
            return Store::Scalar(scalar);
        }
        Store::Yy {
            // SAFETY: what is no scalar holds a document. `this` is never dropped, so its count moves to the
            // handle exactly once.
            doc: unsafe { DocHandle::from_address(this.untagged()) },
            at: this.slot,
            reads: Reads::from_bits(this.owner.as_ptr() as usize),
        }
    }
}

impl<'a> From<Store<'a>> for Packed<'a> {
    #[inline]
    fn from(store: Store<'a>) -> Self {
        let (raw, tag, slot) = match store {
            Store::Scalar(SourceScalar { text, tag }) => {
                let raw = text.as_ptr().cast::<()>();
                (
                    raw.map_addr(|addr| addr & !TAG),
                    tag,
                    (text.len() << 3) | (raw.addr() & TAG),
                )
            }
            Store::Yy { doc, at, reads } => (doc.into_address(), YY | reads.bits(), at),
        };
        Self {
            // SAFETY: a document's address is never null and a source slice has a nonzero tag.
            owner: unsafe { NonNull::new_unchecked(raw.map_addr(|addr| addr | tag).cast_mut()) },
            slot,
            _owns: PhantomData,
        }
    }
}

impl Clone for Packed<'_> {
    #[inline]
    fn clone(&self) -> Self {
        if self.is_yy() {
            // SAFETY: a document's owner holds one live count. Source slices have none.
            let held = ManuallyDrop::new(unsafe { DocHandle::from_address(self.untagged()) });
            core::mem::forget(DocHandle::clone(&held));
        }
        Self {
            owner: self.owner,
            slot: self.slot,
            _owns: PhantomData,
        }
    }
}

impl Drop for Packed<'_> {
    #[inline]
    fn drop(&mut self) {
        if self.is_yy() {
            // SAFETY: only a document's owner releases a count, once for each.
            drop(unsafe { DocHandle::from_address(self.untagged()) });
        }
    }
}
