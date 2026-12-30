//! Character classification for recovery: code-unit names, lookup tables and the state tags.
//!
//! Pure data with no scan state, kept apart from recovery because it is a different job —
//! deciding what class a unit belongs to, rather than what to do about it.
//!
//! Every shape here is measured rather than chosen (`bench/primitives.bench.ts`, table in
//! `bench/AGENTS.md`): a byte-table lookup beats a regex test per character by 10.3x and a `match` by
//! 1.5x, and the tables are 128 entries because nothing above 0x7f is JSON whitespace or an escape,
//! so the bounds test doubles as the non-ASCII fast path.

/// Code units the grammar branches on. Named because a bare `0x7b` in a condition is unreadable.
pub mod unit {
    /// Horizontal tab.
    pub const TAB: u32 = 0x09;
    /// Line feed.
    pub const LF: u32 = 0x0a;
    /// Carriage return.
    pub const CR: u32 = 0x0d;
    /// Space.
    pub const SPACE: u32 = 0x20;
    /// `"`.
    pub const QUOTE: u32 = 0x22;
    /// `*`.
    pub const STAR: u32 = 0x2a;
    /// `+`.
    pub const PLUS: u32 = 0x2b;
    /// `,`.
    pub const COMMA: u32 = 0x2c;
    /// `-`.
    pub const MINUS: u32 = 0x2d;
    /// `.`.
    pub const DOT: u32 = 0x2e;
    /// `/`.
    pub const SLASH: u32 = 0x2f;
    /// `0`.
    pub const ZERO: u32 = 0x30;
    /// `9`.
    pub const NINE: u32 = 0x39;
    /// `:`.
    pub const COLON: u32 = 0x3a;
    /// `A`.
    pub const UPPER_A: u32 = 0x41;
    /// `E`.
    pub const UPPER_E: u32 = 0x45;
    /// `F`.
    pub const UPPER_F: u32 = 0x46;
    /// `Z`.
    pub const UPPER_Z: u32 = 0x5a;
    /// `[`.
    pub const OPEN_BRACKET: u32 = 0x5b;
    /// `]`.
    pub const CLOSE_BRACKET: u32 = 0x5d;
    /// `_`.
    pub const UNDERSCORE: u32 = 0x5f;
    /// `a`.
    pub const LOWER_A: u32 = 0x61;
    /// `b`.
    pub const LOWER_B: u32 = 0x62;
    /// `e`.
    pub const LOWER_E: u32 = 0x65;
    /// `f`.
    pub const LOWER_F: u32 = 0x66;
    /// `o`.
    pub const LOWER_O: u32 = 0x6f;
    /// `x`.
    pub const LOWER_X: u32 = 0x78;
    /// `z`.
    pub const LOWER_Z: u32 = 0x7a;
    /// `{`.
    pub const OPEN_BRACE: u32 = 0x7b;
    /// `}`.
    pub const CLOSE_BRACE: u32 = 0x7d;
}

use unit::{
    CLOSE_BRACE, CLOSE_BRACKET, COLON, COMMA, CR, LF, LOWER_A, LOWER_F, LOWER_Z, MINUS, NINE,
    OPEN_BRACE, OPEN_BRACKET, PLUS, QUOTE, SLASH, SPACE, TAB, UNDERSCORE, UPPER_A, UPPER_F,
    UPPER_Z, ZERO,
};

/// Builds a 128-entry class table at compile time. `const` rather than a lazily built array so the
/// tables cost no initialisation and live in the binary's read-only data.
const fn table(members: &[u32]) -> [bool; 128] {
    let mut t = [false; 128];
    let mut i = 0;
    while i < members.len() {
        t[members[i] as usize] = true;
        i += 1;
    }
    t
}

/// JSON's whitespace is exactly these four; anything above 0x7f is not whitespace to this grammar.
const WS: [bool; 128] = table(&[SPACE, TAB, LF, CR]);

/// Characters that end a bare word wherever one is read: the structural delimiters, plus a line
/// break, which ends one even inside a value where an ordinary space does not.
///
/// A double quote ends one because `{a: b"c"}` is two tokens the source spelled separately. An
/// apostrophe does NOT: `don't` is one word, and splitting it would lose the rest of the value.
const WORD_END: [bool; 128] = table(&[
    LF,
    CR,
    COMMA,
    QUOTE,
    OPEN_BRACE,
    CLOSE_BRACE,
    OPEN_BRACKET,
    CLOSE_BRACKET,
]);

