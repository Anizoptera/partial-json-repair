//! The tokens whose source stands where the document says, written in one pass straight into the
//! text.
//!
//! Between two repairs a damaged text is ordinary JSON, and most repairs are the same few again and
//! again: other quotes, no quotes, a trailing comma, a comment, a Python literal. Here the source
//! and the document go forward in step, and nothing is searched for, compared twice or copied
//! through a buffer. The first token that is none of these is left to the walk in [`super`], which
//! decides alone what a damaged token becomes; `the_two_ways_to_write_agree` holds both to one text.

use alloc::vec::Vec;

use super::super::super::{NOESC, QUOTELESS};
use super::super::{Doc, Kind};
use super::{Speller, TAKEN};
use crate::{
    chars::CommentEnd::{Closed, Open},
    yy::kept::{Becomes, Change},
};

// The whole low byte of a tag: a flag beside the kind leaves a value to the walk, but for what the read
// says of a string's own text.
const STR: u8 = Kind::Str as u8;
const STR_NOESC: u8 = STR | NOESC;
const STR_QUOTELESS: u8 = STR | QUOTELESS;
const NUMBER: u8 = Kind::Number as u8;
const ARRAY: u8 = Kind::Array as u8;
const OBJECT: u8 = Kind::Object as u8;
const TRUE: u8 = Kind::True as u8;
const FALSE: u8 = Kind::False as u8;
const NULL: u8 = Kind::Null as u8;

/// Bytes a block copy may write past the text it copies, with the quotes of one string.
pub(super) const ROOM: usize = 64;
/// A token this near the end of the source is left to the walk, so that no read needs a test.
const NEAR_END: usize = 8;

/// White space and the start of a comment: every other token starts above `/`, but for a quote, a
/// comma and a sign.
#[inline(always)]
fn is_layout(byte: u8) -> bool {
    byte <= b' ' || byte == b'/'
}

/// Copies `len` bytes in blocks, the last one whole.
///
/// # Safety
/// `from` has `len + 16` bytes to read and `to` as many to write.
#[inline(always)]
unsafe fn copy_blocks(from: *const u8, len: usize, to: *mut u8) {
    let mut done = 0;
    while done < len {
        // SAFETY: a block starts before `len`, so it ends within the caller's sixteen bytes more.
        unsafe {
            let block = from.add(done).cast::<[u8; 16]>().read_unaligned();
            to.add(done).cast::<[u8; 16]>().write_unaligned(block);
        }
        done += 16;
    }
}

/// Copies white space from `at` to `to`, leaves out comments, and returns where both stand then.
///
/// # Safety
/// `to` has room for `json[at..]`.
#[inline(never)]
unsafe fn layout(json: &[u8], mut at: usize, mut to: *mut u8) -> (usize, *mut u8) {
    while let Some(&byte) = json.get(at) {
        if matches!(byte, b' ' | b'\n' | b'\r' | b'\t') {
            // SAFETY: one byte is written for each read.
            unsafe {
                to.write(byte);
                to = to.add(1);
            }
            at += 1;
            // One space is the usual; two spaces start an indentation.
            if json.get(at) != Some(&b' ') {
                continue;
            }
            let len = partial_json_repair_kernels::skip_ws(&json[at..]);
            // SAFETY: `len` bytes are written for as many read, and a block's end past them. A block
            // is read only where the source has all of it.
            unsafe {
                let from = json.as_ptr().add(at);
                if at + len + 16 <= json.len() {
                    copy_blocks(from, len, to);
                } else {
                    from.copy_to_nonoverlapping(to, len);
                }
                to = to.add(len);
            }
            at += len;
        } else if byte == b'/' && matches!(json.get(at + 1), Some(b'/' | b'*')) {
            let (Closed(end) | Open(end)) = crate::chars::comment_end(json, json[at + 1], at + 2);
            at = end;
        } else {
            break;
        }
    }
    (at, to)
}

