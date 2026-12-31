//! Clean lines are read many at a time: the items are those of reading each line alone, in order,
//! whatever stands between them.

use super::AzaJsonManyOperation;
use crate::{AzaJsonInput, AzaJsonParseFailure, AzaJsonParser};
use alloc::format;
use alloc::string::String;
use alloc::vec::Vec;

#[test]
fn clean_lines_read_as_each_line_alone() {
    let cases: &[(&str, &[&str])] = &[
        ("{\"i\":1}\n{\"i\":2}\n", &["{\"i\":1}", "{\"i\":2}"]),
        (
            "{\"i\":1}\r\n[2, 3]\r\n  {\"a\":[{}]}",
            &["{\"i\":1}", "[2,3]", "{\"a\":[{}]}"],
        ),
        ("\n\n{\"i\":1}\n\n", &["{\"i\":1}"]),
        ("{\"i\":1}\n{\"i\":2", &["{\"i\":1}", "{\"i\":2}"]),
        (
            "{\"i\":1}\n{\"i\" 2}\n{\"j\":3}\n",
            &["{\"i\":1}", "{\"i\":2}", "{\"j\":3}"],
        ),
        (
            "{\"i\":1} {\"i\":2}\n{\"j\":3}\n",
            &["{\"i\":1}", "{\"i\":2}", "{\"j\":3}"],
        ),
        ("{\"i\":1}\nnote: {\"i\":2}\n", &["{\"i\":1}", "{\"i\":2}"]),
        (
            "{\"i\":1}\n42\n{\"j\":3}\n",
            &["{\"i\":1}", "42", "{\"j\":3}"],
        ),
        ("{\"i\":1}\n\"s\"\n", &["{\"i\":1}", "\"s\""]),
        (
            "{\"a\":1,\"a\":2}\n{\"__proto__\":1}\n",
            &["{\"a\":1,\"a\":2}", "{\"__proto__\":1}"],
        ),
        ("{\"i\":1}\n// tail\n", &["{\"i\":1}"]),
    ];
    for locations in [false, true] {
        let options = AzaJsonParser {
            locations,
            ..AzaJsonParser::default()
        };
        for &(text, values) in cases {
            let items: Vec<_> = options.parse_many(text).collect();
            assert_eq!(items.len(), values.len(), "{text:?}");
            for (item, value) in items.iter().zip(values) {
                let item = item.as_ref().expect("no refusal");
                assert_eq!(
                    item.value,
                    options.parse(*value).expect("clean").value,
                    "{text:?}"
                );
                assert_eq!(item.span.is_some(), locations);
            }
        }
        for text in ["", "   \n", "prose only"] {
            let items: Vec<_> = options.parse_many(text).collect();
            assert!(
                matches!(&items[..], [Err(failed)] if failed.failure == AzaJsonParseFailure::NoJsonFound),
                "{text:?}"
            );
        }
    }
}

/// Values past one batch, and a damaged line late in a later one: nothing is lost or repeated, read
/// at once or in steps that end within a line.
#[test]
fn batches_hand_over_every_line() {
    let options = AzaJsonParser::default();
    let mut text = String::new();
    for i in 0..20_000 {
        text.push_str(&format!("{{\"i\":{i},\"s\":\"x\"}}\n"));
    }
    text.push_str("{\"i\" 20000}\n{\"i\":20001}\n");
    let whole: Vec<_> = options.parse_many(text.as_str()).collect();
    let mut stepped = Vec::new();
    let mut many = options.parse_many(text.as_str());
    loop {
        match many.step(core::num::NonZeroUsize::MIN) {
            core::task::Poll::Pending => {}
            core::task::Poll::Ready(Some(item)) => stepped.push(item),
            core::task::Poll::Ready(None) => break,
        }
    }
    assert_eq!(whole.len(), 20_002);
    assert_eq!(stepped, whole);
    for (i, item) in whole.iter().enumerate() {
        let root = item.as_ref().expect("no refusal").value.root();
        let crate::AzaJson::Object(object) = root else {
            panic!("a line is an object");
        };
        assert_eq!(
            format!("{:?}", object.get("i")),
            format!(
                "{:?}",
                Some(crate::AzaJson::Number(crate::AzaJsonNumber::Double(
                    i as f64
                )))
            )
        );
    }
}

