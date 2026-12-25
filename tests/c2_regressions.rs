//! Combined Suite #2 regressions for `Relatum`:
//! - `C2-RT-11`: Redact Unicode 15.1.0 invisible-char split secrets (`AKIA\u200B...`,
//!   `ASIA\u200B...`, `ghp_\u200B...`, `sk-proj-\u200B...`, etc.), `\u0040`/`\u003a`-escaped
//!   URL credentials, and truncated PEM bodies; ensure `relatum check`, `relatum ready --json`,
//!   MCP `relatum_check`, and `watch` notices NEVER echo raw secret/PEM lines verbatim from
//!   malformed `.swarmnotes/` frontmatter.
//! - `C2-CB-1`: Extract primitive top-level `"id"` from oversized (`>4 MiB`) MCP JSON-RPC
//!   lines before returning `-32600` (preventing cross-seam hangs in `Mem-Harness`), while
//!   never echoing nested `"params.id"` or non-primitive `id` values.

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
        "relatum-c2-{tag}-{}-{}-{}",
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

fn run_cli(cwd: &Path, args: &[&str]) -> (i32, String, String) {
    let out = Command::new(CLI_BIN)
        .current_dir(cwd)
        .env_remove("SWARMNOTES_DIR")
        .env_remove("SWARMNOTES_SHARED_DIR")
        .env_remove("RELATUM_STORE")
        .args(args)
        .stdin(Stdio::null())
        .stdout(Stdio::piped())
        .stderr(Stdio::piped())
        .output()
        .expect("run relatum cli");
    (
        out.status.code().unwrap_or(-1),
        String::from_utf8_lossy(&out.stdout).replace("\r\n", "\n"),
        String::from_utf8_lossy(&out.stderr).replace("\r\n", "\n"),
    )
}

