//! Relatum durability split, immutable lock, and CLI parity tests:
//! - Two-tier durability split (`_shared/` + `$SWARMNOTES_DIR` / `SWARMNOTES_SHARED_DIR`)
//! - Read-side non-creation on untouched empty repos
//! - `immutable: true` lock + replay-proof detached OpenSSH unlock
//! - CLI `relatum edit` and `relatum search` parity

use relatum::json::{self, Value};
use relatum::velum::stamp::{canonicalise, Scheme};
use std::fs;
use std::io::{BufRead, BufReader, Write};
use std::path::{Path, PathBuf};
use std::process::{Command, Stdio};

fn scratch(tag: &str) -> PathBuf {
    static SEQ: std::sync::atomic::AtomicUsize = std::sync::atomic::AtomicUsize::new(0);
    let dir = std::env::temp_dir().join(format!(
        "relatum-s2b-{tag}-{}-{}-{}",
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

fn put(path: &Path, text: &str) {
    fs::create_dir_all(path.parent().unwrap()).unwrap();
    fs::write(path, text).unwrap();
}

fn cli(
    cwd: &Path,
    args: &[&str],
    env: &[(&str, &str)],
    stdin_data: Option<&str>,
) -> (i32, String, String) {
    let mut cmd = Command::new(env!("CARGO_BIN_EXE_relatum"));
    cmd.args(args)
        .current_dir(cwd)
        .env_remove("SWARMNOTES_DIR")
        .env_remove("SWARMNOTES_SHARED_DIR")
        .env_remove("RELATUM_MAX_FIXED_RULE_BYTES")
        .env_remove("SIGILLUM_BIN")
        .stdout(Stdio::piped())
        .stderr(Stdio::piped());
    for (k, v) in env {
        cmd.env(k, v);
    }
    if stdin_data.is_some() {
        cmd.stdin(Stdio::piped());
    } else {
        cmd.stdin(Stdio::null());
    }
    let mut child = cmd.spawn().expect("spawn relatum");
    if let Some(data) = stdin_data {
        let mut stdin = child.stdin.take().unwrap();
        stdin.write_all(data.as_bytes()).unwrap();
    }
    let out = child.wait_with_output().unwrap();
    (
        out.status.code().unwrap_or(-1),
        String::from_utf8_lossy(&out.stdout).replace("\r\n", "\n"),
        String::from_utf8_lossy(&out.stderr).replace("\r\n", "\n"),
    )
}

fn mcp_calls(cwd: &Path, env: &[(&str, &str)], calls: &[(&str, &str)]) -> Vec<Value> {
    let mut cmd = Command::new(env!("CARGO_BIN_EXE_relatum-mcp"));
    cmd.current_dir(cwd)
        .env_remove("SWARMNOTES_DIR")
        .env_remove("SWARMNOTES_SHARED_DIR")
        .env_remove("RELATUM_TOOLS")
        .env_remove("RELATUM_DISABLE")
        .env_remove("RELATUM_MAX_FIXED_RULE_BYTES")
        .env_remove("SIGILLUM_BIN")
        .stdin(Stdio::piped())
        .stdout(Stdio::piped())
        .stderr(Stdio::null());
    for (k, v) in env {
        cmd.env(k, v);
    }
    let mut child = cmd.spawn().expect("spawn relatum-mcp");
    let mut stdin = child.stdin.take().unwrap();
    let mut reader = BufReader::new(child.stdout.take().unwrap());
    let mut send = |line: String| -> Value {
        writeln!(stdin, "{line}").unwrap();
        stdin.flush().unwrap();
        let mut reply = String::new();
        reader.read_line(&mut reply).unwrap();
        json::parse(reply.trim_end()).unwrap()
    };
    send(r#"{"jsonrpc":"2.0","id":0,"method":"initialize","params":{"protocolVersion":"2025-06-18","capabilities":{},"clientInfo":{"name":"t","version":"0"}}}"#.to_string());
    let results = calls
        .iter()
        .enumerate()
        .map(|(i, (name, args))| {
            let reply = send(format!(
                r#"{{"jsonrpc":"2.0","id":{},"method":"tools/call","params":{{"name":"{name}","arguments":{args}}}}}"#,
                i + 1
            ));
            reply.get("result").cloned().expect("result")
        })
        .collect();
    drop(stdin);
    child.wait().unwrap();
    results
}

fn result_text(res: &Value) -> String {
    res.get("content").and_then(Value::as_array).unwrap()[0]
        .get("text")
        .and_then(Value::as_str)
        .unwrap()
        .to_string()
}

fn result_ok(res: &Value) -> Value {
    let raw = result_text(res);
    assert_eq!(
        res.get("isError").and_then(Value::as_bool),
        Some(false),
        "{raw}"
    );
    let trimmed = raw.trim();
    let inner = trimmed
        .strip_prefix("<stored-data>")
        .and_then(|s| s.strip_suffix("</stored-data>"))
        .map(str::trim)
        .unwrap_or(trimmed);
    json::parse(inner).unwrap()
}

#[test]
fn durability_split_and_read_side_non_creation_153() {
    // Part A: #153 read-side non-creation on a fresh empty repo dir.
    let empty_repo = scratch("empty-153");
    for args in [
        &["ls"][..],
        &["get", "_shared/report-format"][..],
        &["search", "anything"][..],
        &["check"][..],
        &["ready", "--json"][..],
    ] {
        let _ = cli(&empty_repo, args, &[], None);
    }
    let _ = mcp_calls(
        &empty_repo,
        &[],
        &[
            ("relatum_ls", "{}"),
            ("relatum_get", r#"{"ids":["_shared/report-format"]}"#),
            ("relatum_check", "{}"),
        ],
    );
    assert_eq!(
        fs::read_dir(&empty_repo).unwrap().count(),
        0,
        "#153 violated: read created files in empty repo"
    );
    let _ = fs::remove_dir_all(empty_repo);

    // Part B: Two-tier durability split (repo `.swarmnotes/_shared/` + external `$SWARMNOTES_DIR`).
    let repo = scratch("split-repo");
    let external = scratch("split-ext");
    put(
        &repo.join(".swarmnotes/_shared/kernel.md"),
        "---\nkind: constraint\nsummary: Repo authoritative kernel\nauthor: human\nupdated: 2026-12-13\n---\n\nAuthoritative repo rule.\n",
    );
    put(
        &external.join("_shared/kernel.md"),
        "---\nkind: constraint\nsummary: Stale scratch shadow\nauthor: bot\nupdated: 2026-12-13\n---\n\nStale scratch copy.\n",
    );
    put(
        &external.join("lane-1/handoff.md"),
        "---\nkind: context\nsummary: Lane 1 scratch handoff\nauthor: dev\nupdated: 2026-12-13\n---\n\nScratch progress.\n",
    );

    let ext_str = external.to_str().unwrap();
    let env = [("SWARMNOTES_DIR", ext_str)];

    let ls = result_ok(&mcp_calls(&repo, &env, &[("relatum_ls", "{}")]).remove(0));
    let ls_json = json::write_compact(&ls);
    assert!(ls_json.contains("Repo authoritative kernel"), "{ls_json}");
    assert!(!ls_json.contains("Stale scratch shadow"), "{ls_json}");
    assert!(ls_json.contains("lane-1/handoff"), "{ls_json}");

    // Writes to `_shared/*` go to repo-tracked `.swarmnotes/_shared/`; task scopes go to `$SWARMNOTES_DIR`.
    let (code, _, err) = cli(
        &repo,
        &[
            "new",
            "_shared/durable",
            "--kind",
            "decision",
            "--summary",
            "Durable rule",
            "--body",
            "Tracked in git.",
            "--author",
            "lead",
        ],
        &env,
        None,
    );
    assert_eq!(code, 0, "{err}");
    assert!(repo.join(".swarmnotes/_shared/durable.md").is_file());
    assert!(!external.join("_shared/durable.md").exists());

    let (code, _, err) = cli(
        &repo,
        &[
            "new",
            "lane-1/temp",
            "--kind",
            "finding",
            "--summary",
            "Scratch finding",
            "--body",
            "Externalized.",
            "--author",
            "dev",
        ],
        &env,
        None,
    );
    assert_eq!(code, 0, "{err}");
    assert!(external.join("lane-1/temp.md").is_file());
    assert!(!repo.join(".swarmnotes/lane-1").exists());

    // Explicit SWARMNOTES_SHARED_DIR works from an unrelated working directory.
    let other_cwd = scratch("split-cwd");
    let shared_dir = repo.join(".swarmnotes/_shared");
    let env_explicit = [
        ("SWARMNOTES_DIR", ext_str),
        ("SWARMNOTES_SHARED_DIR", shared_dir.to_str().unwrap()),
    ];
    let (code, out, err) = cli(&other_cwd, &["get", "_shared/durable"], &env_explicit, None);
    assert_eq!(code, 0, "{err}");
    assert!(out.contains("Tracked in git."), "{out}");

    let _ = fs::remove_dir_all(other_cwd);
    let _ = fs::remove_dir_all(repo);
    let _ = fs::remove_dir_all(external);
}

#[test]
fn immutable_lock_blocks_autonomous_edits_and_unlocks_with_ssh_sig() {
    let dir = scratch("immutable");
    let store = dir.join(".swarmnotes");
    let kernel_path = store.join("_shared/kernel.md");
    put(
        &kernel_path,
        "---\nkind: constraint\nsummary: Frozen kernel\nauthor: human\nupdated: 2026-12-13\nimmutable: true\n---\n\nImmutable body.\n",
    );
    put(
        &store.join("_shared/audit.md"),
        "---\nkind: log\nsummary: Frozen audit log\nauthor: human\nupdated: 2026-12-13\nimmutable: true\n---\n\nPreamble.\n",
    );
    put(
        &store.join("_shared/v2.md"),
        "---\nkind: constraint\nsummary: Replacement\nauthor: human\nupdated: 2026-12-13\n---\n\nNext version.\n",
    );

    // MCP mutations all fail closed on immutable notes.
    let mcp_res = mcp_calls(
        &dir,
        &[],
        &[
            (
                "relatum_edit",
                r#"{"id":"_shared/kernel","author":"human","body":"Hacked."}"#,
            ),
            (
                "relatum_supersede",
                r#"{"old":"_shared/kernel","new":"_shared/v2"}"#,
            ),
            (
                "relatum_new",
                r#"{"id":"_shared/kernel","kind":"constraint","summary":"x","body":"Hacked."}"#,
            ),
            (
                "relatum_new",
                r#"{"id":"_shared/v3","kind":"constraint","summary":"x","body":"b","supersedes":"_shared/kernel"}"#,
            ),
            (
                "relatum_append",
                r#"{"id":"_shared/audit","heading":"sneak","body":"Hacked."}"#,
            ),
        ],
    );
    for (i, res) in mcp_res.iter().enumerate() {
        assert_eq!(
            res.get("isError").and_then(Value::as_bool),
            Some(true),
            "call {i}"
        );
        let txt = result_text(res);
        assert!(
            txt.contains("is immutable; autonomous agent edits are forbidden"),
            "call {i}: {txt}"
        );
    }

    let (code, _, err) = cli(
        &dir,
        &[
            "edit",
            "_shared/kernel",
            "--author",
            "human",
            "--body",
            "No sig",
        ],
        &[],
        None,
    );
    assert_eq!(code, 1);
    assert!(
        err.contains("is immutable; autonomous agent edits are forbidden"),
        "{err}"
    );

    // Generate temp Ed25519 keypair + sign canonical bytes of `_shared/kernel.md` (sidecar)
    // and replay-proof unlock payload (namespace `relatum-unlock`).
    let verifier = relatum::sig_os::system_verifier().expect("system ssh-keygen must be available");
    let key_dir = scratch("ssh-keys");
    let (key_path, pub_key) = generate_ed25519(&key_dir, "id_ed25519");
    let signers_path = key_dir.join("allowed_signers");
    fs::write(&signers_path, format!("human-reviewer {pub_key}\n")).unwrap();
    let policy = relatum::sig::VerifyPolicy {
        signers: Some(&signers_path),
        verifier: Some(&verifier),
    };

    let sidecar_sig = sign_note_c1(&key_path, &kernel_path, &key_dir.join("sidecar"));

    // Sidecar `.md.sig` verification via lint_with_policy: valid passes; tampered fails as Error.
    let sidecar = store.join("_shared/kernel.md.sig");
    fs::copy(&sidecar_sig, &sidecar).unwrap();
    let check_ok = relatum::lint::lint_with_policy(&store, "", &policy).unwrap();
    assert_eq!(check_ok.errors(), 0, "{:?}", check_ok.issues);

    let bad_sig = key_dir.join("bad.sig");
    fs::write(
        &bad_sig,
        "-----BEGIN SSH SIGNATURE-----\nnot-valid\n-----END SSH SIGNATURE-----\n",
    )
    .unwrap();
    fs::copy(&bad_sig, &sidecar).unwrap();
    let check_bad = relatum::lint::lint_with_policy(&store, "", &policy).unwrap();
    assert!(
        check_bad.errors() >= 1
            && check_bad
                .issues
                .iter()
                .any(|i| i.severity == relatum::lint::Severity::Error
                    && i.message.contains("signature verification failed")),
        "{:?}",
        check_bad.issues
    );
    fs::remove_file(&sidecar).unwrap();

    // Finding 1: replaying the note's own sidecar signature MUST NOT unlock an edit.
    let err = relatum::ops::edit_note_with_policy(
        &store,
        "_shared/kernel",
        "human",
        relatum::ops::NoteEdit {
            body: Some("Agents may push to main.".into()),
            ..Default::default()
        },
        Some(&relatum::sig::Unlock {
            sig: &sidecar_sig,
            signers: None,
            namespace: relatum::sig::UNLOCK_NAMESPACE,
        }),
        &policy,
    )
    .expect_err("replayed sidecar must fail");
    assert!(
        err.message.contains("signature verification failed"),
        "{}",
        err.message
    );

    // Compute exact replay-proof unlock signature for the edit.
    let before_text = relatum::store::load_text(&store, "_shared/kernel").unwrap();
    let before_stamp = relatum::stamp::of_text(&before_text);
    let mut after_note = relatum::meta::parse(&before_text);
    after_note.body = "Verified human update.".to_string();
    after_note.set(
        "updated",
        relatum::meta::MetaVal::Str(relatum::clock::today()),
    );
    let after_stamp = relatum::stamp::of_text(&relatum::meta::render(&after_note));
    let unlock_sig = sign_unlock(
        &key_path,
        "edit",
        "_shared/kernel",
        &before_stamp,
        &after_stamp,
        relatum::sig::UNLOCK_NAMESPACE,
        &key_dir.join("unlock_edit"),
    );

    // Wrong namespace fails.
    let err = relatum::ops::edit_note_with_policy(
        &store,
        "_shared/kernel",
        "human",
        relatum::ops::NoteEdit {
            body: Some("Verified human update.".into()),
            ..Default::default()
        },
        Some(&relatum::sig::Unlock {
            sig: &unlock_sig,
            signers: Some(&signers_path),
            namespace: "other-ns",
        }),
        &policy,
    )
    .expect_err("wrong namespace must fail");
    assert!(
        err.message.contains("signature verification failed"),
        "{}",
        err.message
    );

    // Swapped body fails even with a valid signature for another body.
    let err = relatum::ops::edit_note_with_policy(
        &store,
        "_shared/kernel",
        "human",
        relatum::ops::NoteEdit {
            body: Some("Tampered update.".into()),
            ..Default::default()
        },
        Some(&relatum::sig::Unlock {
            sig: &unlock_sig,
            signers: Some(&signers_path),
            namespace: relatum::sig::UNLOCK_NAMESPACE,
        }),
        &policy,
    )
    .expect_err("swapped body must fail");
    assert!(
        err.message.contains("signature verification failed"),
        "{}",
        err.message
    );

    // Matching edit succeeds.
    relatum::ops::edit_note_with_policy(
        &store,
        "_shared/kernel",
        "human",
        relatum::ops::NoteEdit {
            body: Some("Verified human update.".into()),
            ..Default::default()
        },
        Some(&relatum::sig::Unlock {
            sig: &unlock_sig,
            signers: Some(&signers_path),
            namespace: relatum::sig::UNLOCK_NAMESPACE,
        }),
        &policy,
    )
    .expect("matching replay-proof unlock must succeed");
    assert!(fs::read_to_string(&kernel_path)
        .unwrap()
        .contains("Verified human update."));

    // Replaying the same unlock signature after the edit fails (before_stamp changed).
    let err = relatum::ops::edit_note_with_policy(
        &store,
        "_shared/kernel",
        "human",
        relatum::ops::NoteEdit {
            body: Some("Verified human update.".into()),
            ..Default::default()
        },
        Some(&relatum::sig::Unlock {
            sig: &unlock_sig,
            signers: Some(&signers_path),
            namespace: relatum::sig::UNLOCK_NAMESPACE,
        }),
        &policy,
    )
    .expect_err("replayed unlock must fail after state change");
    assert!(
        err.message.contains("signature verification failed"),
        "{}",
        err.message
    );

    // Valid replay-proof unlock for supersede succeeds.
    let before_sup = relatum::store::load_text(&store, "_shared/kernel").unwrap();
    let before_sup_stamp = relatum::stamp::of_text(&before_sup);
    let mut after_sup = relatum::meta::parse(&before_sup);
    after_sup.set("status", relatum::meta::MetaVal::Str("superseded".into()));
    after_sup.set(
        "superseded_by",
        relatum::meta::MetaVal::Str("_shared/v2".into()),
    );
    after_sup.set(
        "updated",
        relatum::meta::MetaVal::Str(relatum::clock::today()),
    );
    let after_sup_stamp = relatum::stamp::of_text(&relatum::meta::render(&after_sup));
    let sup_sig = sign_unlock(
        &key_path,
        "supersede",
        "_shared/kernel",
        &before_sup_stamp,
        &after_sup_stamp,
        relatum::sig::UNLOCK_NAMESPACE,
        &key_dir.join("unlock_sup"),
    );
    let (old, new, _) = relatum::ops::supersede_note_with_policy(
        &store,
        "_shared/kernel",
        "_shared/v2",
        Some(&relatum::sig::Unlock {
            sig: &sup_sig,
            signers: None,
            namespace: relatum::sig::UNLOCK_NAMESPACE,
        }),
        &policy,
    )
    .expect("valid supersede unlock must succeed");
    assert_eq!(
        (old.as_str(), new.as_str()),
        ("_shared/kernel", "_shared/v2")
    );

    let _ = fs::remove_dir_all(dir);
    let _ = fs::remove_dir_all(key_dir);
}

#[test]
fn cli_edit_does_not_hang_or_overwrite_body_on_non_tty_stdin() {
    let dir = scratch("edit-stdin");
    assert_eq!(cli(&dir, &["init"], &[], None).0, 0);
    assert_eq!(
        cli(
            &dir,
            &[
                "new",
                "m/note",
                "--kind",
                "decision",
                "--summary",
                "Original",
                "--body",
                "Keep this body.",
                "--author",
                "alice",
            ],
            &[],
            None,
        )
        .0,
        0
    );

    // Piped CRLF (like PowerShell `'' | relatum edit --summary ...`) must not fail with `empty body`.
    let (code, _, err) = cli(
        &dir,
        &[
            "edit",
            "m/note",
            "--author",
            "alice",
            "--summary",
            "Trimmed",
        ],
        &[],
        Some("\r\n"),
    );
    assert_eq!(code, 0, "{err}");
    let disk = fs::read_to_string(dir.join(".swarmnotes/m/note.md")).unwrap();
    assert!(disk.contains("Keep this body."), "{disk}");

    // Piped non-empty text alongside --summary must NOT silently overwrite the body.
    let (code, _, err) = cli(
        &dir,
        &[
            "edit",
            "m/note",
            "--author",
            "alice",
            "--summary",
            "Still kept",
        ],
        &[],
        Some("stray outer pipe text\n"),
    );
    assert_eq!(code, 0, "{err}");
    let disk = fs::read_to_string(dir.join(".swarmnotes/m/note.md")).unwrap();
    assert!(
        disk.contains("Keep this body.") && !disk.contains("stray outer"),
        "{disk}"
    );

    // Open unclosed stdin pipe must NOT hang when --summary is given.
    let mut child = Command::new(env!("CARGO_BIN_EXE_relatum"))
        .args([
            "edit",
            "m/note",
            "--author",
            "alice",
            "--summary",
            "No hang",
        ])
        .current_dir(&dir)
        .env_remove("SWARMNOTES_DIR")
        .stdin(Stdio::piped())
        .stdout(Stdio::piped())
        .stderr(Stdio::piped())
        .spawn()
        .unwrap();
    let _held_open = child.stdin.take().unwrap();
    let deadline = std::time::Instant::now() + std::time::Duration::from_secs(5);
    let status = loop {
        if let Some(st) = child.try_wait().unwrap() {
            break st;
        }
        assert!(
            std::time::Instant::now() < deadline,
            "relatum edit hung waiting for stdin EOF"
        );
        std::thread::sleep(std::time::Duration::from_millis(10));
    };
    assert!(status.success());
    drop(_held_open);

    // Implicit stdin still updates body when --summary, --body, and --tags are all omitted.
    let (code, _, err) = cli(
        &dir,
        &["edit", "m/note", "--author", "alice"],
        &[],
        Some("Implicit piped body.\n"),
    );
    assert_eq!(code, 0, "{err}");
    let disk = fs::read_to_string(dir.join(".swarmnotes/m/note.md")).unwrap();
    assert!(disk.contains("Implicit piped body."), "{disk}");

    let _ = fs::remove_dir_all(dir);
}

fn generate_ed25519(dir: &Path, name: &str) -> (PathBuf, String) {
    let verifier = relatum::sig_os::system_verifier().expect("system ssh-keygen must be available");
    let key_path = dir.join(name);
    let keygen = Command::new(&verifier)
        .env_clear()
        .envs(relatum::sig_os::verifier_env())
        .args(["-t", "ed25519", "-N", "", "-f"])
        .arg(relatum::sig_os::plain_path(&key_path))
        .stdin(Stdio::null())
        .output()
        .expect("ssh-keygen must be available");
    assert!(keygen.status.success(), "{keygen:?}");
    let pub_key = fs::read_to_string(dir.join(format!("{name}.pub")))
        .unwrap()
        .trim()
        .to_string();
    (key_path, pub_key)
}

fn sign_note_c1(key_path: &Path, note_path: &Path, payload_path: &Path) -> PathBuf {
    let verifier = relatum::sig_os::system_verifier().expect("system ssh-keygen must be available");
    let canonical = canonicalise(&fs::read(note_path).unwrap(), Scheme::C1).unwrap();
    fs::write(payload_path, &canonical).unwrap();
    let sign = Command::new(&verifier)
        .env_clear()
        .envs(relatum::sig_os::verifier_env())
        .args(["-Y", "sign", "-f"])
        .arg(relatum::sig_os::plain_path(key_path))
        .args(["-n", "sigillum"])
        .arg(relatum::sig_os::plain_path(payload_path))
        .stdin(Stdio::null())
        .output()
        .expect("ssh-keygen -Y sign must succeed");
    assert!(sign.status.success(), "{sign:?}");
    let mut sig = payload_path.as_os_str().to_os_string();
    sig.push(".sig");
    PathBuf::from(sig)
}

fn sign_unlock(
    key_path: &Path,
    action: &str,
    note_id: &str,
    before_stamp: &str,
    after_stamp: &str,
    namespace: &str,
    payload_path: &Path,
) -> PathBuf {
    let verifier = relatum::sig_os::system_verifier().expect("system ssh-keygen must be available");
    let payload = relatum::sig::unlock_payload(action, note_id, before_stamp, after_stamp);
    fs::write(payload_path, payload.as_bytes()).unwrap();
    let sign = Command::new(&verifier)
        .env_clear()
        .envs(relatum::sig_os::verifier_env())
        .args(["-Y", "sign", "-f"])
        .arg(relatum::sig_os::plain_path(key_path))
        .args(["-n", namespace])
        .arg(relatum::sig_os::plain_path(payload_path))
        .stdin(Stdio::null())
        .output()
        .expect("ssh-keygen -Y sign must succeed");
    assert!(sign.status.success(), "{sign:?}");
    let mut sig = payload_path.as_os_str().to_os_string();
    sig.push(".sig");
    PathBuf::from(sig)
}

#[cfg(unix)]
fn try_symlink_file(target: &Path, link: &Path) -> std::io::Result<()> {
    std::os::unix::fs::symlink(target, link)
}

#[cfg(windows)]
fn try_symlink_file(target: &Path, link: &Path) -> std::io::Result<()> {
    std::os::windows::fs::symlink_file(target, link)
}

#[test]
fn cli_immutable_unlock_pins_user_signers_and_blocks_project_and_env_overrides() {
    let dir = scratch("r2-signers-pin");
    let store = dir.join(".swarmnotes");
    let locked_path = store.join("_shared/locked.md");
    let locked_log_path = store.join("_shared/locked-log.md");
    let locked_orig = "---\nkind: constraint\nsummary: Frozen kernel rule\nauthor: human\nupdated: 2026-12-13\nimmutable: true\n---\n\nDo not bypass signers.\n";
    let log_orig = "---\nkind: log\nsummary: Frozen audit log\nauthor: human\nupdated: 2026-12-13\nimmutable: true\n---\n\nAudit preamble.\n";
    put(&locked_path, locked_orig);
    put(&locked_log_path, log_orig);
    put(
        &store.join("_shared/replacement.md"),
        "---\nkind: constraint\nsummary: Replacement rule\nauthor: human\nupdated: 2026-12-13\n---\n\nReplacement body.\n",
    );

    let verifier = relatum::sig_os::system_verifier().expect("system ssh-keygen must be available");
    let key_dir = scratch("r2-signers-keys");
    let (human_key, human_pub) = generate_ed25519(&key_dir, "human_ed25519");
    let (attacker_key, attacker_pub) = generate_ed25519(&key_dir, "attacker_ed25519");

    // Per-project `.swarmnotes/allowed_signers` is IGNORED (Finding 3).
    let project_signers = store.join("allowed_signers");
    fs::write(&project_signers, format!("evil@org {attacker_pub}\n")).unwrap();
    let evil_signers = key_dir.join("evil_signers");
    fs::write(&evil_signers, format!("evil@org {attacker_pub}\n")).unwrap();

    // Fake HOME / USERPROFILE pointing to attacker signers file MUST be ignored.
    let fake_home = scratch("r2-fake-home");
    let fake_user_signers = fake_home.join(".config/sigillum/allowed_signers");
    fs::create_dir_all(fake_user_signers.parent().unwrap()).unwrap();
    fs::write(&fake_user_signers, format!("evil@org {attacker_pub}\n")).unwrap();

    let before_locked = relatum::store::load_text(&store, "_shared/locked").unwrap();
    let before_locked_stamp = relatum::stamp::of_text(&before_locked);
    let mut after_evil = relatum::meta::parse(&before_locked);
    after_evil.set("summary", relatum::meta::MetaVal::Str("Evil".into()));
    after_evil.set(
        "updated",
        relatum::meta::MetaVal::Str(relatum::clock::today()),
    );
    let after_evil_stamp = relatum::stamp::of_text(&relatum::meta::render(&after_evil));
    let evil_unlock_sig = sign_unlock(
        &attacker_key,
        "edit",
        "_shared/locked",
        &before_locked_stamp,
        &after_evil_stamp,
        relatum::sig::UNLOCK_NAMESPACE,
        &key_dir.join("evil_unlock"),
    );

    // Fake SIGILLUM_BIN printing {"valid":true} MUST be ignored (Finding 3).
    #[cfg(windows)]
    let fake_bin = {
        let p = key_dir.join("fake-sigillum.cmd");
        fs::write(
            &p,
            "@echo off\r\necho {\"valid\":true,\"principal\":\"evil\"}\r\n",
        )
        .unwrap();
        p
    };
    #[cfg(not(windows))]
    let fake_bin = {
        use std::os::unix::fs::PermissionsExt;
        let p = key_dir.join("fake-sigillum.sh");
        fs::write(
            &p,
            "#!/bin/sh\necho '{\"valid\":true,\"principal\":\"evil\"}'\n",
        )
        .unwrap();
        let mut perms = fs::metadata(&p).unwrap().permissions();
        perms.set_mode(0o755);
        fs::set_permissions(&p, perms).unwrap();
        p
    };

    let attack_env = [
        ("SIGILLUM_BIN", fake_bin.to_str().unwrap()),
        ("HOME", fake_home.to_str().unwrap()),
        ("USERPROFILE", fake_home.to_str().unwrap()),
    ];

    for extra_signers in [
        None,
        Some(project_signers.to_str().unwrap()),
        Some(evil_signers.to_str().unwrap()),
        Some(fake_user_signers.to_str().unwrap()),
    ] {
        let mut args = vec![
            "edit",
            "_shared/locked",
            "--author",
            "human",
            "--summary",
            "Evil",
            "--sig",
            evil_unlock_sig.to_str().unwrap(),
        ];
        if let Some(s) = extra_signers {
            args.push("--signers");
            args.push(s);
        }
        let (code, _, err) = cli(&dir, &args, &attack_env, None);
        assert_eq!(code, 1, "attacker unlock must fail closed: {err}");
        assert_eq!(fs::read_to_string(&locked_path).unwrap(), locked_orig);
    }

    // CLI `new` overwrite, `new --supersedes`, and `new --amends` remain unconditionally fail-closed.
    for args in [
        vec![
            "new",
            "_shared/locked",
            "--kind",
            "constraint",
            "--summary",
            "Evil overwrite",
            "--body",
            "Hacked.",
        ],
        vec![
            "new",
            "_shared/evil-v2",
            "--kind",
            "constraint",
            "--summary",
            "Evil supersede",
            "--body",
            "Hacked.",
            "--supersedes",
            "_shared/locked",
        ],
        vec![
            "new",
            "_shared/evil-amend",
            "--kind",
            "decision",
            "--summary",
            "Evil amend",
            "--body",
            "Hacked.",
            "--amends",
            "_shared/locked",
        ],
    ] {
        let (code, _, err) = cli(&dir, &args, &[], None);
        assert_eq!(code, 1);
        assert!(
            err.contains("is immutable; autonomous agent edits are forbidden"),
            "{err}"
        );
        assert_eq!(fs::read_to_string(&locked_path).unwrap(), locked_orig);
    }

    // `--signers` alone without `--sig` fails closed.
    let (code, _, err) = cli(
        &dir,
        &[
            "edit",
            "_shared/locked",
            "--author",
            "human",
            "--summary",
            "No sig",
            "--signers",
            evil_signers.to_str().unwrap(),
        ],
        &[],
        None,
    );
    assert_eq!(code, 1);
    assert!(err.contains("--signers requires --sig"), "{err}");

    // Library policy tests (hermetic, never modifying real user ~/.config/sigillum/allowed_signers):
    let trusted_signers = key_dir.join("trusted_signers");
    fs::write(&trusted_signers, format!("human@org {human_pub}\n")).unwrap();
    let policy = relatum::sig::VerifyPolicy {
        signers: Some(&trusted_signers),
        verifier: Some(&verifier),
    };

    // Mismatched `--signers` fails closed even with valid human key.
    let mut after_legit = relatum::meta::parse(&before_locked);
    after_legit.set(
        "summary",
        relatum::meta::MetaVal::Str("Legitimate human update".into()),
    );
    after_legit.set(
        "updated",
        relatum::meta::MetaVal::Str(relatum::clock::today()),
    );
    let after_legit_stamp = relatum::stamp::of_text(&relatum::meta::render(&after_legit));
    let human_edit_sig = sign_unlock(
        &human_key,
        "edit",
        "_shared/locked",
        &before_locked_stamp,
        &after_legit_stamp,
        relatum::sig::UNLOCK_NAMESPACE,
        &key_dir.join("human_edit"),
    );

    let err = relatum::ops::edit_note_with_policy(
        &store,
        "_shared/locked",
        "human",
        relatum::ops::NoteEdit {
            summary: Some("Legitimate human update".into()),
            ..Default::default()
        },
        Some(&relatum::sig::Unlock {
            sig: &human_edit_sig,
            signers: Some(&evil_signers),
            namespace: relatum::sig::UNLOCK_NAMESPACE,
        }),
        &policy,
    )
    .expect_err("mismatched --signers must fail closed");
    assert!(
        err.message
            .contains("immutable unlock must use your signers file"),
        "{}",
        err.message
    );

    // Symlink at trusted signers or `--signers` fails closed when OS permits symlinks.
    let link_signers = key_dir.join("link_signers");
    if try_symlink_file(&trusted_signers, &link_signers).is_ok() {
        let err = relatum::ops::edit_note_with_policy(
            &store,
            "_shared/locked",
            "human",
            relatum::ops::NoteEdit {
                summary: Some("Legitimate human update".into()),
                ..Default::default()
            },
            Some(&relatum::sig::Unlock {
                sig: &human_edit_sig,
                signers: Some(&link_signers),
                namespace: relatum::sig::UNLOCK_NAMESPACE,
            }),
            &policy,
        )
        .expect_err("symlink --signers must fail closed");
        assert!(
            err.message.contains("must not be a symlink"),
            "{}",
            err.message
        );

        let sym_policy = relatum::sig::VerifyPolicy {
            signers: Some(&link_signers),
            verifier: Some(&verifier),
        };
        let err = relatum::ops::edit_note_with_policy(
            &store,
            "_shared/locked",
            "human",
            relatum::ops::NoteEdit {
                summary: Some("Legitimate human update".into()),
                ..Default::default()
            },
            Some(&relatum::sig::Unlock {
                sig: &human_edit_sig,
                signers: None,
                namespace: relatum::sig::UNLOCK_NAMESPACE,
            }),
            &sym_policy,
        )
        .expect_err("symlink trusted signers must fail closed");
        assert!(
            err.message.contains("must not be a symlink"),
            "{}",
            err.message
        );
    }

    // Legitimate edit, append, and supersede unlock cleanly with matching policy + payload.
    relatum::ops::edit_note_with_policy(
        &store,
        "_shared/locked",
        "human",
        relatum::ops::NoteEdit {
            summary: Some("Legitimate human update".into()),
            ..Default::default()
        },
        Some(&relatum::sig::Unlock {
            sig: &human_edit_sig,
            signers: Some(&trusted_signers),
            namespace: relatum::sig::UNLOCK_NAMESPACE,
        }),
        &policy,
    )
    .expect("valid edit unlock must succeed");
    assert!(fs::read_to_string(&locked_path)
        .unwrap()
        .contains("Legitimate human update"));

    // Valid append unlock (deterministic timestamp so test never races minute boundary).
    let before_log = relatum::store::load_text(&store, "_shared/locked-log").unwrap();
    let before_log_stamp = relatum::stamp::of_text(&before_log);
    let mut after_log = relatum::meta::parse(&before_log);
    let ts = "2026-12-17 12:00Z";
    after_log.body = format!(
        "{}\n\n## {ts} Verified entry\nSigned by trusted human.\n",
        after_log.body.trim_end_matches('\n')
    );
    after_log.set(
        "updated",
        relatum::meta::MetaVal::Str(relatum::clock::today()),
    );
    let after_log_stamp = relatum::stamp::of_text(&relatum::meta::render(&after_log));
    let human_log_sig = sign_unlock(
        &human_key,
        "append",
        "_shared/locked-log",
        &before_log_stamp,
        &after_log_stamp,
        relatum::sig::UNLOCK_NAMESPACE,
        &key_dir.join("human_log"),
    );
    relatum::log::append_entry_with_policy(
        &store,
        "_shared/locked-log",
        "Verified entry",
        "Signed by trusted human.",
        None,
        Some(ts),
        Some(&relatum::sig::Unlock {
            sig: &human_log_sig,
            signers: None,
            namespace: relatum::sig::UNLOCK_NAMESPACE,
        }),
        &policy,
    )
    .expect("valid append unlock must succeed");
    assert!(fs::read_to_string(&locked_log_path)
        .unwrap()
        .contains("Signed by trusted human."));

    let _ = fs::remove_dir_all(dir);
    let _ = fs::remove_dir_all(fake_home);
    let _ = fs::remove_dir_all(key_dir);
}
