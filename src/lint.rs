//! `check`: every problem in the store as a classed issue, and the bounded
//! summary an agent can read whatever the store holds.

use crate::clock::valid_date;
use crate::error::NoteResult;
use crate::exclude::Filter;
use crate::grammar::{self, KINDS, LOG_KIND, STATUSES, SUMMARY_MAX, WORD_BUDGET};
use crate::json::{self, Value};
use crate::meta::{self, MetaVal};
use crate::store;
use std::collections::BTreeMap;
use std::path::Path;

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Severity {
    Error,
    Warning,
}

impl Severity {
    pub fn word(self) -> &'static str {
        match self {
            Severity::Error => "error",
            Severity::Warning => "warning",
        }
    }
}

#[derive(Debug, Clone)]
pub struct Issue {
    /// Note id, or `.relatumignore` for a problem with that file.
    pub id: String,
    pub severity: Severity,
    /// What kind of problem, for counting (e.g. `no header`, `unknown key title`).
    pub class: String,
    /// The text after `id: `, as the CLI prints it.
    pub message: String,
}

impl Issue {
    pub fn line(&self) -> String {
        format!("{}: {}", self.id, self.message)
    }
}

pub struct Lint {
    /// Note files read (visible `*.md` under the store).
    pub notes: usize,
    /// Note files that do not load at all (no header, no kind, ...).
    pub damaged: usize,
    pub issues: Vec<Issue>,
    /// Per note id: does it look like a note at all (it loads, its kind is
    /// known, its id is valid)? For the ignore suggestions.
    loads: Vec<(String, bool)>,
}

impl Lint {
    pub fn errors(&self) -> usize {
        self.issues
            .iter()
            .filter(|issue| issue.severity == Severity::Error)
            .count()
    }

    pub fn warnings(&self) -> usize {
        self.issues.len() - self.errors()
    }
}

/// Lint every visible note under `scope` (empty: the whole store).
pub fn lint(root: &Path, scope: &str) -> NoteResult<Lint> {
    lint_with_policy(root, scope, &crate::sig::VerifyPolicy::system())
}

/// `lint` with an explicit `VerifyPolicy` for library callers (tests); CLI/MCP
/// always use `VerifyPolicy::system()`.
pub fn lint_with_policy(
    root: &Path,
    scope: &str,
    policy: &crate::sig::VerifyPolicy<'_>,
) -> NoteResult<Lint> {
    let mut issues = Vec::new();
    if scope.trim_matches('/').is_empty() {
        for problem in Filter::load(root).problems {
            issues.push(Issue {
                id: crate::exclude::IGNORE_FILE.to_string(),
                severity: Severity::Warning,
                class: "ignore file line".into(),
                message: problem,
            });
        }
    }
    let found = store::walk_notes(root, scope, false)?;
    let paths: Vec<&Path> = found.iter().map(|entry| entry.path.as_path()).collect();
    let texts = meta::read_note_texts(&paths);
    drop(paths);
    let mut checker = crate::lint_rules::StoreChecker::from_found(root, scope, &found, &texts);
    let mut damaged = 0;
    let mut loads = Vec::with_capacity(found.len());
    for (entry, text) in found.iter().zip(texts) {
        let id = &entry.id;
        let ok = match text {
            Ok(text) => {
                let broken = meta::load_problem(&text).is_some();
                let parsed = meta::parse(&text);
                {
                    let mut push = |severity, class: &str, message: String| {
                        issues.push(Issue {
                            id: id.clone(),
                            severity,
                            class: class.to_string(),
                            message,
                        })
                    };
                    note_issues_parsed(root, id, &text, &parsed, &mut push);
                }
                if broken {
                    damaged += 1;
                } else {
                    checker.check_note_with_policy(
                        root,
                        id,
                        &entry.path,
                        &text,
                        &parsed,
                        policy,
                        &mut issues,
                    );
                }
                !broken
                    && grammar::valid_id(id)
                    && parsed
                        .get_str("kind")
                        .is_some_and(|kind| KINDS.contains(&kind))
            }
            Err(err) => {
                if !grammar::valid_id(id) {
                    issues.push(Issue {
                        id: id.clone(),
                        severity: Severity::Error,
                        class: "invalid id".to_string(),
                        message: invalid_id(),
                    });
                }
                issues.push(Issue {
                    id: id.clone(),
                    severity: Severity::Error,
                    class: "not utf-8".to_string(),
                    message: err.to_string(),
                });
                damaged += 1;
                false
            }
        };
        loads.push((id.clone(), ok));
    }
    checker.finish(root, &mut issues);
    Ok(Lint {
        notes: found.len(),
        damaged,
        issues,
        loads,
    })
}

