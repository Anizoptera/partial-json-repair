//! Versioned binary boundary shared by native and WebAssembly transports.
#![no_std]
#![forbid(unsafe_code)]

extern crate alloc;

use alloc::vec::Vec;
use partial_json_repair::boundary::{
    BoundaryKind, BoundaryOperation, BoundaryOutcome, BoundaryStep,
};
use partial_json_repair::{
    AzaJsonChunk, AzaJsonFragments, AzaJsonInput, AzaJsonMatches, AzaJsonParser,
    AzaJsonSelectedParser, AzaJsonSelectorPath, AzaJsonSourceFragments, AzaJsonStreamParser,
    AzaJsonSummarized, AzaJsonUtf16, AzaJsonValues, AzaJsonViewed, boundary::InputSlice,
};

mod configuration;
pub mod cooperative;
mod cooperative_stream;
mod preview;
mod pull;
pub use response::closed_stream;
mod response;
mod stopped;
use response::{
    Collection, aborted, fragment_events, fragment_many, invalid, many, many_events, outcome,
    repair_outcome, selected_events, selected_item, selected_many, selected_outcome,
    selected_repair_outcome, selected_snapshot, selected_span_outcome, snapshot, span_outcome,
};

const VERSION: u8 = 1;
const PARSE: u8 = 0;
const PARSE_MANY: u8 = 1;
const REPAIR: u8 = 2;
const FIND_JSON_SPAN: u8 = 3;
const SUCCESS: u8 = 0;
const NO_JSON: u8 = 1;
const LIMIT_REACHED: u8 = 3;
const INVALID_BOUNDARY: u8 = 4;
const MANY: u8 = 6;
const SPAN: u8 = 8;
const NO_MATCH: u8 = 9;
const STREAM_CLOSED: u8 = 10;
const INVALID_OPTIONS: u8 = 11;
const NON_SCALAR_SELECTION: u8 = 12;
const POLICY_REFUSED: u8 = 13;
const SUMMARY: u8 = 14;
const FRAGMENT_START: u8 = 15;
const FRAGMENT_DATA: u8 = 16;
const FRAGMENT_END: u8 = 17;
const SNAPSHOT_NONE: u8 = 18;
const SNAPSHOT: u8 = 19;
const ABORTED: u8 = 20;
const SOURCE_FRAGMENT_START: u8 = 21;
const SOURCE_FRAGMENT_END: u8 = 22;

/// A parser whose validated configuration and compiled selectors are owned by one host handle.
#[derive(Clone)]
pub enum ConfiguredParser {
    /// Whole-value results.
    Whole(AzaJsonParser),
    /// Selected results.
    Selected(AzaJsonSelectedParser),
}

/// The parser, selection and occurrence flag one configuration's wire bytes hold, uncompiled: the
/// conformance runner reads options through this exact decoder, so the recorded profiles reach Rust
/// one way only and an option Rust lacks cannot run under Rust's default there either.
///
/// # Errors
/// The decoder's code for bytes that do not hold a configuration.
#[doc(hidden)]
pub fn decode_configuration(
    request: &[u8],
) -> Result<
    (
        AzaJsonParser,
        Option<Vec<AzaJsonSelectorPath<'static>>>,
        bool,
    ),
    u8,
> {
    configuration::decode(request).map(|c| (c.parser, c.select, c.occurrences))
}

/// Decodes and compiles one configuration before any source is consumed.
pub fn configure(request: &[u8]) -> Result<ConfiguredParser, Vec<u8>> {
    let configuration = configuration::decode(request).map_err(invalid)?;
    match configuration.select {
        Some(select) => configuration
            .parser
            .select(select)
            .map(|parser| {
                ConfiguredParser::Selected(if configuration.occurrences {
                    parser.occurrences()
                } else {
                    parser
                })
            })
            .map_err(|_| invalid(7)),
        None => partial_json_repair::boundary::check_selection(&configuration.parser)
            .map(|()| ConfiguredParser::Whole(configuration.parser))
            .map_err(|_| invalid(7)),
    }
}

