//! Every backend this host can run must equal SWAR, and SWAR must equal a naive per-byte reference.
//!
//! The bounds tests (every length up to three vector widths, every start offset, slices ending
//! flush against the end of an exact-size allocation) exist for the unsafe loads: random-block
//! equality checks results, not that a load stayed inside the slice. Under Miri the same tests run
//! with a smaller sweep, because Miri executes roughly a thousand times slower.

use std::boxed::Box;
use std::vec::Vec;

use proptest::prelude::*;

use crate::{Blocks as _, Masks, swar};

struct Backend {
    name: &'static str,
    width: usize,
    string_stop: fn(&[u8]) -> usize,
    ascii_stop: fn(&[u8]) -> usize,
    skip_ws: fn(&[u8]) -> usize,
    digit_run: fn(&[u8]) -> usize,
    classify64: fn(&[u8; 64]) -> Masks,
}

macro_rules! backend {
    ($name:literal, $width:literal, $module:path) => {{
        use $module as k;
        Backend {
            name: $name,
            width: $width,
            string_stop: k::string_stop,
            ascii_stop: k::ascii_stop,
            skip_ws: k::skip_ws,
            digit_run: k::digit_run,
            classify64: k::classify64,
        }
    }};
}

/// SWAR plus every other backend that can execute on this CPU. An unsafe backend compiled in but
/// absent here would be silently untested, so a backend whose CPU check fails is reported by
/// [`backends_cover_compiled_tiers`].
fn backends() -> Vec<Backend> {
    #[allow(unused_mut, reason = "only some targets add SIMD backends")]
    let mut all = std::vec![
        backend!("swar", 8, crate::swar),
        backend!("array16", 16, crate::array::a16),
        backend!("array32", 32, crate::array::a32),
        Backend {
            name: "dispatch",
            width: 32,
            string_stop: crate::string_stop,
            ascii_stop: |bytes| crate::ascii_run(bytes).len(),
            skip_ws: crate::skip_ws,
            digit_run: crate::digit_run,
            classify64: crate::classify64,
        },
    ];
    #[cfg(all(feature = "simd", target_arch = "aarch64", target_feature = "neon"))]
    all.push(backend!("neon", 16, crate::neon));
    #[cfg(all(feature = "simd", target_arch = "x86_64", target_feature = "sse2"))]
    all.push(backend!("sse2", 16, crate::sse2));

    all
}

#[test]
fn backends_cover_compiled_tiers() {
    let names: Vec<_> = backends().iter().map(|b| b.name).collect();
    #[cfg(all(feature = "simd", target_arch = "aarch64", target_feature = "neon"))]
    assert!(names.contains(&"neon"));
    #[cfg(all(feature = "simd", target_arch = "x86_64", target_feature = "sse2"))]
    assert!(names.contains(&"sse2"));

    std::println!("backends under test: {names:?}");
}

/// Compare the exact functions checked above, including the cost of runtime dispatch.
/// Run explicitly on native hardware in an optimized test build.
#[test]
#[ignore = "hardware comparison"]
fn kernel_costs() {
    use core::hint::black_box;
    use std::time::Instant;

    fn elapsed<T>(calls: usize, mut call: impl FnMut() -> T) -> u128 {
        black_box(call());
        let start = Instant::now();
        for _ in 0..calls {
            black_box(call());
        }
        start.elapsed().as_nanos()
    }

    let mut tiers = backends();
    let block = *br#"{"id":42, "active":true, "name":"one\ntwo", "tags":["x","y"]}   "#;
    check_block(&tiers, &block);
    for pass in 0..6 {
        tiers.reverse();
        for tier in &tiers {
            let calls = 100_000;
            let ns = elapsed(calls, || (tier.classify64)(black_box(&block)));
            std::println!("{} classify 64 {calls} {ns} {pass}", tier.name);
            for (name, fill, stop, scan) in [
                ("string", b'a', b'"', tier.string_stop),
                ("layout", b' ', b'{', tier.skip_ws),
                ("digits", b'7', b',', tier.digit_run),
            ] {
                for len in [4, 12, 31, 32, 63, 64, 256, 4096] {
                    let mut input = std::vec![fill; len + 1];
                    input[len] = stop;
                    assert_eq!(scan(&input), len);
                    let calls = 4_000_000 / (len + 32);
                    let ns = elapsed(calls, || scan(black_box(&input)));
                    std::println!("{} {name} {len} {calls} {ns} {pass}", tier.name);
                }
            }
        }
    }
}

