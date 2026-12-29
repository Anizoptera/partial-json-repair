//! What was changed, refused or lost while recovering a value.
//!
//! The Rust half of `src/types.ts`'s reporting vocabulary. Nothing here is prose: every tag is an
//! enum, because English is a formatter's job at the edge and a caller branching on wording is a
//! caller whose code breaks when the wording improves.
//!
//! **Every canonical form here spells a JavaScript OBJECT LITERAL, field order included.** The
//! contract corpus compares `canonical()` of the JavaScript result, and `canonical()` walks
//! `Object.keys`, which is insertion order — so the order the fields are written below is part of
//! the contract, not a layout choice. It was read off the recorded rows rather than off the
//! TypeScript type, which declares the fields but not their order.

use alloc::string::String;
use alloc::vec::Vec;
#[cfg(any(test, feature = "conformance"))]
use core::fmt::Write as _;

#[cfg(any(test, feature = "conformance"))]
use crate::canonical::{AzaJsonCanonical, write_f64, write_str};
use crate::value::AzaJsonString;

#[cfg(feature = "report")]
pub(crate) mod totals;

/// Every repair a caller may govern individually.
///
/// A disabled repair must still be recognized so the caller learns why the result was refused.
/// Keep available data even on refusal. For example, a refused non-JSON literal keeps its spelling.
/// Optional interpretations such as [`Self::LeadingZeroNumber`] choose between readings instead.
/// Schema fits affect typed projection only.
///
/// Split from [`AzaJsonRepairKind`] rather than excluded from it, so "you cannot switch `dangerous-key`
/// off" is unrepresentable instead of merely documented: its policy is already richer than a
/// disposition — `keep`, `drop` or `reject` under `on_dangerous_key` — and a second control would be
/// a second way to say the same thing that could disagree with the first. It is also why
/// [`AzaJsonParseError::refused`] can only ever name a kind that HAS a switch.
#[derive(Clone, Copy, Debug, Eq, PartialEq)]
pub enum AzaJsonSwitchableRepair {
    // Structure the input opened and never closed. The parser finishes it.
    /// A string the text left open.
    UnclosedString,
    /// An object the text left open.
    UnclosedObject,
    /// An array the text left open.
    UnclosedArray,
    // Punctuation the input omitted or added.
    /// A comma before a closer.
    TrailingComma,
    /// A comma the input omitted between two members or elements.
    MissingComma,
    /// A colon the input omitted between a key and its value.
    MissingColon,
    // Spellings JSON forbids and models emit anyway.
    /// A string or key written with `'`.
    SingleQuote,
    /// A key written with no quotes at all.
    UnquotedKey,
    /// A string opened with one quote style and closed with the other.
    QuoteMismatch,
    /// A string that lost its closing quote at a line break or before a closer-and-comma run that
    /// structure opened by its own quote kind follows (`"x⏎ "b": 1`). The literal reading closes
    /// the string at that quote and invents members, so it is no honest alternative: off, the
    /// string is refused rather than read literally. Also where the next line is a whole object
    /// with another one or the end after it: the next record of a log whose string was cut.
    MissingQuote,
    /// A string ended at a line break that other structure follows (a closer, a bare-word key).
    /// Off by default: the break may be the string's own text, which the default keeps.
    GuessedStringEnd,
    /// A colon where a value begins (`{"a"::1}`, `[1,:2]`), removed. Read as text it became the
    /// invented string `":1"` at near-full confidence, a wrong value that looks right.
    ExtraColon,
    /// A container closed by the other shape of bracket — `[{"b":2]`. Named for what the input did,
    /// not for what was inferred: the object is not unclosed, it was closed by the wrong character.
    BracketMismatch,
    /// A `//` or `/* */` comment, which JSON has no syntax for.
    CommentRemoved,
    /// `undefined`, `NaN` or `Infinity` where a value belongs.
    NonJsonLiteral,
    /// An escape JSON does not define, or a `\u` with too few hex digits. The character it
    /// introduced is kept, which is what a model writing `\d` in a regex means.
    InvalidEscape,
    /// Unquoted text kept as a string — `{"a": foo}`, `{"a": @#$}` and `{"a": tru}` alike. ONE kind,
    /// and the name is true of all of them: the distinction between a broken word and non-word junk
    /// is about the input's characters, not about what the parser did, and the caller's action is
    /// identical either way.
    UnquotedString,
    /// A number JSON does not spell that way, beyond the three non-decimal bases below.
    InvalidNumber,
    /// `0xFF`.
    HexNumber,
    /// `0b1010`.
    BinaryNumber,
    /// `0o17`: the JavaScript and Python octal prefix.
    OctalNumber,
    /// `1_000`: one underscore between two digits, where JavaScript and Python both allow it.
    NumericSeparator,
    /// `0123` read as 123. Off by default: the reading deletes a zero for good (a postal code, an id),
    /// so the token otherwise keeps its source text.
    LeadingZeroNumber,
    /// A byte-order mark, which is an encoding declaration rather than content.
    BomRemoved,
    /// A key the input gave twice. Reports what the input did rather than changing how it is read.
    DuplicateKey,
    /// A member no reading could place, dropped with the loss recorded.
    DroppedMember,
    /// A complete JSON boolean or null token with noncanonical letter case.
    LiteralCase,
    /// Another language's null (`None`, `nil`, YAML's `~`), in any ASCII letter case.
    NullAlias,
    /// A decimal fraction without an integer digit, including signed forms.
    LeadingDotNumber,
    /// A decimal point with no digit after it (`5.`, `1.e2`); the counterpart of `LeadingDotNumber`.
    TrailingDotNumber,
    /// An explicit positive sign; may combine with another numeric spelling repair.
    LeadingPlusNumber,
    /// A backslash before structural punctuation between tokens.
    EscapedDelimiter,
    /// Non-JSON whitespace between tokens, preserved when it is part of a value.
    NonJsonWhitespace,
    /// Values joined by a comma touching the first, read as one array the source forgot to bracket
    /// (`1,2,3`, `{..},{..}`).
    MissingBrackets,
    /// A whole root that is one unquoted word (`Sorry`), one token that is no number (`1..5`), or an
    /// apostrophe string that never closes, kept as its text. Off by default: such a root holds no
    /// JSON evidence, so it is refused with the text recovered rather than handed over as clean data.
    UnquotedRootString,
    // Spellings other languages and documents use for a JSON construct (the TypeScript `quote-spelling`
    // and value-form rules). Each is a switch so both packages can be compared under equal settings.
    /// Strings joined by `+` (`"x" + "y"`), as JavaScript source writes a long text: one string.
    StringConcatenation,
    /// A quote spelled other than `"` or `'`: typographic pairs, `\"` from a document pasted inside a
    /// string, `&quot;` from HTML, `"""` around a text. The string is read as if `"` had been written.
    ForeignQuote,
    /// `""` inside a string beside a space (`"he said ""hi"""`): one quote, as CSV escapes it.
    DoubledQuote,
    /// A quote inside a string left unescaped and read as text (`"he said "hi" ok"`): where the
    /// string ends is a guess.
    UnescapedQuote,
    /// A JavaScript string escape JSON lacks (`\x41`, `\v`, `\0`), or a backslash ending a line, which
    /// continues it.
    JavascriptEscape,
    /// An ellipsis (`...`) where a value belongs, which marks items left out: removed.
    EllipsisRemoved,
    /// A value wrapped in a call of one argument (`ObjectId("5f1")`, `new Date(1)`): the argument.
    WrapperCall,
    /// `(1, 2)` where a value belongs, as Python writes a tuple: an array.
    Tuple,
    /// Members written inside an array (`["a": 1, "b": 2]`): one object holds them.
    MembersInArray,
    /// A root object closed before its last members (`{"a":1}, "b":2}`): its `}` is dropped.
    PrematureClose,
    // Schema-guided fits. Only typed projection applies them (all on by default except the typo match): the
    // plain value never depends on a schema (a schema steers recovery, it never judges the input).
    /// An undeclared key read as the one declared field it equals after lowercasing and removing `_` and
    /// `-` (`userName` for `user_name`). The same letters, so no field is guessed. Two candidates match nothing.
    SchemaKeyAlias,
    /// An undeclared key of 4+ characters read as the one declared field one edit away (`nmae` for
    /// `name`). Off by default even with a schema: a typo match can put a value in a field the input
    /// never named (`prize` into `price`).
    SchemaKeyTypo,
    /// A numeric string read as a number, or an integral float as an integer, where the field wants
    /// one and the conversion loses nothing.
    SchemaNumberCast,
    /// A member the schema forbids (`additionalProperties: false`, a closed type), dropped. Members the
    /// schema allows are data and stay.
    SchemaExtraKey,
    /// Of several roots, the first in source order with no departure from the schema, taken instead of
    /// the first root when that one departs (a model that wrote a draft, then the answer).
    SchemaCandidate,
}

