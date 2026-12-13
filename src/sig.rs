//! Detached cryptographic signature verification for `immutable: true` kernel
//! notes (Contract 2 & Contract 6 §4).
//!
//! Standalone-first (Sigillum `docs/WIRING.md` Rule 1): tries `sigillum
//! verify-sig` (`SIGILLUM_BIN` override or `sigillum` on `PATH`), falling back
//! directly to `ssh-keygen -Y find-principals` + `ssh-keygen -Y verify` over
//! embedded `sigillum_core::canonicalise(..., Scheme::C1)` bytes when
//! `sigillum` is absent or lacks `verify-sig`. Fails closed on any missing
//! tool, symlink, invalid signature, wrong namespace, or untrusted signer.

use crate::error::{NoteError, NoteResult};
use crate::json::{self, Value};
use crate::sigillum_core::{canonicalise, Scheme};
use std::fs;
use std::io::{ErrorKind, Write};
use std::path::{Path, PathBuf};
use std::process::{Command, Stdio};

pub const DEFAULT_NAMESPACE: &str = "sigillum";

/// CLI unlock material passed via `--sig`, optional `--signers`, and optional `--namespace`.
#[derive(Debug, Clone)]
pub struct Unlock<'a> {
    pub sig: &'a Path,
    pub signers: Option<&'a Path>,
    pub namespace: &'a str,
}

/// Successful signature verification metadata.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct VerifiedSig {
    pub principal: String,
    pub backend: &'static str,
}

/// Canonical fail-closed refusal message for autonomous edits to immutable notes.
pub fn immutable_refusal(note_id: &str) -> NoteError {
    NoteError::new(format!(
        "note {note_id} is immutable; autonomous agent edits are forbidden (requires human-signed CLI update)"
    ))
}

/// Enforce the `immutable: true` lock on `note_id` before any mutation.
///
/// - When `note` does not have `immutable: true`, returns `Ok(None)`.
/// - When `unlock` is `None` (all MCP calls, and CLI calls without `--sig`),
///   fails closed with `immutable_refusal`.
/// - When `unlock` is `Some`, pins verification strictly to the store's
///   canonical `<store>/allowed_signers` trust anchor (rejecting missing,
///   symlinked, or caller-overridden `--signers` paths) and verifies the
///   detached signature over `note_path` via Contract 2.
pub fn check_immutable_write(
    root: &Path,
    note_id: &str,
    note_path: &Path,
    is_immutable: bool,
    unlock: Option<&Unlock<'_>>,
) -> NoteResult<Option<VerifiedSig>> {
    if !is_immutable {
        return Ok(None);
    }
    let Some(unlock) = unlock else {
        return Err(immutable_refusal(note_id));
    };
    let trusted_signers = resolve_trusted_signers(root, note_id, unlock.signers)?;
    let verified = verify_detached(note_path, unlock.sig, &trusted_signers, unlock.namespace)
        .map_err(|err| {
            NoteError::new(format!(
                "note {note_id} is immutable and signature verification failed: {}",
                err.message
            ))
        })?;
    Ok(Some(verified))
}