impl ConfiguredParser {
    /// Creates an owning pull or stream from this immutable compiled configuration.
    pub fn stream(&self, mode: u8) -> Result<ConfiguredStream, Vec<u8>> {
        if mode & 64 != 0 {
            return cooperative_stream::create(self, mode);
        }
        if mode & !63 != 0 {
            return Err(invalid(7));
        }
        if mode & 32 != 0 {
            return match self {
                Self::Whole(parser) if mode == 48 => Ok(ConfiguredStream::PullMany(
                    pull::PullMany::new(parser.clone()),
                )),
                Self::Selected(parser) if mode == 48 => Ok(ConfiguredStream::PullMany(
                    pull::PullMany::new_selected(parser.clone()),
                )),
                _ => Err(invalid(7)),
            };
        }
        let summary = mode & 1 != 0;
        let fragments = mode & 2 != 0;
        let view = mode & 4 != 0;
        let source = mode & 8 != 0;
        if mode & 16 != 0 {
            return match self {
                Self::Whole(parser) if !fragments && !source => Ok(if view {
                    let stream = pull::PullStream::new_viewed(parser.clone());
                    if summary {
                        ConfiguredStream::PullSummaryView(stream.with_summary())
                    } else {
                        ConfiguredStream::PullView(stream)
                    }
                } else {
                    let stream = pull::PullStream::new(parser.clone());
                    if summary {
                        ConfiguredStream::PullSummary(stream.with_summary())
                    } else {
                        ConfiguredStream::Pull(stream)
                    }
                }),
                Self::Selected(parser) if !fragments && !source => {
                    let stream = parser.stream_parser();
                    Ok(if view {
                        let stream = pull::PullSelectedStream::new_viewed(stream.viewed());
                        if summary {
                            ConfiguredStream::PullSelectedSummaryView(stream.with_summary())
                        } else {
                            ConfiguredStream::PullSelectedView(stream)
                        }
                    } else {
                        let stream = pull::PullSelectedStream::new(stream);
                        if summary {
                            ConfiguredStream::PullSelectedSummary(stream.with_summary())
                        } else {
                            ConfiguredStream::PullSelected(stream)
                        }
                    })
                }
                Self::Selected(parser) if fragments && !view => Ok(if source {
                    let stream = pull::PullFragmentStream::new(
                        parser
                            .clone()
                            .source_fragments()
                            .map_err(|_| invalid(7))?
                            .stream_parser(),
                    );
                    if summary {
                        ConfiguredStream::PullSourceFragmentSummary(stream.with_summary())
                    } else {
                        ConfiguredStream::PullSourceFragments(stream)
                    }
                } else {
                    let stream = pull::PullFragmentStream::new(
                        parser
                            .clone()
                            .fragments()
                            .map_err(|_| invalid(7))?
                            .stream_parser(),
                    );
                    if summary {
                        ConfiguredStream::PullFragmentSummary(stream.with_summary())
                    } else {
                        ConfiguredStream::PullFragments(stream)
                    }
                }),
                _ => Err(invalid(7)),
            };
        }
        if fragments && view || source && !fragments {
            return Err(invalid(7));
        }
        match self {
            Self::Whole(_) if fragments => Err(invalid(7)),
            Self::Whole(parser) => {
                let stream = AzaJsonStreamParser::new(parser.clone());
                Ok(if view && summary {
                    ConfiguredStream::WholeSummaryView(stream.viewed().with_summary())
                } else if view {
                    ConfiguredStream::WholeView(stream.viewed())
                } else if summary {
                    ConfiguredStream::WholeSummary(stream.with_summary())
                } else {
                    ConfiguredStream::Whole(stream)
                })
            }
            Self::Selected(parser) => {
                if source {
                    let stream = parser
                        .clone()
                        .source_fragments()
                        .map_err(|_| invalid(7))?
                        .stream_parser();
                    return Ok(if summary {
                        ConfiguredStream::SourceFragmentSummary(stream.with_summary())
                    } else {
                        ConfiguredStream::SourceFragments(stream)
                    });
                }
                if fragments {
                    let stream = parser
                        .clone()
                        .fragments()
                        .map_err(|_| invalid(7))?
                        .stream_parser();
                    return Ok(if summary {
                        ConfiguredStream::FragmentSummary(stream.with_summary())
                    } else {
                        ConfiguredStream::Fragments(stream)
                    });
                }
                let stream = parser.stream_parser();
                Ok(if view && summary {
                    ConfiguredStream::SelectedSummaryView(stream.viewed().with_summary())
                } else if view {
                    ConfiguredStream::SelectedView(stream.viewed())
                } else if summary {
                    ConfiguredStream::SelectedSummary(stream.with_summary())
                } else {
                    ConfiguredStream::Selected(stream)
                })
            }
        }
    }

    /// Runs one source request without rebuilding or recompiling this parser's configuration.
    #[must_use]
    pub fn execute(&self, request: &[u8]) -> Vec<u8> {
        self.execute_controlled(request, || false)
    }

