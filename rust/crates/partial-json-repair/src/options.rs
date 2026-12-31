//! The parser holds the settings its readers consume. Rust defaults and nonzero bounds let
//! callers supply just the settings they need without a second resolved configuration.
//! Expose a setting only when the affected public calls honor it. A switch that does nothing
//! can look like an active safety control.

use alloc::vec::Vec;
use core::num::NonZeroUsize;

use crate::report::AzaJsonSwitchableRepair;
use crate::selector::{
    AzaJsonSelectorFailure, AzaJsonSelectorField, AzaJsonSelectorReason, Selection,
};
#[cfg(feature = "select")]
use crate::selector::{AzaJsonSelectorPath, Compiled};
use crate::value::AzaJsonString;

/// Enables individual repairs and optional readings. Start with [`Self::DEFAULT`] and change
/// only the kinds you need. Starting with [`Self::ALL`] also enables guesses.
///
/// Disabling a repair such as a missing comma refuses the result but keeps available recovery.
/// Disabling an optional reading can change the value instead. For example, `0123` stays text
/// unless [`AzaJsonSwitchableRepair::LeadingZeroNumber`] is enabled. Schema fits apply only
/// during typed projection.
#[derive(Clone, Copy, Debug, Eq, PartialEq)]
pub struct AzaJsonRecoverSwitches(u64);

impl Default for AzaJsonRecoverSwitches {
    fn default() -> Self {
        Self::DEFAULT
    }
}

impl AzaJsonRecoverSwitches {
    /// Enable all kinds, including optional guesses.
    pub const ALL: Self = Self(u64::MAX);
    /// Default to literal readings where guessing could change the caller's data.
    pub const DEFAULT: Self = Self::ALL
        .without(AzaJsonSwitchableRepair::UnquotedRootString)
        .without(AzaJsonSwitchableRepair::LeadingZeroNumber)
        .without(AzaJsonSwitchableRepair::GuessedStringEnd)
        // HLD: a typo match can put a value in a field the input never named, so it stays off even with a
        // schema; the other schema-guided repairs are on.
        .without(AzaJsonSwitchableRepair::SchemaKeyTypo);
    /// Disable all kinds, including optional readings.
    pub const NONE: Self = Self(0);

    const fn bit(kind: AzaJsonSwitchableRepair) -> u64 {
        1 << (kind as u32)
    }

    /// Whether this kind is enabled.
    #[must_use]
    pub const fn allows(self, kind: AzaJsonSwitchableRepair) -> bool {
        self.0 & Self::bit(kind) != 0
    }

    /// The same set with this kind enabled.
    #[must_use]
    pub const fn with(self, kind: AzaJsonSwitchableRepair) -> Self {
        Self(self.0 | Self::bit(kind))
    }

    /// The same set with this kind disabled.
    #[must_use]
    pub const fn without(self, kind: AzaJsonSwitchableRepair) -> Self {
        Self(self.0 & !Self::bit(kind))
    }
}

/// What to do with a key that can reach `Object.prototype`.
///
/// Prototype pollution is unrepresentable in this crate's value shape — there is no prototype to
/// walk — but the policy still decides what the recovered value CONTAINS, so it is behaviour both
/// implementations must agree on rather than a JavaScript safety detail.
///
/// The package this was extracted from had no option and destroyed the ENTIRE object:
/// `{"__proto__":{"x":1},"safe":2}` returned `{}`, so a consumer could not tell the result from
/// empty input. That is neither [`Drop`](Self::Drop) nor [`Reject`](Self::Reject) — it is the worst
/// of both, and it is why the risk here is over-destruction rather than under-protection.
#[derive(Clone, Copy, Debug, Default, Eq, PartialEq)]
pub enum AzaJsonDangerousKeyPolicy {
    /// Omit the key. The object keeps its other members.
    Drop,
    /// Keep it as ordinary data. The right answer when the key IS data — `{"constructor": "Acme
    /// Ltd"}` is a company, not an attack.
    #[default]
    Keep,
    /// Refuse the whole object and report it. For callers who must fail closed.
    Reject,
}

