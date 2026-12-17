# hclito

An HCL (native syntax) parser, value model, and lossless editor of HCL text. It parses HCL and nothing else (no `.tf.json`/JSON syntax). It is part of the parser suite used by [`ito`](https://github.com/denfren/ito) and is the HCL engine of `ito`.

> **Scope:** Feature scope is mainly driven by ITO's needs. There are known gaps: the crate is intended to be good enough for ITO's use case, not a complete HCL implementation. Improvements and fixes for gaps are accepted unless they stand contrary to what ITO needs.

> **Development:** Development is driven by LLMs. Tests are the major driver keeping the format parsers and features working, so changes should be test-driven.

**Shared format-crate decisions** (lossless round trip, shape vs value, layered parsing, paths, one-function edits, commit/reparse rule, duplicates/ambiguity, comments/trivia contract, errors/limits, API conventions, testing) are documented centrally in [`crates/yamlito/README.md#shared-format-crate-decisions`](../yamlito/README.md#shared-format-crate-decisions). This README covers hclito-specific behaviour.

## Quick example

```rust
use hclito::{Document, LayoutOptions, Seg, Value};

let plain = LayoutOptions::default();
let mut doc = Document::parse("# web\nname = \"web\"   # the service\nport = 80\n").unwrap();
assert!(doc.diagnostics().is_empty());

// Everything else stays byte for byte; new text copies the layout.
doc.set(&[Seg::key("port")], "8080", &plain).unwrap();
doc.set(&[Seg::key("debug")], &Value::Bool(true), &plain).unwrap();
assert_eq!(
    doc.text(),
    "# web\nname = \"web\"   # the service\nport = 8080\ndebug = true\n"
);

let value = doc.value().unwrap();
assert_eq!(value.get("name").unwrap().and_then(|v| v.as_str()), Some("web"));
```

## Architecture

HCL is read in **three lazy layers**, each tolerant of errors in the layers above it; a higher layer runs only when a value is accessed:

1. **Structure** (`structure.rs`, `scan.rs`) — bodies, attributes, blocks. A value is one raw token; any text gets a tree; block labels are identifiers or opaque strings; the only judgement is where a value ends (first line break outside brackets/strings/heredocs; unbalanced brackets cut at end of line).
2. **Expressions** (`expr.rs`) — `RawExpr::parse()` reads a raw value into expressions/traversals/operators/templates; numbers keep source text; strings/heredocs are opaque leaves scanned by shared scanners.
3. **Templates** (`template.rs`) — `StringExpr::template()`/`HeredocExpr::template()` read literal runs and `${…}`/`%{…}` sequences, validate escapes and directives; nested sequences parse lazily.

Modules:

- `syntax`, `lexer`, `scan` — kinds/tree and shared bound-recursive scanners.
- `ast` — typed views (`ast/mod.rs`), path lookup (`ast/get.rs`: `get`, `children`), comment readers (`ast/comment.rs`), trivia readers (`ast/trivia.rs`), `duplicates` (`ast/dup.rs`). Every view carries a `Ctx` with absolute document offset and the tree's `ParseOptions`, so `range()` is document-relative and nested parsing uses the document's options. Views are snapshots; after an edit re-navigate from `Document::root()` or by path.
- `value` — `Value`, `Number` (exact decimal semantics from spelling; `as_i64`/`as_f64` on access), `DecodeOptions`, literal-only decoding (`value/decode.rs`; template/label decoding lives here), writing (`to_hcl_string[_with]` body, `to_expr_string[_with]`, `build[_with] -> SyntaxTree`).
- `scalar`, `quoting`, `path`, `layout`, `options`, `diag` — shared scalar rules (unescape/NFC/heredoc dedent/number spellings/literal keys), `itocore::Seg` path step mapping, layout/options, and `diagnostics()` (errors from all layers by reading every value/string/template; a `Document`'s own `structure_errors` are layer 1 only).
- `edit` — path-addressed edits planned as `TextEdit`s (`edit::plan`) and applied with `apply_checked`: `set`, `insert_member`/`insert_element`/`insert_item`, `remove`/`remove_with`, `rename_key`, `move_*`, `sort_members[_by]`, comment/trivia writes. `edit/comment.rs` and `edit/trivia.rs` hold planners. `document.rs` — `Document`: owns text + tree + errors/options and exposes the same operations as methods; it exists because layers 2/3 parse lazily from text slices.
- `error` — parse/value/build/layout/edit errors and kinds, all with offsets/kinds and re-exported `itocore` pieces; `Classify` for edit errors.

## Dialect (HCL native syntax v2.25.0)

Target: HCL 2 native syntax as specified by `hashicorp/hcl` v2.25.0. HCL's JSON syntax is out of scope.

### Accepted

- **Bodies:** attributes (`a = 1`), blocks with identifier/string labels, one-line blocks (`b { a = 1 }`: at most one attribute, closing `}` on the same line). A multiline block's `}` must be on its own line.
- **Expressions:** numbers, `true`/`false`/`null`, quoted strings and heredocs (`<<EOT`, `<<-EOT`) with `${…}`/`%{…}` and `~` strip markers, tuples, objects (`=` or `:`; commas or line breaks), calls with `...` expansion and `ns::name`, traversals (`.a`, `[expr]`, `.0`, `.*`, `[*]`), unary `-`/`!`, binary operators with HCL precedence, `?:`, parentheses, `for` expressions over tuples/objects.
- **Comments:** `#`, `//`, `/* */`; `\n`/`\r\n` preserved.

### What each layer reports

- Layer 1: lines that are not attributes/blocks, missing values, unclosed blocks/brackets, two items on one line, unterminated labels.
- Layer 2: expression grammar errors, unterminated strings/heredocs.
- Layer 3: bad escapes, unclosed `${`/`%{`, empty interpolation, bad directives (`%{ wat }`), unpaired/unclosed `if`/`else`/`endif` and `for`/`endfor` per template, template sequences in block labels.

`diagnostics()` merges all layers in source order; `parse`/`Document::parse` are strict at every layer; `parse_recover` never fails and returns layer-1 errors (capped at 100 + `TooManyErrors`).

### Deviations and limits

- **Identifiers** follow UAX #31 (`_` or Unicode `ID_Start` followed by `ID_Continue` or `-`). String/heredoc values decode NFC; tree keeps source text.
- **Numbers:** source text is kept; `as_i64` accepts exact integral values (`1e3` -> 1000), `as_f64` is IEEE; HCL arbitrary precision is not modelled (integers beyond 2^53 exact only as text); `Number` equality/hash/keys use decimal spelling, never `f64`; `TryFrom<f64>` refuses NaN/infinity.
- **Decode is literal-only:** variables, calls, operators, `for` are `NeedsEvaluation`; unary `-` is accepted only before a number. Heredoc `<<-` strips the smallest leading Unicode-whitespace indent of lines with content; blank and whitespace-only lines are left as written.
- **Multiline strings:** a raw newline inside a quoted string is an error by default; `ParseOptions::with_multiline_strings(true)` accepts HCL 1-era multiline strings (newline becomes part of the string; unclosed strings run to EOF).
- **One depth number:** `ParseOptions::max_depth` (default 128, hard max `HARD_MAX_DEPTH` = 512) counts everything that deepens the tree—blocks, brackets, braces, parentheses, calls, unary, `?:`, `for`, nested templates and chains (`a + b + c`, `a.b.c`, `a[0][0]`). Past the limit the rest of the value is kept as an `ERROR` token (round-trip preserved) and one `DepthLimit` error is reported; decoding uses the same tree options.
- **Template scanner bound:** at most 512 levels of strings inside interpolations inside strings; deeper text is treated as unclosed (no stack overflow). Every layer starts counting at the leaf so scanners agree.
- **Unclosed sequences:** an unclosed `${`/`%{` makes every enclosing sequence unclosed, cuts its string at end of line, and makes the rest of that string/heredoc sequence-free (its `${` are text; one error) so hostile input stays linear.
- **Call expansion:** `...` must follow the last argument directly before `)`.
- **Escape validity:** `\u`/`\U` must be Unicode scalar values (no surrogates or >U+10FFFF).
- **BOM/line endings:** a BOM only at offset 0 is first-line trivia and edits keep it first; BOM elsewhere or a bare `\r` is an error; only space/tab are whitespace.
- **Reserved-word details:** `for` after `{`/`[` always starts a `for` expression (`[for]`/`{ for = 1 }` are errors; writer/edits quote a key named `for`); legacy index `a.0.1` parses as number `0.1` and is an error when chained.
- **Heredocs:** a closing marker at EOF without a line break is unterminated; an edit that would create one adds the line break; placement/Unrepresentable rules keep the marker on its own line.
- **Unbalanced bracket recovery:** an unbalanced bracket cuts its value at the first line's end; a stray `}` inside a value ends it.
- **Edit formatting:** edits do not realign existing lines or add blank lines around blocks. New attributes pad to a neighbour's aligned `=` column when aligned (or `LayoutOptions::align_equals`), and new text matches neighbour indentation. Heredoc fragments are inserted verbatim (indentation is string data).
- **Object keys:** a parenthesized key `(k)` is evaluated in HCL, so decoding rejects it (`NeedsEvaluation`) unless it holds a literal; a number key is its exact decimal string (`{1.0 = 2}` -> key `"1"`). Keys are always strings: a typed key step is `UnsupportedKey`.
- **Repeated attributes parse by design.** HashiCorp's parser rejects two `a = 1` attributes in one body; hclito parses, round-trips, loads and edits them by position. `ast::duplicates(&tree)` reports repeated attribute names per body (not inside expressions; repeated blocks and attribute/block clashes are not reported) without decoding. `DecodeOptions::duplicate_keys` decides at decode (strict default, or `Last`/`Keep`). Keyed reads/edits fail with `AmbiguousKey`; positional access uses `Value::pairs`/`nth` or `Seg::Index`. Corpus tests verify that every file Go rejects solely for repeated attributes has non-empty `duplicates()` and every Go-accepted file has none.
- **Source >4 GiB** gets a marked empty tree (`TooLarge`) and refuses edits/decoding.

### Comments and trivia

- Comments: leading = whole-line `#`/`//`/one-line `/* */` directly above an item (a multi-line `/* */` never attaches); trailing = same line at end of item; key comment exists for blocks only (after opening `{` when the body starts next line, `b { # here`). Replaced comments keep their marker (`#`/`//`/`/* */`; `*/` in `/* */` text is `InvalidChar`) and spacing rules; a new comment is `#`.
- Trivia gaps (`ast::trivia_before/after/inside`, `edit::set_trivia_*`) cover whole lines between body items (header/footer) and inside an empty block or comment-only file; a multi-line `/* */` is several lines. There is no gap (`Ok(None)`/`NoGap`) in a one-line block, empty `{}`, or beside a multi-line `/* */` sharing a line with an item. Object-literal entries and tuple elements have comments (leading/trailing) but **no trivia gaps**.
- `edit::remove_with(RemoveOptions)` controls whether the attached comment run goes and how blank lines collapse; default removal tidies. A refused slot is `CommentError`. Readers on views return `Option<String>` (`Some("")` bare marker); path readers return `Result<Option<_>, KeyError>` (`is_not_found` for unresolved paths, including trivia readers).

### Edits

- Path-addressed edits re-resolve paths against the current tree; paths work on trees with parse errors. An edit is installed by `apply_checked`, which re-parses (all layers, uncapped) and refuses only if it *adds* an error (`itocore::commit::check`: kind + message hash + splice-adjusted offset). Editing/fixing broken documents is the point. A refused caller edit is `WouldBreak`; a planned edit in an already-broken document that cannot be placed is `Unrepresentable`; `Internal` means a planner failed on an error-free document; a path running through an unparsable value is `UnparsableValue`.
- Fragments are validated standalone and strictly (one expression/item, no errors at any layer, no trailing line comment) so they cannot close an outer bracket or add a second item. `set` may replace an unparsable value (it never reads the old one).
- `add`/`insert_item` is HCL's own operation (bodies hold attributes and blocks); `sort_members` uses `SortOrder`; moves/sorts take `&LayoutOptions` and re-indent.
- `Document` is a thin convenience over the free functions (text + tree + errors/options) because lazy layers parse from slices; every method delegates to a public layered function.
- `EditError` embeds `itocore` pieces (`NotFound`, `IndexOutOfRange`, `WrongKind(NodeKind)`, `AmbiguousKey`, `KeyExists`, `UnsupportedKey`, `InvalidInput`, `Unrepresentable`, `Comment(CommentError)`, `Trivia(TriviaError)`, `Layout`, `RemoveRoot`, `Internal`) plus HCL's `UnparsableValue`, `InvalidEdits`, `WouldBreak`; all `Classify`. There is no `AstNode` trait (views carry `Ctx`/absolute offsets so `cast(SyntaxNode)` cannot exist); `ValueErrorKind::Syntax` is kept for lazy layers.

## Development and tests

Commands work from workspace root (`just hclito <recipe>`) or `crates/hclito`:

```sh
just test            # host toolchain (cargo test)
just test-container  # full suite in the container (Apple container/podman/docker)
just lint          # fmt --check + clippy -D warnings
just doc           # docs with warnings denied
just snapshots     # accept insta snapshots under tests/snapshots/; review diff
just bench         # criterion benchmarks; `just bench-check` runs each once
just bless         # regenerate conformance/known-failures.txt; review diff
just reference     # HashiCorp Go parser over fixtures/mutants (container/network)
just corpus        # optional real-world .tf corpus (git-ignored tests/upstream/)
just corpus-reference  # regenerate corpus-verdicts.txt (container)
```

Tests cover API/ast/errors/layers/paths/comments/trivia/duplicates/edits/property edit model/roundtrip/hardening/fuzzing/scaling/snapshots/oracle/conformance/corpus/review regressions. `HCLITO_FUZZ_ITERS` scales fuzzing. `tests/conformance/known-failures.txt` tracks only mutation ratchets against `hcl-rs` (48 false-accepts/256 false-rejects at time of writing; Go agrees with hclito on those; no fixture failures).

### Fixture provenance

Vendored fixtures are pinned/read-only; re-create with `tests/conformance/vendor.sh` (pins there too), then review diff and update this table.

| Directory | Upstream @ commit | License | Contents |
|---|---|---|---|
| `tests/conformance/hashicorp-hcl/specsuite` | hashicorp/hcl v2.25.0 (`00057cf`, latest release) | MPL-2.0 | official language spec suite: `.hcl` input, `.t` expected result/diagnostics, `.hcldec` schema; 15 inputs |
| `.../hashicorp-hcl/fuzz-hclsyntax`, `fuzz-hclwrite` | same | MPL-2.0 | Go fuzz seed corpora (7 + 29 files; config parsers) |
| `tests/conformance/hcl-rs/specsuite` | martinohmann/hcl-rs `53778ae` (crate 0.20.1) | MIT OR Apache-2.0 | spec-suite subset + extra heredoc cases; 7 inputs (no `.hcldec`) |
| `.../hcl-rs/testdata` | same | MIT OR Apache-2.0 (derived from terraform-aws-modules, Apache-2.0) | real Terraform small/medium/large/deeply-nested; 4 files |
| `tests/conformance/tree-sitter-hcl/corpus` | tree-sitter-grammars/tree-sitter-hcl `64ad627` (v1.2.0) | Apache-2.0 | grammar test corpus; inputs extracted, S-expressions ignored; 15 files/102 cases |
| `tests/conformance/python-hcl2` | amplify-education/python-hcl2 `ac094f7` | MIT | integration inputs (`hcl2_original` + `specialized`; 13 + 7 `.tf`); JSON outputs not vendored |

Not vendored: `tree-sitter-hcl/example/real_world_stuff` (~1900 `.tf` files, mixed licenses; `fetch-real-world.sh` copies at pinned commit to git-ignored `tests/upstream/`, or baked `/opt/corpus` in the test image; verdicts in `tests/conformance/corpus-verdicts.txt`, regenerate with `just corpus-reference`); hashicorp/hcl Go unit tests (follow-up); HCL JSON suites (out of scope). `tests/conformance/reference/main.go` records accept/reject from HashiCorp's Go `hclsyntax` (authority) into `tests/conformance/reference-verdicts.txt` and literal heredoc values as `cty` JSON into `tests/conformance/reference-values.txt` via `just reference`; plain `cargo test` is Go-free. `hcl-rs` is a second opinion only.

## License

MIT, see `LICENSE`. Vendored fixtures keep their upstream licenses listed above.
