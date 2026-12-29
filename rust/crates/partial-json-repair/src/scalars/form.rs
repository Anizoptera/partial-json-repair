//! Value-start verdicts (row (d) of the recovery rules): what a value position holding a spelling
//! JSON lacks stands for; and the root-end verdict of row (f) (`early_brace`). One pure function per decision, over the code units from the value's
//! first unit plus whether the input `ended`, called by every reader so they cannot drift (`src/AGENTS.md` "One grammar decision").
//!
//! Each returns `None` while the input is cut before the deciding unit and has not ended: a slice
//! or chunk edge must never decide "no" (a reader would then read the spelling as a word and
//! deliver text it later cannot take back). Ported from TypeScript `scan.ts` `ellipsisAt` and
//! `wrapperCallAt`, whose answers the corpus records.
//!
//! A tuple needs no verdict here: `(` at a value position always opens one, and each reader closes
//! it on its own container stack at the matching `)`.

const SPACE: u32 = 0x20;
const TAB: u32 = 0x09;
const LF: u32 = 0x0a;
const CR: u32 = 0x0d;
const COMMA: u32 = 0x2c;
const COLON: u32 = 0x3a;
const DOT: u32 = 0x2e;
const HORIZONTAL_ELLIPSIS: u32 = 0x2026;
const OPEN_PAREN: u32 = 0x28;
const CLOSE_PAREN: u32 = 0x29;
const QUOTE: u32 = 0x22;
const APOSTROPHE: u32 = 0x27;
const BACKSLASH: u32 = 0x5c;

/// The units from the start of `bytes` (UTF-8 or WTF-8) as the verdicts read them: a leading `…`
/// (`E2 80 A6`) is its one scalar; every other byte is its own unit, which keeps the verdicts'
/// ASCII decisions exact without decoding the input. Every non-ASCII unit decides "no" in both
/// verdicts, so a later multibyte character needs no decoding either.
pub(crate) fn byte_units(bytes: &[u8]) -> impl Iterator<Item = u32> + Clone + '_ {
    let (lead, rest) = match bytes {
        [0xE2, 0x80, 0xA6, tail @ ..] => (Some(HORIZONTAL_ELLIPSIS), tail),
        _ => (None, bytes),
    };
    lead.into_iter().chain(rest.iter().map(|&b| u32::from(b)))
}

const fn identifier_unit(c: u32) -> bool {
    matches!(c, 0x61..=0x7a | 0x41..=0x5a | 0x30..=0x39 | 0x5f | 0x24 | DOT)
}