impl AzaJsonSwitchableRepair {
    /// The wire name, identical to the TypeScript union member.
    #[must_use]
    pub const fn as_str(self) -> &'static str {
        match self {
            Self::UnclosedString => "unclosed-string",
            Self::UnclosedObject => "unclosed-object",
            Self::UnclosedArray => "unclosed-array",
            Self::TrailingComma => "trailing-comma",
            Self::MissingComma => "missing-comma",
            Self::MissingColon => "missing-colon",
            Self::SingleQuote => "single-quote",
            Self::UnquotedKey => "unquoted-key",
            Self::QuoteMismatch => "quote-mismatch",
            Self::MissingQuote => "missing-quote",
            Self::GuessedStringEnd => "guessed-string-end",
            Self::ExtraColon => "extra-colon",
            Self::BracketMismatch => "bracket-mismatch",
            Self::CommentRemoved => "comment-removed",
            Self::NonJsonLiteral => "non-json-literal",
            Self::InvalidEscape => "invalid-escape",
            Self::UnquotedString => "unquoted-string",
            Self::InvalidNumber => "invalid-number",
            Self::HexNumber => "hex-number",
            Self::BinaryNumber => "binary-number",
            Self::OctalNumber => "octal-number",
            Self::NumericSeparator => "numeric-separator",
            Self::LeadingZeroNumber => "leading-zero-number",
            Self::BomRemoved => "bom-removed",
            Self::DuplicateKey => "duplicate-key",
            Self::DroppedMember => "dropped-member",
            Self::LiteralCase => "literal-case",
            Self::NullAlias => "null-alias",
            Self::LeadingDotNumber => "leading-dot-number",
            Self::TrailingDotNumber => "trailing-dot-number",
            Self::LeadingPlusNumber => "leading-plus-number",
            Self::EscapedDelimiter => "escaped-delimiter",
            Self::NonJsonWhitespace => "non-json-whitespace",
            Self::MissingBrackets => "missing-brackets",
            Self::UnquotedRootString => "unquoted-root-string",
            Self::StringConcatenation => "string-concatenation",
            Self::ForeignQuote => "foreign-quote",
            Self::DoubledQuote => "doubled-quote",
            Self::UnescapedQuote => "unescaped-quote",
            Self::JavascriptEscape => "javascript-escape",
            Self::EllipsisRemoved => "ellipsis-removed",
            Self::WrapperCall => "wrapper-call",
            Self::Tuple => "tuple",
            Self::MembersInArray => "members-in-array",
            Self::PrematureClose => "premature-close",
            Self::SchemaKeyAlias => "schema-key-alias",
            Self::SchemaKeyTypo => "schema-key-typo",
            Self::SchemaNumberCast => "schema-number-cast",
            Self::SchemaExtraKey => "schema-extra-key",
            Self::SchemaCandidate => "schema-candidate",
        }
    }

    /// Every kind, so a caller can name them all without this list being written twice.
    pub const ALL: [Self; 50] = [
        Self::UnclosedString,
        Self::UnclosedObject,
        Self::UnclosedArray,
        Self::TrailingComma,
        Self::MissingComma,
        Self::MissingColon,
        Self::SingleQuote,
        Self::UnquotedKey,
        Self::QuoteMismatch,
        Self::MissingQuote,
        Self::GuessedStringEnd,
        Self::ExtraColon,
        Self::BracketMismatch,
        Self::CommentRemoved,
        Self::NonJsonLiteral,
        Self::InvalidEscape,
        Self::UnquotedString,
        Self::InvalidNumber,
        Self::HexNumber,
        Self::BinaryNumber,
        Self::OctalNumber,
        Self::NumericSeparator,
        Self::LeadingZeroNumber,
        Self::BomRemoved,
        Self::DuplicateKey,
        Self::DroppedMember,
        Self::LiteralCase,
        Self::NullAlias,
        Self::LeadingDotNumber,
        Self::TrailingDotNumber,
        Self::LeadingPlusNumber,
        Self::EscapedDelimiter,
        Self::NonJsonWhitespace,
        Self::MissingBrackets,
        Self::UnquotedRootString,
        Self::StringConcatenation,
        Self::ForeignQuote,
        Self::DoubledQuote,
        Self::UnescapedQuote,
        Self::JavascriptEscape,
        Self::EllipsisRemoved,
        Self::WrapperCall,
        Self::Tuple,
        Self::MembersInArray,
        Self::PrematureClose,
        Self::SchemaKeyAlias,
        Self::SchemaKeyTypo,
        Self::SchemaNumberCast,
        Self::SchemaExtraKey,
        Self::SchemaCandidate,
    ];

    /// The kind a wire name denotes, if it denotes one.
    ///
    /// Derived from [`as_str`](Self::as_str) rather than written as a second table, so the two
    /// cannot disagree about a name — a reverse table that drifts turns an unknown kind into a
    /// switch silently left ON, which is a wrong answer rather than a missing one.
    #[must_use]
    pub fn named(name: &str) -> Option<Self> {
        Self::ALL.into_iter().find(|kind| kind.as_str() == name)
    }
}

