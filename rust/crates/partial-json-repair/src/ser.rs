//! JSON output for any `Serialize` type, and serde interop for recovered values.
//!
//! Why a writer of our own beside `stringify`: `stringify` writes a recovered `AzaJson` with the
//! TypeScript package's contract (a UTF-16 output bound, non-JSON values reported or refused). The
//! job here is serde_json's: write an application's typed data as fast as possible. The two share
//! the double's spelling (`canonical::write_f64_to`) so a number reads the same from either.
//!
//! How it stays fast with no `unsafe`: output is a `String`, and a string body is copied in runs
//! between bytes that need escaping, found by the kernels crate's `string_stop` (recovery's own
//! stop set, SIMD where a tier wins). Every stop byte is ASCII, so every run ends on a character
//! boundary and is pushed as `&str`: no byte is validated twice and no conversion pass runs at the
//! end. `string_stop` also stops on `'`, which needs no escape; it is copied and the scan resumes.
//!
//! Reuse: `to_string_into` appends to a caller's buffer, so a caller writing many values clears and
//! reuses one allocation (sonic-rs and jiter reuse their buffers the same way).
//!
//! Exact numbers: an `AzaJsonNumber::Exact` serialises as a newtype struct named `EXACT_TOKEN`
//! around its digits. This writer prints the digits bare; any other serializer sees a string, so
//! no digit is rounded anywhere (serde_json's `arbitrary_precision` uses the same device).

use alloc::string::{String, ToString};
use alloc::vec::Vec;
use core::fmt::{self, Display};

use serde::ser::{self, Serialize};

use crate::de::number::{ask, gives_digits};
use crate::value::{AzaJson, AzaJsonDocument, AzaJsonNumber, AzaJsonString};

mod own;
use own::{NumberToken, Tree};

/// Newtype-struct name that marks a number's exact digits; see the module comment.
const EXACT_TOKEN: &str = "$partial_json_repair::exact";

/// Why a value could not be written: a map key that is not a string or a number, or a message
/// from the value's own `Serialize` impl. Writing never fails on a value JSON can spell.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct AzaJsonSerializeError(String);

impl Display for AzaJsonSerializeError {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        f.write_str(&self.0)
    }
}

impl ser::Error for AzaJsonSerializeError {
    fn custom<T: Display>(message: T) -> Self {
        Self(message.to_string())
    }
}

impl ser::StdError for AzaJsonSerializeError {}

/// `serde_json::to_string`'s call: compact JSON text for `value`.
///
/// # Errors
/// [`AzaJsonSerializeError`] for a map key that is not a string or number, or an impl's own error.
pub fn to_string<T: ?Sized + Serialize>(value: &T) -> Result<String, AzaJsonSerializeError> {
    let mut out = String::new();
    to_string_into(value, &mut out)?;
    Ok(out)
}

/// `serde_json::to_string_pretty`'s call: two-space indentation, one member per line.
///
/// # Errors
/// As [`to_string`].
pub fn to_string_pretty<T: ?Sized + Serialize>(value: &T) -> Result<String, AzaJsonSerializeError> {
    let mut out = String::new();
    value.serialize(&mut Writer {
        out: &mut out,
        pretty: Some(0),
        raw: false,
    })?;
    Ok(out)
}

/// Appends compact JSON for `value` to `out`, so a caller writing many values reuses one buffer.
/// On error `out` keeps a prefix of the value's text after what it held before.
///
/// # Errors
/// As [`to_string`].
pub fn to_string_into<T: ?Sized + Serialize>(
    value: &T,
    out: &mut String,
) -> Result<(), AzaJsonSerializeError> {
    value.serialize(&mut Writer {
        out,
        pretty: None,
        raw: false,
    })
}

/// `serde_json::to_vec`'s call: [`to_string`]'s text as bytes, with no copy.
///
/// # Errors
/// As [`to_string`].
pub fn to_vec<T: ?Sized + Serialize>(value: &T) -> Result<Vec<u8>, AzaJsonSerializeError> {
    to_string(value).map(String::into_bytes)
}

/// `serde_json::to_vec_pretty`'s call.
///
/// # Errors
/// As [`to_string`].
pub fn to_vec_pretty<T: ?Sized + Serialize>(value: &T) -> Result<Vec<u8>, AzaJsonSerializeError> {
    to_string_pretty(value).map(String::into_bytes)
}

/// `serde_json::to_writer`'s call. The text is built in memory and written in one call, because a
/// writer call per token costs more than the copy for every writer short of a raw file descriptor;
/// wrap the writer in a `BufWriter` only to write several values in a row.
///
/// # Errors
/// As [`to_string`], plus the writer's own error as its message.
#[cfg(feature = "std")]
pub fn to_writer<W: std::io::Write, T: ?Sized + Serialize>(
    mut writer: W,
    value: &T,
) -> Result<(), AzaJsonSerializeError> {
    let text = to_string(value)?;
    writer
        .write_all(text.as_bytes())
        .map_err(|error| AzaJsonSerializeError(error.to_string()))
}

/// `serde_json::to_writer_pretty`'s call.
///
/// # Errors
/// As [`to_writer`].
#[cfg(feature = "std")]
pub fn to_writer_pretty<W: std::io::Write, T: ?Sized + Serialize>(
    mut writer: W,
    value: &T,
) -> Result<(), AzaJsonSerializeError> {
    let text = to_string_pretty(value)?;
    writer
        .write_all(text.as_bytes())
        .map_err(|error| AzaJsonSerializeError(error.to_string()))
}

/// Appends `text` as a JSON string.
fn write_escaped(out: &mut String, text: &str) {
    crate::yy::escape::push_quoted(text, out);
}

/// Appends an integer's decimal digits without the formatting machinery.
fn write_integer(out: &mut String, negative: bool, mut magnitude: u128) {
    // Nearly every integer fits, and a division of a `u128` is a library call.
    if let Ok(magnitude) = u64::try_from(magnitude) {
        return partial_json_repair_kernels::push_integer(out, negative, magnitude);
    }
    let mut digits = [0u8; 40];
    let mut at = digits.len();
    while magnitude != 0 {
        at -= 1;
        digits[at] = b'0' + (magnitude % 10) as u8;
        magnitude /= 10;
    }
    if negative {
        out.push('-');
    }
    // ASCII digits, so this never fails.
    out.push_str(partial_json_repair_kernels::utf8_checked(&digits[at..]).unwrap_or_default());
}

