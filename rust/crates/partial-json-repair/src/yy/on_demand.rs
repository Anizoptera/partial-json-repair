//! Clean JSON read one value at a time, each when its target asks for it.
//!
//! A typed read wants every value once, in the order of the input, so nothing is written down in
//! between: a document of values, walked again to fill the type, cost as much as reading.
//!
//! Every step answers `None` where the input is no clean JSON, and the caller then reads it again
//! with recovery.

use alloc::vec::Vec;
use core::mem::MaybeUninit;

use super::{
    Kind, LONE, PAD, Reader, ShortNumber, Stop, Val, all_told, first_plain, first_plain_unlearnt,
    foreseen, is_ws, long_number_to, past_number, string_behind,
};
use crate::number::Holds;
use crate::{AzaJsonNumber, AzaJsonPassing, AzaJsonPassingValue as Passing, AzaJsonText};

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

impl Allowed {
    /// What `options` lets pass without telling anyone of it: a caller who refuses these repairs or asks for
    /// a report is told.
    pub(crate) fn untold(options: &crate::AzaJsonParser, utf8: bool) -> Self {
        let told = options.diagnostics.reporting();
        let trailing = crate::AzaJsonSwitchableRepair::TrailingComma;
        Self {
            max_depth: options.max_depth.get(),
            utf8,
            raw_controls: options.repair_broken && !told,
            trailing_commas: !told && options.recover.allows(trailing),
            malformed_unread: options.mends_malformed_untold(),
        }
    }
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

    /// Where the next byte stands in the input.
    #[inline(always)]
    pub(crate) fn at(&self) -> usize {
        self.reader.offset(self.cur) as usize
    }

    /// The number here, if it is a short one.
    #[inline(always)]
    pub(crate) fn short_number(&mut self) -> Option<ShortNumber> {
        // SAFETY: see above; digit reads stop at the zeros.
        let short = unsafe { ShortNumber::at(self.cur)? };
        let (ShortNumber::Whole { end, .. } | ShortNumber::Fraction(_, end)) = short;
        self.cur = end;
        Some(short)
    }

    /// The number here, short or not: its kind, and its bits as [`super::Doc::number_bits`] has them.
    #[inline(always)]
    pub(crate) fn number(&mut self) -> Option<(Kind, u64)> {
        // SAFETY: see above; digit reads stop at the zeros.
        let (read, end) = unsafe {
            let (start, last) = (self.cur, &mut self.reader.last_length);
            long_number_to(start, |len| last.behind(start, len))
        };
        if read.tag == 0 {
            return None;
        }
        self.cur = end;
        Some((super::kind_of(read.tag), read.payload))
    }

    /// The string whose opening quote [`Self::peek`] answered.
    #[inline(always)]
    pub(crate) fn text(&mut self) -> Option<Text<'_, 'i>> {
        // SAFETY: see above; the quote is before the end.
        let (start, close) = unsafe {
            let start = self.cur.add(1);
            // Which strings are items is not known here. Telling it costs x86 more on records than it gains on lists.
            if cfg!(target_arch = "aarch64") {
                (start, first_plain_unlearnt::<true>(start))
            } else {
                (start, first_plain::<true>(start))
            }
        };
        self.text_scanned(start, close)
    }

