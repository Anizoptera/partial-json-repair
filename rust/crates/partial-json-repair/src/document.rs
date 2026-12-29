//! The Document: parsed values as 16-byte nodes plus one byte buffer, replacing the heap value
//! tree (one allocation per container, a copy per string) with storage that grows in blocks.

pub(crate) mod key_index;
pub(crate) mod node;
pub(crate) mod store;
pub(crate) mod view;
