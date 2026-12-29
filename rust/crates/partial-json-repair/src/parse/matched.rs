//! Selected calls on the foundation: a value is read as every other call reads it, then the
//! selection is looked up in its document. So a selection names what `parse` returns, on damaged
//! input as on clean.
//!
//! A match shares its value's document and borrows nothing of the input. Where a match stands, and
//! how the source spells it, is told only to a caller who asks: one walk over the document and the
//! source, the walk `repair` takes, finds it for every match.

use alloc::{boxed::Box, sync::Arc, vec::Vec};
use core::{ops::Range, task::Poll};

#[cfg(feature = "boundary")]
use super::whole::PausedValues;
use super::{
    AzaJsonCancelled, AzaJsonInput, AzaJsonMatches, MatchCuts,
    early::{EarlyFirst, EarlyMatches, EarlyRoot},
    whole::{EveryValue, FirstCall, Verb, WholeText},
};
use crate::{
    AzaJsonDocument, AzaJsonMatchPath, AzaJsonParser, AzaJsonSelectedParser,
    outcome::{
        AzaJsonCompletion, AzaJsonFailed, AzaJsonMatch, AzaJsonOutcome, AzaJsonParseFailure,
        AzaJsonSuccess, Report,
    },
    report::AzaJsonSpan,
    selector::{Follow, PathWalk},
    stored::Reads,
    value::AzaJsonString,
    yy::{
        Doc,
        found::{Found, Hit, Place, Within},
        recover::marked,
        roots::RootPlace,
    },
};

pub(super) type SelectedItem<'a> =
    AzaJsonOutcome<'a, AzaJsonMatch<'a, AzaJsonDocument<'a>>, Failure<'a>>;
type Failure<'a> = AzaJsonParseFailure<'a, AzaJsonMatches<'a>>;
type SelectedFailure<'a> = Box<AzaJsonFailed<'a, Failure<'a>>>;
type Read<'a> = AzaJsonOutcome<'a, AzaJsonDocument<'a>, AzaJsonParseFailure<'a>>;

/// How a stream looks up what its caller selects in each value it read.
///
/// It brings the functions: the reader of every stream asks for them here and names none, so a program
/// that selects nothing links none of the search.
pub(crate) struct MatchLookup {
    pub(crate) parser: AzaJsonSelectedParser,
    alone: fn(&AzaJsonSelectedParser, usize, AzaJsonDocument<'_>) -> super::StreamMatches,
    at: LookupAt,
    of_all: LookupOfAll,
}

type LookupAt = fn(
    &AzaJsonSelectedParser,
    WholeText<'_>,
    RootPlace,
    AzaJsonDocument<'_>,
) -> super::StreamMatches;
type LookupOfAll = fn(
    &AzaJsonSelectedParser,
    usize,
    AzaJsonDocument<'_>,
    &mut dyn Iterator<Item = (usize, usize)>,
) -> (super::StreamMatches, usize);

impl MatchLookup {
    pub(crate) fn new(parser: AzaJsonSelectedParser) -> Self {
        Self {
            parser,
            alone: AzaJsonSelectedParser::matches_alone,
            at: AzaJsonSelectedParser::matches_at,
            of_all: |parser, first, value, rest| parser.matches_of_all(first, value, rest),
        }
    }

    /// See [`AzaJsonSelectedParser::matches_alone`].
    pub(crate) fn alone(&self, index: usize, value: AzaJsonDocument<'_>) -> super::StreamMatches {
        (self.alone)(&self.parser, index, value)
    }

    /// See [`AzaJsonSelectedParser::matches_at`].
    pub(super) fn at(
        &self,
        whole: WholeText<'_>,
        place: RootPlace,
        value: AzaJsonDocument<'_>,
    ) -> super::StreamMatches {
        (self.at)(&self.parser, whole, place, value)
    }

    /// See [`AzaJsonSelectedParser::matches_of_all`].
    pub(super) fn of_all(
        &self,
        first: usize,
        value: AzaJsonDocument<'_>,
        rest: &mut dyn Iterator<Item = (usize, usize)>,
    ) -> (super::StreamMatches, usize) {
        (self.of_all)(&self.parser, first, value, rest)
    }
}

impl AzaJsonSelectedParser {
    /// Whether each value is read whole and its matches looked up in it; else each is told as it ends.
    pub(crate) fn reads_whole_values(&self) -> bool {
        !self.occurrences && !self.selection.stop_when_matched
    }

