//! Values read where they stand in a long input, all into one document.
//!
//! A search wants a few values of an input it does not read. Only a window of the input around each
//! is copied, so memory follows the matches. A window grows while values keep starting inside it, so
//! an input that is nearly all matches is copied once. A value that runs past its window goes on
//! from where the reader stopped: no byte is read twice but those of the token the edge cut.

use alloc::vec::Vec;
use core::ops::Range;

use super::{
    BYTES_PER_VAL, Doc, Kind, NONE, PAD, Reader, SharedDoc, Stop, Val, Want, buffers, kind_of,
};

/// What is copied at first for a value: most matches are smaller, and so is a cache's fetch.
const LEAST_WINDOW: usize = 1 << 10;

/// Below this the rest is copied in steps: few of them are left, and most values end soon.
const LARGE: usize = 1 << 16;

pub(super) enum Excerpt {
    /// The value's index in the document, and where it ends in the input.
    Value { at: usize, end: usize },
    /// Recovery has to read it.
    Damaged,
    /// The scalar ended here but what follows cannot stand after it.
    MissingBoundary(usize),
    /// A string in it is no UTF-8.
    Malformed,
}

pub(super) struct Excerpts<'a> {
    input: &'a [u8],
    /// The input is known to be UTF-8.
    utf8: bool,
    max_depth: usize,
    /// Its text: what was kept of earlier windows, the current one, then `PAD` zeros.
    doc: SharedDoc,
    /// The part of the input the current window copies, and where the copy starts in `text`.
    window: Range<usize>,
    from: usize,
    /// Where the last value ends in `text`.
    kept: usize,
}

impl<'a> Excerpts<'a> {
    /// Whether text of the input is UTF-8.
    pub(super) fn is_utf8(&self, text: &[u8]) -> bool {
        self.utf8 || partial_json_repair_kernels::utf8_text(text).is_some()
    }

    pub(super) fn of(input: &'a [u8], utf8: bool, max_depth: usize) -> Self {
        let (mut text, vals) = buffers(&input[..LEAST_WINDOW.min(input.len())]);
        text.resize(PAD, 0);
        Self {
            input,
            utf8,
            max_depth,
            doc: Doc::of(text, vals).into(),
            window: 0..0,
            from: 0,
            kept: 0,
        }
    }

    /// Reads the value that starts at `start`, which is past every value read before.
    pub(super) fn read(&mut self, start: usize) -> Excerpt {
        // Recovery can resume inside a rejected value. None of its decoded
        // strings or tentative nodes may stand for the original bytes then.
        let before = self.checkpoint();
        let result = self.try_read(start);
        if !matches!(result, Excerpt::Value { .. }) {
            self.rewind(before);
        }
        result
    }

    fn try_read(&mut self, start: usize) -> Excerpt {
        if !self.window.contains(&start) {
            // A zero stands between two values, so a number ends where its text does.
            self.doc.doc.text.truncate(self.kept);
            self.doc.doc.text.push(0);
            self.from = self.doc.doc.text.len();
            self.window = start..start;
            self.grow(0);
        }
        let first = self.from + (start - self.window.start);
        let container = matches!(self.input[start], b'{' | b'[');
        let written = self.doc.doc.vals.len();
        let (mut at, mut stop) = (first, Stop::NEVER);
        let (mut depth_left, mut high) = (self.max_depth, false);
        let end = loop {
            let end = self.doc.doc.text.len() - PAD;
            let base = self.doc.doc.text.as_mut_ptr();
            let mut reader = Reader::<false, false, false> {
                base,
                // SAFETY: `text` ends in `PAD` zeros, which `end` starts.
                end: unsafe { base.add(end) },
                vals: &mut self.doc.doc.vals,
                depth_left,
                high,
                lone: false,
                last_length: super::LastLength::default(),
                blocks_from: super::BlocksFrom::default(),
                trailing: false,
                stop: Stop::NEVER,
                comments: None,
                changes: super::kept::Noting::Nothing,
            };
            // SAFETY: `at` is at or before `end`, and nothing grows `text` while the reader holds
            // these pointers.
            let cur = unsafe { base.add(at) };
            let read = if !container {
                reader.lone_scalar(cur)
            } else if stop.open == NONE {
                reader.containers::<false>(cur, &Stop::NEVER)
            } else {
                reader.containers::<true>(cur, &stop)
            };
            let refused = reader.stop;
            (depth_left, high) = (reader.depth_left, reader.high);
            if let Some(end) = read {
                // SAFETY: the reader returns a position inside the text it was given.
                break unsafe { end.offset_from(base) } as usize;
            }
            if container {
                stop = Stop {
                    loose: 0,
                    ..refused
                };
                at = stop.at;
            }
            let Some(least) = self.cut_until(at) else {
                return Excerpt::Damaged;
            };
            self.restore(at, refused.touched);
            if stop.want == Want::Colon {
                self.take_back_key(&mut stop);
                at = stop.at;
            }
            self.grow(least);
        };
        let stands = self.window.start + (end - self.from);
        // A quote can open the next key instead of closing this value.
        // Require a token boundary for every scalar before advancing the search.
        let whole = container
            || matches!(
                self.input[stands..].trim_ascii_start().first(),
                None | Some(b',' | b'}' | b']')
            );
        if !whole {
            return Excerpt::MissingBoundary(stands);
        }
        if high && !self.is_utf8(&self.input[start..stands]) {
            return Excerpt::Malformed;
        }
        self.kept = end;
        Excerpt::Value {
            at: written,
            end: stands,
        }
    }

