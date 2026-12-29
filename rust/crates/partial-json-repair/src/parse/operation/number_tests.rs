//! A long number may be left at any step: extent, digits and policy survive the pause.

use super::{AzaJsonInput, tests::finish};
use crate::options::{AzaJsonDiagnosticsMode, AzaJsonParser};
use alloc::{format, vec::Vec};

#[test]
fn numeric_conversion_preserves_spelling_exactness_and_policy() {
    let run = 2 * f64::MAX_EXP as usize;
    for spelling in [
        format!("0.{}1", "0".repeat(run)),
        format!("1.{}1", "0".repeat(run)),
        format!("-0e+{}", "0".repeat(run)),
        format!("1{}e-{run}", "0".repeat(run)),
        format!("+{}12.5", "0".repeat(run)),
        format!("{}1", "1_".repeat(run)),
        format!("{}.", "1".repeat(run)),
        "1.2.3".repeat(run),
        "-0x0".into(),
        "0xffffffffffffffff".into(),
        format!("+0x{}1", "0".repeat(run)),
        format!("0x{}f", "f_".repeat(run / 4)),
        format!("0b1{}", "0".repeat(run)),
        format!("-0o{}7", "7".repeat(run / 4)),
    ] {
        let source = format!("{{\"number\":{spelling}}} {{\"later\":true}}");
        let wide: Vec<u16> = source.encode_utf16().collect();
        for exact_numbers in [false, true] {
            let parser = AzaJsonParser {
                exact_numbers,
                diagnostics: AzaJsonDiagnosticsMode::On,
                ..AzaJsonParser::default()
            };
            for input in [
                AzaJsonInput::Text(&source),
                AzaJsonInput::Bytes(source.as_bytes()),
                AzaJsonInput::Utf16(&crate::AzaJsonUtf16::new(&wide)),
            ] {
                assert_eq!(finish(parser.operation(input)), parser.parse(input));
                assert_eq!(finish(parser.repair_operation(input)), parser.repair(input));
                assert_eq!(
                    finish(parser.span_operation(input)),
                    parser.find_json_span(input)
                );
            }
        }
    }
}
