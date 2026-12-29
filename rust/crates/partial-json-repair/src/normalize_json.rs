//! Imported decoding uses the same engines as ordinary recovery, without imposing EOF on live text.

use crate::{
    AzaJsonChunk, AzaJsonInput, AzaJsonNormalizationConversion, AzaJsonNormalizationJson,
    AzaJsonRecovery, AzaJsonString, AzaJsonUtf16,
};
use alloc::boxed::Box;
use alloc::vec::Vec;

/// Recover JSON-encoded fields; enabling the feature alone retains no decoder in other mappings.
pub const JSON: AzaJsonNormalizationConversion<'static> =
    AzaJsonNormalizationConversion::Json(AzaJsonNormalizationJson { read });

fn read(text: &AzaJsonString<'_>, incomplete: bool) -> super::normalize_types::JsonReading {
    // A lone surrogate is string data here, as in the JavaScript source, so such text is read
    // as UTF-16 (raw WTF-8 bytes would decode it as invalid UTF-8 instead).
    if incomplete {
        // The stream reader takes raw chunks, so lone-surrogate text goes in as code units.
        let units: Vec<u16>;
        return crate::stream::decode_unfinished(match text {
            AzaJsonString::Text(text) => AzaJsonChunk::Text(text),
            AzaJsonString::Wtf8(_) => {
                units = text.code_units().collect();
                AzaJsonChunk::Utf16(&units)
            }
        });
    }
    // Whole input adopts the string's WTF-8 bytes as converted UTF-16: no code-unit round trip.
    let utf16: AzaJsonUtf16;
    let input = match text {
        AzaJsonString::Text(text) => AzaJsonInput::Text(text),
        AzaJsonString::Wtf8(bytes) => {
            utf16 = AzaJsonUtf16::from_wtf8(bytes.to_vec());
            AzaJsonInput::Utf16(&utf16)
        }
    };
    crate::parse(input)
        .map(|success| {
            Some(AzaJsonRecovery {
                value: success.value.into_owned(),
                completion: success.completion.unwrap_or_default(),
            })
        })
        .map_err(|failed| Box::new(failed.failure.into_owned()))
}
