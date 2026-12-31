//! Clean JSON read one value at a time, each when its target asks for it.
//!
//! A typed read wants every value once, in the order of the input, so nothing is written down in
//! between: a document of values, walked again to fill the type, cost as much as reading.
//!
//! Every step answers `None` where the input is no clean JSON, and the caller then reads it again
//! with recovery.

use alloc::vec::Vec;
use core::mem::MaybeUninit;

use super::{Kind, LONE, PAD, Reader, Stop, fast_number_to, first_plain_noesc, is_ws, past_number};

/// Where the next value is read from.
pub(crate) struct OnDemand<'t, 'i> {
    /// Its `vals` hold one string with escapes, never more.
    reader: Reader<'t, true, true>,
    /// In a copy of the input that ends in zeros, where every scan stops. Offsets are the input's.
    cur: *mut u8,
    input: &'i [u8],
    /// The input is known to be UTF-8.
    utf8: bool,
    /// A raw control byte in a string refuses it, as JSON has it.
    strict: bool,
    /// A target gave up inside a value, so `cur` stands anywhere.
    lost: bool,
}

/// A string's text.
pub(crate) enum Text<'t, 'i> {
    /// As the input spells it.
    Lent(&'i str),
    Unescaped(&'t str),
}

/// What the caller lets pass as clean.
#[derive(Clone, Copy)]
pub(crate) struct Allowed {
    pub(crate) max_depth: usize,
    /// The input came as a `&str`, so its UTF-8 is known.
    pub(crate) utf8: bool,
    /// A raw control byte in a string is text; strict JSON refuses it.
    pub(crate) raw_controls: bool,
    /// `[1,]` ends as `[1]` does.
    pub(crate) trailing_commas: bool,
    /// Malformed UTF-8 in text no target takes refuses nothing, and is not looked for.
    pub(crate) malformed_unread: bool,
}

/// Inputs up to this long are copied to the stack: allocating costs as much as reading a short one.
/// Within one page, so entering the function touches no page of the stack for itself.
const SHORT: usize = 4096 - 2 * PAD;

/// Whether clean JSON may start as `input` does. A reply that starts with prose is recovery's, and is not
/// copied to find out.
#[inline(always)]
pub(crate) fn starts_clean(input: &[u8]) -> bool {
    let lead = input.iter().find(|&&b| !is_ws(b));
    matches!(
        lead,
        Some(b'{' | b'[' | b'"' | b'-' | b'0'..=b'9' | b't' | b'f' | b'n')
    )
}

/// What `take` makes of the one value `input` holds, which [`starts_clean`].
pub(crate) fn read_with<'i, T>(
    input: &'i [u8],
    allowed: Allowed,
    take: impl FnOnce(&mut OnDemand<'_, 'i>) -> Option<T>,
) -> Option<T> {
    // A long one goes where the documents of this thread go: a log is read into the same memory line by line.
    let (mut short, mut long, mut vals);
    let text = if input.len() <= SHORT {
        // Only the padding is zeroed: clearing all of it would cost each read the longest input.
        short = MaybeUninit::<[u8; SHORT + PAD]>::uninit();
        let start = short.as_mut_ptr().cast::<u8>();
        (long, vals) = (Vec::new(), Vec::new());
        // SAFETY: the input and `PAD` bytes fit, and both are written before the slice covers them.
        unsafe {
            start.copy_from_nonoverlapping(input.as_ptr(), input.len());
            start.add(input.len()).write_bytes(0, PAD);
            core::slice::from_raw_parts_mut(start, input.len() + PAD)
        }
    } else {
        (long, vals) = super::reserve_document(input.len(), 0);
        long.extend_from_slice(input);
        long.resize(input.len() + PAD, 0);
        &mut long[..]
    };
    let base = text.as_mut_ptr();
    let mut from = OnDemand {
        reader: Reader {
            base,
            // SAFETY: `text` is longer than `input`.
            end: unsafe { base.add(input.len()) },
            vals: &mut vals,
            depth_left: allowed.max_depth,
            high: false,
            lone: false,
            last_length: super::LastLength::default(),
            blocks_from: super::BlocksFrom::default(),
            trailing: allowed.trailing_commas,
            stop: Stop::NEVER,
            comments: None,
            changes: super::kept::Noting::Nothing,
        },
        cur: base,
        input,
        utf8: allowed.utf8,
        strict: !allowed.raw_controls,
        lost: false,
    };
    let taken = take(&mut from).filter(|_| {
        from.peek();
        // A string that was taken had all of the input checked: this is for what was passed.
        let text = allowed.malformed_unread || from.checked();
        from.cur == from.reader.end && !from.lost && text
    });
    if long.capacity() != 0 {
        drop(super::Doc::of(long, vals));
    }
    taken
}

// SAFETY of every read through `cur` below: it stands inside the copied text or at its end, `PAD`
// zeros follow, and no step passes a zero.
impl<'i> OnDemand<'_, 'i> {
    /// The byte the next token starts with; zero at the end.
    #[inline(always)]
    pub(crate) fn peek(&mut self) -> u8 {
        self.next_byte::<true>()
    }

