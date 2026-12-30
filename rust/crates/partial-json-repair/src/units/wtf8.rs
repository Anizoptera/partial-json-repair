//! UTF-16/32 input transcoded once to WTF-8, with the map back to original byte positions.
//!
//! WTF-8 is UTF-8 that may also spell a lone surrogate (`ED A0..BF 80..BF`), so it holds every
//! UTF-16 or UTF-32 input losslessly as bytes: pairs become their canonical 4-byte scalar, lone
//! surrogates stay data (HLD: lone surrogates survive). Recovery then reads contiguous bytes
//! instead of decoding one wide unit per access, and reports keep the caller's own positions
//! through [`Transcoder::original`].

use crate::outcome::AzaJsonEncoding;
use crate::parse::AzaJsonChunk;
use crate::units::decoded::{Decoded, decode_utf8};
use alloc::{string::String, vec::Vec};

/// Stands for a unit the bytes cannot complete (a cut tail) or a UTF-32 value that is no scalar.
/// `0xFF` never occurs in WTF-8, and the UTF-8 decoder reads it as one invalid byte, so it is
/// reported as `invalid-utf8` at the original unit, as the in-place wide reader reported it.
const INVALID: u8 = 0xff;

/// Units converted at once, and how far apart runs of converted text start at least, in bytes. A
/// position is counted from the start of its run, so a lookup reads one piece, never the whole input.
const PIECE: usize = 1024;

/// One scalar or lone surrogate at the start of WTF-8 bytes.
pub(crate) fn decode(bytes: &[u8]) -> Option<Decoded> {
    if let [0xed, second @ 0xa0..=0xbf, third @ 0x80..=0xbf, ..] = *bytes {
        return Some(Decoded {
            value: 0xd000 | u32::from(second & 0x3f) << 6 | u32::from(third & 0x3f),
            width: 3,
        });
    }
    decode_utf8(bytes)
}

/// Original units before the end of `bytes`: a WTF-8 sequence is one unit (one UTF-16 unit,
/// one UTF-32 scalar) except a 4-byte scalar, which is a surrogate pair in UTF-16. Additive over
/// any split of the bytes.
fn units(bytes: &[u8], size: usize) -> usize {
    if size == 2 {
        // That one takes the byte of a cut unit for a pair.
        let cut = bytes.iter().filter(|&&byte| byte == INVALID).count();
        return partial_json_repair_kernels::utf16_units(bytes) - cut;
    }
    bytes.iter().filter(|&byte| byte & 0xc0 != 0x80).count()
}

/// WTF-8 spelling of a scalar or a surrogate, on the stack (one call per input unit).
pub(crate) fn encode(value: u32) -> ([u8; 4], usize) {
    let mut bytes = [0; 4];
    let len = match char::from_u32(value) {
        Some(character) => character.encode_utf8(&mut bytes).len(),
        // Only surrogates reach here: callers pass UTF-16 units or checked UTF-32 scalars.
        None => {
            bytes[..3].copy_from_slice(&[
                0xed,
                0x80 | (value >> 6 & 0x3f) as u8,
                0x80 | (value & 0x3f) as u8,
            ]);
            3
        }
    };
    (bytes, len)
}

/// Streaming transcoder of declared UTF-16/32 into a WTF-8 buffer the caller owns, plus the map
/// from logical buffer offsets (never reset by release) to original byte offsets.
///
/// Held back until the next unit decides them: a partial unit, and in UTF-16 a high surrogate,
/// which a following low surrogate turns into one scalar. [`Self::finish`] flushes both once
/// input ends.
/// Where a stretch of the buffer came from: bytes copied as received (`raw`), or units transcoded.
/// Runs exist because one buffer can hold both (a stream mixing byte and UTF-16 chunks): raw
/// bytes keep strict UTF-8 decoding and count one position per byte, transcoded bytes count
/// original units. Converted text starts a new one every [`PIECE`] too: the conversion knows both
/// offsets there, so no pass has to count them.
#[derive(Clone, Copy, Debug)]
struct Run {
    at: usize,
    original: usize,
    raw: bool,
}

#[derive(Clone, Debug)]
pub(crate) struct Transcoder {
    /// 2: transcoded bytes count UTF-16 units (a 4-byte scalar is a pair); 4: UTF-32 scalars.
    size: usize,
    /// Original positions per counted unit: `size` bytes for a declared stream; 1 for a mixed
    /// stream, whose positions count bytes and UTF-16 units alike.
    per_unit: usize,
    little: bool,
    partial: [u8; 4],
    partial_len: usize,
    high: Option<u32>,
    /// Origin runs by logical offset (never reset by release); never empty, and `runs[0]` starts
    /// at the buffer's first retained byte.
    runs: Vec<Run>,
    /// Original bytes the buffer represents; caps a position after a cut final unit, whose
    /// stand-in byte counts a whole unit.
    total: usize,
    /// Original offsets of live positions in released bytes, sorted by logical offset. Released
    /// bytes cannot be recounted and the map is not linear, so each position live state can still
    /// report is resolved while its bytes exist; rebuilt from the live set at every release, so it
    /// never outgrows what reports, selection and open roots reference.
    pins: Vec<(usize, usize)>,
    /// Where the stream switched to WTF-8. Offsets before it were released while positions
    /// counted one per unit, so an unpinned one maps to itself.
    switched: usize,
}

