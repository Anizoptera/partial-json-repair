//! One value read on several threads: the text is cut behind a comma every so often, each thread reads
//! the pieces it takes with the clean loop, and their values are laid one behind the other.
//!
//! Fresh memory is what limits this: where a program reads one large text, half of the time and more goes
//! to the pages the system hands out, and more threads do not get them faster. So only the document takes
//! any ([`Laid`]).
//!
//! Which comma to cut at is a guess ([`cuts`]). It counts only if the piece before it ends there: read
//! without damage from its own start up to the comma, in a list or object. The first piece starts where
//! the text does, so by turns every cut is proven, and the document is the one a single reader makes.
//! Where a piece does not get there nothing is told of the text (`None`), and one thread reads it all.
//!
//! A piece starts inside containers other pieces open, and may close them and leave its own open. A
//! closed one holds how many values stand in it, not where they stand, so only those that reach from
//! piece to piece are touched again when the pieces are put together ([`join`]).

use super::{Doc, Kind, NONE, PAD, Reader, Stop, Val, Want, holds_children, kind_of, values_about};
use alloc::vec::Vec;
use core::mem::MaybeUninit;
use core::num::NonZeroUsize;
use core::sync::atomic::{AtomicBool, AtomicUsize, Ordering};
use std::sync::{Mutex, MutexGuard, PoisonError};

/// How long a piece is. Starting a thread takes about as long as reading a tenth of it, and its values
/// fit in the cache of a core.
const PIECE: usize = 256 << 10;

/// How many containers may stand around the start of a piece where the caller allows `max_depth`. A piece
/// does not know how deep it starts, so it opens no more than the others.
const fn around_at_most(max_depth: usize) -> usize {
    max_depth / 2
}

/// How far a cut is looked for. Texts beyond it are so long that few of them make up the input.
const LONGEST_LOOK: usize = PIECE;

/// What a piece adds to a container that was open where it starts.
struct Around {
    /// `None`: nothing but its comma was met.
    kind: Option<Kind>,
    /// How many members or items.
    adds: u64,
    /// Behind which of the values of the piece it closes. `None`: it is open at the end of the piece.
    closes: Option<usize>,
}

/// What one thread read of a piece.
struct Piece {
    /// The first stands for the container around, and is no value. None are left once they are laid.
    vals: Vec<Val>,
    /// How many values it has.
    count: usize,
    /// The containers around its start that it met, the innermost first.
    around: Vec<Around>,
    /// Those it opened and left open, the outermost first: which value, its kind, and how many
    /// it holds so far.
    open: Vec<(usize, Kind, u64)>,
}

/// Where the pieces of `text` start: at 0, and behind a comma that seems to part two values about every
/// `size` bytes.
fn cuts(text: &[u8], size: usize) -> Vec<usize> {
    let mut cuts = alloc::vec![0];
    let mut from = size;
    while from < text.len() {
        let Some(cut) = behind_a_comma(text, from) else {
            from += size;
            continue;
        };
        cuts.push(cut);
        from = cut + size;
    }
    cuts
}

/// Behind the first comma from `from` on that seems to stand outside strings.
fn behind_a_comma(text: &[u8], from: usize) -> Option<usize> {
    let look = &text[..text.len().min(from + LONGEST_LOOK)];
    let mut at = from;
    // The first quote no backslash stands before starts a string or ends one: what stands beside it tells.
    loop {
        let quote = at + partial_json_repair_kernels::find(&look[at..], b"\"");
        if quote >= look.len() {
            // Numbers alone, or the middle of a long text.
            let numbers = |byte: &u8| {
                matches!(
                    byte,
                    b'0'..=b'9'
                        | b'+'
                        | b'-'
                        | b'.'
                        | b'e'
                        | b'E'
                        | b'['
                        | b']'
                        | b','
                        | b' '
                        | b'\n'
                        | b'\r'
                        | b'\t'
                )
            };
            let near = &look[from..look.len().min(from + 64)];
            let comma = near.iter().position(|&byte| byte == b',')?;
            return near.iter().all(numbers).then_some(from + comma + 1);
        }
        at = quote + 1;
        if !lone_quote(look, quote) {
            continue;
        }
        let before = look[..quote].trim_ascii_end().last();
        let behind = look[at..].trim_ascii_start().first();
        let starts = matches!(before, Some(b',' | b':' | b'[' | b'{'));
        let ends = matches!(behind, None | Some(b',' | b':' | b']' | b'}'));
        match (starts, ends) {
            (true, false) => {
                at = end_of_string(look, at)?;
                break;
            }
            (false, true) => break,
            _ => {}
        }
    }
    // Outside strings from here on.
    loop {
        match look.get(at)? {
            b',' => return Some(at + 1),
            b'"' => at = end_of_string(look, at + 1)?,
            _ => at += 1,
        }
    }
}

