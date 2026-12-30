//! How recovery read a damaged line, for the lines behind it that are damaged the same way.
//!
//! Whoever writes one record of a file without its bracket writes them all without it. Recovery starts
//! for each of them, and starting costs thirty times what the bytes of a short one do. So what it made
//! of a line is kept, and a line that differs from it only in plain digits and words gets the same
//! values with its own digits and words in them.
//!
//! Recovery alone decides: nothing here knows a repair. A line sets a precedent only where nothing that
//! recovery looked at behind it can differ for the next one: the line after it starts alike, and the
//! closers left in the text, which tell a mistyped one from a missing one, lead to the same reading
//! ([`super::recover::ClosersAsked`]).

use alloc::{boxed::Box, vec::Vec};

use super::{
    Doc, Kind, Val,
    recover::{Closers, Recovered},
};

/// A longer line costs so much to read that starting recovery hardly shows.
const LONGEST: usize = 1 << 10;
/// Files are damaged in few ways at a time.
const KEPT: usize = 4;
/// So much of the next line has to be the same: its bracket and most of its first key.
const HEAD: usize = 8;

/// What may differ between a line and its precedent.
#[derive(Clone, Copy, Debug, PartialEq)]
enum Differs {
    /// Digits that spell an integer, without its sign.
    Integer,
    /// Digits with a point among them.
    Fraction,
    /// Words within these quotes.
    Words(u8),
}

struct Gap {
    from: usize,
    to: usize,
    differs: Differs,
}

/// A value recovery made. The text of one that has any stands `payload` bytes into the line.
struct Made {
    val: Val,
    has_text: bool,
    /// How many gaps begin before its text, and whether it is the text of the next one.
    gaps: usize,
    differs: bool,
}

/// How far a text is what is looked for.
#[derive(Clone, Copy, Debug, PartialEq)]
pub(crate) enum Fit {
    No,
    /// As far as it arrived.
    Arriving,
    /// All of it is there, and how the next line begins tells whether it is over.
    Ended {
        /// So did a line break behind it.
        broken: bool,
    },
    /// All of it, up to here.
    Whole(usize),
}

struct Precedent {
    line: Box<[u8]>,
    gaps: Vec<Gap>,
    made: Vec<Made>,
    /// The closers left behind the line for which recovery reads it so; `None`: it did not ask.
    left: Option<(i64, i64)>,
    /// Closers minus openers in it.
    net: i64,
    /// How such a line fares while nothing stands behind it, and while a line break only does.
    ends: [End; 2],
}

/// What recovery does with a whole line before the next one begins.
#[derive(Clone, Copy)]
enum End {
    HandsOut,
    /// It waited, or was not asked. What stood in front of a line can have it wait too, so it is asked
    /// again: a few times, then each time that twice as many lines had waited.
    Waits {
        lines: u32,
    },
}

/// The precedents of one text or stream.
#[derive(Default)]
pub(crate) struct Precedents {
    kept: Vec<Precedent>,
    /// Which one gives way to the next.
    oldest: usize,
    /// How many lines recovery read. The first sets none, so text with one damaged line pays nothing.
    damaged: u32,
    /// How many lines to let pass before the next one is kept: doubled by each that nothing followed.
    wait: u32,
    backoff: u32,
    /// The closers left behind a place in the text, which the lines after it go on from.
    counted: Option<(usize, i64)>,
    /// Between that place and the next line stand none but undamaged values, which close what they open.
    level: bool,
    /// Which precedent recovery reads a line of now to tell whether it hands it out, in which of its `ends`.
    asked: Option<(usize, usize)>,
    /// How far each gap has moved what stands behind it in the line being read.
    moved: Vec<isize>,
}

#[cfg(test)]
std::thread_local! {
    /// Has recovery read every damaged line on this thread.
    static OFF: core::cell::Cell<bool> = const { core::cell::Cell::new(false) };
    /// How many lines were read as one before them was.
    static FOLLOWED: core::cell::Cell<usize> = const { core::cell::Cell::new(0) };
}

