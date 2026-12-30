//! The kernels, written once over [`Vector`]. Every backend instantiates these same bodies, so a
//! test of one backend against SWAR checks only that backend's primitives, never a second copy of
//! the logic.
//!
use crate::{Masks, Nesting, Vector};

/// Mask with the low `n` bits set, for `n < 64`. Used to drop the lanes that a short slice left empty.
#[inline(always)]
const fn low_bits(n: usize) -> u64 {
    (1u64 << n).wrapping_sub(1)
}

/// Mask with the low `N` bits set: the lanes a backend actually has.
#[inline(always)]
const fn lane_bits<const N: usize>() -> u64 {
    if N >= 64 { u64::MAX } else { low_bits(N) }
}

#[derive(Clone, Copy)]
enum Run {
    String,
    AsciiString,
    Whitespace,
    Digits,
}

impl Run {
    #[inline(always)]
    fn stops<V: Vector<N>, const N: usize>(self, v: V) -> u64 {
        match self {
            Self::String => quote_escape_control(v).movemask(),
            Self::AsciiString => quote_escape_control(v).or(v.beyond_ascii()).movemask(),
            Self::Whitespace => non_space(v),
            Self::Digits => non_digit(v),
        }
    }

    #[inline(always)]
    const fn stops_at(self, byte: u8) -> bool {
        match self {
            Self::String => matches!(byte, b'"' | b'\'' | b'\\' | ..0x20),
            Self::AsciiString => Self::String.stops_at(byte) || !byte.is_ascii(),
            Self::Whitespace => !matches!(byte, b' ' | b'\t' | b'\n' | b'\r'),
            Self::Digits => !byte.is_ascii_digit(),
        }
    }
}

/// Index of the first lane outside the run, else `bytes.len()`.
///
/// Full `N`-byte chunks are loaded straight from the slice, and what is left behind them as the last
/// `N` bytes: those it shares with the chunk before stop nothing. So no backend ever reads past the end
/// of `bytes`. Callers cannot be asked for padding: `&str` input owns no slack after its end.
#[inline(always)]
fn first_hit<V: Vector<N>, const N: usize>(bytes: &[u8], run: Run) -> usize {
    let (chunks, tail) = bytes.as_chunks::<N>();
    let mut base = 0usize;
    for chunk in chunks {
        let found = run.stops(V::load(chunk));
        if found != 0 {
            return base + found.trailing_zeros() as usize;
        }
        base += N;
    }
    if tail.is_empty() {
        return base;
    }
    if let Some(last) = bytes.last_chunk::<N>() {
        let found = run.stops(V::load(last));
        return match found {
            0 => bytes.len(),
            _ => bytes.len() - N + found.trailing_zeros() as usize,
        };
    }
    let Some((block, half)) = both_ends::<N>(bytes) else {
        let stop = |&byte: &u8| run.stops_at(byte);
        return bytes.iter().position(stop).unwrap_or(bytes.len());
    };
    let found = run.stops(V::load(&block)) & low_bits(2 * half);
    match found.trailing_zeros() as usize {
        _ if found == 0 => bytes.len(),
        lane if lane < half => lane,
        lane => bytes.len() + lane - 2 * half,
    }
}

/// The first and the last bytes of a slice shorter than `N`, as many of each, side by side: together
/// they are all of it, as the two meet or overlap. Copying the slice into a cleared block instead calls
/// `memcpy` for a length known only then, a dozen times the scan. `None`: fewer than four bytes.
#[inline(always)]
fn both_ends<const N: usize>(bytes: &[u8]) -> Option<([u8; N], usize)> {
    #[inline(always)]
    fn put<const N: usize, const HALF: usize>(bytes: &[u8]) -> Option<([u8; N], usize)> {
        let (first, last) = (bytes.first_chunk::<HALF>()?, bytes.last_chunk::<HALF>()?);
        let mut block = [0; N];
        let (low, rest) = block.split_first_chunk_mut::<HALF>()?;
        *low = *first;
        *rest.first_chunk_mut()? = *last;
        Some((block, HALF))
    }
    put::<N, 16>(bytes)
        .or_else(|| put::<N, 8>(bytes))
        .or_else(|| put::<N, 4>(bytes))
}

