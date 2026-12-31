//! Retain stream input and map the compacted window back to original chunks.

use super::encoding::Declaration;
use super::storage::Storage;
use crate::parse::{AzaJsonChunk, Chunks, DroppedPlace, LineColumn, StreamInput};
use crate::report::AzaJsonUnit;
use crate::units::Units;
use alloc::vec::Vec;
use partial_json_repair_kernels::Seen;

/// All delivery modes share chunk boundaries and release accounting.
#[derive(Default)]
pub(crate) struct Buffer {
    buffer: Storage,
    #[cfg(feature = "report")]
    metrics: Option<alloc::boxed::Box<crate::AzaJsonBufferMetrics>>,
    chunks: Chunks,
    /// The places before `start` a caller may still be told of, in order.
    dropped: Vec<DroppedPlace>,
    /// The input is one text, not caller-supplied chunks: no boundary history is needed, and every
    /// position counts this unit.
    contiguous: Option<AzaJsonUnit>,
    chunk_open: bool,
    start: usize,
    origin: LineColumn,
    /// From here on, counted as `start` is, the held text has neither a line break nor a character that
    /// is not ASCII: whoever appended it saw every byte, so nobody has to count its lines.
    level_from: usize,
    declaration: Declaration,
    /// `!` of the length `bytes` exposes: 0 while a byte-order mark is undecided, else everything.
    /// Inverted so the derived `Default` (0) exposes everything.
    hidden: usize,
}

impl Buffer {
    #[cfg(feature = "report")]
    pub(super) fn enable_metrics(&mut self) {
        if self.metrics.is_none() {
            self.metrics = Some(alloc::boxed::Box::default());
            self.observe_metrics(false);
        }
    }

    #[cfg(feature = "report")]
    pub(super) fn metrics(&self) -> Option<&crate::AzaJsonBufferMetrics> {
        self.metrics.as_deref()
    }

    fn observe_metrics(&mut self, releasing: bool) {
        #[cfg(feature = "report")]
        if let Some(metrics) = &mut self.metrics {
            let bytes = self.buffer.retained_bytes();
            metrics.compactions += usize::from(releasing && bytes < metrics.retained_bytes);
            metrics.retained_bytes = bytes;
            metrics.peak_retained_bytes = metrics.peak_retained_bytes.max(bytes);
        }
        #[cfg(not(feature = "report"))]
        let _ = releasing;
    }

    /// Releases the storage and keeps what was counted.
    #[cfg(feature = "report")]
    pub(super) fn clear(&mut self) {
        let metrics = self.metrics.take();
        *self = Self {
            metrics,
            ..Self::default()
        };
        self.observe_metrics(true);
    }

    #[cfg(any(feature = "select", all(feature = "serde", feature = "std")))]
    pub(crate) fn contiguous(unit: AzaJsonUnit) -> Self {
        Self {
            contiguous: Some(unit),
            ..Self::default()
        }
    }

    /// What was counted, for a caller who asked.
    #[cfg(feature = "report")]
    pub(super) fn take_metrics(
        &mut self,
    ) -> Option<alloc::boxed::Box<crate::AzaJsonBufferMetrics>> {
        self.metrics.take()
    }

    #[cfg(test)]
    pub(super) fn chunk_records(&self) -> usize {
        self.chunks.kept_bytes()
    }

    /// Append the chunk to the one contiguous buffer that is read. Copying each byte once is
    /// cheaper than reading carry and chunk through a join on every access, and gives kernels the
    /// contiguous slices they need; consumed bytes leave at the next release.
    pub(crate) fn begin(&mut self, chunk: AzaJsonChunk<'_>, final_slice: bool) {
        self.declaration.append(chunk);
        self.widen();
        self.expose();
        self.record(chunk, final_slice);
        self.buffer.append(chunk, self.start);
        self.level_from = self.received();
        self.observe_metrics(false);
    }

    /// Appends valid text to decided UTF-8 text storage with no metrics and no split character held,
    /// where `begin`'s declaration, widen and expose steps all do nothing; `false` (nothing changed)
    /// for any other state.
    pub(crate) fn append_plain_text(&mut self, text: &str, final_slice: bool) -> bool {
        if !self.declaration.is_utf8() || self.metered() || !self.buffer.takes_text() {
            return false;
        }
        // The boundary is read from the storage end before the chunk lands, as `begin` does.
        self.record(AzaJsonChunk::Text(text), final_slice);
        self.buffer.push_text(text);
        self.level_from = self.received();
        true
    }

