//! `AzaJsonSelectedParser::get`: read the value at one key/index path, skipping everything off the
//! path (`yy/at_path.rs`).
//!
//! The caller receives the value's own text, parsed only when read: a document around every hit cost
//! about three times the read itself. What the skipping reader cannot answer (an option that changes
//! values, input it cannot place) goes to the recovering selection, so damaged input still gets its
//! recovered answer.

use crate::{
    AzaJsonDangerousKeyPolicy, AzaJsonDocument, AzaJsonDuplicateKeys, AzaJsonOutcome,
    AzaJsonParseFailure, AzaJsonParser, AzaJsonPathSegment,
};

/// What [`crate::AzaJsonSelectedParser::get`] found.
pub enum AzaJsonGot<'a> {
    /// The value, not read yet.
    Lazy(AzaJsonUnread<'a>),
    /// Another reader had to answer (damaged input, an option that changes values): the selection's
    /// whole answer, recovery and reports included.
    Recovered(
        AzaJsonOutcome<
            'a,
            alloc::vec::Vec<crate::AzaJsonMatch<'a, AzaJsonDocument<'a>>>,
            AzaJsonParseFailure<'a, alloc::vec::Vec<crate::AzaJsonMatch<'a, AzaJsonDocument<'a>>>>,
        >,
    ),
}

type SelectionFailed<'a> = crate::AzaJsonFailed<
    'a,
    AzaJsonParseFailure<'a, alloc::vec::Vec<crate::AzaJsonMatch<'a, AzaJsonDocument<'a>>>>,
>;

impl<'a> AzaJsonGot<'a> {
    /// The value, whichever way it was found; `None` where nothing stands at the path. Of several
    /// matches the first. A caller who wants its source text or a report matches on the variants.
    ///
    /// # Errors
    /// Recovery found no value, or refused the input; what it could read is in the failure.
    pub fn value(
        self,
    ) -> Result<Option<AzaJsonDocument<'a>>, alloc::boxed::Box<SelectionFailed<'a>>> {
        match self {
            Self::Lazy(unread) => Ok(Some(unread.read())),
            Self::Recovered(outcome) => {
                outcome.map(|found| found.value.into_iter().next().map(|hit| hit.value))
            }
        }
    }
}

/// One JSON value as the input spells it, read when asked.
#[derive(Clone, Copy, Debug)]
pub struct AzaJsonUnread<'a>(&'a str, crate::stored::Reads);

impl<'a> AzaJsonUnread<'a> {
    /// The value's JSON text inside the input, without the layout around it.
    #[must_use]
    pub const fn as_raw_str(&self) -> &'a str {
        self.0
    }

    /// The value, read. A string without escapes and a number are lent from the input.
    #[must_use]
    pub fn read(&self) -> AzaJsonDocument<'a> {
        // The text is JSON: `value_at_path` returns no other.
        AzaJsonDocument::picked(self.0, usize::MAX, self.1)
            .unwrap_or_else(|| crate::AzaJson::Undefined.into())
    }
}

impl crate::AzaJsonSelectedParser {
    /// The value at this parser's one key/index path, reading only up to it.
    ///
    /// Built once per path (`select`, usually with `stop_after_matches`) and called per input,
    /// so nothing is compiled per call. Damage and every other selection go to this parser's own
    /// `parse`, and so do a report and `locations`: without `stop_after_matches` they tell how the
    /// whole root ended, which takes a full read.
    #[must_use]
    #[inline]
    pub fn get<'a>(&self, input: &'a [u8]) -> AzaJsonGot<'a> {
        if let Some(path) = self.selection.single_plain_path()
            && let Some(hit) = lookup(self, input, path)
        {
            return AzaJsonGot::Lazy(AzaJsonUnread(hit, crate::stored::Reads::of(&self.parser)));
        }
        AzaJsonGot::Recovered(self.parse(input))
    }
}

