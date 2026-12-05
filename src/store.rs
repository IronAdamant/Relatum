//! `.swarmnotes/` lookup, exclusive create, and directory walks.

use crate::error::{NoteError, NoteResult};
use crate::exclude::{self, Filter};
use crate::grammar::{self, DIR_NAME};
use crate::meta::{self, MetaVal, Note};
use std::fs;
use std::path::{Path, PathBuf};
use std::time::SystemTime;

pub fn find_root() -> NoteResult<PathBuf> {
    match locate()? {
        Some(root) => Ok(root),
        None => {
            let prog = crate::prog::current_prog();
            Err(NoteError::new(format!(
                "no {DIR_NAME}/ found (`{prog} new` with a first note creates it; or run `{prog} init`, or set SWARMNOTES_DIR)"
            )))
        }
    }
}

/// `$SWARMNOTES_DIR`, else the nearest `.swarmnotes/` walking up from the
/// working directory. `None` when there is no store.
pub fn locate() -> NoteResult<Option<PathBuf>> {
    if let Some(env) = std::env::var_os("SWARMNOTES_DIR") {
        if !env.is_empty() {
            let raw = env.to_string_lossy().to_string();
            let root = PathBuf::from(&env);
            if !root.is_dir() {
                return Err(NoteError::new(format!(
                    "SWARMNOTES_DIR={raw} is not a directory"
                )));
            }
            return Ok(Some(root));
        }
    }
    let here = std::env::current_dir().map_err(|err| NoteError::new(err.to_string()))?;
    let here = canonical_dir(here);
    let mut cursor = Some(here.as_path());
    while let Some(dir) = cursor {
        let candidate = dir.join(DIR_NAME);
        if candidate.is_dir() {
            return Ok(Some(candidate));
        }
        cursor = dir.parent();
    }
    Ok(None)
}

/// The directory a scope names under the store.
pub fn scope_dir(root: &Path, scope: &str) -> PathBuf {
    py_join(root, scope.trim_matches('/'))
}

pub fn note_path(root: &Path, note_id: &str) -> NoteResult<PathBuf> {
    if !grammar::valid_id(note_id) {
        return Err(NoteError::new(format!(
            "invalid note id: {}",
            crate::pystr::py_repr(note_id)
        )));
    }
    Ok(root.join(format!("{note_id}.md")))
}

pub fn note_id_of(root: &Path, path: &Path) -> String {
    let rel = match path.strip_prefix(root) {
        Ok(rel) => rel.to_path_buf(),
        Err(_) => path.to_path_buf(),
    };
    let mut text = rel.to_string_lossy().replace('\\', "/");
    if let Some(stripped) = text.strip_suffix(".md") {
        text = stripped.to_string();
    } else if cfg!(windows) && text.len() >= 3 && text[text.len() - 3..].eq_ignore_ascii_case(".md")
    {
        text.truncate(text.len() - 3);
    }
    text
}

pub fn load(root: &Path, note_id: &str) -> NoteResult<Note> {
    Ok(meta::parse(&load_text(root, note_id)?))
}

/// The text of a note file (as `meta::read_note_text` returns it), with the
/// same checks and errors as `load`.
pub fn load_text(root: &Path, note_id: &str) -> NoteResult<String> {
    let path = note_path(root, note_id)?;
    if !path.is_file() {
        return Err(NoteError::new(format!("no such note: {note_id}")));
    }
    if let Some(why) = excluded_id(root, note_id) {
        return Err(NoteError::new(format!(
            "no such note: {note_id} (the file is excluded from notes: {why})"
        )));
    }
    meta::read_note_text(&path)
}

/// Why the note id's file is not a note (`.relatumignore`, a `.not-notes`
/// marker, or a dot name), or `None` when it is visible.
pub fn excluded_id(root: &Path, note_id: &str) -> Option<String> {
    let file = format!("{note_id}.md");
    let rel: Vec<&str> = file.split('/').collect();
    Filter::load(root).why_excluded(root, &rel, false)
}

pub fn iter_notes(root: &Path, scope: &str) -> NoteResult<Vec<(String, PathBuf)>> {
    Ok(walk_notes(root, scope, false)?
        .into_iter()
        .map(|found| (found.id, found.path))
        .collect())
}

/// A note file found by a store walk.
pub struct Found {
    pub id: String,
    pub path: PathBuf,
    /// The file's modification time, when the walk was asked for it.
    pub modified: Option<SystemTime>,
    /// The file's size in bytes, when the walk was asked for it.
    pub len: Option<u64>,
}

