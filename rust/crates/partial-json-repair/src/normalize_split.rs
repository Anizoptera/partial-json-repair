//! Split literal text without regex syntax, repeated suffix scans or surrogate loss.

use super::normalize_types::AzaJsonNormalizationConversionFailure as Failure;
use crate::{AzaJson, AzaJsonDocument, AzaJsonString};
use alloc::borrow::ToOwned;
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

    pub(super) fn read(&self, text: &AzaJsonString<'_>) -> AzaJsonDocument<'static> {
        if self.separators.is_empty() {
            return AzaJsonDocument::array([AzaJson::String(text.clone().into_owned())]);
        }
        if self.separators.len() == 1 {
            let separator = &self.separators[0];
            if separator.code_units().next().is_none() {
                return AzaJsonDocument::array(
                    text.code_units()
                        .map(|unit| AzaJson::String(vec![unit].into())),
                );
            }
            if let (AzaJsonString::Text(text), AzaJsonString::Text(separator)) = (text, separator) {
                return AzaJsonDocument::array(
                    text.split(separator.as_ref())
                        .map(|part| AzaJson::String(part.to_owned().into())),
                );
            }
        }
        if self.utf8
            && let AzaJsonString::Text(text) = text
        {
            let separators = self
                .separators
                .iter()
                .filter_map(|separator| match separator {
                    AzaJsonString::Text(text) => Some(text.as_bytes()),
                    AzaJsonString::Wtf8(_) => None,
                });
            // Nonempty UTF-8 needles match only at character boundaries, so these slices stay valid.
            return AzaJsonDocument::array(split(text.as_bytes(), separators, |range| {
                AzaJson::String(text[range].to_owned().into())
            }));
        }
        let units = code_units(text);
        let separators: Vec<_> = self.separators.iter().map(code_units).collect();
        AzaJsonDocument::array(split(
            &units,
            separators.iter().map(Vec::as_slice),
            |range| AzaJson::String(units[range].to_vec().into()),
        ))
    }
}

// Splitting outside UTF-8 mode works on UTF-16 units, as JavaScript does: a separator can match
// half of a surrogate pair there, which a byte split could not.
fn code_units(text: &AzaJsonString<'_>) -> Vec<u16> {
    text.code_units().collect()
}

fn split<'a, 'b, Unit: Eq + 'b>(
    text: &'a [Unit],
    separators: impl IntoIterator<Item = &'b [Unit]>,
    mut piece: impl FnMut(Range<usize>) -> AzaJson<'static>,
) -> Vec<AzaJson<'static>> {
    // Each cursor scans forward once; emit pieces directly instead of retaining all matches.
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
        parts.push(piece(start..at));
        start = end;
        // Keep each cursor's next match. Absent alternatives never rescan another suffix.
        for search in &mut searches {
            while search.peek().is_some_and(|&(at, _)| at < start) {
                search.next();
            }
        }
    }
    parts.push(piece(start..text.len()));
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
