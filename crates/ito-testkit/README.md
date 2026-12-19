# ito-testkit

Internal test support shared by the format crates' tests. Unpublished (`publish = false`), dependency-free (`std` only), and not part of the public API.

## Contents

- `list` — reviewed expected-list helpers:
  - `read_list(path) -> BTreeSet<String>` (ignores blank lines and `#` comments);
  - `check_list` / `check_list_with(env_var, path, header, actual, describe, context)` compare the actual set with the committed file and **fail in both directions**: new entries are regressions, and listed entries that no longer apply must be removed. Setting `env_var=1` rewrites the list from current results.
  - `check_list_checked` / `check_list_checked_with(..., checked, expected_min, ...)` add a minimum-count guard: the caller reports how many cases it ran (`checked`) and the test fails if that is below `expected_min`.
  - `blessing(env_var)` checks whether rewriting is enabled.
- `files` — `files(root)` recursively lists regular files under `root` as `(slash-normalized relative id, path)` sorted by id; `tests_dir!()` expands to the calling crate's `tests/` directory.
- `fuzz` — `env_iters(var, default)` reads an iteration-count environment override; `run_mutations(rng, corpus, iters, mutate, check)` drives a deterministic mutation corpus loop, catches panics and reports failures through `Report`.
- `report` — `catch(f)` turns a panic into a `Result<T, String>` for test harnesses that must continue after a panic; `Report` accumulates counted failures by category and prints up to 400 chars of the shortest example before panicking in `finish()`.
- `rng` — deterministic `Rng` (xorshift64) and `StarRng` (xorshift*) with `next`, `below`, `chance`, `pick`, plus the `Random` trait used by generic mutation drivers. Used by mutation fuzzers/sweepers; keep seeds fixed so failures are reproducible.
- `scaling` — `assert_linear(what, runs, small, large)`: times a small and a 4x-larger input (best of `runs` samples), repeats up to `ATTEMPTS` = 3 times, and fails if the large/small ratio exceeds `BOUND` = 10 in every attempt. Linear growth is ~4; quadratic is ~16. Prints measured ratios.
- `stack` — `with_stack(bytes, f)`, `with_big_stack` (256 MiB), `with_deep_stack` (1 GiB): run a closure on a thread with a chosen stack size for deep-recursion hardening tests.

## Guidance

- Reviewed lists are the contract for expected-failure/difference suites: do not hand-edit entries to silence a new failure; fix the code or add a reviewed reason and re-bless. Always review the generated diff after `*_BLESS=1`.
- Keep RNG deterministic and tests runnable offline; no randomness from the system, no network.
- Scaling tests exist to catch accidental super-linear behaviour (e.g. rowan's quadratic deep-node cache); choose honestly comparable small and 4x inputs.
- Use the stack helpers only for hardening tests that intentionally inspect deep inputs; ordinary tests should not require huge stacks.
- Do not publish this crate or add workspace runtime dependencies to it.

## Usage

Add `ito-testkit = { path = "../ito-testkit" }` as a dev-dependency. Bless patterns are called from each crate's tests through its `JUST <crate> bless` recipe (which sets the crate's `*_BLESS` environment variable).

## License

MIT, see `LICENSE`.