impl Precedents {
    /// The text is another one, or more of it arrived.
    pub(crate) fn text_changed(&mut self) {
        self.counted = None;
    }

    /// Other lines than those read here may stand in front of the next one.
    pub(crate) fn lines_begin(&mut self) {
        self.level = false;
    }

    /// Keeps what recovery made of a line, if that can tell how the next ones are read. Whether it did.
    #[inline]
    pub(crate) fn learn(&mut self, root: &Recovered, text: &[u8]) -> bool {
        self.damaged = self.damaged.saturating_add(1);
        let asked = self.asked.take();
        // A stream that hands out matches early lets go of the text in front of them, and the line with it.
        if text.get(root.extent.clone()).is_none() {
            return false;
        }
        if let Some((nth, end)) = asked {
            let (extent, moved) = (&root.extent, &mut self.moved);
            let same = self.kept[nth].fits(&text[extent.start..], moved)
                == Fit::Whole(extent.end - extent.start);
            if same && text[extent.end..].trim_ascii().is_empty() {
                self.kept[nth].ends[end] = End::HandsOut;
            }
        }
        if self.damaged < 2 {
            return false;
        }
        #[cfg(test)]
        if OFF.get() {
            return false;
        }
        if self.wait > 0 {
            self.wait -= 1;
            return false;
        }
        self.keep(root, text)
    }

    pub(crate) fn is_empty(&self) -> bool {
        self.kept.is_empty()
    }

    #[cold]
    fn keep(&mut self, root: &Recovered, text: &[u8]) -> bool {
        // One that is known already has nothing to add, and would forget how its lines end.
        let line = &text[root.extent.clone()];
        let known = |one: &Precedent| one.fits(line, &mut self.moved) == Fit::Whole(line.len());
        if self.kept.iter().any(known) {
            return false;
        }
        self.backoff = (self.backoff * 2 + 1).min(255);
        self.wait = self.backoff;
        let Some(precedent) = self.of(root, text) else {
            return false;
        };
        if self.kept.len() < KEPT {
            self.kept.push(precedent);
        } else {
            self.asked = None;
            self.kept[self.oldest] = precedent;
            self.oldest = (self.oldest + 1) % KEPT;
        }
        true
    }

    fn of(&mut self, root: &Recovered, text: &[u8]) -> Option<Precedent> {
        let extent = root.extent.clone();
        let line = text.get(extent.clone())?;
        let told = root.cut.is_none() && root.kept.is_none() && root.accepted;
        if !told
            || !matches!(line, [b'{' | b'[', ..])
            || root.doc.vals[0].tag & super::recover::UNBRACED != 0
            || line.len() > LONGEST
            || !root.log.is_silent()
            || !begins_line(text, extent.start)
        {
            return None;
        }
        // An escape is decoded where it stands, which moves the text behind it.
        if line
            .iter()
            .any(|b| matches!(b, b'\n' | b'\r' | b'\\' | 0x80..))
        {
            return None;
        }
        if !matches!(next_line(text, extent.end, head(line)), Fit::Whole(_)) || is_clean(line) {
            return None;
        }
        // Where a quote was lost, the text far behind the line decides what of it is a string.
        let quoted = |b: &u8| matches!(b, b'"' | b'\'' | b'`');
        let paired = line.iter().filter(|b| quoted(b)).count() % 2 == 0;
        if !(paired && crate::chars::strings_stand_apart(line, b"\"'", quoted)) {
            return None;
        }
        let doc = &root.doc;
        let before = extent.start.checked_sub(root.source.start)?;
        let keys = keys_of(doc);
        let (mut gaps, mut made) = (Vec::new(), Vec::with_capacity(doc.vals.len()));
        let mut behind = 0;
        for (at, &val) in doc.vals.iter().enumerate() {
            let kind = doc.kind(at);
            let mut one = Made {
                val,
                has_text: matches!(kind, Kind::Str | Kind::Number),
                gaps: gaps.len(),
                differs: false,
            };
            if super::holds_children(val.tag) {
                one.val.payload = (doc.next(at) - at) as u64;
            }
            if one.has_text {
                let from = (val.payload as usize).checked_sub(before)?;
                let to = from + (val.tag >> 8) as usize;
                // Text that stands elsewhere, or not as it was written, was made by recovery.
                if from < behind || line.get(from..to) != Some(doc.bytes(at)) {
                    return None;
                }
                (one.val.payload, behind) = (from as u64, to);
                let gap = if keys[at] {
                    None
                } else {
                    Gap::around(line, from, to, kind)
                };
                one.differs = gap.is_some();
                gaps.extend(gap);
            }
            made.push(one);
        }
        let left = if root.log.closers.is_empty() {
            None
        } else {
            let left = self.left_behind(text, extent.end);
            let holds = root
                .log
                .closers
                .hold(&text[root.source.start..], extent.end - root.source.start)?;
            if left < holds.0 || left > holds.1 {
                return None;
            }
            Some(holds)
        };
        self.level = false;
        let net = Closers::between(line, 0, line.len())?;
        Some(Precedent {
            net,
            ends: [End::Waits { lines: 0 }; 2],
            line: line.into(),
            gaps,
            made,
            left,
        })
    }

