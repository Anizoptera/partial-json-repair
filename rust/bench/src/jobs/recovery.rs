//! Source checks run outside timing. Only these transformations have a known
//! unique-key tree. An arbitrary damaged input has no such implied reference.
#[cfg(test)]
use super::recovery_deliveries::check_stepped;
use super::*;
use crate::{realistic, transcript_line};
use partial_json_repair as pjr;
use serde_json::{Value, json};

pub(crate) fn add_damaged_cases(cases: &mut Vec<(String, String)>) {
    // Damaged input, the traffic recovery exists for. Without these an A/B sees only clean input,
    // where a fast path wins, and cannot see what that path costs when it gives up: a cut record
    // is read to its end before the scanner starts over. Shapes: a JSONL record cut mid-value, a
    // trailing comma deep in the document, and a model reply wrapping JSON in prose and a fence.
    let ladder = realistic(65_536, 0x5eed);
    let mut cut = ladder.len() * 9 / 10;
    while !ladder.is_char_boundary(cut) {
        cut -= 1;
    }
    cases.push(("cut/65536".into(), ladder[..cut].to_owned()));
    let middle = ladder.len() / 2 + ladder[ladder.len() / 2..].find('}').unwrap_or(0);
    cases.push((
        "comma/65536".into(),
        format!("{},{}", &ladder[..middle], &ladder[middle..]),
    ));
    cases.push((
        "prose/4096".into(),
        format!(
            "Here is the record you asked for:\n```json\n{}\n```\nLet me know if you need more.",
            transcript_line(4_096, 0x7a11)
        ),
    ));
}

pub(super) fn dirty_case() -> (String, String) {
    // LLM-dirty JSON: unquoted keys, single quotes, trailing commas, raw newlines, comments.
    let dirty = "{name: 'item', note: 'line one\nline two', tags: ['a', 'b',], // why\n n: 1,},";
    (
        "dirty/32768".into(),
        format!("[{}]", dirty.repeat(32_768 / dirty.len())),
    )
}

