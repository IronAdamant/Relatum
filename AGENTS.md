# Relatum - Agent Guide

Single-file reference for AI coding agents working in or integrating with `Relatum` (`v1.8.0`).

## Purpose & Suite Role

Relatum is the **shared pass-by-reference note store** of the IronAdamant suite (Mem-Harness).

- **Single-owner boundary:** Relatum owns `.swarmnotes/` shared decisions, constraints, conventions, context, formats, handoffs, findings, attempts, and running logs—addressed by path ID (`<scope>/<name>`), H2 section anchor (`<id>#<slug>`), and Sigillum `sha256-c1` stamp pin (`<id>@<stamp>`).
- **What Relatum does NOT own:** Private agent scratchpads/ledgers/task boards (owned by Libellus), file leases/seal registries/write gates (owned by CoordinationHub), or standalone hashing/signature tooling (owned by Sigillum).
- **Authority documents:** `SPEC.md` is the format and lint specification. `AGENTS.snippet.md` and `skills/relatum/SKILL.md` are the verbatim downstream user-project agent instructions (tested for byte-equality in `tests/notes.rs`).

## Architecture & Module Map

- `src/main.rs` — Multi-call entrypoint for `relatum`, `relatum-mcp`, and `swarmnotes` (detected via `argv[0]` or `relatum mcp`).
- `src/lib.rs` — Crate root (`NAME = "relatum"`, `VERSION = env!("CARGO_PKG_VERSION")`).
- `src/cli.rs` & `src/cli_parse.rs` & `src/cli_help.rs` — CLI commands (`init`, `new`, `ls`, `get`, `edit`, `supersede`, `append`, `search`, `check`, `ready`, `mcp`), argument parsing, and embedded `src/help/*.txt` help texts.
- `src/mcp.rs` & `src/mcp_schema.rs` & `src/mcp_support.rs` — Stdio JSON-RPC 2.0 MCP server, fixed-order tool schemas (8 tools), and parameter validators.
- `src/mcp_groups.rs` — Tool groups (`core`, `revise`, `lint`, `setup`, `log`), env overrides (`RELATUM_TOOLS`, `RELATUM_DISABLE`), and live-reloading `AGENTS.md` / `GEMINI.md` `agent-tools` parser.
- `src/ops.rs` & `src/batch.rs` — Core CRUD operations (`ls`, `get`, `new`, `edit`, `supersede`, `resolve`), `LS_BODY_MAX = 4000`, `LS_BODIES_TOTAL = 40000`, and all-or-none batch writes.
- `src/store.rs` & `src/exclude.rs` — `.swarmnotes/` discovery, atomic exclusive create/rename, two-tier durability split (`SharedTier`: repo `_shared/` + `$SWARMNOTES_DIR` / `SWARMNOTES_SHARED_DIR`), `allowed_signers_for` trust-anchor resolution, and `.relatumignore` / `.not-notes` filtering.
- `src/meta.rs` & `src/grammar.rs` — Frontmatter parsing/rewriting (verbatim preservation of unknown keys, comments, and blank lines), ID/tag/kind/status grammars (`KNOWN_KEYS`, `SUMMARY_MAX = 200`, `WORD_BUDGET = 300`, `MAX_SUPERSEDE_HOPS = 32`).
- `src/section.rs` — Heading-anchored section paging (`<id>#<slug>`, deterministic GitHub-style kebab-case `slugify`, duplicate `-1`/`-2` disambiguation) and `<id>#<slug>` cross-link extraction.
- `src/search.rs` — Ranked store-wide search (`relatum search`) across IDs, summaries, tags, routing keys, and bodies.
- `src/log.rs` — Append-only `kind: log` dated H2 sections and `--last N` tail slicing.
- `src/lint.rs` & `src/lint_rules.rs` — Store linter (`check` / `relatum_check`) including all Section 2 hygiene rules.
- `src/sig.rs` — `immutable: true` write lock and Contract 2 detached OpenSSH verification (`SIGILLUM_BIN` / `sigillum verify-sig` with direct fallback to OS `ssh-keygen -Y` over `sha256-c1` canonical bytes).
- `src/sigillum_core.rs` & `src/stamp.rs` — Unedited embedded Sigillum core and `id@stamp` parsing/verification.
- `src/watch.rs`, `src/ready.rs`, `src/clock.rs`, `src/json.rs`, `src/error.rs`, `src/prog.rs`, `src/pystr.rs` — MCP file-change watcher, `ready --json`, date/`--since` parsing, zero-dep JSON, harness prefixing.
- `tests/` — Integration and contract suites (`notes.rs`, `agents_md.rs`, `tool_groups.rs`, `help_text.rs`, `no_legacy.rs`, `sigillum_copy.rs`, `section2_routing_lint.rs`, `section2_lock_cli.rs`, `mcp_agent.rs`, `mcp_command.rs`, `concurrent_writes.rs`, `field_store.rs`, `large_store.rs`, `ls_options.rs`, `stamps.rs`).
- `bench/bench.rs` & `bench/recorded.txt` — Performance & peak-RSS regression gate.

