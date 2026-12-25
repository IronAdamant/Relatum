//! Dynamic per-call `project_root` resolution, git-root discovery, explicit
//! `--store` / `SWARMNOTES_DIR` / `RELATUM_STORE` overrides, and hard refusal
//! of `$HOME` and filesystem roots via `crate::velum::root`.
//!
//! Precedence (highest to lowest):
//! 1. Explicit `--store` CLI flag
//! 2. Explicit per-call `project_root` (CLI `--project-root` or MCP `project_root`)
//! 3. Environment store override (`SWARMNOTES_DIR`, then `RELATUM_STORE`)
//! 4. Process current working directory (nearest git root, or non-git fixture dir)
//!
//! Every resolved path is validated against `$HOME` and filesystem roots unless
//! `allow_home_root == true`, and ancestor walks stop before `$HOME` / roots so
//! non-git subdirectories never accidentally anchor on `$HOME/.swarmnotes`.

use crate::error::{NoteError, NoteResult};
use crate::grammar::DIR_NAME;
use crate::store;
use crate::velum::root as vroot;
use std::fs;
use std::path::{Path, PathBuf};

/// Per-call store location and safety override options shared by CLI and MCP.
#[derive(Debug, Clone, Default, PartialEq, Eq)]
pub struct StoreContext {
    /// Explicit store directory from CLI `--store`.
    pub store_override: Option<PathBuf>,
    /// Per-call project root from CLI `--project-root` or MCP `project_root`.
    pub project_root: Option<PathBuf>,
    /// Explicit override permitting `$HOME` or filesystem roots.
    pub allow_home_root: bool,
}

/// Detailed store discovery outcome used by both normal commands and `ready`.
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum LocateOutcome {
    /// An existing store directory was found.
    Found {
        store: PathBuf,
        project_root: Option<PathBuf>,
    },
    /// No `.swarmnotes/` exists yet under a valid project/working directory.
    Missing {
        search_dir: PathBuf,
        project_root: Option<PathBuf>,
    },
    /// An explicit `--store`, `SWARMNOTES_DIR`, or `RELATUM_STORE` path does not exist yet.
    MissingConfiguredStore { label: String, path: PathBuf },
}

/// Check `SWARMNOTES_DIR`, then `RELATUM_STORE` for an explicit store path.
pub fn explicit_store_env() -> Option<(&'static str, PathBuf)> {
    for var in ["SWARMNOTES_DIR", "RELATUM_STORE"] {
        if let Some(val) = std::env::var_os(var) {
            let trimmed = val.to_string_lossy().trim().to_string();
            if !trimmed.is_empty() {
                return Some((var, PathBuf::from(trimmed)));
            }
        }
    }
    None
}

/// Validate a candidate store or root path via `velum::root::validate_root_path`.
pub fn validate_path(path: &Path, allow_home_root: bool) -> NoteResult<PathBuf> {
    vroot::validate_root_path(path, allow_home_root).map_err(|err| NoteError::new(err.to_string()))
}

/// Resolve `start` into `(project_root, is_git_repo)`, discovering the nearest
/// `.git` directory or worktree file while hard-refusing `$HOME` and filesystem
/// roots unless `allow_home_root == true`. Non-git directories (such as test
/// fixtures) fall back cleanly without breaking.
pub fn resolve_project_dir(start: &Path, allow_home_root: bool) -> NoteResult<(PathBuf, bool)> {
    let sanitized = validate_path(start, allow_home_root)?;
    let resolved = absolutize(&sanitized)?;
    // Re-validate after absolutizing/canonicalizing so `.` or symlinks to `$HOME` are caught.
    validate_path(&resolved, allow_home_root)?;

    match vroot::discover_git_root(&resolved, allow_home_root) {
        Ok(git_root) => Ok((git_root, true)),
        Err(vroot::RootError::NotGitRepo(_)) => Ok((resolved, false)),
        Err(vroot::RootError::HomeDirRefused(anc))
        | Err(vroot::RootError::FilesystemRootRefused(anc)) => {
            // If an ancestor strictly above a valid non-home working directory
            // happens to be a dotfiles repo at `$HOME/.git`, stay in non-git
            // mode instead of anchoring on `$HOME`.
            if !same_path_lexical(&anc, &resolved) {
                Ok((resolved, false))
            } else {
                Err(NoteError::new(
                    vroot::validate_root_path(&resolved, allow_home_root)
                        .unwrap_err()
                        .to_string(),
                ))
            }
        }
        Err(err) => Err(NoteError::new(err.to_string())),
    }
}

