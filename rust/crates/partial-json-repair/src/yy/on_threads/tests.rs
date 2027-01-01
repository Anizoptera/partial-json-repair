//! Wherever the text is cut, the document is the one a single reader makes, or none.

use super::{Doc, cuts, read_cut};
use alloc::{format, string::String, vec::Vec};
use core::num::NonZeroUsize;

const THREADS: NonZeroUsize = NonZeroUsize::new(3).unwrap();

/// Every value with all that readers ask of it, but not where in the text it stands.
fn told(doc: &Doc) -> String {
    let mut told = String::new();
    for at in 0..doc.values() {
        if doc.kind(at) == super::Kind::Double {
            assert_eq!(doc.number(at).parse(), Ok(doc.double(at)));
            told += &format!("Number {:?}\n", doc.number(at));
            continue;
        }
        if doc.kind(at) == super::Kind::Number {
            told += &format!("Number {:?}\n", doc.number(at));
            continue;
        }
        told += &format!("{:?} {} {}", doc.kind(at), doc.len(at), doc.next(at));
        if doc.kind(at) == super::Kind::Str {
            told += &format!(" {:?} {}", doc.bytes(at), doc.lone_surrogate(at));
        }
        told.push('\n');
    }
    told
}

/// Reads `text` cut at `at` and compares. Whether the pieces made the document.
fn read_at(text: &str, at: &[usize], max_depth: usize) -> bool {
    let one = super::super::parse_text(text, max_depth).map(|doc| told(&doc));
    let read = read_cut::<false>(text.as_bytes(), at, max_depth, true, THREADS);
    let converted = read_cut::<true>(text.as_bytes(), at, max_depth, true, THREADS);
    let [read, converted] = [read, converted].map(|read| read.map(|doc| told(&doc)));
    assert_eq!(converted, read, "{text} cut at {at:?}");
    if let Some(read) = &read {
        assert_eq!(one.as_ref(), Some(read), "{text} cut at {at:?}");
    }
    read.is_some()
}

const TEXTS: &[&str] = &[
    r#"[1,2,3]"#,
    r#"{"a":1,"b":[1,{"c":[]},{}],"d":{"e":{"f":[[1,2],[3,4]]}},"g":"h"}"#,
    r#" [ [ [ 1 , 2 ] , [ ] ] , { "a" : [ "b" , "c" ] , "d" : { } } , null ] "#,
    r#"{"a":"x,\"y\",z","b\\":"\\","c":",","d":["]","}",",{"],"é":"\u00e9,\ud800"}"#,
    r#"[[[[[1,2],3],4],5],6]"#,
    r#"{"a":{"b":{"c":1,"d":2},"e":3},"f":4,"a":5}"#,
    r#"[true,false,null,-1.5e3,"",[[],[]],{"a":{}}]"#,
    r#"[{"a":1},{"a":2},{"a":3}]"#,
];

/// Not JSON, or not one value.
const DAMAGED: &[&str] = &[
    r#"[1,2,3"#,
    r#"[1,2,]"#,
    r#"[1,,2]"#,
    r#"{"a":1,"b"}"#,
    r#"{"a":1,"b","c":2}"#,
    r#"[1,"b":2]"#,
    r#"{"a":[1,2},"b":3]"#,
    r#"[1,2],[3,4]"#,
    r#"[1,2]] "#,
    r#"{"a":1,}"#,
    r#"{"a":1,"b":[2,3}}"#,
    r#"{"a":1,"b":2}}"#,
    r#"[1,2] x"#,
    r#"["a,b"#,
    r#"[1,2},3]"#,
    r#"[{"a":1,"b":2],3]"#,
];

fn commas(text: &str) -> Vec<usize> {
    let commas = text.bytes().enumerate().filter(|&(_, byte)| byte == b',');
    commas.map(|(at, _)| at + 1).collect()
}

/// Every choice of up to three cuts at `at`.
fn choices(at: &[usize]) -> Vec<Vec<usize>> {
    let mut choices = Vec::new();
    for (nth, &one) in at.iter().enumerate() {
        choices.push(alloc::vec![0, one]);
        for (next, &two) in at.iter().enumerate().skip(nth + 1) {
            choices.push(alloc::vec![0, one, two]);
            choices.extend(
                at[next + 1..]
                    .iter()
                    .map(|&three| alloc::vec![0, one, two, three]),
            );
        }
    }
    choices
}

