//! Breaks valid documents at every site, so the right answer is known without asking any reader.
//!
//! `known_answers.txt` lists the calls that are wrong today. A new wrong answer fails the test, and
//! so does a listed one that is now right: delete its line. `KNOWN_ANSWERS=write` rewrites the list,
//! `KNOWN_ANSWERS=show` prints each wrong answer beside its input.

use core::fmt::Write as _;
use std::collections::BTreeSet;

use partial_json_repair::{
    AzaJsonDocument, AzaJsonInput, AzaJsonParser, AzaJsonStreamParser, AzaJsonSuccess,
    AzaJsonUtf16, canonical_of,
};
use serde::de::{Deserialize, Deserializer, MapAccess, SeqAccess, Visitor};

#[path = "known_answers/options.rs"]
mod options;

/// An answer with member order and repeated keys kept: `serde_json::Value` loses both, and an
/// invented or moved member would then read as right.
#[derive(Clone, Debug, PartialEq)]
enum Answer {
    Null,
    Bool(bool),
    Number(f64),
    Text(String),
    List(Vec<Answer>),
    Members(Vec<(String, Answer)>),
}

impl<'de> Deserialize<'de> for Answer {
    fn deserialize<D: Deserializer<'de>>(source: D) -> Result<Self, D::Error> {
        struct Read;
        impl<'de> Visitor<'de> for Read {
            type Value = Answer;
            fn expecting(&self, out: &mut core::fmt::Formatter<'_>) -> core::fmt::Result {
                out.write_str("a JSON value")
            }
            fn visit_unit<E>(self) -> Result<Answer, E> {
                Ok(Answer::Null)
            }
            fn visit_bool<E>(self, value: bool) -> Result<Answer, E> {
                Ok(Answer::Bool(value))
            }
            #[expect(
                clippy::cast_precision_loss,
                reason = "the documents hold small integers"
            )]
            fn visit_i64<E>(self, value: i64) -> Result<Answer, E> {
                Ok(Answer::Number(value as f64))
            }
            #[expect(
                clippy::cast_precision_loss,
                reason = "the documents hold small integers"
            )]
            fn visit_u64<E>(self, value: u64) -> Result<Answer, E> {
                Ok(Answer::Number(value as f64))
            }
            fn visit_f64<E>(self, value: f64) -> Result<Answer, E> {
                Ok(Answer::Number(value))
            }
            fn visit_str<E>(self, value: &str) -> Result<Answer, E> {
                Ok(Answer::Text(value.into()))
            }
            fn visit_seq<A: SeqAccess<'de>>(self, mut items: A) -> Result<Answer, A::Error> {
                let mut list = Vec::new();
                while let Some(item) = items.next_element()? {
                    list.push(item);
                }
                Ok(Answer::List(list))
            }
            fn visit_map<A: MapAccess<'de>>(self, mut items: A) -> Result<Answer, A::Error> {
                let mut members = Vec::new();
                while let Some(member) = items.next_entry()? {
                    members.push(member);
                }
                Ok(Answer::Members(members))
            }
        }
        source.deserialize_any(Read)
    }
}

impl Answer {
    fn scalars(&self) -> usize {
        match self {
            Self::List(items) => items.iter().map(Self::scalars).sum(),
            Self::Members(members) => members.iter().map(|(_, value)| value.scalars()).sum(),
            _ => 1,
        }
    }

    /// The text of the last value, empty where that is none.
    fn last_text(&self) -> &str {
        match self {
            Self::Text(text) => text,
            Self::List(items) => items.last().map_or("", Self::last_text),
            Self::Members(members) => members.last().map_or("", |(_, value)| value.last_text()),
            _ => "",
        }
    }

    /// Whether this is what a reader could know of `whole` when the input stopped inside it: every
    /// value but the last on each level finished, and the last one a beginning.
    fn begins(&self, whole: &Self) -> bool {
        match (self, whole) {
            (Self::Text(cut), Self::Text(text)) => text.starts_with(cut.as_str()),
            // `1` of `1.5`: the digits that arrived, which the outcome marks as cut.
            (Self::Number(cut), Self::Number(whole)) => {
                whole.to_string().starts_with(&cut.to_string())
            }
            (Self::List(cut), Self::List(items)) => {
                let Some((last, finished)) = cut.split_last() else {
                    return true;
                };
                cut.len() <= items.len()
                    && finished == &items[..finished.len()]
                    && last.begins(&items[finished.len()])
            }
            (Self::Members(cut), Self::Members(members)) => {
                let Some(((key, last), finished)) = cut.split_last() else {
                    return true;
                };
                cut.len() <= members.len()
                    && finished == &members[..finished.len()]
                    && *key == members[finished.len()].0
                    && last.begins(&members[finished.len()].1)
            }
            _ => self == whole,
        }
    }
}

