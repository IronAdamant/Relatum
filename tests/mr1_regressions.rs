//! Targeted regression suite for Meta-Adversarial Review #1 findings MR1-5 and MR1-9.

use relatum::grammar;
use relatum::json::{self, Value, MAX_JSON_DEPTH};
use relatum::store;
use std::fs;
use std::io::Write;
use std::path::{Path, PathBuf};
use std::process::{Command, Stdio};

struct Cleanup(PathBuf);
impl Drop for Cleanup {
    fn drop(&mut self) {
        let _ = fs::remove_dir_all(&self.0);
    }
}

fn scratch(tag: &str) -> PathBuf {
    static SEQ: std::sync::atomic::AtomicUsize = std::sync::atomic::AtomicUsize::new(0);
    let dir = std::env::temp_dir().join(format!(
        "relatum-mr1-{tag}-{}-{}-{}",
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

fn cli(cwd: &Path, args: &[&str], stdin_bytes: Option<&[u8]>) -> (i32, String, String) {
    let mut cmd = Command::new(env!("CARGO_BIN_EXE_relatum"));
    cmd.args(args)
        .current_dir(cwd)
        .env_remove("SWARMNOTES_DIR")
        .env_remove("SWARMNOTES_SHARED_DIR")
        .env_remove("RELATUM_STORE")
        .env_remove("RELATUM_TOOLS")
        .env_remove("RELATUM_DISABLE")
        .stdout(Stdio::piped())
        .stderr(Stdio::piped());
    if stdin_bytes.is_some() {
        cmd.stdin(Stdio::piped());
    } else {
        cmd.stdin(Stdio::null());
    }
    let mut child = cmd.spawn().expect("spawn relatum");
    if let Some(bytes) = stdin_bytes {
        let mut stdin = child.stdin.take().unwrap();
        stdin.write_all(bytes).unwrap();
    }
    let out = child.wait_with_output().expect("wait relatum");
    (
        out.status.code().unwrap_or(-1),
        String::from_utf8_lossy(&out.stdout).replace("\r\n", "\n"),
        String::from_utf8_lossy(&out.stderr).replace("\r\n", "\n"),
    )
}

#[test]
fn mr1_5_json_parser_enforces_max_depth_without_stack_overflow() {
    assert_eq!(MAX_JSON_DEPTH, 128);

    // Exact depth ceiling is accepted for both arrays and objects.
    let ok_arr = format!(
        "{}1{}",
        "[".repeat(MAX_JSON_DEPTH),
        "]".repeat(MAX_JSON_DEPTH)
    );
    assert!(json::parse(&ok_arr).is_ok());

    let ok_obj = format!(
        "{}1{}",
        r#"{"a":"#.repeat(MAX_JSON_DEPTH),
        "}".repeat(MAX_JSON_DEPTH)
    );
    assert!(json::parse(&ok_obj).is_ok());

    // Depth ceiling + 1 is rejected cleanly.
    let over_arr = format!(
        "{}1{}",
        "[".repeat(MAX_JSON_DEPTH + 1),
        "]".repeat(MAX_JSON_DEPTH + 1)
    );
    let err = json::parse(&over_arr).unwrap_err();
    assert!(err.message.contains("depth"), "unexpected err: {err}");

    let over_obj = format!(
        "{}1{}",
        r#"{"a":"#.repeat(MAX_JSON_DEPTH + 1),
        "}".repeat(MAX_JSON_DEPTH + 1)
    );
    let err = json::parse(&over_obj).unwrap_err();
    assert!(err.message.contains("depth"), "unexpected err: {err}");

    // 20k adversarial nesting payloads return clean errors instead of 0xC00000FD.
    for payload in [
        "[".repeat(20_000),
        "{".repeat(20_000),
        r#"{"a":"#.repeat(20_000),
        r#"[{"a":"#.repeat(10_000),
    ] {
        assert!(json::parse(&payload).is_err());
    }

    // Multi-byte UTF-8 strings round-trip cleanly through the parser.
    let parsed = json::parse(r#"{"k":"aé日🦀"}"#).unwrap();
    assert_eq!(parsed.get("k").and_then(Value::as_str), Some("aé日🦀"));
}

#[test]
fn mr1_5_cli_batch_rejects_20k_deep_json_cleanly() {
    let dir = scratch("mr1-5-cli");
    let _g = Cleanup(dir.clone());
    fs::create_dir_all(dir.join(".swarmnotes")).unwrap();

    for payload in [
        "[".repeat(20_000),
        "{".repeat(20_000),
        r#"{"a":"#.repeat(20_000),
    ] {
        let (code, _, err) = cli(&dir, &["new", "--batch", "-"], Some(payload.as_bytes()));
        assert_eq!(code, 1, "expected clean exit 1, stderr: {err}");
        assert!(err.contains("--batch: not JSON"), "stderr: {err}");
    }
}

#[test]
fn mr1_5_mcp_returns_minus_32700_on_20k_deep_json_and_stays_alive() {
    let dir = scratch("mr1-5-mcp");
    let _g = Cleanup(dir.clone());
    fs::create_dir_all(dir.join(".swarmnotes")).unwrap();

    let mut child = Command::new(env!("CARGO_BIN_EXE_relatum-mcp"))
        .current_dir(&dir)
        .env_remove("SWARMNOTES_DIR")
        .env_remove("RELATUM_STORE")
        .stdin(Stdio::piped())
        .stdout(Stdio::piped())
        .stderr(Stdio::piped())
        .spawn()
        .expect("spawn relatum-mcp");

    let mut stdin = child.stdin.take().unwrap();
    // 1..3: 20k-deep raw JSON lines -> each must return JSON-RPC -32700.
    writeln!(stdin, "{}", "[".repeat(20_000)).unwrap();
    writeln!(stdin, "{}", "{".repeat(20_000)).unwrap();
    writeln!(stdin, "{}", r#"{"a":"#.repeat(20_000)).unwrap();
    // 4: 20k-deep JSON smuggled inside a stringified `ids` argument -> clean tool error.
    let nested_ids = "[".repeat(20_000);
    writeln!(
        stdin,
        r#"{{"jsonrpc":"2.0","id":4,"method":"tools/call","params":{{"name":"relatum_get","arguments":{{"ids":"{nested_ids}"}}}}}}"#
    )
    .unwrap();
    // 5: Subsequent valid ping proves the server survived without crashing.
    writeln!(stdin, r#"{{"jsonrpc":"2.0","id":99,"method":"ping"}}"#).unwrap();
    drop(stdin);

    let out = child.wait_with_output().expect("wait relatum-mcp");
    assert!(
        out.status.success(),
        "relatum-mcp crashed: {:?} stderr={}",
        out.status,
        String::from_utf8_lossy(&out.stderr)
    );
    let stdout = String::from_utf8_lossy(&out.stdout);
    let lines: Vec<&str> = stdout.lines().collect();
    assert_eq!(lines.len(), 5, "expected 5 JSON-RPC replies: {stdout}");

    for (idx, line) in lines.iter().take(3).enumerate() {
        let reply = json::parse(line).unwrap();
        assert_eq!(
            reply.get("error").and_then(|e| e.get("code")),
            Some(&Value::Number("-32700".into())),
            "reply[{idx}] should be -32700: {line}"
        );
    }

    let r3 = json::parse(lines[3]).unwrap();
    assert_eq!(
        r3.get("result").and_then(|r| r.get("isError")),
        Some(&Value::Bool(true)),
        "deep stringified ids should return clean tool error: {}",
        lines[3]
    );

    let r4 = json::parse(lines[4]).unwrap();
    assert_eq!(r4.get("id"), Some(&Value::Number("99".into())));
    assert!(
        r4.get("result").is_some(),
        "ping reply failed: {}",
        lines[4]
    );
}

#[test]
fn mr1_9_utf8_char_boundary_cleaned_id_and_note_id_of_never_panic() {
    // 1-byte, 2-byte ('é'), 3-byte ('日'/'本'/'語'), and 4-byte ('🦀') combinations.
    let samples = [
        "a",
        "é",
        "éé",
        "aé",
        "éa",
        "日",
        "日a",
        "a日",
        "ab日",
        "ab日本語",
        "a日本語",
        "ab日本a",
        "ab日本語.MD",
        "ab日本語.md",
        "🦀",
        "a🦀",
        "🦀a",
        "🦀.M",
        "🦀.MD",
        "🦀.md",
        ".MD",
        "a.MD",
        ".swarmnotes/🦀.MD",
        "relatum:🦀",
        "\"🦀\"",
        "`ab日本語`",
    ];

    for sample in samples {
        let cleaned = grammar::cleaned_id(sample);
        if sample == "a.MD" {
            assert_eq!(cleaned.as_deref(), Some("a"));
        } else {
            assert_eq!(cleaned, None, "unexpected cleaned_id for {sample:?}");
        }
        let _ = grammar::cleaned_scope(sample);
        let _ = grammar::suggested_id(sample);
    }

    let root = Path::new("store_root");
    assert_eq!(store::note_id_of(root, &root.join("🦀")), "🦀");
    assert_eq!(store::note_id_of(root, &root.join("a🦀")), "a🦀");
    assert_eq!(store::note_id_of(root, &root.join("éé")), "éé");
    assert_eq!(store::note_id_of(root, &root.join("日a")), "日a");
    assert_eq!(store::note_id_of(root, &root.join("ab日本語")), "ab日本語");
    assert_eq!(store::note_id_of(root, &root.join("ab日本a")), "ab日本a");
    assert_eq!(store::note_id_of(root, &root.join("🦀.md")), "🦀");
    assert_eq!(
        store::note_id_of(root, &root.join("ab日本語.md")),
        "ab日本語"
    );

    if cfg!(windows) {
        assert_eq!(store::note_id_of(root, &root.join("🦀.MD")), "🦀");
        assert_eq!(
            store::note_id_of(root, &root.join("ab日本語.MD")),
            "ab日本語"
        );
        assert_eq!(store::note_id_of(root, &root.join("éé.Md")), "éé");
        assert_eq!(store::note_id_of(root, &root.join("a.MD")), "a");
    }
}

#[test]
fn mr1_9_cli_and_mcp_handle_multibyte_utf8_ids_and_filenames_without_panic() {
    let dir = scratch("mr1-9");
    let _g = Cleanup(dir.clone());
    let store = dir.join(".swarmnotes");
    fs::create_dir_all(store.join("good")).unwrap();
    fs::write(
        store.join("good/ok.md"),
        "---\nkind: decision\nsummary: Healthy note\nauthor: dev\nupdated: 2026-12-25\n---\n\nBody.\n",
    )
    .unwrap();
    for filename in ["🦀.MD", "ab日本語.MD", "a🦀.md", "éé.MD", "日a.md"] {
        fs::write(
            store.join(filename),
            "---\nkind: finding\nsummary: UTF-8 filename\nauthor: dev\nupdated: 2026-12-25\n---\n\nBody.\n",
        )
        .unwrap();
    }

    // CLI `relatum get` with multi-byte UTF-8 IDs must return clean error (exit 1), never panic (101).
    for id in ["🦀", "🦀.MD", "ab日本語", "a🦀", "éé", "日a", "ab日本a"] {
        let (code, _, err) = cli(&dir, &["get", id], None);
        assert_eq!(code, 1, "relatum get {id:?} exited {code}, stderr={err}");
        assert!(
            !err.contains("panicked") && !err.contains("char boundary"),
            "panic on {id:?}: {err}"
        );
    }

    // CLI `relatum ls` and `relatum check` must handle UTF-8 `.MD`/`.md` files on disk cleanly.
    let (code, out, err) = cli(&dir, &["ls"], None);
    assert_eq!(code, 0, "relatum ls failed: {err}");
    assert!(out.contains("good/ok"), "healthy note missing: {out}");
    assert!(!err.contains("panicked") && !err.contains("char boundary"));

    let (code, out, err) = cli(&dir, &["check"], None);
    assert_eq!(code, 1, "expected invalid-id check failure, out={out}");
    assert!(!err.contains("panicked") && !err.contains("char boundary"));

    // MCP `relatum_get` and `relatum_ls` must never panic on multi-byte UTF-8 IDs or filenames.
    let mut child = Command::new(env!("CARGO_BIN_EXE_relatum-mcp"))
        .current_dir(&dir)
        .env_remove("SWARMNOTES_DIR")
        .env_remove("RELATUM_STORE")
        .stdin(Stdio::piped())
        .stdout(Stdio::piped())
        .stderr(Stdio::piped())
        .spawn()
        .expect("spawn relatum-mcp");

    let mut stdin = child.stdin.take().unwrap();
    writeln!(
        stdin,
        r#"{{"jsonrpc":"2.0","id":1,"method":"tools/call","params":{{"name":"relatum_get","arguments":{{"ids":["🦀","🦀.MD","ab日本語","a🦀","éé","日a"]}}}}}}"#
    )
    .unwrap();
    writeln!(
        stdin,
        r#"{{"jsonrpc":"2.0","id":2,"method":"tools/call","params":{{"name":"relatum_ls","arguments":{{}}}}}}"#
    )
    .unwrap();
    writeln!(stdin, r#"{{"jsonrpc":"2.0","id":3,"method":"ping"}}"#).unwrap();
    drop(stdin);

    let out = child.wait_with_output().expect("wait relatum-mcp");
    assert!(out.status.success());
    let stdout = String::from_utf8_lossy(&out.stdout);
    let lines: Vec<&str> = stdout.lines().collect();
    assert_eq!(lines.len(), 3, "expected 3 replies: {stdout}");

    let r0 = json::parse(lines[0]).unwrap();
    assert!(
        r0.get("error").is_none(),
        "MCP get panicked with JSON-RPC error: {}",
        lines[0]
    );
    let r1 = json::parse(lines[1]).unwrap();
    assert_eq!(
        r1.get("result").and_then(|r| r.get("isError")),
        Some(&Value::Bool(false)),
        "MCP ls failed: {}",
        lines[1]
    );
    assert!(lines[1].contains("good/ok"));

    let r2 = json::parse(lines[2]).unwrap();
    assert_eq!(r2.get("id"), Some(&Value::Number("3".into())));
    assert!(r2.get("result").is_some());
}