fn invalid_id() -> String {
    format!("invalid id (segments must match {})", grammar::SEGMENT)
}

/// Lint one note's text. Also used for the change notice on a single file.
pub fn note_issues(
    root: &Path,
    id: &str,
    text: &str,
    push: &mut dyn FnMut(Severity, &str, String),
) {
    let note = meta::parse(text);
    note_issues_parsed(root, id, text, &note, push);
}

fn note_issues_parsed(
    root: &Path,
    id: &str,
    text: &str,
    note: &meta::Note,
    push: &mut dyn FnMut(Severity, &str, String),
) {
    use Severity::{Error, Warning};
    if !grammar::valid_id(id) {
        push(Error, "invalid id", invalid_id());
    }
    let from_title = note.summary_from_title().is_some();
    let structural = meta::frontmatter_issues(text);
    let stop = structural
        .iter()
        .any(|issue| issue.ends_with("frontmatter"));
    for issue in structural {
        if issue == "missing frontmatter" {
            push(Error, "no header", issue);
        } else if issue == "unclosed frontmatter" {
            push(Error, "header not closed", issue);
        } else if let Some(key) = issue.strip_prefix("unknown frontmatter key: ") {
            if key == "title" && from_title {
                continue;
            }
            // Another tool may use the key: kept on every rewrite, a warning.
            push(Warning, &format!("unknown key {key}"), issue.clone());
        } else if issue.starts_with("duplicate") {
            push(Error, "duplicate key", issue);
        } else {
            push(Error, "bad header line", issue);
        }
    }
    if stop {
        return;
    }
    let kind = note.get_str("kind");
    if kind.map(|k| KINDS.contains(&k)) != Some(true) {
        push(
            Error,
            "bad kind",
            format!("kind must be one of: {}", grammar::joined(KINDS)),
        );
    }
    let summary = note.summary();
    if summary.trim().is_empty() {
        push(Error, "missing summary", "missing summary".into());
    } else {
        let len = summary.chars().count();
        if len > SUMMARY_MAX {
            push(
                Error,
                "summary too long",
                format!("summary is {len} characters; the limit is {SUMMARY_MAX}"),
            );
        }
        if from_title {
            push(
                Warning,
                "title as summary",
                "title read as summary; rename the key to summary".into(),
            );
        }
    }
    let status_val = note.get("status");
    let status = status_val.and_then(MetaVal::as_str).unwrap_or("active");
    let status_known = match status_val {
        None => true,
        Some(MetaVal::Str(text)) => STATUSES.contains(&text.as_str()),
        Some(MetaVal::List(_)) => false,
    };
    if !status_known {
        push(
            Error,
            "bad status",
            format!("status must be one of: {}", grammar::joined(STATUSES)),
        );
    } else if status == "superseded" || note.get("superseded_by").is_some() {
        if let Err(err) = crate::ops::resolve(root, id) {
            push(Error, "supersede chain", err.to_string());
        }
    }
    if let Some(tags) = note.get("tags") {
        for issue in crate::ops::tag_issues(tags) {
            push(Error, "bad tags", issue);
        }
    }
    match note.get("author") {
        None => push(Warning, "missing author", "missing author".into()),
        Some(MetaVal::Str(author)) if !author.trim().is_empty() => {}
        _ => push(Error, "empty author", "empty author".into()),
    }
    // Where a promoted note came from (Libellus promote writes both).
    match note.get("source") {
        None => {}
        Some(MetaVal::Str(source)) => {
            if let Some(issue) = crate::stamp::source_issue(source) {
                push(Error, "bad source", issue);
            }
        }
        Some(MetaVal::List(_)) => push(
            Error,
            "bad source",
            "source must be one <tool>:<reference> pointer, not a list".into(),
        ),
    }
    match note.get("source_stamp") {
        None => {}
        Some(MetaVal::Str(stamp)) => {
            if let Some(issue) = crate::stamp::source_stamp_issue(stamp) {
                push(Error, "bad source_stamp", issue);
            }
        }
        Some(MetaVal::List(_)) => push(
            Error,
            "bad source_stamp",
            "source_stamp must be one stamp, not a list".into(),
        ),
    }
    match note.get("updated") {
        None => push(Warning, "missing updated", "missing updated".into()),
        Some(MetaVal::Str(updated)) if valid_date(updated) => {}
        _ => push(Error, "bad updated", "updated must be YYYY-MM-DD".into()),
    }
    let is_log = kind == Some(LOG_KIND);
    let words = grammar::py_words(&note.body);
    if words == 0 && !is_log {
        push(Error, "empty body", "empty body".into());
    } else if words > WORD_BUDGET && !is_log {
        push(
            Warning,
            "long body",
            format!("body is {words} words; consider splitting (budget {WORD_BUDGET})"),
        );
    }
    crate::lint_rules::check_note_fields_and_body(note, text, push);
    crate::cleanroom::check_note_tier_and_cleanroom(root, note, text, push);
}

