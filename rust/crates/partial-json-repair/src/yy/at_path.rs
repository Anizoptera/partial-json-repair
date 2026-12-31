//! The values at a path, found without reading what stands beside it.
//!
//! Two loops share the work. A scan lists the places that can decide something, brackets outside strings
//! and strings that may be a name on the path ([`Ahead`]). The walk goes from one listed place to the next,
//! so a member the path does not name costs it nothing. The first few members are looked at one by one, since
//! a list costs more than a short text or a member near the start. A container beside the path that is longer than the
//! list costs two bit counts for each block of 64 bytes.
//!
//! What is passed over is taken for what it looks like; a value led to is checked, since only that
//! tells that it ends where its text seems to. Where a path leads to several values, the containers
//! on it have to close as they were opened and nothing may follow the root: matches are handed out
//! only of text that holds together.

use alloc::vec::Vec;
use core::ops::Range;

use partial_json_repair_kernels::{Blocks, Common, FirstBytes};
#[cfg(all(target_arch = "x86_64", feature = "std"))]
use partial_json_repair_kernels::{Wide, Widest};

use super::{
    Doc, InPlace, Kind, SharedDoc,
    excerpts::{Excerpt, Excerpts, closing_quote},
    places::Name,
    recover::is_json_value,
    search::string_end,
};
use crate::{AzaJsonKeyPattern, AzaJsonPathSegment as Segment, yy_fan::Keys};

/// The values a path that fans out leads to, in the order of the input, one behind the other in
/// `doc`.
pub(crate) struct OnPath {
    pub(crate) doc: SharedDoc,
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
    let mut listed = None;
    let end = every.follow(layout_end(input, 0), path, &mut listed)?;
    // Behind another root the path starts anew.
    (layout_end(input, end) == input.len()).then(|| OnPath {
        doc: every.excerpts.finish().into(),
        places: every.places.unwrap_or_default(),
    })
}

/// What becomes of the values a walk is led to.
trait Led {
    /// Whether a path may lead to several.
    const MANY: bool;

    /// Takes the value at `at`: the comma or closer behind it, which `separator` finds for one that is
    /// not read.
    fn take(
        &mut self,
        input: &[u8],
        at: usize,
        separator: impl FnOnce() -> Option<usize>,
    ) -> Option<usize>;

    /// Takes the number at place `nth` of each array in a list whose next item starts at `at`, as far as
    /// they are plain ([`Every::nth_of_each`]). Where it stopped: at an item, or at the closer of the list.
    fn take_nth_of_each(&mut self, at: usize, nth: usize) -> Option<usize>;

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
    fn take(
        &mut self,
        input: &[u8],
        at: usize,
        _: impl FnOnce() -> Option<usize>,
    ) -> Option<usize> {
        if self.places.is_none()
            && let Some((number, end)) = self.input.double(at)
        {
            self.excerpts.double(number);
            return separator_at(input, end);
        }
        separator_at(input, self.read(input, at)?)
    }