/// Characters that may legally FOLLOW a completed scalar token.
///
/// Anything else means the token was never a scalar of that kind: `1_000` is not the number 1 with
/// junk after it, it is one damaged token, and reading it as `1` hands back a number the source
/// never wrote while `_000` goes on to become an invented key that swallows the member after it.
/// A slash counts, so a comment straight after a number still ends it.
const SCALAR_END: [bool; 128] = {
    let mut t = [false; 128];
    let mut i = 0;
    while i < 128 {
        t[i] = WORD_END[i] || WS[i];
        i += 1;
    }
    t[COLON as usize] = true;
    t[SLASH as usize] = true;
    t
};

/// Whether this unit is JSON whitespace.
#[must_use]
pub fn is_ws(c: u32) -> bool {
    (c as usize) < 128 && WS[c as usize]
}

/// ECMAScript spacing outside JSON's four whitespace characters, matching the TypeScript reader.
#[must_use]
pub fn is_extra_whitespace(c: u32) -> bool {
    matches!(
        c,
        0x0b | 0x0c | 0xa0 | 0x1680 | 0x180e | 0x2000
            ..=0x200b | 0x2028 | 0x2029 | 0x202f | 0x205f | 0x2060 | 0x3000 | 0xfeff
    )
}

/// Width of a non-JSON whitespace character at the byte boundary; no whole-input decoding.
#[must_use]
pub fn extra_whitespace_len(input: &[u8]) -> usize {
    extra_whitespace_width(input).unwrap_or(0)
}

// Streaming needs to distinguish an incomplete scalar from a non-space.
// Keep the lead bytes here so both readers request exactly the same width.
#[inline]
pub(crate) fn extra_whitespace_width(input: &[u8]) -> Option<usize> {
    let width = match input.first()? {
        0x0b | 0x0c => return Some(1),
        0xc2 => 2,
        0xe1..=0xe3 | 0xef => 3,
        _ => return Some(0),
    };
    let space = partial_json_repair_kernels::utf8_text(input.get(..width)?)
        .and_then(|text| text.chars().next())
        .is_some_and(|c| is_extra_whitespace(u32::from(c)));
    Some(if space { width } else { 0 })
}

/// Whether this ASCII unit may follow a completed scalar. `None` — past the end of input — counts:
/// nothing following a token cannot contradict it. A non-ASCII follower ends a scalar only when it
/// decodes to whitespace, which only the input can tell (the caller's own test): `1é` and a byte
/// that decodes to `MALFORMED_BYTE` continue the token as a word, as in TypeScript.
#[must_use]
pub fn ends_scalar(c: Option<u32>) -> bool {
    match c {
        None => true,
        Some(c) => (c as usize) < 128 && (SCALAR_END[c as usize] || is_extra_whitespace(c)),
    }
}

/// The character a single-character escape stands for, or `None` when the escape is not one.
#[must_use]
pub fn escape(c: u32) -> Option<u32> {
    // Code units above a byte must never alias an ASCII escape.
    crate::escapes::simple_escape(u8::try_from(c).ok()?).map(|byte| u32::from(byte.get()))
}

/// What a JavaScript string escape JSON lacks reads as, judged at the unit after a backslash.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum ScriptEscape {
    /// Not one: the escape stays invalid and keeps its backslash.
    No,
    /// The input ends inside it before it is decided (a slice or chunk edge); ask again with more.
    Wait,
    /// It spans `units` units from the one after the backslash and stands for `unit`, or for
    /// nothing (`None`: a line continuation writes no character).
    Read { units: usize, unit: Option<u32> },
}

