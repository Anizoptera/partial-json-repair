//! Entry conversion preserves source values, enumeration order and value-only completion paths.

use partial_json_repair::AzaJsonDocument;
use partial_json_repair::{
    AzaJson, AzaJsonNormalizationConversion as Convert, AzaJsonNormalizationKind as Kind,
    AzaJsonNormalizationRule as Rule, AzaJsonNormalizationSource as Source,
    AzaJsonNormalizationState as State, AzaJsonPathStep as Step, normalize, parse,
};

#[test]
fn entries_order_numeric_keys_without_changing_recovered_objects() {
    let source = parse(r#"{"2":"b","1":"a","01":"leading","4294967295":"outside","4294967294":"last","0":"zero","-0":"minus","constructor":"own","\ud800":"lone"}"#).expect("record");
    let rule = Rule {
        kind: Kind::Convert(&[Convert::Entries]),
        ..Rule::default()
    };
    let output = normalize(&rule, &source);
    let expected = parse(r#"[["0","zero"],["1","a"],["2","b"],["4294967294","last"],["01","leading"],["4294967295","outside"],["-0","minus"],["constructor","own"],["\ud800","lone"]]"#).expect("entry array");
    assert_eq!(
        output.value.as_ref().map(AzaJsonDocument::root),
        Some(expected.value.root())
    );
    let AzaJson::Object(object) = source.value.root() else {
        panic!("source object")
    };
    assert_eq!(
        object.members().next().map(|(key, _)| key),
        Some("2".into())
    );
    assert!(output.pending.is_empty());
}

#[test]
fn entry_keys_are_finished_while_their_values_can_remain_withheld() {
    let source = parse(r#"{"2":2,"1":1"#).expect("pending numeric member");
    let rule = Rule {
        kind: Kind::Convert(&[Convert::Entries]),
        ..Rule::default()
    };
    let output = normalize(&rule, &source);
    assert!(
        output
            .pending
            .iter()
            .any(|entry| entry.path == [Step::Index(0), Step::Index(1)]
                && entry.state == State::Withheld)
    );
    assert!(
        !output
            .pending
            .iter()
            .any(|entry| entry.path == [Step::Index(0), Step::Index(0)])
    );
    let key_path = [Step::Index(0), Step::Index(0)];
    let key = Rule {
        from: Some(&[Source::Current(&key_path)]),
        ..Rule::default()
    };
    assert_eq!(
        normalize(&key, &output)
            .value
            .as_ref()
            .map(AzaJsonDocument::root),
        Some(AzaJson::String("1".into()))
    );
    let value_path = [Step::Index(0), Step::Index(1)];
    let value = Rule {
        from: Some(&[Source::Current(&value_path)]),
        ..Rule::default()
    };
    assert!(normalize(&value, &output).value.is_none());
    let text = r#"{"2":2,"1":123}"#;
    let expected = normalize(&rule, &parse(text).expect("complete record"));
    for split in 1..text.len() {
        let mut stream = partial_json_repair::AzaJsonStreamParser::default().viewed();
        stream.feed(&text[..split]).for_each(drop);
        // Whole-input recovery observes EOF; an open stream does not. Compare equal
        // source states, otherwise an unfinished numeric token makes this a false oracle.
        let mut ended_prefix = partial_json_repair::AzaJsonStreamParser::default().viewed();
        ended_prefix.feed(&text[..split]).for_each(drop);
        ended_prefix.end().for_each(drop);
        let snapshot = ended_prefix.view().expect("view").expect("prefix record");
        let actual = normalize(&rule, &snapshot.detach());
        let source = parse(&text[..split]).expect("prefix recovery");
        let prefix = normalize(&rule, &source);
        assert_eq!(
            actual.value, prefix.value,
            "prefix at {split}: snapshot {snapshot:?}; whole {source:?}"
        );
        assert_eq!(actual.pending, prefix.pending, "completion at {split}");
        stream.feed(&text[split..]).for_each(drop);
        stream.end().for_each(drop);
        let actual = normalize(
            &rule,
            &stream
                .view()
                .expect("view")
                .expect("finished record")
                .detach(),
        );
        assert_eq!(actual.value, expected.value, "finished at {split}");
        assert_eq!(
            actual.pending, expected.pending,
            "finished completion at {split}"
        );
    }
}
