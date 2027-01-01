//! Lists of strings have a loop of their own in each reader, which looks for the end of a string in another way
//! than anything else does. Every list here is written from the strings it has to give.

use partial_json_repair::{
    AzaJson, AzaJsonInput, AzaJsonParser, AzaJsonPassingValue as Value, AzaJsonText, from_slice,
    gather, parse, to_string,
};

/// What may end the plain text a string begins with, as a caller gets it and as JSON spells it.
const ENDS: [(&str, &str); 7] = [
    ("", ""),
    ("\"", "\\\""),
    ("\\", "\\\\"),
    ("é", "é"),
    ("\u{7f}~", "\u{7f}~"),
    ("\n", "\\n"),
    ("!#[]{},:", "!#[]{},:"),
];

/// Strings with their spelling: plain text of every length around both words the search reads, and each end.
fn strings() -> Vec<(String, String)> {
    let plain = "abcdefghijklmnopqrstuvwxyz0123456789 _-.";
    let mut all = Vec::new();
    for len in 0..=plain.len() {
        for (text, spelled) in ENDS {
            let (head, tail) = (&plain[..len], &plain[..len % 5]);
            all.push((
                format!("{head}{text}{tail}"),
                format!("{head}{spelled}{tail}"),
            ));
        }
    }
    all
}

/// A list of `items` with what may stand between two of them, and behind the last one a few other values.
fn written(items: &[(String, String)], between: &str, behind: &str) -> String {
    let quoted = items.iter().map(|(_, spelled)| format!("\"{spelled}\""));
    format!("[{}{behind}]", quoted.collect::<Vec<_>>().join(between))
}

fn handed<'a>(text: impl Into<AzaJsonInput<'a>>) -> Vec<(usize, String)> {
    let each = |all: &mut Vec<(usize, String)>, met: partial_json_repair::AzaJsonPassing<'_>| {
        assert!(met.key.is_none(), "an item has no name");
        if let Value::String(AzaJsonText::Text(text)) = met.value {
            all.push((met.depth, text.to_owned()));
        }
    };
    gather(text, Vec::new, each).expect("a list").value
}

#[test]
fn a_list_of_strings_gives_every_string_it_was_written_from() {
    let strings = strings();
    for between in [",", ", ", ",\n    ", " , "] {
        for behind in ["", ",7", ",{\"k\":\"v\"}", ",[\"v\"]", ",null,\"last\""] {
            let text = written(&strings, between, behind);
            let read = parse(text.as_str()).expect("clean JSON").value;
            let root = read.root();
            let AzaJson::Array(items) = root else {
                panic!("a list");
            };
            let extra = behind.matches(',').count();
            assert_eq!(items.len(), strings.len() + extra, "{between:?} {behind:?}");
            for (item, (wanted, _)) in items.iter().zip(&strings) {
                assert_eq!(item.text(), Some(wanted.as_str()), "{between:?} {behind:?}");
            }
            let again = to_string(&root).expect("a document");
            assert_eq!(again, written(&strings, ",", behind));
            if !behind.contains('{') {
                let got = handed(text.as_str());
                let first: Vec<&str> = got.iter().map(|(_, text)| text.as_str()).collect();
                let wanted: Vec<&str> = strings.iter().map(|(text, _)| text.as_str()).collect();
                assert_eq!(first[..wanted.len()], wanted, "{between:?} {behind:?}");
                assert!(got[..wanted.len()].iter().all(|&(depth, _)| depth == 1));
            }
        }
        let text = written(&strings, between, "");
        let typed: Vec<String> = from_slice(text.as_bytes()).expect("a list of strings");
        assert!(typed.iter().eq(strings.iter().map(|(text, _)| text)));
        // Passed unread, a list still ends where it ends.
        let record = format!("{{\"passed\":{text},\"wanted\":5}}");
        #[derive(serde::Deserialize)]
        struct Wanted {
            wanted: u8,
        }
        let wanted: Wanted = from_slice(record.as_bytes()).expect("a record");
        assert_eq!(wanted.wanted, 5);
    }
}

#[test]
fn a_damaged_list_of_strings_keeps_what_stands_before_the_damage() {
    let strict = AzaJsonParser::strict();
    for len in 0..=40 {
        let word = "w".repeat(len);
        for count in [1, 2, 3, 9] {
            let whole = vec![word.as_str(); count].join("\",\"");
            let list = |text: &str| -> Vec<String> {
                let read = AzaJsonParser::default().parse(text).expect("recovered");
                let root = read.value.root();
                let AzaJson::Array(items) = root else {
                    panic!("a list");
                };
                let texts = items.iter();
                texts
                    .map(|item| item.text().expect("a string").to_owned())
                    .collect()
            };
            let mut wanted = vec![word.clone(); count];
            // The closers are missing, and a comma stands behind the last item.
            assert_eq!(list(&format!("[\"{whole}\"")), wanted);
            assert_eq!(list(&format!("[\"{whole}\",]")), wanted);
            // The last string is cut off.
            wanted.push("cut".to_owned());
            assert_eq!(list(&format!("[\"{whole}\",\"cut")), wanted);
            for damaged in [
                format!("[\"{whole}\",\"cut"),
                format!("[\"{whole}\",]"),
                format!("[\"{whole}\",\"a\u{1}b\"]"),
            ] {
                assert!(strict.parse(damaged.as_str()).is_err(), "{damaged:?}");
                let handed = strict.gather(damaged.as_str(), || (), |(), _| ());
                assert!(handed.is_err(), "{damaged:?}");
            }
        }
    }
}

#[test]
fn a_malformed_byte_in_a_list_of_strings_is_replaced_wherever_it_stands() {
    // Behind one string, and far enough into the list for its own loop.
    for (len, before) in (0..=40).flat_map(|len| [(len, 1), (len, 6)]) {
        let word = "w".repeat(len);
        let mut bytes = format!("[{}\"{word}", "\"ok\",".repeat(before)).into_bytes();
        bytes.push(0xFF);
        bytes.extend_from_slice(b"\",\"ok\"]");
        let mut wanted = vec!["ok".to_owned(); before];
        wanted.extend([format!("{word}?"), "ok".to_owned()]);
        let read = parse(bytes.as_slice()).expect("recovered").value;
        let AzaJson::Array(items) = read.root() else {
            panic!("a list");
        };
        let texts = items.iter();
        let got: Vec<_> = texts
            .map(|item| item.text().expect("a string").to_owned())
            .collect();
        assert_eq!(got, wanted);
        assert!(
            handed(bytes.as_slice())
                .into_iter()
                .map(|(_, text)| text)
                .eq(wanted)
        );
    }
}
