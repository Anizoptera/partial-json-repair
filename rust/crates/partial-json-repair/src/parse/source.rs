//! Keep input encoding and source-position conversion together.

use crate::outcome::AzaJsonEncoding;
use crate::report::{AzaJsonPosition, AzaJsonSpan, AzaJsonUnit, CONTEXT_RADIUS};
use crate::units::{Transcoder, Units, Wide};
use crate::value::AzaJsonString;
use alloc::borrow::Cow;
use alloc::string::String;
use alloc::vec::Vec;

/// Borrow whole input: Rust text and UTF-8 use byte offsets; UTF-16 uses code-unit offsets.
///
/// UTF-16 arrives converted ([`AzaJsonUtf16`]) because recovery reads one alphabet, WTF-8:
/// the caller owns the converted buffer, so lazy verbs (`parse_many`, stepped operations) borrow
/// it like any other input instead of owning a copy they would have to rebind on every pull.
#[derive(Clone, Copy, Debug)]
pub enum AzaJsonInput<'a> {
    /// Rust text. Positions come back in bytes.
    Text(&'a str),
    /// UTF-8 bytes. Positions come back in bytes.
    Bytes(&'a [u8]),
    /// Converted UTF-16. Positions index the original code units, including lone surrogates.
    Utf16(&'a AzaJsonUtf16),
}

/// One stream chunk in its received representation; streams copy each chunk into their own
/// buffer, so a chunk can lend raw UTF-16 that whole input must convert first.
#[derive(Clone, Copy, Debug)]
pub enum AzaJsonChunk<'a> {
    /// Rust text. Positions come back in bytes.
    Text(&'a str),
    /// UTF-8 bytes, or bytes a leading byte-order mark declares as UTF-16 or UTF-32.
    Bytes(&'a [u8]),
    /// Native UTF-16. Positions index the original code units, including lone surrogates; a
    /// surrogate pair split across chunks still reads as one character.
    Utf16(&'a [u16]),
}

impl AzaJsonChunk<'_> {
    pub(crate) fn len(self) -> usize {
        match self {
            Self::Text(text) => text.len(),
            Self::Bytes(bytes) => bytes.len(),
            Self::Utf16(units) => units.len(),
        }
    }

    pub(crate) fn is_empty(self) -> bool {
        self.len() == 0
    }

    pub(crate) fn unit(self) -> AzaJsonUnit {
        match self {
            Self::Text(_) | Self::Bytes(_) => AzaJsonUnit::Byte,
            Self::Utf16(_) => AzaJsonUnit::Utf16,
        }
    }
}

/// UTF-16 input converted once to WTF-8 (UTF-8 that also spells lone surrogates), with the map
/// that reports positions in the original code units.
///
/// Build it once per input and pass `&AzaJsonUtf16` to any whole-input verb. Conversion keeps
/// every lone surrogate, so no input is lost; it costs one pass over the units, which the scan
/// would pay anyway because stored strings are WTF-8.
#[derive(Clone, Debug)]
pub struct AzaJsonUtf16 {
    bytes: Converted,
    transcoder: Transcoder,
    /// What positions count: the code units, or the bytes that spelled them.
    unit: AzaJsonUnit,
}

/// The converted bytes, kept as a `String` when they hold no lone surrogate: checked once per
/// input here, so every call can scan them as text (the strict reader and every text fast path)
/// with no per-call validation. As WTF-8 they reach only recovery, several times the
/// cost per byte on token-dense input.
#[derive(Clone, Debug)]
enum Converted {
    Text(String),
    Wtf8(Vec<u8>),
}

impl Converted {
    fn new(bytes: Vec<u8>) -> Self {
        match partial_json_repair_kernels::utf8_string(bytes) {
            Ok(text) => Self::Text(text),
            Err(bytes) => Self::Wtf8(bytes),
        }
    }
}

impl AzaJsonUtf16 {
    /// Converts `units`; a lone surrogate, including one cut at the end, survives as data.
    #[must_use]
    pub fn new(units: &[u16]) -> Self {
        let mut transcoder = Transcoder::mixed(0, false);
        // Room for ASCII, and for what the last piece asks for in case it is not.
        let mut text = String::with_capacity(units.len() + 2 * units.len().min(1024) + 16);
        let taken = transcoder.text(&mut text, units);
        let bytes = if taken == units.len() {
            Converted::Text(text)
        } else {
            let mut bytes = text.into_bytes();
            transcoder.push(&mut bytes, AzaJsonChunk::Utf16(&units[taken..]));
            transcoder.finish(&mut bytes);
            Converted::Wtf8(bytes)
        };
        Self {
            bytes,
            transcoder,
            unit: AzaJsonUnit::Utf16,
        }
    }

    /// Converts bytes a mark declares to be in `encoding`, and says where units stand that are no
    /// character or that the end cut: one malformed byte takes the place of each. Positions count
    /// the caller's bytes.
    pub(super) fn declared(
        bytes: &[u8],
        encoding: AzaJsonEncoding,
    ) -> (Self, Vec<core::ops::Range<usize>>) {
        let (mut transcoder, input) = (Transcoder::new(encoding), AzaJsonChunk::Bytes(bytes));
        let mut text = Vec::with_capacity(bytes.len() / 2);
        transcoder.push(&mut text, input);
        transcoder.finish(&mut text);
        let mut read = Self {
            bytes: Converted::new(text),
            transcoder,
            unit: input.unit(),
        };
        let mut malformed = Vec::new();
        if let Converted::Wtf8(text) = &mut read.bytes {
            for (at, byte) in text.iter_mut().enumerate() {
                if *byte == Transcoder::INVALID {
                    *byte = partial_json_repair_kernels::MALFORMED_BYTE;
                    malformed.push(at..at + 1);
                }
            }
            read.bytes = Converted::new(core::mem::take(text));
        }
        (read, malformed)
    }

    pub(crate) fn bytes(&self) -> &[u8] {
        match &self.bytes {
            Converted::Text(text) => text.as_bytes(),
            Converted::Wtf8(bytes) => bytes,
        }
    }

    /// The code units it was made of, for a stream that takes them as they come.
    #[cfg(feature = "select")]
    #[expect(clippy::disallowed_methods, reason = "one character at a time")]
    pub(crate) fn code_units(&self) -> Vec<u16> {
        let mut units = Vec::with_capacity(self.len());
        for part in self.bytes().chunk_by(|_, next| next & 0xC0 == 0x80) {
            // A lone surrogate is spelled as the three bytes of its number.
            match (core::str::from_utf8(part), part) {
                (Ok(text), _) => units.extend(text.encode_utf16()),
                (Err(_), &[a, b, c]) => units.push(
                    u16::from(a & 0x0F) << 12 | u16::from(b & 0x3F) << 6 | u16::from(c & 0x3F),
                ),
                (Err(_), _) => units.push(0xFFFD),
            }
        }
        units
    }

    /// The converted bytes as text, when they hold no lone surrogate.
    pub(crate) fn text(&self) -> Option<&str> {
        match &self.bytes {
            Converted::Text(text) => Some(text),
            Converted::Wtf8(_) => None,
        }
    }

    /// Code units of the original input.
    #[must_use]
    pub fn len(&self) -> usize {
        self.transcoder.received()
    }

    /// Whether the original input held no code units.
    #[must_use]
    pub fn is_empty(&self) -> bool {
        self.bytes().is_empty()
    }
}

/// One whole input a foreign call owns between its pulls (the native and WASM boundaries copy each
/// request once). A concrete type: those boundaries are its only owners, and each variant lends
/// the same `AzaJsonInput` the borrowing verbs take.
#[cfg(feature = "boundary")]
#[derive(Debug)]
pub enum AzaJsonOwnedInput {
    /// Rust text.
    Text(String),
    /// UTF-8 bytes, or bytes a byte-order mark declares.
    Bytes(Vec<u8>),
    /// Converted UTF-16.
    Utf16(AzaJsonUtf16),
}

#[cfg(feature = "boundary")]
impl AzaJsonOwnedInput {
    /// Lends the input to one pull or one cooperative run.
    #[must_use]
    pub fn as_input(&self) -> AzaJsonInput<'_> {
        match self {
            Self::Text(text) => AzaJsonInput::Text(text),
            Self::Bytes(bytes) => AzaJsonInput::Bytes(bytes),
            Self::Utf16(input) => AzaJsonInput::Utf16(input),
        }
    }
}

impl AzaJsonUtf16 {
    /// Adopts WTF-8 the crate already decoded (a string holding a lone surrogate), so it can be
    /// read again as UTF-16 input without a code-unit round trip.
    #[cfg(feature = "normalize-json")]
    pub(crate) fn from_wtf8(bytes: Vec<u8>) -> Self {
        let mut transcoder = Transcoder::mixed(0, false);
        transcoder.adopt_transcoded(&bytes);
        // Only strings holding a lone surrogate come here, so they are never text.
        Self {
            bytes: Converted::Wtf8(bytes),
            transcoder,
            unit: AzaJsonUnit::Utf16,
        }
    }
}

impl From<&[u16]> for AzaJsonUtf16 {
    fn from(units: &[u16]) -> Self {
        Self::new(units)
    }
}

impl<'a> AzaJsonInput<'a> {
    pub(crate) fn units(self) -> Units<'a> {
        match self {
            Self::Text(text) => Units::Text(text),
            Self::Bytes(bytes) => Units::Bytes(bytes),
            Self::Utf16(input) => Units::Wtf8(input.bytes(), &input.transcoder, 0),
        }
    }

    pub(crate) fn unit(self) -> AzaJsonUnit {
        match self {
            Self::Text(_) | Self::Bytes(_) => AzaJsonUnit::Byte,
            Self::Utf16(input) => input.unit,
        }
    }
}

/// The decoded location of a retained window's first unit, independent of discarded source.
#[derive(Clone, Copy)]
pub(crate) struct LineColumn {
    line: usize,
    column: usize,
}

impl Default for LineColumn {
    fn default() -> Self {
        Self { line: 1, column: 1 }
    }
}

impl LineColumn {
    /// `checked`: the bytes up to `end` are known to be UTF-8.
    pub(crate) fn advance(&mut self, input: Units<'_>, end: usize, checked: bool) {
        #[cfg(all(test, feature = "report"))]
        line_column_tests::COUNTED.set(line_column_tests::COUNTED.get() + end);
        if end == 0 {
            return;
        }
        let (line, column) = Source::relative_line_column(input, end, checked);
        self.advance_by((line - 1, column - 1));
    }

    /// Past text of so many line breaks, and so many units behind the last of them.
    pub(crate) fn advance_by(&mut self, (lines, units): (usize, usize)) {
        self.column = units + if lines == 0 { self.column } else { 1 };
        self.line += lines;
    }

    /// Past `bytes` that hold no line break and nothing but ASCII.
    pub(crate) fn advance_level(&mut self, bytes: usize) {
        self.column += bytes;
    }
}

impl<'a> From<&'a str> for AzaJsonInput<'a> {
    fn from(text: &'a str) -> Self {
        Self::Text(text)
    }
}

