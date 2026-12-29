//! Merging two JSON objects by top-level key without decoding them.
//!
//! Job: a caller keeps a JSON object (a database cell, a file) and merges an incoming object into
//! it: stored members keep their order, an incoming value replaces the stored one under the same
//! key, keys only the incoming object has are appended. Decoding both into maps and serialising the
//! result reads every value twice and writes it once more, although an unchanged member only needs
//! its bytes copied. One walk checks each input and locates its top-level members.
//! The result is assembled from slices of the two
//! sources, so nothing is re-encoded.
//!
//! Damaged input is recovered, never refused: input the strict parse refuses is repaired and the
//! repair is walked instead, so damage is never copied out. Values stay immutable (no mutable tree): no caller job needs editing in place.

use alloc::borrow::Cow;
use alloc::boxed::Box;
use alloc::string::String;
use alloc::vec;
use alloc::vec::Vec;

use crate::AzaJsonParser;

/// Why two inputs could not be merged: a merge of objects has no meaning for a root that is not
/// one, so the caller chooses what to keep (the incoming text, for the job this serves).
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum AzaJsonMergeFailure {
    /// The stored input holds no JSON object at its root, even after recovery.
    StoredNotObject,
    /// The incoming input holds no JSON object at its root, even after recovery.
    IncomingNotObject,
}

/// Merges `incoming` into `stored` by top-level key: stored order kept, incoming values win,
/// incoming-only keys appended in their order. Clean input is copied, never decoded.
///
/// # Errors
/// Either root is not an object, even after recovery.
pub fn merge_objects(stored: &[u8], incoming: &[u8]) -> Result<Vec<u8>, AzaJsonMergeFailure> {
    merge_objects_with(stored, incoming, |_, _, _| None)
}

/// [`merge_objects`], with `resolve(key, stored_value, incoming_value)` choosing the text of a
/// member both sides hold; `None` keeps the incoming value. Each value is its JSON source text.
/// Job: a key whose old and new values combine (a list that keeps earlier entries) while every
/// other member is copied.
///
/// # Errors
/// Either root is not an object, even after recovery.
pub fn merge_objects_with(
    stored: &[u8],
    incoming: &[u8],
    mut resolve: impl FnMut(&str, &str, &str) -> Option<String>,
) -> Result<Vec<u8>, AzaJsonMergeFailure> {
    let (source, stored) = object(stored).ok_or(AzaJsonMergeFailure::StoredNotObject)?;
    let (fresh, incoming) = object(incoming).ok_or(AzaJsonMergeFailure::IncomingNotObject)?;
    // The document's key index (hashed, falling back to an ordered tier when keys are crafted to
    // collide), keyed by incoming member number, reading key bytes in place: no key is copied.
    // `last[first]` is the winning (last) member of the name first seen at `first`, as reading
    // the object into a map keeps it. A `BTreeMap<&str, _>` here spent about 40% of a wide merge
    // in key comparisons.
    let incoming_key = |at: usize| incoming.members.get(at).map(|m| m.key(&fresh).as_bytes());
    let mut index = crate::document::key_index::KeyIndex::default();
    let mut last: Vec<usize> = (0..incoming.members.len()).collect();
    // What to append: no member a later one of its name replaces, and none a stored member took.
    let mut appended = vec![true; incoming.members.len()];
    for (at, member) in incoming.members.iter().enumerate() {
        let key = crate::AzaJsonString::Text(member.key(&fresh).into());
        if let Some(first) = index.claim(&key, at, &incoming_key) {
            appended[last[first]] = false;
            last[first] = at;
        }
    }
    let wanted = |key: &str| {
        index
            .get(&crate::AzaJsonString::Text(key.into()), &incoming_key)
            .map(|first| last[first])
    };
    let mut out = String::with_capacity(source.len() + fresh.len());
    let mut cursor = stored.start;
    for member in &stored.members {
        let key = member.key(&source);
        let Some(index) = wanted(key) else {
            continue;
        };
        appended[index] = false;
        let new_value = incoming.members[index].value_in(&fresh);
        out.push_str(&source[cursor..member.value.0]);
        match resolve(key, member.value_in(&source), new_value) {
            Some(text) => out.push_str(&text),
            None => out.push_str(new_value),
        }
        cursor = member.value.1;
    }
    // Appended members go right after the last stored member, before any layout ahead of `}`.
    let insert_at = stored
        .members
        .last()
        .map_or(stored.start + 1, |last| last.value.1);
    out.push_str(&source[cursor..insert_at]);
    let mut first = stored.members.is_empty();
    for (index, member) in incoming.members.iter().enumerate() {
        if !appended[index] {
            continue;
        }
        if !first {
            out.push(',');
        }
        first = false;
        out.push_str(member.head(&fresh));
        out.push_str(member.value_in(&fresh));
    }
    out.push_str(&source[insert_at..stored.end]);
    Ok(out.into_bytes())
}