    fn matches_in(&self, value: AzaJsonDocument<'_>) -> Option<Arc<Found<'static>>> {
        let (doc, root, reads) = value.into_yy()?;
        let mut within = [Within {
            value: root,
            nth: 0,
            hits: 0,
        }];
        let hits = self.hits_in(&doc, &mut within, reads)?;
        Some(Arc::new(Found::inside(
            doc,
            Place::Under(root),
            hits,
            reads,
        )))
    }

    /// Every match in the values `within`, in the order of the input, each value told where its own
    /// start: the one place that chooses how a selection is looked up in a document. A path alone is followed step by step. The automaton,
    /// which looks at every member of every container it enters, costs several times that and is left
    /// what no path walk states: several paths, a step only a token or a test tells, every occurrence.
    pub(crate) fn hits_in(
        &self,
        doc: &Doc,
        within: &mut [Within],
        reads: Reads,
    ) -> Option<Vec<Hit>> {
        use crate::AzaJsonPathSegment::{AnyDepth, Key};
        use crate::yy_fan::{Guard, frontier, members_named, walk_hits};
        let selection = &self.selection;
        let mut hits = Vec::new();
        if !self.occurrences {
            let only = |at| Hit {
                doc: 0,
                at,
                selectors: crate::query::only_selector(),
            };
            if let Some(path) = selection.fan_path() {
                let test = selection.single_test();
                for value in within {
                    value.hits = hits.len();
                    let each = &mut |at| hits.push(only(at));
                    walk_hits(doc, value.value, path, test, reads, Guard::default(), each)?;
                }
                return Some(hits);
            }
            if let Some(path) = selection.walk_path()
                && !matches!(path.last(), Some(AnyDepth))
            {
                let (mut found, mut around) = (Vec::new(), Vec::new());
                for value in within {
                    value.hits = hits.len();
                    if let [AnyDepth, Key(key)] = path {
                        found.clear();
                        members_named(doc, value.value, key.bytes(), &mut around, &mut found);
                        hits.extend(found.iter().map(|&at| only(at)));
                    } else {
                        frontier(doc, value.value, path, &mut |at| hits.push(only(at)))?;
                    }
                }
                return Some(hits);
            }
        }
        self.automaton_hits(doc, within, reads)
    }

    /// [`Self::hits_in`] by the automaton, which answers every selection.
    fn automaton_hits(&self, doc: &Doc, within: &mut [Within], reads: Reads) -> Option<Vec<Hit>> {
        let paths = self.selection.followed()?.walk();
        let mut hits = Vec::new();
        for value in within {
            value.hits = hits.len();
            hits.append(&mut match &paths {
                PathWalk::Few(paths) => {
                    self.automaton_hits_under(doc, value.value, reads, &**paths)
                }
                PathWalk::Many(paths) => {
                    self.automaton_hits_under(doc, value.value, reads, &**paths)
                }
            });
        }
        Some(hits)
    }

    fn automaton_hits_under(
        &self,
        doc: &Doc,
        root: usize,
        reads: Reads,
        paths: &impl Follow,
    ) -> Vec<Hit> {
        crate::yy_fan::each_query(
            doc,
            root,
            &self.selection,
            paths,
            self.occurrences,
            reads,
            |at, selectors| Hit {
                doc: 0,
                at,
                selectors,
            },
        )
    }

    /// The matches in a value that was read with others into one document, and in the `rest` of them.
    fn matches_of_batch(
        &self,
        first: usize,
        value: AzaJsonDocument<'_>,
        rest: impl Iterator<Item = (usize, usize)>,
    ) -> Option<Matches> {
        let (doc, root, reads) = value.into_yy()?;
        let values = core::iter::once((root, first)).chain(rest);
        let mut within: Vec<_> = values
            .map(|(value, nth)| Within {
                value,
                nth,
                hits: 0,
            })
            .collect();
        let hits = self.hits_in(&doc, &mut within, reads)?;
        let found = Found::inside(doc, Place::Each(within), hits, reads);
        Some(Matches {
            found: Some(Arc::new(found)),
            next: 0,
            index: first,
            within: 0,
            spans: Vec::new(),
        })
    }

    /// Every match in value `index` of a stream, for a caller who asks for no locations.
    pub(crate) fn matches_alone(
        &self,
        index: usize,
        value: AzaJsonDocument<'_>,
    ) -> super::StreamMatches {
        let matches = self.matches(None, value);
        super::StreamMatches::Inside(Matches { index, ..matches })
    }

    /// [`Self::matches_of_batch`] for a stream, and how many values the `rest` are.
    pub(super) fn matches_of_all(
        &self,
        first: usize,
        value: AzaJsonDocument<'_>,
        rest: impl Iterator<Item = (usize, usize)>,
    ) -> (super::StreamMatches, usize) {
        let mut more = 0;
        let matches = self.matches_of_batch(first, value, rest.inspect(|_| more += 1));
        let matches = matches.map_or_else(Default::default, super::StreamMatches::Inside);
        (matches, more)
    }

    /// Every match in a value a stream read from `place` in `whole`.
    pub(super) fn matches_at(
        &self,
        whole: WholeText<'_>,
        place: RootPlace,
        value: AzaJsonDocument<'_>,
    ) -> super::StreamMatches {
        super::StreamMatches::Inside(self.matches(Some((whole, place)), value))
    }

    /// The matches in a value that was read from `place` in `whole`.
    fn matches<'t>(
        &self,
        place: Option<(WholeText<'t>, RootPlace)>,
        value: AzaJsonDocument<'_>,
    ) -> Matches {
        let index = place.as_ref().map_or(0, |(_, place)| place.index);
        let mut matches = Matches {
            found: self.matches_in(value),
            next: 0,
            index,
            within: 0,
            spans: Vec::new(),
        };
        if self.parser.locations
            && let Some((whole, place)) = place
        {
            matches.spans = matches.places(&self.parser, whole, &place);
        }
        matches
    }

    /// `failed` with the matches read so far in place of the value they stand in.
    fn failed<'a>(
        &self,
        place: Option<(WholeText<'_>, RootPlace)>,
        failed: AzaJsonFailed<'a, AzaJsonParseFailure<'a>>,
    ) -> SelectedFailure<'a> {
        Box::new(AzaJsonFailed {
            failure: failed
                .failure
                .map_recovered(|value| self.matches(place, value).collect()),
            diagnostics: failed.diagnostics,
        })
    }

