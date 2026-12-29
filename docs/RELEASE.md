# Publish the verified npm archives

Complete release work on this machine; for release checks, do not start OrbStack or provision infrastructure.

The private remote `private` keeps only the pre-publication history, on branch `history`.

In release work, no published predecessor skips historical comparisons, never the compatibility, notes or version machinery required for subsequent releases.

Prepare cleaned archives without publication credentials, then publish only those verified bytes through `.github/workflows/release.yml`. Use `@anizoptera/publish-clean` for both `partial-json-repair` and its search alias; the core package has no runtime dependency on release tooling. Validate its final cleaned archives and preserve those exact bytes through publication and recovery.

Local preparation does not authorize repository creation, version changes, tags, publication, GitHub release finalization or any push but `bun scripts/rust/cpus.ts push`. Each operation needs the maintainer's explicit permission. Keep the sibling UUID-slug repository read-only when comparing procedures.

## Preparation

Include additional non-implementation files only with maintainer approval; a README link grants none. Security and prior-art documents stay outside the package. Repository links remain relative even when their targets are not bundled.

Requalify after any packaged-source change: qualify one unchanged candidate through the full packed optimizer/compression matrix, declarations/resolution, both source runners (including the HTTP framework probe on the HLD compatibility runtimes), corpus, complete-only release machinery and cleaned-archive browser/edge coverage. Enumerate declared members; each must complete its behavior, graph or compiler checks. Empty, filtered, skipped or unrelated passing members leave gaps open. Keep the generic-worker exception outside startup only. Never hide unexplained growth by rewriting a size reference; record an intentional required capability cost beside its design and update only its measured rows after the complete matrix proves behavior and dependency boundaries.

**On an explicit review request:** prepare source and both cleaned packages against HLD.md and docs/API.md. Identify the committed tree and both package integrity values; old candidates cannot qualify changed source. Check metadata, workflow syntax and action pins with existing owners. Reuse checks only for unchanged subjects and conditions; local results prove no remote CI timing. Map each hunk to a request, delete task scratch and leave clean Git. No outside-repository changes, remote write, publication or provisioning is authorized.

Run the complete gate and the HLD runtime qualification before requesting release authorization. Keep the runtime evidence separate from registry credentials. Build before checking packages. The artifact validator must inspect the cleaned archive supplied by publish-clean, never repack inside that callback.

Retain source files for shipped source maps and the worker executor/receiver files for the documented worker build recipe. These are explicit publish-clean unreferenced-file exceptions because an ordinary import graph does not describe those consumers; the artifact and consumer-graph checks still validate their contents and wiring.

Bind retained release inputs to the annotated tag, commit, version, both package names and their archive digests. Use release-artifacts/npm-release only for an explicitly requested release or package review; never store audit logs or heap dumps there. Prepare both packages before uploading either. The alias pins the main package's exact version, so publish the main package first. Retain the original pair after any failure; a successful main upload does not turn a partial release into a completed one-package release.

Generic build cleanup must preserve `release-artifacts/npm-release`: its compressed archives and required integrity inputs enable publication and partial-release recovery. Remove reproducible alias staging separately; remove retained release inputs only when the authorized release lifecycle no longer needs them.

Read the committed changelog section as consumer-facing release notes. Compatibility baselines come only from prior published releases: an API or protocol absent from those releases has no prior contract, even when the package itself has release history. Before a first publication there is no published predecessor; do not invent one from unpublished commits, version labels or local snapshots. Keep Rust/native/WASM out of these artifacts and release notes.

## Public API, notes and versions

Generate the reviewed TypeScript API from shipped declarations with API Extractor. Include every typed public entry and the private declarations those entries require. Compile actual cleaned-package consumers under every supported TypeScript compiler; textual snapshots cannot prove usable types or working exports.

The first publication is `0.1.0` and has no published predecessor. That is the empty-history branch of the release machinery, not permission to omit machinery for subsequent releases. Review the API that will ship; do not impose compatibility with private commits or require deprecation and migration ceremonies for unpublished changes. Later 0.x releases may change their API intentionally; classify and explain their consumer effect without imposing 1.x stability.

Prepare historical comparisons now. Select the newest lower Git release and a distinct older release line when present; verify their npm archives against registry integrity. Compare actual prior and candidate declarations with old-caller witnesses under the supported compilers, and compare package metadata separately. Updating a local API snapshot must not erase those comparisons. Retain the selected history and its verified bytes across retries. No predecessor means an explicit empty comparison, not a fabricated baseline or a skipped future implementation.

A missing selected version in an existing package history, a registry failure or different bytes must stop preparation; never substitute a different baseline. Before classifying a change as breaking, verify the old-caller failure rather than changing notes to accommodate a faulty checker.

When the newest predecessor is a prerelease, also compare the latest distinct stable predecessor. Otherwise a break introduced in a prerelease can disappear from the next stable release's version check. Generate stable-release notes against the latest stable predecessor when one exists, and prerelease notes against the immediate predecessor; only that comparison belongs in consumer notes.

Keep committed changelog prose unchanged. Select its dated release section, check that Unreleased has no remaining notes, and read declared rename pairs with the same Markdown parser so fenced examples cannot impersonate headings. Append generated public declaration changes under Breaking changes, Added and Changed when a published predecessor exists; keep private inventories and duplicate older comparisons out of consumer notes. First-publication notes describe the package's capabilities without an invented API diff. Every release's notes end with each package's compressed size, its JS / source maps / types / sources split and its change from the previous release, then the npm and compare links (`scripts/release-footer.ts`); callers judge an upgrade by them, and the uuid-slug releases set this bar.

