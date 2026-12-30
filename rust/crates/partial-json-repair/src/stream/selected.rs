//! Return final matches from one root before requesting work on the next root.

use super::values::{Capture, Drain};
use super::{AzaJsonSelectedStreamItem, SelectedStream};
use crate::outcome::{AzaJsonCompletion, AzaJsonFailed, AzaJsonSuccess, Report};
use crate::parse::{AzaJsonAsChunk, StreamMatches};
use alloc::boxed::Box;

/// Final matches must survive later duplicate members in their root before they can be delivered.
/// Reports are copied only for requested matches; abandoning the drain releases the rest.
pub(super) struct SelectedDrain<'a> {
    roots: Drain<'a>,
    /// Set up by the first pull that may give something.
    cursor: Option<MatchCursor>,
    occurrences: bool,
}

// Both borrowed drains and transport-owned cursors must consume each pending match before
// advancing the root reader; keeping this state separate prevents their delivery rules drifting.
#[derive(Default)]
pub(super) struct MatchCursor {
    pending: StreamMatches,
    report: Report<'static>,
    /// The cut of the root `pending` came from.
    cuts: Option<crate::parse::MatchCuts>,
    /// The completion of the last root delivered whole, which its view keeps after delivery.
    delivered: AzaJsonCompletion,
}

impl<'a> SelectedDrain<'a> {
    pub(super) fn new(roots: Drain<'a>, occurrences: bool) -> Self {
        Self {
            roots,
            cursor: None,
            occurrences,
        }
    }

    /// How the last delivered root ended, for its view.
    pub(super) fn delivered_completion(&self) -> AzaJsonCompletion {
        let cursor = self.cursor.as_ref();
        cursor.map_or_else(AzaJsonCompletion::default, |cursor| {
            cursor.delivered.clone()
        })
    }

    pub(super) fn stream(&self) -> &super::ValueStream {
        self.roots.stream
    }
}

impl Iterator for SelectedDrain<'_> {
    type Item = AzaJsonSelectedStreamItem<'static>;

    #[inline]
    fn next(&mut self) -> Option<Self::Item> {
        if self.roots.gave_nothing() {
            return None;
        }
        self.cursor
            .get_or_insert_default()
            .next(self.occurrences, |capture| self.roots.advance(capture))
    }
}

impl MatchCursor {
    #[cfg(feature = "boundary")]
    pub(super) fn delivered_completion(&self) -> &AzaJsonCompletion {
        &self.delivered
    }

    #[cfg(feature = "boundary")]
    pub(super) fn has_pending(&self) -> bool {
        self.pending.len() != 0
    }

    #[cfg(feature = "boundary")]
    pub(super) fn preserve_pending(&mut self, stopped: &mut crate::AzaJsonCancelled<'static>) {
        if self.has_pending() {
            let mut matches: alloc::vec::Vec<_> = self.pending.by_ref().collect();
            matches.extend(stopped.matches.take().into_iter().flatten());
            stopped.matches = Some(matches);
            if self.cuts.is_some() {
                // A final batch owns the completed root's report after the reader is released.
                // Early occurrences instead retain the live stop's completion and report.
                stopped.completion = Some(self.delivered.clone());
                stopped.diagnostics = self.report.take();
            }
        }
    }

