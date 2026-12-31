//! `AzaJsonNumbers::WHILE_PARSING` changes how long a call takes and nothing a caller can see: each input
//! here goes through both settings and every use of the answer has to agree.

use partial_json_repair::{
    AzaJson, AzaJsonDangerousKeyPolicy, AzaJsonDocument, AzaJsonDuplicateKeys, AzaJsonEditable,
    AzaJsonNumbers, AzaJsonParser, AzaJsonStreamItem, AzaJsonStreamParser,
};

/// Numbers of every kind a double holds, rounds, drops or refuses, and what may stand for one.
const NUMBERS: &[&str] = &[
    "0",
    "-0",
    "0.0",
    "-0.0",
    "1",
    "-1",
    "5.0",
    "1.50",
    "0.1",
    "-0.25",
    "1e3",
    "1E+2",
    "2.5e-3",
    "12345678",
    "123456789",
    "9007199254740991",
    "9007199254740992",
    "9007199254740993",
    "-9007199254740993",
    "18446744073709551615",
    "18446744073709551616",
    "-9223372036854775808",
    "123456789012345678901234567890",
    "0.1234567890123456",
    "65.613616999999977",
    "0.12345678901234567890123",
    "1.7976931348623157e308",
    "1e309",
    "-1e400",
    "5e-324",
    "1e-400",
    "0.000000000000000000000000000001",
    "1.0000000000000000000000000000000000001",
    "01",
    "1.",
    ".5",
    "+1",
    "-",
    "1e",
    "0x10",
    "1_000",
    "NaN",
    "Infinity",
    "12abc",
];

fn long() -> [String; 3] {
    // Lengths on both sides of what the tag of a value has room for.
    [
        format!("0.{}1", "0".repeat(251)),
        format!("0.{}5", "3".repeat(253)),
        format!("0.{}5", "3".repeat(300)),
    ]
}

fn reading(numbers: AzaJsonNumbers, of: &AzaJsonParser) -> AzaJsonParser {
    AzaJsonParser {
        numbers,
        ..of.clone()
    }
}

/// Everything a caller gets from `value`, one use after the other.
fn uses(value: &AzaJsonDocument<'_>) -> Vec<String> {
    let mut all = vec![format!("{:?}", value.root())];
    #[cfg(feature = "serde")]
    {
        use partial_json_repair::{to_string, to_string_pretty};
        all.push(to_string(value).unwrap());
        all.push(to_string_pretty(value).unwrap());
        all.push(format!("{:?}", serde_json::to_string(value).ok()));
        let items = match value.root() {
            AzaJson::Array(items) => items.iter().collect(),
            _ => Vec::new(),
        };
        for (at, item) in items.into_iter().enumerate() {
            // Asked for by its place, a number goes another way than in a walk.
            all.push(format!("{:?}", value.item(at).map(|place| place.number())));
            all.push(to_string(&item).unwrap());
            // Copied out, a value stands in a text of its own.
            let own = AzaJsonDocument::from(item);
            all.push(to_string(&own).unwrap());
        }
        let mut changed = AzaJsonEditable::from(value.clone());
        changed.push(7.0);
        changed.insert("new", 7.0);
        all.push(to_string(&changed.into_document()).unwrap());
    }
    all
}

fn agree(text: &str, parser: &AzaJsonParser) {
    let [lazily, at_once] =
        [AzaJsonNumbers::WHEN_READ, AzaJsonNumbers::WHILE_PARSING].map(|numbers| {
            match reading(numbers, parser).parse(text) {
                Ok(read) => (format!("{:?}", read.completion), uses(&read.value)),
                Err(failure) => (format!("{failure:?}"), Vec::new()),
            }
        });
    assert_eq!(at_once, lazily, "{text}");
}

fn texts() -> Vec<String> {
    let long = long();
    let numbers = || {
        NUMBERS
            .iter()
            .copied()
            .chain(long.iter().map(String::as_str))
    };
    let all: Vec<_> = numbers().collect();
    let mut texts: Vec<String> = numbers()
        .flat_map(|number| {
            [
                number.to_owned(),
                format!("[{number}]"),
                format!("[1.5,{number},2.5]"),
                format!("{{\"a\":{number},\"b\":[{number} , 0.5]}}"),
                format!("{{\"a\":0.5,\"a\":{number},\"__proto__\":{number}}}"),
                // Damage behind it: recovery goes on from what was read.
                format!("[0.5,{number},\"x\",{{\"k\":1.25}},]"),
                format!("[0.5,{number},\"x\" \"y\",{{\"k\":1.25 \"l\":2}}"),
            ]
        })
        .collect();
    texts.push(format!("[{}]", all.join(",")));
    let clean = "{\"a\":[0.5,-1,2.25e1,12345678901234567890],\"b\":{\"c\":1.50,\"d\":\"x\"},\"e\":[[7,8.5]]}";
    texts.extend((0..=clean.len()).map(|cut| clean[..cut].to_owned()));
    texts
}

#[test]
fn no_use_of_a_value_tells_when_its_numbers_were_converted() {
    let default = AzaJsonParser::default();
    let parsers = [
        default.clone(),
        AzaJsonParser {
            exact_numbers: true,
            ..default.clone()
        },
        AzaJsonParser {
            duplicate_keys: AzaJsonDuplicateKeys::Resolve,
            on_dangerous_key: AzaJsonDangerousKeyPolicy::Drop,
            ..default.clone()
        },
        AzaJsonParser {
            for_writing: true,
            locations: true,
            ..default
        },
        AzaJsonParser::strict(),
    ];
    for text in texts() {
        for parser in &parsers {
            agree(&text, parser);
        }
    }
}