/// Whether no backslash takes the quote at `at` for text.
fn lone_quote(text: &[u8], at: usize) -> bool {
    let slashes = text[..at].iter().rev().take_while(|&&byte| byte == b'\\');
    slashes.count() % 2 == 0
}

/// Behind the quote that ends the string whose text starts at `at`.
fn end_of_string(text: &[u8], mut at: usize) -> Option<usize> {
    loop {
        at += partial_json_repair_kernels::find(text.get(at..)?, b"\"");
        if at >= text.len() {
            return None;
        }
        if lone_quote(text, at) {
            return Some(at + 1);
        }
        at += 1;
    }
}

/// Which kind of container the comma before `text` parts the values of: a string with a colon behind it
/// is a key.
fn kind_around(text: &[u8]) -> Option<Kind> {
    let text = text.trim_ascii_start();
    let member = match text.first()? {
        b'"' => {
            let end = end_of_string(text, 1)?;
            text[end..].trim_ascii_start().first() == Some(&b':')
        }
        _ => false,
    };
    Some(if member { Kind::Object } else { Kind::Array })
}

impl Piece {
    /// Reads `source`, copied into `room`, which has `PAD` more bytes. `first`: the text starts with it.
    /// `utf8`: it is known to be text. `vals` is a buffer for its values. `None`: it is damaged, or a cut
    /// was wrong.
    fn read(
        source: &[u8],
        room: &mut [MaybeUninit<u8>],
        first: bool,
        mut vals: Vec<Val>,
        max_depth: usize,
        utf8: bool,
    ) -> Option<Self> {
        let (text, pad) = room.split_at_mut_checked(source.len())?;
        text.write_copy_of_slice(source);
        pad.fill(MaybeUninit::new(0));
        if pad.len() < PAD {
            return None;
        }
        let base = room.as_mut_ptr().cast::<u8>();
        let end = base.wrapping_add(source.len());
        let mut around = Vec::new();
        let depth = if first {
            max_depth
        } else {
            max_depth - around_at_most(max_depth)
        };
        let mut kind = None;
        let mut want = Want::Value;
        if !first {
            kind = Some(kind_around(source)?);
            if kind == Some(Kind::Object) {
                want = Want::Key;
            }
        }
        vals.clear();
        // Most values take more.
        vals.reserve(source.len() / 4 + 4);
        vals.push(Val { tag: 0, payload: 0 });
        let mut reader = Reader::<false, false>::whole(base, end, &mut vals, depth, false);
        let mut cur = reader.ws(base);
        let stop = loop {
            let read = match kind {
                None => {
                    // SAFETY: `room` holds the text and `PAD` zeros, all just written, and nobody else has
                    // it. The reader stays in the text and the padding (`read`).
                    if !matches!(unsafe { *cur }, b'{' | b'[') {
                        return None;
                    }
                    reader.containers::<false>(cur, &Stop::NEVER)
                }
                Some(kind) => {
                    // One member already, or a closer right behind the comma would seem in its place.
                    reader.vals[0] = Val {
                        tag: kind as u64,
                        payload: NONE as u64,
                    };
                    let from = Stop {
                        open: 0,
                        len: 1,
                        want,
                        ..Stop::NEVER
                    };
                    reader.containers::<true>(cur, &from)
                }
            };
            let Some(next) = read else {
                break Some(reader.stop);
            };
            cur = reader.ws(next);
            if let Some(kind) = kind {
                let closed = reader.vals[0];
                around.push(Around {
                    kind: Some(kind),
                    adds: (closed.tag >> 8) - 1,
                    closes: Some(closed.payload as usize - 1),
                });
            }
            if cur == end {
                break None;
            }
            // `None`: the root is over and the text is not.
            kind?;
            // SAFETY: as above; `cur` is before `end`.
            kind = match unsafe { *cur } {
                b'}' => Some(Kind::Object),
                b']' => Some(Kind::Array),
                b',' => {
                    let rest = &source[reader.offset(cur) as usize + 1..];
                    if rest.trim_ascii_start().is_empty() {
                        around.push(Around {
                            kind: None,
                            adds: 0,
                            closes: None,
                        });
                        break None;
                    }
                    Some(kind_around(rest)?)
                }
                _ => return None,
            };
            want = Want::Comma;
        };
        let high = reader.high;
        let mut open = Vec::new();
        if let Some(stop) = stop {
            // A piece ends behind a comma, and there the loop has to have stopped.
            if stop.at != source.len() {
                return None;
            }
            let (mut at, mut len) = (stop.open, stop.len);
            while at != NONE {
                if at == 0 {
                    around.push(Around {
                        kind,
                        adds: len - 1,
                        closes: None,
                    });
                    break;
                }
                open.push((at - 1, kind_of(vals[at].tag), len));
                let parent = vals[at].payload as usize;
                if let Some(parent) = vals.get(parent) {
                    len = parent.tag >> 8;
                }
                at = parent;
            }
            open.reverse();
        }
        if high && !utf8 && partial_json_repair_kernels::utf8_text(source).is_none() {
            return None;
        }
        Some(Self {
            count: vals.len() - 1,
            vals,
            around,
            open,
        })
    }
}

