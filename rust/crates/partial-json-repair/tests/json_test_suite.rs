//! JSONTestSuite: a strict caller takes what is JSON and is refused what is not.
use std::{
    fs,
    path::{Path, PathBuf},
};

use partial_json_repair::AzaJsonParser;

fn cases(suite: &str) -> Vec<(PathBuf, Vec<u8>)> {
    let directory = Path::new(env!("CARGO_MANIFEST_DIR"))
        .join("tests/testdata/json_test_suite")
        .join(suite);
    let entries =
        fs::read_dir(&directory).unwrap_or_else(|error| panic!("{}: {error}", directory.display()));
    let mut paths = Vec::new();
    for entry in entries {
        let path = entry
            .unwrap_or_else(|error| panic!("{}: {error}", directory.display()))
            .path();
        if path.extension().and_then(|extension| extension.to_str()) == Some("json") {
            paths.push(path);
        }
    }
    paths.sort();
    assert!(
        !paths.is_empty(),
        "no JSONTestSuite cases in {}",
        directory.display()
    );

    paths
        .into_iter()
        .map(|path| {
            let bytes =
                fs::read(&path).unwrap_or_else(|error| panic!("{}: {error}", path.display()));
            (path, bytes)
        })
        .collect()
}

#[cfg(not(target_family = "wasm"))]
fn with_large_stack(f: impl FnOnce() + Send + 'static) {
    std::thread::Builder::new()
        .stack_size(64 * 1024 * 1024)
        .spawn(f)
        .unwrap()
        .join()
        .unwrap();
}

#[cfg(not(target_family = "wasm"))]
#[test]
fn jsontestsuite_parsing() {
    with_large_stack(|| {
        for (path, bytes) in cases("test_parsing") {
            let name = path.file_name().and_then(|name| name.to_str()).unwrap();
            let result = partial_json_repair::from_slice::<serde::de::IgnoredAny>(&bytes);
            match name.get(..2) {
                Some("y_") => assert!(result.is_ok(), "{name}: {result:?}"),
                Some("n_") => assert!(result.is_err(), "{name} unexpectedly parsed"),
                Some("i_") => {}
                _ => panic!("unexpected JSONTestSuite case name: {name}"),
            }
        }
    });
}

#[test]
fn jsontestsuite_transform() {
    for (_, bytes) in cases("test_transform") {
        if let Ok(read) = AzaJsonParser::default().parse(&bytes[..]) {
            partial_json_repair::to_string(&read.value.root()).expect("writes");
        }
    }
}

/// A type filled in one pass holds what the same type takes from the recovered value: `1e6` is an
/// integer and `123e45` its digits, whichever of the two served the call.
#[test]
fn typed_values_are_those_of_the_recovered_value() {
    // At `max_depth` an unoptimised build outgrows the stack of a test thread; an optimised one takes
    // less than 300 KB.
    let read = std::thread::Builder::new().stack_size(8 << 20);
    let read = read.spawn(read_the_suite_typed).expect("a thread");
    read.join().expect("every value alike");
}

fn read_the_suite_typed() {
    use serde::Deserialize;
    let mut accepted = 0;
    for suite in ["test_parsing", "test_transform"] {
        for (path, bytes) in cases(suite) {
            let Ok(filled) = partial_json_repair::from_slice::<serde_json::Value>(&bytes) else {
                let name = path.file_name().unwrap().to_string_lossy();
                assert!(!name.starts_with("y_"), "{name} refused");
                continue;
            };
            accepted += 1;
            let recovered = partial_json_repair::AzaJsonParser::default()
                .parse(&bytes[..])
                .unwrap_or_else(|_| panic!("{}: nothing recovered", path.display()));
            // A lone surrogate becomes U+FFFD here and is refused there.
            if let Ok(taken) = serde_json::Value::deserialize(recovered.value.root()) {
                assert_eq!(filled, taken, "{}", path.display());
            }
        }
    }
    assert!(accepted > 100, "only {accepted} accepted");
}

/// A struct reads only an object on both typed routes: serde's derive would fill `{x, y}` by
/// position from `[10, 20]`, values in fields the document never named.
#[test]
fn struct_from_array_is_refused() {
    #[derive(serde::Deserialize, Debug)]
    #[allow(dead_code, reason = "only the refusal is read")]
    struct Point {
        x: i64,
        y: i64,
    }
    assert!(partial_json_repair::from_slice::<Point>(b"[10, 20]").is_err());
    assert!(partial_json_repair::from_str::<Point>("[10, 20]").is_err());
    let point =
        partial_json_repair::from_slice::<Point>(br#"{"x": 1e2, "y": 3}"#).expect("an object");
    assert_eq!((point.x, point.y), (100, 3));
}