fn naive_string_stop(bytes: &[u8]) -> usize {
    bytes
        .iter()
        .position(|&b| matches!(b, b'"' | b'\'' | b'\\') || b < 0x20)
        .unwrap_or(bytes.len())
}
fn naive_skip_ws(bytes: &[u8]) -> usize {
    bytes
        .iter()
        .position(|&b| !matches!(b, b' ' | b'\t' | b'\n' | b'\r'))
        .unwrap_or(bytes.len())
}
fn naive_digit_run(bytes: &[u8]) -> usize {
    bytes
        .iter()
        .position(|b| !b.is_ascii_digit())
        .unwrap_or(bytes.len())
}
fn naive_classify64(block: &[u8; 64]) -> Masks {
    let mut m = Masks::default();
    for (i, &b) in block.iter().enumerate() {
        let bit = 1u64 << i;
        if b == b'"' {
            m.quote |= bit;
        }
        if b == b'\\' {
            m.backslash |= bit;
        }
        if matches!(b, b'{' | b'}' | b'[' | b']' | b':' | b',') {
            m.structural |= bit;
        }
        if b < 0x20 {
            m.control |= bit;
        }
        if b == b'\n' {
            m.newline |= bit;
        }
        if matches!(b, b' ' | b'\t' | b'\n' | b'\r') {
            m.space |= bit;
        }
    }
    m
}

/// Checks SWAR against the naive reference, then every backend against SWAR.
fn check_all(backends: &[Backend], bytes: &[u8]) {
    let s = swar::string_stop(bytes);
    let w = swar::skip_ws(bytes);
    let d = swar::digit_run(bytes);
    assert_eq!(s, naive_string_stop(bytes), "swar string_stop on {bytes:?}");
    assert_eq!(w, naive_skip_ws(bytes), "swar skip_ws on {bytes:?}");
    assert_eq!(d, naive_digit_run(bytes), "swar digit_run on {bytes:?}");
    let ascii = bytes[..s].iter().position(|b| !b.is_ascii()).unwrap_or(s);
    for b in backends {
        assert_eq!(
            (b.ascii_stop)(bytes),
            ascii,
            "{} ascii_stop on {bytes:?}",
            b.name
        );
        assert_eq!(
            (b.string_stop)(bytes),
            s,
            "{} string_stop on {bytes:?}",
            b.name
        );
        assert_eq!((b.skip_ws)(bytes), w, "{} skip_ws on {bytes:?}", b.name);
        assert_eq!((b.digit_run)(bytes), d, "{} digit_run on {bytes:?}", b.name);
    }
}

fn check_block(backends: &[Backend], block: &[u8; 64]) {
    let reference = swar::classify64(block);
    assert_eq!(
        reference,
        naive_classify64(block),
        "swar classify64 on {block:?}"
    );
    for b in backends {
        assert_eq!(
            (b.classify64)(block),
            reference,
            "{} classify64 on {block:?}",
            b.name
        );
    }
}

/// Bytes that end a run for at least one kernel, and the bytes around each comparison boundary,
/// where an off-by-one or a signed compare would show.
const EDGES: &[u8] = &[
    b'"', b'\\', 0x00, 0x1f, 0x20, b'\n', b'\r', b'\t', b' ', b'/', b'0', b'9', b':', 0x7f, 0x80,
    0x9f, 0xa0, 0xdc, 0xff, b'{', b'}', b'[', b']', b',', b'a',
];

/// Every one of `all`, but only each `step`th where Miri reads the code for the machine: a sweep that takes a
/// second there takes hours. A step that shares no factor with the lengths tried still meets every kind.
pub(crate) fn thinned<T>(all: impl Iterator<Item = T>, step: usize) -> impl Iterator<Item = T> {
    all.step_by(if cfg!(miri) { step } else { 1 })
}

/// Largest backend width, so one sweep reaches three widths of every backend.
const MAX_WIDTH: usize = 32;

#[cfg(not(miri))]
const OFFSETS: usize = MAX_WIDTH;
#[cfg(miri)]
const OFFSETS: usize = 3;

#[test]
fn every_length_every_offset_every_stop_position() {
    let backends = backends();
    assert!(backends.iter().all(|b| b.width <= MAX_WIDTH));
    let max_len = 3 * MAX_WIDTH;
    // Each filler is a run that one kernel continues through, so the planted byte is the first
    // stop for that kernel; the other kernels are still compared, on whatever they return.
    #[cfg(not(miri))]
    let (fillers, edges): (&[u8], &[u8]) = (b"a 7", EDGES);
    #[cfg(miri)]
    let (fillers, edges): (&[u8], &[u8]) = (b"a 7", b"\"\n/:\xff");
    let mut buffer = std::vec![0u8; OFFSETS + max_len + MAX_WIDTH];
    for &filler in fillers {
        for len in thinned(0..=max_len, 19) {
            for offset in 0..OFFSETS {
                for position in thinned(0..=len, 31) {
                    // One edge byte per position, rotated by length and offset, so every edge
                    // lands at every lane over the sweep without multiplying its cost by the
                    // number of edges.
                    let edge = edges[(position + len + offset) % edges.len()];
                    buffer.fill(filler);
                    if let Some(slot) = buffer.get_mut(offset + position)
                        && position < len
                    {
                        *slot = edge;
                    }
                    check_all(&backends, &buffer[offset..offset + len]);
                }
            }
        }
    }
}

