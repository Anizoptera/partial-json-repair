//! What a caller makes of every value of a text, with no document in between.

use crate::{
    AzaJson, AzaJsonDocument, AzaJsonInput, AzaJsonMet, AzaJsonNumber, AzaJsonOutcome,
    AzaJsonParseFailure, AzaJsonParser, AzaJsonText,
    converted::{lone_text, lone_text_from},
    yy::on_demand::{Allowed, Text, read_with, starts_clean},
};

/// A value [`gather`] met.
#[derive(Clone, Copy, Debug)]
pub struct AzaJsonPassing<'t> {
    /// Its name, where it is the member of an object.
    pub key: Option<AzaJsonText<'t>>,
    /// The value.
    pub value: AzaJsonPassingValue<'t>,
    /// How many lists and objects are around it.
    pub depth: usize,
}

/// What stands at a place of a text that is read once and not kept.
///
/// [`AzaJson`] says the same of a value in a document, whose lists and objects can be walked again.
#[derive(Clone, Copy, Debug)]
pub enum AzaJsonPassingValue<'t> {
    /// `null`.
    Null,
    /// `undefined`, which only damaged text spells.
    Undefined,
    /// `true` or `false`.
    Bool(bool),
    /// A number.
    Number(AzaJsonNumber<'t>),
    /// A string. The text is lent for this one call.
    String(AzaJsonText<'t>),
    /// A list begins: what it holds comes next, one level deeper.
    ArrayBegins,
    /// An object begins: its members come next, one level deeper.
    ObjectBegins,
}

impl<'t> AzaJsonPassing<'t> {
    /// The string that is all of a text.
    #[inline(always)]
    const fn root(text: &'t str) -> Self {
        Self {
            key: None,
            value: AzaJsonPassingValue::String(AzaJsonText::Text(text)),
            depth: 0,
        }
    }
}

impl<'t> From<AzaJsonMet<'t>> for AzaJsonPassing<'t> {
    #[inline]
    fn from(met: AzaJsonMet<'t>) -> Self {
        let value = match met.value {
            AzaJson::Null => AzaJsonPassingValue::Null,
            AzaJson::Undefined => AzaJsonPassingValue::Undefined,
            AzaJson::Bool(value) => AzaJsonPassingValue::Bool(value),
            AzaJson::Number(number) => AzaJsonPassingValue::Number(number),
            AzaJson::String(text) => AzaJsonPassingValue::String(text),
            AzaJson::Array(_) => AzaJsonPassingValue::ArrayBegins,
            AzaJson::Object(_) => AzaJsonPassingValue::ObjectBegins,
        };
        Self {
            key: met.key,
            value,
            depth: met.depth,
        }
    }
}

impl AzaJsonParser {
    /// Reads the first value of `input` and has `each` put every value in it into what `start` made, in the
    /// order of the text: a list or an object comes before what it holds.
    ///
    /// For a caller who uses each value once and then no more: adds up, counts, fills columns, looks for a
    /// word. They get what [`AzaJsonDocument::walk`] on the answer of [`Self::parse`] would meet, damaged
    /// text included, and pay for one pass over the text instead of making a document and reading that.
    ///
    /// `start` is called again if the text proves damaged behind values that were handed out: those are
    /// dropped with what was made of them, and all come again as recovery reads them. So `each` keeps
    /// whatever it learns in its first argument, and nowhere else.
    ///
    /// ```
    /// use partial_json_repair::{AzaJsonNumber, AzaJsonPassingValue, gather};
    /// let order = r#"{"items":[{"price":7},{"price":2.5}],"shipping":4}"#;
    /// let sum = gather(order, || 0.0, |sum, met| {
    ///     if let AzaJsonPassingValue::Number(price) = met.value
    ///         && met.key.is_some_and(|key| key.as_str() == Some("price"))
    ///     {
    ///         *sum += price.nearest();
    ///     }
    /// })?;
    /// assert_eq!(sum.value, 9.5);
    /// # Ok::<(), Box<partial_json_repair::AzaJsonFailed<'static, partial_json_repair::AzaJsonParseFailure<'static>>>>(())
    /// ```
    ///
    /// # Errors
    /// As [`Self::parse`], whose failure keeps the document of what was read.
    #[inline]
    pub fn gather<'a, T>(
        &self,
        input: impl Into<AzaJsonInput<'a>>,
        mut start: impl FnMut() -> T,
        mut each: impl FnMut(&mut T, AzaJsonPassing<'_>),
    ) -> AzaJsonOutcome<'a, T, AzaJsonParseFailure<'a>> {
        let input = input.into();
        if let Some((text, utf8)) = self.clean_to_gather(input) {
            let allowed = Allowed::untold(self, utf8);
            let lone = lone_text(text).map(|told| match told {
                Ok(text) => Ok(text),
                Err(stop) => lone_text_from(text, stop, utf8),
            });
            let made = match lone {
                // Lent as it stands: a copy to read it in costs more than all else of a short one.
                Some(Ok(text)) => {
                    let mut made = start();
                    each(&mut made, AzaJsonPassing::root(text));
                    Some(made)
                }
                Some(Err(stop)) => read_with(text, allowed, |from| {
                    let (Text::Lent(text) | Text::Unescaped(text)) = from.text_at_start(stop)?;
                    let mut made = start();
                    each(&mut made, AzaJsonPassing::root(text));
                    Some(made)
                }),
                // Read apart from the string above: asked within one read, which of the two it is cost lists of
                // short numbers 6% more cycles.
                None => read_with(text, allowed, |from| {
                    let mut made = start();
                    from.each_value(|met| each(&mut made, met))?;
                    Some(made)
                }),
            };
            if let Some(made) = made
                && self.leaves_json(text)
            {
                return Ok(self.clean_value(text, made));
            }
        }
        let read = self.parse(input)?;
        let mut made = start();
        gather_document(&read.value, |met| each(&mut made, met));
        Ok(read.map(|_| made))
    }

    /// The bytes of `input`, where they may be clean and no setting asks for what only a document tells.
    /// Beside them whether they are known to be UTF-8.
    #[inline(never)]
    fn clean_to_gather<'a>(&self, input: AzaJsonInput<'a>) -> Option<(&'a [u8], bool)> {
        let (text, utf8) = crate::parse::clean_bytes(input)?;
        // Of a repeated name a type takes the last value either way; here each would be met.
        let keeps = self.duplicate_keys == crate::AzaJsonDuplicateKeys::Keep;
        (keeps && self.clean_route_eligible(text) && starts_clean(text))
            .then_some((text, utf8.is_some()))
    }
}

// Apart, so that the loop for clean text stays small.
#[inline(never)]
fn gather_document(read: &AzaJsonDocument<'_>, mut each: impl FnMut(AzaJsonPassing<'_>)) {
    read.walk().for_each(|met| each(met.into()));
}

/// What a caller makes of every value of `input`, under the shipped defaults: [`AzaJsonParser::gather`].
///
/// # Errors
/// As [`crate::parse`].
#[inline]
pub fn gather<'a, T>(
    input: impl Into<AzaJsonInput<'a>>,
    start: impl FnMut() -> T,
    each: impl FnMut(&mut T, AzaJsonPassing<'_>),
) -> AzaJsonOutcome<'a, T, AzaJsonParseFailure<'a>> {
    crate::options::DEFAULTS.gather(input, start, each)
}
