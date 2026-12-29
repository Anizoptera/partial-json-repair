//! The values at a path, found without reading what stands beside it.
//!
//! Each block of 64 bytes is classified once: openers, closers and commas outside strings. A member
//! the path does not name then costs the step to its comma and one byte of the next key, and a
//! container beside the path two bit counts for each block.
//!
//! What is passed over is taken for what it looks like; a value led to is checked, since only that
//! tells that it ends where its text seems to. Where a path leads to several values, the containers
//! on it have to close as they were opened and nothing may follow the root: matches are handed out
//! only of text that holds together.

use alloc::vec::Vec;
use core::ops::Range;

use partial_json_repair_kernels::{Blocks, Common, Nesting};
#[cfg(all(target_arch = "x86_64", feature = "std"))]
use partial_json_repair_kernels::{Wide, Widest};

use super::{
    Doc, InPlace, Kind,
    excerpts::{Excerpt, Excerpts, closing_quote},
    names::{json_may_spell, plain},
    recover::is_json_value,
    search::string_end,
};
use crate::{AzaJsonKeyPattern, AzaJsonPathSegment as Segment, yy_fan::Keys};

/// The values a path that fans out leads to, in the order of the input, one behind the other in
/// `doc`.
pub(crate) struct OnPath {
    pub(crate) doc: Doc,
    /// Where each starts and ends in the input; empty when they are only looked at.
    pub(crate) places: Vec<Placed>,
}

impl OnPath {
    /// The index of each value.
    pub(crate) fn values(&self) -> impl Iterator<Item = usize> {
        let mut next = Doc::ROOT;
        core::iter::from_fn(move || {
            let value = next;
            (value < self.doc.vals.len()).then(|| {
                next = self.doc.next(value);
                value
            })
        })
    }
}

/// Where a value starts and ends in the input, and its index in the document.
pub(crate) type Placed = (usize, usize, usize);

/// Every value `path` leads to. A key's last member is the one that counts; the other steps take
/// every child they name. `utf8`: the input is known to be. `placed`: the caller asks where they stand and for a number's text.
/// `None`: only a reader of the whole input can tell.
pub(crate) fn values_on_path(
    input: &[u8],
    utf8: bool,
    path: &[Segment<'_>],
    max_depth: usize,
    placed: bool,
) -> Option<OnPath> {
    let mut every = Every::of(input, utf8, max_depth.checked_sub(path.len())?, placed);
    let end = every.follow(layout_end(input, 0), path)?;
    // Behind another root the path starts anew.
    (layout_end(input, end) == input.len()).then(|| OnPath {
        doc: every.excerpts.finish(),
        places: every.places.unwrap_or_default(),
    })
}

/// What becomes of the values a walk is led to.
trait Led {
    /// Whether a path may lead to several.
    const MANY: bool;

    /// Takes the value at `at`, where the marks stand: the comma or closer behind it, passed.
    fn take(&mut self, input: &[u8], marks: &mut Marks, at: usize) -> Option<usize>;

    /// How much was taken so far, for [`Self::forget`].
    fn len(&self) -> usize;

    /// A later member of the same name replaces all that was taken since `len`.
    fn forget(&mut self, len: usize);
}

/// All the values paths lead to.
pub(super) struct Every<'a> {
    input: InPlace<'a>,
    pub(super) excerpts: Excerpts<'a>,
    /// Where each stands, for a caller who asks; numbers then keep their text.
    pub(super) places: Option<Vec<Placed>>,
}

impl Led for Every<'_> {
    const MANY: bool = true;

    #[inline(always)]
    fn take(&mut self, input: &[u8], marks: &mut Marks, at: usize) -> Option<usize> {
        if self.places.is_none()
            && let Some((number, end)) = self.input.double(at)
        {
            self.excerpts.double(number);
            return marks.behind(input, end);
        }
        self.read(input, marks, at)
    }

    fn len(&self) -> usize {
        self.excerpts.len()
    }

    #[inline(never)]
    fn forget(&mut self, len: usize) {
        if let Some(places) = &mut self.places {
            while places.last().is_some_and(|&(_, _, value)| value >= len) {
                places.pop();
            }
        }
        self.excerpts.truncate(len);
    }
}

impl<'a> Every<'a> {
    pub(super) fn of(input: &'a [u8], utf8: bool, max_depth: usize, placed: bool) -> Self {
        Self {
            input: InPlace::of(input),
            excerpts: Excerpts::of(input, utf8, max_depth),
            places: placed.then(Vec::new),
        }
    }

    /// Takes what `path` leads to from the value at `at` on: where that value ends.
    pub(super) fn follow(&mut self, at: usize, path: &[Segment<'_>]) -> Option<usize> {
        walk(self.input.input, at, path, false, self)
    }

    /// Takes a value by copying it.
    #[inline(never)]
    fn read(&mut self, input: &[u8], marks: &mut Marks, at: usize) -> Option<usize> {
        let value = self.excerpts.len();
        let end = match *input.get(at)? {
            b'"' => self.plain_string(input, at),
            b't' => self.literal(input, at, Kind::True, b"true"),
            b'f' => self.literal(input, at, Kind::False, b"false"),
            b'n' => self.literal(input, at, Kind::Null, b"null"),
            b'-' | b'0'..=b'9' => self
                .input
                .number_end(at)
                .inspect(|&end| self.excerpts.scalar(Kind::Number, &input[at..end])),
            _ => None,
        };
        let end = match end {
            Some(end) => end,
            None => {
                let Excerpt::Value { end, .. } = self.excerpts.read(at) else {
                    return None;
                };
                marks.go_to(input, end);
                end
            }
        };
        if let Some(places) = &mut self.places {
            places.push((at, end, value));
        }
        marks.behind(input, end)
    }

    fn literal(&mut self, input: &[u8], at: usize, kind: Kind, word: &[u8]) -> Option<usize> {
        input[at..].starts_with(word).then(|| {
            self.excerpts.scalar(kind, &[]);
            at + word.len()
        })
    }

    /// A string whose text stands in the input as it is.
    fn plain_string(&mut self, input: &[u8], at: usize) -> Option<usize> {
        let (close, escaped) = string_close(input, at + 1)?;
        let text = &input[at + 1..close];
        if escaped || !self.excerpts.is_utf8(text) {
            return None;
        }
        self.excerpts.scalar(Kind::Str, text);
        Some(close + 1)
    }
}

/// The text of the last value led to.
struct Last(Option<Range<usize>>);

impl Led for Last {
    const MANY: bool = false;

