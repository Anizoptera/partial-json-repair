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
use radix::to_decimal;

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
pub fn read(raw: &str, exact_numbers: bool) -> Option<AzaJsonNumber<'_>> {
    normalized(raw).map(|(text, _)| exactness(&text, exact_numbers))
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

/// Whether a double is finite and no integer: `f64::fract` without the maths library `core` lacks.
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
pub(crate) fn proven(text: &str) -> AzaJsonNumber<'static> {
    let bytes = text.as_bytes();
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
) -> AzaJsonNumber<'static> {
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
                return AzaJsonNumber::Exact(Cow::Owned(text.into()));
            }
            Ok(ParserNumber::Signed(n)) => {
                if (n as f64) as i64 == n {
                    return AzaJsonNumber::Double(n as f64);
                }
                return AzaJsonNumber::Exact(Cow::Owned(text.into()));
            }
            // A finite double with a fraction is never one `exactness` keeps: only an integer the
            // source spelled can lose digits, and every double past 2^52 is an integer, so a
            // fraction proves the spelling denotes none. One test replaces the byte scans
            // below for most floats (they were about a fifth of `proven` on `rs-canada-second`).
            Ok(ParserNumber::Float(double)) if has_fraction(double) => {
                return AzaJsonNumber::Double(double);
            }
            Ok(ParserNumber::Float(double)) if double != 0.0 => {
                let fraction = bytes
                    .iter()
                    .position(|&b| b == b'.')
                    .map(|dot| &bytes[dot + 1..]);
                if let Some(fraction) = fraction
                    && fraction.iter().all(u8::is_ascii_digit)
                    && fraction.iter().any(|&b| b != b'0')
                {
                    return AzaJsonNumber::Double(double);
                }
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
pub(crate) fn exactness(text: &str, exact_numbers: bool) -> AzaJsonNumber<'static> {
    // `exact_numbers` widens the guarantee to every number: the caller has said that ordinary
    // binary rounding is loss too, which is the one judgement `kept_double` cannot make for them.
    match kept_double(text) {
        Some(double) if !exact_numbers => AzaJsonNumber::Double(double),
        _ => AzaJsonNumber::Exact(Cow::Owned(text.into())),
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
    if !double.is_finite() {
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
        let eight = eight_digits(word & 0x0f0f_0f0f_0f0f_0f0f);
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

pub(crate) use partial_json_repair_kernels::{digit_prefix, eight_digits};

/// The RFC 8259 number at the start of `bytes`, or `None` when it does not start with one. On
/// such a spelling `read` finds nothing to re-spell (no plus, radix prefix, separator or stray
/// point) and returns `exactness` of the token as written, so a caller that also knows the token
/// is delimited may convert it with [`RfcNumber::value`] directly. The one grammar behind the
/// strict reader and recovery's plain-number exits; it judges no follower (a digit after `0` ends here).
///
/// The same pass also reads the value when that is cheap and certain, so a caller converts the
/// common number without reading its digits again (`exactness` re-scanned them and then ran the
/// general decimal parser, a third pass): see [`RfcNumber::double`].
pub(crate) fn rfc_number(bytes: &[u8]) -> Option<RfcNumber> {
    let negative = bytes.first() == Some(&b'-');
    let start = usize::from(negative);
    // Open per case: reading digit runs eight bytes at a time (a digit mask and three multiplies, the
    // `sonic-number` method). `floats/4096` B/A 0.926, but `ladder` rose 2-3.5% in every variant
    // (from the first digit, after two or eight digits one by one, inlined with the nonzero test
    // folded in): runs of one to six digits cost the per-digit loop about four instructions a
    // digit, which the word step's fixed cost and branching do not beat (`insn.ts` against
    // f9756817). Revisit only with a per-run length signal that costs nothing on short runs.
    // Significand digits as an integer and the power of ten it is scaled by (`scale`: minus each
    // fraction digit, plus the exponent). The digit loop only multiplies and adds, wrapping; the
    // digit count says afterwards whether `mantissa` is exact (19 digits always fit a u64). A
    // checked multiply-add per digit was the largest share of number-dense input (`canada`).
    let mut mantissa = 0u64;
    let mut at = start;
    match bytes.get(at) {
        Some(b'0') => at += 1,
        Some(b'1'..=b'9') => {
            while let Some(&byte) = bytes.get(at)
                && byte.is_ascii_digit()
            {
                mantissa = mantissa
                    .wrapping_mul(10)
                    .wrapping_add(u64::from(byte - b'0'));
                at += 1;
            }
        }
        _ => return None,
    }
    let mut count = at - start;
    // A plain integer of up to 15 digits is below 2^53, so its double is exact and is
    // `exactness`'s answer: return it here, before the fraction, exponent and scaled multiply
    // (`fast_double`) that half of an array of small integers spent (`lines.ts`).
    let follower = bytes.get(at).copied();
    if follower != Some(b'.') && count <= 15 && !matches!(follower, Some(b'e' | b'E')) {
        #[expect(clippy::cast_precision_loss, reason = "below 10^15 < 2^53: exact")]
        let value = mantissa as f64;
        return Some(RfcNumber {
            len: at,
            double: Some(if negative { -value } else { value }),
            plain_fraction: false,
        });
    }
    let mut scale = 0i64;
    let mut nonzero_fraction = false;
    if follower == Some(b'.') {
        at += 1;
        let from = at;
        // A fraction's digits, up to eight in one word step (RO3, per case): one load, a digit mask
        // whose trailing zero bytes count the run, then the run shifted to the word's top and turned
        // into its value by three multiplies (simdjson's eight-digit method; the zero bytes below
        // read as leading zeros). Any run of one to eight costs the same fixed step, so the short
        // runs that made a word step lose on `ladder`'s integers do not pay here; fractions are where
        // long runs are the rule (`floats/4096`: seven digits each). Digits past eight, and a
        // fraction too near the input's end for one load, take the byte loop below.
        if let Some(word) = bytes.get(at..at + 8) {
            const POW10: [u64; 9] = [
                1,
                10,
                100,
                1_000,
                10_000,
                100_000,
                1_000_000,
                10_000_000,
                100_000_000,
            ];
            let mut chunk = [0u8; 8];
            chunk.copy_from_slice(word);
            let (values, stops) = digit_prefix(u64::from_le_bytes(chunk));
            let run = (stops.trailing_zeros() / 8) as usize;
            if run > 0 {
                let word = if run == 8 {
                    values
                } else {
                    values << ((8 - run) * 8)
                };
                nonzero_fraction |= word != 0;
                mantissa = mantissa
                    .wrapping_mul(POW10[run])
                    .wrapping_add(eight_digits(word));
                at += run;
            }
        }
        while let Some(&byte) = bytes.get(at)
            && byte.is_ascii_digit()
        {
            mantissa = mantissa
                .wrapping_mul(10)
                .wrapping_add(u64::from(byte - b'0'));
            nonzero_fraction |= byte != b'0';
            at += 1;
        }
        if at == from {
            return None;
        }
        count += at - from;
        scale -= (at - from) as i64;
    }
    let exponent_at = at;
    if matches!(bytes.get(at), Some(b'e' | b'E')) {
        at += 1;
        let sign = match bytes.get(at) {
            Some(b'-') => -1,
            Some(b'+') => 1,
            _ => 0,
        };
        at += usize::from(sign != 0);
        let from = at;
        let mut exponent = 0i64;
        while let Some(&byte) = bytes.get(at).filter(|b| b.is_ascii_digit()) {
            exponent = (exponent * 10 + i64::from(byte - b'0')).min(1 << 20);
            at += 1;
        }
        if at == from {
            return None;
        }
        scale += if sign < 0 { -exponent } else { exponent };
    }
    let exact_mantissa = count <= 19 && mantissa <= 1 << 53;
    Some(RfcNumber {
        len: at,
        double: if exact_mantissa {
            fast_double(mantissa, scale, negative)
        } else {
            None
        },
        plain_fraction: nonzero_fraction && exponent_at == at,
    })
}

/// An RFC 8259 number token read by [`rfc_number`].
#[derive(Clone, Copy, Debug)]
pub(crate) struct RfcNumber {
    pub(crate) len: usize,
    /// The token's value when it is certain to be what `exactness` returns for it: a significand
    /// up to 2^53 scaled by at most 10^22 either way. Both operands are then exact doubles, so one
    /// multiply or divide gives the correctly rounded value (Clinger's fast path, the first step
    /// of any correct decimal parser). An integer stays exact only while the product is at most
    /// 2^53; past that `exactness` must decide whether digits were lost. Fractions that round,
    /// zero and negative zero are doubles by `exactness`'s own rules, and no overflow or underflow
    /// fits in this range. `None` sends the token to `exactness`.
    pub(crate) double: Option<f64>,
    /// A nonzero fraction digit and no exponent. `exactness` returns such a token as the double
    /// it parses to unless that double is infinite or zero (a huge whole part, or a fraction too
    /// small for any double), so [`Self::value`] parses it once and skips the re-scans: most of
    /// coordinate-heavy input (`canada`) has more digits than the fast path takes.
    pub(crate) plain_fraction: bool,
}

impl RfcNumber {
    /// The token's number; `text` is its spelling (`len` units), read only off the fast path.
    pub(crate) fn value(self, text: &str, exact_numbers: bool) -> AzaJsonNumber<'static> {
        if !exact_numbers {
            if let Some(double) = self.double {
                return AzaJsonNumber::Double(double);
            }
            if self.plain_fraction
                && let Ok(double) = text.parse::<f64>()
                && double.is_finite()
                && double != 0.0
            {
                return AzaJsonNumber::Double(double);
            }
        }
        exactness(text, exact_numbers)
    }
}

fn fast_double(mantissa: u64, scale: i64, negative: bool) -> Option<f64> {
    const POWERS: [f64; 23] = [
        1e0, 1e1, 1e2, 1e3, 1e4, 1e5, 1e6, 1e7, 1e8, 1e9, 1e10, 1e11, 1e12, 1e13, 1e14, 1e15, 1e16,
        1e17, 1e18, 1e19, 1e20, 1e21, 1e22,
    ];
    #[expect(
        clippy::cast_precision_loss,
        reason = "mantissa is at most 2^53: exact"
    )]
    let m = mantissa as f64;
    let magnitude = if scale >= 0 {
        let product = m * *POWERS.get(usize::try_from(scale).ok()?)?;
        // An integer past 2^53 may have lost digits: `exactness` decides.
        (product <= 9_007_199_254_740_992.0).then_some(product)?
    } else {
        m / *POWERS.get(usize::try_from(-scale).ok()?)?
    };
    Some(if negative { -magnitude } else { magnitude })
}