#[inline(always)]
pub(crate) fn string_stop<V: Vector<N>, const N: usize>(bytes: &[u8]) -> usize {
    first_hit::<V, N>(bytes, Run::String)
}

#[inline(always)]
pub(crate) fn ascii_stop<V: Vector<N>, const N: usize>(bytes: &[u8]) -> usize {
    first_hit::<V, N>(bytes, Run::AsciiString)
}

/// Index of the first backslash or the first start of `label` in `bytes`, whichever comes first,
/// else `bytes.len()`. `label` is not empty.
///
/// One pass at about two compares per lane: the label's first byte at `i` AND its last byte at
/// `i + len - 1` (memchr's packed pair, which leaves far fewer false starts on text than one byte),
/// OR a backslash at `i`; each surviving lane is then confirmed exactly, so a false start costs one
/// slice comparison and the scan goes on. The positions whose second load would pass the end are
/// read by the scalar tail, so no load ever leaves `bytes`.
#[inline(always)]
pub(crate) fn label_or_backslash<V: Vector<N>, const N: usize>(
    bytes: &[u8],
    label: &[u8],
) -> usize {
    let (Some(&first), Some(&last)) = (label.first(), label.last()) else {
        return 0;
    };
    let gap = label.len() - 1;
    let confirm = |at: usize| {
        bytes.get(at) == Some(&b'\\') || bytes.get(at..).is_some_and(|rest| rest.starts_with(label))
    };
    let mut at = 0usize;
    while let (Some(head), Some(tail)) = (
        bytes
            .get(at..at + N)
            .and_then(|s| <&[u8; N]>::try_from(s).ok()),
        bytes
            .get(at + gap..at + gap + N)
            .and_then(|s| <&[u8; N]>::try_from(s).ok()),
    ) {
        let (head, tail) = (V::load(head), V::load(tail));
        let mut hits = head
            .eq(first)
            .and(tail.eq(last))
            .or(head.eq(b'\\'))
            .movemask();
        while hits != 0 {
            let lane = at + hits.trailing_zeros() as usize;
            if confirm(lane) {
                return lane;
            }
            hits &= hits - 1;
        }
        at += N;
    }
    (at..bytes.len())
        .find(|&lane| confirm(lane))
        .unwrap_or(bytes.len())
}

/// Index of the first occurrence of `needle` in `bytes`, else `bytes.len()`: lanes where the
/// needle's first and last bytes both match, each then confirmed exactly (the
/// [`label_or_backslash`] scheme without its backslash stop).
#[inline(always)]
pub(crate) fn find<V: Vector<N>, const N: usize>(bytes: &[u8], needle: &[u8]) -> usize {
    let (Some(&first), Some(&last)) = (needle.first(), needle.last()) else {
        return 0;
    };
    let gap = needle.len() - 1;
    let confirm = |at: usize| bytes.get(at..).is_some_and(|rest| rest.starts_with(needle));
    let mut at = 0usize;
    while let (Some(head), Some(tail)) = (
        bytes
            .get(at..at + N)
            .and_then(|s| <&[u8; N]>::try_from(s).ok()),
        bytes
            .get(at + gap..at + gap + N)
            .and_then(|s| <&[u8; N]>::try_from(s).ok()),
    ) {
        let (head, tail) = (V::load(head), V::load(tail));
        let mut hits = head.eq(first).and(tail.eq(last)).movemask();
        while hits != 0 {
            let lane = at + hits.trailing_zeros() as usize;
            if confirm(lane) {
                return lane;
            }
            hits &= hits - 1;
        }
        at += N;
    }
    (at..bytes.len())
        .find(|&lane| confirm(lane))
        .unwrap_or(bytes.len())
}

