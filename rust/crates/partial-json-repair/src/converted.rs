//! A root that is one string: lent from the input where that spells it without escapes, else a document.

/// What a string root was read as.
#[derive(Debug)]
pub(crate) enum Converted<'a> {
    /// The root is a string the input spells without escapes.
    Text(&'a str),
    /// Any other root.
    Document(crate::yy::DocHandle),
}

/// The text of an `input` that is one string, spelled as it reads and all ASCII, before white space at most;
/// or how far one that starts as a string is so.
#[inline(always)]
pub(crate) fn lone_text(input: &[u8]) -> Option<Result<&str, usize>> {
    // The first byte alone sends nearly every other input away.
    let [b'"', rest @ ..] = input else {
        return None;
    };
    let run = partial_json_repair_kernels::ascii_run(rest);
    match &rest[run.len()..] {
        [b'"', behind @ ..] => rest_is_space(behind).then_some(Ok(run)),
        _ => Some(Err(1 + run.len())),
    }
}

/// Whether nothing but white space of JSON is left. What Rust calls ASCII white space has one more kind, a form
/// feed, which a typed read has to refuse.
#[inline(always)]
fn rest_is_space(text: &[u8]) -> bool {
    text.iter()
        .all(|&byte| crate::chars::is_ws(u32::from(byte)))
}

/// The text of an `input` that [`lone_text`] found to be a string and plain ASCII up to `stop`: lent as well where
/// it goes on without an escape, in any script. Else how far it does. `utf8`: it is known to be UTF-8.
///
/// A reader that writes needs its own copy of the input. This one writes nothing, and the copy and what goes
/// with it took a text of 261 bytes in several scripts a fifth more instructions.
#[inline(always)]
pub(crate) fn lone_text_from(input: &[u8], stop: usize, utf8: bool) -> Result<&str, usize> {
    let end = match input.get(stop) {
        // Only an apostrophe or a character beyond ASCII ends the run and not the text.
        Some(b'\'' | 0x80..) => crate::yy::recover::plain_to(input, stop),
        _ => stop,
    };
    let [b'"', behind @ ..] = &input[end..] else {
        return Err(end);
    };
    let text = &input[1..end];
    if !rest_is_space(behind) {
        return Err(end);
    }
    if utf8 {
        // SAFETY: the input is UTF-8, and two quotes bound the text.
        #[allow(unsafe_code)]
        return Ok(unsafe { core::str::from_utf8_unchecked(text) });
    }
    partial_json_repair_kernels::utf8_text(text).ok_or(end)
}

/// Lend plain text. The first backslash hands the rest to the document decoder. `plain`: how far `token` is known
/// to be as [`lone_text`] tells it.
// This and the function that calls it stand in `parse` itself: as calls, which the compiler makes them once they
// serve a picked value too, they cost a short plain string a tenth.
#[inline(always)]
pub(crate) fn string_root<'a>(
    token: &'a [u8],
    known: Option<&'a str>,
    plain: Option<usize>,
) -> Option<Converted<'a>> {
    let [b'"', .., b'"'] = token else {
        return None;
    };
    let stop = match plain {
        Some(stop) => stop,
        None => {
            let run = partial_json_repair_kernels::ascii_run(&token[1..]);
            if run.len() == token.len() - 2 {
                return Some(Converted::Text(run));
            }
            1 + run.len()
        }
    };
    match lone_text_from(token, stop, known.is_some()) {
        Ok(text) => Some(Converted::Text(text)),
        Err(stop) => {
            let text = known.or_else(|| partial_json_repair_kernels::utf8_text(token))?;
            crate::yy::escaped_root(text, stop).map(Converted::Document)
        }
    }
}
