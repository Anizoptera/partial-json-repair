//! What a selection found in one input: every match is a value of a yy document, whichever way it
//! was found.

use alloc::{borrow::Cow, string::String, sync::Arc, vec::Vec};

use super::{Doc, DocHandle, Kind, excerpts::closing_quote, once::OnceLock};
use crate::{
    AzaJson, AzaJsonDocument, AzaJsonSelectorIds, AzaJsonString,
    index::{Block, Carry},
    report::{AzaJsonPathStep as Step, AzaJsonSourcePath},
    stored::Reads,
};

/// One match.
pub(crate) struct Hit {
    /// The document that holds its value, and the value's index there.
    pub(crate) doc: usize,
    pub(crate) at: usize,
    pub(crate) selectors: AzaJsonSelectorIds,
}

/// A value read without the input around it.
pub(crate) struct Alone {
    /// Where it starts in the input, its key included when that was searched for ([`Place::Keys`]).
    pub(crate) start: usize,
    pub(crate) end: usize,
    /// Its index in its document.
    pub(crate) value: usize,
    /// Its first match. Those up to the next value's first are in it too.
    pub(crate) hits: usize,
}

/// One of the values of the input that share a document.
pub(crate) struct Within {
    /// Its index there.
    pub(crate) value: usize,
    /// Which value of the input it is.
    pub(crate) nth: usize,
    /// Its first match. Those up to the next value's first are in it too.
    pub(crate) hits: usize,
}

/// What the paths of the matches are told from.
pub(crate) enum Place {
    /// They stand in the one document, under this value of it.
    Under(usize),
    /// In several values of the one document.
    Each(Vec<Within>),
    /// The caller named the one match by its full path.
    Named(Arc<[Step<'static>]>),
    /// In values of keys that were searched for.
    Keys(Vec<Alone>),
    /// In values a path led to.
    Values(Vec<Alone>),
}

/// One selection's matches in delivery order, which can close children before parents.
pub(crate) struct Found<'a> {
    input: &'a [u8],
    docs: Vec<DocHandle>,
    hits: Vec<Hit>,
    place: Place,
    reads: Reads,
    /// Built at the first path read, all in one pass: callers that count matches or read values
    /// never ask. The lifetime is erased because a cell of `'a` steps would keep callers from
    /// shortening `'a`; `path` alone hands them out, as `'a` again.
    paths: OnceLock<Vec<AzaJsonSourcePath<'static>>>,
}

impl<'a> Found<'a> {
    pub(crate) fn new(
        input: &'a [u8],
        docs: Vec<Doc>,
        hits: Vec<Hit>,
        place: Place,
        reads: Reads,
    ) -> Self {
        Self {
            input,
            docs: docs.into_iter().map(DocHandle::new).collect(),
            hits,
            place,
            reads,
            paths: OnceLock::new(),
        }
    }

    /// The matches in a document whose text need not stand anywhere else.
    pub(crate) fn inside(doc: DocHandle, place: Place, hits: Vec<Hit>, reads: Reads) -> Self {
        Self {
            input: &[],
            docs: Vec::from([doc]),
            hits,
            place,
            reads,
            paths: OnceLock::new(),
        }
    }

    /// The values the matches stand in, where they are several of one document.
    pub(crate) fn each(&self) -> &[Within] {
        match &self.place {
            Place::Each(within) => within,
            _ => &[],
        }
    }

    /// The document of matches that all stand in one.
    pub(crate) fn one(&self) -> &Doc {
        &self.docs[0]
    }

    pub(crate) fn hits(&self) -> &[Hit] {
        &self.hits
    }

    pub(crate) fn value(&self, hit: &Hit) -> AzaJson<'_> {
        crate::document::view::yy_value(&self.docs[hit.doc], hit.at, self.reads)
    }

