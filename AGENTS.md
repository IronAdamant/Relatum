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
- `src/ops.rs`, `src/amend.rs` & `src/batch.rs` — Core CRUD operations (`ls`, `get`, `new`, `edit`, `supersede`, `resolve`), amendments (`amends` / `amended_by`), `LS_BODY_MAX = 4000`, `LS_BODIES_TOTAL = 40000`, and all-or-none batch writes.
- `src/store.rs` & `src/exclude.rs` — `.swarmnotes/` discovery, atomic exclusive create/rename, two-tier durability split (`SharedTier`: repo `_shared/` + `$SWARMNOTES_DIR` / `SWARMNOTES_SHARED_DIR`), and `.relatumignore` / `.not-notes` filtering.
- `src/meta.rs` & `src/grammar.rs` — Frontmatter parsing/rewriting (verbatim preservation of unknown keys, comments, and blank lines), ID/tag/kind/status grammars (`KNOWN_KEYS`, `SUMMARY_MAX = 200`, `WORD_BUDGET = 300`, `MAX_SUPERSEDE_HOPS = 32`, `cleaned_id`, `cleaned_scope`, `suggested_id`, `edit_distance`).
- `src/section.rs` — Heading-anchored section paging (`<id>#<slug>`, deterministic GitHub-style kebab-case `slugify`, duplicate `-1`/`-2` disambiguation) and `<id>#<slug>` cross-link extraction.
- `src/search.rs` — Ranked store-wide search (`relatum search`) across IDs, summaries, tags, routing keys, and bodies.
- `src/log.rs` — Append-only `kind: log` dated H2 sections (auto-creating missing logs on first append) and `--last N` tail slicing.
- `src/lint.rs` & `src/lint_rules.rs` — Store linter (`check` / `relatum_check`) including hygiene rules, dangling amendment checks, and fail-closed immutable sidecar checks.
- `src/sig.rs`, `src/sig_os.rs` & `src/sig_ledger.rs` — `immutable: true` write lock, replay-proof `relatum-unlock-v1` payload verification, locked `.unlock-used` consumed-digest ledger with strict PEM armor validation, OS-account signers file (`<os-account-home>/.config/sigillum/allowed_signers`, ignoring `HOME`/`USERPROFILE`, lexical ancestor symlink/junction checks), and absolute-path system `ssh-keygen` invocation with cleared env and stripped `\\?\` paths.
- `src/velum/` (`crypto.rs`, `stamp.rs`, `mod.rs`) & `src/stamp.rs` — Unedited embedded Velum core subset (verified via `velum embed-check` and `tests/velum_copy.rs`) and `id@stamp` parsing/verification.
- `src/watch.rs`, `src/ready.rs`, `src/clock.rs`, `src/json.rs`, `src/error.rs`, `src/prog.rs`, `src/pystr.rs` — MCP file-change watcher, `ready --json` (including `signers_file`, `signers_file_state`, `verifier`), date/`--since` parsing, zero-dep JSON, harness prefixing.
- `tests/` — Integration and contract suites (`notes.rs`, `agents_md.rs`, `tool_groups.rs`, `help_text.rs`, `no_legacy.rs`, `velum_copy.rs`, `section2_routing_lint.rs`, `section2_lock_cli.rs`, `round6.rs`, `mcp_agent.rs`, `mcp_command.rs`, `concurrent_writes.rs`, `field_store.rs`, `large_store.rs`, `ls_options.rs`, `stamps.rs`).
- `bench/bench.rs` & `bench/recorded.txt` — Performance & peak-RSS regression gate.

## Hard Invariants

1. **Zero third-party crates:** `[dependencies]` and `[dev-dependencies]` in `Cargo.toml` must remain empty; `Cargo.lock` must hold strictly `1` package (`relatum`). Enforced by `tests/notes.rs`.
2. **Rust-only repository (no legacy Python):** Zero `.py` files and zero legacy Python references across `src/`, `tests/`, `examples/`, `bench/`, `npm/`, `skills/`, `templates/`, `.github/`, and root `*.md` (excluding `CHANGELOG.md`). Enforced by `tests/no_legacy.rs`.
3. **No TODO/stub markers in `src/`:** `tests/notes.rs` fails if `src/` contains `todo!`, `unimplemented!`, or `TODO` outside comments.
4. **Frozen Velum subset (`src/velum/crypto.rs`, `src/velum/stamp.rs`):** Must remain verbatim copies of Velum's core subset (verified by `velum embed-check src/velum` and pinned SHA-256 hashes + conformance vectors in `tests/velum_copy.rs`).
5. **Read-side non-creation:** Read operations (`ls`, `get`, `search`, `check`, `ready`, `shared_tier`, MCP read calls) must NEVER create `.swarmnotes/` or any files/directories on an untouched repository. Only `init`, the first `new`, and the first `append` create a store.
6. **Immutable lock (`immutable: true`):**
   - Autonomous edits/supersedes/amends/appends (all MCP calls and CLI calls without `--sig`) MUST fail closed with `immutable_refusal`.
   - CLI unlock MUST verify a replay-proof `relatum-unlock-v1` signature (`action`, `id`, `before` stamp, `after` stamp; default namespace `relatum-unlock`) strictly against the OS-account signers file (`<os-account-home>/.config/sigillum/allowed_signers`, ignoring `HOME`/`USERPROFILE`, rejecting symlinks and Windows NTFS junctions/reparse points on the file and ancestor directories up to `<os-account-home>`) using absolute-path system `ssh-keygen` with cleared env (`SystemRoot`/`ProgramData` derived from `GetSystemDirectoryW` on Windows, no `\\?\`, never `PATH` or `SIGILLUM_BIN`). Consumed unlock digests are recorded in `<store>/.unlock-used` so revert-replays (`V1 -> V2 -> V1`) also fail closed. No binary override exists; tests pass explicit `VerifyPolicy` to library functions.
   - Per-project `allowed_signers` files are never read (warned once in `check`/`ready`). Failed/missing sidecar verification in `check` is a `Severity::Error` (exit 1).
   - Honest boundary: an agent with shell access can still edit files directly on disk or delete `.unlock-used`/`.sig`; the harness's protected-files gate guards `~/.config/sigillum/allowed_signers` and immutable note files against shell writes.
7. **Unknown frontmatter preservation:** Every rewrite preserves unknown keys, comments, and blank lines verbatim in place. Unknown keys are lint warnings, never errors.
8. **MCP tool-list budgets & `AGENTS.md` safety:**
   - 8 MCP tools across 5 groups: `core` (`ls`, `get`, `new` — always on), `revise` (`edit`, `supersede`), `lint` (`check`), `setup` (`init`), `log` (`append`).
   - Current `tools/list` size: `10,794` bytes (`10,828` wire) all on; `5,957` bytes (`5,991` wire) `core` only.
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

## Features & Schemas

- **Heading-anchored paging:** `get <id>#<slug>` and `get <id>#<slug>@<stamp>` parse H2 (`## `) sections outside column-0 ` ``` ` / `~~~` fences. Duplicate slugs disambiguate as `<slug>`, `<slug>-1`, `<slug>-2`. MCP `relatum_get` returns `available_sections` (array of slugs) for anchors and `sections` (integer count) for logs.
- **Amendments & routing frontmatter keys (in `KNOWN_KEYS`):** `amends`, `amended_by`, `use_for`, `do_not_use_for`, `route_to`.
- **Hygiene lints (`src/lint_rules.rs` & `src/amend.rs`):**
  - Broken `<id>#<slug>` cross-links (error) and dangling `amends`/`amended_by` links (error).
  - 3NF duplication: 8-gram word Jaccard overlap (`>= 0.05`, `JACCARD_NGRAM = 8`, `JACCARD_THRESHOLD = 0.05`, warning) between `_shared/*` and task scopes.
  - Mega-line prose (`> 400` chars outside fences and Markdown tables, `MAX_PROSE_LINE_CHARS = 400`, warning). Short H2 sections are not warnings.
  - Brief-floor fixed-rule budget via `.budget` (`max_fixed_rule_bytes`) or `RELATUM_MAX_FIXED_RULE_BYTES` (warning).
  - Retired synonyms via `.glossary` (reporting exact `id:line`).
  - Sidecar `<note>.md.sig` signature checks on `immutable: true` notes (error, exit 1 on failure or missing/unusable signers file).
- **Two-tier durability split:** Active when `SWARMNOTES_SHARED_DIR` is set or when `SWARMNOTES_DIR` is external and a repo-tracked `.swarmnotes/_shared/` exists up the working-directory tree. Config files (`.glossary`, `.budget`) resolve durable store first.
- **CLI parity:**
  - `relatum edit ID --author NAME [--summary S] [--body B|-] [--tags CSV] [--amends OLD] [--sig FILE] [--signers FILE] [--namespace NS]` (note: passing `--summary`, `--tags`, or `--amends` without `--body` does NOT block reading stdin).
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
