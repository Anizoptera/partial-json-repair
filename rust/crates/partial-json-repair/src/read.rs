//! Chunk sources for the stream doors: any `std::io::Read` (files, sockets, decompressors, every
//! `BufRead`) becomes the chunk iterator `parse_stream` already takes, so reading adds no second
//! parser and no second set of stream rules.

use alloc::vec::Vec;
use std::io::{ErrorKind, Read};

/// Bytes per read: large enough that an unbuffered source costs few syscalls.
const BLOCK: usize = 64 * 1024;

/// Iterator returned by [`read_chunks`].
#[derive(Debug)]
pub struct AzaJsonReadChunks<R> {
    reader: R,
    done: bool,
}

/// Reads `reader` in 64 KiB blocks, as chunks for [`crate::parse_stream`]. A read error is yielded
/// once and ends the iteration, so the stream reports it as a source failure with the recovered
/// prefix instead of a normal end.
pub fn read_chunks<R: Read>(reader: R) -> AzaJsonReadChunks<R> {
    AzaJsonReadChunks {
        reader,
        done: false,
    }
}

impl<R: Read> Iterator for AzaJsonReadChunks<R> {
    type Item = std::io::Result<Vec<u8>>;

    fn next(&mut self) -> Option<Self::Item> {
        while !self.done {
            let mut block = alloc::vec![0; BLOCK];
            match self.reader.read(&mut block) {
                Ok(0) => self.done = true,
                Ok(read) => {
                    block.truncate(read);
                    return Some(Ok(block));
                }
                Err(error) if error.kind() == ErrorKind::Interrupted => {}
                Err(error) => {
                    self.done = true;
                    return Some(Err(error));
                }
            }
        }
        None
    }
}
