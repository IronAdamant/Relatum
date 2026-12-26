//! Note commands shared by the CLI and the MCP tools.

use crate::clock;
use crate::error::{NoteError, NoteResult};
use crate::grammar::{self, KINDS, SUMMARY_MAX};
use crate::meta::{self, MetaVal, Note};
use crate::pystr::py_repr;
use crate::stamp;
use crate::store;
use std::path::Path;

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Row {
    pub id: String,
    pub kind: String,
    pub summary: String,
    pub status: String,
    pub superseded_by: Option<String>,
    /// For a log: the heading of its last section.
    pub last_section: Option<String>,
    /// Filled only when `LsQuery::details` is set.
    pub details: Option<Details>,
    /// Filled only when `LsQuery::bodies` is set: the body, cut to fit the
    /// caps below, or `None` once the total cap is spent.
    pub body: Option<String>,
    /// The body was cut or left out; `get` returns it whole.
    pub truncated: bool,
    /// Filled only when `LsQuery::bodies` is set: the note's stamp (the
    /// `sha256-c1` stamp of the whole file, whatever the body cut).
    pub stamp: Option<String>,
    /// Optional routing triggers (`use_for`) from frontmatter.
    pub use_for: Option<Vec<String>>,
    /// Optional negative triggers (`do_not_use_for`) from frontmatter.
    pub do_not_use_for: Option<Vec<String>>,
    /// Optional routing redirect target(s) (`route_to`) from frontmatter.
    pub route_to: Option<Vec<String>>,
    /// True when the note sets `immutable: true`.
    pub immutable: bool,
    /// Optional amending note ids (`amended_by`) from frontmatter.
    pub amended_by: Option<Vec<String>>,
    /// Optional validated DomainPack tier (`1..=4`) from frontmatter.
    pub tier: Option<u8>,
}

/// `ls` with bodies returns at most this many characters of one body. The
/// lint budget is 300 words, about 2000 characters.
pub const LS_BODY_MAX: usize = 4000;
/// ... and at most this many characters of bodies in all. Notes past it are
/// listed without a body.
pub const LS_BODIES_TOTAL: usize = 40000;

/// Who wrote a note and when, for `ls` with details.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Details {
    pub author: Option<String>,
    pub updated: Option<String>,
    /// File modification time, `YYYY-MM-DDTHH:MM:SSZ`.
    pub modified: String,
}

/// `ls` arguments beyond scope/kind/tag/all. The defaults list exactly
/// what `list_notes` lists.
#[derive(Debug, Clone, Default)]
pub struct LsQuery {
    pub scope: String,
    pub kind: Option<String>,
    pub tag: Option<String>,
    pub include_superseded: bool,
    /// Only notes whose file changed at or after this many seconds since
    /// the Unix epoch (UTC).
    pub since: Option<i64>,
    /// At most this many rows; the rest are counted in `Listing::more`.
    pub limit: Option<usize>,
    pub details: bool,
    /// Also return each listed note's body, within `LS_BODY_MAX` and
    /// `LS_BODIES_TOTAL`.
    pub bodies: bool,
    /// A scope that is not a folder is an empty listing that says why (or,
    /// when it names a note, that note alone) instead of an error.
    pub lenient_scope: bool,
}

pub struct Listing {
    pub rows: Vec<Row>,
    /// Matching notes left out by `limit`.
    pub more: usize,
    /// One sentence when `rows` is empty: what was read and which filter
    /// left nothing.
    pub why_empty: Option<String>,
    /// The scope named a note, not a folder: `rows` is that note alone.
    pub scope_is_note: bool,
    /// Non-fatal warnings (e.g. skipped unreadable/non-UTF-8 note files).
    pub warnings: Vec<String>,
}

/// `rule` (or `rules`) as a kind filter: the three kinds a brief treats as
/// rules every agent follows.
pub const RULE_KINDS: &[&str] = &["constraint", "convention", "decision"];

/// The kinds a `kind` filter keeps: the kind itself, or the rule kinds for
/// `rule`. An error for anything else.
pub fn kind_filter(kind: &str) -> NoteResult<&[&'static str]> {
    if kind == "rule" || kind == "rules" {
        return Ok(RULE_KINDS);
    }
    match KINDS.iter().position(|known| *known == kind) {
        Some(at) => Ok(&KINDS[at..=at]),
        None => Err(NoteError::new(format!(
            "kind must be one of: {} (or rule, for decision, constraint and convention)",
            grammar::joined(KINDS)
        ))),
    }
}

/// `--since` / `since`: a local date, or a date-time with or without a zone
/// (see `clock::parse_since`).
pub fn parse_since(text: &str) -> NoteResult<i64> {
    clock::parse_since(text).ok_or_else(|| {
        NoteError::new(format!(
            "since must be a date like 2026-11-06 (from local midnight) or a time like \
             2026-11-06T09:30:00Z or 2026-11-06T09:30:00+11:00 (no zone means local), not {}",
            py_repr(text)
        ))
    })
}

pub fn parse_tags(tags: Option<TagsIn>) -> NoteResult<Vec<String>> {
    let Some(tags) = tags else {
        return Ok(Vec::new());
    };
    let items = match tags {
        TagsIn::Csv(text) => text
            .split(',')
            .map(str::trim)
            .filter(|part| !part.is_empty())
            .map(str::to_string)
            .collect(),
        TagsIn::List(parts) => {
            let mut items = Vec::new();
            for part in parts {
                if part.trim().is_empty() {
                    return Err(NoteError::new("invalid tags"));
                }
                items.push(part.trim().to_string());
            }
            items
        }
    };
    let bad: Vec<_> = items
        .iter()
        .filter(|item| !grammar::valid_tag(item))
        .cloned()
        .collect();
    if !bad.is_empty() {
        return Err(NoteError::new(format!("invalid tags: {}", bad.join(", "))));
    }
    Ok(items)
}

#[derive(Debug)]
pub enum TagsIn {
    Csv(String),
    List(Vec<String>),
}

/// Validate a scalar author value: single line, non-empty, not `[...]` list syntax.
pub fn checked_author(author: &str) -> NoteResult<&str> {
    if author.contains(['\n', '\r']) {
        return Err(NoteError::new("author must be one line"));
    }
    let author = author.trim();
    if author.is_empty() {
        return Err(NoteError::new("empty author"));
    }
    if author.starts_with('[') && author.ends_with(']') {
        return Err(NoteError::new(
            "author cannot be wrapped in [...] (brackets denote an inline frontmatter list)",
        ));
    }
    Ok(author)
}