impl<'a> From<&'a [u8]> for AzaJsonInput<'a> {
    fn from(bytes: &'a [u8]) -> Self {
        Self::Bytes(bytes)
    }
}

impl<'a> From<&'a str> for AzaJsonChunk<'a> {
    fn from(text: &'a str) -> Self {
        Self::Text(text)
    }
}

impl<'a> From<&'a [u8]> for AzaJsonChunk<'a> {
    fn from(bytes: &'a [u8]) -> Self {
        Self::Bytes(bytes)
    }
}

impl<'a> From<&'a [u16]> for AzaJsonChunk<'a> {
    fn from(units: &'a [u16]) -> Self {
        Self::Utf16(units)
    }
}

impl<'a> From<&'a AzaJsonUtf16> for AzaJsonInput<'a> {
    fn from(input: &'a AzaJsonUtf16) -> Self {
        Self::Utf16(input)
    }
}

/// A retained source boundary, independent of how many empty chunks preceded it.
#[derive(Clone, Copy)]
pub(crate) struct Chunk {
    pub(crate) start: usize,
    pub(crate) index: usize,
    pub(crate) unit: AzaJsonUnit,
}

/// A split character or a delayed refusal can still need its original chunk.
/// Keep explicit offsets for variable feeds and just the extent for evenly spaced feeds.
pub(crate) struct Chunks {
    runs: Vec<Run>,
    /// Where each begins, counted from its run's `base`.
    starts: Vec<u32>,
    /// A stream of equally spaced byte boundaries from zero needs no index.
    /// Only starts matter, so even a short final feed fits.
    stride: u32,
    /// Two whole byte feeds have consecutive indices and distinct starts.
    /// Split, empty and wide feeds must check both facts again.
    follows: bool,
    /// How many are complete, which is the index of the next one.
    pub(crate) complete: usize,
}

