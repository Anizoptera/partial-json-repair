//! A recovered document as JSON text that keeps the source's own spelling.
//!
//! The text is derived from the document and the source, never recorded while parsing: every value
//! and bracket comes from the document, so the text always parses to exactly what `parse` returns,
//! and `parse` pays nothing for it. The source only lends spelling. Every string and most numbers
//! hold their source offset, and one walk pairs the rest with what stands between two such
//! anchors. A wrong pairing (a bracket inside a comment) can cost a space, never content.

use alloc::vec::Vec;
use core::ops::Range;

// ASCII whitespace also accepts form feed, which would invalidate a
// reordered member. Use the same JSON whitespace as the clean reader.
use super::super::is_ws;
use super::{
    BESIDE, Doc, KeptSource, Kind, LONE, UNBRACED,
    check::{plain_to, string_end, string_end_past_controls},
    kind_of,
    text::unescape,
};

mod in_step;

/// Fills the source bytes a recovered string took beyond its text, closing quote included, so the
/// end of its token is known without storing it. No byte of a text input has this value.
pub(crate) const TAKEN: u8 = 0xFF;

/// `PLACED`: the caller asks where each value stands, which every other caller would pay for at
/// each value if it were tested while writing.
struct Speller<'d, const PLACED: bool> {
    doc: &'d Doc,
    json: &'d [u8],
    out: Vec<u8>,
    /// Source bytes to copy as they stand, not yet in `out`.
    run: Range<usize>,
    /// The source is read up to here.
    at: usize,
    end: usize,
    /// No closer stands between here and this anchor: a run of missing closers looks once.
    dry: usize,
    scratch: Vec<u8>,
    /// One for each value, when the caller asks where they stand.
    marks: Vec<Mark>,
    /// The value being written.
    value: usize,
    /// The values do not all stand in the order of the source.
    went_back: bool,
}

/// Where a value stands in the source, and in the text made of it.
#[derive(Clone, Default)]
pub(crate) struct Mark {
    pub(crate) source: Range<usize>,
    pub(crate) text: Range<usize>,
}

/// [`spelled`], and where each value of `doc` stands, by its index.
#[cfg(feature = "select")]
pub(crate) fn marked(doc: &Doc, json: &[u8], extent: Range<usize>) -> (Option<Vec<u8>>, Vec<Mark>) {
    let marks = alloc::vec![Mark::default(); doc.vals.len()];
    let mut speller = Speller::<true>::new(doc, json, extent.clone(), marks);
    speller.root(None);
    let marks = core::mem::take(&mut speller.marks);
    (speller.finish(&extent), marks)
}

/// The root of `doc` as JSON text; `None` when its source text already is that. `extent` holds the
/// root in `json`.
/// `kept`: what of the source it keeps, where the reader noted it.
pub(crate) fn spelled(
    doc: &Doc,
    json: &[u8],
    extent: Range<usize>,
    kept: Option<&KeptSource>,
) -> Option<Vec<u8>> {
    let text = written(doc, json, extent.clone(), kept);
    // The walk alone, which marks the values, must write the same but for the space around damage:
    // see `in_step`.
    #[cfg(all(test, feature = "select"))]
    {
        let walked = marked(doc, json, extent.clone()).0;
        let source = &json[extent];
        let tokens = |text: &Option<Vec<u8>>| {
            let (mut inside, mut escaped) = (false, false);
            let mut text = text.as_deref().unwrap_or(source).to_vec();
            text.retain(|&byte| {
                inside ^= byte == b'"' && !escaped;
                escaped = byte == b'\\' && !escaped;
                inside || !is_ws(byte)
            });
            alloc::string::String::from_utf8_lossy(&text).into_owned()
        };
        assert_eq!(
            tokens(&text),
            tokens(&walked),
            "the two ways to write {:?}",
            alloc::string::String::from_utf8_lossy(json),
        );
    }
    text
}

