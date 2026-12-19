# Changelog policy

Track user-facing changes to `ito` and `ied` in [`CHANGELOG.md`](CHANGELOG.md) (the same file as the repository root `CHANGELOG.md`).

User-facing means:
- the scripting interface: modules, functions, methods, options, error messages, and exposed types or values;
- the `ito` and `ied` CLI: flags, output, exit codes, and path/environment handling;
- behavior changes in parsing that can affect users, including the format modules' parse, emit, edit, strictness, and limit behavior.

When a change has user-facing behavior, add a concise entry under `## [Unreleased]` in the matching Keep a Changelog category: `Added`, `Changed`, `Deprecated`, `Removed`, `Fixed`, or `Security`. Use a Markdown bullet that says what changed and what users must do differently; do not list internal refactors, tests, or docs-only edits unless they change behavior. Create `## [Unreleased]` only when adding an entry; do not commit an empty Unreleased section.

Keep released version headings as `## [x.y.z] - YYYY-MM-DD` (ISO date). On release, rename an existing Unreleased heading to the version and date; release tag commits add the released heading when no Unreleased section exists. Do not rewrite released sections.

Release tags use the combined per-package convention: `ito-v<semver>` for `ito`/`ied` on the shared release commit, alongside `<crate>-v<semver>` tags for the published crates. The release workflow triggers only on `ito-v<semver>` tags. Use `ito-v<semver>` in compare links: `https://github.com/denfren/ito/compare/ito-vPREV...ito-vNEW` (first release: `https://github.com/denfren/ito/releases/tag/ito-vX.Y.Z`).
