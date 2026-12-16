# `yaml` — YAML

Parse YAML into Luau values, write Luau values as YAML, and edit YAML text
without disturbing the rest of it (comments, quoting, layout, key order).
Built on the `yamlito` crate: YAML 1.2, Core schema (`yes`, `0755` and `1:30`
are strings here).

| Function | Effect |
| --- | --- |
| `yaml.parse(text, opts?)` | YAML text to Luau values (strict by default, see [options](#yamlparse)). |
| `yaml.to_string(data, opts?)` | Luau values to block-style YAML text. |
| `yaml.edit(text, opts?)` | A [cursor](#yamledit) that edits the text in place and keeps everything else byte for byte. |

These are plain functions (not `yaml:parse`). There is no `to_string_pretty`:
`pretty` is an option (and a no-op for YAML, which has no compact block form).

## Example

```lua
local cfg = yaml.parse(fs.read("app.yaml"))
print(cfg.server.port)

local c = yaml.edit(fs.read("app.yaml"))
c:set({"server", "port"}, 8081)
 :set_comment({"server", "port"}, "behind the proxy")
 :insert({"features"}, nil, "metrics")
fs.write("app.yaml", c:to_string())
```

## Value mapping

- Mappings become tables, sequences become tables carrying the array marker
  (`table.array`, so an empty sequence round-trips), null and an empty value
  become the global `null`. An empty stream is `null`.
- Integers are Luau numbers. An integer beyond 2^53 (which a double cannot
  hold exactly) is an error unless `big_numbers = "string"`, which reads it
  as its text; `.nan`, `.inf` and `-.inf` are Luau NaN and
  infinities and are written back as such.
- Aliases are replaced by a copy of their anchor's value (within the crate's
  default limits on alias depth and expansion, which stop a document built to
  exhaust memory); anchors are dropped. A tag is an error unless `tags = "strip"` drops it (see `tags`).
- **Mapping keys are always strings.** A key that is a number, boolean or
  null is turned into its canonical text (`1`, `0x1F` becomes `31`, `true`,
  `null`, `1.0`), since a table with keys `1..n` is a sequence to Luau. A
  sequence or mapping used as a key has no Luau form and is an error (only
  `yaml.edit` reads such a document).
- Writing: keys of every mapping are **sorted** (byte order), so the same
  table gives the same text; strings that would read back as another type
  (`"1"`, `"true"`, `"null"`, `"yes"`) are quoted. Luau cannot hold a
  mapping with repeated keys, so there is no `duplicate_keys = "keep"`.
- `to_string` errors (`yaml serialize error at `a.b[2]`: ...`) for mixed or
  sparse tables, functions, invalid UTF-8 and cycles. Whole floats up to
  2^53 are written as integers.

### Not a round-trip

`parse` then `to_string` loses comments, quoting, anchors, tags and key order.
Anything exact is `yaml.edit`.

## `yaml.parse`

`yaml.parse(text, opts?) -> any`. **Unknown option names and wrongly typed values
are errors** (`yaml.parse: bad option `x` (expected `max_depth`: integer >= 0,
...)`). Strict by default; each strictness has a named opt-out.

| Option | Meaning |
| --- | --- |
| `max_depth` | integer >= 0: deepest nesting of collections (default 128). |
| `duplicate_keys` | `"error"` (default), `"first"`, `"last"`: what a key occurring twice (also after keys became text) does. |
| `big_numbers` | `"error"` (default), `"string"`: an integer beyond 2^53, which a Luau number cannot hold exactly, raises or is read as its text. |
| `merge_keys` | `"error"` (default), `"on"`, `"literal"`: the `<<` merge key: refuse, apply it, or keep `<<` as an ordinary key. |
| `tags` | `"error"` (default), `"strip"`: a tag outside the Core schema (`!Ref`, `!!binary`) or one that does not fit its node (`!!int abc`). `"strip"` gives the value the node has without the tag. |
| `documents` | boolean: return an array with one value per document. Without it a multi-document stream is an error. |

Errors carry the crate's message and the position:
`yaml.parse: key "a" occurs twice in the top-level mapping (entries 1 and 2)
(the option `duplicate_keys = "last"` ...)`, parse errors end in
`at line L, column C`.

## `yaml.to_string`

`yaml.to_string(data, opts?) -> string` writes block YAML ending in a newline.

| Option | Meaning |
| --- | --- |
| `pretty` | boolean: accepted, no effect. |
| `indent` | integer 1..9: columns of a nested block below its key (default: 2). |
| `seq_indent` | integer 0..9: columns of a block sequence's `- ` below its key; `0` is `key:` with the dashes at the same column (default: follows `indent`). |
| `newline` | `"lf"` (default) or `"crlf"`: line break. |
| `documents` | boolean (default `false`): `true`: `data` is an array; write one document each, separated by `---`. |

A width the crate cannot write is its message prefixed with the function name
(`yaml.to_string: indent 0 cannot be written ...`).

## Typed values

What a Luau table cannot say (a tag, a binary, an integer beyond 2^53, a key
that is not a string, how a value is laid out) is a **value** you build with a
constructor; nothing is written as YAML text, and a value that cannot exist
fails where it is built. Every constructor returns the shared value type of
[values](../values.md) (`typeof` `yaml.int`, `yaml.tagged`, ...), which
`c:set`, `c:insert`, `yaml.to_string` and the other constructors take at any
depth, and which `c:get` returns, so `c:set(q, c:get(p))` copies a node with
its tags, binaries, exact numbers and typed keys.

| Constructor | Value |
| --- | --- |
| `yaml.int(n)` | an integer; `n` is a whole number or its digits as a string, which is how an integer beyond 2^53 or 64 bits is spelled |
| `yaml.float(x)` | a float (`nan` and `inf` included) |
| `yaml.bool(b)`, `yaml.null()` | a boolean, null |
| `yaml.string(s)` | a string (for a layout request, see below) |
| `yaml.tagged(tag, value)` | `value` with a tag: `"!Ref"`, `"!!set"`, `"!<tag:example.com,2000:x>"` or `"tag:example.com,2000:x"`. The grammar is checked, a Core schema tag (`!!int`, `!!str`, ...) is refused (write the value itself), a tagged value cannot be tagged again |
| `yaml.binary(bytes)` | `!!binary`; the base64 is done for you (`yaml.tagged("!!binary", "aGk=")` is the same value) |
| `yaml.seq{...}` | a sequence of the items |
| `yaml.map{ {k, v}, ... }` | a mapping from ordered pairs; a key is any scalar, a typed one (`yaml.int(200)`) or even a sequence or mapping value. Two equal keys fail at construction |

```lua
c:set({"Resources", "Bucket", "Name"}, yaml.tagged("!Sub", "b-${Env}"))
c:set({"Codes"}, yaml.map{ {yaml.int(200), "ok"}, {yaml.int(404), "missing"} })
c:parse({"Codes", yaml.int(200)})                    -- "ok"
c:set({"Id"}, yaml.int("123456789012345678901"))     -- the exact digits
```

A read value has the same methods: `v:tag()` and `v:value()` of a tagged
value, `v:bytes()` of a binary, `v:keys()` / `for k, v in v` of a mapping
(a key that is not a string comes back as a typed value). `parse()` stays the
lossy plain form: a tag is an error unless `tags = "strip"` is an option of the
cursor (then the value without the tag; a constructed value has no cursor and
drops it), a binary is its base64 text, keys become text (two that collide
that way are an error unless `duplicate_keys` picks one). A value in a format
that cannot hold a tag, a binary or a typed key is refused naming the path:
`json serialize error at `v`: a yaml.tagged cannot be written to json`.

### Layout requests

A value made by `yaml.seq`, `yaml.map` or `yaml.string` (or any value) takes a
layout request; the method changes the value **in place** and returns it:
`:flow()` / `:block()` for a sequence or mapping, `:plain()`, `:single()`,
`:double()`, `:literal()`, `:folded()` for a string (the names of `c:style`).

```lua
c:set({"ports"}, yaml.seq{80, 443}:flow())              -- ports: [80, 443]
c:set({"motd"}, yaml.string("hello\nworld\n"):literal())
yaml.to_string({a = yaml.seq{1, 2}:flow()})              -- a: [1, 2]
```

A request is not part of the value: `==`, `tostring` and `parse` ignore it,
and other formats drop it. Plain Luau tables and strings follow the document's
layout as before. A request that cannot be met fails at the write naming the
place and leaves the document unchanged: a literal or folded string, or a
`:block()` collection, inside a collection that is flow, a plain string that
would read as another type (`yaml.string("1"):plain()`), a string a block
scalar cannot hold (a control character, a leading space). A value is copied
when it is written, so changing it afterwards changes nothing already written.

## `yaml.edit`

`yaml.edit(text, opts?) -> cursor` parses the text (strictly for structure; `opts` are
those of `parse` except `documents`, used by `get`) and returns a cursor that
owns the text. `c:to_string()` returns the original bytes if nothing was
changed. Mutating methods change the text in place and **return the cursor**
(chain them); an edit that is refused raises and leaves the text unchanged.

### Paths

Every method that names a place takes a path: a table array of strings (keys)
and integers (**1-based**), `{}` being the root:

```lua
c:parse({"servers", 1, "host"})
c:set({"a.b"}, 1)          -- a dotted string is not split: keys may contain dots
```

An integer into a mapping addresses the entry at that position, which reaches
a key that occurs twice or any key at all. With `duplicate_keys = "first"` or `"last"` in `yaml.edit`, `get` and `has` read the first or last entry of a repeated key; by default they raise, and edits through a repeated key always do. A string is always a *string* key:
`{"ports", "200"}` does not find the integer key of `200: x`. Address a key
of another type with a typed scalar: `{"ports", yaml.int(200)}`,
`yaml.bool(true)`, `yaml.null()`, `yaml.float(1.5)` (`yaml.string("a")` is
`"a"`); a plain Luau integer is always a position. A key that is a sequence
or a mapping is reached by position. A string that misses but is spelled
like a key of another type raises and names the form to use (`no string key
"200" at ports, but entry 1 has the integer key yaml.int(200); address it
with yaml.int(200) in the path (or by its position, 1)`), for reads and
edits alike, so `set` never adds a twin `'200':` key. `insert` and
`rename_key` take a typed scalar as the key too (`c:insert({"ports"},
yaml.int(500), "x")`). The `{key = v}` element of earlier versions is gone
and says what replaces it. A path stays inside one document: the cursor
`yaml.edit` returns stands in the first document, whatever the number of documents,
and `c:document(n)` is a view of document n (1-based) with the same methods:
`c:document(2):parse({"spec", "replicas"})`. `c:documents()` returns a view of each, and
`view:document_number()` says which document a view is in. A path that names nothing
in the first document but something in a later one raises and names
`c:document(n)`. A document that holds no node (only `---` or comments) reads as
empty: `has` is `false`, `items` and `select` return nothing, and `get` of the document
itself raises and says it is empty; so does `c:parse({})` of a text with no document at
all (empty, or only comments and blank lines). A document that is a single scalar
(`"foo"`, with or without `---`, comments or blank lines around it) reads as that value. A path is looked up again on every call, so it always names what is
there *now*.

Edit errors are `yaml.edit: ` plus a message with the path rendered as
`a.b[2]` (indices from 1, `["a b"]` for a key that is not a word,
`[{key = 200}]` for a typed key, `the root` for `{}`): `nothing at a.x`,
`index 5 is out of range for the 2 items at a`, `a: expected a mapping,
found a scalar`, `key "b" already exists at a`, `key "a" occurs more than
once at the root (...); address one by its position`. The four format
modules word these the same way.

### Common methods

| Method | Effect |
| --- | --- |
| `c:to_string()` | The text. |
| `c:get(path)` | The [value](../values.md) at `path` (a userdata: `typeof`, `kind()`, `is_*`, `as_*`, `parse()`, and `len`/`get`/`keys`/iteration for containers), `nil` when absent. It never raises because a value is unrepresentable, but still raises for a bad place (an alias or ambiguous key on the path, a bad path, no document). An integer beyond 64 bits or a float beyond a double is a `yaml.int`/`yaml.float` that keeps its digits (`set`/`insert` write them back; only `parse` applies `big_numbers`); a tag outside the Core schema or a repeated key inside the value is `yaml.unsupported`, and `parse` raises what the read raised before. It carries the cursor's read options. Accepted by `c:set`/`c:insert`/`to_string` at any depth. |
| `c:parse(path)` | The plain Luau value at `path`, converted as `yaml.parse` does, `nil` when absent (`null` for a null value): `c:get(path):parse()`. On a view the path is optional (`v:parse()` is the view's own value). The cursor works on the text's places: a path does not go through an alias, and one that would raises and says which alias; the alias place itself reads its value whole. A merge key `<<` is not followed either: a key it brings in is not a place of the mapping, so a path to it reads as absent (`nil`, and `c:at` names the merge key); read the mapping whole with `merge_keys = "on"` to get the merged value. |
| `c:get_raw(path)` | The YAML text of the node at `path`, exactly as written (what `set_raw` takes), `nil` when absent; a path that runs through an alias or into another document raises and says so, since there is no text of its own there. An anchor or tag in front of the node is not part of it; `set_raw` keeps them. |
| `c:has(path)` | Whether `path` names a place: the same test as `c:at(path)`. Then `c:get_raw(path)` returns its text, except for a key that occurs more than once (it is there, but ambiguous unless `duplicate_keys` picks one); `c:parse(path)` returns its value when it has a Luau form. Below an alias `has` is `false` (no place of its own), and the other reads raise there; a path that names several places is `true`. |
| `c:set(path, data)` | Replace the value, or add the last key of `path` (not intermediate keys). Comments of the entry stay. `nil` is an error: remove with `c:remove`, write `null` with the `null` sentinel. |
| `c:select(path)` | Views of every place the path names, in source order; a match step may match several elements. |
| `c:set_raw(path, text)` | Same with YAML text for the node (`"[1, 2]"`, `"'q'"`, `"&a {k: v}"`), no re-quoting. |
| `c:insert(path, key_or_index, data, [at])` | Into the mapping at `path` by key, a string or `{key = v}` (`at`: 1-based position, default append), or into the sequence by position (`nil` appends). |
| `c:insert_raw(path, key_or_index, text, [at])` | Same with YAML text. |
| `c:remove(path, [opts])` | Remove the item with its comma/separator, its attached comments and the surplus blank lines; see below. |
| `c:rename_key(path, new)` | Rewrite the key in place (`new`: a string or `{key = v}`). On a view of the entry (`v:rename_key({}, new)`) the view moves with the key. |
| `c:move(path, to)` | Move the entry or item to the 1-based position `to` of its parent, with its comments. |
| `c:sort(parent, [order])` | Sort a mapping by key or a sequence by item: `"asc"` (default), `"desc"`, or `function(a, b) return a < b end` (true when `a` goes first). |
| `c:comment(path)`, `c:set_comment(path, text)`, `c:remove_comment(path)` | Leading comment (the lines above). See below. |
| `c:trailing_comment(path)`, `c:set_trailing_comment(path, text)`, `c:remove_trailing_comment(path)` | After the value, same line. |
| `c:key_comment(path)`, `c:set_key_comment(path, text)`, `c:remove_key_comment(path)` | After `key:` / `- ` when the value starts on a later line. |
| `c:layout(opts?)` | Widths for later writes: `indent` (integer 1..9), `seq_indent` (integer 0..9), `newline` (`"lf"` or `"crlf"`), as in `to_string`. Default: sampled from the document. `c:layout({})` goes back to that. |

Comments are three methods per slot, so the second argument is never a mode: `c:comment(path)` reads (the text, `""` for a bare `#`, or `nil` when there is none or nothing is at `path`), `c:set_comment(path, text)` writes (`""` writes a bare `#`; a missing or `nil` text is an error, it never removes) and `c:remove_comment(path)` removes (removing what is not there succeeds). The same three exist for `trailing_comment` and `key_comment`. A read takes exactly one argument. A comment position the entry does not have is refused with the reason (e.g. no key comment while the value is on
the key's line: `c:set_placement(path, "next")` first). The comment above the
first entry of a document belongs to that entry (`c:comment({"a"})`), not to the
document; the document's own comment is the run directly under its `---`
(`c:comment({})`, or `c:document(n):comment({})` for another document). Comments that are
attached to nothing (blank lines on both sides, after the last entry, around
`---`) are reached through the trivia methods below.

**Reading and whitespace of a replaced comment.** A read strips the `#` and at most one ASCII space after it; other whitespace stays part of the text, so `#   x` reads as `"  x"` and writing back what you read changes no byte. A write that replaces a comment keeps its white space: the run between the content (or the opener or indicator) and the marker of a trailing or key comment verbatim (spaces or tabs), and the spacing after the marker as the readers strip it, so `c:set_comment(path, c:comment(path))` (and the trailing and key forms) leave the text byte-identical, `#foo` replaced by `bar` becomes `#bar` and `# foo` becomes `# bar`. A leading comment's new lines take the spacing of the first replaced line that has text (and the item's indent). A replaced comment that is empty (a bare marker, or only white space after it) is no evidence about the spacing after the marker, so the default applies (`# bar`) while the padding before the marker is still kept: `a: 1  #` set to `comment` becomes `a: 1  # comment`. An empty new text writes only the marker. A new comment is `# text` after a single space. Adding a comment after removing one cannot restore the padding (nothing is left to retain).

### Matching elements and entries

A path step can pick a child by its fields instead of naming it: a table with only
these fields (all of them must hold), placed where the position or key would go:

| Field | Matches children |
| --- | --- |
| `where = {name = "app"}` | whose fields exist and equal these values |
| `where_not = {name = "app"}` | whose fields are absent or differ |
| `has = {"image"}` | that have these fields, whatever their value |
| `has_not = {"image"}` | that have none of them |
| `nth = k` | the k-th (1-based, source order) of what the rest matches |

The children are the elements of a list or the entries of a mapping; the fields are
those of the child's value. So a match step stands for "any one child here, with these
fields": on a mapping `{"jobs", {has = {"uses"}}}` is every job whose value has `uses`,
not a key `uses` of `jobs`. Only children that are mappings have fields: a scalar
matches no filter, not even `where_not` or `has_not`. Values are plain Luau values,
compared with the field as `c:parse` reads it (numbers across integer and float, tables
whatever their key order).

```lua
local c = yaml.edit(manifest)
c:set({"spec", "containers", {where = {name = "app"}}, "image"}, "app:2")
for _, step in ipairs(c:select({"jobs", yaml.any, "steps", {has = {"uses"}}})) do
  print(step:parse({"uses"}))
end
```

`yaml.any` as a step is any one child, with no filter (a value, not a string, so no key
is reserved; the same value as `hcl.any` and the other modules' `any`).

A path names the places of the **whole path**: `any` and match steps go into every child
they pick, a scalar has no children, and the places that exist are what the path names.
`get({"xs", yaml.any, "k"})` reads the one element that has `k`. Every method that works on
one place (`get`, `get_raw`, `at`, `items`, the comment and trivia methods, `set`,
`remove`, `rename_key`, ...) needs exactly one: several raise and list them, none reads
as absent for a read (`get` is `nil`) and raises for an edit. An edit whose place does
not exist yet (`set` adding a key) needs exactly one place for the path without its last
step. `has` is `true` for one place or several (it is there, ambiguously) and `false` for
none. `c:select(path)` lists every place as views. Nothing ever creates a child.

A view reached through a list element stands at its position, so to remove several
while iterating, go from the last; a view of a mapping entry stands at its key and
survives removals of its siblings.

The cursor edits the text's structure, and an alias (`*name`) is a leaf in it, like a
scalar: `c:style(path)` is `"alias"` and `c:get_raw(path)` is `*name`. A path never goes
through an alias: a read or edit whose path would raises and names the alias. `c:select`
is a scan, so it stops at an alias without an error: it lists the alias place where a
step picks it, and nothing below it (what the anchor holds is listed at the anchored
node). A read or edit whose match step would have to test an alias's fields raises too.
The alias place itself is an ordinary place for edits of the place: `set`, `set_raw`
and `remove` replace or drop it, `rename_key` renames its key, and its comments,
trivia and `set_placement` work. Edits of a node's content or form raise on it, since
an alias has neither: `set_style`, `sort`, `insert`, `set_anchor` and `remove_anchor`
(edit the anchored node instead). Only `c:get` and `c:parse` follow aliases, since it reads values: the alias place reads its
anchor's value whole. A `<<` merge key is an entry like any other (`{"b", "<<"}`
addresses it, `any` picks it, its value is the alias); the keys it brings in are not
places (`get` and `parse` read `nil`, `has` is `false`, and the `c:at` error names the merge key),
and `c:parse` of the mapping with `merge_keys = "on"` reads the merged value.

`c:select` and the other reads of the root cursor see the first document only, like
every path. To scan a whole stream, go through the documents:

```lua
for _, d in ipairs(c:documents()) do
  for _, v in ipairs(d:select({"spec", "containers", {has = {"image"}}})) do
    print(d:document_number(), v:parse({"image"}))
  end
end
```

A view's `view:path()` is its path within its document; with `view:document_number()`
it names the place (`c:document(v:document_number()):at(v:path())`).

### Views

`c:at(path)` returns a **view**: a cursor over the same text that stands at
`path`. A view has the same methods and signatures as `c`, and every path it
takes is relative to where it stands (`{}` is the view itself). `c:items(path)`
returns the children of the container at `path` as an array of views, in
source order. Both work on a view the same way (`view:at(p)`, `view:items(p)`),
bases concatenate, and a method that changes the text returns the view it was
called on, so calls chain. `c:at` raises when nothing is at `path`, so check with `c:has(path)` first: reads that may find nothing (`get`, the comment and trivia reads) return `nil`, while edits, `at` and `items` raise; there are no `try_*` variants. For example:

```lua
for _, srv in ipairs(c:items({"servers"})) do
  srv:set({"port"}, 8080):set_comment({"port"}, "behind the proxy")
end
```

- A view is a **coordinate, not an identity**. It holds the shared text and a
  path and resolves the path again on every call, so an edit through any view
  or `c` is seen by all of them. A position shifts when an earlier sibling is
  removed; `items` therefore hands out views by key wherever the node has
  one, and by position only for sequence elements and for a key that occurs
  more than once.
- `at` and `items` need the place to exist now (`nothing at servers[3]`). A
  view whose place is gone later fails at its next use with the **absolute**
  path (`yaml.edit: nothing at servers[2]`); it never follows the node and
  never reads as missing. Every error of a view names the absolute path.
- `items(path)` of a scalar (or a missing path) is an error. A child is
  addressed by its key, `{key = v}` where the key is not a string, or by its
  position when the key occurs more than once or cannot be spelled.
- `c:to_string()` exists on the root cursor only: on a view it raises
  (`to_string is only available on the root cursor; a view addresses a place
  in the text, not a text of its own`). `tostring(view)` says where the view is.
- `c:layout(opts)` is a property of the shared text: it changes the layout for
  the root and for every view.
- Methods that work on the whole text (`c:fix`, `c:reindent` and the document methods) act on it
  whichever cursor they are called on.
- A function you pass to an edit (the comparator of `c:sort`) must not use the
  cursor or any view of the same text: that raises `the text is being edited`.

- `view:path()` is where the view stands, as an absolute path table
  (`{}` for the root): `c:at(view:path())` reaches the same place again.
  `view:key()` is what the place is called in its parent: the key of an
  entry (a typed key as its value), the 1-based position of an element,
  `nil` for the root. An entry whose key occurs more than once is addressed
  by position, so its `key()` is that position.
- The children of a mapping are its entries by key (`{key = 200}` for `200:`), of a sequence its items by position. The root's children are those of the first document's root, however many documents there are; another document's are `c:document(n):items({})`. `view:path()` is the path within the view's document.

### Trivia: the lines between items

The blank lines and comments between two items are one editable block, read
and written as an array of lines (verbatim, comment markers and the line's own
indent kept, no line end; a blank line is `""`). The gap *after* an item and
the gap *before* the next one are the **same** gap, so there is no double
ownership: `c:trivia_after({"a"})` and `c:trivia_before({"b"})` read the same
lines. Before the first item is its header, after the last its footer; a
container without items has the one gap `c:trivia_inside(path)`. In YAML `c:trivia_inside(path)` is the gap between an item's opener and its content: the one gap of an empty container or empty file, the lines between `key:` / `- ` and a value that starts on a later line, and the lines between `---` and the first node of a document. Gaps are addressed, not owned, so two names can address one gap: for a non-empty block collection on a later line `c:trivia_inside({"a"})` is the same gap as `c:trivia_before({"a", "x"})` (a write through either shows in both), and for a scalar value it is the only name of its gap. A bare document (no `---`) has no opener, so its `c:trivia_inside({})` is `nil`.

| Method | Effect |
| --- | --- |
| `c:trivia_before(path)`, `c:trivia_after(path)`, `c:trivia_inside(path)` | The lines of the gap: an array of strings, `{}` for a gap that holds nothing, `nil` where there is no such gap (inside a token, `inside` of a scalar that starts on the key's line, or `inside` of a document without `---`) or nothing at `path`; a key that names several entries is an error (address one by position). |
| `c:set_trivia_before(path, lines)`, `c:set_trivia_after(path, lines)`, `c:set_trivia_inside(path, lines)` | Replace the gap; `{}` leaves no trivia at all (there is no remove method). A missing or `nil` `lines` is an error. |

`c:comment(path)` is a view on the same layer: the comment run touching the
item at the end of its before-gap. Setting it rewrites only that run.

A write is refused, and the text left as it was, when a line is not whitespace
or a comment of the format (`cannot set trivia: line 1 ... is neither white
space nor a comment`), contains a line break, would change the document's
value (what looked like trivia would become content, or end it), or has no
gap to go to. `c:set_trivia_before(path, c:trivia_before(path))` leaves the
text unchanged. A document is the empty path of its view: `c:document(2):trivia_before({})` is the comment and blank lines in front of the second document's first token (`%`, `---` or the root), `c:document(2):trivia_inside({})` those between its `---` and the first node (`{}` of the root cursor is the first document). `c:trivia_before({"a"})` of the first entry of a mapping is its header gap. The mandatory indent (block nesting, `- `) is not part of a line; a comment line indented differently keeps the difference. Not a gap: the content of block scalars, the inside of multi-line scalars, and the rest of a line after `---` (`--- # c` is no trivia). A blank line after a `|+` scalar is the scalar's own content, so setting one there is refused (`cannot set trivia: ... would become content`).

### Removing

`opts` is `{comment = bool, blank_before = "collapse" | "remove" | false, blank_after = same}`; unknown keys or other values are errors. Defaults: `comment = true` removes the comment run attached to the item (detached comments always stay); `blank_before`/`blank_after` `"collapse"` reduce the blank lines around the removal point to one (`A b b B b b C` becomes `A b C`, never two), `"remove"` deletes that side's blank lines, `false` leaves that side alone. A blank line the removal newly puts at the start or end of a container is dropped.

New text follows the document's own layout (indent width, sequence
indentation, flow spacing, quote style, line endings) unless `layout` says
otherwise.

### YAML extras

| Method | Effect |
| --- | --- |
| `c:anchor(path)`, `c:set_anchor(path, name)`, `c:remove_anchor(path)` | Read (the name, or `nil`), set or rename, and remove the anchor (removing what is not there succeeds; a missing or `nil` name is an error, it never removes). An edit never checks references: an alias that loses its anchor is reported when the document is decoded. An alias place (`*name`) has no anchor of its own: `c:anchor` of it is `nil`, and `c:set_anchor` of it raises (anchor the node the alias stands for). |
| `c:style(path)`, `c:set_style(path, style)` | Read the style (`"alias"` for an alias, `nil` when nothing is at `path`), or rewrite a scalar as `"plain"`, `"single"`, `"double"`, `"literal"`, `"folded"`, or a collection as `"block"` or `"flow"`; refused when it would change the value (`'42'` as plain). Comments are carried. |
| `c:placement(path)`, `c:set_placement(path, p)` | `"same"` or `"next"`: where the value starts relative to its `key:` / `- `. |
| `c:document(n)`, `c:documents()` | A view of document n (1-based), or of each document. |
| `c:insert_document(index, data)`, `c:push_document(data)`, `c:remove_document(i)`, `c:move_document(i, to)`, `c:reorder_documents(order)` | Documents of a stream, 1-based. |
| `c:reorder(parent, order)` | `order[i]` is the current position of the entry that ends at position `i`. |
| `c:move_to(path, new_parent, at?)` | Move an entry or item into another collection of the same kind (any document), at the 1-based position `at` (default append). A mapping entry keeps its key; rename it with `rename_key`. |
| `c:reindent(opts?)` | Rewrite the whole document with these widths (default: the cursor's layout). |
| `c:fix(name)` | A whole-document rewrite, returns `{changed = n, skipped = {{start, stop, reason}, ...}}`. Names: `yaml11_bool_to_yaml12`, `yaml11_octal_to_quoted`, `yaml11_sexagesimal_to_quoted`, `quote_yaml11_bool`, `quote_yaml11_hazards`, `trim_trailing_whitespace`, `unquote_scalars`, `prefer_single_quotes`. |

A method of another format (`restyle`, `insert_item`, ...) is absent: calling it
gives Luau's `attempt to call a nil value (method 'x')`.

## Changes from the earlier `yaml` module

- `yaml.parse(text, name?, opts?)` is `yaml.parse(text, opts?)`; `parse_multi`
  and `to_string_multi` are `{documents = true}`. Errors say `at line L,
  column C`, not `at byte N`.
- The node cursor (`s:doc()["a"]:add(...)`, `:read`, `:write`, `try_*`) is
  replaced by the path-addressed cursor above.
- Layout options are options of `to_string`/`layout`, not a trailing table
  of each writing method.
