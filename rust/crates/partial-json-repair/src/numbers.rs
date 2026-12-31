//! When a caller's numbers become doubles.
//!
//! The setting comes with the readers that convert, and nothing else names those: a program that keeps
//! the default links none of them, though every parse asks for the setting.

use crate::AzaJsonParser;
use crate::yy::{DamagedLines, Doc, DocHandle, Line, Lines, Unfinished};
use alloc::{string::String, vec::Vec};

/// Each reader of clean text, as it converts numbers. What each is told is what the one that keeps their
/// text is told.
pub(crate) struct Converting {
    /// [`crate::yy::parse_shared`]
    pub(crate) whole: ReadWhole,
    /// [`crate::yy::parse_given`]
    pub(crate) given: fn(String, usize, bool) -> Result<Doc, String>,
    /// [`crate::yy::read_lines`]
    pub(crate) lines: ReadLines,
    /// [`crate::yy::on_threads::parse_on_threads`]
    #[cfg(feature = "std")]
    pub(crate) on_threads: fn(&[u8], usize, bool, core::num::NonZeroUsize) -> Option<Doc>,
}

type ReadWhole = fn(&[u8], usize, bool, bool, bool, &mut Option<Unfinished>) -> Option<DocHandle>;

type ReadLines = fn(
    &[u8],
    Lines,
    &mut Vec<Line>,
    Option<&mut Option<Unfinished>>,
    Option<DamagedLines<'_>>,
) -> (Option<Doc>, usize);

static CONVERTING: Converting = Converting {
    whole: crate::yy::parse_converting,
    given: crate::yy::parse_given_converting,
    lines: crate::yy::read_lines::<true>,
    #[cfg(feature = "std")]
    on_threads: crate::yy::on_threads::parse_on_threads::<true>,
};

/// When numbers are converted ([`AzaJsonParser::numbers`](crate::AzaJsonParser::numbers)). It changes how
/// long a call takes and never what a value reads as.
///
/// ```
/// use partial_json_repair::{AzaJsonNumbers, AzaJsonParser};
///
/// let parser = AzaJsonParser {
///     numbers: AzaJsonNumbers::WHILE_PARSING,
///     ..AzaJsonParser::default()
/// };
/// let read = parser.parse("[0.25,1.50,3]").unwrap();
/// assert_eq!(read.value.item(1).and_then(|item| item.number()), Some(1.5));
/// ```
#[derive(Clone, Copy, Default)]
pub struct AzaJsonNumbers(Option<&'static Converting>);

impl AzaJsonNumbers {
    /// Each time one is read. Best where a caller reads few of them.
    pub const WHEN_READ: Self = Self(None);
    /// Once, while the document is parsed. Best where a caller reads most of them: parsing a list of
    /// numbers then takes longer, parsing and reading it together takes less.
    ///
    /// Clean text is read so by every call that returns documents. In damaged text, in a value shown before
    /// all of it arrived, and where [`exact_numbers`](crate::AzaJsonParser::exact_numbers) asks for the digits,
    /// numbers are converted when read.
    pub const WHILE_PARSING: Self = Self(Some(&CONVERTING));
}

impl AzaJsonParser {
    /// The readers that convert numbers, where the caller asks for them.
    #[inline(always)]
    pub(crate) fn converting(&self) -> Option<&'static Converting> {
        self.numbers.0.filter(|_| !self.exact_numbers)
    }
}

impl core::fmt::Debug for AzaJsonNumbers {
    fn fmt(&self, formatter: &mut core::fmt::Formatter<'_>) -> core::fmt::Result {
        formatter.write_str(match self.0 {
            None => "WHEN_READ",
            Some(_) => "WHILE_PARSING",
        })
    }
}

#[cfg(test)]
mod tests {
    use crate::yy::{Kind, parse_converting};
    use crate::{AzaJsonDocument, AzaJsonNumbers, AzaJsonParser};

