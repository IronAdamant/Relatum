# Changelog

## Unreleased

- **Combined Suite #2 & Meta-Review #2 hardening (`C2-RT-11`, `C2-CB-1`, `MR2-S-16`, `Velum v0.3.6`):**
  - Added Unicode 15.1.0 invisible-char `CleanView` secret redaction (`src/mcp_redact.rs`, `src/mcp_redact_pem.rs`, `src/mcp_redact_url.rs`) across `check`, `ready --json`, and MCP `relatum_get`/`relatum_ls`/`relatum_check` (covering ZWSP-split tokens, `\\u0040` URL creds, `<10`-byte short credentialed URLs, and truncated/malformed frontmatter PEM keys).
  - Extracted primitive top-level `"id"` (`src/mcp_id.rs`) from oversized (`>4 MiB`) MCP JSON-RPC lines before returning `-32600` and rejected non-primitive `id` with `-32600` + `"id": null`.
  - Verified embedded 12-file `src/velum/` subset (`stamp=3630277a...`) at `Velum v0.3.6` via `velum embed-check src/velum` (`190` tests).
- **Embedded Velum `0.3.4` core subset (`src/velum/`):** Synced all 11 verbatim
  leaf modules from Velum `0.3.4` (recursive proportional compaction, automatic
  prompt-sentinel defanging in `fence_stored_data`, UTF-8-safe Windows sysroot
  validation), updated pinned SHA-256 hashes in `tests/velum_copy.rs`, and
  verified via `velum embed-check src/velum`.
- **Embedded Velum `0.3.3` core subset (`src/velum/`):** Synced all 11 verbatim
  leaf modules from Velum `0.3.3` (JSON-safe `stored_data` fence defanging and
  root-guard hardening), delegated `src/mcp_fence.rs` to `velum::fence`, updated
  pinned SHA-256 hashes in `tests/velum_copy.rs`, and verified via
  `velum embed-check src/velum`.
- **Embedded Velum `0.3.0` core subset (`src/velum/`):** Added verbatim
  `compact.rs`, `health.rs`, `json.rs`, `json_parse.rs`, and `root.rs`
  alongside `crypto.rs` and `stamp.rs`, pinned in `tests/velum_copy.rs` and
  verified via `velum embed-check src/velum`.
- **4-tier cleanroom DomainPacks & built-in immutable law packs (Ideas 1.2 & 1.14):**
  - Added validated `tier: 1|2|3|4` frontmatter metadata (`1` Docs, `2` Core
    Engineering, `3` Languages/Infra, `4` Repo/Org Overlays) with fail-closed
    lint and write validation.
  - Added universal-tier cleanroom lint (`src/cleanroom.rs`) wired into
    `relatum check` / `relatum lint` / `relatum_check` blocking Windows drive
    paths, UNC/verbatim paths, POSIX home/absolute paths, `$HOME`/`~/`,
    `.swarmwork/`/`.git/` refs, and enclosing repo identifiers in Tiers 1–3
    while allowing them in Tier 4.
  - Shipped built-in immutable `tier: 2` DomainPack templates via
    `relatum new --template <name>` and MCP `relatum_new { template }`:
    `rattle-verification` (`_shared/rattle-verification-laws`) and
    `core-engineering` (`_shared/core-engineering-laws`), demand-pageable by H2
    section (`<id>#<slug>`).
- **Standalone suite conventions (Field Review Request 3):**
  - Per-call `project_root` / `--project-root`, `allow_home_root` /
    `--allow-home-root`, and `--store` / `RELATUM_STORE` resolution backed by
    `velum::root` (nearest git root / worktree discovery, `$HOME` and
    filesystem-root refusal, non-git test fixture fallback, cross-repo
    `_shared/` isolation).
  - Compact-by-default shaping (`<= 3.5–4 KB`) via `velum::compact` on `ls`,
    `get`, and `search` with `verbose: true` / `--verbose` opt-in.
  - Unambiguous 5-state `health` (`UNINDEXED | INDEXING | READY_EMPTY | READY | ERROR`)
    via `velum::health::ReadyEnvelope` in `relatum ready --json`.

## 1.9.0 - 2026-12-18

