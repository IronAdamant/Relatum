//! Store confinement guards preventing symlink and NTFS junction/reparse-point
//! escapes outside `.swarmnotes/`.
//!
//! First principles: every read, walk, create, edit, append, or supersede path
//! under a store root (`eff_root`) must traverse only real directories and
//! regular files within `eff_root`. Checking `symlink_metadata` (never
//! following links) on every path component from `eff_root` to leaf AND
//! verifying that the deepest existing canonical ancestor stays inside
//! canonical `eff_root` closes both directory-junction escapes and file-symlink
//! escapes on Windows and Unix.

use crate::error::{NoteError, NoteResult};
use crate::sig_os;
use std::fs;
use std::io::ErrorKind;
use std::path::{Component, Path, PathBuf};

/// Return `true` when `path` exists as a regular file and is NOT a symlink or
/// Windows NTFS reparse point.
pub fn is_regular_file(path: &Path) -> bool {
    fs::symlink_metadata(path)
        .is_ok_and(|meta| !sig_os::is_symlink_or_reparse(&meta) && meta.is_file())
}

/// Return `true` when `dir` exists as a non-symlink/non-reparse directory
/// confined inside `eff_root`.
pub fn is_confined_dir(eff_root: &Path, dir: &Path) -> bool {
    ensure_confined(eff_root, dir).is_ok()
        && fs::symlink_metadata(dir)
            .is_ok_and(|meta| !sig_os::is_symlink_or_reparse(&meta) && meta.is_dir())
}

/// Return `true` when `path` exists as a regular non-symlink/non-reparse file
/// confined inside `eff_root`.
pub fn is_regular_confined_file(eff_root: &Path, path: &Path) -> bool {
    ensure_confined(eff_root, path).is_ok() && is_regular_file(path)
}

/// Verify that `target` stays strictly inside `eff_root`:
/// 1. `target` must lexically descend from `eff_root` with no `..` traversal.
/// 2. Neither `eff_root` nor ANY existing component from `eff_root` down to
///    `target` may be a symlink or Windows NTFS reparse point/junction.
/// 3. When `eff_root` exists on disk, the canonical path of the deepest
///    existing component must start with the canonical path of `eff_root`.
pub fn ensure_confined(eff_root: &Path, target: &Path) -> NoteResult<()> {
    #[cfg(windows)]
    {
        for attempt in 0..25 {
            match ensure_confined_once(eff_root, target) {
                Err(ConfineErr::TransientWinRename) if attempt < 24 => {
                    std::thread::sleep(std::time::Duration::from_millis(2));
                }
                Err(ConfineErr::TransientWinRename) => {
                    return Err(NoteError::new(format!(
                        "refusing path escaping store root: {}",
                        target.display()
                    )));
                }
                Err(ConfineErr::Fatal(err)) => return Err(err),
                Ok(()) => return Ok(()),
            }
        }
        unreachable!()
    }
    #[cfg(not(windows))]
    {
        match ensure_confined_once(eff_root, target) {
            Ok(()) => Ok(()),
            Err(ConfineErr::Fatal(err)) => Err(err),
            Err(ConfineErr::TransientWinRename) => Err(NoteError::new(format!(
                "refusing path escaping store root: {}",
                target.display()
            ))),
        }
    }
}

enum ConfineErr {
    Fatal(NoteError),
    TransientWinRename,
}

