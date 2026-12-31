//! `Display` and `core::error::Error` for every failure type, so `?` carries them into
//! `anyhow`/`thiserror` callers. Each message names the cause, the position when known, and the
//! next step: the setting that accepts the input, or the bound to raise. The typed fields stay the
//! interface; these strings are for people and logs only.

use crate::outcome::{AzaJsonFailed, AzaJsonParseFailure, AzaJsonResource};
use crate::selector::AzaJsonSelectorFailure;
use crate::stringify::AzaJsonEncodingFailure;
use crate::{AzaJsonStreamFailure, AzaJsonViewFailure};
use core::fmt;

/// The setting a caller raises for each bound.
const fn setting(resource: AzaJsonResource) -> &'static str {
    match resource {
        AzaJsonResource::Errors => "max_errors",
        AzaJsonResource::Buffer => "max_buffer",
        AzaJsonResource::Depth => "max_depth",
        AzaJsonResource::Scalar => "max_scalar",
        AzaJsonResource::Retained => "max_retained",
    }
}

impl<T> fmt::Display for AzaJsonParseFailure<'_, T> {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        match self {
            Self::NoJsonFound => f.write_str("no JSON value found in the input"),
            Self::NoMatch { required_keys, .. } => write!(
                f,
                "no root object has all {} required keys; loosen the root filter",
                required_keys.len()
            ),
            Self::StreamClosed => {
                f.write_str("the stream already ended with a failure; create a new stream parser")
            }
            Self::InvalidOptions { field, reason } => write!(
                f,
                "option `{}` is unusable: {}",
                field.as_str(),
                reason.as_str()
            ),
            Self::NonScalarSelection { path } => write!(
                f,
                "fragment delivery selected a container at {path:?}; select scalar paths only"
            ),
            Self::PolicyRefused { issue, .. } => {
                write!(
                    f,
                    "refused {} at line {}, column {}",
                    issue.kind.as_str(),
                    issue.line,
                    issue.column
                )?;
                // The refused text itself, so a logged message shows what was refused without the
                // source at hand. Left out when the context holds a lone surrogate, which no `str` prints.
                if let Some(near) = issue.context.as_str() {
                    write!(f, " near {near:?}")?;
                }
                match issue.refused {
                    Some(kind) => write!(
                        f,
                        "; switch on `{}` in `recover` to accept it",
                        kind.as_str()
                    ),
                    None => f.write_str("; a more lenient preset accepts it"),
                }
            }
            Self::LimitReached {
                resource,
                limit,
                at,
                ..
            } => {
                write!(f, "{} limit {limit} reached", resource.as_str())?;
                if let Some(at) = at {
                    write!(f, " at offset {}", at.offset)?;
                }
                write!(f, "; raise `{}` to read further", setting(*resource))
            }
        }
    }
}

impl<T: fmt::Debug> core::error::Error for AzaJsonParseFailure<'_, T> {}

impl<F: fmt::Display> fmt::Display for AzaJsonFailed<'_, F> {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        self.failure.fmt(f)
    }
}

// No `source()`: the failure is this error's own message, and requiring `F: 'static` to return it would
// shut out every failure that borrows its input, the common case.
impl<F: core::error::Error> core::error::Error for AzaJsonFailed<'_, F> {}

impl<E: fmt::Display> fmt::Display for AzaJsonStreamFailure<'_, E> {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        match self {
            Self::Parse(failure) => failure.fmt(f),
            Self::SourceFailed { cause, .. } => {
                write!(
                    f,
                    "the source failed: {cause}; its unfinished root is kept as recovery"
                )
            }
        }
    }
}

impl<E: core::error::Error + 'static> core::error::Error for AzaJsonStreamFailure<'_, E> {
    fn source(&self) -> Option<&(dyn core::error::Error + 'static)> {
        match self {
            Self::Parse(_) => None,
            Self::SourceFailed { cause, .. } => Some(cause),
        }
    }
}

impl<T> fmt::Display for AzaJsonViewFailure<'_, T> {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        self.failure.fmt(f)
    }
}

impl<T: fmt::Debug> core::error::Error for AzaJsonViewFailure<'_, T> {}

impl fmt::Display for AzaJsonEncodingFailure<'_> {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        match self {
            Self::NonJsonValue { value_kind, path } => write!(
                f,
                "{} at {path:?} has no JSON spelling; replace it before stringifying",
                value_kind.as_str()
            ),
            Self::LimitReached { limit } => {
                write!(
                    f,
                    "output limit of {limit} UTF-16 units reached; raise the stringify limit"
                )
            }
            Self::WriteFailed => {
                f.write_str("the output writer failed; the text written so far is not valid JSON")
            }
        }
    }
}

impl core::error::Error for AzaJsonEncodingFailure<'_> {}

impl fmt::Display for AzaJsonSelectorFailure {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        write!(
            f,
            "option `{}` is unusable: {}",
            self.field.as_str(),
            self.reason.as_str()
        )
    }
}

impl core::error::Error for AzaJsonSelectorFailure {}
