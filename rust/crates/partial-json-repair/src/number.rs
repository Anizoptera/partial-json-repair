//! One number token: where it ends, and what JSON spelling it should have had.
//!
//! A token's extent and its meaning are functions of the bytes alone. Whether a spelling is a repair
//! or a refusal is the caller's policy.
//!
//! **The token grammar is deliberately greedier than JSON's.** It consumes every digit, point and
//! exponent character in a row, so `1.2.3` and `01` arrive here WHOLE rather than as a valid prefix
//! and a mystery tail. A reader that stopped at the first character JSON forbids would return `1`
//! for `1.2.3` — a value the source never wrote — and leave `.2.3` to become an invented member.

use alloc::borrow::Cow;
use alloc::string::String;

mod radix;
// Unsafe: digits, their length and what was read of them share three words.
#[allow(unsafe_code)]
mod read;
mod scaled;
use radix::to_decimal;
pub use read::AzaJsonDigits;
pub(crate) use read::{Holds, NumberRead};
pub(crate) use scaled::{Scaled, by_one_step};

use crate::chars::{digit_value, unit};
use crate::report::AzaJsonSwitchableRepair;
use crate::value::AzaJsonNumber;

/// `0123` and 123 cannot both be produced, so with `leading-zero-number` switched off the token
/// keeps its text, reported `invalid-number` (`src/AGENTS.md`: the one numeric exception to "off
/// still recognises"; refusing the whole call instead lost the recovered value). The one
/// verdict every reader applies to a token's `kinds`; `true`
/// means the caller drops the value and keeps the text.
pub(crate) fn leading_zero_as_text(
    kinds: &mut [Option<AzaJsonSwitchableRepair>; 3],
    recover: crate::AzaJsonRecoverSwitches,
) -> bool {
    let text = kinds[2] == Some(AzaJsonSwitchableRepair::LeadingZeroNumber)
        && !recover.allows(AzaJsonSwitchableRepair::LeadingZeroNumber);
    if text {
        kinds[2] = Some(AzaJsonSwitchableRepair::InvalidNumber);
    }
    text
}

/// Where the number token starting at `start` ends, in the input's own units, `end` of them.
/// `start` names a digit, sign or decimal point.
pub(crate) fn token_end(end: usize, start: usize, code_unit: impl Fn(usize) -> u32) -> usize {
    let mut at = start;
    if matches!(code_unit(at), unit::MINUS | unit::PLUS) {
        at += 1;
    }
    let digits = at;
    // A radix prefix is decided before anything is consumed, and only counts when a digit OF THAT
    // RADIX follows it: `0x` alone is not a hex number, and `0b` followed by `9` is not a binary one.
    let mut radix = 10;
    if code_unit(at) == unit::ZERO {
        let prefixed = match code_unit(at + 1) | 0x20 {
            unit::LOWER_X => 16,
            unit::LOWER_B => 2,
            unit::LOWER_O => 8,
            _ => 0,
        };
        if prefixed != 0 && digit_value(code_unit(at + 2)) < prefixed {
            radix = prefixed;
            at += 2;
        }
    }
    let digit = |c: u32| digit_value(c) < radix;
    // `_` joins two digits of the token's radix, never next to a prefix, `.` or exponent marker,
    // and never inside a decimal integer part led by `0` (the JavaScript and Python rule). A `_` the
    // input ends on is part of an unfinished spelling.
    let separator = |at: usize, integer_digits: bool| {
        if at == digits || !digit(code_unit(at - 1)) {
            return false;
        }
        if radix == 10 && integer_digits && code_unit(digits) == unit::ZERO {
            return false;
        }
        at + 1 >= end || digit(code_unit(at + 1))
    };
    if radix != 10 {
        while at < end
            && (digit(code_unit(at)) || (code_unit(at) == unit::UNDERSCORE && separator(at, false)))
        {
            at += 1;
        }
        return at;
    }
    // The decimal alphabet. A sign is consumed only straight after an exponent marker, which is what
    // keeps `1-2` two tokens while `1e-2` is one.
    let mut after_exponent = false;
    // Only digits so far.
    let mut integer = true;
    while at < end {
        let c = code_unit(at);
        if (unit::ZERO..=unit::NINE).contains(&c)
            || c == unit::DOT
            || c == unit::LOWER_E
            || c == unit::UPPER_E
        {
            integer &= (unit::ZERO..=unit::NINE).contains(&c);
            at += 1;
            after_exponent = c == unit::LOWER_E || c == unit::UPPER_E;
            continue;
        }
        if after_exponent && (c == unit::MINUS || c == unit::PLUS) {
            at += 1;
            after_exponent = false;
            continue;
        }
        if c == unit::UNDERSCORE && separator(at, integer) {
            integer = false;
            at += 1;
            continue;
        }
        break;
    }
    at
}

