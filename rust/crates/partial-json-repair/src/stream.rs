//! Values out of a stream of chunks, each delivered by the chunk that completed it.
//!
//! **The core takes chunks by PUSH, never by async iteration.** `feed` and `end` are the whole
//! machine; async sources, web streams and cancellation are wrappers over them. A `no_std` core
//! with one host's concurrency model in its middle would be the same mistake as one with that
//! host's calling convention there — and the push form is what every wrapper can be written from,
//! while the reverse does not hold.
//!
//! **Nothing here is a second parser.** A stream holds the text of the value still arriving, and the
//! reader every whole-input verb uses reads it (`held`), so values, spans and reports come out
//! shaped one way.

use crate::AzaJsonDocument;
use crate::options::{
    AzaJsonFragmentedParser, AzaJsonParser, AzaJsonSelectedParser, AzaJsonSourceFragmentedParser,
};
use crate::outcome::{
    AzaJsonFragment, AzaJsonMatch, AzaJsonOutcome, AzaJsonParseFailure, AzaJsonSourceFragment,
};
use crate::parse::AzaJsonAsChunk;
#[cfg(feature = "select")]
use crate::yy::recover::Delivery;
use alloc::borrow::Cow;
use alloc::boxed::Box;

mod changes;
pub(crate) use changes::{News, Open};
#[cfg(feature = "normalize-json")]
mod decode;
mod encoding;
#[cfg(feature = "normalize-json")]
pub(crate) use decode::decode_unfinished;
mod driver;
mod fragments;
#[cfg(feature = "select")]
pub(crate) use fragments::flowed;
mod held;
#[cfg(feature = "select")]
pub(crate) use held::WholeAsStream;
mod input;
#[cfg(feature = "report")]
mod metrics;
mod open_view;
#[cfg(feature = "boundary")]
pub(crate) mod operation;
#[cfg(feature = "boundary")]
mod operation_fragments;
#[cfg(feature = "boundary")]
#[doc(hidden)]
pub use operation_fragments::{AzaJsonFragmentOperationMode, AzaJsonFragmentStreamOperation};
#[cfg(feature = "boundary")]
mod operation_input;
#[cfg(feature = "boundary")]
mod operation_selected;
#[cfg(feature = "preview")]
mod preview;
#[cfg(all(feature = "preview", feature = "async"))]
mod preview_async;
#[cfg(all(feature = "preview", feature = "std"))]
mod preview_pacing;
#[cfg(feature = "preview")]
mod preview_push;
#[cfg(feature = "preview")]
mod preview_summary;
mod selected;
#[cfg(feature = "boundary")]
#[doc(hidden)]
pub use operation_selected::{AzaJsonSelectedOperationMode, AzaJsonSelectedStreamOperation};
#[cfg(any(feature = "boundary", feature = "preview"))]
mod stopped;
mod storage;
mod summary;
mod transport;
mod values;
mod views;

#[cfg(feature = "preview")]
pub use preview::{
    AzaJsonPreviewEvent, AzaJsonPreviewPreset, AzaJsonPreviewed, NETWORK_PREVIEW, STREAMING_PREVIEW,
};
#[cfg(all(feature = "preview", feature = "std"))]
pub use preview_pacing::AzaJsonStreamPacing;
#[cfg(all(feature = "preview", feature = "std", feature = "async"))]
pub use preview_pacing::AzaJsonTimedPreviews;
#[cfg(feature = "preview")]
pub use preview_push::AzaJsonPreviews;
pub use summary::{AzaJsonStreamEvent, AzaJsonStreamSummary, AzaJsonSummarized};
#[cfg(all(feature = "serde", feature = "std"))]
pub(crate) use transport::recover_source_tail;

#[cfg(feature = "schema")]
pub use changes::AzaJsonPartialChange;
pub use changes::{AzaJsonChange, AzaJsonChangeKind};
pub use open_view::{AzaJsonOpenArray, AzaJsonOpenNode, AzaJsonOpenObject, AzaJsonOpenView};
pub use transport::{
    AzaJsonOwnedStreamItem, AzaJsonParsedStream, AzaJsonStreamFailure, parse_stream,
};
#[cfg(feature = "async")]
pub use transport::{AzaJsonParsedAsyncStream, parse_stream_async};
pub use views::{
    AzaJsonSelectedSnapshot, AzaJsonSelectedViewResult, AzaJsonSnapshot, AzaJsonViewFailure,
    AzaJsonViewResult, AzaJsonViewSnapshot,
};
use views::{ViewedSelectedStream, ViewedStream};

