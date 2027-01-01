//! The verbs on whole input: clean input is read at once, the rest by recovery.

use super::whole::{CallText, Verb, WholeText};
use super::{AzaJsonInput, AzaJsonManyOperation, bare};
use crate::AzaJsonDocument;
use crate::options::AzaJsonParser;
use crate::outcome::{AzaJsonOutcome, AzaJsonParseFailure};
use crate::report::AzaJsonSpan;
use crate::value::AzaJsonString;
use crate::yy::Unfinished;

// Only the cross-language test runner needs this. Benchmarks also use
// canonical values, so conformance alone must never instrument a read.
#[cfg(all(feature = "std", feature = "conformance", feature = "slice-edges"))]
std::thread_local! {
    static ATTEMPTS: core::cell::RefCell<Option<alloc::vec::Vec<&'static str>>> = const { core::cell::RefCell::new(None) };
}

macro_rules! attempt {
    ($reader:literal) => {
        #[cfg(all(feature = "std", feature = "conformance", feature = "slice-edges"))]
        ATTEMPTS.with_borrow_mut(|slot| {
            if let Some(path) = slot {
                path.push($reader);
            }
        });
    };
}

/// The bytes of `input` the clean reader takes, and whether they are known to be UTF-8.
pub(crate) fn clean_bytes(input: AzaJsonInput<'_>) -> Option<(&[u8], Option<&str>)> {
    match input {
        AzaJsonInput::Text(text) => Some((text.as_bytes(), Some(text))),
        AzaJsonInput::Utf16(units) => units.text().map(|text| (text.as_bytes(), Some(text))),
        AzaJsonInput::Bytes(bytes) => crate::outcome::AzaJsonEncoding::declared_by(bytes)
            .is_none()
            .then_some((bytes, None)),
    }
}

/// Where the one value of the clean `text` stands. Out of line, for who asks for no place.
#[cold]
#[inline(never)]
fn extent_of_clean(text: &[u8]) -> alloc::boxed::Box<crate::AzaJsonSpan> {
    let start = text.len() - text.trim_ascii_start().len();
    let end = text.trim_ascii_end().len();
    let at = |offset| crate::AzaJsonPosition::new(offset, crate::AzaJsonUnit::Byte, None);
    alloc::boxed::Box::new(crate::AzaJsonSpan {
        start: at(start),
        end: at(end),
    })
}

