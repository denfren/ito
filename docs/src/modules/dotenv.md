# dotenv

Parse and edit dotenv files (`.env`). There is no dotenv specification: tools
disagree about quotes, `export`, spaces around `=`, comments, multi-line values
and `$VAR`. So the grammar is a **dialect** you pick, and everything that is
not grammar (repeated keys, variable references, the environment) is a choice
you make explicitly. Nothing here reads the process environment.

| Function | Effect |
| --- | --- |
| `dotenv.parse(text, [opts])` | A table of key to string. A key with no `=` is `null`. |
| `dotenv.to_string(data, [opts])` | Dotenv text, keys sorted. Values are strings, numbers, booleans; `null` writes a bare key (needs a dialect that allows one). |
| `dotenv.edit(text, [opts])` | A lossless [cursor](#cursor): comments, quoting, `export`, spacing, line endings, a BOM and a missing final newline survive every edit. |

## Options

Unknown options and wrongly typed values are errors of one form, the same as
the other format modules: ``dotenv.parse: bad option `dialect` (expected `dialect`: "strict" | ..., ...)``.
The same goes for the `line` and `quote` options of the cursor's `set`,
`set_raw` and `remove`.

| Option | Values | Meaning |
| --- | --- | --- |
| `dialect` | `"strict"` (default), `"compose"`, `"node"`, `"systemd"`, `"posix"` | The grammar. `strict` is what almost every tool reads the same way; the others approximate the named tool, written from its documentation. |
| `duplicates` | `"error"` (default), `"first"`, `"last"` | What a repeated key does when one value is needed. |
| `expand` | `false` (default), `"earlier"`, `"any"` | Resolve `$VAR`, `${VAR}`, `${VAR:-w}`, `${VAR-w}`, `${VAR:?m}`, `${VAR?m}`, `${VAR:+w}`, `${VAR+w}`. `"earlier"` sees only the keys above (like a shell); `"any"` sees any key and reports a cycle. |
| `env` | table of strings | Variables from outside the file. Needs `expand` and `precedence`. |
| `precedence` | `"file"`, `"env"` | `"file"`: the file wins, `env` fills gaps. `"env"`: `env` wins what references see. Required with `env`, never guessed. |

A value with references and no `expand` is an error naming `expand`, never text
containing `${...}`. Single-quote a value (or write `\$`) to keep a `$` as data.

A refused input says where, why, and which dialects read it:

```
dotenv.parse: line 1, column 2: whitespace before `=` is not allowed (`dialect` = "compose" or "node" reads it)
```

```lua
local env = dotenv.parse(fs.read(".env"), {dialect = "compose"})
print(env.DATABASE_URL)

local full = dotenv.parse("HOST=db\nURL=pg://${HOST}:${PORT:-5432}\n", {expand = "earlier"})
print(full.URL) --> pg://db:5432
```

## Cursor

`dotenv.edit` returns a cursor. Writers return the cursor, so calls chain.

| Method | Effect |
| --- | --- |
| `c:get(key)` | The value, `null` for a bare key, `nil` when absent. A repeated key is an error unless `duplicates` is `"first"` or `"last"`. |
| `c:get_all(key)` | Every definition, in file order. |
| `c:has(key)` | Whether the key is defined. |
| `c:keys()` | The keys in file order (a repeated key repeated). |
| `c:entries()` | One table per key line: `key`, `line`, `exported`, `bare`, `value` (absent when it has references or is bare), `multiline` (the value's source spans several lines, as an unterminated quote that swallows later keys does; an `\n` escape does not count), `has_expansion`, `quote` (`"unquoted"`, `"single"`, `"double"`, `"backtick"`), `comment`. |
| `c:parse()` | The whole file as `dotenv.parse` gives it, with the cursor's options. |
| `c:set(key, value, [{line, quote}])` | Replace the value (keeping indentation, `export`, spacing and the trailing comment) or append a line. The value is written with the quoting the dialect needs and checked to read back as exactly that text; what the dialect cannot hold is an error, not a change. `quote` is `"auto"` (default), `"unquoted"`, `"single"`, `"double"`, `"backtick"`. |
| `c:set_raw(key, text, [{line}])` | Write the value's source text as is, in the dialect (quotes included). It must read back as one value. |
| `c:remove(key, [{line}])` | Remove the line. An absent key is an error. |
| `c:to_string()` | The text. `tostring(c)` too. |

The `comment` field of `c:entries()` is read-only: it trims whitespace before `#`
and all whitespace immediately after `#`, but keeps any trailing whitespace
(`A=1  #  note  ` reads as `"note  "`). There is no method for setting or
removing comments or for editing standalone comment lines; replacing a value
with `c:set` keeps an existing trailing comment, and `c:set_raw` is validated
not to swallow or add one.

A repeated key cannot be edited by name alone: the error lists its lines, and
`{line = n}` picks one.

```lua
local c = dotenv.edit("# db\nexport HOST=db   # primary\nPORT=5432\n")
c:set("HOST", "db2 (new)"):set("TIMEOUT", 30):remove("PORT")
print(c:to_string())
--> # db
--> export HOST='db2 (new)'   # primary
--> TIMEOUT=30
```

## Notes

- A NUL or other control character in a value reads back, but `set` refuses to write one.
- Text must be valid UTF-8 (the error gives the line and column); a BOM is accepted (dialects that reject it say so).
- Removing the last entry of a file with no final newline also drops the newline before it, so the file still ends without one.
- A lone `\r` (old Mac line endings) is an error; `\r\n` is kept as it is.
- `strict` rejects what tools read differently: `KEY` without `=`, spaces around
  `=`, `.` or `-` in a key, `${NAME:=w}`. Pick `compose` or `node` for those
  files; the error names which dialects read it.
