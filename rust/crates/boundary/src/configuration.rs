//! Decodes one validated host configuration into the parser state that owns it.
//!
//! The configuration crosses as ONE fixed `#[repr(C)]` header ([`WireOptions`]) followed by an arena
//! holding the variable-length lists its spans point at. Why this shape (native-boundary study, Bun
//! 1.4.5): a fixed struct configures in 7-9 ns against about 754 ns for JSON read by name, and its
//! layout is GENERATED from this definition into the TypeScript encoder
//! (`rust/js-adapters/src/engine-options.generated.ts`, checked current by
//! `generated_encoder_is_current`). The encoder checks non-default host keys against the
//! generated fields at runtime. A refused key leaves this call untested. A group switch
//! can also select individual repair bits, so check the direct parser before inferring a gap.
//!
//! Field names are TypeScript's resolved option keys in snake case, so the generator maps names by
//! case conversion alone, with no hand table to drift. [`decode`] destructures the header with no
//! `..`: a field added here and not read into [`AzaJsonParser`] fails the build.

use alloc::string::String;
use alloc::vec::Vec;
use core::num::NonZeroUsize;

use partial_json_repair::{
    AzaJsonDangerousKeyPolicy, AzaJsonDiagnosticsMode, AzaJsonKeyPattern, AzaJsonParser,
    AzaJsonPathSegment, AzaJsonRecoverSwitches, AzaJsonSelectorPath, AzaJsonString,
    AzaJsonSwitchableRepair, AzaJsonValueTest,
};

pub(crate) struct Configuration {
    pub(crate) parser: AzaJsonParser,
    pub(crate) select: Option<Vec<AzaJsonSelectorPath<'static>>>,
    pub(crate) occurrences: bool,
}

/// Where a variable-length value sits in the arena after the header: `len` bytes from `offset`,
/// counted from the arena's first byte. The bytes hold the list encodings [`Reader`] reads.
#[repr(C)]
#[derive(Clone, Copy)]
pub(crate) struct Span {
    pub(crate) offset: u32,
    pub(crate) len: u32,
}

