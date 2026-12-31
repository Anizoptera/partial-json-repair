//! Whole input is read in slices (4096 units; 7 in this conformance build), and recovery must treat a slice edge as "more input
//! follows", never as the end. Padding the input with leading whitespace moves the edge to every
//! offset inside the value, so each case runs the production reader at every boundary; the answer
//! must equal the unpadded call. Leading whitespace changes positions only, so the comparison
//! keeps what does not move: value, completion, refusal kind, recovery, the refusal count and the
//! repaired text after its leading whitespace.

use partial_json_repair::AzaJsonDocument;
use partial_json_repair::{
    AzaJsonCompletion, AzaJsonDangerousKeyPolicy, AzaJsonDiagnosticsMode, AzaJsonParseFailure,
    AzaJsonParser, AzaJsonRecovery, AzaJsonSwitchableRepair,
};

// Every edge phase is `SLICE - edge` for `edge` below the slice; with a slice shorter than the input
// the input also crosses further edges at the same phase.
use partial_json_repair::WHOLE_INPUT_SLICE as SLICE;

#[derive(Debug, PartialEq)]
enum Digest {
    Done(AzaJsonDocument<'static>, AzaJsonCompletion),
    Refused(
        Option<AzaJsonSwitchableRepair>,
        Option<AzaJsonRecovery<AzaJsonDocument<'static>>>,
    ),
    Other(String),
}

/// `pad` leading spaces were added; positions are shifted back so they compare too.
fn digest(parser: &AzaJsonParser, input: &str, pad: usize) -> (Digest, usize, Option<String>) {
    let repaired = parser
        .repair(input)
        .ok()
        .and_then(|done| done.value.as_str().map(|text| text.trim_start().to_owned()));
    let (digest, errors) = match parser.parse(input) {
        Ok(done) => (
            Digest::Done(done.value.into_owned(), {
                let mut completion = done.completion.unwrap_or_default();
                let behind_pad = |mut limited: partial_json_repair::AzaJsonLimited| {
                    limited.at.offset -= pad;
                    limited
                };
                completion.limited = completion.limited.iter().cloned().map(behind_pad).collect();
                completion
            }),
            done.diagnostics.map_or(0, |report| report.errors.len()),
        ),
        Err(failed) => {
            let errors = failed.diagnostics.map_or(0, |report| report.errors.len());
            let digest = match failed.failure {
                AzaJsonParseFailure::PolicyRefused { issue, recovered } => Digest::Refused(
                    issue.refused,
                    recovered.map(|recovery| recovery.map(AzaJsonDocument::into_owned)),
                ),
                other => Digest::Other(format!("{other:?}")),
            };
            (digest, errors)
        }
    };
    (digest, errors, repaired)
}

fn every_edge_with(parser: &AzaJsonParser, input: &str) {
    let expected = digest(parser, input, 0);
    for edge in 1..input.len().min(SLICE) {
        let padded = format!("{}{input}", " ".repeat(SLICE - edge));
        assert_eq!(
            digest(parser, &padded, SLICE - edge),
            expected,
            "{input:?} with a slice edge after {edge} units"
        );
    }
}

fn every_edge(input: &str) {
    every_edge_with(&AzaJsonParser::default(), input);
}

/// Refusals stop the scan only before a new token, and a pause rereads input: the edge must change
/// neither. Each case once lost or duplicated something at an edge.
#[test]
fn refusals_across_an_edge() {
    let report = |parser: AzaJsonParser| AzaJsonParser {
        diagnostics: AzaJsonDiagnosticsMode::On,
        ..parser
    };
    // A refused token resumed after a pause is the token in hand, kept as whole input keeps it.
    every_edge_with(&report(AzaJsonParser::strict()), "{\"a\": 'b', 'c': \"d\"}");
    // A refusal in trivia the pause rereads is recorded once.
    let comments = report(AzaJsonParser {
        recover: AzaJsonParser::default()
            .recover
            .without(AzaJsonSwitchableRepair::CommentRemoved),
        max_errors: core::num::NonZeroUsize::MAX,
        ..AzaJsonParser::default()
    });
    every_edge_with(&comments, "{\"data\": /* c */ [1, // n\n /* m */ 2]}");
    // The comma after a dropped member keeps its reading across an edge.
    let custom = report(AzaJsonParser {
        custom_dangerous_keys: vec!["a".into()],
        on_dangerous_key: AzaJsonDangerousKeyPolicy::Drop,
        ..AzaJsonParser::default()
    });
    every_edge_with(&custom, "{\"a\":1,,\"b\":2}");
}

/// A subtree past `max_depth` is skipped, and a pause inside it resumes the skip: a closer inside a
/// string or a comment closes nothing at any edge.
#[test]
fn depth_cut_subtree_across_an_edge() {
    let shallow = AzaJsonParser {
        max_depth: core::num::NonZeroUsize::new(2).expect("nonzero"),
        diagnostics: AzaJsonDiagnosticsMode::On,
        ..AzaJsonParser::default()
    };
    every_edge_with(
        &shallow,
        "{\"a\":[[\"x]\\\"]\", /* ]] */ 1, // ]\n 2]],\"b\":2}",
    );
}

#[test]
fn comma_joined_roots_across_an_edge() {
    every_edge("[1],[2]");
    every_edge("[1],[2] ");
    every_edge("{\"a\":1},{\"b\":2}");
}

#[test]
fn line_separated_roots_across_an_edge() {
    every_edge("{\"a\":1}\n[2]");
    every_edge("```jsonl\n1\n2\n```");
}

#[test]
fn multibyte_characters_across_an_edge() {
    // Two-, three- and four-byte UTF-8 sequences, and a surrogate pair in UTF-16 terms.
    every_edge("{\"e\":\"é→🚀\"}");
    every_edge("[\"🚀🚀\",\"中文\"]");
}

#[test]
fn multibyte_keys_and_unquoted_words_across_an_edge() {
    every_edge("{\"ключ\":1,\"🚀\":2}");
    every_edge("{a: héllo wörld, b: 🚀🚀}");
}

#[test]
fn surrogate_pairs_across_a_utf16_edge() {
    let parser = AzaJsonParser::default();
    let input: Vec<u16> = "{\"e\":\"🚀a🚀\"}".encode_utf16().collect();
    let input_utf16 = partial_json_repair::AzaJsonUtf16::new(&input);
    let whole = parser.parse(&input_utf16).map(|done| done.value);
    for edge in 1..input.len().min(SLICE) {
        let mut padded = vec![u16::from(b' '); SLICE - edge];
        padded.extend_from_slice(&input);
        let padded_utf16 = partial_json_repair::AzaJsonUtf16::new(&padded);
        let stepped = parser.parse(&padded_utf16).map(|done| done.value);
        assert_eq!(
            stepped.ok(),
            whole.as_ref().ok().cloned(),
            "slice edge after {edge} units"
        );
    }
}

#[test]
fn refusal_context_reads_past_the_edge() {
    // A refusal stops the scan inside the first slice; its context still shows the source after it,
    // as for a short input. Padding adds only spaces on the left.
    let parser = AzaJsonParser::strict();
    let context = |input: &str| match parser.parse(input) {
        Err(failed) => match failed.failure {
            AzaJsonParseFailure::PolicyRefused { issue, .. } => {
                issue.context.as_str().map(String::from)
            }
            _ => None,
        },
        Ok(_) => None,
    };
    let input = "{'key': 'value'}";
    let whole = context(input).expect("STRICT refuses single quotes");
    for edge in 1..input.len().min(SLICE) {
        let padded = context(&format!("{}{input}", " ".repeat(SLICE - edge)));
        assert!(
            padded.as_deref().is_some_and(|text| text.ends_with(&whole)),
            "{padded:?} after {edge}"
        );
    }
}