    /// Runs one request while polling independently observable background cancellation.
    #[must_use]
    pub fn execute_controlled(&self, request: &[u8], stop: impl FnMut() -> bool) -> Vec<u8> {
        let Some((&version, rest)) = request.split_first() else {
            return invalid(0);
        };
        if version != VERSION {
            return invalid(1);
        }
        let Some((&operation, rest)) = rest.split_first() else {
            return invalid(2);
        };
        let kind = match operation {
            PARSE => BoundaryKind::Parse,
            PARSE_MANY => BoundaryKind::ParseMany,
            REPAIR => BoundaryKind::Repair,
            FIND_JSON_SPAN => BoundaryKind::Span,
            _ => return invalid(3),
        };
        let Some((&encoding, source)) = rest.split_first() else {
            return invalid(4);
        };
        match encoding {
            0 => self.run_controlled(AzaJsonInput::Bytes(source), kind, stop),
            1 if source.len() % 2 == 0 => {
                let units: Vec<u16> = source
                    .as_chunks::<2>()
                    .0
                    .iter()
                    .map(|&pair| u16::from_le_bytes(pair))
                    .collect();
                self.run_controlled(AzaJsonInput::Utf16(&AzaJsonUtf16::new(&units)), kind, stop)
            }
            1 => invalid(5),
            _ => invalid(6),
        }
    }

    fn run_controlled(
        &self,
        input: AzaJsonInput<'_>,
        kind: BoundaryKind,
        mut stop: impl FnMut() -> bool,
    ) -> Vec<u8> {
        let operation = match self {
            Self::Whole(parser) => parser.boundary_operation(input, kind),
            Self::Selected(parser) => parser.boundary_operation(input, kind),
        };
        let operation = match operation {
            Ok(operation) => operation,
            Err(item) => return encode_initial(*item),
        };
        drive(operation, &mut stop)
    }
}

fn drive(mut operation: BoundaryOperation<'_, '_>, stop: &mut impl FnMut() -> bool) -> Vec<u8> {
    let mut collection = operation.is_many().then(Collection::new);
    loop {
        if stop() {
            let stopped = operation.stop();
            if let Some(mut output) = collection {
                output.stop(&stopped);
                return output.finish();
            }
            let mut output = alloc::vec![VERSION];
            aborted(&stopped, &mut output);
            return output;
        }
        match operation.advance() {
            BoundaryStep::Checkpoint => {}
            BoundaryStep::Item(item) => match item {
                BoundaryOutcome::Many(item) => collection
                    .as_mut()
                    .expect("parse-many operation owns a collection")
                    .push(&item, outcome),
                BoundaryOutcome::SelectedMany(item) => collection
                    .as_mut()
                    .expect("parse-many operation owns a collection")
                    .push(&item, selected_item),
                item => return encode_terminal(item),
            },
            BoundaryStep::Complete => {
                return collection
                    .expect("only parse-many completes without a terminal item")
                    .finish();
            }
        }
    }
}

fn encode_terminal(item: BoundaryOutcome<'_>) -> Vec<u8> {
    let mut output = alloc::vec![VERSION];
    match item {
        BoundaryOutcome::Parse(item) => outcome(&item, &mut output),
        BoundaryOutcome::Selected(item) => selected_outcome(&item, &mut output),
        BoundaryOutcome::Repair(item) => repair_outcome(&item, &mut output),
        BoundaryOutcome::SelectedRepair(item) => selected_repair_outcome(&item, &mut output),
        BoundaryOutcome::Span(item) => span_outcome(&item, &mut output),
        BoundaryOutcome::SelectedSpan(item) => selected_span_outcome(&item, &mut output),
        BoundaryOutcome::Many(_) | BoundaryOutcome::SelectedMany(_) => {
            unreachable!("parse-many items are encoded into a collection")
        }
    }
    output
}

fn encode_initial(item: BoundaryOutcome<'_>) -> Vec<u8> {
    match item {
        BoundaryOutcome::Many(item) => {
            let mut output = Collection::new();
            output.push(&item, outcome);
            output.finish()
        }
        BoundaryOutcome::SelectedMany(item) => {
            let mut output = Collection::new();
            output.push(&item, selected_item);
            output.finish()
        }
        item => encode_terminal(item),
    }
}

