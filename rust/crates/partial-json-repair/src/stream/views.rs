//! Pull-based snapshots whose borrow prevents the stream from changing underneath them.

use super::changes::Changes;
#[cfg(feature = "schema")]
use super::changes::PartialChanges;
use super::selected::SelectedDrain;
use super::values::{self, Cursor};
use super::{Account, AzaJsonSelectedStreamItem, AzaJsonStreamItem, SelectedStream, ValueStream};
use crate::AzaJson;
use crate::AzaJsonDocument;
use crate::outcome::{AzaJsonCompletion, AzaJsonMatch, AzaJsonParseFailure};
use crate::parse::AzaJsonAsChunk;

#[cfg(feature = "boundary")]
impl super::stopped::Stop for ViewedStream {
    fn next_value_index(&self) -> usize {
        self.stream.delivered
    }
    fn closed(&self) -> bool {
        super::stopped::Stop::closed(&self.stream)
    }
    fn stop(&mut self) -> crate::AzaJsonCancelled<'static> {
        super::stopped::Stop::stop(&mut self.stream)
    }
}

#[cfg(feature = "boundary")]
impl super::stopped::Stop for ViewedSelectedStream {
    fn next_value_index(&self) -> usize {
        self.stream.stream.delivered
    }
    fn closed(&self) -> bool {
        super::stopped::Stop::closed(&self.stream)
    }
    fn stop(&mut self) -> crate::AzaJsonCancelled<'static> {
        super::stopped::Stop::stop(&mut self.stream)
    }
}

#[cfg(feature = "report")]
impl super::sealed::Measured for ViewedStream {
    fn enable_metrics(&mut self) {
        self.stream.enable_metrics();
    }
    fn metrics(&self) -> Option<&crate::AzaJsonBufferMetrics> {
        self.stream.metrics()
    }
}

#[cfg(feature = "report")]
impl super::sealed::Measured for ViewedSelectedStream {
    fn enable_metrics(&mut self) {
        self.stream.enable_metrics();
    }
    fn metrics(&self) -> Option<&crate::AzaJsonBufferMetrics> {
        self.stream.metrics()
    }
}

/// One root as it stood when [`ViewedStream::view`] was called.
#[derive(Clone, Debug, PartialEq)]
pub struct AzaJsonSnapshot<T> {
    /// Recovered content available at the time of the call.
    pub value: T,
    /// Zero-based recognized-root index.
    pub value_index: usize,
    /// Whether the source finished this root (a delivered root the end of input cut stays
    /// unfinished) and which limits cut it, as an outcome's completion reports them.
    pub completion: AzaJsonCompletion,
}

impl<T> AzaJsonSnapshot<T> {
    /// The view of a delivered root, unfinished exactly when the source ended inside it: a root
    /// closed at the end of input keeps its cut, as its outcome does.
    fn of(value: T, value_index: usize, completion: Option<&AzaJsonCompletion>) -> Self {
        Self {
            value,
            value_index,
            completion: completion.cloned().unwrap_or_default(),
        }
    }
}

/// One root as it stood when [`ViewedStream::view`] was called, borrowed from the stream.
#[derive(Clone, Debug, PartialEq)]
pub struct AzaJsonViewSnapshot<'v> {
    /// Recovered content available at the time of the call.
    pub value: AzaJson<'v>,
    /// Zero-based recognized-root index.
    pub value_index: usize,
    /// Where the completion comes from; read through [`Self::completion`].
    completion: ViewCompletion<'v>,
    /// The Document the value is the root of.
    document: &'v AzaJsonDocument<'static>,
}

/// A view's completion: one the reader told, or worked out only when a caller reads it, since one that
/// shows the value never does.
#[derive(Clone, Copy)]
enum ViewCompletion<'v> {
    Held(&'v AzaJsonCompletion),
    /// The value grew since recovery read it.
    Grown(
        &'v super::held::HeldText,
        &'v core::cell::OnceCell<Told>,
        usize,
    ),
}

/// What a view told of its end. While the stream stays in one string, nothing of it changes.
struct Told {
    completion: AzaJsonCompletion,
    value_index: usize,
    string: Option<usize>,
    /// Which node a gain of that string draws ([`Self::partial_changes`](ViewedStream)).
    #[cfg(feature = "schema")]
    drawn: core::cell::OnceCell<super::changes::Drawn>,
}

impl Told {
    fn of(held: &super::held::HeldText, value_index: usize) -> Self {
        Self {
            completion: held.completion().unwrap_or_default(),
            value_index,
            string: held.in_string(),
            #[cfg(feature = "schema")]
            drawn: core::cell::OnceCell::new(),
        }
    }
}

impl<'v> ViewCompletion<'v> {
    fn get(self) -> &'v AzaJsonCompletion {
        match self {
            Self::Held(completion) => completion,
            Self::Grown(held, told, value_index) => {
                let told = told.get_or_init(|| Told::of(held, value_index));
                &told.completion
            }
        }
    }
}

impl core::fmt::Debug for ViewCompletion<'_> {
    fn fmt(&self, f: &mut core::fmt::Formatter<'_>) -> core::fmt::Result {
        self.get().fmt(f)
    }
}