/// The fixed part of one host configuration. Every field is a TypeScript resolved option key in
/// snake case (the generator relies on it); limits are `u64` with `u64::MAX` for "no limit" (the
/// host's `Infinity`); policies are `u8` tags whose values the generator prints beside the field.
/// A host option can be handled outside this header. Only fields here cross directly.
///
/// Declared through `wire_options!` so the struct and the field table the generator prints
/// (`WIRE_FIELDS`: name, offset, type) come from ONE list: a hand-kept second list of the fields is
/// exactly the drift this layout exists to remove.
macro_rules! wire_options {
    ($($(#[$meta:meta])* $name:ident: $ty:ident,)*) => {
        #[repr(C)]
        #[derive(Clone, Copy)]
        pub(crate) struct WireOptions { $($(#[$meta])* pub(crate) $name: $ty,)* }
        #[cfg(test)]
        const WIRE_FIELDS: &[(&str, usize, &str)] =
            &[$((stringify!($name), core::mem::offset_of!(WireOptions, $name), stringify!($ty)),)*];
        impl WireOptions {
            /// Reads each field at its own `offset_of!` position: safe code (the crate forbids
            /// `unsafe`), and the offsets are the ones the generator prints, so host and decoder agree.
            fn read(header: &[u8]) -> Self {
                Self { $($name: <$ty as WireField>::read(&header[core::mem::offset_of!(WireOptions, $name)..]),)* }
            }
            #[cfg(test)]
            fn write(&self, out: &mut [u8]) {
                $(self.$name.write(&mut out[core::mem::offset_of!(WireOptions, $name)..]);)*
            }
        }
    };
}

/// The settings fixed by the binding. Generate the list and the parser values together
/// so a direct Rust choice cannot be mistaken for a configurable wire field. The parser literal has
/// no `..`, so a new `AzaJsonParser` option fails the build until it gets a wire field or a line here.
macro_rules! rust_only {
    ($($name:ident: $ty:ty = $value:expr,)*) => {
        struct RustOnly { $($name: $ty,)* }
        const RUST_ONLY: fn() -> RustOnly = || RustOnly { $($name: $value,)* };
        #[cfg(test)]
        const RUST_ONLY_NAMES: &[&str] = &[$(stringify!($name),)*];
    };
}

rust_only! {
    // JavaScript objects hold one member per key, so the binding answers as the TypeScript package does.
    duplicate_keys: partial_json_repair::AzaJsonDuplicateKeys = partial_json_repair::AzaJsonDuplicateKeys::Resolve,
    // No host passes it, so a foreign call parses untagged.
    for_writing: bool = false,
    // A JavaScript number is converted once by the host whatever the parse did.
    numbers: partial_json_repair::AzaJsonNumbers = partial_json_repair::AzaJsonNumbers::WHEN_READ,
}

/// One header field's little-endian byte form; `read` gets a slice starting at the field.
trait WireField {
    fn read(at: &[u8]) -> Self;
    #[cfg(test)]
    fn write(&self, at: &mut [u8]);
}
impl WireField for u64 {
    fn read(at: &[u8]) -> Self {
        let mut bytes = [0; 8];
        bytes.copy_from_slice(&at[..8]);
        u64::from_le_bytes(bytes)
    }
    #[cfg(test)]
    fn write(&self, at: &mut [u8]) {
        at[..8].copy_from_slice(&self.to_le_bytes());
    }
}
impl WireField for u32 {
    fn read(at: &[u8]) -> Self {
        let mut bytes = [0; 4];
        bytes.copy_from_slice(&at[..4]);
        u32::from_le_bytes(bytes)
    }
    #[cfg(test)]
    fn write(&self, at: &mut [u8]) {
        at[..4].copy_from_slice(&self.to_le_bytes());
    }
}
impl WireField for u8 {
    fn read(at: &[u8]) -> Self {
        at[0]
    }
    #[cfg(test)]
    fn write(&self, at: &mut [u8]) {
        at[0] = *self;
    }
}
impl WireField for Span {
    fn read(at: &[u8]) -> Self {
        Self {
            offset: u32::read(at),
            len: u32::read(&at[4..]),
        }
    }
    #[cfg(test)]
    fn write(&self, at: &mut [u8]) {
        self.offset.write(at);
        self.len.write(&mut at[4..]);
    }
}
wire_options! {
    max_depth: u64,
    max_errors: u64,
    diagnostics_max_entries: u64,
    max_buffer: u64,
    max_scalar: u64,
    max_retained: u64,
    /// Bit `k` set: the switchable repair kind with discriminant `k` is accepted (bits printed by
    /// the generator from [`AzaJsonSwitchableRepair::ALL`], never typed by hand).
    recover: u64,
    custom_dangerous_keys: Span,
    required_keys: Span,
    selection_skip: Span,
    /// Read only when `selection_present` is 1: an empty selection and no selection differ.
    selection_select: Span,
    cut_suffix: Span,
    /// 0 off, 1 on, 2 all.
    diagnostics: u8,
    /// 0 keep, 1 drop, 2 reject.
    on_dangerous_key: u8,
    locations: u8,
    null_prototype: u8,
    exact_numbers: u8,
    object_only: u8,
    repair_broken: u8,
    occurrences: u8,
    fail_fast: u8,
    keep_script_escapes: u8,
    selection_present: u8,
    safe_text: u8,
}

/// The `u8` tags of each policy field, in tag order: the generator prints them, so the host encodes
/// a policy by the same table this decoder reads.
#[cfg(test)]
const DIAGNOSTICS_TAGS: [&str; 3] = ["off", "on", "all"];
#[cfg(test)]
const DANGEROUS_KEY_TAGS: [&str; 3] = ["keep", "drop", "reject"];

pub(crate) fn decode(input: &[u8]) -> Result<Configuration, u8> {
    let size = core::mem::size_of::<WireOptions>();
    let header = input.get(..size).ok_or(7)?;
    let wire = WireOptions::read(header);
    let arena = &input[size..];
    // No `..`: a field added to the header and not read here fails the build.
    let WireOptions {
        max_depth,
        max_errors,
        diagnostics_max_entries,
        max_buffer,
        max_scalar,
        max_retained,
        recover,
        custom_dangerous_keys,
        required_keys,
        selection_skip,
        selection_select,
        cut_suffix,
        diagnostics,
        on_dangerous_key,
        locations,
        null_prototype,
        exact_numbers,
        object_only,
        repair_broken,
        occurrences,
        fail_fast,
        keep_script_escapes,
        selection_present,
        safe_text,
    } = wire;
    let flag = |value: u8| match value {
        0 => Ok(false),
        1 => Ok(true),
        _ => Err(7),
    };
    let diagnostics = match diagnostics {
        0 => AzaJsonDiagnosticsMode::Off,
        1 => AzaJsonDiagnosticsMode::On,
        2 => AzaJsonDiagnosticsMode::All,
        _ => return Err(7),
    };
    let on_dangerous_key = match on_dangerous_key {
        0 => AzaJsonDangerousKeyPolicy::Keep,
        1 => AzaJsonDangerousKeyPolicy::Drop,
        2 => AzaJsonDangerousKeyPolicy::Reject,
        _ => return Err(7),
    };
    let switches = AzaJsonSwitchableRepair::ALL
        .into_iter()
        .filter(|&kind| recover & (1 << (kind as u32)) != 0)
        .fold(AzaJsonRecoverSwitches::NONE, AzaJsonRecoverSwitches::with);
    let custom = spanned(arena, custom_dangerous_keys, Reader::strings)?;
    let required = spanned(arena, required_keys, Reader::strings)?;
    let skipped = spanned(arena, selection_skip, Reader::paths)?;
    let select = match flag(selection_present)? {
        true => Some(spanned(arena, selection_select, Reader::paths)?),
        false => None,
    };
    // A caller's marker has the same lossless string domain as recovered content.
    let suffix = spanned(arena, cut_suffix, Reader::string)?.into_owned();
    let limit = |value: u64| {
        // A limit beyond this host's address space cannot cut an addressable value.
        NonZeroUsize::new(usize::try_from(value).unwrap_or(usize::MAX)).ok_or(7)
    };
    let rust_only = RUST_ONLY();
    Ok(Configuration {
        parser: AzaJsonParser {
            diagnostics,
            // A selection asks for spans whatever the caller set: TypeScript gives every match its
            // span, the wire has a fixed span slot per match, and without spans Rust leaves it to
            // be written as 0..0, a position the match never had.
            locations: flag(locations)? || select.is_some(),
            fail_fast: flag(fail_fast)?,
            keep_script_escapes: flag(keep_script_escapes)?,
            safe_text: flag(safe_text)?,
            max_depth: limit(max_depth)?,
            on_dangerous_key,
            duplicate_keys: rust_only.duplicate_keys,
            null_prototype: flag(null_prototype)?,
            custom_dangerous_keys: custom,
            recover: switches,
            max_errors: limit(max_errors)?,
            max_diagnostics: usize::try_from(diagnostics_max_entries).unwrap_or(usize::MAX),
            max_buffer: limit(max_buffer)?,
            max_scalar: limit(max_scalar)?,
            max_retained: limit(max_retained)?,
            exact_numbers: flag(exact_numbers)?,
            for_writing: rust_only.for_writing,
            numbers: rust_only.numbers,
            object_only: flag(object_only)?,
            required_keys: required,
            skip: skipped.into(),
            repair_broken: flag(repair_broken)?,
            cut_suffix: suffix,
            // Memory, not an option: nothing crosses the boundary for it.
            schemas: partial_json_repair::AzaJsonSchemaCache::new(),
        },
        select,
        occurrences: flag(occurrences)?,
    })
}

/// Reads one list from its arena span; the list must fill the span exactly, since bytes left over
/// mean the host and this decoder disagree on the layout.
fn spanned<'a, T>(
    arena: &'a [u8],
    span: Span,
    read: impl FnOnce(&mut Reader<'a>) -> Result<T, u8>,
) -> Result<T, u8> {
    let start = usize::try_from(span.offset).map_err(|_| 7)?;
    let end = start
        .checked_add(usize::try_from(span.len).map_err(|_| 7)?)
        .ok_or(7)?;
    let mut reader = Reader {
        input: arena.get(start..end).ok_or(7)?,
        at: 0,
    };
    let value = read(&mut reader)?;
    if reader.at == reader.input.len() {
        Ok(value)
    } else {
        Err(7)
    }
}

struct Reader<'a> {
    input: &'a [u8],
    at: usize,
}

impl Reader<'_> {
    fn byte(&mut self) -> Result<u8, u8> {
        let value = *self.input.get(self.at).ok_or(7)?;
        self.at += 1;
        Ok(value)
    }

    fn usize(&mut self) -> Result<usize, u8> {
        usize::try_from(self.integer()?).map_err(|_| 7)
    }

    fn integer(&mut self) -> Result<u64, u8> {
        let bytes: [u8; 8] = self.take(8)?.try_into().map_err(|_| 7)?;
        Ok(u64::from_le_bytes(bytes))
    }

    fn take(&mut self, length: usize) -> Result<&[u8], u8> {
        let end = self.at.checked_add(length).ok_or(7)?;
        let value = self.input.get(self.at..end).ok_or(7)?;
        self.at = end;
        Ok(value)
    }

    fn string(&mut self) -> Result<AzaJsonString<'static>, u8> {
        match self.byte()? {
            6 => {
                let length = self.usize()?;
                core::str::from_utf8(self.take(length)?)
                    .map(|value| String::from(value).into())
                    .map_err(|_| 7)
            }
            7 => {
                let length = self.usize()?;
                let bytes = self.take(length.checked_mul(2).ok_or(7)?)?;
                Ok(bytes
                    .as_chunks::<2>()
                    .0
                    .iter()
                    .map(|&pair| u16::from_le_bytes(pair))
                    .collect::<Vec<_>>()
                    .into())
            }
            _ => Err(7),
        }
    }

    fn strings(&mut self) -> Result<Vec<AzaJsonString<'static>>, u8> {
        let count = self.usize()?;
        (0..count).map(|_| self.string()).collect()
    }

    fn paths(&mut self) -> Result<Vec<AzaJsonSelectorPath<'static>>, u8> {
        let count = self.usize()?;
        (0..count)
            .map(|_| {
                let segments = self.usize()?;
                (0..segments)
                    .map(|_| match self.byte()? {
                        0 => Ok(AzaJsonPathSegment::Key(self.string()?)),
                        1 => Ok(AzaJsonPathSegment::Index(self.usize()?)),
                        2 => Ok(AzaJsonPathSegment::Any),
                        3 => Ok(AzaJsonPathSegment::AnyDepth),
                        // A text match: its test kind, then its text (TypeScript `keyMatch`/`valueMatch`).
                        4 => {
                            let kind = self.byte()?;
                            let text = self.string()?;
                            Ok(AzaJsonPathSegment::KeyPattern(match kind {
                                0 => AzaJsonKeyPattern::Contains(text),
                                1 => AzaJsonKeyPattern::Prefix(text),
                                2 => AzaJsonKeyPattern::Suffix(text),
                                _ => return Err(7),
                            }))
                        }
                        5 => {
                            let kind = self.byte()?;
                            let text = self.string()?;
                            Ok(AzaJsonPathSegment::ValueTest(match kind {
                                0 => AzaJsonValueTest::Equals(text),
                                1 => AzaJsonValueTest::Contains(text),
                                2 => AzaJsonValueTest::Prefix(text),
                                3 => AzaJsonValueTest::Suffix(text),
                                _ => return Err(7),
                            }))
                        }
                        // A run of array elements: its start, whether an end follows, the end.
                        6 => {
                            let from = self.usize()?;
                            let to = match self.byte()? {
                                0 => None,
                                1 => Some(self.usize()?),
                                _ => return Err(7),
                            };
                            Ok(AzaJsonPathSegment::Slice { from, to })
                        }
                        _ => Err(7),
                    })
                    .collect()
            })
            .collect()
    }
}

