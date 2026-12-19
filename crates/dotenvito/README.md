# dotenvito

A dotenv parser, lossless editor and opt-in variable resolver. It is part of the same parser suite as `tomlito`/`jsonito`/`yamlito`/`hclito`, used by [`ito`](https://github.com/denfren/ito), but deliberately does not share their `rowan`/`itocore` machinery: dotenv is line-based and has no single specification.

> **Scope:** Feature scope is mainly driven by ITO's needs. There are known gaps: the crate is intended to be good enough for ITO's use case, not complete coverage of every dotenv tool or preset. Improvements and fixes for gaps are accepted unless they stand contrary to what ITO needs.

> **Development:** Development is driven by LLMs. Tests are the major driver keeping the format parsers and features working, so changes should be test-driven.

This README is the crate's complete documentation: API, dialect, decisions and development guidance.

## Quick example

```rust
use dotenvito::{Binding, Dialect, NewValue, Resolved, Resolver, Scope, parse};

let mut doc = parse(
    "# db\nHOST=db   # primary\nURL=\"pg://${HOST}:${PORT:-5432}\"\nEMPTY=\n",
    &Dialect::strict(),
)?;

// Absent, bare and empty are different things.
assert!(doc.get("NOPE")?.is_none());
assert_eq!(doc.get("EMPTY")?.unwrap().literal()?, Some(""));

// References are never silently text.
assert!(doc.get("URL")?.unwrap().literal().is_err());
let all = doc.resolve(&Resolver::new(Scope::Any))?;
assert_eq!(all.get("URL"), Some(&Resolved::Set("pg://db:5432".into())));

// Edits keep everything else.
doc.set("HOST", NewValue::Literal("db2 (new)"))?;
assert!(doc.to_string().contains("HOST='db2 (new)'   # primary"));
```

## Layers and API

1. **`parse(text, &Dialect) -> Document`** — a lossless line tree. `Display` writes the input back byte for byte (comments, quoting, `export`, spacing, `\n`/`\r\n`, missing final newline, BOM). Entries carry a stable `EntryId`; edits rebuild the line text and re-parse it, checking the result reads back as intended (`Internal` crate bug, `InvalidRaw` bad `NewValue::Raw`). `parse_recover(text, &Dialect) -> (Document, Vec<ParseError>)` never stops at the first error: failed lines stay verbatim in the document (so `Display` is still lossless), valid entries remain readable, and the first error equals the one `parse` returns.
2. **Reading** — `get` (errors on a repeated key), `get_first`/`get_last`/`get_all`, `entries` (positional), `Entry::{binding, literal, expand, comment, quote_style}`. Absent (`None`), bare (`Binding::Bare`) and empty (`Binding::Assigned`) remain distinct.
3. **Resolving** — `Document::resolve(&Resolver)` with `Scope::{Earlier, Any}` (memoised, cycle detection, depth limit 512), `Duplicates::{Error, First, Last}`, and an explicit opt-in `Env` with required `Precedence::{File, Env}`. Nothing reads the process environment. Values from an `Env` or already resolved are final and never re-expanded.
4. **Editing** — `set`, `set_styled`, `set_at`, `remove`, `remove_at` with `NewValue::{Literal, Template, Raw, Bare}`. A literal is quoted for the dialect and verified to read back as exactly that text; values the dialect cannot hold are `EditError::Unrepresentable` and leave the document unchanged. `NewValue::Raw` is validated not to swallow or add comments.

## Dialect

There is **no dotenv specification**: Ruby `dotenv`, Node `dotenv`, Docker Compose, systemd `EnvironmentFile=` and the shell read the same-looking file differently. dotenvito does not pick one: the grammar is a `Dialect` struct of small field enums, one field per disagreement. `Dialect::default()` is `Dialect::strict()`.

Strict accepts roughly the intersection of the tools. Refusals carry an error hint naming the field that would accept the input (`ParseErrorKind::hint()`).

> **Preset status:** `strict` is the design. `compose`, `node`, `systemd` and `posix` are approximations written from the tools' sources and documentation; there is still no conformance corpus for them. The systemd continuation, escaping and multiline rules and the node inline-comment and double-quote escape rules follow the real tools, but other syntax differences remain. Treat presets as a starting point and check the fields you rely on.

### Input

- UTF-8 (`&str`). Leading BOM is read/written back (`Bom::Strip`) or refused (`Bom::Reject`).
- Line endings `\n` or `\r\n`, mixed freely and preserved. A bare `\r` is an error. A value spanning lines reads `\r\n` as `\n`.
- A line is blank (spaces/tabs), a comment (`#` after optional indentation) or an entry. Indentation before an entry is preserved.
- Entry forms:
  ```text
  [indent] [export WS] KEY [WS] = [WS] value [WS] [# comment]
  [indent] [export WS] KEY [WS] [# comment]              (bare)
  ```

### Grammar fields

| Field (default = strict) | Values | Meaning |
|---|---|---|
| `export` = `Allow` | `Allow`, `Reject` | `export` is a keyword only when a key follows, so a key named `export` works. Not part of the key; edits keep it. |
| `bare_keys` = `Reject` | `Reject`, `Allow` | `KEY` with no `=` is `Binding::Bare`, not an empty value. |
| `eq_spacing` = `Strict` | `Strict`, `Trim` | `Strict` refuses whitespace next to `=`; trailing whitespace after `KEY=` with nothing else is fine. |
| `inline_comment` = `AfterSpace` | `AfterSpace`, `Never`, `FirstHash` | `AfterSpace`: `a #c` ends the value at the space; `a#c` is data; `KEY=#c` is data. `FirstHash`: the first `#` ends an unquoted value anywhere (`a#c` reads as `a`, `KEY=#c` is empty). `Never`: `#` is data except on comment lines. |
| `quotes` = single + double | three flags | `'..'` and backticks are literal; `".."` takes escapes/expansion. Starting with a disabled quote char is `QuoteNotEnabled`, never data; quote chars inside unquoted values are data. |
| `escapes` = `Standard` | `Standard`, `Posix`, `None`, `Node` | Inside `".."`: Standard `\n \r \t \\ \" \$` (others error); Posix `\\ \" \$ \`` and backslash-newline (other backslashes data; also applies to unquoted values); None backslash is data. Node expands only `\n` and `\r`; other backslashes are data (and `\"` stays interior text with its backslash). |
| `multiline` = `DoubleQuoted` | `Off`, `DoubleQuoted`, `AnyQuoted` | Newline inside the value; error points at opening quote. |
| `continuation` = `Off` | `Off`, `Backslash` | systemd-style `\` + newline in unquoted values is removed entirely, joining the lines with no added separator; a trailing backslash at end of input is dropped. |
| `expansion` = `Operators` | `Off`, `Names`, `Operators` | See Expansion below. |
| `dollar_escape` = `\$` only | two flags | How to write a literal `$` (`\$`, `$$`) when expansion is on; `\$` works in double quotes regardless of `escapes`. |
| `key_chars` = `Portable` | `Portable`, `Loose` | `[A-Za-z_][A-Za-z0-9_]*`, or with `.`/`-` after the first character. |
| `bom` = `Strip` | `Strip`, `Reject` | |

After a closing quote, only whitespace and (per `inline_comment`) a comment may follow: `A="x" y` is an error, not shell concatenation. Unquoted values keep inner whitespace and drop trailing whitespace.

### Expansion

When `expansion` is not `Off`, `$` in unquoted and double-quoted values starts a reference (single/backtick quotes are always literal):

- `$NAME`, `${NAME}`; names are `[A-Za-z_][A-Za-z0-9_]*`.
- `Operators` adds POSIX parameter expansion `${NAME:-w}`, `${NAME-w}`, `${NAME:?w}`, `${NAME?w}`, `${NAME:+w}`, `${NAME+w}`; the colon form treats empty as unset. `w` is itself a template (nested references work), with `\$`, `\}` and `\\` escapes; quotes are data.
- `${NAME:=w}`/`${NAME=w}` assign to the environment and error in every dialect. Other bash extensions (`${A/x/y}`, `${A:1:2}`), `$(...)` and positional `$1` are `InvalidDollar`/`InvalidExpansion`.
- A `$` starting none of these is `InvalidDollar` (hint: single quotes, `\$`, or `Expansion::Off`). This is deliberate: `cost$5` is refused rather than being literal in one tool and an error in another (`pa$word` is the reference `$word`; quote it).

### Reading is not grammar

These are methods/policies, not dialect fields:

- Absent/bare/empty stay distinct (`Option<Entry>` × `Binding`); `KEY=` and `KEY=""` read the same and differ only by `Entry::quote_style`.
- Duplicates: tree keeps every entry; `get` errors on repeated key; `get_first`/`get_last`/`get_all`/`entries` choose; `Resolver::duplicates` decides for resolution.
- References: `Entry::literal` refuses values with references; `Entry::expand(&Env)` and `Document::resolve(&Resolver)` evaluate them in one pass; every substituted value is final text and is never scanned again (file values, env values and bare-key values).
- Environment: nothing reads the process environment; `Resolver::new` sees only the file; `with_env(&Env, Precedence)` is the only way in and `Precedence` has no default. Bare keys resolve to `Set`/`Unset` from `Env` (or `Unset` without one). `Precedence` affects what references see; an entry's own value is always what the file says.
- Scope: `Scope::Earlier` (reference sees entries above current; `PATH=${PATH}:/x` refers to env) or `Scope::Any` (any entry; cycles are `ExpandError::Cycle` with chain; nesting limit 512). `${X}` on unset name without operator is `ExpandError::Unset`, never empty string.

### Writing and edits

- `NewValue::Literal` is guaranteed to read back exactly as that text under the document's dialect: editor builds line, re-parses, compares.
- Quote choice for `Quote::Auto`: unquoted if possible, else single, else double (escaped per dialect `escapes`), else backtick. Unrepresentable values (NUL, newline without `multiline`, `"` with `escapes = None`, …) fail atomically.
- Edits preserve comments/export/indentation/LINE endings outside changed entry.

