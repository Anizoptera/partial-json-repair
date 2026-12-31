//! Split literal text without regex syntax, repeated suffix scans or surrogate loss.

use super::normalize_types::AzaJsonNormalizationConversionFailure as Failure;
use crate::{AzaJson, AzaJsonBuilder, AzaJsonDocument, AzaJsonString, AzaJsonText};
use alloc::vec;
use alloc::vec::Vec;
use core::ops::Range;

/// A reusable literal separator declaration, with declaration-order ties.
pub struct AzaJsonNormalizationSplit<'a> {
    separators: Vec<AzaJsonString<'a>>,
    // Immutable declarations cache representation and prefix safety across repeated readings.
    utf8: bool,
    pub(super) prefix_stable: bool,
}

impl<'a> AzaJsonNormalizationSplit<'a> {
    /// Empty text alone splits code units; empty alternatives beside other separators are invalid.
    pub fn new<Part: Into<AzaJsonString<'a>>>(
        separators: impl IntoIterator<Item = Part>,
    ) -> Result<Self, Failure> {
        let separators: Vec<_> = separators.into_iter().map(Into::into).collect();
        let mut utf8 = true;
        let mut prefix_stable = true;
        for separator in &separators {
            // Only emptiness and a multi-unit prefix matter; do not count the whole spelling.
            let length = separator.code_units().take(2).count();
            if length == 0 && separators.len() > 1 {
                return Err(Failure::InvalidSeparator);
            }
            utf8 &= matches!(separator, AzaJsonString::Text(_));
            prefix_stable &= length <= 1;
        }
        Ok(Self {
            prefix_stable: prefix_stable || separators.len() <= 1,
            separators,
            utf8,
        })
    }

    pub(super) fn read(&self, text: AzaJsonText<'_>) -> AzaJsonDocument<'static> {
        if self.separators.is_empty() {
            return list([text]);
        }
        if self.separators.len() == 1 {
            let separator = &self.separators[0];
            if separator.code_units().next().is_none() {
                return list_of_units(text.code_units().map(|unit| [unit]));
            }
            if let (AzaJsonText::Text(text), AzaJsonString::Text(separator)) = (text, separator) {
                return list(text.split(separator.as_ref()).map(AzaJsonText::Text));
            }
        }
        if self.utf8
            && let AzaJsonText::Text(text) = text
        {
            let separators = self
                .separators
                .iter()
                .filter_map(|separator| match separator {
                    AzaJsonString::Text(text) => Some(text.as_bytes()),
                    AzaJsonString::Wtf8(_) => None,
                });
            // Nonempty UTF-8 needles match only at character boundaries, so these slices stay valid.
            let parts = split(text.as_bytes(), separators);
            return list(parts.into_iter().map(|part| AzaJsonText::Text(&text[part])));
        }
        let units = code_units(text);
        let separators: Vec<_> = self
            .separators
            .iter()
            .map(|text| code_units(text.lend()))
            .collect();
        let parts = split(&units, separators.iter().map(Vec::as_slice));
        list_of_units(parts.into_iter().map(|part| &units[part]))
    }
}

fn list<'t>(parts: impl IntoIterator<Item = AzaJsonText<'t>>) -> AzaJsonDocument<'static> {
    AzaJsonDocument::array(parts.into_iter().map(AzaJson::String)).into_owned()
}

fn list_of_units(parts: impl IntoIterator<Item = impl AsRef<[u16]>>) -> AzaJsonDocument<'static> {
    let mut out = AzaJsonBuilder::default();
    out.open_array();
    for part in parts {
        out.text(part.as_ref().into());
    }
    out.close();
    out.finish().unwrap_or_else(|| AzaJson::Null.into())
}

// Splitting outside UTF-8 mode works on UTF-16 units, as JavaScript does: a separator can match
// half of a surrogate pair there, which a byte split could not.
fn code_units(text: AzaJsonText<'_>) -> Vec<u16> {
    text.code_units().collect()
}

fn split<'a, 'b, Unit: Eq + 'b>(
    text: &'a [Unit],
    separators: impl IntoIterator<Item = &'b [Unit]>,
) -> Vec<Range<usize>> {
    // Each cursor scans forward once and keeps only its next match.
    let mut searches: Vec<_> = separators
        .into_iter()
        .map(|separator| Matches::new(text, separator).peekable())
        .collect();
    let mut parts = Vec::new();
    let mut start = 0;
    loop {
        let next = searches
            .iter_mut()
            .enumerate()
            .filter_map(|(index, search)| search.peek().map(|&(start, end)| (start, index, end)))
            .min();
        let Some((at, _, end)) = next else { break };
        parts.push(start..at);
        start = end;
        // Keep each cursor's next match. Absent alternatives never rescan another suffix.
        for search in &mut searches {
            while search.peek().is_some_and(|&(at, _)| at < start) {
                search.next();
            }
        }
    }
    parts.push(start..text.len());
    parts
}

struct Matches<'a, 'b, Unit> {
    text: &'a [Unit],
    separator: &'b [Unit],
    failure: Vec<usize>,
    at: usize,
    matched: usize,
}

impl<'a, 'b, Unit: Eq> Matches<'a, 'b, Unit> {
    fn new(text: &'a [Unit], separator: &'b [Unit]) -> Self {
        // The declaration validates empty separators, and the code-unit route consumes them above.
        let mut failure = vec![0; separator.len()];
        let mut matched = 0;
        // Each entry keeps the longest proper prefix ending here, including overlapping matches.
        for index in 1..separator.len() {
            while matched > 0 && separator[index] != separator[matched] {
                matched = failure[matched - 1];
            }
            if separator[index] == separator[matched] {
                matched += 1;
            }
            failure[index] = matched;
        }
        Self {
            text,
            separator,
            failure,
            at: 0,
            matched: 0,
        }
    }
}

impl<Unit: Eq> Iterator for Matches<'_, '_, Unit> {
    type Item = (usize, usize);
    fn next(&mut self) -> Option<Self::Item> {
        while self.at < self.text.len() {
            while self.matched > 0 && self.text[self.at] != self.separator[self.matched] {
                self.matched = self.failure[self.matched - 1];
            }
            if self.text[self.at] == self.separator[self.matched] {
                self.matched += 1;
            }
            self.at += 1;
            if self.matched == self.separator.len() {
                let start = self.at - self.separator.len();
                // A different separator may win this position; retain this one's overlapping suffix.
                self.matched = self.failure[self.matched - 1];
                return Some((start, self.at));
            }
        }
        None
    }
}