fn written(
    doc: &Doc,
    json: &[u8],
    extent: Range<usize>,
    kept: Option<&KeptSource>,
) -> Option<Vec<u8>> {
    let mut speller = Speller::<false>::new(doc, json, extent.clone(), Vec::new());
    // Nothing in a trailing comment can close a container. Keep the original
    // extent for source identity, and bound only the search for more tokens.
    if let Some(kept) = kept
        && let super::super::kept::OpenComment::Trailing(range) = &kept.changes.open_comment
        && range.end == json.len()
        && extent.contains(&range.start)
    {
        speller.end = range.start;
    }
    speller.root(kept);
    let text = speller.finish(&extent);
    // The clean loop keeps a raw control byte inside a string, which JSON must escape. In the text
    // written every string has the same quotes, so one look at whole blocks finds them.
    let raw = kept
        .is_some_and(|kept| !kept.parts.is_empty())
        .then(|| without_raw_controls(text.as_deref().unwrap_or(&json[extent])));
    raw.flatten().or(text)
}

impl<'d, const PLACED: bool> Speller<'d, PLACED> {
    fn new(doc: &'d Doc, json: &'d [u8], extent: Range<usize>, marks: Vec<Mark>) -> Self {
        Self {
            doc,
            json,
            out: Vec::new(),
            run: extent.start..extent.start,
            at: extent.start,
            end: extent.end,
            dry: usize::MAX,
            scratch: Vec::new(),
            marks,
            value: 0,
            went_back: false,
        }
    }

    fn finish(mut self, extent: &Range<usize>) -> Option<Vec<u8>> {
        if self.out.is_empty() && self.run == *extent {
            return None;
        }
        self.flush();
        (self.out != self.json[extent.clone()]).then_some(self.out)
    }

    /// The token of the value in hand starts here.
    #[inline(always)]
    fn begins(&mut self) {
        if PLACED {
            self.begins_at(self.at);
        }
    }

    fn begins_at(&mut self, start: usize) {
        let text = self.out.len() + self.run.len();
        if let Some(mark) = self.marks.get_mut(self.value) {
            *mark = Mark {
                source: start..start,
                text: text..text,
            };
        }
    }

    /// The same for a string whose body starts at `body`: a quote JSON does not know is part of it
    /// too.
    fn begins_quoted(&mut self, from: usize, body: usize) {
        const QUOTES: [&str; 13] = [
            "\"\"\"", "'''", "\\\"", "\\'", "\"", "'", "`", "“", "”", "„", "‘", "’", "&quot;",
        ];
        let before = self.json.get(from..body).unwrap_or_default();
        let fence = before.windows(3).rposition(|part| part == b"```");
        let quote = QUOTES
            .iter()
            .find(|quote| before.ends_with(quote.as_bytes()));
        self.begins_at(match (fence, quote) {
            (Some(at), _) => from + at,
            (None, Some(quote)) => body - quote.len(),
            (None, None) => body,
        });
    }

    #[inline(always)]
    fn ends(&mut self, value: usize) {
        if !PLACED {
            return;
        }
        let text = self.out.len() + self.run.len();
        if let Some(mark) = self.marks.get_mut(value) {
            (mark.source.end, mark.text.end) = (self.at, text);
        }
    }

    fn flush(&mut self) {
        if self.out.capacity() == 0 {
            // What the source lacks takes more, most often a few quotes and closers: with no room for
            // them the whole text would move at the end.
            let source = self.end - self.run.start;
            self.out.reserve(source + source / 64 + 2 * in_step::ROOM);
        }
        let Range { start, end } = self.run;
        // Between two repairs stand a few bytes, for which a call to copy them costs more than the
        // copy: a whole block goes over at once, and what the run does not hold goes again.
        const BLOCK: usize = 16;
        match self
            .json
            .get(start..)
            .and_then(<[u8]>::first_chunk::<BLOCK>)
        {
            Some(block) if end - start <= BLOCK => {
                let len = self.out.len() + end - start;
                self.out.extend_from_slice(block);
                self.out.truncate(len);
            }
            _ => self.out.extend_from_slice(&self.json[start..end]),
        }
        self.run = end..end;
    }