/// One configured incremental parser with output shape fixed before input is consumed.
pub enum ConfiguredStream {
    /// Whole-input checkpoints driven by the host through the ordinary opaque stream handle.
    Cooperative(cooperative_stream::CooperativeStream),
    /// Whole-input results retain their original reader and source coordinates between pulls.
    PullMany(pull::PullMany),
    /// One value per host pull, retaining its active chunk until exhausted.
    Pull(pull::PullStream),
    /// Pull delivery with an explicitly requested snapshot.
    PullView(pull::PullStream<AzaJsonViewed<AzaJsonValues>>),
    /// Selected matches, consumed one at a time through the same root cursor.
    PullSelected(pull::PullSelectedStream),
    /// Selected pull delivery retaining an explicitly requested view after stop or close.
    PullSelectedView(pull::PullSelectedStream<AzaJsonViewed<AzaJsonMatches>>),
    /// Decoded scalar events, consumed one at a time without reading later roots.
    PullFragments(pull::PullFragmentStream),
    /// Original scalar spelling through the same owned cursor.
    PullSourceFragments(pull::PullFragmentStream<AzaJsonSourceFragments>),
    /// Whole-value pulls followed by the requested terminal account.
    PullSummary(AzaJsonSummarized<pull::PullStream>),
    /// Whole-value pulls retaining both their view and terminal account.
    PullSummaryView(AzaJsonSummarized<pull::PullStream<AzaJsonViewed<AzaJsonValues>>>),
    /// Selected pulls followed by their terminal account.
    PullSelectedSummary(AzaJsonSummarized<pull::PullSelectedStream>),
    /// Selected pulls retaining both their view and terminal account.
    PullSelectedSummaryView(
        AzaJsonSummarized<pull::PullSelectedStream<AzaJsonViewed<AzaJsonMatches>>>,
    ),
    /// Decoded occurrence pulls followed by their terminal account.
    PullFragmentSummary(AzaJsonSummarized<pull::PullFragmentStream>),
    /// Source occurrence pulls followed by their terminal account.
    PullSourceFragmentSummary(AzaJsonSummarized<pull::PullFragmentStream<AzaJsonSourceFragments>>),
    /// Whole-value deltas.
    Whole(AzaJsonStreamParser),
    /// Selected final-match or occurrence deltas.
    Selected(AzaJsonStreamParser<AzaJsonMatches>),
    /// Whole-value deltas followed by one terminal summary.
    WholeSummary(AzaJsonSummarized<AzaJsonStreamParser>),
    /// Selected deltas followed by one terminal summary.
    SelectedSummary(AzaJsonSummarized<AzaJsonStreamParser<AzaJsonMatches>>),
    /// Selected scalar fragment deltas.
    Fragments(AzaJsonStreamParser<AzaJsonFragments>),
    /// Scalar fragment deltas followed by one terminal summary.
    FragmentSummary(AzaJsonSummarized<AzaJsonStreamParser<AzaJsonFragments>>),
    /// Selected source spelling without repaired or decoded substitutions.
    SourceFragments(AzaJsonStreamParser<AzaJsonSourceFragments>),
    /// Source spelling followed by one terminal summary.
    SourceFragmentSummary(AzaJsonSummarized<AzaJsonStreamParser<AzaJsonSourceFragments>>),
    /// Whole-value deltas with pull-based snapshots.
    WholeView(AzaJsonStreamParser<AzaJsonViewed<AzaJsonValues>>),
    /// Selected deltas with pull-based snapshots.
    SelectedView(AzaJsonStreamParser<AzaJsonViewed<AzaJsonMatches>>),
    /// Whole-value deltas, terminal summary, and pull-based snapshots.
    WholeSummaryView(AzaJsonSummarized<AzaJsonStreamParser<AzaJsonViewed<AzaJsonValues>>>),
    /// Selected deltas, terminal summary, and pull-based snapshots.
    SelectedSummaryView(AzaJsonSummarized<AzaJsonStreamParser<AzaJsonViewed<AzaJsonMatches>>>),
}

impl Default for ConfiguredStream {
    fn default() -> Self {
        Self::Whole(AzaJsonStreamParser::default())
    }
}

impl ConfiguredStream {
    /// Feeds one encoded chunk without changing this stream's configured output shape.
    #[must_use]
    pub fn feed(&mut self, request: &[u8]) -> Vec<u8> {
        let mut output = self.chunk(request);
        self.mark_finished(&mut output);
        output
    }

