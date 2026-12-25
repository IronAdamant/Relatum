//! Cleanroom leak line scanner with NFKC + invisible-character normalization.
//!
//! First principles: attackers can disguise machine-local paths, home
//! references, UNC shares, `file://` URIs, or repository identifiers using
//! zero-width/invisible Unicode characters (`U+200B`, `U+FEFF`, `U+00AD`, etc.)
//! or fullwidth ASCII/compatibility forms (`Ｃ：\`, `～／`). Normalizing every
//! scanned string via `velum::unicode::strip_invisible` + `nfkc_normalize` +
//! `strip_invisible` before running path and identifier detectors closes
//! Unicode evasion at the root with zero external dependencies.

use crate::velum::unicode::{nfkc_normalize, strip_invisible};

/// Normalize scanned text for cleanroom leak detection: strip invisible/format
/// code points, apply NFKC compatibility folding (fullwidth ASCII/punctuation,
/// math alphanumerics, ligatures, compatibility spaces), and strip any
/// remaining invisibles.
pub fn normalize_for_scan(text: &str) -> String {
    let stripped = strip_invisible(text);
    let folded = nfkc_normalize(&stripped);
    strip_invisible(&folded)
}

/// Scan one line of a universal Tier 1-3 note for machine-local paths, home
/// directory references, UNC shares, `file://` URLs, VCS runtime paths, or
/// enclosing repository identifiers.
pub fn detect_line_leak(line: &str, repo_name: Option<&str>) -> Option<String> {
    let norm = normalize_for_scan(line);
    if let Some(hit) = find_windows_drive_path(&norm) {
        return Some(format!("Windows drive path `{hit}`"));
    }
    if let Some(hit) = find_unc_or_verbatim_path(&norm) {
        return Some(format!("Windows UNC/verbatim path `{hit}`"));
    }
    if let Some(hit) = find_home_var_or_tilde(&norm) {
        return Some(format!("home directory reference `{hit}`"));
    }
    if let Some(hit) = find_posix_abs_path(&norm) {
        return Some(format!("absolute path `{hit}`"));
    }
    if let Some(hit) = find_local_vcs_or_workspace_ref(&norm) {
        return Some(format!("local workspace reference `{hit}`"));
    }
    if let Some(repo) = repo_name {
        let norm_repo = normalize_for_scan(repo);
        if !norm_repo.is_empty() && contains_repo_identifier(&norm, &norm_repo) {
            return Some(format!("repo-specific identifier `{repo}`"));
        }
    }
    None
}

fn is_path_left_boundary(bytes: &[u8], pos: usize) -> bool {
    if pos == 0 {
        return true;
    }
    let prev = bytes[pos - 1];
    !(prev.is_ascii_alphanumeric() || prev == b'_')
}

fn is_posix_left_boundary(bytes: &[u8], pos: usize) -> bool {
    if pos == 0 {
        return true;
    }
    matches!(
        bytes[pos - 1],
        b' ' | b'\t' | b'`' | b'"' | b'\'' | b'(' | b'[' | b'<' | b'=' | b',' | b';' | b':'
    )
}

/// Left boundary for forward-slash UNC paths (`//<host>/<share>`): excludes
/// `:` and `/` so web URLs (`https://example.com/...`) and triple-slash doc
/// comments (`/// ...`) never false-positive.
fn is_unc_slash_left_boundary(bytes: &[u8], pos: usize) -> bool {
    if pos == 0 {
        return true;
    }
    matches!(
        bytes[pos - 1],
        b' ' | b'\t' | b'`' | b'"' | b'\'' | b'(' | b'[' | b'<' | b'=' | b',' | b';'
    )
}

fn token_end(line: &str, start: usize) -> usize {
    let bytes = line.as_bytes();
    let mut end = start;
    while end < bytes.len()
        && !matches!(
            bytes[end],
            b' ' | b'\t' | b'`' | b'"' | b'\'' | b')' | b']' | b'>' | b',' | b';'
        )
    {
        end += 1;
    }
    end
}

fn find_windows_drive_path(line: &str) -> Option<&str> {
    let bytes = line.as_bytes();
    let mut i = 0;
    while i + 2 < bytes.len() {
        if bytes[i].is_ascii_alphabetic()
            && bytes[i + 1] == b':'
            && (bytes[i + 2] == b'\\' || bytes[i + 2] == b'/')
            && is_path_left_boundary(bytes, i)
        {
            // Ignore single-letter URL schemes such as `x://...`.
            let is_url_scheme = bytes[i + 2] == b'/' && i + 3 < bytes.len() && bytes[i + 3] == b'/';
            if !is_url_scheme {
                let end = token_end(line, i);
                return Some(&line[i..end]);
            }
        }
        i += 1;
    }
    None
}

fn find_unc_or_verbatim_path(line: &str) -> Option<&str> {
    for prefix in [r"\\?\", r"\\.\", "//?/", "//./"] {
        if let Some(pos) = line.find(prefix) {
            let end = token_end(line, pos);
            return Some(&line[pos..end]);
        }
    }
    let bytes = line.as_bytes();
    let mut i = 0;
    while i + 4 < bytes.len() {
        if bytes[i] == b'\\'
            && bytes[i + 1] == b'\\'
            && is_posix_left_boundary(bytes, i)
            && bytes[i + 2].is_ascii_alphanumeric()
        {
            let end = token_end(line, i);
            let slice = &line[i..end];
            if slice[2..].contains('\\') {
                return Some(slice);
            }
        }
        if bytes[i] == b'/'
            && bytes[i + 1] == b'/'
            && is_unc_slash_left_boundary(bytes, i)
            && bytes[i + 2].is_ascii_alphanumeric()
        {
            let end = token_end(line, i);
            let slice = &line[i..end];
            if let Some((host, rest)) = slice[2..].split_once('/') {
                let valid_host = !host.is_empty()
                    && host
                        .bytes()
                        .all(|b| b.is_ascii_alphanumeric() || matches!(b, b'-' | b'.' | b'_'));
                let has_share = rest.split('/').next().is_some_and(|s| !s.is_empty());
                if valid_host && has_share {
                    return Some(slice);
                }
            }
        }
        i += 1;
    }
    None
}

