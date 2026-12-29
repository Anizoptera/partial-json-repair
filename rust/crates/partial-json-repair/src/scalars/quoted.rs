//! What ends a quoted text: the units after a quote, an apostrophe or a foreign quote mark.

use crate::chars::unit;

/// Whether `byte`, the first non-space byte after a double quote inside a container's string, is
/// prose: an ASCII letter, digit or sentence punctuation. Structure, another string's opener (a
/// missing comma), a comment, a backslash (an escaped delimiter), controls and every non-ASCII
/// unit (Unicode spaces included) let the quote close. Read only through `quote_follower`.
fn prose_after_quote(byte: u8) -> bool {
    byte.is_ascii_graphic()
        && !matches!(
            byte,
            b',' | b':' | b'{' | b'}' | b'[' | b']' | b'"' | b'\'' | b'/' | b'\\'
        )
}

/// What a double quote inside a value string is, judged by the code units after it.
#[derive(Clone, Copy, Debug, Eq, PartialEq)]
pub(crate) enum QuoteFollower {
    /// Prose follows (`He said "no".`): the quote is text. Asked only inside a container value; a
    /// root string may be followed by prose and ends at its quote.
    Text,
    /// Structure, a line break, non-ASCII or the end of input follows: the quote ends the string.
    End,
    /// `+` and another string follow (`"x" +⏎ "y"`, how JavaScript source writes a long text): the
    /// strings are one text (`string-concatenation`), which goes on after the next string's opening
    /// quote, this many units past this quote. Readers keep reading the SAME string, and decoders
    /// that see the quote inside a finished string's source skip the same units, so no builder ever
    /// extends a placed value. Rejected: joining at the separator after the first string (the
    /// `MissingComma` arm), which needs the placed string extended; no builder can.
    Join(usize),
    /// `""` beside a space or tab (`"he said ""hi"""`, how CSV and SQL escape a quote), or any `""`
    /// once the string has doubled one: the pair is ONE text quote (`doubled-quote`), and reading
    /// goes on two units past this quote. Without a space (`["a""b"]`) it is two strings missing
    /// their comma, which the closing path recovers.
    Doubled,
}

/// The one verdict at a value string's unescaped `"`: `prev` is the unit before it (`None` when it
/// follows the opener, an empty string: `"""` opens a triple-quoted string, row (a), never a pair),
/// `doubled` whether this string already read a pair. A pair is checked first; in a string that
/// doubles its quotes a lone quote is the end (TypeScript `quoted-reader.ts`), so prose and joins
/// are not tried there; otherwise `quote_follower` answers. `None` while the deciding unit has not
/// arrived. Every reader and every decoder of a joined or doubled string's source calls this.
pub(crate) fn quote_verdict(
    prev: Option<u32>,
    doubled: bool,
    rest: impl IntoIterator<Item = u32> + Clone,
    ended: bool,
) -> Option<QuoteFollower> {
    let blank = |c: Option<u32>| matches!(c, Some(0x20 | 0x09));
    let mut ahead = rest.clone().into_iter();
    match ahead.next() {
        Some(0x22) if prev.is_some() => match ahead.next() {
            None if !ended => return None,
            after if doubled || blank(prev) || blank(after) => {
                return Some(QuoteFollower::Doubled);
            }
            _ => {}
        },
        None if !ended && prev.is_some() => return None,
        _ => {}
    }
    if doubled {
        return Some(QuoteFollower::End);
    }
    quote_follower::<true>(rest, ended)
}

/// The verdict on an apostrophe inside a single-quoted value string (`'it's'`): prose after it
/// (`s`) keeps it as text, anything else ends the string; `None` while the deciding unit has not
/// arrived. The prose test is the double quote's (`quote_follower`, TypeScript applies one rule to
/// both); pairs and `+` joins stay double-quote spellings, so only `Text` or `End` comes back.
/// Ending at the first `'` read `'it'` and then `s'` as a member the input never spelled.
pub(crate) fn apostrophe_verdict(
    rest: impl IntoIterator<Item = u32>,
    ended: bool,
) -> Option<QuoteFollower> {
    quote_follower::<false>(rest, ended)
}

