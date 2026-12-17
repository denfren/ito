# itocore

Shared vocabulary for the four format crates (`yamlito`, `jsonito`, `tomlito`, `hclito`): paths and typed keys, error building blocks, edit input fragments, remove/comment/trivia contracts, limits, positions and the edit commit check.

`itocore` is not a parser and does not depend on any format crate. The format crates re-export the pieces users need, so consumers normally depend on a format crate rather than `itocore` directly. `dotenvito` intentionally does not use `itocore` (it is line-based with no shared CST machinery).

The cross-format design rules live in [`crates/yamlito/README.md#shared-format-crate-decisions`](../yamlito/README.md#shared-format-crate-decisions). This README documents the shared vocabulary itself.

## Contents

- `comment` — `CommentSlot` (`Leading`/`Key`/`Trailing`), `CommentError`, `CommentErrorKind`, `CommentHint`, `check_comment_text`. Implementations of the shared comment reader/writer contract; format crates supply the placement model.
- `commit` — `TextEdit` (`replace`/`replace_range`/`insert`/`delete`), `Splice` constructors (including `replace_len`/`insert_len` for tree-based edits), `apply_edits`/`apply_splices`, and the edit commit check used after every edit. It compares errors before/after by kind, message hash and splice-adjusted offset (not by count), and maps offsets through non-overlapping sorted splices. A format crate builds candidate text, re-parses under the tree's options, and installs the re-parsed tree only if no new error is introduced.
- `error` — format-agnostic error pieces embedded by crate `EditError`/`KeyError` types:
  - `Classify`/`ErrorClass` categorization;
  - `NotFound`, `IndexOutOfRange`, `WrongKind`, `NodeKind`, `InputKind`;
  - `KeyExists`, `AmbiguousKey`, `Occurrence`, `KeyTypeMismatch`, `UnsupportedKey`;
  - `InvalidInput`, `Unrepresentable`, `Internal`;
  - `Located` for diagnostic offsets with default `line_col`, `position` and word `text_range` helpers.
  Caller mistakes are never `Internal`; `Internal` means a crate bug.
- `fragment` — `Fragment`: written edit content is either format text (kept as written) or a `&Value` (written in the document's style).
- `key` — typed path keys `Key`, `KeyBuf`, `KeyKind`, `UnsupportedKey`. Formats use typed keys where their grammar distinguishes key types (e.g. YAML integer keys); formats with string keys reject non-string steps.
- `layout` — `Newline` (LF/CRLF) and `TooWide` shared layout error piece; each format adds its own layout option checks (`LayoutOptions::check`).
- `limits` — `DEFAULT_MAX_DEPTH` = 128, `MAX_ERRORS` = 100, `depth`, `exceeds_depth`. A format may define a lower/higher hard limit (e.g. HCL `HARD_MAX_DEPTH` = 512) but shares the defaults and error cap semantics.
- `path` — `Seg` (`Key`/`Index`/`Document`), `SegBuf`, `Children` (typed result of listing child paths), `DisplayPath`/`describe`/`describe_buf` for path rendering, `segs`/`to_bufs` conversions. `Seg::Document` is valid only as the first segment in formats with multiple documents.
- `pos` — byte positions and ranges: `TextSize`/`TextRange`/`TextLen` (`text-size` types), `line_col`, `text_range`, `text_size`, `word_range`, `LineCol`.
- `text` — dependency-free text helpers with explicit `LineBreakPolicy` (`LfAndCrLf` for TOML/HCL/JSON edits vs `LfCrLfAndCr` for YAML): `bom_len`/`BOM`, `line_break_len[_at]`, `line_start`, `line_end`, `after_line`, `line_ending`, `lines_with_breaks`, `split_lines[_exact]`, `indent_at[_line_start]`, `column[_from_line_start]`, `shorten`/`excerpt`. Keeps format-specific newline policies local rather than silently normalizing bytes.
- `trivia` — `RemoveOptions` (`comment`, `blank_before`, `blank_after`) with `BlankPolicy`, `TriviaError`, `TriviaErrorKind` (`NoGap`, `NotTrivia`, `ChangesValue`, `LineBreak`, `StaleHandle`, `Rejected`), `check_trivia_lines`; line-lexer helpers `trivia_line_col`, `not_trivia_in_lines`, `check_trivia_lines_with`; plus shared blank-line tidying helpers used by format removal code. Trivia reads/writes are lines without line ends (`""` is a blank line, `{}` clears); writes must lex as whitespace/comments and leave decoded meaning unchanged.
- `cst` (macros only) — `rowan_language!`, `emit_tokens!`, `syntax_kind_split!`, `ast_node_trait!` and `ast_node!` expand in the format crates so `itocore` itself never depends on `rowan`; HCL's `Ctx`/absolute-offset AST stays local.

## Contracts and guidance

- **Format-agnostic only:** put syntax-specific logic in the format crate; `itocore` holds vocabulary and checks that all four crates share. Do not add a `yaml`/`json`/`toml`/`hcl` special case here.
- **Shared contract changes ripple:** changing path/error/comment/trivia/commit semantics requires updating all four format crates, their re-exports, alignment tests (`tests/align.rs`, `tests/alignment.rs`) and the canonical shared-decisions section in `crates/yamlito/README.md`.
- **Errors are data:** shared error pieces are structured and `Classify`-able; format crates wrap them in their own error enums. Keep `Internal` reserved for crate bugs and use `InvalidInput`/`Unrepresentable` for caller-visible refusals.
- **Commit check is exact:** it is not enough for an edit to keep the same number of errors; it must not add one, matching kind/message/splice-adjusted offset. Preserve this when adding splice forms.
- **Comments/trivia:** obey the slot and gap contracts from the yamlito README. Writers use one function per slot (`set_*`/`remove_*`), never `Option<&str>` setters or `clear_*`, so option arguments remain available.
- **No heavy dependencies:** `itocore` depends only on `text-size` and `thiserror`; keep the vocabulary lightweight. Rowan integration stays macro-based (`cst`) rather than adding a `rowan` dependency.
- **Error caps stay local:** the format crates stop recovery at different points and attach different `TooManyErrors` offsets/messages/remaining-input markers, so capping remains in each parser/diagnostic layer; only `Located` and the shared error pieces are centralized.

## Development

Tested transitively through the four format crates (their alignment/API/trivia/comment/edit suites). From the workspace root use `just test` or per-crate `just <crate> test`; `cargo test -p itocore` also runs any crate-local tests.

## License

MIT, see `LICENSE`.
