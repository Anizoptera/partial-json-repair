//! What a word spells, and what a quote, a line break or a run of characters means in damaged text.
//!
//! Each rule is stated once here and reads code units, so every reader asks the same one.

pub(crate) mod form;
mod literal;
pub(crate) mod quoted;

pub(crate) use literal::{Cut, Literal, NonJson, cut_literal, literal_of, literal_prefix};
pub(crate) use quoted::{
    ForeignOpener, QuoteFollower, apostrophe_verdict, foreign_string, foreign_text, quote_verdict,
};