    /// Writers put no whitespace before a token, or one byte, which a look at each tells. What
    /// passes more is a call when `APART`: a caller's type is filled by a function for each part of it,
    /// and the loop in every one of them cost compact text up to 20% more instructions. A skipped
    /// value is passed in one loop, where the call is what costs.
    #[inline(always)]
    fn next_byte<const APART: bool>(&mut self) -> u8 {
        // SAFETY: see above.
        unsafe {
            if is_ws(*self.cur) {
                self.cur = self.cur.add(1);
                if is_ws(*self.cur) {
                    self.cur = if APART {
                        self.reader.ws_apart(self.cur)
                    } else {
                        core::hint::cold_path();
                        self.reader.ws(self.cur)
                    };
                }
            }
            *self.cur
        }
    }

    /// Steps over the byte [`Self::peek`] answered.
    #[inline(always)]
    fn step(&mut self) {
        // SAFETY: the byte is no zero, so `cur` is before the end.
        self.cur = unsafe { self.cur.add(1) };
    }

    /// Passes `word` when it stands here.
    #[inline(always)]
    pub(crate) fn word(&mut self, word: &[u8; 4]) -> bool {
        // SAFETY: four bytes from inside the text end inside the padding.
        let met = unsafe { self.cur.cast::<[u8; 4]>().read_unaligned() } == *word;
        if met {
            // SAFETY: none of the four is a zero.
            self.cur = unsafe { self.cur.add(4) };
        }
        met
    }

    /// Passes `false`.
    #[inline(always)]
    pub(crate) fn word_false(&mut self) -> bool {
        // SAFETY: `peek` answered the `f` before it.
        let met = unsafe { *self.cur } == b'f';
        self.step();
        met && self.word(b"alse")
    }

    /// The number here: its kind, its bits as [`super::Doc::number_bits`] has them, and where it
    /// starts in the input.
    #[inline(always)]
    pub(crate) fn number(&mut self) -> Option<(Kind, u64, usize)> {
        let at = self.reader.offset(self.cur) as usize;
        // SAFETY: see above; digit reads stop at the zeros.
        let (read, end) = unsafe {
            let (start, last) = (self.cur, &mut self.reader.last_length);
            fast_number_to(start, |len| last.behind(start, len))
        };
        if read.tag == 0 {
            return None;
        }
        self.cur = end;
        Some((super::kind_of(read.tag), read.payload, at))
    }

    /// The string whose opening quote [`Self::peek`] answered.
    #[inline(always)]
    pub(crate) fn text(&mut self) -> Option<Text<'_, 'i>> {
        // SAFETY: see above; the quote is before the end.
        let (start, close) = unsafe {
            let start = self.cur.add(1);
            (start, first_plain_noesc(start))
        };
        self.text_scanned(start, close)
    }

    /// The string the input starts with, plain ASCII up to `stop`.
    #[inline(always)]
    pub(crate) fn text_at_start(&mut self, stop: usize) -> Option<Text<'_, 'i>> {
        debug_assert!(self.input[0] == b'"' && self.input[1..stop].is_ascii());
        // SAFETY: both stand inside the text.
        let (start, stop) = unsafe { (self.reader.base.add(1), self.reader.base.add(stop)) };
        // SAFETY: it stands in the text, or on the zeros behind it.
        if unsafe { *stop } != b'\\' {
            return self.text_scanned(start, stop);
        }
        // As `long` does for what it met.
        self.reader.high = true;
        self.checked().then_some(())?;
        self.unescaped(start, stop)
    }

    /// The string whose text starts at `start` and is plain ASCII up to `close`.
    #[inline(always)]
    fn text_scanned(&mut self, start: *mut u8, close: *mut u8) -> Option<Text<'_, 'i>> {
        // SAFETY: the scan stops at the end at the latest.
        let close = if unsafe { *close } == b'"' {
            close
        } else {
            let close = self.long(close)?;
            // SAFETY: as above.
            if unsafe { *close } == b'\\' {
                return self.unescaped(start, close);
            }
            close
        };
        // SAFETY: `close` is a quote.
        self.cur = unsafe { close.add(1) };
        let text =
            &self.input[self.reader.offset(start) as usize..self.reader.offset(close) as usize];
        // SAFETY: the short scan passes ASCII alone, and `long` checked the whole input.
        Some(Text::Lent(unsafe { core::str::from_utf8_unchecked(text) }))
    }

