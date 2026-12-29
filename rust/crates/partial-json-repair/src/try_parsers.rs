//! Caller parsers tried in order, for formats this crate does not read (YAML, TOML, a house
//! dialect) placed before or after it.
//!
//! TypeScript's version also guards against callbacks that return a Promise or throw from the
//! acceptance check; Rust's types rule both out, so only exhaustion remains as a failure.

use alloc::vec::Vec;

/// A caller parser for [`try_parsers`]: an error or a rejected value moves on to the next one.
pub type AzaJsonCustomParser<'p, T, E> = &'p dyn Fn(&str) -> Result<T, E>;

/// Every parser failed or returned a value `accepts` rejected.
#[derive(Debug)]
pub struct AzaJsonTryParsersFailure<E> {
    /// One entry per parser, in order: its error, or `None` when it returned a rejected value.
    pub attempts: Vec<Option<E>>,
}

impl<E: core::fmt::Debug> core::fmt::Display for AzaJsonTryParsersFailure<E> {
    fn fmt(&self, f: &mut core::fmt::Formatter<'_>) -> core::fmt::Result {
        write!(
            f,
            "no parser accepted the text ({} tried); add a parser for this format or widen the acceptance check",
            self.attempts.len()
        )
    }
}

impl<E: core::fmt::Debug> core::error::Error for AzaJsonTryParsersFailure<E> {}

/// Returns the first value a parser produces that `accepts` approves, unchanged.
///
/// A parser's error, or a value `accepts` rejects, moves on to the next parser; both are kept in
/// the failure so the caller can say why nothing matched.
pub fn try_parsers<T, E>(
    text: &str,
    parsers: &[AzaJsonCustomParser<'_, T, E>],
    accepts: impl Fn(&T) -> bool,
) -> Result<T, AzaJsonTryParsersFailure<E>> {
    let mut attempts = Vec::with_capacity(parsers.len());
    for parser in parsers {
        match parser(text) {
            Ok(value) if accepts(&value) => return Ok(value),
            Ok(_) => attempts.push(None),
            Err(error) => attempts.push(Some(error)),
        }
    }
    Err(AzaJsonTryParsersFailure { attempts })
}

#[cfg(test)]
mod tests {
    use super::*;
    use alloc::string::String;

    #[test]
    fn first_accepted_value_wins_and_failures_are_kept() {
        let fails = |_: &str| -> Result<i32, String> { Err(String::from("no")) };
        let small = |_: &str| -> Result<i32, String> { Ok(1) };
        let big = |_: &str| -> Result<i32, String> { Ok(10) };
        let parsers: [AzaJsonCustomParser<'_, i32, String>; 3] = [&fails, &small, &big];
        assert_eq!(try_parsers("x", &parsers, |v| *v > 5).ok(), Some(10));
        let failure = try_parsers("x", &parsers, |v| *v > 50).err();
        assert_eq!(
            failure.map(|f| f.attempts),
            Some(alloc::vec![Some(String::from("no")), None, None])
        );
    }
}
