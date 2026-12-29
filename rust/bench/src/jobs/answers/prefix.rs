//! Project the generated record grammar at a byte boundary. Completed
//! tokens come from serde. No repair or stream implementation supplies
//! expected content. Reject unexpected syntax instead of skipping a token.
use serde_json::{Value, json};

#[derive(Clone, Default)]
pub(super) struct Prefix {
    root: Value,
    path: Vec<Value>,
    key: Option<String>,
    start: usize,
    cursor: usize,
    escaped: bool,
    closed: bool,
}

impl Prefix {
    fn parent(&mut self) -> &mut Value {
        let mut node = &mut self.root;
        for step in &self.path {
            node = if let Some(key) = step.as_str() {
                &mut node[key]
            } else {
                &mut node[step.as_u64().unwrap() as usize]
            };
        }
        node
    }

    fn put(&mut self, value: Value, open: bool) {
        let key = self.key.take();
        let at = match self.parent() {
            Value::Null => {
                self.root = value;
                return;
            }
            Value::Object(map) => {
                let key = key.unwrap();
                map.insert(key.clone(), value);
                json!(key)
            }
            Value::Array(items) => {
                items.push(value);
                json!(items.len() - 1)
            }
            _ => panic!("expected generated container"),
        };
        if open {
            self.path.push(at);
        }
    }

    fn is_key(&mut self) -> bool {
        self.key.is_none() && self.parent().is_object()
    }

    // The dirty fixture uses single quotes and literal newlines but no
    // escapes in those strings. UTF-8 fragments wait for their final byte.
    fn string(token: &[u8]) -> Value {
        if token[0] == b'\'' {
            return json!(std::str::from_utf8(&token[1..]).unwrap());
        }
        serde_json::from_slice(&[token, b"\""].concat()).expect("generated string")
    }

    pub(super) fn snapshot(&mut self, bytes: &[u8]) -> Value {
        while self.cursor < bytes.len() {
            let b = bytes[self.cursor];
            let first = bytes[self.start];
            if self.start < self.cursor {
                if matches!(first, b'"' | b'\'') {
                    // A value's final quote still needs its follower to settle whether
                    // it closes the token or belongs to the text. A key names its member.
                    if !self.escaped
                        && b == first
                        && !self.is_key()
                        && self.cursor + 1 == bytes.len()
                    {
                        break;
                    }
                    if !self.escaped && b == first {
                        let value = Self::string(&bytes[self.start..self.cursor]);
                        if self.is_key() {
                            self.key = Some(value.as_str().unwrap().into());
                        } else {
                            self.put(value, false);
                        }
                        self.start = self.cursor + 1;
                    }
                    self.escaped = !self.escaped && b == b'\\';
                } else if first == b'/' {
                    if b == b'\n' {
                        self.start = self.cursor + 1;
                    }
                } else if !b.is_ascii_alphanumeric() && b != b'.' {
                    let word = &bytes[self.start..self.cursor];
                    if self.is_key() {
                        self.key = Some(std::str::from_utf8(word).unwrap().into());
                    } else {
                        self.put(
                            serde_json::from_slice(word).expect("generated scalar"),
                            false,
                        );
                    }
                    self.start = self.cursor;
                    continue;
                }
            } else {
                match b {
                    b'{' => self.put(json!({}), true),
                    b'[' => self.put(json!([]), true),
                    b'}' | b']' => {
                        // Closing the last child returns to the root. Only
                        // the next closer can finish the root itself.
                        self.closed = self.path.pop().is_none();
                    }
                    b':' | b',' | b' ' | b'\n' => (),
                    _ => {
                        self.cursor += 1;
                        continue;
                    }
                }
                self.start += 1;
            }
            self.cursor += 1;
        }
        let tail = &bytes[self.start..self.cursor];
        let mut path = self.path.clone();
        let mut kind = "between";
        let mut text = tail;
        let mut visible = None;
        // A lone slash is still an unfinished token until the second
        // byte identifies the comment.
        if tail.starts_with(b"//") {
            text = &[];
        } else if !self.is_key() && (self.key.is_some() || !tail.is_empty()) {
            if let Some(key) = &self.key {
                path.push(json!(key));
            } else {
                path.push(json!(self.parent().as_array().unwrap().len()));
            }
            if matches!(tail.first(), Some(b'"' | b'\'')) {
                kind = "string";
                let len = std::str::from_utf8(tail).map_or_else(|e| e.valid_up_to(), str::len);
                let split = len - usize::from(self.escaped);
                visible = Some(Self::string(&tail[..split]));
                text = &tail[split..len];
            } else {
                kind = "missing";
            }
        }
        let mut cut = json!({"kind":kind,"path":path});
        if !text.is_empty() {
            cut["text"] = json!(std::str::from_utf8(text).unwrap());
        }
        let mut snapshot = self.clone();
        if let Some(string) = visible {
            snapshot.put(string, false);
        }
        if self.closed {
            cut = Value::Null;
        }
        Value::Array(vec![snapshot.root, cut])
    }
}