    #[inline(always)]
    fn take(&mut self, input: &[u8], marks: &mut Marks, at: usize) -> Option<usize> {
        let after = marks.separator(input)?;
        self.0 = Some(at..after - layout_before(&input[at..after]));
        Some(after)
    }

    fn len(&self) -> usize {
        0
    }

    fn forget(&mut self, _: usize) {
        self.0 = None;
    }
}

/// The text of the value `path` names in `input`: its first match, or the last, since a key's last
/// member is the one that counts. The text is JSON. `None`: there is none, or only recovery can tell.
pub(crate) fn value_at_path<'a>(
    input: &'a [u8],
    path: &[Segment<'_>],
    first: bool,
    max_depth: usize,
) -> Option<&'a str> {
    let (value, _) = value_from(input, layout_end(input, 0), path, first, max_depth)?;
    value
}

/// [`value_at_path`] from the value at `at` on, and where that value ends, or the walk did.
/// `Some((None, _))`: the path leads to nothing there. `None`: only recovery can tell.
pub(super) fn value_from<'a>(
    input: &'a [u8],
    at: usize,
    path: &[Segment<'_>],
    first: bool,
    max_depth: usize,
) -> Option<(Option<&'a str>, usize)> {
    let mut last = Last(None);
    let end = walk(input, at, path, first, &mut last)?;
    let Some(place) = last.0 else {
        return Some((None, end));
    };
    let text = partial_json_repair_kernels::utf8_text(&input[place])?;
    // The containers on the way to it count too.
    let left = max_depth.checked_sub(path.len())?;
    is_json_value(text.as_bytes(), left).then_some((Some(text), end))
}

/// A label before the end of the array means the path reader would throw away
/// everything it decoded. Stop at the label, even in a very large array.
pub(super) fn array_contains_label(input: &[u8], start: usize, label: usize) -> bool {
    if label >= input.len() || input[start] != b'[' {
        return false;
    }
    let prefix = &input[..label];
    Marks::from(prefix, start + 1).closed(prefix).is_none()
}

/// A container on the path.
#[derive(Clone, Copy)]
struct Entered {
    /// The byte it has to end with.
    closer: u8,
    /// Of an array, how many items after the current one the path names too. Of an object, how much
    /// was taken before it ([`Led::len`]).
    count: usize,
}

/// Containers on a path that need no allocation.
const INLINE: usize = 8;