    #[inline(always)]
    fn take_nth_of_each(&mut self, at: usize, nth: usize) -> Option<usize> {
        // Where a value stands is noted only of one read alone.
        (self.places.is_none()).then(|| self.nth_of_each(at, nth))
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
    pub(super) fn follow(
        &mut self,
        at: usize,
        path: &[Segment<'_>],
        listed: &mut Listed,
    ) -> Option<usize> {
        walk(self.input.input, at, path, false, self, listed)
    }

    /// Takes the number at place `nth` of each array in a list whose next item starts at `item`: points,
    /// ranges and table rows. Most fit in one block and hold numbers alone, so one look tells all of it
    /// ([`numbers_at_once`]), where a walk that may meet anything stores its state at each step.
    ///
    /// It stops at the first item that holds a container, is too short, has no number there or is damaged,
    /// with nothing of it taken, or at what stands where the list closes.
    #[inline(never)]
    fn nth_of_each(&mut self, mut item: usize, nth: usize) -> usize {
        let input = self.input.input;
        let byte = |at: usize| input.get(at).copied().unwrap_or(0);
        // How many items are read in turn before the next is tried at once again.
        let mut in_turn = 0;
        while byte(item) == b'[' {
            let mut found = None;
            if in_turn == 0 {
                found = numbers_at_once(input, item, nth);
            }
            if found.is_none() {
                in_turn = if in_turn == 0 { 15 } else { in_turn - 1 };
                found = numbers_in_turn(input, item, nth);
            }
            let Some((from, end, closer)) = found else {
                break;
            };
            let Some((number, stop)) = self.input.double(from) else {
                break;
            };
            if stop != end && layout_end(input, stop) != end {
                break;
            }
            let behind = layout_end(input, closer + 1);
            match byte(behind) {
                b',' => {
                    let next = layout_end(input, behind + 1);
                    if byte(next) == b']' {
                        // Behind the comma an item is missing, which only recovery mends.
                        break;
                    }
                    item = next;
                }
                b']' => item = behind,
                _ => break,
            }
            self.excerpts.double(number);
        }
        item
    }

    /// Takes a value by copying it: where it ends.
    #[inline(never)]
    fn read(&mut self, input: &[u8], at: usize) -> Option<usize> {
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
                end
            }
        };
        if let Some(places) = &mut self.places {
            places.push((at, end, value));
        }
        Some(end)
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
    fn take(
        &mut self,
        input: &[u8],
        at: usize,
        separator: impl FnOnce() -> Option<usize>,
    ) -> Option<usize> {
        let after = separator()?;
        self.0 = Some(at..after - layout_before(&input[at..after]));
        Some(after)
    }

    fn take_nth_of_each(&mut self, _: usize, _: usize) -> Option<usize> {
        None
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
    let at = layout_end(input, 0);
    // No path leads into a lone word or number, and where that ends nobody asks here.
    if !path.is_empty() && !matches!(input.get(at), Some(b'{' | b'[')) {
        return None;
    }
    value_from(input, at, path, first, max_depth)?.0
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
    let mut listed = None;
    let end = walk(input, at, path, first, &mut last, &mut listed)?;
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
    far_closer(&input[..label], Marks::at(start + 1), 1).is_none()
}

/// The name a step looks for, as one word to compare a key with.
#[derive(Clone, Copy)]
struct Sought {
    /// The first eight bytes of a key it names, its closing quote included where the name is the whole of
    /// the key, and which of them the name decides.
    word: u64,
    decides: u64,
    /// The byte behind the opening quote of such a key.
    first: u8,
    /// Whether the word tells all of it.
    told: bool,
    /// Whether the name is the whole of the key, not only its start.
    whole: bool,
    len: usize,
}

impl Sought {
    const NOTHING: Self = Self {
        word: 0,
        decides: 0,
        first: 0,
        told: false,
        whole: false,
        len: 0,
    };

    #[inline(always)]
    fn of(name: &[u8], whole: bool) -> Self {
        let len = name.len();
        let start = Name::of(name).first_eight();
        let mut word = start;
        let mut decided = len.min(8);
        if whole && len < 8 {
            word |= u64::from(b'"') << (8 * len);
            decided += 1;
        }
        Self {
            word,
            decides: u64::MAX >> (64 - 8 * decided),
            first: word as u8,
            // A key spells these two with an escape.
            told: len + usize::from(whole) <= 8
                && equal_bytes(start, b'"') | equal_bytes(start, b'\\') == 0,
            whole,
            len,
        }
    }

    /// Where the key at `quote` ends if this names it. The outer `None`: only the whole text tells.
    #[inline(always)]
    fn end(&self, input: &[u8], quote: usize, name: &[u8]) -> Option<Option<usize>> {
        let at = quote + 1;
        if let Some(eight) = input.get(at..).and_then(<[u8]>::first_chunk::<8>) {
            let key = u64::from_le_bytes(*eight);
            let differs = (key ^ self.word) & self.decides;
            if differs != 0 {
                // An escape there may still spell it.
                if (key >> (differs.trailing_zeros() & 56)) as u8 != b'\\' {
                    return Some(None);
                }
            } else if self.told {
                if self.whole {
                    return Some(Some(at + self.len + 1));
                }
                // Most keys end soon behind the start they share.
                let quote = equal_bytes(key, b'"').isolate_lowest_one();
                if quote != 0 && equal_bytes(key, b'\\') & (quote - 1) == 0 {
                    return Some(Some(at + quote.trailing_zeros() as usize / 8 + 1));
                }
            }
        }
        key_end(input, quote, name, self.whole)
    }
}

/// The top bit of each byte of `word` that is `byte`. Only the lowest is sure, and that none is.
#[inline(always)]
const fn equal_bytes(word: u64, byte: u8) -> u64 {
    const ONES: u64 = u64::MAX / 0xff;
    let zero = word ^ (ONES * byte as u64);
    zero.wrapping_sub(ONES) & !zero & ONES << 7
}

/// [`Sought::end`] byte by byte.
#[inline(never)]
fn key_end(input: &[u8], quote: usize, name: &[u8], whole: bool) -> Option<Option<usize>> {
    let told = if whole {
        string_end(input, quote, name).ok()
    } else {
        match starts_so(input, quote + 1, name) {
            Some(true) => Some(Some(string_close(input, quote + 1 + name.len())?.0 + 1)),
            told => told.map(|_| None),
        }
    };
    told.or_else(|| {
        // What a value spells does not matter.
        let end = string_close(input, quote + 1)?.0 + 1;
        (input.get(layout_end(input, end)) != Some(&b':')).then_some(None)
    })
}

/// A container on the path.
#[derive(Clone, Copy)]
struct Entered {
    /// The member the step into it looks for, if it is an object.
    sought: Sought,
    /// The byte it has to end with.
    closer: u8,
    /// Of an array, how many items after the current one the path names too. Of an object, how much
    /// was taken before it ([`Led::len`]).
    count: usize,
}

/// Of an array at `item` that holds numbers alone, without blanks: where the one at place `nth` starts,
/// the comma or bracket behind it, and the closer. All of it is told by one block, so that the next item
/// is known before a number of this one is read, and the processor works on several.
#[inline(always)]
fn numbers_at_once(input: &[u8], item: usize, nth: usize) -> Option<(usize, usize, usize)> {
    use sonic_simd::{Mask as _, Simd as _, u8x64};
    let block = input.get(item..item + BLOCK)?;
    // SAFETY: a block is 64 bytes long.
    let bytes = unsafe { u8x64::from_slice_unaligned_unchecked(block) };
    let commas = bytes.eq(&u8x64::splat(b',')).bitmask();
    // What writes numbers and commas are the bytes from `+` to `9`, and a slash, which stands in no
    // JSON. The item's opener is none of them, and its closer is the first after it.
    let others = (bytes.le(&u8x64::splat(b'*')) | bytes.gt(&u8x64::splat(b'9'))).bitmask();
    let closer = (others & (others - 1)).isolate_lowest_one();
    let inside = commas & closer.wrapping_sub(1);
    // Two commas with nothing between, or none before the first.
    let empty = inside & (inside << 1 | 2);
    let mut ends = inside | closer;
    let mut from = 1;
    for _ in 0..nth {
        from = ends.trailing_zeros() as usize + 1;
        ends &= ends.wrapping_sub(1);
    }
    let closer = closer.trailing_zeros() as usize;
    (ends != 0 && empty == 0 && block.get(closer) == Some(&b']')).then(|| {
        let end = item + ends.trailing_zeros() as usize;
        (item + from, end, item + closer)
    })
}

/// [`numbers_at_once`] of an array that is longer, or whose skipped items may be any scalar.
#[inline(never)]
fn numbers_in_turn(input: &[u8], item: usize, nth: usize) -> Option<(usize, usize, usize)> {
    let mut from = layout_end(input, item + 1);
    for _ in 0..nth {
        let comma = past_scalar(input, from);
        if comma == from || input.get(comma) != Some(&b',') {
            return None;
        }
        from = layout_end(input, comma + 1);
    }
    let end = past_scalar(input, from);
    let closer = if input.get(end) == Some(&b',') {
        plain_closer(input, end)
    } else {
        end
    };
    (input.get(closer) == Some(&b']')).then_some((from, end, closer))
}

/// The first byte that is not blank behind the scalar at `at`, taken for what it looks like; where there
/// is none, or the input ends too soon behind it, `at` itself.
#[inline(always)]
fn past_scalar(input: &[u8], start: usize) -> usize {
    use sonic_simd::{Mask as _, Simd as _, u8x32};
    /// Behind a string, a word or the exponent of the number at `start`.
    #[inline(never)]
    fn other(input: &[u8], start: usize) -> usize {
        let rest = &input[start..];
        let end = match rest.first() {
            Some(b'"') => string_close(input, start + 1).map(|(close, _)| close + 1),
            Some(b'-' | b'0'..=b'9') => rest
                .iter()
                .position(|b| !matches!(b, b'0'..=b'9' | b'-' | b'+' | b'.' | b'e' | b'E'))
                .map(|len| start + len),
            _ => [&b"true"[..], b"false", b"null"]
                .iter()
                .find(|word| rest.starts_with(word))
                .map(|word| start + word.len()),
        };
        end.map_or(start, |end| layout_end(input, end))
    }
    // A number is hardly ever longer. Whether it passes half of that is a guess often lost.
    let Some(block) = input.get(start..start + 32) else {
        return start;
    };
    // SAFETY: a block is 32 bytes long.
    let bytes = unsafe { u8x32::from_slice_unaligned_unchecked(block) };
    // Signs, points and digits are the bytes from `-` to `9`, and a slash, which stands in no JSON.
    let ends = (bytes.le(&u8x32::splat(b',')) | bytes.gt(&u8x32::splat(b'9'))).bitmask();
    let end = start + ends.trailing_zeros() as usize;
    if end != start && matches!(input.get(end), Some(b',' | b']')) && ends != 0 {
        end
    } else {
        other(input, start)
    }
}

/// The closer of the array that goes on at `at`, if it holds neither containers nor strings from there
/// on; else `at`.
#[inline(always)]
fn plain_closer(input: &[u8], at: usize) -> usize {
    use sonic_simd::{Mask as _, Simd as _, u8x32};
    for (nth, block) in input[at..].as_chunks::<32>().0.iter().enumerate() {
        // SAFETY: a block is 32 bytes long.
        let bytes = unsafe { u8x32::from_slice_unaligned_unchecked(block) };
        let stops = bytes.eq(&u8x32::splat(b']'))
            | bytes.eq(&u8x32::splat(b'['))
            | bytes.eq(&u8x32::splat(b'{'))
            | bytes.eq(&u8x32::splat(b'"'));
        let stops = stops.bitmask();
        if stops != 0 {
            let stop = at + 32 * nth + stops.trailing_zeros() as usize;
            return if input[stop] == b']' { stop } else { at };
        }
    }
    at
}

/// How many runs in a row may take one number at most before no more is tried: starting one costs about
/// what a step does.
const VAIN_RUNS: u32 = 8;

/// Containers on a path that need no allocation.
const INLINE: usize = 8;

/// Defines a function that looks at blocks, out of line, whose `$body` x86_64 has twice more. For a CPU
/// with AVX2: masks of half the instructions, and counts of brackets that take one instead of a dozen. For
/// one with AVX-512 too: comparisons that are masks. The body is handed the vectors found, so that the CPU
/// is asked once for all of it and each copy holds its own kernels alone.
macro_rules! over_blocks {
    ($(#[$doc:meta])* fn $name:ident [$($led:ident: $bound:ident)?] ($($arg:ident: $type:ty),*) -> $out:ty = $body:path) => {
        $(#[$doc])*
        #[inline(never)]
        fn $name $(<$led: $bound>)? ($($arg: $type),*) -> $out {
            #[cfg(all(target_arch = "x86_64", feature = "std"))]
            {
                #[target_feature(enable = "avx2,bmi1,bmi2,popcnt,pclmulqdq")]
                fn wide $(<$led: $bound>)? (by: Wide $(, $arg: $type)*) -> $out {
                    $body(by $(, $arg)*)
                }
                #[target_feature(enable = "avx2,bmi1,bmi2,popcnt,pclmulqdq,avx512f,avx512bw,avx512vl")]
                fn widest $(<$led: $bound>)? (by: Widest $(, $arg: $type)*) -> $out {
                    $body(by $(, $arg)*)
                }
                if let Some(by) = Widest::found() {
                    // SAFETY: the CPU has just been found to have all of them.
                    return unsafe { widest(by $(, $arg)*) };
                }
                if let Some(by) = Wide::found() {
                    // SAFETY: the CPU has just been found to have all of them.
                    return unsafe { wide(by $(, $arg)*) };
                }
            }
            $body(Common $(, $arg)*)
        }
    };
}

over_blocks! {
    /// [`Marks::pass`] for items of any kind, however far they go.
    fn passed[](input: &[u8], from: usize, items: usize) -> Option<usize> = pass_all
}

over_blocks! {
    /// The closer that ends the outermost of the `deep` containers open where `marks` stand.
    fn far_closer[](input: &[u8], marks: Marks, deep: u32) -> Option<usize> = close_far
}

over_blocks! {
    /// Lists the next places of `ahead`.
    fn list_next[](input: &[u8], ahead: &mut Ahead<'_>) -> () = list_blocks
}

/// Leads `led` to every value `path` names from the value at `at` on, or to the `first` alone: where
/// that value ends, or where the walk had all it came for.
///
/// All it knows of where it stands is a place in the input. What decides behind it is told by a list of
/// places ([`Ahead`]) that a loop of its own writes: a walk that classified blocks itself carried their
/// marks from step to step through memory, and took 2 to 3 times the instructions.
#[inline(never)]
fn walk<L: Led>(
    input: &[u8],
    mut at: usize,
    path: &[Segment<'_>],
    first: bool,
    led: &mut L,
    listed: &mut Listed,
) -> Option<usize> {
    let none = Entered {
        sought: Sought::NOTHING,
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
    let mut ahead = Ahead::from(at, listed);
    for (entered, step) in entered.iter_mut().zip(path) {
        match step {
            Segment::Key(key) => entered.sought = Sought::of(key.bytes(), true),
            Segment::KeyPattern(AzaJsonKeyPattern::Prefix(prefix))
                if !prefix.bytes().is_empty() =>
            {
                entered.sought = Sought::of(prefix.bytes(), false);
            }
            _ => continue,
        }
        ahead.names.add(entered.sought.first);
    }
    // How many steps of the path lead to the value at `at`.
    let mut taken = 0;
    // The step that names one item of each array in a list (`[*][1]`), if the path ends so.
    let (mut last, nth) = match path {
        [.., Segment::Any, Segment::Index(nth)] if L::MANY => (path.len() - 1, *nth),
        _ => (usize::MAX, 0),
    };
    let mut vain = 0;
    'values: loop {
        // The comma or closer behind the value at `at`. Of an object on the path its opener, which
        // stands for a comma before the first member.
        let mut after = 'value: {
            if taken == last {
                let before = led.len();
                let stop = led.take_nth_of_each(at, nth).unwrap_or(at);
                vain = if led.len() - before < 2 { vain + 1 } else { 0 };
                if vain == VAIN_RUNS {
                    last = usize::MAX;
                }
                if stop != at {
                    at = stop;
                    if input.get(at) == Some(&b']') {
                        // The list closes behind the last of the items taken together.
                        break 'value at;
                    }
                }
            }
            let Some(step) = path.get(taken) else {
                let after = led.take(input, at, || ahead.separator(input, at))?;
                if first {
                    return Some(after);
                }
                break 'value after;
            };
            let open = *input.get(at)?;
            if !enters(step, open) {
                // The path asks for a container this value is not.
                if matches!(open, b',' | b':' | b'}' | b']') {
                    return None;
                }
                if taken == 0 && enters(&Segment::Any, open) {
                    return Some(ahead.closer(input, at + 1)? + 1);
                }
                let after = ahead.separator(input, at)?;
                if taken == 0 {
                    return Some(after);
                }
                break 'value after;
            }
            // `]` and `}` both stand two behind their openers.
            entered[taken].closer = open + 2;
            entered[taken].count = match step {
                _ if open == b'{' => led.len(),
                Segment::Any => usize::MAX,
                Segment::Slice { from, to } => to.map_or(usize::MAX, |to| to - from - 1),
                _ => 0,
            };
            taken += 1;
            if open == b'{' {
                break 'value at;
            }
            let inside = layout_end(input, at + 1);
            if is_closer(*input.get(inside)?) {
                break 'value inside;
            }
            let before = match step {
                Segment::Index(before) | Segment::Slice { from: before, .. } => *before,
                _ => 0,
            };
            if before == 0 {
                at = inside;
                continue 'values;
            }
            let after = passed(input, inside, before)?;
            if input[after] == b',' {
                at = layout_end(input, after + 1);
                continue 'values;
            }
            after
        };
        // Look on in the innermost open container, whose step is `path[taken - 1]`.
        loop {
            let level = taken.checked_sub(1)?;
            let Entered { closer, count, .. } = entered[level];
            let byte = input[after];
            if byte == closer {
                taken = level;
                if taken == 0 {
                    return Some(after + 1);
                }
                after = separator_at(input, after + 1)?;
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
                after = ahead.closer(input, after + 1)?;
                continue;
            }
            // Where a key without quotes stands only the whole text tells what it names.
            let quote = layout_end(input, after + 1);
            match *input.get(quote)? {
                b'"' if matches!(byte, b',' | b'{') => {}
                b'}' if byte == b'{' => {
                    after = quote;
                    continue;
                }
                _ => return None,
            }
            let met = match path.get(level)? {
                Segment::Key(name) => {
                    let sought = &entered[level].sought;
                    let met = ahead.member(input, quote, sought, name.bytes())?;
                    if matches!(met, Met::Colon(_)) && led.len() != count {
                        // It replaces what an earlier member of this name led to.
                        led.forget(count);
                    }
                    met
                }
                Segment::KeyPattern(AzaJsonKeyPattern::Prefix(name))
                    if !name.bytes().is_empty() =>
                {
                    let sought = &entered[level].sought;
                    ahead.member(input, quote, sought, name.bytes())?
                }
                step => ahead.member_by_key(input, quote, step)?,
            };
            match met {
                Met::Colon(colon) => {
                    at = layout_end(input, colon + 1);
                    break;
                }
                Met::Closer(closer) => after = closer,
            }
        }
    }
}

/// Where the look for a member of an object ended: at the colon behind its key, or at the closer of the
/// object.
enum Met {
    Colon(usize),
    Closer(usize),
}

/// Whether the string whose text starts at `at` starts with `name`. `None`: an escape stands there, which
/// may spell it.
fn starts_so(input: &[u8], at: usize, name: &[u8]) -> Option<bool> {
    // A loop over bytes: names are short, and most strings that get here differ in the first few.
    for (nth, &byte) in name.iter().enumerate() {
        let met = input.get(at + nth).copied().unwrap_or(b'"');
        if met == b'\\' {
            return None;
        }
        if met != byte || met == b'"' {
            return Some(false);
        }
    }
    Some(true)
}

/// Whether what stands before the string at `quote` lets a member start there.
#[inline(always)]
fn starts_member(input: &[u8], quote: usize) -> bool {
    let starts = |byte: Option<&u8>| matches!(byte, Some(b',' | b'{'));
    starts(input[..quote].last()) || starts(input[..quote].trim_ascii_end().last())
}

/// The comma or closer behind a value that ends at `end`.
#[inline(always)]
fn separator_at(input: &[u8], end: usize) -> Option<usize> {
    let after = layout_end(input, end);
    matches!(input.get(after), Some(b',' | b'}' | b']')).then_some(after)
}

/// The closing quote of the key at `quote`, and whether `step`, `*` or a pattern, names it. `None`: an
/// escape spells another name than its own bytes, which only the whole document tells.
#[inline]
fn named_end(input: &[u8], quote: usize, step: &Segment<'_>) -> Option<(usize, bool)> {
    let (close, escaped) = string_close(input, quote + 1)?;
    let names = Keys::of(step);
    if escaped && !matches!(names, Keys::All) {
        return None;
    }
    Some((close, names.pass(&input[quote + 1..close])))
}

/// How long the number or word is that `text` starts with. `None`: something else than a comma or closer
/// ends it, and only the whole text tells what that is.
#[inline(always)]
fn scalar_len(text: &[u8]) -> Option<usize> {
    const ENDS: [bool; 256] = {
        let mut ends = [false; 256];
        let mut each: &[u8] = b",}]{[\":";
        while let [byte, rest @ ..] = each {
            ends[*byte as usize] = true;
            each = rest;
        }
        ends
    };
    let len = text.iter().position(|&byte| ENDS[usize::from(byte)])?;
    matches!(text[len], b',' | b'}' | b']').then(|| text[..len].trim_ascii_end().len())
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
    // Near the end of the input, where short texts are all their length.
    while let Some(&byte) = input.get(stop)
        && byte != b'\\'
        && byte >= b' '
    {
        if byte == b'"' {
            return Some((stop, false));
        }
        stop += 1;
    }
    let close = closing_quote(input, stop)?;
    Some((close, input[stop..close].contains(&b'\\')))
}

/// The closing quote of a string that is likely short, whose text starts at `at`: most names end in the
/// first eight bytes, which one word tells for less than a block does.
#[inline(always)]
fn short_string_close(input: &[u8], at: usize) -> Option<usize> {
    if let Some(eight) = input.get(at..).and_then(<[u8]>::first_chunk::<8>) {
        let text = u64::from_le_bytes(*eight);
        let quote = equal_bytes(text, b'"').isolate_lowest_one();
        if quote != 0 && equal_bytes(text, b'\\') & (quote - 1) == 0 {
            return Some(at + quote.trailing_zeros() as usize / 8);
        }
    }
    Some(string_close(input, at)?.0)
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

/// Where the whitespace that `at` may stand at ends. Compact text has none, and the scan of it as a part of
/// the walk, once for each place it is asked, cost every short walk a tenth in registers to save. One space
/// is what many writers put behind a comma and a colon.
#[inline(always)]
fn layout_end(input: &[u8], at: usize) -> usize {
    #[inline(never)]
    fn behind(input: &[u8], at: usize) -> usize {
        match input.get(at) {
            Some(b' ' | b'\n' | b'\r' | b'\t') => {
                at + partial_json_repair_kernels::skip_ws(&input[at..])
            }
            _ => at,
        }
    }
    match input.get(at) {
        Some(&byte) if byte <= b' ' => {
            if byte == b' ' && input.get(at + 1).is_some_and(|&next| next > b' ') {
                at + 1
            } else {
                behind(input, at)
            }
        }
        _ => at,
    }
}

fn layout_before(text: &[u8]) -> usize {
    text.len() - text.trim_ascii_end().len()
}

/// The last block, filled up with spaces.
#[cold]
#[inline(never)]
fn last_block(input: &[u8], at: usize) -> [u8; BLOCK] {
    let mut block = [b' '; BLOCK];
    let rest = input.get(at..).unwrap_or_default();
    block[..rest.len()].copy_from_slice(rest);
    block
}

/// Names the block at `at` in the input, or a copy of the last one.
macro_rules! block_at {
    ($block:ident = $input:expr, $at:expr) => {
        // Assigned only where it is needed: a buffer filled beforehand cost each block four stores.
        let copy;
        let $block = match $input.get($at..).and_then(<[u8]>::first_chunk::<BLOCK>) {
            Some(block) => block,
            None => {
                copy = last_block($input, $at);
                &copy
            }
        };
    };
}

/// Which bytes of the block at `at` are blank, those behind the input included.
#[inline(always)]
fn blanks(input: &[u8], at: usize) -> u64 {
    use sonic_simd::{Mask, Simd, u8x64};
    block_at!(block = input, at);
    // SAFETY: a block is 64 bytes long.
    let bytes = unsafe { u8x64::from_slice_unaligned_unchecked(block) };
    bytes.le(&u8x64::splat(b' ')).bitmask()
}

/// Bytes looked at together.
const BLOCK: usize = 64;
/// How many whole blocks a string fills before its quote is looked for on its own.
const LONG_STRING: u64 = 4;

/// A scan over blocks: the brackets and commas outside strings of the block it stands at, and what the next
/// one needs to know.
#[derive(Clone, Copy)]
struct Marks {
    /// Where the block starts.
    block: usize,
    /// Its openers and closers outside strings, and those with its commas.
    open: u64,
    close: u64,
    all: u64,
    /// Where strings open in it.
    openers: u64,
    /// The next block's first byte is escaped, or inside a string.
    escaped: u64,
    in_string: u64,
    /// How many blocks up to this one hold nothing but the inside of a string.
    filled: u64,
}

impl Marks {
    /// Before the block at `at`, a place outside every string.
    #[inline(always)]
    const fn at(at: usize) -> Self {
        Self {
            block: at,
            open: 0,
            close: 0,
            all: 0,
            openers: 0,
            escaped: 0,
            in_string: 0,
            filled: 0,
        }
    }

    /// Classifies the block: which of its bytes stand in strings, opening quotes included.
    #[inline(always)]
    fn classify(&mut self, by: impl Blocks, input: &[u8]) -> u64 {
        block_at!(block = input, self.block);
        let block = by.nesting(block);
        let inside = self.strings(by, block.quote, block.backslash);
        self.open = block.opens & !inside;
        self.close = block.closes & !inside;
        self.all = (block.commas | block.opens | block.closes) & !inside;
        inside
    }

    /// Goes on over the strings of the block, whose quotes and backslashes those are: which of its bytes
    /// stand in one, opening quotes included.
    #[inline(always)]
    fn strings(&mut self, by: impl Blocks, mut quotes: u64, backslashes: u64) -> u64 {
        const EVEN: u64 = 0x5555_5555_5555_5555;
        let backslash = backslashes & !self.escaped;
        if backslash | self.escaped != 0 {
            let follows = backslash << 1 | self.escaped;
            let odd = backslash & !EVEN & !follows;
            let (even, overflow) = odd.overflowing_add(backslash);
            self.escaped = u64::from(overflow);
            quotes &= !((EVEN ^ (even << 1)) & follows);
        }
        let inside = by.between_quotes(quotes) ^ self.in_string;
        self.openers = inside & !(inside << 1 | self.in_string & 1);
        self.in_string = 0u64.wrapping_sub(inside >> 63);
        self.filled = if inside == u64::MAX {
            self.filled + 1
        } else {
            0
        };
        inside
    }

    /// Whether the string that goes on behind the block is so long that looking for its quote pays.
    ///
    /// Whether a string of about a block goes on is a guess the processor loses half the time, and the
    /// scan cannot go on before the quote is found. Leaving at the first such block took 2.2 to 2.6x
    /// the cycles on strings of 100 to 160 bytes. Waiting costs a tenth to a fifth from 600 bytes on.
    #[inline(always)]
    const fn in_long_string(&self) -> bool {
        self.filled >= LONG_STRING
    }

    /// Where that string ends, once the block is passed: finding its quote costs far less than classifying it.
    #[inline(always)]
    fn past_string(&self, input: &[u8]) -> Option<usize> {
        let from = self.block + usize::from(self.escaped != 0);
        let quote = partial_json_repair_kernels::closing_quote(input, from);
        (quote < input.len()).then_some(quote + 1)
    }
}

/// The places in the input that decide what a walk does, in their order: every bracket outside strings,
/// and every string that may be a name on the path. They are listed some blocks ahead, more each time the
/// list is used up, so that a walk that ends soon or jumps far has not looked at much for nothing.
struct Ahead<'r> {
    /// Behind `base`. Those from `next` to `len` are still to come.
    places: &'r mut [u32],
    /// What becomes `places` once any are listed.
    room: Option<&'r mut Listed>,
    /// How many members are still looked at one by one before any place is listed.
    looks: u32,
    next: usize,
    len: usize,
    base: usize,
    /// What the names on the path start with.
    names: FirstBytes,
    /// The state of the scan at the first block that is not listed.
    marks: Marks,
    /// How many bytes are listed together next time.
    span: usize,
}

/// Room for the places a walk lists, kept from one walk to the next and made for the first that lists
/// any: to clear it cost a short one as much as all it did.
pub(super) type Listed = Option<[u32; 256]>;

impl<'r> Ahead<'r> {
    /// The first span, and the longest.
    const FIRST: usize = 2 * BLOCK;
    const LONGEST: usize = 64 * BLOCK;
    /// How many members are looked at one by one. A message, a line of a log or a short answer ends or
    /// has its member by then, and to list its places cost more than all else.
    const LOOKS: u32 = 8;

    #[inline(always)]
    fn from(at: usize, room: &'r mut Listed) -> Self {
        Self {
            places: &mut [],
            room: Some(room),
            looks: Self::LOOKS,
            next: 0,
            len: 0,
            base: at,
            names: FirstBytes::default(),
            marks: Marks::at(at),
            span: Self::FIRST,
        }
    }

    /// The next place, and what stands there. `None` at the end of the input.
    #[inline(always)]
    fn next(&mut self, input: &[u8]) -> Option<(usize, u8)> {
        while self.next >= self.len {
            if self.marks.block >= input.len() {
                return None;
            }
            if let Some(room) = self.room.take() {
                self.places = room.get_or_insert([0; 256]);
            }
            list_next(input, self);
        }
        let place = self.base + *self.places.get(self.next)? as usize;
        self.next += 1;
        Some((place, *input.get(place)?))
    }

    /// Lists anew from `at` on, a place outside every string.
    #[inline(always)]
    const fn start_at(&mut self, at: usize) {
        (self.next, self.len) = (0, 0);
        self.marks = Marks::at(at);
        self.span = Self::FIRST;
    }

    /// Moves on to `at`, a place outside every string.
    #[inline(always)]
    fn go_to(&mut self, at: usize) {
        if at >= self.marks.block {
            self.start_at(at);
        }
        let left = self.places.get(self.next..self.len).unwrap_or_default();
        let base = self.base;
        self.next += left
            .iter()
            .take_while(|&&place| base + (place as usize) < at)
            .count();
    }

    /// The comma or closer behind the value at `at`.
    #[inline(always)]
    fn separator(&mut self, input: &[u8], at: usize) -> Option<usize> {
        let end = match input.get(at)? {
            b'"' => string_close(input, at + 1)?.0 + 1,
            b'{' | b'[' => self.closer(input, at + 1)? + 1,
            _ => at + scalar_len(&input[at..])?,
        };
        separator_at(input, end)
    }

    /// The closer of the container that `at` stands in.
    #[inline(always)]
    fn closer(&mut self, input: &[u8], at: usize) -> Option<usize> {
        self.go_to(at);
        self.close(input)
    }

    /// The closer of the container the next place stands in.
    #[inline(always)]
    fn close(&mut self, input: &[u8]) -> Option<usize> {
        let mut deep = 1_u32;
        let left = self.places.get(self.next..self.len).unwrap_or_default();
        for (nth, &place) in left.iter().enumerate() {
            let place = self.base + place as usize;
            // Added up without a branch: which of them comes next is a guess often lost.
            let bracket = input.get(place)? | 0x20;
            deep += u32::from(bracket == b'{');
            deep -= u32::from(bracket == b'}');
            if deep == 0 {
                self.next += nth + 1;
                return Some(place);
            }
        }
        // It is a long one, and nothing in it needs a place on the list. The list goes on as far behind it as
        // it would have.
        let closer = far_closer(input, self.marks, deep)?;
        let span = self.span;
        self.start_at(closer + 1);
        self.span = span;
        Some(closer)
    }

    /// The next member, from `at` on, of the object `at` stands in that `sought`, the word for `name`,
    /// names. `None`: only a reader of the whole text can tell.
    #[inline(always)]
    fn member(&mut self, input: &[u8], at: usize, sought: &Sought, name: &[u8]) -> Option<Met> {
        let mut at = at;
        if self.looks != 0 {
            match self.member_in_turn(input, at, sought, name) {
                Ok(met) => return Some(met),
                Err(quote) => at = quote,
            }
        }
        self.go_to(at);
        loop {
            let (place, byte) = self.next(input)?;
            match byte {
                b'"' => {
                    let Some(end) = sought.end(input, place, name)? else {
                        continue;
                    };
                    // A key has a comma or the opener before it and a colon behind, a value neither.
                    // One without the other is damage.
                    let colon = layout_end(input, end);
                    match (starts_member(input, place), input.get(colon) == Some(&b':')) {
                        (false, false) => {}
                        (true, true) => return Some(Met::Colon(colon)),
                        _ => return None,
                    }
                }
                b'{' | b'[' => {
                    self.close(input)?;
                }
                _ => return Some(Met::Closer(place)),
            }
        }
    }

    /// [`Self::member`], one member after another as far as there are looks left. `Err`: the quote to look
    /// on from. A member that is not plain is left to the list, which passes over what it need not know.
    #[inline(never)]
    fn member_in_turn(
        &mut self,
        input: &[u8],
        mut quote: usize,
        sought: &Sought,
        name: &[u8],
    ) -> Result<Met, usize> {
        while self.looks != 0 {
            self.looks -= 1;
            let after = self.look(input, quote, sought, name);
            let next = after.map_or(quote, |after| layout_end(input, after + 1));
            match after.and_then(|after| Some((after, *input.get(after)?))) {
                Some((colon, b':')) => return Ok(Met::Colon(colon)),
                Some((closer, b'}')) => return Ok(Met::Closer(closer)),
                Some((_, b',')) if input.get(next) == Some(&b'"') => quote = next,
                _ => {
                    self.looks = 0;
                    // The scan may stand inside the value it found no end of.
                    self.start_at(quote);
                }
            }
        }
        Err(quote)
    }

    /// Looks at the member whose key stands at `quote`: the colon behind the key if `sought` names it, else
    /// the comma or closer behind the value. `None`: it is not plain.
    #[inline(always)]
    fn look(&mut self, input: &[u8], quote: usize, sought: &Sought, name: &[u8]) -> Option<usize> {
        let named = sought.end(input, quote, name)?;
        let end = match named {
            Some(end) => end,
            None => short_string_close(input, quote + 1)? + 1,
        };
        let colon = layout_end(input, end);
        if input.get(colon) != Some(&b':') {
            return None;
        }
        if named.is_some() {
            return Some(colon);
        }
        let value = layout_end(input, colon + 1);
        if input.get(value) == Some(&b'"') {
            return separator_at(input, short_string_close(input, value + 1)? + 1);
        }
        self.separator(input, value)
    }

    /// The next member, from the one whose key stands at `quote` on, that `step`, `*` or a pattern, names
    /// by the whole of its key: each key is looked at.
    #[inline(always)]
    fn member_by_key(&mut self, input: &[u8], mut quote: usize, step: &Segment<'_>) -> Option<Met> {
        loop {
            let (close, named) = named_end(input, quote, step)?;
            let colon = layout_end(input, close + 1);
            if input.get(colon) != Some(&b':') {
                return None;
            }
            if named {
                return Some(Met::Colon(colon));
            }
            let after = self.separator(input, layout_end(input, colon + 1))?;
            if is_closer(input[after]) {
                return Some(Met::Closer(after));
            }
            quote = layout_end(input, after + 1);
            if input.get(quote) != Some(&b'"') {
                return None;
            }
        }
    }
}

/// [`list_next`].
#[inline(always)]
fn list_blocks(by: impl Blocks, input: &[u8], ahead: &mut Ahead<'_>) {
    let names = ahead.names;
    let mut marks = ahead.marks;
    let base = marks.block;
    let stop = base + ahead.span;
    let mut len = 0;
    while marks.block < input.len() && marks.block < stop {
        let Some(places) = ahead
            .places
            .get_mut(len..)
            .and_then(<[u32]>::first_chunk_mut::<BLOCK>)
        else {
            break;
        };
        block_at!(block = input, marks.block);
        let marked = by.marked(block, &names);
        let inside = marks.strings(by, marked.quote, marked.backslash);
        let from = (marks.block - base) as u32;
        // An escape may spell a letter, and behind the last byte it is in the next block.
        let like = if names.any() || marked.backslash != 0 {
            u64::MAX
        } else {
            marked.firsts >> 1 | 1 << 63
        };
        let mut found = marked.brackets & !inside | marks.openers & like;
        len += found.count_ones() as usize;
        // Four at a time, needed or not: how many a block holds is a guess mostly lost.
        for four in places.as_chunks_mut::<4>().0 {
            for place in four {
                *place = from + found.trailing_zeros();
                found &= found.wrapping_sub(1);
            }
            if found == 0 {
                break;
            }
        }
        marks.block += BLOCK;
        if marks.in_long_string() {
            marks = match marks.past_string(input) {
                Some(behind) => Marks::at(behind),
                None => Marks::at(input.len()),
            };
        }
    }
    (ahead.next, ahead.len, ahead.base) = (0, len, base);
    ahead.marks = marks;
    ahead.span = (2 * ahead.span).min(Ahead::LONGEST);
}

/// [`far_closer`]. Brackets are counted, not visited: most blocks of a long container do not end it.
#[inline(always)]
fn close_far(by: impl Blocks, input: &[u8], mut marks: Marks, mut deep: u32) -> Option<usize> {
    while marks.block < input.len() {
        marks.classify(by, input);
        let (mut opens, mut closes) = (marks.open, marks.close);
        let closed = closes.count_ones();
        if closed < deep {
            deep = deep + opens.count_ones() - closed;
        } else {
            loop {
                // Only a closer can end it, so each brings the openers before it along.
                let close = closes.isolate_lowest_one();
                let before = opens & close.wrapping_sub(1);
                deep += before.count_ones();
                if close == 0 {
                    break;
                }
                deep -= 1;
                if deep == 0 {
                    return Some(marks.block + close.trailing_zeros() as usize);
                }
                opens ^= before;
                closes ^= close;
            }
        }
        marks.block += BLOCK;
        if marks.in_long_string() {
            marks = Marks::at(marks.past_string(input)?);
        }
    }
    None
}

/// [`passed`]. Counts the commas of the array, and the items that start between them.
#[inline(always)]
fn pass_all(by: impl Blocks, input: &[u8], from: usize, items: usize) -> Option<usize> {
    let mut marks = Marks::at(from);
    // How many containers are open inside the array.
    let mut open = 0;
    // Commas still to pass, and items that started.
    let mut left = items;
    let mut started = 0;
    // Whether a scalar goes on into the block.
    let mut goes_on = 0;
    loop {
        let block = marks.block;
        if block >= input.len() {
            return None;
        }
        let inside = marks.classify(by, input);
        marks.block += BLOCK;
        // Its bytes that are not passed.
        let mut ahead = u64::MAX;
        if marks.in_long_string() {
            if open == 0 {
                started += scalars(input, block, inside, ahead, 0, &mut goes_on);
            }
            goes_on = 0;
            marks = Marks::at(marks.past_string(input)?);
            continue;
        }
        let mut unpassed = marks.all;
        let nests = (marks.open | marks.close) & unpassed;
        let closed = (marks.close & unpassed).count_ones() as usize;
        if closed < open {
            // No item ends here.
            open += (marks.open & unpassed).count_ones() as usize;
            open -= closed;
            continue;
        }
        loop {
            if open != 0 {
                // Only a closer can end the item, so each brings the openers before it along.
                let close = marks.close & unpassed;
                let passed = close ^ close.wrapping_sub(1);
                open += (marks.open & unpassed & passed).count_ones() as usize;
                if close == 0 {
                    break;
                }
                open -= 1;
                ahead = !passed;
                unpassed &= ahead;
                continue;
            }
            let nest = unpassed & nests;
            // The commas before the next bracket are the array's own.
            let before = !nest & nest.wrapping_sub(1);
            let mut commas = unpassed & before;
            let own = ahead & before;
            let ended = commas.count_ones() as usize;
            if ended >= left {
                let all = commas;
                for _ in 1..left {
                    commas &= commas - 1;
                }
                let bit = commas.trailing_zeros();
                let own = own & !(u64::MAX << bit);
                started += scalars(input, block, inside, own, all, &mut goes_on);
                return (started == items).then_some(block + bit as usize);
            }
            left -= ended;
            if own != commas {
                started += scalars(input, block, inside, own, commas, &mut goes_on);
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
            unpassed &= ahead;
            if marks.open >> bit & 1 != 0 {
                open += 1;
            } else {
                // The last item has no comma behind it.
                return (started == items - left + 2).then_some(block + bit as usize);
            }
        }
    }
}

/// How many scalars start among the bytes `own` of the block at `at`, none of them in a container, with
/// `commas` between them and `inside` the bytes that stand in strings. `goes_on`: the last byte before the
/// block belongs to one, and then whether the block's last does.
#[inline(always)]
fn scalars(
    input: &[u8],
    at: usize,
    inside: u64,
    own: u64,
    commas: u64,
    goes_on: &mut u64,
) -> usize {
    let text = own & !commas & (inside | !blanks(input, at));
    // A quote that opens a string starts one, whatever stands before it.
    let starts = text & !(text << 1 | *goes_on) | text & inside & !(inside << 1 | *goes_on);
    *goes_on = text >> 63;
    starts.count_ones() as usize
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

    /// Numbers taken from many short arrays at once are those that a step for each meets, whatever else
    /// the items hold and wherever the first longer or damaged one stands. Asked for places, the walk steps.
    #[test]
    fn numbers_taken_at_once_are_those_met_in_steps() {
        let small = [
            "[-65.613616999999977,43.420273000000009]",
            "[1.5,2.25,-3e2,40000000,5.125]",
            "[ 1.5 , 2.5 ]",
            "[\"text\", 7.25, null]",
            "[true,false]",
            "[1,-2.5e3,3]",
            "[7]",
            r#"["a\n\"b",[1,"x\u00e9"],"c"]"#,
            r#"{"k":[1,{"k":"in"}],"m":2,"k":"last"}"#,
            "[ [], {} , null ]",
            "3",
        ];
        let long = format!("[\"{}\",{{\"k\":[true,\"y\"]}}]", "text ".repeat(60));
        let paths = [
            alloc::vec![Segment::Any],
            alloc::vec![Segment::Any, Segment::Index(0)],
            alloc::vec![Segment::Any, Segment::Index(1)],
            alloc::vec![Segment::Any, Segment::Index(4)],
            alloc::vec![Segment::Any, Segment::Key("k".into())],
            alloc::vec![Segment::Any, Segment::Any, Segment::Index(1)],
            alloc::vec![Segment::Any, Segment::Any, Segment::Any, Segment::Index(0)],
        ];
        for turn in 1..6 {
            for odd in [
                &long,
                "[1,2",
                "[1 2]",
                "[1,,2]",
                "[,2]",
                "[1,2 3]",
                "[\"\\q\",1]",
                "",
            ] {
                for at in [0, 3, 9, 25, 59] {
                    let mut items: Vec<&str> =
                        (0..60).map(|nth| small[nth * turn % small.len()]).collect();
                    items[at] = odd;
                    let inner = format!("[{}]", items.join(", "));
                    let nested = format!("[{inner},{inner} ,[],{inner}]");
                    let trailing = format!("[{}, ]", items.join(","));
                    for input in [&inner, &nested, &trailing] {
                        for path in &paths {
                            let read = |placed| {
                                super::values_on_path(input.as_bytes(), true, path, 128, placed)
                            };
                            let texts = |read: super::OnPath| -> Vec<String> {
                                let reads = crate::stored::Reads::default();
                                read.values()
                                    .map(|at| {
                                        let value =
                                            crate::document::view::yy_each(&read.doc, at, reads);
                                        crate::to_string(&value).expect("text")
                                    })
                                    .collect()
                            };
                            let stepped = read(true).map(texts);
                            assert_eq!(read(false).map(texts), stepped, "{path:?} {input}");
                        }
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