## Hard Invariants

1. **Zero third-party crates:** `[dependencies]` and `[dev-dependencies]` in `Cargo.toml` must remain empty; `Cargo.lock` must hold strictly `1` package (`relatum`). Enforced by `tests/notes.rs`.
2. **Rust-only repository (no legacy Python):** Zero `.py` files and zero legacy Python references across `src/`, `tests/`, `examples/`, `bench/`, `npm/`, `skills/`, `templates/`, `.github/`, and root `*.md` (excluding `CHANGELOG.md`). Enforced by `tests/no_legacy.rs`.
3. **No TODO/stub markers in `src/`:** `tests/notes.rs` fails if `src/` contains `todo!`, `unimplemented!`, or `TODO` outside comments.
4. **Frozen `src/sigillum_core.rs`:** Must remain byte-identical to a released stamp in `tests/sigillum/core-stamps.txt` (`0.2.0` / `0.4.0`: `sha256-c1:6272dfaa3e99e86ff26100b0ac080a03f8abf335b7dd28f4f4af8704434f641e`) and pass all vectors in `tests/sigillum/vectors.json` (`tests/sigillum_copy.rs`).
5. **Read-side non-creation (`#153`):** Read operations (`ls`, `get`, `search`, `check`, `ready`, `shared_tier`, MCP read calls) must NEVER create `.swarmnotes/` or any files/directories on an untouched repository. Only `init` and the first `new` create a store.
6. **Immutable trust anchor (`immutable: true`):**
   - Autonomous edits/supersedes/appends (all MCP calls and CLI calls without `--sig`) MUST fail closed with `immutable_refusal`.
   - CLI unlock MUST resolve and verify strictly against the store's canonical `allowed_signers` file (`store::allowed_signers_for`); repo-tracked `_shared/*` notes strictly use their own store's `allowed_signers` and never fall back to an external `$SWARMNOTES_DIR`. Symlinks and mismatched caller-supplied `--signers` paths fail closed.
7. **Unknown frontmatter preservation:** Every rewrite preserves unknown keys, comments, and blank lines verbatim in place. Unknown keys are lint warnings, never errors.
8. **MCP tool-list budgets & `AGENTS.md` safety:**
   - 8 MCP tools across 5 groups: `core` (`ls`, `get`, `new` — always on), `revise` (`edit`, `supersede`), `lint` (`check`), `setup` (`init`), `log` (`append`).
   - Current `tools/list` size: `10,086` bytes (`10,120` wire) all on; `5,617` bytes (`5,651` wire) `core` only.
   - `mcp_groups.rs` reads `AGENTS.md` first and falls back to `GEMINI.md` for AGY.
   - **CRITICAL:** Any example `agent-tools` block inside documentation files (including this `AGENTS.md`, `README.md`, `SPEC.md`, `AGENTS.snippet.md`, `skills/relatum/SKILL.md`) MUST be wrapped in an outer 4-backtick fence so `parse_agents_md` treats it as inert example text:

````markdown
```agent-tools
relatum: disable lint, setup
```
````