/// Leads `led` to every value `path` names from the value at `at` on, or to the `first` alone: where
/// that value ends, or where the walk had all it came for.
#[inline(never)]
fn walk<L: Led>(
    input: &[u8],
    mut at: usize,
    path: &[Segment<'_>],
    first: bool,
    led: &mut L,
) -> Option<usize> {
    let none = Entered {
        closer: 0,
        count: 0,
    };
    let mut inline = [none; INLINE];
    let mut heap = Vec::new();
    let entered: &mut [Entered] = if path.len() <= INLINE {
        &mut inline
    } else {
        heap.resize(path.len(), none);
        &mut heap
    };
    let mut marks = Marks::from(input, at);
    let mut search = Search::default();
    // How many steps of the path lead to the value at `at`, whose marks are still to come.
    let mut taken = 0;
    loop {
        // The value at `at`, then the mark behind it: a comma, or the closer of the container
        // around it.
        let mut after = match (path.get(taken), *input.get(at)?) {
            (None, _) => {
                let after = led.take(input, &mut marks, at)?;
                if first {
                    return Some(after);
                }
                after
            }
            (Some(step), open) if enters(step, open) => {
                let count = match step {
                    _ if open == b'{' => led.len(),
                    Segment::Any => usize::MAX,
                    Segment::Slice { from, to } => to.map_or(usize::MAX, |to| to - from - 1),
                    _ => 0,
                };
                entered[taken] = Entered {
                    // `]` and `}` both stand two behind their openers.
                    closer: open + 2,
                    count,
                };
                taken += 1;
                marks.next(input)?;
                let inside = layout_end(input, at + 1);
                if is_closer(*input.get(inside)?) {
                    marks.next(input)?
                } else if open == b'[' {
                    let before = match step {
                        Segment::Index(before) | Segment::Slice { from: before, .. } => *before,
                        _ => 0,
                    };
                    if before == 0 {
                        at = inside;
                        continue;
                    }
                    let after = marks.pass(input, inside, before)?;
                    if input[after] == b',' {
                        at = layout_end(input, after + 1);
                        continue;
                    }
                    after
                } else {
                    // As if a comma stood before the first member.
                    at
                }
            }
            // The path asks for a container this value is not.
            (_, open) => {
                if matches!(open, b',' | b':' | b'}' | b']') {
                    return None;
                }
                if taken == 0 && enters(&Segment::Any, open) {
                    marks.next(input)?;
                    return Some(marks.closer(input)? + 1);
                }
                let after = marks.separator(input)?;
                if taken == 0 {
                    return Some(after);
                }
                after
            }
        };
        // Look on in the innermost open container, whose step is `path[taken - 1]`.
        'around: loop {
            let level = taken.checked_sub(1)?;
            let Entered { closer, count } = entered[level];
            let byte = input[after];
            if byte == closer {
                taken = level;
                if taken == 0 {
                    return Some(after + 1);
                }
                after = marks.behind(input, after + 1)?;
                continue;
            }
            if closer == b']' {
                if byte != b',' {
                    return None;
                }
                if count != 0 {
                    entered[level].count = count - 1;
                    at = layout_end(input, after + 1);
                    break;
                }
                if !L::MANY
                    && !path[..taken]
                        .iter()
                        .any(|step| matches!(step, Segment::Key(_)))
                {
                    // Only a later member of some name on the way could still replace the answer.
                    return Some(after);
                }
                // The item was read; what follows it in the array is not.
                after = marks.closer(input)?;
                continue;
            }
            // Where the members start their opener stands for a comma.
            if !matches!(byte, b',' | b'{') {
                return None;
            }
            let step = path.get(level)?;
            let mut passed = 0;
            loop {
                let quote = layout_end(input, after + 1);
                if input.get(quote) != Some(&b'"') {
                    return None;
                }
                let named = match step {
                    Segment::Key(key) => {
                        // Most other keys show at their first byte, unless it is spelled as an
                        // escape.
                        let byte = *input.get(quote + 1)?;
                        if Some(&byte) == key.bytes().first() || matches!(byte, b'\\' | b'"') {
                            string_end(input, quote, key.bytes()).ok()?
                        } else {
                            None
                        }
                    }
                    _ => named_end(input, quote, step)?,
                };
                if let Some(end) = named {
                    let colon = layout_end(input, end);
                    if input.get(colon) != Some(&b':') {
                        return None;
                    }
                    if let Segment::Key(_) = step {
                        // It replaces what an earlier member of this name led to.
                        if led.len() != count {
                            led.forget(count);
                        }
                    }
                    at = layout_end(input, colon + 1);
                    break 'around;
                }
                after = marks.separator(input)?;
                if is_closer(input[after]) {
                    break;
                }
                passed += 1;
                if passed == Search::STEPS {
                    let met;
                    (search, met) = match step {
                        Segment::Key(key) => search.member::<true>(input, after, key.bytes()),
                        Segment::KeyPattern(AzaJsonKeyPattern::Prefix(prefix)) => {
                            search.member::<false>(input, after, prefix.bytes())
                        }
                        _ => (search, None),
                    };
                    // Told by a place alone: marks handed over would stay in memory, not registers.
                    match met {
                        Some(Met::Key(quote)) => {
                            (marks, after) = (Marks::from(input, quote), quote - 1);
                        }
                        Some(Met::Closer(closer)) => {
                            (marks, after) = (Marks::from(input, closer + 1), closer);
                            break;
                        }
                        None => {}
                    }
                }
            }
        }
    }
}

