//! Fast JSON number parsing, copied from sonic-rs cec949b (Apache-2.0) as the `sonic` feature of partial-json-repair needs it.
//!
//! Vector and number kernels are unsafe by nature (intrinsics, unchecked loads past a padded end).
//! The workspace denies `unsafe_code`; this crate is one of the audited places that opts in, as
//! `partial-json-repair-kernels` does for its SIMD modules.
#![allow(unsafe_code)]
#![no_std]

#[cfg(test)]
extern crate std;

mod arch;
mod common;
mod decimal;
mod float;
mod lemire;
mod slow;
pub mod swar;
mod table;

use self::{common::BiasedFp, float::RawFloat, table::POWER_OF_FIVE_128};
pub use crate::{arch::simd_str2int, swar::swar_str2int};

/// Significant digits the fast scan keeps before the rest count as truncated (upstream's 17). Keeping
/// 19 on every float cost ordinary 17-digit floats two more digits each (`file/jiter-doubles_array`
/// B/A 1.039, canada 1.027), so a float whose 17-digit Eisel-Lemire is ambiguous is re-read to 19
/// digits instead (`widen_significand`), and only then falls to the slow path.
const FLOATING_LONGEST_DIGITS: usize = 17;
const FLOATING_LONGEST_DIGITS_F32: usize = 9;
const F64_BITS: u32 = 64;
const F64_SIG_BITS: u32 = 52;
const F64_SIG_FULL_BITS: u32 = 53;
const F64_EXP_BIAS: i32 = 1023;
const F64_SIG_MASK: u64 = 0x000F_FFFF_FFFF_FFFF;

/// A parsed JSON number, in the narrowest of the three kinds that holds it exactly.
#[derive(Debug)]
pub enum ParserNumber {
    /// A non-negative integer that fits `u64`.
    Unsigned(u64),
    /// Always less than zero.
    Signed(i64),
    /// Always finite.
    Float(f64),
}

/// Why a number failed to parse.
#[derive(Debug)]
pub enum Error {
    /// The bytes do not spell a JSON number.
    InvalidNumber,
    /// A finite spelling whose value overflows to infinity.
    FloatMustBeFinite,
}

// Checked macros (with bounds check — safe for any buffer)
macro_rules! match_digit {
    ($data:expr, $i:expr, $pattern:pat) => {
        $i < $data.len() && matches!($data[$i], $pattern)
    };
}
macro_rules! is_digit {
    ($data:expr, $i:expr) => {
        $i < $data.len() && $data[$i].is_ascii_digit()
    };
}
macro_rules! digit {
    ($data:expr, $i:expr) => {
        ($data[$i] - b'0') as u64
    };
}
macro_rules! check_digit {
    ($data:expr, $i:expr) => {
        if !($i < $data.len() && $data[$i].is_ascii_digit()) {
            return Err(Error::InvalidNumber);
        }
    };
}

// Unchecked macros (no bounds check — requires >=64 bytes padding after data)
macro_rules! match_digit_u {
    ($data:expr, $i:expr, $pattern:pat) => {
        matches!(unsafe { *$data.get_unchecked($i) }, $pattern)
    };
}
macro_rules! is_digit_u {
    ($data:expr, $i:expr) => {
        unsafe { *$data.get_unchecked($i) }.is_ascii_digit()
    };
}
macro_rules! digit_u {
    ($data:expr, $i:expr) => {
        (unsafe { *$data.get_unchecked($i) } - b'0') as u64
    };
}
macro_rules! check_digit_u {
    ($data:expr, $i:expr) => {
        if !(unsafe { *$data.get_unchecked($i) }.is_ascii_digit()) {
            return Err(Error::InvalidNumber);
        }
    };
}

#[inline(always)]
fn parse_exponent(data: &[u8], index: &mut usize) -> Result<i32, Error> {
    let mut exponent: i32 = 0;
    let mut negative = false;

    if *index >= data.len() {
        return Err(Error::InvalidNumber);
    }

    match data[*index] {
        b'+' => *index += 1,
        b'-' => {
            negative = true;
            *index += 1;
        }
        _ => {}
    }

    check_digit!(data, *index);
    while exponent < 1000 && is_digit!(data, *index) {
        exponent = digit!(data, *index) as i32 + exponent * 10;
        *index += 1;
    }
    while is_digit!(data, *index) {
        *index += 1;
    }
    if negative {
        exponent = -exponent;
    }
    Ok(exponent)
}

const POW10_UINT: [u64; 18] = [
    1,
    10,
    100,
    1000,
    10000,
    100000,
    1000000,
    10000000,
    100000000,
    1000000000,
    10000000000,
    100000000000,
    1000000000000,
    10000000000000,
    100000000000000,
    1000000000000000,
    10000000000000000,
    100000000000000000,
];

// parse at most 16 digits for fraction, record the exponent.
// because we calcaute at least the first significant digit when both normal or subnormal float
// points
#[inline(always)]
fn parse_number_fraction(
    data: &[u8],
    index: &mut usize,
    significant: &mut u64,
    exponent: &mut i32,
    need: isize,
    dot_pos: usize,
) -> Result<bool, Error> {
    debug_assert!(need < FLOATING_LONGEST_DIGITS as isize);

    // Use SWAR (integer pipeline) instead of SSE simd_str2int (FP pipeline).
    // On AMD Zen, SSE maddubs/madd go through FP ports causing ALU saturation.
    // Two-step SWAR: 8-digit batch + tolerant SWAR for remaining 1-8 digits,
    // eliminating the scalar while-loop tail for float-heavy workloads.
    //
    // Note: `significant` may wrap on u64 overflow when the integer part has many
    // digits. This is harmless — wrapping makes the fast path in `parse_float` fail,
    // which falls back to `slow::parse_long_mantissa(raw_num)` for a correct result.
    if need > 0 {
        let need = need as usize;
        unsafe {
            let c = data.get_unchecked(*index..);
            if need >= 8 && c.len() >= 8 && swar::is_eight_digits(c) {
                let first8 = swar::parse_eight_digits(c) as u64;
                let remaining = need - 8;
                if remaining >= 8 && c.len() >= 16 && swar::is_eight_digits(&c[8..]) {
                    let second8 = swar::parse_eight_digits(&c[8..]) as u64;
                    *significant = *significant * POW10_UINT[16] + first8 * 100_000_000 + second8;
                    *index += 16;
                } else if remaining > 0 && c.len() >= 16 {
                    // Tolerant SWAR for remaining 1-8 digits (no scalar loop)
                    let (mut tail_val, tail_n) = swar::parse_digits_tolerant(&c[8..]);
                    let tail_n = if tail_n > remaining {
                        // Parsed more digits than needed — drop the excess trailing digits.
                        tail_val /= POW10_UINT[tail_n - remaining];
                        remaining
                    } else {
                        tail_n
                    };
                    let total = 8 + tail_n;
                    *significant =
                        *significant * POW10_UINT[total] + first8 * POW10_UINT[tail_n] + tail_val;
                    *index += total;
                } else {
                    // c.len() < 16: not enough bytes for tolerant SWAR on tail.
                    // Parse first 8 digits via SWAR, then scalar tail for remaining.
                    *significant = *significant * POW10_UINT[8] + first8;
                    *index += 8;
                    let mut rem = remaining;
                    while rem > 0 && is_digit!(data, *index) {
                        *significant = *significant * 10 + digit!(data, *index);
                        *index += 1;
                        rem -= 1;
                    }
                }
            } else {
                let (frac, ndigits) = swar::swar_str2int(c, need);
                *significant = *significant * POW10_UINT[ndigits] + frac;
                *index += ndigits;
            }
        }
    }

    *exponent -= *index as i32 - dot_pos as i32;
    let mut trunc = false;
    while is_digit!(data, *index) {
        trunc = true;
        *index += 1;
    }

    if match_digit!(data, *index, b'e' | b'E') {
        *index += 1;
        *exponent += parse_exponent(data, &mut *index)?;
    }
    Ok(trunc)
}