    /// Closers minus openers behind `at`, where a line ends.
    fn left_behind(&mut self, text: &[u8], at: usize) -> i64 {
        let counted = self.counted.filter(|&(from, _)| from <= at);
        let passed = counted.and_then(|(from, net)| {
            let passed = Closers::between(text, from, at)?;
            Some(net - passed)
        });
        let left = passed.unwrap_or_else(|| Closers::behind(text, at));
        self.counted = Some((at, left));
        left
    }

    /// Reads the line at `at` of `text` as one before it was: its values go behind `vals`, whose text
    /// counts from `origin`. Where its value ends; `None`: nothing like it was read.
    #[cold]
    pub(crate) fn read(
        &mut self,
        text: &[u8],
        (at, origin): (usize, usize),
        vals: &mut Vec<Val>,
    ) -> Option<usize> {
        for nth in 0..self.kept.len() {
            let (Fit::Whole(end), precedent) = (self.follows_one(nth, text, at), &self.kept[nth])
            else {
                continue;
            };
            let net = precedent.net;
            if let Some((least, most)) = precedent.left {
                if !self.level {
                    self.left_behind(text, at);
                    self.level = true;
                }
                let left = self.counted?.1 - net;
                if left < least || left > most {
                    return None;
                }
            }
            if let Some(counted) = &mut self.counted {
                *counted = (end, counted.1 - net);
            }
            self.kept[nth].write(at - origin, &self.moved, vals);
            (self.wait, self.backoff) = (0, 0);
            #[cfg(test)]
            FOLLOWED.set(FOLLOWED.get() + 1);
            return Some(end);
        }
        None
    }

    /// Whether the line at `at` is, or may become, one that is read as one before it was, and that is
    /// over. Some that nothing stands behind are no such lines, so that recovery tells whether they are.
    pub(crate) fn follows(&mut self, text: &[u8], at: usize) -> Fit {
        let mut all = Fit::No;
        self.asked = None;
        for nth in 0..self.kept.len() {
            match self.follows_one(nth, text, at) {
                Fit::Arriving if all == Fit::No => all = Fit::Arriving,
                Fit::No | Fit::Arriving => {}
                ended @ Fit::Ended { broken } => {
                    let end = usize::from(broken);
                    if let End::Waits { lines } = &mut self.kept[nth].ends[end] {
                        *lines = lines.saturating_add(1);
                        if *lines <= 4 || lines.is_power_of_two() {
                            self.asked = Some((nth, end));
                            return Fit::No;
                        }
                    }
                    all = ended;
                }
                whole @ Fit::Whole(_) => return whole,
            }
        }
        all
    }