    pub(super) fn next(
        &mut self,
        occurrences: bool,
        mut advance: impl FnMut(Capture<'_>) -> Option<super::AzaJsonStreamItem<'static>>,
    ) -> Option<AzaJsonSelectedStreamItem<'static>> {
        loop {
            if let Some(matched) = self.pending.next() {
                let diagnostics = if self.pending.len() == 0 {
                    self.report.take()
                } else {
                    self.report.clone()
                };
                return Some(Ok(AzaJsonSuccess {
                    completion: Some(
                        self.cuts
                            .as_ref()
                            .map_or_else(AzaJsonCompletion::default, |cuts| cuts.of(&matched.path)),
                    ),
                    more: false,
                    value: matched,
                    span: None,
                    diagnostics,
                }));
            }
            let mut matches = StreamMatches::default();
            self.cuts = None;
            let root = advance(Capture::Matches {
                values: &mut matches,
                cuts: &mut self.cuts,
                report: &mut self.report,
            });
            // A stopped prefix belongs to failure recovery; never consume its verdict as success.
            if occurrences && matches.len() != 0 && root.is_none() {
                self.pending = matches;
                continue;
            }
            match root? {
                Ok(_) => {
                    self.pending = matches;
                    self.delivered = self
                        .cuts
                        .as_ref()
                        .map(|cuts| cuts.root().clone())
                        .unwrap_or_default();
                }
                Err(failed) => {
                    let failure = failed.failure.map_recovered(|_| matches.collect());
                    let failure = match occurrences {
                        true => failure.after_eager_delivery(),
                        false => failure,
                    };
                    return Some(Err(Box::new(AzaJsonFailed {
                        failure,
                        diagnostics: failed.diagnostics,
                    })));
                }
            }
        }
    }
}

impl SelectedStream {
    // A copy of its own costs a token its call, and most tokens end nothing.
    #[inline(always)]
    pub(super) fn feed_drain<C: AzaJsonAsChunk>(&mut self, chunk: C) -> SelectedDrain<'_> {
        // Nearly every token of a reply ends nothing and is only appended, as in a stream that
        // selects nothing.
        let stream = &mut self.stream;
        let rests = match &mut stream.held {
            #[cfg(feature = "select")]
            Some(held) if held.picks_undamaged() => {
                let (input, last) = (chunk.as_input(), chunk.final_slice());
                let pushed = held.push_rested(&stream.parser, input, last);
                Some(pushed == Some(true) || super::held::feed_values(stream, input, last, pushed))
            }
            Some(held) if chunk.final_slice() && !held.takes_text() => held
                .push_open(&stream.parser, chunk.as_input())
                .then(|| !held.has_more()),
            _ => None,
        };
        let roots = match rests {
            Some(idle) => Drain::fed(stream, idle),
            None => Drain::feed(stream, chunk),
        };
        SelectedDrain::new(roots, self.occurrences)
    }

    pub(super) fn end_drain(&mut self) -> SelectedDrain<'_> {
        SelectedDrain::new(Drain::end(&mut self.stream), self.occurrences)
    }

    /// Yield owned final matches as requested, without scanning a later root ahead of demand.
    /// Dropping an unfinished drain closes the stream and releases input and undelivered matches.
    pub fn feed<'a, C: AzaJsonAsChunk + 'a>(
        &'a mut self,
        chunk: C,
    ) -> impl Iterator<Item = AzaJsonSelectedStreamItem<'static>> + 'a {
        self.feed_drain(chunk)
    }

    /// Yield matches from normal tail recovery; completion or abandonment closes the stream.
    pub fn end(&mut self) -> impl Iterator<Item = AzaJsonSelectedStreamItem<'static>> + '_ {
        self.end_drain()
    }
}

#[cfg(all(test, feature = "select"))]
mod tests {
    use crate::value::canonical_of;
    use crate::{AzaJsonDiagnosticsMode, AzaJsonParseFailure, AzaJsonParser, AzaJsonPathSegment};
    use alloc::vec;