#[test]
fn slices_ending_at_allocation_end() {
    let backends = backends();
    let max_len = 3 * MAX_WIDTH;
    for len in thinned(0..=max_len, 13) {
        for filler in *b"a 5" {
            // A boxed slice owns exactly `len` bytes, so any read past the slice is a read past the
            // allocation, which Miri and AddressSanitizer report.
            let exact: Box<[u8]> = std::vec![filler; len].into_boxed_slice();
            for start in thinned(0..=len, 11) {
                check_all(&backends, &exact[start..]);
            }
        }
    }
    // classify64 takes a whole block; exercise it at the end of an exact 64-byte allocation too.
    let block: Box<[u8; 64]> = Box::new(core::array::from_fn(|i| EDGES[i % EDGES.len()]));
    check_block(&backends, &block);
}

#[test]
fn classify64_every_byte_value_in_every_lane() {
    let backends = backends();
    for value in thinned(0..=u8::MAX, 29) {
        for lane in 0..64 {
            #[cfg(miri)]
            if lane % 17 != 0 && lane != 63 {
                continue;
            }
            let mut block = [b'a'; 64];
            block[lane] = value;
            check_block(&backends, &block);
        }
    }
}

/// JSON-shaped bytes with damage: mostly plain text plus structure, escapes, controls, cut UTF-8.
fn damaged_byte() -> impl Strategy<Value = u8> {
    prop_oneof![
        6 => b'a'..=b'z',
        2 => prop::sample::select(EDGES),
        1 => any::<u8>(),
    ]
}

/// `PROPTEST_CASES` raises it for a longer search, never lowers it.
fn cases() -> u32 {
    if cfg!(miri) {
        8
    } else {
        ProptestConfig::default().cases.max(4096)
    }
}