/// Every visible `*.md` under a scope, sorted by path. With `timed`, each
/// entry carries its modification time and size (free from the directory
/// listing on Windows, one lstat per file elsewhere).
pub fn walk_notes(root: &Path, scope: &str, timed: bool) -> NoteResult<Vec<Found>> {
    let scope = scope.trim_matches('/');
    let base = py_join(root, scope);
    if !base.is_dir() {
        return Err(NoteError::new(format!("no such scope: {scope}")));
    }
    let filter = Filter::load(root);
    let rel: Vec<String> = scope
        .split(['/', '\\'])
        .filter(|part| !part.is_empty() && *part != ".")
        .map(str::to_string)
        .collect();
    let mut files = Vec::new();
    {
        let parts: Vec<&str> = rel.iter().map(String::as_str).collect();
        if !parts.is_empty() && filter.why_excluded(root, &parts, true).is_some() {
            return Ok(Vec::new());
        }
    }
    let walk = Walk {
        filter: &filter,
        timed,
    };
    walk.dir(&base, &mut rel.clone(), &mut files)?;
    files.sort_by(|a, b| a.0.components().cmp(b.0.components()));
    Ok(files
        .into_iter()
        .map(|(path, stamp)| Found {
            id: note_id_of(root, &path),
            path,
            modified: stamp.map(|(time, _)| time),
            len: stamp.map(|(_, len)| len),
        })
        .collect())
}

type Stamp = Option<(SystemTime, u64)>;

struct Walk<'a> {
    filter: &'a Filter,
    timed: bool,
}

impl Walk<'_> {
    /// One folder of the store. `rel` is its path from the root. Names
    /// starting with `.`, folders holding `.not-notes`, and paths matching
    /// `.relatumignore` are skipped with everything below them.
    fn dir(
        &self,
        dir: &Path,
        rel: &mut Vec<String>,
        out: &mut Vec<(PathBuf, Stamp)>,
    ) -> NoteResult<()> {
        if !rel.is_empty() && exclude::has_marker(dir) {
            return Ok(());
        }
        let entries = fs::read_dir(dir).map_err(|err| NoteError::new(err.to_string()))?;
        for entry in entries {
            let entry = entry.map_err(|err| NoteError::new(err.to_string()))?;
            let name = entry.file_name();
            let text = name.to_string_lossy();
            if text.starts_with('.') {
                continue;
            }
            let path = entry.path();
            let ft = entry
                .file_type()
                .map_err(|err| NoteError::new(err.to_string()))?;
            let (is_dir, is_file) = if ft.is_symlink() {
                (false, path.is_file())
            } else {
                (ft.is_dir(), ft.is_file())
            };
            if !(is_dir || is_file && is_md_name(&name)) {
                continue;
            }
            rel.push(text.to_string());
            if !self.filter.is_empty() {
                let parts: Vec<&str> = rel.iter().map(String::as_str).collect();
                if self.filter.matching(&parts, is_dir).is_some() {
                    rel.pop();
                    continue;
                }
            }
            if is_dir {
                self.dir(&path, rel, out)?;
            } else {
                let stamp = if !self.timed {
                    None
                } else if ft.is_symlink() {
                    fs::metadata(&path)
                        .ok()
                        .and_then(|meta| Some((meta.modified().ok()?, meta.len())))
                } else {
                    entry
                        .metadata()
                        .ok()
                        .and_then(|meta| Some((meta.modified().ok()?, meta.len())))
                };
                out.push((path, stamp));
            }
            rel.pop();
        }
        Ok(())
    }
}

fn is_md_name(name: &std::ffi::OsStr) -> bool {
    let text = name.to_string_lossy();
    if cfg!(windows) {
        text.len() >= 3 && text.as_bytes()[text.len() - 3..].eq_ignore_ascii_case(b".md")
    } else {
        text.ends_with(".md")
    }
}

fn py_join(root: &Path, scope: &str) -> PathBuf {
    if scope.is_empty() {
        return root.to_path_buf();
    }
    let mut out = root.to_path_buf();
    for part in scope.split(['/', '\\']) {
        if part.is_empty() || part == "." {
            continue;
        }
        out.push(part);
    }
    out
}