/// The length of a wrapper call's prefix at the value position `rest` starts at (`ObjectId(`,
/// `new Date( `) when the call holds exactly one string or number argument and then `)`: `Some(0)`
/// when it is no such call, `None` while the edge leaves it undecided. Names start with an
/// uppercase letter or follow `new`, which keeps the literals (`true`, `null`) off this path.
/// Database shells and JavaScript wrap a value in a call (`ObjectId("5f1")`, `NumberLong(5)`,
/// `new Date(1)`); read as a word it became `"ObjectId("` and turned the argument into invented
/// members. A call of several arguments or a lowercase call (`f(x)`) stays as written.
#[must_use]
pub(crate) fn wrapper_call(rest: impl Iterator<Item = u32> + Clone, ended: bool) -> Option<usize> {
    let more = if ended { Some(0) } else { None };
    let mut it = rest.peekable();
    let mut at = 0usize;
    // `new` then a space or tab: the name follows past the layout.
    {
        let mut probe = it.clone();
        let mut matched = 0;
        for want in [u32::from(b'n'), u32::from(b'e'), u32::from(b'w')] {
            match probe.next() {
                Some(c) if c == want => matched += 1,
                Some(_) => break,
                None => return more,
            }
        }
        if matched == 3 {
            match probe.next() {
                Some(SPACE | TAB) => {
                    at += 4;
                    for _ in 0..4 {
                        it.next();
                    }
                    loop {
                        match it.peek() {
                            Some(&(SPACE | TAB)) => {
                                it.next();
                                at += 1;
                            }
                            Some(_) => break,
                            None => return more,
                        }
                    }
                }
                None => return more,
                Some(_) => {}
            }
        }
    }
    match it.peek() {
        Some(&c) if (0x41..=0x5a).contains(&c) => {}
        Some(_) => return Some(0),
        None => return more,
    }
    loop {
        match it.peek() {
            Some(&c) if identifier_unit(c) => {
                it.next();
                at += 1;
            }
            Some(&OPEN_PAREN) => break,
            Some(_) => return Some(0),
            None => return more,
        }
    }
    it.next();
    at += 1;
    let skip_layout = |it: &mut core::iter::Peekable<_>, at: &mut usize| -> Option<()> {
        loop {
            match it.peek() {
                Some(&(SPACE | TAB)) => {
                    it.next();
                    *at += 1;
                }
                Some(_) => return Some(()),
                None => return None,
            }
        }
    };
    if skip_layout(&mut it, &mut at).is_none() {
        return more;
    }
    let prefix = at;
    match it.next() {
        Some(q @ (QUOTE | APOSTROPHE)) => loop {
            match it.next() {
                Some(BACKSLASH) => {
                    if it.next().is_none() {
                        return more;
                    }
                }
                Some(c) if c == q => break,
                Some(LF | CR) => return Some(0),
                Some(_) => {}
                None => return more,
            }
        },
        Some(c) if number_unit(c) => loop {
            match it.peek() {
                Some(&c) if number_unit(c) => {
                    it.next();
                }
                Some(_) => break,
                None => return more,
            }
        },
        Some(_) => return Some(0),
        None => return more,
    }
    if skip_layout(&mut it, &mut at).is_none() {
        return more;
    }
    Some(if it.peek() == Some(&CLOSE_PAREN) {
        prefix
    } else {
        0
    })
}

/// A unit of a wrapper call's number argument: digits, sign, dot, separator, hex digits and `x`.
const fn number_unit(c: u32) -> bool {
    matches!(c, 0x30..=0x39 | 0x2d | 0x2b | DOT | 0x5f) || matches!(c | 0x20, 0x61..=0x66 | 0x78)
}

/// Row (keyless): whether an opener where an object's key belongs is a member written without its
/// key (`{"a":1, [2], "b":3}`, `{"x":1 {"y":2} "z":3}`), from the units `before` it, nearest first.
/// Only on the previous token's line: past a line break it starts the next record (JSONL), so the
/// object closes. Units the window no longer holds count as a break (the close, as before this
/// rule). With no comma pending, a comma there went with a member a key policy dropped
/// (`{"__proto__":[] , {"a":1}}`): nothing kept precedes the opener, so the object closes, as
/// TypeScript's `commaAt` is gone there (`keylessFrom`, `keylessAfterValue`).
#[must_use]
pub(crate) fn keyless_line(mut before: impl Iterator<Item = u32>, comma_pending: bool) -> bool {
    loop {
        match before.next() {
            Some(SPACE | TAB) => {}
            Some(LF | CR) | None => return false,
            Some(COMMA) if !comma_pending => return false,
            Some(_) => return true,
        }
    }
}

/// Row (root-key): whether a colon follows a finished root past spaces and tabs only, from the
/// units `rest` after it (`"a": 1, "b": 2`: the root string is the first key of an object the
/// source never braced). `None` while the edge leaves it open, as `early_brace`.
#[must_use]
pub(crate) fn colon_follows(mut rest: impl Iterator<Item = u32>, ended: bool) -> Option<bool> {
    loop {
        match rest.next() {
            Some(SPACE | TAB) => {}
            Some(COLON) => return Some(true),
            Some(_) => return Some(false),
            None => return if ended { Some(false) } else { None },
        }
    }
}

