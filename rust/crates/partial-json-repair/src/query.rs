//! `AzaJsonSelectedParser::query`: every match of a selection, read in place.
//!
//! On input that needs no repair, under options these routes answer, a match is a value of the
//! document it was read into and its path is built only when read: no document, record or outcome
//! per match. Damaged input and other options take the recovering `parse_many`, whose items keep
//! every recovery and report.

use alloc::vec::Vec;

use crate::yy::found::{Alone, Found, Hit, Place};

/// What [`crate::AzaJsonSelectedParser::query`] found.
pub enum AzaJsonQueried<'a, 'p> {
    /// The matches, in document order.
    Tree(AzaJsonTreeHits<'a>),
    /// Damage, or an option only the recovering read serves.
    Recovered(crate::AzaJsonSelectedManyOperation<'a, 'p>),
}

/// The matches of one selection in one input.
pub struct AzaJsonTreeHits<'a>(Found<'a>);

impl<'a> AzaJsonTreeHits<'a> {
    /// How many matches.
    #[must_use]
    pub fn len(&self) -> usize {
        self.0.hits().len()
    }

    /// Whether nothing matched.
    #[must_use]
    pub fn is_empty(&self) -> bool {
        self.0.hits().is_empty()
    }

    /// Each match's value, in document order.
    pub fn values(&self) -> impl ExactSizeIterator<Item = crate::AzaJson<'_>> {
        self.0.hits().iter().map(|hit| self.0.value(hit))
    }

    /// Match `at`'s concrete path from the root, built at its first read.
    #[must_use]
    pub fn path(&self, at: usize) -> &[crate::AzaJsonPathStep<'a>] {
        self.0.path(at)
    }

    /// The selectors match `at` satisfied.
    #[must_use]
    pub fn selectors(&self, at: usize) -> &crate::AzaJsonSelectorIds {
        &self.0.hits()[at].selectors
    }
}

impl crate::AzaJsonSelectedParser {
    /// Every match of this selection in `input`, reading the whole input once.
    ///
    /// Built once per selection and called per input. What needs no repair is answered from the
    /// values as they were read; anything else goes to [`Self::parse_many`].
    #[must_use]
    pub fn query<'a, 'p>(&'p self, input: &'a [u8]) -> AzaJsonQueried<'a, 'p> {
        // Those that skip what no match needs come first: none reads the whole input.
        match self
            .searched(input)
            .or_else(|| self.named(input))
            .or_else(|| self.led_to(input, false))
            // query returns document order. Occurrence iteration closes children first.
            .or_else(|| {
                if self.occurrences {
                    None
                } else {
                    self.found(input, false)
                }
            }) {
            Some(found) => AzaJsonQueried::Tree(AzaJsonTreeHits(found)),
            None => AzaJsonQueried::Recovered(self.parse_many(input)),
        }
    }