impl PartialEq for ViewCompletion<'_> {
    fn eq(&self, other: &Self) -> bool {
        self.get() == other.get()
    }
}

impl<'v> AzaJsonViewSnapshot<'v> {
    /// As [`AzaJsonSnapshot::completion`]: where the source ended inside the value and which
    /// limits cut it.
    #[must_use]
    pub fn completion(&self) -> &'v AzaJsonCompletion {
        self.completion.get()
    }

    /// The Document the value is the root of, for a caller who keeps or hands on Documents.
    #[must_use]
    pub fn document(&self) -> &'v AzaJsonDocument<'static> {
        self.document
    }

    /// An owned copy that outlives the stream's next call.
    #[must_use]
    pub fn detach(&self) -> AzaJsonSnapshot<AzaJsonDocument<'static>> {
        AzaJsonSnapshot {
            value: self.document.clone(),
            value_index: self.value_index,
            completion: self.completion().clone(),
        }
    }
}

/// Recovery route's held snapshot, lent as a view.
fn lend<'v>(snapshot: &'v AzaJsonSnapshot<AzaJsonDocument<'static>>) -> AzaJsonViewSnapshot<'v> {
    AzaJsonViewSnapshot {
        value: snapshot.value.root(),
        value_index: snapshot.value_index,
        completion: ViewCompletion::Held(&snapshot.completion),
        document: &snapshot.value,
    }
}

/// Whether an object or list can be handed over at its closer: no report of it has to name what only
/// the text behind it tells.
pub(super) fn settles_at_its_closer(parser: &crate::AzaJsonParser) -> bool {
    !parser.diagnostics.reporting()
}

/// A chunk that is one whole undamaged object or list, read where it stands, its text, and how many
/// lines and units that takes ([`partial_json_repair_kernels::lines_and_units`]).
fn whole_root<'c>(
    parser: &crate::AzaJsonParser,
    chunk: crate::parse::AzaJsonChunk<'c>,
) -> Option<(AzaJsonStreamItem<'static>, &'c str, (usize, usize))> {
    let bytes = match chunk {
        crate::parse::AzaJsonChunk::Text(text) => text.as_bytes(),
        crate::parse::AzaJsonChunk::Bytes(bytes) => bytes,
        crate::parse::AzaJsonChunk::Utf16(_) => return None,
    };
    let first = bytes
        .iter()
        .find(|byte| !matches!(byte, b' ' | b'\t' | b'\n' | b'\r'))?;
    let closer = match first {
        b'{' => b'}',
        b'[' => b']',
        _ => return None,
    };
    // One that stops inside the value would be read here for nothing, and only the held text tells where
    // in the stream it stands.
    let value = bytes.trim_ascii_end();
    if parser.locations || value.last() != Some(&closer) {
        return None;
    }
    // A fence behind a lone carriage return begins no line, which only the held text shows.
    let behind = &bytes[value.len()..];
    if behind.contains(&b'\r') && !behind.contains(&b'\n') {
        return None;
    }
    let (text, place) = match chunk {
        crate::parse::AzaJsonChunk::Text(text) => (text, None),
        _ => partial_json_repair_kernels::text_lines_and_units(bytes)
            .map(|(text, place)| (text, Some(place)))?,
    };
    let success = crate::parse::StreamValues::whole(parser, text, false)?;
    let place = place.unwrap_or_else(|| partial_json_repair_kernels::lines_and_units(bytes));
    Some((Ok(success), text, place))
}

/// A viewed stream's current root, or its stopped/refused outcome.
pub type AzaJsonViewResult<'v> =
    Result<Option<AzaJsonViewSnapshot<'v>>, AzaJsonViewFailure<'v, AzaJsonViewSnapshot<'v>>>;

/// Snapshot shape for a stream configured with selectors.
pub type AzaJsonSelectedSnapshot =
    AzaJsonSnapshot<alloc::vec::Vec<AzaJsonMatch<'static, AzaJsonDocument<'static>>>>;

/// Borrowed selected view or its stopped/refused outcome.
pub type AzaJsonSelectedViewResult<'a> = Result<
    Option<&'a AzaJsonSelectedSnapshot>,
    AzaJsonViewFailure<'a, &'a AzaJsonSelectedSnapshot>,
>;

/// A stopped or refused root remains a failure while exposing any available view.
#[derive(Clone, Copy, Debug)]
pub struct AzaJsonViewFailure<'a, V> {
    /// The reason processing stopped, or a refusal the open value already met. It holds no value: that
    /// stands in [`Self::recovered`] alone, lent by the stream, so looking at it copies nothing. Its
    /// `context` quotes the source as far as it had arrived when the refusal was met.
    pub failure: &'a AzaJsonParseFailure<'static, ()>,
    /// The view of what was recovered, as a view without a failure shows it.
    pub recovered: Option<V>,
}

