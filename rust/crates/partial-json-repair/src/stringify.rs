//! Encodes a recovered value back to JSON text, or says exactly which value has no spelling.
//!
//! `serde_json` cannot do this job for these values, and neither can [`crate::canonical`]. An exact
//! number must emit the digits the source wrote, unquoted and unrounded; a [`AzaJsonString`] holding an
//! unpaired surrogate has no `&str` to hand a serialiser. The canonical writer knows both, but it
//! writes the CONFORMANCE spelling — `#undef`, `#exact:`, `#np{` — which is a comparison alphabet
//! rather than JSON, and a caller who shipped it would be shipping text nothing can parse.
//!
//! So this is the third writer over the same value, and it shares the only parts that must not
//! drift: string escaping and the double's spelling both come from [`crate::canonical`]. What
//! differs is the whole point of it — a value JSON cannot spell is REFUSED here, where the canonical
//! form marks it and the parser keeps it.

use alloc::string::String;
use alloc::vec::Vec;
use core::fmt::{self, Write};
use core::num::NonZeroUsize;

use crate::canonical::{write_f64_to, write_str_to, write_units_to};
use crate::options::TEXT_CAP;
use crate::outcome::AzaJsonNonJsonKind;
use crate::report::{AzaJsonPathStep, AzaJsonSourcePath};
use crate::value::{AzaJson, AzaJsonNumber, AzaJsonString, Event};

/// Why no complete JSON text was produced.
///
/// Cycles, accessors and proxy traps are not reachable from a [`AzaJson`]: the
/// tree is an owned enum with no getters, no user code runs during the walk, and a tree built out of
/// owned nodes cannot contain itself.
///
/// Separate from [`crate::AzaJsonParseFailure`]: encoding can exhaust output, but cannot fail a scan.
#[derive(Clone, Debug, PartialEq)]
pub enum AzaJsonEncodingFailure<'a> {
    /// A value JSON cannot represent.
    NonJsonValue {
        /// Which unspellable value.
        value_kind: AzaJsonNonJsonKind,
        /// Where it sits in the value; empty for the root.
        path: AzaJsonSourcePath<'a>,
    },
    /// Writing stopped before exceeding the output bound. Partial text is not valid output.
    LimitReached {
        /// The maximum number of UTF-16 code units in the encoded JSON text.
        limit: usize,
    },
    /// The caller's writer returned an error (`stringify_to`). Partial text is not valid output.
    WriteFailed,
}

/// A part JSON cannot spell that [`stringify`] wrote as `null`, keeping its key or index.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct AzaJsonEncodingIssue<'a> {
    /// Which unspellable value.
    pub value_kind: AzaJsonNonJsonKind,
    /// Where it sits in the value; empty for the root.
    pub path: AzaJsonSourcePath<'a>,
}

/// Encoded JSON text and every part written as `null` because JSON cannot spell it.
///
/// One bad field never costs the caller the whole document (root `AGENTS.md` "Serve callers"), and
/// `replaced` keeps the text from reading exactly like the caller's value when it is not.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct AzaJsonStringified<'a> {
    /// The JSON text.
    pub text: String,
    /// Parts written as `null`, in output order; empty when none were.
    pub replaced: Vec<AzaJsonEncodingIssue<'a>>,
}

/// Output limits for JSON encoding, independent of parser configuration.
#[derive(Clone, Copy, Debug)]
pub struct AzaJsonStringifyOptions {
    /// Maximum encoded UTF-16 code units, including quotes, escapes and punctuation. Defaults to the
    /// shared text cap, so only output no JavaScript string could hold fails.
    pub max_output: NonZeroUsize,
    /// Refuse at the first part JSON cannot spell instead of writing `null` and listing it, for a
    /// caller whose next step must not see a changed value.
    pub fail_fast: bool,
}

impl Default for AzaJsonStringifyOptions {
    fn default() -> Self {
        Self {
            max_output: TEXT_CAP,
            fail_fast: false,
        }
    }
}

impl AzaJsonStringifyOptions {
    /// Encodes with this output bound; no oversized intermediate JSON string is built.
    ///
    /// # Errors
    /// Returns [`AzaJsonEncodingFailure`] for an exhausted output bound, or under `fail_fast` for a
    /// non-JSON value.
    pub fn stringify<'a>(
        &self,
        value: AzaJson<'a>,
    ) -> Result<AzaJsonStringified<'a>, AzaJsonEncodingFailure<'a>> {
        let mut text = String::new();
        let replaced = self.stringify_to(value, &mut text)?;
        Ok(AzaJsonStringified { text, replaced })
    }

    /// Encodes into `sink` piece by piece, so a large value never exists as one `String`, and answers
    /// the parts written as `null`. On failure `sink` holds a prefix that is not valid JSON.
    ///
    /// # Errors
    /// As [`Self::stringify`], plus [`AzaJsonEncodingFailure::WriteFailed`] when `sink` fails.
    pub fn stringify_to<'a, W: Write>(
        &self,
        value: AzaJson<'a>,
        sink: W,
    ) -> Result<Vec<AzaJsonEncodingIssue<'a>>, AzaJsonEncodingFailure<'a>> {
        let mut out = Output {
            sink,
            remaining: self.max_output.get(),
            limit: self.max_output.get(),
            sink_failed: false,
        };
        let mut replaced = Vec::new();
        write_value(
            value,
            &mut out,
            &mut Vec::new(),
            self.fail_fast,
            &mut replaced,
        )?;
        Ok(replaced)
    }
}

/// Every append checks the remaining units before allocation, including escaped string pieces.
struct Output<W> {
    sink: W,
    remaining: usize,
    limit: usize,
    /// Set when `sink` itself failed, so the failure is not mistaken for the output bound.
    sink_failed: bool,
}