/// Whether none of `needles` stands in `bytes`: one pass for all of them, which looks for their first and
/// last bytes, and [`find`] where a block of 64 holds such a pair. An empty needle stands anywhere.
///
/// The pairs are summed in bytes, which the compiler keeps in whole registers on every target: asking a
/// vector for its lanes costs several times that in the portable tier.
#[inline(always)]
pub(crate) fn lacks_all<V: Vector<N>, const N: usize, const K: usize>(
    bytes: &[u8],
    needles: [&[u8]; K],
) -> bool {
    let stands =
        |needle: &[u8], text: &[u8]| needle.is_empty() || find::<V, N>(text, needle) < text.len();
    let longest = needles.iter().map(|needle| needle.len()).max().unwrap_or(0);
    let Some(span) = (bytes.len() + 1).checked_sub(longest.max(1)) else {
        return !needles.iter().any(|needle| stands(needle, bytes));
    };
    let (blocks, _) = bytes[..span].as_chunks::<64>();
    let ends = needles.map(|needle| {
        let gap = needle.len().saturating_sub(1);
        let first = needle.first().copied().unwrap_or_default();
        let last = needle.last().copied().unwrap_or_default();
        (first, last, bytes[gap..][..span].as_chunks::<64>().0)
    });
    for (at, block) in blocks.iter().enumerate() {
        let mut any = 0;
        for (first, last, tails) in ends {
            any |= block.iter().zip(&tails[at]).fold(0, |any, (&head, &tail)| {
                any | u8::from(head == first) & u8::from(tail == last)
            });
        }
        if any != 0 {
            let to = (at * 64 + 64 + longest).min(bytes.len());
            if needles
                .iter()
                .any(|needle| stands(needle, &bytes[at * 64..to]))
            {
                return false;
            }
        }
    }
    !needles
        .iter()
        .any(|needle| stands(needle, &bytes[blocks.len() * 64..]))
}

/// Either quote, a backslash, or a control byte: the bytes every string body stops on.
#[inline(always)]
fn quote_escape_control<V: Vector<N>, const N: usize>(v: V) -> V {
    v.eq(b'"').or(v.eq(b'\'')).or(v.eq(b'\\')).or(v.lt(0x20))
}

#[inline(always)]
pub(crate) fn skip_ws<V: Vector<N>, const N: usize>(bytes: &[u8]) -> usize {
    first_hit::<V, N>(bytes, Run::Whitespace)
}

#[inline(always)]
fn non_space<V: Vector<N>, const N: usize>(v: V) -> u64 {
    let ws = v
        .eq(b' ')
        .or(v.eq(b'\t'))
        .or(v.eq(b'\n'))
        .or(v.eq(b'\r'))
        .movemask();
    // Invert inside the lane range only; bits above `N` must stay clear or a full chunk of
    // whitespace would report a hit at lane `N`.
    !ws & lane_bits::<N>()
}

#[inline(always)]
pub(crate) fn digit_run<V: Vector<N>, const N: usize>(bytes: &[u8]) -> usize {
    first_hit::<V, N>(bytes, Run::Digits)
}

#[inline(always)]
fn non_digit<V: Vector<N>, const N: usize>(v: V) -> u64 {
    // A digit is below b'9' + 1 and not below b'0'. The trait has no and-not, so the range is
    // combined on the bitmaps: two movemasks are cheaper than widening every backend.
    let digit = v.lt(b'9' + 1).movemask() & !v.lt(b'0').movemask();
    !digit & lane_bits::<N>()
}

#[inline(always)]
pub(crate) fn classify64<V: Vector<N>, const N: usize>(block: &[u8; 64]) -> Masks {
    const {
        assert!(
            N <= 64 && 64 % N == 0,
            "a backend width must divide the 64-byte block"
        )
    };
    let mut masks = Masks::default();
    let (chunks, _) = block.as_chunks::<N>();
    let mut shift = 0u32;
    for chunk in chunks {
        let v = V::load(chunk);
        masks.quote |= v.eq(b'"').movemask() << shift;
        masks.backslash |= v.eq(b'\\').movemask() << shift;
        let structural = v.eq(b'{').or(v.eq(b'}')).or(v.eq(b'[')).or(v.eq(b']'));
        masks.structural |= structural.or(v.eq(b':')).or(v.eq(b',')).movemask() << shift;
        masks.control |= v.lt(0x20).movemask() << shift;
        masks.newline |= v.eq(b'\n').movemask() << shift;
        let space = v.eq(b' ').or(v.eq(b'\t')).or(v.eq(b'\n')).or(v.eq(b'\r'));
        masks.space |= space.movemask() << shift;
        // `N` divides 64, so the last shift is `64 - N` and never reaches 64.
        shift += N as u32;
    }
    masks
}