impl AzaJsonParser {
    /// Record only this synchronous whole parse. The last reader delivers
    /// the result, including a refusal. Earlier reads declined the input.
    #[cfg(all(feature = "std", feature = "conformance", feature = "slice-edges"))]
    #[doc(hidden)]
    pub fn trace_parse<'a>(
        &self,
        input: AzaJsonInput<'a>,
    ) -> (
        AzaJsonOutcome<'a, AzaJsonDocument<'a>, AzaJsonParseFailure<'a>>,
        alloc::vec::Vec<&'static str>,
    ) {
        ATTEMPTS.set(Some(alloc::vec::Vec::new()));
        let result = self.parse(input);
        (result, ATTEMPTS.take().unwrap_or_default())
    }

    /// [`Self::parse`] for a text its caller no longer needs. The document of a long one takes over its buffer
    /// instead of copying it, and leaves `text` empty. The answer is the same.
    ///
    /// The text then stands in memory once and not twice, and a program that reads one large file is done
    /// sooner, most on Windows, where fresh memory takes longest. Text full of escapes gains no time, since
    /// each string that holds one is kept until the end is read. The document needs 64 bytes behind the
    /// text. A buffer without them may have to be moved, which can cost the copy after all:
    ///
    /// ```
    /// # use partial_json_repair::AzaJsonParser;
    /// # use std::io::Read;
    /// # fn read(mut file: std::fs::File) -> std::io::Result<()> {
    /// let mut text = String::with_capacity(file.metadata()?.len() as usize + 64);
    /// file.read_to_string(&mut text)?;
    /// let read = AzaJsonParser::default().parse_taking(&mut text);
    /// # Ok(())
    /// # }
    /// ```
    ///
    /// Up to 1 MB the text is copied and stays, as a thread keeps buffers for texts of that length. It also
    /// stays as it was where it is damaged, where it is a lone string, number or literal, and where a setting
    /// changes the document or asks for a report. Damaged text is read up to the damage twice.
    ///
    /// # Errors
    /// As [`Self::parse`].
    pub fn parse_taking<'a>(
        &self,
        text: &'a mut alloc::string::String,
    ) -> AzaJsonOutcome<'a, AzaJsonDocument<'a>, AzaJsonParseFailure<'a>> {
        if crate::yy::is_worth_taking(text.as_bytes())
            && self.repair_broken
            && !self.diagnostics.reporting()
            && !self.changes_documents()
            && self.may_read_clean(text.as_bytes())
        {
            // What it tells of the text besides its value, while the text is still here.
            let told = self.clean_value(text.as_bytes(), ());
            let trailing = self
                .recover
                .allows(crate::AzaJsonSwitchableRepair::TrailingComma);
            let depth = self.max_depth.get();
            let given = core::mem::take(text);
            let read = match self.converting() {
                Some(converting) => (converting.given)(given, depth, trailing),
                None => crate::yy::parse_given(given, depth, trailing, self.for_writing),
            };
            match read {
                Ok(doc) => {
                    return Ok(crate::outcome::AzaJsonSuccess {
                        value: AzaJsonDocument::yy(doc, crate::stored::Reads::of(self)),
                        completion: told.completion,
                        more: told.more,
                        span: told.span,
                        diagnostics: told.diagnostics,
                    });
                }
                Err(as_it_was) => *text = as_it_was,
            }
        }
        self.parse(&**text)
    }

    /// Every value in the input, lazily, each with its own outcome and report.
    ///
    /// Lazy rather than a list because the iterator stops scanning when its consumer stops: a caller who
    /// wants the first two values of a megabyte of records must not pay for the rest. A refusal is the
    /// last item: reading cannot resume past one.
    ///
    /// # Errors
    /// Yields the input's declared encoding as a single failed item when it is one this package refuses.
    pub fn parse_many<'a>(
        &self,
        input: impl Into<AzaJsonInput<'a>>,
    ) -> AzaJsonManyOperation<'a, '_> {
        AzaJsonManyOperation::start(self, input.into())
    }

    /// `text` read by the yy reader (`crate::yy`, yyjson's design) and delivered as its own document. What the options change in a finished
    /// document is applied to it after the read. `None` for damage, for a report and for whatever
    /// the caller's policy refuses: recovery answers those with their positions, and goes on from
    /// `left` where the read stopped at damage.
    pub(crate) fn yy_whole<'a>(
        &self,
        text: &[u8],
        utf8: bool,
        left: &mut Option<Unfinished>,
    ) -> Option<crate::outcome::AzaJsonSuccess<'a, AzaJsonDocument<'a>>> {
        if !self.may_read_clean(text) {
            return None;
        }
        self.yy_read(text, utf8, left)
    }

    /// Whether the clean reader may make the document of `text`.
    #[inline(always)]
    pub(super) fn may_read_clean(&self, text: &[u8]) -> bool {
        // A report lists what an option left out of the document, so recovery makes it.
        !(self.diagnostics.reporting() && !self.skips_nothing_in(text))
            && self.scalar_fits(text)
            && !super::yy_off_for_test()
    }

    /// Whether a typed read may fill its type from `text` as it reads it, if it proves clean and holds
    /// nothing a setting acts on ([`Self::leaves_json`]). A type takes the last value of a repeated key
    /// either way, so only a report has to know of one. An exact number is handed over by its digits,
    /// which that reader does not keep.
    pub(crate) fn clean_route_eligible(&self, text: &[u8]) -> bool {
        !self.exact_numbers
            && self.scalar_fits(text)
            && self.required_keys.is_empty()
            && (!self.object_only || text.trim_ascii_start().first() == Some(&b'{'))
            && (self.duplicate_keys == crate::AzaJsonDuplicateKeys::Keep
                || !self.diagnostics.reporting())
            // Where a skipped key stands, the search ends at the first.
            && self.skips_nothing_in(text)
            && !super::yy_off_for_test()
    }

    /// Whether no setting leaves out or changes anything in `json`. Asked behind a read that proved it
    /// JSON: text with more than one value is known for that long before its end.
    pub(crate) fn leaves_json(&self, json: &[u8]) -> bool {
        self.keeps_keys_of_json(json) && !self.may_change_text(json)
    }

    /// Whether malformed UTF-8 is replaced without anyone being told. Each replacement is one error, which
    /// a budget counts and a report lists.
    pub(crate) fn mends_malformed_untold(&self) -> bool {
        self.max_errors == core::num::NonZeroUsize::MAX && !self.diagnostics.reporting()
    }

    fn yy_read<'a>(
        &self,
        text: &[u8],
        utf8: bool,
        left: &mut Option<Unfinished>,
    ) -> Option<crate::outcome::AzaJsonSuccess<'a, AzaJsonDocument<'a>>> {
        // yy::Reader reads no other lead. Reject prose before copying the entire reply into the
        // padded yy buffer.
        let lead = text
            .iter()
            .find(|b| !matches!(b, b' ' | b'\n' | b'\r' | b'\t'));
        if !matches!(
            lead,
            Some(b'{' | b'[' | b'"' | b'-' | b'0'..=b'9' | b't' | b'f' | b'n')
        ) {
            return None;
        }
        // `utf8`: the bytes came from a `&str`, so the read skips its UTF-8 pass.
        attempt!("yy");
        let depth = self.max_depth.get();
        let lossy = self.mends_malformed_untold();
        // A trailing comma reads as recovery repairs it, with the same outcome, only while the
        // caller allows that repair and wants no report of it.
        let trailing = !self.diagnostics.reporting()
            && self
                .recover
                .allows(crate::AzaJsonSwitchableRepair::TrailingComma);
        let doc = match self.converting() {
            Some(converting) => (converting.whole)(text, depth, utf8, lossy, trailing, left),
            None => {
                crate::yy::parse_known(text, depth, utf8, lossy, trailing, self.for_writing, left)
            }
        }?;
        self.delivered(text, doc)
    }

    /// `doc`, read from all of the clean `text`, with what the options change in it. `None`: they turn it
    /// down, or recovery has to say what they did.
    #[inline(always)]
    pub(super) fn delivered<'a>(
        &self,
        text: &[u8],
        mut doc: crate::yy::DocHandle,
    ) -> Option<crate::outcome::AzaJsonSuccess<'a, AzaJsonDocument<'a>>> {
        // The clean loop reads a raw control character in a string as text.
        if !self.repair_broken && doc.holds_raw_control(text) {
            return None;
        }
        if self.changes_documents() {
            if self.diagnostics.reporting() && self.changes(&doc) {
                return None;
            }
            let own = doc.for_change();
            *own = self.changed(core::mem::take(own))?;
        }
        Some(self.clean_value(
            text,
            AzaJsonDocument::yy_shared(doc, crate::yy::Doc::ROOT, crate::stored::Reads::of(self)),
        ))
    }

    /// `value`, read from all of the clean `text`, as every verb delivers it.
    #[inline(always)]
    pub(crate) fn clean_value<'a, T>(
        &self,
        text: &[u8],
        value: T,
    ) -> crate::outcome::AzaJsonSuccess<'a, T> {
        #[cfg(test)]
        super::CLEAN_READS.with(|count| count.set(count.get() + 1));
        let span = self.locations.then(|| extent_of_clean(text));
        crate::outcome::AzaJsonSuccess {
            value,
            completion: Some(crate::outcome::AzaJsonCompletion::default()),
            more: false,
            span,
            diagnostics: super::operation::clean_report(self),
        }
    }

    /// Only callers retaining the input can lend it. A stream may release its chunk as
    /// soon as a root arrives, so it uses `yy_whole` directly.
    fn whole_value<'a>(
        &self,
        text: &'a [u8],
        utf8: Option<&'a str>,
        left: &mut Option<Unfinished>,
    ) -> Option<crate::outcome::AzaJsonSuccess<'a, AzaJsonDocument<'a>>> {
        if !matches!(text.first(), Some(b'[' | b'{'))
            && !self.changes_documents()
            && self.scalar_fits(text)
            && !super::yy_off_for_test()
            && let Some(value) = crate::stored::SourceScalar::read(
                text,
                utf8,
                crate::stored::Reads::of(self),
                self.repair_broken,
            )
        {
            attempt!("yy");
            return Some(self.clean_value(text, value));
        }
        self.yy_whole(text, utf8.is_some(), left)
    }

    /// Whether some option changes or turns down a finished document. One test on the default route,
    /// and everything it guards stays out of that route's code.
    #[inline]
    fn changes_documents(&self) -> bool {
        self.duplicate_keys != crate::AzaJsonDuplicateKeys::Keep
            || self.on_dangerous_key != crate::AzaJsonDangerousKeyPolicy::Keep
            || self.filters_roots()
            || self.filters_text()
            || !self.skips_nothing()
    }

    /// Whether they do so to `doc`, whose report then has to say what they did.
    #[cold]
    #[inline(never)]
    fn changes(&self, doc: &crate::yy::Doc) -> bool {
        #[cfg(feature = "safe-text")]
        if self.safe_text && doc.hides_text() {
            return true;
        }
        !doc.passes_root_filter(self) || doc.meets_key_policy(self)
    }

    #[cold]
    #[inline(never)]
    fn changed(&self, doc: crate::yy::Doc) -> Option<crate::yy::Doc> {
        if self.invalid().is_some() {
            return None;
        }
        Some(self.skipped(doc.accepted(self)?, None))
    }

    /// Damaged input as JSON text, from the document `parse` reads: the two verbs share one
    /// recovery, so they cannot disagree about a value. `skip` names values not to build and leaves
    /// the text whole.
    fn spelled_repair<'a>(
        &self,
        input: AzaJsonInput<'a>,
    ) -> AzaJsonOutcome<'a, AzaJsonString<'a>, AzaJsonParseFailure<'a>> {
        let text = CallText::of(input, self);
        // Only unrestricted edits can bypass recovery. A report needs the actual repair events.
        if let CallText::Given(whole) = &text
            && !self.filters_roots()
            && !self.filters_text()
            && self.duplicate_keys == crate::AzaJsonDuplicateKeys::Keep
        {
            let bytes = whole.text.bytes;
            let end = bytes.trim_ascii_end().len();
            let root = end - bytes[..end].trim_ascii_start().len()..end;
            let source = &bytes[root.clone()];
            let depth = self.max_depth.get();
            let json = self.scalar_fits(source) && crate::yy::recover::is_json_value(source, depth);
            let value = if json {
                Some(whole.slice(root.clone()))
            } else if matches!(source.first(), Some(b'{' | b'['))
                && self.repairs_all()
                && !self.diagnostics.reporting()
                && whole.text.is_plain()
            {
                whole
                    .slice(root.clone())
                    .as_str()
                    .and_then(|text| crate::yy::recover::repair_container(text, depth))
                    .map(|text| AzaJsonString::Text(text.into()))
            } else {
                None
            };
            if let Some(value) = value
                && (if json {
                    self.keeps_keys_of_json(source)
                } else {
                    self.keeps_keys_of(source)
                })
            {
                return Ok(crate::outcome::AzaJsonSuccess {
                    value,
                    completion: Some(crate::outcome::AzaJsonCompletion::default()),
                    more: false,
                    span: self
                        .locations
                        .then(|| alloc::boxed::Box::new(whole.span(root))),
                    diagnostics: super::operation::clean_report(self),
                });
            }
        }
        Verb::REPAIR.answer(self, text, None)
    }

    /// Merge has already checked the source while locating its members.
    #[cfg(feature = "merge")]
    pub(crate) fn repair_after_object_check(input: &[u8]) -> Option<AzaJsonString<'_>> {
        let options = &crate::options::DEFAULTS;
        Verb::REPAIR
            .answer(options, CallText::of(input.into(), options), None)
            .ok()
            .map(|result| result.value)
    }

    /// The first value, with later input inspected for `more` and any requested report.
    ///
    /// A caller who needs every recovered value uses [`parse_many`], rather than treating later-value metadata as those values.
    /// Input holding no value at all is `no-json-found`, which is NOT the same as
    /// parsing the literal `null`: absence and a null value stay distinguishable without inspecting the
    /// value.
    ///
    /// # Errors
    /// Returns the first refusal, with whatever had been built attached to it.
    pub fn parse<'a>(
        &self,
        input: impl Into<AzaJsonInput<'a>>,
    ) -> AzaJsonOutcome<'a, AzaJsonDocument<'a>, AzaJsonParseFailure<'a>> {
        let input = input.into();
        // Clean input under the options the yy reader answers alike is read by it straight from the
        // bytes: it checks UTF-8 inside strings as it reads (the only place non-ASCII can stand in
        // input it accepts), so valid bytes skip the separate validation pass below.
        let mut left = None;
        if let Some((bytes, utf8)) = clean_bytes(input)
            && let Some(mut success) = self.whole_value(bytes, utf8, &mut left)
        {
            if let Some(span) = &mut success.span
                && matches!(input, AzaJsonInput::Utf16(_))
                && let Ok(whole) = WholeText::of(input)
            {
                **span = whole.span(span.start.offset..span.end.offset);
            }
            return Ok(success);
        }
        if let Some(failure) = self.invalid() {
            return Err(bare(failure, self.diagnostics));
        }
        attempt!("yy-recovery");
        Verb::PARSE.answer(self, CallText::of(input, self), left)
    }

    /// The extent of the first value in the source, or why there is none.
    ///
    /// The same scan as [`parse`], so the two cannot disagree about what counts as a value. The span is
    /// present here whatever `locations` says: it is the answer, not an annotation on one.
    ///
    /// # Errors
    /// Returns the same refusal [`parse`] would.
    pub fn find_json_span<'a>(
        &self,
        input: impl Into<AzaJsonInput<'a>>,
    ) -> AzaJsonOutcome<'a, AzaJsonSpan, AzaJsonParseFailure<'a>> {
        let input = input.into();
        // A single root, borrowed or owned, spans the input without its layout.
        let mut left = None;
        if let Some((bytes, utf8)) = clean_bytes(input)
            && self.whole_value(bytes, utf8, &mut left).is_some()
        {
            let start = bytes.len() - bytes.trim_ascii_start().len();
            // Bytes report byte offsets whatever they hold, as text does.
            let whole = WholeText::of(input).unwrap_or(WholeText {
                text: "".into(),
                input: AzaJsonInput::Text(""),
                stream: None,
                reached: None,
            });
            return Ok(crate::outcome::AzaJsonSuccess {
                value: whole.span(start..bytes.trim_ascii_end().len()),
                completion: None,
                more: false,
                span: None,
                diagnostics: super::operation::clean_report(self),
            });
        }
        if let Some(failure) = self.invalid() {
            return Err(bare(failure, self.diagnostics));
        }
        Verb::SPAN.answer(self, CallText::of(input, self), left)
    }

    /// The source with its repairs applied, as TEXT.
    ///
    /// What a caller needs when the JSON must be handed to something else — a log, another service, a
    /// schema validator. The result is the VALUE's extent, not the whole document, so the fenced block a
    /// model wrapped it in does not come back with it.
    ///
    /// Borrowed while nothing has been spliced, which is the honest reading of "an untouched document is
    /// returned unchanged": the bytes handed back ARE the caller's bytes.
    ///
    /// # Errors
    /// Returns the same refusal [`parse`] would; text holding no value is `no-json-found`.
    pub fn repair<'a>(
        &self,
        input: impl Into<AzaJsonInput<'a>>,
    ) -> AzaJsonOutcome<'a, AzaJsonString<'a>, AzaJsonParseFailure<'a>> {
        if let Some(failure) = self.invalid() {
            return Err(bare(failure, self.diagnostics));
        }
        self.spelled_repair(input.into())
    }
}

