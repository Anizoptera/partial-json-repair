//! `gather` hands out while it reads what `walk` meets in the document `parse` makes, whatever the text and
//! the settings, and a caller never sees that it started over.

use partial_json_repair::{
    AzaJsonDangerousKeyPolicy, AzaJsonDocument, AzaJsonDuplicateKeys, AzaJsonInput, AzaJsonNumbers,
    AzaJsonParser, AzaJsonPassing, AzaJsonPassingValue as Value, AzaJsonUtf16, gather,
};

use crate::corpus_splits::corpus_texts;

fn told(met: AzaJsonPassing<'_>) -> String {
    format!("{met:?}")
}

fn gathered(
    parser: &AzaJsonParser,
    input: AzaJsonInput<'_>,
) -> Result<(Vec<String>, String), String> {
    let read = parser.gather(input, Vec::new, |all: &mut Vec<String>, met| {
        all.push(told(met))
    });
    read.map(|read| {
        let rest = format!("{:?} {:?} {}", read.completion, read.span, read.more);
        (read.value, rest)
    })
    .map_err(|failed| format!("{failed:?}"))
}

fn walked(
    parser: &AzaJsonParser,
    input: AzaJsonInput<'_>,
) -> Result<(Vec<String>, String), String> {
    let all = |value: &AzaJsonDocument<'_>| value.walk().map(|met| told(met.into())).collect();
    parser
        .parse(input)
        .map(|read| {
            let rest = format!("{:?} {:?} {}", read.completion, read.span, read.more);
            (all(&read.value), rest)
        })
        .map_err(|failed| format!("{failed:?}"))
}

/// Settings which change what a document holds, or what is told of it.
fn parsers() -> Vec<AzaJsonParser> {
    let default = AzaJsonParser::default();
    vec![
        default.clone(),
        AzaJsonParser {
            numbers: AzaJsonNumbers::WHILE_PARSING,
            locations: true,
            ..default.clone()
        },
        AzaJsonParser {
            exact_numbers: true,
            ..default.clone()
        },
        AzaJsonParser {
            duplicate_keys: AzaJsonDuplicateKeys::Resolve,
            ..default.clone()
        },
        AzaJsonParser {
            on_dangerous_key: AzaJsonDangerousKeyPolicy::Drop,
            object_only: true,
            ..default
        },
        AzaJsonParser::strict(),
    ]
}

/// How the values of `text` come otherwise than in a walk.
pub(crate) fn differs(parser: &AzaJsonParser, text: &str) -> Option<String> {
    let (now, document) = (gathered(parser, text.into()), walked(parser, text.into()));
    (now != document).then(|| format!("gathered: {now:?}\n  walked: {document:?}"))
}

fn agrees(parser: &AzaJsonParser, text: &str) {
    assert_eq!(differs(parser, text), None, "{text:?}");
}

#[test]
fn every_value_comes_once_with_its_name_and_depth() {
    let text = r#" {"a" : [1, -2.5,"x\n",{ "é":null }, [] ,[true]],"b":{},"c":12345678901234567890, "a":false} "#;
    let read = gather(text, Vec::new, |all: &mut Vec<_>, met| {
        let value = match met.value {
            Value::Null => "null".to_owned(),
            Value::Undefined => "undefined".to_owned(),
            Value::Bool(value) => value.to_string(),
            Value::Number(number) => format!("{:?}", number.as_u64().ok_or(number.nearest())),
            Value::String(text) => format!("{:?}", text.as_str()),
            Value::ArrayBegins => "[".to_owned(),
            Value::ObjectBegins => "{".to_owned(),
        };
        let key = met.key.and_then(|key| key.as_str().map(str::to_owned));
        all.push((met.depth, key.unwrap_or_default(), value));
    });
    let expected = [
        (0, "", "{"),
        (1, "a", "["),
        (2, "", "Ok(1)"),
        (2, "", "Err(-2.5)"),
        (2, "", "Some(\"x\\n\")"),
        (2, "", "{"),
        (3, "é", "null"),
        (2, "", "["),
        (2, "", "["),
        (3, "", "true"),
        (1, "b", "{"),
        (1, "c", "Ok(12345678901234567890)"),
        (1, "a", "false"),
    ];
    let expected = expected.map(|(depth, key, value)| (depth, key.to_owned(), value.to_owned()));
    assert_eq!(read.unwrap().value, expected);
}

#[test]
fn what_was_made_of_text_that_proves_damaged_is_dropped() {
    let starts = |text: &str| {
        let mut starts = 0;
        let begin = || {
            starts += 1;
            Vec::new()
        };
        let read = gather(text, begin, |all: &mut Vec<String>, met| {
            all.push(told(met))
        });
        (read.unwrap().value.len(), starts)
    };
    assert_eq!(starts("[1,2,3]"), (4, 1));
    assert_eq!(starts("[1,2,3 4]"), (5, 2));
    assert_eq!(starts("prose first [1,2,3]"), (4, 1));
    assert!(gather("no value", || (), |(), _| {}).is_err());
}

