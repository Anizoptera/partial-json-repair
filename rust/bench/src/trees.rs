//! One walk per rival job over every tree-building rival crate (`rival-matrix.ts`): a strict parser
//! serves selection, shape and key jobs by parsing whole, then walking its tree, which is what its
//! callers write. The walks are written once against `Tree`, so a crate joins every such job by
//! implementing it (plus one parse function), instead of a hand copy per crate and job, which is
//! how crates were left off rows they lead.

use std::collections::HashMap;

/// The read-only tree access the walks need; `kind` uses the shape job's bit per JSON type.
pub trait Tree: Sized {
    fn kind(&self) -> u8;
    /// Calls `each` per element and returns true when `self` is an array.
    fn items<'s>(&'s self, each: impl FnMut(&'s Self)) -> bool;
    /// Calls `each` per member and returns true when `self` is an object.
    fn members<'s>(&'s self, each: impl FnMut(&'s str, &'s Self)) -> bool;
    fn index(&self, at: usize) -> Option<&Self>;
    fn member(&self, key: &str) -> Option<&Self>;
    fn text(&self) -> Option<&str>;
    /// The node written out as compact JSON text: the common end form of every `-text` twin row
    /// (`rust/bench/AGENTS.md`), so lazy and tree answers are compared fully materialized.
    fn json(&self) -> String;
}

pub const NULL: u8 = 1;
pub const BOOL: u8 = 2;
pub const NUMBER: u8 = 4;
pub const STRING: u8 = 8;
pub const ARRAY: u8 = 16;
pub const OBJECT: u8 = 32;

impl Tree for serde_json::Value {
    fn kind(&self) -> u8 {
        match self {
            Self::Null => NULL,
            Self::Bool(_) => BOOL,
            Self::Number(_) => NUMBER,
            Self::String(_) => STRING,
            Self::Array(_) => ARRAY,
            Self::Object(_) => OBJECT,
        }
    }
    fn items<'s>(&'s self, each: impl FnMut(&'s Self)) -> bool {
        self.as_array().map(|a| a.iter().for_each(each)).is_some()
    }
    fn members<'s>(&'s self, mut each: impl FnMut(&'s str, &'s Self)) -> bool {
        self.as_object()
            .map(|o| o.iter().for_each(|(k, v)| each(k, v)))
            .is_some()
    }
    fn index(&self, at: usize) -> Option<&Self> {
        self.get(at)
    }
    fn member(&self, key: &str) -> Option<&Self> {
        self.get(key)
    }
    fn text(&self) -> Option<&str> {
        self.as_str()
    }
    fn json(&self) -> String {
        serde_json::to_string(self).unwrap_or_default()
    }
}

impl Tree for simd_json::BorrowedValue<'_> {
    fn kind(&self) -> u8 {
        use simd_json::{BorrowedValue as V, StaticNode as S};
        match self {
            V::Static(S::Null) => NULL,
            V::Static(S::Bool(_)) => BOOL,
            V::Static(_) => NUMBER,
            V::String(_) => STRING,
            V::Array(_) => ARRAY,
            V::Object(_) => OBJECT,
        }
    }
    fn items<'s>(&'s self, each: impl FnMut(&'s Self)) -> bool {
        match self {
            simd_json::BorrowedValue::Array(a) => {
                a.iter().for_each(each);
                true
            }
            _ => false,
        }
    }
    fn members<'s>(&'s self, mut each: impl FnMut(&'s str, &'s Self)) -> bool {
        match self {
            simd_json::BorrowedValue::Object(o) => {
                o.iter().for_each(|(k, v)| each(k, v));
                true
            }
            _ => false,
        }
    }
    fn index(&self, at: usize) -> Option<&Self> {
        match self {
            simd_json::BorrowedValue::Array(a) => a.get(at),
            _ => None,
        }
    }
    fn member(&self, key: &str) -> Option<&Self> {
        match self {
            simd_json::BorrowedValue::Object(o) => o.get(key),
            _ => None,
        }
    }
    fn text(&self) -> Option<&str> {
        match self {
            simd_json::BorrowedValue::String(s) => Some(s),
            _ => None,
        }
    }
    fn json(&self) -> String {
        use simd_json::prelude::Writable as _;
        self.encode()
    }
}