/// The one decision on JavaScript escapes (`\xHH`, `\v`, `\0` not before a digit, a backslash
/// before a line break), shared by every reader so they cannot drift (`src/AGENTS.md` "One grammar
/// decision"). `rest` starts at the unit after the backslash; `ended` says no more input follows.
/// `\01` is a legacy octal escape, not NUL before a digit, so it stays invalid. A missing unit
/// answers `Wait` unless the input ended, never `No`: a slice edge must not decide it.
#[must_use]
pub fn script_escape(mut rest: impl Iterator<Item = u32>, ended: bool) -> ScriptEscape {
    let wait = if ended {
        ScriptEscape::No
    } else {
        ScriptEscape::Wait
    };
    match rest.next() {
        Some(unit::LOWER_X) => {
            let (Some(high), Some(low)) = (rest.next(), rest.next()) else {
                return wait;
            };
            match (hex_value(high), hex_value(low)) {
                (Some(h), Some(l)) => ScriptEscape::Read {
                    units: 3,
                    unit: Some(h * 16 + l),
                },
                _ => ScriptEscape::No,
            }
        }
        Some(0x76) => ScriptEscape::Read {
            units: 1,
            unit: Some(0x0b),
        },
        Some(ZERO) => match rest.next() {
            Some(ZERO..=NINE) => ScriptEscape::No,
            None if !ended => ScriptEscape::Wait,
            _ => ScriptEscape::Read {
                units: 1,
                unit: Some(0),
            },
        },
        Some(LF) => ScriptEscape::Read {
            units: 1,
            unit: None,
        },
        Some(CR) => match rest.next() {
            Some(LF) => ScriptEscape::Read {
                units: 2,
                unit: None,
            },
            None if !ended => ScriptEscape::Wait,
            _ => ScriptEscape::Read {
                units: 1,
                unit: None,
            },
        },
        None => wait,
        _ => ScriptEscape::No,
    }
}

/// Value of a hex digit, or `None`. Range comparisons rather than a table: three branches, no
/// memory touched.
#[must_use]
pub fn hex_value(c: u32) -> Option<u32> {
    match c {
        ZERO..=NINE => Some(c - ZERO),
        LOWER_A..=LOWER_F => Some(c - LOWER_A + 10),
        UPPER_A..=UPPER_F => Some(c - UPPER_A + 10),
        _ => None,
    }
}

/// Value of a digit in any base up to 16, or 99 — which is below no radix, so it always stops a run.
#[must_use]
pub fn digit_value(c: u32) -> u32 {
    hex_value(c).unwrap_or(99)
}

/// Whether this unit belongs to a fenced block's info string (the ` ```json ` after the ticks).
///
/// The info string runs to end of line in Markdown, but a model writes ` ```js{"a":1} ` often
/// enough that consuming the rest of the line would swallow the value it was announcing. A language
/// name is a bare word, so the word is what gets consumed and the content starts where it stops.
#[must_use]
pub fn is_info_char(c: u32) -> bool {
    matches!(c, LOWER_A..=LOWER_Z | UPPER_A..=UPPER_Z | ZERO..=NINE)
        || matches!(c, MINUS | PLUS | UNDERSCORE)
}

#[cfg(test)]
std::thread_local! {
    pub(crate) static OPEN_BLOCK_SCANS: core::cell::Cell<usize> = const { core::cell::Cell::new(0) };
}

/// Where a comment opened by `/` and `kind` (`/` or `*`) ends, read from `from`, the byte after its
/// opener. The ONE decision every reader asks: a line comment ends before its line break, a block
/// comment after its `*/`.
pub(crate) fn comment_end(json: &[u8], kind: u8, from: usize) -> CommentEnd {
    let rest = json.get(from..).unwrap_or_default();
    if kind == b'/' {
        let mut at = 0;
        loop {
            at += partial_json_repair_kernels::string_stop(&rest[at..]);
            match rest.get(at) {
                Some(b'\n' | b'\r') => return CommentEnd::Closed(from + at),
                Some(_) => at += 1,
                None => return CommentEnd::Open(from.max(json.len())),
            }
        }
    }
    match partial_json_repair_kernels::find(rest, b"*/") {
        at if at < rest.len() => CommentEnd::Closed(from + at + 2),
        _ => {
            #[cfg(test)]
            OPEN_BLOCK_SCANS.set(OPEN_BLOCK_SCANS.get() + 1);
            CommentEnd::Open(from.max(json.len()))
        }
    }
}

