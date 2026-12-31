//! `Read` and foreign byte containers reach the same stream parser as every other chunk source.

use partial_json_repair::{AzaJsonBytes, AzaJsonStreamFailure, parse_stream, read_chunks};
use std::io::{self, Read};

/// Hands out `data` a few bytes per read, then fails: a socket that drops mid-record.
struct Dropping<'a>(&'a [u8]);

impl Read for Dropping<'_> {
    fn read(&mut self, out: &mut [u8]) -> io::Result<usize> {
        if self.0.is_empty() {
            return Err(io::Error::other("connection reset"));
        }
        let n = self.0.len().min(out.len()).min(3);
        out[..n].copy_from_slice(&self.0[..n]);
        self.0 = &self.0[n..];
        Ok(n)
    }
}

#[test]
fn a_reader_streams_values_and_a_read_error_keeps_the_open_root() {
    let items: Vec<_> = parse_stream(read_chunks(Dropping(b"{\"a\":1}\n{\"b\":[2,"))).collect();
    assert_eq!(items.len(), 2);
    assert!(items[0].is_ok());
    let failed = items[1].as_ref().expect_err("the source failed");
    let AzaJsonStreamFailure::SourceFailed { cause, recovered } = &failed.failure else {
        panic!("expected a source failure, got {:?}", failed.failure);
    };
    assert_eq!(cause.to_string(), "connection reset");
    assert!(recovered.is_some(), "the unfinished root is kept");
}

/// Short reads are copied out of a block that serves again, long ones handed over whole: what an
/// earlier read left in the block never shows, and each read arrives by itself.
#[test]
fn reads_of_any_size_arrive_as_they_were() {
    struct Sizes<'a>(&'a [u8], std::vec::IntoIter<usize>);
    impl Read for Sizes<'_> {
        fn read(&mut self, out: &mut [u8]) -> io::Result<usize> {
            let Some(size) = self.1.next() else {
                return Ok(0);
            };
            if size == 0 {
                return Err(io::ErrorKind::Interrupted.into());
            }
            let (now, rest) = self.0.split_at(size);
            out[..size].copy_from_slice(now);
            self.0 = rest;
            Ok(size)
        }
    }
    let sizes = vec![40_000, 5, 0, 32_768, 1, 65_536, 32_769, 0, 7];
    let data: Vec<u8> = (0..sizes.iter().sum()).map(|at| (at % 251) as u8).collect();
    let chunks: Vec<_> = read_chunks(Sizes(&data, sizes.clone().into_iter()))
        .map(|chunk| chunk.expect("no read fails"))
        .collect();
    let arrived: Vec<_> = chunks.iter().map(Vec::len).collect();
    let sent: Vec<_> = sizes.into_iter().filter(|&size| size > 0).collect();
    assert_eq!(arrived, sent);
    assert!(chunks.concat() == data, "the bytes differ");
}

#[test]
fn any_byte_container_is_a_chunk() {
    let chunks = [b"{\"a\"".to_vec(), b":1}\n".to_vec()]
        .map(|bytes| Ok::<_, io::Error>(AzaJsonBytes(bytes.into_boxed_slice())));
    let values: Vec<_> = parse_stream(chunks.into_iter()).collect();
    assert_eq!(values.len(), 1);
    assert!(values[0].is_ok());
}

/// A long string holding a single-quoted word followed by a colon (`'node': in`) must stay one
/// string however the reader splits it: the stream route closed the string there and read the
/// rest of the prose as members, losing every following record.
#[test]
fn a_quote_and_colon_inside_a_long_string_survive_every_chunking() {
    macro_rules! render {
        () => {
            |item| {
                item.map(|done| format!("{:?}", done.value.root()))
                    .map_err(|failed| format!("{failed:?}"))
            }
        };
    }
    let mut wrong = Vec::new();
    for pad in [10, 1_000, 65_000, 65_530, 70_000, 140_000] {
        let prose = "x".repeat(pad)
            + " hears 'note' as 'node': in a sentence, read 'node' as 'note' first.";
        let line = format!("{{\"content\":\"{prose}\",\"n\":1}}\n{{\"n\":2}}\n");
        let whole: Vec<_> = partial_json_repair::AzaJsonParser::default()
            .parse_many(line.as_bytes())
            .map(render!())
            .collect();
        let streamed: Vec<_> = parse_stream(read_chunks(io::Cursor::new(line.as_bytes())))
            .map(render!())
            .collect();
        assert_eq!(whole.len(), 2);
        if whole != streamed {
            wrong.push((pad, streamed.len()));
        }
    }
    assert_eq!(
        wrong,
        [],
        "(padding, streamed items) where the stream disagrees"
    );
}

/// The other quote (`'` in a `"` string) never closes where it stands: the string's own quote, or
/// the end of input, decides. A stream split anywhere inside the string answers as whole input.
#[test]
fn a_stray_other_quote_reads_the_same_at_every_split() {
    for input in [
        r#"{a:1,"c":"x 'node': in y","n":1}"#,
        r#"{"c":"x 'node': in y","n":1"#,
        r#"{"key': 1}"#,
        r#"{a:1,"c":"v'} more","n":1}"#,
        r#"[1,"x 'a'] y","z"]"#,
        r#"{a:1,"c":"v'}"#,
        r#"{a:1,"c":"v': 2}"#,
    ] {
        // The stream read in one chunk: the answer must not depend
        // on where the source's reads end.
        let bytes = input.as_bytes();
        let one = [Ok::<_, io::Error>(AzaJsonBytes(
            bytes.to_vec().into_boxed_slice(),
        ))];
        let whole = format!(
            "{:?}",
            parse_stream(one.into_iter())
                .next()
                .expect("one item")
                .expect("recovered")
                .value
                .root()
        );
        for split in 1..bytes.len() {
            let chunks = [bytes[..split].to_vec(), bytes[split..].to_vec()]
                .map(|b| Ok::<_, io::Error>(AzaJsonBytes(b.into_boxed_slice())));
            let first = parse_stream(chunks.into_iter()).next().expect("one item");
            let streamed = format!("{:?}", first.expect("recovered").value.root());
            assert_eq!(whole, streamed, "{input} split at {split}");
        }
    }
}