const DOCUMENTS: [(&str, &str); 8] = [
    (
        "nested",
        r#"{"thought":"call {\"name\":\"find\", \"args\":[\"a}\",{\"n\":1}]} next","input":"{\"q\": \"it\"}","step":2}"#,
    ),
    (
        "tool-call",
        r#"{"name":"search","arguments":{"query":"cheap flights, Rome","limit":10,"filters":["direct","morning"]},"done":true}"#,
    ),
    (
        "records",
        r#"[{"id":1,"tags":["a","b"],"score":1.5},{"id":2,"tags":[],"score":-3},{"id":3,"tags":["c"],"score":null}]"#,
    ),
    (
        "prose",
        r#"{"title":"He said \"yes\", then left","body":"line one\nline two: it's [done]","links":["https://example.com/a?b=c","C:\\dir"],"ok":false}"#,
    ),
    (
        "settings",
        "{\n  \"server\": {\n    \"host\": \"localhost\",\n    \"ports\": [80, 443],\n    \"tls\": null\n  },\n  \"users\": [\n    {\"name\": \"Zoë\", \"admin\": true},\n    {\"name\": \"李雷\", \"admin\": false}\n  ]\n}",
    ),
    (
        "matrix",
        r#"{"grid":[[1,2],[3,4]],"labels":{"x":"left","y":"up"},"empty":{},"last":"end"}"#,
    ),
    (
        "code",
        r##"{"reply":"Use this:\n\nif (c == '}' || c == ',') { s = t.split(','); }\nprint(['a', 'b'], {'k': 'v', 'n': 1})\n# it's [done], 'q'","lang":"js","cost":2}"##,
    ),
    (
        "notes",
        "[\n  {\n    \"state\": \"draft\",\n    \"title\": \"plan\"\n  },\n  {\n    \"steps\": [\n      \"read\",\n      \"write\"\n    ]\n  }\n]",
    ),
];

#[derive(Clone, Copy, PartialEq)]
enum Role {
    Open,
    Close,
    Comma,
    Colon,
    Key,
    Text,
    Word,
}

/// One token of a valid document, with the depth it stands at.
#[derive(Clone, Copy)]
struct Token {
    role: Role,
    at: usize,
    end: usize,
}

fn tokens(document: &str) -> Vec<Token> {
    let bytes = document.as_bytes();
    let mut found = Vec::new();
    let mut at = 0;
    while at < bytes.len() {
        let mut end = at + 1;
        let role = match bytes[at] {
            b'{' | b'[' => Role::Open,
            b'}' | b']' => Role::Close,
            b',' => Role::Comma,
            b':' => Role::Colon,
            b'"' => {
                while bytes[end] != b'"' {
                    end += if bytes[end] == b'\\' { 2 } else { 1 };
                }
                end += 1;
                if bytes.get(end) == Some(&b':') {
                    Role::Key
                } else {
                    Role::Text
                }
            }
            byte if byte.is_ascii_whitespace() => {
                at += 1;
                continue;
            }
            _ => {
                while !matches!(bytes[end], b',' | b'}' | b']' | b'\n') {
                    end += 1;
                }
                Role::Word
            }
        };
        found.push(Token { role, at, end });
        at = end;
    }
    found
}

/// A document with one kind of damage at one site.
type Damage = fn(&str, &[Token], usize) -> Option<String>;

fn replaced(document: &str, from: usize, to: usize, with: &str) -> String {
    format!("{}{with}{}", &document[..from], &document[to..])
}

/// `with` in place of a token of `role`, `{}` standing for the token without its quotes.
fn wrapped(document: &str, token: Token, before: &str, after: &str) -> String {
    let inner = &document[token.at + 1..token.end - 1];
    replaced(
        document,
        token.at,
        token.end,
        &format!("{before}{inner}{after}"),
    )
}

/// A string token whose text needs no quoting rule of its own.
fn simple(document: &str, token: Token) -> bool {
    matches!(token.role, Role::Key | Role::Text)
        && document[token.at + 1..token.end - 1]
            .chars()
            .all(|c| c.is_alphanumeric() || c == '_')
}

/// A string token holding no escape, so another delimiter around it changes nothing else.
fn unescaped(document: &str, token: Token) -> bool {
    matches!(token.role, Role::Key | Role::Text) && !document[token.at..token.end].contains('\\')
}