/// How `pieces` hang together: which of all values are containers that reach over a cut, and what each of
/// those is once it is closed. `None`: they do not make one value.
fn join(pieces: &[Piece], max_depth: usize) -> Option<Vec<(usize, Val)>> {
    let mut open: Vec<(usize, Kind, u64)> = Vec::new();
    let mut closed = Vec::new();
    let mut before = 0;
    for (nth, piece) in pieces.iter().enumerate() {
        if nth > 0 && (open.is_empty() || open.len() > around_at_most(max_depth)) {
            return None;
        }
        for around in &piece.around {
            let (at, kind, len) = open.last_mut()?;
            if around.kind.is_some_and(|met| met != *kind) {
                return None;
            }
            *len += around.adds;
            if let Some(closes) = around.closes {
                let val = Val {
                    tag: *len << 8 | *kind as u64,
                    payload: (before + closes - *at) as u64,
                };
                closed.push((*at, val));
                open.pop();
            }
        }
        for &(at, kind, len) in &piece.open {
            open.push((before + at, kind, len));
        }
        before += piece.count;
    }
    open.is_empty().then_some(closed)
}

/// Hands each of `0..count` to one of up to `threads` threads, the calling one among them, until all are
/// done or `work` tells that no more is wanted.
fn share(threads: NonZeroUsize, count: usize, work: impl Fn(usize) -> bool + Sync) {
    let (taken, wanted) = (AtomicUsize::new(0), AtomicBool::new(true));
    let turns = || {
        while wanted.load(Ordering::Relaxed) {
            let nth = taken.fetch_add(1, Ordering::Relaxed);
            if nth >= count {
                return;
            }
            if !work(nth) {
                wanted.store(false, Ordering::Relaxed);
            }
        }
    };
    std::thread::scope(|scope| {
        for _ in 1..threads.get().min(count) {
            scope.spawn(turns);
        }
        turns();
    });
}

/// The parts of `room` that each hold as many as `lens` says, for whichever thread takes them.
fn parts<T>(
    mut room: &mut [MaybeUninit<T>],
    lens: impl Iterator<Item = usize>,
) -> Vec<Mutex<&mut [MaybeUninit<T>]>> {
    let part = |len| Mutex::new(room.split_off_mut(..len).unwrap_or_default());
    lens.map(part).collect()
}

/// The values of the pieces, laid one behind the other, each as soon as all before it are read. So the
/// threads read piece after piece into the same few buffers, which stay in their caches.
struct Laid<'v> {
    /// What is left of the room for all values.
    room: &'v mut [MaybeUninit<Val>],
    /// The first piece not laid yet, all before it are.
    next: usize,
    read: Vec<Option<Piece>>,
}

/// A piece whose turn has come.
struct Turn<'v> {
    nth: usize,
    vals: Vec<Val>,
    /// The place of its values.
    room: &'v mut [MaybeUninit<Val>],
}