/// The text of the value at `path`, answering a repeated key as the recovering read does under the
/// same selection: a stopped selection ends at the FIRST match in document order, any other answers
/// the LAST member (`Keep`, as `JSON.parse`).
#[inline]
pub(crate) fn lookup<'a>(
    parser: &crate::AzaJsonSelectedParser,
    input: &'a [u8],
    path: &[AzaJsonPathSegment<'_>],
) -> Option<&'a str> {
    // One text can carry only one occurrence. All other deliveries use the selected read.
    if parser.occurrences {
        return None;
    }
    let options = &parser.parser;
    let find = || {
        let first = parser.selection.stop_when_matched;
        crate::yy::at_path::value_at_path(input, path, first, options.max_depth.get())
    };
    match parser.raw_limit {
        Some(limit) if input.len() <= limit.get() || options.scalar_fits(input) => find(),
        Some(_) => None,
        None if may_leave(options, input) => {
            find().filter(|value| leave_as_found(parser, input, path, value))
        }
        None => None,
    }
}

/// Whether every setting acts on some text only. A place, a report or a choice among the values of
/// `input` is asked of each call.
#[cold]
fn may_leave(options: &AzaJsonParser, input: &[u8]) -> bool {
    !options.diagnostics.reporting()
        && !options.locations
        && !options.filters_text()
        && !options.filters_roots()
        && options.scalar_fits(input)
}

/// Whether no setting would act on `value` or on the way to it, though one may on other text: it reads
/// as it stands.
#[cold]
fn leave_as_found(
    parser: &crate::AzaJsonSelectedParser,
    input: &[u8],
    path: &[AzaJsonPathSegment<'_>],
    value: &str,
) -> bool {
    let options = &parser.parser;
    let keys = || {
        path.iter().filter_map(|step| match step {
            AzaJsonPathSegment::Key(key) => Some(key),
            _ => None,
        })
    };
    let value = value.as_bytes();
    let skipped = |key: &crate::AzaJsonString<'_>| {
        options.skip.paths().iter().any(
            |path| matches!(path.last(), Some(AzaJsonPathSegment::Key(last)) if last.bytes() == key.bytes()),
        )
    };
    // A dangerous key anywhere refuses the whole input, where the caller asks for that. Only the value
    // is known to be JSON.
    let rejects = options.on_dangerous_key == AzaJsonDangerousKeyPolicy::Reject;
    options.keeps_keys_of_json(value)
        && (!rejects || options.keeps_keys_of(input))
        && options.skips_nothing_in(value)
        && !keys().any(|key| {
            skipped(key)
                || options.on_dangerous_key != AzaJsonDangerousKeyPolicy::Keep
                    && options.is_dangerous_string(key)
        })
        // Each key once: which of two a stopped read answers, or what an object holds, is not told here.
        && (options.duplicate_keys == AzaJsonDuplicateKeys::Keep
            || !parser.selection.stop_when_matched && !value.contains(&b'{'))
}

/// A raw search sees neither the enclosing root's eligibility nor changes
/// to the spelling of a key or value. Even an absent label needs this gate.
#[inline]
pub(crate) fn raw_limit(options: &AzaJsonParser) -> Option<core::num::NonZeroUsize> {
    (options.duplicate_keys == AzaJsonDuplicateKeys::Keep
        && options.on_dangerous_key == AzaJsonDangerousKeyPolicy::Keep
        && !options.diagnostics.reporting()
        && !options.filters_text()
        && !options.locations
        && !options.exact_numbers
        && options.max_depth.get() >= 254
        && options.skip.is_empty()
        && options.custom_dangerous_keys.is_empty()
        && !options.filters_roots())
    .then_some(options.max_scalar)
}

#[cfg(test)]
mod tests {
    use super::AzaJsonGot;
    use crate::{AzaJsonParser, AzaJsonPathSegment as Segment};
    use alloc::{format, string::String, vec, vec::Vec};