- **Eliminate common MCP call failures (field report).**
  - `relatum_get` now accepts `id` (single note id) in addition to `ids`, reads
    `ids` sent as a JSON-array string (`"[\"a\", \"b\"]"`) or single id string,
    cleans `.md` / `.swarmnotes/` / `relatum:` / quoted / backslashed id inputs
    with a warning (preserving paths with spaces), returns found notes alongside
    missing ones on partial matches, and appends closest-id or folder hints on
    missing notes.
  - `relatum_new` / `relatum new` fit over-long (>200-char) or multiline
    summaries with a warning while keeping the full summary text as the first
    paragraph of the body so nothing is lost; `relatum_new` and other MCP tools
    warn on extra unknown arguments and give exact parameter-rename hints
    (`title` -> `summary`, `content` -> `body`) when a required argument is
    missing.
  - `relatum_ls` returns `why_empty` beside any empty `notes` list (including
    missing or excluded scopes) and lists a single note with a warning when a
    scope names a note; `relatum_append` creates a missing `kind: log` note (and
    store) on its first entry and gives an exact next-call error when targeting
    a non-log note.
- **Note amendments (`amends` / `amended_by`).** `relatum_new`, `relatum new
  --amends`, `relatum_edit`, and `relatum edit --amends` accept `amends: <id>`
  and write `amended_by: <new id>` on the older note in the same call (refusing
  `immutable: true` targets). `relatum_get` and `relatum get` display
  `amended by <id>: <its summary>` at the top of the older note (and return an
  `amended_by` array in MCP output). `relatum_check` / `relatum check` flag
  dangling amendments as errors.
- **Hardened `immutable: true` lock and honest threat model.**
  - Unlock signatures now cover a replay-proof `relatum-unlock-v1` payload
    (`action`, `id`, `before` stamp, `after` stamp; default namespace
    `relatum-unlock`), require a single clean `BEGIN/END SSH SIGNATURE` armor
    block with no trailing text or extra blocks, and record the SHA-256 digest
    of the canonical base64 body under `<store>/.unlock-used.lock` in
    `<store>/.unlock-used`, so replaying a note's `.md.sig` sidecar, padding
    the `.sig` file with comments/garbage, swapping the new body/summary/target,
    reusing a signature across notes or actions, or replaying after a revert
    (`V1 -> V2 -> V1`) all fail closed.
  - Your signers file now lives at `<os-account-home>/.config/sigillum/allowed_signers`
    (resolved from the OS account record, ignoring `HOME` and `USERPROFILE`,
    lexically checking every ancestor directory up to `<os-account-home>` for
    symlinks and Windows NTFS junctions/reparse points before stopping).
    Per-project `allowed_signers` files are no longer read and emit a warning
    in `check` and `ready`.
  - Frontmatter injection guard: normalized bare `\r` in `fit_summary` (for
    `new` and `append`), rejected `\r`/`\n` in `author` (`new` and `edit`),
    and rejected bracket-wrapped `[...]` values in scalar `summary` and
    `author` fields so frontmatter parsers cannot reinterpret them as lists.
  - Verification invokes the system `ssh-keygen` directly by absolute path with
    a cleared environment (`SystemRoot` and `ProgramData` derived from
    `GetSystemDirectoryW` on Windows; `\\?\` prefixes stripped). `PATH` and
    `SIGILLUM_BIN` are ignored, and no binary override exists.
  - `relatum ready --json` adds `signers_file`, `signers_file_state`, and
    `verifier`.
  - `relatum check` / `relatum_check` now fail with an error (exit 1,
    `ok: false`) rather than a warning when an immutable note's `.sig` sidecar
    fails verification or the signers file is missing/unusable.
- **Shared Velum core subset embedding.** Replaced `src/sigillum_core.rs` with
  verbatim Velum core subset files `src/velum/crypto.rs` and
  `src/velum/stamp.rs` (checked by `velum embed-check src/velum` and pinned
  hashes + conformance vectors in `tests/velum_copy.rs`).
- **Lint & schema cleanup.**
  - Removed the `< 25`-line H2 section warning (`thin section`) so short
    sections in how-tos and rules do not warn.
  - Unified `relatum_get` field types: `sections` is always an integer count
    (for logs), and `#section` anchor reads return `available_sections` (array
    of slugs).
  - Renamed internal helper `py_join` in `src/store.rs` to `join_scope_path`.
  - Updated recorded fixtures `tests/fixtures/mcp/tools_list_1.6.0.json` and
    `tests/fixtures/help/relatum_new_options.txt` for `relatum_get`'s `id`
    parameter, `amends` on `new`/`edit`, `summary` on `append`, and
    `available_sections`.

