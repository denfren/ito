# Changelog policy

Track user-facing changes to `ito` and `ied` in [`CHANGELOG.md`](CHANGELOG.md) (the same file as the repository root `CHANGELOG.md`).

User-facing means:
- the scripting interface: modules, functions, methods, options, error messages, and exposed types or values;
- the `ito` and `ied` CLI: flags, output, exit codes, and path/environment handling;
- behavior changes in parsing that can affect users, including the format modules' parse, emit, edit, strictness, and limit behavior.

Before finishing a change, add a concise entry under `## [Unreleased]` in the matching Keep a Changelog category: `Added`, `Changed`, `Deprecated`, `Removed`, `Fixed`, or `Security`. Use a Markdown bullet that says what changed and what users must do differently; do not list internal refactors, tests, or docs-only edits unless they change behavior.

Keep headings as `## [Unreleased]` and released versions as `## [x.y.z] - YYYY-MM-DD` (ISO date). On release, rename the Unreleased heading to the version and date and add a fresh Unreleased section above it. Do not rewrite released sections.