    /// The match as a document of its own, which shares this one's memory.
    pub(crate) fn document(&self, hit: &Hit) -> AzaJsonDocument<'a> {
        AzaJsonDocument::yy_shared(self.docs[hit.doc].clone(), hit.at, self.reads)
    }

    /// Match `at`'s keys and indexes from the root down.
    pub(crate) fn path(&self, at: usize) -> &[Step<'a>] {
        let named;
        let paths = match &self.place {
            Place::Named(path) => return path,
            place => {
                named = self.paths.get_or_init(|| {
                    let paths = match place {
                        Place::Keys(read) => self.paths_around(read, true),
                        Place::Values(read) => self.paths_around(read, false),
                        Place::Under(root) => self.paths_in_one(*root, &self.hits),
                        Place::Each(within) => {
                            let ends = within.iter().skip(1).map(|next| next.hits);
                            let ends = ends.chain([self.hits.len()]);
                            let paths = within.iter().zip(ends).map(|(value, end)| {
                                self.paths_in_one(value.value, &self.hits[value.hits..end])
                            });
                            paths.flatten().collect()
                        }
                        Place::Named(_) => Vec::new(),
                    };
                    // SAFETY: only the lifetime changes. The steps borrow `input` alone and leave
                    // only through this method, typed `'a` again.
                    unsafe {
                        core::mem::transmute::<
                            Vec<AzaJsonSourcePath<'a>>,
                            Vec<AzaJsonSourcePath<'static>>,
                        >(paths)
                    }
                });
                named
            }
        };
        &paths[at]
    }

    /// Where a match stands in the input, when its document is the whole input: a number, or a
    /// string written without escapes. The document does not know where any other value ends.
    pub(crate) fn span(&self, hit: &Hit) -> Option<(usize, usize)> {
        let doc = &self.docs[hit.doc];
        let val = doc.vals[hit.at].as_text();
        let start = val.payload as usize;
        match val.kind() {
            Kind::Number => Some((start, start + val.len())),
            Kind::Str => {
                let (body, end) = (doc.bytes(hit.at), start + doc.bytes(hit.at).len());
                (self.input.get(start..end) == Some(body) && self.input.get(end) == Some(&b'"'))
                    .then_some((start - 1, end + 1))
            }
            _ => None,
        }
    }

    fn paths_in_one(&self, root: usize, hits: &[Hit]) -> Vec<AzaJsonSourcePath<'a>> {
        let doc = &self.docs[0];
        // Text before the first escape stands where it does in the input, so most keys borrow it.
        doc.paths_under(root, hits.iter().map(|hit| hit.at), |key| {
            let (start, name) = (doc.vals[key].payload as usize, doc.bytes(key));
            let same = self
                .input
                .get(start..start + name.len())
                .filter(|&source| source == name && !name.is_empty());
            match same.and_then(partial_json_repair_kernels::utf8_text) {
                Some(source) => AzaJsonString::Text(Cow::Borrowed(source)),
                _ => doc.owned_string(key),
            }
        })
    }

    /// The input around the found values tells where their keys stand, and each value's document
    /// what is inside it: no byte of a value is read again. `keyed`: each starts with its key.
    fn paths_around(&self, alone: &[Alone], keyed: bool) -> Vec<AzaJsonSourcePath<'a>> {
        let mut paths = Vec::with_capacity(self.hits.len());
        let mut around = Around::default();
        let mut read = 0;
        for (nth, value) in alone.iter().enumerate() {
            around.read(self.input, read..value.start);
            read = value.end;
            let last = alone.get(nth + 1).map_or(self.hits.len(), |next| next.hits);
            let hits = &self.hits[value.hits..last];
            let Some(first) = hits.first() else {
                continue;
            };
            let mut prefix = around.path(self.input);
            if keyed {
                // The key stands behind the last one the container was read to.
                prefix.pop();
                prefix.push(Step::Key(key_at(self.input, value.start)));
            }
            let doc = &self.docs[first.doc];
            let inside = doc.paths_under(value.value, hits.iter().map(|hit| hit.at), |key| {
                doc.owned_string(key)
            });
            paths.extend(inside.into_iter().map(|path| {
                let mut whole = prefix.clone();
                whole.extend(path);
                whole
            }));
        }
        paths
    }
}

/// The containers open at a place in the input.
#[derive(Default)]
struct Around {
    open: Vec<Open>,
    /// The opening quote of the last string.
    string: usize,
}

enum Open {
    /// The object's current key, by its opening quote.
    Object(usize),
    /// The array's current item.
    Array(usize),
}

