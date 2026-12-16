# `hcl` — HCL

Parse, write, edit and author HCL (the native syntax of Terraform, Packer, ...).

| Function | Effect |
| --- | --- |
| `hcl.parse(text, opts?)` | Decode a document to Luau values. |
| `hcl.to_string(data, opts?)` | Write one value as an HCL *expression*. |
| `hcl.to_body_string(data, opts?)` | Write a table as an HCL *body* (a list of attributes), e.g. a `.tfvars` file. |
| `hcl.edit(text, opts?)` | A lossless cursor: change a document, keep comments and layout. |
| `hcl.builder()`, `hcl.block(type)` | Author attributes and blocks. |
| `hcl.traversal`, `hcl.call`, `hcl.template`, `hcl.conditional`, `hcl.unop`, `hcl.binop`, `hcl.paren`, `hcl.tuple`, `hcl.object`, `hcl.for_tuple`, `hcl.for_object` | [Typed expressions](#typed-expressions): an expression that needs evaluation, built from parts. |
| `hcl.parse_expr(text)` | Read one expression as the equivalent typed value. |

## Example

```lua
local v = hcl.parse(fs.read("main.tf"))

local c = hcl.edit(fs.read("main.tf"))
c:set({"region"}, "eu-west-1")
fs.write("main.tf", c:to_string())
```

## `hcl.parse`

```lua
local v = hcl.parse([[
region = "eu"
tags   = { a = 1 }
resource "aws_instance" "web" { ami = "x" }
]])
v.region                         -- "eu"
v.resource.aws_instance.web.ami  -- "x"
```

`hcl.parse` follows HCL's JSON syntax (HashiCorp's `hcl/json/spec.md`, the
`.tf.json` form), so every document that HCL itself can decode has a Luau form:

- An attribute is `name -> value`. A block is `type -> { label -> ... -> body }`, one
  level per label; several blocks with the same type and labels become an array. This
  is a convention, not the document: a block reads like an attribute holding an
  object, and the order of items is lost. `hcl.edit` reads blocks as places
  (`c:items`, `c:select`), not values.
- Every string is a **template**, as in the JSON syntax. An expression that needs
  evaluation is the template `"${...}"` holding its source (`var.x` is `"${var.x}"`,
  `f(a) + 1` is `"${f(a) + 1}"`); a quoted string with sequences is its text with the
  sequences as written (`"pre-${var.x}"`, escapes decoded); a literal `${` or `%{` in
  a string stays escaped (`"$${x}"` reads as `$${x}`), so a literal never reads as an
  expression: `a = "var.x"` is the string `var.x`. `var.x` and `"${var.x}"` read the
  same, as the spec makes them mean the same.
- A number a Luau number cannot hold exactly (an integer beyond 2^53, `1e999`) is the
  one-interpolation template `"${9007199254740993}"`, which the spec evaluates to the
  number.
- What the JSON syntax has no form for is an error: an attribute and a block with the
  same name, a block type used with different numbers of labels, and an attribute
  defined twice (unless `duplicate_keys` picks one).

Arrays carry the `table.array` marker, `null` is the `null` sentinel, whole numbers
are Luau numbers.

| Option | Meaning |
| --- | --- |
| `max_depth` | integer >= 1: nesting limit (default 128). |
| `duplicate_keys` | `"error"` (default), `"first"` or `"last"`: a repeated attribute or object key. |

Unknown options are errors. Errors read `hcl.parse: <message> at line L, column C`.

### Value mapping, and what is lost

- Comments, quoting, layout and key order are not kept (`hcl.edit` keeps them).
- An integer beyond 2^53 is a template string (see above); there is no `big_numbers`.
- `to_string` writes keys sorted. NaN and infinities are an error.
- `to_string` writes a string as a string: `"${var.x}"` read by `parse` is written
  back as the quoted template `"${var.x}"`, which HCL evaluates the same. Use
  `hcl.edit` (`c:get_raw`, `c:set_raw`) or a typed expression to keep an
  expression.