/// A comment's end: `Closed` past its terminator (a line comment's is the break, left unread),
/// or `Open` at the end of the units read so far, the terminator not yet seen.
#[derive(Clone, Copy, PartialEq, Eq, Debug)]
pub(crate) enum CommentEnd {
    Closed(usize),
    Open(usize),
}

/// A comment that exists only where an object key belongs: `#` to the line's end, or
/// `<!-- … -->`. Models and config formats write them between members; read as a key, `# note`
/// became the member `"#": "note"`, one the input never spelled. Where a value belongs they stay
/// text (`#fff` is a colour, `<b>` markup), so callers ask only at a key position. Every reader
/// calls this one verdict.
pub(crate) enum KeyComment {
    /// No key comment opens at `at`.
    No,
    /// `<`, `<!` or `<!-` at the edge of the input held so far: undecided.
    Cut,
    /// A comment: where it ends, or where its unfinished body was read to.
    Comment(CommentEnd),
}

pub(crate) fn key_comment(get: impl Fn(usize) -> Option<u32>, at: usize) -> KeyComment {
    const LT: u32 = 0x3c;
    const HASH: u32 = 0x23;
    match get(at) {
        Some(HASH) => {
            let mut end = at + 1;
            loop {
                match get(end) {
                    // The break stays: it is layout, and it ends the comment.
                    Some(0x0a | 0x0d) => return KeyComment::Comment(CommentEnd::Closed(end)),
                    Some(_) => end += 1,
                    None => return KeyComment::Comment(CommentEnd::Open(end)),
                }
            }
        }
        Some(LT) => {
            for (k, want) in [0x21, 0x2d, 0x2d].into_iter().enumerate() {
                match get(at + 1 + k) {
                    Some(unit) if unit == want => {}
                    Some(_) => return KeyComment::No,
                    None => return KeyComment::Cut,
                }
            }
            let mut end = at + 4;
            loop {
                match (get(end), get(end + 1), get(end + 2)) {
                    (Some(0x2d), Some(0x2d), Some(0x3e)) => {
                        return KeyComment::Comment(CommentEnd::Closed(end + 3));
                    }
                    (None, ..) => return KeyComment::Comment(CommentEnd::Open(end)),
                    // `-` or `--` at the edge may begin the closer: resume on it.
                    (Some(0x2d), None, _) | (Some(0x2d), Some(0x2d), None) => {
                        return KeyComment::Comment(CommentEnd::Open(end));
                    }
                    _ => end += 1,
                }
            }
        }
        _ => KeyComment::No,
    }
}

/// How many of the bytes `text` begins with spell a character `safe_text` takes out (`docs/API.md`), or
/// half a surrogate pair, which it replaces; 0: neither.
#[cfg(feature = "safe-text")]
#[inline]
fn hidden_len(text: &[u8]) -> usize {
    match text {
        [0..=8 | 11..=12 | 14..=31 | 127, ..] => 1,
        [0xC2, 0x80..=0x9F | 0xAD, ..] => 2,
        [0xE2, 0x80, 0x8B..=0x8F | 0xAA..=0xAE, ..]
        | [0xE2, 0x81, 0xA0..=0xA4 | 0xA6..=0xA9, ..]
        | [0xEF, 0xBB, 0xBF, ..]
        | [0xED, 0xA0..=0xBF, _, ..] => 3,
        _ => 0,
    }
}

/// Whether WTF-8 `text` holds what `safe_text` changes.
#[cfg(feature = "safe-text")]
pub(crate) fn hides(text: &[u8]) -> bool {
    first_hidden(text).is_some()
}

/// Where the first of them stands. Nearly no text holds one, and then this is all the setting costs it.
#[cfg(feature = "safe-text")]
fn first_hidden(text: &[u8]) -> Option<usize> {
    let first = |text: &[u8], to: usize| (0..to).find(|&at| hidden_len(&text[at..]) > 0);
    let mut rest = text;
    // Each byte with the one behind it, which tells the lead bytes of plain text apart.
    while let Some((block, behind)) = rest.first_chunk::<64>().zip(rest.get(1..65)) {
        let suspect = block.iter().zip(behind).fold(0, |any, (&b, &next)| {
            let control = u8::from(b < 0x20) & u8::from(b != b'\t' && b != b'\n' && b != b'\r');
            let latin = u8::from(b == 0xC2) & u8::from(next < 0xA0 || next == 0xAD);
            let mark = u8::from(b == 0xE2) & u8::from(next == 0x80 || next == 0x81);
            let half = u8::from(b == 0xED) & u8::from(next >= 0xA0);
            any | control | latin | mark | half | u8::from(b == 0xEF) | u8::from(b == 0x7F)
        });
        if suspect != 0
            && let Some(at) = first(rest, 64)
        {
            return Some(text.len() - rest.len() + at);
        }
        rest = &rest[64..];
    }
    Some(text.len() - rest.len() + first(rest, rest.len())?)
}