    fn follows_one(&mut self, nth: usize, text: &[u8], at: usize) -> Fit {
        let precedent = &self.kept[nth];
        match precedent.fits(&text[at..], &mut self.moved) {
            Fit::Whole(_) if !begins_line(text, at) => Fit::No,
            Fit::Whole(len) => match next_line(text, at + len, head(&precedent.line)) {
                Fit::Whole(_) => Fit::Whole(at + len),
                Fit::Ended { broken }
                    if matches!(precedent.ends[usize::from(broken)], End::HandsOut) =>
                {
                    Fit::Whole(at + len)
                }
                other => other,
            },
            other => other,
        }
    }
}

impl Precedent {
    /// Whether `text` starts with a line like this one: how long it is. `moved`: how far each gap moves
    /// what stands behind it.
    fn fits(&self, text: &[u8], moved: &mut Vec<isize>) -> Fit {
        moved.clear();
        moved.push(0);
        let (mut fixed, mut at) = (0, 0);
        for gap in &self.gaps {
            let same = &self.line[fixed..gap.from];
            if !text[at..].starts_with(same) {
                return begun(same, &text[at..]);
            }
            at += same.len();
            match gap.differs.length(&text[at..]) {
                Fit::Whole(len) => at += len,
                other => return other,
            }
            fixed = gap.to;
            moved.push(at.cast_signed() - fixed.cast_signed());
        }
        let same = &self.line[fixed..];
        if !text[at..].starts_with(same) {
            return begun(same, &text[at..]);
        }
        Fit::Whole(at + same.len())
    }

    /// The values of a line that starts at `at` and [`Self::fits`].
    fn write(&self, at: usize, moved: &[isize], vals: &mut Vec<Val>) {
        vals.extend(self.made.iter().map(|made| {
            let mut val = made.val;
            if made.has_text {
                let by = moved[made.gaps];
                val.payload = (at + val.payload as usize).wrapping_add_signed(by) as u64;
                if made.differs {
                    let longer = moved[made.gaps + 1] - by;
                    val.tag = val.tag.wrapping_add_signed((longer as i64) << 8);
                }
            }
            val
        }));
    }
}

impl Gap {
    /// The value that is written as `line[from..to]`, if another could stand there.
    fn around(line: &[u8], from: usize, to: usize, kind: Kind) -> Option<Self> {
        let (from, differs) = if kind == Kind::Str {
            let quote = *line.get(from.checked_sub(1)?)?;
            if !matches!(quote, b'"' | b'\'') || line.get(to) != Some(&quote) {
                return None;
            }
            (from, Differs::Words(quote))
        } else {
            let from = from + usize::from(line[from] == b'-');
            let point = line[from..to].contains(&b'.');
            let differs = if point {
                Differs::Fraction
            } else {
                Differs::Integer
            };
            (from, differs)
        };
        (differs.length(&line[from..]) == Fit::Whole(to - from)).then_some(Self {
            from,
            to,
            differs,
        })
    }
}

impl Differs {
    /// How long what may stand here is at the start of `text`.
    #[inline]
    fn length(self, text: &[u8]) -> Fit {
        // So many digits lose nothing in any reading of a number.
        const DIGITS: usize = 15;
        let digits = |text: &[u8]| text.iter().take_while(|b| b.is_ascii_digit()).count();
        match self {
            Self::Words(quote) => match text.iter().position(|&b| !WORDS[usize::from(b)]) {
                None => Fit::Arriving,
                Some(len) if len > 0 && text[len] == quote => Fit::Whole(len),
                Some(_) => Fit::No,
            },
            Self::Integer | Self::Fraction => {
                let whole = digits(text);
                let (mut len, mut last) = (whole, whole);
                if self == Self::Fraction && text.get(whole) == Some(&b'.') {
                    last = digits(&text[whole + 1..]);
                    len += 1 + last;
                } else if self == Self::Fraction && whole < text.len() {
                    return Fit::No;
                }
                if len > DIGITS || whole > 1 && text[0] == b'0' {
                    Fit::No
                } else if len == text.len() {
                    Fit::Arriving
                } else if whole == 0 || last == 0 {
                    Fit::No
                } else {
                    Fit::Whole(len)
                }
            }
        }
    }
}

