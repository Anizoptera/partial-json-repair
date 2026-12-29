//! Typed records out of a `Read` source (NDJSON logs, a decompressor), each with the byte offset
//! where it ends, so a caller can resume, index or report damage by position.
//!
//! No second parser and no second reader: `read_chunks` blocks feed the same stream parser every other route uses, so a record
//! split across reads decodes exactly as it would whole (HLD P3). A block is read only when the
//! queue of decoded records is empty, so memory holds one block plus the open record.

use alloc::collections::VecDeque;
use std::io::Read;

use crate::read::{AzaJsonReadChunks, read_chunks};

use crate::de::{AzaJsonConverted, AzaJsonTypedFailure, convert_source};
use crate::{AzaJsonCompletion, AzaJsonParser, AzaJsonStreamItem, AzaJsonStreamParser};

/// One record as its type, and what a caller keeping the source text needs beside it.
#[derive(Clone, Debug, PartialEq)]
pub struct AzaJsonRecord<T> {
    /// The typed record.
    pub converted: AzaJsonConverted<'static, T>,
    /// The offset one past the record's end in the source.
    pub end: usize,
    /// What reading it repaired, when the parser's `diagnostics` asked for a report. With
    /// `repair_broken` off as well, a record that arrives with an empty report is JSON as written, so
    /// its own text can be forwarded unchanged: a raw control character inside a string, which
    /// changes no value and so is no repair, then refuses its record.
    pub diagnostics: crate::outcome::Report<'static>,
}

/// Iterator returned by [`AzaJsonParser::records`].
pub struct AzaJsonRecords<R, T> {
    chunks: AzaJsonReadChunks<R>,
    stream: AzaJsonStreamParser,
    read: usize,
    queue: VecDeque<AzaJsonStreamItem<'static>>,
    ended: bool,
    /// `parse_typed`'s rule: an unpaired surrogate becomes `MALFORMED_BYTE` and is listed, except under
    /// `fail_fast`, so a record reads the same through every typed door.
    replace: bool,
    _type: core::marker::PhantomData<fn() -> T>,
}

impl AzaJsonParser {
    /// Reads every top-level value from `reader` and converts each into `T` as `parse_typed` does
    /// (replaced surrogates listed), with the byte offset one past its end and the report asked for.
    ///
    /// Each item fails on its own: a record the type rejects, a refused record, or a record the
    /// source cut off arrives as an [`AzaJsonTypedFailure`] and iteration continues; a read error
    /// ends it.
    pub fn records<T: serde::de::DeserializeOwned, R: Read>(
        &self,
        reader: R,
    ) -> AzaJsonRecords<R, T> {
        // Spans supply record offsets. Configuration failure must enter the queue before a Read
        // call; otherwise an invalid selector consumes bytes and can masquerade as an I/O error.
        let mut stream = AzaJsonStreamParser::reader(Self {
            locations: true,
            ..self.clone()
        });
        let initial = stream.initial_failure();
        let ended = initial.is_some();
        AzaJsonRecords {
            chunks: read_chunks(reader),
            stream,
            read: 0,
            queue: initial.into_iter().collect(),
            ended,
            replace: !self.fail_fast,
            _type: core::marker::PhantomData,
        }
    }
}

impl<R: Read, T: serde::de::DeserializeOwned> Iterator for AzaJsonRecords<R, T> {
    type Item = Result<AzaJsonRecord<T>, AzaJsonTypedFailure<'static>>;

    fn next(&mut self) -> Option<Self::Item> {
        while self.queue.is_empty() {
            if self.ended {
                return None;
            }
            match self.chunks.next() {
                None => {
                    self.ended = true;
                    self.queue.extend(self.stream.end());
                }
                Some(Err(error)) => {
                    self.ended = true;
                    let (recovered, diagnostics) =
                        crate::stream::recover_source_tail(self.stream.end());
                    self.stream.close();
                    return Some(Err(AzaJsonTypedFailure::Io {
                        cause: error,
                        recovered,
                        diagnostics,
                    }));
                }
                Some(Ok(block)) => {
                    self.read += block.len();
                    self.queue.extend(self.stream.feed(block));
                }
            }
        }
        let item = self.queue.pop_front()?;
        Some(self.typed(item))
    }
}

