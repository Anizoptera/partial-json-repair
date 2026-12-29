//! Direct readers take immutable bytes. Charge simd-json's required mutable copy on every call.
use serde::de::{Deserialize, Deserializer, IgnoredAny, MapAccess, SeqAccess, Visitor};
use std::hint::black_box;
use struson::reader::{JsonReader as _, JsonStreamReader};

/// Our check of a whole document that keeps nothing.
pub fn ours_skip(input: &[u8]) -> usize {
    usize::from(partial_json_repair::from_slice::<IgnoredAny>(input).is_ok())
}

pub fn serde_json_skip(input: &[u8]) -> usize {
    usize::from(serde_json::from_slice::<IgnoredAny>(input).is_ok())
}

pub fn simd_json_skip(input: &[u8]) -> usize {
    usize::from(simd_json::from_slice::<IgnoredAny>(&mut input.to_vec()).is_ok())
}

pub fn struson_skip(input: &[u8]) -> usize {
    let mut reader = JsonStreamReader::new(input);
    usize::from(reader.skip_value().is_ok() && reader.consume_trailing_whitespace().is_ok())
}

// Match jiter_walk: decode each key, count each value including containers and repeated
// members. Building a map first would discard duplicates and time a different job.
struct Values(usize);
struct Walk;

impl<'de> Deserialize<'de> for Values {
    fn deserialize<D: Deserializer<'de>>(de: D) -> Result<Self, D::Error> {
        de.deserialize_any(Walk)
    }
}

impl<'de> Visitor<'de> for Walk {
    type Value = Values;
    fn expecting(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        f.write_str("a JSON value")
    }
    fn visit_unit<E>(self) -> Result<Values, E> {
        Ok(Values(1))
    }
    fn visit_bool<E>(self, v: bool) -> Result<Values, E> {
        black_box(v);
        Ok(Values(1))
    }
    fn visit_i64<E>(self, v: i64) -> Result<Values, E> {
        black_box(v);
        Ok(Values(1))
    }
    fn visit_u64<E>(self, v: u64) -> Result<Values, E> {
        black_box(v);
        Ok(Values(1))
    }
    fn visit_f64<E>(self, v: f64) -> Result<Values, E> {
        black_box(v);
        Ok(Values(1))
    }
    fn visit_str<E>(self, v: &str) -> Result<Values, E> {
        black_box(v.len());
        Ok(Values(1))
    }
    fn visit_seq<A: SeqAccess<'de>>(self, mut seq: A) -> Result<Values, A::Error> {
        let mut count = 1;
        while let Some(Values(n)) = seq.next_element()? {
            count += n;
        }
        Ok(Values(count))
    }
    fn visit_map<A: MapAccess<'de>>(self, mut map: A) -> Result<Values, A::Error> {
        let mut count = 1;
        while map.next_key::<Values>()?.is_some() {
            count += map.next_value::<Values>()?.0;
        }
        Ok(Values(count))
    }
}

/// Our typed read into a type that keeps nothing.
pub fn ours_iter(input: &[u8]) -> usize {
    partial_json_repair::from_slice::<Values>(input).map_or(0, |v| v.0)
}
pub fn serde_json_iter(input: &[u8]) -> usize {
    serde_json::from_slice::<Values>(input).map_or(0, |v| v.0)
}
pub fn simd_json_iter(input: &[u8]) -> usize {
    simd_json::from_slice::<Values>(&mut input.to_vec()).map_or(0, |v| v.0)
}
pub fn sonic_rs_iter(input: &[u8]) -> usize {
    sonic_rs::from_slice::<Values>(input).map_or(0, |v| v.0)
}
pub fn struson_iter(input: &[u8]) -> usize {
    let mut reader = JsonStreamReader::new(input);
    let Ok(Values(count)) = reader.deserialize_next() else {
        return 0;
    };
    if reader.consume_trailing_whitespace().is_ok() {
        count
    } else {
        0
    }
}

#[test]
fn direct_deliveries() {
    let input = br#" {"a":[true,null,"x",-1,2.5],"\u0061":{}} "#;
    for (skip, iter) in [
        (
            serde_json_skip as fn(&[u8]) -> usize,
            serde_json_iter as fn(&[u8]) -> usize,
        ),
        (ours_skip, ours_iter),
        (simd_json_skip, simd_json_iter),
        (struson_skip, struson_iter),
        (super::skip_jiter, super::iter_jiter),
    ] {
        assert_eq!(skip(input), 1);
        assert_eq!(iter(input), 8);
        for bad in [b"{} []".as_slice(), b"[1,"] {
            assert_eq!(skip(bad), 0);
            assert_eq!(iter(bad), 0);
        }
    }
    assert_eq!(sonic_rs_iter(input), 8);
    assert_eq!(sonic_rs_iter(b"{} []"), 0);
}