    /// Copies source bytes.
    fn keep(&mut self, from: usize, to: usize) {
        if from != self.run.end {
            self.flush();
            self.run.start = from;
        }
        self.run.end = to;
    }

    #[inline(always)]
    fn put(&mut self, bytes: &[u8]) {
        self.flush();
        self.out.extend_from_slice(bytes);
    }

    fn root(&mut self, kept: Option<&KeptSource>) {
        let doc = self.doc;
        // A kept span already supplies document indices. The document owns kind and end.
        let mut open: Vec<usize> = Vec::new();
        let (mut index, mut anchor) = (0, 0);
        // What must stand before the next token.
        let mut separator = None;
        let mut part = 0;
        loop {
            if !PLACED {
                loop {
                    if let Some(kept) = kept {
                        self.keep_parts(kept, &mut part, &mut open, &mut index, &mut separator);
                        if index > 0 && open.is_empty() {
                            return;
                        }
                    }
                    let next = kept.and_then(|kept| kept.parts.get(part));
                    let next = next.map_or((usize::MAX, 0), |part| (part.first, part.inside));
                    let from = self.at;
                    self.in_step(&mut open, &mut index, &mut separator, next);
                    if next.0 != index || self.at == from {
                        break;
                    }
                }
            }
            anchor = anchor.max(index);
            let mut start = self.anchor(anchor);
            while start.is_none() && anchor < doc.vals.len() {
                anchor += 1;
                start = self.anchor(anchor);
            }
            // One behind the cursor belongs to a member whose repeated key moved the ones before.
            let bound = start
                .filter(|&start| start >= self.at)
                .map_or(self.end, |start| start.min(self.end));
            while let Some(&value) = open.last().filter(|&&at| doc.next(at) == index) {
                if PLACED && self.went_back {
                    self.past_children(value);
                }
                self.value = usize::MAX;
                self.close(doc.kind(value) == Kind::Object, bound);
                self.ends(value);
                open.pop();
                separator = Some(b',');
            }
            if index > 0 && open.is_empty() {
                return;
            }
            let object = open.last().is_some_and(|&at| doc.kind(at) == Kind::Object);
            let tag = doc.vals[index].tag;
            self.value = index;
            match kind_of(tag) {
                kind @ (Kind::Array | Kind::Object) => {
                    let byte = if kind == Kind::Object { b'{' } else { b'[' };
                    let start = if index == Doc::ROOT && tag & UNBRACED != 0 {
                        None
                    } else {
                        self.find(bound, |c| c == byte || c == b'(')
                    };
                    let verbatim = start.is_some_and(|at| self.json[at] == byte);
                    self.token(start, separator, &[byte], 1, verbatim);
                    open.push(index);
                    separator = None;
                    index += 1;
                    continue;
                }
                Kind::Str => self.string(index, separator),
                Kind::Number => {
                    let text = doc.number(index).as_bytes();
                    let known = self.anchor(index);
                    let start = known.or_else(|| {
                        self.find(bound, |c| matches!(c, b'0'..=b'9' | b'-' | b'+' | b'.'))
                    });
                    let (len, verbatim) = match known {
                        Some(_) => (text.len(), true),
                        None => (self.word(start), false),
                    };
                    self.token(start, separator, text, len, verbatim);
                }
                kind => {
                    let text: &[u8] = match kind {
                        Kind::True => b"true",
                        Kind::False => b"false",
                        // `NaN` and `undefined` have no JSON spelling but this.
                        _ => b"null",
                    };
                    let start =
                        self.find(bound, |c| c.is_ascii_alphabetic() || c == b'-' || c == b'+');
                    let len = self.word(start);
                    let verbatim = start.is_some_and(|at| spells(self.json, at, len, text));
                    let known = verbatim || start.is_some_and(|at| self.is_whole_literal(at, len));
                    let (start, len) = if known {
                        (start, len)
                    } else {
                        self.odd_literal(bound)
                            .map_or((start, len), |(at, len)| (Some(at), len))
                    };
                    self.token(start, separator, text, len, verbatim);
                }
            }
            self.ends(index);
            separator = Some(if object && separator != Some(b':') {
                b':'
            } else {
                b','
            });
            index += 1;
        }
    }