/// Every way the parser can alter what the input said.
///
/// **The single source of truth**: counts are `count by kind`, [`penalty`](RepairKind::penalty) is
/// keyed by it, and the conformance corpus records it. The package this was extracted from kept 17
/// hand-maintained counters beside the repairs and they could disagree, which is a defect one
/// enumeration cannot have.
///
/// A repair is NOT an error: the parse succeeded, and the caller is being told what it cost.
#[derive(Clone, Copy, Debug, Eq, PartialEq)]
pub enum AzaJsonRepairKind {
    /// One of the kinds a caller may govern individually.
    Switchable(AzaJsonSwitchableRepair),
    /// A key that can reach `Object.prototype` on the JavaScript side. Governed by
    /// `on_dangerous_key` rather than by a switch, which is why it sits outside
    /// [`AzaJsonSwitchableRepair`].
    DangerousKey,
    /// A member or item nested past `max_depth`, dropped whole: a `null` or `{}` stand-in is a value
    /// the input never spelled. Decided by `max_depth` and `fail_fast`, so no switch governs it.
    DepthCut,
    /// A root token longer than `max_scalar`, dropped whole: its prefix is a different value.
    ScalarCut,
    /// A doubtful quote or line break inside a string read as content, because deciding it would
    /// have held its replay source past `max_buffer`. Nothing is dropped; only the reading "the
    /// string ended there" is given up.
    ReplayCut,
    /// A stream member past `max_retained`, dropped whole as `depth-cut` is, so later members still
    /// recover. Only `fail_fast` makes the storage cut terminal.
    RetainedCut,
    /// An opted-in text filter removed hidden characters or replaced an unpaired surrogate.
    UnsafeText,
}

