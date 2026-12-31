//! A root that is one string: lent from the input where that spells it without escapes, else a document.

/// What a string root was read as.
#[derive(Debug)]
pub(crate) enum Converted<'a> {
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