#[cfg(test)]
mod tests {
    extern crate std;
    use super::{Span, WireOptions};
    use alloc::string::String;
    use alloc::vec::Vec;
    use core::fmt::Write as _;

    /// The generated TypeScript half of the layout. Path from this crate's manifest directory.
    const GENERATED: &str = "../../js-adapters/src/engine-options.generated.ts";

    /// Prints the TypeScript module the host encoder reads: the header's size, each field's offset
    /// and kind, the policy tag tables and the bit of every switchable repair kind, all taken from
    /// the definitions above, so the host can never write a layout this decoder does not read.
    fn generated() -> String {
        let mut out = String::from(
            "// GENERATED from `rust/crates/boundary/src/configuration.rs` by its test\n// `generated_encoder_is_current`; never edit by hand. Rewrite with\n// `PJR_WRITE_GENERATED=1 bun scripts/rust/cargo.ts test --manifest-path rust/Cargo.toml -p partial-json-repair-boundary generated_encoder_is_current`.\n\n",
        );
        let _ = writeln!(
            out,
            "export const WIRE_SIZE = {};\n",
            core::mem::size_of::<WireOptions>()
        );
        out.push_str("/** Each header field: its byte offset and how the host writes it. */\nexport const WIRE_FIELDS = {\n");
        for (name, offset, ty) in super::WIRE_FIELDS {
            let kind = if *ty == "Span" { "span" } else { ty };
            let _ = writeln!(out, "  {name}: {{ offset: {offset}, kind: \"{kind}\" }},");
        }
        out.push_str("} as const;\n\nexport type WireField = keyof typeof WIRE_FIELDS;\n\n");
        let _ = writeln!(
            out,
            "/** Parser settings fixed by the binding. */\nexport const FIXED_BY_BINDING = [{}] as const;\n",
            super::RUST_ONLY_NAMES
                .iter()
                .map(|name| alloc::format!("\"{name}\""))
                .collect::<Vec<_>>()
                .join(", ")
        );
        let tags = |out: &mut String, name: &str, tags: &[&str]| {
            let _ = writeln!(
                out,
                "export const {name} = [{}] as const;",
                tags.iter()
                    .map(|t| alloc::format!("\"{t}\""))
                    .collect::<Vec<_>>()
                    .join(", ")
            );
        };
        tags(&mut out, "DIAGNOSTICS_TAGS", &super::DIAGNOSTICS_TAGS);
        tags(&mut out, "DANGEROUS_KEY_TAGS", &super::DANGEROUS_KEY_TAGS);
        out.push_str("\n/** Each switchable repair kind Rust serves: its `recover` bit and Rust's default (a kind the host does not know keeps it). */\nexport const RECOVER_BITS = {\n");
        for kind in partial_json_repair::AzaJsonSwitchableRepair::ALL {
            let on = partial_json_repair::AzaJsonRecoverSwitches::DEFAULT.allows(kind);
            let _ = writeln!(
                out,
                "  \"{}\": {{ bit: {}, default: {on} }},",
                kind.as_str(),
                kind as u32
            );
        }
        out.push_str("} as const;\n");
        out
    }

