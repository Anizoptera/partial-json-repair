use partial_json_repair::{AzaJsonParser, AzaJsonStreamParser, canonical_of};

fn answers(input: &str) -> Vec<Vec<String>> {
    let mut all = vec![
        AzaJsonParser::default()
            .parse_many(input)
            .map(|item| canonical_of(&item))
            .collect(),
        AzaJsonParser::default()
            .parse_many(input.as_bytes())
            .map(|item| canonical_of(&item))
            .collect(),
    ];
    for split in 0..input.len() {
        let mut stream = AzaJsonStreamParser::new(AzaJsonParser::default());
        let mut items = Vec::new();
        for piece in [&input[..split], &input[split..]] {
            items.extend(stream.feed(piece).map(|item| canonical_of(&item)));
        }
        items.extend(stream.end().map(|item| canonical_of(&item)));
        all.push(items);
    }
    all
}

/// A log line cut inside a string costs that line's end, never the record on the next line.
#[test]
fn a_record_cut_inside_a_string_ends_at_the_next_one() {
    let whole = |value: &str| format!(r#"{{"ok":true,"value":{value},"complete":true}}"#);
    let b = r#"{"type":"b","n":2}"#;
    let c = r#"{"type":"c","t":"a } \" {"}"#;
    let nested = r#"{"type":"user","message":{"role":"user","content":"cut her"}}"#;
    for (input, roots) in [
        (
            format!("{{\"n\":1}}\n{}\n{b}\n{c}\n", &nested[..nested.len() - 3]),
            vec![r#"{"n":1}"#, nested, b, c],
        ),
        (
            format!("{{\"a\":\"cut\r\n{b}\r\n{c}"),
            vec![r#"{"a":"cut"}"#, b, c],
        ),
        (format!("{{\"a\":\"cut\n{b}\n"), vec![r#"{"a":"cut"}"#, b]),
    ] {
        let expected: Vec<_> = roots.into_iter().map(whole).collect();
        for (at, got) in answers(&input).into_iter().enumerate() {
            assert_eq!(got, expected, "{at} {input:?}");
        }
    }
}

/// The same line pasted into a text has the rest of that text after it, so it is text.
#[test]
fn json_pasted_on_its_own_line_stays_in_its_string() {
    for (input, value) in [
        (
            "{\"text\":\"see\n{\"a\": 1}\nmore\"}",
            r#"{"text":"see\n{\"a\": 1}\nmore"}"#,
        ),
        (
            "{\"text\":\"see\n{\"a\": 1}\"}",
            r#"{"text":"see\n{\"a\": 1}"}"#,
        ),
        // An escape in it is one of the string, as it is beside it.
        (
            r#"{"text":"see {"a": "b\\n"} there"}"#,
            r#"{"text":"see {\"a\": \"b\\n\"} there"}"#,
        ),
        (
            r#"{"text":"see\t{"a": "b\\n"} there"}"#,
            r#"{"text":"see\t{\"a\": \"b\\n\"} there"}"#,
        ),
    ] {
        for got in answers(input) {
            assert_eq!(
                got,
                [format!(r#"{{"ok":true,"value":{value},"complete":true}}"#)],
                "{input:?}"
            );
        }
    }
}