impl AzaJsonRepairKind {
    /// Whether a reached limit made this repair, giving up input the value would otherwise hold.
    #[must_use]
    pub const fn is_limit_cut(self) -> bool {
        matches!(
            self,
            Self::DepthCut | Self::ScalarCut | Self::ReplayCut | Self::RetainedCut
        )
    }

    /// The wire name, identical to the TypeScript union member.
    #[must_use]
    pub const fn as_str(self) -> &'static str {
        match self {
            Self::Switchable(kind) => kind.as_str(),
            Self::DangerousKey => "dangerous-key",
            Self::DepthCut => "depth-cut",
            Self::ScalarCut => "scalar-cut",
            Self::ReplayCut => "replay-cut",
            Self::RetainedCut => "retained-cut",
            Self::UnsafeText => "unsafe-text",
        }
    }

    /// How much this repair costs `confidence`, as a fraction of remaining certainty.
    ///
    /// **Formatting repairs are free, and that is the whole design.** A trailing comma, a single
    /// quote or a comment says the input was sloppy, not that anything was GUESSED — the value is
    /// exactly what the author wrote. Only repairs that invented, dropped or reinterpreted data
    /// reduce confidence.
    #[must_use]
    pub const fn penalty(self) -> f64 {
        use AzaJsonSwitchableRepair as S;
        match self {
            // Something was manufactured to close a structure the input left open.
            Self::Switchable(
                S::UnclosedString
                | S::UnclosedObject
                | S::UnclosedArray
                // A string end placed where the source wrote none.
                | S::MissingQuote
                | S::GuessedStringEnd
                // A guess about which field, or which root, the author meant.
                | S::SchemaKeyTypo
                | S::SchemaCandidate,
            ) => 0.1,
            // Data was LOST, which a consumer most needs to know about.
            Self::Switchable(S::DuplicateKey | S::DroppedMember)
            | Self::DangerousKey
            | Self::DepthCut
            | Self::ScalarCut
            | Self::RetainedCut => 0.1,
            // Free: nothing was guessed, so nothing is less certain.
            Self::Switchable(
                S::TrailingComma
                | S::SingleQuote
                | S::CommentRemoved
                | S::BomRemoved
                | S::EscapedDelimiter
                | S::NonJsonWhitespace
                // Digit grouping is layout: `1_000` and `1000` name one number.
                | S::NumericSeparator
                // The value is what the author wrote; only its type or an unwanted member changed.
                | S::SchemaNumberCast
                | S::SchemaExtraKey,
            ) => 0.0,
            // Punctuation was inferred, or a token reinterpreted rather than invented. `replay-cut`
            // is the `quote-mismatch` guess taken the other way because a limit forced a verdict.
            Self::Switchable(_) | Self::ReplayCut | Self::UnsafeText => 0.03,
        }
    }
}

/// Which alphabet an offset counts. A string's offsets are UTF-16 code units because that is what a
/// JavaScript caller indexes their own string with; a byte view's are bytes.
#[derive(Clone, Copy, Debug, Eq, PartialEq)]
pub enum AzaJsonUnit {
    /// UTF-16 code units, as a JavaScript string is measured.
    Utf16,
    /// Bytes, as a caller's byte view is measured.
    Byte,
}

/// Where something sits in the input the caller handed us.
///
/// The offset counts the units that input is made of, so it indexes the caller's own data without a
/// second representation. `chunk` says which chunk the offset indexes: chunks may switch between
/// text and bytes, so an offset means nothing without the chunk it belongs to, and it is absent for
/// a one-shot parse where there is only one source.
///
/// The chunk is stored as its index plus one (0 for none), read through [`Self::chunk`]: an
/// `Option<usize>` field made a position 32 bytes and a span 64, so every selected match either
/// carried 64 inline bytes or allocated a box for them (a malloc per match, `get-stop:transcript`
/// B/A 1.14); at 24 bytes a span rides inline. A stream never counts `usize::MAX` chunks (each
/// chunk is a fed call), so the plus one cannot wrap.
#[derive(Clone, Copy, Eq, PartialEq)]
pub struct AzaJsonPosition {
    /// Offset in `unit`, local to `chunk` when there is one.
    pub offset: usize,
    /// The alphabet `offset` counts.
    pub unit: AzaJsonUnit,
    chunk: usize,
}