    #[test]
    fn generated_encoder_is_current() {
        let path = std::path::Path::new(env!("CARGO_MANIFEST_DIR")).join(GENERATED);
        let fresh = generated();
        if std::env::var_os("PJR_WRITE_GENERATED").is_some() {
            std::fs::write(&path, &fresh).expect("write the generated encoder");
            return;
        }
        let committed = std::fs::read_to_string(&path).unwrap_or_default();
        assert!(
            committed == fresh,
            "{} is stale: the wire layout changed. Rewrite it with `PJR_WRITE_GENERATED=1 bun scripts/rust/cargo.ts test --manifest-path rust/Cargo.toml -p partial-json-repair-boundary generated_encoder_is_current`, then fix the TypeScript encoder's type errors.",
            path.display()
        );
    }

    /// Bytes of one request: a default header (every limit `u64::MAX`, every repair accepted, empty
    /// lists) with `edit` applied, then the arena.
    fn request(edit: impl FnOnce(&mut WireOptions, &mut Vec<u8>)) -> Vec<u8> {
        let empty_list = 0u64.to_le_bytes();
        let mut arena = Vec::new();
        let list = |arena: &mut Vec<u8>, bytes: &[u8]| {
            let span = Span {
                offset: arena.len() as u32,
                len: bytes.len() as u32,
            };
            arena.extend_from_slice(bytes);
            span
        };
        let mut wire = WireOptions {
            max_depth: u64::MAX,
            max_errors: u64::MAX,
            diagnostics_max_entries: u64::MAX,
            max_buffer: u64::MAX,
            max_scalar: u64::MAX,
            max_retained: u64::MAX,
            recover: u64::MAX,
            custom_dangerous_keys: list(&mut arena, &empty_list),
            required_keys: list(&mut arena, &empty_list),
            selection_skip: list(&mut arena, &empty_list),
            selection_select: Span { offset: 0, len: 0 },
            // An empty UTF-8 string: tag 6, length 0.
            cut_suffix: list(&mut arena, &[6, 0, 0, 0, 0, 0, 0, 0, 0]),
            diagnostics: 0,
            on_dangerous_key: 0,
            locations: 0,
            null_prototype: 0,
            exact_numbers: 0,
            object_only: 0,
            repair_broken: 0,
            occurrences: 0,
            fail_fast: 0,
            keep_script_escapes: 0,
            safe_text: 0,
            selection_present: 0,
        };
        edit(&mut wire, &mut arena);
        let size = core::mem::size_of::<WireOptions>();
        let mut out = alloc::vec![0u8; size];
        wire.write(&mut out);
        out.extend_from_slice(&arena);
        out
    }

