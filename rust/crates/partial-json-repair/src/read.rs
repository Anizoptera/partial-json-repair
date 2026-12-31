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
    /// Cleared room for the next read, kept where the last one left most of it unused.
    block: Vec<u8>,
    done: bool,
}

/// Reads `reader` in 64 KiB blocks, as chunks for [`crate::parse_stream`]. A read error is yielded
/// once and ends the iteration, so the stream reports it as a source failure with the recovered
/// prefix instead of a normal end.
pub fn read_chunks<R: Read>(reader: R) -> AzaJsonReadChunks<R> {
    AzaJsonReadChunks {
        reader,
        block: Vec::new(),
        done: false,
    }
}

impl<R: Read> Iterator for AzaJsonReadChunks<R> {
    type Item = std::io::Result<Vec<u8>>;

    fn next(&mut self) -> Option<Self::Item> {
        while !self.done {
            if self.block.is_empty() {
                self.block = alloc::vec![0; BLOCK];
            }
            match self.reader.read(&mut self.block) {
                Ok(0) => self.done = true,
                // To copy a little out costs less than to clear a new block for the next read.
                Ok(read) if read <= BLOCK / 2 => return Some(Ok(self.block[..read].to_vec())),
                Ok(read) => {
                    let mut block = core::mem::take(&mut self.block);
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