    /// Whether nothing but layout is held behind the first `read` bytes, and a chunk may go by.
    #[inline]
    pub(super) fn stands_between(&self, read: usize) -> bool {
        !self.chunk_open
            // The first chunk decides: a value that begins with a bracket carries no mark.
            && (self.declaration.ready() || self.unfed())
            && self.declaration.declared().is_none()
            && !self.metered()
            && !matches!(self.buffer, Storage::Wtf8(..))
            && self.contiguous.is_none()
            && self.bytes()[read..].iter().all(u8::is_ascii_whitespace)
    }

    /// Waiting for the next chunk must neither hold a larger allocation nor change metrics.
    pub(super) fn can_wait_between(&self, end: usize) -> bool {
        end == self.bytes().len() && self.chunks.keeps_room() && self.stands_between(end)
    }

    /// Lets go of all that is held, and of `chunk` without holding it: all of it was read, as `text`,
    /// which takes `place` lines and units.
    pub(super) fn pass(&mut self, chunk: AzaJsonChunk<'_>, text: &str, place: (usize, usize)) {
        self.declaration.append(chunk);
        debug_assert!(self.declaration.ready(), "a bracket is no encoding mark");
        self.expose();
        let held = self.buffer.bytes().len();
        if held > 0 {
            self.release(held, false);
        }
        self.origin.advance_by(place);
        self.start += text.len();
        self.chunks.complete += 1;
    }

    /// Whether no chunk was taken in or passed over.
    pub(super) fn unfed(&self) -> bool {
        self.chunks.complete == 0 && !self.chunk_open
    }

    /// Whether whole chunks can go to [`Self::push_open`]: how the text is encoded is decided and no
    /// chunk stands half received.
    pub(super) fn takes_open(&self) -> bool {
        self.declaration.is_utf8() && !self.metered() && !self.chunk_open
    }

    /// Where in the stream's text the held text ends.
    #[inline]
    pub(super) fn received(&self) -> usize {
        self.start + self.buffer.bytes().len()
    }

    /// Appends one whole chunk where [`Self::takes_open`] held (`Storage::push_open`), if it ends
    /// before `to`. Inlined, as what it calls is: three calls cost a token a third of what it takes.
    #[inline(always)]
    pub(super) fn push_open(&mut self, chunk: AzaJsonChunk<'_>, to: usize) -> Option<Seen> {
        let start = self.received();
        if start + chunk.len() >= to {
            return None;
        }
        let seen = self.buffer.push_open(chunk)?;
        if !seen.is_ascii() || seen.breaks() {
            self.level_from = self.received();
        }
        self.record_whole(start, chunk.len());
        Some(seen)
    }

    /// [`Self::push_open`] for UTF-16 of no more than `N` units: what stands in the text it became, and
    /// how long that is.
    pub(super) fn push_units<const N: usize>(
        &mut self,
        chunk: AzaJsonChunk<'_>,
        to: usize,
    ) -> Option<(Seen, usize)> {
        // A unit takes three bytes at most, and so does the half of a pair that waited for it.
        let most = 3 * (chunk.len() + 1);
        let from = self.buffer.bytes().len();
        let fits = chunk.len() < N && self.start + from + most < to;
        if !fits
            || !matches!(
                (&self.buffer, chunk),
                (Storage::Wtf8(..), AzaJsonChunk::Utf16(_))
            )
        {
            return None;
        }
        self.record(chunk, true);
        self.buffer.append(chunk, self.start);
        let new = &self.buffer.bytes()[from..];
        let mut copied = [[0; 3]; N];
        let seen = partial_json_repair_kernels::copy_seen(copied.as_flattened_mut(), new);
        let (seen, len) = (seen.unwrap_or(Seen::UNKNOWN), new.len());
        if !seen.is_ascii() || seen.breaks() {
            self.level_from = self.received();
        }
        Some((seen, len))
    }

    /// Notes one whole chunk of `len` bytes at `start` of the stream whose text is owed
    /// ([`Self::settle`]).
    #[inline(always)]
    pub(super) fn owe(&mut self, start: usize, len: usize) {
        debug_assert!(self.takes_open());
        self.record_whole(start, len);
    }

    /// The text of the chunks that were owed.
    pub(super) fn settle(&mut self, text: &[u8]) {
        self.buffer.settle(text);
        self.level_from = self.received();
    }

    /// Appends one whole chunk that [`Self::takes_as_it_came`] took, and which decides nothing.
    #[inline]
    pub(super) fn keep(&mut self, chunk: AzaJsonChunk<'_>) {
        let start = self.received();
        self.buffer.keep(chunk);
        self.level_from = self.received();
        self.record_whole(start, chunk.len());
    }

