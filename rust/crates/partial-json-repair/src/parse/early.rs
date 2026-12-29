//! Selected calls on whole input whose matches are told one by one as each ends: every occurrence
//! in the source, or only the first match of each path (`stop_after_matches`).
//!
//! The input is read as a stream that got all of it in one chunk, so both callers see the same
//! matches. A caller who stops early gets nothing of what stands after the last match, damage
//! included.

use alloc::{boxed::Box, collections::VecDeque, vec, vec::Vec};
use core::{cmp::Reverse, task::Poll};

use super::{AzaJsonCancelled, AzaJsonInput, AzaJsonMatches, MatchCuts, matched::SelectedItem};
use crate::{
    AzaJsonDocument, AzaJsonPathSegment, AzaJsonSelectedParser, AzaJsonString,
    outcome::{AzaJsonFailed, AzaJsonMatch, AzaJsonOutcome, AzaJsonParseFailure, AzaJsonSuccess},
    report::AzaJsonSpan,
    stream::{AzaJsonStreamItem, WholeAsStream},
};

type Match = AzaJsonMatch<'static, AzaJsonDocument<'static>>;
type Failure<'a> = AzaJsonParseFailure<'a, AzaJsonMatches<'a>>;

/// Which paths still wait for their first match.
struct FirstOfEach {
    waits: Vec<bool>,
    /// Paths after these are the keys the caller requires of the root, looked for beside them.
    selectors: usize,
    /// Where the last of them ended.
    stopped: Option<usize>,
}

impl FirstOfEach {
    /// Leaves `found` the paths it is the first match of; whether any is left. A call that fails
    /// already (`refused`) goes on to where the value ends, whose failure it returns.
    fn keeps(&mut self, found: &mut Match, refused: bool) -> bool {
        if self.stopped.is_some() {
            return false;
        }
        let mut first = crate::AzaJsonSelectorIds::default();
        for &id in found.selectors.iter() {
            if core::mem::take(&mut self.waits[id]) && id < self.selectors {
                first.push(id);
            }
        }
        if !refused && !self.waits.contains(&true) {
            self.stopped = Some(found.span.map_or(0, |span| span.end.offset));
        }
        found.selectors = first;
        !found.selectors.is_empty()
    }
}

/// The matches of whole input, each told once it ended.
pub(super) struct EarlyMatches {
    input: WholeAsStream,
    /// `None`: every occurrence is told.
    first: Option<FirstOfEach>,
    locations: bool,
    waiting: VecDeque<SelectedItem<'static>>,
    /// How the value ended that the waiting matches stand in.
    ended: Option<MatchCuts>,
    done: bool,
}

impl EarlyMatches {
    /// `placed`: the caller needs to know where each match stands. `spelled`: it wants each as JSON
    /// text.
    fn new(
        parser: &AzaJsonSelectedParser,
        input: AzaJsonInput<'_>,
        (placed, spelled): (bool, bool),
    ) -> Self {
        let locations = parser.parser.locations;
        let first = parser.selection.stop_when_matched && !parser.occurrences;
        let mut parser = parser.clone();
        parser.parser.locations |= placed || first;
        parser.occurrences = true;
        parser.selection.stop_when_matched = false;
        let mut waits = None;
        if first {
            let selectors = parser.selection.selectors;
            let keys = parser.parser.required_keys.iter();
            let keys = keys.map(|key| vec![AzaJsonPathSegment::Key(key.clone())]);
            parser.selection = parser.selection.beside(keys);
            waits = Some(FirstOfEach {
                waits: vec![true; parser.selection.selectors],
                selectors,
                stopped: None,
            });
        }
        Self {
            input: WholeAsStream::new(&parser, input, spelled),
            first: waits,
            locations,
            waiting: VecDeque::new(),
            ended: None,
            done: false,
        }
    }

    /// `parse_many` of `parser`.
    pub(super) fn every(parser: &AzaJsonSelectedParser, input: AzaJsonInput<'_>) -> Self {
        Self::new(parser, input, (false, false))
    }