/// One value a stream produced, with the same shape a whole-input parse gives.
pub type AzaJsonStreamItem<'a> = AzaJsonOutcome<'a, AzaJsonDocument<'a>, AzaJsonParseFailure<'a>>;

/// One selected value a stream produced.
/// A failure recovers the matches read before it, as a selected success answers matches.
pub type AzaJsonSelectedStreamItem<'a> = AzaJsonOutcome<
    'a,
    AzaJsonMatch<'a, AzaJsonDocument<'a>>,
    AzaJsonParseFailure<'a, alloc::vec::Vec<AzaJsonMatch<'a, AzaJsonDocument<'a>>>>,
>;

/// One selected scalar fragment a stream produced.
/// A failure recovers the matches, as a selected stream does; fragments hand every selected scalar
/// out as it is read, so none remain to recover.
///
/// Only its text may be lent, until the stream's next call: `item.map(|piece| piece.map(AzaJsonFragment::into_owned))` keeps it.
pub type AzaJsonFragmentStreamItem<'a> = AzaJsonOutcome<
    'static,
    AzaJsonFragment<'a>,
    AzaJsonParseFailure<'static, alloc::vec::Vec<AzaJsonMatch<'static, AzaJsonDocument<'static>>>>,
>;

/// One piece of a selected scalar's original spelling a stream produced, its text lent as that of
/// [`AzaJsonFragmentStreamItem`] is.
pub type AzaJsonSourceFragmentStreamItem<'a> = AzaJsonOutcome<
    'static,
    AzaJsonSourceFragment<'a>,
    AzaJsonParseFailure<'static, alloc::vec::Vec<AzaJsonMatch<'static, AzaJsonDocument<'static>>>>,
>;