impl<R, T: serde::de::DeserializeOwned> AzaJsonRecords<R, T> {
    fn typed(
        &self,
        item: AzaJsonStreamItem<'static>,
    ) -> Result<AzaJsonRecord<T>, AzaJsonTypedFailure<'static>> {
        let success = item.map_err(AzaJsonTypedFailure::Recovery)?;
        if let Some(AzaJsonCompletion { cut: Some(cut), .. }) = success.completion {
            return Err(AzaJsonTypedFailure::Cut {
                recovered: success.value,
                cut,
            });
        }
        let end = success.span.map_or(self.read, |span| span.end.offset);
        let value = success.value;
        match convert_source(value.root(), None, None, self.replace) {
            Ok(converted) => Ok(AzaJsonRecord {
                converted,
                end,
                diagnostics: success.diagnostics,
            }),
            Err(failure) => Err(AzaJsonTypedFailure::Conversion {
                failure,
                recovered: value,
            }),
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    /// A record a crash cut off costs itself, never the next one.
    #[test]
    fn a_cut_record_leaves_the_next_line_alone() {
        #[derive(Debug, PartialEq, serde::Deserialize)]
        struct Row {
            b: u8,
        }
        for cut in [
            "{\"a\":\"cut",
            "{\"a\":[1,2",
            "{\"a\":{\"x\":tr",
            "{\"a\":1,\"s\":\"x\\",
        ] {
            let source = alloc::format!(
                "{{\"b\":1}}\n{cut}\n{{\"b\":2}}\n{{\"b\":\n{{\"b\":9}}}}\n{{\"b\":3}}\n"
            );
            for split in 0..=source.len() {
                let (first, last) = source.as_bytes().split_at(split);
                let records: alloc::vec::Vec<_> = AzaJsonParser::default()
                    .records::<Row, _>(first.chain(last))
                    .map(|record| record.ok().map(|row| row.converted.value.b))
                    .collect();
                assert_eq!(
                    records,
                    [Some(1), None, Some(2), None, Some(3)],
                    "{source} at {split}"
                );
            }
        }
    }

    /// A caller forwarding each record's own text must know which ones are not JSON as written.
    #[cfg(feature = "report")]
    #[test]
    fn a_report_tells_which_records_are_json_as_written() {
        let source = "{\"b\":1}\n{'b':2}\n{\"b\":3,}\n{\"b\":\"\\ud800\"}\n{\"b\":\"\t\"}\n{\"b\":4,\"b\":5}\n";
        let parser = AzaJsonParser {
            diagnostics: crate::AzaJsonDiagnosticsMode::On,
            repair_broken: false,
            ..AzaJsonParser::default()
        };
        let written: alloc::vec::Vec<_> = parser
            .records::<serde::de::IgnoredAny, _>(source.as_bytes())
            .map(|record| {
                record.is_ok_and(|record| {
                    let report = record.diagnostics.expect("a report");
                    report.repairs.is_empty() && report.errors.is_empty()
                })
            })
            .collect();
        let judged: alloc::vec::Vec<_> = source
            .lines()
            .map(|line| serde_json::from_str::<serde::de::IgnoredAny>(line).is_ok())
            .collect();
        assert_eq!(written, judged);
    }

    #[test]
    fn records_offsets_count_encoded_bytes_at_every_split() {
        // A code unit and the lookahead that releases a root may each cross a read boundary.
        let utf8 = b"1\n2\n3\n".to_vec();
        let utf16: alloc::vec::Vec<_> = [0xff, 0xfe]
            .into_iter()
            .chain("1\n2\n3\n".encode_utf16().flat_map(u16::to_le_bytes))
            .collect();
        let utf32: alloc::vec::Vec<_> = [0xff, 0xfe, 0, 0]
            .into_iter()
            .chain(
                "1\n2\n3\n"
                    .chars()
                    .flat_map(|ch| u32::from(ch).to_le_bytes()),
            )
            .collect();
        for (source, bom, width) in [(utf8, 0, 1), (utf16, 2, 2), (utf32, 4, 4)] {
            for split in 0..=source.len() {
                let reader = source[..split].chain(&source[split..]);
                let mut records = AzaJsonParser::default().records::<u8, _>(reader);
                for id in 1..=3 {
                    let record = records.next().expect("record").expect("typed number");
                    assert_eq!(record.converted.value, id);
                    assert_eq!(record.end, bom + (usize::from(id) * 2 - 1) * width);
                }
                assert!(records.next().is_none());
            }
        }
    }
}
