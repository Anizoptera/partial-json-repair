//! Write the value-only protocol without recursing or serializing a preceding reading again.

use alloc::collections::BTreeMap;
use alloc::string::{String, ToString};
use alloc::vec;
use alloc::vec::Vec;
use core::fmt::Write;

use crate::transfer_index::{Index, Key};
use crate::transfer_protocol::{COPY, LENGTH, REMOVE, REPLACE, TEXT};
use crate::{AzaJson, AzaJsonNumber, AzaJsonString};

#[derive(Default)]
pub(crate) struct Writer {
    pub out: String,
    path: Vec<AzaJsonString<'static>>,
    operations: usize,
}

impl Writer {
    pub fn begin(&mut self, sequence: usize) {
        self.out.clear();
        let _ = write!(self.out, "[{sequence},[");
        self.operations = 0;
    }

    pub fn finish(&mut self) -> Option<Vec<u8>> {
        if self.operations == 0 {
            self.out.clear();
            return None;
        }
        self.out.push_str("]]\n");
        Some(core::mem::take(&mut self.out).into_bytes())
    }

    fn path(&mut self, path: &[Key<'_>]) {
        let mut keep = 0;
        for (old, key) in self.path.iter().zip(path) {
            let equal = match key {
                Key::Name(name) => old.bytes() == name.bytes(),
                Key::Index(index) => old.text().is_some_and(|text| text == index.to_string()),
            };
            if !equal {
                break;
            }
            keep += 1;
        }
        let _ = write!(self.out, "[{keep}");
        self.path.truncate(keep);
        for key in &path[keep..] {
            self.out.push(',');
            let owned = match key {
                Key::Name(name) => (*name).clone().into_owned(),
                Key::Index(index) => AzaJsonString::from(index.to_string()),
            };
            owned.write_json(&mut self.out);
            self.path.push(owned);
        }
        self.out.push(']');
    }

    fn start(&mut self, kind: usize, path: &[Key<'_>]) {
        if self.operations != 0 {
            self.out.push(',');
        }
        self.operations += 1;
        let _ = write!(self.out, "[{kind},");
        self.path(path);
    }

    pub fn copy(&mut self, path: &[Key<'_>], from: &[Key<'_>]) {
        self.start(COPY, path);
        self.out.push(',');
        self.path(from);
        self.out.push(']');
    }

    pub fn remove(&mut self, path: &[Key<'_>]) {
        self.start(REMOVE, path);
        self.out.push(']');
    }

    pub fn length(&mut self, path: &[Key<'_>], length: usize) {
        self.start(LENGTH, path);
        let _ = write!(self.out, ",{length}]");
    }

    pub fn placeholder(&mut self, path: &[Key<'_>]) {
        self.start(REPLACE, path);
        self.out.push_str(",[[\"null\"]]]");
    }

    pub fn text(&mut self, path: &[Key<'_>], old: &AzaJsonString<'_>, new: &AzaJsonString<'_>) {
        let edits = crate::transfer_text::edits(old, new);
        if edits.is_empty() {
            return;
        }
        self.start(TEXT, path);
        self.out.push_str(",[");
        for (index, (start, removed, insert)) in edits.into_iter().enumerate() {
            if index != 0 {
                self.out.push(',');
            }
            let _ = write!(self.out, "[{start},{removed},");
            AzaJsonString::from(insert).write_json(&mut self.out);
            self.out.push(']');
        }
        self.out.push_str("]]");
    }

    pub fn replace(
        &mut self,
        index: &Index<'_>,
        at: usize,
        prior: &BTreeMap<usize, usize>,
    ) -> Vec<(usize, usize)> {
        self.start(REPLACE, &index.path(at));
        self.out.push_str(",[");
        let mut table = vec![(at, false)];
        let mut children = BTreeMap::new();
        let mut moves = Vec::new();
        let mut cursor = 0;
        // Discover table slots before writing shells. A deferred subtree needs only its null
        // slot and a prior-reading copy; its descendants and payload never enter this table.
        while cursor < table.len() {
            let (at, deferred) = table[cursor];
            if !deferred {
                for (_, child) in &index.nodes[at].children {
                    let node = &index.nodes[*child];
                    let from = prior.get(&node.identity).copied();
                    children.insert(*child, table.len());
                    table.push((*child, from.is_some()));
                    if let Some(old) = from {
                        moves.push((*child, old));
                    }
                }
            }
            cursor += 1;
        }
        for (slot, (at, deferred)) in table.into_iter().enumerate() {
            if slot != 0 {
                self.out.push(',');
            }
            let node = &index.nodes[at];
            if deferred {
                self.out.push_str("[\"null\"]");
                continue;
            }
            match node.value.clone() {
                AzaJson::Null => self.out.push_str("[\"null\"]"),
                AzaJson::Undefined => self.out.push_str("[\"undefined\"]"),
                AzaJson::Bool(value) => {
                    let _ = write!(self.out, "[\"boolean\",{value}]");
                }
                AzaJson::String(text) => {
                    self.out.push_str("[\"string\",");
                    text.write_json(&mut self.out);
                    self.out.push(']');
                }
                AzaJson::Number(AzaJsonNumber::Exact(text)) => {
                    self.out.push_str("[\"exact\",");
                    AzaJsonString::from(text.as_ref()).write_json(&mut self.out);
                    self.out.push(']');
                }
                AzaJson::Number(AzaJsonNumber::Double(value)) => {
                    self.out.push_str("[\"number\",\"");
                    if value.is_nan() {
                        self.out.push_str("NaN");
                    } else if value.is_infinite() {
                        self.out.push_str(if value.is_sign_negative() {
                            "-Infinity"
                        } else {
                            "Infinity"
                        });
                    } else if value == 0.0 && value.is_sign_negative() {
                        self.out.push_str("-0");
                    } else {
                        crate::canonical::write_f64(value, &mut self.out);
                    }
                    self.out.push_str("\"]");
                }
                AzaJson::Array(_) | AzaJson::Object(_) => {
                    match node.value {
                        AzaJson::Array(items) => {
                            let _ = write!(self.out, "[\"array\",{},[", items.len());
                        }
                        AzaJson::Object(object) => {
                            let _ = write!(self.out, "[\"object\",{},[", object.null_prototype());
                        }
                        _ => {}
                    }
                    for (position, (key, child)) in node.children.iter().enumerate() {
                        if position != 0 {
                            self.out.push(',');
                        }
                        self.out.push('[');
                        match key {
                            Key::Name(name) => name.write_json(&mut self.out),
                            Key::Index(at) => {
                                let _ = write!(self.out, "\"{at}\"");
                            }
                        }
                        if let Some(reference) = children.get(child) {
                            let _ = write!(self.out, ",{reference}]");
                        }
                    }
                    self.out.push_str("]]");
                }
            }
        }
        self.out.push_str("]]");
        moves
    }
}