    #[cfg(feature = "boundary")]
    #[test]
    fn owned_pulls_keep_every_undelivered_match() {
        let parser = AzaJsonParser {
            diagnostics: AzaJsonDiagnosticsMode::On,
            ..AzaJsonParser::default()
        }
        .select(vec![
            vec![AzaJsonPathSegment::Key("a".into())],
            vec![AzaJsonPathSegment::Key("b".into())],
        ])
        .expect("selectors");
        let mut stream = crate::stream::AzaJsonSelectedStreamOperation::new(parser.stream_parser());
        stream.feed("{a:1,b:2} {a:3} ").expect("idle");
        assert_eq!(
            canonical_of(
                &stream
                    .next()
                    .expect("first")
                    .expect("recovered")
                    .value
                    .value
            ),
            "1"
        );
        assert!(
            stream.feed("{a:4}").is_err(),
            "pending matches still own demand"
        );
        assert!(!stream.end(), "EOF cannot replace pending matches");
        let stopped = stream.stop();
        let matches = stopped.matches.expect("undelivered match");
        let left: vec::Vec<_> = matches.iter().map(|m| canonical_of(&m.value)).collect();
        assert_eq!(left, ["2", "3"]);
        assert!(stopped.completion.expect("completed root").is_complete());
        assert_eq!(
            stopped
                .diagnostics
                .expect("requested report")
                .counts
                .repairs,
            2
        );
        assert!(stream.stop().matches.unwrap_or_default().is_empty());
    }

    #[test]
    fn eager_matches_keep_requested_reports() {
        let parser = AzaJsonParser {
            diagnostics: AzaJsonDiagnosticsMode::On,
            ..AzaJsonParser::default()
        }
        .select(vec![
            vec![AzaJsonPathSegment::Key("a".into())],
            vec![AzaJsonPathSegment::Key("b".into())],
        ])
        .expect("valid selectors");
        let mut stream = parser.stream_parser().occurrences();
        let first = stream
            .feed("{a:1,")
            .collect::<alloc::vec::Vec<_>>()
            .into_iter()
            .next()
            .expect("first match")
            .expect("recovered");
        let report = first.diagnostics.expect("requested early report");
        assert_eq!(report.counts.repairs, 1);
        let second = stream
            .feed("b:2,}\n")
            .collect::<alloc::vec::Vec<_>>()
            .into_iter()
            .next()
            .expect("second match")
            .expect("recovered");
        let report = second.diagnostics.expect("requested continuation report");
        assert_eq!(report.counts.repairs, 2);
        assert_eq!(report.repairs.len(), 1, "earlier details must not repeat");
    }

