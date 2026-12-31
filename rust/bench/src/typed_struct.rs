//! sonic-rs `deserialize_struct` cases: the published files read into the derived structs
//! upstream's serde tests use (`src/schema`), so every subject fills the same types.

use std::hint::black_box;

#[allow(
    dead_code,
    unused_imports,
    reason = "upstream schema code; only the three file types are read here"
)]
#[path = "schema/mod.rs"]
mod schema;

use schema::{canada::Canada, citm_catalog::CitmCatalog, twitter::Twitter};

/// Which struct a file fills, read from its first key: a subject gets only the bytes, and a
/// prefix test costs a few instructions on files of hundreds of KiB.
enum File {
    Twitter,
    Citm,
    Canada,
}

fn file_of(input: &[u8]) -> File {
    let head = &input[..input.len().min(64)];
    let has = |key: &[u8]| head.windows(key.len()).any(|w| w == key);
    if has(b"\"statuses\"") {
        File::Twitter
    } else if has(b"\"areaNames\"") {
        File::Citm
    } else if has(b"\"FeatureCollection\"") {
        File::Canada
    } else {
        panic!("typed-struct subjects read file/twitter, file/citm_catalog or file/canada only")
    }
}

macro_rules! subject {
    ($name:ident, $doc:literal, |$input:ident| $read:expr) => {
        #[doc = $doc]
        pub fn $name($input: &[u8]) -> usize {
            fn fill<T: ::serde::de::DeserializeOwned>($input: &[u8]) -> usize {
                $name::read::<T>($input).map_or(0, |v| {
                    black_box(&v);
                    1
                })
            }
            match file_of($input) {
                File::Twitter => fill::<Twitter>($input),
                File::Citm => fill::<CitmCatalog>($input),
                File::Canada => fill::<Canada>($input),
            }
        }
        pub(crate) mod $name {
            pub(super) fn read<T: ::serde::de::DeserializeOwned>($input: &[u8]) -> Option<T> {
                $read.ok()
            }

            pub(crate) fn answer(input: &[u8]) -> (String, String) {
                use super::*;
                match file_of(input) {
                    File::Twitter => project(input, read::<Twitter>(input)),
                    File::Citm => project(input, read::<CitmCatalog>(input)),
                    File::Canada => project(input, read::<Canada>(input)),
                }
            }
        }
    };
}

// Project the file through the same declared type on both sides. A raw
// document comparison would blame defaulted fields on the reader.
fn project<T: ::serde::de::DeserializeOwned + ::serde::Serialize>(
    input: &[u8],
    value: Option<T>,
) -> (String, String) {
    let source: T = serde_json::from_slice(input).expect("pinned file must fit its schema");
    (
        serde_json::to_string(&value).unwrap(),
        serde_json::to_string(&source).unwrap(),
    )
}

subject!(ours, "This crate's serde route.", |input| {
    partial_json_repair::from_slice(input)
});
subject!(sonic, "sonic-rs itself.", |input| sonic_rs::from_slice(
    input
));
subject!(serde, "serde_json.", |input| serde_json::from_slice(input));
// The UNCHECKED typed rows (`*-typed-struct-str`, sonic-rs `parse_struct_unchecked`): the caller
// holds `&str`, so UTF-8 is proven by the type; judged only against unchecked rivals.
subject!(ours_str, "This crate's serde route from `&str`.", |input| {
    partial_json_repair::from_str(crate::as_str(input))
});
subject!(sonic_str, "sonic-rs `from_str`.", |input| {
    sonic_rs::from_str(crate::as_str(input))
});
subject!(serde_str, "serde_json `from_str`.", |input| {
    serde_json::from_str(crate::as_str(input))
});
subject!(struson, "struson, through its serde reader.", |input| {
    use struson::reader::simple::{SimpleJsonReader, ValueReader as _};
    SimpleJsonReader::new(input).read_deserialize()
});
subject!(
    simd,
    "simd-json: it mutates its buffer, so the copy is part of the call.",
    |input| simd_json::serde::from_slice(&mut input.to_vec())
);
subject!(jiter, "jiter through its `serde` feature.", |input| {
    jiter::serde::from_slice(input)
});
subject!(
    port_yy,
    "A document with its numbers converted, then the type.",
    |input| {
        crate::CONVERTING
            .parse(input)
            .ok()
            .and_then(|read| Some(read.value.deserialize::<T>().ok()?.value))
            .ok_or(())
    }
);
