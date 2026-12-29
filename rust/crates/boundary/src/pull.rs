//! Frame demand-driven value delivery without retaining a batch of already recovered roots.

use alloc::vec::Vec;
use partial_json_repair::boundary::{
    AzaJsonFragmentOperationMode, AzaJsonFragmentStreamOperation, AzaJsonOwnedInput,
    AzaJsonSelectedOperationMode, AzaJsonSelectedStreamOperation, AzaJsonStreamOperation,
    AzaJsonStreamOperationMode, InputSlice,
};
use partial_json_repair::{AzaJsonAsChunk, AzaJsonChunk, AzaJsonUtf16};

pub enum Chunk {
    Bytes(Vec<u8>),
    Utf16(Vec<u16>),
}

impl AzaJsonAsChunk for Chunk {
    fn as_input(&self) -> AzaJsonChunk<'_> {
        match self {
            Self::Bytes(bytes) => AzaJsonChunk::Bytes(bytes),
            Self::Utf16(units) => AzaJsonChunk::Utf16(units),
        }
    }
}

impl Chunk {
    /// A whole-input call reads one alphabet, so UTF-16 converts once here, when the call takes
    /// ownership; streams keep raw chunks because a pair may straddle two of them.
    pub fn into_whole(self) -> AzaJsonOwnedInput {
        match self {
            Self::Bytes(bytes) => AzaJsonOwnedInput::Bytes(bytes),
            Self::Utf16(units) => AzaJsonOwnedInput::Utf16(AzaJsonUtf16::new(&units)),
        }
    }
}

pub type PullStream<M = partial_json_repair::AzaJsonValues> = AzaJsonStreamOperation<M>;

pub type PullSelectedStream<M = partial_json_repair::AzaJsonMatches> =
    AzaJsonSelectedStreamOperation<M>;

pub type PullFragmentStream<M = partial_json_repair::AzaJsonFragments> =
    AzaJsonFragmentStreamOperation<M>;

pub type PullMany = partial_json_repair::boundary::AzaJsonOwnedManyOperation;

impl PullInput for PullMany {
    fn attach(&mut self, chunk: InputSlice<Chunk>) -> bool {
        self.feed(chunk.into_chunk().into_whole()).is_ok()
    }
    fn finish(&mut self) -> bool {
        // One attachment already supplies the whole source, including EOF.
        false
    }
}

// Transport decoding is independent of the selected output; every mode owns the same chunk form.
pub(super) trait PullInput {
    fn attach(&mut self, chunk: InputSlice<Chunk>) -> bool;
    fn finish(&mut self) -> bool;
}

impl<M: AzaJsonStreamOperationMode> PullInput for PullStream<M> {
    fn attach(&mut self, chunk: InputSlice<Chunk>) -> bool {
        self.feed(chunk).is_ok()
    }
    fn finish(&mut self) -> bool {
        self.end()
    }
}

impl<M: AzaJsonSelectedOperationMode> PullInput for PullSelectedStream<M> {
    fn attach(&mut self, chunk: InputSlice<Chunk>) -> bool {
        self.feed(chunk).is_ok()
    }
    fn finish(&mut self) -> bool {
        self.end()
    }
}

impl<M: AzaJsonFragmentOperationMode> PullInput for PullFragmentStream<M> {
    fn attach(&mut self, chunk: InputSlice<Chunk>) -> bool {
        self.feed(chunk).is_ok()
    }
    fn finish(&mut self) -> bool {
        self.end()
    }
}

// Summary ownership changes delivery, never chunk attachment or EOF admission.
macro_rules! summarized_input {
    ($stream:ty) => {
        impl PullInput for partial_json_repair::AzaJsonSummarized<$stream> {
            fn attach(&mut self, chunk: InputSlice<Chunk>) -> bool {
                self.feed(chunk).is_ok()
            }
            fn finish(&mut self) -> bool {
                self.end()
            }
        }
    };
}
summarized_input!(PullStream);
summarized_input!(
    PullStream<partial_json_repair::AzaJsonViewed<partial_json_repair::AzaJsonValues>>
);
summarized_input!(PullSelectedStream);
summarized_input!(
    PullSelectedStream<partial_json_repair::AzaJsonViewed<partial_json_repair::AzaJsonMatches>>
);
summarized_input!(PullFragmentStream);
summarized_input!(PullFragmentStream<partial_json_repair::AzaJsonSourceFragments>);