/// What no reading takes for anything but text.
const WORDS: [bool; 256] = {
    let mut words = [false; 256];
    let mut at = 0;
    while at < 128 {
        let byte = at as u8;
        words[at] =
            byte.is_ascii_alphanumeric() || matches!(byte, b' ' | b'_' | b'-' | b'.' | b'@');
        at += 1;
    }
    words
};

/// Whether `line` needs no precedent: recovery read it only for the damage in front of it.
fn is_clean(line: &[u8]) -> bool {
    let alone = super::Lines {
        first: true,
        behind: super::Behind::Nothing,
        apart: true,
        bare: None,
        max_depth: line.len(),
        budget: line.len(),
    };
    let mut values = alloc::collections::VecDeque::new();
    super::read_lines(line, alone, &mut values, None, None);
    !values.is_empty()
}

/// What the line behind another has to start with.
fn head(line: &[u8]) -> &[u8] {
    let first = line.iter().position(|&b| b == b':');
    &line[..first.unwrap_or(0).clamp(1, HEAD).min(line.len())]
}

fn begins_line(text: &[u8], at: usize) -> bool {
    let before = text[..at].iter().rev();
    let mut before = before.skip_while(|b| matches!(b, b' ' | b'\t'));
    matches!(before.next(), None | Some(b'\n'))
}

/// Whether the line ends at `at` and the next text starts with `head`, as far as it arrived.
fn next_line(text: &[u8], at: usize, head: &[u8]) -> Fit {
    let rest = &text[at..];
    let Some(blank) = rest
        .iter()
        .position(|b| !matches!(b, b' ' | b'\t' | b'\r' | b'\n'))
    else {
        return Fit::Ended {
            broken: rest.contains(&b'\n'),
        };
    };
    let next = &rest[blank..];
    let alike = next.starts_with(head) || head.starts_with(next);
    if alike && rest[..blank].contains(&b'\n') {
        Fit::Whole(at + blank)
    } else {
        Fit::No
    }
}

/// What `text`, which does not start with all of `same`, is of it.
fn begun(same: &[u8], text: &[u8]) -> Fit {
    if same.starts_with(text) {
        Fit::Arriving
    } else {
        Fit::No
    }
}

fn keys_of(doc: &Doc) -> Vec<bool> {
    let mut keys = alloc::vec![false; doc.vals.len()];
    for at in 0..doc.vals.len() {
        if doc.kind(at) == Kind::Object {
            let mut member = at + 1;
            for _ in 0..doc.len(at) {
                keys[member] = true;
                member = doc.next(member + 1);
            }
        }
    }
    keys
}

#[cfg(test)]
mod tests {
    use alloc::{format, string::String, vec::Vec};

    use super::{FOLLOWED, OFF};
    use crate::{AzaJsonDuplicateKeys, AzaJsonParser, AzaJsonStreamParser};

    /// `#` stands for an integer, `~` for a fraction, `@` for words.
    const RECORDS: &[&str] = &[
        r#"{"id":[#]}"#,
        r#"{"id":#}"#,
        r#"{"id":#,"name":"@"}"#,
        r#"{"name":"@","at":[~,~]}"#,
        r#"{"id":#,"user":{"name":"@","tags":["@","@"]},"ok":true}"#,
        r#"{"a":[{"b":#},{"b":#}],"c":null}"#,
        r#"[#,"@",{"x":~}]"#,
        r#"{"text":"@", "more": "@" }"#,
        r#"{'id':#,'name':'@'}"#,
        r#"{id:#,name:"@",ok:True}"#,
    ];
    const ODD: &[u8] = br#"{}[]:,"' 0a-/\("#;
    const BETWEEN: &[&str] = &["\n", "\n", "\n", "\n", "\r\n", "\n\n", " \n", ",\n", " "];

