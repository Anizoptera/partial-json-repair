//! Where a quoted string starts and ends, and what its text is.
//!
//! A quote is judged by what stands on both sides of it. In order:
//! 1. a separator follows: it closes the string;
//! 2. the text before it ends in separators and the text after it reads as the next key or item:
//!    the string lost its closing quote, and this one opens the next string;
//! 3. prose follows: it is part of the text (`scalars::quote_verdict`).

use alloc::vec::Vec;

use super::{Kind, LONE, NONE, Recovery, Repair, Signs, Val, kind_of, spelled::TAKEN};
use crate::{
    report::{AzaJsonErrorKind, AzaJsonRepairKind},
    scalars::{ForeignOpener, QuoteFollower, quoted::ForeignBody},
};

#[cfg(test)]
std::thread_local!(static QUOTED_INPUT: core::cell::Cell<usize> = const { core::cell::Cell::new(0) });

pub(super) struct Quoted {
    pub(super) value: Val,
    /// Where reading goes on.
    pub(super) end: usize,
    /// The input ended before a closing quote.
    pub(super) cut: bool,
}

/// How a string's source spells its text.
#[derive(Clone, Copy, PartialEq)]
enum Spelling {
    /// Every byte is text.
    Raw,
    /// JSON and JavaScript escapes.
    Escaped,
    /// A document pasted as another string's body this many times: each escape is escaped again.
    Pasted(u8),
}

/// Escapes a string's source holds that JSON lacks.
#[derive(Clone, Copy, Default)]
pub(super) struct Escapes {
    /// One past the first JavaScript escape's backslash. Zero means absent.
    script: usize,
    /// No language's, or one the caller asked to keep as spelled.
    invalid: bool,
    /// Only the surrounding delimiter decides whether this escape was needed.
    apostrophe: bool,
    /// None where one was needed: a quote that is text.
    missing: bool,
    /// A control character JSON wants escaped stood in the part that was let go.
    control: bool,
}

impl Escapes {
    /// Decoding can split a token across joined strings or input chunks.
    fn extend(&mut self, other: Self, from: usize) {
        if self.script == 0 && other.script != 0 {
            self.script = from + other.script;
        }
        self.invalid |= other.invalid;
        self.apostrophe |= other.apostrophe;
        self.control |= other.control;
    }
}

/// How far the quotes in a string are judged.
#[derive(Clone, Copy)]
struct Judging {
    at: usize,
    /// A quote taken as text waits for its partner.
    inner: bool,
    /// The first quote taken as text. Left without a partner by the end, it was the closer.
    first: Option<usize>,
    /// JSON pasted into the text may still be whole: one that is not shows that no later one is.
    snippets: bool,
    /// A complete pasted value contains quotes. This survives a pause
    /// independently of the unmatched quote that may still close the string.
    pasted: bool,
    /// The last two backslashes that start an escape.
    escapes: [Option<usize>; 2],
}

/// The longest escape, `\u{10FFFF}`.
const LONGEST_ESCAPE: usize = 10;

impl Judging {
    fn missing_escape_before(&self, end: usize) -> bool {
        self.pasted || self.first.is_some_and(|quote| quote < end)
    }

    fn at(at: usize) -> Self {
        Self {
            at,
            inner: false,
            first: None,
            snippets: true,
            pasted: false,
            escapes: [None; 2],
        }
    }

    /// Up to where the text is decoded for good: what follows may complete the last escape, or
    /// join it with the half of a surrogate pair before it. A line break at the end of the text may
    /// show that the closing quote is lost: then neither it nor a comma before it is text.
    fn settled(&self, json: &[u8]) -> usize {
        let text = &json[..self.at.min(json.len())];
        if self.at >= json.len() && text.last().is_some_and(u8::is_ascii_whitespace) {
            let line = text.trim_ascii_end();
            // What stands behind a backslash goes with it.
            if line.last() != Some(&b'\\') && text[line.len()..].contains(&b'\n') {
                let before = line.strip_suffix(b",");
                let before = before.filter(|before| before.last() != Some(&b'\\'));
                return self.decoded(json).min(before.unwrap_or(line).len());
            }
        }
        self.decoded(json)
    }

    /// [`Self::settled`] for the escapes alone.
    fn decoded(&self, json: &[u8]) -> usize {
        let [before, Some(last)] = self.escapes else {
            return self.at;
        };
        // Most escapes are one letter, and nothing after it changes them.
        let len = match json.get(last + 1) {
            None | Some(b'u' | b'U' | b'x' | b'0'..=b'9' | b'\r') => LONGEST_ESCAPE,
            Some(_) => 2,
        };
        // Not where the text ends: the judging may have stopped within the escape.
        if last + len <= self.at {
            return self.at;
        }
        let high = |at: usize| {
            matches!(
                json.get(at..at + 4),
                Some([
                    b'\\',
                    b'u',
                    b'd' | b'D',
                    b'8' | b'9' | b'a' | b'b' | b'A' | b'B'
                ])
            )
        };
        let from = match before {
            Some(at) if at + 6 == last && high(at) => at,
            _ => last,
        };
        // Four digits are a whole one of JSON's, and so are the two halves of a pair.
        match crate::escapes::escape(json, from) {
            Ok((_, len)) if from + len <= self.at => self.at,
            _ => from,
        }
    }
}

/// A string the text ends inside, read for good up to `read`.
pub(super) struct OpenString {
    open: usize,
    pub(super) quote: u8,
    key: bool,
    /// It takes more than the caller lets the stream keep.
    pub(super) over: bool,
    reading: Judging,
    read: usize,
    /// How long its text is up to there, and how long the text last shown was.
    len: usize,
    shown: usize,
    /// It holds half a surrogate pair.
    lone: bool,
    /// Something was taken out of it (`Recovery::clean_text`).
    cleaned: bool,
    escapes: Escapes,
}

impl OpenString {
    /// How many bytes at the end of its text more input may still change.
    pub(super) fn unsettled(&self) -> usize {
        self.shown - self.len
    }

    /// Where text that is read to `to` and holds nothing to judge or decode takes what follows as
    /// it stands. `None`: it is no such text.
    pub(super) fn takes_at(&self, to: usize) -> Option<usize> {
        let calm = !self.key && !self.over && self.shown == self.len;
        (calm && self.read == to && self.reading.at == to).then_some(self.open + 1 + self.len)
    }

    /// Takes `new`, which stands at `at` in the source and ends `out`: has `out` end in what it
    /// spells, and says how long that is. `None`, with nothing taken: it holds a quote to judge, a control character or
    /// more than one-letter escapes.
    pub(super) fn take(&mut self, new: &[u8], at: usize, out: &mut Vec<u8>) -> Option<usize> {
        let len = Self::append(new, self.quote, at, out, &mut self.reading.escapes)?;
        self.read += new.len();
        self.reading.at += new.len();
        self.len += len;
        self.shown += len;
        Some(len)
    }

    // Both kinds of open string spell ordinary text and short escapes alike. Leave all
    // judgement to recovery when the chunk could close the string or change an earlier byte.
    pub(super) fn append(
        new: &[u8],
        quote: u8,
        at: usize,
        out: &mut Vec<u8>,
        previous: &mut [Option<usize>; 2],
    ) -> Option<usize> {
        let (mut from, before) = (0, out.len());
        let mut escapes = *previous;
        while from < new.len() {
            let mut to = from;
            let stop = loop {
                to += partial_json_repair_kernels::string_stop(&new[to..]);
                match new.get(to) {
                    // The other quote is text.
                    Some(&byte) if byte != quote && matches!(byte, b'"' | b'\'') => to += 1,
                    stop => break stop,
                }
            };
            if to == new.len() && from == 0 {
                // It spells itself.
                break;
            }
            out.extend_from_slice(&new[from..to]);
            from = to;
            if let Some(&stop) = stop {
                let letter = new.get(to + 1).filter(|_| stop == b'\\')?;
                out.push(crate::escapes::simple_escape(*letter)?.get());
                escapes = [escapes[1], Some(at + to)];
                from += 2;
            }
        }
        *previous = escapes;
        Some(if from == 0 {
            new.len()
        } else {
            out.len() - before
        })
    }

    /// Up to where its source is read for good.
    pub(super) fn read_to(&self) -> usize {
        self.read
    }

    /// Where its text starts.
    #[cfg(feature = "select")]
    pub(super) fn starts(&self) -> usize {
        self.open + 1
    }

    #[cfg(feature = "select")]
    pub(super) fn is_key(&self) -> bool {
        self.key
    }

    /// The first quote in it taken as text: it may turn out to have been the closing one.
    #[cfg(feature = "select")]
    pub(super) fn first_inner_quote(&self) -> Option<usize> {
        self.reading.first
    }