fn find_home_var_or_tilde(line: &str) -> Option<&str> {
    let lower = line.to_ascii_lowercase();
    let bytes = lower.as_bytes();
    // Match `file://` with any host (including `file:///...` and `file://localhost/...`).
    let mut search = 0;
    while let Some(rel) = lower[search..].find("file://") {
        let pos = search + rel;
        if is_path_left_boundary(bytes, pos) {
            let end = token_end(line, pos);
            return Some(&line[pos..end]);
        }
        search = pos + 1;
    }
    for (needle, require_right_bound) in [
        ("$env:userprofile", true),
        ("$env:homepath", true),
        ("$env:homedrive", true),
        ("$env:appdata", true),
        ("$env:localappdata", true),
        ("$env:home", true),
        ("${env:userprofile}", false),
        ("${env:homepath}", false),
        ("${env:homedrive}", false),
        ("${env:appdata}", false),
        ("${env:localappdata}", false),
        ("${env:home}", false),
        ("${userprofile}", false),
        ("${home}", false),
        ("$userprofile", true),
        ("$home", true),
    ] {
        let mut search = 0;
        while let Some(rel) = lower[search..].find(needle) {
            let pos = search + rel;
            let after = pos + needle.len();
            let right_ok = !require_right_bound
                || after >= bytes.len()
                || !(bytes[after].is_ascii_alphanumeric() || bytes[after] == b'_');
            if right_ok {
                let end = token_end(line, pos);
                return Some(&line[pos..end]);
            }
            search = pos + 1;
        }
    }
    for win_var in [
        "%userprofile%",
        "%home%",
        "%homepath%",
        "%homedrive%",
        "%appdata%",
        "%localappdata%",
    ] {
        if let Some(pos) = lower.find(win_var) {
            return Some(&line[pos..pos + win_var.len()]);
        }
    }
    let raw_bytes = line.as_bytes();
    let mut i = 0;
    while i + 1 < raw_bytes.len() {
        if raw_bytes[i] == b'~'
            && (raw_bytes[i + 1] == b'/' || raw_bytes[i + 1] == b'\\')
            && is_posix_left_boundary(raw_bytes, i)
        {
            let end = token_end(line, i);
            return Some(&line[i..end]);
        }
        i += 1;
    }
    None
}

const POSIX_ABS_PREFIXES: &[&str] = &[
    "/users/",
    "/home/",
    "/root/",
    "/mnt/",
    "/var/",
    "/etc/",
    "/opt/",
    "/tmp/",
    "/private/",
    "/volumes/",
    "/applications/",
    "/library/",
    "/srv/",
    "/proc/",
    "/sys/",
];

fn find_posix_abs_path(line: &str) -> Option<&str> {
    let lower = line.to_ascii_lowercase();
    let bytes = line.as_bytes();
    for prefix in POSIX_ABS_PREFIXES {
        let mut search = 0;
        while let Some(rel) = lower[search..].find(prefix) {
            let pos = search + rel;
            if is_posix_left_boundary(bytes, pos) {
                let end = token_end(line, pos);
                return Some(&line[pos..end]);
            }
            search = pos + 1;
        }
    }
    None
}

const LOCAL_REFS: &[&str] = &[
    ".swarmwork/",
    ".swarmwork\\",
    ".swarmnotes/",
    ".swarmnotes\\",
    ".libellus/",
    ".libellus\\",
    ".mnema/",
    ".mnema\\",
    ".git/",
    ".git\\",
    ".mem-harness/",
    ".mem-harness\\",
    ".claude/",
    ".claude\\",
    ".gemini/",
    ".gemini\\",
    "git@",
    "coding projects",
    "program files",
    "appdata\\",
    "appdata/",
    "onedrive\\",
    "onedrive/",
];

fn find_local_vcs_or_workspace_ref(line: &str) -> Option<&str> {
    let lower = line.to_ascii_lowercase();
    let bytes = line.as_bytes();
    for needle in LOCAL_REFS {
        let mut search = 0;
        while let Some(rel) = lower[search..].find(needle) {
            let pos = search + rel;
            if is_path_left_boundary(bytes, pos) {
                let end = if needle.contains(' ') {
                    pos + needle.len()
                } else {
                    token_end(line, pos)
                };
                return Some(&line[pos..end]);
            }
            search = pos + 1;
        }
    }
    None
}

fn contains_repo_identifier(line: &str, repo_name: &str) -> bool {
    let line_lc = line.to_ascii_lowercase();
    let repo_lc = repo_name.to_ascii_lowercase();
    let mut start = 0;
    while let Some(rel) = line_lc[start..].find(&repo_lc) {
        let abs = start + rel;
        let end = abs + repo_lc.len();
        let left_ok = line_lc[..abs]
            .chars()
            .next_back()
            .is_none_or(|c| !c.is_alphanumeric() && c != '_' && c != '-');
        let right_ok = line_lc[end..]
            .chars()
            .next()
            .is_none_or(|c| !c.is_alphanumeric() && c != '_' && c != '-');
        if left_ok && right_ok {
            return true;
        }
        let step = line_lc[abs..].chars().next().map_or(1, char::len_utf8);
        start = abs + step;
    }
    false
}