    /// Copies the source the text keeps, as long as the reader noted it from here on.
    fn keep_parts(
        &mut self,
        kept: &KeptSource,
        next: &mut usize,
        open: &mut Vec<usize>,
        index: &mut usize,
        separator: &mut Option<u8>,
    ) {
        while let Some(part) = kept.parts.get(*next) {
            // The walk is past it already.
            if part.first < *index || part.at < self.at {
                *next += 1;
                continue;
            }
            if part.first > *index || open.last() != Some(&part.inside) {
                return;
            }
            // Its comma does not belong here.
            if part.after_value && separator.is_none() && self.json.get(part.at) == Some(&b',') {
                *next += 1;
                continue;
            }
            self.space(part.at, separator.filter(|_| !part.after_value));
            let (changes, opened) = kept.of(*next);
            self.copy_changed(part.at, part.to, changes);
            self.at = part.to;
            (*index, *separator) = (part.values, part.separator);
            while open.last().is_some_and(|&at| at != part.around) {
                open.pop();
            }
            open.extend(opened);
            *next += 1;
        }
    }

    /// Where the token of the value at `index` starts, when the document knows it.
    fn anchor(&self, index: usize) -> Option<usize> {
        let val = self.doc.vals.get(index)?;
        let at = val.payload as usize;
        match kind_of(val.tag) {
            _ if at >= self.json.len() => None,
            // Right after the cursor a quote before it belongs to what was read.
            Kind::Str => {
                let quoted = at != self.at && at > 0 && self.json[at - 1] == b'"';
                Some(at - usize::from(quoted))
            }
            Kind::Number if val.tag & BESIDE == 0 => Some(at),
            _ => None,
        }
    }

    #[inline(always)]
    fn find(&self, bound: usize, fits: impl Fn(u8) -> bool) -> Option<usize> {
        // Nearly always the token follows its separator and plain space.
        let mut at = self.at;
        while at < bound && matches!(self.json[at], b' ' | b',' | b':' | b'\n' | b'\r' | b'\t') {
            at += 1;
        }
        if at < bound && fits(self.json[at]) {
            return Some(at);
        }
        self.find_past_damage(bound, fits)
    }

    #[cold]
    fn find_past_damage(&self, bound: usize, fits: impl Fn(u8) -> bool) -> Option<usize> {
        past_comments(self.json, self.at, bound)
            .find(|&(_, byte)| fits(byte))
            .map(|(at, _)| at)
    }

    /// Whether the word at `at` is a literal by itself (`True`, `None`): nothing but layout stands
    /// before it, and what follows ends the value, so no longer spelling starts or goes on here.
    /// Asked before [`Self::odd_literal`], which searches past damage and comments.
    fn is_whole_literal(&self, at: usize, len: usize) -> bool {
        let layout = |c: &u8| matches!(c, b' ' | b',' | b':' | b'\n' | b'\r' | b'\t');
        matches!(self.json.get(at + len), Some(b',' | b'}' | b']'))
            && self
                .json
                .get(self.at..at)
                .is_some_and(|gap| gap.iter().all(layout))
            // Python's come first: they are the commonest, and the lookup tries every spelling.
            && (matches!(&self.json[at..at + len], b"True" | b"False" | b"None")
                || crate::scalars::literal_of(&self.json[at..at + len]).is_some())
    }

