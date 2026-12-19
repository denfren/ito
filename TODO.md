# TODO

Open implementation gaps, known differences and ideas. Remove items when resolved and update the affected crate README/tests.

## Shared format-crate API gaps

The four format crates (`yamlito`, `jsonito`, `tomlito`, `hclito`) share their core decisions (see `crates/yamlito/README.md#shared-format-crate-decisions`). Remaining accepted/deferred API differences:

- **Path-reader error types:** `ast::get` returns `KeyError` in json/toml/hcl but `PathError` in yaml; json comment/trivia readers return `PathError` while its `ast::get` returns `KeyError`. A canonical shared `PathError`/`KeyError` is a breaking public error-shape decision: the enums differ in variant names (`Ambiguous` vs `AmbiguousKey`, `Unsupported` vs `UnsupportedKey`, `InvalidPath` vs `InvalidInput`), hcl adds `UnparsableValue`, yaml `ast::PathError` adds `KeyTypeMismatch` (instead of `UnsupportedKey`), and yaml `value::key::PathError` is a deliberately narrow lookup-only subset. Keep the per-crate enums until a cross-format caller or deliberate API alignment needs one.
- **Layout error envelope:** json/toml/hcl wrap only `TooWide`, while yaml adds `IndentZero` (a real YAML-only constraint) and custom `Display`/`source` wording against a format-specific `MAX_WIDTH` (9, vs 16/32/16 elsewhere) and options (`seq_indent`, `align_equals`, `trailing_newline`, `blank_lines`); sharing one public `LayoutError` would be a breaking API alignment decision and would misrepresent each format's constraints, so each crate owns its layout error for now.
- **Sources above 4 GiB:** toml and hcl produce `ParseErrorKind::TooLarge` with a marked empty tree; json refuses with a `Syntax` error; yaml has no guard (`rowan` `TextSize` is `u32`). Adopt the toml/hcl shape consistently and add a yaml guard when large sources matter.
- **`as_u64`:** available on json/hcl/toml/yaml `Value` (`Option<u64>`; `Some` for a non-negative integer, `None` otherwise — toml/yaml integers are `i64`, so they cannot hold `u64::MAX`).
- **Public quoting helpers:** yaml, json and hcl expose a `quoting` module (`quote_string`, key formatting); toml has none. Add when a caller needs it.
- **`SyntaxKind` helpers:** `is_comment` in yaml/json only; `is_value` in yaml/json/toml; hcl has `is_expr`. Harmonize only if callers rely on them.
- **Hidden `debug::dump`:** present in yaml/json only.
- **Plan/apply split:** `TextEdit` planners and `Document` exist only in hcl; other crates mutate by re-parsing. A dry-run API in other crates would need planning.
- **`get_mut` family:** `Value::get_mut`/`get_path_mut`/`is_*` helpers exist only in toml.

## Trivia and comment edge cases

- **HCL object-literal entries and tuple elements:** comments work there, but `trivia_before`/`trivia_after` are `nil`/`NoGap` (gaps exist only between body items and in an empty block/document). Comment and trivia disagree until gaps exist for them.
- **JSON opener comment edge:** with `"k": // a` newline `{ // b`, `key_comment` reads `a` and `b` has no address. `trivia_comma` is JSON-only.
- **Typed-handle trivia:** node-level trivia methods exist only on HCL `Document`; other crates offer path-level `ast::trivia_*` / `edit::set_trivia_*` only.
- **Accepted writer edge cases:** bare `# ` reads as `""` and writes back as `#`; in a mixed-spacing leading block the first line with text decides the marker/spacing; HCL trims trailing whitespace in comments.

## yamlito

- Add an explicit source-size guard (>4 GiB) matching the other format crates.
- Triage remaining reviewed expected lists when touching parser/decoder behaviour:
  - `tests/corpus-expected-failures.txt` (real-world corpus decode/reject gaps)
  - `tests/differential-expected.txt` (differences vs `saphyr`/`serde_yaml_ng`, many intentional/dialect-driven)
  - `src/tests/regressions.rs` regression coverage for historical bugs.
- `tests/suite-expected-failures.txt` is currently empty; keep it empty or document/review any new entry.

## jsonito

- The reviewed baseline contains 3 comment-related `n_` false-accepts (`tests/conformance-expected-failures.txt`): JSONC comments are accepted by design. Keep this documented if the fixture list is revisited.
- `tests/differential-expected-differences.txt` holds 19 cases where jsonito intentionally differs from `serde_json` (comments, BOM, lone surrogates, huge numbers). Review only if dialect policy changes.

## tomlito

- No open conformance/oracle/differential failures: `tests/known-failures/{conformance,differential,oracle}` are empty. Keep them empty or explicitly review any addition.
- Remaining ideas are covered by the shared API/trivia lists above.

## hclito

- No open conformance fixture gaps. `tests/conformance/known-failures.txt` holds only mutation-ratchet counts against `hcl-rs` (hcl-rs is more lenient than HashiCorp's parser; Go verdicts agree with hclito). Keep the ratchets reviewed and improving.
- Repeated attributes parse by design (the one known difference from HashiCorp's parser); keep the corpus check that every Go rejection of this kind is reported by `ast::duplicates`.

## dotenvito

- Build conformance corpora for the `compose`, `node`, `systemd` and `posix` presets; currently they are approximations written from tool documentation and are not checked against the tools' test suites.
- Not modelled yet:
  - systemd `;` comment lines and exact systemd quoting rules
  - Compose handling of bare `KEY` beyond what `Resolver::with_env` offers
  - interpolation default-word quoting corner cases (`${A:-"x"}` keeps quotes as data)
  - non-ASCII key characters
- Add rows/grammar support together if any of these become supported (parser branch, writer branch, hint, README row, tests).

## Ideas / quality improvements

- Consider a shared `PathError` if cross-format tooling needs one (see first section).
- Keep `ito --doc` topics and `ito/help.rs` in sync for any new/changed module behaviour.
- When adding new fixture sources, pin them in the vendor script, record provenance/license in the crate README, and update the reviewed expected lists with a reviewed diff.
