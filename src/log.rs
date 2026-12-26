//! Log notes: `kind: log`, a preamble and dated `## ` sections, appended to
//! and read from the end (SPEC.md section 3, "Logs").

use crate::clock;
use crate::error::{NoteError, NoteResult};
use crate::grammar::{LOG_KIND, SUMMARY_MAX};
use crate::meta::{self, MetaVal};
use crate::store;
use std::path::Path;
use std::time::{Duration, Instant};

/// Byte offsets where each section's `## ` line starts. Lines inside a
/// fenced code block (``` or ~~~ at column 0) never start a section.
pub fn section_starts(body: &str) -> Vec<usize> {
    let mut starts = Vec::new();
    let mut fence: Option<&str> = None;
    let mut at = 0;
    for line in body.split_inclusive('\n') {
        let fence_mark = ["```", "~~~"]
            .into_iter()
            .find(|mark| line.starts_with(mark));
        match (fence, fence_mark) {
            (None, Some(mark)) => fence = Some(mark),
            (Some(open), Some(mark)) if open == mark => fence = None,
            (None, None) if line.starts_with("## ") => starts.push(at),
            _ => {}
        }
        at += line.len();
    }
    starts
}

/// The last `n` sections of a log body, and how many sections it has.
pub fn last_sections(body: &str, n: usize) -> (String, usize) {
    let starts = section_starts(body);
    let total = starts.len();
    if n == 0 || total == 0 {
        return (String::new(), total);
    }
    let from = starts[total.saturating_sub(n)];
    (body[from..].trim_end_matches('\n').to_string(), total)
}

/// The heading of the last section, without `## `.
pub fn last_heading(body: &str) -> Option<String> {
    let start = *section_starts(body).last()?;
    let line = body[start..].lines().next()?;
    Some(line.trim_start_matches("## ").trim().to_string())
}

/// What `append` added.
pub struct Appended {
    pub heading: String,
    pub sections: usize,
    pub updated: String,
    /// The log's stamp after the append.
    pub stamp: String,
    /// This call created the log (there was no note of that id).
    pub created: bool,
}

/// Add a dated section to the end of a log note. The heading is
/// `## YYYY-MM-DD HH:MMZ <heading>` (UTC). Concurrent appends are
/// serialised with a lock file beside the note; each write is atomic.
pub fn append(root: &Path, note_id: &str, heading: &str, body: &str) -> NoteResult<Appended> {
    append_with_unlock(root, note_id, heading, body, None)
}

/// `append` with optional CLI detached-signature unlock for `immutable: true` notes.
pub fn append_with_unlock(
    root: &Path,
    note_id: &str,
    heading: &str,
    body: &str,
    unlock: Option<&crate::sig::Unlock<'_>>,
) -> NoteResult<Appended> {
    append_entry(root, note_id, heading, body, None, unlock)
}

/// The summary of a log made by its first append, when the caller gave none.
fn started_summary(heading: &str) -> String {
    meta::clip(&format!("Log, started with: {heading}"), SUMMARY_MAX - 3)
}

/// `append_with_unlock`. When no note has the id, the first append creates
/// the log (`kind: log`, with `summary`, or one made from the heading), so a
/// running record needs no step before its first entry.
pub fn append_entry(
    root: &Path,
    note_id: &str,
    heading: &str,
    body: &str,
    summary: Option<&str>,
    unlock: Option<&crate::sig::Unlock<'_>>,
) -> NoteResult<Appended> {
    append_entry_with_policy(
        root,
        note_id,
        heading,
        body,
        summary,
        None,
        unlock,
        &crate::sig::VerifyPolicy::system(),
    )
}

