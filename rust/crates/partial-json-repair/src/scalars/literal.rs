//! What a bare word means as a literal value: the ONE table and ONE rule every reader calls
//! (recovery and the clean loop), so no two
//! readers can disagree on what a word is. Bytes in, because recovery's storage is WTF-8 and some
//! spellings (`∞`, the typographic minus `−`) are multibyte.
//!
//! The rule, after at most one leading sign, in any ASCII case:
//! - a word the input finished (a delimiter follows) is a literal only when it IS a form printers
//!   write ([`FORMS`]); `[tru, 1]` keeps `tru` as text, since guessing at a typo mid-input risks
//!   the worst failure here, a wrong value that looks right;
//! - a word the input ENDED inside ([`cut_literal`]) is a form's value once it reaches a form or a
//!   cut floor (`tru`, `Infi`), undecided while shorter (`tr`), and text otherwise: truncation is
//!   the one place a short form is evidence, not a guess, so only there is it read.
//!
//! A sign negates infinity, is ignored on NaN (printers write `-nan`) and makes any other word text.

use crate::AzaJsonSwitchableRepair;

/// A literal value: JSON's own, or one JSON has no spelling for. Split so a reader that stores only
/// the second kind holds a `NonJson` and can never be handed a JSON value.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub(crate) enum Literal {
    Null,
    Bool(bool),
    NonJson(NonJson),
}

impl Literal {
    /// Whether a leading sign may precede it: only a number takes one, and NaN and infinity are the
    /// numbers here (`-inf`, glibc's `-nan`); a signed `true` is no literal (`-true` is text).
    const fn takes_sign(self) -> bool {
        matches!(self, Self::NonJson(NonJson::NaN | NonJson::Infinity))
    }
}

/// A value JSON cannot spell. One type for every reader: a view reads it as a non-finite double or
/// `AzaJson::Undefined`, and every writer emits `null` for it, since writers emit strict JSON.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
#[repr(u8)]
pub(crate) enum NonJson {
    Undefined = 0,
    NaN = 1,
    Infinity = 2,
    NegInfinity = 3,
}

impl NonJson {
    /// The number it names, `None` for `undefined`.
    pub(crate) fn number(self) -> Option<f64> {
        match self {
            Self::Undefined => None,
            Self::NaN => Some(f64::NAN),
            Self::Infinity => Some(f64::INFINITY),
            Self::NegInfinity => Some(f64::NEG_INFINITY),
        }
    }

    /// The value stored under `tag` (a `NonJson as u8`); an unknown tag is a corrupt node. Only the
    /// sonic copy's node stores tags, and it exists only with `std`.
    pub(crate) fn from_tag(tag: u64) -> Self {
        match tag {
            0 => Self::Undefined,
            1 => Self::NaN,
            2 => Self::Infinity,
            _ => Self::NegInfinity,
        }
    }
}

/// A word read as a literal.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub(crate) struct LiteralRead {
    pub(crate) value: Literal,
    /// The repair the spelling itself is (`NullAlias` for `None`, `NonJsonLiteral` for `nan`,
    /// `LiteralCase` for `True`), `None` for JSON's own spelling in its own case, whole or cut.
    pub(crate) kind: Option<AzaJsonSwitchableRepair>,
    /// The end of input cut the word short of every form (`tru`, `Infi`): the value is shown and
    /// the cut (kind `Literal`) keeps the spelling, so the caller sees it was never written whole.
    pub(crate) cut: bool,
}

/// What a word the input ended inside may be. Streams hold a growing word exactly while this is
/// not `Text`, since a later byte may still make it a value.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub(crate) enum Cut {
    /// No form begins with it.
    Text,
    /// It begins a form but reaches no form or floor yet (`n`, `tr`, `-`): held back as `missing`.
    Undecided,
    Value(LiteralRead),
}

