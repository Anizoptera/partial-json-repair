//! Own the source buffer separately from Serde conversion so read failures can retain it.

use alloc::vec::Vec;
use serde::de;

use super::{AzaJsonTypedFailure, from_slice};

/// `serde_json::from_reader`'s name for [`super::parse_typed`]: reads the whole source, then decodes it.
///
/// # Errors
/// [`AzaJsonTypedFailure::Io`] when reading fails; otherwise as [`super::parse_typed`], with the recovered
/// value owned because the read buffer does not outlive the call.
pub fn from_reader<T: de::DeserializeOwned>(
    mut reader: impl std::io::Read,
) -> Result<T, AzaJsonTypedFailure<'static>> {
    let mut bytes = Vec::new();
    if let Err(cause) = reader.read_to_end(&mut bytes) {
        // A read error cannot become a typed success. Recover only bytes already received,
        // using the same tail completion and reports as fallible chunk sources.
        let mut stream = crate::AzaJsonStreamParser::new(crate::AzaJsonParser::default());
        let first = stream.feed(bytes.as_slice()).next();
        let (recovered, diagnostics) = match first {
            Some(item) => crate::stream::recover_source_tail(core::iter::once(item)),
            None => crate::stream::recover_source_tail(stream.end()),
        };
        return Err(AzaJsonTypedFailure::Io {
            cause,
            recovered,
            diagnostics,
        });
    }
    from_slice(&bytes).map_err(AzaJsonTypedFailure::into_owned)
}