/// Every kind here leaves one reading a careful person would agree on, at every site it takes.
const DAMAGE: &[(&str, Damage)] = &[
    ("missing comma", |d, t, i| {
        (t[i].role == Role::Comma).then(|| replaced(d, t[i].at, t[i].end, " "))
    }),
    ("doubled comma", |d, t, i| {
        (t[i].role == Role::Comma).then(|| replaced(d, t[i].at, t[i].end, ",,"))
    }),
    ("trailing comma", |d, t, i| {
        (t[i].role == Role::Close && t[i - 1].role != Role::Open)
            .then(|| replaced(d, t[i].at, t[i].at, ","))
    }),
    ("leading comma", |d, t, i| {
        (t[i].role == Role::Open && t[i + 1].role != Role::Close)
            .then(|| replaced(d, t[i].end, t[i].end, ","))
    }),
    ("missing colon", |d, t, i| {
        (t[i].role == Role::Colon).then(|| replaced(d, t[i].at, t[i].end, " "))
    }),
    ("doubled colon", |d, t, i| {
        (t[i].role == Role::Colon).then(|| replaced(d, t[i].at, t[i].end, "::"))
    }),
    ("equals colon", |d, t, i| {
        (t[i].role == Role::Colon).then(|| replaced(d, t[i].at, t[i].end, " = "))
    }),
    ("arrow colon", |d, t, i| {
        (t[i].role == Role::Colon).then(|| replaced(d, t[i].at, t[i].end, " => "))
    }),
    ("single quotes", |d, t, i| {
        (unescaped(d, t[i])).then(|| wrapped(d, t[i], "'", "'"))
    }),
    ("backticks", |d, t, i| {
        (unescaped(d, t[i])).then(|| wrapped(d, t[i], "`", "`"))
    }),
    ("typographic quotes", |d, t, i| {
        (unescaped(d, t[i])).then(|| wrapped(d, t[i], "\u{201c}", "\u{201d}"))
    }),
    ("typographic opening quote", |d, t, i| {
        (unescaped(d, t[i])).then(|| wrapped(d, t[i], "\u{201c}", "\""))
    }),
    ("missing opening quote", |d, t, i| {
        simple(d, t[i]).then(|| wrapped(d, t[i], "", "\""))
    }),
    ("missing closing quote", |d, t, i| {
        simple(d, t[i]).then(|| wrapped(d, t[i], "\"", ""))
    }),
    ("single quote closes", |d, t, i| {
        (unescaped(d, t[i])).then(|| wrapped(d, t[i], "\"", "'"))
    }),
    ("single quote opens", |d, t, i| {
        (unescaped(d, t[i])).then(|| wrapped(d, t[i], "'", "\""))
    }),
    // `"v','k":`: both quotes around one comma are of the other kind. In a list the text is valid.
    ("single quotes around a comma", |d, t, i| {
        let (comma, next) = (t.get(i + 1)?, t.get(i + 2)?);
        (t[i].role == Role::Text
            && unescaped(d, t[i])
            && comma.role == Role::Comma
            && next.role == Role::Key
            && unescaped(d, *next))
        .then(|| {
            let opened = replaced(d, next.at, next.at + 1, "'");
            replaced(&opened, t[i].end - 1, t[i].end, "'")
        })
    }),
    ("list closed early", |d, t, i| {
        let depth = t[..i].iter().fold(0, |depth, token| match token.role {
            Role::Open => depth + 1,
            Role::Close => depth - 1,
            _ => depth,
        });
        (d.starts_with('[') && depth == 1 && t[i].role == Role::Comma)
            .then(|| replaced(d, t[i].at, t[i].at, "]"))
    }),
    ("no quotes", |d, t, i| {
        simple(d, t[i]).then(|| wrapped(d, t[i], "", ""))
    }),
    ("escaped quotes", |d, t, i| {
        (unescaped(d, t[i])).then(|| wrapped(d, t[i], "\\\"", "\\\""))
    }),
    ("doubly escaped quotes", |d, t, i| {
        (unescaped(d, t[i])).then(|| wrapped(d, t[i], "\\\\\\\"", "\\\\\\\""))
    }),
    ("doubled quotes", |d, t, i| {
        simple(d, t[i]).then(|| wrapped(d, t[i], "\"\"", "\"\""))
    }),
    ("unescaped inner quotes", |d, t, i| {
        (t[i].role == Role::Text && d[t[i].at..t[i].end].contains("\\\"")).then(|| {
            replaced(
                d,
                t[i].at,
                t[i].end,
                &d[t[i].at..t[i].end].replace("\\\"", "\""),
            )
        })
    }),
    ("unescaped JSON in a text", |d, t, i| {
        (t[i].role == Role::Text && d[t[i].at..t[i].end].contains("{\\\"")).then(|| {
            let text = d[t[i].at..t[i].end].replace("\\\"", "\"");
            replaced(d, t[i].at, t[i].end, &text)
        })
    }),
    ("raw line break", |d, t, i| {
        (t[i].role == Role::Text && d[t[i].at..t[i].end].contains("\\n")).then(|| {
            replaced(
                d,
                t[i].at,
                t[i].end,
                &d[t[i].at..t[i].end].replace("\\n", "\n"),
            )
        })
    }),
    ("joined strings", |d, t, i| {
        (t[i].role == Role::Text && simple(d, t[i])).then(|| {
            let split = t[i].at + 1 + d[t[i].at + 1..].chars().next().map_or(0, char::len_utf8);
            replaced(d, split, split, "\" + \"")
        })
    }),
    ("Python words", |d, t, i| {
        let word = match &d[t[i].at..t[i].end] {
            "true" => "True",
            "false" => "False",
            "null" => "None",
            _ => return None,
        };
        Some(replaced(d, t[i].at, t[i].end, word))
    }),
    ("undefined", |d, t, i| {
        (&d[t[i].at..t[i].end] == "null").then(|| replaced(d, t[i].at, t[i].end, "undefined"))
    }),
    ("block comment", |d, t, i| {
        Some(replaced(d, t[i].at, t[i].at, "/* it's, \"a\" note */"))
    }),
    ("line comment", |d, t, i| {
        Some(replaced(d, t[i].at, t[i].at, " // a note, here\n"))
    }),
    ("no-break space", |d, t, i| {
        (i > 0).then(|| replaced(d, t[i].at, t[i].at, "\u{a0}"))
    }),
    ("Mongolian vowel separator", |d, t, i| {
        (i > 0).then(|| replaced(d, t[i].at, t[i].at, "\u{180e}"))
    }),
    ("ellipsis item", |d, t, i| {
        (&d[t[i].at..t[i].end] == "]" && t[i - 1].role != Role::Open)
            .then(|| replaced(d, t[i].at, t[i].at, ", ..."))
    }),
    // The next closer is of the other kind, so it can only belong to the container around.
    ("missing closer", |d, t, i| {
        let next = t.get(i + 1)?;
        (t[i].role == Role::Close
            && next.role == Role::Close
            && d.as_bytes()[t[i].at] != d.as_bytes()[next.at])
            .then(|| replaced(d, t[i].at, t[i].end, ""))
    }),
    ("missing last closers", |d, t, i| {
        t[i..]
            .iter()
            .all(|token| token.role == Role::Close)
            .then(|| d[..t[i].at].to_owned())
    }),
    ("extra last closer", |d, t, i| {
        (i + 1 == t.len()).then(|| format!("{d}{}", &d[t[i].at..]))
    }),
    // A writer that closes the list behind each item, and the same before the last closer.
    ("list closed behind each item", |d, t, i| {
        (i == 0).then(|| closed_behind_items(d, t, false)).flatten()
    }),
    ("list closed behind each item but the last", |d, t, i| {
        (i == 0).then(|| closed_behind_items(d, t, true)).flatten()
    }),
    // As a prompt template spells an object: at one place, and everywhere.
    ("doubled brace", |d, t, i| {
        let bytes = d.as_bytes();
        let mut depth = 0;
        let close = t[i..].iter().find(|token| {
            depth += i32::from(token.role == Role::Open) - i32::from(token.role == Role::Close);
            depth == 0
        })?;
        (bytes[t[i].at] == b'{').then(|| {
            let closed = replaced(d, close.at, close.at, "}");
            replaced(&closed, t[i].at, t[i].at, "{")
        })
    }),
    ("doubled braces", |d, t, i| {
        (i == 0).then(|| {
            t.iter().rev().fold(d.to_owned(), |text, token| {
                match (token.role, d.as_bytes()[token.at]) {
                    (Role::Open | Role::Close, brace @ (b'{' | b'}')) => replaced(
                        &text,
                        token.at,
                        token.at,
                        if brace == b'{' { "{" } else { "}" },
                    ),
                    _ => text,
                }
            })
        })
    }),
    ("markdown fence", |d, _, i| {
        (i == 0).then(|| format!("```json\n{d}\n```"))
    }),
    ("prose around", |d, _, i| {
        (i == 0).then(|| format!("Here is the result:\n\n{d}\n\nLet me know if it helps!"))
    }),
    ("wrapper call", |d, _, i| {
        (i == 0).then(|| format!("callback({d});"))
    }),
];

