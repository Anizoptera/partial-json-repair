//! A setting costs nothing until the text meets it, and then it still acts: each call answers as
//! recovery does, and the reader of clean text took what no setting touches.

use alloc::{format, string::String, vec, vec::Vec};

use super::{CLEAN_READS, YY_OFF};
use crate::{
    AzaJsonDangerousKeyPolicy as Dangerous, AzaJsonDiagnosticsMode, AzaJsonDuplicateKeys,
    AzaJsonGot, AzaJsonParser, AzaJsonPathSegment as Segment,
};

type Path = Vec<Segment<'static>>;

fn key(key: &'static str) -> Segment<'static> {
    Segment::Key(key.into())
}

/// Each with whether a caller asks something of every text, a report or a place.
fn settings() -> Vec<(&'static str, bool, AzaJsonParser)> {
    let default = AzaJsonParser::default;
    let most = |most| core::num::NonZeroUsize::new(most).expect("positive");
    let skip = |path: Path| AzaJsonParser {
        skip: vec![path].into(),
        ..default()
    };
    let governs = |on_dangerous_key| AzaJsonParser {
        on_dangerous_key,
        ..default()
    };
    let report = AzaJsonDiagnosticsMode::On;
    vec![
        ("default", false, default()),
        ("strict", false, AzaJsonParser::strict()),
        ("drop", false, governs(Dangerous::Drop)),
        ("reject", false, governs(Dangerous::Reject)),
        (
            "resolve",
            false,
            AzaJsonParser {
                duplicate_keys: AzaJsonDuplicateKeys::Resolve,
                ..default()
            },
        ),
        ("skip", false, skip(vec![Segment::AnyDepth, key("gone")])),
        ("skip a path", false, skip(vec![key("a"), key("b")])),
        (
            "depth",
            false,
            AzaJsonParser {
                max_depth: most(4),
                ..default()
            },
        ),
        (
            "scalar",
            false,
            AzaJsonParser {
                max_scalar: most(4),
                ..default()
            },
        ),
        (
            "object only",
            false,
            AzaJsonParser {
                object_only: true,
                ..default()
            },
        ),
        (
            "locations",
            true,
            AzaJsonParser {
                locations: true,
                ..default()
            },
        ),
        (
            "report",
            true,
            AzaJsonParser {
                diagnostics: report,
                ..default()
            },
        ),
        (
            "report, resolve, drop, skip",
            true,
            AzaJsonParser {
                diagnostics: report,
                duplicate_keys: AzaJsonDuplicateKeys::Resolve,
                on_dangerous_key: Dangerous::Drop,
                skip: vec![vec![Segment::AnyDepth, key("gone")]].into(),
                ..default()
            },
        ),
    ]
}

/// Nothing above acts on these.
const CALM: &[&str] = &[
    r#"{"a":{"c":[1,2.5,"x\ny"]},"b":"C:\\ \"q\"","n":null}"#,
    r#"{"a":{"c":"\u00e9 \u0159 C:\\dir\n"},"b":7}"#,
    " {\"a\": {\"b2\": 12345678901234567890}, \"b\": [true, -0.0, 1e2]} \n",
];

/// Something above acts on each of these, damage among it.
const MET: &[&str] = &[
    r#"{"a":{"b":1,"c":2},"b":3}"#,
    r#"{"a":1,"a":{"b":2,"c":3,"b":4},"b":5}"#,
    r#"{"a":{"b":{"gone":1,"x":2}},"gone":[1],"b":{"g\u006fne":1}}"#,
    r#"{"a":{"__proto__":{"b":1},"c":2},"b":{"constructor":3}}"#,
    r#"{"a":{"c":{"\u005f_proto__":1}},"b":1}"#,
    r#"{"a":{"b":"\\u0061"},"b":"\\u005f_proto__"}"#,
    r#"{"a":{"\_\_proto\_\_":1,"c":"\u00e9 \x"},"b":1}"#,
    r#"{"__proto__":{"b":1},"a":{"b":"__proto__"}}"#,
    r#"{"a":[[[[1]]]],"b":[[1]]}"#,
    r#"{"a":[[1]],"b":[[[1]]]}"#,
    "{\"a\":\"x\ty\",\"b\":1}",
    r#"{"a":[1,],"b":2,}"#,
    r#"{"a":1,"b":2"#,
    r#"{'a':1,"b":2}"#,
    r#"[{"a":1}]"#,
    "123456",
    r#""123456""#,
    r#"{"a":1} {"b":2}"#,
    r#"{"a":"\ud800","b":1}"#,
];

fn slowly<T>(call: impl FnOnce() -> T) -> T {
    YY_OFF.with(|off| off.set(true));
    let answer = call();
    YY_OFF.with(|off| off.set(false));
    answer
}

#[test]
fn a_setting_acts_where_the_text_meets_it_and_nowhere_else() {
    for (name, _, parser) in settings() {
        for (text, calm) in
            (CALM.iter().map(|text| (text, true))).chain(MET.iter().map(|text| (text, false)))
        {
            let typed = || format!("{:?}", parser.parse_typed::<serde_json::Value>(*text));
            let parse = || format!("{:?}", parser.parse(*text));
            for call in [&typed as &dyn Fn() -> String, &parse] {
                let before = CLEAN_READS.with(core::cell::Cell::get);
                let got = call();
                let read = CLEAN_READS.with(core::cell::Cell::get) - before;
                assert_eq!(got, slowly(call), "{name}: {text}");
                assert!(read == 1 || !calm, "{name}: {text} went to recovery");
            }
            let repaired = parser.repair(*text).ok().map(|text| text.value);
            let read = slowly(|| parser.parse(*text)).ok();
            let read = read.map(|read| crate::to_string(&read.value.root()).expect("JSON"));
            let value = |text: &str| serde_json::from_str::<serde_json::Value>(text).ok();
            // One keeps the spelling of half a character, which no reader of JSON takes, and what is
            // skipped is not built, but stays in the text.
            let kept = text.contains("ud800") || name.contains("skip");
            assert!(
                kept || repaired.as_ref().and_then(|text| value(text.as_str()?))
                    == read.as_deref().and_then(value),
                "{name}: {text} repaired as {repaired:?}, read as {read:?}"
            );
        }
    }
}

#[test]
fn a_setting_the_value_never_meets_leaves_it_in_place() {
    let paths = [
        vec![key("a")],
        vec![key("b")],
        vec![key("a"), key("b")],
        vec![key("a"), key("c")],
    ];
    for (name, asks, parser) in settings() {
        for path in &paths {
            for first in [false, true] {
                let selected = parser.clone().select(vec![path.clone()]).expect("a path");
                let selected = if first {
                    selected.stop_after_matches()
                } else {
                    selected
                };
                for text in CALM.iter().chain(MET) {
                    let found = selected.get(text.as_bytes());
                    let lazy = matches!(found, AzaJsonGot::Lazy(_));
                    let recovered = AzaJsonGot::Recovered(selected.parse(*text));
                    let spelled = |got: AzaJsonGot<'_>| {
                        let value = got.value().ok().flatten();
                        value.map(|value| crate::to_string(&value.root()).expect("JSON"))
                    };
                    let told = format!("{name}, {path:?}, first {first}: {text}");
                    let found = spelled(found);
                    let want = spelled(recovered);
                    // One in place is not told of damage elsewhere (`get`), but of a key refused.
                    if want.is_some() || !lazy || name == "reject" {
                        assert_eq!(found, want, "{told}");
                    }
                    let holds = found.is_some_and(|value| !value.contains('{'));
                    // Unread text may be damaged, where the second of two backslashes may begin an escape.
                    let rejects = name == "reject" && text.contains("C:");
                    // Any path that skips a key of this name may mean this one.
                    let skips = name == "skip a path" && path.contains(&key("b"));
                    let calm = CALM.contains(text) && holds && !(asks || rejects || skips);
                    let calm = calm && name != "object only";
                    assert!(
                        lazy || !calm || first && name == "resolve",
                        "{told} went to recovery"
                    );
                }
            }
        }
    }
}