impl AzaJsonPosition {
    /// A position at `offset` units of `unit`, inside stream chunk `chunk` (`None` for one-shot input).
    #[inline]
    #[must_use]
    pub const fn new(offset: usize, unit: AzaJsonUnit, chunk: Option<usize>) -> Self {
        Self {
            offset,
            unit,
            chunk: match chunk {
                Some(index) => index + 1,
                None => 0,
            },
        }
    }

    /// Which chunk of a stream, counted from 0. Absent for a one-shot parse.
    #[inline]
    #[must_use]
    pub const fn chunk(&self) -> Option<usize> {
        self.chunk.checked_sub(1)
    }

    /// Moves this position into stream chunk `chunk`.
    #[inline]
    pub const fn set_chunk(&mut self, chunk: Option<usize>) {
        *self = Self::new(self.offset, self.unit, chunk);
    }
}

impl core::fmt::Debug for AzaJsonPosition {
    fn fmt(&self, f: &mut core::fmt::Formatter<'_>) -> core::fmt::Result {
        f.debug_struct("AzaJsonPosition")
            .field("offset", &self.offset)
            .field("unit", &self.unit)
            .field("chunk", &self.chunk())
            .finish()
    }
}

#[cfg(any(test, feature = "conformance"))]
impl AzaJsonCanonical for AzaJsonPosition {
    fn write_canonical(&self, out: &mut String) {
        let _ = write!(out, "{{\"offset\":{},\"unit\":\"", self.offset);
        out.push_str(match self.unit {
            AzaJsonUnit::Utf16 => "utf16",
            AzaJsonUnit::Byte => "byte",
        });
        out.push('"');
        if let Some(chunk) = self.chunk() {
            let _ = write!(out, ",\"chunk\":{chunk}");
        }
        out.push('}');
    }
}

/// Half-open `[start, end)` in the source.
#[derive(Clone, Copy, Debug, Eq, PartialEq)]
pub struct AzaJsonSpan {
    /// First unit of the value.
    pub start: AzaJsonPosition,
    /// One past its last unit.
    pub end: AzaJsonPosition,
}

#[cfg(any(test, feature = "conformance"))]
impl AzaJsonCanonical for AzaJsonSpan {
    fn write_canonical(&self, out: &mut String) {
        out.push_str("{\"start\":");
        self.start.write_canonical(out);
        out.push_str(",\"end\":");
        self.end.write_canonical(out);
        out.push('}');
    }
}

/// One step of a path from a root down to a value: an object key or an array index.
#[derive(Clone, Debug, Eq, PartialEq)]
pub enum AzaJsonPathStep<'a> {
    /// An object member's key.
    Key(AzaJsonString<'a>),
    /// An array element's index.
    Index(usize),
}

#[cfg(any(test, feature = "conformance"))]
impl AzaJsonCanonical for AzaJsonPathStep<'_> {
    fn write_canonical(&self, out: &mut String) {
        match self {
            Self::Key(key) => key.write_canonical(out),
            Self::Index(at) => {
                let _ = write!(out, "{at}");
            }
        }
    }
}

/// Where a value sits in its root: keys and indexes from the root down. Empty at the root.
pub type AzaJsonSourcePath<'a> = Vec<AzaJsonPathStep<'a>>;

/// What kind of thing the end of the source cut.
#[derive(Clone, Copy, Debug, Eq, PartialEq)]
pub enum AzaJsonCutKind {
    /// A string still open: the value holds every character the source wrote.
    String,
    /// A number touching the end: valid as written, though more digits may have followed.
    Number,
    /// A literal the end cut short (`tru`, `nul`, `Infi`), shown as the value it most likely spells,
    /// with `text` holding the source spelling: later input may still turn it into another word.
    Literal,
    /// The item at `path` was started or named but never written, so the value leaves it out.
    Missing,
    /// The missing item's unfinished source was discarded under a storage bound.
    Discarded,
    /// The source stopped between items of the container at `path`.
    Between,
}

impl AzaJsonCutKind {
    /// The wire name, identical to the TypeScript union member.
    #[must_use]
    pub const fn as_str(self) -> &'static str {
        match self {
            Self::String => "string",
            Self::Number => "number",
            Self::Literal => "literal",
            Self::Missing => "missing",
            Self::Discarded => "discarded",
            Self::Between => "between",
        }
    }
}

/// Where the source ended inside a value.
///
/// Text is written front to back, so a value has at most one cut, and every container on `path` may
/// be missing later items. Recorded by the reader that met the end, never by lexing the source
/// again: one mechanism decides what the bytes mean.
#[derive(Clone, Debug, Eq, PartialEq)]
pub struct AzaJsonCut {
    /// Where the cut sits: the cut item for `string`, `number` and `missing`, the open container
    /// for `between`.
    pub path: AzaJsonSourcePath<'static>,
    /// What the end cut.
    pub kind: AzaJsonCutKind,
    /// The unfinished token the value leaves out (`tru`, a half `\u00`, a partial key in its own
    /// quote); never a delimiter. `None` rather than empty, so a caller tests it plainly. Only
    /// withheld token text is kept, never intervening layout, so a stream holding a cut retains no
    /// unbounded run of spaces or comments.
    pub text: Option<String>,
}