    /// Hands each match of this selection in `input` to `each`, in document order: what
    /// [`Self::query`] finds, without collecting it first. `None` when every match went to `each`;
    /// the recovering read (as [`Self::query`]'s `Recovered`) for damage or an option only it
    /// serves, in which case `each` was never called.
    ///
    /// Why a callback: collecting matches into a list for a second loop (an allocation, a push per
    /// match, the caller's loop) was all that a fanning selection cost above a hand-written walk.
    pub fn for_each_match<'a, 'p>(
        &'p self,
        input: &'a [u8],
        mut each: impl FnMut(crate::AzaJson<'_>),
    ) -> Option<crate::AzaJsonSelectedManyOperation<'a, 'p>> {
        let reads = crate::stored::Reads::of(&self.parser);
        // The callback gets the value alone. [`Self::query`] also keeps the path, the document and a
        // list for its caller, which cost several times what finding one value does.
        if let Some(doc) = self.value_named(input).map(crate::yy::SharedDoc::from) {
            each(crate::document::view::yy_each(
                &doc,
                crate::yy::Doc::ROOT,
                reads,
            ));
            return None;
        }
        if let Some(labels) = self.searchable(input)
            && crate::yy::search::search_each(input, labels, &self.parser, &mut |doc, at| {
                each(crate::document::view::yy_each(doc, at, reads));
            })
            .is_some()
        {
            return None;
        }
        if self
            .below_keys(input, false, false, &mut |holds, _, hits| {
                for &at in hits {
                    each(crate::document::view::yy_each(holds.doc(), at, reads));
                }
            })
            .is_some()
        {
            return None;
        }
        // yyjson's own query pipeline (`yy_fan::frontier`): a parse, then one list of node ids per
        // path step. It answers test-free, pattern-free paths holding an inner `..`. A pure `..key`
        // keeps the byte search inside `query` (it reads only the label); a path with no `..` keeps
        // its route below: with no wildcard the point read in `query` stops at its target
        // (`path-index:ladder/65536` read 75x more here, which parses everything first), and a
        // wildcard path read 1-13% fewer instructions on `each_hit` (`rs-walmart-names`,
        // `path-each:ladder/1024`, `rs-google-steps`, `rs-bestbuy-video`; ca6d7ca8 against its
        // parent). Under `occurrences` or a stop, the hit order and paths it lacks go below.
        if !self.occurrences
            && !self.selection.stop_when_matched
            && self.selection.any_depth().is_none()
            && let Some(path) = self.selection.single_walk_path()
            && !matches!(path.last(), Some(crate::AzaJsonPathSegment::AnyDepth))
            && path
                .iter()
                .any(|s| matches!(s, crate::AzaJsonPathSegment::AnyDepth))
            && let Some(doc) = self.yy_doc(input).map(crate::yy::SharedDoc::from)
            && crate::yy_fan::frontier(&doc, crate::yy::Doc::ROOT, path, &mut |at| {
                each(crate::document::view::yy_each(&doc, at, reads));
            })
            .is_some()
        {
            return None;
        }
        if let Some((read, path)) = self.read_on_path(input, false, false) {
            let mut each = |at| each(crate::document::view::yy_each(&read.doc, at, reads));
            if path.is_empty() && self.selection.single_test().is_none() {
                read.values().for_each(each);
                return None;
            }
            for value in read.values() {
                // Only a guard could decline, and this walk has none.
                let _ = self.each_inside(&read.doc, value, path, reads, &mut each);
            }
            return None;
        }
        let read = self.yy_root(input);
        if let Some((doc, path, guard)) =
            read.map(|(doc, path, guard)| (crate::yy::SharedDoc::from(doc), path, guard))
            && crate::yy_fan::each_hit(
                &doc,
                path,
                self.selection.single_test(),
                reads,
                guard,
                &mut |at| {
                    each(crate::document::view::yy_each(&doc, at, reads));
                },
            )
            .is_some()
        {
            return None;
        }
        // Every other selection the automaton answers, descendant segments included.
        // A `..key` selection keeps the byte search (`searched`, inside `query`): it skips
        // everything but the label and read `rs-citm-seat` 6.3x and `rs-twitter-any-count` 8.8x
        // cheaper than this walk.
        if self.selection.single_fan_path().is_none()
            && self.selection.any_depth().is_none()
            && !self.selection.stop_when_matched
            && let Some(bits) = self.selection.bits()
            && let Some(doc) = self.yy_doc(input).map(crate::yy::SharedDoc::from)
        {
            let hits = crate::yy_fan::each_query(
                &doc,
                crate::yy::Doc::ROOT,
                &self.selection,
                &**bits,
                self.occurrences,
                reads,
                |at, _| at,
            );
            for at in hits {
                each(crate::document::view::yy_each(&doc, at, reads));
            }
            return None;
        }
        match self.query(input) {
            AzaJsonQueried::Tree(hits) => {
                hits.values().for_each(each);
                None
            }
            AzaJsonQueried::Recovered(read) => Some(read),
        }
    }

    /// The value at one fixed key/index path, read by the lazy `get` under options it answers (the
    /// gate of [`crate::AzaJsonSelectedParser::get`]): it skips every value off the path, and only
    /// the match is parsed.
    fn value_named(&self, input: &[u8]) -> Option<crate::yy::Doc> {
        let path = self.selection.single_plain_path()?;
        let raw = crate::get::lookup(self, input, path)?;
        crate::yy::parse_text(raw, self.parser.max_depth.get())
    }

    /// [`Self::value_named`] with the path it stands at.
    fn named<'a>(&self, input: &'a [u8]) -> Option<Found<'a>> {
        let doc = self.value_named(input)?;
        // The selector already owns the decoded key and index steps.
        let path = self.selection.concrete_path(&[0])?;
        let hit = Hit {
            doc: 0,
            at: crate::yy::Doc::ROOT,
            selectors: only_selector(),
        };
        Some(Found::new(
            input,
            Vec::from([doc]),
            Vec::from([hit]),
            Place::Named(path),
            crate::stored::Reads::of(&self.parser),
        ))
    }

    /// The values a path that fans out leads to, read without those beside it, and the path's
    /// steps inside them. `None`: an option or damage asks for the whole document, or the path
    /// names all of it. `placed`: the caller asks where they stand and for a number's text.
    fn read_on_path<'s>(
        &'s self,
        input: &[u8],
        utf8: bool,
        placed: bool,
    ) -> Option<(
        crate::yy::at_path::OnPath,
        &'s [crate::AzaJsonPathSegment<'s>],
    )> {
        if !self.selection.fans_out()
            || !self.document_walk_keeps_options(input.len())
            || input.len() > self.raw_limit?.get()
        {
            return None;
        }
        let path = self.selection.single_fan_path()?;
        // Trailing `*` steps leave nothing out, so the value above them is read as one.
        let kept = path
            .iter()
            .rposition(|step| !matches!(step, crate::AzaJsonPathSegment::Any))?;
        let (to, inside) = path.split_at(kept + 1);
        let depth = self.parser.max_depth.get();
        Some((
            crate::yy::at_path::values_on_path(input, utf8, to, depth, placed)?,
            inside,
        ))
    }

    /// Follows a path `..key` with more steps behind it: `found` gets each value that was read below a
    /// key, where it stands and the matches in it, in the order of the input. `keeps`: all of them
    /// stay in the document that is returned. `None`, before the first: another reader has to answer.
    fn below_keys(
        &self,
        input: &[u8],
        utf8: bool,
        keeps: bool,
        found: &mut impl FnMut(crate::yy::search::Holds<'_>, crate::yy::at_path::Placed, &[usize]),
    ) -> Option<crate::yy::Doc> {
        use crate::AzaJsonPathSegment as Segment;
        use crate::yy::search::{Below, Holds, search_below};
        let path = self.selection.single_walk_path()?;
        let [Segment::AnyDepth, Segment::Key(label), steps @ ..] = path else {
            return None;
        };
        if steps.is_empty()
            || steps.iter().any(|step| matches!(step, Segment::AnyDepth))
            || self.selection.stop_when_matched
            || self.occurrences
            || input.len() > self.raw_limit?.get()
        {
            return None;
        }
        let kept = steps
            .iter()
            .rposition(|step| !matches!(step, Segment::Any))
            .map_or(0, |last| last + 1);
        let (to, inside) = steps.split_at(kept);
        let mut hits = Vec::new();
        let reads = crate::stored::Reads::of(&self.parser);
        let mut each = |below: Below<'_>| match below.holds {
            Holds::Alone(doc) => {
                let place = below.values[0];
                self.both(&doc, place.2, steps, path, reads, &mut hits);
                if !hits.is_empty() {
                    found(Holds::Alone(doc), place, &hits);
                }
            }
            Holds::Shared(doc) => {
                for &place in below.values {
                    if below.whole {
                        self.both(doc, place.2, steps, path, reads, &mut hits);
                    } else {
                        hits.clear();
                        let hit = &mut |at| hits.push(at);
                        let _ = self.each_inside(doc, place.2, inside, reads, hit);
                    }
                    if !hits.is_empty() {
                        found(Holds::Shared(doc), place, &hits);
                    }
                }
            }
        };
        search_below(
            input,
            label.bytes(),
            to,
            &self.parser,
            utf8,
            keeps,
            &mut each,
        )
    }

    /// The matches in the value of a searched key: those of the `steps` behind the key, and those of
    /// the same key inside it, by the whole `path`.
    fn both(
        &self,
        doc: &crate::yy::Doc,
        value: usize,
        steps: &[crate::AzaJsonPathSegment<'_>],
        path: &[crate::AzaJsonPathSegment<'_>],
        reads: crate::stored::Reads,
        hits: &mut Vec<usize>,
    ) {
        hits.clear();
        let hit = &mut |at| hits.push(at);
        let _ = self.each_inside(doc, value, steps, reads, hit);
        let _ = crate::yy_fan::frontier(doc, value, path, hit);
        // Two lists behind each other, both in order: a sort that merges runs passes them once.
        hits.sort();
    }

    /// [`Self::below_keys`], each match with where it stands.
    fn found_below<'a>(&self, input: &'a [u8], utf8: bool) -> Option<Found<'a>> {
        let (mut hits, mut alone, mut apart) = (Vec::new(), Vec::new(), Vec::new());
        let shared = self.below_keys(
            input,
            utf8,
            true,
            &mut |holds, (start, end, value), found| {
                let doc = match holds {
                    crate::yy::search::Holds::Shared(_) => 0,
                    crate::yy::search::Holds::Alone(doc) => {
                        apart.push(doc);
                        apart.len()
                    }
                };
                alone.push(Alone {
                    start,
                    end,
                    value,
                    hits: hits.len(),
                });
                hits.extend(found.iter().map(|&at| Hit {
                    doc,
                    at,
                    selectors: only_selector(),
                }));
            },
        )?;
        #[cfg(test)]
        crate::parse::PATHED.with(|count| count.set(count.get() + 1));
        let docs = core::iter::once(shared)
            .chain(apart.into_iter().map(Into::into))
            .collect();
        let reads = crate::stored::Reads::of(&self.parser);
        Some(Found::new(input, docs, hits, Place::Values(alone), reads))
    }

    /// Hands `hit` each match in the value at `value`, by the steps left inside it.
    fn each_inside(
        &self,
        doc: &crate::yy::Doc,
        value: usize,
        inside: &[crate::AzaJsonPathSegment<'_>],
        reads: crate::stored::Reads,
        hit: &mut impl FnMut(usize),
    ) -> Option<()> {
        let test = self.selection.single_test();
        crate::yy_fan::walk_hits(
            doc,
            value,
            inside,
            test,
            reads,
            crate::yy_fan::Guard::default(),
            hit,
        )
    }

    /// The matches of a path that names several values, each with where it stands, read without what
    /// stands beside them. `utf8`: the input was a `&str`.
    pub(crate) fn led_to<'a>(&self, input: &'a [u8], utf8: bool) -> Option<Found<'a>> {
        if let Some(found) = self.found_below(input, utf8) {
            return Some(found);
        }
        let (read, inside) = self.read_on_path(input, utf8, true)?;
        #[cfg(test)]
        crate::parse::PATHED.with(|count| count.set(count.get() + 1));
        let reads = crate::stored::Reads::of(&self.parser);
        let mut hits = Vec::with_capacity(read.places.len());
        let mut alone = Vec::with_capacity(read.places.len());
        for &(start, end, value) in &read.places {
            alone.push(Alone {
                start,
                end,
                value,
                hits: hits.len(),
            });
            self.each_inside(&read.doc, value, inside, reads, &mut |at| {
                hits.push(Hit {
                    doc: 0,
                    at,
                    selectors: only_selector(),
                });
            })?;
        }
        Some(Found::new(
            input,
            Vec::from([read.doc.into()]),
            hits,
            Place::Values(alone),
            reads,
        ))
    }

    /// Fan-out matches or source occurrences from a whole document.
    /// `utf8`: the input was a `&str`.
    /// `None` where a key policy would change the answer, since the walk applies none.
    pub(crate) fn found<'a>(&self, input: &'a [u8], utf8: bool) -> Option<Found<'a>> {
        if !self.document_walk_serves(input.len()) {
            return None;
        }
        let bits = self.selection.bits()?;
        let depth = self.parser.max_depth.get();
        let doc = if utf8 {
            crate::yy::parse_known(input, depth, true, false, false, false, &mut None)
        } else {
            crate::yy::parse(input, depth)
        }?;
        if doc.meets_key_policy(&self.parser)
            || (!self.parser.repair_broken && doc.holds_raw_control(input))
        {
            return None;
        }
        let reads = crate::stored::Reads::of(&self.parser);
        let hit = |at, selectors| Hit {
            doc: 0,
            at,
            selectors,
        };
        let hits = match self
            .selection
            .single_fan_path()
            .filter(|_| !self.occurrences)
        {
            Some(path) => {
                #[cfg(test)]
                crate::parse::PATHED.with(|count| count.set(count.get() + 1));
                let mut hits = Vec::new();
                crate::yy_fan::each_hit(
                    &doc,
                    path,
                    self.selection.single_test(),
                    reads,
                    crate::yy_fan::Guard::default(),
                    &mut |at| hits.push(hit(at, only_selector())),
                )?;
                hits
            }
            None => crate::yy_fan::each_query(
                &doc,
                crate::yy::Doc::ROOT,
                &self.selection,
                &**bits,
                self.occurrences,
                reads,
                hit,
            ),
        };
        let place = Place::Under(crate::yy::Doc::ROOT);
        let found = Found::new(input, Vec::from([doc]), hits, place, reads);
        (!self.parser.locations || found.hits().iter().all(|hit| found.span(hit).is_some()))
            .then_some(found)
    }

    /// The yy document for the fan route, with its path: the gate of [`Self::fan_root`], with the
    /// dangerous-key policy settled from the bytes alone (a possible dangerous key declines to
    /// recovery, which applies the policy).
    fn yy_root(
        &self,
        input: &[u8],
    ) -> Option<(
        crate::yy::Doc,
        &[crate::AzaJsonPathSegment<'_>],
        crate::yy_fan::Guard,
    )> {
        let path = self.selection.single_fan_path()?;
        if !self.selection.fans_out() {
            return None;
        }
        // No whole-document repeat or dangerous-key scan: `each_hit` checks only the objects
        // that can change its answer.
        let guard = self.fan_guard(input)?;
        Some((
            crate::yy::parse(input, self.parser.max_depth.get())?,
            path,
            guard,
        ))
    }

    /// The yy document of `input` under options the yy walks answer as the recovering read: the
    /// gate both `yy_fan` walks share.
    fn yy_doc(&self, input: &[u8]) -> Option<crate::yy::Doc> {
        if !self.yy_serves(input) {
            return None;
        }
        let doc = crate::yy::parse(input, self.parser.max_depth.get())?;
        // `Resolve` answers as `Keep` on a document naming no key twice (`Doc::repeats_key`).
        (self.parser.duplicate_keys == crate::AzaJsonDuplicateKeys::Keep || !doc.repeats_key())
            .then_some(doc)
    }

    /// Whether the yy reader answers `input` under these options as the recovering read does.
    fn yy_serves(&self, input: &[u8]) -> bool {
        let p = &self.parser;
        self.document_walk_keeps_options(input.len())
            // `Resolve` is settled on the read document (`yy_doc` declines a repeated key).
            && matches!(
                p.duplicate_keys,
                crate::AzaJsonDuplicateKeys::Keep | crate::AzaJsonDuplicateKeys::Resolve
            )
            && !p.locations
            && !crate::parse::yy_off_for_test()
            && (p.on_dangerous_key == crate::AzaJsonDangerousKeyPolicy::Keep
                || (p.custom_dangerous_keys.is_empty()
                    && crate::options::no_builtin_dangerous_key(input)))
    }

    /// [`Self::yy_serves`] for the fan walk, which settles `Resolve` and `Drop` of the built-in
    /// dangerous keys itself on the objects it reads (`yy_fan::Guard`), so no pass over the input
    /// runs before the read. `Reject` refuses the whole input on a dangerous key anywhere, so its
    /// answer reads every key: that opt-in check keeps its scan (`yy_serves`); a custom set takes
    /// the recovering route.
    fn fan_guard(&self, input: &[u8]) -> Option<crate::yy_fan::Guard> {
        use crate::AzaJsonDangerousKeyPolicy as P;
        let p = &self.parser;
        let drop = p.on_dangerous_key == P::Drop && p.custom_dangerous_keys.is_empty();
        let served = if drop {
            self.document_walk_keeps_options(input.len())
                && matches!(
                    p.duplicate_keys,
                    crate::AzaJsonDuplicateKeys::Keep | crate::AzaJsonDuplicateKeys::Resolve
                )
                && !p.locations
                && !crate::parse::yy_off_for_test()
        } else {
            self.yy_serves(input)
        };
        served.then_some(crate::yy_fan::Guard {
            resolve: p.duplicate_keys == crate::AzaJsonDuplicateKeys::Resolve,
            dangerous: drop,
        })
    }

    /// A `..key` selection, read by the search (`yy/search.rs`) under options whose answer it gives:
    /// no report (a report accounts for every root, which the search does not read), no option that
    /// changes how a key or number reads, no limit the input could reach, and no stop. It finds every
    /// occurrence in the source, so `occurrences` is served too.
    fn searched<'a>(&self, input: &'a [u8]) -> Option<Found<'a>> {
        crate::yy::search::search(input, self.searchable(input)?, &self.parser)
    }

    /// The labels of a `..key` selection the search answers under these options.
    fn searchable(&self, input: &[u8]) -> Option<&crate::selector::AnyDepth> {
        let labels = self.selection.any_depth()?;
        (!self.selection.stop_when_matched && input.len() <= self.raw_limit?.get())
            .then_some(labels)
    }
}

