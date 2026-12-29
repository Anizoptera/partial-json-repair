//! Check work pauses against ordinary recovery, including the source units a limit actually bounds.

use super::{AzaJsonInput, tests::finish};
use crate::options::{AzaJsonDiagnosticsMode, AzaJsonParser};
use alloc::{format, vec::Vec};
use core::num::NonZeroUsize;

#[test]
fn work_paused_word_limits_match_direct_recovery() {
    const WORK: usize = 7;
    let run = WORK * 3;
    let defaults = AzaJsonParser::default();
    for text in [
        "alpha".repeat(run),
        "undefined".into(),
        "true".into(),
        "alpha😀".repeat(run),
        format!("{}tail  ", "alpha ".repeat(run)),
        format!("{} // comment\n", "alpha".repeat(run)),
        format!("{}end", "alpha\u{2000}".repeat(run)),
        "http://example.test/".repeat(run),
    ] {
        let source = format!("{{text: {text}}}");
        let wide: Vec<u16> = source.encode_utf16().collect();
        let mut malformed = source.as_bytes().to_vec();
        let start = source.find(": ").expect("value separator") + 2;
        let end = malformed.len() - 1;
        malformed[start..end].fill(0x80);
        let mut utf32 = alloc::vec![0xff, 0xfe, 0, 0];
        for c in source.chars() {
            utf32.extend(u32::from(c).to_le_bytes());
        }
        let mut invalid32 = utf32.clone();
        let at = 4 * (1 + source[..start].chars().count());
        invalid32[at..at + 4].copy_from_slice(&0xd800u32.to_le_bytes());
        let mut utf16 = alloc::vec![0xff, 0xfe];
        for unit in source.encode_utf16() {
            utf16.extend(unit.to_le_bytes());
        }
        let mut surrogate16 = utf16.clone();
        let at = 2 * (1 + source[..start].encode_utf16().count());
        surrogate16[at..at + 2].copy_from_slice(&0xd800u16.to_le_bytes());
        for input in [
            AzaJsonInput::Text(&source),
            AzaJsonInput::Bytes(source.as_bytes()),
            AzaJsonInput::Utf16(&crate::AzaJsonUtf16::new(&wide)),
            AzaJsonInput::Bytes(&malformed),
            AzaJsonInput::Bytes(&utf32),
            AzaJsonInput::Bytes(&invalid32),
            AzaJsonInput::Bytes(&utf16),
            AzaJsonInput::Bytes(&surrogate16),
        ] {
            for max_retained in [
                NonZeroUsize::MIN,
                NonZeroUsize::new(WORK + 1).expect("positive bound"),
                defaults.max_retained,
            ] {
                for diagnostics in [AzaJsonDiagnosticsMode::Off, AzaJsonDiagnosticsMode::On] {
                    for fail_fast in [false, true] {
                        let parser = AzaJsonParser {
                            max_retained,
                            diagnostics,
                            fail_fast,
                            ..AzaJsonParser::default()
                        };
                        assert_eq!(
                            finish(parser.operation(input)),
                            parser.parse(input),
                            "input {input:?}, retained {max_retained}, reports {diagnostics:?}, fail_fast {fail_fast}"
                        );
                    }
                }
            }
        }
    }
}