impl Default for Chunks {
    fn default() -> Self {
        Self::new()
    }
}

/// Chunks whose indices follow one another.
#[derive(Clone, Copy)]
struct Run {
    /// None of them begins before it.
    base: usize,
    /// The place of the first one in `starts`, and its index.
    from: usize,
    index: usize,
    unit: AzaJsonUnit,
    /// Zero for explicit offsets. A regular run needs its final offset only
    /// once closed. While whole bytes follow, `complete` already gives the end.
    step: u32,
}

impl Chunks {
    pub(crate) const NONE: &'static Self = &Self::new();

    const fn new() -> Self {
        Self {
            runs: Vec::new(),
            starts: Vec::new(),
            stride: 0,
            follows: false,
            complete: 0,
        }
    }

    /// Notes the next one, whole and in bytes, which is not empty.
    #[inline(always)]
    pub(crate) fn note_whole(&mut self, start: usize, len: usize) {
        let follows = if self.stride == 0 {
            self.follows && self.extend_bytes(start)
        } else {
            u32::try_from(start).is_ok()
                && self.complete.checked_mul(self.stride as usize) == Some(start)
        };
        if !follows {
            self.begin_bytes(start, len);
        }
        self.complete += 1;
    }

    // Only the first chunk or a change in spacing needs a new origin.
    #[inline(never)]
    fn begin_bytes(&mut self, start: usize, len: usize) {
        if self.complete == 0
            && start == 0
            && let Ok(step) = u32::try_from(len)
        {
            self.stride = step;
        } else {
            self.note(start, AzaJsonUnit::Byte);
            self.follows = true;
        }
    }

    // Consecutive indices prove the next position without reading or writing
    // an offset on each feed. A different spacing ends the run.
    #[inline]
    fn extend_bytes(&mut self, start: usize) -> bool {
        let Some(run) = self.runs.last() else {
            return false;
        };
        let offset = start.wrapping_sub(run.base);
        if offset > u32::MAX as usize {
            return false;
        }
        if run.step != 0 {
            return (self.complete - run.index).checked_mul(run.step as usize) == Some(offset);
        }
        if self.starts.len() == self.starts.capacity() {
            return false;
        }
        self.starts.push(offset as u32);
        true
    }

    // Keep a long prefix as one closed run. A short one costs less as
    // explicit offsets and can share the next run when the spacing changes.
    fn index_prefix(&mut self) {
        let step = core::mem::take(&mut self.stride);
        if step == 0 {
            return;
        }
        let long = self.complete > size_of::<Run>() / size_of::<u32>();
        self.runs.push(Run {
            base: 0,
            from: 0,
            index: 0,
            unit: AzaJsonUnit::Byte,
            step: if long { step } else { 0 },
        });
        if long {
            self.starts.push((self.complete - 1) as u32 * step);
        } else {
            self.starts
                .extend((0..self.complete as u32).map(|i| i * step));
        }
    }

    fn seal(&mut self) {
        if core::mem::take(&mut self.follows)
            && let Some(run) = self.runs.last()
            && run.step != 0
        {
            self.starts[run.from] = (self.complete - 1 - run.index) as u32 * run.step;
        }
    }

    /// Notes the next one, which may be empty or incomplete. Only the last chunk at a place can own it, so one that starts where the
    /// last did takes its place: empty chunks stay observable and take no room.
    #[inline(never)]
    pub(crate) fn note(&mut self, start: usize, unit: AzaJsonUnit) {
        let index = self.complete;
        self.index_prefix();
        self.seal();
        if let Some(run) = self.runs.last()
            && self.starts.last().map(|&last| run.base + last as usize) == Some(start)
        {
            if run.step != 0 && self.starts[run.from] != 0 {
                self.starts[run.from] -= run.step;
            } else {
                self.starts.pop();
                if run.from == self.starts.len() {
                    self.runs.pop();
                }
            }
        }
        let from = self.starts.len();
        if let Some(&run) = self.runs.last()
            && run.unit == unit
            && let Ok(behind) = u32::try_from(start.wrapping_sub(run.base))
        {
            if run.step == 0 && run.index + (from - run.from) == index {
                if from == self.starts.capacity() && self.fold_tail(run, behind) {
                    return;
                }
                return self.starts.push(behind);
            }
            if run.step != 0
                && self.starts[run.from].checked_add(run.step) == Some(behind)
                && run.index + (behind / run.step) as usize == index
            {
                self.starts[run.from] = behind;
                return;
            }
        }
        self.runs.push(Run {
            base: start,
            from,
            index,
            unit,
            step: 0,
        });
        self.starts.push(0);
    }