## 1.8.0 - 2026-12-14

Section 2 evolution: heading-anchored section paging, negative-trigger routing
frontmatter, store hygiene lints, two-tier durability split, `immutable: true`
lock with store-pinned OpenSSH signature unlock, CLI `edit`/`search` parity,
and Antigravity (AGY) `GEMINI.md` fallback. Tests are in
`tests/section2_routing_lint.rs`, `tests/section2_lock_cli.rs`, and
`tests/agents_md.rs`.

- **Heading-anchored section paging (`<id>#<slug>` & `<id>#<slug>@<stamp>`).**
  `relatum get` and `relatum_get` resolve H2 (`## `) sections outside fenced
  code blocks by deterministic GitHub-style kebab-case slugs (with `-1`/`-2`
  duplicate disambiguation), composable with `@stamp` pinning.
- **Negative-trigger routing frontmatter.** Added first-class keys `use_for`,
  `do_not_use_for`, and `route_to` (non-empty string or inline list),
  surfaced in `ls` / `relatum_ls`, indexed by `relatum search`, and checked
  by `check`.
- **Section 2 store hygiene lints (`src/lint_rules.rs`).** Added thin
  playbook H2 section warnings (`< 25` lines), `<id>#<slug>` cross-link
  resolution errors, 3NF 8-gram word Jaccard overlap (`>= 0.05`) warnings
  between `_shared/*` and task scopes, `> 400`-char mega-line warnings,
  fixed-rule budget checks via `.budget` / `RELATUM_MAX_FIXED_RULE_BYTES`,
  optional `.glossary` retired-synonym enforcement (`id:line`), and
  `<note>.md.sig` sidecar checks on `immutable: true` notes.
- **Two-tier durability split and `#153` read-side non-creation.** Supports
  pairing a Git-tracked `.swarmnotes/_shared/` tier with an external
  `$SWARMNOTES_DIR` scratch store (or `SWARMNOTES_SHARED_DIR`). Read calls
  never create `.swarmnotes/` or any files on untouched repositories.
- **`immutable: true` lock with store-pinned trust anchor.** Autonomous
  writes (all MCP calls and CLI calls without `--sig`) fail closed on
  `immutable: true` notes. CLI `relatum edit` and `relatum append` unlock
  via `--sig` verified strictly against the store's canonical
  `allowed_signers` file (rejecting symlinks or caller-overridden
  `--signers`, delegating to `sigillum verify-sig` with direct `ssh-keygen
  -Y` fallback over `sha256-c1` canonical bytes).
- **CLI parity (`relatum edit`, `relatum search`) and AGY `GEMINI.md`
  fallback.** Added `relatum edit` (avoiding stdin read when `--summary` or
  `--tags` is supplied without `--body`) and ranked `relatum search`. MCP
  tool-group config reads `AGENTS.md` first and falls back to `GEMINI.md`.

## 1.7.1 - 2026-12-06

- **Windows: a read no longer fails while another writer replaces the
  note.** Opening a note at the moment an atomic rename replaces it (or
  while a scanner holds it) can return os error 5 or 32 on Windows for a
  few milliseconds; reads now retry for up to two seconds, as log appends
  already did. Seen as a flaky `supersede_never_shows_readers_a_torn_note`.
- **Release: a rejected `NPM_TOKEN` falls back to trusted publishing.** A
  stale token secret made the 1.7.0 npm job fail with E401, so 1.7.0 was
  not published to npm; 1.7.1 is the first 1.7 release there and the first
  listed in the MCP Registry.

## 1.7.0 - 2026-12-06

Compatibility with the other tools that write note files, and the MCP
Registry listing.

- **Keys Relatum does not know are kept, verbatim and in place.** The
  cross-tool rule (Sigillum docs/WIRING.md): every tool keeps frontmatter
  fields it does not recognise. Before, a rewrite (edit, supersede, append,
  `new` with `supersedes`) kept the key and its value but re-printed the
  line (`x:   y` became `x: y`, `[a,b]` became `[a, b]`), kept only the last
  of a repeated key, and dropped `#` comment and blank lines in the header.
  Now each header line whose key Relatum does not know, and each comment or
  blank line, is written back byte for byte where it stood. Known keys are
  written with their current values where each first stood, as before;
  fields the header did not have (`status` and `superseded_by` on a
  supersede, `tags` on an edit) follow the existing lines, as before.
  Notes Relatum creates are written exactly as before.