/// Source fragments share the decoded-fragment stream; only the start's type leaves the item.
fn sourced(item: AzaJsonFragmentStreamItem<'_>) -> AzaJsonSourceFragmentStreamItem<'_> {
    item.map(|success| success.map(AzaJsonSourceFragment::from))
}

/// Completion and stopped processing differ even after their source storage is released.
/// Abandonment suppresses terminal delivery; it must not later look like source exhaustion.
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
enum EndState {
    #[default]
    Open,
    Complete,
    Stopped,
    Abandoned,
}

/// Reads JSON out of chunks as they arrive.
///
/// Completed prefixes are released; positions remain local to the original source chunk.
///
/// Results own their contents. Each lazy drain borrows the stream mutably until it finishes,
/// so another chunk cannot replace input that the active drain still needs.
///
/// The read cannot borrow the buffer ACROSS chunks, because appending may move it. So its state is
/// detached at each boundary and goes on over the held text next time. Three alternatives
/// were rejected: rescanning per chunk is quadratic on a real stream, a self-referential buffer
/// needs `unsafe`, which this workspace forbids, and an owning-reference crate is a dependency the
/// core is ruled not to have.
pub struct ValueStream {
    /// Public streams own settings so a parser borrow never spreads into the caller's structures.
    /// Only private one-shot decoding may borrow immutable defaults; it never uses schema caching.
    parser: Cow<'static, AzaJsonParser>,
    /// The text of the value still arriving, and what reads it. `None` while another reader takes
    /// the input (`unread`), where `invalid` says so, and once the stream closed.
    held: Option<Box<held::HeldText>>,
    /// Settings that cannot be read by. The failure is said once, before any input is looked at.
    invalid: Option<AzaJsonParseFailure<'static, ()>>,
    /// How many values the stream has delivered. Lines whose matches leave as one batch all count when
    /// that batch is taken. Continues the value index across chunks, because a
    /// consumer that rendered value 0 two chunks ago still needs to know which value a repair names.
    delivered: usize,
    end_state: EndState,
    /// What the held text cost, once it is gone.
    #[cfg(feature = "report")]
    metrics: Option<Box<crate::AzaJsonBufferMetrics>>,
}

/// Reads selected matches from text chunks as they arrive.
pub struct SelectedStream {
    stream: ValueStream,
    selectors: usize,
    occurrences: bool,
}

/// Reads selected scalar contents without retaining the complete scalar values.
pub struct FragmentStream {
    stream: ValueStream,
    selectors: usize,
}

impl Default for ValueStream {
    /// A stream under the shipped defaults, so the common case needs no setup.
    fn default() -> Self {
        Self::reading(Cow::Borrowed(&crate::options::DEFAULTS))
    }
}

/// What a summary tells of a stream: how many values were recognised, refused ones included, and
/// how it ended.
#[derive(Clone, Copy)]
struct Account {
    roots: usize,
    end_state: EndState,
}

impl ValueStream {
    fn account(&self) -> Account {
        Account {
            roots: self.delivered,
            end_state: self.end_state,
        }
    }

    fn is_closed(&self) -> bool {
        self.end_state != EndState::Open
    }

    /// A stream reading text chunks under `parser`.
    #[must_use]
    pub fn new(parser: AzaJsonParser) -> Self {
        Self::reading(Cow::Owned(parser))
    }

    fn reading(parser: Cow<'static, AzaJsonParser>) -> Self {
        let mut stream = Self::unread(parser);
        stream.hold();
        stream
    }

    /// A stream another reader takes the input of first, or whose parts a selection names.
    fn unread(parser: Cow<'static, AzaJsonParser>) -> Self {
        Self {
            parser,
            held: None,
            invalid: None,
            delivered: 0,
            end_state: EndState::Open,
            #[cfg(feature = "report")]
            metrics: None,
        }
    }

    /// Reads the input from here on, unless it does already.
    fn hold(&mut self) {
        if self.held.is_none() && self.valid() {
            self.held = Some(held::HeldText::new(&self.parser));
        }
    }

    /// Whether the stream is open and its settings can be read by; else the failure waits to be
    /// said.
    fn valid(&mut self) -> bool {
        if self.invalid.is_none() && !self.is_closed() {
            self.invalid = self
                .parser
                .invalid()
                .map(|failure| failure.with_recovered(None));
        }
        self.invalid.is_none() && !self.is_closed()
    }

    /// Stops the stream and releases retained input. Repeated calls have no further effect.
    pub fn close(&mut self) {
        values::close(self, EndState::Abandoned);
    }

    /// The caller asks for views of the open root.
    #[cfg_attr(
        not(feature = "select"),
        expect(clippy::unused_self, reason = "only what is selected is let go")
    )]
    fn enable_views(&mut self) {
        #[cfg(feature = "select")]
        if let Some(held) = &mut self.held {
            held.keep_all();
        }
    }

    /// The open root read as if complete, else a finished root still held, with its completion
    /// positioned in the caller's chunks: what a preview, a released view or a one-shot decode shows.
    #[cfg(any(feature = "boundary", feature = "preview", feature = "normalize-json"))]
    fn open_reading(
        &mut self,
    ) -> Option<(AzaJsonDocument<'static>, crate::outcome::AzaJsonCompletion)> {
        let value = held::look(self)?.value.clone();
        Some((value, self.held.as_ref()?.completion()?))
    }

    /// Whether a finished root is held undelivered: a view shows it now, without waiting.
    #[cfg(feature = "preview")]
    fn holds_root(&self) -> bool {
        held::holds_root(self)
    }

    /// The refusal or limit standing over the open or shown root, if any.
    fn standing(&self) -> Option<&crate::AzaJsonParseFailure<'static, ()>> {
        self.held.as_ref()?.standing()
    }
}

