//! Recognize a closed JSON container and, for repair alone, splice local changes.
//!
//! Strict callers stop at the first non-JSON token. Both modes read the source
//! in place with one bit per open container. Only an edit starts the output.
//!
//! Asking the grammar of 64 bytes at once was counted and lost: the masks it needs cost three
//! instructions a byte before the first bracket is looked at.

use alloc::vec::Vec;
use partial_json_repair_kernels::{push_quoted, push_requoted};
use sonic_simd::{BitMask as _, Mask as _, Simd as _, u8x16};

use crate::yy::{behind, foreseen, load8, past_zeros};

// The untouched suffix stays in the source until another edit or the final closer.
#[derive(Default)]
struct Edits<'a> {
    source: &'a str,
    copied: usize,
    output: alloc::string::String,
}

/// The ASCII bytes a bare key holds.
static NAMES: [bool; 256] = {
    let mut names = [false; 256];
    let mut byte = 0u8;
    while byte < 128 {
        names[byte as usize] = byte.is_ascii_alphanumeric() || matches!(byte, b'_' | b'$');
        byte += 1;
    }
    names
};

impl Edits<'_> {
    // Inside double quotes the apostrophe stays literal. A line continuation
    // contributes no character. Leave other escapes to the decoder.
    fn requote(&mut self, json: &[u8], at: usize) -> Option<usize> {
        // Most hold nothing else to change, and then both quotes are put in with the text.
        let mut apart = false;
        let mut p = at + 1;
        loop {
            match *json.get(p)? {
                b'\'' if apart => {
                    self.omit(p, p + 1);
                    self.output.push('"');
                    return Some(p + 1);
                }
                b'\'' => {
                    if self.copied == 0 {
                        self.begin();
                    }
                    let text = &self.source[self.copied..=p];
                    push_requoted(&mut self.output, text, at - self.copied);
                    self.copied = p + 1;
                    return Some(p + 1);
                }
                b'\\' | 0..=31 if !apart => {
                    self.omit(at, at + 1);
                    self.output.push('"');
                    apart = true;
                }
                b'\\' => {
                    let end = match *json.get(p + 1)? {
                        b'\'' => {
                            self.omit(p, p + 1);
                            p += 2;
                            continue;
                        }
                        b'\n' => p + 2,
                        b'\r' => p + 2 + usize::from(json.get(p + 2) == Some(&b'\n')),
                        _ => return None,
                    };
                    self.omit(p, end);
                    p = end;
                }
                byte @ 0..=31 => {
                    let escaped = super::spelled::short_escape(byte)?;
                    self.omit(p, p + 1);
                    self.output.push_str(escaped);
                    p += 1;
                }
                b'"' => return None,
                _ => p += 1,
            }
        }
    }

    fn quote_key(&mut self, json: &[u8], at: usize) -> Option<usize> {
        if json[at] == b'\'' {
            let end = self.requote(json, at)?;
            return (json[end] == b':').then_some(end);
        }
        let named = json[at..].iter().take_while(|&&b| NAMES[usize::from(b)]);
        let mut end = at + named.count();
        let extended = matches!(json[end], b'\\' | 128..);
        if extended {
            while json[end].is_ascii_alphanumeric()
                || matches!(json[end], b'_' | b'$' | b'\\' | 128..)
            {
                end += 1;
            }
        }
        if json[end] != b':' || at == end || json[at].is_ascii_digit() {
            return None;
        }
        let key = &self.source[at..end];
        if extended {
            self.omit(at, end);
            self.output.push('"');
            super::text::append_identifier(key, &mut self.output)?;
            self.output.push('"');
        } else {
            if self.copied == 0 {
                self.begin();
            }
            push_quoted(&mut self.output, &self.source[self.copied..at], key);
            self.copied = end;
        }
        Some(end)
    }

    // The grammar checks the separator afterwards. Unknown words and malformed
    // numbers must reach recovery, which may preserve them as text instead.
    fn scalar(&mut self, json: &[u8], at: usize) -> Option<usize> {
        let word = at + usize::from(matches!(json[at], b'+' | b'-'));
        if matches!(json[word], b'I' | b'N') {
            let mut end = word + 1;
            while json[end].is_ascii_alphabetic() {
                end += 1;
            }
            let read = crate::scalars::literal_of(&json[at..end])?;
            if !matches!(read.value, crate::scalars::Literal::NonJson(_)) {
                return None;
            }
            self.omit(at, end);
            self.output.push_str("null");
            return Some(end);
        }
        if !matches!(json[word], b'0'..=b'9' | b'.') {
            return None;
        }
        let end = crate::number::token_end(json.len(), at, |i| u32::from(json[i]));
        let raw = &self.source[at..end];
        let (digits, mut kinds) = crate::number::normalized(raw)?;
        // This route admits only DEFAULT switches. Normalization alone would
        // turn a zero-prefixed identifier into a different value.
        let as_text =
            crate::number::leading_zero_as_text(&mut kinds, crate::AzaJsonRecoverSwitches::DEFAULT);
        self.omit(at, end);
        if as_text {
            self.output.push('"');
            self.output.push_str(raw);
            self.output.push('"');
        } else {
            self.output.push_str(&digits);
        }
        Some(end)
    }

    // Every splice meets ASCII punctuation or a complete token. Keeping
    // those boundaries in str avoids revalidating the whole result.
    #[inline]
    fn omit(&mut self, start: usize, end: usize) {
        if self.copied == 0 {
            self.begin();
        }
        self.output.push_str(&self.source[self.copied..start]);
        self.copied = end;
    }

    // Reserve only at the first edit. An ambiguous opening can hand
    // a large input to recovery without allocating here. The quotes are
    // written with a register of space behind them, which a short text lacks.
    #[inline(never)]
    fn begin(&mut self) {
        self.output
            .reserve(self.source.len() + self.source.len() / 2 + 20);
    }
}

