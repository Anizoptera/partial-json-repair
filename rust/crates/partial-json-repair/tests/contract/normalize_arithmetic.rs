//! Exercise declared arithmetic through normalization, including overflowing intermediates.

use partial_json_repair::AzaJsonDocument;
use partial_json_repair::{
    AzaJson, AzaJsonNormalizationBounds as Bounds, AzaJsonNormalizationConversion as Convert,
    AzaJsonNormalizationConversionFailure as Failure, AzaJsonNormalizationKind as Kind,
    AzaJsonNormalizationRule as Rule, AzaJsonNormalizationScale as Scale, AzaJsonNumber as Number,
    normalize,
};

#[test]
fn ranges_reject_bad_declarations_and_preserve_ineligible_source() {
    assert_eq!(Bounds::new(2.0, 1.0), Err(Failure::InvalidRange));
    assert_eq!(Bounds::new(f64::NAN, 1.0), Err(Failure::NonFinite));
    assert_eq!(
        Scale::new([0.0, -0.0], [0.0, 1.0]),
        Err(Failure::InvalidRange)
    );
    assert_eq!(
        Scale::new([0.0, 1.0], [0.0, f64::INFINITY]),
        Err(Failure::NonFinite)
    );
    let bounds = Bounds::new(0.0, 1.0).expect("finite bounds");
    let scale = Scale::new([0.0, 1.0], [0.0, 100.0]).expect("finite scale");
    let steps = [Convert::Within(bounds), Convert::Scale(scale)];
    let rule = Rule {
        kind: Kind::Convert(&steps),
        ..Rule::default()
    };
    let source = AzaJson::Number(Number::Double(2.0));
    let output = normalize(&rule, &source);
    assert_eq!(
        output.value.as_ref().map(AzaJsonDocument::root),
        Some(source.clone())
    );
    assert!(output.changes.iter().any(|entry| entry.kind
        == partial_json_repair::AzaJsonNormalizationChangeKind::ConversionFailed(
            Failure::OutOfRange
        )));
    let source = AzaJson::Number(Number::Double(0.5));
    assert_eq!(
        normalize(&rule, &source)
            .value
            .as_ref()
            .map(AzaJsonDocument::root),
        Some(AzaJson::Number(Number::Double(50.0)))
    );
}

#[test]
fn scaling_survives_finite_extremes_and_keeps_endpoint_signed_zero() {
    for (from, to, input, expected) in [
        ([-f64::MAX, f64::MAX], [-1.0, 1.0], 0.0, 0.0),
        ([0.0, f64::from_bits(1)], [0.0, f64::from_bits(1)], 1.0, 1.0),
        ([0.0, 1.0], [-f64::MAX, 0.0], 2.0, f64::MAX),
        ([1.0, 0.0], [0.0, 100.0], 0.25, 75.0),
        ([0.0, 1.0], [-0.0, 0.0], 0.0, -0.0),
        ([0.0, 1.0], [-0.0, 0.0], 1.0, 0.0),
    ] {
        let step = Convert::Scale(Scale::new(from, to).expect("valid scale"));
        let rule = Rule {
            kind: Kind::Convert(core::slice::from_ref(&step)),
            ..Rule::default()
        };
        let source = AzaJson::Number(Number::Double(input));
        let output = normalize(&rule, &source);
        assert!(
            matches!(output.value.as_ref().map(AzaJsonDocument::root), Some(AzaJson::Number(Number::Double(value))) if value.to_bits() == expected.to_bits()),
            "input {input}, expected {expected}"
        );
    }
    for (min, max, input, expected) in [
        (0.0, 1.0, -0.0, 0.0_f64),
        (-1.0, -0.0, 0.0, -0.0),
        (1.0, 2.0, 3.0, 2.0),
    ] {
        let step = Convert::Clamp(Bounds::new(min, max).expect("valid bounds"));
        let rule = Rule {
            kind: Kind::Convert(core::slice::from_ref(&step)),
            ..Rule::default()
        };
        let source = AzaJson::Number(Number::Double(input));
        assert!(
            matches!(normalize(&rule, &source).value.as_ref().map(AzaJsonDocument::root), Some(AzaJson::Number(Number::Double(value))) if value.to_bits() == expected.to_bits())
        );
    }
}
