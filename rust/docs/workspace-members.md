# Rust workspace members

Read before adding or changing a workspace member, its manifest or its lint opt-in.

- Gate the product crate and unpublished conformance runner; the runner compiles against the public
  API and catches unusable API changes.
- Add `[lints] workspace = true` to every member; Cargo does not inherit workspace lints implicitly.

## The bench workspace

`bench/` has its own bare `[workspace]` so it stays outside the product gate, so no gate compiles it: after changing a public signature, run `bun ../scripts/rust/cargo.ts check --manifest-path bench/Cargo.toml` (from `rust/`), or `ab.ts` fails to build at every ref until someone fixes it. Its `target/` is untracked.
