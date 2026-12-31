//! Report construction and source-preserving repair projections.

mod mode;
pub use mode::AzaJsonDiagnosticsMode;

use alloc::boxed::Box;
#[cfg(feature = "report")]
use alloc::vec::Vec;

use super::Source;
use crate::options::AzaJsonParser;
use crate::outcome::AzaJsonFailed;
#[cfg(feature = "report")]
use crate::report::{AzaJsonCounts, AzaJsonRepair, totals::confidence_from_counts};
use crate::report::{AzaJsonDiagnostics, AzaJsonParseError, AzaJsonScope};

/// The report of what recovery on the yy document logged for a root, and of the values after it. It
/// takes the path of each entry out of `log`: a copy cost a report more than anything else in it.
#[cfg(feature = "report")]
fn recovered<'a>(
    options: &AzaJsonParser,
    whole: super::whole::WholeText<'a>,
    log: &mut crate::yy::recover::Log,
    later: &crate::yy::roots::Later,
) -> AzaJsonDiagnostics<'a> {
    let (source, start) = whole.source();
    let seldom = log.seldom.as_ref();
    let mut by_kind = seldom.map_or_else(Vec::new, |seldom| seldom.earlier.clone());
    for repair in &log.repairs {
        match by_kind.iter_mut().find(|(seen, _)| *seen == repair.kind) {
            Some((_, count)) => *count += repair.times,
            None => by_kind.push((repair.kind, repair.times)),
        }
    }
    by_kind.sort_unstable_by_key(|(kind, _)| kind.as_str());
    // Refusals and repairs share the caller's one limit on entries.
    let room = options.max_diagnostics;
    let errors: Vec<_> = log
        .refusals
        .iter_mut()
        .take(room)
        .map(logged_errors(log.index, &source, start))
        .collect();
    let repairs = log
        .repairs
        .iter_mut()
        .take(room - errors.len())
        .map(|repair| AzaJsonRepair {
            kind: repair.kind,
            at: source.position(start.wrapping_add(repair.at)),
            path: core::mem::take(&mut repair.path),
            value_index: log.index,
        })
        .collect();
    let blocked = seldom
        .iter()
        .flat_map(|seldom| &seldom.blocked)
        .map(|&(key, count)| (options.dangerous_key_name(key), count))
        .collect();
    let mut report = assemble(
        repairs,
        errors,
        log.refused,
        by_kind,
        blocked,
        log.stopped,
        options.report_scope(),
    );
    report.later_values = later
        .spans
        .iter()
        .map(|span| source.span(start + span.start, start + span.end))
        .collect();
    report.entries_complete &= !later.unlisted;
    report
}

impl AzaJsonParser {
    /// How much of the input a report is about.
    pub(super) fn report_scope(&self) -> AzaJsonScope {
        #[cfg(feature = "select")]
        let narrowed = self.selects() || self.skip.selected.is_some();
        #[cfg(not(feature = "select"))]
        let narrowed = self.selects();
        if narrowed && !self.diagnostics.audits() {
            AzaJsonScope::Selected
        } else {
            AzaJsonScope::All
        }
    }

    /// The report of an undamaged value with nothing to tell behind it, when the caller asked for one.
    pub(crate) fn clean_report(&self) -> Option<Box<AzaJsonDiagnostics<'static>>> {
        let mut report = self.diagnostics.empty()?;
        report.scope = self.report_scope();
        Some(report)
    }
}

/// A refusal recovery logged, as the error a caller sees. `start`: where in `source` the text starts
/// whose offsets the log counts.
pub(super) fn logged_errors<'a, 's>(
    index: usize,
    source: &'s Source<'a>,
    start: usize,
) -> impl FnMut(&mut crate::yy::recover::Refusal) -> AzaJsonParseError<'a> + 's {
    let mut locate = source.locations();
    move |refusal| {
        let at = start.wrapping_add(refusal.at);
        let (line, column) = locate(at);
        AzaJsonParseError {
            kind: refusal.kind,
            at: source.position(at),
            line,
            column,
            context: source.context(at),
            refused: refusal.repair,
            path: core::mem::take(&mut refusal.path),
            value_index: index,
        }
    }
}

/// The parts every report route computes alike, from its entries and per-kind counts.
#[cfg(feature = "report")]
fn assemble<'a>(
    repairs: Vec<AzaJsonRepair<'a>>,
    errors: Vec<AzaJsonParseError<'a>>,
    refused_count: usize,
    repairs_by_kind: Vec<(crate::AzaJsonRepairKind, usize)>,
    blocked_keys: Vec<(crate::AzaJsonString<'static>, usize)>,
    stopped: bool,
    scope: AzaJsonScope,
) -> AzaJsonDiagnostics<'a> {
    let repair_count = repairs_by_kind.iter().map(|(_, count)| count).sum();
    let confidence = confidence_from_counts(&repairs_by_kind);
    AzaJsonDiagnostics {
        counts: AzaJsonCounts {
            repairs: repair_count,
            errors: refused_count,
        },
        repairs_by_kind,
        blocked_keys,
        // Refusals cost nothing: a declined leniency says the caller would not accept the spelling,
        // not that the value read is less certain. Only repairs move the score.
        confidence,
        entries_complete: repairs.len() == repair_count && errors.len() == refused_count,
        // A spent budget stopped the scan even where the stop had nowhere left to be RAISED: the
        // unwind that closes what the input left open runs past the last member boundary, so
        // `[{"name": "John"` under `max_errors: 1` reaches the end of the walk with the budget
        // already gone. What the caller is owed is the same either way — this value was not read to
        // its end. Asked of recovery at the moment the value is produced, so a value completed
        // BEFORE the budget latched still reports the truth about itself. A budget spent while the
        // candidate was undecided stopped nothing: `[` under STRICT refuses at
        // finalisation having read every byte.
        scan_complete: !stopped,
        scope,
        repairs,
        errors,
        later_values: Vec::new(),
        #[cfg(feature = "schema")]
        schema: None,
    }
}

/// A failure that never reached recovery. Its report is empty rather than absent, so a caller who
/// asked for one finds it on every branch.
pub(crate) fn bare<'a, F>(failure: F, mode: AzaJsonDiagnosticsMode) -> Box<AzaJsonFailed<'a, F>> {
    Box::new(AzaJsonFailed {
        failure,
        diagnostics: mode.empty(),
    })
}