/// Parses the JSON number at `data[*index..]` (its sign already consumed, `negative` says which),
/// moving `*index` past it; every read is bounds-checked.
#[inline(always)]
pub fn parse_number(data: &[u8], index: &mut usize, negative: bool) -> Result<ParserNumber, Error> {
    let mut significant: u64;
    let mut exponent: i32 = 0;
    let mut trunc = false;
    // Checked slice: validates *index <= data.len() (panics otherwise).
    // This bounds guarantee is relied upon by the unchecked slice at the SWAR branch below.
    let raw_num = &data[*index..];

    if match_digit!(data, *index, b'0') {
        *index += 1;

        if *index >= data.len() || !matches!(data[*index], b'.' | b'e' | b'E') {
            // view -0 as float number
            if negative {
                return Ok(ParserNumber::Float(if negative { -0.0 } else { 0.0 }));
            }
            return Ok(ParserNumber::Unsigned(0));
        }

        // deal with 0e123 or 0.000e123
        match data[*index] {
            b'.' => {
                *index += 1;
                let dot_pos = *index;
                check_digit!(data, *index);
                while match_digit!(data, *index, b'0') {
                    *index += 1;
                }
                // special case: 0.000e123
                if match_digit!(data, *index, b'e' | b'E') {
                    *index += 1;
                    if match_digit!(data, *index, b'-' | b'+') {
                        *index += 1;
                    }
                    check_digit!(data, *index);
                    while is_digit!(data, *index) {
                        *index += 1;
                    }
                    return Ok(ParserNumber::Float(if negative { -0.0 } else { 0.0 }));
                }

                // we calculate the first digit here for two reasons:
                // 1. fastpath for small float number
                // 2. we only need parse at most 16 digits in parse_number_fraction
                // and it is friendly for simd
                if !is_digit!(data, *index) {
                    return Ok(ParserNumber::Float(if negative { -0.0 } else { 0.0 }));
                }

                significant = digit!(data, *index);
                *index += 1;

                if is_digit!(data, *index) {
                    let need = FLOATING_LONGEST_DIGITS as isize - 1;
                    trunc = parse_number_fraction(
                        data,
                        index,
                        &mut significant,
                        &mut exponent,
                        need,
                        dot_pos,
                    )?;
                } else {
                    exponent -= *index as i32 - dot_pos as i32;
                    if match_digit!(data, *index, b'e' | b'E') {
                        *index += 1;
                        exponent += parse_exponent(data, &mut *index)?;
                    }
                }
            }
            b'e' | b'E' => {
                *index += 1;
                if match_digit!(data, *index, b'-' | b'+') {
                    *index += 1;
                }
                check_digit!(data, *index);
                while is_digit!(data, *index) {
                    *index += 1;
                }
                return Ok(ParserNumber::Float(if negative { -0.0 } else { 0.0 }));
            }
            _ => unreachable!("unreachable branch in parse_number_unchecked"),
        }
    } else {
        // SWAR-optimized integer digit parsing.
        let digit_start = *index;
        // Safety: *index <= data.len() is guaranteed by the checked slice `&data[*index..]`
        // above (line 223), which would have panicked on out-of-bounds.
        let remaining = unsafe { data.get_unchecked(*index..) };

        let digits_cnt;
        if remaining.len() >= 8 && swar::is_eight_digits(remaining) {
            // SWAR path: first 8 bytes are all digits.
            significant = swar::parse_eight_digits(remaining) as u64;
            *index += 8;

            // Try second 8-digit batch
            if data.len() - *index >= 8 && swar::is_eight_digits(&data[*index..]) {
                significant =
                    significant * 100_000_000 + swar::parse_eight_digits(&data[*index..]) as u64;
                *index += 8;
            }

            // Scalar tail for remaining digits (at most 3 more to stay within u64)
            while (*index - digit_start) < 19 && is_digit!(data, *index) {
                significant = significant * 10 + digit!(data, *index);
                *index += 1;
            }
            digits_cnt = *index - digit_start;

            // Handle overflow digits beyond 19
            while is_digit!(data, *index) {
                exponent += 1;
                *index += 1;
                trunc = true;
            }
        } else {
            // Scalar path: fewer than 8 leading digits or short input.
            // Includes single-digit fast path — if only one digit and not followed
            // by '.', 'e', 'E', return immediately without further checks.
            if !is_digit!(data, *index) {
                return Err(Error::InvalidNumber);
            }
            significant = digit!(data, *index);
            *index += 1;

            if is_digit!(data, *index) {
                // 2-7 digits: continue scalar loop
                while is_digit!(data, *index) {
                    significant = significant * 10 + digit!(data, *index);
                    *index += 1;
                }
                digits_cnt = *index - digit_start;
            } else if !match_digit!(data, *index, b'.' | b'e' | b'E') {
                // Single digit integer — fast return
                if negative {
                    return Ok(ParserNumber::Signed(-(significant as i64)));
                }
                return Ok(ParserNumber::Unsigned(significant));
            } else {
                digits_cnt = 1;
            }
        }
        if match_digit!(data, *index, b'e' | b'E') {
            // parse exponent
            *index += 1;
            exponent += parse_exponent(data, index)?;
        } else if match_digit!(data, *index, b'.') {
            *index += 1;
            check_digit!(data, *index);
            let dot_pos = *index;

            if digits_cnt < 8 {
                // Short integer part — continue scalar accumulation into fraction.
                // Avoids SIMD setup + POW10 table multiplication overhead.
                // yyjson uses this approach: sig = sig*10+digit continuously.
                // 19 digits here (all a u64 holds): the loop takes digits 18 and 19 only when the
                // number has them, so a 17-digit float pays nothing, and a long one is exact enough
                // for Eisel-Lemire without the re-read (`widen_significand`).
                let mut need = 19 - digits_cnt as isize;
                while need > 0 && is_digit!(data, *index) {
                    significant = significant * 10 + digit!(data, *index);
                    *index += 1;
                    need -= 1;
                }
                exponent -= *index as i32 - dot_pos as i32;
                while is_digit!(data, *index) {
                    trunc = true;
                    *index += 1;
                }
                if match_digit!(data, *index, b'e' | b'E') {
                    *index += 1;
                    exponent += parse_exponent(data, &mut *index)?;
                }
            } else {
                // Long integer part — use SIMD fraction parsing
                let need = FLOATING_LONGEST_DIGITS as isize - digits_cnt as isize;
                trunc = parse_number_fraction(
                    data,
                    index,
                    &mut significant,
                    &mut exponent,
                    need,
                    dot_pos,
                )?;
            }
        } else {
            // parse integer, all parse has finished.
            if exponent == 0 {
                if negative {
                    if significant > (1u64 << 63) {
                        return Ok(ParserNumber::Float(-(significant as f64)));
                    } else {
                        // if significant is 0x8000_0000_0000_0000, it will overflow here.
                        // so, we must use wrapping_sub here.
                        return Ok(ParserNumber::Signed(0_i64.wrapping_sub(significant as i64)));
                    }
                } else {
                    return Ok(ParserNumber::Unsigned(significant));
                }
            } else if exponent == 1 {
                // now we get 20 digits, it maybe overflow for uint64
                let last = digit!(data, *index - 1);
                let (out, ov0) = significant.overflowing_mul(10);
                let (out, ov1) = out.overflowing_add(last);
                if !ov0 && !ov1 {
                    // negative must be overflow here.
                    significant = out;
                    if negative {
                        return Ok(ParserNumber::Float(-(significant as f64)));
                    } else {
                        return Ok(ParserNumber::Unsigned(significant));
                    }
                }
            }
            trunc = true;
        }
    }

    // raw_num is pass-through for fallback parsing logic
    parse_float(significant, exponent, negative, trunc, raw_num)
}

