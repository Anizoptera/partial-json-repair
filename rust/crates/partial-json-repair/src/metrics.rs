//! Counting what recovery did across many calls, for dashboards and alerting.
//!
//! TypeScript's `createMetrics` returns a parser that counts its own calls. Here the caller owns a
//! plain value and records each outcome: no verb needs a metrics variant, every verb that returns
//! an outcome works, and sharing across threads is the caller's ordinary `Mutex`, so the parser
//! stays `Sync` with no counter inside it.
//!
//! Repair counts are exact: they come from the report's bounded `repairs_by_kind` totals even
//! when `max_diagnostics` dropped its entry. Blocked-key totals likewise come from reversible
//! counters; omitting detail must not hide blocked occurrences from dashboards.

use crate::outcome::{AzaJsonOutcome, AzaJsonSuccess};
use crate::report::{AzaJsonDiagnostics, AzaJsonRepairKind};
use crate::value::AzaJsonString;
use alloc::vec::Vec;

/// Retained stream input, including the chunk being drained (feed copies it into the stream
/// buffer), excluding recovered output.
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
pub struct AzaJsonBufferMetrics {
    /// Bytes occupied by retained input units, excluding allocation headroom.
    pub retained_bytes: usize,
    /// Largest retained input content since collection started.
    pub peak_retained_bytes: usize,
    /// Releases that removed nonempty retained input, including terminal cleanup.
    pub compactions: usize,
}

/// Totals over every outcome recorded since creation or the last [`AzaJsonMetrics::reset`].
///
/// Record outcomes from a parser with diagnostics on; without a report only the attempt counts
/// move, because nothing says what was repaired.
#[derive(Clone, Debug, PartialEq)]
pub struct AzaJsonMetrics {
    /// Outcomes recorded.
    pub attempts: usize,
    /// Of those, successes.
    pub successes: usize,
    /// Of those, failures.
    pub failures: usize,
    /// Repairs made, per kind; kinds never seen are absent.
    pub repairs: Vec<(AzaJsonRepairKind, usize)>,
    /// Dangerous keys dropped or refused, per key; bounded by the configured dangerous keys.
    pub blocked_keys: Vec<(AzaJsonString<'static>, usize)>,
    /// False once a report omitted detail; summary totals remain exact.
    pub entries_complete: bool,
}

impl Default for AzaJsonMetrics {
    fn default() -> Self {
        Self {
            attempts: 0,
            successes: 0,
            failures: 0,
            repairs: Vec::new(),
            blocked_keys: Vec::new(),
            entries_complete: true,
        }
    }
}

impl AzaJsonMetrics {
    /// Empty totals.
    #[must_use]
    pub fn new() -> Self {
        Self::default()
    }

    /// Adds one outcome of any verb.
    pub fn record<T, F>(&mut self, outcome: &AzaJsonOutcome<'_, T, F>) {
        self.attempts += 1;
        let report = match outcome {
            Ok(AzaJsonSuccess { diagnostics, .. }) => {
                self.successes += 1;
                diagnostics.as_deref()
            }
            Err(failed) => {
                self.failures += 1;
                failed.diagnostics.as_deref()
            }
        };
        if let Some(report) = report {
            self.add(report);
        }
    }

    /// Starts a new interval.
    pub fn reset(&mut self) {
        *self = Self::new();
    }

    fn add(&mut self, report: &AzaJsonDiagnostics<'_>) {
        for &(kind, count) in &report.repairs_by_kind {
            bump(&mut self.repairs, kind, count, |k| *k == kind);
        }
        for (key, count) in &report.blocked_keys {
            match self.blocked_keys.iter_mut().find(|(seen, _)| seen == key) {
                Some((_, total)) => *total += count,
                None => self.blocked_keys.push((key.clone(), *count)),
            }
        }
        self.entries_complete &= report.entries_complete;
    }
}

/// A linear tally: both lists are bounded small sets (repair kinds, configured dangerous keys).
fn bump<K>(tally: &mut Vec<(K, usize)>, key: K, count: usize, same: impl Fn(&K) -> bool) {
    match tally.iter_mut().find(|(k, _)| same(k)) {
        Some((_, n)) => *n += count,
        None => tally.push((key, count)),
    }
}

#[cfg(test)]
mod tests {
    use super::AzaJsonMetrics;
    use crate::options::{AzaJsonDangerousKeyPolicy, AzaJsonDiagnosticsMode, AzaJsonParser};
    use crate::report::{AzaJsonRepairKind, AzaJsonSwitchableRepair};