/// The summary `new` and `edit` write: trimmed, one line, at most
/// `SUMMARY_MAX` characters, not `[...]` list syntax. The error gives the
/// length and the limit so one retry is enough.
pub fn checked_summary(summary: &str) -> NoteResult<&str> {
    let summary = summary.trim();
    if summary.is_empty() {
        return Err(NoteError::new("missing summary"));
    }
    if summary.contains(['\n', '\r']) {
        return Err(NoteError::new(
            "summary must be one line; put the detail in the body",
        ));
    }
    if summary.starts_with('[') && summary.ends_with(']') {
        return Err(NoteError::new(
            "summary cannot be wrapped in [...] (brackets denote an inline frontmatter list)",
        ));
    }
    let len = summary.chars().count();
    if len > SUMMARY_MAX {
        return Err(NoteError::new(format!(
            "summary is {len} characters; the limit is {SUMMARY_MAX}. Shorten it and put the detail in the body"
        )));
    }
    Ok(summary)
}

/// A summary made to fit for a new note, so a long one never costs the
/// writer the note: `summary` is one line of at most `SUMMARY_MAX`
/// characters, and when the text given was longer or had several lines,
/// `whole` is all of it (it becomes the first paragraph of the body) and
/// `why` says what was done.
pub struct Fitted {
    pub summary: String,
    pub whole: Option<String>,
    pub why: Option<String>,
}

pub fn fit_summary(summary: &str) -> NoteResult<Fitted> {
    let normalized = summary.replace("\r\n", "\n").replace('\r', "\n");
    let whole = normalized.trim();
    if whole.is_empty() {
        return Err(NoteError::new("missing summary"));
    }
    let lines = whole.lines().filter(|line| !line.trim().is_empty()).count();
    let first = whole
        .lines()
        .map(str::trim)
        .find(|line| !line.is_empty())
        .unwrap_or(whole);
    let len = first.chars().count();
    if first.starts_with('[') && first.ends_with(']') {
        return Err(NoteError::new(
            "summary cannot be wrapped in [...] (brackets denote an inline frontmatter list)",
        ));
    }
    if lines == 1 && len <= SUMMARY_MAX {
        return Ok(Fitted {
            summary: first.to_string(),
            whole: None,
            why: None,
        });
    }
    let fitted = if len <= SUMMARY_MAX {
        first.to_string()
    } else {
        // Cut at the last space that leaves room for the dots.
        let head: String = first.chars().take(SUMMARY_MAX - 3).collect();
        let cut = match head.rfind(char::is_whitespace) {
            Some(at) if at > SUMMARY_MAX / 2 => head[..at].trim_end(),
            _ => head.as_str(),
        };
        format!("{cut}...")
    };
    let what = if lines > 1 {
        format!("summary had {lines} lines (it must be one): its first line is the summary")
    } else {
        format!("summary was {len} characters (the limit is {SUMMARY_MAX}): it was cut at a word")
    };
    Ok(Fitted {
        summary: fitted,
        whole: Some(whole.to_string()),
        why: Some(format!(
            "{what}, and the whole text is the first paragraph of the body"
        )),
    })
}

pub fn add_note(
    root: &Path,
    note_id: &str,
    kind: &str,
    summary: &str,
    body: &str,
    author: Option<&str>,
    tags: Option<TagsIn>,
) -> NoteResult<String> {
    let item = NewNote {
        id: note_id.to_string(),
        kind: kind.to_string(),
        summary: summary.to_string(),
        body: body.to_string(),
        author: author.map(str::to_string),
        tags,
        supersedes: None,
        amends: None,
        tier: None,
        immutable: false,
    };
    let mut added = add_notes(root, vec![item], false)?;
    Ok(added.remove(0).id)
}

/// The checks `new` makes before it writes, in the order it makes them.
/// The second value is what it changed to make the note fit, if anything.
fn prepare_note(
    kind: &str,
    summary: &str,
    body: &str,
    author: Option<&str>,
    tags: Option<TagsIn>,
    tier: Option<u8>,
    immutable: bool,
) -> NoteResult<(Note, Vec<String>)> {
    if !KINDS.contains(&kind) {
        let rule = if kind == "rule" || kind == "rules" {
            "; a rule is a decision, a constraint or a convention"
        } else {
            ""
        };
        return Err(NoteError::new(format!(
            "kind must be one of: {}{rule}",
            grammar::joined(KINDS)
        )));
    }
    let fitted = fit_summary(summary)?;
    let mut warnings = Vec::new();
    let body = match &fitted.whole {
        Some(whole) => {
            warnings.extend(fitted.why.clone());
            format!("{whole}\n\n{}", body.trim_start_matches('\n'))
        }
        None => body.to_string(),
    };
    let summary = fitted.summary.as_str();
    // A log may start empty: its sections come from append.
    if body.trim().is_empty() && kind != grammar::LOG_KIND {
        return Err(NoteError::new(
            "empty body (pass --body or pipe text on stdin)",
        ));
    }
    let mut fields = vec![
        ("kind".into(), MetaVal::Str(kind.to_string())),
        ("summary".into(), MetaVal::Str(summary.to_string())),
    ];
    if let Some(author) = author {
        let author = checked_author(author)?;
        fields.push(("author".into(), MetaVal::Str(author.to_string())));
    }
    fields.push(("updated".into(), MetaVal::Str(clock::today())));
    if let Some(t) = tier {
        crate::cleanroom::Tier::from_u8(t)
            .ok_or_else(|| NoteError::new(crate::cleanroom::invalid_tier_message()))?;
        fields.push(("tier".into(), MetaVal::Str(t.to_string())));
    }
    if immutable {
        fields.push(("immutable".into(), MetaVal::Str("true".to_string())));
    }
    let parsed = parse_tags(tags)?;
    if !parsed.is_empty() {
        fields.push(("tags".into(), MetaVal::List(parsed)));
    }
    Ok((
        Note {
            fields,
            body,
            header: None,
        },
        warnings,
    ))
}

/// One note for `add_notes`: the fields of `new`, plus the live note it
/// replaces, if any.
pub struct NewNote {
    pub id: String,
    pub kind: String,
    pub summary: String,
    pub body: String,
    pub author: Option<String>,
    pub tags: Option<TagsIn>,
    pub supersedes: Option<String>,
    pub amends: Option<String>,
    pub tier: Option<u8>,
    pub immutable: bool,
}

