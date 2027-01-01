//! What a caller does with a value it parsed, and the readers behind serde, which pass whitespace,
//! strings and numbers with the same steps as `parse` in a loop of their own: a change to such a step is
//! counted in all of them.

use partial_json_repair::{
    AzaJson, AzaJsonNumber, AzaJsonNumbers, AzaJsonParser, from_slice, parse,
};
use serde::de::{Deserialize, Deserializer, IgnoredAny, MapAccess, SeqAccess, Visitor};
use std::hint::black_box;

/// A parse that converts the numbers.
pub fn converted(input: &[u8]) -> usize {
    let parser = AzaJsonParser {
        numbers: AzaJsonNumbers::WHILE_PARSING,
        ..AzaJsonParser::default()
    };
    usize::from(parser.parse(input).map(black_box).is_ok())
}

/// A parse and a walk that uses every value: how many there are, plus one.
pub fn walked(input: &[u8]) -> usize {
    parse(input).map_or(0, |read| {
        let mut sum = 0.0;
        let values = walk(read.value.root(), &mut sum);
        black_box(sum);
        values + 1
    })
}

fn walk(value: AzaJson<'_>, sum: &mut f64) -> usize {
    match value {
        AzaJson::Array(items) => items.iter().map(|item| walk(item, sum)).sum::<usize>() + 1,
        AzaJson::Object(object) => {
            let members = object.members().map(|(name, item)| {
                black_box(name);
                walk(item, sum)
            });
            members.sum::<usize>() + 1
        }
        AzaJson::Number(AzaJsonNumber::Double(number)) => {
            *sum += number;
            1
        }
        other => {
            black_box(other);
            1
        }
    }
}

/// A check of a whole document that keeps nothing.
pub fn skip(input: &[u8]) -> usize {
    usize::from(from_slice::<IgnoredAny>(input).is_ok())
}

/// A walk past every value that keeps nothing: how many there are.
pub fn iter(input: &[u8]) -> usize {
    from_slice::<Values>(input).map_or(0, |values| values.0)
}

struct Values(usize);

struct Walk;

macro_rules! scalars {
    ($($visit:ident: $value:ty,)*) => {$(
        fn $visit<E>(self, value: $value) -> Result<Values, E> {
            black_box(value);
            Ok(Values(1))
        }
    )*};
}

impl<'de> Deserialize<'de> for Values {
    fn deserialize<D: Deserializer<'de>>(from: D) -> Result<Self, D::Error> {
        from.deserialize_any(Walk)
    }
}

impl<'de> Visitor<'de> for Walk {
    type Value = Values;

    fn expecting(&self, out: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        out.write_str("any value")
    }

    scalars! {
        visit_bool: bool,
        visit_i64: i64,
        visit_u64: u64,
        visit_f64: f64,
    }

    fn visit_str<E>(self, text: &str) -> Result<Values, E> {
        black_box(text.len());
        Ok(Values(1))
    }

    fn visit_unit<E>(self) -> Result<Values, E> {
        Ok(Values(1))
    }

    fn visit_seq<A: SeqAccess<'de>>(self, mut items: A) -> Result<Values, A::Error> {
        let mut count = 1;
        while let Some(Values(below)) = items.next_element()? {
            count += below;
        }
        Ok(Values(count))
    }

    fn visit_map<A: MapAccess<'de>>(self, mut members: A) -> Result<Values, A::Error> {
        let mut count = 1;
        while members.next_key::<Values>()?.is_some() {
            count += members.next_value::<Values>()?.0;
        }
        Ok(Values(count))
    }
}

/// A record as a caller declares it.
#[derive(serde::Deserialize)]
struct Record {
    id: u64,
    name: String,
    score: f64,
    active: bool,
    tags: Vec<String>,
}

/// Two hundred records into the type a caller declares, whatever the case.
pub fn typed(_: &[u8]) -> usize {
    static RECORDS: std::sync::LazyLock<String> = std::sync::LazyLock::new(|| {
        let records: Vec<_> = (0..200)
            .map(|nth| {
                format!(
                    r#"{{"id":{nth},"name":"user {nth}","score":{}.{},"active":{},"tags":["a","tag {nth}"]}}"#,
                    nth % 7,
                    nth * 37 % 1000,
                    nth % 3 == 0
                )
            })
            .collect();
        format!("[{}]", records.join(","))
    });
    let records = from_slice::<Vec<Record>>(RECORDS.as_bytes()).unwrap_or_default();
    records
        .iter()
        .map(|record| {
            black_box((record.id, record.score, record.active));
            record.name.len() + record.tags.len()
        })
        .sum()
}

/// Records of a source, each as the type its caller names, with the place where it ends.
pub fn records(input: &[u8]) -> usize {
    let records = partial_json_repair::AzaJsonParser::default().records::<Values, _>(input);
    records.filter(Result::is_ok).count()
}

/// Every value used once, with no document made: their number, the bytes of text and the sum of the numbers.
pub fn gathered(input: &[u8]) -> usize {
    use partial_json_repair::{AzaJsonPassingValue as Passing, AzaJsonText};
    let len = |text: AzaJsonText<'_>| match text {
        AzaJsonText::Text(text) => text.len(),
        AzaJsonText::Wtf8(bytes) => bytes.len(),
    };
    let read = partial_json_repair::gather(
        input,
        || (0_usize, 0.0_f64),
        |(texts, sum), met| {
            *texts += 1 + met.key.map_or(0, len);
            match met.value {
                Passing::String(text) => *texts += len(text),
                Passing::Number(number) => *sum += number.nearest(),
                _ => {}
            }
        },
    );
    read.map_or(0, |read| {
        read.value.0 ^ (read.value.1.to_bits() >> 12) as usize
    })
}