impl AzaJsonViewFailure<'_, AzaJsonViewSnapshot<'_>> {
    /// The failure with what was recovered in it, as an outcome carries it. Outlives the stream's next
    /// call.
    #[must_use]
    pub fn detach(&self) -> AzaJsonParseFailure<'static> {
        let kept = self.recovered.as_ref().map(AzaJsonViewSnapshot::detach);
        self.failure.clone().with_recovered(kept.map(recovery))
    }
}

impl AzaJsonViewFailure<'_, &AzaJsonSelectedSnapshot> {
    /// The failure with the matches so far in it. Outlives the stream's next call.
    #[must_use]
    pub fn detach(
        &self,
    ) -> AzaJsonParseFailure<
        'static,
        alloc::vec::Vec<AzaJsonMatch<'static, AzaJsonDocument<'static>>>,
    > {
        let kept = self.recovered.cloned();
        self.failure.clone().with_recovered(kept.map(recovery))
    }
}

fn recovery<T>(kept: AzaJsonSnapshot<T>) -> crate::outcome::AzaJsonRecovery<T> {
    crate::outcome::AzaJsonRecovery {
        value: kept.value,
        completion: kept.completion,
    }
}

enum ViewState<T> {
    /// Read from the open or held root; stale once the scan no longer holds it.
    Live(AzaJsonSnapshot<T>),
    /// A detached reading keeps its own completion, including an unfinished stopped prefix.
    Held(AzaJsonSnapshot<T>),
    Failed {
        failure: AzaJsonParseFailure<'static, ()>,
        recovered: Option<AzaJsonSnapshot<T>>,
    },
    /// An undelivered root a logged refusal already stands against, which the stream tells
    /// (`ValueStream::standing`). Not sticky like `Failed`: the scan may still drop the root as prose,
    /// and the view then shows no root (TypeScript `verdictAt`). `None`: the reader holds the value and
    /// lends it to each view.
    Standing(Option<AzaJsonSnapshot<T>>),
}

/// A manual stream that retains only the current root for explicit views.
pub struct ViewedStream {
    stream: ValueStream,
    state: Option<ViewState<AzaJsonDocument<'static>>>,
    /// The value delivered last, while a view shows what may only be prose behind it.
    delivered: Option<AzaJsonSnapshot<AzaJsonDocument<'static>>>,
    next_index: usize,
    /// A view may be asked for, so the value delivered last is kept for it.
    shows: bool,
    /// What the last view told of its end, where the caller asked.
    told: core::cell::OnceCell<Told>,
    /// A chunk that was one whole value, until the caller takes it. Not in the drain, which every token
    /// builds and drops.
    whole: Option<AzaJsonStreamItem<'static>>,
    /// The value [`Self::changes`] last told whole, and how much text had arrived by then: of a value
    /// that was delivered none more can.
    told_whole: Option<(usize, usize)>,
}

/// A selected stream retaining only the matches belonging to its current root.
pub struct ViewedSelectedStream {
    stream: SelectedStream,
    state: Option<ViewState<alloc::vec::Vec<AzaJsonMatch<'static, AzaJsonDocument<'static>>>>>,
    /// As [`ViewedStream::delivered`].
    delivered: Option<AzaJsonSelectedSnapshot>,
    matches: alloc::vec::Vec<AzaJsonMatch<'static, AzaJsonDocument<'static>>>,
    value_index: usize,
}

impl ViewedStream {
    pub(super) fn new(mut stream: ValueStream) -> Self {
        stream.enable_views();
        Self {
            stream,
            state: None,
            delivered: None,
            next_index: 0,
            shows: true,
            told: core::cell::OnceCell::new(),
            whole: None,
            told_whole: None,
        }
    }

    /// A stream of whole values: an object or list arrives with its closer, however the text is cut
    /// into chunks.
    pub(super) fn of_values(stream: ValueStream) -> Self {
        let mut viewed = Self {
            shows: false,
            ..Self::new(stream)
        };
        viewed.stream.hold();
        if settles_at_its_closer(&viewed.stream.parser)
            && let Some(held) = &mut viewed.stream.held
        {
            held.keep_apart();
        }
        viewed
    }

    /// The same stream for a caller who asks for views.
    pub(super) fn shown(mut self) -> Self {
        self.shows = true;
        self
    }

    /// Counts a value handed out, and keeps it for a view.
    #[inline]
    fn deliver(&mut self, item: &AzaJsonStreamItem<'static>) {
        if !self.shows && item.is_ok() {
            self.next_index += 1;
        } else {
            remember(item, &mut self.state, &mut self.next_index);
        }
    }

    /// Remembers the value a caller took last of many read at once and not all taken.
    fn remember_run(&mut self) {
        if self.shows
            && let Some(held) = &self.stream.held
            && let Some(last) = held.last_of_run(&self.stream.parser)
        {
            let index = self.next_index - 1;
            self.state = Some(ViewState::Held(AzaJsonSnapshot::of(last, index, None)));
        }
    }

    /// The stream itself, for a mode that drives it directly (previews).
    #[cfg(feature = "preview")]
    pub(super) fn into_stream(self) -> ValueStream {
        self.stream
    }

    /// The values recognised so far.
    pub(super) fn account(&self) -> Account {
        self.stream.account()
    }

