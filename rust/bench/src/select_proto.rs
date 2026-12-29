//! Selected-read premise probe: a selected read as the whole-input
//! descent parse followed by a query over the built Document, against the readers
//! that answer the same selections in the crate.
//!
//! Why: on `ladder/65536` the plain parse reads 24/B while every selected read costs 57-139/B, and
//! the rivals leading those rows (sonic-rs key reads, 20-22/B) parse whole and then look up. Each
//! subject answers what its `jobs.rs` twin answers (matches plus one, 0 for a refusal) so
//! `insn.ts` compares equal answers. What it leaves out: delivering each match as an item
//! (`parse_many` yields one per match); here a match is counted where it sits in the Document,
//! which a design handing out borrowed nodes would also do.

use partial_json_repair::{AzaJson, AzaJsonParser};
use std::hint::black_box;

fn parsed(input: &[u8], query: impl FnOnce(AzaJson<'_>) -> usize) -> usize {
    thread_local! { static PARSER: AzaJsonParser = AzaJsonParser::default(); }
    PARSER.with(|parser| match parser.parse(input) {
        Ok(success) => 1 + query(success.value.root()),
        Err(_) => 0,
    })
}

/// Every node, depth first, with an explicit stack (no recursion over input depth).
fn each_node(root: AzaJson<'_>, mut visit: impl FnMut(Option<&str>, &AzaJson<'_>)) {
    let mut stack = vec![root];
    while let Some(node) = stack.pop() {
        match &node {
            AzaJson::Object(object) => {
                for (key, value) in object.members() {
                    visit(key.as_str(), &value);
                    if matches!(value, AzaJson::Object(_) | AzaJson::Array(_)) {
                        stack.push(value);
                    }
                }
            }
            AzaJson::Array(items) => {
                for value in items.iter() {
                    if matches!(value, AzaJson::Object(_) | AzaJson::Array(_)) {
                        stack.push(value);
                    }
                }
            }
            _ => {}
        }
    }
}

/// `..name`: every member named `name` at any depth.
pub fn search_frequent(input: &[u8]) -> usize {
    parsed(input, |root| {
        let mut hits = 0;
        each_node(root, |key, value| {
            if key == Some("name") {
                black_box(value);
                hits += 1;
            }
        });
        hits
    })
}

/// `[*].meta.n`.
pub fn path_each(input: &[u8]) -> usize {
    parsed(input, |root| {
        let AzaJson::Array(items) = root else {
            return 0;
        };
        let mut hits = 0;
        for item in items.iter() {
            if let Some(n) = member(&item, "meta").and_then(|meta| member(&meta, "n")) {
                black_box(n);
                hits += 1;
            }
        }
        hits
    })
}

/// `[*]` members whose key starts with `n`.
pub fn key_prefix(input: &[u8]) -> usize {
    parsed(input, |root| {
        let AzaJson::Array(items) = root else {
            return 0;
        };
        let mut hits = 0;
        for item in items.iter() {
            if let AzaJson::Object(object) = item {
                for (key, value) in object.members() {
                    if key.as_str().is_some_and(|k| k.starts_with('n')) {
                        black_box(value);
                        hits += 1;
                    }
                }
            }
        }
        hits
    })
}

/// Root members whose key starts with `k1`.
pub fn key_wide(input: &[u8]) -> usize {
    parsed(input, |root| {
        let AzaJson::Object(object) = root else {
            return 0;
        };
        let mut hits = 0;
        for (key, value) in object.members() {
            if key.as_str().is_some_and(|k| k.starts_with("k1")) {
                black_box(value);
                hits += 1;
            }
        }
        hits
    })
}

/// `[*].name` whose string value passes `test`.
fn value_test(input: &[u8], test: impl Fn(&str) -> bool) -> usize {
    parsed(input, |root| {
        let AzaJson::Array(items) = root else {
            return 0;
        };
        let mut hits = 0;
        for item in items.iter() {
            if let Some(AzaJson::String(name)) = member(&item, "name")
                && name.as_str().is_some_and(&test)
            {
                black_box(&name);
                hits += 1;
            }
        }
        hits
    })
}

pub fn value_prefix(input: &[u8]) -> usize {
    value_test(input, |s| s.starts_with('a'))
}

pub fn value_equals(input: &[u8]) -> usize {
    value_test(input, |s| s == "zzzz")
}

/// The last member of `name` (a repeated key answers its last, as `get` does), by a linear scan:
/// records are narrow, and a wide object's lookup goes through its close-time index instead.
fn member<'v>(node: &AzaJson<'v>, name: &str) -> Option<AzaJson<'v>> {
    let AzaJson::Object(object) = node else {
        return None;
    };
    object
        .members()
        .rev()
        .find(|(key, _)| key.as_str() == Some(name))
        .map(|(_, value)| value)
}
