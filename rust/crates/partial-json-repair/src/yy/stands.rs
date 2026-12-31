//! Where single values of a document stand in the text it was read from, told from what stands next
//! to them.
//!
//! A string or number is kept with the place of its text. Any other value is found from the closest one
//! of those before it, over the brackets, commas and literals between them, and a container ends
//! behind the last value in it. So a match costs a few bytes around it, where the walk that places
//! every value ([`marked`](super::recover::marked)) costs the whole text five times over.
//!
//! What is met in between has to be what the document holds. Anything else is damage, or something a
//! setting left out, and that walk has to tell.

use alloc::vec::Vec;
use core::ops::Range;

use super::{Doc, Kind, excerpts::closing_quote, search::string_end};

/// How many values without a place of their own are passed on the way to one that has it: a long run
/// of literals would be passed again for each match in it.
const NEAR: usize = 64;

/// Finds values of `doc` in `json`, the text its offsets count in, whose root takes `extent`.
pub(crate) struct Stands<'d> {
    doc: &'d Doc,
    json: &'d [u8],
    extent: Range<usize>,
    /// The strict reader took all of `json`, so each token of the document stands in it whole.
    undamaged: bool,
    /// How many children may still be passed on the way to the last one: matches inside each other
    /// would pass the same ones again and again.
    left: usize,
}

impl<'d> Stands<'d> {
    pub(crate) fn new(doc: &'d Doc, json: &'d [u8], extent: Range<usize>, undamaged: bool) -> Self {
        Self {
            doc,
            json,
            extent,
            undamaged,
            left: 2 * doc.values(),
        }
    }

    /// The text of value `at`. `None`: only the walk over all of it tells.
    pub(crate) fn text_of(&mut self, at: usize) -> Option<Range<usize>> {
        if at == Doc::ROOT {
            return Some(self.extent.clone());
        }
        if let Some(own) = self.own_place(at)? {
            return Some(own);
        }
        let start = self.start(at)?;
        let end = match self.doc.kind(at) {
            Kind::Array | Kind::Object => self.end_of_container(at, start)?,
            _ => self.framed(start..self.token(at, start)?)?.end,
        };
        Some(start..end)
    }

    /// `value` when it stands where a whole token of JSON does: damage around it may be part of what
    /// recovery took for it, as three quotes are of a string.
    fn framed(&self, value: Range<usize>) -> Option<Range<usize>> {
        let space = |byte: &&u8| !matches!(byte, b' ' | b'\n' | b'\r' | b'\t');
        let before = self.json[..value.start].iter().rev().find(space)?;
        let behind = self.json[value.end..].iter().find(space)?;
        (matches!(before, b'{' | b'[' | b',' | b':') && matches!(behind, b',' | b':' | b']' | b'}'))
            .then_some(value)
    }

    /// The text of a string or number; the inner `None` for a value that is kept without a place.
    fn own_place(&self, at: usize) -> Option<Option<Range<usize>>> {
        let val = self.doc.vals[at].as_text();
        let start = val.payload as usize;
        match val.kind() {
            Kind::Str if self.undamaged => {
                Some(Some(start - 1..closing_quote(self.json, start)? + 1))
            }
            Kind::Number if self.undamaged => Some(Some(start..start + val.len())),
            Kind::Str => {
                // Damage may have ended it before a quote, so the text has to spell all of it.
                let open = start.checked_sub(1)?;
                if self.json.get(open) != Some(&b'"') {
                    return None;
                }
                let end = string_end(self.json, open, self.doc.bytes(at));
                let own = open..end.ok()??;
                // A quote inside it that no backslash escapes is damage too.
                (closing_quote(self.json, start)? + 1 == own.end).then_some(())?;
                self.framed(own).map(Some)
            }
            Kind::Number => {
                let text = self.doc.bytes_of(val);
                let end = start + text.len();
                if self.json.get(start..end) != Some(text) {
                    return None;
                }
                self.framed(start..end).map(Some)
            }
            Kind::Array | Kind::Object | Kind::True | Kind::False | Kind::Null => Some(None),
            _ => None,
        }
    }

    /// Where value `at` starts, which has no place of its own.
    fn start(&self, at: usize) -> Option<usize> {
        let mut near = at;
        let mut from = loop {
            near = near.checked_sub(1)?;
            if near == Doc::ROOT {
                break self.token(near, self.extent.start)?;
            }
            if let Some(own) = self.own_place(near)? {
                break own.end;
            }
            if at - near > NEAR {
                return None;
            }
        };
        loop {
            near += 1;
            while matches!(
                self.json.get(from)?,
                b' ' | b'\n' | b'\r' | b'\t' | b',' | b':' | b']' | b'}'
            ) {
                from += 1;
            }
            if near == at {
                return self.token(at, from).map(|_| from);
            }
            from = self.token(near, from)?;
        }
    }

    /// Where the literal or opener of value `at` ends, which has to stand at `from`.
    fn token(&self, at: usize, from: usize) -> Option<usize> {
        let word: &[u8] = match self.doc.kind(at) {
            Kind::Array => b"[",
            Kind::Object => b"{",
            Kind::True => b"true",
            Kind::False => b"false",
            Kind::Null => b"null",
            _ => return None,
        };
        let end = from + word.len();
        (self.json.get(from..end) == Some(word)).then_some(end)
    }

    /// Where the container `at` ends, which opens at `start`.
    fn end_of_container(&mut self, at: usize, start: usize) -> Option<usize> {
        // It, and the last value in each as long as that is a container: they close one behind the
        // other.
        let mut closing = Vec::new();
        let mut last = at;
        while matches!(self.doc.kind(last), Kind::Array | Kind::Object) {
            closing.push(last);
            let children = self.doc.len(last);
            if children == 0 {
                break;
            }
            self.left = self.left.checked_sub(children)?;
            let key = usize::from(self.doc.kind(last) == Kind::Object);
            let mut child = last + 1;
            for _ in 1..children {
                child = self.doc.next(child + key);
            }
            last = child + key;
        }
        let mut end = if last == at {
            start + 1
        } else if let Some(own) = self.own_place(last)? {
            own.end
        } else {
            self.token(last, self.start(last)?)?
        };
        for &container in closing.iter().rev() {
            while matches!(self.json.get(end)?, b' ' | b'\n' | b'\r' | b'\t') {
                end += 1;
            }
            let closer = match self.doc.kind(container) {
                Kind::Array => b']',
                _ => b'}',
            };
            if self.json[end] != closer {
                return None;
            }
            end += 1;
        }
        Some(end)
    }
}