    #[cfg(any(feature = "boundary", all(feature = "std", feature = "serde")))]
    pub(super) fn stream(&self) -> &ValueStream {
        &self.stream
    }

    #[cfg(feature = "boundary")]
    pub(super) fn stream_mut(&mut self) -> &mut ValueStream {
        &mut self.stream
    }

    #[cfg(feature = "boundary")]
    pub(super) fn remember(&mut self, item: &AzaJsonStreamItem<'static>) {
        remember(item, &mut self.state, &mut self.next_index);
    }

    #[cfg(feature = "boundary")]
    pub(super) fn detach(&mut self) {
        // Keep the current reading and its completion or failure after the reader is released.
        let _ = self.view();
        if matches!(self.state, None | Some(ViewState::Standing(_)))
            && let Some((value, completion)) = self.stream.open_reading()
        {
            let snapshot = AzaJsonSnapshot {
                value,
                value_index: self.next_index,
                completion,
            };
            self.state = Some(match self.stream.standing() {
                Some(failure) => ViewState::Failed {
                    failure: failure.clone(),
                    recovered: Some(snapshot),
                },
                None => ViewState::Held(snapshot),
            });
        }
    }

    /// Advances the stream lazily and remembers only roots actually delivered by this drain.
    pub fn feed<'a, C: AzaJsonAsChunk + 'a>(
        &'a mut self,
        chunk: C,
    ) -> impl Iterator<Item = AzaJsonStreamItem<'static>> + 'a {
        self.feed_drain(chunk)
    }

    /// Finishes the source and remembers the final delivered or recovered root.
    pub fn end(&mut self) -> impl Iterator<Item = AzaJsonStreamItem<'static>> + '_ {
        self.end_drain()
    }