impl Transcoder {
    /// Stands in the text for a unit that is no character: no other byte of WTF-8 has this value.
    pub(crate) const INVALID: u8 = INVALID;

    pub(crate) fn new(encoding: AzaJsonEncoding) -> Self {
        use AzaJsonEncoding as E;
        let (size, little) = match encoding {
            E::Utf16Be => (2, false),
            E::Utf16Le => (2, true),
            E::Utf32Be => (4, false),
            E::Utf32Le => (4, true),
        };
        Self::with(size, size, little, 0, false)
    }

    /// A stream that mixes byte and UTF-16 chunks, switched to WTF-8 at logical offset `start`,
    /// where positions so far counted one per unit. Byte and text chunks are copied raw; UTF-16
    /// chunks are transcoded, and a pair split across chunks still becomes one scalar.
    pub(crate) fn mixed(start: usize, raw: bool) -> Self {
        Self::with(2, 1, false, start, raw)
    }

    fn with(size: usize, per_unit: usize, little: bool, start: usize, raw: bool) -> Self {
        Self {
            size,
            per_unit,
            little,
            partial: [0; 4],
            partial_len: 0,
            high: None,
            runs: alloc::vec![Run {
                at: start,
                original: start,
                raw
            }],
            total: start,
            pins: Vec::new(),
            switched: start,
        }
    }

    /// Takes `retained`, already in the buffer, as the first raw run: a byte stream that starts
    /// mixing keeps its bytes in place instead of copying them.
    pub(crate) fn adopt(&mut self, retained: &[u8]) {
        debug_assert!(self.runs[0].raw && self.total == self.start());
        self.total += retained.len();
    }

    /// Takes `bytes`, already WTF-8 and already in the buffer, as transcoded UTF-16: text this crate
    /// decoded once is adopted as it is instead of round-tripping through code units.
    #[cfg(feature = "normalize-json")]
    pub(crate) fn adopt_transcoded(&mut self, bytes: &[u8]) {
        debug_assert!(!self.runs[0].raw && self.total == self.start());
        for (nth, piece) in bytes.chunks(PIECE).enumerate() {
            self.open_run(nth * PIECE, false);
            self.total += self.per_unit * units(piece, self.size);
        }
    }

    /// Logical offset of the first retained byte.
    pub(crate) fn start(&self) -> usize {
        self.runs[0].at
    }

    /// Whether logical offset `at` lies in bytes copied as received, which decode as strict
    /// UTF-8: `ED A0 80` there is malformed input, not a surrogate.
    pub(crate) fn raw(&self, at: usize) -> bool {
        self.runs[self.run(at)].raw
    }

    /// Whether every byte of `bytes`, which begin at logical offset `from`, belongs to a character or a
    /// lone surrogate, so that lead bytes alone tell how many units they are.
    pub(crate) fn spells(&self, bytes: &[u8], from: usize) -> bool {
        partial_json_repair_kernels::utf8_text(bytes).is_some()
            || !bytes.contains(&INVALID)
                && self.runs[self.run(from)..]
                    .iter()
                    .take_while(|run| run.at < from + bytes.len())
                    .all(|run| !run.raw)
    }

    /// One scalar or lone surrogate at the start of `bytes`, which begin at logical offset `at`.
    pub(crate) fn decode(&self, bytes: &[u8], at: usize) -> Option<Decoded> {
        match self.raw(at) {
            true => decode_utf8(bytes),
            false => decode(bytes),
        }
    }

    fn run(&self, at: usize) -> usize {
        self.runs
            .partition_point(|run| run.at <= at)
            .saturating_sub(1)
    }

    /// Original byte offset of logical buffer offset `at`; `bytes` is the whole retained buffer.
    pub(crate) fn original(&self, bytes: &[u8], at: usize) -> usize {
        let start = self.start();
        if at < start {
            return match self.pins.binary_search_by_key(&at, |&(logical, _)| logical) {
                Ok(i) => self.pins[i].1,
                Err(_) if at < self.switched => at,
                Err(_) => {
                    debug_assert!(false, "released position {at} was not live at release");
                    self.runs[0].original
                }
            };
        }
        let run = self.runs[self.run(at)];
        let counted = &bytes[run.at - start..(at - start).min(bytes.len())];
        let counted = match run.raw {
            true => counted.len(),
            false => self.per_unit * units(counted, self.size),
        };
        (run.original + counted).min(self.total)
    }