/// One top-level member, as the text has it.
struct Member {
    /// From the opening to the closing quote.
    key: (usize, usize),
    /// The key without its escapes, for one that has any. Almost none has, so locating an object
    /// copies no key.
    decoded: Option<Box<str>>,
    value: (usize, usize),
}

impl Member {
    fn key<'t>(&'t self, text: &'t str) -> &'t str {
        match &self.decoded {
            None => &text[self.key.0 + 1..self.key.1],
            Some(key) => key,
        }
    }

    fn value_in<'t>(&self, text: &'t str) -> &'t str {
        &text[self.value.0..self.value.1]
    }

    /// `"key":` as the clean source spells it, so copying it never encodes the key again.
    fn head<'t>(&self, text: &'t str) -> &'t str {
        &text[self.key.0..self.value.0]
    }
}

/// An object root's span in its text and its members in source order.
struct Object {
    start: usize,
    end: usize,
    members: Vec<Member>,
}

/// The input as clean text with its object located: borrowed when a strict parse proves it clean,
/// else its repair. `None` when no object root exists.
///
/// Why no parse: only the root's members are wanted, and a document of everything in them cost a
/// merge of long texts twice as much as the check that meets them on its way.
fn object(input: &[u8]) -> Option<(Cow<'_, str>, Object)> {
    let text = partial_json_repair_kernels::utf8_text(input);
    if let Some(text) = text
        && let Some(object) = checked(text)
    {
        return Some((Cow::Borrowed(text), object));
    }
    // The repair is clean JSON text, so it is walked the same way. Noting the members while it is spelled
    // would save two of the twelve or more instructions a byte this path takes, and make each repair
    // that merges nothing carry the list.
    let crate::AzaJsonString::Text(text) = AzaJsonParser::repair_after_object_check(input)? else {
        return None;
    };
    let object = checked(&text)?;
    Some((text, object))
}

/// The object root of `text` and its top-level members in source order, every repeat kept; `None`
/// when `text` is no JSON object. One read both checks the text and meets the members, and builds
/// nothing else.
fn checked(text: &str) -> Option<Object> {
    let start = text.len() - text.trim_ascii_start().len();
    let end = text.trim_ascii_end().len();
    let json = text.get(start..end)?;
    let bytes = json.as_bytes();
    // Where the text before `at` ends, without the layout after it.
    let before = |at: usize| bytes[..at].trim_ascii_end().len();
    let mut members: Vec<Member> = Vec::new();
    let mut spelled = true;
    let max_depth = AzaJsonParser::default().max_depth.get();
    let object = crate::yy::recover::is_object(bytes, max_depth, |met| {
        // A comma ends each value but the last.
        if let Some(last) = members.last_mut() {
            last.value.1 = start + before(met.after);
        }
        let decoded = bytes[met.quote..met.close].contains(&b'\\').then(|| {
            let key = decoded(&json[met.quote..=met.close]);
            spelled &= key.is_some();
            key.unwrap_or_default().into_boxed_str()
        });
        members.push(Member {
            key: (start + met.quote, start + met.close),
            decoded,
            value: (start + met.value, 0),
        });
    });
    if !object || !spelled {
        return None;
    }
    // The closer of the root ends the last one.
    if let Some(last) = members.last_mut() {
        last.value.1 = start + before(json.len() - 1);
    }
    Some(Object {
        start,
        end,
        members,
    })
}

