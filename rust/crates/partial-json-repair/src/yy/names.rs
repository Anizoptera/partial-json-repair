//! Whether a text can hold a key at all, told without reading it as JSON.

use partial_json_repair_kernels::lacks_all;

/// How far `text` holds none of `names` and no backslash, so that no reading of a value in front of that
/// has such a key. Asked once of many short values: of each it costs more than counting its brackets. 0
/// where only another reader tells.
pub(crate) fn free_of(text: &[u8], names: &[&[u8]]) -> usize {
    if !names.iter().all(|name| searchable(name)) {
        return 0;
    }
    names.iter().fold(text.len(), |free, name| {
        partial_json_repair_kernels::label_or_backslash(&text[..free], name)
    })
}

/// Whether neither one of `names` stands in `text` nor an escape that may spell one.
///
/// Up to the first backslash that takes the search for a name alone. Behind it each block is read once for
/// all: from the first and last byte of a name and from what most often follows a backslash. Only a block
/// that has such is asked in full.
pub(crate) fn spells_none(text: &[u8], names: &[&[u8]]) -> bool {
    // A solidus is spelled with an escape no other name can have.
    if names.iter().any(|name| name.contains(&b'/')) {
        return free_of(text, names) == text.len();
    }
    if !names.iter().all(|name| searchable(name)) {
        return false;
    }
    let mut from = free_of(text, names);
    while let Some((block, next)) = text[from..]
        .first_chunk::<64>()
        .zip(text[from..].get(1..).and_then(<[u8]>::first_chunk::<64>))
    {
        let odd = block.iter().zip(next).fold(0, |any, (&b, &n)| {
            let usual = u8::from(n == b'"')
                | u8::from(n == b'\\')
                | u8::from(n == b'n')
                | u8::from(n == b't');
            any | u8::from(b == b'\\') & (usual ^ 1)
        });
        if odd != 0 && spells_letters(block, next) {
            return false;
        }
        for name in names {
            let gap = name.len() - 1;
            let Some(ends) = text[from..].get(gap..).and_then(<[u8]>::first_chunk::<64>) else {
                return ends_without(&text[from..], names);
            };
            let (first, last) = (name[0], name[gap]);
            let any = block.iter().zip(ends).fold(0, |any, (&head, &tail)| {
                any | u8::from(head == first) & u8::from(tail == last)
            });
            let at = &text[from..from + 64 + gap];
            if any != 0 && partial_json_repair_kernels::find(at, name) < at.len() {
                return false;
            }
        }
        from += 64;
    }
    ends_without(&text[from..], names)
}

/// [`spells_none`] of what is left behind the last whole block.
fn ends_without(text: &[u8], names: &[&[u8]]) -> bool {
    let free = free_of(text, names);
    // Most text of a reply holds escapes, and those spell no letter.
    let rest = &text[free..];
    free == text.len()
        || rest[0] == b'\\'
            && !spells_letters(rest, &rest[1..])
            && !rest.ends_with(b"\\")
            && (names.iter())
                .all(|name| partial_json_repair_kernels::find(rest, name) == rest.len())
}

/// The start of an escape of the first 256 characters: no other spells an ASCII letter.
const LOW_ESCAPE: &[u8] = b"\\u00";

/// Whether `name` can stand in no key of `json`. For JSON alone, or a reader that answers only if it is:
/// there no escape but `\u` spells a letter, whatever stands behind a backslash.
pub(crate) fn json_lacks(json: &[u8], name: &[u8]) -> bool {
    plain(name)
        && (lacks_all(json, [name, LOW_ESCAPE]) || lacks_all(json, [name]) && !spells_ascii(json))
}

/// Whether an escape in `json` may spell a key `name` that does not stand there in its own bytes.
pub(crate) fn json_may_spell(json: &[u8], name: &[u8]) -> bool {
    !plain(name) || spells_ascii(json)
}

/// Whether only `\u` with an ASCII character can spell a part of `name` in JSON.
pub(crate) fn plain(name: &[u8]) -> bool {
    searchable(name) && name.is_ascii() && !name.contains(&b'/')
}