/// Every value in the input, under the shipped defaults. [`AzaJsonParser::parse_many`] configured.
pub fn parse_many<'a>(input: impl Into<AzaJsonInput<'a>>) -> AzaJsonManyOperation<'a, 'static> {
    crate::options::DEFAULTS.parse_many(input)
}

/// The first value in the input, under the shipped defaults. [`AzaJsonParser::parse`] configured.
///
/// # Errors
/// Returns the first refusal, with whatever had been built attached to it.
pub fn parse<'a>(
    input: impl Into<AzaJsonInput<'a>>,
) -> AzaJsonOutcome<'a, AzaJsonDocument<'a>, AzaJsonParseFailure<'a>> {
    crate::options::DEFAULTS.parse(input)
}

/// The extent of the first value, under the shipped defaults. [`AzaJsonParser::find_json_span`] configured.
///
/// # Errors
/// Returns the same refusal [`parse`] would.
pub fn find_json_span<'a>(
    input: impl Into<AzaJsonInput<'a>>,
) -> AzaJsonOutcome<'a, AzaJsonSpan, AzaJsonParseFailure<'a>> {
    crate::options::DEFAULTS.find_json_span(input)
}

/// The source with its repairs applied, under the shipped defaults. [`AzaJsonParser::repair`] configured.
///
/// # Errors
/// Returns the same refusal [`parse`] would; text holding no value is `no-json-found`.
pub fn repair<'a>(
    input: impl Into<AzaJsonInput<'a>>,
) -> AzaJsonOutcome<'a, AzaJsonString<'a>, AzaJsonParseFailure<'a>> {
    crate::options::DEFAULTS.repair(input)
}

#[cfg(test)]
mod tests {
    use crate::AzaJsonParser;

    #[test]
    fn a_long_text_is_taken_or_stays_as_it_was() {
        let items = r#"{"a\\":["\"é\n",-1.5e3,{}],"b":"\ud83d\ude00"},"#.repeat(30_000);
        let taken = |options: &AzaJsonParser, text: &str| {
            let mut given = alloc::string::String::from(text);
            let answer = options.parse_taking(&mut given);
            assert_eq!(answer, options.parse(text), "{options:?}");
            drop(answer);
            assert!(given.is_empty() || given == text, "{options:?}");
            given.is_empty()
        };
        let default = AzaJsonParser::default();
        let clean = alloc::format!(" [{items}1]\n");
        assert!(taken(&default, &clean));
        assert!(taken(&default, &alloc::format!("[{items}]")));
        for damaged in [
            &clean[..clean.len() - 9],
            &alloc::format!("[{items}{items}1] x"),
            &alloc::format!("{clean}{clean}"),
            "[\"\\n\"]",
        ] {
            assert!(!taken(&default, damaged));
        }
        for options in super::super::threads::tests::settings() {
            taken(&options, &clean);
            taken(&options, &alloc::format!("[{items}\"a\nb\\n\",]"));
        }
    }

    #[test]
    fn javascript_escape_positions_point_at_the_backslash() {
        let parser = AzaJsonParser {
            diagnostics: crate::AzaJsonDiagnosticsMode::On,
            ..AzaJsonParser::default()
        };
        for text in [r#"["é\\x\x41"]"#, "['é\\\r\nline']", r#"['x' + 'y\v']"#] {
            let result = parser.parse(text.as_bytes()).unwrap();
            let report = result.diagnostics.unwrap();
            let repair = report
                .repairs
                .iter()
                .find(|r| r.kind.as_str() == "javascript-escape")
                .unwrap();
            assert_eq!(repair.at.offset, text.rfind('\\').unwrap(), "{text}");
        }
    }

    #[test]
    fn escaping_the_strings_own_delimiter_needs_no_invalid_escape_repair() {
        let mut parser = AzaJsonParser::default();
        parser.recover = parser
            .recover
            .without(crate::AzaJsonSwitchableRepair::InvalidEscape);
        for text in [r#"{'it\'s':'it\'s'}"#, r#"['it\'s' + ' me']"#] {
            assert!(parser.parse(text).is_ok(), "{text}");
            assert!(parser.repair(text).is_ok(), "{text}");
        }
        for text in [r#"["it\'s"]"#, r#"['it\'s \q']"#] {
            assert!(parser.parse(text).is_err(), "{text}");
        }
    }