/// What to do about one class of problem, in an agent's words. `tool`
/// names a Relatum tool as the agent sees it; `None` when it is off.
pub fn fix_for(class: &str, count: usize, tool: &dyn Fn(&str) -> Option<String>) -> String {
    let one = count == 1;
    let n = if one {
        "1 file".to_string()
    } else {
        format!("{count} files")
    };
    let has = if one { "has" } else { "have" };
    let is = if one { "is" } else { "are" };
    let not_notes = if one {
        "if it is not a note, add its folder to .relatumignore (or put an empty .not-notes in the folder)"
    } else {
        "if they are not notes, add their folders to .relatumignore (or put an empty .not-notes in each folder)"
    };
    if let Some(key) = class.strip_prefix("unknown key ") {
        return format!("{n} {has} the key `{key}`, which Relatum does not use; they still load and Relatum keeps it when it rewrites them. If no other tool writes it, remove it or move it into the body; {not_notes}");
    }
    match class {
        "no header" => format!("{n} {has} no header: {not_notes}; if notes, start each with a --- header holding kind and summary"),
        "header not closed" => format!("{n} open a --- header and never close it: add the closing --- line"),
        "bad header line" => format!("{n} {has} a header line without `key: value`: fix or remove it"),
        "duplicate key" => format!("{n} repeat a header key: keep one"),
        "invalid id" => format!("{n} {has} names that are not ids (lowercase, digits, -): rename, or {not_notes}"),
        "not utf-8" => format!("{n} {is} not UTF-8: save as UTF-8, or {not_notes}"),
        "bad kind" => format!("{n} {has} no valid kind (one of {}): fix it, or {not_notes}", grammar::joined(KINDS)),
        "missing summary" => format!("{n} {has} no summary: add a one-line summary (title also works)"),
        "summary too long" => format!("{n} {has} a summary over {SUMMARY_MAX} characters: shorten it"),
        "bad status" => format!("{n} {has} an unknown status: use active, draft or superseded"),
        "supersede chain" => format!("{n} {has} a broken superseded_by chain: point it at a live note"),
        "bad tags" => format!("{n} {has} bad tags: write an inline list of slugs, e.g. [net, retry]"),
        "empty author" => format!("{n} {has} an empty author: fill it in or remove the line"),
        "bad updated" => format!("{n} {has} an updated that is not YYYY-MM-DD"),
        "bad source" => format!("{n} {has} a source that is not a <tool>:<reference> pointer (e.g. libellus:main/retry-q): fix or remove it"),
        "bad source_stamp" => format!("{n} {has} a source_stamp that is not a Sigillum stamp (sha256-c1:<64 hex>): fix or remove it"),
        "empty body" => format!("{n} {has} no body: write the fact below the header"),
        "long body" => {
            let append = tool("append")
                .map(|append| format!(", or set kind: log and add to it with {append}"))
                .unwrap_or_default();
            format!("{n} {is} over {WORD_BUDGET} words: split into several notes{append}")
        }
        "missing author" => format!("{n} {has} no author: add author: <who wrote it>"),
        "missing updated" => format!("{n} {has} no updated date: add updated: YYYY-MM-DD"),
        "title as summary" => format!("{n} use title for the summary: rename the key to summary"),
        "ignore file line" => "fix or remove these .relatumignore lines (folder/, *, no !)".to_string(),
        "bad immutable" => format!("{n} {has} an invalid immutable value: set immutable: true or immutable: false"),
        "bad use_for" => format!("{n} {has} an empty use_for value: list trigger phrases or remove the key"),
        "bad do_not_use_for" => format!("{n} {has} an empty do_not_use_for value: list negative triggers or remove the key"),
        "bad route_to" => format!("{n} {has} an empty route_to value: name a target note id or remove the key"),
        "bad amends" => format!("{n} {has} an invalid amends value: set amends to a valid note id or inline list of ids"),
        "bad amended_by" => format!("{n} {has} an invalid amended_by value: set amended_by to a valid note id or inline list of ids"),
        "dangling amendment" => format!("{n} {has} an amendment pointing to a missing note: fix or remove the amends/amended_by id"),
        "unlinked amendment" => format!("{n} {has} a one-sided amendment link: add the matching amends or amended_by key on the other note"),
        "broken section link" => format!("{n} {has} a broken <id>#<slug> reference: fix the note id or H2 heading slug"),
        "3nf overlap" => format!("{n} duplicate _shared/ kernel text (>= 0.05 8-gram Jaccard): cite _shared/<id>#<slug> instead"),
        "mega-line" => format!("{n} {has} prose lines over 400 characters: wrap long lines outside tables and code fences"),
        "fixed rule budget" => "trim active _shared/ kernel notes or raise max_fixed_rule_bytes in .budget".to_string(),
        "budget file line" => "fix or remove invalid lines in .budget (use an integer or max_fixed_rule_bytes: <bytes>)".to_string(),
        "glossary term" => format!("{n} use retired terms banned in .glossary: replace them with the canonical term"),
        "immutable signature" => format!("{n} {has} an immutable .sig sidecar that failed verification: re-sign with a key listed in your signers file (~/.config/sigillum/allowed_signers)"),
        "ignored project signers" => "per-project allowed_signers files are no longer read: move trusted keys to ~/.config/sigillum/allowed_signers and remove the project copy".to_string(),
        "bad tier" => format!("{n} {has} an invalid tier: set tier to 1 (Docs), 2 (Core Engineering), 3 (Languages/Infra), or 4 (Repo/Org Overlays)"),
        "cleanroom leak" => format!("{n} in universal tiers 1-3 reference repo-specific or local paths: generalize the rule or move the note to tier: 4 (Repo/Org Overlays)"),
        _ => format!("{n}: see the examples"),
    }
}
const MAX_CLASSES: usize = 12;
const MAX_EXAMPLES: usize = 2;
const MAX_FOLDERS: usize = 8;
const MAX_SUGGESTIONS: usize = 5;

