//! Compiling a schema value into the shared shape: every dialect spelling read together, and every
//! keyword this package does not understand listed as unrecognized rather than refused.

use super::{
    ARRAY, AzaJsonSchema, AzaJsonUnrecognizedKeyword, BOOLEAN, Checks, INTEGER, NULL, NUMBER, Node,
    OBJECT, STRING,
};
use crate::value::{AzaJson, AzaJsonArray, AzaJsonDocument, AzaJsonString};
use alloc::borrow::ToOwned;
use alloc::boxed::Box;
use alloc::string::String;
use alloc::vec::Vec;

/// Compiles `schema`, resolves its references, and cuts loops that read no input. Never fails:
/// what is not understood is listed as unrecognized, and the walk keeps its own stack, so no schema
/// depth reaches the host stack.
pub(super) fn build(schema: &AzaJson<'_>) -> AzaJsonSchema {
    let mut compiler = Compiler {
        nodes: Vec::new(),
        links: Vec::new(),
        refs: Vec::new(),
        unrecognized: Vec::new(),
        pending: Vec::new(),
    };
    compiler.reserve(schema.clone(), None);
    while let Some((at, schema)) = compiler.pending.pop() {
        compiler.fill(at, schema);
    }
    // Pointers exist only to resolve `$ref`s, so a schema without one never builds them.
    let pointers: Vec<(String, usize)> = if compiler.refs.is_empty() {
        Vec::new()
    } else {
        (0..compiler.nodes.len())
            .map(|node| (compiler.pointer(node), node))
            .collect()
    };
    for (node, target) in core::mem::take(&mut compiler.refs) {
        match resolve(&pointers, &target) {
            Some(resolved) => {
                if let Some(Node::Checks(checks)) = compiler.nodes.get_mut(node) {
                    checks.reference = Some(resolved);
                }
            }
            // Remote or dangling: nothing to follow, so it is ignored and reported.
            None => {
                let pointer = compiler.pointer(node);
                compiler.unrecognized.push(AzaJsonUnrecognizedKeyword {
                    keyword: "$ref".to_owned(),
                    pointer,
                    value: AzaJson::String(target.into()).into(),
                });
            }
        }
    }
    let mut schema = AzaJsonSchema {
        nodes: core::mem::take(&mut compiler.nodes),
        unrecognized: core::mem::take(&mut compiler.unrecognized),
    };
    schema.cut_loops(|node| compiler.pointer(node));
    schema
}

impl AzaJsonSchema {
    /// Edges that read no input: applying the target judges the same value again.
    fn same_value_edges(checks: &mut Checks) -> impl Iterator<Item = &mut usize> {
        checks
            .reference
            .iter_mut()
            .chain(&mut checks.all_of)
            .chain(&mut checks.any_of)
            .chain(&mut checks.one_of)
    }

    /// A loop through edges that read no input (`{"$ref":"#"}`) would recurse forever. Each such
    /// loop is cut at its closing edge, which then points at an accept-anything node and is listed
    /// as unrecognized: the rest of the schema still applies.
    fn cut_loops(&mut self, pointer: impl Fn(usize) -> String) {
        let accept = self.nodes.len();
        self.nodes.push(Node::Bool(true));
        // 0 unvisited, 1 on the current path, 2 finished; an explicit stack keeps a long chain
        // of references from exhausting the call stack. One stack serves every start: it is empty
        // again when a start's walk ends.
        let mut colour = alloc::vec![0_u8; self.nodes.len()];
        let mut stack = Vec::new();
        for start in 0..accept {
            if colour.get(start) != Some(&0) {
                continue;
            }
            stack.push((start, 0_usize));
            if let Some(slot) = colour.get_mut(start) {
                *slot = 1;
            }
            while let Some(&mut (node, ref mut next)) = stack.last_mut() {
                let edge = match self.nodes.get_mut(node) {
                    Some(Node::Checks(checks)) => Self::same_value_edges(checks).nth(*next),
                    _ => None,
                };
                let Some(edge) = edge else {
                    if let Some(slot) = colour.get_mut(node) {
                        *slot = 2;
                    }
                    stack.pop();
                    continue;
                };
                *next += 1;
                match colour.get(*edge) {
                    Some(1) => {
                        self.unrecognized.push(AzaJsonUnrecognizedKeyword {
                            keyword: "$ref".to_owned(),
                            pointer: pointer(node),
                            value: AzaJson::String("loop that reads no input".into()).into(),
                        });
                        *edge = accept;
                    }
                    Some(0) => {
                        let target = *edge;
                        if let Some(slot) = colour.get_mut(target) {
                            *slot = 1;
                        }
                        stack.push((target, 0));
                    }
                    _ => {}
                }
            }
        }
    }
}

