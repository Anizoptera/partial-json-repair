//! Record shape fingerprints: one 64-bit number per record that is equal for two records exactly
//! when they hold the same set of (member path, value kind) pairs and the same values in the
//! caller's discriminator members (`type`, `kind`, `role`, ...). A reader of large JSONL logs or
//! JSON cells checks each distinct shape for format drift once, instead of each record.
//!
//! Array items fold into one path (`a[*]`), so a record's shape does not grow with its array
//! lengths, and member order is ignored (the pairs are a set). A discriminator's value counts only
//! when it is a string; any other kind counts by its kind, like every other member.
//!
//! Clean records are fingerprinted in one pass over their bytes ([`skeleton`]), with no value built;
//! any other is read by our parser and the same entries are computed by walking the value
//! ([`entries_of`]). Both routes call the functions below for every decision, so they cannot disagree
//! on what a shape is.
//!
//! The hash is a fixed, portable multiply-mix, never a seeded or CPU-dependent one (`ahash` picks
//! AES or a fallback per CPU): callers compare fingerprints across runs, processes and machines.

use alloc::string::String;
use alloc::vec::Vec;

use crate::{
    AzaJson, AzaJsonParser,
    yy::on_demand::{Allowed, OnDemand, Text, read_with, starts_clean},
};

/// The value kinds a shape distinguishes: JSON's six (numbers are one kind, whatever their
/// spelling), plus `undefined` where a recovery reads it.
#[derive(Clone, Copy)]
pub(crate) enum Kind {
    Null = 1,
    Bool,
    Number,
    String,
    Array,
    Object,
    Undefined,
}

const K0: u64 = 0x9E37_79B9_7F4A_7C15;
const K1: u64 = 0xC2B2_AE3D_27D4_EB4F;
const K2: u64 = 0x1656_67B1_9E37_79F9;

/// The root's path.
pub(crate) const ROOT: u64 = K2;
/// The path step every array item takes, so items fold into one path.
const ITEM: u64 = 0xA076_1D64_78BD_642F;
/// The path step into a JSON document held inside a string value: its entries sit under the string's
/// path plus this step, so `{"a":"{\"x\":1}"}` and `{"a":{"x":1}}` are different shapes.
const LAYER: u64 = 0xE703_7ED1_A0B4_28DB;

/// The root path of the document held in the string at `path`.
#[inline(always)]
pub(crate) fn layer_path(path: u64) -> u64 {
    mix(path, LAYER)
}

/// [`may_hold_document`] read off a string's RAW body (between its quotes, escapes not yet
/// decoded): skips raw and escaped JSON whitespace (`\n`, `\t`, `\r`, ` `/`0009`/`000a`/`000d`)
/// and answers from the first other character: `{` or `[`, written raw or as `{`/`[`.
/// Why in place: a body opening with any escape (`\n`, `\"`) was decoded whole, allocating, only
/// to learn its first character, a cost every such string on a record paid.
#[inline]
fn opens_document(raw: &[u8]) -> bool {
    let mut at = 0;
    loop {
        match raw.get(at) {
            Some(b' ' | b'\t' | b'\n' | b'\r') => at += 1,
            Some(b'{' | b'[') => return true,
            Some(b'\\') => match raw.get(at + 1) {
                Some(b'n' | b't' | b'r') => at += 2,
                Some(b'u') => match raw.get(at + 2..at + 6) {
                    Some(hex)
                        if hex.eq_ignore_ascii_case(b"0020")
                            || hex.eq_ignore_ascii_case(b"0009")
                            || hex.eq_ignore_ascii_case(b"000a")
                            || hex.eq_ignore_ascii_case(b"000d") =>
                    {
                        at += 6;
                    }
                    Some(hex) => {
                        return hex.eq_ignore_ascii_case(b"007b")
                            || hex.eq_ignore_ascii_case(b"005b");
                    }
                    None => return false,
                },
                _ => return false,
            },
            _ => return false,
        }
    }
}