    /// Where a literal starts that JSON does not know (`~`, `−∞`, `nan(ind)`, `1.#INF00`), and its
    /// length. `None` for one the end of the input cut.
    #[cold]
    fn odd_literal(&self, bound: usize) -> Option<(usize, usize)> {
        use crate::scalars::literal_prefix;
        let end = bound.max(self.at);
        past_comments(self.json, self.at, end).find_map(|(at, byte)| {
            let text = &self.json[at..self.end.max(at)];
            // `Infi`: the end of the input cut it, though a shorter spelling is a literal too.
            let cut = || {
                let word = text.trim_ascii_end();
                let cut = crate::scalars::cut_literal(word, true);
                matches!(cut, crate::scalars::Cut::Value(_)).then_some(word.len())
            };
            let len = cut().or_else(|| literal_prefix(text)).or_else(|| {
                // `- Infinity`: the sign stands apart.
                let gap = text[1..]
                    .iter()
                    .take_while(|&&c| matches!(c, b' ' | b'\t'))
                    .count();
                let apart = gap > 0 && matches!(byte, b'-' | b'+');
                apart.then(|| literal_prefix(&text[1 + gap..]).map(|len| 1 + gap + len))?
            })?;
            Some((at, len))
        })
    }

    /// Length of the word at `start`.
    fn word(&self, start: Option<usize>) -> usize {
        self.json[start.unwrap_or(self.json.len())..]
            .iter()
            .take_while(|c| c.is_ascii_alphanumeric() || matches!(c, b'-' | b'+' | b'.' | b'_'))
            .count()
    }

    /// Goes on to `start`, copying the white space before it and the one separator that belongs
    /// there. A missing separator is written before the space, an unusual space as a plain one. The
    /// space after a stray mark goes with the mark.
    #[inline(always)]
    fn space(&mut self, start: usize, separator: Option<u8>) {
        if start < self.at {
            return self.go_back(start, separator);
        }
        let from = self.at;
        self.at = start.max(from);
        let is_space = |at: usize| is_ws(self.json[at]);
        let mut at = from;
        while at < start && is_space(at) {
            at += 1;
        }
        if let Some(separator) = separator {
            if at < start && self.json[at] == separator {
                at += 1;
                while at < start && is_space(at) {
                    at += 1;
                }
            } else {
                return self.damaged_space(from, start, Some(separator));
            }
        }
        // An opening quote of another kind goes, the space before it stays.
        if at < start && !(at + 1 == start && self.json[at] == b'\'') {
            return self.damaged_space(from, start, separator);
        }
        self.keep(from, at);
    }

    /// Goes back to `start`: the value before it was written later, under a repeated key.
    #[cold]
    fn go_back(&mut self, start: usize, separator: Option<u8>) {
        self.went_back = true;
        self.dry = usize::MAX;
        if let Some(separator) = separator {
            self.put(&[separator]);
        }
        let space = self.json[..start]
            .iter()
            .rev()
            .take_while(|&&b| is_ws(b))
            .count();
        self.keep(start - space, start);
        self.at = start;
    }

    /// Goes past all members of the container at `value`, the last written not being the last read.
    #[cold]
    fn past_children(&mut self, value: usize) {
        let mut child = value + 1;
        while child < self.doc.next(value) {
            self.at = self.at.max(self.marks[child].source.end);
            child = self.doc.next(child);
        }
    }

    #[inline(never)]
    fn damaged_space(&mut self, from: usize, start: usize, separator: Option<u8>) {
        let mut at = None;
        if let Some(separator) = separator {
            at = past_comments(self.json, from, start)
                .find(|&(_, byte)| byte == separator)
                .map(|(at, _)| at);
            if at.is_none() {
                self.put(&[separator]);
            }
        }
        let (mut stray, mut unusual) = (false, 0);
        for (i, byte) in past_comments(self.json, from, start) {
            if at == Some(i) {
                self.keep(i, i + 1);
                stray = false;
            } else if stray || i < unusual {
            } else if is_ws(byte) {
                self.keep(i, i + 1);
            } else if let n @ 1.. = crate::chars::extra_whitespace_len(&self.json[i..start]) {
                self.put(b" ");
                unusual = i + n;
            } else {
                stray = true;
            }
        }
    }

