//! Runtime schemas: every schema compiles, only shape keywords produce departures, what is not
//! understood is reported, and a stream snapshot projects into absent, growing and done states.

use partial_json_repair::{
    AzaJson, AzaJsonDepartureKind, AzaJsonDiagnosticsMode, AzaJsonParser, AzaJsonPartial,
    AzaJsonPartialNode, AzaJsonPartialState, AzaJsonPathStep, AzaJsonSchemaReport,
    AzaJsonStreamParser,
};

/// A schema is a value the caller already holds; schema text is recovered like any input.
fn compile(text: &str) -> partial_json_repair::AzaJsonDocument<'static> {
    partial_json_repair::parse(text)
        .expect("schema text")
        .value
        .into_owned()
}

/// What projecting `instance` against `schema` reports. Strict recovery, so no schema fit changes
/// the value before its departures are found.
fn report(schema: AzaJson<'_>, instance: &str) -> AzaJsonSchemaReport {
    let parser = AzaJsonParser {
        diagnostics: AzaJsonDiagnosticsMode::On,
        ..AzaJsonParser::strict()
    };
    *parser
        .project_with(schema, instance)
        .expect("instance")
        .diagnostics
        .expect("report")
        .schema
        .expect("schema report")
}

#[test]
fn a_refused_value_reports_its_departures_too() {
    let schema = compile(r#"{"type":"object","properties":{"a":{"type":"string"}}}"#);
    let parser = AzaJsonParser {
        diagnostics: AzaJsonDiagnosticsMode::On,
        ..AzaJsonParser::strict()
    };
    let failed = parser
        .project_with(schema.root(), "{\"a\":1,}")
        .expect_err("a trailing comma is refused");
    let report = failed.diagnostics.expect("report").schema.expect("schema");
    assert_eq!(report.departures.len(), 1);
}

fn kinds(schema: AzaJson<'_>, instance: &str) -> Vec<AzaJsonDepartureKind> {
    report(schema, instance)
        .departures
        .into_iter()
        .map(|issue| issue.kind)
        .collect()
}

/// What the schema held that steered nothing.
fn unrecognized(schema: AzaJson<'_>) -> Vec<partial_json_repair::AzaJsonUnrecognizedKeyword> {
    report(schema, "null").unrecognized
}

/// OpenAI strict mode: every field required, closed objects, recursion through `$defs`, nullable
/// through `anyOf`.
#[test]
fn openai_strict_schema_reports_departures() {
    let schema = compile(
        r##"{"type":"object","additionalProperties":false,"required":["name","tree","note"],
        "properties":{"name":{"type":"string","enum":["a","b"]},"tree":{"$ref":"#/$defs/node"},
        "note":{"anyOf":[{"type":"string"},{"type":"null"}]}},
        "$defs":{"node":{"type":"object","additionalProperties":false,"required":["kids"],
        "properties":{"kids":{"type":"array","items":{"$ref":"#/$defs/node"}}}}}}"##,
    );
    assert!(
        kinds(
            schema.root(),
            r#"{"name":"a","tree":{"kids":[{"kids":[]}]},"note":null}"#
        )
        .is_empty()
    );
    use AzaJsonDepartureKind as K;
    assert_eq!(
        kinds(
            schema.root(),
            r#"{"name":"c","tree":{"kids":[]},"note":null}"#
        ),
        [K::Enum]
    );
    assert_eq!(
        kinds(
            schema.root(),
            r#"{"name":"a","tree":{"kids":[{}]},"note":1}"#
        ),
        [K::Missing, K::NoBranch]
    );
    assert_eq!(
        kinds(
            schema.root(),
            r#"{"name":"a","tree":{"kids":[]},"note":null,"x":1}"#
        ),
        [K::NotAllowed]
    );
}

/// A schema is a map, not a law: value constraints are recognized and never applied, so a value that
/// breaks every one of them departs from nothing, and none of them is reported as unrecognized.
#[test]
fn value_constraints_are_never_enforced() {
    let schema = compile(
        r#"{"type":"object","properties":{
        "name":{"type":"string","maxLength":2,"minLength":9,"pattern":"^z","format":"email"},
        "n":{"type":"integer","minimum":10,"exclusiveMaximum":0,"multipleOf":7},
        "tags":{"type":"array","maxItems":1,"uniqueItems":true,"contains":{"const":"x"}},
        "meta":{"type":"object","maxProperties":0,"propertyNames":{"maxLength":1},
                "not":{"type":"object"},"if":{"type":"object"},"then":false}}}"#,
    );
    assert!(
        unrecognized(schema.root()).is_empty(),
        "{:?}",
        unrecognized(schema.root())
    );
    assert!(
        kinds(
            schema.root(),
            r#"{"name":"abcd","n":3,"tags":["a","a"],"meta":{"long":1}}"#
        )
        .is_empty()
    );
}