/// Copies `len` bytes in blocks; false when a JSON string cannot hold one of them as it is.
///
/// # Safety
/// `from` has `len + 16` bytes to read and `to` as many to write.
#[inline(always)]
unsafe fn copy_plain(from: *const u8, len: usize, to: *mut u8) -> bool {
    use sonic_simd::{BitMask as _, Mask as _, Simd as _, u8x16};
    let mut done = 0;
    // SAFETY: a block starts before `len`, so it ends within the caller's sixteen bytes more.
    unsafe {
        while done < len {
            let block = u8x16::loadu(from.add(done));
            block.storeu(to.add(done));
            let special = (block.eq(&u8x16::splat(b'"'))
                | block.eq(&u8x16::splat(b'\\'))
                | block.le(&u8x16::splat(0x1f)))
            .bitmask();
            if !special.all_zero() && special.first_offset() < len - done {
                return false;
            }
            done += 16;
        }
    }
    true
}

impl<const PLACED: bool> Speller<'_, PLACED> {
    /// Copies the source from `at` to `to` with its `changes`.
    pub(super) fn copy_changed(&mut self, mut at: usize, to: usize, changes: &[Change]) {
        let json = self.json;
        // A block read before here ends inside the source.
        let whole = json.len().saturating_sub(16);
        let blocks = changes.partition_point(|change| change.to <= whole);
        let (changes, late) = changes.split_at(blocks);
        if let Some(last) = changes.last() {
            self.flush();
            let most = last.to - at + changes.len() * 4 + ROOM;
            self.out.reserve(most.max(json.len() - at));
            // SAFETY: the changes lie inside the source, one behind the other. Each writes at most
            // four bytes more than it takes, which `most` counts with the end of the last block. A
            // text to escape asks for its own room and for that of the rest again.
            unsafe {
                let mut put = self.out.as_mut_ptr().add(self.out.len());
                for change in changes {
                    let quote = usize::from(change.becomes == Becomes::Requoted);
                    let len = change.from - quote - at;
                    copy_blocks(json.as_ptr().add(at), len, put);
                    put = put.add(len);
                    at = change.to + quote;
                    let word = match change.becomes {
                        Becomes::Nothing => continue,
                        Becomes::True => b"true",
                        Becomes::False => b"alse",
                        Becomes::Null => b"null",
                        Becomes::Quoted | Becomes::Requoted => {
                            put.write(b'"');
                            let len = change.to - change.from;
                            let from = json.as_ptr().add(change.from);
                            if copy_plain(from, len, put.add(1)) {
                                put = put.add(len + 1);
                                put.write(b'"');
                                put = put.add(1);
                            } else {
                                let start = self.out.as_ptr();
                                self.out.set_len(put.offset_from_unsigned(start) + 1);
                                super::escape(&json[change.from..change.to], &mut self.out);
                                self.out.push(b'"');
                                self.out.reserve(most);
                                put = self.out.as_mut_ptr().add(self.out.len());
                            }
                            continue;
                        }
                    };
                    put.write(b'f');
                    put = put.add(usize::from(change.becomes == Becomes::False));
                    put.cast::<[u8; 4]>().write_unaligned(*word);
                    put = put.add(4);
                }
                let start = self.out.as_ptr();
                self.out.set_len(put.offset_from_unsigned(start));
            }
            self.run = at..at;
        }
        for change in late {
            let quote = usize::from(change.becomes == Becomes::Requoted);
            self.keep(at, change.from - quote);
            at = change.to + quote;
            match change.becomes {
                Becomes::Nothing => {}
                Becomes::True => self.put(b"true"),
                Becomes::False => self.put(b"false"),
                Becomes::Null => self.put(b"null"),
                Becomes::Quoted | Becomes::Requoted => {
                    self.put(b"\"");
                    super::escape(&json[change.from..change.to], &mut self.out);
                    self.out.push(b'"');
                }
            }
        }
        self.keep(at, to);
    }

    /// Writes tokens as long as the source has them in step with the document. `open`, `index` and
    /// `separator` are where the walk stands, and are left where it goes on. It stops where the
    /// value `next.0` comes in the container `next.1`.
    pub(super) fn in_step(
        &mut self,
        open: &mut Vec<usize>,
        index: &mut usize,
        separator: &mut Option<u8>,
        next: (usize, usize),
    ) {
        let json = &self.json[..self.end];
        let near_end = json.len().saturating_sub(NEAR_END);
        if self.at >= near_end {
            return;
        }
        self.flush();
        let Doc { text, vals, .. } = self.doc;
        // The text takes a byte for each the source has left; only quotes the source lacks take
        // more, and they ask for it.
        let need = |at: usize| json.len() - at + ROOM;
        if self.out.capacity() - self.out.len() < need(self.at) {
            self.out.reserve(need(self.at));
        }
        // Where the last whole token ended, in the source, the text and the document.
        let (mut at, mut value, mut due) = (self.at, *index, separator.unwrap_or(0));
        // SAFETY: within the capacity.
        let mut to = unsafe { self.out.as_mut_ptr().add(self.out.len()) };
        // Keep only the active parent in registers while siblings advance together.
        let parent = |&at: &usize| (self.doc.next(at), self.doc.kind(at) == Kind::Object);
        let (mut ends, mut object) = open.last().map_or((0, false), parent);
        while at < near_end {
            if value == next.0 && open.last() == Some(&next.1) {
                break;
            }
            // SAFETY: `at` is `NEAR_END` before the end or layout tested it; `need` holds what a
            // token, its layout and the end of a block write.
            unsafe {
                let byte = |at: usize| *json.get_unchecked(at);
                let (mut here, mut put) = (at, to);
                if is_layout(byte(here)) {
                    (here, put) = layout(json, here, put);
                    if here >= near_end {
                        break;
                    }
                }
                if value == ends {
                    if open.is_empty() {
                        break;
                    }
                    // A trailing comma goes, and the layout after it.
                    while byte(here) == b',' {
                        here += 1;
                        if is_layout(byte(here)) {
                            here = layout(json, here, put).0;
                        }
                        if here >= near_end {
                            break;
                        }
                    }
                    if here >= near_end {
                        break;
                    }
                    let closer = if object { b'}' } else { b']' };
                    if byte(here) != closer {
                        break;
                    }
                    put.write(closer);
                    (at, to, due) = (here + 1, put.add(1), b',');
                    open.pop();
                    (ends, object) = open.last().map_or((value, false), parent);
                    continue;
                }
                if due != 0 {
                    if byte(here) != due {
                        break;
                    }
                    put.write(due);
                    (here, put) = (here + 1, put.add(1));
                    // One space, as most writers put there.
                    if byte(here) == b' ' {
                        put.write(b' ');
                        (here, put) = (here + 1, put.add(1));
                    }
                    if is_layout(byte(here)) {
                        (here, put) = layout(json, here, put);
                        if here >= near_end {
                            break;
                        }
                    }
                }
                let Some(val) = vals.get(value) else {
                    break;
                };
                let (from, len) = (val.payload as usize, (val.tag >> 8) as usize);
                let first = byte(here);
                match val.tag as u8 {
                    STR | STR_NOESC | STR_QUOTELESS => {
                        let after = from + len;
                        if after >= near_end || after + 16 > text.len() {
                            break;
                        }
                        // The source has its quote where the text ends, and the text holds nothing
                        // an escape could stand for: it is spelled as it is.
                        let quoted = from == here + 1;
                        let closing = byte(after);
                        if quoted {
                            // Text joined from several strings takes more of the source.
                            if closing != first
                                || !matches!(first, b'"' | b'\'')
                                || *text.get_unchecked(after + 1) == TAKEN
                            {
                                break;
                            }
                        } else {
                            if from != here
                                || matches!(closing, b'"' | b'\'')
                                || *text.get_unchecked(after) == TAKEN
                            {
                                break;
                            }
                            let written = put.offset_from_unsigned(self.out.as_ptr());
                            if self.out.capacity() - written < need(here) + 2 {
                                // Only whole tokens are kept: this one is written again.
                                let whole = to.offset_from_unsigned(self.out.as_ptr());
                                self.out.set_len(whole);
                                self.out.reserve(need(at) + need(at) / 4 + 2);
                                to = self.out.as_mut_ptr().add(whole);
                                continue;
                            }
                        }
                        put.write(b'"');
                        put = put.add(1);
                        let ended = after + usize::from(quoted);
                        if copy_plain(text.as_ptr().add(from), len, put) {
                            put = put.add(len);
                            put.write(b'"');
                            (at, to) = (ended, put.add(1));
                        } else {
                            // As it stands in the source, so only what JSON must escape differs.
                            if json[from..after] != text[from..after] {
                                break;
                            }
                            self.out
                                .set_len(put.offset_from_unsigned(self.out.as_ptr()));
                            super::escape(&text[from..after], &mut self.out);
                            self.out.push(b'"');
                            self.out.reserve(need(ended));
                            (at, to) = (ended, self.out.as_mut_ptr().add(self.out.len()));
                        }
                    }
                    NUMBER => {
                        if from != here || from + len + 16 > text.len() {
                            break;
                        }
                        copy_blocks(text.as_ptr().add(from), len, put);
                        (at, to) = (here + len, put.add(len));
                    }
                    ARRAY | OBJECT => {
                        let object_opens = val.tag as u8 == OBJECT;
                        if first != if object_opens { b'{' } else { b'[' } {
                            break;
                        }
                        put.write(first);
                        (at, to, due) = (here + 1, put.add(1), 0);
                        (ends, object) = (value + from, object_opens);
                        open.push(value);
                        value += 1;
                        continue;
                    }
                    tag => {
                        let (word, python, len) = match tag {
                            TRUE => (*b"true", *b"True", 4),
                            FALSE => (*b"alse", *b"alse", 5),
                            NULL => (*b"null", *b"None", 4),
                            _ => break,
                        };
                        // `false` and `False` differ in the first byte, as `true` and `True` do.
                        let spelled = json.as_ptr().add(here + len - 4).cast::<[u8; 4]>().read();
                        let known = spelled == word || spelled == python;
                        let ends_word = matches!(byte(here + len), b',' | b'}' | b']' | 9..=32);
                        if !known || !ends_word || len == 5 && first | 0x20 != b'f' {
                            break;
                        }
                        put.write(b'f');
                        put.add(len - 4).cast::<[u8; 4]>().write_unaligned(word);
                        (at, to) = (here + len, put.add(len));
                    }
                }
                value += 1;
                due = if object && due != b':' { b':' } else { b',' };
            }
        }
        // SAFETY: every byte up to `to` was written, within the capacity.
        unsafe {
            let len = to.offset_from_unsigned(self.out.as_ptr());
            self.out.set_len(len);
        }
        self.at = at;
        self.run = at..at;
        *index = value;
        *separator = (due != 0).then_some(due);
    }
}

