//! Selected calls on whole input: what names the matches in the first value, or in every one.

use alloc::boxed::Box;
use alloc::vec::Vec;

use super::matched::{Answer, EveryMatch, FirstMatches, SelectedItem};
use super::{AzaJsonInput, AzaJsonMatches, AzaJsonOperation};
use crate::options::AzaJsonSelectedParser;
use crate::outcome::{AzaJsonMatch, AzaJsonOutcome, AzaJsonParseFailure};
use crate::report::{AzaJsonPosition, AzaJsonSpan, AzaJsonUnit};
use crate::value::AzaJsonString;
use core::num::NonZeroUsize;
use core::task::Poll;

/// How many paths a stopped read looks up one by one. Each lookup starts at the front, so many of them
/// would cost more than one read for all.
const LOOKED_UP: usize = 8;

impl AzaJsonSelectedParser {
    /// The selected nodes in the first recognized root.
    pub fn parse<'a>(
        &self,
        input: impl Into<AzaJsonInput<'a>>,
    ) -> AzaJsonOutcome<'a, AzaJsonMatches<'a>, AzaJsonParseFailure<'a, AzaJsonMatches<'a>>> {
        let input = input.into();
        if let Some(done) = self.looked_up(input) {
            return Ok(done);
        }
        FirstMatches::read(self, input, Answer::VALUES)
    }

    /// Starts [`AzaJsonSelectedParser::parse`] as an operation the caller advances in bounded steps.
    pub fn operation<'a>(
        &self,
        input: impl Into<AzaJsonInput<'a>>,
    ) -> AzaJsonOperation<'a, '_, AzaJsonMatches<'a>, AzaJsonParseFailure<'a, AzaJsonMatches<'a>>>
    {
        AzaJsonOperation::selected(self, input.into(), Answer::VALUES)
    }

    /// Starts [`AzaJsonSelectedParser::find_json_span`] as an operation the caller advances in
    /// bounded steps.
    pub fn span_operation<'a>(
        &self,
        input: impl Into<AzaJsonInput<'a>>,
    ) -> AzaJsonOperation<
        'a,
        '_,
        Vec<AzaJsonMatch<'a, AzaJsonSpan>>,
        AzaJsonParseFailure<'a, AzaJsonMatches<'a>>,
    > {
        AzaJsonOperation::selected(self, input.into(), Answer::SPANS)
    }

    /// Starts [`AzaJsonSelectedParser::repair`] as an operation the caller advances in bounded
    /// steps.
    pub fn repair_operation<'a>(
        &self,
        input: impl Into<AzaJsonInput<'a>>,
    ) -> AzaJsonOperation<
        'a,
        '_,
        Vec<AzaJsonMatch<'a, AzaJsonString<'a>>>,
        AzaJsonParseFailure<'a, AzaJsonMatches<'a>>,
    > {
        AzaJsonOperation::selected(self, input.into(), Answer::TEXTS)
    }

    /// Every selected node in the input. Source occurrences close children before parents.
    pub fn parse_many<'a>(
        &self,
        input: impl Into<AzaJsonInput<'a>>,
    ) -> AzaJsonSelectedManyOperation<'a, '_> {
        let input = input.into();
        // Only what no reader has to be tried for: a document walk, or a search whose every label is
        // absent. The source proves valid UTF-8 bytes to be text (one bulk pass).
        let route = if (self.document_walk_serves(0) || self.searches_labels())
            && let crate::units::Units::Text(text) = super::source::Source::new(input).input
        {
            Route::Untried(text)
        } else {
            Route::values(self, input)
        };
        AzaJsonSelectedManyOperation {
            parser: self,
            route,
        }
    }

    /// A stopped read (`stop_after_matches`) of paths that lead straight to their first matches: each
    /// is looked up without reading what stands before it, and what follows the last is not looked at.
    /// `None` hands the read to recovery: a path without a match, input a lookup cannot place, UTF-16,
    /// matches inside each other, an option that changes a value.
    fn looked_up<'a>(
        &self,
        input: AzaJsonInput<'a>,
    ) -> Option<crate::outcome::AzaJsonSuccess<'a, AzaJsonMatches<'a>>> {
        if !self.selection.stop_when_matched || self.occurrences {
            return None;
        }
        let input = match input {
            AzaJsonInput::Text(text) => text.as_bytes(),
            AzaJsonInput::Bytes(bytes) => bytes,
            AzaJsonInput::Utf16(_) => return None,
        };
        let asked = self.parser.exact_numbers || self.parser.locations;
        let limit = match self.raw_limit {
            // It is read as the parser reads any value, so its numbers keep their spelling, and where
            // it stands is known.
            None if asked => crate::get::raw_limit(&crate::AzaJsonParser {
                exact_numbers: false,
                locations: false,
                ..self.parser.clone()
            }),
            limit => limit,
        };
        if input.len() > limit?.get() {
            return None;
        }
        let paths = self.selection.untested_paths()?;
        if paths.len() > LOOKED_UP {
            return None;
        }
        let mut places: Vec<(usize, &str, crate::AzaJsonSelectorIds)> =
            Vec::with_capacity(paths.len());
        for (id, path) in paths.iter().enumerate() {
            let text = crate::yy::search::first_match(input, path, self.parser.max_depth.get())?;
            // The text borrows the input, so its offset is exact.
            let start = (text.as_ptr() as usize).checked_sub(input.as_ptr() as usize)?;
            let place = places.partition_point(|&(other, ..)| other < start);
            match places.get_mut(place) {
                Some((at, same, ids)) if *at == start && same.len() == text.len() => ids.push(id),
                _ => {
                    let mut ids = crate::AzaJsonSelectorIds::default();
                    ids.push(id);
                    places.insert(place, (start, text, ids));
                }
            }
        }
        places
            .is_sorted_by(|a, b| a.0 + a.1.len() <= b.0)
            .then(|| self.matches_of(input, places))
            .flatten()
    }

    /// The matches whose texts stand at `places` of `input`, in its order and apart.
    fn matches_of<'a>(
        &self,
        input: &'a [u8],
        places: Vec<(usize, &'a str, crate::AzaJsonSelectorIds)>,
    ) -> Option<crate::outcome::AzaJsonSuccess<'a, AzaJsonMatches<'a>>> {
        let stopped = places.last().map(|(start, text, _)| start + text.len());
        let reads = crate::stored::Reads::of(&self.parser);
        let place_of = |at| AzaJsonPosition::new(at, AzaJsonUnit::Byte, None);
        let span_of = |start: usize, len: usize| AzaJsonSpan {
            start: place_of(start),
            end: place_of(start + len),
        };
        let of = |value, path, span, selectors| AzaJsonMatch {
            value,
            path,
            value_index: 0,
            span,
            selectors,
        };
        let value = if let Some(steps) = self.selection.concrete_path(&[0])
            && self.selection.single_plain_path().is_some()
        {
            let place = places.into_iter().next();
            let (start, text, ids) = place?;
            let path = crate::AzaJsonMatchPath::shared(steps);
            let value = if self.parser.exact_numbers {
                self.parser.parse(text).ok()?.value
            } else {
                let doc = crate::yy::parse_text(text, self.parser.max_depth.get())?;
                crate::AzaJsonDocument::yy(doc, reads)
            };
            let span = (self.parser.locations).then(|| span_of(start, text.len()));
            alloc::vec![of(value, path, span, ids)]
        } else if self.parser.exact_numbers {
            return None;
        } else {
            let mut docs = Vec::with_capacity(places.len());
            let (mut hits, mut alone) = (Vec::new(), Vec::new());
            for (doc, (start, text, selectors)) in places.into_iter().enumerate() {
                docs.push(crate::yy::parse_text(text, self.parser.max_depth.get())?);
                alone.push(crate::yy::found::Alone {
                    start,
                    end: start + text.len(),
                    value: crate::yy::Doc::ROOT,
                    hits: doc,
                });
                hits.push(crate::yy::found::Hit {
                    doc,
                    at: crate::yy::Doc::ROOT,
                    selectors,
                });
            }
            let spans = alone.iter().filter(|_| self.parser.locations);
            let spans = spans.map(|one| span_of(one.start, one.end - one.start));
            let spans: Vec<_> = spans.collect();
            let place = crate::yy::found::Place::Values(alone);
            let found = crate::yy::found::Found::new(input, docs, hits, place, reads);
            let found = alloc::sync::Arc::new(found);
            (0..)
                .zip(found.hits())
                .map(|(nth, hit)| {
                    let span = spans.get(nth as usize).copied();
                    let path = crate::AzaJsonMatchPath::found(found.clone(), nth);
                    of(found.document(hit), path, span, hit.selectors.clone())
                })
                .collect()
        };
        Some(crate::outcome::AzaJsonSuccess {
            value,
            completion: Some(crate::outcome::AzaJsonCompletion {
                unchecked_from: stopped,
                ..Default::default()
            }),
            span: None,
            more: false,
            diagnostics: None,
        })
    }

    /// The matches of one clean root found by a pass over the whole text; `None` hands the call to
    /// the reader of values.
    fn queried<'a>(&self, text: &'a str) -> Option<Route<'a, '_>> {
        if self.selection.stop_when_matched {
            return None;
        }
        // A search for keys at any depth (`..key`) whose every label is absent answers "no match"
        // after one vector pass, before any reader: a key spells its label either with the label's
        // own bytes (quoted, single-quoted or bare, every spelling recovery accepts) or through an
        // escape, and the pass stops at the first label or backslash (`label_or_backslash`), so
        // reaching the end proves no reading of the input, clean or recovered, holds that key.
        // Even a root without a match can owe a refusal or a report.
        if self.searches_labels()
            && text.len() <= self.parser.max_scalar.get()
            && text.len() <= self.parser.max_buffer.get()
            && text.len() <= self.parser.unpressed()
            && self.selection.any_depth_labels().is_some_and(|mut labels| {
                labels.all(|label| {
                    !label.is_empty()
                        && partial_json_repair_kernels::label_or_backslash(text.as_bytes(), label)
                            == text.len()
                })
            })
        {
            #[cfg(test)]
            super::ABSENT.with(|count| count.set(count.get() + 1));
            return Some(Route::Nothing);
        }
        // What a path passes over is not read. Damage there could only be refused where a repair is
        // off or errors are counted, and such a refusal is an item of this call.
        let found = (self.parser.repairs_all())
            .then(|| self.led_to(text.as_bytes(), true))
            .flatten()
            .or_else(|| self.found(text.as_bytes(), true))?;
        #[cfg(test)]
        super::WALKED_READS.with(|count| count.set(count.get() + 1));
        Some(Route::Document((alloc::sync::Arc::new(found), 0)))
    }

    /// Whether an input that spells none of the labels holds no item: a search for keys at any depth
    /// under options that make no item of a value without a match.
    fn searches_labels(&self) -> bool {
        self.selection.any_depth_labels().is_some()
            && self.shapes_no_clean_item()
            && self.parser.repairs_all()
    }

    /// Whether the document walk (`Self::found`) gives this call our exact items: every option
    /// whose effect the clean loop cannot reproduce keeps the other routes. Fixed paths and
    /// descendant keys normally skip unrelated values. Occurrences need every repeat in closing
    /// order, including ones hidden by later keys. The document parse is about 3x
    /// cheaper than the Document query's, so it also leads on shapes `enters_every_element` sends to
    /// the walk (`[prefix]` on a wide object: 20.4/B against 71.3/B). Root filters
    /// (`object_only`, `required_keys`) judge the finished root, which only recovery does. Exact numbers keep every
    /// spelling; a depth cap under 254 goes to recovery, which cuts there; a scalar or buffer cap
    /// below the input could bind; `skip`, custom dangerous keys and null-prototype objects shape
    /// the answer in ways only recovery applies.
    pub(crate) fn document_walk_serves(&self, len: usize) -> bool {
        (self.occurrences || self.selection.fans_out()) && self.document_options(len)
    }

    /// The option half of [`Self::document_walk_serves`]: whether a walk over a finished clean tree of
    /// `len` bytes (`yy_fan::each_query`) answers as recovery,
    /// whatever the selection's shape; descendant segments included.
    pub(crate) fn document_walk_keeps_options(&self, len: usize) -> bool {
        // Paths that skip earlier duplicates cannot serve occurrences.
        !self.occurrences && self.document_options(len)
    }

    fn document_options(&self, len: usize) -> bool {
        #[cfg(test)]
        if super::DOCUMENT_WALK_OFF.with(core::cell::Cell::get) {
            return false;
        }
        let p = &self.parser;
        // `query_eligible` admits these because the Document query serves them (its descent hands
        // dangerous keys to recovery, which records and applies their policy); the document
        // holds every repeat and no positions, so it reads Keep, and Resolve only on a tree that
        // repeats no key (checked in `queried`), and spans only for hits pointing into the input (the rest is declined under `locations`). A
        // dangerous-key policy is settled on the finished tree (`queried` falls back when a key is
        // dangerous), and a report on input the clean loop accepted is the clean constant, as on
        // whole input; a report with a policy goes to recovery, which
        // records what the policy did.
        // `Resolve` is settled on the finished tree: a tree with no repeated key answers as `Keep`
        // (`queried` declines one that repeats).
        !p.filters_text()
            && !(p.diagnostics.reporting()
                && p.on_dangerous_key != crate::AzaJsonDangerousKeyPolicy::Keep)
            && !p.exact_numbers
            && p.max_depth.get() >= 254
            && p.max_scalar.get() >= len
            && p.max_buffer.get() >= len
            && p.skip.is_empty()
            && p.custom_dangerous_keys.is_empty()
            && !self.selection.stop_when_matched
            && !p.object_only
            && p.required_keys.is_empty()
            && {
                #[cfg(any(feature = "boundary", feature = "conformance"))]
                let plain = !p.null_prototype;
                #[cfg(not(any(feature = "boundary", feature = "conformance")))]
                let plain = true;
                plain
            }
    }

    /// Whether nothing but the selection shapes an item of clean input: no report and no place is asked
    /// for, repeated and dangerous keys are kept as data, and no value is refused for what it is.
    /// Options that act only on damage, or on limits clean input never reaches, do not count.
    pub(crate) fn shapes_no_clean_item(&self) -> bool {
        let p = &self.parser;
        !p.filters_text()
            && p.diagnostics == crate::AzaJsonDiagnosticsMode::Off
            && !p.locations
            && p.on_dangerous_key == crate::AzaJsonDangerousKeyPolicy::Keep
            && p.duplicate_keys == crate::AzaJsonDuplicateKeys::Keep
            && !p.object_only
            && p.required_keys.is_empty()
    }

    /// The source extents of selected nodes in the first recognized root.
    pub fn find_json_span<'a>(
        &self,
        input: impl Into<AzaJsonInput<'a>>,
    ) -> AzaJsonOutcome<
        'a,
        Vec<AzaJsonMatch<'a, AzaJsonSpan>>,
        AzaJsonParseFailure<'a, AzaJsonMatches<'a>>,
    > {
        FirstMatches::read(self, input.into(), Answer::SPANS)
    }

    /// The repaired source text for every selected node in the first recognized root.
    pub fn repair<'a>(
        &self,
        input: impl Into<AzaJsonInput<'a>>,
    ) -> AzaJsonOutcome<
        'a,
        Vec<AzaJsonMatch<'a, AzaJsonString<'a>>>,
        AzaJsonParseFailure<'a, AzaJsonMatches<'a>>,
    > {
        FirstMatches::read(self, input.into(), Answer::TEXTS)
    }
}