/// What an object does with a key it already holds.
///
/// Keeping every member is the default because it is the cheapest correct reading: nothing is
/// checked or indexed while the input is read, which was about a quarter of a wide object's parse,
/// and no member the input spelled is lost. [`Resolve`](Self::Resolve) gives the answer the
/// TypeScript package must give (a JavaScript object holds one member per key); that is a host
/// limit there, never a constraint here, so it is an option.
#[derive(Clone, Copy, Debug, Default, Eq, PartialEq)]
pub enum AzaJsonDuplicateKeys {
    /// Keep every member as written. [`crate::AzaJsonObject::get`] answers the LAST member of a
    /// name, as `JSON.parse` would; iteration yields every member in source order.
    #[default]
    Keep,
    /// One member per key: the first position keeps the last value, reported as the
    /// `DuplicateKey` repair.
    Resolve,
}

pub use crate::parse::AzaJsonDiagnosticsMode;

/// The keys that can reach `Object.prototype` on the JavaScript side.
///
/// One definition, one insertion point. A fact about the PROBLEM rather than about either
/// implementation, so the two cannot drift — root `AGENTS.md` §Contract facts holds the same list.
pub const DANGEROUS_KEYS: [&str; 6] = [
    "__proto__",
    "constructor",
    "__defineGetter__",
    "__defineSetter__",
    "__lookupGetter__",
    "__lookupSetter__",
];

/// Whether `bytes` cannot hold a built-in dangerous key: every one contains `__` or is
/// `constructor`, and a key spells either without those bytes only through an escape, so a
/// vector pass that finds neither and no backslash proves it without reading the input as JSON.
pub(crate) fn no_builtin_dangerous_key(bytes: &[u8]) -> bool {
    use partial_json_repair_kernels::lacks_all;
    lacks_all(bytes, [b"__", b"constructor", b"\\"])
}