/// Locate the active store (if any) honoring `ctx` without creating any files.
pub fn locate_detailed(ctx: &StoreContext) -> NoteResult<LocateOutcome> {
    if let Some(raw) = &ctx.store_override {
        let clean = validate_path(raw, ctx.allow_home_root)?;
        if clean.is_dir() {
            return Ok(LocateOutcome::Found {
                project_root: clean.parent().map(Path::to_path_buf),
                store: clean,
            });
        }
        return Ok(LocateOutcome::MissingConfiguredStore {
            label: format!("--store={}", raw.display()),
            path: clean,
        });
    }

    if let Some(raw_pr) = &ctx.project_root {
        let (proj_root, is_git) = resolve_project_dir(raw_pr, ctx.allow_home_root)?;
        let start = absolutize(&validate_path(raw_pr, ctx.allow_home_root)?)?;
        let walk_from = if start.is_file() {
            start.parent().unwrap_or(&start)
        } else {
            start.as_path()
        };
        if let Some(found) = walk_for_store(walk_from, &proj_root, is_git, ctx.allow_home_root) {
            return Ok(LocateOutcome::Found {
                store: found,
                project_root: Some(proj_root),
            });
        }
        return Ok(LocateOutcome::Missing {
            search_dir: proj_root.clone(),
            project_root: Some(proj_root),
        });
    }

    if let Some((var, raw)) = explicit_store_env() {
        let clean = validate_path(&raw, ctx.allow_home_root)?;
        if clean.is_dir() {
            return Ok(LocateOutcome::Found {
                project_root: clean.parent().map(Path::to_path_buf),
                store: clean,
            });
        }
        return Ok(LocateOutcome::MissingConfiguredStore {
            label: format!("{var}={}", raw.display()),
            path: clean,
        });
    }

    let here = std::env::current_dir().map_err(|err| NoteError::new(err.to_string()))?;
    let here = store::canonical_dir(here);
    let (proj_root, is_git) = resolve_project_dir(&here, ctx.allow_home_root)?;
    if let Some(found) = walk_for_store(&here, &proj_root, is_git, ctx.allow_home_root) {
        return Ok(LocateOutcome::Found {
            store: found,
            project_root: Some(proj_root),
        });
    }
    Ok(LocateOutcome::Missing {
        search_dir: here,
        project_root: Some(proj_root),
    })
}

/// Locate the active store for read operations. Fails if an explicit store env
/// or `--store` points to a non-existent directory, or if `$HOME`/root is refused.
pub fn locate_with(ctx: &StoreContext) -> NoteResult<Option<PathBuf>> {
    match locate_detailed(ctx)? {
        LocateOutcome::Found { store, .. } => Ok(Some(store)),
        LocateOutcome::Missing { .. } => Ok(None),
        LocateOutcome::MissingConfiguredStore { label, .. } => {
            Err(NoteError::new(format!("{label} is not a directory")))
        }
    }
}

/// Find an existing store for read commands, returning the standard missing-store hint.
pub fn find_root_with(ctx: &StoreContext) -> NoteResult<PathBuf> {
    match locate_with(ctx)? {
        Some(root) => Ok(root),
        None => {
            let prog = crate::prog::current_prog();
            Err(NoteError::new(format!(
                "no {DIR_NAME}/ found (`{prog} new` with a first note creates it; or run `{prog} init`, or set SWARMNOTES_DIR)"
            )))
        }
    }
}

