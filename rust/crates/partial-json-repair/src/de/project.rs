//! Typed projection keeps schema metadata and checked host-string conversion together.

use super::{AzaJsonConverted, AzaJsonTypedFailure, convert_source};
use serde::de;

impl crate::AzaJsonParser {
    /// Recovers one value, reads it against `T`'s schema and converts it into `T`.
    ///
    /// The outcome is [`crate::AzaJsonParser::project_with`]'s against [`crate::schema_of`]`::<T>`,
    /// so departures are in the report when one is requested and never change the value; the
    /// conversion then runs as in [`crate::AzaJsonParser::parse_typed`]. The parser keeps the
    /// schema's reading, as `project_with` does. `value.value` is the application value;
    /// `value.replaced` identifies every surrogate replaced in host strings, even without reports.
    ///
    /// # Errors
    /// [`AzaJsonTypedFailure`], keeping the recovered value on every arm that has one.
    pub fn project<'a, T: de::DeserializeOwned + crate::AzaJsonRecover>(
        &self,
        input: impl Into<crate::AzaJsonInput<'a>>,
    ) -> Result<crate::AzaJsonSuccess<'a, AzaJsonConverted<'static, T>>, AzaJsonTypedFailure<'a>>
    {
        let schema = crate::schema_of::<T>();
        let mut success = self
            .project_with(schema.root(), input)
            .map_err(AzaJsonTypedFailure::Recovery)?;
        if let Some(cut) = success.completion.as_mut().and_then(|read| read.cut.take()) {
            return Err(AzaJsonTypedFailure::Cut {
                recovered: success.value,
                cut,
            });
        }
        // Reuse checked conversion: strict mode refuses, ordinary mode lists replacements, and
        // key collisions keep the source value rather than silently merging members.
        match convert_source(success.value.root(), None, None, !self.fail_fast) {
            Ok(value) => Ok(crate::AzaJsonSuccess {
                value,
                completion: success.completion,
                span: success.span,
                more: success.more,
                diagnostics: success.diagnostics,
            }),
            Err(failure) => Err(AzaJsonTypedFailure::Conversion {
                failure,
                recovered: success.value,
            }),
        }
    }
}
