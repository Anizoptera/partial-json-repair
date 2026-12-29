//! Early-signal prototype for damaged-input repair: ONE forward pass over damaged JSON that
//! decides each local fix where its byte is met (comments skipped, either quote style, trailing
//! and missing commas ignored, unquoted keys and Python literals read as words) and writes a tape
//! of nodes. No rewind, no snapshot, no hand-over, no tree to convert. It answers one question:
//! how far below the scanner (208-287/B) and jsonrepair-rs (93-119/B) such a pass lands on the
//! `damage-*` cases. It validates far less than the crate (numbers, escapes, nesting errors), so
//! its figure bounds the design from below; it is never a product route.

/// One tape entry: kind, then the source span of its text (strings, words) or the matching
/// entry index (containers, written at close).
#[derive(Clone, Copy)]
#[allow(
    dead_code,
    reason = "the tape is the measured output; no reader consumes it in a probe"
)]
struct Node {
    kind: u8,
    start: u32,
    end: u32,
}

const OBJECT: u8 = 1;
const ARRAY: u8 = 2;
const STRING: u8 = 3;
const WORD: u8 = 4;
const CLOSE: u8 = 5;

/// A word byte: identifiers, numbers and Python literals all read as one run.
fn word_byte(b: u8) -> bool {
    b.is_ascii_alphanumeric() || matches!(b, b'_' | b'$' | b'.' | b'+' | b'-')
}

pub fn repair_pass(input: &[u8]) -> usize {
    thread_local! {
        static TAPE: core::cell::RefCell<(Vec<Node>, Vec<u32>)> = const { core::cell::RefCell::new((Vec::new(), Vec::new())) };
    }
    TAPE.with(|cell| {
        let (tape, open) = &mut *cell.borrow_mut();
        tape.clear();
        open.clear();
        let mut at = 0;
        let len = input.len();
        while at < len {
            let b = input[at];
            match b {
                b'{' | b'[' => {
                    open.push(tape.len() as u32);
                    tape.push(Node {
                        kind: if b == b'{' { OBJECT } else { ARRAY },
                        start: at as u32,
                        end: 0,
                    });
                    at += 1;
                }
                b'}' | b']' => {
                    if let Some(index) = open.pop() {
                        tape[index as usize].end = tape.len() as u32;
                        tape.push(Node {
                            kind: CLOSE,
                            start: at as u32,
                            end: index,
                        });
                    }
                    at += 1;
                }
                b'"' | b'\'' => {
                    // The string ends at the same quote not escaped; escapes are copied as spans.
                    let start = at + 1;
                    let mut end = start;
                    loop {
                        match memchr::memchr2(b, b'\\', &input[end..]) {
                            Some(found) if input[end + found] == b'\\' => end += found + 2,
                            Some(found) => {
                                end += found;
                                break;
                            }
                            None => {
                                end = len;
                                break;
                            }
                        }
                    }
                    let end = end.min(len);
                    tape.push(Node {
                        kind: STRING,
                        start: start as u32,
                        end: end as u32,
                    });
                    at = end + 1;
                }
                b'/' if input.get(at + 1) == Some(&b'/') => {
                    at = memchr::memchr(b'\n', &input[at..]).map_or(len, |n| at + n + 1);
                }
                b'/' if input.get(at + 1) == Some(&b'*') => {
                    at = memchr::memmem::find(&input[at + 2..], b"*/")
                        .map_or(len, |n| at + 2 + n + 2);
                }
                b if word_byte(b) => {
                    let start = at;
                    while at < len && word_byte(input[at]) {
                        at += 1;
                    }
                    tape.push(Node {
                        kind: WORD,
                        start: start as u32,
                        end: at as u32,
                    });
                }
                // Whitespace, commas (trailing or doubled), colons and fence or prose bytes.
                _ => at += 1,
            }
        }
        // Missing closers: every open container is closed at the end.
        while let Some(index) = open.pop() {
            tape[index as usize].end = tape.len() as u32;
            tape.push(Node {
                kind: CLOSE,
                start: len as u32,
                end: index,
            });
        }
        std::hint::black_box(&*tape);
        tape.len()
    })
}

thread_local! {
    /// The last grammar pass's repair count, read by the test.
    static TALLY: core::cell::Cell<usize> = const { core::cell::Cell::new(0) };
}