    /// Finishes this stream once and returns only its remaining tail.
    #[must_use]
    pub fn end(&mut self) -> Vec<u8> {
        let mut output = match self {
            Self::Cooperative(stream) => pull::end(stream),
            Self::PullMany(stream) => pull::end(stream),
            Self::Pull(stream) => pull::end(stream),
            Self::PullView(stream) => pull::end(stream),
            Self::PullSelected(stream) => pull::end(stream),
            Self::PullSelectedView(stream) => pull::end(stream),
            Self::PullFragments(stream) => pull::end(stream),
            Self::PullSourceFragments(stream) => pull::end(stream),
            Self::PullSummary(stream) => pull::end(stream),
            Self::PullSummaryView(stream) => pull::end(stream),
            Self::PullSelectedSummary(stream) => pull::end(stream),
            Self::PullSelectedSummaryView(stream) => pull::end(stream),
            Self::PullFragmentSummary(stream) => pull::end(stream),
            Self::PullSourceFragmentSummary(stream) => pull::end(stream),
            Self::Whole(parser) => many(parser.end()),
            Self::Selected(parser) => selected_many(parser.end()),
            Self::WholeSummary(parser) => many_events(parser.end()),
            Self::SelectedSummary(parser) => selected_events(parser.end()),
            Self::Fragments(parser) => fragment_many(parser.end()),
            Self::FragmentSummary(parser) => fragment_events(parser.end()),
            Self::SourceFragments(parser) => response::source_fragment::many(parser.end()),
            Self::SourceFragmentSummary(parser) => response::source_fragment::events(parser.end()),
            Self::WholeView(parser) => many(parser.end()),
            Self::SelectedView(parser) => selected_many(parser.end()),
            Self::WholeSummaryView(parser) => many_events(parser.end()),
            Self::SelectedSummaryView(parser) => selected_events(parser.end()),
        };
        self.mark_finished(&mut output);
        output
    }

    /// Abandons unfinished input and releases parser-owned storage.
    pub fn close(&mut self) {
        match self {
            Self::Cooperative(stream) => stream.close(),
            Self::PullMany(stream) => stream.close(),
            Self::Pull(stream) => stream.close(),
            Self::PullView(stream) => stream.close(),
            Self::PullSelected(stream) => stream.close(),
            Self::PullSelectedView(stream) => stream.close(),
            Self::PullFragments(stream) => stream.close(),
            Self::PullSourceFragments(stream) => stream.close(),
            Self::PullSummary(stream) => stream.close(),
            Self::PullSummaryView(stream) => stream.close(),
            Self::PullSelectedSummary(stream) => stream.close(),
            Self::PullSelectedSummaryView(stream) => stream.close(),
            Self::PullFragmentSummary(stream) => stream.close(),
            Self::PullSourceFragmentSummary(stream) => stream.close(),
            Self::Whole(parser) => parser.close(),
            Self::Selected(parser) => parser.close(),
            Self::WholeSummary(parser) => parser.close(),
            Self::SelectedSummary(parser) => parser.close(),
            Self::Fragments(parser) => parser.close(),
            Self::FragmentSummary(parser) => parser.close(),
            Self::SourceFragments(parser) => parser.close(),
            Self::SourceFragmentSummary(parser) => parser.close(),
            Self::WholeView(parser) => parser.close(),
            Self::SelectedView(parser) => parser.close(),
            Self::WholeSummaryView(parser) => parser.close(),
            Self::SelectedSummaryView(parser) => parser.close(),
        }
    }

    fn chunk(&mut self, request: &[u8]) -> Vec<u8> {
        if let Self::Cooperative(stream) = self {
            return pull::feed(stream, request);
        }
        if let Self::PullMany(stream) = self {
            return pull::feed(stream, request);
        }
        if let Self::Pull(stream) = self {
            return pull::feed(stream, request);
        }
        if let Self::PullView(stream) = self {
            return pull::feed(stream, request);
        }
        if let Self::PullSelected(stream) = self {
            return pull::feed(stream, request);
        }
        if let Self::PullSelectedView(stream) = self {
            return pull::feed(stream, request);
        }
        if let Self::PullFragments(stream) = self {
            return pull::feed(stream, request);
        }
        if let Self::PullSourceFragments(stream) = self {
            return pull::feed(stream, request);
        }
        if let Self::PullSummary(stream) = self {
            return pull::feed(stream, request);
        }
        if let Self::PullSummaryView(stream) = self {
            return pull::feed(stream, request);
        }
        if let Self::PullSelectedSummary(stream) = self {
            return pull::feed(stream, request);
        }
        if let Self::PullSelectedSummaryView(stream) = self {
            return pull::feed(stream, request);
        }
        if let Self::PullFragmentSummary(stream) = self {
            return pull::feed(stream, request);
        }
        if let Self::PullSourceFragmentSummary(stream) = self {
            return pull::feed(stream, request);
        }
        let [version, final_slice, encoding, source @ ..] = request else {
            return invalid(0);
        };
        if *version != VERSION {
            return invalid(1);
        }
        if *final_slice > 1 {
            return invalid(0);
        }
        match encoding {
            0 => self.feed_input(InputSlice::new(
                AzaJsonChunk::Bytes(source),
                *final_slice != 0,
            )),
            1 if source.len() % 2 == 0 => {
                let units: Vec<u16> = source
                    .as_chunks::<2>()
                    .0
                    .iter()
                    .map(|&pair| u16::from_le_bytes(pair))
                    .collect();
                self.feed_input(InputSlice::new(
                    AzaJsonChunk::Utf16(&units),
                    *final_slice != 0,
                ))
            }
            1 => invalid(5),
            _ => invalid(6),
        }
    }