/// Whether a token spelling the end of input cut spells no number yet: it ends on a separator in
/// any radix, outside hexadecimal on a sign or exponent marker (hex `e` and `b` are digits), or on a
/// point with no digit before it (`-.`), or on a radix prefix with no digit after it (`0x`, as the
/// radix reader judges it). A point after digits (`0.`) is a number, as it is mid-input
/// (`[1., 2]` is `[1, 2]`), so the end only marks it cut; the others are text mid-input, so at the
/// end they stay missing: a string would change the type, a number would be a reading mid-input
/// never makes.
///
/// Judged on the spelling, never on the scan window: a stream may already have released a pending
/// token's units, and reading the window then answered "finished" (`0x1_` became `1`).
#[must_use]
pub fn unfinished(spelling: &str) -> bool {
    let bytes = spelling.as_bytes();
    let digits = usize::from(matches!(bytes.first(), Some(b'-' | b'+')));
    let prefixed = bytes.get(digits) == Some(&b'0')
        && bytes
            .get(digits + 1)
            .is_some_and(|c| matches!(c | 0x20, b'x' | b'b' | b'o'));
    if prefixed && bytes.len() == digits + 2 {
        return true;
    }
    let hex = prefixed && bytes[digits + 1] | 0x20 == b'x';
    // Only a number spelling can be an unfinished number: every caller hands this any cut word,
    // and judged by its last byte alone `he`, `comple` and `-true` read as cut numbers (they end on
    // `e`), so a word the input spelled was dropped. The body after the sign and radix prefix must
    // be digits and `_` in its radix, and in decimal at most one `.` before at most one exponent
    // marker, whose sign may follow it directly.
    // A run of points the end cut (`..` of `[1, 2, ...]`) is an ellipsis still arriving, which the
    // ellipsis rule removes: it holds no value yet, so it stays missing like `-`.
    if !bytes.is_empty() && bytes.iter().all(|&c| c == b'.') {
        return true;
    }
    let body = &bytes[if prefixed { digits + 2 } else { digits }..];
    let mut point = false;
    let mut exponent = false;
    for (index, &c) in body.iter().enumerate() {
        let fits = match c {
            b'0'..=b'9' | b'_' => true,
            b'a'..=b'f' | b'A'..=b'F' if hex => true,
            _ if prefixed => false,
            b'.' if !point && !exponent => {
                point = true;
                true
            }
            b'e' | b'E' if !exponent => {
                exponent = true;
                true
            }
            b'+' | b'-' => index > 0 && matches!(body[index - 1], b'e' | b'E'),
            _ => false,
        };
        if !fits {
            return false;
        }
    }
    match bytes.last() {
        Some(b'_') => true,
        Some(b'.') => !bytes.iter().any(u8::is_ascii_digit),
        Some(b'+' | b'-' | b'e' | b'E') => !hex,
        _ => false,
    }
}

/// Only readers that need a numeric value pay for exactness. Raw-number
/// visitors consume normalized digits directly, including integers wider than a double. `None`: the
/// token is no number, and reading `1.2.3` as `1` would invent one the source never wrote.
#[cfg(any(feature = "normalize", feature = "schema"))]
pub fn read(raw: &str, exact_numbers: bool) -> Option<crate::AzaJsonDocument<'static>> {
    let (text, _) = normalized(raw)?;
    let number = crate::AzaJson::Number(exactness(&text, exact_numbers));
    Some(crate::AzaJsonDocument::from(number).into_owned())
}

type Normalized<'a> = (Cow<'a, str>, [Option<AzaJsonSwitchableRepair>; 3]);

pub(crate) fn normalized(raw: &str) -> Option<Normalized<'_>> {
    if !raw.contains('_') {
        return read_plain(raw);
    }
    // Only separators between digits reach this point.
    let plain = raw.replace('_', "");
    let (text, [sign, _, kind]) = read_plain(&plain)?;
    let digits = match text {
        Cow::Borrowed(s) if s.len() == plain.len() => plain,
        other => other.into_owned(),
    };
    Some((
        Cow::Owned(digits),
        [sign, Some(AzaJsonSwitchableRepair::NumericSeparator), kind],
    ))
}

fn read_plain(raw: &str) -> Option<Normalized<'_>> {
    let bytes = raw.as_bytes();
    let byte = |i: usize| bytes.get(i).map_or(0, |&b| u32::from(b));
    let negative = byte(0) == unit::MINUS;
    let positive = byte(0) == unit::PLUS;
    let sign = positive.then_some(AzaJsonSwitchableRepair::LeadingPlusNumber);
    let digits_at = usize::from(negative || positive);
    let radix = match (byte(digits_at), byte(digits_at + 1) | 0x20) {
        (unit::ZERO, unit::LOWER_X) => 16,
        (unit::ZERO, unit::LOWER_B) => 2,
        (unit::ZERO, unit::LOWER_O) => 8,
        _ => 0,
    };
    if radix != 0 && raw.len() > digits_at + 2 {
        // The grammar admitted only digits of this radix after the prefix, so the conversion cannot
        // meet one it does not understand.
        let mut text = String::new();
        if negative {
            text.push('-');
        }
        to_decimal(&bytes[digits_at + 2..], radix, &mut text);
        return Some((
            Cow::Owned(text),
            [
                sign,
                None,
                Some(match radix {
                    16 => AzaJsonSwitchableRepair::HexNumber,
                    8 => AzaJsonSwitchableRepair::OctalNumber,
                    _ => AzaJsonSwitchableRepair::BinaryNumber,
                }),
            ],
        ));
    }
    // Not a number at all — two decimal points, an exponent with no digits, a lone minus. The token
    // is kept as the string the source wrote, which is the only reading that loses nothing.
    if raw.parse::<f64>().is_err() {
        return None;
    }
    let text = json_spelling(raw);
    let kind = match text == raw[usize::from(positive)..] {
        true => None,
        false if byte(digits_at) == unit::DOT => Some(AzaJsonSwitchableRepair::LeadingDotNumber),
        // The caller decides whether policy lets the zero go; off keeps the token's text.
        false if byte(digits_at) == unit::ZERO && digit_value(byte(digits_at + 1)) <= 9 => {
            Some(AzaJsonSwitchableRepair::LeadingZeroNumber)
        }
        // What remains is a trailing decimal point.
        false => Some(AzaJsonSwitchableRepair::TrailingDotNumber),
    };
    Some((text, [sign, None, kind]))
}