/// Configure a parser with struct update syntax, for example
/// `AzaJsonParser { exact_numbers: true, ..Default::default() }`.
///
/// Use the free functions for defaults tuned for speed. Choose a method on this parser to change
/// just the settings you need. Reuse it to share compiled skip paths and schema readings.
///
/// Reports are off by default. Enable the `report` feature and choose
/// [`AzaJsonDiagnosticsMode`] at runtime to request one. The same parser type accepts
/// settings from bindings and Rust callers, so diagnostics remain optional on each outcome.
#[derive(Clone, Debug)]
pub struct AzaJsonParser {
    /// Whether a result carries the report of what was repaired, refused and lost.
    pub diagnostics: AzaJsonDiagnosticsMode,
    /// Add each successful value's source span to its result. Positions cost nothing until asked for.
    pub locations: bool,
    /// Maximum container nesting. A member or item past it is dropped whole and reported as
    /// `depth-cut` (`fail_fast` fails instead with `limit-reached`), never a panic.
    ///
    /// There is deliberately no upper cap. The package this came from hardcoded 50 as a private
    /// field, which was a stack-safety guard misread as a preference.
    ///
    /// **The SCAN is iterative, but the VALUE it returns is not.** Dropping, cloning or comparing a
    /// [`crate::AzaJson`] descends one stack frame per level, so raising this far enough makes a
    /// recovered value impossible to release — measured to abort the process at 100 000. The bound
    /// is the stack, not memory; see the note on `AzaJson`.
    pub max_depth: NonZeroUsize,
    /// End the call at the first limit reached, as `limit-reached` with the recovery so far. Off:
    /// each limit cuts the part past it, reports it and recovers the rest. One switch, because a
    /// caller's real choice is "stop at the first trouble" or "recover all I can". `strict` sets it.
    pub fail_fast: bool,
    /// What happens to `__proto__` and its five siblings.
    pub on_dangerous_key: AzaJsonDangerousKeyPolicy,
    /// What an object does with a key it already holds: kept (default) or resolved TypeScript's way.
    pub duplicate_keys: AzaJsonDuplicateKeys,
    /// Whether the JavaScript side would build objects with `Object.create(null)`.
    ///
    /// Only the byte boundary (a JavaScript receiver rebuilds that shape) and the conformance corpus
    /// (its canonical form spells such an object differently) read it, so it exists only under
    /// their internal features: a Rust caller has no use for it.
    #[cfg(any(feature = "boundary", feature = "conformance"))]
    pub null_prototype: bool,
    /// Extra keys treated as dangerous, beyond the six built in. Matched exactly, like the built-ins.
    pub custom_dangerous_keys: Vec<AzaJsonString<'static>>,
    /// The repairs and optional readings to enable.
    pub recover: AzaJsonRecoverSwitches,
    /// Decoder and policy errors allowed before the scan stops and returns its recovered prefix.
    ///
    /// A refusal does not otherwise end the scan — the construct is consumed and the value keeps
    /// building — so this is the only thing that makes a strict configuration stop early, and it is
    /// observable: at `1` the recovered value is the prefix read so far and the report says the scan
    /// did not complete; above it, the same input recovers whole and reports every refusal.
    ///
    /// No limit by default (`NonZeroUsize::MAX`): a refusal already fails the outcome, so stopping
    /// early only discards recovery the caller may want.
    pub max_errors: NonZeroUsize,
    /// How many report ENTRIES a scan keeps — repairs and errors together, sharing one budget.
    ///
    /// A bound on what is STORED, never on what happened: past it the counts still rise, the
    /// confidence still falls, and `entries_complete` says entries were left out. A cap that raised
    /// the score would make a hostile document look clean by being damaged enough.
    ///
    /// Omitted details save path storage. Recovery still tracks counts and
    /// which values own them until those values are settled.
    pub max_diagnostics: usize,
    /// Maximum source a stream may still need (carry); completed prefixes do not spend it. Defaults
    /// to a cap no real input reaches (`NonZeroUsize::MAX` removes it). Past it a doubtful quote is
    /// read as content (`replay-cut`) and a held root word is dropped (`scalar-cut`).
    pub max_buffer: NonZeroUsize,
    /// Maximum units in a bare root candidate. Its prefix could mean a different value,
    /// so discard it whole on overflow (`scalar-cut`). Nested values use their own storage limits.
    pub max_scalar: NonZeroUsize,
    /// Maximum logical units (UTF-16) the stream retains in its in-progress value tree. A member
    /// that does not fit is dropped whole as `retained-cut`; oversized tokens are consumed without
    /// retaining excess so later members recover. Only `fail_fast` makes a storage cut terminal.
    /// Defaults to no bound (`NonZeroUsize::MAX`). A bound costs nothing until about half as many bytes
    /// of the value have arrived; from there on every character is accounted for.
    pub max_retained: NonZeroUsize,
    /// Keep EVERY number as the digits the source wrote, not only the ones a double would change.
    ///
    /// Off, a number is exact wherever a double would be a DIFFERENT value — overflow, underflow, an
    /// integer losing digits — which is the ruled guarantee. On, the caller is saying that ordinary
    /// binary rounding is loss too: `0.1` comes back as its own token rather than as the nearest
    /// double. Only they can judge that, so it is a flag rather than a widened default.
    pub exact_numbers: bool,
    /// When numbers become doubles: each time one is read, or once while parsing, which is faster for a
    /// caller who reads most of them.
    pub numbers: crate::AzaJsonNumbers,
    /// Keep JavaScript string escapes JSON lacks (`\x41`, `\v`, `\0`, a backslash ending a line)
    /// as their source text, reported as invalid escapes, instead of decoding them
    /// (`javascript-escape`). Disabling the repair refuses the escape. Use this option
    /// instead to preserve its spelling.
    pub keep_script_escapes: bool,
    /// Remove hidden controls and directional marks from decoded strings and keys before
    /// matching or key policy. Source fragments preserve the original spelling.
    #[cfg(feature = "safe-text")]
    pub safe_text: bool,
    /// The caller will write the parsed document back out as JSON text (`to_string`, `to_vec`, pretty
    /// or not). On, the clean whole-input read marks each string that needs no escaping, so the
    /// writer copies it with no escape test (yyjson's own reader-plus-writer design). Off by default:
    /// the mark costs every parse 0.6-2%, which a caller who only reads values never repays.
    pub for_writing: bool,
    /// Accept only object roots. Earlier non-object roots are scanned and skipped.
    pub object_only: bool,
    /// Accept only object roots containing every named own key.
    pub required_keys: Vec<AzaJsonString<'static>>,
    /// The members to leave out, by the paths that lead to them: `[path].into()`, or a list of paths
    /// collected. Each ends in a key. In every build, empty without `select`: a field only some features
    /// add would break an exhaustive struct literal in a crate that never enabled them.
    pub skip: crate::AzaJsonSkip,
    /// Whether damage may be repaired at all, as opposed to reported.
    ///
    /// The per-kind entries in `recover` already carry this flag's effect for every repair it
    /// governs, so nothing reads it to decide a repair. It is here for the constructs that are not
    /// repairs and have no switch: a string holding a raw control character, or one whose escapes
    /// leave the source's own bytes unable to spell the value. Those are still READ — the value is
    /// what the source wrote — but with this off they fail the outcome, because the caller has said
    /// they want text that was already JSON.
    pub repair_broken: bool,
    /// Text appended to a string the end of input cut, in the value and the repaired text alike.
    ///
    /// Empty by default: an appended marker is content a caller cannot tell from the input, and the
    /// outcome's `cut` record already says where the value stopped. Never added to a key, which
    /// names no member, nor to a literal, a number or a finished string.
    pub cut_suffix: AzaJsonString<'static>,
    /// Schemas this parser has read for projection, so projecting every chunk against one schema
    /// reads it once. Holds no setting: leave it at its default. Present in every build (empty
    /// without `schema` and `std`), because a field only some features add would break an exhaustive
    /// struct literal in a crate that never enabled them once Cargo unifies features.
    pub schemas: AzaJsonSchemaCache,
}