/// Finds a compiled location by `$ref`: a fragment-only URI holding a JSON Pointer.
fn resolve(pointers: &[(String, usize)], target: &str) -> Option<usize> {
    let pointer = percent_decode(target.strip_prefix('#')?)?;
    pointers
        .iter()
        .find(|(at, _)| *at == pointer)
        .map(|(_, node)| *node)
}

fn percent_decode(text: &str) -> Option<String> {
    let bytes = text.as_bytes();
    let mut out = Vec::with_capacity(bytes.len());
    let mut at = 0;
    while let Some(&byte) = bytes.get(at) {
        if byte == b'%' {
            let hex = text.get(at + 1..at + 3)?;
            out.push(u8::from_str_radix(hex, 16).ok()?);
            at += 3;
        } else {
            out.push(byte);
            at += 1;
        }
    }
    partial_json_repair_kernels::utf8_string(out).ok()
}

/// Appends one JSON Pointer reference token: `key` as text (an unpaired surrogate read as `MALFORMED_BYTE` per byte),
/// with `~` and `/` escaped.
fn push_token(out: &mut String, key: &AzaJsonString<'_>) {
    out.push('/');
    for c in key.lossy_text().chars() {
        match c {
            '~' => out.push_str("~0"),
            '/' => out.push_str("~1"),
            c => out.push(c),
        }
    }
}

/// How a schema location was reached from its parent: the keyword holding it, then the member name
/// (`properties`, `$defs`) or the list index (`allOf`, tuple `items`) inside that keyword's value.
/// The keys borrow the schema, so compiling stores no pointer; `Compiler::pointer` writes one only
/// for a reader that needs it (`$ref` resolution, an unrecognized entry). Writing every location's
/// pointer up front cost most of a compile's allocations.
struct Link<'s> {
    parent: usize,
    keyword: AzaJsonString<'s>,
    inside: Inside<'s>,
}

enum Inside<'s> {
    Value,
    Member(AzaJsonString<'s>),
    Item(usize),
}

struct Compiler<'s> {
    nodes: Vec<Node>,
    /// Each node's way from its parent, by node index; `None` for the root.
    links: Vec<Option<Link<'s>>>,
    /// `$ref`s waiting for the whole schema: (node holding the `$ref`, target).
    refs: Vec<(usize, String)>,
    unrecognized: Vec<AzaJsonUnrecognizedKeyword>,
    /// Locations reserved but not yet read: (node, schema). A stack instead of recursion.
    pending: Vec<(usize, AzaJson<'s>)>,
}

/// Keywords recognized and deliberately not applied: annotations, which describe, and value
/// constraints, which would judge the input (a schema is a map, not a law: a model that writes a
/// longer string or a larger number still wrote a value the caller needs). Listing them keeps them
/// out of `unrecognized()`, which is for what this package did not understand.
const IGNORED: &[&str] = &[
    // Annotations, any draft or vendor.
    "title",
    "description",
    "examples",
    "example",
    "default",
    "$comment",
    "format",
    "$schema",
    "$id",
    "id",
    "$anchor",
    "$dynamicAnchor",
    "$vocabulary",
    "deprecated",
    "readOnly",
    "writeOnly",
    "contentMediaType",
    "contentEncoding",
    "contentSchema",
    "propertyOrdering",
    "discriminator",
    "xml",
    "externalDocs",
    "strict",
    // Value constraints.
    "minimum",
    "maximum",
    "exclusiveMinimum",
    "exclusiveMaximum",
    "multipleOf",
    "minLength",
    "maxLength",
    "pattern",
    "minItems",
    "maxItems",
    "uniqueItems",
    "contains",
    "minContains",
    "maxContains",
    "minProperties",
    "maxProperties",
    "propertyNames",
    "patternProperties",
    "dependentRequired",
    "dependentSchemas",
    "dependencies",
    "not",
    "if",
    "then",
    "else",
    "unevaluatedProperties",
    "unevaluatedItems",
];