/// The JSON spelling of a number that parses but that the grammar does not admit: leading zeros
/// dropped, a leading plus removed, a leading point given its zero, a trailing point removed.
/// Returns the input unchanged when it was already JSON, so the caller knows whether an edit is due.
fn json_spelling(raw: &str) -> Cow<'_, str> {
    let bytes = raw.as_bytes();
    let byte = |i: usize| bytes.get(i).map_or(0, |&b| u32::from(b));
    let negative = byte(0) == unit::MINUS;
    let mut start = usize::from(negative || byte(0) == unit::PLUS);
    while byte(start) == unit::ZERO && digit_value(byte(start + 1)) <= 9 {
        start += 1;
    }
    let body = &raw[start..];
    // Removing a prefix or final point leaves exact digits in place. Only a
    // displaced minus, a missing zero or a point before an exponent needs stitching.
    let (left, right) = match body.find('.') {
        Some(0) => ("0", body),
        Some(dot) if digit_value(byte(start + dot + 1)) > 9 => (&body[..dot], &body[dot + 1..]),
        _ => (body, ""),
    };
    if right.is_empty() {
        if !negative {
            return Cow::Borrowed(left);
        }
        if start == 1 {
            return Cow::Borrowed(&raw[..1 + left.len()]);
        }
    }
    let mut text = String::with_capacity(usize::from(negative) + left.len() + right.len());
    if negative {
        text.push('-');
    }
    text.push_str(left);
    text.push_str(right);
    Cow::Owned(text)
}

#[expect(
    clippy::cast_possible_truncation,
    clippy::cast_precision_loss,
    clippy::float_cmp,
    reason = "exact below 2^53, and every larger double is an integer"
)]
pub(crate) fn has_fraction(double: f64) -> bool {
    double.abs() < 9_007_199_254_740_992.0 && (double as i64) as f64 != double
}

/// [`exactness`] for a number a reader already proved JSON and kept as its text, read when a view
/// reaches it; one pass of sonic-rs's number parser serves the common spellings:
/// - an integer that fits 64 bits is a double when the double converts back to it, else exact
///   (`exactness`'s integer verdict);
/// - a plain fraction (a nonzero digit after the `.`, no exponent)
///   denotes no integer, so it is the double it parses to unless that is zero (the parser never
///   returns an infinite one); `12345678901234567890.0` denotes an integer, so it is not one;
/// - every other spelling (an exponent, an integer past 64 bits, a zero) goes to `exactness`.
///
/// Through `exactness` alone, a plain fraction paid core's `str::parse` plus re-scans: about half
/// of writing a float-dense tree (`lines.ts ours-write-only:file/canada`: `exactness` 31.5%, core
/// `dec2flt` about 23%). A `.` scan ahead of `exactness` instead re-read every integer
/// (`write-only:file/citm_catalog` B/A 1.077).
pub(crate) fn proven(text: &str) -> AzaJsonNumber<'_> {
    let bytes = text.as_bytes();
    if let Some(scaled) = Scaled::read(bytes, bytes.len()) {
        return scaled.reads(bytes).number(|| text);
    }
    let negative = bytes.first() == Some(&b'-');
    let mut at = usize::from(negative);
    let parsed = sonic_number::parse_number(bytes, &mut at, negative);
    proven_parsed(text, parsed, at == bytes.len())
}