## `hcl.to_string` and `hcl.to_body_string`

```lua
hcl.to_string({ a = 1, b = { 2, 3 } })      -- an object expression
hcl.to_body_string({ name = "x", n = 2 })   -- 'n = 2\nname = "x"\n'
```

`to_string` writes a value (scalar, list, object). It cannot write blocks.
`to_body_string` takes only a table and writes one `name = value` per entry; the
names must be identifiers (nested object keys are quoted when needed).

| Option | Meaning |
| --- | --- |
| `indent` | integer 0..16: spaces per level (default 2). |
| `newline` | `"lf"` (default) or `"crlf"`. |
| `align_equals` | boolean (default `false`): `true` lines up the `=` of consecutive attributes (bodies). |
| `pretty` | Accepted and a no-op: HCL has no compact form. |

## `hcl.edit`

```lua
local c = hcl.edit(text)
c:set({{"resource", "aws_instance", "web"}, "ami"}, "ami-2")
 :set_comment({"region"}, "where it runs")
 :insert({}, "debug", true)
print(c:to_string())
```

A path is a table of steps. `{}` is the document.

- A **string** names an attribute or an object key, never a block: `{"region"}`,
  `{"tags", "Name"}`. A dotted string is not parsed. A string that names blocks raises
  and shows the block step to write instead.
- A **1-based integer** is a position: `{"xs", 1}` is the first element of a list; in a
  body it is an item (attribute or block) by its place, the fallback for what has no
  name of its own.
- A **block step** is a table of strings: the block type, then **all** its labels.
  `{{"resource", "aws_instance", "web"}, "ami"}` is the `ami` of that resource,
  `{{"locals"}, "region"}` an attribute of an unlabeled block. The number of strings is
  the number of labels, so a step never matches a block with more labels.
  `hcl.any` in place of a label matches any one label:
  `{"resource", "aws_instance", hcl.any}`.

  Options narrow what a block step matches, all of them together:

  | Option | Matches blocks |
  | --- | --- |
  | `where = {alias = "eu"}` | whose attributes exist and equal these values |
  | `where_not = {alias = "eu"}` | whose attributes are absent or differ |
  | `has = {"alias"}` | that have these attributes, whatever their value |
  | `has_not = {"alias"}` | that have none of them |
  | `nth = k` | the k-th (1-based, source order) of what the rest of the step matches |

  A `where` value is a plain Luau value, compared with a literal attribute, or an
  a typed expression, compared with the attribute's expression token by token (white
  space and comments aside): `{"moved", where = {from = hcl.traversal("aws_instance"):attr("a")}}`.
  A plain value never equals an expression, nor an expression a plain value.
  `{{"provider", "aws", has_not = {"alias"}}, "region"}` is the default provider's
  region.

Every method that addresses one place needs each block step to match exactly one
block. Several matches raise and say how to pick one (`provider "aws" matches 2 blocks
in the document; pick one with nth = 1..2, or narrow it with where, where_not, has or
has_not`); no match reads as absent (`get` is `nil`, `has` is `false`) and makes edits
raise. A step that left out a label, while blocks of that type have more labels
starting with the ones given, is a mistake rather than absence: reads raise too and
list those blocks (`has` stays `false`). `c:select(path)` lists every match instead.

Writers (`set`, `set_raw`, `insert`, `insert_raw`, `insert_item`) create a missing
block on the way when its block step names it exactly (type and labels, no `hcl.any`,
no filters, `nth` at most 1) and its parent is a block that exists:
`c:set({{"resource", "aws_instance", "web"}, {"timeouts"}, "create"}, "5m")` adds
`timeouts {}` at the end of the resource when it is missing. A top-level block is never
created that way, so a typo in a type or label raises instead of adding a resource; add
one with `c:insert_item`.