impl<'v> Laid<'v> {
    /// The next piece in turn, if it is read and there is room.
    fn turn(&mut self) -> Option<Turn<'v>> {
        let nth = self.next;
        let piece = self.read.get_mut(nth)?.as_mut()?;
        let room = self.room.split_off_mut(..piece.count)?;
        self.next += 1;
        Some(Turn {
            nth,
            vals: core::mem::take(&mut piece.vals),
            room,
        })
    }
}

/// The values of a piece whose text starts at `behind`, without the one that stands for the container
/// around.
fn moved(vals: &[Val], behind: usize) -> impl Iterator<Item = Val> {
    vals[1..].iter().map(move |val| {
        let in_text = matches!(kind_of(val.tag), Kind::Str | Kind::Number);
        Val {
            tag: val.tag,
            payload: val.payload + if in_text { behind as u64 } else { 0 },
        }
    })
}

fn lock<T>(shared: &Mutex<T>) -> MutexGuard<'_, T> {
    shared.lock().unwrap_or_else(PoisonError::into_inner)
}

/// [`parse_known`](super::parse_known) on up to `threads` threads, for text worth it. `None` tells nothing
/// of the text.
pub(crate) fn parse_on_threads(
    input: &[u8],
    max_depth: usize,
    utf8: bool,
    threads: NonZeroUsize,
) -> Option<Doc> {
    if threads.get() == 1 {
        return None;
    }
    read_cut(input, &cuts(input, PIECE), max_depth, utf8, threads)
}

fn read_cut(
    input: &[u8],
    cuts: &[usize],
    max_depth: usize,
    utf8: bool,
    threads: NonZeroUsize,
) -> Option<Doc> {
    let count = cuts.len();
    if count < 2 {
        return None;
    }
    let source = |nth: usize| &input[cuts[nth]..cuts.get(nth + 1).copied().unwrap_or(input.len())];
    // Each piece has its own padding, which the reader of it ends at.
    let held = input.len() + count * PAD;
    let behind = |nth: usize| cuts[nth] + nth * PAD;
    let mut text = Vec::with_capacity(held);
    let rooms = parts(
        text.spare_capacity_mut(),
        (0..count).map(|nth| source(nth).len() + PAD),
    );
    let mut vals = Vec::with_capacity(values_about(input));
    let laid = Mutex::new(Laid {
        room: vals.spare_capacity_mut(),
        next: 0,
        read: cuts.iter().map(|_| None).collect(),
    });
    let spare = Mutex::new(Vec::new());
    share(threads, count, |nth| {
        let vals = lock(&spare).pop().unwrap_or_default();
        let mut room = lock(&rooms[nth]);
        let piece = Piece::read(source(nth), &mut room, nth == 0, vals, max_depth, utf8);
        let Some(piece) = piece else {
            return false;
        };
        lock(&laid).read[nth] = Some(piece);
        // Whoever finds the next in turn lays it, its own or that of a thread that was ahead.
        loop {
            let Some(Turn { nth, vals, room }) = lock(&laid).turn() else {
                return true;
            };
            for (place, val) in room.iter_mut().zip(moved(&vals, behind(nth))) {
                place.write(val);
            }
            lock(&spare).push(vals);
        }
    });
    drop(rooms);
    let Laid { next, read, .. } = laid.into_inner().unwrap_or_else(PoisonError::into_inner);
    let read = read.into_iter().collect::<Option<Vec<_>>>()?;
    // SAFETY: the rooms are the first `held` bytes one behind the other, and each piece that was read
    // filled its own.
    unsafe { text.set_len(held) };
    // SAFETY: the pieces before `next` were handed the first places one behind the other, and each was
    // filled from as many values.
    unsafe { vals.set_len(read[..next].iter().map(|piece| piece.count).sum()) };
    // There were more values than expected.
    vals.reserve_exact(read[next..].iter().map(|piece| piece.count).sum());
    for (nth, piece) in read.iter().enumerate().skip(next) {
        vals.extend(moved(&piece.vals, behind(nth)));
    }
    let closed = join(&read, max_depth)?;
    for (at, val) in closed {
        debug_assert!(holds_children(vals[at].tag));
        vals[at] = val;
    }
    Some(Doc::of(text, vals))
}

#[cfg(test)]
#[path = "on_threads/tests.rs"]
mod tests;