/// The folder an issue belongs to: the note id's parent, `.` for the root.
fn folder_of(id: &str) -> &str {
    match id.rfind('/') {
        Some(at) => &id[..at],
        None => ".",
    }
}

/// The bounded summary: counts by class and by folder, a few examples of
/// each class with the cause, a fix per class, and `.relatumignore` lines
/// for folders whose files are not notes. A few kilobytes at most, whatever
/// the store holds.
pub fn summary(lint: &Lint, tool: &dyn Fn(&str) -> Option<String>) -> Value {
    // Fewer examples until the answer fits; the counts always stay.
    let mut value = summary_with(lint, tool, MAX_EXAMPLES);
    for examples in (0..MAX_EXAMPLES).rev() {
        if json::write_compact(&value).len() <= SUMMARY_BYTES {
            break;
        }
        value = summary_with(lint, tool, examples);
    }
    value
}

/// The summary's size limit, in bytes of compact JSON.
pub const SUMMARY_BYTES: usize = 4000;

fn summary_with(lint: &Lint, tool: &dyn Fn(&str) -> Option<String>, examples: usize) -> Value {
    let mut classes: Vec<(String, Severity, Vec<&Issue>)> = Vec::new();
    for issue in &lint.issues {
        match classes
            .iter_mut()
            .find(|(class, _, _)| *class == issue.class)
        {
            Some((_, _, items)) => items.push(issue),
            None => classes.push((issue.class.clone(), issue.severity, vec![issue])),
        }
    }
    classes.sort_by(|a, b| {
        (a.1 == Severity::Warning)
            .cmp(&(b.1 == Severity::Warning))
            .then(b.2.len().cmp(&a.2.len()))
            .then(a.0.cmp(&b.0))
    });
    let more_classes = classes.len().saturating_sub(MAX_CLASSES);
    let class_values: Vec<Value> = classes
        .iter()
        .take(MAX_CLASSES)
        .map(|(class, severity, items)| {
            // Distinct notes, not lines: one note may repeat a class.
            let mut ids: Vec<&str> = items.iter().map(|issue| issue.id.as_str()).collect();
            ids.dedup();
            json::obj(vec![
                ("class", json::s(class)),
                ("severity", json::s(severity.word())),
                ("count", num(items.len())),
                ("fix", json::s(&fix_for(class, ids.len(), tool))),
                (
                    "examples",
                    json::arr(
                        items
                            .iter()
                            .take(examples)
                            .map(|issue| {
                                json::obj(vec![
                                    ("id", json::s(&meta::clip(&issue.id, 80))),
                                    ("cause", json::s(&meta::clip(&issue.message, 80))),
                                ])
                            })
                            .collect(),
                    ),
                ),
            ])
        })
        .collect();
    let mut folders: BTreeMap<&str, (usize, usize)> = BTreeMap::new();
    for issue in &lint.issues {
        let slot = folders.entry(folder_of(&issue.id)).or_default();
        match issue.severity {
            Severity::Error => slot.0 += 1,
            Severity::Warning => slot.1 += 1,
        }
    }
    let mut folders: Vec<(&str, (usize, usize))> = folders.into_iter().collect();
    folders.sort_by(|a, b| (b.1 .0, b.1 .1).cmp(&(a.1 .0, a.1 .1)).then(a.0.cmp(b.0)));
    let more_folders = folders.len().saturating_sub(MAX_FOLDERS);
    let folder_values: Vec<Value> = folders
        .iter()
        .take(MAX_FOLDERS)
        .map(|(folder, (errors, warnings))| {
            json::obj(vec![
                ("folder", json::s(&meta::clip(folder, 80))),
                ("errors", num(*errors)),
                ("warnings", num(*warnings)),
            ])
        })
        .collect();
    let mut pairs = vec![
        ("ok", json::bool_val(lint.errors() == 0)),
        ("notes", num(lint.notes)),
        ("damaged", num(lint.damaged)),
        ("errors", num(lint.errors())),
        ("warnings", num(lint.warnings())),
        ("classes", json::arr(class_values)),
    ];
    if more_classes > 0 {
        pairs.push(("more_classes", num(more_classes)));
    }
    pairs.push(("folders", json::arr(folder_values)));
    if more_folders > 0 {
        pairs.push(("more_folders", num(more_folders)));
    }
    let suggestions = ignore_suggestions(lint);
    if !suggestions.is_empty() {
        pairs.push((
            "ignore_suggestions",
            json::arr(suggestions.iter().map(|line| json::s(line)).collect()),
        ));
    }
    if !lint.issues.is_empty() {
        if let Some(check) = tool("check") {
            pairs.push((
                "next",
                json::s(&format!(
                    "{check} with full=true lists every line, {PAGE} at a time (offset to page); scope narrows to one folder"
                )),
            ));
        }
    }
    json::obj(pairs)
}