    /// Where the part starts that may not be let go: `back` bytes before the end of what is read,
    /// in the middle of no escape. `None`: all of it stays. `value`: it is not known to be too long.
    pub(super) fn lets_go(&self, json: &[u8], value: bool, back: usize) -> Option<usize> {
        if self.key || value && !self.over {
            return None;
        }
        let start = self.open + 1;
        let mut from = self.read.checked_sub(back).filter(|&from| from > start)?;
        let near = from.saturating_sub(LONGEST_ESCAPE).max(start);
        if let Some(slash) = json[near..from].iter().rposition(|&b| b == b'\\') {
            let slash = near + slash;
            let run = json[start..=slash]
                .iter()
                .rev()
                .take_while(|&&b| b == b'\\');
            // A pair of backslashes is whole, and one more may be with what follows it. Text of another
            // script has an escape every few bytes, so waiting for a stretch without any would keep
            // all of it: where one starts is as good a place, unless it is half of a character.
            let whole = |(_, len): (char, usize)| slash + len <= from;
            if run.count() % 2 == 1 && !crate::escapes::escape(json, slash).is_ok_and(whole) {
                from = match &json[start..slash] {
                    [
                        ..,
                        b'\\',
                        b'u',
                        b'd' | b'D',
                        b'8' | b'9' | b'a' | b'b' | b'A' | b'B',
                        _,
                        _,
                    ] => slash - 6,
                    // The same half as the source holds it.
                    [.., 0xED, 0xA0..=0xFF, _] => slash - 3,
                    _ => slash,
                };
            }
        }
        while json[from] & 0xC0 == 0x80 {
            from -= 1;
        }
        // What stands there is taken for the opening quote.
        (from > self.open + 1).then(|| from - 1)
    }

    /// Moves on to `to`, up to where its text left without a read (`Recovery::flow`), and says whether
    /// it did. Its text is not decoded: at least `least` bytes are to be let go right after.
    #[cfg(feature = "select")]
    pub(super) fn pass_over(&mut self, json: &[u8], to: usize, back: usize, least: usize) -> bool {
        let judged = &self.reading;
        if judged.first.is_some() || judged.pasted || self.key {
            return false;
        }
        let (mut at, mut escapes) = (judged.at, judged.escapes);
        loop {
            at += partial_json_repair_kernels::string_stop(json.get(at..to).unwrap_or_default());
            at += match json.get(at..to) {
                None | Some([]) => break,
                // What another escape means for the end of the string is for the read to say.
                Some([b'\\', next, ..]) if crate::escapes::simple_escape(*next).is_some() => {
                    escapes = [escapes[1], Some(at)];
                    2
                }
                // The flow found it within a word.
                Some([b'\'', ..]) if self.quote == b'"' => 1,
                _ => return false,
            };
        }
        let read = core::mem::replace(&mut self.read, to);
        if at != to
            || self
                .lets_go(json, false, back)
                .is_none_or(|from| from < least)
        {
            self.read = read;
            return false;
        }
        (self.reading.at, self.reading.escapes) = (to, escapes);
        (self.len, self.shown) = (0, 0);
        true
    }

    /// `source` of it is about to go.
    pub(super) fn leaves(&mut self, source: &[u8]) {
        // Every byte is looked at, which the compiler does many at a time.
        self.escapes.control |= source.iter().fold(false, |any, &b| any | (b < 0x20));
    }

    /// Its text before `from` is gone: the byte there stands for its opening quote.
    pub(super) fn start_at(&mut self, from: usize) {
        let moved = |at: usize| at.saturating_sub(from);
        (self.open, self.read) = (0, 1);
        if self.escapes.script != 0 {
            // A discarded prefix is represented by its original opening position.
            self.escapes.script = moved(self.escapes.script).max(1);
        }
        (self.len, self.shown, self.lone) = (0, 0, false);
        self.reading.at = moved(self.reading.at);
        self.reading.first = self.reading.first.map(moved);
        self.reading.escapes = self
            .reading
            .escapes
            .map(|at| at.filter(|&at| at > from).map(moved));
    }

    /// Where its text stands decoded over its source, and behind that, up to where it is read, what is
    /// left of earlier decoding: escaped text is shorter than its source, so putting that back for each
    /// token copied a long string over and over. Whoever gives the string up puts all of it back.
    pub(super) fn written_over(&self) -> core::ops::Range<usize> {
        let from = self.open + 1;
        from..self.read.max(from + self.shown)
    }
}

/// Where a string stands, as far as it tells what a quote of the other kind in it is.
#[derive(Clone, Copy)]
pub(super) struct Place {
    /// The quote that opened the string.
    pub(super) quote: u8,
    /// Its container is an object: a key comes next.
    pub(super) object: bool,
    /// A `)` is a closer there.
    pub(super) called: bool,
}

/// What stands behind a quote of the other kind.
#[derive(Clone, Copy, PartialEq)]
pub(super) enum Behind {
    /// What no document goes on with: the quote is text, whatever follows.
    Text,
    /// The next key or item.
    Json,
    /// Nothing but layout, separators and closers, or not even them.
    End,
    /// The beginning of a key or item. What it is has yet to arrive.
    Begun,
}

impl Place {
    /// What stands behind the quote of the other kind at `at`. Damaged text closes a string with one
    /// (`"v','k": 1`), and code in a string holds many, a separator or closer after them too
    /// (`c == '}' || c == ','`), so the separator proves nothing: the document has to go on after it.
    /// `fits`: whether the containers around the string take this closer next.
    ///
    /// The one verdict for the text as a whole and for what of it may leave a stream early.
    pub(super) fn behind(self, json: &[u8], at: usize, mut fits: impl FnMut(u8) -> bool) -> Behind {
        if opens_quotation(&json[..at]) {
            return Behind::Text;
        }
        let mut at = at + 1;
        let (mut comma, mut line) = (false, false);
        // Behind a closer it may be either.
        let mut key = Some(self.object);
        let mut opened = 0_usize;
        loop {
            let Some(&byte) = json.get(at) else {
                return Behind::End;
            };
            match byte {
                b' ' | b'\t' => {}
                b'\n' | b'\r' => line = true,
                b',' => comma = true,
                b'{' | b'[' if comma => {
                    (key, opened) = (Some(byte == b'{'), opened + 1);
                }
                b'}' | b']' | b')' if byte != b')' || self.called => {
                    if opened == 0 && !fits(byte) {
                        return Behind::Text;
                    }
                    (key, opened) = (None, opened.saturating_sub(1));
                    comma = false;
                }
                b'/' => match json.get(at + 1) {
                    None => return Behind::Begun,
                    Some(&kind @ (b'/' | b'*')) => {
                        use crate::chars::CommentEnd::{Closed, Open};
                        match crate::chars::comment_end(json, kind, at + 2) {
                            Closed(end) => at = end,
                            Open(_) => return Behind::Begun,
                        }
                        continue;
                    }
                    Some(_) => break,
                },
                // A separator may be escaped as if it stood in a string.
                b'\\' => match json.get(at + 1) {
                    None => return Behind::Begun,
                    Some(b',' | b'{' | b'}' | b'[' | b']') => {}
                    Some(_) => break,
                },
                0x21..=0x7f => break,
                _ => match crate::chars::extra_whitespace_width(&json[at..]) {
                    None => return Behind::Begun,
                    Some(0) => break,
                    Some(width) => {
                        at += width;
                        continue;
                    }
                },
            }
            at += 1;
        }
        let next = json[at];
        // The next string, or the end of this one after all.
        if next == self.quote {
            return Behind::Json;
        }
        // Nothing follows a closer without a comma but another line.
        if !(comma || line) {
            return Behind::Text;
        }
        self.goes_on(&json[at..], key)
    }

    /// Whether `rest` starts with a key, an item, or what `key` leaves open.
    fn goes_on(self, rest: &[u8], key: Option<bool>) -> Behind {
        let blank = |b: &&u8| matches!(b, b' ' | b'\t');
        let (from, len) = match rest[0] {
            b'\'' | b'"' | b'`' => {
                let mut len = 0;
                loop {
                    match rest.get(1 + len) {
                        None => return Behind::Begun,
                        Some(b'\'' | b'"' | b'`' | b'\n' | b'\r') => break,
                        Some(&byte) => len += 1 + usize::from(byte == b'\\'),
                    }
                }
                // `'k":`: this quote and that of the key are of the other kind.
                let mixed = rest[1 + len] == self.quote && key != Some(false);
                if rest[1 + len] != rest[0] {
                    let colon = rest[2 + len..].iter().find(|b| !blank(b));
                    return match colon {
                        None if mixed => Behind::Begun,
                        Some(b':' | b'=') if mixed && len > 0 => Behind::Json,
                        _ => Behind::Text,
                    };
                }
                (1, len)
            }
            // A quote of another script.
            0xE2 => return Behind::Json,
            _ => {
                let inside =
                    |b: &&u8| b.is_ascii_alphanumeric() || matches!(b, b'_' | b'$' | b'-' | b'.');
                (0, rest.iter().take_while(inside).count())
            }
        };
        let after = &rest[from + len + from..];
        let after = &after[after.iter().take_while(blank).count()..];
        let text = rest[from..from + len].trim_ascii_start();
        match after.first() {
            None if from + len > 0 => Behind::Begun,
            Some(b':' | b'=') if key != Some(false) && len > 0 => Behind::Json,
            // A key that lost its opening quote.
            Some(&b) if b == self.quote && from == 0 && len > 0 => Behind::Json,
            // An item's text rarely starts with punctuation, what code has between two strings does.
            Some(b',' | b'}' | b']' | b')' | b'\n' | b'\r')
                if key != Some(true)
                    && !matches!(
                        text.first(),
                        None | Some(b',' | b']' | b'}' | b':' | b')' | b';')
                    ) =>
            {
                Behind::Json
            }
            _ => Behind::Text,
        }
    }
}

