//! Values of a stream, read by the same recovery as whole input.
//!
//! A stream delivers a value only once it ended, so nothing in it has to be decided before. The text
//! of the value still arriving is held here, a count of its brackets and quotes says when it may
//! have ended, and `parse::StreamValues` then reads it once. The count only says when to look: a
//! value that turns out unfinished is looked at again when more has arrived.
//!
//! **When a value arrives.** In a plain stream of values an object or list arrives with its closer
//! (`Roots::apart`). In every other stream one whose closer is the last byte that arrived waits for
//! the next byte: a comma there makes it the first item of a list. A damaged one whose reading rests on
//! what follows (a string without its closing quote, a closer of the wrong kind) waits until the next
//! value starts a line, its fence closes or the input ends. A view shows either while it waits.
//!
//! **What a token costs.** One that can neither end a value nor start a line is only appended
//! ([`HeldText::push_open`]); its brackets and quotes are counted later, 64 bytes at a time.

use super::ValueStream;
use super::input::Buffer;
#[cfg(feature = "select")]
use crate::AzaJsonSelectedParser;
use crate::index::{Carry, parity};
#[cfg(feature = "select")]
use crate::yy::recover::{Taken, UndamagedParts, UndamagedRead};
use crate::{
    AzaJsonDocument, AzaJsonParser,
    parse::{Arrival, Arrived, AzaJsonChunk, Look, Run, StreamValues},
    yy::recover::Took,
};
use alloc::{boxed::Box, collections::VecDeque};
use partial_json_repair_kernels::Seen;

pub(super) struct HeldText {
    buffer: Buffer,
    values: StreamValues,
    outline: Outline,
    /// What arrives between two values. While it stands the outline waits behind the last of them.
    record: CleanRecord,
    /// Who reads one. Told once after each read, since every record of the stream asks.
    records: Records,
    /// Values read and not handed out yet.
    queued: VecDeque<Arrival>,
    /// Undamaged ones, behind those. No more is read before they are handed out.
    run: Run,
    /// The caller gets values in parts, so a pull reads only as far as the next part.
    parts: bool,
    /// The keys a part begins after; `None`: a part may begin anywhere.
    #[cfg(feature = "select")]
    awaited: Option<AwaitedKeys>,
    /// The keys a match ends in, for a caller who gets each at the end of its value: a record without one
    /// goes by unread.
    #[cfg(feature = "select")]
    wanted: Option<Box<AwaitedKeys>>,
    /// What a selected stream picks from each value.
    #[cfg(feature = "select")]
    selected: Option<Box<crate::parse::MatchLookup>>,
    /// What only a stream that selects something does.
    #[cfg(feature = "select")]
    selects: Option<&'static Selects>,
    /// The string being handed out, for the tokens that only make it longer.
    #[cfg(feature = "select")]
    given: Given,
    /// Where what arrives next stands. `None`: the text has to be counted.
    #[cfg(feature = "select")]
    stands: Option<Stands>,
    /// Whether [`Self::is_unread`] held when the last chunk came.
    #[cfg(feature = "select")]
    unread: bool,
    /// Reads what is selected of undamaged values without recovery; `None`: a setting asks more.
    #[cfg(feature = "select")]
    undamaged: Option<Box<UndamagedParts>>,
    /// How many bytes were read again. Each byte that arrives pays for a few ([`Self::credit`]), so a
    /// text that keeps looking finished costs a multiple of its length and not its square.
    spent: usize,
    /// How much of the held text the last read saw.
    looked: usize,
    /// A value may have ended since the text was last read.
    due: bool,
    /// The held text is being read; between two pulls that bound their work it is read in part.
    reading: bool,
    /// A view was read since the last text arrived.
    shown: bool,
    /// Where in the stream the next text goes while plain text goes to the open string of the value a
    /// view showed and nowhere else, so that nothing is left for the next view to do; else zero. The
    /// held text lacks what came that way until something else reads it ([`Self::settle`]).
    text_at: usize,
    /// See [`Self::begin_text`].
    long_text: bool,
    /// See [`Self::rests_in_string`]. Holds up to the next quote, while [`Self::calm_to`] stands.
    brackets_rest: bool,
    /// A view met the values that wait to be handed out. Those a pull read beyond the one it
    /// handed out are the next pull's news: neither a view nor a stop tells of them.
    met: bool,
    /// The input ended.
    ended: bool,
    /// How long a chunk that is one whole undamaged value may be to go by, read by the reader of whole
    /// input; 0: a setting asks more of it. That reader applies the others, or declines.
    passes: usize,
    /// Before this place in the stream's text chunks that can end no value and start no line may only
    /// be appended ([`Self::push_open`]); zero where more has to be looked at.
    calm_to: usize,
    /// And in all other chunks too, since the value a caller looked at takes in whatever arrives
    /// without a read: what decides nothing at the next view, all else at once ([`Self::grow`]).
    grows: bool,
    /// Where in the stream's text the last value began that was tried to grow ([`Self::begin_growing`]).
    tried: usize,
    /// That value cannot end before so many more brackets close.
    closers: usize,
    /// What stands in the text that value does not hold yet.
    unseen: Seen,
    /// Something other than layout stands on the last line that value holds. In front of it a bracket
    /// may begin the next record.
    line_begun: bool,
    /// The caller stops at a limit that any chunk may meet, so each is read at once
    /// ([`Self::reads_at_once`]).
    eager: bool,
    /// The next text is not mere text of the string a view ends in: a view shows the `cut_suffix`
    /// behind that, or it stands in a member the caller does not see there.
    closely: bool,
    /// The caller's settings may hide a member ([`Self::closely`] tells whether one is).
    hides: bool,
    /// More than the caller takes is held of a single character.
    over: bool,
}

/// What a stream does only for a caller who selects something.
///
/// Whoever sets a stream up to select brings it (`HandsOut` in `yy/recover/pick.rs` is the same for
/// recovery): the code every stream runs names none of these, so a program that selects nothing links none.
#[cfg(feature = "select")]
struct Selects {
    feed: fn(&mut ValueStream, AzaJsonChunk<'_>, bool) -> bool,
    arrives: fn(&mut AwaitedKeys, &[u8]) -> bool,
    passes_unmatched: fn(&mut HeldText, &AzaJsonParser) -> bool,
    passes_unwanted: fn(&mut HeldText, &AzaJsonParser, (usize, usize, usize)) -> bool,
    end: fn(&mut HeldText, &AzaJsonParser),
    recover: fn(&mut HeldText, &AzaJsonParser),
}

#[cfg(feature = "select")]
static SELECTS: Selects = Selects {
    feed: |stream, chunk, final_slice| {
        let held = stream.held.as_mut();
        let pushed = held.and_then(|held| held.push_rested(&stream.parser, chunk, final_slice));
        pushed == Some(true) || feed_values(stream, chunk, final_slice, pushed)
    },
    arrives: AwaitedKeys::arrive,
    passes_unmatched: HeldText::passes_unmatched,
    passes_unwanted: HeldText::passes_unwanted,
    end: HeldText::end_undamaged,
    recover: HeldText::recover_undamaged,
};

/// How much text one pull reads at a time for a caller who gets values in parts.
const PART: usize = crate::units::FRAGMENT_UNITS;

/// How much of an open fragment that left without a read is held. Letting go of it costs the same
/// however much it is.
#[cfg(feature = "select")]
const FLOWS_MOST: usize = 2 * PART;

/// How much text that holds no awaited key waits for the end of its value, which then costs one
/// clean read. Past it the text is read and let go, so an endless value stays bounded.
#[cfg(feature = "select")]
const HELD_UNREAD: usize = 1 << 16;

/// How much text without an awaited key is read as for a caller who selects nothing, which keeps all
/// of it: several times cheaper than looking for parts.
#[cfg(feature = "select")]
const HELD_UNPICKED: usize = 1 << 20;

/// How often a held byte may be read again, on average.
const REREADS: usize = 4;

/// Enough credit that a short text is read whenever it may have ended.
const FIRST_CREDIT: usize = 1 << 12;

/// How much text may hold enough records to read them together.
#[cfg(feature = "select")]
const RECORDS_FROM: usize = 1 << 9;

/// Text already read is dropped once this much of it is held.
const RELEASE: usize = 1 << 12;

/// How many blanks between two values are looked through at each chunk.
const SCANNED_BLANKS: usize = 64;

/// How far back a decision looks on the line it stands in: a call's name, the marks of a fence.
const LOOK_BACK: usize = 1 << 8;

/// A longer chunk is counted at once: nearly every one holds a closing bracket, and a string that
/// fills it is counted at the speed of this test.
const QUIET_MOST: usize = 128;

/// A growing value takes in this much at once where it stands in a string, whose text costs it a scan
/// and a copy however much comes.
const TEXT_GROWS_MOST: usize = 1 << 16;

/// A value still open after so many bytes is read while it arrives. What a shorter one saves does not
/// pay for the start.
const GROWS_FROM: usize = 1 << 9;

/// Fewer bytes than this are counted one by one.
const LEAST_BLOCK: usize = 8;

/// Brackets and quotes of the held text, up to where it was counted.
#[derive(Default)]
struct Outline {
    counted: usize,
    depth: usize,
    quoted: bool,
    escaped: bool,
    /// Something of a value or of prose stands on the current line.
    line_begun: bool,
    /// The text was read as far as it went, so the next byte that is no layout may decide.
    asked: bool,
    /// The last byte closed the outermost bracket: whatever follows it settles the value.
    closed: bool,
    /// Whether each open bracket is a list, the innermost lowest. Past 64 the outer ones are gone
    /// and count as objects.
    lists: u64,
    /// Someone asks [`Self::is_one_value`], and so far each closer was of its bracket's kind and one bracket
    /// alone stood outside all others. Never set where nobody asks, who then pays nothing for it.
    nested: bool,
    /// At least the most brackets that were open at once: the bits of every depth there was.
    deepest: usize,
    /// The last byte that was no layout.
    before: u8,
    /// A line break was counted.
    broken: bool,
    /// More than layout stands here since the last value that was read. Until then an opening
    /// bracket begins a value and settles none.
    pending: bool,
}

/// Whether an opening bracket behind `before` is the next value of the innermost open bracket, so it
/// can begin no record of its own.
fn goes_on(before: u8, lists: u64) -> bool {
    matches!(before, b'[' | b':') || before == b',' && lists & 1 != 0
}

/// The first byte of each line that is no layout. `lines`: where lines start; `text`: what is no
/// layout. A carry runs through the layout before it.
fn line_starts(lines: u64, text: u64) -> u64 {
    ((!text).wrapping_add(lines & !text) | lines) & text
}

/// The last byte that `of` names.
fn last_of(bytes: &[u8; 64], of: u64) -> Option<u8> {
    (of != 0).then(|| bytes[63 - of.leading_zeros() as usize])
}

/// How many bytes `string` begins with, in whole blocks of 64, that hold no line break and no quote but
/// escaped ones, and whether the byte behind them is escaped.
fn blocks_in_string(string: &[u8]) -> (usize, bool) {
    // Summed in bytes, which the compiler keeps in whole registers.
    let plain = |block: &&[u8; 64]| {
        let found = block.iter().fold(0, |any, &b| {
            any | u8::from(b == b'"') | u8::from(b == b'\\') | u8::from(b == b'\n')
        });
        found == 0
    };
    let (blocks, _) = string.as_chunks::<64>();
    let ahead = blocks.iter().take_while(plain).count();
    let mut within = 64 * ahead;
    // Without a backslash it is a quote or a line break that stands there. Most strings end so.
    let escapes = |block: &[u8; 64]| block.iter().fold(false, |any, &b| any | (b == b'\\'));
    if !blocks.get(ahead).is_some_and(escapes) {
        return (within, false);
    }
    let mut start = [b' '; 64];
    let mut before = match string.get(..63) {
        Some(first) if within == 0 => {
            start[1..].copy_from_slice(first);
            &start
        }
        _ => match string
            .get(within.wrapping_sub(1)..)
            .and_then(<[u8]>::first_chunk)
        {
            Some(before) => before,
            None => return (within, false),
        },
    };
    // Text that spells an escape has the next one soon. So each block is judged from here on by its bytes and
    // the one in front of each. A pair of backslashes hides which of them escapes: its block is indexed.
    let stays = |block: &[u8; 64], before: &[u8; 64]| {
        let found = block.iter().zip(before).fold(0, |any, (&b, &before)| {
            let escapes = u8::from(before == b'\\');
            any | u8::from(b == b'\n')
                | u8::from(b == b'"') & (escapes ^ 1)
                | u8::from(b == b'\\') & escapes
        });
        found == 0
    };
    let mut escaped = false;
    while let Some(block) = string[within..].first_chunk::<64>() {
        if escaped == (before[0] == b'\\') && stays(block, before) {
            escaped = block[63] == b'\\';
        } else {
            let mut strings = Carry::in_string(escaped);
            let found = partial_json_repair_kernels::nesting(block);
            let (_, quotes, _) = strings.strings(found.quote, found.backslash);
            if quotes | found.breaks != 0 {
                break;
            }
            escaped = !strings.is_plain();
        }
        within += 64;
        let Some(next) = string[within - 1..].first_chunk() else {
            break;
        };
        before = next;
    }
    (within, escaped)
}

/// How many values `text` begins with that fill their lines, and where the
/// last of their lines ends. Each is one bracket, closed at the end of a line and each one in it by its
/// own kind; the next line may not show that it lost its closer. `text` holds no backslash.
///
/// One pass for a whole chunk: an [`Outline`] for each line costs several times what reading a short
/// clean one does.
#[cfg(feature = "select")]
fn values_on_lines(text: &[u8], max_len: usize, max_depth: usize) -> (usize, usize) {
    let max_depth = max_depth.min(63);
    let blank = |bytes: &[u8]| bytes.iter().all(u8::is_ascii_whitespace);
    let (mut values, mut to) = (0, 0);
    // The open brackets, the innermost lowest and a list as one, below a bit that is always set.
    let mut open = 1_u64;
    // Where the value of this line starts, and where it ended.
    let (mut value, mut ended) = (0, None);
    let mut quoted = false;
    let mut line = 0;
    for from in (0..text.len()).step_by(64) {
        let mut last = [b' '; 64];
        let block = text[from..].first_chunk().unwrap_or_else(|| {
            last[..text.len() - from].copy_from_slice(&text[from..]);
            &last
        });
        let found = partial_json_repair_kernels::nesting(block);
        let inside = parity(found.quote) ^ 0_u64.wrapping_sub(u64::from(quoted));
        quoted = inside >> 63 != 0;
        let brackets = (found.opens | found.closes) & !inside;
        let mut left = brackets | found.breaks;
        while left != 0 {
            let bit = left.isolate_lowest_one();
            let at = from + left.trailing_zeros() as usize;
            left ^= bit;
            let list = u64::from(matches!(text[at], b'[' | b']'));
            if found.breaks & bit != 0 {
                if inside & bit != 0 {
                    return (values, to);
                }
                if open == 1 {
                    if !blank(&text[ended.unwrap_or(line)..at]) {
                        return (values, to);
                    }
                    values += usize::from(ended.take().is_some());
                    to = at + 1;
                }
                line = at + 1;
            } else if found.opens & bit != 0 {
                if open == 1 {
                    if ended.is_some() || !blank(&text[line..at]) {
                        return (values, to);
                    }
                    value = at;
                } else if blank(&text[line..at]) {
                    let before = text[..line].trim_ascii_end().last();
                    if !goes_on(*before.unwrap_or(&0), open) {
                        return (values, to);
                    }
                }
                if open >> max_depth != 0 {
                    return (values, to);
                }
                open = open << 1 | list;
            } else {
                if open == 1 || open & 1 != list {
                    return (values, to);
                }
                open >>= 1;
                if open == 1 {
                    let value = &text[value..=at];
                    if value.len() > max_len || !crate::yy::search::begins_as_data(value) {
                        return (values, to);
                    }
                    ended = Some(at + 1);
                }
            }
        }
    }
    (values, to)
}

impl Outline {
    /// Whether nothing can end or begin a value but a closing bracket or a line break. Text without
    /// them may then be counted later, many tokens at once.
    fn rests(&self) -> bool {
        self.depth > 0 && self.line_begun && !self.closed
    }

    /// Whether what was counted is one bracket, closed by the last byte, and each one in it by its own
    /// kind. `false` too where brackets nest too deep to tell.
    #[cfg(feature = "select")]
    fn is_one_value(&self, max_depth: usize) -> bool {
        self.closed && self.nested && self.deepest <= max_depth.min(63)
    }

    /// Counts what arrived; whether a value may have ended there.
    fn count(&mut self, text: &[u8]) -> bool {
        let mut due = false;
        while self.counted < text.len() {
            due |= self.count_on(text);
        }
        due
    }

    /// Counts up to the first place a value may have ended.
    fn count_to_first(&mut self, text: &[u8]) -> bool {
        while self.counted < text.len() {
            if self.count_on(text) {
                return true;
            }
        }
        false
    }

    /// Counts some 64 bytes more.
    fn count_on(&mut self, text: &[u8]) -> bool {
        // Or it would be byte by byte from here on, each time to the middle of another escape.
        if self.escaped && self.counted + 1 < text.len() {
            self.escaped = false;
            self.counted += 1;
        }
        let rest = &text[self.counted..];
        // Within a string only a quote, an escape or a line break is news.
        if self.quoted && !self.escaped && self.rests() {
            let (within, escaped) = blocks_in_string(rest);
            if within > 0 {
                self.before = b'"';
                self.counted += within;
                self.escaped = escaped;
                if self.counted >= text.len() {
                    return false;
                }
            }
        }
        let (from, rest) = (self.counted, &text[self.counted..]);
        // A string outside all brackets is prose, which only the bytes tell.
        if !self.escaped && (self.depth > 0 || !self.quoted) && rest.len() >= LEAST_BLOCK {
            let padded;
            let block = match rest.first_chunk::<64>() {
                Some(block) => block,
                None => {
                    let mut block = [b' '; 64];
                    block[..rest.len()].copy_from_slice(rest);
                    padded = block;
                    &padded
                }
            };
            let len = rest.len().min(64);
            if let Some(due) = self.count_block(block, len) {
                self.counted += len;
                return due;
            }
        }
        self.count_bytes(text, from + 64)
    }

    /// Counts a block no byte of which leaves the open value: whether a line in it may begin the next
    /// one. `None`, with nothing counted: the value may end there.
    ///
    /// Most blocks of a large chunk are such. All that [`Self::count_block`] works out for the others
    /// cost more than half of what a feed of 4 KB did.
    #[inline(always)]
    fn count_within<const JUDGES: bool>(&mut self, bytes: &[u8; 64]) -> Option<bool> {
        let found = partial_json_repair_kernels::nesting(bytes);
        let inside = if found.backslash == 0 {
            parity(found.quote) ^ 0_u64.wrapping_sub(u64::from(self.quoted))
        } else {
            let mut carry = Carry::at(self.quoted);
            carry.strings(found.quote, found.backslash).2
        };
        // Outside a string a backslash is a byte like any other.
        if found.backslash & !inside != 0 {
            return None;
        }
        let lines = found.breaks << 1 | u64::from(!self.line_begun);
        let begins = line_starts(lines, found.text);
        let mut due = false;
        // Where a quote was lost, what counts as text of a string may be the next value.
        let mut others = begins & (inside | !(found.opens | found.closes));
        while others != 0 {
            due |= matches!(bytes[others.trailing_zeros() as usize], b'{' | b'[' | b'`');
            others &= others - 1;
        }
        let (mut depth, mut lists) = (self.depth, self.lists);
        let (mut crossed, mut deepest) = (0, self.deepest);
        let mut brackets = (found.opens | found.closes) & !inside;
        while brackets != 0 {
            let at = brackets.trailing_zeros() as usize;
            let bracket = brackets.isolate_lowest_one();
            brackets ^= bracket;
            if found.closes & bracket != 0 {
                depth -= 1;
                if depth == 0 {
                    return None;
                }
                if JUDGES {
                    crossed |= lists ^ u64::from(bytes[at] == b']');
                }
                lists >>= 1;
                continue;
            }
            if begins & bracket != 0 {
                let before = last_of(bytes, found.text & (bracket - 1));
                due |= !goes_on(before.unwrap_or(self.before), lists);
            }
            depth += 1;
            if JUDGES {
                deepest |= depth;
            }
            lists = lists << 1 | u64::from(bytes[at] == b'[');
        }
        (self.depth, self.lists) = (depth, lists);
        if JUDGES {
            self.deepest = deepest;
            self.nested &= crossed & 1 == 0;
        }
        if found.breaks != 0 {
            self.broken = true;
            self.line_begun = false;
        }
        // Behind the last break.
        let last = 64 - found.breaks.leading_zeros();
        self.line_begun |= found.text.checked_shr(last).unwrap_or(0) != 0;
        self.quoted = inside >> 63 != 0;
        self.before = last_of(bytes, found.text).unwrap_or(self.before);
        Some(due)
    }

    /// Out of line, so that the counting every stream does keeps its registers.
    #[inline(never)]
    fn count_judged(&mut self, bytes: &[u8; 64]) -> Option<bool> {
        self.count_within::<true>(bytes)
    }

    /// Counts the first `len` bytes of a block, white space behind them. `None`, with nothing
    /// counted: the bytes have to be counted one by one.
    fn count_block(&mut self, bytes: &[u8; 64], len: usize) -> Option<bool> {
        // The escape would go on behind the block.
        if bytes[len - 1] == b'\\' {
            return None;
        }
        if self.depth > 0
            && !self.closed
            && let Some(due) = if self.nested {
                self.count_judged(bytes)
            } else {
                self.count_within::<false>(bytes)
            }
        {
            return Some(due);
        }
        let mut carry = Carry::at(self.quoted);
        let (block, breaks, mut brackets) = carry.block_search(bytes, b'\n');
        // A backslash outside a string is a byte like any other, which the carry does not know.
        if block.escaped & !block.inside != 0 {
            return None;
        }
        let text = !block.space;
        // Within one line of an open value.
        if brackets | breaks == 0 && self.rests() {
            if text != 0 {
                self.before = bytes[63 - text.leading_zeros() as usize];
            }
            self.quoted = carry.inside_string();
            return Some(false);
        }
        let mut begins = line_starts(breaks << 1 | u64::from(!self.line_begun), text);
        let mut lists = self.lists;
        self.broken |= breaks != 0;
        let through = |at: usize| u64::MAX >> (63 - at);
        // Bytes that met no open bracket, and closers that left none open.
        let (mut depth, mut outside, mut ends) = (self.depth, 0, 0);
        let mut from = 0;
        while brackets != 0 {
            let at = brackets.trailing_zeros() as usize;
            brackets &= brackets - 1;
            if matches!(bytes[at], b'{' | b'[') {
                if depth == 0 {
                    self.nested &= self.deepest == 0;
                    outside |= through(at) & (u64::MAX << from);
                } else if begins >> at & 1 != 0 {
                    let earlier = text & ((1 << at) - 1);
                    let before = match earlier {
                        0 => self.before,
                        _ => bytes[63 - earlier.leading_zeros() as usize],
                    };
                    if goes_on(before, lists) {
                        begins &= !(1 << at);
                    }
                }
                depth += 1;
                self.deepest |= depth;
                lists = lists << 1 | u64::from(bytes[at] == b'[');
            } else {
                self.nested &= depth > 0 && (lists & 1 != 0) == (bytes[at] == b']');
                lists >>= 1;
                if depth == 1 {
                    from = at;
                }
                depth = depth.saturating_sub(1);
                ends |= u64::from(depth == 0) << at;
            }
        }
        if depth == 0 {
            outside |= u64::MAX << from;
        }
        // The closer that opened this stretch still stood within its bracket.
        outside &= !ends | (u64::from(self.depth == 0) * ends);
        let mut due = core::mem::take(&mut self.closed) || ends & !(1 << (len - 1)) != 0;
        self.closed = ends >> (len - 1) & 1 != 0;
        // Strings hold their closing quote, and not their opening one.
        let mut decides = outside & text & (block.inside ^ !block.quotes);
        if text != 0 && !core::mem::replace(&mut self.pending, true) {
            let first = text.isolate_lowest_one();
            if matches!(bytes[first.trailing_zeros() as usize], b'{' | b'[') {
                (begins, decides) = (begins & !first, decides & !first);
                self.asked = false;
            }
        }
        due |= decides & begins != 0 || self.asked && decides != 0;
        self.asked &= decides == 0;
        while begins != 0 {
            let at = begins.trailing_zeros() as usize;
            begins &= begins - 1;
            due |= matches!(bytes[at], b'{' | b'[' | b'`');
        }
        let last = 64 - breaks.leading_zeros();
        self.line_begun =
            text.checked_shr(last).unwrap_or(0) != 0 || breaks == 0 && self.line_begun;
        if text != 0 {
            self.before = bytes[63 - text.leading_zeros() as usize];
        }
        (self.depth, self.lists, self.quoted) = (depth, lists, carry.inside_string());
        Some(due)
    }

