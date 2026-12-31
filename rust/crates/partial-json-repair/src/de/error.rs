//! Conversion failures keep their path separate from recovery failures and source ownership.

use alloc::boxed::Box;
use alloc::string::{String, ToString};
use alloc::vec::Vec;
use core::fmt;
use serde::de;

use crate::report::{AzaJsonPathStep, AzaJsonSourcePath};

/// Why a recovered value did not fit the application type asked for.
///
/// Deliberately NOT a member of [`crate::AzaJsonParseFailure`]: `docs/API.md` rules the two kept apart,
/// because recovery succeeding and the result failing a type check are different events — the first
/// is damage in the document, the second is a disagreement between the document and the program, and
/// only the second is fixed by editing the program.
#[derive(Clone, Debug, PartialEq)]
pub struct AzaJsonConversionFailure<'a> {
    /// What Serde, or this module, objected to.
    pub message: String,
    /// Where in the value it sits, outermost step first. Empty when the whole value is the problem.
    ///
    /// Serde carries no path of its own, so `missing field` on a twenty-field struct would name the
    /// field and never the record that lacked it. The path is assembled as the failure unwinds, at
    /// the two places that know a step: an array element and an object member.
    pub path: AzaJsonSourcePath<'a>,
}

/// The same while the conversion unwinds: each value comes back beside room for it, and one word is
/// room enough.
#[derive(Debug)]
pub(super) struct Unfit<'a>(pub(super) Box<AzaJsonConversionFailure<'a>>);

impl<'a> Unfit<'a> {
    /// Records the step that contained the failure. Called while unwinding, so the outermost frame
    /// prepends last and the finished path reads from the root down.
    pub(super) fn under(mut self, step: AzaJsonPathStep<'a>) -> Self {
        self.0.path.insert(0, step);
        self
    }

    /// See [`AzaJsonConversionFailure::refuse`].
    pub(super) fn refuse(message: String) -> Self {
        Self(Box::new(AzaJsonConversionFailure::refuse(message)))
    }

    /// As the caller gets it.
    pub(super) fn told(self) -> AzaJsonConversionFailure<'a> {
        *self.0
    }
}

/// The type refused the value, or the reader of clean input did: the recovering route says why.
#[derive(Debug)]
pub(super) struct Refused;

impl fmt::Display for Refused {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        f.write_str("refused")
    }
}

impl de::StdError for Refused {}

impl de::Error for Refused {
    fn custom<M: fmt::Display>(_: M) -> Self {
        Self
    }
}

impl fmt::Display for Unfit<'_> {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        self.0.fmt(f)
    }
}

impl de::StdError for Unfit<'_> {}

impl de::Error for Unfit<'_> {
    #[cold]
    fn custom<T: fmt::Display>(msg: T) -> Self {
        Self::refuse(msg.to_string())
    }

    #[cold]
    fn duplicate_field(field: &'static str) -> Self {
        Self::refuse(alloc::format!("{DUPLICATE_FIELD}{field}`"))
    }
}

impl<'a> AzaJsonConversionFailure<'a> {
    /// A refusal this module raises itself, at whatever depth the walk had reached.
    pub(super) fn refuse(message: String) -> Self {
        Self {
            message,
            path: Vec::new(),
        }
    }
}

impl fmt::Display for AzaJsonConversionFailure<'_> {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        f.write_str(&self.message)?;
        if !self.path.is_empty() {
            // The canonical spelling, so a path printed here and one printed in a repair report name
            // the same place the same way.
            let mut path = String::new();
            write_path(&self.path, &mut path);
            write!(f, " at {path}")?;
        }
        Ok(())
    }
}

/// A path as the JSON array a report spells it: keys as string literals, indexes as numbers.
pub(super) fn write_path(path: &[AzaJsonPathStep<'_>], out: &mut String) {
    out.push('[');
    for (at, step) in path.iter().enumerate() {
        if at > 0 {
            out.push(',');
        }
        match step {
            AzaJsonPathStep::Key(key) => key.write_json(out),
            AzaJsonPathStep::Index(index) => out.push_str(&index.to_string()),
        }
    }
    out.push(']');
}

impl de::StdError for AzaJsonConversionFailure<'_> {}

/// How a refused repeated field begins (serde's wording): the typed decode redoes the conversion
/// with one member per key on exactly this refusal (`de::decode`).
pub(crate) const DUPLICATE_FIELD: &str = "duplicate field `";

impl de::Error for AzaJsonConversionFailure<'_> {
    fn custom<T: fmt::Display>(msg: T) -> Self {
        Self::refuse(msg.to_string())
    }

    fn duplicate_field(field: &'static str) -> Self {
        Self::refuse(alloc::format!("{DUPLICATE_FIELD}{field}`"))
    }
}

impl AzaJsonConversionFailure<'_> {
    /// Detaches the path from the value it names, so the failure can outlive that value.
    #[must_use]
    pub fn into_owned(self) -> AzaJsonConversionFailure<'static> {
        AzaJsonConversionFailure {
            message: self.message,
            path: self
                .path
                .into_iter()
                .map(AzaJsonPathStep::into_owned)
                .collect(),
        }
    }
}