The text must parse, as in the other formats: a syntax error anywhere (the
structure, an expression, a string or template) raises `hcl.edit: ... at line L,
column C`. An expression that needs evaluation (`var.x`) is valid syntax and opens;
`c:parse` of it is the `"${...}"` string; `c:get_raw` returns its text. A refused edit raises `hcl.edit: ...` and changes nothing.
Editing never evaluates: it reads and writes text.

Opts of `edit`: `max_depth` (integer >= 1, default 128), `duplicate_keys`
(`"error"` (default), `"first"` or `"last"`), as for `parse`; they only affect
reads. With `"first"` or
`"last"`, `c:get`, `c:parse` and `c:has` read the first or last of a repeated attribute or
object key; a position (`{3}`) still addresses one entry. The default refuses
with `key "a" occurs more than once at the root (entry 1 on line 1 and entry 2 on line 2);
address one by its position`. Edits never guess: `set`, `comment` and the rest of a repeated
key are errors whatever the option, so address one entry by its position. Any
other `duplicate_keys` value is an error listing `error`, `first` and `last`.

| Method | Effect |
| --- | --- |
| `c:to_string()` | The text (the original bytes if untouched). |
| `c:get(path)` | The [value](../values.md) at `path` (a userdata: `typeof`, `kind()`, `is_*`, `as_*`, `parse()`, and `len`/`get`/`keys`/iteration for containers), `nil` when absent. It never raises because a value is unrepresentable, but still raises for a bad place: a number beyond 2^53 is an `hcl.int` that keeps its digits, an expression that needs evaluation is a [typed expression](#typed-expressions) (`hcl.traversal`, `hcl.call`, ...), and a list or object holding one is an `hcl.tuple` / `hcl.object`; its `parse()` is the `"${...}"` string `hcl.parse` gives, and so is `c:parse(path)`. It carries the cursor's read options. Accepted by `c:set`/`c:insert`/`to_string` at any depth. |
| `c:parse(path)` | The value of the attribute at `path`, or of a value inside one, as a plain Luau value, `nil` when absent: `c:get(path):parse()`. An expression that needs evaluation is the `"${...}"` string `hcl.parse` gives; a number a Luau number cannot hold exactly raises and names `c:get_raw`. The document and a block are not values: `get` and `parse` of one raise. Read the whole document with `hcl.parse`; list a body with `c:items` and `c:select`. On a view the path is optional. |
| `c:get_raw(path)` | The source text at `path`, exactly as written, or `nil` when absent: an attribute's or object entry's value (what `set_raw` takes), an element, a whole block, the whole body for `{}`. |
| | A path that runs into a value that is not a list or an object (a call such as `merge(var.tags, {...})`, a reference, a string) names nothing inside it: `get`, `get_raw` and `at` raise and say what the value is, rather than reading as absent. |
| `c:select(path)` | Views of every place the path names, in source order: a block step may match several blocks (`c:select({{"resource", "aws_instance", hcl.any}})`, `c:select({{"ingress"}})`), places that do not exist are left out, and no match is `{}`. Views of repeated blocks are positions: to remove them while iterating, go from the last. |
| `c:has(path)` | Whether `path` names a place: the same test as `c:at(path)`. Then `c:get_raw(path)` returns its text, except for a key that occurs more than once (it is there, but ambiguous); `c:get(path)` returns its value when it is an attribute value (the document and blocks are places, not values). A block step that matches no block is `false`; one that matches several is `true` (it is there, ambiguously). |
| `c:set(path, data)` | Replace the value, or add a missing last key. `data` is Luau data or a typed expression, at any depth (`{k = hcl.traversal("var"):attr("q")}` works). A Luau string is a literal, so its `${` is written escaped (`"$${var.x}"`); write a reference or template with `hcl.traversal("var"):attr("x")` or `hcl.template(hcl.traversal("var"):attr("x"), "-y")`. `nil` is an error: remove with `c:remove`, write `null` with the `null` sentinel. |
| `c:set_raw(path, text)` | Same with an expression written in HCL: `var.x`, `f(1)`. |
| `c:insert(path, key_or_index, data, [at])` | Add attribute/object entry `key` at position `at` (1-based, default append). `key` may be an integer to insert a list element (`nil`: append). `data` as for `set`. |
| `c:insert_raw(path, key_or_index, text, [at])` | Same with expression text. |
| `c:insert_item(path, item, [at])` | Insert a block or attribute given as HCL text, or as a builder. |
| `c:remove(path, [opts])` | Remove the item with its comma/separator, its attached comments and the surplus blank lines; see below. |
| `c:rename_key(path, new)` | Rename an attribute or object key (`new` a string), or a block: `new` is then a list of its new type and labels (`{"resource", "aws_sg", "t"}`; `{"data"}` drops the labels), and a string is an error, so a label is never renamed by accident. The block's body, comments and layout stay. |
| `c:move(path, to)` | Move to position `to` (1-based) among its siblings. |
| `c:sort(parent, [order])` | `"asc"` (default), `"desc"` or `function(a_key, b_key) return a < b end`. |
| `c:comment(path)`, `c:set_comment(path, text)`, `c:remove_comment(path)` | The comment lines above an item. The text is without the marker and one space after it (for `/* */` also one before `*/`); other spaces are kept, so writing back what you read changes no byte. |
| `c:trailing_comment(path)`, `c:set_trailing_comment(path, text)`, `c:remove_trailing_comment(path)` | The comment at the end of its line. |
| `c:key_comment(path)`, `c:set_key_comment(path, text)`, `c:remove_key_comment(path)` | The comment after a block's `{`. |
| `c:layout(opts?)` | `indent` (integer 0..16), `newline` (`"lf"` or `"crlf"`), `align_equals` (boolean) for the text written later, each as for `to_string`. Default: copied from the document. |

The writing methods return the cursor; `to_string`, `get`, `has`, the
comment and trivia readers and `items` return their result. Keys that match several entries are an error: address one by position.
Comments are three methods per slot, so the second argument is never a mode: `c:comment(path)` reads (the text, `""` for a bare `#`, or `nil` when there is none or nothing is at `path`), `c:set_comment(path, text)` writes (`""` writes a bare `#`; a missing or `nil` text is an error, it never removes) and `c:remove_comment(path)` removes (removing what is not there succeeds). The same three exist for `trailing_comment` and `key_comment`. A read takes exactly one argument. Replacing a comment keeps its marker (`#`, `//`, `/* */`; with mixed lines the first one decides, and text containing `*/` is refused inside `/* */`); a new comment is written with `#` and another form is written with the trivia methods.

**Reading and whitespace of a replaced comment.** A read strips the marker (`#`, `//`, or `/* */`) and at most one ASCII space after it (and, for `/* */`, one before `*/`); other whitespace stays part of the text, so `#   x` reads as `"  x"` and writing back what you read changes no byte. A write that replaces a comment keeps its white space: the run between the content (or the opener or indicator) and the marker of a trailing or key comment verbatim (spaces or tabs), and the spacing after the marker as the readers strip it, so `c:set_comment(path, c:comment(path))` (and the trailing and key forms) leave the text byte-identical, `#foo` replaced by `bar` becomes `#bar` and `# foo` becomes `# bar`. A leading comment's new lines take the spacing of the first replaced line that has text (and the item's indent). A replaced comment that is empty (a bare marker, or only white space after it) is no evidence about the spacing after the marker, so the default applies (`# bar`, `// bar`, `/* bar */`) while the padding before the marker is still kept: `a = 1  #` set to `comment` becomes `a = 1  # comment`. An empty new text writes only the marker. A new comment is `# text` after a single space. Adding a comment after removing one cannot restore the padding (nothing is left to retain).