/// Parses the JSON number at `data[*index..]` (its sign already consumed) as an `f32`, moving
/// `*index` past it.
#[allow(unused_assignments)]
#[inline(always)]
pub fn parse_float32(data: &[u8], index: &mut usize, negative: bool) -> Result<f32, Error> {
    let mut significant: u64 = 0;
    let mut exponent: i32 = 0;
    let mut trunc = false;
    let raw_num = &data[*index..];

    if match_digit!(data, *index, b'0') {
        *index += 1;

        if *index >= data.len() || !matches!(data[*index], b'.' | b'e' | b'E') {
            let zero = 0.0f32;
            return Ok(if negative { -zero } else { zero });
        }

        match data[*index] {
            b'.' => {
                *index += 1;
                let dot_pos = *index;
                check_digit!(data, *index);
                while match_digit!(data, *index, b'0') {
                    *index += 1;
                }

                if match_digit!(data, *index, b'e' | b'E') {
                    *index += 1;
                    if match_digit!(data, *index, b'-' | b'+') {
                        *index += 1;
                    }
                    check_digit!(data, *index);
                    while is_digit!(data, *index) {
                        *index += 1;
                    }
                    let zero = 0.0f32;
                    return Ok(if negative { -zero } else { zero });
                }

                if !is_digit!(data, *index) {
                    let zero = 0.0f32;
                    return Ok(if negative { -zero } else { zero });
                }

                significant = digit!(data, *index);
                *index += 1;

                if is_digit!(data, *index) {
                    let need = FLOATING_LONGEST_DIGITS_F32 as isize - 1;
                    trunc = parse_number_fraction(
                        data,
                        index,
                        &mut significant,
                        &mut exponent,
                        need,
                        dot_pos,
                    )?;
                } else {
                    exponent -= *index as i32 - dot_pos as i32;
                    if match_digit!(data, *index, b'e' | b'E') {
                        *index += 1;
                        exponent += parse_exponent(data, &mut *index)?;
                    }
                }
            }
            b'e' | b'E' => {
                *index += 1;
                if match_digit!(data, *index, b'-' | b'+') {
                    *index += 1;
                }
                check_digit!(data, *index);
                while is_digit!(data, *index) {
                    *index += 1;
                }
                let zero = 0.0f32;
                return Ok(if negative { -zero } else { zero });
            }
            _ => unreachable!("unreachable branch in parse_float32"),
        }
    } else {
        let digit_start = *index;
        let remaining = unsafe { data.get_unchecked(*index..) };

        let digits_cnt;
        if remaining.len() >= 8 && swar::is_eight_digits(remaining) {
            significant = swar::parse_eight_digits(remaining) as u64;
            *index += 8;

            if data.len() - *index >= 8 && swar::is_eight_digits(&data[*index..]) {
                significant =
                    significant * 100_000_000 + swar::parse_eight_digits(&data[*index..]) as u64;
                *index += 8;
            }

            while (*index - digit_start) < 19 && is_digit!(data, *index) {
                significant = significant * 10 + digit!(data, *index);
                *index += 1;
            }
            digits_cnt = *index - digit_start;

            while is_digit!(data, *index) {
                exponent += 1;
                *index += 1;
                trunc = true;
            }
        } else {
            if !is_digit!(data, *index) {
                return Err(Error::InvalidNumber);
            }
            significant = digit!(data, *index);
            *index += 1;

            if is_digit!(data, *index) {
                while is_digit!(data, *index) {
                    significant = significant * 10 + digit!(data, *index);
                    *index += 1;
                }
                digits_cnt = *index - digit_start;
            } else if !match_digit!(data, *index, b'.' | b'e' | b'E') {
                let mut float = significant as f32;
                if negative {
                    float = -float;
                }
                return Ok(float);
            } else {
                digits_cnt = 1;
            }
        }

        if match_digit!(data, *index, b'e' | b'E') {
            *index += 1;
            exponent += parse_exponent(data, index)?;
        } else if match_digit!(data, *index, b'.') {
            *index += 1;
            check_digit!(data, *index);
            let dot_pos = *index;

            if digits_cnt < 8 {
                let mut need = FLOATING_LONGEST_DIGITS_F32 as isize - digits_cnt as isize;
                while need > 0 && is_digit!(data, *index) {
                    significant = significant * 10 + digit!(data, *index);
                    *index += 1;
                    need -= 1;
                }
                exponent -= *index as i32 - dot_pos as i32;
                while is_digit!(data, *index) {
                    trunc = true;
                    *index += 1;
                }
                if match_digit!(data, *index, b'e' | b'E') {
                    *index += 1;
                    exponent += parse_exponent(data, &mut *index)?;
                }
            } else {
                let need = FLOATING_LONGEST_DIGITS_F32 as isize - digits_cnt as isize;
                trunc = parse_number_fraction(
                    data,
                    index,
                    &mut significant,
                    &mut exponent,
                    need,
                    dot_pos,
                )?;
            }
        } else {
            if exponent == 0 {
                let mut float = significant as f32;
                if negative {
                    float = -float;
                }
                return Ok(float);
            } else if exponent == 1 {
                let last = digit!(data, *index - 1);
                let (out, ov0) = significant.overflowing_mul(10);
                let (out, ov1) = out.overflowing_add(last);
                if !ov0 && !ov1 {
                    significant = out;
                    let mut float = significant as f32;
                    if negative {
                        float = -float;
                    }
                    return Ok(float);
                }
            }
            trunc = true;
        }
    }

    parse_float_generic::<f32>(significant, exponent, negative, trunc, raw_num)
}

