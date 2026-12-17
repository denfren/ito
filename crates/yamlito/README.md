# yamlito

A YAML 1.2 parser, a value model, and a lossless editor of YAML text. It is part of the parser suite used by [`ito`](https://github.com/denfren/ito) and is the YAML engine of `ito`.

> **Scope:** Feature scope is mainly driven by ITO's needs. There are known gaps: the crate is intended to be good enough for ITO's use case, not a complete YAML implementation. Improvements and fixes for gaps are accepted unless they stand contrary to what ITO needs.

> **Development:** Development is driven by LLMs. Tests are the major driver keeping the format parsers and features working, so changes should be test-driven.

This README is both the yamlito documentation and the canonical home of the **shared format-crate decisions** for `yamlito`, `jsonito`, `tomlito` and `hclito`.

## Quick example

```rust
use yamlito::{LayoutOptions, Seg, Value, edit, parse};

let mut tree = parse("# deployment\nname: web   # the service\nports:\n    - 80\n").unwrap();

// Read: decode the document to a value.
let value = Value::from_tree(&tree).unwrap();
assert_eq!(value.get("name").unwrap(), Some(&Value::String("web".into())));

// Edit by path. Everything else stays byte for byte, and the new
// sequence is indented the way the document indents.
let layout = LayoutOptions::default();
let tags = Value::Array(vec!["blue".into()]);
edit::insert_member(&mut tree, &[], "tags", &tags, None, &layout).unwrap();
edit::set(&mut tree, &[Seg::key("name")], "api", &layout).unwrap();

assert_eq!(
    tree.emit(),
    "# deployment\nname: api   # the service\nports:\n    - 80\ntags:\n    - blue\n"
);
```

## Shared format-crate decisions

This section is the central contract for the four `*ito` format crates (YAML, JSON, TOML, HCL). The sibling READMEs link here instead of duplicating these rules. `dotenvito` is intentionally separate (line-based, explicit `Dialect`, no `rowan`/`itocore`).

### Goals and layering

- **Lossless round trip first:** `parse(s).emit() == s` for every input that produces a tree, including comments, whitespace, quoting style, line endings and a missing final newline. Anything that would break this loses.
- **Tree is shape, value is meaning:** `syntax`/`ast` describe structure and never decode or name `Value`; `value` reads the tree and never imports `edit`; `edit` works on structure and takes paths plus text or `&Value`. Helpers needed by both sides live in neutral modules (key matching, scalar decoding, quoting, layout/style).
- **Layered parsing:** structure is parsed first and values/expressions/templates are read lazily on access. Errors in a value do not damage the tree or its neighbours. One bad value must not stop a document from being parsed, read or edited around it.
- **`parse` vs `parse_recover`:** strict parsing returns `Result`; `parse_recover` never fails and returns a lossless tree plus all errors (capped at `MAX_ERRORS` = 100 with a `TooManyErrors` marker). A recovered tree can be edited as long as the edit introduces no new error. Decoding a recovered tree is an error unless explicitly skipped where a format supports it.
- **Format crates are standalone:** shared vocabulary lives in `crates/itocore` and is re-exported from crate roots so users do not depend on `itocore` directly.

### Paths and handles

- Paths are `itocore::Seg` sequences (`Key`, `Index`, `Document`), with typed `Key` values (`Key::Integer`, etc.) where formats distinguish key types. `Seg::Document(n)` is the first segment only in formats that support multiple documents.
- Paths are re-resolved against the current tree on every access/edit. There are no stale handles in the main API; yamlito additionally provides an explicit handle-addressed layer (`edit::node`) for tree walks, where handles are stale after a write.
- Repeated keys/paths are **ambiguous**, never guessed: keyed lookups and edits return `AmbiguousKey`/`KeyError`/`EditError::AmbiguousKey`; positional APIs (`Value::pairs`/`nth`, `Seg::Index`, `Value::get_all` where present) remain available.
- `ast::duplicates(&tree)` reports repeated keys/definitions from structure without decoding values. Decode options decide whether and how duplicates become a `Value`.

### Editing

- One function per operation (`set`, `insert_member`, `insert_element`, `remove`/`remove_with`, `rename_key`, `move_member`/`move_element`, `sort_members[_by]`, comments, trivia, format-specific operations). A crate omits operations its format cannot express; impossible methods are absent rather than stubbed.
- Written content is `impl Into<itocore::Fragment>`: format text (kept as written) or a `&Value` (written in the document's style). Writing edits take `&LayoutOptions` last; `LayoutOptions::check()` rejects unrepresentable widths/options up front. There is no `_value`/`_with` matrix.
- **Commit rule:** an edit builds candidate text, re-parses it under the tree's own `ParseOptions`, and installs the re-parsed tree only if it introduces no new error. Errors are matched by kind, message and splice-adjusted offset, not merely counted (`itocore::commit::check`). A refused edit leaves the tree untouched. `Internal` means a crate bug; caller mistakes are `InvalidInput`, unrepresentable choices are `Unrepresentable`/`Layout`/`Comment`/`Trivia`.
- New text copies layout from neighbouring items (indentation, separators, line endings, flow/block style, trailing commas, quote style). An empty container follows the document's own style. Caller fragments are validated on their own so one cannot close an outer bracket or add a second item.
- Removing an item takes its attached comment run and tidies surrounding blank lines by default; `RemoveOptions` (`comment`, `blank_before`, `blank_after` with blank policies) selects other behaviour.

### Comments and trivia

- Comment slots are **leading** (own-line comment block directly above an item), **key** (after `key:`/opener when the value starts on a later line, where the format has such a slot) and **trailing** (same line after the item, where applicable). Comments attach downward and move with an item when it is inserted, moved or sorted.
- Readers (`ast::leading_comment`, `key_comment`, `trailing_comment` and views) return `Result<Option<String>, E>`: `Ok(None)` for absent, `Some("")` for a bare marker, `Err` for a path naming no item (`is_not_found()`). Writers are `set_<slot>_comment(.., &str)` and `remove_<slot>_comment`; there is no `clear_*` and no `Option<&str>` setter, so option arguments stay free.
- Replacing a comment keeps the marker and spacing rules of the format (e.g. `//` vs `/* */`, padding before `#`, whether a space follows); a new comment uses the format's default marker. Removing a comment that does not exist succeeds where representable; unsupported slots are `NoSlot`/`CommentError`.
- **Trivia** is the whitespace and comment lines between tokens, addressed as gaps: `ast::trivia_{before,after,inside}` / `edit::set_trivia_*` (plus format extras such as `trivia_comma`). Reads return `Result<Option<Vec<String>>, E>`: verbatim lines without line ends, `""` for a blank line, `Ok(None)` for no such gap, `Err` for a path naming nothing/ambiguous/invalid. Writes are refused unless every line lexes as whitespace or a comment of the format and the decoded value is unchanged (`TriviaErrorKind::{NoGap, NotTrivia, ChangesValue, LineBreak, StaleHandle, Rejected}`). `{}` clears a gap.
- `remove` operates on the comment run directly above an item (detached comments stay), tidies blank lines and keeps the two sides as one merged run per the blank policies.

### Errors, limits and robustness

- Errors are structured: parse/value errors carry a kind enum, byte offset and message, with `line_col(source)` and range helpers. Edit errors embed shared `itocore` pieces (`NotFound`, `IndexOutOfRange`, `WrongKind`, `AmbiguousKey`, `KeyExists`, `InvalidInput`, `Unrepresentable`, `Internal`, `UnsupportedKey`, plus format-specific variants) and implement `Classify` (`ErrorClass`). No stringly-only error channels.
- Shared limits: `DEFAULT_MAX_DEPTH` = 128 (a crate may have a hard maximum, e.g. `hclito` 512) and `MAX_ERRORS` = 100. Depth counts everything that deepens the tree, including chains in HCL. Decoding/building uses the tree's options.
- Inputs must stay linear and recursion bounded on hostile/deep input; no stack overflow, no accidental quadratic behaviour. Scaling tests compare 4n input time against n (linear ~4, quadratic ~16). The parsers build green trees directly where `rowan`'s deep-node cache would be quadratic.
- Performance is not a product goal; edits re-parse and trees are rebuilt rather than patched in place. Correctness and predictable complexity come first.
- Sources larger than a tree can address (>4 GiB where `TextSize` is `u32`) are handled per crate (`TooLarge` or equivalent; see each crate's notes/TODO).

### Shared API conventions

- Entry points: `parse`, `parse_with(&ParseOptions)`, `parse_recover[_with]`; options structs are `#[non_exhaustive]` with `Default` and `with_*` builders. Option semantics use the same names across formats where they apply (`max_depth`, `duplicate_keys`, `documents`/`multiple_documents`, layout widths, newline).
- Value layer: `Value::from_tree[_with]`, `from_node[_with]`, `Value::parse[_with]`, accessors (`get`, `get_path`, `pairs`, `nth`, `items`, `as_*`), writers `to_<fmt>_string[_with]`/`build[_with]`. Values are ordered and preserve source spelling where the format distinguishes spellings; conversions that lose information are explicit (`to_plain` in yamlito, etc.).
- Typed AST access: `ast::root(&tree)` (typed root), `ast::get(tree, path) -> Result<Option<Node>, _>`, `ast::children(tree, path)` (child paths), `ast::duplicates`; ast readers return `Result<Option<_>, E>`.
- Format-specific capabilities are documented in the crate README. A crate leaves out operations its format cannot express; where an operation exists but a mode is unsupported, the error explains why.

### Testing and fixtures

- Every crate keeps alignment tests for shared shapes, error goldens, round-trip/properties, fuzz/hardening, linear-time scaling, snapshots where used, and conformance/differential checks against independent references.
- Reviewed expected-failure/difference lists fail in both directions: a new failure is a regression, and a listed entry that now passes must be removed. Regenerate with the crate's `just <crate> bless` / `*_BLESS=1` and review the diff.
- Vendored fixtures are pinned, read-only, and retain their own upstream licenses; each crate README records provenance. Never edit vendored fixtures in place; re-vendor with the pinned script.

## yamlito architecture

- `lexer`/`parser` — text to a rowan syntax tree; `parse`, `parse_with`, `parse_recover[_with]`, `ParseOptions`.
- `syntax` — `SyntaxKind`, `SyntaxTree`; `ast` — typed read-only views (documents, collections, scalars, anchors, tags, comments; `ast::get`, `children`, comment/trivia readers). `ast/gap.rs` decides trivia gaps; `edit/trivia.rs` writes and checks them.
- `value/` — `Value`, decode (`DecodeOptions`), key equality/lookups (`PathError`), `to_plain`, access, write (`to_yaml_string`, `build`), serde (`from_value`), schema resolution.
- `path`, `keymatch` — typed `Seg`/`Key` and one key-matching rule shared by tree paths and value lookups.
- `layout`, `quoting`, `style`, `shared` — layout/quoting/scalar-decoding helpers shared by value and edit layers.
- `edit/` — path-addressed edits (`paths.rs`), handle-addressed layer (`edit::node`), documents, anchors, style/placement, reordering/transfer, comments and trivia. Every edit reparses and checks via `itocore::commit::check`; `EditError` embeds `itocore` pieces.
- `fixers` — whole-document checked rewrites with `FixReport`; fixers refuse trees with parse errors.
- `canonical` — deterministic canonical text built from `value::document_shapes` + `Value::to_multi_string_with`, with optional comments restored through the edit comment APIs; tree `fixers` fallback when shaping fails.
- `error` — `ParseError`/`ParseErrorKind`, value/edit errors, positions; `debug` — tree dump.

## yamlito dialect (YAML 1.2.2)

Target: YAML 1.2.2. YAML 1.1 behaviour is never the default; opt-in compatibility is `MergeKeys::On` and the YAML 1.1 fixers. `%YAML 1.1` changes nothing.

### Accepted beyond the common YAML subset (per spec)

- Multi-line plain scalar continuation at the document root, folding with spaces; mapping-key-like lines, block indicators and document markers end it.
- A bare document after `...` without needing `---`.
- Multi-line plain scalars in flow context folding to spaces; flow terminators/`: ` still bound them.
- Properties (`&anchor`, `!tag`) before a key attach to the key scalar; properties alone make a zero-width null scalar node.
- Empty/implicit-null mapping keys in block/flow mappings and sequences, explicit `?` entries, and `:` alone as `{null: null}`.
- Collections and aliases as implicit keys (including with properties and in compact positions); flow sequence single pairs with properties on the key.
- Tabs as separation after `-`, `?`, `:` and before comments (not as block/flow/quoted indentation).
- `%` inside a node/plain scalar continuation (not only at column 0); comments on block scalar headers; compact block collections as explicit keys/values; BOM at stream start or before later documents (not elsewhere).

### Anchors, aliases and merge keys

- Tree keeps anchors/aliases as written; decoding expands aliases as copies of the anchored node, binding to the most recent anchor in the same document (anchors do not cross documents). Undefined/recursive aliases are decode errors.
- Expansion limits: `max_alias_depth` (5), `max_expanded_nodes` (1,000,000) per decode; `expand_aliases = false` yields `Value::Anchored`/`Value::Alias` instead.
- `<<` merge keys are YAML 1.1 and refused by default with an error naming `MergeKeys::On`/`MergeKeys::Literal`.

### Tags

- Tags are kept as written in the tree. Decoding resolves handles through `%TAG` directives (`!!x`, `!x`, `!<name>`, `%XX` escapes); malformed handles/names are decode errors, not parse errors.
- The seven Core schema tags are applied (`!!str`, `!!int`, `!!float`, `!!bool`, `!!null`, `!!map`, `!!seq`), plus non-specific `!`; a Core tag that does not fit its node is an error unless `TagMismatch::Keep` keeps it as `Value::Tagged`.
- Unknown tags become `Value::Tagged(name, value)` by default (`UnknownTags::Ignore`/`Error` opt-outs); YAML 1.1 types like `!!binary`/`!!timestamp`/`!!set`/`!!omap` are treated as unknown. A tag is part of a key.

### Accepted beyond the spec, on purpose / rejected per spec

- Accepted: a flow collection closing bracket at the column of the enclosing block collection (`k: [⏎ a⏎]`), common in the wild and produced by yamlito edits.
- Rejected: `-` alone as a flow sequence entry; tags that are neither local tags nor URIs (decode error `InvalidTag` and build error); directives must follow YAML rules and other directive names are ignored; block sequences cannot start on an implicit key line or after an anchor/tag; block collections cannot start on the `---` line.

### Scalars and keys

- YAML 1.2 Core schema with deliberate choices: decimal numbers with a leading zero (`0755`) decode as strings; `0o755`/`0x1F` are integers; YAML 1.1 forms (`yes`/`no`, sexagesimal, underscores) are strings. Out-of-range integers and overflowing floats are errors (`BigNumbers::Str` keeps text as string).
- Any node can be a key and is a value; keys compare by resolved value (`1` != `"1"`). Path keys are typed (`Seg::key("1")` vs `Key::Integer(1)`); a string step never matches a different-typed key — spelling collisions are `KeyTypeMismatch`, not duplicate insertion. Collection/alias/non-Core-tagged keys are reached by `Seg::Index`.
- Duplicate mapping keys parse and load; keyed lookups fail as ambiguous; `ast::duplicates` reads them without decoding; `DecodeOptions::duplicate_keys = Error` fails at decode; positional access remains. `Value::to_plain` is the explicit reporting conversion to string-keyed plain data.

### Recovery

- `parse` stops at the first error. `parse_recover` returns a lossless tree and all errors in order: in block collections it resumes at the next line at/left of the collection indentation; in flow collections it gives up the outermost flow collection and recovers at the enclosing block collection; outside blocks it resumes at the next column-0 line as a new document. Errors are capped at 100 with `TooManyErrors`.
- A tree with errors can be read/edited around them if the edit adds no new error and does not replace a node containing an `ERROR` token. Fixers refuse trees with errors.

### Comments and trivia

- Leading: own-line comment run directly above an entry (no blank line); the comment run above the first entry belongs to that entry, not the document; the first entry of a compact collection (`- a: 1`) has no leading slot (the `- ` item does).
- Key: after `key:`/`- ` when the value starts on a later line, and after a block scalar header; trailing: same line at the end of the value; entry without a value has its comment in the trailing slot. Positions depend on the value shape; one-line flow entries have no slots.
- Replacing a comment keeps the whitespace before `#` and whether a space follows it (` # text` is a new comment). A write never moves a value; changing value placement is `edit::set_value_placement`.
- Trivia gaps include `trivia_inside` (the gap between an item's opener `key:`/`- `/`---` and its content, or an empty container; for a non-empty block collection it aliases `before(first child)`; a bare document has none). Trivia writes check lexical validity and decoded-value equality.

### Edits

- Path edits cover set/insert/remove/rename/move/reorder/sort, documents (`insert_document`, `set_document_root`, `move_document`, `reorder_documents`), anchors, scalar/collection style, value placement, comments and trivia. The handle layer `edit::node` is for tree walks; handles are stale after a write (`StaleTarget`).
- An edit is refused only when the result would not parse, would have an error the old text did not have, or would not have the requested shape. Nothing reorders except explicit move/sort operations. Removing an entry takes its directly attached comment run and tidies blank lines per `RemoveOptions`.
- New text samples layout from the document (indentation, sequence placement, flow spacing, quotes). `LayoutOptions` overrides widths; only `reindent_with` re-indents existing text.
- `fixers` are checked whole-document rewrites (`FixReport` lists applied rewrites and skipped entries): `yaml11_bool_to_yaml12`, `yaml11_octal_to_quoted`, `yaml11_sexagesimal_to_quoted`, `quote_yaml11_bool`, `quote_yaml11_hazards`, `trim_trailing_whitespace`, `unquote_scalars`, `prefer_single_quotes`. A rewrite is dropped and reported if it fails to parse or changes decoded meaning.
- `serde` support is optional (default on): `from_value`/`Serialize`/`Deserialize` are strict (string keys, no tags/anchors); `Value::to_plain` is the reporting conversion for plain data.

### Canonicalization

`canonicalize(source) -> Result<String, Error>` and `canonicalize_with(source, &CanonicalizeOptions)` produce one deterministic canonical YAML text for a parseable input (`canonicalize(s)` uses `CommentPolicy::Preserve`; `with_comments(CommentPolicy::Drop)` drops comments). The implementation composes existing layers rather than adding a formatter: `value::document_shapes` (shape context: aliases kept as `Alias`/`Anchored`, merge keys literal, big numbers as strings, tag mismatches and unknown tags kept, duplicate keys kept, scalar values decoded) feeds `Value::to_multi_string_with` with fixed `LayoutOptions` (`indent = 2`, `seq_indent = 2`, `Newline::Lf`), then comments are re-attached with the existing `edit::set_{leading,key,trailing}_comment` APIs in the default preserve mode. If shaping or writing fails (for example an undefined `%TAG` handle that parse accepts but decoding refuses), `canonicalize` falls back to the existing `fixers::trim_trailing_whitespace` + `fixers::reindent_with` pipeline and appends a final newline when missing.

Canonical output behaviour:

- Layout is fixed at 2 spaces for both mappings and sequences, comments included, with `\n` line endings and one final newline (except an empty stream, which is `""`). Block collections are used instead of flow collections, scalars use the builder's quoting rules, `%TAG` handles are resolved to verbatim tags, directives/extra document markers/`...` are dropped, and blank lines/trailing whitespace/inline spacing are removed by the writer.
- Default `CommentPolicy::Preserve` re-attaches comments by entry path and slot, writes `# ` marker spacing, trims comment-line whitespace, removes blank lines, and fixes comment indentation. Comment text itself is kept; detached comments with no slot (separated from an entry by a blank line, or unattached stream trivia) are not preserved. Because comment text is kept, `Preserve` is invariant under whitespace/indentation/line-ending/blank-line/comment-spacing mutations, but changing or adding/removing comment text changes the output (the owner's comment leeway).
- `CommentPolicy::Drop` attaches no comments, so `canonicalize_with(.., Drop)` is invariant under arbitrary comment and trivia mutations that keep the same shaped document. Both modes are idempotent and preserve the document shape: `canonicalize_same(canonical) == canonical` and `document_shapes(parse(canonical)) == document_shapes(parse(source))` for normal canonicalization.
- Scope: parseable YAML. Parse errors are returned as `Error::Parse`. Values use the shape decoding options above, so e.g. out-of-range numbers canonicalize as quoted strings and unresolved/recursive aliases are kept; the fallback path only guarantees safe reindent/trim and is not fully canonical for inline/flow whitespace or comments.

## Development

`just` drives everything from the workspace root (`just yamlito <recipe>`) or inside `crates/yamlito`:

| Recipe | What it does |
|---|---|
| `just test` | whole suite on the host (`cargo test`); extra args as one quoted word: `just test '--test conformance'` |
| `just test-container` | whole suite in the container (Apple container/podman/docker; `CONTAINER=` overrides) |
| `just lint` | `cargo fmt --check` + `cargo clippy --all-targets -D warnings` |
| `just fmt` | format |
| `just doc` | build API docs with warnings denied |
| `just bless` | regenerate reviewed expected lists (`YAMLITO_BLESS=1` for suite/corpus/differential); review the diff |
| `just shell` | interactive shell in the container |

Integration tests cover suite/corpus/differential conformance, parser/roundtrip/duplicates/trivia/comments/path edits/layout/typed keys/errors/unresolved references/hardening/fuzzing/scaling/known bugs; see `tests/` for the full list. `PROPTEST_CASES=<n>` increases property cases. `tests/vendor-suite.sh` and `tests/vendor-corpus.sh` re-create vendored fixtures.

### Fixture provenance

Vendored fixtures are pinned and read-only; each directory keeps its upstream `LICENSE` and `REVISION`:

| Directory | Upstream @ pin | License | Notes |
|---|---|---|---|
| `tests/yaml-test-suite/` | yaml/yaml-test-suite (`data` branch) `6ad3d2c` | MIT | 402 cases (94 invalid, 282 with expected JSON); `tests/suite.rs`, expected failures in `tests/suite-expected-failures.txt` (currently empty) |
| `tests/corpus/schemastore/` | SchemaStore/schemastore `5204ebf` | Apache-2.0 | 1112 real-world YAML files (612 positive + 500 negative schema tests) |
| `tests/corpus/pyyaml/` | yaml/pyyaml `29d7735` | MIT | 378 cases (`.data`/`.canonical` valid, `*.loader-error` invalid; invalid UTF-16/8 skipped) |
| `tests/corpus/libyaml/` | yaml/libyaml `1ebd83d` | MIT | 10 examples/regression inputs |
| `tests/corpus/js-yaml/` | nodeca/js-yaml `69d0b56` | MIT | 14 real-world/sample inputs |
| `tests/corpus/eemeli-yaml/` | eemeli/yaml `528ef30` | ISC | 5 artifacts incl. billion-laughs/quadratic-alias inputs |
| `tests/corpus/openapi/` | OAI/OpenAPI-Specification `4f86429` | Apache-2.0 | 9 OpenAPI/schema YAML files |

Not vendored: saphyr tests/libyaml C harness (suite duplicates), js-yaml JS test assertions. Differential references are `saphyr` and `serde_yaml_ng` (dev-dependencies only); differences are recorded in reviewed lists.

## License

MIT, see `LICENSE`. Vendored fixtures keep their upstream licenses listed above; do not relabel them.