    fn feed_input(&mut self, input: impl partial_json_repair::AzaJsonAsChunk) -> Vec<u8> {
        match self {
            Self::Cooperative(_)
            | Self::PullMany(_)
            | Self::Pull(_)
            | Self::PullView(_)
            | Self::PullSelected(_)
            | Self::PullSelectedView(_)
            | Self::PullFragments(_)
            | Self::PullSourceFragments(_)
            | Self::PullSummary(_)
            | Self::PullSummaryView(_)
            | Self::PullSelectedSummary(_)
            | Self::PullSelectedSummaryView(_)
            | Self::PullFragmentSummary(_)
            | Self::PullSourceFragmentSummary(_) => invalid(7),
            Self::Whole(parser) => many(parser.feed(input)),
            Self::Selected(parser) => selected_many(parser.feed(input)),
            Self::WholeSummary(parser) => many_events(parser.feed(input)),
            Self::SelectedSummary(parser) => selected_events(parser.feed(input)),
            Self::Fragments(parser) => fragment_many(parser.feed(input)),
            Self::FragmentSummary(parser) => fragment_events(parser.feed(input)),
            Self::SourceFragments(parser) => response::source_fragment::many(parser.feed(input)),
            Self::SourceFragmentSummary(parser) => {
                response::source_fragment::events(parser.feed(input))
            }
            Self::WholeView(parser) => many(parser.feed(input)),
            Self::SelectedView(parser) => selected_many(parser.feed(input)),
            Self::WholeSummaryView(parser) => many_events(parser.feed(input)),
            Self::SelectedSummaryView(parser) => selected_events(parser.feed(input)),
        }
    }

    /// Serializes the current view without advancing the parser.
    #[must_use]
    pub fn snapshot(&mut self) -> Vec<u8> {
        match self {
            Self::PullView(stream) => snapshot(stream.view()),
            Self::PullSelectedView(stream) => selected_snapshot(stream.view()),
            Self::PullSummaryView(stream) => snapshot(stream.view()),
            Self::PullSelectedSummaryView(stream) => selected_snapshot(stream.view()),
            Self::WholeView(parser) => snapshot(parser.view()),
            Self::SelectedView(parser) => selected_snapshot(parser.view()),
            Self::WholeSummaryView(parser) => snapshot(parser.view()),
            Self::SelectedSummaryView(parser) => selected_snapshot(parser.view()),
            _ => invalid(7),
        }
    }

    /// Serializes the current source account without ending or advancing the stream.
    #[must_use]
    pub fn summary(&self) -> Vec<u8> {
        match self {
            Self::PullSummary(parser) => response::summary(&parser.summary()),
            Self::PullSummaryView(parser) => response::summary(&parser.summary()),
            Self::PullSelectedSummary(parser) => response::summary(&parser.summary()),
            Self::PullSelectedSummaryView(parser) => response::summary(&parser.summary()),
            Self::PullFragmentSummary(parser) => response::summary(&parser.summary()),
            Self::PullSourceFragmentSummary(parser) => response::summary(&parser.summary()),
            Self::WholeSummary(parser) => response::summary(&parser.summary()),
            Self::SelectedSummary(parser) => response::summary(&parser.summary()),
            Self::FragmentSummary(parser) => response::summary(&parser.summary()),
            Self::SourceFragmentSummary(parser) => response::summary(&parser.summary()),
            Self::WholeSummaryView(parser) => response::summary(&parser.summary()),
            Self::SelectedSummaryView(parser) => response::summary(&parser.summary()),
            _ => invalid(8),
        }
    }
}

/// One authoritative incremental parser behind a host-owned opaque handle.
#[derive(Default)]
pub struct StreamBoundary {
    parser: ConfiguredStream,
}