/// Every selected node in the input, lazily: what [`AzaJsonSelectedParser::parse_many`] returns.
///
/// As an iterator, each `next` reads until the next match. [`AzaJsonSelectedManyOperation::step`]
/// bounds that read instead, so an executor can slice a large input; `next` is `step` without a
/// bound, so the two cannot yield different items.
pub struct AzaJsonSelectedManyOperation<'a, 'p> {
    parser: &'p AzaJsonSelectedParser,
    route: Route<'a, 'p>,
}

/// What a query found, and the next match to deliver.
type PortQuery<'a> = (alloc::sync::Arc<crate::yy::found::Found<'a>>, u32);

/// Which reader serves a selected `parse_many`.
///
/// No walk that follows the selection over the marks of the input: on logs and transcripts reading
/// each value whole and looking the matches up in it costs about half of that.
enum Route<'a, 'p> {
    /// Eligible text no reader has looked at.
    Untried(&'a str),
    /// The input spells no label the selection names.
    Nothing,
    /// The query read the whole input: its remaining matches.
    Document(PortQuery<'a>),
    Values(Box<EveryMatch<'a, 'p>>),
}

impl<'a, 'p> Route<'a, 'p> {
    fn values(parser: &'p AzaJsonSelectedParser, input: AzaJsonInput<'a>) -> Self {
        Self::Values(Box::new(EveryMatch::new(parser, input)))
    }
}

impl<'a> AzaJsonSelectedManyOperation<'a, '_> {
    /// Reads at most `slices` input slices: `Pending` when the budget ran out, else the next
    /// match, or `None` once the input holds no more.
    pub fn step(&mut self, slices: NonZeroUsize) -> Poll<Option<SelectedItem<'a>>> {
        if let Route::Untried(text) = self.route {
            self.route = Route::values(self.parser, AzaJsonInput::Text(text));
        }
        if let Some(item) = self.next_found() {
            return Poll::Ready(Some(item));
        }
        match &mut self.route {
            Route::Values(values) => {
                values.step(slices.get().saturating_mul(super::WHOLE_INPUT_SLICE))
            }
            _ => Poll::Ready(None),
        }
    }