/// Whether a quote of the other kind behind `before` opens a quotation in the text, so that it cannot be
/// the one that closed the text.
const fn opens_quotation(before: &[u8]) -> bool {
    matches!(
        before.last(),
        Some(b' ' | b'\t' | b'\n' | b'(' | b'[' | b'{' | b',' | b'=' | b':')
    )
}

/// The body of a string: its source range and where reading goes on.
struct Body {
    to: usize,
    end: usize,
    cut: bool,
}

impl Recovery<'_, '_> {
    #[inline]
    pub(super) fn byte(&self, at: usize) -> Option<u8> {
        let byte = self.json.get(at).copied();
        if byte.is_none() {
            self.touched.set(true);
        }
        byte
    }

    /// The text from `at` on.
    pub(super) fn units(&self, at: usize) -> impl Iterator<Item = u32> + Clone + '_ {
        (at..).map_while(|i| self.byte(i).map(u32::from))
    }

    pub(super) fn place_quoted(&self, quote: u8) -> Place {
        let open = self.stand.open;
        Place {
            quote,
            object: open != NONE && kind_of(self.vals[open].tag) == Kind::Object,
            called: self.call || self.in_tuple(),
        }
    }

    /// The quoted string at the cursor in any spelling; `None` when none stands there. The cursor
    /// does not move.
    pub(super) fn quoted(&mut self, key: bool) -> Option<Quoted> {
        self.escapes = Escapes::default();
        let within = self.stand.within;
        let read = self.read_quoted(key)?;
        // A later quote can replace a guessed closer even inside a
        // container that looks closed at this chunk boundary.
        self.stand.at_the_end |= self.touched.get();
        let at = self.stand.at;
        if let Some(slash) = self.escapes.script.checked_sub(1) {
            self.note(Repair::JavascriptEscape, slash);
        }
        if self.escapes.invalid
            || self.escapes.apostrophe
                && within.or_else(|| self.json.get(at).copied()) != Some(b'\'')
        {
            self.note(Repair::InvalidEscape, at);
        }
        if self.escapes.missing {
            self.note(Repair::UnescapedQuote, at);
        }
        if read.cut {
            self.note(Repair::UnclosedString, at);
        }
        // A raw control character has no switch: only a caller who wants plain JSON refuses it.
        if !self.options.repair_broken
            && (self.escapes.control || self.json[at..read.end].iter().any(|&b| b < 0x20))
        {
            self.refuse(AzaJsonErrorKind::UnparsableSpan, None, at, self.vals.len());
        }
        Some(read)
    }

    fn read_quoted(&mut self, key: bool) -> Option<Quoted> {
        let at = self.stand.at;
        // A growing preview must not send the whole prefix back through quote recognition.
        #[cfg(test)]
        QUOTED_INPUT.set(QUOTED_INPUT.get() + self.json.len() - at);
        if let Some(quote) = self.stand.within {
            #[cfg(feature = "select")]
            if quote == super::WORD {
                return None;
            }
            if quote == b'\'' {
                self.note(Repair::SingleQuote, at);
            }
            let read = self.judged(quote, key);
            if !read.cut {
                self.stand.within = None;
                if let Some(room) = &mut self.room {
                    room.passed = true;
                }
            }
            return Some(read);
        }
        match self.byte(at)? {
            b'"' => {
                if self.byte(at + 1) == Some(b'"') {
                    if let Some(read) = self.foreign(key) {
                        return Some(read);
                    }
                    if let Some(to) = self.doubled_close(key) {
                        self.note(Repair::DoubledQuote, at);
                        return Some(self.store(
                            at + 2,
                            &Body {
                                to,
                                end: to + 2,
                                cut: false,
                            },
                            Spelling::Escaped,
                        ));
                    }
                }
                Some(self.judged(b'"', key))
            }
            b'\'' => {
                self.note(Repair::SingleQuote, at);
                Some(self.judged(b'\'', key))
            }
            b'`' => {
                if !key && let Some(read) = self.foreign(key) {
                    return Some(read);
                }
                self.paired(1, b"`", b'\'', key, Spelling::Escaped)
            }
            b'\\' => {
                let slashes = self.json[at..].iter().take_while(|&&b| b == b'\\').count();
                if self.byte(at + slashes) != Some(b'"') {
                    return None;
                }
                if slashes == 1 {
                    return self.foreign(key);
                }
                let quote = &self.json[at..=at + slashes];
                let from = at + quote.len();
                let Some(to) = self.json[from..]
                    .windows(quote.len())
                    .position(|w| w == quote)
                else {
                    // Its closer may yet arrive.
                    self.stand.at_the_end = true;
                    self.touched.set(true);
                    return None;
                };
                let to = to + from;
                self.note(Repair::ForeignQuote, at);
                let levels = (slashes + 1).ilog2() as u8;
                Some(self.store(
                    from,
                    &Body {
                        to,
                        end: to + quote.len(),
                        cut: false,
                    },
                    Spelling::Pasted(levels),
                ))
            }
            0xE2 => match self.json.get(at..at + 3)? {
                // “ ” „
                [_, 0x80, 0x9c..=0x9e] => {
                    self.paired(3, "\u{201d}".as_bytes(), b'"', key, Spelling::Raw)
                }
                // ‘
                [_, 0x80, 0x98] => self.paired(3, "\u{2019}".as_bytes(), b'\'', key, Spelling::Raw),
                _ => None,
            },
            b'&' => self.foreign(key),
            _ => None,
        }
    }

    /// `"""…"""`, `\"…\"`, `&quot;…&quot;` and a Markdown fence.
    fn foreign(&mut self, key: bool) -> Option<Quoted> {
        let at = self.stand.at;
        let rests = self.touched.get();
        let ForeignOpener::Read(found) = crate::scalars::foreign_string(self.units(at), true, !key)
        else {
            return None;
        };
        self.note(Repair::ForeignQuote, at);
        let spelling = match found.decode {
            ForeignBody::Raw => Spelling::Raw,
            ForeignBody::Escaped => Spelling::Escaped,
            ForeignBody::Pasted => Spelling::Pasted(1),
        };
        let from = at + found.body;
        let mut to = at + found.end;
        let mut close = found.close;
        // A triple quote ends only at another triple. The final escape can still change
        // while its digits or a surrogate's second half are arriving.
        if close == 0
            && spelling == Spelling::Escaped
            && !key
            && !rests
            && let Some(live) = &mut self.live
            && !self.json[from.max(to.saturating_sub(LONGEST_ESCAPE))..to].contains(&b'\\')
        {
            live.preview(from, b'"');
        }
        // `\\"` is a quote in the text whose escape lost a backslash, never the closing `\"`.
        while spelling == Spelling::Pasted(1)
            && close > 0
            && self.json[from..to]
                .iter()
                .rev()
                .take_while(|&&b| b == b'\\')
                .count()
                % 4
                == 1
            && self.separates(to + close, key).is_none()
        {
            match self.json[to + close..]
                .windows(2)
                .position(|w| w == b"\\\"")
            {
                Some(next) => to += close + next,
                None => {
                    // A plain quote is provisional until the pasted closer arrives.
                    self.touched.set(true);
                    (to, close) = (self.json.len(), 0);
                }
            }
        }
        // Opened as `\"` and closed as `"`.
        if close == 0
            && spelling == Spelling::Pasted(1)
            && let Some(to) = (from..self.json.len())
                .find(|&i| self.json[i] == b'"' && self.separates(i + 1, key).is_some())
        {
            return Some(self.store(
                from,
                &Body {
                    to,
                    end: to + 1,
                    cut: false,
                },
                spelling,
            ));
        }
        Some(self.store(
            from,
            &Body {
                to,
                end: to + close,
                cut: close == 0,
            },
            spelling,
        ))
    }

    /// A string opened by a quote of `opener` bytes that `close` closes. Text written by people and
    /// models often closes it with a plain quote instead, which counts where a separator follows.
    fn paired(
        &mut self,
        opener: usize,
        close: &[u8],
        plain: u8,
        key: bool,
        spelling: Spelling,
    ) -> Option<Quoted> {
        let from = self.stand.at + opener;
        let place = 1_u8
            << (u8::from(key) | u8::from(self.in_object()) << 1 | u8::from(self.in_tuple()) << 2);
        if close == b"`" && self.lone_ticks & place != 0 {
            return None;
        }
        // `x´: people close a backtick with the accent beside it on the keyboard.
        let accent = if close == b"`" { "´" } else { "’" }.as_bytes();
        // A closer that is also an apostrophe or an inner tick counts only before a separator.
        let judged = close != "\u{201d}".as_bytes();
        let mut i = from;
        while let Some(byte) = self.byte(i) {
            let n = if self.json[i..].starts_with(close) {
                close.len()
            } else if self.json[i..].starts_with(accent) {
                accent.len()
            } else if byte == plain || byte == b'"' {
                1
            } else {
                i += 1 + usize::from(byte == b'\\' && spelling == Spelling::Escaped);
                continue;
            };
            let follows = self.separates(i + n, key);
            if n == close.len() && !judged
                || follows.is_some_and(|next| byte == close[0] || self.item_follows(next))
            {
                self.note(Repair::ForeignQuote, self.stand.at);
                return Some(self.store(
                    from,
                    &Body {
                        to: i,
                        end: i + n,
                        cut: false,
                    },
                    spelling,
                ));
            }
            i += n;
        }
        self.stand.at_the_end = true;
        self.touched.set(true);
        // A lone tick is a mark, not an opener.
        if close == b"`" {
            self.lone_ticks |= place;
            return None;
        }
        self.note(Repair::ForeignQuote, self.stand.at);
        Some(self.store(
            from,
            &Body {
                to: self.json.len(),
                end: self.json.len(),
                cut: true,
            },
            spelling,
        ))
    }

    /// The closing pair of `""x""`: an empty string touched by text is an opener written twice.
    fn doubled_close(&mut self, key: bool) -> Option<usize> {
        let from = self.stand.at + 2;
        if !matches!(self.byte(from), Some(b) if b >= 0x80 || b.is_ascii_alphanumeric()) {
            return None;
        }
        let quote =
            (from..).find(|&i| matches!(self.byte(i), None | Some(b'"' | b'\n' | b'\r')))?;
        // A missing second quote or separator can still turn an empty
        // token into a doubled one, even across a closing bracket.
        if quote + 1 >= self.json.len() {
            self.stand.at_the_end = true;
        }
        (self.byte(quote) == Some(b'"')
            && self.byte(quote + 1) == Some(b'"')
            && self.separates(quote + 2, key).is_some())
        .then_some(quote)
    }

    /// The separator that ends a key or value, past layout from `at`: its offset, or the input's end.
    #[inline]
    pub(super) fn separates(&self, at: usize, key: bool) -> Option<usize> {
        match self.byte(at) {
            Some(b':') if key => Some(at),
            Some(b',' | b'}' | b']') if !key => Some(at),
            _ => self.separates_past_layout(at, key),
        }
    }

    fn separates_past_layout(&self, mut at: usize, key: bool) -> Option<usize> {
        loop {
            at = self.past_layout(at);
            match self.byte(at) {
                None => return Some(self.json.len()),
                Some(b':' | b'=') if key => return Some(at),
                Some(b',' | b'}' | b']') if !key => return Some(at),
                Some(b')') if !key && (self.call || self.in_tuple()) => return Some(at),
                Some(b'\\') if self.escapes_delimiter(at) => at += 1,
                _ => return None,
            }
        }
    }

    /// Past white space and comments from `at`.
    fn past_layout(&self, mut at: usize) -> usize {
        loop {
            match self.byte(at) {
                Some(b' ' | b'\t' | b'\n' | b'\r') => at += 1,
                Some(b'/') if matches!(self.byte(at + 1), Some(b'/' | b'*')) => {
                    use crate::chars::CommentEnd::{Closed, Open};
                    // An open one ends where the text does, which the next step asks for.
                    match crate::chars::comment_end(self.json, self.json[at + 1], at + 2) {
                        Closed(end) | Open(end) => at = end,
                    }
                }
                None | Some(0x21..=0x7e) => return at,
                Some(_) => match crate::chars::extra_whitespace_len(&self.json[at..]) {
                    0 => return at,
                    n => at += n,
                },
            }
        }
    }

    /// Whether the text after the separator at `at` goes on as JSON: what separates a quote that ends
    /// a value from one inside a sentence (`"yes", then left"`).
    fn item_follows(&self, at: usize) -> bool {
        if self.byte(at) != Some(b',') {
            return true;
        }
        let rest = self.json[at + 1..].trim_ascii_start();
        let next = self.json.len() - rest.len();
        match self.byte(next).as_ref() {
            None | Some(b'"' | b'\'' | b'`' | b'\\' | b'}' | b']' | b',' | b'/' | 0xE2) => true,
            Some(_) if self.in_object() => {
                let word = rest
                    .iter()
                    .take_while(|&&b| b.is_ascii_alphanumeric() || matches!(b, b'_' | b'$' | b'-'))
                    .count();
                word > 0 && self.separates(next + word, true).is_some()
            }
            Some(_) => self.item_at(next),
        }
    }

    /// The string opened by `quote` at the cursor. Where more undecided text would be held than the
    /// caller takes, the quote it waits for is text: that loses nothing the source wrote.
    fn judged(&mut self, quote: u8, key: bool) -> Quoted {
        // Most strings of a damaged text are whole: a quote with its separator right after it is
        // the closer, and there is nothing to judge. `judge` finds the same by the same two steps.
        // In text still arriving `judge` goes on where it stopped instead.
        if self.live.is_none() {
            let from = self.stand.at + 1;
            let to = from + partial_json_repair_kernels::string_stop(&self.json[from..]);
            if to >= self.stand.text_to
                && self.json.get(to) == Some(&quote)
                && match self.json.get(to + 1) {
                    Some(b':') => key,
                    Some(b',' | b'}' | b']') => !key,
                    _ => false,
                }
            {
                let whole = Body {
                    to,
                    end: to + 1,
                    cut: false,
                };
                return self.store(from, &whole, Spelling::Raw);
            }
        }
        loop {
            let repairs = (self.log.repairs.len(), self.log.refusals.len());
            let rests = self.touched.get();
            let (read, doubt) = self.judge(quote, key);
            let bound = self.options.max_buffer.get();
            let Some(doubt) = doubt
                .filter(|&at| !rests && self.json.len() - at > bound && !self.options.fail_fast)
            else {
                return read;
            };
            self.log.repairs.truncate(repairs.0);
            self.log.refusals.truncate(repairs.1);
            self.touched.set(false);
            self.restore(self.stand.at, read.end.min(self.held));
            self.stand.text_to = doubt + 1;
            self.cut_by_limit(AzaJsonRepairKind::ReplayCut, doubt, self.path());
        }
    }

    /// The string opened by `quote` at the cursor, each quote in it judged by the rules above, and
    /// the first quote whose reading rests on text still to come.
    fn judge(&mut self, quote: u8, key: bool) -> (Quoted, Option<usize>) {
        let json = self.json;
        let literal = self.options.keep_script_escapes;
        let open = self.stand.at;
        let root = self.stand.open == NONE;
        let mut from = open + 1;
        let arriving = self.arriving();
        let carried = self.carried(open, key);
        let refused = self.log.refused;
        let noted = self.log.repairs.len();
        let mut reading = carried.as_ref().map_or(Judging::at(from), |c| c.reading);
        if reading.first.is_some() {
            self.judge_sentence();
        }
        // The same before the first quote whose reading rests on where the text ends.
        let mut settled = reading;
        let rests = self.touched.get();
        let mut i = reading.at;
        // What was decoded so far, once the text is no single source range.
        let mut pieces: Option<Vec<u8>> = None;
        // Where each piece starts in the source, and how long the text was before it.
        let mut starts: Vec<(usize, usize)> = Vec::new();
        let mut doubled = false;
        let mut doubt = None;
        let body = loop {
            if arriving && !self.touched.get() {
                reading.at = i;
                settled = reading;
                doubt = None;
            }
            i += partial_json_repair_kernels::string_stop(json.get(i..).unwrap_or_default());
            let Some(byte) = json.get(i).copied() else {
                if arriving {
                    if !self.touched.replace(true) {
                        reading.at = i;
                        if i > json.len() {
                            // The letter of the last escape has yet to arrive.
                            reading.at = json.len() - 1;
                        }
                        settled = reading;
                    }
                    if pieces.is_none() && !rests && refused == self.log.refused {
                        return (
                            self.open_string((open, quote), key, settled, carried),
                            doubt,
                        );
                    }
                    break Body {
                        to: json.len(),
                        end: json.len(),
                        cut: true,
                    };
                }
                let body = self.unclosed(open, quote, key);
                match reading.first {
                    Some(at) if reading.inner && !body.cut && pieces.is_none() => {
                        break Body {
                            to: at,
                            end: at + 1,
                            cut: false,
                        };
                    }
                    _ => break body,
                }
            };
            if byte != quote {
                if byte == b'\\' {
                    // One whose letter has yet to arrive is met again, and must not push out the first half
                    // of a surrogate pair before it.
                    if !(arriving && i + 1 == json.len()) {
                        reading.escapes = [reading.escapes[1], Some(i)];
                    }
                    // Never into the middle of a character, which what is read so far may end behind.
                    i += usize::from(json.get(i + 1).is_none_or(u8::is_ascii));
                }
                i += 1;
                continue;
            }
            if i < self.stand.text_to {
                reading.inner = !reading.inner;
                reading.first.get_or_insert(i);
                i += 1;
                continue;
            }
            doubt = doubt.or(Some(i));
            let closed = Body {
                to: i,
                end: i + 1,
                cut: false,
            };
            let separator = self.separates(i + 1, key);
            if !doubled && let Some(next) = separator {
                self.stand.at_the_end |= next == json.len();
                if key || !reading.inner || self.item_follows(next) {
                    break closed;
                }
                reading.inner = false;
                i += 1;
                continue;
            }
            if !key && quote == b'"' && reading.snippets {
                match self.snippet(open, i) {
                    Snippet::No => {}
                    Snippet::Open => {
                        self.stand.at_the_end = true;
                        self.touched.set(true);
                        reading.snippets = false;
                    }
                    Snippet::Ends(at) => {
                        reading.pasted = true;
                        i = at;
                        continue;
                    }
                }
            }
            if !root && let Some(to) = self.lost_close(open, i, quote, key) {
                if !key && let Some(to) = self.guessed_end(open, to) {
                    self.note(Repair::GuessedStringEnd, to);
                    break Body {
                        to,
                        end: to,
                        cut: false,
                    };
                }
                self.note(Repair::MissingQuote, to);
                break Body {
                    to: self.other_quote(open, to, quote),
                    end: to,
                    cut: false,
                };
            }
            if key {
                break closed;
            }
            // A colon follows: this quote closes a key, and the value before it ended unnoticed.
            if self.key_pending()
                && !doubled
                && self
                    .separates(i + 1, true)
                    .is_some_and(|at| at < json.len())
            {
                // The key stands in text pasted here with its quotes unescaped.
                if reading.inner {
                    reading.inner = false;
                    i += 1;
                    continue;
                }
                if let Some(to) = self.other_close(open, i, quote) {
                    self.note(Repair::QuoteMismatch, to);
                    break Body {
                        to,
                        end: to + 1,
                        cut: false,
                    };
                }
            }
            let verdict = if let Some(units) = self.joined(i + 1, quote) {
                Some(QuoteFollower::Join(units))
            } else if quote == b'\'' {
                crate::scalars::apostrophe_verdict(self.units(i + 1), true)
            } else {
                let prev = (i > open + 1).then(|| u32::from(json[i - 1]));
                crate::scalars::quote_verdict(prev, doubled, self.units(i + 1), true)
            };
            match verdict {
                Some(QuoteFollower::Text)
                    if !root || reading.first.is_some() || self.is_one_text(open, quote) =>
                {
                    self.judge_sentence();
                    reading.inner = !reading.inner;
                    reading.first.get_or_insert(i);
                    i += 1;
                }
                Some(QuoteFollower::Join(units)) => {
                    self.note(Repair::StringConcatenation, i + 1);
                    let text = pieces.get_or_insert_default();
                    starts.push((from, text.len()));
                    self.escapes
                        .extend(unescape(&json[from..i], text, literal, false), from);
                    i += 1 + units;
                    from = i;
                }
                Some(QuoteFollower::Doubled) if !root => {
                    if !doubled {
                        self.note(Repair::DoubledQuote, i);
                    }
                    doubled = true;
                    let text = pieces.get_or_insert_default();
                    starts.push((from, text.len()));
                    self.escapes
                        .extend(unescape(&json[from..=i], text, literal, false), from);
                    i += 2;
                    from = i;
                }
                _ => break closed,
            }
        };
        self.escapes.missing = reading.missing_escape_before(body.to);
        if let Some(carried) = carried {
            let over = carried.written_over();
            self.restore(over.start, over.end.min(self.held));
        }
        let doubt = doubt.filter(|_| arriving && self.touched.get());
        let read = match pieces {
            // The scan met every backslash up to the end it chose, but for those of pasted JSON and one
            // at the end of the text, which it steps past.
            None if reading.escapes[1].is_none() && !reading.pasted && i <= json.len() => {
                self.store(from, &body, Spelling::Raw)
            }
            None => self.store(from, &body, Spelling::Escaped),
            Some(mut text) => {
                // Joined pieces share one decoded value. Later syntax may still undo a
                // join, so only a preview can advance beyond it.
                if body.cut
                    && arriving
                    && !key
                    && !rests
                    && !reading.inner
                    && settled.settled(json) == json.len()
                    && let Some(live) = &mut self.live
                {
                    live.preview(open + 1, quote);
                }
                // It may end before a piece that was read: that text is the next value's.
                if body.to < from
                    && let Some(&(start, len)) = starts.iter().rfind(|start| start.0 <= body.to)
                {
                    text.truncate(len);
                    from = start;
                    self.unnote_after(body.to, noted);
                }
                self.escapes.extend(
                    unescape(&json[from..body.to.max(from)], &mut text, literal, body.cut),
                    from,
                );
                self.store_text(open + 1, &text, &body)
            }
        };
        (read, doubt)
    }

    /// A string with quotes in it in a list without brackets names things in a sentence:
    /// `"a", "b" or "c"`.
    fn judge_sentence(&mut self) {
        if self.is_unbraced() && self.stand.depth == 1 && !self.in_object() {
            self.stand.signs = Signs::Prose;
        }
    }

    /// Takes back the repairs from number `noted` on that stand after `to`: that text is read again.
    #[cold]
    fn unnote_after(&mut self, to: usize, noted: usize) {
        let to = self.log.origin.wrapping_add(to);
        let mut later = self.log.repairs.split_off(noted);
        later.retain(|repair| repair.at <= to);
        self.log.repairs.append(&mut later);
    }

    /// The string opened at `open`, as far as earlier reads over a shorter text got with it.
    fn carried(&mut self, open: usize, key: bool) -> Option<OpenString> {
        let string = self.live.as_mut()?.take_string()?;
        if string.open == open && string.key == key {
            return Some(string);
        }
        let over = string.written_over();
        self.restore(over.start, over.end.min(self.held));
        None
    }

    /// A string the text ends inside, as far as it goes. What an earlier read decoded stays, so a
    /// long string costs each view what arrived since the last one.
    fn open_string(
        &mut self,
        (open, quote): (usize, u8),
        key: bool,
        reading: Judging,
        carried: Option<OpenString>,
    ) -> Quoted {
        let json = self.json;
        let literal = self.options.keep_script_escapes;
        let mut string = carried.unwrap_or(OpenString {
            open,
            quote,
            key,
            over: self.stand.within.is_some(),
            reading,
            read: open + 1,
            len: 0,
            shown: 0,
            lone: false,
            cleaned: false,
            escapes: Escapes::default(),
        });
        string.reading = reading;
        self.hold(json.len());
        let to = reading.settled(json).max(string.read);
        for (to, stays) in [(to, true), (json.len(), false)] {
            let source = &json[string.read..to];
            let at = open + 1 + string.len;
            let mut lone = string.lone;
            let len = if at == string.read && !source.contains(&b'\\') {
                // A view shown before may have written there.
                self.restore(string.read, to);
                source.len()
            } else {
                let mut text = Vec::with_capacity(source.len());
                let met = unescape(source, &mut text, literal, !stays);
                // Half a character shows once the other half may no longer follow.
                if !stays
                    && self.arriving()
                    && !self.stops()
                    && let [.., 0xed, 0xa0..=0xaf, _] = text[..]
                {
                    text.truncate(text.len() - 3);
                }
                self.text[at..at + text.len()].copy_from_slice(&text);
                if stays {
                    string.escapes.extend(met, string.read);
                }
                text.len()
            };
            let cleaned = self.clean_text(at, at + len);
            let len = cleaned.map_or(len, |end| end - at);
            lone |= !(self.source.utf8 && at == string.read)
                && partial_json_repair_kernels::utf8_text(&self.text[at..at + len]).is_none();
            string.shown = string.len + len;
            if stays {
                (string.read, string.len, string.lone) = (to, string.shown, lone);
                string.cleaned |= cleaned.is_some();
            } else {
                // A caller who gets parts of a value is told once the string ended.
                #[cfg(feature = "select")]
                let whole = self.picks.is_none();
                #[cfg(not(feature = "select"))]
                let whole = true;
                if whole && (string.cleaned || cleaned.is_some()) {
                    self.note_cleaned(open + 1, open + 1 + string.shown);
                }
                self.escapes.extend(string.escapes, 0);
                self.escapes.missing = reading.missing_escape_before(to);
                let value = Val {
                    tag: (string.shown as u64) << 8
                        | Kind::Str as u64
                        | if lone { u64::from(LONE) } else { 0 },
                    payload: (open + 1) as u64,
                };
                if let Some(live) = &mut self.live {
                    live.continue_string(string);
                }
                return Quoted {
                    value,
                    end: json.len(),
                    cut: true,
                };
            }
        }
        unreachable!("the last part returns")
    }

    /// `+` and the next quoted piece of one text (`'a' +⏎ 'b'`, a comment between them): how many
    /// bytes from `at` to past its opening quote.
    fn joined(&self, at: usize, quote: u8) -> Option<usize> {
        let plus = self.past_layout(at);
        if self.byte(plus) != Some(b'+') {
            return None;
        }
        let next = self.past_layout(plus + 1);
        (self.byte(next) == Some(quote)).then_some(next + 1 - at)
    }

    /// Whether the string the input starts with runs to the input's last quote. An odd one among its
    /// quotes has no partner, so it is a mark in the text (`"a 24" screen"`); an even number may be
    /// several quoted words of a sentence.
    fn is_one_text(&mut self, open: usize, quote: u8) -> bool {
        self.stand.at_the_end = true;
        self.touched.set(true);
        let text = self.json[open..].trim_ascii_end();
        quote == b'"'
            && text.last() == Some(&quote)
            && text.iter().filter(|&&b| b == quote).count() % 2 == 1
    }

    /// `to` without a quote of the other kind that closes the text (`"v'`).
    fn other_quote(&mut self, open: usize, to: usize, quote: u8) -> usize {
        let other = if quote == b'"' { b'\'' } else { b'"' };
        let text = &self.json[open + 1..to];
        if text.last() == Some(&other)
            && !opens_quotation(&text[..text.len() - 1])
            && text.iter().filter(|&&b| b == other).count() % 2 == 1
        {
            self.note(Repair::QuoteMismatch, to - 1);
            to - 1
        } else {
            to
        }
    }

    /// Whether the quote at `at` opens the first string of JSON pasted into the text with its quotes
    /// unescaped (`"see {"b":1} here"`). An opener after a comma or on a new line is the next record
    /// instead: the string lost its end.
    fn snippet(&self, open: usize, at: usize) -> Snippet {
        let json = self.json;
        let before = json[open + 1..at].trim_ascii_end();
        let Some((&opener @ (b'{' | b'['), text)) = before.split_last() else {
            return Snippet::No;
        };
        let start = open + 1 + text.len();
        let end = at
            + 1
            + json[at + 1..]
                .iter()
                .take_while(|b| !matches!(b, b'"' | b'\n' | b'\r'))
                .count();
        let lead = text.iter().rfind(|b| !matches!(b, b' ' | b'\t'));
        if matches!(lead, Some(b'\n' | b','))
            || self.byte(end) != Some(b'"')
            || self.separates(end + 1, opener == b'{').is_none()
        {
            return Snippet::No;
        }
        let (mut depth, mut i) = (0_usize, start);
        while let Some(&byte) = json.get(i) {
            match byte {
                b'{' | b'[' => depth += 1,
                b'}' | b']' => {
                    depth -= 1;
                    if depth == 0 {
                        return Snippet::Ends(i + 1);
                    }
                }
                b'"' => {
                    i += 1;
                    while json.get(i).is_some_and(|&b| b != b'"') {
                        i += 1 + usize::from(json[i] == b'\\');
                    }
                }
                _ => {}
            }
            i += 1;
        }
        Snippet::Open
    }

    /// The quote of the other kind that closes the text and has the rest of the document after it
    /// (`"v','k": 1`). One between letters is an apostrophe, one with a partner before it a quotation.
    fn other_close(&self, open: usize, to: usize, quote: u8) -> Option<usize> {
        let other = if quote == b'"' { b'\'' } else { b'"' };
        let json = &self.json[..to];
        let letter = |at: usize| {
            json.get(at)
                .is_some_and(|b| b.is_ascii_alphanumeric() || *b >= 0x80)
        };
        let mut paired = true;
        for (at, &byte) in json.iter().enumerate().skip(open + 1) {
            if byte != other || at > open + 1 && letter(at - 1) && letter(at + 1) {
                continue;
            }
            if paired
                && let Some(separator) = self.separates(at + 1, false)
                && separator < to
            {
                let mut container = self.stand.open;
                let fits = |closer: u8| {
                    if container == NONE {
                        return false;
                    }
                    let val = self.vals[container];
                    container = val.payload as usize;
                    closer == b')' || (kind_of(val.tag) == Kind::Object) == (closer == b'}')
                };
                // Text cut in the middle holds such quotes far more often than damage makes one, so what
                // has yet to arrive is no evidence. Closers alone are: `{"a":"v'}`.
                if let Behind::Json | Behind::End =
                    self.place_quoted(quote).behind(self.json, at, fits)
                {
                    return Some(at);
                }
            }
            paired = !paired;
        }
        None
    }

    /// Where the string opened at `open` really ended, when the quote at `at` opens the next string
    /// instead of closing this one.
    fn lost_close(&mut self, open: usize, at: usize, quote: u8, key: bool) -> Option<usize> {
        let json = self.json;
        if !key && let Some(end) = self.next_record(open, at) {
            if self.through == super::ReadThrough::Member && self.stand.depth == 1 {
                self.through = super::ReadThrough::RecordBreak;
            }
            return Some(end);
        }
        // The string this quote would open, on its line, and what follows it.
        let mut next = at + 1;
        while json
            .get(next)
            .is_some_and(|&b| b != quote && !matches!(b, b'\n' | b'\r'))
        {
            next += 1 + usize::from(json[next] == b'\\');
        }
        let next = (self.byte(next) == Some(quote)).then_some(next);
        let body = without_comment(&json[open + 1..at]);
        if key {
            return self.colon_inside(open, at);
        }
        let next = next?;
        let text = body.len()
            - body
                .iter()
                .rev()
                .take_while(|b| {
                    matches!(
                        b,
                        b',' | b'{' | b'}' | b'[' | b']' | b' ' | b'\t' | b'\n' | b'\r'
                    )
                })
                .count();
        let run = &json[open + 1 + text..at];
        let run = if body.len() < at - open - 1 {
            // A comment stands between the two on a line of its own.
            b"\n"
        } else {
            run
        };
        if run.is_empty() {
            return None;
        }
        let object = self.after_run(run)?;
        let separator = self.separates(next + 1, object)?;
        // An item's text rarely starts with punctuation; the space between two strings does.
        let starts = json[at + 1..next].trim_ascii_start();
        (separator < json.len() || !object)
            .then_some(())
            .filter(|()| {
                object || !matches!(starts.first(), None | Some(b',' | b']' | b'}' | b':'))
            })
            .map(|()| open + 1 + text)
    }

    /// Where the string opened at `open` was cut, when the quote at `at` opens the first key of the next
    /// record of a log. Its line is a whole object, and another one or the end follows: JSON pasted into
    /// a text has the rest of that text after it instead.
    fn next_record(&mut self, open: usize, at: usize) -> Option<usize> {
        let json = self.json;
        let start = at.checked_sub(1).filter(|&i| json[i] == b'{')?;
        let end = start
            .checked_sub(1)
            .filter(|&i| i > open && json[i] == b'\n')?;
        let length = json[start..].iter().position(|&b| b == b'\n');
        let next = length.and_then(|n| json[start + n..].iter().find(|b| !b.is_ascii_whitespace()));
        if next.is_none() {
            self.stand.at_the_end = true;
            self.touched.set(true);
            if self.arriving() {
                return None;
            }
        }
        let line = &json[start..length.map_or(json.len(), |n| start + n)];
        (next.is_none_or(|&b| b == b'{')
            && super::is_json(line.trim_ascii_end(), self.options.max_depth.get()))
        .then(|| end - usize::from(json[end - 1] == b'\r'))
    }

    /// Follows separators and brackets from after a value: whether the place they lead to is an
    /// object's (its key comes next). `None` when they cannot stand there.
    fn after_run(&self, run: &[u8]) -> Option<bool> {
        let mut open = self.stand.open;
        // Containers the run itself opens, innermost in the lowest bit.
        let (mut inside, mut count) = (0_u32, 0);
        let (mut comma, mut line) = (false, false);
        for &byte in run {
            match byte {
                b',' => comma = true,
                b'\n' | b'\r' => line = true,
                b'{' | b'[' => {
                    if !comma || count == 16 {
                        return None;
                    }
                    inside = inside << 1 | u32::from(byte == b'{');
                    count += 1;
                }
                b'}' | b']' => {
                    let object = byte == b'}';
                    if count > 0 {
                        if (inside & 1 == 1) != object {
                            return None;
                        }
                        inside >>= 1;
                        count -= 1;
                    } else {
                        if open == NONE || (kind_of(self.vals[open].tag) == Kind::Object) != object
                        {
                            return None;
                        }
                        open = self.vals[open].payload as usize;
                    }
                    comma = false;
                }
                _ => {}
            }
        }
        let object = if count > 0 {
            inside & 1 == 1
        } else {
            open != NONE && kind_of(self.vals[open].tag) == Kind::Object
        };
        (open != NONE && (comma || line && object)).then_some(object)
    }

    /// The colon of a key that lost its closing quote (`"name:"x"`, `"n:1,`): the first one in the
    /// body with a value after it.
    fn colon_inside(&self, open: usize, at: usize) -> Option<usize> {
        let json = self.json;
        let colon = json[open + 1..at].iter().position(|&b| b == b':')? + open + 1;
        let value = colon
            + 1
            + json[colon + 1..]
                .iter()
                .take_while(|b| b.is_ascii_whitespace())
                .count();
        if value >= at {
            // The quote itself opens the value.
            return (value == at).then_some(colon);
        }
        (matches!(json[value], b'{' | b'[') || self.item_at(value)).then_some(colon)
    }

    /// The first line break before `to` in a string without a closing quote that a separator or a
    /// bare key with its colon follows. The break may as well be text, so only a caller who asked
    /// reads it so.
    fn guessed_end(&self, open: usize, to: usize) -> Option<usize> {
        let json = self.json;
        if self.stand.open == NONE || !self.switches.allows(Repair::GuessedStringEnd) {
            return None;
        }
        self.touched.set(true);
        (open + 1..to).find(|&at| {
            if !matches!(json[at], b'\n' | b'\r') {
                return false;
            }
            let rest = json[at..].trim_ascii_start();
            let word = rest
                .iter()
                .take_while(|b| b.is_ascii_alphanumeric() || matches!(b, b'_' | b'$' | b'-'))
                .count();
            let next = json.len() - rest.len() + word;
            match rest.first() {
                Some(b',' | b'}' | b']') => true,
                _ => {
                    word > 0
                        && self.in_object()
                        && json[next..].trim_ascii_start().starts_with(b":")
                }
            }
        })
    }

    /// The end of a string no later quote closes: closers at the very end that the text did not open
    /// are the document's.
    fn unclosed(&mut self, open: usize, quote: u8, key: bool) -> Body {
        self.stand.at_the_end = true;
        let json = self.json;
        let all = Body {
            to: json.len(),
            end: json.len(),
            cut: true,
        };
        if key {
            if let Some(colon) = self.colon_inside(open, json.len()) {
                self.note(Repair::MissingQuote, colon);
                return Body {
                    to: self.other_quote(open, colon, quote),
                    end: colon,
                    cut: false,
                };
            }
            return all;
        }
        if let Some(to) = self.other_close(open, json.len(), quote) {
            self.note(Repair::QuoteMismatch, to);
            return Body {
                to,
                end: to + 1,
                cut: false,
            };
        }
        if let Some(to) = self.guessed_end(open, json.len()) {
            self.note(Repair::GuessedStringEnd, to);
            return Body {
                to,
                end: to,
                cut: false,
            };
        }
        let end = json.trim_ascii_end().len();
        let body = &json[open + 1..end.max(open + 1)];
        let run = body
            .iter()
            .rev()
            .take_while(|b| matches!(b, b'}' | b']' | b' ' | b'\t' | b'\n' | b'\r'))
            .count();
        // Skip closers whose opener the text holds. Brackets of JSON in the text count outside its own
        // escaped strings.
        let escaped_quote = |i: usize| body[i] == quote && i > 0 && body[i - 1] == b'\\';
        let strings = (0..body.len()).filter(|&i| escaped_quote(i)).count() % 2 == 0;
        let (mut nest, mut from, mut within) = (0_usize, None, false);
        for (i, &b) in body.iter().enumerate() {
            within ^= strings && escaped_quote(i);
            match b {
                _ if within => {}
                b'{' | b'[' => nest += 1,
                b'}' | b']' if nest > 0 => nest -= 1,
                b'}' | b']' if i >= body.len() - run => {
                    from = Some(i);
                    break;
                }
                _ => {}
            }
        }
        let Some(from) = from.map(|i| open + 1 + i) else {
            // `"x',` at the end: the other quote closed it.
            let text = body.len()
                - body
                    .iter()
                    .rev()
                    .take_while(|b| matches!(b, b',' | b' ' | b'\t'))
                    .count();
            let to = self.other_quote(open, open + 1 + text, quote);
            if text < body.len() && to < open + 1 + text {
                return Body {
                    to,
                    end: to + 1,
                    cut: false,
                };
            }
            return all;
        };
        // Text cut behind the quotation it had just begun: `c == '}`.
        let other = if quote == b'"' { b'\'' } else { b'"' };
        let text = &json[open + 1..from];
        if text.strip_suffix(&[other]).is_some_and(opens_quotation) {
            return all;
        }
        let mut container = self.stand.open;
        for &b in &json[from..end] {
            if !matches!(b, b'}' | b']') {
                continue;
            }
            if container == NONE
                || (kind_of(self.vals[container].tag) == Kind::Object) != (b == b'}')
            {
                return all;
            }
            container = self.vals[container].payload as usize;
        }
        self.note(Repair::MissingQuote, from);
        // Layout with a line break in it stands before the closer, not in the text.
        let text = &json[open + 1..from];
        let trimmed = text.trim_ascii_end().len();
        let layout = text[trimmed..].iter().any(|b| matches!(b, b'\n' | b'\r'));
        let to = open + 1 + if layout { trimmed } else { text.len() };
        Body {
            to: self.other_quote(open, to, quote),
            end: from,
            cut: false,
        }
    }

    // Only decode a whole identifier. A partial escape or punctuation can
    // belong to a literal key such as a path. Never rename part of one.
    pub(super) fn bare_key(&mut self, to: usize, end: usize) -> Val {
        let from = self.stand.at;
        let escaped = self.json[from..to].contains(&b'\\');
        if escaped && let Some(name) = identifier(&self.json[from..to]) {
            let body = Body {
                to,
                end,
                cut: false,
            };
            return self.store_text(from, name.as_bytes(), &body).value;
        }
        self.hold(end);
        // No more than the quote that closes it.
        self.text[to..end].iter_mut().for_each(|b| *b = TAKEN);
        self.source_text(from, to)
    }

    // A word can end in a real closing quote (`{"a":foo","b":1}`).
    // Preserve its exact extent for repair and selection, just as for quoted text.
    pub(super) fn write_word(&mut self, to: usize, layout_end: usize) {
        let stray = self.stray_close(layout_end);
        if stray == 0 {
            let value = self.source_text(self.stand.at, to);
            self.vals.push(value);
            (self.stand.cut_word, self.stand.at) = (to == self.json.len(), to);
            return;
        }
        let body = Body {
            to,
            end: layout_end + stray,
            cut: to == self.json.len(),
        };
        let read = self.store(self.stand.at, &body, Spelling::Raw);
        self.vals.push(read.value);
        self.stand.cut_word = read.cut;
        self.stand.at = read.end;
    }

    /// A string's value: the source range itself where it spells its own text.
    fn store(&mut self, from: usize, body: &Body, spelling: Spelling) -> Quoted {
        let to = body.to.max(from);
        self.hold(body.end.max(to));
        let source = &self.json[from..to];
        if spelling == Spelling::Raw || !source.contains(&b'\\') {
            self.text[to..body.end.max(to)].fill(TAKEN);
            return Quoted {
                value: self.source_text(from, to),
                end: body.end,
                cut: body.cut,
            };
        }
        let mut text = Vec::with_capacity(source.len());
        if let Spelling::Pasted(levels) = spelling {
            text.extend_from_slice(source);
            for _ in 0..levels {
                let mut out = Vec::with_capacity(text.len());
                let mut high = None;
                crate::scalars::foreign_text(
                    crate::units::decoded::utf8_scalars(&text),
                    ForeignBody::Pasted,
                    |unit| push_unit(&mut out, &mut high, unit),
                );
                text = out;
            }
        } else {
            self.escapes.extend(
                unescape(
                    source,
                    &mut text,
                    self.options.keep_script_escapes,
                    body.cut,
                ),
                from,
            );
        }
        self.store_text(from, &text, body)
    }

    /// A string whose text differs from its source, written over it from `from`: no escape, join or
    /// doubled quote spells its text in fewer bytes than the text has.
    fn store_text(&mut self, from: usize, text: &[u8], body: &Body) -> Quoted {
        let to = from + text.len();
        self.hold(body.end.max(to));
        self.text[from..to].copy_from_slice(text);
        self.text[to..body.end.max(to)].fill(TAKEN);
        let cleaned = self.clean_text(from, to);
        let to = cleaned.unwrap_or(to);
        if cleaned.is_some() {
            self.note_cleaned(from, to);
        }
        // A lone surrogate is the only thing here that is no UTF-8: the input is text.
        let lone = if partial_json_repair_kernels::utf8_text(&self.text[from..to]).is_some() {
            0
        } else {
            u64::from(LONE)
        };
        Quoted {
            value: Val {
                tag: ((to - from) as u64) << 8 | Kind::Str as u64 | lone,
                payload: from as u64,
            },
            end: body.end,
            cut: body.cut,
        }
    }
}

