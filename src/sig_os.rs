//! OS-level trust discovery for immutable-note verification.
//!
//! Resolves the account's signers file (`<os-account-home>/.config/sigillum/allowed_signers`)
//! and the system `ssh-keygen` binary by absolute path without reading `HOME`,
//! `USERPROFILE`, `PATH`, `SystemRoot`, `ProgramData`, or `SIGILLUM_BIN`.

use std::ffi::OsString;
use std::fs;
use std::io::ErrorKind;
use std::path::{Path, PathBuf};

/// Strip Windows verbatim prefixes (`\\?\`, `//?/`, and case-insensitive
/// `\\?\UNC\` / `//?/UNC/`) so paths handed to `ssh-keygen` work with both
/// Windows OpenSSH and Git's `ssh-keygen`.
pub fn plain_path(path: &Path) -> PathBuf {
    #[cfg(windows)]
    {
        let text = path.to_string_lossy();
        let bytes = text.as_bytes();
        if bytes.len() >= 8
            && (bytes.starts_with(br"\\?\") || bytes.starts_with(b"//?/"))
            && bytes[4..8].eq_ignore_ascii_case(b"unc\\")
        {
            return PathBuf::from(format!(r"\\{}", &text[8..]));
        }
        if bytes.len() >= 8
            && (bytes.starts_with(br"\\?\") || bytes.starts_with(b"//?/"))
            && bytes[4..8].eq_ignore_ascii_case(b"unc/")
        {
            return PathBuf::from(format!(r"\\{}", &text[8..]));
        }
        if let Some(rest) = text
            .strip_prefix(r"\\?\")
            .or_else(|| text.strip_prefix("//?/"))
        {
            return PathBuf::from(rest);
        }
        path.to_path_buf()
    }
    #[cfg(not(windows))]
    {
        path.to_path_buf()
    }
}

/// Home directory the operating system records for the current account,
/// ignoring `HOME` and `USERPROFILE`. Returns `None` when none is recorded or
/// the recorded path is not absolute.
pub fn os_account_home() -> Option<PathBuf> {
    let home = os_account_home_raw()?;
    let home = plain_path(&home);
    home.is_absolute().then_some(home)
}

/// User-level signers file: `<os-account-home>/.config/sigillum/allowed_signers`.
pub fn user_signers_file() -> Option<PathBuf> {
    os_account_home().map(|home| {
        home.join(".config")
            .join("sigillum")
            .join("allowed_signers")
    })
}

/// True when `meta` is a symlink or (on Windows) any NTFS reparse point
/// including unprivileged directory junctions (`FILE_ATTRIBUTE_REPARSE_POINT`).
pub fn is_symlink_or_reparse(meta: &fs::Metadata) -> bool {
    if meta.file_type().is_symlink() {
        return true;
    }
    #[cfg(windows)]
    {
        use std::os::windows::fs::MetadataExt;
        const FILE_ATTRIBUTE_REPARSE_POINT: u32 = 0x0400;
        (meta.file_attributes() & FILE_ATTRIBUTE_REPARSE_POINT) != 0
    }
    #[cfg(not(windows))]
    {
        false
    }
}

/// Inspect a signers file path for `ready --json`:
/// `"present"`, `"missing"`, or `"unusable: <why>"`.
pub fn signers_file_state(path: Option<&Path>) -> String {
    let Some(path) = path else {
        return "unusable: account has no home directory on record".to_string();
    };
    if let Some(why) = symlink_parent_reason(path) {
        return format!("unusable: {why}");
    }
    match fs::symlink_metadata(path) {
        Err(err) if err.kind() == ErrorKind::NotFound => "missing".to_string(),
        Err(err) => format!("unusable: {err}"),
        Ok(meta) if is_symlink_or_reparse(&meta) => "unusable: symlink".to_string(),
        Ok(meta) if !meta.is_file() => "unusable: not a regular file".to_string(),
        Ok(_) => match fs::File::open(path) {
            Ok(_) => "present".to_string(),
            Err(err) => format!("unusable: {err}"),
        },
    }
}

/// Check whether any ancestor directory of `signers_path` (walking up to the
/// OS account home, covering both `.config/sigillum` and `.config`, or
/// parent/grandparent for custom test paths) is a symlink or Windows NTFS
/// junction/reparse point.
pub fn symlink_parent_reason(signers_path: &Path) -> Option<&'static str> {
    let stop_at = os_account_home().filter(|home| lexical_starts_with(signers_path, home));
    symlink_ancestor_reason_until(signers_path, stop_at.as_deref())
}

#[cfg(target_os = "macos")]
fn is_macos_system_root_symlink(dir: &Path, meta: &fs::Metadata) -> bool {
    use std::os::unix::fs::MetadataExt;
    meta.file_type().is_symlink()
        && meta.uid() == 0
        && dir.to_str().is_some_and(|s| {
            s.eq_ignore_ascii_case("/tmp")
                || s.eq_ignore_ascii_case("/var")
                || s.eq_ignore_ascii_case("/etc")
        })
}

/// Walk ancestor directories of `path` strictly below `stop_at` (using pure
/// lexical path comparison — NEVER `fs::canonicalize` before checking
/// symlinks/reparse points, so a symlink or junction targeting `stop_at` is
/// always inspected and rejected).
pub fn symlink_ancestor_reason_until(path: &Path, stop_at: Option<&Path>) -> Option<&'static str> {
    check_ancestors_with(path, stop_at, |dir| {
        fs::symlink_metadata(dir).is_ok_and(|meta| {
            #[cfg(target_os = "macos")]
            if is_macos_system_root_symlink(dir, &meta) {
                return false;
            }
            is_symlink_or_reparse(&meta)
        })
    })
}

/// Pure ancestor walker parameterized by `is_unsafe_dir` so stop-boundary
/// ordering and ancestor coverage are directly unit-testable without OS
/// symlink privileges.
pub fn check_ancestors_with<F>(
    path: &Path,
    stop_at: Option<&Path>,
    mut is_unsafe_dir: F,
) -> Option<&'static str>
where
    F: FnMut(&Path) -> bool,
{
    let mut cursor = path.parent();
    let mut depth = 0usize;
    while let Some(dir) = cursor {
        if let Some(stop) = stop_at {
            if lexical_same_path(dir, stop) || !lexical_starts_with(dir, stop) {
                break;
            }
        } else if depth >= 2 || dir.parent().is_none() {
            break;
        }
        if is_unsafe_dir(dir) {
            return Some("ancestor directory is a symlink or junction");
        }
        depth += 1;
        cursor = dir.parent();
    }
    None
}

fn lexical_components(path: &Path) -> Vec<String> {
    let plain = plain_path(path);
    plain
        .components()
        .filter_map(|c| {
            let s = c.as_os_str().to_string_lossy();
            if s.is_empty() || s == "." {
                return None;
            }
            #[cfg(any(windows, target_os = "macos"))]
            {
                Some(s.to_ascii_lowercase())
            }
            #[cfg(not(any(windows, target_os = "macos")))]
            {
                Some(s.into_owned())
            }
        })
        .collect()
}

fn lexical_same_path(a: &Path, b: &Path) -> bool {
    lexical_components(a) == lexical_components(b)
}

fn lexical_starts_with(path: &Path, base: &Path) -> bool {
    let p = lexical_components(path);
    let b = lexical_components(base);
    !b.is_empty() && p.len() >= b.len() && p[..b.len()] == b[..]
}

/// Trusted system `ssh-keygen` binary by absolute path. Never reads `PATH` or
/// `SIGILLUM_BIN`.
pub fn system_verifier() -> Option<PathBuf> {
    #[cfg(windows)]
    {
        let sys_dir = windows_system_directory()?;
        let mut candidates = vec![sys_dir.join("OpenSSH").join("ssh-keygen.exe")];
        if let Some(drive) = windows_drive_prefix(&sys_dir) {
            candidates.push(PathBuf::from(format!(
                r"{drive}\Program Files\Git\usr\bin\ssh-keygen.exe"
            )));
        }
        for candidate in candidates {
            if let Ok(meta) = fs::symlink_metadata(&candidate) {
                if !is_symlink_or_reparse(&meta) && meta.is_file() {
                    return Some(plain_path(&candidate));
                }
            }
        }
        None
    }
    #[cfg(unix)]
    {
        use std::os::unix::fs::MetadataExt;
        const CANDIDATES: &[&str] = &[
            "/usr/bin/ssh-keygen",
            "/bin/ssh-keygen",
            "/usr/local/bin/ssh-keygen",
            "/run/current-system/sw/bin/ssh-keygen",
        ];
        for cand in CANDIDATES {
            let path = Path::new(cand);
            let Ok(lmeta) = fs::symlink_metadata(path) else {
                continue;
            };
            if lmeta.file_type().is_symlink() && lmeta.uid() != 0 {
                continue;
            }
            let Ok(meta) = fs::metadata(path) else {
                continue;
            };
            if meta.is_file() && meta.uid() == 0 && (meta.mode() & 0o022) == 0 {
                return Some(path.to_path_buf());
            }
        }
        None
    }
    #[cfg(not(any(windows, unix)))]
    {
        None
    }
}

/// Minimal environment passed to `ssh-keygen` after `.env_clear()`.
/// On Windows, System32 `ssh-keygen` exits 255 without `ProgramData`; both
/// `SystemRoot` and `ProgramData` are derived from `GetSystemDirectoryW`,
/// never from the process environment.
pub fn verifier_env() -> Vec<(&'static str, OsString)> {
    #[cfg(windows)]
    {
        let mut vars = Vec::new();
        if let Some(sys_dir) = windows_system_directory() {
            if let Some(sys_root) = sys_dir.parent() {
                vars.push(("SystemRoot", plain_path(sys_root).into_os_string()));
            }
            if let Some(drive) = windows_drive_prefix(&sys_dir) {
                vars.push((
                    "ProgramData",
                    OsString::from(format!(r"{drive}\ProgramData")),
                ));
            }
        }
        vars
    }
    #[cfg(not(windows))]
    {
        Vec::new()
    }
}

/// Any per-project `allowed_signers` files (`.swarmnotes/allowed_signers`,
/// shared tier `allowed_signers`, or `<project>/.agent/allowed_signers`) that
/// are now ignored in favor of the user-level signers file.
pub fn ignored_project_signers(root: &Path) -> Vec<PathBuf> {
    let mut candidates = vec![root.join("allowed_signers")];
    if let Some(tier) = crate::store::shared_tier(root) {
        candidates.push(tier.store_dir.join("allowed_signers"));
    }
    if let Some(project) = root.parent() {
        candidates.push(project.join(".agent").join("allowed_signers"));
    }
    let mut out: Vec<PathBuf> = Vec::new();
    for path in candidates {
        if fs::symlink_metadata(&path).is_ok() {
            let shown = plain_path(&path);
            let dup = out.iter().any(|seen| same_file_path(seen, &shown));
            if !dup {
                out.push(shown);
            }
        }
    }
    out
}

fn same_file_path(a: &Path, b: &Path) -> bool {
    let left = fs::canonicalize(a).unwrap_or_else(|_| a.to_path_buf());
    let right = fs::canonicalize(b).unwrap_or_else(|_| b.to_path_buf());
    #[cfg(windows)]
    {
        left.to_string_lossy().to_ascii_lowercase() == right.to_string_lossy().to_ascii_lowercase()
    }
    #[cfg(not(windows))]
    {
        left == right
    }
}

#[cfg(windows)]
fn windows_drive_prefix(path: &Path) -> Option<String> {
    let text = plain_path(path).to_string_lossy().into_owned();
    let bytes = text.as_bytes();
    if bytes.len() >= 2 && bytes[0].is_ascii_alphabetic() && bytes[1] == b':' {
        Some(text[..2].to_string())
    } else {
        None
    }
}

#[cfg(windows)]
fn windows_system_directory() -> Option<PathBuf> {
    use std::os::windows::ffi::OsStringExt;
    extern "system" {
        fn GetSystemDirectoryW(buf: *mut u16, size: u32) -> u32;
    }
    let needed = unsafe { GetSystemDirectoryW(std::ptr::null_mut(), 0) };
    if needed == 0 {
        return None;
    }
    let mut buf = vec![0u16; needed as usize + 1];
    let written = unsafe { GetSystemDirectoryW(buf.as_mut_ptr(), buf.len() as u32) };
    if written == 0 || written as usize >= buf.len() {
        return None;
    }
    let path = PathBuf::from(OsString::from_wide(&buf[..written as usize]));
    path.is_absolute().then_some(path)
}

#[cfg(windows)]
fn os_account_home_raw() -> Option<PathBuf> {
    use std::ffi::c_void;
    use std::os::windows::ffi::OsStringExt;
    const TOKEN_QUERY: u32 = 0x0008;
    #[link(name = "kernel32")]
    extern "system" {
        fn GetCurrentProcess() -> *mut c_void;
        fn CloseHandle(handle: *mut c_void) -> i32;
    }
    #[link(name = "advapi32")]
    extern "system" {
        fn OpenProcessToken(
            process: *mut c_void,
            desired_access: u32,
            token: *mut *mut c_void,
        ) -> i32;
    }
    #[link(name = "userenv")]
    extern "system" {
        fn GetUserProfileDirectoryW(
            token: *mut c_void,
            profile_dir: *mut u16,
            size: *mut u32,
        ) -> i32;
    }
    let mut token: *mut c_void = std::ptr::null_mut();
    let opened = unsafe { OpenProcessToken(GetCurrentProcess(), TOKEN_QUERY, &mut token) };
    if opened == 0 || token.is_null() {
        return None;
    }
    let mut size: u32 = 0;
    unsafe {
        GetUserProfileDirectoryW(token, std::ptr::null_mut(), &mut size);
    }
    let result = if size > 0 {
        let mut buf = vec![0u16; size as usize];
        let ok = unsafe { GetUserProfileDirectoryW(token, buf.as_mut_ptr(), &mut size) };
        if ok != 0 {
            let len = buf.iter().position(|&c| c == 0).unwrap_or(buf.len());
            (len > 0).then(|| PathBuf::from(OsString::from_wide(&buf[..len])))
        } else {
            None
        }
    } else {
        None
    };
    unsafe {
        CloseHandle(token);
    }
    result
}

#[cfg(unix)]
fn os_account_home_raw() -> Option<PathBuf> {
    use std::ffi::{c_char, CStr, OsStr};
    use std::os::unix::ffi::OsStrExt;
    #[cfg(target_os = "macos")]
    #[repr(C)]
    struct Passwd {
        pw_name: *mut c_char,
        pw_passwd: *mut c_char,
        pw_uid: u32,
        pw_gid: u32,
        pw_change: isize,
        pw_class: *mut c_char,
        pw_gecos: *mut c_char,
        pw_dir: *mut c_char,
        pw_shell: *mut c_char,
        pw_expire: isize,
    }
    #[cfg(not(target_os = "macos"))]
    #[repr(C)]
    struct Passwd {
        pw_name: *mut c_char,
        pw_passwd: *mut c_char,
        pw_uid: u32,
        pw_gid: u32,
        pw_gecos: *mut c_char,
        pw_dir: *mut c_char,
        pw_shell: *mut c_char,
    }
    extern "C" {
        fn getuid() -> u32;
        fn getpwuid_r(
            uid: u32,
            pwd: *mut Passwd,
            buf: *mut c_char,
            buflen: usize,
            result: *mut *mut Passwd,
        ) -> i32;
    }
    const ERANGE: i32 = 34;
    let uid = unsafe { getuid() };
    let mut cap = 4096usize;
    while cap <= 1024 * 1024 {
        let mut pwd = std::mem::MaybeUninit::<Passwd>::zeroed();
        let mut buf = vec![0u8; cap];
        let mut result: *mut Passwd = std::ptr::null_mut();
        let rc = unsafe {
            getpwuid_r(
                uid,
                pwd.as_mut_ptr(),
                buf.as_mut_ptr().cast::<c_char>(),
                buf.len(),
                &mut result,
            )
        };
        if rc == 0 {
            if result.is_null() {
                return None;
            }
            let dir_ptr = unsafe { (*result).pw_dir };
            if dir_ptr.is_null() {
                return None;
            }
            let bytes = unsafe { CStr::from_ptr(dir_ptr) }.to_bytes();
            if bytes.is_empty() {
                return None;
            }
            return Some(PathBuf::from(OsStr::from_bytes(bytes)));
        }
        if rc != ERANGE {
            return None;
        }
        cap *= 2;
    }
    None
}

#[cfg(not(any(windows, unix)))]
fn os_account_home_raw() -> Option<PathBuf> {
    None
}

#[cfg(all(test, target_os = "macos"))]
mod macos_tests {
    use super::*;
    use std::os::unix::fs::symlink;

    #[test]
    fn macos_root_symlinks_allowed_and_user_symlink_rejected() {
        let base = PathBuf::from(format!("/tmp/relatum-sig-os-macos-{}", std::process::id()));
        let _ = fs::remove_dir_all(&base);
        fs::create_dir_all(&base).unwrap();
        let signers = base.join("allowed_signers");
        fs::write(&signers, "alice ssh-ed25519 AAAA\n").unwrap();

        // /tmp -> private/tmp is a root-owned macOS system symlink and must not fail depth-1 check.
        assert_eq!(symlink_ancestor_reason_until(&signers, None), None);

        // A user-created symlink parent under /tmp must still be rejected.
        let link_dir = base.join("link-parent");
        symlink(&base, &link_dir).unwrap();
        let via_link = link_dir.join("allowed_signers");
        assert!(symlink_ancestor_reason_until(&via_link, None).is_some());

        let _ = fs::remove_dir_all(&base);
    }

    #[test]
    fn macos_lexical_stop_folds_case_for_apfs() {
        let home = Path::new("/Users/Alice");
        let signers = Path::new("/users/alice/.config/sigillum/allowed_signers");
        let mut visited = Vec::new();
        let res = check_ancestors_with(signers, Some(home), |dir| {
            visited.push(dir.to_path_buf());
            false
        });
        assert_eq!(res, None);
        assert_eq!(
            visited,
            vec![
                PathBuf::from("/users/alice/.config/sigillum"),
                PathBuf::from("/users/alice/.config"),
            ]
        );
    }
}