/// Row (f-brace): whether a root object's `}` came early, from the units `rest` after it: a
/// touching `,`, past layout a key (quoted, or a bare word of letters, digits, `_` or
/// `$`) and past spaces and tabs its `:`. `{"a":1}, "b": 2}` keeps `"b"` as the object's own
/// member; read as a list, `"b"` became an item and `2` was lost (TypeScript `keyColonAt` after
/// the list comma). `None` while the edge leaves it open: a "no" there would deliver the root, and a
/// delivered root cannot take the member back.
#[must_use]
pub(crate) fn early_brace(mut rest: impl Iterator<Item = u32>, ended: bool) -> Option<bool> {
    let more = if ended { Some(false) } else { None };
    // The comma must touch the `}`, as a root list's must: whitespace after a root settles it at
    // once, so a root followed by a space is delivered without waiting.
    let mut c = rest.next();
    match c {
        Some(COMMA) => {}
        None => return more,
        Some(_) => return Some(false),
    }
    c = rest.next();
    while matches!(c, Some(SPACE | TAB | LF | CR)) {
        c = rest.next();
    }
    match c {
        None => return more,
        Some(q @ (QUOTE | APOSTROPHE)) => loop {
            match rest.next() {
                None => return more,
                Some(BACKSLASH) => {
                    if rest.next().is_none() {
                        return more;
                    }
                }
                // A key never spans a line: the quote opened prose, not a member.
                Some(LF | CR) => return Some(false),
                Some(u) if u == q => {
                    c = rest.next();
                    break;
                }
                Some(_) => {}
            }
        },
        // A bare key ends at `.`: `a.b:` names no member.
        Some(u) if identifier_unit(u) && u != DOT => {
            c = rest.next();
            while c.is_some_and(|u| identifier_unit(u) && u != DOT) {
                c = rest.next();
            }
        }
        Some(_) => return Some(false),
    }
    while matches!(c, Some(SPACE | TAB)) {
        c = rest.next();
    }
    match c {
        None => more,
        Some(u) => Some(u == COLON),
    }
}

/// What a root position holds when a reasoning block (`<think>` or `<thinking>`, any case) may
/// open there. Reasoning models draft JSON inside the block before the answer; read as the root,
/// the draft was a wrong value that looks right (`<think>{"a":0}</think>{"a":1}` gave `{"a":0}`).
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub(crate) enum Think {
    /// No block opens here.
    No,
    /// Undecided until more input arrives; `scanned` is where the closer search resumes, so a
    /// long streamed block is searched once, never per feed.
    Wait { scanned: usize },
    /// The answer starts at this offset (past the closer and its layout). Not a repair: the root
    /// there stands alone, as at the start of a document.
    Skip(usize),
    /// The block holds the whole reply (no closer, or nothing after it): read from this offset,
    /// the end of the opening tag, as ordinary text.
    Inside(usize),
}