impl<'s> Compiler<'s> {
    /// Lists `keyword` of node `at` as not understood; the only place compiling writes a pointer.
    fn unrecognized(&mut self, keyword: &str, at: usize, value: &AzaJson<'_>) {
        let pointer = self.pointer(at);
        self.unrecognized.push(AzaJsonUnrecognizedKeyword {
            keyword: keyword.to_owned(),
            pointer,
            value: AzaJsonDocument::from(value.clone()).into_owned(),
        });
    }

    /// The JSON Pointer of node `at`, written from its links to the root. Linear in its depth; the
    /// path walk keeps an explicit list, so no schema depth reaches the host stack.
    fn pointer(&self, at: usize) -> String {
        let mut path = Vec::new();
        let mut node = at;
        while let Some(Some(link)) = self.links.get(node) {
            path.push(link);
            node = link.parent;
        }
        let mut out = String::new();
        for link in path.iter().rev() {
            push_token(&mut out, &link.keyword);
            match &link.inside {
                Inside::Value => {}
                Inside::Member(name) => push_token(&mut out, name),
                Inside::Item(index) => {
                    use core::fmt::Write;
                    let _ = write!(out, "/{index}");
                }
            }
        }
        out
    }

    /// Gives a schema location its node index now, so a parent can name it, and queues it to read.
    fn reserve(&mut self, schema: AzaJson<'s>, link: Option<Link<'s>>) -> usize {
        let at = self.nodes.len();
        self.nodes.push(Node::Bool(true));
        self.links.push(link);
        self.pending.push((at, schema));
        at
    }