/// An item shares its batch's Document: it must stay readable after the iterator and every
/// other item of the batch are dropped.
#[test]
fn an_item_outlives_its_batch_siblings() {
    let options = AzaJsonParser::default();
    let text = "{\"i\":1}\n{\"i\":2}\n{\"i\":3}\n";
    let kept = {
        let mut many = AzaJsonManyOperation::start(&options, AzaJsonInput::from(text));
        let _first = many.next();
        let second = many.next().expect("item").expect("ok").value;
        drop(many);
        second
    };
    assert_eq!(
        format!("{:?}", kept.root()),
        format!(
            "{:?}",
            options.parse(r#"{"i":2}"#).expect("ok").value.root()
        )
    );
}

/// A value written over many lines and larger than a batch is read whole, alone and among others of
/// its kind, and so is a line longer than a batch.
#[test]
fn values_larger_than_a_batch_are_read_whole() {
    let options = AzaJsonParser::default();
    let member = |i: usize| format!("  \"k{i}\": {{\n    \"n\": {i}\n  }}");
    let members = |count: usize| (0..count).map(member).collect::<Vec<_>>().join(",\n");
    let large = format!("{{\n{}\n}}\n", members(6_000));
    let small = format!("{{\n{}\n}}\n", members(3));
    let line = large.replace('\n', "") + "\n";
    assert!(large.len() > 128 << 10);
    for parts in [
        &[&large][..],
        &[&large, &large, &small],
        &[&small, &large, &small, &line, &line, &small],
        &[&line, &large],
    ] {
        let text: String = parts.iter().map(|part| part.as_str()).collect();
        let items: Vec<_> = options.parse_many(text.as_str()).collect();
        assert_eq!(items.len(), parts.len());
        for (item, part) in items.iter().zip(parts) {
            let value = &item.as_ref().expect("no refusal").value;
            assert!(*value == options.parse(part.as_str()).expect("clean").value);
        }
    }
}

/// Recovery goes on from where the clean loop met damage late in the only value, or in the first of
/// several, and answers as when it reads from the start.
#[test]
fn a_value_broken_late_answers_as_one_read_from_its_start() {
    let with = |change: fn(&mut AzaJsonParser)| {
        let mut options = AzaJsonParser::default();
        change(&mut options);
        options
    };
    let settings = [
        with(|_| ()),
        with(|o| o.repair_broken = false),
        with(|o| o.locations = true),
        with(|o| o.max_depth = core::num::NonZeroUsize::new(2).expect("positive")),
        with(|o| o.duplicate_keys = crate::AzaJsonDuplicateKeys::Resolve),
        #[cfg(feature = "report")]
        with(|o| o.diagnostics = crate::AzaJsonDiagnosticsMode::On),
    ];
    let whole =
        r#"{"a":[1,2.5,{"b":"x\n\u00e9y","a":null}],"k":true,"__proto__":{"z":[]},"k":"é"}"#;
    // The clean loop takes the raw line break for text, which a strict caller is told of.
    let raw = "{\"a\":\"x\ny\",\"b\":[1,{\"c\":true}]}";
    let tails = [
        "",
        "]",
        ",}",
        "\n{\"n\":1}\n",
        "'q': 1}",
        " // c\n}",
        "\nSome words.",
    ];
    let cuts = |text: &'static str| {
        let ends = (1..=text.len()).filter(|&cut| text.is_char_boundary(cut));
        ends.map(|cut| &text[..cut])
    };
    for options in &settings {
        for start in cuts(whole).chain(cuts(raw)) {
            for tail in tails {
                let input = alloc::format!("{start}{tail}");
                let read = || {
                    let many: Vec<_> = options.parse_many(input.as_str()).collect();
                    (options.parse(input.as_str()), many)
                };
                let handed = read();
                crate::parse::YY_OFF.with(|off| off.set(true));
                let recovered = read();
                crate::parse::YY_OFF.with(|off| off.set(false));
                assert_eq!(handed, recovered, "{input:?} {options:?}");
            }
        }
    }
}

/// An input that is one string, number or literal is read as every other clean value is, and answers
/// as recovery does; beside anything else recovery judges it.
#[test]
fn a_lone_scalar_answers_as_recovery() {
    let settings = [
        AzaJsonParser::default(),
        AzaJsonParser {
            max_scalar: core::num::NonZeroUsize::new(3).expect("positive"),
            ..AzaJsonParser::default()
        },
        AzaJsonParser {
            object_only: true,
            ..AzaJsonParser::default()
        },
        AzaJsonParser {
            repair_broken: false,
            locations: true,
            ..AzaJsonParser::default()
        },
    ];
    let inputs = [
        "\"abc\"",
        " \"a\\u00e9\\n\" \n",
        "\"a\nb\"",
        "\"\\ud800\"",
        "\"\"",
        "\"cut",
        "12345",
        "-0",
        "1.",
        "1e400",
        "true",
        "null\n",
        "nul",
        "True",
        "42 43",
        "42\n{\"a\":1}",
        "\"a\" \"b\"",
        "\"a\"\n\"b\"",
        "yes",
        "\"a\", \"b\"",
        "123456789012345678901234567890",
    ];
    for options in &settings {
        for input in inputs {
            let clean: Vec<_> = options.parse_many(input).collect();
            crate::parse::YY_OFF.with(|off| off.set(true));
            let recovered: Vec<_> = options.parse_many(input).collect();
            crate::parse::YY_OFF.with(|off| off.set(false));
            assert_eq!(clean, recovered, "{input:?} {options:?}");
            // The repaired text reads as the value recovery came to.
            let first = recovered.first().and_then(|item| item.as_ref().ok());
            let repaired = options.repair(input).ok();
            assert_eq!(first.is_some(), repaired.is_some(), "{input:?} {options:?}");
            if let (Some(first), Some(repaired)) = (first, repaired) {
                let text = repaired.value.text().expect("text");
                let read = AzaJsonParser::default().parse(&*text).expect("JSON");
                assert_eq!(read.value, first.value, "{input:?} {text}");
            }
        }
    }
}