/// A parser whose selection paths were validated and compiled once.
#[derive(Clone, Debug)]
pub struct AzaJsonSelectedParser {
    // Selection owns its immutable options. Compile the raw reader's input bound once
    // so each lookup checks just its input length and the delivery mode.
    #[cfg(feature = "select")]
    pub(crate) raw_limit: Option<NonZeroUsize>,
    pub(crate) parser: AzaJsonParser,
    pub(crate) selection: Selection<'static>,
    pub(crate) occurrences: bool,
}

/// A selected parser that streams scalar source occurrences without retaining their values.
#[derive(Clone, Debug)]
pub struct AzaJsonFragmentedParser {
    pub(crate) parser: AzaJsonParser,
    pub(crate) selection: Selection<'static>,
    pub(crate) sourcing: bool,
}

/// A selected parser that streams the original spelling of scalar occurrences.
#[derive(Clone, Debug)]
pub struct AzaJsonSourceFragmentedParser(pub(crate) AzaJsonFragmentedParser);

/// A literal bound, in const context. `unwrap_or` is not const, and a `match` inline twice reads
/// worse than naming it once.
const fn nonzero(n: usize) -> NonZeroUsize {
    match NonZeroUsize::new(n) {
        Some(value) => value,
        None => NonZeroUsize::MIN,
    }
}