    #[test]
    fn abandonment_keeps_final_matches_without_scanning_the_next_root() {
        let parser = AzaJsonParser {
            diagnostics: AzaJsonDiagnosticsMode::On,
            ..AzaJsonParser::default()
        }
        .select(vec![vec![AzaJsonPathSegment::Key("a".into())]])
        .expect("valid selector");
        for pulls in [0, 1] {
            let mut stream = parser.stream_parser();
            let mut drain = stream.feed(r#"{"a":1,"a":2} {"a":3}"#);
            let held = (pulls == 1).then(|| drain.next().expect("match").expect("valid"));
            drop(drain);
            assert_eq!(stream.0.stream.delivered, pulls);
            assert!(stream.0.stream.held.is_none(), "the text is released");
            assert!(
                matches!(stream.end().next(), Some(Err(failed)) if failed.failure == AzaJsonParseFailure::StreamClosed)
            );
            if let Some(held) = held {
                assert_eq!(canonical_of(&held.value.value), "2");
                // The same report as whole input, except that a stream position also names its
                // chunk (TypeScript reports `chunk: 0` here too).
                let mut whole = parser
                    .parse(r#"{"a":1,"a":2}"#)
                    .expect("same root")
                    .diagnostics
                    .expect("requested");
                for repair in &mut whole.repairs {
                    repair.at.set_chunk(Some(0));
                }
                assert_eq!(held.diagnostics, Some(whole));
            }
        }
    }

    /// At every split the stream hands over what a whole read finds, spans included: clean values, one
    /// behind another on a line, damage after finished values, a cut, bytes that are not text, and
    /// chunks that end inside a character.
    #[test]
    fn every_split_hands_over_what_the_whole_input_holds() {
        use crate::{AzaJsonInput, outcome::AzaJsonMatch, report::AzaJsonPosition};
        use AzaJsonPathSegment::{Any, AnyDepth, Key};
        use alloc::{format, string::String, vec::Vec};
        fn told(
            found: &AzaJsonMatch<'_, crate::AzaJsonDocument<'_>>,
            offset: impl Fn(&AzaJsonPosition) -> usize,
        ) -> String {
            let span = found.span.as_ref();
            let span = span.map(|span| (offset(&span.start), offset(&span.end)));
            let (value, nth) = (canonical_of(&found.value), found.value_index);
            format!(
                "{value} {:?} {nth} {span:?} {:?}",
                found.path, found.selectors
            )
        }
        let content = || vec![AnyDepth, Key("content".into())];
        let any = || vec![Any, Any];
        let long =
            "é 漢字 😀 and a long string that runs well past one sixty-four byte block of input";
        let clean = format!(
            "{{\"role\": \"user\", \"content\": \"{long}\", \"n\": [1, -2.5e3, true]}}\n{{\"content\": {{\"content\": [null, \"x\\\"y\"]}}}}\n[{{\"content\": 7}}, [\"é\", {{\"q\": 1}}]]"
        );
        let mut inputs: Vec<Vec<u8>> = vec![
            clean.clone().into(),
            clean.replace('\n', " ").into(),
            clean[..clean.len() - 9].into(),
            format!("{clean}\n{{\"content\": tru, \"k\": 1}}\n[1]").into(),
            format!("{clean}\n[[1],, [2]]").into(),
        ];
        // Short records: looked up many at once in a long chunk, and read at their closers in short ones.
        let short = "{\"content\": 1}\n{\"n\": 2}\n\n{\"content\": 3, \"content\": {\"q\": 4}}\n[{\"content\": \"\\n\"}, 5]\n{}\n  {\"q\": 6}\n";
        inputs.push(short.repeat(2).into());
        inputs.push(format!("{short}{{content: 7}}\n{short}[1").into());
        inputs.push([clean.as_bytes(), b"\n[\"x\xff\"]\n[{\"content\": 3}]"].concat());
        for locations in [false, true] {
            let options = || AzaJsonParser {
                locations,
                ..AzaJsonParser::default()
            };
            for parser in [
                options().select(vec![content()]).unwrap(),
                options().select(vec![any()]).unwrap(),
                options().select(vec![content(), any()]).unwrap(),
                // Only the last value names it: those passed over count all the same.
                options()
                    .select(vec![vec![AnyDepth, Key("q".into())]])
                    .unwrap(),
                options().select(vec![content()]).unwrap().occurrences(),
            ] {
                for input in &inputs {
                    let values = options().parse_many(AzaJsonInput::Bytes(input)).count();
                    let whole = parser.parse_many(AzaJsonInput::Bytes(input));
                    let whole: Vec<_> = whole
                        .map(|item| item.map(|found| told(&found.value, |at| at.offset)).ok())
                        .collect();
                    let sizes = [1, 7, 64].map(|size| input.chunks(size).collect::<Vec<_>>());
                    let halves = (0..=input.len()).map(|at| vec![&input[..at], &input[at..]]);
                    for parts in sizes.into_iter().chain(halves) {
                        let mut stream = parser.stream_parser();
                        let (mut starts, mut got, mut at) = (Vec::new(), Vec::new(), 0);
                        for part in &parts {
                            starts.push(at);
                            at += part.len();
                            got.extend(stream.feed(*part));
                        }
                        got.extend(stream.end());
                        let roots = stream.0.stream.delivered;
                        assert_eq!(roots, values, "{} parts, {starts:?}", parts.len());
                        let offset = |at: &AzaJsonPosition| starts[at.chunk().unwrap()] + at.offset;
                        let got: Vec<_> = got
                            .into_iter()
                            .map(|item| item.map(|found| told(&found.value, offset)).ok())
                            .collect();
                        assert_eq!(got, whole, "{} parts, {starts:?}", parts.len());
                    }
                }
            }
        }
    }

    /// Matches told as they end leave with the same feed whether whole lines are read together or each
    /// value alone, as where the settings leave keys out that none of these holds.
    #[test]
    fn lines_read_together_delay_and_reorder_no_match() {
        use crate::AzaJsonDangerousKeyPolicy::{Drop, Keep};
        use AzaJsonPathSegment::{Any, AnyDepth, Index, Key};
        use alloc::{format, string::String, vec::Vec};
        let clean = r#"{"a":1,"b":{"a":[{"a":2},"x"],"c":null}}"#;
        let log = |line: &str| format!("{line}\n").repeat(40);
        let mut texts = vec![
            log(clean),
            log(r#"{"a":"\u00e9 \"q\"","a":{"a":3}}"#),
            log("7") + &log("[]") + &log("[{\"a\":[]}]"),
            format!("{clean}{clean} {clean},{clean}\r\n\r\n{clean}\n{{\n \"a\": 1\n}}\n{clean}"),
            format!("Here it is:\n{clean}\nand\n{clean}\nthat is \"a\"\n{clean}"),
        ];
        for damaged in [
            "{a:1,",
            "{\"a\":[1,2}",
            "{\"a\" 1}",
            "\"a",
            "{\"a\":\"x}",
            "]",
        ] {
            texts.push(log(clean) + damaged + "\n" + &log(clean));
        }
        let long = r#"é \u00e9 it's \"quoted\\\" [x] {y} \n"#.repeat(40);
        let pretty = clean.replace('{', "{\n  ").replace(',', ",\n  ");
        texts.push(log(&pretty));
        texts.push(pretty.replace('\n', "\r\n"));
        texts.push(format!("{{\"a\":\"{long}\",\"b\":[\"{long}\",{clean}]}}"));
        texts.push(format!(
            "{{\"c\":\"{long}\",\"b\":{clean}}}\n{{\"a\":\"raw\n line\"}}"
        ));
        let paths = [
            vec![AnyDepth, Key("a".into())],
            vec![Key("b".into()), Any],
            vec![AnyDepth, Index(0)],
        ];
        for path in paths {
            let [together, alone] = [Keep, Drop].map(|on_dangerous_key| {
                let options = AzaJsonParser {
                    on_dangerous_key,
                    ..AzaJsonParser::default()
                };
                options.select(vec![path.clone()]).unwrap().occurrences()
            });
            for (text, size) in texts
                .iter()
                .flat_map(|text| [1, 7, 16, 64, 1000, 4096].map(|size| (text, size)))
            {
                let fed = |parser: &crate::AzaJsonSelectedParser| -> Vec<Vec<String>> {
                    let mut stream = parser.stream_parser();
                    let told = |item: crate::AzaJsonSelectedStreamItem<'_>| {
                        item.map_or_else(
                            |_| "failed".into(),
                            |found| {
                                let crate::AzaJsonSuccess {
                                    value, completion, ..
                                } = found;
                                let text = canonical_of(&value.value);
                                format!(
                                    "{} {:?} {text} {completion:?}",
                                    value.value_index, value.path
                                )
                            },
                        )
                    };
                    let mut fed: Vec<Vec<String>> = Vec::new();
                    for chunk in text.as_bytes().chunks(size) {
                        fed.push(stream.feed(chunk).map(told).collect());
                    }
                    fed.push(stream.end().map(told).collect());
                    fed
                };
                let (got, want) = (fed(&together), fed(&alone));
                assert_eq!(got.concat(), want.concat(), "{path:?} by {size}: {text}");
                // One read alone may wait for the end of its record.
                let (mut given, mut due) = (0, 0);
                for (at, (got, want)) in got.iter().zip(&want).enumerate() {
                    (given, due) = (given + got.len(), due + want.len());
                    assert!(given >= due, "{path:?} by {size}, feed {at}: {text}");
                }
            }
        }
    }

    /// One wrong byte in a value no match stands in, each byte left out, replaced and followed by
    /// another: where the stream passes the value unread it finds the match behind and counts one
    /// value before it, as in the text before the damage, else what it finds when it reads the value. So
    /// where the value stands on two lines that arrive together.
    #[test]
    fn a_damaged_value_passed_unread_hides_no_match() {
        use AzaJsonPathSegment::{AnyDepth, Index, Key};
        use alloc::{format, string::String, vec::Vec};
        let named = || vec![AnyDepth, Key("q".into())];
        let passing = AzaJsonParser::default().select(vec![named()]).unwrap();
        let reading = AzaJsonParser::default()
            .select(vec![named(), vec![Index(700)]])
            .unwrap();
        // Matches at the end of their value and as they end, in whole pieces and in tokens.
        let ways = [
            (false, usize::MAX),
            (false, 16),
            (true, usize::MAX),
            (true, 16),
        ];
        let check = |value: &str, (early, size): (bool, usize)| {
            let kind = |parser: &crate::AzaJsonSelectedParser| match early {
                true => parser.clone().occurrences(),
                false => parser.clone(),
            };
            let (passing, reading) = (kind(&passing), kind(&reading));
            let mut wrong = Vec::new();
            for at in 0..value.len() {
                let (before, after) = (&value[..at], &value[at + 1..]);
                let kept = &value[at..=at];
                let with = [
                    "", "\"", "{", "}", "[", "]", ",", ":", "'", "\\", " ", "x", "\n",
                ];
                let changed = with.iter().map(|new| format!("{before}{new}{after}"));
                let doubled = with[1..]
                    .iter()
                    .map(|new| format!("{before}{kept}{new}{after}"));
                for damaged in changed.chain(doubled) {
                    let twice = format!("{damaged}\n{damaged}\n{{\"q\": 7}}\n");
                    for (parts, before) in [
                        ([damaged.as_str(), "\n{\"q\": 7}"], 1),
                        ([damaged.as_str(), " {\"q\": 7}"], 1),
                        ([twice.as_str(), ""], 2),
                    ] {
                        let undamaged = [(String::from("7"), before)];
                        let told = |found: crate::AzaJsonSuccess<
                            crate::outcome::AzaJsonMatch<'_, crate::AzaJsonDocument<'_>>,
                        >| {
                            (canonical_of(&found.value.value), found.value.value_index)
                        };
                        let [passed, read] = [&passing, &reading].map(|parser| {
                            let mut stream = parser.stream_parser();
                            let mut got: Vec<(String, _)> = Vec::new();
                            let bytes = parts.iter().map(|part| part.as_bytes());
                            for chunk in bytes.flat_map(|part| part.chunks(size)) {
                                got.extend(stream.feed(chunk).flatten().map(told));
                            }
                            got.extend(stream.end().flatten().map(told));
                            got
                        });
                        if passed != read && passed != undamaged {
                            wrong.push(format!("{parts:?}: {passed:?} for {read:?}"));
                        }
                    }
                }
            }
            wrong
        };
        let values = [
            r#"{"id": 1, "of": [1, "a, b", {"k": "v"}], "s": "it's"}"#,
            r#"[["a", 'b'], {"x": {}, "y": [true, null]}, "[1]"]"#,
            r#"{"s": "say \"hi\" {a}\n", "p": ["C:\\new", "\/"]}"#,
        ];
        let wrong: Vec<String> = std::thread::scope(|threads| {
            let runs = values
                .iter()
                .flat_map(|&value| ways.map(|way| (value, way)));
            let runs: Vec<_> = runs
                .map(|(value, way)| {
                    let check = &check;
                    threads.spawn(move || {
                        let wrong = check(value, way);
                        let told = wrong.into_iter().map(|one| format!("{way:?} {one}"));
                        told.collect::<Vec<_>>()
                    })
                })
                .collect();
            let wrong = runs.into_iter().map(|run| run.join().expect("no panic"));
            wrong.flatten().collect()
        });
        assert!(
            wrong.is_empty(),
            "{} wrong:\n{}",
            wrong.len(),
            wrong.join("\n")
        );
    }
}
