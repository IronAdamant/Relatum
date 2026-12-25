//! Combined Suite #1 regressions for `Relatum`:
//! - `C1-RT-12`: High-confidence secret redaction in `relatum_ls` (including
//!   `include_bodies: true`) and `relatum_get` MCP read outputs while keeping
//!   non-secret note bodies and on-disk `.swarmnotes/` files intact.

use relatum::json::{self, Value};
use std::fs;
use std::io::{BufRead, BufReader, Write};
use std::path::{Path, PathBuf};
use std::process::{Command, Stdio};

const MCP_BIN: &str = env!("CARGO_BIN_EXE_relatum-mcp");

fn temp_repo(tag: &str) -> PathBuf {
    static NEXT: std::sync::atomic::AtomicUsize = std::sync::atomic::AtomicUsize::new(0);
    let dir = std::env::temp_dir().join(format!(
        "relatum-c1-{tag}-{}-{}-{}",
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

fn mcp_session(cwd: &Path, calls: &[(&str, &str)]) -> Vec<Value> {
    let mut child = Command::new(MCP_BIN)
        .current_dir(cwd)
        .env_remove("SWARMNOTES_DIR")
        .stdin(Stdio::piped())
        .stdout(Stdio::piped())
        .stderr(Stdio::null())
        .spawn()
        .expect("spawn relatum-mcp");
    let mut stdin = child.stdin.take().unwrap();
    let mut reader = BufReader::new(child.stdout.take().unwrap());
    let mut send = |req: String| -> Value {
        writeln!(stdin, "{req}").unwrap();
        stdin.flush().unwrap();
        let mut line = String::new();
        reader.read_line(&mut line).unwrap();
        json::parse(line.trim_end()).expect("valid json-rpc reply")
    };
    send(r#"{"jsonrpc":"2.0","id":0,"method":"initialize","params":{"protocolVersion":"2025-06-18","capabilities":{},"clientInfo":{"name":"c1-test","version":"0"}}}"#.into());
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
    let _ = child.wait();
    out
}

fn result_text(result: &Value) -> &str {
    assert_eq!(result.get("isError").and_then(Value::as_bool), Some(false));
    result.get("content").and_then(Value::as_array).unwrap()[0]
        .get("text")
        .and_then(Value::as_str)
        .unwrap()
}

#[test]
fn c1_rt_12_relatum_ls_and_get_redact_secrets_and_keep_non_secret_notes_intact() {
    let dir = temp_repo("rt12");
    let gh = format!("{}_{}", "ghp", "A1b2C3d4E5f6G7h8I9j0K1l2M3n4O5p6Q7r8");
    let pat = format!(
        "{}_{}",
        "github_pat", "11AAAAAA00000000000000_BBBBBBBBBBBBBBBBBBBB"
    );
    let oai_proj = format!("{}-{}", "sk-proj", "AbCdEf1234567890_GhIjKlMnOpQrStUvWx");
    let oai_leg = format!("{}-{}", "sk", "1234567890abcdef1234567890abcdef");
    let aws = format!("{}{}", "AKIA", "9X8W7V6U5T4S3R2Q");
    let url_pass = "SuperSecretPass99";
    let pem_body = "b3BlbnNzaC1rZXktdjEAAAAABG5vbmUAAAAEbm9uZQAAAAAAAAABAAAAMwAAAAtzc2gt";
    let pem = format!(
        "-----BEGIN OPENSSH PRIVATE KEY-----\n{pem_body}\n-----END OPENSSH PRIVATE KEY-----"
    );

    // Initialize store via MCP, then plant a committed note with secrets + a clean note.
    let init_res = mcp_session(&dir, &[("relatum_init", "{}")]);
    assert_eq!(
        init_res[0].get("isError").and_then(Value::as_bool),
        Some(false)
    );

    let audit_dir = dir.join(".swarmnotes/audit");
    fs::create_dir_all(&audit_dir).unwrap();
    let leaked_path = audit_dir.join("leaked.md");
    let leaked_disk = format!(
        "---\nkind: finding\nsummary: Committed credentials with {aws}\nstatus: active\n---\n\n\
         GitHub: {gh}\n\
         FineGrained: {pat}\n\
         OpenAIProj: {oai_proj}\n\
         OpenAILegacy: {oai_leg}\n\
         AWS: {aws}\n\
         Endpoint: https://admin:{url_pass}@internal.example.com/api\n\n\
         {pem}\n"
    );
    fs::write(&leaked_path, &leaked_disk).unwrap();

    let clean_dir = dir.join(".swarmnotes/decision");
    fs::create_dir_all(&clean_dir).unwrap();
    fs::write(
        clean_dir.join("keep-clean.md"),
        "---\nkind: decision\nsummary: Keep ordinary notes verbatim\nstatus: active\n---\n\n\
         Docs live at https://docs.example.com/guide and id is disk-1234567890abcdef1234.\n",
    )
    .unwrap();

    let replies = mcp_session(
        &dir,
        &[
            ("relatum_ls", r#"{"include_bodies":true,"verbose":true}"#),
            ("relatum_ls", r#"{"include_bodies":true}"#),
            (
                "relatum_get",
                r#"{"ids":["audit/leaked","decision/keep-clean"],"verbose":true}"#,
            ),
            (
                "relatum_get",
                r#"{"ids":["audit/leaked","decision/keep-clean"]}"#,
            ),
        ],
    );

    let secrets = [
        gh.as_str(),
        pat.as_str(),
        oai_proj.as_str(),
        oai_leg.as_str(),
        aws.as_str(),
        url_pass,
        pem_body,
    ];

    for (idx, reply) in replies.iter().enumerate() {
        let text = result_text(reply);
        let structured = reply
            .get("structuredContent")
            .and_then(|s| s.get("result"))
            .expect("structuredContent.result");
        let compact_struct = json::write_compact(structured);
        let inner = text
            .strip_prefix("<stored-data>\n")
            .and_then(|s| s.strip_suffix("\n</stored-data>"))
            .unwrap_or_else(|| panic!("call {idx} missing stored-data fence: {text}"));
        assert_eq!(inner, compact_struct, "call {idx} text/structured mismatch");
        for leak in secrets {
            assert!(
                !text.contains(leak),
                "call {idx} text leaked '{leak}': {text}"
            );
            assert!(
                !compact_struct.contains(leak),
                "call {idx} structuredContent leaked '{leak}': {compact_struct}"
            );
        }
    }

    // Verify redaction placeholders AND intact non-secret note content in both ls and get.
    for idx in [0usize, 2usize] {
        let text = result_text(&replies[idx]);
        for marker in [
            "[REDACTED:github_token]",
            "[REDACTED:openai_key]",
            "[REDACTED:aws_access_key]",
            "https://[REDACTED:url_credentials]@internal.example.com/api",
            "[REDACTED:pem_private_key]",
        ] {
            assert!(text.contains(marker), "call {idx} missing {marker}: {text}");
        }
        assert!(
            text.contains("https://docs.example.com/guide"),
            "call {idx} lost normal URL: {text}"
        );
        assert!(
            text.contains("disk-1234567890abcdef1234"),
            "call {idx} lost normal id: {text}"
        );
    }

    // MCP reads must never mutate the underlying on-disk store file.
    assert_eq!(fs::read_to_string(&leaked_path).unwrap(), leaked_disk);

    let _ = fs::remove_dir_all(&dir);
}