/// Unchecked version — caller must ensure data has >=64 bytes padding.
///
/// # Safety
///
/// `data` must stay readable for 64 bytes past `*index`: digit tests read without bounds checks.
#[inline(always)]
pub unsafe fn parse_number_unchecked(
    data: &[u8],
    index: &mut usize,
    negative: bool,
) -> Result<ParserNumber, Error> {
    let mut significant: u64;
    let mut exponent: i32 = 0;
    let mut trunc = false;
    let raw_num = unsafe { data.get_unchecked(*index..) };

    if match_digit_u!(data, *index, b'0') {
        *index += 1;

        if !match_digit_u!(data, *index, b'.' | b'e' | b'E') {
            // view -0 as float number
            if negative {
                return Ok(ParserNumber::Float(if negative { -0.0 } else { 0.0 }));
            }
            return Ok(ParserNumber::Unsigned(0));
        }

        // deal with 0e123 or 0.000e123
        match data[*index] {
            b'.' => {
                *index += 1;
                let dot_pos = *index;
                check_digit_u!(data, *index);
                while match_digit_u!(data, *index, b'0') {
                    *index += 1;
                }
                // special case: 0.000e123
                if match_digit_u!(data, *index, b'e' | b'E') {
                    *index += 1;
                    if match_digit_u!(data, *index, b'-' | b'+') {
                        *index += 1;
                    }
                    check_digit_u!(data, *index);
                    while is_digit_u!(data, *index) {
                        *index += 1;
                    }
                    return Ok(ParserNumber::Float(if negative { -0.0 } else { 0.0 }));
                }

                // we calculate the first digit here for two reasons:
                // 1. fastpath for small float number
                // 2. we only need parse at most 16 digits in parse_number_fraction
                // and it is friendly for simd
                if !is_digit_u!(data, *index) {
                    return Ok(ParserNumber::Float(if negative { -0.0 } else { 0.0 }));
                }

                significant = digit_u!(data, *index);
                *index += 1;

                if is_digit_u!(data, *index) {
                    let need = FLOATING_LONGEST_DIGITS as isize - 1;
                    trunc = parse_number_fraction(
                        data,
                        index,
                        &mut significant,
                        &mut exponent,
                        need,
                        dot_pos,
                    )?;
                } else {
                    exponent -= *index as i32 - dot_pos as i32;
                    if match_digit_u!(data, *index, b'e' | b'E') {
                        *index += 1;
                        exponent += parse_exponent(data, &mut *index)?;
                    }
                }
            }
            b'e' | b'E' => {
                *index += 1;
                if match_digit_u!(data, *index, b'-' | b'+') {
                    *index += 1;
                }
                check_digit_u!(data, *index);
                while is_digit_u!(data, *index) {
                    *index += 1;
                }
                return Ok(ParserNumber::Float(if negative { -0.0 } else { 0.0 }));
            }
            _ => unreachable!("unreachable branch in parse_number_unchecked"),
        }
    } else {
        // SWAR-optimized integer digit parsing.
        let digit_start = *index;
        let remaining = unsafe { data.get_unchecked(*index..) };

        let digits_cnt;
        if remaining.len() >= 8 && swar::is_eight_digits(remaining) {
            // SWAR path: first 8 bytes are all digits.
            significant = swar::parse_eight_digits(remaining) as u64;
            *index += 8;

            // Try second 8-digit batch
            if data.len() - *index >= 8
                && swar::is_eight_digits(unsafe { data.get_unchecked(*index..) })
            {
                significant = significant * 100_000_000
                    + swar::parse_eight_digits(unsafe { data.get_unchecked(*index..) }) as u64;
                *index += 8;
            }

            // Scalar tail for remaining digits (at most 3 more to stay within u64)
            while (*index - digit_start) < 19 && is_digit_u!(data, *index) {
                significant = significant * 10 + digit_u!(data, *index);
                *index += 1;
            }
            digits_cnt = *index - digit_start;

            // Handle overflow digits beyond 19
            while is_digit_u!(data, *index) {
                exponent += 1;
                *index += 1;
                trunc = true;
            }
        } else {
            // Scalar path: fewer than 8 leading digits or short input.
            // Includes single-digit fast path — if only one digit and not followed
            // by '.', 'e', 'E', return immediately without further checks.
            if !is_digit_u!(data, *index) {
                return Err(Error::InvalidNumber);
            }
            significant = digit_u!(data, *index);
            *index += 1;

            if is_digit_u!(data, *index) {
                // 2-7 digits: continue scalar loop
                while is_digit_u!(data, *index) {
                    significant = significant * 10 + digit_u!(data, *index);
                    *index += 1;
                }
                digits_cnt = *index - digit_start;
            } else if !match_digit_u!(data, *index, b'.' | b'e' | b'E') {
                // Single digit integer — fast return
                if negative {
                    return Ok(ParserNumber::Signed(-(significant as i64)));
                }
                return Ok(ParserNumber::Unsigned(significant));
            } else {
                digits_cnt = 1;
            }
        }
        if match_digit_u!(data, *index, b'e' | b'E') {
            // parse exponent
            *index += 1;
            exponent += parse_exponent(data, index)?;
        } else if match_digit_u!(data, *index, b'.') {
            *index += 1;
            check_digit_u!(data, *index);
            let dot_pos = *index;

            // parse fraction
            let need = FLOATING_LONGEST_DIGITS as isize - digits_cnt as isize;
            trunc =
                parse_number_fraction(data, index, &mut significant, &mut exponent, need, dot_pos)?;
        } else {
            // parse integer, all parse has finished.
            if exponent == 0 {
                if negative {
                    if significant > (1u64 << 63) {
                        return Ok(ParserNumber::Float(-(significant as f64)));
                    } else {
                        // if significant is 0x8000_0000_0000_0000, it will overflow here.
                        // so, we must use wrapping_sub here.
                        return Ok(ParserNumber::Signed(0_i64.wrapping_sub(significant as i64)));
                    }
                } else {
                    return Ok(ParserNumber::Unsigned(significant));
                }
            } else if exponent == 1 {
                // now we get 20 digits, it maybe overflow for uint64
                let last = digit_u!(data, *index - 1);
                let (out, ov0) = significant.overflowing_mul(10);
                let (out, ov1) = out.overflowing_add(last);
                if !ov0 && !ov1 {
                    // negative must be overflow here.
                    significant = out;
                    if negative {
                        return Ok(ParserNumber::Float(-(significant as f64)));
                    } else {
                        return Ok(ParserNumber::Unsigned(significant));
                    }
                }
            }
            trunc = true;
        }
    }

    // raw_num is pass-through for fallback parsing logic
    parse_float(significant, exponent, negative, trunc, raw_num)
}