    // Test spacing only when another offset would grow the allocation. A short
    // header may differ from every following chunk, so inspect the tail alone.
    fn fold_tail(&mut self, run: Run, behind: u32) -> bool {
        let offsets = &self.starts[run.from..];
        if offsets.len() < Self::MIN_CHUNKS {
            return false;
        }
        let step = behind - offsets[offsets.len() - 1];
        let count = offsets
            .windows(2)
            .rev()
            .take_while(|w| w[1] - w[0] == step)
            .count()
            + 1;
        if count <= size_of::<Run>() / size_of::<u32>() {
            return false;
        }
        let from = self.starts.len() - count;
        let base = run.base + self.starts[from] as usize;
        if from == run.from {
            self.runs.pop();
        }
        self.runs.push(Run {
            base,
            from,
            index: self.complete - count,
            step,
            unit: run.unit,
        });
        self.starts.truncate(from + 1);
        self.starts[from] = behind - self.starts[from];
        true
    }

    /// Run, stored offset and number of equally spaced boundaries to skip.
    /// Looking up and releasing must agree even inside a compressed range.
    fn find(&self, at: usize) -> Option<(usize, usize, usize)> {
        let run = self.runs.partition_point(|run| run.base <= at).max(1) - 1;
        let Run {
            base, from, step, ..
        } = *self.runs.get(run)?;
        if let Some(step) = core::num::NonZeroU32::new(step) {
            let last = if self.follows && run + 1 == self.runs.len() {
                self.complete - 1 - self.runs[run].index
            } else {
                (self.starts[from] / step) as usize
            };
            let skip = (at.saturating_sub(base) / step.get() as usize).min(last);
            return Some((run, from, skip));
        }
        let to = self
            .runs
            .get(run + 1)
            .map_or(self.starts.len(), |run| run.from);
        let before = self.starts[from..to].partition_point(|&start| base + start as usize <= at);
        Some((run, from + before.max(1) - 1, 0))
    }

    /// The one that holds what stands at `at`, or the first one.
    pub(crate) fn at(&self, at: usize) -> Option<Chunk> {
        if let Some(step) = core::num::NonZeroU32::new(self.stride) {
            let step = step.get() as usize;
            let index = (at / step).min(self.complete - 1);
            return Some(Chunk {
                start: index * step,
                index,
                unit: AzaJsonUnit::Byte,
            });
        }
        let (run, place, skip) = self.find(at)?;
        let Run {
            base,
            from,
            index,
            unit,
            step,
        } = self.runs[run];
        if step != 0 {
            return Some(Chunk {
                start: base + skip * step as usize,
                index: index + skip,
                unit,
            });
        }
        Some(Chunk {
            start: base + self.starts[place] as usize,
            index: index + (place - from),
            unit,
        })
    }

    /// Forgets those before the one that holds what stands at `at`.
    pub(crate) fn release(&mut self, at: usize) {
        if at < self.stride as usize {
            return;
        }
        self.index_prefix();
        let Some((run, place, skip)) = self.find(at) else {
            return;
        };
        if skip != 0 {
            self.seal();
            let first = &mut self.runs[run];
            let gone = skip * first.step as usize;
            first.index += skip;
            first.base += gone;
            self.starts[place] -= gone as u32;
        }
        if place > 0 {
            self.runs.drain(..run);
            self.starts.drain(..place);
            for run in &mut self.runs {
                run.index += place.saturating_sub(run.from);
                run.from = run.from.saturating_sub(place);
            }
            self.release_room();
        }
    }

    /// Forgets all of them, or all but the `last` one, which is still arriving.
    pub(crate) fn clear(&mut self, last: bool) {
        if last {
            return self.release(usize::MAX);
        }
        self.follows = false;
        self.stride = 0;
        self.runs.clear();
        self.starts.clear();
        self.release_room();
    }

    // A small history keeps its allocation even after the last chunk is dropped.
    const MIN_CHUNKS: usize = 16;
    const ROOM_FACTOR: usize = 4;

    pub(crate) fn keeps_room(&self) -> bool {
        let minimum = Self::MIN_CHUNKS * Self::ROOM_FACTOR;
        self.runs.capacity() <= minimum && self.starts.capacity() <= minimum
    }

    /// Keeps room to grow without that of a long value read before.
    fn release_room(&mut self) {
        fn shrink<T>(held: &mut Vec<T>) {
            let kept = held.len().max(Chunks::MIN_CHUNKS);
            if held.capacity() > kept.saturating_mul(Chunks::ROOM_FACTOR) {
                held.shrink_to(kept.saturating_mul(2));
            }
        }
        shrink(&mut self.runs);
        shrink(&mut self.starts);
    }

    /// How many bytes it takes.
    #[cfg(test)]
    pub(crate) fn kept_bytes(&self) -> usize {
        self.runs.capacity() * size_of::<Run>() + self.starts.capacity() * size_of::<u32>()
    }
}

/// What a caller may still be told of a place whose text a stream dropped.
pub(crate) struct DroppedPlace {
    /// From the stream's first unit on, as the chunks count.
    pub(crate) at: usize,
    position: AzaJsonPosition,
    line: usize,
    column: usize,
    /// The text around it, for a refusal.
    context: Option<AzaJsonString<'static>>,
}

fn dropped_at(dropped: &[DroppedPlace], at: usize) -> Option<&DroppedPlace> {
    let found = dropped.binary_search_by_key(&at, |place| place.at).ok()?;
    dropped.get(found)
}

pub(crate) struct StreamInput<'a> {
    pub(crate) input: Units<'a>,
    pub(crate) ready: usize,
    pub(crate) chunks: &'a Chunks,
    /// Places before `start`, in order.
    pub(crate) dropped: &'a [DroppedPlace],
    pub(crate) start: usize,
    pub(crate) unit: AzaJsonUnit,
    pub(crate) origin: LineColumn,
}