#[test]
fn it_meets_what_a_walk_of_the_document_meets() {
    let deep = |levels: usize| "[".repeat(levels) + "{\"a\":7}" + &"]".repeat(levels);
    let odd = [
        "[1,2,]",
        "{\"a\":1,}",
        "[,]",
        "[1,,2]",
        "{\"a\":]",
        "{\"a\":1,]",
        "]",
        "[1]]",
        "\"\\ud800\"",
        "{\"\\ud800\":[\"\\u00e9\"]}",
        "\"a\nb\"",
        "{\"__proto__\":1,\"a\":1,\"a\":2}",
        "[true,false, null,true  ,true,1,null,\"a\",false,[null],true,{\"a\":true,\"b\":null}]",
        "[true,tru]",
        "[null,fals]",
        "[false,nul",
        "[true,true,]",
        "{\"a\":true,false}",
        "[true,True,true]",
        "[1e400,1e-400,-0,0.1e1,9007199254740993,-9007199254740993,1.0]",
    ];
    // One string is all of these texts, or all but what follows it.
    let plain = "a plain text of more than sixteen bytes";
    let lone = [
        format!("\"{plain}\""),
        format!("\"{plain}\" \n"),
        format!(" \"{plain}\""),
        format!("\"{plain}\" x"),
        format!("\"{plain}\",1"),
        format!("\"{plain}"),
        format!("\"{plain}\\u0061\\\"{plain}\""),
        format!("\"{plain}é{plain}\""),
        format!("\"{plain}\u{7f}\u{200b}\""),
        format!("\"{plain}\n{plain}\""),
        "\"\"".to_owned(),
    ];
    let texts = odd.iter().map(|&text| text.to_owned()).chain(lone);
    let nested = [1, 63, 64, 65, 129, 1023, 1024, 1025, 2000].map(deep);
    for text in texts.chain(nested) {
        for parser in &parsers() {
            agrees(parser, &text);
        }
    }
    for text in corpus_texts() {
        for parser in &parsers() {
            agrees(parser, &text);
        }
        // Cut at some places: what was handed out before the end proved missing comes again.
        let places: Vec<usize> = text.char_indices().map(|(at, _)| at).collect();
        for cut in places.iter().step_by(places.len() / 7 + 1) {
            agrees(&AzaJsonParser::default(), &text[..*cut]);
        }
        let default = AzaJsonParser::default();
        let units: Vec<u16> = text.encode_utf16().collect();
        let (bytes, units) = (text.as_bytes(), AzaJsonUtf16::new(&units));
        for input in [AzaJsonInput::from(bytes), AzaJsonInput::from(&units)] {
            assert_eq!(
                gathered(&default, input),
                walked(&default, input),
                "{text:?}"
            );
        }
    }
}

#[test]
fn bytes_that_are_no_text_come_as_the_document_has_them() {
    for bytes in [&b"[\"a\xff\",1]"[..], b"{\"\xc3\":\"\xe2\x82\"}", b"[\xff]"] {
        for parser in &parsers() {
            let input = || AzaJsonInput::from(bytes);
            assert_eq!(
                gathered(parser, input()),
                walked(parser, input()),
                "{bytes:?}"
            );
        }
    }
}

/// At each length where a number goes from one of its readers to the next, whole or malformed.
#[test]
fn numbers_of_every_shape_are_those_of_the_document() {
    let mut numbers = vec!["/".to_owned(), "-/".to_owned(), "--1".to_owned()];
    for sign in ["", "-"] {
        for whole in [
            "",
            "0",
            "7",
            "01",
            "1234567",
            "12345678",
            "12345678901",
            "123456789012",
        ] {
            for rest in [
                "",
                ".",
                ".0",
                ".5",
                ".1234567",
                ".12345678",
                "e2",
                "E",
                ".5e1",
                "./",
            ] {
                numbers.push(format!("{sign}{whole}{rest}"));
            }
        }
    }
    for number in numbers {
        for text in [
            format!("[{number}]"),
            format!("[3,{number},\"a\",{number} , {number},[4]]"),
            format!("{{\"a\":{number},\"b\":{number} }}"),
            number,
        ] {
            for parser in &parsers() {
                agrees(parser, &text);
            }
        }
    }
}

/// The loop for lists of words takes a small total along and leaves a large one where it is.
#[test]
fn a_total_of_any_size_meets_the_same_values() {
    let text =
        r#"{"a":[true,false,null,1,null,"b",false],"c":[[null, true],true,{"d":null}],"e":false}"#;
    let small = gather(text, Vec::new, |all: &mut Vec<String>, met| {
        all.push(told(met));
    });
    let large = gather(
        text,
        || ([0_usize; 64], Vec::new()),
        |(depths, all): &mut ([usize; 64], Vec<String>), met| {
            depths[met.depth] += 1;
            all.push(told(met));
        },
    );
    let (small, (depths, large)) = (small.expect("clean").value, large.expect("clean").value);
    assert_eq!(small, large);
    assert_eq!(depths[..5], [1, 3, 10, 3, 0]);
}