In a path a typed key (`yaml.int(1)`) is
refused: HCL keys are strings. Errors are worded as in the other format modules
(`nothing at a.x`, `index 3 is out of range for the 2 items at xs`).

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
  path (`hcl.edit: nothing at servers[2]`); it never follows the node and
  never reads as missing. Every error of a view names the absolute path.
- `items(path)` of a scalar (or a missing path) is an error. A child is
  addressed by its key, or by its
  position when the key occurs more than once or cannot be spelled.
- `c:to_string()` exists on the root cursor only: on a view it raises
  (`to_string is only available on the root cursor; a view addresses a place
  in the text, not a text of its own`). `tostring(view)` says where the view is.
- `c:layout(opts)` is a property of the shared text: it changes the layout for
  the root and for every view.
- `c:layout` acts on the whole text whichever cursor it is called on.
- A function you pass to an edit (the comparator of `c:sort`) must not use the
  cursor or any view of the same text: that raises `the text is being edited`.

- `view:path()` is where the view stands, as an absolute path table
  (`{}` for the root): `c:at(view:path())` reaches the same place again.
  `view:key()` is what the place is called in its parent: the key of an
  entry (a typed key as its value), the 1-based position of an element,
  `nil` for the root. An entry whose key occurs more than once is addressed
  by position, so its `key()` is that position.