fn resolve_trusted_signers(
    root: &Path,
    note_id: &str,
    requested_signers: Option<&Path>,
) -> NoteResult<PathBuf> {
    let Some(trusted) = crate::store::allowed_signers_for(root, note_id) else {
        return Err(NoteError::new(format!(
            "note {note_id} is immutable: store has no trusted allowed_signers; immutable unlock must use the store's trusted allowed_signers"
        )));
    };
    require_regular_file(&trusted, "allowed_signers file").map_err(|err| {
        NoteError::new(format!(
            "note {note_id} is immutable and signature verification failed: {}",
            err.message
        ))
    })?;
    if let Some(requested) = requested_signers {
        match fs::symlink_metadata(requested) {
            Ok(meta) if meta.file_type().is_symlink() => {
                return Err(NoteError::new(format!(
                    "immutable unlock must use the store's trusted allowed_signers ({} must not be a symlink)",
                    requested.display()
                )));
            }
            Ok(meta) if meta.is_file() => {}
            _ => {
                return Err(NoteError::new(format!(
                    "immutable unlock must use the store's trusted allowed_signers ({} does not match {})",
                    requested.display(),
                    trusted.display()
                )));
            }
        }
        let canon_trusted = fs::canonicalize(&trusted).map_err(|err| {
            NoteError::new(format!(
                "note {note_id} is immutable and signature verification failed: allowed_signers file {}: {err}",
                trusted.display()
            ))
        })?;
        let canon_requested = fs::canonicalize(requested).map_err(|_| {
            NoteError::new(format!(
                "immutable unlock must use the store's trusted allowed_signers ({} does not match {})",
                requested.display(),
                trusted.display()
            ))
        })?;
        if !same_canonical_path(&canon_trusted, &canon_requested) {
            return Err(NoteError::new(format!(
                "immutable unlock must use the store's trusted allowed_signers ({} does not match {})",
                requested.display(),
                trusted.display()
            )));
        }
    }
    Ok(trusted)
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
/// (`allowed_signers`) under `namespace` over `sha256-c1` canonical bytes.
pub fn verify_detached(
    target: &Path,
    sig: &Path,
    signers: &Path,
    namespace: &str,
) -> NoteResult<VerifiedSig> {
    validate_namespace(namespace)?;
    require_regular_file(target, "target file")?;
    require_regular_file(sig, "signature file")?;
    require_regular_file(signers, "allowed_signers file")?;

    match try_sigillum(target, sig, signers, namespace)? {
        SigillumOutcome::Verified(verified) => Ok(verified),
        SigillumOutcome::Fallback => verify_with_ssh_keygen(target, sig, signers, namespace),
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
    if meta.file_type().is_symlink() {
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

enum SigillumOutcome {
    Verified(VerifiedSig),
    Fallback,
}

fn try_sigillum(
    target: &Path,
    sig: &Path,
    signers: &Path,
    namespace: &str,
) -> NoteResult<SigillumOutcome> {
    let bin = std::env::var("SIGILLUM_BIN")
        .ok()
        .filter(|v| !v.trim().is_empty())
        .unwrap_or_else(|| "sigillum".to_string());
    let output = match Command::new(&bin)
        .arg("verify-sig")
        .arg("--signers")
        .arg(signers)
        .arg("--sig")
        .arg(sig)
        .arg("--namespace")
        .arg(namespace)
        .arg("--json")
        .arg(target)
        .stdin(Stdio::null())
        .stdout(Stdio::piped())
        .stderr(Stdio::piped())
        .output()
    {
        Ok(out) => out,
        Err(err) if err.kind() == ErrorKind::NotFound => return Ok(SigillumOutcome::Fallback),
        Err(err) => {
            return Err(NoteError::new(format!(
                "failed to run {bin} verify-sig: {err}"
            )))
        }
    };

    let stdout = String::from_utf8_lossy(&output.stdout).trim().to_string();
    let stderr = String::from_utf8_lossy(&output.stderr).trim().to_string();

    if output.status.success() {
        let parsed = json::parse(&stdout).map_err(|_| {
            NoteError::new(format!(
                "sigillum verify-sig returned invalid JSON: {stdout}"
            ))
        })?;
        if parsed.get("valid").and_then(Value::as_bool) == Some(true) {
            let principal = parsed
                .get("principal")
                .and_then(Value::as_str)
                .unwrap_or("")
                .to_string();
            return Ok(SigillumOutcome::Verified(VerifiedSig {
                principal,
                backend: "sigillum",
            }));
        }
        let reason = parsed
            .get("error")
            .and_then(Value::as_str)
            .unwrap_or("signature invalid");
        return Err(NoteError::new(reason));
    }

    // If an older sigillum (< 0.4.0) is on PATH and lacks `verify-sig`,
    // stdout is not verify-sig JSON and exit code is 2: fall back to direct
    // ssh-keygen -Y over embedded sigillum_core.rs.
    if output.status.code() == Some(2) && json::parse(&stdout).is_err() {
        let lower = stderr.to_ascii_lowercase();
        if lower.contains("unknown")
            || lower.contains("unexpected")
            || lower.contains("unrecognized")
            || lower.contains("usage:")
        {
            return Ok(SigillumOutcome::Fallback);
        }
    }

    if let Ok(parsed) = json::parse(&stdout) {
        if let Some(err) = parsed.get("error").and_then(Value::as_str) {
            return Err(NoteError::new(err));
        }
    }
    let detail = if !stderr.is_empty() {
        stderr
    } else if !stdout.is_empty() {
        stdout
    } else {
        "sigillum verify-sig rejected signature".to_string()
    };
    Err(NoteError::new(detail))
}

fn verify_with_ssh_keygen(
    target: &Path,
    sig: &Path,
    signers: &Path,
    namespace: &str,
) -> NoteResult<VerifiedSig> {
    let raw = fs::read(target)
        .map_err(|err| NoteError::new(format!("read {}: {err}", target.display())))?;
    let payload = canonicalise(&raw, Scheme::C1)
        .map_err(|err| NoteError::new(format!("canonicalise {}: {err}", target.display())))?;

    let find = Command::new("ssh-keygen")
        .arg("-Y")
        .arg("find-principals")
        .arg("-f")
        .arg(signers)
        .arg("-s")
        .arg(sig)
        .stdin(Stdio::null())
        .stdout(Stdio::piped())
        .stderr(Stdio::piped())
        .output()
        .map_err(|err| {
            if err.kind() == ErrorKind::NotFound {
                NoteError::new("ssh-keygen not found on PATH; cannot verify signature")
            } else {
                NoteError::new(format!("failed to run ssh-keygen: {err}"))
            }
        })?;

    if !find.status.success() {
        return Err(NoteError::new("signer not trusted by allowed_signers"));
    }
    let principals: Vec<String> = String::from_utf8_lossy(&find.stdout)
        .lines()
        .map(str::trim)
        .filter(|line| !line.is_empty())
        .map(str::to_string)
        .collect();
    if principals.is_empty() {
        return Err(NoteError::new("signer not trusted by allowed_signers"));
    }

    let mut last_err = String::new();
    for principal in principals {
        let mut child = Command::new("ssh-keygen")
            .arg("-Y")
            .arg("verify")
            .arg("-f")
            .arg(signers)
            .arg("-I")
            .arg(&principal)
            .arg("-n")
            .arg(namespace)
            .arg("-s")
            .arg(sig)
            .stdin(Stdio::piped())
            .stdout(Stdio::piped())
            .stderr(Stdio::piped())
            .spawn()
            .map_err(|err| NoteError::new(format!("failed to run ssh-keygen: {err}")))?;
        if let Some(mut stdin) = child.stdin.take() {
            let _ = stdin.write_all(&payload);
        }
        let out = child
            .wait_with_output()
            .map_err(|err| NoteError::new(format!("ssh-keygen wait failed: {err}")))?;
        if out.status.success() {
            return Ok(VerifiedSig {
                principal,
                backend: "ssh-keygen",
            });
        }
        let stderr = String::from_utf8_lossy(&out.stderr).trim().to_string();
        if !stderr.is_empty() {
            last_err = stderr;
        }
    }

    if last_err.is_empty() {
        Err(NoteError::new(
            "signature verification failed (tampered content, bad signature, or wrong namespace)",
        ))
    } else {
        Err(NoteError::new(format!(
            "signature verification failed: {last_err}"
        )))
    }
}