    fn cancelled<'a>(
        &self,
        place: Option<(WholeText<'_>, RootPlace)>,
        cancelled: AzaJsonCancelled<'a>,
    ) -> AzaJsonCancelled<'a> {
        let matches = cancelled.recovered.map(|value| self.matches(place, value));
        AzaJsonCancelled {
            recovered: None,
            matches: Some(matches.into_iter().flatten().collect()),
            ..cancelled
        }
    }
}

/// The matches in one value, or in a batch of them, in the order of the input, each made when it is
/// taken.
#[derive(Clone)]
pub(crate) struct Matches {
    found: Option<Arc<Found<'static>>>,
    next: usize,
    /// Which value of the input the last one taken stands in, and which of its batch that is.
    index: usize,
    within: usize,
    /// One for each match, when the caller asks for locations.
    spans: Vec<AzaJsonSpan>,
}

impl Matches {
    /// How many are not taken yet.
    pub(super) fn left(&self) -> usize {
        let hits = self.found.as_ref().map_or(0, |found| found.hits().len());
        hits - self.next
    }

    /// Those left in the value the last one was taken from, for a caller who stops there: they were
    /// promised no more, and what a batch read ahead is not theirs.
    fn left_in_value(mut self) -> AzaJsonMatches<'static> {
        let each = self.found.as_ref().map_or(&[][..], |found| found.each());
        let end = each
            .get(self.within + 1)
            .map_or(usize::MAX, |next| next.hits);
        core::iter::from_fn(|| (self.next < end).then(|| self.next()).flatten()).collect()
    }

    /// Where each match stands.
    fn places(
        &self,
        options: &AzaJsonParser,
        whole: WholeText<'_>,
        place: &RootPlace,
    ) -> Vec<AzaJsonSpan> {
        match &place.values {
            Some(values) => self.stand_at(whole, values),
            None => self.stand(options, whole, place, false).1,
        }
    }

    /// Where each match stands, from where every value of the root does.
    fn stand_at(&self, whole: WholeText<'_>, values: &[(usize, usize)]) -> Vec<AzaJsonSpan> {
        let hits = self.found.iter().flat_map(|found| found.hits());
        let place = |at: usize| values.get(at).copied().unwrap_or_default();
        hits.map(|hit| place(hit.at))
            .map(|(from, to)| whole.span(from..to))
            .collect()
    }

    /// The source text of the root made valid, unless it is, with the bytes each match takes of that
    /// or else of the input; and where each match stands. `spelled`: the caller gets the text.
    fn stand(
        &self,
        options: &AzaJsonParser,
        whole: WholeText<'_>,
        place: &RootPlace,
        spelled: bool,
    ) -> (Option<Vec<u8>>, Vec<AzaJsonSpan>, Vec<Range<usize>>) {
        let Some(found) = &self.found else {
            return (None, Vec::new(), Vec::new());
        };
        // Only a document that still holds all that was read tells by its values what stands between
        // them. A member a key policy left out shows by its key, and one it
        // moved keeps the key it was written with.
        let near = (options.skips_nothing() && !(spelled && options.filters_text()))
            .then(|| self.stand_near(whole, place, spelled))
            .flatten();
        if let Some(near) = near {
            // Either way has to tell the same.
            #[cfg(test)]
            {
                let (text, spans, texts) = Self::stand_in_all(found, whole, place);
                assert_eq!(near.0, spans, "where matches stand");
                if spelled {
                    let text = text.as_deref().unwrap_or(whole.text.bytes);
                    let near = near.1.iter().map(|near| &whole.text.bytes[near.clone()]);
                    let all = texts.iter().map(|range| &text[range.clone()]);
                    assert!(near.eq(all), "how matches are spelled");
                }
            }
            return (None, near.0, near.1);
        }
        Self::stand_in_all(found, whole, place)
    }

    /// [`Self::stand`] without a walk over the whole value, for matches whose own text is JSON as it
    /// stands, if that is asked for.
    fn stand_near(
        &self,
        whole: WholeText<'_>,
        place: &RootPlace,
        spelled: bool,
    ) -> Option<(Vec<AzaJsonSpan>, Vec<Range<usize>>)> {
        let found = self.found.as_ref()?;
        let start = place.source.start;
        let json = &whole.text.bytes[place.source.clone()];
        let extent = place.extent.start - start..place.extent.end - start;
        let mut stands = crate::yy::stands::Stands::new(found.one(), json, extent, place.undamaged);
        // Nested matches overlap. Once separate checks would read more
        // than the source, place all matches in one spelling walk.
        let mut left = json.len();
        let (source, origin) = whole.source();
        let (mut spans, mut texts) = (Vec::new(), Vec::new());
        for hit in found.hits() {
            let own = stands.text_of(hit.at)?;
            if spelled {
                left = left.checked_sub(own.len())?;
                if !crate::yy::recover::is_json_value(&json[own.clone()], usize::MAX) {
                    return None;
                }
            }
            let own = start + own.start..start + own.end;
            spans.push(source.span(origin + own.start, origin + own.end));
            texts.push(own);
        }
        Some((spans, texts))
    }

    /// [`Self::stand`] by the walk that places every value.
    fn stand_in_all(
        found: &Found<'_>,
        whole: WholeText<'_>,
        place: &RootPlace,
    ) -> (Option<Vec<u8>>, Vec<AzaJsonSpan>, Vec<Range<usize>>) {
        let start = place.source.start;
        let (text, mut marks) = marked(
            found.one(),
            &whole.text.bytes[place.source.clone()],
            place.extent.start - start..place.extent.end - start,
        );
        if let Some(root) = marks.first_mut() {
            root.source = place.extent.start - start..place.extent.end - start;
        }
        let (source, origin) = whole.source();
        let origin = origin + start;
        let (mut spans, mut texts) = (Vec::new(), Vec::new());
        for hit in found.hits() {
            let mark = &marks[hit.at];
            spans.push(source.span(origin + mark.source.start, origin + mark.source.end));
            texts.push(match text {
                Some(_) => mark.text.clone(),
                None => start + mark.source.start..start + mark.source.end,
            });
        }
        (text, spans, texts)
    }

    /// The same matches with another value each.
    fn with<'a, T>(self, values: impl Iterator<Item = T>) -> Vec<AzaJsonMatch<'a, T>> {
        self.zip(values)
            .map(|(found, value)| AzaJsonMatch {
                value,
                path: found.path,
                value_index: found.value_index,
                span: found.span,
                selectors: found.selectors,
            })
            .collect()
    }
}