/// Resolve or lazily create the store for write commands (`new`, `append`, `supersede`).
/// Never swallows `$HOME` or filesystem-root refusal errors.
pub fn root_for_write_with(ctx: &StoreContext) -> NoteResult<(PathBuf, Option<String>)> {
    match locate_detailed(ctx)? {
        LocateOutcome::Found { store, .. } => Ok((store, None)),
        LocateOutcome::MissingConfiguredStore { label, path } => {
            fs::create_dir_all(&path)
                .map_err(|err| NoteError::new(format!("{label} cannot be created: {err}")))?;
            let root = store::ensure_store(&path)?;
            let shown = store::canonical_dir(root.clone()).display().to_string();
            Ok((root, Some(shown)))
        }
        LocateOutcome::Missing {
            search_dir,
            project_root,
        } => {
            let base = project_root.unwrap_or(search_dir);
            validate_path(&base, ctx.allow_home_root)?;
            let target = base.join(DIR_NAME);
            let root = store::ensure_store(&target)?;
            let shown = store::canonical_dir(root.clone()).display().to_string();
            Ok((root, Some(shown)))
        }
    }
}

/// Resolve the store directory for CLI `relatum init [path]`.
pub fn cli_init_store(path: &str, ctx: &StoreContext) -> NoteResult<(PathBuf, String)> {
    if let Some(raw) = &ctx.store_override {
        let clean = validate_path(raw, ctx.allow_home_root)?;
        let root = store::ensure_store(&clean)?;
        return Ok((root.clone(), root.display().to_string()));
    }
    if let Some(raw_pr) = &ctx.project_root {
        let (proj_root, _) = resolve_project_dir(raw_pr, ctx.allow_home_root)?;
        let target = proj_root.join(DIR_NAME);
        let root = store::ensure_store(&target)?;
        return Ok((root.clone(), root.display().to_string()));
    }
    let raw = if path.is_empty() { "." } else { path };
    let candidate = Path::new(raw);
    let abs = absolutize(&validate_path(candidate, ctx.allow_home_root)?)?;
    validate_path(&abs, ctx.allow_home_root)?;
    let target = candidate.join(DIR_NAME);
    let root = store::ensure_store(&target)?;
    Ok((root, store::init_display(path)))
}

/// Resolve the store directory for MCP `relatum_init`.
pub fn mcp_init_store(path: &str, ctx: &StoreContext) -> NoteResult<PathBuf> {
    if let Some(raw_pr) = &ctx.project_root {
        let (proj_root, _) = resolve_project_dir(raw_pr, ctx.allow_home_root)?;
        let trimmed = path.trim();
        if trimmed.is_empty() {
            return Err(NoteError::new(format!(
                "{} refused empty path",
                crate::prog::tool("init")
            )));
        }
        if trimmed != "." {
            let req = absolutize(&validate_path(Path::new(trimmed), ctx.allow_home_root)?)?;
            let store_dir = proj_root.join(DIR_NAME);
            if !same_path_lexical(&req, &proj_root) && !same_path_lexical(&req, &store_dir) {
                return Err(NoteError::new(format!(
                    "{} only creates a store in the resolved project_root ({}). Refusing {}.",
                    crate::prog::tool("init"),
                    proj_root.display(),
                    crate::pystr::py_repr(path)
                )));
            }
        }
        return store::ensure_store(&proj_root.join(DIR_NAME));
    }

    let store_path = crate::mcp_support::store_for_init(path)?;
    // Refuse initializing inside `$HOME` or a filesystem root unless overridden.
    let base = if store_path.file_name().is_some_and(|name| name == DIR_NAME) {
        store_path.parent().unwrap_or(&store_path)
    } else {
        store_path.as_path()
    };
    validate_path(base, ctx.allow_home_root)?;
    store::ensure_store(&store_path)
}