/// Every draft and dialect reads together, with no switch: OpenAPI's uppercase `type` and
/// `nullable`, draft-07 `definitions` and tuple `items` beside 2020-12 `$defs` and `prefixItems`.
#[test]
fn dialects_mix_in_one_schema() {
    let schema = compile(
        r##"{"type":"OBJECT","properties":{
        "n":{"type":"INTEGER","nullable":true},
        "a":{"$ref":"#/definitions/a"},"b":{"$ref":"#/$defs/b"},
        "t":{"items":[{"type":"integer"}],"additionalItems":{"type":"string"}},
        "u":{"prefixItems":[{"type":"integer"}],"items":{"type":"string"}}},
        "definitions":{"a":{"type":"string"}},"$defs":{"b":{"type":"boolean"}},
        "propertyOrdering":["n"],"x-vendor":{"any":1}}"##,
    );
    assert!(
        unrecognized(schema.root()).is_empty(),
        "{:?}",
        unrecognized(schema.root())
    );
    use AzaJsonDepartureKind as K;
    assert!(
        kinds(
            schema.root(),
            r#"{"n":null,"a":"s","b":true,"t":[1,"x"],"u":[1,"x"]}"#
        )
        .is_empty()
    );
    assert_eq!(kinds(schema.root(), r#"{"n":"1"}"#), [K::Type]);
    assert_eq!(
        kinds(schema.root(), r#"{"a":1,"b":1}"#),
        [K::Type, K::Type],
        "both definition spellings resolve"
    );
    assert_eq!(
        kinds(schema.root(), r#"{"t":[1,2],"u":[1,2]}"#),
        [K::Type, K::Type],
        "both tuple spellings"
    );
    // `additionalItems` applies only after a tuple, whatever the key order.
    let list = compile(r#"{"items":{"type":"integer"},"additionalItems":{"type":"string"}}"#);
    assert!(kinds(list.root(), "[1,2]").is_empty());
}

/// Nothing in a schema refuses it. What is not understood is reported as information and the rest
/// still applies.
#[test]
fn any_schema_compiles_and_reports_what_it_did_not_understand() {
    let unrecognized = |schema: AzaJson<'_>| {
        unrecognized(schema)
            .iter()
            .map(|entry| (entry.keyword.clone(), entry.pointer.clone()))
            .collect::<Vec<_>>()
    };
    let schema = compile(r#"{"properties":{"a":{"type":"string","futureKeyword":1}},"title":"t"}"#);
    assert_eq!(
        unrecognized(schema.root()),
        [("futureKeyword".into(), "/properties/a".into())]
    );
    assert_eq!(
        kinds(schema.root(), r#"{"a":1}"#),
        [AzaJsonDepartureKind::Type],
        "type still applies"
    );

    let looped = compile(r##"{"$ref":"#","type":"string"}"##);
    assert_eq!(
        unrecognized(looped.root()),
        [("$ref".into(), String::new())]
    );
    assert_eq!(kinds(looped.root(), "1"), [AzaJsonDepartureKind::Type]);
    let mutual = compile(
        r##"{"$defs":{"a":{"allOf":[{"$ref":"#/$defs/b"}]},"b":{"anyOf":[{"$ref":"#/$defs/a"}]}},"$ref":"#/$defs/a"}"##,
    );
    assert_eq!(unrecognized(mutual.root()).len(), 1, "one loop, cut once");
    let remote = compile(r#"{"$ref":"https://example.com/s.json"}"#);
    assert_eq!(
        unrecognized(remote.root()),
        [("$ref".into(), String::new())]
    );
    // Schema text is recovered by this package like any input.
    assert_eq!(
        kinds(compile("{'type':'string',}").root(), "1"),
        [AzaJsonDepartureKind::Type]
    );
    // Recursion that reads input on each turn is followed, not cut.
    let nested = compile(r##"{"type":"array","items":{"$ref":"#"}}"##);
    assert!(unrecognized(nested.root()).is_empty());
    assert_eq!(kinds(nested.root(), "[[1]]"), [AzaJsonDepartureKind::Type]);

    // Pointers follow RFC 6901 (`~` as `~0`, `/` as `~1`) and a `$ref` fragment may be
    // percent-encoded: each definition below is reached only through its escaped name, and every
    // reported pointer names its location exactly, list items by index.
    let escaped = compile(
        r##"{"$defs":{"a/b":{"type":"string"},"m~n":{"type":"integer"},"p q":{"type":"null"}},
        "properties":{"x":{"$ref":"#/$defs/a~1b"},"y":{"$ref":"#/$defs/m~0n"},"z":{"$ref":"#/$defs/p%20q"}},
        "allOf":[{},{"odd":1}],"items":[{"$ref":"#/$defs/gone"}]}"##,
    );
    assert_eq!(
        unrecognized(escaped.root()),
        [
            ("odd".into(), "/allOf/1".into()),
            ("$ref".into(), "/items/0".into()),
        ]
    );
    assert_eq!(
        kinds(escaped.root(), r#"{"x":1,"y":"s","z":1}"#),
        [AzaJsonDepartureKind::Type; 3],
        "all three escaped references resolve"
    );
    let slashed = compile(r#"{"properties":{"a/b~":{"weird":1}}}"#);
    assert_eq!(
        unrecognized(slashed.root()),
        [("weird".into(), "/properties/a~1b~0".into())]
    );
}

/// A snapshot of a reply still arriving: the open string grows, a number touching the end stays
/// absent, null is done, an unwritten member is absent.
#[test]
fn snapshot_projects_absent_growing_and_done() {
    let schema = compile(
        r#"{"type":"object","properties":{"title":{"type":"string"},"note":{"type":"null"},
        "count":{"type":"integer"},"body":{"type":"string"}}}"#,
    );
    let mut stream = AzaJsonStreamParser::default().viewed();
    stream
        .feed(r#"{"note":null,"count":12,"title":"Hel"#)
        .for_each(drop);
    let snapshot = stream.view().expect("view").expect("root").detach();
    let Some(fields) = &open_fields(&AzaJsonParser::default().project_partial(
        schema.root(),
        snapshot.value.root(),
        snapshot.completion.cut.as_deref(),
    )) else {
        panic!("the open root is a growing object");
    };
    let field = |name: &str| {
        &fields
            .iter()
            .find(|(key, _)| key.as_str() == Some(name))
            .expect("listed")
            .1
    };
    assert!(matches!(field("title"), Field::String(text) if text.as_str() == Some("Hel")));
    assert_eq!(field("note"), &Field::Done(AzaJson::Null));
    assert!(
        matches!(field("count"), Field::Done(_)),
        "12 was delimited by a comma"
    );
    assert_eq!(field("body"), &Field::Absent);
    assert_eq!(
        fields
            .iter()
            .map(|(key, _)| key.as_str().unwrap())
            .collect::<Vec<_>>(),
        ["title", "note", "count", "body"]
    );

    let mut stream = AzaJsonStreamParser::default().viewed();
    stream.feed(r#"{"count":12"#).for_each(drop);
    let snapshot = stream.view().expect("view").expect("root").detach();
    let Some(fields) = &open_fields(&AzaJsonParser::default().project_partial(
        schema.root(),
        snapshot.value.root(),
        snapshot.completion.cut.as_deref(),
    )) else {
        panic!("growing object");
    };
    let count = &fields
        .iter()
        .find(|(key, _)| key.as_str() == Some("count"))
        .expect("listed")
        .1;
    assert_eq!(count, &Field::Absent, "12 may still become 123");
}

/// The shown branch is the first the current members fit, and it switches when a member rules it out.
/// An open object lists its declared members in schema order whatever order the text has them in,
/// then the undeclared ones, and marks the one member still being written.
#[test]
fn an_open_object_lists_declared_members_first_in_any_order() {
    let schema =
        compile(r#"{"properties":{"id":{},"name":{},"long_property_name_here":{},"ok":{}}}"#);
    let rows: &[(&str, &str)] = &[
        (
            r#"{"id":1,"name":"x"#,
            "id=1 name~x long_property_name_here- ok-",
        ),
        (
            r#"{"id":1,"ok":"x"#,
            "id=1 name- long_property_name_here- ok~x",
        ),
        (
            r#"{"long_property_name_here":1,"ok":"x"#,
            "id- name- long_property_name_here=1 ok~x",
        ),
        (
            r#"{"ok":1,"id":"x"#,
            "id~x name- long_property_name_here- ok=1",
        ),
        (
            r#"{"id":1,"other":2,"ok":"x"#,
            "id=1 name- long_property_name_here- ok~x other=2",
        ),
        (
            r#"{"id":1,"name":2,"nam":"x"#,
            "id=1 name=2 long_property_name_here- ok- nam~x",
        ),
        (r#"{"id":1,"#, "id=1 name- long_property_name_here- ok-"),
        ("{", "id- name- long_property_name_here- ok-"),
    ];
    let parser = AzaJsonParser::default();
    for (text, expected) in rows {
        let mut stream = AzaJsonStreamParser::default().viewed();
        stream.feed(*text).for_each(drop);
        let read = stream.view().expect("view").expect("root").detach();
        let partial = parser.project_partial(
            schema.root(),
            read.value.root(),
            read.completion.cut.as_deref(),
        );
        let AzaJsonPartialState::Object(members) = partial.root().state() else {
            panic!("{text}: no open object")
        };
        let listed: Vec<String> = members
            .map(|(name, node)| match node.state() {
                AzaJsonPartialState::Absent => format!("{}-", name.as_str().unwrap()),
                AzaJsonPartialState::Done(value) => {
                    let value = partial_json_repair::to_string(&value).unwrap();
                    format!("{}={value}", name.as_str().unwrap())
                }
                AzaJsonPartialState::String(so_far) => {
                    format!("{}~{}", name.as_str().unwrap(), so_far.as_str().unwrap())
                }
                other => panic!("{text}: {other:?}"),
            })
            .collect();
        assert_eq!(listed.join(" "), *expected, "{text}");
    }
}

#[test]
fn union_branch_follows_the_members() {
    let schema = compile(
        r#"{"anyOf":[{"type":"object","properties":{"kind":{"const":"circle"},"r":{"type":"number"}}},
        {"type":"object","properties":{"kind":{"const":"box"},"w":{"type":"number"}}}]}"#,
    );
    let names = |input: &str| {
        let mut stream = AzaJsonStreamParser::default().viewed();
        stream.feed(input).for_each(drop);
        let snapshot = stream.view().expect("view").expect("root").detach();
        let Some(fields) = &open_fields(&AzaJsonParser::default().project_partial(
            schema.root(),
            snapshot.value.root(),
            snapshot.completion.cut.as_deref(),
        )) else {
            panic!("growing object");
        };
        fields
            .iter()
            .map(|(key, _)| key.as_str().unwrap().to_owned())
            .collect::<Vec<_>>()
    };
    assert_eq!(
        names(r#"{"kind":"ci"#),
        ["kind", "r"],
        "a prefix of circle still fits"
    );
    assert_eq!(
        names(r#"{"kind":"ci","#),
        ["kind"],
        "a closed \"ci\" can no longer become circle"
    );
    assert_eq!(names(r#"{"kind":"bo"#), ["kind", "w"]);
}

/// The outcome is `parse`'s: a value that departs from the schema, or is cut off, is still returned
/// whole, with its departures and completion beside it.
#[test]
fn project_with_is_parse_plus_departures_in_the_report() {
    let schema =
        compile(r#"{"type":"object","required":["a","b"],"properties":{"a":{"type":"integer"}}}"#);
    let parser = AzaJsonParser {
        diagnostics: AzaJsonDiagnosticsMode::On,
        ..AzaJsonParser::default()
    };
    let departures = |input: &str| {
        let outcome = parser
            .project_with(schema.root(), input)
            .expect("recovered");
        assert_eq!(outcome.value, parser.parse(input).unwrap().value);
        outcome
            .diagnostics
            .expect("report")
            .schema
            .expect("schema")
            .departures
    };
    use AzaJsonDepartureKind as K;
    let found: Vec<_> = departures(r#"{"a":"x"}"#)
        .into_iter()
        .map(|d| (d.path, d.kind))
        .collect();
    assert_eq!(
        found,
        [
            (vec![AzaJsonPathStep::Key("b".into())], K::Missing),
            (vec![AzaJsonPathStep::Key("a".into())], K::Type),
        ]
    );
    assert_eq!(departures(r#"{"a":1"#).len(), 1, "b is missing");
    assert!(departures(r#"{"a":1,"b":2}"#).is_empty());
    // Departures never spend max_errors, even the strictest one.
    let strict = AzaJsonParser {
        diagnostics: AzaJsonDiagnosticsMode::On,
        ..AzaJsonParser::strict()
    };
    assert!(strict.project_with(schema.root(), r#"{"a":"x"}"#).is_ok());
}

#[test]
fn misspelled_keywords_and_type_names_read_as_meant() {
    let schema = compile(
        r##"{"TYPE":"dict","props":{"n":{"type":"int","min":1},"s":{"type":["str","none"]}},
            "Required":["n"],"additional_properties":false,"any-of":[{"$ref":"#/defs/x"}],
            "defs":{"x":{"type":"map"}},"maxProps":3}"##,
    );
    assert!(
        unrecognized(schema.root()).is_empty(),
        "{:?}",
        unrecognized(schema.root())
    );
    use AzaJsonDepartureKind as K;
    assert_eq!(kinds(schema.root(), r#"{"n":1,"s":null}"#), []);
    assert_eq!(
        kinds(schema.root(), r#"{"n":"1","s":2,"z":0}"#),
        [K::Type, K::Type, K::NotAllowed]
    );
}

#[cfg(feature = "derive")]
mod derived {
    use super::{AzaJsonDepartureKind as K, kinds as departures, unrecognized};
    use partial_json_repair::AzaJsonRecover;
    use partial_json_repair::schema_of;

    #[allow(dead_code, reason = "only the schema is read")]
    #[derive(AzaJsonRecover, serde::Deserialize, schemars::JsonSchema)]
    #[serde(rename_all = "camelCase", deny_unknown_fields)]
    struct Node {
        node_name: String,
        #[serde(rename = "kind")]
        node_kind: Kind,
        weight: Option<f64>,
        #[serde(default)]
        children: Vec<Node>,
    }

    #[allow(dead_code, reason = "only the schema is read")]
    #[derive(AzaJsonRecover, serde::Deserialize, schemars::JsonSchema)]
    #[serde(rename_all = "lowercase")]
    enum Kind {
        Leaf,
        Branch,
    }

    fn kinds(input: &str) -> Vec<K> {
        let schema = schema_of::<Node>();
        assert!(
            unrecognized(schema.root()).is_empty(),
            "{:?}",
            unrecognized(schema.root())
        );
        departures(schema.root(), input)
    }

    #[test]
    fn a_derived_type_reads_serde_names_and_recurses() {
        assert_eq!(kinds(r#"{"nodeName":"a","kind":"leaf","weight":null}"#), []);
        assert_eq!(
            kinds(
                r#"{"nodeName":"a","kind":"branch","children":[{"nodeName":"b","kind":"leaf"}]}"#
            ),
            []
        );
        assert_eq!(
            kinds(r#"{"kind":"tree","node_name":1}"#),
            [K::Missing, K::Enum, K::NotAllowed]
        );
        assert_eq!(
            kinds(r#"{"nodeName":"a","kind":"leaf","children":[{"kind":"leaf"}]}"#),
            [K::Missing]
        );
    }

    /// The schemars recipe (D16: no feature, serialise `schema_for!` and pass it): its schema reads
    /// like the derived one, so a caller on schemars gets the same departures and the same partial
    /// at every prefix, and nothing it emits goes unrecognised.
    #[test]
    fn a_schemars_schema_projects_like_the_derived_one() {
        let text = serde_json::to_string(&schemars::schema_for!(Node)).expect("schemars json");
        let theirs = super::compile(&text);
        let ours = schema_of::<Node>();
        assert!(
            unrecognized(theirs.root()).is_empty(),
            "{:?}",
            unrecognized(theirs.root())
        );
        let parser = partial_json_repair::AzaJsonParser::default();
        for input in [
            r#"{"nodeName":"a","kind":"branch","weight":2.5,"children":[{"nodeName":"b","kind":"leaf"}]}"#,
            r#"{"kind":"tree","node_name":1}"#,
            r#"{"nodeName":"a","kind":"leaf","children":[{"kind":"leaf"}]}"#,
        ] {
            assert_eq!(
                departures(theirs.root(), input),
                departures(ours.root(), input),
                "{input}"
            );
            for end in 1..=input.len() {
                let mut stream = partial_json_repair::AzaJsonStreamParser::default().viewed();
                stream.feed(&input[..end]).for_each(drop);
                let Ok(Some(view)) = stream.view() else {
                    continue;
                };
                let view = view.detach();
                let cut = view.completion.cut.as_deref();
                assert_eq!(
                    super::shown(
                        &parser
                            .project_partial(theirs.root(), view.value.root(), cut)
                            .root()
                    ),
                    super::shown(
                        &parser
                            .project_partial(ours.root(), view.value.root(), cut)
                            .root()
                    ),
                    "{}",
                    &input[..end]
                );
            }
        }
    }
}

#[cfg(feature = "derive")]
mod typed {
    use partial_json_repair::{
        AzaJsonDiagnosticsMode, AzaJsonParser, AzaJsonRecover, AzaJsonTypedFailure,
    };

    #[derive(AzaJsonRecover, serde::Deserialize, Debug, PartialEq)]
    struct Reply {
        answer: String,
        #[serde(default)]
        score: Option<u8>,
    }

    #[test]
    fn project_converts_with_departures_in_the_report() {
        let parser = AzaJsonParser {
            diagnostics: AzaJsonDiagnosticsMode::On,
            ..AzaJsonParser::default()
        };
        let done = parser
            .project::<Reply>(r#"Sure: {"answer":"yes","extra":1}"#)
            .expect("fits");
        assert_eq!(
            done.value.value,
            Reply {
                answer: "yes".into(),
                score: None
            }
        );
        assert!(
            done.diagnostics
                .expect("report")
                .schema
                .expect("schema")
                .departures
                .is_empty()
        );
        assert!(matches!(
            parser.project::<Reply>(r#"{"answer":"y"#),
            Err(AzaJsonTypedFailure::Cut { .. })
        ));
        let Err(AzaJsonTypedFailure::Conversion { recovered, .. }) =
            parser.project::<Reply>(r#"{"score":3}"#)
        else {
            panic!("a missing field is a conversion failure");
        };
        assert_eq!(recovered, parser.parse(r#"{"score":3}"#).unwrap().value);
    }
}

#[cfg(feature = "derive")]
mod fitted {
    use partial_json_repair::{
        AzaJsonDiagnosticsMode, AzaJsonParser, AzaJsonPathStep, AzaJsonRecover,
        AzaJsonRecoverSwitches, AzaJsonSwitchableRepair as S, AzaJsonTypedFailure,
    };

    #[derive(AzaJsonRecover, serde::Deserialize, Debug, PartialEq)]
    #[serde(deny_unknown_fields)]
    struct Person {
        user_name: String,
        age: u32,
    }

    // A model reply that names the field in another case, quotes a number and adds a member: the
    // default fits each part and reports it; with those switches off, conversion refuses it.
    const REPLY: &str = r#"{"userName":"ann","age":"42","note":"x"}"#;

    #[test]
    fn schema_fits_are_on_by_default_and_reported() {
        let unfitted = AzaJsonParser {
            recover: AzaJsonRecoverSwitches::DEFAULT
                .without(S::SchemaKeyAlias)
                .without(S::SchemaNumberCast)
                .without(S::SchemaExtraKey),
            ..AzaJsonParser::default()
        };
        assert!(matches!(
            unfitted.project::<Person>(REPLY),
            Err(AzaJsonTypedFailure::Conversion { .. })
        ));
        let parser = AzaJsonParser {
            diagnostics: AzaJsonDiagnosticsMode::On,
            ..AzaJsonParser::default()
        };
        let done = parser.project::<Person>(REPLY).expect("fits");
        assert_eq!(
            done.value.value,
            Person {
                user_name: "ann".into(),
                age: 42
            }
        );
        let report = done.diagnostics.expect("report");
        let fits: Vec<_> = report
            .schema
            .expect("schema")
            .fits
            .iter()
            .map(|fit| (fit.kind, fit.path.clone()))
            .collect();
        let key = |name: &'static str| vec![AzaJsonPathStep::Key(name.into())];
        assert_eq!(
            fits,
            [
                (S::SchemaKeyAlias, key("user_name")),
                (S::SchemaExtraKey, key("note")),
                (S::SchemaNumberCast, key("age")),
            ]
        );
        // The alias reinterprets a spelling (0.03); the cast and the dropped member cost nothing.
        assert!(
            (report.confidence - 0.97).abs() < 1e-12,
            "{}",
            report.confidence
        );
    }

    #[test]
    fn a_typo_match_is_opt_in_and_never_ambiguous() {
        #[derive(AzaJsonRecover, serde::Deserialize, Debug)]
        #[allow(dead_code, reason = "only the schema is read")]
        struct Pair {
            color: Option<String>,
            colour: Option<String>,
        }
        let fits = |parser: &AzaJsonParser, input: &'static str| {
            parser.project::<Pair>(input).map_or_else(
                |_| Vec::new(),
                |done| {
                    done.diagnostics
                        .expect("report")
                        .schema
                        .expect("schema")
                        .fits
                },
            )
        };
        // Extra-key dropping off, so an unmatched key stays and only key matching is observed.
        let keys = AzaJsonRecoverSwitches::DEFAULT.without(S::SchemaExtraKey);
        let default = AzaJsonParser {
            recover: keys,
            diagnostics: AzaJsonDiagnosticsMode::On,
            ..AzaJsonParser::default()
        };
        let typo = AzaJsonParser {
            recover: keys.with(S::SchemaKeyTypo),
            ..default.clone()
        };
        // `colr` is one edit from `color` only; `colur` is one edit from both fields.
        assert!(fits(&default, r#"{"colr":"a"}"#).is_empty());
        assert_eq!(fits(&typo, r#"{"colr":"a"}"#)[0].kind, S::SchemaKeyTypo);
        assert!(fits(&typo, r#"{"colur":"a"}"#).is_empty());
        assert!(fits(&typo, r#"{"color":"a","colr":"b"}"#).is_empty());
    }
}

#[cfg(feature = "derive")]
mod candidate {
    use partial_json_repair::{
        AzaJsonDiagnosticsMode, AzaJsonParser, AzaJsonRecover, AzaJsonRecoverSwitches,
        AzaJsonSwitchableRepair as S,
    };

    #[derive(AzaJsonRecover, serde::Deserialize, Debug, PartialEq)]
    struct Answer {
        answer: String,
    }

    // A reply with a draft first and the answer second: by default the first root that fits is taken
    // and named by its index; switched off, the first root is projected and fails conversion.
    const REPLY: &str = r#"Draft: {"thinking":"hm"} Final: {"answer":"42"}"#;

    #[test]
    fn the_first_fitting_root_is_taken() {
        let first_only = AzaJsonParser {
            recover: AzaJsonRecoverSwitches::DEFAULT.without(S::SchemaCandidate),
            ..AzaJsonParser::default()
        };
        assert!(first_only.project::<Answer>(REPLY).is_err());
        let parser = AzaJsonParser {
            diagnostics: AzaJsonDiagnosticsMode::On,
            ..AzaJsonParser::default()
        };
        let done = parser.project::<Answer>(REPLY).expect("second root fits");
        assert_eq!(
            done.value.value,
            Answer {
                answer: "42".into()
            }
        );
        let fits = done
            .diagnostics
            .expect("report")
            .schema
            .expect("schema")
            .fits;
        assert_eq!(fits.len(), 1);
        assert_eq!((fits[0].kind, fits[0].value_index), (S::SchemaCandidate, 1));
    }
}

#[cfg(feature = "derive")]
mod streaming_hints {
    use partial_json_repair::{
        AzaJsonParser, AzaJsonPartialState as P, AzaJsonRecover, AzaJsonStreamParser, schema_of,
    };

    #[allow(dead_code, reason = "only the schema is read")]
    #[derive(AzaJsonRecover, serde::Deserialize)]
    struct Card {
        #[recover(gate)]
        kind: String,
        #[recover(atomic)]
        url: String,
        title: String,
    }

    /// What a screen would show for the stream fed `prefix`: the card's members by name, or `None`
    /// when the card itself is hidden.
    fn shown(prefix: &str) -> Option<Vec<(String, &'static str)>> {
        let schema = schema_of::<Card>();
        let mut stream = AzaJsonStreamParser::default().viewed();
        stream.feed(prefix).for_each(drop);
        let snapshot = stream.view().expect("view").expect("root").detach();
        let partial = AzaJsonParser::default().project_partial(
            schema.root(),
            snapshot.value.root(),
            snapshot.completion.cut.as_deref(),
        );
        let root = partial.root();
        match root.state() {
            P::Absent => None,
            P::Object(members) => Some(
                members
                    .map(|(key, node)| {
                        let state = match node.state() {
                            P::Absent => "absent",
                            P::Done(_) => "done",
                            P::String(_) => "growing",
                            P::Array(_) | P::Object(_) => "open",
                        };
                        (key.as_str().unwrap_or_default().to_owned(), state)
                    })
                    .collect(),
            ),
            other => panic!("a card projects to an object, got {other:?}"),
        }
    }

    #[test]
    fn a_gate_hides_the_card_and_an_atomic_field_hides_itself_until_complete() {
        let named = |list: &[(&str, &'static str)]| {
            Some(
                list.iter()
                    .map(|(k, s)| ((*k).to_owned(), *s))
                    .collect::<Vec<_>>(),
            )
        };
        // The tag that decides how to render is still being written: nothing shows.
        assert_eq!(shown(r#"{"kind":"im"#), None);
        assert_eq!(shown(r#"{"title":"Hi"#), None);
        // Tag done; the half-written URL stays hidden while the title grows.
        assert_eq!(
            shown(r#"{"kind":"img","url":"http://ex"#),
            named(&[("kind", "done"), ("url", "absent"), ("title", "absent")])
        );
        assert_eq!(
            shown(r#"{"kind":"img","url":"http://x","title":"A"#),
            named(&[("kind", "done"), ("url", "done"), ("title", "growing")])
        );
        // A renderer reads finished members in its own types.
        let schema = schema_of::<Card>();
        let mut stream = AzaJsonStreamParser::default().viewed();
        stream
            .feed(r#"{"kind":"img","url":"http://x","title":"A"#)
            .for_each(drop);
        let snapshot = stream.view().expect("view").expect("root").detach();
        let card = AzaJsonParser::default().project_partial(
            schema.root(),
            snapshot.value.root(),
            snapshot.completion.cut.as_deref(),
        );
        let url: String = card
            .root()
            .get("url")
            .and_then(|node| node.done())
            .expect("done")
            .expect("a string");
        assert_eq!(url, "http://x");
        assert!(
            card.root()
                .get("title")
                .and_then(|node| node.done::<String>())
                .is_none(),
            "still growing"
        );
    }
}

/// Reading a schema walks its own stack: 20k levels need about 13 bytes of host stack each to fit
/// 256 KiB, far below any recursive frame.
#[test]
fn deep_schema_reads_on_a_small_stack() {
    let worker = std::thread::Builder::new()
        .stack_size(256 * 1024)
        .spawn(|| {
            let depth = 20_000;
            let text = format!("{}true{}", "{\"items\":".repeat(depth), "}".repeat(depth));
            let parser = AzaJsonParser {
                max_depth: core::num::NonZeroUsize::MAX,
                ..AzaJsonParser::default()
            };
            let value = parser.parse(text.as_str()).expect("nested schema").value;
            assert!(unrecognized(value.root()).is_empty());
        });
    assert!(worker.expect("spawn").join().is_ok());
}

/// A partial walks its own stack: a reply cut 20k levels deep projects on a 256 KiB thread, and every
/// level is still being written.
#[test]
fn deep_partial_projects_on_a_small_stack() {
    let worker = std::thread::Builder::new()
        .stack_size(256 * 1024)
        .spawn(|| {
            let depth = 20_000;
            let parser = AzaJsonParser {
                max_depth: core::num::NonZeroUsize::MAX,
                ..AzaJsonParser::default()
            };
            let schema = compile(r##"{"type":"array","items":{"$ref":"#"}}"##);
            let text = format!("{}1", "[".repeat(depth));
            let outcome = parser.parse(text.as_str()).expect("cut reply");
            let cut = outcome.completion.as_ref().and_then(|c| c.cut.as_deref());
            let partial = parser.project_partial(schema.root(), outcome.value.root(), cut);
            let mut level = partial.root();
            let mut open = 0;
            while let AzaJsonPartialState::Array(mut items) = level.state() {
                open += 1;
                let Some(inner) = items.next() else {
                    break;
                };
                level = inner;
            }
            assert_eq!(open, depth, "every level is open");
            assert!(
                matches!(level.state(), AzaJsonPartialState::Absent),
                "the cut number may grow"
            );
        });
    assert!(worker.expect("spawn").join().is_ok());
}

/// The corpus cannot hold an input this deep. A walk that recursed per level (departures, branch
/// choice, the fit, the partial) aborts on a 256 KiB thread, and a union re-checked at every level
/// makes the walk O(depth²) and stalls. Union verdicts and fits run with a report requested.
#[test]
fn schema_and_value_nested_20k_deep_project_on_a_small_stack() {
    let worker = std::thread::Builder::new()
        .stack_size(256 * 1024)
        .spawn(|| {
            let depth = 20_000;
            let level = r#"{"anyOf":[{"type":"object","required":["a"],"properties":{"a":"#;
            let schema = format!(
                "{}{}{}",
                level.repeat(depth),
                r#"{"type":"object","properties":{"n":{"type":"number"}}}"#,
                "}}]}".repeat(depth)
            );
            let parser = AzaJsonParser {
                max_depth: core::num::NonZeroUsize::MAX,
                diagnostics: AzaJsonDiagnosticsMode::On,
                ..AzaJsonParser::default()
            };
            let schema = parser.parse(schema.as_str()).expect("schema").value;
            let text = format!(
                "{}{{\"n\":1}}{}",
                "{\"a\":".repeat(depth),
                "}".repeat(depth)
            );
            let departures = |input: &str| {
                parser
                    .project_with(schema.root(), input)
                    .expect("projected")
                    .diagnostics
                    .expect("report")
                    .schema
                    .expect("schema report")
                    .departures
            };
            assert!(departures(&text).is_empty());
            // The innermost value is not an object, so no branch fits all the way down: the walk
            // reached the bottom, and the root union reports it once.
            let wrong = text.replacen("{\"n\":1}", "1", 1);
            let found: Vec<_> = departures(&wrong)
                .into_iter()
                .map(|d| (d.path, d.kind))
                .collect();
            assert_eq!(found, [(Vec::new(), AzaJsonDepartureKind::NoBranch)]);
            let cut = &text[..text.len() - depth];
            // Without a report, closing the cut stores no repair entries; with one, each still copies
            // its path, and the partial needs none.
            let plain = AzaJsonParser {
                max_depth: core::num::NonZeroUsize::MAX,
                ..AzaJsonParser::default()
            };
            let outcome = plain.parse(cut).expect("cut");
            let partial = parser.project_partial(
                schema.root(),
                outcome.value.root(),
                outcome.completion.as_ref().and_then(|c| c.cut.as_deref()),
            );
            assert!(matches!(
                partial.root().state(),
                AzaJsonPartialState::Object(_)
            ));
        });
    assert!(worker.expect("spawn").join().is_ok());
}

/// A member's state as a test compares it: an open container is only `Open`.
#[derive(Debug, PartialEq)]
enum Field<'v> {
    Absent,
    Done(AzaJson<'v>),
    String(partial_json_repair::AzaJsonString<'v>),
    Open,
}

/// An open object's members and their states, or `None` when the root is not an open object.
fn open_fields<'v>(
    partial: &AzaJsonPartial<'_, 'v>,
) -> Option<Vec<(partial_json_repair::AzaJsonString<'v>, Field<'v>)>> {
    let root = partial.root();
    let AzaJsonPartialState::Object(members) = root.state() else {
        return None;
    };
    Some(
        members
            .map(|(key, node)| {
                let field = match node.state() {
                    AzaJsonPartialState::Absent => Field::Absent,
                    AzaJsonPartialState::Done(value) => Field::Done(value),
                    AzaJsonPartialState::String(text) => Field::String(text),
                    AzaJsonPartialState::Array(_) | AzaJsonPartialState::Object(_) => Field::Open,
                };
                (key.into_owned(), field)
            })
            .collect(),
    )
}

/// What a screen shows for one partial, owned so it outlives the next `feed`.
#[derive(Debug, Clone, PartialEq)]
enum Shown {
    Absent,
    Done(String),
    /// A finished string, kept as text so the text it grew from can be compared.
    DoneText(String),
    Text(String),
    List(Vec<Shown>),
    Card(Vec<(String, Shown)>),
}

fn shown(node: &AzaJsonPartialNode<'_, '_>) -> Shown {
    match node.state() {
        AzaJsonPartialState::Absent => Shown::Absent,
        AzaJsonPartialState::Done(AzaJson::String(text)) => {
            Shown::DoneText(text.text().expect("text").into_owned())
        }
        AzaJsonPartialState::Done(value) => Shown::Done(format!("{value:?}")),
        AzaJsonPartialState::String(text) => Shown::Text(text.text().expect("text").into_owned()),
        AzaJsonPartialState::Array(items) => Shown::List(items.map(|item| shown(&item)).collect()),
        AzaJsonPartialState::Object(members) => Shown::Card(
            members
                .map(|(key, value)| (key.text().expect("key").into_owned(), shown(&value)))
                .collect(),
        ),
    }
}

/// Whether `next` only adds to `prev`: the screen never takes back text it showed, and a done
/// value never changes. Holds for input with no duplicate, retraction or refusal (D15).
fn extends(prev: &Shown, next: &Shown) -> bool {
    match (prev, next) {
        (Shown::Absent, _) => true,
        (Shown::Done(a), Shown::Done(b)) | (Shown::DoneText(a), Shown::DoneText(b)) => a == b,
        (Shown::Text(a), Shown::Text(b) | Shown::DoneText(b)) => b.starts_with(a.as_str()),
        (Shown::List(a), Shown::List(b)) => {
            a.len() <= b.len() && a.iter().zip(b).all(|(x, y)| extends(x, y))
        }
        (Shown::List(_) | Shown::Card(_), Shown::Done(_)) => true,
        (Shown::Card(a), Shown::Card(b)) => a.iter().all(|(key, x)| {
            b.iter()
                .find(|(other, _)| other == key)
                .is_some_and(|(_, y)| extends(x, y))
        }),
        _ => false,
    }
}

/// Job 1 (streamed display): fed one character at a time, every typed snapshot extends the one
/// before, numbers and literals appear only once complete, and the last snapshot is the whole value.
#[test]
fn every_prefix_snapshot_extends_the_previous_one() {
    let schema = compile(
        r#"{"type":"object","properties":{"title":{"type":"string"},"count":{"type":"integer"},
        "ok":{"type":"boolean"},"none":{"type":"null"},"tags":{"type":"array","items":{"type":"string"}},
        "rows":{"type":"array","items":{"type":"object","properties":{"x":{"type":"number"},"s":{"type":"string"}}}}}}"#,
    );
    let input = "{\"title\":\"Line one\nline \\\"two\\\"\",\"count\":1234,\"ok\":true,\"none\":null,\
        \"tags\":[\"a\",\"bc\"],\"rows\":[{\"x\":-1.5e3,\"s\":\"q\"},{\"x\":7}]}";
    let parser = AzaJsonParser::default();
    let mut stream = AzaJsonStreamParser::default().viewed();
    let mut prev = Shown::Absent;
    let mut fed = String::new();
    for ch in input.chars() {
        fed.push(ch);
        stream.feed(ch.to_string().as_str()).for_each(drop);
        let Ok(Some(snapshot)) = stream.view() else {
            continue;
        };
        let snapshot = snapshot.detach();
        let next = shown(
            &parser
                .project_partial(
                    schema.root(),
                    snapshot.value.root(),
                    snapshot.completion.cut.as_deref(),
                )
                .root(),
        );
        assert!(
            extends(&prev, &next),
            "after {fed:?}:\n{prev:?}\n->\n{next:?}"
        );
        if let Shown::Card(fields) = &next {
            for name in ["count", "ok", "none"] {
                let state = &fields
                    .iter()
                    .find(|(key, _)| key == name)
                    .expect("declared")
                    .1;
                assert!(
                    matches!(state, Shown::Absent | Shown::Done(_)),
                    "{name} grew: {state:?}"
                );
            }
        }
        prev = next;
    }
    let whole = partial_json_repair::parse(input).expect("whole").value;
    assert_eq!(
        prev,
        Shown::Done(format!("{whole:?}")),
        "the last snapshot is the whole value"
    );
}

/// What a screen holds: of members with one name the last, where the first stood.
fn drawn(node: &AzaJsonPartialNode<'_, '_>) -> Shown {
    fn by_name(shown: Shown) -> Shown {
        match shown {
            Shown::List(items) => Shown::List(items.into_iter().map(by_name).collect()),
            Shown::Card(fields) => {
                let mut card = Shown::Card(Vec::new());
                for (name, field) in fields {
                    draw(&mut card, &[Step::Name(name)], by_name(field));
                }
                card
            }
            other => other,
        }
    }
    by_name(shown(node))
}

enum Step {
    Name(String),
    At(usize),
}

/// Draws `new` where `path` leads from `screen`.
fn draw(screen: &mut Shown, path: &[Step], new: Shown) {
    let Some((step, rest)) = path.split_first() else {
        *screen = new;
        return;
    };
    match (screen, step) {
        (Shown::Card(fields), Step::Name(name)) => {
            let at = fields.iter().position(|(other, _)| other == name);
            let at = at.unwrap_or_else(|| {
                fields.push((name.clone(), Shown::Absent));
                fields.len() - 1
            });
            draw(&mut fields[at].1, rest, new);
        }
        (Shown::List(items), Step::At(at)) => {
            if *at == items.len() {
                items.push(Shown::Absent);
            }
            draw(&mut items[*at], rest, new);
        }
        (screen, _) => panic!("nothing stands below {screen:?}"),
    }
}

/// Schemas over the names the texts use, one for each way a change can alter what stands around it.
const AROUND: &[&str] = &[
    r#"{}"#,
    r#"{"properties":{"b":{"items":{"type":"number"},"properties":{"c":{"type":"string"}}},
        "a":{"type":"string"},"c":{"properties":{"e":{},"d":{"type":"string"}}}},
        "additionalProperties":{"type":"number"}}"#,
    r#"{"x-gate":["b"],"properties":{"a":{},"b":{},"c":{"x-gate":["d"],"properties":{"d":{},"a":{}}}},
        "items":{"x-gate":["c"],"properties":{"a":{}}}}"#,
    r#"{"properties":{"a":{"x-atomic":true},"b":{"x-atomic":true},"c":{"properties":{"d":{"x-atomic":true}}}},
        "items":{"x-atomic":true}}"#,
    r##"{"$ref":"#/$defs/any","$defs":{"any":{"properties":{"c":{"$ref":"#/$defs/any"},
        "b":{"$ref":"#/$defs/any"},"a":{"x-atomic":true}},"items":{"$ref":"#/$defs/any"}}}}"##,
    r#"{"allOf":[{"properties":{"a":{"type":"string"}}},{"x-gate":["a"],"properties":{"b":{"items":{"x-atomic":true}}}}]}"#,
    r#"{"properties":{"b":{"anyOf":[{"type":"array","items":{"x-atomic":true}},{"properties":{"a":{}}}]},
        "c":{"oneOf":[{"properties":{"a":{"const":"it"},"z":{}},"required":["a"]},{"properties":{"d":{}}}]}},
        "items":{"anyOf":[{"properties":{"k":{"const":"w"},"z":{}}},{"properties":{"k":{},"a":{}}}]}}"#,
];

/// A screen that draws only what `partial_changes` names shows what drawing the whole partial shows,
/// after every chunk of every text, whatever the schema hides, gates or chooses by the value.
#[test]
fn drawing_every_partial_change_gives_the_partial() {
    let mut appended = 0;
    for (schema, (text, parser)) in AROUND
        .iter()
        .flat_map(|schema| super::views::with_settings().map(move |with| (schema, with)))
    {
        let reading = parser.read_schema(compile(schema).root());
        for step in [1, 3, 100] {
            let mut stream = AzaJsonStreamParser::new(parser.clone()).viewed();
            let mut screen = None::<Shown>;
            for chunk in text.as_bytes().chunks(step) {
                stream.feed(chunk).for_each(drop);
                for change in stream.partial_changes(&reading) {
                    let path: Vec<_> = change.path().collect();
                    assert_eq!(
                        (path.len(), path.last()),
                        (change.depth(), change.step().as_ref())
                    );
                    let path: Vec<_> = path
                        .iter()
                        .map(|step| match step {
                            AzaJsonPathStep::Key(key) => {
                                Step::Name(key.text().expect("key").into())
                            }
                            AzaJsonPathStep::Index(at) => Step::At(*at),
                        })
                        .collect();
                    let new = drawn(&change.node);
                    if let (Some(added), Shown::Text(now) | Shown::DoneText(now)) =
                        (&change.added, &new)
                    {
                        appended += 1;
                        let now = now
                            .strip_suffix(parser.cut_suffix.as_str().expect("text"))
                            .unwrap_or(now);
                        assert!(now.ends_with(added.as_str().expect("text")), "{text:?}");
                    }
                    draw(screen.get_or_insert(Shown::Absent), &path, new);
                }
                if let Ok(Some(view)) = stream.view() {
                    let cut = view.completion().cut.as_deref();
                    let partial = parser.project_partial(&reading, view.value.clone(), cut);
                    assert_eq!(
                        screen,
                        Some(drawn(&partial.root())),
                        "{text:?} by {step} under {schema}"
                    );
                }
            }
        }
    }
    assert!(appended > 0, "no string grew");
}

/// A token names the string it lengthened however deep that stands, and what stands around it only
/// where the value there chooses how it reads.
#[test]
fn a_partial_change_names_no_more_than_it_can_alter() {
    let parser = AzaJsonParser::default();
    let text = r#"{"card":{"kind":"note","rows":[{"text":"he"#;
    let told = |schema: &str| {
        let reading = parser.read_schema(compile(schema).root());
        let mut stream = AzaJsonStreamParser::default().viewed();
        stream.feed(text).for_each(drop);
        stream.partial_changes(&reading).for_each(drop);
        stream.feed("llo").for_each(drop);
        let line = |change: partial_json_repair::AzaJsonPartialChange<'_>| {
            let added = change
                .added
                .as_ref()
                .map(|text| text.as_str().unwrap().to_owned());
            (change.depth(), added, shown(&change.node))
        };
        stream
            .partial_changes(&reading)
            .map(line)
            .collect::<Vec<_>>()
    };
    let grown = (4, Some("llo".to_owned()), Shown::Text("hello".into()));
    let row = r#"{"properties":{"text":{"type":"string"}}}"#;
    let card = |rows: &str| {
        format!(
            r#"{{"properties":{{"card":{{"x-gate":["kind"],"properties":{{"kind":{{}},"rows":{rows}}}}}}}}}"#
        )
    };
    assert_eq!(told("{}"), core::slice::from_ref(&grown));
    let by_place = card(&format!(r#"{{"items":{row}}}"#));
    assert_eq!(told(&by_place), core::slice::from_ref(&grown));
    let by_name = card(r##"{"items":{"$ref":"#/$defs/row"}}"##);
    let by_name = format!(
        r#"{},"$defs":{{"row":{row}}}}}"#,
        &by_name[..by_name.len() - 1]
    );
    assert_eq!(told(&by_name), [grown]);
    let chosen = card(&format!(
        r#"{{"items":{{"anyOf":[{row},{{"type":"null"}}]}}}}"#
    ));
    let row = Shown::Card(vec![("text".into(), Shown::Text("hello".into()))]);
    assert_eq!(told(&chosen), [(3, None, row)]);

    // The way to a string is kept for the schema it was found in, and no other.
    let (plain, chosen) = (compile("{}"), compile(&chosen));
    let readings = [&plain, &chosen].map(|schema| parser.read_schema(schema.root()));
    let mut stream = AzaJsonStreamParser::default().viewed();
    stream.feed(text).for_each(drop);
    stream.partial_changes(&readings[0]).for_each(drop);
    for (at, depth) in [(0, 4), (1, 3), (0, 4), (1, 3)] {
        stream.feed("llo").for_each(drop);
        let depths: Vec<_> = stream
            .partial_changes(&readings[at])
            .map(|change| change.depth())
            .collect();
        assert_eq!(depths, [depth]);
    }
}
