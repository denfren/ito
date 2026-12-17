# tomlito

A TOML 1.1 parser, value model, and lossless editor of TOML text. It is part of the parser suite used by [`ito`](https://github.com/denfren/ito) and is the TOML sibling of `jsonito`, `yamlito` and `hclito`.

> **Scope:** Feature scope is mainly driven by ITO's needs. There are known gaps: the crate is intended to be good enough for ITO's use case, not complete coverage of every TOML library feature. Improvements and fixes for gaps are accepted unless they stand contrary to what ITO needs.

> **Development:** Development is driven by LLMs. Tests are the major driver keeping the format parsers and features working, so changes should be test-driven.

**Shared format-crate decisions** (lossless round trip, shape vs value, layered parsing, paths, one-function edits, commit/reparse rule, duplicates/ambiguity, comments/trivia contract, errors/limits, API conventions, testing) are documented centrally in [`crates/yamlito/README.md#shared-format-crate-decisions`](../yamlito/README.md#shared-format-crate-decisions). This README covers tomlito-specific behaviour.

## Quick example

```rust
use tomlito::{Seg, Value, edit, parse};

let mut tree = parse("# build\n[package]\nname = \"x\"   # the name\nversion = \"1.0\"\n")?;
let package = Seg::key("package");
edit::set(&mut tree, &[package, "version".into()], "\"1.1\"", &Default::default())?;
edit::set(&mut tree, &[package, "edition".into()], &Value::from("2024"), &Default::default())?;
assert_eq!(
    tree.emit(),
    "# build\n[package]\nname = \"x\"   # the name\nversion = \"1.1\"\nedition = \"2024\"\n"
);

let value = Value::from_tree(&tree)?;
assert_eq!(value.get_path(&[package, "name".into()]).and_then(Value::as_str), Some("x"));
```

## Architecture

- `lexer`/`parser` — TOML is context-sensitive; the parser drives token scanning and emits events into a hand-built rowan green tree. `parse[_with]`, `parse_recover[_with]`, `ParseOptions`.
- `syntax` — `SyntaxKind`, `SyntaxTree`; `ast` — typed read-only views, `AstNode`, `get`, `children`, `duplicates`, `leading_comment`/`trailing_comment`, `trivia_before/after/inside`. Never decodes.
- `value` — ordered `Value` (`String`, `Integer`, `Float`, `Boolean`, `Datetime`, `Array`, `Table`), `from_tree[_with]`, `DecodeOptions`, table/duplicate policy, `get_path`, `pairs`/`nth`. `get_mut`/`get_path_mut` helpers exist only in tomlito among the format crates.
- `build` — `to_toml_string[_with]`, `build`.
- `layout`, `datetime`, `scalar`, `outline`, `comments`, `path` — layout checks, date-time types, scalar validation/decoding, logical key paths, comment model, re-exported `itocore` paths.
- `edit` — path edits (`set`, `insert_member`, `insert_element`, `remove`/`remove_with`, `rename_key`, `move_member`/`move_element`, `sort_members[_by]`, comment/trivia writers, `restyle` for table spelling between `[section]`, dotted keys and inline tables). Every edit is re-parsed with the tree's `ParseOptions` and checked by `itocore::commit`; table values and `ERROR` lines have special repair rules below.
- `error` — parse/value/build/edit errors, `LayoutError`, comment/trivia errors, re-exported `itocore` pieces, `Classify`.

## Dialect (TOML 1.1.0)

Target: TOML v1.1.0. There is no 1.0 mode; every valid 1.0 document is valid 1.1. Implemented 1.1 additions: `\e` and `\xHH` escapes, optional seconds in times/date-times, and multiline inline tables with comments/trailing commas. All 681 `toml-test` v2.2.0 `files-toml-1.1.0` cases pass.

### Input and layers

- Source is UTF-8 `&str`. A leading BOM is accepted only at offset 0. Newlines are `\n`/`\r\n` (mixed freely, preserved); a bare `\r` is an error. Control characters outside allowed newlines/tabs are errors everywhere, including comments and strings. Missing final newline is fine.
- `parse` validates structure and every scalar: bad syntax, unterminated strings/brackets, invalid escapes/non-scalar code points, invalid numbers/date-times (ranges, underscores, leading zeros, offsets), integers outside `i64`, finite floats overflowing `f64`, and depth limits are parse errors.
- `Value::from_tree` applies TOML table rules and rejects duplicate keys, redefined tables and tables defined where rules close them (`ValueErrorKind::{DuplicateKey, Redefined, NotATable}`). The tree of such a document still exists and is editable.

### Duplicate keys and table redefinition

- The tree keeps every entry/section, repeated or not. `ast::duplicates(&tree)` reports repeats without decoding.
- Decoded value is strict by default (`DuplicateKeys::Error`); `DecodeOptions::with_duplicate_keys(DuplicateKeys::Last)` lets later definitions replace earlier ones. (Other format crates resolve repeats with their own policies; see each crate README and the central decisions.)
- Logical paths address tables; a repeated key path is `EditError::AmbiguousKey`/`ast::KeyError::Ambiguous`. A decode clash names both definitions (later offset, earlier in `ValueError::first`).
- Table rules: keys defined once per table; `[a.b]` implicitly creates `a`, and `[a]` may later make it explicit once; dotted keys create/extend tables in the same section but cannot define their own header; dotted keys cannot reach into a header-created table; inline tables and static arrays (including arrays of inline tables) are complete and cannot be extended; `[[a]]` starts a new array-of-tables element and nested headers belong to the most recent element.

### Values

- **Strings:** all four TOML forms; escapes `\b \t \n \f \r \e \" \\ \xHH \uHHHH \UHHHHHHHH`; non-scalar Unicode escapes are errors. Multi-line strings drop the first newline, support line-ending backslash trimming, up to two quotes touching the closing delimiter, and keep CRLF/LF as written. Multi-line strings are not keys.
- **Integers:** `i64`; decimal with optional sign (`+0`/`-0` are 0), no leading zeros; `0x`/`0o`/`0b` forms without sign and case-insensitive digits; `_` only between digits. `Integer` keeps spelling; equality compares numeric value.
- **Floats:** `f64`; `inf`/`nan` with optional sign (`nan` sign not kept; `nan == nan`), fraction/exponent with underscores. `Float` keeps spelling; equality compares numeric value. Finite overflow is an error; underflow becomes 0.
- **Booleans:** `true`/`false`.
- **Date-times:** local date/time/date-time and offset date-time in one `Datetime` struct (`Date`/`Time`/`Offset` options, `kind()`); `T`/`t`/space separators; `Z`/`z` or `±hh:mm`; months/days/leap years checked; seconds up to 60; years 0000–9999; nanoseconds kept, further fraction digits truncated; `Display` writes canonical RFC 3339 with seconds; no timezone arithmetic or offset normalization.
- **Keys:** bare keys ASCII `A-Za-z0-9_-`, or basic/literal strings; whitespace around dots allowed; `""` is legal, empty bare key is not.
- **Arrays:** may mix types, span lines, contain comments and trailing commas.

### Limits and recovery

- Nesting depth is `ParseOptions::max_depth` (default 128), counting arrays/inline tables plus tables created by keys/headers (`a.b.c = 1` is depth 2; `[a.b.c]`/`[[a.b]]` depth 3; header depth adds to keys below). Deeper input is `DepthLimit`.
- `parse_recover` never fails: a bad header or entry becomes one `ERROR` token through the end of its line (or rest of text after `MAX_ERRORS` = 100 plus `TooManyErrors`) and parsing continues on the next line; output remains lossless.
- A source above 4 GiB yields a marked empty tree (`SyntaxTree::is_too_large`, kind `TooLarge`); decoding/editing is refused. `Value::from_tree` rejects recovered trees (`ValueErrorKind::Recovered`); edits are allowed on them when no new error is introduced.

### Comments, trivia and edits

- Leading/trailing comments only: TOML has no key comment slot (`set_key_comment` is always `CommentErrorKind::NoSlot` naming the trailing slot; `remove_key_comment` succeeds as a no-op). Own-line comments above a header belong to that `TABLE`; comments belong to the item they sit above/after and move with moves/sorts/inserts.
- Replacing a comment keeps the padding before `#` and whether a space follows it; a new comment is `# text`. A table written only as dotted keys or as the implicit parent of deeper sections has no node: reading returns `None`, setting a comment is `NoSlot`, removing succeeds.
- Trivia gaps (`before`/`after`/`inside`) are the whitespace/comment lines between items, with `inside` valid in a multiline inline table that already spans lines (never inside a single-line `{ }`); writes must be whitespace/Toml comments and preserve decoded value.
- `remove` / `remove_with(RemoveOptions)` takes the attached comment run and tidies blanks; reordering/insert/move keep comments with items. A BOM is not content; the first line starts after it.
- Paths are logical (`["a","b","c"]` addresses the same key in `[a.b]`, dotted keys or inline tables); `[[a]]` elements are indexed in source order. Non-string `Key` is `UnsupportedKey`, `Seg::Document` is invalid input, and an index step into a table is `WrongKind` (value layer `Value::get_path` reads a positional table entry, as in siblings).
- Edit departures: `set` on a table replaces it in place with the old spelling (section/dotted/inline) for `&Value`, or writes text as given; empty-path `set` is `WrongKind`; positions past the end are `IndexOutOfRange`; an `ERROR` line starting `key = ...` is addressable (`set` repairs after `=`, `remove` removes the line, `insert_member` of that key is `KeyExists`); missing tables are created as sections after the nearest existing ancestor (or inline when ancestor is inline); arrays of tables accept new elements only as tables/`[[section]]`. No `move_to` across tables and no `move_*_with`; `restyle` refuses tables without a node, tables with inner comments, or array-of-tables elements.
- There are no public quoting helpers in tomlito yet, and no `as_u64` on `Value`; see TODO for shared API gaps.

## Development and tests

Commands work from the workspace root (`just tomlito <recipe>`) or inside `crates/tomlito`:

| Recipe | What it does |
|---|---|
| `just test` | `cargo test` on the host (extra args: `just test '--test conformance'`) |
| `just test-container` | suite in the container (`CONTAINER=` overrides) |
| `just lint` / `just fmt` / `just doc` | fmt+clippy `-D warnings` / format / docs with warnings denied |
| `just bench` | criterion benchmarks (`-- --test` smoke check) |
| `just bless` | regenerate known-failure lists (`TOMLITO_BLESS=1`) and insta snapshots; review the diff |
| `just shell` | interactive shell in the container |

The `toml` crate is the differential oracle; conformance/oracle/differential known-failure lists under `tests/known-failures/` are empty (681/681 cases pass). Tests include roundtrip, properties, differential/edit-model/build properties, goldens, comments/trivia, hardening, fuzzing, scaling, snapshots and review regressions. `TOMLITO_FUZZ_ITERS` scales fuzzing; `PROPTEST_CASES=<n>` increases property cases.

### Fixture provenance

- `tests/fixtures/toml-test/` — vendored upstream `toml-lang/toml-test` tag `v2.2.0`, commit `ce08da1d...c05c`, MIT (© TOML authors; see `toml-test/LICENSE`). Contains 262 valid + 484 invalid `.toml` files plus expected tagged JSON; tests use `files-toml-1.1.0` (214 valid + 467 invalid = 681 cases); `files-toml-1.0.0` is vendored but not run. `.gitattributes` keeps `*.toml` `-text` for CRLF fixtures. Re-vendor with `TAG=<tag> tests/fixtures/vendor.sh`, then `just bless` and review.
- `tests/snapshots/` — insta CST snapshots generated by tests (not vendored; `just bless` rewrites them).

Not vendored: toml spec examples (already in the corpus), `toml-test-data` crate (same data), real-world TOML files/fuzz corpora (no licence-clean pinned collection yet; add per project with license noted).

## License

MIT, see `LICENSE`. The vendored toml-test corpus keeps its MIT license in `tests/fixtures/toml-test/LICENSE`.