impl StreamBoundary {
    /// Feeds one versioned UTF-8 or UTF-16 chunk and returns only values completed by that chunk.
    #[must_use]
    pub fn feed(&mut self, request: &[u8]) -> Vec<u8> {
        self.parser.feed(request)
    }

    /// Finishes the stream once and returns only its remaining tail.
    #[must_use]
    pub fn end(&mut self) -> Vec<u8> {
        self.parser.end()
    }

    /// Abandons unfinished input and releases parser-owned storage.
    pub fn close(&mut self) {
        self.parser.close();
    }
}

/// Parses one owned request and returns one owned, lossless response.
///
/// A request is `version, operation, encoding, source`; operations are whole-input parse or
/// parse-many, and encoding zero is UTF-8 and one is little-endian UTF-16. Every variable response
/// field is length-prefixed, so hosts never scan or guess.
#[must_use]
pub fn parse(request: &[u8]) -> Vec<u8> {
    ConfiguredParser::Whole(AzaJsonParser::default()).execute(request)
}

/// Parses one request while polling independently observable background cancellation.
#[must_use]
pub fn parse_controlled(request: &[u8], stop: impl FnMut() -> bool) -> Vec<u8> {
    ConfiguredParser::Whole(AzaJsonParser::default()).execute_controlled(request, stop)
}

#[cfg(test)]
mod tests {
    use alloc::vec;
    use partial_json_repair::AzaJsonParser;

    use super::{
        ABORTED, ConfiguredParser, INVALID_BOUNDARY, MANY, NO_JSON, STREAM_CLOSED, SUCCESS,
        StreamBoundary, parse,
    };

    #[test]
    fn preserves_exact_numbers_and_lone_surrogates() {
        let exact = parse(&[
            1, 0, 0, b'[', b'9', b'0', b'0', b'7', b'1', b'9', b'9', b'2', b'5', b'4', b'7', b'4',
            b'0', b'9', b'9', b'3', b']',
        ]);
        assert_eq!(&exact[..3], &[1, SUCCESS, 8]);
        assert!(exact.windows(16).any(|part| part == b"9007199254740993"));
        let mut request = vec![1, 0, 1];
        for unit in [0x5b, 0x22, 0xd800, 0x22, 0x5d] {
            request.extend(u16::to_le_bytes(unit));
        }
        assert!(parse(&request).windows(2).any(|part| part == [0x00, 0xd8]));
    }

    #[test]
    fn completion_and_later_roots_survive_without_reports() {
        // Equal values must not erase damage or the presence of another source root.
        assert_ne!(parse(b"\x01\x00\x00[1]"), parse(b"\x01\x00\x00[1"));
        assert_ne!(
            parse(b"\x01\x00\x00{\"x\":1}"),
            parse(b"\x01\x00\x00{\"x\":1} {\"x\":2}")
        );
    }

    #[test]
    fn deep_recovered_values_cross_the_binary_boundary_without_recursion() {
        // The transport must preserve the depth accepted by ordinary Rust recovery.
        let depth = 100_000;
        let parser = ConfiguredParser::Whole(AzaJsonParser {
            max_depth: core::num::NonZeroUsize::MAX,
            ..AzaJsonParser::default()
        });
        let mut request = vec![1, 0, 0];
        for _ in 0..depth / 2 {
            request.extend(b"[{\"a\":");
        }
        request.extend(b"null");
        for _ in 0..depth / 2 {
            request.extend(b"}]");
        }
        let response = parser.execute(&request);
        assert_eq!(&response[..2], &[1, SUCCESS]);
        let mut at = 2;
        for _ in 0..depth / 2 {
            assert_eq!(response[at], 8);
            assert_eq!(&response[at + 1..at + 9], &1_u64.to_le_bytes());
            at += 9;
            assert_eq!(response[at], 9);
            assert_eq!(&response[at + 1..at + 9], &1_u64.to_le_bytes());
            at += 9;
            assert_eq!(response[at], 6);
            assert_eq!(&response[at + 1..at + 9], &1_u64.to_le_bytes());
            assert_eq!(response[at + 9], b'a');
            at += 10;
        }
        assert_eq!(response[at], 0);
    }