/// What `add_notes` wrote: each new id, and any old id it superseded or amended.
pub struct Added {
    pub id: String,
    pub superseded: Option<String>,
    /// The new note's stamp.
    pub stamp: String,
    /// The superseded note's stamp after it was marked.
    pub superseded_stamp: Option<String>,
    /// The older note amended by this note, if any.
    pub amended: Option<String>,
    /// The amended note's stamp after `amended_by` was written.
    pub amended_stamp: Option<String>,
    /// What was changed to make the note fit (a long summary cut), one
    /// sentence each. Nothing the caller wrote is left out of the note.
    pub warnings: Vec<String>,
}

/// A note `add_notes` will write, checked.
struct Planned {
    id: String,
    path: std::path::PathBuf,
    note: Note,
    warnings: Vec<String>,
    /// The note it supersedes: id, path, the file's bytes as they were,
    /// and the rewritten text.
    old: Option<(String, std::path::PathBuf, Vec<u8>, String)>,
    /// The note it amends: id, path, the file's bytes as they were,
    /// and the rewritten text.
    amended: Option<(String, std::path::PathBuf, Vec<u8>, String)>,
}

/// Write one or more notes, each optionally superseding a live note, all or
/// nothing. Every note is checked before any file is written; if a write
/// still fails (a race, a full disk), the notes this call created are
/// removed and the notes it marked superseded are put back. With `batch`,
/// an error names the failing item as `notes[i]: `.
pub fn add_notes(root: &Path, notes: Vec<NewNote>, batch: bool) -> NoteResult<Vec<Added>> {
    if notes.is_empty() {
        return Err(NoteError::new("notes is empty; pass at least one note"));
    }
    let at = |index: usize, err: NoteError| {
        if batch {
            NoteError::new(format!("notes[{index}]: {}", err.message))
        } else {
            err
        }
    };
    let mut plan: Vec<Planned> = Vec::new();
    for (index, item) in notes.into_iter().enumerate() {
        let (mut note, warnings) = prepare_note(
            &item.kind,
            &item.summary,
            &item.body,
            item.author.as_deref(),
            item.tags,
            item.tier,
            item.immutable,
        )
        .map_err(|err| at(index, err))?;
        let (eff_root, path) =
            store::resolve_write_path(root, &item.id).map_err(|err| at(index, err))?;
        crate::cleanroom::validate_note_cleanroom(&eff_root, &note)
            .map_err(|msg| at(index, NoteError::new(msg)))?;
        if let Some(why) = store::excluded_id(&eff_root, &item.id) {
            return Err(at(
                index,
                NoteError::new(format!(
                    "{} would not be a note: its path is excluded ({why}). Pick an id outside the \
                     excluded folders, or change {}",
                    item.id,
                    crate::exclude::IGNORE_FILE
                )),
            ));
        }
        if plan.iter().any(|done| done.id == item.id) {
            return Err(at(
                index,
                NoteError::new(format!("{} appears twice in this call", item.id)),
            ));
        }
        if std::fs::symlink_metadata(&path).is_ok() {
            if crate::store_guard::is_regular_file(&path) {
                if let Ok(existing) = meta::read_note_text(&path) {
                    if meta::parse(&existing).is_immutable() {
                        return Err(at(index, crate::sig::immutable_refusal(&item.id)));
                    }
                }
            }
            return Err(at(
                index,
                NoteError::new(format!(
                    "note already exists: {} (pick another id)",
                    item.id
                )),
            ));
        }
        let old = match item
            .supersedes
            .map(|old| old.trim().to_string())
            .filter(|old| !old.is_empty())
        {
            None => None,
            Some(old) => {
                Some(plan_supersede(root, &old, &item.id, &plan).map_err(|err| at(index, err))?)
            }
        };
        let amended = match item
            .amends
            .map(|target| target.trim().to_string())
            .filter(|target| !target.is_empty())
        {
            None => None,
            Some(target) => {
                if old.as_ref().is_some_and(|(old_id, ..)| old_id == &target) {
                    return Err(at(
                        index,
                        NoteError::new(format!(
                            "amends: a note cannot both supersede and amend {target}"
                        )),
                    ));
                }
                if plan
                    .iter()
                    .any(|done| done.old.as_ref().is_some_and(|(seen, ..)| seen == &target))
                {
                    return Err(at(
                        index,
                        NoteError::new(format!(
                            "amends: {target} is superseded by another note in this call"
                        )),
                    ));
                }
                let prev_after = plan.iter().rev().find_map(|done| {
                    done.amended
                        .as_ref()
                        .filter(|(seen, ..)| seen == &target)
                        .map(|(.., after)| after.as_str())
                });
                let planned = crate::amend::plan_target_amend(root, &target, &item.id, prev_after)
                    .map_err(|err| at(index, err))?;
                crate::amend::add_id_field(&mut note, "amends", &target);
                Some(planned)
            }
        };
        plan.push(Planned {
            id: item.id,
            path,
            note,
            warnings,
            old,
            amended,
        });
    }
    let mut created: Vec<&Path> = Vec::new();
    let mut new_dirs: Vec<std::path::PathBuf> = Vec::new();
    for (index, item) in plan.iter().enumerate() {
        missing_dirs(root, &item.path, &mut new_dirs);
        if let Err(err) = store::create(root, &item.id, &item.note) {
            undo(&created, &[], &new_dirs);
            return Err(at(index, err));
        }
        created.push(&item.path);
    }
    let mut marked: Vec<(&Path, &[u8])> = Vec::new();
    for (index, item) in plan.iter().enumerate() {
        if let Some((old_id, old_path, before, after)) = &item.old {
            if let Err(err) = meta::write_note_file(old_path, after) {
                undo(&created, &marked, &new_dirs);
                return Err(at(
                    index,
                    NoteError::new(format!("could not supersede {old_id}: {err}")),
                ));
            }
            marked.push((old_path, before));
        }
        if let Some((target_id, target_path, before, after)) = &item.amended {
            if let Err(err) = meta::write_note_file(target_path, after) {
                undo(&created, &marked, &new_dirs);
                return Err(at(
                    index,
                    NoteError::new(format!("could not amend {target_id}: {err}")),
                ));
            }
            if !marked.iter().any(|(p, _)| *p == target_path.as_path()) {
                marked.push((target_path, before));
            }
        }
    }
    Ok(plan
        .into_iter()
        .map(|item| Added {
            stamp: stamp::of_text(&meta::render(&item.note)),
            superseded_stamp: item.old.as_ref().map(|(.., after)| stamp::of_text(after)),
            amended_stamp: item
                .amended
                .as_ref()
                .map(|(.., after)| stamp::of_text(after)),
            warnings: item.warnings,
            id: item.id,
            superseded: item.old.map(|(old, ..)| old),
            amended: item.amended.map(|(target, ..)| target),
        })
        .collect())
}