#[test]
fn views_only_read_the_new_part_of_a_compound_string() {
    let mut visits = Vec::new();
    for (open, expected, close) in [
        ("[\"\"\"", "", "\"\"\"]"),
        ("[\"a\" + \"", "a", "\"]"),
        ("[\"a \"\"", "a \"", "\"]"),
    ] {
        let mut stream = crate::AzaJsonStreamParser::default().viewed();
        let mut text = alloc::string::String::from(expected);
        QUOTED_INPUT.set(0);
        assert_eq!(stream.feed(open).count(), 0);
        let chunk = "answer Σ".repeat(8);
        for i in 0..256 {
            let (source, visible) = match i % 4 {
                1 => ("it’s Tom's", "it’s Tom's"),
                3 => ("\\n", "\n"),
                _ => (chunk.as_str(), chunk.as_str()),
            };
            assert_eq!(stream.feed(source.as_bytes()).count(), 0);
            text.push_str(visible);
            let view = stream.view().unwrap().unwrap();
            let leaf = view.value.last_leaf().and_then(|v| v.text()).unwrap();
            assert_eq!(leaf, text, "{open}");
        }
        visits.push((open, QUOTED_INPUT.get(), text.len()));
        // A caller can display the preview, but cannot emit it as a settled fragment.
        use crate::AzaJsonOpenNode::{Array, Text};
        let view = stream.open_view().unwrap();
        let Array(list) = view.root() else {
            panic!("{open}")
        };
        let Some(Text {
            prefix, pending, ..
        }) = list.get(0)
        else {
            panic!("{open}")
        };
        assert!(prefix.is_empty());
        assert!(pending.code_units().eq(text.encode_utf16()));
        let mut values = Vec::new();
        for byte in close.as_bytes() {
            values.extend(stream.feed(core::slice::from_ref(byte)));
            let _ = stream.view().unwrap();
        }
        values.extend(stream.end());
        assert_eq!(values.len(), 1);
        let answer = values.pop().unwrap().unwrap();
        let leaf = answer
            .value
            .root()
            .last_leaf()
            .and_then(|v| v.text())
            .unwrap();
        assert_eq!(leaf, text, "{open}");
    }
    assert!(
        visits.iter().all(|&(_, read, len)| read <= 2 * len),
        "{visits:?}"
    );
}