proptest! {
    #![proptest_config(ProptestConfig { cases: cases(), failure_persistence: None, ..ProptestConfig::default() })]

    #[test]
    fn random_bytes_equal_swar(bytes in prop::collection::vec(any::<u8>(), 0..300)) {
        check_all(&backends(), &bytes);
    }

    #[test]
    fn damaged_bytes_equal_swar(bytes in prop::collection::vec(damaged_byte(), 0..300), skip in 0usize..40) {
        let start = skip.min(bytes.len());
        check_all(&backends(), &bytes[start..]);
    }

    #[test]
    fn random_blocks_equal_swar(block in prop::array::uniform32(damaged_byte()), rest in prop::array::uniform32(any::<u8>())) {
        let mut full = [0u8; 64];
        full[..32].copy_from_slice(&block);
        full[32..].copy_from_slice(&rest);
        check_block(&backends(), &full);
    }

    /// `stage1_masks` (its own NEON kernel under `simd`) gives the naive classes on every block.
    #[test]
    fn stage1_masks_equal_naive(block in prop::array::uniform32(damaged_byte()), rest in prop::array::uniform32(any::<u8>())) {
        let mut full = [0u8; 64];
        full[..32].copy_from_slice(&block);
        full[32..].copy_from_slice(&rest);
        let naive = naive_classify64(&full);
        let got = crate::stage1_masks(&full);
        prop_assert_eq!((got.quote, got.backslash, got.structural, got.control), (naive.quote, naive.backslash, naive.structural, naive.control));
        let space = full.iter().enumerate().fold(0u64, |m, (i, &b)| m | (u64::from(matches!(b, b' ' | b'\t' | b'\n' | b'\r')) << i));
        prop_assert_eq!(got.space, space);
    }

    /// `stage1_masks_with` adds the exact equality mask of its byte.
    #[test]
    fn stage1_extra_mask_equals_naive(block in prop::array::uniform32(damaged_byte()), rest in prop::array::uniform32(any::<u8>()), extra in any::<u8>()) {
        let mut full = [0u8; 64];
        full[..32].copy_from_slice(&block);
        full[32..].copy_from_slice(&rest);
        let want = full.iter().enumerate().fold(0u64, |m, (i, &b)| m | (u64::from(b == extra) << i));
        prop_assert_eq!(crate::stage1_masks_with(&full, extra).1, want);
    }

    /// `stage1_masks_search` adds the extra byte's mask and exactly the bracket bytes.
    #[test]
    fn stage1_search_masks_equal_naive(block in prop::array::uniform32(damaged_byte()), rest in prop::array::uniform32(any::<u8>()), extra in any::<u8>()) {
        let mut full = [0u8; 64];
        full[..32].copy_from_slice(&block);
        full[32..].copy_from_slice(&rest);
        let (stage1, first, brackets) = crate::stage1_masks_search(&full, extra);
        prop_assert_eq!(stage1, crate::stage1_masks(&full));
        prop_assert_eq!(first, full.iter().enumerate().fold(0u64, |m, (i, &b)| m | (u64::from(b == extra) << i)));
        prop_assert_eq!(brackets, full.iter().enumerate().fold(0u64, |m, (i, &b)| m | (u64::from(matches!(b, b'{' | b'}' | b'[' | b']')) << i)));
    }

    /// Each mask of `marked` names exactly its bytes.
    #[test]
    fn marked_masks_equal_naive(block in prop::array::uniform32(damaged_byte()), rest in prop::array::uniform32(any::<u8>()), names in prop::collection::vec(any::<u8>(), 0..4)) {
        let mut full = [0; 64];
        full[..32].copy_from_slice(&block);
        full[32..].copy_from_slice(&rest);
        let mut first = crate::FirstBytes::default();
        names.iter().for_each(|&name| first.add(name));
        let of = |is: &dyn Fn(u8) -> bool| (0..64).fold(0_u64, |mask, at| mask | u64::from(is(full[at])) << at);
        let same = |marked: crate::Marked| {
            marked.quote == of(&|b| b == b'"')
                && marked.backslash == of(&|b| b == b'\\')
                && marked.brackets == of(&|b| matches!(b, b'{' | b'}' | b'[' | b']'))
                && (first.any() || marked.firsts == of(&|b| names.contains(&b)))
        };
        prop_assert!(same(crate::Common.marked(&full, &first)));
        #[cfg(all(feature = "simd", feature = "std", target_arch = "x86_64"))]
        {
            prop_assert!(crate::Wide::found().is_none_or(|by| same(by.marked(&full, &first))));
            prop_assert!(crate::Widest::found().is_none_or(|by| same(by.marked(&full, &first))));
        }
    }

    /// Each mask of `nesting` names exactly its bytes.
    #[test]
    fn nesting_masks_equal_naive(block in prop::array::uniform32(damaged_byte()), rest in prop::array::uniform32(any::<u8>())) {
        let mut full = [0u8; 64];
        full[..32].copy_from_slice(&block);
        full[32..].copy_from_slice(&rest);
        let of = |class: &[u8]| full.iter().enumerate().fold(0u64, |m, (i, b)| m | (u64::from(class.contains(b)) << i));
        let want = crate::Nesting { quote: of(b"\""), opens: of(b"{["), closes: of(b"}]"), commas: of(b","), backslash: of(b"\\"), breaks: of(b"\n"), text: !of(&core::array::from_fn::<u8, 33, _>(|b| b as u8)) };
        prop_assert_eq!(crate::nesting(&full), want);
        let quotes = want.quote;
        let inside = (0..64).fold(0u64, |m, i| m | (u64::from((quotes << (63 - i)).count_ones() % 2) << i));
        prop_assert_eq!((crate::Common.nesting(&full), crate::Common.between_quotes(quotes)), (want, inside));
        #[cfg(all(feature = "simd", feature = "std", target_arch = "x86_64"))]
        {
            prop_assert!(crate::Wide::found().is_none_or(|by| (by.nesting(&full), by.between_quotes(quotes)) == (want, inside)));
            prop_assert!(crate::Widest::found().is_none_or(|by| (by.nesting(&full), by.between_quotes(quotes)) == (want, inside)));
        }
    }

}

/// Bytes biased toward UTF-8 edges: lead bytes of every width, continuations, overlong,
/// surrogate and above-U+10FFFF leads, and ASCII, so random runs hit near-valid sequences.
fn utf8_edge_byte() -> impl Strategy<Value = u8> {
    prop_oneof![
        0x00u8..0x80,
        0x80u8..0xC0,
        prop::sample::select(std::vec![
            0xC0u8, 0xC1, 0xC2, 0xDF, 0xE0, 0xED, 0xEF, 0xF0, 0xF4, 0xF5, 0xFF
        ]),
        0x80u8..=0xFF,
    ]
}

fn check_utf8(bytes: &[u8]) {
    let want = core::str::from_utf8(bytes).ok();
    assert_eq!(crate::utf8_text(bytes), want, "{bytes:02x?}");
}

