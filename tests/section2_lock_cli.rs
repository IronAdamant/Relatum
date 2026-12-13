//! Relatum v1.8.0 (Section 2.6.2 + Bonus #13 durability split, immutable lock, CLI parity):
//! - Two-tier durability split (`_shared/` + `$SWARMNOTES_DIR` / `SWARMNOTES_SHARED_DIR`)
//! - `#153` read-side non-creation on untouched empty repos
//! - `immutable: true` lock + Contract 2 detached signature unlock (`ssh-keygen` & `sigillum`)
//! - CLI `relatum edit` and `relatum search` parity

use relatum::json::{self, Value};
use relatum::sigillum_core::{canonicalise, Scheme};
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
    assert_eq!(
        res.get("isError").and_then(Value::as_bool),
        Some(false),
        "{}",
        result_text(res)
    );
    json::parse(&result_text(res)).unwrap()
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

    // Generate temp Ed25519 keypair + sign canonical bytes of `_shared/kernel.md`.
    let key_dir = scratch("ssh-keys");
    let key_path = key_dir.join("id_ed25519");
    let keygen = Command::new("ssh-keygen")
        .args(["-t", "ed25519", "-N", "", "-f"])
        .arg(&key_path)
        .stdin(Stdio::null())
        .output()
        .expect("ssh-keygen must be available");
    assert!(keygen.status.success(), "{:?}", keygen);

    let pub_key = fs::read_to_string(key_dir.join("id_ed25519.pub")).unwrap();
    let signers_path = store.join("allowed_signers");
    fs::write(
        &signers_path,
        format!("human-reviewer {}\n", pub_key.trim()),
    )
    .unwrap();

    let canonical = canonicalise(&fs::read(&kernel_path).unwrap(), Scheme::C1).unwrap();
    let payload_path = key_dir.join("payload");
    fs::write(&payload_path, &canonical).unwrap();
    let sign = Command::new("ssh-keygen")
        .args(["-Y", "sign", "-f"])
        .arg(&key_path)
        .args(["-n", "sigillum"])
        .arg(&payload_path)
        .stdin(Stdio::null())
        .output()
        .unwrap();
    assert!(sign.status.success(), "{:?}", sign);
    let sig_path = key_dir.join("payload.sig");

    // Sidecar `.md.sig` verification in `relatum_check`.
    let sidecar = store.join("_shared/kernel.md.sig");
    fs::copy(&sig_path, &sidecar).unwrap();
    let check_ok =
        result_ok(&mcp_calls(&dir, &[], &[("relatum_check", r#"{"full":true}"#)]).remove(0));
    assert!(!json::write_compact(&check_ok).contains("signature verification failed"));

    let bad_sig = key_dir.join("bad.sig");
    fs::write(
        &bad_sig,
        "-----BEGIN SSH SIGNATURE-----\nnot-valid\n-----END SSH SIGNATURE-----\n",
    )
    .unwrap();
    fs::copy(&bad_sig, &sidecar).unwrap();
    let check_bad =
        result_ok(&mcp_calls(&dir, &[], &[("relatum_check", r#"{"full":true}"#)]).remove(0));
    assert!(json::write_compact(&check_bad).contains("signature verification failed"));
    fs::remove_file(&sidecar).unwrap();

    // Standalone ssh-keygen fallback (SIGILLUM_BIN missing): bad sig & wrong ns fail, valid unlocks!
    let fallback_env = [("SIGILLUM_BIN", "nonexistent-sigillum-binary-for-test")];
    let (code, _, err) = cli(
        &dir,
        &[
            "edit",
            "_shared/kernel",
            "--author",
            "human",
            "--body",
            "Bad sig",
            "--sig",
            bad_sig.to_str().unwrap(),
            "--signers",
            signers_path.to_str().unwrap(),
        ],
        &fallback_env,
        None,
    );
    assert_eq!(code, 1);
    assert!(err.contains("signature verification failed"), "{err}");

    let (code, _, err) = cli(
        &dir,
        &[
            "edit",
            "_shared/kernel",
            "--author",
            "human",
            "--body",
            "Wrong ns",
            "--sig",
            sig_path.to_str().unwrap(),
            "--signers",
            signers_path.to_str().unwrap(),
            "--namespace",
            "other-ns",
        ],
        &fallback_env,
        None,
    );
    assert_eq!(code, 1);
    assert!(err.contains("signature verification failed"), "{err}");

    let (code, out, err) = cli(
        &dir,
        &[
            "edit",
            "_shared/kernel",
            "--author",
            "human",
            "--body",
            "Verified human update.",
            "--sig",
            sig_path.to_str().unwrap(),
            "--signers",
            signers_path.to_str().unwrap(),
        ],
        &fallback_env,
        None,
    );
    assert_eq!(code, 0, "{err}");
    assert!(out.contains("_shared/kernel"), "{out}");
    assert!(fs::read_to_string(&kernel_path)
        .unwrap()
        .contains("Verified human update."));

    // Live staged `sigillum.exe` (v0.4.0) verify-sig path if present.
    let staged_sigillum =
        PathBuf::from(r"C:\Users\miko5\AppData\Local\Temp\section2-bin\sigillum.exe");
    if staged_sigillum.is_file() {
        let canonical2 = canonicalise(&fs::read(&kernel_path).unwrap(), Scheme::C1).unwrap();
        let payload2 = key_dir.join("payload2");
        fs::write(&payload2, &canonical2).unwrap();
        let sign2 = Command::new("ssh-keygen")
            .args(["-Y", "sign", "-f"])
            .arg(&key_path)
            .args(["-n", "sigillum"])
            .arg(&payload2)
            .stdin(Stdio::null())
            .output()
            .unwrap();
        assert!(sign2.status.success());
        let sig2 = key_dir.join("payload2.sig");
        let (code, out, err) = cli(
            &dir,
            &[
                "supersede",
                "_shared/kernel",
                "_shared/v2",
                "--sig",
                sig2.to_str().unwrap(),
                "--signers",
                signers_path.to_str().unwrap(),
            ],
            &[("SIGILLUM_BIN", staged_sigillum.to_str().unwrap())],
            None,
        );
        assert_eq!(code, 0, "{err}");
        assert_eq!(out, "_shared/kernel -> _shared/v2\n");
    }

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