/// Check that `old` can be superseded by the note `new` about to be
/// written, and render the old note as it will be.
fn plan_supersede(
    root: &Path,
    old: &str,
    new: &str,
    plan: &[Planned],
) -> NoteResult<(String, std::path::PathBuf, Vec<u8>, String)> {
    let fail = |message: String| NoteError::new(format!("supersedes: {message}"));
    if old == new {
        return Err(fail("a note cannot supersede itself".to_string()));
    }
    let (_, path) = store::resolve_read_path(root, old).map_err(|err| fail(err.message))?;
    if !path.is_file() {
        return Err(fail(format!("no such note: {old}")));
    }
    if plan
        .iter()
        .any(|item| item.old.as_ref().is_some_and(|(seen, ..)| seen == old))
    {
        return Err(fail(format!(
            "{old} is superseded by another note in this call"
        )));
    }
    if plan
        .iter()
        .any(|item| item.amended.as_ref().is_some_and(|(seen, ..)| seen == old))
    {
        return Err(fail(format!(
            "{old} is amended by another note in this call"
        )));
    }
    let before = std::fs::read(&path).map_err(|err| fail(err.to_string()))?;
    let mut note = meta::parse(&meta::read_note_text(&path).map_err(|err| fail(err.message))?);
    if note.is_immutable() {
        return Err(crate::sig::immutable_refusal(old));
    }
    if note.get_str("status") == Some("superseded") {
        let next = note.get_str("superseded_by").unwrap_or("?");
        return Err(fail(format!(
            "{old} is already superseded by {next}; supersede the live note instead"
        )));
    }
    note.set("status", MetaVal::Str("superseded".into()));
    note.set("superseded_by", MetaVal::Str(new.to_string()));
    note.set("updated", MetaVal::Str(clock::today()));
    Ok((old.to_string(), path, before, meta::render(&note)))
}

/// Directories between `root` and `path` that do not exist yet, outermost
/// first, so a rolled-back call leaves no empty scope behind.
fn missing_dirs(root: &Path, path: &Path, out: &mut Vec<std::path::PathBuf>) {
    let mut dirs = Vec::new();
    let mut cursor = path.parent();
    while let Some(dir) = cursor {
        if dir == root || dir.is_dir() {
            break;
        }
        dirs.push(dir.to_path_buf());
        cursor = dir.parent();
    }
    for dir in dirs.into_iter().rev() {
        if !out.contains(&dir) {
            out.push(dir);
        }
    }
}

/// Roll back a failed `add_notes`: restore the old notes, remove the new
/// ones, then the directories created for them (only while empty).
fn undo(created: &[&Path], marked: &[(&Path, &[u8])], new_dirs: &[std::path::PathBuf]) {
    for (path, before) in marked.iter().rev() {
        let _ = meta::write_note_bytes(path, before);
    }
    for path in created.iter().rev() {
        let _ = std::fs::remove_file(path);
    }
    for dir in new_dirs.iter().rev() {
        let _ = std::fs::remove_dir(dir);
    }
}

pub fn list_notes(
    root: &Path,
    scope: &str,
    kind: Option<&str>,
    tag: Option<&str>,
    include_superseded: bool,
) -> NoteResult<Vec<Row>> {
    let query = LsQuery {
        scope: scope.to_string(),
        kind: kind.map(str::to_string),
        tag: tag.map(str::to_string),
        include_superseded,
        ..LsQuery::default()
    };
    Ok(list_notes_with(root, &query)?.rows)
}