pub fn create(root: &Path, note_id: &str, note: &Note) -> NoteResult<PathBuf> {
    let path = note_path(root, note_id)?;
    if let Some(why) = excluded_id(root, note_id) {
        return Err(NoteError::new(format!(
            "{note_id} would not be a note: its path is excluded ({why}). Pick an id outside the \
             excluded folders, or change {}",
            exclude::IGNORE_FILE
        )));
    }
    if let Some(parent) = path.parent() {
        fs::create_dir_all(parent).map_err(|err| NoteError::new(err.to_string()))?;
    }
    match meta::create_note_file(&path, &meta::render(note)) {
        Ok(()) => Ok(path),
        Err(err) if err.kind() == std::io::ErrorKind::AlreadyExists => Err(NoteError::new(
            format!("note already exists: {note_id} (pick another id)"),
        )),
        Err(err) => Err(NoteError::new(err.to_string())),
    }
}

pub fn ensure_store(root: &Path) -> NoteResult<PathBuf> {
    fs::create_dir_all(root.join("_shared")).map_err(|err| NoteError::new(err.to_string()))?;
    let note = Note {
        fields: vec![
            ("kind".into(), MetaVal::Str("format".into())),
            (
                "summary".into(),
                MetaVal::Str("Shape of the final report every agent returns.".into()),
            ),
            // "examen" is the author this note has always had (the tool's
            // old name); kept so a new store's seed note never changes.
            ("author".into(), MetaVal::Str("examen".into())),
            ("updated".into(), MetaVal::Str(crate::clock::today())),
        ],
        body: DEFAULT_REPORT_FORMAT.to_string(),
        header: None,
    };
    match create(root, "_shared/report-format", &note) {
        Ok(_) => Ok(root.to_path_buf()),
        Err(err) if err.message.contains("already exists") => Ok(root.to_path_buf()),
        Err(err) => Err(err),
    }
}

/// The store for a write (`relatum new`, `relatum_new`). With none, the
/// write creates it where `init` would (`SWARMNOTES_DIR`, else
/// `.swarmnotes/` in the working directory); the second value is then the
/// new store's path, so the caller can say so once.
pub fn root_for_write() -> NoteResult<(PathBuf, Option<String>)> {
    match locate() {
        Ok(Some(root)) => Ok((root, None)),
        Ok(None) | Err(_) => {
            let root = create_default_store()?;
            let shown = canonical_dir(root.clone()).display().to_string();
            Ok((root, Some(shown)))
        }
    }
}

/// What a write that created the store says about it, once.
pub fn created_text(shown: &str) -> String {
    format!("{shown} (there was no store; it now also holds _shared/report-format)")
}

fn create_default_store() -> NoteResult<PathBuf> {
    let env = std::env::var("SWARMNOTES_DIR").unwrap_or_default();
    let env = env.trim();
    let target = if env.is_empty() {
        crate::mcp_support::store_for_init(".")?
    } else {
        fs::create_dir_all(env).map_err(|err| {
            NoteError::new(format!("SWARMNOTES_DIR={env} cannot be created: {err}"))
        })?;
        crate::mcp_support::store_for_init(env)?
    };
    ensure_store(&target)
}

pub fn canonical_dir(path: PathBuf) -> PathBuf {
    match fs::canonicalize(&path) {
        Ok(found) => strip_verbatim(found),
        Err(_) => path,
    }
}

fn strip_verbatim(path: PathBuf) -> PathBuf {
    let text = path.to_string_lossy();
    if let Some(rest) = text.strip_prefix(r"\\?\") {
        PathBuf::from(rest)
    } else {
        path
    }
}

pub fn init_display(path: &str) -> String {
    let path = if path.is_empty() { "." } else { path };
    if path == "." {
        return DIR_NAME.to_string();
    }
    let sep = std::path::MAIN_SEPARATOR;
    let trimmed = path.trim_end_matches(['/', '\\']);
    if trimmed.is_empty() {
        return format!("{sep}{DIR_NAME}");
    }
    format!("{trimmed}{sep}{DIR_NAME}")
}

pub const DEFAULT_REPORT_FORMAT: &str = "\
End your work with a report in this shape, and nothing longer:\n\
\n\
Status: done | blocked | partial\n\
Changed: files touched, one line each\n\
Notes written: IDs of finding/attempt notes you created\n\
Open questions: anything the parent must decide (or \"none\")\n\
\n\
Put details in notes, not in the report. The parent fetches them only if needed.\n";
