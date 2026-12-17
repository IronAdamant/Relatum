//! Detached cryptographic signature verification for `immutable: true` notes.
//!
//! Uses only the user-level signers file (`<os-account-home>/.config/sigillum/allowed_signers`)
//! and the system `ssh-keygen` binary by absolute path with a cleared
//! environment. Never reads `PATH`, `HOME`, `USERPROFILE`, `SIGILLUM_BIN`, or
//! per-project `allowed_signers` files.
//!
//! Unlock signatures sign a replay-proof payload covering the action
//! (`edit` / `supersede` / `append`), the note id, the note's `sha256-c1`
//! stamp before the change, and the exact `sha256-c1` stamp after the change
//! (default namespace `relatum-unlock`).

use crate::error::{NoteError, NoteResult};
use crate::sig_os;
use crate::sigillum_core::{canonicalise, hash, Scheme};
use std::fs;
use std::io::Write;
use std::path::{Path, PathBuf};
use std::process::{Command, Stdio};

/// Signing namespace for detached `<note>.md.sig` sidecar verification.
pub const DEFAULT_NAMESPACE: &str = "sigillum";
/// Signing namespace for replay-proof immutable unlock signatures.
pub const UNLOCK_NAMESPACE: &str = "relatum-unlock";
/// Dotfile in the store root recording consumed unlock signature digests so
/// reverting a note (`V1 -> V2 -> V1`) cannot replay an earlier unlock.
pub const UNLOCK_LEDGER_FILE: &str = ".unlock-used";

/// CLI unlock material passed via `--sig`, optional `--signers`, and optional `--namespace`.
#[derive(Debug, Clone)]
pub struct Unlock<'a> {
    pub sig: &'a Path,
    pub signers: Option<&'a Path>,
    pub namespace: &'a str,
}

/// Explicit signers file and verifier paths for library callers (such as tests).
/// Production CLI/MCP entrypoints always use `VerifyPolicy::system()` with no
/// environment or flag override.
#[derive(Debug, Clone, Copy, Default)]
pub struct VerifyPolicy<'a> {
    pub signers: Option<&'a Path>,
    pub verifier: Option<&'a Path>,
}

impl VerifyPolicy<'_> {
    /// Production policy: OS-account signers file and trusted system `ssh-keygen`.
    pub fn system() -> Self {
        Self {
            signers: None,
            verifier: None,
        }
    }
}

/// Successful signature verification metadata.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct VerifiedSig {
    pub principal: String,
    pub backend: &'static str,
    /// Whitespace-normalized SHA-256 digest of the signature blob, recorded in
    /// `.unlock-used` after a verified unlock write succeeds.
    pub sig_fingerprint: String,
}

/// Canonical fail-closed refusal message for autonomous edits to immutable notes.
pub fn immutable_refusal(note_id: &str) -> NoteError {
    NoteError::new(format!(
        "note {note_id} is immutable; autonomous agent edits are forbidden (requires human-signed CLI update)"
    ))
}

/// Replay-proof unlock payload signed by a human before editing, superseding,
/// or appending to an `immutable: true` note.
pub fn unlock_payload(
    action: &str,
    note_id: &str,
    before_stamp: &str,
    after_stamp: &str,
) -> String {
    format!(
        "relatum-unlock-v1\naction: {action}\nid: {note_id}\nbefore: {before_stamp}\nafter: {after_stamp}\n"
    )
}

/// Enforce the `immutable: true` lock on `note_id` using the system signers
/// file and system `ssh-keygen`.
pub fn check_immutable_write(
    root: &Path,
    note_id: &str,
    action: &str,
    before_stamp: &str,
    after_stamp: &str,
    is_immutable: bool,
    unlock: Option<&Unlock<'_>>,
) -> NoteResult<Option<VerifiedSig>> {
    check_immutable_write_with(
        root,
        note_id,
        action,
        before_stamp,
        after_stamp,
        is_immutable,
        unlock,
        &VerifyPolicy::system(),
    )
}