pub(super) fn feed(stream: &mut impl PullInput, request: &[u8]) -> Vec<u8> {
    let [super::VERSION, final_slice @ 0..=1, encoding, source @ ..] = request else {
        return super::invalid(0);
    };
    // The request buffer belongs to the host call. Retain its input once until the cursor settles.
    let chunk = match encoding {
        0 => Chunk::Bytes(source.to_vec()),
        1 if source.len() % 2 == 0 => Chunk::Utf16(
            source
                .as_chunks::<2>()
                .0
                .iter()
                .map(|&unit| u16::from_le_bytes(unit))
                .collect(),
        ),
        _ => return super::invalid(6),
    };
    if !stream.attach(InputSlice::new(chunk, *final_slice != 0)) {
        return super::invalid(7);
    }
    super::many(core::iter::empty())
}

pub(super) fn end(stream: &mut impl PullInput) -> Vec<u8> {
    if !stream.finish() {
        return super::invalid(7);
    }
    super::many(core::iter::empty())
}

#[cfg(test)]
mod tests {
    use crate::{ConfiguredParser, MANY};
    use partial_json_repair::AzaJsonParser;

    #[test]
    fn whole_input_pulls_match_direct_results_without_stream_retention() {
        let options = AzaJsonParser {
            diagnostics: partial_json_repair::AzaJsonDiagnosticsMode::On,
            max_retained: core::num::NonZeroUsize::new(1).expect("small stream-only bound"),
            ..AzaJsonParser::default()
        };
        let parser = ConfiguredParser::Whole(options.clone());
        let mut pull = parser.stream(16 | 32).expect("whole-input pull");
        let empty = crate::many(core::iter::empty());
        assert_eq!(pull.feed(b"\x01\x01\x00{\"a\":1} {\"b\":[1,2"), empty);
        for item in options.parse_many("{\"a\":1} {\"b\":[1,2") {
            let expected = crate::many(core::iter::once(item));
            assert_eq!(
                pull.read(2),
                expected,
                "preserve whole-source coordinates and recovery"
            );
        }
        let mut expected = empty;
        expected[1] |= 0x80;
        assert_eq!(pull.read(2), expected);
        assert_ne!(pull.end(), expected, "whole input admits no later EOF");
        pull.close();
    }

    #[test]
    fn attach_is_lazy_and_each_read_returns_only_one_root() {
        let parser = ConfiguredParser::Whole(AzaJsonParser::default());
        let mut pull = parser.stream(16).expect("pull mode");
        let empty = crate::many(core::iter::empty());
        assert_eq!(pull.feed(b"\x01\x01\x00{\"a\":1} {\"b\":2} "), empty);
        let mut direct = parser.stream(0).expect("ordinary mode");
        assert_eq!(pull.read(2), direct.feed(b"\x01\x01\x00{\"a\":1} "));
        let second = pull.read(2);
        assert_eq!(&second[..10], &[1, MANY, 1, 0, 0, 0, 0, 0, 0, 0]);
        assert_eq!(
            pull.read(2),
            empty,
            "the chunk is exhausted, not the source"
        );
        assert_eq!(pull.end(), empty);
        let mut closed = empty;
        closed[1] |= 0x80;
        assert_eq!(pull.read(2), closed);
    }

    #[test]
    fn selected_whole_input_pulls_preserve_match_reports() {
        let selected = AzaJsonParser {
            diagnostics: partial_json_repair::AzaJsonDiagnosticsMode::On,
            ..AzaJsonParser::default()
        }
        .select(alloc::vec![alloc::vec![
            partial_json_repair::AzaJsonPathSegment::Any
        ]])
        .expect("selector");
        let parser = ConfiguredParser::Selected(selected.clone());
        let mut pull = parser.stream(48).expect("selected whole-input pull");
        let text = "{\"a\":1,\"b\":2} {\"c\":[1,2";
        let mut request = alloc::vec![1, 1, 0];
        request.extend_from_slice(text.as_bytes());
        assert_eq!(pull.feed(&request), crate::many(core::iter::empty()));
        for expected in selected.parse_many(text) {
            assert_eq!(
                pull.read(2),
                crate::selected_many(core::iter::once(expected))
            );
        }
        assert_eq!(pull.read(2)[1], MANY | 0x80);
    }