/// Every input of one to three bytes, and every four-byte input over the bytes that decide a
/// sequence's class (each lead, each boundary of a continuation's range), checked short, behind
/// an ASCII byte and inside a longer text.
#[test]
fn utf8_text_matches_std_on_every_short_sequence() {
    let edges = [
        0x00, 0x41, 0x7F, 0x80, 0x8F, 0x90, 0x9F, 0xA0, 0xBF, 0xC0, 0xC1, 0xC2, 0xDF, 0xE0, 0xED,
        0xEF, 0xF0, 0xF4, 0xF5, 0xFF,
    ];
    for a in thinned(0..=255u8, 23) {
        check_utf8(&[a]);
        for b in thinned(0..=255u8, 37) {
            check_utf8(&[a, b]);
            check_utf8(&[b'x', a, b]);
            for &c in &edges {
                check_utf8(&[a, b, c]);
                for &d in &edges {
                    check_utf8(&[a, b, c, d]);
                    check_utf8(&[b'x', a, b, c, d, b'y']);
                }
            }
        }
    }
}

/// Every byte at every place of every length, against one byte after the other.
#[test]
fn an_ascii_run_ends_at_the_first_byte_a_string_cannot_hold_as_it_is() {
    for len in thinned(0..150, 37) {
        let plain = std::vec![b'x'; len];
        assert_eq!(crate::ascii_run(&plain).len(), len);
        for at in thinned(0..len, 11) {
            for byte in [
                0, 0x1f, b' ', b'"', b'\'', b'\\', b'\n', 0x7f, 0x80, 0xc3, 0xff,
            ] {
                let mut bytes = plain.clone();
                bytes[at] = byte;
                let holds = matches!(byte, b' ' | 0x7f);
                let want = if holds { len } else { at };
                assert_eq!(
                    crate::ascii_run(&bytes).len(),
                    want,
                    "{byte:#x} at {at} of {len}"
                );
            }
        }
    }
}

/// Text of every kind around long runs of characters of three bytes, whole and with one byte changed,
/// so a run, its edges and the text between two are each held to the verdict of std.
#[test]
fn utf8_text_matches_std_around_runs_of_wide_characters() {
    let run = "日本語のテキストと한국어\u{800}\u{d7ff}\u{e000}\u{ffff}、".repeat(9);
    let between = [
        "",
        ",",
        "\n",
        "é",
        "😀",
        " plain ASCII between two runs ",
        "\u{7ff}",
    ];
    let mut text = std::string::String::new();
    for (i, odd) in between.iter().enumerate() {
        text += odd;
        text += &run[..run.len() - 3 * i];
    }
    check_utf8(text.as_bytes());
    let mut bytes = text.into_bytes();
    for at in thinned(0..bytes.len(), 311) {
        let was = bytes[at];
        for byte in [
            b'x', 0x80, 0x9f, 0xa0, 0xbf, 0xc3, 0xe0, 0xe3, 0xed, 0xf0, 0xff,
        ] {
            bytes[at] = byte;
            check_utf8(&bytes);
            let std = core::str::from_utf8(&bytes).ok();
            let want = std.map(|text| (text, crate::lines_and_units(&bytes)));
            assert_eq!(
                crate::text_lines_and_units(&bytes),
                want,
                "{byte:#x} at {at}"
            );
        }
        bytes[at] = was;
        check_utf8(&bytes[..at]);
        let line = std::string::String::from_utf8_lossy(&bytes[..at]);
        if !line.contains('\u{fffd}') {
            let last = line.rsplit('\n').next().unwrap_or_default();
            let want = (line.matches('\n').count(), last.encode_utf16().count());
            assert_eq!(crate::lines_and_units(&bytes[..at]), want, "{at}");
        }
    }
}

#[test]
fn utf8_text_matches_std_on_every_truncation_and_offset() {
    let text =
        "a\u{7f}\u{80}\u{7ff}\u{800}\u{d7ff}\u{e000}\u{ffff}\u{10000}\u{10ffff}日本語の文字列";
    for pad in thinned(0..70, 23) {
        let mut bytes = std::vec![b'x'; pad];
        bytes.extend_from_slice(text.as_bytes());
        for end in 0..=bytes.len() {
            check_utf8(&bytes[..end]);
            for start in 0..end.min(4) {
                check_utf8(&bytes[start..end]);
            }
        }
    }
    // Every invalid two- to four-byte shape at every position across a 16-byte edge.
    let bad: [&[u8]; 9] = [
        &[0xC0, 0x80],
        &[0xC1, 0xBF],
        &[0xE0, 0x80, 0x80],
        &[0xED, 0xA0, 0x80],
        &[0xF0, 0x80, 0x80, 0x80],
        &[0xF4, 0x90, 0x80, 0x80],
        &[0xF5, 0x80, 0x80, 0x80],
        &[0x80],
        &[0xE2, 0x82],
    ];
    for seq in bad {
        for pad in thinned(0..270, 67) {
            let mut bytes = std::vec![b'x'; pad];
            bytes.extend_from_slice(seq);
            bytes.extend_from_slice(b"yz");
            check_utf8(&bytes);
        }
    }
}