/// Takes out of `text[from..to]` what `safe_text` takes out, and says where it ends now. No replacement is
/// longer than what it stands for.
#[cfg(feature = "safe-text")]
pub(crate) fn clean(text: &mut [u8], from: usize, to: usize) -> usize {
    if !hides(&text[from..to]) {
        return to;
    }
    let (mut at, mut end) = (from, from);
    while at < to {
        let len = hidden_len(&text[at..to]);
        if len == 0 {
            text[end] = text[at];
            (at, end) = (at + 1, end + 1);
            continue;
        }
        if let &[0xED, high @ 0xA0..=0xAF, a, 0xED, low @ 0xB0..=0xBF, b, ..] = &text[at..to] {
            // Halves that arrived apart are one character.
            let half =
                |second: u8, third: u8| u32::from(second & 0xF) << 6 | u32::from(third & 0x3F);
            let code = 0x1_0000 + (half(high, a) << 10) + half(low & 0xF, b);
            let joined = char::from_u32(code).unwrap_or(char::REPLACEMENT_CHARACTER);
            end += joined.encode_utf8(&mut text[end..]).len();
            at += 6;
            continue;
        }
        if text[at] == 0xED {
            text[end..end + 3].copy_from_slice("\u{FFFD}".as_bytes());
            end += 3;
        }
        at += len;
    }
    end
}

/// How many bytes of `source` begin with neither what [`hides`] finds nor an escape that may spell it.
#[cfg(feature = "safe-text")]
pub(crate) fn plain_to(source: &[u8]) -> usize {
    // Neither search runs far ahead of the other, so asking again behind each find stays linear.
    const PART: usize = 1 << 12;
    let mut at = 0;
    while at < source.len() {
        let end = source.len().min(at + PART);
        let stop = at + partial_json_repair_kernels::find(&source[at..end], b"\\");
        // A character that begins in front of the stop may end behind it.
        let part = &source[at..source.len().min(stop + 2)];
        if let Some(hidden) = first_hidden(part).filter(|&hidden| at + hidden < stop) {
            return at + hidden;
        }
        at = match source.get(stop + 1) {
            _ if stop == end => end,
            Some(b'"' | b'\\' | b'/' | b'n' | b'r' | b't') => stop + 2,
            _ => return stop,
        };
    }
    source.len()
}

/// Whether structure or layout stands on both sides of each string in `records`, each within one of
/// `quotes`, and nothing outside them `holds_text`, as a quote does. Where two strings lost a quote
/// each, the text between them counts as one and hides the brackets in it. The last one may be open.
pub(crate) fn strings_stand_apart(
    records: &[u8],
    quotes: &[u8],
    holds_text: impl Fn(&u8) -> bool,
) -> bool {
    // A call around a value is damage that hides nothing.
    let opens = |b: &u8| matches!(b, b'(' | b',' | b':' | b'[' | b'{' | ..=b' ');
    let closes = |b: &u8| matches!(b, b')' | b',' | b':' | b']' | b'}' | ..=b' ');
    let mut at = 0;
    while let Some(next) = records[at..].iter().position(&holds_text) {
        let from = at + next;
        let quote = records[from];
        if !quotes.contains(&quote) {
            return false;
        }
        at = from + 1;
        while let Some(stop) = records[at..].iter().position(|&b| b == quote || b == b'\\') {
            at += stop + 1;
            if records[at - 1] == quote {
                break;
            }
            at = records.len().min(at + 1);
        }
        let before = from.checked_sub(1).and_then(|before| records.get(before));
        if !(before.is_none_or(opens) && records.get(at).is_none_or(closes)) {
            return false;
        }
    }
    true
}