/// Whether a string's DECODED text may hold a whole JSON object or array: its first byte after
/// JSON whitespace is `{` or `[`. The one test every route applies, so prose pays one byte check;
/// whether it really is one clean document is decided by reading it ([`AzaJsonRecordShapes`]).
#[inline]
pub(crate) fn may_hold_document(decoded: &[u8]) -> bool {
    matches!(
        decoded
            .iter()
            .find(|b| !matches!(b, b' ' | b'\t' | b'\n' | b'\r')),
        Some(b'{' | b'[')
    )
}

/// One 128-bit multiply folded to 64 bits: the mixing step of wyhash and foldhash, a few
/// instructions and fully avalanching across both inputs.
#[inline(always)]
fn fold(a: u64, b: u64) -> u64 {
    let product = u128::from(a) * u128::from(b);
    (product as u64) ^ ((product >> 64) as u64)
}

/// Combines two words, order-dependent (`mix(a, b) != mix(b, a)`), so a path is a sequence.
#[inline(always)]
pub(crate) fn mix(a: u64, b: u64) -> u64 {
    fold(a ^ K0, b ^ K1)
}

/// A byte string's hash: 8 bytes per step, the length mixed in so `"a"` and `"a\0"` differ.
#[inline]
pub(crate) fn hash_bytes(bytes: &[u8]) -> u64 {
    let (chunks, tail) = bytes.as_chunks::<8>();
    let mut h = K2 ^ bytes.len() as u64;
    for chunk in chunks {
        h = fold(h ^ u64::from_le_bytes(*chunk), K0);
    }
    if !tail.is_empty() {
        // The rest in the low bytes of a word, zeros above: read with what stands before it where there is
        // enough of that, since to copy so few bytes takes a call.
        let last = match bytes.last_chunk::<8>() {
            Some(last) => u64::from_le_bytes(*last) >> (8 * (8 - tail.len())),
            None => (tail.iter().rev()).fold(0, |word, &byte| word << 8 | u64::from(byte)),
        };
        h = fold(h ^ last, K1);
    }
    h
}

/// The path of a member named by `key_hash` inside a container at `parent`.
#[inline(always)]
pub(crate) fn member_path(parent: u64, key_hash: u64) -> u64 {
    mix(parent, key_hash)
}

/// The path every item of an array at `parent` shares.
#[inline(always)]
pub(crate) fn item_path(parent: u64) -> u64 {
    mix(parent, ITEM)
}

/// The entry a node adds: its path and kind, and for a string in a discriminator member its value.
#[inline(always)]
pub(crate) fn entry(path: u64, kind: Kind, discriminator_value: Option<&[u8]>) -> u64 {
    let base = mix(path, kind as u64);
    match discriminator_value {
        Some(value) => mix(base, hash_bytes(value)),
        None => base,
    }
}

/// The fingerprint of a record's entries: the set (sorted, repeats dropped, since folded array
/// items repeat their entries) folded in order. `entries` is left sorted and deduplicated.
pub(crate) fn finish(entries: &mut Vec<u64>) -> u64 {
    entries.sort_unstable();
    entries.dedup();
    entries
        .iter()
        .fold(K1 ^ entries.len() as u64, |h, &e| mix(h, e))
}

/// Whether `key` is one of the caller's discriminator member names.
#[inline]
pub(crate) fn is_discriminator(key: &[u8], discriminators: &[&str]) -> bool {
    discriminators.iter().any(|name| name.as_bytes() == key)
}