proptest! {
    #[test]
    fn utf8_text_matches_std(bytes in prop::collection::vec(utf8_edge_byte(), 0..80)) {
        check_utf8(&bytes);
    }

    /// The lossy copy keeps every valid run and puts one `MALFORMED_BYTE` per byte of each invalid
    /// subpart (std's `utf8_chunks` split, an independent walk), at every position and run length.
    #[test]
    fn utf8_lossy_overwrites_each_malformed_byte(bytes in prop::collection::vec(utf8_edge_byte(), 0..200)) {
        let mut want = alloc::string::String::new();
        for chunk in bytes.utf8_chunks() {
            want.push_str(chunk.valid());
            want.extend(core::iter::repeat_n(crate::MALFORMED_CHAR, chunk.invalid().len()));
        }
        prop_assert_eq!(crate::utf8_lossy(&bytes), want);
    }

    /// The WTF-8 overwrite keeps every surrogate triple and overwrites the bytes between triples
    /// exactly as `overwrite_malformed` does. Triples are planted so the keep arm runs.
    #[test]
    fn overwrite_malformed_wtf8_keeps_surrogates(
        parts in prop::collection::vec((prop::collection::vec(utf8_edge_byte(), 0..8), 0xA0u8..=0xBF, 0x80u8..=0xBF, any::<bool>()), 0..30),
    ) {
        let mut bytes = alloc::vec::Vec::new();
        for (run, second, third, plant) in &parts {
            bytes.extend_from_slice(run);
            if *plant {
                bytes.extend_from_slice(&[0xED, *second, *third]);
            }
        }
        let mut want = alloc::vec::Vec::new();
        let mut i = 0;
        while i < bytes.len() {
            if let [0xED, 0xA0..=0xBF, 0x80..=0xBF, ..] = bytes[i..] {
                want.extend_from_slice(&bytes[i..i + 3]);
                i += 3;
                continue;
            }
            let mut end = i + 1;
            while end < bytes.len() && !matches!(bytes[end..], [0xED, 0xA0..=0xBF, 0x80..=0xBF, ..]) {
                end += 1;
            }
            let mut run = bytes[i..end].to_vec();
            crate::overwrite_malformed(&mut run);
            want.extend_from_slice(&run);
            i = end;
        }
        let mut got = bytes.clone();
        crate::overwrite_malformed_wtf8(&mut got);
        prop_assert_eq!(got, want);
    }

    #[test]
    fn utf8_text_matches_std_on_text(text in "\\PC{0,60}", cut in 0usize..300) {
        let bytes = text.as_bytes();
        check_utf8(bytes);
        check_utf8(&bytes[..cut.min(bytes.len())]);
    }
}