pub(crate) fn repair_container(source: &str, max_depth: usize) -> Option<alloc::string::String> {
    let mut edits = Edits {
        source,
        ..Default::default()
    };
    let text = Closed::new(source.as_bytes())?;
    if !text.is_one_container::<false>(max_depth, 0, |_| (), Some(&mut edits)) {
        return None;
    }
    if edits.copied == 0 {
        return None;
    }
    edits.output.push_str(&source[edits.copied..]);
    Some(edits.output)
}

/// Containers nest at most `max_depth` deep, else the answer is no.
pub(crate) fn is_json(json: &[u8], max_depth: usize) -> bool {
    Closed::new(json).is_some_and(|text| text.is_one_container::<false>(max_depth, 0, |_| (), None))
}

/// Whether `json` is a container whose text is JSON up to the key that opens at `key`: what stands
/// behind it is not looked at.
#[cfg(feature = "select")]
pub(crate) fn is_json_to(json: &[u8], key: usize, max_depth: usize) -> bool {
    let closer = json.iter().rposition(|byte| matches!(byte, b'}' | b']'));
    // One of the other kind ends the text as well: the key is met before it.
    closer.filter(|&closer| closer > key).is_some_and(|closer| {
        let json = &json[..=closer];
        let text = Closed {
            json,
            last_block: json.len().saturating_sub(16),
        };
        matches!(json[0], b'{' | b'[')
            && text.is_one_container::<true>(max_depth, key, |_| (), None)
    })
}

/// A member of an object: where its key opens and closes, where its value starts, and what ended the
/// one before it: the comma, or the opener for the first.
#[cfg_attr(
    not(feature = "merge"),
    allow(
        dead_code,
        reason = "only merging asks where the parts of a member stand"
    )
)]
pub(crate) struct Member {
    pub(crate) after: usize,
    pub(crate) quote: usize,
    pub(crate) close: usize,
    pub(crate) value: usize,
}

/// Whether `json` is one JSON object, as [`is_json`] takes it. `member` is told of each member as it
/// is met.
#[cfg(feature = "merge")]
pub(crate) fn is_object(json: &[u8], max_depth: usize, member: impl FnMut(Member)) -> bool {
    json.first() == Some(&b'{')
        && Closed::new(json)
            .is_some_and(|text| text.is_one_container::<false>(max_depth, 0, member, None))
}

/// Whether `json` is one JSON value and nothing else, not even layout.
pub(crate) fn is_json_value(json: &[u8], max_depth: usize) -> bool {
    let end = match json.first() {
        Some(b'{' | b'[') => return is_json(json, max_depth),
        Some(b'"') => string_end(json, 1).map(|quote| quote + 1),
        Some(b't' | b'f' | b'n') => return matches!(json, b"true" | b"false" | b"null"),
        _ => number_end(json, 0),
    };
    end == Some(json.len())
}