    /// Writes one token that is `text`: the `len` source bytes at `start` when they spell it, which
    /// `verbatim` tells.
    fn token(
        &mut self,
        start: Option<usize>,
        separator: Option<u8>,
        text: &[u8],
        len: usize,
        verbatim: bool,
    ) {
        let Some(start) = start else {
            self.space(self.at, separator);
            if PLACED {
                // What the source never spelled starts where its first part does.
                let rest = self.json.get(self.at..self.end).unwrap_or_default();
                let layout = |b: &u8| b.is_ascii_whitespace() || *b == b',';
                self.begins_at(self.at + rest.iter().take_while(|b| layout(b)).count());
            }
            self.put(text);
            return;
        };
        self.space(start, separator);
        self.begins();
        self.at = (start + len).min(self.end);
        if verbatim && start + len <= self.end {
            self.keep(start, self.at);
        } else {
            self.put(text);
        }
    }

    fn close(&mut self, object: bool, bound: usize) {
        let text = if object { b"}" } else { b"]" };
        let start = if self.dry == bound {
            None
        } else {
            self.find(bound, |c| matches!(c, b'}' | b']' | b')'))
        };
        if start.is_none() {
            self.dry = bound;
        }
        let verbatim = start.is_some_and(|at| self.json[at] == text[0]);
        self.token(start, None, text, 1, verbatim);
    }

    fn string(&mut self, index: usize, separator: Option<u8>) {
        let doc = self.doc;
        let text = doc.bytes(index);
        let body = doc.vals[index].payload as usize;
        if body >= self.json.len() {
            // A cut string with the caller's suffix: the source ends inside it.
            let start = self.find(self.end, |c| !c.is_ascii_whitespace());
            self.space(start.unwrap_or(self.at), separator);
            self.begins();
            self.at = self.end;
            self.put(b"\"");
            escape(text, &mut self.out);
            self.out.push(b'"');
            return;
        }
        let start = self.anchor(index).unwrap_or(self.at);
        let from = self.at.min(start);
        self.space(start, separator);
        if PLACED {
            self.begins_quoted(from, body);
        }
        let quoted = start + 1 == body;
        let after = body + text.len();
        if quoted && plain_to(self.json, body) == after && self.json.get(after) == Some(&b'"') {
            self.at = after + 1;
            self.keep(start, self.at);
            return;
        }
        // The source spells it with escapes: kept when they are JSON's and mean this text.
        let spelled = quoted.then(|| string_end(self.json, body)).flatten();
        if let Some(end) = spelled {
            self.scratch.clear();
            unescape(&self.json[body..end], &mut self.scratch, false, false);
            if self.scratch == text {
                self.at = end + 1;
                self.keep(start, self.at);
                return;
            }
        }
        // Spelled so but for raw control bytes: those alone are escaped.
        if quoted
            && spelled.is_none()
            && let Some(end) = string_end_past_controls(self.json, body)
        {
            self.scratch.clear();
            unescape(&self.json[body..end], &mut self.scratch, false, false);
            if self.scratch == text
                && let Some(raw) = without_raw_controls(&self.json[start..=end])
            {
                self.at = end + 1;
                self.put(&raw);
                return;
            }
        }
        self.at = if doc.text[after] == TAKEN {
            after
                + doc.text[after..]
                    .iter()
                    .take_while(|&&c| c == TAKEN)
                    .count()
        } else {
            // A following quote can open the next token. Only recovery
            // knows which closing bytes it consumed and marks them TAKEN.
            after
        };
        let lone = doc.vals[index].tag as u8 & LONE != 0;
        if !lone && plain_to(text, 0) == text.len() && self.json[body..after] == *text {
            // The text stands in the source, only its quotes do not.
            if quoted {
                self.keep(start, after);
            } else {
                self.put(b"\"");
                self.keep(body, after);
            }
            self.put(b"\"");
            return;
        }
        self.put(b"\"");
        escape(text, &mut self.out);
        self.out.push(b'"');
    }
}

