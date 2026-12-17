//! Note amendments (`amends` / `amended_by`).
//!
//! When a newer decision or rule amends an older note without replacing it
//! wholesale, the newer note carries `amends: <older id>` and the older note
//! carries `amended_by: <newer id>` (or an inline list when amended more than
//! once). `get` surfaces each amending note's id and summary at the top of the
//! older note; `check` flags any amendment pointing to a missing note.

use crate::clock;
use crate::error::{NoteError, NoteResult};
use crate::grammar;
use crate::lint::{Issue, Severity};
use crate::lint_rules::LoadedNote;
use crate::meta::{self, MetaVal, Note};
use crate::store;
use std::collections::HashMap;
use std::path::{Path, PathBuf};

/// One amending note resolved for display on `get`.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct AmendmentRef {
    pub id: String,
    pub summary: String,
}

/// All note ids stored in frontmatter `key` (`amends` or `amended_by`),
/// accepting either a single scalar string or an inline list.
pub fn ids_of(note: &Note, key: &str) -> Vec<String> {
    match note.get(key) {
        Some(MetaVal::Str(val)) => {
            let trimmed = val.trim();
            if trimmed.is_empty() {
                Vec::new()
            } else {
                vec![trimmed.to_string()]
            }
        }
        Some(MetaVal::List(items)) => items
            .iter()
            .map(|item| item.trim())
            .filter(|item| !item.is_empty())
            .map(str::to_string)
            .collect(),
        None => Vec::new(),
    }
}

/// Add `id` to frontmatter `key` (`amends` or `amended_by`), keeping a single
/// id as a plain scalar (`key: id`) and promoting to an inline list only when
/// there are two or more distinct ids.
pub fn add_id_field(note: &mut Note, key: &str, id: &str) {
    let mut existing = ids_of(note, key);
    if !existing.iter().any(|seen| seen == id) {
        existing.push(id.to_string());
    }
    if existing.len() == 1 {
        note.set(key, MetaVal::Str(existing.remove(0)));
    } else {
        note.set(key, MetaVal::List(existing));
    }
}

/// Resolve every `amended_by` id on `note` to its `(id, summary)` pair for
/// display at the top of `get`. Missing targets still appear so readers see
/// that an amendment exists even if broken.
pub fn resolve_amendments(root: &Path, note: &Note) -> Vec<AmendmentRef> {
    ids_of(note, "amended_by")
        .into_iter()
        .map(|id| {
            let summary = store::load_text(root, &id)
                .ok()
                .map(|text| meta::parse(&text).summary().trim().to_string())
                .filter(|s| !s.is_empty())
                .unwrap_or_else(|| "(missing note)".to_string());
            AmendmentRef { id, summary }
        })
        .collect()
}

/// Format `"amended by <id>: <summary>"` lines for the top of a fetched note,
/// or `None` when the note has no `amended_by` entries.
pub fn banner(refs: &[AmendmentRef]) -> Option<String> {
    if refs.is_empty() {
        return None;
    }
    let lines: Vec<String> = refs
        .iter()
        .map(|item| format!("amended by {}: {}", item.id, item.summary))
        .collect();
    Some(lines.join("\n"))
}

/// Validate that `target` can be amended by `new_id` and render the updated
/// target note with `amended_by: <new_id>`. Refuses immutable targets so
/// `amends` can never modify a locked note without a signed unlock.
pub fn plan_target_amend(
    root: &Path,
    target: &str,
    new_id: &str,
    already_planned_text: Option<&str>,
) -> NoteResult<(String, PathBuf, Vec<u8>, String)> {
    let fail = |message: String| NoteError::new(format!("amends: {message}"));
    if target == new_id {
        return Err(fail("a note cannot amend itself".to_string()));
    }
    let (_, path) = store::resolve_read_path(root, target).map_err(|err| fail(err.message))?;
    if !path.is_file() {
        return Err(fail(format!("no such note: {target}")));
    }
    let before = std::fs::read(&path).map_err(|err| fail(err.to_string()))?;
    let source_text = match already_planned_text {
        Some(text) => text.to_string(),
        None => meta::read_note_text(&path).map_err(|err| fail(err.message))?,
    };
    let mut note = meta::parse(&source_text);
    if note.is_immutable() {
        return Err(crate::sig::immutable_refusal(target));
    }
    if note.get_str("status") == Some("superseded") {
        let next = note.get_str("superseded_by").unwrap_or("?");
        return Err(fail(format!(
            "{target} is already superseded by {next}; amend the live note instead"
        )));
    }
    add_id_field(&mut note, "amended_by", new_id);
    note.set("updated", MetaVal::Str(clock::today()));
    Ok((target.to_string(), path, before, meta::render(&note)))
}