    fn blocked(metrics: &AzaJsonMetrics, name: &str) -> usize {
        metrics
            .blocked_keys
            .iter()
            .find(|(key, _)| key == &crate::AzaJsonString::from(name))
            .map_or(0, |(_, count)| *count)
    }

    #[test]
    fn blocked_key_totals_do_not_depend_on_retained_report_entries() {
        for policy in [
            AzaJsonDangerousKeyPolicy::Drop,
            AzaJsonDangerousKeyPolicy::Reject,
        ] {
            for cap in [0, 1] {
                let parser = AzaJsonParser {
                    diagnostics: AzaJsonDiagnosticsMode::On,
                    max_diagnostics: cap,
                    on_dangerous_key: policy,
                    ..AzaJsonParser::default()
                };
                let mut metrics = AzaJsonMetrics::default();
                assert!(
                    metrics.entries_complete,
                    "no report detail has been omitted yet"
                );
                metrics.record(
                    &parser.parse(r#"[{"constructor":1},{"constructor":2},{"__proto__":3}]"#),
                );
                let count = |name| {
                    metrics
                        .blocked_keys
                        .iter()
                        .find(|(key, _)| key == &crate::AzaJsonString::from(name))
                        .map(|(_, count)| *count)
                };
                assert_eq!(
                    count("constructor"),
                    Some(2),
                    "policy {policy:?}, cap {cap}"
                );
                assert_eq!(count("__proto__"), Some(1));
                assert!(!metrics.entries_complete);
            }
        }
    }

    #[test]
    fn outer_drops_retract_nested_block_counts() {
        let parser = AzaJsonParser {
            diagnostics: AzaJsonDiagnosticsMode::On,
            max_diagnostics: 0,
            on_dangerous_key: AzaJsonDangerousKeyPolicy::Drop,
            custom_dangerous_keys: alloc::vec!["discard".into()],
            ..AzaJsonParser::default()
        };
        let mut metrics = AzaJsonMetrics::new();
        metrics.record(&parser.parse(r#"{"discard":{"constructor":1},"constructor":2}"#));
        assert_eq!(blocked(&metrics, "discard"), 1);
        assert_eq!(
            blocked(&metrics, "constructor"),
            1,
            "the dropped subtree must not count twice"
        );
        metrics.reset();
        assert_eq!(metrics, AzaJsonMetrics::default());
    }

    #[test]
    fn blocked_totals_survive_every_split_and_start_each_root_once() {
        let input = "{\"constructor\":1}\n{\"__proto__\":2}";
        for policy in [
            AzaJsonDangerousKeyPolicy::Drop,
            AzaJsonDangerousKeyPolicy::Reject,
        ] {
            let parser = AzaJsonParser {
                diagnostics: AzaJsonDiagnosticsMode::On,
                max_diagnostics: 0,
                on_dangerous_key: policy,
                ..AzaJsonParser::default()
            };
            for split in 0..=input.len() {
                let mut stream = crate::AzaJsonStreamParser::new(parser.clone());
                let mut metrics = AzaJsonMetrics::new();
                for chunk in [&input[..split], &input[split..]] {
                    for outcome in stream.feed(chunk) {
                        metrics.record(&outcome);
                    }
                }
                for outcome in stream.end() {
                    metrics.record(&outcome);
                }
                assert_eq!(metrics.attempts, 2, "policy {policy:?}, split {split}");
                assert_eq!(blocked(&metrics, "constructor"), 1);
                assert_eq!(blocked(&metrics, "__proto__"), 1);
            }
        }
    }

    #[test]
    fn counts_every_repair_even_past_the_entry_cap() {
        let parser = AzaJsonParser {
            diagnostics: AzaJsonDiagnosticsMode::On,
            max_diagnostics: 1,
            on_dangerous_key: AzaJsonDangerousKeyPolicy::Drop,
            ..AzaJsonParser::default()
        };
        let mut metrics = AzaJsonMetrics::new();
        metrics.record(&parser.parse("{'a':1,'b':2,'c':3}"));
        metrics.record(&parser.parse(r#"{"__proto__":1}"#));
        metrics.record(&AzaJsonParser::strict().parse("{'a':1}"));
        assert_eq!(
            (metrics.attempts, metrics.successes, metrics.failures),
            (3, 2, 1)
        );
        let single = metrics.repairs.iter().find(|(k, _)| {
            *k == AzaJsonRepairKind::Switchable(AzaJsonSwitchableRepair::SingleQuote)
        });
        assert_eq!(single.map(|(_, n)| *n), Some(3));
        assert_eq!(metrics.blocked_keys.len(), 1);
        assert!(!metrics.entries_complete);
    }
}
