# Relatum

Formerly Examen.

[![License: MIT](https://img.shields.io/badge/license-MIT-blue.svg)](LICENSE)

**A shared reference binder for AI coding assistants—so you write every rule once and never copy-paste it again.**

When an AI coding assistant spins up helper agents to work on different parts of a project, it usually pastes the same project rules, coding conventions, and architecture decisions into every single prompt. That wastes context, drifts out of sync the moment a decision changes, and leaves each helper blind to what its teammates just discovered.

Relatum replaces copy-pasted prompt sprawl with **pass-by-reference notes**.

## Why It Matters (Plain English)

Think of Relatum like a **shared team binder with numbered tabs and tamper-evident receipts**, right inside your project:

- **Write each rule once, link it everywhere:** Instead of pasting 10 paragraphs of rules into five different agent briefs, the lead assistant puts each rule in a short note and hands each helper a 4-line checklist naming which notes to read.
- **Read only the exact section you need:** If a playbook has ten sections, an assistant can pull just one section (`playbook#error-handling`) instead of loading the entire document into memory.
- **Built-in routing prevents guesswork:** Notes can declare when to use them (`use_for`), when *not* to use them (`do_not_use_for`), and where to go instead (`route_to`), so assistants stop applying the wrong rule to the wrong task.
- **Locked core rules stay safe from autonomous edits:** Mark critical team policies as `immutable: true` and AI agents cannot alter or overwrite them—only a human with a verified cryptographic signature can unlock an edit via the command line.
- **No silent drift between briefs and reality:** Every note gets an automatic integrity stamp. If a decision changes after a helper agent received its brief, the helper is automatically warned before acting on stale instructions.
- **Clean separation between team memory and scratch work:** Keep durable team rules tracked in Git while routing noisy per-session scratch notes to a separate folder—and inspecting an empty repo never leaves behind stray folders.
- **Fast, local, zero-bloat:** One tiny standalone Rust binary (standard library only, no Cargo crates). No cloud service, no account, no database server.

### Everyday Example

Instead of a huge prompt full of pasted rules, a lead assistant hands a helper a brief like this:

```
Task: add retry logic to src/acme/net/client.py per the retry decision.
Read first: _shared/report-format, _shared/repo-conventions, net/retry-decision
Your scope: net/client
Done when: client retries per the decision; existing tests still pass.
```

The helper reads only the notes listed (or just the exact `#section` it needs), records its findings and dead ends in its own scope folder, and returns a short report citing note IDs. Teammates see those findings immediately, and tomorrow's session picks up cold from the same markdown files.

---

## Technical Reference

> **AI coding agents:** Read [AGENTS.md](AGENTS.md) for the single-file repository guide, module map, hard invariants, schemas, and exact build/test commands. To teach agents in *your* project the Relatum protocol, copy [AGENTS.snippet.md](AGENTS.snippet.md) into your `AGENTS.md` / `CLAUDE.md` or install [skills/relatum/SKILL.md](skills/relatum/SKILL.md).

### Architecture & Zero-Dependency Guarantee

Relatum (`v1.8.0`) is one std-only Rust crate (standard library only, no Cargo crates; `Cargo.lock` holds strictly 1 package) shipping:

- `relatum` — CLI binary (`swarmnotes` is kept as an alias)
- `relatum-mcp` — stdio JSON-RPC 2.0 MCP server (`relatum mcp` runs the same server)

Both surfaces operate directly over plain markdown files in `.swarmnotes/` (resolved by walking up from the working directory, or via `$SWARMNOTES_DIR`). Any agent that can read files can participate even without MCP or CLI tools. Full format, protocol, and lint specification: **[SPEC.md](SPEC.md)**.

### How the Store Works

```
.swarmnotes/
  _shared/report-format.md       <- id: _shared/report-format
  net/retry-decision.md          <- id: net/retry-decision (written by the parent)
  net/client/timeout-bug.md      <- written back by a child in scope net/client
```

- **Note structure:** Markdown with YAML-style frontmatter (`kind`, `summary`, `author`, `updated`, `tags`, plus optional `tier`, `status`, `superseded_by`, `amends`, `amended_by`, `source`, `source_stamp`, `use_for`, `do_not_use_for`, `route_to`, `immutable`). ID = relative path without `.md`.
- **Kinds:** Parent rules (`decision`, `constraint`, `convention`, `context`, `format`), child outputs (`finding`, `attempt`), and append-only running records (`log`, created automatically on its first `append` and paged with `--last N` / `last: N`, no word limit).
- **Summaries, amendments & atomicity:** Summaries are one line (`<= 200` chars); bodies target `<= 300` words (except `log`). When `new` receives an over-long or multiline summary, it trims the summary to fit with a warning and keeps the full text as the first paragraph of the body so nothing is lost. Every write lands atomically via temp-file rename; Windows reads retry briefly on concurrent replacement. Creating a note never overwrites an existing ID; use `supersede` (or `--supersedes` / `supersedes` on `new`) to replace a note while `get` follows `superseded_by` (up to 32 hops; `include_superseded` returns the delta chain), or use `amends` (`--amends`) on `new`/`edit` to link a newer amendment so `get` of the older note displays `amended by <id>: <summary>` at the top.
- **Unknown frontmatter preservation:** Unknown keys, comments, and blank lines in frontmatter are preserved verbatim and in place on rewrites (lint warning only, never load-blocking).
- **Sigillum stamps (`sha256-c1`):** Computed on read/write using an unedited embedded Velum `0.3.4` core subset (`src/velum/{compact,crypto,fence,health,json,json_parse,root,stamp,unicode*}.rs`, never stored in the file). Pin briefs as `id@sha256-c1:...` or pass `expect`: if the note drifted since briefing, `get` returns `changed_since_brief: true`. Promoted notes from Libellus carry `source` (`libellus:<agent>/<id>`) and `source_stamp`, both validated by `check`.
- **Exclusions & readiness:** Ignore working directories via `.swarmnotes/.relatumignore` or `.not-notes` marker files. Names starting with `.` are never notes. `relatum ready --json` reports unambiguous 5-state `health` (`UNINDEXED | INDEXING | READY_EMPTY | READY | ERROR`) alongside `ready`, `state`, `summary`, `fix`, `signers_file`, `signers_file_state`, and `verifier` for hosts such as Mem-Harness.
- **4-tier cleanroom DomainPacks & built-in law templates:** Classify DomainPacks via `tier: 1|2|3|4` (1 Docs, 2 Core Engineering, 3 Languages/Infra, 4 Repo/Org Overlays); `relatum check` / `relatum lint` enforce a cleanroom fence rejecting local/repo paths in universal Tiers 1–3 while allowing them in Tier 4. Built-in immutable templates ship via `relatum new --template rattle-verification` (`_shared/rattle-verification-laws`) and `relatum new --template core-engineering` (`_shared/core-engineering-laws`), supporting `#<section>` paging.
- **Standalone conventions:** Every CLI command (`--project-root`, `--allow-home-root`, `--store`) and MCP tool (`project_root`, `allow_home_root`) dynamically resolves the nearest git root and refuses `$HOME` / filesystem roots unless overridden; `ls`, `get`, and `search` default to compact inline budgets (`<= 3.5–4 KB`) with `--verbose` / `verbose: true` opt-in.

### Features & Security Model

1. **Heading-anchored section paging (`<id>#<slug>` and `<id>#<slug>@<stamp>`):**
   - `relatum get` and `relatum_get` resolve H2 (`## `) headings outside fenced code blocks by deterministic GitHub-style kebab-case slugs (with `-1`, `-2` disambiguation on duplicates), returning `available_sections` (array of slugs) while keeping `sections` strictly an integer count on logs.
   - Composes cleanly with stamp pinning (`net/playbook#retries@sha256-c1:...`) so agents read one section while still verifying whole-note integrity.
2. **Amendments (`amends` / `amended_by`) & negative-trigger routing:**
   - Writing `amends: <older id>` in `new` or `edit` adds `amended_by: <new id>` on the older note in the same call (refusing `immutable: true` targets). `get` shows `amended by <id>: <summary>` at the top of the older note; `check` flags dangling amendments as errors.
   - First-class routing keys `use_for`, `do_not_use_for`, and `route_to` (non-empty string or inline list) surface in `ls` / `relatum_ls` rows and `relatum search`, validated by `check`.
3. **Store hygiene lints (`relatum check` / `relatum_check`):**
   - 100% `<id>#<slug>` cross-link verification (error on broken target note or unknown section slug) and dangling amendment errors.
   - 3NF duplication check: 8-gram word Jaccard overlap (`>= 0.05`) flagging `_shared/*` copy-paste into task scopes.
   - Mega-line prose warning (`> 400` chars outside code fences and Markdown tables). Short H2 sections are not warnings.
   - Fixed-rule brief-floor budget check via `.budget` (`max_fixed_rule_bytes`) or `RELATUM_MAX_FIXED_RULE_BYTES`.
   - Retired-synonym enforcement via optional `.glossary` file reporting exact `id:line`.
   - Detached signature sidecar verification (`<note>.md.sig`) for `immutable: true` notes (errors — exits 1 — on missing/unusable signers or failed verification).
4. **Two-tier durability split & read-side non-creation:**
   - Combine a Git-tracked durable `.swarmnotes/_shared/` tier with an external `$SWARMNOTES_DIR` scratch store (or explicit `SWARMNOTES_SHARED_DIR`).
   - All read-side operations (`ls`, `get`, `search`, `check`, `ready`, MCP reads) strictly avoid creating `.swarmnotes/` or any files on untouched repositories.
5. **`immutable: true` lock & honest threat model:**
   - Autonomous edits, supersedes, amends, and log appends to `immutable: true` notes fail closed across all MCP calls and plain CLI calls.
   - Human operators unlock via CLI `relatum edit` / `relatum supersede` / `relatum append` with `--sig <unlock.sig>` (default namespace `relatum-unlock`). The signature must cover a replay-proof unlock payload naming the action, note id, current `sha256-c1` stamp (`before`), and exact new `sha256-c1` stamp (`after`), and each consumed signature's normalized digest is recorded in `<store>/.unlock-used`. Replaying the note's `.md.sig` sidecar, swapping content, reusing a signature on another note/action, or replaying an unlock after a revert (`V1 -> V2 -> V1`) all fail.
   - **Your signers file:** `<os-account-home>/.config/sigillum/allowed_signers` (OpenSSH `allowed_signers` format, regular file; symlinks and Windows NTFS junctions/reparse points on the file or ancestor directories up to `<os-account-home>` are rejected). The home directory comes from the OS account record (`GetUserProfileDirectoryW` / `getpwuid_r`), ignoring `HOME` and `USERPROFILE`. Per-project `allowed_signers` files are never read (warned once in `check` / `ready`).
   - **Verifier:** System `ssh-keygen` invoked by absolute path (`<GetSystemDirectoryW>\OpenSSH\ssh-keygen.exe` or Git's `ssh-keygen.exe` on Windows; root-owned, non-group/world-writable system paths on Unix) with a cleared environment (only `SystemRoot` and `ProgramData` derived from the system directory on Windows) and plain (non-`\\?\`) paths. `PATH` and `SIGILLUM_BIN` are never used.
   - **Threat-model limits:** An agent with unrestricted shell access can still edit files on disk directly, delete `.sig` sidecars or `.unlock-used`, or run another program. The lock guarantees that the installed `relatum` and `relatum-mcp` binaries cannot be tricked into modifying an immutable note regardless of CLI arguments, environment variables, or store contents; the host harness's protected-files gate is what guards `~/.config/sigillum/allowed_signers` and immutable note files against direct shell writes.
6. **CLI parity (`relatum edit`, `relatum search`) & AGY `GEMINI.md` fallback:**
   - Full CLI support for `relatum edit` (with `--author`, `--summary`, `--body`, `--tags`, `--amends`, `--sig`, `--signers`, `--namespace`) and `relatum search` (ranked text search across IDs, summaries, tags, routing keys, and bodies with `--scope`, `--kind`, `--tag`, `--all`, `--limit`, `--json`).
   - MCP `agent-tools` group config reads `AGENTS.md` first and falls back cleanly to `GEMINI.md` for Antigravity (AGY) workspaces.

### Install

```sh
npm install -g @iron_adamant/relatum      # relatum, relatum-mcp, swarmnotes on PATH
npx -y @iron_adamant/relatum --help       # or run it without installing
```

The npm package is a zero-dependency launcher installing the single prebuilt platform binary (`@iron_adamant/relatum-<os>-<arch>`: Linux/macOS x64 & arm64, Windows x64), published with provenance. Also listed in the MCP Registry as `io.github.IronAdamant/relatum`.

Run via `npx` with nothing installed first:

```json
{
  "mcpServers": {
    "relatum": {
      "command": "npx",
      "args": ["-y", "@iron_adamant/relatum", "mcp"]
    }
  }
}
```

Or download release archives from [Releases](https://github.com/IronAdamant/Relatum/releases) (verified with `SHA256SUMS`), or build from source (Rust 1.83+):

```sh
git clone https://github.com/IronAdamant/Relatum
cd Relatum
cargo build --release --locked   # target/release/relatum and relatum-mcp
```

Relatum is not on crates.io or PyPI; unscoped `examen` packages elsewhere are unrelated projects.

### MCP Setup

Claude Code (`.mcp.json`) or Claude Desktop (`claude_desktop_config.json`):

```json
{
  "mcpServers": {
    "relatum": {
      "type": "stdio",
      "command": "relatum-mcp",
      "args": [],
      "env": { "SWARMNOTES_DIR": "/absolute/path/to/project/.swarmnotes" }
    }
  }
}
```

- Claude Code CLI: `claude mcp add relatum -- relatum-mcp`
- Antigravity (AGY): `agy mcp add relatum -- relatum-mcp`
- Cursor (`.cursor/mcp.json`): same JSON without `"type"`
- Grok Build (`.grok/config.toml`):

```toml
[mcp_servers.relatum]
command = "relatum-mcp"
args = []
env = { SWARMNOTES_DIR = "/absolute/path/to/project/.swarmnotes" }
```

`SWARMNOTES_DIR` is needed only when the host does not start the server inside the project (or when using the two-tier durability split).

**MCP Tools (8 tools):** `relatum_init`, `relatum_ls`, `relatum_get`, `relatum_new`, `relatum_edit`, `relatum_supersede`, `relatum_check`, `relatum_append`.
- `relatum_ls`, `relatum_get`, and `relatum_check` carry `readOnlyHint: true`.
- `relatum_ls` with `include_bodies` caps single bodies at `4,000` chars and total payload at `40,000` chars (marking `truncated: true`).
- Behind Mem-Harness (`MEM_HARNESS=1`), hints honour `MEM_HARNESS_TOOL_PREFIX` and omit standalone setup text or disabled tools.
- The first `relatum_new` (or CLI `relatum new`) creates `.swarmnotes/` automatically; read calls never create it.

### Tool Groups & Wire Budgets

Hide unused tool groups via `RELATUM_TOOLS` (allowlist, always includes `core`; `all` enables all) and `RELATUM_DISABLE` (applied after `RELATUM_TOOLS`):

| Group | Tools | Overlaps with |
|---|---|---|
| `core` (always on) | `relatum_ls`, `relatum_get`, `relatum_new` | other suite `notes` groups (Trammel, wikifier) |
| `revise` | `relatum_edit`, `relatum_supersede` | none |
| `lint` | `relatum_check` | none |
| `setup` | `relatum_init` | none |
| `log` | `relatum_append` | none |

```json
"env": { "RELATUM_DISABLE": "lint,setup" }
```

- **MCP `tools/list` size:** The `tools/list` result is 10,794 bytes (10,828 bytes on the wire) with every group on and 5,957 bytes (5,991 bytes on the wire) with `RELATUM_TOOLS=core` (1.4.0: 7,592 and 4,301).
- Invalid env names or disabling `core` exits with code `2` at startup.
- `relatum_new` can still supersede when `revise` is off. The CLI ignores both variables.

#### Choosing Groups in `AGENTS.md` (or `GEMINI.md`)

Agents can configure tool groups per project in the first fenced `agent-tools` block of `AGENTS.md` (with `GEMINI.md` fallback). The server stats the file on each request and emits `notifications/tools/list_changed` mid-session when the active surface changes:

````markdown
```agent-tools
# one agent works here and the store exists
relatum: disable lint, setup
```
````

Per key, `RELATUM_TOOLS` overrides `relatum: tools` and `RELATUM_DISABLE` overrides `relatum: disable`. Syntax errors in `AGENTS.md`/`GEMINI.md` never crash the server—they surface as warnings in `initialize` instructions.

### CLI Examples

```sh
relatum init
relatum new net/retry-decision --kind decision --author parent \
  --summary "Exponential backoff, max 4 attempts" \
  --body "Base 200ms, factor 2, full jitter. Retry only 502/503/504."

# Child reading a whole note, a pinned note, or a single H2 section
relatum get net/retry-decision _shared/report-format
relatum get net/playbook#retries@sha256-c1:... --stamp

# Search across ids, summaries, tags, routing metadata, and bodies
relatum search "backoff" --scope net --json

# Edit in place (or unlock an immutable note with a replay-proof OpenSSH unlock sig)
relatum edit net/retry-decision --author parent --summary "Exponential backoff, max 6 attempts"
# Unlock payload (signed with: ssh-keygen -Y sign -f <key> -n relatum-unlock unlock.txt):
#   relatum-unlock-v1
#   action: edit
#   id: _shared/kernel-rule
#   before: sha256-c1:<old>
#   after: sha256-c1:<new>
relatum edit _shared/kernel-rule --author parent --body "Updated policy" \
  --sig unlock.txt.sig

# Listing, superseding, amending, batch writes, logs, and lint
relatum ls net --bodies --since 2026-11-06
relatum new net/retry-v2 --kind decision --author parent \
  --summary "Max 6 attempts" --body "Upstream raised its limit." \
  --supersedes net/retry-decision
relatum new net/retry-note --kind decision --author parent \
  --summary "Exception for health probes" --body "Health probes retry once." \
  --amends net/retry-v2
relatum append net/lane-log --heading "Retry limit raised" --body "Updated client."
relatum get net/lane-log --last 2
echo '[{"id": "net/api", "kind": "context", "summary": "Client API",
        "body": "retry(fn, attempts=6)"}]' | relatum new --batch -
relatum check --summary
relatum ready --json
```

See [examples/retry-swarm/WALKTHROUGH.md](examples/retry-swarm/WALKTHROUGH.md) and [templates/](templates/).

### Benchmarks

Relatum 1.5.0 release build on GitHub Actions runners, medians with one warmup run dropped (`bench/recorded.txt`). Small store = 30 notes, large = 2000, big check = 8000, each plus the report note. Memory = peak RSS of `check` on the big store.

| Row | Linux | macOS | Windows |
|---|---:|---:|---:|
| cli startup (`--help`) | 0.6 ms | 3.5 ms | 6.2 ms |
| mcp startup + ls round trip | 1.4 ms | 7.0 ms | 10.4 ms |
| init empty | 0.9 ms | 3.6 ms | 11.0 ms |
| init on large store | 0.9 ms | 5.9 ms | 7.9 ms |
| ls small | 0.9 ms | 4.8 ms | 8.5 ms |
| get small | 0.7 ms | 3.2 ms | 6.7 ms |
| check small | 1.1 ms | 3.8 ms | 8.5 ms |
| ls large | 9.2 ms | 25.2 ms | 45.6 ms |
| get large | 0.8 ms | 3.2 ms | 6.7 ms |
| check large | 11.8 ms | 40.9 ms | 56.1 ms |
| new small | 0.8 ms | 6.4 ms | 7.6 ms |
| new large | 0.9 ms | 6.3 ms | 8.0 ms |
| supersede small | 0.9 ms | 4.0 ms | 7.3 ms |
| supersede large | 1.0 ms | 4.4 ms | 7.6 ms |
| check big | 48.9 ms | 166.5 ms | 185.8 ms |
| memory check big (RSS) | 7216 KB | 7056 KB | 9124 KB |

Re-run locally (CI runs on every PR; see [CONTRIBUTING.md](CONTRIBUTING.md)):

```sh
cargo run --release --locked --example bench -- target/release/relatum target/release/relatum-mcp
```

### Coming from Examen

Relatum is the Rust rewrite of Examen 0.3.0 (Python). Examen is frozen, unsupported, and not part of this repository. Relatum reads the same `.swarmnotes/` files and honours `SWARMNOTES_DIR` with no migration. The CLI is `relatum` (`swarmnotes` still works) and the MCP tools are `relatum_*`. Key upgrades: one-line MCP errors, compact JSON output, 200-char summaries, `edit`/`search`/`append`/`ready`, section anchors, routing metadata, Section 2 lints, two-tier durability split, `immutable: true` lock, `.relatumignore`, and auto-init on first `new`.

Full release history: [CHANGELOG.md](CHANGELOG.md).

### License

MIT. See [LICENSE](LICENSE).