/// Per-note syntax validation for `amends` and `amended_by`.
pub fn check_note_fields(note: &Note, push: &mut dyn FnMut(Severity, &str, String)) {
    for key in ["amends", "amended_by"] {
        let Some(val) = note.get(key) else {
            continue;
        };
        let ids = match val {
            MetaVal::Str(text) => {
                let t = text.trim();
                if t.is_empty() {
                    Vec::new()
                } else {
                    vec![t]
                }
            }
            MetaVal::List(items) => items.iter().map(String::as_str).map(str::trim).collect(),
        };
        if ids.is_empty() || ids.iter().any(|id| !grammar::valid_id(id)) {
            push(
                Severity::Error,
                &format!("bad {key}"),
                format!("{key} must be a valid note id or inline list of valid note ids"),
            );
        }
    }
}

/// Check `amends` and `amended_by` links on a single note against the store at
/// `root` (streaming-friendly for `StoreChecker::check_note` and cross-scope
/// safe).
pub fn check_note_links(root: &Path, id: &str, note: &Note, issues: &mut Vec<Issue>) {
    let empty: HashMap<&str, &LoadedNote> = HashMap::new();
    check_one_note_links(root, id, note, &empty, issues);
}

/// Store-wide check for dangling or one-sided `amends` / `amended_by` links.
/// Cross-scope targets are resolved against `root` so scoped `check` never
/// reports false positives.
pub fn check_store_links(root: &Path, notes: &[LoadedNote], issues: &mut Vec<Issue>) {
    let by_id: HashMap<&str, &LoadedNote> = notes.iter().map(|n| (n.id.as_str(), n)).collect();
    for entry in notes {
        check_one_note_links(root, &entry.id, &entry.note, &by_id, issues);
    }
}

fn check_one_note_links(
    root: &Path,
    id: &str,
    note: &Note,
    by_id: &HashMap<&str, &LoadedNote>,
    issues: &mut Vec<Issue>,
) {
    for target in ids_of(note, "amends") {
        if !grammar::valid_id(&target) {
            continue;
        }
        if target == id {
            push_issue(
                issues,
                id,
                Severity::Error,
                "dangling amendment",
                "amends cannot point to itself".into(),
            );
            continue;
        }
        match load_for_check(root, by_id, &target) {
            None => push_issue(
                issues,
                id,
                Severity::Error,
                "dangling amendment",
                format!("amends points to missing note {target}"),
            ),
            Some(other) => {
                if !ids_of(&other, "amended_by").iter().any(|seen| seen == id) {
                    push_issue(
                        issues,
                        id,
                        Severity::Warning,
                        "unlinked amendment",
                        format!("amends {target}, but {target} has no amended_by: {id}"),
                    );
                }
            }
        }
    }
    for source in ids_of(note, "amended_by") {
        if !grammar::valid_id(&source) {
            continue;
        }
        if source == id {
            push_issue(
                issues,
                id,
                Severity::Error,
                "dangling amendment",
                "amended_by cannot point to itself".into(),
            );
            continue;
        }
        match load_for_check(root, by_id, &source) {
            None => push_issue(
                issues,
                id,
                Severity::Error,
                "dangling amendment",
                format!("amended_by points to missing note {source}"),
            ),
            Some(other) => {
                if !ids_of(&other, "amends").iter().any(|seen| seen == id) {
                    push_issue(
                        issues,
                        id,
                        Severity::Warning,
                        "unlinked amendment",
                        format!("amended_by {source}, but {source} has no amends: {id}"),
                    );
                }
            }
        }
    }
}

fn load_for_check(root: &Path, by_id: &HashMap<&str, &LoadedNote>, id: &str) -> Option<Note> {
    if let Some(loaded) = by_id.get(id) {
        return Some(loaded.note.clone());
    }
    let (_, path) = store::resolve_read_path(root, id).ok()?;
    if !path.is_file() {
        return None;
    }
    let text = meta::read_note_text(&path).ok()?;
    Some(meta::parse(&text))
}

fn push_issue(issues: &mut Vec<Issue>, id: &str, severity: Severity, class: &str, message: String) {
    issues.push(Issue {
        id: id.to_string(),
        severity,
        class: class.to_string(),
        message,
    });
}