impl SelectedStream {
    /// A stream carrying the selectors already compiled by `parser`.
    #[must_use]
    pub fn new(mut parser: AzaJsonSelectedParser) -> Self {
        // A whole-input stop must not suppress later matches on a stream.
        parser.selection.stop_when_matched = false;
        let occurrences = parser.occurrences;
        let selectors = parser.selection.selectors;
        let mut stream = ValueStream::unread(Cow::Owned(parser.parser.clone()));
        #[cfg(feature = "select")]
        if occurrences {
            held::hold_picked(&mut stream, &parser);
        } else {
            held::hold_selected(&mut stream, &parser);
        }
        // Occurrences keep the paths of a whole read, where a comma joins two values into a list.
        if !occurrences
            && views::settles_at_its_closer(&stream.parser)
            && let Some(held) = &mut stream.held
        {
            held.keep_apart();
        }
        Self {
            stream,
            selectors,
            occurrences,
        }
    }

    fn account(&self) -> Account {
        self.stream.account()
    }

    /// Delivers selected source occurrences as soon as they close, before ancestor finality.
    #[must_use]
    pub fn occurrences(mut self) -> Self {
        self.occurrences = true;
        #[cfg(feature = "select")]
        held::hand_out_parts(&mut self.stream);
        self
    }

    /// Enables pull-based borrowed views of selected matches.
    #[must_use]
    pub fn viewed(self) -> ViewedSelectedStream {
        ViewedSelectedStream::new(self)
    }

    /// Stops the stream and releases retained input. Repeated calls have no further effect.
    pub fn close(&mut self) {
        self.stream.close();
    }
}

impl AzaJsonSelectedParser {
    /// Creates a manual selected stream from this validated parser configuration.
    #[must_use]
    pub fn stream_parser(&self) -> AzaJsonStreamParser<AzaJsonMatches> {
        AzaJsonStreamParser(SelectedStream::new(self.clone()))
    }
}

impl FragmentStream {
    /// A stream carrying validated selectors in scalar-fragment mode.
    #[must_use]
    pub fn new(mut parser: AzaJsonFragmentedParser) -> Self {
        // A whole-input stop must not suppress later matches on a stream.
        parser.selection.stop_when_matched = false;
        let selectors = parser.selection.selectors;
        let mut stream = ValueStream::unread(Cow::Owned(parser.parser));
        #[cfg(feature = "select")]
        held::hold_parts(
            &mut stream,
            &parser.selection,
            if parser.sourcing {
                Delivery::Source
            } else {
                Delivery::Text
            },
        );
        Self { stream, selectors }
    }

    /// Stops the stream and releases retained input. Repeated calls have no further effect.
    pub fn close(&mut self) {
        self.stream.close();
    }
}

impl AzaJsonFragmentedParser {
    /// Creates a manual scalar-fragment stream.
    #[must_use]
    pub fn stream_parser(&self) -> AzaJsonStreamParser<AzaJsonFragments> {
        AzaJsonStreamParser(FragmentStream::new(self.clone()))
    }
}

impl AzaJsonSourceFragmentedParser {
    /// Creates a manual stream of selected scalars' original spelling.
    #[must_use]
    pub fn stream_parser(&self) -> AzaJsonStreamParser<AzaJsonSourceFragments> {
        AzaJsonStreamParser(FragmentStream::new(self.0.clone()))
    }
}

mod sealed {
    pub trait Sealed {}

    /// The one action every mode shares, so `close` is written once.
    pub trait Close {
        fn close(&mut self);
    }

    #[cfg(feature = "report")]
    pub trait Measured {
        fn enable_metrics(&mut self);
        fn metrics(&self) -> Option<&crate::AzaJsonBufferMetrics>;
    }
}

macro_rules! close {
    ($($state:ty),*) => {$(
        impl sealed::Close for $state {
            fn close(&mut self) {
                <$state>::close(self);
            }
        }
    )*};
}
close!(
    ValueStream,
    SelectedStream,
    FragmentStream,
    ViewedStream,
    ViewedSelectedStream
);

/// What a [`AzaJsonStreamParser`] delivers, fixed by its type so that a call the mode cannot answer does
/// not compile: a snapshot exists only under [`AzaJsonViewed`], and matches only from a selecting parser.
/// One generic stream instead of a type per combination keeps one door per job as features grow.
pub trait AzaJsonStreamMode: sealed::Sealed {
    /// The stream state behind this mode; not nameable outside the crate.
    #[doc(hidden)]
    type State;
}