/// `append_entry` with an explicit UTC timestamp (`YYYY-MM-DD HH:MMZ`) and
/// `VerifyPolicy` for library callers (tests); CLI/MCP always use system time
/// and `VerifyPolicy::system()`.
#[allow(clippy::too_many_arguments)]
pub fn append_entry_with_policy(
    root: &Path,
    note_id: &str,
    heading: &str,
    body: &str,
    summary: Option<&str>,
    when_utc: Option<&str>,
    unlock: Option<&crate::sig::Unlock<'_>>,
    policy: &crate::sig::VerifyPolicy<'_>,
) -> NoteResult<Appended> {
    if heading.contains('\0')
        || body.contains('\0')
        || summary.is_some_and(|s| s.contains('\0'))
    {
        return Err(NoteError::new("log content must not contain NUL bytes"));
    }
    let heading = heading.trim().trim_start_matches('#').trim();
    if heading.is_empty() {
        return Err(NoteError::new(
            "missing heading: give the section a short title",
        ));
    }
    if heading.contains(['\n', '\r']) {
        return Err(NoteError::new(
            "heading must be one line; put the detail in the body",
        ));
    }
    let len = heading.chars().count();
    if len > SUMMARY_MAX {
        return Err(NoteError::new(format!(
            "heading is {len} characters; the limit is {SUMMARY_MAX}. Shorten it and put the detail in the body"
        )));
    }
    let body = body.replace("\r\n", "\n").replace('\r', "\n");
    if body.trim().is_empty() {
        return Err(NoteError::new(
            "empty body: write what happened under the heading",
        ));
    }
    if let Some(&start) = section_starts(&body).first() {
        let number = body[..start].matches('\n').count() + 1;
        return Err(NoteError::new(format!(
            "body line {number} starts with `## `, which would start a new section; use ### for headings inside a section"
        )));
    }
    let (_, path) = store::resolve_read_path(root, note_id)?;
    let mut created = false;
    if !crate::store_guard::is_regular_file(&path) {
        let summary = match summary.map(str::trim).filter(|text| !text.is_empty()) {
            Some(text) => crate::ops::fit_summary(text)?.summary,
            None => started_summary(heading),
        };
        let log = meta::Note {
            fields: vec![
                ("kind".into(), MetaVal::Str(LOG_KIND.into())),
                ("summary".into(), MetaVal::Str(summary)),
                ("updated".into(), MetaVal::Str(clock::today())),
            ],
            body: String::new(),
            header: None,
        };
        match store::create(root, note_id, &log) {
            Ok(_) => created = true,
            // Another first append got there first: add to its log.
            Err(err) if err.message.starts_with("note already exists: ") => {}
            Err(err) => return Err(err),
        }
    }
    // Again: a log just created under _shared may live in the other tier.
    let (eff_root, path) = store::resolve_read_path(root, note_id)?;
    let _lock = Lock::take(&path)?;
    let before_text = busy_retry(|| store::load_text(root, note_id))?;
    let before_stamp = crate::stamp::of_text(&before_text);
    let mut note = meta::parse(&before_text);
    let is_immutable = note.is_immutable();
    if is_immutable && unlock.is_none() {
        return Err(crate::sig::immutable_refusal(note_id));
    }
    if note.get_str("status") == Some("superseded") {
        let next = note.get_str("superseded_by").unwrap_or("?");
        return Err(NoteError::new(format!(
            "{note_id} is superseded by {next}; append to {next} instead"
        )));
    }
    let kind = note.get_str("kind").unwrap_or("");
    if kind != LOG_KIND {
        let other = format!("{note_id}-log");
        let elsewhere = if crate::grammar::valid_id(&other) {
            format!(
                " Send the same heading and body with id {other} (a log is made on its first \
                 entry), or have the note's author replace its body with edit."
            )
        } else {
            String::new()
        };
        return Err(NoteError::new(format!(
            "{note_id} is a {} note, not a log, so nothing was added: only kind: log notes take \
             dated sections.{elsewhere}",
            if kind.is_empty() { "kindless" } else { kind }
        )));
    }
    let when = match when_utc {
        Some(ts) => ts.to_string(),
        None => {
            let stamp = clock::format_utc(clock::epoch_secs(std::time::SystemTime::now()));
            // 2026-11-29T14:05:09Z -> 2026-11-29 14:05Z
            format!("{} {}Z", &stamp[..10], &stamp[11..16])
        }
    };
    let heading_line = format!("{when} {heading}");
    let mut text = note.body.trim_end_matches('\n').to_string();
    if !text.is_empty() {
        text.push_str("\n\n");
    }
    text.push_str(&format!("## {heading_line}\n{}\n", body.trim_matches('\n')));
    note.body = text;
    let today = clock::today();
    note.set("updated", MetaVal::Str(today.clone()));
    crate::cleanroom::validate_note_cleanroom(&eff_root, &note).map_err(NoteError::new)?;
    let text = meta::render(&note);
    let after_stamp = crate::stamp::of_text(&text);
    let verified = crate::sig::check_immutable_write_with(
        &eff_root,
        note_id,
        "append",
        &before_stamp,
        &after_stamp,
        is_immutable,
        unlock,
        policy,
    )?;
    busy_retry(|| {
        meta::write_note_file(&path, &text).map_err(|err| NoteError::new(err.to_string()))
    })?;
    crate::sig::record_consumed_unlock(&eff_root, verified.as_ref())?;
    Ok(Appended {
        heading: heading_line,
        sections: section_starts(&note.body).len(),
        updated: today,
        stamp: after_stamp,
        created,
    })
}