/// A finite double in the canonical spelling (`canonical::write_f64`: JavaScript's `String(n)`,
/// positional on 1e-6..1e21, `1e+30`/`1.5e-7` outside), with `.0` on a whole number so it reads
/// back as a float, as serde_json's `97.0` does.
///
/// Digits come from `zmij` (shortest round trip, the serde_json and sonic-rs writer), never
/// `core::fmt`, which held about 80% of writing a float-heavy tree (`write-only:file/canada`
/// switch-off B/A 0.20). zmij switches to exponent form outside about 1e-5..1e16, so only a
/// value inside the JavaScript window that zmij spelled with an exponent is laid out again here.
///
/// An `f32` has a shortest spelling of its own: as a double, `0.1` would be `0.10000000149011612`.
fn write_finite<F: zmij::Float + Into<f64> + Copy>(out: &mut String, value: F) {
    let mut buffer = zmij::Buffer::new();
    let text = buffer.format_finite(value);
    let Some(e) = text.find('e') else {
        // Positional, and zmij always writes a point (`97.0`, `0.1`).
        out.push_str(text);
        return;
    };
    if !(1e-6..1e21).contains(&value.into().abs()) {
        // zmij's `1e+300` and `1.5e-7` are already the canonical exponent spelling.
        out.push_str(text);
        return;
    }
    let exponent: i32 = text[e + 1..].parse().unwrap_or(0);
    let mantissa = &text[..e];
    let mantissa = match mantissa.strip_prefix('-') {
        Some(rest) => {
            out.push('-');
            rest
        }
        None => mantissa,
    };
    let digits = mantissa.bytes().filter(u8::is_ascii_digit);
    let count = mantissa.len() - usize::from(mantissa.contains('.'));
    if let Ok(point) = usize::try_from(exponent) {
        // `d.ddd e+N`: the point goes after N + 1 digits, zeros pad a short mantissa.
        let point = point + 1;
        for (at, digit) in digits.enumerate() {
            if at == point {
                out.push('.');
            }
            out.push(char::from(digit));
        }
        if count <= point {
            out.extend(core::iter::repeat_n('0', point - count));
            out.push_str(".0");
        }
    } else {
        // `d.ddd e-N` with N at most 6 here: `0.` and N - 1 zeros before the digits.
        out.push_str("0.");
        let zeros = usize::try_from(-exponent - 1).unwrap_or(0);
        out.extend(core::iter::repeat_n('0', zeros));
        out.extend(digits.map(char::from));
    }
}

fn write_double<F: zmij::Float + Into<f64> + Copy>(out: &mut String, value: F) {
    let double: f64 = value.into();
    if double == 0.0 && double.is_sign_negative() {
        // JavaScript's `String(-0)` is "0", which loses the sign.
        out.push_str("-0.0");
    } else if double.is_finite() {
        write_finite(out, value);
    } else {
        // JSON has no spelling for them; serde_json writes `null` too.
        out.push_str("null");
    }
}

struct Writer<'o> {
    out: &'o mut String,
    /// Current depth when pretty-printing; `None` writes compact text.
    pretty: Option<usize>,
    /// The next string is an exact number's digits: write it bare (`EXACT_TOKEN`).
    raw: bool,
}

impl Writer<'_> {
    fn open(&mut self, bracket: char) {
        self.out.push(bracket);
        if let Some(depth) = &mut self.pretty {
            *depth += 1;
        }
    }

    /// Before each element: the comma, then a newline and indentation when pretty-printing.
    fn element(&mut self, first: bool) {
        if !first {
            self.out.push(',');
        }
        self.newline();
    }

    fn newline(&mut self) {
        if let Some(depth) = self.pretty {
            self.out.push('\n');
            for _ in 0..depth {
                self.out.push_str("  ");
            }
        }
    }

    /// `{"variant":` before a tuple or struct variant's body; its `end` closes both levels.
    fn variant_prefix(&mut self, variant: &str) {
        self.open('{');
        self.newline();
        write_escaped(self.out, variant);
        self.out.push(':');
        if self.pretty.is_some() {
            self.out.push(' ');
        }
    }

    fn close(&mut self, bracket: char, empty: bool) {
        if let Some(depth) = &mut self.pretty {
            *depth -= 1;
        }
        if !empty {
            self.newline();
        }
        self.out.push(bracket);
    }
}

/// An open array or object: whether a member has been written yet decides the comma.
struct Compound<'w, 'o> {
    writer: &'w mut Writer<'o>,
    first: bool,
    close: char,
}

impl<'w, 'o> ser::Serializer for &'w mut Writer<'o> {
    type Ok = ();
    type Error = AzaJsonSerializeError;
    type SerializeSeq = Compound<'w, 'o>;
    type SerializeTuple = Compound<'w, 'o>;
    type SerializeTupleStruct = Compound<'w, 'o>;
    type SerializeTupleVariant = Compound<'w, 'o>;
    type SerializeMap = Compound<'w, 'o>;
    type SerializeStruct = Compound<'w, 'o>;
    type SerializeStructVariant = Compound<'w, 'o>;

    fn serialize_bool(self, v: bool) -> Result<(), Self::Error> {
        self.out.push_str(if v { "true" } else { "false" });
        Ok(())
    }
    fn serialize_i8(self, v: i8) -> Result<(), Self::Error> {
        self.serialize_i128(v.into())
    }
    fn serialize_i16(self, v: i16) -> Result<(), Self::Error> {
        self.serialize_i128(v.into())
    }
    fn serialize_i32(self, v: i32) -> Result<(), Self::Error> {
        self.serialize_i128(v.into())
    }
    fn serialize_i64(self, v: i64) -> Result<(), Self::Error> {
        self.serialize_i128(v.into())
    }
    fn serialize_i128(self, v: i128) -> Result<(), Self::Error> {
        write_integer(self.out, v < 0, v.unsigned_abs());
        Ok(())
    }
    fn serialize_u8(self, v: u8) -> Result<(), Self::Error> {
        self.serialize_u128(v.into())
    }
    fn serialize_u16(self, v: u16) -> Result<(), Self::Error> {
        self.serialize_u128(v.into())
    }
    fn serialize_u32(self, v: u32) -> Result<(), Self::Error> {
        self.serialize_u128(v.into())
    }
    fn serialize_u64(self, v: u64) -> Result<(), Self::Error> {
        self.serialize_u128(v.into())
    }
    fn serialize_u128(self, v: u128) -> Result<(), Self::Error> {
        write_integer(self.out, false, v);
        Ok(())
    }
    fn serialize_f32(self, v: f32) -> Result<(), Self::Error> {
        write_double(self.out, v);
        Ok(())
    }
    fn serialize_f64(self, v: f64) -> Result<(), Self::Error> {
        write_double(self.out, v);
        Ok(())
    }
    fn serialize_char(self, v: char) -> Result<(), Self::Error> {
        let mut buffer = [0u8; 4];
        write_escaped(self.out, v.encode_utf8(&mut buffer));
        Ok(())
    }
    fn serialize_str(self, v: &str) -> Result<(), Self::Error> {
        if core::mem::take(&mut self.raw) {
            self.out.push_str(v);
        } else {
            write_escaped(self.out, v);
        }
        Ok(())
    }
    fn serialize_bytes(self, v: &[u8]) -> Result<(), Self::Error> {
        // serde_json's spelling: an array of numbers.
        let mut seq = ser::Serializer::serialize_seq(self, Some(v.len()))?;
        for byte in v {
            ser::SerializeSeq::serialize_element(&mut seq, byte)?;
        }
        ser::SerializeSeq::end(seq)
    }
    fn serialize_none(self) -> Result<(), Self::Error> {
        self.serialize_unit()
    }
    fn serialize_some<T: ?Sized + Serialize>(self, value: &T) -> Result<(), Self::Error> {
        value.serialize(self)
    }
    fn serialize_unit(self) -> Result<(), Self::Error> {
        self.out.push_str("null");
        Ok(())
    }
    fn serialize_unit_struct(self, _: &'static str) -> Result<(), Self::Error> {
        self.serialize_unit()
    }
    fn serialize_unit_variant(
        self,
        _: &'static str,
        _: u32,
        variant: &'static str,
    ) -> Result<(), Self::Error> {
        self.serialize_str(variant)
    }
    fn serialize_newtype_struct<T: ?Sized + Serialize>(
        self,
        name: &'static str,
        value: &T,
    ) -> Result<(), Self::Error> {
        // A number of a yy document: its source token, copied verbatim.
        if let Some(token) = own::number_token(value) {
            self.out.push_str(token);
            return Ok(());
        }
        // A yy container: the whole subtree by one walk (`write_yy`).
        if let Some(&Tree(doc, at)) = own::tree(value) {
            write_yy(self.out, self.pretty, doc, at);
            return Ok(());
        }
        #[cfg(feature = "edit")]
        if let Some(bytes) = own::room(value) {
            self.out.reserve(bytes);
        }
        self.raw = name == EXACT_TOKEN;
        let written = value.serialize(&mut *self);
        // Whatever else stood under that name leaves the next string alone.
        self.raw = false;
        written
    }
    fn serialize_newtype_variant<T: ?Sized + Serialize>(
        self,
        _: &'static str,
        _: u32,
        variant: &'static str,
        value: &T,
    ) -> Result<(), Self::Error> {
        let mut map = ser::Serializer::serialize_map(self, Some(1))?;
        ser::SerializeMap::serialize_entry(&mut map, variant, value)?;
        ser::SerializeMap::end(map)
    }
    fn serialize_seq(self, _: Option<usize>) -> Result<Self::SerializeSeq, Self::Error> {
        self.open('[');
        Ok(Compound {
            writer: self,
            first: true,
            close: ']',
        })
    }
    fn serialize_tuple(self, len: usize) -> Result<Self::SerializeTuple, Self::Error> {
        self.serialize_seq(Some(len))
    }
    fn serialize_tuple_struct(
        self,
        _: &'static str,
        len: usize,
    ) -> Result<Self::SerializeTupleStruct, Self::Error> {
        self.serialize_seq(Some(len))
    }
    fn serialize_tuple_variant(
        self,
        _: &'static str,
        _: u32,
        variant: &'static str,
        len: usize,
    ) -> Result<Self::SerializeTupleVariant, Self::Error> {
        self.variant_prefix(variant);
        self.serialize_seq(Some(len))
    }
    fn serialize_map(self, _: Option<usize>) -> Result<Self::SerializeMap, Self::Error> {
        self.open('{');
        Ok(Compound {
            writer: self,
            first: true,
            close: '}',
        })
    }
    fn serialize_struct(
        self,
        _: &'static str,
        len: usize,
    ) -> Result<Self::SerializeStruct, Self::Error> {
        self.serialize_map(Some(len))
    }
    fn serialize_struct_variant(
        self,
        _: &'static str,
        _: u32,
        variant: &'static str,
        len: usize,
    ) -> Result<Self::SerializeStructVariant, Self::Error> {
        self.variant_prefix(variant);
        self.serialize_map(Some(len))
    }
}

