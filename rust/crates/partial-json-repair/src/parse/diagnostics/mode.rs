//! Reporting values own their collectors so unused reports have no reference from plain parsing.

use crate::report::AzaJsonDiagnostics;
#[cfg(all(feature = "report", feature = "schema"))]
use crate::report::AzaJsonRepairKind;
use alloc::boxed::Box;
use core::fmt;

struct Reporter {
    audit: bool,
    // Adds a repair found after the scan (a schema fit) to a finished report and rescores it.
    #[cfg(all(feature = "report", feature = "schema"))]
    add_repair: fn(&mut AzaJsonDiagnostics<'_>, AzaJsonRepairKind),
    clean: fn() -> AzaJsonDiagnostics<'static>,
    // The report of what recovery logged on the way to a root, and of the values after it.
    recovered: for<'a> fn(
        &crate::AzaJsonParser,
        super::super::whole::WholeText<'a>,
        &mut crate::yy::recover::Log,
        &crate::yy::roots::Later,
    ) -> AzaJsonDiagnostics<'a>,
}

/// How much reporting the caller asks for; reports require the `report` feature.
#[derive(Clone, Copy, Default)]
pub struct AzaJsonDiagnosticsMode(Option<&'static Reporter>);

// These closed values keep the existing choice spelling. The collector travels with the value,
// rather than a shared match referencing every report implementation from every parser.
#[allow(
    non_upper_case_globals,
    reason = "Closed mode values retain their choice spelling."
)]
impl AzaJsonDiagnosticsMode {
    /// No report and no collector to retain.
    pub const Off: Self = Self(None);

    /// Collect repairs for the result. Requires the `report` feature.
    ///
    /// ```
    /// use partial_json_repair::{AzaJsonDiagnosticsMode, AzaJsonParser};
    ///
    /// let parser = AzaJsonParser { diagnostics: AzaJsonDiagnosticsMode::On, ..Default::default() };
    /// let result = parser.parse("[1,]").unwrap();
    /// let report = result.diagnostics.expect("requested above");
    /// assert!(!report.repairs.is_empty());
    /// ```
    #[cfg(feature = "report")]
    pub const On: Self = Self(Some(&Reporter {
        audit: false,
        clean: crate::report::clean_diagnostics,
        recovered: super::recovered,
        #[cfg(all(feature = "report", feature = "schema"))]
        add_repair: crate::report::add_repair,
    }));

    /// Also audit skipped and unselected content.
    #[cfg(feature = "report")]
    pub const All: Self = Self(Some(&Reporter {
        audit: true,
        clean: crate::report::clean_diagnostics,
        recovered: super::recovered,
        #[cfg(all(feature = "report", feature = "schema"))]
        add_repair: crate::report::add_repair,
    }));

    /// Whether a report is built at all.
    #[must_use]
    pub const fn reporting(self) -> bool {
        self.0.is_some()
    }

    /// Whether skipped content contributes to the requested report.
    /// Ordinary reports describe returned data; `All` also accounts for damage in content the
    /// caller excluded, which must not otherwise lower the returned data's confidence.
    #[must_use]
    pub const fn audits(self) -> bool {
        match self.0 {
            Some(reporter) => reporter.audit,
            None => false,
        }
    }

    /// The report of what recovery logged; `None` when none was asked for.
    pub(in crate::parse) fn recovered<'a>(
        self,
        options: &crate::AzaJsonParser,
        whole: super::super::whole::WholeText<'a>,
        log: &mut crate::yy::recover::Log,
        later: &crate::yy::roots::Later,
    ) -> Option<Box<AzaJsonDiagnostics<'a>>> {
        self.0
            .map(|reporter| Box::new((reporter.recovered)(options, whole, log, later)))
    }

    /// Adds `kind` to `report` and rescores it; a report exists only under a reporting mode.
    #[cfg(all(feature = "report", feature = "schema"))]
    pub(crate) fn add_repair(self, report: &mut AzaJsonDiagnostics<'_>, kind: AzaJsonRepairKind) {
        if let Some(reporter) = self.0 {
            (reporter.add_repair)(report, kind);
        }
    }

    pub(crate) fn empty<'a>(self) -> Option<Box<AzaJsonDiagnostics<'a>>> {
        self.0.map(|reporter| Box::new((reporter.clean)()))
    }
}

impl PartialEq for AzaJsonDiagnosticsMode {
    fn eq(&self, other: &Self) -> bool {
        // Private construction makes these the complete identity; function addresses need not be
        // stable or unique after compiler merging.
        self.reporting() == other.reporting() && self.audits() == other.audits()
    }
}

impl Eq for AzaJsonDiagnosticsMode {}

impl fmt::Debug for AzaJsonDiagnosticsMode {
    fn fmt(&self, formatter: &mut fmt::Formatter<'_>) -> fmt::Result {
        formatter.write_str(if self.audits() {
            "All"
        } else if self.reporting() {
            "On"
        } else {
            "Off"
        })
    }
}