    struct Dice(u64);

    impl Dice {
        fn below(&mut self, n: usize) -> usize {
            self.0 ^= self.0 << 13;
            self.0 ^= self.0 >> 7;
            self.0 ^= self.0 << 17;
            usize::try_from(self.0 % n as u64).expect("small")
        }

        /// Never with a comma in front: whether the clean record before it is over at its closer rests on
        /// which reader takes that one.
        fn damaged(&mut self) -> String {
            let mut record = String::from(RECORDS[self.below(RECORDS.len())]).into_bytes();
            for _ in 0..1 + self.below(2) {
                let at = self.below(record.len());
                match self.below(4) {
                    0 => record.insert(at, ODD[self.below(ODD.len())]),
                    1 => record[at] = ODD[self.below(ODD.len())],
                    _ => drop(record.remove(at)),
                }
            }
            let record = String::from_utf8(record).expect("ASCII");
            String::from(record.trim_start().trim_start_matches(','))
        }

        fn filled(&mut self, record: &str) -> String {
            const WORDS: &[&str] = &[
                "x",
                "Ann",
                "null",
                "true",
                "id",
                "a long one, with more",
                "two words",
                "7",
                "a.b@c",
                "it's",
                "",
                "{}",
                "\u{e9}",
                "x: y",
                "2024-01-02",
                " ",
                "-",
                "name",
            ];
            let mut line = String::new();
            for c in record.chars() {
                match c {
                    '#' => {
                        let most = [10, 1000, 1 << 40][self.below(3)];
                        line += &format!("{}", self.below(most));
                    }
                    '~' => line += &format!("{}.{}", self.below(100), self.below(1000)),
                    '@' => line += WORDS[self.below(WORDS.len())],
                    c => line.push(c),
                }
            }
            line
        }
    }

    /// None with a later feed.
    fn came_in_time(got: &[Vec<String>], want: &[Vec<String>]) -> bool {
        let (mut given, mut due) = (0, 0);
        got.iter().zip(want).all(|(got, want)| {
            (given, due) = (given + got.len(), due + want.len());
            given >= due
        })
    }

    /// Read in blocks or byte by byte, closers come to the same from every place on.
    #[test]
    fn closers_are_counted_alike_in_blocks_and_in_bytes() {
        use crate::yy::recover::Closers;
        let mut dice = Dice(0x5bd1_e995);
        for _ in 0..400 {
            // Mostly words, so strings span blocks; odd bytes among them, so every state meets every edge.
            let odd = 2 + dice.below(12);
            let text: Vec<u8> = (0..dice.below(260))
                .map(|_| match dice.below(odd) {
                    0 => ODD[dice.below(ODD.len())],
                    1 => b"\"\\{}"[dice.below(4)],
                    _ => b'x',
                })
                .collect();
            for from in 0..=text.len() {
                let (mut at, mut inside, mut net) = (from, false, 0);
                while at < text.len() {
                    match (inside, text[at]) {
                        (true, b'\\') => at += 1,
                        (_, b'"') => inside = !inside,
                        (false, b'}' | b']') => net += 1,
                        (false, b'{' | b'[') => net -= 1,
                        _ => {}
                    }
                    at += 1;
                }
                assert_eq!(Closers::behind(&text, from), net, "{from} of {text:?}");
                let between = Closers::between(&text, from, text.len());
                assert_eq!(between, (!inside).then_some(net), "{from} of {text:?}");
            }
        }
    }