impl Compound<'_, '_> {
    fn end_compound(self) -> Result<(), AzaJsonSerializeError> {
        let empty = self.first;
        self.writer.close(self.close, empty);
        Ok(())
    }
}

impl ser::SerializeSeq for Compound<'_, '_> {
    type Ok = ();
    type Error = AzaJsonSerializeError;
    fn serialize_element<T: ?Sized + Serialize>(&mut self, value: &T) -> Result<(), Self::Error> {
        self.writer.element(self.first);
        self.first = false;
        value.serialize(&mut *self.writer)
    }
    fn end(self) -> Result<(), Self::Error> {
        self.end_compound()
    }
}

impl ser::SerializeTuple for Compound<'_, '_> {
    type Ok = ();
    type Error = AzaJsonSerializeError;
    fn serialize_element<T: ?Sized + Serialize>(&mut self, value: &T) -> Result<(), Self::Error> {
        ser::SerializeSeq::serialize_element(self, value)
    }
    fn end(self) -> Result<(), Self::Error> {
        self.end_compound()
    }
}

impl ser::SerializeTupleStruct for Compound<'_, '_> {
    type Ok = ();
    type Error = AzaJsonSerializeError;
    fn serialize_field<T: ?Sized + Serialize>(&mut self, value: &T) -> Result<(), Self::Error> {
        ser::SerializeSeq::serialize_element(self, value)
    }
    fn end(self) -> Result<(), Self::Error> {
        self.end_compound()
    }
}

impl ser::SerializeTupleVariant for Compound<'_, '_> {
    type Ok = ();
    type Error = AzaJsonSerializeError;
    fn serialize_field<T: ?Sized + Serialize>(&mut self, value: &T) -> Result<(), Self::Error> {
        ser::SerializeSeq::serialize_element(self, value)
    }
    fn end(self) -> Result<(), Self::Error> {
        // The inner array, then the outer object opened by `serialize_tuple_variant`.
        let empty = self.first;
        self.writer.close(']', empty);
        self.writer.close('}', false);
        Ok(())
    }
}

impl ser::SerializeMap for Compound<'_, '_> {
    type Ok = ();
    type Error = AzaJsonSerializeError;
    fn serialize_key<T: ?Sized + Serialize>(&mut self, key: &T) -> Result<(), Self::Error> {
        self.writer.element(self.first);
        self.first = false;
        key.serialize(KeyWriter {
            out: self.writer.out,
            json: true,
        })?;
        self.writer.out.push(':');
        if self.writer.pretty.is_some() {
            self.writer.out.push(' ');
        }
        Ok(())
    }
    fn serialize_value<T: ?Sized + Serialize>(&mut self, value: &T) -> Result<(), Self::Error> {
        value.serialize(&mut *self.writer)
    }
    fn end(self) -> Result<(), Self::Error> {
        self.end_compound()
    }
}

impl ser::SerializeStruct for Compound<'_, '_> {
    type Ok = ();
    type Error = AzaJsonSerializeError;
    fn serialize_field<T: ?Sized + Serialize>(
        &mut self,
        key: &'static str,
        value: &T,
    ) -> Result<(), Self::Error> {
        ser::SerializeMap::serialize_entry(self, key, value)
    }
    fn end(self) -> Result<(), Self::Error> {
        self.end_compound()
    }
}

impl ser::SerializeStructVariant for Compound<'_, '_> {
    type Ok = ();
    type Error = AzaJsonSerializeError;
    fn serialize_field<T: ?Sized + Serialize>(
        &mut self,
        key: &'static str,
        value: &T,
    ) -> Result<(), Self::Error> {
        ser::SerializeMap::serialize_entry(self, key, value)
    }
    fn end(self) -> Result<(), Self::Error> {
        let empty = self.first;
        self.writer.close('}', empty);
        self.writer.close('}', false);
        Ok(())
    }
}

/// Writes a map key as serde_json does: strings as they are, numbers, booleans and chars as their
/// text. `json` writes it quoted and escaped for JSON text; otherwise the raw key text is appended,
/// which `to_value` stores as the key itself.
struct KeyWriter<'o> {
    out: &'o mut String,
    json: bool,
}

fn key_error() -> AzaJsonSerializeError {
    AzaJsonSerializeError("a JSON object key must be a string, number, boolean or char".into())
}

macro_rules! quoted_key {
    ($($method:ident: $type:ty),*) => {$(
        fn $method(self, v: $type) -> Result<(), Self::Error> {
            if self.json {
                self.out.push('"');
            }
            ser::Serializer::$method(&mut Writer { out: &mut *self.out, pretty: None, raw: false }, v)?;
            if self.json {
                self.out.push('"');
            }
            Ok(())
        }
    )*};
}

