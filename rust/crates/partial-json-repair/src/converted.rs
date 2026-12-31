//! A whole parse with every number converted as it is read, for callers that go on to use the
//! numbers. A string root without escapes is borrowed from the input; every other root is a yy
//! document.

/// What [`parse_converted`] read.
#[derive(Debug)]
pub enum Converted<'a> {
    /// The root is a string the input spells without escapes.
    Text(&'a str),
    /// Any other root.
    Document(crate::yy::Doc),
}

/// The text of an `input` that is one string, spelled as it reads and all ASCII, before white space at most;
/// or how far one that starts as a string is so.
#[cfg(feature = "serde")]
#[inline(always)]
pub(crate) fn lone_text(input: &[u8]) -> Option<Result<&str, usize>> {
    // The first byte alone sends nearly every other input away.
    let [b'"', rest @ ..] = input else {
        return None;
    };
    let run = partial_json_repair_kernels::ascii_run(rest);
    match &rest[run.len()..] {
        [b'"', behind @ ..] => behind.trim_ascii_start().is_empty().then_some(Ok(run)),
        _ => Some(Err(1 + run.len())),
    }
}

/// Lend plain text. The first backslash hands the rest to the document decoder.
pub(crate) fn string_root<'a>(token: &'a [u8], known: Option<&'a str>) -> Option<Converted<'a>> {
    let [b'"', .., b'"'] = token else {
        return None;
    };
    let run = partial_json_repair_kernels::ascii_run(&token[1..]);
    if run.len() == token.len() - 2 {
        return Some(Converted::Text(run));
    }
    let mut stop = 1 + run.len();
    // Only an apostrophe or a character beyond ASCII ends the run and not the text.
    if matches!(token[stop], b'\'' | 0x80..) {
        stop = crate::yy::recover::plain_to(token, stop);
    }
    let text = known.or_else(|| partial_json_repair_kernels::utf8_text(token))?;
    if stop == token.len() - 1 {
        return text.get(1..stop).map(Converted::Text);
    }
    crate::yy::escaped_root(text, stop).map(Converted::Document)
}

/// Parses strict JSON with its numbers converted: an integer that fits 64 bits stays one, any other
/// number is the nearest double. `None` when `input` is no JSON.
#[must_use]
pub fn parse_converted(input: &[u8]) -> Option<Converted<'_>> {
    let token = input.trim_ascii_start();
    if token.first() == Some(&b'"')
        && let Some(root) = string_root(token.trim_ascii_end(), None)
    {
        return Some(root);
    }
    crate::yy::parse_converted(input, usize::MAX).map(Converted::Document)
}

#[cfg(test)]
mod tests {
    use super::{Converted, parse_converted};
    use crate::yy::{Doc, Kind};
    use alloc::string::String;

    fn value(doc: &Doc, at: usize) -> serde_json::Value {
        match doc.kind(at) {
            Kind::Null => serde_json::Value::Null,
            Kind::False => false.into(),
            Kind::True => true.into(),
            Kind::Uint => doc.number_bits(at).into(),
            Kind::Int => (doc.number_bits(at) as i64).into(),
            Kind::Float => f64::from_bits(doc.number_bits(at)).into(),
            Kind::Str => doc.text(at).unwrap().into(),
            Kind::Number | Kind::NonJson => unreachable!("converted"),
            Kind::Array => {
                let mut child = at + 1;
                (0..doc.len(at))
                    .map(|_| {
                        let item = value(doc, child);
                        child = doc.next(child);
                        item
                    })
                    .collect()
            }
            Kind::Object => {
                let mut key = at + 1;
                (0..doc.len(at))
                    .map(|_| {
                        let pair = (String::from(doc.text(key).unwrap()), value(doc, key + 1));
                        key = doc.next(key + 1);
                        pair
                    })
                    .collect::<serde_json::Map<_, _>>()
                    .into()
            }
        }
    }

    #[test]
    fn numbers_convert_as_serde_json_reads_them() {
        for text in [
            "12",
            "-1.5e3",
            "true",
            "null",
            "\n 7 ",
            r#" "esc\né" "#,
            r#"[0,-0,1,-1,18446744073709551615,-9223372036854775808,1.5,-2.25e-3,1e300,0.1]"#,
            r#"{"a":[1,{"b":-7}],"c":3.141592653589793,"d":"x","e":null,"f":true}"#,
            r#"[[1,2],[3.5,4e2],[]]"#,
        ] {
            let Some(Converted::Document(doc)) = parse_converted(text.as_bytes()) else {
                panic!("{text}: no document");
            };
            let want: serde_json::Value = serde_json::from_str(text).unwrap();
            assert_eq!(value(&doc, Doc::ROOT), want, "{text}");
        }
    }

    #[test]
    fn a_plain_string_root_is_the_input_s_own_text() {
        for (text, want) in [
            (r#""plain""#, "plain"),
            (" \"wide é 日本 it's\" ", "wide é 日本 it's"),
        ] {
            match parse_converted(text.as_bytes()) {
                Some(Converted::Text(got)) => assert_eq!(got, want),
                Some(Converted::Document(_)) => panic!("{text}: copied a plain string"),
                None => panic!("{text}: refused"),
            }
        }
    }

    #[test]
    fn what_is_no_json_is_refused() {
        for text in [
            "\"open", "1 2", "[1,", "\"a\" x", "[01]", "[1x]", "[-]", "[1.]", "",
        ] {
            assert!(parse_converted(text.as_bytes()).is_none(), "{text:?}");
        }
    }
}