/// The exact float finish for a caller that read the digits itself: `significant` holds the first
/// 19 significant digits, `exponent` the decimal exponent applied to them, `trunc` whether nonzero
/// digits were dropped, `raw_num` the token's text after its sign (read again only on the rare
/// slow path). `None` for an infinite result. The yy reader calls this so each number is read once.
#[inline(always)]
pub fn float_from_parts(
    significant: u64,
    exponent: i32,
    negative: bool,
    trunc: bool,
    raw_num: &[u8],
) -> Option<f64> {
    // yyjson keeps its 128-bit multiply for truncated significands: the dropped digits lie
    // between `significant` and `significant + 1`, so equal answers for both are exact.
    // `parse_float` sends every truncated one through Eisel-Lemire twice and often the
    // long-mantissa re-read (1.7x the cycles on `jiter-long_significand_floats`).
    if trunc && exponent > -307 && exponent < 288 {
        if let Some(raw) = parse_truncated_normal_fast(exponent, significant) {
            let f = f64::from_u64_bits(raw);
            return Some(if negative { -f } else { f });
        }
        if let (Some(a), Some(b)) = (
            parse_floating_normal_fast(exponent, significant),
            parse_floating_normal_fast(exponent, significant + 1),
        ) {
            if a == b {
                let f = f64::from_u64_bits(a);
                return Some(if negative { -f } else { f });
            }
        }
    }
    match parse_float(significant, exponent, negative, trunc, raw_num) {
        Ok(ParserNumber::Float(f)) => Some(f),
        _ => None,
    }
}

#[inline(always)]
fn parse_float(
    significant: u64,
    exponent: i32,
    negative: bool,
    trunc: bool,
    raw_num: &[u8],
) -> Result<ParserNumber, Error> {
    // parse double fast
    if significant < (1u64 << F64_SIG_FULL_BITS) && (-22..=(22 + 15)).contains(&exponent) {
        if let Some(mut float) = parse_float_fast(exponent, significant) {
            if negative {
                float = -float;
            }
            return Ok(ParserNumber::Float(float));
        }
    }

    if !trunc && exponent > (-308 + 1) && exponent < (308 - 20) {
        if let Some(raw) = parse_floating_normal_fast(exponent, significant) {
            let mut float = f64::from_u64_bits(raw);
            if negative {
                float = -float;
            }
            return Ok(ParserNumber::Float(float));
        }
    }

    // If significant digits were truncated, then we can have rounding error
    // only if `mantissa + 1` produces a different result. We also avoid
    // redundantly using the Eisel-Lemire algorithm if it was unable to
    // correctly round on the first pass.
    let exponent = exponent as i64;
    let mut fp = lemire::compute_float::<f64>(exponent, significant);
    if trunc && fp.e >= 0 && fp != lemire::compute_float::<f64>(exponent, significant + 1) {
        fp.e = -1;
    }

    // Ambiguous on 17 digits: re-read 19 (all a u64 holds, as Rust core and fast_float keep), where
    // `w` and `w + 1` almost always agree. With only the slow fallback this held about 60% of
    // `file/jiter-long_significand_floats` (`lines.ts port-sonic`).
    if fp.e < 0 && trunc {
        let (wide, exp10, wide_trunc) = widen_significand(raw_num);
        fp = lemire::compute_float::<f64>(exp10, wide);
        if wide_trunc && fp.e >= 0 && fp != lemire::compute_float::<f64>(exp10, wide + 1) {
            fp.e = -1;
        }
    }

    // Unable to correctly round the float using the Eisel-Lemire algorithm.
    // Fallback to a slower, but always correct algorithm.
    if fp.e < 0 {
        fp = slow::parse_long_mantissa::<f64>(raw_num);
    }

    let mut float = biased_fp_to_float::<f64>(fp);
    if negative {
        float = -float;
    }

    // check inf for float
    if float.is_infinite() {
        return Err(Error::FloatMustBeFinite);
    }
    Ok(ParserNumber::Float(float))
}