### Not modelled yet

- systemd's `;` comment lines, `export`-free key parsing and full quoting/concatenation rules after a closing quote
- Node's `:` separators, leading-digit keys and unquoted-value quote handling
- Compose handling of bare `KEY` beyond `Resolver::with_env`
- interpolation default-word quoting corner cases (`${A:-"x"}` keeps quotes as data)
- non-ASCII key characters
- a conformance corpus per preset

## Decisions and guidance

- **Explicit grammar, explicit policy:** every disagreement point between dotenv tools is a `Dialect` field; everything else (duplicates, unset variables, environment, scope) is a method argument. Do not add implicit ambient behaviour.
- **Strict by default with named escape hatches:** refusals name the dialect field or option that would accept the input; no silent guessing for `$`, quotes, spacing, bare keys or duplicates.
- **No process environment:** callers pass an explicit `Env` and `Precedence`; substituted values are final (one-pass expansion, no re-scanning).
- **Absent/bare/empty and quote-style distinctions are preserved:** edits never collapse them accidentally.
- **No `rowan`/`itocore`:** the tree is a `Vec` of lines because the format is line-based; this is intentional, not an unfinished migration.
- **Adding a dialect field requires all of:** parser branch, writer branch (what can be written under it), error `hint`, a row in the table above, and tests. Keep `Dialect::strict()` behaviour documented as the design; presets are approximations until validated.
- **Sibling relationship:** dotenvito has its own README/decisions; shared format-crate decisions in `crates/yamlito/README.md` do not govern dotenvito.

