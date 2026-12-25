//! Relatum v1.8.0 (Section 2.6.1 + 2.6.2 lint & routing):
//! - Heading-anchored section paging `<id>#<slug>` & `<id>#<slug>@<stamp>`
//! - Negative-trigger routing keys (`use_for`, `do_not_use_for`, `route_to`)
//! - Playbook `<25`-line cohesion, `<id>#<slug>` cross-link check, 3NF 8-gram
//!   Jaccard overlap, `>400`-char mega-line, `max_fixed_rule_bytes`, `.glossary`

use relatum::json::{self, Value};
use relatum::velum::stamp::{hash, Scheme};
use std::fs;
use std::io::{BufRead, BufReader, Write};
use std::path::{Path, PathBuf};
use std::process::{Command, Stdio};

fn scratch(tag: &str) -> PathBuf {
    static SEQ: std::sync::atomic::AtomicUsize = std::sync::atomic::AtomicUsize::new(0);
    let dir = std::env::temp_dir().join(format!(
        "relatum-s2a-{tag}-{}-{}-{}",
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

fn cli_with_stdin(cwd: &Path, args: &[&str], stdin_data: Option<&str>) -> (i32, String, String) {
    let mut cmd = Command::new(env!("CARGO_BIN_EXE_relatum"));
    cmd.args(args)
        .current_dir(cwd)
        .env_remove("SWARMNOTES_DIR")
        .env_remove("SWARMNOTES_SHARED_DIR")
        .env_remove("RELATUM_MAX_FIXED_RULE_BYTES")
        .stdout(Stdio::piped())
        .stderr(Stdio::piped());
    if stdin_data.is_some() {
        cmd.stdin(Stdio::piped());
    } else {
        cmd.stdin(Stdio::null());
    }
    let mut child = cmd.spawn().expect("spawn relatum");
    if let Some(data) = stdin_data {
        child
            .stdin
            .take()
            .unwrap()
            .write_all(data.as_bytes())
            .unwrap();
    }
    let out = child.wait_with_output().unwrap();
    (
        out.status.code().unwrap_or(-1),
        String::from_utf8_lossy(&out.stdout).replace("\r\n", "\n"),
        String::from_utf8_lossy(&out.stderr).replace("\r\n", "\n"),
    )
}

fn cli(cwd: &Path, args: &[&str]) -> (i32, String, String) {
    cli_with_stdin(cwd, args, None)
}

fn mcp_calls(cwd: &Path, calls: &[(&str, &str)]) -> Vec<Value> {
    let mut child = Command::new(env!("CARGO_BIN_EXE_relatum-mcp"))
        .current_dir(cwd)
        .env_remove("SWARMNOTES_DIR")
        .env_remove("SWARMNOTES_SHARED_DIR")
        .env_remove("RELATUM_TOOLS")
        .env_remove("RELATUM_DISABLE")
        .env_remove("RELATUM_MAX_FIXED_RULE_BYTES")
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

fn result_ok(res: &Value) -> Value {
    let txt = res.get("content").and_then(Value::as_array).unwrap()[0]
        .get("text")
        .and_then(Value::as_str)
        .unwrap();
    assert_eq!(
        res.get("isError").and_then(Value::as_bool),
        Some(false),
        "{txt}"
    );
    let trimmed = txt.trim();
    let inner = trimmed
        .strip_prefix("<stored-data>")
        .and_then(|s| s.strip_suffix("</stored-data>"))
        .map(str::trim)
        .unwrap_or(trimmed);
    json::parse(inner).unwrap()
}

#[test]
fn heading_anchored_section_paging_mcp_and_cli() {
    let dir = scratch("anchors");
    let playbook = "\
---
kind: convention
summary: Rust coding playbook
author: lead
updated: 2026-12-13
---

Preamble text.

## Error Handling & Retries
Return typed errors.
```rust
## Not A Heading
```
Use jitter on retries.

## Testing Rules ###
Run cargo test cleanly.

## Testing Rules
Second testing section.
";
    let note_path = dir.join(".swarmnotes/_shared/rust-guide.md");
    put(&note_path, playbook);
    let whole_stamp = hash(&fs::read(&note_path).unwrap(), Scheme::C1)
        .unwrap()
        .to_string();

    let pinned_req = format!(
        r#"{{"ids":["_shared/rust-guide#error-handling-retries@{whole_stamp}","_shared/rust-guide#testing-rules-1","_shared/rust-guide#nope"]}}"#
    );
    let reply = result_ok(&mcp_calls(&dir, &[("relatum_get", &pinned_req)]).remove(0));
    let notes = reply.get("notes").and_then(Value::as_array).unwrap();
    assert_eq!(notes.len(), 2);

    assert_eq!(
        notes[0].get("section").and_then(Value::as_str),
        Some("error-handling-retries")
    );
    assert_eq!(
        notes[0].get("stamp").and_then(Value::as_str),
        Some(whole_stamp.as_str())
    );
    assert!(notes[0].get("changed_since_brief").is_none());
    let body0 = notes[0].get("body").and_then(Value::as_str).unwrap();
    assert!(body0.starts_with("## Error Handling & Retries\n"));
    assert!(body0.contains("Use jitter on retries."));
    assert!(!body0.contains("## Testing Rules"));
    assert_eq!(
        json::write_compact(notes[0].get("available_sections").unwrap()),
        r#"["error-handling-retries","testing-rules","testing-rules-1"]"#
    );
    assert!(notes[0].get("sections").is_none());

    assert_eq!(
        notes[1].get("section").and_then(Value::as_str),
        Some("testing-rules-1")
    );
    assert!(notes[1]
        .get("body")
        .and_then(Value::as_str)
        .unwrap()
        .contains("Second testing section."));

    // Miss fails closed with every available slug listed.
    let errors = reply.get("errors").and_then(Value::as_array).unwrap();
    assert_eq!(errors.len(), 1);
    assert_eq!(
        errors[0].get("error").and_then(Value::as_str),
        Some("unknown section #nope in _shared/rust-guide; available: [error-handling-retries, testing-rules, testing-rules-1]")
    );

    // Pin drift detection works on <id>#<slug>@<old-stamp>.
    let edited = playbook.replace("Use jitter on retries.", "Use bounded jitter on retries.");
    put(&note_path, &edited);
    let drift_req =
        format!(r#"{{"ids":["_shared/rust-guide#error-handling-retries@{whole_stamp}"]}}"#);
    let drift = result_ok(&mcp_calls(&dir, &[("relatum_get", &drift_req)]).remove(0));
    let n0 = &drift.get("notes").and_then(Value::as_array).unwrap()[0];
    assert_eq!(
        n0.get("changed_since_brief").and_then(Value::as_bool),
        Some(true)
    );
    assert_eq!(
        n0.get("expected").and_then(Value::as_str),
        Some(whole_stamp.as_str())
    );

    // CLI parity: get <id>#<slug>@<stamp> and fail-closed on miss.
    let new_stamp = hash(&fs::read(&note_path).unwrap(), Scheme::C1)
        .unwrap()
        .to_string();
    let cli_arg = format!("_shared/rust-guide#testing-rules@{new_stamp}");
    let (code, out, err) = cli(&dir, &["get", &cli_arg]);
    assert_eq!(code, 0, "{err}");
    assert!(out.contains("## _shared/rust-guide#testing-rules"), "{out}");
    assert!(out.contains("unchanged since brief"), "{out}");
    assert!(
        out.contains("Run cargo test cleanly.") && !out.contains("Second testing"),
        "{out}"
    );

    let (code, _, err) = cli(&dir, &["get", "_shared/rust-guide#missing"]);
    assert_eq!(code, 1);
    assert!(
        err.contains("available: [error-handling-retries, testing-rules, testing-rules-1]"),
        "{err}"
    );

    // Supersede chain + section anchor follows superseded_by to live note.
    put(
        &dir.join(".swarmnotes/_shared/rust-guide-old.md"),
        "---\nkind: convention\nsummary: Old guide\nauthor: lead\nupdated: 2026-12-13\nstatus: superseded\nsuperseded_by: _shared/rust-guide\n---\n\nOld body.\n",
    );
    let follow = result_ok(
        &mcp_calls(
            &dir,
            &[(
                "relatum_get",
                r#"{"ids":["_shared/rust-guide-old#testing-rules"]}"#,
            )],
        )
        .remove(0),
    );
    let n_follow = &follow.get("notes").and_then(Value::as_array).unwrap()[0];
    assert_eq!(
        n_follow.get("id").and_then(Value::as_str),
        Some("_shared/rust-guide")
    );
    assert_eq!(
        n_follow.get("section").and_then(Value::as_str),
        Some("testing-rules")
    );
    let _ = fs::remove_dir_all(dir);
}

#[test]
fn routing_frontmatter_surfaces_in_ls_and_get_without_breaking_unknown_keys() {
    let dir = scratch("routing");
    let note_text = "\
---
kind: convention
summary: Symbol graph lookup rules
author: lead
updated: 2026-12-13
use_for: [find symbol callers, trace impact radius]
do_not_use_for: [git commit history -> wikifier_why_file]
route_to: _shared/history-guide
x-custom: keep-me
---

Use stele for symbol graphs.
";
    put(&dir.join(".swarmnotes/_shared/symbols.md"), note_text);
    let results = mcp_calls(
        &dir,
        &[
            ("relatum_ls", r#"{"scope":"_shared"}"#),
            ("relatum_get", r#"{"ids":["_shared/symbols"]}"#),
            ("relatum_check", r#"{"full":true}"#),
            (
                "relatum_edit",
                r#"{"id":"_shared/symbols","author":"lead","body":"Updated body."}"#,
            ),
        ],
    );

    let ls = result_ok(&results[0]);
    let row = &ls.get("notes").and_then(Value::as_array).unwrap()[0];
    assert_eq!(
        json::write_compact(row.get("use_for").unwrap()),
        r#"["find symbol callers","trace impact radius"]"#
    );
    assert_eq!(
        json::write_compact(row.get("do_not_use_for").unwrap()),
        r#"["git commit history -> wikifier_why_file"]"#
    );
    assert_eq!(
        json::write_compact(row.get("route_to").unwrap()),
        r#"["_shared/history-guide"]"#
    );

    let got = result_ok(&results[1]);
    let n0 = &got.get("notes").and_then(Value::as_array).unwrap()[0];
    assert!(n0.get("do_not_use_for").is_some());

    let check = result_ok(&results[2]);
    assert_eq!(check.get("ok"), Some(&Value::Bool(true)));
    assert_eq!(
        check.get("errors").and_then(Value::as_array).unwrap().len(),
        0
    );
    let warnings = json::write_compact(check.get("warnings").unwrap());
    assert!(
        warnings.contains("unknown frontmatter key: x-custom"),
        "{warnings}"
    );
    assert!(!warnings.contains("use_for"), "{warnings}");

    result_ok(&results[3]);
    let disk = fs::read_to_string(dir.join(".swarmnotes/_shared/symbols.md"))
        .unwrap()
        .replace("\r\n", "\n");
    assert!(disk.contains("x-custom: keep-me"), "{disk}");
    assert!(
        disk.contains("do_not_use_for: [git commit history -> wikifier_why_file]"),
        "{disk}"
    );
    let _ = fs::remove_dir_all(dir);
}

#[test]
fn lint_cohesion_crosslinks_3nf_megaline_budget_and_glossary() {
    let dir = scratch("lints");
    let store = dir.join(".swarmnotes");

    let mut healthy = String::from("## Healthy Section\n");
    for i in 1..=25 {
        healthy.push_str(&format!("Rule line {i} keeps this section cohesive.\n"));
    }
    let kernel_clause = "\
Never run git reset hard or git clean force inside shared agent worktrees when rolling back failed attempts.\n\
Always restore only the declared write scope paths and preserve unrelated developer edits intact.";
    put(
        &store.join("_shared/kernel.md"),
        &format!(
            "---\nkind: constraint\nsummary: Core rules\nauthor: lead\nupdated: 2026-12-13\n---\n\n{healthy}\n{kernel_clause}\n\n## Tiny Section\nJust two lines.\n"
        ),
    );

    let mega_prose = "p".repeat(420);
    let wide_table = format!("| {} | {} |", "t".repeat(220), "v".repeat(220));
    put(
        &store.join("task/work.md"),
        &format!(
            "---\nkind: context\nsummary: Task notes\nauthor: dev\nupdated: 2026-12-13\n---\n\n\
             Valid link `_shared/kernel#healthy-section`.\n\
             Broken link `_shared/kernel#nonexistent`.\n\
             {kernel_clause}\n\
             {mega_prose}\n\
             {wide_table}\n\
             Avoid using Legacy_Name here, but remastered is fine.\n\
             ```\n\
             Legacy_Name inside code fence is ignored.\n\
             {}\n\
             ```\n",
            "c".repeat(450)
        ),
    );

    put(&store.join(".budget"), "max_fixed_rule_bytes: 100\n");
    put(
        &store.join(".glossary"),
        "# retired terms\nlegacy_name -> canonical_name\nmaster -> main\n",
    );

    let full = result_ok(&mcp_calls(&dir, &[("relatum_check", r#"{"full":true}"#)]).remove(0));
    let errors = json::write_compact(full.get("errors").unwrap());
    let warnings = json::write_compact(full.get("warnings").unwrap());

    assert!(
        errors.contains("broken link _shared/kernel#nonexistent"),
        "{errors}"
    );
    assert!(
        !errors.contains("_shared/kernel#healthy-section"),
        "{errors}"
    );
    // Short H2 sections are not warnings (Finding 12).
    assert!(!warnings.contains("section #tiny-section"), "{warnings}");
    assert!(!warnings.contains("section #healthy-section"), "{warnings}");
    assert!(
        warnings.contains("duplicates _shared/kernel (8-gram Jaccard"),
        "{warnings}"
    );
    assert!(
        warnings.contains("is 420 characters (limit 400)"),
        "{warnings}"
    );
    assert!(!warnings.contains("450 characters"), "{warnings}");
    assert!(
        warnings.contains("exceeding max_fixed_rule_bytes (100)"),
        "{warnings}"
    );
    assert!(
        warnings
            .contains("task/work:14: retired glossary term `legacy_name` -> use `canonical_name`"),
        "{warnings}"
    );
    assert!(
        !warnings.contains("retired glossary term `master`"),
        "{warnings}"
    );
    let _ = fs::remove_dir_all(dir);
}

#[test]
fn cli_edit_and_search_parity() {
    let dir = scratch("cli-parity");
    assert_eq!(cli(&dir, &["init"]).0, 0);
    let create = [
        "new",
        "net/retry",
        "--kind",
        "decision",
        "--summary",
        "Backoff policy",
        "--body",
        "## Jitter Formula\nFull jitter prevents thundering herds.",
        "--author",
        "alice",
        "--tags",
        "net, http",
    ];
    assert_eq!(cli(&dir, &create).0, 0);

    let (code, _, err) = cli(
        &dir,
        &[
            "edit",
            "net/retry",
            "--author",
            "bob",
            "--summary",
            "Hijack",
        ],
    );
    assert_eq!(code, 1);
    assert!(err.contains("only its author edits it in place"), "{err}");

    let edit_args = [
        "edit",
        "net/retry",
        "--author",
        "alice",
        "--summary",
        "Bounded backoff policy",
        "--tags",
        "net, retry",
        "--body",
        "-",
    ];
    let (code, out, err) = cli_with_stdin(
        &dir,
        &edit_args,
        Some("## Jitter Formula\nFull jitter with 5s cap prevents thundering herds.\n"),
    );
    assert_eq!(code, 0, "{err}");
    assert!(out.starts_with("net/retry (updated "), "{out}");

    let (code, _, err) = cli(
        &dir,
        &["edit", "net/retry", "--author", "alice", "--tags", ""],
    );
    assert_eq!(code, 0, "{err}");
    assert!(!fs::read_to_string(dir.join(".swarmnotes/net/retry.md"))
        .unwrap()
        .contains("tags:"));

    let (code, out, err) = cli(&dir, &["search", "thundering", "herds"]);
    assert_eq!(code, 0, "{err}");
    assert!(
        out.contains("net/retry#jitter-formula") && out.contains("Bounded backoff policy"),
        "{out}"
    );

    let (code, out, err) = cli(&dir, &["search", "jitter", "--scope", "net", "--json"]);
    assert_eq!(code, 0, "{err}");
    let parsed = json::parse(out.trim()).unwrap();
    let matches = parsed.get("matches").and_then(Value::as_array).unwrap();
    assert_eq!(matches.len(), 1);
    assert_eq!(
        matches[0].get("section").and_then(Value::as_str),
        Some("jitter-formula")
    );

    assert!(cli(&dir, &["edit", "-h"]).1.contains("--sig SIG"));
    assert!(cli(&dir, &["search", "-h"]).1.contains("--scope SCOPE"));
    let _ = fs::remove_dir_all(dir);
}

#[test]
fn jaccard_and_glossary_boundary_helpers() {
    use relatum::lint_rules::{contains_term_ci, ngram_jaccard, word_tokens};
    let kernel =
        word_tokens("Never run git reset hard or git clean force inside shared agent worktrees.");
    let copied = word_tokens(
        "Task reminder: never run git reset hard or git clean force inside shared agent worktrees when rolling back.",
    );
    let unrelated = word_tokens(
        "HTTP client backoff starts at 200ms with exponential jitter across four retry attempts.",
    );
    assert!(ngram_jaccard(&kernel, &copied, 8) >= 0.05);
    assert_eq!(ngram_jaccard(&kernel, &unrelated, 8), 0.0);
    assert!(contains_term_ci("Use the old_api endpoint.", "old_api"));
    assert!(contains_term_ci("Do not use Master branch.", "master"));
    assert!(!contains_term_ci("Remastered edition.", "master"));
    assert!(contains_term_ci("Avoid white list filters.", "white list"));
}