impl StreamInput<'_> {
    /// Adds the places at `wanted`, which ascend and are about to be dropped, to `dropped`. With
    /// `true` one is told with its line and the text around it.
    pub(crate) fn keep_places(&self, wanted: &[(usize, bool)], dropped: &mut Vec<DroppedPlace>) {
        let source = Source {
            input: self.input,
            unit: self.unit,
            chunks: self.chunks,
            dropped: &[],
            start: self.start,
            origin: self.origin,
            reached: None,
        };
        let mut locate = source.locations();
        for &(at, refused) in wanted {
            let at = self.start + at;
            let (line, column) = if refused { locate(at) } else { (0, 0) };
            dropped.push(DroppedPlace {
                at,
                position: source.position(at),
                line,
                column,
                context: refused.then(|| source.context(at).into_owned()),
            });
        }
    }

    pub(crate) fn position(&self, at: usize) -> AzaJsonPosition {
        if at < self.start
            && let Some(place) = dropped_at(self.dropped, at)
        {
            return place.position;
        }
        // Wide input reports bytes of the original input; its chunks begin at byte offsets too.
        let at = match self.input {
            Units::Wide(wide) => wide.byte_position(self.start, at),
            Units::Wtf8(bytes, transcoder, _) => transcoder.original(bytes, at),
            _ => at,
        };
        let Some(chunk) = self.chunks.at(at) else {
            return AzaJsonPosition::new(at, self.unit, None);
        };
        AzaJsonPosition::new(at - chunk.start, chunk.unit, Some(chunk.index))
    }

    pub(crate) fn span(&self, start: usize, end: usize) -> AzaJsonSpan {
        AzaJsonSpan {
            start: self.position(start),
            end: self.position(end),
        }
    }
}

/// The input as recovery reads it, plus how to report an offset in the caller's own units.
pub(super) struct Source<'a> {
    pub(super) input: Units<'a>,
    pub(super) unit: AzaJsonUnit,
    /// Retained chunk boundaries. Empty for a one-shot parse, which has one source and no chunk
    /// to name; repeated empty chunks share their last boundary instead of accumulating entries.
    ///
    /// A stream reports every offset LOCAL to the chunk that carried the source unit, because a consumer
    /// holding chunk 7 cannot use an offset counted from a chunk 0 it has already forgotten.
    pub(super) chunks: &'a Chunks,
    /// Places before `start`, in order.
    pub(super) dropped: &'a [DroppedPlace],
    /// Logical offset of the retained input's first unit; chunk boundaries remain original.
    pub(super) start: usize,
    pub(super) origin: LineColumn,
    /// A place in the input whose line and column are known, so what stands behind it is counted from
    /// there and not from the start.
    pub(super) reached: Option<(usize, LineColumn)>,
}

/// The offset of the last `\n` in `bytes`. Eight bytes per step from the end: `rposition` is a
/// byte loop with an early exit that does not vectorise, and every stream chunk release ran it over
/// the whole released region (a long string has no newline to stop it), about a fifth of a 72 KB
/// streamed reply (`lines.ts ours-stream:file/long`). The per-lane test is the exact one, not the
/// cheaper "has a zero byte" form: that form can flag lanes above a real match, and a backward
/// search takes the highest lane.
pub(crate) fn last_newline(bytes: &[u8]) -> Option<usize> {
    const LO: u64 = 0x0101_0101_0101_0101;
    const LOW7: u64 = LO * 0x7f;
    // Most text looked through has none, which whole blocks tell at a sixteenth of the steps.
    let (mut bytes, mut blocks) = (bytes, bytes.as_rchunks::<128>().1);
    while let Some((block, before)) = blocks.split_last()
        && !block.iter().fold(false, |any, &b| any | (b == b'\n'))
    {
        (bytes, blocks) = (&bytes[..bytes.len() - 128], before);
    }
    let (words, tail) = bytes.as_chunks::<8>();
    if let Some(at) = tail.iter().rposition(|&b| b == b'\n') {
        return Some(words.len() * 8 + at);
    }
    for (index, word) in words.iter().enumerate().rev() {
        let x = u64::from_le_bytes(*word) ^ (LO * u64::from(b'\n'));
        // Top bit of each lane set exactly where the lane is zero, i.e. where the byte is `\n`.
        let hits = !(((x & LOW7) + LOW7) | x) & (LO << 7);
        if hits != 0 {
            return Some(index * 8 + 7 - (hits.leading_zeros() / 8) as usize);
        }
    }
    None
}

/// UTF-16 length of `bytes`, which may not be UTF-8.
/// A malformed sequence counts as the one replacement it is decoded to.
fn utf16_len(bytes: &[u8]) -> usize {
    if bytes.is_ascii() || partial_json_repair_kernels::utf8_text(bytes).is_some() {
        return partial_json_repair_kernels::utf16_units(bytes);
    }
    bytes
        .utf8_chunks()
        .map(|chunk| {
            chunk.valid().encode_utf16().count() + usize::from(!chunk.invalid().is_empty())
        })
        .sum()
}

impl<'a> Source<'a> {
    /// The source; bytes a UTF-16 or UTF-32 mark declares are read as that encoding, in place.
    pub(super) fn new(input: AzaJsonInput<'a>) -> Self {
        let unit = input.unit();
        // Only a byte view can declare an encoding. Text has already been decoded by whoever holds
        // it, so a mark there is content the caller kept, not a declaration to obey.
        let units = match input {
            AzaJsonInput::Bytes(bytes) => match AzaJsonEncoding::declared_by(bytes) {
                Some(encoding) => Units::Wide(Wide::new(bytes, encoding)),
                // Validate by origin: one bulk pass, and valid bytes then scan as text, which
                // borrows every string without validating it again run by run. Invalid bytes keep
                // the per-run decoder, which places each `MALFORMED_BYTE` repair at its bytes.
                None => partial_json_repair_kernels::utf8_text(bytes)
                    .map_or(Units::Bytes(bytes), Units::Text),
            },
            _ => input.units(),
        };
        Self {
            input: units,
            unit,
            chunks: Chunks::NONE,
            dropped: &[],
            start: 0,
            origin: LineColumn::default(),
            reached: None,
        }
    }

