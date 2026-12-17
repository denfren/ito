# jsonito

A JSON parser, value model, and lossless editor of JSON text. It is part of the parser suite used by [`ito`](https://github.com/denfren/ito) and is the JSON engine of `ito`.

> **Scope:** Feature scope is mainly driven by ITO's needs. There are known gaps: the crate is intended to be good enough for ITO's use case, not complete coverage of every JSON-adjacent format. Improvements and fixes for gaps are accepted unless they stand contrary to what ITO needs.

> **Development:** Development is driven by LLMs. Tests are the major driver keeping the format parsers and features working, so changes should be test-driven.

Besides valid RFC 8259 JSON it accepts `//` and `/* */` comments (JSONC dialect). It can also parse JSON Lines / concatenated documents into one tree.

**Shared format-crate decisions** (lossless round trip, shape vs value, layered parsing, paths, one-function edits, commit/reparse rule, duplicates/ambiguity, comments/trivia contract, errors/limits, API conventions, testing) are documented centrally in [`crates/yamlito/README.md#shared-format-crate-decisions`](../yamlito/README.md#shared-format-crate-decisions). This README covers jsonito-specific behaviour.

## Quick example

```rust
use jsonito::{LayoutOptions, Seg, Value, edit, parse};

let mut tree = parse("{\n  // the service\n  \"name\": \"web\", \"port\": 80\n}\n").unwrap();

// Read: decode the document to a value.
let value = Value::from_tree(&tree).unwrap();
assert_eq!(value.to_compact(), r#"{"name":"web","port":80}"#);

// Edit: change one value, add one member (laid out like its neighbours).
// Everything else, the comment included, stays byte for byte.
let plain = LayoutOptions::default();
edit::set(&mut tree, &[Seg::key("port")], "8080", &plain).unwrap();
edit::insert_member(&mut tree, &[], "debug", "true", None, &plain).unwrap();

assert_eq!(
    tree.emit(),
    "{\n  // the service\n  \"name\": \"web\", \"port\": 8080, \"debug\": true\n}\n"
);
```

## Architecture

- `lexer` — stateless token scanner (number grammar and comment extension).
- `parser` — recursive descent into a `rowan` tree via a direct green-tree builder; `ParseOptions::{max_depth, multiple_documents, allow_trailing_commas}`; strict/recovering modes share one parser; recovered junk becomes `ERROR` tokens.
- `syntax` — `SyntaxKind`, `SyntaxTree` (root is `STREAM` holding `DOCUMENT`s; tree keeps its `ParseOptions` and parse errors).
- `ast` — typed read-only views (`AstNode`, `Node`, `Stream`, `Document`, `Object`, `Member`, `Array`, `Scalar`), `get`, `children`, `duplicates`, comment/trivia readers. Never decodes.
- `path` — re-exports `itocore`'s `Seg`/`SegBuf`; resolving paths and member lookup (`find_member`, `key_matches`); `Index` on an object is a member position.
- `value` — ordered, duplicate-preserving, spelling-preserving `Value`, `Number`, `DecodeOptions` (`duplicate_keys`, `skip_errors`), `from_tree[_with]`/`from_stream`, `get`/`get_path`/`get_all`/`pairs`/`nth`, `parse[_with]`, writers `to_compact`, `to_json_string[_with]`, `to_multi_string[_with]`, `build[_with]`.
- `layout`, `quoting` — `LayoutOptions`, string decode/quote helpers.
- `edit` — path edits (`set`, `insert_member`, `insert_element`, `remove`/`remove_with`, `rename_key`, `move_member`/`move_element`, `sort_members[_by]`, comment/trivia writes). Each re-resolves its path, builds candidate text, re-parses under the tree options, and installs the re-parsed tree only on success (`splice::install`/`commit` + `itocore::commit::check`).
- `comment`, `trivia`, `splice`, `debug` — comment/trivia engines, shared edit machinery, hidden tree dump.
- `error` — `Error{Parse,Value}`, `ParseError`, `ValueError`, `BuildError`, `LayoutError`, `EditError`, `PathError`, `KeyError`, `NotFinite`, comment/trivia errors, re-exported `itocore` pieces, `Classify`.

## Dialect (RFC 8259 + comments)

Target: JSON per RFC 8259 (consistent with ECMA-404), plus `//` and `/* */` comments.

### Accepted

- Every valid JSON text, with any value at the top level.
- Comments anywhere whitespace is allowed: `// …` and non-nested `/* … */`; comments are trivia and round-trip byte for byte.
- One leading UTF-8 BOM at offset 0.
- Newlines `\n`, `\r\n` or bare `\r`; spaces and tabs. No other Unicode whitespace.
- Repeated object keys remain in the tree in order. Keyed reads/edits report ambiguity (`ast::KeyError`, `AmbiguousKey`, `EditError::AmbiguousKey`); `Value::get_all`, `Value::pairs`/`nth` and `Seg::Index` read by position; `ast::duplicates` reports repeats without decoding; `DecodeOptions::duplicate_keys` controls decode (`Keep`/`Last`/`First`/`Error`). Parsing itself never rejects duplicates.
- Lone-surrogate escapes (`"\ud800"`) parse and round-trip as valid JSON text; decoding to a Rust `String` fails (`ValueErrorKind::LoneSurrogate`).
- Numbers of any magnitude/precision: tree and `Value::Number` keep spelling; `as_i64`/`as_f64` are views that may return `None`.

### Rejected by default

No trailing commas (opt-in below), single quotes, unquoted keys, `NaN`/`Infinity`, hex numbers, leading `+`/leading zeros, or raw control characters in strings. A number/literal may not run into a following word character (`01`, `1.`, `nullx`, `1-2` are single bad tokens).

### Trailing commas (opt-in)

`ParseOptions::allow_trailing_commas` (default `false`) accepts one comma after the last member/element (`[1, 2,]`, `{"a": 1,}`), like JSONC in VS Code config files. A comma with no preceding item (`[,]`, `[1,,]`, `{,}`) stays an error. The tree remembers the option; an insert at the end of a container that already ends with a comma keeps the trailing comma.

### Nesting limit

Containers nest at most `ParseOptions::max_depth` (default `DEFAULT_MAX_DEPTH` = 128, same as `serde_json`); deeper input is a `ParseError` of kind `DepthLimit`, and `Value::build`/`to_json_string` return `BuildError::TooDeep`. A source above 4 GiB is refused with a `Syntax` error (see TODO for alignment with toml/hcl `TooLarge`).

### Documents and recovery

- `parse` expects exactly one document and rejects trailing content. With `ParseOptions::multiple_documents`, a source may hold several values (JSON Lines / concatenated JSON) as one tree rooted at `STREAM` with `DOCUMENT` children, addressed via `Seg::Document(i)`. Without that option, paths start in the first document; an `Index` is always an array index.
- A document is leading trivia + one value + trailing trivia. Trailing trivia takes whitespace/comments through the first newline (same-line `// note` belongs to the preceding value); if only trivia remains after the last value, all of it belongs to that value, so documents tile the source exactly.
- Values need no separator when unambiguous (`{}{}`, `[1][2]`, `"a""b"`, `1 2`); `12` is one number.
- `parse_recover` never fails, returns a lossless tree plus all errors (capped at 100 with `TooManyErrors`); the first error equals strict `parse`. Junk is kept in `ERROR` tokens. `Value::from_tree`/`from_stream` refuse recovered trees (`ValueErrorKind::Recovered`) unless `DecodeOptions::skip_errors`.

### Comments, trivia and editing specifics

- Slots: leading (own-line run above an item, no blank line), key (after `:` when the value is on a later line, or after an opener such as `{ // c`), trailing (same line after item/comma). The opener comment is the key slot.
- Replacing a comment keeps the `//` or `/* */` marker and spacing; a new comment is `//`; `*/` inside `/* */` text is refused (`CommentErrorKind::InvalidChar`). Writing a comment never changes non-comment tokens.
- Trivia gaps: `trivia_before`/`after`/`inside` plus `trivia_comma` (gap between an item and its comma; JSON only). Reads/writes follow the shared trivia contract; `set_trivia_*_with` and `TriviaOptions { comments }` can disable comments.
- Paths: object keys are strings; a non-string `Key` is `UnsupportedKey`; `Seg::Index` on an object is a member position. An item without a value (`{"b": @}`, recovered trees only) is not addressable. `MoveRoot` is an edit error variant specific to jsonito.
- Edit layout copies neighbours and preserves trailing-comma style; edits are never applied to a tree that adds errors. A refused edit leaves the tree unchanged.

## Development and tests

Commands work from the workspace root (`just jsonito <recipe>`) or inside `crates/jsonito`:

| Recipe | What it does |
|---|---|
| `just test` | `cargo test` on the host; extra args: `just test --test conformance` |
| `just test-container` | full suite in the container (Apple container/podman/docker; `CONTAINER=` overrides) |
| `just lint` | `cargo fmt --check` + `cargo clippy --all-targets -D warnings` |
| `just fmt` / `just doc` | format / API docs with warnings denied |
| `just bless` | regenerate reviewed expected lists (`JSONITO_BLESS=1` for conformance/differential) and review the diff |
| `just shell` | interactive shell in the test container |

Tests include unit tests, golden edits/errors, comments/opener/comma/trivia, duplicates, trailing commas, hardening, scaling, snapshots, property/differential tests against `serde_json`, conformance over vendored corpora, fuzzing and review regressions. `PROPTEST_CASES=<n>` increases property cases; `FUZZ_ROUNDS` scales fuzzing where supported.

### Fixture provenance

Vendored fixtures are pinned/read-only (`tests/fixtures/vendor.sh` re-creates them from the pins below); each directory keeps its `LICENSE`. `.gitattributes` marks fixtures `-text` where line-ending/encoding preservation matters.

| Directory | Upstream @ pin | License | Files / use |
|---|---|---|---|
| `tests/fixtures/JSONTestSuite/` | nst/JSONTestSuite `1ef36fa` (2024-11-22) | MIT | 318 files; `y_` must parse, `n_` reject, `i_` round-trip/no-panic; 3 `n_` comment files are accepted by design (reviewed in `tests/conformance-expected-failures.txt`) |
| `tests/fixtures/nativejson-roundtrip/` | miloyip/nativejson-benchmark `478d572` | MIT | 27 minified JSON files; `Value::to_compact` must equal the file byte for byte |
| `tests/fixtures/JSON-Schema-Test-Suite/` | json-schema-org/JSON-Schema-Test-Suite `e2a68a1` | MIT | 93 files (~1.1 MB valid JSON): parse, round-trip and match `serde_json` |

Differential differences from `serde_json` (currently 19: comments, BOM, lone surrogates, huge numbers) are reviewed in `tests/differential-expected-differences.txt` and are intentional dialect choices.

## License

MIT, see `LICENSE`. Vendored fixtures keep their upstream licenses listed above.