pub fn list_notes_with(root: &Path, query: &LsQuery) -> NoteResult<Listing> {
    let kinds = query.kind.as_deref().map(kind_filter).transpose()?;
    let tag = query.tag.as_deref();
    if let Some(tag) = tag {
        if !grammar::valid_tag(tag) {
            return Err(NoteError::new(format!("invalid tag: {tag}")));
        }
    }
    if query.limit == Some(0) {
        return Err(NoteError::new("limit must be at least 1"));
    }
    let scope = query.scope.trim_matches('/');
    if !scope.is_empty() {
        crate::store_guard::ensure_confined(root, &store::scope_dir(root, scope))?;
    }
    let timed = query.since.is_some() || query.details;
    let mut scope_is_note = false;
    let mut found = if !query.lenient_scope || store::scope_exists(root, scope) {
        store::walk_notes(root, scope, timed)?
    } else if let Some(entry) = store::try_find_note(root, scope, timed)? {
        // The scope names a note: list that note, and say so.
        scope_is_note = true;
        vec![entry]
    } else {
        return Ok(Listing {
            rows: Vec::new(),
            more: 0,
            why_empty: Some(no_such_scope(root, scope)),
            scope_is_note: false,
            warnings: Vec::new(),
        });
    };
    // How many notes each filter left, for the sentence an empty answer gives.
    let in_scope = found.len();
    if let Some(since) = query.since {
        // Filter on the walk's timestamps, before any note is opened.
        found.retain(|note| note.modified.map(clock::epoch_secs).unwrap_or(0) >= since);
    }
    let after_since = found.len();
    let (mut live, mut of_kind) = (0, 0);
    let paths: Vec<&Path> = found.iter().map(|note| note.path.as_path()).collect();
    let texts = meta::read_note_texts(&paths);
    let mut rows = Vec::new();
    let mut warnings = Vec::new();
    for (entry, text) in found.iter().zip(texts) {
        let text = match text {
            Ok(t) => t,
            Err(err) => {
                warnings.push(format!(
                    "skipped unreadable note {}: {}",
                    entry.id, err.message
                ));
                continue;
            }
        };
        let note = meta::parse(&text);
        let status = note.get_str("status").unwrap_or("active").to_string();
        if status == "superseded" && !query.include_superseded {
            continue;
        }
        live += 1;
        if let Some(kinds) = kinds {
            if !note
                .get_str("kind")
                .is_some_and(|kind| kinds.contains(&kind))
            {
                continue;
            }
        }
        of_kind += 1;
        if let Some(tag) = tag {
            match note.get("tags") {
                Some(MetaVal::List(tags)) if tags.iter().any(|item| item == tag) => {}
                _ => continue,
            }
        }
        let superseded_by = if status == "superseded" {
            Some(note.get_str("superseded_by").unwrap_or("?").to_string())
        } else {
            None
        };
        let details = query.details.then(|| Details {
            author: note
                .get_str("author")
                .filter(|a| !a.is_empty())
                .map(str::to_string),
            updated: note
                .get_str("updated")
                .filter(|u| !u.is_empty())
                .map(str::to_string),
            modified: clock::format_utc(entry.modified.map(clock::epoch_secs).unwrap_or(0)),
        });
        rows.push(Row {
            id: entry.id.clone(),
            kind: note.get_str("kind").unwrap_or("?").to_string(),
            summary: note.summary().to_string(),
            status,
            superseded_by,
            last_section: if note.get_str("kind") == Some(grammar::LOG_KIND) {
                crate::log::last_heading(&note.body)
            } else {
                None
            },
            details,
            body: query
                .bodies
                .then(|| note.body.trim_end_matches('\n').to_string()),
            truncated: false,
            stamp: query.bodies.then(|| stamp::of_text(&text)),
            use_for: note.list_field("use_for"),
            do_not_use_for: note.list_field("do_not_use_for"),
            route_to: note.list_field("route_to"),
            immutable: note.is_immutable(),
            amended_by: {
                let ids = crate::amend::ids_of(&note, "amended_by");
                (!ids.is_empty()).then_some(ids)
            },
            tier: note.tier(),
        });
    }
    let why_empty = rows.is_empty().then(|| {
        let place = if scope.is_empty() {
            "the store".to_string()
        } else {
            scope.to_string()
        };
        if in_scope == 0 {
            match store::excluded_scope(root, scope) {
                Some(why) => {
                    format!("{place} is excluded from notes ({why}), so nothing in it is a note")
                }
                None => format!("{place} holds no notes"),
            }
        } else if after_since == 0 {
            format!(
                "{place} holds {in_scope} notes; none changed at or after the time given in since"
            )
        } else if live == 0 && !warnings.is_empty() {
            format!(
                "{place} holds {after_since} notes here and none could be read; run check for details"
            )
        } else if live == 0 {
            format!(
                "{place} holds {after_since} notes here and all are superseded; \
                 include_superseded (--all) lists them"
            )
        } else if of_kind == 0 {
            format!(
                "{place} holds {live} live notes; none has kind {}",
                query.kind.as_deref().unwrap_or("?")
            )
        } else {
            format!(
                "{place} holds {of_kind} matching notes; none has the tag {}",
                tag.unwrap_or("?")
            )
        }
    });
    let mut more = 0;
    if let Some(limit) = query.limit {
        more = rows.len().saturating_sub(limit);
        rows.truncate(limit);
    }
    if query.bodies {
        cap_bodies(&mut rows);
    }
    Ok(Listing {
        rows,
        more,
        why_empty,
        scope_is_note,
        warnings,
    })
}

/// Why a scope that is not a folder lists nothing, in one sentence: what the
/// store holds instead, and what would put notes there.
fn no_such_scope(root: &Path, scope: &str) -> String {
    let ids: Vec<String> = store::iter_notes(root, "")
        .map(|found| found.into_iter().map(|(id, _)| id).collect())
        .unwrap_or_default();
    let mut tops: Vec<&str> = ids
        .iter()
        .filter_map(|id| id.split_once('/').map(|(top, _)| top))
        .collect();
    tops.dedup();
    let holds = if tops.is_empty() {
        format!("the store holds {} notes", ids.len())
    } else {
        let shown: Vec<&str> = tops.iter().take(8).copied().collect();
        let more = if tops.len() > shown.len() {
            ", ..."
        } else {
            ""
        };
        format!(
            "the store holds {} notes under {}{more}",
            ids.len(),
            shown.join(", ")
        )
    };
    if let Some(why) = store::excluded_scope(root, scope) {
        return format!(
            "{scope} is excluded from notes ({why}), so nothing in it is a note; {holds}"
        );
    }
    if grammar::valid_id(scope) {
        format!(
            "there is no folder {scope} yet ({holds}); a note written with an id like {scope}/<slug> creates it"
        )
    } else {
        format!("there is no folder {scope} ({holds}); list with no scope to see every note")
    }
}

/// What to add to `no such note: <id>`: the ids it was most likely meant to
/// be, or that it names a folder. `None` when nothing in the store is close.
pub fn missing_note_hint(root: &Path, id: &str) -> Option<String> {
    let ids: Vec<String> = store::iter_notes(root, "")
        .ok()?
        .into_iter()
        .map(|(id, _)| id)
        .collect();
    let below = format!("{id}/");
    let inside = ids.iter().filter(|other| other.starts_with(&below)).count();
    if inside > 0 {
        return Some(format!(
            "{id} is a folder of {inside} notes, not a note; list it as a scope to see their ids"
        ));
    }
    let (parent, name) = id.rsplit_once('/').unwrap_or(("", id));
    let mut close: Vec<(usize, &String)> = ids
        .iter()
        .filter_map(|other| {
            let (other_parent, other_name) = other.rsplit_once('/').unwrap_or(("", other));
            let apart = grammar::edit_distance(name, other_name);
            let score = if other_name == name {
                0
            } else if other_parent == parent && apart <= 2.max(name.chars().count() / 4) {
                apart
            } else if other_parent == parent
                && (other_name.starts_with(name) || name.starts_with(other_name))
            {
                4
            } else {
                return None;
            };
            Some((score, other))
        })
        .collect();
    close.sort();
    if close.is_empty() {
        return None;
    }
    let shown: Vec<&str> = close.iter().take(3).map(|(_, id)| id.as_str()).collect();
    Some(format!("closest: {}", shown.join(", ")))
}

/// Cut each body to `LS_BODY_MAX` characters, then drop bodies once
/// `LS_BODIES_TOTAL` characters have been returned, in listing order.
fn cap_bodies(rows: &mut [Row]) {
    let mut left = LS_BODIES_TOTAL;
    for row in rows {
        let Some(body) = row.body.take() else {
            continue;
        };
        let len = body.chars().count();
        let room = LS_BODY_MAX.min(left);
        if room == 0 {
            row.truncated = true;
            continue;
        }
        if len > room {
            row.body = Some(body.chars().take(room).collect());
            row.truncated = true;
            left -= room;
        } else {
            row.body = Some(body);
            left -= len;
        }
    }
}

