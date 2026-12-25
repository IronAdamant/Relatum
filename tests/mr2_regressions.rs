//! Meta-Review #2 regression tests for `Relatum`:
//! - `MR2-S-16`: Lower `redact_secrets` early-return guard from `< 16` to `< 10`
//!   so short credentialed URLs (`http://a:p@x.io`, `ftp://u:p@h`, `ws://a:b@c`,
//!   `ssh://u:p@h`) redact cleanly across direct redaction and live MCP replies.

use relatum::json::{self, Value};
use relatum::mcp_redact::redact_secrets;
use std::fs;
use std::io::{BufRead, BufReader, Write};
use std::path::{Path, PathBuf};
use std::process::{Command, Stdio};

const CLI_BIN: &str = env!("CARGO_BIN_EXE_relatum");
const MCP_BIN: &str = env!("CARGO_BIN_EXE_relatum-mcp");

fn temp_repo(tag: &str) -> PathBuf {
    static NEXT: std::sync::atomic::AtomicUsize = std::sync::atomic::AtomicUsize::new(0);
    let dir = std::env::temp_dir().join(format!(
        "relatum-mr2-{tag}-{}-{}-{}",
        std::process::id(),
        NEXT.fetch_add(1, std::sync::atomic::Ordering::Relaxed),
        std::time::SystemTime::now()
            .duration_since(std::time::UNIX_EPOCH)
            .map(|d| d.as_nanos())
            .unwrap_or(0)
    ));
    let _ = fs::remove_dir_all(&dir);
    fs::create_dir_all(&dir).expect("create temp repo");
    dir
}

fn mcp_exchange(cwd: &Path, lines: &[&str]) -> Vec<Value> {
    let mut child = Command::new(MCP_BIN)
        .current_dir(cwd)
        .env_remove("SWARMNOTES_DIR")
        .env_remove("SWARMNOTES_SHARED_DIR")
        .env_remove("RELATUM_STORE")
        .stdin(Stdio::piped())
        .stdout(Stdio::piped())
        .stderr(Stdio::null())
        .spawn()
        .expect("spawn relatum-mcp");
    let mut stdin = child.stdin.take().unwrap();
    let mut reader = BufReader::new(child.stdout.take().unwrap());
    let mut replies = Vec::with_capacity(lines.len());
    for req in lines {
        stdin.write_all(req.as_bytes()).unwrap();
        stdin.write_all(b"\n").unwrap();
        stdin.flush().unwrap();
        let mut line = String::new();
        reader.read_line(&mut line).unwrap();
        replies.push(json::parse(line.trim_end()).expect("valid json-rpc reply"));
    }
    drop(stdin);
    let _ = child.wait();
    replies
}

#[test]
fn mr2_s16_short_credentialed_urls_under_16_bytes_redact_cleanly() {
    for (input, expected) in [
        ("http://a:p@x.io", "http://[REDACTED:url_credentials]@x.io"),
        ("ftp://u:p@h", "ftp://[REDACTED:url_credentials]@h"),
        ("ws://a:b@c", "ws://[REDACTED:url_credentials]@c"),
        ("ssh://u:p@h", "ssh://[REDACTED:url_credentials]@h"),
    ] {
        assert!(
            input.len() < 16 && input.len() >= 10,
            "test input must exercise 10..16 range: {input}"
        );
        let out = redact_secrets(input);
        assert_eq!(out, expected, "input={input}");
        assert_eq!(redact_secrets(&out), out, "must be idempotent: {input}");
    }

    // Benign short non-credential strings stay unchanged.
    for safe in ["short", "http://x.io", "ftp://host", "user:pass"] {
        assert_eq!(redact_secrets(safe), safe);
    }

    // End-to-end via live `relatum-mcp`: short credentialed URL as the entire summary & body.
    let dir = temp_repo("s16-mcp");
    let init = Command::new(CLI_BIN)
        .current_dir(&dir)
        .env_remove("SWARMNOTES_DIR")
        .env_remove("SWARMNOTES_SHARED_DIR")
        .env_remove("RELATUM_STORE")
        .arg("init")
        .status()
        .expect("relatum init");
    assert!(init.success());

    let sec_dir = dir.join(".swarmnotes/sec");
    fs::create_dir_all(&sec_dir).unwrap();
    fs::write(
        sec_dir.join("short-url.md"),
        "---\nkind: finding\nsummary: http://a:p@x.io\nstatus: active\n---\n\nftp://u:p@h\n",
    )
    .unwrap();

    let replies = mcp_exchange(
        &dir,
        &[
            r#"{"jsonrpc":"2.0","id":0,"method":"initialize","params":{"protocolVersion":"2025-06-18","capabilities":{},"clientInfo":{"name":"mr2","version":"0"}}}"#,
            r#"{"jsonrpc":"2.0","id":1,"method":"tools/call","params":{"name":"relatum_ls","arguments":{"include_bodies":true,"verbose":true}}}"#,
            r#"{"jsonrpc":"2.0","id":2,"method":"tools/call","params":{"name":"relatum_get","arguments":{"ids":["sec/short-url"],"verbose":true}}}"#,
        ],
    );
    assert_eq!(replies.len(), 3);
    for idx in [1usize, 2] {
        let wire = json::write_compact(&replies[idx]);
        assert!(
            !wire.contains("http://a:p@x.io") && !wire.contains("ftp://u:p@h"),
            "reply {idx} leaked short URL credentials: {wire}"
        );
        assert!(
            wire.contains("http://[REDACTED:url_credentials]@x.io"),
            "reply {idx} missing redacted http URL: {wire}"
        );
        assert!(
            wire.contains("ftp://[REDACTED:url_credentials]@h"),
            "reply {idx} missing redacted ftp URL: {wire}"
        );
    }
    let _ = fs::remove_dir_all(&dir);
}