    /// Whether `chunk` comes as all the text before it did.
    #[inline]
    pub(super) fn takes_as_it_came(&self, chunk: AzaJsonChunk<'_>) -> bool {
        self.buffer.takes_as_it_came(chunk)
    }

    /// Whether what is held came as text, so it holds no part of a character.
    pub(super) fn holds_text(&self) -> bool {
        self.buffer.takes_text()
    }

    /// A whole chunk starts at `start`.
    #[inline]
    fn record_whole(&mut self, start: usize, len: usize) {
        if self.contiguous.is_none() {
            self.chunks.note_whole(start, len);
        }
    }

    /// Whether buffer metrics are on: every append then updates them.
    #[inline]
    fn metered(&self) -> bool {
        #[cfg(feature = "report")]
        return self.metrics.is_some();
        #[cfg(not(feature = "report"))]
        false
    }

    /// Once a UTF-16 or UTF-32 mark is decided, storage reads as that encoding. Nothing was
    /// scanned before (recovery waits on an undecided mark), so no index has to move.
    fn widen(&mut self) {
        if let Some(encoding) = self.declaration.declared() {
            self.buffer.widen(encoding);
        }
    }

    /// End of input decides a mark that a longer one could still have extended.
    pub(crate) fn settle_declaration(&mut self) {
        self.declaration.settle();
        self.widen();
        self.expose();
        self.buffer.finish();
    }

    /// Where unit `at` begins in the coordinates chunk boundaries use: wide input keys its chunks
    /// by byte offset (a unit belongs to the chunk holding its first byte), any other by unit.
    fn key(&self, at: usize) -> usize {
        match self.buffer.units() {
            Units::Wtf8(bytes, transcoder, _) => transcoder.original(bytes, at),
            _ => at,
        }
    }

    fn record(&mut self, chunk: AzaJsonChunk<'_>, final_slice: bool) {
        if self.contiguous.is_some() {
            return;
        }
        if !self.chunk_open {
            // A declared stream may still hold this chunk's first bytes undecided (half a unit,
            // a high surrogate); its boundary is where those bytes began, not the emitted end.
            let start = match self.buffer.units() {
                Units::Wtf8(_, transcoder, _) => transcoder.received(),
                _ => self.key(self.start + self.buffer.units().len()),
            };
            if final_slice && chunk.unit() == AzaJsonUnit::Byte && !chunk.is_empty() {
                return self.chunks.note_whole(start, chunk.len());
            }
            self.chunks.note(start, chunk.unit());
        }
        self.chunk_open = !final_slice;
        if final_slice {
            self.chunks.complete += 1;
        }
    }

    /// All that is held, as it is stored.
    #[cfg(feature = "select")]
    pub(super) fn units(&self) -> Units<'_> {
        self.buffer.units()
    }

    /// The readable units as stored bytes (see `Storage::bytes`): none while a byte-order mark is
    /// undecided (`[fe]` may begin UTF-16), because deciding it re-reads storage from the start,
    /// as `source` reports nothing ready then.
    pub(crate) fn bytes(&self) -> &[u8] {
        let all = self.buffer.bytes();
        &all[..(!self.hidden).min(all.len())]
    }

    const fn expose(&mut self) {
        self.hidden = !if self.declaration.ready() {
            usize::MAX
        } else {
            0
        };
    }

    pub(crate) fn source(&self, ending: bool) -> StreamInput<'_> {
        let input = self.buffer.units();
        let ready = self.declaration.ready();
        StreamInput {
            input,
            ready: if !ready {
                0
            } else if ending {
                input.len()
            } else {
                input.ready_len()
            },
            chunks: &self.chunks,
            dropped: &self.dropped,
            start: self.start,
            unit: self.contiguous.unwrap_or(AzaJsonUnit::Byte),
            origin: self.origin,
        }
    }

    /// Works out the places the caller may still be told of, before their text goes with the first
    /// `units`. `wanted` counts from the text held now, so places dropped before are below zero;
    /// `true`: with the line and the text around it.
    pub(crate) fn keep_places(&mut self, units: usize, mut wanted: Vec<(usize, bool)>) {
        if wanted.is_empty() {
            return self.dropped.clear();
        }
        wanted.sort_unstable_by_key(|&(at, refused)| (at.cast_signed(), !refused));
        wanted.dedup_by_key(|&mut (at, _)| at);
        let held = wanted.partition_point(|&(at, _)| at.cast_signed() < 0);
        let start = self.start;
        self.dropped.retain(|place| {
            let at = place.at.wrapping_sub(start).cast_signed();
            wanted[..held]
                .binary_search_by_key(&at, |&(at, _)| at.cast_signed())
                .is_ok()
        });
        let gone = held + wanted[held..].partition_point(|&(at, _)| at < units);
        let mut dropped = core::mem::take(&mut self.dropped);
        self.source(false)
            .keep_places(&wanted[held..gone], &mut dropped);
        self.dropped = dropped;
    }

    /// Drops the first `units`, which nothing reads again. `checked`: they are known to be UTF-8.
    pub(crate) fn release(&mut self, units: usize, checked: bool) {
        let uneven = self.level_from.saturating_sub(self.start).min(units);
        self.origin.advance(self.buffer.units(), uneven, checked);
        self.origin.advance_level(units - uneven);
        self.buffer.release(units, core::iter::empty());
        self.observe_metrics(true);
        self.start += units;
        // A declared stream can keep live positions below `start` whose unit began in an earlier
        // chunk than the bytes that completed it; those chunks must survive the reset.
        // Held input (half a unit, a high surrogate awaiting its pair) has no buffer bytes yet but
        // still belongs to the chunk it arrived in, so an empty buffer alone retains nothing only
        // when the transcoder holds nothing either.
        let oldest = match self.buffer.units() {
            Units::Wtf8(_, transcoder, _) => transcoder.oldest_pin(),
            _ => None,
        };
        let holding = self.buffer.holding();
        if self.buffer.units().len() == 0 && oldest.is_none() && !holding {
            return self.chunks.clear(self.chunk_open);
        }
        self.chunks.release(self.key(oldest.unwrap_or(self.start)));
    }
}