/// Bit `i` set where `of` holds for byte `i` of `block`.
#[inline(always)]
fn mask64<V: Vector<N>, const N: usize>(block: &[u8; 64], of: impl Fn(V) -> V) -> u64 {
    let (chunks, _) = block.as_chunks::<N>();
    chunks
        .iter()
        .rev()
        .fold(0, |bits, chunk| bits << N | of(V::load(chunk)).movemask())
}

#[inline(always)]
pub(crate) fn equal_to<V: Vector<N>, const N: usize>(block: &[u8; 64], byte: u8) -> u64 {
    mask64::<V, N>(block, |v| v.eq(byte))
}

#[inline(always)]
pub(crate) fn nesting<V: Vector<N>, const N: usize>(block: &[u8; 64]) -> Nesting {
    Nesting {
        quote: equal_to::<V, N>(block, b'"'),
        opens: mask64::<V, N>(block, |v| v.eq(b'{').or(v.eq(b'['))),
        closes: mask64::<V, N>(block, |v| v.eq(b'}').or(v.eq(b']'))),
        commas: equal_to::<V, N>(block, b','),
        backslash: equal_to::<V, N>(block, b'\\'),
        breaks: equal_to::<V, N>(block, b'\n'),
        text: !mask64::<V, N>(block, |v| v.lt(b'!')),
    }
}

/// Defines a backend's four public entry points by instantiating the kernels. They are public so
/// fuzz targets and benchmarks outside this crate can compare one tier against another.
macro_rules! entry_points {
    ($vector:ty, $n:literal) => {
        /// See [`crate::string_stop`].
        #[must_use]
        #[inline]
        pub fn string_stop(bytes: &[u8]) -> usize {
            $crate::kernels::string_stop::<$vector, $n>(bytes)
        }
        /// Where [`crate::ascii_run`] ends.
        #[must_use]
        #[inline]
        pub fn ascii_stop(bytes: &[u8]) -> usize {
            $crate::kernels::ascii_stop::<$vector, $n>(bytes)
        }
        /// See [`crate::skip_ws`].
        #[must_use]
        #[inline]
        pub fn skip_ws(bytes: &[u8]) -> usize {
            $crate::kernels::skip_ws::<$vector, $n>(bytes)
        }
        /// See [`crate::digit_run`].
        #[must_use]
        #[inline]
        pub fn digit_run(bytes: &[u8]) -> usize {
            $crate::kernels::digit_run::<$vector, $n>(bytes)
        }
        /// See [`crate::classify64`].
        #[must_use]
        #[inline]
        pub fn classify64(block: &[u8; 64]) -> $crate::Masks {
            $crate::kernels::classify64::<$vector, $n>(block)
        }
        /// See [`crate::label_or_backslash`].
        #[must_use]
        #[inline]
        pub fn label_or_backslash(bytes: &[u8], label: &[u8]) -> usize {
            $crate::kernels::label_or_backslash::<$vector, $n>(bytes, label)
        }
        /// See [`crate::find`].
        #[must_use]
        #[inline]
        pub fn find(bytes: &[u8], needle: &[u8]) -> usize {
            $crate::kernels::find::<$vector, $n>(bytes, needle)
        }
        /// See [`crate::lacks_all`].
        #[must_use]
        #[inline]
        pub fn lacks_all<const K: usize>(bytes: &[u8], needles: [&[u8]; K]) -> bool {
            $crate::kernels::lacks_all::<$vector, $n, K>(bytes, needles)
        }
    };
}
pub(crate) use entry_points;

/// The kernels of a whole block, and of what a feed holds, for the vectors of a target without kernels
/// of its own.
macro_rules! block_entry_points {
    ($vector:ty, $n:literal) => {
        /// Bit `i` set where byte `i` is `byte`.
        #[must_use]
        #[inline]
        pub fn equal_to(block: &[u8; 64], byte: u8) -> u64 {
            $crate::kernels::equal_to::<$vector, $n>(block, byte)
        }
        /// See [`crate::nesting`].
        #[must_use]
        #[inline]
        pub fn nesting(block: &[u8; 64]) -> $crate::Nesting {
            $crate::kernels::nesting::<$vector, $n>(block)
        }
        /// What stands in `bytes`, which are sixteen or more.
        #[must_use]
        #[inline]
        pub fn seen(bytes: &[u8]) -> $crate::Seen {
            $crate::push_seen::seen::<$vector, $n>(bytes)
        }
    };
}
pub(crate) use block_entry_points;
