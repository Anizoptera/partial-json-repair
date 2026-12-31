//! Duplicate handling must not change when an object crosses the size at which the builder swaps a
//! linear scan for an index.
//!
//! The threshold is an internal acceleration, so it is exactly the kind of boundary a corpus of
//! small documents cannot see: the recorded inputs have a median of 25 bytes, so every one of them
//! takes the linear path and the indexed path would ship untested. These cases sit on both sides of
//! it deliberately.

use partial_json_repair::{
    AzaJson, AzaJsonDuplicateKeys, AzaJsonParser, AzaJsonString, AzaJsonText, canonical_of,
};

/// Read with `Resolve`, the answer the TypeScript package gives; the default keeps repeats (below).
fn parse(src: &str) -> String {
    let options = AzaJsonParser {
        duplicate_keys: AzaJsonDuplicateKeys::Resolve,
        ..AzaJsonParser::default()
    };
    canonical_of(
        &options
            .parse(src)
            .map(|read| read.value)
            .expect("input is well-formed JSON"),
    )
}

/// `Resolve`: the LAST value of a duplicate key wins, and it wins at the FIRST position — which is
/// what `obj[k] = v` does in JavaScript, and the half that is easy to lose by pushing instead.
#[test]
fn last_duplicate_wins_at_first_position_on_both_paths() {
    // Below the threshold: the linear scan decides.
    assert_eq!(parse(r#"{"a":1,"b":2,"a":3}"#), r#"{"a":3,"b":2}"#);

    // Across the threshold: the duplicate arrives after the index has been built, and the key it
    // replaces was placed before it existed. Getting the handover wrong moves the member.
    let mut wide = String::from("{");
    for k in 0..40 {
        wide.push_str(&format!("\"k{k}\":{k},"));
    }
    wide.push_str("\"k0\":999}");
    let parsed = parse(&wide);
    assert!(
        parsed.starts_with(r#"{"k0":999,"k1":1,"#),
        "duplicate must overwrite in place, got {parsed}"
    );
    assert_eq!(
        parsed.matches("\"k0\"").count(),
        1,
        "the key must appear once, got {parsed}"
    );
}

/// A duplicate of a key that was itself inserted AFTER the index existed.
///
/// The case the two above cannot see: they duplicate early keys, which the index's initial build
/// captured, so an index that stopped recording later insertions still answers them correctly. A
/// mutation that did exactly that left both of them green, which is how this case came to exist.
#[test]
fn a_key_added_after_the_index_is_still_deduplicated() {
    let mut src = String::from("{");
    for k in 0..40 {
        src.push_str(&format!("\"k{k}\":{k},"));
    }
    // `k30` was placed long after the index was built from the first members.
    src.push_str("\"k30\":555}");
    let parsed = parse(&src);
    assert_eq!(
        parsed.matches("\"k30\"").count(),
        1,
        "a late key was duplicated rather than overwritten: {parsed}"
    );
    assert!(
        parsed.contains(r#""k30":555"#),
        "a late duplicate kept the wrong value: {parsed}"
    );
}

/// A duplicate landing exactly at the handover, where one insertion scans linearly and the next
/// consults an index built from the entries that scan produced.
#[test]
fn the_threshold_itself_is_not_a_seam() {
    for width in 14..20 {
        let mut src = String::from("{");
        for k in 0..width {
            src.push_str(&format!("\"k{k}\":{k},"));
        }
        src.push_str("\"k3\":777}");
        let parsed = parse(&src);
        assert_eq!(
            parsed.matches("\"k3\"").count(),
            1,
            "width {width} duplicated a key: {parsed}"
        );
        assert!(
            parsed.contains(r#""k3":777"#),
            "width {width} kept the wrong value: {parsed}"
        );
    }
}

/// The default keeps every member as written: no check and no index while reading, nothing the
/// input spelled is lost, and `get` answers the LAST member of a name, as `JSON.parse` does. Both
/// sides of the index boundary, because the strict reader and recovery each skip the check.
#[test]
fn the_default_keeps_repeats_and_get_answers_the_last() {
    let options = AzaJsonParser::default();
    let mut wide = String::from(r#"{"a":1,"b":2,"a":3"#);
    for k in 0..30 {
        wide.push_str(&format!(r#","k{k}":{k}"#));
    }
    wide.push_str(r#","a":4}"#);
    for (src, last) in [(r#"{"a":1,"b":2,"a":3}"#, "3"), (wide.as_str(), "4")] {
        let read = options.parse(src).expect("input is well-formed JSON").value;
        let AzaJson::Object(object) = read.root() else {
            panic!("an object");
        };
        let keys: Vec<String> = object
            .members()
            .map(|(key, _)| canonical_of(&key))
            .collect();
        assert_eq!(
            keys.iter().filter(|key| key.as_str() == r#""a""#).count(),
            if last == "3" { 2 } else { 3 },
            "every repeat is kept, in source order: {src}"
        );
        let got = object.get(AzaJsonString::from("a")).expect("a is present");
        assert_eq!(
            canonical_of(&got),
            last,
            "get answers the last member: {src}"
        );
    }
}

/// Typed decoding gives a target that refuses a repeat (serde's derived struct) one member per key
/// whatever the option says, so a working decode never turns into a refusal; a map target is handed
/// every kept member, and its own insert keeps the last value.
#[cfg(feature = "serde")]
#[test]
fn typed_decoding_resolves_repeats_only_for_targets_that_refuse_them() {
    #[derive(serde::Deserialize)]
    struct Point {
        a: i64,
        b: i64,
    }
    let keep = AzaJsonParser::default();
    assert_eq!(keep.duplicate_keys, AzaJsonDuplicateKeys::Keep);
    let point: Point = keep
        .parse_typed(r#"{"a":1,"b":2,"a":3}"#)
        .expect("a repeat is resolved, not refused")
        .value
        .value;
    assert_eq!((point.a, point.b), (3, 2));
    let point: Point = partial_json_repair::from_str(r#"{"a":1,"b":2,"a":3}"#).expect("resolved");
    assert_eq!((point.a, point.b), (3, 2));
    // The free door reads with the default `Keep` too: the struct is redone with one member per
    // key, and the maps see every member as kept.
    fn typed<T: serde::de::DeserializeOwned>(text: &str) -> T {
        partial_json_repair::parse_typed(text)
            .expect("resolved")
            .value
            .value
    }
    let point: Point = typed(r#"{"a":1,"b":2,"a":3}"#);
    assert_eq!((point.a, point.b), (3, 2));
    let map: std::collections::BTreeMap<String, i64> = typed(r#"{"a":1,"b":2,"a":3}"#);
    assert_eq!(map, [("a".into(), 3), ("b".into(), 2)].into());
    let ordered: Ordered = typed(r#"{"a":1,"b":2,"a":3}"#);
    assert_eq!(
        ordered.0,
        [("a".into(), 1), ("b".into(), 2), ("a".into(), 3)]
    );
    // The strict serde door keeps repeats while reading too.
    let map: std::collections::BTreeMap<String, i64> =
        partial_json_repair::from_str(r#"{"a":1,"b":2,"a":3}"#).expect("resolved");
    assert_eq!(map, [("a".into(), 3), ("b".into(), 2)].into());
    let ordered: Ordered =
        partial_json_repair::from_slice(br#"{"a":1,"b":2,"a":3}"#).expect("resolved");
    assert_eq!(
        ordered.0,
        [("a".into(), 1), ("b".into(), 2), ("a".into(), 3)]
    );
}

/// A map target that keeps entry order and every entry it is handed, so a repeat or a moved
/// member shows.
#[cfg(feature = "serde")]
struct Ordered(Vec<(String, i64)>);

#[cfg(feature = "serde")]
impl<'de> serde::Deserialize<'de> for Ordered {
    fn deserialize<D: serde::Deserializer<'de>>(deserializer: D) -> Result<Self, D::Error> {
        struct Entries;
        impl<'de> serde::de::Visitor<'de> for Entries {
            type Value = Ordered;
            fn expecting(&self, f: &mut core::fmt::Formatter<'_>) -> core::fmt::Result {
                f.write_str("an object")
            }
            fn visit_map<A: serde::de::MapAccess<'de>>(
                self,
                mut map: A,
            ) -> Result<Ordered, A::Error> {
                let mut entries = Vec::new();
                while let Some(entry) = map.next_entry()? {
                    entries.push(entry);
                }
                Ok(Ordered(entries))
            }
        }
        deserializer.deserialize_map(Entries)
    }
}

#[test]
fn pointer_reads_follow_rfc_6901() {
    let read = |source: &'static str| {
        partial_json_repair::AzaJsonParser::default()
            .parse(source)
            .expect("valid")
            .value
    };
    let doc = read(r#"{"a":[10,{"b/c":1}],"a":[20],"x":{"0":"zero"}}"#);
    let root = doc.root();
    let at = |p: &str| {
        root.pointer(p)
            .map(|v| partial_json_repair::canonical_of(&v))
    };
    assert_eq!(at(""), Some(partial_json_repair::canonical_of(&root)));
    assert_eq!(
        at("/a/0").as_deref(),
        Some("20"),
        "a repeated key answers its last member"
    );
    assert_eq!(
        at("/x/0").as_deref(),
        Some(r#""zero""#),
        "a digit token reads an object key"
    );
    for missing in ["/a/1", "/a/01", "/a/-", "/a/", "a", "/nope", "/a/0/deeper"] {
        assert_eq!(at(missing), None, "{missing}");
    }
    let doc = read(r#"[10,{"b/c":1,"m~n":2,"":3}]"#);
    let root = doc.root();
    let at = |p: &str| {
        root.pointer(p)
            .map(|v| partial_json_repair::canonical_of(&v))
    };
    assert_eq!(at("/1/b~1c").as_deref(), Some("1"));
    assert_eq!(at("/1/m~0n").as_deref(), Some("2"));
    assert_eq!(
        at("/1/").as_deref(),
        Some("3"),
        "an empty token names the empty key"
    );
}

#[test]
fn pointer_selection_reads_what_a_parsed_pointer_reads() {
    let source = r#"{"a":[10,{"b/c":1,"m~n":2,"":3}],"x":{"0":"zero"}}"#;
    let parsed = partial_json_repair::AzaJsonParser::default()
        .parse(source)
        .expect("valid")
        .value;
    let root = parsed.root();
    for pointer in [
        "",
        "/a",
        "/a/0",
        "/a/1/b~1c",
        "/a/1/m~0n",
        "/a/1/",
        "/x/0",
        "/a/01",
        "/a/-",
        "/a/9",
        "/nope",
    ] {
        let path = partial_json_repair::AzaJsonPathSegment::pointer(pointer).expect("pointer");
        let selected = partial_json_repair::AzaJsonParser::default()
            .select(vec![path])
            .expect("selector")
            .parse(source)
            .expect("valid")
            .value;
        let got = selected
            .first()
            .map(|matched| partial_json_repair::canonical_of(&matched.value));
        let want = root
            .pointer(pointer)
            .map(|v| partial_json_repair::canonical_of(&v));
        assert_eq!(got, want, "{pointer:?}");
    }
    assert_eq!(partial_json_repair::AzaJsonPathSegment::pointer("a"), None);
}

/// Under `Resolve`, a wide object the strict reader hands to recovery at damage still resolves a
/// repeated key placed before the hand-over: the strict reader checks keys past the indexed width
/// only at its own close, which a hand-over never reaches.
#[test]
fn handed_over_wide_object_resolves_repeated_keys() {
    let mut members: Vec<String> = (0..20).map(|i| format!("\"k{i}\":{i}")).collect();
    members.push("\"k3\":99".into());
    for tail in ["", ",\"z\":1", ",\"z\":tru"] {
        let source = format!("{{{}{tail}", members.join(","));
        let value = partial_json_repair::AzaJsonParser {
            duplicate_keys: partial_json_repair::AzaJsonDuplicateKeys::Resolve,
            ..partial_json_repair::AzaJsonParser::default()
        }
        .parse(source.as_str())
        .expect("recovered")
        .value;
        let canonical = partial_json_repair::canonical_of(&value.root());
        assert_eq!(
            canonical.matches("\"k3\"").count(),
            1,
            "{source} -> {canonical}"
        );
        assert!(canonical.contains("\"k3\":99"), "{source} -> {canonical}");
    }
}

#[test]
fn a_walk_from_the_end_costs_one_step_a_value() {
    let input = format!(
        "{{\"list\": [{}], {}}}",
        vec!["[0]"; 200_000].join(","),
        (0..50_000)
            .map(|n| format!("\"k{n}\": {{\"n\": {n}}}"))
            .collect::<Vec<_>>()
            .join(",")
    );
    let document = AzaJsonParser::default().parse(&*input).unwrap().value;
    let AzaJson::Object(object) = document.root() else {
        panic!("an object");
    };
    let Some(AzaJson::Array(list)) = object.get("list") else {
        panic!("a list");
    };
    assert_eq!(list.iter().rev().count(), 200_000);
    let keys = |members: Vec<_>| -> Vec<String> {
        let named = members.into_iter();
        named
            .map(|(key, value): (AzaJsonText<'_>, AzaJson<'_>)| format!("{key:?} {value:?}"))
            .collect()
    };
    let mut forward = keys(object.members().skip(1).collect());
    forward.reverse();
    let mut back = keys(object.members().rev().collect());
    back.truncate(50_000);
    assert_eq!(back, forward);
    // Both ends in turn meet in the middle.
    let mut both = object.members().skip(49_997);
    let ends = [
        both.next(),
        both.next_back(),
        both.next(),
        both.next_back(),
        both.next(),
    ];
    let names: Vec<_> = ends
        .into_iter()
        .map(|member| member.map(|(key, _)| key.as_str().unwrap().to_owned()))
        .collect();
    let name = |n: &str| Some(n.to_owned());
    assert_eq!(
        names,
        [
            name("k49996"),
            name("k49999"),
            name("k49997"),
            name("k49998"),
            None
        ]
    );
}
