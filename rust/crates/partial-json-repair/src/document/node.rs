//! One parsed value as 16 bytes: the unit of the Document that replaces the heap value tree.
//!
//! Why this shape: a heap enum tree pays one allocation per container and copies every string, and
//! measured tree building from events cost about 15-19 ns per event that way against about 1 ns for
//! 16-byte nodes in reused blocks. Nodes hold no pointers, only offsets, so a node is position-
//! independent: held snapshots share closed blocks, the byte ABI ships nodes as they are, and the
//! layout is the same on 32-bit targets.
//!
//! Layout, little-endian, read only through the accessors below (no `unsafe`, no transmute):
//! - bytes 0..2: kind (low 4 bits) and flags (high 12 bits);
//! - bytes 2..8: `a`, 48 bits;
//! - bytes 8..14: `b`, 48 bits;
//! - bytes 14..16: reserved, zero, except in a `DOUBLE` number, whose bytes 8..16 hold the `f64`.
//!
//! What `a` and `b` mean depends on the kind: a container's first child index and child count; a
//! string's or key's byte offset and length (the source or the byte buffer, chosen by a flag); a
//! number's spelling span (its value is parsed on read through the one exact-number classifier, so
//! nothing derivable is stored). Null, booleans and undefined use the kind alone. 48 bits address
//! 256 TiB, so no size cap below the address space protects the library (root Core forbids one).

/// What a node is. The discriminants are the stored kind bits; changing one breaks every held
/// snapshot and the byte ABI.
#[derive(Clone, Copy, Debug, Eq, PartialEq)]
#[repr(u8)]
pub(crate) enum Kind {
    Null = 0,
    False = 1,
    True = 2,
    Undefined = 3,
    Number = 4,
    String = 5,
    Key = 6,
    Array = 7,
    Object = 8,
}

/// A string's bytes live in the byte buffer (decoded escapes, stream-retained text) rather than
/// in the source; without it `a..a+b` indexes the source.
pub(crate) const IN_BUFFER: u16 = 1 << 4;
/// The string holds a lone surrogate (WTF-8), so it has no `&str` reading.
pub(crate) const LONE_SURROGATE: u16 = 1 << 5;
/// The object would be a null-prototype object on the JavaScript side; the canonical form and the
/// byte boundary keep that shape, and it means nothing to a Rust reader.
pub(crate) const NULL_PROTOTYPE: u16 = 1 << 6;
/// A number whose value is a double stored in the node itself (bytes 8..16), so the common
/// number costs no table entry; an exact spelling still lives in the numbers table.
pub(crate) const DOUBLE: u16 = 1 << 7;
/// A string or key whose text is `a..a + b` of the Document's own source (`Document::source`):
/// text the input lends needs no table entry, which was a 24-32 byte `Cow` per string beside its
/// 16-byte node. Strings from anywhere else (decoded escapes, stream chunks, copies) stay in the
/// table. A node leaving its Document (`append`, `into_owned`) moves its text into the table.
pub(crate) const SPAN: u16 = 1 << 8;
/// An object read with `AzaJsonDuplicateKeys::Keep`: it may hold a key twice, so a reader that needs
/// one member per key (typed decoding) checks. A node flag, not a Document field: it costs no byte and
/// travels with the object when `copy_from` moves it into another Document.
pub(crate) const KEPT: u16 = 1 << 9;

const MAX_48: u64 = (1 << 48) - 1;

#[derive(Clone, Copy, Debug, Eq, PartialEq)]
pub(crate) struct Node([u8; 16]);

// Growth would halve cache density and change the byte ABI; make it a compile error.
const _: () = assert!(size_of::<Node>() == 16);

impl Node {
    /// `a` and `b` are offsets or counts into memory that exists, so they fit 48 bits on any
    /// target that could hold it; the assert documents that rather than guarding input.
    pub(crate) fn new(kind: Kind, flags: u16, a: u64, b: u64) -> Self {
        debug_assert!(a <= MAX_48 && b <= MAX_48 && flags & 0xf == 0);
        let mut bytes = [0u8; 16];
        bytes[0..2].copy_from_slice(&(kind as u16 | flags).to_le_bytes());
        bytes[2..8].copy_from_slice(&a.to_le_bytes()[..6]);
        bytes[8..14].copy_from_slice(&b.to_le_bytes()[..6]);
        Self(bytes)
    }

    fn head(self) -> u16 {
        u16::from_le_bytes([self.0[0], self.0[1]])
    }

    pub(crate) fn kind(self) -> Kind {
        match self.head() & 0xf {
            0 => Kind::Null,
            1 => Kind::False,
            2 => Kind::True,
            3 => Kind::Undefined,
            4 => Kind::Number,
            5 => Kind::String,
            6 => Kind::Key,
            7 => Kind::Array,
            // Only `new` writes nodes, from a `Kind`, so no other value is stored.
            _ => Kind::Object,
        }
    }

    pub(crate) fn has(self, flag: u16) -> bool {
        self.head() & flag != 0
    }

    pub(crate) fn a(self) -> u64 {
        let mut word = [0u8; 8];
        word[..6].copy_from_slice(&self.0[2..8]);
        u64::from_le_bytes(word)
    }

    pub(crate) fn b(self) -> u64 {
        let mut word = [0u8; 8];
        word[..6].copy_from_slice(&self.0[8..14]);
        u64::from_le_bytes(word)
    }

    /// A number node holding `value` itself.
    pub(crate) fn double(value: f64) -> Self {
        let mut bytes = [0u8; 16];
        bytes[0..2].copy_from_slice(&(Kind::Number as u16 | DOUBLE).to_le_bytes());
        bytes[8..16].copy_from_slice(&value.to_bits().to_le_bytes());
        Self(bytes)
    }

    /// The value of a `DOUBLE` number node.
    pub(crate) fn double_value(self) -> f64 {
        let mut word = [0u8; 8];
        word.copy_from_slice(&self.0[8..16]);
        f64::from_bits(u64::from_le_bytes(word))
    }

    /// The same node with `a` replaced, for moving a Document's nodes behind another's.
    pub(crate) fn with_a(mut self, a: u64) -> Self {
        debug_assert!(a <= MAX_48);
        self.0[2..8].copy_from_slice(&a.to_le_bytes()[..6]);
        self
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    // The layout is the byte ABI's wire format, so a field bleeding into its neighbour is data
    // corruption a caller cannot see; check every field at its extremes in one node.
    #[test]
    fn fields_round_trip_at_their_limits() {
        let node = Node::new(Kind::Object, IN_BUFFER | LONE_SURROGATE, MAX_48, 1);
        assert_eq!(node.kind(), Kind::Object);
        assert!(node.has(IN_BUFFER) && node.has(LONE_SURROGATE));
        assert_eq!((node.a(), node.b()), (MAX_48, 1));
        let node = Node::new(Kind::Null, 0, 0, MAX_48);
        assert_eq!((node.kind(), node.a(), node.b()), (Kind::Null, 0, MAX_48));
        assert!(!node.has(IN_BUFFER));
    }
}