/// What the current container expects next. The one factor `repair_pass_grammar` adds over
/// `repair_pass`: every token is judged against it, and a token out of place is a counted repair
/// (missing comma or colon, trailing or doubled comma), as the crate's recovery must decide.
#[derive(Clone, Copy, PartialEq, Eq)]
enum Expect {
    Key,
    Colon,
    Value,
    Comma,
}

/// Open levels: tape index and whether the parent is an object.
type Levels = Vec<(u32, bool)>;

/// `repair_pass` plus grammar legality per container (one record per open level: its tape
/// index, whether it is an object, and the parent's expectation restored at close).
pub fn repair_pass_grammar(input: &[u8]) -> usize {
    grammar_pass::<false, false, false>(input)
}

/// `repair_pass_grammar` plus word legality: a number spelled as JSON allows, or a known literal
/// (`true`, `false`, `null` and the Python `True`, `False`, `None`); any other word is a repair.
pub fn repair_pass_words(input: &[u8]) -> usize {
    grammar_pass::<true, false, false>(input)
}

/// `repair_pass_words` plus escape validity: each backslash followed by a JSON escape letter, and
/// `\u` by four hex digits; any other is a repair. Decoding stays lazy (on read).
pub fn repair_pass_escapes(input: &[u8]) -> usize {
    grammar_pass::<true, true, false>(input)
}

/// `repair_pass_escapes` plus root candidacy: between roots, prose and fences are skipped to the
/// next bracket.
pub fn repair_pass_prose(input: &[u8]) -> usize {
    grammar_pass::<true, true, true>(input)
}

fn grammar_pass<const WORDS: bool, const ESCAPES: bool, const PROSE: bool>(input: &[u8]) -> usize {
    thread_local! {
        static TAPE: core::cell::RefCell<(Vec<Node>, Levels)> = const { core::cell::RefCell::new((Vec::new(), Vec::new())) };
    }
    TAPE.with(|cell| {
        let (tape, open) = &mut *cell.borrow_mut();
        tape.clear();
        open.clear();
        let mut repairs = 0usize;
        let mut object = false;
        let mut expect = Expect::Value;
        let mut at = 0;
        let len = input.len();
        while at < len {
            // Between roots only a bracket can open one: prose and fences are skipped by a
            // byte search, never tokenised (a bare scalar root is the crate's fallback case).
            if PROSE && open.is_empty() {
                match memchr::memchr2(b'{', b'[', &input[at..]) {
                    Some(found) => at += found,
                    None => break,
                }
            }
            let b = input[at];
            match b {
                b'{' | b'[' => {
                    repairs += token(&mut expect, object, false);
                    open.push((tape.len() as u32, object));
                    tape.push(Node {
                        kind: if b == b'{' { OBJECT } else { ARRAY },
                        start: at as u32,
                        end: 0,
                    });
                    object = b == b'{';
                    expect = if object { Expect::Key } else { Expect::Value };
                    at += 1;
                }
                b'}' | b']' => {
                    if let Some((index, parent)) = open.pop() {
                        tape[index as usize].end = tape.len() as u32;
                        tape.push(Node {
                            kind: CLOSE,
                            start: at as u32,
                            end: index,
                        });
                        // Dropped here: a key without its value, or a trailing comma (expecting a
                        // key or value in a container that already holds one; an empty one expects
                        // the same, so emptiness tells them apart).
                        let filled = tape.len() - 1 != index as usize;
                        repairs += usize::from(
                            expect == Expect::Colon
                                || (expect == Expect::Value && object)
                                || (filled && matches!(expect, Expect::Key | Expect::Value)),
                        );
                        object = parent;
                        expect = Expect::Comma;
                    }
                    at += 1;
                }
                b',' => {
                    match expect {
                        Expect::Comma => expect = if object { Expect::Key } else { Expect::Value },
                        _ => repairs += 1,
                    }
                    at += 1;
                }
                b':' => {
                    match expect {
                        Expect::Colon => expect = Expect::Value,
                        _ => repairs += 1,
                    }
                    at += 1;
                }
                b'"' | b'\'' => {
                    let start = at + 1;
                    let mut end = start;
                    loop {
                        match memchr::memchr2(b, b'\\', &input[end..]) {
                            Some(found) if input[end + found] == b'\\' => {
                                end += found;
                                if ESCAPES {
                                    repairs += usize::from(!escape_ok(&input[end + 1..]));
                                }
                                end += 2;
                            }
                            Some(found) => {
                                end += found;
                                break;
                            }
                            None => {
                                end = len;
                                break;
                            }
                        }
                    }
                    let end = end.min(len);
                    repairs += token(&mut expect, object, true);
                    tape.push(Node {
                        kind: STRING,
                        start: start as u32,
                        end: end as u32,
                    });
                    at = end + 1;
                }
                b'/' if input.get(at + 1) == Some(&b'/') => {
                    at = memchr::memchr(b'\n', &input[at..]).map_or(len, |n| at + n + 1);
                }
                b'/' if input.get(at + 1) == Some(&b'*') => {
                    at = memchr::memmem::find(&input[at + 2..], b"*/")
                        .map_or(len, |n| at + 2 + n + 2);
                }
                b if word_byte(b) => {
                    let start = at;
                    while at < len && word_byte(input[at]) {
                        at += 1;
                    }
                    repairs += token(&mut expect, object, true);
                    if WORDS {
                        repairs += usize::from(!word_ok(&input[start..at]));
                    }
                    tape.push(Node {
                        kind: WORD,
                        start: start as u32,
                        end: at as u32,
                    });
                }
                _ => at += 1,
            }
        }
        while let Some((index, _)) = open.pop() {
            tape[index as usize].end = tape.len() as u32;
            tape.push(Node {
                kind: CLOSE,
                start: len as u32,
                end: index,
            });
        }
        TALLY.with(|tally| tally.set(repairs));
        std::hint::black_box((&*tape, repairs));
        tape.len()
    })
}