pub struct Resolved {
    pub final_id: String,
    pub note: Note,
    pub chain: Vec<String>,
    /// The final note's file text, for its stamp.
    pub text: String,
    /// Notes that amend the final note (`amended_by`), with their summaries.
    pub amended_by: Vec<crate::amend::AmendmentRef>,
}

impl Resolved {
    /// The stamp of the note at the end of the chain (the note returned):
    /// the `sha256-c1` stamp of its whole file. Computed, never stored.
    pub fn stamp(&self) -> String {
        stamp::of_text(&self.text)
    }
}

pub fn resolve(root: &Path, note_id: &str) -> NoteResult<Resolved> {
    let mut chain = vec![note_id.to_string()];
    let mut text = store::load_text(root, note_id)?;
    let mut note = meta::parse(&text);
    while note.get_str("status") == Some("superseded") {
        let nxt = match note.get("superseded_by") {
            Some(MetaVal::Str(text)) if !text.is_empty() => text.clone(),
            Some(MetaVal::List(items)) if !items.is_empty() => {
                return Err(NoteError::new(format!(
                    "invalid superseded_by: {}",
                    crate::pystr::py_list(items)
                )));
            }
            _ => {
                if chain.len() == 1 {
                    return Err(NoteError::new("superseded but no superseded_by"));
                }
                return Err(NoteError::new(format!(
                    "supersede chain ends at {} with no superseded_by",
                    chain.last().map(String::as_str).unwrap_or(note_id)
                )));
            }
        };
        if !grammar::valid_id(&nxt) {
            return Err(NoteError::new(format!(
                "invalid superseded_by: {}",
                py_repr(&nxt)
            )));
        }
        if chain.iter().any(|seen| seen == &nxt) {
            let mut shown = chain.clone();
            shown.push(nxt);
            return Err(NoteError::new(format!(
                "supersede cycle: {}",
                shown.join(" -> ")
            )));
        }
        if chain.len() >= grammar::MAX_SUPERSEDE_HOPS {
            return Err(NoteError::new(format!(
                "supersede chain longer than {}",
                grammar::MAX_SUPERSEDE_HOPS
            )));
        }
        chain.push(nxt.clone());
        text = store::load_text(root, &nxt)?;
        note = meta::parse(&text);
    }
    if note.get("superseded_by").is_some_and(meta_truthy) {
        return Err(NoteError::new(
            "superseded_by set but status is not superseded",
        ));
    }
    let final_id = chain.last().cloned().unwrap_or_else(|| note_id.to_string());
    let amended_by = crate::amend::resolve_amendments(root, &note);
    Ok(Resolved {
        final_id,
        note,
        chain,
        text,
        amended_by,
    })
}

/// A superseded note in the history of a live one.
pub struct Replaced {
    pub id: String,
    pub superseded_by: String,
    pub note: Note,
}

/// For each live id, every superseded note whose `superseded_by` chain ends
/// there, oldest first (farthest from the live note, then by id). This is
/// the content `get` skips when it follows a chain, and the notes a live
/// note replaced when it is fetched by its own id. One walk of the store;
/// notes that do not read or parse are left to `check`.
pub fn replaced_notes(root: &Path, live: &[&str]) -> NoteResult<Vec<Vec<Replaced>>> {
    let found = store::walk_notes(root, "", false)?;
    let paths: Vec<&Path> = found.iter().map(|entry| entry.path.as_path()).collect();
    let mut superseded = std::collections::HashMap::new();
    for (entry, text) in found.iter().zip(meta::read_note_texts(&paths)) {
        let Ok(text) = text else { continue };
        let note = meta::parse(&text);
        if note.get_str("status") != Some("superseded") {
            continue;
        }
        if let Some(next) = note
            .get_str("superseded_by")
            .filter(|next| !next.is_empty())
        {
            superseded.insert(entry.id.clone(), (next.to_string(), note));
        }
    }
    let mut out: Vec<Vec<(usize, Replaced)>> = live.iter().map(|_| Vec::new()).collect();
    for (id, (next, note)) in &superseded {
        // Follow the chain to the first note that is not superseded.
        let mut end = next.as_str();
        let mut hops = 1;
        while let Some((after, _)) = superseded.get(end) {
            if hops >= grammar::MAX_SUPERSEDE_HOPS || after == id {
                break;
            }
            end = after;
            hops += 1;
        }
        for (slot, live_id) in out.iter_mut().zip(live) {
            if end == *live_id {
                slot.push((
                    hops,
                    Replaced {
                        id: id.clone(),
                        superseded_by: next.clone(),
                        note: note.clone(),
                    },
                ));
            }
        }
    }
    Ok(out
        .into_iter()
        .map(|mut slot| {
            slot.sort_by(|a, b| b.0.cmp(&a.0).then_with(|| a.1.id.cmp(&b.1.id)));
            slot.into_iter().map(|(_, replaced)| replaced).collect()
        })
        .collect())
}

fn meta_truthy(value: &MetaVal) -> bool {
    match value {
        MetaVal::Str(text) => !text.is_empty(),
        MetaVal::List(items) => !items.is_empty(),
    }
}

/// Changes `edit_note` may make. `None` leaves a field as it is.
#[derive(Debug, Default)]
pub struct NoteEdit {
    pub summary: Option<String>,
    pub body: Option<String>,
    /// An empty list removes the tags.
    pub tags: Option<Vec<String>>,
    /// Id of an older note this note amends; writes `amended_by` on it too.
    pub amends: Option<String>,
}

/// Output of `edit_note_detailed`.
#[derive(Debug)]
pub struct Edited {
    pub updated: String,
    pub stamp: String,
    /// `(target_id, target_new_stamp)` when `amends` updated an older note.
    pub amended: Option<(String, String)>,
}

/// A small correction in place (SPEC section 5): new summary, body, tags, or
/// amends and today's `updated`. Only the note's author may edit it, and only
/// while it is live. Replacing a note is `supersede`. Returns the date
/// written to `updated` and the note's new stamp.
pub fn edit_note(
    root: &Path,
    note_id: &str,
    author: &str,
    change: NoteEdit,
) -> NoteResult<(String, String)> {
    edit_note_with_unlock(root, note_id, author, change, None)
}