    /// The open root (or a finished root still held), borrowed from the parser: O(depth) to build
    /// however much has arrived, so a caller rendering on every chunk pays only for what it reads.
    /// Shows exactly what [`Self::view`] would, but reports no failure and no delivered root; ask
    /// `view` for those.
    #[must_use]
    pub fn open_view(&mut self) -> Option<crate::stream::AzaJsonOpenView<'_>> {
        use crate::stream::AzaJsonOpenView;
        // A value the last view keeps would make the next read copy the document.
        release_live(&mut self.state);
        super::held::look(&mut self.stream);
        // It may have gone on into another string, and `view` asks only where it reads on itself.
        self.told.take();
        let arrived = self.stream.held.as_ref()?.arrived()?;
        let suffix = &self.stream.parser.cut_suffix;
        Some(AzaJsonOpenView::arrived(arrived, suffix))
    }

    /// Returns the open root, otherwise the last root delivered, without retaining history.
    #[inline]
    pub fn view(&mut self) -> AzaJsonViewResult<'_> {
        // Tested first and borrowed after: a borrow returned from here would outlive the call below.
        if self.only_text_came() {
            // What was told of its end still holds.
            return Ok(self.grown_view());
        }
        let grown = self.state.is_none()
            && self
                .stream
                .held
                .as_mut()
                .is_some_and(|held| held.look_grown(&self.stream.parser));
        if !grown {
            return self.view_read();
        }
        let held = self.stream.held.as_deref();
        if let Some(told) = self.told.get()
            && !(told.string.is_some()
                && told.value_index == self.next_index
                && told.string == held.and_then(super::held::HeldText::in_string))
        {
            self.told.take();
        }
        Ok(self.grown_view())
    }

    /// Whether only the open string got longer since a view looked, so that nothing has to be taken in.
    #[inline(always)]
    fn only_text_came(&self) -> bool {
        let held = self.stream.held.as_ref();
        self.state.is_none() && held.is_some_and(|held| held.takes_text())
    }

    /// The value that grows, as it stands.
    #[inline]
    fn grown_view(&self) -> Option<AzaJsonViewSnapshot<'_>> {
        let held = self.stream.held.as_deref()?;
        let arrived = held.arrived()?;
        Some(AzaJsonViewSnapshot {
            value: arrived.value.root(),
            value_index: self.next_index,
            completion: ViewCompletion::Grown(held, &self.told, self.next_index),
            document: &arrived.value,
        })
    }

    /// What [`Self::view`] shows more than at the last call.
    pub(super) fn changes(&mut self) -> Changes<'_> {
        if !self.look_grows() {
            return Changes::whole(self.newly_whole().map(|shown| shown.value));
        }
        let reads = crate::stored::Reads::of(&self.stream.parser);
        let news = self.stream.held.as_mut().and_then(|held| held.news());
        news.map_or_else(
            || Changes::whole(None),
            |(doc, news)| Changes::grown(doc, reads, news),
        )
    }

    /// [`Self::changes`] read against `schema`.
    #[cfg(feature = "schema")]
    pub(super) fn partial_changes<'v>(
        &'v mut self,
        schema: &'v crate::AzaJsonSchemaReading,
    ) -> PartialChanges<'v> {
        if !self.look_grows() {
            let shown = self.newly_whole();
            return PartialChanges::whole(
                shown.map(|shown| (shown.document(), shown.completion())),
                schema,
            );
        }
        let reads = crate::stored::Reads::of(&self.stream.parser);
        let Some(held) = self.stream.held.as_mut() else {
            return PartialChanges::whole(None, schema);
        };
        let told = (self.told).get_or_init(|| Told::of(held, self.next_index));
        match held.news() {
            Some((doc, news)) => {
                PartialChanges::grown((doc, reads), news, schema, &told.completion, &told.drawn)
            }
            None => PartialChanges::whole(None, schema),
        }
    }

    /// Takes in what arrived. Whether the value a view shows grows where it stands, so that only what
    /// is new of it has to be told.
    #[inline]
    fn look_grows(&mut self) -> bool {
        if self.only_text_came() {
            return true;
        }
        let _ = self.view();
        matches!(self.state, None | Some(ViewState::Standing(_)))
            && (self.stream.held.as_deref()).is_some_and(|held| held.has_grown())
    }

    /// What a view shows, unless [`Self::changes`] told it as it stands.
    fn newly_whole(&mut self) -> Option<AzaJsonViewSnapshot<'_>> {
        let index = match self.view() {
            Ok(shown) => shown.map(|shown| shown.value_index),
            Err(failed) => failed.recovered.map(|kept| kept.value_index),
        };
        let received = self.stream.held.as_deref().map(|held| held.received());
        let now = index.map(|index| match index < self.next_index {
            true => (index, usize::MAX),
            false => (index, received.unwrap_or(usize::MAX)),
        });
        if now.is_none() || self.told_whole == now {
            return None;
        }
        self.told_whole = now;
        match self.view() {
            Ok(shown) => shown,
            Err(failed) => failed.recovered,
        }
    }

    /// [`Self::view`] where what arrived has to be read first, or nothing is open.
    fn view_read(&mut self) -> AzaJsonViewResult<'_> {
        // A view may be requested before feed/end. Peek without consuming the failure that
        // those iteration routes still owe, and never disguise invalid settings as no data.
        // Tested first, borrowed only on the returning path: a borrow returned from one
        // branch would otherwise outlive the `&mut` reading below (NLL problem case 3).
        if self.stream.invalid.is_some() {
            let Some(failure) = &self.stream.invalid else {
                unreachable!("tested above")
            };
            return Err(AzaJsonViewFailure {
                failure,
                recovered: None,
            });
        }
        if matches!(self.state, Some(ViewState::Failed { .. })) {
            let Some(ViewState::Failed { failure, recovered }) = &self.state else {
                unreachable!("tested above")
            };
            return Err(AzaJsonViewFailure {
                failure,
                recovered: recovered.as_ref().map(lend),
            });
        }
        // A held root is finished but undelivered: still live, because the scan may yet reject it
        // as prose. Only `remember` makes a delivered root persist.
        if let Some(arrived) = super::held::look(&mut self.stream) {
            // The reader's own value is shown, never a copy: a second holder would have the next
            // read copy the document.
            // Nearly every view finds neither, and dropping nothing still costs a call.
            if self.state.is_some() || arrived.standing.is_some() {
                let standing = arrived.standing.is_some();
                let before = self.state.take();
                if let Some(ViewState::Held(delivered)) = before {
                    self.delivered = Some(delivered);
                }
                self.state = standing.then_some(ViewState::Standing(None));
            }
            if let Some(held) = &self.stream.held
                && let Some(arrived) = held.arrived()
            {
                let completion = if held.has_grown() {
                    if self.told.get().is_some() {
                        self.told.take();
                    }
                    ViewCompletion::Grown(held, &self.told, self.next_index)
                } else {
                    ViewCompletion::Held(&arrived.completion)
                };
                let view = AzaJsonViewSnapshot {
                    value: arrived.value.root(),
                    value_index: self.next_index,
                    completion,
                    document: &arrived.value,
                };
                return match &arrived.standing {
                    None => Ok(Some(view)),
                    Some(failure) => Err(AzaJsonViewFailure {
                        failure,
                        recovered: Some(view),
                    }),
                };
            }
        } else if matches!(self.state, None | Some(ViewState::Standing(_))) {
            self.state = self.delivered.take().map(ViewState::Held);
        }
        match self.state.as_ref() {
            None | Some(ViewState::Standing(_)) => Ok(None),
            Some(ViewState::Live(snapshot) | ViewState::Held(snapshot)) => Ok(Some(lend(snapshot))),
            Some(ViewState::Failed { failure, recovered }) => Err(AzaJsonViewFailure {
                failure,
                recovered: recovered.as_ref().map(lend),
            }),
        }
    }

    /// Stops parsing and releases retained source and snapshot state.
    pub fn close(&mut self) {
        self.stream.close();
        (self.state, self.delivered) = (None, None);
    }

    #[inline]
    pub(super) fn feed_drain<C: AzaJsonAsChunk>(&mut self, chunk: C) -> ViewedDrain<'_> {
        release_live(&mut self.state);
        // A token that decides nothing leaves before any drain is set up.
        if (self.stream.held.as_ref()).is_some_and(|held| held.takes_text()) {
            return self.feed_shown(chunk);
        }
        self.feed_unshown(chunk)
    }

    /// [`Self::feed_drain`] after a view that showed all there was. Apart, so that the feeds of a
    /// stream nobody looks at stay small enough to be inlined.
    #[inline(never)]
    fn feed_shown<C: AzaJsonAsChunk>(&mut self, chunk: C) -> ViewedDrain<'_> {
        if let Some(held) = &mut self.stream.held {
            if chunk.final_slice() && held.push_text(chunk.as_input()) {
                return ViewedDrain {
                    stream: self,
                    source: Source::Empty,
                };
            }
            held.settle();
        }
        self.feed_unshown(chunk)
    }

    #[inline]
    fn feed_unshown<C: AzaJsonAsChunk>(&mut self, chunk: C) -> ViewedDrain<'_> {
        if chunk.final_slice()
            && let Some(held) = &mut self.stream.held
            && held.push_open(&self.stream.parser, chunk.as_input())
        {
            let source = if held.has_more() {
                Source::Held(Cursor::queued())
            } else {
                Source::Empty
            };
            return ViewedDrain {
                stream: self,
                source,
            };
        }
        self.feed_read(chunk)
    }

    /// [`Self::feed_drain`] of a chunk that has to be looked at.
    #[inline(never)]
    fn feed_read<C: AzaJsonAsChunk>(&mut self, chunk: C) -> ViewedDrain<'_> {
        // What was open may be given up here, and another string may begin where its string did.
        self.told.take();
        // One that is a whole value does not have to be held.
        if chunk.final_slice()
            && let Some(held) = &mut self.stream.held
            && held.passes_whole(chunk.as_input().len())
            && let Some((item, text, place)) = whole_root(&self.stream.parser, chunk.as_input())
        {
            held.pass(&self.stream.parser, chunk.as_input(), text, place);
            self.stream.delivered += 1;
            self.whole = Some(item);
            return ViewedDrain {
                stream: self,
                source: Source::Whole,
            };
        }
        let source = Source::Held(Cursor::feed(&mut self.stream, &chunk));
        ViewedDrain {
            stream: self,
            source,
        }
    }

    pub(super) fn end_drain(&mut self) -> ViewedDrain<'_> {
        self.told.take();
        release_live(&mut self.state);
        ViewedDrain {
            stream: self,
            source: Source::Held(Cursor::end()),
        }
    }
}