/// `json` with the control bytes that stand raw inside its strings escaped; `None` without any.
fn without_raw_controls(json: &[u8]) -> Option<Vec<u8>> {
    let (blocks, tail) = json.as_chunks::<64>();
    // Text on one line, which has none anywhere, is told by the least byte of each block.
    let least = |bytes: &[u8]| bytes.iter().fold(u8::MAX, |least, &byte| least.min(byte));
    if least(tail) >= b' ' && blocks.iter().all(|block| least(block) >= b' ') {
        return None;
    }
    let mut carry = crate::index::Carry::default();
    let (mut out, mut done) = (Vec::new(), 0);
    let mut escape_in = |mut raw: u64, from: usize| {
        while raw != 0 {
            let at = from + raw.trailing_zeros() as usize;
            out.extend_from_slice(&json[done..at]);
            escape(&json[at..=at], &mut out);
            (raw, done) = (raw & (raw - 1), at + 1);
        }
    };
    for (i, block) in blocks.iter().enumerate() {
        escape_in(carry.raw_controls(block), i * 64);
    }
    if let Some(block) = carry.finish(tail) {
        escape_in(block.control & block.inside, blocks.len() * 64);
    }
    (done > 0).then(|| {
        out.extend_from_slice(&json[done..]);
        out
    })
}

/// Whether the `len` bytes at `at` are `text`. A token is short: a call to compare costs more.
fn spells(json: &[u8], at: usize, len: usize, text: &[u8]) -> bool {
    len == text.len()
        && json
            .get(at..at + len)
            .is_some_and(|word| word.iter().eq(text))
}

/// The bytes from `from` to `to` that are no comment, each with its offset.
fn past_comments(json: &[u8], from: usize, to: usize) -> impl Iterator<Item = (usize, u8)> + '_ {
    use crate::chars::CommentEnd::{Closed, Open};
    let mut at = from;
    core::iter::from_fn(move || {
        while at < to {
            let byte = json[at];
            if byte == b'/' && matches!(json.get(at + 1), Some(b'/' | b'*')) {
                let (Closed(end) | Open(end)) =
                    crate::chars::comment_end(json, json[at + 1], at + 2);
                at = end;
                continue;
            }
            at += 1;
            return Some((at - 1, byte));
        }
        None
    })
}

// Local edits and recovered values must spell a raw control the same way.
pub(super) fn short_escape(byte: u8) -> Option<&'static str> {
    Some(match byte {
        b'\n' => "\\n",
        b'\r' => "\\r",
        b'\t' => "\\t",
        0x08 => "\\b",
        0x0c => "\\f",
        _ => return None,
    })
}

/// Appends `text` as the body of a JSON string, a lone surrogate as its escape.
fn escape(text: &[u8], out: &mut Vec<u8>) {
    const HEX: &[u8; 16] = b"0123456789abcdef";
    let unit = |out: &mut Vec<u8>, unit: u16| {
        out.extend_from_slice(b"\\u");
        for shift in [12, 8, 4, 0] {
            out.push(HEX[usize::from(unit >> shift & 15)]);
        }
    };
    let mut at = 0;
    loop {
        let plain = partial_json_repair_kernels::string_stop(&text[at..]);
        // Every surrogate starts with this byte, and so do some letters.
        let plain = partial_json_repair_kernels::find(&text[at..at + plain], b"\xED");
        out.extend_from_slice(&text[at..at + plain]);
        at += plain;
        let Some(&byte) = text.get(at) else {
            return;
        };
        at += 1;
        match byte {
            b'"' | b'\\' => out.extend_from_slice(&[b'\\', byte]),
            0..0x20 => match short_escape(byte) {
                Some(short) => out.extend_from_slice(short.as_bytes()),
                None => unit(out, u16::from(byte)),
            },
            // WTF-8 spells a surrogate `ED A0..BF xx`, which is no UTF-8.
            0xED if text[at] >= 0xA0 => {
                let (high, low) = (u16::from(text[at] & 0x3f), u16::from(text[at + 1] & 0x3f));
                unit(out, 0xD000 | high << 6 | low);
                at += 2;
            }
            _ => out.push(byte),
        }
    }
}