impl ser::Serializer for KeyWriter<'_> {
    type Ok = ();
    type Error = AzaJsonSerializeError;
    type SerializeSeq = ser::Impossible<(), AzaJsonSerializeError>;
    type SerializeTuple = ser::Impossible<(), AzaJsonSerializeError>;
    type SerializeTupleStruct = ser::Impossible<(), AzaJsonSerializeError>;
    type SerializeTupleVariant = ser::Impossible<(), AzaJsonSerializeError>;
    type SerializeMap = ser::Impossible<(), AzaJsonSerializeError>;
    type SerializeStruct = ser::Impossible<(), AzaJsonSerializeError>;
    type SerializeStructVariant = ser::Impossible<(), AzaJsonSerializeError>;

    quoted_key!(
        serialize_bool: bool, serialize_i8: i8, serialize_i16: i16, serialize_i32: i32,
        serialize_i64: i64, serialize_i128: i128, serialize_u8: u8, serialize_u16: u16,
        serialize_u32: u32, serialize_u64: u64, serialize_u128: u128
    );
    fn serialize_f32(self, _: f32) -> Result<(), Self::Error> {
        Err(key_error())
    }
    fn serialize_f64(self, _: f64) -> Result<(), Self::Error> {
        Err(key_error())
    }
    fn serialize_char(self, v: char) -> Result<(), Self::Error> {
        let mut buffer = [0u8; 4];
        self.serialize_str(v.encode_utf8(&mut buffer))
    }
    fn serialize_str(self, v: &str) -> Result<(), Self::Error> {
        if self.json {
            write_escaped(self.out, v);
        } else {
            self.out.push_str(v);
        }
        Ok(())
    }
    fn serialize_bytes(self, _: &[u8]) -> Result<(), Self::Error> {
        Err(key_error())
    }
    fn serialize_none(self) -> Result<(), Self::Error> {
        Err(key_error())
    }
    fn serialize_some<T: ?Sized + Serialize>(self, value: &T) -> Result<(), Self::Error> {
        value.serialize(self)
    }
    fn serialize_unit(self) -> Result<(), Self::Error> {
        Err(key_error())
    }
    fn serialize_unit_struct(self, _: &'static str) -> Result<(), Self::Error> {
        Err(key_error())
    }
    fn serialize_unit_variant(
        self,
        _: &'static str,
        _: u32,
        variant: &'static str,
    ) -> Result<(), Self::Error> {
        self.serialize_str(variant)
    }
    fn serialize_newtype_struct<T: ?Sized + Serialize>(
        self,
        _: &'static str,
        value: &T,
    ) -> Result<(), Self::Error> {
        value.serialize(self)
    }
    fn serialize_newtype_variant<T: ?Sized + Serialize>(
        self,
        _: &'static str,
        _: u32,
        _: &'static str,
        _: &T,
    ) -> Result<(), Self::Error> {
        Err(key_error())
    }
    fn serialize_seq(self, _: Option<usize>) -> Result<Self::SerializeSeq, Self::Error> {
        Err(key_error())
    }
    fn serialize_tuple(self, _: usize) -> Result<Self::SerializeTuple, Self::Error> {
        Err(key_error())
    }
    fn serialize_tuple_struct(
        self,
        _: &'static str,
        _: usize,
    ) -> Result<Self::SerializeTupleStruct, Self::Error> {
        Err(key_error())
    }
    fn serialize_tuple_variant(
        self,
        _: &'static str,
        _: u32,
        _: &'static str,
        _: usize,
    ) -> Result<Self::SerializeTupleVariant, Self::Error> {
        Err(key_error())
    }
    fn serialize_map(self, _: Option<usize>) -> Result<Self::SerializeMap, Self::Error> {
        Err(key_error())
    }
    fn serialize_struct(
        self,
        _: &'static str,
        _: usize,
    ) -> Result<Self::SerializeStruct, Self::Error> {
        Err(key_error())
    }
    fn serialize_struct_variant(
        self,
        _: &'static str,
        _: u32,
        _: &'static str,
        _: usize,
    ) -> Result<Self::SerializeStructVariant, Self::Error> {
        Err(key_error())
    }
}

/// Recovered values write through serde: to this crate's writer, serde_json, or any format.
/// Exact numbers keep their digits (`EXACT_TOKEN`); a string holding a lone surrogate, which no
/// `str` can carry, becomes `MALFORMED_BYTE`, and `Undefined` (JavaScript leniency only) becomes `null`.
/// Use `stringify` to write a recovered value losslessly with a report of what JSON cannot spell.
/// Recursive per nesting level, as serde's model is; parsing bounds the depth (`max_depth`).
impl Serialize for AzaJson<'_> {
    fn serialize<S: ser::Serializer>(&self, serializer: S) -> Result<S::Ok, S::Error> {
        match self {
            Self::Null | Self::Undefined => serializer.serialize_unit(),
            Self::Bool(b) => serializer.serialize_bool(*b),
            // A recovered number is a double whatever the source spelled, so a whole one inside
            // i64 (or u64 for large positives) is handed over as the integer the source almost
            // always wrote: `7577` writes back as `7577`, not `7577.0`, and a 64-bit id past 2^53
            // as digits, not `505874728897085440.0`, which serde readers take back as a float.
            // Every whole double in those ranges IS that integer exactly. A source `97.0` writes
            // as `97`, the same value, as `JSON.stringify(JSON.parse(..))` does. `fract` needs
            // `std`; the saturating cast round trip is core-only and exact inside each range.
            Self::Number(AzaJsonNumber::Double(n))
                if n.abs() < 9_223_372_036_854_775_808.0
                    && (*n as i64) as f64 == *n
                    && *n != 0.0 =>
            {
                serializer.serialize_i64(*n as i64)
            }
            Self::Number(AzaJsonNumber::Double(n))
                if *n >= 9_223_372_036_854_775_808.0
                    && *n < 18_446_744_073_709_551_616.0
                    && (*n as u64) as f64 == *n =>
            {
                serializer.serialize_u64(*n as u64)
            }
            Self::Number(AzaJsonNumber::Double(n)) if *n == 0.0 && n.is_sign_positive() => {
                serializer.serialize_u8(0)
            }
            Self::Number(AzaJsonNumber::Double(n)) => serializer.serialize_f64(*n),
            Self::Number(AzaJsonNumber::Exact(digits)) => {
                serializer.serialize_newtype_struct(EXACT_TOKEN, digits.as_ref())
            }
            Self::String(text) => serialize_text(text, serializer),
            Self::Array(crate::value::AzaJsonArray(crate::document::view::Items(place)))
            | Self::Object(crate::value::AzaJsonObject(crate::document::view::Members(place))) => {
                let (doc, at, _) = place.open();
                YyNode(doc, at).serialize(serializer)
            }
        }
    }
}

/// A value of a yy document, written from the document itself: a number as its source token
/// ([`NumberToken`]), never parsed into a double and formatted again, which cost
/// `write-only:file/canada` half its instructions; a container by one preorder step per child. The
/// value written is exact, and only the spelling may differ from a double's (`1.50` stays `1.50`).
struct YyNode<'v>(&'v crate::yy::Doc, usize);

impl Serialize for YyNode<'_> {
    #[inline(always)]
    fn serialize<S: ser::Serializer>(&self, serializer: S) -> Result<S::Ok, S::Error> {
        use crate::yy::Kind;
        let Self(doc, at) = *self;
        match doc.kind(at) {
            Kind::Number => serializer.serialize_newtype_struct(OWN, &NumberToken(doc.number(at))),
            Kind::Str => match doc.text(at) {
                Some(text) => serializer.serialize_str(text),
                // A lone surrogate is written as `serialize_text` writes any.
                None => crate::document::view::yy_scalar(doc, at, crate::stored::Reads::default())
                    .serialize(serializer),
            },
            // A double of a built value: written as any double is.
            Kind::NonJson | Kind::Float => {
                crate::document::view::yy_scalar(doc, at, crate::stored::Reads::default())
                    .serialize(serializer)
            }
            Kind::Uint => serializer.serialize_u64(doc.number_bits(at)),
            Kind::Int => serializer.serialize_i64(doc.number_bits(at) as i64),
            Kind::Null => serializer.serialize_unit(),
            Kind::False => serializer.serialize_bool(false),
            Kind::True => serializer.serialize_bool(true),
            // Our writer writes a container whole (`write_yy`); other serializers read `Tree`'s
            // per-value path.
            Kind::Array | Kind::Object => serializer.serialize_newtype_struct(OWN, &Tree(doc, at)),
        }
    }
}