/// Text that starts with an opener and ends in the closer of the same kind.
///
/// No string, number, word or white space can hold a closer as its last byte. So each of them ends
/// before the text does, and the byte behind one is there without asking: every `at` below is inside
/// the text, and only a closer has to look whether it was the last byte.
#[derive(Clone, Copy)]
struct Closed<'t> {
    json: &'t [u8],
    /// The last place sixteen bytes can be read from; 0 when none is behind the opener.
    last_block: usize,
}

impl<'t> Closed<'t> {
    /// A cut document shows in its last byte: reading it to the end would only find that out.
    fn new(json: &'t [u8]) -> Option<Self> {
        matches!(
            (json, json.last()),
            ([b'{', _, ..], Some(b'}')) | ([b'[', _, ..], Some(b']'))
        )
        .then_some(Self {
            json,
            last_block: json.len().saturating_sub(16),
        })
    }

    // Leave an unfinished comment at its slash so the grammar hands it to recovery.
    #[inline(always)]
    fn layout(self, start: usize, edits: &mut Option<&mut Edits>) -> usize {
        let mut at = self.past_space(start, edits);
        while self.byte(at) == b'/' {
            let Some(sink) = edits.as_deref_mut() else {
                break;
            };
            let kind = self.byte(at + 1);
            if !matches!(kind, b'/' | b'*') {
                break;
            }
            let crate::chars::CommentEnd::Closed(end) =
                crate::chars::comment_end(self.json, kind, at + 2)
            else {
                break;
            };
            // A closed comment ends with a slash or before a newline, never on the final bracket.
            sink.omit(at, end);
            at = self.past_space(end, edits);
        }
        at
    }