fn walk_for_store(
    start: &Path,
    project_root: &Path,
    is_git: bool,
    allow_home_root: bool,
) -> Option<PathBuf> {
    let mut cursor = Some(start);
    while let Some(dir) = cursor {
        if !allow_home_root && (vroot::is_home_dir(dir) || vroot::is_filesystem_root(dir)) {
            break;
        }
        let candidate = dir.join(DIR_NAME);
        if candidate.is_dir() {
            return Some(candidate);
        }
        if is_git && same_path_lexical(dir, project_root) {
            break;
        }
        cursor = dir.parent();
    }
    None
}

fn absolutize(path: &Path) -> NoteResult<PathBuf> {
    if let Ok(canon) = fs::canonicalize(path) {
        return Ok(vroot::strip_verbatim_prefix(&canon));
    }
    if path.is_absolute() {
        return Ok(vroot::strip_verbatim_prefix(path));
    }
    let cwd = std::env::current_dir().map_err(|err| NoteError::new(err.to_string()))?;
    Ok(vroot::strip_verbatim_prefix(&cwd.join(path)))
}

fn same_path_lexical(a: &Path, b: &Path) -> bool {
    let a = vroot::normalize_separators(&store::canonical_dir(a.to_path_buf()));
    let b = vroot::normalize_separators(&store::canonical_dir(b.to_path_buf()));
    let a = a.trim_end_matches('/');
    let b = b.trim_end_matches('/');
    if cfg!(windows) {
        a.eq_ignore_ascii_case(b)
    } else {
        a == b
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn scratch(tag: &str) -> PathBuf {
        static SEQ: std::sync::atomic::AtomicUsize = std::sync::atomic::AtomicUsize::new(0);
        let dir = std::env::temp_dir().join(format!(
            "relatum-root-{tag}-{}-{}-{}",
            std::process::id(),
            SEQ.fetch_add(1, std::sync::atomic::Ordering::Relaxed),
            std::time::SystemTime::now()
                .duration_since(std::time::UNIX_EPOCH)
                .unwrap()
                .as_nanos()
        ));
        fs::create_dir_all(&dir).unwrap();
        dir
    }

    #[test]
    fn refuses_home_and_filesystem_roots_unless_allowed() {
        for bad in [
            Path::new("/"),
            Path::new("/Users/alice"),
            Path::new("/home/bob"),
        ] {
            let err = resolve_project_dir(bad, false).unwrap_err();
            assert!(
                err.message.contains("refusing") && err.message.contains("allow_home_root"),
                "{}: {}",
                bad.display(),
                err.message
            );
            assert!(validate_path(bad, true).is_ok());
        }
        let win_home = Path::new(r"C:\Users\miko5");
        assert!(validate_path(win_home, false).is_err());
        assert!(validate_path(win_home, true).is_ok());
    }

    #[test]
    fn discovers_git_dir_and_worktree_gitfile_and_falls_back_on_non_git() {
        let base = scratch("git");
        let repo = base.join("my-repo");
        let nested = repo.join("crates").join("sub");
        fs::create_dir_all(repo.join(".git")).unwrap();
        fs::create_dir_all(&nested).unwrap();

        let (found, is_git) = resolve_project_dir(&nested, false).unwrap();
        assert!(is_git);
        assert!(
            same_path_lexical(&found, &repo),
            "{} vs {}",
            found.display(),
            repo.display()
        );

        // Linked worktree `.git` file with `gitdir:` header.
        let wt = base.join("wt-repo");
        let wt_sub = wt.join("src");
        fs::create_dir_all(&wt_sub).unwrap();
        fs::write(
            wt.join(".git"),
            "gitdir: ../my-repo/.git/worktrees/wt-repo\n",
        )
        .unwrap();
        let (wt_found, wt_git) = resolve_project_dir(&wt_sub, false).unwrap();
        assert!(wt_git);
        assert!(same_path_lexical(&wt_found, &wt));

        // Non-git temp directory falls back cleanly without error.
        let plain = base.join("plain-fixture");
        fs::create_dir_all(&plain).unwrap();
        let (plain_found, plain_git) = resolve_project_dir(&plain, false).unwrap();
        assert!(!plain_git);
        assert!(same_path_lexical(&plain_found, &plain));

        let _ = fs::remove_dir_all(base);
    }
}
