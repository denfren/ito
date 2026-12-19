# Changelog policy

Track user-facing changes to `dotenvito` in [`CHANGELOG.md`](CHANGELOG.md).

User-facing means changes to the public API and behavior that affect users: exported types, functions, methods, options, parse/emit/edit results, error behavior, limits, layout, and formatting rules. Internal refactors, tests, benchmarks, and docs-only edits do not need an entry unless they change user-visible behavior.

When a change has user-facing behavior, add a concise entry under `## [Unreleased]` in the matching Keep a Changelog category: `Added`, `Changed`, `Deprecated`, `Removed`, `Fixed`, or `Security`. Use a Markdown bullet that says what changed and what users should do instead when behavior or the API changes. Create `## [Unreleased]` only when adding an entry; do not commit an empty Unreleased section.

Keep released version headings as `## [x.y.z] - YYYY-MM-DD` (ISO date). On release, rename an existing Unreleased heading to the version and date; release tag commits add the released heading when no Unreleased section exists. Do not rewrite released sections.

Release tags use the combined per-package convention: `dotenvito-v<semver>` (for example `dotenvito-v0.1.0`) on the shared release commit, alongside `ito-v<semver>` and the other published crate tags. Only `ito-v<semver>` tags trigger the release workflow. Use the package's combined tag in compare links: `https://github.com/denfren/ito/compare/dotenvito-vPREV...dotenvito-vNEW` (first release: `https://github.com/denfren/ito/releases/tag/dotenvito-vX.Y.Z`).