    fn count_bytes(&mut self, text: &[u8], to: usize) -> bool {
        let mut due = false;
        while self.counted < to
            && let Some(&byte) = text.get(self.counted)
        {
            if self.escaped {
                self.escaped = false;
                self.counted += 1;
                continue;
            }
            if self.quoted && self.line_begun {
                self.counted += partial_json_repair_kernels::string_stop(&text[self.counted..]);
                // Only what is asked of it: no text that goes on ends in one of these.
                self.before = b'"';
                match text.get(self.counted) {
                    None => break,
                    Some(b'"') => self.quoted = false,
                    Some(b'\\') => self.escaped = true,
                    Some(b'\n') => (self.line_begun, self.broken) = (false, true),
                    Some(_) => {}
                }
                self.counted += 1;
                continue;
            }
            self.counted += 1;
            due |= core::mem::take(&mut self.closed);
            if matches!(byte, b' ' | b'\t' | b'\r' | b'\n') {
                self.line_begun &= byte != b'\n';
                self.broken |= byte == b'\n';
                continue;
            }
            // The next record starts its own line, whatever the last one left open.
            let begins = !core::mem::replace(&mut self.line_begun, true);
            let bracket = matches!(byte, b'{' | b'[');
            let settles = core::mem::replace(&mut self.pending, true) || !bracket;
            let before = core::mem::replace(&mut self.before, byte);
            let settles = settles
                && !(bracket && self.depth > 0 && !self.quoted && goes_on(before, self.lists));
            due |= begins && settles && (bracket || byte == b'`');
            if self.quoted {
                match byte {
                    b'"' => self.quoted = false,
                    b'\\' => self.escaped = true,
                    _ => {}
                }
                continue;
            }
            due |= settles && self.depth == 0 && (begins || self.asked);
            self.asked &= self.depth > 0;
            match byte {
                b'"' => self.quoted = true,
                b'{' | b'[' => {
                    self.nested &= self.depth > 0 || self.deepest == 0;
                    self.depth += 1;
                    self.deepest |= self.depth;
                    self.lists = self.lists << 1 | u64::from(byte == b'[');
                }
                b'}' | b']' => {
                    self.nested &= self.depth > 0 && (self.lists & 1 != 0) == (byte == b']');
                    self.lists >>= 1;
                    self.depth = self.depth.saturating_sub(1);
                    self.closed = self.depth == 0;
                }
                _ => {}
            }
        }
        due
    }
}

/// Up to the layout behind the word `text` starts with.
fn word_len(text: &[u8]) -> usize {
    let ends = text.iter().position(u8::is_ascii_whitespace);
    ends.unwrap_or(text.len())
}

/// Whether `text` starts with a negative number or a literal; `None`: what tells has yet to arrive.
fn is_bare_value(text: &[u8]) -> Option<bool> {
    if text[0] == b'-' {
        return text.get(1).map(u8::is_ascii_digit);
    }
    let (word, behind) = text.split_at(word_len(text));
    let arrived = !behind.is_empty();
    let is = |literal: &&[u8]| *literal == word || !arrived && literal.starts_with(word);
    let fits = [&b"true"[..], b"false", b"null"].iter().any(is);
    if fits && !arrived { None } else { Some(fits) }
}

/// A record that arrives between two values, as long as nothing about it is in doubt: the brackets it
/// opened and whether a string is open say where it ends, and its text then goes to the reader of
/// whole input. [`Outline`] finds the end of damaged values too, which costs a short record several
/// times what reading it does. In doubt that one counts from the record's first byte, so nothing here
/// has to be handed over to it.
///
/// `7`, `"s"`, `[1]` and `{}` may as well be words of a sentence. One with its line to itself is data once
/// a value begins the next line, as `yy::read_lines` has it, and stands here until that arrives.
struct CleanRecord {
    /// Nothing is in doubt.
    stands: bool,
    /// Where it starts, what parts it from the last value included.
    from: usize,
    /// Its first byte, once that arrived.
    start: usize,
    /// Where it ended, when it waits for the one that tells it is data; else zero.
    ended: usize,
    /// A comma right behind the last value parts it from the next.
    parts: bool,
    /// Where the block starts that is looked at next. Each look takes the last one again, as far as it
    /// arrived, so nothing is kept of a place inside a block.
    seen: usize,
    /// The brackets open there, the innermost lowest and a list as one, below a bit that is always set.
    /// Within a string or number that is no part of one: [`Self::BARE`].
    open: u64,
    strings: Carry,
    /// Something other than layout stands on its last line.
    line_begun: bool,
    /// It ends with its line only: behind it a comma would make it the first item of a list.
    lined: bool,
    /// It is damaged as one before it was, as far as it arrived (`StreamValues::follows`).
    follows: bool,
}

/// How the records a [`CleanRecord`] finds are read.
#[derive(Clone, Copy, PartialEq)]
enum Records {
    Alone,
    /// Those of a feed at once.
    Together,
    /// So, and one that is damaged as one before it was is read as that one was.
    Following,
}

impl Records {
    fn of(parser: &AzaJsonParser, values: &StreamValues) -> Self {
        if !(Run::serves(parser) && values.takes_lines()) {
            Self::Alone
        } else if values.knows_damage() {
            Self::Following
        } else {
            Self::Together
        }
    }
}

/// What a [`CleanRecord`] came to.
#[derive(PartialEq)]
enum Record {
    GoesOn,
    /// It ends before this place in the held text, and nothing else stands on its line.
    Whole(usize),
    /// So does this one, and what follows tells that it is data.
    Told(usize),
    Doubtful,
}

impl CleanRecord {
    const BETWEEN: u64 = 1;
    const BARE: u64 = 0;
    /// How long it may grow. [`Outline`] counts long text faster.
    const MOST: usize = 1 << 8;

    /// In front of the first value or behind one that ended before `from`; `line_begun`: on the same
    /// line, where no other record may begin.
    const fn at(from: usize, line_begun: bool) -> Self {
        Self {
            stands: true,
            from,
            start: from,
            ended: 0,
            parts: false,
            seen: from,
            open: Self::BETWEEN,
            strings: Carry::CLEAN,
            line_begun,
            lined: false,
            follows: false,
        }
    }

    /// Behind a value that ended before `end`, of which the next one `told` that it is data.
    const fn behind(end: usize, told: bool) -> Self {
        Self {
            parts: !told,
            ..Self::at(end, true)
        }
    }

    /// Whether what arrives next belongs to no record that began.
    const fn is_between(&self) -> bool {
        self.open == Self::BETWEEN
    }

    /// Whether nothing but layout is held behind the last value.
    const fn is_empty(&self) -> bool {
        self.is_between() && self.ended == 0 && (self.parts || self.start == self.from)
    }

    /// Steps over what stands between two values; `None`: a value begins at `start`.
    fn begin(&mut self, text: &[u8]) -> Option<Record> {
        let mut at = self.seen;
        if self.parts && text.get(at) == Some(&b',') {
            at += 1;
            (self.start, self.parts, self.line_begun) = (at, false, false);
        }
        while text.get(at).is_some_and(u8::is_ascii_whitespace) {
            self.line_begun &= text[at] != b'\n';
            self.parts = false;
            at += 1;
        }
        self.seen = at;
        let &byte = match text.get(at) {
            None => return Some(Record::GoesOn),
            // Two values on one line may be a list without brackets.
            Some(_) if self.line_begun => return Some(Record::Doubtful),
            Some(byte) => byte,
        };
        let begins = matches!(byte, b'{' | b'[' | b'"' | b'0'..=b'9');
        if self.ended > 0 {
            let tells = if begins {
                Some(true)
            } else {
                is_bare_value(&text[at..])
            };
            return Some(match tells {
                Some(true) => Record::Told(self.ended),
                Some(false) => Record::Doubtful,
                None => Record::GoesOn,
            });
        }
        self.start = at;
        // All else is prose, or words that recovery tells from it.
        (!begins && is_bare_value(&text[at..]) == Some(false)).then_some(Record::Doubtful)
    }

    /// It ended before `end`, and only the next value can tell that it is data.
    const fn wait(&mut self, end: usize) {
        (self.ended, self.open, self.seen, self.line_begun) = (end, Self::BETWEEN, end, true);
    }

    /// Looks for the end of a string or number. `None`: it waits.
    fn look_bare(&mut self, text: &[u8], most: usize) -> Option<Record> {
        let end = if text[self.start] == b'"' {
            loop {
                let new = text.get(self.seen..).unwrap_or_default();
                let stops = |b: &u8| matches!(b, b'"' | b'\\' | b'\n');
                self.seen += new.iter().position(stops).unwrap_or(new.len());
                match text.get(self.seen) {
                    Some(b'"') => break self.seen + 1,
                    Some(b'\\') if self.seen + 1 < text.len() => self.seen += 2,
                    Some(b'\n') => return Some(Record::Doubtful),
                    Some(_) => return Some(Record::GoesOn),
                    // One that lost its quote may be prose around a value, which ends here.
                    None if matches!(text.trim_ascii_end().last(), Some(b'}' | b']')) => {
                        return Some(Record::Doubtful);
                    }
                    None => return Some(Record::GoesOn),
                }
            }
        } else if text[self.start].is_ascii_alphabetic() {
            match is_bare_value(&text[self.start..]) {
                None => return Some(Record::GoesOn),
                Some(false) => return Some(Record::Doubtful),
                Some(true) => self.start + word_len(&text[self.start..]),
            }
        } else {
            let digits = |b: &u8| matches!(b, b'0'..=b'9' | b'.' | b'-' | b'+' | b'e' | b'E');
            let ends = text[self.seen..].iter().position(|b| !digits(b));
            let Some(ends) = ends else {
                self.seen = text.len();
                return Some(Record::GoesOn);
            };
            self.seen + ends
        };
        if end - self.start > most {
            return Some(Record::Doubtful);
        }
        self.wait(end);
        None
    }

    /// What a list or object that ended before `end` came to. `None`: it waits.
    fn close(&mut self, text: &[u8], end: usize) -> Option<Record> {
        // With a member, a string or a second item it is data wherever it stands.
        let sure = text[self.start..end]
            .iter()
            .any(|b| matches!(b, b':' | b',' | b'"'));
        let layout = |b: &&u8| matches!(b, b' ' | b'\t' | b'\r');
        match text[end..].iter().find(|b| !layout(b)) {
            Some(b'\n') if sure => Some(Record::Whole(end)),
            None if sure && !self.lined => Some(Record::Whole(end)),
            None | Some(b'\n') => {
                self.wait(end);
                None
            }
            Some(b',') if sure && text[end] == b',' && !self.lined => {
                let next = text[end + 1..].trim_ascii_start().first();
                let parted = matches!(next, None | Some(b'{' | b'['));
                Some(if parted {
                    Record::Whole(end)
                } else {
                    Record::Doubtful
                })
            }
            Some(_) => Some(Record::Doubtful),
        }
    }

    /// Looks at what arrived. `bare`: how long a number may be; `None`: only what is data wherever it
    /// stands is taken.
    #[inline(never)]
    fn look(&mut self, text: &[u8], bare: Option<usize>) -> Record {
        if text.len() - self.from > Self::MOST {
            return Record::Doubtful;
        }
        loop {
            let found = if self.is_between() {
                match self.begin(text) {
                    Some(found) => Some(found),
                    None if matches!(text[self.start], b'{' | b'[') => self.look_within(text),
                    None => {
                        (self.open, self.line_begun) = (Self::BARE, true);
                        self.seen += 1;
                        None
                    }
                }
            } else if self.open == Self::BARE {
                match bare {
                    Some(most) => self.look_bare(text, most),
                    None => Some(Record::Doubtful),
                }
            } else {
                self.look_within(text)
            };
            match found {
                Some(found) => return found,
                None if self.ended > 0 && bare.is_none() => return Record::Doubtful,
                None => {}
            }
        }
    }

    /// Looks for the end of a list or object. `None`: it ended and waits.
    fn look_within(&mut self, text: &[u8]) -> Option<Record> {
        if self.is_between() {
            let (at, byte) = (self.start, text[self.start]);
            self.open = Self::BETWEEN << 1 | u64::from(byte == b'[');
            self.seen = at + 1;
            if !text[self.seen..]
                .iter()
                .any(|b| matches!(b, b'}' | b']' | ..b' '))
            {
                self.line_begun = true;
                return Some(Record::GoesOn);
            }
        }
        loop {
            let new = &text[self.seen..];
            let mut block = [b' '; 64];
            // What is no whole block yet is looked at with the bytes before it, which are then shifted
            // out: that takes no copy.
            let (bytes, before) = match (new.first_chunk(), text.last_chunk()) {
                (Some(whole), _) => (whole, 0),
                (None, Some(last)) => (last, 64 - new.len()),
                (None, None) => {
                    block[..new.len()].copy_from_slice(new);
                    (&block, 0)
                }
            };
            let arrived = new.len() >= 64;
            let kept = |of: u64| of.checked_shr(before as u32).unwrap_or(0);
            let found = partial_json_repair_kernels::nesting(bytes);
            let mut strings = self.strings;
            let backslash = kept(found.backslash);
            let (_, _, inside) = strings.strings(kept(found.quote), backslash);
            let opens = kept(found.opens);
            // No JSON, or a line break in a string that may have lost its quote.
            if backslash & !inside | kept(found.breaks) & inside != 0 {
                return Some(Record::Doubtful);
            }
            let mut open = self.open;
            let mut brackets = (opens | kept(found.closes)) & !inside;
            while brackets != 0 {
                let at = brackets.trailing_zeros() as usize;
                brackets &= brackets - 1;
                let (byte, end) = (new[at], self.seen + at + 1);
                let list = u64::from(byte & 0x20 == 0);
                if opens >> at & 1 != 0 {
                    if open.leading_zeros() == 0 || begins_line(&text[self.start..end], open) {
                        return Some(Record::Doubtful);
                    }
                    open = open << 1 | list;
                    continue;
                }
                if open & 1 != list {
                    return Some(Record::Doubtful);
                }
                open >>= 1;
                if open == Self::BETWEEN {
                    return self.close(text, end);
                }
            }
            if arrived {
                (self.seen, self.open, self.strings) = (self.seen + 64, open, strings);
                continue;
            }
            // The blanks behind what arrived stand in the string it ends in.
            let quoted = strings.inside_string();
            self.line_begun = quoted || ends_in_line(text, true);
            // A lost quote, or one that is text between apostrophes, has the end of the record count as
            // text of a string.
            let lost = quoted && matches!(text.trim_ascii_end().last(), Some(b'}' | b']'));
            return Some(if lost {
                Record::Doubtful
            } else {
                Record::GoesOn
            });
        }
    }
}

/// Whether the brackets that were counted in `records` are all there are: one in a comment or behind a
/// quote of another kind is text.
#[cfg(feature = "select")]
fn brackets_are_told(records: &[u8]) -> bool {
    let holds_text = |b: &u8| matches!(b, b'"' | b'\'' | b'`' | b'/' | b'#' | 0x80..);
    crate::chars::strings_stand_apart(records, b"\"", holds_text)
}

/// Whether the bracket `text` ends with begins a line where no value of the innermost of the `open`
/// ones is due, so that it may begin the next record.
fn begins_line(text: &[u8], open: u64) -> bool {
    let before = &text[..text.len() - 1];
    let earlier = before.trim_ascii_end();
    before[earlier.len()..].contains(&b'\n') && !goes_on(*earlier.last().unwrap_or(&0), open)
}

/// Whether `text` holds a value that ends on a line behind which the next one begins.
#[cfg(feature = "select")]
fn holds_records(text: &[u8]) -> bool {
    let ends = |to: usize| matches!(text[..to].trim_ascii_end().last(), Some(b'}' | b']'));
    if text.last() == Some(&b'\n') && ends(text.len()) {
        return true;
    }
    [b"\n{", b"\n["].iter().any(|next| {
        let mut at = 0;
        loop {
            at += partial_json_repair_kernels::find(&text[at..], *next);
            if at >= text.len() {
                return false;
            }
            if ends(at) {
                return true;
            }
            at += 1;
        }
    })
}

/// The keys whose values a caller gets in parts. No reading holds such a key unless its bytes or an
/// escape arrived, so until then a feed costs the search for them and not a read of the text: a
/// read per token was seven times a plain stream where nothing is selected. A missed key would
/// delay its value and never lose it, since the text is still read whole.
#[cfg(feature = "select")]
struct AwaitedKeys {
    keys: Box<[Box<[u8]>]>,
    /// Plain text goes on in an open fragment without a read (`StreamValues::flow`): no setting asks
    /// more of it than its bytes.
    flows: bool,
    /// A value that holds none of them may go by unread, as a [`CleanRecord`]: no setting asks more of it.
    passes: bool,
    searched: usize,
    /// How long the text was that was last searched.
    known: usize,
    /// One arrived, and the text up to here is not read for good yet.
    met: Option<usize>,
    /// A bit for each time in a row that records were asked for a key and held one. A log often has it in
    /// all of them, and there the next ones are read `unasked`.
    hits: u8,
    unasked: u8,
}

/// The string being handed out while a token of plain text leaves as it arrives, as nearly every one
/// of a reply does. All that such a token needs stands here, so it is taken in without the read being
/// asked, which learns of it from [`HeldText::settle`].
#[cfg(feature = "select")]
#[derive(Default)]
struct Given {
    /// Before this place in the stream's text; zero: the read has to be asked first.
    before: usize,
    id: usize,
    /// Up to where in the held text it left. Only what may stand before its end waits behind.
    to: usize,
    /// How much longer the source of what left since the read was asked is than its text.
    longer: usize,
    /// The text of the last piece that spelled an escape.
    spelled: alloc::vec::Vec<u8>,
}

#[cfg(feature = "select")]
impl Given {
    /// The piece that may leave now that plain text arrived. `None`: only the read can tell.
    #[inline]
    fn go_on(&mut self, held: &[u8]) -> Option<crate::yy::recover::Flowed> {
        let new = held.get(self.to..)?.iter().rev();
        let waits = new.take(LOOK_BACK + 1);
        let waits = waits
            .take_while(|&&b| crate::yy::recover::may_precede_end(b))
            .count();
        if waits > LOOK_BACK {
            return None;
        }
        let from = core::mem::replace(&mut self.to, held.len() - waits);
        Some(crate::yy::recover::Flowed::plain(self.id, from..self.to))
    }

    /// [`Self::go_on`] by a token of an undamaged string that holds an escape, a bracket or an
    /// apostrophe. `None`: the string may end in it, or what stands there is no JSON.
    #[inline(never)]
    fn spell_on(&mut self, held: &[u8]) -> Option<crate::yy::recover::Flowed> {
        use crate::yy::recover::Flowed;
        let new = held.get(self.to..)?;
        let spelled = &mut self.spelled;
        spelled.clear();
        // Up to where it is read, and where the last escape ends.
        let (mut at, mut escaped) = (0, 0);
        loop {
            let run = partial_json_repair_kernels::string_stop(&new[at..]);
            spelled.extend_from_slice(&new[at..at + run]);
            at += run;
            match new.get(at) {
                None => break,
                Some(b'\\') => {
                    // Where its other half has yet to arrive the next token is no mere text either.
                    let letter = *new.get(at + 1)?;
                    spelled.push(crate::escapes::simple_escape(letter)?.get());
                    at += 2;
                    escaped = at;
                }
                Some(b'\'') => {
                    spelled.push(b'\'');
                    at += 1;
                }
                Some(_) => return None,
            }
        }
        let calm = |b: &&u8| crate::yy::recover::may_precede_end(**b);
        let waits = new[escaped..at].iter().rev().take_while(calm).count();
        // An apostrophe in front of what may follow a value may be the quote that ends it.
        if waits > LOOK_BACK || new[escaped..at - waits].last() == Some(&b'\'') {
            return None;
        }
        spelled.truncate(spelled.len() - waits);
        let to = self.to + at - waits;
        let piece = core::mem::replace(&mut self.to, to)..to;
        self.longer += piece.len() - spelled.len();
        Some(if escaped > 0 {
            Flowed::spelled(self.id, piece)
        } else {
            Flowed::plain(self.id, piece)
        })
    }
}

#[cfg(feature = "select")]
impl AwaitedKeys {
    fn of(
        selection: &crate::selector::Selection<'static>,
        options: &AzaJsonParser,
    ) -> Option<Self> {
        #[cfg(test)]
        if tests::READS_EVERY_FEED.with(core::cell::Cell::get) {
            return None;
        }
        // Whether a root gives anything is known only at its end where it needs a key.
        let keys = selection
            .last_keys()
            .filter(|_| options.required_keys.is_empty())?;
        // A malformed byte reads as the character that stands for it.
        let plain = |key: &&[u8]| {
            !key.is_empty()
                && !key.iter().any(|&b| b < 0x20)
                && !key.iter().any(|&b| matches!(b, b'"' | b'/' | b'\\'))
                && !key.contains(&(partial_json_repair_kernels::MALFORMED_CHAR as u8))
        };
        #[cfg(feature = "safe-text")]
        let cleans = options.safe_text;
        #[cfg(not(feature = "safe-text"))]
        let cleans = false;
        let defaults = &crate::options::DEFAULTS;
        keys.iter().all(plain).then(|| Self {
            keys: keys.into_iter().map(Box::from).collect(),
            flows: !cleans
                && !options.diagnostics.reporting()
                && !options.counts_malformed()
                && options.max_scalar == defaults.max_scalar
                && options.max_buffer == defaults.max_buffer,
            passes: !options.stops_at_errors()
                && crate::get::raw_limit(options)
                    .is_some_and(|most| most.get() >= CleanRecord::MOST),
            searched: 0,
            known: 0,
            met: None,
            hits: 0,
            unasked: 0,
        })
    }

    /// Whether a part may begin or go on in `text`.
    fn arrive(&mut self, text: &[u8]) -> bool {
        if self.known == text.len() {
            return self.met.is_some();
        }
        self.known = text.len();
        // Where an escape begins whose rest has yet to arrive.
        let mut begun = text.len();
        let found = self.keys.iter().any(|key| {
            let mut at = self.searched.saturating_sub(key.len() - 1);
            // The first byte may be the second of a pair.
            let run = text[..at].iter().rev().take_while(|&&b| b == b'\\');
            at += run.count() % 2;
            loop {
                let rest = text.get(at..).unwrap_or_default();
                let found = partial_json_repair_kernels::label_or_backslash(rest, key);
                match rest.get(found..) {
                    None | Some([]) => break false,
                    // Escapes that spell what no key here holds.
                    Some(
                        [
                            b'\\',
                            b'\\' | b'"' | b'/' | b'b' | b'f' | b'n' | b'r' | b't',
                            ..,
                        ],
                    ) => at += found + 2,
                    // No key here holds a character of another script.
                    Some([b'\\', b'u', digits @ ..])
                        if digits.len() >= 4
                            && key.is_ascii()
                            && digits[..4].iter().all(u8::is_ascii_hexdigit)
                            && !matches!(digits, [b'0', b'0', b'0'..=b'7', ..]) =>
                    {
                        at += found + 6;
                        // Text of another script is one such escape after the other, and starting the
                        // search again for each cost more than the rest of the feed.
                        while let Some(
                            [
                                b'\\',
                                b'u',
                                a @ (b'1'..=b'9' | b'a'..=b'f' | b'A'..=b'F'),
                                b,
                                c,
                                d,
                                ..,
                            ],
                        ) = text.get(at..)
                            && [a, b, c, d].iter().all(|digit| digit.is_ascii_hexdigit())
                        {
                            at += 6;
                        }
                    }
                    Some([b'\\', b'u', digits @ ..])
                        if digits.len() < 4 && digits.iter().all(u8::is_ascii_hexdigit) =>
                    {
                        begun = begun.min(at + found);
                        break false;
                    }
                    // The rest of the escape arrives with the next text.
                    Some([b'\\']) => break false,
                    Some(_) => break true,
                }
            }
        });
        self.searched = begun.min(text.len() - usize::from(text.ends_with(b"\\")));
        if found {
            self.met = Some(text.len());
        }
        self.met.is_some()
    }
}

/// Has a stream hand out what `selected` picks from each value when the value ends.
#[cfg(feature = "select")]
pub(super) fn hold_selected(stream: &mut ValueStream, selected: &AzaJsonSelectedParser) {
    stream.hold();
    if let Some(held) = &mut stream.held {
        held.outline.nested = true;
        held.selects = Some(&SELECTS);
        // Those ask more of a value than the reader of a short clean one tells.
        let parser = &stream.parser;
        if !(parser.locations || parser.diagnostics.reporting()) && parser.skips_nothing() {
            held.passes = parser.max_buffer.get().min(parser.unpressed());
            held.wanted = AwaitedKeys::of(&selected.selection, parser)
                .filter(|keys| keys.passes)
                .map(Box::new);
        }
        if parser.max_retained != core::num::NonZeroUsize::MAX {
            // Only what is selected counts, so nothing else is kept up to the end of a value that may
            // meet the limit ([`HeldText::unpressed`]).
            let picking = crate::yy::recover::Picking::new(
                selected.selection.clone(),
                parser.skip_paths(),
                crate::yy::recover::Delivery::Values,
                parser,
            );
            if let Some(picking) = picking {
                held.values.pick(picking.with_roots());
            }
        }
        held.selected = Some(Box::new(crate::parse::MatchLookup::new(selected.clone())));
    }
}

#[cfg(test)]
std::thread_local!(static LINE_BYTES: core::cell::Cell<usize> = const { core::cell::Cell::new(0) });

/// Horizontal layout alone leaves the previous line state unchanged.
fn ends_in_line(text: &[u8], begun: bool) -> bool {
    let layout = |b: &&u8| matches!(b, b' ' | b'\t' | b'\r');
    text.iter()
        .rev()
        .find(|b| {
            #[cfg(test)]
            LINE_BYTES.with(|n| n.set(n.get() + 1));
            !layout(b)
        })
        .map_or(begun, |&byte| byte != b'\n')
}

/// Where the held text ends, by its quotes and brackets alone.
#[cfg(feature = "select")]
#[derive(Clone, Copy, Default)]
struct Stands {
    quoted: bool,
    /// Behind a backslash in that string.
    escaped: bool,
    /// How many containers are open.
    depth: usize,
}

#[cfg(feature = "select")]
impl Stands {
    /// The same behind `new`. `None`: the root ends in it.
    fn behind(mut self, new: &[u8]) -> Option<Self> {
        for byte in new {
            match byte {
                _ if self.escaped => self.escaped = false,
                b'"' => self.quoted = !self.quoted,
                b'\\' => self.escaped = self.quoted,
                b'{' | b'[' if !self.quoted => self.depth += 1,
                b'}' | b']' if !self.quoted => {
                    self.depth = self.depth.checked_sub(1).filter(|&depth| depth > 0)?;
                }
                _ => {}
            }
        }
        Some(self)
    }
}

/// Whether `text`, all of it in one string and `escaped` at its start, ends in the backslash of an escape.
#[cfg(feature = "select")]
fn escapes_next(text: &[u8], escaped: bool) -> bool {
    let run = text.iter().rev().take_while(|&&b| b == b'\\').count();
    (run + usize::from(escaped && run == text.len())) % 2 == 1
}

/// Whether `chunk` looks like one whole value, which another reader takes without holding it.
fn is_whole(chunk: AzaJsonChunk<'_>) -> bool {
    let bytes = match chunk {
        AzaJsonChunk::Text(text) => text.as_bytes(),
        AzaJsonChunk::Bytes(bytes) => bytes,
        AzaJsonChunk::Utf16(_) => return false,
    };
    matches!(bytes.first(), Some(b'{' | b'['))
        && matches!(bytes.trim_ascii_end().last(), Some(b'}' | b']'))
}

impl HeldText {
    pub(super) fn new(parser: &AzaJsonParser) -> Box<Self> {
        let values = StreamValues::new(parser);
        Box::new(Self {
            passes: if parser.diagnostics.reporting() || parser.names_values() {
                0
            } else {
                parser.max_buffer.get().min(parser.unpressed())
            },
            buffer: Buffer::default(),
            records: Records::of(parser, &values),
            values,
            outline: Outline::default(),
            record: CleanRecord {
                stands: false,
                ..CleanRecord::at(0, false)
            },
            queued: VecDeque::new(),
            run: Run::default(),
            parts: false,
            #[cfg(feature = "select")]
            awaited: None,
            #[cfg(feature = "select")]
            wanted: None,
            #[cfg(feature = "select")]
            selected: None,
            #[cfg(feature = "select")]
            selects: None,
            #[cfg(feature = "select")]
            given: Given::default(),
            #[cfg(feature = "select")]
            stands: None,
            #[cfg(feature = "select")]
            unread: false,
            #[cfg(feature = "select")]
            undamaged: None,
            spent: 0,
            looked: 0,
            due: false,
            reading: false,
            shown: false,
            text_at: 0,
            long_text: false,
            brackets_rest: false,
            met: false,
            ended: false,
            calm_to: 0,
            tried: usize::MAX,
            closers: 0,
            grows: false,
            unseen: Seen::UNKNOWN,
            line_begun: false,
            eager: parser.stops_at_errors(),
            closely: parser.filters_text() || !parser.cut_suffix.is_empty(),
            hides: !parser.skips_nothing() || parser.acts_on_keys(),
            over: false,
        })
    }

    /// Hands out each object and list at its closer (`Roots::apart`).
    pub(super) fn keep_apart(&mut self) {
        self.values.apart = true;
    }

    /// The caller asks for views, which show the open value whole.
    #[cfg(feature = "select")]
    pub(super) fn keep_all(&mut self) {
        // It keeps nothing of what it read.
        self.undamaged = None;
        self.values.keep_picked();
    }

    /// Whether [`UndamagedParts`] may read the values that are selected of what arrives.
    #[cfg(feature = "select")]
    #[inline]
    pub(super) fn picks_undamaged(&self) -> bool {
        let parts = self.undamaged.as_deref();
        parts.is_some_and(UndamagedParts::gives_values)
    }

    /// Whether a limit the caller stops at was met, so nothing after it is read.
    pub(super) fn stopped(&self) -> bool {
        self.over || !self.ended && self.none_waits() && self.values.stopped()
    }

    /// What the held text cost its caller, who has no more use for the text.
    #[cfg(feature = "report")]
    pub(super) fn into_metrics(mut self) -> Option<Box<crate::AzaJsonBufferMetrics>> {
        self.buffer.clear();
        self.buffer.take_metrics()
    }

    #[cfg(test)]
    pub(super) fn held_bytes(&self) -> usize {
        self.buffer.bytes().len()
    }