    #[test]
    fn cancellation_retains_the_open_scalar_cut_without_a_report() {
        let parser = AzaJsonParser::default();
        let source = [b"{\"open\":\"".as_slice(), &vec![b'x'; 10_000]].concat();
        // Feature unification can add checkpoints before scalar entry; observe content, not a pause number.
        for checkpoints in 1..=source.len() {
            let mut operation = parser
                .boundary_operation(
                    source.as_slice(),
                    partial_json_repair::boundary::BoundaryKind::Parse,
                )
                .unwrap_or_else(|_| panic!("valid parser"));
            for _ in 0..checkpoints {
                assert!(matches!(
                    operation.advance(),
                    partial_json_repair::boundary::BoundaryStep::Checkpoint
                ));
            }
            let stopped = operation.stop();
            let has_prefix = match stopped.recovered.as_ref().map(partial_json_repair::AzaJsonDocument::root) {
                Some(partial_json_repair::AzaJson::Object(object)) => object.members().any(|(_, value)| {
                    matches!(value, partial_json_repair::AzaJson::String(text) if text.code_units().next().is_some())
                }),
                _ => false,
            };
            if !has_prefix {
                continue;
            }
            let completion = stopped.completion.expect("recovered root completion");
            assert!(!completion.is_complete());
            let cut = completion.cut.as_ref().expect("open string cut");
            assert_eq!(cut.kind, partial_json_repair::AzaJsonCutKind::String);
            assert_eq!(cut.path.len(), 1);
            assert!(stopped.recovered.is_some());
            assert!(stopped.diagnostics.is_none());
            return;
        }
        panic!("open scalar must be observable before source exhaustion");
    }

    #[test]
    fn distinguishes_parse_and_boundary_failures() {
        assert_eq!(parse(&[1, 0, 0]), [1, NO_JSON, 0]);
        assert_eq!(parse(&[1, 0, 1, 0]), [1, INVALID_BOUNDARY, 5]);
        assert_eq!(parse(&[0, 0, 0]), [1, INVALID_BOUNDARY, 1]);
    }

    #[test]
    fn returns_every_root_in_one_response() {
        let response = parse(b"\x01\x01\x00{\"a\":1}\n{\"b\":2}");
        assert_eq!(&response[..10], &[1, MANY, 2, 0, 0, 0, 0, 0, 0, 0]);
        assert!(response.len() > 30);
        assert_eq!(
            response
                .windows(2)
                .filter(|part| *part == [SUCCESS, 9])
                .count(),
            2
        );
    }

    #[test]
    fn controlled_work_stops_without_finishing_open_input() {
        let parser = ConfiguredParser::Whole(AzaJsonParser::default());
        let request = [b"\x01\x00\x00{\"open\":\"".as_slice(), &vec![b'x'; 10_000]].concat();
        let mut checks = 0;
        let response = parser.execute_controlled(&request, || {
            checks += 1;
            checks > 1
        });

        assert_eq!(&response[..3], &[1, ABORTED, 1]);
    }

    #[test]
    fn cancelled_selection_uses_the_existing_match_value_encoding() {
        let parser = AzaJsonParser::default()
            .select(vec![vec![partial_json_repair::AzaJsonPathSegment::Key(
                "first".into(),
            )]])
            .expect("selector");
        let success = parser.parse("{\"first\":1}").expect("selected root");
        let stopped = partial_json_repair::boundary::Stopped {
            recovered: None,
            completion: success.completion,
            matches: Some(success.value),
            diagnostics: None,
        };
        let mut response = vec![1];
        super::response::aborted(&stopped, &mut response);
        assert_eq!(&response[..4], &[1, ABORTED, 1, 8]);
        assert_eq!(
            u64::from_le_bytes(response[4..12].try_into().expect("count bytes")),
            1
        );
        assert_eq!(
            response[12], 10,
            "the array holds a match, not a null placeholder"
        );
    }

    #[test]
    fn stream_returns_chunk_deltas_and_one_tail() {
        let mut stream = StreamBoundary::default();
        let chunk = |source: &[u8]| {
            let mut request = alloc::vec![1, 1];
            request.push(0);
            request.extend(source);
            request
        };
        assert_eq!(
            &stream.feed(&chunk(b"{\"a\":"))[..10],
            &[1, MANY, 0, 0, 0, 0, 0, 0, 0, 0]
        );
        assert_eq!(
            &stream.feed(&chunk(b"1}\n"))[..10],
            &[1, MANY, 1, 0, 0, 0, 0, 0, 0, 0]
        );
        assert_eq!(
            &stream.end()[..10],
            &[1, MANY | 0x80, 0, 0, 0, 0, 0, 0, 0, 0]
        );
        let closed = stream.end();
        assert_eq!(
            &closed[..11],
            &[1, MANY | 0x80, 1, 0, 0, 0, 0, 0, 0, 0, STREAM_CLOSED]
        );
    }
}
