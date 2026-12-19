# Changelog policy

Track user-facing changes to `dotenvito` in [`CHANGELOG.md`](CHANGELOG.md).

User-facing means changes to the public API and behavior that affect users: exported types, functions, methods, options, parse/emit/edit results, error behavior, limits, layout, and formatting rules. Internal refactors, tests, benchmarks, and docs-only edits do not need an entry unless they change user-visible behavior.

Before finishing a change, add a concise entry under `## [Unreleased]` in the matching Keep a Changelog category: `Added`, `Changed`, `Deprecated`, `Removed`, `Fixed`, or `Security`. Use a Markdown bullet that says what changed and what users should do instead when behavior or the API changes.

Keep headings as `## [Unreleased]` and released versions as `## [x.y.z] - YYYY-MM-DD` (ISO date). On release, rename the Unreleased heading to the version and date and add a fresh Unreleased section above it. Do not rewrite released sections.