/// The cap every text limit runs at when the caller sets none (`max_buffer`, `max_retained`,
/// `max_scalar`, `max_output`), as `TEXT_CAP` in `src/options.ts`. A limit protects the caller, so
/// unset it sits above anything real input reaches: the largest JavaScript string on Node is
/// 2^29 - 24 units, which no text the shared corpus or a host string carries can pass.
/// `NonZeroUsize::MAX` removes a limit.
pub(crate) const TEXT_CAP: NonZeroUsize = nonzero(1 << 29);

#[cfg(all(feature = "schema", feature = "std"))]
pub use crate::schema::AzaJsonSchemaCache;

/// Where a parser keeps schema readings. Without `schema` and `std` there is nothing to keep, so it
/// is empty and costs nothing.
#[cfg(not(all(feature = "schema", feature = "std")))]
#[derive(Clone, Debug, Default)]
pub struct AzaJsonSchemaCache;

#[cfg(not(all(feature = "schema", feature = "std")))]
impl AzaJsonSchemaCache {
    /// The empty cache.
    #[must_use]
    pub const fn new() -> Self {
        Self
    }
}

/// The shipped defaults, matching `src/options.ts` value for value.
///
/// A `static` rather than only a [`Default`] impl, because the zero-config free verbs hand out a
/// REFERENCE to it: `parse_many` returns an iterator that borrows its parser, so a local built per
/// call would not outlive what it returns. One const constructor also gives configured callers fresh
/// empty state without cloning the shared parser's vectors and schema cache.
pub(crate) static DEFAULTS: AzaJsonParser = default_options();

const fn default_options() -> AzaJsonParser {
    AzaJsonParser {
        diagnostics: AzaJsonDiagnosticsMode::Off,
        locations: false,
        max_depth: nonzero(512),
        fail_fast: false,
        on_dangerous_key: AzaJsonDangerousKeyPolicy::Keep,
        duplicate_keys: AzaJsonDuplicateKeys::Keep,
        #[cfg(any(feature = "boundary", feature = "conformance"))]
        null_prototype: false,
        custom_dangerous_keys: Vec::new(),
        recover: AzaJsonRecoverSwitches::DEFAULT,
        max_errors: NonZeroUsize::MAX,
        // Far above the repairs one large damaged document produces; it bounds only a runaway report.
        max_diagnostics: 1_000_000,
        max_buffer: TEXT_CAP,
        max_scalar: TEXT_CAP,
        // Unbounded, unlike TypeScript's `TEXT_CAP` (a JavaScript string-length limit Rust does not
        // have): a set bound turns on per-character accounting and keeps streams off the
        // clean loop, so only a caller's own bound should pay for it.
        max_retained: NonZeroUsize::MAX,
        exact_numbers: false,
        numbers: crate::AzaJsonNumbers::WHEN_READ,
        keep_script_escapes: false,
        #[cfg(feature = "safe-text")]
        safe_text: false,
        for_writing: false,
        object_only: false,
        required_keys: Vec::new(),
        skip: crate::AzaJsonSkip::new(),
        repair_broken: true,
        cut_suffix: AzaJsonString::EMPTY,
        // Free verbs keep no memory between calls; each configured parser starts with an empty cache.
        schemas: AzaJsonSchemaCache::new(),
    }
}

impl AzaJsonParser {
    /// Whether every damage is repaired as shipped and none is counted, so none can end in a
    /// refusal: a reader may then settle it where it stands.
    pub(crate) fn repairs_all(&self) -> bool {
        // Raw control characters can fail without a per-repair switch.
        self.repair_broken
            && self.recover == AzaJsonRecoverSwitches::DEFAULT
            && self.max_errors == NonZeroUsize::MAX
    }

    // Readers that bypass decoded tokens cannot apply key policy to their cleaned spelling.
    #[inline]
    pub(crate) const fn filters_text(&self) -> bool {
        #[cfg(feature = "safe-text")]
        return self.safe_text;
        #[cfg(not(feature = "safe-text"))]
        false
    }
}