- `view:path()` is a whole path: for a top-level block it is the path with one block
  step, `{{"resource", "aws_instance", "web"}}`, with `nth = k` in the step when other
  blocks have the same type and labels. Pass it as it is (`c:at(v:path())`), or add
  steps to a copy; to work below a view, call the view (`v:set({{"timeouts"},
  "create"}, "5m")`). A stored path of a block that later gets a twin raises as
  ambiguous rather than reaching the wrong one. The `nth` of `view:path()` counts
  among all blocks of that type and labels; an `nth` you write in a step with
  filters counts among the blocks the filters keep.
- `v:rename_key({}, {...})` on a view of a block moves the view with the block, so
  `v:rename_key({}, {"resource", "a", "z"}):set({"n"}, 2)` chains. Renaming onto
  the type and labels of an existing block gives two blocks that read alike (HCL
  allows that for some block types; Terraform rejects it for resources), so check
  with `c:has` first when it matters.
- On a view of a block, `view:key()` is the block type and `view:labels()`
  its labels (`{"aws_instance", "web"}`, `{}` for none); `labels()` is `nil`
  for anything that is not a block. So `c:items(path)` over a body lists its
  attributes and blocks in source order, and `labels()` tells them apart. An attribute's `key()` is its name, also
  where its path is a position.
- The children of a body (the document, or a block) are its attributes and blocks, each item in source order; `view:path()` gives each its step (a name, a block step). An attribute whose name occurs twice is given by its position in the body, the escape hatch of the path rules. The children of an object value are its entries by key, of a tuple its elements by position.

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
text unchanged. Gaps lie between the items of a body and are lines of `#`, `//` or `/* */` comments (a `/* */` comment spanning several lines is several lines of the list). A block's own body is `c:trivia_inside({"block", "label"})` while it has no items. There is no gap inside one-line blocks, heredocs, strings or expressions.

### Removing

`opts` is `{comment = bool, blank_before = "collapse" | "remove" | false, blank_after = same}`; unknown keys or other values are errors. Defaults: `comment = true` removes the comment run attached to the item (detached comments always stay); `blank_before`/`blank_after` `"collapse"` reduce the blank lines around the removal point to one (`A b b B b b C` becomes `A b C`, never two), `"remove"` deletes that side's blank lines, `false` leaves that side alone. A blank line the removal newly puts at the start or end of a container is dropped.

## `hcl.builder`

```lua
local text = hcl.builder()
  :with_attribute("region", "eu")
  :with_block(hcl.block("resource"):with_label("aws_instance"):with_label("web")
      :with_comment("the web host")
      :with_attribute("ami", "x")
      :with_attribute("subnet", hcl.traversal("aws_subnet"):attr("a"):attr("id"))
      :with_block(hcl.block("tags"):with_attribute("Name", "web")))
  :to_string()
```