/// [`proven`]'s verdict from a parse already made: `whole` says the parser consumed the token.
/// `yy::Doc::number_value` parses on its padded text and decides here.
#[inline(always)]
pub(crate) fn proven_parsed<E>(
    text: &str,
    parsed: Result<sonic_number::ParserNumber, E>,
    whole: bool,
) -> AzaJsonNumber<'_> {
    use sonic_number::ParserNumber;
    let bytes = text.as_bytes();
    let negative = bytes.first() == Some(&b'-');
    if whole {
        // A double holds the integer when it converts back to the same integer.
        #[expect(
            clippy::cast_precision_loss,
            clippy::cast_possible_truncation,
            clippy::cast_sign_loss,
            reason = "the round trip tests the loss; a saturating cast never round-trips falsely \
                      below 2^64"
        )]
        match parsed {
            Ok(ParserNumber::Unsigned(n)) if (n as f64) < 18_446_744_073_709_551_616.0 => {
                if (n as f64) as u64 == n {
                    return AzaJsonNumber::Double(if negative { -(n as f64) } else { n as f64 });
                }
                return AzaJsonNumber::Exact(text.into());
            }
            Ok(ParserNumber::Signed(n)) => {
                if (n as f64) as i64 == n {
                    return AzaJsonNumber::Double(n as f64);
                }
                return AzaJsonNumber::Exact(text.into());
            }
            // A finite double with a fraction is never one `exactness` keeps: only an integer the
            // source spelled can lose digits, and every double past 2^52 is an integer, so a
            // fraction proves the spelling denotes none. One test replaces the byte scans
            // below for most floats (they were about a fifth of `proven` on `rs-canada-second`).
            Ok(ParserNumber::Float(double)) if has_fraction(double) => {
                return AzaJsonNumber::Double(double);
            }
            Ok(ParserNumber::Float(double)) => {
                return if keeps(text, double) {
                    AzaJsonNumber::Double(double)
                } else {
                    AzaJsonNumber::Exact(text.into())
                };
            }
            _ => {}
        }
    }
    exactness(text, false)
}

/// The value a JSON-spelled token denotes, kept exact where a double would be a DIFFERENT value.
///
/// Three ways that happens, and only three: the magnitude overflows to infinity, a nonzero magnitude
/// underflows to zero, or an integer loses digits. A fraction that merely ROUNDS is ordinary
/// floating-point arithmetic and stays a double — protecting it would make every `0.1` an exact
/// string, and the guarantee is about digits the source wrote, not about binary fractions.
///
/// The integer case is decided by re-spelling rather than by counting digits: the boundary is not
/// 2^53 but whether THIS literal survives the round trip, and a digit count answers a different
/// question.
pub(crate) fn exactness(text: &str, exact_numbers: bool) -> AzaJsonNumber<'_> {
    // `exact_numbers` widens the guarantee to every number: the caller has said that ordinary
    // binary rounding is loss too, which is the one judgement `kept_double` cannot make for them.
    match kept_double(text) {
        Some(double) if !exact_numbers => AzaJsonNumber::Double(double),
        _ => AzaJsonNumber::Exact(text.into()),
    }
}

/// The double a number is read as, or `None` where it would lose what [`exactness`] protects.
pub(crate) fn kept_double(text: &str) -> Option<f64> {
    // Up to 15 digits an integer is below 2^53, so the double holds it exactly and every check
    // below would keep it a double. Reading it directly skips the general decimal parser, which
    // was a large share of node-dense input (`lines.ts`, wide objects of small integers). 16 to 19
    // digits fit a u64 (below 10^19 < 2^64), so they are read exactly too, and the double is that
    // integer exactly when converting back gives it again: the same verdict as the general route
    // below (decimal parse, `denoted_integer`, `{:.0}` formatting, two allocations), which cost
    // id-dense input 12.7% of its whole parse (`ours:file/twitter`, tweet ids of 18 digits). One
    // digit scan serves both lengths: a second scan cost float-dense input 0.7% (`floats/4096`).
    let digits = text.strip_prefix('-').unwrap_or(text);
    if (1..=19).contains(&digits.len()) && digits.bytes().all(|b| b.is_ascii_digit()) {
        let magnitude = digits
            .bytes()
            .fold(0u64, |n, b| n * 10 + u64::from(b - b'0'));
        #[expect(
            clippy::cast_precision_loss,
            reason = "exact below 10^15 < 2^53; above, the round trip below tests the loss"
        )]
        let value = magnitude as f64;
        #[expect(
            clippy::cast_possible_truncation,
            clippy::cast_sign_loss,
            reason = "value is below 1e19 < 2^64 and non-negative, so the cast is exact or rounds"
        )]
        if digits.len() > 15 && value as u64 != magnitude {
            return None;
        }
        return Some(if digits.len() == text.len() {
            value
        } else {
            -value
        });
    }
    let Ok(double) = text.parse::<f64>() else {
        return None;
    };
    keeps(text, double).then_some(double)
}

/// Whether `double`, the nearest one to `text`, loses nothing [`exactness`] protects.
pub(crate) fn keeps(text: &str, double: f64) -> bool {
    if !double.is_finite() || lost_by_its_end(text.as_bytes()) {
        return false;
    }
    if double == 0.0 {
        // Only significand digits distinguish real signed zero from underflow; exponent
        // digits cannot make a zero significand nonzero.
        let significand = text.split(['e', 'E']).next().unwrap_or(text);
        return !significand.bytes().any(|b| (b'1'..=b'9').contains(&b));
    }
    if !text.contains(['e', 'E']) {
        let unsigned = text.strip_prefix('-').unwrap_or(text);
        match unsigned.split_once('.') {
            Some((_, fraction)) if fraction.bytes().any(|b| b != b'0') => {
                return true;
            }
            Some((whole, _)) if whole.len() <= 15 => return true,
            None if unsigned.len() <= 15 => return true,
            _ => {}
        }
    }
    if let Some(scaled) = Scaled::read(text.as_bytes(), text.len()) {
        return scaled.holds();
    }
    // Only an INTEGER can be a value the double gets wrong in the sense this guarantee is about: a
    // fraction that merely rounds is ordinary binary arithmetic, and `1e308` is as much an integer
    // the source wrote as `123` is. Testing for a point or an exponent instead reported `1e308` as
    // the double 1e+308, which is a hundred-odd digits away from the ten-to-the-308 that was written.
    if let Some(kept) = keeps_integer(text, double) {
        return kept;
    }
    let Some(integer) = denoted_integer(text) else {
        return true;
    };
    // `double` is the nearest one to that integer, so the two agree exactly when the integer is
    // representable and differ otherwise — no rounding rule to restate. Compared as decimal text
    // because the integer reaches 10^308 and no primitive holds it, and `{:.0}` prints a finite
    // double's EXACT value: `1e23` prints 99999999999999991611392, never `1e23`.
    alloc::format!("{double:.0}") == integer
}