    #[test]
    fn selected_pulls_deliver_one_match_at_a_time_and_a_stop_keeps_the_rest() {
        let parser = ConfiguredParser::Selected(
            AzaJsonParser::default()
                .select(alloc::vec![
                    alloc::vec![partial_json_repair::AzaJsonPathSegment::Key("a".into())],
                    alloc::vec![partial_json_repair::AzaJsonPathSegment::Key("b".into())],
                ])
                .expect("selectors"),
        );
        let mut pull = parser.stream(16).expect("selected pull");
        assert_eq!(
            pull.feed(b"\x01\x01\x00{\"a\":1,\"b\":2} {\"a\":3} "),
            crate::many(core::iter::empty())
        );
        let first = pull.read(2);
        assert_eq!(&first[..10], &[1, MANY, 1, 0, 0, 0, 0, 0, 0, 0]);
        let second = pull.read(2);
        assert_eq!(&second[..10], &[1, MANY, 1, 0, 0, 0, 0, 0, 0, 0]);
        assert_ne!(first, second);
        // The second root arrived with the first, so its match is the caller's to have.
        let stopped = pull.read(1);
        assert_eq!(&stopped[4..12], &1_u64.to_le_bytes(), "one match left");
        assert!(stopped.windows(8).any(|at| at == 3_f64.to_le_bytes()));
    }

    #[test]
    fn selected_pull_views_survive_close_and_stop_at_every_prefix() {
        let parser = ConfiguredParser::Selected(
            AzaJsonParser::default()
                .select(alloc::vec![alloc::vec![
                    partial_json_repair::AzaJsonPathSegment::Key("a".into())
                ]])
                .expect("selector"),
        );
        let input = br#"{"a":{"text":"growing"},"a":{"text":"replacement"}} "#;
        for end in 0..=input.len() {
            let mut request = alloc::vec![1, 1, 0];
            request.extend_from_slice(&input[..end]);
            for stop in [false, true] {
                let mut pull = parser.stream(16 | 4).expect("selected view pull");
                let mut reference = parser.stream(4).expect("borrowed selected view");
                let expected_values = reference.feed(&request);
                let _ = pull.feed(&request);
                // Drain demand, not EOF: a live prefix may still revise a duplicate member.
                loop {
                    let values = pull.read(2);
                    assert!(
                        values.len() >= 10 && values[1] & 0x7f == MANY,
                        "invalid pull response {values:?}"
                    );
                    if values.len() == 10 {
                        break;
                    }
                }
                let expected = reference.read(0);
                assert_eq!(
                    pull.read(0),
                    expected,
                    "prefix {end}, values {expected_values:?}"
                );
                if stop {
                    let _ = pull.read(1);
                } else {
                    pull.close();
                }
                assert_eq!(pull.read(0), expected, "released prefix {end}, stop {stop}");
            }
        }
    }

    #[test]
    fn pull_views_and_stop_use_the_same_delivered_prefix() {
        let parser = ConfiguredParser::Whole(AzaJsonParser::default());
        let mut pull = parser.stream(16 | 4).expect("viewed pull mode");
        let mut direct = parser.stream(4).expect("ordinary viewed mode");
        assert_eq!(
            pull.feed(b"\x01\x01\x00{\"a\":1} {\"b\":\"unread\"} "),
            crate::many(core::iter::empty())
        );
        assert_eq!(pull.read(2), direct.feed(b"\x01\x01\x00{\"a\":1} "));
        assert_eq!(pull.read(0), direct.read(0));
        assert_eq!(
            pull.read(1),
            direct.read(1),
            "stop cannot consume the later root"
        );
    }
}