    /// The closing quote or first escape of a string read as far as `from`.
    fn long(&mut self, from: *mut u8) -> Option<*mut u8> {
        let (mut stop, plain) = self.reader.run_end_noesc(from)?;
        if !plain {
            if self.strict {
                return None;
            }
            stop = self.reader.run_end(stop)?;
        }
        self.checked().then_some(stop)
    }

    /// Whether the input is UTF-8 as far as anything read of it may rest on that: one pass over
    /// all of it, at the first string long enough to be no ASCII.
    #[inline(always)]
    fn checked(&mut self) -> bool {
        if self.reader.high && !self.utf8 {
            self.utf8 = partial_json_repair_kernels::utf8_text(self.input).is_some();
        }
        self.utf8 || !self.reader.high
    }

    #[cold]
    fn unescaped(&mut self, start: *mut u8, escape: *mut u8) -> Option<Text<'_, 'i>> {
        let (string, end) = self.reader.escaped(start, escape, escape)?;
        self.cur = end;
        let spelled = self.reader.offset(start) as usize..self.reader.offset(self.cur) as usize;
        if string.tag as u8 & LONE != 0 || (self.strict && controls(&self.input[spelled])) {
            return None;
        }
        // SAFETY: `escaped` wrote this many bytes from `start` on; they are the checked input's or
        // what its escapes spell, and no lone surrogate is among them.
        Some(Text::Unescaped(unsafe {
            core::str::from_utf8_unchecked(core::slice::from_raw_parts(
                start,
                (string.tag >> 8) as usize,
            ))
        }))
    }

    /// Steps into the container whose bracket [`Self::peek`] answered.
    #[inline(always)]
    pub(crate) fn enter(&mut self) -> Option<()> {
        self.reader.depth_left = self.reader.depth_left.checked_sub(1)?;
        self.step();
        Some(())
    }

    /// Whether another item or member follows in the container `close` ends; steps out of it when
    /// none does. `first`: nothing was read of it yet.
    #[inline(always)]
    pub(crate) fn follows(&mut self, close: u8, first: bool) -> Option<bool> {
        let byte = self.peek();
        if byte == close {
            self.leave();
            return Some(false);
        }
        if first {
            return Some(true);
        }
        if byte != b',' {
            return None;
        }
        self.step();
        // A comma before the closer is recovery's: no value starts with one.
        Some(true)
    }

    /// Passes the colon behind a key.
    #[inline(always)]
    pub(crate) fn colon(&mut self) -> Option<()> {
        (self.peek() == b':').then(|| self.step())
    }

    /// Where the next token would start, for [`Self::ends_behind_comma`].
    #[inline(always)]
    pub(crate) fn mark(&self) -> *mut u8 {
        self.cur
    }

    /// Whether what stood at `mark`, behind a comma, is the closer and no value: where such a comma
    /// is allowed, steps out of the container. Asked only once reading a value there failed.
    #[cold]
    pub(crate) fn ends_behind_comma(&mut self, mark: *mut u8, close: u8) -> bool {
        self.cur = mark;
        let ends = self.reader.trailing && self.peek() == close;
        if ends {
            self.leave();
        }
        ends
    }

    /// Goes back to the token at `mark`, which was passed and not read.
    #[inline(always)]
    pub(crate) fn back_to(&mut self, mark: *mut u8) {
        self.cur = mark;
    }