9. **Doc/version parity tests:**
   - `tests/notes.rs` asserts `skills/relatum/SKILL.md` body == `AGENTS.snippet.md`; `README.md` contains `"Formerly Examen"` exactly once, `"no Cargo crates"`, `"relatum-mcp"`, `` `.swarmnotes/` ``, `"| cli startup"`, `"7216 KB"`; `Cargo.toml`, `server.json`, and `npm/relatum/package.json` carry identical crate versions.
   - `tests/agents_md.rs` asserts `parse_agents_md` returns empty/default on `README.md`, `SPEC.md`, `AGENTS.snippet.md`, `skills/relatum/SKILL.md`, and that `README.md` contains `"relatum: disable lint, setup"`.
   - `tests/help_text.rs` validates help fixtures in `tests/fixtures/help/`.

## Section 2 (`v1.8.0`) Features & Schemas

- **Heading-anchored paging:** `get <id>#<slug>` and `get <id>#<slug>@<stamp>` parse H2 (`## `) sections outside column-0 ` ``` ` / `~~~` fences. Duplicate slugs disambiguate as `<slug>`, `<slug>-1`, `<slug>-2`.
- **Routing frontmatter keys (in `KNOWN_KEYS`):** `use_for`, `do_not_use_for`, `route_to` (non-empty string or inline YAML list), returned on `ls` rows and indexed by `search`.
- **Hygiene lints (`src/lint_rules.rs`):**
  - Thin playbook H2 sections (`< 25` lines, `MIN_SECTION_LINES = 25`, warning) on non-log active notes.
  - Broken `<id>#<slug>` cross-links (error).
  - 3NF duplication: 8-gram word Jaccard overlap (`>= 0.05`, `JACCARD_NGRAM = 8`, `JACCARD_THRESHOLD = 0.05`, warning) between `_shared/*` and task scopes.
  - Mega-line prose (`> 400` chars outside fences and Markdown tables, `MAX_PROSE_LINE_CHARS = 400`, warning).
  - Brief-floor fixed-rule budget via `.budget` (`max_fixed_rule_bytes`) or `RELATUM_MAX_FIXED_RULE_BYTES` (warning).
  - Retired synonyms via `.glossary` (reporting exact `id:line`).
  - Sidecar `<note>.md.sig` signature checks on `immutable: true` notes.
- **Two-tier durability split:** Active when `SWARMNOTES_SHARED_DIR` is set or when `SWARMNOTES_DIR` is external and a repo-tracked `.swarmnotes/_shared/` exists up the working-directory tree. Config files (`.glossary`, `.budget`) resolve durable store first.
- **CLI parity:**
  - `relatum edit ID --author NAME [--summary S] [--body B|-] [--tags CSV] [--sig FILE] [--signers FILE] [--namespace NS]` (note: passing `--summary` or `--tags` without `--body` does NOT block reading stdin).
  - `relatum search QUERY [--scope S] [--kind K] [--tag T] [--all] [--limit N] [--json]`.

## Build, Lint & Test Commands

```sh
cargo fmt --check
cargo clippy --locked --all-targets -- -D warnings
cargo test --locked
cargo build --release --locked
cargo run --release --locked --example bench -- target/release/relatum target/release/relatum-mcp
```

## Gotchas & Safety Notes

- **Never put an unnested `agent-tools` fence in `AGENTS.md` or `README.md`:** `relatum-mcp` watches `AGENTS.md` at the repo root and `tests/agents_md.rs` verifies doc examples switch nothing.
- **Keep `AGENTS.snippet.md` and `skills/relatum/SKILL.md` in sync:** `tests/notes.rs` requires the body of `SKILL.md` to match `AGENTS.snippet.md` byte-for-byte.
- **Windows concurrent reads:** `meta::read_note_texts` retries up to 2s on Windows sharing violations (`os error 5/32`) during atomic rename replacements.
- **No `README.md` / `AGENTS.md` `include_str!` in `src/`:** Only `src/help/*.txt` are embedded into the binary (`tests/agents_md.rs` uses `include_str!` at test compile time only).