    /// Adds a string without escapes, a number or a literal, by its text.
    pub(super) fn scalar(&mut self, kind: Kind, text: &[u8]) {
        self.doc.doc.text.truncate(self.kept);
        // As between any two values; the window is given up with it.
        self.doc.doc.text.push(0);
        self.window = 0..0;
        self.doc.doc.vals.push(Val {
            tag: (text.len() as u64) << 8 | kind as u64,
            payload: self.doc.doc.text.len() as u64,
        });
        self.doc.doc.text.extend_from_slice(text);
        self.kept = self.doc.doc.text.len();
    }

    /// Adds a number that was read where it stands.
    #[inline(always)]
    pub(super) fn double(&mut self, number: f64) {
        self.doc.doc.vals.push(Val {
            tag: Kind::Float as u64,
            payload: number.to_bits(),
        });
    }

    /// How many values the document holds, those inside others included.
    pub(super) fn len(&self) -> usize {
        self.doc.doc.vals.len()
    }

    /// A speculative path can fall back to reading an enclosing value.
    /// Values and the decoded text they point into commit together.
    pub(super) fn checkpoint(&self) -> (usize, usize) {
        (self.len(), self.kept)
    }

    pub(super) fn rewind(&mut self, (values, kept): (usize, usize)) {
        self.truncate(values);
        self.kept = kept;
        // Reading backwards can meet escapes already decoded in place.
        // Refill from the source on demand, reusing the allocation.
        self.window = 0..0;
    }

    /// Forgets every value but the first `len`.
    pub(super) fn truncate(&mut self, len: usize) {
        self.doc.doc.vals.truncate(len);
    }

    /// Each string of the value read last, keys included: its index, and where its opening quote
    /// stands in the input.
    pub(super) fn strings(&self, value: usize) -> impl Iterator<Item = (usize, usize, &[u8])> {
        (value + 1..self.doc.doc.vals.len()).filter_map(|at| {
            let Val { tag, payload } = self.doc.doc.vals[at];
            let start = payload as usize;
            (kind_of(tag) == Kind::Str).then(|| {
                let quote = self.window.start + (start - self.from) - 1;
                (
                    at,
                    quote,
                    &self.doc.doc.text[start..start + (tag >> 8) as usize],
                )
            })
        })
    }

    pub(super) fn finish(mut self) -> Doc {
        self.doc.doc.text.truncate(self.kept);
        self.doc.doc.text.resize(self.kept + PAD, 0);
        self.doc.doc
    }

    /// The values read so far, to look at until more are read. What the last who looked found out went
    /// for the values of then, and is forgotten here, once, not at each of the many places that add some.
    pub(super) fn doc(&mut self) -> &SharedDoc {
        self.doc.places.forget();
        &self.doc
    }

    /// Forgets every value, so that memory holds only the window.
    pub(super) fn clear(&mut self) {
        self.doc.doc.vals.clear();
        self.kept = 0;
    }

