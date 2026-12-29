//! The `normalize` surface: the seed's TypeScript rule JSON, translated into the Rust rule type, run
//! over the parse outcome and printed as the recorder's `observe.ts` prints it.
//!
//! The rule graph borrows its parts, so every part is leaked: a conformance run translates each
//! seed once and exits, and the seed bank bounds the total.

use partial_json_repair::AzaJsonDocument;
use partial_json_repair::{
    AzaJson, AzaJsonCanonical, AzaJsonNormalizationBounds, AzaJsonNormalizationChangeKind,
    AzaJsonNormalizationConversion, AzaJsonNormalizationConversionFailure,
    AzaJsonNormalizationField, AzaJsonNormalizationKind, AzaJsonNormalizationLiteral,
    AzaJsonNormalizationLookup, AzaJsonNormalizationReading, AzaJsonNormalizationRule,
    AzaJsonNormalizationScale, AzaJsonNormalizationSource, AzaJsonNormalizationSplit,
    AzaJsonNormalizationState, AzaJsonNumber, AzaJsonPathStep, AzaJsonString, AzaJsonSuccess, JSON,
    canonical_of, normalize,
};

fn leak<T>(value: T) -> &'static T {
    Box::leak(Box::new(value))
}

fn member(value: &AzaJson<'static>, name: &str) -> Option<AzaJson<'static>> {
    let AzaJson::Object(object) = value else {
        return None;
    };
    object.get(name)
}

fn number(value: AzaJson<'static>) -> f64 {
    match value {
        AzaJson::Number(AzaJsonNumber::Double(n)) => n,
        AzaJson::Number(AzaJsonNumber::Exact(text)) => text.parse().expect("a seed number"),
        _ => panic!("normalize seed: expected a number"),
    }
}

fn pair(value: Option<AzaJson<'static>>) -> [f64; 2] {
    match value {
        Some(AzaJson::Array(items)) if items.len() == 2 => {
            let mut items = items.iter().map(number);
            [(); 2].map(|()| items.next().unwrap_or(f64::NAN))
        }
        _ => panic!("normalize seed: expected a pair of numbers"),
    }
}

/// A source path: a key string or an array of keys and indices.
fn path(value: AzaJson<'static>) -> &'static [AzaJsonPathStep<'static>] {
    match value {
        AzaJson::String(key) => Box::leak(Box::new([AzaJsonPathStep::Key(key.clone())])),
        AzaJson::Array(steps) => steps
            .iter()
            .map(|step| match step {
                AzaJson::String(key) => AzaJsonPathStep::Key(key.clone()),
                other => AzaJsonPathStep::Index(number(other) as usize),
            })
            .collect::<Vec<_>>()
            .leak(),
        _ => panic!("normalize seed: a source path is a key or an array"),
    }
}

/// `from`: a key, `{root}`, or a list of keys, paths and `{root}` entries.
fn sources(value: AzaJson<'static>) -> &'static [AzaJsonNormalizationSource<'static>] {
    let one = |entry: AzaJson<'static>| match member(&entry, "root") {
        Some(root) => AzaJsonNormalizationSource::Root(path(root)),
        None => AzaJsonNormalizationSource::Current(path(entry)),
    };
    match value {
        AzaJson::Array(entries) => entries.iter().map(one).collect::<Vec<_>>().leak(),
        other => Box::leak(Box::new([one(other)])),
    }
}

fn conversion(value: AzaJson<'static>) -> AzaJsonNormalizationConversion<'static> {
    use AzaJsonNormalizationConversion as C;
    let simple = |kind: &str| match kind {
        "json" => Some(JSON),
        "number" => Some(C::Number),
        "string" => Some(C::String),
        "entries" => Some(C::Entries),
        "mean" => Some(C::Mean),
        "trim" => Some(C::Trim),
        "lowercase" => Some(C::Lowercase),
        _ => None,
    };
    if let AzaJson::String(kind) = value {
        return simple(&kind.text().expect("a seed kind")).expect("a known conversion");
    }
    let kind = member(&value, "kind").and_then(|kind| match kind {
        AzaJson::String(kind) => kind.text().map(|text| text.into_owned()),
        _ => None,
    });
    let kind = kind.expect("a conversion object names its kind");
    let bounds = || {
        AzaJsonNormalizationBounds::new(
            number(member(&value, "min").expect("min")),
            number(member(&value, "max").expect("max")),
        )
        .expect("seed bounds are valid")
    };
    match kind.as_str() {
        "lookup" => {
            let Some(AzaJson::Object(table)) = member(&value, "values") else {
                panic!("lookup values must be an object");
            };
            let entries = table.members().map(|(key, literal)| {
                let literal = match literal {
                    AzaJson::Null => AzaJsonNormalizationLiteral::Null,
                    AzaJson::Bool(b) => AzaJsonNormalizationLiteral::Bool(b),
                    AzaJson::Number(n) => AzaJsonNormalizationLiteral::Number(n.clone()),
                    AzaJson::String(s) => AzaJsonNormalizationLiteral::String(s.clone()),
                    _ => panic!("lookup values are scalars"),
                };
                (key.clone(), literal)
            });
            C::Lookup(leak(AzaJsonNormalizationLookup::new(entries)))
        }
        "scale" => C::Scale(
            AzaJsonNormalizationScale::new(
                pair(member(&value, "from")),
                pair(member(&value, "to")),
            )
            .expect("seed scale is valid"),
        ),
        "clamp" => C::Clamp(bounds()),
        "within" => C::Within(bounds()),
        "round" => match member(&value, "mode").and_then(|mode| match mode {
            AzaJson::String(mode) => mode.text().map(|text| text.into_owned()),
            _ => None,
        }) {
            Some(mode) if mode == "floor" => C::Floor,
            Some(mode) if mode == "ceil" => C::Ceil,
            _ => C::Round,
        },
        "join" => match member(&value, "separator") {
            Some(AzaJson::String(separator)) => C::Join(leak(separator.clone())),
            _ => panic!("join separator is a string"),
        },
        "split" => {
            let parts: Vec<AzaJsonString<'static>> = match member(&value, "separator") {
                Some(AzaJson::String(one)) => vec![one.clone()],
                Some(AzaJson::Array(many)) => many
                    .iter()
                    .map(|part| match part {
                        AzaJson::String(part) => part.clone(),
                        _ => panic!("split separators are strings"),
                    })
                    .collect(),
                _ => panic!("split separator is a string or a list"),
            };
            C::Split(leak(
                AzaJsonNormalizationSplit::new(parts).expect("seed separators are valid"),
            ))
        }
        other => simple(other).expect("a known conversion"),
    }
}

fn conversions(value: AzaJson<'static>) -> &'static [AzaJsonNormalizationConversion<'static>] {
    match value {
        AzaJson::Array(list) => list.iter().map(conversion).collect::<Vec<_>>().leak(),
        one => Box::leak(Box::new([conversion(one)])),
    }
}

fn rules(value: AzaJson<'static>) -> &'static [AzaJsonNormalizationRule<'static>] {
    let AzaJson::Array(list) = value else {
        panic!("first and collect take a list of rules");
    };
    list.iter().map(rule).collect::<Vec<_>>().leak()
}

// recursion bounded: a rule is a hand-written seed a few levels deep, never parsed input.
fn rule(value: AzaJson<'static>) -> AzaJsonNormalizationRule<'static> {
    let from = member(&value, "from")
        .filter(|from| !matches!(from, AzaJson::Null))
        .map(sources);
    let kind = if let Some(AzaJson::Object(fields)) = member(&value, "fields") {
        AzaJsonNormalizationKind::Fields(
            fields
                .members()
                .map(|(name, field)| AzaJsonNormalizationField {
                    name: name.clone(),
                    rule: leak(rule(field)),
                })
                .collect::<Vec<_>>()
                .leak(),
        )
    } else if let Some(items) = member(&value, "items") {
        AzaJsonNormalizationKind::Items(leak(rule(items)))
    } else if let Some(first) = member(&value, "first") {
        AzaJsonNormalizationKind::First(rules(first))
    } else if let Some(collect) = member(&value, "collect") {
        AzaJsonNormalizationKind::Collect {
            rules: rules(collect),
            convert: member(&value, "convert").map_or(&[], conversions),
        }
    } else if let Some(convert) = member(&value, "convert") {
        AzaJsonNormalizationKind::Convert(conversions(convert))
    } else {
        AzaJsonNormalizationKind::Value
    };
    AzaJsonNormalizationRule { from, kind }
}

fn kebab(kind: AzaJsonNormalizationChangeKind) -> (&'static str, Option<&'static str>) {
    use AzaJsonNormalizationChangeKind as K;
    use AzaJsonNormalizationConversionFailure as F;
    match kind {
        K::Select => ("select", None),
        K::Merge => ("merge", None),
        K::WrongShape => ("wrong-shape", None),
        K::RuleCycle => ("rule-cycle", None),
        K::ArrayCapacity => ("array-capacity", None),
        K::Convert => ("convert", None),
        K::ConversionFailed(reason) => (
            "conversion-failed",
            Some(match reason {
                F::Json => "json",
                F::NumberSyntax => "number-syntax",
                F::WrongType => "wrong-type",
                F::InexactNumber => "inexact-number",
                F::NonFinite => "non-finite",
                F::EmptyMean => "empty-mean",
                F::InvalidRange => "invalid-range",
                F::OutOfRange => "out-of-range",
                F::InvalidSeparator => "invalid-separator",
                F::UnmappedValue => "unmapped-value",
            }),
        ),
    }
}

/// Canonical strings of an unordered list, ordered as the recorder's `byCanonical` orders them.
fn sorted(mut entries: Vec<String>) -> String {
    entries.sort_by(|x, y| x.encode_utf16().cmp(y.encode_utf16()));
    format!("[{}]", entries.join(","))
}

/// The `normalize` observation for one seed rule and one parse outcome.
pub(crate) fn observe(
    seed: &AzaJson<'_>,
    parsed: &Result<AzaJsonSuccess<'_, AzaJsonDocument<'_>>, impl Sized>,
) -> String {
    let seed = leak(AzaJsonDocument::from(seed.clone()).into_owned());
    let rule = leak(rule(seed.root()));
    let normalized = match parsed {
        Ok(success) => normalize(
            rule,
            AzaJsonNormalizationReading {
                value: Some(success.value.root()),
                cut: success
                    .completion
                    .as_ref()
                    .and_then(|completion| completion.cut.as_deref()),
                pending: None,
            },
        ),
        Err(_) => normalize(
            rule,
            AzaJsonNormalizationReading {
                value: None,
                cut: None,
                pending: None,
            },
        ),
    };
    let pending = normalized
        .pending
        .iter()
        .map(|entry| {
            let state = match entry.state {
                AzaJsonNormalizationState::Open => "open",
                AzaJsonNormalizationState::Withheld => "withheld",
            };
            format!(
                "{{\"path\":{},\"state\":\"{state}\"}}",
                canonical_of(&entry.path)
            )
        })
        .collect();
    let changes = normalized
        .changes
        .iter()
        .map(|change| {
            let (kind, reason) = kebab(change.kind);
            let reason = reason.map_or_else(|| "null".to_owned(), |reason| format!("\"{reason}\""));
            format!(
                "{{\"path\":{},\"sources\":{},\"kind\":\"{kind}\",\"reason\":{reason}}}",
                canonical_of(&change.path),
                canonical_of(&change.sources)
            )
        })
        .collect();
    let mut value = String::new();
    match &normalized.value {
        Some(found) => found.write_canonical(&mut value),
        None => value.push_str("#undef"),
    }
    let cut = normalized
        .source_cut
        .as_ref()
        .map_or_else(|| "#undef".to_owned(), canonical_of);
    format!(
        "{{\"present\":{},\"value\":{value},\"pending\":{},\"changes\":{},\"sourceCut\":{cut}}}",
        normalized.value.is_some(),
        sorted(pending),
        sorted(changes),
    )
}