    /// Objects and lists have a straight loop each, and which one runs says what is open: only a
    /// bracket asks for more. `member` is told of each member of the outermost container.
    /// `TO_KEY`: it is enough to come to the key at `to`.
    #[inline(always)]
    fn is_one_container<const TO_KEY: bool>(
        self,
        max_depth: usize,
        to: usize,
        mut member: impl FnMut(Member),
        mut edits: Option<&mut Edits>,
    ) -> bool {
        // Whether each container around the open one is an object: the inner 64 in `objects`, the
        // rest in `outer`.
        let (mut objects, mut outer) = (0_u64, Vec::new());
        let mut depth = 1;
        let mut object = self.byte(0) == b'{';
        if max_depth == 0 {
            return false;
        }
        // The opener or comma last read, and where the token behind it starts.
        let mut after = 0;
        let mut at = self.layout(1, &mut edits);
        let mut closes = self.byte(at) == if object { b'}' } else { b']' };
        'container: loop {
            macro_rules! comma {
                ($closer:expr) => {{
                    after = at;
                    at = self.layout(at + 1, &mut edits);
                    if let Some(sink) = edits.as_deref_mut()
                        && self.byte(at) == $closer
                    {
                        // A comment overlapping the deleted separator needs the full edit rules.
                        if sink.copied > after {
                            return false;
                        }
                        sink.omit(after, at);
                        closes = true;
                        continue 'container;
                    }
                }};
            }
            // The open container closes at `at`, and maybe those around it.
            while closes {
                at += 1;
                depth -= 1;
                if depth == 0 || at == self.json.len() {
                    return depth == 0 && at == self.json.len();
                }
                object = objects & 1 == 1;
                objects = if depth % 64 == 0 {
                    outer.pop().unwrap_or_default()
                } else {
                    objects >> 1
                };
                at = self.layout(at, &mut edits);
                closes = self.byte(at) == if object { b'}' } else { b']' };
                if !closes {
                    if self.byte(at) != b',' {
                        return false;
                    }
                    comma!(if object { b'}' } else { b']' });
                }
            }
            // The items or members from `at` on, up to an opener or the closer.
            macro_rules! items {
                ($closer:literal, $key:block) => {
                    loop {
                        $key
                        let first = self.byte(at);
                        let end = if first == b'"' {
                            self.string::<false>(at + 1)
                        } else if first == b'\'' && let Some(sink) = edits.as_deref_mut() {
                            sink.requote(self.json, at)
                        } else if first <= b'9' {
                            if $closer == b']' {
                                self.number::<true>(at)
                            } else {
                                self.number::<false>(at)
                            }
                        } else if first == b'{' || first == b'[' {
                            // Arrays right inside arrays differ by their depth alone.
                            while !object
                                && first == b'['
                                && self.byte(at + 1) == b'['
                                && depth % 64 != 0
                                && depth < max_depth
                            {
                                objects <<= 1;
                                depth += 1;
                                at += 1;
                            }
                            if depth == max_depth {
                                return false;
                            }
                            if depth % 64 == 0 {
                                outer.push(objects);
                            }
                            depth += 1;
                            objects = objects << 1 | u64::from(object);
                            object = first == b'{';
                            after = at;
                            at = self.layout(at + 1, &mut edits);
                            closes = self.byte(at) == first + 2;
                            continue 'container;
                        } else {
                            self.word(at, first)
                        };
                        let end = end.or_else(|| edits.as_deref_mut()?.scalar(self.json, at));
                        let Some(end) = end else {
                            return false;
                        };
                        at = self.layout(end, &mut edits);
                        if self.byte(at) != b',' {
                            if self.byte(at) != $closer {
                                return false;
                            }
                            closes = true;
                            continue 'container;
                        }
                        comma!($closer);
                    }
                };
            }
            if object {
                items!(b'}', {
                    if TO_KEY && at == to {
                        return true;
                    }
                    let Some(end) = (if self.byte(at) == b'"' {
                        self.string::<true>(at + 1)
                    } else {
                        edits
                            .as_deref_mut()
                            .and_then(|sink| sink.quote_key(self.json, at))
                    }) else {
                        return false;
                    };
                    let colon = self.layout(end, &mut edits);
                    if self.byte(colon) != b':' {
                        return false;
                    }
                    let value = self.layout(colon + 1, &mut edits);
                    if depth == 1 {
                        member(Member {
                            after,
                            quote: at,
                            close: end - 1,
                            value,
                        });
                    }
                    at = value;
                });
            }
            items!(b']', {});
        }
    }

    #[inline(always)]
    fn byte(self, at: usize) -> u8 {
        debug_assert!(at < self.json.len(), "a token ends before the text");
        // SAFETY: see the type: a token starts inside the text, and none reaches its last byte but a
        // closer, behind which the walk asks for the end.
        unsafe { *self.json.get_unchecked(at) }
    }

    /// The byte at `at`, for a scan of the reader to start from. It is read there and never written.
    #[inline(always)]
    const fn to(self, at: usize) -> *mut u8 {
        self.json.as_ptr().wrapping_add(at).cast_mut()
    }

    /// Where `p` stands, which came from [`Self::to`].
    #[inline(always)]
    fn place(self, p: *mut u8) -> usize {
        p.addr() - self.json.as_ptr().addr()
    }

    /// The sixteen bytes at `at`, which is `last_block` at most.
    #[inline(always)]
    fn block(self, at: usize) -> u8x16 {
        debug_assert!(at + 16 <= self.json.len(), "read inside the text");
        // SAFETY: every caller compares `at` with `last_block`, behind which sixteen bytes lie. It
        // is 0 in a shorter text, and no token starts at 0.
        unsafe { u8x16::loadu(self.json.as_ptr().add(at)) }
    }

    #[inline(always)]
    fn past_space(self, mut at: usize, edits: &mut Option<&mut Edits>) -> usize {
        if self.byte(at) > b' ' {
            return at;
        }
        // One space, as most writers put behind a colon or comma.
        if self.byte(at) == b' ' {
            at = self.place(foreseen(self.to(at + 1)));
        }
        if self.byte(at) > b' ' {
            return at;
        }
        at = self.past_long_space(at);
        if let Some(sink) = edits {
            while self.byte(at) == 0x0c {
                sink.omit(at, at + 1);
                sink.output.push(' ');
                at = self.past_long_space(at + 1);
            }
        }
        at
    }

    #[inline(never)]
    fn past_long_space(self, mut at: usize) -> usize {
        while matches!(self.byte(at), b' ' | b'\n' | b'\r' | b'\t') {
            at += 1;
            // Two spaces start an indentation.
            while at <= self.last_block && self.byte(at) == b' ' {
                // SAFETY: sixteen bytes lie behind `at`.
                let word = unsafe { load8(self.to(at)) } ^ 0x2020_2020_2020_2020;
                if word != 0 {
                    // SAFETY: as above.
                    at = self.place(unsafe { past_zeros(self.to(at), word) });
                    break;
                }
                at += 8;
            }
        }
        at
    }

    /// Past the closing quote of the string whose body starts at `at`.
    ///
    /// Keys repeat from record to record, so a processor foresees where a short one (`KEY`) ends and reads on from
    /// there. The lengths of values follow no order, nor do the places of escapes, and there a wrong guess costs more
    /// than waiting for the count.
    #[inline(always)]
    fn string<const KEY: bool>(self, mut at: usize) -> Option<usize> {
        let mut foresee = KEY;
        while at <= self.last_block {
            let block = self.block(at);
            let stops = block.eq(&u8x16::splat(b'"'))
                | block.eq(&u8x16::splat(b'\\'))
                | block.le(&u8x16::splat(0x1f));
            let stops = stops.bitmask();
            if stops.all_zero() {
                foresee = false;
                at += 16;
                continue;
            }
            let plain = stops.first_offset();
            if self.byte(at + plain) == b'"' {
                if foresee {
                    // SAFETY: the quote is one of the sixteen bytes at `at`.
                    return Some(self.place(unsafe { behind(self.to(at), plain) }) + 1);
                }
                return Some(at + plain + 1);
            }
            foresee = false;
            at += plain;
            // Else a control byte, which JSON escapes.
            if self.byte(at) != b'\\' {
                return None;
            }
            at = escape_end(self.json, at)?;
        }
        string_end(self.json, at).map(|quote| quote + 1)
    }

    /// Past the word that starts with `first` at `at`.
    #[inline(always)]
    fn word(self, at: usize, first: u8) -> Option<usize> {
        let (from, word) = match first {
            b't' => (at, *b"true"),
            b'f' => (at + 1, *b"alse"),
            b'n' => (at, *b"null"),
            _ => return None,
        };
        if self.json.get(from..)?.first_chunk() == Some(&word) {
            return Some(from + 4);
        }
        None
    }

    /// Past the run of digits at `at`.
    ///
    /// The place is foreseen as in [`Self::string`], but for a run of `COUNTED_FROM` to seven digits, which is counted.
    /// The integers of a list (0) are of any length. Those of records (3) repeat where they are short, and longer ones
    /// are ids, whose guessed ends cost a Zen 2 more than the count. Digits behind a point or an exponent (8) are
    /// mostly of one length.
    #[inline(always)]
    fn digits<const COUNTED_FROM: u32>(self, mut at: usize) -> usize {
        const EACH: u64 = 0x0101_0101_0101_0101;
        let from = at;
        while at <= self.last_block {
            // SAFETY: sixteen bytes lie behind `at`.
            let word = unsafe { load8(self.to(at)) } ^ (u64::from(b'0') * EACH);
            // A digit is less than ten now, and anything else comes to have its highest bit or had it.
            let ends = (word.wrapping_add(0x76 * EACH) | word) & (0x80 * EACH);
            if ends != 0 {
                if at == from && ends.trailing_zeros() / 8 >= COUNTED_FROM {
                    return at + (ends.trailing_zeros() / 8) as usize;
                }
                // SAFETY: as above.
                return self.place(unsafe { past_zeros(self.to(at), ends) });
            }
            at += 8;
        }
        while self.byte(at).is_ascii_digit() {
            at += 1;
        }
        at
    }

    /// [`number_end`] in text that goes on behind the number, an `ITEM` of a list or the value of a member.
    #[inline(always)]
    fn number<const ITEM: bool>(self, at: usize) -> Option<usize> {
        let int = at + usize::from(self.byte(at) == b'-');
        let mut end = if ITEM {
            self.digits::<0>(int)
        } else {
            self.digits::<3>(int)
        };
        if end == int || self.byte(int) == b'0' && end > int + 1 {
            return None;
        }
        // What ends most numbers is less than `.`.
        if self.byte(end) < b'.' {
            return Some(end);
        }
        // A radix prefix belongs to the number. Decline the entire token
        // here so the repair reader can consume it from its sign.
        if self.byte(int) == b'0' && matches!(self.byte(end) | 0x20, b'x' | b'o' | b'b') {
            return None;
        }
        if self.byte(end) == b'.' {
            let from = end + 1;
            end = self.digits::<8>(from);
            if end == from {
                return None;
            }
        }
        if self.byte(end) | 0x20 == b'e' {
            let from = end + 1 + usize::from(matches!(self.byte(end + 1), b'+' | b'-'));
            end = self.digits::<8>(from);
            if end == from {
                return None;
            }
        }
        Some(end)
    }
}