/// Both quotes look past horizontal blanks once. Only double quotes
/// can join across line breaks, so a failed join after a newline closes
/// the string even if prose follows on the next line.
fn quote_follower<const DOUBLE: bool>(
    rest: impl IntoIterator<Item = u32>,
    ended: bool,
) -> Option<QuoteFollower> {
    use QuoteFollower::{End, Join, Text};
    let blank = |c| matches!(c, unit::SPACE | unit::TAB);
    let mut it = rest.into_iter().enumerate();
    let Some((_, first)) = it.find(|&(_, c)| !blank(c)) else {
        return ended.then_some(End);
    };
    if DOUBLE && matches!(first, unit::LF | unit::CR | unit::PLUS) {
        let mut plus = first == unit::PLUS;
        let fallback = if plus { Text } else { End };
        for (index, c) in it {
            if crate::chars::is_ws(c) {
                continue;
            }
            if !plus && c == unit::PLUS {
                plus = true;
                continue;
            }
            return Some(if plus && c == unit::QUOTE {
                Join(index + 1)
            } else {
                fallback
            });
        }
        return ended.then_some(fallback);
    }
    if !u8::try_from(first).is_ok_and(prose_after_quote) {
        return Some(End);
    }
    // A word followed by a colon starts a member after a missing comma
    // ({"a":"x" b:1}). Treating it as prose silently swallows that member.
    let key =
        |c| u8::try_from(c).is_ok_and(|b| b.is_ascii_alphanumeric() || matches!(b, b'_' | b'$'));
    if !key(first) {
        return Some(Text);
    }
    match it
        .map(|(_, c)| c)
        .skip_while(|&c| key(c))
        .find(|&c| !blank(c))
    {
        Some(unit::COLON) => Some(End),
        Some(_) => Some(Text),
        None => ended.then_some(Text),
    }
}

/// How the body of a string spelled with quotes JSON lacks decodes (`foreign_string`).
#[derive(Clone, Copy, Debug, Eq, PartialEq)]
pub(crate) enum ForeignBody {
    /// As written: typographic pairs, `&quot;` and a Markdown fence keep every unit, a backslash
    /// included (a fence holds code, whose escapes are its own text).
    Raw,
    /// JSON escapes apply: `"""` is how Python-style prompts quote a JSON string.
    Escaped,
    /// The body of a JSON document pasted inside another string: its own escapes are spelled
    /// twice, so `\\\"` is a quote and `\\\\` a backslash.
    Pasted,
}

/// Where a foreign-quoted string's parts lie, in code units from its opener's first unit.
#[derive(Clone, Copy, Debug, Eq, PartialEq)]
pub(crate) struct Foreign {
    /// Where the body starts.
    pub(crate) body: usize,
    /// Where the body ends: the closer starts here.
    pub(crate) end: usize,
    /// The units the closer spells; 0 when the end of input cut the string (`unclosed-string`).
    pub(crate) close: usize,
    pub(crate) decode: ForeignBody,
}

/// What `foreign_string` finds where a key or value starts.
#[derive(Clone, Copy, Debug, Eq, PartialEq)]
pub(crate) enum ForeignOpener {
    /// No foreign opener: the reader's own string, word or value rules decide.
    No,
    /// The opener or its closer is past the units given and input has not ended.
    Wait,
    Read(Foreign),
}