    /// Append one chunk. Text and UTF-16 chunks inside a declared stream join it as the scalars
    /// they spell; a UTF-16 lone surrogate is no UTF-32 scalar, so it reads as a malformed unit.
    pub(crate) fn push(&mut self, output: &mut Vec<u8>, input: AzaJsonChunk<'_>) {
        match input {
            AzaJsonChunk::Bytes(bytes) if self.per_unit == 1 => self.raw_extend(output, bytes),
            AzaJsonChunk::Text(text) if self.per_unit == 1 => {
                self.raw_extend(output, text.as_bytes())
            }
            AzaJsonChunk::Bytes(mut bytes) => {
                // Whole units of a file, some at a time; one cut between two chunks goes byte by byte.
                while self.size == 2 && self.partial_len == 0 && bytes.len() >= 2 {
                    let mut units = [0; 512];
                    let pairs = bytes.as_chunks::<2>().0;
                    let len = pairs.len().min(units.len());
                    for (unit, &pair) in units.iter_mut().zip(pairs) {
                        *unit = match self.little {
                            true => u16::from_le_bytes(pair),
                            false => u16::from_be_bytes(pair),
                        };
                    }
                    self.units(output, &units[..len]);
                    bytes = &bytes[2 * len..];
                }
                if self.size == 4 && self.partial_len == 0 {
                    bytes = self.characters(output, bytes);
                }
                for &byte in bytes {
                    self.partial[self.partial_len] = byte;
                    self.partial_len += 1;
                    if self.partial_len == self.size {
                        self.partial_len = 0;
                        let unit = &self.partial[..self.size];
                        let value = match self.little {
                            true => unit.iter().rev().fold(0, |v, &b| v << 8 | u32::from(b)),
                            false => unit.iter().fold(0, |v, &b| v << 8 | u32::from(b)),
                        };
                        self.unit(output, value);
                    }
                }
            }
            AzaJsonChunk::Text(text) => {
                self.cut(output);
                text.chars().for_each(|c| self.unit_scalar(output, c));
            }
            AzaJsonChunk::Utf16(units) => {
                self.cut(output);
                match self.size {
                    2 => self.units(output, units),
                    _ => char::decode_utf16(units.iter().copied()).for_each(|c| match c {
                        Ok(c) => self.unit_scalar(output, c),
                        Err(_) => self.emit(output, &[INVALID], 4),
                    }),
                }
            }
        }
    }

    /// End of input: a held high surrogate is lone, and a partial unit is a cut one.
    pub(crate) fn finish(&mut self, output: &mut Vec<u8>) {
        self.cut(output);
        self.flush_high(output);
    }

    /// Whether received input still waits to be emitted: a partial unit or a high surrogate.
    pub(crate) fn holding(&self) -> bool {
        self.partial_len > 0 || self.high.is_some()
    }

    /// Original bytes received so far, held ones included: where the next chunk begins in the
    /// caller's coordinates, even while a partial unit or a high surrogate waits to be decided.
    pub(crate) fn received(&self) -> usize {
        self.total + self.partial_len + self.per_unit * usize::from(self.high.is_some())
    }

    /// The oldest released position live state still references, if any.
    pub(crate) fn oldest_pin(&self) -> Option<usize> {
        self.pins.first().map(|&(logical, _)| logical)
    }

    /// Releases the first `count` bytes of `bytes` (the retained buffer before draining);
    /// `live` are the logical positions live state can still report.
    pub(crate) fn release(
        &mut self,
        bytes: &[u8],
        count: usize,
        live: impl Iterator<Item = usize>,
    ) {
        if count == 0 {
            return;
        }
        let start = self.start() + count;
        let mut pins: Vec<_> = live
            .filter(|&at| at < start)
            .map(|at| (at, self.original(bytes, at)))
            .collect();
        pins.sort_unstable();
        pins.dedup();
        self.pins = pins;
        let original = self.original(bytes, start);
        let kept = self.run(start);
        let raw = self.runs[kept].raw;
        self.runs.drain(..kept);
        self.runs[0] = Run {
            at: start,
            original,
            raw,
        };
    }

    fn unit_scalar(&mut self, output: &mut Vec<u8>, c: char) {
        self.flush_high(output);
        let width = match self.size {
            2 => self.per_unit * c.len_utf16(),
            _ => 4,
        };
        self.emit(output, c.encode_utf8(&mut [0; 4]).as_bytes(), width);
    }