    /// A line read as one before it is what recovery makes of it, whatever stands around it. One that
    /// began like it and went on otherwise may come later: recovery then gets it in one piece, and waits
    /// longer for the closers behind it than when it read each piece as it came.
    #[test]
    fn lines_damaged_alike_are_read_as_recovery_reads_them() {
        let rounds = std::env::var("ROUNDS").map_or(6_000, |n| n.parse().expect("a number"));
        let parsers = [
            AzaJsonParser::default(),
            AzaJsonParser {
                duplicate_keys: AzaJsonDuplicateKeys::Resolve,
                ..AzaJsonParser::default()
            },
        ];
        let threads: Vec<_> = (0..8_u64)
            .map(|nth| {
                let parsers = parsers.clone();
                std::thread::spawn(move || {
                    let mut dice = Dice(0x9e37_79b9 + nth * 7919);
                    let (mut wrong, mut late) = (Vec::new(), 0);
                    for round in 0..rounds / 8 {
                        let parser = &parsers[round % parsers.len()];
                        let kinds: Vec<_> =
                            (0..1 + dice.below(3)).map(|_| dice.damaged()).collect();
                        let clean = RECORDS[dice.below(8)];
                        let mut text = String::new();
                        for _ in 0..4 + dice.below(12) {
                            let odd = dice.below(8) == 0;
                            let kind = if odd {
                                clean
                            } else {
                                &kinds[dice.below(kinds.len())]
                            };
                            text += &dice.filled(kind);
                            text += BETWEEN[dice.below(BETWEEN.len())];
                        }
                        if dice.below(6) == 0 {
                            text += ["}", "]]", "\"", "words", "}}}}}}"][dice.below(5)];
                        }
                        let (mut cuts, mut at, most) = (Vec::new(), 0, 1 + dice.below(120));
                        while at < text.len() {
                            let mut to = text.len().min(at + 1 + dice.below(most));
                            while !text.is_char_boundary(to) {
                                to += 1;
                            }
                            cuts.push(&text[at..to]);
                            at = to;
                        }
                        let read = |off: bool| {
                            OFF.set(off);
                            let whole: Vec<_> = parser
                                .parse_many(&*text)
                                .map(|item| format!("{item:?}"))
                                .collect();
                            let mut stream = AzaJsonStreamParser::new(parser.clone());
                            let mut fed: Vec<Vec<String>> = cuts
                                .iter()
                                .map(|cut| {
                                    stream.feed(*cut).map(|item| format!("{item:?}")).collect()
                                })
                                .collect();
                            fed.push(stream.end().map(|item| format!("{item:?}")).collect());
                            OFF.set(false);
                            (whole, fed)
                        };
                        let (got, want) = (read(false), read(true));
                        if got.0 != want.0 {
                            let at = got.0.iter().zip(&want.0).position(|(a, b)| a != b);
                            wrong.push(format!(
                                "whole {text:?}\n at {at:?}\n got {:?}\nwant {:?}",
                                at.map(|n| &got.0[n]),
                                at.map(|n| &want.0[n])
                            ));
                        } else if got.1.concat() == want.1.concat() {
                            late += usize::from(!came_in_time(&got.1, &want.1));
                        } else {
                            let at = got.1.iter().zip(&want.1).position(|(a, b)| a != b);
                            wrong.push(format!(
                                "as whole {}, whole itself {}, fed {cuts:?}\n at {at:?}\n got {:?}\nwant {:?}",
                                got.1.concat() == want.0,
                                want.1.concat() == want.0,
                                at.map(|n| &got.1[n]),
                                at.map(|n| &want.1[n])
                            ));
                        }
                    }
                    (wrong, late, FOLLOWED.get())
                })
            })
            .collect();
        let (mut wrong, mut late, mut followed) = (Vec::new(), 0, 0);
        for thread in threads {
            let (more, later, some) = thread.join().expect("a thread");
            wrong.extend(more);
            (late, followed) = (late + later, followed + some);
        }
        wrong.sort_by_key(String::len);
        let shown = wrong
            .iter()
            .take(6)
            .fold(String::new(), |all, one| all + one + "\n\n");
        assert!(
            wrong.is_empty(),
            "{} of {rounds}, {followed} followed\n{shown}",
            wrong.len()
        );
        assert!(late <= rounds / 5_000, "{late} of {rounds} came late");
        assert!(
            followed > rounds / 10,
            "too few lines followed another: {followed}"
        );
    }
}