/// The newtype name a value goes under that our writer writes from the document (`own`). Only that
/// value's type says so; to every serializer the name means nothing.
pub(crate) const OWN: &str = "$partial_json_repair::own";

/// A yy container as other serializers read it, one serde call per value.
impl Serialize for Tree<'_> {
    fn serialize<S: ser::Serializer>(&self, serializer: S) -> Result<S::Ok, S::Error> {
        use crate::yy::Kind;
        use ser::{SerializeMap, SerializeSeq};
        let Self(doc, at) = *self;
        match doc.kind(at) {
            Kind::Array => {
                let mut seq = serializer.serialize_seq(Some(doc.len(at)))?;
                let mut child = at + 1;
                for _ in 0..doc.len(at) {
                    seq.serialize_element(&YyNode(doc, child))?;
                    child = doc.next(child);
                }
                seq.end()
            }
            Kind::Object => {
                let mut map = serializer.serialize_map(Some(doc.len(at)))?;
                let mut key = at + 1;
                for _ in 0..doc.len(at) {
                    map.serialize_key(&YyNode(doc, key))?;
                    map.serialize_value(&YyNode(doc, key + 1))?;
                    key = doc.next(key + 1);
                }
                map.end()
            }
            _ => YyNode(doc, at).serialize(serializer),
        }
    }
}

/// Writes the yy subtree at `root` straight into `out`, compact or pretty (`pretty`: the current
/// depth), by the document's own writer (`yy::Doc::write`); a string holding a lone surrogate and
/// a converted number take the general serializer.
fn write_yy(out: &mut String, pretty: Option<usize>, doc: &crate::yy::Doc, root: usize) {
    doc.write(out, pretty, root, |out, at| {
        let mut writer = Writer {
            out,
            pretty: None,
            raw: false,
        };
        // Our writer never fails.
        let _ = match doc.kind(at) == crate::yy::Kind::Str && doc.lone_surrogate(at) {
            true => serialize_text(
                &AzaJsonString::Wtf8(alloc::borrow::Cow::Borrowed(doc.bytes(at))),
                &mut writer,
            ),
            false => YyNode(doc, at).serialize(&mut writer),
        };
    });
}

/// What a serializer other than our writer gets for a yy number: the number that token
/// stands for (`number::proven`), so `serde_json` and others write a number, never a string.
impl Serialize for NumberToken<'_> {
    fn serialize<S: ser::Serializer>(&self, serializer: S) -> Result<S::Ok, S::Error> {
        AzaJson::Number(crate::number::proven(self.0)).serialize(serializer)
    }
}

impl Serialize for AzaJsonDocument<'_> {
    fn serialize<S: ser::Serializer>(&self, serializer: S) -> Result<S::Ok, S::Error> {
        self.root().serialize(serializer)
    }
}

pub(crate) struct Text<'t, 'a>(pub(crate) &'t AzaJsonString<'a>);

impl Serialize for Text<'_, '_> {
    fn serialize<S: ser::Serializer>(&self, serializer: S) -> Result<S::Ok, S::Error> {
        serialize_text(self.0, serializer)
    }
}

fn serialize_text<S: ser::Serializer>(
    text: &AzaJsonString<'_>,
    serializer: S,
) -> Result<S::Ok, S::Error> {
    serializer.serialize_str(&text.lossy_text())
}

/// `serde_json::to_value`'s call: `value` as a recovered-value document, built directly through
/// [`crate::AzaJsonBuilder`] with no JSON text in between. Integers beyond a double's exact range
/// (±2^53) and exact-number tokens become exact numbers, so no digit is rounded. Map keys follow
/// the writer's rule (strings, numbers, booleans, chars). A repeated key keeps its first position
/// and takes the last value, as the builder does.
///
/// # Errors
/// [`AzaJsonSerializeError`] for a map key of another type, or the impl's own error.
pub fn to_value<T: ?Sized + Serialize>(
    value: &T,
) -> Result<AzaJsonDocument<'static>, AzaJsonSerializeError> {
    let mut build = Build {
        builder: crate::AzaJsonBuilder::default(),
        raw: false,
    };
    value.serialize(&mut build)?;
    // Every serialize call adds exactly one root value, so `finish` has one to return.
    build
        .builder
        .finish()
        .ok_or_else(|| AzaJsonSerializeError("the value added nothing".into()))
}

struct Build {
    builder: crate::AzaJsonBuilder<'static>,
    /// The next string is an exact number's digits (`EXACT_TOKEN`).
    raw: bool,
}

impl Build {
    fn leaf(&mut self, value: AzaJson<'static>) -> Result<(), AzaJsonSerializeError> {
        self.builder.value(value);
        Ok(())
    }

    fn integer(&mut self, negative: bool, magnitude: u128) -> Result<(), AzaJsonSerializeError> {
        // Doubles hold every integer up to 2^53 exactly; past it the digits are kept as written.
        const EXACT_DOUBLE: u128 = 1 << 53;
        if magnitude <= EXACT_DOUBLE {
            let double = magnitude as f64;
            return self.leaf(AzaJson::Number(AzaJsonNumber::Double(if negative {
                -double
            } else {
                double
            })));
        }
        // Past 2^53 the parser's own classifier decides, so `to_value` answers exactly what parsing
        // the written digits answers: a double where it holds the value (2^127 does), else exact.
        let mut digits = String::new();
        write_integer(&mut digits, negative, magnitude);
        let number = crate::number::rfc_number(digits.as_bytes()).map_or_else(
            || AzaJsonNumber::Exact(digits.clone().into()),
            |number| number.value(&digits, false),
        );
        self.leaf(AzaJson::Number(number))
    }

    /// Opens `{"variant":` for a tuple or struct variant; `end` closes both levels.
    fn variant(&mut self, variant: &'static str) {
        self.builder.open_object();
        self.builder.key(AzaJsonString::from(variant));
    }
}

/// An open container in [`Build`]; `levels` is how many `close` calls end it (two for a variant).
struct BuildCompound<'b> {
    build: &'b mut Build,
    levels: u8,
}

impl BuildCompound<'_> {
    fn end_levels(self) -> Result<(), AzaJsonSerializeError> {
        for _ in 0..self.levels {
            self.build.builder.close();
        }
        Ok(())
    }
}

impl<'b> ser::Serializer for &'b mut Build {
    type Ok = ();
    type Error = AzaJsonSerializeError;
    type SerializeSeq = BuildCompound<'b>;
    type SerializeTuple = BuildCompound<'b>;
    type SerializeTupleStruct = BuildCompound<'b>;
    type SerializeTupleVariant = BuildCompound<'b>;
    type SerializeMap = BuildCompound<'b>;
    type SerializeStruct = BuildCompound<'b>;
    type SerializeStructVariant = BuildCompound<'b>;