#[cfg(test)]
mod rfc_number_tests {
    use super::{exactness, rfc_number};
    use crate::AzaJsonNumber;

    // The view's converter answers as `exactness` on every spelling, bit for bit: plain
    // fractions it parses itself (long, rounding, negative, tiny), and the spellings it must hand on
    // (integers, exponents, an all-zero fraction denoting a lossy integer, underflow to zero).
    #[test]
    fn proven_equals_exactness() {
        // Remainders against the digits themselves, on integers a double keeps and their neighbours.
        for exponent in 50..140 {
            let kept = alloc::format!(
                "{:.0}",
                (1_u64 << 52 | 0xabcdef) as f64 * 2_f64.powi(exponent - 52)
            );
            for text in [
                kept.clone(),
                alloc::format!("-{kept}"),
                alloc::format!("{kept}.000"),
                alloc::format!("{kept}00e-2"),
                alloc::format!("{kept}e3"),
                alloc::format!("{kept}e200"),
                alloc::format!("{}7", &kept[..kept.len() - 1]),
                alloc::format!("{kept}5e-1"),
                alloc::format!("0.{kept}e{}", kept.len()),
            ] {
                let double: f64 = text.parse().unwrap();
                let integer = super::denoted_integer(&text);
                let told = integer.is_none_or(|digits| alloc::format!("{double:.0}") == digits);
                let got = super::keeps_integer(&text, double);
                assert!(
                    got.is_none_or(|got| got == told),
                    "{text}: {got:?}, not {told}"
                );
                assert!(got.is_some() || double.abs() > 1e36, "{text} is not told");
                assert_eq!(super::kept_double(&text).is_some(), told, "{text}");
                #[cfg(feature = "serde")]
                if let Some(len) =
                    super::lost_integer(alloc::format!("{text}, 1").as_bytes(), double)
                {
                    assert!(!told && len == text.len(), "{text} ends at {len}");
                }
            }
        }
        let bits = |n: &AzaJsonNumber<'_>| match n {
            AzaJsonNumber::Double(d) => alloc::format!("d{:x}", d.to_bits()),
            other => alloc::format!("{other:?}"),
        };
        for text in [
            "-65.613616999999977",
            "0.1",
            "-0.5",
            "3.141592653589793238462643383279",
            "1.7976931348623157",
            "0.000000000000000000000000000000000000000000000000000000000000000000000000000000000000000000000000000000000000000000000000000000000000000000000000000000000000000000000000000000000000000000000000000000000000000000000000000000000000000000000000000000000000000000000000000000000000000000000000000000000000000000000000000001",
            "0.0",
            "-0.0",
            "97.0",
            "12345678901234567890.0",
            "12345678901234567890.5",
            "1e400",
            "1.5e3",
            "1.5e-3",
            "1e-400",
            "-2.5e400",
            "4503599627370495.5",
            "9007199254740992.5",
            "123456789012345678901234.5",
            "-12",
            "18446744073709551616",
            "18446744073709551615",
            "9007199254740993",
            "-9007199254740993",
            "-9223372036854775808",
            "0",
            "-0",
            "123456789012345",
        ] {
            assert_eq!(
                bits(&super::proven(text)),
                bits(&exactness(text, false)),
                "{text}"
            );
            // The yy view's padded parse answers the same, where the yy reader takes the token.
            if let Some(doc) = crate::yy::parse(text.as_bytes(), 64) {
                assert_eq!(
                    bits(&doc.number_value(crate::yy::Doc::ROOT)),
                    bits(&exactness(text, false)),
                    "yy {text}"
                );
            }
        }
    }

    // The fast value must equal `exactness` bit for bit wherever it answers, signed zero included;
    // the spellings straddle each boundary it checks (2^53, 10^22, fraction rounding, underflow).
    #[test]
    fn fast_values_equal_exactness() {
        let spellings = [
            "0",
            "-0",
            "0.0",
            "-0.0",
            "1",
            "-1",
            "0.1",
            "0.3",
            "1.5",
            "-2.75",
            "123456789012345",
            "999999999999999",
            "-999999999999999",
            "1000000000000000",
            "9999999999999999",
            "-7",
            "10",
            "9007199254740992",
            "9007199254740993",
            "9007199254740991.0",
            "1e22",
            "1e23",
            "2e22",
            "1e-22",
            "1e-23",
            "100e-2",
            "1.0e1",
            "4.35",
            "1234.5678e-3",
            "5e-324",
            "1e308",
            "1e309",
            "0.000001",
            "12345678901234567890",
            "1.7976931348623157e308",
            "3E+2",
            "7e0",
            "0e999",
            "1.00000000000000000001",
            "8.5e-1",
            "-65.613616999999977",
            "123456789012345678.5",
            "99999999999999999999.25",
            "0.1000000000000000055511151231257827",
        ];
        // Plain fractions whose double is infinite or zero must still reach `exactness`.
        let huge = alloc::format!("1{}.5", "0".repeat(400));
        let tiny = alloc::format!("0.{}1", "0".repeat(400));
        let spellings = spellings
            .iter()
            .copied()
            .chain([huge.as_str(), tiny.as_str()]);
        for text in spellings {
            let number = rfc_number(text.as_bytes()).expect(text);
            assert_eq!(number.len, text.len(), "{text}");
            let slow = exactness(text, false);
            if let Some(fast) = number.double {
                let AzaJsonNumber::Double(slow) = slow else {
                    panic!("{text}: fast {fast} but exactness keeps it exact")
                };
                assert_eq!(fast.to_bits(), slow.to_bits(), "{text}");
            }
            assert_eq!(
                alloc::format!("{:?}", number.value(text, false)),
                alloc::format!("{slow:?}"),
                "{text}"
            );
        }
    }

    /// The fraction word step (up to eight digits per load) reads the same token and value as
    /// `exactness` for every fraction length, whatever follows it, near the input's end included:
    /// a follower holding digits after a separator must not join the run.
    #[test]
    fn fraction_word_step_reads_every_run_length() {
        use alloc::string::{String, ToString};
        let tails = [
            "",
            ",",
            "]",
            ",12345678",
            "e5,1",
            " 9999",
            "}0123456789",
            "e-3]",
        ];
        let mut seed = 0x2545_F491_4F6C_DD1D_u64;
        for _ in 0..4_000 {
            seed ^= seed << 13;
            seed ^= seed >> 7;
            seed ^= seed << 17;
            let mut text = String::new();
            if seed & 1 == 1 {
                text.push('-');
            }
            text.push_str(&(seed % 1000).to_string());
            text.push('.');
            let digits = 1 + (seed >> 8) as usize % 20;
            let mut more = seed.rotate_left(23);
            for _ in 0..digits {
                text.push(char::from(b'0' + (more % 10) as u8));
                more = (more / 10).wrapping_add(seed.rotate_left(41));
            }
            let number_len = text.len();
            let tail = tails[(seed >> 20) as usize % tails.len()];
            let (token, rest) = if tail.starts_with('e') {
                let exponent_end = tail.find([',', ']']).unwrap_or(tail.len());
                (
                    alloc::format!("{text}{}", &tail[..exponent_end]),
                    &tail[exponent_end..],
                )
            } else {
                (text.clone(), tail)
            };
            let input = alloc::format!("{token}{rest}");
            let number = rfc_number(input.as_bytes()).expect(&input);
            assert_eq!(number.len, token.len(), "{input}");
            assert!(number.len >= number_len, "{input}");
            assert_eq!(
                alloc::format!("{:?}", number.value(&token, false)),
                alloc::format!("{:?}", exactness(&token, false)),
                "{input}"
            );
        }
    }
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
