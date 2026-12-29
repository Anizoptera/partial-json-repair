//! Explicit scalar conversions share recovery's numeric interpretation and preserve failed input.

use super::normalize_types::{
    AzaJsonNormalizationConversion as Conversion, AzaJsonNormalizationConversionFailure as Failure,
    AzaJsonNormalizationJsonReport,
};
use crate::{AzaJson, AzaJsonDocument, AzaJsonNumber, AzaJsonString};
use alloc::borrow::{Cow, ToOwned};
use alloc::string::String;
use alloc::vec::Vec;

#[derive(Clone, Copy)]
pub(super) enum CompletionShape {
    Source,
    Scalar,
    Entries,
    Split { prefix_stable: bool },
}
pub(super) enum Converted {
    Value {
        value: AzaJsonDocument<'static>,
        completion: CompletionShape,
        json: Vec<AzaJsonNormalizationJsonReport>,
    },
    JsonFailed {
        value: Option<AzaJsonDocument<'static>>,
        json: Vec<AzaJsonNormalizationJsonReport>,
    },
    Withheld,
}
#[derive(Clone, Copy)]
pub(super) enum InputCompletion {
    Complete,
    SourceOpen,
    ContributorsOpen,
}

pub(super) fn convert(
    input: &AzaJson<'_>,
    steps: &[Conversion<'_>],
    mut input_completion: InputCompletion,
) -> Result<Converted, Failure> {
    // Borrow until a step produces new scalar data; a wrong-type container needs no trial copy.
    let mut converted: Option<AzaJsonDocument<'static>> = None;
    let mut completion = CompletionShape::Source;
    let mut stable_prefix = true;
    let mut json = Vec::new();
    for step in steps {
        let value: &AzaJson<'_> = &match &converted {
            Some(value) => value.root(),
            None => input.clone(),
        };
        // Eligibility follows the current value, not the original shape. A partial
        // mean is useful; digits made from unfinished joined text are not settled.
        if !matches!(input_completion, InputCompletion::Complete)
            && step.requires_complete()
            && !(matches!(step, Conversion::Mean)
                && matches!(input_completion, InputCompletion::ContributorsOpen))
            && !matches!(value, AzaJson::Number(_))
        {
            return Ok(Converted::Withheld);
        }
        let next = match step {
            Conversion::Json(reader) => {
                let AzaJson::String(text) = value else {
                    continue;
                };
                let reading =
                    (reader.read)(text, !matches!(input_completion, InputCompletion::Complete));
                let reading = match reading {
                    Ok(Some(reading)) => reading,
                    Ok(None) => return Ok(Converted::Withheld),
                    Err(failure) => {
                        let mut value = None;
                        let failure = failure.map_recovered(|recovered| {
                            value = Some(recovered);
                        });
                        json.push(Err(failure));
                        return Ok(Converted::JsonFailed { value, json });
                    }
                };
                // Decoded token completion replaces outer-string completion. Collected
                // contributors cannot grant a decoded unfinished array a partial-mean exemption.
                input_completion = if reading.completion.cut.is_some() {
                    InputCompletion::SourceOpen
                } else {
                    InputCompletion::Complete
                };
                let withheld = reading.completion.cut.as_ref().is_some_and(|cut| {
                    cut.path.is_empty()
                        && matches!(
                            cut.kind,
                            crate::AzaJsonCutKind::Number
                                | crate::AzaJsonCutKind::Missing
                                | crate::AzaJsonCutKind::Discarded
                        )
                });
                json.push(Ok(reading.completion));
                if withheld {
                    return Ok(Converted::Withheld);
                }
                completion = CompletionShape::Source;
                stable_prefix = true;
                reading.value
            }
            Conversion::Lookup(lookup) => {
                let AzaJson::String(key) = value else {
                    return Err(Failure::WrongType);
                };
                lookup.read(key).ok_or(Failure::UnmappedValue)?.into()
            }
            Conversion::Split(split) => {
                let AzaJson::String(text) = value else {
                    return Err(Failure::WrongType);
                };
                completion = CompletionShape::Split {
                    prefix_stable: stable_prefix && split.prefix_stable,
                };
                split.read(text)
            }
            Conversion::Entries => {
                let AzaJson::Object(object) = value else {
                    return Err(Failure::WrongType);
                };
                completion = CompletionShape::Entries;
                super::normalize_records::entries(object)
            }
            Conversion::Join(separator) => {
                if matches!(value, AzaJson::String(_)) {
                    continue;
                }
                let AzaJson::Array(values) = value else {
                    return Err(Failure::WrongType);
                };
                completion = CompletionShape::Scalar;
                stable_prefix = false;
                AzaJson::String(super::normalize_text::join(values, separator)?).into()
            }
            Conversion::Number => match value {
                AzaJson::Number(_) => continue,
                AzaJson::String(text) => {
                    let text = text.text().ok_or(Failure::NumberSyntax)?;
                    let text = text.trim_matches(|c: char| {
                        crate::chars::is_ws(u32::from(c))
                            || crate::chars::is_extra_whitespace(u32::from(c))
                    });
                    // Explicit conversion reuses numeric extent and fidelity, not a JSON-only gate.
                    // Requiring the full token prevents a valid prefix from swallowing unrelated text.
                    if crate::number::token_end(text.len(), 0, |at| {
                        text.as_bytes().get(at).map_or(0, |&unit| u32::from(unit))
                    }) != text.len()
                        || text.is_empty()
                        // Extent scanning may wait after `_`; a completed string cannot finish it.
                        || text.ends_with('_')
                    {
                        return Err(Failure::NumberSyntax);
                    }
                    AzaJson::Number(
                        crate::number::read(text, false)
                            .ok_or(Failure::NumberSyntax)?
                            .into_owned(),
                    )
                    .into()
                }
                _ => return Err(Failure::NumberSyntax),
            },
            Conversion::String => {
                if matches!(value, AzaJson::String(_)) {
                    continue;
                }
                AzaJson::String(scalar_text(value)?.into()).into()
            }
            Conversion::Trim => match value {
                AzaJson::String(text) => match trim(text) {
                    Some(text) => AzaJson::String(text).into(),
                    None => continue,
                },
                _ => return Err(Failure::WrongType),
            },
            Conversion::Lowercase => match value {
                AzaJson::String(text) => {
                    stable_prefix = false;
                    AzaJson::String(lowercase(text)).into()
                }
                _ => return Err(Failure::WrongType),
            },
            Conversion::Round | Conversion::Floor | Conversion::Ceil => {
                let number = super::normalize_numeric::finite(value)?;
                AzaJson::Number(AzaJsonNumber::Double(round(number, *step))).into()
            }
            Conversion::Within(bounds) => {
                let number = super::normalize_numeric::finite(value)?;
                if !bounds.contains(number) {
                    return Err(Failure::OutOfRange);
                }
                AzaJson::Number(AzaJsonNumber::Double(number)).into()
            }
            Conversion::Clamp(bounds) => {
                let number = super::normalize_numeric::finite(value)?;
                AzaJson::Number(AzaJsonNumber::Double(bounds.clamp(number))).into()
            }
            Conversion::Scale(scale) => {
                let number = super::normalize_numeric::finite(value)?;
                AzaJson::Number(AzaJsonNumber::Double(scale.read(number)?)).into()
            }
            Conversion::Mean => {
                let AzaJson::Array(values) = value else {
                    return Err(Failure::WrongType);
                };
                if values.is_empty() {
                    return Err(Failure::EmptyMean);
                }
                let mut mean = 0.0;
                for (index, value) in values.iter().enumerate() {
                    let number = super::normalize_numeric::finite(&value)?;
                    let count = (index + 1) as f64;
                    // Same-sign differences cannot overflow; opposite signs need weighted
                    // terms. Dividing each value first would erase repeated subnormals.
                    mean = if index == 0 {
                        number
                    } else if sign(mean) == sign(number) {
                        mean + (number - mean) / count
                    } else {
                        mean * (1.0 - 1.0 / count) + number / count
                    };
                }
                if !mean.is_finite() {
                    return Err(Failure::NonFinite);
                }
                AzaJson::Number(AzaJsonNumber::Double(mean)).into()
            }
        };
        converted = Some(next);
    }
    Ok(Converted::Value {
        value: converted.unwrap_or_else(|| input.clone().detach()),
        completion,
        json,
    })
}