/// The integer `digits` spell, without its sign, and whether it is below zero. `None`: they spell none that fits.
#[inline(never)]
pub(crate) fn integer(digits: &str) -> Option<(u64, bool)> {
    let unsigned = digits.strip_prefix('-');
    let whole = match Scaled::read(digits.as_bytes(), digits.len()) {
        Some(scaled) => scaled.integer(),
        // The few of twenty digits that fit.
        None => unsigned.unwrap_or(digits).parse().ok(),
    };
    Some((whole?, unsigned.is_some()))
}

/// The double nearest to the number `digits` spell.
#[inline(never)]
pub(crate) fn nearest(digits: &str) -> f64 {
    let bytes = digits.as_bytes();
    if let Some(double) = Scaled::read(bytes, bytes.len()).and_then(|read| read.nearest(bytes)) {
        return double;
    }
    let negative = bytes.first() == Some(&b'-');
    let mut at = usize::from(negative);
    let whole = &bytes[at..];
    if all_digits(whole)
        && let Some(double) = nearest_to_id(digits)
    {
        return double;
    }
    #[expect(
        clippy::cast_precision_loss,
        reason = "rounds to the nearest, as is asked"
    )]
    match sonic_number::parse_number(bytes, &mut at, negative) {
        Ok(sonic_number::ParserNumber::Float(double)) if at == bytes.len() => double,
        Ok(sonic_number::ParserNumber::Unsigned(whole)) if at == bytes.len() => whole as f64,
        Ok(sonic_number::ParserNumber::Signed(whole)) if at == bytes.len() && whole != 0 => {
            whole as f64
        }
        // Beyond all doubles, or a spelling of no JSON: the slow way knows them all.
        _ => digits.parse().unwrap_or(f64::NAN),
    }
}

/// The double nearest to `id`, an integer of twenty digits and more, as ids and hashes are. `None`: it has fewer
/// digits, or none is near.
///
/// The first nineteen and how many follow tell it, but for one in thousands, which are read to the end.
#[inline(always)]
pub(crate) fn nearest_to_id(id: &str) -> Option<f64> {
    let digits = id.strip_prefix('-').unwrap_or(id).as_bytes();
    // Behind zeros in front the nineteen would tell less.
    let (first, rest) = digits
        .split_first_chunk::<16>()
        .filter(|it| it.0[0] != b'0')?;
    let (three, behind) = rest
        .split_first_chunk::<3>()
        .filter(|rest| !rest.1.is_empty())?;
    let (first, _) = partial_json_repair_kernels::leading_digits(first);
    let three = three
        .iter()
        .fold(0, |n, digit| n * 10 + u64::from(digit - b'0'));
    let scale = i32::try_from(behind.len()).ok()?;
    let negative = digits.len() != id.len();
    sonic_number::float_from_parts(first * 1000 + three, scale, negative, true, digits)
}

/// Whether `text` is an integer that its last digits alone prove to be no double.
///
/// A double from 2^53 on is a multiple of a power of two, the larger the more digits it has. The last sixteen
/// digits tell the remainder by up to 2^16, since 10^16 is a multiple of that. So of all ids and hashes with
/// twenty digits and more one in thousands is asked further, and none is read as a double first.
pub(crate) fn lost_by_its_end(text: &[u8]) -> bool {
    let digits = text.strip_prefix(b"-").unwrap_or(text);
    // A long fraction has its point near its start, so it leaves here.
    let whole = |first: &[u8; 8]| {
        partial_json_repair_kernels::digit_prefix(u64::from_le_bytes(*first)).1 == 0
    };
    let Some((_, last)) = digits
        .split_last_chunk::<16>()
        .filter(|_| digits.len() >= 20 && digits.first_chunk().is_some_and(whole))
    else {
        return false;
    };
    ends_beside_doubles(last, digits.len()) && digits[0] != b'0' && all_digits(digits)
}

/// Whether an integer of so many digits, twenty at least, that ends in `last` is no double: see [`lost_by_its_end`].
/// `false`: the other digits tell, or `last` are not all digits.
#[inline(always)]
pub(crate) fn ends_beside_doubles(last: &[u8; 16], digits: usize) -> bool {
    let (last, count) = partial_json_repair_kernels::leading_digits(last);
    // At least so many bits: 3.32 for each digit after the first.
    let bits = (digits - 1) * 332 / 100 + 1;
    let multiple = 1_u64 << (bits - 53).min(16);
    count == 16 && last % multiple != 0
}