impl Tree for jiter::JsonValue<'_> {
    fn kind(&self) -> u8 {
        use jiter::JsonValue as V;
        match self {
            V::Null => NULL,
            V::Bool(_) => BOOL,
            V::Int(_) | V::BigInt(_) | V::Float(_) => NUMBER,
            V::Str(_) => STRING,
            V::Array(_) => ARRAY,
            V::Object(_) => OBJECT,
        }
    }
    fn items<'s>(&'s self, each: impl FnMut(&'s Self)) -> bool {
        match self {
            jiter::JsonValue::Array(a) => {
                a.iter().for_each(each);
                true
            }
            _ => false,
        }
    }
    fn members<'s>(&'s self, mut each: impl FnMut(&'s str, &'s Self)) -> bool {
        match self {
            jiter::JsonValue::Object(o) => {
                o.iter().for_each(|(k, v)| each(k, v));
                true
            }
            _ => false,
        }
    }
    fn index(&self, at: usize) -> Option<&Self> {
        match self {
            jiter::JsonValue::Array(a) => a.get(at),
            _ => None,
        }
    }
    fn member(&self, key: &str) -> Option<&Self> {
        match self {
            // A vector of pairs: a scan is the only lookup jiter offers; the last repeat wins, as in maps.
            jiter::JsonValue::Object(o) => o.iter().rev().find(|(k, _)| k == key).map(|(_, v)| v),
            _ => None,
        }
    }
    fn text(&self) -> Option<&str> {
        match self {
            jiter::JsonValue::Str(s) => Some(s),
            _ => None,
        }
    }
    fn json(&self) -> String {
        // jiter has no writer: each node is written as its callers would, strings escaped by
        // serde_json.
        use jiter::JsonValue as V;
        match self {
            V::Null => "null".into(),
            V::Bool(b) => b.to_string(),
            V::Int(i) => i.to_string(),
            V::BigInt(i) => i.to_string(),
            V::Float(f) => serde_json::to_string(f).unwrap_or_default(),
            V::Str(s) => serde_json::to_string(s.as_ref()).unwrap_or_default(),
            V::Array(a) => {
                let items: Vec<String> = a.iter().map(Tree::json).collect();
                format!("[{}]", items.join(","))
            }
            V::Object(o) => {
                let members: Vec<String> = o
                    .iter()
                    .map(|(k, v)| {
                        format!(
                            "{}:{}",
                            serde_json::to_string(k.as_ref()).unwrap_or_default(),
                            v.json()
                        )
                    })
                    .collect();
                format!("{{{}}}", members.join(","))
            }
        }
    }
}