Require the main version, alias version, alias's exact dependency and release tag to agree. Publication versions must be valid SemVer and must not be development versions. Version changes, tag creation and publication remain separate authorized operations; Rust versioning and publication stay deferred.

For subsequent versions, classify the full consumer effect: fixes require patch, compatible additions minor, and incompatible changes major or minor before 1.0. A deliberate breaking 0.x release is allowed with the corresponding version and migration notes. Before the first publication retain the planned version. After publication, development versions advance to the required next version with a `-dev` suffix; development-version changes never create tags or publish anything.

## Publication and recovery

Run preparation in a job without npm credentials or OIDC write permission. Transfer the verified archives and retained inputs to the dependent publication job. Use public access, provenance and the Git tag's npm channel: stable versions use `latest`, prereleases use `next`.

If publish-clean repacks during upload, its validation callback must require byte identity with the retained archive before permitting publication. Reuse that proof instead of repeating all consumer tests in the credentialed job. Never regenerate retained evidence after any package has reached npm. Repair a partial release with "Re-run failed jobs" on its original workflow run, which reuses that run's evidence; "Re-run all jobs" repacks and is refused. Actions artifacts expire, so a partial release left past that retention cannot be completed under its version: release the next patch version of both packages instead.

Read npm directly. Only an explicit not-found response means an unpublished version; outages, malformed metadata or different integrity must stop the release. Skip an existing version only after comparing its registry integrity with the retained archive, and verify every newly uploaded version the same way. A retry repairs missing steps without overwriting a published version or moving its tag. After a new upload, wait for npm to serve the version before verifying it or uploading the next package: the registry is eventually consistent, and a not-found right after our own upload means "not yet".

Create the GitHub release, with the reviewed notes, only after npm serves both packages with the reviewed bytes. Do not attach the tarballs: npm hosts them, and its provenance already binds them to the commit and workflow. Never present local checks as remote CI evidence.

## First publication credentials

When separately authorized, put a short-lived first-publication npm token directly into the repository's `NPM_TOKEN` Actions secret. Never put credentials in chat, source files or command arguments. Configure trusted publishing for both npm names with owner `Anizoptera`, repository `partial-json-repair` and workflow filename `release.yml`, no environment, with "Allow npm publish" ticked (the workflow publishes directly, not through `npm stage publish`); read back those settings before deleting the secret and revoking the token. An already-published-version retry skips authentication and cannot prove that trusted publishing works; verify it on the next authorized new version, never create a release solely to test credentials.

## Rust release artifacts

Build from one clean commit and promote only the files consumers receive.

- Use `scripts/rust/cargo.ts` wherever it can run; it owns the toolchain, source-path remapping and
  musl `cdylib` flags. Plain `cargo`/`rustc`/`rustdoc` on this machine's PATH may be Homebrew's, which
  ignores `rust-toolchain.toml` and `+nightly`; for a cargo subcommand the script does not wrap (e.g.
  `cargo public-api`), put `~/.cargo/bin` first on PATH. A target container that calls Cargo directly must carry the same policy.
- Package into a scratch destination, verify the package there, then promote only its `.tgz` or
  `.crate` into the retained set.
- Compatibility-layer execution adds evidence; only `js-adapters/scripts/native-matrix.ts host` produces a
  host record.

## Blockers and slowness

**Slowness alone never blocks development, review or release.** Keep timing misses, regressions and
unknown causes as later optimization work. Before calling anything a blocker, name the demonstrated
failure beyond speed and its user consequence; a missed timing target is not that failure. Keep
correctness, data preservation, resource ownership and working cancellation separate from latency.
Read HLD.md's priorities before classifying a measurement; targets guide improvements, not release holds.

Before carrying a blocker into a plan or status report, inspect its latest failure output and compare
source, conditions and verdict. Keep an unresolved supported-contract failure open until its affected
probe passes on the current candidate and failing runtime; unrelated passes do not qualify it. Separate observed failures from untested members; a plan's old label is not evidence, and a later pass does not explain an earlier failure.

## Writing changelog entries

Write ONLY the consumer effect in a caller's words (what got faster, safer or possible, with a rounded magnitude); NEVER internal types, functions, mechanisms or instruction counts: the changelog is public release notes, not the reasoning record. **New recovery is a capability line, never `Fixed:` (this library adds recovery; `Fixed:` is only for behaviour a released version shipped wrong), and never names where the idea came from ("rivals handle", "other libraries")**: the caller reads what they can now do, not our study. Design reasons, measurements and rejected options live in code comments beside the code and in the plan. Internal refactors, tests, gates, packaging cleanup and repository-link corrections need no entry; shipping a file does not make it a public API. **The Rust crate, native and WASM bindings have never been released: NOTHING about them goes into `CHANGELOG.md` (maintainer ruling), since a change to something never published is no change, and every such line is rewritten anyway when that release is prepared.** THE TELL: your entry starts "Rust:" or names a Rust type or verb.

## Compatibility claims

Before invoking compatibility to preserve a design, add a migration, retain legacy code or ask for compatibility approval, identify the prior published release and exposed contract; read `docs/RELEASE.md` for that comparison. Unreleased APIs, formats, version labels, commits, snapshots and prototypes establish none and require no compatibility machinery.