/// Lines per page of `check` with `full`.
pub const PAGE: usize = 100;

/// One page of every issue line, errors first, in the shape `check` had
/// before 1.5.0: `ok`, `errors` and `warnings` as `id: message` lines.
/// When the page does not hold everything, `total`, `offset` and
/// `next_offset` say how to get the rest.
pub fn page(lint: &Lint, offset: usize, limit: usize) -> Value {
    let mut lines: Vec<&Issue> = lint
        .issues
        .iter()
        .filter(|i| i.severity == Severity::Error)
        .collect();
    lines.extend(
        lint.issues
            .iter()
            .filter(|i| i.severity == Severity::Warning),
    );
    let total = lines.len();
    let start = offset.min(total);
    let end = offset.saturating_add(limit).min(total);
    let shown = &lines[start..end];
    let pick = |severity: Severity| {
        json::arr(
            shown
                .iter()
                .filter(|issue| issue.severity == severity)
                .map(|issue| json::s(&issue.line()))
                .collect(),
        )
    };
    let mut pairs = vec![
        ("ok", json::bool_val(lint.errors() == 0)),
        ("errors", pick(Severity::Error)),
        ("warnings", pick(Severity::Warning)),
    ];
    if start > 0 || end < total {
        pairs.push(("total", num(total)));
        pairs.push(("offset", num(start)));
    }
    if end < total {
        pairs.push(("next_offset", num(end)));
    }
    json::obj(pairs)
}
/// The shallowest folders in which no file looks like a note (none loads
/// with a known kind and a valid id): likely working folders, so
/// `.relatumignore` lines for them, largest first. Sibling folders that
/// differ only in a trailing number (`run-1`, `run-2`) become one `run-*/`.
pub fn ignore_suggestions(lint: &Lint) -> Vec<String> {
    // folder -> (files under it, files under it that look like notes)
    let mut under: BTreeMap<String, (usize, usize)> = BTreeMap::new();
    for (id, loads) in &lint.loads {
        let parts: Vec<&str> = id.split('/').collect();
        for depth in 1..parts.len() {
            let slot = under.entry(parts[..depth].join("/")).or_default();
            slot.0 += 1;
            if *loads {
                slot.1 += 1;
            }
        }
    }
    let mut picked: Vec<(String, usize)> = Vec::new();
    for (folder, (files, good)) in &under {
        if *good > 0 || *files == 0 {
            continue;
        }
        // BTreeMap order puts a parent before its children.
        if picked
            .iter()
            .any(|(parent, _)| folder.starts_with(&format!("{parent}/")))
        {
            continue;
        }
        picked.push((folder.clone(), *files));
    }
    // Collapse numbered siblings into one pattern when no folder it would
    // match holds notes.
    let mut groups: BTreeMap<String, (usize, usize)> = BTreeMap::new();
    for (folder, files) in &picked {
        let (parent, name) = folder
            .rsplit_once('/')
            .map_or(("", folder.as_str()), |(p, n)| (p, n));
        let stem = name.trim_end_matches(|c: char| c.is_ascii_digit());
        let key = if stem.len() < name.len() && !stem.is_empty() {
            if parent.is_empty() {
                format!("{stem}*")
            } else {
                format!("{parent}/{stem}*")
            }
        } else {
            folder.clone()
        };
        let slot = groups.entry(key).or_default();
        slot.0 += 1;
        slot.1 += files;
    }
    let mut lines: Vec<(String, usize)> = Vec::new();
    for (key, (members, files)) in groups {
        if members >= 2 && key.ends_with('*') && !pattern_hits_notes(&key, &under) {
            lines.push((key, files));
        } else {
            for (folder, count) in &picked {
                let (parent, name) = folder
                    .rsplit_once('/')
                    .map_or(("", folder.as_str()), |(p, n)| (p, n));
                let stem = name.trim_end_matches(|c: char| c.is_ascii_digit());
                let own = if parent.is_empty() {
                    format!("{stem}*")
                } else {
                    format!("{parent}/{stem}*")
                };
                if *folder == key || (stem.len() < name.len() && own == key) {
                    lines.push((folder.clone(), *count));
                }
            }
        }
    }
    lines.sort_by(|a, b| b.1.cmp(&a.1).then(a.0.cmp(&b.0)));
    lines.dedup();
    lines
        .into_iter()
        .take(MAX_SUGGESTIONS)
        .map(|(folder, files)| format!("{folder}/  ({files} files, none look like notes)"))
        .collect()
}

