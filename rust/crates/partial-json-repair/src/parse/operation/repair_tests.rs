//! Repaired text of a stepped call equals the direct one.

use crate::AzaJsonParser;
#[cfg(feature = "select")]
use alloc::vec;

#[test]
fn local_repairs_need_only_the_result_text() {
    use crate::{AzaJsonInput, parse::RECOVERED_READS};
    let parser = AzaJsonParser::default();
    for (source, expected) in [
        ("{name:1,'name':2,}", r#"{"name":1,"name":2}"#),
        ("[/*x*/{_1:true,$:null},]", r#"[{"_1":true,"$":null}]"#),
        ("{\n 'key': [1,2,],\n}", "{\n \"key\": [1,2]}"),
        ("[false // x\n]", "[false \n]"),
        ("[0789,-01,{id:003}]", r#"["0789","-01",{"id":"003"}]"#),
        (
            "[{name: 'item', note: 'one\ntwo', tags: ['a', 'b',], // why\n n: 1,},]",
            "[{\"name\": \"item\", \"note\": \"one\\ntwo\", \"tags\": [\"a\", \"b\"], \n \"n\": 1}]",
        ),
        ("['x\r\ny\tλ']", r#"["x\r\ny\tλ"]"#),
        ("[/*µ*/{π:'🌍',a:'λ',}]", r#"[{"π":"🌍","a":"λ"}]"#),
        (
            r#"{sig\u03A3ma:'I can\'t',ümlåût:[0xC8,.5,+15,5.e4,NaN,-Infinity,]}"#,
            r#"{"sigΣma":"I can't","ümlåût":[200,0.5,15,5e4,null,null]}"#,
        ),
        ("['a\\\r\nb','c\\\nd']", r#"["ab","cd"]"#),
    ] {
        let wide: alloc::vec::Vec<_> = source.encode_utf16().collect();
        for input in [
            AzaJsonInput::Text(source),
            AzaJsonInput::Bytes(source.as_bytes()),
            AzaJsonInput::Utf16(&crate::AzaJsonUtf16::new(&wide)),
        ] {
            let stepped = super::tests::finish(parser.repair_operation(input));
            let before = RECOVERED_READS.with(core::cell::Cell::get);
            let direct = parser.repair(input);
            assert_eq!(direct, stepped, "{source}");
            assert_eq!(direct.unwrap().value.as_str(), Some(expected), "{source}");
            assert_eq!(
                RECOVERED_READS.with(core::cell::Cell::get),
                before,
                "{source}"
            );
        }
    }
}

#[test]
fn open_comment_scans() {
    use crate::chars::OPEN_BLOCK_SCANS;
    for (source, direct_scan) in [("[,1,2,/* unfinished ]", 0), ("[1,2,/* unfinished ]", 1)] {
        OPEN_BLOCK_SCANS.set(0);
        let output = AzaJsonParser::default().repair(source).unwrap();
        assert_eq!(output.value.as_str(), Some("[1,2]"));
        assert_eq!(
            output.completion.unwrap().cut.as_ref().unwrap().kind,
            crate::AzaJsonCutKind::Between
        );
        // Selection tests also spell independently without recovery's annotations.
        assert!(OPEN_BLOCK_SCANS.get() <= 1 + direct_scan + usize::from(cfg!(feature = "select")));
    }
    let source = alloc::format!("[,1,2,/*{}*/3]", "x".repeat(65536));
    let parser = AzaJsonParser::default();
    let stepped = super::tests::finish(parser.repair_operation(source.as_str()));
    assert_eq!(parser.repair(source.as_str()), stepped);
    assert_eq!(stepped.unwrap().value.as_str(), Some("[1,2,3]"));
}

#[test]
fn undecided_edits_leave_recovery_the_original_source() {
    for parser in [
        AzaJsonParser::default(),
        AzaJsonParser {
            repair_broken: false,
            ..Default::default()
        },
        AzaJsonParser {
            diagnostics: crate::AzaJsonDiagnosticsMode::All,
            locations: true,
            ..Default::default()
        },
    ] {
        for source in [
            r#"{sig\u03A3ma:'abc',}"#,
            "{a:'don't',b:0x}",
            "[,null]",
            "[{a:1},/*x*/]",
            "[/* unfinished]",
            "[.5][1]",
            "[1e+]",
            "[+Infinity,NaN]",
        ] {
            let stepped = super::tests::finish(parser.repair_operation(source));
            assert_eq!(parser.repair(source), stepped, "{source}");
        }
    }
}

#[cfg(feature = "select")]
#[test]
fn selected_output_preserves_occurrence_edit_boundaries() {
    use crate::{AzaJsonDiagnosticsMode, AzaJsonInput, AzaJsonPathSegment};
    let parser = AzaJsonParser {
        diagnostics: AzaJsonDiagnosticsMode::All,
        ..Default::default()
    }
    .select(vec![
        vec![],
        vec![AzaJsonPathSegment::Key("outer".into())],
        vec![
            AzaJsonPathSegment::Key("outer".into()),
            AzaJsonPathSegment::Key("x".into()),
        ],
    ])
    .expect("overlapping selectors");
    for source in [
        "{\"outer\":{\"x\":[1,{\"y\":2",
        "prose \u{feff}{'outer':{'x':'é🦀'}} {\"later\":2}",
        "{\"outer\":{\"x\":1,\"x\":{\"open\":\"tail",
        "{\"outer\":{\"__proto__\":1,\"x\":\"text\"}}",
    ] {
        let units: alloc::vec::Vec<_> = source.encode_utf16().collect();
        for input in [
            AzaJsonInput::Text(source),
            AzaJsonInput::Bytes(source.as_bytes()),
            AzaJsonInput::Utf16(&crate::AzaJsonUtf16::new(&units)),
        ] {
            assert_eq!(
                super::tests::finish(parser.repair_operation(input)),
                parser.repair(input)
            );
        }
    }
    let units: alloc::vec::Vec<_> = "{\"outer\":{\"x\":\""
        .encode_utf16()
        .chain([0xd800])
        .chain("'tail".encode_utf16())
        .collect();
    assert_eq!(
        super::tests::finish(parser.repair_operation(&crate::AzaJsonUtf16::new(&units))),
        parser.repair(&crate::AzaJsonUtf16::new(&units))
    );
}

#[cfg(feature = "select")]
#[test]
fn selected_container_owns_its_brackets_but_not_the_sibling_separator() {
    use crate::AzaJsonPathSegment::{Index, Key};
    for (source, segment, expected) in [
        (r#"{"a":[1,2,"b":3}"#, Key("a".into()), "[1,2]"),
        (r#"["a":1,"b":2]"#, Index(0), r#"{"a":1,"b":2}"#),
    ] {
        let parser = AzaJsonParser::default()
            .select(vec![vec![segment]])
            .unwrap();
        let direct = parser.repair(source).unwrap();
        assert_eq!(direct.value.len(), 1);
        assert_eq!(direct.value[0].value.as_str(), Some(expected));
        assert_eq!(
            super::tests::finish(parser.repair_operation(source)),
            Ok(direct)
        );
    }
}

#[test]
fn unchanged_repair_keeps_borrowed_storage() {
    use crate::{AzaJsonInput, AzaJsonString};
    use alloc::borrow::Cow;
    let source = "{\"é\":\"🦀\"}";
    let units: alloc::vec::Vec<_> = source.encode_utf16().collect();
    let parser = AzaJsonParser::default();
    for input in [
        AzaJsonInput::Text(source),
        AzaJsonInput::Bytes(source.as_bytes()),
        AzaJsonInput::Utf16(&crate::AzaJsonUtf16::new(&units)),
    ] {
        let result =
            super::tests::finish(parser.repair_operation(input)).expect("unchanged source");
        // UTF-16 input converts to the one string type, so only UTF-8 sources can lend theirs.
        match input {
            AzaJsonInput::Utf16(_) => assert_eq!(result.value.as_str(), Some(source)),
            _ => assert!(matches!(
                result.value,
                AzaJsonString::Text(Cow::Borrowed(_))
            )),
        }
    }
}