#[cfg(all(test, feature = "select"))]
mod tests {
    use alloc::string::String;

    /// `spelled` itself compares the two in tests.
    #[test]
    fn the_two_ways_to_write_agree() {
        const PIECES: &[&str] = &[
            "{",
            "}",
            "[",
            "]",
            ",",
            ",",
            ":",
            ":",
            " ",
            "\n    ",
            "\"a\"",
            "\"b\"",
            "'c'",
            "'d\"e'",
            "'f\ng'",
            "\"h\\u0069\\n\"",
            "'j''k'",
            "'l' + \"m\"",
            "n",
            "o: ",
            "\"p\": ",
            "1",
            "-2.5e3",
            ".5",
            "true",
            "False",
            "None",
            "NaN",
            "/* , ] */",
            "// q\n",
            "\"\\ud800\"",
            "\"a string longer than one block of sixteen\"",
            "\"r",
            "...",
        ];
        // The joined text ends where the source has a quote, by chance of its length.
        const ITEMS: &[&str] = &[
            "1,",
            "[\"s\"], ",
            "\"t\\n\",\n  ",
            "\"u\nv\",",
            "\"a\" + \"b,de\", ",
        ];
        let mut dice = 0x9e37_79b9_7f4a_7c15_u64;
        let mut below = |limit: usize| {
            dice ^= dice << 13;
            dice ^= dice >> 7;
            dice ^= dice << 17;
            usize::try_from(dice >> 8).unwrap_or(0) % limit
        };
        let (mut repaired, mut turns) = (0, 0);
        while turns < 60_000 {
            turns += 1;
            // Mostly right, so that long stretches stay in step.
            let mut text = String::from(if turns % 2 == 0 {
                "[{\"id\": 1, 'name': 'x', tags: [\"t\", 2,], on: True},"
            } else {
                "```json\n[{\"id\": 1},"
            });
            for _ in 0..below(12) {
                // Whole items keep the fenced text undamaged but for what they hold.
                let pieces = if turns % 4 == 1 { ITEMS } else { PIECES };
                text.push_str(pieces[below(pieces.len())]);
            }
            text.push_str(" {\"z\": [null, \"end\"]}]");
            repaired += usize::from(crate::repair(text.as_str()).is_ok());
        }
        assert!(repaired > turns / 2, "{repaired} of {turns} repaired");
    }
}