    /// The string the input starts with, without an escape up to `stop`.
    #[inline(always)]
    pub(crate) fn text_at_start(&mut self, stop: usize) -> Option<Text<'_, 'i>> {
        debug_assert!(self.input[0] == b'"' && !self.input[1..stop].contains(&b'\\'));
        // SAFETY: both stand inside the text.
        let (start, stop) = unsafe { (self.reader.base.add(1), self.reader.base.add(stop)) };
        // What the scans below met no letter of may hold some beyond ASCII.
        self.reader.high = true;
        self.checked().then_some(())?;
        // SAFETY: it stands in the text, or on the zeros behind it.
        if unsafe { *stop } == b'\\' {
            return self.unescaped(start, stop);
        }
        self.text_scanned(start, stop)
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
    // Said and not left to the compiler, which changed its mind with every caller added elsewhere: as a call it
    // took 2% to 4% more instructions of text with letters beyond ASCII.
    #[inline(always)]
    fn long(&mut self, from: *mut u8) -> Option<*mut u8> {
        // Only a strict read asks after control bytes, so no other compares for them.
        let stop = if self.strict {
            let (stop, plain) = self.reader.run_end_noesc(from)?;
            plain.then_some(stop)?
        } else {
            self.reader.run_end(from)?
        };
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

    /// Hands every value to `each` in the order of the text.
    #[inline(always)]
    pub(crate) fn each_value(&mut self, each: impl FnMut(AzaJsonPassing<'_>)) -> Option<()> {
        self.pass(Handing {
            key: None,
            last: self.reader.last_length,
            each,
        })
    }

    /// Passes the next value, which has to be clean too: no string is unescaped and no number converted.
    pub(crate) fn skip(&mut self) -> Option<()> {
        self.pass(Nothing)
    }

    /// Goes over the next value and all it holds, and has `takes` do with each part what it is for.
    ///
    /// One loop, whose place in the text, depth and open containers (one bit each) stay in registers. Kept in
    /// `self` they cost x86 up to a quarter of its cycles; a type filled by a function for each part of it
    /// saves and restores its registers for every value, a third of what a list of short strings costs.
    #[inline(always)]
    fn pass<T: Takes>(&mut self, mut takes: T) -> Option<()> {
        // Whether each open container is an object, the innermost lowest; every 64 move out.
        let (mut objects, mut depth) = (0_u64, 0_usize);
        let mut outer = Vec::new();
        self.next_byte::<false>();
        let mut p = self.cur;
        let (most, trailing) = (self.reader.depth_left, self.reader.trailing);
        macro_rules! space {
            () => {
                // Writers put one byte or none here: see `next_byte`.
                if is_ws(*p) {
                    p = p.add(1);
                    if is_ws(*p) {
                        core::hint::cold_path();
                        p = self.reader.ws(p);
                    }
                }
            };
        }
        macro_rules! key {
            () => {{
                let start = p.add(1);
                p = takes.key(self, start, first_plain::<true>(start))?;
                space!();
                if *p != b':' {
                    return None;
                }
                p = p.add(1);
                space!();
            }};
        }
        // A word in a list mostly stands among others, which the way round would ask for last.
        macro_rules! more_words {
            () => {
                if *p == b',' && objects & 1 == 0 && depth != 0 {
                    (takes, p) = words(takes, p, depth);
                }
            };
        }
        // SAFETY: `p` stands inside the copied text or at its end, `PAD` zeros follow, and no step passes a zero.
        unsafe {
            'value: loop {
                match *p {
                    b'"' => {
                        let start = p.add(1);
                        p = takes.text(self, start, first_plain::<true>(start), depth)?;
                        // Another one follows it in most lists. Out of the way all the same: most strings stand in
                        // objects, whose skip took up to a twentieth more cycles with this among its code.
                        if objects & 1 == 0 {
                            core::hint::cold_path();
                            if string_behind(p).is_some() {
                                (takes, p) = self.more_strings(takes, p, depth)?;
                            }
                        }
                    }
                    b'-' | b'0'..=b'9' if !T::HANDS => p = takes.number(p, depth)?,
                    byte @ (b'{' | b'[') => {
                        let object = byte == b'{';
                        if depth >= most {
                            return None;
                        }
                        let begins = if object {
                            Passing::ObjectBegins
                        } else {
                            Passing::ArrayBegins
                        };
                        takes.other(begins, depth);
                        p = p.add(1);
                        space!();
                        if *p == byte + 2 {
                            p = p.add(1);
                        } else {
                            if depth % 64 == 0 && depth != 0 {
                                put_away(&mut outer, objects);
                            }
                            depth += 1;
                            objects = objects << 1 | u64::from(object);
                            if object {
                                if *p != b'"' {
                                    return None;
                                }
                                key!();
                                continue;
                            }
                            takes.item();
                            // Lists that open inside each other, straight on: the way round jumps five times for
                            // each, and a processor follows one jump a cycle.
                            while *p == b'['
                                && *p.add(1) > b' '
                                && *p.add(1) != b']'
                                && depth % 64 != 0
                                && depth < most
                            {
                                takes.other(Passing::ArrayBegins, depth);
                                takes.item();
                                p = p.add(1);
                                depth += 1;
                                objects <<= 1;
                            }
                            continue;
                        }
                    }
                    // As in `Reader::scalar`.
                    byte if T::HANDS && matches!(byte, b'-'..=b'9') => loop {
                        p = takes.number(p, depth)?;
                        // Another one follows it in most lists, which the way round would ask for last.
                        if *p != b',' || objects & 1 != 0 || depth == 0 {
                            break;
                        }
                        p = p.add(1);
                        space!();
                        takes.item();
                        if !matches!(*p, b'-'..=b'9') {
                            continue 'value;
                        }
                    },
                    b't' if p.cast::<[u8; 4]>().read_unaligned() == *b"true" => {
                        p = p.add(4);
                        takes.other(Passing::Bool(true), depth);
                        more_words!();
                    }
                    b'n' if p.cast::<[u8; 4]>().read_unaligned() == *b"null" => {
                        p = p.add(4);
                        takes.other(Passing::Null, depth);
                        more_words!();
                    }
                    b'f' if p.add(1).cast::<[u8; 4]>().read_unaligned() == *b"alse" => {
                        p = p.add(5);
                        takes.other(Passing::Bool(false), depth);
                        more_words!();
                    }
                    // Behind a comma: the list ends below.
                    b']' if trailing && depth != 0 && objects & 1 == 0 => {}
                    _ => return None,
                }
                // A comma right behind the value leads straight to the next one. Asked in the loop below, it was
                // jumped to from every value: 5% to 20% more instructions.
                if depth != 0 && *p == b',' {
                    let comma = p;
                    p = p.add(1);
                    space!();
                    if objects & 1 != 0 {
                        if *p == b'"' {
                            key!();
                            continue;
                        }
                    } else {
                        // Nothing to go on with where the list ends here: the arm for that is above.
                        takes.item();
                        continue;
                    }
                    p = comma;
                }
                // Behind a value: out of every container that ends here, on to the next value.
                loop {
                    if depth == 0 {
                        break 'value;
                    }
                    let object = objects & 1 != 0;
                    let close = if object { b'}' } else { b']' };
                    space!();
                    if *p == b',' {
                        p = p.add(1);
                        space!();
                        if *p != close {
                            if !object {
                                takes.item();
                            } else if *p == b'"' {
                                key!();
                            } else {
                                return None;
                            }
                            continue 'value;
                        }
                        if !trailing {
                            return None;
                        }
                    }
                    if *p != close {
                        return None;
                    }
                    p = p.add(1);
                    depth -= 1;
                    objects >>= 1;
                    if depth % 64 == 0 && depth != 0 {
                        objects = take_back(&mut outer);
                    }
                }
            }
        }
        self.cur = p;
        Some(())
    }

    /// Takes the strings of a list which follow each other from the comma at `comma` on. The place behind the last one.
    ///
    /// Apart from [`Self::pass`] as [`words`] is, and for its reasons. Asked for where a string was met, a list of
    /// anything else pays nothing for it.
    ///
    /// # Safety
    /// `comma` stands inside padded text.
    #[inline(never)]
    unsafe fn more_strings<T: Takes>(
        &mut self,
        mut takes: T,
        mut comma: *mut u8,
        depth: usize,
    ) -> Option<(T, *mut u8)> {
        // SAFETY: the caller's contract; no step passes a zero.
        unsafe {
            while depth != 0
                && let Some(quote) = string_behind(comma)
            {
                // Nothing is told of the next item: behind a string no name is left that it would have to forget.
                let start = quote.add(1);
                let stop = first_plain_unlearnt::<true>(start);
                comma = takes.text(self, start, stop, depth)?;
            }
        }
        Some((takes, comma))
    }

    /// The text from `start`, plain up to `stop`, and the place behind its closing quote.
    ///
    /// # Safety
    /// As [`Takes::key`], and the caller lets go of the text before that of `self` changes.
    #[inline(always)]
    unsafe fn told_text<'t>(
        &mut self,
        start: *mut u8,
        stop: *mut u8,
    ) -> Option<(&'t str, *mut u8)> {
        // SAFETY: the caller's contract; what comes before a stop is plain ASCII.
        unsafe {
            if *stop == b'"' {
                let len = stop.offset_from(start) as usize;
                let text = core::slice::from_raw_parts(start, len);
                return Some((core::str::from_utf8_unchecked(text), stop.add(1)));
            }
        }
        let close = self.long(stop)?;
        // SAFETY: as in `text_scanned`.
        unsafe {
            if *close == b'"' {
                let len = close.offset_from(start) as usize;
                let text = core::slice::from_raw_parts(start, len);
                return Some((core::str::from_utf8_unchecked(text), close.add(1)));
            }
            let (Text::Lent(text) | Text::Unescaped(text)) = self.unescaped(start, close)?;
            let text = core::slice::from_raw_parts(text.as_ptr(), text.len());
            Some((core::str::from_utf8_unchecked(text), self.cur))
        }
    }

    #[inline(always)]
    fn leave(&mut self) {
        self.step();
        self.reader.depth_left += 1;
    }

    #[inline(always)]
    fn pass_text(&mut self) -> Option<()> {
        // SAFETY: a quote stands here, so the next byte is the text's or the padding's.
        let mut stop = unsafe { first_plain::<true>(self.cur.add(1)) };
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

/// A number whose double alone does not prove that it holds it, as a document hands it over. `None`: only
/// recovery tells what it is.
///
/// # Safety
/// `read` is what [`long_number_to`] answered at `start`, in text that nothing changes for `'t`.
#[inline(never)]
unsafe fn told_number<'t>(start: *const u8, read: Val) -> Option<AzaJsonNumber<'t>> {
    // SAFETY: the caller's contract; a number token is ASCII.
    let (told, text) = unsafe {
        let text = core::slice::from_raw_parts(start, (read.tag >> 8) as usize);
        (all_told(start, read), core::str::from_utf8_unchecked(text))
    };
    (told.holds != Holds::Unknown).then(|| told.number(|| text))
}

/// Takes the words of a list which follow each other from the comma at `comma` on. The place behind the last one.
///
/// Apart from [`OnDemand::pass`], whose other values cost up to a tenth more with this loop inside. `takes` comes and
/// goes by value: lent, it would stay in memory for the whole of that function.
///
/// # Safety
/// `comma` stands inside padded text.
#[inline(never)]
unsafe fn words<T: Takes>(mut takes: T, mut comma: *mut u8, depth: usize) -> (T, *mut u8) {
    // SAFETY: the caller's contract; no step passes a zero.
    unsafe {
        while *comma == b',' {
            let mut p = comma.add(1);
            if is_ws(*p) {
                // As in `string_behind`: the place computed, each word waits for the one before, twice the cycles.
                p = foreseen(p.add(1));
            }
            let (word, len) = match p.cast::<[u8; 4]>().read_unaligned() {
                four if four == *b"true" => (Passing::Bool(true), 4),
                four if four == *b"null" => (Passing::Null, 4),
                four if four == *b"fals" && *p.add(4) == b'e' => (Passing::Bool(false), 5),
                _ => break,
            };
            takes.item();
            takes.other(word, depth);
            comma = p.add(len);
        }
        (takes, comma)
    }
}

/// What [`OnDemand::pass`] is for: what it does with each part it comes by.
trait Takes {
    /// A caller gets each value.
    const HANDS: bool;

    /// Takes the name of the next value, whose text starts at `start` and is plain up to `stop`. The place
    /// behind its closing quote.
    ///
    /// # Safety
    /// Both stand in the text `from` reads, `stop` where [`first_plain`] stopped.
    unsafe fn key(
        &mut self,
        from: &mut OnDemand<'_, '_>,
        start: *mut u8,
        stop: *mut u8,
    ) -> Option<*mut u8>;

    /// Takes a string, as [`Self::key`] a name.
    ///
    /// # Safety
    /// As [`Self::key`].
    unsafe fn text(
        &mut self,
        from: &mut OnDemand<'_, '_>,
        start: *mut u8,
        stop: *mut u8,
        depth: usize,
    ) -> Option<*mut u8>;

    /// Takes the number at `start`. The place behind it.
    ///
    /// # Safety
    /// As [`long_number_to`].
    unsafe fn number(&mut self, start: *mut u8, depth: usize) -> Option<*mut u8>;

    /// Takes a word, or the begin of a list or an object.
    fn other(&mut self, met: Passing<'static>, depth: usize);

    /// The next value is an item of a list.
    fn item(&mut self);
}

/// Nobody asked for the value.
struct Nothing;

impl Takes for Nothing {
    const HANDS: bool = false;

    #[inline(always)]
    unsafe fn key(
        &mut self,
        from: &mut OnDemand<'_, '_>,
        _: *mut u8,
        stop: *mut u8,
    ) -> Option<*mut u8> {
        // SAFETY: the caller's contract; a quote is before the end.
        unsafe {
            let close = if *stop == b'"' {
                stop
            } else {
                from.long_text_end(stop)?
            };
            Some(close.add(1))
        }
    }

    #[inline(always)]
    unsafe fn text(
        &mut self,
        from: &mut OnDemand<'_, '_>,
        start: *mut u8,
        stop: *mut u8,
        _: usize,
    ) -> Option<*mut u8> {
        // SAFETY: the caller's contract.
        unsafe { self.key(from, start, stop) }
    }

    #[inline(always)]
    unsafe fn number(&mut self, start: *mut u8, _: usize) -> Option<*mut u8> {
        // SAFETY: the caller's contract.
        unsafe { past_number(start).map(|(_, end)| end) }
    }

    #[inline(always)]
    fn other(&mut self, _: Passing<'static>, _: usize) {}

    #[inline(always)]
    fn item(&mut self) {}
}

/// Every value goes to a caller, with its name and depth.
struct Handing<'t, F> {
    key: Option<AzaJsonText<'t>>,
    last: super::LastLength,
    each: F,
}

impl<F: FnMut(AzaJsonPassing<'_>)> Handing<'_, F> {
    #[inline(always)]
    fn hand(&mut self, value: Passing<'_>, depth: usize) {
        (self.each)(AzaJsonPassing {
            key: self.key,
            value,
            depth,
        });
    }
}

impl<F: FnMut(AzaJsonPassing<'_>)> Takes for Handing<'_, F> {
    const HANDS: bool = true;

    #[inline(always)]
    unsafe fn key(
        &mut self,
        from: &mut OnDemand<'_, '_>,
        start: *mut u8,
        stop: *mut u8,
    ) -> Option<*mut u8> {
        // SAFETY: the caller's contract. The text stays where it is until the value it names was handed out.
        let (key, end) = unsafe { from.told_text(start, stop)? };
        self.key = Some(AzaJsonText::Text(key));
        Some(end)
    }

    #[inline(always)]
    unsafe fn text(
        &mut self,
        from: &mut OnDemand<'_, '_>,
        start: *mut u8,
        stop: *mut u8,
        depth: usize,
    ) -> Option<*mut u8> {
        // SAFETY: the caller's contract.
        let (text, end) = unsafe { from.told_text(start, stop)? };
        self.hand(Passing::String(AzaJsonText::Text(text)), depth);
        Some(end)
    }

    #[inline(always)]
    unsafe fn number(&mut self, start: *mut u8, depth: usize) -> Option<*mut u8> {
        // SAFETY: the caller's contract.
        unsafe {
            if let Some(short) = ShortNumber::at(start) {
                let (double, end) = short.double();
                self.hand(Passing::Number(AzaJsonNumber::Double(double)), depth);
                return Some(end);
            }
            let (read, end) = long_number_to(start, |len| self.last.behind(start, len));
            // Apart, so that the usual one is not put together in memory with the other.
            if let Some(double) = read.exact_double() {
                self.hand(Passing::Number(AzaJsonNumber::Double(double)), depth);
            } else {
                let number = told_number(start, read)?;
                self.hand(Passing::Number(number), depth);
            }
            Some(end)
        }
    }

    #[inline(always)]
    fn other(&mut self, met: Passing<'static>, depth: usize) {
        self.hand(met, depth);
    }

    #[inline(always)]
    fn item(&mut self) {
        self.key = None;
    }
}

// Apart, so that a list seldom this deep takes no register of the loop.
#[cold]
#[inline(never)]
fn put_away(outer: &mut Vec<u64>, objects: u64) {
    outer.push(objects);
}

#[cold]
#[inline(never)]
fn take_back(outer: &mut Vec<u64>) -> u64 {
    outer.pop().unwrap_or(0)
}

fn controls(bytes: &[u8]) -> bool {
    bytes
        .chunks(256)
        .any(|block| block.iter().fold(false, |met, &byte| met | (byte < 0x20)))
}