/// The selectors that name a match of the only path.
pub(crate) fn only_selector() -> crate::AzaJsonSelectorIds {
    let mut selectors = crate::AzaJsonSelectorIds::default();
    selectors.push(0);
    selectors
}

#[cfg(test)]
mod tests {
    use super::AzaJsonQueried;
    use crate::{AzaJsonKeyPattern, AzaJsonParser, AzaJsonPathSegment as Segment};

    /// The matches and paths of a route, as text.
    fn told(found: &super::Found<'_>) -> alloc::vec::Vec<alloc::string::String> {
        (0..found.hits().len())
            .map(|at| {
                let value = crate::canonical_of(&found.value(&found.hits()[at]));
                alloc::format!("{:?} {value}", found.path(at))
            })
            .collect()
    }

    /// A path that fans out is followed without the values beside it, and leads to what the whole
    /// document has there: every kind of step, repeated names, what looks like structure inside
    /// strings, and each place moved across the ends of the blocks that are passed at once.
    #[test]
    fn a_path_that_fans_out_leads_to_what_the_document_has_there() {
        use alloc::{format, string::String, vec, vec::Vec};
        let key = |name: &'static str| Segment::Key(name.into());
        let slice = |from, to| Segment::Slice { from, to };
        let prefix =
            |name: &'static str| Segment::KeyPattern(AzaJsonKeyPattern::Prefix(name.into()));
        let inputs = [
            r#"[{"id":1,"tags":["t","u"],"m":{"v":null,"n":3305}},{"m":{"n":[1,{"n":2}]}},7,{"m":3}]"#,
            r#"{"m":[[1,2,3],[4],[],{"n":5}],"mm":{"n":"a\"],b","v":1.5e3},"x":{}}"#,
            r#"{"m":[[9,9]],"\u006d":{"n":12345678901234567890},"m":[[0.1,-0.0,true],[null,"é",1e400]]}"#,
            r#"[[["}]\\",{"n":"\\\""}],[-1,2.5]],[[{"m":1,"m":2},3],["x",4,5,6,7,8,9]]]"#,
            " [ [ 1 , 2 ] , [ 3 , { \"n\" : [ ] } ] ] \n",
        ];
        let paths = [
            vec![Segment::Any, key("m"), key("n")],
            vec![Segment::Any, Segment::Any, Segment::Index(1)],
            vec![Segment::Any, Segment::Index(0)],
            vec![Segment::Any, Segment::Index(6), Segment::Any],
            vec![Segment::Any, Segment::Any, Segment::Index(5)],
            vec![key("m"), Segment::Any, slice(1, Some(3))],
            vec![slice(1, None), Segment::Any],
            vec![slice(1, Some(1)), Segment::Any],
            vec![key("m"), Segment::Any],
            vec![prefix("m"), Segment::Any],
            vec![Segment::Any, prefix("m")],
            vec![prefix("m"), key("n")],
            vec![Segment::Any, slice(0, Some(1)), Segment::Any],
        ];
        let mut led = 0;
        for path in &paths {
            let parser = AzaJsonParser::default()
                .select(vec![path.clone()])
                .expect("selector");
            for input in &inputs {
                for pad in 0..70 {
                    for input in [
                        format!("{}{input}", " ".repeat(pad)),
                        input.replacen(',', &format!(",{}", " ".repeat(pad)), 1),
                        input.replacen("n\"", &format!("n\"{}", "\t".repeat(pad)), 1),
                    ] {
                        let want = parser.found(input.as_bytes(), true).expect("clean input");
                        // Only an escaped name under a pattern is left to the whole document.
                        let Some(got) = parser.led_to(input.as_bytes(), pad % 2 == 0) else {
                            assert!(input.contains("u006d"), "{path:?} of {input}");
                            continue;
                        };
                        led += 1;
                        assert_eq!(told(&got), told(&want), "{path:?} of {input}");
                        let mut each: Vec<String> = Vec::new();
                        let recovered = parser.for_each_match(input.as_bytes(), |value| {
                            each.push(crate::canonical_of(&value));
                        });
                        assert!(recovered.is_none());
                        let values: Vec<_> = (0..want.hits().len())
                            .map(|at| crate::canonical_of(&want.value(&want.hits()[at])))
                            .collect();
                        assert_eq!(each, values, "{path:?} of {input}");
                    }
                }
            }
        }
        assert!(led > 10_000);
    }