    #[cfg(test)]
    pub(super) fn chunk_records(&self) -> usize {
        self.buffer.chunk_records()
    }

    /// The value last looked at ([`look`]).
    pub(super) fn arrived(&self) -> Option<&Arrived> {
        self.values.arrived.as_ref()
    }

    /// How much text arrived.
    pub(super) fn received(&self) -> usize {
        self.buffer.received().max(self.text_at)
    }

    /// How much of the text went to the open string alone ([`Self::text_at`]).
    fn owed(&self) -> usize {
        self.text_at.saturating_sub(self.buffer.received())
    }

    /// Whether the last view has shown all there is, and all that came since went into its open string.
    #[inline(always)]
    pub(super) fn takes_text(&self) -> bool {
        self.text_at > 0
    }

    /// See [`StreamValues::news`].
    pub(super) fn news(&mut self) -> Option<(&crate::yy::SharedDoc, super::News<'_>)> {
        self.values.news()
    }

    /// See [`StreamValues::has_grown`].
    pub(super) fn has_grown(&self) -> bool {
        self.values.has_grown()
    }

    /// The string it stands in, all of whose text is read: what a view tells of its end holds as long
    /// as it stays there.
    pub(super) fn in_string(&self) -> Option<usize> {
        self.values.in_string()
    }

    /// See [`StreamValues::completion`].
    pub(super) fn completion(&self) -> Option<crate::AzaJsonCompletion> {
        self.values.completion(self.buffer.bytes())
    }

    /// The failure that already stands against it.
    pub(super) fn standing(&self) -> Option<&crate::AzaJsonParseFailure<'static, ()>> {
        self.arrived()?.standing.as_ref()
    }

    #[cfg(feature = "report")]
    pub(super) fn buffer(&self) -> &Buffer {
        &self.buffer
    }

    /// Reads records, one to a line, from blocks that are no caller's chunks.
    #[cfg(all(feature = "serde", feature = "std"))]
    pub(super) fn hold_records(&mut self) {
        self.buffer = Buffer::contiguous(crate::AzaJsonUnit::Byte);
        self.values.hold_records();
    }

    #[cfg(feature = "report")]
    pub(super) fn buffer_mut(&mut self) -> &mut Buffer {
        self.settle();
        &mut self.buffer
    }

    /// Takes in a short whole chunk, and looks at it only where it can decide something, as few tokens
    /// of a model's reply do. `false`: nothing was appended, and [`feed`] has to. [`Self::push_text`]
    /// was asked first, or [`Self::takes_text`] is false.
    #[inline]
    pub(super) fn push_open(&mut self, parser: &AzaJsonParser, chunk: AzaJsonChunk<'_>) -> bool {
        debug_assert!(!self.takes_text());
        // An empty chunk replaces the record of the one before it.
        let most = if self.grows {
            TEXT_GROWS_MOST
        } else {
            QUIET_MOST
        };
        if chunk.is_empty() || chunk.len() > most {
            return false;
        }
        // Between values and where a line begins every byte may decide.
        let record = &self.record;
        let watched = record.stands && (record.is_between() || !record.line_begun);
        if watched && record.is_empty() && is_whole(chunk) {
            return false;
        }
        let Some(seen) = self.buffer.push_open(chunk, self.calm_to) else {
            return self.push_units(parser, chunk);
        };
        self.look_in(parser, chunk, chunk.len(), seen, watched);
        true
    }

    /// [`Self::push_open`] for a chunk of UTF-16, which is held as the text it spells.
    #[inline(never)]
    fn push_units(&mut self, parser: &AzaJsonParser, chunk: AzaJsonChunk<'_>) -> bool {
        let watched = self.record.stands && (self.record.is_between() || !self.record.line_begun);
        let pushed = self.buffer.push_units::<QUIET_MOST>(chunk, self.calm_to);
        if let Some((seen, len)) = pushed {
            self.look_in(parser, chunk, len, seen, watched);
        }
        pushed.is_some()
    }

    /// Looks at `chunk`, now the last `len` bytes of the held text, where it can decide something.
    /// `watched`: every byte may.
    #[inline(always)]
    fn look_in(
        &mut self,
        parser: &AzaJsonParser,
        chunk: AzaJsonChunk<'_>,
        len: usize,
        seen: Seen,
        watched: bool,
    ) {
        self.shown = false;
        self.unseen |= seen;
        if self.grows {
            // Brackets in a string close nothing, and code in a reply holds one in most tokens.
            let looks = seen.breaks()
                || !self.line_begun
                || seen.closes() && (self.unseen.quotes() || self.values.in_string().is_none());
            // Mere text of an open string holds no error, and ends nothing.
            let harmless = seen.is_text()
                && (seen.is_ascii() || self.buffer.holds_text())
                && self.values.in_string().is_some();
            if self.eager && !harmless || looks && self.may_end(chunk, len, seen) {
                self.grow(parser);
            }
        } else if self.brackets_rest && !seen.quotes() && !seen.breaks() {
            // Code in a reply holds a bracket in most tokens.
        } else if watched || seen.decides() || self.parts && !seen.is_quoted_text() {
            // A quote ends the value of no caller, but the string an awaited key may stand behind.
            self.brackets_rest = false;
            if self.record.stands {
                self.read_records(parser, len);
            } else {
                self.look_at_all();
                self.decide(parser);
            }
        } else if seen.quotes() {
            self.brackets_rest = false;
        }
    }

    /// Whether the value that grows may end in `chunk`, or a bracket in it begin the next one: any other
    /// text waits, so that many tokens are read at once.
    fn may_end(&mut self, chunk: AzaJsonChunk<'_>, len: usize, seen: Seen) -> bool {
        let bytes = match chunk {
            AzaJsonChunk::Text(text) => text.as_bytes(),
            AzaJsonChunk::Bytes(bytes) => bytes,
            AzaJsonChunk::Utf16(_) => {
                let held = self.buffer.bytes();
                &held[held.len() - len..]
            }
        };
        if bytes.len() > QUIET_MOST {
            return true;
        }
        if seen.breaks() || !self.line_begun {
            for &byte in bytes {
                match byte {
                    b'\n' => self.line_begun = false,
                    b' ' | b'\t' | b'\r' => {}
                    b'{' | b'[' if !self.line_begun => return true,
                    _ => self.line_begun = true,
                }
            }
        }
        if !seen.closes() {
            return false;
        }
        // A whole quiet chunk fits in a byte. Count only when one closer
        // cannot settle it, keeping a batch of short feeds for a single read.
        if self.closers <= 1 {
            return true;
        }
        const { assert!(QUIET_MOST <= u8::MAX as usize) };
        let closers: u8 = bytes
            .iter()
            .map(|&b| u8::from(matches!(b, b'}' | b']')))
            .sum();
        self.closers = self.closers.saturating_sub(usize::from(closers));
        self.closers == 0
    }

    /// Whether the text behind the values that were read may be a [`CleanRecord`]: no setting asks more
    /// of a value, and the caller gets it whole and at its closer.
    fn takes_records(&self) -> bool {
        self.passes > 0
            && self.values.apart
            && !(self.eager || self.parts || self.ended)
            && self.buffer.takes_open()
    }

    /// Queues each record that ended in the last `new` bytes. In doubt all since the last one is looked
    /// at as any other text.
    fn read_records(&mut self, parser: &AzaJsonParser, new: usize) {
        let queued = self.queued.len();
        // A filter of roots judges such a value on its own, and where it stands is told in the chunks
        // that had arrived when it ended.
        let waits = !parser.filters_roots() && !parser.locations;
        let bare = waits.then_some(parser.max_scalar.get());
        // Those of a feed are read together, once the last of them is found.
        let mut found = None;
        let records = self.records;
        let clean = loop {
            let looked = if records == Records::Following {
                self.look_for_precedent(bare)
            } else {
                self.record.look(self.buffer.bytes(), bare)
            };
            let (end, told) = match looked {
                Record::GoesOn => break true,
                Record::Whole(end) => (end, false),
                Record::Told(end) => (end, true),
                Record::Doubtful => break false,
            };
            let start = self.record.start;
            self.record = CleanRecord::behind(end, told);
            if records != Records::Alone {
                let (from, before) = found.map_or((start, 0), |(from, _, _, n)| (from, n));
                found = Some((from, end, told, before + 1));
            } else if !self.read_record(parser, (start, end, told)) {
                break false;
            }
        };
        let clean = found.is_none_or(|found| self.read_run(parser, found)) && clean;
        if !clean {
            self.look_at_all();
            // The reader that would have read those goes on behind them.
            self.due |= self.queued.len() > queued || !self.run.is_empty();
            let held = self.buffer.bytes();
            self.due |= self.outline.count(&held[..held.len() - new]);
            self.decide(parser);
        }
    }

    /// [`CleanRecord::look`] where one that is damaged as one before it was is taken too.
    #[inline(never)]
    fn look_for_precedent(&mut self, bare: Option<usize>) -> Record {
        use crate::yy::precedent::Fit;
        let looked = if self.record.follows {
            Record::Doubtful
        } else {
            self.record.look(self.buffer.bytes(), bare)
        };
        if !matches!(looked, Record::Whole(_) | Record::Doubtful) {
            return looked;
        }
        let (text, start) = (self.buffer.bytes(), self.record.start);
        let begun = self.record.follows || !self.record.is_between() || looked != Record::Doubtful;
        if !begun || !matches!(text.get(start), Some(b'{' | b'[')) {
            return looked;
        }
        let fit = self.values.follows(text, start);
        self.record.follows = fit != Fit::No;
        // Any byte of the next line may end it.
        self.record.line_begun &= !matches!(fit, Fit::Ended { .. });
        match fit {
            Fit::No => looked,
            Fit::Arriving | Fit::Ended { .. } => Record::GoesOn,
            Fit::Whole(end) => Record::Told(end),
        }
    }

    /// Has the run hand out the `n` records in `from..to`, of which some may be damaged as others were.
    /// `false`: one of them holds other damage, and it is the first that is left.
    fn read_run(
        &mut self,
        parser: &AzaJsonParser,
        (from, to, told, n): (usize, usize, bool, usize),
    ) -> bool {
        #[cfg(feature = "select")]
        if let Some(does) = self.selects
            && (does.passes_unwanted)(self, parser, (from, to, n))
        {
            return true;
        }
        if n == 1 && self.records != Records::Following {
            return self.read_record(parser, (from, to, told));
        }
        let held = self.buffer.source(false);
        let read = self
            .values
            .whole_lines(parser, &held, (from, to, told), &mut self.run);
        let Some((values, end)) = read else {
            return false;
        };
        #[cfg(feature = "select")]
        if let Some(selected) = &self.selected {
            let first = self.values.read_values();
            let read = core::iter::from_fn(|| self.run.next(parser));
            self.queued
                .extend(read.enumerate().map(|(nth, item)| Arrival {
                    matches: item.as_ref().map_or_else(
                        |_| Default::default(),
                        |success| selected.alone(first + nth, success.value.clone()),
                    ),
                    ..Arrival::whole(item)
                }));
        }
        self.pass_records(parser, end, values);
        values == n
    }

    /// Takes the `n` records in `from..to` for read, if none of them holds a key that a match ends in.
    #[cfg(feature = "select")]
    fn passes_unwanted(
        &mut self,
        parser: &AzaJsonParser,
        (from, to, n): (usize, usize, usize),
    ) -> bool {
        let held = &self.buffer.bytes()[..to];
        let unwanted = self.wanted.as_mut().is_some_and(|keys| {
            if keys.unasked > 0 {
                keys.unasked -= 1;
                return false;
            }
            (keys.searched, keys.known, keys.met) = (from, from, None);
            let wanted = keys.arrive(held);
            keys.hits = if wanted { keys.hits << 1 | 1 } else { 0 };
            keys.unasked = (keys.hits >> 1).min(7);
            !wanted && brackets_are_told(&held[from..])
        });
        if unwanted {
            self.queued.push_back(Self::nothing_left(parser, n));
            self.pass_records(parser, to, n);
        }
        unwanted
    }

    /// Goes on behind the last of `values` that were read, which ended before `end`.
    fn pass_records(&mut self, parser: &AzaJsonParser, end: usize, values: usize) {
        let held = self.buffer.bytes();
        let asked = held.last().is_none_or(u8::is_ascii_whitespace);
        self.values.pass(parser, end, false, values);
        self.go_on_behind(end, asked);
        self.release(parser, end);
        self.rest_for(parser.max_buffer.get().min(parser.unpressed()));
    }

    /// Queues the record that ended before `end`; `told`: it is data. `false`: it holds damage.
    fn read_record(
        &mut self,
        parser: &AzaJsonParser,
        (from, end, told): (usize, usize, bool),
    ) -> bool {
        let held = self.buffer.bytes();
        let Some(text) = partial_json_repair_kernels::utf8_text(&held[from..end]) else {
            return false;
        };
        let Some(mut success) = StreamValues::whole(parser, text, told) else {
            return false;
        };
        if let Some(span) = &mut success.span {
            let from = end - text.trim_ascii_start().len();
            **span = self.buffer.source(false).span(from, end);
        }
        #[cfg(feature = "select")]
        let matches = self
            .selected
            .as_ref()
            .map_or_else(Default::default, |selected| {
                selected.alone(self.values.read_values(), success.value.clone())
            });
        self.queued.push_back(Arrival {
            #[cfg(feature = "select")]
            matches,
            ..Arrival::whole(Ok(success))
        });
        self.pass_records(parser, end, 1);
        true
    }

    /// Whether each chunk is read as it comes: the caller stops at a limit, or so much is held that
    /// this one may hold more than the caller has kept.
    fn reads_at_once(&self, parser: &AzaJsonParser) -> bool {
        self.eager && !self.rests_between() || self.buffer.bytes().len() > parser.unpressed()
    }

    /// Whether no more than the usual layout is held behind the last value. It holds no error, and
    /// left unread it leaves the choice of reader to the value behind it.
    fn rests_between(&self) -> bool {
        let held = self.buffer.bytes();
        let behind = &held[self.values.progress().1.min(held.len())..];
        behind.len() <= SCANNED_BLANKS && behind.iter().all(u8::is_ascii_whitespace)
    }

    /// Text may only be appended until `most` bytes are held.
    fn rest_for(&mut self, most: usize) {
        let held = self.buffer.bytes().len();
        self.calm_to = if held < most {
            self.buffer.received().saturating_add(most - held)
        } else {
            0
        };
    }

    /// How many more held bytes may be read again.
    fn credit(&self) -> usize {
        (self.buffer.received() * REREADS + FIRST_CREDIT).wrapping_sub(self.spent)
    }

    /// Whether [`Outline::is_one_value`] is asked: by [`Self::passes_unmatched`] alone.
    const fn judges(&self) -> bool {
        #[cfg(feature = "select")]
        return self.selected.is_some();
        #[cfg(not(feature = "select"))]
        false
    }

    /// The outline of what stands behind a value that ended before `at`.
    fn go_on_behind(&mut self, at: usize, asked: bool) {
        self.looked = at;
        self.outline = Outline {
            counted: at,
            line_begun: true,
            asked,
            nested: self.judges(),
            ..Outline::default()
        };
    }

    /// [`Self::push_open`] of a chunk that only makes the string longer in which the shown value ends:
    /// it goes straight into the value, and the next view has nothing to do. Asked first, as nearly
    /// every token of a reply is one.
    #[inline(always)]
    pub(super) fn push_text(&mut self, chunk: AzaJsonChunk<'_>) -> bool {
        let at = self.text_at;
        if at == 0 {
            return false;
        }
        let (bytes, text) = match chunk {
            AzaJsonChunk::Text(text) => (text.as_bytes(), true),
            AzaJsonChunk::Bytes(bytes) => (bytes, false),
            AzaJsonChunk::Utf16(_) => return false,
        };
        let len = bytes.len();
        if len == 0
            || at + len >= self.calm_to
            || !self.buffer.takes_as_it_came(chunk)
            || len > QUIET_MOST && !self.long_text
        {
            return false;
        }
        match self.values.push_text(bytes, text) {
            Took::Nothing => return false,
            Took::Source(_) => {}
            Took::Decoded(_, grew) => return self.keep_source(chunk, grew),
        }
        self.buffer.owe(at, len);
        self.text_at = at + len;
        true
    }

    /// Has the held text take in `chunk`, whose escapes the open string holds read, `grew` bytes of it.
    #[inline(never)]
    fn keep_source(&mut self, chunk: AzaJsonChunk<'_>, grew: usize) -> bool {
        let owed = self.owed();
        if owed > 0 {
            self.buffer.settle(self.values.last_text(owed, grew));
        }
        self.buffer.keep(chunk);
        self.looked = self.buffer.bytes().len();
        self.values.note_checked(self.looked);
        // Not where half an escape ends it.
        self.text_at = if self.values.takes_text() {
            self.buffer.received()
        } else {
            0
        };
        true
    }

    /// [`Self::push_text`] for a stream that is seldom looked at; if it cannot, the held text is whole
    /// again.
    #[cold]
    #[inline(never)]
    fn push_shown_text(&mut self, chunk: AzaJsonChunk<'_>, final_slice: bool) -> bool {
        let taken = final_slice && self.push_text(chunk);
        if !taken {
            self.settle();
        }
        taken
    }

    /// The held text is whole again, for whoever reads it.
    #[inline(always)]
    pub(super) fn settle(&mut self) {
        if self.takes_text() {
            self.settle_text();
        }
        #[cfg(feature = "select")]
        if self.given.before > 0 {
            self.given.before = 0;
            match &mut self.undamaged {
                Some(parts) if parts.reads() => {
                    parts.gave(self.given.to, core::mem::take(&mut self.given.longer));
                }
                _ => self.values.gave(self.given.to),
            }
        }
    }

    /// Notes what the read gave of the open fragment, up to `piece`, for the tokens to come.
    #[cfg(feature = "select")]
    #[inline(always)]
    fn give_on(&mut self, piece: &crate::yy::recover::Flowed) {
        let held = self.buffer.bytes();
        let calm = |b: &u8| crate::yy::recover::may_precede_end(*b);
        if self.buffer.takes_open() && held[piece.to()..].iter().all(calm) {
            // Undamaged text stays up to the end of its value in any case.
            let undamaged = self.undamaged.as_deref();
            let room = if undamaged.is_some_and(UndamagedParts::reads) {
                undamaged.map_or(0, |parts| parts.room(held))
            } else {
                FLOWS_MOST.saturating_sub(self.values.unseen(held.len()))
            };
            (self.given.id, self.given.to) = (piece.id(), piece.to());
            self.given.before = self.buffer.received() + room;
        }
    }

    #[cold]
    #[inline(never)]
    fn settle_text(&mut self) {
        let owed = self.owed();
        self.text_at = 0;
        if owed > 0 {
            self.buffer.settle(self.values.last_text(owed, 0));
            self.looked = self.buffer.bytes().len();
            let begun = self.values.give_back();
            if begun > 0 {
                self.unseen = Seen::SPLIT;
            }
            self.values.note_checked(self.looked - begun);
        }
    }

    /// Has the value that grows take in what may end it.
    fn grow(&mut self, parser: &AzaJsonParser) {
        match self.catch_up(parser, false) {
            // The next view has nothing left to take in.
            Some(None) => self.took_in_all(parser),
            Some(Some(end)) => self.finish_grown(parser, end),
            None => {
                self.look_at_all();
                self.decide(parser);
            }
        }
    }

    /// Has the value that grows take in all the text it does not hold yet. Where it ended, if it did;
    /// `None`: it has to be read. `viewing`: a view asks.
    #[expect(clippy::option_option, reason = "the outer one refuses")]
    #[inline(never)]
    fn catch_up(&mut self, parser: &AzaJsonParser, viewing: bool) -> Option<Option<usize>> {
        let (from, held) = (self.values.grown_to(), self.buffer.bytes());
        let mut whole = held;
        let mut unseen = Seen::default();
        // Text is whole characters. Of bytes the last may still miss its end.
        if !self.unseen.is_ascii() && !self.buffer.holds_text() {
            let split = crate::parse::split_character(&held[from..]);
            whole = &held[..held.len() - split];
            partial_json_repair_kernels::utf8_text(&whole[from..])?;
            if split > 0 {
                unseen = Seen::SPLIT;
            }
        }
        // A long escape run can outgrow the string shortcut. Both readers consume
        // the same checked prefix, including a split character from the last feed.
        if viewing
            && self.unseen != Seen::default()
            && self.unseen.is_quoted_text()
            && self.values.lengthen_text(whole, self.unseen.is_text())
        {
            (self.looked, self.unseen) = (held.len(), unseen);
            self.begin_text(self.buffer.holds_text());
            return Some(None);
        }
        let ended = self.values.grow(parser, whole)?;
        self.values.note_checked(whole.len());
        (self.looked, self.unseen) = (held.len(), unseen);
        self.line_begun = ends_in_line(&held[from..], self.line_begun);
        self.closers = self.values.depth();
        if self.hides {
            self.look_closely(parser);
        }
        // Behind a long chunk comes another, which is no more likely to be mere text.
        // A view that finds this on takes what the last one told of its end for true still.
        if viewing && self.values.takes_text() && self.looked - from <= QUIET_MOST {
            self.begin_text(false);
        }
        Some(ended)
    }

    /// The value has all the text there is: what makes only its open string longer may go there at once
    /// from here on. `long`: a long chunk too, since the last was mere text. To try one that is not
    /// costs a copy that is taken back.
    #[inline(always)]
    fn begin_text(&mut self, long: bool) {
        // A suffix or half a character leaves `unseen` set.
        if self.values.takes_text() && self.unseen == Seen::default() && !self.closely {
            (self.text_at, self.long_text) = (self.buffer.received(), long);
        }
    }

    /// Whether the value a caller looked at took in all that arrived since, which is then shown.
    #[inline]
    pub(super) fn look_grown(&mut self, parser: &AzaJsonParser) -> bool {
        if !self.values.looked_at {
            self.look_first();
        }
        // Each step is a call of its own, so that a view that finds nothing new takes none.
        self.grows
            && (self.shown || {
                self.shown = self.unseen == Seen::default() && self.catch_up_plain()
                    || self.catch_up(parser, true) == Some(None) && {
                        self.show_suffix(parser);
                        true
                    };
                self.shown
            })
    }

    /// See [`StreamValues::look_from_now_on`].
    #[cold]
    fn look_first(&mut self) {
        self.settle();
        if self.values.look_from_now_on() {
            (self.shown, self.grows) = (false, false);
        }
    }

    /// Plain ASCII tokens need neither a character boundary nor an escape reader.
    #[inline(never)]
    fn catch_up_plain(&mut self) -> bool {
        let held = self.buffer.bytes();
        // At most views of a model's reply a few bytes of an open string are new, which takes a copy.
        if !self.values.lengthen_text(held, true) {
            return false;
        }
        self.looked = held.len();
        self.begin_text(true);
        true
    }

    /// Shows the caller's `cut_suffix` behind the text a view ends in. The next token goes the way
    /// that takes it off first ([`Self::catch_up`]).
    #[inline]
    fn show_suffix(&mut self, parser: &AzaJsonParser) {
        if self.closely {
            self.values.show_suffix(parser);
            self.unseen = Seen::UNKNOWN;
        }
    }

    /// The next view has nothing left to take in: all it may lack is the `cut_suffix`, which
    /// [`Self::look_grown`] adds once a caller looks.
    #[inline]
    fn took_in_all(&mut self, parser: &AzaJsonParser) {
        self.shown = !self.closely || parser.cut_suffix.is_empty();
        if self.closely {
            self.unseen = Seen::UNKNOWN;
        }
    }

    /// See [`Self::closely`].
    fn look_closely(&mut self, parser: &AzaJsonParser) {
        self.closely = parser.filters_text()
            || !parser.cut_suffix.is_empty()
            || self.hides && self.values.hides();
        if self.closely {
            self.unseen = Seen::UNKNOWN;
        }
    }

    /// From here on the value just shown takes in what arrives, where nothing else has to see it.
    fn keep_growing(&mut self, parser: &AzaJsonParser) {
        self.grows = !(self.reading || self.parts || self.ended)
            && self.none_waits()
            && self.buffer.takes_open();
        if self.grows {
            let most = parser.max_buffer.min(parser.max_scalar).get();
            self.rest_for(most.min(parser.unpressed()));
            self.unseen = if self.split_len() > 0 {
                Seen::SPLIT
            } else {
                Seen::default()
            };
            self.line_begun = ends_in_line(self.buffer.bytes(), true);
            self.closers = self.values.depth();
            self.look_closely(parser);
        }
    }

    /// The next chunk is looked at, whatever it holds.
    fn look_at_all(&mut self) {
        self.settle();
        (self.calm_to, self.grows, self.record.stands) = (0, false, false);
    }

    /// Queues the value that grew up to `end`, and counts what stands behind it.
    fn finish_grown(&mut self, parser: &AzaJsonParser, end: usize) {
        let held = self.buffer.source(false);
        self.queued.extend(self.values.finish(
            parser,
            #[cfg(feature = "select")]
            self.selected.as_deref(),
            &held,
            end,
        ));
        (self.shown, self.met) = (false, false);
        self.look_at_all();
        self.outline = Outline {
            counted: end,
            line_begun: true,
            nested: self.judges(),
            ..Outline::default()
        };
        // The next one may have ended too.
        self.due = self.outline.count_to_first(self.buffer.bytes())
            || self.values.apart && self.outline.closed;
        self.reading = core::mem::take(&mut self.due);
        self.release_after_read(parser, end);
    }

    /// Whether a pull may give something.
    pub(super) fn has_more(&self) -> bool {
        self.reading || !self.none_waits()
    }

    /// Whether every value that was read is handed out.
    #[inline]
    pub(super) fn none_waits(&self) -> bool {
        self.queued.is_empty() && self.run.is_empty()
    }

