//! `.swarmnotes/` lookup, exclusive create, and directory walks.

use crate::error::{NoteError, NoteResult};
use crate::exclude::{self, Filter};
use crate::grammar::{self, DIR_NAME};
use crate::meta::{self, MetaVal, Note};
use crate::sig_os;
pub use crate::store_guard::canonical_dir;
use crate::store_guard::{self, join_scope_path, same_path};
use std::collections::BTreeMap;
use std::fs;
use std::path::{Path, PathBuf};
use std::time::SystemTime;

/// Durable repo-tracked `_shared/` tier paired with an externalized
/// `$SWARMNOTES_DIR` scratch store.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct SharedTier {
    /// Directory holding `_shared/*` markdown files (e.g. `<repo>/.swarmnotes/_shared`).
    pub shared_dir: PathBuf,
    /// Parent store root holding `.relatumignore`, `.glossary`, `.budget`.
    pub store_dir: PathBuf,
}

/// Detect an active durable `_shared/` tier distinct from `primary`.
///
/// Active when either:
/// 1. `SWARMNOTES_SHARED_DIR` points to an existing directory distinct from
///    `primary/_shared`, OR
/// 2. `SWARMNOTES_DIR` is set and walking up from the current working directory
///    finds a repo-tracked `.swarmnotes/_shared/` directory whose store differs
///    from `primary`.
///
/// Pure read-only lookup: never creates any file or directory (`#153`).
pub fn shared_tier(primary: &Path) -> Option<SharedTier> {
    if let Some(env) = std::env::var_os("SWARMNOTES_SHARED_DIR") {
        if !env.is_empty() {
            let raw = PathBuf::from(&env);
            if raw.is_dir() {
                let (shared_dir, store_dir) = if raw.file_name().is_some_and(|n| n == "_shared") {
                    let store = raw.parent().unwrap_or(&raw).to_path_buf();
                    (raw, store)
                } else if raw.join("_shared").is_dir() {
                    (raw.join("_shared"), raw)
                } else {
                    let store = raw.parent().unwrap_or(&raw).to_path_buf();
                    (raw, store)
                };
                if !same_path(&shared_dir, &primary.join("_shared")) {
                    return Some(SharedTier {
                        shared_dir,
                        store_dir,
                    });
                }
            }
        }
    }
    let ext_env = std::env::var_os("SWARMNOTES_DIR").filter(|v| !v.is_empty())?;
    // Only pair an external `$SWARMNOTES_DIR` scratch store with repo-tracked
    // `_shared/` when `primary` actually is `$SWARMNOTES_DIR`; per-call
    // `project_root` / `--store` targets must never inherit CWD's `_shared/`.
    if !same_path(&PathBuf::from(&ext_env), primary) {
        return None;
    }
    let here = std::env::current_dir().ok()?;
    let here = canonical_dir(here);
    let mut cursor = Some(here.as_path());
    while let Some(dir) = cursor {
        if crate::velum::root::is_home_dir(dir) || crate::velum::root::is_filesystem_root(dir) {
            break;
        }
        let store_dir = dir.join(DIR_NAME);
        let shared_dir = store_dir.join("_shared");
        if shared_dir.is_dir() {
            if !same_path(&store_dir, primary) {
                return Some(SharedTier {
                    shared_dir,
                    store_dir,
                });
            }
            return None;
        }
        cursor = dir.parent();
    }
    None
}

/// Config files (e.g. `.glossary`, `.budget`) visible to `root`, ordered with
/// repo-tracked durable store first when durability split is active.
pub fn config_files(root: &Path, filename: &str) -> Vec<PathBuf> {
    let mut out = Vec::new();
    if let Some(tier) = shared_tier(root) {
        let candidate = tier.store_dir.join(filename);
        if store_guard::is_regular_confined_file(&tier.store_dir, &candidate) {
            out.push(candidate);
        }
    }
    let primary = root.join(filename);
    if store_guard::is_regular_confined_file(root, &primary)
        && !out.iter().any(|p| same_path(p, &primary))
    {
        out.push(primary);
    }
    out
}

pub fn find_root() -> NoteResult<PathBuf> {
    crate::root_resolve::find_root_with(&crate::root_resolve::StoreContext::default())
}