fn identifier(source: &[u8]) -> Option<alloc::string::String> {
    let mut name = alloc::string::String::with_capacity(source.len());
    append_identifier(partial_json_repair_kernels::utf8_text(source)?, &mut name)?;
    Some(name)
}

// Both callers abandon the provisional output on failure. Decode into
// the caller's string so a repaired document needs no per-key buffer.
pub(super) fn append_identifier(mut rest: &str, name: &mut alloc::string::String) -> Option<()> {
    let start = name.len();
    while let Some(first) = rest.chars().next() {
        let (ch, width) = if rest.starts_with("\\u") {
            crate::escapes::escape(rest.as_bytes(), 0).ok()?
        } else {
            (first, first.len_utf8())
        };
        // Every range starts at boundary >> 2, starting with U+0000.
        // The low bits distinguish a start (2) from continuation only (1).
        let ranges = super::identifier_ranges::RANGES;
        let past = ranges.partition_point(|entry| entry >> 2 <= u32::from(ch));
        if ranges[past - 1] & 3 < 1 + u32::from(name.len() == start) {
            return None;
        }
        name.push(ch);
        rest = &rest[width..];
    }
    Some(())
}

/// What stands at a quote right after a bracket within a text.
enum Snippet {
    No,
    /// JSON whose last closer never comes.
    Open,
    /// Whole JSON that ends before this offset.
    Ends(usize),
}