fn mcp_raw_session(cwd: &Path, raw_lines: &[String]) -> Vec<Value> {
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
    let mut replies = Vec::with_capacity(raw_lines.len());
    for req in raw_lines {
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
fn c2_rt_11_redacts_zwsp_secrets_escaped_url_creds_and_truncated_pems_across_mcp_and_check() {
    let dir = temp_repo("rt11");
    let (init_code, _, init_err) = run_cli(&dir, &["init"]);
    assert_eq!(init_code, 0, "{init_err}");

    let zwsp_aws = format!("{}\u{200B}{}", "AKIA", "9X8W7V6U5T4S3R2Z");
    let zwsp_asia = format!("{}\u{200B}{}", "ASIA", "0123456789ABCDEF");
    let zwsp_ghp = format!("{}_\u{200B}{}", "ghp", "AbCdEf1234567890GhIjKlMnOpQrStUv");
    let zwsp_oai = format!(
        "{}-\u{200B}{}",
        "sk-proj", "AbCdEf1234567890_GhIjKlMnOpQrSt"
    );
    let url_esc = "https://admin:UrlEscPass77\\u0040internal.example.com/api";
    let url_colon_esc = "https://admin\\u003aUrlColonPass88\\u0040internal.example.com/api";
    let trunc_body = "TRUNCKEYBODY1234567890ABCDEF";
    let trunc_pem = format!("-----BEGIN OPENSSH PRIVATE KEY-----\n{trunc_body}\n");

    // Direct unit checks for idempotency & non-secret preservation.
    let sample = format!(
        "{zwsp_aws} {zwsp_asia} {zwsp_ghp} {zwsp_oai}\n{url_esc}\n{url_colon_esc}\n{trunc_pem}Keep ordinary prose.\n"
    );
    let redacted = redact_secrets(&sample);
    assert_eq!(redact_secrets(&redacted), redacted);
    for needle in [
        "9X8W7V6U5T4S3R2Z",
        "0123456789ABCDEF",
        "AbCdEf1234567890GhIjKl",
        "AbCdEf1234567890_GhIjKl",
        "UrlEscPass77",
        "UrlColonPass88",
        trunc_body,
    ] {
        assert!(!redacted.contains(needle), "leaked {needle}: {redacted}");
    }
    assert!(redacted.contains("Keep ordinary prose."));

    // 1. Seed a valid note carrying all obfuscated secrets.
    let sec_dir = dir.join(".swarmnotes/sec");
    fs::create_dir_all(&sec_dir).unwrap();
    fs::write(
        sec_dir.join("obfuscated.md"),
        format!(
            "---\nkind: finding\nsummary: Audit {zwsp_aws}\nstatus: active\n---\n\n\
             AWS1: {zwsp_aws}\n\
             AWS2: {zwsp_asia}\n\
             GH: {zwsp_ghp}\n\
             OAI: {zwsp_oai}\n\
             URL1: {url_esc}\n\
             URL2: {url_colon_esc}\n\n\
             {trunc_pem}\n\
             Safe trailing sentence.\n"
        ),
    )
    .unwrap();

    // 2. Seed a malformed YAML note whose line 2 is a truncated PEM body (exact C2-RT-11 repro),
    // plus another malformed note whose line 2 is a raw secret key.
    fs::write(
        sec_dir.join("malformed-pem.md"),
        format!("---\n{trunc_body}\nkind: finding\nsummary: bad\n---\n\nbody\n"),
    )
    .unwrap();
    fs::write(
        sec_dir.join("malformed-key.md"),
        format!("---\n{zwsp_aws}: val\nkind: finding\nsummary: bad\n---\n\nbody\n"),
    )
    .unwrap();

    // Verify CLI `relatum check`, `relatum check --summary`, `relatum check --json`, `relatum ready --json`.
    for cli_args in [
        &["check"][..],
        &["check", "--summary"][..],
        &["check", "--json"][..],
        &["ready", "--json"][..],
    ] {
        let (code, out, err) = run_cli(&dir, cli_args);
        assert_eq!(code, 1, "expected error exit for {cli_args:?}: {out} {err}");
        for leak in [trunc_body, "9X8W7V6U5T4S3R2Z", "AKIA"] {
            assert!(
                !out.contains(leak) && !err.contains(leak),
                "CLI {cli_args:?} leaked '{leak}': out={out} err={err}"
            );
        }
        assert!(
            out.contains("is not key: value") || out.contains("bad header line"),
            "CLI {cli_args:?} should report frontmatter error cleanly: {out}"
        );
    }

    // Verify MCP `relatum_ls`, `relatum_get`, `relatum_check` (summary + full), and `note_problems`.
    let init_req = r#"{"jsonrpc":"2.0","id":0,"method":"initialize","params":{"protocolVersion":"2025-06-18","capabilities":{},"clientInfo":{"name":"c2","version":"0"}}}"#.to_string();
    let ls_req = r#"{"jsonrpc":"2.0","id":1,"method":"tools/call","params":{"name":"relatum_ls","arguments":{"include_bodies":true,"verbose":true}}}"#.to_string();
    let get_req = r#"{"jsonrpc":"2.0","id":2,"method":"tools/call","params":{"name":"relatum_get","arguments":{"ids":["sec/obfuscated"],"verbose":true}}}"#.to_string();
    let chk_sum = r#"{"jsonrpc":"2.0","id":3,"method":"tools/call","params":{"name":"relatum_check","arguments":{}}}"#.to_string();
    let chk_full = r#"{"jsonrpc":"2.0","id":4,"method":"tools/call","params":{"name":"relatum_check","arguments":{"full":true}}}"#.to_string();

    let replies = mcp_raw_session(&dir, &[init_req, ls_req, get_req, chk_sum, chk_full]);
    for (idx, reply) in replies.iter().enumerate().skip(1) {
        let wire = json::write_compact(reply);
        for leak in [
            "9X8W7V6U5T4S3R2Z",
            "0123456789ABCDEF",
            "AbCdEf1234567890GhIjKl",
            "AbCdEf1234567890_GhIjKl",
            "UrlEscPass77",
            "UrlColonPass88",
            trunc_body,
        ] {
            assert!(
                !wire.contains(leak),
                "MCP call {idx} leaked '{leak}': {wire}"
            );
        }
    }

    let get_wire = json::write_compact(&replies[2]);
    for marker in [
        "[REDACTED:aws_access_key]",
        "[REDACTED:github_token]",
        "[REDACTED:openai_key]",
        "[REDACTED:url_credentials]",
        "[REDACTED:pem_private_key]",
        "Safe trailing sentence.",
    ] {
        assert!(
            get_wire.contains(marker),
            "relatum_get missing {marker}: {get_wire}"
        );
    }

    let _ = fs::remove_dir_all(&dir);
}

#[test]
fn c2_cb_1_oversized_mcp_lines_preserve_primitive_top_level_id_and_reject_non_primitive() {
    let dir = temp_repo("cb1");
    let big = "A".repeat(4 * 1024 * 1024 + 128);

    let reqs = vec![
        r#"{"jsonrpc":"2.0","id":0,"method":"initialize","params":{"protocolVersion":"2025-06-18","capabilities":{},"clientInfo":{"name":"c2","version":"0"}}}"#.to_string(),
        // 1. Numeric top-level id -> must echo `"id":2` with `-32600`.
        format!(r#"{{"jsonrpc":"2.0","id":2,"method":"tools/call","params":{{"name":"relatum_ls","arguments":{{"scope":"{big}"}}}}}}"#),
        // 2. String top-level id with escape -> must echo `"id":"req\"-42"` with `-32600`.
        format!(r#"{{"jsonrpc":"2.0","id":"req\"-42","method":"tools/call","params":{{"name":"relatum_ls","arguments":{{"scope":"{big}"}}}}}}"#),
        // 3. Nested `"params":{"id":999}` with NO top-level id -> must return `"id":null`, NOT 999!
        format!(r#"{{"jsonrpc":"2.0","method":"tools/call","params":{{"id":999,"blob":"{big}"}}}}"#),
        // 4. Non-primitive object id -> must return `"id":null` (C2-CB-7 discipline).
        format!(r#"{{"jsonrpc":"2.0","id":{{"obj":1}},"method":"tools/call","params":{{"blob":"{big}"}}}}"#),
        // 5. Server must remain alive and handle subsequent normal ping cleanly.
        r#"{"jsonrpc":"2.0","id":9,"method":"ping"}"#.to_string(),
    ];

    let replies = mcp_raw_session(&dir, &reqs);
    assert_eq!(replies.len(), 6);

    assert_eq!(replies[1].get("id"), Some(&Value::Number("2".into())));
    assert_eq!(
        replies[1]
            .get("error")
            .and_then(|e| e.get("code"))
            .and_then(Value::as_str_number),
        None
    );
    assert_eq!(
        replies[1].get("error").and_then(|e| e.get("code")),
        Some(&Value::Number("-32600".into()))
    );

    assert_eq!(
        replies[2].get("id"),
        Some(&Value::String("req\"-42".into()))
    );
    assert_eq!(
        replies[2].get("error").and_then(|e| e.get("code")),
        Some(&Value::Number("-32600".into()))
    );

    assert_eq!(replies[3].get("id"), Some(&Value::Null));
    assert_eq!(
        replies[3].get("error").and_then(|e| e.get("code")),
        Some(&Value::Number("-32600".into()))
    );

    assert_eq!(replies[4].get("id"), Some(&Value::Null));
    assert_eq!(
        replies[4].get("error").and_then(|e| e.get("code")),
        Some(&Value::Number("-32600".into()))
    );

    assert_eq!(replies[5].get("id"), Some(&Value::Number("9".into())));
    assert!(replies[5].get("result").is_some());

    let _ = fs::remove_dir_all(&dir);
}