    /// The line and column at `to`, counted on from what was reached.
    pub(super) fn reach(&self, to: usize) -> Option<(usize, LineColumn)> {
        let (from, mut here) = self.reached.unwrap_or((0, self.origin));
        // A place inside a character would split it for every later column.
        if to < from || matches!(self.input.byte(to), Some(0x80..=0xbf)) {
            return self.reached;
        }
        here.advance(self.input.slice(from..self.input.len()), to - from, false);
        Some((to, here))
    }

    fn dropped(&self, at: usize) -> Option<&DroppedPlace> {
        if at < self.start {
            dropped_at(self.dropped, at)
        } else {
            None
        }
    }

    /// Which chunk an offset belongs to, and where that chunk begins.
    ///
    /// The last chunk that had begun by `at`. An offset one past the whole buffer is a one-past-end
    /// position in the final chunk, which is what this already answers.
    fn chunk_at(&self, at: usize) -> (usize, Option<usize>, AzaJsonUnit) {
        self.chunks.at(at).map_or((0, None, self.unit), |chunk| {
            (chunk.start, Some(chunk.index), chunk.unit)
        })
    }

    /// An original-unit offset in the chunk a stream consumer still holds.
    pub(super) fn position(&self, at: usize) -> AzaJsonPosition {
        if let Some(place) = self.dropped(at) {
            return place.position;
        }
        // Wide input reports bytes of the original input; its chunks begin at byte offsets too.
        let at = match self.input {
            Units::Wide(wide) => wide.byte_position(self.start, at),
            Units::Wtf8(bytes, transcoder, _) => transcoder.original(bytes, at),
            _ => at,
        };
        let (base, chunk, unit) = self.chunk_at(at);
        AzaJsonPosition::new(at - base, unit, chunk)
    }

    pub(super) fn span(&self, start: usize, end: usize) -> AzaJsonSpan {
        AzaJsonSpan {
            start: self.position(start),
            end: self.position(end),
        }
    }

    /// Line and column for humans, both 1-based.
    ///
    /// The column counts UTF-16 units even when the offset is reported in bytes, because it is a
    /// position in the DECODED text — the same reading the TypeScript side takes, where the column
    /// is computed from absolute UTF-16 offsets whatever the input was made of.
    pub(super) fn locations(&self) -> impl FnMut(usize) -> (usize, usize) + '_ {
        let (mut counted, mut lines) = self.reached.unwrap_or((0, self.origin));
        move |at| {
            if let Some(place) = self.dropped(at) {
                return (place.line, place.column);
            }
            let end = at - self.start;
            // Recovery may blame an earlier token. Keep the forward cursor
            // intact for the rest of the report.
            if end < counted {
                let mut earlier = self.origin;
                earlier.advance(self.input, end, false);
                return (earlier.line, earlier.column);
            }
            let mut here = lines;
            here.advance(
                self.input.slice(counted..self.input.len()),
                end - counted,
                false,
            );
            // A diagnostic inside a multibyte sequence must not split
            // that character for every later column.
            if !matches!(self.input.byte(end), Some(0x80..=0xbf)) {
                (lines, counted) = (here, end);
            }
            (here.line, here.column)
        }
    }

    fn relative_line_column(input: Units<'_>, at: usize, checked: bool) -> (usize, usize) {
        // `Text` is valid UTF-8 by its type, so its UTF-16 count skips the validation pass.
        let (bytes, valid) = match input {
            Units::Text(text) => (text.as_bytes(), true),
            Units::Bytes(bytes) => (bytes, checked),
            Units::Wtf8(bytes, map, from) if map.spells(&bytes[..at], from) => (bytes, true),
            Units::Wide(_) | Units::Wtf8(..) => {
                let (mut line, mut column, mut offset) = (1, 1, 0);
                while offset < at
                    && let Some(decoded) = input.decode(offset)
                {
                    if decoded.value == 10 {
                        line += 1;
                        column = 1;
                    } else {
                        column += 1 + usize::from(decoded.value > 0xffff);
                    }
                    offset += decoded.width;
                }
                return (line, column);
            }
        };
        let before = &bytes[..at];
        if valid {
            let (lines, units) = partial_json_repair_kernels::lines_and_units(before);
            return (lines + 1, units + 1);
        }
        // Only the last line has a column, and what a stream lets go of ends near the start of one.
        let start = last_newline(before).map_or(0, |n| n + 1);
        (
            partial_json_repair_kernels::newlines(&before[..start]) + 1,
            utf16_len(&before[start..]) + 1,
        )
    }

    /// A bounded slice of source around an offset, [`CONTEXT_RADIUS`] units each side.
    ///
    /// Bounded deliberately: the error budget is in the thousands, and a thousand unbounded context
    /// strings is the memory hazard, not the error count. Match the reference's UTF-16 slice,
    /// including a lone surrogate when the boundary divides a pair.
    pub(super) fn context(&self, at: usize) -> AzaJsonString<'a> {
        if let Some(place) = self.dropped(at) {
            return place
                .context
                .clone()
                .unwrap_or(AzaJsonString::Text("".into()));
        }
        self.context_until(at - self.start, self.input.len())
    }

    fn context_until(&self, at: usize, end: usize) -> AzaJsonString<'a> {
        if let Some((text, middle)) = self.text_around(at, end) {
            let (before, after) = text.split_at(middle);
            let (before, first) = context_edge(before, CONTEXT_RADIUS, true);
            let (after, last) = context_edge(after, CONTEXT_RADIUS, false);
            if first.is_none() && last.is_none() {
                // Both sides stand together in the caller's text, so nothing is copied.
                let excerpt = &text[middle - before.len()..middle + after.len()];
                return AzaJsonString::Text(Cow::Borrowed(excerpt));
            }
            return context_text(before, after, first, last);
        }
        let bytes = match self.input {
            Units::Text(text) => text.as_bytes(),
            Units::Bytes(bytes) => bytes,
            Units::Wide(_) | Units::Wtf8(..) => {
                let left = at.saturating_sub(CONTEXT_RADIUS * 4);
                let units = self.input.slice(left..(at + CONTEXT_RADIUS * 4).min(end));
                let mut text = units.text();
                let center = self.input.slice(left..at).text().len();
                let start = center.saturating_sub(CONTEXT_RADIUS);
                text.drain(..start);
                // At most the radius on each side, as the other input kinds take it: near the
                // start of input the left side is short, and the right must not grow to fill it.
                text.truncate(center - start + CONTEXT_RADIUS);
                return self.joined_text(text);
            }
        };
        let left = at.saturating_sub(CONTEXT_RADIUS * 4);
        let right = (at + CONTEXT_RADIUS * 4).min(end);
        let before = partial_json_repair_kernels::utf8_lossy(&bytes[left..at]);
        let after = partial_json_repair_kernels::utf8_lossy(&bytes[at..right]);
        let (before, first) = context_edge(&before, CONTEXT_RADIUS, true);
        let (after, last) = context_edge(&after, CONTEXT_RADIUS, false);
        context_text(before, after, first, last)
    }

    /// More than the excerpt around `at` takes on each side, where that is valid text: nearly always,
    /// and an excerpt taken unit by unit costs a stream of refused values several times their read.
    /// The number is where `at` stands in it.
    fn text_around(&self, at: usize, end: usize) -> Option<(&'a str, usize)> {
        let bytes = self.input.bytes_from(0)?;
        let inside = |place: &usize| bytes.get(*place).is_some_and(|byte| byte & 0xc0 == 0x80);
        // A character the edge of the window cuts lies beyond the radius, as four bytes always hold
        // at least one UTF-16 unit.
        let (left, right) = (
            at.saturating_sub(CONTEXT_RADIUS * 4),
            (at + CONTEXT_RADIUS * 4).min(end),
        );
        let left = (left..=at).take(4).find(|place| !inside(place))?;
        let right = (at..=right).rev().take(4).find(|place| !inside(place))?;
        let text = match self.input {
            Units::Text(text) => text.get(left..right)?,
            _ => partial_json_repair_kernels::utf8_text(&bytes[left..right])?,
        };
        let middle = at - left;
        text.is_char_boundary(middle).then_some((text, middle))
    }

    fn joined_text(&self, text: Vec<u16>) -> AzaJsonString<'a> {
        if self.input.is_bytes() {
            AzaJsonString::Text(Cow::Owned(
                AzaJsonString::from_units(text).lossy_text().into_owned(),
            ))
        } else {
            AzaJsonString::from_units(text)
        }
    }
}

