//! A host string would replace malformed bytes before the reader sees them.
use crate::OPTIONS;
use partial_json_repair::canonical_of;

// The generator can damage the n in a newline escape. Preserve both
// units of the unknown escape without doubling an already escaped slash.
pub(super) fn damaged_transcript(input: &[u8]) -> String {
    let mut out = Vec::with_capacity(input.len());
    let mut escape = false;
    for &byte in input {
        if escape && byte == 0xff {
            out.push(b'\\');
        }
        out.push(if byte == 0xff { b'?' } else { byte });
        escape = !escape && byte == b'\\';
    }
    String::from_utf8(out).expect("only ASCII letters were damaged")
}

pub(super) fn span(bytes: &[u8], start: usize, end: usize, source: &str) -> (String, String) {
    let result = OPTIONS.find_json_span(bytes).ok().and_then(|found| {
        let from = found.value.start.offset;
        let to = found.value.end.offset;
        let parsed = OPTIONS.parse(bytes.get(from..to)?);
        Some(format!("[{from},{to},{}]", canonical_of(&parsed)))
    });
    let target = super::outcome("", source);
    (
        result.unwrap_or_else(|| "null".into()),
        format!("[{start},{end},{target}]"),
    )
}

pub(super) fn lossy(subject: &str, bytes: &[u8]) -> Option<(String, String)> {
    // The byte fixture has ASCII text and only malformed non-ASCII units.
    // Each unit gets its own replacement, even a truncated multibyte run.
    let source: String = bytes
        .iter()
        .map(|&b| if b.is_ascii() { char::from(b) } else { '?' })
        .collect();
    let target = super::outcome("", &source);
    Some(match subject {
        "ours-span" => span(bytes, 0, bytes.len(), &source),
        "ours" => (canonical_of(&OPTIONS.parse(bytes)), target),
        "ours-many" => {
            let batch = super::super::jsonl(bytes);
            let items = OPTIONS.parse_many(batch.as_slice()).collect::<Vec<_>>();
            let roots = vec![target; super::super::copies(bytes.len())];
            (canonical_of(&items), format!("[{}]", roots.join(",")))
        }
        _ => return None,
    })
}