fn seen(item: AzaJsonStreamItem<'_>) -> String {
    match item {
        Ok(read) => format!("{:?} {:?}", read.completion, uses(&read.value)),
        Err(failure) => format!("{failure:?}"),
    }
}

/// What every call hands out that reads many values, each as one text.
fn many(text: &str, parser: &AzaJsonParser) -> Vec<Vec<String>> {
    let mut all = vec![parser.parse_many(text).map(seen).collect::<Vec<_>>()];
    let (half, _) = (text.char_indices().map(|(at, _)| at))
        .map(|at| (at, at.abs_diff(text.len() / 2)))
        .min_by_key(|&(_, from_middle)| from_middle)
        .unwrap_or_default();
    for chunks in [vec![text], vec![&text[..half], &text[half..]]] {
        let mut stream = AzaJsonStreamParser::new(parser.clone());
        let mut items = Vec::new();
        for chunk in chunks {
            items.extend(stream.feed(chunk).map(seen));
        }
        items.extend(stream.end().map(seen));
        all.push(items);
    }
    #[cfg(feature = "select")]
    {
        use partial_json_repair::AzaJsonPathSegment;
        // Every value at any depth, each with its path and, where asked for, its place in the text.
        let every = [AzaJsonPathSegment::AnyDepth, AzaJsonPathSegment::Any];
        let selected = parser.clone().select(vec![every.to_vec()]);
        let selected = selected.expect("a path");
        let items = selected.parse_many(text).map(|item| format!("{item:?}"));
        all.push(items.collect());
    }
    all
}

#[test]
fn no_call_that_reads_many_values_tells_it_either() {
    let default = AzaJsonParser::default();
    let parsers = [
        default.clone(),
        AzaJsonParser {
            locations: true,
            ..default.clone()
        },
        AzaJsonParser {
            exact_numbers: true,
            ..default.clone()
        },
        AzaJsonParser {
            duplicate_keys: AzaJsonDuplicateKeys::Resolve,
            on_dangerous_key: AzaJsonDangerousKeyPolicy::Drop,
            ..default
        },
    ];
    let texts = texts();
    let lines = texts.join("\n");
    // Alone each is read by itself, and among clean lines by the batch.
    let texts = texts.iter().map(|text| {
        let record = "{\"a\":0.25,\"b\":[1,-2.5]}\n";
        format!("{record}{text}\n{record}{text}\n{record}")
    });
    for text in texts.chain([lines]) {
        for parser in &parsers {
            let [lazily, at_once] = [AzaJsonNumbers::WHEN_READ, AzaJsonNumbers::WHILE_PARSING]
                .map(|numbers| many(&text, &reading(numbers, parser)));
            assert_eq!(at_once, lazily, "{text}");
        }
    }
}

/// Texts long enough to be taken over or shared out, whole and damaged at their end.
#[cfg(feature = "std")]
#[test]
fn a_long_text_reads_the_same() {
    let clean = NUMBERS.iter().filter(|number| {
        AzaJsonParser::strict().parse(**number).is_ok() && !number.starts_with(['+', '.'])
    });
    let record = clean.fold(String::from("{\"é\\n\":[0.5"), |record, number| {
        record + "," + number
    }) + "]}";
    let text = format!(
        "[{}{record}]",
        format!("{record},").repeat((3 << 20) / record.len())
    );
    let threads = core::num::NonZeroUsize::new(4).unwrap();
    for text in [&text[..], &text[..text.len() - 2]] {
        let default = AzaJsonParser::default();
        let lazily = default.parse(text).unwrap();
        let parser = reading(AzaJsonNumbers::WHILE_PARSING, &default);
        let mut given = text.to_owned();
        for read in [
            parser.parse(text).unwrap(),
            parser.parse_on_threads(text, threads).unwrap(),
            parser.parse_taking(&mut given).unwrap(),
        ] {
            assert!(read.value == lazily.value);
            assert_eq!(read.completion, lazily.completion);
            #[cfg(feature = "serde")]
            assert!(
                partial_json_repair::to_string(&read.value).unwrap()
                    == partial_json_repair::to_string(&lazily.value).unwrap()
            );
        }
    }
}

#[cfg(feature = "serde")]
#[test]
fn a_type_reads_the_same_numbers() {
    fn both<T: serde::de::DeserializeOwned + core::fmt::Debug>(text: &str) {
        let default = AzaJsonParser::default();
        let [lazily, at_once] =
            [AzaJsonNumbers::WHEN_READ, AzaJsonNumbers::WHILE_PARSING].map(|numbers| {
                let read = reading(numbers, &default).parse(text).ok()?;
                Some(format!("{:?}", read.value.deserialize::<T>().ok()))
            });
        assert_eq!(at_once, lazily, "{text}");
    }
    for text in texts() {
        both::<Vec<f64>>(&text);
        both::<Vec<f32>>(&text);
        both::<Vec<u64>>(&text);
        both::<Vec<i64>>(&text);
        both::<Vec<String>>(&text);
        both::<serde_json::Value>(&text);
    }
}