/// Defines a loop over blocks out of line, whose body `$body` x86_64 has twice more. For a CPU with AVX2:
/// masks of half the instructions, and counts of brackets that take one instead of a dozen. For one with
/// AVX-512 too: comparisons that are masks. The body is handed the vectors found, so that the CPU is
/// asked once for the whole loop and each copy holds its own kernels alone.
macro_rules! over_blocks {
    ($(#[$doc:meta])* fn $name:ident $(<$flag:ident>)? = $me:ident::$body:ident($($arg:ident: $type:ty),*) -> $out:ty) => {
        $(#[$doc])*
        #[inline(never)]
        fn $name $(<const $flag: bool>)? (self, input: &[u8] $(, $arg: $type)*) -> $out {
            #[cfg(all(target_arch = "x86_64", feature = "std"))]
            {
                #[target_feature(enable = "avx2,bmi1,bmi2,popcnt,pclmulqdq")]
                fn wide $(<const $flag: bool>)? (me: $me, input: &[u8], by: Wide $(, $arg: $type)*) -> $out {
                    me.$body $(::<$flag>)? (input, by $(, $arg)*)
                }
                #[target_feature(enable = "avx2,bmi1,bmi2,popcnt,pclmulqdq,avx512f,avx512bw,avx512vl")]
                fn widest $(<const $flag: bool>)? (me: $me, input: &[u8], by: Widest $(, $arg: $type)*) -> $out {
                    me.$body $(::<$flag>)? (input, by $(, $arg)*)
                }
                if let Some(by) = Widest::found() {
                    // SAFETY: the CPU has just been found to have all of them.
                    return unsafe { widest $(::<$flag>)? (self, input, by $(, $arg)*) };
                }
                if let Some(by) = Wide::found() {
                    // SAFETY: the CPU has just been found to have all of them.
                    return unsafe { wide $(::<$flag>)? (self, input, by $(, $arg)*) };
                }
            }
            self.$body $(::<$flag>)? (input, Common $(, $arg)*)
        }
    };
}

/// Goes to the next member of a name in a long object at once, or past its end. A step for each member
/// was fewer instructions than reading the whole text and up to 1.4 times the cycles: how many blocks
/// the next comma is away is a guess lost for most members. Here a block takes the same steps whatever
/// it holds, and only a string that is the key is looked at.
#[derive(Clone, Copy, Default)]
struct Search {
    /// How many objects are stepped through, and how many after the next one an escape hides the key in.
    waits: u32,
    lost: u32,
}

/// Where a search in an object ended: at the quote of the key, or the closer of the object.
enum Met {
    Key(usize),
    Closer(usize),
}

impl Search {
    /// So many members are stepped over first: in a short object nothing else pays.
    const STEPS: u32 = 2;

    over_blocks! {
        fn member<WHOLE> = Search::look_up(at: usize, key: &[u8]) -> (Search, Option<Met>)
    }

    #[inline(always)]
    fn look_up<const WHOLE: bool>(
        mut self,
        input: &[u8],
        by: impl Blocks,
        at: usize,
        key: &[u8],
    ) -> (Self, Option<Met>) {
        let met = self.next_member::<WHOLE>(input, by, at, key);
        (self, met)
    }

    /// The next member of the object with a comma at `at` whose key is `key`, or only starts so if not
    /// `WHOLE`. `None`: an escape may spell one, which only a step for each member tells.
    #[inline(always)]
    fn next_member<const WHOLE: bool>(
        &mut self,
        input: &[u8],
        by: impl Blocks,
        at: usize,
        key: &[u8],
    ) -> Option<Met> {
        if self.waits > 0 {
            self.waits -= 1;
            return None;
        }
        let first = *key.first()?;
        // A string that long is passed without a look at its escapes, and one may spell the key.
        let mut escapes = u64::from(ESCAPE * key.len() > BLOCK * LONG_STRING as usize);
        let mut marks = Marks::before(at + 1);
        // How many containers are open around the block, the object included.
        let mut open = 1;
        let met = 'object: loop {
            let strings;
            (marks, strings) = marks.classify_strings(input, by);
            if strings.backslashes != 0 {
                // Text is full of `\n` and `\"`, which spell no ordinary key.
                let spells = if plain(key) {
                    standing(input, marks.block, b'u') >> 1 | 1 << 63
                } else {
                    u64::MAX
                };
                escapes |= strings.backslashes & spells;
            }
            let (around, opens, closes) = (open, marks.open, marks.close);
            let closer = marks.close_in_block(&mut open);
            // The first letter tells most strings apart. Behind the last byte it is in the next block.
            let mut starts = strings.openers & (standing(input, marks.block, first) >> 1 | 1 << 63);
            while starts != 0 {
                let before = starts.isolate_lowest_one();
                starts ^= before;
                let quote = marks.block + before.trailing_zeros() as usize;
                let named = quote + 1 + key.len();
                if closer.is_none_or(|closer| quote < closer)
                    && input[quote + 1..].starts_with(key)
                    && around + (opens & (before - 1)).count_ones()
                        == 1 + (closes & (before - 1)).count_ones()
                    && let Some(end) = if WHOLE {
                        (input.get(named) == Some(&b'"')).then_some(named)
                    } else {
                        string_close(input, named).map(|(close, _)| close)
                    }
                    && input.get(layout_end(input, end + 1)) == Some(&b':')
                {
                    break 'object Met::Key(quote);
                }
            }
            if let Some(closer) = closer {
                break Met::Closer(closer);
            }
            marks.block += BLOCK;
            if marks.in_long_string() {
                let from = marks.block + usize::from(marks.escaped != 0);
                marks = Marks::before(closing_quote(input, from)? + 1);
            }
            if marks.block >= input.len() {
                return None;
            }
        };
        let (Met::Key(end) | Met::Closer(end)) = met;
        if escapes == 0 || !json_may_spell(&input[at..end], key) {
            self.lost = 0;
            return Some(met);
        }
        self.lost = (2 * self.lost + 1).min(63);
        self.waits = self.lost;
        None
    }
}

/// Where the key at `quote` ends when `step`, `*` or a pattern, names it. The outer `None`: an
/// escape spells another name than its own bytes, which only the whole document tells.
#[inline]
fn named_end(input: &[u8], quote: usize, step: &Segment<'_>) -> Option<Option<usize>> {
    if let Segment::KeyPattern(AzaJsonKeyPattern::Prefix(prefix)) = step {
        // Most other keys show before their end is looked for.
        for (nth, &byte) in prefix.bytes().iter().enumerate() {
            match *input.get(quote + 1 + nth)? {
                b'\\' => return None,
                met if met != byte || byte == b'"' => return Some(None),
                _ => {}
            }
        }
    }
    let (close, escaped) = string_close(input, quote + 1)?;
    let names = Keys::of(step);
    if escaped && !matches!(names, Keys::All) {
        return None;
    }
    Some(names.pass(&input[quote + 1..close]).then_some(close + 1))
}

/// The closing quote of the string whose text starts at `at`, and whether an escape stands before
/// it.
#[inline]
fn string_close(input: &[u8], at: usize) -> Option<(usize, bool)> {
    use sonic_simd::{Mask, Simd, u8x32};
    let mut stop = at;
    while let Some(block) = input.get(stop..stop + 32) {
        // SAFETY: a block is 32 bytes long.
        let bytes = unsafe { u8x32::from_slice_unaligned_unchecked(block) };
        let ends = (bytes.eq(&u8x32::splat(b'"')) | bytes.eq(&u8x32::splat(b'\\'))).bitmask();
        if ends == 0 {
            stop += 32;
            continue;
        }
        stop += ends.trailing_zeros() as usize;
        if input[stop] == b'"' {
            return Some((stop, false));
        }
        break;
    }
    let close = closing_quote(input, stop)?;
    Some((close, input[stop..close].contains(&b'\\')))
}

/// Whether `step` names children of a value that starts with `open`.
fn enters(step: &Segment<'_>, open: u8) -> bool {
    match step {
        Segment::Key(_) | Segment::KeyPattern(_) => open == b'{',
        Segment::Index(_) => open == b'[',
        Segment::Slice { from, to } => open == b'[' && to.is_none_or(|to| *from < to),
        Segment::Any => matches!(open, b'[' | b'{'),
        _ => false,
    }
}

const fn is_closer(byte: u8) -> bool {
    matches!(byte, b'}' | b']')
}

#[inline(always)]
fn layout_end(input: &[u8], at: usize) -> usize {
    match input.get(at) {
        Some(b' ' | b'\n' | b'\r' | b'\t') => {
            at + partial_json_repair_kernels::skip_ws(&input[at..])
        }
        _ => at,
    }
}

fn layout_before(text: &[u8]) -> usize {
    text.len() - text.trim_ascii_end().len()
}

/// The strings of a block, a bit for each byte.
#[derive(Clone, Copy)]
struct Strings {
    /// Inside one, its opening quote included.
    inside: u64,
    openers: u64,
    backslashes: u64,
}

/// The block at `at`; behind the input stand spaces.
#[inline(always)]
fn block_at<'a>(input: &'a [u8], at: usize, padded: &'a mut [u8; BLOCK]) -> &'a [u8; BLOCK] {
    let rest = input.get(at..).unwrap_or_default();
    rest.first_chunk().unwrap_or_else(|| {
        *padded = [b' '; BLOCK];
        padded[..rest.len()].copy_from_slice(rest);
        padded
    })
}

/// Which bytes of the block at `at` are `byte`.
#[inline(always)]
fn standing(input: &[u8], at: usize, byte: u8) -> u64 {
    use sonic_simd::{Mask, Simd, u8x64};
    // SAFETY: a block is 64 bytes long.
    let bytes =
        unsafe { u8x64::from_slice_unaligned_unchecked(block_at(input, at, &mut [0; BLOCK])) };
    bytes.eq(&u8x64::splat(byte)).bitmask()
}

/// Which bytes of the block at `at` are blank, those behind the input included.
#[inline(always)]
fn blanks(input: &[u8], at: usize) -> u64 {
    use sonic_simd::{Mask, Simd, u8x64};
    // SAFETY: a block is 64 bytes long.
    let bytes =
        unsafe { u8x64::from_slice_unaligned_unchecked(block_at(input, at, &mut [0; BLOCK])) };
    bytes.le(&u8x64::splat(b' ')).bitmask()
}

/// Bytes looked at together.
const BLOCK: usize = 64;
/// The bytes of `\u0061`, the longest spelling of an ASCII character.
const ESCAPE: usize = 6;
/// How many whole blocks a string fills before its quote is looked for on its own.
const LONG_STRING: u64 = 4;

/// The marks outside strings from the cursor on, a block at a time.
///
/// Passed by value to the functions that are not inlined, so that a walk keeps it in registers.
#[derive(Clone, Copy)]
struct Marks {
    /// Where the current block starts.
    block: usize,
    /// Its commas, openers and closers the cursor has not passed.
    left: u64,
    open: u64,
    close: u64,
    /// The next block's first byte is escaped, or inside a string.
    escaped: u64,
    in_string: u64,
    /// How many blocks up to this one hold nothing but the inside of a string.
    filled: u64,
}

impl Marks {
    /// The marks from `at` on, a place outside every string.
    #[inline(always)]
    fn from(input: &[u8], at: usize) -> Self {
        Self::before(at).classified(input)
    }

    /// What [`Self::classify`] needs to know before the block at `at`, a place outside every string.
    #[inline(always)]
    fn before(at: usize) -> Self {
        Self {
            block: at,
            left: 0,
            open: 0,
            close: 0,
            escaped: 0,
            in_string: 0,
            filled: 0,
        }
    }

    over_blocks! {
        /// Out of line where a block now and then is needed, so that the walk stays small.
        fn classified = Marks::classify() -> Marks
    }

    #[inline(always)]
    fn classify(self, input: &[u8], by: impl Blocks) -> Self {
        self.classify_strings(input, by).0
    }

    /// [`Self::classify`], and the strings of the block.
    #[inline(always)]
    fn classify_strings(mut self, input: &[u8], by: impl Blocks) -> (Self, Strings) {
        const EVEN: u64 = 0x5555_5555_5555_5555;
        let Nesting {
            quote: mut quotes,
            opens,
            closes,
            commas,
            backslash: backslashes,
            ..
        } = by.nesting(block_at(input, self.block, &mut [0; 64]));
        let backslash = backslashes & !self.escaped;
        if backslash | self.escaped != 0 {
            let follows = backslash << 1 | self.escaped;
            let odd = backslash & !EVEN & !follows;
            let (even, overflow) = odd.overflowing_add(backslash);
            self.escaped = u64::from(overflow);
            quotes &= !((EVEN ^ (even << 1)) & follows);
        }
        let inside = by.between_quotes(quotes) ^ self.in_string;
        let openers = inside & !(inside << 1 | self.in_string & 1);
        self.in_string = 0u64.wrapping_sub(inside >> 63);
        self.filled = if inside == u64::MAX {
            self.filled + 1
        } else {
            0
        };
        self.open = opens & !inside;
        self.close = closes & !inside;
        self.left = (commas | opens | closes) & !inside;
        let strings = Strings {
            inside,
            openers,
            backslashes,
        };
        (self, strings)
    }

    /// `None` at the end of the input.
    #[inline(always)]
    fn next_block(&mut self, input: &[u8]) -> Option<()> {
        self.block += 64;
        if self.block >= input.len() {
            return None;
        }
        *self = self.classified(input);
        if self.in_long_string() {
            *self = self.past_string(input)?;
        }
        Some(())
    }

    /// [`Self::next_block`] for a loop that asks for many of them.
    #[inline(always)]
    fn skip_block(&mut self, input: &[u8], by: impl Blocks) -> Option<()> {
        self.block += 64;
        if self.block >= input.len() {
            return None;
        }
        *self = self.classify(input, by);
        if self.in_long_string() {
            *self = self.past_string(input)?;
        }
        Some(())
    }

    /// Whether the string that goes on behind the block is so long that looking for its quote pays.
    ///
    /// Whether a string of about a block goes on is a guess the processor loses half the time, and the
    /// scan cannot go on before the quote is found. Leaving at the first such block took 2.2 to 2.6x
    /// the cycles on strings of 100 to 160 bytes. Waiting costs a tenth to a fifth from 600 bytes on.
    #[inline(always)]
    fn in_long_string(&self) -> bool {
        self.filled >= LONG_STRING
    }

    /// The marks from behind that string on: finding its quote costs far less than classifying it.
    #[inline(never)]
    fn past_string(self, input: &[u8]) -> Option<Self> {
        let from = self.block + 64 + usize::from(self.escaped != 0);
        Some(Self::from(input, closing_quote(input, from)? + 1))
    }

    /// Passes the next mark: where it stands.
    #[inline(always)]
    fn next(&mut self, input: &[u8]) -> Option<usize> {
        while self.left == 0 {
            self.next_block(input)?;
        }
        let bit = self.left.trailing_zeros() as usize;
        self.left &= self.left - 1;
        Some(self.block + bit)
    }

    /// The mark right behind `end`, where a value ends that has no other marks left.
    #[inline(always)]
    fn behind(&mut self, input: &[u8], end: usize) -> Option<usize> {
        let after = self.next(input)?;
        (after == end || layout_end(input, end) == after).then_some(after)
    }

    /// Moves on to `at`, a place outside every string: what stands before it need not be read.
    #[inline(always)]
    fn go_to(&mut self, input: &[u8], at: usize) {
        if at >= self.block + 64 {
            *self = Self::from(input, at);
        } else {
            self.left &= u64::MAX << (at - self.block);
        }
    }

    /// Passes the value at the cursor: the comma or closer that ends it.
    #[inline(always)]
    fn separator(&mut self, input: &[u8]) -> Option<usize> {
        loop {
            let at = self.next(input)?;
            if !matches!(input[at], b'[' | b'{') {
                return Some(at);
            }
            self.closer(input)?;
        }
    }

    /// Passes the rest of the container the cursor is in: its closer.
    #[inline(always)]
    fn closer(&mut self, input: &[u8]) -> Option<usize> {
        let (marks, at) = self.closed(input)?;
        *self = marks;
        Some(at)
    }

    over_blocks! {
        fn closed = Marks::close() -> Option<(Marks, usize)>
    }

    /// Works on a copy: an argument of this size arrives in memory and stays there, so each block would
    /// wait for the one before it to be stored.
    #[inline(always)]
    fn close(self, input: &[u8], by: impl Blocks) -> Option<(Self, usize)> {
        let mut marks = self;
        marks.close_one(input, by).map(|at| (marks, at))
    }

    #[inline(always)]
    fn close_one(&mut self, input: &[u8], by: impl Blocks) -> Option<usize> {
        // How many containers are open around the cursor, this one included.
        let mut open = 1;
        loop {
            if let Some(at) = self.close_in_block(&mut open) {
                return Some(at);
            }
            self.skip_block(input, by)?;
        }
    }

    /// The closer that ends the outermost of the `open` containers in this block, else how many are
    /// open behind it.
    #[inline(always)]
    fn close_in_block(&mut self, open: &mut u32) -> Option<usize> {
        let closed = (self.close & self.left).count_ones();
        if closed < *open {
            *open += (self.open & self.left).count_ones();
            *open -= closed;
            return None;
        }
        loop {
            // Only a closer can end it, so each brings the openers before it along.
            let close = self.close & self.left;
            let passed = close ^ close.wrapping_sub(1);
            *open += (self.open & self.left & passed).count_ones();
            if close == 0 {
                return None;
            }
            *open -= 1;
            self.left &= !passed;
            if *open == 0 {
                return Some(self.block + close.trailing_zeros() as usize);
            }
        }
    }

    /// Passes `items` items (one or more) of the array the cursor is in, whose first starts at
    /// `from`: the comma after the last of them, or the array's closer when it has no more than that.
    ///
    /// `None` where a comma is missing or doubled: the item asked for is then not the one behind that
    /// many commas. As many items have to start as commas say, which one comparison at the end tells.
    #[inline(always)]
    fn pass(&mut self, input: &[u8], from: usize, items: usize) -> Option<usize> {
        let (marks, at) = self.passed(input, from, items)?;
        *self = marks;
        Some(at)
    }

    over_blocks! {
        fn passed = Marks::pass_all(from: usize, items: usize) -> Option<(Marks, usize)>
    }

    #[inline(always)]
    fn pass_all(
        mut self,
        input: &[u8],
        by: impl Blocks,
        from: usize,
        items: usize,
    ) -> Option<(Self, usize)> {
        // How many containers are open inside the array.
        let mut open = 0;
        // Commas still to pass, and items that started.
        let mut left = items;
        let mut started = 0;
        // The block's bytes that are not passed, and whether a scalar goes on into it.
        let mut ahead = u64::MAX;
        let mut goes_on = 0;
        let mut strings;
        // The first item starts outside every string.
        (self.block, self.escaped, self.in_string) = (from, 0, 0);
        (self, strings) = self.classify_strings(input, by);
        loop {
            let nests = (self.open | self.close) & self.left;
            let closed = (self.close & self.left).count_ones() as usize;
            if closed < open {
                // No item ends here.
                open += (self.open & self.left).count_ones() as usize;
                open -= closed;
                self.block += 64;
                if self.block >= input.len() {
                    return None;
                }
                (self, strings) = self.classify_strings(input, by);
                if self.in_long_string() {
                    let behind = self.past_string(input)?.block;
                    (self.block, self.escaped, self.in_string) = (behind, 0, 0);
                    (self, strings) = self.classify_strings(input, by);
                }
                ahead = u64::MAX;
                continue;
            }
            loop {
                if open != 0 {
                    // Only a closer can end the item, so each brings the openers before it along.
                    let close = self.close & self.left;
                    let passed = close ^ close.wrapping_sub(1);
                    open += (self.open & self.left & passed).count_ones() as usize;
                    if close == 0 {
                        break;
                    }
                    open -= 1;
                    ahead = !passed;
                    self.left &= ahead;
                    continue;
                }
                let nest = self.left & nests;
                // The commas before the next bracket are the array's own.
                let before = !nest & nest.wrapping_sub(1);
                let mut commas = self.left & before;
                let own = ahead & before;
                let ended = commas.count_ones() as usize;
                if ended >= left {
                    let all = commas;
                    for _ in 1..left {
                        commas &= commas - 1;
                    }
                    let bit = commas.trailing_zeros();
                    started += self.scalars(
                        input,
                        strings.inside,
                        own & !(u64::MAX << bit),
                        all,
                        &mut goes_on,
                    );
                    self.left &= u64::MAX << bit << 1;
                    return (started == items).then_some((self, self.block + bit as usize));
                }
                left -= ended;
                if own != commas {
                    started += self.scalars(input, strings.inside, own, commas, &mut goes_on);
                } else {
                    goes_on = 0;
                }
                // The bracket there opens an item, unless it closes the array.
                started += usize::from(nest != 0);
                if nest == 0 {
                    break;
                }
                let bit = nest.trailing_zeros();
                ahead = u64::MAX << bit << 1;
                self.left &= ahead;
                if self.open >> bit & 1 != 0 {
                    open += 1;
                } else {
                    // The last item has no comma behind it.
                    return (started == items - left + 2)
                        .then_some((self, self.block + bit as usize));
                }
            }
            self.block += 64;
            if self.block >= input.len() {
                return None;
            }
            (self, strings) = self.classify_strings(input, by);
            ahead = u64::MAX;
            if self.in_long_string() {
                if open == 0 {
                    started += self.scalars(input, strings.inside, ahead, 0, &mut goes_on);
                }
                goes_on = 0;
                let behind = self.past_string(input)?.block;
                (self.block, self.escaped, self.in_string) = (behind, 0, 0);
                (self, strings) = self.classify_strings(input, by);
            }
        }
    }

    /// How many scalars start among the bytes `own` of the block, none of them in a container, with
    /// `commas` between them and `inside` the bytes that stand in strings. `goes_on`: the last byte before the block belongs to one, and then
    /// whether the block's last does.
    #[inline(always)]
    fn scalars(
        &self,
        input: &[u8],
        inside: u64,
        own: u64,
        commas: u64,
        goes_on: &mut u64,
    ) -> usize {
        let text = own & !commas & (inside | !blanks(input, self.block));
        // A quote that opens a string starts one, whatever stands before it.
        let starts = text & !(text << 1 | *goes_on) | text & inside & !(inside << 1 | *goes_on);
        *goes_on = text >> 63;
        starts.count_ones() as usize
    }
}

#[cfg(test)]
mod tests {
    use alloc::{format, string::String, vec::Vec};

    use super::{Segment, value_at_path};

    /// The rest of a long object is passed at once behind a key that was met, and a later member of that
    /// name still counts, however far behind it stands and however it is spelled.
    #[test]
    fn the_last_member_of_a_name_counts_in_a_long_object() {
        let others = [
            r#""m":1"#,
            r#""k":{"b":[1,{"c":"}"}]}"#,
            r#""note":"a \"q\" \u00e9, {x}""#,
            r#""l":"text without the name""#,
        ];
        // In the list every second object repeats it, so that the search is put off now and then too.
        for later in [Some(r#""name":2"#), Some(r#""n\u0061me":2"#), None] {
            for at in 1..40 {
                let mut members: Vec<&str> = (0..40).map(|nth| others[nth % 4]).collect();
                members.insert(0, r#""name":1"#);
                if let Some(later) = later {
                    members.insert(at, later);
                }
                let object = format!("{{{}}}", members.join(","));
                let path = [Segment::Key("name".into())];
                let want = later.map_or("1", |_| "2");
                let found = value_at_path(object.as_bytes(), &path, false, 128);
                assert_eq!(found, Some(want), "{object}");
                let plain = object.replacen(later.unwrap_or("none"), others[0], 1);
                let list = format!("[{object},{plain},{object},{plain}, {plain}]");
                let path = [Segment::Any, Segment::Key("name".into())];
                let every = super::values_on_path(list.as_bytes(), true, &path, 128, true);
                let every = every.expect("clean").places.into_iter();
                let every: Vec<_> = every.map(|(from, to, _)| &list[from..to]).collect();
                assert_eq!(every, [want, "1", want, "1", "1"], "{list}");
            }
        }
        // Nothing closes it.
        let cut = format!("{{\"name\":1{}", ",\"a\":2".repeat(20));
        let path = [Segment::Key("name".into())];
        assert_eq!(value_at_path(cut.as_bytes(), &path, false, 128), None);
    }

    /// A key is found wherever it first stands in a long object, and nothing that only looks like it is
    /// taken for it: a deeper key, a value, a longer name, text inside a string.
    #[test]
    fn a_search_finds_the_member_and_no_look_alike() {
        let long = format!(
            r#""t":"{}\"name\":7 {}""#,
            "x".repeat(300),
            "\\\\".repeat(200)
        );
        let others = [
            r#""k":{"name":[1,{"name":"}"}]}"#,
            r#""v":"name""#,
            r#""names":3,"nam":4"#,
            r#""note":"a \"name\": \u00e9 \n, {x""#,
            r#""list":["name",{"name":5},"name"]"#,
            &long,
            r#""n":[ ]"#,
        ];
        let keys = [
            ("name", &["name", r"n\u0061me", r"nam\u0065"][..]),
            ("a/b", &["a/b", r"a\/b", r"a\u002fb"]),
            ("é", &["é", r"\u00e9"]),
        ];
        for (key, spelled) in keys {
            for spelled in spelled {
                for at in 0..30 {
                    for gap in 0..5 {
                        let mut members: Vec<&str> = (0..30)
                            .map(|nth| others[(nth + gap) % others.len()])
                            .collect();
                        let member = format!("{}\"{spelled}\" :{at}", " ".repeat(13 * gap));
                        members.insert(at, &member);
                        let object = format!("{{{}}}", members.join(","));
                        let path = [Segment::Key(key.into())];
                        let want = format!("{at}");
                        let found = value_at_path(object.as_bytes(), &path, false, 128);
                        // An escaped spelling may be left to the reader of the whole text.
                        let left = spelled.contains(char::from(92)) && found.is_none();
                        assert!(left || found == Some(&want), "{found:?} {object}");
                        members.remove(at);
                        let without = format!("[{{{}}},{object}]", members.join(","));
                        let path = [Segment::Any, Segment::Key(key.into())];
                        let every =
                            super::values_on_path(without.as_bytes(), true, &path, 128, true);
                        let places = every.map(|every| every.places);
                        let every: Option<Vec<_>> = places.map(|all| {
                            all.iter()
                                .map(|&(from, to, _)| &without[from..to])
                                .collect()
                        });
                        let left = spelled.contains(char::from(92)) && every.is_none();
                        assert!(
                            left || every == Some([&*want].into()),
                            "{every:?} {without}"
                        );
                        // By prefix `names` counts too, twice in each object at most.
                        let prefix = crate::AzaJsonKeyPattern::Prefix(key.into());
                        let path = [Segment::Any, Segment::KeyPattern(prefix)];
                        let every =
                            super::values_on_path(without.as_bytes(), true, &path, 128, true);
                        let Some(every) = every else { continue };
                        let longer = without.matches("\"names\":3").count();
                        let met = 1 + if key == "name" { longer } else { 0 };
                        assert_eq!(every.places.len(), met, "{without}");
                    }
                }
            }
        }
    }

    /// Items of every kind, at every distance from the blocks they are counted in.
    #[test]
    fn an_index_counts_the_items_of_its_own_array_alone() {
        let kinds = [
            "1",
            r#""],[{,""#,
            r#"{"a":[1,2],"b":{"c":[]}}"#,
            r#"[[1,2],[3,[4,5]],{}]"#,
            r#""\\\",]""#,
            "null",
            "[]",
        ];
        let long = format!("\"{}\"", "x,]".repeat(60));
        let deep = format!("{}{}", "[1,".repeat(90) + "2", "]".repeat(90));
        for lead in 0..70 {
            for turn in 0..3 {
                let items: Vec<&str> = (0..40)
                    .map(|nth| match nth * (turn + 1) % 9 {
                        7 => long.as_str(),
                        8 => deep.as_str(),
                        // A run of numbers alone fills whole blocks.
                        _ if turn == 2 && nth < 30 => "7",
                        kind => kinds[kind],
                    })
                    .collect();
                let mut input = " ".repeat(lead);
                input.push('[');
                input += &items.join(",");
                input.push(']');
                for nth in 0..items.len() + 3 {
                    for first in [true, false] {
                        let found =
                            value_at_path(input.as_bytes(), &[Segment::Index(nth)], first, 128);
                        assert_eq!(found, items.get(nth).copied(), "{nth} of {input}");
                    }
                }
            }
        }
        // A missing comma: the item is not the one behind that many commas.
        for lead in 0..70 {
            for (nth, items) in [
                (1, "{\"i\":0} {\"i\":1}, {\"i\":2}"),
                (1, "{\"i\":0}\n{\"i\":1},{\"i\":2}"),
                (1, "\"a\" \"b\", \"c\""),
                (1, "\"a\"\"b\",\"c\""),
                (2, "1, 2 3, 4"),
                (1, "[1]2,3"),
                (1, "1 [2],3"),
                (1, "1,,2"),
                (3, "1 2"),
            ] {
                let input = format!("{}[{items}]", " ".repeat(lead));
                let found = value_at_path(input.as_bytes(), &[Segment::Index(nth)], true, 128);
                assert_eq!(found, None, "{nth} of {input}");
            }
        }
        let cut = String::from("[1,[2,3],4");
        assert_eq!(
            value_at_path(cut.as_bytes(), &[Segment::Index(5)], true, 128),
            None
        );
    }
}
