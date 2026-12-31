// GENERATED from `rust/crates/boundary/src/configuration.rs` by its test
// `generated_encoder_is_current`; never edit by hand. Rewrite with
// `PJR_WRITE_GENERATED=1 bun scripts/rust/cargo.ts test --manifest-path rust/Cargo.toml -p partial-json-repair-boundary generated_encoder_is_current`.

export const WIRE_SIZE = 112;

/** Each header field: its byte offset and how the host writes it. */
export const WIRE_FIELDS = {
  max_depth: { offset: 0, kind: "u64" },
  max_errors: { offset: 8, kind: "u64" },
  diagnostics_max_entries: { offset: 16, kind: "u64" },
  max_buffer: { offset: 24, kind: "u64" },
  max_scalar: { offset: 32, kind: "u64" },
  max_retained: { offset: 40, kind: "u64" },
  recover: { offset: 48, kind: "u64" },
  custom_dangerous_keys: { offset: 56, kind: "span" },
  required_keys: { offset: 64, kind: "span" },
  selection_skip: { offset: 72, kind: "span" },
  selection_select: { offset: 80, kind: "span" },
  cut_suffix: { offset: 88, kind: "span" },
  diagnostics: { offset: 96, kind: "u8" },
  on_dangerous_key: { offset: 97, kind: "u8" },
  locations: { offset: 98, kind: "u8" },
  null_prototype: { offset: 99, kind: "u8" },
  exact_numbers: { offset: 100, kind: "u8" },
  object_only: { offset: 101, kind: "u8" },
  repair_broken: { offset: 102, kind: "u8" },
  occurrences: { offset: 103, kind: "u8" },
  fail_fast: { offset: 104, kind: "u8" },
  keep_script_escapes: { offset: 105, kind: "u8" },
  selection_present: { offset: 106, kind: "u8" },
  safe_text: { offset: 107, kind: "u8" },
} as const;

export type WireField = keyof typeof WIRE_FIELDS;

/** Parser settings fixed by the binding. */
export const FIXED_BY_BINDING = ["duplicate_keys", "for_writing", "numbers"] as const;

export const DIAGNOSTICS_TAGS = ["off", "on", "all"] as const;
export const DANGEROUS_KEY_TAGS = ["keep", "drop", "reject"] as const;

/** Each switchable repair kind Rust serves: its `recover` bit and Rust's default (a kind the host does not know keeps it). */
export const RECOVER_BITS = {
  "unclosed-string": { bit: 0, default: true },
  "unclosed-object": { bit: 1, default: true },
  "unclosed-array": { bit: 2, default: true },
  "trailing-comma": { bit: 3, default: true },
  "missing-comma": { bit: 4, default: true },
  "missing-colon": { bit: 5, default: true },
  "single-quote": { bit: 6, default: true },
  "unquoted-key": { bit: 7, default: true },
  "quote-mismatch": { bit: 8, default: true },
  "missing-quote": { bit: 9, default: true },
  "guessed-string-end": { bit: 10, default: false },
  "extra-colon": { bit: 11, default: true },
  "bracket-mismatch": { bit: 12, default: true },
  "comment-removed": { bit: 13, default: true },
  "non-json-literal": { bit: 14, default: true },
  "invalid-escape": { bit: 15, default: true },
  "unquoted-string": { bit: 16, default: true },
  "invalid-number": { bit: 17, default: true },
  "hex-number": { bit: 18, default: true },
  "binary-number": { bit: 19, default: true },
  "octal-number": { bit: 20, default: true },
  "numeric-separator": { bit: 21, default: true },
  "leading-zero-number": { bit: 22, default: false },
  "bom-removed": { bit: 23, default: true },
  "duplicate-key": { bit: 24, default: true },
  "dropped-member": { bit: 25, default: true },
  "literal-case": { bit: 26, default: true },
  "null-alias": { bit: 27, default: true },
  "leading-dot-number": { bit: 28, default: true },
  "trailing-dot-number": { bit: 29, default: true },
  "leading-plus-number": { bit: 30, default: true },
  "escaped-delimiter": { bit: 31, default: true },
  "non-json-whitespace": { bit: 32, default: true },
  "missing-brackets": { bit: 33, default: true },
  "unquoted-root-string": { bit: 34, default: false },
  "string-concatenation": { bit: 35, default: true },
  "foreign-quote": { bit: 36, default: true },
  "doubled-quote": { bit: 37, default: true },
  "unescaped-quote": { bit: 38, default: true },
  "javascript-escape": { bit: 39, default: true },
  "ellipsis-removed": { bit: 40, default: true },
  "wrapper-call": { bit: 41, default: true },
  "tuple": { bit: 42, default: true },
  "members-in-array": { bit: 43, default: true },
  "premature-close": { bit: 44, default: true },
  "schema-key-alias": { bit: 45, default: true },
  "schema-key-typo": { bit: 46, default: false },
  "schema-number-cast": { bit: 47, default: true },
  "schema-extra-key": { bit: 48, default: true },
  "schema-candidate": { bit: 49, default: true },
} as const;