/// The one verdict on a string opened with quotes JSON lacks, where a key or value starts inside
/// a container (`foreign-quote`): copied, generated and scraped text writes typographic pairs
/// (word processors), `&quot;` (HTML), `\"` (a JSON document pasted as another string's body),
/// `"""` (Python-style prompts) and, for values only, a Markdown fence a model wrote code in. Read
/// as words, each split into members the input never spelled. `rest` holds the units from the
/// opener on, as bytes of UTF-8 or WTF-8 storage or as UTF-16 units: a typographic quote is
/// matched in either spelling and closed by its partner in the same spelling. Every reader
/// calls this and decodes the body with `foreign_text`.
/// Rejected: threading multi-unit closers through each reader's string loop (resume state,
/// fragment delivery and retained bounds all assume a one-unit quote there). A provisional
/// view can judge its current bytes as ended without settling the live token.
pub(crate) fn foreign_string<I>(rest: I, ended: bool, value: bool) -> ForeignOpener
where
    I: Iterator<Item = u32> + Clone,
{
    const QUOTE: u32 = 0x22;
    const BACKSLASH: u32 = 0x5c;
    const TICK: u32 = 0x60;
    const LF: u32 = 0x0a;
    // `Some(true)` when `spelling` starts `it`, `Some(false)` when it does not, `None` when the
    // units end inside a prefix of it.
    fn starts(mut it: impl Iterator<Item = u32>, spelling: &[u32]) -> Option<bool> {
        for &unit in spelling {
            match it.next() {
                None => return None,
                Some(c) if c != unit => return Some(false),
                Some(_) => {}
            }
        }
        Some(true)
    }
    // The opener's verdict when its spelling may be cut: wait unless input ended.
    let cut = || {
        if ended {
            ForeignOpener::No
        } else {
            ForeignOpener::Wait
        }
    };
    // Whether a separator or the end follows a closer, past spaces and tabs: `None` while the
    // edge of unfinished input leaves it open.
    fn separates(mut after: impl Iterator<Item = u32>, ended: bool) -> Option<bool> {
        loop {
            match after.next() {
                Some(0x20 | 0x09) => {}
                Some(0x2c | 0x3a | 0x7d | 0x5d | 0x0a | 0x0d) => return Some(true),
                Some(_) => return Some(false),
                None => return ended.then_some(true),
            }
        }
    }
    // The body from `body` to the first `close`, or to the end of input (cut). A `judged`
    // closer (the right single quote, also the typographic apostrophe) closes only where a
    // separator or the end follows it, as `'` does: `‘it’s’` keeps its apostrophe instead of
    // ending at it and dropping `’s` (TypeScript reads `‘` through the same judged loop as `'`).
    let closed = |body: usize, close: &[u32], decode: ForeignBody, judged: bool| {
        let mut it = rest.clone().skip(body);
        let mut at = body;
        loop {
            if starts(it.clone(), close) == Some(true) {
                let verdict = match judged {
                    true => separates(it.clone().skip(close.len()), ended),
                    false => Some(true),
                };
                match verdict {
                    Some(true) => {
                        return ForeignOpener::Read(Foreign {
                            body,
                            end: at,
                            close: close.len(),
                            decode,
                        });
                    }
                    Some(false) => {}
                    None => return ForeignOpener::Wait,
                }
            }
            if it.next().is_none() {
                return match ended {
                    true => ForeignOpener::Read(Foreign {
                        body,
                        end: at,
                        close: 0,
                        decode,
                    }),
                    false => ForeignOpener::Wait,
                };
            }
            at += 1;
        }
    };
    let mut ahead = rest.clone();
    let Some(first) = ahead.next() else {
        return cut();
    };
    match first {
        0x201c => closed(1, &[0x201d], ForeignBody::Raw, false),
        0x2018 => closed(1, &[0x2019], ForeignBody::Raw, true),
        0xe2 => match starts(rest.clone(), &[0xe2, 0x80]) {
            None => cut(),
            Some(false) => ForeignOpener::No,
            Some(true) => match rest.clone().nth(2) {
                None => cut(),
                Some(0x9c) => closed(3, &[0xe2, 0x80, 0x9d], ForeignBody::Raw, false),
                Some(0x98) => closed(3, &[0xe2, 0x80, 0x99], ForeignBody::Raw, true),
                Some(_) => ForeignOpener::No,
            },
        },
        0x26 => {
            const ENTITY: [u32; 6] = [0x26, 0x71, 0x75, 0x6f, 0x74, 0x3b];
            match starts(rest.clone(), &ENTITY) {
                None => cut(),
                Some(false) => ForeignOpener::No,
                Some(true) => closed(ENTITY.len(), &ENTITY, ForeignBody::Raw, false),
            }
        }
        BACKSLASH => match ahead.next() {
            None => cut(),
            Some(QUOTE) => {
                // The closer is the first `\"` not inside a doubled escape (`\\\"`, `\\\\`).
                let mut it = rest.clone().skip(2);
                let mut at = 2;
                loop {
                    let mut look = it.clone();
                    match (look.next(), look.next()) {
                        (Some(BACKSLASH), Some(QUOTE)) => {
                            return ForeignOpener::Read(Foreign {
                                body: 2,
                                end: at,
                                close: 2,
                                decode: ForeignBody::Pasted,
                            });
                        }
                        (Some(BACKSLASH), Some(BACKSLASH))
                            if matches!(
                                (look.next(), look.next()),
                                (Some(BACKSLASH), Some(QUOTE | BACKSLASH))
                            ) =>
                        {
                            it.nth(3);
                            at += 4;
                        }
                        (None, _) => {
                            return match ended {
                                true => ForeignOpener::Read(Foreign {
                                    body: 2,
                                    end: at,
                                    close: 0,
                                    decode: ForeignBody::Pasted,
                                }),
                                false => ForeignOpener::Wait,
                            };
                        }
                        // A unit the chunk edge may complete into a closer or a doubled escape.
                        (Some(BACKSLASH), None) if !ended => return ForeignOpener::Wait,
                        _ => {
                            it.next();
                            at += 1;
                        }
                    }
                }
            }
            Some(_) => ForeignOpener::No,
        },
        // `"""x"""`: an empty string cannot be followed by text, so three quotes open one string
        // three quotes close; followed by structure, a blank or a fourth quote, it is the empty
        // string the source wrote and a quote after it (the closing-quote rules decide).
        // No unit past the one that decides is asked for: a string that arrives would wait for it.
        QUOTE => match starts(ahead.clone(), &[QUOTE; 2]) {
            None => cut(),
            Some(false) => ForeignOpener::No,
            Some(true) => match ahead.nth(2) {
                None => cut(),
                Some(QUOTE | 0x2c | 0x3a | 0x7d | 0x5d | 0x20 | 0x09 | 0x0a | 0x0d) => {
                    ForeignOpener::No
                }
                Some(_) => closed(3, &[QUOTE; 3], ForeignBody::Escaped, false),
            },
        },
        // A fence's language line is no content; a line break and three backticks close it, and
        // a closer right after the language line is the empty string.
        TICK if value => match starts(rest.clone(), &[TICK; 3]) {
            None => cut(),
            Some(false) => ForeignOpener::No,
            Some(true) => {
                let Some(line) = rest.clone().skip(3).position(|c| c == LF).map(|at| at + 3) else {
                    // A language line the end of input cut stays a word.
                    return cut();
                };
                match starts(rest.clone().skip(line + 1), &[TICK; 3]) {
                    None => cut(),
                    Some(true) => ForeignOpener::Read(Foreign {
                        body: line + 1,
                        end: line + 1,
                        close: 3,
                        decode: ForeignBody::Raw,
                    }),
                    Some(false) => {
                        closed(line + 1, &[LF, TICK, TICK, TICK], ForeignBody::Raw, false)
                    }
                }
            }
        },
        _ => ForeignOpener::No,
    }
}