    fn serialize_bool(self, v: bool) -> Result<(), Self::Error> {
        self.leaf(AzaJson::Bool(v))
    }
    fn serialize_i8(self, v: i8) -> Result<(), Self::Error> {
        self.serialize_i128(v.into())
    }
    fn serialize_i16(self, v: i16) -> Result<(), Self::Error> {
        self.serialize_i128(v.into())
    }
    fn serialize_i32(self, v: i32) -> Result<(), Self::Error> {
        self.serialize_i128(v.into())
    }
    fn serialize_i64(self, v: i64) -> Result<(), Self::Error> {
        self.serialize_i128(v.into())
    }
    fn serialize_i128(self, v: i128) -> Result<(), Self::Error> {
        self.integer(v < 0, v.unsigned_abs())
    }
    fn serialize_u8(self, v: u8) -> Result<(), Self::Error> {
        self.serialize_u128(v.into())
    }
    fn serialize_u16(self, v: u16) -> Result<(), Self::Error> {
        self.serialize_u128(v.into())
    }
    fn serialize_u32(self, v: u32) -> Result<(), Self::Error> {
        self.serialize_u128(v.into())
    }
    fn serialize_u64(self, v: u64) -> Result<(), Self::Error> {
        self.serialize_u128(v.into())
    }
    fn serialize_u128(self, v: u128) -> Result<(), Self::Error> {
        self.integer(false, v)
    }
    fn serialize_f32(self, v: f32) -> Result<(), Self::Error> {
        // The double of its shortest text, as reading what our writer writes gives it.
        let shortest = v
            .is_finite()
            .then(|| zmij::Buffer::new().format_finite(v).parse().ok())
            .flatten();
        self.serialize_f64(shortest.unwrap_or_else(|| v.into()))
    }
    fn serialize_f64(self, v: f64) -> Result<(), Self::Error> {
        self.leaf(AzaJson::Number(AzaJsonNumber::Double(v)))
    }
    fn serialize_char(self, v: char) -> Result<(), Self::Error> {
        self.leaf(AzaJson::String(AzaJsonString::from(String::from(v))))
    }
    fn serialize_str(self, v: &str) -> Result<(), Self::Error> {
        let owned = String::from(v);
        if core::mem::take(&mut self.raw) {
            self.leaf(AzaJson::Number(AzaJsonNumber::Exact(owned.into())))
        } else {
            self.leaf(AzaJson::String(AzaJsonString::from(owned)))
        }
    }
    fn serialize_bytes(self, v: &[u8]) -> Result<(), Self::Error> {
        let mut seq = ser::Serializer::serialize_seq(self, Some(v.len()))?;
        for byte in v {
            ser::SerializeSeq::serialize_element(&mut seq, byte)?;
        }
        ser::SerializeSeq::end(seq)
    }
    fn serialize_none(self) -> Result<(), Self::Error> {
        self.serialize_unit()
    }
    fn serialize_some<T: ?Sized + Serialize>(self, value: &T) -> Result<(), Self::Error> {
        value.serialize(self)
    }
    fn serialize_unit(self) -> Result<(), Self::Error> {
        self.leaf(AzaJson::Null)
    }
    fn serialize_unit_struct(self, _: &'static str) -> Result<(), Self::Error> {
        self.serialize_unit()
    }
    fn serialize_unit_variant(
        self,
        _: &'static str,
        _: u32,
        variant: &'static str,
    ) -> Result<(), Self::Error> {
        self.serialize_str(variant)
    }
    fn serialize_newtype_struct<T: ?Sized + Serialize>(
        self,
        name: &'static str,
        value: &T,
    ) -> Result<(), Self::Error> {
        self.raw = name == EXACT_TOKEN;
        let written = value.serialize(&mut *self);
        self.raw = false;
        written
    }
    fn serialize_newtype_variant<T: ?Sized + Serialize>(
        self,
        _: &'static str,
        _: u32,
        variant: &'static str,
        value: &T,
    ) -> Result<(), Self::Error> {
        self.variant(variant);
        value.serialize(&mut *self)?;
        self.builder.close();
        Ok(())
    }
    fn serialize_seq(self, _: Option<usize>) -> Result<Self::SerializeSeq, Self::Error> {
        self.builder.open_array();
        Ok(BuildCompound {
            build: self,
            levels: 1,
        })
    }
    fn serialize_tuple(self, len: usize) -> Result<Self::SerializeTuple, Self::Error> {
        self.serialize_seq(Some(len))
    }
    fn serialize_tuple_struct(
        self,
        _: &'static str,
        len: usize,
    ) -> Result<Self::SerializeTupleStruct, Self::Error> {
        self.serialize_seq(Some(len))
    }
    fn serialize_tuple_variant(
        self,
        _: &'static str,
        _: u32,
        variant: &'static str,
        _: usize,
    ) -> Result<Self::SerializeTupleVariant, Self::Error> {
        self.variant(variant);
        self.builder.open_array();
        Ok(BuildCompound {
            build: self,
            levels: 2,
        })
    }
    fn serialize_map(self, _: Option<usize>) -> Result<Self::SerializeMap, Self::Error> {
        self.builder.open_object();
        Ok(BuildCompound {
            build: self,
            levels: 1,
        })
    }
    fn serialize_struct(
        self,
        _: &'static str,
        len: usize,
    ) -> Result<Self::SerializeStruct, Self::Error> {
        self.serialize_map(Some(len))
    }
    fn serialize_struct_variant(
        self,
        _: &'static str,
        _: u32,
        variant: &'static str,
        _: usize,
    ) -> Result<Self::SerializeStructVariant, Self::Error> {
        self.variant(variant);
        self.builder.open_object();
        Ok(BuildCompound {
            build: self,
            levels: 2,
        })
    }
}

impl BuildCompound<'_> {
    fn element<T: ?Sized + Serialize>(&mut self, value: &T) -> Result<(), AzaJsonSerializeError> {
        value.serialize(&mut *self.build)
    }

    fn key<T: ?Sized + Serialize>(&mut self, key: &T) -> Result<(), AzaJsonSerializeError> {
        let mut text = String::new();
        key.serialize(KeyWriter {
            out: &mut text,
            json: false,
        })?;
        self.build.builder.key(AzaJsonString::from(text));
        Ok(())
    }
}

impl ser::SerializeSeq for BuildCompound<'_> {
    type Ok = ();
    type Error = AzaJsonSerializeError;
    fn serialize_element<T: ?Sized + Serialize>(&mut self, value: &T) -> Result<(), Self::Error> {
        self.element(value)
    }
    fn end(self) -> Result<(), Self::Error> {
        self.end_levels()
    }
}

impl ser::SerializeTuple for BuildCompound<'_> {
    type Ok = ();
    type Error = AzaJsonSerializeError;
    fn serialize_element<T: ?Sized + Serialize>(&mut self, value: &T) -> Result<(), Self::Error> {
        self.element(value)
    }
    fn end(self) -> Result<(), Self::Error> {
        self.end_levels()
    }
}

impl ser::SerializeTupleStruct for BuildCompound<'_> {
    type Ok = ();
    type Error = AzaJsonSerializeError;
    fn serialize_field<T: ?Sized + Serialize>(&mut self, value: &T) -> Result<(), Self::Error> {
        self.element(value)
    }
    fn end(self) -> Result<(), Self::Error> {
        self.end_levels()
    }
}

impl ser::SerializeTupleVariant for BuildCompound<'_> {
    type Ok = ();
    type Error = AzaJsonSerializeError;
    fn serialize_field<T: ?Sized + Serialize>(&mut self, value: &T) -> Result<(), Self::Error> {
        self.element(value)
    }
    fn end(self) -> Result<(), Self::Error> {
        self.end_levels()
    }
}