    fn unit(&mut self, output: &mut Vec<u8>, value: u32) {
        if self.size == 4 {
            match char::from_u32(value) {
                Some(c) => self.unit_scalar(output, c),
                None => self.emit(output, &[INVALID], 4),
            }
            return;
        }
        match value {
            0xd800..0xdc00 => {
                self.flush_high(output);
                self.high = Some(value);
            }
            0xdc00..0xe000 => match self.high.take() {
                Some(high) => {
                    let (bytes, len) = encode(0x10000 + ((high - 0xd800) << 10 | (value - 0xdc00)));
                    self.emit(output, &bytes[..len], 2 * self.per_unit);
                }
                None => self.lone(output, value),
            },
            _ => {
                self.flush_high(output);
                self.lone(output, value);
            }
        }
    }

    /// One BMP unit (a lone surrogate included) spelled as itself.
    fn lone(&mut self, output: &mut Vec<u8>, value: u32) {
        let (bytes, len) = encode(value);
        self.emit(output, &bytes[..len], self.per_unit);
    }

    /// The characters of a UTF-32 file up to a value that is none: what is left of it.
    fn characters<'b>(&mut self, output: &mut Vec<u8>, mut bytes: &'b [u8]) -> &'b [u8] {
        loop {
            let (mut text, mut len, mut count) = ([0; PIECE], 0, 0);
            for &unit in bytes.as_chunks::<4>().0.iter().take(PIECE / 4) {
                let value = match self.little {
                    true => u32::from_le_bytes(unit),
                    false => u32::from_be_bytes(unit),
                };
                let Some(character) = char::from_u32(value) else {
                    break;
                };
                len += character.encode_utf8(&mut text[len..]).len();
                count += 1;
            }
            if count == 0 {
                return bytes;
            }
            self.emit(output, &text[..len], 4 * count);
            bytes = &bytes[4 * count..];
        }
    }

    /// UTF-16 units, all but a half of a pair that stands alone taken in runs.
    fn units(&mut self, output: &mut Vec<u8>, mut units: &[u16]) {
        while !units.is_empty() {
            if self.high.is_none() {
                let push = partial_json_repair_kernels::push_utf16;
                units = &units[self.pieces(output, units, Vec::len, push)..];
            }
            if let Some((&unit, rest)) = units.split_first() {
                self.unit(output, unit.into());
                units = rest;
            }
        }
    }

    /// The first of `units`, up to a half of a pair that stands alone, in text that so stays text:
    /// how many were taken.
    pub(crate) fn text(&mut self, output: &mut String, units: &[u16]) -> usize {
        let push = partial_json_repair_kernels::push_utf16_text;
        self.pieces(output, units, String::len, push)
    }

    fn pieces<T>(
        &mut self,
        output: &mut T,
        units: &[u16],
        len: impl Fn(&T) -> usize,
        push: impl Fn(&mut T, &[u16]) -> usize,
    ) -> usize {
        let mut taken = 0;
        while taken < units.len() {
            self.open_run(len(output), false);
            let piece = &units[taken..units.len().min(taken + PIECE)];
            // A pair cut by the edge of a piece starts the next one.
            let now = push(output, piece);
            if now == 0 {
                break;
            }
            self.total += self.per_unit * now;
            taken += now;
        }
        taken
    }

    fn flush_high(&mut self, output: &mut Vec<u8>) {
        if let Some(high) = self.high.take() {
            self.lone(output, high);
        }
    }

    /// A partial unit becomes a cut one; a high surrogate held before it is lone and goes first.
    fn cut(&mut self, output: &mut Vec<u8>) {
        if self.partial_len > 0 {
            self.flush_high(output);
            let width = self.partial_len;
            self.partial_len = 0;
            self.emit(output, &[INVALID], width);
        }
    }

    /// Bytes copied as received in a mixed stream: a held high surrogate before them is lone.
    fn raw_extend(&mut self, output: &mut Vec<u8>, bytes: &[u8]) {
        self.flush_high(output);
        self.open_run(output.len(), true);
        output.extend_from_slice(bytes);
        self.total += bytes.len();
    }

    /// Starts a run at the buffer end unless the last one has this origin and, for converted text,
    /// started less than a piece ago.
    fn open_run(&mut self, len: usize, raw: bool) {
        let at = self.start() + len;
        let last = self.runs.last_mut().expect("runs are never empty");
        if last.raw == raw && (raw || at - last.at < PIECE) {
            return;
        }
        match last.at == at {
            true => last.raw = raw,
            false => self.runs.push(Run {
                at,
                original: self.total,
                raw,
            }),
        }
    }

    fn emit(&mut self, output: &mut Vec<u8>, bytes: &[u8], original: usize) {
        self.open_run(output.len(), false);
        output.extend_from_slice(bytes);
        self.total += original;
    }
}