/// Does the folder pattern (`a/run-*`) match a folder that holds notes?
fn pattern_hits_notes(pattern: &str, under: &BTreeMap<String, (usize, usize)>) -> bool {
    let want: Vec<&str> = pattern.split('/').collect();
    under.iter().any(|(folder, (_, good))| {
        let parts: Vec<&str> = folder.split('/').collect();
        *good > 0
            && parts.len() == want.len()
            && want
                .iter()
                .zip(&parts)
                .all(|(pat, name)| crate::exclude::glob(pat, name))
    })
}
/// The summary as text for `check --summary`.
pub fn summary_text(value: &Value) -> String {
    let n = |key: &str| value.get(key).and_then(Value::as_str_number).unwrap_or(0);
    let mut out = format!(
        "{} errors, {} warnings in {} notes ({} do not load)\n",
        n("errors"),
        n("warnings"),
        n("notes"),
        n("damaged")
    );
    if let Some(classes) = value.get("classes").and_then(Value::as_array) {
        for class in classes {
            let text = |key: &str| {
                class
                    .get(key)
                    .and_then(Value::as_str)
                    .unwrap_or("")
                    .to_string()
            };
            out.push_str(&format!(
                "{} {} x{}: {}\n",
                text("severity"),
                text("class"),
                class
                    .get("count")
                    .and_then(Value::as_str_number)
                    .unwrap_or(0),
                text("fix")
            ));
            if let Some(examples) = class.get("examples").and_then(Value::as_array) {
                for example in examples {
                    out.push_str(&format!(
                        "    {}: {}\n",
                        example.get("id").and_then(Value::as_str).unwrap_or(""),
                        example.get("cause").and_then(Value::as_str).unwrap_or("")
                    ));
                }
            }
        }
    }
    if n("more_classes") > 0 {
        out.push_str(&format!(
            "... {} more classes (relatum check lists every line)\n",
            n("more_classes")
        ));
    }
    if let Some(folders) = value.get("folders").and_then(Value::as_array) {
        if !folders.is_empty() {
            let parts: Vec<String> = folders
                .iter()
                .map(|folder| {
                    format!(
                        "{} {}",
                        folder.get("folder").and_then(Value::as_str).unwrap_or(""),
                        folder
                            .get("errors")
                            .and_then(Value::as_str_number)
                            .unwrap_or(0)
                    )
                })
                .collect();
            out.push_str(&format!("errors by folder: {}\n", parts.join(", ")));
        }
    }
    if let Some(lines) = value.get("ignore_suggestions").and_then(Value::as_array) {
        out.push_str("lines for .relatumignore:\n");
        for line in lines {
            out.push_str(&format!("    {}\n", line.as_str().unwrap_or("")));
        }
    }
    out
}

fn num(n: usize) -> Value {
    Value::Number(n.to_string())
}