/// The text of a key spelled with escapes, quotes included.
fn decoded(key: &str) -> Option<String> {
    let read = AzaJsonParser::strict().parse(key).ok()?.value;
    let crate::AzaJson::String(text) = read.root() else {
        return None;
    };
    Some(String::from(text.as_str()?))
}

#[cfg(test)]
mod tests {
    use super::{AzaJsonMergeFailure, merge_objects, merge_objects_with};
    use alloc::string::String;

    fn merged(stored: &str, incoming: &str) -> String {
        String::from_utf8(merge_objects(stored.as_bytes(), incoming.as_bytes()).expect("objects"))
            .expect("utf-8")
    }

    #[test]
    fn keeps_stored_order_copies_untouched_bytes_and_appends_new_keys() {
        assert_eq!(
            merged(
                r#"{"a": 1,  "t":[1, 2],"b":"x" }"#,
                r#"{"t":[3],"c": true}"#
            ),
            r#"{"a": 1,  "t":[3],"b":"x","c": true }"#
        );
    }

    #[test]
    fn merges_into_an_empty_object_and_from_one() {
        assert_eq!(merged("{}", r#"{"c":1}"#), r#"{"c":1}"#);
        assert_eq!(merged(r#"{"a":1}"#, "{ }"), r#"{"a":1}"#);
    }

    #[test]
    fn the_last_repeated_incoming_key_wins_once() {
        assert_eq!(merged(r#"{"a":1}"#, r#"{"b":1,"b":2}"#), r#"{"a":1,"b":2}"#);
        assert_eq!(merged(r#"{"b":0}"#, r#"{"b":1,"b":2}"#), r#"{"b":2}"#);
    }

    #[test]
    fn copies_an_appended_key_as_spelled() {
        assert_eq!(merged("{}", r#"{"é":1}"#), r#"{"é":1}"#);
    }

    #[test]
    fn resolves_a_shared_key_with_caller_code() {
        let out = merge_objects_with(
            br#"{"t":[1],"a":0}"#,
            br#"{"t":[2],"a":1}"#,
            |key, old, new| {
                (key == "t").then(|| {
                    alloc::format!("[{},{}]", &old[1..old.len() - 1], &new[1..new.len() - 1])
                })
            },
        )
        .expect("objects");
        assert_eq!(out, br#"{"t":[1,2],"a":1}"#);
    }

    #[test]
    fn a_recovered_object_with_intact_spelling_stays_borrowed() {
        let source = b"before {\"a\":1} after";
        let (text, _) = super::object(source).expect("object in prose");
        assert_eq!(text.as_ptr(), source[7..].as_ptr());
    }

    #[test]
    fn merges_damaged_input_as_its_repair_and_copies_no_damage() {
        let damaged = r#"{'a': 1, "b": true,}"#;
        let repaired = crate::repair(damaged).expect("repairable").value;
        let out = merged(damaged, r#"{"c":2}"#);
        assert_eq!(out, merged(repaired.as_str().expect("text"), r#"{"c":2}"#));
        assert!(!out.contains('\'') && !out.contains(",}"), "{out}");
    }

    #[test]
    fn copies_a_key_holding_an_escaped_quote() {
        assert_eq!(merged("{}", r#"{"a\"b":1}"#), r#"{"a\"b":1}"#);
    }

    #[test]
    fn an_escaped_key_matches_its_decoded_spelling() {
        assert_eq!(merged(r#"{"ab":0}"#, r#"{"a\u0062":1}"#), r#"{"ab":1}"#);
        assert_eq!(
            merged(r#"{"a\u0062":0,"c":2}"#, r#"{"ab":1}"#),
            r#"{"a\u0062":1,"c":2}"#
        );
    }

    /// One past the clean value that starts at `at`.
    fn value_end(bytes: &[u8], mut at: usize) -> usize {
        let (mut depth, mut inside) = (0usize, false);
        loop {
            let byte = bytes[at];
            at += 1;
            match byte {
                b'\\' if inside => at += 1,
                b'"' => inside = !inside,
                _ if inside => {}
                b'{' | b'[' => depth += 1,
                b'}' | b']' if depth > 0 => depth -= 1,
                b'}' | b']' | b',' | b' ' if depth == 0 => return at - 1,
                _ => continue,
            }
            if depth == 0 && !inside && matches!(byte, b'"' | b'}' | b']') {
                return at;
            }
        }
    }

    /// The object root of CLEAN text and its top-level members in source order, every repeat kept.
    fn located(text: &str) -> Option<super::Object> {
        let bytes = text.as_bytes();
        let ws = |mut at: usize| {
            while matches!(bytes.get(at), Some(b' ' | b'\t' | b'\n' | b'\r')) {
                at += 1;
            }
            at
        };
        let start = ws(0);
        if bytes.get(start) != Some(&b'{') {
            return None;
        }
        let mut members = alloc::vec::Vec::new();
        let mut at = ws(start + 1);
        if bytes.get(at) == Some(&b'}') {
            return Some(super::Object {
                start,
                end: at + 1,
                members,
            });
        }
        loop {
            // A key: its body runs to the first unescaped quote.
            let body = at + 1;
            let close = value_end(bytes, at) - 1;
            let decoded = match text[body..close].contains('\\') {
                true => Some(super::decoded(&text[at..=close])?.into_boxed_str()),
                false => None,
            };
            let value = ws(ws(close + 1) + 1);
            let end = value_end(bytes, value);
            members.push(super::Member {
                key: (at, close),
                decoded,
                value: (value, end),
            });
            at = ws(end);
            match bytes.get(at)? {
                b',' => at = ws(at + 1),
                b'}' => {
                    return Some(super::Object {
                        start,
                        end: at + 1,
                        members,
                    });
                }
                _ => return None,
            }
        }
    }

    /// The check meets the members a walk over proven text finds, wherever layout and escapes stand.
    #[test]
    fn the_check_meets_the_members_the_walk_finds() {
        for text in [
            "{}",
            "{ }",
            r#"{"a":1}"#,
            " {\n \"a\" : [1, {\"b\": \"}\"}] ,\t\"c\":\"x,y\" , \"a\": null }\n",
            r#"{"k":{"n":[[],{}]},"s":"q\"uote","t":true,"f":-1.5e3}"#,
            r#"{"":0,"a\"":"\\" , "é\u0062" :{} }"#,
        ] {
            let spans = |object: super::Object| {
                let members: alloc::vec::Vec<_> = object
                    .members
                    .iter()
                    .map(|member| {
                        let (head, value) = (String::from(member.head(text)), member.value);
                        (String::from(member.key(text)), head, value)
                    })
                    .collect();
                (object.start, object.end, members)
            };
            let checked = spans(super::checked(text).expect("an object"));
            assert_eq!(checked, spans(located(text).expect("walk")), "{text}");
        }
        for text in ["", "[1]", "{\"a\":1,}", "{\"a\":1} 2", "{\"a\":\"\n\"}"] {
            assert!(super::checked(text).is_none(), "{text}");
        }
    }

    #[test]
    fn refuses_a_root_that_is_not_an_object() {
        assert_eq!(
            merge_objects(b"[1]", b"{}"),
            Err(AzaJsonMergeFailure::StoredNotObject)
        );
        assert_eq!(
            merge_objects(b"{}", b"no json"),
            Err(AzaJsonMergeFailure::IncomingNotObject)
        );
    }
}
