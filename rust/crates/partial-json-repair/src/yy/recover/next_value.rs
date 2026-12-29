//! Whether a value stands next in the text, past layout and comments.

use crate::chars::{is_ws, unit};

/// A refused spelling still identifies a record. Applying policy here loses
/// both the refusal and the next markless value in a stream like NaN followed by {}.
pub(crate) fn literal_words() -> impl Iterator<Item = &'static [u8]> {
    [
        b"true".as_slice(),
        b"false",
        b"null",
        b"NaN",
        b"Infinity",
        b"-Infinity",
        b"undefined",
    ]
    .into_iter()
}

/// Whether a value begins at `at`, read past whitespace and comments (MongoDB shell output puts
/// them between a list's comma and its next value): `Some(true)` a value, `Some(false)` none,
/// `None` while the unit that decides has not arrived (`ended` settles that as none). `get`
/// reads one unit, `None` past the input. The one verdict for a root list's next item.
pub(crate) fn value_starts(
    get: impl Fn(usize) -> Option<u32>,
    mut at: usize,
    ended: bool,
    literals: impl Iterator<Item = &'static [u8]>,
) -> Option<bool> {
    let undecided = if ended { Some(false) } else { None };
    loop {
        while get(at).is_some_and(is_ws) {
            at += 1;
        }
        if get(at) != Some(unit::SLASH) {
            break;
        }
        let comment_end = match get(at + 1) {
            Some(unit::SLASH) => (at + 2..)
                .take_while(|&i| get(i).is_some())
                .find(|&i| matches!(get(i), Some(unit::LF | unit::CR))),
            Some(unit::STAR) => (at + 2..)
                .take_while(|&i| get(i).is_some())
                .find(|&i| get(i) == Some(unit::STAR) && get(i + 1) == Some(unit::SLASH))
                .map(|i| i + 2),
            None => return undecided,
            Some(_) => return Some(false),
        };
        match comment_end {
            Some(next) => at = next,
            None => return undecided,
        }
    }
    let Some(c) = get(at) else {
        return undecided;
    };
    if matches!(
        c,
        unit::OPEN_BRACKET | unit::OPEN_BRACE | unit::QUOTE | 0x30..=0x39
    ) {
        return Some(true);
    }
    if c == unit::MINUS {
        match get(at + 1) {
            None => return undecided,
            Some(0x30..=0x39) => return Some(true),
            Some(_) => {}
        }
    }
    // Each literal opens with its own character, so the first one that matches decides.
    for word in literals {
        if c != u32::from(word[0]) {
            continue;
        }
        for (i, &unit) in word.iter().enumerate() {
            match get(at + i) {
                None => return undecided,
                Some(u) if u != u32::from(unit) => return Some(false),
                Some(_) => {}
            }
        }
        return match get(at + word.len()) {
            None => ended.then_some(true),
            Some(after) => Some(
                is_ws(after)
                    || matches!(
                        after,
                        unit::SLASH
                            | unit::CLOSE_BRACKET
                            | unit::CLOSE_BRACE
                            | unit::COMMA
                            | unit::OPEN_BRACKET
                            | unit::OPEN_BRACE
                            | unit::QUOTE
                    )
                    || crate::chars::is_extra_whitespace(after),
            ),
        };
    }
    Some(false)
}