/// Long enough that a growing value reads most of a chunk at once, with what a setting acts on at
/// every place of one.
#[test]
fn a_stream_leaves_what_the_whole_read_does_at_every_chunk_size() {
    for (name, _, parser) in settings() {
        for text in CALM.iter().chain(MET) {
            if serde_json::from_str::<serde_json::Value>(text).is_err() {
                continue;
            }
            let text = format!(
                r#"{{"first":"{}","in":{text},"then":[1,2,{text}],"last":{{"a":{text},"b":true}}}}"#,
                "some words ".repeat(5)
            );
            let spelled =
                |value: &crate::AzaJsonDocument<'_>| crate::to_string(&value.root()).expect("JSON");
            let want: Vec<_> = parser
                .parse_many(&*text)
                .map(|one| one.map(|one| spelled(&one.value)).map_err(drop))
                .collect();
            for size in (1..text.len().min(140)).chain([text.len()]) {
                let mut stream = crate::AzaJsonStreamParser::new(parser.clone());
                let mut got = Vec::new();
                for chunk in text.as_bytes().chunks(size) {
                    let fed = stream.feed(chunk);
                    got.extend(fed.map(|one| one.map(|one| spelled(&one.value)).map_err(drop)));
                }
                let ended = stream.end();
                got.extend(ended.map(|one| one.map(|one| spelled(&one.value)).map_err(drop)));
                assert_eq!(got, want, "{name}: {text} by {size}");
            }
        }
    }
}