// Finite doubles beyond this boundary are already integers. Below it, i64 truncation
// is exact and in range; retain negative zero before applying JavaScript's tie direction.
fn round(number: f64, step: Conversion<'_>) -> f64 {
    if number.abs() >= (1_u64 << (f64::MANTISSA_DIGITS - 1)) as f64 {
        return number;
    }
    let truncated = (number as i64) as f64;
    let truncated = if truncated == 0.0 && number.is_sign_negative() {
        -0.0
    } else {
        truncated
    };
    let fraction = number - truncated;
    match step {
        Conversion::Floor if fraction < 0.0 => truncated - 1.0,
        Conversion::Ceil if fraction > 0.0 => truncated + 1.0,
        Conversion::Round if fraction >= 0.5 => truncated + 1.0,
        Conversion::Round if fraction < -0.5 => truncated - 1.0,
        _ => truncated,
    }
}

// JavaScript sign compares both signed zeros equally, but distinguishes zero from positives.
pub(super) fn sign(value: f64) -> i8 {
    if value == 0.0 {
        0
    } else if value.is_sign_negative() {
        -1
    } else {
        1
    }
}

fn scalar_text(value: &AzaJson<'_>) -> Result<String, Failure> {
    Ok(match value {
        AzaJson::Null => "null".into(),
        AzaJson::Undefined => "undefined".into(),
        AzaJson::Bool(value) => if *value { "true" } else { "false" }.into(),
        AzaJson::Number(AzaJsonNumber::Exact(text)) => text.as_ref().into(),
        AzaJson::Number(AzaJsonNumber::Double(value)) => {
            if value.is_nan() {
                "NaN".into()
            } else if value.is_infinite() {
                if value.is_sign_negative() {
                    "-Infinity"
                } else {
                    "Infinity"
                }
                .into()
            } else if *value == 0.0 && value.is_sign_negative() {
                "-0".into()
            } else {
                let mut text = String::new();
                crate::canonical::write_f64(*value, &mut text);
                text
            }
        }
        _ => return Err(Failure::WrongType),
    })
}