impl Iterator for Matches {
    type Item = AzaJsonMatch<'static, AzaJsonDocument<'static>>;

    fn next(&mut self) -> Option<Self::Item> {
        let found = self.found.as_ref()?;
        let hit = found.hits().get(self.next)?;
        let each = found.each();
        while each
            .get(self.within + 1)
            .is_some_and(|next| next.hits <= self.next)
        {
            self.within += 1;
        }
        if let Some(value) = each.get(self.within) {
            self.index = value.nth;
        }
        let at = u32::try_from(self.next).ok()?;
        let span = self.spans.get(self.next).copied();
        self.next += 1;
        Some(AzaJsonMatch {
            value: found.document(hit),
            path: AzaJsonMatchPath::found(Arc::clone(found), at),
            value_index: self.index,
            span,
            selectors: hit.selectors.clone(),
        })
    }
}

/// The matches in one value that are not handed over yet, and what each carries of it.
struct Ready<'a> {
    matches: Matches,
    cuts: MatchCuts,
    diagnostics: Report<'a>,
}

/// Where the matches come from.
#[expect(
    clippy::large_enum_variant,
    reason = "the usual read stays in place; the rare one pays the allocation"
)]
enum Values<'a, 'p> {
    /// Values read whole.
    Whole(EveryValue<'a, 'p>),
    Early(Box<EarlyMatches>),
}

/// Every match of the input, in steps.
pub(super) struct EveryMatch<'a, 'p> {
    parser: &'p AzaJsonSelectedParser,
    values: Values<'a, 'p>,
    ready: Option<Ready<'a>>,
}