/// Every unsigned form of a literal value that real text carries into JSON. The admission test for a
/// row: some printer, serializer or model actually WRITES this text where a JSON value goes; a
/// spelling admitted only because a language can name the value in source code fails it. Case is
/// never listed: matching ignores ASCII case, because printers capitalise (C `%F` prints `NAN`,
/// `INF`) and models vary it (`True`, `NULL`). Signs are never listed: one leading sign is read for
/// every row alike. The report kind is derived, never stored (`read`).
///
/// Rejected, with why (revisit a row only against its reason):
/// - `f64::NAN`, `f32::INFINITY`, `np.nan`, `math.inf`, `float('nan')`, `Number.NaN`,
///   `Double.NaN`: source-code names; no printer writes them, and a model writing JSON does not.
/// - `NA` (R), `yes`/`no`/`on`/`off` (YAML 1.1), `T`/`F` (R), `missing`/`nothing` (Julia), `NaT`
///   (pandas): also ordinary text (a country code, an answer, a letter, an English word), so reading
///   one as a value where the writer meant text is a wrong value that looks right, the worst outcome
///   (root `AGENTS.md` failure ranks); kept as text, the caller still has the spelling.
/// - Typos (`ture`, `flase`, `nulll`): no rule tells a typo from a real word without guessing.
/// - MSVC's short-precision shapes (`1.#J`: `printf` rounds the form's own characters): no
///   reader could tell them from damage, and they name no value by their text.
/// - MSVC's `nan(snan)`: printed only for a signalling NaN, which arithmetic never produces (`0/0`
///   is the quiet indefinite NaN, printed `-nan(ind)`).
const FORMS: &[(&str, Literal)] = {
    use Literal::{Bool, NonJson as N, Null};
    use NonJson::{Infinity, NaN, Undefined};
    &[
        // JSON's own; another case (`True`, `NULL`: Python, SQL, models) reports `LiteralCase`.
        ("null", Null),
        ("true", Bool(true)),
        ("false", Bool(false)),
        // Python `repr`/`str(dict)`, the commonest slip of a program or model emitting "JSON".
        ("none", Null),
        // Ruby `inspect`, Lua, Go and Swift printing, Lisp.
        ("nil", Null),
        // YAML's null, from YAML mixed into JSON-shaped output.
        ("~", Null),
        // JavaScript's `NaN`, Python `json.dumps` (`allow_nan` defaults to on), Java, Jackson, Gson,
        // .NET, Go, Rust `Display`; lowercase from C `printf` and Python `repr`; glibc's `-nan`.
        ("nan", N(NaN)),
        // MSVC since 2015: its indefinite NaN (`0.0/0.0`), usually printed `-nan(ind)`.
        ("nan(ind)", N(NaN)),
        // YAML's NaN.
        (".nan", N(NaN)),
        // C `printf`, Python `repr`, Rust `Display`, Go's `+Inf`.
        ("inf", N(Infinity)),
        // JavaScript, Python `json.dumps`, Java, Ruby, .NET before Core 3.0.
        ("infinity", N(Infinity)),
        // .NET Core 3.0+ `ToString()`, and typeset output.
        ("∞", N(Infinity)),
        // YAML's infinity.
        (".inf", N(Infinity)),
        // MSVC before 2015 (`printf`, `iostream`), from C and C++ programs printing JSON by hand:
        // the mantissa `1`, then `#` and the class, then `0`s padding the precision (`%f` prints
        // `1.#INF00`, `-1.#IND00`); the padding is read by [`names`], never listed. `IND` is the
        // indefinite NaN `0.0/0.0` gives, `QNAN`/`SNAN` the other quiet and signalling NaNs.
        ("1.#inf", N(Infinity)),
        ("1.#ind", N(NaN)),
        ("1.#qnan", N(NaN)),
        ("1.#snan", N(NaN)),
        // JavaScript, from JSON-like text built by concatenation or written by a model.
        ("undefined", N(Undefined)),
    ]
};

/// The shortest prefixes the end of input may cut a form to and still be read as its value, for
/// forms with no shorter printed form to start from (`inf` already starts `infinity`'s, `nan`
/// `nan(ind)`'s). Each is where a prefix stops being an ordinary word or too thin to trust: `nu`,
/// `tr` mean nothing alone and `fal` is thin, while `nul`, `tru`, `fals` are plainly the literal;
/// `und`, `unde` are words, `undef` the known abbreviation. A form with no floor (`none`: `no`,
/// `non` are words) is read at a cut only whole.
const CUT_FLOORS: &[&str] = &["nul", "tru", "fals", "undef"];

