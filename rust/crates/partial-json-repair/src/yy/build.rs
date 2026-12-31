//! A document put together value by value, in the form a read leaves one in.
//!
//! So whatever reads, writes, selects from or looks into a parsed value does the same with a built one, and
//! what was parsed goes in as it stands: its values and the stretch of text they name are each copied in one
//! piece, and only where they stand is counted anew.

use alloc::vec::Vec;
use core::ops::Range;

use super::{Doc, FLAGS, Kind, LONE, NONE, PAD, Val, holds_children};
use crate::scalars::NonJson;
use crate::stored::Reads;
use crate::{AzaJson, AzaJsonNumber, AzaJsonString};

/// The values so far, in preorder. The text has no padding yet.
#[derive(Default)]
pub(crate) struct Written {
    doc: Doc,
    /// How the values read. A number that a double holds as another value than its digits, or that is to be
    /// handed out by its digits, needs them all read by their digits ([`Self::read_by_digits`]).
    reads: Reads,
}

/// Whether the text spells the value: its payload is then a place there.
#[inline(always)]
fn is_spelled(tag: u64) -> bool {
    matches!(tag as u8 & !FLAGS, 4 | 5)
}
const _: () = assert!(Kind::Number as u8 == 4 && Kind::Str as u8 == 5);

impl Written {
    pub(crate) fn clear(&mut self) {
        *self = Self::default();
    }

    pub(crate) fn is_empty(&self) -> bool {
        self.doc.vals.is_empty()
    }

    fn put(&mut self, kind: Kind, payload: u64) {
        let tag = kind as u64;
        self.doc.vals.push(Val { tag, payload });
    }

    /// A string: a key or a value.
    pub(crate) fn text(&mut self, text: AzaJsonString<'_>) {
        let bytes = text.bytes();
        let lone = match text {
            AzaJsonString::Text(_) => 0,
            AzaJsonString::Wtf8(_) => LONE,
        };
        let tag = (bytes.len() as u64) << 8 | Kind::Str as u64 | u64::from(lone);
        let payload = self.doc.text.len() as u64;
        self.doc.vals.push(Val { tag, payload });
        // The first text is mostly the only long one, and an owned one is taken over.
        match text {
            AzaJsonString::Text(alloc::borrow::Cow::Owned(text)) if self.doc.text.is_empty() => {
                self.doc.text = text.into_bytes();
            }
            text => self.doc.text.extend_from_slice(text.bytes()),
        }
    }

    /// A value that holds no others.
    pub(crate) fn scalar(&mut self, value: AzaJson<'_>) {
        match value {
            AzaJson::Null => self.put(Kind::Null, 0),
            AzaJson::Bool(false) => self.put(Kind::False, 0),
            AzaJson::Bool(true) => self.put(Kind::True, 0),
            AzaJson::Undefined => self.put(Kind::NonJson, NonJson::Undefined as u64),
            AzaJson::Number(AzaJsonNumber::Double(double)) => {
                self.put(Kind::Float, double.to_bits());
            }
            AzaJson::Number(AzaJsonNumber::Exact(digits)) => self.digits(digits.as_str()),
            AzaJson::String(text) => self.text(text.into()),
            AzaJson::Array(_) | AzaJson::Object(_) => {
                debug_assert!(false, "a value that holds others is copied");
                self.put(Kind::Null, 0);
            }
        }
    }

    fn digits(&mut self, digits: &str) {
        let told = crate::number::rfc_number(digits.as_bytes()) == Some(digits.len())
            && matches!(crate::number::proven(digits), AzaJsonNumber::Exact(_));
        if !told {
            self.read_by_digits();
        }
        let tag = (digits.len() as u64) << 8 | Kind::Number as u64;
        let payload = self.doc.text.len() as u64;
        self.doc.vals.push(Val { tag, payload });
        self.doc.text.extend_from_slice(digits.as_bytes());
        self.doc.text.push(b',');
    }

    /// Has every number read by its digits: those that read as doubles so far become doubles.
    fn read_by_digits(&mut self) {
        if !self.reads.exact {
            self.reads.exact = true;
            self.fix_doubles(0);
        }
    }