    /// Round down inside the copy budget. Looking forward can pull an
    /// unrelated string into memory just to read a number before it.
    fn grow(&mut self, least: usize) {
        let held = self.window.len();
        let start = self.window.end;
        let goal = (start + held.max(LEAST_WINDOW)).max(least + 1);
        // A value that took this much is likely the most of the input, so all of it is copied at once,
        // into fresh buffers: `realloc` of large ones left blocks of every size with the allocator,
        // 2.6 GB behind twenty searches of 25 MB.
        let most = held >= LARGE && held >= (self.input.len() - start) / 8;
        let end = if most || goal >= self.input.len() {
            self.input.len()
        } else if let Some(last) = self.input[start..goal].iter().rposition(|&b| ends_token(b)) {
            start + last + 1
        } else {
            // No boundary in the new bytes. The requested token itself
            // spans the window, so keep its number or literal intact.
            self.input[goal..]
                .iter()
                .position(|&b| ends_token(b))
                .map_or(self.input.len(), |more| goal + more + 1)
        };
        self.doc.doc.text.truncate(self.from + held);
        if most {
            let more = (end - start) / BYTES_PER_VAL;
            let mut text = Vec::with_capacity(self.doc.doc.text.len() + end - start + PAD);
            text.extend_from_slice(&self.doc.doc.text);
            let mut vals = Vec::with_capacity(self.doc.doc.vals.len() + more);
            vals.extend_from_slice(&self.doc.doc.vals);
            (self.doc.doc.text, self.doc.doc.vals) = (text, vals);
        }
        self.doc
            .doc
            .text
            .extend_from_slice(&self.input[self.window.end..end]);
        self.doc.doc.text.resize(self.doc.doc.text.len() + PAD, 0);
        self.window.end = end;
    }

    /// How far the window has to reach for the token refused at `at` in `text`, when it is only cut
    /// by the window's end. A string is followed to its quote at once: read again at each doubling,
    /// a long one cost several reads.
    fn cut_until(&self, at: usize) -> Option<usize> {
        let stands = self.window.start + (at - self.from);
        if stands >= self.window.end {
            return (self.window.end < self.input.len()).then_some(0);
        }
        if self.input[stands] != b'"' {
            return None;
        }
        closing_quote(self.input, stands + 1).filter(|&close| close >= self.window.end)
    }

    /// The window ended between a key and its colon: the loop goes on at a key, not behind one.
    fn take_back_key(&mut self, stop: &mut Stop) {
        if let Some(key) = self.doc.doc.vals.pop() {
            let quote = key.payload as usize - 1;
            self.restore(quote, stop.at);
            (stop.at, stop.want) = (quote, Want::Key);
        }
    }

    /// Puts back the bytes of strings that were decoded in place.
    fn restore(&mut self, from: usize, to: usize) {
        if from < to {
            let stands = self.window.start + (from - self.from);
            self.doc.doc.text[from..to].copy_from_slice(&self.input[stands..stands + (to - from)]);
        }
    }
}

#[test]
fn rejected_excerpts_leave_no_values_or_decoded_window() {
    for bad in [
        b"\"a\\nb\xff\",".as_slice(),
        br#""a\nb"x"#,
        br#"["a\nb",?]"#,
    ] {
        let mut excerpts = Excerpts::of(bad, false, 32);
        let before = excerpts.checkpoint();
        assert!(!matches!(excerpts.read(0), Excerpt::Value { .. }));
        assert_eq!(excerpts.checkpoint(), before);
        assert!(excerpts.window.is_empty());
    }
}

#[test]
fn selection_pays_for_its_token_and_not_the_next_one() {
    let sibling = "x".repeat(1 << 20);
    for wanted in [
        alloc::string::String::from("1"),
        alloc::format!("[{}]", "7".repeat(LEAST_WINDOW * 2)),
        alloc::format!(r#""{}\nend""#, "a".repeat(LEAST_WINDOW)),
        alloc::format!("[{}true]", " ".repeat(LEAST_WINDOW - 2)),
    ] {
        let input = alloc::format!(r#"{wanted},"{sibling}""#);
        let mut excerpts = Excerpts::of(input.as_bytes(), false, 32);
        let Excerpt::Value { end, .. } = excerpts.read(0) else {
            panic!("lost selected token of length {}", wanted.len());
        };
        assert_eq!(end, wanted.len());
        let copied = excerpts.window.len();
        assert!(
            copied <= end.max(LEAST_WINDOW) * 2,
            "copied {copied} for {end}"
        );
    }
}

fn ends_token(byte: u8) -> bool {
    matches!(
        byte,
        b',' | b':' | b'}' | b']' | b'"' | b' ' | b'\t' | b'\n' | b'\r'
    )
}

/// The first quote at or after `at` that no backslash escapes: where the string whose body holds
/// `at` ends. Whatever else the string holds is the caller's to judge.
#[inline]
pub(super) fn closing_quote(bytes: &[u8], at: usize) -> Option<usize> {
    let rest = bytes.get(at..)?;
    let stop = at + partial_json_repair_kernels::string_stop(rest);
    if bytes.get(stop) == Some(&b'"') {
        return Some(stop);
    }
    let end = partial_json_repair_kernels::closing_quote(bytes, stop);
    (end < bytes.len()).then_some(end)
}
