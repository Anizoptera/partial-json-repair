//! Build requested text without losing lone surrogates or re-encoding ordinary UTF-8 input.

use super::normalize_types::AzaJsonNormalizationConversionFailure as Failure;
use crate::{AzaJson, AzaJsonArray, AzaJsonString};
use alloc::string::String;

pub(super) fn join(
    values: &AzaJsonArray<'_>,
    separator: &AzaJsonString<'_>,
) -> Result<AzaJsonString<'static>, Failure> {
    let mut output: AzaJsonString<'static> = String::new().into();
    for (index, value) in values.iter().enumerate() {
        let AzaJson::String(text) = value else {
            return Err(Failure::WrongType);
        };
        if index != 0 {
            append(&mut output, separator);
        }
        append(&mut output, &text);
    }
    Ok(output)
}

fn append(output: &mut AzaJsonString<'static>, text: &AzaJsonString<'_>) {
    output.push(text);
}
