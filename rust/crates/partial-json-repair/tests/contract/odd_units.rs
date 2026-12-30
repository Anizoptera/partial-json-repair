use partial_json_repair::{AzaJsonParser, AzaJsonStreamParser, AzaJsonUtf16, canonical_of};

const TEXT: &str = r#"{"a":"wörd","b":[1,true,"日本 \"q\" \n",{"c":"x"}],"d":"tail 😀 end"}"#;

/// What a stream delivers of `chunks`, looked at after each.
macro_rules! streamed {
    ($chunks:expr) => {{
        let mut stream = AzaJsonStreamParser::new(AzaJsonParser::default()).viewed();
        let mut values = Vec::new();
        for chunk in $chunks {
            values.extend(
                stream
                    .feed(chunk)
                    .map(|item| told(item.as_ref().map(|v| &v.value))),
            );
            let _ = stream.view();
        }
        values.extend(
            stream
                .end()
                .map(|item| told(item.as_ref().map(|v| &v.value))),
        );
        values
    }};
}

fn told<V: partial_json_repair::AzaJsonCanonical, E>(item: Result<&V, E>) -> Option<String> {
    item.ok().map(canonical_of)
}

/// Half a surrogate pair at any place of UTF-16 input stays where it stood, however the text is cut.
#[test]
fn a_lone_surrogate_anywhere_reads_alike_whole_and_in_pieces() {
    let units: Vec<u16> = TEXT.encode_utf16().collect();
    let parser = AzaJsonParser::default();
    let mut kept = 0;
    for at in 0..=units.len() {
        for half in [0xD83D, 0xDE00] {
            let mut odd = units.clone();
            odd.insert(at, half);
            let whole: Vec<_> = parser
                .parse_many(&AzaJsonUtf16::new(&odd))
                .map(|item| told(item.as_ref().map(|v| &v.value)))
                .collect();
            kept += usize::from(whole.iter().flatten().any(|text| text.contains("\\ud")));
            for step in [1, 3, 16, odd.len()] {
                let pieces = streamed!(odd.chunks(step));
                assert_eq!(pieces, whole, "{half:x} at {at} by {step}");
            }
        }
    }
    assert!(kept > 40, "in most strings: {kept}");
}

/// A byte that is no UTF-8 costs its own place and no more, however the text is cut.
#[test]
fn a_malformed_byte_anywhere_reads_alike_whole_and_in_pieces() {
    for at in 0..=TEXT.len() {
        let mut odd = TEXT.as_bytes().to_vec();
        odd.insert(at, 0xFF);
        let whole: Vec<_> = AzaJsonParser::default()
            .parse_many(&odd[..])
            .map(|item| told(item.as_ref().map(|v| &v.value)))
            .collect();
        for step in [1, 3, 16, odd.len()] {
            assert_eq!(streamed!(odd.chunks(step)), whole, "at {at} by {step}");
        }
    }
}