- **An unknown key is a lint warning, not an error.** `relatum check` exits
  0 for a store whose only problems are unknown keys, `relatum_check`
  answers `ok: true`, and the change notice no longer names a note for an
  unknown key (it names notes that do not load or have lint errors). The
  fix text says the key is kept. Invalid values of known keys (`updated`,
  `tags`, `status`, `source`, ...) are still errors, and the rules for a
  note that does not load are unchanged.
- **MCP Registry.** The release workflow gains the `mcp-registry` job from
  Sigillum: after npm, it waits until npm serves the new version, then
  publishes `server.json` as `io.github.IronAdamant/relatum` with GitHub
  OIDC and a pinned, signature-checked `mcp-publisher`. The npm job
  publishes with the `NPM_TOKEN` secret when it is set, else with trusted
  publishing (OIDC), always with `--provenance`. Release actions use
  `actions/checkout@v5`. `docs/NPM-FIRST-PUBLISH.md` records the one-time
  steps for a package that does not exist on npm yet.
- README: npm install and an `npx` MCP config under Install.
- Tests: `tests/unknown_keys.rs` (load, each rewrite path, lint severity,
  known-key errors), compared as LF.

## 1.6.0 - 2026-12-06

Stamps: an agent can tell from a tool, not from memory, whether a note
changed since it was briefed. Step 4 of the Sigillum wiring
(Sigillum docs/WIRING.md). Relatum still works alone; nothing here needs
Sigillum, Libellus or Mem-Harness to be installed.

- **Embedded Sigillum core.** `src/sigillum_core.rs` is Sigillum 0.2.0's
  core, copied unchanged (SHA-256, the `sha256-c1` canonical form, stamps;
  std only). `tests/sigillum_copy.rs` fails if the copy is not a released
  one (its stamp is checked against `tests/sigillum/core-stamps.txt`) and
  runs every case of Sigillum's `conformance/vectors.json` through this
  repository's JSON reader. No Cargo dependency was added.
- **A note's stamp** is the `sha256-c1` stamp of its whole file, computed
  where the file is already read or written and never stored (SPEC.md
  section 3). `relatum_get` returns `stamp` per note (of the note returned,
  at the end of a supersede chain). `relatum_ls` returns `stamp` per note
  with `include_bodies` only; a plain listing computes none. CLI:
  `relatum get ID --stamp` prints `(stamp: ...)` under the heading; plain
  `get` output is unchanged.
- **`expect` and pinned ids.** `relatum_get` takes `expect` (a stamp, one
  id) and accepts `id@stamp` in `ids` (split on the last `@`; ids never
  contain one). When the note's current stamp differs, the note gains
  `"expected"` and `"changed_since_brief": true`; when it matches, nothing
  is added. A malformed stamp, an unknown scheme or a `sha256` (exact
  bytes) stamp is an error, never a change: for `expect`, a tool error; for
  a pin, an entry in `errors` for that id while the others are read.
  `expect` with several ids, or a pin and an `expect` that differ, is an
  error. CLI: `relatum get ID --expect STAMP` and `relatum get ID@STAMP`
  print `(stamp: ..., unchanged since brief)` or `(changed since brief:
  stamp ..., expected ...)` under the heading (exit 0 either way); a bad
  `--expect` is a usage error (exit 2), a bad pin fails that id (exit 1).
- **Write replies carry refs and stamps.** `relatum_new` (one note, with
  `supersedes`, or `notes`), `relatum_edit`, `relatum_supersede` and
  `relatum_append` replies add `written`: `[{"ref": "relatum:<id>",
  "stamp": "sha256-c1:..."}]`, one per note file written, new notes first,
  then the notes they marked superseded. The other reply fields are
  unchanged. The CLI's write output is unchanged.
- **Briefs may pin notes.** SPEC.md section 4: `Read first:
  net/retry-decision@sha256-c1:...`, and the child protocol (read the pin
  as written; on `changed_since_brief`, work from the version read and tell
  the parent before acting on it). The skill, AGENTS.snippet.md, the brief
  template and the `relatum_get` description say the same.