impl Default for AzaJsonParser {
    fn default() -> Self {
        default_options()
    }
}

/// Named presets, the same settings as TypeScript's `STRICT`, `COMPAT` and `LLM_FULL` (the default is
/// `LLM_BALANCED`). Each names every setting it depends on, so a later change of default cannot
/// quietly change what the preset promises.
impl AzaJsonParser {
    /// Strict JSON syntax: every repair refused except removing a BOM and resolving a duplicate key
    /// (both are allowed by RFC 8259), and the first refusal stops the scan. Still extracts the first
    /// value from prose, so it is not a replacement for a strict parser.
    #[must_use]
    pub const fn strict() -> Self {
        // Set only Copy options so const initialization never drops the parser's owned fields.
        let mut options = default_options();
        options.recover = AzaJsonRecoverSwitches::NONE
            .with(AzaJsonSwitchableRepair::BomRemoved)
            .with(AzaJsonSwitchableRepair::DuplicateKey);
        options.repair_broken = false;
        options.max_errors = NonZeroUsize::MIN;
        options.fail_fast = true;
        options
    }

    /// The legacy package's behaviour: default leniency plus a leading-zero number read as its value
    /// (`0123` is 123) and a lone word at the root read as a string.
    #[must_use]
    pub fn compat() -> Self {
        Self {
            recover: AzaJsonRecoverSwitches::DEFAULT
                .with(AzaJsonSwitchableRepair::LeadingZeroNumber)
                .with(AzaJsonSwitchableRepair::UnquotedRootString),
            ..Self::default()
        }
    }

    /// Maximum recovery: default leniency with dangerous keys dropped rather than kept.
    #[must_use]
    pub fn llm_full() -> Self {
        Self {
            on_dangerous_key: AzaJsonDangerousKeyPolicy::Drop,
            ..Self::default()
        }
    }
}

