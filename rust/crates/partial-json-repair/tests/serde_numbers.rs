//! What a type asked for decides how a number reaches it, on every way into a typed read, and what a
//! library calls its own never reaches our writer by name alone. `serde_json` is the judge wherever it
//! has an answer.

use std::collections::BTreeMap;

use core::fmt::Debug;
use partial_json_repair::{AzaJsonDocument, AzaJsonParser, AzaJsonRaw};

use proptest::prelude::*;
use serde::{Deserialize, Serialize, de::DeserializeOwned};
use serde_json::Value;

/// `json` inside a list, read by each way a value can take. Damage and `exact_numbers` lead to other
/// readers than clean text does.
fn every_way<T: DeserializeOwned>(json: &str) -> Vec<(&'static str, Result<T, String>)> {
    fn said<T>(result: Result<(T,), impl ToString>) -> Result<T, String> {
        result.map(|one| one.0).map_err(|error| error.to_string())
    }
    let clean = format!("[{json}]");
    let exact = AzaJsonParser {
        exact_numbers: true,
        ..AzaJsonParser::default()
    };
    let utf16: Vec<u16> = clean.encode_utf16().collect();
    let utf16 = partial_json_repair::AzaJsonUtf16::new(&utf16);
    let typed = |parser: &AzaJsonParser, text: &str| {
        let read = parser.parse_typed::<(T,)>(text);
        said(read.map(|read| read.value.value))
    };
    let held = |parser: &AzaJsonParser, text: &str| {
        let read = parser.parse(text).expect("a value").value;
        said(<(T,)>::deserialize(read.root()))
    };
    let normal = AzaJsonParser::default();
    let closed = format!("[{json},]");
    vec![
        ("from_str", said(partial_json_repair::from_str(&clean))),
        (
            "from_slice",
            said(partial_json_repair::from_slice(clean.as_bytes())),
        ),
        ("typed", typed(&normal, &clean)),
        ("typed after a repair", typed(&normal, &closed)),
        (
            "typed from a comment",
            typed(&normal, &format!("[{json} /* */]")),
        ),
        ("typed exact", typed(&exact, &clean)),
        ("held", held(&normal, &clean)),
        ("held after a repair", held(&normal, &closed)),
        ("held exact", held(&exact, &clean)),
        (
            "utf16",
            said(
                normal
                    .parse_typed::<(T,)>(&utf16)
                    .map(|read| read.value.value),
            ),
        ),
    ]
}

fn judged<T: DeserializeOwned + PartialEq + Debug>(json: &str) {
    let theirs = serde_json::from_str::<T>(json);
    for (way, ours) in every_way::<T>(json) {
        match (&theirs, ours) {
            (Ok(theirs), Ok(ours)) => assert_eq!(&ours, theirs, "{way}: {json}"),
            (Err(_), Err(_)) => {}
            (theirs, ours) => panic!("{way}: {json}: {ours:?}, not {theirs:?}"),
        }
    }
}

/// A value read by a type that says nothing about it. A whole double arrives as the integer it is
/// (`1e2` fills an integer field), so it equals the same number `serde_json` holds as a double.
#[derive(Debug, Deserialize)]
struct Untyped(Value);

impl PartialEq for Untyped {
    fn eq(&self, theirs: &Self) -> bool {
        let same = |a: &Value, b: &Value| b.is_f64() && a.is_number() && a.as_f64() == b.as_f64();
        self.0 == theirs.0 || same(&self.0, &theirs.0)
    }
}

const NUMBERS: &[&str] = &[
    "0",
    "-0.0",
    "1",
    "1.5",
    "-7",
    "1e300",
    "-1e300",
    "1.7976931348623157e308",
    "5e-324",
    "9007199254740993",
    "-9007199254740993",
    "9223372036854775807",
    "-9223372036854775808",
    "18446744073709551615",
    "18446744073709551616",
    "123456789012345678901234567890",
    "-123456789012345678901234567890",
    "12345678901234567890.5",
    "0.1",
    "1e23",
    "1e-400",
];