impl<'a, 'p> EveryMatch<'a, 'p> {
    pub(super) fn new(parser: &'p AzaJsonSelectedParser, input: AzaJsonInput<'a>) -> Self {
        let values = if parser.reads_whole_values() {
            Values::Whole(EveryValue::new(&parser.parser, input))
        } else {
            Values::Early(Box::new(EarlyMatches::every(parser, input)))
        };
        Self {
            parser,
            values,
            ready: None,
        }
    }

    /// The next match within `bytes` more, or `None` when no more is left. A value is read in
    /// steps, and the matches in it are found at once.
    pub(super) fn step(&mut self, bytes: usize) -> Poll<Option<SelectedItem<'a>>> {
        if let Values::Early(early) = &mut self.values {
            return early.step(bytes);
        }
        let mut bytes = bytes;
        loop {
            if let Some(item) = self.take() {
                return Poll::Ready(Some(Ok(item)));
            }
            match self.read(bytes) {
                Poll::Pending => return Poll::Pending,
                Poll::Ready(None) => return Poll::Ready(None),
                Poll::Ready(Some(Err(failed))) => return Poll::Ready(Some(Err(failed))),
                Poll::Ready(Some(Ok(()))) => {}
            }
            // What was allowed holds for every value within it.
            bytes = if bytes == usize::MAX { bytes } else { 0 };
        }
    }

    /// The next match in the value read last.
    fn take(&mut self) -> Option<AzaJsonSuccess<'a, AzaJsonMatch<'a, AzaJsonDocument<'a>>>> {
        let ready = self.ready.as_mut()?;
        let value = ready.matches.next()?;
        Some(AzaJsonSuccess {
            completion: Some(ready.cuts.of(&value.path)),
            value,
            span: None,
            more: false,
            diagnostics: ready.diagnostics.clone(),
        })
    }

    /// Reads the next value for [`Self::take`], or `None` when no more is left.
    fn read(&mut self, bytes: usize) -> Poll<Option<Result<(), SelectedFailure<'a>>>> {
        self.ready = None;
        let Values::Whole(values) = &mut self.values else {
            return Poll::Ready(None);
        };
        let read = match values.step(bytes) {
            Poll::Pending => return Poll::Pending,
            Poll::Ready(None) => return Poll::Ready(None),
            Poll::Ready(Some(read)) => read,
        };
        Poll::Ready(Some(match read {
            Err(failed) => Err(self.parser.failed(values.place(), *failed)),
            Ok(read) => {
                if let Some((first, rest)) = values.take_batch() {
                    let matches = self.parser.matches_of_batch(first, read.value, rest);
                    self.ready = matches.map(|matches| Ready {
                        matches,
                        cuts: MatchCuts::new(AzaJsonCompletion::default()),
                        diagnostics: None,
                    });
                    return Poll::Ready(Some(Ok(())));
                }
                self.ready = Some(Ready {
                    matches: self.parser.matches(values.place(), read.value),
                    cuts: MatchCuts::new(read.completion.unwrap_or_default()),
                    diagnostics: read.diagnostics,
                });
                Ok(())
            }
        }))
    }

    /// Every match, read at once.
    #[cfg(feature = "boundary")]
    pub(super) fn next(&mut self) -> Option<SelectedItem<'a>> {
        loop {
            if let Poll::Ready(item) = self.step(usize::MAX) {
                return item;
            }
        }
    }

    #[cfg(feature = "boundary")]
    pub(super) fn pause(self) -> PausedMatches {
        PausedMatches {
            values: match self.values {
                Values::Whole(values) => PausedMatchValues::Whole(values.pause()),
                Values::Early(early) => PausedMatchValues::Early(early),
            },
            ready: self.ready.map(|ready| Ready {
                matches: ready.matches,
                cuts: ready.cuts,
                diagnostics: crate::outcome::own_report(ready.diagnostics),
            }),
        }
    }

    pub(super) fn cancel(self) -> AzaJsonCancelled<'a> {
        let mut values = match self.values {
            Values::Early(early) => return early.cancel(),
            Values::Whole(values) => values,
        };
        if let Some(ready) = self.ready {
            let mut diagnostics = ready.diagnostics;
            if let Some(report) = &mut diagnostics {
                report.scan_complete = false;
            }
            return AzaJsonCancelled {
                recovered: None,
                completion: Some(ready.cuts.root().clone()),
                matches: Some(ready.matches.left_in_value()),
                diagnostics,
            };
        }
        let cancelled = values.cancel();
        self.parser.cancelled(values.place(), cancelled)
    }
}

#[cfg(feature = "boundary")]
#[expect(
    clippy::large_enum_variant,
    reason = "the usual read stays in place; the rare one pays the allocation"
)]
enum PausedMatchValues {
    Whole(PausedValues),
    Early(Box<EarlyMatches>),
}