/// The literal a finished word names: one of [`FORMS`], whole. `None` is text.
pub(crate) fn literal_of(word: &[u8]) -> Option<LiteralRead> {
    // JSON's own spellings first, by one compare: clean input meets nothing else, and every
    // reader calls this per bare word, so the table walk below is paid only by damaged words.
    let value = match word {
        b"true" => Literal::Bool(true),
        b"false" => Literal::Bool(false),
        b"null" => Literal::Null,
        _ => {
            let (negative, signed, unsigned) = split_sign(word);
            if !can_start(unsigned) {
                return None;
            }
            let &(form, value) = FORMS
                .iter()
                .find(|(form, _)| names(form.as_bytes(), unsigned))?;
            return read(form, value, negative, signed, unsigned, false);
        }
    };
    Some(LiteralRead {
        value,
        kind: None,
        cut: false,
    })
}

/// What a word the input ended inside may be (module header). `nested`: the word stands inside a
/// value already read as JSON. At the root a cut short form stays `Undecided`, so prose holding
/// `tru` never becomes a value; root candidacy is decided by whole forms alone.
pub(crate) fn cut_literal(word: &[u8], nested: bool) -> Cut {
    let (negative, signed, unsigned) = split_sign(word);
    let Some(&(form, value)) = begun_form(signed, unsigned) else {
        return Cut::Text;
    };
    let forms = FORMS.iter().map(|&(form, _)| form);
    if !forms
        .clone()
        .chain(CUT_FLOORS.iter().copied())
        .any(|from| begins(unsigned, from.as_bytes()))
    {
        return Cut::Undecided;
    }
    let whole = forms
        .into_iter()
        .any(|form| names(form.as_bytes(), unsigned));
    match read(form, value, negative, signed, unsigned, !whole) {
        Some(read) if read.cut && !nested => Cut::Undecided,
        Some(read) => Cut::Value(read),
        None => Cut::Text,
    }
}

/// The first form `unsigned` begins, in any ASCII case; a signed word may begin only a value that
/// takes a sign (`-t` is text at once). The one owner of "may still become a literal", so the
/// stream hold and the cut rule cannot disagree on it.
fn begun_form(signed: bool, unsigned: &[u8]) -> Option<&'static (&'static str, Literal)> {
    if !can_start(unsigned) {
        return None;
    }
    FORMS.iter().find(|(form, value)| {
        (!signed || value.takes_sign())
            && (begins(form.as_bytes(), unsigned) || names(form.as_bytes(), unsigned))
    })
}

/// `unsigned` read as `form`'s `value`: the sign applied and the repair kind derived.
fn read(
    form: &str,
    value: Literal,
    negative: bool,
    signed: bool,
    unsigned: &[u8],
    cut: bool,
) -> Option<LiteralRead> {
    if signed && !value.takes_sign() {
        return None;
    }
    let kind = match value {
        Literal::NonJson(_) => Some(AzaJsonSwitchableRepair::NonJsonLiteral),
        // JSON's own word is no repair in its own (lower) case; another case is (`True`, `NUL`).
        _ if matches!(form, "null" | "true" | "false") => (form.as_bytes()[..unsigned.len()]
            != *unsigned)
            .then_some(AzaJsonSwitchableRepair::LiteralCase),
        _ => Some(AzaJsonSwitchableRepair::NullAlias),
    };
    let value = match value {
        Literal::NonJson(NonJson::Infinity) if negative => Literal::NonJson(NonJson::NegInfinity),
        value => value,
    };
    Some(LiteralRead { value, kind, cut })
}

// Look up the spelling once. Shorter names can prefix longer ones (inf, infinity).
pub(crate) fn literal_prefix(text: &[u8]) -> Option<usize> {
    let (_, signed, word) = split_sign(text);
    if !can_start(word) {
        return None;
    }
    let len = FORMS
        .iter()
        .filter(|(form, value)| (!signed || value.takes_sign()) && begins(word, form.as_bytes()))
        .map(|(form, _)| form.len())
        .max()?;
    let padding = if word[0] == b'1' {
        word[len..].iter().take_while(|&&b| b == b'0').count()
    } else {
        0
    };
    Some(text.len() - word.len() + len + padding)
}

