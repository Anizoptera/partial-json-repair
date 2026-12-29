//! A borrowed result must be inspected before recycling its backing storage.
use super::{Checked, Out, Value, black_box, rate, verdict};
use simd_json::{Buffers, prelude::*, tape::Tape};

fn row(
    out: &mut Out<'_>,
    job: &str,
    bytes: &[u8],
    name: &str,
    want: &Value,
    // Checked (`true`): the answer as a value, or simd-json's error. Unchecked (the timed call):
    // `None` on success, so the result is built without paying to serialize it.
    mut read: impl FnMut(&[u8], bool) -> Result<Option<Value>, String>,
) {
    let checked = |answer: Result<Option<Value>, String>| -> Checked {
        answer
            .map(|value| value.expect("a checked read returns its answer"))
            .map_err(Some)
    };
    // Both checks use the measured API. The second catches stale state after reuse, and keeps
    // its own cause: a recycled buffer that breaks the call reads "call failed", one that changes
    // the answer reads "answer differs".
    let first = checked(read(bytes, true));
    let measured = rate(bytes.len(), verdict(want, first), || {
        read(black_box(bytes), false)
    })
    .and_then(|r| verdict(want, checked(read(bytes, true))).map(|()| r));
    out(job, name, measured, None);
}

pub(super) fn measure(out: &mut Out<'_>, job: &str, bytes: &[u8], want: &Value) {
    // The answer as a value, decoded from simd-json's own encoding, only when checked.
    let answer = |check: bool, encode: &dyn Fn() -> String| -> Result<Option<Value>, String> {
        if !check {
            return Ok(None);
        }
        serde_json::from_str::<Value>(&encode())
            .map(Some)
            .map_err(|e| e.to_string())
    };
    let mut buffers = Buffers::default();
    row(out, job, bytes, "simd-json reused", want, |input, check| {
        simd_json::to_borrowed_value_with_buffers(&mut input.to_vec(), &mut buffers)
            .map_err(|e| e.to_string())
            .and_then(|tree| answer(check, &|| tree.encode()))
    });
    row(out, job, bytes, "simd-json tape", want, |input, check| {
        simd_json::to_tape_with_buffers(&mut input.to_vec(), &mut buffers)
            .map_err(|e| e.to_string())
            .and_then(|tape| answer(check, &|| tape.as_value().encode()))
    });
    // In-place unescaping requires a fresh copy even when the allocation survives.
    let mut padded = Vec::new();
    let mut storage = None;
    row(
        out,
        job,
        bytes,
        "simd-json tape padded",
        want,
        |input, check| {
            padded.clear();
            padded.extend_from_slice(input);
            padded.resize(input.len() + simd_json::INPUT_PADDING, 0);
            let mut tape = storage.take().unwrap_or_else(Tape::null).reset();
            let read =
                simd_json::fill_tape_padded(&mut padded, input.len(), &mut buffers, &mut tape)
                    .map_err(|e| e.to_string())
                    .and_then(|()| answer(check, &|| tape.as_value().encode()));
            storage = Some(tape.reset());
            read
        },
    );
}
