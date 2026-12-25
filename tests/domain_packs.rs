//! Integration tests for Ideas 1.2 & 1.14: built-in immutable DomainPack
//! templates (`rattle-verification`, `core-engineering`), H2 section paging,
//! 4-tier hierarchy metadata (`tier: 1|2|3|4`), and universal-tier cleanroom lint.

use relatum::json::{self, Value};
use std::fs;
use std::io::{BufRead, BufReader, Write};
use std::path::{Path, PathBuf};
use std::process::{Command, Stdio};

fn scratch(tag: &str) -> PathBuf {
    static SEQ: std::sync::atomic::AtomicUsize = std::sync::atomic::AtomicUsize::new(0);
    let dir = std::env::temp_dir().join(format!(
        "relatum-dp-{tag}-{}-{}-{}",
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

fn cli(cwd: &Path, args: &[&str]) -> (i32, String, String) {
    let out = Command::new(env!("CARGO_BIN_EXE_relatum"))
        .args(args)
        .current_dir(cwd)
        .env_remove("SWARMNOTES_DIR")
        .env_remove("SWARMNOTES_SHARED_DIR")
        .env_remove("RELATUM_STORE")
        .env_remove("RELATUM_TOOLS")
        .env_remove("RELATUM_DISABLE")
        .stdin(Stdio::null())
        .stdout(Stdio::piped())
        .stderr(Stdio::piped())
        .output()
        .expect("run relatum");
    (
        out.status.code().unwrap_or(-1),
        String::from_utf8_lossy(&out.stdout).replace("\r\n", "\n"),
        String::from_utf8_lossy(&out.stderr).replace("\r\n", "\n"),
    )
}

fn mcp_session(cwd: &Path, calls: &[(&str, &str)]) -> Vec<Value> {
    let mut child = Command::new(env!("CARGO_BIN_EXE_relatum-mcp"))
        .current_dir(cwd)
        .env_remove("SWARMNOTES_DIR")
        .env_remove("SWARMNOTES_SHARED_DIR")
        .env_remove("RELATUM_STORE")
        .env_remove("RELATUM_TOOLS")
        .env_remove("RELATUM_DISABLE")
        .stdin(Stdio::piped())
        .stdout(Stdio::piped())
        .stderr(Stdio::null())
        .spawn()
        .expect("spawn relatum-mcp");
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
fn builtin_domain_pack_templates_cli_mcp_and_section_paging() {
    let dir = scratch("templates-cli");
    let (code, out, err) = cli(&dir, &["new", "--template", "rattle-verification"]);
    assert_eq!(code, 0, "{err}");
    assert_eq!(out.trim(), "_shared/rattle-verification-laws");

    let (code, out, err) = cli(&dir, &["new", "--template", "core-engineering"]);
    assert_eq!(code, 0, "{err}");
    assert_eq!(out.trim(), "_shared/core-engineering-laws");

    for cmd in ["check", "lint"] {
        let (code, out, err) = cli(&dir, &[cmd]);
        assert_eq!(code, 0, "{cmd}: {out}{err}");
        assert_eq!(out.trim(), "ok", "{cmd}: {out}");
    }

    // Immutable lock blocks autonomous edits.
    let (code, _, err) = cli(
        &dir,
        &[
            "edit",
            "_shared/rattle-verification-laws",
            "--author",
            "relatum",
            "--summary",
            "weakened",
        ],
    );
    assert_eq!(code, 1);
    assert!(err.contains("immutable"), "{err}");

    // Unknown template fails closed naming available templates.
    let (code, _, err) = cli(&dir, &["new", "--template", "does-not-exist"]);
    assert_eq!(code, 1);
    assert!(
        err.contains("rattle-verification") && err.contains("core-engineering"),
        "{err}"
    );

    // CLI H2 section paging returns ONLY the requested section.
    let (code, out, err) = cli(
        &dir,
        &[
            "get",
            "_shared/rattle-verification-laws#never-weaken-contract",
        ],
    );
    assert_eq!(code, 0, "{err}");
    assert!(out.contains("## never-weaken-contract"), "{out}");
    assert!(out.contains("Never delete, loosen"), "{out}");
    assert!(
        !out.contains("## spec-before-impl")
            && !out.contains("## auto-tactics-first")
            && !out.contains("## fix-code-not-proof"),
        "{out}"
    );

    let (code, out, err) = cli(
        &dir,
        &["get", "_shared/core-engineering-laws#chestertons-fence"],
    );
    assert_eq!(code, 0, "{err}");
    assert!(out.contains("## chestertons-fence"), "{out}");
    assert!(
        out.contains("git --no-optional-locks log -S")
            && out.contains("git --no-optional-locks blame"),
        "{out}"
    );
    assert!(
        !out.contains("## measure-before-cap")
            && !out.contains("## explicit-first-resolution")
            && !out.contains("## anti-goodhart-semantic-splitting"),
        "{out}"
    );

    // MCP template creation & H2 section retrieval.
    let mcp_dir = scratch("templates-mcp");
    let replies = mcp_session(
        &mcp_dir,
        &[
            ("relatum_new", r#"{"template":"rattle-verification"}"#),
            ("relatum_new", r#"{"template":"core-engineering"}"#),
            (
                "relatum_get",
                r#"{"ids":["_shared/rattle-verification-laws#never-weaken-contract","_shared/core-engineering-laws#chestertons-fence"]}"#,
            ),
            ("relatum_check", "{}"),
        ],
    );
    let r0 = res_ok_json(&replies[0]);
    assert_eq!(
        r0.get("id").and_then(Value::as_str),
        Some("_shared/rattle-verification-laws")
    );
    assert_eq!(r0.get("tier"), Some(&Value::Number("2".into())));
    assert_eq!(r0.get("immutable"), Some(&Value::Bool(true)));

    let r1 = res_ok_json(&replies[1]);
    assert_eq!(
        r1.get("id").and_then(Value::as_str),
        Some("_shared/core-engineering-laws")
    );

    let got = res_ok_json(&replies[2]);
    let notes = got.get("notes").and_then(Value::as_array).unwrap();
    assert_eq!(notes.len(), 2);
    assert_eq!(
        notes[0].get("section").and_then(Value::as_str),
        Some("never-weaken-contract")
    );
    assert_eq!(notes[0].get("tier"), Some(&Value::Number("2".into())));
    assert_eq!(notes[0].get("immutable"), Some(&Value::Bool(true)));
    let b0 = notes[0].get("body").and_then(Value::as_str).unwrap();
    assert!(b0.starts_with("## never-weaken-contract\n") && !b0.contains("## fix-code-not-proof"));
    assert_eq!(
        json::write_compact(notes[0].get("available_sections").unwrap()),
        r#"["spec-before-impl","auto-tactics-first","never-weaken-contract","fix-code-not-proof"]"#
    );

    assert_eq!(
        notes[1].get("section").and_then(Value::as_str),
        Some("chestertons-fence")
    );
    let b1 = notes[1].get("body").and_then(Value::as_str).unwrap();
    assert!(b1.starts_with("## chestertons-fence\n") && !b1.contains("## measure-before-cap"));
    assert_eq!(
        json::write_compact(notes[1].get("available_sections").unwrap()),
        r#"["measure-before-cap","explicit-first-resolution","chestertons-fence","anti-goodhart-semantic-splitting"]"#
    );

    let chk = res_ok_json(&replies[3]);
    assert_eq!(chk.get("ok"), Some(&Value::Bool(true)));
    assert_eq!(chk.get("errors"), Some(&Value::Number("0".into())));
    assert_eq!(chk.get("warnings"), Some(&Value::Number("0".into())));

    let _ = fs::remove_dir_all(dir);
    let _ = fs::remove_dir_all(mcp_dir);
}

#[test]
fn four_tier_metadata_and_cleanroom_lint_fence() {
    let base = scratch("cleanroom-base");
    let repo = base.join("acme-payments");
    fs::create_dir_all(repo.join(".git")).unwrap();

    // Invalid tier fails closed on CLI and MCP.
    let (code, _, err) = cli(
        &repo,
        &[
            "new",
            "_shared/bad",
            "--kind",
            "convention",
            "--summary",
            "Bad tier",
            "--tier",
            "5",
            "--body",
            "Body.",
        ],
    );
    assert_eq!(code, 2);
    assert!(err.contains("argument --tier"), "{err}");

    let mcp_bad = mcp_session(
        &repo,
        &[(
            "relatum_new",
            r#"{"id":"_shared/bad","kind":"convention","summary":"s","body":"b","tier":0}"#,
        )],
    )
    .remove(0);
    assert!(res_is_err(&mcp_bad));
    assert!(
        res_text(&mcp_bad).contains("tier must be 1"),
        "{}",
        res_text(&mcp_bad)
    );

    // Hand-written bad tier fails `check` with `bad tier` error.
    let store = repo.join(".swarmnotes");
    fs::create_dir_all(store.join("_shared")).unwrap();
    fs::write(
        store.join("_shared/invalid-tier.md"),
        "---\nkind: convention\nsummary: Invalid\nauthor: a\nupdated: 2026-12-25\ntier: 9\n---\n\nText.\n",
    )
    .unwrap();
    let (code, out, _) = cli(&repo, &["check"]);
    assert_eq!(code, 1);
    assert!(
        out.contains("_shared/invalid-tier: tier must be 1"),
        "{out}"
    );
    fs::remove_file(store.join("_shared/invalid-tier.md")).unwrap();

    // Universal Tiers 1-3 reject local/repo paths, home refs, and enclosing repo name AT WRITE TIME.
    let leaky = "\
Read D:\\Coding Projects\\Specula\\src\\lib.rs, /Users/alice/dev, /home/bob/work,
$HOME/.config/tool, .swarmwork/handoff.md, .git/config, and acme-payments/crates/ledger.";
    for tier in ["1", "2", "3"] {
        let id = format!("_shared/t{tier}-leak");
        let (code, _, err) = cli(
            &repo,
            &[
                "new",
                &id,
                "--kind",
                "convention",
                "--summary",
                "Leaky universal rule",
                "--author",
                "lead",
                "--tier",
                tier,
                "--body",
                leaky,
            ],
        );
        assert_eq!(code, 1, "write-time cleanroom must reject tier {tier}");
        assert!(err.contains("cleanroom leak"), "{err}");

        // Hand-edited leaky files on disk are also caught by `relatum check`.
        fs::write(
            store.join(format!("_shared/t{tier}-leak.md")),
            format!(
                "---\nkind: convention\nsummary: Leaky universal rule\nauthor: lead\nupdated: 2026-12-25\ntier: {tier}\n---\n\n{leaky}\n"
            ),
        )
        .unwrap();
    }
    // Tier 4 Repo/Org Overlay explicitly allows local/repo paths.
    let (code, _, err) = cli(
        &repo,
        &[
            "new",
            "_shared/t4-overlay",
            "--kind",
            "convention",
            "--summary",
            "Repo overlay",
            "--author",
            "lead",
            "--tier",
            "4",
            "--body",
            leaky,
        ],
    );
    assert_eq!(code, 0, "{err}");

    let (code, out, _) = cli(&repo, &["check", "--json"]);
    assert_eq!(code, 1, "{out}");
    let summary = json::parse(out.trim()).unwrap();
    assert_eq!(summary.get("ok"), Some(&Value::Bool(false)));
    let classes = json::write_compact(summary.get("classes").unwrap());
    assert!(classes.contains(r#""class":"cleanroom leak""#), "{classes}");

    let (code, full, _) = cli(&repo, &["check"]);
    assert_eq!(code, 1);
    for id in ["_shared/t1-leak", "_shared/t2-leak", "_shared/t3-leak"] {
        assert!(full.contains(id), "{full}");
    }
    assert!(!full.contains("_shared/t4-overlay"), "{full}");

    // Removing the leaky T1-T3 notes leaves T4 overlay completely clean.
    for tier in ["1", "2", "3"] {
        fs::remove_file(store.join(format!("_shared/t{tier}-leak.md"))).unwrap();
    }
    let (code, out, _) = cli(&repo, &["check"]);
    assert_eq!(code, 0, "{out}");
    assert_eq!(out.trim(), "ok");

    let _ = fs::remove_dir_all(base);
}