/// A type that says nothing about its numbers, and one that says it wants a double.
#[test]
fn a_number_stays_a_number() {
    #[derive(Debug, PartialEq, Serialize, Deserialize)]
    #[serde(untagged)]
    enum Loose {
        Number(f64),
        Text(String),
    }
    #[derive(Debug, PartialEq, Deserialize)]
    struct Rest {
        #[serde(flatten)]
        rest: BTreeMap<String, f64>,
    }
    for json in NUMBERS {
        judged::<Untyped>(json);
        judged::<f64>(json);
        judged::<f32>(json);
        judged::<Loose>(json);
        judged::<Rest>(&format!("{{\"a\":{json}}}"));
    }
    // No double holds it, and it must turn neither into a text nor into infinity.
    for json in ["1e400", "-1e400"] {
        judged::<Untyped>(json);
        judged::<f64>(json);
    }
}

#[test]
fn an_integer_keeps_every_digit() {
    for json in [
        "0",
        "1",
        "-7",
        "9007199254740993",
        "-9007199254740993",
        "9223372036854775807",
        "18446744073709551615",
        "18446744073709551616",
        "1.5",
        "123456789012345678901234567890",
        "-123456789012345678901234567890",
        "340282366920938463463374607431768211455",
        "340282366920938463463374607431768211456",
    ] {
        judged::<i64>(json);
        judged::<u64>(json);
        judged::<i128>(json);
        judged::<u128>(json);
    }
}

/// Who asks for a text or for a value of ours gets the digits, which nothing else can carry.
#[test]
fn digits_reach_whoever_can_hold_them() {
    for json in [
        "1e400",
        "9007199254740993",
        "123456789012345678901234567890",
        "1e300",
    ] {
        for (way, text) in every_way::<String>(json) {
            assert_eq!(text.as_deref(), Ok(json), "{way}");
        }
        for (way, raw) in every_way::<AzaJsonRaw<'static>>(json) {
            assert_eq!(raw.as_ref().map(AzaJsonRaw::text), Ok(json), "{way}");
        }
        for (way, document) in every_way::<AzaJsonDocument<'static>>(json) {
            let written = partial_json_repair::to_string(&document.expect(way)).unwrap();
            assert_eq!(written, *json, "{way}");
        }
    }
    let nested = r#"{"a":[1e400,{"b":123456789012345678901234567890}],"c":"1e400"}"#;
    let raw = partial_json_repair::from_str::<AzaJsonRaw<'static>>(nested).unwrap();
    assert_eq!(raw.text(), nested);
}