    /// A path that goes on behind `..key` leads to what the whole document has there, in its order:
    /// below each such key, inside values of the same key, and in values only recovery can read.
    #[test]
    fn a_path_below_searched_keys_leads_to_what_the_document_has_there() {
        use alloc::{format, vec, vec::Vec};
        let key = |name: &'static str| Segment::Key(name.into());
        let inputs = [
            // The first object opens a shared window. The next contains a
            // nested label, so the outer value must still see the escapes
            // even if the path already decoded the first array item.
            r#"[{"a":[{}]},{"a":[{"text":"x\n\u0041","a":[1]}]}]"#,
            r#"[{"a":[{"s":"\\\"]","a":[2]},3]},{"a":[4]},{"a":[{"s":"["}]}]"#,
            r#"{"a":[{"b":[1,2]},{"b":null}],"c":{"a":{"b":{"d":3}},"b":4},"x":{"a":7}}"#,
            r#"[{"a":{"b":[{"a":{"b":[5,6]}},7],"c":{"a":[{"b":8}]}}},{"a":[[9,"é"]]}]"#,
            r#"{"q":"{\"a\":{\"b\":1}}","a":{"a":{"a":{"b":[1]},"b":2},"b":[3]}}"#,
        ];
        let paths = [
            vec![key("a"), Segment::Index(0)],
            vec![key("a"), key("b")],
            vec![key("a"), Segment::Any],
            vec![key("a"), Segment::Any, key("b")],
            vec![key("a"), key("b"), Segment::Index(1)],
            vec![key("a"), key("b"), Segment::Any],
            vec![key("a"), Segment::Any, Segment::Any],
        ];
        for path in paths {
            let whole: Vec<_> = core::iter::once(Segment::AnyDepth).chain(path).collect();
            let parser = AzaJsonParser::default()
                .select(vec![whole.clone()])
                .expect("selector");
            for input in inputs {
                for pad in [0, 1, 40, 63, 64, 65, 1000] {
                    let input = input.replacen(':', &format!(":{}", " ".repeat(pad)), 2);
                    let input = input.as_bytes();
                    let doc = parser.yy_doc(input).expect("clean input");
                    let mut hits = Vec::new();
                    crate::yy_fan::frontier(&doc, crate::yy::Doc::ROOT, &whole, &mut |at| {
                        hits.push(super::Hit {
                            doc: 0,
                            at,
                            selectors: super::only_selector(),
                        });
                    });
                    let under = super::Place::Under(crate::yy::Doc::ROOT);
                    let reads = crate::stored::Reads::default();
                    let want = told(&super::Found::new(input, vec![doc], hits, under, reads));
                    let got = parser
                        .found_below(input, false)
                        .expect("the search serves it");
                    assert_eq!(told(&got), want, "{whole:?}");
                    let mut each = Vec::new();
                    let declined = parser.for_each_match(input, |value| {
                        each.push(crate::canonical_of(&value));
                    });
                    assert!(declined.is_none());
                    let values: Vec<_> = (0..got.hits().len())
                        .map(|at| crate::canonical_of(&got.value(&got.hits()[at])))
                        .collect();
                    assert_eq!(each, values, "{whole:?}");
                }
            }
        }
        let parser = AzaJsonParser::default()
            .select(vec![vec![Segment::AnyDepth, key("a"), key("b")]])
            .expect("selector");
        let damaged = r#"[{"a":{"b":1}},{"a":{b:2}},{"a":{"b":3]},{"a":"#;
        let got = parser
            .found_below(damaged.as_bytes(), true)
            .expect("settled in place");
        let values: Vec<_> = (0..got.hits().len())
            .map(|at| crate::canonical_of(&got.value(&got.hits()[at])))
            .collect();
        assert_eq!(values, ["1", "2", "3"].map(canonical));

        // A missing comma after a decoded match also abandons the path.
        // Recovery must see the escapes exactly as the caller sent them.
        let damaged = br#"[{"a":{"b":{}}},{"a":{"b":{"s":"x\n\u0041"} "c":2}}]"#;
        let mut each = Vec::new();
        let declined = parser.for_each_match(damaged, |v| each.push(crate::canonical_of(&v)));
        assert!(declined.is_none());
        assert_eq!(each, ["{}", r#"{"s":"x\nA"}"#].map(canonical));
    }

    /// The canonical form of a JSON text.
    fn canonical(json: &str) -> alloc::string::String {
        crate::canonical_of(&crate::parse(json).expect("JSON").value.root())
    }

    /// Text that does not hold together along the path is read whole, and by recovery at last.
    #[test]
    fn a_path_through_broken_text_is_left_to_recovery() {
        let parser = AzaJsonParser::default()
            .select(alloc::vec![alloc::vec![
                Segment::Any,
                Segment::Key("n".into())
            ]])
            .expect("selector");
        for input in [
            r#"[{"n":1},{"n":2}"#,
            r#"[{"n":1},{"n":2]"#,
            r#"[{"n":1},{"n":2}] {"n":3}"#,
            r#"[{"n":1} {"n":2}]"#,
            r#"[{"n":1},{n:2}]"#,
            r#"[{"n":1},{"n":2x}]"#,
            r#"[{"n":1},{"n" 2}]"#,
            r#"[{"n":1},{"a":"b "c", "n":2}]"#,
            r#"[{"n":1},{"n":"2}]"#,
            r#"[{"n":1},{"n":[2}]"#,
            r#"[{"n":1},]"#,
            r#"[{"n":01}]"#,
        ] {
            assert!(parser.led_to(input.as_bytes(), true).is_none(), "{input}");
        }
    }

    /// The yy automaton walk (`yy_fan::each_query`) serves the selections the fan walks decline
    /// (descendant segments, several selectors) and hands out `parse_many`'s values in its order,
    /// repeated keys in narrow and wide objects included (the two `superseded` arms).
    #[test]
    fn yy_query_walk_answers_as_the_copy_automaton() {
        let key = |k: &'static str| Segment::Key(k.into());
        let wide = {
            let mut members: alloc::vec::Vec<alloc::string::String> = (0..20)
                .map(|i| alloc::format!("\"k{i}\":{{\"x\":{i}}}"))
                .collect();
            members.push(r#""k3":{"x":"last"}"#.into());
            alloc::format!("{{{}}}", members.join(","))
        };
        let inputs: [alloc::string::String; 4] = [
            r#"{"a":[{"x":1},{"x":[2,{"x":3}]}],"x":"top","b":{"x":null,"y":true}}"#.into(),
            r#"{"x":1,"a":{"x":2},"x":3,"a":{"x":4}}"#.into(),
            r#"[[0,1],[[2],3],{"0":4}]"#.into(),
            wide,
        ];
        let selections = [
            alloc::vec![alloc::vec![Segment::AnyDepth, Segment::Any]],
            alloc::vec![alloc::vec![Segment::AnyDepth, Segment::Index(0)]],
            alloc::vec![alloc::vec![Segment::AnyDepth, key("a"), Segment::Index(1)]],
            alloc::vec![
                alloc::vec![key("k3"), key("x")],
                alloc::vec![Segment::AnyDepth, key("x")]
            ],
        ];
        for input in &inputs {
            for selection in &selections {
                let parser = AzaJsonParser::default()
                    .select(selection.clone())
                    .expect("selector");
                let want: alloc::vec::Vec<_> = parser
                    .parse_many(input.as_str())
                    .map(|item| {
                        crate::to_string(&item.expect("clean").value.value.root()).expect("writes")
                    })
                    .collect();
                let mut got = alloc::vec::Vec::new();
                let read = parser.for_each_match(input.as_bytes(), |value| {
                    got.push(crate::to_string(&value).expect("writes"));
                });
                assert!(
                    read.is_none(),
                    "served by a tree walk: {input} {selection:?}"
                );
                assert_eq!(got, want, "{input} {selection:?}");
            }
        }
    }

    /// A descendant search must retain even hits under superseded parents.
    #[test]
    fn searched_route_serves_occurrences_as_parse_many_does() {
        let key = |k: &'static str| Segment::Key(k.into());
        for input in [
            r#"{"name":{"name":1,"x":[{"name":"a"}]},"k":2}"#,
            r#"{"a":{"name":1},"a":{"name":2},"name":3,"name":4}"#,
            r#"{"na\u006de":1,"name":2}"#,
            r#"[{"name":[{"name":null}]},"name",{"n":{"name":true}}]"#,
        ] {
            let parser = AzaJsonParser::default()
                .select(alloc::vec![alloc::vec![Segment::AnyDepth, key("name")]])
                .expect("selector")
                .occurrences();
            let items: alloc::vec::Vec<_> = parser
                .parse_many(input)
                .map(|item| item.expect("clean"))
                .collect();
            let AzaJsonQueried::Tree(hits) = parser.query(input.as_bytes()) else {
                panic!("{input}: the search route must serve occurrences");
            };
            // The same values; the order differs where matches nest (document order here, close
            // order on `parse_many`).
            let mut got: alloc::vec::Vec<_> = hits
                .values()
                .map(|value| crate::to_string(&value).expect("writes"))
                .collect();
            let mut want: alloc::vec::Vec<_> = items
                .iter()
                .map(|item| crate::to_string(&item.value.value.root()).expect("writes"))
                .collect();
            got.sort();
            want.sort();
            assert_eq!(got, want, "{input}");
        }
    }

    // A fallback after a callback must never replay a delivered match.
    fn selected_values(
        parser: &crate::AzaJsonSelectedParser,
        input: &[u8],
    ) -> alloc::vec::Vec<alloc::string::String> {
        let mut got = alloc::vec::Vec::new();
        if let Some(items) = parser.for_each_match(input, |value| {
            got.push(crate::to_string(&value).unwrap());
        }) {
            assert!(got.is_empty());
            got.extend(
                items.map(|item| crate::to_string(&item.unwrap().value.value.root()).unwrap()),
            );
        }
        got
    }

    fn lookups(options: AzaJsonParser, name: &'static str) -> [crate::AzaJsonSelectedParser; 2] {
        let key = Segment::Key(name.into());
        [
            alloc::vec![key.clone()],
            alloc::vec![Segment::AnyDepth, key],
        ]
        .map(|path| options.clone().select(alloc::vec![path]).unwrap())
    }

    #[test]
    fn selected_lookups_apply_the_value_test_before_delivery() {
        let input = br#"{"a":"no","b":{"a":"yes"}}"#;
        let key = Segment::Key("a".into());
        let test = Segment::ValueTest(crate::AzaJsonValueTest::Equals("yes".into()));
        let [fixed, descendant] = [
            alloc::vec![key.clone(), test.clone()],
            alloc::vec![Segment::AnyDepth, key, test],
        ]
        .map(|path| AzaJsonParser::default().select(alloc::vec![path]).unwrap());
        assert_eq!(
            [
                selected_values(&fixed, input),
                selected_values(&descendant, input)
            ],
            [
                alloc::vec::Vec::<alloc::string::String>::new(),
                alloc::vec![r#""yes""#.into()]
            ]
        );
        let stopped = fixed.stop_after_matches();
        let crate::AzaJsonGot::Recovered(out) = stopped.get(br#"{"a":"no","a":"yes"}"#) else {
            panic!("a key hit alone cannot decide a value test");
        };
        let hits = out.unwrap().value;
        assert_eq!(hits.len(), 1);
        assert_eq!(crate::to_string(&hits[0].value.root()).unwrap(), r#""yes""#);
    }

    #[test]
    fn selected_lookups_filter_before_delivering() {
        let input = br#"{"a":1} {"a":2,"keep":true}"#;
        let parsers = lookups(
            AzaJsonParser {
                required_keys: alloc::vec!["keep".into()],
                ..Default::default()
            },
            "a",
        );
        assert_eq!(
            parsers.each_ref().map(|p| selected_values(p, input)),
            [["2"], ["2"]]
        );
        let [fixed, _] = parsers;
        let crate::AzaJsonGot::Recovered(result) = fixed.get(input) else {
            panic!("a hit in the rejected root escaped");
        };
        assert_eq!(
            crate::to_string(&result.unwrap().value[0].value.root()).unwrap(),
            "2"
        );
        // The second root qualifies only after the first hit and its repeat.
        let input = br#"{"a":1} {"a":2,"a":3,"keep":true,"tail":4}"#;
        let crate::AzaJsonGot::Recovered(result) = fixed.stop_after_matches().get(input) else {
            panic!("a hit cannot decide a required key");
        };
        let result = result.unwrap();
        assert_eq!(result.value.len(), 1);
        assert_eq!(
            crate::to_string(&result.value[0].value.root()).unwrap(),
            "2"
        );
        let end = result.completion.unwrap().unchecked_from.unwrap();
        assert_eq!(&input[end..], br#","tail":4}"#);
    }

    #[test]
    fn selected_lookups_keep_repeat_occurrences() {
        let input = br#"{"a":1,"a":2}"#;
        let parsers = lookups(AzaJsonParser::default(), "a").map(|p| p.occurrences());
        assert_eq!(
            parsers.each_ref().map(|p| selected_values(p, input)),
            [["1", "2"], ["1", "2"]]
        );
        let crate::AzaJsonGot::Recovered(result) = parsers[0].get(input) else {
            panic!("one lazy hit lost a repeated match");
        };
        assert_eq!(result.unwrap().value.len(), 2);
    }

    #[test]
    fn selected_lookups_decode_keys_before_matching() {
        for p in lookups(AzaJsonParser::default(), "a") {
            let p = p.occurrences();
            // An escaped quote inside a longer key must never start a match,
            // even across a block boundary. Move the real alias across it too.
            for len in [45, 46, 47, 51, 52, 53, 115, 116] {
                let input = alloc::format!(
                    r#"{{"s":"\n{}","\"a":0,"\u0061":1,"a":2}}"#,
                    "x".repeat(len)
                );
                assert_eq!(selected_values(&p, input.as_bytes()), ["1", "2"]);
            }
            for input in [br#"{"\u0061":1,"a":2}"#, br#"{"a":1,"\u0061":2}"#] {
                assert_eq!(selected_values(&p, input), ["1", "2"]);
            }
        }
        for p in lookups(AzaJsonParser::default(), r#"fake"needle"#) {
            assert_eq!(
                selected_values(&p, br#"{"fake\"needle":42,"other":37}"#),
                ["42"]
            );
        }
        #[cfg(feature = "safe-text")]
        for p in lookups(
            AzaJsonParser {
                safe_text: true,
                ..Default::default()
            },
            "ab",
        ) {
            assert_eq!(
                selected_values(&p, br#"{"a\u200bb":"x\u202e"}"#),
                [r#""x""#]
            );
        }
    }

    /// Lone descendant paths hand out the values `parse_many` delivers, in its order: matches inside
    /// matches, keys spelled with escapes, escapes inside values.
    #[test]
    fn a_descendant_path_answers_as_parse_many_does() {
        let key = |k: &'static str| Segment::Key(k.into());
        let paths = [
            alloc::vec![Segment::AnyDepth, key("e"), key("m"), Segment::Index(1)],
            alloc::vec![Segment::AnyDepth, key("m"), Segment::Any],
            alloc::vec![key("s"), Segment::AnyDepth, key("e")],
            alloc::vec![Segment::AnyDepth, Segment::Index(0)],
        ];
        let inputs = [
            r#"{"s":[{"e":{"m":[1,{"x":"aé"},[2]]}},{"e":{"m":[]}},{"t":{"e":{"m":[null,true]}}}]}"#,
            r#"[{"e":{"m":[{"e":{"m":[3,4]}},5]}},"e",{"m":{"k":[1500,"é"]}}]"#,
            "  {\"s\" : { \"e\" : [ 7 , 8 ] , \"q\" : { \"e\" : { } } } }  ",
            r#"[[[0,1],[2]],{"m":[[9]]}]"#,
            r#"{"s":{"e":{"m":["q\"\\",2]}},"t":"\/"}"#,
            r#"{"s":{"\u0065":{"m":[1,2]},"e\ud800":0}}"#,
        ];
        for path in paths {
            let parser = AzaJsonParser::default()
                .select(alloc::vec![path.clone()])
                .expect("selector");
            for input in inputs {
                let want: alloc::vec::Vec<_> = parser
                    .parse_many(input)
                    .map(|item| {
                        crate::to_string(&item.expect("clean").value.value.root()).expect("writes")
                    })
                    .collect();
                let got = selected_values(&parser, input.as_bytes());
                assert_eq!(got, want, "{path:?} on {input}");
            }
        }
    }

    /// A value test on number leaves is served by the yy walk (nothing else serves it, so a
    /// `Some` here means the recovering read ran) and
    /// tests each number's canonical text, as `parse_many` does, never its source spelling.
    #[test]
    fn yy_walk_tests_numbers_as_parse_many_does() {
        use crate::AzaJsonValueTest;
        let key = |k: &'static str| Segment::Key(k.into());
        let input = r#"[{"n":1.50},{"n":1e2},{"n":100},{"n":15},{"n":-1},{"n":12345678901234567890},{"n":"1x"},{"n":0.1}]"#;
        for test in [
            AzaJsonValueTest::Prefix("1".into()),
            AzaJsonValueTest::Equals("1.5".into()),
            AzaJsonValueTest::Equals("100".into()),
            AzaJsonValueTest::Equals("1.50".into()),
            AzaJsonValueTest::Suffix("e2".into()),
            AzaJsonValueTest::Contains(".".into()),
        ] {
            let parser = AzaJsonParser::default()
                .select(alloc::vec![alloc::vec![
                    Segment::Any,
                    key("n"),
                    Segment::ValueTest(test.clone())
                ]])
                .expect("selector");
            let want: alloc::vec::Vec<_> = parser
                .parse_many(input)
                .map(|item| {
                    crate::to_string(&item.expect("clean").value.value.root()).expect("writes")
                })
                .collect();
            let mut got = alloc::vec::Vec::new();
            let read = parser.for_each_match(input.as_bytes(), |value| {
                got.push(crate::to_string(&value).expect("writes"));
            });
            assert!(read.is_none(), "{test:?}: the yy walk must serve it");
            assert_eq!(got, want, "{test:?}");
        }
    }

    /// A key repeated inside one object: every yy walk answers through a fixed key as `Keep`
    /// does, with the LAST member of that name, never the first.
    #[test]
    fn yy_walks_answer_a_repeated_key_with_its_last_member() {
        let key = |k: &'static str| Segment::Key(k.into());
        let input = r#"[{"n":1,"n":2},{"m":0,"n":3,"n":[4]},{"a":{"n":5,"n":6}}]"#;
        for path in [
            alloc::vec![Segment::Any, key("n")],
            alloc::vec![Segment::Index(1), key("n")],
            alloc::vec![Segment::Any, key("a"), key("n")],
        ] {
            let parser = AzaJsonParser::default()
                .select(alloc::vec![path.clone()])
                .expect("selector");
            let want: alloc::vec::Vec<_> = parser
                .parse_many(input)
                .map(|item| {
                    crate::to_string(&item.expect("clean").value.value.root()).expect("writes")
                })
                .collect();
            let mut got = alloc::vec::Vec::new();
            let read = parser.for_each_match(input.as_bytes(), |value| {
                got.push(crate::to_string(&value).expect("writes"));
            });
            assert!(read.is_none(), "{path:?}: a yy walk must serve it");
            assert_eq!(got, want, "{path:?}");
        }
        // The `get` verb's lazy read answers the same member.
        let parser = AzaJsonParser::default()
            .select(alloc::vec![alloc::vec![Segment::Index(1), key("n")]])
            .expect("selector");
        match parser.get(input.as_bytes()) {
            crate::AzaJsonGot::Lazy(hit) => assert_eq!(hit.as_raw_str(), "[4]"),
            crate::AzaJsonGot::Recovered(_) => panic!("the lazy read must serve `[1].n`"),
        }
    }

    /// Under every dangerous-key policy the fan walk answers as `parse_many`, testing only the
    /// keys it reads: a dangerous sibling it never reads leaves the call on the walk.
    #[test]
    fn fan_walk_settles_dangerous_keys_on_the_keys_it_reads() {
        use crate::AzaJsonDangerousKeyPolicy as P;
        let key = |k: &'static str| Segment::Key(k.into());
        let text = |item: Result<_, _>| match item {
            Ok(item) => {
                let item: crate::AzaJsonMatch<'_, crate::AzaJsonDocument<'_>> = item;
                crate::to_string(&item.value.root()).expect("writes")
            }
            Err(_) => "refused".into(),
        };
        let inputs = [
            r#"[{"__proto__":1,"n":2},{"n":3,"m":{"constructor":4}}]"#,
            r#"[{"n":1},{"n":{"a":{"__proto__":0}}}]"#,
        ];
        for policy in [P::Keep, P::Drop, P::Reject] {
            for path in [
                alloc::vec![Segment::Any, key("n")],
                alloc::vec![Segment::Any, Segment::Any],
                alloc::vec![Segment::Any, key("__proto__")],
                alloc::vec![Segment::Any, key("m")],
            ] {
                let parser = AzaJsonParser {
                    on_dangerous_key: policy,
                    ..AzaJsonParser::default()
                }
                .select(alloc::vec![path.clone()])
                .expect("selector");
                for input in inputs {
                    let want: alloc::vec::Vec<_> = parser
                        .parse_many(input)
                        .map(|item| text(item.map(|i| i.value)))
                        .collect();
                    let mut got = alloc::vec::Vec::new();
                    match parser.for_each_match(input.as_bytes(), |value| {
                        got.push(crate::to_string(&value).expect("writes"));
                    }) {
                        None => assert_eq!(got, want, "{policy:?} {path:?} {input}"),
                        Some(read) => {
                            assert!(got.is_empty());
                            let read: alloc::vec::Vec<_> =
                                read.map(|item| text(item.map(|i| i.value))).collect();
                            assert_eq!(read, want, "{policy:?} {path:?} {input}");
                        }
                    }
                }
            }
        }
        // A dangerous sibling the walk never reads keeps the call on the walk.
        let parser = AzaJsonParser {
            on_dangerous_key: P::Drop,
            ..AzaJsonParser::default()
        }
        .select(alloc::vec![alloc::vec![Segment::Any, key("n")]])
        .expect("selector");
        assert!(
            parser
                .for_each_match(inputs[0].as_bytes(), |_| {})
                .is_none()
        );
    }

    #[test]
    fn fanned_route_serves_fan_paths_as_parse_many_does() {
        use crate::AzaJsonValueTest;
        let key = |k: &'static str| Segment::Key(k.into());
        let pattern = || Segment::KeyPattern(AzaJsonKeyPattern::Prefix("k".into()));
        let input = r#"[{"meta":{"n":1},"name":"ac"},{"meta":{"n":[2,"x"]},"k1":"a3","k2":true,"name":null},[{"k":"z"}],"s",{"n\u0061me":"a\u0062","k\u0031":"q"}]"#;
        for (selection, fanned) in [
            (alloc::vec![Segment::Any, key("meta"), key("n")], true),
            (alloc::vec![Segment::Any, key("name")], true),
            (alloc::vec![Segment::Any, pattern()], true),
            (alloc::vec![Segment::Any, Segment::Any], true),
            (
                alloc::vec![Segment::Index(2), Segment::Any, pattern()],
                true,
            ),
            (
                alloc::vec![Segment::Any, key("meta"), key("n"), Segment::Any],
                true,
            ),
            (
                alloc::vec![
                    Segment::Any,
                    pattern(),
                    Segment::ValueTest(AzaJsonValueTest::Prefix("a".into()))
                ],
                true,
            ),
            (
                alloc::vec![
                    Segment::Any,
                    key("name"),
                    Segment::ValueTest(AzaJsonValueTest::Equals("ac".into()))
                ],
                true,
            ),
            (
                alloc::vec![
                    Segment::Any,
                    pattern(),
                    Segment::ValueTest(AzaJsonValueTest::Equals("true".into()))
                ],
                true,
            ),
            (
                alloc::vec![
                    Segment::Any,
                    key("name"),
                    Segment::ValueTest(AzaJsonValueTest::Equals("null".into()))
                ],
                true,
            ),
            // A number under a test: its text is the recovering read's.
            (
                alloc::vec![
                    Segment::Any,
                    key("meta"),
                    key("n"),
                    Segment::ValueTest(AzaJsonValueTest::Prefix("1".into()))
                ],
                false,
            ),
        ] {
            let parser = AzaJsonParser::default()
                .select(alloc::vec![selection])
                .expect("selector");
            let items: alloc::vec::Vec<_> = parser
                .parse_many(input)
                .map(|item| item.expect("clean"))
                .collect();
            match parser.query(input.as_bytes()) {
                AzaJsonQueried::Tree(hits) => {
                    assert_eq!(hits.len(), items.len());
                    for (at, (value, item)) in hits.values().zip(&items).enumerate() {
                        assert_eq!(
                            crate::to_string(&value).expect("writes"),
                            crate::to_string(&item.value.value.root()).expect("writes")
                        );
                        assert_eq!(hits.path(at), &*item.value.path);
                        assert_eq!(hits.selectors(at), &item.value.selectors);
                    }
                }
                AzaJsonQueried::Recovered(_) => assert!(!fanned),
            }
            // `for_each_match` hands out the same values in the same order, or, where the walk
            // declines, the recovering read with nothing handed out first.
            let want: alloc::vec::Vec<_> = items
                .iter()
                .map(|item| crate::to_string(&item.value.value.root()).expect("writes"))
                .collect();
            let mut streamed = alloc::vec::Vec::new();
            match parser.for_each_match(input.as_bytes(), |value| {
                streamed.push(crate::to_string(&value).expect("writes"));
            }) {
                None => assert_eq!(streamed, want),
                Some(read) => {
                    assert!(streamed.is_empty() && !fanned);
                    assert_eq!(read.flatten().count(), want.len());
                }
            }
        }
        // Damage: the walk refuses, so the closure is never called and the recovering read
        // delivers the matches.
        let parser = AzaJsonParser::default()
            .select(alloc::vec![alloc::vec![Segment::Any, key("name")]])
            .expect("selector");
        let mut calls = 0;
        let read = parser.for_each_match(br#"[{"name":"a"},{"name":"b""#, |_| calls += 1);
        assert_eq!(calls, 0);
        assert_eq!(read.expect("recovering read").flatten().count(), 2);
        // A repeated key answers its last member, as `parse_many` does, at the leaf and on the way.
        for (selection, want) in [
            (alloc::vec![Segment::Any, key("name")], r#"["ac"]"#),
            (alloc::vec![Segment::Any, key("meta"), key("n")], "[9]"),
        ] {
            let parser = AzaJsonParser::default()
                .select(alloc::vec![selection])
                .expect("selector");
            let input = r#"[{"name":"ab","name":"ac","meta":{"n":1},"meta":{"n":9}}]"#;
            let AzaJsonQueried::Tree(hits) = parser.query(input.as_bytes()) else {
                panic!("clean input takes the fan route");
            };
            let got: alloc::vec::Vec<_> = hits
                .values()
                .map(|value| crate::to_string(&value).expect("writes"))
                .collect();
            assert_eq!(alloc::format!("[{}]", got.join(",")), want);
        }
    }

    /// Each match's value and path equal the recovering `parse_many` item's, and clean input
    /// takes the tree.
    #[test]
    fn tree_hits_are_what_parse_many_delivers() {
        let key = |k: &'static str| Segment::Key(k.into());
        let input =
            r#"[{"meta":{"n":1},"name":"ab"},{"meta":{"n":[2,"x"]},"k1":3,"k2":4,"name":"b"}]"#;
        for selection in [
            alloc::vec![alloc::vec![Segment::Any, key("meta"), key("n")]],
            alloc::vec![alloc::vec![Segment::Any, key("name")]],
            alloc::vec![alloc::vec![Segment::AnyDepth, key("name")]],
            alloc::vec![alloc::vec![Segment::AnyDepth, key("n")]],
            // A fixed key/index path: the point read.
            alloc::vec![alloc::vec![Segment::Index(1), key("k2")]],
            alloc::vec![alloc::vec![Segment::Index(1), key("meta")]],
            alloc::vec![alloc::vec![
                Segment::Any,
                Segment::KeyPattern(AzaJsonKeyPattern::Prefix("k".into())),
            ]],
        ] {
            let parser = AzaJsonParser::default()
                .select(selection)
                .expect("selector");
            let hits = match parser.query(input.as_bytes()) {
                AzaJsonQueried::Tree(hits) => hits,
                AzaJsonQueried::Recovered(_) => panic!("clean input must take the tree"),
            };
            let items: alloc::vec::Vec<_> = parser
                .parse_many(input)
                .map(|item| item.expect("clean"))
                .collect();
            assert_eq!(hits.len(), items.len());
            for (at, (value, item)) in hits.values().zip(&items).enumerate() {
                assert_eq!(
                    crate::to_string(&value).expect("writes"),
                    crate::to_string(&item.value.value.root()).expect("writes")
                );
                assert_eq!(hits.path(at), &*item.value.path);
            }
        }
        // `..key` search (`yy/search.rs`): what it serves equals `parse_many`, and what it
        // cannot prove declines to it.
        let fixed = [
            (
                r#"{"name":{"name":1,"x":"name"},"a":["name",{"name":[1,{"name":2}]}]}"#,
                true,
            ),
            (r#"{"a\nb":{"name":"v\"q"},"name": 3 }"#, true),
            ("{\"name\":1}\n{\"b\":{\"name\":true}}\n", true),
            (r#"{"x":"\"name\":1","name":null}"#, true),
            (r#"{"x":""name":1","name":null}"#, false),
            (r#"[1,{"k":[{"name":-1500}]}]"#, true),
            // A colon exactly one label-length past byte 0 (`[{"id":`): the multi-label search once
            // took byte 0 as an occurrence and answered the `id` value as a phantom match.
            (r#"[{"id":416052,"name":"a"}]"#, true),
            (r#"{"name":1,"name":2}"#, false),
            // A key spelt with a unicode escape (it spells `n`).
            ("{\"\\u006eame\":1}", true),
            (r#"{'name':1}"#, false),
            (r#"{name:1}"#, false),
            (r#"{"name":1} {"name":2}"#, false),
            (r#"{"name":1"#, false),
            (r#"{"name":tru}"#, false),
        ];
        let mut cases: alloc::vec::Vec<(alloc::string::String, bool)> = fixed
            .iter()
            .map(|&(input, served)| (input.into(), served))
            .collect();
        // Matches, string values and escapes at every offset across 64-byte block edges.
        for pad in 0..140 {
            cases.push((
                alloc::format!(
                    r#"[{}{{"name":"{}","k":[{{"name":{{"a":"b\nc\""}}}}]}}]"#,
                    " ".repeat(pad),
                    "x".repeat(pad % 70)
                ),
                true,
            ));
        }
        for (input, served) in &cases {
            let (input, served) = (input.as_str(), *served);
            let parser = AzaJsonParser::default()
                .select(alloc::vec![alloc::vec![Segment::AnyDepth, key("name")]])
                .expect("selector");
            let items: alloc::vec::Vec<_> = parser.parse_many(input).flatten().collect();
            match parser.query(input.as_bytes()) {
                // A case marked `false` (damage, a repeated key) may be served by the one-label
                // search, which assumes valid JSON off its matches and answers every repeated
                // member: its answer there is the search's own, not `parse_many`'s.
                AzaJsonQueried::Tree(_) if !served => {}
                AzaJsonQueried::Tree(hits) => {
                    assert_eq!(hits.len(), items.len(), "{input}");
                    for (at, (value, item)) in hits.values().zip(&items).enumerate() {
                        // The walk keeps a number's source spelling (`-1500`); compare values.
                        let text = crate::to_string(&value).expect("writes");
                        let reread = crate::parse(text.as_str()).expect("strict JSON").value;
                        assert_eq!(
                            crate::to_string(&reread.root()).expect("writes"),
                            crate::to_string(&item.value.value.root()).expect("writes"),
                            "{input}"
                        );
                        assert_eq!(hits.path(at), &*item.value.path, "{input}");
                    }
                }
                AzaJsonQueried::Recovered(_) => assert!(!served, "{input} must be served"),
            }
        }
        // A JSONL record cut inside a string (`search-rare:damage-jsonl-record`): the search
        // answers it and never hands the whole input to the slower reader. The cut string ends at
        // the next unescaped quote, where `parse_many` ends it at the line break. The search
        // guesses at damage, so only delivery of the cut text is pinned.
        let cut = "{\"a\":{\"content\":\"one\"}}\n{\"message\":{\"content\":\"cut her\n{\"a\":{\"content\":\"two\"}}\n";
        // `..message` (a container holding the raw line break) still declines: the clean loop
        // stops at the cut string.
        {
            let label = "content";
            let parser = AzaJsonParser::default()
                .select(alloc::vec![alloc::vec![Segment::AnyDepth, key(label)]])
                .expect("selector");
            let AzaJsonQueried::Tree(hits) = parser.query(cut.as_bytes()) else {
                panic!("{label}: a cut record must not decline the search");
            };
            let got: alloc::vec::Vec<_> = hits
                .values()
                .map(|value| crate::to_string(&value).expect("writes"))
                .collect();
            assert!(
                got.iter().any(|value| value.starts_with(r#""cut her"#)),
                "{label}: {got:?}"
            );
        }
        let damaged = AzaJsonParser::default()
            .select(alloc::vec![alloc::vec![key("a")]])
            .expect("selector");
        assert!(matches!(
            damaged.query(b"{'a': 1"),
            AzaJsonQueried::Recovered(_)
        ));
    }
}