/// The number at the start of `raw` (sign already consumed) as its first 19 significant digits, the
/// decimal exponent that scales them, and whether any digit was dropped. Runs only for
/// a float whose 17-digit read was ambiguous, so it is a plain byte loop.
#[cold]
fn widen_significand(raw: &[u8]) -> (u64, i64, bool) {
    let (mut man, mut exp10, mut kept, mut trunc) = (0u64, 0i64, 0usize, false);
    let mut i = 0;
    let mut after_dot = false;
    while let Some(&b) = raw.get(i) {
        match b {
            b'0'..=b'9' => {
                if kept == 0 && b == b'0' {
                    // A leading zero scales nothing before the dot and one place after it.
                    exp10 -= i64::from(after_dot);
                } else if kept < 19 {
                    man = man * 10 + u64::from(b - b'0');
                    kept += 1;
                    exp10 -= i64::from(after_dot);
                } else {
                    trunc = true;
                    exp10 += i64::from(!after_dot);
                }
            }
            b'.' => after_dot = true,
            _ => break,
        }
        i += 1;
    }
    if matches!(raw.get(i), Some(b'e' | b'E')) {
        i += 1;
        let negative = raw.get(i) == Some(&b'-');
        if matches!(raw.get(i), Some(b'-' | b'+')) {
            i += 1;
        }
        let mut e = 0i64;
        while let Some(&b @ b'0'..=b'9') = raw.get(i) {
            e = e.saturating_mul(10).saturating_add(i64::from(b - b'0'));
            i += 1;
        }
        exp10 = exp10.saturating_add(if negative { -e } else { e });
    }
    (man, exp10, trunc)
}

#[inline(always)]
fn parse_float_generic<T: RawFloat>(
    significant: u64,
    exponent: i32,
    negative: bool,
    trunc: bool,
    raw_num: &[u8],
) -> Result<T, Error> {
    if let Some(mut float) = parse_float_fast_generic::<T>(exponent, significant) {
        if negative {
            float = -float;
        }
        return Ok(float);
    }

    let exponent = exponent as i64;
    let mut fp = lemire::compute_float::<T>(exponent, significant);
    if trunc && fp.e >= 0 && fp != lemire::compute_float::<T>(exponent, significant + 1) {
        fp.e = -1;
    }

    if fp.e < 0 {
        fp = slow::parse_long_mantissa::<T>(raw_num);
    }

    let mut float = biased_fp_to_float::<T>(fp);
    if negative {
        float = -float;
    }

    if matches!(float.classify(), core::num::FpCategory::Infinite) {
        return Err(Error::FloatMustBeFinite);
    }
    Ok(float)
}

/// The bits of the double nearest to `man * 10^exp10`, by one or two 128-bit multiplies (from yyjson);
/// `None` where they cannot decide the rounding. For a normal result: `man` is not 0 and `exp10` lies
/// between -307 and 287.
#[inline(always)]
pub fn parse_floating_normal_fast(exp10: i32, man: u64) -> Option<u64> {
    let (mut hi, lo, hi2, add, bits);
    let mut exact = false;
    let idx = exp10 + 342;
    let sig2_ext = POWER_OF_FIVE_128[idx as usize].1;
    let sig2 = POWER_OF_FIVE_128[idx as usize].0;

    let lz = man.leading_zeros();
    let sig1 = man << lz;
    let exp2 = ((217706 * exp10 - 4128768) >> 16) - lz as i32;

    (lo, hi) = lemire::full_multiplication(sig1, sig2);

    bits = hi & ((1u64 << (64 - 54 - 1)) - 1);
    if bits.wrapping_sub(1) < ((1u64 << (64 - 54 - 1)) - 2) {
        exact = true;
    } else {
        (_, hi2) = lemire::full_multiplication(sig1, sig2_ext);
        // not need warring overflow here
        add = lo.wrapping_add(hi2);
        if add + 1 > 1u64 {
            let carry = add < lo || add < hi2;
            hi += carry as u64;
            exact = true;
        }
    }

    exact.then(|| rounded(hi, exp2))
}

/// The bits of the double nearest to every number from `man * 10^exp10` to `(man + 1) * 10^exp10`, by one
/// product: a number whose digits behind `man` were left out has it, whatever they are. `None` where it does
/// not decide, one time in fifty or less. `man` has nineteen digits, `exp10` lies between -307 and 287.
///
/// The two ends of that range are so close that they nearly always share all bits a rounding looks at, so to
/// ask for each by itself does the same work twice.
#[inline(always)]
pub fn parse_truncated_normal_fast(exp10: i32, man: u64) -> Option<u64> {
    /// The bits below the one that rounds, whichever of the two highest bits is the first set.
    const BELOW: u64 = (1 << (64 - 54 - 1)) - 1;
    let lz = man.leading_zeros();
    let power = POWER_OF_FIVE_128[(exp10 + 342) as usize].0;
    let (_, hi) = lemire::full_multiplication(man << lz, power);
    // Up to here `man + 1` adds, for the power is below 2^64, and one more for the bits cut off the power.
    let further = (1 << lz) + 1;
    // Neither end of the range carries into the bit that rounds, and none is a tie.
    let below = hi & BELOW;
    if (below == 0) | (below + further >= BELOW) {
        return None;
    }
    let exp2 = ((217706 * exp10 - 4128768) >> 16) - lz as i32;
    Some(rounded(hi, exp2))
}

/// The bits of the double nearest to a product whose upper half is `hi`, where that decides.
#[inline(always)]
fn rounded(mut hi: u64, mut exp2: i32) -> u64 {
    let lz = if hi < (1u64 << 63) { 1 } else { 0 };
    hi <<= lz;
    exp2 -= lz;
    exp2 += 64;

    let round_up = (hi & (1u64 << (64 - 54))) > 0;
    hi = hi.wrapping_add(if round_up { 1u64 << (64 - 54) } else { 0 });

    if hi < (1u64 << (64 - 54)) {
        hi = 1u64 << 63;
        exp2 += 1;
    }

    hi >>= F64_BITS - F64_SIG_FULL_BITS;
    exp2 += F64_BITS as i32 - F64_SIG_FULL_BITS as i32 + F64_SIG_BITS as i32;
    exp2 += F64_EXP_BIAS;
    ((exp2 as u64) << F64_SIG_BITS) | (hi & F64_SIG_MASK)
}

