//! A text its caller gave away: the document of one that was copied, or the text as it was.

use super::{parse_given, parse_known};
use alloc::{format, string::String, vec::Vec};

/// Whether the document took `text`.
fn is_taken(text: &str) -> bool {
    let copied = parse_known(text.as_bytes(), 64, true, true, true, false, &mut None);
    match parse_given(String::from(text), 64, true, false) {
        Ok(doc) => {
            let copied = copied.unwrap();
            let told = |doc: &super::Doc| {
                let value = |at| match doc.kind(at) {
                    super::Kind::Str | super::Kind::Number => doc.bytes(at).to_vec(),
                    kind => format!("{kind:?} {} {}", doc.len(at), doc.next(at)).into_bytes(),
                };
                (0..doc.values()).map(value).collect::<Vec<_>>()
            };
            assert_eq!(told(&doc), told(&copied), "{text}");
            true
        }
        Err(as_it_was) => {
            assert!(copied.is_none_or(|doc| !doc.holds_members(0)), "{text}");
            assert_eq!(as_it_was, text);
            false
        }
    }
}

#[test]
fn a_text_cut_or_damaged_anywhere_comes_back_as_it_was() {
    // Long enough that its escapes are taken out by blocks.
    let long = r#"é\n\"\\ \ud83d\ude00 \ud800, some plain text beside them"#.repeat(20);
    let text = format!(r#" {{"a\\":["\"","\\",{{"\u0041":-1.5e3}},],"b":"x","{long}":"{long}"}} "#);
    assert!(is_taken(&text));
    // Miri would take hours over every place.
    let step = if cfg!(miri) { 211 } else { 1 };
    for (at, _) in text.char_indices().skip(1).step_by(step) {
        let (before, behind) = text.split_at(at);
        assert_eq!(is_taken(before), before.trim_end() == text.trim_end());
        is_taken(&format!("{before}}}{behind}"));
        is_taken(&format!("{before}\\{behind}"));
    }
    for text in ["", " ", "1", "\"a\\n\"", "[1]]", "[\"\\n\"] x"] {
        assert!(!is_taken(text));
    }
}