/// `d` with the closer of its list behind each item, `but_the_last`: which has none.
fn closed_behind_items(d: &str, t: &[Token], but_the_last: bool) -> Option<String> {
    let mut depth = 0;
    let mut commas = Vec::new();
    for token in t {
        depth += i32::from(token.role == Role::Open) - i32::from(token.role == Role::Close);
        if depth == 1 && &d[token.at..token.end] == "," {
            commas.push(token.at);
        }
    }
    // Only a list or object behind the comma says that the list goes on.
    let items = d.starts_with("[[") || d.starts_with("[{");
    let all_open = |&at: &usize| d[at + 1..].trim_start().starts_with(['[', '{']);
    (items && !commas.is_empty() && commas.iter().all(all_open)).then(|| {
        let whole = if but_the_last {
            &d[..t[t.len() - 1].at]
        } else {
            d
        };
        commas
            .iter()
            .rev()
            .fold(whole.to_owned(), |text, &at| replaced(&text, at, at, "]"))
    })
}

fn read(text: &str) -> Answer {
    serde_json::from_str(text).unwrap_or_else(|error| panic!("{error}: {text}"))
}

/// What a call returned, or how it failed.
type Got = Result<(Answer, bool), &'static str>;

fn parse(input: &str, bytes: bool) -> Got {
    let parser = AzaJsonParser::default();
    if bytes {
        answer(&parser, input.as_bytes().into())
    } else {
        answer(&parser, input.into())
    }
}