/// [`EveryMatch`] between two calls that each lend it the input.
#[cfg(feature = "boundary")]
pub(super) struct PausedMatches {
    values: PausedMatchValues,
    ready: Option<Ready<'static>>,
}

#[cfg(feature = "boundary")]
impl PausedMatches {
    pub(super) fn resume<'a, 'p>(
        self,
        parser: &'p AzaJsonSelectedParser,
        input: AzaJsonInput<'a>,
    ) -> EveryMatch<'a, 'p> {
        EveryMatch {
            parser,
            values: match self.values {
                PausedMatchValues::Whole(values) => {
                    Values::Whole(values.resume(&parser.parser, input))
                }
                PausedMatchValues::Early(early) => Values::Early(early),
            },
            ready: self.ready,
        }
    }
}

type OfValue<'a, T, F> = fn(
    &AzaJsonSelectedParser,
    &FirstWhole<'a, '_>,
    Option<(WholeText<'_>, RootPlace)>,
    Read<'a>,
) -> AzaJsonOutcome<'a, T, F>;

/// What a selected verb makes of the value that was read.
pub(super) struct Answer<'a, T, F> {
    of_value: OfValue<'a, T, F>,
    of_early: fn(EarlyRoot, &AzaJsonSelectedParser) -> AzaJsonOutcome<'a, T, F>,
    /// The answer tells where each match stands.
    placed: bool,
    /// Or how each is spelled as JSON.
    spelled: bool,
}

impl<T, F> Clone for Answer<'_, T, F> {
    fn clone(&self) -> Self {
        *self
    }
}

impl<T, F> Copy for Answer<'_, T, F> {}

impl<'a> Answer<'a, AzaJsonMatches<'a>, Failure<'a>> {
    pub(super) const VALUES: Self = Self {
        of_value: values,
        of_early: EarlyRoot::values,
        placed: false,
        spelled: false,
    };
}

impl<'a> Answer<'a, Vec<AzaJsonMatch<'a, AzaJsonSpan>>, Failure<'a>> {
    pub(super) const SPANS: Self = Self {
        of_value: spans,
        of_early: EarlyRoot::spans,
        placed: true,
        spelled: false,
    };
}

impl<'a> Answer<'a, Vec<AzaJsonMatch<'a, AzaJsonString<'a>>>, Failure<'a>> {
    pub(super) const TEXTS: Self = Self {
        of_value: texts,
        of_early: EarlyRoot::texts,
        placed: true,
        spelled: true,
    };
}

type FirstWhole<'a, 'p> = FirstCall<'a, 'p, AzaJsonDocument<'a>, AzaJsonParseFailure<'a>>;

#[expect(
    clippy::large_enum_variant,
    reason = "the usual read stays in place; the rare one pays the allocation"
)]
enum Call<'a, 'p> {
    Whole(FirstWhole<'a, 'p>),
    Early(Box<EarlyFirst>),
}

/// The matches in the first value, in steps.
pub(super) struct FirstMatches<'a, 'p, T, F> {
    parser: &'p AzaJsonSelectedParser,
    call: Call<'a, 'p>,
    answer: Answer<'a, T, F>,
}

impl<'a, 'p, T, F> FirstMatches<'a, 'p, T, F> {
    pub(super) fn new(
        parser: &'p AzaJsonSelectedParser,
        input: AzaJsonInput<'a>,
        answer: Answer<'a, T, F>,
    ) -> Self {
        Self::begin(parser, input, answer, parser.reads_whole_values())
    }

    fn begin(
        parser: &'p AzaJsonSelectedParser,
        input: AzaJsonInput<'a>,
        answer: Answer<'a, T, F>,
        whole: bool,
    ) -> Self {
        let call = if whole {
            let call = FirstCall::new(&parser.parser, input, Verb::PARSE);
            Call::Whole(match answer.placed && !answer.spelled {
                true => call.placing_matches(),
                false => call,
            })
        } else {
            let early = EarlyFirst::new(parser, input, answer.placed, answer.spelled);
            Call::Early(Box::new(early))
        };
        Self {
            parser,
            call,
            answer,
        }
    }