    #[test]
    fn lone_scalars_borrow_until_detached() {
        use crate::{AzaJson, AzaJsonInput, AzaJsonNumber};
        for pad in 0..8 {
            for body in ["", "the user's 日本語", "123", "null", "false", "é🦀"] {
                let source = alloc::format!("{}\"{body}\"\r\n", " ".repeat(pad));
                for input in [
                    AzaJsonInput::Text(&source),
                    AzaJsonInput::Bytes(source.as_bytes()),
                ] {
                    let parsed = AzaJsonParser::default().parse(input).unwrap();
                    let copy = parsed.value.clone().with_sorted_keys();
                    drop(parsed);
                    let root = copy.root();
                    let text = root.text().unwrap();
                    assert_eq!(text, body);
                    assert_eq!(text.as_ptr(), source[pad + 1..].as_ptr());
                    assert_eq!(copy.into_owned().root().text().unwrap(), body);
                }
            }
        }
        let digits = "9007199254740993";
        for exact_numbers in [true, false] {
            let parser = AzaJsonParser {
                exact_numbers,
                ..Default::default()
            };
            let value = parser.parse(digits).unwrap().value;
            let AzaJson::Number(AzaJsonNumber::Exact(token)) = value.root() else {
                panic!("rounded integer");
            };
            assert_eq!(token.as_ptr(), digits.as_ptr());
        }
    }

    #[test]
    fn lone_scalar_keeps_the_answer_and_location_when_detached() {
        let parser = AzaJsonParser {
            locations: true,
            ..Default::default()
        };
        for token in [
            "null",
            "true",
            "false",
            "-3.5",
            "9007199254740993",
            r#""a\nb""#,
            r#""日本""#,
        ] {
            let saved = {
                let source = alloc::format!(" \t{token}\n");
                let read = parser.parse(source.as_bytes()).unwrap();
                let span = parser.find_json_span(source.as_str()).unwrap().value;
                assert_eq!((span.start.offset, span.end.offset), (2, 2 + token.len()));
                assert!(!read.more);
                read.value.into_owned()
            };
            let expected = match token {
                "9007199254740993" => "#exact:9007199254740993",
                other => other,
            };
            assert_eq!(crate::value::canonical_of(&saved.root()), expected);
            #[cfg(feature = "serde")]
            assert_eq!(crate::to_string(&saved.root()).unwrap(), token);
        }
        assert!(parser.parse("\"first\"\n{\"id\":1}").unwrap().more);
    }

    /// `more` says `parse_many` delivers a later root: on the clean loop's route the tail after the root
    /// is judged in its place (a same-line `{}` carries no mark of data, so it is prose), for text,
    /// valid bytes and the lossy copy of malformed bytes alike.
    #[test]
    fn more_agrees_with_parse_many_on_the_clean_route() {
        let policies = [
            AzaJsonParser::default(),
            AzaJsonParser {
                duplicate_keys: crate::AzaJsonDuplicateKeys::Resolve,
                ..AzaJsonParser::default()
            },
        ];
        let inputs: [&[u8]; 5] = [
            b"{\"b\":1} {}",
            b"{\"b\":1}\n{}",
            b"{\"b\":1} {\"c\":2}",
            b"{\"b\":1} thanks",
            b"{\"a\":\"\x80\x80\",\"b\":1} {}",
        ];
        for parser in &policies {
            for input in inputs {
                let many = parser.parse_many(input).count() > 1;
                let more = parser.parse(input).map(|s| s.more);
                assert_eq!(
                    more,
                    Ok(many),
                    "{:?}",
                    partial_json_repair_kernels::utf8_lossy(input)
                );
            }
        }
    }

    /// The clean loop answers exactly as recovery does on every input it accepts, and declines the
    /// rest (damage, several roots) to recovery; a counter proves
    /// which route ran.
    #[test]
    fn the_clean_loop_answers_as_recovery() {
        use alloc::{format, string::String, vec::Vec};
        let deep = format!("{}{}", "[".repeat(300), "]".repeat(300));
        let inputs: Vec<String> = [
            r#"{"a":[1,2.5,-3e2,"x\né",true,null,{}],"b":{"c":[]}}"#,
            r#"{"id":123456789012345678901234567890,"f":0.1}"#,
            r#"{"k":1,"k":2}"#,
            "  [1, 2]  ",
            r#"{"a":1"#,
            "[1,2] [3]",
            "prose {\"a\": 1}",
            "",
        ]
        .iter()
        .map(|s| String::from(*s))
        .chain([deep])
        .collect();
        for input in &inputs {
            let before = super::super::CLEAN_READS.with(core::cell::Cell::get);
            let read = AzaJsonParser::default().parse(input.as_str());
            let took = super::super::CLEAN_READS.with(core::cell::Cell::get) > before;
            super::super::YY_OFF.with(|off| off.set(true));
            let ours = AzaJsonParser::default().parse(input.as_str());
            super::super::YY_OFF.with(|off| off.set(false));
            assert_eq!(
                format!("{:?}", read.as_ref().map(|s| &s.value)),
                format!("{:?}", ours.as_ref().map(|s| &s.value)),
                "{input}"
            );
            assert_eq!(read.is_ok(), ours.is_ok(), "{input}");
            let clean = !input.trim().is_empty()
                && !input.contains("prose")
                && !input.contains("] [")
                && !input.ends_with("\"a\":1");
            assert_eq!(took, clean, "route for {input}");
        }
    }

    // Asking for diagnostics can change readers. Check the actual numeric nodes from a
    // quiet call so agreement between two rounded outputs cannot hide the loss.
    #[test]
    fn damaged_numbers_keep_digits_without_reports() {
        use crate::{AzaJson, AzaJsonInput, AzaJsonNumber};

        let text = "[ .50, -.0, +5, +.50E+2, +9007199254740993, .1e-400, +0x20000000000001, +9007199254740993., +1e400, +1.50 ]";
        for exact_numbers in [false, true] {
            let parser = AzaJsonParser {
                exact_numbers,
                ..AzaJsonParser::default()
            };
            for input in [
                AzaJsonInput::Text(text),
                AzaJsonInput::Bytes(text.as_bytes()),
            ] {
                let read = parser.parse(input).expect("damaged array");
                let AzaJson::Array(items) = read.value.root() else {
                    panic!("expected array");
                };
                if exact_numbers {
                    assert_eq!(
                        items.get(9),
                        Some(AzaJson::Number(AzaJsonNumber::Exact("1.50".into())))
                    );
                }
                for (index, digits) in [
                    (4, "9007199254740993"),
                    (5, "0.1e-400"),
                    (6, "9007199254740993"),
                    (7, "9007199254740993"),
                    (8, "1e400"),
                ] {
                    assert_eq!(
                        items.get(index),
                        Some(AzaJson::Number(AzaJsonNumber::Exact(digits.into()))),
                        "item {index}, exact_numbers={exact_numbers}"
                    );
                }
            }
        }
    }

    /// JavaScript's non-finite numbers stay numbers when recovery reads them (`docs/API.md`);
    /// `null` for them would be a value the input never spelled.
    #[test]
    fn non_finite_literals_stay_numbers_in_recovery() {
        let before = super::super::RECOVERED_READS.with(core::cell::Cell::get);
        let got = AzaJsonParser::default()
            .parse("[NaN, Infinity, -Infinity, undefined]")
            .expect("recovered");
        assert!(
            super::super::RECOVERED_READS.with(core::cell::Cell::get) > before,
            "recovery served it"
        );
        let crate::AzaJson::Array(items) = got.value.root() else {
            panic!("array root");
        };
        let items: alloc::vec::Vec<_> = items.iter().collect();
        let double = |at: usize| match &items[at] {
            crate::AzaJson::Number(crate::AzaJsonNumber::Double(value)) => *value,
            other => panic!("item {at} read as {other:?}"),
        };
        assert!(double(0).is_nan());
        assert_eq!([double(1), double(2)], [f64::INFINITY, f64::NEG_INFINITY]);
        assert!(matches!(items[3], crate::AzaJson::Undefined));
        // With JavaScript literals refused, each keeps its source spelling as text (`docs/API.md`).
        let refused = AzaJsonParser {
            recover: crate::AzaJsonRecoverSwitches::DEFAULT
                .without(crate::AzaJsonSwitchableRepair::NonJsonLiteral),
            ..AzaJsonParser::default()
        }
        .parse("[NaN, undefined]");
        let Err(failed) = &refused else {
            panic!("a refused literal fails the outcome: {refused:?}");
        };
        let crate::outcome::AzaJsonParseFailure::PolicyRefused {
            recovered: Some(recovery),
            ..
        } = &failed.failure
        else {
            panic!("refused with its recovery kept: {failed:?}");
        };
        let crate::AzaJson::Array(items) = recovery.value.root() else {
            panic!("array root");
        };
        let texts: alloc::vec::Vec<_> = items
            .iter()
            .map(|item| match item {
                crate::AzaJson::String(text) => text.lossy_text().into_owned(),
                other => panic!("refused literal read as {other:?}"),
            })
            .collect();
        assert_eq!(texts, ["NaN", "undefined"]);
    }