/// What nobody looked at is read without the settings until it ends. One who begins to look finds them
/// applied, and gets the same value in the end.
#[test]
fn a_long_streamed_value_has_its_settings_applied_whoever_looks() {
    let spelled =
        |value: &crate::AzaJsonDocument<'_>| crate::to_string(&value.root()).expect("JSON");
    for (name, _, parser) in settings() {
        for text in CALM.iter().chain(MET) {
            if serde_json::from_str::<serde_json::Value>(text).is_err() {
                continue;
            }
            let words = "some words ".repeat(60);
            let text = format!(r#"{{"in":{text},"first":"{words}","then":[1,{text}],"b":true}}"#);
            let text = format!("{text}\n{text}");
            let want: Vec<_> = parser
                .parse_many(&*text)
                .map(|one| one.map(|one| spelled(&one.value)).map_err(drop))
                .collect();
            for size in [16, 60, 129, 700, 1000] {
                for first_look in [0, 1, 300, 650, 750, 1100] {
                    let mut stream = crate::AzaJsonStreamParser::new(parser.clone()).viewed();
                    let (mut got, mut fed) = (Vec::new(), 0);
                    for chunk in text.as_bytes().chunks(size) {
                        let new = stream.feed(chunk);
                        got.extend(new.map(|one| one.map(|one| spelled(&one.value)).map_err(drop)));
                        fed += chunk.len();
                        if fed < first_look || first_look == 0 {
                            continue;
                        }
                        let shown = stream.view().ok().flatten();
                        let shown = shown.map(|view| crate::to_string(&view.value).expect("JSON"));
                        let hidden = match name {
                            "skip" => "\"gone\"",
                            "drop" | "reject" => "\"__proto__\":",
                            _ => continue,
                        };
                        let seen = shown.unwrap_or_default();
                        assert!(!seen.contains(hidden), "{name}: {text} by {size}: {seen}");
                    }
                    let ended = stream.end();
                    got.extend(ended.map(|one| one.map(|one| spelled(&one.value)).map_err(drop)));
                    assert_eq!(
                        got, want,
                        "{name}: {text} by {size}, seen from {first_look}"
                    );
                }
            }
        }
    }
}

/// A value whose tokens are spelled in every way the clean loop reads in passing, with other damage
/// here and there. `pick` answers below its argument.
fn spelled_loosely(out: &mut String, depth: usize, pick: &mut impl FnMut(usize) -> usize) {
    const LAYOUT: [&str; 12] = [
        "",
        "",
        "",
        "",
        "",
        " ",
        "\n",
        "  ",
        "/* c, } */",
        "// 'x\n",
        " /**/ // y\n ",
        "/*a*/ /*b*/",
    ];
    const SCALARS: [&str; 14] = [
        "1",
        "-2.5e3",
        "'one'",
        "\"two\"",
        "True",
        "False",
        "None",
        "true",
        "null",
        "''",
        "'a\nb'",
        "\"q\\\"r\"",
        "'it\\'s'",
        "bare",
    ];
    const KEYS: [&str; 7] = ["a", "'b'", "\"c\"", "d_1", "'e f'", "\"g\\n\"", "$h"];
    let layout = |out: &mut String, pick: &mut dyn FnMut(usize) -> usize| {
        out.push_str(LAYOUT[pick(LAYOUT.len())]);
    };
    let kind = pick(if depth == 0 { 3 } else { 6 });
    if depth == 5 || kind > 2 {
        return out.push_str(SCALARS[pick(SCALARS.len())]);
    }
    let object = kind < 2;
    out.push(if object { '{' } else { '[' });
    let items = pick(4);
    for item in 0..items {
        layout(out, pick);
        if object {
            out.push_str(KEYS[pick(KEYS.len())]);
            layout(out, pick);
            out.push_str(if pick(40) == 0 { " " } else { ":" });
            layout(out, pick);
        }
        spelled_loosely(out, depth + 1, pick);
        layout(out, pick);
        if item + 1 < items || pick(3) == 0 {
            out.push_str(if pick(40) == 0 { " " } else { "," });
        }
    }
    layout(out, pick);
    match pick(60) {
        0 => {}
        1 => out.push_str("}]"),
        _ => out.push(if object { '}' } else { ']' }),
    }
}

/// The clean loop repairs in passing and its repairs are listed afterwards: recovery, which lists each
/// as it meets it, tells the same.
#[test]
fn a_report_lists_what_was_repaired_in_passing() {
    let report = |max_diagnostics| AzaJsonParser {
        diagnostics: AzaJsonDiagnosticsMode::On,
        max_diagnostics,
        ..AzaJsonParser::default()
    };
    let mut state = 7_u64;
    let mut pick = |below: usize| {
        state = state
            .wrapping_mul(6_364_136_223_846_793_005)
            .wrapping_add(1_442_695_040_888_963_407);
        (state >> 33) as usize % below
    };
    let mut repaired = 0;
    for round in 0..20_000 {
        let mut text = String::new();
        for _ in 0..=pick(8) / 7 {
            spelled_loosely(&mut text, 0, &mut pick);
        }
        let parser = report(if round % 5 == 0 { 3 } else { 1000 });
        let whole = || format!("{:?}", parser.parse(&*text));
        let many = || format!("{:?}", parser.parse_many(&*text).collect::<Vec<_>>());
        repaired += usize::from(whole().contains("Switchable"));
        assert_eq!(whole(), slowly(whole), "{text}");
        assert_eq!(many(), slowly(many), "{text}");
    }
    assert!(repaired > 10_000, "{repaired}");
}

/// A value that grows between views repairs in passing too: each item is spelled loosely beside its
/// plain spelling, and wherever the text is split the views agree and the last one shows them all.
#[test]
fn a_view_of_loose_spelling_shows_what_was_repaired_in_passing() {
    const ITEMS: [(&str, &str); 14] = [
        ("{a: 1, 'b': 'x y',}", r#"{"a":1,"b":"x y"}"#),
        (
            "{'it\\'s': True, \"c\": [None, False,],}",
            r#"{"it's":true,"c":[null,false]}"#,
        ),
        ("[/* one, two } */ 1, // three\n 'four']", r#"[1,"four"]"#),
        (
            "{\"k\": /* why */ \"some words, and more\"}",
            r#"{"k":"some words, and more"}"#,
        ),
        ("{// first\n\"k\" /* a */ : // b\n 'v'}", r#"{"k":"v"}"#),
        ("{\"k\": /**/ /* b */ 'q\\n\\u00e9'}", r#"{"k":"q\né"}"#),
        ("'two\nlines'", r#""two\nlines""#),
        ("\"\\ud83d\\ude00\"", "\"\u{1F600}\""),
        ("-2.5e3", "-2.5e3"),
        ("'say \"hi\"'", r#""say \"hi\"""#),
        (
            "{d_1: {$h: [], 'e f': {}}}",
            r#"{"d_1":{"$h":[],"e f":{}}}"#,
        ),
        ("[[1, 2,], [3, 4], /* end */]", "[[1,2],[3,4]]"),
        ("\"plain\"", r#""plain""#),
        ("None", "null"),
    ];
    let mut state = 11_u64;
    let mut pick = |below: usize| {
        state = state
            .wrapping_mul(6_364_136_223_846_793_005)
            .wrapping_add(1_442_695_040_888_963_407);
        (state >> 33) as usize % below
    };
    type Views = crate::AzaJsonStreamParser<crate::AzaJsonViewed<crate::AzaJsonValues>>;
    let shown = |stream: &mut Views| {
        let view = stream.view().expect("a view");
        view.map(|view| crate::to_string(&view.value).expect("JSON"))
    };
    for _ in 0..3_000 {
        let (mut text, mut plain) = (String::from("["), String::from("["));
        while text.len() < 400 {
            let (loose, spelled) = ITEMS[pick(ITEMS.len())];
            let layout = ["", " ", "\n  ", " /* c */ ", " // d\n"][pick(5)];
            text.extend([loose, layout, ",", layout]);
            plain.extend([spelled, ","]);
        }
        let whole = text.len();
        plain.replace_range(plain.len() - 1.., "]");
        let size = 50 + pick(150);
        let viewed = || crate::AzaJsonStreamParser::new(AzaJsonParser::default()).viewed();
        let (mut passing, mut singly) = (viewed(), viewed());
        for from in (0..whole).step_by(size) {
            let new = &text.as_bytes()[from..whole.min(from + size)];
            passing.feed(new).for_each(drop);
            for few in new.chunks(5) {
                singly.feed(few).for_each(drop);
                shown(&mut singly);
            }
            let (passing, singly) = (shown(&mut passing), shown(&mut singly));
            assert_eq!(passing, singly, "{text} by {size} from {from}");
        }
        assert_eq!(
            shown(&mut passing).as_ref(),
            Some(&plain),
            "{text} by {size}"
        );
    }
}