/// `edit_note` with optional CLI detached-signature unlock for `immutable: true` notes.
pub fn edit_note_with_unlock(
    root: &Path,
    note_id: &str,
    author: &str,
    change: NoteEdit,
    unlock: Option<&crate::sig::Unlock<'_>>,
) -> NoteResult<(String, String)> {
    let edited = edit_note_detailed(root, note_id, author, change, unlock)?;
    Ok((edited.updated, edited.stamp))
}

/// `edit_note_with_unlock`, also returning any older note updated via `amends`.
pub fn edit_note_detailed(
    root: &Path,
    note_id: &str,
    author: &str,
    change: NoteEdit,
    unlock: Option<&crate::sig::Unlock<'_>>,
) -> NoteResult<Edited> {
    edit_note_with_policy(
        root,
        note_id,
        author,
        change,
        unlock,
        &crate::sig::VerifyPolicy::system(),
    )
}

/// `edit_note_detailed` with an explicit `VerifyPolicy` for library callers
/// (tests); CLI/MCP always use `VerifyPolicy::system()`.
pub fn edit_note_with_policy(
    root: &Path,
    note_id: &str,
    author: &str,
    change: NoteEdit,
    unlock: Option<&crate::sig::Unlock<'_>>,
    policy: &crate::sig::VerifyPolicy<'_>,
) -> NoteResult<Edited> {
    if change.summary.as_deref().is_some_and(|s| s.contains('\0'))
        || change.body.as_deref().is_some_and(|b| b.contains('\0'))
        || change
            .tags
            .as_ref()
            .is_some_and(|ts| ts.iter().any(|t| t.contains('\0')))
    {
        return Err(NoteError::new("note content must not contain NUL bytes"));
    }
    let author = checked_author(author)?;
    let amends = change.amends.filter(|target| !target.trim().is_empty());
    if change.summary.is_none()
        && change.body.is_none()
        && change.tags.is_none()
        && amends.is_none()
    {
        return Err(NoteError::new(
            "nothing to change: pass summary, body, tags, or amends",
        ));
    }
    let (eff_root, path) = store::resolve_read_path(root, note_id)?;
    let before_text = store::load_text(root, note_id)?;
    let before_stamp = stamp::of_text(&before_text);
    let mut note = meta::parse(&before_text);
    let is_immutable = note.is_immutable();
    if is_immutable && unlock.is_none() {
        return Err(crate::sig::immutable_refusal(note_id));
    }
    if note.get_str("status") == Some("superseded") {
        let next = note.get_str("superseded_by").unwrap_or("?");
        return Err(NoteError::new(format!(
            "{note_id} is superseded by {next}; edit the live note {next} instead"
        )));
    }
    match note.get_str("author").map(str::trim) {
        Some(owner) if !owner.is_empty() && owner != author => {
            return Err(NoteError::new(format!(
                "{note_id} was written by {owner}, not {author}; only its author edits it in place"
            )));
        }
        Some(owner) if !owner.is_empty() => {}
        _ => note.set("author", MetaVal::Str(author.to_string())),
    }
    let planned_amend = match amends {
        None => None,
        Some(target) => {
            let target = target.trim().to_string();
            let planned = crate::amend::plan_target_amend(root, &target, note_id, None)?;
            crate::amend::add_id_field(&mut note, "amends", &target);
            Some(planned)
        }
    };
    if let Some(summary) = change.summary {
        let summary = checked_summary(&summary)?;
        note.set("summary", MetaVal::Str(summary.to_string()));
    }
    if let Some(body) = change.body {
        if body.trim().is_empty() {
            return Err(NoteError::new("empty body"));
        }
        note.body = body;
    }
    if let Some(tags) = change.tags {
        let tags = parse_tags(Some(TagsIn::List(tags)))?;
        if tags.is_empty() {
            note.fields.retain(|(key, _)| key != "tags");
        } else {
            note.set("tags", MetaVal::List(tags));
        }
    }
    let today = clock::today();
    note.set("updated", MetaVal::Str(today.clone()));
    crate::cleanroom::validate_note_cleanroom(&eff_root, &note).map_err(NoteError::new)?;
    let text = meta::render(&note);
    let after_stamp = stamp::of_text(&text);
    let verified = crate::sig::check_immutable_write_with(
        &eff_root,
        note_id,
        "edit",
        &before_stamp,
        &after_stamp,
        is_immutable,
        unlock,
        policy,
    )?;
    let before_self = std::fs::read(&path).map_err(|err| NoteError::new(err.to_string()))?;
    meta::write_note_file(&path, &text).map_err(|err| NoteError::new(err.to_string()))?;
    let amended = match planned_amend {
        None => None,
        Some((target_id, target_path, _, target_after)) => {
            if let Err(err) = meta::write_note_file(&target_path, &target_after) {
                let _ = meta::write_note_bytes(&path, &before_self);
                return Err(NoteError::new(format!(
                    "could not amend {target_id}: {err}"
                )));
            }
            Some((target_id, stamp::of_text(&target_after)))
        }
    };
    crate::sig::record_consumed_unlock(&eff_root, verified.as_ref())?;
    Ok(Edited {
        updated: today,
        stamp: after_stamp,
        amended,
    })
}

pub fn supersede_note(root: &Path, old: &str, new: &str) -> NoteResult<(String, String)> {
    supersede_note_stamped(root, old, new).map(|(old, new, _)| (old, new))
}

/// `supersede_note`, also returning the old note's stamp after it was
/// marked (the only file it writes).
pub fn supersede_note_stamped(
    root: &Path,
    old: &str,
    new: &str,
) -> NoteResult<(String, String, String)> {
    supersede_note_with_unlock(root, old, new, None)
}

/// `supersede_note_stamped` with optional CLI detached-signature unlock for
/// `immutable: true` notes.
pub fn supersede_note_with_unlock(
    root: &Path,
    old: &str,
    new: &str,
    unlock: Option<&crate::sig::Unlock<'_>>,
) -> NoteResult<(String, String, String)> {
    supersede_note_with_policy(root, old, new, unlock, &crate::sig::VerifyPolicy::system())
}