- **`source` and `source_stamp` are known keys** (written by Libellus's
  promote: `source: libellus:<agent>/<id>`, `source_stamp:` the Libellus
  note's stamp). Lint errors, new classes `bad source` and
  `bad source_stamp`: a `source` that is not `<tool>:<reference>` (tool a
  slug, reference 1 to 200 characters without whitespace), a
  `source_stamp` that is not a Sigillum stamp, or either as a list. The
  note still loads. Edit, supersede and append keep both keys.
- **Recorded outputs.** `tests/fixtures/mcp/tools_list_1.5.0.json` is now
  `tools_list_1.6.0.json` (the `relatum_get` description and its `expect`
  argument; one line in the `relatum_ls` description).
  `tests/fixtures/help/relatum_get_options.txt` adds `--expect` and
  `--stamp`. Initialize instructions and every other help text are
  unchanged. `bench/recorded.txt` is unchanged.
- Tests: `tests/stamps.rs`, `tests/sigillum_copy.rs`; replies compared
  byte for byte in `tests/turn_reduction.rs` now check `written` against
  the files on disk.

## 1.5.1 - 2026-11-29

Relatum no longer uses the old Python implementation (Examen 0.3.0) for
anything. Relatum is the Rust binary; Examen is frozen, unsupported, and
not part of this repository.

- **Removed.** The parity harness (`parity/harness.rs`, the `parity`
  example) that ran Examen side by side with Relatum, its helpers
  (`parity/common.rs`), and from CI: the Python 3.12 set-up, the fetch of the
  `pre-rust-python-legacy` tag, `pip install "mcp==2.3.0"`, the Parity step,
  and the "every row faster than Python" bench gate. `PARITY_PYTHON` is gone.
  CI no longer needs the full git history.
- **What still guards behaviour.** The recorded outputs under
  `tests/fixtures/` (help text, `tools/list`, initialize instructions) and
  the assertions in `tests/*.rs`. New: `tests/mcp_agent.rs`
  `init_creates_a_store_only_where_the_rules_allow` (the `relatum_init`
  path rules the harness used to compare), and `tests/no_legacy.rs`, which
  fails if a workflow, test, example, benchmark or script starts Python for
  the old implementation or names the tag it lived on.
- **What still guards speed.** `bench/bench.rs` (the `bench` example,
  moved from `parity/`) times only the Relatum binaries and fails a row
  over its limit against `bench/recorded.txt`, Relatum 1.5.0's figures on
  the GitHub Actions runners: 3 times the recorded time plus 10 ms, 2 times
  the recorded peak memory plus 4096 KB. CI runs it on all three systems.
  The README table now shows those figures instead of a Python comparison.
- **CLI `relatum new` creates the store.** With no store, `relatum new`
  (also `--batch` and `--supersedes`) creates it where `relatum init` would
  (`SWARMNOTES_DIR`, else `.swarmnotes/` in the working directory), the same
  as the first `relatum_new`, and says so once on stderr:
  `relatum: created store <path> (there was no store; it now also holds
  _shared/report-format)`. Stdout is still only the ids. Before, it
  refused and asked for `relatum init`, kept only to match Examen's CLI.
  The "no store" error of the reading commands now names `relatum new`
  first. Test: `tests/notes.rs`
  `new_creates_the_store_on_first_use_and_says_so_once`.

## 1.5.0 - 2026-11-29

Fixes from a field report (a store used as a working folder for
months, a lint answer too large to return, hand-written notes that stopped
loading without a word, and a lane's decisions file appended to all day).

- **Exclusion.** `.relatumignore` at the store root (one path per line from
  the root, `*` within a name, a trailing `/` for folders only, `#`
  comments, no negation) and a `.not-notes` marker file (its folder and
  everything below is skipped). Names starting with `.` are skipped too.
  Excluded files are invisible to every command, every MCP tool, and lint;
  `get` says a file is excluded and `new` refuses an id under an excluded
  folder. Exact rules: SPEC.md section 1.1.
- **A lint answer that fits.** `relatum_check` returns a summary by default:
  counts by problem class and by folder, two examples of each with the
  cause, what to do about each class ("578 files have no header: if they
  are not notes, add their folders to .relatumignore ..."), and suggested
  `.relatumignore` lines for folders where nothing looks like a note. It
  is at most 4000 bytes whatever the store holds (the field store's full
  answer was 169,784 characters). `full: true` pages every line in the old
  shape; `scope` checks one folder. CLI: `relatum check --summary` and
  `--json`; plain `relatum check` is unchanged.
- **A note that stops loading says so at once.** Before each MCP call the
  server compares note files' size and time with the last call and reads
  only the changed ones; the reply's `note_problems` names each that no
  longer loads ("m6/x-decisions does not load: summary is missing") or
  loads with lint errors. The first call of a session counts notes that do
  not load, once.
- **Lenient read.** `title` stands in for a missing `summary` (lint warns).
  Unknown keys such as `paths` never stop a note from loading; lint still
  reports them, and rewrites keep them.
- **Log kind.** `kind: log` notes are a preamble and dated `## ` sections
  with no word budget. `relatum_append` (CLI `relatum append`) adds a
  section headed `YYYY-MM-DD HH:MMZ <heading>`; `relatum_get` with `last`
  (CLI `get --last N`) returns only the last sections; `relatum_ls` shows a
  log's `last_section`. A log is not a rule. New MCP group `log`.
- **Set-up on first use.** The first `relatum_new` in a project with no
  store creates it where `relatum_init` would and says so in
  `created_store`.
- **`relatum ready [--json]`**: one line with `ready`, `state` (`ready`,
  `missing`, `damaged`), a summary with counts or the first cause, and the
  `fix` to call. `ready` is true whenever a call works now with no set-up
  step.
- Under Mem-Harness (`MEM_HARNESS=1`), hints name tools with
  `MEM_HARNESS_TOOL_PREFIX` and leave out standalone advice (MCP config,
  `SWARMNOTES_DIR`). No hint, description or instruction names a tool that
  is switched off. `relatum_ls`, `relatum_get` and `relatum_check` carry
  `annotations.readOnlyHint`.
- Tool descriptions lead with what an agent asks: `relatum_new` is "a rule
  or decision every agent must follow, cited by id instead of pasted into
  every brief".

Also in 1.5.0: fewer turns per agent. An A/B run counted every tool call as a model turn
that re-reads the conversation: one agent took 7 calls (4 `relatum_new`, 3
`relatum_supersede`) to replace three api notes and add a handoff, and
readers called `relatum_ls` then `relatum_get`.

- `relatum_new` takes `supersedes`, the id of a live note it replaces: the
  new note is written and the old one marked superseded in the same call.
  The result adds `superseded`. A missing, already superseded, or invalid
  old id writes nothing. CLI: `relatum new ... --supersedes OLD` prints the
  id, then `OLD -> NEW`.
- `relatum_new` takes `notes`, a list of notes with the same fields
  (`supersedes` included), in place of one note's fields. Every note is
  checked before any file is written, so one bad note writes none; a write
  that still fails (a race, a full disk) removes the notes already written
  and puts superseded notes back byte for byte. Errors name the item
  (`notes[1]: ...`). The result is `ids` and, when any note superseded
  another, `superseded` (`old`, `new` pairs). CLI: `relatum new --batch
  FILE` (`-` reads stdin) takes the same JSON array.
- `relatum_ls` takes `include_bodies`, and `relatum ls` `--bodies`: each
  listed note's body too, after the usual filters and superseded handling.
  A body is cut at 4000 characters and bodies stop after 40000 in all;
  `truncated: true` (CLI: a `[truncated; ...]` line) marks a cut or left-out
  body, which `get` returns whole.
- `relatum_new` has no `required` list in its input schema, since a call
  sends one note's fields or `notes`; the missing-argument error ends
  `, or notes.` With the 1.5.0 changes below the `tools/list` result is 9548 bytes
  (core only: 5079); 1.4.0 had 7592 (4301).
- Tool descriptions, the initialize instructions, AGENTS.snippet.md, and
  the skill mention `supersedes`, `notes`, and `include_bodies`.
- The parity harness drops the new arguments and `relatum_new`'s
  `required` list from the schema comparison, and the two new lines from
  `relatum new -h`.
## 1.4.0 - 2026-11-11

Fixes from a run on a large Rust workspace.

- Summaries may be up to 200 characters (was 100), for `new`, `edit`, and
  `check` alike. About six lanes lost a retry to the old limit. Longer is
  still an error, never a silent cut, and it now says how long the summary
  is and what the limit is. A summary with a line break is refused too
  (before, it broke the note's frontmatter). The limit is in the
  `relatum_new` and `relatum_edit` input schemas (`maxLength: 200`) and
  descriptions. A store whose summaries run past 100 characters fails
  `check` under Relatum 1.3.0 and Examen.
- `relatum_supersede` with a new note that does not exist says to write it
  with `relatum_new` first (that was the failed supersede after a failed
  new).
- `ls --since` / `relatum_ls` `since`: a bare date now means local
  midnight, the calendar `updated` uses. 1.3.0 read it as UTC midnight, so
  east of UTC `since <today>` was in the future for the first hours of the
  day and returned nothing, and notes from early that day were missed (a
  `since: "2026-11-06"` report from a large Rust workspace, at UTC+11). A
  date-time may now carry `+HH:MM` / `-HH:MM` or no zone (local), seconds
  are optional, and a fraction is ignored. `YYYY-MM-DDTHH:MM:SSZ` reads as
  before.
- `relatum_get` takes `include_superseded`: each returned note also carries
  `superseded`, every note whose supersede chain ends at it (`id`,
  `superseded_by`, `summary`, `body`), oldest first. Handoffs written as
  deltas keep the earlier rounds in reach, whether you ask for the old id
  or the live one. Without it the reply is unchanged.
- Tool descriptions and the initialize instructions say when notes beat
  grep or asking: a handoff note after a context refresh or before you
  stop, an api note for code other agents call. The `relatum_ls` argument
  descriptions lose stray runs of spaces.
- CI and the parity tools read Examen 0.3.0 from the `pre-rust-python-legacy`
  tag; the `python-legacy` branch is gone from GitHub.
- `relatum --version` (and `relatum-mcp`, `swarmnotes`; also `-V`) prints
  the name and version. Help output is unchanged.
- The parity harness drops descriptions and `maxLength` from the
  `tools/list` comparison (Relatum writes its own) and `relatum_get`'s
  `include_superseded` from its schema; CONTRIBUTING.md lists the 1.4.0
  differences.

## 1.3.0 - 2026-11-05

- Agents choose tool groups per project: the first `agent-tools` block in
  the project's AGENTS.md (where `.swarmnotes/` is, else the working
  directory), lines `relatum: tools <list>` / `relatum: disable <list>`.
  Env variables override it per key (`RELATUM_TOOLS` the tools line,
  `RELATUM_DISABLE` the disable line).
- Mistakes in the block never stop the server: the line is ignored and the
  initialize instructions carry one warning line. Env mistakes still exit 2.
- The server advertises `tools.listChanged`, stats AGENTS.md on every
  request, and sends `notifications/tools/list_changed` before the response
  when the exposed tools change, so a mid-session edit applies without a
  restart.
- When an env switch or an AGENTS.md line for relatum is present, the
  initialize instructions end with one line naming the groups on and off
  and how to change them. With neither, the output is byte-identical to
  1.2.0 except `tools.listChanged`, now always `true`.
- A block nested inside another fenced block (a documentation example) is
  text, not config; the README, SPEC, snippet, and skill examples switch
  nothing.
- AGENTS.snippet.md and the skill gain "Choosing groups"; the README a short
  section on the block.

## 1.2.0 - 2026-11-05

- MCP tool groups, per the suite's convention: `core` (`relatum_ls`,
  `relatum_get`, `relatum_new`; always on), `revise` (`relatum_edit`,
  `relatum_supersede`), `lint` (`relatum_check`), `setup`
  (`relatum_init`). `RELATUM_TOOLS` is an allowlist of groups or tools,
  `RELATUM_DISABLE` hides groups or tools after it. A hidden tool is absent
  from `tools/list`, and a call to it returns one line naming the variable
  to change. An unknown name, or disabling `core`, exits 2 at startup with
  one stderr line. The initialize instructions gain one line listing the
  groups on and off when either variable is set. With neither set, the
  MCP output is byte-identical to 1.1.0. The CLI ignores both.

## 1.1.0 - 2026-11-05

- Notes are written whole: a temp file is hard-linked (new) or renamed
  (supersede) into place, so a concurrent reader never sees a torn note.
  On Windows the replace uses POSIX rename semantics, so busy readers no
  longer starve a writer on Rust 1.83.
- MCP tool descriptions drop docstring indentation, tool result text is
  compact JSON, and errors for a missing store, an empty scope, and an
  invalid id say what to call next. The CLI is unchanged.
- The parity harness and benchmark are std-only Rust (`cargo run --example
  parity` / `bench`); the Python scripts are removed.
- README rewritten for newcomers; parity details moved to CONTRIBUTING.md.
- `ls` and `check` read large stores on up to eight threads: on Windows a
  2000-note `ls` or `check` drops from about 150 ms to about 55 ms.
- `ls --limit N`, `--since TIME`, and `--details` (and `relatum_ls` `limit`,
  `since`, `details`): opt-in, default output unchanged.
- `relatum_edit`: a note's author corrects its summary, body, or tags in
  place. Errors for an existing id point to `relatum_edit` and
  `relatum_supersede`.
- MCP argument errors are one line (field, value, expected, how to call
  again) instead of pydantic's report. Intentional difference from Examen.
- The bench's memory row works on Windows and macOS; CI runs the bench on
  all three OSes and checks the table.

## 1.0.1 - 2026-11-04

- npm packages `@iron_adamant/relatum` and five platform packages
  (`linux-x64`, `linux-arm64`, `darwin-x64`, `darwin-arm64`, `windows-x64`).
  The launcher has no npm dependencies. `npx -y @iron_adamant/relatum mcp`
  starts the stdio server.
- `relatum mcp` starts the same stdio server as `relatum-mcp`.
- `server.json` names the server `io.github.IronAdamant/relatum` for the MCP
  Registry.
- The `v*` release workflow still attaches the five archives and
  `SHA256SUMS` to the GitHub Release, then publishes the npm packages. That
  job requires the `NPM_TOKEN` repository secret and fails if it is missing.
  `workflow_dispatch` can publish npm for an existing tag without rebuilding.
- README section "Migrating from Examen (Python)".

## 1.0.0 - 2026-11-04

- Rust port of the Examen 0.3.0 CLI and stdio MCP server. No Cargo crates.
  The note format is unchanged from v0.2 and is treated as stable.
- The crate, the CLI, and the MCP server are named `relatum`. Tools are
  `relatum_init`, `relatum_ls`, `relatum_get`, `relatum_new`,
  `relatum_supersede`, and `relatum_check`. `swarmnotes` remains a CLI alias.
- `.swarmnotes/` and `SWARMNOTES_DIR` are unchanged, so existing stores load
  with no migration. `init` still seeds `author: examen` on
  `_shared/report-format`.
- The Python implementation is the `python-legacy` branch. This tree does
  not publish to crates.io, PyPI, or npm.
- Release workflow on `v*` tags builds linux x64, linux arm64, macOS x64,
  macOS arm64, and Windows x64 binaries with `SHA256SUMS`.

## 0.3.0 - 2026-10-02

- Optional stdio MCP server over the same `.swarmnotes/` files as the CLI.
  Install from GitHub with
  `pip install "examen[mcp] @ git+https://github.com/IronAdamant/Examen"`
  (official MCP Python SDK, Python 3.10+). This project is not published on
  PyPI; that name belongs to a different package. The core `examen` command
  stays zero-dependency.
- `examen_init` creates a store only in the current working directory or at
  `SWARMNOTES_DIR`.
- Tools: `examen_init`, `examen_ls`, `examen_get`, `examen_new`,
  `examen_supersede`, `examen_check`.
- Console script `examen-mcp`, or `python -m examen_mcp`.
- Agent skill and `AGENTS.snippet.md` prefer the MCP tools when a host
  exposes them.

## 0.2.0 - 2026-10-02

- Public CLI: `init`, `new`, `ls`, `get`, `supersede`, `check`.
- `swarmnotes` is an alias of `examen`.
- Pass-by-reference note format ([SPEC.md](SPEC.md)). Notes live in
  `.swarmnotes/`.
- `ls` hides superseded notes unless `--all`. `get` follows `superseded_by`,
  including multi-hop chains.
- Lint fails on broken frontmatter, bad kinds, summaries, tags, dates, empty
  bodies, and supersede chains that do not end on a live note. Bodies over
  300 words warn.