    /// Reads one reserved location, reading only shape keywords. What it does not understand becomes
    /// an unrecognized entry and is otherwise skipped.
    fn fill(&mut self, at: usize, schema: AzaJson<'s>) {
        let object = match schema {
            AzaJson::Bool(accept) => {
                if let Some(slot) = self.nodes.get_mut(at) {
                    *slot = Node::Bool(accept);
                }
                return;
            }
            AzaJson::Object(object) => object,
            other => {
                self.unrecognized("schema", at, &other);
                return;
            }
        };
        let mut checks = Checks::default();
        let mut nullable = false;
        let mut additional_items = None;
        for (key, value) in object.members() {
            let Some(keyword) = key.text() else {
                let name = key.lossy_text().into_owned();
                self.unrecognized(&name, at, &value);
                continue;
            };
            let keyword: &str = &keyword;
            let here = || Link {
                parent: at,
                keyword: key.clone(),
                inside: Inside::Value,
            };
            // `false` lists the keyword as unrecognized: information for the caller, never a refusal.
            let read = match canonical(keyword) {
                "type" => type_set(&value)
                    .map(|set| checks.types = Some(set))
                    .is_some(),
                "nullable" => matches!(value, AzaJson::Bool(_))
                    .then(|| nullable = matches!(value, AzaJson::Bool(true)))
                    .is_some(),
                "properties" => self
                    .members(value.clone(), at, &key)
                    .map(|list| checks.properties = list)
                    .is_some(),
                "required" => names(&value).map(|list| checks.required = list).is_some(),
                "additionalProperties" => {
                    checks.additional = Some(self.reserve(value.clone(), Some(here())));
                    true
                }
                "items" => match value.clone() {
                    // Draft-07 tuple form, the same meaning as 2020-12 `prefixItems`.
                    AzaJson::Array(schemas) => {
                        checks.prefix = self.list(schemas, at, &key);
                        true
                    }
                    _ => {
                        checks.items = Some(self.reserve(value.clone(), Some(here())));
                        true
                    }
                },
                "additionalItems" => {
                    additional_items = Some(self.reserve(value.clone(), Some(here())));
                    true
                }
                "prefixItems" => match value.clone() {
                    AzaJson::Array(schemas) => {
                        checks.prefix = self.list(schemas, at, &key);
                        true
                    }
                    _ => false,
                },
                "enum" => match value {
                    AzaJson::Array(_) => {
                        checks.enumeration =
                            Some(AzaJsonDocument::from(value.clone()).into_owned());
                        true
                    }
                    _ => false,
                },
                "const" => {
                    checks.constant = Some(AzaJsonDocument::from(value.clone()).into_owned());
                    true
                }
                "allOf" | "anyOf" | "oneOf" => match value.clone() {
                    AzaJson::Array(schemas) if !schemas.is_empty() => {
                        let list = self.list(schemas, at, &key);
                        match canonical(keyword) {
                            "allOf" => checks.all_of = list,
                            "anyOf" => checks.any_of = list,
                            _ => checks.one_of = list,
                        }
                        true
                    }
                    _ => false,
                },
                "$ref" => match &value {
                    AzaJson::String(target) => target
                        .text()
                        .map(|target| self.refs.push((at, target.into_owned())))
                        .is_some(),
                    _ => false,
                },
                "$defs" | "definitions" => self.members(value.clone(), at, &key).is_some(),
                "x-atomic" => matches!(value, AzaJson::Bool(_))
                    .then(|| checks.atomic = matches!(value, AzaJson::Bool(true)))
                    .is_some(),
                "x-gate" => names(&value).map(|list| checks.gate = list).is_some(),
                _ if ignored(keyword) || keyword.starts_with("x-") => true,
                _ => false,
            };
            if !read {
                self.unrecognized(keyword, at, &value);
            }
        }
        // Draft-07 `additionalItems` means something only after a tuple-form `items`, whatever the
        // key order; beside a schema-form `items` the specification ignores it.
        if !checks.prefix.is_empty() && checks.items.is_none() {
            checks.items = additional_items;
        }
        if nullable && let Some(types) = &mut checks.types {
            *types |= NULL;
        }
        if let Some(slot) = self.nodes.get_mut(at) {
            *slot = Node::Checks(Box::new(checks));
        }
    }

    fn list(
        &mut self,
        schemas: AzaJsonArray<'s>,
        parent: usize,
        keyword: &AzaJsonString<'s>,
    ) -> Vec<usize> {
        schemas
            .iter()
            .enumerate()
            .map(|(index, schema)| {
                let link = Link {
                    parent,
                    keyword: keyword.clone(),
                    inside: Inside::Item(index),
                };
                self.reserve(schema, Some(link))
            })
            .collect()
    }

    /// An object of named schemas (`properties`, `$defs`), reserved in order. `None` when the
    /// value is no object, so the caller lists it as unrecognized.
    fn members(
        &mut self,
        value: AzaJson<'s>,
        parent: usize,
        keyword: &AzaJsonString<'s>,
    ) -> Option<Vec<(AzaJsonString<'static>, usize)>> {
        let AzaJson::Object(object) = value else {
            return None;
        };
        Some(
            object
                .members()
                .map(|(name, schema)| {
                    let link = Link {
                        parent,
                        keyword: keyword.clone(),
                        inside: Inside::Member(name.clone()),
                    };
                    let node = self.reserve(schema, Some(link));
                    (name.into_owned(), node)
                })
                .collect(),
        )
    }
}