impl<W: Write> Write for Output<W> {
    fn write_str(&mut self, text: &str) -> fmt::Result {
        let mut remaining = self.remaining;
        for c in text.chars() {
            remaining = remaining.checked_sub(c.len_utf16()).ok_or(fmt::Error)?;
        }
        if self.sink.write_str(text).is_err() {
            self.sink_failed = true;
            return Err(fmt::Error);
        }
        self.remaining = remaining;
        Ok(())
    }
}

impl<W: Write> Output<W> {
    fn failure(&self) -> AzaJsonEncodingFailure<'static> {
        if self.sink_failed {
            return AzaJsonEncodingFailure::WriteFailed;
        }
        AzaJsonEncodingFailure::LimitReached { limit: self.limit }
    }

    fn append(&mut self, text: &str) -> Result<(), AzaJsonEncodingFailure<'static>> {
        self.write_str(text).map_err(|_| self.failure())
    }

    fn character(&mut self, c: char) -> Result<(), AzaJsonEncodingFailure<'static>> {
        self.write_char(c).map_err(|_| self.failure())
    }

    fn string(&mut self, text: &AzaJsonString<'_>) -> Result<(), AzaJsonEncodingFailure<'static>> {
        match text {
            AzaJsonString::Text(t) => write_str_to(t, self),
            AzaJsonString::Wtf8(_) => write_units_to(text.code_units(), self),
        }
        .map_err(|_| self.failure())
    }
}

/// Encodes a recovered value as JSON text. A part JSON cannot spell (`undefined`, `NaN` or an
/// infinity) is written as `null` and listed in [`AzaJsonStringified::replaced`].
///
/// # Errors
///
/// [`AzaJsonEncodingFailure`] when the default output bound is exhausted. Use
/// [`AzaJsonStringifyOptions::stringify`] to set a different bound or `fail_fast`.
pub fn stringify<'a>(
    value: AzaJson<'a>,
) -> Result<AzaJsonStringified<'a>, AzaJsonEncodingFailure<'a>> {
    AzaJsonStringifyOptions::default().stringify(value)
}

/// [`stringify`] into a writer, under the default output bound.
///
/// # Errors
/// As [`AzaJsonStringifyOptions::stringify_to`].
pub fn stringify_to<'a, W: Write>(
    value: AzaJson<'a>,
    sink: W,
) -> Result<Vec<AzaJsonEncodingIssue<'a>>, AzaJsonEncodingFailure<'a>> {
    AzaJsonStringifyOptions::default().stringify_to(value, sink)
}

/// Appends one value through [`AzaJson::events`], so no depth reaches the call stack. The path
/// tracks the value being written so a refusal can say where it sits: each item or member replaces
/// its predecessor's step, and a non-empty container's end drops its last one.
fn write_value<'a, W: Write>(
    value: AzaJson<'a>,
    out: &mut Output<W>,
    path: &mut AzaJsonSourcePath<'a>,
    fail_fast: bool,
    replaced: &mut Vec<AzaJsonEncodingIssue<'a>>,
) -> Result<(), AzaJsonEncodingFailure<'a>> {
    for event in value.events() {
        let refused = match event {
            Event::Value(AzaJson::Null) => {
                out.append("null")?;
                None
            }
            Event::Value(AzaJson::Bool(b)) => {
                out.append(if b { "true" } else { "false" })?;
                None
            }
            Event::Value(AzaJson::Undefined) => Some(AzaJsonNonJsonKind::Undefined),
            Event::Value(AzaJson::Number(AzaJsonNumber::Exact(text))) => {
                out.append(&text)?;
                None
            }
            Event::Value(AzaJson::Number(AzaJsonNumber::Double(n))) if n.is_nan() => {
                Some(AzaJsonNonJsonKind::Nan)
            }
            Event::Value(AzaJson::Number(AzaJsonNumber::Double(n))) if n.is_infinite() => {
                Some(AzaJsonNonJsonKind::Infinity)
            }
            // `-0` has no JSON spelling that survives a round trip, and every conformant encoder
            // writes `0`. Not refused: the sign is a distinction JSON never carried, so nothing the
            // format could hold is lost.
            Event::Value(AzaJson::Number(AzaJsonNumber::Double(n))) => {
                write_f64_to(n, out).map_err(|_| out.failure())?;
                None
            }
            Event::Value(AzaJson::String(s)) => {
                out.string(&s)?;
                None
            }
            Event::Value(AzaJson::Array(_)) => {
                out.character('[')?;
                None
            }
            Event::Value(AzaJson::Object(_)) => {
                out.character('{')?;
                None
            }
            Event::Item(at) => {
                if at > 0 {
                    out.character(',')?;
                    path.pop();
                }
                path.push(AzaJsonPathStep::Index(at));
                None
            }
            Event::Key(at, key) => {
                if at > 0 {
                    out.character(',')?;
                    path.pop();
                }
                out.string(&key)?;
                out.character(':')?;
                path.push(AzaJsonPathStep::Key(key.clone()));
                None
            }
            Event::End(container) => {
                let (close, empty) = match container {
                    AzaJson::Array(items) => (']', items.is_empty()),
                    AzaJson::Object(object) => ('}', object.is_empty()),
                    _ => ('}', true),
                };
                if !empty {
                    path.pop();
                }
                out.character(close)?;
                None
            }
        };
        if let Some(value_kind) = refused {
            // Cloned here, the only moment the path names this value.
            let path = path.clone();
            if fail_fast {
                return Err(AzaJsonEncodingFailure::NonJsonValue { value_kind, path });
            }
            out.append("null")?;
            replaced.push(AzaJsonEncodingIssue { value_kind, path });
        }
    }
    Ok(())
}
