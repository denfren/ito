# Changelog

All notable changes to ito are documented in this file.

The format is based on [Keep a Changelog](https://keepachangelog.com/en/1.1.0/),
and this project adheres to [Semantic Versioning](https://semver.org/spec/v2.0.0.html).

<!--
Format for future entries:
- Add an `## [Unreleased]` section only when there are user-facing changes to
  record; do not commit an empty Unreleased section.
- Older sections labelled Breaking or Documentation are historical; do not add
  new entries under those labels.
- Put entries in the matching category: Added, Changed, Deprecated, Removed,
  Fixed, Security.
- On release, rename `## [Unreleased]` to `## [x.y.z] - YYYY-MM-DD`; release
  tag commits add released version headings when no Unreleased section exists.
- Add a compare link at the bottom using the combined ito tag,
  `https://github.com/denfren/ito/compare/ito-vPREV...ito-vNEW` (the first
  release uses `https://github.com/denfren/ito/releases/tag/ito-vX.Y.Z`).
- Release commits use combined per-package tags: `ito-vX.Y.Z` for ito/ied and
  `<crate>-vX.Y.Z` for each published crate; only `ito-vX.Y.Z` triggers the
  release workflow.
-->

## [0.9.0] - 2026-12-15

### Breaking

- **The format modules share one API.** `json`, `yaml`, `toml` and `hcl`
  (and the new `dotenv`) expose `parse(text, [opts])`,
  `to_string(data, [opts])` and `edit(text, [opts])`. The optional `name`
  argument is gone, as are `yaml.parse_multi`, `yaml.to_string_multi`,
  `json.parse_lines` and `json.to_string_lines` — pass `{documents = true}` to
  `parse` or `to_string`. Unknown options and wrongly typed option values raise
  and list what is accepted, and parse errors end in `at line L, column C`.
- **The edit cursors are path-addressed.** A path is an array of string keys
  and 1-based positions (`{"servers", 1, "host"}`, `{}` for the root); a dotted
  string is not split. `json.edit` and `toml.edit` are new, and `yaml.edit` /
  `hcl.edit` replace their previous node cursors: the old `yaml.edit`
  (`c[key]`, `:read`, `:write`, `:add*`, `:update*`, `:upsert*`, `:remove_at`,
  `:keys`, `:values`, `:entries`, `:contains`, `:kind`, `:len`, `is_*`,
  `try_*`) and `hcl.edit` (`h[]`, `:attr`, `:block`, `:read`, `:write`,
  `:add*`, `:update*`, `:upsert*`, `:remove*`, `:attributes`, `:blocks`,
  `:kind`, `is_*`, `try_*`) methods are gone. Reads that may find nothing
  return `nil`; edits raise and leave the text unchanged; there are no
  `try_*` variants.
  - `c:get(path)` now returns an immutable value (see Added) and the plain
    Luau read is `c:parse(path)` (on a view, `v:parse()` or `v:parse(path)`).
    `c:get` never raises because a value has no Luau form; `c:parse` applies
    `big_numbers` and raises there.
  - Comments are three methods per slot: `c:comment(path)`,
    `c:set_comment(path, text)`, `c:remove_comment(path)` (likewise
    `trailing_comment` and, where available, `key_comment`). A missing or
    `nil` text to a setter is an error naming the remove method.
  - `c:set` and `c:insert` reject `nil` (use `c:remove`, or the `null`
    sentinel where the format has null). `toml.edit`'s `c:set` no longer
    creates missing tables on the way: create them first with
    `c:insert({}, "x", {})`.
  - `c:remove(path, [opts])` takes `{comment, blank_before, blank_after}`;
    defaults remove the attached comment and collapse surrounding blank lines
    to one (`blank_before`/`blank_after` also accept `"remove"` or `false`).
  - YAML's `{key = v}` path element is gone: a non-string key is addressed
    with a typed key value such as `yaml.int(200)`, `yaml.bool(true)` or
    `yaml.null()`. YAML's `{document = n}` path step is gone: use
    `c:document(n)`.
  - YAML's `c:anchor`, `c:style` and `c:placement` only read now; write with
    `c:set_anchor(path, name)`, `c:remove_anchor(path)`,
    `c:set_style(path, style)` and `c:set_placement(path, "same" | "next")`.
- **`json` is stricter and keeps exact numbers.**
  - `json.parse` raises on a repeated object key (unless `duplicate_keys` is
    `"first"`, `"last"` or `"keep"`), on a number outside the range of a double
    (`1e999`) and on a string with a lone-surrogate escape. Integers beyond
    2^53 are no longer rounded: they raise unless `big_numbers = "string"`
    reads them as text.
  - `json.parse` accepts `//` and `/* */` comments and drops them.
  - `json.to_string` keeps its options and gains `newline`, `trailing_newline`
    and `documents`; numbers that no double holds may be written with
    `json.number`.
- **`yaml` was rewritten to follow YAML 1.2 more closely.** `yaml.parse`,
  `aws.s3` `:parse("yaml")` and `yaml.edit` can behave differently on input
  they used to accept:
  - Invalid YAML is rejected with a position: malformed directives, invalid
    double-quote escapes, content after `...`, document markers inside quoted
    scalars or flow collections, empty flow entries (`[a, , b]`), implicit keys
    spanning lines or longer than 1024 characters, under-indented or
    tab-indented flow/quoted continuations, a plain scalar starting with `%`,
    `@` or a backtick, and nesting deeper than 128 levels.
  - Duplicate keys raise by default (`duplicate_keys = "first" | "last"`
    allows them); integers beyond 2^53 raise unless `big_numbers = "string"`;
    tags outside the Core schema (or tags that do not fit their node) raise
    unless `tags = "strip"`; merge keys (`<<: *base`) raise unless
    `merge_keys = "on" | "literal"`. Mapping keys are canonical text (`1`,
    `true`, `null`; `0x1F` becomes `31`), and keys that become equal as
    strings count as duplicates. Core schema tags (`!!int`, `!!float`,
    `!!bool`, `!!null`) decide a scalar's type.
  - Anchors and aliases are read (alias expansion is bounded), and flow
    collections and aliases may be implicit mapping keys.
  - `yaml.to_string` now takes layout options (`indent`, `seq_indent`,
    `newline`, `documents`); `pretty` is accepted as a no-op.
  - `yaml.edit` keeps trailing-comment semantics explicit: a trailing comment
    is only the comment after the value on the line the value ends on; a
    nested block/scalar whose value starts below its key raises on
    `:set_trailing_comment` and points to the key comment or last entry. A
    path stays in one document; an alias is a leaf (paths through it raise,
    `has` is `false`, `select` stops there; only `get`/`parse` follow it); a
    `<<` merge key is not followed. A document with no node reads as empty.
- **`hcl` is now backed by a new lossless parser/editor and follows HCL's
  JSON value syntax.** What changes for scripts:
  - `hcl.parse` decodes literals and templates: an expression that needs
    evaluation is the template string `"${...}"` holding its source (`var.x`
    reads as `"${var.x}"`, `f(2)` as `"${f(2)}"`), a quoted template keeps its
    sequences, literal `${`/`%{` stay escaped (`$${`/`%%{`), and a number a Luau
    number cannot hold exactly is `"${12345678901234567890}"`. Blocks nest as
    type → labels → body, with repeated labels/types becoming arrays. An
    attribute and a block of the same name, a block type used with different
    label counts, or a repeated attribute raise (the last is relaxed by
    `duplicate_keys = "first" | "last"`). Options are `max_depth` and
    `duplicate_keys`; there is no `raw_expressions` or `big_numbers`. The
    `c:parse` of `hcl.edit` gives the same `"${...}"` string, while `c:get`
    returns a typed expression value for an expression.
  - `hcl.to_string` writes one value as an expression; `hcl.to_body_string`
    writes a table as a body (`.tfvars` attributes). Both accept `indent`,
    `newline`, `align_equals` and a no-op `pretty`; keys are sorted.
  - `hcl.builder` validates a block type at `hcl.block()` (not at render time),
    `with_comment` takes plain text and adds `# ` itself (no longer requiring
    markers), and typed expressions are accepted wherever a value is.
  - `hcl.expr` and `hcl.ident` are gone; use the typed expression builders
    (see Added) or `hcl.parse_expr`.
- **`hcl.edit` changes.** The text must parse at every layer (structure,
  expressions, strings); the old `c:diagnostics()` is gone. A path names
  attributes/object keys with strings and blocks with a block step (a table of
  the block type and all its labels, e.g. `{{"resource", "aws_instance",
  "web"}, "ami"}`); a string step that names a block raises and shows the block
  step. `c:get`/`c:parse` read attribute values only (the document and blocks
  raise; list them with `c:items`/`c:select`). `c:rename_key` of a block takes
  a list of its new type and labels (`{"resource", "aws_sg", "t"}`; `{"data"}`
  drops labels); a string is an error. Positions count every body/block item
  including blocks, and an object takes positions too. Repeated keys are
  errors unless `duplicate_keys` names which read (`get`/`parse`/`has`);
  edits always require a position. Layout of new text follows the new crate
  (object separators/quotes, array spacing, comment attachment, comma
  behaviour on removal), and `c:set`/`c:insert` accept typed expressions while
  `nil` is an error naming `c:remove`/`null`.
- **`toml` output changes.** `toml.to_string`'s `pretty` is accepted as a
  no-op (TOML has only one layout; arrays are written inline), and it gains
  `indent`, `newline` and `blank_lines` options. Integers beyond 2^53 raise
  instead of being rounded unless `big_numbers = "string"`; `toml.parse` also
  takes `max_depth` and `duplicate_keys = "error" | "last"`.
- **`re` functions take the subject text first and the pattern second**:
  `re.find(text, pattern)`, `re.replace_all(text, pattern, rep)`,
  `re.split(text, pattern[, n])` and so on (was pattern first). Compiled
  handles (`re.compile(pattern):find(text)`) and `re.escape(text)` are
  unchanged.
- **`time` delta rules.** `time.parse_delta` (and everything that reads a
  delta) refuses months and years in every spelling, including `yr`/`yrs`
  (which used to be treated as a fixed 365.25 days): a delta is a fixed number
  of seconds, so the longest unit is the week. Units are case-sensitive and
  may appear in any order; the full spellings (`sec`/`second`, `min`/`minute`,
  `hr`/`hour`, `day`, `wk`/`week`, etc.) are listed in the `time` chapter.
  `time.add_*`/`time.sub_*` still accept calendar months/years
  (`M`/`month`/`months`, `y`/`yr`/`yrs`/`year`/`years`) anchored in the
  function's zone, but only as whole unsigned counts (`"1.5M"`, `"-1M"` are
  errors).
- **Extra positional arguments are errors** on every ito function and method
  (`time.parse_delta("1h", "foo")`: `time.parse_delta: unexpected argument #2
  (takes at most 1)`); they used to be ignored silently. A trailing `nil`
  counts as not passed, and variadic functions (`print`, `path.join`, `log.*`,
  `task.spawn`, …) take any number.
- **Argument validation is tighter.** Unknown option keys, wrongly typed values
  and out-of-range numbers raise instead of being ignored or coerced:
  - `proc.file` and `ssh.connect` reject unknown option keys and non-boolean
    options; `proc.exit` requires a 32-bit signed integer.
  - `aws.config`: `:timeout` is below `1e9` seconds and `:retries` at most
    `4294967295`.
  - `aws.ec2`, `aws.autoscaling`, `aws.cloudtrail` and `aws.cloudwatch`
    builders validate their enumerated values because they are passed as AWS
    filters, not rejected locally by the service: filter names/state values,
    autoscaling strategies (`"Rolling"` or `"ReplaceRootVolume"`), CloudTrail
    filter keys, CloudWatch units and the other listed values raise for
    anything else. Boolean builder methods without an argument default to
    `true`.
  - `aws.s3` `:parse("json")` and `:parse("yaml")` use `json.parse` /
    `yaml.parse` with no options, so strict cases (big numbers, YAML tags,
    duplicate keys) raise; pass the body to the module directly to give
    options.
  - `fmt.table` `:column_width`/`:padding` bounds and `cli` option types are
    checked as documented; `ui.prompt` option builders require booleans,
    `:theme` accepts only `"auto"`, `"colorful"` or `"simple"`, and
    `:max_length` is a non-negative integer.

### Added

- `dotenv` module (`parse`, `to_string`, `edit`) on the new dotenv parser:
  the grammar is an explicit `dialect` (`"strict"`, `"compose"`, `"node"`,
  `"systemd"`, `"posix"`), with `duplicates`, `$VAR` expansion via
  `expand = "earlier" | "any"` and an explicit `env` + `precedence` for
  external variables. `dotenv.edit` is a lossless cursor
  (`get`/`get_all`/`has`/`keys`/`entries`/`parse`/`set`/`set_raw`/`remove`/
  `to_string`) that keeps comments, quoting, `export`, spacing, line endings, a
  BOM and a missing final newline; `c:set` picks `{line, quote}` when a key
  repeats. Options errors use the uniform `bad option` wording.
- `chan` module (`ito` only, absent under `ied`): `chan.mpsc([capacity])` and
  `chan.oneshot()` return `(sender, receiver)`. Senders have `send`,
  `try_send` (returning `false, "full"`/`"closed"`), `clone`, `close` and
  `is_closed`; receivers have `recv`, `try_recv` (`nil, "empty"`/`"closed"`)
  and `close`. Closed channels answer `false`/`nil` rather than raising;
  `nil` cannot be sent.
- `aws.dynamodb` module (`ito` only): tables and TTL
  (`describe_table`, `list_tables`, `create_table` with `:gsi`/`:lsi`/`:wait`,
  `delete_table`, `update_ttl`/`disable_ttl`/`describe_ttl`), single items
  (`get_item`, `put_item`, `update_item` with `:set`/`:remove`/`:add`/`:delete`
  clauses, `delete_item`, `:condition`), `query` and `scan` (bounded by
  `:max_items(n)` or `:all()`, with `envelope.last_key` and `scan:segment`),
  `batch_get`/`batch_write`, and `transact_get`/`transact_write`. Items are
  plain Luau tables with the DynamoDB type inferred;
  `aws.dynamodb.set{...}` and `aws.dynamodb.binary(s)` cover sets and binary.
  Missing tables, existing tables, failed conditions and cancelled
  transactions are answers (`envelope.ok == false` with `code`), not errors;
  numbers that do not fit a double raise unless the read builder is given
  `:big_numbers("string")` or `("float")`. `aws.config():build()` clients
  gain a `.dynamodb` key.
- `json.edit(text, [opts])` and `toml.edit(text, [opts])`: new
  format-preserving cursors with the shared methods below. `json.edit` keeps
  comments (writing them needs `{comments = true}`), key order, number
  spelling and layout, supports `trailing_commas = true` (and keeps the
  document's style on append), and lays new items out like their neighbours.
  `toml.edit` keeps comments, quoting, order and spacing, supports
  `c:restyle(path, "section" | "inline" | "dotted")` and has no key comments.
- Shared edit-cursor features in `json`, `yaml`, `toml` and `hcl`:
  - **Match steps and `any`:** a path element can be a table with `where`,
    `where_not`, `has`, `has_not` and `nth` to pick children by their fields;
    `json.any`, `yaml.any` and `toml.any` (the same value as `hcl.any`) pick
    any child. A path names every place it reaches; methods that address one
    place need exactly one match, and `c:select(path)` returns views of all
    matches.
  - **Views:** `c:at(path)` returns a cursor standing at `path` (paths
    relative to it, edits return the view, reads/writes shared with the root)
    and `c:items(path)` lists children as views. `view:path()` and
    `view:key()` return the place's address/key; a view whose place is gone
    fails with the absolute path; `to_string()` exists on the root only; a
    callback passed to `sort` that uses the cursor raises
    `the text is being edited`.
  - **Raw source and layout:** `c:get_raw(path)` returns the source text of a
    value (`nil` when absent), `c:set_raw(path, text)` and
    `c:insert_raw(path, key_or_index, text, [at])` splice source text, and
    `c:layout(opts?)` sets widths/line endings for later writes (an optional
    table; `nil`/`{}` resets to the document's layout). Every cursor is
    `typeof(c) == "Cursor"`.
  - **Trivia:** `c:trivia_before/after/inside(path)` read the blank lines and
    comments between items as an array of lines (`{}` for empty, `nil` where
    there is no gap), and `c:set_trivia_before/after/inside(path, lines)`
    replace them (only whitespace/comments, no line breaks inside a line, and
    nothing that changes the document's value). JSON additionally has
    `c:trivia_comma(path)` / `c:set_trivia_comma(path, lines)` for the gap
    between an item and its comma.
  - **Comments** on items: the three-method read/set/remove API for leading,
    trailing and key comments (`json` has no key-comment slot for every item
    but supports it after an opener on a line of its own; `toml` has no key
    comments). Replacing a comment keeps its marker style (`#`, `//`, `/* */`)
    and whitespace, so writing back what was read is byte-identical;
    `""` writes a bare marker.
  - **Insertion and structure:** `c:insert(path, key_or_index, data, [at])`
    works on mappings, objects and arrays; `c:move`, `c:sort`, `c:rename_key`
    work across the formats, with `rename_key` on a view moving the view with
    its key where applicable.
  - **YAML extras:** anchors (`c:anchor`, `c:set_anchor`, `c:remove_anchor`),
    style and placement, `c:move_to`, `c:reorder`, `c:reindent`, document
    views/methods (`c:document(n)`, `c:documents()`, `c:insert_document`,
    `c:push_document`, `c:remove_document`, `c:move_document`,
    `c:reorder_documents`), and `c:fix(name)` fixers returning
    `{changed, skipped}`.
  - **HCL extras:** block-step filters (`where`, `where_not`, `has`,
    `has_not`, `nth`), `view:labels()` for block views, `c:select`, and
    writers that create a missing nested block when an exact block step names
    it (top-level blocks are never created implicitly; use
    `c:insert_item`).
- **Values from `c:get`.** `c:get(path)` of every edit cursor returns an
  immutable value userdata wrapping what is at the place (or `nil` when
  absent), with `typeof(v)` naming format and kind (`yaml.int`, `json.map`,
  `toml.date`, `hcl.traversal`, ...). Values have `v:kind()`, the
  `v:is_*()` predicates, `v:parse()`, `v:parse_as_<kind>()`, the strict
  `v:as_bool/int/float/number/string/seq/map()`, and container
  `v:len()`/`v:get()`/`v:keys()`/iteration. `==` compares kind and payload
  and ignores the format; `tostring` gives canonical text; `c:set`, `c:insert`
  and `to_string` accept values at any depth, so `c:set(q, c:get(p))` copies
  losslessly. Format-specific values are refused by another format, naming the
  path. `c:get` never raises for an unrepresentable value (a big integer, a
  date, an expression); `c:parse`/`v:parse()` applies `big_numbers` and raises
  there.
- Typed value constructors:
  - `yaml.int`, `yaml.float`, `yaml.bool`, `yaml.null`, `yaml.string`,
    `yaml.tagged(tag, value)`, `yaml.binary(bytes)`, `yaml.seq{...}` and
    `yaml.map{ {k, v}, ... }` build YAML values that `set`, `insert` and
    `yaml.to_string` take at any depth. `yaml.tagged`/`yaml.binary` and
    `yaml.map` with non-string keys are YAML-only; `c:get` returns them for
    such nodes, and values read with `get` write back unchanged.
    Layout requests (`:flow()`, `:block()`, `:plain()`, `:single()`,
    `:double()`, `:literal()`, `:folded()`) change a value in place and are
    honoured by the writers and `yaml.to_string`; impossible requests fail
    naming the path.
  - `json.number(x)` makes an exact number from a Luau number or a JSON number
    spelling (`"1.0"`, `"1.10"`, `"1e2"`, `"12345678901234567890"`); it is an
    `int` or `float` value by spelling and is written verbatim by
    `json.to_string` and every `json.edit` writer. `c:get` keeps a number's
    spelling when a writer would not choose it (`1.10`, `1e2`, `-0`).
  - `toml.date{year, month, day}`, `toml.time{hour, minute, second?, nano?}`
    and `toml.datetime{year, month, day, hour, minute, second?, nano?,
    offset?}` (also each accepting its TOML text) build validated typed dates,
    times and date-times written as real TOML literals at any depth
    (`second` defaults to `0`; offset date-times are not ordered, and comparing
    a local with an offset date-time raises). `toml.parse` still returns
    datetimes as strings; `c:get` returns the typed value.
  - HCL typed expressions: `hcl.traversal`, `hcl.call`, `hcl.template`,
    `hcl.conditional`, `hcl.unop`, `hcl.binop`, `hcl.paren`, `hcl.tuple`,
    `hcl.object`, `hcl.for_tuple`, `hcl.for_object` build expressions from
    parts; `hcl.parse_expr(text)` parses one expression. Builders validate at
    construction, change in place and return the same object, are copied when
    written, and are accepted by `set`, `insert`, the builder and
    `hcl.to_string` at any depth. `hcl.parse_expr` returns a plain core value
    for a literal and a typed expression otherwise.
- `yaml.parse` options `max_depth`, `duplicate_keys`, `big_numbers`,
  `merge_keys`, `tags` and `documents`; `yaml.to_string` options `indent`
  (1–9), `seq_indent` (0–9), `newline` (`"lf"`/`"crlf"`), `documents` and no-op
  `pretty`.
- `j2`'s `to_yaml` filter accepts `indent` and `seq_indent` keyword arguments
  for `yaml.to_string`'s layout widths.
- `yaml.edit` layout options (`c:layout`, `c:reindent`), document views and
  stream edits, `c:fix` fixers (`yaml11_bool_to_yaml12`,
  `yaml11_octal_to_quoted`, `yaml11_sexagesimal_to_quoted`,
  `quote_yaml11_bool`, `quote_yaml11_hazards`, `trim_trailing_whitespace`,
  `unquote_scalars`, `prefer_single_quotes`), and `c:set_style` for
  `"literal"`/`"folded"`.

### Changed

- **Comment reads and writers preserve whitespace**: a read strips the marker
  (`#`, `//`, `/* */`) and at most one ASCII space after it (`/* */` also one
  before `*/`), leaving other whitespace in the text. A write preserves
  marker style, padding before a trailing/key comment and spacing after the
  marker, so `set_comment(path, comment(path))` is byte-identical; a new
  comment is written as `# text` / `// text` (or `/* text */`), and text
  containing `*/` is refused inside a block comment. `""` writes a bare marker.
- **`yaml.to_string` (and `j2`'s `to_yaml`) writes multi-line strings as
  literal block scalars**, quotes strings a YAML 1.1 reader would re-type
  (`yes`, `010`, `1:30`), writes floats in their shortest exact form, and
  escapes non-printable characters.
- **`ui.progress` draws to the controlling terminal (`/dev/tty`) instead of
  stderr**, so redirecting stdout/stderr (`ito s.luau > out.log 2>&1`) still
  shows bars and keeps log files free of them. Writes to a redirected stream no
  longer pause bars; without a controlling terminal nothing is drawn (Windows
  draws to stderr).
- **Error messages are composed from structure and no longer leak Rust crate
  names, option names or function names.** Visible changes include positions
  reading `at line L, column C of the text` (were `at byte N of the input`),
  layout refusals reading `not possible here: ...` with a neutral reason,
  typed-key messages naming the typed value, trivia/comment refusals worded by
  kind (a `*/` in a block comment, a line comment that would swallow the
  comma, a comment in a document read without comments), and dotenv controls
  named as `control character U+0000`. Internal errors say `please report it`.
- **AWS SDK errors carry the call as a prefix** (`list_objects_v2: ...`,
  `describe_images: ...`); `s3`, `ec2`, `cloudwatch` and `cloudtrail` used to
  raise the bare SDK message. DynamoDB errors use the operation prefix
  (`dynamodb.get_item: ...`).
- `--doc` styling follows the same colour detection as `fmt` (including
  `CLICOLOR_FORCE`, `CLICOLOR=0` and empty `NO_COLOR` rules).

### Removed

- The old format APIs: `json.parse_lines`/`json.to_string_lines`,
  `yaml.parse_multi`/`yaml.to_string_multi`, the optional `name` argument of
  format `parse`/`edit`, the `yaml.edit` node-cursor methods and the
  `hcl.edit` node-cursor methods (see Breaking).
- `hcl.expr` and `hcl.ident` (replaced by the typed expression builders and
  `hcl.parse_expr`).
- The `{key = v}` path element (all formats) and the YAML `{document = n}`
  path step.

### Fixed

- An empty list a function returns now stays `[]` when encoded with
  `json`/`toml`/`yaml`/`hcl.to_string`; it used to come out as `{}`, because
  only parsers attached the `table.array` marker. Every list-returning
  function now carries it: `argv`, `fs.list`/`glob`/`walk` (including each
  step's `dirs`/`files`), the `fs.finder` terminals,
  `re.find_all`/`captures_all`/`split`, `fmt.lines`, the `path` list forms,
  `cli` repeated options, `dotenv` cursor lists, the `yaml` `fix` result's
  `skipped`, and the `aws.autoscaling`/`cloudwatch`/`cloudtrail`/`ec2` result
  lists.
- `yaml.parse`/`yaml.edit`: valid YAML that was rejected is accepted, and
  strings that were lost or changed (block scalars with an indentation
  indicator, keep-chomped block scalars, surrogate-pair escapes, some top-level
  strings) are read and written correctly.
- `yaml.edit`: replacing or clearing a leading comment no longer joins the
  entry to the previous line; structural edits no longer write wrong or
  unparseable documents, and keep more of the surrounding layout, comments
  and quoting; inserting into a flow collection continues a
  one-entry-per-line layout, places the entry of an empty padded collection
  (`[ ]`) right after the bracket, and appends after a commented last flow
  item without putting the comma at column 0.
- `hcl.edit`: a path into a value that is not a list or object (a call
  argument, a reference) now raises for `get`/`get_raw`/`at` instead of
  reading as absent; new members written into a single-line object keep the
  object's separators, and removing a first/last member leaves a valid object.

## [0.8.0] - 2026-11-16

### Breaking

- Dependencies updated to new major versions, which changes input and output
  slightly for `j2` and `hcl`:
  - `j2` (minijinja 2 → 3): `tojson` prints Jinja2-style separators
    (`{"a": 1}`, was `{"a":1}`) and fails on values it cannot represent
    instead of emitting `null`; a collection printed with `{{ }}` uses
    Python-style quoting; division by zero is an error; `//` and `%` follow
    Jinja2 semantics for negative operands; `round` rounds half to even;
    `-foo.bar` negates `foo.bar`; macros and variables starting with `_` are
    private to their template and not exported by `import`; `title`, `trim`,
    `min`/`max`/`sort` (case-insensitive by default) and the filters on `none`
    or undefined values follow Jinja2 more closely.
  - `hcl` (hcl-rs 0.19 → 0.20): the parser rejects the `\b`, `\f` and `\/`
    string escapes, which were previously accepted; keyword object keys are
    quoted when formatting.
  - Also updated, without script-visible change: `jiff` 1.0, `rand` 0.10,
    `base64` 0.23.

### Added

- `http` (`ito` only): an HTTP/HTTPS client modelled on reqwest.
  `http.client()` is a copy-on-set builder (`:base_url`, default
  `:header`/`:headers`, `:basic_auth`/`:bearer_auth`, `:user_agent`,
  `:timeout`/`:connect_timeout`, `:retries`, `:redirect`, `:proxy`/
  `:no_proxy`, `:ca_cert`, `:identity` for mTLS, `:insecure`) finalized by
  `:build()`; `client:get(url)`/`post`/`put`/`patch`/`delete`/`head`/
  `request(method, url)` start a mutable request builder (`:header`,
  `:query`, `:body` incl. a streamed `proc.file`, `:json`, `:form`,
  `:multipart`, `:timeout`, `:retries`, `:expect`) whose async
  `:send([target])` returns `(envelope, body)`. `http.get(url)` etc. use a
  default client. A non-2xx status is returned (`r.ok == false`), not raised,
  unless outside `:expect(...)`; the body is delivered through the `proc`
  redirect targets (string by default, `proc.buffer()`, `proc.file(path)`
  streamed to disk, `proc.NULL`), and a non-2xx body is not written to a file
  target unless `:keep_failure_body()`. Retries (opt-in) cover idempotent
  methods on connection errors, timeouts and 429/502/503/504, honouring
  `Retry-After`.

### Changed

- A rejected TLS certificate is no longer also logged as a separate `ERROR`
  line by the certificate verifier; the failure is reported once, by the call
  that hit it (and stays silent under `pcall`).
- A script error is reported as one `ERROR <message>` line: what the script
  raised (`error("...", 0)` verbatim) or what Luau said went wrong
  (`<file>:<line>: ...`), without the `script error in ...: runtime error:`
  prefix, the `callback error` wrapper and the stack traceback. The traceback
  is logged at debug level (`-v`, or `ITO_LOG=ito=debug` for a shebang
  command). Exit code `3` is unchanged.

### Fixed

- `aws.s3`'s "expected a body target" error named `proc.null()`, which does
  not exist; it now names `proc.NULL`.

## [0.7.0] - 2026-11-10

### Added

- `fmt` module (`ito/scripting/fmt/`): the colour switch (`fmt.colors`,
  host-only `fmt.is_tty`), styles as `fmt.red(s)`/`s:red()`, status symbols
  (`fmt.ok`/`fail`/`warn`/`info`), `fmt.strip`/`fmt.width`, text helpers
  (`trimmed*`, `truncated`, `cropped`, `replaced_at`, `padded_start`/
  `padded_end`, `removed`, `replaced`, `starts_with`/`ends_with`/`contains`,
  `without_prefix`/`without_suffix`, `lines`) and `fmt.table.new`.
- `encoding` module: `encoding.base64.encode`/`decode` and an `engine()`
  builder (`:alphabet`, `:padding`, `:decode_padding`).
- `hash.sha224`/`sha384`, and `hash.<algo>_file_bytes` (raw-buffer file digests).
- `ansible.vault`: `encrypt(plain, key)`/`decrypt(vault, key)` implementing
  the Ansible Vault 1.1 (`AES256`) format, plus `is_vault(vault)`.
  `decrypt` works under `ied` too; `encrypt` is `ito` only.
  `ansible.vault.load_password_file(path)` resolves a vault password the way
  `ansible-vault --vault-password-file` does — it executes `path` and takes
  its stdout if executable, otherwise reads it as plain text — and is `ito`
  only.
- Global `null` and `table.array(t)` (array marker: an empty table serializes
  as `[]`); `json.parse_lines`/`to_string_lines`; an optional name argument to
  the parsers, used in parse errors; `stream:add` on `yaml` streams.
- `fs.stat`, `fs.append`, `fs.chmod`, `fs.temp_dir`, `fs.temp_file`;
  byte-safe `fs.read`/`fs.write`; `fs.script` (`ito` only).
- `re`: `compile`, `escape`, `match`, `count`, and match positions from `find`.
- `path` and `j2` additions: new filters, Python-compat methods and
  `with_filter`.
- `proc`: distinct `proc.STDOUT`/`proc.STDERR` aliases, `:stdin`, `:envs`,
  `:env_remove`, `child:try_wait`, append mode for `proc.file`, `proc.pid`.
- `ssh`: `conn:close`, `cmd:interactive`, `child:try_wait`; commands are
  shell-escaped; `ssh.connect(host, { tofu = true })` for trust-on-first-use.
- `time`: `minutes`/`hours`/`days` builders (count → seconds),
  `truncate(secs, unit)`/`count(secs, unit)` (floor a delta to whole units /
  return the unit count), host-only `till(t)`/`ago(t)`, and
  `format_civil_*`; months and years are accepted by `add_*`/`sub_*`.
- `task.status`, `pool:concurrency()`.
- `cli`: an options table (`default`, `required`, `choices`, `value_name`,
  `details`) and `cli.parse(list)`.
- `io.stdin` and reading from it (`io.read`/`io.lines`), `ito` only.
- `aws`: `aws.autoscaling` `:launch_template`, `describe_scaling_activities`
  and `describe_policies`; `aws.ec2.describe_instance_status`; the new
  `aws.cloudtrail` module (`lookup_events`); the new `aws.cloudwatch` module
  (`get_metric_statistics`/`list_metrics`); CloudTrail `envelope.truncated`,
  CloudWatch `:max_metrics`, and RFC 3339 strings accepted wherever a time
  argument is taken.
- `ui.prompt.multi_select_builder():all()`: pre-check every item, so
  selecting all by default needs no loop over `:checked(i)`.
- `yaml.edit`: one scalar quoting method per style, plus an auto mode —
  `cursor:unquote()`, `cursor:single_quote()`, `cursor:double_quote()` and
  `cursor:auto_quote()` — and `cursor:quote_style()` reads a scalar's
  current style. `cursor:exists()` reports whether a path resolves, and
  `try_kind`/`try_len`/`try_to_string`/`try_raw`/`try_read`/`try_write`/
  `try_remove` are non-raising siblings of the resolving calls. `"alias"`
  is a cursor kind of its own, with `cursor:is_alias()`.
- `hcl.edit`: `h:kind()` names the resolved node's kind (`"body"`,
  `"block"`, `"object"`, `"array"`, `"expr"`), reading the same value the
  `is_*()` predicates do, plus `try_kind()`.
- `hcl.edit`/`yaml.edit`: a read-modify-write structural surface —
  `add`/`add_at`/`update`/`update_at`/`update_all`/`upsert`/`upsert_at`/
  `remove`/`remove_at`, shared in shape by both cursors. `update`/`upsert`
  variants call a function with the current decoded value (`nil` if absent
  for `upsert`) and write back its return value, removing the entry on a
  `nil` return; `add_at`/`upsert_at` place a new entry at a given position
  instead of always appending. `yaml.edit`'s `remove()` gained a
  no-argument self-removal form to match `hcl.edit`'s.
- `yaml.edit`/`hcl.edit`: `cursor:raw()`/`h:raw()` (with `try_raw`) read a
  node's exact source text as an opaque handle, reserving the name for a
  future verbatim-write escape hatch.

### Changed

- **Breaking:** `print` is vanilla Luau: `tostring` of each argument (so
  `__tostring` is honoured), tab-joined, newline, to stdout. A plain table now
  prints `table: 0x…` instead of JSON (`log.*` still renders JSON). It is
  never rerouted to the log; `-q` (`ied` only) makes it a silent no-op. A
  closed pipe (`| head`) ends the run quietly with exit **141** (128 +
  SIGPIPE) so the consumer can tell it was cut short; this also applies to
  `io` writes and to `ied -d`/`-l` reports, and a `pcall` cannot hide it.
- **Breaking:** `io` (`ito` only) is now file-like handles — `io.stdout`,
  `io.stderr`, `io.stdin` with `:write` (chains; strings and numbers only),
  `:flush`, `:close` (raises), `:setvbuf` (no-op), and for stdin `:read(fmt)`
  and `:lines()` — plus `io.write`/`read`/`lines`/`flush` on the defaults.
  `io.read()` now reads one line (vanilla); `io.read("a")` reads the rest.
  All writes are flushed immediately. There is no `io.open`/`io.output`/
  `io.input`.
- `ied -q` silences the script's `print` and nothing else; `-d`/`-l` imply
  it, so a report is never mixed with script output.
- **Breaking:** the command line is now `<binary> [<flags>] <script>
  [<args>...]`. Everything after the script path reaches the script
  verbatim as `argv` (and `cli.parse`), flag-looking tokens included, so a
  `#!/usr/bin/env -S ito` script owns its whole command line. The `::`
  separator is gone.
- **Breaking:** `ito.pid` → `proc.pid`; `ito.require_root`/`require_dir` →
  `fs.require_root`/`fs.require_dir` (host-only). `ito` keeps only
  `version_check` and `slug`.
- **Breaking:** `ito.null`/`json.null`/`ito.is_null` → the global `null`.
- **Breaking:** the `*_pretty` variants → `json.to_string(v, { pretty, indent })`
  (likewise `toml`); object keys are written sorted; TOML datetimes parse to
  strings; `yaml` write works on any node and `remove_at` with an
  out-of-range index raises.
- **Breaking:** `ito.colors`/`ito.is_tty` → `fmt.colors`/`fmt.is_tty`;
  `tablefmt` → `fmt.table` (`t:print` dropped); string methods renamed:
  `padded` → `padded_start`/`padded_end`, `set` → `replaced_at`,
  `stripped` → `without_ansi`.
- **Breaking:** `fs.rmdir` → `fs.remove_all`; the rooted VFS rejects a
  leading `/`; `re` capture keys are integers.
- **Breaking:** `ssh` checks host keys strictly by default; exit codes `127`
  and `255` are returned rather than raised.
- **Breaking:** `time`'s parse/format functions are renamed to
  `parse_<format>[_<zone>]`/`format_<format>[_<zone>]`: `parse`/`format`
  are gone, replaced by `parse_rfc3339`/`format_rfc3339_utc`/
  `format_rfc3339_tz`/`format_rfc3339_local`, `parse_civil_utc`/`_tz`/
  `_local` (an offset-less date/date-time), and `parse_fmt_utc`/`_tz`/
  `_local`/`format_fmt_utc`/`_tz`/`_local` (a strftime pattern, replacing
  `parse_strftime`). `format_offset`, `format_tz`, `parse_tz`, and
  `zone_offset` are gone — use the `_tz` family (a fixed offset is now
  reached via `format_fmt_tz(t, "%:z", zone)` rather than a dedicated
  function). `time.delta` is renamed to `parse_delta`. `time.add`/`sub`
  are renamed to `add_utc`/`sub_utc`, with `add_tz`/`sub_tz` and
  `add_local`/`sub_local` siblings taking the anchor zone explicitly.
  `time.round`/`round_with_rest`/`diff` are gone — use `truncate`/`count`
  and `till`/`ago` (see Added).
- **Breaking:** one delta grammar (`time.parse_delta`); a day is a fixed 24h;
  `_local` uses the host zone with its DST rules.
- **Breaking:** `cli.assert` requires a boolean; help uses a `Usage:`
  heading. `ui.prompt.select` returns `index, item` and prompts raise
  without a tty; `ui.progress.suspend` is async and `clear` only erases.
- **Breaking:** `aws.ec2.delete_tags` with nothing to delete raises; empty id
  lists raise; `aws.s3.get_object` always returns a string (use `:parse`);
  boolean arguments are strict; `:profile()` beats the environment.
- Logging: `-v` is debug, `-vv` is trace.
- `require` canonicalizes the root and module paths, excludes a sibling of
  the root, and keeps the dot in dotted names.
- Documentation and `--help` text now treat `ito` as the default and call out
  only what is unavailable in `ied`. New "Reproducibility" section in the
  `ied` chapter: a run depends only on the work-directory state and the
  script, which is why the clock, environment, randomness, commands, network
  and paths outside the work directory are absent.
- **Breaking:** a `yaml.edit` cursor now carries a *path* and resolves it
  against the document on every call, instead of caching a syntax node —
  the model `hcl.edit` already used. Consequences:
  - Traversal (`m[key]`, `s[i]`, `:get()`) no longer resolves, so it no
    longer raises: a missing key or out-of-range index surfaces at the
    next read or write, naming the path it got through. Use `:exists()`
    to check up front.
  - `:kind()` and the `:is_*()` predicates resolve, so they raise on a
    path that is not there. `:try_kind()` returns `nil` instead.
  - The `"null"` kind and `:is_null()` are **gone**, along with the
    null-object cursor. A path that does not resolve raises on use
    rather than quietly answering `0`/`{}`/`""`.
  - `:values()` and `:entries()` hand back **key-addressed** cursors, so
    they survive edits to sibling entries. Sequence selectors remain
    position-addressed, and shift when an earlier element is removed.
- `yaml.edit` quoting conversions now decode the scalar and re-encode it
  in the requested style, so every pair of styles is reachable (`'it''s'`
  → `"it's"`) instead of only those whose raw text transferred.
- **Breaking:** `yaml.edit`'s scalar quoting methods are renamed to verb
  form — `make_unquoted`/`make_single_quoted`/`make_double_quoted`/
  `make_auto_quoted` are now `unquote`/`single_quote`/`double_quote`/
  `auto_quote` — and each now **returns a `bool`** for whether the
  conversion happened instead of raising when the style can't represent
  the value; there are no more `try_make_unquoted`/`try_make_single_quoted`
  twins, since the bool return already is the non-raising form. Each
  still raises on a non-scalar receiver.
- **Breaking:** `hcl.edit`'s `read_raw`/`try_read_raw` are renamed to
  `raw`/`try_raw`.
- **Breaking:** `hcl.edit`'s overloaded `add(...)` is replaced by
  `add`/`add_at`/`update`/`update_at`/`update_all`/`upsert`/`upsert_at`
  (see Added), and `remove(...)` gains a companion `remove_at(index)`.
- **Breaking:** `yaml.edit`'s `append`/`insert_at`/`append_or_update` are
  replaced by `add`/`add_at`/`update`/`update_at`/`update_all`/`upsert`/
  `upsert_at` (see Added); `append_or_update(key, value)`'s signature
  changes shape under the rename — `upsert(key, upsert_fn)` takes a
  function, not a plain value.

### Removed

- **Breaking:** the `iq` binary, with its "return value is the output"
  mode, `-f/--fs` and the `iq` chapter. Query with an `ito` script, or with
  `ied` without `-w` (which computes and drops).
- **Breaking:** `io` in `ied` (so its only stderr path is `log.*`), and
  `io.ewrite`/`io.ewriteln`/`io.writeln` everywhere; use `io.stderr:write(...)`
  / `io.stdout:write(..., "\n")` in `ito`, or `print`.
- **Breaking:** `ito -q/--quiet`. Scripts control their own output; `-v`/`-vv`
  only raise log verbosity.
- **Breaking:** the `irun` binary. Use `ito`, which no longer claims any
  argument after the script.
- **Breaking:** the `INPUT` positional and the `input` global.
- **Breaking:** reading the script from stdin (`-`), inline scripts
  (`-s`/`--script`), and `-r`/`--require`. The script is always a file.
- **Breaking:** the old `time` delta spellings (ISO 8601), `tablefmt` and
  `ansi`.

### Fixed

- `ssh` commands are shell-escaped rather than joined verbatim.
- `ui.prompt` and `ui.progress` pick their auto colour/theme by whether
  **stderr** (where they draw) is a terminal, not stdout, so
  `ito script > out` keeps coloured prompts and bars.
- `ui.prompt`'s builders (`confirm_builder`, `input_builder`,
  `password_builder`, `select_builder`, `multi_select_builder`) now
  actually chain — every setter returns the builder instead of `nil`,
  matching the module's own documented `:prompt(...):default(...)`
  usage and `ui.progress.style()`'s existing convention.
- `yaml.edit` cursors could **silently corrupt a document**. Because an
  edit rebuilds the syntax tree, a cursor taken beforehand pointed into
  the discarded one: after removing an earlier sibling, a held cursor
  read its own (stale) value but *wrote* to whichever node had taken its
  position. Paths are resolved against the current tree, so reads and
  writes can no longer disagree.
- `yaml.edit` could abort the process. A cursor whose position no longer
  existed panicked inside `yamlito` (`stale edit target: no node at
  child index …`), escaping `pcall` and exiting 101 rather than ito's
  documented script-error code. It is now an ordinary, catchable error,
  and `yamlito`'s own `node_at_path` no longer panics on a stale path.
- `yaml.edit`'s `:entries()`/`:values()` returned entries that a later
  removal had deleted, because the array captured nodes rather than
  addresses.
- `yaml.edit` reported an implicit null (`key:` with no value) as kind
  `"null"` and refused `:read()`; it is a scalar and reads as `null`.
- `yaml.edit` reported an alias (`*anchor`) as kind `"null"`: the kind
  test matched the alias *token* rather than the node, so the intended
  branch was unreachable. It now reports `"alias"`.
- `yaml.edit`'s `cursor:write()` and `cursor:rename_key()` could emit a
  value that re-read as something else: they chose between plain and
  single-quoted style only, so a string with a newline or with leading /
  trailing whitespace (`" pad "` → `pad`) was silently altered. Both now
  use the shared quoting policy, which falls through to double quotes.
- `unquote` no longer reports success for a value containing a control
  character (it emitted a raw tab into the document), and
  `single_quote` no longer reports success for a value with
  leading/trailing whitespace that single-quoted style would drop.
- `aws.config():profile(p):build()` failed with "Missing Region" for
  assume-role profiles (`role_arn` + `source_profile`): the STS client behind
  the credentials provider got no region. It now receives the profile's
  region (or the `:region()` override).
- Further per-module behavioural fixes are described in the chapters under
  `docs/src/modules/`.

## [0.6.0] - 2026-09-09

The single `ito` binary was under the influence of different requirements
and has been split into separate binaries with well-matching command line interfaces.

- `iq` ito-query - used for read-only operations
- `ied` ito-edit - used for read-write (this is roughly was `ito` v0.5.0 was)
- `ito` ito - ito for automation (real filesystem access, spawn processes, network, time)
- `irun` ito-run - a shebang helper that allows passing arguments to scripts easily

The scripting language is now `luau`.

New scripting modules/globals:

- `cli` - declarative flag/option parsing with usage and help
- `hash` - hashing of strings, bytes and files
- `redirect` - stream redirect targets for `proc`/`ssh` commands
- `ssh` - remote command execution over SSH
- `tablefmt` - render ASCII/Unicode tables
- `task` - concurrency: spawn, pool, timeout, wait
- `time` - timestamps, durations, timezones, calendar math
- `aws.ec2` - inspect and manage EC2 instances, images, snapshots
- `aws.s3` - read, write, tag S3 objects and buckets
- `aws.autoscaling` - inspect and manage Auto Scaling groups
- `aws.config` - shared AWS credentials/region configuration
- `ui.prompt` - interactive terminal prompts (confirm, select, input)
- `ui.progress` - terminal progress bars, including multi-bar display

Also substantially reworked: `fs` (host filesystem, finder, grep), `path`,
`proc` (async child processes), `io`.

## [0.5.0] - 2026-06-29

### Added

- **ito:** Script flags — pass `key=value` and `+flag` on the command line;
  read them with `ito::opt`, `ito::try_opt`, and `ito::flag`
- First-class invocation of well-known script names — `ito <name>`
  - looks for one of
    - `<name>.ito.rhai`
    - `.<name>.ito.rhai`
    - `ito/<name>.rhai`
    - `.ito/<name>.rhai`

### Deprecated

- `-S`/`-N`/`-B` (`--string`/`--numeric`/`--bool`) injected globals — use `key=value` and `+flag` with `ito::opt`/`ito::flag` instead

### Changed

- **Breaking:** `run` now requires an explicit path argument
  - to get the old default run `ito main`

### Fixed

- Writing an empty string to a new file now correctly reports as a change
- **yamlito:** Block scalar decoding fixes (literal and folded styles)
  - test cases taken from [yaml-test-suite](https://github.com/yaml/yaml-test-suite)
  - explicit indent indicator (`|2`, `>1`) now relative to parent block indent per spec
  - folded scalar line-folding and blank-line handling corrected
  - double-quoted scalar trailing whitespace trimmed correctly before line folds

## [0.4.0] - 2026-06-11

### Added

- **yaml:** Structural mapping edits; rename seq edits to append/insert_at/remove_at

## [0.3.4] - 2026-06-10

### Fixed

- **yamlito:** Reindent block-seq item continuations at green level
- **yamlito:** Fixes and refactorings

## [0.3.2] - 2026-06-10

### Added

- **yaml:** Add yaml::edit for format-preserving in-place edits
- **yamlito:** Add sequence cursor insert/push/remove edit API
- **yamlito:** Continue multiline flow sequence layout on insert/remove
- **yamlito:** Return live node from sequence item edits
- **yaml:** Add sequence push/insert/remove to yaml::edit cursor

### Documentation

- **yaml:** Document yaml::edit .doc entry point and scalar quote-style API

## [0.3.0] - 2026-06-08

### Added

- **scripting:** Prefix builder methods with with_*
- **fs:** Exclude hidden files by default in glob and finder
- **scripting:** Make_cleared returns nothing
- **scripting:** Make_* string methods return nothing instead of the result
- **scripting:** Set_* string methods accept char or string

### Fixed

- **docs:** Make SUMMARY.md mdbook-parseable

## [0.2.0] - 2026-06-02

### Added

- **string:** Add trim_start, trim_end, and array join methods
- **string:** Replace built-in overrides with to_*/make_* variants

### Documentation

- Split strings-arrays-maps into string/array/map topics, add ito-vs-rhai

### Fixed

- **string:** Join takes array by value, not mut ref

## [0.1.2] - 2026-06-02

### Added

- Add cargo-deb packaging for linux x86_64 and aarch64

### Fixed

- **deb:** Fix tarball glob and deb arch copy path
- **deb:** Install aarch64 cross libs and skip strip for cross-arch deb
- **deb:** Copy deb from target/<triple>/debian/ not target/debian/
- **deb:** Use --output to write deb directly to target path
- **deb:** Write debs to target/deb/ to avoid self-copy by dist

## [0.1.1] - 2026-06-01

### Added

- **re:** Add regular expression module

## [0.1.0] - 2026-06-01

### Added

- Initial release of ito

[0.9.0]: https://github.com/denfren/ito/compare/v0.8.0...v0.9.0
[0.8.0]: https://github.com/denfren/ito/compare/v0.7.0...v0.8.0
[0.7.0]: https://github.com/denfren/ito/compare/v0.6.0...v0.7.0
[0.6.0]: https://github.com/denfren/ito/compare/v0.5.0...v0.6.0
[0.5.0]: https://github.com/denfren/ito/compare/v0.4.0...v0.5.0
[0.4.0]: https://github.com/denfren/ito/compare/v0.3.4...v0.4.0
[0.3.4]: https://github.com/denfren/ito/compare/v0.3.2...v0.3.4
[0.3.2]: https://github.com/denfren/ito/compare/v0.3.0...v0.3.2
[0.3.0]: https://github.com/denfren/ito/compare/v0.2.0...v0.3.0
[0.2.0]: https://github.com/denfren/ito/compare/v0.1.2...v0.2.0
[0.1.2]: https://github.com/denfren/ito/compare/v0.1.1...v0.1.2
[0.1.1]: https://github.com/denfren/ito/compare/v0.1.0...v0.1.1
[0.1.0]: https://github.com/denfren/ito/releases/tag/v0.1.0