/// Where a viewed feed's items come from.
enum Source {
    /// A feed that finished no root.
    Empty,
    Held(Cursor),
    /// The chunk was one whole value.
    Whole,
}

pub(super) struct ViewedDrain<'a> {
    stream: &'a mut ViewedStream,
    source: Source,
}

impl Drop for ViewedDrain<'_> {
    #[inline]
    fn drop(&mut self) {
        // Nearly every token finishes nothing.
        match &self.source {
            Source::Empty => {}
            Source::Held(cursor) => {
                self.stream.remember_run();
                cursor.leave(&mut self.stream.stream);
            }
            Source::Whole => self.stream.whole = None,
        }
    }
}

impl Iterator for ViewedDrain<'_> {
    type Item = AzaJsonStreamItem<'static>;

    // Expose the empty case to the consumer's loop on every token feed.
    #[inline]
    fn next(&mut self) -> Option<Self::Item> {
        if matches!(self.source, Source::Empty) {
            return None;
        }
        self.next_item()
    }
}

impl ViewedDrain<'_> {
    /// Out of line, so that a caller's loop over nothing stays a test.
    #[inline(never)]
    fn next_item(&mut self) -> Option<AzaJsonStreamItem<'static>> {
        let stream = &mut *self.stream;
        let item = match &mut self.source {
            Source::Empty => return None,
            Source::Whole => stream.whole.take()?,
            Source::Held(cursor) => {
                if let Some(held) = &mut stream.stream.held
                    && let Some(item) = held.next_of_run(&stream.stream.parser)
                {
                    stream.stream.delivered += 1;
                    // No view can be taken between two of them: the drain remembers the last one.
                    if stream.shows && held.none_waits() {
                        remember(&item, &mut stream.state, &mut stream.next_index);
                    } else {
                        stream.next_index += 1;
                    }
                    return Some(item);
                }
                cursor.advance(&mut stream.stream, values::Capture::Value)?
            }
        };
        stream.deliver(&item);
        Some(item)
    }
}

impl ViewedDrain<'_> {
    pub(super) fn account(&self) -> Account {
        self.stream.account()
    }
}

impl ViewedSelectedStream {
    #[cfg(feature = "boundary")]
    pub(super) fn selected(&self) -> &SelectedStream {
        &self.stream
    }

    #[cfg(feature = "boundary")]
    pub(super) fn selected_mut(&mut self) -> &mut SelectedStream {
        &mut self.stream
    }

    #[cfg(feature = "boundary")]
    pub(super) fn remember(
        &mut self,
        item: Option<&AzaJsonSelectedStreamItem<'static>>,
        completion: &AzaJsonCompletion,
    ) {
        if let Some(item) = item {
            remember_match(
                item,
                &mut self.matches,
                &mut self.state,
                &mut self.value_index,
            );
        } else {
            finish_matches(
                self.stream.stream.delivered,
                completion,
                &mut self.matches,
                &mut self.state,
                &mut self.value_index,
            );
        }
    }

