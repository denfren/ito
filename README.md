# ito

A [Luau](https://luau.org) script runner with batteries included for infrastructure and config repositories.

`ito` runs Lua/Luau scripts with modules for files, processes, HTTP, SSH, AWS, templates and structured config formats (JSON, YAML, TOML, HCL, dotenv), including lossless parsing and editing that preserves comments and formatting. `ied` is a restricted, reproducible variant for previewable file edits.

## TL;DR

- Run a script: `ito script.luau [args...]`
- Preview edits: `ied -d script.luau`; apply them: `ied -w script.luau`
- Script arguments after `<script>` are passed through verbatim as global `argv`
- `-C/--directory <path>` changes the working directory for relative paths
- Built-in help: `ito --doc` and `ito --doc <topic>`

## Install

From the Homebrew tap:

```sh
brew install denfren/tap/ito
```

This installs both `ito` and `ied`.

From crates.io (latest published release):

```sh
cargo install ito
```

From source (a local checkout):

```sh
cargo install --path ito
```

Each installs both `ito` and `ied`. Run `ito --version` / `ied --version` to check the build.

## Quickstart

Create `version.luau`:

```lua
print(toml.parse(fs.read("ito/Cargo.toml"))["package"].version)
```

Run it:

```sh
ito version.luau
```

Paths in the stdlib (`fs`, `j2`, …) resolve relative to the current working directory; `-C` moves that directory. Paths may still use `..` or absolute paths. `require` and `@alias/path` imports are confined to the script's own directory tree.

Example with script arguments:

```sh
ito -v deploy.luau --env prod
```

`--env` and `prod` arrive in the script's global `argv`. Program flags always go before the script path.

## `ito` and `ied`

### `ito` — full toolset

Use `ito` for scripts that read and write files, run local commands, talk to remote hosts or cloud APIs, use the clock/environment/randomness, or open interactive UI. Writes land immediately as the script runs.

### `ied` — reproducible editing

Use `ied` when you want a script to compute changes that can be reviewed before they touch disk. Writes are buffered and only applied with `-w/--write`:

- `-d/--diff` — show a diff of planned changes
- `-l/--list-changed` — list changed files
- `-e/--exit-code` — exit `1` when changes exist
- `-q/--quiet` — silence script `print` output

A bare run computes changes, reports, and discards them, which also makes `ied` useful as a read-only query tool. To make runs reproducible, `ied` roots `fs` at the working directory and omits everything ambient: clock/host timezone, environment, randomness, `proc`/`ssh`/`aws`/`task`, and terminal-based `io`/`ui`. See `docs/src/binaries/ied.md` for the complete list.

Exit codes: `0` success (`1` under `ied -e` when changes exist), `2` failure not attributable to the script, `3` script parse/runtime failure, `141` output pipe closed (SIGPIPE).

## Modules

The full reference lives in `docs/src/modules/` and is embedded in the binary (`ito --doc <topic>`).

- **Files and text:** `fs` (including `fs.finder()` search/grep), `path`, `string`, `table`, `fmt`, `re`, `time`, `hash`, `encoding`, `log`, `io`, `cli`
- **Structured data:** `json`, `yaml`, `toml`, `hcl`, `dotenv` for parsing, values and lossless edits; `j2` for Jinja2 templates
- **Processes and network:** `proc`, `redirect`, `ssh`, `http`
- **Cloud and operations:** `aws.config`, `aws.ec2`, `aws.s3`, `aws.autoscaling`, `aws.cloudtrail`, `aws.cloudwatch`, `aws.dynamodb`, `ansible` (Vault)
- **Concurrency and UI:** `task`, `chan`, `ui.prompt`, `ui.progress`
- **Runtime helpers:** `ito` (version guard/slug), `null`, `argv`, `args`

## Documentation and next steps

- **Book/CLI documentation:** [`docs/src/`](docs/src/SUMMARY.md) — build with `just docs`, serve with `just docs-serve`
- **Built-in help:** `ito --doc` lists topics; `ito --doc <topic>` prints one
- **Changelog:** [`CHANGELOG.md`](CHANGELOG.md) — also available via `ito --doc changelog`
- **AI/Claude skill bootstrap:** `ito --ai-skill-init | claude`
- **Developer decisions and guidance:** [`ARCHITECTURE.md`](ARCHITECTURE.md)
- **Open gaps and ideas:** [`TODO.md`](TODO.md)
- **Crate documentation:** each crate under [`crates/`](crates/) has a single `README.md` covering its API, dialect, decisions and development guidance. Shared decisions for the four format crates (`yamlito`, `jsonito`, `tomlito`, `hclito`) live in [`crates/yamlito/README.md`](crates/yamlito/README.md#shared-format-crate-decisions); the other format crates refer there.

Build/test from a checkout: `just ci` (fmt, clippy, tests), `just test` for the host suite, or `just test-container` for the container-backed full suite.

## License

MIT. Vendored third-party test fixtures keep their own licenses; see the fixture provenance sections in each crate's README.