impl ser::SerializeMap for BuildCompound<'_> {
    type Ok = ();
    type Error = AzaJsonSerializeError;
    fn serialize_key<T: ?Sized + Serialize>(&mut self, key: &T) -> Result<(), Self::Error> {
        self.key(key)
    }
    fn serialize_value<T: ?Sized + Serialize>(&mut self, value: &T) -> Result<(), Self::Error> {
        self.element(value)
    }
    fn end(self) -> Result<(), Self::Error> {
        self.end_levels()
    }
}

impl ser::SerializeStruct for BuildCompound<'_> {
    type Ok = ();
    type Error = AzaJsonSerializeError;
    fn serialize_field<T: ?Sized + Serialize>(
        &mut self,
        key: &'static str,
        value: &T,
    ) -> Result<(), Self::Error> {
        self.build.builder.key(AzaJsonString::from(key));
        self.element(value)
    }
    fn end(self) -> Result<(), Self::Error> {
        self.end_levels()
    }
}

impl ser::SerializeStructVariant for BuildCompound<'_> {
    type Ok = ();
    type Error = AzaJsonSerializeError;
    fn serialize_field<T: ?Sized + Serialize>(
        &mut self,
        key: &'static str,
        value: &T,
    ) -> Result<(), Self::Error> {
        self.build.builder.key(AzaJsonString::from(key));
        self.element(value)
    }
    fn end(self) -> Result<(), Self::Error> {
        self.end_levels()
    }
}

/// Converts any self-describing serde format (serde_json's `Value`, another format's reader) into a
/// Document, for a caller holding data in another JSON library or format. Each value is handed to
/// the same builder `to_value` writes through, so numbers past 2^53 and strings are decided exactly
/// as `to_value` decides them. Depth follows the source deserializer, which bounds its own nesting.
impl<'de> serde::Deserialize<'de> for AzaJsonDocument<'static> {
    fn deserialize<D: serde::Deserializer<'de>>(deserializer: D) -> Result<Self, D::Error> {
        let mut build = Build {
            builder: crate::AzaJsonBuilder::default(),
            raw: false,
        };
        let digits = gives_digits::<D::Error>();
        ask(deserializer, Visit(&mut build, digits))?;
        build
            .builder
            .finish()
            .ok_or_else(|| serde::de::Error::custom("the value added nothing"))
    }
}

/// One value, written into the shared builder; a seed so nested values reach the same builder. The
/// flag: the bytes met here are a number's digits (`de::number::ask`).
struct Visit<'b>(&'b mut Build, bool);

impl<'de> serde::de::DeserializeSeed<'de> for Visit<'_> {
    type Value = ();
    fn deserialize<D: serde::Deserializer<'de>>(self, deserializer: D) -> Result<(), D::Error> {
        ask(deserializer, self)
    }
}

/// A map key, which serde formats deliver as a string.
struct VisitKey<'b>(&'b mut Build);

impl<'de> serde::de::DeserializeSeed<'de> for VisitKey<'_> {
    type Value = ();
    fn deserialize<D: serde::Deserializer<'de>>(self, deserializer: D) -> Result<(), D::Error> {
        deserializer.deserialize_str(self)
    }
}

impl serde::de::Visitor<'_> for VisitKey<'_> {
    type Value = ();
    fn expecting(&self, f: &mut core::fmt::Formatter<'_>) -> core::fmt::Result {
        f.write_str("a string key")
    }
    fn visit_str<E: serde::de::Error>(self, v: &str) -> Result<(), E> {
        self.0.builder.key(AzaJsonString::from(String::from(v)));
        Ok(())
    }
}

/// Forwards a serializer failure (none happens for these calls today) as the format's error.
fn forward<E: serde::de::Error>(result: Result<(), AzaJsonSerializeError>) -> Result<(), E> {
    result.map_err(E::custom)
}

impl<'de> serde::de::Visitor<'de> for Visit<'_> {
    type Value = ();
    fn expecting(&self, f: &mut core::fmt::Formatter<'_>) -> core::fmt::Result {
        f.write_str("any JSON value")
    }
    fn visit_bool<E: serde::de::Error>(self, v: bool) -> Result<(), E> {
        forward(ser::Serializer::serialize_bool(self.0, v))
    }
    fn visit_i64<E: serde::de::Error>(self, v: i64) -> Result<(), E> {
        forward(ser::Serializer::serialize_i64(self.0, v))
    }
    fn visit_i128<E: serde::de::Error>(self, v: i128) -> Result<(), E> {
        forward(ser::Serializer::serialize_i128(self.0, v))
    }
    fn visit_u64<E: serde::de::Error>(self, v: u64) -> Result<(), E> {
        forward(ser::Serializer::serialize_u64(self.0, v))
    }
    fn visit_u128<E: serde::de::Error>(self, v: u128) -> Result<(), E> {
        forward(ser::Serializer::serialize_u128(self.0, v))
    }
    fn visit_f64<E: serde::de::Error>(self, v: f64) -> Result<(), E> {
        forward(ser::Serializer::serialize_f64(self.0, v))
    }
    fn visit_str<E: serde::de::Error>(self, v: &str) -> Result<(), E> {
        forward(ser::Serializer::serialize_str(self.0, v))
    }
    fn visit_unit<E: serde::de::Error>(self) -> Result<(), E> {
        forward(ser::Serializer::serialize_unit(self.0))
    }
    fn visit_none<E: serde::de::Error>(self) -> Result<(), E> {
        self.visit_unit()
    }
    fn visit_some<D: serde::Deserializer<'de>>(self, deserializer: D) -> Result<(), D::Error> {
        ask(deserializer, self)
    }
    fn visit_newtype_struct<D: serde::Deserializer<'de>>(
        self,
        deserializer: D,
    ) -> Result<(), D::Error> {
        deserializer.deserialize_any(self)
    }
    fn visit_bytes<E: serde::de::Error>(self, v: &[u8]) -> Result<(), E> {
        match partial_json_repair_kernels::utf8_text(v) {
            Some(digits) if self.1 => forward((self.0).leaf(AzaJson::Number(
                AzaJsonNumber::Exact(String::from(digits).into()),
            ))),
            _ => Err(E::invalid_type(serde::de::Unexpected::Bytes(v), &self)),
        }
    }
    fn visit_seq<A: serde::de::SeqAccess<'de>>(self, mut seq: A) -> Result<(), A::Error> {
        self.0.builder.open_array();
        while seq
            .next_element_seed(Visit(&mut *self.0, self.1))?
            .is_some()
        {}
        self.0.builder.close();
        Ok(())
    }
    fn visit_map<A: serde::de::MapAccess<'de>>(self, mut map: A) -> Result<(), A::Error> {
        self.0.builder.open_object();
        while map.next_key_seed(VisitKey(&mut *self.0))?.is_some() {
            map.next_value_seed(Visit(&mut *self.0, self.1))?;
        }
        self.0.builder.close();
        Ok(())
    }
}

/// A JSON value kept as text, for a field the caller passes through or decodes later (serde_json's
/// `RawValue`): decoding writes whatever value stood there as JSON text, and serializing parses
/// that text and writes its value, so any serde format reads and writes it as the value itself.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct AzaJsonRaw<'a>(alloc::borrow::Cow<'a, str>);

impl<'a> AzaJsonRaw<'a> {
    /// The value's JSON text.
    #[must_use]
    pub fn text(&self) -> &str {
        &self.0
    }