    fn get<'a>(input: &'a str, path: &[Segment<'static>], first: bool) -> AzaJsonGot<'a> {
        let parser = AzaJsonParser::default()
            .select(vec![path.to_vec()])
            .expect("a key/index path");
        let parser = if first {
            parser.stop_after_matches()
        } else {
            parser
        };
        parser.get(input.as_bytes())
    }

    fn path(steps: &[&'static str]) -> Vec<Segment<'static>> {
        steps
            .iter()
            .map(|step| match step.parse() {
                Ok(index) => Segment::Index(index),
                Err(_) => Segment::Key((*step).into()),
            })
            .collect()
    }

    fn unread(input: &str, steps: &[&'static str], first: bool) -> String {
        match get(input, &path(steps), first) {
            AzaJsonGot::Lazy(value) => value.as_raw_str().into(),
            AzaJsonGot::Recovered(_) => panic!("{steps:?} was not read in place in {input}"),
        }
    }

    /// Every step kind, with the value and what is skipped before it moved across the edges of the
    /// 64-byte blocks the reader works in.
    #[test]
    fn a_value_is_found_wherever_the_blocks_end() {
        let skipped = r#"[{"a":"}]\"\\","x":[[],{}]},"\\\\",7]"#;
        for pad in 0..130 {
            let pad = "p".repeat(pad);
            let input = format!(
                r#"{{"{pad}":{skipped}, "b" : {{"n":[1,{skipped},"c,\"]" , {{"k\u0065y":[-1.5e3]}} ],"z":0}},"d":2}}"#
            );
            for first in [true, false] {
                let read = |steps: &[&'static str]| unread(&input, steps, first);
                assert_eq!(read(&["b", "n", "0"]), "1");
                assert_eq!(read(&["b", "n", "1"]), skipped);
                assert_eq!(read(&["b", "n", "1", "1"]), r#""\\\\""#);
                assert_eq!(read(&["b", "n", "2"]), r#""c,\"]""#);
                assert_eq!(read(&["b", "n", "3", "key"]), "[-1.5e3]");
                assert_eq!(read(&["b", "n", "3", "key", "0"]), "-1.5e3");
                assert_eq!(read(&["b", "z"]), "0");
                assert_eq!(read(&["d"]), "2");
            }
        }
    }

    #[test]
    fn a_repeated_key_answers_first_or_last() {
        let input = r#"{"a":{"b":1,"b":2},"a":{"b":3,"c":4,"b":5}}"#;
        assert_eq!(unread(input, &["a", "b"], true), "1");
        assert_eq!(unread(input, &["a", "b"], false), "5");
    }

    #[test]
    fn a_value_reads_as_the_document_holds_it() {
        let AzaJsonGot::Lazy(value) = get(
            r#"{"a":[1.50,"x\ny",{"b":null}]}"#,
            &[Segment::Key("a".into())],
            true,
        ) else {
            panic!("clean input is read in place");
        };
        assert_eq!(
            crate::to_string(&value.read().root()).unwrap(),
            r#"[1.50,"x\ny",{"b":null}]"#
        );
    }

    #[test]
    fn a_value_is_one_call_whoever_finds_it() {
        let a = [Segment::Key("a".into())];
        for (input, want) in [
            (r#"{"a":[1,"x"],"b":2}"#, Some(r#"[1,"x"]"#)),
            (r#"{'a': [1, "x"], "b": 2"#, Some(r#"[1,"x"]"#)),
            (r#"{"b":2}"#, None),
        ] {
            let value = get(input, &a, true).value().expect("a readable text");
            let spelled = value.map(|value| crate::to_string(&value.root()).unwrap());
            assert_eq!(spelled.as_deref(), want, "{input}");
        }
        assert!(get("no data here", &a, true).value().is_err());
    }

    #[test]
    fn what_the_skipping_reader_cannot_place_goes_to_recovery() {
        for (input, want) in [
            (r#"{"a":null1,"b":2}"#, r#""null1""#),
            (r#"{"a":12"#, "12"),
            (r#"{'a': 1, "b": 2}"#, "1"),
            (r#"{"a":[1,2}"#, "[1,2]"),
        ] {
            let AzaJsonGot::Recovered(outcome) = get(input, &[Segment::Key("a".into())], true)
            else {
                panic!("{input}: not this reader's to answer");
            };
            assert_eq!(
                crate::to_string(&outcome.unwrap().value[0].value.root()).unwrap(),
                want,
                "{input}"
            );
        }
    }
}