impl AzaJsonParser {
    /// Why nothing can be read by these settings: a path to skip that names nothing.
    pub(crate) fn invalid(&self) -> Option<crate::AzaJsonParseFailure<'static>> {
        let failure = self.skip_failure()?;
        Some(crate::AzaJsonParseFailure::InvalidOptions {
            field: failure.field,
            reason: failure.reason,
        })
    }

    /// Which path to skip leads to no member, if one does.
    #[inline]
    pub(crate) fn skip_failure(&self) -> Option<crate::AzaJsonSelectorFailure> {
        #[cfg(feature = "select")]
        return self.skip.asked()?.err();
        #[cfg(not(feature = "select"))]
        None
    }

    /// Whether `max_scalar` leaves the root of `text` to be read: it bounds a bare word or number at
    /// the root, whose prefix could be another value, and nothing inside a container or quotes.
    pub(crate) fn scalar_fits(&self, text: &[u8]) -> bool {
        self.max_scalar.get() >= text.len()
            || matches!(text.trim_ascii_start().first(), Some(b'{' | b'[' | b'"'))
    }

    /// So much text may be held before what it holds can meet `max_retained`: a value or key is charged
    /// at most twice the bytes it is spelled with, brackets and separators included, and a list the
    /// reader puts around them one unit more.
    pub(crate) fn unpressed(&self) -> usize {
        match self.max_retained {
            NonZeroUsize::MAX => usize::MAX,
            most => most.get().saturating_sub(2) / 2,
        }
    }

    /// Whether no `skip` path is set (always, in a build without `select`).
    pub(crate) fn skips_nothing(&self) -> bool {
        self.skip.is_empty()
    }

    /// Whether no `skip` path can lead to anything in `json`: the key one ends in stands
    /// nowhere in it. Asked once for a whole input, it costs a small part of the walk it saves.
    pub(crate) fn skips_nothing_in(&self, json: &[u8]) -> bool {
        #[cfg(feature = "select")]
        return self.leaves().is_none_or(|leaves| leaves.lack_in(json));
        #[cfg(not(feature = "select"))]
        {
            let _ = json;
            true
        }
    }

    /// Whether no key in `text` is one the dangerous-key policy governs, however it is repaired.
    pub(crate) fn keeps_keys_of(&self, text: &[u8]) -> bool {
        self.governs_none(|| crate::yy::names::spells_none(text, &[b"__", b"constructor"]))
    }

    /// [`Self::keeps_keys_of`] of JSON, or for a reader that answers only if it is.
    pub(crate) fn keeps_keys_of_json(&self, json: &[u8]) -> bool {
        self.governs_none(|| crate::yy::names::json_lacks_dangerous(json))
    }

    /// Whether the policy leaves every key alone, or `lacks` tells that no built-in one is there.
    #[inline]
    fn governs_none(&self, lacks: impl Fn() -> bool) -> bool {
        self.on_dangerous_key == AzaJsonDangerousKeyPolicy::Keep
            || self.custom_dangerous_keys.is_empty() && lacks()
    }

    /// Whether these are the settings of a selected call the foundation reads.
    pub(crate) fn names_values(&self) -> bool {
        #[cfg(feature = "select")]
        return self.skip.selected.is_some();
        #[cfg(not(feature = "select"))]
        false
    }

    /// Whether this parser carries a selector, without compiling it.
    pub(crate) fn selects(&self) -> bool {
        !self.skip.is_empty()
    }

    /// Whether a setting may change the text of a string that `source` spells.
    pub(crate) fn may_change_text(&self, source: &[u8]) -> bool {
        #[cfg(feature = "safe-text")]
        return self.safe_text && crate::chars::plain_to(source) < source.len();
        #[cfg(not(feature = "safe-text"))]
        {
            let _ = source;
            false
        }
    }

    /// Whether some keys do not stay as they arrive.
    pub(crate) fn acts_on_keys(&self) -> bool {
        self.duplicate_keys != AzaJsonDuplicateKeys::Keep
            || self.on_dangerous_key != AzaJsonDangerousKeyPolicy::Keep
    }

    /// Whether an error ends the read, so that one is told as soon as it arrived.
    pub(crate) fn stops_at_errors(&self) -> bool {
        self.fail_fast || self.max_errors != core::num::NonZeroUsize::MAX
    }

    pub(crate) fn filters_roots(&self) -> bool {
        self.object_only || !self.required_keys.is_empty()
    }

    /// Compiles paths naming the values this parser should return.
    ///
    /// The returned parser keeps the ordinary verb names and returns typed matches, while a parser
    /// without selection keeps its simpler whole-value result and pays no matcher cost.
    ///
    /// # Errors
    /// Returns which selector field was invalid and why.
    #[cfg(feature = "select")]
    pub fn select(
        self,
        paths: Vec<AzaJsonSelectorPath<'static>>,
    ) -> Result<AzaJsonSelectedParser, AzaJsonSelectorFailure> {
        let select = Compiled::compile(AzaJsonSelectorField::Select, paths)?;
        let skip = self.skip.asked().transpose()?;
        let skip = skip.map(|leaves| leaves.compiled().clone());
        Ok(AzaJsonSelectedParser {
            raw_limit: crate::get::raw_limit(&self),
            parser: {
                let mut parser = self;
                parser.skip.selected =
                    Some(crate::selector::Selected::new(select.followed.clone()));
                parser
            },
            selection: Selection::new(Some(select), skip),
            occurrences: false,
        })
    }

    /// Whether this key is one the dangerous-key policy governs.
    ///
    /// Matched exactly, as the built-ins are: a prefix or case-insensitive match would refuse
    /// ordinary data.
    #[must_use]
    pub fn is_dangerous_key(&self, key: &str) -> bool {
        // The fixed set compared as `&str` (length first), with no string wrapper built per key:
        // the tree walks settling a policy call this once per key of the input.
        if self.custom_dangerous_keys.is_empty() {
            return DANGEROUS_KEYS.contains(&key);
        }
        self.is_dangerous_string(&AzaJsonString::from(key))
    }

    /// [`Self::is_dangerous_key`] for a key held as WTF-8 bytes.
    pub(crate) fn is_dangerous_bytes(&self, key: &[u8]) -> bool {
        DANGEROUS_KEYS.iter().any(|name| name.as_bytes() == key)
            || self
                .custom_dangerous_keys
                .iter()
                .any(|name| name.bytes() == key)
    }

    pub(crate) fn is_dangerous_string(&self, key: &AzaJsonString<'_>) -> bool {
        self.dangerous_key_index(key).is_some()
    }

    pub(crate) fn dangerous_key_index(&self, key: &AzaJsonString<'_>) -> Option<usize> {
        DANGEROUS_KEYS
            .iter()
            .position(|name| AzaJsonString::from(*name) == *key)
            .or_else(|| {
                self.custom_dangerous_keys
                    .iter()
                    .position(|name| name == key)
                    .map(|at| DANGEROUS_KEYS.len() + at)
            })
    }

    #[cfg(feature = "report")]
    pub(crate) fn dangerous_key_name(&self, index: usize) -> AzaJsonString<'static> {
        // Indices come only from this parser's immutable configured-name list.
        match DANGEROUS_KEYS.get(index) {
            Some(name) => AzaJsonString::from(*name),
            None => self.custom_dangerous_keys[index - DANGEROUS_KEYS.len()].clone(),
        }
    }
}