    /// The next undamaged value that needed no recovery, read alone or among many.
    #[inline]
    pub(super) fn next_of_run(
        &mut self,
        parser: &AzaJsonParser,
    ) -> Option<super::AzaJsonStreamItem<'static>> {
        if !self.queued.is_empty() {
            return self.next_alone();
        }
        self.run.next(parser)
    }

    /// The next one read alone. Out of line, or each value of a run pays for it.
    #[inline(never)]
    fn next_alone(&mut self) -> Option<super::AzaJsonStreamItem<'static>> {
        // Behind a record in doubt what is queued may be an error, which can end the stream.
        let clean = self.record.stands.then(|| self.queued.pop_front());
        clean.flatten()?.item
    }

    /// See [`Run::last_end`].
    #[cfg(all(feature = "serde", feature = "std"))]
    pub(super) fn last_end(&self) -> Option<usize> {
        self.run.last_end()
    }

    /// The one handed out last, while more of its run wait.
    pub(super) fn last_of_run(&self, parser: &AzaJsonParser) -> Option<AzaJsonDocument<'static>> {
        self.run.last(parser)
    }

    /// Whether a chunk of `len` bytes that is one whole value can go by without being held.
    #[inline]
    pub(super) fn passes_whole(&self, len: usize) -> bool {
        len <= self.passes && self.between_values()
    }

    /// Whether no part of a value is held.
    #[inline]
    fn between_values(&self) -> bool {
        let read = self.values.progress().1;
        self.passes > 0
            && !(self.reading || self.due || self.ended)
            && self.none_waits()
            && !self.outline.pending
            && self.buffer.stands_between(read)
    }

    /// Whether the start of a line that no one read yet is held, and damaged lines were read before: one
    /// that is told to be over by the next leaves some of that behind.
    fn may_follow(&self) -> bool {
        let held = self.buffer.bytes().len();
        self.values.gives_line()
            && self.passes > 0
            && !(self.reading || self.due || self.ended)
            && self.none_waits()
            && self.buffer.stands_between(held)
            && held - self.values.progress().1 < CleanRecord::MOST
    }

    /// Goes on behind a chunk that was one whole value and that another reader read.
    pub(super) fn pass(
        &mut self,
        parser: &AzaJsonParser,
        chunk: AzaJsonChunk<'_>,
        text: &str,
        place: (usize, usize),
    ) {
        let held = self.buffer.bytes().len();
        self.buffer.pass(chunk, text, place);
        self.values.release(held);
        self.looked = 0;
        // Blanks may stand behind the break: the next value begins a line all the same, which a bare
        // one needs to be told from a word.
        let behind = &text[text.trim_ascii_end().len()..];
        self.values
            .pass(parser, 0, behind.contains(['\n', '\r']), 1);
        self.shown = false;
        self.look_at_all();
        self.outline = Outline {
            line_begun: !behind.contains('\n'),
            nested: self.judges(),
            ..Outline::default()
        };
    }

    /// How much of a character stands at the end whose rest has yet to arrive. No reader can take
    /// it, so the limit on undecided text holds for it here.
    fn split_len(&self) -> usize {
        crate::parse::split_character(self.buffer.bytes())
    }

    /// Text may only be appended while nothing in it can decide.
    fn rest(&mut self, parser: &AzaJsonParser) {
        // No part begins within a string that holds no key, nor before a key arrived.
        #[cfg(feature = "select")]
        let quiet = {
            self.stands = Some(Stands {
                quoted: self.outline.quoted,
                escaped: self.outline.escaped,
                depth: self.outline.depth,
            });
            !self.parts
                || self.awaited.as_ref().is_some_and(|keys| keys.met.is_none())
                    && (self.outline.quoted || self.unread)
        };
        #[cfg(not(feature = "select"))]
        let quiet = !self.parts;
        let calm = quiet
            && self.outline.rests()
            && !(self.reading || self.due || self.ended)
            && !self.reads_at_once(parser)
            && self.none_waits()
            && self.buffer.takes_open();
        if !calm {
            return self.rest_for(0);
        }
        let most = parser.max_buffer.get().min(parser.unpressed());
        // Until so much waits that it is read.
        #[cfg(feature = "select")]
        let most = if self.parts {
            most.min(self.unread_to(parser))
        } else {
            most
        };
        self.rest_for(most);
    }

    /// Takes in a chunk; [`Self::read`] then reads the values it completes.
    fn append(&mut self, parser: &AzaJsonParser, chunk: AzaJsonChunk<'_>, final_slice: bool) {
        self.settle();
        // A completed root can still occupy the allocation. Reclaim it before adding
        // any bytes, using the same cursor that identifies the next root.
        let held = self.buffer.bytes().len();
        if held >= RELEASE && self.values.progress().1 == held {
            self.release(parser, held);
        }
        let short = chunk.len() <= QUIET_MOST;
        let stands = short
            && (self.passes_whole(chunk.len()) && self.values.takes_line()
                || self.records == Records::Following && self.may_follow());
        let plain = match chunk {
            AzaJsonChunk::Text(text) => self.buffer.append_plain_text(text, final_slice),
            _ => false,
        };
        if !plain {
            self.buffer.begin(chunk, final_slice);
        }
        (self.shown, self.unseen) = (false, Seen::UNKNOWN);
        self.look_at_all();
        if stands && self.takes_records() {
            self.record = CleanRecord::at(self.values.progress().1, self.values.line_begun());
            self.rest_for(parser.max_buffer.get().min(parser.unpressed()));
            return self.read_records(parser, chunk.len());
        }
        self.decide(parser);
    }

    /// Reads the value that begins behind the last one while it arrives, so that at its closer it is
    /// read, and what a caller who looks meanwhile sees is there. Where it is short, holds damage or is no
    /// container, [`Self::decide`] waits for its end.
    fn begin_growing(&mut self, parser: &AzaJsonParser) {
        let held = self.buffer.bytes();
        let begun = &held[self.values.progress().1.min(held.len())..];
        let begins = self.buffer.received() - begun.trim_ascii_start().len();
        let short = self.buffer.received() - begins < GROWS_FROM;
        if self.tried == begins || short && !self.eager {
            return;
        }
        self.tried = begins;
        // Damage has recovery read all of it, so it is found out early.
        if self.values.arrived.is_some() || !self.lengthen(parser, false) {
            return;
        }
        self.keep_growing(parser);
        self.took_in_all(parser);
    }

    /// Has the value that grows take in a chunk that has to be read at once, or one begin in it.
    /// `false`: recovery has to read it.
    fn grow_at_once(&mut self, parser: &AzaJsonParser) -> bool {
        if self.buffer.bytes().len() > parser.unpressed() {
            return false;
        }
        if !self.values.has_grown() {
            self.reading = false;
            // Damage is behind it, and a view closed what recovery read.
            let shown = self.values.arrived.is_some() && self.none_waits();
            if !(shown && self.lengthen(parser, true)) {
                self.begin_growing(parser);
                return self.grows;
            }
            if self.values.has_grown() {
                self.keep_growing(parser);
            }
            self.took_in_all(parser);
            return true;
        }
        match self.catch_up(parser, false) {
            Some(None) => {
                self.keep_growing(parser);
                self.took_in_all(parser);
            }
            Some(Some(end)) => self.finish_grown(parser, end),
            None => return false,
        }
        true
    }

    /// Whether all that is held behind the last value is the start of one container that is long and
    /// goes on. Reading it says all its outline would, so it is not counted first. A line break may
    /// stand between two records and a closer at the end may be the last: there counting costs less
    /// than a read that has to be given up.
    fn begins_long(&self) -> bool {
        let quiet = !(self.reading || self.due || self.parts || self.ended)
            && !self.outline.pending
            && self.none_waits()
            && !self.values.has_grown()
            && self.values.arrived.is_none();
        if !quiet || !self.buffer.takes_open() {
            return false;
        }
        let held = self.buffer.bytes();
        let begun = held[self.values.progress().1.min(held.len())..].trim_ascii();
        begun.len() >= GROWS_FROM
            && matches!(begun[0], b'{' | b'[')
            && !matches!(begun[begun.len() - 1], b'}' | b']')
            && crate::parse::last_newline(begun).is_none()
    }

    /// Whether what arrived may complete a value, which the next pull then reads.
    fn decide(&mut self, parser: &AzaJsonParser) {
        if (self.eager || self.begins_long()) && self.grow_at_once(parser) {
            return;
        }
        let begins = !self.outline.pending;
        // One reason to read is enough, and the read then counts what is left of the text: a file of
        // records is so counted to its first line only.
        // Where each value is judged alone, one is complete at its own closer.
        self.due = self.due
            // A lost quote may have the outline count what a finished value waits for as text.
            || self.outline.quoted && self.values.holds_closed()
            || self.outline.count_to_first(self.buffer.bytes())
            || (self.values.apart || parser.filters_roots()) && self.outline.closed
            // A whole value that lost a quote (`{a":1}`) counts as an open string, and so does one
            // behind a lone quote in prose (`5" pipe: {"a":1}`). A caller who bounds what is kept is told
            // of one inside another too.
            || (begins
                || self.outline.depth == 0
                || parser.max_retained != core::num::NonZeroUsize::MAX)
                && self.outline.quoted
                && matches!(
                    self.buffer.bytes().trim_ascii_end().last(),
                    Some(b'}' | b']')
                );
        self.due |= self.part_due(parser);
        // A string goes on from where the last read stopped, so its parts keep coming however long it
        // is. Where no part can come an early look gives nothing, and what it would build again
        // counts.
        let kept = if self.parts && !self.unpicked(parser) {
            self.values.read_to()
        } else {
            self.values.settled_to()
        };
        let again = self.buffer.bytes().len() - kept;
        self.reading = self.reads_at_once(parser)
            || self.due && again <= self.credit()
            || again > parser.max_buffer.get();
        if self.reading {
            self.due = false;
            self.spent = self.spent.wrapping_add(again.min(self.credit()));
        } else {
            self.outline.count(self.buffer.bytes());
            self.rest(parser);
            self.brackets_rest = self.rests_in_string();
            #[cfg(feature = "select")]
            let grows = !self.unread;
            #[cfg(not(feature = "select"))]
            let grows = true;
            if self.calm_to > 0 && grows {
                self.begin_growing(parser);
            }
        }
    }

    /// Whether the text ends in a string where a bracket decides nothing. One of a value that may have
    /// lost a quote, or a bound that looks at each bracket, does ([`Self::decide`]).
    fn rests_in_string(&self) -> bool {
        let outline = &self.outline;
        outline.quoted
            && !outline.escaped
            && outline.pending
            && outline.depth > 0
            && !(self.parts || self.eager || self.values.holds_closed())
    }

    /// How much text is read as for a caller who selects nothing.
    #[cfg(feature = "select")]
    fn unpicked_to(parser: &AzaJsonParser) -> usize {
        HELD_UNPICKED.min(parser.max_buffer.get() / 2)
    }

    /// How long the held text gets before it is read though nothing in it calls for that. While no
    /// awaited key arrived, reading it early gives nothing: all of it stays, and is read again from its
    /// first byte once one does.
    #[cfg(feature = "select")]
    fn unread_to(&self, parser: &AzaJsonParser) -> usize {
        let len = self.buffer.bytes().len();
        if self.unpicked(parser) {
            Self::unpicked_to(parser)
        } else {
            len - self.values.unseen(len) + HELD_UNREAD
        }
    }

    /// Whether the text is read as for a caller who selects nothing: no awaited key arrived.
    fn unpicked(&self, parser: &AzaJsonParser) -> bool {
        #[cfg(feature = "select")]
        return self.awaited.as_ref().is_some_and(|keys| keys.met.is_none())
            && !self.reads_at_once(parser)
            && self.buffer.bytes().len() < Self::unpicked_to(parser);
        #[cfg(not(feature = "select"))]
        {
            let _ = parser;
            false
        }
    }

    /// Whether what is held is too short to meet what the caller lets the stream keep of a value, however
    /// much of it is selected: it is read as if nothing were.
    #[cfg(feature = "select")]
    fn unpressed(&self, parser: &AzaJsonParser) -> bool {
        self.buffer.bytes().len() <= Self::unpicked_to(parser).min(parser.unpressed())
    }

    /// Takes in a chunk behind text that rests since the last one, which was looked at then. Most tokens
    /// of text nobody selected leave it so, and pay for no more than this. `Some(true)`: so did this
    /// one. `None`: nothing was appended.
    #[cfg(feature = "select")]
    #[inline(always)]
    pub(super) fn push_rested(
        &mut self,
        parser: &AzaJsonParser,
        chunk: AzaJsonChunk<'_>,
        final_slice: bool,
    ) -> Option<bool> {
        if self.unread && self.calm_to > 0 && final_slice {
            self.push_unread(parser, chunk)
        } else {
            None
        }
    }

    /// Takes in a short chunk where [`Self::is_unread`]: whether no awaited key arrived with it and no
    /// value can end or begin in it. `None`: nothing was appended.
    #[cfg(feature = "select")]
    #[inline(never)]
    fn push_unread(&mut self, parser: &AzaJsonParser, chunk: AzaJsonChunk<'_>) -> Option<bool> {
        if self.record.stands {
            return self.push_unawaited(parser, chunk);
        }
        if self.grows || chunk.is_empty() || chunk.len() > QUIET_MOST {
            return None;
        }
        let seen = self.buffer.push_open(chunk, self.calm_to)?;
        self.shown = false;
        self.unseen |= seen;
        let goes_on = self.stands.as_mut().filter(|stands| stands.quoted);
        if let Some(stands) = goes_on
            && seen.is_quoted_text()
        {
            if !seen.is_text() || stands.escaped {
                let held = self.buffer.bytes();
                let new = &held[held.len() - chunk.len()..];
                stands.escaped = escapes_next(new, stands.escaped);
            }
            return Some(true);
        }
        let held = self.buffer.bytes();
        let before = held.len() - chunk.len();
        self.stands = self
            .stands
            .filter(|_| !seen.breaks())
            .and_then(|stands| stands.behind(&held[before..]));
        let unmet = self.awaited.as_mut();
        let unmet = unmet.is_some_and(|awaited| !awaited.arrive(held));
        // Mere text ends and begins nothing, wherever it stands.
        let rests = self.stands.is_some() || seen.is_quoted_text();
        let waits = rests && unmet;
        if !waits {
            self.look_at_all();
        }
        Some(waits)
    }

    /// Takes the text behind the last value for records that hold no awaited key, as long as it is that.
    /// `false`: whoever judges any other text has to look at it.
    #[cfg(feature = "select")]
    fn begin_unawaited(&mut self, parser: &AzaJsonParser) -> bool {
        let at = self.values.progress().1;
        let unmet = |keys: &AwaitedKeys| keys.passes && keys.met.is_none();
        let begins = self.awaited.as_ref().is_some_and(unmet)
            && self.buffer.bytes().len() - at < CleanRecord::MOST
            // The comma that has the next value go on a list may be read already.
            && !self.values.line_begun()
            && self.values.takes_line()
            && self.buffer.takes_open();
        if !begins {
            return false;
        }
        self.record = CleanRecord {
            lined: true,
            ..CleanRecord::at(at, false)
        };
        self.rest_for(parser.max_buffer.get().min(parser.unpressed()));
        self.pass_unawaited(parser)
    }

    /// [`Self::push_unread`] where a [`CleanRecord`] stands. Once an awaited key arrives the text is as it
    /// was, and whoever reads it begins at the first value that did not go by.
    #[cfg(feature = "select")]
    fn push_unawaited(&mut self, parser: &AzaJsonParser, chunk: AzaJsonChunk<'_>) -> Option<bool> {
        let watched = self.record.is_between() || !self.record.line_begun;
        let short = !chunk.is_empty() && chunk.len() <= QUIET_MOST;
        let seen = short.then(|| self.buffer.push_open(chunk, self.calm_to));
        let Some(seen) = seen.flatten() else {
            self.look_at_all();
            return None;
        };
        self.shown = false;
        self.unseen |= seen;
        let held = self.buffer.bytes();
        if self.awaited.as_mut().is_some_and(|keys| keys.arrive(held)) {
            self.look_at_all();
            return Some(false);
        }
        // Mere text makes a long string longer without a look, and there a feed is to cost less than this.
        let long = held.len() - self.record.from > CleanRecord::MOST;
        let rests = !(watched || long || seen.decides()) || self.pass_unawaited(parser);
        Some(rests && self.none_waits())
    }

    /// Counts each record that ended and lets go of it: with no awaited key in it, nothing in it is the
    /// caller's. In doubt the [`CleanRecord`] stands no more. `false`: what follows has to be looked at.
    #[cfg(feature = "select")]
    fn pass_unawaited(&mut self, parser: &AzaJsonParser) -> bool {
        let held = self.buffer.bytes();
        let (mut passed, mut to) = (0, 0);
        let clean = loop {
            match self.record.look(held, Some(parser.max_scalar.get())) {
                Record::GoesOn => break true,
                Record::Doubtful => break false,
                Record::Whole(end) | Record::Told(end) => {
                    if !brackets_are_told(&held[self.record.start..end]) {
                        break false;
                    }
                    (passed, to) = (passed + 1, end);
                    self.record = CleanRecord {
                        lined: true,
                        ..CleanRecord::at(end, false)
                    };
                }
            }
        };
        if passed > 0 {
            self.queued.push_back(Self::nothing_left(parser, passed));
            self.values.pass(parser, to, true, passed);
            self.go_on_behind(to, false);
            self.release(parser, to);
            self.rest_for(parser.max_buffer.get().min(parser.unpressed()));
        }
        if clean {
            return true;
        }
        self.look_at_all();
        self.outline.count(self.buffer.bytes());
        // On its first line an open value waits for its end or for a key, whatever else it holds.
        let begun = &self.buffer.bytes()[self.record.from..];
        self.stands = Stands::default()
            .behind(begun)
            .filter(|stands| stands.depth > 0 && !begun.trim_ascii_start().contains(&b'\n'));
        if self.stands.is_none() {
            return false;
        }
        let most = parser.max_buffer.get().min(parser.unpressed());
        self.rest_for(most.min(self.unread_to(parser)));
        self.calm_to > 0
    }

    /// Whether `more` bytes may be only more of an open fragment ([`StreamValues::flow`]). They are
    /// then read later, together with the first ones that may be something else.
    #[cfg(feature = "select")]
    fn flows(&self, more: usize) -> bool {
        more > 0
            && !(self.reading || self.due)
            && self.none_waits()
            && self.awaited.as_ref().is_some_and(|awaited| awaited.flows)
            && self.values.flows()
    }

    /// Whether `more` bytes may still wait to be read with what waits already: what left is let go of
    /// first. `false`: they have to be read now.
    #[cfg(feature = "select")]
    #[inline]
    fn waits_on(&mut self, parser: &AzaJsonParser, more: usize) -> bool {
        let waits = |held: &Self| held.values.unseen(held.buffer.bytes().len() + more) < FLOWS_MOST;
        waits(self) || self.pass_over(parser) && waits(self)
    }

    /// Lets go of the text of the open fragment that left without a read, without one
    /// ([`StreamValues::pass_over`]).
    #[cfg(feature = "select")]
    #[inline(never)]
    fn pass_over(&mut self, parser: &AzaJsonParser) -> bool {
        let Some(to) = self.values.pass_over(parser, &self.buffer.source(false)) else {
            return false;
        };
        self.shown = false;
        self.looked = to;
        if let Some(awaited) = &mut self.awaited {
            awaited.searched = awaited.searched.max(to);
        }
        let outline = &mut self.outline;
        if outline.quoted && !outline.escaped && outline.rests() {
            // Nothing in it ends the string, and no line breaks there.
            (outline.counted, outline.before) = (outline.counted.max(to), b'\"');
        }
        let (_, at) = self.values.progress();
        self.release_after_read(parser, at);
        true
    }

    /// Takes in a chunk where [`Self::flows`] held: within a string there is nothing to let go of or
    /// to count first. How many plain bytes it ends in ([`StreamValues::flow`]).
    #[cfg(feature = "select")]
    fn append_flowing(&mut self, chunk: AzaJsonChunk<'_>, final_slice: bool) -> usize {
        debug_assert!(!self.takes_text() && self.calm_to == 0 && !self.record.stands);
        (self.shown, self.unseen) = (false, Seen::UNKNOWN);
        let open = final_slice && self.buffer.takes_open();
        let seen = if open {
            self.buffer.push_open(chunk, usize::MAX)
        } else {
            None
        };
        match seen {
            Some(seen) => self.plain_of(chunk, seen),
            None => {
                self.buffer.begin(chunk, final_slice);
                0
            }
        }
    }

    /// How much of the held text's end `chunk` shows to be plain, given what was `seen` in it: all of it
    /// or nothing.
    #[cfg(feature = "select")]
    #[inline]
    fn plain_of(&self, chunk: AzaJsonChunk<'_>, seen: Seen) -> usize {
        if seen.is_text() && (seen.is_ascii() || self.buffer.holds_text()) {
            chunk.len()
        } else {
            0
        }
    }

    /// Whether the next pull has nothing to read or hand out.
    fn gives_nothing(&self, parser: &AzaJsonParser) -> bool {
        !self.reading && self.none_waits() && self.split_len() <= parser.max_buffer.get()
    }

    /// Whether what arrived may hold the next part, or as much of it waits as one pull reads.
    fn part_due(&mut self, parser: &AzaJsonParser) -> bool {
        #[cfg(feature = "select")]
        if let Some(awaited) = &mut self.awaited {
            let text = self.buffer.bytes();
            let met = self
                .selects
                .is_some_and(|does| (does.arrives)(awaited, text));
            return met || text.len() >= self.unread_to(parser);
        }
        // Nothing of a root that needs a key leaves before its end.
        self.parts && parser.required_keys.is_empty()
    }

    /// How far a view may read on: not past where the caller's pulls paused.
    fn unasked(&self) -> usize {
        if self.reading { 0 } else { usize::MAX }
    }

    /// See [`StreamValues::lengthen`].
    fn lengthen(&mut self, parser: &AzaJsonParser, mends: bool) -> bool {
        // At its closer a value costs a caller of selected ones less: it is read once. One who stops at
        // an error has each chunk read, which only a value that grows survives. Parts have a reader of
        // their own.
        #[cfg(feature = "select")]
        if self.selected.is_some() && (self.parts || !self.eager) {
            return false;
        }
        let held = self.buffer.source(false);
        let lengthened = !self.reading && (self.met || self.values.arrived.is_none()) && {
            self.values.lengthen(parser, &held, mends)
        };
        if lengthened {
            self.looked = held.ready;
        }
        lengthened
    }

    /// Reads the held text on for `work` bytes, or to its end.
    fn read(&mut self, parser: &AzaJsonParser, look: Look, work: usize) {
        #[cfg(feature = "select")]
        if look == Look::Values
            && let Some(does) = self.selects
            && (does.passes_unmatched)(self, parser)
        {
            self.shown = false;
            return;
        }
        // The start of a next line would be read in part here, and slower for it later. It waits
        // where the lines before it hold all there is to read.
        if look == Look::Values
            && work == usize::MAX
            && let Some((to, mut begun)) = self.begun_line()
        {
            let begins = self.buffer.bytes().len() - to;
            self.looked = to;
            self.read_to(parser, look, work, to);
            // What was read may be let go of by now.
            let text = self.buffer.bytes();
            let left = &text[self.values.progress().1..text.len() - begins];
            let read = left.iter().all(u8::is_ascii_whitespace);
            if read && !(self.reading && self.run.is_empty()) {
                begun.counted = text.len();
                self.outline = begun;
                // It paused only to have the run handed out.
                if core::mem::take(&mut self.reading) {
                    self.release_after_read(parser, self.values.progress().1);
                }
                return;
            }
            if !self.run.is_empty() {
                return;
            }
        }
        self.read_to(parser, look, work, usize::MAX);
    }

    /// Where the last line starts, when it begins a value that goes on, and what is counted of it.
    fn begun_line(&self) -> Option<(usize, Outline)> {
        if !self.outline.broken {
            return None;
        }
        let text = self.buffer.bytes();
        let from = self.values.progress().1.min(text.len());
        let to = from + crate::parse::last_newline(&text[from..])? + 1;
        // A reading that looked further cannot go back.
        if to < self.looked {
            return None;
        }
        let first = text[to..].iter().find(|b| !b.is_ascii_whitespace())?;
        let mut begun = Outline {
            counted: to,
            nested: self.judges(),
            ..Outline::default()
        };
        let whole = !matches!(first, b'{' | b'[') || begun.count(text) || !begun.rests();
        (!whole).then_some((to, begun))
    }

    /// So many values that ended and of which nothing is left to hand out.
    #[cfg(feature = "select")]
    fn nothing_left(parser: &AzaJsonParser, ended: usize) -> Arrival {
        let Some(more) = ended.checked_sub(1) else {
            return Arrival::nothing();
        };
        let nothing =
            crate::AzaJsonDocument::yy(crate::yy::Doc::default(), crate::stored::Reads::of(parser));
        let nothing = Arrival::whole(Ok(crate::outcome::AzaJsonSuccess {
            value: nothing,
            completion: Some(crate::outcome::AzaJsonCompletion::default()),
            span: None,
            more: false,
            diagnostics: None,
        }));
        Arrival { more, ..nothing }
    }

    /// Takes in a chunk for [`UndamagedParts`].
    #[cfg(feature = "select")]
    fn append_undamaged(
        &mut self,
        parser: &AzaJsonParser,
        chunk: AzaJsonChunk<'_>,
        final_slice: bool,
    ) {
        let held = self.buffer.bytes().len();
        if held >= RELEASE && self.values.progress().1 == held {
            self.release(parser, held);
        }
        let open = final_slice && !chunk.is_empty() && self.buffer.takes_open();
        if !open || self.buffer.push_open(chunk, usize::MAX).is_none() {
            self.buffer.begin(chunk, final_slice);
        }
        (self.shown, self.unseen) = (false, Seen::UNKNOWN);
        self.look_at_all();
    }

    /// Whether no reader was shown anything behind the last value, so [`UndamagedParts`] may begin there.
    #[cfg(feature = "select")]
    fn is_unread(&self) -> bool {
        let (index, at) = self.values.progress();
        let held = self.buffer.bytes().len();
        let begins = |parts: &UndamagedParts| parts.begins_from <= index;
        if !self.undamaged.as_deref().is_some_and(begins) {
            return false;
        }
        !(self.reading || self.due || self.ended)
            && self.none_waits()
            && self.values.read_to() <= at
            && self.values.unseen(held) >= held - at
    }

    /// Whether a value begins on a line of its own behind the last one, which [`UndamagedParts`] then
    /// reads. Anything else is for recovery to judge, and while no awaited key arrived there is nothing
    /// to read for: one read of the whole value then costs less than keeping up with it. A caller who
    /// stops at an error is told of it when it arrives, so there each chunk is read in any case.
    #[cfg(feature = "select")]
    fn begin_undamaged(&mut self) -> bool {
        let awaited = self.awaited.as_mut();
        if awaited.is_some_and(|awaited| !awaited.arrive(self.buffer.bytes())) && !self.eager {
            return false;
        }
        let read = self.values.progress().1;
        let held = self.buffer.bytes();
        let layout = |b: &u8| matches!(b, b' ' | b'\t' | b'\n' | b'\r');
        let begins = held[read..].iter().position(|b| !layout(b));
        let Some(at) = begins
            .map(|at| read + at)
            .filter(|&at| matches!(held[at], b'{' | b'['))
        else {
            return false;
        };
        if self.values.line_begun() || !self.buffer.takes_open() {
            return false;
        }
        // Whole records are read many at a time, each match looked up in them: cheaper than one by one
        // where there are some.
        let several = held.len() - at > RECORDS_FROM;
        if several && self.picks_undamaged() && holds_records(&held[at..]) {
            return false;
        }
        let next_id = self.values.next_fragment();
        self.undamaged
            .as_mut()
            .is_some_and(|parts| parts.begin(self.buffer.bytes(), at, next_id))
    }

    /// Hands out what may leave of the values that arrived, `plain` as [`StreamValues::flow`] takes it.
    ///
    /// Out of line, so that a token of plain text, which needs none of it, does not save its registers.
    #[cfg(feature = "select")]
    #[inline(never)]
    fn read_undamaged(&mut self, parser: &AzaJsonParser, plain: usize) -> Fed {
        self.unread = false;
        // What the last chunk gave stands in the text before this place, and was taken by now.
        let read = self.values.progress().1;
        self.release(parser, read);
        if let Some(parts) = &mut self.undamaged {
            parts.found.clear();
        }
        let goes_on = loop {
            let held = self.buffer.bytes();
            let Some(parts) = &mut self.undamaged else {
                break None;
            };
            if parts.room(held) > 0
                && let Some(flowed) = parts.flow(held, plain, &mut self.given.spelled, parser)
            {
                self.give_on(&flowed);
                return Fed::Flowed(flowed);
            }
            let source = self.buffer.source(false);
            let before = (parts.found.mark(), parts.matches.len());
            let mut found = self.values.finds(&source);
            let end = match parts.read(held, parser, &mut found) {
                UndamagedRead::Open if parts.room(held) > 0 => Ok(None),
                UndamagedRead::Ended(end) if parts.is_long(end) => Err(()),
                UndamagedRead::Ended(end) => {
                    // A comma may make it the first item of a list, and what else stands on its line
                    // may say that it is none of the caller's data.
                    let layout = |b: &&u8| matches!(b, b' ' | b'\t' | b'\r');
                    match held[end..].iter().find(|b| !layout(b)) {
                        None => Ok(None),
                        Some(b'\n') => Ok(Some(end)),
                        Some(_) => Err(()),
                    }
                }
                _ => Err(()),
            };
            let Ok(end) = end else {
                // Recovery reads those again.
                parts.found.go_back(before.0);
                parts.matches.truncate(before.1);
                break Some(true);
            };
            self.values.begun = found.begun;
            parts.handed_out();
            let Some(end) = end else {
                break None;
            };
            if parts.gives_values() {
                parts.found.whole_ended();
            } else {
                parts.found.value_ended();
            }
            self.finish_undamaged(parser, end);
            if !self.begin_undamaged() {
                break Some(false);
            }
        };
        // Nothing reads or lets go of the text before the caller has taken what is lent.
        let rests = match goes_on {
            None => true,
            Some(damaged) => {
                // Nor does anything read a value no awaited key arrived for, unless it is so long that it
                // is taken in as it grows.
                let waits = || self.awaited.as_ref().is_some_and(|keys| keys.met.is_none());
                !damaged && !self.eager && (self.rests_between() || waits() && !self.begins_long())
            }
        };
        let lends = |parts: &UndamagedParts| !parts.gives_values();
        if rests && !parser.diagnostics.reporting() && self.undamaged.as_deref().is_some_and(lends)
        {
            if goes_on.is_some() {
                self.decide(parser);
            }
            if self.gives_nothing(parser) {
                return if self
                    .undamaged
                    .as_deref()
                    .is_none_or(|parts| parts.found.is_empty())
                {
                    Fed::Read { idle: true }
                } else {
                    Fed::Found
                };
            }
            self.queue_found(parser);
        } else {
            self.queue_found(parser);
            match goes_on {
                Some(true) => self.recover_undamaged(parser),
                Some(false) => self.decide(parser),
                None => {}
            }
        }
        Fed::Read {
            idle: self.gives_nothing(parser),
        }
    }

    /// The `nth` thing the last chunk gave, where that came to [`Fed::Found`].
    #[cfg(feature = "select")]
    #[inline]
    pub(super) fn lend_found(&self, nth: usize) -> Option<Taken<'_>> {
        let parts = self.undamaged.as_deref()?;
        parts.found.lend(nth, &self.buffer.units())
    }

    /// Has what the last chunk gave wait to be pulled, for a caller it cannot be lent.
    #[cfg(feature = "select")]
    pub(super) fn queue_found(&mut self, parser: &AzaJsonParser) {
        let Some(parts) = self.undamaged.as_deref_mut() else {
            return;
        };
        // Most tokens of a value nobody has all of yet.
        if parts.found.is_empty() && parts.matches.is_empty() {
            return;
        }
        let (items, ended) = parts.found.take_all(&self.buffer.units());
        let matches = core::mem::take(&mut parts.matches);
        self.queued.push_back(Arrival {
            fragments: items,
            matches: crate::parse::StreamMatches::Each(matches),
            ..Self::nothing_left(parser, ended)
        });
        if parser.diagnostics.reporting()
            && let Some(arrival) = self.queued.back_mut()
        {
            tell_nothing(parser, arrival);
        }
    }

    /// The value ended before `end`, all of it handed out.
    #[cfg(feature = "select")]
    fn finish_undamaged(&mut self, parser: &AzaJsonParser, end: usize) {
        let Some(parts) = &mut self.undamaged else {
            return;
        };
        #[cfg(test)]
        tests::FINISHED.with(|finished| finished.set(finished.get() + 1));
        let next_id = parts.next_id;
        parts.finish();
        // Those bytes are never read again.
        self.spent = self.spent.wrapping_sub(end);
        self.values.pass_undamaged(parser, end, next_id);
        if let Some(awaited) = &mut self.awaited {
            (awaited.searched, awaited.known, awaited.met) = (end, end, None);
        }
        self.go_on_behind(end, false);
    }

    /// Has recovery read the value [`UndamagedParts`] stands in, if any.
    #[cfg(feature = "select")]
    fn recover_undamaged(&mut self, parser: &AzaJsonParser) {
        let parts = self.undamaged.as_mut().filter(|parts| parts.reads());
        if let Some(parts) = parts {
            let index = self.values.progress().0;
            let damaged = parts.read_to();
            self.values.recover_undamaged(parts.leave(index));
            let from = self.values.progress().1;
            if let Some(awaited) = &mut self.awaited {
                (awaited.searched, awaited.known, awaited.met) = (from, from, None);
            }
            // What stands before the damage then rests on nothing behind it, and is not read again with
            // each chunk that arrives.
            if damaged - from > LOOK_BACK && self.none_waits() {
                self.read_to(parser, Look::Values, usize::MAX, damaged);
            }
            self.decide(parser);
        }
    }

    /// No more text comes.
    #[cfg(feature = "select")]
    fn end_undamaged(&mut self, parser: &AzaJsonParser) {
        let Some(parts) = self.undamaged.as_ref().filter(|parts| parts.reads()) else {
            return;
        };
        let held = self.buffer.bytes();
        match parts.ended() {
            Some(end) if held[end..].iter().all(u8::is_ascii_whitespace) => {
                self.finish_undamaged(parser, end);
                self.queued.push_back(Self::nothing_left(parser, 1));
            }
            _ => self.recover_undamaged(parser),
        }
    }

    /// Takes values for read in which no match can stand: the one that closes with the text, or each
    /// that fills a line. Nothing of them is the caller's, who is told of no damage in such a value
    /// (`docs/API.md`). Asked before they are built, which costs several times what this does, and
    /// tens of times where they are damaged. `false`: there is more to read behind them.
    #[cfg(feature = "select")]
    fn passes_unmatched(&mut self, parser: &AzaJsonParser) -> bool {
        let text = self.buffer.bytes();
        let end = text.len();
        let closes = self.outline.closed && self.outline.counted == end;
        let max_depth = parser.max_depth.get();
        let Some(selected) = self.selected.as_ref().filter(|_| {
            self.values.apart
                && !(self.parts || self.ended)
                && self.buffer.takes_open()
                && self.values.takes_line()
        }) else {
            return false;
        };
        let selected = &selected.parser;
        let (Some(most), Some(names)) = (selected.raw_limit, selected.selection.last_keys()) else {
            return false;
        };
        let unmatched = |value: &[u8], whole: bool| {
            value.len() <= most.get()
                && crate::yy::search::holds_none(value, &names, whole, max_depth)
        };
        let from = self.values.progress().1.min(end);
        // A short clean one went by before (`Self::passes_unwanted`), so this is asked of few.
        let whole = closes
            && self.outline.is_one_value(max_depth)
            && (end - from > CleanRecord::MOST
                || crate::chars::strings_stand_apart(&text[from..], b"\"", |&b| b == b'"'));
        let (passed, to) = if closes && unmatched(text[from..].trim_ascii(), whole) {
            (1, end)
        } else if !self.outline.broken {
            return false;
        } else {
            // Two values on one line may be a list without brackets.
            let begun = self.values.line_begun().then(|| {
                let len = text[from..].iter().position(|&b| b == b'\n')?;
                let layout = text[from..from + len].iter().all(u8::is_ascii_whitespace);
                layout.then_some(from + len + 1)
            });
            let Some(start) = begun.unwrap_or(Some(from)) else {
                return false;
            };
            if !crate::yy::search::begins_as_data(text[start..].trim_ascii_start()) {
                return false;
            }
            let free = start + crate::yy::names::free_of(&text[start..], &names);
            let (values, len) = values_on_lines(&text[start..free], most.get(), max_depth);
            (values, start + len)
        };
        if passed == 0 {
            return false;
        }
        self.queued.push_back(Self::nothing_left(parser, passed));
        // Those bytes are never read again.
        self.spent = self.spent.wrapping_sub(to);
        let line_break = text[..to].ends_with(b"\n");
        self.values.pass(parser, to, line_break, passed);
        self.go_on_behind(to, false);
        self.outline.line_begun = !line_break;
        if to < end && (self.outline.count(self.buffer.bytes()) || self.outline.closed) {
            return false;
        }
        self.reading = false;
        self.release_after_read(parser, to);
        true
    }

    /// [`Self::read`], as if only the first `to` bytes had arrived.
    fn read_to(&mut self, parser: &AzaJsonParser, look: Look, work: usize, to: usize) {
        #[cfg(feature = "select")]
        {
            self.unread = false;
        }
        self.shown = false;
        self.look_at_all();
        #[cfg(feature = "select")]
        if !self.parts {
            self.values.unpicked = self.unpressed(parser);
        }
        let (before, _) = self.values.progress();
        let mut held = self.buffer.source(self.ended);
        held.ready = held.ready.min(to);
        #[cfg(feature = "select")]
        let picks = self.parts || self.selected.is_some();
        #[cfg(not(feature = "select"))]
        let picks = false;
        // A view asks for what is still open, and a stop for what is left.
        let whole = matches!(look, Look::Values | Look::End) && !picks && Run::serves(parser);
        let (queued, run) = (&mut self.queued, whole.then_some(&mut self.run));
        self.values.closes =
            self.values.apart && self.outline.closed && self.outline.counted == held.ready;
        let finished = self.values.read(
            parser,
            #[cfg(feature = "select")]
            self.selected.as_deref(),
            &held,
            (look, work),
            run,
            |arrival| queued.push_back(arrival),
        );
        self.reading = !finished;
        self.records = Records::of(parser, &self.values);
        self.looked = held.ready;
        let (read, at) = self.values.progress();
        let text = self.buffer.bytes();
        if read > before {
            // Those bytes are never read again.
            self.spent = self.spent.wrapping_sub(at);
            // What follows the last value is counted from its first byte.
            self.outline = Outline {
                counted: at,
                line_begun: true,
                nested: self.judges(),
                ..Outline::default()
            };
        }
        self.outline.count(text);
        #[cfg(feature = "select")]
        if let Some(awaited) = &mut self.awaited
            && awaited
                .met
                .is_some_and(|met| finished && self.values.settled_to() >= met)
            && !self.values.awaits_part()
        {
            awaited.met = None;
        }
        if finished {
            // Words on the line go on without deciding anything, unless a value waits for them.
            self.outline.asked = text.last().is_none_or(u8::is_ascii_whitespace)
                || self.outline.depth == 0 && self.values.holds_closed();
            self.release_after_read(parser, at);
        }
    }

    fn release_after_read(&mut self, parser: &AzaJsonParser, at: usize) {
        // Only a later feed can use the next line and column. look_at_all closed the
        // direct append route, so the next bytes go through append or Buffer::pass.
        if at >= RELEASE
            && (self.passes == 0
                || self.outline.pending
                || !self.values.answered()
                || !self.buffer.can_wait_between(at))
        {
            self.release(parser, at);
        }
    }

    /// Drops the text no decision looks at again.
    fn release(&mut self, parser: &AzaJsonParser, at: usize) {
        if at < RELEASE {
            return;
        }
        let text = self.buffer.bytes();
        let near = at - LOOK_BACK;
        let line = text[near..at].iter().rposition(|&b| b == b'\n');
        let mut to = near + line.unwrap_or(0);
        while text.get(to).is_some_and(|b| b & 0xC0 == 0x80) {
            to -= 1;
        }
        self.buffer.keep_places(to, self.values.places(parser));
        self.buffer.release(to, self.values.checked_to() >= to);
        self.values.release(to);
        self.looked -= to.min(self.looked);
        self.outline.counted -= to.min(self.outline.counted);
        self.record.from -= to.min(self.record.from);
        self.record.seen -= to.min(self.record.seen);
        self.record.start -= to.min(self.record.start);
        self.record.ended -= to.min(self.record.ended);
        #[cfg(feature = "select")]
        if let Some(parts) = self.undamaged.as_mut().filter(|parts| parts.reads()) {
            parts.release(to);
        }
        #[cfg(feature = "select")]
        if let Some(awaited) = &mut self.awaited {
            awaited.searched = awaited.searched.saturating_sub(to);
            awaited.known = awaited.known.saturating_sub(to);
            awaited.met = awaited.met.map(|met| met.saturating_sub(to));
        }
    }
}