/// Whole values, each delivered by the chunk that completes it.
pub struct AzaJsonValues;
/// Selected matches, from a parser carrying selectors.
pub struct AzaJsonMatches;
/// Selected scalar contents as they are read, without keeping whole scalars.
pub struct AzaJsonFragments;
/// Selected scalars' original spelling as it is read, quotes and escapes kept.
pub struct AzaJsonSourceFragments;
/// The inner mode plus pull-based borrowed views of the value still being written.
pub struct AzaJsonViewed<M>(core::marker::PhantomData<M>);

impl sealed::Sealed for AzaJsonValues {}
impl sealed::Sealed for AzaJsonMatches {}
impl sealed::Sealed for AzaJsonFragments {}
impl sealed::Sealed for AzaJsonSourceFragments {}
impl sealed::Sealed for AzaJsonViewed<AzaJsonValues> {}
impl sealed::Sealed for AzaJsonViewed<AzaJsonMatches> {}
// A plain value stream only holds its text until a value ends and reads it then, once (`held`). A
// viewed one shares the state and reads as the text arrives (`ViewedStream::viewed`).
impl AzaJsonStreamMode for AzaJsonValues {
    type State = ViewedStream;
}
impl AzaJsonStreamMode for AzaJsonMatches {
    type State = SelectedStream;
}
impl AzaJsonStreamMode for AzaJsonFragments {
    type State = FragmentStream;
}
impl AzaJsonStreamMode for AzaJsonSourceFragments {
    type State = FragmentStream;
}
impl AzaJsonStreamMode for AzaJsonViewed<AzaJsonValues> {
    type State = ViewedStream;
}
impl AzaJsonStreamMode for AzaJsonViewed<AzaJsonMatches> {
    type State = ViewedSelectedStream;
}

/// Reads JSON out of chunks as they arrive; `M` fixes what it delivers.
///
/// Results own their contents, and each lazy drain borrows the stream mutably until it finishes,
/// so another chunk cannot replace input that the active drain still needs. Completed prefixes
/// are released; positions stay local to the original source chunk.
///
/// A view exists only once asked for:
///
/// ```
/// let mut stream = partial_json_repair::AzaJsonStreamParser::default().viewed();
/// let _ = stream.feed(r#"{"a":"b"#).count();
/// assert!(stream.view().is_ok());
/// ```
///
/// ```compile_fail,E0599
/// let mut stream = partial_json_repair::AzaJsonStreamParser::default();
/// let _ = stream.view(); // no `view` without `.viewed()`
/// ```
///
// Selection exists only with `select`; without it the compile_fail recipe would fail for the
// wrong reason and pass.
#[cfg_attr(
    feature = "select",
    doc = r##"
Fragment delivery is a stream mode; whole-input verbs do not take it:

```
use partial_json_repair::{AzaJsonParser, AzaJsonPathSegment};
let fragments = AzaJsonParser::default()
    .select(vec![vec![AzaJsonPathSegment::Key("a".into())]])?
    .fragments()?;
let _ = fragments.stream_parser().feed(r#"{"a":"b"#).count();
# Ok::<(), partial_json_repair::AzaJsonSelectorFailure>(())
```

```compile_fail,E0599
use partial_json_repair::{AzaJsonParser, AzaJsonPathSegment};
let fragments = AzaJsonParser::default()
    .select(vec![vec![AzaJsonPathSegment::Key("a".into())]])?
    .fragments()?;
let _ = fragments.parse(r#"{"a":"b"}"#); // no whole-input verb in fragment mode
# Ok::<(), partial_json_repair::AzaJsonSelectorFailure>(())
```"##
)]
pub struct AzaJsonStreamParser<M: AzaJsonStreamMode = AzaJsonValues>(M::State);

impl Default for AzaJsonStreamParser<AzaJsonValues> {
    /// A stream under the shipped defaults, so the common case needs no setup.
    fn default() -> Self {
        Self(ViewedStream::of_values(ValueStream::default()))
    }
}