/// Whether no key of `json` is a built-in dangerous one: each holds `__` or is `constructor`.
pub(crate) fn json_lacks_dangerous(json: &[u8]) -> bool {
    lacks_all(json, [b"__", b"constructor", LOW_ESCAPE])
        || lacks_all(json, [b"__", b"constructor"]) && !spells_ascii(json)
}

/// Whether `json` holds what may be an escape of a visible ASCII character: `\u0020` to `\u007f`.
fn spells_ascii(json: &[u8]) -> bool {
    let mut from = 0;
    loop {
        let rest = &json[from..];
        let at = partial_json_repair_kernels::find(rest, LOW_ESCAPE);
        match rest.get(at + 4) {
            None => return false,
            Some(b'2'..=b'7') => return true,
            Some(_) => from += at + 4,
        }
    }
}

/// Whether a backslash in `text` stands before anything but a letter of the short escapes. `next`: the
/// same text from its second byte on. The second one of a pair counts as well: in damaged text it may be
/// the start of an escape.
fn spells_letters(text: &[u8], next: &[u8]) -> bool {
    // Summed in bytes, which the compiler keeps in whole registers.
    text.iter().zip(next).fold(0, |any, (&b, &n)| {
        let short = u8::from(n == b'"')
            | u8::from(n == b'\\')
            | u8::from(n == b'/')
            | u8::from(n == b'b')
            | u8::from(n == b'f')
            | u8::from(n == b'n')
            | u8::from(n == b'r')
            | u8::from(n == b't');
        any | u8::from(b == b'\\') & (short ^ 1)
    }) != 0
}

/// Whether `label` stands in the input as it is: one that is spelled with escapes does not.
pub(crate) fn searchable(label: &[u8]) -> bool {
    !label.is_empty() && !label.iter().any(|&b| matches!(b, b'"' | b'\\') || b < 0x20)
}

#[cfg(test)]
mod tests {
    use super::{searchable, spells_none};
    use alloc::{string::ToString, vec::Vec};

    /// At every place around the blocks: a name, half of one, and each escape there is.
    #[test]
    fn one_pass_finds_what_a_look_at_each_byte_finds() {
        let names: [&[u8]; 3] = [b"id", b"content", b"m"];
        let slow = |text: &[u8], names: &[&[u8]]| {
            let escape = |at: usize| match text.get(at + 1) {
                Some(b'"' | b'\\' | b'/' | b'b' | b'f' | b'n' | b'r' | b't') => false,
                _ => text[at] == b'\\',
            };
            names.iter().all(|name| searchable(name))
                && !(0..text.len())
                    .any(|at| escape(at) || names.iter().any(|name| text[at..].starts_with(name)))
        };
        let puts: [&[u8]; 12] = [
            b"id",
            b"i",
            b"content",
            b"conten_",
            b"m",
            b"\\",
            b"\\n",
            b"\\\\",
            b"\\r\\/\\b\\f",
            b"\\u00e9",
            b"\\x",
            b"\\\"\\t",
        ];
        for len in [0, 1, 7, 63, 64, 65, 66, 128, 134, 200] {
            let plain: Vec<u8> = (0..len).map(|at| b"a c_t e\\n"[at % 9]).collect();
            for names in [&names[..], &names[..1], &names[1..2]] {
                assert_eq!(spells_none(&plain, names), slow(&plain, names), "{len}");
                for put in puts {
                    for at in 0..(len + 1).saturating_sub(put.len()) {
                        let mut text = plain.clone();
                        text[at..at + put.len()].copy_from_slice(put);
                        assert_eq!(
                            spells_none(&text, names),
                            slow(&text, names),
                            "{names:?} in {:?}",
                            text.escape_ascii().to_string()
                        );
                    }
                }
            }
        }
        assert!(!spells_none(b"a \\n", &[b"a/b"]));
        assert!(spells_none(b"a b", &[b"a/b"]));
    }
}