fn answer(parser: &AzaJsonParser, input: AzaJsonInput<'_>) -> Got {
    let success = parser.parse(input).map_err(|_| "refused")?;
    let cut = success
        .completion
        .is_some_and(|completion| completion.cut.is_some());
    // The crate keeps `undefined` apart from `null`; here both mean that no value was given.
    Ok((
        read(&canonical_of(&success.value).replace("#undef", "null")),
        cut,
    ))
}

fn repair(input: &str) -> Got {
    let success = AzaJsonParser::default()
        .repair(input)
        .map_err(|_| "refused")?;
    let cut = success
        .completion
        .is_some_and(|completion| completion.cut.is_some());
    let answer = serde_json::from_str(success.value.as_str().ok_or("lone surrogate")?)
        .map_err(|_| "invalid JSON")?;
    Ok((answer, cut))
}

/// The input a few characters at a time, as a model sends its reply.
fn pieces(input: &str) -> impl Iterator<Item = &str> {
    let mut rest = input;
    core::iter::from_fn(move || {
        let end = rest.char_indices().nth(3).map_or(rest.len(), |(at, _)| at);
        let (piece, after) = rest.split_at(end);
        rest = after;
        (!piece.is_empty()).then_some(piece)
    })
}

/// The one value of a stream.
fn streamed(input: &str) -> Got {
    let source = pieces(input).map(Ok::<_, ()>);
    only(
        partial_json_repair::parse_stream(source)
            .map(|item| item.map_err(|_| "refused"))
            .collect(),
    )
}

/// The one value of a stream whose caller may ask to see it while it arrives. An undamaged value
/// leaves at its own closer there, so `[1],2]` closed early is two values: the caller asked not to
/// wait for the comma.
fn viewed(input: &str) -> Got {
    let mut stream = AzaJsonStreamParser::new(AzaJsonParser::default());
    let mut items = Vec::new();
    for piece in pieces(input) {
        items.extend(stream.feed(piece));
    }
    items.extend(stream.end());
    only(
        items
            .into_iter()
            .map(|item| item.map_err(|_| "refused"))
            .collect(),
    )
}

fn only(items: Vec<Result<AzaJsonSuccess<'_, AzaJsonDocument<'_>>, &'static str>>) -> Got {
    let mut roots = items.into_iter();
    let first = roots.next().ok_or("nothing")??;
    if roots.any(|item| item.is_ok()) {
        return Err("more than one value");
    }
    let cut = first
        .completion
        .is_some_and(|completion| completion.cut.is_some());
    Ok((
        read(&canonical_of(&first.value).replace("#undef", "null")),
        cut,
    ))
}

/// Compares the wrong answers with the listed ones and reports both directions.
fn settle(section: &str, wrong: &BTreeSet<String>) {
    let path = concat!(env!("CARGO_MANIFEST_DIR"), "/tests/known_answers.txt");
    let listed = std::fs::read_to_string(path).unwrap_or_default();
    let head = format!("{section}: ");
    if std::env::var("KNOWN_ANSWERS").is_ok_and(|mode| mode == "write") {
        let mut lines: BTreeSet<_> = listed
            .lines()
            .filter(|line| !line.starts_with(&head))
            .map(str::to_owned)
            .collect();
        lines.extend(wrong.iter().map(|name| format!("{head}{name}")));
        let mut text = String::new();
        for line in lines {
            text.push_str(&line);
            text.push('\n');
        }
        std::fs::write(path, text).unwrap();
        return;
    }
    let listed: BTreeSet<_> = listed
        .lines()
        .filter_map(|line| line.strip_prefix(&head))
        .map(str::to_owned)
        .collect();
    let mut report = String::new();
    for name in wrong.difference(&listed) {
        writeln!(report, "newly wrong: {head}{name}").unwrap();
    }
    for name in listed.difference(wrong) {
        writeln!(report, "now right, delete its line: {head}{name}").unwrap();
    }
    assert!(report.is_empty(), "{report}");
}

fn showing() -> bool {
    std::env::var("KNOWN_ANSWERS").is_ok_and(|mode| mode == "show")
}