#[test]
fn pieces_cut_anywhere_make_the_document_of_one_reader() {
    for text in TEXTS {
        let all = commas(text);
        let within = |at: &usize| {
            let quotes = text.as_bytes()[..*at].iter().enumerate();
            quotes
                .filter(|&(at, &byte)| byte == b'"' && super::lone_quote(text.as_bytes(), at))
                .count()
                % 2
                == 1
        };
        for at in choices(&all) {
            let parts_values = at[1..].iter().all(|at| !within(at));
            assert_eq!(
                read_at(text, &at, 128),
                parts_values,
                "{text} cut at {at:?}"
            );
        }
    }
}

#[test]
fn damage_is_never_read_as_json() {
    for text in DAMAGED {
        for at in choices(&commas(text)) {
            assert!(!read_at(text, &at, 128), "{text} cut at {at:?}");
        }
    }
}

#[test]
fn no_container_opens_beyond_the_depth_the_caller_allows() {
    for depth in 1..40 {
        let (open, close) = ("[".repeat(depth), "]".repeat(depth));
        // All of it opens before the first cut, or half of it behind.
        let (upper, lower) = open.split_at(depth / 2);
        for text in [
            format!("{open}1,2,3{close}"),
            format!("{upper}1,{lower}2,3{close}"),
        ] {
            for most in 1..40 {
                for at in choices(&commas(&text)) {
                    let read = read_at(&text, &at, most);
                    assert!(!read || depth <= most, "{depth} of {most}");
                }
            }
        }
    }
}

/// Long strings stand wherever the text is looked at to tell how many values it has, and numbers between.
#[test]
fn more_values_than_expected_are_all_kept() {
    let part = format!("\"{}\",{}", "x".repeat(1100), "1,".repeat(1000));
    let text = format!("[{}2]", part.repeat(16));
    let one = super::super::parse_text(&text, 128).unwrap();
    assert!(one.values() > 10 * super::values_about(text.as_bytes()));
    let at = cuts(text.as_bytes(), 1500);
    assert!(at.len() > 10 && read_at(&text, &at, 128), "{at:?}");
}

#[test]
fn malformed_utf8_is_left_to_the_reader_that_mends_it() {
    let mut text = br#"["a long enough text to be read by blocks: x","b",1]"#.to_vec();
    let at = [0, commas(core::str::from_utf8(&text).unwrap())[0]];
    assert!(read_cut::<false>(&text, &at, 128, false, THREADS).is_some());
    text[43] = 0xff;
    assert!(read_cut::<false>(&text, &at, 128, false, THREADS).is_none());
}

#[test]
fn cuts_are_found_outside_strings() {
    let record =
        r#"{"id":12,"text":"one, \"two\", {three}, four","tags":["a,b","c"],"at":[1.5,-2]},"#;
    let text = format!("[{}1]", record.repeat(40));
    for size in 1..record.len() * 2 {
        let at = cuts(text.as_bytes(), size);
        assert!(at.len() > 1, "{size}");
        assert!(read_at(&text, &at, 128), "cut about every {size}: {at:?}");
    }
    let numbers = format!("[{}[1,2]]", "[1.5,-2e3],".repeat(99));
    assert!(read_at(&numbers, &cuts(numbers.as_bytes(), 100), 128));
}

/// How long one text of 64 MB takes by number of threads. Elapsed time is all that can tell: a count of
/// instructions adds the threads up. Run it by name on an idle machine, in a release build.
#[test]
#[ignore = "hardware comparison"]
fn time_by_number_of_threads() {
    let record = r#"{"id":12,"text":"one, \"two\", {three}","tags":["a,b","c"],"at":[1.5,-2]},"#;
    let text = format!("[{}1]", record.repeat((64 << 20) / record.len()));
    let least = |mut read: alloc::boxed::Box<dyn FnMut() -> Option<Doc> + '_>| {
        let round = |_| {
            let start = std::time::Instant::now();
            assert!(core::hint::black_box(read()).is_some());
            start.elapsed()
        };
        (0..15).map(round).min().unwrap()
    };
    let one = least(alloc::boxed::Box::new(|| {
        super::super::parse_text(&text, 512).map(super::super::DocHandle::into_doc)
    }));
    std::println!("one reader: {one:?}");
    for threads in [2, 4, 8, 12, 16] {
        let threads = NonZeroUsize::new(threads).unwrap();
        let time = least(alloc::boxed::Box::new(|| {
            super::parse_on_threads::<false>(text.as_bytes(), 512, true, threads)
        }));
        let times = one.as_secs_f64() / time.as_secs_f64();
        std::println!("{threads} threads: {time:?}, {times:.1} times");
    }
}