    /// The value, decoded now. The text is JSON this type wrote or was given as JSON, so a failed
    /// parse means the caller built it from text that was not JSON.
    ///
    /// # Errors
    /// The parse failure, when the text is not one JSON value.
    pub fn parse(&self) -> Result<AzaJsonDocument<'_>, crate::AzaJsonTypedFailure<'_>> {
        crate::from_str(&self.0)
    }

    /// Text the caller vouches is one JSON value; [`Self::parse`] reports it if not.
    #[must_use]
    pub fn from_json(text: impl Into<alloc::borrow::Cow<'a, str>>) -> Self {
        Self(text.into())
    }
}

impl<'de> serde::Deserialize<'de> for AzaJsonRaw<'static> {
    fn deserialize<D: serde::Deserializer<'de>>(deserializer: D) -> Result<Self, D::Error> {
        let value = <AzaJsonDocument<'static> as serde::Deserialize>::deserialize(deserializer)?;
        to_string(&value)
            .map(|text| Self(alloc::borrow::Cow::Owned(text)))
            .map_err(serde::de::Error::custom)
    }
}

impl Serialize for AzaJsonRaw<'_> {
    fn serialize<S: ser::Serializer>(&self, serializer: S) -> Result<S::Ok, S::Error> {
        self.parse()
            .map_err(|failure| ser::Error::custom(failure.to_string()))?
            .serialize(serializer)
    }
}

#[cfg(test)]
mod document_write_tests {
    use crate::AzaJsonParser;
    use crate::value::canonical_of;

    const INPUTS: &[&str] = &[
        r#"{"a":1.50,"b":[1E5,-0.0,0,-12,3.14159265358979323846,1e400,9007199254740993],"c":"x\"\\\n\u0001é ","d":{"e":[[],{}],"f":null,"g":true}}"#,
        r#"[1.0,2.50e-3,"s",{"k":[1,2,{"z":1.10}]}]"#,
        r#"{"deep":[[[[{"x":[1.25]}]]]]}"#,
    ];

    /// A document either reader built is written with each number's source token and re-reads as the
    /// same value; a foreign
    /// serializer still gets numbers. Red when the verbatim path is not taken (`1.50` becomes `1.5`)
    /// or when a foreign serializer sees strings.
    #[test]
    fn a_document_writes_number_tokens_verbatim_and_the_same_value() {
        let parser = AzaJsonParser::default();
        // Recovery builds this document; the clean loop's is compared with it below.
        crate::parse::YY_OFF.with(|off| off.set(true));
        for input in INPUTS {
            let parsed = parser.parse(*input).expect("clean input").value;
            let mut ours = alloc::string::String::new();
            crate::to_string_into(&parsed.root(), &mut ours).expect("writes");
            // The same value as the input, read back.
            let back = parser.parse(ours.as_str()).expect("valid JSON").value;
            assert_eq!(
                canonical_of(&back.root()),
                canonical_of(&parsed.root()),
                "{ours}"
            );
            // Foreign serializer: numbers stay numbers.
            let foreign = serde_json::to_string(&parsed.root()).expect("serde_json writes");
            assert!(
                !foreign.contains("\"1.5"),
                "a number became a string: {foreign}"
            );
        }
        let parsed = parser.parse(INPUTS[0]).expect("clean").value;
        let mut ours = alloc::string::String::new();
        crate::to_string_into(&parsed.root(), &mut ours).expect("writes");
        assert!(
            ours.contains("\"a\":1.50,") && ours.contains("1E5"),
            "verbatim tokens: {ours}"
        );
        crate::parse::YY_OFF.with(|off| off.set(false));
        // The clean loop's document writes the same tokens, and every input reads back the same.
        for input in INPUTS {
            let parsed = parser.parse(*input).expect("clean input").value;
            let mut yy = alloc::string::String::new();
            crate::to_string_into(&parsed.root(), &mut yy).expect("writes");
            let back = parser.parse(yy.as_str()).expect("valid JSON").value;
            assert_eq!(
                canonical_of(&back.root()),
                canonical_of(&parsed.root()),
                "{yy}"
            );
        }
        let parsed = parser.parse(INPUTS[0]).expect("clean").value;
        let mut yy = alloc::string::String::new();
        crate::to_string_into(&parsed.root(), &mut yy).expect("writes");
        assert_eq!(yy, ours, "both readers' documents write the same text");
        // Compact and pretty text are the same byte for byte whichever reader built the document,
        // nested and empty containers included.
        for input in INPUTS.iter().chain(&[
            "[[],{},[[1,{\"a\":[]}]],{\"k\":{\"j\":[true,null]}}]",
            "\"top\"",
            "[\"\\ud800x\"]",
        ]) {
            let yy = parser.parse(*input).expect("clean").value;
            crate::parse::YY_OFF.with(|off| off.set(true));
            let recovered = parser.parse(*input).expect("clean").value;
            crate::parse::YY_OFF.with(|off| off.set(false));
            assert_eq!(
                crate::to_string(&yy.root()).unwrap(),
                crate::to_string(&recovered.root()).unwrap(),
                "{input}"
            );
            assert_eq!(
                crate::to_string_pretty(&yy.root()).unwrap(),
                crate::to_string_pretty(&recovered.root()).unwrap(),
                "{input}"
            );
        }
    }

    /// The text of a small value of a large document takes the room of that value: a caller who keeps
    /// one string for each record otherwise keeps the size of the document with every one.
    #[test]
    fn a_small_value_of_a_large_document_is_written_into_small_room() {
        use alloc::{format, string::String, vec::Vec};
        let records = [
            r#"{"id":7,"tags":["a\nb","é"],"at":{"x":1.50}}"#,
            "[[[[]]],{},null,true,[false]]",
            r#"[true,[{"k":null},"end"],false]"#,
        ];
        let wide = "x".repeat(100_000);
        let input = format!(r#"["{wide}",{},"{wide}"]"#, records.join(","));
        for recovered in [false, true] {
            crate::parse::YY_OFF.with(|off| off.set(recovered));
            let read = AzaJsonParser::default()
                .parse(&*input)
                .expect("clean")
                .value;
            crate::parse::YY_OFF.with(|off| off.set(false));
            let root = read.root();
            let texts: Vec<String> = (1..=records.len())
                .map(|at| crate::to_string(&root.item(at).expect("a record")).expect("writes"))
                .collect();
            assert_eq!(texts, records);
            for text in &texts {
                assert!(text.capacity() < 1000, "{} for {text}", text.capacity());
            }
        }
    }

    /// A long text with a few escapes, as a model answers with, takes about its own length: each byte
    /// may take six, and room for that was kept with every text.
    #[test]
    fn a_long_text_with_few_escapes_is_written_into_its_own_room() {
        let text = "a line of an answer\n".repeat(1000);
        let alone = crate::to_string(&text).expect("writes");
        let read = AzaJsonParser::default()
            .parse(&*alone)
            .expect("clean")
            .value;
        let whole = crate::to_string(&read.root()).expect("writes");
        let member = alloc::format!("[1,{{\"a\":{alone}}}]");
        let list = AzaJsonParser::default()
            .parse(&*member)
            .expect("clean")
            .value;
        let record = crate::to_string(&list.root().item(1).expect("a record")).expect("writes");
        assert_eq!(alone, serde_json::to_string(&text).unwrap());
        assert_eq!(whole, alone);
        assert_eq!(member, alloc::format!("[1,{record}]"));
        for written in [&alone, &whole, &record] {
            let room = written.capacity();
            assert!(room <= 2 * written.len(), "{room} for {}", written.len());
        }
    }
}