#[inline(always)]
/// Converts a `BiasedFp` to the closest machine float type.
fn biased_fp_to_float<T: RawFloat>(x: BiasedFp) -> T {
    let mut word = x.f;
    word |= (x.e as u64) << T::MANTISSA_EXPLICIT_BITS;
    T::from_u64_bits(word)
}

#[inline(always)]
fn parse_float_fast_generic<T: RawFloat>(mut exp10: i32, mut significant: u64) -> Option<T> {
    if significant > T::MAX_MANTISSA_FAST_PATH {
        return None;
    }

    let exp10_i64 = exp10 as i64;
    if exp10_i64 < T::MIN_EXPONENT_FAST_PATH || exp10_i64 > T::MAX_EXPONENT_DISGUISED_FAST_PATH {
        return None;
    }

    if exp10_i64 > T::MAX_EXPONENT_FAST_PATH {
        let shift = (exp10_i64 - T::MAX_EXPONENT_FAST_PATH) as usize;
        let pow10 = *POW10_UINT.get(shift)?;
        significant = significant.checked_mul(pow10)?;
        if significant > T::MAX_MANTISSA_FAST_PATH {
            return None;
        }
        exp10 = T::MAX_EXPONENT_FAST_PATH as i32;
    }

    let mut float = T::from_u64(significant);
    if exp10 > 0 {
        float = float * T::pow10_fast_path(exp10 as usize);
    } else if exp10 < 0 {
        float = float / T::pow10_fast_path((-exp10) as usize);
    }
    Some(float)
}

#[inline(always)]
fn parse_float_fast(exp10: i32, significant: u64) -> Option<f64> {
    let mut d = significant as f64;
    if exp10 > 0 {
        if exp10 > 22 {
            d *= POW10_FLOAT[exp10 as usize - 22];
            if (-1e15..=1e15).contains(&d) {
                Some(d * POW10_FLOAT[22])
            } else {
                None
            }
        } else {
            Some(d * POW10_FLOAT[exp10 as usize])
        }
    } else {
        Some(d / POW10_FLOAT[(-exp10) as usize])
    }
}

const POW10_FLOAT: [f64; 23] = [
    /* <= the connvertion to double is not exact when less than 1 => */ 1e-000, 1e+001,
    1e+002, 1e+003, 1e+004, 1e+005, 1e+006, 1e+007, 1e+008, 1e+009, 1e+010, 1e+011, 1e+012, 1e+013,
    1e+014, 1e+015, 1e+016, 1e+017, 1e+018, 1e+019, 1e+020, 1e+021,
    1e+022, /* <= the connvertion to double is not exact when larger,  => */
];

#[cfg(test)]
mod test {
    use crate::{ParserNumber, parse_float32, parse_number};
    use std::{format, string::String, vec::Vec};

    fn test_parse_ok(input: &str, expect: f64) {
        assert_eq!(input.parse::<f64>().unwrap(), expect);

        let mut data = input.as_bytes().to_vec();
        data.push(b' ');
        let mut index = 0;
        let num = parse_number(&data, &mut index, false).unwrap();
        assert!(
            matches!(num, ParserNumber::Float(f) if f == expect),
            "parsed is {:?} failed num is {}",
            num,
            input
        );
        assert_eq!(data[index], b' ', "failed num is {}", input);
    }

    /// Long significands (17 to 40 digits, every split between integer and fraction, with and
    /// without an exponent) against std's correctly rounded parse: the 19-digit truncation must
    /// round exactly where `w` and `w + 1` straddle a halfway point.
    #[test]
    fn test_long_significands_round_exactly() {
        let mut seed = 0x9E37_79B9_7F4A_7C15_u64;
        let mut next = move || {
            seed ^= seed << 13;
            seed ^= seed >> 7;
            seed ^= seed << 17;
            seed
        };
        for _ in 0..20_000 {
            let len = 17 + (next() % 24) as usize;
            let mut digits: Vec<u8> = (0..len).map(|_| b'0' + (next() % 10) as u8).collect();
            digits[0] = b'1' + (next() % 9) as u8;
            let dot = 1 + (next() as usize % (len - 1));
            let mut text = String::from_utf8(digits[..dot].to_vec()).unwrap();
            if dot < len {
                text.push('.');
                text.push_str(core::str::from_utf8(&digits[dot..]).unwrap());
            }
            if next() % 3 == 0 {
                text.push_str(&format!("e{}", (next() % 600) as i32 - 300));
            }
            let expect: f64 = text.parse().unwrap();
            if !expect.is_finite() {
                continue;
            }
            test_parse_ok(&text, expect);
            // The padded route the sonic copy's parser calls.
            let mut padded = text.as_bytes().to_vec();
            padded.extend_from_slice(&[b' '; 64]);
            let mut index = 0;
            // SAFETY: 64 bytes of padding follow the number, as the copy's reader guarantees.
            let got = unsafe { crate::parse_number_unchecked(&padded, &mut index, false) };
            assert!(
                matches!(got, Ok(ParserNumber::Float(f)) if f == expect),
                "unchecked {text}: {got:?}"
            );
        }
    }

    fn test_parse_int_ok(input: &str, expected: u64) {
        let mut data = input.as_bytes().to_vec();
        data.push(b' ');
        let mut index = 0;
        let num = parse_number(&data, &mut index, false).unwrap();
        assert!(
            matches!(num, ParserNumber::Unsigned(v) if v == expected),
            "input {} parsed as {:?}, expected Unsigned({})",
            input,
            num,
            expected
        );
        assert_eq!(data[index], b' ', "trailing byte for {}", input);
    }

    fn test_parse_f32_ok(input: &str, expect: f32) {
        assert_eq!(input.parse::<f32>().unwrap().to_bits(), expect.to_bits());

        let mut data = input.as_bytes().to_vec();
        data.push(b' ');
        let mut index = if input.starts_with('-') { 1 } else { 0 };
        let num = parse_float32(&data, &mut index, input.starts_with('-')).unwrap();
        assert_eq!(
            num.to_bits(),
            expect.to_bits(),
            "parsed is {:?} failed num is {}",
            num,
            input
        );
        assert_eq!(data[index], b' ', "failed num is {}", input);
    }

    fn test_parse_f32_finite_err(input: &str) {
        let mut data = input.as_bytes().to_vec();
        data.push(b' ');
        let mut index = if input.starts_with('-') { 1 } else { 0 };
        let err = parse_float32(&data, &mut index, input.starts_with('-')).unwrap_err();
        assert!(
            matches!(err, crate::Error::FloatMustBeFinite),
            "input {} returned {:?}",
            input,
            err
        );
    }