/// `supersede_note_with_unlock` with an explicit `VerifyPolicy` for library
/// callers (tests); CLI/MCP always use `VerifyPolicy::system()`.
pub fn supersede_note_with_policy(
    root: &Path,
    old: &str,
    new: &str,
    unlock: Option<&crate::sig::Unlock<'_>>,
    policy: &crate::sig::VerifyPolicy<'_>,
) -> NoteResult<(String, String, String)> {
    if old == new {
        return Err(NoteError::new("a note cannot supersede itself"));
    }
    let (eff_root, path) = store::resolve_read_path(root, old)?;
    let before_text = store::load_text(root, old)?;
    let before_stamp = stamp::of_text(&before_text);
    let mut note = meta::parse(&before_text);
    let is_immutable = note.is_immutable();
    if is_immutable && unlock.is_none() {
        return Err(crate::sig::immutable_refusal(old));
    }
    let resolved = resolve(root, new)?;
    if resolved.chain.iter().any(|id| id == old) {
        let mut shown = vec![old.to_string()];
        shown.extend(resolved.chain);
        return Err(NoteError::new(format!(
            "supersede cycle: {}",
            shown.join(" -> ")
        )));
    }
    note.set("status", MetaVal::Str("superseded".into()));
    note.set("superseded_by", MetaVal::Str(new.to_string()));
    note.set("updated", MetaVal::Str(clock::today()));
    let text = meta::render(&note);
    let after_stamp = stamp::of_text(&text);
    let verified = crate::sig::check_immutable_write_with(
        &eff_root,
        old,
        "supersede",
        &before_stamp,
        &after_stamp,
        is_immutable,
        unlock,
        policy,
    )?;
    meta::write_note_file(&path, &text).map_err(|err| NoteError::new(err.to_string()))?;
    crate::sig::record_consumed_unlock(&eff_root, verified.as_ref())?;
    Ok((old.to_string(), new.to_string(), after_stamp))
}

/// Every lint error and warning as `id: message` lines (the CLI's full
/// output). `lint::lint` has the same issues with their classes.
pub fn check(root: &Path) -> NoteResult<(Vec<String>, Vec<String>)> {
    let lint = crate::lint::lint(root, "")?;
    let mut errors = Vec::new();
    let mut warnings = Vec::new();
    for issue in &lint.issues {
        match issue.severity {
            crate::lint::Severity::Error => errors.push(issue.line()),
            crate::lint::Severity::Warning => warnings.push(issue.line()),
        }
    }
    Ok((errors, warnings))
}

pub(crate) fn tag_issues(tags: &MetaVal) -> Vec<String> {
    let MetaVal::List(items) = tags else {
        return vec!["tags must be an inline list like [a, b]".to_string()];
    };
    let bad: Vec<_> = items
        .iter()
        .filter(|tag| !grammar::valid_tag(tag))
        .cloned()
        .collect();
    if bad.is_empty() {
        Vec::new()
    } else {
        vec![format!("invalid tags: {}", bad.join(", "))]
    }
}

pub fn format_ls(rows: &[Row]) -> String {
    let width = rows
        .iter()
        .map(|row| row.id.chars().count())
        .max()
        .unwrap_or(0);
    let mut out = String::new();
    for row in rows {
        let mark = if row.status == "superseded" {
            format!(" [-> {}]", row.superseded_by.as_deref().unwrap_or("?"))
        } else if row.status == "draft" {
            " [draft]".to_string()
        } else {
            String::new()
        };
        let id_pad = " ".repeat(width.saturating_sub(row.id.chars().count()));
        let kind_pad = " ".repeat(10usize.saturating_sub(row.kind.chars().count()));
        out.push_str(&row.id);
        out.push_str(&id_pad);
        out.push_str("  ");
        out.push_str(&row.kind);
        out.push_str(&kind_pad);
        out.push_str("  ");
        out.push_str(&row.summary);
        out.push_str(&mark);
        if row.immutable {
            out.push_str(" [immutable]");
        }
        if let Some(details) = &row.details {
            if let Some(author) = &details.author {
                out.push_str(&format!("  by {author}"));
            }
            out.push_str(&format!("  at {}", details.modified));
            if let Some(use_for) = &row.use_for {
                out.push_str(&format!("  use_for=[{}]", use_for.join(", ")));
            }
            if let Some(do_not) = &row.do_not_use_for {
                out.push_str(&format!("  do_not_use_for=[{}]", do_not.join(", ")));
            }
            if let Some(route_to) = &row.route_to {
                out.push_str(&format!("  route_to=[{}]", route_to.join(", ")));
            }
            if let Some(tier) = row.tier {
                out.push_str(&format!("  tier={tier}"));
            }
        }
        out.push('\n');
    }
    out
}

/// `ls --bodies`: each note as `get` prints it, with the `ls` marks and
/// details on the heading line, separated by blank lines.
pub fn format_ls_bodies(rows: &[Row]) -> String {
    let mut out = String::new();
    for (index, row) in rows.iter().enumerate() {
        if index > 0 {
            out.push('\n');
        }
        out.push_str(&format!(
            "## {} ({}) \u{2014} {}",
            row.id, row.kind, row.summary
        ));
        if row.status == "superseded" {
            out.push_str(&format!(
                " [-> {}]",
                row.superseded_by.as_deref().unwrap_or("?")
            ));
        } else if row.status == "draft" {
            out.push_str(" [draft]");
        }
        if let Some(details) = &row.details {
            if let Some(author) = &details.author {
                out.push_str(&format!("  by {author}"));
            }
            out.push_str(&format!("  at {}", details.modified));
        }
        out.push('\n');
        if let Some(body) = &row.body {
            out.push_str(body);
            out.push('\n');
        }
        if row.truncated {
            out.push_str(&format!(
                "[truncated; `{} get {}` prints the whole note]\n",
                crate::prog::current_prog(),
                row.id
            ));
        }
    }
    out
}

/// The line `ls --limit` prints after the rows when it left notes out.
pub fn format_more(more: usize) -> String {
    if more == 0 {
        return String::new();
    }
    format!("... {more} more (raise --limit, narrow the scope, or use --since)\n")
}

/// A note as `get` prints it: the heading, the chain it followed, the
/// stamp line (if any), then the body.
pub fn format_get(resolved: &Resolved, stamp_line: Option<&str>) -> String {
    let kind = resolved.note.get_str("kind").unwrap_or("?");
    let summary = resolved.note.summary();
    let mut out = format!("## {} ({kind}) \u{2014} {summary}\n", resolved.final_id);
    if resolved.chain.len() > 1 {
        out.push_str(&format!("(superseded: {})\n", resolved.chain.join(" -> ")));
    }
    if let Some(line) = stamp_line {
        out.push_str(line);
        out.push('\n');
    }
    if let Some(notice) = crate::amend::banner(&resolved.amended_by) {
        out.push_str(&notice);
        out.push('\n');
    }
    out.push_str(resolved.note.body.trim_end_matches('\n'));
    out.push('\n');
    out
}