/// Feeds a stream that holds its text, which its next pulls read ([`next`]). Whether there is
/// nothing to pull.
pub(super) fn feed(stream: &mut ValueStream, chunk: AzaJsonChunk<'_>, final_slice: bool) -> bool {
    #[cfg(feature = "select")]
    if let Some(held) = &stream.held
        && held.picks_undamaged()
        && let Some(does) = held.selects
    {
        return (does.feed)(stream, chunk, final_slice);
    }
    feed_read(stream, chunk, final_slice)
}

/// [`feed`] where [`UndamagedParts`] reads nothing.
fn feed_read(stream: &mut ValueStream, chunk: AzaJsonChunk<'_>, final_slice: bool) -> bool {
    stream.held.as_mut().is_some_and(|held| {
        // Out of the way of a stream nobody looks at, which pays for no view.
        if held.takes_text() && held.push_shown_text(chunk, final_slice) {
            return !held.has_more();
        }
        if final_slice && held.push_open(&stream.parser, chunk) {
            return !held.has_more();
        }
        held.append(&stream.parser, chunk, final_slice);
        held.gives_nothing(&stream.parser)
    })
}

/// What a chunk came to for a caller who takes what is selected as it arrives ([`feed_selected`]).
#[cfg(feature = "select")]
pub(super) enum Fed {
    /// No more than this piece, whose text [`lend`] gives.
    Flowed(crate::yy::recover::Flowed),
    /// No more than what [`HeldText::lend_found`] gives.
    Found,
    /// See [`feed`].
    Read { idle: bool },
}

/// [`feed`] for a caller who takes what is selected as it arrives. More of the open fragment comes at
/// once, and its text is lent from the held one: most feeds of a long string are that.
#[cfg(feature = "select")]
#[inline]
pub(super) fn feed_selected(
    stream: &mut ValueStream,
    chunk: AzaJsonChunk<'_>,
    final_slice: bool,
) -> Fed {
    let held = stream.held.as_mut();
    let pushed = held.and_then(|held| held.push_rested(&stream.parser, chunk, final_slice));
    if pushed == Some(true) {
        return Fed::Read { idle: true };
    }
    feed_on(stream, chunk, final_slice, pushed)
}

/// [`feed_selected`] for a caller who takes whole values: whether there is nothing to pull.
#[cfg(feature = "select")]
#[inline(never)]
pub(super) fn feed_values(
    stream: &mut ValueStream,
    chunk: AzaJsonChunk<'_>,
    final_slice: bool,
    pushed: Option<bool>,
) -> bool {
    // Nobody awaits what stands in it, so there is nothing to begin.
    if pushed == Some(false)
        && let Some(held) = &mut stream.held
        && held.awaited.as_ref().is_some_and(|keys| keys.met.is_none())
    {
        // What stands behind records that went by may rest.
        if held.calm_to == 0 {
            held.decide(&stream.parser);
        }
        return held.gives_nothing(&stream.parser);
    }
    let fed = feed_on(stream, chunk, final_slice, pushed);
    matches!(fed, Fed::Read { idle: true })
}

/// [`feed_selected`] by a chunk that may give something; `pushed`: it was taken in already.
#[cfg(feature = "select")]
#[inline(never)]
fn feed_on(
    stream: &mut ValueStream,
    chunk: AzaJsonChunk<'_>,
    final_slice: bool,
    mut pushed: Option<bool>,
) -> Fed {
    let Some(held) = &mut stream.held else {
        return Fed::Read {
            idle: feed_read(stream, chunk, final_slice),
        };
    };
    if pushed.is_some() && held.calm_to > 0 {
        return Fed::Read {
            idle: held.gives_nothing(&stream.parser),
        };
    }
    let rested = pushed.is_some() || held.unread && held.calm_to > 0;
    let mut plain = None;
    let undamaged = held.undamaged.as_ref();
    let reads = undamaged.is_some_and(|parts| parts.reads());
    let begins = !reads && (rested || held.is_unread());
    held.unread = begins;
    if held.given.before > 0 && final_slice && !chunk.is_empty() {
        let seen = held.buffer.push_open(chunk, held.given.before);
        plain = seen.map(|seen| held.plain_of(chunk, seen));
        if plain.is_some_and(|plain| plain > 0)
            && let Some(flowed) = held.given.go_on(held.buffer.bytes())
        {
            return Fed::Flowed(flowed);
        }
        let whole = |seen: Seen| seen.is_ascii() || held.buffer.holds_text();
        if reads
            && plain == Some(0)
            && seen.is_some_and(|seen| !seen.breaks() && whole(seen))
            && held.undamaged.as_ref().is_some_and(|parts| parts.decodes())
            && let Some(flowed) = held.given.spell_on(held.buffer.bytes())
        {
            return Fed::Flowed(flowed);
        }
    }
    held.settle();
    if reads || begins {
        if begins && !rested && final_slice {
            pushed = held.push_unread(&stream.parser, chunk);
            if pushed == Some(true) {
                return Fed::Read { idle: true };
            }
        }
        if plain.is_none() && pushed.is_none() {
            held.append_undamaged(&stream.parser, chunk, final_slice);
        }
        if reads || held.begin_undamaged() {
            return held.read_undamaged(&stream.parser, plain.unwrap_or(0));
        }
        if chunk.len() > QUIET_MOST || !held.begin_unawaited(&stream.parser) {
            held.decide(&stream.parser);
        }
        return Fed::Read {
            idle: held.gives_nothing(&stream.parser),
        };
    }
    let plain = match plain {
        Some(plain) => plain,
        None if held.flows(chunk.len()) && held.waits_on(&stream.parser, chunk.len()) => {
            held.append_flowing(chunk, final_slice)
        }
        None => {
            return Fed::Read {
                idle: feed_read(stream, chunk, final_slice),
            };
        }
    };
    let text = held.buffer.bytes();
    if let Some(flowed) = held.values.flow(text, plain, &mut held.given.spelled) {
        held.give_on(&flowed);
        return Fed::Flowed(flowed);
    }
    held.decide(&stream.parser);
    Fed::Read {
        idle: held.gives_nothing(&stream.parser),
    }
}

/// Has all that `arrival` took from undamaged text carry the report the caller asked for.
#[cfg(feature = "select")]
#[cold]
fn tell_nothing(parser: &AzaJsonParser, arrival: &mut Arrival) {
    arrival.report = parser.clean_report();
    if let Some(Ok(ended)) = &mut arrival.item {
        ended.diagnostics = parser.clean_report();
    }
    for item in &mut arrival.fragments {
        let report = match item {
            Ok(piece) => &mut piece.diagnostics,
            Err(failed) => &mut failed.diagnostics,
        };
        *report = parser.clean_report();
    }
}

/// The piece a feed found, until the next one.
#[cfg(feature = "select")]
pub(super) fn lend(
    held: &HeldText,
    flowed: crate::yy::recover::Flowed,
) -> Option<crate::AzaJsonFragment<'_>> {
    flowed.lend(held.buffer.units(), &held.given.spelled)
}

/// What the held text gives next.
pub(super) enum Next {
    Item(Arrival),
    /// The bound on the work was met, and more is left to read.
    Paused,
    /// Nothing until more arrives, or nothing at all after the end.
    Nothing,
}

/// The next value of a stream that holds its text, reading at most `work` more bytes of it.
pub(super) fn next(stream: &mut ValueStream, ending: bool, work: usize) -> Next {
    let Some(held) = &mut stream.held else {
        return Next::Nothing;
    };
    if held.record.stands && !ending {
        if let Some(read) = held.queued.pop_front() {
            return Next::Item(read);
        }
        let read = held.run.next(&stream.parser).map(Arrival::whole);
        return read.map_or(Next::Nothing, Next::Item);
    }
    held.look_at_all();
    if ending && !held.ended {
        #[cfg(feature = "select")]
        if let Some(does) = held.selects {
            (does.end)(held, &stream.parser);
        }
        held.buffer.settle_declaration();
        // Behind a value that was handed out, layout holds nothing more to read.
        held.reading = !(held.between_values() && held.values.answered());
        held.ended = true;
    }
    if held.none_waits() && held.reading {
        let look = if held.ended { Look::End } else { Look::Values };
        let bounded = work;
        #[cfg(feature = "select")]
        let unmet = held.awaited.as_ref().is_some_and(|keys| keys.met.is_none());
        #[cfg(not(feature = "select"))]
        let unmet = false;
        #[cfg(feature = "select")]
        if held.parts {
            held.values.unpicked = held.unpicked(&stream.parser);
        }
        let mut work = if held.parts && !unmet {
            work.min(PART)
        } else {
            work
        };
        held.read(&stream.parser, look, work);
        // Nothing came of so much: read on, twice as far each time.
        while held.parts && bounded == usize::MAX && held.none_waits() && held.reading {
            work *= 2;
            held.read(&stream.parser, look, work);
        }
        held.met = false;
    }
    if let Some(item) = held.queued.pop_front() {
        return Next::Item(item);
    }
    if let Some(item) = held.run.next(&stream.parser) {
        return Next::Item(Arrival::whole(item));
    }
    if held.reading {
        return Next::Paused;
    }
    let limit = stream.parser.max_buffer.get();
    if !ending && held.split_len() > limit {
        held.over = true;
        return Next::Item(Arrival::whole(Err(crate::parse::bare(
            crate::AzaJsonParseFailure::LimitReached {
                resource: crate::AzaJsonResource::Buffer,
                limit,
                at: None,
                recovered: None,
            },
            stream.parser.diagnostics,
        ))));
    }
    Next::Nothing
}

/// The value still arriving as far as it is read, or a value read and not handed out yet.
pub(super) fn look(stream: &mut ValueStream) -> Option<&mut Arrived> {
    let held = stream.held.as_mut()?;
    if held.look_grown(&stream.parser) {
        return held.values.arrived.as_mut();
    }
    held.look_at_all();
    if !held.shown {
        // Nothing arrived behind the last value.
        if held.between_values() && held.values.answered() {
            (held.values.arrived, held.shown) = (None, true);
            return None;
        }
        if held.none_waits() && !held.ended {
            if held.lengthen(&stream.parser, true) {
                held.shown = true;
                if held.values.has_grown() {
                    held.keep_growing(&stream.parser);
                    held.show_suffix(&stream.parser);
                } else {
                    held.rest(&stream.parser);
                }
                return held.values.arrived.as_mut();
            }
            held.read(&stream.parser, Look::View, held.unasked());
            held.met = true;
        }
        held.shown = true;
        if held.met
            && let Some(read) = held.queued.front()
            && let Some(Ok(whole)) = &read.item
        {
            let completion = whole.completion.clone().unwrap_or_default();
            held.values.arrived = Some(Arrived {
                #[cfg(feature = "select")]
                matches: read.matches.clone(),
                ..Arrived::whole(whole.value.clone(), completion)
            });
        }
    }
    held.values.arrived.as_mut()
}

/// Has a selected stream, nothing of which is read yet, hand each match out once it ended.
#[cfg(feature = "select")]
pub(super) fn hand_out_parts(stream: &mut ValueStream) {
    let selected = stream.held.as_mut().and_then(|held| held.selected.take());
    if let Some(selected) = selected {
        hold_picked(stream, &selected.parser);
    }
}

/// Has a stream hand out each match of `selected` once it ended.
#[cfg(feature = "select")]
pub(super) fn hold_picked(stream: &mut ValueStream, selected: &AzaJsonSelectedParser) {
    hold_parts(
        stream,
        &selected.selection,
        crate::yy::recover::Delivery::Values,
    );
    // A view shows every match of the open value, those handed out too, and a finished root is read
    // by its matcher.
    if let Some(held) = &mut stream.held {
        held.selected = Some(Box::new(crate::parse::MatchLookup::new(selected.clone())));
    }
}

/// Has a stream hand out what a selection names of each value while the value is read.
#[cfg(feature = "select")]
pub(super) fn hold_parts(
    stream: &mut ValueStream,
    selection: &crate::selector::Selection<'static>,
    delivery: crate::yy::recover::Delivery,
) {
    if !stream.valid() {
        return;
    }
    let options = &stream.parser;
    let skip = options.skip_paths();
    let picking = crate::yy::recover::Picking::new(selection.clone(), skip, delivery, options);
    let picking = picking.unwrap_or_else(|| unreachable!("a selected call names its paths"));
    let mut held = HeldText::new(options);
    held.values.pick(picking);
    held.parts = true;
    held.selects = Some(&SELECTS);
    held.awaited = AwaitedKeys::of(selection, options);
    #[cfg(test)]
    let judged = tests::READS_EVERY_FEED.with(core::cell::Cell::get);
    #[cfg(not(test))]
    let judged = false;
    if !judged {
        held.undamaged = held.values.undamaged_parts(options, HELD_UNPICKED);
    }
    stream.held = Some(held);
}

/// Whole input read as a stream that got all of it at once, which hands out what a selection names
/// as each value ends.
#[cfg(feature = "select")]
pub(crate) struct WholeAsStream {
    stream: ValueStream,
    done: bool,
}

#[cfg(feature = "select")]
impl WholeAsStream {
    /// `spelled`: each match comes as JSON text too.
    pub(crate) fn new(
        parser: &AzaJsonSelectedParser,
        input: crate::AzaJsonInput<'_>,
        spelled: bool,
    ) -> Self {
        use crate::AzaJsonInput;
        let mut stream = ValueStream::unread(alloc::borrow::Cow::Owned(parser.parser.clone()));
        hold_picked(&mut stream, parser);
        if let Some(held) = &mut stream.held {
            // One text has no chunks to count positions in.
            held.buffer = Buffer::contiguous(input.unit());
            held.values.spells = spelled;
            if spelled {
                // The text of a match is written from its source.
                held.keep_all();
            }
        }
        let units;
        let chunk = match input {
            AzaJsonInput::Text(text) => AzaJsonChunk::Text(text),
            AzaJsonInput::Bytes(bytes) => AzaJsonChunk::Bytes(bytes),
            AzaJsonInput::Utf16(input) => {
                units = input.code_units();
                AzaJsonChunk::Utf16(&units)
            }
        };
        feed(&mut stream, chunk, true);
        Self {
            stream,
            done: false,
        }
    }

    /// The next value or part of one within `bytes` more; `None` after the last.
    pub(crate) fn next(&mut self, bytes: usize) -> core::task::Poll<Option<Arrival>> {
        use core::task::Poll;
        if self.done {
            return Poll::Ready(None);
        }
        match next(&mut self.stream, true, bytes) {
            Next::Item(read) => {
                let held = self.stream.held.as_ref();
                self.done = read.item.is_some() && held.is_some_and(|held| held.stopped());
                Poll::Ready(Some(read))
            }
            Next::Paused => Poll::Pending,
            Next::Nothing => Poll::Ready(None),
        }
    }

    pub(crate) fn stop(mut self) -> crate::AzaJsonCancelled<'static> {
        stop(&mut self.stream, false).unwrap_or(crate::AzaJsonCancelled::nothing(None))
    }
}

/// Whether a value that ended waits to be handed out or for what follows it.
#[cfg(feature = "preview")]
pub(super) fn holds_root(stream: &ValueStream) -> bool {
    stream
        .held
        .as_ref()
        .is_some_and(|held| !held.none_waits() || held.outline.closed)
}