/// Where the escape at `at` ends, if JSON knows it.
#[inline(always)]
fn escape_end(json: &[u8], at: usize) -> Option<usize> {
    match json.get(at + 1)? {
        b'"' | b'\\' | b'/' | b'b' | b'f' | b'n' | b'r' | b't' => Some(at + 2),
        b'u' if json.get(at + 2..at + 6)?.iter().all(u8::is_ascii_hexdigit) => Some(at + 6),
        _ => None,
    }
}

/// Where the number at `at` ends by JSON's own grammar; `None` when it spells none.
#[inline(always)]
pub(super) fn number_end(json: &[u8], at: usize) -> Option<usize> {
    let digits = |mut at: usize| {
        while json.get(at).is_some_and(u8::is_ascii_digit) {
            at += 1;
        }
        at
    };
    let int = at + usize::from(json.get(at) == Some(&b'-'));
    let mut end = digits(int);
    if end == int || json[int] == b'0' && end > int + 1 {
        return None;
    }
    if json.get(end) == Some(&b'.') {
        let from = end + 1;
        end = digits(from);
        if end == from {
            return None;
        }
    }
    if matches!(json.get(end), Some(b'e' | b'E')) {
        let from = end + 1 + usize::from(matches!(json.get(end + 1), Some(b'+' | b'-')));
        end = digits(from);
        if end == from {
            return None;
        }
    }
    Some(end)
}