    /// The next match within `bytes` more, or `None` when no more is left.
    pub(super) fn step(&mut self, bytes: usize) -> Poll<Option<SelectedItem<'static>>> {
        loop {
            if let Some(item) = self.waiting.pop_front() {
                return Poll::Ready(Some(item));
            }
            if self.done {
                return Poll::Ready(None);
            }
            let read = match self.input.next(bytes) {
                Poll::Pending => return Poll::Pending,
                Poll::Ready(None) => return Poll::Ready(None),
                Poll::Ready(Some(read)) => read,
            };
            let cuts = read.item.as_ref().map(MatchCuts::of_item);
            let report = match &read.item {
                Some(Ok(value)) => value.diagnostics.clone(),
                Some(Err(failed)) => failed.diagnostics.clone(),
                None => read.report,
            };
            for mut found in read.matches {
                if self
                    .first
                    .as_mut()
                    .is_some_and(|first| !first.keeps(&mut found, read.refused))
                {
                    continue;
                }
                let mut completion = cuts
                    .as_ref()
                    .map(|cuts| cuts.of(&found.path))
                    .unwrap_or_default();
                completion.unchecked_from = self.stopped();
                self.waiting.push_back(Ok(AzaJsonSuccess {
                    completion: Some(completion),
                    value: found.located(self.locations),
                    span: None,
                    more: false,
                    diagnostics: report.clone(),
                }));
            }
            self.ended = cuts;
            self.done = self.stopped().is_some();
            if let Some(Err(failed)) = read.item
                && !self.done
            {
                let failure = failed.failure.map_recovered(|_| Vec::new());
                self.waiting.push_back(Err(Box::new(AzaJsonFailed {
                    failure: failure.after_eager_delivery(),
                    diagnostics: failed.diagnostics,
                })));
            }
        }
    }

    fn stopped(&self) -> Option<usize> {
        self.first.as_ref()?.stopped
    }

    pub(super) fn cancel(self) -> AzaJsonCancelled<'static> {
        let mut cancelled = self.input.stop();
        if !self.waiting.is_empty() {
            // Their value is read: how it ended is known, though not all of it was handed over.
            let ended = self.ended.map(|cuts| cuts.root().clone());
            cancelled.completion = cancelled.completion.or(ended);
        }
        let told = self.waiting.into_iter().filter_map(Result::ok);
        let mut matches: Vec<_> = told.map(|item| item.value).collect();
        if !self.done {
            let more = cancelled.matches.take().into_iter().flatten();
            matches.extend(more.map(|found| found.located(self.locations)));
        }
        cancelled.matches = Some(matches);
        cancelled
    }
}

/// What the first value of whole input gave a selected call.
pub(super) struct EarlyRoot {
    matches: Vec<Match>,
    /// Each match as JSON text, for a caller who asked for it.
    texts: Vec<AzaJsonString<'static>>,
    /// How the value ended; `None`: the read stopped before that.
    end: Option<AzaJsonStreamItem<'static>>,
    stopped: Option<usize>,
    more: bool,
}

/// The matches of the first value, in steps.
pub(super) struct EarlyFirst {
    early: EarlyMatches,
    root: Option<EarlyRoot>,
}

impl EarlyFirst {
    pub(super) fn new(
        parser: &AzaJsonSelectedParser,
        input: AzaJsonInput<'_>,
        placed: bool,
        spelled: bool,
    ) -> Self {
        Self {
            early: EarlyMatches::new(parser, input, (placed, spelled)),
            root: Some(EarlyRoot {
                matches: Vec::new(),
                texts: Vec::new(),
                end: None,
                stopped: None,
                more: false,
            }),
        }
    }

    pub(super) fn step(&mut self, bytes: usize) -> Poll<EarlyRoot> {
        while let Some(root) = &mut self.root {
            let read = match self.early.input.next(bytes) {
                Poll::Pending => return Poll::Pending,
                Poll::Ready(read) => read,
            };
            // What follows the value only tells that there is more.
            if root.end.is_some() {
                let value = |read: crate::parse::Arrival| {
                    read.matches.len() != 0 || matches!(read.item, Some(Ok(_)))
                };
                root.more = read.is_some_and(value);
                break;
            }
            let Some(read) = read else {
                break;
            };
            let mut texts = read.texts.into_iter();
            for mut found in read.matches {
                let text = texts.next();
                let first = self.early.first.as_mut();
                if first.is_none_or(|first| first.keeps(&mut found, read.refused)) {
                    root.matches.push(found);
                    root.texts.extend(text);
                }
            }
            root.stopped = self.early.stopped();
            root.end = read.item;
            if root.stopped.is_some() || matches!(root.end, Some(Err(_))) {
                break;
            }
        }
        let Some(mut root) = self.root.take() else {
            return Poll::Pending;
        };
        if self.early.first.is_some() {
            root.in_document_order();
        }
        Poll::Ready(root)
    }