pub(crate) fn reference(case: &str, input: &[u8]) -> Option<Value> {
    let source = match case {
        "cut/65536" => {
            // Complete the open containers only. Reading the clean suffix would invent digits.
            assert!(
                input.ends_with(br#""n":5"#),
                "check the generator's new cut position"
            );
            [input, b"}}]"].concat()
        }
        "comma/65536" => crate::realistic(65_536, 0x5eed).into_bytes(),
        "prose/4096" => crate::transcript_line(4096, 0x7a11).into_bytes(),
        "dirty/32768" => {
            let count = std::str::from_utf8(input).unwrap().matches("name:").count();
            assert!(count > 0);
            return Some(Value::Array(vec![
                json!({"name":"item","note":"line one\nline two","tags":["a","b"],"n":1});
                count
            ]));
        }
        "damage-trailing-commas/16384"
        | "damage-single-quotes/16384"
        | "damage-unquoted-keys/16384"
        | "damage-comments/16384"
        | "damage-python-literals/16384"
        | "damage-missing-closers/16384"
        | "damage-fence/16384" => crate::realistic(16_384, 0x5eed).into_bytes(),
        _ => return None,
    };
    Some(tree_of(&source).expect("generated source must be readable"))
}

// Canonical output contains #exact markers. The JSON writer preserves those
// digits in the form the source tree reader can compare directly.
pub(crate) fn document(doc: &pjr::AzaJsonDocument<'_>) -> Option<Value> {
    tree_of(pjr::to_string(&doc.root()).ok()?.as_bytes())
}

pub(crate) fn matches(subject: &str, case: &str, input: &[u8], expected: &Value) -> Option<bool> {
    let cut = matches!(case, "cut/65536" | "damage-missing-closers/16384");
    let complete = |status: &Option<pjr::AzaJsonCompletion>| {
        status.as_ref().is_some_and(|s| {
            s.cut.is_some() == cut && s.limited.is_empty() && s.unchecked_from.is_none()
        })
    };
    Some(match subject {
        "ours" | "ours-reported" => {
            let report = subject == "ours-reported";
            let parser = if report {
                AzaJsonParser {
                    diagnostics: pjr::AzaJsonDiagnosticsMode::On,
                    ..OPTIONS.clone()
                }
            } else {
                OPTIONS.clone()
            };
            parser.parse(input).is_ok_and(|value| {
                !value.more
                    && complete(&value.completion)
                    && value.diagnostics.is_some() == report
                    && document(&value.value).as_ref() == Some(expected)
            })
        }
        "ours-repair" => OPTIONS.repair(input).is_ok_and(|value| {
            #[cfg(test)]
            check_stepped(case, input, &value);
            complete(&value.completion)
                && value
                    .value
                    .as_str()
                    .and_then(|s| tree_of(s.as_bytes()))
                    .as_ref()
                    == Some(expected)
        }),
        "ours-span" if case == "prose/4096" => OPTIONS.find_json_span(input).is_ok_and(|v| {
            let body = crate::transcript_line(4096, 0x7a11);
            let range = v.value.start.offset..v.value.end.offset;
            input.get(range).is_some_and(|slice| {
                slice == body.as_bytes()
                    && OPTIONS
                        .parse(slice)
                        .is_ok_and(|value| document(&value.value).as_ref() == Some(expected))
            })
        }),
        _ => return None,
    })
}

// A stream can still deliver the right final item after a bad preview.
// Keep that guarantee independently testable. It cannot certify the counter.
#[cfg(test)]
fn final_view(input: &[u8], expected: &Value, cut: bool) -> bool {
    // Every prefix owes a view. Only the final answer is stable enough to
    // compare with the whole source. A preview is not a delivered item.
    let mut stream = AzaJsonStreamParser::new(OPTIONS.clone()).viewed();
    let mut items = Vec::new();
    let mut visible = true;
    chunks(input, |chunk| {
        items.extend(stream.feed(chunk));
        visible &= matches!(stream.view(), Ok(Some(_)));
    });
    items.extend(stream.end());
    let Some(Ok(item)) = items.pop() else {
        return false;
    };
    let Ok(Some(snapshot)) = stream.view() else {
        return false;
    };
    visible
        && items.is_empty()
        && snapshot.completion().cut.is_some() == cut
        && document(&snapshot.detach().value).as_ref() == Some(expected)
        && document(&item.value).as_ref() == Some(expected)
}

#[test]
fn recovery_deliveries() {
    let clean = realistic(16_384, 0x5eed);
    for (name, text) in [
        ("ladder/16384", clean.as_str()),
        ("escaped", r#"{'x':'a"b', 'y':'ü'}"#),
    ] {
        let input = text.as_bytes();
        check_stepped(name, input, &OPTIONS.repair(input).unwrap());
    }
    let mut cases = Vec::new();
    add_damaged_shapes(&mut cases, &clean);
    cases.push(dirty_case());
    add_damaged_cases(&mut cases);
    for (name, text) in cases {
        let input = text.as_bytes();
        let expected =
            reference(&name, input).unwrap_or_else(|| panic!("missing source for {name}"));
        for role in ["ours", "ours-reported", "ours-repair", "ours-span"] {
            if role == "ours-span" && name != "prose/4096" {
                continue;
            }
            assert_eq!(
                matches(role, &name, input, &expected),
                Some(true),
                "{role}:{name}"
            );
        }
        assert_eq!(
            document(&OPTIONS.parse(text.as_str()).unwrap().value).as_ref(),
            Some(&expected),
            "{name}"
        );
        if matches!(name.as_str(), "cut/65536" | "dirty/32768") {
            assert!(final_view(input, &expected, name == "cut/65536"));
        }
        if name == "cut/65536" {
            // A plausible but different final digit must fail even at the same record count.
            let mut changed = input.to_vec();
            *changed.last_mut().unwrap() = b'6';
            assert_eq!(matches("ours", &name, &changed, &expected), Some(false));
        }
    }
}

#[test]
fn recovery_deliveries_rival_answers() {
    let expected = json!([5]);
    for peer in ["partial-json-fixer-parse", "jsonrepair-rs-parse"] {
        for (input, exact) in [(b"[5]", true), (b"[6]", false)] {
            assert_eq!(
                rival_verdict(peer, input, Some(&expected)).unwrap().exact,
                Some(exact),
                "{peer}"
            );
        }
    }
}

#[test]
fn recovery_deliveries_byte_rival_check() {
    // The byte adapter accepts a retained partial value when malformed UTF-8
    // ends a field. Its answer checker must inspect that very same value.
    for input in [b"{\"ok\":1,\"text\":\"bad\xff\"}".as_slice(), b"{\"ok\":1}"] {
        let actual = deser_incomplete::from_json_slice::<Value>(input).unwrap();
        assert_eq!(actual["ok"], json!(1));
        assert_eq!(answer_tree("deser-incomplete", input), Some(actual));
    }
}