    pub(super) fn step(&mut self, bytes: usize) -> Poll<AzaJsonOutcome<'a, T, F>> {
        let call = match &mut self.call {
            Call::Whole(call) => call,
            Call::Early(early) => {
                let root = early.step(bytes);
                return root.map(|root| (self.answer.of_early)(root, self.parser));
            }
        };
        let read = call.step(bytes);
        read.map(|read| (self.answer.of_value)(self.parser, call, place(call), read))
    }

    #[cfg(all(test, feature = "boundary"))]
    pub(super) fn has_value(&self) -> bool {
        matches!(&self.call, Call::Whole(call) if call.has_value())
    }

    /// The answer, read at once.
    pub(super) fn read(
        parser: &'p AzaJsonSelectedParser,
        input: AzaJsonInput<'a>,
        answer: Answer<'a, T, F>,
    ) -> AzaJsonOutcome<'a, T, F> {
        // A whole call needs no stream to deliver occurrences. Only use
        // a document that still contains every source member. At damage
        // the stream commits occurrences as they close. A whole recovery
        // can move those boundaries or regroup a closed value.
        let occurrences = parser.occurrences
            && parser.shapes_no_clean_item()
            && parser.document_walk_serves(input.units().len())
            && parser.parser.unpressed() >= input.units().len();
        let whole = parser.reads_whole_values() || occurrences;
        let mut operation = Self::begin(parser, input, answer, whole);
        if let Call::Whole(call) = &mut operation.call
            && let Some((read, place)) =
                call.clean(operation.answer.placed || operation.answer.spelled)
        {
            return (operation.answer.of_value)(
                parser,
                call,
                Some((call.whole(), place)),
                Ok(read),
            );
        }
        if occurrences {
            operation = Self::new(parser, input, operation.answer);
        }
        loop {
            if let Poll::Ready(answer) = operation.step(usize::MAX) {
                return answer;
            }
        }
    }

    pub(super) fn cancel(mut self) -> AzaJsonCancelled<'a> {
        let call = match &mut self.call {
            Call::Whole(call) => call,
            Call::Early(_) => {
                let Call::Early(early) = self.call else {
                    unreachable!("just seen");
                };
                return early.cancel();
            }
        };
        let cancelled = call.cancel();
        self.parser.cancelled(place(call), cancelled)
    }
}

fn place<'c>(call: &'c FirstWhole<'_, '_>) -> Option<(WholeText<'c>, RootPlace)> {
    let (whole, place) = call.place()?;
    Some((whole, place.clone()))
}

fn values<'a>(
    parser: &AzaJsonSelectedParser,
    _: &FirstWhole<'a, '_>,
    place: Option<(WholeText<'_>, RootPlace)>,
    read: Read<'a>,
) -> AzaJsonOutcome<'a, AzaJsonMatches<'a>, Failure<'a>> {
    match read {
        Err(failed) => Err(parser.failed(place, *failed)),
        Ok(read) => Ok(AzaJsonSuccess {
            value: parser.matches(place, read.value).collect(),
            completion: read.completion,
            span: read.span,
            more: read.more,
            diagnostics: read.diagnostics,
        }),
    }
}

fn spans<'a>(
    parser: &AzaJsonSelectedParser,
    _: &FirstWhole<'a, '_>,
    place: Option<(WholeText<'_>, RootPlace)>,
    read: Read<'a>,
) -> AzaJsonOutcome<'a, Vec<AzaJsonMatch<'a, AzaJsonSpan>>, Failure<'a>> {
    let read = match read {
        Err(failed) => return Err(parser.failed(place, *failed)),
        Ok(read) => read,
    };
    let mut matches = parser.matches(None, read.value);
    if let Some((whole, place)) = place {
        matches.index = place.index;
        matches.spans = matches.places(&parser.parser, whole, &place);
    }
    let spans = matches.spans.clone();
    Ok(AzaJsonSuccess {
        value: matches.with(spans.into_iter()),
        completion: None,
        span: None,
        more: read.more,
        diagnostics: read.diagnostics,
    })
}

fn texts<'a>(
    parser: &AzaJsonSelectedParser,
    call: &FirstWhole<'a, '_>,
    place: Option<(WholeText<'_>, RootPlace)>,
    read: Read<'a>,
) -> AzaJsonOutcome<'a, Vec<AzaJsonMatch<'a, AzaJsonString<'a>>>, Failure<'a>> {
    let read = match read {
        Err(failed) => return Err(parser.failed(place, *failed)),
        Ok(read) => read,
    };
    let mut matches = parser.matches(None, read.value);
    let mut texts = Vec::new();
    if let Some((whole, place)) = place {
        matches.index = place.index;
        let (text, spans, taken) = matches.stand(&parser.parser, whole, &place, true);
        if parser.parser.locations {
            matches.spans = match &place.values {
                Some(values) => matches.stand_at(whole, values),
                None => spans,
            };
        }
        let given = if text.is_none() { call.given() } else { None };
        let text = text.as_deref().unwrap_or(whole.text.bytes);
        texts.extend(taken.into_iter().map(|range| {
            if let Some(source) = given {
                return source.slice(range);
            }
            match alloc::string::String::from_utf8(text[range].to_vec()) {
                Ok(text) => AzaJsonString::Text(text.into()),
                Err(lone) => AzaJsonString::Wtf8(lone.into_bytes().into()),
            }
        }));
    }
    Ok(AzaJsonSuccess {
        value: matches.with(texts.into_iter()),
        completion: read.completion,
        span: read.span,
        more: read.more,
        diagnostics: read.diagnostics,
    })
}