/// Decodes a foreign-quoted body (`foreign_string`) given as scalars, handing each scalar of the
/// text to `push`. One decoder for every reader, so `\\\"` and `"""` bodies read alike everywhere.
pub(crate) fn foreign_text(
    scalars: impl Iterator<Item = u32> + Clone,
    decode: ForeignBody,
    mut push: impl FnMut(u32),
) {
    const BACKSLASH: u32 = 0x5c;
    let mut it = scalars;
    while let Some(c) = it.next() {
        if c != BACKSLASH || decode == ForeignBody::Raw {
            push(c);
            continue;
        }
        let mut look = it.clone();
        match decode {
            ForeignBody::Pasted => match (look.next(), look.next(), look.next()) {
                (Some(BACKSLASH), Some(BACKSLASH), Some(inner @ (0x22 | BACKSLASH))) => {
                    push(inner);
                    it = look;
                }
                // The pasted document's own escapes (`\n`, `\t`, `\u0041`) are spelled `\\n`: the
                // outer string's `\\` gives `\`, and that escape decodes once more (TypeScript
                // `quote-spelling.ts`). Kept as `\n` text, a pasted reply showed its line breaks
                // as backslashes. `\\\\` is matched above first, so a literal backslash before a
                // letter (`\\\\n`) stays `\n` text.
                _ => {
                    let mut inner = it.clone();
                    let unit = match (inner.next(), inner.next()) {
                        (Some(BACKSLASH), Some(0x75)) => (0..4).try_fold(0, |acc, _| {
                            inner
                                .next()
                                .and_then(crate::chars::hex_value)
                                .map(|digit| acc * 16 + digit)
                        }),
                        (Some(BACKSLASH), Some(e)) => crate::chars::escape(e),
                        _ => None,
                    };
                    match unit {
                        Some(unit) => {
                            push(unit);
                            it = inner;
                        }
                        None => push(c),
                    }
                }
            },
            _ => match look.next() {
                Some(0x75) => {
                    let hex: Option<u32> = (0..4).try_fold(0, |acc, _| {
                        look.next()
                            .and_then(crate::chars::hex_value)
                            .map(|digit| acc * 16 + digit)
                    });
                    match hex {
                        Some(unit) => {
                            push(unit);
                            it = look;
                        }
                        None => push(c),
                    }
                }
                Some(e) => match crate::chars::escape(e) {
                    Some(unit) => {
                        push(unit);
                        it = look;
                    }
                    None => push(c),
                },
                None => push(c),
            },
        }
    }
}
