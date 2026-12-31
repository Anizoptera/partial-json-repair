//! Stop the existing stream reader without supplying EOF or reconstructing its input.

use super::{
    AzaJsonStreamMode, AzaJsonStreamParser, AzaJsonSummarized, EndState, FragmentStream,
    SelectedStream, ValueStream,
};
use crate::parse::AzaJsonCancelled;

pub trait Stop {
    fn stop(&mut self) -> AzaJsonCancelled<'static>;
    fn closed(&self) -> bool;
    fn next_value_index(&self) -> usize;
}

impl Stop for ValueStream {
    fn next_value_index(&self) -> usize {
        self.delivered
    }
    fn closed(&self) -> bool {
        self.is_closed()
    }
    fn stop(&mut self) -> AzaJsonCancelled<'static> {
        self.stop_active(true)
    }
}

impl ValueStream {
    pub(super) fn stop_active(&mut self, scan_complete: bool) -> AzaJsonCancelled<'static> {
        let stopped = super::held::stop(self, scan_complete).unwrap_or_else(|| {
            // Nothing is held of a stream that closed or refused its settings.
            let mut diagnostics = self.parser.diagnostics.empty();
            if let Some(report) = &mut diagnostics {
                report.scan_complete = scan_complete;
            }
            AzaJsonCancelled {
                recovered: None,
                completion: None,
                matches: None,
                diagnostics,
            }
        });
        super::values::close(self, EndState::Stopped);
        stopped
    }
}

impl Stop for SelectedStream {
    fn next_value_index(&self) -> usize {
        self.stream.delivered
    }
    fn closed(&self) -> bool {
        self.stream.is_closed()
    }
    fn stop(&mut self) -> AzaJsonCancelled<'static> {
        self.stream.stop()
    }
}

impl Stop for FragmentStream {
    fn next_value_index(&self) -> usize {
        self.stream.delivered
    }
    fn closed(&self) -> bool {
        self.stream.is_closed()
    }
    fn stop(&mut self) -> AzaJsonCancelled<'static> {
        self.stream.stop()
    }
}

impl<M: AzaJsonStreamMode> AzaJsonStreamParser<M>
where
    M::State: Stop + super::sealed::Close,
{
    /// Detaches undelivered recovery for a host transport without running end-of-input repair.
    #[doc(hidden)]
    pub fn boundary_stop(&mut self) -> AzaJsonCancelled<'static> {
        let stopped = self.0.stop();
        self.close();
        stopped
    }

    /// Whether a host must stop supplying input; the host handle still requires release.
    #[doc(hidden)]
    pub fn boundary_closed(&self) -> bool {
        self.0.closed()
    }

    /// The first root not yet delivered, so hosts do not publish completed results as previews.
    #[doc(hidden)]
    pub fn boundary_next_value_index(&self) -> usize {
        self.0.next_value_index()
    }
}

impl<M: AzaJsonStreamMode> AzaJsonSummarized<AzaJsonStreamParser<M>>
where
    M::State: Stop + super::sealed::Close,
{
    /// Stops the parser while leaving the source account available to its transport.
    #[doc(hidden)]
    pub fn boundary_stop(&mut self) -> AzaJsonCancelled<'static> {
        self.inner.boundary_stop()
    }

    /// Whether the inner parser stopped, independently of this summary's delivery.
    #[doc(hidden)]
    pub fn boundary_closed(&self) -> bool {
        self.inner.boundary_closed()
    }

    /// Shares the inner root cursor rather than reconstructing progress from selected matches.
    #[doc(hidden)]
    pub fn boundary_next_value_index(&self) -> usize {
        self.inner.boundary_next_value_index()
    }
}

#[cfg(test)]
mod tests {
    use crate::{
        AzaJsonChunk, AzaJsonDiagnosticsMode, AzaJsonParser, AzaJsonStreamParser, canonical_of,
    };
    use alloc::vec::Vec;