/// Whether `text` is digits alone.
#[inline]
fn all_digits(text: &[u8]) -> bool {
    let above = |byte: u8| byte.wrapping_sub(b'0');
    // The last block laps over the one before: a rest looked at byte by byte took longer than all blocks.
    let Some(last) = text.last_chunk::<16>() else {
        return text.iter().all(u8::is_ascii_digit);
    };
    // One verdict for all blocks, at the end: a verdict for each took more steps than the blocks themselves.
    let mut most = last.map(above);
    for block in text.as_chunks::<16>().0 {
        for (most, &byte) in most.iter_mut().zip(block) {
            *most = above(byte).max(*most);
        }
    }
    most.into_iter().fold(0, u8::max) <= 9
}

/// Whether `double`, the nearest one to `text`, loses no integer: it is that integer, or `text`
/// denotes a fraction. `None` where only the digits tell.
///
/// Two integers that differ in a remainder are not equal, so nearly every integer a double loses
/// is told by one pass over its digits. Equal remainders by 2^64 and by an odd modulus are proof
/// below the product of the two. Printing the double to compare digits instead took a big-number
/// conversion of thousands of instructions, for every id or hash of twenty digits or more.
fn keeps_integer(text: &str, double: f64) -> Option<bool> {
    const ODD: u64 = (1 << 59) - 1;
    // 2^122, below their product and exact.
    const PROVEN: f64 = 5_316_911_983_139_663_491_615_228_241_121_378_304.0;
    let body = text.trim_start_matches('-');
    let (mantissa, shift) = whole_parts(double);
    let double_low = mantissa.checked_shl(shift).unwrap_or(0);
    let (coefficient, exponent) = match body.split_once(['e', 'E']) {
        Some((coefficient, exponent)) => (coefficient, exponent.parse::<i32>().ok()?),
        None => (body, 0),
    };
    let fraction = coefficient
        .split_once('.')
        .map_or(0, |(_, after)| after.len());
    let digits = || coefficient.bytes().filter(|&b| b != b'.');
    let scale = exponent - i32::try_from(fraction).ok()?;
    let zeros = scale.max(0).unsigned_abs();
    // What stands past the decimal point has to be zeros the source wrote.
    let behind = scale.min(0).unsigned_abs() as usize;
    let Some(whole) = digits().count().checked_sub(behind) else {
        return Some(true);
    };
    if digits().skip(whole).any(|b| b != b'0') {
        return Some(true);
    }
    let low = digits()
        .take(whole)
        .fold(0_u64, |n, b| {
            n.wrapping_mul(10).wrapping_add(u64::from(b - b'0'))
        })
        .wrapping_mul(10_u64.wrapping_pow(zeros));
    if low != double_low {
        return Some(false);
    }
    // Below 2^59, so ten times it and a digit fit.
    let odd = digits()
        .take(whole)
        .chain(core::iter::repeat_n(b'0', zeros as usize))
        .fold(0_u64, |n, b| (n * 10 + u64::from(b - b'0')) % ODD);
    if odd != (0..shift).fold(mantissa % ODD, |n, _| n * 2 % ODD) {
        return Some(false);
    }
    (double.abs() < PROVEN).then_some(true)
}

/// The length of the token `from` starts with, when it is digits alone and `double` is told not to
/// be that integer by the remainder of 2^64, as nearly every id or hash is: one pass over it.
#[cfg(feature = "serde")]
pub(crate) fn lost_integer(from: &[u8], double: f64) -> Option<usize> {
    let sign = usize::from(from.first() == Some(&b'-'));
    let mut low = 0_u64;
    let mut at = sign;
    while let Some(eight) = from.get(at..).and_then(|rest| rest.first_chunk::<8>()) {
        let word = u64::from_le_bytes(*eight);
        // Every high nibble is 3, also after six is added to each byte.
        let nibbles = (word & 0xf0f0_f0f0_f0f0_f0f0)
            | ((word.wrapping_add(0x0606_0606_0606_0606) & 0xf0f0_f0f0_f0f0_f0f0) >> 4);
        if nibbles != 0x3333_3333_3333_3333 {
            break;
        }
        let eight = partial_json_repair_kernels::eight_digits(word & 0x0f0f_0f0f_0f0f_0f0f);
        low = low.wrapping_mul(100_000_000).wrapping_add(eight);
        at += 8;
    }
    while let Some(digit) = from.get(at).filter(|b| b.is_ascii_digit()) {
        low = low.wrapping_mul(10).wrapping_add(u64::from(digit - b'0'));
        at += 1;
    }
    let (mantissa, shift) = whole_parts(double);
    let lost = low != mantissa.checked_shl(shift).unwrap_or(0);
    (lost && !matches!(from.get(at), Some(b'.' | b'e' | b'E'))).then_some(at)
}

/// The whole part of a double of any sign, as `m * 2^shift`.
fn whole_parts(double: f64) -> (u64, u32) {
    let bits = double.to_bits();
    let mantissa = bits & ((1 << 52) - 1) | 1 << 52;
    let shift = (bits >> 52 & 0x7ff) as i32 - 1075;
    if shift < 0 {
        (mantissa.checked_shr(shift.unsigned_abs()).unwrap_or(0), 0)
    } else {
        (mantissa, shift.unsigned_abs())
    }
}