#[cfg(test)]
mod tests {
    use super::Buffer;

    #[test]
    fn a_short_closing_feed_fits_after_full_chunks() {
        fn chunk(text: &str, bytes: bool) -> super::AzaJsonChunk<'_> {
            if bytes {
                text.as_bytes().into()
            } else {
                text.into()
            }
        }
        for size in [1024, 1792, 4096] {
            let block = "a".repeat(size);
            let first = alloc::format!("{{\"s\":[\"{}", &block[7..]);
            for bytes in [false, true] {
                let mut input = Buffer::default();
                input.begin(chunk(&first, bytes), true);
                for _ in 1..8 {
                    input.push_open(chunk(&block, bytes), usize::MAX).unwrap();
                }
                let capacity = |b: &Buffer| match &b.buffer {
                    super::Storage::Text(s) => s.capacity(),
                    super::Storage::Bytes(s) => s.capacity(),
                    super::Storage::Wtf8(..) => unreachable!(),
                };
                let before = capacity(&input);
                input.push_open(chunk("\"]}", bytes), usize::MAX).unwrap();
                assert_eq!(capacity(&input), before, "doubled at the final closer");
                assert_eq!(&input.bytes()[size * 8..], b"\"]}");
            }
        }
    }

    #[cfg(feature = "report")]
    #[test]
    fn metrics_follow_retained_bytes_and_late_enable_is_idempotent() {
        use super::Storage;
        let mut buffer = Buffer {
            buffer: Storage::Bytes(alloc::vec![65, 66]),
            ..Default::default()
        };
        buffer.enable_metrics();
        assert_eq!(buffer.metrics().expect("enabled").retained_bytes, 2);
        buffer.enable_metrics();
        buffer.release(1, false);
        let metrics = buffer.metrics().expect("enabled");
        assert_eq!(
            (
                metrics.retained_bytes,
                metrics.peak_retained_bytes,
                metrics.compactions
            ),
            (1, 2, 1)
        );
        buffer.clear();
        let metrics = buffer.metrics().expect("enabled");
        assert_eq!(
            (
                metrics.retained_bytes,
                metrics.peak_retained_bytes,
                metrics.compactions
            ),
            (0, 2, 2)
        );
    }

    #[cfg(feature = "serde")]
    #[test]
    fn reader_coordinates_never_accumulate_read_boundaries() {
        use crate::{AzaJsonParser, stream::ValueStream};
        let mut stream = ValueStream::new(AzaJsonParser {
            locations: true,
            ..AzaJsonParser::default()
        });
        let records = |stream: &ValueStream| stream.held.as_ref().map(|held| held.chunk_records());
        stream.held.as_mut().expect("open").hold_records();
        // Include reads that emit no value, so delivery cannot secretly own boundary retirement.
        for chunk in ["{\"text\":\"", "a", "b", "c", "\"}\n", "[1]\n", "[2]\n"] {
            for item in stream.feed(chunk) {
                // One of many read together tells its end alone (`Run::last_end`).
                if let Some(span) = item.expect("root").span {
                    assert_eq!((span.start.chunk(), span.end.chunk()), (None, None));
                }
            }
            assert_eq!(records(&stream), Some(0));
        }
    }

    #[test]
    fn fixed_byte_chunks_need_no_index() {
        let mut buffer = Buffer::default();
        for _ in 0..1024 {
            buffer.begin("abcd".into(), true);
        }
        buffer.begin("ab".into(), true);
        assert_eq!(buffer.chunks.kept_bytes(), 0);
        for at in [0, 3, 4, 4095, 4096, 4097] {
            let held = buffer.chunks.at(at).unwrap();
            assert_eq!((held.index, held.start), (at / 4, at / 4 * 4));
        }
        buffer.begin("".into(), true);
        buffer.begin("z".into(), false);
        buffer.begin("z".into(), true);
        buffer.release(3333, false);
        for (at, index, start) in [(3333, 833, 3332), (4097, 1024, 4096), (4099, 1026, 4098)] {
            let held = buffer.chunks.at(at).unwrap();
            assert_eq!((held.index, held.start), (index, start));
        }
    }

    #[test]
    fn released_position_history_returns_excess_capacity() {
        let mut buffer = Buffer::default();
        // A variable feed needs explicit positions, even when equal feeds fit in one run.
        for chunk in ["x", "xx"].into_iter().cycle().take(256) {
            buffer.begin(chunk.into(), true);
        }
        let peak = buffer.chunks.kept_bytes();
        buffer.release(384, false);
        assert!(
            buffer.chunks.kept_bytes() < peak,
            "released history must release its allocation"
        );
    }

    #[test]
    fn a_string_too_long_to_keep_does_not_retain_every_chunk_boundary() {
        use crate::stream::ValueStream;
        use crate::{AzaJsonChunk, AzaJsonDiagnosticsMode, AzaJsonParser};
        for diagnostics in [AzaJsonDiagnosticsMode::Off, AzaJsonDiagnosticsMode::On] {
            let mut stream = ValueStream::new(AzaJsonParser {
                diagnostics,
                locations: true,
                max_retained: core::num::NonZeroUsize::new(64).expect("positive"),
                ..AzaJsonParser::default()
            });
            for prefix in ["{", "\"a\"", ":\""] {
                assert_eq!(stream.feed(prefix).count(), 0);
            }
            let records =
                |stream: &ValueStream| stream.held.as_ref().map(|held| held.chunk_records());
            // Each takes a run of its own here, as the units take turns.
            let mut most = 0;
            for chunk in 1..=20_480 {
                let input = if chunk % 2 == 0 {
                    AzaJsonChunk::Utf16(&[120])
                } else {
                    AzaJsonChunk::Text("x")
                };
                assert_eq!(stream.feed(input).count(), 0);
                most = most.max(records(&stream).expect("held"));
            }
            assert!(most < 10_000 * 36, "{most} bytes");
            let item = stream.end().next().expect("root").expect("recovered");
            let span = item.span.expect("requested span");
            assert_eq!((span.start.chunk(), span.start.offset), (Some(0), 0));
            assert_eq!((span.end.chunk(), span.end.offset), (Some(20_482), 1));
            assert_eq!(span.start.unit, crate::report::AzaJsonUnit::Byte);
            assert_eq!(span.end.unit, crate::report::AzaJsonUnit::Utf16);
        }
    }

    /// Empty input must not buy unbounded retained metadata; inspect the owner rather than mock
    /// an allocator or infer retained memory from process-wide measurements.
    #[test]
    fn empty_chunks_keep_storage_bounded_and_original_chunk_numbers() {
        let mut buffer = Buffer::default();
        buffer.begin("[".into(), true);
        buffer.begin("".into(), true);
        let kept = buffer.chunks.kept_bytes();
        for _ in 0..1024 {
            buffer.begin("".into(), true);
        }
        assert_eq!(buffer.chunks.kept_bytes(), kept);
        assert_eq!(
            buffer
                .source(false)
                .chunks
                .at(usize::MAX)
                .expect("boundary")
                .index,
            1025
        );
        buffer.begin("]".into(), true);
        assert_eq!(
            buffer
                .source(false)
                .chunks
                .at(usize::MAX)
                .expect("boundary")
                .index,
            1026
        );
    }
}