/// The parse each crate's callers use, owning its buffer where the crate needs one (simd-json
/// parses a mutable, padded copy in place, so the copy is part of every call).
pub fn serde(input: &[u8]) -> Option<serde_json::Value> {
    serde_json::from_slice(input).ok()
}
pub fn struson(input: &[u8]) -> Option<serde_json::Value> {
    use struson::reader::simple::{SimpleJsonReader, ValueReader as _};
    SimpleJsonReader::new(input).read_deserialize().ok()
}
pub fn jiter(input: &[u8]) -> Option<jiter::JsonValue<'_>> {
    jiter::JsonValue::parse(input, false).ok()
}
/// simd-json: the walk runs inside, since its borrowed tree points into the copy.
pub fn with_simd<R>(
    input: &[u8],
    walk: impl FnOnce(&simd_json::BorrowedValue<'_>) -> R,
) -> Option<R> {
    let mut buf = input.to_vec();
    simd_json::to_borrowed_value(&mut buf)
        .ok()
        .map(|v| walk(&v))
}

/// Key-prefix job: members of the root array's objects whose key starts with `n`, plus one.
pub fn key_prefix<T: Tree>(root: &T) -> usize {
    visit_prefix(root, delivery())
}

pub fn visit_prefix<T: Tree>(root: &T, mut emit: impl FnMut(&T)) -> usize {
    let mut found = 0;
    root.items(|item| {
        // Each matched value is delivered (kept from the optimiser), as our selection delivers it.
        item.members(|key, value| {
            if key.starts_with('n') {
                emit(value);
                found += 1;
            }
        });
    });
    1 + found
}

/// Key-wide job: the root object's members whose key starts with `k1`, plus one.
pub fn key_wide<T: Tree>(root: &T) -> usize {
    visit_wide(root, delivery())
}

pub fn visit_wide<T: Tree>(root: &T, mut emit: impl FnMut(&T)) -> usize {
    let mut found = 0;
    root.members(|key, value| {
        if key.starts_with("k1") {
            emit(value);
            found += 1;
        }
    });
    1 + found
}

/// Shape job: every path (array positions folded to `[]`) with the kinds seen there, folded into
/// `kinds`; iterative, so depth never reaches the host stack.
pub fn fold_shape<T: Tree>(root: &T, kinds: &mut HashMap<String, u8>) {
    let mut stack: Vec<(String, &T)> = vec![(String::new(), root)];
    while let Some((path, node)) = stack.pop() {
        if !node.items(|item| stack.push((format!("{path}[]"), item))) {
            node.members(|key, member| stack.push((format!("{path}.{key}"), member)));
        }
        *kinds.entry(path).or_insert(0) |= node.kind();
    }
}

/// Record-shape job: the record's fingerprint by the same entry rule and hash as
/// `partial_json_repair::record_shape` (copied, so the row compares pipelines, never two hashes),
/// with `type` as the discriminator. `entries` is the caller's reused buffer.
pub fn record_shape<T: Tree>(root: &T, entries: &mut Vec<u64>) -> u64 {
    fn fold(a: u64, b: u64) -> u64 {
        let p = u128::from(a) * u128::from(b);
        (p as u64) ^ ((p >> 64) as u64)
    }
    fn mix(a: u64, b: u64) -> u64 {
        fold(a ^ 0x9E37_79B9_7F4A_7C15, b ^ 0xC2B2_AE3D_27D4_EB4F)
    }
    fn hash(bytes: &[u8]) -> u64 {
        let (chunks, tail) = bytes.as_chunks::<8>();
        let mut h = 0x1656_67B1_9E37_79F9 ^ bytes.len() as u64;
        for c in chunks {
            h = fold(h ^ u64::from_le_bytes(*c), 0x9E37_79B9_7F4A_7C15);
        }
        if !tail.is_empty() {
            let mut last = [0u8; 8];
            last[..tail.len()].copy_from_slice(tail);
            h = fold(h ^ u64::from_le_bytes(last), 0xC2B2_AE3D_27D4_EB4F);
        }
        h
    }
    entries.clear();
    let mut stack: Vec<(&T, u64, bool)> = vec![(root, 0x1656_67B1_9E37_79F9, false)];
    while let Some((node, path, disc)) = stack.pop() {
        // The crate kind bits (1, 2, 4, ...) to the library's kind numbers (1, 2, 3, ...).
        let kind = u64::from(node.kind().trailing_zeros() + 1);
        let mut e = mix(path, kind);
        if disc && let Some(text) = node.text() {
            e = mix(e, hash(text.as_bytes()));
        }
        entries.push(e);
        let item = mix(path, 0xA076_1D64_78BD_642F);
        if !node.items(|child| stack.push((child, item, false))) {
            node.members(|key, child| {
                stack.push((child, mix(path, hash(key.as_bytes())), key == "type"));
            });
        }
    }
    entries.sort_unstable();
    entries.dedup();
    entries
        .iter()
        .fold(0xC2B2_AE3D_27D4_EB4F ^ entries.len() as u64, |h, &e| {
            mix(h, e)
        })
}

/// One step of a `get` path.
pub enum Step {
    Key(&'static str),
    Index(usize),
}

/// Get job: the value at `path`, counted as found (1) or not (0) plus one.
/// [`get`]'s `-text` twin: the hit written out as compact JSON text; its length plus one.
pub fn get_text<T: Tree>(root: &T, path: &[Step]) -> usize {
    let mut at = Some(root);
    for step in path {
        at = at.and_then(|node| match step {
            Step::Key(key) => node.member(key),
            Step::Index(i) => node.index(*i),
        });
    }
    1 + at.map_or(0, |node| std::hint::black_box(node.json()).len())
}

pub fn get<T: Tree>(root: &T, path: &[Step]) -> usize {
    let mut at = Some(root);
    for step in path {
        at = at.and_then(|node| match step {
            Step::Key(key) => node.member(key),
            Step::Index(i) => node.index(*i),
        });
    }
    1 + usize::from(at.is_some())
}

impl Tree for sonic_rs::Value {
    fn kind(&self) -> u8 {
        use sonic_rs::{JsonType as J, JsonValueTrait as _};
        match self.get_type() {
            J::Null => NULL,
            J::Boolean => BOOL,
            J::Number => NUMBER,
            J::String => STRING,
            J::Array => ARRAY,
            J::Object => OBJECT,
        }
    }
    fn items<'s>(&'s self, each: impl FnMut(&'s Self)) -> bool {
        use sonic_rs::JsonContainerTrait as _;
        self.as_array().map(|a| a.iter().for_each(each)).is_some()
    }
    fn members<'s>(&'s self, mut each: impl FnMut(&'s str, &'s Self)) -> bool {
        use sonic_rs::JsonContainerTrait as _;
        self.as_object()
            .map(|o| o.iter().for_each(|(k, v)| each(k, v)))
            .is_some()
    }
    fn index(&self, at: usize) -> Option<&Self> {
        use sonic_rs::JsonValueTrait as _;
        self.get(at)
    }
    fn member(&self, key: &str) -> Option<&Self> {
        use sonic_rs::JsonValueTrait as _;
        self.get(key)
    }
    fn text(&self) -> Option<&str> {
        use sonic_rs::JsonValueTrait as _;
        self.as_str()
    }
    fn json(&self) -> String {
        sonic_rs::to_string(self).unwrap_or_default()
    }
}

pub fn sonic(input: &[u8]) -> Option<sonic_rs::Value> {
    sonic_rs::from_slice(input).ok()
}

// Selection jobs as a caller of a tree crate writes them (the queries are `jobs::JQ_JOBS`);
// each answers matches plus one, as every selection subject does (0 is a refusal).

/// One match handed to the caller: kept from the optimiser, or in a `-text` twin row
/// (`jobs::text_mode`) written out as compact JSON text.
fn deliver<T: Tree>(text: bool, node: &T) {
    if text {
        std::hint::black_box(node.json());
    } else {
        std::hint::black_box(node);
    }
}

// Timed jobs consume each hit immediately. Untimed checks use the same
// walk with a collector so a wrong value cannot hide behind an equal count.
fn delivery<T: Tree>() -> impl FnMut(&T) {
    let text = crate::jobs::text_mode();
    move |node| deliver(text, node)
}

/// `search-*`: objects anywhere holding `key`.
pub fn search<T: Tree>(root: &T, key: &str) -> usize {
    visit_search(root, key, delivery())
}

pub fn visit_search<T: Tree>(root: &T, key: &str, mut emit: impl FnMut(&T)) -> usize {
    let mut found = 1;
    let mut stack = vec![root];
    while let Some(node) = stack.pop() {
        let from = stack.len();
        if !node.items(|item| stack.push(item)) {
            node.members(|k, member| {
                if k == key {
                    emit(member);
                    found += 1;
                }
                stack.push(member);
            });
        }
        // The first child is walked first, so hits come in the order the source holds them.
        stack[from..].reverse();
    }
    found
}

/// `path-each`: each root element's `meta.n`.
pub fn path_each<T: Tree>(root: &T) -> usize {
    visit_each(root, delivery())
}

pub fn visit_each<T: Tree>(root: &T, mut emit: impl FnMut(&T)) -> usize {
    let mut found = 1;
    root.items(|item| {
        if let Some(hit) = item.member("meta").and_then(|m| m.member("n")) {
            emit(hit);
            found += 1;
        }
    });
    found
}

/// `path-index`: element 3's `name`.
pub fn path_index<T: Tree>(root: &T) -> usize {
    visit_index(root, delivery())
}

pub fn visit_index<T: Tree>(root: &T, mut emit: impl FnMut(&T)) -> usize {
    root.index(3)
        .and_then(|e| e.member("name"))
        .map_or(1, |hit| {
            emit(hit);
            2
        })
}

/// `value-prefix` and `value-equals`: each root element's `name` string passing `test`.
pub fn name_matches<T: Tree>(root: &T, test: impl Fn(&str) -> bool) -> usize {
    visit_names(root, test, delivery())
}

pub fn visit_names<T: Tree>(
    root: &T,
    test: impl Fn(&str) -> bool,
    mut emit: impl FnMut(&T),
) -> usize {
    let mut found = 1;
    root.items(|item| {
        if let Some(name) = item.member("name")
            && name.text().is_some_and(&test)
        {
            emit(name);
            found += 1;
        }
    });
    found
}

/// `occurrences`: every `..name` with its location built as a path string (what a located query
/// delivers, kept from the optimiser).
pub fn occurrences<T: Tree>(root: &T) -> usize {
    let text = crate::jobs::text_mode();
    visit_occurrences(root, |here, member| {
        std::hint::black_box(here);
        if text {
            std::hint::black_box(member.json());
        }
    })
}

pub fn visit_occurrences<T: Tree>(root: &T, mut emit: impl FnMut(&String, &T)) -> usize {
    let mut found = 1;
    let mut stack: Vec<(String, &T)> = vec![(String::from("$"), root)];
    while let Some((path, node)) = stack.pop() {
        let mut at = 0;
        if !node.items(|item| {
            stack.push((format!("{path}[{at}]"), item));
            at += 1;
        }) {
            node.members(|k, member| {
                let here = format!("{path}['{k}']");
                if k == "name" {
                    emit(&here, member);
                    found += 1;
                }
                stack.push((here, member));
            });
        }
    }
    found
}

/// `select-records`: a record holding `type`, or an array whose first element holds `id`.
pub fn select_record<T: Tree>(record: &T) -> bool {
    record.member("type").is_some() || record.index(0).and_then(|e| e.member("id")).is_some()
}

/// `nested`: the record's `raw` string, itself parsed.
pub fn raw<T: Tree>(record: &T) -> Option<&str> {
    record.member("raw").and_then(Tree::text)
}

/// One step of a rival-suite query (rsonpath's benchmark queries): a member, an element, any one
/// child, or every descendant-or-self (JSONPath `..`, the next step then applies to each).
#[derive(Clone, Copy)]
pub enum Q {
    Key(&'static str),
    Index(usize),
    Any,
    Desc,
}

/// Select source occurrences. Nested roots can reach the same subtree through multiple paths.
pub fn query<T: Tree>(root: &T, steps: &[Q]) -> usize {
    let text = crate::jobs::text_mode();
    let nodes = query_nodes(root, steps);
    for hit in &nodes {
        deliver(text, *hit);
    }
    nodes.len() + 1
}

// Keep the timed traversal and the untimed value inspection on the same path.
pub(crate) fn query_nodes<'a, T: Tree>(root: &'a T, steps: &[Q]) -> Vec<&'a T> {
    let mut nodes = vec![root];
    let mut next = Vec::new();
    let mut descended = false;
    for step in steps {
        next.clear();
        // Only a second descent can overlap. Keep the pending roots, not every visited node.
        // An ancestor is visited before its descendants. Expand their union in first-hit order.
        let mut pending = (matches!(step, Q::Desc) && descended && nodes.len() > 1).then(|| {
            nodes
                .iter()
                .map(|&v| std::ptr::from_ref(v))
                .collect::<std::collections::HashSet<_>>()
        });
        descended |= matches!(step, Q::Desc);
        for &node in &nodes {
            match *step {
                Q::Key(key) => next.extend(node.member(key)),
                Q::Index(at) => next.extend(node.index(at)),
                Q::Any => {
                    if !node.items(|item| next.push(item)) {
                        node.members(|_, member| next.push(member));
                    }
                }
                Q::Desc => {
                    if pending
                        .as_mut()
                        .is_some_and(|roots| !roots.remove(&std::ptr::from_ref(node)))
                    {
                        continue;
                    }
                    let mut stack = vec![node];
                    while let Some(at) = stack.pop() {
                        if let Some(roots) = &mut pending {
                            roots.remove(&std::ptr::from_ref(at));
                        }
                        next.push(at);
                        let mut children = Vec::new();
                        if !at.items(|item| children.push(item)) {
                            at.members(|_, member| children.push(member));
                        }
                        stack.extend(children.into_iter().rev());
                    }
                }
            }
        }
        core::mem::swap(&mut nodes, &mut next);
    }
    nodes
}