/// Swapping the import must not start to accept what `serde_json` refuses.
#[test]
fn half_a_surrogate_pair_is_refused_by_the_strict_calls() {
    for json in [r#""\ud800""#, r#""a\udfffb""#, r#"{"\ud800":1}"#] {
        assert!(serde_json::from_str::<Value>(json).is_err());
        let failed = partial_json_repair::from_str::<Value>(json).unwrap_err();
        assert!(
            failed.to_string().contains("unpaired surrogate"),
            "{failed}"
        );
        assert!(partial_json_repair::from_slice::<Value>(json.as_bytes()).is_err());
        // The call that repairs replaces it and says where.
        let read = partial_json_repair::parse_typed::<Value>(json).unwrap();
        assert_eq!(read.value.replaced.len(), 1, "{json}");
    }
    judged::<Value>(r#""\ud83d\ude00""#);
}

/// The digits that say something, without the zeros and exponent that place them.
fn digits(number: &str) -> String {
    let coefficient = number.split('e').next().unwrap();
    let digits: String = coefficient.chars().filter(char::is_ascii_digit).collect();
    digits.trim_matches('0').to_owned()
}

#[test]
fn a_short_fraction_is_written_short() {
    for value in [
        0.1_f32,
        1.0,
        -0.0,
        f32::MAX,
        f32::MIN_POSITIVE,
        1e-7,
        1.6e7,
        16_777_216.0,
        3.3e20,
    ] {
        let ours = partial_json_repair::to_string(&value).unwrap();
        assert_eq!(ours.parse::<f32>().unwrap().to_bits(), value.to_bits());
        let theirs = serde_json::to_string(&value).unwrap();
        assert_eq!(digits(&ours), digits(&theirs), "{ours}, not {theirs}");
        // The same double as the text says, not the longer one between two short ones.
        let tree = partial_json_repair::to_value(&value).unwrap();
        let double = f64::deserialize(tree.root()).unwrap();
        assert_eq!(
            double.to_bits(),
            theirs.parse::<f64>().unwrap().to_bits(),
            "{value}"
        );
    }
}

/// Any type may carry any name. Ours once told our writer to read memory of another type.
#[test]
fn a_name_of_ours_on_a_foreign_type_is_only_a_name() {
    struct Named(&'static str);
    impl Serialize for Named {
        fn serialize<S: serde::Serializer>(&self, serializer: S) -> Result<S::Ok, S::Error> {
            serializer.serialize_newtype_struct(self.0, &5_u8)
        }
    }
    for name in [
        "$partial_json_repair::own",
        "$partial_json_repair::exact",
        "$partial_json_repair::digits",
    ] {
        assert_eq!(partial_json_repair::to_string(&Named(name)).unwrap(), "5");
        assert_eq!(
            partial_json_repair::to_string(&(Named(name), "a")).unwrap(),
            r#"[5,"a"]"#
        );
    }
}

/// A value of ours behind a serializer of somebody else that wraps every value it passes on.
#[test]
fn a_value_of_ours_survives_a_serializer_that_wraps() {
    let text = r#"{"a":[1.50,1e400,{"b":"c"}],"d":null}"#;
    let document = AzaJsonParser::default().parse(text).unwrap().value;
    let written = partial_json_repair::to_string(&wrapping::Wrapped(&document)).unwrap();
    assert_eq!(written, r#"{"a":[1.5,1e400,{"b":"c"}],"d":null}"#);
}

proptest! {
    #[test]
    fn every_double_reads_as_serde_json_reads_it(bits in any::<u64>()) {
        let double = f64::from_bits(bits);
        prop_assume!(double.is_finite());
        for json in [format!("{double:e}"), serde_json::to_string(&double).unwrap()] {
            judged::<Untyped>(&json);
            judged::<f64>(&json);
        }
    }

    #[test]
    fn every_integer_reads_as_serde_json_reads_it(digits in "-?[1-9][0-9]{0,40}") {
        judged::<Untyped>(&digits);
        judged::<f64>(&digits);
        judged::<i64>(&digits);
        judged::<u64>(&digits);
        judged::<i128>(&digits);
    }

    #[test]
    fn every_short_double_is_written_back(bits in any::<u32>()) {
        let value = f32::from_bits(bits);
        prop_assume!(value.is_finite());
        let text = partial_json_repair::to_string(&value).unwrap();
        prop_assert_eq!(text.parse::<f32>().unwrap().to_bits(), bits);
        prop_assert_eq!(digits(&text), digits(&serde_json::to_string(&value).unwrap()));
    }
}

mod wrapping {
    use serde::ser::{
        Serialize, SerializeMap, SerializeSeq, SerializeStruct, SerializeStructVariant,
        SerializeTuple, SerializeTupleStruct, SerializeTupleVariant, Serializer,
    };

    pub struct Wrapped<T>(pub T);

    impl<T: Serialize + ?Sized> Serialize for Wrapped<&T> {
        fn serialize<S: Serializer>(&self, serializer: S) -> Result<S::Ok, S::Error> {
            self.0.serialize(Wrapped(serializer))
        }
    }

    macro_rules! passed_on {
        ($($method:ident($($name:ident: $ty:ty),*) -> $ok:ty;)*) => {
            $(fn $method(self, $($name: $ty),*) -> Result<$ok, S::Error> { self.0.$method($($name),*) })*
        };
    }
    macro_rules! opened {
        ($($method:ident($($name:ident: $ty:ty),*) -> $kind:ident;)*) => {
            $(fn $method(self, $($name: $ty),*) -> Result<Self::$kind, S::Error> {
                self.0.$method($($name),*).map(Wrapped)
            })*
        };
    }

    impl<S: Serializer> Serializer for Wrapped<S> {
        type Ok = S::Ok;
        type Error = S::Error;
        type SerializeSeq = Wrapped<S::SerializeSeq>;
        type SerializeTuple = Wrapped<S::SerializeTuple>;
        type SerializeTupleStruct = Wrapped<S::SerializeTupleStruct>;
        type SerializeTupleVariant = Wrapped<S::SerializeTupleVariant>;
        type SerializeMap = Wrapped<S::SerializeMap>;
        type SerializeStruct = Wrapped<S::SerializeStruct>;
        type SerializeStructVariant = Wrapped<S::SerializeStructVariant>;
        passed_on! {
            serialize_bool(v: bool) -> S::Ok; serialize_i8(v: i8) -> S::Ok; serialize_i16(v: i16) -> S::Ok;
            serialize_i32(v: i32) -> S::Ok; serialize_i64(v: i64) -> S::Ok; serialize_u8(v: u8) -> S::Ok;
            serialize_u16(v: u16) -> S::Ok; serialize_u32(v: u32) -> S::Ok; serialize_u64(v: u64) -> S::Ok;
            serialize_f32(v: f32) -> S::Ok; serialize_f64(v: f64) -> S::Ok; serialize_char(v: char) -> S::Ok;
            serialize_str(v: &str) -> S::Ok; serialize_bytes(v: &[u8]) -> S::Ok; serialize_none() -> S::Ok;
            serialize_unit() -> S::Ok; serialize_unit_struct(n: &'static str) -> S::Ok;
            serialize_unit_variant(n: &'static str, i: u32, v: &'static str) -> S::Ok;
        }
        opened! {
            serialize_seq(l: Option<usize>) -> SerializeSeq;
            serialize_tuple(l: usize) -> SerializeTuple;
            serialize_tuple_struct(n: &'static str, l: usize) -> SerializeTupleStruct;
            serialize_tuple_variant(n: &'static str, i: u32, v: &'static str, l: usize) -> SerializeTupleVariant;
            serialize_map(l: Option<usize>) -> SerializeMap;
            serialize_struct(n: &'static str, l: usize) -> SerializeStruct;
            serialize_struct_variant(n: &'static str, i: u32, v: &'static str, l: usize) -> SerializeStructVariant;
        }
        fn serialize_some<T: Serialize + ?Sized>(self, value: &T) -> Result<S::Ok, S::Error> {
            self.0.serialize_some(&Wrapped(value))
        }
        fn serialize_newtype_struct<T: Serialize + ?Sized>(
            self,
            name: &'static str,
            value: &T,
        ) -> Result<S::Ok, S::Error> {
            self.0.serialize_newtype_struct(name, &Wrapped(value))
        }
        fn serialize_newtype_variant<T: Serialize + ?Sized>(
            self,
            name: &'static str,
            index: u32,
            variant: &'static str,
            value: &T,
        ) -> Result<S::Ok, S::Error> {
            (self.0).serialize_newtype_variant(name, index, variant, &Wrapped(value))
        }
    }

    macro_rules! compounds {
        ($($kind:ident { $($method:ident($($key:ident: $ty:ty)?);)* })*) => {
            $(impl<C: $kind> $kind for Wrapped<C> {
                type Ok = C::Ok;
                type Error = C::Error;
                $(fn $method<T: Serialize + ?Sized>(&mut self, $($key: $ty,)? value: &T) -> Result<(), C::Error> {
                    self.0.$method($($key,)? &Wrapped(value))
                })*
                fn end(self) -> Result<C::Ok, C::Error> { self.0.end() }
            })*
        };
    }
    compounds! {
        SerializeSeq { serialize_element(); }
        SerializeTuple { serialize_element(); }
        SerializeTupleStruct { serialize_field(); }
        SerializeTupleVariant { serialize_field(); }
        SerializeMap { serialize_key(); serialize_value(); }
        SerializeStruct { serialize_field(key: &'static str); }
        SerializeStructVariant { serialize_field(key: &'static str); }
    }
}