/// A value or key token arrived: judge it against the expectation, advance it, and return the
/// repairs it implies (a missing comma or colon, a value where a key belongs).
fn token(expect: &mut Expect, object: bool, key_like: bool) -> usize {
    match (*expect, object) {
        (Expect::Key, _) if key_like => {
            *expect = Expect::Colon;
            0
        }
        (Expect::Value, _) => {
            *expect = Expect::Comma;
            0
        }
        // A key where a comma belonged: the comma was missing.
        (Expect::Comma, true) => {
            *expect = Expect::Colon;
            1
        }
        (Expect::Key | Expect::Comma | Expect::Colon, _) => 1,
    }
}

/// A word the input may spell: an RFC 8259 number or a known literal. Python's spellings count
/// as known here; the crate decides them as repairs in the same place.
fn word_ok(word: &[u8]) -> bool {
    match word.first() {
        Some(b'-' | b'0'..=b'9') => number_ok(word),
        _ => matches!(
            word,
            b"true" | b"false" | b"null" | b"True" | b"False" | b"None"
        ),
    }
}

/// RFC 8259 number grammar in one forward pass: sign, integer without leading zeros, fraction,
/// exponent.
fn number_ok(word: &[u8]) -> bool {
    let mut at = usize::from(word.first() == Some(&b'-'));
    let digits = |at: &mut usize| {
        let from = *at;
        while word.get(*at).is_some_and(u8::is_ascii_digit) {
            *at += 1;
        }
        *at - from
    };
    match word.get(at) {
        Some(b'0') => at += 1,
        Some(b'1'..=b'9') => {
            digits(&mut at);
        }
        _ => return false,
    }
    if word.get(at) == Some(&b'.') {
        at += 1;
        if digits(&mut at) == 0 {
            return false;
        }
    }
    if matches!(word.get(at), Some(b'e' | b'E')) {
        at += 1;
        if matches!(word.get(at), Some(b'+' | b'-')) {
            at += 1;
        }
        if digits(&mut at) == 0 {
            return false;
        }
    }
    at == word.len()
}

/// The bytes after a backslash spell a JSON escape: one of `"\/bfnrt`, or `u` and four hex digits.
fn escape_ok(after: &[u8]) -> bool {
    match after.first() {
        Some(b'"' | b'\\' | b'/' | b'b' | b'f' | b'n' | b'r' | b't') => true,
        Some(b'u') => after
            .get(1..5)
            .is_some_and(|hex| hex.iter().all(u8::is_ascii_hexdigit)),
        _ => false,
    }
}

#[cfg(test)]
mod tests {
    // The grammar variant must count the damage it passes, or its zero cost is an optimiser artefact.
    #[test]
    fn grammar_counts_repairs() {
        let dirty = b"{name: 'a', tags: ['x', 'y',], // c\n n: 1,} {a 1 b: 2}";
        super::repair_pass_grammar(dirty);
        let repairs = super::TALLY.with(core::cell::Cell::get);
        assert!(repairs >= 4, "repairs {repairs}");
    }
}