impl AzaJsonStreamParser<AzaJsonValues> {
    /// Hidden read blocks must not become a second source-position history in typed readers.
    #[cfg(all(feature = "serde", feature = "std"))]
    pub(crate) fn reader(parser: AzaJsonParser) -> Self {
        let mut stream = ValueStream::new(parser);
        if let Some(held) = &mut stream.held {
            held.hold_records();
        }
        Self(ViewedStream::new(stream))
    }

    #[cfg(all(feature = "serde", feature = "std"))]
    pub(crate) fn initial_failure(&mut self) -> Option<AzaJsonStreamItem<'static>> {
        // Typed Read adapters can fetch a block before their first feed. Deliver invalid options
        // through the same terminal cursor before that I/O, without probing a valid stream.
        if self.0.stream().invalid.is_some() {
            self.0.end().next()
        } else {
            None
        }
    }

    /// A stream reading whole values under `parser`.
    #[must_use]
    pub fn new(parser: AzaJsonParser) -> Self {
        Self(ViewedStream::of_values(ValueStream::new(parser)))
    }

    /// Adds borrowed views of the value still being written. Ask for them before the first feed:
    /// the stream then keeps its reading between views. Of the values delivered before, none is shown.
    #[must_use]
    pub fn viewed(self) -> AzaJsonStreamParser<AzaJsonViewed<AzaJsonValues>> {
        AzaJsonStreamParser(self.0.shown())
    }

    /// Yields the values this chunk completes. An object or list leaves with its closer, so
    /// `{..},{..}` comes as two values, however the text is cut into chunks. An object whose
    /// structure is damaged may have closed too early, so it waits for the token behind it. Where the settings ask
    /// for more than values (a report, locations, a key policy), it waits for the byte behind it,
    /// and a comma there makes it the first item of a list, as in whole input.
    pub fn feed<'a, C: AzaJsonAsChunk + 'a>(
        &'a mut self,
        chunk: C,
    ) -> impl Iterator<Item = AzaJsonStreamItem<'static>> + 'a {
        self.0.feed(chunk)
    }

    /// Ends the source and yields what remains, recovered.
    pub fn end(&mut self) -> impl Iterator<Item = AzaJsonStreamItem<'static>> + '_ {
        self.0.end()
    }
}

impl AzaJsonStreamParser<AzaJsonMatches> {
    /// Delivers selected source occurrences as soon as they close, before ancestor finality.
    #[must_use]
    pub fn occurrences(self) -> Self {
        Self(self.0.occurrences())
    }

    /// Adds borrowed views of selected matches.
    #[must_use]
    pub fn viewed(self) -> AzaJsonStreamParser<AzaJsonViewed<AzaJsonMatches>> {
        AzaJsonStreamParser(self.0.viewed())
    }

    /// Yields the matches this chunk completes.
    pub fn feed<'a, C: AzaJsonAsChunk + 'a>(
        &'a mut self,
        chunk: C,
    ) -> impl Iterator<Item = AzaJsonSelectedStreamItem<'static>> + 'a {
        self.0.feed(chunk)
    }

    /// Ends the source and yields the remaining matches, recovered.
    pub fn end(&mut self) -> impl Iterator<Item = AzaJsonSelectedStreamItem<'static>> + '_ {
        self.0.end()
    }
}

impl AzaJsonStreamParser<AzaJsonFragments> {
    /// Yields the scalar fragments this chunk reads.
    ///
    /// The text of a piece may be lent from what the stream holds, so showing it copies nothing.
    /// `into_owned` keeps it past the next call.
    pub fn feed<'a, C: AzaJsonAsChunk>(
        &'a mut self,
        chunk: C,
    ) -> impl Iterator<Item = AzaJsonFragmentStreamItem<'a>> {
        self.0.feed(chunk)
    }

    /// Ends the source and yields the remaining fragments.
    pub fn end(&mut self) -> impl Iterator<Item = AzaJsonFragmentStreamItem<'static>> + '_ {
        self.0.end()
    }
}