/// `$SWARMNOTES_DIR` / `$RELATUM_STORE`, else the nearest `.swarmnotes/`
/// walking up from the working directory (stopping before `$HOME`/roots).
/// `None` when there is no store.
pub fn locate() -> NoteResult<Option<PathBuf>> {
    crate::root_resolve::locate_with(&crate::root_resolve::StoreContext::default())
}

/// The directory a scope names under the store.
pub fn scope_dir(root: &Path, scope: &str) -> PathBuf {
    join_scope_path(root, scope.trim_matches('/'))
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

/// Resolve `(effective_store_root, file_path)` for reading an existing note,
/// honoring the two-tier durability split where repo-tracked `_shared/*` takes
/// precedence over externalized `$SWARMNOTES_DIR/_shared/*`.
pub fn resolve_read_path(root: &Path, note_id: &str) -> NoteResult<(PathBuf, PathBuf)> {
    let primary_path = note_path(root, note_id)?;
    if let Some(rest) = note_id.strip_prefix("_shared/") {
        if let Some(tier) = shared_tier(root) {
            let candidate = tier.shared_dir.join(format!("{rest}.md"));
            store_guard::ensure_confined(&tier.store_dir, &candidate)?;
            if store_guard::is_regular_file(&candidate) {
                return Ok((tier.store_dir, candidate));
            }
        }
    }
    store_guard::ensure_confined(root, &primary_path)?;
    Ok((root.to_path_buf(), primary_path))
}

/// Resolve `(effective_store_root, file_path)` for creating a new note:
/// `_shared/*` writes go to the repo-tracked `_shared/` tier when active,
/// while task/lane scopes write to the external `$SWARMNOTES_DIR`.
pub fn resolve_write_path(root: &Path, note_id: &str) -> NoteResult<(PathBuf, PathBuf)> {
    let primary_path = note_path(root, note_id)?;
    if let Some(rest) = note_id.strip_prefix("_shared/") {
        if let Some(tier) = shared_tier(root) {
            let candidate = tier.shared_dir.join(format!("{rest}.md"));
            store_guard::ensure_confined(&tier.store_dir, &candidate)?;
            return Ok((tier.store_dir, candidate));
        }
    }
    store_guard::ensure_confined(root, &primary_path)?;
    Ok((root.to_path_buf(), primary_path))
}

/// Whether a scope directory exists in either `root` or the durable `_shared/` tier.
pub fn scope_exists(root: &Path, scope: &str) -> bool {
    let scope = scope.trim_matches('/');
    if store_guard::is_confined_dir(root, &scope_dir(root, scope)) {
        return true;
    }
    if scope == "_shared" || scope.starts_with("_shared/") {
        if let Some(tier) = shared_tier(root) {
            let sub = scope
                .strip_prefix("_shared")
                .unwrap_or("")
                .trim_start_matches('/');
            return store_guard::is_confined_dir(
                &tier.store_dir,
                &join_scope_path(&tier.shared_dir, sub),
            );
        }
    }
    false
}

pub fn note_id_of(root: &Path, path: &Path) -> String {
    let rel = match path.strip_prefix(root) {
        Ok(rel) => rel.to_path_buf(),
        Err(_) => path.to_path_buf(),
    };
    let mut text = rel.to_string_lossy().replace('\\', "/");
    if text.ends_with(".md")
        || (cfg!(windows)
            && text.len() >= 3
            && text.as_bytes()[text.len() - 3..].eq_ignore_ascii_case(b".md"))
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
    let (eff_root, path) = resolve_read_path(root, note_id)?;
    if !store_guard::is_regular_file(&path) {
        return Err(NoteError::new(format!("no such note: {note_id}")));
    }
    if let Some(why) = excluded_id(&eff_root, note_id) {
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

/// Why a scope's folder is not a folder of notes (`.relatumignore`, a
/// `.not-notes` marker, a dot name), or `None` when it is.
pub fn excluded_scope(root: &Path, scope: &str) -> Option<String> {
    let parts: Vec<&str> = scope
        .split(['/', '\\'])
        .filter(|part| !part.is_empty() && *part != ".")
        .collect();
    if parts.is_empty() {
        return None;
    }
    Filter::load(root).why_excluded(root, &parts, true)
}

/// The note file of `note_id` as a store walk would list it, returning `Err`
/// on symlink/junction escapes and `Ok(None)` when the id is invalid, missing,
/// or excluded.
pub fn try_find_note(root: &Path, note_id: &str, timed: bool) -> NoteResult<Option<Found>> {
    if !grammar::valid_id(note_id) {
        return Ok(None);
    }
    let (eff_root, path) = resolve_read_path(root, note_id)?;
    if !store_guard::is_regular_file(&path) || excluded_id(&eff_root, note_id).is_some() {
        return Ok(None);
    }
    let stamp = timed
        .then(|| fs::symlink_metadata(&path).ok())
        .flatten()
        .and_then(|meta| Some((meta.modified().ok()?, meta.len())));
    Ok(Some(Found {
        id: note_id.to_string(),
        path,
        modified: stamp.map(|(time, _)| time),
        len: stamp.map(|(_, len)| len),
    }))
}

/// The note file of `note_id` as a store walk would list it, or `None`
/// when the id is not valid, has no file, is excluded, or escapes the store.
pub fn find_note(root: &Path, note_id: &str, timed: bool) -> Option<Found> {
    try_find_note(root, note_id, timed).ok().flatten()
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
///
/// When durability split is active (repo-tracked `.swarmnotes/_shared/` plus
/// externalized `$SWARMNOTES_DIR`), unions both stores with repo `_shared/*`
/// authoritative for `_shared/` IDs.
pub fn walk_notes(root: &Path, scope: &str, timed: bool) -> NoteResult<Vec<Found>> {
    let scope = scope.trim_matches('/');
    let Some(tier) = shared_tier(root) else {
        return walk_single(root, scope, timed);
    };
    let wants_shared = scope.is_empty() || scope == "_shared" || scope.starts_with("_shared/");
    if !wants_shared {
        return walk_single(root, scope, timed);
    }

    let mut merged: BTreeMap<String, Found> = BTreeMap::new();
    let mut found_any_dir = false;

    let primary_base = join_scope_path(root, scope);
    store_guard::ensure_confined(root, &primary_base)?;
    if store_guard::is_confined_dir(root, &primary_base) {
        found_any_dir = true;
        for item in walk_single(root, scope, timed)? {
            merged.insert(item.id.clone(), item);
        }
    }

    let shared_sub = scope
        .strip_prefix("_shared")
        .unwrap_or("")
        .trim_start_matches('/');
    let shared_base = join_scope_path(&tier.shared_dir, shared_sub);
    store_guard::ensure_confined(&tier.store_dir, &shared_base)?;
    if store_guard::is_confined_dir(&tier.store_dir, &shared_base) {
        found_any_dir = true;
        let shared_items = walk_shared_tier(&tier, shared_sub, timed)?;
        for item in shared_items {
            // Repo-tracked `_shared/*` is authoritative over any scratch copy.
            merged.insert(item.id.clone(), item);
        }
    }

    if !found_any_dir {
        return Err(NoteError::new(format!("no such scope: {scope}")));
    }
    Ok(merged.into_values().collect())
}

fn walk_shared_tier(tier: &SharedTier, subscope: &str, timed: bool) -> NoteResult<Vec<Found>> {
    let base = join_scope_path(&tier.shared_dir, subscope);
    let canon_root = store_guard::ensure_confined_dir(&tier.store_dir, &base)?;
    let filter = Filter::load(&tier.store_dir);
    let mut rel = vec!["_shared".to_string()];
    rel.extend(
        subscope
            .split(['/', '\\'])
            .filter(|part| !part.is_empty() && *part != ".")
            .map(str::to_string),
    );
    {
        let parts: Vec<&str> = rel.iter().map(String::as_str).collect();
        if filter.why_excluded(&tier.store_dir, &parts, true).is_some() {
            return Ok(Vec::new());
        }
    }
    let mut files = Vec::new();
    let walk = Walk {
        filter: &filter,
        canon_root: &canon_root,
        timed,
    };
    walk.dir(&base, &mut rel, &mut files)?;
    files.sort_by(|a, b| a.0.components().cmp(b.0.components()));
    Ok(files
        .into_iter()
        .map(|(path, stamp)| {
            let sub_id = note_id_of(&tier.shared_dir, &path);
            Found {
                id: format!("_shared/{sub_id}"),
                path,
                modified: stamp.map(|(time, _)| time),
                len: stamp.map(|(_, len)| len),
            }
        })
        .collect())
}

fn walk_single(root: &Path, scope: &str, timed: bool) -> NoteResult<Vec<Found>> {
    let base = join_scope_path(root, scope);
    let canon_root = store_guard::ensure_confined_dir(root, &base)?;
    if !store_guard::is_confined_dir(root, &base) {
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
        canon_root: &canon_root,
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
    canon_root: &'a Path,
    timed: bool,
}

impl Walk<'_> {
    /// One folder of the store. `rel` is its path from the root. Names
    /// starting with `.`, folders holding `.not-notes`, symlinks/reparse
    /// points, and paths matching `.relatumignore` are skipped with everything
    /// below them.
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
            let meta =
                fs::symlink_metadata(&path).map_err(|err| NoteError::new(err.to_string()))?;
            if sig_os::is_symlink_or_reparse(&meta) {
                continue;
            }
            let (is_dir, is_file) = (meta.is_dir(), meta.is_file());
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
                if store_guard::is_within_canon_root(&path, self.canon_root) {
                    self.dir(&path, rel, out)?;
                }
            } else {
                let stamp = self
                    .timed
                    .then(|| Some((meta.modified().ok()?, meta.len())))
                    .flatten();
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

pub fn create(root: &Path, note_id: &str, note: &Note) -> NoteResult<PathBuf> {
    if note.body.contains('\0')
        || note.fields.iter().any(|(k, v)| {
            k.contains('\0')
                || match v {
                    MetaVal::Str(s) => s.contains('\0'),
                    MetaVal::List(items) => items.iter().any(|s| s.contains('\0')),
                }
        })
    {
        return Err(NoteError::new("note content must not contain NUL bytes"));
    }
    let (eff_root, path) = resolve_write_path(root, note_id)?;
    if let Some(why) = excluded_id(&eff_root, note_id) {
        return Err(NoteError::new(format!(
            "{note_id} would not be a note: its path is excluded ({why}). Pick an id outside the \
             excluded folders, or change {}",
            exclude::IGNORE_FILE
        )));
    }
    if store_guard::is_regular_file(&path) {
        if let Ok(existing_text) = meta::read_note_text(&path) {
            if meta::parse(&existing_text).is_immutable() {
                return Err(crate::sig::immutable_refusal(note_id));
            }
        }
    }
    if let Some(parent) = path.parent() {
        fs::create_dir_all(parent).map_err(|err| NoteError::new(err.to_string()))?;
    }
    store_guard::ensure_confined(&eff_root, &path)?;
    match meta::create_note_file(&path, &meta::render(note)) {
        Ok(()) => Ok(path),
        Err(err) if err.kind() == std::io::ErrorKind::AlreadyExists => Err(NoteError::new(
            format!("note already exists: {note_id} (pick another id)"),
        )),
        Err(err) => Err(NoteError::new(err.to_string())),
    }
}

pub fn ensure_store(root: &Path) -> NoteResult<PathBuf> {
    let path = note_path(root, "_shared/report-format")?;
    store_guard::ensure_confined(root, &path)?;
    fs::create_dir_all(root.join("_shared")).map_err(|err| NoteError::new(err.to_string()))?;
    store_guard::ensure_confined(root, &path)?;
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
    match meta::create_note_file(&path, &meta::render(&note)) {
        Ok(()) => Ok(root.to_path_buf()),
        Err(err) if err.kind() == std::io::ErrorKind::AlreadyExists => Ok(root.to_path_buf()),
        Err(err) => Err(NoteError::new(err.to_string())),
    }
}

/// The store for a write (`relatum new`, `relatum_new`). With none, the
/// write creates it where `init` would (`SWARMNOTES_DIR`, else
/// `.swarmnotes/` in the active project root); the second value is then the
/// new store's path, so the caller can say so once.
pub fn root_for_write() -> NoteResult<(PathBuf, Option<String>)> {
    crate::root_resolve::root_for_write_with(&crate::root_resolve::StoreContext::default())
}

/// What a write that created the store says about it, once.
pub fn created_text(shown: &str) -> String {
    format!("{shown} (there was no store; it now also holds _shared/report-format)")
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