impl AzaJsonSelectedParser {
    /// Stops once the root qualifies and every selector has a completed match, and reports where.
    ///
    /// For a caller reading a few fields near the start of a large input: nothing after the stop
    /// is read, so nothing after it is checked, and the outcome says so in
    /// [`AzaJsonCompletion::unchecked_from`](crate::AzaJsonCompletion::unchecked_from) instead of
    /// reading as an ordinary complete parse. Each selector answers with its FIRST match (a later
    /// repeat or wildcard hit while waiting for other matches or required keys cannot replace it), and damage after the stop cannot
    /// change or refuse the result, and `more` stays `false` because no later value is looked for. Without this option the whole input is read and checked, so a
    /// selected read always equals reading the whole value and then the path. Whole-input direct
    /// calls only: a stream reads every chunk it is given.
    #[must_use]
    pub fn stop_after_matches(mut self) -> Self {
        self.selection.stop_when_matched = true;
        self
    }

    /// Preserves every selected source occurrence, even beneath a later duplicate ancestor.
    #[must_use]
    pub fn occurrences(mut self) -> Self {
        // Keep policy on the parser so direct Rust calls and transport operations cannot diverge.
        self.occurrences = true;
        self
    }

    /// Changes stream delivery from complete selected values to bounded scalar fragments.
    pub fn fragments(self) -> Result<AzaJsonFragmentedParser, AzaJsonSelectorFailure> {
        if self.parser.filters_roots() {
            return Err(AzaJsonSelectorFailure {
                field: AzaJsonSelectorField::Fragments,
                reason: AzaJsonSelectorReason::RootFilter,
            });
        }
        Ok(AzaJsonFragmentedParser {
            parser: self.parser,
            selection: self.selection,
            sourcing: false,
        })
    }

    /// Changes stream delivery to bounded pieces of each selected scalar's ORIGINAL spelling
    /// (quotes and escapes kept), for copying an oversized scalar without assembling it. The
    /// pieces leave when decoded fragments would; the type is reported at the end.
    pub fn source_fragments(self) -> Result<AzaJsonSourceFragmentedParser, AzaJsonSelectorFailure> {
        self.fragments().map(|parser| {
            AzaJsonSourceFragmentedParser(AzaJsonFragmentedParser {
                sourcing: true,
                ..parser
            })
        })
    }
}