    /// Each call converts, or keeps the text of every number, as the setting says.
    #[test]
    fn every_call_that_returns_documents_keeps_to_the_setting() {
        let converted = |value: &AzaJsonDocument<'_>| {
            let doc = value.yy_doc().expect("read from text");
            let kinds = (0..doc.values()).map(|at| doc.kind(at));
            let (mut double, mut text) = (0, 0);
            for kind in kinds {
                double += usize::from(kind == Kind::Double);
                text += usize::from(kind == Kind::Number);
            }
            assert!((double == 0) != (text == 0), "{double} {text}");
            double > 0
        };
        let lines = "{\"a\":[0.5,7]}\n[1.25,-3]\n".repeat(3);
        let long = alloc::format!("[{}0.5]", "[1.25,-3],".repeat((2 << 20) / 10));
        for (numbers, exact_numbers, want) in [
            (AzaJsonNumbers::WHEN_READ, false, false),
            (AzaJsonNumbers::WHILE_PARSING, false, true),
            (AzaJsonNumbers::WHILE_PARSING, true, false),
        ] {
            let parser = AzaJsonParser {
                numbers,
                exact_numbers,
                ..AzaJsonParser::default()
            };
            assert_eq!(converted(&parser.parse("[0.5,7]").unwrap().value), want);
            for item in parser.parse_many(&*lines) {
                assert_eq!(converted(&item.unwrap().value), want);
            }
            let mut stream = crate::AzaJsonStreamParser::new(parser.clone());
            for piece in [&lines[..], &lines, &lines[..5], &lines[5..]] {
                for item in stream.feed(piece) {
                    assert_eq!(converted(&item.unwrap().value), want);
                }
            }
            let mut given = long.clone();
            assert_eq!(
                converted(&parser.parse_taking(&mut given).unwrap().value),
                want
            );
            assert!(given.is_empty());
            #[cfg(feature = "std")]
            {
                let threads = core::num::NonZeroUsize::new(3).unwrap();
                let read = parser.parse_on_threads(&*long, threads).unwrap();
                assert_eq!(converted(&read.value), want);
            }
        }
    }

    /// Converted or not, a number reads as the same double, integer and digits.
    #[test]
    fn the_setting_changes_no_answer() {
        let mut texts: alloc::vec::Vec<_> = [
            "9007199254740992.5E1",
            "12345678901234567e1",
            "-9223372036854775808",
            "-9223372036854775809",
            "9223372036854775807",
            "18446744073709551615",
            "18446744073709551616",
            "123456789012345678901234567890",
            "12345678901234567890123.5",
            "1234567890123456789.00",
            "1e23",
            "1e25",
            "1.7976931348623157e308",
            "1e999",
            "-1e-999",
            "5.0",
            "-0",
            "-0.0",
            "0e5",
        ]
        .map(alloc::string::String::from)
        .into();
        // Longer than the length beside a converted number may be.
        texts.push(alloc::format!("{}.5", "1".repeat(300)));
        texts.push(alloc::format!("0.{}", "1".repeat(300)));
        let text = alloc::format!("[{}]", texts.join(","));
        let [kept, converted] =
            [AzaJsonNumbers::WHEN_READ, AzaJsonNumbers::WHILE_PARSING].map(|numbers| {
                let parser = AzaJsonParser {
                    numbers,
                    ..AzaJsonParser::default()
                };
                parser.parse(text.as_str()).unwrap().value.into_owned()
            });
        let told = |document: &AzaJsonDocument<'_>, at: usize| {
            let value = document.root().item(at);
            let Some(crate::AzaJson::Number(number)) = value else {
                panic!("{at}")
            };
            let nearest = number.nearest().to_bits();
            (
                alloc::format!("{number:?}"),
                nearest,
                number.as_u64(),
                number.as_i64(),
            )
        };
        for (at, text) in texts.iter().enumerate() {
            let read = told(&kept, at);
            assert_eq!(read, told(&converted, at), "{text}");
            assert_eq!(read.1, text.parse::<f64>().unwrap().to_bits(), "{text}");
            if let Ok(whole) = text.parse() {
                assert_eq!(read.2, Some(whole), "{text}");
            }
            if let Ok(whole) = text.parse() {
                assert_eq!(read.3, Some(whole), "{text}");
            }
        }
        let whole = |at| told(&kept, at).2;
        assert_eq!(whole(0), Some(90_071_992_547_409_925));
        assert_eq!(whole(1), Some(123_456_789_012_345_670));
    }

    /// Converted where a double is exact, its spelling still at hand; text where it is not.
    #[test]
    fn only_an_exact_double_is_converted_and_keeps_its_spelling() {
        let text = "[1.50,7,-3,0,9007199254740993,5.0,1e999,true]";
        let doc =
            parse_converting(text.as_bytes(), 64, true, true, true, &mut None).expect("clean");
        let read: alloc::vec::Vec<_> = (1..=7).map(|at| (doc.kind(at), doc.number(at))).collect();
        use Kind::{Double, Kept, Number};
        let want = [
            (Double, "1.50"),
            (Double, "7"),
            (Double, "-3"),
            (Double, "0"),
            (Kept, "9007199254740993"),
            (Double, "5.0"),
            (Number, "1e999"),
        ];
        assert_eq!(read, want);
        assert!(
            [1.5, 7.0, -3.0, 0.0]
                .into_iter()
                .eq((1..=4).map(|at| doc.double(at)))
        );
    }
}