impl Around {
    /// Reads on over `range`, which starts outside every string.
    fn read(&mut self, input: &[u8], range: core::ops::Range<usize>) {
        let mut carry = Carry::default();
        let (blocks, tail) = input[range.clone()].as_chunks::<64>();
        let mut at = range.start;
        for block in blocks {
            self.block(input, carry.block(block), at);
            at += 64;
        }
        if let Some(block) = carry.finish(tail) {
            self.block(input, block, at);
        }
    }

    fn block(&mut self, input: &[u8], block: Block, base: usize) {
        let mut marks = block.structural | (block.quotes & block.inside);
        while marks != 0 {
            let at = base + marks.trailing_zeros() as usize;
            marks &= marks - 1;
            match (input[at], self.open.last_mut()) {
                (b'{', _) => self.open.push(Open::Object(at)),
                (b'[', _) => self.open.push(Open::Array(0)),
                (b'}' | b']', _) => {
                    self.open.pop();
                }
                (b':', Some(Open::Object(key))) => *key = self.string,
                (b',', Some(Open::Array(item))) => *item += 1,
                (b'"', _) => self.string = at,
                _ => {}
            }
        }
    }

    /// The path to what stands here.
    fn path<'a>(&self, input: &'a [u8]) -> AzaJsonSourcePath<'a> {
        self.open
            .iter()
            .map(|open| match *open {
                Open::Object(key) => Step::Key(key_at(input, key)),
                Open::Array(item) => Step::Index(item),
            })
            .collect()
    }
}

/// The key whose opening quote stands at `open`, borrowed when it is spelled without escapes.
fn key_at(input: &[u8], open: usize) -> AzaJsonString<'_> {
    let body = open + 1;
    let close = closing_quote(input, body).unwrap_or(input.len());
    let raw = input.get(body..close).unwrap_or_default();
    let Some(escape) = raw.iter().position(|&byte| byte == b'\\') else {
        return AzaJsonString::Text(partial_json_repair_kernels::utf8_lossy(raw));
    };
    let source = partial_json_repair_kernels::utf8_lossy(&input[body..input.len().min(close + 1)]);
    let mut name = String::from(&source[..escape]);
    if crate::escapes::decode_rest(&source, &mut name, escape).is_ok() {
        return AzaJsonString::Text(Cow::Owned(name));
    }
    // What a damaged escape spells is recovery's to say.
    let member = alloc::format!("{{\"{}\":0}}", &source[..source.len().min(raw.len())]);
    let read = crate::AzaJsonParser::default().parse(member.as_str());
    let read = read.ok().and_then(|read| match read.value.root() {
        AzaJson::Object(object) => object.members().next().map(|(key, _)| key.into_owned()),
        _ => None,
    });
    read.unwrap_or(AzaJsonString::Text(Cow::Owned(name)))
}

#[cfg(test)]
mod tests {
    use alloc::format;
    use alloc::string::String;
    use alloc::vec;
    use alloc::vec::Vec;

    use crate::{
        AzaJsonKeyPattern, AzaJsonParser, AzaJsonPathSegment as Seg, AzaJsonValueTest, canonical_of,
    };