    /// Passes the string whose opening quote [`Self::peek`] answered: its text as the input spells it.
    #[inline(always)]
    pub(crate) fn passed_text(&mut self) -> Option<&'i [u8]> {
        let start = self.reader.offset(self.cur) as usize + 1;
        self.pass_text()?;
        Some(&self.input[start..self.reader.offset(self.cur) as usize - 1])
    }

    /// Passes the next value, which has to be clean too. Nothing of it is written down: an open
    /// container is one bit, and no string is unescaped and no number converted.
    pub(crate) fn skip(&mut self) -> Option<()> {
        // Whether each open container is an object, the innermost lowest; every 64 move out.
        let (mut objects, mut open) = (0_u64, 0_usize);
        let mut outer = Vec::new();
        loop {
            match self.next_byte::<false>() {
                b'"' => self.pass_text()?,
                b'-' | b'0'..=b'9' => self.pass_number()?,
                byte @ (b'{' | b'[') => {
                    self.enter()?;
                    if self.next_byte::<false>() == byte + 2 {
                        self.leave();
                    } else {
                        if open % 64 == 0 && open != 0 {
                            outer.push(objects);
                        }
                        open += 1;
                        objects = objects << 1 | u64::from(byte == b'{');
                        if byte == b'{' {
                            self.pass_key()?;
                        }
                        continue;
                    }
                }
                b't' if self.word(b"true") => {}
                b'n' if self.word(b"null") => {}
                b'f' if self.word_false() => {}
                _ => return None,
            }
            // A comma right behind the value leads straight to the next one. Asked in the loop below, it was
            // jumped to from every value: 5% to 20% more instructions.
            let comma = self.cur;
            // SAFETY: the cursor stands in the text or at its padding.
            if open != 0 && unsafe { *comma } == b',' {
                self.step();
                if objects & 1 != 0 {
                    if self.next_byte::<false>() == b'"' {
                        self.pass_text()?;
                        self.colon()?;
                        continue;
                    }
                } else if self.next_byte::<false>() != b']' {
                    continue;
                }
                self.back_to(comma);
            }
            // Behind a value: out of every container that ends here, on to the next value.
            loop {
                if open == 0 {
                    return Some(());
                }
                let object = objects & 1 != 0;
                let close = if object { b'}' } else { b']' };
                let mut byte = self.next_byte::<false>();
                if byte == b',' {
                    self.step();
                    byte = self.next_byte::<false>();
                    if byte != close {
                        if object {
                            self.pass_key()?;
                        }
                        break;
                    }
                    if !self.reader.trailing {
                        return None;
                    }
                }
                if byte != close {
                    return None;
                }
                self.leave();
                open -= 1;
                objects >>= 1;
                if open % 64 == 0 {
                    objects = outer.pop().unwrap_or(0);
                }
            }
        }
    }

    #[inline(always)]
    fn leave(&mut self) {
        self.step();
        self.reader.depth_left += 1;
    }

    #[inline(always)]
    fn pass_key(&mut self) -> Option<()> {
        if self.peek() != b'"' {
            return None;
        }
        self.pass_text()?;
        self.colon()
    }

    #[inline(always)]
    fn pass_text(&mut self) -> Option<()> {
        // SAFETY: a quote stands here, so the next byte is the text's or the padding's.
        let mut stop = unsafe { first_plain_noesc(self.cur.add(1)) };
        // SAFETY: the scan stops at the end at the latest.
        if unsafe { *stop } != b'"' {
            stop = self.long_text_end(stop)?;
        }
        // SAFETY: `stop` is a quote.
        self.cur = unsafe { stop.add(1) };
        Some(())
    }

    /// The closing quote of a string read as far as `from`, each escape on the way being one.
    #[inline(always)]
    fn long_text_end(&mut self, from: *mut u8) -> Option<*mut u8> {
        let (stop, plain) = self.reader.run_end_noesc(from)?;
        // SAFETY: `stop` stands in the text.
        if plain && unsafe { *stop } == b'"' {
            return Some(stop);
        }
        self.escaped_text_end(stop)
    }

    /// [`Self::long_text_end`] from the first escape or raw control byte on.
    #[inline(never)]
    fn escaped_text_end(&self, stop: *mut u8) -> Option<*mut u8> {
        let at = self.reader.offset(stop) as usize;
        // SAFETY: the text up to its end is one initialised block, which nothing writes to meanwhile.
        let text = unsafe {
            core::slice::from_raw_parts(
                self.reader.base,
                self.reader.offset(self.reader.end) as usize,
            )
        };
        let end = if self.strict {
            partial_json_repair_kernels::text_end(text, at)
        } else {
            partial_json_repair_kernels::text_end_past_controls(text, at)
        };
        // SAFETY: `end` is inside the text where a quote stands there.
        (text.get(end) == Some(&b'"')).then(|| unsafe { self.reader.base.add(end) })
    }

    #[inline(always)]
    pub(crate) fn pass_number(&mut self) -> Option<()> {
        // SAFETY: see above; a digit run stops at the padding's zeros.
        (_, self.cur) = unsafe { past_number(self.cur)? };
        Some(())
    }

    /// What a target made of a value it gave up on rests on nothing, even if it goes on.
    #[cold]
    pub(crate) fn lose(&mut self) {
        self.lost = true;
    }
}

fn controls(bytes: &[u8]) -> bool {
    bytes
        .chunks(256)
        .any(|block| block.iter().fold(false, |met, &byte| met | (byte < 0x20)))
}