    /// The UTF-16 string encoding (tag 7) the arena holds for a caller's text.
    fn utf16(units: &[u16]) -> Vec<u8> {
        let mut out = alloc::vec![7];
        out.extend_from_slice(&(units.len() as u64).to_le_bytes());
        for unit in units {
            out.extend_from_slice(&unit.to_le_bytes());
        }
        out
    }

    fn with_suffix(units: &[u16]) -> Vec<u8> {
        request(|wire, arena| {
            let bytes = utf16(units);
            wire.cut_suffix = Span {
                offset: arena.len() as u32,
                len: bytes.len() as u32,
            };
            arena.extend_from_slice(&bytes);
        })
    }

    #[test]
    fn unlimited_bounds_use_the_receivers_address_space() {
        let input = request(|_, _| {});
        let parser = super::decode(&input).expect("unlimited settings").parser;
        assert_eq!(parser.max_depth.get(), usize::MAX);
        assert_eq!(parser.max_errors.get(), usize::MAX);
        assert_eq!(parser.max_diagnostics, usize::MAX);
        assert_eq!(parser.max_buffer.get(), usize::MAX);
        assert_eq!(parser.max_scalar.get(), usize::MAX);
        assert_eq!(parser.max_retained.get(), usize::MAX);
        // A host-size change must not turn a collection count into a bound.
        let mut reader = super::Reader {
            input: &u64::MAX.to_le_bytes(),
            at: 0,
        };
        assert_eq!(reader.usize().is_ok(), usize::BITS == u64::BITS);
    }

    #[test]
    fn cut_suffix_crosses_the_boundary() {
        let suffix: Vec<u16> = "…".encode_utf16().collect();
        let decoded = super::decode(&with_suffix(&suffix))
            .ok()
            .map(|c| c.parser.cut_suffix);
        assert!(
            decoded
                .expect("ordinary suffix")
                .code_units()
                .eq("…".encode_utf16())
        );
        for suffix in [&[0xd800][..], &[0xdc00][..], &[0xd800, 0x61, 0xdc00][..]] {
            let configured =
                super::decode(&with_suffix(suffix)).expect("lossless suffix configuration");
            let recovered = configured.parser.parse("{\"a\":\"x").expect("cut value");
            let partial_json_repair::AzaJson::Object(object) = recovered.value.root() else {
                panic!("recovered object");
            };
            let Some(partial_json_repair::AzaJson::String(value)) = object.get("a") else {
                panic!("cut field");
            };
            assert!(
                value
                    .code_units()
                    .eq(core::iter::once(0x78).chain(suffix.iter().copied()))
            );
        }
    }
}