/// The block verdict at `at`, a root position. `get` reads one unit (a byte, or a UTF-16 unit:
/// the tags are ASCII, so either storage answers the same), `None` past the input held so far.
/// `scanned`: the previous `Wait`'s offset, else `at`. `ended`: no more input follows. The closer
/// is matched in the case the opening tag was written in (`<THINKING>` closes with `</THINKING>`),
/// as TypeScript's `candidate-reader.ts` `readThink` does.
pub(crate) fn think_block(
    get: impl Fn(usize) -> Option<u32>,
    at: usize,
    scanned: usize,
    ended: bool,
) -> Think {
    const TAGS: [&[u8]; 2] = [b"<thinking>", b"<think>"];
    let lower = |i: usize| {
        get(i).map(|u| {
            if (u32::from(b'A')..=u32::from(b'Z')).contains(&u) {
                u + 32
            } else {
                u
            }
        })
    };
    // The tag `tag` read from `at`: `Some(true)` matched, `Some(false)` no, `None` cut by the edge.
    let opens = |tag: &[u8]| {
        for (k, &want) in tag.iter().enumerate() {
            match lower(at + k) {
                Some(unit) if unit == u32::from(want) => {}
                Some(_) => return Some(false),
                None => return None,
            }
        }
        Some(true)
    };
    let mut cut = false;
    let Some(open) = TAGS.iter().find_map(|tag| match opens(tag) {
        Some(true) => Some(at + tag.len()),
        Some(false) => None,
        None => {
            cut = true;
            None
        }
    }) else {
        return if cut && !ended {
            Think::Wait { scanned: at }
        } else {
            Think::No
        };
    };
    // The closer is `</` plus the opening tag's name and `>` exactly as written.
    let name = at + 1..open;
    let closes = |from: usize| {
        get(from) == Some(u32::from(b'<'))
            && get(from + 1) == Some(u32::from(b'/'))
            && name
                .clone()
                .enumerate()
                .all(|(k, i)| get(from + 2 + k).is_some() && get(from + 2 + k) == get(i))
    };
    let mut from = scanned.max(open);
    let close = loop {
        match get(from) {
            None => {
                return if ended {
                    Think::Inside(open)
                } else {
                    Think::Wait { scanned: from }
                };
            }
            Some(_) if closes(from) => break from,
            // A closer cut by the edge: resume at its `<`.
            Some(_)
                if get(from) == Some(u32::from(b'<'))
                    && get(from + name.len() + 1).is_none()
                    && !ended =>
            {
                return Think::Wait { scanned: from };
            }
            Some(_) => from += 1,
        }
    };
    let mut after = close + 2 + name.len();
    loop {
        match get(after) {
            Some(u) if u < 0x80 && (u as u8).is_ascii_whitespace() => after += 1,
            Some(_) => return Think::Skip(after),
            None if ended => return Think::Inside(open),
            None => return Think::Wait { scanned: close },
        }
    }
}

#[cfg(test)]
mod tests {
    use super::{early_brace, wrapper_call};

    fn units(s: &str) -> impl Iterator<Item = u32> + Clone + '_ {
        s.chars().map(u32::from)
    }

    #[test]
    fn a_wrapper_call_unwraps_one_string_or_number_argument() {
        assert_eq!(wrapper_call(units("ObjectId(\"507f\")"), false), Some(9));
        assert_eq!(wrapper_call(units("NumberLong(5)"), false), Some(11));
        assert_eq!(wrapper_call(units("new Date(1)"), false), Some(9));
        assert_eq!(wrapper_call(units("new Date(2020, 0, 1)"), false), Some(0));
        assert_eq!(wrapper_call(units("f(x)"), false), Some(0));
        assert_eq!(wrapper_call(units("null"), false), Some(0));
        // Cut anywhere before `)`: ask again.
        assert_eq!(wrapper_call(units("Object"), false), None);
        assert_eq!(wrapper_call(units("ne"), false), None);
        assert_eq!(wrapper_call(units("Date(\"x"), false), None);
        assert_eq!(wrapper_call(units("Date(1"), true), Some(0));
    }

    #[test]
    fn a_root_brace_came_early_when_a_key_and_colon_follow_its_comma() {
        assert_eq!(early_brace(units(", \"b\": 2}"), false), Some(true));
        assert_eq!(early_brace(units(",\n  b : 2"), false), Some(true));
        // A space after the root settles it: no wait, no reopen.
        assert_eq!(early_brace(units(" , \"b\": 2"), false), Some(false));
        assert_eq!(early_brace(units(" "), false), Some(false));
        assert_eq!(early_brace(units(", {\"b\":2}"), false), Some(false));
        assert_eq!(early_brace(units(", \"b\", 2"), false), Some(false));
        assert_eq!(early_brace(units(", a.b: 1"), false), Some(false));
        assert_eq!(early_brace(units("\n{\"b\":1}"), false), Some(false));
        // Cut before the colon: ask again, never "no".
        assert_eq!(early_brace(units(", \"b"), false), None);
        assert_eq!(early_brace(units(", b "), false), None);
        assert_eq!(early_brace(units(""), false), None);
        assert_eq!(early_brace(units(", \"b\""), true), Some(false));
    }
}