#[cfg(test)]
mod tests {
    use super::Within;
    use crate::{
        AzaJsonKeyPattern, AzaJsonParser, AzaJsonPathSegment as Segment, AzaJsonValueTest,
        stored::Reads,
    };
    use alloc::{format, string::String, vec, vec::Vec};

    fn key(name: &'static str) -> Segment<'static> {
        Segment::Key(name.into())
    }

    /// The walks that follow one path find what the automaton finds, which answers every selection:
    /// in one value, and in each of several that share a document.
    #[test]
    fn a_walk_finds_what_the_automaton_finds() {
        use Segment::{Any, AnyDepth, Index};
        let paths = [
            vec![key("a")],
            vec![key("a"), Index(1), key("n")],
            vec![key("a"), Index(9)],
            vec![Any, key("n")],
            vec![Any, Any],
            vec![key("a"), Segment::Slice { from: 1, to: None }],
            vec![Segment::KeyPattern(AzaJsonKeyPattern::Prefix("n".into()))],
            vec![
                Any,
                key("n"),
                Segment::ValueTest(AzaJsonValueTest::Prefix("n".into())),
            ],
            vec![AnyDepth, key("n")],
            vec![AnyDepth, key("absent")],
            vec![AnyDepth, Index(0)],
            vec![AnyDepth, Any],
            vec![AnyDepth, key("n"), key("n")],
            vec![AnyDepth, key("n"), Any],
            vec![AnyDepth, key("a"), AnyDepth, key("n")],
            vec![key("a"), AnyDepth, key("a")],
            vec![AnyDepth, key("n"), AnyDepth, key("n")],
        ];
        let inputs = [
            r#"[{"n":1,"m":{"n":2}},{"n":3,"n":{"n":4}},[5,{"n":6,"x":"n"}],"n",7]"#,
            r#"{"a":[{"a":{"n":"n"}},[2,{"n":3}],{"n":"n"}],"n":{"a":{"a":{"n":4}}},"n":5}"#,
            r#"{"a":[],"b":{},"nn":"n"}"#,
            r#"{"n":{"n":1,"m":{"n":2,"n":3}},"a":{"a":{"n":4,"a":{"n":5}}},"x":{"n":{},"n":[]}}"#,
            r#"[["n","n",{"y":"n","n":"n"}],{"n":{"n":{"n":{"n":0}}}}]"#,
        ];
        let parser = AzaJsonParser::default();
        let reads = Reads::of(&parser);
        let lines = inputs.join("\n");
        let mut roots = alloc::collections::VecDeque::new();
        let (batch, _) = crate::yy::read_lines(
            lines.as_bytes(),
            crate::yy::Lines {
                first: true,
                behind: crate::yy::Behind::Nothing,
                apart: false,
                bare: None,
                max_depth: 254,
                budget: usize::MAX,
            },
            &mut roots,
            None,
        );
        let batch = batch.expect("clean lines");
        assert_eq!(roots.len(), inputs.len());
        for path in paths {
            let selected = parser.clone().select(vec![path.clone()]).expect("a path");
            let told = |hits: Option<Vec<super::Hit>>, within: &[Within]| -> Vec<String> {
                let hits = hits.expect("answered");
                let hits = hits
                    .iter()
                    .map(|hit| format!("{} {:?}", hit.at, hit.selectors));
                hits.chain(within.iter().map(|value| format!("from {}", value.hits)))
                    .collect()
            };
            let within = || -> Vec<Within> {
                let each = roots.iter().enumerate();
                each.map(|(nth, root)| Within {
                    value: root.0,
                    nth,
                    hits: 0,
                })
                .collect()
            };
            let (mut walked, mut all) = (within(), within());
            let got = selected.hits_in(&batch, &mut walked, reads);
            let want = selected.automaton_hits(&batch, &mut all, reads);
            assert_eq!(told(got, &walked), told(want, &all), "{path:?}");
            // Handed out, each names the value it stands in and its path there.
            let alone: Vec<String> = inputs
                .iter()
                .enumerate()
                .flat_map(|(nth, input)| {
                    let items: Vec<_> = selected.parse_many(*input).collect();
                    items.into_iter().map(move |item| {
                        let found = item.expect("clean").value;
                        format!("{nth} {:?} {:?}", found.path.to_vec(), found.value)
                    })
                })
                .collect();
            let together: Vec<String> = selected
                .parse_many(lines.as_str())
                .map(|item| {
                    let found = item.expect("clean").value;
                    let (nth, path) = (found.value_index, found.path.to_vec());
                    format!("{nth} {path:?} {:?}", found.value)
                })
                .collect();
            assert_eq!(together, alone, "{path:?}");
        }
    }
}