/// A named build of [`crate::label_or_backslash`]: its label and the function.
type LabelBackend = (&'static str, fn(&[u8], &[u8]) -> usize);

/// Every build of [`crate::label_or_backslash`] this host runs, against a per-byte reference. The
/// AVX2 tier has no entry for this kernel (it runs at SSE2 width), so the list is its own.
fn label_backends() -> Vec<LabelBackend> {
    #[allow(unused_mut, reason = "only some targets add SIMD backends")]
    let mut all: Vec<LabelBackend> = std::vec![
        ("swar", crate::swar::label_or_backslash),
        ("array16", crate::array::a16::label_or_backslash),
        ("array32", crate::array::a32::label_or_backslash),
        ("dispatch", crate::label_or_backslash),
    ];
    #[cfg(all(feature = "simd", target_arch = "aarch64", target_feature = "neon"))]
    all.push(("neon", crate::neon::label_or_backslash));
    #[cfg(all(feature = "simd", target_arch = "x86_64", target_feature = "sse2"))]
    all.push(("sse2", crate::sse2::label_or_backslash));
    all
}

/// Each needle at every offset around the block it is read in, behind false starts whose first and last
/// bytes match, and texts that hold none.
#[test]
fn lacks_all_matches_reference_at_every_offset() {
    let needles: [&[u8]; 3] = [b"__", b"constructor", b"\\u00"];
    let check = |bytes: &[u8]| {
        let any = |at| needles.iter().any(|needle| bytes[at..].starts_with(needle));
        let want = !(0..bytes.len()).any(any);
        assert_eq!(crate::lacks_all(bytes, needles), want, "{bytes:?}");
        assert_eq!(crate::array::a32::lacks_all(bytes, needles), want);
        assert_eq!(crate::swar::lacks_all(bytes, needles), want);
        assert_eq!(
            crate::lacks_all(bytes, [needles[1]]),
            crate::find(bytes, needles[1]) == bytes.len()
        );
    };
    for len in thinned(0..=210usize, 53) {
        let filler = |i: usize| b"c_nstructor \\u10 c_ c0123456789r_"[i % 33];
        let plain: Vec<u8> = (0..len).map(filler).collect();
        check(&plain);
        for needle in needles {
            for at in thinned(0..(len + 1).saturating_sub(needle.len()), 17) {
                let mut with = plain.clone();
                with[at..at + needle.len()].copy_from_slice(needle);
                check(&with);
            }
        }
    }
    assert!(!crate::lacks_all(b"", [b""]));
}

fn naive_label_or_backslash(bytes: &[u8], label: &[u8]) -> usize {
    (0..bytes.len())
        .find(|&at| bytes[at] == b'\\' || bytes[at..].starts_with(label))
        .unwrap_or(bytes.len())
}

/// The label and a backslash at every offset around every lane width, false starts whose first and
/// last bytes match, labels ending flush at the slice end (where the second load would pass it),
/// and inputs holding neither.
#[test]
fn label_or_backslash_matches_reference_at_every_offset() {
    let labels: [&[u8]; 5] = [
        b"c",
        b"ct",
        b"content",
        b"cxxxxxt",
        b"a-label-longer-than-thirty-two-b",
    ];
    for (name, kernel) in label_backends() {
        for label in labels {
            for len in thinned(0..=150usize, 49) {
                let filler = |i: usize| b"cobra tent ctx content? "[i % 24];
                let mut plain: Vec<u8> = (0..len).map(filler).collect();
                // The filler may itself hold the label; the reference judges whatever is there.
                let want = naive_label_or_backslash(&plain, label);
                assert_eq!(
                    kernel(&plain, label),
                    want,
                    "{name} {label:?} plain len {len}"
                );
                for at in thinned(0..len, 13) {
                    let mut with = plain.clone();
                    with[at] = b'\\';
                    let want = naive_label_or_backslash(&with, label);
                    assert_eq!(
                        kernel(&with, label),
                        want,
                        "{name} {label:?} backslash at {at}/{len}"
                    );
                    if at + label.len() <= len {
                        let mut with = plain.clone();
                        with[at..at + label.len()].copy_from_slice(label);
                        let want = naive_label_or_backslash(&with, label);
                        assert_eq!(
                            kernel(&with, label),
                            want,
                            "{name} {label:?} label at {at}/{len}"
                        );
                    }
                }
                plain.fill(b'x');
                assert_eq!(
                    kernel(&plain, label),
                    len,
                    "{name} {label:?} neither, len {len}"
                );
            }
        }
    }
}

proptest! {
    #[test]
    fn label_or_backslash_matches_reference_on_random_bytes(
        bytes in proptest::collection::vec(prop_oneof![Just(b'c'), Just(b't'), Just(b'o'), Just(b'\\'), any::<u8>()], 0..300),
        label in proptest::collection::vec(prop_oneof![Just(b'c'), Just(b't'), Just(b'o')], 1..9),
    ) {
        let want = naive_label_or_backslash(&bytes, &label);
        for (name, kernel) in label_backends() {
            prop_assert_eq!(kernel(&bytes, &label), want, "{}", name);
        }
    }
}

/// Every count of digits, each followed by every byte, reads as the digits one by one spell it.
#[test]
fn leading_digits_read_what_one_by_one_reads() {
    for count in 0..=16 {
        for next in thinned(0..=u8::MAX, 17) {
            let mut text = *b"9081726354098765";
            for (at, byte) in text.iter_mut().enumerate().skip(count) {
                *byte = if at == count { next } else { b'7' };
            }
            let digits = text.iter().take_while(|b| b.is_ascii_digit());
            let expected = digits.fold((0, 0), |(number, count), digit| {
                (number * 10 + u64::from(digit - b'0'), count + 1)
            });
            assert_eq!(crate::digits::by_words(&text), expected, "{text:?}");
            assert_eq!(crate::leading_digits(&text), expected, "{text:?}");
        }
    }
}

/// Tokens of every length with a point at every place or none, and with an exponent: the number the standard
/// library reads, or none.
#[test]
fn a_whole_token_reads_as_the_standard_library_reads_it() {
    let digits = *b"90817263540987650123";
    for (len, turn) in (1..=20).flat_map(|len| (0..4).map(move |turn| (len, turn))) {
        let mut token = digits;
        token.rotate_left(turn);
        let token = &token[..len];
        let whole = (token[0] != b'0' || len == 1).then(|| (token.to_vec(), Some(0)));
        let points = (1..len.saturating_sub(1)).filter(|&at| token[0] != b'0' || at == 1);
        let points = points.map(|at| {
            let mut token = token.to_vec();
            token[at] = b'.';
            (token, Some(len - at - 1))
        });
        let exponents = (1..len.saturating_sub(1)).filter(|&at| token[0] != b'0' || at == 1);
        let exponents = exponents.map(|at| {
            let mut token = token.to_vec();
            token[at] = if turn & 1 == 0 { b'e' } else { b'E' };
            (token, None)
        });
        for (token, places) in whole.into_iter().chain(points).chain(exponents) {
            let text = core::str::from_utf8(&token).expect("ASCII");
            // What stands around the token is none of it.
            for around in [0, b',', b'7', b'.', b'e', 0xff] {
                if len <= 8 {
                    let mut first = [around; 8];
                    first[..len].copy_from_slice(&token);
                    let expected: Option<f64> = places.map(|_| text.parse().expect("a number"));
                    assert_eq!(crate::short_number(&first, len), expected, "{text}");
                }
                #[cfg(all(target_arch = "aarch64", not(miri)))]
                if len > 1 {
                    let mut window = [around; 32];
                    window[32 - len..].copy_from_slice(&token);
                    let digits = text.replace('.', "");
                    let expected = places.filter(|_| digits.len() <= 19);
                    let expected = expected.map(|places| (digits.parse().expect("digits"), places));
                    assert_eq!(crate::token_digits(&window, len), expected, "{text}");
                }
            }
        }
    }
}

/// Digits behind a point, as many and as close to the middle between two doubles as they come, give the
/// double the standard library reads, or none.
#[cfg(all(target_arch = "aarch64", not(miri)))]
#[test]
fn a_fraction_is_the_nearest_double() {
    let mut seed = 0x9e37_79b9_7f4a_7c15_u64;
    let mut random = || {
        seed ^= seed << 13;
        seed ^= seed >> 7;
        seed ^= seed << 17;
        seed
    };
    let mut told = 0;
    let mut check = |digits: u64, places: usize| {
        let spelled = alloc::format!("{digits}e-{places}");
        let nearest: f64 = spelled.parse().expect("a number");
        let got = crate::nearest_double(digits, places);
        assert!(got.is_none_or(|got| got == nearest), "{spelled}: {got:?}");
        told += usize::from(got.is_some());
        got.is_some()
    };
    for places in 0..=21 {
        for round in 0..20_000 {
            let digits = (random() >> (round % 62)) % 10_000_000_000_000_000_000;
            check(digits, places);
            // The nearest there is to the middle between a double and the next one.
            let double = digits as f64 / 10_f64.powi(places as i32);
            let ten_to = 10_u128.pow(places as u32);
            let (low, high) = (double, f64::from_bits(double.to_bits() + 1));
            if let Some(shift) = (52..90).find(|&n| low * 2_f64.powi(n) >= 9_007_199_254_740_992.0)
                && places > 0
            {
                let middle = (low * 2_f64.powi(shift)) as u128 + (high * 2_f64.powi(shift)) as u128;
                if let Some(product) = middle.checked_mul(ten_to) {
                    let near = (product >> (shift + 1)) as u64;
                    for digits in near.saturating_sub(1)..=near.min(u64::MAX >> 1) + 1 {
                        check(digits, places);
                    }
                }
            }
        }
    }
    // Right in the middle: no double is the nearest, so none is named.
    for places in 1..=3 {
        for step in 0..1000 {
            let odd = (1_u64 << 53) + 1 + 2 * step;
            assert!(!check(odd * 5_u64.pow(places as u32), places));
        }
    }
    assert!(told > 300_000, "only {told} were told");
}

/// Text put in double quotes is the same whether a part of it fits a register or not, and what stood
/// before stays, also where the space for it has to grow.
#[test]
fn quoted_text_is_written_at_every_length() {
    use std::string::String;
    let text = "aé0😀 ".repeat(9);
    let parts = || (0..=40).filter(|&len| text.is_char_boundary(len));
    for (before, name) in parts().flat_map(|a| parts().map(move |b| (a, b))) {
        let (before, name) = (&text[..before], &text[..name]);
        for space in [0, 200] {
            let mut out = String::with_capacity(space);
            out.push('>');
            crate::push_quoted(&mut out, before, name);
            let source = std::format!("{before}'{name}'");
            crate::push_requoted(&mut out, &source, before.len());
            assert_eq!(out, std::format!(">{before}\"{name}\"{before}\"{name}\""));
        }
    }
}