/// The integer a JSON number token denotes, spelled in decimal, or `None` when it denotes a fraction.
///
/// The token is `coefficient × 10^scale`, so this is digit surgery and not arithmetic: a
/// non-negative scale appends zeros, and a negative one may only take back zeros the source wrote.
/// Any other trailing digit IS the fractional part, and there is no integer to compare.
///
/// Callers reach here only for a token that parsed to a finite nonzero double, which bounds `scale`
/// at 308: the coefficient is at least 1, so a larger one would have overflowed.
fn denoted_integer(text: &str) -> Option<String> {
    let negative = text.starts_with('-');
    let body = &text[usize::from(negative)..];
    let (mantissa, exponent) = match body.find(['e', 'E']) {
        Some(at) => (&body[..at], body[at + 1..].parse::<i32>().ok()?),
        None => (body, 0),
    };
    let (whole, fraction) = match mantissa.find('.') {
        Some(dot) => (&mantissa[..dot], &mantissa[dot + 1..]),
        None => (mantissa, ""),
    };
    let mut digits = String::with_capacity(1 + whole.len() + fraction.len());
    digits.push_str(whole);
    digits.push_str(fraction);
    let scale = exponent - i32::try_from(fraction.len()).ok()?;
    match usize::try_from(scale) {
        Ok(zeros) => digits.extend(core::iter::repeat_n('0', zeros)),
        Err(_) => {
            let keep = digits.len().checked_sub(usize::try_from(-scale).ok()?)?;
            if digits[keep..].bytes().any(|b| b != b'0') {
                return None;
            }
            digits.truncate(keep);
        }
    }
    let significant = digits.trim_start_matches('0');
    let mut out = String::with_capacity(1 + significant.len());
    if negative {
        out.push('-');
    }
    out.push_str(match significant {
        "" => "0",
        rest => rest,
    });
    Some(out)
}

/// The whole number a JSON number token denotes: whether it is negative, and its magnitude. `None` for a
/// fraction and past 128 bits.
#[cfg(feature = "serde")]
pub(crate) fn whole(text: &str) -> Option<(bool, u128)> {
    let negative = text.starts_with('-');
    let digits = &text[usize::from(negative)..];
    if digits.bytes().all(|b| b.is_ascii_digit()) {
        return digits.parse().ok().map(|magnitude| (negative, magnitude));
    }
    // An exponent is written out only up to the zeros a double can have.
    let double = text
        .parse::<f64>()
        .ok()
        .filter(|double| double.is_finite())?;
    if double == 0.0 {
        return keeps(text, double).then_some((negative, 0));
    }
    let digits = denoted_integer(text)?;
    let magnitude = digits.trim_start_matches('-').parse().ok()?;
    Some((negative, magnitude))
}

/// How long the RFC 8259 number at the start of `bytes` is, or `None` when it does not start with one. It
/// judges no follower: a digit after `0` ends here.
pub(crate) fn rfc_number(bytes: &[u8]) -> Option<usize> {
    let digits = |from: usize| {
        let rest = bytes.get(from..)?;
        let count = rest.iter().take_while(|byte| byte.is_ascii_digit()).count();
        (count > 0).then_some(from + count)
    };
    let start = usize::from(bytes.first() == Some(&b'-'));
    let mut at = match bytes.get(start) {
        Some(b'0') => start + 1,
        _ => digits(start)?,
    };
    if bytes.get(at) == Some(&b'.') {
        at = digits(at + 1)?;
    }
    if matches!(bytes.get(at), Some(b'e' | b'E')) {
        let signed = matches!(bytes.get(at + 1), Some(b'+' | b'-'));
        at = digits(at + 1 + usize::from(signed))?;
    }
    Some(at)
}

#[cfg(test)]
mod rfc_number_tests {
    use super::{exactness, nearest, proven, rfc_number};