#[cfg(any(test, feature = "conformance"))]
impl AzaJsonCanonical for AzaJsonCut {
    fn write_canonical(&self, out: &mut String) {
        out.push_str("{\"path\":");
        write_list(&self.path, out);
        out.push_str(",\"kind\":");
        write_str(self.kind.as_str(), out);
        if let Some(text) = &self.text {
            out.push_str(",\"text\":");
            write_str(text, out);
        }
        out.push('}');
    }
}

impl AzaJsonPathStep<'_> {
    /// Detaches from the source. See [`crate::value::AzaJson::into_owned`].
    #[must_use]
    pub fn into_owned(self) -> AzaJsonPathStep<'static> {
        match self {
            Self::Key(k) => AzaJsonPathStep::Key(k.into_owned()),
            Self::Index(at) => AzaJsonPathStep::Index(at),
        }
    }
}

/// Writes a list of canonical values as a JSON array, which is how every list in a report is spelled.
#[cfg(any(test, feature = "conformance"))]
pub(crate) fn write_list(items: &[impl AzaJsonCanonical], out: &mut String) {
    out.push('[');
    for (at, item) in items.iter().enumerate() {
        if at > 0 {
            out.push(',');
        }
        item.write_canonical(out);
    }
    out.push(']');
}

/// A single alteration, located in the SOURCE and inside the VALUE, so a caller can act on either.
#[derive(Clone, Debug, PartialEq)]
pub struct AzaJsonRepair<'a> {
    /// What was altered.
    pub kind: AzaJsonRepairKind,
    /// Where in the source, so the caller can show a user what was changed.
    pub at: AzaJsonPosition,
    /// Where inside the value. Empty at the root.
    pub path: AzaJsonSourcePath<'a>,
    /// WHICH top-level value this belongs to, counted from 0 across the whole parse or stream. A
    /// streaming consumer has already rendered value 0 by the time value 1 is repaired; without this
    /// it cannot tell which rendered object to annotate.
    pub value_index: usize,
}

impl AzaJsonRepair<'_> {
    /// Detaches from the source. See [`crate::value::AzaJson::into_owned`].
    #[must_use]
    pub fn into_owned(self) -> AzaJsonRepair<'static> {
        AzaJsonRepair {
            kind: self.kind,
            at: self.at,
            path: self
                .path
                .into_iter()
                .map(AzaJsonPathStep::into_owned)
                .collect(),
            value_index: self.value_index,
        }
    }
}

/// A limit (or the internal cap standing in for an unset one) that cut content from a value, at its
/// first occurrence. `kind` is always a limit cut: `DepthCut`, `ScalarCut`, `ReplayCut` or
/// `RetainedCut`.
#[derive(Clone, Debug, Eq, PartialEq)]
pub struct AzaJsonLimited {
    /// Which limit cut.
    pub kind: AzaJsonRepairKind,
    /// Where in the source.
    pub at: AzaJsonPosition,
    /// Where inside the value. Empty at the root.
    pub path: AzaJsonSourcePath<'static>,
}

#[cfg(any(test, feature = "conformance"))]
impl AzaJsonCanonical for AzaJsonLimited {
    fn write_canonical(&self, out: &mut String) {
        out.push_str("{\"kind\":");
        write_str(self.kind.as_str(), out);
        out.push_str(",\"at\":");
        self.at.write_canonical(out);
        out.push_str(",\"path\":");
        write_list(&self.path, out);
        out.push('}');
    }
}

#[cfg(any(test, feature = "conformance"))]
impl AzaJsonCanonical for AzaJsonRepair<'_> {
    fn write_canonical(&self, out: &mut String) {
        out.push_str("{\"kind\":");
        write_str(self.kind.as_str(), out);
        out.push_str(",\"at\":");
        self.at.write_canonical(out);
        out.push_str(",\"path\":");
        write_list(&self.path, out);
        let _ = write!(out, ",\"valueIndex\":{}}}", self.value_index);
    }
}

/// Something recovery observed and could not accept as written.
///
/// What each means for the OUTCOME is decided elsewhere: `unparsable-span` and `dangerous-key` are
/// policy refusals, `depth-budget` is a limit, and `invalid-utf8` decides nothing because the bytes
/// were recovered with replacement characters.
#[derive(Clone, Copy, Debug, Eq, PartialEq)]
pub enum AzaJsonErrorKind {
    /// Nesting past `max_depth`.
    DepthBudget,
    /// A key that can reach `Object.prototype`, under a policy that refuses it.
    DangerousKey,
    /// Bytes that are not valid UTF-8, recovered with replacement characters.
    InvalidUtf8,
    /// A construct the configured policy does not accept.
    UnparsableSpan,
}