    /// Makes doubles of the numbers from value `first` on that read as doubles.
    #[cold]
    fn fix_doubles(&mut self, first: usize) {
        let len = self.doc.text.len();
        // Numbers are read with no look at where the text ends.
        self.doc.text.resize(len + PAD, 0);
        for at in first..self.doc.vals.len() {
            if self.doc.kind(at) == Kind::Number
                && let AzaJsonNumber::Double(double) = self.doc.number_value(at)
            {
                self.doc.vals[at] = Val {
                    tag: Kind::Float as u64,
                    payload: double.to_bits(),
                };
            }
        }
        self.doc.text.truncate(len);
    }

    /// The values `whole` of `doc`: each with all it holds.
    pub(crate) fn copy(&mut self, doc: &Doc, whole: Range<usize>, reads: Reads) {
        if reads.exact {
            self.read_by_digits();
        }
        self.reads.null_prototype |= reads.null_prototype;
        let (first, behind) = (self.doc.vals.len(), self.doc.text.len());
        let values = &doc.vals[whole.clone()];
        // A converted number goes by its text, as every other one here.
        let values = || values.iter().map(|val| val.as_text());
        let place = |val: Val| {
            let start = val.payload as usize;
            is_spelled(val.tag).then(|| start..start + (val.tag >> 8) as usize)
        };
        let (mut from, mut to, mut spelled) = (usize::MAX, 0, 0);
        for part in values().filter_map(place) {
            (from, to, spelled) = (from.min(part.start), to.max(part.end), spelled + part.len());
        }
        // What stands between them comes along where it is not most of it: a value that had members taken
        // out, or was put together from parts, may name little of a long text.
        let dense = spelled > 0 && to - from <= 4 * spelled + PAD;
        if dense {
            self.doc.text.extend_from_slice(&doc.text[from..to]);
            // The number that may end here ends before the next one's digits.
            self.doc.text.push(b',');
        }
        self.doc.vals.reserve(whole.len());
        for (at, val) in whole.zip(values()) {
            let payload = if let Some(part) = place(val) {
                if dense {
                    part.start - from + behind
                } else {
                    let stands = self.doc.text.len();
                    self.doc.text.extend_from_slice(&doc.text[part]);
                    self.doc.text.push(b',');
                    stands
                }
            } else if holds_children(val.tag) && val.payload as usize == NONE {
                // Open in a text that still grows: it holds all that is there.
                doc.vals.len() - at
            } else {
                self.doc.vals.push(val);
                continue;
            } as u64;
            let tag = val.tag;
            self.doc.vals.push(Val { tag, payload });
        }
        if self.reads.exact && !reads.exact {
            self.fix_doubles(first);
        }
    }

    /// Begins a list or an object; where it stands.
    pub(crate) fn open(&mut self, object: bool, null_prototype: bool) -> usize {
        self.reads.null_prototype |= null_prototype;
        let kind = if object { Kind::Object } else { Kind::Array };
        self.put(kind, NONE as u64);
        self.doc.vals.len() - 1
    }

    /// Ends the one at `at`, which holds `count` items or members. `once`: a name an object holds twice
    /// keeps its first place and its last value.
    pub(crate) fn close(&mut self, at: usize, count: usize, once: bool) {
        self.sized(at, count);
        if once && self.doc.kind(at) == Kind::Object && self.doc.repeats_key_in(at, at + 1) {
            let members = self.doc.members_once(at);
            let mut kept = Vec::with_capacity(self.doc.vals.len() - at);
            for &(key, value) in &members {
                kept.push(self.doc.vals[key]);
                kept.extend_from_slice(&self.doc.vals[value..self.doc.next(value)]);
            }
            self.doc.vals.truncate(at + 1);
            self.doc.vals.append(&mut kept);
            self.sized(at, members.len());
        }
    }

    fn sized(&mut self, at: usize, count: usize) {
        let size = (self.doc.vals.len() - at) as u64;
        let own = &mut self.doc.vals[at];
        own.tag = (count as u64) << 8 | own.tag & 0xff;
        own.payload = size;
    }

    /// Leaves out the value at `at` and all behind it.
    pub(crate) fn leave_out(&mut self, at: usize) {
        self.doc.vals.truncate(at);
    }

    /// The document, and how its values read.
    pub(crate) fn finish(mut self) -> (Doc, Reads) {
        let len = self.doc.text.len();
        self.doc.text.resize(len + PAD, 0);
        (self.doc, self.reads)
    }
}
