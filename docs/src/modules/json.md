# `json` — JSON

Built on the `jsonito` crate. Two ways to work with JSON text:

- `json.parse` / `json.to_string`: **lossy**, text <-> Luau values.
- `json.edit`: **lossless**, a cursor that changes the text and leaves every
  other byte (comments, key order, number spelling, layout) alone.

| Function | Effect |
| --- | --- |
| `json.parse(text, [opts])` | Parse JSON text into Luau values. |
| `json.to_string(data, [opts])` | Serialize a Luau value (compact, or pretty with `opts`). |
| `json.edit(text, [opts])` | A format-preserving editing [cursor](#jsonedit). |
| `json.number(x)` | A [number with an exact spelling](#exact-numbers), for writing (`1.0`, `1.10`, `12345678901234567890`). |

The null sentinel is the global [`null`](table.md#the-global-null); the array
marker is `table.array` (see below). Options are tables; **an unknown option
or a wrongly typed value is an error**:
``json.parse: bad option `x` (expected `max_depth`: integer >= 1, ...)``.

## Example

```lua
local pkg = json.parse(fs.read("package.json"))
print(pkg.version)

local c = json.edit(fs.read("package.json"))
c:set({"version"}, "1.2.0")
fs.write("package.json", c:to_string())
```

## Value mapping

`parse` turns objects into keyed tables, arrays into sequential tables carrying
the array marker, and `null` into `null` (a table cannot store `nil`).
`to_string` goes the other way.

Lossy by design (use `json.edit` for anything exact):

- Object keys are written **sorted**; comments, quoting and layout are lost.
- Luau numbers are doubles. An integer beyond 2^53 (which a double cannot
  hold exactly) and a number outside the range of a double (`1e999`) are an
  error, or their spelling with `big_numbers = "string"`. A fraction or
  exponent is a double as written; `1.0` is written as `1`.
- An empty Luau table is an object (`{}`); `table.array()` marks an array.
  A table is an array only if its keys are exactly `1..n`; mixed or sparse
  tables raise.
- NaN and infinity cannot be written (error naming the path). Strings must be
  valid UTF-8. Functions, userdata and cyclic tables raise.
- `//` and `/* */` comments are accepted on parse and dropped.

Serialization errors name the path: ``json serialize error at `a.b[2]`: ...``.
Parse errors carry the position: `json.parse: <problem> at line 2, column 8`.

## Exact numbers

A Luau number is a double, so it cannot say `1.0` (it writes `1`), `1.10`, `1E+2` or an integer
beyond 2^53. `json.number(x)` makes a number that keeps its digits. `x` is a Luau number (written
as a plain Luau number would be) or a **string with the number's spelling**, checked against the JSON number
grammar when it is made (`-12`, `0.50`, `1e-7`, `12345678901234567890`; no `+`, no leading zeros, no
spaces, no `NaN`): ``json.number: `1.` is not a JSON number (...)``. You never write JSON text beyond a
number.

```lua
json.to_string({a = json.number("1.0"), b = {json.number("1.10")}})
-- {"a":1.0,"b":[1.10]}

local c = json.edit("{}")
c:set({"id"}, json.number("12345678901234567890"))
 :insert({}, "ratio", json.number("0.50"))
```

The result is a [value](../values.md) like what `c:get` returns, of kind `int` when the spelling is an
integer (no fraction, no exponent) and `float` otherwise: `json.number("1.0"):is_float()` is `true`,
`json.number("1e2")` is a float, `json.number("-0")` an int.

- `json.to_string` and every `json.edit` writer (`set`, `insert`, and the cursor's views) accept it **at
  any depth** and write its spelling, not the nearest double.
- `c:get(path)` returns a number whose spelling is not the one a writer would pick (`1.0` is picked,
  `1.10`, `1e2`, `-0` are not) with it, so `c:set(q, c:get(p))` copies the digits and
  `tostring(v)` is the spelling. `v:parse()`, `as_float()` and `as_int()` give the number
  (`as_int()` is `nil` beyond 2^53, and `parse()` applies `big_numbers`), and `==` compares kind and
  value (`json.number("1.10") == 1.1`; `1` is not `1.0`).
- Another format writes the number, not the text: `toml.to_string{x = json.number("1.10")}` is
  `x = 1.1`. An integer beyond 64 bits is refused by TOML, naming the path.
- A number that no double holds (`1e999`) is accepted and written as given.

## `json.parse`

`json.parse(text, opts?) -> any`

| Option | Meaning |
| --- | --- |
| `max_depth` | integer >= 1: nesting limit (default 128). |
| `duplicate_keys` | a repeated key: `"error"` (default), `"first"`, `"last"`, or `"keep"` (every member is kept; the table then holds the last). `json.edit` reads such a document as it is. |
| `trailing_commas` | boolean (default `false`): `true` accepts a comma after the last member or element (`[1, 2,]`, `{"a": 1,}`), as the JSONC of VS Code does. Other misplaced commas (`[,]`, `[1,,]`) are still errors. |
| `documents` | boolean (default `false`): `true`: the text holds several documents (JSON Lines, concatenated JSON); returns an array of all of them. |
| `big_numbers` | `"error"` (default) or `"string"`: a number a Luau number cannot hold exactly (an integer beyond 2^53, `1e999`) raises, or is read as its spelling (a string). |

```lua
local v = json.parse('{"a":[1,2,3],"b":"x"}')
print(v.a[2])                                         -- 2
json.parse('{"a":1,"a":2}', {duplicate_keys = "last"}) -- {a = 2}
#json.parse('{"n":1}\n{"n":2}\n', {documents = true})  -- 2
```

## `json.to_string`

`json.to_string(data, opts?) -> string`

| Option | Meaning |
| --- | --- |
| `pretty` | `true`: multi-line output (default: compact, no whitespace). |
| `indent` | integer 0..16: indent width; implies `pretty` (2 when only `pretty`). |
| `newline` | `"lf"` (default) or `"crlf"`. |
| `trailing_newline` | boolean; default `true` for pretty output, `false` for compact. |
| `documents` | `true`: `data` is an array, written as JSON Lines (one compact value per line). |

```lua
json.to_string({a = 1, b = {2, 3}})                 -- '{"a":1,"b":[2,3]}'
json.to_string({a = 1}, {indent = 4})               -- "{\n    \"a\": 1\n}\n"
json.to_string({{a = 1}, 2}, {documents = true})    -- '{"a":1}\n2\n'
```

## `json.edit`

`json.edit(text, opts?) -> cursor`

| Option | Meaning |
| --- | --- |
| `max_depth` | as for `parse`. |
| `duplicate_keys` | how `c:get` and `c:parse` read a repeated key: `"error"` (default, raises), `"first"` (reads the first member), `"last"` (reads the last member) or `"keep"` (picks none: `get` through a repeated key still raises, as with `"error"` but without the hint). Edits through a repeated key always need its position, whatever the value. |
| `trailing_commas` | as for `parse`. The cursor keeps the document's style: `c:insert` at the end of a container that ends in a comma writes the new item with one too (`[1, 2,]` becomes `[1, 2, 3,]`). |
| `comments` | boolean (default `false`): `true` enables writing comments (see below). |
| `big_numbers` | as for `parse`, for `c:parse` and `v:parse()` (`c:get` never refuses a number). |

The cursor owns the text. `c:to_string()` returns it (the original bytes if
nothing was changed). It is addressed by **paths**: a table array of strings
(keys) and **1-based** integers, `{"servers", 1, "host"}`; `{}` is the root.
A dotted string is not parsed (keys may contain dots). An integer into an
object addresses the member at that position (how one of two members with
the same key is reached). a typed key
(`yaml.int(1)`, see [yaml](yaml.md#paths)) is refused: JSON keys
are strings. Edit errors are `json.edit: ` plus a message with the path
rendered as `a.b[2]` (`the root` for `{}`), worded as in the other format
modules: `nothing at a.x`, `index 5 is out of range for the 2 items at a`,
`a: expected an object, found a scalar`, `key "b" already exists at a`.

Mutating methods change the text in place and **return the cursor** (chain
them); a refused edit raises and leaves the text unchanged. A new item is laid
out like its neighbours.

```lua
local c = json.edit(fs.read("package.json"))
c:set({"version"}, "1.2.0")
 :insert({"scripts"}, "lint", "eslint .")
 :remove({"private"})
fs.write("package.json", c:to_string())
```

| Method | Effect |
| --- | --- |
| `c:to_string()` | The text. |
| `c:get(path)` | The [value](../values.md) at `path` (a userdata: `typeof`, `kind()`, `is_*`, `as_*`, `parse()`, and `len`/`get`/`keys`/iteration for containers), `nil` when absent. It never raises because a value is unrepresentable, but still raises for a bad place: an integer beyond 2^53 is a `json.int` and `1e999` a `json.float`, both keeping their digits (only `parse` applies `big_numbers`); a repeated key inside the value is `json.unsupported`. It carries the cursor's read options. Accepted by `c:set`/`c:insert`/`to_string` at any depth. |
| `c:parse(path)` | The plain Luau value at `path`, as `json.parse` reads it, or `nil` when absent: `c:get(path):parse()`. On a view the path is optional (`v:parse()` is the view's own value). |
| `c:get_raw(path)` | The JSON text of the value at `path`, exactly as written (what `set_raw` takes), or `nil` when absent. |
| `c:has(path)` | Whether `path` names a place: the same test as `c:at(path)`. Then `c:get_raw(path)` returns its text, except for a key that occurs more than once (it is there, but ambiguous); `c:get(path)` returns its value. |
| `c:set(path, data)` | Replace the value; a missing last key is added (an array index one past the end appends). `nil` is an error: remove with `c:remove`, write `null` with the `null` sentinel. |
| `c:select(path)` | Views of every place the path names, in source order; a match step may match several elements. |
| `c:set_raw(path, text)` | Same with JSON text, spliced as given. |
| `c:insert(path, key_or_index, data, [at])` | Into the object at `path` by string key (at member position `at`, default last), or into the array at `path` at the 1-based position `key_or_index` (`nil` appends). |
| `c:insert_raw(path, key_or_index, text, [at])` | Same with JSON text. |
| `c:remove(path, [opts])` | Remove the item with its comma/separator, its attached comments and the surplus blank lines; see below. |
| `c:rename_key(path, new)` | Rename a member, keeping position, value and comments. A key argument of `insert`, `insert_raw` and `rename_key` is a string; `yaml.int(1)`, `yaml.bool(true)` and `yaml.null()` are refused as in a path, since JSON keys are strings. On a view of the member (`v:rename_key({}, new)`) the view moves with the key. |
| `c:move(path, to)` | Move a member (by key or position) / element to the 1-based position `to` inside its parent. |
| `c:sort(parent, [order])` | Sort an object's members: `"asc"` (default), `"desc"`, or `function(a_key, b_key) -> boolean` ("a goes first"). |
| `c:layout(opts?)` | Layout of later writes: `indent` (integer 0..16), `newline` (`"lf"` or `"crlf"`), `trailing_newline` (boolean); each as for `to_string`. Default: sampled from the document; `nil` or `{}` goes back to that. |

Comments (JSON with comments is accepted by the parser; writing them is opt-in
with `json.edit(text, {comments = true})`, otherwise these raise
``json.edit: comments need { comments = true }``):

| Method | Effect |
| --- | --- |
| `c:comment(path)`, `c:set_comment(path, text)`, `c:remove_comment(path)` | The own-line comment above an item. |
| `c:trailing_comment(path)`, `c:set_trailing_comment(path, text)`, `c:remove_trailing_comment(path)` | The comment after an item on its line. |
| `c:key_comment(path)`, `c:set_key_comment(path, text)`, `c:remove_key_comment(path)` | The comment where the item's head ends: after the `:` of a member whose value starts on a later line, else after the opener of an object or array that is a member's value on the key's line, an array element or the root (`"a": { // c`, `[ // c`) with the line ending there. When the value starts on a later line the first one wins, so the opener's own comment is not addressable then (`"a": // k` newline `{ // o`). No slot (a set is an error: `no line end after the `:` or the opener`) when something else follows on the line (`{"a": 1}`, `{}`). The opener's line is not part of any trivia gap. |

Comments are three methods per slot, so the second argument is never a mode: `c:comment(path)` reads (the text, `""` for a bare `//`, or `nil` when there is none or nothing is at `path`), `c:set_comment(path, text)` writes (`""` writes a bare `//`; a missing or `nil` text is an error, it never removes) and `c:remove_comment(path)` removes (removing what is not there succeeds). The same three exist for `trailing_comment` and `key_comment`. A read takes exactly one argument. Replacing a comment keeps its marker (`//` or `/* */`; with several comments the first one decides, and text containing `*/` is refused inside `/* */`); a new comment is written with `//` and another form is written with the trivia methods. Reading works without `comments = true`.

**Reading and whitespace of a replaced comment.** A read strips the marker (`//` or `/* */`) and at most one ASCII space after it (and, for `/* */`, one before `*/`); other whitespace stays part of the text, so writing back what you read changes no byte. A write that replaces a comment keeps its white space: the run between the content (or the opener or indicator) and the marker of a trailing or key comment verbatim (spaces or tabs), and the spacing after the marker as the readers strip it, so `c:set_comment(path, c:comment(path))` (and the trailing and key forms) leave the text byte-identical, `//foo` replaced by `bar` becomes `//bar` and `// foo` becomes `// bar`. A leading comment's new lines take the spacing of the first replaced line that has text (and the item's indent). A replaced comment that is empty (a bare marker, or only white space after it) is no evidence about the spacing after the marker, so the default applies (`// bar`, `/* bar */`) while the padding before the marker is still kept: `"a": 1  //` set to `comment` becomes `"a": 1  // comment`. An empty new text writes only the marker. A new comment is `// text` after a single space. Adding a comment after removing one cannot restore the padding (nothing is left to retain).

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
local c = json.edit(text)
print(c:parse({"Statement", {where = {Sid = "ReadOnly"}}, "Effect"}))
for _, svc in ipairs(c:select({"services", {has = {"ports"}}})) do print(svc:key()) end
```

`json.any` as a step is any one child, with no filter (a value, not a string, so no key
is reserved; the same value as `hcl.any` and the other modules' `any`).

A path names the places of the **whole path**: `any` and match steps go into every child
they pick, a scalar has no children, and the places that exist are what the path names.
`get({"xs", json.any, "k"})` reads the one element that has `k`. Every method that works on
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
  path (`json.edit: nothing at servers[2]`); it never follows the node and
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
- The children of an object are its members by key (by position when the key occurs more than once), of an array its elements by position.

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
| `c:trivia_comma(path)`, `c:set_trivia_comma(path, lines)` | The text between an item and its comma (`1 /* c */ , 2`; leading-comma style `1 // c` newline `, 2`). `json` only. |

`c:comment(path)` is a view on the same layer: the comment run touching the
item at the end of its before-gap. Setting it rewrites only that run.

A write is refused, and the text left as it was, when a line is not whitespace
or a comment of the format (`cannot set trivia: line 1 ... is neither white
space nor a comment`), contains a line break, would change the document's
value (what looked like trivia would become content, or end it), or has no
gap to go to. `c:set_trivia_before(path, c:trivia_before(path))` leaves the
text unchanged. In JSON the line indent is part of a line (`"  // c"`). A gap whose two sides share a line (compact JSON, `{"a":1,"b":2}`) reads as `{}` or one entry holding the text (`" "`), and takes `{}` or one line of whitespace and block comments only. Comment lines need `json.edit(text, {comments = true})`; without it only blank lines are accepted (`json.edit: comments need { comments = true }`, as for `c:set_comment`). A `//` before the root value is the root's own comment (`c:comment({})`) and also in `c:trivia_before({})`.

#### Between an item and its comma

`c:trivia_comma(path)` is the one gap that is neither before nor after an item:
the text from the item's end up to *its* comma. `[1 /* c */ , 2]` reads
`{" /* c */ "}`; in leading-comma style `1 // c` newline `  , 2` reads
`{" // c", "  "}`. The text is split at every line break and kept verbatim,
and a final line break is *not* dropped: the comma follows the last entry
directly, so `{}` is nothing in between and `{"", ""}` is a line break. A
trailing comment before the comma is inside it (and is still the item's
`c:trailing_comment`). It is `nil` for an item without a comma (the last
one: the text after it is `c:trivia_after`), the root and a missing path;
`c:set_trivia_comma` on those is an error. Writes use the same checks as
the other gaps (whitespace and comments only, without `comments = true`
whitespace only, no line break inside a line, the value unchanged). A
gap that has no line break takes `{}` or one line of whitespace and block
comments (a line comment or several lines would reflow the document); one
that spans lines takes any lines. The last line must not hold a `//`
comment, it would swallow the comma (`cannot set trivia: ... would swallow
the comma`).

### Removing

`opts` is `{comment = bool, blank_before = "collapse" | "remove" | false, blank_after = same}`; unknown keys or other values are errors. Defaults: `comment = true` removes the comment run attached to the item (detached comments always stay); `blank_before`/`blank_after` `"collapse"` reduce the blank lines around the removal point to one (`A b b B b b C` becomes `A b C`, never two), `"remove"` deletes that side's blank lines, `false` leaves that side alone. A blank line the removal newly puts at the start or end of a container is dropped.

A key that occurs twice is **ambiguous**: edits through it and `c:get` of it
raise, unless `duplicate_keys` says which member `get` reads.