/// Which values of a text are its roots is recovery's to say, and the batch says it for clean ones on
/// its own: the same items, in every order of values, words and damage and with anything between them,
/// read whole and as a stream that gets them in two parts.
#[test]
fn a_batch_takes_the_roots_recovery_takes() {
    const VALUES: &[&str] = &[
        "{\"a\":1}",
        "{\"b\":[]}",
        "{}",
        "[1]",
        "[1,2]",
        "[]",
        "[[1]]",
        "[\"s\"]",
        "\"s\"",
        "\"\"",
        "\"two\\nlines\"",
        "7",
        "-0.5",
        "1e3",
        "true",
        "null",
        "then",
        "x: ",
        "{\"a\"",
        "\"open",
        "1.",
        "-",
        "\"raw\nbreak\"",
        "}",
        "]",
        "\"k\":",
        "```",
        "tru",
    ];
    const BETWEEN: &[&str] = &[
        "", " ", "\n", "\n", "\n", "\r\n", "\r", "\n\n", ",", ",\n", " \n ", " // c\n", "\t",
    ];
    let options = [
        AzaJsonParser::default(),
        AzaJsonParser {
            locations: true,
            max_scalar: core::num::NonZeroUsize::new(3).unwrap(),
            ..AzaJsonParser::default()
        },
        AzaJsonParser {
            object_only: true,
            ..AzaJsonParser::default()
        },
        AzaJsonParser {
            diagnostics: crate::AzaJsonDiagnosticsMode::On,
            max_errors: core::num::NonZeroUsize::new(2).unwrap(),
            ..AzaJsonParser::default()
        },
    ];
    let mut seed = 7_u64;
    let mut below = |n: usize| {
        seed ^= seed << 13;
        seed ^= seed >> 7;
        seed ^= seed << 17;
        usize::try_from(seed % n as u64).unwrap()
    };
    for round in 0..std::env::var("ROUNDS").map_or(12_000, |n| n.parse().unwrap()) {
        // Mostly clean, or no batch would get far.
        let clean = round % 3 != 0;
        let mut text = String::new();
        for _ in 0..1 + below(5) {
            text += VALUES[below(if clean { 16 } else { VALUES.len() })];
            text += BETWEEN[below(BETWEEN.len())];
        }
        let options = &options[below(options.len())];
        let split = below(text.len() + 1);
        // How much of the text around a refusal a stream still holds is its own affair.
        let told = |item: &crate::AzaJsonStreamItem<'static>| {
            let item = format!("{item:?}");
            match item.split_once("context: ") {
                Some((before, rest)) => {
                    format!("{before}{}", rest.split_once(", refused: ").unwrap().1)
                }
                None => item,
            }
        };
        let read = |off: bool| {
            super::super::YY_OFF.with(|cell| cell.set(off));
            let whole = format!(
                "{:?}",
                options.parse_many(text.as_str()).collect::<Vec<_>>()
            );
            let mut stream = crate::AzaJsonStreamParser::new(options.clone());
            let mut items = Vec::new();
            for part in [&text.as_bytes()[..split], &text.as_bytes()[split..]] {
                items.extend(stream.feed(part).map(|item| told(&item)));
            }
            items.extend(stream.end().map(|item| told(&item)));
            super::super::YY_OFF.with(|cell| cell.set(false));
            (whole, items)
        };
        assert_eq!(read(false), read(true), "{text:?} split at {split}");
    }
}