/// Retain a UTF-16 prefix or suffix, separating a boundary's unpaired unit from valid text.
fn context_edge(text: &str, mut units: usize, tail: bool) -> (&str, Option<u16>) {
    // In ASCII a unit is a byte, so nothing has to be counted.
    let near = if tail {
        text.len().saturating_sub(units)..text.len()
    } else {
        0..units.min(text.len())
    };
    if text.as_bytes()[near.clone()].is_ascii() {
        return (&text[near], None);
    }
    let mut chars = text.char_indices();
    while let Some((at, ch)) = if tail {
        chars.next_back()
    } else {
        chars.next()
    } {
        let width = ch.len_utf16();
        if units < width {
            let part = if tail {
                &text[at + ch.len_utf8()..]
            } else {
                &text[..at]
            };
            let split = (units == 1).then(|| {
                let mut pair = [0; 2];
                ch.encode_utf16(&mut pair);
                pair[usize::from(tail)]
            });
            return (part, split);
        }
        units -= width;
    }
    (text, None)
}

/// Allocate code units only when a context boundary cannot be represented as UTF-8.
fn context_text<'a>(
    before: &str,
    after: &str,
    first: Option<u16>,
    last: Option<u16>,
) -> AzaJsonString<'a> {
    if first.is_some() || last.is_some() {
        return AzaJsonString::from_units(
            first
                .into_iter()
                .chain(before.encode_utf16())
                .chain(after.encode_utf16())
                .chain(last),
        );
    }
    let mut text = String::with_capacity(before.len() + after.len());
    text.push_str(before);
    text.push_str(after);
    AzaJsonString::Text(Cow::Owned(text))
}

#[cfg(test)]
mod last_newline_tests {
    use super::last_newline;

    // Every placement of up to two newlines in every length up to 40, against `rposition`: the
    // backward word search must find the same offset whatever the alignment and neighbours.
    #[test]
    fn matches_rposition_for_every_placement() {
        for len in 0..40 {
            for first in 0..=len {
                for second in first..=len {
                    let mut bytes = alloc::vec![b'a'; len];
                    for at in [first, second] {
                        if at < len {
                            bytes[at] = b'\n';
                        }
                    }
                    // Neighbours one off from the newline byte (0x09, 0x0b) must not match.
                    if let Some(next) = bytes.get_mut(second + 1) {
                        *next = 0x0b;
                    }
                    assert_eq!(
                        last_newline(&bytes),
                        bytes.iter().rposition(|&b| b == b'\n'),
                        "{bytes:?}"
                    );
                }
            }
        }
    }
}

#[cfg(test)]
mod line_column_tests {
    use super::{Source, Units};

    #[test]
    fn earlier_and_partial_offsets_leave_later_columns_intact() {
        let text = "a😀\néx";
        let source = Source::new(text.into());
        let mut locate = source.locations();
        for at in [0, 1, 2, 5, 6, 1, 7, 8, 8, 9] {
            assert_eq!(
                locate(at),
                Source::relative_line_column(source.input, at, false)
            );
        }
    }

    #[cfg(feature = "report")]
    std::thread_local!(pub(super) static COUNTED: core::cell::Cell<usize> = const { core::cell::Cell::new(0) });

