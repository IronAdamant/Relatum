//! Consumed unlock signature ledger (`<store>/.unlock-used`) and strict
//! OpenSSH PEM armor fingerprinting.
//!
//! Each verified immutable unlock records the SHA-256 digest of its canonical
//! base64 signature body under an exclusive lock file, preventing replay even
//! after a note is reverted (`V1 -> V2 -> V1`) or padded with comments/garbage.

use crate::error::{NoteError, NoteResult};
use crate::sig::VerifiedSig;
use crate::sig_os;
use crate::velum::stamp::{hash, Scheme};
use std::fs;
use std::path::{Path, PathBuf};

/// Dotfile in the store root recording consumed unlock signature digests.
pub const UNLOCK_LEDGER_FILE: &str = ".unlock-used";

/// Strictly parse an OpenSSH armored signature file and hash ONLY its
/// canonical base64 body. Rejects any non-whitespace leading/trailing data
/// (such as appended comments, NUL bytes, or a second signature).
pub(crate) fn sig_fingerprint(sig_path: &Path) -> NoteResult<String> {
    const BEGIN: &str = "-----BEGIN SSH SIGNATURE-----";
    const END: &str = "-----END SSH SIGNATURE-----";
    let raw = fs::read(sig_path)
        .map_err(|err| NoteError::new(format!("read {}: {err}", sig_path.display())))?;
    let text = std::str::from_utf8(&raw)
        .map_err(|_| NoteError::new("signature file is not valid UTF-8 SSH SIGNATURE armor"))?;
    let trimmed = text.trim_matches(|c: char| c.is_ascii_whitespace());
    let rest = trimmed.strip_prefix(BEGIN).ok_or_else(|| {
        NoteError::new("signature file contains unexpected content outside SSH SIGNATURE armor")
    })?;
    let body = rest.strip_suffix(END).ok_or_else(|| {
        NoteError::new("signature file contains unexpected content outside SSH SIGNATURE armor")
    })?;
    if body.contains(BEGIN) || body.contains(END) {
        return Err(NoteError::new(
            "signature file must contain exactly one SSH SIGNATURE armor block",
        ));
    }
    let mut compact = Vec::with_capacity(body.len());
    for byte in body.bytes() {
        if byte.is_ascii_whitespace() {
            continue;
        }
        if !(byte.is_ascii_alphanumeric() || matches!(byte, b'+' | b'/' | b'=')) {
            return Err(NoteError::new(
                "signature file contains invalid characters inside SSH SIGNATURE armor",
            ));
        }
        compact.push(byte);
    }
    if compact.is_empty() {
        return Err(NoteError::new("signature file has empty armor body"));
    }
    let stamp = hash(&compact, Scheme::Raw)
        .map_err(|err| NoteError::new(format!("hash signature: {err}")))?;
    Ok(stamp.to_string())
}

pub(crate) fn unlock_already_used(root: &Path, fingerprint: &str) -> NoteResult<bool> {
    let ledger = root.join(UNLOCK_LEDGER_FILE);
    let content = read_ledger(&ledger)?;
    Ok(content.lines().any(|line| line.trim() == fingerprint))
}

/// Record a verified unlock signature fingerprint in `<root>/.unlock-used`
/// under a lock file right after the mutation succeeds so reverting a note
/// cannot replay it and concurrent unlocks cannot lose each other's digests.
pub fn record_consumed_unlock(root: &Path, verified: Option<&VerifiedSig>) -> NoteResult<()> {
    let Some(verified) = verified else {
        return Ok(());
    };
    if verified.sig_fingerprint.is_empty() {
        return Ok(());
    }
    let ledger = root.join(UNLOCK_LEDGER_FILE);
    let _guard = acquire_ledger_lock(&ledger)?;
    let mut existing = read_ledger(&ledger)?;
    if !existing
        .lines()
        .any(|line| line.trim() == verified.sig_fingerprint)
    {
        if !existing.is_empty() && !existing.ends_with('\n') {
            existing.push('\n');
        }
        existing.push_str(&verified.sig_fingerprint);
        existing.push('\n');
        let deadline = std::time::Instant::now() + std::time::Duration::from_secs(2);
        loop {
            match crate::meta::write_note_file(&ledger, &existing) {
                Ok(()) => break,
                Err(err)
                    if cfg!(windows)
                        && matches!(err.raw_os_error(), Some(5 | 32))
                        && std::time::Instant::now() < deadline =>
                {
                    std::thread::sleep(std::time::Duration::from_millis(3));
                }
                Err(err) => return Err(NoteError::new(format!("write unlock ledger: {err}"))),
            }
        }
    }
    Ok(())
}

fn read_ledger(ledger: &Path) -> NoteResult<String> {
    match fs::symlink_metadata(ledger) {
        Err(err) if err.kind() == std::io::ErrorKind::NotFound => Ok(String::new()),
        Err(err) => Err(NoteError::new(format!(
            "unlock ledger {}: {err}",
            ledger.display()
        ))),
        Ok(meta) if sig_os::is_symlink_or_reparse(&meta) => Err(NoteError::new(format!(
            "unlock ledger {} must not be a symlink",
            ledger.display()
        ))),
        Ok(meta) if !meta.is_file() => Err(NoteError::new(format!(
            "unlock ledger {} is not a regular file",
            ledger.display()
        ))),
        Ok(_) => fs::read_to_string(ledger).map_err(|err| {
            NoteError::new(format!("read unlock ledger {}: {err}", ledger.display()))
        }),
    }
}

struct LedgerLock(PathBuf);

impl Drop for LedgerLock {
    fn drop(&mut self) {
        let _ = fs::remove_file(&self.0);
    }
}

fn acquire_ledger_lock(ledger: &Path) -> NoteResult<LedgerLock> {
    let mut os = ledger.as_os_str().to_os_string();
    os.push(".lock");
    let lock_path = PathBuf::from(os);
    let deadline = std::time::Instant::now() + std::time::Duration::from_secs(5);
    loop {
        match fs::OpenOptions::new()
            .write(true)
            .create_new(true)
            .open(&lock_path)
        {
            Ok(_) => return Ok(LedgerLock(lock_path)),
            Err(err)
                if matches!(
                    err.kind(),
                    std::io::ErrorKind::AlreadyExists | std::io::ErrorKind::PermissionDenied
                ) =>
            {
                if let Ok(meta) = fs::metadata(&lock_path) {
                    if meta
                        .modified()
                        .ok()
                        .and_then(|t| t.elapsed().ok())
                        .is_some_and(|age| age > std::time::Duration::from_secs(10))
                    {
                        let _ = fs::remove_file(&lock_path);
                        continue;
                    }
                }
                if std::time::Instant::now() >= deadline {
                    return Err(NoteError::new(format!(
                        "timed out waiting for unlock ledger lock {}",
                        lock_path.display()
                    )));
                }
                std::thread::sleep(std::time::Duration::from_millis(5));
            }
            Err(err) => {
                return Err(NoteError::new(format!(
                    "unlock ledger lock {}: {err}",
                    lock_path.display()
                )));
            }
        }
    }
}
