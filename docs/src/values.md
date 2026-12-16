# Values — what `c:get` returns

`c:get(path)` of every `edit` cursor (`json.edit`, `toml.edit`, `yaml.edit`,
`hcl.edit`, and their views) returns **a value**: an immutable userdata that
wraps what the document holds at that place, whatever it is. It is `nil` only
when nothing is there. `get` never fails because a value has no Luau form (an
integer beyond 2^53, a TOML date, ...); asking the value for a Luau value is
the separate, explicit step `parse` (or `as_*`), and that is where an
unrepresentable value raises.

```lua
local c = toml.edit("n = 1\nd = 2024-01-02\nxs = [1, 2]\n")
local d = c:get({"d"})
typeof(d)       -- "toml.date"
d:kind()        -- "date"
d:parse()       -- "2024-01-02"   (what toml.parse gives for it)
d.year          -- 2024
c:set({"copy"}, d)    -- copies as a date, not as a string

c:parse({"n"})        -- 1: shorthand for c:get({"n"}):parse(); nil if absent
```

`c:parse(path)` (on a view: `v:parse()` for its own place, or `v:parse(path)`)
is the plain read: exactly `c:get(path):parse()`, with the same errors and
hints. `toml.parse(text)` and `toml.edit(text):get({}):parse()` give equal
values, in every format, because they share one conversion.

A value carries the options of the cursor that read it (`big_numbers`,
`merge_keys`, `duplicate_keys`, `tags`), so `v:parse()` equals `c:parse(path)`.
`big_numbers` only matters to `parse`.

**`get` never raises because a value is unrepresentable, but still raises for
a bad place.** A number beyond 2^53 (or beyond 64 bits, or a float beyond a
double) is a normal `int` or `float` value that keeps its exact digits:
`is_int()` is true, `as_int()` is `nil`, `tostring(v)` is the digits, and
`set`/`insert` write them back unchanged (into a format that can hold them:
TOML cannot hold an integer beyond 64 bits and refuses it). Only `parse`
(`<fmt>.parse`, `c:parse`, `v:parse()`, `parse_as_int()`) applies `big_numbers`.
What `get` leaves as `unsupported` is a value no kind covers (an HCL
expression, a key that occurs twice inside a YAML value). A path that is wrong (an
alias or an ambiguous key on the way, a bad path, no document) raises from
`get` as before.

## Kinds

`v:kind()` is one string in every format, so generic code needs no format
knowledge. Each kind has its own `typeof`, **per format**: a value read by a
`yaml` cursor is a `yaml.int`, one read by `json` a `json.int`, and so on
(`<fmt>` below is `json`, `yaml`, `toml` or `hcl`; children inherit the format
of the container they were read from). The format only names the type: core
kinds are writable into any format, and `==` compares kind and payload and
**ignores the origin** (`yaml.int(1) == json.int(1)`), while a `toml.date`
never equals a core kind.

| `kind()` | `typeof` | Holds |
| --- | --- | --- |
| `null` | `<fmt>.null` | null (json, yaml, hcl) |
| `bool` | `<fmt>.bool` | `true` / `false` |
| `int` | `<fmt>.int` | an integer, **including one beyond 2^53** |
| `float` | `<fmt>.float` | a float, including `nan`/`inf` and a number beyond a double |
| `string` | `<fmt>.string` | a string |
| `seq` | `<fmt>.seq` | an array / sequence |
| `map` | `<fmt>.map` | a table / mapping / object |
| `date`, `time`, `datetime` | `toml.date`, `toml.time`, `toml.datetime` | a TOML date, time, date-time |
| `tagged` | `yaml.tagged` | a YAML value with a tag (`!Ref x`, `!!set`): `v:tag()` is `"!Ref"`, `v:value()` the value it marks. `parse` follows the cursor's `tags` option (error, or the value without the tag); a constructed one drops the tag |
| `binary` | `yaml.binary` | `!!binary`: `v:bytes()` is the bytes, `parse` their base64 text |
| `unsupported` | `<fmt>.unsupported` | something no kind covers yet: an HCL expression, a key that occurs twice inside a YAML value; `parse` raises exactly what reading it raised before |