    /// Stops reading and returns the value and report built so far for the root in progress.
    #[must_use]
    pub fn cancel(mut self) -> super::AzaJsonCancelled<'a> {
        if let Route::Values(values) = self.route {
            return values.cancel();
        }
        // Every undelivered match is whole and its root complete.
        let mut matches = Vec::new();
        while matches!(&self.route, Route::Document(..)) {
            let Some(Ok(item)) = self.next_found() else {
                break;
            };
            matches.push(item.value);
        }
        super::AzaJsonCancelled {
            completion: Some(crate::outcome::AzaJsonCompletion::default()),
            matches: Some(matches),
            ..super::AzaJsonCancelled::nothing(None)
        }
    }

    /// The next match the query found.
    ///
    /// Per-hit delivery is about a fifth of a dense selection (`lines.ts ours-key-wide:wide/4096`:
    /// parse 43%, walk 18%, this call with `clean_match`, `record` and the drops of match, path,
    /// completion and success about 20%), the part sonic-rs's hand loop does not pay. Slimming the
    /// item (one owner reference instead of two `Arc`s, no per-item completion) was set aside:
    /// `query` hands back the hits themselves and builds no item. Reopen if a caller needs this item
    /// shape and that route cannot give it.
    fn next_found(&mut self) -> Option<SelectedItem<'a>> {
        let locations = self.parser.parser.locations;
        let Route::Document((found, at)) = &mut self.route else {
            return None;
        };
        let hit = found.hits().get(*at as usize)?;
        // The hit's extent; `found` admitted only hits that have one.
        let span = locations.then(|| found.span(hit)).flatten();
        let value = found.document(hit);
        let selectors = hit.selectors.clone();
        let path = crate::AzaJsonMatchPath::found(found.clone(), *at);
        *at += 1;
        Some(Ok(self.clean_match(AzaJsonMatch {
            value,
            path,
            value_index: 0,
            span: span.map(|(start, end)| byte_span(start, end)),
            selectors,
        })))
    }

    /// A match read from input with no damage, as the item callers receive.
    fn clean_match(
        &self,
        value: AzaJsonMatch<'a, crate::AzaJsonDocument<'a>>,
    ) -> crate::outcome::AzaJsonSuccess<'a, AzaJsonMatch<'a, crate::AzaJsonDocument<'a>>> {
        let options = &self.parser.parser;
        crate::outcome::AzaJsonSuccess {
            value,
            completion: Some(crate::outcome::AzaJsonCompletion::default()),
            // A match carries its own span, so `locations` adds none here (`docs/API.md`: whole
            // values only); a report is the constant of input read without damage, and only the
            // whole-document route serves a reporting call (`document_walk_keeps_options`).
            span: None,
            more: false,
            // A selected read covers only the selection unless the mode audits the rest.
            diagnostics: options.diagnostics.empty().map(|mut report| {
                if !options.diagnostics.audits() {
                    report.scope = crate::report::AzaJsonScope::Selected;
                }
                report
            }),
        }
    }
}

