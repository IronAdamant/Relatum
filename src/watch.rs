//! The change notice: before each MCP tool call, the note files whose size
//! or modification time changed since the last call are read again, and
//! any that no longer load (or load with lint errors) are named in the
//! reply. One directory walk with file times, no full lint.

use crate::lint::{self, Severity};
use crate::meta;
use crate::store;
use std::collections::HashMap;
use std::path::PathBuf;
use std::time::SystemTime;

/// Changed files read per call at most; past this the notice only counts.
const MAX_READ: usize = 64;
/// Problem lines in one notice at most.
const MAX_LINES: usize = 5;

#[derive(Default)]
pub struct Watch {
    root: Option<PathBuf>,
    seen: HashMap<PathBuf, (SystemTime, u64)>,
}

impl Watch {
    /// Problems in note files that changed since the last call. The first
    /// call of a session (or of a store) counts the notes that do not load,
    /// once, in one line. With `quiet` the files are recorded and nothing is
    /// said (`check` reports everything itself).
    pub fn notices(&mut self, tool: &dyn Fn(&str) -> Option<String>, quiet: bool) -> Vec<String> {
        self.notices_for(&crate::root_resolve::StoreContext::default(), tool, quiet)
    }

    /// `notices` scoped to a per-call `StoreContext` (`project_root` / `allow_home_root`).
    pub fn notices_for(
        &mut self,
        ctx: &crate::root_resolve::StoreContext,
        tool: &dyn Fn(&str) -> Option<String>,
        quiet: bool,
    ) -> Vec<String> {
        let Ok(Some(root)) = crate::root_resolve::locate_with(ctx) else {
            return Vec::new();
        };
        let Ok(found) = store::walk_notes(&root, "", true) else {
            return Vec::new();
        };
        let first = self.root.as_ref() != Some(&root);
        if first {
            self.root = Some(root.clone());
            self.seen.clear();
        }
        let mut changed = Vec::new();
        let mut now = HashMap::with_capacity(found.len());
        for entry in found {
            let stamp = (
                entry.modified.unwrap_or(SystemTime::UNIX_EPOCH),
                entry.len.unwrap_or(0),
            );
            if self.seen.get(&entry.path) != Some(&stamp) {
                changed.push((entry.id, entry.path.clone()));
            }
            now.insert(entry.path, stamp);
        }
        self.seen = now;
        if quiet || changed.is_empty() {
            return Vec::new();
        }
        let check = tool("check");
        if first {
            return baseline(&changed, check.as_deref());
        }
        let mut lines = Vec::new();
        let mut problems = 0;
        let unread = changed.len().saturating_sub(MAX_READ);
        for (id, path) in changed.iter().take(MAX_READ) {
            let Some(line) = problem(&root, id, path) else {
                continue;
            };
            problems += 1;
            if lines.len() < MAX_LINES {
                lines.push(line);
            }
        }
        if problems > lines.len() {
            lines.push(format!(
                "{} more changed notes have problems{}",
                problems - lines.len(),
                check
                    .as_ref()
                    .map(|check| format!(" ({check} lists them)"))
                    .unwrap_or_default()
            ));
        }
        if unread > 0 {
            lines.push(format!(
                "{unread} more note files changed and were not read{}",
                check
                    .as_ref()
                    .map(|check| format!("; {check} looks at every one"))
                    .unwrap_or_default()
            ));
        }
        lines
    }
}

/// The first look at a store: one line when some notes do not load.
fn baseline(files: &[(String, PathBuf)], check: Option<&str>) -> Vec<String> {
    let paths: Vec<&std::path::Path> = files.iter().map(|(_, path)| path.as_path()).collect();
    let mut damaged = 0;
    let mut first = None;
    for ((id, _), text) in files.iter().zip(meta::read_note_texts(&paths)) {
        let cause = match text {
            Ok(text) => meta::load_problem(&text),
            Err(err) => Some(err.to_string()),
        };
        if let Some(cause) = cause {
            damaged += 1;
            first.get_or_insert_with(|| format!("{id}: {cause}"));
        }
    }
    let Some(first) = first else {
        return Vec::new();
    };
    let notes = if damaged == 1 {
        "1 note does not load".to_string()
    } else {
        format!("{damaged} notes do not load")
    };
    vec![format!(
        "{notes} (first: {first}){}",
        check
            .map(|check| format!("; {check} groups them with what to do"))
            .unwrap_or_default()
    )]
}

/// One changed file: does not load, or loads with lint errors.
fn problem(root: &std::path::Path, id: &str, path: &std::path::Path) -> Option<String> {
    let text = match meta::read_note_text(path) {
        Ok(text) => text,
        Err(err) => return Some(format!("{id} does not load: {err}")),
    };
    if let Some(cause) = meta::load_problem(&text) {
        return Some(format!("{id} does not load: {cause}"));
    }
    let mut errors = Vec::new();
    lint::note_issues(root, id, &text, &mut |severity, _class, message| {
        if severity == Severity::Error {
            errors.push(message);
        }
    });
    let first = errors.first()?;
    let more = if errors.len() > 1 {
        format!(" (+{} more)", errors.len() - 1)
    } else {
        String::new()
    };
    Some(format!("{id} loads, but: {first}{more}"))
}
