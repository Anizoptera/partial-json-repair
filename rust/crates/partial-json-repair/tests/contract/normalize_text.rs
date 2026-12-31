//! Keep joined text lossless and its canonical completion valid through composition.

use partial_json_repair::AzaJsonDocument;
use partial_json_repair::{
    AzaJson, AzaJsonNormalizationConversion as Convert, AzaJsonNormalizationKind as Kind,
    AzaJsonNormalizationRule as Rule, AzaJsonNormalizationSource as Source,
    AzaJsonNormalizationState as State, AzaJsonPathStep as Step, AzaJsonString, normalize, parse,
};

#[test]
fn joining_collapses_item_completion_and_keeps_lone_surrogates() {
    let separator: AzaJsonString<'_> = " / ".into();
    let rule = Rule {
        kind: Kind::Convert(&[Convert::Join(&separator)]),
        ..Rule::default()
    };
    let source = parse("[\"first\",\"growing").expect("partial strings");
    let output = normalize(&rule, &source);
    assert_eq!(
        output.value.as_ref().map(AzaJsonDocument::root),
        Some(AzaJson::String("first / growing".into()))
    );
    assert!(
        output
            .pending
            .iter()
            .all(|entry| entry.path.is_empty() && entry.state == State::Open)
    );
    assert!(!output.pending.is_empty());
    let lone = AzaJsonString::from(vec![0xd800]);
    let source_document = AzaJsonDocument::array([
        AzaJson::String("first".into()),
        AzaJson::String(lone.lend()),
    ]);
    let source = source_document.root();
    let output = normalize(&rule, source);
    let Some(AzaJson::String(text)) = output.value.as_ref().map(AzaJsonDocument::root) else {
        panic!("joined string")
    };
    assert_eq!(
        text.code_units().collect::<Vec<_>>(),
        vec![102, 105, 114, 115, 116, 32, 47, 32, 0xd800]
    );
    let wrong = parse("[\"first\",false]").expect("mixed array");
    assert_eq!(
        normalize(&rule, &wrong)
            .value
            .as_ref()
            .map(AzaJsonDocument::root),
        Some(wrong.value.root())
    );
}

#[test]
fn collected_joined_digits_wait_for_completion_before_number_conversion() {
    let first = [Step::Index(0)];
    let second = [Step::Index(1)];
    let branches = [
        Rule {
            from: Some(&[Source::Current(&first)]),
            ..Rule::default()
        },
        Rule {
            from: Some(&[Source::Current(&second)]),
            ..Rule::default()
        },
    ];
    let separator: AzaJsonString<'_> = "".into();
    let steps = [Convert::Join(&separator), Convert::Number];
    let rule = Rule {
        kind: Kind::Collect {
            rules: &branches,
            convert: &steps,
        },
        ..Rule::default()
    };
    let source = parse("[\"1\",\"2").expect("partial digits");
    let output = normalize(&rule, &source);
    assert!(
        output.value.is_none(),
        "an unfinished joined token must not publish 12"
    );
    assert!(
        output
            .pending
            .iter()
            .any(|entry| entry.path.is_empty() && entry.state == State::Withheld)
    );
    let text = "[\"1\",\"23\"]";
    let expected = normalize(&rule, &parse(text).expect("finished digits"));
    for split in 1..text.len() {
        let mut stream = partial_json_repair::AzaJsonStreamParser::default().viewed();
        stream.feed(&text[..split]).for_each(drop);
        let snapshot = stream
            .view()
            .expect("view available")
            .expect("prefix array");
        let actual = normalize(&rule, &snapshot.detach());
        // A live quote with nothing after it yet is undecided (prose may follow it), so the view
        // still writes that string: the live answer is the prefix without the quote, while `parse`
        // of the prefix applies the end of input and closes it.
        let closing =
            text[..split].ends_with('"') && text[..split].matches('"').count().is_multiple_of(2);
        let live = if closing {
            &text[..split - 1]
        } else {
            &text[..split]
        };
        let prefix = normalize(&rule, &parse(live).expect("prefix recovery"));
        assert_eq!(actual.value, prefix.value, "prefix at {split}");
        assert_eq!(actual.pending, prefix.pending, "completion at {split}");
        stream.feed(&text[split..]).for_each(drop);
        let actual = normalize(
            &rule,
            &stream
                .view()
                .expect("view available")
                .expect("finished array")
                .detach(),
        );
        assert_eq!(actual.value, expected.value, "finished at {split}");
        assert_eq!(
            actual.pending, expected.pending,
            "finished completion at {split}"
        );
    }
}
