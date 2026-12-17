# Relatum format - v0.2 notes

Relatum is pass-by-reference for agent context. A parent agent writes a fact
once as a **note**, then hands spawned agents a short **brief** that names note
IDs instead of pasting their text. Children fetch only the notes they are told
to (or that they find relevant in their own scope), and write their findings
back as notes so siblings and the parent can reference them too.

The format is plain markdown files. Any agent that can read and write files can
participate; the `relatum` CLI and the MCP server are conveniences over
the same files. `swarmnotes` is an alias of the same CLI. The store directory
is still `.swarmnotes/`.

## 1. Layout

```
.swarmnotes/
  _shared/                  # swarm-wide notes (conventions, report format)
    report-format.md
    repo-conventions.md
  net/                      # a scope: one subtree of the swarm's work
    retry-decision.md
    no-new-deps.md
    client/                 # scopes nest freely
      timeout-bug.md
```

- The root is the nearest `.swarmnotes/` directory walking up from the working
  directory, or `$SWARMNOTES_DIR` if set.
- The storage directory stays `.swarmnotes/` so existing paths keep working.
  v0.3 does not rename it.
- A **scope** is any directory under the root. Give each branch of a swarm its
  own scope so listings stay small no matter how big the swarm gets.
- `_shared` is reserved for notes every agent in the swarm may need.

### 1.1 What is not a note (Relatum 1.5.0)

Every command, the MCP tools, and lint skip these, with everything below
them. An excluded file is not a note: `get` says it is excluded, `new`
refuses an id under it, `ls` and `check` never see it.

- A file or folder whose name starts with `.` (the store root itself
  excepted).
- A folder that directly holds an entry named `.not-notes` (any content,
  usually empty). The marker in the store root is ignored.