// Rust's Unicode whitespace includes NEL and excludes BOM; neither matches JavaScript trim.
fn space(unit: u32) -> bool {
    matches!(unit, 0x0009..=0x000d | 0x0020 | 0x00a0 | 0x1680 | 0x2000..=0x200a | 0x2028 | 0x2029 | 0x202f | 0x205f | 0x3000 | 0xfeff)
}

fn trim(text: &AzaJsonString<'_>) -> Option<AzaJsonString<'static>> {
    match text {
        AzaJsonString::Text(text) => {
            let trimmed = text.trim_matches(|character| space(u32::from(character)));
            if trimmed.len() == text.len() {
                None
            } else {
                Some(AzaJsonString::Text(Cow::Owned(trimmed.to_owned())))
            }
        }
        AzaJsonString::Wtf8(_) => {
            let units: Vec<u16> = text.code_units().collect();
            let start = units
                .iter()
                .position(|unit| !space(u32::from(*unit)))
                .unwrap_or(units.len());
            let end = units
                .iter()
                .rposition(|unit| !space(u32::from(*unit)))
                .map_or(start, |index| index + 1);
            if start == 0 && end == units.len() {
                None
            } else {
                Some(AzaJsonString::from_units(units[start..end].iter().copied()))
            }
        }
    }
}

fn lowercase(text: &AzaJsonString<'_>) -> AzaJsonString<'static> {
    match text {
        AzaJsonString::Text(text) => text.to_lowercase().into(),
        AzaJsonString::Wtf8(_) => {
            // A lone surrogate is a casing boundary, not replacement-character data.
            let mut output = Vec::new();
            let mut run = String::new();
            for character in char::decode_utf16(text.code_units()) {
                match character {
                    Ok(character) => run.push(character),
                    Err(error) => {
                        output.extend(run.to_lowercase().encode_utf16());
                        run.clear();
                        output.push(error.unpaired_surrogate());
                    }
                }
            }
            output.extend(run.to_lowercase().encode_utf16());
            output.into()
        }
    }
}
