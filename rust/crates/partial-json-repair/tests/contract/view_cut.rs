use partial_json_repair::{AzaJsonParser, AzaJsonStreamParser, canonical_of};

/// A view leaves out what may still change and says so (`docs/API.md`, "Completion and the cut"):
/// a caller who draws it must not take a missing `77` or `true` for text the source never wrote.
/// Locations keep the tape out, so both readers of a stream answer here.
#[test]
fn a_view_names_what_it_leaves_out() {
    for (input, value, cut) in [
        (
            r#"[{"a":77"#,
            "[{}]",
            r#"{"path":[0,"a"],"kind":"missing","text":"77"}"#,
        ),
        (
            "[1,6.",
            "[1]",
            r#"{"path":[1],"kind":"missing","text":"6."}"#,
        ),
        (
            "[1,nul",
            "[1]",
            r#"{"path":[1],"kind":"missing","text":"nul"}"#,
        ),
        (
            "[1,true",
            "[1]",
            r#"{"path":[1],"kind":"missing","text":"true"}"#,
        ),
        (
            "[true,nul",
            "[true]",
            r#"{"path":[1],"kind":"missing","text":"nul"}"#,
        ),
        // A key that may go on names nothing; a finished one names its member.
        (
            r#"{"a":1,"ke"#,
            r#"{"a":1}"#,
            r#"{"path":[],"kind":"between","text":"\"ke"}"#,
        ),
        (
            r#"{"a":1,ke"#,
            r#"{"a":1}"#,
            r#"{"path":[],"kind":"between","text":"ke"}"#,
        ),
        (
            r#"{"a":1,"ke""#,
            r#"{"a":1}"#,
            r#"{"path":["ke"],"kind":"missing"}"#,
        ),
        (
            r#"{"a":1,ke "#,
            r#"{"a":1}"#,
            r#"{"path":["ke"],"kind":"missing"}"#,
        ),
        (
            r#"{"a":1,"ke":"#,
            r#"{"a":1}"#,
            r#"{"path":["ke"],"kind":"missing"}"#,
        ),
        // Text after a closing quote would still belong to the string.
        (
            r#"{"a":"x""#,
            r#"{"a":"x"}"#,
            r#"{"path":["a"],"kind":"string"}"#,
        ),
        (
            "{'a':'x'",
            r#"{"a":"x"}"#,
            r#"{"path":["a"],"kind":"string"}"#,
        ),
        (
            r#"[1,"x" "#,
            r#"[1,"x"]"#,
            r#"{"path":[1],"kind":"string"}"#,
        ),
        (
            r#"[1,"x","#,
            r#"[1,"x"]"#,
            r#"{"path":[],"kind":"between"}"#,
        ),
    ] {
        for locations in [false, true] {
            for step in [1, input.len()] {
                let mut stream = AzaJsonStreamParser::new(AzaJsonParser {
                    locations,
                    ..AzaJsonParser::default()
                })
                .viewed();
                for piece in input.as_bytes().chunks(step) {
                    assert_eq!(stream.feed(piece).count(), 0);
                    let _ = stream
                        .view()
                        .map(|view| view.map(|view| view.completion().clone()));
                }
                let Ok(Some(view)) = stream.view() else {
                    panic!("{input}: a view");
                };
                let shown = view.completion().cut.as_deref().map(canonical_of);
                assert_eq!(
                    (canonical_of(&view.value).as_str(), shown.as_deref()),
                    (value, Some(cut)),
                    "{input} by {step}, locations {locations}"
                );
            }
        }
    }
}

/// Where a wrong closer before the string still rests on what follows, the string is read again for each
/// view, and half an escape is no text of it there either.
#[test]
fn half_an_escape_is_not_shown_behind_a_wrong_closer() {
    let mut stream = AzaJsonStreamParser::new(AzaJsonParser::default()).viewed();
    for piece in ["[{]}}", "{", "}", "{/*", "}*/}\"\\"] {
        assert_eq!(stream.feed(piece).count(), 0);
    }
    let Ok(Some(view)) = stream.view() else {
        panic!("a view");
    };
    assert_eq!(canonical_of(&view.value), r#"[{},{},{},""]"#);
}

/// A view may be asked for right after a comma or a bracket, before any later value is read. Every
/// match it shows then stands in text that has arrived.
#[cfg(feature = "select")]
#[test]
fn a_selected_view_places_its_matches_wherever_the_text_stops() {
    use partial_json_repair::AzaJsonPathSegment;
    let texts = [
        "{\"a\":[,],\"b\":{, \"c\":1}}",
        "{\"a\":[1, 2],\"b\":{\"a\":true , \"c\":1}}",
        "[nan, -nan(ind), INF, +Inf, {\"a\": nil}, ~, NULL, undefined]",
        "[{\"a\": 'x'}, {a: 0x1F, \"b\": {\"a\": /* c */ null}},]",
    ];
    for text in texts {
        for locations in [false, true] {
            let parser = AzaJsonParser {
                locations,
                ..AzaJsonParser::default()
            }
            .select(vec![vec![
                AzaJsonPathSegment::AnyDepth,
                AzaJsonPathSegment::Key("a".into()),
            ]])
            .expect("selection");
            for size in 1..=text.len() {
                let mut stream = parser.clone().stream_parser().viewed();
                let mut fed = 0;
                for chunk in text.as_bytes().chunks(size) {
                    // Matches leave with their value, at its closer.
                    let left = stream.feed(chunk).count();
                    fed += chunk.len();
                    assert!(left == 0 || fed == text.len(), "{text:?} at {fed}");
                    let Ok(Some(view)) = stream.view() else {
                        continue;
                    };
                    for found in &view.value {
                        let Some(span) = &found.span else {
                            assert!(!locations, "{text:?} at {fed} by {size}");
                            continue;
                        };
                        // A place in a stream counts from the start of its chunk.
                        let [from, to] = [&span.start, &span.end]
                            .map(|at| at.chunk().map_or(0, |chunk| chunk * size) + at.offset);
                        assert!(
                            from < to && to <= fed,
                            "{text:?} at {fed} by {size}: {span:?}"
                        );
                    }
                }
            }
        }
    }
}
