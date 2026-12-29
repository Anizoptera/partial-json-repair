//! `AzaJsonParser::shape`: a summary of exactly the values `parse_many` delivers.

use core::num::NonZeroUsize;

use super::AzaJsonInput;
use crate::options::AzaJsonParser;
use crate::outcome::{AzaJsonOutcome, AzaJsonParseFailure};
use crate::shape::AzaJsonShape;
use crate::value::AzaJsonDocument;

impl AzaJsonParser {
    /// The shape of every value `parse_many` delivers with this parser (paths, types, counts,
    /// string and array length ranges); a failure's recovered value is summarised too. Every option
    /// applies as it does to `parse_many`. `max_paths` bounds the distinct paths kept (default 256,
    /// about a screen); a value past it is counted in `omitted`, never refused.
    ///
    /// Why fold each delivered value and release it, not a fold of the builder's placement events:
    /// the builder revises what it placed (a duplicate key keeps the last value, an unbracketed
    /// list wraps its first root, `reject` empties a refused object), so only the delivered value
    /// is the answer, and parsing and walking it was faster than the event fold, which switched
    /// off the clean-input fast paths. One root's value is held at a time.
    #[must_use]
    pub fn shape<'a>(
        &self,
        input: impl Into<AzaJsonInput<'a>>,
        max_paths: Option<NonZeroUsize>,
    ) -> AzaJsonShape {
        let mut total = AzaJsonShape::new(max_paths);
        let input = input.into();
        // One clean root needs none of what tells several apart.
        {
            let text = match input {
                AzaJsonInput::Text(text) => Some(text),
                AzaJsonInput::Bytes(bytes)
                    if crate::outcome::AzaJsonEncoding::declared_by(bytes).is_none() =>
                {
                    partial_json_repair_kernels::utf8_text(bytes)
                }
                _ => None,
            };
            if let Some(success) =
                text.and_then(|text| self.yy_whole(text.as_bytes(), true, &mut None))
            {
                total.add(&Ok(success));
                return total;
            }
        }
        for outcome in self.parse_many(input) {
            total.add(&outcome);
        }
        total
    }
}

impl AzaJsonShape {
    /// Folds one `parse_many` or stream item: its value, or a failure's recovered value; input with
    /// no JSON adds nothing. Job: summarise values as a stream delivers them, holding none.
    pub fn add(
        &mut self,
        outcome: &AzaJsonOutcome<'_, AzaJsonDocument<'_>, AzaJsonParseFailure<'_>>,
    ) {
        let (value, report) = match outcome {
            Ok(success) => {
                if !success.completion.as_ref().is_none_or(|c| c.is_complete()) {
                    self.mark_incomplete();
                }
                (Some(&success.value), success.diagnostics.as_deref())
            }
            Err(failed) => {
                // Input holding no JSON cuts nothing and delivers nothing.
                if matches!(failed.failure, AzaJsonParseFailure::NoJsonFound) {
                    return;
                }
                self.mark_incomplete();
                let recovered = match &failed.failure {
                    AzaJsonParseFailure::NoMatch { recovered, .. }
                    | AzaJsonParseFailure::PolicyRefused { recovered, .. }
                    | AzaJsonParseFailure::LimitReached { recovered, .. } => recovered.as_ref(),
                    _ => None,
                };
                (recovered.map(|r| &r.value), failed.diagnostics.as_deref())
            }
        };
        // Only a summarised value's recovery counts: a refusal that delivered nothing is told
        // by `is_complete`, and its repairs describe no value in the summary.
        if let Some(value) = value {
            if let Some(report) = report {
                self.add_damage(report.counts, report.confidence);
            }
            if let Some((doc, at)) = value.yy_value() {
                self.fold_document(doc, at);
                return;
            }
            self.fold(value.root());
        }
    }
}
