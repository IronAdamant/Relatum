---
name: relatum
description: Share context with spawned subagents by reference using Relatum (.swarmnotes/ note files). Use when delegating work to subagents, writing briefs, or when the host exposes Relatum MCP tools. Prefer those tools; otherwise use the relatum CLI or the note files.
---

## Relatum: shared notes for spawned agents

This project uses Relatum (`.swarmnotes/`) to share context between agents
by reference. A note is a short markdown file; its ID is its path under
`.swarmnotes/` without `.md` (e.g. `net/retry-decision`).
The storage directory stays `.swarmnotes/`.

**When you spawn agents (parent):**
- Anything more than one child needs (decisions, constraints, conventions,
  context, report format) goes in a note *once*. Don't paste it into briefs.
- Write each brief as:
  ```
  Task: <what to do, 1-2 sentences>
  Read first: <note IDs the child must read>
  Your scope: <directory under .swarmnotes/ the child writes to>
  Done when: <checkable end condition>
  ```
- Always include `_shared/report-format` so reports come back short.
- To pin a note to the version you briefed, write it as `id@stamp`
  (`Read first: net/retry-decision@sha256-c1:...`), the `stamp` that
  `relatum_get` returned. A child then learns if it changed after the brief.
- A running record (a lane's decisions, appended all day) is one `log` note:
  `relatum_append` adds a dated section, and a brief says "read the last
  part of `<id>`" (`relatum_get` with `last: 2`). A log is not a rule.
- Keep working files (briefs, reviews, run output) out of the notes: list
  their folders in `.swarmnotes/.relatumignore` (`m6/scratch/`, `runs-*/`),
  or put an empty `.not-notes` file in the folder.
- Changed your mind? Make a small fix in place (`relatum_edit`). If the
  note is being replaced, write a new one with `supersedes` set to the old
  id. Several notes go in one `relatum_new` call as `notes`.

**When you are spawned (child):**
- Read every note in "Read first" before doing anything else. Pass a
  pinned `id@stamp` to `relatum_get` as it is. If a note comes back with
  `changed_since_brief: true`, it was edited or replaced after your brief:
  work from the version you just read, and tell your parent (or ask, if
  the change conflicts with your task) before acting on it.
- You may list your own scope and `_shared` for sibling findings and failed
  attempts. Don't browse other scopes unless told to.
- Picking work up later? List with `details` and keep the newest
  `modified`; next time pass it as `since` to see only what changed
  (inclusive, to the second, so notes from that same second show again).
- Before your context runs out or your work ends, write a handoff note in
  your scope (state, open items, gotchas), with `supersedes` set to the
  last one. A successor lists your scope with `include_bodies` and reads it
  in the same call; `include_superseded` on
  `relatum_get` returns earlier rounds too. Put what other agents call in
  an `api` note in your scope, and read theirs before asking.
- Record what you learn as `finding` notes and what failed as `attempt` notes
  in your scope. In your report, cite their IDs instead of restating them.
- Only edit notes you wrote. If you disagree with one, write a `finding` and
  flag it in your report.

**Prefer the MCP tools** when this host exposes them. They use the same
`.swarmnotes/` files as the CLI:

```
relatum_ls        scope, kind, tag, include_superseded; limit, since, details, include_bodies
relatum_get       one or more IDs (id@stamp pins one); follows superseded notes; include_superseded; last (logs); expect
relatum_new       id, kind, summary, body, author, tags, supersedes; or notes: [...] (the first creates the store)
relatum_append    id, heading, body (adds a dated section to a log)
relatum_edit      id, author; summary, body, tags (small fix by the author)
relatum_supersede old, new
relatum_check     a short summary of problems; full, offset, limit, scope
relatum_init      create .swarmnotes/ if it is missing (cwd or SWARMNOTES_DIR only)
```

Otherwise use the CLI (`relatum`; `swarmnotes` is the same command):

```
relatum ls [scope] [--kind K] [--tag T] [--all] [--limit N] [--since TIME] [--details] [--bodies]
relatum get ID[@STAMP] [ID...] [--last N] [--expect STAMP] [--stamp]
relatum new ID --kind K --summary "..." --author NAME --body "..." [--supersedes OLD]
relatum new --batch FILE     # JSON array of notes, - for stdin; all or none
relatum append ID --heading "..." --body "..."
relatum supersede OLD NEW
relatum check [--summary] [--json]
relatum ready [--json]
```

Kinds: decision, constraint, convention, context, format (parent);
finding, attempt (child); log (anyone, appended to). Keep a summary to one
line (<= 200 chars) and a body under about 300 words. If it is longer, split
it, or make it a log.

**Choosing groups (MCP).** Relatum's MCP tools come in groups. `core`
(`relatum_ls`, `relatum_get`, `relatum_new`) is always on. Switch off what
this project does not use, and the tool list (and its tokens) shrinks:

| Group | Tools | Turn it off when |
|---|---|---|
| `revise` | `relatum_edit`, `relatum_supersede` | agents only add notes and never correct or replace them |
| `lint` | `relatum_check` | nobody lints the store from a session (CI or a human does) |
| `setup` | `relatum_init` | the store already exists |
| `log` | `relatum_append` | nobody keeps a running log here |

To do that, add a line to the `agent-tools` block in the project's
AGENTS.md (create the block if there is none). The server rereads it on the
next request, no restart:

````markdown
```agent-tools
relatum: disable lint, setup
```
````

`relatum: tools <groups>` lists only what you want instead. A mistake in the
line is reported in the server instructions and the line is ignored.
`RELATUM_TOOLS` / `RELATUM_DISABLE` in the server's env, if set, win.

Without MCP or the CLI: `ls -R .swarmnotes/` is the catalog and
`cat .swarmnotes/<id>.md` is get. To create a note, write a new file with
frontmatter (`kind`, `summary`, `author`, `updated`), but never overwrite an
existing one. The next Relatum tool call names any note file that changed
and no longer loads.