    /// Replay with a report can take another route. Exercise recovery with only one repair off,
    /// including the byte entry and the span projection which can lose the reader's refusal.
    #[test]
    fn recovery_refuses_disabled_member_repairs() {
        // Either public verb can fall back independently and still return the expected value.
        fn on_recovery<T, E>(
            text: &str,
            verb: &str,
            call: impl FnOnce() -> Result<T, E>,
        ) -> Result<T, E> {
            // The clean loop can serve ordinary calls (including a trailing comma). Only recovery
            // can deliver the disabled repair's typed refusal.
            let whole = || super::super::CLEAN_READS.with(core::cell::Cell::get);
            let recovered = || super::super::RECOVERED_READS.with(core::cell::Cell::get);
            let before = (whole(), recovered());
            let result = call();
            assert!(
                recovered() > before.1 || (result.is_ok() && whole() > before.0),
                "{verb} skipped recovery for {text}"
            );
            result
        }

        use crate::{AzaJsonInput, AzaJsonPathStep::*, AzaJsonSwitchableRepair::*};
        let key = |k: &'static str| Key(k.into());
        let a = [key("a")];
        let cases: &[(&str, _, usize, &[_], &str)] = &[
            ("{'a':1}", SingleQuote, 1, &[], r#"{"a":1}"#),
            ("['x']", SingleQuote, 1, &[Index(0)], r#"["x"]"#),
            (r#"{"a":'x'}"#, SingleQuote, 5, &a, r#"{"a":"x"}"#),
            (r#"{"a":“x”}"#, ForeignQuote, 5, &a, r#"{"a":"x"}"#),
            (r#"{"a"::1}"#, ExtraColon, 5, &a, r#"{"a":1}"#),
            (r#"{"a" 1}"#, MissingColon, 5, &a, r#"{"a":1}"#),
            (r#"{"a":1 "b":2}"#, MissingComma, 7, &[], r#"{"a":1,"b":2}"#),
            (r#"{"a":}"#, DroppedMember, 1, &a, "{}"),
            (
                r#"{"a":"x", "b":...,"c":1}"#,
                DroppedMember,
                10,
                &[key("b")],
                r#"{"a":"x","c":1}"#,
            ),
            (
                r#"{"a":1 {"x":1} "b":2}"#,
                MissingComma,
                15,
                &[],
                r#"{"a":1,"b":2}"#,
            ),
            (r#"{"a\u0062":}"#, DroppedMember, 1, &[key("ab")], "{}"),
            (
                r#"{a:1, b:, c:3}"#,
                DroppedMember,
                6,
                &[key("b")],
                r#"{"a":1,"c":3}"#,
            ),
            (r#"{a:1,'b':}"#, DroppedMember, 5, &[key("b")], r#"{"a":1}"#),
            (
                r#"{a:1,'\u0062':}"#,
                DroppedMember,
                5,
                &[key("b")],
                r#"{"a":1}"#,
            ),
            (r#"{a:1,"b":}"#, DroppedMember, 5, &[key("b")], r#"{"a":1}"#),
            (r#"{'c':1,"a"::1}"#, ExtraColon, 11, &a, r#"{"c":1,"a":1}"#),
            (
                "{'x':1, \"a\":[1, /*hey*/ ]}",
                TrailingComma,
                14,
                &[key("a"), Index(1)],
                r#"{"x":1,"a":[1]}"#,
            ),
            (
                "{'x':1, # note\n\"b\":2}",
                CommentRemoved,
                8,
                &[],
                r#"{"x":1,"b":2}"#,
            ),
            (r#"{"a" "b":2}"#, DroppedMember, 1, &a, r#"{"b":2}"#),
            (r#"{"a":,"b":2}"#, DroppedMember, 1, &a, r#"{"b":2}"#),
            (
                r#"{"a":[1], [2], "b":3}"#,
                DroppedMember,
                10,
                &[],
                r#"{"a":[1],"b":3}"#,
            ),
            (
                r#"{"x":[{"a":}]}"#,
                DroppedMember,
                7,
                &[key("x"), Index(0), key("a")],
                r#"{"x":[{}]}"#,
            ),
            ("[1,]", TrailingComma, 2, &[Index(1)], "[1]"),
            (
                "{\"a\":1, # note\n\"b\":2}",
                CommentRemoved,
                8,
                &[],
                r#"{"a":1,"b":2}"#,
            ),
            (
                r#"{"a":1, <!-- x --> "b":2}"#,
                CommentRemoved,
                8,
                &[],
                r#"{"a":1,"b":2}"#,
            ),
        ];
        for &(text, kind, at, path, want) in cases {
            let mut parser = AzaJsonParser::default();
            parser.recover = parser.recover.without(kind);
            for input in [
                AzaJsonInput::Text(text),
                AzaJsonInput::Bytes(text.as_bytes()),
            ] {
                let default = AzaJsonParser::default();
                let read = on_recovery(text, "parse", || default.parse(input)).expect(text);
                let span = on_recovery(text, "span", || default.find_json_span(input)).expect(text);
                assert_eq!(
                    (span.value.start.offset, span.value.end.offset),
                    (0, text.len()),
                    "{text}"
                );
                assert_eq!(
                    crate::to_string(&read.value.root()).unwrap(),
                    want,
                    "{text}"
                );
                let failed = on_recovery(text, "parse without repair", || parser.parse(input));
                let refused =
                    on_recovery(text, "span without repair", || parser.find_json_span(input));
                for failure in [failed.expect_err(text), refused.expect_err(text)] {
                    let crate::AzaJsonParseFailure::PolicyRefused {
                        issue,
                        recovered: Some(data),
                    } = failure.failure
                    else {
                        panic!("{text}: expected refusal with recovery");
                    };
                    assert_eq!(
                        (issue.refused, issue.at.offset, issue.path.as_slice()),
                        (Some(kind), at, path),
                        "{text}"
                    );
                    assert_eq!(
                        crate::to_string(&data.value.root()).unwrap(),
                        want,
                        "{text}"
                    );
                }
            }
        }
    }

    #[test]
    fn copy_member_boundaries() {
        // The document outlives the caller's bytes. Recovered keys and values must stay
        // readable alongside an escape that cannot borrow its spelling.
        let saved = {
            let input = alloc::string::String::from(r#"{a:1,b:'text','c':'x\ny'}"#);
            AzaJsonParser::default()
                .parse(input.as_str())
                .unwrap()
                .into_owned()
        };
        assert_eq!(
            crate::to_string(&saved.value.root()).unwrap(),
            r#"{"a":1,"b":"text","c":"x\ny"}"#
        );
        // The first object ends at the next record, even when the clean reader already
        // consumed its only key and left the comma for recovery.
        let records = "{\"id\":2,\n{\"id\":3}\n";
        let plain = AzaJsonParser::default();
        for input in [
            crate::AzaJsonInput::Text(records),
            crate::AzaJsonInput::Bytes(records.as_bytes()),
        ] {
            let root = plain.parse(input).unwrap();
            assert_eq!(crate::to_string(&root.value.root()).unwrap(), r#"{"id":2}"#);
            assert!(root.more);
            let span = plain.find_json_span(input).unwrap();
            assert_eq!(span.value.start.offset, 0);
            assert!(span.more);
        }
        use crate::AzaJsonSwitchableRepair::*;
        let mut parser = AzaJsonParser::default();
        for (text, kind) in [
            ("['x']", ForeignQuote),
            ("[“x”]", SingleQuote),
            (r#"{"a":/*ok*/1}"#, MissingColon),
            (r#"{"a" "b":2}"#, MissingColon),
            (r#"{"a":,"b":2}"#, MissingComma),
            ("[1]", TrailingComma),
        ] {
            parser.recover = crate::AzaJsonRecoverSwitches::DEFAULT.without(kind);
            parser.parse(text).expect(text);
            parser.find_json_span(text).expect(text);
        }
        let mut parser = AzaJsonParser::default();
        parser.recover = parser.recover.without(TrailingComma);
        let text = "[1]\n[2,]";
        assert!(parser.parse(text).unwrap().more);
        assert!(parser.find_json_span(text).unwrap().more);
    }

    /// Check the value and the route together so fallback cannot hide a missed recovery rule.
    #[test]
    fn copy_recovery_rules() {
        let broken = r#"{"a":"he said "hi" ok"}"#;
        assert!(AzaJsonParser::strict().parse(broken).is_err());
        let cases: &[(&str, &str)] = &[
            (r#"{"a": , ""#, "{}"),
            (r#"{"a": , "b"#, "{}"),
            ("{\"a\": , #note\n\"b\":2}", r#"{"b":2}"#),
            // Comments between members.
            ("{\"a\": 1, # note\n \"b\": 2}", r#"{"a":1,"b":2}"#),
            ("{\"a\": 1, <!-- note --> \"b\": 2}", r#"{"a":1,"b":2}"#),
            // A key written without its value.
            (r#"{"a" "b": 2}"#, r#"{"b":2}"#),
            (r#"{"a": , "b": 2}"#, r#"{"b":2}"#),
            // Strings joined by `+`.
            (
                "{\"a\": \"x\" +\n \"y\" + \"z\", \"b\": 1}",
                r#"{"a":"xyz","b":1}"#,
            ),
            // Calls of one argument, ellipsis, tuples.
            (
                r#"{"id": ObjectId("5f1"), "d": ISODate("2020")}"#,
                r#"{"id":"5f1","d":"2020"}"#,
            ),
            // A long integer keeps every digit: the argument is read as any number is.
            (
                "[NumberLong(9007199254740993), new Date(1)]",
                "[9007199254740993,1]",
            ),
            ("[1, 2, ...]", "[1,2]"),
            (r#"{"a": 1, "b": ...}"#, r#"{"a":1}"#),
            (r#"{"a": ..., "b": 1}"#, r#"{"b":1}"#),
            (
                r#"{"a": (1, "x", (2, "y")), "b": "(z)"}"#,
                r#"{"a":[1,"x",[2,"y"]],"b":"(z)"}"#,
            ),
            // The value-start rules at the four positions: the root's first
            // value, a member after an earlier repair, an array item, inside a nested container.
            (r#"{"a": ObjectId("r")}"#, r#"{"a":"r"}"#),
            ("[(1, 2,)]", "[[1,2]]"),
            (
                r#"{"a": 'x', "b": ObjectId("1"), "c": (3,), "d": ...}"#,
                r#"{"a":"x","b":"1","c":[3]}"#,
            ),
            ("[1, \u{2026}, (), new Date(2)]", "[1,[],2]"),
            (
                r#"{"o": [{"p": NumberInt(4), "q": ...}, ((5))]}"#,
                r#"{"o":[{"p":4},[[5]]]}"#,
            ),
            // Doubled and tripled quotes.
            (r#"{"a": """x y"""}"#, r#"{"a":"x y"}"#),
            (r#"{"t": "he said ""hi"""}"#, r#"{"t":"he said \"hi\""}"#),
            // Foreign quote spellings and a key missing its opening quote.
            ("{\"code\": ```py\nx=1\\n\n```}", r#"{"code":"x=1\\n"}"#),
            (
                "{\"a\": \u{201c}x y\u{201d}, \"b\": \u{2018}z\u{2019}}",
                r#"{"a":"x y","b":"z"}"#,
            ),
            ("{&quot;a&quot;: &quot;x&quot;}", r#"{"a":"x"}"#),
            (r#"{\"a\": \"x\"}"#, r#"{"a":"x"}"#),
            (r#"{'a': 'it's', 'b': "c"}"#, r#"{"a":"it's","b":"c"}"#),
            (r#"{a":1}"#, r#"{"a":1}"#),
            // Keys written inside arrays.
            (r#"{"a": [1, 2, "b": 3}"#, r#"{"a":[1,2],"b":3}"#),
            (r#"["a": 1, "b": 2]"#, r#"[{"a":1,"b":2}]"#),
            // A byte recovery's `chars::ends_scalar` does not end a number with continues it as
            // one word (s59: a malformed byte reaches recovery as `MALFORMED_BYTE`, `?`), at the
            // four positions.
            ("[1?,2]", r#"["1?",2]"#),
            (r#"{"a": 1?}"#, r#"{"a":"1?"}"#),
            (r#"{"a": 'x', "b": 2!}"#, r#"{"a":"x","b":"2!"}"#),
            ("[[3@], 4]", r#"[["3@"],4]"#),
        ];
        let mut wrong = alloc::vec::Vec::new();
        for &(input, want) in cases {
            let before = super::super::RECOVERED_READS.with(core::cell::Cell::get);
            let got = AzaJsonParser::default()
                .parse(input)
                .map(|done| crate::to_string(&done.value.root()).expect("writes"));
            let served = super::super::RECOVERED_READS.with(core::cell::Cell::get) > before;
            if !served || got.as_deref().ok() != Some(want) {
                wrong.push(alloc::format!(
                    "{input}: served={served} got={got:?} want={want}"
                ));
            }
        }
        assert!(wrong.is_empty(), "{}", wrong.join("\n"));
    }

    /// A reported parse reads values that start with a wrapper call, a tuple or an ellipsis as an
    /// unreported one does, at the four positions.
    #[test]
    fn a_report_changes_no_value_start_rule() {
        let cases: &[(&str, &str)] = &[
            (
                r#"{"id": ObjectId("5f1"), "n": NumberLong(5), "t": new Date(1)}"#,
                r#"{"id":"5f1","n":5,"t":1}"#,
            ),
            (
                r#"{"a": 'x', "b": ObjectId("1"), "c": (3,), "d": ...}"#,
                r#"{"a":"x","b":"1","c":[3]}"#,
            ),
            ("[1, \u{2026}, (), new Date(2)]", "[1,[],2]"),
            (
                r#"{"o": [{"p": NumberInt(4), "q": ...}, ((5))]}"#,
                r#"{"o":[{"p":4},[[5]]]}"#,
            ),
            (
                r#"{"a":[1, 2, ...],"b": ..., "c":[…]}"#,
                r#"{"a":[1,2],"c":[]}"#,
            ),
            (
                r#"{"a": (1, "x", (2, y)), "b": "(z)"}"#,
                r#"{"a":[1,"x",[2,"y"]],"b":"(z)"}"#,
            ),
        ];
        let reported = AzaJsonParser {
            diagnostics: crate::AzaJsonDiagnosticsMode::On,
            ..AzaJsonParser::default()
        };
        let mut wrong = alloc::vec::Vec::new();
        for &(input, want) in cases {
            let got = reported
                .parse(input)
                .map(|done| crate::to_string(&done.value.root()).expect("writes"));
            if got.as_deref().ok() != Some(want) {
                wrong.push(alloc::format!("{input}: got={got:?} want={want}"));
            }
        }
        assert!(wrong.is_empty(), "{}", wrong.join("\n"));
    }

    /// A number token the end cut reads as it reads mid-input: a trailing dot is a number (`[1., 2]`
    /// is `[1, 2]`), so `[1, 0.` holds `0` with a `number` cut; a radix prefix or a lone point with
    /// no digit (`0x`, `.`) spells no number yet and is held back as `missing`, never the string.
    #[test]
    fn a_cut_number_reads_as_it_reads_mid_input() {
        fn parse(input: &str) -> crate::AzaJsonSuccess<'_, crate::AzaJsonDocument<'_>> {
            AzaJsonParser::default().parse(input).expect("recovered")
        }
        let show = |input: &str| alloc::format!("{:?}", parse(input).value.root());
        for (input, mid) in [("[1., 2]", "[1, 2]"), ("[5., -1.e2, +3.]", "[5, -100, 3]")] {
            assert_eq!(show(input), show(mid), "{input}");
        }
        for (input, cut, kind) in [
            ("[1, 0.", "[1, 0]", crate::AzaJsonCutKind::Number),
            ("[1, 0x", "[1]", crate::AzaJsonCutKind::Missing),
            ("[1, .", "[1]", crate::AzaJsonCutKind::Missing),
            ("[1, 1e", "[1]", crate::AzaJsonCutKind::Missing),
        ] {
            let got = parse(input);
            assert_eq!(
                alloc::format!("{:?}", got.value.root()),
                show(cut),
                "{input}"
            );
            let got_kind = got.completion.and_then(|c| Some(c.cut.as_ref()?.kind));
            assert_eq!(got_kind, Some(kind), "{input}");
        }
        assert_eq!(show("0."), alloc::format!("{:?}", parse("0").value.root()));
    }

    /// The one literal rule (`scalars/literal.rs`) on whole input: every form real output carries,
    /// any case and one sign, reads as its value; a finished word short of a form (`tru,`), a
    /// source-code name (`f64::NAN`) or a signed non-number stays text; a literal the end cut short
    /// shows its value and the cut says so, while one below its floor is held back.
    #[test]
    fn literal_forms_and_cut_prefixes_read_by_one_rule() {
        use crate::AzaJson::{Bool, Null, Number, String as Text, Undefined};
        use crate::AzaJsonNumber::Double;
        let items = |input: &str| {
            let got = AzaJsonParser::default().parse(input).expect("recovered");
            let crate::AzaJson::Array(items) = got.value.root() else {
                panic!("array root: {input}");
            };
            let items: alloc::vec::Vec<_> = items
                .iter()
                .map(|item| alloc::format!("{item:?}"))
                .collect();
            (
                items,
                got.completion
                    .and_then(|mut completion| completion.cut.take()),
            )
        };
        let show = |value: crate::AzaJson<'_>| alloc::format!("{value:?}");
        let (inf, neg) = (
            show(Number(Double(f64::INFINITY))),
            show(Number(Double(f64::NEG_INFINITY))),
        );
        let text = |t: &'static str| show(Text(t.into()));
        // `Debug` of NaN is stable (`NaN`), so NaN items compare by their printed form too.
        let nan = show(Number(Double(f64::NAN)));
        let (got, _) = items(
            "[nan, -nan(ind), NAN, .nan, inf, -INF, +Infinity, \u{221e}, \u{2212}inf, .inf, undefined, None, nil, ~, NULL, True]",
        );
        assert_eq!(
            got,
            [
                nan.clone(),
                nan.clone(),
                nan.clone(),
                nan,
                inf.clone(),
                neg.clone(),
                inf.clone(),
                inf.clone(),
                neg,
                inf.clone(),
                show(Undefined),
                show(Null),
                show(Null),
                show(Null),
                show(Null),
                show(Bool(true)),
            ]
        );
        let (got, _) =
            items("[Inf, Infin, nul, tru, fals, undef, f64::NAN, -true, na, no, fal, und]");
        assert_eq!(
            got,
            [
                inf.clone(),
                text("Infin"),
                text("nul"),
                text("tru"),
                text("fals"),
                text("undef"),
                text("f64::NAN"),
                text("-true"),
                text("na"),
                text("no"),
                text("fal"),
                text("und"),
            ]
        );
        // MSVC forms begin with a digit, so the number reader meets them first and must hand the
        // word over; a shape `printf` rounded (`1.#J`) stays text, a plain number stays a number.
        let (got, _) = items("[1.#INF00, -1.#INF, -1.#IND000, 1.#QNAN0, 1.#J, 1.5]");
        assert_eq!(
            got,
            [
                inf.clone(),
                show(Number(Double(f64::NEG_INFINITY))),
                show(Number(Double(f64::NAN))),
                show(Number(Double(f64::NAN))),
                text("1.#J"),
                show(Number(Double(1.5))),
            ]
        );
        // A lone cut short form at the root stays undecided: prose holding `tru` never becomes a
        // value, only a value already read as JSON reads a cut short form.
        assert!(AzaJsonParser::default().parse("tru").is_err());
        let (got, cut) = items("[1, Infi");
        assert_eq!(got, [show(Number(Double(1.0))), inf]);
        let cut = cut.expect("cut");
        assert_eq!(
            (cut.kind, cut.text.as_deref()),
            (crate::AzaJsonCutKind::Literal, Some("Infi"))
        );
        // Nested, after JSON's own first letter (`t` opens the strict reader's `true`).
        let (got, cut) = items("[1, [tru");
        assert!(got[1].contains("Bool(true)"), "{got:?}");
        assert_eq!(cut.expect("cut").kind, crate::AzaJsonCutKind::Literal);
        for input in ["[true", "[1, true", "[false", "[null"] {
            let cut = items(input).1.expect("open array");
            assert_eq!(cut.kind, crate::AzaJsonCutKind::Between, "{input}");
            assert!(cut.path.is_empty() && cut.text.is_none());
        }
        let missing = items("[1e+").1.expect("unfinished exponent");
        assert_eq!(missing.path, [crate::AzaJsonPathStep::Index(0)]);
        assert_eq!(missing.text.as_deref(), Some("1e+"));
        let (got, cut) = items("[1, fa");
        assert_eq!(got, [show(Number(Double(1.0)))]);
        assert_eq!(cut.expect("cut").kind, crate::AzaJsonCutKind::Missing);
    }

    /// `skip` on damaged input is served by recovery: the named member is pruned from the
    /// recovered value.
    #[cfg(feature = "select")]
    #[test]
    fn skip_on_damaged_input_is_served_by_recovery() {
        let parser = AzaJsonParser {
            skip: alloc::vec![alloc::vec![crate::AzaJsonPathSegment::Key("b".into())]].into(),
            ..AzaJsonParser::default()
        };
        let before = super::super::RECOVERED_READS.with(core::cell::Cell::get);
        let read = parser
            .parse("{'a': 1, 'b': [2, 3], c: 'x'}")
            .expect("damaged object");
        assert_eq!(crate::canonical_of(&read.value), r#"{"a":1,"c":"x"}"#);
        assert_eq!(
            super::super::RECOVERED_READS.with(core::cell::Cell::get),
            before + 1
        );
    }

    /// Each answer to damaged input is the value a caller needs, written as clean JSON: no member the input never
    /// spelled, no text lost, escapes decoded.
    #[test]
    fn damaged_input_gives_the_caller_value() {
        let cases = [
            (
                "```json\n{\"a\": [1, 2], \"b\": true}\n```",
                r#"{"a":[1,2],"b":true}"#,
            ),
            ("Here it is: {\"a\": 1} Hope this helps.", r#"{"a":1}"#),
            (
                "{\"a\": 1, /* note */ \"b\": 2 // end\n}",
                r#"{"a":1,"b":2}"#,
            ),
            ("{\"a\": [1, 2, ], \"b\": 3, }", r#"{"a":[1,2],"b":3}"#),
            ("[1 2 3]", "[1,2,3]"),
            (
                "{\"a\": True, \"b\": None, \"c\": False}",
                r#"{"a":true,"b":null,"c":false}"#,
            ),
            // A quote that is text never splits the string into a made-up member.
            (r#"{"t": "He said "no"."}"#, r#"{"t":"He said \"no\"."}"#),
            // A bare word is read whole, never resumed mid-word.
            ("{\"a\": tail, \"b\": 2}", r#"{"a":"tail","b":2}"#),
            // A literal finished before the word went on is no value: the word stays text.
            ("{\"a\": nullish, \"b\": 2}", r#"{"a":"nullish","b":2}"#),
            // Unicode spaces are layout: the comment after one is no part of the word.
            ("{\"a\": foo\u{3000}// note\n}", r#"{"a":"foo"}"#),
            (
                "{\"a\": hello world, \"b\": 2}",
                r#"{"a":"hello world","b":2}"#,
            ),
            // Values joined by a comma touching the first are one array (`docs/API.md`).
            ("[1],[2]", "[[1],[2]]"),
            // Numbers spelled outside JSON read by recovery's own number grammar, under the default
            // `hex-number` and `leading-plus-number` switches, as the root `0x2a` reads. JavaScript's
            // non-JSON values are pinned by `non_finite_literals_stay_numbers_in_recovery`.
            ("{\"a\": 0x2a}", r#"{"a":42}"#),
            ("[+.5]", "[0.5]"),
            (r#"{"a": 1, "b": [2"#, r#"{"a":1,"b":[2]}"#),
            (r#"{"a": "cut te"#, r#"{"a":"cut te"}"#),
        ];
        for (input, expected) in cases {
            let count = || {
                super::super::RECOVERED_READS.with(core::cell::Cell::get)
                    + super::super::CLEAN_READS.with(core::cell::Cell::get)
            };
            let before = count();
            let got = AzaJsonParser::default().parse(input);
            assert!(count() > before, "{input}: neither route counted it");
            let want = AzaJsonParser::default()
                .parse(expected)
                .expect("clean")
                .value;
            assert_eq!(got.map(|s| s.value).ok(), Some(want), "{input}");
        }
    }

    /// A whole parse never depends on the host stack (`SECURITY.md`): deep input, clean or cut,
    /// at any depth, parses and drops on a 256 KiB thread.
    #[test]
    fn whole_parse_runs_on_a_small_stack_at_any_depth() {
        use alloc::format;
        for depth in [10, 100, 253, 300, 20_000] {
            for close in [true, false] {
                let worker = std::thread::Builder::new()
                    .stack_size(256 * 1024)
                    .spawn(move || {
                        let tail = if close {
                            "}".repeat(depth)
                        } else {
                            alloc::string::String::new()
                        };
                        let text = format!("{}true{tail}", "{\"items\":".repeat(depth));
                        let parser = AzaJsonParser {
                            max_depth: core::num::NonZeroUsize::MAX,
                            ..AzaJsonParser::default()
                        };
                        drop(parser.parse(text.as_str()));
                    });
                assert!(
                    worker.expect("spawn").join().is_ok(),
                    "depth {depth} closed {close}"
                );
            }
        }
    }

    /// Options the finished tree settles (a dangerous-key policy, `object_only`, a report) give the
    /// same whole outcome, report included, on the clean loop as in recovery, and the clean loop answers
    /// exactly the clean inputs whose tree passes the option's check.
    #[test]
    fn whole_parse_options_settled_on_the_tree_answer_as_recovery() {
        use crate::{AzaJsonDangerousKeyPolicy as Policy, AzaJsonDiagnosticsMode as Mode};
        use alloc::{format, vec::Vec};
        let backslash = char::from(92);
        let escaped = format!("{{\"a\":[{{\"{backslash}u005f_proto__\":1}}]}}");
        let inputs: Vec<&str> = alloc::vec![
            r#"{"a":1,"b":[{"c":null}]}"#,
            r#"[{"a":1},2]"#,
            r#"{"a":{"constructor":"Acme"},"b":2}"#,
            r#"[{"__proto__":{"x":1}}]"#,
            &escaped,
            r#""text""#,
            r#"{"a":1"#,
        ];
        let parsers = [
            AzaJsonParser {
                on_dangerous_key: Policy::Drop,
                ..AzaJsonParser::default()
            },
            AzaJsonParser {
                on_dangerous_key: Policy::Reject,
                ..AzaJsonParser::default()
            },
            AzaJsonParser {
                object_only: true,
                ..AzaJsonParser::default()
            },
            AzaJsonParser {
                diagnostics: Mode::On,
                ..AzaJsonParser::default()
            },
            AzaJsonParser {
                diagnostics: Mode::On,
                on_dangerous_key: Policy::Drop,
                ..AzaJsonParser::default()
            },
        ];
        for (p, parser) in parsers.iter().enumerate() {
            for input in &inputs {
                let before = super::super::CLEAN_READS.with(core::cell::Cell::get);
                let read = parser.parse(*input);
                let took = super::super::CLEAN_READS.with(core::cell::Cell::get) > before;
                super::super::YY_OFF.with(|off| off.set(true));
                let ours = parser.parse(*input);
                super::super::YY_OFF.with(|off| off.set(false));
                assert_eq!(
                    format!("{read:?}"),
                    format!("{ours:?}"),
                    "parser {p} on {input}"
                );
                let dangerous = input.contains("constructor") || input.contains("proto");
                let expected = !input.ends_with("\"a\":1")
                    && match p {
                        0 => true,
                        1 => !dangerous,
                        2 => input.starts_with('{'),
                        3 => true,
                        // A report lists what a policy changed, so recovery reads such input.
                        _ => !dangerous,
                    };
                assert_eq!(took, expected, "route of parser {p} on {input}");
            }
        }
    }

    /// The clean loop reads strings as recovery does at every length and stop offset: a quote or
    /// backslash escape, a raw control byte, or no closing quote,
    /// placed at each byte of strings up to 100 bytes, which crosses the scan's one-block and
    /// two-block steps and the padding's own quote.
    #[test]
    fn whole_parse_strings_answer_as_recovery_at_every_stop() {
        use alloc::{format, string::String, vec::Vec};
        let backslash = char::from(92);
        let mut inputs = Vec::new();
        for len in 0..100 {
            let plain = "a".repeat(len);
            inputs.push(format!("{{\"k\":\"{plain}\"}}"));
            inputs.push(format!("[\"{plain}"));
            for at in 0..=len {
                let (head, tail) = plain.split_at(at);
                for stop in [
                    format!("{backslash}\""),
                    format!("{backslash}{backslash}"),
                    String::from(char::from(1)),
                ] {
                    inputs.push(format!("{{\"k\":\"{head}{stop}{tail}\",\"n\":1}}"));
                }
            }
        }
        for input in &inputs {
            let before = super::super::CLEAN_READS.with(core::cell::Cell::get);
            let read = AzaJsonParser::default().parse(input.as_str());
            let took = super::super::CLEAN_READS.with(core::cell::Cell::get) > before;
            super::super::YY_OFF.with(|off| off.set(true));
            let ours = AzaJsonParser::default().parse(input.as_str());
            super::super::YY_OFF.with(|off| off.set(false));
            assert_eq!(
                format!("{:?}", read.as_ref().map(|s| &s.value)),
                format!("{:?}", ours.as_ref().map(|s| &s.value)),
                "{input:?}"
            );
            // The clean loop keeps raw controls as text, as recovery does.
            let clean = input.ends_with('}');
            assert_eq!(took, clean, "route for {input:?}");
        }
    }
}

#[cfg(test)]
mod key_policy_tests {
    use alloc::format;
    use alloc::string::String;

    /// `Resolve` and a dangerous-key policy on the clean loop answer what recovery answers, on input
    /// with and without a repeat or a dangerous key (escaped spellings and wide objects included),
    /// and the clean loop serves the inputs that hold none.
    #[test]
    fn key_policies_on_the_clean_loop_answer_what_recovery_answers() {
        let wide = format!(
            "{{{}}}",
            (0..40)
                .map(|i| format!("\"k{i}\":{i}"))
                .collect::<alloc::vec::Vec<_>>()
                .join(",")
        );
        let wide_repeat = format!("{},\"k3\":9}}", &wide[..wide.len() - 1]);
        let cases: [(String, bool); 9] = [
            (r#"[{"a":1,"b":{"a":2}},{"a":3}]"#.into(), true),
            (r#"{"a":1,"b":2,"a":3}"#.into(), false),
            (r#"[{"x":{"y":1,"y":2}}]"#.into(), false),
            (r#"{"__proto__":{"a":1}}"#.into(), false),
            (r#"{"a":[{"constructor":1}]}"#.into(), false),
            (r#"{"a":[{"__proto__":1}]}"#.into(), false),
            (r#"{"a__b":"constructor"}"#.into(), false),
            (wide.clone(), true),
            (wide_repeat, false),
        ];
        for policy in 0..2 {
            let parser = crate::AzaJsonParser {
                duplicate_keys: if policy == 0 {
                    crate::AzaJsonDuplicateKeys::Resolve
                } else {
                    crate::AzaJsonDuplicateKeys::Keep
                },
                on_dangerous_key: if policy == 1 {
                    crate::AzaJsonDangerousKeyPolicy::Drop
                } else {
                    crate::AzaJsonDangerousKeyPolicy::Keep
                },
                ..crate::AzaJsonParser::default()
            };
            for (input, clean) in &cases {
                let before = super::super::CLEAN_READS.with(core::cell::Cell::get);
                let ours = parser.parse(input.as_str());
                let served = super::super::CLEAN_READS.with(core::cell::Cell::get) > before;
                super::super::YY_OFF.with(|off| off.set(true));
                let want = parser.parse(input.as_str());
                super::super::YY_OFF.with(|off| off.set(false));
                assert_eq!(
                    ours.ok().map(|s| s.value),
                    want.ok().map(|s| s.value),
                    "policy {policy}: {input}"
                );
                if *clean {
                    assert!(served, "policy {policy}: the clean loop must serve {input}");
                }
            }
        }
    }
}