- A path matching a line of `.relatumignore` at the store root:
  - UTF-8 (a BOM is dropped); each line trimmed of spaces and tabs; blank
    lines and lines starting with `#` are skipped.
  - No negation: a line starting with `!` is skipped and lint warns.
  - `\` is read as `/`; one leading `/` is dropped. A trailing `/` means the
    line matches folders only.
  - The line is a path from the store root, split on `/`, and is compared
    with paths of exactly that many segments (it is anchored: `scratch`
    never matches `m6/scratch`; write `*/scratch/` for one level down).
  - Within a segment `*` matches any run of characters; everything else is
    literal and case-sensitive. There is no `**`, `?` or `[...]`.
  - Names are compared as on disk, extension included (`m6/x.md`,
    `m6/*.md`). An empty segment, `.` or `..` makes the line invalid
    (skipped, lint warns).
  - The file is read again on every call.

```
# .swarmnotes/.relatumignore
m6/leverage-*/
m5/lead/reviews/
drafts/*.md
```

## 2. Note IDs

A note's ID is its path relative to the root, without `.md`:

```
.swarmnotes/net/retry-decision.md   ->   net/retry-decision
```

- Segments match `_?[a-z0-9][a-z0-9-]*`, joined by `/`.
- The slug should say what the note is about. `net/retry-decision` in a brief
  is already informative before anyone fetches it.
- IDs are created exclusively: if the file exists, pick another name. Never
  overwrite a note to "create" it.
- The CLI and the MCP server publish each write whole: they write a temp
  file beside the note (its name does not end in `.md`), then hard-link it
  into place for a new note or rename it over the note for `supersede`. A
  concurrent reader sees the old note or the new one, never a partial file.
- A write of several notes (`new --batch`, `relatum_new` with `notes`), or
  of a note that supersedes another (`--supersedes`, `supersedes`), is all
  or none. Every note is checked first: kind, summary, body, tags, id, that
  the id is free and unique in the call, and that each superseded note
  exists, is live, and is named once. Then the new notes are created and
  the old ones marked. If a write still fails, the notes the call created
  are removed and the old notes are put back byte for byte. Each file is
  published whole as above; a reader between two of those writes can see a
  new note before its old note is marked.

## 3. Note file

```markdown
---
kind: decision
summary: Retries use exponential backoff with jitter, max 4 attempts.
author: parent
updated: 2026-10-03
tags: [net, retry]
---

Use exponential backoff (base 200ms, factor 2, full jitter), max 4 attempts.
Retry only on connection errors and 502/503/504. Never retry POST unless the
request carries an idempotency key.

Why: the upstream rate-limits bursts; linear backoff caused thundering herds.
```

Frontmatter is a flat subset of YAML: `key: value` lines, with lists written
inline as `[a, b]`. A `#` comment line is allowed. Fields:

| field           | required | meaning                                                         |
|-----------------|----------|-----------------------------------------------------------------|
| `kind`          | yes      | one of the kinds below                                          |
| `summary`       | yes      | one line, <= 200 chars; shown in listings                        |
| `author`        | no       | who wrote it (`parent`, or the agent's name)                    |
| `updated`       | no       | ISO date (`YYYY-MM-DD`) of last edit                            |
| `tags`          | no       | inline list of slugs, for filtering                             |
| `status`        | no       | `active` (default), `draft`, or `superseded`                    |
| `superseded_by` | no       | ID of the replacing note; required when `status: superseded`    |
| `source`        | no       | where the note came from: a `<tool>:<reference>` pointer (1.6.0) |
| `source_stamp`  | no       | the Sigillum stamp of the source when it was copied (1.6.0)      |

Duplicate keys and a `superseded_by` on a note that is not `superseded`
are lint errors. Unknown keys are lint warnings (1.7.0; errors before):
see the compatibility rule below. Tag slugs match `[a-z0-9][a-z0-9-]*`.

`source` and `source_stamp` are written by another tool that copies a note
into the store, such as Libellus's promote (`source: libellus:main/retry-q`,
`source_stamp: sha256-c1:...`, the Libellus note's stamp at promotion).
Relatum never writes them itself and keeps them when it rewrites a note.
`source` is `<tool>:<reference>`: the tool a slug (`[a-z0-9][a-z0-9-]*`),
then `:`, then 1 to 200 characters with no whitespace. `source_stamp` is a
whole Sigillum stamp (`<scheme>:<64 hex>`, a scheme Sigillum defines). A
value that is not, or a list, is a lint error; the note still loads.

### Stamps (1.6.0)

A note's **stamp** is the Sigillum `sha256-c1` stamp of its whole file
(frontmatter and body): `sha256-c1:<64 hex>`. It is computed whenever a tool
reads or writes the file and never stored in it, so the file is the only
truth and an edit by hand changes the stamp like any other. `sha256-c1`
(Sigillum SPEC.md, frozen) ignores a byte order mark, CR LF versus LF, and
trailing spaces and blank lines; every other change, `updated` included,
gives a new stamp. Relatum embeds Velum's core subset (`src/velum/crypto.rs`
and `src/velum/stamp.rs`, copied unchanged from Velum and verified by
`velum embed-check` and the conformance vectors in `tests/velum_copy.rs`)
rather than taking a dependency.

A note's **ref** is `relatum:<id>`, the pointer other tools use for it
(`libellus:<agent>/<id>`, `file:<path>`, ...).

Since 1.5.0, reading is lenient so a hand-written note with a usable header
still loads, while lint still reports it:

- `title` stands in for `summary` when `summary` is missing, blank, or a
  list and `title` is a non-empty value. Lint warns ("title read as
  summary"). When `summary` is usable, `title` is an unknown key.
- Unknown keys are ignored when reading and never stop a note from
  loading. See the compatibility rule below.

**Compatibility rule (1.7.0).** Several tools write the same note files
(Sigillum docs/WIRING.md), so every tool keeps the frontmatter fields it
does not recognise. When Relatum rewrites a note (edit, supersede, append,
`new` with `supersedes`), each header line whose key it does not know is
written back byte for byte, in its place, and so are `#` comment lines and
blank lines; a repeated unknown key keeps every line. Known keys are
written as `key: value` with their current values where each first stood;
a field the header did not have (`status` and `superseded_by` on a
supersede, `tags` on an edit) follows the existing lines. Lint reports an
unknown key as a warning, never an error. An invalid value of a known key
stays an error, and still stops the note from loading where the rules
below say so.

A note file **does not load** (the brief calls it damaged) when it is not
UTF-8, has no `---` header or an unclosed one, has a header line without
`:`, has no `kind` (missing, empty, or a list), has neither a usable
`summary` nor a usable `title`, has a `status` other than `active`,
`draft`, `superseded`, or has `status: superseded` without a valid
`superseded_by` id (or `superseded_by` set on a note that is not
superseded). Every other lint problem leaves the note loading.

### Kinds

| kind         | written by | holds                                                       |
|--------------|------------|-------------------------------------------------------------|
| `decision`   | parent     | a choice already made, and why - so children don't relitigate it |
| `constraint` | parent     | something that must / must not be done                      |
| `convention` | parent     | how things are done here (style, layout, commands)          |
| `context`    | parent     | background a child needs but can't cheaply rediscover       |
| `format`     | parent     | how output should be shaped (e.g. the report format)        |
| `finding`    | child      | something learned while working                             |
| `attempt`    | child      | an approach tried that failed, and why                      |
| `log`        | anyone     | a running record appended to many times (1.5.0)              |

### Logs

A `log` note is a preamble followed by dated sections. It has no word
budget and may be created with an empty body.

- A section starts at a body line beginning with `## ` at column 0, outside
  a fenced code block (a line starting with three backticks or `~~~` opens a
  fence; the next line starting with the same three characters closes it).
  It runs to the next such line. Text before the first section is the
  preamble.
- `relatum append ID --heading H` (`relatum_append`) adds
  `## YYYY-MM-DD HH:MMZ H` (UTC) and the body at the end and sets
  `updated`. It refuses a body line that would start a section (use `###`).
  Concurrent appends are serialised by a lock file `.<name>.md.lock` beside
  the note; a lock older than ten seconds is taken over.
- `relatum get ID --last N` and `relatum_get` with `last: N` return only the
  last N sections; `relatum_get` adds `sections` (an integer count) for a log,
  `available_sections` (an array of slugs) for `#section` anchors, and
  `relatum_ls` adds `last_section` (the newest heading).
- The first `append` to a missing note id creates the `kind: log` note (and
  store, if needed) automatically.
- A log is not a rule: briefs may name it and its last heading.

### Amendments

A newer note may carry `amends: <older id>` (via `relatum new --amends`,
`relatum_new`, `relatum edit --amends`, or `relatum_edit`). Writing it adds
`amended_by: <new id>` (or an inline list when amended more than once) to the
older note in the same call. Amending an `immutable: true` note is refused.
`relatum get` and `relatum_get` of the older note display
`amended by <id>: <its summary>` at the top (and return an `amended_by` array
in MCP output). `relatum check` flags dangling amendments as errors.

### Size

A note is a fact, not a document. Keep the body under ~300 words. If it grows
past that, split it into several notes. A note that's too big just moves the
token waste from the brief into the fetch. `relatum check` warns past 300 words
and does not fail the command for length alone.

## 4. Briefs

A brief is the spawn prompt: per-child instructions that **reference** notes.
It is not stored; it's whatever the parent passes when spawning.

```
Task: add retry logic to the HTTP client in src/net/client.py.
Read first: _shared/report-format, _shared/repo-conventions, net/retry-decision, net/no-new-deps
Your scope: net/client  (write findings/attempts here)
Done when: tests/net/ passes and retries are covered by a new test.
```

Rules for a brief:

1. **Task** - what to do, in a sentence or two. This is the only part that's
   unique to the child.
2. **Read first** - the exact note IDs the child must read. The parent decides
   relevance; children don't have to guess. An ID may be **pinned** to the
   version the parent briefed by appending `@<stamp>` (1.6.0; see below).
3. **Your scope** - where the child writes notes, and the subtree it may
   browse for sibling findings.
4. **Done when** - a checkable end condition.

Never paste a note's body into a brief. If the text is worth sending to more
than one child, it's worth making it a note.

### Pinned notes (1.6.0)

```
Read first: _shared/report-format, net/retry-decision@sha256-c1:9f2c...e41a
```

The stamp is the one `relatum_get` (or `relatum get ID --stamp`) returned
when the parent read the note, or the `stamp` a write returned. IDs never
contain `@`, so a reader splits on the last `@`. Pin the notes whose exact
content the task depends on (a decision, an api); a note the child should
read as it is when it starts needs no pin.

The child reads a pinned ID as written: `relatum_get` with
`ids: ["net/retry-decision@sha256-c1:..."]` (or the ID plus `expect`, for
one ID; or `relatum get ID@STAMP`, or `relatum get ID --expect STAMP`).
The note is returned as usual, with its current `stamp`. If that differs
from the pin, the reply also carries `"expected": "<the pin>"` and
`"changed_since_brief": true` (the CLI prints `(changed since brief: stamp
..., expected ...)` under the heading). That means the note was edited or
replaced after the brief was written: the child works from what it just
read, not from what the brief assumed, and before acting on the change it
tells the parent (in its report, or by asking first when the change
conflicts with its task).

Superseded notes: `get` still follows `superseded_by`, and the stamp
compared is the stamp of the note actually returned, at the end of the
chain; `chain` (`(superseded: ...)` in the CLI) shows it was followed. A
pin taken before the note was superseded therefore reports a change; a pin
taken from a `get` of the old ID after the supersede is the live note's
stamp and does not.

A malformed pin or `expect`, an unknown scheme, or a `sha256` (exact
bytes) stamp is an error, never a change: a note's stamp is always
`sha256-c1`. Upper-case hex reads the same as lower case. `expect` applies
to exactly one ID; giving `id@stamp` and a different `expect` is an error.

## 5. Protocol

### Parent

- Write a note for anything more than one child needs, or anything you'll
  need to restate later.
- Name the required note IDs in every brief.
- Give each child (or group of children) a scope.
- Changed your mind? Make a small correction by editing the note in place and
  bumping `updated` (`relatum_edit` over MCP). If the note is being replaced, write a new note and mark
  the old one `status: superseded` with `superseded_by` (`relatum supersede OLD NEW`,
  or `relatum new NEW ... --supersedes OLD` to do both at once).
- Read children's reports. Fetch the note IDs they cite only when you need the
  details.

### Child

- Read every note named in **Read first** before starting. Read a pinned ID
  (`id@stamp`) as written; if the reply says `changed_since_brief`, work
  from the version you just read and tell your parent before acting on the
  change (section 4).
- You may list your own scope (and `_shared`) to find sibling findings and
  failed attempts. Don't browse other scopes unless the brief says to.
- Write what you learn as `finding` notes and what failed as `attempt` notes
  in your scope. Your final report cites their IDs instead of restating them.
- Only edit notes you authored. If you disagree with a parent note, write a
  `finding` and say so in your report.
- If a note you were given is superseded, follow `superseded_by`. `relatum get`
  follows the chain, including multiple hops, and stops on a note that is not
  superseded.

## 6. Lifecycle

Whether `.swarmnotes/` is committed is up to the project. A common split:
commit `_shared/` (durable conventions), gitignore task scopes (ephemeral
swarm state), and delete a scope when its work is merged.

## 7. Lint

`relatum check` reads every `*.md` note under the root that is not excluded
(section 1.1). `relatum check --summary` prints, and `relatum check --json`
and `relatum_check` return, a bounded summary instead of every line: `ok`,
`notes`, `damaged` (notes that do not load), `errors`, `warnings`,
`classes` (up to 12, errors first by count: `class`, `severity`, `count`,
`fix` saying what to do, up to two `examples` with `id` and `cause`),
`folders` (up to 8, by errors), and `ignore_suggestions` (up to five
`.relatumignore` lines for the shallowest folders where no file loads with
a known kind and a valid id; numbered siblings become one `name-*/` line).
It is at most 4000 bytes of compact JSON. `relatum_check` with `full: true`
returns `ok`, `errors`, `warnings` (the CLI lines) a page at a time
(`limit`, default 100); `total`, `offset` and `next_offset` appear when the
page does not hold everything. `scope` checks one folder.

Errors (exit 1). `ls` still hides superseded notes unless `--all`, and this
list is what v0.2 treats as a hard failure:

- id segments that do not match the id grammar, or a file that is not UTF-8
- missing or unclosed frontmatter; a frontmatter line that is not `key: value`
- duplicate frontmatter keys
- `kind` missing or not one of the kinds above
- `summary` missing or longer than 200 characters (100 before Relatum 1.4.0)
- empty body (allowed for a `log`)
- `status` not `active`, `draft`, or `superseded`
- `superseded` without `superseded_by`, a target that is not a valid id, a
  missing target, a cycle, a chain that does not end on a live note, or a
  chain longer than 32 hops
- `superseded_by` set when `status` is not `superseded`
- `tags` that are not an inline list of slugs
- `updated` that is not a real `YYYY-MM-DD` date
- empty `author` when the key is present
- `source` that is not a `<tool>:<reference>` pointer, or `source_stamp`
  that is not a Sigillum stamp (1.6.0)

Warnings (printed, exit 0 when there are no errors):

- body over 300 words (not for a `log`)
- missing `author`
- missing `updated`
- `title` read as the summary
- an unknown frontmatter key (an error before 1.7.0)
- a `.relatumignore` line that is not a pattern

`relatum ls` hides `superseded` notes unless `--all`. With `--all`, a
superseded row is marked `[-> <id>]`. Drafts are marked `[draft]`.
Opt-in, and absent from the default output: `--limit N` prints at most N
rows and then `... K more (...)`; `--since TIME` keeps notes whose file
was modified at or after TIME (every write sets it, so this is "written or
changed since"; it is inclusive at one-second resolution, so a note written
in the same second as TIME is listed again rather than missed). TIME is a
date `YYYY-MM-DD`, meaning local midnight (the calendar `updated` uses),
or a date-time `YYYY-MM-DDTHH:MM[:SS[.frac]]` followed by `Z`, `+HH:MM`,
`-HH:MM`, or nothing for local time (Relatum 1.3.0 read a bare date as
UTC midnight);
`--details` appends `by <author>` and `at <modified>`; `--bodies` prints
each note as `get` does (heading `## <id> (<kind>) - <summary>` with the
marks and details, then the body), separated by blank lines. A body is cut
at 4000 characters, and once 40000 characters of bodies are printed the
rest of the notes show only their heading; a cut or missing body is
followed by a `[truncated; ...]` line naming the `get` that prints it. The
caps apply after `--limit`, in listing order.
The note format has no creation time; `updated` is the date of the last
edit. `relatum_ls` takes the same `limit`, `since`, and `details`; it
reports left-out rows as `more` and adds `author`, `updated`, and
`modified` per note. Its `include_bodies` adds `body` per note under the
same caps, and `truncated: true` on a note whose body was cut or left out.
`relatum get` prints the live note at the end of the chain and the path it
followed; with `--stamp`, or an expected stamp (`--expect STAMP` or
`ID@STAMP`), one more line under the heading gives the stamp and whether it
matched (section 4). `relatum_get` returns the same note with `chain`
(the ids it followed) and `stamp` (section 3), plus `expected` and
`changed_since_brief: true` when an expected stamp differs (section 4);
with `include_superseded` each note also carries `superseded`,
every note whose chain ends at it (`id`, `superseded_by`, `summary`,
`body`), oldest first, so a handoff written as a delta keeps the earlier
rounds in reach. `relatum_ls` with `include_bodies` adds `stamp` per note
(the whole file's, even when the body shown is cut); without it, no stamp
is computed.

## 8. Versioning

Relatum 1.0.0 keeps the v0.2 note format. The CLI and the MCP server are a
Rust program with no Cargo dependencies. It is not published to crates.io
or PyPI. The names `examen` on those indexes belong to unrelated projects.
npm packages are `@iron_adamant/relatum` and `@iron_adamant/relatum-<os>-<arch>`.

Tools: `relatum_init`, `relatum_ls`, `relatum_get`, `relatum_new`,
`relatum_edit`, `relatum_supersede`, `relatum_check`, `relatum_append`.
Since 1.6.0 every write reply (`relatum_new`, also with `supersedes` or
`notes`; `relatum_edit`; `relatum_supersede`; `relatum_append`) carries
`written`: one `{"ref": "relatum:<id>", "stamp": "sha256-c1:..."}` per
note file the call wrote, in the order written (new notes, then the notes
they marked superseded; `relatum_supersede` writes only the old note). The
stamp is of the text written, the same a `get` right after returns.
The first `relatum_new` with no store creates it where `relatum_init` would
and returns `created_store`; the CLI's `relatum new` (also `--batch` and
`--supersedes`) does the same and says so in one stderr line (1.5.1). Before each tool call the server compares the
size and time of every note file with the previous call and reads the ones
that changed; the reply carries `note_problems` (or, for an error, a
`Note problems:` line) naming each that does not load or loads with lint
errors, at most five. The first call of a session names the count of notes
that do not load, once. `relatum ready [--json]` prints one line:
`tool`, `version`, `ready`, `state` (`ready`, `missing` (the first
`relatum_new` creates it, so `ready` is true), `damaged` (notes that load
are still served, so `ready` is true; the summary names the first cause)),
`summary`, `fix`, `signers_file` (`<os-account-home>/.config/sigillum/allowed_signers`
ignoring `HOME`/`USERPROFILE`, or null), `signers_file_state` (`present`,
`missing`, or `unusable: <why>`), and `verifier` (absolute path of the system
`ssh-keygen`, or null). `relatum_get` accepts `ids` (array, JSON-array string,
or single id string) as well as `id`, cleans `.md`/path prefixes with a
warning, returns found notes alongside missing ones with hints in `errors`,
and shows `amended by` banners at the top. `relatum_ls` returns `why_empty`
beside any empty `notes` list. `relatum_edit` is the
in-place correction of section 5: it replaces a live note's summary, body,
tags, or `amends` and sets `updated` to today, and refuses unless `author` matches
the note's author (a note with no author takes the editor's). A superseded
note cannot be edited; replacing a note is a new note plus
`relatum_supersede`, and the errors say so. `relatum_init` only creates a store in
the current working directory or at `SWARMNOTES_DIR`. A tool result is a
JSON object in `structuredContent.result`, repeated as compact JSON text.
A tool error names the next step: with no store, write the first note with
`relatum_new` (it creates the store), or call `relatum_init`, or set
`SWARMNOTES_DIR`; for an invalid id, the id grammar above; for a
`relatum_supersede` whose new note does not exist, write it with
`relatum_new` first. `relatum_new` takes `supersedes` (the id of a live
note it replaces) and returns `superseded`; `amends` (the id of an older note
it amends) and returns `amended`; or `notes`, a list of objects
with the same fields (`id`, `kind`, `summary`, `body`, `author`, `tags`,
`supersedes`, `amends`) in place of one note's fields, returning `ids` and, when any
note superseded or amended another, `superseded` / `amended` (`old`, `new` pairs). Sending both
is an argument error, as is an item with an unknown field. An error names
the item (`notes[1]: ...`) and says nothing was written. `relatum new
--batch FILE` (`-` reads stdin) takes the same JSON array and prints each
id, and `<old> -> <new>` after a note that superseded another; with
`--batch`, the id and the other flags are not allowed. When `relatum_new` or
`relatum new` receives a summary over 200 characters or with line breaks, it
fits the summary to one line of at most 200 characters with a warning and puts
the full text as the first paragraph of the body so nothing is lost.
`relatum_edit` and `relatum check` still enforce the 200-character single-line
summary limit.