impl<'a> Iterator for AzaJsonSelectedManyOperation<'a, '_> {
    type Item = SelectedItem<'a>;

    fn next(&mut self) -> Option<Self::Item> {
        if let Route::Untried(text) = self.route {
            match self.parser.queried(text) {
                Some(route) => self.route = route,
                None => self.route = Route::values(self.parser, AzaJsonInput::Text(text)),
            }
        }
        if let Some(item) = self.next_found() {
            return Some(item);
        }
        let Route::Values(values) = &mut self.route else {
            return None;
        };
        loop {
            if let Poll::Ready(item) = values.step(usize::MAX) {
                return item;
            }
        }
    }
}

/// A byte-unit span with no chunks: text and byte input.
fn byte_span(start: usize, end: usize) -> crate::report::AzaJsonSpan {
    let at = |offset| {
        crate::report::AzaJsonPosition::new(offset, crate::report::AzaJsonUnit::Byte, None)
    };
    crate::report::AzaJsonSpan {
        start: at(start),
        end: at(end),
    }
}

#[cfg(all(test, feature = "select"))]
mod tests {
    use crate::{AzaJson, AzaJsonNumber, AzaJsonParser, AzaJsonPathSegment};
    use alloc::vec;

    /// A stopped read returns the match of `path` that ends first in the whole text, and says it
    /// read no further.
    fn stops_at_the_first(input: crate::AzaJsonInput<'_>, path: &[AzaJsonPathSegment<'static>]) {
        let options = AzaJsonParser {
            locations: true,
            ..AzaJsonParser::default()
        };
        let all = options.clone().select(vec![path.to_vec()]);
        let all = all
            .expect("selector")
            .occurrences()
            .parse(input)
            .expect("recovers")
            .value;
        let ends = |found: &crate::AzaJsonMatch<'_, _>| found.span.expect("asked for").end.offset;
        let first = all.into_iter().min_by_key(ends);
        let located = options.select(vec![path.to_vec()]).expect("selector");
        let located = located.stop_after_matches().parse(input);
        let located = located.expect("recovers").value;
        let spans = |found: &crate::AzaJsonMatch<'_, _>| found.span;
        assert_eq!(
            located.first().map(spans),
            first.as_ref().map(spans),
            "{input:?} {path:?}"
        );
        let stopped = AzaJsonParser::default()
            .select(vec![path.to_vec()])
            .expect("selector")
            .stop_after_matches();
        let stopped = stopped.parse(input).expect("recovers");
        let end = stopped.completion.expect("told").unchecked_from;
        assert_eq!(end, first.as_ref().map(ends), "{input:?} {path:?}");
        assert!(stopped.span.is_none() && stopped.value.iter().all(|found| found.span.is_none()));
        let first = first.map(|found| (found.path, found.value, found.selectors));
        let got = stopped.value.into_iter();
        let got: vec::Vec<_> = got.map(|f| (f.path, f.value, f.selectors)).collect();
        assert_eq!(got.first(), first.as_ref(), "{input:?} {path:?}");
        assert!(got.len() < 2);
    }

    /// Random object records, half with one byte changed: a stopped read of the clean ones returns
    /// the first match whether it is looked up or recovery reads it, a damaged
    /// one gives a value recovery reads there, and enough of them are looked up that
    /// agreement is not vacuous.
    #[cfg(feature = "select")]
    #[test]
    fn random_stopped_reads_return_the_first_match() {
        use AzaJsonPathSegment::{Any, AnyDepth, Index, Key, Slice};
        fn value(out: &mut alloc::string::String, depth: u32, next: &mut impl FnMut() -> u64) {
            let n = next();
            match if depth > 3 { n % 5 } else { n % 7 } {
                0 => out.push_str("\"s\\\"t\\u00e9\""),
                1 => out.push_str("-12.5e3"),
                2 => out.push_str("true"),
                3 => out.push_str("null"),
                4 => out.push_str("\"plain text\""),
                5 => {
                    out.push('[');
                    for i in 0..n % 4 {
                        if i > 0 {
                            out.push(',');
                        }
                        value(out, depth + 1, next);
                    }
                    out.push(']');
                }
                _ => {
                    out.push('{');
                    for i in 0..n % 4 {
                        if i > 0 {
                            out.push_str(", ");
                        }
                        out.push_str(["\"k\":", "\"a\":", "\"type\": "][(next() % 3) as usize]);
                        value(out, depth + 1, next);
                    }
                    out.push('}');
                }
            }
        }
        let paths: [vec::Vec<AzaJsonPathSegment<'static>>; 9] = [
            vec![AnyDepth, Key("k".into())],
            vec![AnyDepth, Key("a".into()), Index(1)],
            vec![AnyDepth, Key("type".into()), Any],
            vec![Key("a".into()), Any],
            vec![Any, Any, Key("k".into())],
            vec![Any, Slice { from: 1, to: None }],
            vec![Key("type".into())],
            vec![Key("a".into()), Index(1)],
            vec![Key("k".into()), Key("a".into())],
        ];
        let mut seed = 0x9e37_79b9_7f4a_7c15_u64;
        let mut next = move || {
            seed ^= seed << 13;
            seed ^= seed >> 7;
            seed ^= seed << 17;
            seed
        };
        let mut served = 0;
        for round in 0..4000 {
            let mut text = alloc::string::String::from("{\"a\": ");
            value(&mut text, 1, &mut next);
            text.push_str(", \"type\": ");
            value(&mut text, 1, &mut next);
            text.push_str(", \"z\": 0}");
            if round % 2 == 1 {
                let mut bytes = text.into_bytes();
                let at = (next() as usize) % bytes.len();
                bytes[at] = b"{}[]:,\" \\x1e"[(next() % 12) as usize];
                let Ok(changed) = alloc::string::String::from_utf8(bytes) else {
                    continue;
                };
                text = changed;
            }
            let input = text.as_str();
            for path in &paths {
                let parser = AzaJsonParser::default()
                    .select(vec![path.clone()])
                    .expect("selector")
                    .stop_after_matches();
                let hit = parser.looked_up(input.into());
                served += usize::from(hit.is_some());
                if round % 2 == 1 {
                    // Damaged input is judged by recovery, under whichever member of a repeated name:
                    // of all of it, or up to where the read stopped, since damage behind that can
                    // give the text before it another shape.
                    let Some(hit) = hit else { continue };
                    let all = AzaJsonParser::default().select(vec![path.clone()]);
                    let all = all.expect("selector").occurrences();
                    let end = hit.completion.as_ref().expect("told").unchecked_from;
                    let to_there = &input[..end.expect("stopped")];
                    let told = |found: &crate::AzaJsonMatch<'_, crate::AzaJsonDocument<'_>>| {
                        let value = crate::to_string(&found.value.root()).expect("writes");
                        alloc::format!("{:?} {value}", found.path)
                    };
                    let hit = told(&hit.value[0]);
                    let of = [input, to_there].map(|text| {
                        let read = all.parse(text).expect("recovers");
                        read.value.iter().map(told).collect::<vec::Vec<_>>()
                    });
                    let known = of.iter().flatten().any(|found| *found == hit);
                    assert!(known, "{input} {path:?} gave {hit}, not of {of:?}");
                    continue;
                }
                stops_at_the_first(input.into(), path);
            }
        }
        assert!(served > 2000, "inputs looked up: {served}");
    }

    /// A stopped read returns the first match on text and bytes, wherever it sits and whatever
    /// follows it.
    #[cfg(feature = "select")]
    #[test]
    fn stopped_reads_return_the_first_match_wherever_it_sits() {
        use AzaJsonPathSegment::{Index, Key};
        let long = alloc::format!("{{\"pad\":\"{}\",\"type\":\"é\",\"t\":1}}", "x".repeat(700));
        let cases: &[(&str, vec::Vec<AzaJsonPathSegment<'static>>)] = &[
            ("{\"type\":\"x\",\"a\":1}", vec![Key("type".into())]),
            ("{\"type\":12,\"a\":[1,2", vec![Key("type".into())]),
            ("{\"type\":12", vec![Key("type".into())]),
            (
                "{\"a\":1,\"type\":{\"b\":[1,{\"c\":2}]},\"z\":",
                vec![Key("type".into())],
            ),
            (
                "[{\"n\":1},{\"n\":2}] trailing prose",
                vec![Index(1), Key("n".into())],
            ),
            (
                "{\"a\":{\"type\":1}} {\"type\":2}",
                vec![Key("type".into())],
            ),
            ("{\"a\":1} {\"type\":2}", vec![Key("type".into())]),
            ("{\"type\":tru", vec![Key("type".into())]),
            ("{\"a\" 1,\"type\":2}", vec![Key("type".into())]),
            ("see {\"type\":2}", vec![Key("type".into())]),
            ("{\"type\":1,\"type\":2}", vec![Key("type".into())]),
            ("{\"type\":\"a\\\"b\"}", vec![Key("type".into())]),
            (long.as_str(), vec![Key("type".into())]),
            (long.as_str(), vec![Key("t".into())]),
            (
                "{\"a\":{\"x\":[1,{\"y\":\"q\"}]},\"type\":[1,2],\"z\":0}",
                vec![Key("type".into())],
            ),
            (
                "{\"a\":\"p\\\"q\",\"type\":\"r\\u00e9s\\n\",\"z\":0}",
                vec![Key("type".into())],
            ),
            (
                "[[1,[2]],{\"k\":true},{\"n\":{\"m\":null}} ]",
                vec![Index(2), Key("n".into())],
            ),
            ("[1, 2 ,3.5e2 , -0, \"s\"]", vec![Index(3)]),
            ("{\"a\":01,\"type\":1,\"z\":0}", vec![Key("type".into())]),
            ("{\"a\":[1,],\"type\":1,\"z\":0}", vec![Key("type".into())]),
            (
                "{\"a\":\"x\ty\",\"type\":1,\"z\":0}",
                vec![Key("type".into())],
            ),
            (
                "{\"ty\\u0070e\":1,\"type\":2,\"z\":0}",
                vec![Key("type".into())],
            ),
            ("{\"a\":truex,\"type\":1,\"z\":0}", vec![Key("type".into())]),
            ("{\"type\":{\"a\":[}},\"z\":0}", vec![Key("type".into())]),
            (
                "{\"a\":[[[[[[1]]]]]],\"type\":\"v\",\"z\":0}",
                vec![Key("type".into())],
            ),
            ("[0,1]", vec![Index(5)]),
            (
                "{\"type\":{\"k\":\"v\"} }",
                vec![Key("type".into()), Key("k".into())],
            ),
        ];
        for (input, path) in cases {
            for bytes in [false, true] {
                let into = |input: &'static str| -> crate::AzaJsonInput<'static> {
                    if bytes {
                        input.as_bytes().into()
                    } else {
                        input.into()
                    }
                };
                let input: &'static str =
                    alloc::boxed::Box::leak(alloc::string::String::from(*input).into_boxed_str());
                stops_at_the_first(into(input), path);
            }
        }
    }

    #[test]
    fn cancellation_keeps_selected_matches_not_yet_delivered() {
        let parser = AzaJsonParser::default()
            .select(vec![vec![AzaJsonPathSegment::Any]])
            .expect("selector");
        let mut operation = parser.parse_many("[1,2,3]");
        let first = operation.next().expect("first match").expect("recovery");
        assert_eq!(first.value.path, vec![crate::AzaJsonPathStep::Index(0)]);
        let cancelled = operation.cancel();
        let matches = cancelled.matches.expect("undelivered recovery");
        assert_eq!(matches.len(), 2);
        assert_eq!(matches[0].path, vec![crate::AzaJsonPathStep::Index(1)]);
        assert_eq!(matches[1].path, vec![crate::AzaJsonPathStep::Index(2)]);
        assert_eq!(
            matches[0].value,
            AzaJson::Number(AzaJsonNumber::Double(2.0))
        );
        assert_eq!(
            matches[1].value,
            AzaJson::Number(AzaJsonNumber::Double(3.0))
        );
    }

    #[cfg(feature = "report")]
    #[test]
    fn pending_cancellation_preserves_root_cut_and_requested_report_in_each_alphabet() {
        let parser = AzaJsonParser {
            diagnostics: crate::AzaJsonDiagnosticsMode::On,
            ..AzaJsonParser::default()
        }
        .select(vec![vec![AzaJsonPathSegment::Any]])
        .expect("selector");
        let source = "[\"é\",2,3";
        let units: alloc::vec::Vec<_> = source.encode_utf16().collect();
        for input in [
            crate::AzaJsonInput::Text(source),
            crate::AzaJsonInput::Bytes(source.as_bytes()),
            crate::AzaJsonInput::Utf16(&crate::AzaJsonUtf16::new(&units)),
        ] {
            let expected = parser.parse(input).expect("selected root");
            let mut operation = parser.parse_many(input);
            let first = operation.next().expect("first match").expect("recovery");
            assert_eq!(first.value, expected.value[0]);
            let stopped = operation.cancel();
            assert_eq!(
                stopped.matches.expect("undelivered recovery"),
                expected.value[1..]
            );
            assert_eq!(stopped.completion, expected.completion);
            assert!(!stopped.diagnostics.expect("requested report").scan_complete);
        }
    }

    #[cfg(feature = "boundary")]
    #[test]
    fn transport_cancellation_keeps_the_same_undelivered_selected_matches() {
        use crate::boundary::{BoundaryKind, BoundaryOutcome, BoundaryStep};
        let parser = AzaJsonParser::default()
            .select(vec![vec![AzaJsonPathSegment::Any]])
            .expect("selector");
        let expected = parser.parse("[1,2,3]").expect("selected root");
        let mut operation = parser
            .boundary_operation("[1,2,3]", BoundaryKind::ParseMany)
            .unwrap_or_else(|_| panic!("valid parser"));
        loop {
            match operation.advance() {
                BoundaryStep::Checkpoint => continue,
                BoundaryStep::Item(BoundaryOutcome::SelectedMany(Ok(first))) => {
                    assert_eq!(first.value, expected.value[0]);
                    break;
                }
                _ => panic!("first selected match"),
            }
        }
        let stopped = operation.stop();
        assert!(stopped.recovered.is_none());
        assert_eq!(
            stopped.matches.expect("undelivered recovery"),
            expected.value[1..]
        );
        assert_eq!(stopped.completion, expected.completion);
    }

    /// The absent-label exit answers no match only where no reading holds the key: every spelling
    /// recovery accepts (quoted, single-quoted, bare, escaped) still finds it, damage without the
    /// label answers as the full read does, and diagnostics keep the full read.
    #[test]
    fn absent_label_exit_answers_only_what_no_reading_holds() {
        use alloc::borrow::ToOwned;
        use alloc::{format, vec::Vec};

        let search = |options: AzaJsonParser| {
            options
                .select(vec![vec![
                    AzaJsonPathSegment::AnyDepth,
                    AzaJsonPathSegment::Key("content".into()),
                ]])
                .expect("selector")
        };
        let found = |options: AzaJsonParser, input: &str| -> (usize, usize) {
            let selected = search(options);
            let items: Vec<_> = selected.parse_many(input).collect();
            (
                items.iter().filter(|item| item.is_ok()).count(),
                items.iter().filter(|item| item.is_err()).count(),
            )
        };
        let audited = || AzaJsonParser {
            diagnostics: crate::AzaJsonDiagnosticsMode::On,
            ..AzaJsonParser::default()
        };
        let backslash = char::from(92);
        let escaped = format!("{{\"{backslash}u0063ontent\":1}}");
        let unknown_escape = format!("{{\"c{backslash}ontent\":1}}");
        for (input, want) in [
            (r#"{"content":1}"#.to_owned(), 1),
            (r#"{content:1}"#.to_owned(), 1),
            (r#"{'content':1}"#.to_owned(), 1),
            (r#"[{"a":{"content":[1]}}]"#.to_owned(), 1),
            (escaped.clone(), 1),
            (unknown_escape.clone(), found(audited(), &unknown_escape).0),
            (r#"{"a":1}"#.to_owned(), 0),
        ] {
            // Each answer equals the full read's (diagnostics on keeps every reader).
            let full = found(audited(), &input).0;
            assert_eq!(full, want, "{input}");
            assert_eq!(found(AzaJsonParser::default(), &input).0, full, "{input}");
        }
        // The exit itself answered the absent-label input (and declined every input holding it).
        let before = super::super::ABSENT.with(core::cell::Cell::get);
        assert_eq!(found(AzaJsonParser::default(), r#"{"a":1}"#).0, 0);
        assert_eq!(super::super::ABSENT.with(core::cell::Cell::get), before + 1);
        // Damage without the label: the exit's answer is the full read's (no item either way).
        for damaged in [r#"{"a":"#, r#"[1,"#, "prose {a: [", r#"{"a":1}{"b"#] {
            assert_eq!(
                found(AzaJsonParser::default(), damaged),
                found(audited(), damaged),
                "{damaged}"
            );
        }
    }
}