/// Stops a stream that holds its text. A caller gets a value read and not handed out yet, else the
/// value still arriving; from a selected stream every match not handed out yet.
#[cfg(any(feature = "boundary", feature = "preview", feature = "select"))]
pub(super) fn stop(
    stream: &mut ValueStream,
    scan_complete: bool,
) -> Option<crate::AzaJsonCancelled<'static>> {
    let held = stream.held.as_mut()?;
    held.settle();
    #[cfg(feature = "select")]
    if held.undamaged.as_ref().is_some_and(|parts| parts.reads())
        && let Some(does) = held.selects
    {
        (does.recover)(held, &stream.parser);
        // The caller asked for all of it already.
        held.reading = false;
    }
    #[cfg(feature = "select")]
    let selected = held.selected.is_some();
    #[cfg(not(feature = "select"))]
    let selected = false;
    let parts = held.parts;
    let mut matches = alloc::vec::Vec::new();
    let mut whole = None;
    let hidden = !selected && !parts && !held.met && !held.none_waits();
    let run = core::iter::from_fn(|| held.run.next(&stream.parser).map(Arrival::whole));
    for read in held.queued.drain(..).chain(run) {
        matches.extend(read.matches);
        whole = whole.or(read.item.and_then(Result::ok).filter(|_| !hidden));
    }
    let mut stopped = if let Some(whole) = whole {
        crate::AzaJsonCancelled {
            recovered: Some(whole.value),
            completion: whole.completion,
            matches: None,
            diagnostics: whole.diagnostics,
        }
    } else {
        if !held.ended && !hidden {
            held.read(&stream.parser, Look::Stop, held.unasked());
        }
        match held.values.arrived.take() {
            Some(arrived) => {
                #[cfg(feature = "select")]
                matches.extend(arrived.matches);
                crate::AzaJsonCancelled {
                    recovered: Some(arrived.value),
                    completion: Some(arrived.completion),
                    matches: None,
                    diagnostics: arrived.diagnostics,
                }
            }
            None => crate::AzaJsonCancelled {
                recovered: None,
                completion: None,
                matches: None,
                diagnostics: stream.parser.diagnostics.empty(),
            },
        }
    };
    if selected {
        (stopped.recovered, stopped.matches) = (None, Some(matches));
    } else if parts {
        stopped.recovered = None;
    }
    if let Some(report) = &mut stopped.diagnostics {
        report.scan_complete = scan_complete;
    }
    Some(stopped)
}

#[cfg(test)]
mod tests {
    use super::super::ValueStream;
    use crate::{AzaJsonParser, canonical_of};
    use alloc::{string::String, vec::Vec};

    #[cfg(feature = "select")]
    std::thread_local! {
        /// Reads every feed for parts, as a stream without [`AwaitedKeys`] does: the oracle.
        pub(super) static READS_EVERY_FEED: core::cell::Cell<bool> =
            const { core::cell::Cell::new(false) };
        /// How many values [`UndamagedParts`] read to their end.
        pub(super) static FINISHED: core::cell::Cell<usize> = const { core::cell::Cell::new(0) };
    }

    /// What a chunk found is lent from the held text, so nothing may move that text before it is taken:
    /// neither letting go of what was read, nor a record behind it whose awaited key has yet to arrive.
    #[test]
    #[cfg(feature = "select")]
    fn records_lend_what_stands_in_them_however_they_are_cut() {
        use crate::{AzaJsonFragment, AzaJsonPathSegment as Segment};
        use core::fmt::Write;
        let (mut text, mut wanted) = (String::new(), String::new());
        for nth in 0..400 {
            let long = "x".repeat(if nth % 90 == 89 { 5_000 } else { nth % 7 });
            let _ = writeln!(
                text,
                r#"{{"role": "user", "content": "message {nth}{long}", "at": {nth}}}"#
            );
            let _ = write!(wanted, "message {nth}{long}");
        }
        let parser = AzaJsonParser::default()
            .select(alloc::vec![alloc::vec![
                Segment::AnyDepth,
                Segment::Key("content".into())
            ]])
            .and_then(super::AzaJsonSelectedParser::fragments)
            .expect("a key");
        for size in [7, 52, 53, 1_000, 4_096, 9_999, 20_000, text.len()] {
            let mut stream = parser.stream_parser();
            let (mut given, mut ended) = (String::new(), 0);
            for chunk in text.as_bytes().chunks(size) {
                for item in stream.feed(crate::AzaJsonChunk::Bytes(chunk)) {
                    match item.expect("a fragment").value {
                        AzaJsonFragment::Data { text, .. } => {
                            given.push_str(text.as_str().expect("whole characters"));
                        }
                        AzaJsonFragment::End { .. } => ended += 1,
                        AzaJsonFragment::Start { path, .. } => assert_eq!(path.len(), 1),
                    }
                }
            }
            assert_eq!(stream.end().count(), 0, "by {size}");
            assert_eq!((given == wanted, ended), (true, 400), "by {size}");
        }
    }

    /// Escapes, runs of backslashes, quotes and line breaks at every place around the blocks.
    #[test]
    fn whole_blocks_of_a_string_are_those_no_byte_of_which_ends_it() {
        let slow = |text: &[u8]| {
            let (mut within, mut escaped) = (0, false);
            for block in text.as_chunks::<64>().0 {
                let mut next = escaped;
                for &b in block {
                    if b == b'\n' || b == b'"' && !next {
                        return (within, escaped);
                    }
                    next = b == b'\\' && !next;
                }
                (within, escaped) = (within + 64, next);
            }
            (within, escaped)
        };
        for put in [
            "\"",
            "\\\"",
            "\\\\\"",
            "\\\\",
            "\\\\\\\"",
            "\\\\\\\\\"",
            "\n",
            "\\\n",
            "\\n",
            "x",
        ] {
            for len in [0, 20, 63, 64, 65, 128, 200] {
                for at in 0..=len {
                    let text = "a".repeat(at) + put + &"b\\\"c".repeat((len - at) / 4) + "dé";
                    let text = text.as_bytes();
                    assert_eq!(
                        super::blocks_in_string(text),
                        slow(text),
                        "{put:?} {at} {len}"
                    );
                }
            }
        }
    }

    /// Blocks count as their bytes do, wherever a chunk ends.
    #[test]
    fn an_outline_is_the_same_by_blocks_and_by_bytes() {
        let mut texts: Vec<String> = INPUTS.iter().chain(DAMAGED).map(|&t| t.repeat(9)).collect();
        let text =
            "[{\"a\\\\\":\"\\\"\n {x\", \\\"b\": [\n\n\t `, {}]\r\n  {\"c\\\\\\\"\": 1}, \"\\\\\" ";
        for pad in 0..66 {
            texts.push("[[".repeat(9) + &" ".repeat(pad) + &text.repeat(5) + "]]]]\n{\"");
        }
        for text in &texts {
            let text = text.as_bytes();
            for step in [1, 7, 63, 64, 65, 200, text.len() + 1] {
                let [mut blocks, mut bytes, mut first] = [(); 3].map(|()| super::Outline {
                    nested: true,
                    ..super::Outline::default()
                });
                for to in (step..text.len() + step).step_by(step) {
                    let held = &text[..to.min(text.len())];
                    let due = blocks.count(held);
                    assert_eq!(due, bytes.count_bytes(held, usize::MAX), "{step}");
                    assert_eq!(
                        due,
                        first.count_to_first(held) | first.count(held),
                        "{step}"
                    );
                    let state = |o: &super::Outline| {
                        (
                            o.counted,
                            o.depth,
                            o.quoted,
                            o.escaped,
                            o.line_begun,
                            o.closed,
                            o.asked,
                            o.pending,
                            o.lists,
                            (o.broken, o.nested, if o.nested { o.deepest } else { 0 }),
                        )
                    };
                    assert_eq!(state(&blocks), state(&bytes), "{step}");
                    assert_eq!(state(&first), state(&bytes), "{step}");
                }
            }
        }
    }

    /// What a selected stream passes over unread has to be one value whose brackets match.
    #[cfg(feature = "select")]
    #[test]
    fn an_outline_tells_one_value_from_several_and_from_crossed_brackets() {
        let deep = |levels: usize| "[".repeat(levels) + "1" + &"]".repeat(levels);
        let long = "\"]}[{\",".repeat(40);
        let cases = [
            ("[1]".into(), true),
            (alloc::format!("[{long}{{\"a\":[1,{{}}]}}]"), true),
            (alloc::format!("[{long}{{\"a\":[1,{{]}}]}}]"), false),
            (alloc::format!("[{long}{{\"a\":1]]"), false),
            (alloc::format!("[{long}1}}"), false),
            (alloc::format!("[{long}1] [2]"), false),
            (alloc::format!("[{long}1]] [2]"), false),
            (alloc::format!("[{long}1"), false),
            (deep(31), true),
            (deep(65), false),
            (deep(200), false),
        ];
        for (text, one) in cases {
            for step in [1, 9, 64, 1000] {
                let mut outline = super::Outline {
                    nested: true,
                    ..super::Outline::default()
                };
                for to in (step..text.len() + step).step_by(step) {
                    outline.count(&text.as_bytes()[..to.min(text.len())]);
                }
                assert_eq!(outline.is_one_value(512), one, "{step}: {text}");
                assert!(!outline.is_one_value(0), "{step}: {text}");
            }
        }
    }

    /// Records one to a line, values between text, damage, and text that ends early.
    const INPUTS: &[&str] = &[
        "{\"a\":1}\n{\"b\":[1,2]}\n[true,null]\n",
        "\n\n  {\"a\":\"x\\ny\"}\r\n\t[1]\n\n",
        "{\"a\":1}\n{\"a\":}\n{\"c\":3}\n",
        "{\"a\":1}\n42\n{\"c\":3}\n",
        "{\"a\":1} {\"b\":2}\n{\"c\":3}\n",
        "{\n  \"a\": 1\n}\n{\"b\":2}\n",
        "{\"a\":1}\n{\"b\":2}",
        "{\"a\":1}\n{\"b\":",
        "noise {\"a\":1}\n",
        "",
        "{\"k\":\"é😀\"}\n[{\"x\":{}}]\n",
        "{\"a\":1}\n[1,/* note */2]\n{\"later\":true}\n",
        "{\"a\":\"abcdefgh\"}\n[truex]\n",
        "[0] {\"k\":1}\n[1] and [2]\n",
        "{\"a\":1} ,[2]\n[[1]] x\n",
        "[[]] \n[1,2] \n{} \n",
        "{\"a\":\"x}\n{\"b\":1}\n",
        "{\"a\":[1}}\n{\"b\":1}\n",
        "```json\n{\"a\":[1}}\n```\ndone",
        "{\"a\":1},{\"b\":2}\n",
    ];

    /// Damage whose reading rests on what follows, near and far.
    const DAMAGED: &[&str] = &[
        // A container without a key is read to be dropped, and a later name repeats an earlier one.
        r#"{"a":1, [2, [3], {"b":4}], "b":3, "__proto__":5, "a":6, "b":7}"#,
        r#"{"o":{"a":[1], [2, 3], "a":4}, "o":{"b":1 {"y":2} "b":3}}"#,
        // A string goes on behind its quote, so a container that was open there has closed.
        r#"[{"n":"a}",{"n":"b","a":2}]"#,
        r#"{"t":[,],"o":{,"k":1},"n":[[,2]],"a":1}"#,
        r#"{a: 1, 'b': "x", c: [True, None,], "d": "it's" "e": 2}"#,
        r#"{"a":"say "hi" now","b":"x \"y\" z","c":"a "b", c","d":1}"#,
        r#"{"a":"see {"b":1} here","c":"open {"d":[1,2","e":3}"#,
        r#"{"a":[1,{"b":2],"c":3},"d":[4,5}}"#,
        r#"{"rows":[[1,2]], [3,4]],"n":1}"#,
        "{\"a\":\"\\ud83d\\ude00 \\u0041\\x41\\u{1F600} \\n\\\\\",\"b\":'q\\'s'}",
        r#"{"a":ObjectId("5f"),"b":new Date(2020,0,1),"c":0xFF,"d":.5,"e":+1.,"f":1_000}"#,
        "{\"a\":\"one\" + \"two\",\"b\":\"\"\"three \"x\" four\"\"\",\"c\":“smart”}",
        "{\"a\":1 /* note */,\n# other\n\"b\":2 // end\n,\"c\":3}",
        r#"{"a":"lost,"b":2,"c":"next}"#,
        r#"{"a":1,"a":{"b":[1,2]},"a":[}"#,
        r#"[1,2,"k":3,"l":4]"#,
        r#"{"a":1},{"b":2},{"c":[3,'d']}"#,
        r#""a": 1, "b": [2, 3], "c": "d""#,
        r#"["a":1,"b":{"c":2}]"#,
        r#"{"a":(1,2,'x'),"b":tru,"c":nul,"d":"e"}"#,
        "{\"é\":\"日本\",\"b\":'日本語’s',c:\"…\"}",
        r#"{"a":"","b":""x"","c":"y""}"#,
    ];

    /// Inputs a view of the part before may show another way.
    const TURNS: &[&str] = &[
        // A closer that belongs to another bracket, and text that changes what it means.
        r#"{"a":[1},"b":[1,[2,{"c":"it's long, 안녕} goes on"}]]]"#,
        r#"{"a":[1},"b,{"c":"long text}"#,
        r#"{"a":{"b":1],"c":"text ] here","d":[1,2]}}"#,
        // An escape right before a quote that waits for what follows.
        r#"[{"a" 1},{"n":"ta\ud800],"n more\u0041b"}]"#,
        // JSON behind damage, which a shown value grows by.
        GROWS,
        // Text that starts as JSON and turns out to be something else.
        r#"[{"a" 1},{"b":true story,"c":12 b,"d":"x" y","e":[1,,2],"f":nul}]"#,
    ];

    const GROWS: &str = r#"[{"a" 1},{"b":true ,"it's":[null, -1.5e3 ,{}, [ ]],"\u00e9\n":"t\"x\u00e9\\y" , "":""},"z"]"#;

    /// Each value of `text` by its path, read whole.
    #[cfg(feature = "select")]
    fn whole_values(options: &AzaJsonParser, text: &str) -> Vec<String> {
        let mut values: Vec<_> = everything(options)
            .parse_many(text)
            .filter_map(Result::ok)
            .map(|item| value_line(&item.value))
            .collect();
        values.sort();
        values
    }

    #[cfg(feature = "select")]
    fn everything(options: &AzaJsonParser) -> crate::AzaJsonSelectedParser {
        let any = alloc::vec![crate::AzaJsonPathSegment::AnyDepth];
        options.clone().select(alloc::vec![any]).expect("selector")
    }

    #[cfg(feature = "select")]
    fn value_line(found: &crate::AzaJsonMatch<'_, crate::AzaJsonDocument<'_>>) -> String {
        value_line_of(found, 0)
    }

    /// What a match says, its place counted over text whose second chunk starts at `split`.
    #[cfg(feature = "select")]
    fn value_line_of(
        found: &crate::AzaJsonMatch<'_, crate::AzaJsonDocument<'_>>,
        split: usize,
    ) -> String {
        let (index, path) = (found.value_index, &found.path);
        let from_start = |at: crate::AzaJsonPosition| at.offset + at.chunk().unwrap_or(0) * split;
        let span = found.span;
        let span = span.map(|span| (from_start(span.start), from_start(span.end)));
        alloc::format!("{index} {path:?} {} {span:?}", canonical_of(&found.value))
    }

    /// Every value leaves once, as whole input has it, wherever the text is split.
    #[cfg(feature = "select")]
    #[test]
    fn values_handed_out_early_are_those_of_the_whole_text() {
        let mut wrong = Vec::new();
        for locations in [false, true] {
            let options = AzaJsonParser {
                locations,
                ..AzaJsonParser::default()
            };
            // A list handed out is closed for good, so rows after it are no part of it.
            let rows = r#"{"rows":[[1,2]], [3,4]],"n":1}"#;
            // Both quotes of a doubled pair are its source here, and one of each there. And here the
            // mistyped closer ends the inner list, there the end of the input does.
            let apart = [
                r#"{"a":"","b":""x"","c":"y""}"#,
                r#"{"a":1,"a":{"b":[1,2]},"a":[}"#,
            ];
            for text in INPUTS.iter().chain(DAMAGED) {
                if *text == rows || locations && apart.contains(text) {
                    continue;
                }
                // Read value by value, the first object hands its match out before the comma behind it
                // arrives, which then starts a value of its own instead of a list around both.
                let joined = locations && text.starts_with(r#"{"a":1},{"b":2}"#);
                let want = whole_values(&options, text);
                for at in (0..=text.len()).filter(|&at| text.is_char_boundary(at)) {
                    if joined && matches!(at, 7 | 8) {
                        continue;
                    }
                    let mut stream = everything(&options).occurrences().stream_parser();
                    let mut got = Vec::new();
                    let mut take = |item: crate::stream::AzaJsonSelectedStreamItem<'_>| {
                        if let Ok(item) = item {
                            got.push(value_line_of(&item.value, at));
                        }
                    };
                    stream.feed(&text[..at]).for_each(&mut take);
                    stream.feed(&text[at..]).for_each(&mut take);
                    stream.end().for_each(&mut take);
                    got.sort();
                    if got != want {
                        let only = |a: &Vec<String>, b: &Vec<String>| {
                            let lines = a.iter().filter(|line| !b.contains(line));
                            lines.cloned().collect::<Vec<_>>()
                        };
                        let (extra, lost) = (only(&got, &want), only(&want, &got));
                        wrong.push(alloc::format!("{text:?} at {at}\n  {extra:?}\n  {lost:?}"));
                        break;
                    }
                }
            }
        }
        assert!(wrong.is_empty(), "{}", wrong.join("\n"));
    }

    /// A root far longer than what a read keeps gives the values of a whole read: handed out early,
    /// or with their root under a bound that holds them all.
    #[cfg(feature = "select")]
    #[test]
    fn a_long_root_gives_the_selected_values_of_the_whole_text() {
        use crate::AzaJsonPathSegment as Segment;
        let key = |key: &str| Segment::Key(String::from(key).into());
        let filler = "lorem \\u00e9 ipsum, \\\"dolor\\\" sit ".repeat(200);
        let rows = |of: &str| {
            let rows = (0..300).map(|n| of.replace('#', &alloc::format!("{n}")));
            rows.collect::<Vec<_>>().join(",\n")
        };
        let texts = [
            alloc::format!(
                r#"{{"rows":[{}],"text":"{filler}","n":1.50}}"#,
                rows(r#"{"id":#,"name":"row #","tags":["a","b\n#"],"deep":{"id":[#,{"x":null}]}}"#)
            ),
            alloc::format!(
                "{{'rows':[{},],text:'{filler}',\"n\":0x10",
                rows("{id:#,name:'row #',tags:['a',\"b\" 'c'],deep:{id:[#,{x:None}]}}")
            ),
            alloc::format!(
                r#"[{},"{filler}",{{"n":2,"rows":[[1],[{filler_plain}]]}}]"#,
                rows(r#"[#,[#,"x"],{"n":#}]"#),
                filler_plain = rows("[#]")
            ),
        ];
        let any = || Segment::AnyDepth;
        let selections = [
            alloc::vec![alloc::vec![any(), key("id")]],
            alloc::vec![alloc::vec![key("rows"), Segment::Index(257)]],
            alloc::vec![alloc::vec![key("text")], alloc::vec![key("n")]],
            alloc::vec![alloc::vec![any(), Segment::Index(1)]],
            alloc::vec![alloc::vec![Segment::Index(299), Segment::Index(1)]],
            alloc::vec![
                alloc::vec![any(), key("n")],
                alloc::vec![Segment::Index(300)]
            ],
            alloc::vec![alloc::vec![any(), key("rows"), any(), Segment::Index(1)]],
        ];
        for text in &texts {
            for paths in &selections {
                let whole = |options: AzaJsonParser| options.select(paths.clone()).expect("paths");
                let lines = |options, early| {
                    let parser = whole(options);
                    let mut stream = parser.stream_parser();
                    if early {
                        stream = stream.occurrences();
                    }
                    let mut got = Vec::new();
                    let mut take = |item: crate::stream::AzaJsonSelectedStreamItem<'_>| {
                        got.push(value_line(&item.expect("a value").value));
                    };
                    let mut rest = text.as_str();
                    while !rest.is_empty() {
                        let to = (701..rest.len()).find(|&at| rest.is_char_boundary(at));
                        let (chunk, later) = rest.split_at(to.unwrap_or(rest.len()));
                        stream.feed(chunk).for_each(&mut take);
                        rest = later;
                    }
                    stream.end().for_each(&mut take);
                    got.sort();
                    got
                };
                let mut want: Vec<_> = whole(AzaJsonParser::default())
                    .parse_many(text.as_str())
                    .map(|item| value_line(&item.expect("a value").value))
                    .collect();
                want.sort();
                let bounded = AzaJsonParser {
                    max_retained: core::num::NonZeroUsize::new(1 << 20).expect("positive"),
                    ..AzaJsonParser::default()
                };
                assert_eq!(lines(bounded, false), want, "bounded {paths:?}");
                assert_eq!(
                    lines(AzaJsonParser::default(), true),
                    want,
                    "early {paths:?}"
                );
            }
        }
    }

    /// A string made of all that may keep its end in doubt or a character in halves leaves in pieces
    /// that make up its value, however the bytes come.
    #[cfg(feature = "select")]
    #[test]
    fn pieces_of_text_in_doubt_make_up_its_value() {
        use crate::AzaJsonFragment as Fragment;
        const PARTS: [&str; 32] = [
            "'",
            "'",
            "\\u4e2d",
            "\\u00e9",
            "\\ud83d\\ude00",
            "\\ud83d",
            "\\\"",
            "\\n",
            "\\\\",
            ",",
            "}",
            "]",
            ")",
            "(",
            "/",
            "/*",
            "*/",
            "{",
            "[",
            " ",
            "  ",
            "a",
            "word",
            "中",
            "😀",
            "\u{a0}",
            ":",
            "x: ",
            "1",
            ";",
            "\\",
            "\n",
        ];
        let options = AzaJsonParser::default();
        let paths = alloc::vec![alloc::vec![crate::AzaJsonPathSegment::Key("a".into())]];
        let parser = options.clone().select(paths).expect("paths");
        let parser = parser.fragments().expect("scalars");
        let mut seed = 7_u64;
        let mut below = |most: usize| {
            seed = seed.wrapping_mul(0x5851_F42D_4C95_7F2D).wrapping_add(1);
            (seed >> 33) as usize % most
        };
        for _ in 0..2000 {
            let body: String = (0..=below(9)).map(|_| PARTS[below(PARTS.len())]).collect();
            let end = ["\",\"b\":1}", "\"}", "\", \"b\": \"y\"}"][below(3)];
            let text = alloc::format!("{{\"a\":\"{body}{end}");
            let whole = options.parse(text.as_str()).expect("an object").value;
            let Some(crate::AzaJson::String(want)) = whole.root().get("a") else {
                panic!("{text}");
            };
            let want: Vec<u16> = want.code_units().collect();
            for step in 0..text.len() + 9 {
                let bytes = text.as_bytes();
                let chunks: Vec<_> = match step.checked_sub(text.len()) {
                    None => alloc::vec![&bytes[..step], &bytes[step..]],
                    Some(most) => bytes.chunks(most + 1).collect(),
                };
                let mut got = Vec::new();
                let mut take = |item: crate::stream::AzaJsonFragmentStreamItem<'_>| {
                    if let Ok(Fragment::Data { text, .. }) = item.map(|item| item.value) {
                        got.extend(text.code_units());
                    }
                };
                let mut stream = parser.stream_parser();
                for chunk in chunks {
                    stream.feed(chunk).for_each(&mut take);
                }
                stream.end().for_each(&mut take);
                assert_eq!(got, want, "{text:?} {step}");
            }
        }
    }

    /// The pieces of each scalar make up the whole one, wherever the text is split.
    #[cfg(feature = "select")]
    #[test]
    fn pieces_make_up_the_scalars_of_the_whole_text() {
        use crate::AzaJsonFragment as Fragment;
        let mut wrong = Vec::new();
        let options = AzaJsonParser::default();
        for text in INPUTS.iter().chain(DAMAGED) {
            let strings: Vec<_> = everything(&options)
                .parse_many(*text)
                .filter_map(Result::ok)
                .map(|item| item.value)
                .filter(|found| canonical_of(&found.value).starts_with('"'))
                .collect();
            let mut want: Vec<String> = strings
                .iter()
                .map(|found| {
                    let text: String =
                        serde_json::from_str(&canonical_of(&found.value)).expect("a string");
                    alloc::format!("{} {:?} {text:?}", found.value_index, found.path)
                })
                .collect();
            want.sort();
            let paths: Vec<_> = strings
                .iter()
                .map(|found| {
                    let steps = found.path.iter();
                    steps
                        .map(|step| match step {
                            crate::AzaJsonPathStep::Key(key) => {
                                crate::AzaJsonPathSegment::Key(key.clone().into_owned())
                            }
                            crate::AzaJsonPathStep::Index(at) => {
                                crate::AzaJsonPathSegment::Index(*at)
                            }
                        })
                        .collect::<Vec<_>>()
                })
                .collect();
            let parser = options
                .clone()
                .select(paths)
                .expect("paths")
                .fragments()
                .expect("scalars");
            for at in (0..=text.len()).filter(|&at| text.is_char_boundary(at)) {
                let mut stream = parser.stream_parser();
                let (mut got, mut open) = (Vec::new(), None::<(String, String)>);
                let input = *text;
                let mut take = |item: crate::stream::AzaJsonFragmentStreamItem<'_>| match item
                    .map(|item| item.value)
                {
                    Ok(Fragment::Start {
                        value_index, path, ..
                    }) => {
                        open = Some((alloc::format!("{value_index} {path:?}"), String::new()));
                    }
                    Ok(Fragment::Data { text, .. }) => {
                        let open = open.as_mut().expect("begun");
                        assert!(text.as_str().is_some(), "{text:?} {input:?} at {at}");
                        open.1.push_str(text.as_str().unwrap_or_default());
                    }
                    Ok(Fragment::End { scalar, .. }) => {
                        let (path, text) = open.take().expect("begun");
                        if scalar == Some(crate::AzaJsonScalarKind::String) {
                            got.push(alloc::format!("{path} {text:?}"));
                        }
                    }
                    Err(_) => {}
                };
                stream.feed(&text[..at]).for_each(&mut take);
                stream.feed(&text[at..]).for_each(&mut take);
                stream.end().for_each(&mut take);
                got.sort();
                if got != want {
                    wrong.push(alloc::format!("{text:?} at {at}\n  {got:?}\n  {want:?}"));
                    break;
                }
            }
        }
        assert!(wrong.is_empty(), "{}", wrong.join("\n"));
    }