impl AzaJsonErrorKind {
    /// The wire name, identical to the TypeScript union member.
    #[must_use]
    pub const fn as_str(self) -> &'static str {
        match self {
            Self::DepthBudget => "depth-budget",
            Self::DangerousKey => "dangerous-key",
            Self::InvalidUtf8 => "invalid-utf8",
            Self::UnparsableSpan => "unparsable-span",
        }
    }
}

/// How much source a report quotes around an error, in UTF-16 code units on each side.
///
/// Bounded deliberately: the error budget defaults to 1000, and 1000 unbounded context strings is
/// the memory hazard, not the error count.
pub const CONTEXT_RADIUS: usize = 20;

/// One refusal, located in the source and inside the value.
///
/// Field order is the contract: it is the order the JavaScript object literal is built in, which is
/// the order `canonical()` walks. `refused` sits between `context` and `path` for that reason alone,
/// and is written even when absent — the JavaScript side sets the property to `undefined` rather
/// than omitting it, so the recorded string carries `"refused":#undef`.
#[derive(Clone, Debug, Eq, PartialEq)]
pub struct AzaJsonParseError<'a> {
    /// What kind of refusal this is.
    pub kind: AzaJsonErrorKind,
    /// Where in the source.
    pub at: AzaJsonPosition,
    /// 1-based line of `at`, for humans.
    pub line: usize,
    /// 1-based column of `at`, for humans.
    pub column: usize,
    /// Lossless source around `at`, bounded to [`CONTEXT_RADIUS`] units each side.
    pub context: AzaJsonString<'a>,
    /// The recovery this error is a refusal OF, when one was declined here.
    ///
    /// Every refusal reports as `unparsable-span`, so without this a caller who switched two kinds
    /// off learns that something at an offset was refused but not WHICH assumption about their input
    /// broke — the only thing they can act on. Absent where no recovery was declined: a stray closer
    /// or a second colon inside a container alters no value, so no kind names it.
    pub refused: Option<AzaJsonSwitchableRepair>,
    /// Where inside the recovered value recovery was when it refused.
    pub path: AzaJsonSourcePath<'a>,
    /// Top-level value this belongs to, counted from 0 across the parse or stream.
    pub value_index: usize,
}

impl AzaJsonParseError<'_> {
    /// Detaches from the source. See [`crate::value::AzaJson::into_owned`].
    #[must_use]
    pub fn into_owned(self) -> AzaJsonParseError<'static> {
        AzaJsonParseError {
            kind: self.kind,
            at: self.at,
            line: self.line,
            column: self.column,
            context: self.context.into_owned(),
            refused: self.refused,
            path: self
                .path
                .into_iter()
                .map(AzaJsonPathStep::into_owned)
                .collect(),
            value_index: self.value_index,
        }
    }
}

#[cfg(any(test, feature = "conformance"))]
impl AzaJsonCanonical for AzaJsonParseError<'_> {
    fn write_canonical(&self, out: &mut String) {
        out.push_str("{\"kind\":");
        write_str(self.kind.as_str(), out);
        out.push_str(",\"at\":");
        self.at.write_canonical(out);
        let _ = write!(out, ",\"line\":{},\"column\":{}", self.line, self.column);
        out.push_str(",\"context\":");
        self.context.write_canonical(out);
        out.push_str(",\"refused\":");
        match self.refused {
            Some(kind) => write_str(kind.as_str(), out),
            None => out.push_str("#undef"),
        }
        out.push_str(",\"path\":");
        write_list(&self.path, out);
        let _ = write!(out, ",\"valueIndex\":{}}}", self.value_index);
    }
}

/// What a report covers.
#[derive(Clone, Copy, Debug, Eq, PartialEq)]
pub enum AzaJsonScope {
    /// The whole candidate.
    All,
    /// The selected values and the recovery on the way to them.
    Selected,
}