/// The longest comment looked for within a string that lost its closing quote.
const MAX_COMMENT: usize = 1 << 10;

/// `body` without the comment that fills its last line, or else as it is.
fn without_comment(body: &[u8]) -> &[u8] {
    let trimmed = body.trim_ascii_end();
    // Every inner quote asks, so only one on a new line or right after a comment looks back.
    if !trimmed.ends_with(b"*/") && !body[trimmed.len()..].contains(&b'\n') {
        return body;
    }
    let trimmed = &trimmed[trimmed.len().saturating_sub(MAX_COMMENT)..];
    let Some(line) = trimmed.iter().rposition(|&b| b == b'\n') else {
        return body;
    };
    let last = trimmed[line + 1..].trim_ascii_start();
    let comment = last.starts_with(b"//") || last.starts_with(b"/*") && last.ends_with(b"*/");
    if comment {
        &body[..body.trim_ascii_end().len() - (trimmed.len() - line)]
    } else {
        body
    }
}

/// Appends a code unit or scalar, joining a surrogate pair spelled as two units.
fn push_unit(out: &mut Vec<u8>, high: &mut Option<u32>, unit: u32) {
    let unit = match (*high, unit) {
        (Some(first), 0xDC00..=0xDFFF) => {
            out.truncate(out.len() - 3);
            0x10000 + ((first - 0xD800) << 10) + (unit - 0xDC00)
        }
        _ => unit,
    };
    *high = (0xD800..0xDC00).contains(&unit).then_some(unit);
    let (bytes, len) = crate::units::wtf8_encode(unit);
    out.extend_from_slice(&bytes[..len]);
}