    #[cfg(feature = "report")]
    #[test]
    fn last_value_needs_no_next_position() {
        let body = "é😀".repeat(1024);
        for (size, more) in [(1024, false), (1024, true), (32, false), (32, true)] {
            let mut parser = crate::AzaJsonParser::default();
            parser.recover = parser
                .recover
                .without(crate::AzaJsonSwitchableRepair::SingleQuote);
            let mut stream = crate::AzaJsonStreamParser::new(parser).viewed();
            COUNTED.set(0);
            assert_eq!(stream.feed("[\"").count(), 0);
            assert!(stream.view().unwrap().is_some());
            for chunk in body.as_bytes().chunks(size) {
                assert_eq!(stream.feed(chunk).count(), 0);
                assert!(stream.view().unwrap().is_some());
            }
            assert_eq!(stream.feed("\"]").count(), 1);
            if more {
                let error = stream.feed(" ['x']").next().unwrap().unwrap_err();
                let crate::AzaJsonParseFailure::PolicyRefused { issue, .. } = error.failure else {
                    panic!("expected a refusal for the single quote");
                };
                assert_eq!((issue.line, issue.column), (1, 3079));
            } else {
                assert_eq!(stream.end().count(), 0);
                assert_eq!(COUNTED.get(), 0);
            }
        }
    }

    #[cfg(feature = "report")]
    #[test]
    fn ordered_refusals_count_the_source_once() {
        let mut parser = crate::AzaJsonParser {
            diagnostics: crate::AzaJsonDiagnosticsMode::On,
            ..Default::default()
        };
        parser.recover = parser
            .recover
            .without(crate::AzaJsonSwitchableRepair::SingleQuote);
        let input = alloc::format!("[{}0]", "\"😀\",'x',\n".repeat(1024));
        COUNTED.set(0);
        let report = parser
            .parse(input.as_str())
            .unwrap_err()
            .diagnostics
            .unwrap();
        assert_eq!(report.errors.len(), 1024);
        for (i, error) in report.errors.iter().enumerate() {
            assert_eq!((error.line, error.column), (i + 1, 6 + usize::from(i == 0)));
        }
        assert!(
            COUNTED.get() <= input.len() + 8,
            "{} units for {} bytes",
            COUNTED.get(),
            input.len()
        );
    }

    // The fused block pass (`Text`) against the three-pass reading (`Bytes`) of the same text at
    // every offset: newlines and four-byte characters sit on both sides of each 127-byte block
    // edge, where an off-by-one in the per-block reset would move the column.
    #[test]
    fn fused_text_pass_matches_the_byte_reading() {
        let mut text = alloc::string::String::new();
        for n in 0..400 {
            text.push(match n % 7 {
                0 => '\n',
                3 => '😀',
                5 => 'é',
                _ => 'a',
            });
        }
        for (at, _) in text.char_indices() {
            assert_eq!(
                Source::relative_line_column(Units::Text(&text), at, false),
                Source::relative_line_column(Units::Bytes(text.as_bytes()), at, false),
                "offset {at}"
            );
        }
    }
}

#[cfg(test)]
mod tests {
    use super::{Chunk, Chunks};
    use crate::report::AzaJsonUnit;
    use alloc::vec::Vec;

    #[test]
    fn equal_feeds_use_constant_room() {
        let mut chunks = Chunks::default();
        chunks.note_whole(0, 2);
        for index in 0..64 {
            chunks.note_whole(2 + 17 * index, 17);
        }
        let room = chunks.kept_bytes();
        for index in 64..4096 {
            chunks.note_whole(2 + 17 * index, 17);
        }
        assert_eq!(chunks.kept_bytes(), room);
        for index in [0, 1, 2000, 4094, 4095] {
            let start = 2 + 17 * index;
            chunks.release(start + 6);
            for at in [0, start, start + 16] {
                let chunk = chunks.at(at).unwrap();
                assert_eq!((chunk.start, chunk.index), (start, index + 1));
            }
        }
    }

    /// They answer as a list of them does, whatever came and went.
    #[test]
    fn chunks_answer_as_a_list_of_them_does() {
        let (mut chunks, mut list) = (Chunks::default(), Vec::<Chunk>::new());
        let (mut start, mut dice) = (0_usize, 7_u32);
        let mut roll = |sides: u32| {
            dice = dice.wrapping_mul(0x0019_660D).wrapping_add(0x3C6E_F35F);
            (dice >> 8) % sides
        };
        for index in 0..40_000 {
            let unit = [AzaJsonUnit::Byte, AzaJsonUnit::Utf16][usize::from(roll(50) == 0)];
            // Some are empty, and few begin more than four bytes can count behind the others.
            let len = match roll(300) {
                _ if index >= 20_000 && index % 512 < 256 && unit == AzaJsonUnit::Byte => 16,
                0 => u32::MAX as usize - 1,
                1..40 => 0,
                len => len as usize % 9 + 1,
            };
            if list.last().is_some_and(|last| last.start == start) {
                list.pop();
            }
            list.push(Chunk { start, index, unit });
            if len > 0 && unit == AzaJsonUnit::Byte {
                chunks.note_whole(start, len);
            } else {
                chunks.note(start, unit);
                chunks.complete += 1;
            }
            start += len;
            let first = list[0].start;
            let at = first + (roll(u32::MAX) as usize) % (start - first + 2);
            match roll(400) {
                0 => {
                    (list, chunks) = (Vec::new(), chunks);
                    chunks.clear(false);
                    assert!(chunks.at(at).is_none());
                    continue;
                }
                1 => {
                    list.drain(..list.len() - 1);
                    chunks.clear(true);
                }
                2..9 => {
                    let gone = list.partition_point(|chunk| chunk.start <= at);
                    list.drain(..gone.saturating_sub(1));
                    chunks.release(at);
                }
                _ => {}
            }
            for at in [at, list[0].start, start, start.saturating_sub(1), 0] {
                let place = list.partition_point(|chunk| chunk.start <= at).max(1) - 1;
                let (want, got) = (list[place], chunks.at(at).expect("a chunk"));
                assert_eq!(
                    (got.start, got.index, got.unit),
                    (want.start, want.index, want.unit),
                    "{at}"
                );
            }
        }
    }
}
