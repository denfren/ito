# `toml` — TOML

Parse and write TOML, and edit a document without disturbing anything you did
not touch (comments, quoting, order, spacing). Pure computation, no disk access.

| Function | Effect |
| --- | --- |
| `toml.parse(text, opts?)` | TOML text to native Luau values (lossy). |
| `toml.to_string(data, opts?)` | Luau values to TOML text (the top level must be a table). |
| `toml.edit(text, opts?)` | A [cursor](#tomledit) that edits the text in place, losslessly. |
| `toml.date{...}`, `toml.time{...}`, `toml.datetime{...}` | [Typed](#typed-dates-and-times) date, time and date-time values, for writing. |

## Example

```lua
local cfg = toml.parse(fs.read("Cargo.toml"))
print(cfg.package.version)

local c = toml.edit(fs.read("Cargo.toml"))
c:set({"package", "version"}, "1.2.0"):set_comment({"package", "version"}, "bumped")
fs.write("Cargo.toml", c:to_string())
```

## Value mapping, and what is lost

`parse` and `to_string` go through plain Luau values and are lossy by design.
Anything exact is `toml.edit`.

- Tables become keyed tables, arrays become sequences carrying the array
  marker (`table.array`), so `a = []` round-trips. An empty table without the
  marker is a TOML table.
- **Datetimes are returned as strings** by `parse` and `c:parse` (and by
  `v:parse()` of a `c:get` [value](../values.md)), their RFC 3339
  text (a space between date and time is written as `T`): `"1979-05-27T07:32:00Z"`,
  `"07:32:00"`, `"1979-05-27"`. `c:get` returns a typed `toml.date`, `toml.time`
  or `toml.datetime` instead; `c:get_raw` of `toml.edit` gives the text as
  written. To **write** one, make a [typed value](#typed-dates-and-times)
  (`toml.date{...}`); a string stays a string, quoted.
- TOML has **no null**. `to_string` raises `toml serialize error at \`a.b\`:
  TOML has no null`; `parse` never produces `null`.
- Keys are written **sorted**; comments, quoting and layout are lost by `parse`.
- Luau numbers are doubles: an integer beyond 2^53 is an error, or its
  spelling with `big_numbers = "string"`; a whole float such as `1.0` is
  written as the integer `1`. `nan` and `inf` are valid
  TOML floats and are written as such.
- Mixed or sparse tables, functions, invalid UTF-8 and cycles raise with the
  offending path (`a.b[2]`, 1-based).

Options are tables; **an unknown key or a wrongly typed value is an error**
(``toml.parse: bad option `x` (expected ...)``).

## Typed dates and times

TOML has date, time and date-time literals that Luau cannot express, so `parse`
gives their text. To write one, build it with a constructor. The result is an
immutable [value](../values.md) (the same type `c:get` returns, of kind `date`,
`time` or `datetime`) whose parts are checked when it is made, so a value that
exists is a valid date; you never write TOML text yourself.

| Constructor | Fields | Writes |
| --- | --- | --- |
| `toml.date{year, month, day}` | year 0..9999, month 1..12, day (the month's length, leap years checked) | `2024-01-02` |
| `toml.time{hour, minute, second?, nano?}` | hour 0..23, minute 0..59, second 0..60 (default 0), nano 0..999999999 (default 0) | `07:32:00.5` |
| `toml.datetime{year, month, day, hour, minute, second?, nano?, offset?}` | as above (`second` defaults to 0); `offset` is `"Z"` or whole minutes east of UTC (`-420` is `-07:00`, within ±1439) | `2024-01-02T07:32:00`, with `offset` `2024-01-02T07:32:00Z` |

Without `offset` a `toml.datetime` is a *local* date-time; with it, an *offset*
date-time. Each constructor also takes the TOML text of its kind as a string,
checked as strictly (`toml.date("2024-01-02")`; `toml.datetime` takes either
form). A missing or unknown field, a non-integer, an out-of-range part or a
date that does not exist (`2023-02-29`) is an error naming the constructor and
the field.

A typed value:

- is accepted by `toml.to_string` and by `c:set` and `c:insert` **at any depth**
  (inside tables and arrays) and written as a real TOML literal, not quoted.
  Mixed arrays (`[2024-01-02, 1]`) are valid in the TOML version ito reads and
  writes (1.1).
- has `typeof(v)` `"toml.date"`, `"toml.time"` or `"toml.datetime"`.
- compares with `==` by value, field by field (an offset of `Z` and of `+00:00`
  are different values; a local and an offset date-time are never equal);
  `<` and `<=` order two dates, two times or two *local* date-times. An
  **offset date-time has no order** (nor can it be compared with a local one):
  `<` raises; compare its fields, or `==`.
- has all the [universal methods](../values.md) (`v:kind()`, `v:is_date()`,
  `v:parse()`, ...).
- has `tostring(v)`: the canonical text, exactly what `parse` returns for it
  (`T` separator, seconds always, fraction without trailing zeros).
- has fields: `d.year`, `d.month`, `d.day`, `t.hour`, `t.minute`, `t.second`,
  `t.nano`; a `toml.datetime` has all of them and `offset` (`"Z"`, minutes, or
  `nil` when local). Another field name is an error; assigning raises (make a
  new value).
- cannot be written to another format: `yaml.to_string`, `json.to_string`,
  `hcl.to_string` and their `edit` writers raise ``yaml serialize error at `a[1]`: a toml.date cannot be written to yaml``. Nothing converts it; use
  `tostring(v)` for the string.

```lua
local c = toml.edit("xs = [2024-01-02]\n")
c:insert({"xs"}, 2, toml.date{year = 2024, month = 1, day = 3})
-- xs = [2024-01-02, 2024-01-03]

toml.to_string{released = toml.datetime{year = 2024, month = 1, day = 2,
  hour = 7, minute = 32, second = 0, offset = "Z"}}
-- released = 2024-01-02T07:32:00Z

local d = toml.date(toml.parse("d = 1979-05-27").d)   -- parse text back into a typed value
```

## `toml.parse`

`toml.parse(text, opts?) -> any`

| Option | Meaning |
| --- | --- |
| `max_depth` | integer >= 1, nesting limit (default 128). |
| `duplicate_keys` | `"error"` (default) or `"last"`: a repeated key or redefined table takes the later definition. |
| `big_numbers` | `"error"` (default) or `"string"`: a number a Luau number cannot hold exactly (an integer beyond 2^53) raises, or is read as its spelling (a string). |

Errors read ``toml.parse: <message> at line L, column C`` (column 1-based).

```lua
toml.parse('a = 1979-05-27T07:32:00Z').a   -- "1979-05-27T07:32:00Z"
```

## `toml.to_string`

`toml.to_string(data, opts?) -> string`

| Option | Meaning |
| --- | --- |
| `pretty` | boolean; accepted and a no-op (TOML has only one layout). |
| `indent` | integer >= 0 (at most 32): spaces before the entries below a `[header]`. |
| `newline` | `"lf"` (default) or `"crlf"`. |
| `blank_lines` | boolean (default `true`): an empty line before each `[header]`. |

`data` must be a table: ``toml.to_string: expected a table, got array``.

```lua
toml.to_string({package = {name = "ito"}, ports = {80, 443}})
-- ports = [80, 443]
--
-- [package]
-- name = "ito"
```

## `toml.edit`

`toml.edit(text, opts?) -> cursor`

Parses strictly for structure and returns a cursor that owns the text.
`opts`: `max_depth` (integer >= 1, default 128), `duplicate_keys`
(`"error"`, the default, or `"last"`) and `big_numbers` as for `parse`
(`duplicate_keys` affects `get`/`parse`/`has`, `big_numbers` only `parse`). A refused edit raises and leaves the text unchanged;
errors are prefixed `toml.edit: ` and name the path as `a.b[2]`.

Positions are **paths**: tables of strings and **1-based** integers,
`{"servers", 1, "host"}`; `{}` is the root. A dotted string is not parsed
(keys may contain dots).

Methods mutate in place and return the cursor, so they chain (except where a
result is given):

| Method | Effect |
| --- | --- |
| `c:to_string()` | The text; the original bytes when untouched. |
| `c:get(path)` | The [value](../values.md) at `path` (a userdata of kind `int`, `string`, `date`, `map`, ...), `nil` if absent. It never raises because a value is unrepresentable, but still raises for a bad place (an integer beyond 2^53 is a `toml.int` here); `typeof`, `kind()`, `is_*`, `as_*`, `parse()` and the container methods tell what it is. A date copies as a date through `c:set(q, c:get(p))`. |
| `c:parse(path)` | The plain Luau value at `path`, exactly as `toml.parse` would return it (dates as text; an integer beyond 2^53 raises unless `big_numbers = "string"`), `nil` if absent: `c:get(path):parse()`. On a view the path is optional (`v:parse()` is the view's own value). |
| `c:get_raw(path)` | The TOML text of the value at `path`, exactly as written (what `set_raw` takes), `nil` if absent. A table written as a `[section]` or through dotted keys is not one piece of text: an error (read its entries). |
| `c:has(path)` | Whether `path` names a place: the same test as `c:at(path)`. Then `c:get_raw(path)` returns its text, except for a key that occurs more than once (it is there, but ambiguous) and a table written as a `[section]` or through dotted keys (no single text); `c:get(path)` returns its value. |
| `c:set(path, data)` | `data` may hold [typed dates](#typed-dates-and-times) anywhere. Replace the value at `path`, or add its last key to a table that exists (`[x]`, an inline table, or a table that exists only implicitly through dotted keys or a `[x.y]` header); a table above the last key is never created, `nothing at x` names the first missing one (create it first: `c:insert({}, "x", {})`). An array index one past the end appends (as in json; yaml and hcl raise). Setting a table replaces it. `nil` is an error (remove with `c:remove`; TOML has no null). |
| `c:select(path)` | Views of every place the path names, in source order; a match step may match several elements. |
| `c:set_raw(path, text)` | Same with TOML text for one value (`'"x"'`, `'1979-05-27'`), no re-quoting. Prefer a typed value for dates. |
| `c:insert(path, key_or_index, data, [at])` | Into the table at `path` by string key (`at`: 1-based position among its entries or among its sections, default append), or into the array at `path` at a 1-based position (`nil` appends). |
| `c:insert_raw(path, key_or_index, text, [at])` | Same with TOML text. |
| `c:remove(path, [opts])` | Remove the item with its comma/separator, its attached comments and the surplus blank lines; see below. |
| `c:rename_key(path, new)` | Rename the last key of `path`. On a view of the key (`v:rename_key({}, new)`) the view moves with it. |
| `c:move(path, to)` | Move a member or array element to the 1-based position `to` inside its parent. |
| `c:sort(parent, order?)` | Sort the keys of the table at `parent`: `"asc"` (default), `"desc"` or `function(a_key, b_key) -> boolean` (true when `a` goes first). |
| `c:comment(path)`, `c:set_comment(path, text)`, `c:remove_comment(path)` | The comment lines above the entry or header. |
| `c:trailing_comment(path)`, `c:set_trailing_comment(path, text)`, `c:remove_trailing_comment(path)` | The comment at the end of the line. |
| `c:layout(opts?)` | Layout for later writes: `indent` (integer 0..32), `newline` (`"lf"` or `"crlf"`), `blank_lines` (boolean), each as for `to_string`. Default: sampled from the document; `nil` or `{}` goes back to that. |
| `c:restyle(path, style)` | Rewrite the table at `path` as `"section"` (`[header]`), `"inline"` (`{ a = 1 }`) or `"dotted"` (`key.a = 1`). |

Comments are three methods per slot, so the second argument is never a mode: `c:comment(path)` reads (the text, `""` for a bare `#`, or `nil` when there is none or nothing is at `path`), `c:set_comment(path, text)` writes (`""` writes a bare `#`; a missing or `nil` text is an error, it never removes) and `c:remove_comment(path)` removes (removing what is not there succeeds). The same three exist for `trailing_comment`. A read takes exactly one argument.

**Reading and whitespace of a replaced comment.** A read strips the `#` and at most one ASCII space after it; other whitespace stays part of the text, so `#   x` reads as `"  x"` and writing back what you read changes no byte. A write that replaces a comment keeps its white space: the run between the content (or the opener or indicator) and the marker of a trailing or key comment verbatim (spaces or tabs), and the spacing after the marker as the readers strip it, so `c:set_comment(path, c:comment(path))` (and the trailing and key forms) leave the text byte-identical, `#foo` replaced by `bar` becomes `#bar` and `# foo` becomes `# bar`. A leading comment's new lines take the spacing of the first replaced line that has text (and the item's indent). A replaced comment that is empty (a bare marker, or only white space after it) is no evidence about the spacing after the marker, so the default applies (`# bar`) while the padding before the marker is still kept: `a = 1  #` set to `comment` becomes `a = 1  # comment`. An empty new text writes only the marker. A new comment is `# text` after a single space. Adding a comment after removing one cannot restore the padding (nothing is left to retain).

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
whatever their key order; a date as its text). Give a typed value (`toml.date(...)`) to compare
against a date as a date.

```lua
local c = toml.edit(cargo)
c:set({"bin", {where = {name = "cli"}}, "path"}, "src/main.rs")   -- [[bin]] tables
for _, dep in ipairs(c:select({"dependencies", {has = {"features"}}})) do print(dep:key()) end
```

`toml.any` as a step is any one child, with no filter (a value, not a string, so no key
is reserved; the same value as `hcl.any` and the other modules' `any`).

A path names the places of the **whole path**: `any` and match steps go into every child
they pick, a scalar has no children, and the places that exist are what the path names.
`get({"xs", toml.any, "k"})` reads the one element that has `k`. Every method that works on
one place (`get`, `get_raw`, `at`, `items`, the comment and trivia methods, `set`,
`remove`, `rename_key`, ...) needs exactly one: several raise and list them, none reads
as absent for a read (`get` is `nil`) and raises for an edit. An edit whose place does
not exist yet (`set` adding a key) needs exactly one place for the path without its last
step. `has` is `true` for one place or several (it is there, ambiguously) and `false` for
none. `c:select(path)` lists every place as views. Nothing ever creates a child.

A view reached through a list element stands at its position, so to remove several
while iterating, go from the last; a view of a mapping entry stands at its key and
survives removals of its siblings.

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
  path (`toml.edit: nothing at servers[2]`); it never follows the node and
  never reads as missing. Every error of a view names the absolute path.
- `items(path)` of a scalar (or a missing path) is an error. A child is
  addressed by its key, or by its
  position when the key occurs more than once or cannot be spelled.
- `c:to_string()` exists on the root cursor only: on a view it raises
  (`to_string is only available on the root cursor; a view addresses a place
  in the text, not a text of its own`). `tostring(view)` says where the view is.
- `c:layout(opts)` is a property of the shared text: it changes the layout for
  the root and for every view.
- Methods that work on the whole text (`c:layout`) act on it
  whichever cursor they are called on.
- A function you pass to an edit (the comparator of `c:sort`) must not use the
  cursor or any view of the same text: that raises `the text is being edited`.

- `view:path()` is where the view stands, as an absolute path table
  (`{}` for the root): `c:at(view:path())` reaches the same place again.
  `view:key()` is what the place is called in its parent: the key of an
  entry (a typed key as its value), the 1-based position of an element,
  `nil` for the root. An entry whose key occurs more than once is addressed
  by position, so its `key()` is that position.
- The children of a table are its keys and sub-tables by name, each once however it is spelled (`a.b = 1`, a `[a.b]` header and an inline table all give `a`, then `b`), in the order they first appear; of an array, or of an array of tables (`[[x]]`), the elements by position. A table that is made of headers or dotted keys has children and can be a view even though it has no value of its own.

### Trivia: the lines between items

The blank lines and comments between two items are one editable block, read
and written as an array of lines (verbatim, comment markers and the line's own
indent kept, no line end; a blank line is `""`). The gap *after* an item and
the gap *before* the next one are the **same** gap, so there is no double
ownership: `c:trivia_after({"a"})` and `c:trivia_before({"b"})` read the same
lines. Before the first item is its header, after the last its footer; a
container without items has the one gap `c:trivia_inside(path)`.

| Method | Effect |
| --- | --- |
| `c:trivia_before(path)`, `c:trivia_after(path)`, `c:trivia_inside(path)` | The lines of the gap: an array of strings, `{}` for a gap that holds nothing, `nil` where there is no such gap (inside a token, or `inside` of a container with items) or nothing at `path`; a key that names several entries is an error (address one by position). |
| `c:set_trivia_before(path, lines)`, `c:set_trivia_after(path, lines)`, `c:set_trivia_inside(path, lines)` | Replace the gap; `{}` leaves no trivia at all (there is no remove method). A missing or `nil` `lines` is an error. |

`c:comment(path)` is a view on the same layer: the comment run touching the
item at the end of its before-gap. Setting it rewrites only that run.

A write is refused, and the text left as it was, when a line is not whitespace
or a comment of the format (`cannot set trivia: line 1 ... is neither white
space nor a comment`), contains a line break, would change the document's
value (what looked like trivia would become content, or end it), or has no
gap to go to. `c:set_trivia_before(path, c:trivia_before(path))` leaves the
text unchanged. Gaps lie between top-level entries and between tables (`c:trivia_before({"package"})` is what stands above `[package]`); the gap after the last table runs to the end of the file; a file with only comments is `c:trivia_inside({})`. The content of multi-line strings is never a gap; inside an inline table there are none (TOML 1.0 allows no comment there).

### Removing

`opts` is `{comment = bool, blank_before = "collapse" | "remove" | false, blank_after = same}`; unknown keys or other values are errors. Defaults: `comment = true` removes the comment run attached to the item (detached comments always stay); `blank_before`/`blank_after` `"collapse"` reduce the blank lines around the removal point to one (`A b b B b b C` becomes `A b C`, never two), `"remove"` deletes that side's blank lines, `false` leaves that side alone. A blank line the removal newly puts at the start or end of a container is dropped.

Paths are as in the other format modules: strings and 1-based integers
(an integer into a table reads the entry at that position; `move` and
`rename_key` take a member by key). a typed key
(`yaml.int(1)`, see [yaml](yaml.md#paths)) is refused: TOML keys are strings. Errors are
worded as in the other modules (`nothing at package.nope`, `index 3 is out
of range for the 2 items at l`, `package.name: expected a table, found a
scalar`).

TOML has no key comments, so there is no `key_comment`. A table that exists
only as dotted keys or only as the parent of deeper sections has no node for
comments or `restyle`; those calls raise an explanation.

```lua
local c = toml.edit('# build\n[package]\nname = "x"  # the name\n')
c:set({"package", "version"}, "1.0")
 :insert({"package"}, "edition", "2024")
 :set_comment({"package", "version"}, "semver")
print(c:to_string())
```