#[test]
fn damage_at_every_site_returns_the_original() {
    type Call = (&'static str, fn(&str) -> Got);
    let calls: [Call; 7] = [
        ("parse", |input| parse(input, false)),
        ("parse bytes", |input| parse(input, true)),
        ("parse UTF-16", |input| {
            let units: Vec<u16> = input.encode_utf16().collect();
            answer(
                &AzaJsonParser::default(),
                (&AzaJsonUtf16::new(&units)).into(),
            )
        }),
        ("repair", repair),
        ("parse marked bytes", |input| {
            let units = core::iter::once(0xFEFF).chain(input.encode_utf16());
            let bytes: Vec<u8> = units.flat_map(u16::to_le_bytes).collect();
            answer(&AzaJsonParser::default(), bytes.as_slice().into())
        }),
        ("stream", streamed),
        ("viewed stream", viewed),
    ];
    let mut wrong = BTreeSet::new();
    let mut total = 0;
    for &(kind, damage) in DAMAGE {
        let mut sites = 0;
        let mut right = [0; 7];
        for (name, document) in DOCUMENTS {
            let want = read(document);
            let tokens = tokens(document);
            for site in 0..tokens.len() {
                let Some(input) = damage(document, &tokens, site) else {
                    continue;
                };
                sites += 1;
                let cut = matches!(
                    kind,
                    "missing last closers" | "list closed behind each item but the last"
                );
                for (index, (call, run)) in calls.iter().enumerate() {
                    if *call == "viewed stream" && kind.starts_with("list closed") {
                        right[index] += 1;
                        continue;
                    }
                    let got = run(&input);
                    let problem = match &got {
                        Ok((answer, _)) if *answer != want => "wrong answer",
                        Ok((_, marked)) if *marked != cut => "wrong cut mark",
                        Ok(_) => {
                            right[index] += 1;
                            continue;
                        }
                        Err(problem) => problem,
                    };
                    let label = format!("{call} | {kind} | {name} | {}", tokens[site].at);
                    if showing() {
                        println!("{label} | {problem}\n  {input}\n  {got:?}");
                    }
                    wrong.insert(label);
                }
            }
        }
        assert!(sites > 0, "{kind} damages nothing");
        total += sites;
        println!(
            "{kind:28} {sites:4} parse {:4} bytes {:4} UTF-16 {:4} repair {:4} marked {:4} stream {:4} viewed {:4}",
            right[0], right[1], right[2], right[3], right[4], right[5], right[6]
        );
    }
    println!("inputs {total}, wrong calls {}", wrong.len());
    settle("damage", &wrong);
}

/// jsonrepair-rs's own test cases (0.2.7, MIT, `jsonrepair_cases.LICENSE`), as it publishes them:
/// the input and the JSON it expects. A third entry says why our answer differs; without one the
/// two must mean the same JSON.
#[test]
fn jsonrepair_cases_mean_the_same_or_say_why_not() {
    let cases: Vec<Vec<Option<String>>> =
        serde_json::from_str(include_str!("jsonrepair_cases.json")).unwrap();
    let mut report = String::new();
    for case in &cases {
        let input = case[0].as_deref().unwrap();
        let expected = case[1].as_deref().map(read);
        let got = repair(input).map(|(answer, _)| answer);
        let same = got.as_ref().ok() == expected.as_ref();
        let reason = case.get(2).and_then(Option::as_deref);
        if same == reason.is_some() {
            writeln!(
                report,
                "{input:?}\n  got  {got:?}\n  want {expected:?}, {reason:?}"
            )
            .unwrap();
        }
    }
    assert!(report.is_empty(), "{report}");
}

/// One bare word in brackets is how people write an index, a link or a placeholder, so within a
/// sentence it is no value and never hides the JSON after it. Alone it is a list.
#[test]
fn one_word_in_brackets_within_a_sentence_is_prose() {
    for prose in [
        "use arr[i] here",
        "see [note] below",
        "a [link](http://x.y) here",
        "[link](http://x.y)",
        "from [[note]] on",
        "if (x) {return} then",
        "set {name} to 1",
        "match /[a-z]_/ twice",
    ] {
        assert!(parse(prose, false).is_err(), "{prose}");
        let input = format!("{prose} {{\"a\":1}} end");
        for got in [
            parse(&input, false),
            parse(&input, true),
            repair(&input),
            streamed(&input),
        ] {
            assert_eq!(got.unwrap().0, read(r#"{"a":1}"#), "{input}");
        }
    }
    for (input, value) in [
        ("[note]", r#"["note"]"#),
        ("Tags: [foo, bar]", r#"["foo","bar"]"#),
        ("Tag: [\"foo\"] it is", r#"["foo"]"#),
        ("got {name: 1} back", r#"{"name":1}"#),
        ("```\n[note]\n```", r#"["note"]"#),
    ] {
        assert_eq!(parse(input, false).unwrap().0, read(value), "{input}");
    }
}

/// Every value finished before the end must be returned, nothing may be invented, and the outcome
/// must say the input stopped early.
#[test]
fn a_cut_at_every_byte_keeps_what_was_finished() {
    let mut wrong = BTreeSet::new();
    for (name, document) in DOCUMENTS {
        let whole = read(document);
        let tokens = tokens(document);
        for end in (1..document.len()).filter(|&end| document.is_char_boundary(end)) {
            let input = &document[..end];
            let finished = tokens
                .iter()
                .filter(|token| matches!(token.role, Role::Text | Role::Word) && token.end < end)
                .count();
            // The text of the value cut, but for marks at its end that may belong to the document and an
            // escape without its end.
            let open = tokens
                .iter()
                .find(|token| token.role == Role::Text && token.at < end && end < token.end);
            let arrived = open.map_or_else(String::new, |token| {
                let text = &document[token.at..end];
                let slashes = text.len() - text.trim_end_matches('\\').len();
                let Answer::Text(text) = read(&format!("{}\"", &text[..text.len() - slashes % 2]))
                else {
                    panic!("{text}")
                };
                let marks = |c: char| c.is_whitespace() || ",}]'\"".contains(c);
                text.trim_end_matches(marks).to_owned()
            });
            for (call, got) in [
                ("parse", parse(input, false)),
                ("parse bytes", parse(input, true)),
                ("repair", repair(input)),
                ("stream", streamed(input)),
                ("viewed stream", viewed(input)),
            ] {
                let problem = match &got {
                    Ok((answer, _)) if !answer.begins(&whole) => "invented",
                    Ok((answer, _)) if answer.scalars() < finished => "lost",
                    Ok((_, false)) => "not marked as cut",
                    Ok((answer, _)) if !answer.last_text().starts_with(&arrived) => "lost text",
                    Ok(_) => continue,
                    Err(problem) => problem,
                };
                let label = format!("{call} | {name} | {end}");
                if showing() {
                    println!("{label} | {problem}\n  {input}\n  {got:?}");
                }
                wrong.insert(label);
            }
        }
    }
    println!("wrong cut calls {}", wrong.len());
    settle("cut", &wrong);
}

/// The check itself must see each way an answer can be wrong.
#[test]
fn the_comparison_sees_loss_invention_order_and_repeats() {
    let right = read(r#"{"a":1,"b":["x","y"]}"#);
    for wrong in [
        r#"{"a":1}"#,
        r#"{"a":1,"b":["x"]}"#,
        r#"{"a":1,"b":["x","y"],"c":2}"#,
        r#"{"b":["x","y"],"a":1}"#,
        r#"{"a":1,"a":1,"b":["x","y"]}"#,
        r#"{"a":"1","b":["x","y"]}"#,
    ] {
        assert_ne!(read(wrong), right, "{wrong}");
    }
    assert!(read(r#"{"a":1,"b":["x"]}"#).begins(&right));
    for wrong in [
        r#"{"b":["x"]}"#,
        r#"{"a":2}"#,
        r#"{"a":1,"b":["z"]}"#,
        r#"{"a":1,"b":["x","y"],"c":2}"#,
    ] {
        assert!(!read(wrong).begins(&right), "{wrong}");
    }
}

/// Damage met in real output that no single edit of a valid document makes, with the document its
/// writer meant. The last field says whether the text shows it ended there.
const NAMED: &[(&str, &str, bool)] = &[
    ("\u{feff}```json\n{\"a\":1}\n```", r#"{"a":1}"#, true),
    ("[...,7,8,9]", "[7,8,9]", true),
    (r#"{"a":[+1,+2]"#, r#"{"a":[1,2]}"#, false),
    ("[7,...,9]", "[7,9]", true),
    ("[7,8,...]", "[7,8]", true),
    (r#"{...,"a":1}"#, r#"{"a":1}"#, true),
    (r#"{"a":1,...}"#, r#"{"a":1}"#, true),
    // Separators.
    ("[1,,2]", "[1,2]", true),
    ("[1 2]", "[1,2]", true),
    (r#"{"a":1,}"#, r#"{"a":1}"#, true),
    (r#"{"a" = 1}"#, r#"{"a":1}"#, true),
    (r#"{"a" => 1}"#, r#"{"a":1}"#, true),
    (r#"{"args" = {"b":[1]}}"#, r#"{"args":{"b":[1]}}"#, true),
    // Two complete literals are two values: neither word can continue into the other.
    ("[true false]", "[true,false]", true),
    // Closers.
    (r#"{"a":[1}"#, r#"{"a":[1]}"#, true),
    (r#"{"x":1,"none":[}}"#, r#"{"x":1,"none":[]}"#, true),
    // A comma promises an item and the input ends, so the text may go on.
    (r#"{"id":1,"a":[1,2,}"#, r#"{"id":1,"a":[1,2]}"#, false),
    // Where a string starts and ends.
    (
        "{\"query\":`cheap flights, Rome`}",
        r#"{"query":"cheap flights, Rome"}"#,
        true,
    ),
    (r#"{"a":foo","b":"bar"}"#, r#"{"a":"foo","b":"bar"}"#, true),
    (r#"{"a":foo}"#, r#"{"a":"foo"}"#, true),
    (r#"["a,"b"]"#, r#"["a","b"]"#, true),
    (r#"{"a":["x","y],"b":2}"#, r#"{"a":["x","y"],"b":2}"#, true),
    (r#"["a',b" x]"#, r#"["a',b","x"]"#, true),
    (r#"[\"hello\"]"#, r#"["hello"]"#, true),
    (r#"[\\\"hello\\\", 1]"#, r#"["hello",1]"#, true),
    (
        r#"["x","y near me','z near me']"#,
        r#"["x","y near me","z near me"]"#,
        true,
    ),
    (r#"{"a":"v', 'n": 42}"#, r#"{"a":"v","n":42}"#, true),
    (
        "{\"a\": \"x\n \"k\\\"y\": 1}",
        r#"{"a":"x","k\"y":1}"#,
        true,
    ),
    (
        "{\"a\": \"x\n// note\n \"b\": 1}",
        r#"{"a":"x","b":1}"#,
        true,
    ),
    (
        "{\"a\": \"x\n/* a **b */ \"b\": 1}",
        r#"{"a":"x","b":1}"#,
        true,
    ),
    ("{\"a\": \"open\n  }", r#"{"a":"open"}"#, true),
    // A key that got no value still shows that this is data.
    (r#"{"invalid": }"#, "{}", true),
    // An escape outside a string.
    (r#"{"a":\[1,2\]\}"#, r#"{"a":[1,2]}"#, true),
    // A call around the document or around one value.
    ("callback({})", "{}", true),
    ("callback([])", "[]", true),
    (r#"{"id":ObjectId("5f1")}"#, r#"{"id":"5f1"}"#, true),
    // Unusual spaces.
    ("{\"a\":\u{180e}\"foo\"}", r#"{"a":"foo"}"#, true),
    ("{a\u{b}:1\u{c}}", r#"{"a":1}"#, true),
];

#[test]
fn named_damage_returns_what_its_writer_meant() {
    let mut wrong = String::new();
    for &(input, meant, whole) in NAMED {
        let meant = read(meant);
        for (call, got) in [
            ("parse", parse(input, false)),
            ("bytes", parse(input, true)),
            ("repair", repair(input)),
        ] {
            let expected = Ok((meant.clone(), !whole));
            if got != expected {
                writeln!(wrong, "{call} {input}\n  got  {got:?}\n  want {expected:?}").unwrap();
            }
        }
    }
    assert!(wrong.is_empty(), "{wrong}");
}

/// A longer input of the same damage may cost only as much more as it is longer. Each shape makes
/// one decision look ahead or back over the text; a decision that reads the rest of the input
/// every time costs sixteen times more on four times the input.
#[test]
fn damage_costs_in_proportion_to_its_length() {
    let shapes: &[(&str, &str)] = &[
        ("[", "`a,"),
        ("[", "f(a,"),
        ("[", "\"a\" b,"),
        ("[", "\"a,\"b\","),
        ("[", "[1}"),
        ("[", "{"),
        ("{", "\"a\":["),
        ("{\"a\":[", "}"),
        ("{\"a\":[[1]", "],[2]"),
        ("[", "\\\"a,"),
        ("[", "'a' b "),
        ("{", "a:b \"c\" "),
        ("[", "\u{201c}a,"),
        ("[", "1 /* "),
        ("{\"a\":\"", "x \"b\":c "),
        ("{\"a\":\"", "x', "),
        ("[1]", ",[2]]"),
        ("", "[[1]] x "),
    ];
    let cost = |start: &str, part: &str, bytes: usize| {
        let input = format!("{start}{}", part.repeat(bytes / part.len()));
        (0..3)
            .map(|_| {
                let clock = std::time::Instant::now();
                let _ = core::hint::black_box(AzaJsonParser::default().parse(input.as_str()));
                clock.elapsed()
            })
            .min()
            .unwrap()
    };
    let mut slow = String::new();
    for &(start, part) in shapes {
        let (short, long) = (cost(start, part, 8 << 10), cost(start, part, 32 << 10));
        if showing() {
            let longest = cost(start, part, 128 << 10);
            println!("{start}{part}…: {short:?}, then {long:?}, then {longest:?}");
        }
        // A busy machine stretches one reading, never every one.
        let again = || cost(start, part, 32 << 10) > cost(start, part, 8 << 10) * 9;
        if long > short * 9 && (0..5).all(|_| again()) {
            writeln!(
                slow,
                "{start}{part}…: {short:?}, then {long:?} on four times the text"
            )
            .unwrap();
        }
    }
    assert!(slow.is_empty(), "{slow}");
}