    fn test_parse_signed_ok(input: &str, expected: i64) {
        let mut data = input.as_bytes().to_vec();
        data.push(b' ');
        let mut index = 1; // skip '-'
        let num = parse_number(&data, &mut index, true).unwrap();
        assert!(
            matches!(num, ParserNumber::Signed(v) if v == expected),
            "input {} parsed as {:?}, expected Signed({})",
            input,
            num,
            expected
        );
    }

    #[test]
    fn test_parse_number_integers() {
        // Small integers (scalar fallback path, remaining < 8)
        test_parse_int_ok("0", 0);
        test_parse_int_ok("1", 1);
        test_parse_int_ok("42", 42);
        test_parse_int_ok("123", 123);
        test_parse_int_ok("1234", 1234);
        test_parse_int_ok("12345", 12345);
        test_parse_int_ok("123456", 123456);
        test_parse_int_ok("1234567", 1234567);
        // 8-digit (first SWAR batch boundary)
        test_parse_int_ok("12345678", 12345678);
        test_parse_int_ok("99999999", 99999999);
        // 9-15 digits (SWAR + scalar tail)
        test_parse_int_ok("123456789", 123456789);
        test_parse_int_ok("1234567890", 1234567890);
        test_parse_int_ok("123456789012345", 123456789012345);
        // 16 digits (two SWAR batches)
        test_parse_int_ok("1234567890123456", 1234567890123456);
        // 17-19 digits (two SWAR + scalar tail)
        test_parse_int_ok("12345678901234567", 12345678901234567);
        test_parse_int_ok("123456789012345678", 123456789012345678);
        test_parse_int_ok("1234567890123456789", 1234567890123456789);
        // u64::MAX
        test_parse_int_ok("18446744073709551615", u64::MAX);
        // Negative integers
        test_parse_signed_ok("-1", -1);
        test_parse_signed_ok("-12345678", -12345678);
        test_parse_signed_ok("-1234567890123456789", -1234567890123456789);
        test_parse_signed_ok("-9223372036854775808", i64::MIN);
    }

    #[test]
    fn test_parse_number_overflow_to_float() {
        // > 20 digits → float
        test_parse_ok("33333333333333333333", 3.333333333333333e19);
        test_parse_ok("123456789012345678901", 1.2345678901234568e20);
        // Truncated integer without dot
        test_parse_ok("12448139190673828122020e-47", 1.244813919067383e-25);
        test_parse_ok(
            "3469446951536141862700000000000000000e-62",
            3.469446951536142e-26,
        );
    }

    #[test]
    fn test_parse_float() {
        test_parse_ok("0.0", 0.0);
        test_parse_ok("0.01", 0.01);
        test_parse_ok("0.1", 0.1);
        test_parse_ok("0.12", 0.12);
        test_parse_ok("0.123", 0.123);
        test_parse_ok("0.1234", 0.1234);
        test_parse_ok("0.12345", 0.12345);
        test_parse_ok("0.123456", 0.123456);
        test_parse_ok("0.1234567", 0.1234567);
        test_parse_ok("0.12345678", 0.12345678);
        test_parse_ok("0.123456789", 0.123456789);
        test_parse_ok("0.1234567890", 0.1234567890);
        test_parse_ok("0.10000000149011612", 0.10000000149011612);
        test_parse_ok("0.06411743306171047", 0.06411743306171047);

        test_parse_ok("0e-1", 0e-1);
        test_parse_ok("0e+1000000", 0e+1000000);
        test_parse_ok("0.001e-1", 0.001e-1);
        test_parse_ok("0.001e+123", 0.001e+123);
        test_parse_ok(
            "0.000000000000000000000000001e+123",
            0.000000000000000000000000001e+123,
        );

        test_parse_ok("1.0", 1.0);
        test_parse_ok("1350.0", 1350.0);
        test_parse_ok("1.10000000149011612", 1.1000000014901161);

        // 8+ integer digits + fraction: exercises parse_number_fraction
        // with digits_cnt >= 8, need <= 9, fraction slice may be < 16 bytes.
        test_parse_ok("12345678.123456789", 12_345_678.123_456_79);
        test_parse_ok("12345678.1", 12345678.1);
        test_parse_ok("12345678.12345678", 12345678.12345678);
        test_parse_ok("123456789.123456", 123456789.123456);
        test_parse_ok("1234567890.1234567", 1234567890.1234567);
        test_parse_ok("99999999.99999999", 99999999.99999999);

        test_parse_ok("1e0", 1e0);
        test_parse_ok("1.0e0", 1.0e0);
        test_parse_ok("1.0e+0", 1.0e+0);
        test_parse_ok("1.001e-123", 1.001e-123);
        test_parse_ok("10000000149011610000.0e-123", 1.000_000_014_901_161e-104);
        test_parse_ok(
            "10000000149011612123.001e-123",
            1.000_000_014_901_161_2e-104,
        );
        test_parse_ok("33333333333333333333", 3.333333333333333e19);
        test_parse_ok("135e-12", 135e-12);

        // test truncated float number without dot
        test_parse_ok("12448139190673828122020e-47", 1.244813919067383e-25);
        test_parse_ok(
            "3469446951536141862700000000000000000e-62",
            3.469446951536142e-26,
        );
    }

    #[test]
    fn test_parse_float32() {
        test_parse_f32_ok("0", 0.0);
        test_parse_f32_ok("-0", -0.0);
        test_parse_f32_ok("1", 1.0);
        test_parse_f32_ok("0.1", 0.1);
        test_parse_f32_ok("1.23", 1.23);
        test_parse_f32_ok("100e11", "100e11".parse().unwrap());
        test_parse_f32_ok(
            "17005001.000000000000130",
            "17005001.000000000000130".parse().unwrap(),
        );
        test_parse_f32_ok("3.4028235e38", "3.4028235e38".parse().unwrap());
        test_parse_f32_ok("1.17549435e-38", "1.17549435e-38".parse().unwrap());
        test_parse_f32_ok(
            "12448139190673828122020e-47",
            "12448139190673828122020e-47".parse().unwrap(),
        );
        test_parse_f32_finite_err("3.4028236e38");
        test_parse_f32_finite_err("1e39");
    }
}