    /// Numbers at the edges of what a double holds: what they are read as is what printing the double tells,
    /// and rounded they are what the standard library reads.
    #[test]
    fn exactness_is_what_the_printed_double_tells() {
        let mut texts: alloc::vec::Vec<alloc::string::String> = [
            "0",
            "-0",
            "0.0",
            "-0.0",
            "0e999",
            "1e-400",
            "1e400",
            "1.0",
            "12.50",
            "3E+2",
            "7e0",
            "8.5e-1",
            "9007199254740992",
            "9007199254740993",
            "9007199254740993.5",
            "9007199254740993.0",
            "1e22",
            "1e23",
            "1.5e300",
            "123e20",
            "18446744073709551616",
            "18446744073709551617",
            "12345678901234567890",
            "99999999999999999999.25",
            "0.1000000000000000055511151231257827",
            "1.7976931348623157e308",
            "1.00000000000000000001",
        ]
        .map(alloc::string::String::from)
        .into();
        for power in 53..130 {
            for near in [-3_i128, -1, 0, 1, 2] {
                let whole = (1_i128 << power.min(126)) + near;
                texts.push(alloc::format!("{whole}"));
                texts.push(alloc::format!("-{whole}.0"));
                texts.push(alloc::format!("{whole}0e-1"));
                texts.push(alloc::format!("{whole}e3"));
            }
        }
        for text in &texts {
            let double: f64 = text.parse().expect("a number");
            // The integer the text spells, if it is one, digit by digit.
            let body = text.trim_start_matches('-').replace('E', "e");
            let (coefficient, exponent) = body.split_once('e').unwrap_or((&body, "0"));
            let (whole, fraction) = coefficient.split_once('.').unwrap_or((coefficient, ""));
            let scale = exponent.parse::<i32>().expect("an exponent") - fraction.len() as i32;
            let digits = alloc::format!("{whole}{fraction}");
            let digits = digits.trim_start_matches('0');
            let integer = match usize::try_from(scale) {
                Ok(zeros) if zeros < 400 => Some(digits.to_owned() + &"0".repeat(zeros)),
                _ if digits.is_empty() => Some(alloc::string::String::new()),
                Ok(_) => None,
                Err(_) => {
                    let behind = scale.unsigned_abs() as usize;
                    let (kept, dropped) = digits.split_at(digits.len().saturating_sub(behind));
                    dropped
                        .bytes()
                        .all(|digit| digit == b'0')
                        .then(|| kept.to_owned())
                }
            };
            let printed = alloc::format!("{:.0}", double.abs());
            let holds = match integer {
                Some(integer) => double.is_finite() && printed.trim_start_matches('0') == integer,
                None => double.is_finite() && double != 0.0,
            };
            let expected = if holds {
                AzaJsonNumber::Double(double)
            } else {
                AzaJsonNumber::Exact(text.as_str().into())
            };
            for read in [exactness(text, false), proven(text)] {
                assert_eq!(
                    alloc::format!("{read:?}"),
                    alloc::format!("{expected:?}"),
                    "{text}"
                );
            }
            assert_eq!(nearest(text).to_bits(), double.to_bits(), "{text}");
            assert_eq!(
                rfc_number(alloc::format!("{text},1").as_bytes()),
                Some(text.len()),
                "{text}"
            );
        }
        for text in ["", "-", ".5", "1.", "1e", "1e+", "a", "+1"] {
            assert_eq!(rfc_number(text.as_bytes()), None, "{text}");
        }
        assert_eq!(rfc_number(b"01"), Some(1));
    }

    use alloc::borrow::ToOwned as _;

    use crate::AzaJsonNumber;
}

#[cfg(test)]
mod input_units_tests {
    use alloc::vec::Vec;

    /// The u64 arm of `exactness` (16 to 19 digits) gives the general route's verdict: the double
    /// is kept exactly when its exact decimal spelling is the integer written.
    #[test]
    fn long_integers_keep_the_general_routes_verdict() {
        use super::exactness;
        use crate::AzaJsonNumber;
        use alloc::string::{String, ToString};
        let general = |text: &str| -> bool {
            let double: f64 = text.parse().expect("number");
            let digits = text.strip_prefix('-').unwrap_or(text);
            alloc::format!("{:.0}", double.abs()) == digits
        };
        let mut cases: Vec<String> = [
            "1000000000000000",
            "9007199254740992",
            "9007199254740993",
            "505874924095815681",
            "-505874924095815681",
            "1152921504606846976",
            "9999999999999999999",
            "-9223372036854775808",
            "18014398509481984",
            "18014398509481985",
        ]
        .iter()
        .map(ToString::to_string)
        .collect();
        let mut seed = 0x9E37_79B9_7F4A_7C15_u64;
        for _ in 0..20_000 {
            seed ^= seed << 13;
            seed ^= seed >> 7;
            seed ^= seed << 17;
            let length = 16 + (seed % 4) as usize;
            let mut text = (seed % 9 + 1).to_string();
            let mut more = seed.rotate_left(17);
            while text.len() < length {
                text.push(char::from(b'0' + (more % 10) as u8));
                more = (more / 10).wrapping_add(seed.rotate_left(29));
            }
            cases.push(text);
        }
        for text in cases {
            let kept = matches!(exactness(&text, false), AzaJsonNumber::Double(_));
            assert_eq!(kept, general(&text), "{text}");
        }
    }

    #[test]
    fn token_boundaries_use_original_units() {
        for (input, token) in [
            ("-1.2e+3!", "-1.2e+3"),
            ("0xFF!", "0xFF"),
            ("+0b102", "+0b10"),
            ("1-2", "1"),
            ("0x", "0"),
            ("1İ", "1"),
            ("0.01_2!", "0.01_2"),
            ("0e12_3!", "0e12_3"),
            ("00_1!", "00"),
            ("1_2!", "1_2"),
            ("0xA_B!", "0xA_B"),
        ] {
            let end = |units: &[u16], at| {
                super::token_end(units.len(), at, |i| {
                    units.get(i).map_or(0, |&unit| unit.into())
                })
            };
            let units: Vec<_> = input.encode_utf16().collect();
            assert_eq!(end(&units, 0), token.len(), "{input}");
            // A preceding surrogate occupies one UTF-16 unit, not three replacement bytes.
            let after = [&[0xd800][..], &units].concat();
            assert_eq!(end(&after, 1), token.len() + 1, "{input}");
        }
    }
}