    #[test]
    fn boundary_stop_keeps_only_undelivered_recovery_without_eof_repair() {
        for (prefix, expected) in [
            ("{\"a\":\"x", "{\"a\":\"x\"}"),
            (r#"{"a":"x""#, r#"{"a":"x"}"#),
            (r#"{"a":"x\u00"#, r#"{"a":"x"}"#),
            ("{\"a\":1e", "{}"),
            ("{\"a\":tru", "{}"),
            (r#"{"a":hello"#, r#"{"a":"hello"}"#),
            (r#"{"a":true  x"#, r#"{"a":"true  x"}"#),
            (r#"{"a":ObjectId("#, r#"{"a":"ObjectId("}"#),
            ("{\"a\":[1,2,", "{\"a\":[1,2]}"),
        ] {
            let wide: Vec<_> = prefix.encode_utf16().collect();
            for input in [
                AzaJsonChunk::Text(prefix),
                AzaJsonChunk::Bytes(prefix.as_bytes()),
                AzaJsonChunk::Utf16(&wide),
            ] {
                let mut stream = AzaJsonStreamParser::new(AzaJsonParser {
                    diagnostics: AzaJsonDiagnosticsMode::On,
                    ..AzaJsonParser::default()
                });
                assert_eq!(stream.feed("{\"done\":1}\n").count(), 1);
                assert_eq!(stream.feed(input).count(), 0);
                let stopped = stream.boundary_stop();
                assert_eq!(
                    canonical_of(&stopped.recovered.expect("received prefix")),
                    expected,
                    "{prefix}"
                );
                assert!(!stopped.completion.expect("cut metadata").is_complete());
                assert!(stopped.diagnostics.expect("requested report").scan_complete);
                assert!(
                    stream.boundary_stop().recovered.is_none(),
                    "stop repeated recovery"
                );
                assert!(stream.end().next().expect("closed stream").is_err());
            }
        }
    }

    #[test]
    fn stop_keeps_the_undecided_spelling_without_finishing_it() {
        use crate::{
            AzaJsonCutKind::{Between, Missing},
            AzaJsonPathStep::{Index, Key},
        };
        // A preview can guess a number. Stopping must leave it uncommitted.
        for (prefix, token, kind, path) in [
            (r#"{"a":1e"#, "1e", Missing, Some(Key("a".into()))),
            ("[+1.", "+1.", Missing, Some(Index(0))),
            ("[tru", "tru", Missing, Some(Index(0))),
            (r#"{"ke"#, "\"ke", Between, None),
        ] {
            for at in 0..=prefix.len() {
                let mut stream = AzaJsonStreamParser::default().viewed();
                stream.feed(&prefix[..at]).for_each(drop);
                stream.feed(&prefix[at..]).for_each(drop);
                let stopped = stream.boundary_stop();
                let cut = stopped.completion.unwrap().cut.take().unwrap();
                assert_eq!(cut.text.as_deref(), Some(token), "{prefix} at {at}");
                assert_eq!(cut.kind, kind);
                assert_eq!(cut.path.as_slice(), path.as_slice());
            }
        }
    }

    #[test]
    fn joined_text_excludes_the_separator_in_views_and_on_stop() {
        let input = r#"{"a":"x" + "more""#;
        for split in 0..=input.len() {
            let mut stream = AzaJsonStreamParser::default().viewed();
            stream.feed(&input[..split]).for_each(drop);
            stream.feed(&input[split..]).for_each(drop);
            let held = stream.view().unwrap().unwrap().detach();
            assert_eq!(
                canonical_of(&held.value),
                r#"{"a":"xmore"}"#,
                "split {split}"
            );
            assert_eq!(stream.boundary_stop().recovered.unwrap(), held.value);
        }
    }

    #[test]
    fn boundary_stop_does_not_replay_a_delivered_view() {
        let mut stream = AzaJsonStreamParser::default().viewed();
        assert_eq!(stream.feed("{\"done\":1}\n").count(), 1);
        assert!(stream.view().expect("view").is_some());
        let stopped = stream.boundary_stop();
        assert!(stopped.recovered.is_none());
        assert!(stopped.completion.is_none());
    }

    #[test]
    fn boundary_stop_preserves_held_roots_and_only_undelivered_selected_matches() {
        let mut root = AzaJsonStreamParser::default();
        assert_eq!(root.feed(r#""abc"#).count(), 0);
        let stopped = root.boundary_stop();
        assert_eq!(
            canonical_of(&stopped.recovered.expect("open string")),
            r#""abc""#
        );
        assert!(!stopped.completion.expect("cut string").is_complete());

        let mut held = AzaJsonStreamParser::default();
        assert_eq!(held.feed("[1]").count(), 0);
        let stopped = held.boundary_stop();
        assert_eq!(canonical_of(&stopped.recovered.expect("held root")), "[1]");
        assert!(
            stopped
                .completion
                .expect("finished source value")
                .is_complete()
        );
        let parser = AzaJsonParser::default()
            .select(alloc::vec![
                alloc::vec![crate::AzaJsonPathSegment::Key("a".into())],
                alloc::vec![crate::AzaJsonPathSegment::Key("b".into())],
            ])
            .expect("selectors");
        for eager in [false, true] {
            let mut stream = parser.stream_parser();
            if eager {
                stream = stream.occurrences();
            }
            assert_eq!(
                stream.feed("{\"a\":1,\"b\":\"x").count(),
                usize::from(eager)
            );
            let stopped = stream.boundary_stop();
            let matches = stopped.matches.expect("selected recovery");
            let values: Vec<_> = matches
                .iter()
                .map(|matched| canonical_of(&matched.value))
                .collect();
            assert_eq!(
                values,
                if eager {
                    alloc::vec!["\"x\""]
                } else {
                    alloc::vec!["1", "\"x\""]
                }
            );
            assert!(
                stopped.recovered.is_none(),
                "selection must not expose a root placeholder"
            );
            assert!(!stopped.completion.expect("open root").is_complete());
        }
    }
}
