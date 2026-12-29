# File locations

**A project or crate root holds only its root files: the one top-level file per governing role. Every other prose file is documentation and lives in the `docs/` beside its tree (`docs/`, `rust/docs/`).**

Root files, one per role, closed list:

| Role | File |
|---|---|
| What the project is | `README.md` |
| What it must be (design authority) | `HLD.md` |
| What is planned next | `ROADMAP.md` (`rust/ROADMAP.md` for the Rust tree) |
| What changed per release | `CHANGELOG.md` |
| How agents work in the tree | `AGENTS.md` (`CLAUDE.md` links to it) |
| How contributors work | `CONTRIBUTING.md` |
| Security policy | `SECURITY.md` |
| How consumers' agents use the package | `CONSUMER-AGENTS.md` |

Documentation is a file that details ONE subject under those roles (an API contract, a design review, conformance rules, chunk-boundary rules, release steps). It never sits at a root, however important its subject.

A new file goes to a root only when it takes a role missing from this table, and only with the maintainer's approval of the new role; otherwise it is documentation.

## Public docs

HLD.md is agent-only. Public docs (README, SECURITY, CHANGELOG, CONSUMER-AGENTS, `docs/API.md`,
`docs/PRIOR-ART.md`, `docs/MIGRATION.md`) NEVER name or link it; state the guarantee or reason
itself. CONSUMER-AGENTS.md ships as `dist/AGENTS.md`: guidance for agents USING the package, not
for agents working here.
Repository links MUST be relative. Before adding non-implementation package files, get maintainer approval; README links grant none.