`with_*` methods mutate the builder and return it. `with_attribute(name, value)`
takes Luau data or typed expressions, at any depth; `with_comment(text)` comments
the last item written (lines are written as `# ...`); `with_block` takes a snapshot
of the block. `:to_string(opts?)` takes the layout options above. A block builder
can be given to `c:insert_item`.

## Typed expressions

Nobody writes expression text to say a value. An expression that needs
evaluation is built from parts; each constructor validates (identifier
grammar, operator names, arity) and returns a [value](../values.md) with its
own `typeof` and `kind()`; `is_expr()` is true for all of them.

| Constructor | Writes | Methods that change it |
|---|---|---|
| `hcl.traversal(root)` (a variable name, or any expression) | `var.q[1].r[*]` | `:attr(name)`, `:index(x)`, `:legacy_index(n)`, `:splat()` (`[*]`), `:attr_splat()` (`.*`) |
| `hcl.call(name, args...)` | `f(a, b...)` | `:arg(x)`, `:expand()` |
| `hcl.template(parts...)` (a string is text, anything else `${...}`) | `"a-${x}"` | `:text`, `:interp`, `:if_(c)`, `:else_()`, `:endif()`, `:for_(v, coll, key?)`, `:endfor()`, `:trim_left()`, `:trim_right()`, `:heredoc(marker?, indent?)`, `:quoted()` |
| `hcl.conditional(c, a, b)` | `c ? a : b` | |
| `hcl.unop(op, x)`, `hcl.binop(a, op, b)` | `!x`, `a + b` | |
| `hcl.paren(x)` | `(x)` | |
| `hcl.tuple{...}` | `[a, b]` | `:push(x)` |
| `hcl.object{{key, value}, ...}` (a key is a string, or an expression: `(k) = v`) | `{a = 1}` | `:set(key, value)` |
| `hcl.for_tuple{value_var, collection, value, key_var?, condition?}` | `[for v in c : v]` | `:when(c)` |
| `hcl.for_object{value_var, collection, key, value, key_var?, condition?, group?}` | `{for v in c : k => v}` | `:when(c)`, `:group()` |

A traversal is a base followed by a list of steps, as in hcl-rs: a splat is a
step of a traversal (`hcl.traversal("a"):splat():attr("b")` is `a[*].b`), not a
kind of its own, so its `typeof` stays `hcl.traversal` however it is built.

Operands are plain Luau values (a string is a *literal*: its `${` is escaped),
other builders, and values read by `get`. They are **copied when taken**, and
**writing copies the expression into the document**; later changes to a
builder never reach what was written. The methods **change the value in place
and return the same object**. The printer puts parentheses where the tree
needs them (`(a + b) * c`). A template is checked when written (balanced
directives, a heredoc whose text ends with a line break). A heredoc template is
written as one, also nested in a list or object.

`hcl.parse_expr(text)` parses one expression and returns what `get` would:
a literal is a plain core value (`hcl.int`, `hcl.string`, `hcl.seq`, ...),
anything else a typed expression; invalid text raises with line and column.

Accessors (`nil` on a value they do not apply to): `root()`, `steps()`
(tables `{kind = "attr" | "index" | "legacy_index" | "splat" | "attr_splat", ...}`),
`name()`, `args()`, `expands()`, `parts()`, `heredoc_marker()`, `condition()`,
`if_true()`, `if_false()`, `op()`, `operand()`, `lhs()`, `rhs()`, `inner()`,
`elements()`, `entries()`, `key_var()`, `value_var()`, `collection()`,
`result_key()`, `result_value()`, `grouped()`. `tostring(e)` is the HCL text,
`==` compares the trees, and `e:parse()` is the `"${...}"` string of HCL's JSON
syntax. Other formats refuse an expression naming the path (`a hcl.call cannot
be written to json`), and `hcl` refuses their typed values.

`c:get(path)` then `c:set(q, value)` writes the expression back in the
printer's spacing (comments and spacing inside an expression are not kept;
`c:get_raw` and `c:set_raw` keep the text).
