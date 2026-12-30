//! Instructions a byte of every call over many shapes of text, each at two sizes, as `shapes.ts` reads
//! them: `rust-shapes [<group>]` prints one line per shape, `<shape> <call>=<small>,<large> …`.
//! `rust-shapes run <shape> <call> <times>` repeats one cell for a sampler.
//!
//! A row of `insn.ts` guards an input somebody thought of. What costs a caller tens of times more is the
//! input nobody did: text of another script, a key of 20 letters, one damaged item in a long list. So
//! nothing here is chosen for its cost, and each shape is judged by its neighbours.

use partial_json_repair::{
    AzaJsonDiagnosticsMode, AzaJsonParser, AzaJsonPathSegment, AzaJsonStreamParser, AzaJsonUtf16,
};
use serde::de::IgnoredAny;
use std::hint::black_box;
use std::num::NonZeroUsize;

#[path = "../../lean/src/rusage.rs"]
mod rusage;

type Make = fn(usize) -> String;
/// A name and what writes one item of it.
type Shape = (&'static str, Make);
type Call = (&'static str, Box<dyn Fn(&str)>);

/// Eight times apart: a cost that grows with the text shows between them.
const SIZES: [usize; 2] = [24 << 10, 192 << 10];

const CLEAN: &[Shape] = &[
    ("ints", |i| format!("{}", i * 37)),
    ("negints", |i| format!("-{}", i * 37)),
    ("digits", |i| format!("{}", i % 10)),
    ("floats", |i| format!("{}.{}", i, i * 7919 % 100000)),
    ("exps", |i| format!("{}.5e-{}", i, i % 30)),
    ("bigints", |i| format!("1234567890123456789{i}")),
    ("bools", |i| {
        (if i % 2 == 0 { "true" } else { "false" }).into()
    }),
    ("nulls", |_| "null".into()),
    ("empties", |i| ["{}", "[]", "\"\""][i % 3].into()),
    ("one-item", |i| format!("[{i}]")),
    ("str3", |i| format!("\"a{}\"", i % 90)),
    ("str15", |i| format!("\"abcdefghijk{:04}\"", i % 9999)),
    ("str17", |i| format!("\"abcdefghijklm{:04}\"", i % 9999)),
    ("str40", |i| {
        format!("\"the quick brown fox jumps over it {:06}\"", i)
    }),
    ("str300", |i| {
        format!("\"{} {i}\"", "lorem ipsum dolor sit amet ".repeat(11))
    }),
    ("esc-n", |i| format!("\"line {i}\\nnext\\nmore\\n\"")),
    ("esc-quote", |i| {
        format!("\"say \\\"{i}\\\" and \\\"x\\\"\"")
    }),
    ("esc-u", |i| format!("\"\\u00e9\\u4e2d {i}\"")),
    ("esc-emoji", |i| format!("\"\\ud83d\\ude00 {i}\"")),
    ("esc-slash", |i| format!("\"https:\\/\\/a.b\\/c\\/{i}\"")),
    ("cjk", |i| format!("\"日本語のテキスト{i}\"")),
    ("cyr", |i| format!("\"Привет, мир {i}\"")),
    ("emoji", |i| format!("\"😀 ok {i}\"")),
    ("accents", |i| format!("\"café à la crème {i}\"")),
    ("obj1", |i| format!("{{\"id\":{i}}}")),
    ("obj5", |i| {
        format!(
            "{{\"id\":{i},\"name\":\"user {i}\",\"ok\":true,\"tags\":[\"a\",\"b\"],\"at\":null}}"
        )
    }),
    ("spaced", |i| {
        format!("{{\"id\": {i}, \"name\": \"user {i}\", \"ok\": true}}")
    }),
    ("pretty", |i| {
        format!(
            "{{\n    \"id\": {i},\n    \"name\": \"user {i}\",\n    \"tags\": [\n      \"a\",\n      \"b\"\n    ]\n  }}"
        )
    }),
    ("crlf", |i| {
        format!("{{\r\n  \"id\": {i},\r\n  \"b\": \"c\"\r\n}}")
    }),
    ("tabs", |i| {
        format!("{{\n\t\t\"id\":\t{i},\n\t\t\"b\":\t\"c\"\n\t}}")
    }),
    ("nest", |i| format!("{}{i}{}", "[".repeat(9), "]".repeat(9))),
    ("nestobj", |i| {
        format!("{}{i}{}", "{\"a\":".repeat(9), "}".repeat(9))
    }),
    ("longkey", |i| {
        format!("{{\"a_rather_long_key_name_for_{i}\":1}}")
    }),
    ("esckey", |i| format!("{{\"a\\nb{i}\":1}}")),
    ("dupkeys", |i| format!("{{\"a\":{i},\"a\":2}}")),
];

const DAMAGED: &[Shape] = &[
    ("trail-comma", |i| format!("{{\"id\":{i},\"b\":[1,2,],}}")),
    ("single-q", |i| format!("{{'id':{i},'b':'text {i}'}}")),
    ("bare-key", |i| format!("{{id:{i},name:\"x\"}}")),
    ("bare-val", |i| {
        format!("{{\"id\":word{i},\"b\":two words}}")
    }),
    ("python", |i| {
        format!("{{\"id\":{i},\"a\":True,\"b\":None}}")
    }),
    ("line-cmt", |i| format!("{{\"id\":{i}, // note\n\"b\":1}}")),
    ("block-cmt", |i| format!("{{\"id\":/* c */{i}}}")),
    ("hash-cmt", |i| format!("{{\"id\":{i} # note\n}}")),
    ("no-comma", |i| format!("{{\"id\":{i} \"b\":2}}")),
    ("no-comma-nl", |i| format!("{{\"id\":{i}\n\"b\":2}}")),
    ("no-colon", |i| format!("{{\"id\" {i}}}")),
    ("equals", |i| format!("{{\"id\"={i}}}")),
    ("arrow", |i| format!("{{\"id\"=>{i}}}")),
    ("semi", |i| format!("{{\"id\":{i};\"b\":2}}")),
    ("dbl-comma", |i| format!("{{\"id\":{i},,\"b\":2}}")),
    ("inner-q", |i| {
        format!("{{\"id\":\"say \"hi\" to {i}\",\"b\":1}}")
    }),
    ("raw-nl", |i| format!("{{\"id\":\"two\nlines {i}\"}}")),
    ("raw-tab", |i| format!("{{\"id\":\"a\tb {i}\"}}")),
    ("no-open-q", |i| format!("{{id\":{i}}}")),
    ("no-close-q", |i| format!("{{\"id\":\"text {i}}}")),
    ("bad-esc", |i| format!("\"C:\\dir\\sub\\{i}\"")),
    ("lone-sur", |i| format!("\"\\ud83d {i}\"")),
    ("smart-q", |i| format!("{{“id”:“text {i}”}}")),
    ("apos", |i| format!("{{'id':'it's {i}'}}")),
    ("nan", |i| format!("[NaN,Infinity,{i}]")),
    ("hex", |i| format!("0x{i:x}")),
    ("zeros", |i| format!("00{i}")),
    ("plus", |i| format!("+{i}")),
    ("dot5", |i| format!(".{i}")),
    ("5dot", |i| format!("{i}.")),
    ("under", |i| format!("1_000_{i}")),
    ("ellipsis", |i| format!("[{i}, ...]")),
    ("concat", |i| format!("\"a\" + \"b{i}\"")),
    ("triple", |i| format!("\"\"\"text {i}\"\"\"")),
    ("backtick", |i| format!("`text {i}`")),
    ("entity", |i| format!("{{&quot;id&quot;:{i}}}")),
    ("wrong-close", |i| format!("{{\"id\":[{i}}}")),
    ("extra-close", |i| format!("[{i}]]")),
    ("undefined", |_| "undefined".into()),
    ("func", |i| format!("{{\"d\":ObjectId(\"{i}\")}}")),
    ("tuple", |i| format!("({i}, 2)")),
    ("dbl-brace", |i| format!("{{{{\"id\":{i}}}}}")),
];

const LONG: &[Shape] = &[
    ("plain", |i| format!("some words of a reply {i} ")),
    ("lines", |i| format!("a line of it {i}\\n")),
    ("quotes", |i| format!("say \\\"word {i}\\\" now ")),
    ("code", |i| {
        format!("if (a[{i}] == '}}') {{ b = \\\"x\\\"; }}\\n")
    }),
    ("cjk", |_| "中文字符，".into()),
    ("u-cjk", |_| "\\u4e2d\\u6587\\u5b57".into()),
    ("u-latin", |i| format!("caf\\u00e9 na\\u00efve {i} ")),
    ("u-emoji", |_| "ok \\ud83d\\ude00 ".into()),
    ("emoji", |_| "ok 😀 ".into()),
    ("json", |i| {
        format!("{{\\\"id\\\": {i}, \\\"tags\\\": [1, 2]}}, ")
    }),
    ("path", |i| format!("C:\\\\dir\\\\file{i} ")),
    ("comma", |i| format!("a, b: {i}, c] ")),
    ("raw-nl", |i| format!("a line {i}\n")),
    ("bare-q", |i| format!("the \"word\" {i} ")),
];

/// What the shapes stand in.
#[derive(Clone, Copy, PartialEq)]
enum Group {
    /// Every item of one list.
    List,
    /// One damaged item early in a long clean list.
    OneDamaged,
    /// Every line of a log.
    Lines,
    /// One long string, which `name` selects or no path reaches.
    Text { selected: bool },
}

const GROUPS: &[(&str, Group, &[Shape])] = &[
    ("clean", Group::List, CLEAN),
    ("damaged", Group::List, DAMAGED),
    ("one-damaged", Group::OneDamaged, DAMAGED),
    ("clean-lines", Group::Lines, CLEAN),
    ("damaged-lines", Group::Lines, DAMAGED),
    ("text", Group::Text { selected: true }, LONG),
    ("other-text", Group::Text { selected: false }, LONG),
];

fn text(group: Group, make: Make, size: usize) -> String {
    let (open, between, close) = match group {
        Group::List | Group::OneDamaged => ("[", ",", "]"),
        Group::Lines => ("", "\n", ""),
        Group::Text { selected: true } => (r#"{"id":1,"name":""#, "", "\"}"),
        Group::Text { selected: false } => (r#"{"id":1,"text":""#, "", "\"}"),
    };
    let mut out = String::from(open);
    for i in 0.. {
        if out.len() >= size {
            break;
        }
        if i > 0 {
            out.push_str(between);
        }
        if group == Group::OneDamaged && i != 40 {
            out.push_str(&format!(r#"{{"id":{i},"name":"user {i}"}}"#));
        } else {
            out.push_str(&make(i));
        }
    }
    out + close
}

/// Feeds `text` in chunks of `size` bytes and drops what each feed gives.
macro_rules! feed {
    ($stream:expr, $text:expr, $size:expr) => {
        feed_all!($stream, $text.as_bytes(), $size)
    };
}

macro_rules! feed_all {
    ($stream:expr, $all:expr, $size:expr) => {{
        let mut stream = $stream;
        let mut items = 0;
        for chunk in $all.chunks($size) {
            items += stream.feed(chunk).count();
        }
        black_box(items + stream.end().count());
    }};
}

/// [`feed_all`] with a look at the open value after each chunk.
macro_rules! view_all {
    ($all:expr, $size:expr) => {{
        let mut stream = AzaJsonStreamParser::new(plain()).viewed();
        for chunk in $all.chunks($size) {
            black_box(stream.feed(chunk).count());
            black_box(stream.view().is_ok());
        }
        black_box(stream.end().count());
    }};
}

fn units(text: &str) -> Vec<u16> {
    text.encode_utf16().collect()
}

/// Behind the first quote of the text, where a string begins, or its start.
fn in_a_string(text: &str) -> usize {
    text.find('\"').map_or(0, |quote| quote + 1)
}

fn plain() -> AzaJsonParser {
    AzaJsonParser::default()
}

/// Every refusal is told: a damaged text would otherwise cost what stands before its first.
fn strict() -> AzaJsonParser {
    AzaJsonParser {
        fail_fast: false,
        max_errors: NonZeroUsize::MAX,
        ..AzaJsonParser::strict()
    }
}

fn reports() -> AzaJsonParser {
    AzaJsonParser {
        diagnostics: AzaJsonDiagnosticsMode::On,
        ..plain()
    }
}

fn calls() -> Vec<Call> {
    let named = || {
        let path = vec![
            AzaJsonPathSegment::AnyDepth,
            AzaJsonPathSegment::Key("name".into()),
        ];
        plain().select(vec![path]).expect("a path")
    };
    let mut calls: Vec<Call> = vec![
        (
            "parse",
            Box::new(move |t| drop(black_box(plain().parse(t)))),
        ),
        (
            "reported",
            Box::new(move |t| drop(black_box(reports().parse(t)))),
        ),
        ("located", {
            let parser = AzaJsonParser {
                locations: true,
                ..plain()
            };
            Box::new(move |t| drop(black_box(parser.parse(t))))
        }),
        ("strict", Box::new(|t| drop(black_box(strict().parse(t))))),
        (
            "repair",
            Box::new(move |t| drop(black_box(plain().repair(t)))),
        ),
        (
            "many",
            Box::new(|t| {
                black_box(plain().parse_many(t).count());
            }),
        ),
        (
            "strict-many",
            Box::new(|t| {
                black_box(strict().parse_many(t).count());
            }),
        ),
        (
            "reported-many",
            Box::new(move |t| {
                black_box(reports().parse_many(t).count());
            }),
        ),
        (
            "utf16",
            Box::new(move |t| {
                let units: Vec<u16> = t.encode_utf16().collect();
                drop(black_box(plain().parse(&AzaJsonUtf16::new(&units))));
            }),
        ),
        (
            "typed",
            Box::new(move |t| drop(black_box(plain().parse_typed::<IgnoredAny>(t)))),
        ),
        (
            "records",
            Box::new(move |t| {
                black_box(plain().records::<IgnoredAny, _>(t.as_bytes()).count());
            }),
        ),
        (
            "write",
            Box::new(move |t| {
                if let Ok(read) = plain().parse(t) {
                    drop(black_box(partial_json_repair::to_string(
                        &read.value.root(),
                    )));
                }
            }),
        ),
    ];
    calls.push(("select", {
        let parser = named();
        Box::new(move |t| drop(black_box(parser.parse(t))))
    }));
    calls.push(("get", {
        let path = vec![
            AzaJsonPathSegment::Index(300),
            AzaJsonPathSegment::Key("name".into()),
        ];
        let parser = plain().select(vec![path]).expect("a path");
        Box::new(move |t| drop(black_box(parser.get(t.as_bytes()))))
    }));
    for (names, size) in [
        (
            ["stream-4k", "selected-4k", "fragments-4k", "early-4k"],
            4096,
        ),
        (["stream-16", "selected-16", "fragments-16", "early-16"], 16),
    ] {
        calls.push((
            names[0],
            Box::new(move |t| feed!(AzaJsonStreamParser::new(plain()), t, size)),
        ));
        let parser = named();
        calls.push((
            names[1],
            Box::new(move |t| feed!(parser.stream_parser(), t, size)),
        ));
        let parser = named().fragments().expect("scalars");
        calls.push((
            names[2],
            Box::new(move |t| feed!(parser.stream_parser(), t, size)),
        ));
        let parser = named().occurrences();
        calls.push((
            names[3],
            Box::new(move |t| feed!(parser.stream_parser(), t, size)),
        ));
    }
    calls.push((
        "reported-stream-4k",
        Box::new(move |t| feed!(AzaJsonStreamParser::new(reports()), t, 4096)),
    ));
    for (name, size) in [("strict-stream-4k", 4096), ("strict-stream-16", 16)] {
        calls.push((
            name,
            Box::new(move |t| feed!(AzaJsonStreamParser::new(strict()), t, size)),
        ));
    }
    // What a caller asks of members, on a whole text and where nobody looks at a value before it ends.
    let skip = vec![vec![
        AzaJsonPathSegment::AnyDepth,
        AzaJsonPathSegment::Key("name".into()),
    ]];
    let resolve = partial_json_repair::AzaJsonDuplicateKeys::Resolve;
    let skips = AzaJsonParser {
        skip: skip.into(),
        ..plain()
    };
    let resolves = AzaJsonParser {
        duplicate_keys: resolve,
        ..plain()
    };
    for (names, parser) in [
        (["skip", "skip-stream-4k"], skips),
        (["resolve", "resolve-stream-4k"], resolves),
    ] {
        let whole = parser.clone();
        calls.push((names[0], Box::new(move |t| drop(black_box(whole.parse(t))))));
        calls.push((
            names[1],
            Box::new(move |t| feed!(AzaJsonStreamParser::new(parser.clone()), t, 4096)),
        ));
    }
    calls.push(("view-64", Box::new(|t| view_all!(t.as_bytes(), 64))));
    // The same text in another form, which must cost much the same.
    for (name, size) in [("utf16-stream-4k", 4096), ("utf16-stream-16", 16)] {
        let feed = move |t: &str| feed_all!(AzaJsonStreamParser::new(plain()), units(t), size);
        calls.push((name, Box::new(feed)));
    }
    let parser = named();
    calls.push((
        "utf16-selected-16",
        Box::new(move |t| feed_all!(parser.stream_parser(), units(t), 16)),
    ));
    let parser = named().fragments().expect("scalars");
    calls.push((
        "utf16-fragments-16",
        Box::new(move |t| feed_all!(parser.stream_parser(), units(t), 16)),
    ));
    calls.push(("utf16-view-64", Box::new(|t| view_all!(units(t), 64))));
    calls.push((
        "lone-view-64",
        Box::new(|t| {
            let mut units = units(t);
            units.insert(in_a_string(t), 0xD83D);
            view_all!(units, 64);
        }),
    ));
    calls.push((
        "malformed-view-64",
        Box::new(|t| {
            let mut bytes = t.as_bytes().to_vec();
            bytes.insert(in_a_string(t), 0xFF);
            view_all!(bytes, 64);
        }),
    ));
    calls
}

/// The cheapest of `times` calls: what else the machine does only adds.
fn cost(call: &dyn Fn(&str), text: &str, times: usize) -> f64 {
    let once = || {
        let before = rusage::rusage().0;
        call(text);
        rusage::rusage().0 - before
    };
    let best = (0..times).map(|_| once()).min().unwrap_or_default();
    best as f64 / text.len() as f64
}

fn main() {
    let args: Vec<String> = std::env::args().skip(1).collect();
    let args: Vec<&str> = args.iter().map(String::as_str).collect();
    let calls = calls();
    for &(name, group, shapes) in GROUPS {
        for &(shape, make) in shapes {
            let shape = format!("{name}/{shape}");
            if let ["run", wanted, call, times] = args[..] {
                if wanted == shape {
                    let (_, run) = calls
                        .iter()
                        .find(|(name, _)| *name == call)
                        .expect("a call");
                    let text = text(group, make, SIZES[1]);
                    (0..times.parse().expect("a count")).for_each(|_| run(&text));
                }
                continue;
            }
            if args.first().is_some_and(|wanted| *wanted != name) {
                continue;
            }
            let texts = SIZES.map(|size| text(group, make, size));
            print!("{shape}");
            // The plain read tells what each costs its neighbours.
            let counted = |call: &str| {
                call == "parse"
                    || args.len() < 2
                    || args[1..].iter().any(|part| call.contains(part))
            };
            for (call, run) in calls.iter().filter(|(call, _)| counted(call)) {
                // The first calls warm up, and a stray one weighs little in the longer text.
                let [small, large] =
                    [(0, 4), (1, 2)].map(|(at, times)| cost(run, &texts[at], times));
                print!(" {call}={small:.1},{large:.1}");
            }
            println!();
        }
    }
}