#[cfg(windows)]
fn is_ntfs_posix_deleted(canon: &Path) -> bool {
    canon
        .to_string_lossy()
        .to_ascii_lowercase()
        .contains(r"\$extend\$deleted\")
}

fn ensure_confined_once(eff_root: &Path, target: &Path) -> Result<(), ConfineErr> {
    let rel = target.strip_prefix(eff_root).map_err(|_| {
        ConfineErr::Fatal(NoteError::new(format!(
            "refusing path escaping store root: {}",
            target.display()
        )))
    })?;

    let root_exists = match fs::symlink_metadata(eff_root) {
        Ok(meta) => {
            if sig_os::is_symlink_or_reparse(&meta) {
                return Err(ConfineErr::Fatal(NoteError::new(format!(
                    "refusing symlink or junction at store root: {}",
                    eff_root.display()
                ))));
            }
            true
        }
        Err(err) if err.kind() == ErrorKind::NotFound => false,
        Err(err) => return Err(ConfineErr::Fatal(NoteError::new(err.to_string()))),
    };

    let mut cursor = eff_root.to_path_buf();
    let mut deepest_existing = root_exists.then(|| (eff_root.to_path_buf(), false));
    let mut stopped = !root_exists;

    for comp in rel.components() {
        match comp {
            Component::CurDir => continue,
            Component::Normal(seg) => {
                cursor.push(seg);
                if stopped {
                    continue;
                }
                match fs::symlink_metadata(&cursor) {
                    Ok(meta) => {
                        if sig_os::is_symlink_or_reparse(&meta) {
                            return Err(ConfineErr::Fatal(NoteError::new(format!(
                                "refusing symlink or junction inside store: {}",
                                cursor.display()
                            ))));
                        }
                        deepest_existing = Some((cursor.clone(), meta.is_file()));
                    }
                    Err(err)
                        if matches!(err.kind(), ErrorKind::NotFound | ErrorKind::NotADirectory) =>
                    {
                        stopped = true;
                    }
                    Err(err) => return Err(ConfineErr::Fatal(NoteError::new(err.to_string()))),
                }
            }
            _ => {
                return Err(ConfineErr::Fatal(NoteError::new(format!(
                    "refusing path escaping store root: {}",
                    target.display()
                ))));
            }
        }
    }

    if let Some((existing, is_regular_file)) = deepest_existing {
        let canon_root = fs::canonicalize(eff_root).map_err(|err| {
            ConfineErr::Fatal(NoteError::new(format!("cannot resolve store root: {err}")))
        })?;
        let canon_existing = match fs::canonicalize(&existing) {
            Ok(c) => c,
            Err(err)
                if cfg!(windows)
                    && is_regular_file
                    && (matches!(
                        err.kind(),
                        ErrorKind::NotFound | ErrorKind::PermissionDenied
                    ) || matches!(err.raw_os_error(), Some(5 | 32 | 33))) =>
            {
                return Err(ConfineErr::TransientWinRename);
            }
            Err(err) => {
                return Err(ConfineErr::Fatal(NoteError::new(format!(
                    "cannot resolve store path: {err}"
                ))));
            }
        };
        if !canon_starts_with(&canon_existing, &canon_root) {
            #[cfg(windows)]
            if is_regular_file && is_ntfs_posix_deleted(&canon_existing) {
                return Err(ConfineErr::TransientWinRename);
            }
            return Err(ConfineErr::Fatal(NoteError::new(format!(
                "refusing path escaping store root: {}",
                target.display()
            ))));
        }
    }

    Ok(())
}

/// Verify that `dir` is confined inside `eff_root` and return canonical
/// `eff_root` for reuse across a directory walk.
pub fn ensure_confined_dir(eff_root: &Path, dir: &Path) -> NoteResult<PathBuf> {
    ensure_confined(eff_root, dir)?;
    fs::canonicalize(eff_root)
        .map_err(|err| NoteError::new(format!("cannot resolve store root: {err}")))
}

/// Return `true` when `path` canonicalizes inside `canon_root`.
pub fn is_within_canon_root(path: &Path, canon_root: &Path) -> bool {
    fs::canonicalize(path).is_ok_and(|canon| canon_starts_with(&canon, canon_root))
}

/// Component-wise containment check on canonicalized paths (case-insensitive
/// on Windows, exact on Unix, stripping verbatim prefixes first).
pub fn canon_starts_with(path: &Path, root: &Path) -> bool {
    #[cfg(windows)]
    {
        let p = norm_components(path);
        let r = norm_components(root);
        !r.is_empty() && p.len() >= r.len() && p[..r.len()] == r[..]
    }
    #[cfg(not(windows))]
    {
        path.starts_with(root)
    }
}

#[cfg(windows)]
fn norm_components(path: &Path) -> Vec<String> {
    sig_os::plain_path(path)
        .components()
        .map(|c| c.as_os_str().to_string_lossy().to_ascii_lowercase())
        .collect()
}

/// Compare two paths after canonicalization (case-insensitive on Windows).
pub fn same_path(left: &Path, right: &Path) -> bool {
    let a = canonical_dir(left.to_path_buf());
    let b = canonical_dir(right.to_path_buf());
    #[cfg(windows)]
    {
        a.to_string_lossy().to_ascii_lowercase() == b.to_string_lossy().to_ascii_lowercase()
    }
    #[cfg(not(windows))]
    {
        a == b
    }
}

/// Canonicalize `path` when possible and strip any Windows `\\?\` prefix.
pub fn canonical_dir(path: PathBuf) -> PathBuf {
    match fs::canonicalize(&path) {
        Ok(found) => sig_os::plain_path(&found),
        Err(_) => path,
    }
}

/// Join slash/backslash-separated scope segments onto `root`.
pub fn join_scope_path(root: &Path, scope: &str) -> PathBuf {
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

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn rejects_parent_traversal_and_outside_paths() {
        let root = Path::new("/tmp/relatum-guard-unit");
        assert!(ensure_confined(root, &root.join("..").join("outside.md")).is_err());
        assert!(ensure_confined(root, Path::new("/tmp/other/note.md")).is_err());
        assert!(ensure_confined(root, &root.join("a/b/c.md")).is_ok());
    }

    #[test]
    fn canon_starts_with_enforces_component_boundaries() {
        let root = Path::new(if cfg!(windows) {
            r"\\?\C:\Temp\store"
        } else {
            "/tmp/store"
        });
        let child = Path::new(if cfg!(windows) {
            r"\\?\C:\Temp\store\a\b.md"
        } else {
            "/tmp/store/a/b.md"
        });
        let sibling = Path::new(if cfg!(windows) {
            r"\\?\C:\Temp\store2\a.md"
        } else {
            "/tmp/store2/a.md"
        });
        assert!(canon_starts_with(child, root));
        assert!(canon_starts_with(root, root));
        assert!(!canon_starts_with(sibling, root));
    }
}