/// The line of each refusal is counted on from the one before, over text, bytes, malformed bytes and
/// UTF-16 alike.
#[test]
fn each_refused_line_tells_its_own_place() {
    // Every refusal of the text is an item, not only the first.
    let parser = crate::AzaJsonParser {
        fail_fast: false,
        max_errors: core::num::NonZeroUsize::MAX,
        ..crate::AzaJsonParser::strict()
    };
    let text: String = (0..40)
        .map(|at| match at % 4 {
            0 => format!("{{\"é\":{at}}}\n"),
            1 => format!("  {{\"id\":[{at}}}\r\n"),
            2 => format!("{{\"é😀\":1,,\"b\":{at}}}\n"),
            _ => format!("{{\"id\" {at}}}\n\n"),
        })
        .collect();
    let units = crate::AzaJsonUtf16::new(&text.encode_utf16().collect::<Vec<_>>());
    let mut malformed = text.clone().into_bytes();
    let accent = malformed.iter().position(|&b| b == 0xC3).unwrap();
    malformed.splice(accent..accent + 2, [0xFF]);
    let told = |input: crate::AzaJsonInput<'_>| {
        let refused = parser.parse_many(input).filter_map(Result::err);
        let places = refused.filter_map(|failed| match failed.failure {
            crate::AzaJsonParseFailure::PolicyRefused { issue, .. } => {
                Some((issue.line, issue.column))
            }
            _ => None,
        });
        places.collect::<Vec<_>>()
    };
    let expected = told(text.as_str().into());
    assert!(expected.len() >= 30, "{expected:?}");
    let lines: Vec<&str> = text.split('\n').collect();
    for pair in expected.windows(2) {
        assert!(pair[0].0 < pair[1].0, "{expected:?}");
    }
    for &(line, column) in &expected {
        assert!(column <= lines[line - 1].encode_utf16().count() + 1);
        assert!(!lines[line - 1].is_empty());
    }
    assert_eq!(told(text.as_bytes().into()), expected);
    assert_eq!(told((&units).into()), expected);
    let lossy = told(malformed.as_slice().into());
    assert_eq!(lossy[lossy.len() - 20..], expected[expected.len() - 20..]);
}

/// A comma that starts a line says that the object before it was closed too early, whichever reader took
/// that object and wherever a step ends.
#[test]
fn a_member_behind_a_closed_line_is_kept() {
    let clean = "{\"id\":[1,2]}\n";
    for (tail, last) in [
        ("{\"a\":1}\n,\"b\":2}\n", &["{\"a\":1,\"b\":2}"][..]),
        ("{\"a\":1}\r\n\r\n , \"b\":2}\n", &["{\"a\":1,\"b\":2}"]),
        ("{\"a\":1}\n,{\"b\":2}\n", &["{\"a\":1}", "{\"b\":2}"]),
    ] {
        for before in [0, 1, 3] {
            let text = clean.repeat(before) + tail;
            let options = AzaJsonParser::default();
            let expected =
                core::iter::repeat_n("{\"id\":[1,2]}", before).chain(last.iter().copied());
            let expected: Vec<_> = expected.collect();
            for bytes in (1..=text.len()).chain([usize::MAX]) {
                let whole = crate::parse::whole::CallText::of(AzaJsonInput::from(&*text), &options);
                let mut values = crate::parse::whole::EveryValue::over(&options, whole);
                let mut read = Vec::new();
                loop {
                    match values.step(bytes) {
                        core::task::Poll::Pending => {}
                        core::task::Poll::Ready(None) => break,
                        core::task::Poll::Ready(Some(item)) => {
                            read.push(crate::to_string(&item.unwrap().value).unwrap());
                        }
                    }
                }
                assert_eq!(read, expected, "{text:?} in steps of {bytes}");
            }
        }
    }
}

/// Lines of several kinds are one batch: a line the loop at hand is not for ends that loop, not the batch,
/// or each few bytes would copy up to 64 KB.
#[cfg(feature = "select")]
#[test]
fn lines_of_every_kind_share_a_batch() {
    let kinds = [
        "{}",
        "\"\"",
        "[]",
        "7",
        "{\"a\":1}",
        "true",
        "[1,2]",
        "\"s\"",
        "null",
    ];
    let options = AzaJsonParser::default();
    for (from, to) in (0..kinds.len()).flat_map(|from| (0..kinds.len()).map(move |to| (from, to))) {
        let line = |n: usize| kinds[if n.is_multiple_of(2) { from } else { to }];
        let text: Vec<_> = (0..40).map(line).collect();
        let text = text.join("\n") + "\n";
        let whole = crate::parse::whole::CallText::of(AzaJsonInput::from(&*text), &options);
        let mut values = crate::parse::whole::EveryValue::over(&options, whole);
        assert!(matches!(
            values.step(usize::MAX),
            core::task::Poll::Ready(Some(Ok(_)))
        ));
        let waiting = values.take_batch().map_or(0, |(_, rest)| rest.count());
        // The first line may be read alone, and the last waits to be told that it is data.
        assert!(
            waiting >= 37,
            "{waiting} of {} and {}",
            kinds[from],
            kinds[to]
        );
    }
}