    pub(super) fn cancel(self) -> AzaJsonCancelled<'static> {
        let locations = self.early.locations;
        let mut cancelled = self.early.cancel();
        if let Some(root) = self.root {
            let mut matches = root.matches;
            if let Some(end) = root.end {
                // The value is read, and only what follows it was looked for.
                cancelled.completion = Some(MatchCuts::of_item(&end).root().clone());
            } else {
                matches.extend(cancelled.matches.take().into_iter().flatten());
            }
            let matches = matches.into_iter().map(|found| found.located(locations));
            cancelled.matches = Some(matches.collect());
        }
        cancelled
    }
}

impl EarlyRoot {
    /// A container before what stands in it.
    fn in_document_order(&mut self) {
        let texts = core::mem::take(&mut self.texts).into_iter().map(Some);
        let texts = texts.chain(core::iter::repeat_with(|| None));
        let mut found: Vec<_> = core::mem::take(&mut self.matches)
            .into_iter()
            .zip(texts)
            .collect();
        found.sort_by_key(|(found, _)| {
            let span = found.span.as_ref();
            span.map(|span| (span.start.offset, Reverse(span.end.offset)))
        });
        for (found, text) in found {
            self.matches.push(found);
            self.texts.extend(text);
        }
    }

    /// The outcome of the call, `make` telling what it hands over for each match. `whole`: that
    /// is recovered data, so how much of the value it covers is told too.
    fn answer<'a, T>(
        self,
        whole: bool,
        locations: bool,
        make: impl FnOnce(Vec<Match>, Vec<AzaJsonString<'static>>) -> T,
    ) -> AzaJsonOutcome<'a, T, Failure<'a>> {
        let mut answer = AzaJsonSuccess {
            value: (),
            completion: whole.then(Default::default),
            span: None,
            more: self.more,
            diagnostics: None,
        };
        match self.end {
            Some(Err(failed)) => {
                let matches = self.matches;
                return Err(Box::new(AzaJsonFailed {
                    failure: failed.failure.map_recovered(|_| matches),
                    diagnostics: failed.diagnostics,
                }));
            }
            Some(Ok(value)) => {
                if whole {
                    answer.completion = value.completion;
                    answer.span = value.span.filter(|_| locations);
                }
                answer.diagnostics = value.diagnostics;
            }
            None => {}
        }
        if let Some(completion) = &mut answer.completion {
            completion.unchecked_from = self.stopped;
        }
        Ok(AzaJsonSuccess {
            value: make(self.matches, self.texts),
            completion: answer.completion,
            span: answer.span,
            more: answer.more,
            diagnostics: answer.diagnostics,
        })
    }

    pub(super) fn values<'a>(
        self,
        parser: &AzaJsonSelectedParser,
    ) -> AzaJsonOutcome<'a, AzaJsonMatches<'a>, Failure<'a>> {
        let locations = parser.parser.locations;
        self.answer(true, locations, |matches, _| {
            let matches = matches.into_iter();
            matches.map(|found| found.located(locations)).collect()
        })
    }

    pub(super) fn spans<'a>(
        self,
        _: &AzaJsonSelectedParser,
    ) -> AzaJsonOutcome<'a, Vec<AzaJsonMatch<'a, AzaJsonSpan>>, Failure<'a>> {
        self.answer(false, false, |matches, _| {
            let placed = matches.into_iter().filter_map(|found| {
                let span = found.span?;
                Some(with_value(found, span))
            });
            placed.collect()
        })
    }

    pub(super) fn texts<'a>(
        self,
        parser: &AzaJsonSelectedParser,
    ) -> AzaJsonOutcome<'a, Vec<AzaJsonMatch<'a, AzaJsonString<'a>>>, Failure<'a>> {
        let locations = parser.parser.locations;
        self.answer(true, locations, |matches, texts| {
            let spelled = matches.into_iter().zip(texts);
            spelled
                .map(|(found, text)| with_value(found.located(locations), text))
                .collect()
        })
    }
}

fn with_value<'a, T>(found: Match, value: T) -> AzaJsonMatch<'a, T> {
    AzaJsonMatch {
        value,
        path: found.path,
        value_index: found.value_index,
        span: found.span,
        selectors: found.selectors,
    }
}