/// Appends the entries of `value` (a recovered record) to `out`, walking with an explicit stack:
/// a native stack overflow would abort on deep input. A string that may hold a document is queued
/// on `pending` (its layer's root path and decoded text) for [`AzaJsonRecordShapes`] to read.
pub(crate) fn entries_of(
    value: AzaJson<'_>,
    discriminators: &[&str],
    out: &mut Vec<u64>,
    pending: &mut Vec<(u64, String)>,
) {
    let mut stack: Vec<(AzaJson<'_>, u64, bool)> = alloc::vec![(value, ROOT, false)];
    while let Some((node, path, discriminator)) = stack.pop() {
        if let AzaJson::String(s) = &node
            && may_hold_document(s.bytes())
        {
            pending.push((
                layer_path(path),
                partial_json_repair_kernels::utf8_lossy(s.bytes()).into_owned(),
            ));
        }
        let (kind, text) = match &node {
            AzaJson::Null => (Kind::Null, None),
            AzaJson::Bool(_) => (Kind::Bool, None),
            AzaJson::Number(_) => (Kind::Number, None),
            AzaJson::String(s) => (Kind::String, discriminator.then(|| s.bytes())),
            AzaJson::Array(_) => (Kind::Array, None),
            AzaJson::Object(_) => (Kind::Object, None),
            AzaJson::Undefined => (Kind::Undefined, None),
        };
        out.push(entry(path, kind, text));
        match node {
            AzaJson::Array(items) => {
                let child = item_path(path);
                stack.extend(items.iter().map(|item| (item, child, false)));
            }
            AzaJson::Object(members) => {
                for (key, value) in members.members() {
                    let bytes = key.bytes();
                    let disc = is_discriminator(bytes, discriminators);
                    stack.push((value, member_path(path, hash_bytes(bytes)), disc));
                }
            }
            _ => {}
        }
    }
}

/// An open container on the skeleton walk: its close bracket, and the path of an object or of a list's items.
struct Frame {
    path: u64,
    close: u8,
}

/// The skeleton walk: the record's entries from its structure alone, with no value built. It is a target of
/// the one reader of clean JSON (`OnDemand`), so what is clean is decided there; a key, a discriminator
/// value and a string that may hold a document are decoded, any other string is passed. A string that may
/// hold a document is queued on `pending` under its layer's root path. Entries are rooted at `root` (a nested
/// document's layer). `false`: recovery has to read the record, and `entries` and `pending` are partial for
/// the caller to cut back.
fn skeleton(
    text: &str,
    root: u64,
    discriminators: &[&str],
    entries: &mut Vec<u64>,
    frames: &mut Vec<Frame>,
    pending: &mut Vec<(u64, String)>,
) -> bool {
    let allowed = Allowed {
        max_depth: usize::MAX,
        utf8: true,
        // Recovery may judge a raw line break as the string's end, so only it may decide what one means.
        raw_controls: false,
        trailing_commas: false,
        malformed_unread: false,
    };
    starts_clean(text.as_bytes())
        && read_with(text.as_bytes(), allowed, |from| {
            entries_below(from, root, discriminators, entries, frames, pending)
        })
        .is_some()
}

fn entries_below(
    from: &mut OnDemand<'_, '_>,
    root: u64,
    discriminators: &[&str],
    entries: &mut Vec<u64>,
    frames: &mut Vec<Frame>,
    pending: &mut Vec<(u64, String)>,
) -> Option<()> {
    frames.clear();
    // Of the value that comes next.
    let (mut path, mut discriminator) = (root, false);
    loop {
        match from.peek() {
            b'"' => {
                let mark = from.mark();
                // Prose pays a look at its leading whitespace only: a body can decode to a document
                // only when its first decoded non-space character is `{` or `[`, read in place
                // (escapes included) so a body opening with `\n` or `\"` is never decoded to learn it.
                let candidate = opens_document(from.passed_text()?);
                if discriminator || candidate {
                    from.back_to(mark);
                    let (Text::Lent(body) | Text::Unescaped(body)) = from.text()?;
                    let value = discriminator.then_some(body.as_bytes());
                    entries.push(entry(path, Kind::String, value));
                    if candidate && may_hold_document(body.as_bytes()) {
                        pending.push((layer_path(path), body.into()));
                    }
                } else {
                    entries.push(entry(path, Kind::String, None));
                }
            }
            open @ (b'{' | b'[') => {
                let object = open == b'{';
                let kind = if object { Kind::Object } else { Kind::Array };
                entries.push(entry(path, kind, None));
                from.enter()?;
                let close = open + 2;
                if from.follows(close, true)? {
                    let path_below = if object { path } else { item_path(path) };
                    frames.push(Frame {
                        path: path_below,
                        close,
                    });
                    (path, discriminator) = next_path(from, frames, discriminators)?;
                    continue;
                }
            }
            b't' if from.word(b"true") => entries.push(entry(path, Kind::Bool, None)),
            b'f' if from.word_false() => entries.push(entry(path, Kind::Bool, None)),
            b'n' if from.word(b"null") => entries.push(entry(path, Kind::Null, None)),
            b'-' | b'0'..=b'9' => {
                from.pass_number()?;
                entries.push(entry(path, Kind::Number, None));
            }
            _ => return None,
        }
        // Behind a value: out of every container that ends here, on to the next member or item.
        loop {
            let Some(frame) = frames.last() else {
                return Some(());
            };
            if from.follows(frame.close, false)? {
                break;
            }
            frames.pop();
        }
        (path, discriminator) = next_path(from, frames, discriminators)?;
    }
}

/// The path of the member or item that comes next in the innermost container, its key passed, and whether
/// that names a discriminator.
#[inline(always)]
fn next_path(
    from: &mut OnDemand<'_, '_>,
    frames: &[Frame],
    discriminators: &[&str],
) -> Option<(u64, bool)> {
    let frame = frames.last()?;
    if frame.close == b']' {
        return Some((frame.path, false));
    }
    if from.peek() != b'"' {
        return None;
    }
    let (Text::Lent(name) | Text::Unescaped(name)) = from.text()?;
    let name = name.as_bytes();
    let next = (
        member_path(frame.path, hash_bytes(name)),
        is_discriminator(name, discriminators),
    );
    from.colon()?;
    Some(next)
}

/// The shape fingerprint of one record (one JSONL line, one JSON cell): equal for two records
/// exactly when their (member path, value kind) sets and discriminator values are equal, up to
/// 64-bit hash collisions. `discriminators` names the members whose string VALUE also counts.
///
/// Damaged records are recovered first (the default [`AzaJsonParser`]); a record holding no value
/// fingerprints as the empty set.
#[must_use]
pub fn record_shape(record: &str, discriminators: &[&str]) -> u64 {
    AzaJsonRecordShapes::default().fingerprint(record, discriminators)
}

/// [`record_shape`] for many records: keeps its buffers between calls, so fingerprinting a log
/// allocates only while a record is the largest yet.
#[derive(Default)]
pub struct AzaJsonRecordShapes {
    entries: Vec<u64>,
    frames: Vec<Frame>,
    /// Documents held in string values, still to read: each layer's root path and decoded text.
    pending: Vec<(u64, String)>,
    /// The fingerprints of entries met before, each beside the hash of those entries in the order they were
    /// read: the records of a log come in a few shapes, and to sort the entries anew costs more than to read
    /// the record's keys. Empty until the first record.
    met: Vec<(u64, u64)>,
}

/// How many shapes are remembered, each at the place the low bits of its hash name.
const MET: usize = 64;

impl AzaJsonRecordShapes {
    /// The fingerprint of one record; see [`record_shape`]. A string value whose decoded text is
    /// one whole clean JSON object or array adds that document's entries under the string's path
    /// plus a layer step, at any depth; any other string (prose starting with `{`, a damaged
    /// document) stays one `String` entry. Nested documents are read from a work list, never by
    /// recursion: each layer is shorter than the string that held it, so the list drains.
    #[must_use]
    pub fn fingerprint(&mut self, record: &str, discriminators: &[&str]) -> u64 {
        let Self {
            entries,
            frames,
            pending,
            met,
        } = self;
        entries.clear();
        pending.clear();
        if !skeleton(record, ROOT, discriminators, entries, frames, pending) {
            entries.clear();
            pending.clear();
            if let Ok(success) = AzaJsonParser::default().parse(record) {
                entries_of(success.value.root(), discriminators, entries, pending);
            }
        }
        // A nested document counts only when the strict skeleton reads it whole; its own nested
        // documents join the list. A refused one keeps only its string's entry.
        while let Some((root, body)) = pending.pop() {
            let (entries_before, pending_before) = (entries.len(), pending.len());
            if !skeleton(&body, root, discriminators, entries, frames, pending) {
                entries.truncate(entries_before);
                pending.truncate(pending_before);
            }
        }
        // Not from K0: the first entry would be multiplied by zero.
        let read = entries.iter().fold(K2, |h, &e| mix(h, e));
        met.resize(MET, (0, 0));
        let known = &mut met[read as usize % MET];
        // No entry hashes to 0 but one in 2^64.
        if known.0 != read {
            *known = (read, finish(entries));
        }
        known.1
    }
}

#[cfg(test)]
mod tests {
    use alloc::string::String;
    use alloc::vec::Vec;

    use super::*;

    /// Both routes give the same fingerprint (the pass over the bytes and the walk over a recovered
    /// value), and the fingerprint separates exactly what a shape separates.
    #[test]
    fn fingerprint_is_the_path_kind_set_plus_discriminators() {
        let d = ["type"];
        let walk = |s: &str| {
            let mut out = Vec::new();
            let doc = AzaJsonParser::default().parse(s).expect("value");
            entries_of(doc.value.root(), &d, &mut out, &mut Vec::new());
            finish(&mut out)
        };
        let inputs = [
            r#"{"type":"a","x":1,"y":[1,2,3],"z":{"w":null}}"#,
            r#"{"z":{"w":null},"y":[7],"x":2.5,"type":"a"}"#,
            r#"{"type":"b","x":1,"y":[1,2,3],"z":{"w":null}}"#,
            r#"{"type":"a","x":"1","y":[1,2,3],"z":{"w":null}}"#,
            r#"{"type":"a","x":1,"y":[],"z":{"w":null}}"#,
            r#"{"type":"a","x":1,"y":[1,"s"],"z":{"w":null}}"#,
            r#"{"type":"a","x":1,"y":[1,2,3],"z":{"w":null},"n":true}"#,
            r#"[{"type":"a"},{"type":"b"}]"#,
            r#"{"type":7}"#,
            r#"{"type":"a"}"#,
            "[]",
            "3",
        ];
        let prints: Vec<u64> = inputs.iter().map(|s| record_shape(s, &d)).collect();
        for (input, print) in inputs.iter().zip(&prints) {
            assert_eq!(*print, walk(input), "routes differ on {input}");
            let mut skel = Vec::new();
            assert!(
                skeleton(input, ROOT, &d, &mut skel, &mut Vec::new(), &mut Vec::new()),
                "skeleton declined {input}"
            );
            assert_eq!(finish(&mut skel), *print, "skeleton differs on {input}");
        }
        // Same shape: member order and array lengths and number spellings do not count.
        assert_eq!(prints[0], prints[1]);
        // Different: discriminator value, value kind, empty array, mixed items, a new member.
        for other in &prints[2..7] {
            assert_ne!(prints[0], *other);
        }
        // An escaped key is the same key.
        assert_eq!(record_shape(r#"{"type":"a"}"#, &d), prints[9]);
        // Bracket and quote bytes inside strings, escapes in plain values, and escaped keys or
        // discriminator values (the skeleton declines those) all fingerprint as the walk does.
        for input in [
            r#"{"type":"a","x":"[{\"]}'\\","y":"\u00e9"}"#,
            r#"{"t\u0079pe":"a"}"#,
            r#"{"type":"\u0061"}"#,
            " {\"type\" : \"a\" , \"x\" : [ -1.5e3 , true , false , null ] } \n",
        ] {
            assert_eq!(record_shape(input, &d), walk(input), "differs on {input}");
        }
        assert_eq!(record_shape(r#"{"t\u0079pe":"\u0061"}"#, &d), prints[9]);
        // Every damage kind declines the skeleton and fingerprints as the recovering walk reads it.
        for input in [
            r#"{"type":"a","x":1"#,
            r#"{"type":"a" "x":1}"#,
            r#"{"type":"a","x":1,}"#,
            "{'type':'a','x':1}",
            r#"{type:"a",x:01}"#,
            r#"{"type":"a","x":tru}"#,
            r#"{"type":"a"} trailing prose"#,
            r#"{"type":"a","x":[1,2"#,
            "{\"type\":\"a\",\"x\":\"line\nbreak\"}",
        ] {
            assert!(
                !skeleton(
                    input,
                    ROOT,
                    &d,
                    &mut Vec::new(),
                    &mut Vec::new(),
                    &mut Vec::new()
                ),
                "skeleton took {input}"
            );
            assert_eq!(record_shape(input, &d), walk(input), "differs on {input}");
        }
        // Damaged input is recovered and fingerprinted, never dropped.
        let cut = String::from(r#"{"type":"a","x":1"#);
        assert_eq!(
            record_shape(&cut, &d),
            record_shape(r#"{"type":"a","x":1}"#, &d)
        );
    }

    /// Red when a string holding a document counts only as a string (the nested members never
    /// reach the fingerprint), when prose or a damaged document starting with `{` is read as one,
    /// when a nested document's entries sit at the string's own path instead of a layer under it,
    /// when nesting stops at one layer, or when discriminators are ignored inside a layer.
    #[test]
    fn json_inside_a_string_is_its_own_layer_at_any_depth() {
        let d = ["type"];
        let s = |input: &str| record_shape(input, &d);
        // The nested members are part of the shape; escaped or plain spelling of one document is one shape.
        assert_ne!(s(r#"{"a":"{\"x\":1}"}"#), s(r#"{"a":"{\"y\":1}"}"#));
        assert_eq!(s(r#"{"a":"{\"x\":1}"}"#), s(r#"{"a":" {\"x\":2}"}"#));
        assert_eq!(s(r#"{"a":"{\"x\":1}"}"#), s(r#"{"a":"\n{\"x\":2}"}"#));
        assert_eq!(s(r#"{"a":"{\"x\":1}"}"#), s(r#"{"a":" \t{\"x\":2}"}"#));
        assert_eq!(s(r#"{"a":"{\"x\":1}"}"#), s(r#"{"a":"{\"x\":2}"}"#));
        // A body opening with any other escape is prose, read without decoding it.
        assert_eq!(s(r#"{"a":"\"{\"x\":1}"}"#), s(r#"{"a":"plain"}"#));
        // A layer, not the string's own path: a document in a string is not that document inline.
        assert_ne!(s(r#"{"a":"{\"x\":1}"}"#), s(r#"{"a":{"x":1}}"#));
        // Prose or a damaged document starting with a bracket stays one string.
        assert_eq!(s(r#"{"a":"{not json"}"#), s(r#"{"a":"plain"}"#));
        assert_eq!(s(r#"{"a":"{\"x\":1"}"#), s(r#"{"a":"plain"}"#));
        assert_eq!(s(r#"{"a":"[1] and more"}"#), s(r#"{"a":"plain"}"#));
        // Two layers deep: the innermost member counts.
        assert_ne!(
            s(r#"{"a":"{\"b\":\"{\\\"x\\\":1}\"}"}"#),
            s(r#"{"a":"{\"b\":\"{\\\"y\\\":1}\"}"}"#)
        );
        // A discriminator inside a layer separates kinds there too.
        assert_ne!(
            s(r#"{"a":"{\"type\":\"p\"}"}"#),
            s(r#"{"a":"{\"type\":\"q\"}"}"#)
        );
        // An escaped key or discriminator value is read by the skeleton, as the walk reads it.
        let walk = |input: &str| {
            let mut out = Vec::new();
            let mut pending = Vec::new();
            let doc = AzaJsonParser::default().parse(input).expect("value");
            entries_of(doc.value.root(), &d, &mut out, &mut pending);
            assert!(pending.is_empty(), "no nested document in {input}");
            finish(&mut out)
        };
        for input in [r#"{"type":"a","k\n":1}"#, r#"{"x":"\ta"}"#] {
            let mut entries = Vec::new();
            assert!(
                skeleton(
                    input,
                    ROOT,
                    &d,
                    &mut entries,
                    &mut Vec::new(),
                    &mut Vec::new()
                ),
                "skeleton declined {input}"
            );
            assert_eq!(finish(&mut entries), walk(input), "differs on {input}");
        }
    }
}