/// Whether some form can begin with `unsigned`'s first byte (an empty word may still become
/// anything). Readers call the rule on every bare word, numbers included, so a word starting with
/// a byte no form starts with costs one table lookup, never a walk. A `1` starts one only once `.#`
/// follows: `1` and `1.` are numbers, and a cut number held back as an undecided literal would be
/// dropped instead of read.
fn can_start(unsigned: &[u8]) -> bool {
    const FIRST: [bool; 256] = {
        let mut set = [false; 256];
        let mut at = 0;
        while at < FORMS.len() {
            let first = FORMS[at].0.as_bytes()[0];
            set[first.to_ascii_lowercase() as usize] = true;
            set[first.to_ascii_uppercase() as usize] = true;
            at += 1;
        }
        set
    };
    match unsigned {
        [] => true,
        [b'1', rest @ ..] => rest.starts_with(b".#"),
        [b, ..] => FIRST[*b as usize],
    }
}

fn split_sign(word: &[u8]) -> (bool, bool, &[u8]) {
    match word {
        [b'+', rest @ ..] => (false, true, rest),
        [b'-', rest @ ..] => (true, true, rest),
        [0xE2, 0x88, 0x92, rest @ ..] => (true, true, rest),
        _ => (false, false, word),
    }
}

/// Whether `word` IS `form` (lowercase), in any ASCII case; an MSVC form (`1.#`) may carry any
/// run of `0`s after it, its `printf` precision padding.
fn names(form: &[u8], word: &[u8]) -> bool {
    word.len() >= form.len()
        && form.eq_ignore_ascii_case(&word[..form.len()])
        && (word.len() == form.len()
            || (form[0] == b'1' && word[form.len()..].iter().all(|&b| b == b'0')))
}

/// Whether `word` begins `form` (lowercase), `word` in any ASCII case.
fn begins(form: &[u8], word: &[u8]) -> bool {
    form.len() >= word.len() && form[..word.len()].eq_ignore_ascii_case(word)
}

#[cfg(test)]
mod tests {
    use super::{CUT_FLOORS, Cut, FORMS, Literal, NonJson, cut_literal, literal_of};
    use crate::AzaJsonSwitchableRepair as K;

    // The writer must consume exactly the longest prefix the value reader would accept,
    // including overlapping names, signs and printer padding beyond any fixed width.
    #[test]
    fn spelling_consumes_one_complete_literal() {
        for &(name, _) in FORMS {
            for sign in ["", "+", "-", "−"] {
                for tail in [",", "0000000000000000]", "x"] {
                    let input = alloc::format!("{sign}{}{tail}", name.to_ascii_uppercase());
                    let bytes = input.as_bytes();
                    let expected = (1..=bytes.len())
                        .rev()
                        .find(|&n| literal_of(&bytes[..n]).is_some());
                    assert_eq!(super::literal_prefix(bytes), expected, "{input}");
                }
            }
        }
    }

    fn value(word: &str) -> Option<Literal> {
        literal_of(word.as_bytes()).map(|read| read.value)
    }

    fn cut(word: &str) -> Cut {
        cut_literal(word.as_bytes(), true)
    }

    /// The property the cut rule rests on: a prefix it reads names ONE value, whichever form it
    /// begins, so the first matching form decides nothing by its position in the table.
    #[test]
    fn every_cut_prefix_names_one_value() {
        for &(form, value) in FORMS {
            for len in 1..=form.len() {
                let Some(prefix) = form.get(..len) else {
                    continue;
                };
                if let Cut::Value(read) = cut(prefix) {
                    for &(other, other_value) in FORMS {
                        assert!(
                            !other.starts_with(prefix) || other_value == value,
                            "{prefix:?} begins {form} and {other}"
                        );
                    }
                    assert_eq!(read.value, value, "{prefix:?}");
                }
            }
        }
        for floor in CUT_FLOORS {
            assert!(
                matches!(cut(floor), Cut::Value(read) if read.cut),
                "{floor}"
            );
        }
    }