    /// Each feed gives what it gives when every feed is read, however the text arrives.
    #[cfg(feature = "select")]
    #[test]
    fn waiting_for_a_key_delays_no_part() {
        use crate::{AzaJsonChunk, AzaJsonPathSegment as Segment};
        let long = alloc::format!(
            "{{\"x\":\"{}\",\"a\":{{\"b\":\"{}\"}},\"c\":[{{\"a\":\"y\"}},2],\"d\":{{\"a\":\"{}\"}}}}\n{{\"a\":7}}",
            "lorem ".repeat(1500),
            "ipsum it’s, it's {x}\\n é, \\t\\\\ \\/ \\\"q\\\", \\u00e9 \\\"\\uD83D\\uDE00\\\", {\\\"k\\\": \\\"v\\\"}, it\\\"s\\\"\\n ".repeat(300),
            // The arguments of a tool: an escape every few bytes.
            "{\\\"path\\\":\\\"a/b\\\",\\\"n\\\":[1, 2],\\\"t\\\":\\\"C:\\\\\\\\d\\\\n\\\"}\\n".repeat(250)
        );
        let check = |options: &AzaJsonParser, key: &'static str, sizes: &[usize], source: bool| {
            // What a setting acts on: a key that is dangerous, spelled with an escape too.
            const MET: [&str; 3] = [
                "see {a: \"b\", \"\\u0061\": 1, 'a' : tru",
                r#"{"a":"x","b":{"__proto__":{"a":"y"},"a":"z"},"c":"w"}"#,
                r#"{"a":"x","\u005f_proto__":{"a":"y"},"c":{"a":["z"]}}"#,
            ];
            let inputs = INPUTS.iter().chain(DAMAGED).chain(&MET).copied();
            // Whether values joined by commas are a list rests on how much of them came at once, and
            // only a caller who stops at an error sees which it was.
            let stops = options.fail_fast || options.max_errors != core::num::NonZeroUsize::MAX;
            let inputs = inputs.filter(|text| !(stops && text.starts_with("{\"a\":1},")));
            for text in inputs.chain([&*long]) {
                let parser = options.clone();
                let parser = parser.select(alloc::vec![alloc::vec![
                    Segment::AnyDepth,
                    Segment::Key(key.into())
                ]]);
                let mut parser = parser.expect("a key").fragments().expect("scalars");
                parser.sourcing = source;
                type Item<'a> = crate::stream::AzaJsonFragmentStreamItem<'a>;
                let kept = |item: Item<'_>| -> Item<'static> {
                    item.map(|piece| piece.map(|value| value.into_owned()))
                };
                // How a feed's text is cut into pieces is no promise.
                let told = |items: Vec<crate::stream::AzaJsonFragmentStreamItem<'static>>| {
                    let mut told = String::new();
                    let mut going = false;
                    for item in items {
                        if let Ok(crate::AzaJsonSuccess {
                            value: crate::AzaJsonFragment::Data { text, .. },
                            ..
                        }) = &item
                        {
                            told.push_str(if going { "" } else { "text " });
                            told.push_str(text.as_str().expect("no half of a character"));
                            going = true;
                        } else {
                            told.push_str(&alloc::format!("; {item:?}; "));
                            going = false;
                        }
                    }
                    told
                };
                let units: Vec<u16> = text.encode_utf16().collect();
                let read = |every: bool, form: usize, sizes: &[usize]| {
                    READS_EVERY_FEED.with(|reads| reads.set(every));
                    let mut stream = parser.stream_parser();
                    READS_EVERY_FEED.with(|reads| reads.set(false));
                    let (mut given, mut at) = (Vec::new(), 0);
                    let len = if form == 2 { units.len() } else { text.len() };
                    for &size in sizes.iter().cycle() {
                        if at == len {
                            break;
                        }
                        let mut to = len.min(at + size);
                        while form == 0 && !text.is_char_boundary(to) {
                            to += 1;
                        }
                        // Bytes and units part within a character too.
                        let fed = stream.feed(match form {
                            0 => AzaJsonChunk::Text(&text[at..to]),
                            1 => AzaJsonChunk::Bytes(&text.as_bytes()[at..to]),
                            _ => AzaJsonChunk::Utf16(&units[at..to]),
                        });
                        given.push(told(fed.map(kept).collect()));
                        at = to;
                    }
                    given.push(told(stream.end().collect()));
                    given
                };
                // The oracle reads all of it at each feed, so two sizes that part characters do.
                let forms = if matches!(sizes[0], 2 | 5) { 3 } else { 1 };
                for form in 0..forms {
                    let (got, want) = (read(false, form, sizes), read(true, form, sizes));
                    // However long the text before it was read in tokens.
                    let named = text.len() == long.len() && key == "a" && sizes == [1] && form == 0;
                    if let Some(at) = text.find("y\"}").filter(|_| named) {
                        let at = text[..at].chars().count();
                        assert_ne!(want[at], "", "held back to the end");
                    }
                    for (feed, (got, want)) in got.iter().zip(&want).enumerate() {
                        assert_eq!(
                            got, want,
                            "{key} in {text:.200} by {sizes:?}, form {form}, feed {feed}, source {source}"
                        );
                    }
                }
            }
        };
        // Side by side: one after another they take longer than all other tests together.
        let default = AzaJsonParser::default();
        let set = met_at_a_place();
        std::thread::scope(|threads| {
            for key in ["a", "b", "c", "content"] {
                for sizes in [&[1][..], &[2, 3], &[5, 1, 9], &[64], &[4096]] {
                    let default = &default;
                    threads.spawn(move || check(default, key, sizes, false));
                    if matches!(key, "a" | "b") {
                        threads.spawn(move || check(default, key, sizes, true));
                    }
                }
            }
            for options in &set {
                for sizes in [&[1][..], &[2, 3], &[64]] {
                    threads.spawn(move || check(options, "a", sizes, false));
                }
            }
        });
    }

    /// A match leaves with the feed that ends it and carries the report asked for, as when recovery
    /// reads every feed.
    #[cfg(feature = "select")]
    #[test]
    fn early_matches_are_those_recovery_hands_out() {
        use crate::AzaJsonPathSegment as Segment;
        let filtered = [false, true].map(|object_only| AzaJsonParser {
            object_only,
            locations: true,
            diagnostics: crate::AzaJsonDiagnosticsMode::On,
            ..AzaJsonParser::default()
        });
        let needs = ["", "a", "b"].map(|key| AzaJsonParser {
            object_only: true,
            required_keys: match key {
                "" => alloc::vec![],
                key => alloc::vec![key.into()],
            },
            ..AzaJsonParser::default()
        });
        let set = met_at_a_place();
        const ROOTS: [&str; 3] = [
            "[{\"a\":1}]\n{\"a\":[2,{\"b\":3,\"c\":4}]}\n{\"b\":{\"a\":5}}\n",
            "{\"a\":{\"x\":[1],\"y\":{\"d\":2,\"a\":3}}}\n[7]\n{\"a\":8}",
            "{\"a\":{\"x\":1}}\n{\"a\":2,}\n{\"a\":{\"b\":\"\\u0061\"}}\n",
        ];
        let check = |options: &AzaJsonParser, size: usize| {
            let stops = options.fail_fast || options.max_errors != core::num::NonZeroUsize::MAX;
            let texts = INPUTS.iter().chain(DAMAGED).chain(&ROOTS);
            for text in texts.filter(|text| !(stops && text.starts_with("{\"a\":1},"))) {
                let path = alloc::vec![Segment::AnyDepth, Segment::Key("a".into())];
                let parser = options.clone().select(alloc::vec![path]).expect("a key");
                let parser = parser.occurrences();
                let read = |every: bool| {
                    READS_EVERY_FEED.with(|reads| reads.set(every));
                    let mut stream = parser.stream_parser();
                    READS_EVERY_FEED.with(|reads| reads.set(false));
                    let told = |item: crate::AzaJsonSelectedStreamItem<'_>| match item {
                        Ok(found) => alloc::format!(
                            "{} {:?} {} {:?} {:?}",
                            found.value.value_index,
                            found.value.path,
                            canonical_of(&found.value.value),
                            found.value.span,
                            found.diagnostics,
                        ),
                        Err(failed) => alloc::format!("{failed:?}"),
                    };
                    let chunks = text.as_bytes().chunks(size);
                    let mut given: Vec<Vec<_>> = chunks
                        .map(|chunk| stream.feed(chunk).map(told).collect())
                        .collect();
                    given.push(stream.end().map(told).collect());
                    given
                };
                let (got, want) = (read(false), read(true));
                assert_eq!(got.concat(), want.concat(), "{text} by {size}: {options:?}");
                // Behind damage the closer of a root may wait for what follows it.
                let (mut given, mut due) = (0, 0);
                for (feed, (got, want)) in got.iter().zip(&want).enumerate() {
                    given += got.len();
                    assert!(given >= due, "{text} by {size}, feed {feed}: {options:?}");
                    due += want.len();
                }
            }
        };
        std::thread::scope(|threads| {
            for options in set.iter().chain(&filtered).chain(&needs) {
                for size in [1, 3, 16, 64] {
                    threads.spawn(move || check(options, size));
                }
            }
        });
    }

    /// Whichever reader takes the first values, the limit counts the errors behind them.
    #[test]
    fn an_error_limit_stops_at_the_same_error_at_every_feed_size() {
        use crate::{AzaJsonParseFailure, AzaJsonStreamParser};
        let text = "{\"a\":1}\n{\"a\":2,\"b\":}\n{\"a\":3}\n{\"a\":}\n{\"a\":4}\n{\"a\":}\n";
        for allowed in 1..=3 {
            let parser = AzaJsonParser {
                max_errors: core::num::NonZeroUsize::new(allowed).expect("positive"),
                ..AzaJsonParser::strict()
            };
            let told = |size: usize, call: u8| {
                let mut failed = 0;
                macro_rules! run {
                    ($stream:expr) => {{
                        let mut stream = $stream;
                        for chunk in text.as_bytes().chunks(size) {
                            for item in stream.feed(chunk) {
                                failed += usize::from(item.is_err_and(|item| {
                                    !matches!(item.failure, AzaJsonParseFailure::StreamClosed)
                                }));
                            }
                        }
                    }};
                }
                #[cfg(feature = "select")]
                let picks = || {
                    use crate::AzaJsonPathSegment as Segment;
                    let path = alloc::vec![Segment::AnyDepth, Segment::Key("a".into())];
                    parser.clone().select(alloc::vec![path]).expect("a key")
                };
                match call {
                    0 => run!(AzaJsonStreamParser::new(parser.clone())),
                    1 => run!(AzaJsonStreamParser::new(parser.clone()).viewed()),
                    #[cfg(feature = "select")]
                    2 => run!(picks().stream_parser()),
                    #[cfg(feature = "select")]
                    3 => run!(picks().fragments().expect("scalars").stream_parser()),
                    #[cfg(feature = "select")]
                    _ => run!(picks().occurrences().stream_parser()),
                    #[cfg(not(feature = "select"))]
                    _ => return allowed,
                }
                failed
            };
            for size in 1..=text.len() {
                for call in 0..5 {
                    assert_eq!(told(size, call), allowed, "call {call} by {size}");
                }
            }
        }
    }

    /// Settings that act on damage, on a key or past a size, and on no other text.
    #[cfg(feature = "select")]
    fn met_at_a_place() -> Vec<AzaJsonParser> {
        let default = AzaJsonParser::default;
        let most = |most| core::num::NonZeroUsize::new(most).expect("positive");
        alloc::vec![
            AzaJsonParser::strict(),
            AzaJsonParser {
                max_errors: most(2),
                ..default()
            },
            AzaJsonParser {
                fail_fast: true,
                ..default()
            },
            AzaJsonParser {
                max_buffer: most(1 << 12),
                ..default()
            },
            AzaJsonParser {
                max_scalar: most(1 << 12),
                ..default()
            },
            AzaJsonParser {
                max_retained: most(1 << 12),
                ..default()
            },
            AzaJsonParser::llm_full(),
            AzaJsonParser {
                on_dangerous_key: crate::AzaJsonDangerousKeyPolicy::Reject,
                ..default()
            },
            AzaJsonParser {
                diagnostics: crate::AzaJsonDiagnosticsMode::On,
                ..default()
            },
            // Inside what is selected, around it and beside it.
            AzaJsonParser {
                skip: ["b", "x", "d"]
                    .map(|key| {
                        use crate::AzaJsonPathSegment as Segment;
                        alloc::vec![Segment::AnyDepth, Segment::Key(key.into())]
                    })
                    .into(),
                ..default()
            },
        ]
    }

    /// Recovery gives the same fragments at many times the cost, so only this shows that it had to.
    #[cfg(feature = "select")]
    #[test]
    fn fragments_of_undamaged_text_need_no_recovery() {
        use crate::{AzaJsonChunk, AzaJsonPathSegment as Segment};
        let text = concat!(
            r#"{"id": 1234567, "name": "a \"b\" \u00e9 \uD83D\uDE00 it's", "ok": true, "x": [1.5e3, null, "c"]}"#,
            "\n",
            r#"[{"id":-1,"name":"é, \\"},{"name":[false,{"name":12.75}],"":""},{"n\u0061me":"","s":"y"}]"#,
            "\n{\n  \"list\": [\n    {\"name\": true},\n    {}, []\n  ]\n}\n",
        );
        // A selected list is an error of its own, which some settings stop at.
        let scalars = text.replace(
            r#""name":[false,{"name":12.75}]"#,
            r#""name":false,"o":{"name":12.75}"#,
        );
        let mut options = alloc::vec![(text, AzaJsonParser::default())];
        options.extend(met_at_a_place().into_iter().map(|one| (&*scalars, one)));
        let runs = (1..=text.len()).flat_map(|size| options.iter().map(move |one| (size, one)));
        for (size, (text, options)) in runs {
            let parser = options
                .clone()
                .select(alloc::vec![alloc::vec![
                    Segment::AnyDepth,
                    Segment::Key("name".into())
                ]])
                .and_then(super::AzaJsonSelectedParser::fragments)
                .expect("a key");
            let mut stream = parser.stream_parser();
            FINISHED.with(|finished| finished.set(0));
            let mut given = 0;
            for chunk in text.as_bytes().chunks(size) {
                given += stream.feed(AzaJsonChunk::Bytes(chunk)).count();
            }
            given += stream.end().count();
            assert_eq!(
                FINISHED.with(core::cell::Cell::get),
                3,
                "by {size}: {options:?}"
            );
            assert!(given > 6, "by {size}: {options:?}");
        }
    }

    /// A selected list is no scalar, and may close and be let go before the values after it are
    /// walked.
    #[cfg(feature = "select")]
    #[test]
    fn a_long_selected_list_is_refused_once() {
        use crate::AzaJsonPathSegment as Segment;
        // One long run of letters, as in a transcript.
        let mut seed = 0x7a11_u32;
        let mut words = String::new();
        while words.len() < 32_000 {
            seed = seed.wrapping_mul(1_664_525).wrapping_add(1_013_904_223);
            match (seed >> 16) % 1000 {
                0..=7 => words.push_str("\\n"),
                8 => words.push_str("\\\""),
                9 => words.push_str("\\\\"),
                10 => words.push('é'),
                at => words.push(char::from(b'a' + (at % 26) as u8)),
            }
        }
        let text = alloc::format!(
            r#"{{"type":"user","uuid":"7f1c2a90-55e1-4c1b-9d3e-0a8b6c4d2e10","message":{{"role":"user","content":[{{"type":"tool_result","is_error":false,"content":"{words}"}}]}}}}"#
        );
        for path in [
            alloc::vec![Segment::AnyDepth, Segment::Key("content".into())],
            alloc::vec![
                Segment::Key("message".into()),
                Segment::Key("content".into())
            ],
        ] {
            let parser = AzaJsonParser::default()
                .select(alloc::vec![path.clone()])
                .expect("path");
            let parser = parser.fragments().expect("fragments");
            for size in [512, 4096, usize::MAX] {
                let mut stream = parser.stream_parser();
                let mut got = Vec::new();
                for chunk in text.as_bytes().chunks(size) {
                    for item in stream.feed(chunk) {
                        got.push(alloc::format!("{:?}", item.map(|item| item.value)));
                    }
                }
                got.extend(
                    stream
                        .end()
                        .map(|item| alloc::format!("{:?}", item.map(|i| i.value))),
                );
                // A list is no scalar. What is selected in it is told on its own.
                let refused = got.iter().filter(|got| got.contains("NonScalarSelection"));
                assert_eq!(refused.count(), 1, "{size} {got:?}");
                let inner = got.iter().filter(|got| got.contains("Start"));
                let inside = usize::from(path[0] == Segment::AnyDepth);
                assert_eq!(inner.count(), inside, "{size} {got:?}");
                assert_eq!(got.len() > 1, inside == 1, "{size} {got:?}");
            }
        }
    }

    /// Texts that hold what `safe_text` takes out, spelled and escaped, in keys and values, behind
    /// damage too.
    const HIDDEN: &[&str] = &[
        "{\"a\u{200b}b\": \"x\u{200d}y\u{7f} z\", \"c\": [\"\u{feff}\", \"\\u200bq\\b\\n\"]}",
        "{a: 1, \"b\u{202e}\": \"👩\u{200d}💻 and \u{ad}more\", \"c\": {\"d\u{85}\": \"…—\"}}",
        "{\"a\": \"lone \\ud83d half\", 'b': 'it\u{2066}'}",
    ];

    /// What a view shows when `text` arrived in `pieces`, a view asked for after each.
    fn shown<'t>(
        (options, apart): (&AzaJsonParser, bool),
        pieces: impl IntoIterator<Item = &'t str>,
    ) -> Vec<Option<String>> {
        let mut stream = ValueStream::new(options.clone());
        if let Some(held) = stream.held.as_mut().filter(|_| apart) {
            held.keep_apart();
        }
        let mut read = 0;
        pieces
            .into_iter()
            .map(|piece| {
                read += stream.feed(piece).count();
                super::look(&mut stream)?;
                let held = stream.held.as_ref()?;
                held.arrived().map(|arrived| {
                    alloc::format!(
                        "{read} {} {:?} open {} {:?}",
                        canonical_of(&arrived.value),
                        held.completion().expect("shown"),
                        arrived.open,
                        arrived.pending.is_some(),
                    )
                })
            })
            .collect()
    }

    /// Short records are found and read without the reader that looks for damage, at every pair of
    /// splits, and one that holds damage or shares its line goes to that reader.
    #[test]
    fn short_records_leave_at_their_closers() {
        const CLEAN: &str =
            "{\"a\":\"x\\\\\\\" \"}\n[1,{\"b\":[]}]\r\n{\"é\":[\n {\"c\":2},\n {}]}\n{\"d\":4}\n";
        /// Every setting, so that a new one cannot be left out.
        fn settings() -> Vec<AzaJsonParser> {
            let AzaJsonParser {
                diagnostics: _,
                locations,
                max_depth: _,
                fail_fast: _,
                on_dangerous_key: _,
                duplicate_keys: _,
                null_prototype,
                custom_dangerous_keys: _,
                recover: _,
                max_errors: _,
                max_diagnostics: _,
                max_buffer: _,
                max_scalar: _,
                max_retained: _,
                exact_numbers,
                keep_script_escapes,
                safe_text,
                for_writing,
                object_only,
                required_keys: _,
                skip: _,
                repair_broken,
                cut_suffix: _,
                schemas: _,
                numbers: _,
            } = AzaJsonParser::default();
            let some = core::num::NonZeroUsize::new(1 << 12).expect("positive");
            let of = |set: fn(&mut AzaJsonParser)| {
                let mut parser = AzaJsonParser::default();
                set(&mut parser);
                parser
            };
            let flags = [
                locations,
                null_prototype,
                exact_numbers,
                keep_script_escapes,
            ];
            assert!(!flags.contains(&true) && !(safe_text || for_writing || object_only));
            assert!(repair_broken);
            alloc::vec![
                of(|_| {}),
                of(|p| p.locations = true),
                AzaJsonParser {
                    max_depth: some,
                    ..of(|_| {})
                },
                of(|p| p.on_dangerous_key = crate::AzaJsonDangerousKeyPolicy::Drop),
                of(|p| p.on_dangerous_key = crate::AzaJsonDangerousKeyPolicy::Reject),
                of(|p| p.duplicate_keys = crate::AzaJsonDuplicateKeys::Resolve),
                of(|p| p.null_prototype = true),
                of(|p| p.recover = crate::AzaJsonRecoverSwitches::NONE),
                AzaJsonParser {
                    max_buffer: some,
                    ..of(|_| {})
                },
                AzaJsonParser {
                    max_scalar: some,
                    ..of(|_| {})
                },
                AzaJsonParser {
                    max_retained: some,
                    ..of(|_| {})
                },
                of(|p| p.exact_numbers = true),
                of(|p| p.numbers = crate::AzaJsonNumbers::WHILE_PARSING),
                of(|p| p.keep_script_escapes = true),
                of(|p| p.safe_text = true),
                of(|p| p.for_writing = true),
                of(|p| p.repair_broken = false),
                of(|p| p.cut_suffix = "…".into()),
            ]
        }
        const DAMAGED: &str = "{\"a\":1}\n{\"b\":2]\n{\"c\":\"3}\n{\"d\":4},{\"e\":5}\n{\"f\":6}\n[]\n{\"g\":\"}\"}\nwords\n{f:7}\n";
        let texts = settings().into_iter().map(|parser| (CLEAN, true, parser));
        for (text, clean, parser) in texts.chain([(DAMAGED, false, AzaJsonParser::default())]) {
            let items = parser.parse_many(text).flatten();
            let whole: Vec<String> = items.map(|item| canonical_of(&item.value)).collect();
            let ends: Vec<usize> = (1..text.len())
                .filter(|&at| text.is_char_boundary(at))
                .collect();
            for &one in &ends {
                for &two in ends.iter().filter(|&&two| two > one) {
                    let mut stream = ValueStream::new(parser.clone());
                    stream.held.as_mut().expect("held").keep_apart();
                    let mut got = Vec::new();
                    for piece in [&text[..one], &text[one..two], &text[two..]] {
                        got.extend(
                            stream
                                .feed(piece)
                                .flatten()
                                .map(|item| canonical_of(&item.value)),
                        );
                        let held = stream.held.as_ref().expect("held");
                        assert!(!clean || held.record.stands, "{one} {two}");
                    }
                    got.extend(stream.end().flatten().map(|item| canonical_of(&item.value)));
                    assert_eq!(got, whole, "{one} {two}");
                }
            }
        }
    }

    /// Records read without the reader that looks for damage are the values that reader gives, and none
    /// arrives with a later chunk, whatever stands between them. Behind damage both read on alike, but what
    /// a damaged value comes to may rest on where the chunks end, so there is none here.
    #[test]
    fn records_arrive_as_soon_as_from_the_reader_of_damage() {
        const RECORDS: &[&str] = &[
            "7",
            "-0.5",
            "1e3",
            "\"s\"",
            "\"a\\\"b\"",
            "\"\"",
            "[1]",
            "[]",
            "{}",
            "[1,2]",
            "[\"é\"]",
            "{\"a\":1}",
            "{\"b\":[{}]}",
            "true",
            "false",
            "null",
            "-12",
        ];
        const BETWEEN: &[&str] = &[
            "\n", "\n", "\n", "\n", "\r\n", "\n\n", ",", ",\n", " ", "", " \n ",
        ];
        let settings = [
            AzaJsonParser::default(),
            AzaJsonParser {
                object_only: true,
                ..AzaJsonParser::default()
            },
            AzaJsonParser {
                max_scalar: core::num::NonZeroUsize::new(5).expect("positive"),
                ..AzaJsonParser::default()
            },
            AzaJsonParser {
                locations: true,
                on_dangerous_key: crate::AzaJsonDangerousKeyPolicy::Drop,
                ..AzaJsonParser::default()
            },
        ];
        let mut seed = 11_u64;
        let mut below = |n: usize| {
            seed ^= seed << 13;
            seed ^= seed >> 7;
            seed ^= seed << 17;
            usize::try_from(seed % n as u64).expect("small")
        };
        let mut early = 0;
        for round in 0..std::env::var("ROUNDS").map_or(12_000, |n| n.parse().expect("a number")) {
            let mut text = String::new();
            for _ in 0..2 + below(6) {
                text += RECORDS[below(RECORDS.len())];
                text += BETWEEN[below(BETWEEN.len())];
            }
            let options = &settings[below(settings.len())];
            let stream = || {
                let mut stream = ValueStream::new(options.clone());
                stream.held.as_mut().expect("held").keep_apart();
                stream
            };
            let (mut records, mut all) = (stream(), stream());
            // No text is a record, nor a whole value on its own, for a stream that passes none.
            all.held.as_mut().expect("held").passes = 0;
            let show = |item: crate::AzaJsonStreamItem<'static>| match item {
                Ok(success) => {
                    alloc::format!("{} {:?}", canonical_of(&success.value), success.span)
                }
                Err(failed) => alloc::format!("{:?}", core::mem::discriminant(&failed.failure)),
            };
            let (mut got, mut expected) = (Vec::new(), Vec::new());
            let most = 1 + below(12);
            let (mut rest, mut cuts) = (text.as_str(), Vec::new());
            while !rest.is_empty() {
                let mut to = (1 + below(most)).min(rest.len());
                while !rest.is_char_boundary(to) {
                    to += 1;
                }
                let (piece, behind) = rest.split_at(to);
                rest = behind;
                if round % 5 == 0 {
                    let units: Vec<u16> = piece.encode_utf16().collect();
                    got.extend(records.feed(units.as_slice()).map(show));
                    expected.extend(all.feed(units.as_slice()).map(show));
                } else {
                    got.extend(records.feed(piece).map(show));
                    expected.extend(all.feed(piece).map(show));
                }
                cuts.push(piece);
                assert!(
                    got.len() >= expected.len(),
                    "{text:?} cut {cuts:?} late: {got:?} for {expected:?} {options:?}"
                );
                early += usize::from(records.held.as_ref().is_some_and(|held| held.record.stands));
            }
            got.extend(records.end().map(show));
            expected.extend(all.end().map(show));
            assert_eq!(got, expected, "{cuts:?} {options:?}");
        }
        assert!(early > 1000, "chunks read as records {early}");
    }

    /// Records without the awaited key go by unread, and what is behind them leaves no later and is
    /// from the same value, as when they are read.
    #[cfg(feature = "select")]
    #[test]
    fn records_nobody_awaits_go_by_and_delay_no_part() {
        use crate::AzaJsonPathSegment as Segment;
        const RECORDS: &[&str] = &[
            "7",
            "true",
            "-12",
            "\"s\"",
            "\"a\"",
            "[]",
            "[1]",
            "[1,2]",
            "{}",
            "{\"b\":[{}]}",
            "{\"b\":\"\\n\"}",
            "{\"b\":\"\\u0061\"}",
            "{\"a\":1}",
            "{\"b\":{\"a\":\"x\"}}",
            "{\"\\u0061\":2}",
            "{\"b\":1,}",
            "{\"b\":[1}",
            "and",
            "{\"b\":\"x}",
        ];
        const BETWEEN: &[&str] = &[
            "\n", "\n", "\n", "\n", "\n", "\r\n", "\n\n", " \n ", ",", ",\n", "\n,", " ",
        ];
        let parser = AzaJsonParser::default()
            .select(alloc::vec![alloc::vec![
                Segment::AnyDepth,
                Segment::Key("a".into())
            ]])
            .expect("a key");
        let fragments = parser.clone().fragments().expect("scalars");
        let matches = parser.occurrences();
        let mut seed = 29_u64;
        let mut below = |n: usize| {
            seed ^= seed << 13;
            seed ^= seed >> 7;
            seed ^= seed << 17;
            usize::try_from(seed % n as u64).expect("small")
        };
        let mut passed = 0;
        for _ in 0..std::env::var("ROUNDS").map_or(12_000, |n| n.parse().expect("a number")) {
            let mut text = String::new();
            // Damage is rare, or it hides what follows it.
            let damaged = below(3) == 0;
            let kinds = if damaged { RECORDS.len() } else { 15 };
            for _ in 0..2 + below(6) {
                text += RECORDS[below(kinds)];
                text += BETWEEN[below(if damaged { BETWEEN.len() } else { 8 })];
            }
            let (mut cuts, mut at, most) = (Vec::new(), 0, 1 + below(20));
            while at < text.len() {
                let to = text.len().min(at + 1 + below(most));
                cuts.push(&text[at..to]);
                at = to;
            }
            // Which brackets are values among damage rests on how much of them came at once.
            let told = |mut item: crate::stream::AzaJsonFragmentStreamItem<'_>| {
                if let Ok(piece) = &mut item
                    && let crate::AzaJsonFragment::Start { value_index, .. } = &mut piece.value
                    && damaged
                {
                    *value_index = 0;
                }
                alloc::format!("{item:?}")
            };
            let mut read = |passes: bool| {
                let (mut parts, mut whole) = (fragments.stream_parser(), matches.stream_parser());
                for stream in [&mut parts.0.stream, &mut whole.0.stream] {
                    let held = stream.held.as_mut().expect("held");
                    held.awaited.as_mut().expect("a key").passes &= passes;
                }
                let mut given = Vec::new();
                for cut in &cuts {
                    let left: Vec<_> = parts.feed(*cut).map(told).collect();
                    given.push(left);
                    if let Some(held) = &parts.0.stream.held {
                        passed += usize::from(held.record.stands && held.values.progress().0 > 0);
                    }
                }
                given.push(parts.end().map(told).collect());
                let show = |item: crate::AzaJsonSelectedStreamItem<'_>| match item {
                    Ok(found) => alloc::format!(
                        "{} {:?} {}",
                        found.value.value_index,
                        found.value.path,
                        canonical_of(&found.value.value)
                    ),
                    Err(failed) => alloc::format!("{failed:?}"),
                };
                let mut found: Vec<_> = cuts
                    .iter()
                    .flat_map(|cut| whole.feed(*cut).map(show).collect::<Vec<_>>())
                    .collect();
                found.extend(whole.end().map(show));
                // A match may leave before the comma that makes its record the first of a list.
                let ended = parts.0.stream.delivered;
                (given, (!damaged).then_some((found, ended)))
            };
            let ((got, got_whole), (want, want_whole)) = (read(true), read(false));
            if damaged && got.concat() != want.concat() {
                // What those read may have taken a value for the end of damage in front of it.
                let paths = |told: &str| told.split("path: ").nth(1).map(String::from);
                let all = matches.parse_many(&*text).flatten();
                let all: Vec<_> = all
                    .map(|found| alloc::format!("{:?}, ", found.value.path))
                    .collect();
                let starts: Vec<_> = got.concat().iter().filter_map(|told| paths(told)).collect();
                assert_eq!(starts.len(), all.len(), "{cuts:?}: {got:?} for {want:?}");
                let same = |(start, path): (&String, &String)| start.starts_with(path.as_str());
                assert!(
                    starts.iter().zip(&all).all(same),
                    "{cuts:?}: {starts:?} for {all:?}"
                );
                continue;
            }
            assert_eq!(got.concat(), want.concat(), "{cuts:?}");
            assert_eq!(got_whole, want_whole, "{cuts:?}");
            let (mut given, mut due) = (0, 0);
            for (feed, (got, want)) in got.iter().zip(&want).enumerate() {
                (given, due) = (given + got.len(), due + want.len());
                assert!(given >= due, "late at feed {feed}: {cuts:?}");
            }
        }
        assert!(passed > 1000, "feeds behind records that went by: {passed}");
    }

    #[test]
    fn indentation_between_values_is_linear() {
        let mut stream = crate::AzaJsonStreamParser::new(AzaJsonParser::default()).viewed();
        assert_eq!(stream.feed("[1,\n").count(), 0);
        assert!(stream.view().unwrap().is_some());
        super::LINE_BYTES.set(0);
        for _ in 0..1024 {
            assert_eq!(stream.feed(" ").count(), 0);
            assert!(stream.view().unwrap().is_some());
        }
        let visits = super::LINE_BYTES.get();
        assert_eq!(visits, 1024, "only new indentation needs inspection");
        assert_eq!(stream.feed("2]").count(), 1);
        assert_eq!(stream.end().count(), 0);
    }

    /// JSON behind damage is no reason to have recovery read on for each view.
    #[test]
    fn a_shown_value_grows_without_a_read() {
        grows_with(AzaJsonParser::default());
    }

    /// A setting that nothing in the text calls for takes no value to recovery, which reads each token
    /// 20 to 300 times slower.
    #[test]
    fn a_setting_the_text_never_meets_costs_no_read() {
        let default = AzaJsonParser::default;
        for parser in [
            AzaJsonParser {
                cut_suffix: "…".into(),
                ..default()
            },
            AzaJsonParser {
                duplicate_keys: crate::AzaJsonDuplicateKeys::Resolve,
                ..default()
            },
            AzaJsonParser {
                on_dangerous_key: crate::AzaJsonDangerousKeyPolicy::Drop,
                ..default()
            },
            AzaJsonParser {
                exact_numbers: true,
                ..default()
            },
            AzaJsonParser {
                safe_text: true,
                ..default()
            },
            AzaJsonParser {
                locations: true,
                ..default()
            },
            AzaJsonParser {
                keep_script_escapes: true,
                ..default()
            },
            AzaJsonParser {
                for_writing: true,
                ..default()
            },
            AzaJsonParser {
                max_buffer: core::num::NonZeroUsize::new(1 << 20).expect("positive"),
                ..default()
            },
            AzaJsonParser {
                max_scalar: core::num::NonZeroUsize::new(1 << 20).expect("positive"),
                ..default()
            },
            // A refusal that stands is no reason to read again either.
            AzaJsonParser {
                recover: default()
                    .recover
                    .without(crate::AzaJsonSwitchableRepair::MissingColon),
                ..default()
            },
            AzaJsonParser {
                fail_fast: true,
                ..default()
            },
            AzaJsonParser {
                max_retained: core::num::NonZeroUsize::new(1 << 20).expect("positive"),
                ..default()
            },
        ] {
            grows_with(parser);
        }
    }

    fn grows_with(parser: AzaJsonParser) {
        let mut stream = ValueStream::new(parser.clone());
        let mut grown = String::new();
        for (at, letter) in GROWS.char_indices() {
            stream
                .feed(&GROWS[at..at + letter.len_utf8()])
                .for_each(drop);
            super::look(&mut stream);
            if stream.held.as_ref().is_some_and(|held| held.has_grown()) {
                grown.push(letter);
            }
        }
        // From the first token behind the damage up to where the root ends.
        let behind = GROWS
            .trim_end_matches(']')
            .split_once("{\"b\"")
            .expect("damage")
            .1;
        assert!(grown.ends_with(behind), "{grown} {parser:?}");
    }

    /// The other half of a split character may never come: what comes instead stands behind the half.
    #[test]
    fn half_a_character_is_not_grown_over() {
        let pieces: [&[u8]; 4] = [b"{a: 1, \"b\"", b": \"x", b"y\xC3", b"z\", \"c\": 2, "];
        let seen = |pieces: &[&[u8]]| {
            let mut stream = ValueStream::new(AzaJsonParser::default());
            for piece in pieces {
                assert_eq!(stream.feed(*piece).count(), 0);
                super::look(&mut stream);
            }
            let held = stream.held.as_ref().expect("held");
            canonical_of(&held.arrived().expect("a value").value)
        };
        assert_eq!(seen(&pieces), seen(&[&pieces.concat()]));
    }

    /// A view reads on from the last one, and shows what it would if all the text had come at once.
    #[test]
    fn a_view_shows_the_text_however_it_arrived() {
        let marked = AzaJsonParser {
            cut_suffix: "…".into(),
            ..AzaJsonParser::default()
        };
        let mut wrong = Vec::new();
        let plain = AzaJsonParser::default();
        let safe = AzaJsonParser {
            safe_text: true,
            ..AzaJsonParser::default()
        };
        let resolve = AzaJsonParser {
            duplicate_keys: crate::AzaJsonDuplicateKeys::Resolve,
            ..AzaJsonParser::default()
        };
        #[cfg(feature = "select")]
        let skip = AzaJsonParser {
            skip: [
                alloc::vec![crate::AzaJsonPathSegment::Key("a".into())],
                alloc::vec![
                    crate::AzaJsonPathSegment::Any,
                    crate::AzaJsonPathSegment::Index(1)
                ],
            ]
            .map(Into::into)
            .into(),
            ..AzaJsonParser::default()
        };
        let drop = AzaJsonParser {
            on_dangerous_key: crate::AzaJsonDangerousKeyPolicy::Drop,
            ..AzaJsonParser::default()
        };
        for (options, apart) in [
            (plain.clone(), false),
            (plain, true),
            (marked, false),
            (safe.clone(), false),
            (safe, true),
            (resolve, false),
            (drop, false),
            #[cfg(feature = "select")]
            (skip, false),
        ] {
            for input in INPUTS.iter().chain(DAMAGED).chain(TURNS).chain(HIDDEN) {
                let ends: Vec<usize> = input.char_indices().map(|(at, _)| at).skip(1).collect();
                let pieces = |step: usize| {
                    let mut from = 0;
                    ends.iter()
                        .copied()
                        .chain([input.len()])
                        .enumerate()
                        .filter(move |(at, _)| (at + 1) % step == 0)
                        .map(move |(_, to)| &input[core::mem::replace(&mut from, to)..to])
                };
                for step in [1, 3] {
                    let mut to = 0;
                    let steps: Vec<&str> = pieces(step).collect();
                    for (piece, stepped) in steps
                        .iter()
                        .zip(shown((&options, apart), steps.iter().copied()))
                    {
                        to += piece.len();
                        let at_once = shown((&options, apart), [&input[..to]]).pop().flatten();
                        // Handed out at its closer, a value is no longer shown.
                        if apart && at_once.is_none() {
                            continue;
                        }
                        // The view itself may find that a value ended; it leaves with the next feed.
                        let handed = |view: &Option<String>| {
                            view.as_ref().map(|view| String::from(&view[..1]))
                        };
                        let ends = stepped
                            .as_ref()
                            .is_some_and(|view| view.contains("cut: None"));
                        if stepped != at_once && !(ends && handed(&stepped) < handed(&at_once)) {
                            wrong.push(alloc::format!(
                                "{step} {:?}\n  {stepped:?}\n  {at_once:?}",
                                &input[..to]
                            ));
                        }
                    }
                }
            }
        }
        assert!(
            wrong.is_empty(),
            "{}\n{}",
            wrong.len(),
            wrong[..wrong.len().min(12)].join("\n")
        );
    }

    /// Plain text of a long string goes to the shown value alone until something else reads the held
    /// text. Neither a view, one kept from before, a stop nor the end tells.
    /// Many tokens are read at once, from the place in a string, number or word where the last chunk ended,
    /// and what is damaged behind a clean beginning goes on in recovery.
    #[test]
    fn a_long_value_reads_alike_wherever_it_is_cut() {
        let rows =
            "{\"id\": 12, \"ok\": true, \"tags\": [\"a\", [], {\"b\": null}]},\n  ".repeat(12);
        let rows = rows.trim_end().trim_end_matches(',');
        let prose = "plain words, {braces} and [more] \\n é 안녕 ".repeat(16);
        let texts = [
            std::format!("[{rows}]\n[{rows}]"),
            std::format!("{{\"a\": [{rows}], \"b\": -12.50e3, \"c\": false}} "),
            std::format!(
                "{{\"text\": \"{prose}\\u00e9\\ud83d\\ude00\\\"\\\\\", \"n\": [\"{prose}\"]}}[1]"
            ),
            std::format!("{{\"{prose}\": 1}}"),
            // Damage behind what is clean.
            std::format!("[{rows}, {{'id': True, tags: [1 2],}}, {rows}]"),
            std::format!("[{rows}, {{\"id\": \"a \"b\" c\", \"x\": \"open\n{{\"a\": 1}}"),
            std::format!("[{rows}\n{{\"id\": 1}}\n[2]"),
            std::format!("[{rows}, \"half a pair \\ud83d and a wrong \\q escape\"]"),
            std::format!("[{rows}]]}} {{\"a\": [{rows}}}"),
        ];
        let parser = AzaJsonParser::default();
        for text in texts {
            let text = text.as_bytes();
            let read = |cuts: &[usize], looks: bool| {
                let mut stream = ValueStream::new(parser.clone());
                let (mut from, mut got) = (0, Vec::new());
                for &to in cuts.iter().chain([&text.len()]) {
                    let chunk = &text[core::mem::replace(&mut from, to)..to];
                    got.extend(stream.feed(chunk).map(|item| match item {
                        Ok(read) => canonical_of(&read.value),
                        Err(failed) => std::format!("{:?}", failed.failure),
                    }));
                    if looks {
                        super::look(&mut stream);
                    }
                }
                super::look(&mut stream);
                let held = stream.held.as_ref().expect("held");
                (
                    got,
                    held.arrived().map(|arrived| canonical_of(&arrived.value)),
                )
            };
            let want = read(&[], false);
            for at in 1..text.len() {
                assert_eq!(read(&[at], at % 2 == 0), want, "cut at {at}");
            }
            for step in [7, 30, 50, 61, 130, 200, 515, 700] {
                let cuts: Vec<usize> = (step..text.len()).step_by(step).collect();
                for looks in [false, true] {
                    assert_eq!(read(&cuts, looks), want, "every {step}, {looks}");
                }
            }
        }
    }

    #[test]
    fn a_long_plain_run_lives_in_the_view_until_an_escape() {
        let chunk = "a".repeat(4096);
        for bytes in [false, true] {
            let mut stream = ValueStream::new(AzaJsonParser::default());
            stream.hold();
            stream.held.as_mut().unwrap().keep_apart();
            let feed = |stream: &mut ValueStream, text: &str| {
                if bytes {
                    assert_eq!(stream.feed(text.as_bytes()).count(), 0);
                } else {
                    assert_eq!(stream.feed(text).count(), 0);
                }
                super::look(stream);
            };
            feed(&mut stream, &alloc::format!("[\"{chunk}"));
            for _ in 0..8 {
                feed(&mut stream, &chunk);
            }
            let held = stream.held.as_ref().unwrap();
            assert!(
                held.owed() >= 7 * chunk.len(),
                "copied {} bytes",
                held.buffer.bytes().len()
            );
            feed(&mut stream, "\\n");
            let result = stream.feed("\"] ").next().unwrap().unwrap();
            assert_eq!(
                canonical_of(&result.value),
                alloc::format!("[\"{}\\n\"]", chunk.repeat(9))
            );
        }
    }

    #[test]
    fn text_owed_to_the_held_text_is_never_missed() {
        const TEXT: &str = "{\"id\": 1, \"text\": \"a reply that doesn't end for more than a few words, \\n and \\\"more\\\" \\u00e9 é 안녕 日本🙂 words that  \\t go on, {and} on until it ends here\", \"n\": [2]}\n[3]";
        let parser = AzaJsonParser::default();
        let told = |arrived: Option<&super::Arrived>| {
            arrived.map(|arrived| (canonical_of(&arrived.value), arrived.pending.is_some()))
        };
        let answer = |item: crate::stream::AzaJsonStreamItem<'_>| {
            canonical_of(&item.expect("a value").value)
        };
        let mut owed = 0;
        for (step, bytes) in (1..=9).flat_map(|step| [(step, false), (step, true)]) {
            let mut ends: Vec<usize> = (1..TEXT.len())
                .filter(|&at| at % step == 0 && (bytes || TEXT.is_char_boundary(at)))
                .collect();
            ends.push(TEXT.len());
            let feed = |stream: &mut ValueStream, from: usize, to: usize| -> Vec<String> {
                if bytes {
                    stream
                        .feed(&TEXT.as_bytes()[from..to])
                        .map(answer)
                        .collect()
                } else {
                    stream.feed(&TEXT[from..to]).map(answer).collect()
                }
            };
            // How many pieces come, and whether each view is kept.
            for (count, keeps) in (1..=ends.len()).flat_map(|n| [(n, false), (n, true)]) {
                let (mut stream, mut at_once) = (
                    ValueStream::new(parser.clone()),
                    ValueStream::new(parser.clone()),
                );
                let (mut from, mut got, mut kept) = (0, Vec::new(), None);
                for &to in &ends[..count] {
                    got.extend(feed(&mut stream, core::mem::replace(&mut from, to), to));
                    super::look(&mut stream);
                    let held = stream.held.as_ref().expect("held");
                    owed += usize::from(held.owed() > 0);
                    if let Some((value, told)) = kept.take() {
                        assert_eq!(canonical_of(&value), told);
                    }
                    if let Some(arrived) = held.arrived().filter(|_| keeps) {
                        kept = Some((arrived.value.clone(), canonical_of(&arrived.value)));
                    }
                }
                let whole = feed(&mut at_once, 0, from);
                super::look(&mut at_once);
                assert_eq!(got, whole, "{step} {from}");
                let shown =
                    |stream: &ValueStream| told(stream.held.as_ref().expect("held").arrived());
                assert_eq!(shown(&stream), shown(&at_once), "{step} {from}");
                #[cfg(any(feature = "boundary", feature = "preview", feature = "select"))]
                if count % 2 == 0 {
                    let stopped = |stream: &mut ValueStream| {
                        super::stop(stream, false).map(|stop| alloc::format!("{stop:?}"))
                    };
                    assert_eq!(stopped(&mut stream), stopped(&mut at_once), "{step} {from}");
                    continue;
                }
                let ended = |stream: &mut ValueStream| -> Vec<String> {
                    stream
                        .end()
                        .map(|item| alloc::format!("{item:?}"))
                        .collect()
                };
                assert_eq!(ended(&mut stream), ended(&mut at_once), "{step} {from}");
            }
        }
        assert!(owed > 1000, "{owed}");
    }

    /// The error a caller allows no more of ends the stream once the token it stands in is read,
    /// which is kept whole.
    #[test]
    fn a_malformed_byte_past_the_errors_allowed_stops_after_its_token() {
        use crate::{AzaJsonParseFailure, AzaJsonResource, AzaJsonStreamParser};
        let malformed = partial_json_repair_kernels::MALFORMED_CHAR;
        for (open, close) in [("{text: ", ""), ("{\"text\": \"", "\"")] {
            for allowed in 1..=3 {
                let mut stream = AzaJsonStreamParser::new(AzaJsonParser {
                    max_errors: core::num::NonZeroUsize::new(allowed).expect("positive"),
                    ..AzaJsonParser::default()
                });
                assert!(stream.feed(open).next().is_none());
                for _ in 0..allowed {
                    assert!(stream.feed([0x80_u8]).next().is_none(), "{open} {allowed}");
                }
                let failed = stream
                    .feed(alloc::format!("{close}, \"later\": 1").as_str())
                    .next()
                    .expect("a stop")
                    .expect_err("a stop");
                let AzaJsonParseFailure::LimitReached {
                    resource: AzaJsonResource::Errors,
                    recovered: Some(recovered),
                    ..
                } = failed.failure
                else {
                    panic!("{open} {allowed}: {:?}", failed.failure);
                };
                let text = String::from(malformed).repeat(allowed);
                assert_eq!(
                    canonical_of(&recovered.value),
                    alloc::format!("{{\"text\":\"{text}\"}}"),
                    "{open}{close}"
                );
            }
        }
    }

    /// Text a stream dropped takes its malformed places with it, and later ones still count.
    #[test]
    fn malformed_bytes_count_after_earlier_text_was_dropped() {
        let options = AzaJsonParser {
            max_errors: core::num::NonZeroUsize::new(3).expect("positive"),
            ..AzaJsonParser::default()
        };
        let mut stream = ValueStream::new(options);
        let record = [b"{\"a\":\"".as_slice(), &[b'x'; 5000], b"\x80\"}\n"].concat();
        let mut answers = Vec::new();
        for _ in 0..3 {
            answers.extend(stream.feed(record.as_slice()).map(|item| item.is_ok()));
        }
        assert_eq!(answers, [true, true, false]);
    }

    /// What a bounded stream leaves out does not rest on how the text arrived.
    #[test]
    fn limits_answer_alike_at_every_split() {
        let show = |item: crate::stream::AzaJsonStreamItem<'_>| match item {
            Ok(success) => alloc::format!(
                "{} {:?}",
                canonical_of(&success.value),
                success.completion.map(|c| (c.cut.clone(), c.limited.len()))
            ),
            Err(failed) => alloc::format!("{:?}", failed.failure),
        };
        let mut wrong = Vec::new();
        for room in [1, 4, 8, 16] {
            let options = AzaJsonParser {
                max_retained: core::num::NonZeroUsize::new(room).expect("positive"),
                ..AzaJsonParser::default()
            };
            for input in INPUTS.iter().chain(DAMAGED) {
                let read = |step: usize| {
                    let mut stream = ValueStream::new(options.clone());
                    let mut items: Vec<String> = Vec::new();
                    for chunk in input.as_bytes().chunks(step) {
                        items.extend(stream.feed(chunk).map(show));
                    }
                    items.extend(stream.end().map(show));
                    items
                };
                let whole = read(usize::MAX);
                for step in [1, 3, 7] {
                    let stepped = read(step);
                    if stepped != whole {
                        wrong.push(alloc::format!(
                            "{room} {step} {input:?}\n  {stepped:?}\n  {whole:?}"
                        ));
                    }
                }
            }
        }
        assert!(
            wrong.is_empty(),
            "{}\n{}",
            wrong.len(),
            wrong[..wrong.len().min(8)].join("\n")
        );
    }

    /// A root that never ends costs a bounded stream its bound: what does not fit is dropped as it
    /// is read, and the text of what is read goes.
    #[test]
    fn an_endless_root_costs_its_bound() {
        use crate::{AzaJsonDangerousKeyPolicy as Dangerous, AzaJsonDiagnosticsMode as Report};
        let base = AzaJsonParser {
            max_retained: core::num::NonZeroUsize::new(1 << 10).expect("positive"),
            ..AzaJsonParser::default()
        };
        let reporting = AzaJsonParser {
            diagnostics: Report::On,
            locations: true,
            // The entries of a report have a limit of their own.
            max_diagnostics: 64,
            ..base.clone()
        };
        let guarded = |on_dangerous_key| AzaJsonParser {
            on_dangerous_key,
            ..reporting.clone()
        };
        let all = [
            base.clone(),
            guarded(Dangerous::Drop),
            guarded(Dangerous::Reject),
            AzaJsonParser {
                on_dangerous_key: Dangerous::Drop,
                ..base
            },
            reporting,
        ];
        for options in &all {
            endless_roots_cost_their_bound(options);
        }
    }

    /// Items nobody selected cost nothing, however many, and those after them keep their place.
    #[cfg(feature = "select")]
    #[test]
    fn an_endless_list_nobody_selected_costs_its_bound() {
        use crate::AzaJsonPathSegment::{AnyDepth, Key};
        const ITEMS: usize = 40_000;
        for (locations, piece) in [
            (false, "{'x':[1,{\"a\":null}]},"),
            (true, "null,"),
            (true, "[tru],"),
        ] {
            let parser = AzaJsonParser {
                max_retained: core::num::NonZeroUsize::new(1 << 10).expect("positive"),
                locations,
                ..AzaJsonParser::default()
            }
            .select(alloc::vec![alloc::vec![AnyDepth, Key("id".into())]])
            .expect("a selection");
            let mut stream = parser.stream_parser();
            assert_eq!(stream.feed("{'rows':[{\"id\":1},").count(), 0);
            let mut most = 0;
            for _ in 1..ITEMS {
                assert_eq!(stream.feed(piece).count(), 0);
                let held = stream.0.stream.held.as_ref().expect("held");
                let kept = held.values.kept_bytes() + held.chunk_records();
                most = most.max(held.buffer.bytes().len() + kept);
            }
            assert!(most < 1 << 16, "{piece} held {most}");
            let end = "{\"id\":2}, 5], \"id\":3}";
            let mut found: Vec<_> = stream.feed(end).collect();
            found.extend(stream.end());
            let found = found.into_iter().map(|found| {
                let found = found.expect("a match").value;
                assert_eq!(found.span.is_some(), locations);
                let steps = found.path.iter().map(|step| match step {
                    crate::AzaJsonPathStep::Index(at) => alloc::format!("{at}"),
                    crate::AzaJsonPathStep::Key(key) => alloc::format!("{key:?}"),
                });
                (canonical_of(&found.value), steps.collect::<Vec<_>>())
            });
            let found: Vec<_> = found.collect();
            let last = alloc::format!("{ITEMS}");
            let paths: Vec<_> = found.iter().map(|(_, path)| path.get(1)).collect();
            assert_eq!(paths, [Some(&"0".into()), Some(&last), None], "{piece}");
            let values: Vec<_> = found.iter().map(|(value, _)| value.as_str()).collect();
            assert_eq!(values, ["1", "2", "3"], "{piece}");
        }
    }

    fn endless_roots_cost_their_bound(options: &AzaJsonParser) {
        for (open, piece, close) in [
            ("{'damaged':[", "{id:1,'name':tru,}, 'x' /* c */ ", "]}"),
            ("{\"rows\":[", "{\"id\":1,\"name\":\"some text\"},", "]}"),
            ("{\"big\":\"", "some text, \\u0041 and é ", "\"}"),
            ("{\"big\":", "word ", "}"),
            ("{\"big\":", "1234567", "}"),
            ("{\"big\":{\"deep\":[", "[1,2,{\"a\":\"b\"}],", "]}}"),
            ("{\"kept\":1,\"lines\":[", "\"some text\" \n", "]}"),
        ] {
            let mut stream = ValueStream::new(options.clone());
            assert_eq!(stream.feed(open).count(), 0);
            let mut most = 0;
            for _ in 0..20_000 {
                assert_eq!(stream.feed(piece).count(), 0, "{open}");
                let held = stream.held.as_ref().expect("held");
                let kept = held.values.kept_bytes() + held.chunk_records();
                most = most.max(held.buffer.bytes().len() + kept);
            }
            // A chunk of a few bytes has a boundary of its own.
            assert!(most < 1 << 18, "{open} {piece} held {most} {options:?}");
            let mut items: Vec<_> = stream.feed(close).collect();
            items.extend(stream.end());
            assert_eq!(items.len(), 1, "{open}");
            let item = items.remove(0).expect("a value");
            let limited = &item.completion.as_ref().expect("completion").limited;
            assert_eq!(limited.len(), 1, "{open}");
            assert_eq!(limited[0].kind, crate::AzaJsonRepairKind::RetainedCut);
        }
    }

    /// Every split into three chunks gives the values of whole input, and an undamaged object or
    /// list arrives no later than the byte after it: a log can fall silent right behind a record. One
    /// behind a damaged root may still be text of that root until the next thing after it shows.
    #[test]
    fn every_split_gives_whole_input_as_soon_as_it_is_settled() {
        let show = |item: crate::stream::AzaJsonStreamItem<'_>| match item {
            Ok(success) => canonical_of(&success.value),
            Err(failed) => alloc::format!("{:?}", failed.failure),
        };
        let mut timed = 0;
        let reporting = AzaJsonParser {
            diagnostics: crate::AzaJsonDiagnosticsMode::On,
            ..AzaJsonParser::default()
        };
        for options in [AzaJsonParser::default(), reporting] {
            let locating = AzaJsonParser {
                locations: true,
                ..options.clone()
            };
            for input in INPUTS {
                let whole: Vec<String> = options.parse_many(*input).map(show).collect();
                let mut damaged = false;
                let settled: Vec<Option<usize>> = locating
                    .parse_many(*input)
                    .map(|item| {
                        let span = item.ok()?.span?;
                        let end = span.end.offset;
                        // One without a string or a second item is data only beside other values.
                        let text = &input[span.start.offset..end];
                        let clean = text.contains(['"', ','])
                            && AzaJsonParser::strict().parse(text).is_ok();
                        let mut next = end;
                        if core::mem::replace(&mut damaged, !clean) {
                            next += input[end..].len() - input[end..].trim_ascii_start().len();
                        }
                        let waits = matches!(input.as_bytes().get(next), None | Some(b','));
                        (clean && !waits && matches!(input.as_bytes()[end - 1], b'}' | b']'))
                            .then_some(next + 1)
                    })
                    .collect();
                let bytes = input.as_bytes();
                for i in 0..=bytes.len() {
                    for j in i..=bytes.len() {
                        let mut stream = ValueStream::new(options.clone());
                        let mut items = Vec::new();
                        let mut fed = 0;
                        for chunk in [&bytes[..i], &bytes[i..j], &bytes[j..]] {
                            fed += chunk.len();
                            items.extend(stream.feed(chunk).map(show));
                            for (index, _) in settled
                                .iter()
                                .enumerate()
                                .filter(|(_, at)| at.is_some_and(|at| at <= fed))
                            {
                                assert!(items.len() > index, "{input:?} {i}, {j}: late");
                                timed += 1;
                            }
                        }
                        items.extend(stream.end().map(show));
                        assert_eq!(items, whole, "{input:?} split {i}, {j}");
                    }
                }
            }
        }
        assert!(timed > 1000, "values timed {timed}");
    }
}