/// Enforce the `immutable: true` lock with an explicit `VerifyPolicy` (used by
/// library callers and tests; never wired to CLI flags or env vars).
#[allow(clippy::too_many_arguments)]
pub fn check_immutable_write_with(
    root: &Path,
    note_id: &str,
    action: &str,
    before_stamp: &str,
    after_stamp: &str,
    is_immutable: bool,
    unlock: Option<&Unlock<'_>>,
    policy: &VerifyPolicy<'_>,
) -> NoteResult<Option<VerifiedSig>> {
    if !is_immutable {
        return Ok(None);
    }
    let Some(unlock) = unlock else {
        return Err(immutable_refusal(note_id));
    };
    let trusted_signers = resolve_trusted_signers(note_id, unlock.signers, policy.signers)?;
    let verifier = resolve_verifier(policy.verifier)?;
    require_regular_file(unlock.sig, "signature file").map_err(|err| {
        NoteError::new(format!(
            "note {note_id} is immutable and signature verification failed: {}",
            err.message
        ))
    })?;
    let fingerprint = sig_fingerprint(unlock.sig).map_err(|err| {
        NoteError::new(format!(
            "note {note_id} is immutable and signature verification failed: {}",
            err.message
        ))
    })?;
    if unlock_already_used(root, &fingerprint)? {
        return Err(NoteError::new(format!(
            "note {note_id} is immutable and signature verification failed: unlock signature was already used (replay rejected)"
        )));
    }
    let payload = unlock_payload(action, note_id, before_stamp, after_stamp);
    let mut verified = verify_bytes_with_ssh_keygen(
        &verifier,
        payload.as_bytes(),
        unlock.sig,
        &trusted_signers,
        unlock.namespace,
    )
    .map_err(|err| {
        NoteError::new(format!(
            "note {note_id} is immutable and signature verification failed: {}",
            err.message
        ))
    })?;
    verified.sig_fingerprint = fingerprint;
    Ok(Some(verified))
}

/// Record a verified unlock signature fingerprint in `<root>/.unlock-used`
/// right after the mutation succeeds so reverting a note cannot replay it.
pub fn record_consumed_unlock(root: &Path, verified: Option<&VerifiedSig>) -> NoteResult<()> {
    let Some(verified) = verified else {
        return Ok(());
    };
    if verified.sig_fingerprint.is_empty() {
        return Ok(());
    }
    let ledger = root.join(UNLOCK_LEDGER_FILE);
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
        crate::meta::write_note_file(&ledger, &existing)
            .map_err(|err| NoteError::new(format!("write unlock ledger: {err}")))?;
    }
    Ok(())
}

fn sig_fingerprint(sig_path: &Path) -> NoteResult<String> {
    let raw = fs::read(sig_path)
        .map_err(|err| NoteError::new(format!("read {}: {err}", sig_path.display())))?;
    // Strip ASCII whitespace so altering line endings or trailing spaces in
    // the PEM armor cannot mint a different digest for the same signature.
    let compact: Vec<u8> = raw
        .into_iter()
        .filter(|b| !b.is_ascii_whitespace())
        .collect();
    let stamp = hash(&compact, Scheme::Raw)
        .map_err(|err| NoteError::new(format!("hash signature: {err}")))?;
    Ok(stamp.to_string())
}