    #[test]
    fn every_form_in_any_case_and_sign_reads_its_value() {
        for (word, expected) in [
            ("NULL", Literal::Null),
            ("None", Literal::Null),
            ("NIL", Literal::Null),
            ("~", Literal::Null),
            ("True", Literal::Bool(true)),
            ("FALSE", Literal::Bool(false)),
            ("-nan", Literal::NonJson(NonJson::NaN)),
            ("+NaN", Literal::NonJson(NonJson::NaN)),
            ("-nan(ind)", Literal::NonJson(NonJson::NaN)),
            (".NaN", Literal::NonJson(NonJson::NaN)),
            ("+Inf", Literal::NonJson(NonJson::Infinity)),
            ("-inf", Literal::NonJson(NonJson::NegInfinity)),
            ("-Infinity", Literal::NonJson(NonJson::NegInfinity)),
            ("−∞", Literal::NonJson(NonJson::NegInfinity)),
            ("-.inf", Literal::NonJson(NonJson::NegInfinity)),
            ("undefined", Literal::NonJson(NonJson::Undefined)),
            ("1.#INF", Literal::NonJson(NonJson::Infinity)),
            ("1.#INF00", Literal::NonJson(NonJson::Infinity)),
            ("-1.#INF", Literal::NonJson(NonJson::NegInfinity)),
            ("-1.#IND000", Literal::NonJson(NonJson::NaN)),
            ("1.#QNAN0", Literal::NonJson(NonJson::NaN)),
            ("1.#snan", Literal::NonJson(NonJson::NaN)),
        ] {
            assert_eq!(value(word), Some(expected), "{word}");
            assert!(
                matches!(cut(word), Cut::Value(read) if !read.cut && read.value == expected),
                "{word}"
            );
        }
        for word in [
            "tru",
            "Infi",
            "undef",
            "nan(",
            "no",
            "-null",
            "+true",
            "Infinity War",
            "NA",
            "nan(snan)",
            "1.#J",
            "1.#INF1",
            "2.#INF",
            "1.#IN",
            "1.0#INF",
        ] {
            assert_eq!(value(word), None, "{word}");
        }
    }

    #[test]
    fn a_cut_word_is_a_value_from_its_floor_undecided_below_and_text_elsewhere() {
        for word in [
            "nul", "tru", "fals", "undef", "Infi", "Infinit", "nan(", "-nan(in",
        ] {
            assert!(matches!(cut(word), Cut::Value(read) if read.cut), "{word}");
        }
        for word in [
            "n", "nu", "t", "tr", "fal", "In", "-", "-I", "und", "No", "non", "na", ".in", "",
        ] {
            assert_eq!(cut(word), Cut::Undecided, "{word}");
        }
        for word in ["1.#", "1.#I", "-1.#QNA"] {
            assert_eq!(cut(word), Cut::Undecided, "{word}");
        }
        // A cut number stays a number: `1` and `1.` begin no literal until `#` follows.
        for word in [
            "x", "nox", "trux", "-t", "info", "nan(s", "1", "1.", "-1.", "1.5", "1.#J",
        ] {
            assert_eq!(cut(word), Cut::Text, "{word}");
        }
        // At the root only whole forms decide: a cut short form stays undecided.
        assert_eq!(cut_literal(b"tru", false), Cut::Undecided);
        assert!(matches!(cut_literal(b"inf", false), Cut::Value(read) if !read.cut));
    }

    #[test]
    fn json_spellings_report_nothing_and_others_their_kind() {
        let kind = |word: &str| literal_of(word.as_bytes()).and_then(|read| read.kind);
        assert_eq!(kind("true"), None);
        assert_eq!(kind("True"), Some(K::LiteralCase));
        assert_eq!(kind("None"), Some(K::NullAlias));
        assert_eq!(kind("NaN"), Some(K::NonJsonLiteral));
        assert_eq!(kind("-inf"), Some(K::NonJsonLiteral));
        assert!(matches!(cut("TRU"), Cut::Value(read) if read.kind == Some(K::LiteralCase)));
        assert!(matches!(cut("tru"), Cut::Value(read) if read.kind.is_none()));
    }
}
