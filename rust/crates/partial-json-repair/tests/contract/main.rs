//! Compile public contract tests together to avoid a compiler and linker invocation per module.
//! Each module still calls the external crate; tests share no parser state.

mod corpus_splits;
mod decimal_spelling;
mod deep_values;
mod deserialize;
mod errors;
mod escaped_delimiters;
mod foreign_literals;
mod gather;
#[cfg(feature = "report")]
mod later_values;
mod let_go;
mod log_records;
mod long_escapes;
#[cfg(feature = "normalize")]
mod normalize;
#[cfg(feature = "normalize")]
mod normalize_arithmetic;
#[cfg(feature = "normalize-json")]
mod normalize_json;
#[cfg(feature = "normalize")]
mod normalize_lookup;
#[cfg(feature = "normalize")]
mod normalize_records;
#[cfg(feature = "normalize")]
mod normalize_split;
#[cfg(feature = "normalize")]
mod normalize_text;
mod number_spelling;
mod numbers_while_parsing;
mod object_members;
mod odd_units;
mod open_view;
mod parse_stream;
mod parse_stream_async;
mod presets;
mod preview;
mod preview_pacing;
mod quoted_recovery;
#[cfg(feature = "std")]
mod random_damage;
mod read_source;
#[cfg(all(feature = "report", feature = "serde"))]
mod recovery_deliveries;
mod repair_dropped;
mod root_filter;
#[cfg(feature = "schema")]
mod schema;
mod selection;
mod serialize;
mod slice_edges;
mod source_places;
mod stream_closed;
mod stream_input;
mod strict_values;
mod string_access;
mod string_lists;
mod stringify;
mod summary;
mod surrogate_replacement;
mod utf16_input;
mod utf16_scanner;
mod utf8_recovery;
mod view_cut;
mod views;
mod whitespace_recovery;
