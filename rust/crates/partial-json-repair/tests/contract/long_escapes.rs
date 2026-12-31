use partial_json_repair::{AzaJsonParser, AzaJsonStreamParser, canonical_of};

/// Text of some length with an escape about every `every` bytes, as it is spelled and what it means, piece by
/// piece. One escape in thirty is one that only the reader of single escapes takes.
fn pieces(seed: &mut u32, length: usize, every: usize) -> Vec<(String, String)> {
    let mut below = |most: usize| {
        *seed = seed.wrapping_mul(1_103_515_245).wrapping_add(12345);
        (*seed >> 8) as usize % most
    };
    let mut pieces = Vec::new();
    let mut bytes = 0;
    while bytes < length {
        let run = "some words, naïve ones too, of a message ".repeat(8);
        let mut end = below(2 * every).min(run.len());
        while !run.is_char_boundary(end) {
            end -= 1;
        }
        pieces.push((run[..end].to_owned(), run[..end].to_owned()));
        let (spelled, meant) = match below(30) {
            0 => ("\\u00e9", "é"),
            1 => ("\\f", "\u{c}"),
            2..6 => ("\\\"", "\""),
            6..9 => ("\\\\", "\\"),
            9 => ("\\\\\\n", "\\\n"),
            10 => ("\\/", "/"),
            11..14 => ("\\t", "\t"),
            14 => ("\\r\\n\\r\\n", "\r\n\r\n"),
            15 => ("\\b", "\u{8}"),
            _ => ("\\n", "\n"),
        };
        pieces.push((spelled.to_owned(), meant.to_owned()));
        bytes += end + spelled.len();
    }
    pieces
}

fn joined(pieces: &[(String, String)]) -> (String, String) {
    pieces.iter().cloned().unzip()
}

/// What `{"text":…,"n":7}` is told as.
fn record(meant: &str) -> String {
    canonical_of(
        &AzaJsonParser::default()
            .parse(
                serde_json::json!({ "text": meant, "n": 7 })
                    .to_string()
                    .as_str(),
            )
            .expect("clean")
            .value,
    )
}

/// Long texts are read by blocks, from an earlier place on once one had many escapes, and later after one with
/// few. What they mean stays the same, on lines of their own and in chunks of any size.
#[test]
fn long_texts_mean_what_their_escapes_spell() {
    let mut seed = 7;
    let mut lines = String::new();
    let mut expected = Vec::new();
    for round in 0..60 {
        let length = [700, 3000, 200, 6000, 1300][round % 5];
        let (spelled, meant) = joined(&pieces(&mut seed, length, [90, 12, 150, 40][round % 4]));
        lines += &format!("{{\"text\":\"{spelled}\",\"n\":7}}\n");
        expected.push(record(&meant));
    }
    let read: Vec<_> = AzaJsonParser::default()
        .parse_many(lines.as_str())
        .map(|item| canonical_of(&item.expect("clean").value))
        .collect();
    assert_eq!(read, expected);
    for step in [1, 7, 64, 100, 1000, 4096] {
        let mut stream = AzaJsonStreamParser::new(AzaJsonParser::default()).viewed();
        let mut read = Vec::new();
        for chunk in lines.as_bytes().chunks(step) {
            read.extend(
                stream
                    .feed(chunk)
                    .map(|item| canonical_of(&item.expect("clean").value)),
            );
            let _ = stream.view();
        }
        read.extend(
            stream
                .end()
                .map(|item| canonical_of(&item.expect("clean").value)),
        );
        assert_eq!(read, expected, "chunks of {step}");
    }
}

/// A long text that is cut off keeps all that arrived, whichever step it was cut in.
#[test]
fn a_long_text_cut_off_keeps_what_arrived() {
    let mut seed = 3;
    let pieces = pieces(&mut seed, 2500, 60);
    for kept in 0..pieces.len() {
        let (spelled, meant) = joined(&pieces[..kept]);
        let cut = format!("[\"{spelled}");
        let read = AzaJsonParser::default()
            .parse(cut.as_str())
            .expect("repaired")
            .value;
        let whole = serde_json::json!([meant]).to_string();
        let whole = AzaJsonParser::default()
            .parse(whole.as_str())
            .expect("clean")
            .value;
        assert_eq!(canonical_of(&read), canonical_of(&whole), "{cut}");
    }
}
