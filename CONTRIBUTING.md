# Contributing

The note format in [SPEC.md](SPEC.md) is the product. Briefs stay
`Task` / `Read first` / `Your scope` / `Done when`. The CLI and the MCP
server are thin conveniences over the same `.swarmnotes/` files.

- Rust standard library only. `Cargo.toml` has no dependencies and no
  dev-dependencies. Do not add a crate.
- The package `name` in `Cargo.toml` is the rename point for the CLI, the
  `{name}-mcp` binary, and the `{name}_*` tools. `swarmnotes` stays as the
  old CLI name (an alias that scripts still call).
- Do not rename `.swarmnotes/`. `SWARMNOTES_DIR` stays the environment
  variable. Stores written by any earlier version (including Examen, the tool's old
  name) must keep loading.
- No hosted service, account, or second store.
- Do not publish to crates.io or PyPI. `publish` stays false in Cargo.toml.
  npm packages under `npm/` are published by the release workflow.
- Docs use Australian spelling and plain ASCII.

## Tests

```sh
cargo fmt --check
cargo clippy --all-targets -- -D warnings
cargo test --locked
cargo build --release --locked
cargo run --release --locked --example bench -- target/release/relatum target/release/relatum-mcp
```

On Windows add `.exe` to both binary paths. Without MSVC build tools, use
the `x86_64-pc-windows-gnu` toolchain; if another MinGW `gcc` is on `PATH`,
build with `RUSTFLAGS="-C link-self-contained=yes"` so Rust links with its
bundled linker. GitHub Actions runs all of these on Linux, macOS, and
Windows.

## What guards behaviour

Relatum is the Rust binary in this repository, and its own tests are the
reference. The recorded outputs under `tests/fixtures/` (help text, the
`tools/list` payload, the initialize instructions) are the answers this
tool has always given; `tests/*.rs` assert the rest (CLI output and exit
codes, note file bytes, lint messages, MCP replies and errors, `relatum_init`
path rules, the store being created on first `new`). A golden or an
asserted text changes only with a deliberate behaviour change, written up
in the CHANGELOG.

The old Python implementation (Examen 0.3.0) is not part of this
repository and nothing here runs or compares against it. It is frozen and
unsupported (it was never on PyPI; the `examen` package there is another
project).
`tests/no_legacy.rs` fails if a workflow, test, example, benchmark or
script starts a Python interpreter for it or names the tag it used to
live on.

## What guards speed

`bench/bench.rs` (the `bench` example) times the release binaries on
generated stores (30, 2000 and 8000 notes): CLI start, an MCP start plus
one `relatum_ls`, `init`, `ls`, `get`, `check`, `new`, `supersede`, and the
peak resident memory of `check` on the big store (`/proc` VmHWM, `wait4`
ru_maxrss, or the peak working set). It prints each median next to the
figure recorded for this OS in `bench/recorded.txt` (Relatum 1.5.0 on the
GitHub Actions runners) and exits 1 when a row is over its limit: 3 times
the recorded time plus 10 ms, or 2 times the recorded memory plus 4096 KB.
That catches a release that got several times slower, not runner noise;
a row over its limit is measured again, up to three rounds, and keeps its
best median. The figures are the CI runners': a slower PC, or one whose
virus scanner checks every new file, can be over them, so judge a local
run by its trend, and the gate by CI.
Change a recorded figure only on purpose, and say so in the CHANGELOG.

`init` still writes `author: examen` on `_shared/report-format` (the
tool's old name), so the seed note of a new store never changes.