/// Run `step` again for up to two seconds while Windows reports the file
/// busy (os error 5 or 32): a virus scanner or indexer opens a freshly
/// written note without delete sharing for a moment.
fn busy_retry<T>(mut step: impl FnMut() -> NoteResult<T>) -> NoteResult<T> {
    let deadline = Instant::now() + Duration::from_secs(2);
    loop {
        match step() {
            Err(err)
                if cfg!(windows)
                    && (err.message.contains("(os error 5)")
                        || err.message.contains("(os error 32)"))
                    && Instant::now() < deadline =>
            {
                std::thread::sleep(Duration::from_millis(3));
            }
            other => return other,
        }
    }
}

/// A lock file beside the note, held for one append. A lock older than
/// ten seconds is left over from a crash and is taken over.
struct Lock {
    path: std::path::PathBuf,
}

impl Lock {
    fn take(note: &Path) -> NoteResult<Lock> {
        let name = note
            .file_name()
            .map(|name| name.to_string_lossy().to_string())
            .unwrap_or_default();
        let path = note.with_file_name(format!(".{name}.lock"));
        let deadline = Instant::now() + Duration::from_secs(5);
        loop {
            match std::fs::OpenOptions::new()
                .write(true)
                .create_new(true)
                .open(&path)
            {
                Ok(_) => return Ok(Lock { path }),
                Err(err) if err.kind() == std::io::ErrorKind::NotFound => {
                    // The note's folder does not exist: let load() say so.
                    return Ok(Lock {
                        path: std::path::PathBuf::new(),
                    });
                }
                Err(err)
                    if matches!(
                        err.kind(),
                        std::io::ErrorKind::AlreadyExists | std::io::ErrorKind::PermissionDenied
                    ) =>
                {
                    let stale = std::fs::metadata(&path)
                        .and_then(|meta| meta.modified())
                        .ok()
                        .and_then(|time| time.elapsed().ok())
                        .is_some_and(|age| age > Duration::from_secs(10));
                    if stale {
                        let _ = std::fs::remove_file(&path);
                        continue;
                    }
                    if Instant::now() > deadline {
                        return Err(NoteError::new(format!(
                            "another append to this log is still running (lock {}); try again",
                            path.display()
                        )));
                    }
                    std::thread::sleep(Duration::from_millis(5));
                }
                Err(err) => return Err(NoteError::new(err.to_string())),
            }
        }
    }
}

impl Drop for Lock {
    fn drop(&mut self) {
        if !self.path.as_os_str().is_empty() {
            let _ = std::fs::remove_file(&self.path);
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn sections_skip_fences_and_the_preamble() {
        let body = "What this is.\n\n## 2026-11-29 09:00Z one\na\n```\n## not a section\n```\n## 2026-11-29 10:00Z two\nb\n~~~\n## also text\n```\n~~~\n## three\nc\n";
        assert_eq!(section_starts(body).len(), 3);
        let (last, total) = last_sections(body, 2);
        assert_eq!(total, 3);
        assert!(last.starts_with("## 2026-11-29 10:00Z two\n"), "{last}");
        assert!(last.ends_with("## three\nc"), "{last}");
        assert_eq!(
            last_sections(body, 9).0,
            body[body.find("## 2026").unwrap()..].trim_end()
        );
        assert_eq!(last_heading(body).as_deref(), Some("three"));
        assert_eq!(last_sections("no sections\n", 2), (String::new(), 0));
        assert_eq!(
            section_starts("##no space\n #  ## x\n"),
            Vec::<usize>::new()
        );
    }
}