impl AzaJsonStreamParser<AzaJsonSourceFragments> {
    /// Yields the source pieces this chunk settles, their text lent as that of decoded fragments.
    pub fn feed<'a, C: AzaJsonAsChunk>(
        &'a mut self,
        chunk: C,
    ) -> impl Iterator<Item = AzaJsonSourceFragmentStreamItem<'a>> {
        self.0.feed(chunk).map(sourced)
    }

    /// Ends the source and yields the remaining pieces.
    pub fn end(&mut self) -> impl Iterator<Item = AzaJsonSourceFragmentStreamItem<'static>> + '_ {
        self.0.end().map(sourced)
    }
}

impl AzaJsonStreamParser<AzaJsonViewed<AzaJsonValues>> {
    /// Yields the values this chunk completes, remembering the last for [`Self::view`].
    pub fn feed<'a, C: AzaJsonAsChunk + 'a>(
        &'a mut self,
        chunk: C,
    ) -> impl Iterator<Item = AzaJsonStreamItem<'static>> + 'a {
        self.0.feed(chunk)
    }

    /// Ends the source and yields what remains, recovered.
    pub fn end(&mut self) -> impl Iterator<Item = AzaJsonStreamItem<'static>> + '_ {
        self.0.end()
    }

    /// The open root, otherwise the last root delivered, without retaining history.
    ///
    /// # Errors
    /// A failed stream returns its failure with the recovery it still holds.
    pub fn view(&mut self) -> AzaJsonViewResult<'_> {
        self.0.view()
    }

    /// What changed in the value [`Self::view`] shows since this was last called: text a string
    /// gained, new members and items, objects and lists that ended. Call it after each `feed` to
    /// redraw only that.
    ///
    /// The first call tells the whole value, and so does the first behind damage that later text had
    /// read another way, or behind a value's end ([`AzaJsonChangeKind::Whole`]). A failure is told by
    /// `view` and by the drain.
    pub fn changes(&mut self) -> impl Iterator<Item = AzaJsonChange<'_>> {
        self.0.changes()
    }

    /// [`Self::changes`] read against a schema: for each change the one node of the partial
    /// (`AzaJsonParser::project_partial`) to draw again and where it stands, so a screen showing a
    /// typed reply while it arrives pays for what a token changed, not for every field.
    ///
    /// Both calls tell what is new since either was last called: use one of them on a stream.
    #[cfg(feature = "schema")]
    pub fn partial_changes<'v>(
        &'v mut self,
        schema: &'v crate::AzaJsonSchemaReading,
    ) -> impl Iterator<Item = AzaJsonPartialChange<'v>> {
        self.0.partial_changes(schema)
    }

    /// The open root borrowed instead of copied: O(depth) to build, so rendering on every chunk
    /// costs what is read, not everything received. Same value as [`Self::view`]; failures and the
    /// last delivered root come only from `view`.
    ///
    /// Takes `&mut self`: the last [`Self::view`] shares the parser's Document, and reading the
    /// open root first takes it back (a move unless the caller kept a clone of that view).
    #[must_use]
    pub fn open_view(&mut self) -> Option<AzaJsonOpenView<'_>> {
        self.0.open_view()
    }
}

impl AzaJsonStreamParser<AzaJsonViewed<AzaJsonMatches>> {
    /// Yields the matches this chunk completes.
    pub fn feed<'a, C: AzaJsonAsChunk + 'a>(
        &'a mut self,
        chunk: C,
    ) -> impl Iterator<Item = AzaJsonSelectedStreamItem<'static>> + 'a {
        self.0.feed(chunk)
    }

    /// Ends the source and yields the remaining matches, recovered.
    pub fn end(&mut self) -> impl Iterator<Item = AzaJsonSelectedStreamItem<'static>> + '_ {
        self.0.end()
    }

    /// Held matches plus the single selected container still being assembled.
    ///
    /// # Errors
    /// A failed stream returns its failure with the recovery it still holds.
    pub fn view(&mut self) -> AzaJsonSelectedViewResult<'_> {
        self.0.view()
    }
}

impl<M: AzaJsonStreamMode> AzaJsonStreamParser<M>
where
    M::State: sealed::Close,
{
    /// Stops the stream and releases retained input. Repeated calls have no further effect.
    pub fn close(&mut self) {
        sealed::Close::close(&mut self.0);
    }
}