## Tests

`cargo test` (or `just dotenvito test` on the host / `just dotenvito test-container` in the container); `just dotenvito lint` runs fmt/clippy. Tests:

- `src/tests/parse.rs` — grammar, dialects, round-trip losslessness.
- `src/tests/resolve.rs` — resolution, duplicates, precedence, env, cycles, limits.
- `src/tests/edit.rs` — edits, quoting guarantees and literal round-trip across dialects.
- `src/tests/fuzz_parse.rs` — mutated fixture files across every preset; checks no panics, lossless recovery and that `parse_recover` agrees with `parse` on the first error.
- `tests/api.rs` — end-to-end public API smoke tests.

The Lua module `ito` uses `dotenvito` and has additional behaviour tests under `ito/scripting/tests/` (`dotenv.rs`) and `ito/tests/` (`dotenv_fixtures.rs`); `ito/tests/fixtures/dotenv/` holds realistic/adversarial `.env` files covering quoting, escapes, comments, multiline, `export`, whitespace, interpolation, empty/bare values, edge cases, invalid lines, CRLF/CR-only, BOM, invalid UTF-8/NUL, newline edge cases, degenerate files, many variables, app-style examples and layered `.env.*` precedence. Tests pin each file's outcome per dialect; files hold exact bytes, so copy with `cp` and never normalize.

## License

MIT, see `LICENSE`.