/// Where the closing quote of the JSON string whose body starts at `at` stands, if it is one.
#[inline(always)]
pub(crate) fn string_end(json: &[u8], at: usize) -> Option<usize> {
    // Most strings hold no escape, and those the first stop ends.
    let mut end = at + partial_json_repair_kernels::string_stop(json.get(at..)?);
    if json.get(end) != Some(&b'"') {
        end = partial_json_repair_kernels::text_end(json, end);
    }
    (json.get(end) == Some(&b'"')).then_some(end)
}

/// [`string_end`] of a string that may hold control bytes as they are.
#[cold]
pub(super) fn string_end_past_controls(json: &[u8], at: usize) -> Option<usize> {
    let end = partial_json_repair_kernels::text_end_past_controls(json, at);
    (json.get(end) == Some(&b'"')).then_some(end)
}

/// The first byte at or after `at` that a JSON string cannot hold as it is.
#[inline(always)]
pub(crate) fn plain_to(bytes: &[u8], mut at: usize) -> usize {
    loop {
        at += partial_json_repair_kernels::string_stop(bytes.get(at..).unwrap_or_default());
        if bytes.get(at) != Some(&b'\'') {
            return at;
        }
        at += 1;
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use alloc::string::String;

    /// serde_json reads the same grammar and shares nothing with this. It refuses two things more:
    /// numbers out of range, which are not among the pieces, and lone surrogates.
    #[test]
    fn json_is_what_serde_json_reads() {
        const PIECES: &[&str] = &[
            "{",
            "}",
            "[",
            "]",
            ",",
            ":",
            " ",
            "\n",
            "\t ",
            "\"a\"",
            "\"\"",
            "\"\\\"\"",
            "\"\\\\\"",
            "\"\\u00e9\"",
            "\"\\u00g9\"",
            "\"\\x\"",
            "\"c\nd\"",
            "\"é\"",
            "1",
            "-2.5e3",
            "0",
            "01",
            "-",
            "1.",
            ".5",
            "1e",
            "1e+5",
            "12345678901234567",
            "true",
            "false",
            "null",
            "tru",
            "nullx",
            "\"",
            "\\",
            "\u{1}",
            "\"a\":",
            "\"a\": 1, ",
            "{}",
            "[]",
            "{\"a\": [1]}",
            "\"a string of more than sixteen bytes, with { } [ ] , : in it\"",
        ];
        const VALUES: &[&str] = &[
            "1",
            "-0.5",
            "true",
            "false",
            "null",
            "\"x\"",
            "\"a\\nb\"",
            "[]",
            "{}",
            "[1,2]",
            "{\"k\": 1, \"l\": [null]}",
            "[[{}], {\"m\":{}}]",
            "\"a longer string, more than one block of it\"",
            "12345.678e-9",
            "0.12345678901234567",
        ];
        const GAPS: &[&str] = &["", "", " ", "\n    ", "\r\n\t", "                    "];
        let mut dice = 0x9e37_79b9_7f4a_7c15_u64;
        let mut below = |limit: usize| {
            dice ^= dice << 13;
            dice ^= dice >> 7;
            dice ^= dice << 17;
            usize::try_from(dice >> 8).unwrap_or(0) % limit
        };
        let (mut valid, mut other) = (0, 0);
        for turn in 0..300_000 {
            let object = below(2) == 0;
            let mut text = String::from(if object { "{" } else { "[" });
            for i in 0..below(8) {
                if i > 0 {
                    text.push(',');
                }
                text.push_str(GAPS[below(GAPS.len())]);
                if object {
                    text.push_str("\"key\"");
                    text.push_str(GAPS[below(GAPS.len())]);
                    text.push(':');
                    text.push_str(GAPS[below(GAPS.len())]);
                }
                text.push_str(VALUES[below(VALUES.len())]);
                text.push_str(GAPS[below(GAPS.len())]);
            }
            text.push(if object { '}' } else { ']' });
            // One piece more, or one in place of a character.
            if turn % 3 > 0 {
                let mut at = below(text.len());
                while !text.is_char_boundary(at) {
                    at -= 1;
                }
                if turn % 3 == 2 {
                    text.remove(at);
                }
                text.insert_str(at, PIECES[below(PIECES.len())]);
            }
            let read = serde_json::from_str::<serde::de::IgnoredAny>(&text).is_ok();
            let framed = text.starts_with(['{', '[']) && text.ends_with(['}', ']']);
            assert_eq!(is_json(text.as_bytes(), 128), read && framed, "{text:?}");
            *(if read { &mut valid } else { &mut other }) += 1;
        }
        assert!(
            valid > 100_000 && other > 50_000,
            "{valid} JSON, {other} not"
        );
    }

    /// Strings, digits and indentation of each length, with a wrong byte at every place: how far a scan looks at
    /// once must show nowhere.
    #[test]
    fn tokens_of_every_length_are_what_serde_json_reads() {
        use alloc::format;
        for len in 0..36 {
            let (digits, word, gap) = ("7".repeat(len), "w".repeat(len), " ".repeat(len));
            for token in [
                digits.clone(),
                format!("-{digits}"),
                format!("7.{digits}"),
                format!("7.5e-{digits}"),
                format!("\"{word}\""),
                format!("\n{gap}7"),
            ] {
                // Room behind the token, or the end of the text at once.
                for behind in ["", ", \"a plain text, longer than a block\""] {
                    let list = format!("[{token}{behind}]");
                    let member = if behind.is_empty() {
                        ""
                    } else {
                        ",\"b\":1}            "
                    };
                    let object = format!(
                        "{{\"{word}\":{token}{}",
                        if member.is_empty() {
                            "}"
                        } else {
                            member.trim_end()
                        }
                    );
                    for text in [list, object] {
                        for at in 1..text.len() {
                            for byte in ["", "/", ":", "0", "\"", "\\", "\u{1f}", " ", "!", "é"] {
                                let mut text = text.clone();
                                if !byte.is_empty() {
                                    text.replace_range(at..=at, byte);
                                }
                                let read = serde_json::from_str::<serde::de::IgnoredAny>(&text);
                                let framed = text.ends_with(['}', ']']);
                                // A number out of range is JSON all the same.
                                let read = read.map_or_else(
                                    |error| format!("{error}").contains("out of range"),
                                    |_| true,
                                );
                                assert_eq!(
                                    is_json(text.as_bytes(), 128),
                                    read && framed,
                                    "{text:?}"
                                );
                            }
                        }
                    }
                }
            }
        }
    }

    /// More than 64 containers deep, and each level closed by its own bracket.
    #[test]
    fn depth_is_kept_past_one_word() {
        for deep in [1, 63, 64, 65, 127, 128, 129, 300] {
            let object = |i: usize| i.is_multiple_of(3);
            let mut text = String::new();
            (0..deep).for_each(|i| text.push_str(if object(i) { "{\"a\":" } else { "[" }));
            text.push('1');
            (0..deep)
                .rev()
                .for_each(|i| text.push(if object(i) { '}' } else { ']' }));
            assert!(is_json(text.as_bytes(), deep), "{deep} deep");
            assert!(
                !is_json(text.as_bytes(), deep - 1),
                "{deep} deep, one too many"
            );
            let swapped = text.replacen('}', "]", 1);
            assert!(
                !is_json(swapped.as_bytes(), deep),
                "{deep} deep, a wrong closer"
            );
        }
    }
}
