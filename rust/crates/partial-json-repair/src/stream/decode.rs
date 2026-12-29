//! Consume one unfinished encoded field without retaining a second owned view of its result.

use super::ValueStream;
use crate::options::DEFAULTS;
use crate::{AzaJsonAsChunk, AzaJsonRecovery};
use alloc::borrow::Cow;
use alloc::boxed::Box;

pub(crate) fn decode_unfinished(input: impl AzaJsonAsChunk) -> crate::normalize_types::JsonReading {
    // This one-shot recovery never projects schemas or exposes its parser; immutable defaults
    // need no owned configuration or schema-cache destructor on the decoding path.
    let mut stream = ValueStream::reading(Cow::Borrowed(&DEFAULTS));
    // A delivered root already owns its data; a snapshot would copy it solely to escape the view.
    let first = super::values::Drain::feed(&mut stream, input).next();
    if let Some(first) = first {
        return first
            .map(|success| {
                Some(AzaJsonRecovery {
                    value: success.value,
                    completion: success.completion.unwrap_or_default(),
                })
            })
            .map_err(|failed| Box::new(failed.failure));
    }
    let recovered = stream
        .open_reading()
        .map(|(value, completion)| AzaJsonRecovery { value, completion });
    match stream.standing().cloned() {
        Some(failure) => Err(Box::new(failure.with_recovered(recovered))),
        None => Ok(recovered),
    }
}