fn unlock_already_used(root: &Path, fingerprint: &str) -> NoteResult<bool> {
    let ledger = root.join(UNLOCK_LEDGER_FILE);
    let content = read_ledger(&ledger)?;
    Ok(content.lines().any(|line| line.trim() == fingerprint))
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

fn resolve_verifier(override_verifier: Option<&Path>) -> NoteResult<PathBuf> {
    let verifier = match override_verifier {
        Some(path) => path.to_path_buf(),
        None => sig_os::system_verifier().ok_or_else(|| {
            NoteError::new(
                "system ssh-keygen not found in trusted system locations; cannot verify signature",
            )
        })?,
    };
    Ok(sig_os::plain_path(&verifier))
}

fn resolve_trusted_signers(
    note_id: &str,
    requested_signers: Option<&Path>,
    override_signers: Option<&Path>,
) -> NoteResult<PathBuf> {
    let trusted = match override_signers {
        Some(path) => path.to_path_buf(),
        None => sig_os::user_signers_file().ok_or_else(|| {
            NoteError::new(format!(
                "note {note_id} is immutable: account has no home directory on record for the signers file"
            ))
        })?,
    };
    if let Some(why) = sig_os::symlink_parent_reason(&trusted) {
        return Err(NoteError::new(format!(
            "note {note_id} is immutable and signature verification failed: signers file {}: {why}",
            trusted.display()
        )));
    }
    require_regular_file(&trusted, "signers file").map_err(|err| {
        NoteError::new(format!(
            "note {note_id} is immutable and signature verification failed: {} (expected your signers file at {})",
            err.message,
            trusted.display()
        ))
    })?;
    if let Some(requested) = requested_signers {
        match fs::symlink_metadata(requested) {
            Ok(meta) if sig_os::is_symlink_or_reparse(&meta) => {
                return Err(NoteError::new(format!(
                    "immutable unlock must use your signers file {} ({} must not be a symlink)",
                    trusted.display(),
                    requested.display()
                )));
            }
            Ok(meta) if meta.is_file() => {}
            _ => {
                return Err(NoteError::new(format!(
                    "immutable unlock must use your signers file {} ({} does not match)",
                    trusted.display(),
                    requested.display()
                )));
            }
        }
        let canon_trusted = fs::canonicalize(&trusted).map_err(|err| {
            NoteError::new(format!(
                "note {note_id} is immutable and signature verification failed: signers file {}: {err}",
                trusted.display()
            ))
        })?;
        let canon_requested = fs::canonicalize(requested).map_err(|_| {
            NoteError::new(format!(
                "immutable unlock must use your signers file {} ({} does not match)",
                trusted.display(),
                requested.display()
            ))
        })?;
        if !same_canonical_path(&canon_trusted, &canon_requested) {
            return Err(NoteError::new(format!(
                "immutable unlock must use your signers file {} ({} does not match)",
                trusted.display(),
                requested.display()
            )));
        }
    }
    Ok(sig_os::plain_path(&trusted))
}

fn same_canonical_path(left: &Path, right: &Path) -> bool {
    #[cfg(windows)]
    {
        left.to_string_lossy().to_lowercase() == right.to_string_lossy().to_lowercase()
    }
    #[cfg(not(windows))]
    {
        left == right
    }
}

/// Sidecar signature path `<note>.md.sig` for `relatum_check`.
pub fn sidecar_sig_path(note_path: &Path) -> PathBuf {
    let mut os = note_path.as_os_str().to_os_string();
    os.push(".sig");
    PathBuf::from(os)
}

/// Verify a detached OpenSSH signature `sig` against `target` using `signers`
/// under `namespace` over `sha256-c1` canonical bytes, with the system
/// `ssh-keygen` verifier.
pub fn verify_detached(
    target: &Path,
    sig: &Path,
    signers: &Path,
    namespace: &str,
) -> NoteResult<VerifiedSig> {
    let verifier = resolve_verifier(None)?;
    verify_detached_with(target, sig, signers, namespace, &verifier)
}

/// `verify_detached` using an explicit `ssh-keygen` binary path.
pub fn verify_detached_with(
    target: &Path,
    sig: &Path,
    signers: &Path,
    namespace: &str,
    verifier: &Path,
) -> NoteResult<VerifiedSig> {
    require_regular_file(target, "target file")?;
    let raw = fs::read(target)
        .map_err(|err| NoteError::new(format!("read {}: {err}", target.display())))?;
    let payload = canonicalise(&raw, Scheme::C1)
        .map_err(|err| NoteError::new(format!("canonicalise {}: {err}", target.display())))?;
    verify_bytes_with_ssh_keygen(verifier, &payload, sig, signers, namespace)
}

/// Verify detached signature `sig` over raw `payload` bytes using `verifier`
/// (`ssh-keygen`) and `signers`, running with a cleared environment and plain
/// (non-`\\?\`) paths.
pub fn verify_bytes_with_ssh_keygen(
    verifier: &Path,
    payload: &[u8],
    sig: &Path,
    signers: &Path,
    namespace: &str,
) -> NoteResult<VerifiedSig> {
    validate_namespace(namespace)?;
    require_regular_file(sig, "signature file")?;
    if let Some(why) = sig_os::symlink_parent_reason(signers) {
        return Err(NoteError::new(format!(
            "signers file {}: {why}",
            signers.display()
        )));
    }
    require_regular_file(signers, "signers file")?;

    let verifier = sig_os::plain_path(verifier);
    let signers_plain = sig_os::plain_path(signers);
    let sig_plain = sig_os::plain_path(sig);
    let env_vars = sig_os::verifier_env();

    let find = Command::new(&verifier)
        .env_clear()
        .envs(env_vars.iter().map(|(k, v)| (*k, v)))
        .arg("-Y")
        .arg("find-principals")
        .arg("-f")
        .arg(&signers_plain)
        .arg("-s")
        .arg(&sig_plain)
        .stdin(Stdio::null())
        .stdout(Stdio::piped())
        .stderr(Stdio::piped())
        .output()
        .map_err(|err| NoteError::new(format!("failed to run {}: {err}", verifier.display())))?;

    if !find.status.success() {
        let stderr = String::from_utf8_lossy(&find.stderr).trim().to_string();
        let lower = stderr.to_ascii_lowercase();
        let verifier_fault = find.status.code().is_some_and(|c| c != 1)
            || lower.contains("fatal error")
            || lower.contains("no such file")
            || lower.contains("permission denied")
            || lower.contains("could not open")
            || lower.contains("cannot open");
        if verifier_fault {
            return Err(NoteError::new(format!(
                "verifier {} failed (exit {}): {}",
                verifier.display(),
                find.status
                    .code()
                    .map(|c| c.to_string())
                    .unwrap_or_else(|| "signal".to_string()),
                if stderr.is_empty() {
                    "no output"
                } else {
                    stderr.as_str()
                }
            )));
        }
        if stderr.is_empty() {
            return Err(NoteError::new("signer not trusted by signers file"));
        }
        return Err(NoteError::new(format!(
            "signer not trusted by signers file: {stderr}"
        )));
    }
    let principals: Vec<String> = String::from_utf8_lossy(&find.stdout)
        .lines()
        .map(str::trim)
        .filter(|line| !line.is_empty())
        .map(str::to_string)
        .collect();
    if principals.is_empty() {
        return Err(NoteError::new("signer not trusted by signers file"));
    }

    let mut last_err = String::new();
    for principal in principals {
        let mut child = Command::new(&verifier)
            .env_clear()
            .envs(env_vars.iter().map(|(k, v)| (*k, v)))
            .arg("-Y")
            .arg("verify")
            .arg("-f")
            .arg(&signers_plain)
            .arg("-I")
            .arg(&principal)
            .arg("-n")
            .arg(namespace)
            .arg("-s")
            .arg(&sig_plain)
            .stdin(Stdio::piped())
            .stdout(Stdio::piped())
            .stderr(Stdio::piped())
            .spawn()
            .map_err(|err| {
                NoteError::new(format!("failed to run {}: {err}", verifier.display()))
            })?;
        if let Some(mut stdin) = child.stdin.take() {
            let _ = stdin.write_all(payload);
        }
        let out = child
            .wait_with_output()
            .map_err(|err| NoteError::new(format!("ssh-keygen wait failed: {err}")))?;
        if out.status.success() {
            return Ok(VerifiedSig {
                principal,
                backend: "ssh-keygen",
                sig_fingerprint: String::new(),
            });
        }
        let stderr = String::from_utf8_lossy(&out.stderr).trim().to_string();
        if !stderr.is_empty() {
            last_err = stderr;
        }
    }

    if last_err.is_empty() {
        Err(NoteError::new(
            "signature verification failed (wrong content, replayed signature, or wrong namespace)",
        ))
    } else {
        Err(NoteError::new(format!(
            "signature verification failed: {last_err}"
        )))
    }
}

fn validate_namespace(namespace: &str) -> NoteResult<()> {
    if namespace.is_empty()
        || !namespace
            .bytes()
            .all(|b| b.is_ascii_graphic() && !b.is_ascii_whitespace())
    {
        return Err(NoteError::new(
            "invalid signature namespace: must be non-empty ASCII without whitespace",
        ));
    }
    Ok(())
}

fn require_regular_file(path: &Path, label: &str) -> NoteResult<()> {
    let meta = fs::symlink_metadata(path)
        .map_err(|err| NoteError::new(format!("{label} {}: {err}", path.display())))?;
    if sig_os::is_symlink_or_reparse(&meta) {
        return Err(NoteError::new(format!(
            "{label} {} must not be a symlink",
            path.display()
        )));
    }
    if !meta.is_file() {
        return Err(NoteError::new(format!(
            "{label} {} is not a regular file",
            path.display()
        )));
    }
    Ok(())
}