    #[cfg(feature = "boundary")]
    pub(super) fn detach(&mut self) {
        // A stop keeps the observed prefix; releasing its reader must not erase that reading.
        let _ = self.view();
        let refused = self.stream.stream.standing().cloned();
        self.state = self.state.take().map(|state| match (state, refused) {
            (ViewState::Live(snapshot), _) => ViewState::Held(snapshot),
            (ViewState::Standing(recovered), Some(failure)) => {
                ViewState::Failed { failure, recovered }
            }
            (state, _) => state,
        });
        self.matches.clear();
    }

    pub(super) fn new(mut stream: SelectedStream) -> Self {
        stream.stream.enable_views();
        Self {
            stream,
            state: None,
            delivered: None,
            matches: alloc::vec::Vec::new(),
            value_index: 0,
        }
    }

    /// Advances selected delivery and marks the snapshot complete only when the drain exhausts.
    pub fn feed<'a, C: AzaJsonAsChunk + 'a>(
        &'a mut self,
        chunk: C,
    ) -> impl Iterator<Item = AzaJsonSelectedStreamItem<'static>> + 'a {
        self.feed_drain(chunk)
    }

    /// Finishes selected delivery and retains the final root's matches as one complete view.
    pub fn end(&mut self) -> impl Iterator<Item = AzaJsonSelectedStreamItem<'static>> + '_ {
        self.end_drain()
    }

    /// Returns held matches plus the single selected container still being assembled.
    pub fn view(&mut self) -> AzaJsonSelectedViewResult<'_> {
        if matches!(self.state, Some(ViewState::Failed { .. })) {
            return self.shown();
        }
        #[cfg(feature = "select")]
        let index = self.value_index;
        // Without `select` no such stream can be made.
        #[cfg(not(feature = "select"))]
        let index = 0;
        let shown = super::held::look(&mut self.stream.stream).map(|arrived| AzaJsonSnapshot {
            #[cfg(feature = "select")]
            value: arrived.matches.clone().collect(),
            #[cfg(not(feature = "select"))]
            value: alloc::vec::Vec::new(),
            value_index: index,
            completion: arrived.completion.clone(),
        });
        self.show(shown);
        self.shown()
    }

    /// Keeps the matches of the value still arriving as the view, or drops one that is over.
    fn show(&mut self, shown: Option<AzaJsonSelectedSnapshot>) {
        if let Some(snapshot) = shown {
            if let Some(ViewState::Held(delivered)) = self.state.take() {
                self.delivered = Some(delivered);
            }
            self.state = Some(match self.stream.stream.standing() {
                Some(_) => ViewState::Standing(Some(snapshot)),
                None => ViewState::Live(snapshot),
            });
        } else if matches!(
            self.state,
            None | Some(
                ViewState::Live(AzaJsonSnapshot {
                    completion: AzaJsonCompletion { cut: Some(_), .. },
                    ..
                }) | ViewState::Standing(_)
            )
        ) {
            self.state = self.delivered.take().map(ViewState::Held);
        }
    }

    fn shown(&self) -> AzaJsonSelectedViewResult<'_> {
        match self.state.as_ref() {
            None => Ok(None),
            Some(ViewState::Live(snapshot) | ViewState::Held(snapshot)) => Ok(Some(snapshot)),
            Some(ViewState::Failed { failure, recovered }) => Err(AzaJsonViewFailure {
                failure,
                recovered: recovered.as_ref(),
            }),
            Some(ViewState::Standing(recovered)) => match self.stream.stream.standing() {
                Some(failure) => Err(AzaJsonViewFailure {
                    failure,
                    recovered: recovered.as_ref(),
                }),
                None => Ok(recovered.as_ref()),
            },
        }
    }

    /// Stops parsing and releases retained input, matches, and snapshot state.
    pub fn close(&mut self) {
        self.stream.stream.close();
        (self.state, self.delivered) = (None, None);
        self.matches.clear();
    }

    pub(super) fn selectors(&self) -> usize {
        self.stream.selectors
    }

    pub(super) fn account(&self) -> Account {
        self.stream.stream.account()
    }

    pub(super) fn feed_drain<C: AzaJsonAsChunk>(&mut self, chunk: C) -> ViewedSelectedDrain<'_> {
        release_live(&mut self.state);
        ViewedSelectedDrain::new(
            self.stream.feed_drain(chunk),
            &mut self.matches,
            &mut self.state,
            &mut self.value_index,
        )
    }

    pub(super) fn end_drain(&mut self) -> ViewedSelectedDrain<'_> {
        release_live(&mut self.state);
        ViewedSelectedDrain::new(
            self.stream.end_drain(),
            &mut self.matches,
            &mut self.state,
            &mut self.value_index,
        )
    }
}

pub(super) struct ViewedSelectedDrain<'a> {
    inner: SelectedDrain<'a>,
    matches: &'a mut alloc::vec::Vec<AzaJsonMatch<'static, AzaJsonDocument<'static>>>,
    state:
        &'a mut Option<ViewState<alloc::vec::Vec<AzaJsonMatch<'static, AzaJsonDocument<'static>>>>>,
    value_index: &'a mut usize,
}