/// Appends the text a string body spells. A backslash that starts no escape stays text; an escape
/// the end of input cuts (`cut`) holds nothing yet. `literal`: JavaScript's own escapes stay as spelled.
pub(super) fn unescape(body: &[u8], out: &mut Vec<u8>, literal: bool, cut: bool) -> Escapes {
    let mut met = Escapes::default();
    let mut high = None;
    let mut at = 0;
    while at < body.len() {
        let run = at + partial_json_repair_kernels::find(&body[at..], b"\\");
        if run > at {
            out.extend_from_slice(&body[at..run]);
            high = None;
        }
        at = run;
        let Some(&letter) = body.get(at + 1) else {
            return met;
        };
        if let crate::chars::ScriptEscape::Read { units: used, unit } =
            crate::chars::script_escape(body[at + 1..].iter().map(|&b| u32::from(b)), true)
        {
            if literal {
                met.invalid = true;
                out.extend_from_slice(&body[at..=at + used]);
                high = None;
                at += 1 + used;
                continue;
            }
            if met.script == 0 {
                met.script = at + 1;
            }
            if let Some(unit) = unit {
                push_unit(out, &mut high, unit);
            }
            at += 1 + used;
            continue;
        }
        if letter == b'u' {
            let digits = &body[at + 2..];
            let held = digits
                .iter()
                .take(4)
                .take_while(|b| b.is_ascii_hexdigit())
                .count();
            if held == 4 {
                let unit = digits[..4].iter().fold(0, |unit, &b| {
                    unit * 16 + crate::chars::digit_value(u32::from(b))
                });
                push_unit(out, &mut high, unit);
                at += 6;
                continue;
            }
            if cut && held == digits.len() {
                return met;
            }
        }
        high = None;
        let unit = match letter {
            b'\'' => {
                met.apostrophe = true;
                Some(0x27)
            }
            _ => crate::escapes::simple_escape(letter).map(|byte| u32::from(byte.get())),
        };
        match unit {
            Some(unit) => {
                push_unit(out, &mut high, unit);
                at += 2;
            }
            None => {
                met.invalid = true;
                out.push(b'\\');
                at += 1;
            }
        }
    }
    met
}