A YAML mapping with a key that is not a string (`200: ok`, a sequence as a
key) is a `map` (`yaml.map`) whose `keys()` and iteration give typed key
values (`yaml.int(200)`); `get` takes a string or a typed value. `parse` turns
the keys into text and raises when two keys collide that way
(`duplicate_keys` settles it). Tags, binaries and such maps are YAML-only:
another format refuses them naming the path (`json serialize error at `v`: a
yaml.tagged cannot be written to json`); use `parse()` for the lossy plain
form. HCL expressions that need evaluation are the kinds `traversal`, `call`,
`template`, `conditional`, `unop`, `binop`, `paren`, `tuple`, `object` and
`for` (`typeof hcl.<kind>`, `is_expr()` is true), see
[hcl](modules/hcl.md#typed-expressions). JSON's number needs no kind of its
own: `json.number("1.10")` is an `int` or `float` value that also keeps its
exact spelling (`tostring(v)` is the spelling, `==` ignores it, other formats
write the number).

## Methods on every value

None of them needs to know the format: a method that does not apply gives
`false` or `nil`.

| Method | Result |
| --- | --- |
| `v:kind()` | the kind, as above |
| `v:is_null()`, `is_bool()`, `is_int()`, `is_float()`, `is_number()`, `is_string()`, `is_seq()`, `is_map()`, `is_date()`, `is_time()`, `is_datetime()`, `is_tagged()`, `is_binary()`, `is_expr()` | whether the value is of that kind (`is_number` is int or float) |
| `v:parse()` | the best-effort **plain Luau value**: what `<fmt>.parse` gives for it (a TOML date is its canonical text, null is the `null` sentinel, a sequence carries the array marker). Raises for a number beyond 2^53 unless the cursor has `big_numbers = "string"` (then its spelling) |
| `v:parse_as_<kind>()` | `parse()` when the value is of that kind, else `nil` (one per `is_*` test) |
| `v:as_bool()`, `as_int()`, `as_float()`, `as_number()`, `as_string()`, `as_seq()`, `as_map()` | **strict**: the Luau value only when it is exactly representable, else `nil` |
| `v:len()`, `v:get(key_or_index)`, `v:keys()` | containers: the number of items; the child value (`nil` if absent; an index is 1-based, a key a string); the keys (the indices for a sequence). `nil` for other values |
| `for k, child in v do` | containers: keys (or 1-based indices) and child values, in document order; an error for other values |

`as_*` goes by **kind**, not by value: `1.0` is a float, so `as_int()` is
`nil`; an integer beyond 2^53 is an `int` (`is_int()` is true) whose `as_int()`
is `nil`. A container converts deeply and is `nil` as soon as one descendant
is not exact (a date, a number beyond 2^53, a key that is not a string). A
double is fuzzy on purpose: any float kind is fine unless it overflows to
infinity.

`tostring(v)` is the canonical text `parse` gives (a container says what it
is). `==` compares kind and value (`1` is not `1.0`, a map is equal to another
map with the same entries in any order). Nothing converts implicitly: no `..`,
no arithmetic.

## Writing a value back

`c:set`, `c:insert`, `to_string` and the builders accept a value **at any
depth**, including one read with `get`, so `c:set(q, c:get(p))` copies
losslessly: a TOML date copies as a date. Core kinds (`null`, `bool`, `int`,
`float`, `string`, `seq`, `map`) are accepted by every format like plain
values. A format-specific kind raises in another format, naming the path:
``yaml serialize error at `a[1]`: a toml.date cannot be written to yaml``.
Nothing converts it silently; use `v:parse()` or `tostring(v)` for the string.

`where` comparisons of a path (`{where = {when = "2024-01-02"}}`) compare
against the plain (`parse`) form; give a typed value
(`{where = {when = toml.date("2024-01-02")}}`) to compare typed to typed.
