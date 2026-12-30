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

/// Items that each close their list too early are put into a list of their own for as long as the text
/// stops behind one, and taken out of it again. What a view then shows never depends on the views
/// before it.
#[test]
fn a_view_does_not_depend_on_the_views_before_it() {
    let shown = |stream: &mut partial_json_repair::AzaJsonStreamParser<
        partial_json_repair::AzaJsonViewed<partial_json_repair::AzaJsonValues>,
    >| match stream.view() {
        Ok(view) => view.map(|v| (canonical_of(&v.value), format!("{:?}", v.completion()))),
        Err(failed) => Some((
            failed
                .recovered
                .as_ref()
                .map(|v| canonical_of(&v.value))
                .unwrap_or_default(),
            match failed.failure {
                // Its offset counts from its chunk, and its excerpt ends where the text did then.
                partial_json_repair::AzaJsonParseFailure::PolicyRefused { issue, .. } => {
                    format!("{:?}", (issue.kind, issue.line, issue.column, &issue.path))
                }
                other => format!("{other:?}"),
            },
        )),
    };
    let mut wrapped = 0;
    for text in [
        "[0]],[1]],",
        "['a',{b:1,}]],[\"c\",{\"d\":tru}]],['e\\q']],[nan]],[1 2]],",
        "{\"a\":1}],{'a':2}],{\"a\":[3]}],",
        "[1e999]],\"x\" [3]],[4]],[{\"a\":[5]}}]],",
    ] {
        // Only behind a few closers read wrong is one judged again for each view. A first item of more
        // than a number would be delivered at its closer.
        let text = &format!("[[0/*c*/]],{}", text.repeat(80 / text.len() + 1));
        for (locations, strict) in [(false, false), (true, false), (false, true)] {
            let mut parser = AzaJsonParser {
                locations,
                ..AzaJsonParser::default()
            };
            if strict {
                parser.recover = parser
                    .recover
                    .without(partial_json_repair::AzaJsonSwitchableRepair::CommentRemoved);
            }
            for step in [1, 3, 7] {
                let mut stream = AzaJsonStreamParser::new(parser.clone()).viewed();
                let mut fed = 0;
                for to in (step..text.len()).step_by(step) {
                    fed += stream.feed(&text[to - step..to]).count();
                    let mut fresh = AzaJsonStreamParser::new(parser.clone()).viewed();
                    // In two pieces, as one that is a whole value is delivered at once.
                    let all = fresh.feed(&text[..1]).count() + fresh.feed(&text[1..to]).count();
                    assert_eq!(all, fed, "{} by {step}", &text[..to]);
                    let view = shown(&mut fresh);
                    wrapped += usize::from(
                        (view.as_ref()).is_some_and(|(value, _)| value.starts_with("[[[")),
                    );
                    assert_eq!(shown(&mut stream), view, "{} by {step}", &text[..to]);
                }
            }
        }
    }
    assert!(wrapped > 100, "lists that came and went: {wrapped}");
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

/// A quoted word behind a value may begin another one. Once it turns out to be prose, a view shows the
/// value delivered last again.
#[test]
fn a_view_returns_to_the_delivered_value_behind_prose() {
    let text = r#"[1,2],"x" [y and {"b":3}"#;
    let mut stream = AzaJsonStreamParser::new(AzaJsonParser::default()).viewed();
    let mut shown = Vec::new();
    for piece in text.as_bytes().chunks(1) {
        assert!(stream.feed(piece).all(|item| item.is_ok()));
        let view = stream.view().expect("nothing is refused");
        let view = view.map(|view| (canonical_of(&view.value), view.value_index));
        if shown.last() != Some(&view) {
            shown.push(view);
        }
    }
    let told: Vec<_> = (shown.iter().flatten())
        .map(|(value, index)| (value.as_str(), *index))
        .collect();
    let last = (r#"["y and",{"b":3}]"#, 1);
    let expected = [
        ("[]", 0),
        ("[1]", 0),
        ("[1,2]", 0),
        ("\"\"", 1),
        ("\"x\"", 1),
        ("[1,2]", 0),
    ];
    assert_eq!(told[..6], expected);
    assert_eq!((told.last(), told.len()), (Some(&last), shown.len()));
}

/// The same for the matches of a selection.
#[cfg(feature = "select")]
#[test]
fn a_selected_view_returns_to_the_delivered_matches_behind_prose() {
    use partial_json_repair::AzaJsonPathSegment;
    let parser = AzaJsonParser::default()
        .select(vec![vec![AzaJsonPathSegment::Index(0)]])
        .expect("a path");
    let mut stream = parser.stream_parser().viewed();
    let mut delivered = false;
    for piece in r#"[1,2],"x" [y and "#.as_bytes().chunks(1) {
        delivered |= stream.feed(piece).count() > 0;
        let view = stream.view().expect("nothing is refused");
        let shown = view.map(|view| (view.value.len(), view.value_index));
        if delivered && shown.is_none_or(|(_, index)| index == 0) {
            assert_eq!(shown, Some((1, 0)), "behind {:?}", piece[0] as char);
        }
    }
    assert!(delivered);
}

/// A view of a value still open delays none behind it: one that closes with the chunk is handed out.
#[test]
fn a_view_does_not_delay_the_value_behind_the_open_one() {
    let mut stream = partial_json_repair::AzaJsonStreamParser::default().viewed();
    assert_eq!(stream.feed("{\"x\":1}\n[1,").count(), 1);
    assert!(stream.view().is_ok_and(|view| view.is_some()));
    assert_eq!(stream.feed("2]\n[\"s\"]").count(), 2);
}

/// `max_scalar` bounds a word, not the layout that arrives with it.
#[test]
fn layout_behind_a_word_does_not_count_as_part_of_it() {
    let parser = partial_json_repair::AzaJsonParser {
        max_scalar: core::num::NonZeroUsize::new(4).expect("positive"),
        // Has recovery read the lone word.
        locations: true,
        ..Default::default()
    };
    assert_eq!(parser.parse_many("[1,2]\r\ntrue \n[3,4]").count(), 3);
    let mut stream = partial_json_repair::AzaJsonStreamParser::new(parser);
    let mut read = 0;
    for chunk in ["[1,2]\r\ntr", "ue ", "\n[3,4]"] {
        read += stream.feed(chunk).count();
    }
    read += stream.end().count();
    assert_eq!(read, 3);
}