/// A keyword or type name as people and models misspell it: case, `$`, `_` and `-` do not matter, so
/// `AnyOf`, `any_of` and `$defs`/`defs` read alike.
///
/// Written into a fixed buffer, never a heap string: every keyword of every schema location goes
/// through it, and an allocation each was a large share of compiling (V-fixed S-compile). A name
/// whose normal form outgrows the buffer is longer than every name it is compared with, so it reads
/// as `""`, which matches none of them.
fn normal<'b>(name: &str, buf: &'b mut [u8; 48]) -> &'b str {
    let mut len = 0;
    // Keywords are ASCII in practice, and ASCII lowercases byte for byte, skipping the general
    // walk's per-character Unicode lowercasing (the largest compile cost left in a trace after
    // pointers went lazy).
    if name.is_ascii() {
        for &byte in name.as_bytes() {
            if matches!(byte, b'$' | b'_' | b'-') {
                continue;
            }
            let Some(slot) = buf.get_mut(len) else {
                return "";
            };
            *slot = byte.to_ascii_lowercase();
            len += 1;
        }
        return buf
            .get(..len)
            .and_then(partial_json_repair_kernels::utf8_text)
            .unwrap_or("");
    }
    for c in name
        .chars()
        .filter(|c| !matches!(c, '$' | '_' | '-'))
        .flat_map(char::to_lowercase)
    {
        let Some(slot) = buf.get_mut(len..len + c.len_utf8()) else {
            return "";
        };
        c.encode_utf8(slot);
        len += c.len_utf8();
    }
    // Whole characters were written, so the prefix is UTF-8.
    buf.get(..len)
        .and_then(partial_json_repair_kernels::utf8_text)
        .unwrap_or("")
}

/// The shape keyword a spelling means, or `""` when it names none. Aliases are the short forms
/// people write by hand; one that could mean two keywords is not an alias.
fn canonical(keyword: &str) -> &'static str {
    match normal(keyword, &mut [0; 48]) {
        "type" | "types" => "type",
        "nullable" => "nullable",
        "properties" | "props" | "property" => "properties",
        "required" => "required",
        "additionalproperties" | "additionalprops" => "additionalProperties",
        "items" | "item" => "items",
        "additionalitems" => "additionalItems",
        "prefixitems" => "prefixItems",
        "enum" | "enums" => "enum",
        "const" => "const",
        "allof" => "allOf",
        "anyof" => "anyOf",
        "oneof" => "oneOf",
        "ref" => "$ref",
        "defs" | "def" | "definitions" | "definition" => "$defs",
        // Streaming display hints (no JSON Schema keyword covers them); `x-` marks a vendor extension.
        "xatomic" | "atomic" => "x-atomic",
        "xgate" | "gate" => "x-gate",
        _ => "",
    }
}

/// Short value-constraint spellings, ignored like the full ones in `IGNORED`.
const IGNORED_ALIASES: &[&str] = &[
    "min", "max", "minlen", "maxlen", "minprops", "maxprops", "minsize", "maxsize", "regex",
];

fn ignored(keyword: &str) -> bool {
    let mut buf = [0; 48];
    let normal = normal(keyword, &mut buf);
    // Each known name is normalised as it is compared, stopping at the first differing character,
    // so a keyword costs about one character per list entry, not a whole normalisation each.
    IGNORED_ALIASES.contains(&normal)
        || IGNORED.iter().any(|known| {
            known
                .chars()
                .filter(|c| !matches!(c, '$' | '_' | '-'))
                .flat_map(char::to_lowercase)
                .eq(normal.chars())
        })
}

/// `type` as one name or a list, read case-insensitively so OpenAPI's `STRING` is `string`.
fn type_set(value: &AzaJson<'_>) -> Option<u8> {
    let one = |name: &AzaJson<'_>| -> Option<u8> {
        let AzaJson::String(name) = name else {
            return None;
        };
        let name = name.text()?;
        Some(match normal(&name, &mut [0; 48]) {
            "null" | "none" | "nil" => NULL,
            "boolean" | "bool" => BOOLEAN,
            "object" | "dict" | "map" | "record" => OBJECT,
            "array" | "list" => ARRAY,
            "number" | "float" | "double" | "decimal" => NUMBER,
            "integer" | "int" | "long" => INTEGER,
            "string" | "str" | "text" => STRING,
            _ => return None,
        })
    };
    match value {
        AzaJson::Array(names) if !names.is_empty() => names
            .iter()
            .try_fold(0, |set, name| Some(set | one(&name)?)),
        _ => one(value),
    }
}

fn names(value: &AzaJson<'_>) -> Option<Vec<AzaJsonString<'static>>> {
    let AzaJson::Array(names) = value else {
        return None;
    };
    names
        .iter()
        .map(|name| match name {
            AzaJson::String(name) => Some(name.clone().into_owned()),
            _ => None,
        })
        .collect()
}