/// What was changed, refused or lost while recovering a value.
///
/// Present on a result only when the caller asked for it, on success and failure alike. `counts` are
/// totals; `repairs` and `errors` hold at most `max_diagnostics` entries BETWEEN them, and
/// `entries_complete` says whether anything was left out. `confidence` is computed from EVERY
/// repair, retained or not, because a cap on what is stored must not raise the score.
#[derive(Clone, Debug, PartialEq)]
pub struct AzaJsonDiagnostics<'a> {
    /// The retained repairs, in the order they were made.
    pub repairs: Vec<AzaJsonRepair<'a>>,
    /// Retained decoder errors and policy refusals, in observation order.
    pub errors: Vec<AzaJsonParseError<'a>>,
    /// How many of each were MADE, retained or not.
    pub counts: AzaJsonCounts,
    /// Exact counts by kind, including omitted entries; storage follows the repair vocabulary.
    pub repairs_by_kind: Vec<(AzaJsonRepairKind, usize)>,
    /// Exact blocked occurrences per configured name, including omitted detail.
    pub blocked_keys: Vec<(AzaJsonString<'static>, usize)>,
    /// Whether every made entry is retained above.
    pub entries_complete: bool,
    /// False when a limit stopped recovery before the end of the input.
    pub scan_complete: bool,
    /// What the report covers.
    pub scope: AzaJsonScope,
    /// `∏(1 - penalty)` over every repair; 1 is untouched input.
    pub confidence: f64,
    /// Extents of the roots `parse_many` would deliver after this one, so a single-value verb's
    /// caller can see that the reply held a later answer (perhaps the model's correction). Capped
    /// by `max_diagnostics`; a cap that bites clears `entries_complete`. Empty on many-value items.
    pub later_values: Vec<AzaJsonSpan>,
    /// What reading the value against a schema found: `Some` only from `project_with`, `None` from
    /// every other verb. Behind the `schema` feature, so a build without it carries none of it.
    // Cargo may enable schemas for another caller. Keep its cold vectors out of ordinary report
    // storage; only an actual schema report pays for this allocation.
    #[cfg(feature = "schema")]
    pub schema: Option<alloc::boxed::Box<crate::schema::AzaJsonSchemaReport>>,
}

/// How many repairs and errors were made, retained or not.
#[derive(Clone, Copy, Debug, Default, Eq, PartialEq)]
pub struct AzaJsonCounts {
    /// Repairs made.
    pub repairs: usize,
    /// Refusals observed.
    pub errors: usize,
}

impl AzaJsonDiagnostics<'_> {
    /// Detaches from the source. See [`crate::value::AzaJson::into_owned`].
    #[must_use]
    pub fn into_owned(self) -> AzaJsonDiagnostics<'static> {
        AzaJsonDiagnostics {
            repairs: self
                .repairs
                .into_iter()
                .map(AzaJsonRepair::into_owned)
                .collect(),
            errors: self
                .errors
                .into_iter()
                .map(AzaJsonParseError::into_owned)
                .collect(),
            counts: self.counts,
            repairs_by_kind: self.repairs_by_kind,
            blocked_keys: self.blocked_keys,
            entries_complete: self.entries_complete,
            scan_complete: self.scan_complete,
            scope: self.scope,
            confidence: self.confidence,
            later_values: self.later_values,
            #[cfg(feature = "schema")]
            schema: self.schema,
        }
    }
}

#[cfg(any(test, feature = "conformance"))]
impl AzaJsonCanonical for AzaJsonDiagnostics<'_> {
    fn write_canonical(&self, out: &mut String) {
        out.push_str("{\"repairs\":");
        write_list(&self.repairs, out);
        out.push_str(",\"errors\":");
        write_list(&self.errors, out);
        let _ = write!(
            out,
            ",\"counts\":{{\"repairs\":{},\"errors\":{}}},\"entriesComplete\":{},\"scanComplete\":{},\"scope\":\"{}\",\"confidence\":",
            self.counts.repairs,
            self.counts.errors,
            self.entries_complete,
            self.scan_complete,
            match self.scope {
                AzaJsonScope::All => "all",
                AzaJsonScope::Selected => "selected",
            }
        );
        write_f64(self.confidence, out);
        out.push_str(",\"laterValues\":");
        write_list(&self.later_values, out);
        // A projected report adds the schema's three lists; every other report has none of the keys.
        #[cfg(feature = "schema")]
        if let Some(schema) = &self.schema {
            out.push_str(",\"departures\":");
            write_list(&schema.departures, out);
            out.push_str(",\"fits\":");
            write_list(&schema.fits, out);
            out.push_str(",\"unrecognized\":");
            write_list(&schema.unrecognized, out);
        }
        out.push('}');
    }
}

/// Adds a repair found after the scan (a schema fit) to `report` and rescores its confidence.
/// Reached only through a reporting diagnostics mode, so plain parsing keeps none of it.
#[cfg(all(feature = "report", feature = "schema"))]
pub(crate) fn add_repair(report: &mut AzaJsonDiagnostics<'_>, kind: AzaJsonRepairKind) {
    totals::add_kind(&mut report.repairs_by_kind, kind);
    report.counts.repairs += 1;
    report.confidence = totals::confidence_from_counts(&report.repairs_by_kind);
}

/// The report a failure that never reached a reader carries: nothing happened, and saying so is
/// what keeps a caller whose type promises a report from meeting `undefined` on one branch.
#[must_use]
#[cfg(feature = "report")]
pub fn clean_diagnostics<'a>() -> AzaJsonDiagnostics<'a> {
    AzaJsonDiagnostics {
        repairs: Vec::new(),
        errors: Vec::new(),
        counts: AzaJsonCounts::default(),
        repairs_by_kind: Vec::new(),
        blocked_keys: Vec::new(),
        entries_complete: true,
        scan_complete: true,
        scope: AzaJsonScope::All,
        confidence: 1.0,
        later_values: Vec::new(),
        #[cfg(feature = "schema")]
        schema: None,
    }
}