impl<'a> ViewedSelectedDrain<'a> {
    fn new(
        inner: SelectedDrain<'a>,
        matches: &'a mut alloc::vec::Vec<AzaJsonMatch<'static, AzaJsonDocument<'static>>>,
        state: &'a mut Option<
            ViewState<alloc::vec::Vec<AzaJsonMatch<'static, AzaJsonDocument<'static>>>>,
        >,
        value_index: &'a mut usize,
    ) -> Self {
        Self {
            inner,
            matches,
            state,
            value_index,
        }
    }

    pub(super) fn stream(&self) -> &ValueStream {
        self.inner.stream()
    }
}

impl Iterator for ViewedSelectedDrain<'_> {
    type Item = AzaJsonSelectedStreamItem<'static>;

    fn next(&mut self) -> Option<Self::Item> {
        if let Some(item) = self.inner.next() {
            remember_match(&item, self.matches, self.state, self.value_index);
            return Some(item);
        }
        finish_matches(
            self.inner.stream().delivered,
            &self.inner.delivered_completion(),
            self.matches,
            self.state,
            self.value_index,
        );
        None
    }
}

fn finish_matches(
    delivered: usize,
    completion: &AzaJsonCompletion,
    matches: &mut alloc::vec::Vec<AzaJsonMatch<'static, AzaJsonDocument<'static>>>,
    state: &mut Option<ViewState<alloc::vec::Vec<AzaJsonMatch<'static, AzaJsonDocument<'static>>>>>,
    value_index: &mut usize,
) {
    if delivered > *value_index && !matches!(state, Some(ViewState::Failed { .. })) {
        let completed = delivered - 1;
        if *value_index != completed {
            matches.clear();
        }
        *state = Some(ViewState::Held(AzaJsonSnapshot::of(
            matches.clone(),
            completed,
            Some(completion),
        )));
        matches.clear();
        *value_index = delivered;
    }
}

/// Drops a live reading before the parser writes again. A live snapshot shares the parser's
/// Document (`Builder::shared_snapshot`), so keeping it across a feed would make the first write
/// copy the whole Document: the per-view quadratic D7 removes. `view` rebuilds it from the parser
/// on demand; held and failed readings are owned outcomes and stay.
/// Drops a live view; returns its cut for the next view to reuse.
#[inline]
fn release_live<T>(state: &mut Option<ViewState<T>>) {
    if matches!(state, Some(ViewState::Live(_))) {
        *state = None;
    }
}

fn remember_match(
    item: &AzaJsonSelectedStreamItem<'static>,
    matches: &mut alloc::vec::Vec<AzaJsonMatch<'static, AzaJsonDocument<'static>>>,
    state: &mut Option<ViewState<alloc::vec::Vec<AzaJsonMatch<'static, AzaJsonDocument<'static>>>>>,
    value_index: &mut usize,
) {
    match item {
        Ok(success) => {
            if success.value.value_index != *value_index {
                matches.clear();
                *value_index = success.value.value_index;
            }
            matches.push(success.value.clone());
        }
        Err(failed) => {
            if matches!(
                failed.failure,
                AzaJsonParseFailure::PolicyRefused { .. }
                    | AzaJsonParseFailure::LimitReached { .. }
            ) {
                let (failure, recovered) = failed.failure.clone().split_recovered();
                *state = Some(ViewState::Failed {
                    failure,
                    recovered: Some(match recovered {
                        Some(kept) => {
                            AzaJsonSnapshot::of(kept.value, *value_index, Some(&kept.completion))
                        }
                        None => AzaJsonSnapshot::of(matches.clone(), *value_index, None),
                    }),
                });
            }
        }
    }
}

fn remember(
    item: &AzaJsonStreamItem<'static>,
    state: &mut Option<ViewState<AzaJsonDocument<'static>>>,
    next_index: &mut usize,
) {
    match item {
        Ok(success) => {
            *state = Some(ViewState::Held(AzaJsonSnapshot::of(
                success.value.clone(),
                *next_index,
                success.completion.as_ref(),
            )));
            *next_index += 1;
        }
        Err(failed) => {
            remember_failure(failed, state, *next_index);
        }
    }
}

/// Holds a refused or limited root's failure for `view`; true when it did.
fn remember_failure(
    failed: &crate::outcome::AzaJsonFailed<'static, AzaJsonParseFailure<'static>>,
    state: &mut Option<ViewState<AzaJsonDocument<'static>>>,
    next_index: usize,
) -> bool {
    if matches!(
        failed.failure,
        AzaJsonParseFailure::PolicyRefused { .. } | AzaJsonParseFailure::LimitReached { .. }
    ) {
        let (failure, recovered) = failed.failure.clone().split_recovered();
        *state = Some(ViewState::Failed {
            failure,
            recovered: recovered.map(|recovered| {
                AzaJsonSnapshot::of(recovered.value, next_index, Some(&recovered.completion))
            }),
        });
        return true;
    }
    false
}
