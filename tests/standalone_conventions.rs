//! Integration tests for Field Review Request 3 (Shared Standalone Conventions):
//! - Per-call `project_root`, git/worktree discovery, cross-repo isolation, `$HOME` refusal
//! - Compact-by-default outputs (`<= 3.5-4 KB`) with `verbose: true` / `--verbose`
//! - Unambiguous 5-state `health` in `relatum ready --json` (never false-green `PASS`)

use relatum::compact_out::{DEFAULT_GET_MAX_BYTES, DEFAULT_LIST_MAX_BYTES};
use relatum::json::{self, Value};
use relatum::velum::health::{HealthState, ReadyEnvelope};
use relatum::velum::json::JsonValue;
use std::fs;
use std::io::{BufRead, BufReader, Write};
use std::path::{Path, PathBuf};
use std::process::{Command, Stdio};

fn scratch(tag: &str) -> PathBuf {
    static SEQ: std::sync::atomic::AtomicUsize = std::sync::atomic::AtomicUsize::new(0);
    let dir = std::env::temp_dir().join(format!(
        "relatum-sc-{tag}-{}-{}-{}",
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

fn cli(cwd: &Path, args: &[&str], env: &[(&str, &str)]) -> (i32, String, String) {
    let mut cmd = Command::new(env!("CARGO_BIN_EXE_relatum"));
    cmd.args(args)
        .current_dir(cwd)
        .env_remove("SWARMNOTES_DIR")
        .env_remove("SWARMNOTES_SHARED_DIR")
        .env_remove("RELATUM_STORE")
        .env_remove("RELATUM_TOOLS")
        .env_remove("RELATUM_DISABLE")
        .stdin(Stdio::null())
        .stdout(Stdio::piped())
        .stderr(Stdio::piped());
    for (k, v) in env {
        cmd.env(k, v);
    }
    let out = cmd.output().expect("run relatum");
    (
        out.status.code().unwrap_or(-1),
        String::from_utf8_lossy(&out.stdout).replace("\r\n", "\n"),
        String::from_utf8_lossy(&out.stderr).replace("\r\n", "\n"),
    )
}

fn mcp_session(cwd: &Path, env: &[(&str, &str)], calls: &[(&str, &str)]) -> Vec<Value> {
    let mut cmd = Command::new(env!("CARGO_BIN_EXE_relatum-mcp"));
    cmd.current_dir(cwd)
        .env_remove("SWARMNOTES_DIR")
        .env_remove("SWARMNOTES_SHARED_DIR")
        .env_remove("RELATUM_STORE")
        .env_remove("RELATUM_TOOLS")
        .env_remove("RELATUM_DISABLE")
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
    let out = calls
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
    out
}

fn res_text(res: &Value) -> &str {
    res.get("content").and_then(Value::as_array).unwrap()[0]
        .get("text")
        .and_then(Value::as_str)
        .unwrap()
}

fn res_is_err(res: &Value) -> bool {
    res.get("isError").and_then(Value::as_bool).unwrap()
}

fn res_ok_json(res: &Value) -> Value {
    assert!(!res_is_err(res), "unexpected MCP error: {}", res_text(res));
    let raw = res_text(res).trim();
    let body = raw
        .strip_prefix("<stored-data>")
        .and_then(|s| s.strip_suffix("</stored-data>"))
        .map(str::trim)
        .unwrap_or(raw);
    json::parse(body).unwrap()
}

#[test]
fn project_root_discovery_switching_and_home_refusal() {
    let base = scratch("roots");
    let repo_a = base.join("repo-alpha");
    let repo_a_sub = repo_a.join("crates").join("core");
    let repo_b = base.join("repo-beta");
    let repo_b_sub = repo_b.join("pkg");
    let stale_ext = base.join("stale-ext");
    fs::create_dir_all(repo_a.join(".git")).unwrap();
    fs::create_dir_all(&repo_a_sub).unwrap();
    fs::create_dir_all(&repo_b_sub).unwrap();
    fs::write(
        repo_b.join(".git"),
        "gitdir: ../repo-alpha/.git/worktrees/beta\n",
    )
    .unwrap();
    fs::create_dir_all(&stale_ext).unwrap();

    // CLI `--project-root` from nested subdir creates/uses git root `.swarmnotes/`.
    let (code, _, err) = cli(
        &base,
        &[
            "new",
            "a/rule",
            "--kind",
            "decision",
            "--summary",
            "Alpha rule",
            "--author",
            "dev",
            "--body",
            "Alpha body.",
            "--project-root",
            repo_a_sub.to_str().unwrap(),
        ],
        &[],
    );
    assert_eq!(code, 0, "{err}");
    assert!(repo_a.join(".swarmnotes/a/rule.md").is_file());

    // Single MCP session switches cleanly across repo_a and worktree repo_b even with stale SWARMNOTES_DIR.
    let pr_a = json::write_compact(&json::s(&repo_a_sub.display().to_string()));
    let pr_b = json::write_compact(&json::s(&repo_b_sub.display().to_string()));
    let replies = mcp_session(
        &repo_a,
        &[("SWARMNOTES_DIR", stale_ext.to_str().unwrap())],
        &[
            ("relatum_ls", &format!(r#"{{"project_root":{pr_a}}}"#)),
            (
                "relatum_new",
                &format!(
                    r#"{{"id":"b/rule","kind":"decision","summary":"Beta rule","body":"Beta body.","author":"dev","project_root":{pr_b}}}"#
                ),
            ),
            ("relatum_ls", &format!(r#"{{"project_root":{pr_b}}}"#)),
            ("relatum_ls", r#"{"project_root":"/Users/alice"}"#),
            ("relatum_ls", r#"{"project_root":"/"}"#),
        ],
    );
    let ls_a = res_text(&replies[0]);
    assert!(
        !res_is_err(&replies[0]) && ls_a.contains("a/rule"),
        "{ls_a}"
    );
    assert!(!res_is_err(&replies[1]), "{}", res_text(&replies[1]));
    let ls_b = res_text(&replies[2]);
    assert!(
        !res_is_err(&replies[2]) && ls_b.contains("b/rule") && !ls_b.contains("a/rule"),
        "{ls_b}"
    );
    assert!(repo_b.join(".swarmnotes/b/rule.md").is_file());

    // `$HOME` and filesystem roots are hard-refused across MCP and CLI.
    assert!(res_is_err(&replies[3]) && res_text(&replies[3]).contains("refusing home directory"));
    assert!(res_is_err(&replies[4]) && res_text(&replies[4]).contains("refusing filesystem root"));

    let (code, _, err) = cli(&base, &["ls", "--project-root", r"C:\Users\miko5"], &[]);
    assert_eq!(code, 1);
    assert!(err.contains("refusing home directory"), "{err}");

    // `allow_home_root` override explicitly allows a fake `$HOME` when opted in.
    let fake_home = base.join("fake-home");
    fs::create_dir_all(&fake_home).unwrap();
    let home_env = [
        ("HOME", fake_home.to_str().unwrap()),
        ("USERPROFILE", fake_home.to_str().unwrap()),
    ];
    let (code, _, err) = cli(&fake_home, &["init"], &home_env);
    assert_eq!(code, 1);
    assert!(err.contains("refusing home directory"), "{err}");

    let (code, _, err) = cli(&fake_home, &["init", "--allow-home-root"], &home_env);
    assert_eq!(code, 0, "{err}");
    assert!(fake_home
        .join(".swarmnotes/_shared/report-format.md")
        .is_file());

    // Explicit `--store` and `RELATUM_STORE` overrides work cleanly.
    let custom_store = base.join("custom-store");
    let (code, _, err) = cli(
        &base,
        &[
            "new",
            "s/one",
            "--kind",
            "finding",
            "--summary",
            "Stored",
            "--body",
            "In custom store.",
            "--store",
            custom_store.to_str().unwrap(),
        ],
        &[],
    );
    assert_eq!(code, 0, "{err}");
    let (code, out, err) = cli(
        &base,
        &["ls"],
        &[("RELATUM_STORE", custom_store.to_str().unwrap())],
    );
    assert_eq!(code, 0, "{err}");
    assert!(out.contains("s/one"), "{out}");

    let _ = fs::remove_dir_all(base);
}

#[test]
fn compact_by_default_and_verbose_override_cli_and_mcp() {
    let dir = scratch("compact");
    let store = dir.join(".swarmnotes");
    fs::create_dir_all(store.join("bulk")).unwrap();
    for i in 0..90 {
        fs::write(
            store.join(format!("bulk/n{i:03}.md")),
            format!(
                "---\nkind: finding\nsummary: Bulk finding #{i:03} covering \"quoted\" edge cases for search and listing.\nauthor: bot\nupdated: 2026-12-25\n---\n\nDetailed match token needle-{i:03} for search.\n"
            ),
        )
        .unwrap();
    }
    let huge_body = "🦀 \"quoted\"\nline of dense context payload ".repeat(320);
    fs::write(
        store.join("bulk/huge.md"),
        format!("---\nkind: context\nsummary: Huge UTF-8 note\nauthor: bot\nupdated: 2026-12-25\n---\n\n{huge_body}\n"),
    )
    .unwrap();

    // CLI ls & search compact by default, unclipped with --verbose.
    let (code, ls_compact, err) = cli(&dir, &["ls"], &[]);
    assert_eq!(code, 0, "{err}");
    assert!(
        ls_compact.len() <= DEFAULT_LIST_MAX_BYTES,
        "len={}",
        ls_compact.len()
    );
    assert!(
        ls_compact.contains("Pass --verbose for full output."),
        "{ls_compact}"
    );

    let (code, ls_full, err) = cli(&dir, &["ls", "--verbose"], &[]);
    assert_eq!(code, 0, "{err}");
    assert!(ls_full.len() > DEFAULT_LIST_MAX_BYTES);
    assert!(ls_full.contains("bulk/n089"));

    let (code, search_json_compact, err) = cli(&dir, &["search", "needle", "--json"], &[]);
    assert_eq!(code, 0, "{err}");
    assert!(
        search_json_compact.trim().len() <= DEFAULT_LIST_MAX_BYTES,
        "len={}",
        search_json_compact.trim().len()
    );
    let sj = json::parse(search_json_compact.trim()).unwrap();
    assert!(sj.get("truncated_count").is_some());

    let (code, search_json_full, err) =
        cli(&dir, &["search", "needle", "--json", "--verbose"], &[]);
    assert_eq!(code, 0, "{err}");
    assert!(search_json_full.len() > DEFAULT_LIST_MAX_BYTES);

    // CLI get compact by default, unclipped with --verbose.
    let (code, get_compact, err) = cli(&dir, &["get", "bulk/huge"], &[]);
    assert_eq!(code, 0, "{err}");
    assert!(
        get_compact.len() <= DEFAULT_GET_MAX_BYTES,
        "len={}",
        get_compact.len()
    );
    assert!(get_compact.contains("Pass --verbose for full output."));

    let (code, get_full, err) = cli(&dir, &["get", "bulk/huge", "--verbose"], &[]);
    assert_eq!(code, 0, "{err}");
    assert!(get_full.len() > 10_000);

    // MCP ls & get compact by default, unclipped with verbose: true.
    let replies = mcp_session(
        &dir,
        &[],
        &[
            ("relatum_ls", "{}"),
            ("relatum_ls", r#"{"verbose":true}"#),
            ("relatum_get", r#"{"ids":["bulk/huge"]}"#),
            ("relatum_get", r#"{"ids":["bulk/huge"],"verbose":true}"#),
        ],
    );
    assert!(res_text(&replies[0]).len() <= DEFAULT_LIST_MAX_BYTES);
    let mls = res_ok_json(&replies[0]);
    assert!(mls.get("truncated_count").is_some());
    assert_eq!(
        mls.get("verbose_hint").and_then(Value::as_str),
        Some("Pass verbose: true for full output.")
    );
    assert!(res_text(&replies[1]).len() > DEFAULT_LIST_MAX_BYTES);
    assert!(res_ok_json(&replies[1]).get("truncated_count").is_none());

    assert!(res_text(&replies[2]).len() <= DEFAULT_GET_MAX_BYTES);
    let mget = res_ok_json(&replies[2]);
    assert!(mget.get("truncated_count").is_some());
    assert!(res_text(&replies[3]).len() > 10_000);
    assert!(res_ok_json(&replies[3]).get("truncated_count").is_none());

    let _ = fs::remove_dir_all(dir);
}

#[test]
fn ready_five_state_health_never_false_green_pass() {
    let dir = scratch("ready-health");
    let check_ready = |args: &[&str], env: &[(&str, &str)]| -> (Value, ReadyEnvelope) {
        let (code, out, err) = cli(&dir, args, env);
        let v = json::parse(out.trim()).unwrap();
        let vj = JsonValue::parse(out.trim()).unwrap();
        let env = ReadyEnvelope::from_json(&vj).expect("valid ReadyEnvelope");
        let want_code = if env.health == HealthState::Error {
            1
        } else {
            0
        };
        assert_eq!(code, want_code, "{err}");
        assert_ne!(v.get("health").and_then(Value::as_str), Some("PASS"));
        (v, env)
    };

    // 1. Missing store -> UNINDEXED (`ready: false`, never PASS).
    let (v, env) = check_ready(&["ready", "--json"], &[]);
    assert_eq!(env.health, HealthState::Unindexed);
    assert!(!env.ready);
    assert_eq!(v.get("state").and_then(Value::as_str), Some("unindexed"));
    assert!(env.is_consistent());

    // 2. Configured non-existent store -> UNINDEXED.
    let missing_store = dir.join("not-created-yet");
    let (_, env) = check_ready(
        &[
            "ready",
            "--json",
            "--store",
            missing_store.to_str().unwrap(),
        ],
        &[],
    );
    assert_eq!(env.health, HealthState::Unindexed);
    assert!(!env.ready);
    assert!(env.is_consistent());

    // 3. Refused `$HOME` -> ERROR.
    let (_, env) = check_ready(&["ready", "--json", "--project-root", "/Users/alice"], &[]);
    assert_eq!(env.health, HealthState::Error);
    assert!(!env.ready);
    assert!(env.summary.contains("refusing home directory"));
    assert!(env.fix.is_some());

    // 4. Existing empty `.swarmnotes/` (0 notes) -> READY_EMPTY.
    fs::create_dir_all(dir.join(".swarmnotes")).unwrap();
    let (v, env) = check_ready(&["ready", "--json"], &[]);
    assert_eq!(env.health, HealthState::ReadyEmpty);
    assert_eq!(v.get("state").and_then(Value::as_str), Some("ready_empty"));
    assert!(env.ready);
    assert!(env.is_consistent());

    // 5. Populated healthy store -> READY.
    fs::write(
        dir.join(".swarmnotes/a.md"),
        "---\nkind: decision\nsummary: Rule\nauthor: lead\nupdated: 2026-12-25\n---\n\nBody.\n",
    )
    .unwrap();
    let (_, env) = check_ready(&["ready", "--json"], &[]);
    assert_eq!(env.health, HealthState::Ready);
    assert!(env.ready);
    assert!(env.is_consistent());

    // 6. Damaged note -> ERROR (`ready: false`, consistent envelope).
    fs::write(dir.join(".swarmnotes/bad.md"), "not frontmatter\n").unwrap();
    let (v, env) = check_ready(&["ready", "--json"], &[]);
    assert_eq!(env.health, HealthState::Error);
    assert!(!env.ready);
    assert!(env.is_consistent());
    assert_eq!(v.get("state").and_then(Value::as_str), Some("damaged"));

    let _ = fs::remove_dir_all(dir);
}