### Immutable Notes & Honest Threat Model

Notes with `immutable: true` reject autonomous edits, supersedes, amends, and
appends across all MCP calls and plain CLI calls. Unlocking via CLI (`edit`,
`supersede`, `append`) requires `--sig <file.sig>` signed under namespace
`relatum-unlock` (default) over the replay-proof payload:

```text
relatum-unlock-v1
action: <edit|supersede|append>
id: <note id>
before: <current sha256-c1 stamp>
after: <exact new sha256-c1 stamp>
```

Verification reads only the account's user-level signers file
(`<os-account-home>/.config/sigillum/allowed_signers`, regular file; symlinks
and Windows NTFS junctions/reparse points on the file or any ancestor directory
up to `<os-account-home>` are rejected; `HOME` and `USERPROFILE` ignored) and
invokes the system `ssh-keygen` by absolute path with a cleared environment
(`SystemRoot` and `ProgramData` derived from `GetSystemDirectoryW` on Windows;
plain non-`\\?\` paths). `PATH`, `SIGILLUM_BIN`, and per-project
`allowed_signers` files are never read. Unlock signature files must contain a
single clean `-----BEGIN SSH SIGNATURE-----` / `-----END SSH SIGNATURE-----`
armor block with no trailing text or extra blocks. After each verified unlock
write, the SHA-256 digest of its canonical base64 body is recorded under a
`<store>/.unlock-used.lock` lock in `<store>/.unlock-used`, rejecting replay
even after reverting a note to an earlier stamp (`V1 -> V2 -> V1`). `relatum check` fails (exit 1) when an
immutable note's `.sig` sidecar fails verification or the signers file is
missing/unusable.

**Threat-model boundary:** An agent with shell access can still modify files
directly on disk, remove `.sig` sidecars or `.unlock-used`, or run another
binary. The lock holds against every call through the installed `relatum` /
`relatum-mcp` binaries regardless of arguments, environment variables, or
store contents; the host harness's protected-files gate is what guards the
signers file and immutable note files from direct shell writes.

An argument of the
wrong type, or a missing one, is a one-line error starting `invalid
arguments: ` that names the field, the value received when short, what
was expected, and how to call again.

The server's tools are in groups: `core` (`relatum_ls`, `relatum_get`,
`relatum_new`, always on), `revise` (`relatum_edit`, `relatum_supersede`),
`lint` (`relatum_check`), `setup` (`relatum_init`), and `log`
(`relatum_append`). `RELATUM_TOOLS` (an
allowlist) and `RELATUM_DISABLE` (applied after it) take comma-separated
group or tool names; they hide tools from `tools/list` and make calls to
them return one line naming the variable to change. An unknown name, or
disabling `core`, stops the server with exit code 2. They do not affect the
CLI or the files. An agent chooses groups per project in the project's
AGENTS.md (the directory holding the store, else the working directory): the
first fenced block tagged `agent-tools`, with lines `relatum: tools <list>`
and `relatum: disable <list>` (commas or spaces, `#` comments; lines for
other tools are ignored). Per key, `RELATUM_TOOLS` beats the `tools` line
and `RELATUM_DISABLE` beats the `disable` line. A bad line is ignored and
reported as a warning in the initialize instructions; it never stops the
server. The server advertises `tools.listChanged`, stats AGENTS.md on every
request, and sends `notifications/tools/list_changed` before its response
when the exposed tools change. A block nested inside another fenced block
is text (a documentation example), not config. With no switch and no
lines for `relatum`, the output is unchanged except for `tools.listChanged`;
otherwise the instructions end with one line naming the groups that are on.

`.swarmnotes/` and `$SWARMNOTES_DIR` stay, so a store written by Examen 0.3.0
or by the earlier SwarmNotes files loads with no migration. v0.2 made
structural frontmatter, tags, dates, empty bodies, and supersede chains into
lint errors, and `get` / `supersede` refuse a chain that does not end on a
live note. 1.0.0 treats that format as stable.