    fn key(name: &'static str) -> Seg<'static> {
        Seg::Key(name.into())
    }

    /// Every item `parse_many` delivers, as text a difference can be read from.
    fn items(selected: &crate::AzaJsonSelectedParser, input: &str) -> Vec<String> {
        selected
            .parse_many(input.as_bytes())
            .map(|item| match item {
                Ok(found) => format!("{found:?} {}", canonical_of(&found.value.value)),
                Err(failed) => format!("failed {failed:?}"),
            })
            .collect()
    }

    #[test]
    fn selections_preserve_refusals_even_without_a_hit() {
        for path in [Seg::AnyDepth, Seg::Any] {
            let parser = AzaJsonParser::strict()
                .select(vec![vec![path, key("n")]])
                .unwrap();
            for selected in [parser.clone(), parser.occurrences()] {
                for input in [
                    "[{\"n\":\"a\tb\"}]",
                    "[{'other':0}]",
                    "[{\"n\":1,'other':0}]",
                ] {
                    let mut stepped = selected.parse_many(input);
                    let mut expected = Vec::new();
                    loop {
                        match stepped.step(core::num::NonZeroUsize::MAX) {
                            core::task::Poll::Ready(Some(item)) => expected.push(item),
                            core::task::Poll::Ready(None) => break,
                            core::task::Poll::Pending => {}
                        }
                    }
                    assert!(expected.last().is_some_and(Result::is_err), "{expected:?}");
                    let got: Vec<_> = selected.parse_many(input.as_bytes()).collect();
                    assert_eq!(format!("{got:?}"), format!("{expected:?}"), "{input:?}");
                }
            }
        }
    }

    /// With `locations` the document walk serves a query only when every hit's span is read from the input
    /// (`Found::span`): numbers, strings and escaped strings must report the spans recovery
    /// reports, and container hits must fall back to it.
    #[test]
    fn document_walk_spans_match_recovery() {
        let inputs = [
            r#"[{"meta":{"n":1}},{"meta":{"n":-2.5e3}}]"#,
            r#"[{"meta":{"n":"ab"}},{"meta":{"n":"a\"bé"}}]"#,
            r#"[{"meta":{"n":[1]}},{"meta":{"n":{"x":true}}}]"#,
            r#"  [{"meta":{"n":null}},{"meta":{"n":false}}]  "#,
        ];
        let selected = AzaJsonParser {
            locations: true,
            ..AzaJsonParser::default()
        }
        .select(vec![vec![Seg::Any, key("meta"), key("n")]])
        .expect("selector");
        for input in inputs {
            let got = items(&selected, input);
            crate::parse::DOCUMENT_WALK_OFF.with(|off| off.set(true));
            let want = items(&selected, input);
            crate::parse::DOCUMENT_WALK_OFF.with(|off| off.set(false));
            assert_eq!(got, want, "{input}");
        }
    }

    /// The document walk's matches share one path buffer per query (`Found`), and that keeps the
    /// match path at 24 bytes: growing it taxed every view and stream row.
    /// Each match still reads its own path, detaches it whole (`into_owned`, `into_vec`), and the
    /// route really ran (`WALKED_READS`), so the paths compared came from the arena.
    #[test]
    fn document_walk_matches_share_one_path_buffer_and_read_their_own_paths() {
        assert_eq!(core::mem::size_of::<crate::AzaJsonMatchPath<'static>>(), 24);
        let selected = AzaJsonParser::default()
            .select(vec![vec![Seg::Any, key("meta"), key("n")]])
            .expect("selector");
        let input = r#"[{"meta":{"n":1}},{"x":0},{"meta":{"n":2}},{"meta":{"n":3}}]"#;
        let before = crate::parse::WALKED_READS.with(core::cell::Cell::get);
        let found: Vec<_> = selected
            .parse_many(input.as_bytes())
            .map(|item| item.expect("clean input").value)
            .collect();
        assert!(
            crate::parse::WALKED_READS.with(core::cell::Cell::get) > before,
            "the document walk ran"
        );
        let want = |at: usize| {
            vec![
                crate::AzaJsonPathStep::Index(at),
                crate::AzaJsonPathStep::Key("meta".into()),
                crate::AzaJsonPathStep::Key("n".into()),
            ]
        };
        let paths: Vec<_> = found.iter().map(|hit| hit.path.to_vec()).collect();
        assert_eq!(paths, [want(0), want(2), want(3)]);
        for (hit, at) in found.into_iter().zip([0, 2, 3]) {
            assert_eq!(hit.path.clone().into_owned(), want(at));
            assert_eq!(hit.path.into_vec(), want(at));
        }
    }

    /// A hit's path keys borrow the caller's text (`Found::path`): an unescaped key is never copied.
    /// Equality tests cannot see this (a borrowed and an owned key compare equal), so it is asserted
    /// on the `Cow` itself.
    #[test]
    fn hit_keys_borrow_the_input() {
        let selected = AzaJsonParser::default()
            .select(vec![vec![Seg::Any, key("meta"), key("n")]])
            .expect("selector");
        let input = r#"[{"meta":{"n":1}},{"m\u0065ta":{"n":2}}]"#;
        let keys: Vec<bool> = selected
            .parse_many(input.as_bytes())
            .map(|item| {
                let found = item.expect("clean input");
                matches!(
                    &found.value.path[1],
                    crate::report::AzaJsonPathStep::Key(crate::value::AzaJsonString::Text(
                        alloc::borrow::Cow::Borrowed(_)
                    ))
                )
            })
            .collect();
        // The unescaped `meta` borrows; the escaped one was decoded, so it is owned.
        assert_eq!(keys, [true, false]);

        // A key under arrays alone still borrows: its address comes from the parse, not
        // from a child that happens to reach it.
        let deep = AzaJsonParser::default()
            .select(vec![vec![
                Seg::Any,
                Seg::Any,
                Seg::Any,
                key("meta"),
                key("n"),
            ]])
            .expect("selector");
        let found = deep
            .parse_many(br#"[[[{"meta":{"n":3}}]]]"#.as_slice())
            .next()
            .expect("one hit")
            .expect("clean input");
        assert!(matches!(
            &found.value.path[3],
            crate::report::AzaJsonPathStep::Key(crate::value::AzaJsonString::Text(
                alloc::borrow::Cow::Borrowed("meta")
            ))
        ));
    }

    /// The document walk gives `parse_many` the items the other routes give (HLD P3), and
    /// ran where it should: repeats under Keep (a fixed key reads the last, `*` and
    /// patterns every one), a wide object past the narrow-scan bound, integers a double cannot hold
    /// and an underflowing number (kept exact from their text, `use_rawnumber`), nesting, value tests, and input the
    /// walk refuses (damage, two roots), which must fall back.
    #[test]
    fn document_walk_gives_the_items_of_the_other_routes() {
        let wide: String = {
            let members: Vec<String> = (0..40).map(|n| format!("\"k{}\":{n}", n % 30)).collect();
            format!("[{{{}}}]", members.join(","))
        };
        let inputs: Vec<(String, bool)> = vec![
            (r#"[{"meta":{"n":{"n":1},"z":2},"n":3}]"#.into(), true),
            (
                r#"[{"meta":{"n":1}},{"meta":{"n":[2,{"a":3}]}}]"#.into(),
                true,
            ),
            (
                r#"[{"meta":{"n":1},"meta":{"n":2}},{"meta":{"n":[3]}}]"#.into(),
                true,
            ),
            (
                r#"[{"name":"ab","n":1},{"name":"zz","nn":2},{"name":5}]"#.into(),
                true,
            ),
            (
                r#"[{"n":123456789012345678901234},{"n":18446744073709551615}]"#.into(),
                true,
            ),
            (r#"[{"n":1e-400}]"#.into(), true),
            (
                r#"[{"n":-0},{"n":9007199254740993},{"n":-9223372036854775808}]"#.into(),
                true,
            ),
            (r#"[{"é":{"n":"ü"}},{},[]]"#.into(), true),
            // An escaped key is unescaped in place in the input copy, so the same offset in the
            // input holds its escape text: its path step stays owned (`Found::path`) and must still
            // read as the other routes spell it.
            (r#"[{"m\u0065ta":{"n":1}},{"meta":{"n":2}}]"#.into(), true),
            (wide, true),
            // A dangerous key: a policy other than Keep must fall back to our reader.
            (
                r#"[{"__proto__":{"n":1}},{"meta":{"n":2},"constructor":3}]"#.into(),
                true,
            ),
            (r#"[{"meta":{"n":1}}, {"meta":"#.into(), false),
            (r#"[{"meta":{"n":1}}] [2]"#.into(), false),
        ];
        // Each selection with whether the document walk serves it: only selections that fan out (`*` or a
        // key pattern, no `..`); fixed paths and `..key` keep the readers that skip.
        let selections: Vec<(Vec<Vec<Seg<'static>>>, bool)> = vec![
            (vec![vec![Seg::Any, key("meta"), key("n")]], true),
            (vec![vec![Seg::Any, Seg::Any]], true),
            (
                vec![vec![
                    Seg::Any,
                    Seg::KeyPattern(AzaJsonKeyPattern::Prefix("n".into())),
                ]],
                true,
            ),
            (
                vec![vec![
                    Seg::Any,
                    Seg::KeyPattern(AzaJsonKeyPattern::Prefix("k1".into())),
                ]],
                true,
            ),
            (
                vec![vec![
                    Seg::Any,
                    key("name"),
                    Seg::ValueTest(AzaJsonValueTest::Prefix("a".into())),
                ]],
                true,
            ),
            // Two fan-out paths: the automaton walk (`each_query`), never the one-path walk.
            (
                vec![
                    vec![Seg::Any, key("meta"), key("n")],
                    vec![
                        Seg::Any,
                        Seg::KeyPattern(AzaJsonKeyPattern::Prefix("n".into())),
                    ],
                ],
                true,
            ),
            (vec![vec![Seg::Index(1), key("meta"), key("n")]], false),
            (
                vec![
                    vec![Seg::Index(1), key("meta")],
                    vec![Seg::Index(0), key("n")],
                ],
                false,
            ),
            (
                vec![
                    vec![Seg::AnyDepth, key("n")],
                    vec![Seg::Index(0), key("k3")],
                ],
                false,
            ),
            (
                vec![vec![Seg::AnyDepth, key("n")], vec![Seg::Any, key("meta")]],
                false,
            ),
        ];
        use crate::{AzaJsonDangerousKeyPolicy as Policy, AzaJsonDiagnosticsMode as Mode};
        // Each option the gate settles, with whether the document walk may still serve it: a report alone
        // (the clean constant), a dangerous-key policy alone (settled on the tree), and both
        // together, which goes to recovery since it records what the policy did.
        let options: [(Mode, Policy, bool); 6] = [
            (Mode::Off, Policy::Keep, true),
            (Mode::On, Policy::Keep, true),
            (Mode::All, Policy::Keep, true),
            (Mode::Off, Policy::Drop, true),
            (Mode::Off, Policy::Reject, true),
            (Mode::On, Policy::Drop, false),
        ];
        use crate::AzaJsonDuplicateKeys as Repeats;
        for (paths, fans_out) in selections {
            for (diagnostics, policy, option_ports) in options {
                for (occurrences, duplicate_keys) in [false, true]
                    .into_iter()
                    .flat_map(|o| [(o, Repeats::Keep), (o, Repeats::Resolve)])
                {
                    let mut selected = AzaJsonParser {
                        diagnostics,
                        on_dangerous_key: policy,
                        duplicate_keys,
                        ..AzaJsonParser::default()
                    }
                    .select(paths.clone())
                    .expect("selector");
                    if occurrences {
                        selected = selected.occurrences();
                    }
                    for (input, routed) in &inputs {
                        let before = crate::parse::WALKED_READS.with(core::cell::Cell::get);
                        let pathed = crate::parse::PATHED.with(core::cell::Cell::get);
                        let got = items(&selected, input);
                        let ran = crate::parse::WALKED_READS.with(core::cell::Cell::get) > before;
                        // Whether one path was followed step by step, not by the automaton.
                        let direct = crate::parse::PATHED.with(core::cell::Cell::get) > pathed;
                        crate::parse::DOCUMENT_WALK_OFF.with(|off| off.set(true));
                        let want = items(&selected, input);
                        crate::parse::DOCUMENT_WALK_OFF.with(|off| off.set(false));
                        let case = format!(
                            "{input} {paths:?} {diagnostics:?} {policy:?} {duplicate_keys:?} occurrences {occurrences}"
                        );
                        assert_eq!(got, want, "{case}");
                        // A policy that can change one of these keys needs recovery.
                        let dangerous = input.contains("__proto__") && policy != Policy::Keep;
                        // `Resolve` is served only on a tree that repeats no key: the two inputs
                        // naming `meta` twice in one record or `k0`..`k9` twice in the wide one.
                        let repeats = (input.contains(r#""meta":{"n":1},"meta""#)
                            || input.starts_with("[{\"k0\""))
                            && duplicate_keys == Repeats::Resolve;
                        assert_eq!(
                            ran,
                            *routed
                                && (fans_out || occurrences)
                                && option_ports
                                && !dangerous
                                && !repeats,
                            "route reached for {case}"
                        );
                        assert_eq!(
                            direct,
                            ran && !occurrences && paths.len() == 1,
                            "walk taken for {case}"
                        );
                    }
                }
            }
        }
    }
}
